//! Part of check 5, [`FindingKind::MissingField`]: one side makes a member of
//! a TypeScript class `private` or `protected`, and the other side adds a use
//! of it from outside the class (bead yonk-wf7pb). Git merges both cleanly,
//! and the result does not compile.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - The class is top-level and the only thing of its name in its file. The
//!   member, static or not, is one it declares itself, public in base and on
//!   the using side.
//! - The use is `k.member`, where the nearest `k` is a parameter or a `const`
//!   or `let` whose written type is exactly the class, or a `const` that is
//!   exactly `new K(..)` ([`Uses::binding`]), and every other mention of `k` in
//!   its scope only reads it ([`is_read`]). Or it is `new K(..).member` itself.
//!   For both forms of `new K(..)`, every mention of `K` in the file must be
//!   the class too ([`Uses::class_is_certain`]).
//! - The use may also be on `new S(..)`, directly or through such a `const`,
//!   where `S` directly extends `K` ([`Target::subclasses`]): `S` is a
//!   top-level class of a file of the merge that no interface adds to, says
//!   exactly `extends K`, with `K` declared there or imported by name, and
//!   declares nothing that is or may be called `member`. All that is said here
//!   of the name `K` in the using file then holds for `S`, and a use inside any
//!   class is none ([`Target::broken_subclasses`]).
//! - The use of a static member is `K.member`, where every mention of `K` in
//!   the file is the class or a read of it ([`Uses::class_is_certain`]).
//! - The using file declares the class, or imports it by name, or for a written
//!   type `a.K` with `import * as a`, through a relative path that fits no other
//!   file of the merge.
//! - A `protected` member may be public in a subclass, so there a receiver
//!   that may have been narrowed to one is no use either
//!   ([`Uses::may_narrow`]). Nor is a use in a function whose `this` may be
//!   the class, which TypeScript lets in ([`may_bind_this`]).
//!
//! Limits: other receivers without a written type are not reported (`let k =
//! new K()`, `new a.K()`, a `new K` without parentheses, a cast such as `(new
//! K() as K).run()`), nor are default imports, `import a = require()`, barrel
//! files and path aliases, nor uses inside any decorator or in files the merge
//! did not change. An index (`new K()['run']()`) is none either: TypeScript
//! allows it. Neither is a use of a static member through a namespace
//! (`a.K.member`), a subclass (`S.member`) or `this`, nor one of a `protected`
//! member, on `K` or on `new K(..)`, in a file that passes `K` to a function,
//! compares it or calls another method on it. Of subclasses, these are missed:
//! a receiver with the written type `S`, `new a.S()`, `extends a.K`, a longer
//! chain (`S extends M`, `M extends K`), and an `S` in a file the merge did not
//! change. The check only sees the files of the merge: it takes `./k` for a
//! changed `k/index.ts` even when an unchanged `k.ts` beside it is what the
//! import means.
//!
//! The kind is not `BrokenReference`: the merge acts on that one as if the
//! name were gone.
//!
//! Cost: a scan of the changed TypeScript texts ([`narrowed_names`]). Trees are
//! only read once a side added a modifier to a name the other side mentions
//! more often than base. Subclasses are only looked for once a member is known
//! to be narrowed, in files whose text has both `extends` and the class's name.

use super::keys_ecma::resolves_to;
use super::{
    node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, BASE, MERGED,
};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        for home in files {
            let names = candidates(files, home, side);
            if !names.is_empty() {
                check_home(files, home, side, &names, out);
            }
        }
    }
}

/// The names `side` may have narrowed in `home` and the other side may have
/// added a use of. Reads only text.
fn candidates<'a>(
    files: &[FileAnalysis],
    home: &FileAnalysis<'a>,
    side: MergeSide,
) -> BTreeSet<&'a str> {
    let (x, y) = (side.version(), side.other().version());
    if !is_typescript(home.lang) || home.src[x] == home.src[BASE] {
        return BTreeSet::new();
    }
    let mut names = narrowed_names(home.src[BASE], home.src[x]);
    names.retain(|name| {
        files.iter().any(|f| {
            is_typescript(f.lang)
                && f.src[y] != f.src[BASE]
                && words(f.src[y], name) > words(f.src[BASE], name)
        })
    });
    names
}

fn is_typescript(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The byte offsets of the whole word `word` in `text`.
fn word_offsets<'s>(text: &'s str, word: &'s str) -> impl Iterator<Item = usize> + 's {
    text.match_indices(word).filter_map(move |(i, _)| {
        let before = text.get(..i)?.chars().next_back();
        let after = text.get(i + word.len()..)?.chars().next();
        (!before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)).then_some(i)
    })
}

fn words(text: &str, word: &str) -> usize {
    word_offsets(text, word).count()
}

