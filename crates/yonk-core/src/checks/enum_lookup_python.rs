//! Part of check 1, [`FindingKind::BrokenReference`]: one side removes or
//! renames a member of a Python enum, the other adds a lookup of it by name
//! (`E["A"]`) or by value (`E("a")`). Git merges this cleanly, but the lookup
//! raises a `KeyError` or a `ValueError`. The name-only check says nothing, as
//! nothing in the lookup is an identifier of the member.
//!
//! A changed value counts too, for a lookup by value only: one side turns
//! `A = "a"` into `A = "first"`, the other adds `E("a")`, which raises a
//! `ValueError` in the merge. `E["A"]` still works there.
//!
//! # What counts
//!
//! The enum is a top-level class whose bases are `Enum`, `StrEnum` or
//! `IntEnum` of the module `enum`, or `str`, `int`, `float` or `bytes` and then
//! `Enum`. The member is in it in base and on the side that adds the lookup,
//! and neither on the removing side nor in the merge. Or it is in all four
//! versions, with one value in base and on the side that adds the lookup, and
//! with another on the changing side and in the merge. The lookup is in the
//! enum's file, the *home*, or in another Python file of the merge with one
//! top-level `from M import E`, where only the home can be `M`. Or it goes
//! through the module, `a.E["A"]` or `a.E("a")`, in a file with one top-level
//! `import a` in the directory of the home `a.py`; that message names the line,
//! as the file may not name the enum anywhere else. The key is one plain
//! string, or for a value also a decimal number. The lookup is reported when the
//! side that changed the enum has no such lookup, and the other side and the
//! merge have more of them than base. There is one finding per member and file,
//! and one for a value that several members lost.
//!
//! A lookup by value is broken only if no member of the merge or of the side
//! that changed the enum has an equal value, as Python counts `1`, `1.0` and
//! `True` as equal. So `E("a")` still works after a rename of the member, and
//! while an alias is left.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - an enum with a decorator, a metaclass or another base, or with anything in
//!   its body but methods and `NAME = literal`: a name or method that starts
//!   with `_` (`_missing_`, `__new__`; `__str__` and `__repr__` are fine),
//!   `auto()`, a tuple, a string with a prefix or an escape, a hex number;
//! - a value lookup if the enum's type may convert its values (`"1"` in an
//!   `IntEnum`), and any in an enum of `float` or `bytes`;
//! - a file that may bind the enum's name in another way, has a star import, an
//!   alias or a test `in E` or `in [m.name for m in E]`, names the enum in a
//!   string (`patch("b.E")`), or passes it to a function that is not known to
//!   only read it;
//! - a file with `import a` that may bind `a` in another way, sets an attribute
//!   of it, passes it on (`f(a)`, `m = a`) or names it in a string
//!   (`patch("u.a")`);
//! - a lookup in a `try`, a lambda, an annotation, a `with` that expects an
//!   exception, or a test that is skipped or expected to fail;
//! - a merge that mentions `setattr`, `__members__` or the like, or that has a
//!   file which names the enum and can't be read.
//!
//! # Limits
//!
//! Not seen: a lookup through an import with an alias (`import a as m`) or
//! inside a function, `if` or `try`, or through a file that exports the enum
//! again; one through a module of a package (`import p.a`, `from p import a`,
//! or `import a` for `a/__init__.py`), or in a file that has both `import a` and
//! `from a import E`; an import in another directory than `a.py`; and files
//! the merge did not change. A lookup is reported even if a caller of its
//! function catches the error, or if the code first looks for the key in a
//! variable that holds the names or values. If two enums lose members of one
//! name, or their values, a file that looks up both gets one finding.
//!
//! # Cost
//!
//! No tree is read, and so none is parsed again, until the entities show that
//! a class lost a member or that the text of one changed, and the text of a file
//! the other side changed has the class's name with a literal key or argument
//! after it.

use super::arity::py_module_paths;
use super::{
    count, mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED,
};
use crate::{Entity, Language};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Names that may bind a name or change an enum unseen, or test for a member.
const DYNAMIC: &[&str] = &[
    "setattr",
    "__setattr__",
    "__dict__",
    "__class__",
    "vars",
    "exec",
    "eval",
    "locals",
    "globals",
    "reload",
    "__members__",
    "_member_map_",
    "_value2member_map_",
    "_add_alias_",
    "_add_value_alias_",
    "_missing_",
];

/// The longest lookup a message quotes, in characters.
const MAX_QUOTE: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for home in files.iter().filter(|f| is_module(f)) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (x, y) = (side.version(), side.other().version());
            let mut lost: BTreeMap<&str, Lost> = BTreeMap::new();
            for (class, members) in removed_members(&home.src, &home.defs, x, y) {
                lost.entry(class).or_default().removed = members;
            }
            for (class, members) in changed_members(&home.src, &home.entities, &home.defs, x, y) {
                lost.entry(class).or_default().changed = members;
            }
            for (class, lost) in &lost {
                check_class(files, opaque, home, side, (class, lost), out);
            }
        }
    }
}

/// Whether `f` is Python code, not a stub.
fn is_module(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && f.path.map_or(true, |p| p.ends_with(".py"))
}

/// The members of one class whose name or value may be gone.
#[derive(Default)]
struct Lost<'e> {
    /// See [`removed_members`].
    removed: Vec<&'e str>,
    /// See [`changed_members`].
    changed: Vec<&'e str>,
}

