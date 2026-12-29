//! Part of check 4, [`FindingKind::ArityMismatch`]: one side changes how many
//! arguments the constructor of a TypeScript class takes, and the other side
//! adds a subclass that calls `super(..)` with a count that fitted before
//! (bead yonk-1lp83.211). Git merges this clean and the result does not
//! compile.
//!
//! Reported is a `super(..)` in the constructor of a class that `extends K`,
//! where `K` is declared in the same file or imported by name, as the default,
//! or as a member of a namespace (`import * as a`, then `extends a.K` or
//! `extends a.default`). There is one finding per file, for its first such
//! call. A finding here can make the merge driver refuse a clean merge, so
//! every doubt means no finding:
//!
//! - The class is top-level and the only one of its name in its file, with one
//!   constructor of its own: no overloads, and not a private one. Its
//!   parameters are the base's on the side that adds the call, and the
//!   changed ones in the merge ([`arity`]).
//! - No parameter may be of type `void`, which a caller can leave out, and a
//!   rest parameter is an array, not a tuple.
//! - The call has no spread, and `extends` names the class itself: a call or
//!   any other expression there says nothing.
//! - Every mention of the name in the file with the call is on a short list of
//!   uses that can't give it another meaning there ([`mention`]).
//! - The import is a relative path that names one file of the merge. When that
//!   is a directory's index file, no file outside the merge may win over it.
//! - The file turns off no type errors (`@ts-ignore` and the like).
//! - The side that changed the constructor has no such call left itself.
//!
//! Limits: inherited, implicit and newly added constructors, a subclass without
//! a `super(..)` of its own, default-exported classes without a name, a class
//! exported under another name (`export { K as L }`), re-exports, path aliases,
//! `declare`d and nested base classes, JavaScript, and files outside the merge
//! are not seen. A parameter whose type is an alias of `void` is not
//! recognised as one that can be left out.
//!
//! # An `override` without a target
//!
//! Part of check 1, [`FindingKind::BrokenReference`]: one side renames or
//! removes a method, field or accessor of the class `K`, and the other adds
//! `override run()` to a class that `extends K` (bead yonk-1lp83.404). The
//! written `override` makes this an error under any tsconfig. The rules above
//! for the class's name, its imports and `extends` hold here as well, there is
//! one finding per file and member, and none if the name-only check already
//! reported the member in that file. Besides:
//!
//! - The member is gone from `K` and from every class above it, all of them in
//!   `K`'s file ([`presence`]). A base class from elsewhere, a mixin, an
//!   interface of the same name, an index signature, and a computed or quoted
//!   member name all leave doubt, and so does a file that is no module.
//! - The member was neither static nor private, and the override fitted its
//!   kind on the side that added it.
//! - No merged file that names the class or the member has the word `declare`,
//!   `module` or `global`: it might add the member to the class.
//!
//! Limits: only a direct `extends K` is seen, not a subclass of a subclass, and
//! only a base chain within one file. Static members, an `override` on a
//! constructor's parameter, a member that was a constructor's parameter, the
//! names every object has (`toString`), and an augmentation of the class in a
//! file outside the merge are not seen.
//!
//! # Cost
//!
//! Which constructor changed is read from the entities' headers, and which
//! member is gone from their names. A merge without such a change, or in which
//! the other side changed no file with the words such a use needs, walks no
//! tree and parses nothing again.

use super::arity::{js_param_list, ParamRole};
use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    count, def_texts, mentions, node_field, plain_string, strip_dup_suffix, uses_ts, walk,
    FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use crate::entity_diff::header;
use crate::Language;
use std::collections::BTreeSet;
use tree_sitter::{Node, Tree};

/// A finding with the files that must not exist for it to hold.
type Found = (Finding, BTreeSet<String>);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut found = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in candidates(files, f, side) {
                check(files, home, name, side, &mut found);
            }
            for (class, member) in removed_members(files, f, side) {
                check_member(files, opaque, home, class, member, side, &mut found);
            }
        }
    }
    if found.is_empty() {
        return;
    }
    for finding in not_shadowed(files, repo, found) {
        // In a class that is no entity of its own, as one in an expression, the
        // name-only check sees the member's name as a use.
        let known = finding.kind == FindingKind::BrokenReference
            && out.iter().any(|f| {
                f.kind == finding.kind
                    && f.path == finding.path
                    && f.symbol == finding.symbol
                    && f.side == finding.side
            });
        if !known {
            out.push(finding);
        }
    }
}