/// The names that follow `private` or `protected` more often in `after` than
/// in `base`.
fn narrowed_names<'a>(base: &str, after: &'a str) -> BTreeSet<&'a str> {
    let mut names = modified_names(after);
    if !names.is_empty() {
        let before = modified_names(base);
        names.retain(|name, n| *n > before.get(name).copied().unwrap_or(0));
    }
    names.into_keys().filter(|n| *n != "constructor").collect()
}

/// How often each name follows `private` or `protected`, perhaps with other
/// modifiers between them.
fn modified_names(text: &str) -> BTreeMap<&str, usize> {
    let mut names = BTreeMap::new();
    for modifier in ["private", "protected"] {
        for at in word_offsets(text, modifier) {
            let name = text.get(at + modifier.len()..).and_then(modified_name);
            if let Some(name) = name {
                *names.entry(name).or_insert(0) += 1;
            }
        }
    }
    names
}

/// The member name at the start of `rest`, after its other modifiers.
fn modified_name(mut rest: &str) -> Option<&str> {
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '*');
        let end = rest.find(|c| !is_word_char(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at_checked(end)?;
        if word.is_empty() {
            return None;
        }
        let modifier = matches!(
            word,
            "static" | "readonly" | "abstract" | "override" | "async" | "get" | "set" | "accessor"
        );
        // `private get()` declares a member `get`.
        let more = after
            .trim_start()
            .starts_with(|c| is_word_char(c) || c == '*');
        if !modifier || !more {
            return Some(word);
        }
        rest = after;
    }
}

/// Who may use a member.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Public,
    Protected,
    Private,
    /// Its declarations disagree.
    Unknown,
}

impl Access {
    fn name(self) -> Option<&'static str> {
        match self {
            Access::Protected => Some("protected"),
            Access::Private => Some("private"),
            Access::Public | Access::Unknown => None,
        }
    }
}

/// Report the uses of the members among `names` that `side` narrowed in
/// `home`. `None` when something can't be read.
fn check_home<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    names: &BTreeSet<&str>,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    if !(0..4).all(|v| home.tree_ok(v)) {
        return None;
    }
    let members = |v: usize| Some(members(&*home.tree(v)?, home.src[v], names));
    let after = members(x)?;
    if !after.values().any(|a| a.name().is_some()) {
        return None;
    }
    let (base, using, merged) = (members(BASE)?, members(y)?, members(MERGED)?);
    for (key, access) in after {
        let Some(keyword) = access.name() else {
            continue;
        };
        if merged.get(&key) != Some(&access)
            || base.get(&key) != Some(&Access::Public)
            || using.get(&key) != Some(&Access::Public)
        {
            continue;
        }
        let target = Target {
            files,
            home,
            class: key.0,
            member: key.1,
            is_static: key.2,
            access,
            subclass: false,
        };
        let mut found = target.broken(x, y).unwrap_or_default();
        for (path, used) in target.broken_subclasses(x, y).unwrap_or_default() {
            // One finding per file, whichever classes it uses the member on.
            if !found.iter().any(|(known, _)| *known == path) {
                found.push((path, used));
            }
        }
        for (path, used) in found {
            let what = if used.calls == used.all {
                "call"
            } else {
                "use"
            };
            let place = path.map(|p| format!(" in `{p}`")).unwrap_or_default();
            let symbol = format!("{}.{}", key.0, key.1);
            out.push(Finding {
                path: path.map(str::to_string),
                kind: FindingKind::MissingField,
                side: Some(side),
                message: format!(
                    "{} made `{symbol}` {keyword}, but {} added a {what} of it{place}",
                    side.name(),
                    side.other().name(),
                ),
                symbol,
            });
        }
    }
    Some(())
}

/// The members among `names` of each top-level class, by class, name and
/// whether they are static. Leaves out a class whose name the file declares
/// again.
fn members<'a>(
    tree: &Tree,
    src: &'a str,
    names: &BTreeSet<&str>,
) -> BTreeMap<(&'a str, &'a str, bool), Access> {
    let mut out = BTreeMap::new();
    for statement in children(tree.root_node()) {
        let class = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(class) = class.filter(|c| is_class_declaration(*c)) else {
            continue;
        };
        let (Some(name), Some(body)) = (
            node_field(class, "name", src),
            class.child_by_field_name("body"),
        ) else {
            continue;
        };
        let mut found = Vec::new();
        for member in children(body) {
            found.push((member, "name"));
            if node_field(member, "name", src) == Some("constructor") {
                let parameters = member.child_by_field_name("parameters");
                let properties = parameters.into_iter().flat_map(children).filter(|p| {
                    ["accessibility_modifier", "readonly", "override_modifier"]
                        .iter()
                        .any(|kind| child(*p, kind).is_some())
                });
                found.extend(properties.map(|p| (p, "pattern")));
            }
        }
        let mut any = false;
        for (member, field) in found {
            let Some(id) = member
                .child_by_field_name(field)
                .filter(|n| matches!(n.kind(), "property_identifier" | "identifier"))
            else {
                continue;
            };
            let Some(id) = src.get(id.byte_range()).filter(|id| names.contains(id)) else {
                continue;
            };
            any = true;
            let modifier = child(member, "accessibility_modifier");
            let access = match modifier.map(|m| src.get(m.byte_range())) {
                None | Some(Some("public")) => Access::Public,
                Some(Some("private")) => Access::Private,
                Some(Some("protected")) => Access::Protected,
                Some(_) => Access::Unknown,
            };
            let is_static = child(member, "static").is_some();
            out.entry((name, id, is_static))
                .and_modify(|a| {
                    if *a != access {
                        *a = Access::Unknown;
                    }
                })
                .or_insert(access);
        }
        if any && type_declarations(tree, src, name) != 1 {
            out.retain(|(class, ..), _| *class != name);
        }
    }
    out
}