/// The members of each top-level class, enum or not, that version `x` removed
/// and `y` kept, when the merge has `x`'s change. It gets no tree, so that a
/// merge without such a change costs nothing more.
fn removed_members<'e>(
    src: &[&str; 4],
    defs: &'e [HashMap<String, usize>; 4],
    x: usize,
    y: usize,
) -> BTreeMap<&'e str, Vec<&'e str>> {
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    if src[x] == src[BASE] || src[MERGED] == src[y] {
        return out;
    }
    let is = |v: usize, name: &str, n: usize| count(&defs[v], name) == n;
    for name in defs[BASE].keys() {
        let Some((class, member)) = name.split_once('.') else {
            continue;
        };
        if !class.contains('/')
            && !member.contains('.')
            && is(BASE, name, 1)
            && is(y, name, 1)
            && is(x, name, 0)
            && is(MERGED, name, 0)
            && (0..4).all(|v| is(v, class, 1))
        {
            out.entry(class).or_default().push(member);
        }
    }
    for members in out.values_mut() {
        members.sort_unstable();
    }
    out
}

/// The members of each top-level class, enum or not, that all versions have,
/// but with another text in `x` than in base, and in the merge than in `y`. In
/// the order of base. It gets no tree either.
fn changed_members<'e>(
    src: &[&str; 4],
    entities: &'e [Cow<[Entity]>; 4],
    defs: &[HashMap<String, usize>; 4],
    x: usize,
    y: usize,
) -> BTreeMap<&'e str, Vec<&'e str>> {
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    if src[x] == src[BASE] || src[MERGED] == src[y] {
        return out;
    }
    let texts = |v: usize| -> HashMap<&str, &str> {
        entities[v]
            .iter()
            .filter(|e| e.name.contains('.'))
            .filter_map(|e| Some((e.name.as_str(), src[v].get(e.span.clone())?.trim())))
            .collect()
    };
    let [new, kept, merged] = [x, y, MERGED].map(texts);
    for entity in entities[BASE].iter() {
        let name = entity.name.as_str();
        let Some((class, member)) = name.split_once('.') else {
            continue;
        };
        if class.contains('/') || member.contains(['.', '#']) {
            continue;
        }
        let (Some(before), Some(new), Some(kept), Some(merged)) = (
            src[BASE].get(entity.span.clone()).map(str::trim),
            new.get(name),
            kept.get(name),
            merged.get(name),
        ) else {
            continue;
        };
        // Not a method: the text of an attribute has a line that starts with it.
        let is_attribute = || before.lines().any(|l| l.trim_start().starts_with(member));
        if *new != before
            && merged != kept
            && is_attribute()
            && (0..4).all(|v| count(&defs[v], class) == 1 && count(&defs[v], name) == 1)
        {
            out.entry(class).or_default().push(member);
        }
    }
    out
}

/// Whether `text` seems to have `class["..`, `class("..` or `class(1`.
fn may_look_up(text: &str, class: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(class).any(|(at, _)| {
        let before = text.get(..at).and_then(|t| t.chars().next_back());
        let key = || {
            let rest = text.get(at + class.len()..)?.trim_start();
            rest.strip_prefix(['[', '('])?.trim_start().chars().next()
        };
        !before.is_some_and(is_word)
            && key().is_some_and(|c| matches!(c, '"' | '\'' | '-' | '.') || c.is_ascii_digit())
    })
}

/// A file that may have a new lookup, with its lookups in base, on the side
/// that added them and in the merge.
struct Reader<'f, 'a> {
    file: &'f FileAnalysis<'a>,
    base: Vec<Lookup<'a>>,
    new: Vec<Lookup<'a>>,
    merged: Vec<Lookup<'a>>,
}