/// Whether `lang` checks the number of arguments.
fn is_typed(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// The classes of `f` whose constructor `side` may have given other parameters
/// while the other side added a `super(..)`, judged by the texts alone.
fn candidates<'f>(
    files: &[FileAnalysis],
    f: &'f FileAnalysis,
    side: MergeSide,
) -> BTreeSet<&'f str> {
    let (x, y) = (side.version(), side.other().version());
    if !is_typed(f.lang) || f.src[x] == f.src[BASE] || !(0..4).all(|v| f.tree_ok(v)) {
        return BTreeSet::new();
    }
    let changed = |name: &str| {
        let constructor = format!("{name}.constructor");
        let (before, after) = (
            def_texts(f, BASE, &constructor),
            def_texts(f, x, &constructor),
        );
        let ([before], [after]) = (before.as_slice(), after.as_slice()) else {
            return false;
        };
        before != after && sketch(&header(f.lang, before)) != sketch(&header(f.lang, after))
    };
    let may_extend = |name: &str| {
        // A default import can give the class any name.
        let default = mentions(f.src[MERGED], "default");
        files.iter().any(|g| {
            let both = |word: &str| mentions(g.src[y], word) && mentions(g.src[MERGED], word);
            is_typed(g.lang)
                && g.src[y] != g.src[BASE]
                && both("super")
                && both("extends")
                && (default || both(name))
        })
    };
    f.entities[x]
        .iter()
        .filter_map(|e| strip_dup_suffix(&e.name).strip_suffix(".constructor"))
        .filter(|name| changed(name) && may_extend(name))
        .collect()
}

/// Names that every object has, so that an `override` of them may be fine
/// without a member in the class; and the constructor.
const NOT_MEMBERS: [&str; 7] = [
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
];

/// The members, with their classes, that `side` removed from `f` while the
/// other side may have added an `override` of them, judged by the entities'
/// names and the texts alone.
fn removed_members<'f>(
    files: &[FileAnalysis],
    f: &'f FileAnalysis,
    side: MergeSide,
) -> BTreeSet<(&'f str, &'f str)> {
    let (x, y) = (side.version(), side.other().version());
    if !is_typed(f.lang) || f.src[x] == f.src[BASE] || !(0..4).all(|v| f.tree_ok(v)) {
        return BTreeSet::new();
    }
    let gone = |class: &str, member: &str| {
        [x, MERGED].into_iter().all(|v| {
            let has = |name: &str| count(&f.defs[v], name) > 0;
            has(class)
                && !["", "get ", "set "]
                    .iter()
                    .any(|kind| has(&format!("{class}.{kind}{member}")))
        })
    };
    let may_override = |class: &str, member: &str| {
        // A default import can give the class any name.
        let default = mentions(f.src[MERGED], "default");
        files.iter().any(|g| {
            let both = |word: &str| mentions(g.src[y], word) && mentions(g.src[MERGED], word);
            is_typed(g.lang)
                && g.src[y] != g.src[BASE]
                && both("override")
                && both("extends")
                && both(member)
                && (default || both(class))
        })
    };
    f.defs[BASE]
        .keys()
        .filter_map(|name| {
            let (class, member) = name.split_once('.')?;
            let member = member
                .strip_prefix("get ")
                .or_else(|| member.strip_prefix("set "))
                .unwrap_or(member);
            Some((class, member))
        })
        .filter(|&(class, member)| {
            is_identifier(class)
                && is_identifier(member)
                && !NOT_MEMBERS.contains(&member)
                && gone(class, member)
                && may_override(class, member)
        })
        .collect()
}

fn is_identifier(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// What a constructor's header shows of its number of parameters: the commas
/// between them, the `?`, `=` and `...`, and whether there are any at all.
/// Headers with an equal sketch may differ in names and types only.
fn sketch(header: &str) -> ([usize; 4], bool) {
    let list = header.split_once('(').map_or("", |(_, rest)| rest);
    let list = list.rsplit_once(')').map_or(list, |(list, _)| list).trim();
    let list = list.strip_suffix(',').unwrap_or(list);
    let count = |sign: &str| list.matches(sign).count();
    (
        [count(","), count("?"), count("="), count("...")],
        list.is_empty(),
    )
}

/// How many arguments a constructor takes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Arity {
    min: usize,
    /// `None` with a rest parameter.
    max: Option<usize>,
}

impl Arity {
    fn accepts(self, n: usize) -> bool {
        n >= self.min && !self.max.is_some_and(|max| n > max)
    }

    /// `2 arguments`, `1 to 2 arguments`, `at least 1 argument`.
    fn describe(self) -> String {
        match self.max {
            Some(max) if max == self.min => arguments(max),
            Some(max) => format!("{} to {}", self.min, arguments(max)),
            None if self.min == 0 => "any number of arguments".to_string(),
            None => format!("at least {}", arguments(self.min)),
        }
    }
}