fn is_class_declaration(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration"
    )
}

/// Whether the class `node` says `extends parent`, perhaps with type arguments.
fn extends_exactly(node: Node, src: &str, parent: &str) -> bool {
    let clause = child(node, "class_heritage").and_then(|h| child(h, "extends_clause"));
    let parts = clause.map(children).unwrap_or_default();
    let Some((value, rest)) = parts.split_first() else {
        return false;
    };
    value.kind() == "identifier"
        && src.get(value.byte_range()) == Some(parent)
        && rest.iter().all(|n| n.kind() == "type_arguments")
}

/// Whether the class `node` certainly declares no `member` itself, static or
/// not: every member it has is written with a plain other name.
fn inherits(node: Node, src: &str, member: &str) -> bool {
    let Some(body) = node.child_by_field_name("body") else {
        return false;
    };
    children(body).into_iter().all(|m| {
        if matches!(m.kind(), "decorator" | "class_static_block") {
            return true;
        }
        let plain = m.child_by_field_name("name").is_some_and(|n| {
            matches!(
                n.kind(),
                "property_identifier" | "private_property_identifier"
            ) && src.get(n.byte_range()).is_some_and(|name| name != member)
        });
        // `constructor(public run)` declares `run`.
        let mut parameters = m
            .child_by_field_name("parameters")
            .filter(|_| node_field(m, "name", src) == Some("constructor"))
            .into_iter()
            .flat_map(children);
        plain && parameters.all(|p| node_field(p, "pattern", src) != Some(member))
    })
}

/// How often the file declares something `name` could mean as a type, other
/// than by an import.
fn type_declarations(tree: &Tree, src: &str, name: &str) -> usize {
    let mut count = 0;
    walk(tree, |node| {
        if !matches!(
            node.kind(),
            "type_identifier" | "identifier" | "property_identifier"
        ) || src.get(node.byte_range()) != Some(name)
        {
            return;
        }
        // `namespace N.a` declares `N` and, in it, `a`.
        let mut node = node;
        while let Some(dotted) = node
            .parent()
            .filter(|p| matches!(p.kind(), "nested_identifier" | "member_expression"))
        {
            node = dotted;
        }
        let declares = node.parent().is_some_and(|p| match p.kind() {
            "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration"
            | "internal_module"
            | "module"
            | "type_parameter"
            | "mapped_type_clause" => is_field(p, "name", node),
            "infer_type" | "import_alias" => p
                .named_child(0)
                .is_some_and(|first| first.id() == node.id()),
            _ => false,
        });
        count += usize::from(declares);
    });
    count
}

/// Uses of a member in one version of a file.
#[derive(Clone, Copy, Default)]
struct Used {
    all: usize,
    /// Those that call it.
    calls: usize,
}

/// Member `member` of `class`, which `home` declares and one side narrowed to
/// `access`.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: &'f FileAnalysis<'a>,
    class: &'f str,
    member: &'f str,
    is_static: bool,
    access: Access,
    /// Whether `class` only inherits the member, from the class that was
    /// narrowed.
    subclass: bool,
}

