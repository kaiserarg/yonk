//! Part of check 5, [`FindingKind::MissingField`]: one side makes a
//! TypeScript class abstract, or its constructor private or protected, and the
//! other side adds a `new K()` of it (bead yonk-45ji2). Git merges this clean
//! and the result does not compile. After a constructor became private, that
//! also goes for a new class that extends exactly `K` outside `K` itself (bead
//! yonk-1lp83.369); what is said of a `new` below holds for its `extends` too.
//!
//! The `new` is in the file that declares the class or in one that imports it
//! by name, as the default, or as a member of a namespace (`import * as a`,
//! then `new a.K()` or `new a.default()`). The name may be another one that
//! the module exports the class under (`export { K as L }`, then `new L()`),
//! and a default class with a private or protected constructor needs no name
//! (`export default class { .. }`). A finding here can make the merge driver
//! refuse a clean merge, so every doubt means no finding:
//!
//! - The class is top-level, is the only one of its name in its file, and was
//!   open in base and on the side that adds the `new`.
//! - Every mention of the name in the file with the `new` is on a short list
//!   of uses that can't give it another meaning there ([`count_new`]). For a
//!   namespace that goes for its local name ([`count_new_in`]).
//! - A class exported under another name is exported only once, and so is
//!   that name ([`Exported::renamed`]).
//! - The import is a relative path that names one file of the merge.
//! - The file turns off no type errors (`@ts-ignore` and the like).
//!
//! `new K()` inside `K` is fine with a private or protected constructor, but
//! not when `K` is abstract. A protected one also allows it in a class that
//! extends `K`; a class that extends anything else may do so indirectly, so a
//! file with a `new K()` in one is not judged ([`is_allowed`]).
//!
//! Limits: `export default abstract class { .. }` without a name is not seen,
//! as the grammar can't parse it and the file never gets here. Nor are
//! `new a.L()` through a namespace for `export { K as L }`, a second name of a
//! class exported twice, barrel files and other re-exports, path aliases, a
//! file that imports itself, a protected constructor made private and files
//! outside the merge. Nor is a `new` through a
//! namespace that the file also uses as a whole (`f(a)`) or shadows, or a
//! protected class's `new` inside a class that extends something else.
//! JavaScript callers are not reported: the modifiers are gone at run time.
//! Of the classes that extend `K`, those of a class that is abstract as well
//! are not seen, nor `extends (K)`, `extends mixin(K)` and declaration files,
//! which `skipLibCheck` leaves unchecked. A file that adds both a `new` and a
//! subclass gets one finding, which names only the `new`.
//!
//! Which class changed is read from the entities, so a merge without such a
//! change walks no tree and parses nothing again.

use super::keys_ecma::resolves_to;
use super::{
    def_texts, mentions, node_field, plain_string, strip_dup_suffix, uses_ts, FileAnalysis,
    Finding, FindingKind, MergeSide, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::collections::BTreeSet;
use std::ops::AddAssign;
use tree_sitter::{Node, Tree};

/// The entity name of a default export without a name of its own, and the name
/// the default is exported under. No class can be called that.
const DEFAULT: &str = "default";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in candidates(files, f, side) {
                let target = Target { files, home, name };
                target.check(side, out);
            }
        }
    }
}