/// Report the files where the merge kept a lookup that the other side added, of
/// a member that `side` removed from `class` or of a value that it changed.
fn check_class<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    (class, lost): (&str, &Lost),
    out: &mut Vec<Finding>,
) {
    let (x, y) = (side.version(), side.other().version());
    let may_read = |f: &FileAnalysis| {
        is_module(f)
            && f.src[y] != f.src[BASE]
            && may_look_up(f.src[y], class)
            && may_look_up(f.src[MERGED], class)
    };
    if !files.iter().any(may_read) {
        return;
    }
    let python = || files.iter().filter(|f| f.lang == Language::Python);
    let dynamic = |f: &FileAnalysis| DYNAMIC.iter().any(|word| mentions(f.src[MERGED], word));
    if opaque.iter().any(|text| mentions(text, class)) || python().any(dynamic) {
        return;
    }
    let read = |v: usize| read_enum(home, v, class);
    let (Some(base), Some(new)) = (read(BASE), read(y)) else {
        return;
    };
    let (Some(removed), Some(merged)) = (read(x), read(MERGED)) else {
        return;
    };
    let by_value = [&base, &new, &removed, &merged]
        .iter()
        .all(|e| e.keeps_values());

    let mut before = Vec::new();
    let mut readers = Vec::new();
    for f in python() {
        let read = |v: usize| lookups(files, f, home, v, class);
        // An unclear file may change the enum, or expect the member to be gone.
        let (Some(old), Some(merged)) = (read(x), read(MERGED)) else {
            return;
        };
        before.extend(old);
        if !may_read(f) || merged.is_empty() {
            continue;
        }
        if let (Some(base), Some(new)) = (read(BASE), read(y)) {
            readers.push(Reader {
                file: f,
                base,
                new,
                merged,
            });
        }
    }

    // `what` is what `side` did to the member.
    let mut report = |member: &str, what: &str, is_broken: &dyn Fn(&Lookup) -> bool| {
        if before.iter().any(is_broken) {
            return;
        }
        for reader in &readers {
            let path = reader.file.path;
            let Some(lookup) = added(reader, is_broken) else {
                continue;
            };
            let known = out.iter().any(|o| {
                o.kind != FindingKind::BothEdited && o.path.as_deref() == path && o.symbol == member
            });
            if known {
                continue;
            }
            out.push(Finding {
                path: path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: member.to_string(),
                side: Some(side),
                message: format!(
                    "{} {what} enum `{class}`, but {} added `{}`{}.",
                    side.name(),
                    side.other().name(),
                    shortened(&lookup.text),
                    lookup
                        .line
                        .map(|line| format!(" (line {line})"))
                        .unwrap_or_default(),
                ),
            });
        }
    };
    let has = |e: &Enum, value: Value| e.members.iter().any(|(_, v)| *v == value);

    for &member in &lost.removed {
        let (Some(value), Some(kept)) = (base.value(member), new.value(member)) else {
            continue;
        };
        if removed.value(member).is_some() || merged.value(member).is_some() {
            continue;
        }
        // Of two removed members with the value, the first one is what it finds.
        let first = base
            .members
            .iter()
            .find(|(name, v)| *v == value && removed.value(name).is_none());
        let value_is_lost = by_value
            && value == kept
            && !has(&removed, value)
            && !has(&merged, value)
            && first.is_some_and(|(name, _)| *name == member);
        report(
            member,
            &format!("removed `{member}` from"),
            &|l| match l.key {
                Key::Name(name) => name == member,
                Key::Value(v) => value_is_lost && v == value,
            },
        );
    }

    if !by_value {
        return;
    }
    for &member in &lost.changed {
        let Some(value) = base.value(member) else {
            continue;
        };
        if new.value(member) != Some(value) || has(&removed, value) || has(&merged, value) {
            continue;
        }
        let had = |name: &&str| base.value(name) == Some(value);
        // The loop above reports a value that a removed member had, and of two
        // changed members with the value, the first one is what it finds.
        if lost.removed.iter().any(had) || lost.changed.iter().find(|n| had(n)) != Some(&member) {
            continue;
        }
        report(
            member,
            &format!("changed the value of `{member}` in"),
            &|l| matches!(l.key, Key::Value(v) if v == value),
        );
    }
}

/// A broken lookup that one side added to the file and the merge kept.
fn added<'r, 'a>(
    reader: &'r Reader<'_, 'a>,
    is_broken: impl Fn(&Lookup) -> bool,
) -> Option<&'r Lookup<'a>> {
    let total = |all: &[Lookup]| all.iter().filter(|l| is_broken(l)).count();
    let base = total(&reader.base);
    if total(&reader.new) <= base || total(&reader.merged) <= base {
        return None;
    }
    let times = |all: &[Lookup], text: &str| all.iter().filter(|l| l.text == text).count();
    reader
        .merged
        .iter()
        .filter(|l| is_broken(l))
        .find(|l| times(&reader.new, &l.text) > times(&reader.base, &l.text))
}

/// A literal value of a member, or of a lookup.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value<'a> {
    Text(&'a str),
    /// Also `True` and `False`, which equal 1 and 0.
    Number(f64),
    None,
}

/// What an enum's type does to the values of its members.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mixin {
    /// It keeps them.
    Plain,
    Str,
    Int,
    /// `float` and `bytes`.
    Other,
}

/// An enum that was read in full.
#[derive(Debug)]
struct Enum<'a> {
    mixin: Mixin,
    /// The members and aliases, in order.
    members: Vec<(&'a str, Value<'a>)>,
}

impl<'a> Enum<'a> {
    fn value(&self, member: &str) -> Option<Value<'a>> {
        let mut all = self.members.iter();
        all.find(|(name, _)| *name == member).map(|&(_, v)| v)
    }

    /// Whether each member surely has the value that is written.
    fn keeps_values(&self) -> bool {
        self.members.iter().all(|(_, value)| match self.mixin {
            Mixin::Plain => true,
            Mixin::Str => matches!(value, Value::Text(_)),
            Mixin::Int => matches!(value, Value::Number(n) if n.fract() == 0.0),
            Mixin::Other => false,
        })
    }
}

/// The enum `class` of `home` in version `v`. `None` if it is no enum, or
/// anything in it is unclear.
fn read_enum<'a>(home: &FileAnalysis<'a>, v: usize, class: &str) -> Option<Enum<'a>> {
    let src = home.src[v];
    let tree = home.tree(v).filter(|_| home.tree_ok(v))?;
    // A class with a decorator is not a child of the module itself.
    let node = children(tree.root_node())
        .into_iter()
        .find(|n| n.kind() == "class_definition" && field(*n, "name", src) == Some(class))?;
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mixin = mixin(&tree, node.child_by_field_name("superclasses")?, src)?;
    let mut names = HashSet::new();
    let mut members = Vec::new();
    for statement in children(node.child_by_field_name("body")?) {
        let (name, value) = match binding(statement, src)? {
            Binding::Nothing => continue,
            Binding::Method(name) => (name, None),
            Binding::Member(name, value) => (name, Some(value)),
        };
        if !names.insert(name) {
            return None;
        }
        members.extend(value.map(|value| (name, value)));
    }
    Some(Enum { mixin, members })
}