fn arguments(n: usize) -> String {
    match n {
        0 => "no arguments".to_string(),
        1 => "1 argument".to_string(),
        n => format!("{n} arguments"),
    }
}

/// The top-level class `name`, if there is exactly one.
fn top_level_class<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Node<'t>> {
    let root = tree.root_node();
    let mut c = root.walk();
    let mut classes = root
        .named_children(&mut c)
        .filter_map(|child| match child.kind() {
            "export_statement" => child.child_by_field_name("declaration"),
            _ => Some(child),
        })
        .filter(|n| is_class(*n) && node_field(*n, "name", src) == Some(name));
    let class = classes.next()?;
    classes.next().is_none().then_some(class)
}

/// What the constructor of the top-level class `name` takes; `None` unless
/// that is certain.
fn arity(tree: &Tree, src: &str, name: &str) -> Option<Arity> {
    let class = top_level_class(tree, src, name)?;
    // `class K<T = void>` may make a parameter of type `T` optional.
    if node_field(class, "type_parameters", src).is_some_and(|t| mentions(t, "void")) {
        return None;
    }
    let body = class.child_by_field_name("body")?;
    let mut constructor = None;
    let mut c = body.walk();
    for member in body.named_children(&mut c) {
        match node_field(member, "name", src) {
            Some("constructor") if has_child(member, "static") => {}
            Some("constructor") => {
                if member.kind() != "method_definition" || constructor.is_some() {
                    return None; // An overload.
                }
                constructor = Some(member);
            }
            Some("\"constructor\"" | "'constructor'") => return None,
            _ => {}
        }
    }
    let constructor = constructor?;
    if is_private(constructor, src) || mentions(node_field(constructor, "body", src)?, "arguments")
    {
        return None;
    }
    let (mut min, mut count, mut rest) = (0, 0, false);
    for parameter in js_param_list(constructor.child_by_field_name("parameters")?, src) {
        if rest {
            return None;
        }
        match parameter.role {
            ParamRole::Required => {
                if may_be_void(parameter.node, src) {
                    return None;
                }
                count += 1;
                min = count;
            }
            ParamRole::Optional => count += 1,
            ParamRole::Variadic => {
                // A tuple type fixes the number of arguments.
                if written_type(parameter.node).is_some_and(|t| t.kind() != "array_type") {
                    return None;
                }
                rest = true;
            }
            _ => return None,
        }
    }
    Some(Arity {
        min,
        max: (!rest).then_some(count),
    })
}

fn is_private(member: Node, src: &str) -> bool {
    let mut c = member.walk();
    let found = member.children(&mut c).any(|n| {
        n.kind() == "accessibility_modifier" && src.get(n.byte_range()) == Some("private")
    });
    found
}

/// The type a parameter is annotated with.
fn written_type(parameter: Node) -> Option<Node> {
    let annotation = parameter.child_by_field_name("type")?;
    let mut c = annotation.walk();
    let found = annotation
        .named_children(&mut c)
        .find(|n| n.kind() != "comment");
    found
}

/// Whether the type of `parameter` may include `void`, as `T | void` does. A
/// function that returns `void` is no such type.
fn may_be_void(parameter: Node, src: &str) -> bool {
    written_type(parameter)
        .filter(|t| t.kind() != "function_type")
        .and_then(|t| src.get(t.byte_range()))
        .is_some_and(|t| mentions(t, "void"))
}

/// What a member of a class is, as far as an `override` must match it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Method,
    Field,
    Accessor,
}

/// What a class has under a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// Nothing, and neither does any class above it.
    Gone,
    /// A member that a subclass may override.
    Open(Kind),
    /// A static or private member, or several of different kinds.
    Other,
}

/// What the top-level class `class`, or else the nearest class above it, has
/// under the name `member`; `None` unless that is certain.
fn presence(tree: &Tree, src: &str, class: &str, member: &str) -> Option<Presence> {
    let root = tree.root_node();
    // A script shares its names with every other one.
    if !has_child(root, "import_statement") && !has_child(root, "export_statement") {
        return None;
    }
    let mut interfaces = BTreeSet::new();
    walk(tree, |node| {
        if node.kind() == "interface_declaration" {
            interfaces.extend(node_field(node, "name", src));
        }
    });
    let mut visited = BTreeSet::new();
    let mut name = class;
    loop {
        if interfaces.contains(name) || !visited.insert(name) {
            return None;
        }
        let class = top_level_class(tree, src, name)?;
        let own = own_member(class, src, member)?;
        if own != Presence::Gone {
            return Some(own);
        }
        let Some(base) = extends_clause(class) else {
            return Some(Presence::Gone);
        };
        let value = base
            .child_by_field_name("value")
            .filter(|v| v.kind() == "identifier")?;
        name = src.get(value.byte_range())?;
    }
}