/// Whether `lang` checks `abstract`, `private` and `protected`.
fn is_typed(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// The classes of `f` that `side` may have closed while the other side added
/// a `new` or a subclass of them, judged by the texts alone.
fn candidates<'a>(files: &[FileAnalysis], f: &FileAnalysis<'a>, side: MergeSide) -> Vec<&'a str> {
    let (x, y) = (side.version(), side.other().version());
    let closes = |v: usize| {
        ["abstract", "private", "protected"]
            .iter()
            .any(|word| f.src[v].contains(word))
    };
    if !is_typed(f.lang)
        || f.src[x] == f.src[BASE]
        || !closes(x)
        || !closes(MERGED)
        || !(0..4).all(|v| f.tree_ok(v))
    {
        return Vec::new();
    }
    // `private` is whether a class may extend it no more.
    let may_add = |name: &str, private: bool| {
        // A default import can give the class any name.
        let default = mentions(f.src[MERGED], DEFAULT);
        // So can `export { K as L }`.
        let any_name = default || has_words(f.src[MERGED], &[name, "as"]);
        files.iter().any(|g| {
            let both = |word: &str| mentions(g.src[y], word) && mentions(g.src[MERGED], word);
            is_typed(g.lang)
                && g.src[y] != g.src[BASE]
                && (both("new") || (private && both("extends")))
                && (both(name) || (any_name && both("import")))
        })
    };
    // The name as a slice of the source, which outlives the entities.
    let names: BTreeSet<&'a str> = f.entities[x]
        .iter()
        .filter(|e| e.kind == EntityKind::Class)
        .filter_map(|e| {
            let name = strip_dup_suffix(&e.name);
            let text = f.src[x].get(e.span.clone())?;
            let at = text.find(name)?;
            text.get(at..at + name.len())
        })
        .collect();
    names
        .into_iter()
        .filter(|name| {
            let closed = |v: usize| {
                let constructor = format!("{name}.constructor");
                def_texts(f, v, name)
                    .iter()
                    .any(|t| has_words(t, &["abstract", "class", name]))
                    || def_texts(f, v, &constructor).iter().any(|t| {
                        has_words(t, &["private", "constructor"])
                            || has_words(t, &["protected", "constructor"])
                    })
            };
            let private = || {
                def_texts(f, x, &format!("{name}.constructor"))
                    .iter()
                    .any(|t| has_words(t, &["private", "constructor"]))
            };
            closed(x) && !closed(BASE) && may_add(name, private())
        })
        .collect()
}

/// Whether `text` has `words` in a row with only white space between them.
fn has_words(text: &str, words: &[&str]) -> bool {
    let Some((first, rest)) = words.split_first() else {
        return true;
    };
    text.match_indices(first).any(|(i, _)| {
        let mut left = text.get(i + first.len()..).unwrap_or_default();
        rest.iter().all(|word| {
            let next = left.trim_start();
            let spaced = next.len() < left.len();
            left = next.strip_prefix(word).unwrap_or_default();
            spaced && next.starts_with(word)
        })
    })
}

/// Who may create an instance of a class.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Anyone, or it is not known to be otherwise.
    Open,
    Abstract,
    /// Only the class itself.
    Private,
    /// Only the class and its subclasses.
    Protected,
}

/// The uses of a class that its [`State`] does not allow.
#[derive(Clone, Copy, Default)]
struct Uses {
    /// `new K()`.
    new: usize,
    /// `class S extends K`, only of a [`State::Private`] class.
    extends: usize,
}

impl Uses {
    fn total(self) -> usize {
        self.new + self.extends
    }
}

impl AddAssign for Uses {
    fn add_assign(&mut self, other: Self) {
        self.new += other.new;
        self.extends += other.extends;
    }
}

/// The state of the top-level class `name`, or of the default class without a
/// name for [`DEFAULT`]; `None` unless there is exactly one.
fn state(tree: &Tree, src: &str, name: &str) -> Option<State> {
    let root = tree.root_node();
    let mut c = root.walk();
    let mut classes = root
        .named_children(&mut c)
        .filter_map(|child| match child.kind() {
            "export_statement" => child
                .child_by_field_name("declaration")
                .or_else(|| child.child_by_field_name("value")),
            _ => Some(child),
        })
        .filter(|n| is_class(*n) && node_field(*n, "name", src).unwrap_or(DEFAULT) == name);
    let class = classes.next()?;
    if classes.next().is_some() {
        return None;
    }
    if class.kind() == "abstract_class_declaration" {
        return Some(State::Abstract);
    }
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    let mut access = body
        .named_children(&mut c)
        .filter(|n| {
            matches!(n.kind(), "method_definition" | "method_signature")
                && node_field(*n, "name", src) == Some("constructor")
                && !has_child(*n, "static")
        })
        .map(|constructor| accessibility(constructor, src));
    let first = access.next().flatten();
    // Overloads that disagree are an error of their own.
    let same = access.all(|other| other == first);
    Some(match first {
        Some("private") if same => State::Private,
        Some("protected") if same => State::Protected,
        _ => State::Open,
    })
}