impl<'a> Target<'_, 'a> {
    /// The files to which version `y` added a use from outside, with the uses
    /// in the merge. `None` if a file can't be judged, or if version `x`, which
    /// narrowed the member, already has such a use.
    fn broken(&self, x: usize, y: usize) -> Option<Vec<(Option<&'a str>, Used)>> {
        let mut found = Vec::new();
        for f in self.files {
            if f.src[y] == f.src[BASE] {
                continue;
            }
            let merged = self.uses(f, MERGED)?;
            if merged.all > 0 && self.uses(f, y)?.all > self.uses(f, BASE)?.all {
                found.push((f.path, merged));
            }
        }
        if found.is_empty() {
            return None;
        }
        self.unbroken(x)?;
        Some(found)
    }

    /// `None` if version `x` has a use from outside, or a file can't be judged.
    fn unbroken(&self, x: usize) -> Option<()> {
        for f in self.files {
            if self.uses(f, x)?.all > 0 {
                return None;
            }
        }
        Some(())
    }

    /// Like [`Target::broken`], for uses on a new instance of a class that
    /// directly extends this one and inherits the member. `None` also if
    /// version `x` already has a use on this class or on another subclass.
    fn broken_subclasses(&self, x: usize, y: usize) -> Option<Vec<(Option<&'a str>, Used)>> {
        if self.is_static {
            return None;
        }
        let mut targets = Vec::new();
        for f in self.files {
            let Some(merged) = self.subclasses(f, MERGED).filter(|s| !s.is_empty()) else {
                continue;
            };
            let (Some(base), Some(narrowing), Some(using)) = (
                self.subclasses(f, BASE),
                self.subclasses(f, x),
                self.subclasses(f, y),
            ) else {
                continue;
            };
            // The using side may add the subclass together with the use.
            let same_or_new = |known: &BTreeSet<&str>, v: usize, class: &str| {
                known.contains(class) || words(f.src[v], class) == 0
            };
            for class in merged {
                if using.contains(class)
                    && same_or_new(&base, BASE, class)
                    && same_or_new(&narrowing, x, class)
                {
                    targets.push(Target {
                        files: self.files,
                        home: f,
                        class,
                        member: self.member,
                        is_static: false,
                        access: self.access,
                        subclass: true,
                    });
                }
            }
        }
        let mut found = Vec::new();
        for target in &targets {
            found.extend(target.broken(x, y).unwrap_or_default());
        }
        if found.is_empty() {
            return None;
        }
        self.unbroken(x)?;
        for target in &targets {
            target.unbroken(x)?;
        }
        Some(found)
    }

    /// The top-level classes in version `v` of `f` that extend exactly this
    /// class and certainly inherit the member. `None` if the file can't be
    /// judged.
    fn subclasses(&self, f: &FileAnalysis<'a>, v: usize) -> Option<BTreeSet<&'a str>> {
        let src = f.src[v];
        let mut out = BTreeSet::new();
        if !is_typescript(f.lang) || words(src, "extends") == 0 || words(src, self.class) == 0 {
            return Some(out);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let is_home = std::ptr::eq(f, self.home);
        // Read before `f`'s tree, so that only one is held at a time.
        if !is_home && !exports(&*self.home.tree(v)?, self.home.src[v], self.class, true) {
            return Some(out);
        }
        let tree = &*f.tree(v)?;
        let parent = if is_home {
            self.class
        } else {
            let mut locals = imports(tree, src, self.class);
            locals.retain(|(_, source, _)| self.is_home(f.path, source));
            match locals.as_slice() {
                [(local, _, false)] => *local,
                _ => return Some(out),
            }
        };
        for statement in children(tree.root_node()) {
            let class = match statement.kind() {
                "export_statement" => statement.child_by_field_name("declaration"),
                _ => Some(statement),
            };
            // `new S()` of an abstract class was broken before.
            let Some(class) = class.filter(|c| c.kind() == "class_declaration") else {
                continue;
            };
            let Some(name) = node_field(class, "name", src) else {
                continue;
            };
            if extends_exactly(class, src, parent)
                && inherits(class, src, self.member)
                && type_declarations(tree, src, name) == 1
            {
                out.insert(name);
            }
        }
        Some(out)
    }

    /// The uses of the member from outside its class in version `v` of `f`;
    /// `None` if the file can't be judged.
    fn uses(&self, f: &FileAnalysis<'a>, v: usize) -> Option<Used> {
        let src = f.src[v];
        if !is_typescript(f.lang) || words(src, self.member) == 0 || words(src, self.class) == 0 {
            return Some(Used::default());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let is_home = std::ptr::eq(f, self.home);
        // Read before `f`'s tree, so that only one is held at a time.
        let (reachable, exports_value) = if is_home {
            (true, true)
        } else {
            let (tree, src) = (&*self.home.tree(v)?, self.home.src[v]);
            let value = exports(tree, src, self.class, true);
            let reachable = value || (!self.is_static && exports(tree, src, self.class, false));
            (reachable, value)
        };
        let tree = &*f.tree(v)?;
        let (class, namespace, as_value) = if is_home {
            (Some(self.class), None, true)
        } else {
            let mut locals = imports(tree, src, self.class);
            locals.retain(|(_, source, _)| self.is_home(f.path, source));
            let (class, type_only) = match locals.as_slice() {
                [] => (None, false),
                // `K.member` on a name that is only a type was broken before.
                [(_, _, true)] if self.is_static => return None,
                [(local, _, type_only)] => (Some(*local), *type_only),
                _ => return None,
            };
            let mut spaces = Vec::new();
            if !self.is_static && !self.subclass {
                spaces = namespaces(tree, src);
                spaces.retain(|(_, source)| self.is_home(f.path, source));
            }
            let namespace = match spaces.as_slice() {
                [] => None,
                [(local, _)] => Some(*local),
                _ => return None,
            };
            if class.is_none() && namespace.is_none() {
                return Some(Used::default());
            }
            (class, namespace, exports_value && !type_only)
        };
        let declared = usize::from(is_home);
        if ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
            .iter()
            .any(|silencer| src.contains(silencer))
            || class.is_some_and(|class| type_declarations(tree, src, class) != declared)
            // Something nested may shadow the namespace.
            || namespace.is_some_and(|a| type_declarations(tree, src, a) != 0)
            || !reachable
        {
            return None;
        }
        let mut uses = Uses {
            src,
            class,
            namespace,
            exported: self.class,
            member: self.member,
            is_static: self.is_static,
            access: self.access,
            subclass: self.subclass,
            bindings: HashMap::new(),
            constructed: false,
        };
        let mut used = Used::default();
        walk(tree, |node| {
            if node.kind() == "member_expression"
                && node_field(node, "property", src) == Some(self.member)
                && uses.is_outside_use(node)
            {
                used.all += 1;
                used.calls += usize::from(is_called(node));
            }
        });
        if self.is_static && used.all > 0 && !uses.class_is_certain(tree, is_home) {
            return None;
        }
        // Not zero uses: in base, that would make an old use look added.
        if uses.constructed && !(as_value && uses.class_is_certain(tree, is_home)) {
            return None;
        }
        Some(used)
    }

    /// Whether `source`, imported in the file at `importer`, is the declaring
    /// file and no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        names(self.home) && self.files.iter().filter(|f| names(f)).count() == 1
    }
}

/// What a scope's binding of a name holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Receiver {
    /// Perhaps not the class.
    Doubt,
    /// The class, by its written type.
    Written,
    /// What `new K(..)` made, in a `const` or used at once, if
    /// [`Uses::class_is_certain`] confirms `K`.
    Constructed,
}