/// What `class` itself declares under the name `member`; `None` if one of its
/// members can't be read.
fn own_member(class: Node, src: &str, member: &str) -> Option<Presence> {
    let mut found = Presence::Gone;
    let mut add = |node: Node, kind: Kind| {
        let open = !has_child(node, "static") && !is_private(node, src);
        found = match found {
            Presence::Gone if open => Presence::Open(kind),
            Presence::Open(k) if open && k == kind => found,
            _ => Presence::Other,
        };
    };
    let body = class.child_by_field_name("body")?;
    let mut c = body.walk();
    for node in body.named_children(&mut c) {
        if matches!(node.kind(), "comment" | "decorator" | "class_static_block") {
            continue;
        }
        let kind = member_kind(node)?;
        let name = node.child_by_field_name("name").filter(|n| {
            matches!(
                n.kind(),
                "property_identifier" | "private_property_identifier"
            )
        })?;
        let name = src.get(name.byte_range()).filter(|n| !n.contains('\\'))?;
        if name == member {
            add(node, kind);
        }
        if name != "constructor" || has_child(node, "static") {
            continue;
        }
        // `constructor(public run: T)` declares a field.
        let Some(parameters) = node.child_by_field_name("parameters") else {
            continue;
        };
        let mut c = parameters.walk();
        for parameter in parameters.named_children(&mut c) {
            let is_field = ["accessibility_modifier", "override_modifier", "readonly"]
                .iter()
                .any(|modifier| has_child(parameter, modifier));
            if !is_field {
                continue;
            }
            let name = parameter
                .child_by_field_name("pattern")
                .filter(|n| n.kind() == "identifier")?;
            let name = src.get(name.byte_range()).filter(|n| !n.contains('\\'))?;
            if name == member {
                add(parameter, Kind::Field);
            }
        }
    }
    Some(found)
}

/// What the child `node` of a class body declares; `None` if that is no member
/// with a name, as an index signature.
fn member_kind(node: Node) -> Option<Kind> {
    let accessor = ["get", "set", "accessor"]
        .iter()
        .any(|word| has_child(node, word));
    match node.kind() {
        "method_definition"
        | "method_signature"
        | "abstract_method_signature"
        | "public_field_definition"
            if accessor =>
        {
            Some(Kind::Accessor)
        }
        "method_definition" | "method_signature" | "abstract_method_signature" => {
            Some(Kind::Method)
        }
        "public_field_definition" => Some(Kind::Field),
        _ => None,
    }
}

/// Report each file with an `override` of `member` that the other side added to
/// a subclass of `class`, a class of `files[home]`, when `side` removed it.
fn check_member(
    files: &[FileAnalysis],
    opaque: &[&str],
    home: usize,
    class: &str,
    member: &str,
    side: MergeSide,
    out: &mut Vec<Found>,
) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    let f = files.get(home)?;
    let presence = |v: usize| presence(&*f.tree(v)?, f.src[v], class, member);
    let Presence::Open(kind) = presence(BASE)? else {
        return None;
    };
    if presence(y)? != Presence::Open(kind)
        || presence(x)? != Presence::Gone
        || presence(MERGED)? != Presence::Gone
    {
        return None;
    }
    // `declare module './a' { interface K { .. } }` adds members to the class.
    let may_augment = |text: &str| {
        ["declare", "module", "global"]
            .iter()
            .any(|word| mentions(text, word))
            && (mentions(text, class) || mentions(text, member))
    };
    let merged = files.iter().map(|g| g.src[MERGED]);
    if merged.chain(opaque.iter().copied()).any(may_augment) {
        return None;
    }
    let change = Change::Member { name: member, kind };
    report(files, home, class, side, change, out)
}

/// Report each file with a `super(..)` that the other side added and that the
/// constructor of `name`, a class of `files[home]`, no longer takes as `side`
/// changed it.
fn check(
    files: &[FileAnalysis],
    home: usize,
    name: &str,
    side: MergeSide,
    out: &mut Vec<Found>,
) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    let f = files.get(home)?;
    let arity = |v: usize| arity(&*f.tree(v)?, f.src[v], name);
    let (before, after) = (arity(BASE)?, arity(x)?);
    if before == after || arity(y)? != before || arity(MERGED)? != after {
        return None;
    }
    let change = Change::Constructor { before, after };
    report(files, home, name, side, change, out)
}