/// The `public`, `protected` or `private` before a class member.
fn accessibility<'a>(member: Node, src: &'a str) -> Option<&'a str> {
    let mut c = member.walk();
    let modifier = member
        .children(&mut c)
        .find(|n| n.kind() == "accessibility_modifier")?;
    src.get(modifier.byte_range())
}

/// How each version of the declaring file exports the class. A side can turn a
/// named export into the default, or move the default to another class.
struct Exported<'a> {
    /// Under its own name. In base and on the closing side also if only the
    /// merge does: a `new` counted there can only prevent a finding.
    named: [bool; 4],
    /// As the default.
    default: [bool; 4],
    /// Under other names (`export { K as L }`). With the `new` and in the
    /// merge only if the module exports the class once and that name once. In
    /// base and on the closing side all of them and those of the merge, as for
    /// `named`.
    renamed: [Vec<&'a str>; 4],
    /// The closing side's version.
    closing: usize,
}

/// Class `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'a str,
}

impl<'a> Target<'_, 'a> {
    /// Report each file with a `new` or a subclass that the other side added, if
    /// `side` closed the class.
    fn check(&self, side: MergeSide, out: &mut Vec<Finding>) -> Option<()> {
        let (x, y) = (side.version(), side.other().version());
        let f = self.files.get(self.home)?;
        let state = |v: usize| state(&*f.tree(v)?, f.src[v], self.name);
        let closed = state(x).filter(|s| *s != State::Open)?;
        if state(MERGED)? != closed || state(BASE)? != State::Open || state(y)? != State::Open {
            return None;
        }
        let mut exported = Exported {
            named: [false; 4],
            default: [false; 4],
            renamed: Default::default(),
            closing: x,
        };
        for v in 0..4 {
            let names = export_names(&*f.tree(v)?, f.src[v]);
            let own = |exported: &str| names.contains(&(Some(self.name), exported));
            exported.named[v] = own(self.name);
            exported.default[v] = if self.name == DEFAULT {
                names.iter().filter(|(_, e)| *e == DEFAULT).count() == 1
            } else {
                own(DEFAULT)
            };
            exported.renamed[v] = other_names(&names, self.name, v == y || v == MERGED);
        }
        let merged_names = exported.renamed[MERGED].clone();
        for v in [BASE, x] {
            exported.named[v] |= exported.named[MERGED];
            exported.renamed[v].extend(&merged_names);
        }
        let importable = exported.named.contains(&true)
            || exported.default.contains(&true)
            || exported.renamed.iter().any(|names| !names.is_empty());
        // Over all files, so that a use which only moved is not a new one.
        let (mut before, mut after) = (0, 0);
        let mut found = Vec::new();
        for (i, g) in self.files.iter().enumerate() {
            if (i != self.home && !importable) || g.src[x] == g.src[MERGED] {
                continue;
            }
            let uses = |v: usize| self.uses(i, v, closed, &exported);
            // Without this count, a use that moved out of the file looks new.
            let breaking = uses(x)?;
            let Some(merged) = uses(MERGED) else {
                continue;
            };
            before += breaking.total();
            after += merged.total();
            // Of both kinds: a subclass in place of a `new` is as broken.
            let added = merged.total().saturating_sub(breaking.total());
            if added == 0 {
                continue;
            }
            if let (Some(using), Some(base)) = (uses(y), uses(BASE)) {
                if using.total() > base.total() {
                    // Then no other file can use the class's own name.
                    let renamed = merged_names.first().filter(|_| i != self.home);
                    let new = merged.new.saturating_sub(breaking.new).min(added);
                    let uses = if new > 0 {
                        Uses { new, extends: 0 }
                    } else {
                        Uses {
                            new: 0,
                            extends: added,
                        }
                    };
                    found.push((g.path, *renamed.unwrap_or(&self.name), uses));
                }
            }
        }
        if after <= before {
            return None;
        }
        for (path, called, uses) in found {
            // A closed constructor that also takes other arguments now.
            let reported = out.iter().any(|o| {
                o.kind == FindingKind::ArityMismatch
                    && o.path.as_deref() == path
                    && (o.symbol == self.name || o.symbol == called)
                    && o.side == Some(side)
            });
            if !reported {
                out.push(self.finding(path, side, closed, called, uses));
            }
        }
        Some(())
    }

    /// The finding for the file at `path`, which knows the class as `called`.
    /// It names the added `uses` of one kind.
    fn finding(
        &self,
        path: Option<&str>,
        side: MergeSide,
        closed: State,
        called: &str,
        uses: Uses,
    ) -> Finding {
        let class = match self.name {
            DEFAULT => "the default class".to_string(),
            name => format!("`{name}`"),
        };
        let change = match closed {
            State::Private => format!("the constructor of {class} private"),
            State::Protected => format!("the constructor of {class} protected"),
            _ => format!("{class} abstract"),
        };
        let uses = match (called, uses) {
            (DEFAULT, Uses { new: 0, extends: 1 }) => "a class that extends it".to_string(),
            (DEFAULT, Uses { new: 0, extends: n }) => format!("{n} classes that extend it"),
            (_, Uses { new: 0, extends: 1 }) => format!("a class that extends `{called}`"),
            (_, Uses { new: 0, extends: n }) => format!("{n} classes that extend `{called}`"),
            (DEFAULT, Uses { new: 1, .. }) => "a `new` of it".to_string(),
            (DEFAULT, Uses { new: n, .. }) => format!("{n} `new` expressions of it"),
            (_, Uses { new: 1, .. }) => format!("`new {called}()`"),
            (_, Uses { new: n, .. }) => format!("{n} uses of `new {called}()`"),
        };
        Finding {
            path: path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: self.name.to_string(),
            side: Some(side),
            message: format!(
                "{} made {change}, but {} added {uses}",
                side.name(),
                side.other().name(),
            ),
        }
    }

    /// How often version `v` of file `i` creates or extends the class where a
    /// `closed` one can't be; `None` if the file can't be judged.
    fn uses(&self, i: usize, v: usize, closed: State, exported: &Exported) -> Option<Uses> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        let (named, default) = (exported.named[v], exported.default[v]);
        let renamed = exported.renamed[v].as_slice();
        // A class without a name can only be used where it is imported.
        let unnamed = self.name == DEFAULT;
        let named_here = !unnamed && mentions(src, self.name);
        let imported = default || renamed.iter().any(|name| mentions(src, name));
        let used = mentions(src, "new") || (closed == State::Private && mentions(src, "extends"));
        if !is_typed(f.lang)
            || (unnamed && i == self.home)
            || !(named_here || (imported && used))
            || f.path.is_some_and(is_declaration_file)
        {
            return Some(Uses::default());
        }
        if !f.tree_ok(v) {
            return None;
        }
        let silenced = ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"]
            .iter()
            .any(|s| src.contains(s));
        if silenced && named_here {
            return None;
        }
        let tree = &*f.tree(v)?;
        if i == self.home {
            return count_new(tree, src, self.name, true, closed);
        }
        let is_import = |m: &str| (named && m == self.name) || renamed.contains(&m);
        let mut count = Uses::default();
        for (local, source) in imports(tree, src, is_import, default) {
            if self.is_home(f.path, source) {
                if silenced {
                    return None;
                }
                count += count_new(tree, src, local, false, closed)?;
            }
        }
        if src.contains('*') && used {
            // `new a.L()` is not reported, but it is there before a `new L()`.
            let before = v == BASE || v == exported.closing;
            let is_member = |m: &str| {
                (named && m == self.name)
                    || (default && m == DEFAULT)
                    || (before && renamed.contains(&m))
            };
            for (space, source) in namespaces(tree, src) {
                if self.is_home(f.path, source) {
                    if silenced {
                        return None;
                    }
                    count += count_new_in(tree, src, space, is_member, closed)?;
                }
            }
        }
        Some(count)
    }

    /// Whether `source`, imported in the file at `importer`, is the declaring
    /// file and no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        self.files.get(self.home).is_some_and(names)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }
}