/// What the bases of an enum do to its values. `None` if they are not surely
/// those of an enum.
fn mixin(tree: &Tree, bases: Node, src: &str) -> Option<Mixin> {
    let bases = children(bases);
    let (plain, base) = match bases.as_slice() {
        [base] => (None, *base),
        [plain, base] if plain.kind() == "identifier" => {
            (Some(src.get(plain.byte_range())?), *base)
        }
        _ => return None,
    };
    let (module, name) = match base.kind() {
        "identifier" => (None, src.get(base.byte_range())?),
        "attribute" => (
            Some(field(base, "object", src)?),
            field(base, "attribute", src)?,
        ),
        _ => return None,
    };
    let mixin = match (plain, name) {
        (None, "Enum") => Mixin::Plain,
        (None, "StrEnum") | (Some("str"), "Enum") => Mixin::Str,
        (None, "IntEnum") | (Some("int"), "Enum") => Mixin::Int,
        (Some("float" | "bytes"), "Enum") => Mixin::Other,
        _ => return None,
    };
    let bound = match module {
        None => name,
        Some("enum") => "enum",
        Some(_) => return None,
    };
    let sure = enum_imports(tree, bound, src) == Some(1)
        && plain.map_or(true, |plain| enum_imports(tree, plain, src) == Some(0));
    sure.then_some(mixin)
}

/// How many top-level `from enum import name`, or `import enum` for that name,
/// the file has. `None` if anything else may bind the name.
fn enum_imports(tree: &Tree, name: &str, src: &str) -> Option<usize> {
    let mut imports = 0;
    let mut unsure = false;
    walk(tree, |node| match node.kind() {
        "wildcard_import" => unsure = true,
        "identifier" if src.get(node.byte_range()) == Some(name) => {
            if imports_enum(node, name, src) {
                imports += 1;
            } else {
                unsure |= binds(node);
            }
        }
        _ => {}
    });
    (!unsure).then_some(imports)
}

/// Whether the identifier `node` is the `name` of [`enum_imports`].
fn imports_enum(node: Node, name: &str, src: &str) -> bool {
    let Some(dotted) = node.parent().filter(|p| p.kind() == "dotted_name") else {
        return false;
    };
    if let Some(module) = imported(dotted) {
        return src.get(module.byte_range()) == Some("enum");
    }
    name == "enum"
        && dotted.named_child_count() == 1
        && dotted.parent().is_some_and(|statement| {
            statement.kind() == "import_statement"
                && statement.parent().is_some_and(|m| m.kind() == "module")
        })
}

/// Whether an identifier may bind or delete its name, or change an attribute
/// of what it names.
fn binds(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let above = || parent.parent();
    match parent.kind() {
        "attribute" => is("object") && is_written(parent),
        "function_definition"
        | "class_definition"
        | "default_parameter"
        | "typed_default_parameter"
        | "named_expression" => is("name"),
        "aliased_import"
        | "parameters"
        | "lambda_parameters"
        | "typed_parameter"
        | "as_pattern_target"
        | "global_statement"
        | "nonlocal_statement"
        | "list_splat_pattern"
        | "dictionary_splat_pattern"
        | "splat_pattern"
        | "keyword_pattern"
        | "case_pattern"
        | "as_pattern" => true,
        // `import x`, `from x import y` and `case x:`, but not `case x.y:`.
        "dotted_name" => above().map_or(true, |statement| match statement.kind() {
            "import_from_statement" => statement.child_by_field_name("module_name") != Some(parent),
            "relative_import" | "class_pattern" => false,
            "import_statement" | "aliased_import" => true,
            _ => parent.named_child_count() == 1,
        }),
        // `type x = ..` and `def f[x]()`, but not `list[x]`.
        "type" => above().map_or(true, |a| match a.kind() {
            "type_alias_statement" => true,
            "type_parameter" => a.parent().map_or(true, |g| g.kind() != "generic_type"),
            _ => false,
        }),
        _ => is_written(node),
    }
}

/// What a statement in the body of an enum does.
enum Binding<'a> {
    Nothing,
    Method(&'a str),
    Member(&'a str, Value<'a>),
}