/// Report each file with a use that the other side added and that `change`,
/// which `side` made to `name`, a class of `files[home]`, breaks.
fn report(
    files: &[FileAnalysis],
    home: usize,
    name: &str,
    side: MergeSide,
    change: Change,
    out: &mut Vec<Found>,
) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    let f = files.get(home)?;
    let exported = |v: usize| {
        let tree = &*f.tree(v)?;
        Some(exports(tree, f.src[v], name))
    };
    let (using, merged) = (exported(y)?, exported(MERGED)?);
    let target = Target {
        files,
        home,
        name,
        named: using.0 && merged.0,
        default: using.1 && merged.1,
        change,
    };
    // Broken before the merge, or perhaps so.
    let clean = |(i, g): (usize, &FileAnalysis)| match target.broken(i, x) {
        Some(calls) => calls.is_empty(),
        None => g.src[x] == g.src[MERGED],
    };
    if !files.iter().enumerate().all(clean) {
        return None;
    }
    for (i, g) in files.iter().enumerate() {
        if g.src[y] == g.src[BASE] {
            continue;
        }
        if let Some(call) = target.added(i, y) {
            let shadows = call
                .source
                .map(|source| before_index(g.path, source, f.path))
                .unwrap_or_default();
            out.push((
                target.finding(g.path, side, &call),
                shadows.into_iter().collect(),
            ));
        }
    }
    Some(())
}

/// What one side did to the class.
#[derive(Clone, Copy)]
enum Change<'f> {
    /// Its constructor takes other arguments.
    Constructor { before: Arity, after: Arity },
    /// It has no member `name` any more, which was a `kind`.
    Member { name: &'f str, kind: Kind },
}

/// A `super(..)` that the changed constructor doesn't take, or a class with an
/// `override` of the removed member.
struct Call<'a> {
    /// The name of the class it is in.
    subclass: Option<&'a str>,
    /// How many arguments it passes; 0 for an `override`.
    count: usize,
    /// The module the base class is imported from.
    source: Option<&'a str>,
}

/// A name that stands for the class in one file.
struct Local<'a> {
    name: &'a str,
    /// The module it is imported from; `None` in the declaring file.
    source: Option<&'a str>,
    /// `import * as name`: the class is a member of it.
    space: bool,
    bound: bool,
}

/// Class `name`, which `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    /// Exported under its own name, both in the merge and on the side that
    /// adds the call.
    named: bool,
    /// The same as the default export.
    default: bool,
    change: Change<'f>,
}