/// Whether the file at `path` only declares types. It has no `new`.
fn is_declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|end| path.ends_with(end))
}

/// The `new local()` in one file that a `closed` class does not allow, and the
/// classes that extend it if it is [`State::Private`]; `None`
/// if the name may mean something else somewhere in it, such as when two
/// imports bind it. `home` is whether the file declares the class. Iterative:
/// deep trees must not overflow the stack.
fn count_new(tree: &Tree, src: &str, local: &str, home: bool, closed: State) -> Option<Uses> {
    let mut count = Uses::default();
    // The class itself binds the name in its own file.
    let mut bound = home;
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_name(node, src, local) {
            let parent = node.parent()?;
            if parent.kind() == "new_expression" && is_field(parent, "constructor", node) {
                let allowed = is_allowed(parent, src, closed, home.then_some(local))?;
                count.new += usize::from(!allowed);
            } else if closed == State::Private && is_extended(parent, node) {
                // A class inside a private one may extend it.
                let allowed = home && is_inside(parent, src, local);
                count.extends += usize::from(!allowed);
            } else if !is_harmless(node, parent, home) {
                return None;
            } else if is_import_binding(node, parent) {
                if bound {
                    return None;
                }
                bound = true;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Some(count);
            }
        }
    }
}

/// The `new space.K()` in one file that a `closed` class does not allow, and
/// the classes that extend `space.K` if it is [`State::Private`], where
/// `space` is an `import * as` of the declaring file and `is_member` tells
/// which of its members are the class. If `space` may mean something else
/// somewhere in the file, or is used as a whole, that is `None` when the file
/// has any such use through it, and otherwise none: the namespace then says
/// nothing against a use by name. Iterative, like [`count_new`].
fn count_new_in(
    tree: &Tree,
    src: &str,
    space: &str,
    is_member: impl Fn(&str) -> bool,
    closed: State,
) -> Option<Uses> {
    let mut count = Uses::default();
    let mut bound = false;
    // Whether `space` has a use that isn't understood, and whether anything
    // may be created or extended through it, as in `new a["K"]()`.
    let (mut unclear, mut created) = (false, false);
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "new_expression" {
            created |= node_field(node, "constructor", src).is_some_and(|c| mentions(c, space));
        }
        if closed == State::Private && node.kind() == "extends_clause" {
            created |= node_field(node, "value", src).is_some_and(|c| mentions(c, space));
        }
        if is_name(node, src, space) {
            let parent = node.parent()?;
            match parent.kind() {
                "namespace_import" if !bound => bound = true,
                "member_expression" if is_field(parent, "object", node) => {
                    let around = parent.parent()?;
                    let of_class = || node_field(parent, "property", src).is_some_and(&is_member);
                    if around.kind() == "new_expression"
                        && is_field(around, "constructor", parent)
                        && of_class()
                    {
                        let allowed = is_allowed(around, src, closed, None)?;
                        count.new += usize::from(!allowed);
                    } else if closed == State::Private && is_extended(around, parent) && of_class()
                    {
                        count.extends += 1;
                    }
                }
                // The types `a.K` and `a.b.K`.
                "nested_type_identifier" if is_field(parent, "module", node) => {}
                "nested_identifier" if is_field(parent, "object", node) => {}
                _ => unclear = true,
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                if unclear || !bound {
                    return (!created).then_some(Uses::default());
                }
                return Some(count);
            }
        }
    }
}