/// Finds the uses in one version of a file.
struct Uses<'s> {
    src: &'s str,
    /// The class's name in this file, unless only a namespace has it.
    class: Option<&'s str>,
    /// The name of the `import * as a` of the declaring file.
    namespace: Option<&'s str>,
    /// The class's name in the declaring file.
    exported: &'s str,
    member: &'s str,
    is_static: bool,
    access: Access,
    /// [`Target::subclass`].
    subclass: bool,
    /// [`Uses::binding`] by scope and name.
    bindings: HashMap<(usize, &'s str), Option<Receiver>>,
    /// Whether a use found so far is on a [`Receiver::Constructed`].
    constructed: bool,
}

impl<'s> Uses<'s> {
    /// Whether the member access `node` is on a variable that certainly holds
    /// the class, or on `new K(..)` itself, from where the member can't be used.
    /// For a static member, it is on the class's name.
    /// [`Uses::class_is_certain`] has to confirm that name, and the one in
    /// `new K(..)`.
    fn is_outside_use(&mut self, node: Node) -> bool {
        let Some(object) = node.child_by_field_name("object").map(unwrapped) else {
            return false;
        };
        let direct = !self.is_static && self.is_new_class(object);
        let name = if direct {
            // No variable to look up: `certain` is known from the start.
            ""
        } else if let Some(name) = self
            .src
            .get(object.byte_range())
            .filter(|_| object.kind() == "identifier")
        {
            name
        } else {
            return false;
        };
        if self.is_static {
            return Some(name) == self.class && self.is_outside_class(node);
        }
        let mut certain = direct.then_some(Receiver::Constructed);
        let mut at = node;
        while let Some(scope) = at.parent() {
            at = scope;
            match scope.kind() {
                // A decorator before `export class` is outside the class's node,
                // but TypeScript counts it as inside the class.
                "type_query" | "decorator" => return false,
                // For a subclass, the class that declares the member may have
                // any name here.
                "class_declaration" | "abstract_class_declaration" | "class"
                    if self.subclass
                        || self.access == Access::Protected
                        || self.is_named_as_class(scope) =>
                {
                    return false;
                }
                _ if self.access == Access::Protected && may_bind_this(scope) => return false,
                _ => {}
            }
            if certain.is_none() {
                certain = match self.bindings.get(&(scope.id(), name)) {
                    Some(known) => *known,
                    None => {
                        let found = self.binding(scope, name);
                        self.bindings.insert((scope.id(), name), found);
                        found
                    }
                };
                if certain == Some(Receiver::Doubt) {
                    return false;
                }
            }
        }
        match certain {
            // Of a subclass, only new instances are judged so far.
            Some(Receiver::Written) => !self.subclass,
            Some(Receiver::Constructed) => {
                self.constructed = true;
                true
            }
            Some(Receiver::Doubt) | None => false,
        }
    }

    /// Whether the class `node` has the name of the class in this file.
    fn is_named_as_class(&self, node: Node) -> bool {
        self.class
            .is_some_and(|class| node_field(node, "name", self.src) == Some(class))
    }