impl<'a> Target<'_, 'a> {
    /// The first broken call of merged file `i` that version `y` added.
    fn added(&self, i: usize, y: usize) -> Option<Call<'a>> {
        let merged = self.broken(i, MERGED).filter(|calls| !calls.is_empty())?;
        let (using, base) = (self.broken(i, y)?, self.broken(i, BASE)?);
        let count = |calls: &[Call], call: &Call| {
            let same = |c: &&Call| (c.subclass, c.count) == (call.subclass, call.count);
            calls.iter().filter(same).count()
        };
        merged
            .into_iter()
            .find(|call| count(&using, call) > count(&base, call))
    }

    /// The uses in version `v` of file `i` that fitted the class before the
    /// change and don't after it; `None` if the file can't be judged.
    fn broken(&self, i: usize, v: usize) -> Option<Vec<Call<'a>>> {
        let f = self.files.get(i)?;
        let src = f.src[v];
        let mut out = Vec::new();
        let at_home = i == self.home;
        let may_refer = at_home || self.default || (self.named && mentions(src, self.name));
        let may_use = match self.change {
            Change::Constructor { .. } => mentions(src, "super"),
            Change::Member { name, .. } => mentions(src, "override") && mentions(src, name),
        };
        if !is_typed(f.lang) || !may_refer || !may_use || !mentions(src, "extends") {
            return Some(out);
        }
        if !f.tree_ok(v) {
            return None;
        }
        let tree = &*f.tree(v)?;
        let mut locals = if at_home {
            own_name(tree, src, self.name)
        } else {
            let mut locals = self.imports(tree, src);
            locals.retain(|l| l.source.is_some_and(|s| self.is_home(f.path, s)));
            locals
        };
        if locals.is_empty() {
            return Some(out);
        }
        let silenced = ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"];
        if silenced.iter().any(|s| src.contains(s)) {
            return None;
        }
        let mut known = true;
        walk(tree, |node| {
            if !known {
                return;
            }
            if node.kind() == "call_expression" {
                out.extend(self.judge(node, src, &locals));
                return;
            }
            if is_class(node) {
                out.extend(self.judge_override(node, src, &locals));
            }
            let Some(text) = name_text(node, src) else {
                return;
            };
            for local in locals.iter_mut().filter(|l| l.name == text) {
                match mention(node, local.space, at_home) {
                    Mention::Binding if !local.bound => local.bound = true,
                    Mention::Harmless => {}
                    _ => known = false,
                }
            }
        });
        known.then_some(out)
    }

    /// `call`, if it is a `super(..)` to the class that no longer fits.
    fn judge(&self, call: Node, src: &'a str, locals: &[Local<'a>]) -> Option<Call<'a>> {
        let Change::Constructor { before, after } = self.change else {
            return None;
        };
        call.child_by_field_name("function")
            .filter(|f| f.kind() == "super")?;
        let arguments = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "arguments")?;
        let mut count = 0;
        let mut c = arguments.walk();
        for argument in arguments.named_children(&mut c) {
            match argument.kind() {
                "comment" => {}
                "spread_element" => return None,
                _ => count += 1,
            }
        }
        if !before.accepts(count) || after.accepts(count) {
            return None;
        }
        let class = constructed(call, src)?;
        let base = extends_clause(class)?;
        // `K<void>` may make a parameter of type `T` optional.
        if node_field(base, "type_arguments", src).is_some_and(|t| mentions(t, "void")) {
            return None;
        }
        Some(Call {
            subclass: node_field(class, "name", src),
            count,
            source: self.base_local(class, src, locals)?.source,
        })
    }

    /// `class`, if it extends the class and overrides the removed member as it
    /// was.
    fn judge_override(&self, class: Node, src: &'a str, locals: &[Local<'a>]) -> Option<Call<'a>> {
        let Change::Member { name, kind } = self.change else {
            return None;
        };
        let local = self.base_local(class, src, locals)?;
        let body = class.child_by_field_name("body")?;
        let mut c = body.walk();
        let overrides = body.named_children(&mut c).any(|member| {
            let named = member.child_by_field_name("name").is_some_and(|n| {
                n.kind() == "property_identifier" && src.get(n.byte_range()) == Some(name)
            });
            named
                && has_child(member, "override_modifier")
                && !has_child(member, "static")
                // Any other pair of kinds was an error before.
                && member_kind(member)
                    .is_some_and(|k| k == kind || (kind, k) == (Kind::Method, Kind::Field))
        });
        if !overrides || is_ambient(class) {
            return None;
        }
        Some(Call {
            subclass: node_field(class, "name", src),
            count: 0,
            source: local.source,
        })
    }

    /// The name by which `class` extends the class.
    fn base_local<'l>(
        &self,
        class: Node,
        src: &'a str,
        locals: &'l [Local<'a>],
    ) -> Option<&'l Local<'a>> {
        let value = extends_clause(class)?.child_by_field_name("value")?;
        let (name, space) = match value.kind() {
            "identifier" => (src.get(value.byte_range())?, false),
            "member_expression" => {
                let object = value
                    .child_by_field_name("object")
                    .filter(|o| o.kind() == "identifier")?;
                let member = node_field(value, "property", src)?;
                if !((self.named && member == self.name) || (self.default && member == "default")) {
                    return None;
                }
                (src.get(object.byte_range())?, true)
            }
            _ => return None,
        };
        locals.iter().find(|l| l.name == name && l.space == space)
    }

    /// The names that the file's imports may bind to the class, or to a
    /// namespace that has it, whatever module they come from.
    fn imports(&self, tree: &Tree, src: &'a str) -> Vec<Local<'a>> {
        let mut out = Vec::new();
        let root = tree.root_node();
        let mut c = root.walk();
        for statement in root.named_children(&mut c) {
            if statement.kind() != "import_statement" || has_child(statement, "type") {
                continue;
            }
            let source = statement
                .child_by_field_name("source")
                .and_then(|s| plain_string(s, src));
            let mut add = |name: Option<&'a str>, space: bool| {
                out.extend(name.map(|name| Local {
                    name,
                    source,
                    space,
                    bound: false,
                }));
            };
            let mut c = statement.walk();
            for clause in statement.named_children(&mut c) {
                if clause.kind() != "import_clause" {
                    continue;
                }
                let mut c = clause.walk();
                for part in clause.named_children(&mut c) {
                    let mut c = part.walk();
                    match part.kind() {
                        "identifier" if self.default => add(src.get(part.byte_range()), false),
                        "namespace_import" => {
                            let name = part
                                .named_children(&mut c)
                                .find(|n| n.kind() == "identifier");
                            add(name.and_then(|n| src.get(n.byte_range())), true);
                        }
                        "named_imports" => {
                            for spec in part.named_children(&mut c) {
                                if spec.kind() != "import_specifier" || has_child(spec, "type") {
                                    continue;
                                }
                                let imported = node_field(spec, "name", src);
                                let alias = node_field(spec, "alias", src);
                                if self.default && imported == Some("default") {
                                    add(alias, false);
                                } else if self.named && imported == Some(self.name) {
                                    add(alias.or(imported), false);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        out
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

    fn finding(&self, path: Option<&str>, side: MergeSide, call: &Call) -> Finding {
        let subclass = match call.subclass {
            Some(name) => format!("`{name}`"),
            None => "an unnamed class".to_string(),
        };
        let (by, other) = (side.name(), side.other().name());
        let (kind, symbol, message) = match self.change {
            Change::Constructor { after, .. } => (
                FindingKind::ArityMismatch,
                self.name,
                format!(
                    "{by} changed the constructor of `{}` to take {}, but {other} added `super(..)` with {} in {subclass}",
                    self.name,
                    after.describe(),
                    arguments(call.count),
                ),
            ),
            Change::Member { name, .. } => (
                FindingKind::BrokenReference,
                name,
                format!(
                    "{by} removed `{name}` from the class `{}`, but {other} added `override {name}` in {subclass}",
                    self.name,
                ),
            ),
        };
        Finding {
            path: path.map(str::to_string),
            kind,
            symbol: symbol.to_string(),
            side: Some(side),
            message,
        }
    }
}

/// The class `name` as its own file knows it; empty if the file doesn't
/// declare it at the top level.
fn own_name<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<Local<'a>> {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter_map(|n| match n.kind() {
            "export_statement" => n.child_by_field_name("declaration"),
            _ => Some(n),
        })
        .filter(|n| is_class(*n))
        .filter_map(|n| node_field(n, "name", src))
        .find(|n| *n == name);
    found
        .into_iter()
        .map(|name| Local {
            name,
            source: None,
            space: false,
            bound: false,
        })
        .collect()
}

/// The class whose constructor `call` is in.
fn constructed<'t>(call: Node<'t>, src: &str) -> Option<Node<'t>> {
    let mut member = call;
    loop {
        let around = member.parent()?;
        if around.kind() == "class_body" {
            let constructor = member.kind() == "method_definition"
                && node_field(member, "name", src) == Some("constructor")
                && !has_child(member, "static");
            return around.parent().filter(|n| constructor && is_class(*n));
        }
        member = around;
    }
}

/// The `extends ..` of `class`.
fn extends_clause(class: Node) -> Option<Node> {
    let mut c = class.walk();
    let heritage = class
        .named_children(&mut c)
        .find(|n| n.kind() == "class_heritage")?;
    let mut c = heritage.walk();
    let found = heritage
        .named_children(&mut c)
        .find(|n| n.kind() == "extends_clause");
    found
}

/// The text of `node` if it is a name as a value, or the name of a class,
/// which TypeScript's grammar makes a type.
fn name_text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let is_name = match node.kind() {
        "identifier"
        | "shorthand_property_identifier"
        | "shorthand_property_identifier_pattern" => true,
        "type_identifier" => node
            .parent()
            .is_some_and(|p| is_class(p) && is_field(p, "name", node)),
        _ => false,
    };
    src.get(node.byte_range()).filter(|_| is_name)
}

/// What a mention of the class, or of a namespace with it, does to the name.
enum Mention {
    /// The import or the class itself gives it its meaning.
    Binding,
    /// It only reads the name.
    Harmless,
    /// It may give the name another meaning.
    Unclear,
}

/// Judge the mention `node`; `space` is whether the name is a namespace, and
/// `at_home` whether the file declares the class.
fn mention(node: Node, space: bool, at_home: bool) -> Mention {
    let Some(parent) = node.parent() else {
        return Mention::Unclear;
    };
    let reads = |harmless: bool| match harmless {
        true => Mention::Harmless,
        false => Mention::Unclear,
    };
    if space {
        return match parent.kind() {
            "namespace_import" => Mention::Binding,
            // The types `a.K` and `a.b.K`.
            "nested_type_identifier" => reads(is_field(parent, "module", node)),
            "member_expression" | "nested_identifier" => reads(is_field(parent, "object", node)),
            _ => Mention::Unclear,
        };
    }
    match node.kind() {
        "shorthand_property_identifier" => return Mention::Harmless, // `{ K }` only reads it.
        "type_identifier" if at_home && is_top_level(parent) => return Mention::Binding,
        "identifier" => {}
        _ => return Mention::Unclear,
    }
    match parent.kind() {
        "import_clause" => Mention::Binding,
        // `import { K as L }` does not bind `K`.
        "import_specifier" => {
            match is_field(parent, "alias", node) || parent.child_by_field_name("alias").is_none() {
                true => Mention::Binding,
                false => Mention::Harmless,
            }
        }
        "variable_declarator" => reads(is_field(parent, "value", node)),
        "assignment_expression" => reads(is_field(parent, "right", node)),
        "call_expression"
        | "new_expression"
        | "export_specifier"
        | "export_statement"
        | "extends_clause"
        | "arguments"
        | "array"
        | "pair"
        | "return_statement"
        | "member_expression"
        | "binary_expression"
        | "ternary_expression"
        | "parenthesized_expression"
        | "as_expression"
        | "type_query" => Mention::Harmless,
        _ => Mention::Unclear,
    }
}

fn is_class(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration" | "abstract_class_declaration" | "class"
    ) && node.is_named()
}