/// Whether a `closed` class allows the expression `new`, which creates it;
/// `None` if that is not sure. `home` is the name of the class in the file that
/// declares it.
fn is_allowed(new: Node, src: &str, closed: State, home: Option<&str>) -> Option<bool> {
    if closed == State::Abstract {
        return Some(false);
    }
    if home.is_some_and(|name| is_inside(new, src, name)) {
        return Some(true);
    }
    if closed == State::Private {
        return Some(false);
    }
    let created = node_field(new, "constructor", src)?;
    let mut sure = true;
    for class in std::iter::successors(new.parent(), |n| n.parent()).filter(|n| is_class(*n)) {
        match superclass(class, src) {
            Some(parent) if parent == created => return Some(true),
            // It may extend the class through another one.
            Some(_) => sure = false,
            // An interface of the same name can also give it a base type.
            None => {
                let merges = |name| has_words(src, &["interface", name]);
                sure &= !node_field(class, "name", src).is_some_and(merges);
            }
        }
    }
    sure.then_some(false)
}

/// Whether `node` is exactly what a class with the clause `parent` extends.
fn is_extended(parent: Node, node: Node) -> bool {
    parent.kind() == "extends_clause" && is_field(parent, "value", node)
}

/// What `class` extends, as it is written there.
fn superclass<'a>(class: Node, src: &'a str) -> Option<&'a str> {
    let mut c = class.walk();
    let heritage = class
        .named_children(&mut c)
        .find(|n| n.kind() == "class_heritage")?;
    let mut c = heritage.walk();
    let clause = heritage
        .named_children(&mut c)
        .find(|n| n.kind() == "extends_clause")?;
    // Text that names no class if the grammar has no such field.
    Some(node_field(clause, "value", src).unwrap_or_default())
}