    /// Whether a static member can't be used at `node`. Unlike for an instance
    /// member, a `this` parameter of the class's type does not let one in.
    fn is_outside_class(&self, node: Node) -> bool {
        let mut at = node;
        while let Some(scope) = at.parent() {
            at = scope;
            match scope.kind() {
                "type_query" | "decorator" => return false,
                "class_declaration" | "abstract_class_declaration" | "class"
                    if self.access == Access::Protected || self.is_named_as_class(scope) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    /// Whether every mention of the class's name in the file is its one
    /// declaration or import, or only reads it, and none may narrow it to a
    /// subclass that makes a `protected` member public: `new K()` is then one
    /// of the subclass.
    fn class_is_certain(&self, tree: &Tree, is_home: bool) -> bool {
        let Some(class) = self.class else {
            return false;
        };
        let narrows = self.access == Access::Protected;
        let mut imported = false;
        all_nodes(tree.root_node(), |n| {
            // The caller has counted the declarations that are types.
            if !is_name(n, self.src, class) || n.kind() == "type_identifier" {
                return true;
            }
            if n.parent().is_some_and(|p| p.kind() == "import_specifier") {
                return !is_home && !std::mem::replace(&mut imported, true);
            }
            (is_read(n) || is_class_read(n)) && !(narrows && self.may_narrow(n))
        })
    }

    /// `None` if `scope` itself has no parameter, `const` or `let` called
    /// `name`; otherwise whether that certainly holds the class all through
    /// the scope, and how we know. A binding of another form counts as another
    /// mention there.
    fn binding(&self, scope: Node, name: &str) -> Option<Receiver> {
        let named = |n: Node, field: &str| {
            n.child_by_field_name(field).is_some_and(|id| {
                id.kind() == "identifier" && self.src.get(id.byte_range()) == Some(name)
            })
        };
        let (binding, field) = match scope.kind() {
            "statement_block" | "program" => children(scope)
                .into_iter()
                .filter_map(|s| match s.kind() {
                    "export_statement" => s.child_by_field_name("declaration"),
                    _ => Some(s),
                })
                .filter(|d| d.kind() == "lexical_declaration")
                .flat_map(children)
                .find(|d| d.kind() == "variable_declarator" && named(*d, "name"))
                .map(|d| (d, "name"))?,
            _ => children(scope.child_by_field_name("parameters")?)
                .into_iter()
                .find(|p| named(*p, "pattern"))
                .map(|p| (p, "pattern"))?,
        };
        let id = binding.child_by_field_name(field)?.id();
        let protected = self.access == Access::Protected;
        let receiver = if self.is_class(binding) {
            Receiver::Written
        } else if self.is_constructed(binding) {
            Receiver::Constructed
        } else {
            return Some(Receiver::Doubt);
        };
        let certain = !(protected
            && self
                .src
                .get(scope.byte_range())
                .map_or(true, |text| words(text, "instanceof") > 0))
            && all_nodes(scope, |n| {
                n.id() == id
                    || !is_name(n, self.src, name)
                    || (is_read(n) && !(protected && self.may_narrow(n)))
            });
        Some(if certain { receiver } else { Receiver::Doubt })
    }

    /// Whether `binding` is a `const` without a written type that is exactly
    /// `new K(..)`, with `K` the class's name.
    fn is_constructed(&self, binding: Node) -> bool {
        let is_const = binding.kind() == "variable_declarator"
            && binding.child_by_field_name("type").is_none()
            && binding
                .parent()
                .is_some_and(|p| node_field(p, "kind", self.src) == Some("const"));
        is_const
            && binding
                .child_by_field_name("value")
                .is_some_and(|value| self.is_new_class(value))
    }

    /// Whether `value` is exactly `new K(..)`, with `K` the class's name.
    fn is_new_class(&self, value: Node) -> bool {
        value.kind() == "new_expression"
            && value.child_by_field_name("arguments").is_some()
            && value
                .child_by_field_name("constructor")
                .is_some_and(|c| c.kind() == "identifier" && self.is_local_class(c))
    }

    /// Whether the text of `node` is the class's name in this file.
    fn is_local_class(&self, node: Node) -> bool {
        self.class
            .is_some_and(|class| self.src.get(node.byte_range()) == Some(class))
    }

    /// Whether the written type of `binding` is exactly the class: `K`, or
    /// `a.K` with `a` the namespace.
    fn is_class(&self, binding: Node) -> bool {
        let written = binding
            .child_by_field_name("type")
            .and_then(|annotation| children(annotation).into_iter().next());
        let name = written.and_then(|t| match t.kind() {
            "generic_type" => t.child_by_field_name("name"),
            _ => Some(t),
        });
        name.is_some_and(|n| match n.kind() {
            "type_identifier" => self.is_local_class(n),
            "nested_type_identifier" => {
                self.namespace.is_some_and(|namespace| {
                    n.child_by_field_name("module").is_some_and(|m| {
                        m.kind() == "identifier" && self.src.get(m.byte_range()) == Some(namespace)
                    })
                }) && node_field(n, "name", self.src) == Some(self.exported)
            }
            _ => false,
        })
    }

    /// Whether the read `node` of a variable may make TypeScript take it for a
    /// subclass: a function it is passed to may be a type guard, and so may a
    /// method called on it, perhaps an inherited one of a file that is not
    /// here. Comparing the variable or its `constructor` narrows it too.
    fn may_narrow(&self, node: Node) -> bool {
        let (_, Some(parent)) = outermost(node) else {
            return true;
        };
        match parent.kind() {
            "arguments" | "binary_expression" | "subscript_expression" => true,
            "member_expression" => match node_field(parent, "property", self.src) {
                Some("constructor") => true,
                property => property != Some(self.member) && is_called(parent),
            },
            // The grammar reads `!k!.isS()` as `(!k)!.isS()`.
            _ => parent
                .parent()
                .is_some_and(|p| p.kind() == "non_null_expression"),
        }
    }
}

/// Whether the member access `node` is what a call calls.
fn is_called(node: Node) -> bool {
    let (node, parent) = outermost(node);
    parent.is_some_and(|p| p.kind() == "call_expression" && is_field(p, "function", node))
}

/// Whether `node`, a mention of a variable, only reads it: it is no other
/// binding of the name, and no assignment.
fn is_read(node: Node) -> bool {
    if node.kind() == "shorthand_property_identifier" {
        return true;
    }
    if node.kind() != "identifier" {
        return false;
    }
    let (node, Some(parent)) = outermost(node) else {
        return false;
    };
    match parent.kind() {
        "member_expression" | "subscript_expression" => is_field(parent, "object", node),
        "assignment_expression" => is_field(parent, "right", node),
        "variable_declarator" => is_field(parent, "value", node),
        "arrow_function" => is_field(parent, "body", node),
        "arguments"
        | "return_statement"
        | "expression_statement"
        | "binary_expression"
        | "unary_expression"
        | "ternary_expression"
        | "template_substitution"
        | "jsx_expression"
        | "type_query" => true,
        _ => false,
    }
}

/// Whether `node`, a mention of a class, reads it in one of the places that
/// [`is_read`] leaves out.
fn is_class_read(node: Node) -> bool {
    let (node, Some(parent)) = outermost(node) else {
        return false;
    };
    match parent.kind() {
        "new_expression" => is_field(parent, "constructor", node),
        "export_specifier" => is_field(parent, "name", node),
        "extends_clause"
        | "pair"
        | "required_parameter"
        | "optional_parameter"
        | "public_field_definition" => is_field(parent, "value", node),
        "array" | "as_expression" => true,
        _ => false,
    }
}

/// Whether the `this` of the function `node` may be the class: it declares a
/// `this` parameter, or is a function expression or method, which can get its
/// `this` from the type or the object it is assigned to.
fn may_bind_this(node: Node) -> bool {
    match node.kind() {
        "function_expression" | "generator_function" | "method_definition" => true,
        "function_declaration" | "generator_function_declaration" => node
            .child_by_field_name("parameters")
            .into_iter()
            .flat_map(children)
            .any(|p| {
                p.child_by_field_name("pattern")
                    .is_some_and(|n| n.kind() == "this")
            }),
        _ => false,
    }
}

/// `node` with the parentheses and `!` around it, and the parent of that.
fn outermost(mut node: Node) -> (Node, Option<Node>) {
    loop {
        match node.parent() {
            Some(p) if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") => {
                node = p;
            }
            parent => return (node, parent),
        }
    }
}

/// Whether `node` is `name` as a value, or the name of a class, which the
/// grammar makes a type.
fn is_name(node: Node, src: &str, name: &str) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node.parent().is_some_and(|p| {
            (is_class_declaration(p) || p.kind() == "class") && is_field(p, "name", node)
        }),
        _ => false,
    };
    kind && src.get(node.byte_range()) == Some(name)
}