/// What `statement` binds. `None` if that is not understood, or may change how
/// the enum works.
fn binding<'a>(statement: Node, src: &'a str) -> Option<Binding<'a>> {
    match statement.kind() {
        "pass_statement" => return Some(Binding::Nothing),
        "function_definition" => return method(statement, src),
        "decorated_definition" => {
            let plain = children(statement)
                .into_iter()
                .filter(|n| n.kind() == "decorator")
                .all(|decorator| {
                    let name = decorator.named_child(0).map(|n| n.byte_range());
                    matches!(
                        name.and_then(|n| src.get(n)),
                        Some("property" | "classmethod" | "staticmethod")
                    )
                });
            let definition = statement.child_by_field_name("definition")?;
            return (plain && definition.kind() == "function_definition")
                .then(|| method(definition, src))?;
        }
        "expression_statement" => {}
        _ => return None,
    }
    let parts = children(statement);
    let [only] = parts.as_slice() else {
        return None;
    };
    match only.kind() {
        "string" | "ellipsis" => Some(Binding::Nothing),
        "assignment" => {
            let left = only.child_by_field_name("left")?;
            let name = src.get(left.byte_range())?;
            if left.kind() != "identifier" || name.starts_with('_') {
                return None;
            }
            match only.child_by_field_name("right") {
                // `x: int` declares an attribute of the members.
                None => Some(Binding::Nothing),
                Some(right) => Some(Binding::Member(name, literal(right, src)?)),
            }
        }
        _ => None,
    }
}

/// The method that `function` defines, unless its name is one that may change
/// how the enum works.
fn method<'a>(function: Node, src: &'a str) -> Option<Binding<'a>> {
    let name = field(function, "name", src)?;
    (!name.starts_with('_') || matches!(name, "__str__" | "__repr__"))
        .then_some(Binding::Method(name))
}

/// The value of a plain literal.
fn literal<'a>(node: Node, src: &'a str) -> Option<Value<'a>> {
    match node.kind() {
        "string" => plain_text(node, src).map(Value::Text),
        "integer" | "float" => number(src.get(node.byte_range())?).map(Value::Number),
        "unary_operator" if field(node, "operator", src) == Some("-") => {
            // Only a number, so that a long `---1` can't fill the stack.
            let argument = node.child_by_field_name("argument")?;
            matches!(argument.kind(), "integer" | "float")
                .then(|| number(src.get(argument.byte_range())?))?
                .map(|n| Value::Number(-n))
        }
        "true" => Some(Value::Number(1.0)),
        "false" => Some(Value::Number(0.0)),
        "none" => Some(Value::None),
        _ => None,
    }
}

/// A decimal number without an exponent that is small enough to be compared as
/// a float.
fn number(text: &str) -> Option<f64> {
    const LIMIT: f64 = 9_007_199_254_740_992.0; // 2^53
    let text = text.replace('_', "");
    text.bytes()
        .all(|b| b.is_ascii_digit() || b == b'.')
        .then(|| text.parse::<f64>().ok())?
        .filter(|n| *n < LIMIT)
}

/// The text of a string without a prefix, triple quotes or a backslash.
fn plain_text<'a>(string: Node, src: &'a str) -> Option<&'a str> {
    let (first, last) = (
        string.child(0)?,
        string.child(string.child_count().checked_sub(1)? as u32)?,
    );
    let plain = first.kind() == "string_start"
        && last.kind() == "string_end"
        && matches!(src.get(first.byte_range()), Some("\"" | "'"));
    src.get(first.end_byte()..last.start_byte())
        .filter(|text| plain && !text.contains('\\'))
}

/// The key of a lookup.
#[derive(Debug, Clone, Copy)]
enum Key<'a> {
    Name(&'a str),
    Value(Value<'a>),
}

/// `E["A"]` or `E("a")`, or one of them through the module, `a.E["A"]`.
struct Lookup<'a> {
    key: Key<'a>,
    /// Its text, without the space around the key.
    text: String,
    /// The line it starts on, only for one through the module.
    line: Option<usize>,
}

/// The lookups with a literal key in the enum `class` of `home`, in version `v`
/// of `f`, without those that may be there to fail. `None` when the name may
/// mean something else in `f`, or `f` does something unclear with the enum.
fn lookups<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    class: &str,
) -> Option<Vec<Lookup<'a>>> {
    let src = f.src[v];
    if !mentions(src, class) {
        return Some(Vec::new());
    }
    let tree = f.tree(v).filter(|_| f.tree_ok(v))?;
    let mut unsure = false;
    let mut unclear_import = false;
    let mut defs = 0;
    let mut imports = Vec::new();
    let mut found = Vec::new();
    walk(&tree, |node| match node.kind() {
        "wildcard_import" => unclear_import = true,
        "string_content" => unsure |= names_class(node, class, src),
        "identifier" if src.get(node.byte_range()) == Some(class) => match role(node, src) {
            Role::Read => found.extend(lookup(node, class, src)),
            Role::Class => defs += 1,
            Role::Import(module) => imports.push(module),
            Role::UnclearImport => unclear_import = true,
            Role::Unsure => unsure = true,
        },
        _ => {}
    });
    if unclear_import {
        return None;
    }
    let is_home = std::ptr::eq(f, home);
    match (defs, imports.as_slice()) {
        (1, []) if is_home => {}
        // A name of its own, or `m.E`.
        (_, []) if !is_home => return module_lookups(files, f, home, v, class, &tree),
        (0, [module]) if !is_home => {
            if !reaches(files, f, home, v, *module)? {
                return Some(Vec::new());
            }
        }
        _ => return None,
    }
    if unsure {
        return None;
    }
    if is_skipped(src) {
        found.clear();
    }
    Some(found)
}

/// Whether all tests of a file may be skipped or expected to fail.
fn is_skipped(src: &str) -> bool {
    mentions(src, "pytestmark") && (src.contains("xfail") || src.contains("skip"))
}