/// Whether an import gives the name `node` its meaning in this file.
fn is_import_binding(node: Node, parent: Node) -> bool {
    match parent.kind() {
        "import_clause" => true,
        "import_specifier" => {
            is_field(parent, "alias", node) || parent.child_by_field_name("alias").is_none()
        }
        _ => false,
    }
}

/// Whether the mention `node` of the class surely leaves its name alone.
fn is_harmless(node: Node, parent: Node, home: bool) -> bool {
    match node.kind() {
        "shorthand_property_identifier" => return true, // `{ K }` only reads it.
        // The class itself: `state` found one at the top level.
        "type_identifier" => return home && is_top_level(parent),
        "identifier" => {}
        _ => return false,
    }
    match parent.kind() {
        "variable_declarator" => is_field(parent, "value", node),
        "assignment_expression" => is_field(parent, "right", node),
        "call_expression"
        | "new_expression"
        | "import_clause"
        | "import_specifier"
        | "export_specifier"
        | "export_statement"
        | "extends_clause"
        | "class_heritage"
        | "arguments"
        | "array"
        | "pair"
        | "return_statement"
        | "member_expression"
        | "binary_expression"
        | "ternary_expression"
        | "parenthesized_expression"
        | "as_expression"
        | "type_query" => true,
        _ => false,
    }
}

/// Whether `node` is in the class called `name`.
fn is_inside(node: Node, src: &str, name: &str) -> bool {
    std::iter::successors(node.parent(), |n| n.parent())
        .any(|n| is_class(n) && node_field(n, "name", src) == Some(name))
}

/// Whether `node` is `name` as a value, or the name of a class, which
/// TypeScript's grammar makes a type.
fn is_name(node: Node, src: &str, name: &str) -> bool {
    let kind = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node
            .parent()
            .is_some_and(|p| is_class(p) && is_field(p, "name", node)),
        _ => false,
    };
    kind && src.get(node.byte_range()) == Some(name)
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration" | "class"
    ) && node.is_named()
}