/// Whether `test` holds for `root` and every node under it. Iterative: deep
/// trees must not overflow the stack.
fn all_nodes<'t>(root: Node<'t>, mut test: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut cursor = root.walk();
    loop {
        if !test(cursor.node()) {
            return false;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return true;
            }
        }
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| n.kind() != "comment")
        .collect()
}

/// Whether the module exports its own class `name` under that name; with
/// `value`, not only as a type.
fn exports(tree: &Tree, src: &str, name: &str, value: bool) -> bool {
    let fits = |node: Node| !value || child(node, "type").is_none();
    children(tree.root_node()).into_iter().any(|statement| {
        statement.kind() == "export_statement"
            && statement.child_by_field_name("source").is_none()
            && child(statement, "default").is_none()
            && fits(statement)
            && children(statement).into_iter().any(|part| {
                if part.kind() == "export_clause" {
                    children(part).into_iter().any(|spec| {
                        spec.child_by_field_name("alias").is_none()
                            && node_field(spec, "name", src) == Some(name)
                            && fits(spec)
                    })
                } else {
                    is_class_declaration(part) && node_field(part, "name", src) == Some(name)
                }
            })
    })
}

/// The local names the file's top-level `import { name }` and `import { name
/// as local }` bind, each with the module it comes from and whether it is
/// imported only as a type.
fn imports<'s>(tree: &Tree, src: &'s str, name: &str) -> Vec<(&'s str, &'s str, bool)> {
    let mut out = Vec::new();
    for statement in children(tree.root_node()) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let source = statement.child_by_field_name("source");
        let (Some(source), Some(clause)) = (
            source.and_then(|s| plain_string(s, src)),
            child(statement, "import_clause"),
        ) else {
            continue;
        };
        let Some(named) = child(clause, "named_imports") else {
            continue;
        };
        for spec in children(named) {
            let Some(imported) = node_field(spec, "name", src).filter(|n| *n == name) else {
                continue;
            };
            let local = node_field(spec, "alias", src).unwrap_or(imported);
            let type_only = [statement, spec]
                .iter()
                .any(|n| child(*n, "type").is_some());
            out.push((local, source, type_only));
        }
    }
    out
}