/// Whether `node` is inside a `declare ..`.
fn is_ambient(node: Node) -> bool {
    std::iter::successors(node.parent(), |n| n.parent()).any(|n| n.kind() == "ambient_declaration")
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

/// Whether the module exports its own class `name` under that name, and
/// whether as the default.
fn exports(tree: &Tree, src: &str, name: &str) -> (bool, bool) {
    let (mut named, mut default) = (false, false);
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "export_statement"
            || statement.child_by_field_name("source").is_some()
            || has_child(statement, "type")
        {
            continue;
        }
        let declares = statement
            .child_by_field_name("declaration")
            .is_some_and(|n| is_class(n) && node_field(n, "name", src) == Some(name));
        if has_child(statement, "default") {
            default |= declares
                || statement.child_by_field_name("value").is_some_and(|n| {
                    n.kind() == "identifier" && src.get(n.byte_range()) == Some(name)
                });
            continue;
        }
        named |= declares;
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            if clause.kind() != "export_clause" {
                continue;
            }
            let mut c = clause.walk();
            for spec in clause.named_children(&mut c) {
                if spec.kind() == "export_specifier"
                    && !has_child(spec, "type")
                    && node_field(spec, "name", src) == Some(name)
                {
                    let alias = node_field(spec, "alias", src);
                    named |= alias.is_none();
                    default |= alias == Some("default");
                }
            }
        }
    }
    (named, default)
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
        run(&files, &[], None, &mut out);
        (out.len(), parses() - before)
    }

    const SUPER: &str = "import { K } from \"./k\";\n\nexport class S extends K {\n  constructor() {\n    super(1);\n  }\n}\n";

    #[test]
    fn it_parses_nothing_unless_a_member_is_gone_and_overridden() {
        let user =
            "import { K } from \"./k\";\n\nexport class S extends K {\n  override run() {}\n}\n";
        let k = "export class K {\n  run() {\n    go();\n  }\n  a() {}\n}\n";
        let renamed = k.replace("run()", "start()");
        for (name, theirs, user) in [
            ("the body", k.replace("go()", "go(1)"), user),
            ("a new member", k.replace("a()", "b() {}\n  a()"), user),
            ("another member", k.replace("a()", "b()"), user),
            (
                "nobody overrides it",
                renamed.clone(),
                &user.replace("override ", ""),
            ),
        ] {
            assert_ne!(k, theirs, "{name}");
            assert_eq!(check(k, &theirs, user), (0, 0), "{name}");
        }
        let (found, parses) = check(k, &renamed, user);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }

    #[test]
    fn it_parses_nothing_unless_the_number_of_parameters_changed() {
        let k = "export class K {\n  constructor(public n: number) {\n    go();\n  }\n  a(b: number) {}\n}\n";
        let beside = format!("{k}\nexport class L {{\n  constructor(n: number) {{}}\n}}\n");
        for (name, base, theirs) in [
            ("the body", k, k.replace("go()", "go(1, 2)")),
            ("a type", k, k.replace("n: number", "n: string")),
            ("a trailing comma", k, k.replace("n: number", "n: number,")),
            (
                "another method",
                k,
                k.replace("b: number", "b: number, c: number"),
            ),
            (
                "another class",
                &beside,
                beside.replace("constructor(n: number", "constructor(n: number, m: number"),
            ),
            ("a new class", k, beside.clone()),
        ] {
            assert_ne!(base, theirs, "{name}");
            assert_eq!(check(base, &theirs, SUPER), (0, 0), "{name}");
        }
        let (found, parses) = check(k, &k.replace("n: number", "n: number, m: number"), SUPER);
        assert_eq!(found, 1);
        assert!(parses > 0, "the count above would miss a parse");
    }
}