/// The [`lookups`] through the module, `a.E["A"]`, in a file that imports no
/// name `class`. `None` when `a` may mean something else, or the file does
/// something unclear with the module or the enum.
fn module_lookups<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    class: &str,
    tree: &Tree,
) -> Option<Vec<Lookup<'a>>> {
    let src = f.src[v];
    let file = home
        .path
        .map(|p| p.rsplit_once('/').map_or(p, |(_, file)| file));
    let Some(module) = file.and_then(|file| file.strip_suffix(".py")) else {
        return Some(Vec::new());
    };
    let import = children(tree.root_node())
        .into_iter()
        .filter(|statement| statement.kind() == "import_statement")
        .flat_map(children)
        .find(|name| {
            name.kind() == "dotted_name"
                && name.named_child_count() == 1
                && src.get(name.byte_range()) == Some(module)
        });
    let Some(import) = import else {
        return Some(Vec::new());
    };
    if !reaches(files, f, home, v, import)? {
        return Some(Vec::new());
    }
    let quoted = format!("{module}.{class}");
    let mut unsure = false;
    let mut found = Vec::new();
    walk(tree, |node| match node.kind() {
        "string_content" => {
            let names_module = src
                .get(node.byte_range())
                .and_then(|text| text.strip_suffix(module))
                .is_some_and(|before| before.ends_with('.'));
            unsure |= names_module || names_class(node, class, src);
        }
        // Another import of the module is unsure too.
        "identifier" if src.get(node.byte_range()) == Some(module) => {
            unsure |= node.parent() != Some(import) && !only_reads_module(node);
        }
        "attribute"
            if field(node, "attribute", src) == Some(class)
                && node
                    .child_by_field_name("object")
                    .is_some_and(|o| o.kind() == "identifier")
                && field(node, "object", src) == Some(module) =>
        {
            match role(node, src) {
                Role::Read => found.extend(lookup(node, &quoted, src).map(|found| Lookup {
                    line: Some(node.start_position().row + 1),
                    ..found
                })),
                _ => unsure = true,
            }
        }
        _ => {}
    });
    if unsure {
        return None;
    }
    if is_skipped(src) {
        found.clear();
    }
    Some(found)
}

/// Whether an identifier spelled like an imported module leaves the name and
/// the module as they are, and passes the module to nothing.
fn only_reads_module(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "attribute" => is("attribute") || !is_written(parent),
        "keyword_argument" => is("name"),
        // `from a import B` and `case a.E.B:`
        "dotted_name" => !binds(node),
        _ => false,
    }
}

/// The lookup in the enum that `node`, an identifier or `a.E`, names, if it is
/// one that should work. The text of the lookup calls the enum `class`.
fn lookup<'a>(node: Node, class: &str, src: &'a str) -> Option<Lookup<'a>> {
    let parent = node.parent()?;
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let (key, literal, [open, close]) = match parent.kind() {
        "subscript" if is("value") && !is_written(parent) => {
            let parts = children(parent);
            let [_, index] = parts.as_slice() else {
                return None;
            };
            // `E["A",]` has a tuple as its key.
            let mut cursor = parent.walk();
            if parent.children(&mut cursor).any(|c| c.kind() == ",") {
                return None;
            }
            if index.kind() != "string" {
                return None;
            }
            (Key::Name(plain_text(*index, src)?), *index, ["[", "]"])
        }
        "call" if is("function") => {
            let arguments = children(parent.child_by_field_name("arguments")?);
            let [argument] = arguments.as_slice() else {
                return None;
            };
            if !matches!(
                argument.kind(),
                "string" | "integer" | "float" | "unary_operator"
            ) {
                return None;
            }
            (
                Key::Value(self::literal(*argument, src)?),
                *argument,
                ["(", ")"],
            )
        }
        _ => return None,
    };
    if may_fail(parent, src) {
        return None;
    }
    let literal = src.get(literal.byte_range())?;
    Some(Lookup {
        key,
        text: format!("{class}{open}{literal}{close}"),
        line: None,
    })
}

/// What an identifier does to its name.
enum Role<'t> {
    /// It binds nothing, leaves the enum as it is and tests for no member.
    Read,
    /// It names this top-level class.
    Class,
    /// A top-level `from module import` binds it, without an alias.
    Import(Node<'t>),
    /// Another import, which may bind it to the enum.
    UnclearImport,
    /// Anything else.
    Unsure,
}

fn role<'t>(node: Node<'t>, src: &str) -> Role<'t> {
    let Some(parent) = node.parent() else {
        return Role::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let above = parent.parent();
    let read = match parent.kind() {
        "attribute" => is("object") && !is_written(parent),
        "call" => is("function"),
        "keyword_argument" => is("name"),
        "subscript" | "return_statement" | "binary_operator" => true,
        // `"a" in E` tests for a member.
        "comparison_operator" => !tests_membership(parent),
        "for_statement" => is("right"),
        "for_in_clause" => is("right") && !is_searched(parent),
        "argument_list" => above.is_some_and(|call| {
            call.kind() == "call"
                && matches!(
                    field(call, "function", src),
                    Some("isinstance" | "issubclass" | "len" | "list" | "set" | "sorted" | "tuple")
                )
                && !is_searched(call)
        }),
        "type" => !binds(node),
        "class_definition" if is("name") && above.is_some_and(|a| a.kind() == "module") => {
            return Role::Class;
        }
        "dotted_name" => match (imported(parent), above.map(|a| a.kind())) {
            (Some(module), _) => return Role::Import(module),
            (
                None,
                Some(
                    "import_statement"
                    | "import_from_statement"
                    | "aliased_import"
                    | "relative_import",
                )
                | None,
            ) => return Role::UnclearImport,
            // `case E.A:`
            _ => !binds(node),
        },
        "aliased_import" => return Role::UnclearImport,
        _ => false,
    };
    match read {
        true => Role::Read,
        false => Role::Unsure,
    }
}