/// Whether the declaration `node` is a statement of the module, exported or
/// not.
fn is_top_level(node: Node) -> bool {
    let around = match node.parent() {
        Some(e) if e.kind() == "export_statement" => e.parent(),
        around => around,
    };
    around.is_some_and(|p| p.kind() == "program")
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

/// What the module exports, each as the class or name of its own that it is,
/// if that is clear, and the name it is exported under. Types and re-exports
/// have only the latter. For a declaration whose names aren't clear, such as a
/// destructuring one, that is a text which mentions them.
fn export_names<'a>(tree: &Tree, src: &'a str) -> Vec<(Option<&'a str>, &'a str)> {
    let mut out = Vec::new();
    let text = |n: Node| src.get(n.byte_range());
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "export_statement" {
            continue;
        }
        let own =
            statement.child_by_field_name("source").is_none() && !has_child(statement, "type");
        let declaration = statement.child_by_field_name("declaration");
        let class = declaration
            .filter(|d| own && is_class(*d))
            .and_then(|d| node_field(d, "name", src));
        if has_child(statement, DEFAULT) {
            let value = statement
                .child_by_field_name("value")
                .filter(|n| own && n.kind() == "identifier")
                .and_then(text);
            out.push((class.or(value), DEFAULT));
            continue;
        }
        if let Some(declaration) = declaration {
            if let Some(name) = node_field(declaration, "name", src) {
                out.push((class, name));
                continue;
            }
            let before = out.len();
            let mut c = declaration.walk();
            for part in declaration.named_children(&mut c) {
                out.extend(node_field(part, "name", src).map(|name| (None, name)));
            }
            if out.len() == before {
                out.extend(text(declaration).map(|all| (None, all)));
            }
            continue;
        }
        let mut c = statement.walk();
        for part in statement.named_children(&mut c) {
            if part.kind() == "namespace_export" {
                out.extend(text(part).map(|all| (None, all)));
            }
            if part.kind() != "export_clause" {
                continue;
            }
            let mut c = part.walk();
            for spec in part.named_children(&mut c) {
                let Some(name) = node_field(spec, "name", src) else {
                    continue;
                };
                let alias = spec.child_by_field_name("alias");
                // `K as "any text"` is not followed.
                let clear = own && !has_child(spec, "type");
                let clear = clear && !alias.is_some_and(|a| a.kind() == "string");
                let exported = alias.and_then(text).unwrap_or(name);
                out.push((clear.then_some(name), exported));
            }
        }
    }
    out
}

/// The names other than its own and the default that a module with these
/// [`export_names`] exports its class `name` under. If `once`, none unless it
/// exports the class once and nothing else under that name.
fn other_names<'a>(names: &[(Option<&'a str>, &'a str)], name: &str, once: bool) -> Vec<&'a str> {
    let of_class = || names.iter().filter(|(local, _)| *local == Some(name));
    if once && of_class().count() != 1 {
        return Vec::new();
    }
    of_class()
        .map(|(_, exported)| *exported)
        .filter(|e| *e != name && *e != DEFAULT)
        .filter(|e| !once || names.iter().filter(|(_, n)| mentions(n, e)).count() == 1)
        .collect()
}

/// The local names a file's imports bind to a value, each with the module it
/// comes from: `import { name }` and `import { name as local }` if
/// `is_import(name)`, `import local` and `import { default as local }` if `default`.
fn imports<'a>(
    tree: &Tree,
    src: &'a str,
    is_import: impl Fn(&str) -> bool,
    default: bool,
) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            if clause.kind() != "import_clause" {
                continue;
            }
            let mut c = clause.walk();
            for part in clause.named_children(&mut c) {
                if part.kind() == "identifier" {
                    let local = src.get(part.byte_range()).filter(|_| default);
                    out.extend(local.map(|l| (l, source)));
                    continue;
                }
                let mut c = part.walk();
                for spec in part.named_children(&mut c) {
                    if spec.kind() != "import_specifier" || has_child(spec, "type") {
                        continue;
                    }
                    let imported = node_field(spec, "name", src);
                    let alias = node_field(spec, "alias", src);
                    let local = if default && imported == Some(DEFAULT) {
                        alias
                    } else if imported.is_some_and(&is_import) {
                        alias.or(imported)
                    } else {
                        None
                    };
                    out.extend(local.map(|l| (l, source)));
                }
            }
        }
    }
    out
}