/// The local names the file's top-level `import * as local` bind, each with the
/// module it stands for.
fn namespaces<'s>(tree: &Tree, src: &'s str) -> Vec<(&'s str, &'s str)> {
    let mut out = Vec::new();
    for statement in children(tree.root_node()) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        let local = child(statement, "import_clause")
            .and_then(|clause| child(clause, "namespace_import"))
            .and_then(|namespace| child(namespace, "identifier"))
            .and_then(|id| src.get(id.byte_range()));
        if let (Some(source), Some(local)) = (source, local) {
            out.push((local, source));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::analyze;

    const BASE_K: &str = "export class K {\n  run() {}\n}\n";
    const PRIVATE_K: &str = "export class K {\n  private run() {}\n}\n";
    const USE: &str = "import { K } from './k';\nexport const f = (k: K) => k.run();\n";

    /// The names left after the text gate, when ours has `ours` in `k.ts` and
    /// theirs has `theirs` in `b.ts`.
    fn gate(ours: &str, theirs: &str) -> Vec<String> {
        gate_from(BASE_K, ours, theirs)
    }

    fn gate_from(base: &str, ours: &str, theirs: &str) -> Vec<String> {
        let ts = Language::TypeScript;
        let files = [
            analyze(ts, Some("k.ts"), [base, ours, base, ours]).unwrap(),
            analyze(ts, Some("b.ts"), ["", "", theirs, theirs]).unwrap(),
        ];
        candidates(&files, &files[0], MergeSide::Ours)
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    /// Nothing but text is read until this gate finds a name.
    #[test]
    fn the_text_gate_is_empty_without_the_change() {
        assert_eq!(gate(PRIVATE_K, USE), ["run"]);
        let none: [&str; 0] = [];
        assert_eq!(gate(BASE_K, USE), none, "unchanged");
        let edited = BASE_K.replace("{}", "{ go(); }");
        assert_eq!(gate(&edited, USE), none, "no modifier");
        let unrelated = BASE_K.replace("run() {}", "run() {}\n  private other() {}");
        assert_eq!(gate(&unrelated, USE), none, "another member");
        assert_eq!(gate(PRIVATE_K, "export const running = 1;\n"), none);
        assert_eq!(gate(PRIVATE_K, ""), none, "no use");
        for using in [
            "import { K } from './k';\nconst k = new K();\nk.run();\n",
            "import { K } from './k';\nnew K().run();\n",
            "import * as a from './k';\nexport const f = (k: a.K) => k.run();\n",
        ] {
            assert_eq!(gate(PRIVATE_K, using), ["run"], "{using}");
            assert_eq!(gate(&edited, using), none, "{using}");
        }

        let base = BASE_K.replace("run", "static run");
        let private = base.replace("static", "private static");
        let call = "import { K } from './k';\nK.run();\n";
        assert_eq!(gate_from(&base, &private, call), ["run"]);
        assert_eq!(gate_from(&base, &base, call), none, "unchanged static");
        let edited = base.replace("{}", "{ go(); }");
        assert_eq!(gate_from(&base, &edited, call), none, "static body");
        let edited = private.replace("{}", "{ go(); }");
        assert_eq!(gate_from(&private, &edited, call), none, "private body");
    }

    #[test]
    fn modified_names_skip_other_modifiers() {
        for (text, name) in [
            ("private run() {}", Some("run")),
            ("protected static async *run() {}", Some("run")),
            ("private override readonly $a = 1", Some("$a")),
            ("private get run() {}", Some("run")),
            ("private get() {}", Some("get")),
            ("private\n  run() {}", Some("run")),
            ("private ['run']() {}", None),
            ("private", None),
            ("myprivate run() {}", None),
            ("private été() {}", Some("été")),
        ] {
            let found: Vec<&str> = modified_names(text).into_keys().collect();
            assert_eq!(found, name.into_iter().collect::<Vec<_>>(), "{text}");
        }
    }
}