/// Whether a comparison has an `in` or `not in`.
fn tests_membership(comparison: Node) -> bool {
    let mut cursor = comparison.walk();
    let mut parts = comparison.children(&mut cursor);
    parts.any(|c| matches!(c.kind(), "in" | "not in"))
}

/// Whether `node`, which goes over the members, is in an operand of `in`:
/// `"A" in [m.name for m in E]` tests for a member like `"A" in E`.
fn is_searched(node: Node) -> bool {
    let mut above = node.parent();
    while let Some(n) = above {
        match n.kind() {
            "comparison_operator" if tests_membership(n) => return true,
            "block" | "module" => return false,
            _ => above = n.parent(),
        }
    }
    false
}

/// The module of the top-level `from M import name` that `name`, a
/// `dotted_name`, is imported by without an alias.
fn imported(name: Node) -> Option<Node> {
    let statement = name.parent()?;
    if statement.kind() != "import_from_statement"
        || name.named_child_count() != 1
        || statement.parent()?.kind() != "module"
    {
        return None;
    }
    let module = statement.child_by_field_name("module_name")?;
    (module != name).then_some(module)
}

/// Whether the text of a string names the enum (`"E"`, `"b.E"`), but not in
/// `__all__` or as an annotation.
fn names_class(content: Node, class: &str, src: &str) -> bool {
    let names = src
        .get(content.byte_range())
        .and_then(|text| text.strip_suffix(class))
        .is_some_and(|before| before.is_empty() || before.ends_with('.'));
    let harmless = || {
        let list = content.parent()?.parent()?;
        if list.kind() == "type" {
            return Some(true);
        }
        let assignment = list.parent()?;
        Some(
            matches!(list.kind(), "list" | "tuple")
                && matches!(assignment.kind(), "assignment" | "augmented_assignment")
                && field(assignment, "left", src) == Some("__all__"),
        )
    };
    names && !harmless().unwrap_or(false)
}

/// Whether `module`, which `f` imports from, is `home` in version `v`. `None`
/// if it can't be read or may be one of two files.
fn reaches<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> Option<bool> {
    let path = f.path?;
    let paths = py_module_paths(module, path, f.src[v])?;
    let mut present = files.iter().filter(|m| {
        m.lang == Language::Python
            && !m.src[v].is_empty()
            && m.path.is_some_and(|p| paths.iter().any(|c| c == p))
    });
    let only_home = match (present.next(), present.next()) {
        (Some(only), None) => std::ptr::eq(only, home),
        (None, _) => false,
        _ => return None,
    };
    // `from a import E` in `p/b.py` may mean a `p/a.py` the merge left alone.
    let dir = |path: &str| path.rsplit_once('/').map(|(dir, _)| dir.to_string());
    let short = module.kind() == "dotted_name" && module.named_child_count() == 1;
    Some(only_home && (!short || home.path.is_some_and(|p| dir(p) == dir(path))))
}

/// Whether a statement assigns to or deletes `node`, alone or in a list of
/// targets.
fn is_written(node: Node) -> bool {
    let mut node = node;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "tuple"
            | "list"
            | "expression_list"
            | "parenthesized_expression"
            | "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat"
            | "list_splat_pattern" => node = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return parent.child_by_field_name("left") == Some(node);
            }
            kind => return matches!(kind, "delete_statement" | "as_pattern_target"),
        }
    }
    false
}

/// Whether the lookup may be there to fail, or never run.
fn may_fail(lookup: Node, src: &str) -> bool {
    let has = |n: Node, words: &[&str]| {
        src.get(n.byte_range())
            .map_or(true, |text| words.iter().any(|word| text.contains(word)))
    };
    let mut above = lookup.parent();
    while let Some(n) = above {
        let fails = match n.kind() {
            "try_statement" | "lambda" | "type" => true,
            // `pytest.raises`, `assertRaises`, `contextlib.suppress`
            "with_statement" => has(n, &["aises", "suppress"]),
            "decorated_definition" => children(n)
                .into_iter()
                .filter(|c| c.kind() == "decorator")
                .any(|c| has(c, &["xfail", "skip", "expectedFailure"])),
            _ => false,
        };
        if fails {
            return true;
        }
        above = n.parent();
    }
    false
}

/// `text`, cut to [`MAX_QUOTE`] characters.
fn shortened(text: &str) -> Cow<'_, str> {
    match text.char_indices().nth(MAX_QUOTE) {
        Some((end, _)) => Cow::Owned(format!("{}...", text.get(..end).unwrap_or_default())),
        None => Cow::Borrowed(text),
    }
}

/// The text of a field of `node`.
fn field<'a>(node: Node, name: &str, src: &'a str) -> Option<&'a str> {
    src.get(node.child_by_field_name(name)?.byte_range())
}