/// The local names a file's `import * as local` bind, each with the module it
/// comes from. Not those of types only.
fn namespaces<'a>(tree: &Tree, src: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" || has_child(statement, "type") {
            continue;
        }
        let Some(source) = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
        else {
            continue;
        };
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for space in clause.named_children(&mut c) {
                if space.kind() != "namespace_import" {
                    continue;
                }
                let mut c = space.walk();
                let local = space
                    .named_children(&mut c)
                    .find(|n| n.kind() == "identifier")
                    .and_then(|n| src.get(n.byte_range()));
                out.extend(local.map(|l| (l, source)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `k.ts` from `base` to
    /// `theirs` and ours adds the file `user`, and how many parses they took.
    fn check(base: &str, theirs: &str, user: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "k.ts",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: user,
                theirs: "",
                merged: user,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &mut out);
        (out.len(), parses() - before)
    }

    const NEW: &str = "import { K } from \"./k\";\n\nexport const k = new K();\n";
    const EXTENDS: &str = "import { K } from \"./k\";\n\nexport class S extends K {}\n";

    #[test]
    fn a_subclass_parses_nothing_unless_a_constructor_became_private() {
        let open = "export class K {\n  constructor() {}\n  a = 1;\n}\n";
        let private = open.replace("constructor", "private constructor");
        for (name, base, theirs) in [
            ("a method body", open, open.replace("{}", "{ go(); }")),
            ("abstract", open, open.replace("class", "abstract class")),
            ("protected", open, private.replace("private", "protected")),
            ("private before", &private, private.replace('1', "2")),
        ] {
            assert_eq!(check(base, &theirs, EXTENDS), (0, 0), "{name}");
        }
        let (found, parses) = check(open, &private, EXTENDS);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }

    #[test]
    fn it_parses_nothing_unless_a_class_was_closed() {
        let open = "export class K {\n  a() {\n    return 1;\n  }\n}\n";
        let closed = open.replace("class", "abstract class");
        let private = "export class K {\n  private constructor() {}\n  a = 1;\n}\n";
        let protected = private.replace("private", "protected");
        let default = "export default class K {\n  a() {\n    return 1;\n  }\n}\n";
        let default_closed = default.replace("class", "abstract class");
        let renamed = "class K {\n  a() {\n    return 1;\n  }\n}\nexport { K as L };\n";
        let renamed_closed = renamed.replace("class", "abstract class");
        let unnamed = "export default class {\n  a() {\n    return 1;\n  }\n}\n";
        let unnamed_closed = "export default class {\n  private constructor() {}\n  a = 1;\n}\n";
        let beside = format!("{open}\nabstract class L {{}}\n");
        for (name, base, theirs) in [
            ("a method body", open, open.replace('1', "2")),
            ("abstract before", &closed, closed.replace('1', "2")),
            ("private before", private, private.replace('1', "2")),
            ("private body", private, private.replace("{}", "{ go(); }")),
            ("protected before", &protected, protected.replace('1', "2")),
            (
                "protected body",
                &protected,
                protected.replace("{}", "{ go(); }"),
            ),
            (
                "a protected member",
                open,
                open.replace("  a()", "  protected b = 1;\n  a()"),
            ),
            (
                "a comment with protected",
                open,
                open.replace("return", "// protected\n    return"),
            ),
            ("a default class", default, default.replace('1', "2")),
            (
                "a default class, abstract before",
                &default_closed,
                default_closed.replace('1', "2"),
            ),
            (
                "a private member of a default class",
                default,
                default.replace("  a()", "  private b = 1;\n  a()"),
            ),
            ("a renamed class", renamed, renamed.replace('1', "2")),
            (
                "a renamed class, abstract before",
                &renamed_closed,
                renamed_closed.replace('1', "2"),
            ),
            (
                "a private member of a renamed class",
                renamed,
                renamed.replace("  a()", "  private b = 1;\n  a()"),
            ),
            ("an unnamed default", unnamed, unnamed.replace('1', "2")),
            (
                "an unnamed default, private before",
                unnamed_closed,
                unnamed_closed.replace('1', "2"),
            ),
            (
                "a private member of an unnamed default",
                unnamed,
                unnamed.replace("  a()", "  private b = 1;\n  a()"),
            ),
            ("another class", &beside, beside.replace('1', "2")),
            ("another class closed", open, beside.clone()),
            (
                "a private member",
                open,
                open.replace("  a()", "  private b = 1;\n  a()"),
            ),
            (
                "a comment",
                open,
                open.replace("return", "// abstract, private\n    return"),
            ),
        ] {
            assert_eq!(check(base, &theirs, NEW), (0, 0), "{name}");
        }
        let (found, parses) = check(open, &closed, NEW);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }
}