/// The named children of `node` without comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !n.is_extra())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{analyze, OURS, THEIRS};
    use super::*;

    const BOTH: &str = "class E(Enum):\n    A = 1\n    B = 2\n";
    const ONE: &str = "class E(Enum):\n    B = 2\n";

    /// What [`removed_members`] finds, which can't reach a tree.
    fn found(src: [&str; 4]) -> [Vec<String>; 2] {
        let f = analyze(Language::Python, None, src).unwrap();
        [(OURS, THEIRS), (THEIRS, OURS)].map(|(x, y)| {
            removed_members(&f.src, &f.defs, x, y)
                .into_iter()
                .flat_map(|(class, all)| all.into_iter().map(move |m| format!("{class}.{m}")))
                .collect()
        })
    }

    #[test]
    fn a_removal_is_found_on_its_side() {
        let a = vec!["E.A".to_string()];
        assert_eq!(found([BOTH, ONE, BOTH, ONE]), [a.clone(), Vec::new()]);
        assert_eq!(found([BOTH, BOTH, ONE, ONE]), [Vec::new(), a.clone()]);
        let renamed = BOTH.replace('A', "C");
        assert_eq!(found([BOTH, &renamed, BOTH, &renamed]), [a, Vec::new()]);
    }

    #[test]
    fn nothing_is_found_without_a_removal() {
        let added = format!("{BOTH}    C = 3\n");
        let edited = BOTH.replace('1', "7");
        let lookup = format!("{BOTH}\n\nX = E[\"A\"]\n");
        for src in [
            [BOTH; 4],
            [BOTH, &added, BOTH, &added],
            [BOTH, &edited, BOTH, &edited],
            [BOTH, &lookup, BOTH, &lookup],
            [BOTH, "", BOTH, ""],
            [BOTH, ONE, ONE, ONE],
            [BOTH, ONE, BOTH, BOTH],
        ] {
            assert!(found(src).iter().all(Vec::is_empty), "{src:?}");
        }
    }

    /// What [`changed_members`] finds, which can't reach a tree.
    fn edited(src: [&str; 4]) -> [Vec<String>; 2] {
        let f = analyze(Language::Python, None, src).unwrap();
        [(OURS, THEIRS), (THEIRS, OURS)].map(|(x, y)| {
            changed_members(&f.src, &f.entities, &f.defs, x, y)
                .into_iter()
                .flat_map(|(class, all)| all.into_iter().map(move |m| format!("{class}.{m}")))
                .collect()
        })
    }

    #[test]
    fn a_changed_value_is_found_on_its_side() {
        let seven = BOTH.replace('1', "7");
        let a = vec!["E.A".to_string()];
        assert_eq!(edited([BOTH, &seven, BOTH, &seven]), [a.clone(), vec![]]);
        assert_eq!(edited([BOTH, BOTH, &seven, &seven]), [vec![], a.clone()]);
        // The other side edits another member.
        let eight = BOTH.replace('2', "8");
        let merged = seven.replace('2', "8");
        let b = vec!["E.B".to_string()];
        assert_eq!(edited([BOTH, &seven, &eight, &merged]), [a, b]);
    }

    #[test]
    fn no_changed_value_is_found_without_one() {
        let added = format!("{BOTH}    C = 3\n");
        let method = format!("{BOTH}\n    def f(self):\n        return 1\n");
        let method_edited = method.replace("return 1", "return 7");
        let twice = format!("{BOTH}    A = 3\n");
        let twice_edited = twice.replace("A = 1", "A = 7");
        let seven = BOTH.replace('1', "7");
        for src in [
            [BOTH; 4],
            [BOTH, &added, BOTH, &added],
            [BOTH, ONE, BOTH, ONE],
            [&method, &method_edited, &method, &method_edited],
            [&twice, &twice_edited, &twice, &twice_edited],
            [BOTH, "", BOTH, ""],
            [BOTH, &seven, &seven, &seven],
            [BOTH, &seven, BOTH, BOTH],
        ] {
            assert!(edited(src).iter().all(Vec::is_empty), "{src:?}");
        }
    }

    #[test]
    fn the_text_gate_needs_a_literal_key() {
        for text in [
            "E[\"A\"]",
            "é = E['é']",
            "x = E ( 'a')",
            "E(\n    1)",
            "E(-1)",
            "E(.5)",
            "FE(1), E(1)",
        ] {
            assert!(may_look_up(text, "E"), "{text}");
        }
        for text in [
            "", "E", "E[", "E(", "E(é)", "éE(1)", "Eé(1)", "E[name]", "E()", "FE(1)", "E.A", "E é",
        ] {
            assert!(!may_look_up(text, "E"), "{text}");
        }
    }

    #[test]
    fn only_small_decimal_numbers_are_read() {
        for (text, value) in [("0", 0.0), ("12", 12.0), ("1_000", 1000.0), (".5", 0.5)] {
            assert_eq!(number(text), Some(value), "{text}");
        }
        assert_eq!(number("1."), Some(1.0));
        assert_eq!(number("9007199254740991"), Some(9_007_199_254_740_991.0));
        for text in ["9007199254740992", "0x10", "1e3", "1j", "", ".", "inf"] {
            assert_eq!(number(text), None, "{text}");
        }
    }
}
