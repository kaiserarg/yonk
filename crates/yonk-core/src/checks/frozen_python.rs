//! A write to a field of a Python dataclass that the other side made frozen,
//! or a new plain dataclass that inherits from it: one side turns
//! `@dataclass class P` into `@dataclass(frozen=True)` while the other adds
//! `p.x = 2`, `p.x += 1`, `del p.x` or `@dataclass class Q(P)`. The edits don't
//! touch, so the merge is clean. The write raises a `FrozenInstanceError` at
//! run time, and the class a `TypeError` at import. Both are reported as a
//! [`FindingKind::MissingField`]: the class no longer has the writable fields
//! that the other side's code was made for.
//!
//! # What counts
//!
//! `P` is a top-level class, the only binding of its name in its file, without
//! bases and with one decorator, the standard library's `@dataclass` or
//! `@dataclasses.dataclass`. It is readable in all four versions, frozen on
//! exactly one side, and merged frozen. `frozen=False` that becomes
//! `frozen=True` counts too.
//!
//! A write is an assignment, an augmented assignment or a `del` of a field, or
//! a field as the target of a `for` or `with`. It counts if its receiver is
//! surely a `P`: a name with one binding in its function, which is a parameter
//! `p: P`, an assignment `p: P = ..`, or an earlier `p = P(..)` whose block
//! contains the write. After a top-level `import a` or `import a as m`, that
//! may also be `p = a.P(..)` or `p = m.P(..)`, if the file binds the module's
//! name nowhere else; the message then names the line of the write. At module
//! level it is a name with one binding in the
//! whole file, an earlier `p = P(..)` or `p: P = P(..)`, and both statements
//! stand directly in the module.
//!
//! A write must also be new. Writes on any receiver are counted in all four
//! versions, because a new annotation or `P(..)` call can make the receiver of
//! an old write readable without adding one. The merge must have more of them than the side
//! that froze the class, and the other side more than base, by more than the
//! new ones with an unsure receiver explain: per file, and over all files, so
//! that moved code stays quiet. Each file and class gets one finding.
//!
//! An heir is a top-level class `Q(P)` with that one base, the only binding of
//! its name in its file, whose one decorator is the standard `@dataclass`
//! without `frozen=True`. It must be new on the other side: neither base nor
//! the freezing side has a decorated class `Q` with bases in any file of the
//! merge, and the freezing side has no heir of `P` at all. Each heir gets one
//! finding.
//!
//! The rest is unknown, or no break, and reports nothing:
//!
//! - a class with a base class or type parameters, a second decorator, a
//!   decorator argument that isn't readable (`frozen=flag`, `**opts`), its own
//!   `__setattr__`, `__delattr__` or `__new__`, or a body with anything but
//!   fields, plain assignments and functions;
//! - for writes only: a class that a merged file subclasses, or whose name a
//!   merged file mentions beside a `__setattr__` or `__delattr__` other than
//!   `object`'s, or that a merged file replaces (`a.P = Fake`, `del a.P`);
//! - a subclass that is itself frozen or no dataclass, or that has a second
//!   decorator, a metaclass, type parameters or a decorator argument that isn't
//!   readable;
//! - a class of which the freezing side itself still has a sure write: it was
//!   already broken;
//! - a write in a `try`, in a `with` that names an error, in a test that is
//!   expected to fail, or in a function that tests what it got (`isinstance`,
//!   `hasattr`, ...);
//! - a file with a star import, or that mentions `setattr`, `patch`, `globals`
//!   or `FrozenInstanceError`;
//! - `p.x[0] = 1`, `p.x.y = 1` and the bare annotation `p.x: int`, which are
//!   legal, and `object.__setattr__(p, "x", 2)`;
//! - a `ClassVar`, an `InitVar` or a name that is no field at all.
//!
//! Also missed:
//!
//! - in a function, a parameter without an annotation, `p = make()`,
//!   `p = q = P(1)`, `p, q = P(1), 2`, and a `p = P(1)` in a block that doesn't
//!   contain the write, such as an `if` before it;
//! - `self.x = 2` in a method of the class;
//! - a module-level write inside a block (`if`, `for`, `with`, ...);
//! - an heir with several bases or the base `a.P`, one inside a block, a
//!   function or a class, and an old subclass with bases and another decorator
//!   that becomes a dataclass or gets the base `P`;
//! - a quoted annotation, `Optional[P]`, `P | None` and the like;
//! - a class imported under `if TYPE_CHECKING`, inside a function or another
//!   block, or through a module that re-exports it;
//! - a class of a module imported with `import pkg.a` or `from pkg import a`,
//!   and after `import a` the annotation `p: a.P` and a module-level
//!   `p = a.P(1)`;
//! - `from dataclasses import dataclass as d`, and other libraries' classes
//!   (`attrs`, pydantic);
//! - a write in a nested function to a name of the outer one;
//! - a class, a write or an heir in a file that the merge doesn't change.
//!
//! # Cost
//!
//! The entities say whether a side changed the decorators of a class to
//! mention `frozen`. Without that no tree is read, let alone parsed again, nor
//! when no file that the other side changed mentions the class once merged.
//! Heirs are looked for only in such a file in which the other side has another
//! class with `dataclass` in its decorators. One tree is held at a time.

use super::arity::py_module_paths;
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::collections::HashMap;
use tree_sitter::Node;

/// The longest statement that a message shows whole.
const MAX_SHOWN: usize = 60;

/// What one version of a file says about a dataclass.
struct Class<'a> {
    frozen: bool,
    fields: Vec<&'a str>,
}

/// A write to an attribute with the name of a field, on some receiver.
struct Write<'a> {
    /// The functions and classes around it, outermost last.
    place: String,
    receiver: &'a str,
    field: &'a str,
    /// The receiver surely is an instance of the class, and nothing around the
    /// write expects it to fail.
    sure: bool,
    /// The statement, or only the attribute when that is too long to show.
    text: &'a str,
    /// The line, from 1, if the instance is made through the module.
    line: Option<usize>,
}

/// How a file names the class where it makes an instance.
#[derive(Clone, Copy)]
enum Made<'a> {
    /// `P(..)`: the local name of the class.
    Name(&'a str),
    /// `a.P(..)`: the local name of the module, and the class.
    Member(&'a str, &'a str),
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in files {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for class in candidates(files, home, side) {
                // `None`: something can't be read, so nothing is known.
                if let Some(found) = check_class(files, opaque, home, side, class) {
                    out.extend(found);
                }
                if let Some(found) = check_heirs(files, opaque, home, side, class) {
                    out.extend(found);
                }
            }
        }
    }
}

/// The classes of `home` whose decorators `side` changed to mention `frozen`,
/// if the other side changed a file that mentions them. Reads no tree.
fn candidates<'f>(files: &[FileAnalysis], home: &'f FileAnalysis, side: MergeSide) -> Vec<&'f str> {
    let (x, y) = (side.version(), side.other().version());
    if home.src[x] == home.src[BASE]
        || !readable(home)
        || !mentions(home.src[x], "frozen")
        || !mentions(home.src[MERGED], "frozen")
    {
        return Vec::new();
    }
    let used = |class: &str| {
        files
            .iter()
            .any(|f| f.src[y] != f.src[BASE] && readable(f) && mentions(f.src[MERGED], class))
    };
    class_heads(home, x)
        .filter(|(class, head)| {
            mentions(head, "frozen")
                && class_heads(home, BASE).any(|(c, old)| c == *class && old != *head)
                && used(class)
        })
        .map(|(class, _)| class)
        .collect()
}

/// Each top-level class of version `v`, with the text before its `class`: its
/// decorators.
fn class_heads<'f>(
    home: &'f FileAnalysis,
    v: usize,
) -> impl Iterator<Item = (&'f str, &'f str)> + 'f {
    let src = home.src[v];
    home.entities[v].iter().filter_map(move |e| {
        if e.kind != EntityKind::Class || e.name.contains(['.', '/', '#']) {
            return None;
        }
        let span = src.get(e.span.clone())?;
        let mut head = 0;
        for line in span.split_inclusive('\n') {
            if line.trim_start().starts_with("class ") {
                break;
            }
            head += line.len();
        }
        Some((e.name.as_str(), span.get(..head)?))
    })
}

/// The new writes to fields of `class` of `home`, which `side` made frozen;
/// `None` when something can't be read.
fn check_class<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    class: &str,
) -> Option<Vec<Finding>> {
    let (x, y) = (side.version(), side.other().version());
    let read = |v: usize| read_class(home.tree(v)?.root_node(), home.src[v], class);
    let mut fields = read(MERGED).filter(|c| c.frozen)?.fields;
    let python: Vec<_> = files.iter().filter(|f| readable(f)).collect();
    let all_writes = |v: usize, fields: &[&str]| -> Option<Vec<Vec<Write<'a>>>> {
        let each = python.iter();
        each.map(|f| writes(files, f, v, home, class, fields))
            .collect()
    };

    // The merged writes first: mostly there are none.
    let mut after = all_writes(MERGED, &fields)?;
    if !after.iter().flatten().any(|w| w.sure) {
        return None;
    }
    let other = read(y).filter(|c| !c.frozen)?;
    if !read(x)?.frozen || read(BASE)?.frozen {
        return None;
    }
    fields.retain(|f| other.fields.contains(f));
    for writes in &mut after {
        writes.retain(|w| fields.contains(&w.field));
    }

    let in_x = all_writes(x, &fields)?;
    if in_x.iter().flatten().any(|w| w.sure) {
        return None; // It was broken before the merge.
    }
    let (in_y, in_base) = (all_writes(y, &fields)?, all_writes(BASE, &fields)?);
    let total = added(in_x.iter().flatten(), after.iter().flatten());
    if total == 0 || added(in_base.iter().flatten(), in_y.iter().flatten()) == 0 {
        return None;
    }
    let mut broken = Vec::new();
    let sides = after.iter().zip(&in_x).zip(in_y.iter().zip(&in_base));
    for (f, ((m, x), (y, b))) in python.iter().zip(sides) {
        let new = added(x, m).min(total);
        if new == 0 || added(b, y) == 0 {
            continue;
        }
        // Name one that is new here, and not moved here from another file.
        let named = m.iter().find(|w| {
            w.sure
                && count(m, w) > count(x, w)
                && count(after.iter().flatten(), w) > count(in_x.iter().flatten(), w)
        });
        if let Some(named) = named {
            broken.push((f, named, new));
        }
    }
    let unknown =
        |t: &&str| mentions(t, class) && (thaws(t) || fields.iter().any(|f| mentions(t, f)));
    if broken.is_empty() || opaque.iter().any(unknown) || may_thaw(files, class) {
        return None;
    }
    let findings = broken.into_iter().map(|(f, named, new)| {
        let more = match new - 1 {
            0 => String::new(),
            1 => " and 1 more such write".to_string(),
            n => format!(" and {n} more such writes"),
        };
        let line = named
            .line
            .map_or(String::new(), |n| format!(" on line {n}"));
        Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: class.to_string(),
            side: Some(side),
            message: format!(
                "{} made the dataclass `{class}` frozen, but {} added the write `{}`{line}{more}",
                side.name(),
                side.other().name(),
                named.text,
            ),
        }
    });
    Some(findings.collect())
}

/// The new plain dataclasses that inherit from `class` of `home`, which `side`
/// made frozen; `None` when there are none or something can't be read.
fn check_heirs<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    class: &str,
) -> Option<Vec<Finding>> {
    let (x, y) = (side.version(), side.other().version());
    let changed: Vec<_> = files
        .iter()
        .filter(|f| f.src[y] != f.src[BASE] && readable(f) && may_have_heirs(f, y, class))
        .filter(|f| mentions(f.src[MERGED], class))
        .collect();
    if changed.is_empty() {
        return None;
    }
    let read = |v: usize| read_class(home.tree(v)?.root_node(), home.src[v], class);
    read(MERGED).filter(|c| c.frozen)?;
    let mut merged = Vec::new();
    for f in changed {
        let names = heirs(files, f, MERGED, home, class)?;
        if !names.is_empty() {
            merged.push((f, names));
        }
    }
    if merged.is_empty() || !read(x)?.frozen || read(y)?.frozen || read(BASE)?.frozen {
        return None;
    }
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        if may_have_heirs(f, x, class) && !heirs(files, f, x, home, class)?.is_empty() {
            return None; // It was broken before the merge.
        }
    }
    let mut out = Vec::new();
    for (f, names) in merged {
        let added = heirs(files, f, y, home, class)?;
        for heir in names {
            if !added.contains(&heir)
                || opaque.iter().any(|t| mentions(t, heir))
                || files.iter().any(|f| may_have_had(f, [BASE, x], heir))
            {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: class.to_string(),
                side: Some(side),
                message: format!(
                    "{} made the dataclass `{class}` frozen, but {} made the dataclass `{heir}`, which is not frozen, inherit from it",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }
    Some(out)
}

/// Whether version `v` of `f` mentions `class` and has another class with
/// `dataclass` in its decorators. Reads no tree.
fn may_have_heirs(f: &FileAnalysis, v: usize, class: &str) -> bool {
    mentions(f.src[v], class)
        && class_heads(f, v).any(|(name, head)| name != class && mentions(head, "dataclass"))
}

/// The top-level classes in version `v` of `f` that surely are dataclasses,
/// not frozen, with `class` of `home` as their only base. `None` when the
/// version can't be read.
fn heirs<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    home: &FileAnalysis<'a>,
    class: &str,
) -> Option<Vec<&'a str>> {
    let src = f.src[v];
    if !f.tree_ok(v) {
        return None;
    }
    let tree = f.tree(v)?;
    let root = tree.root_node();
    if dynamic(src) || any_under(root, |n| n.kind() == "wildcard_import") {
        return Some(Vec::new());
    }
    // What the file calls the class, and where its definition ends.
    let known = if std::ptr::eq(f, home) {
        find_class(root, src, class)
            .and_then(|(_, def)| Some((def_name(def, src)?, def.end_byte())))
    } else {
        imported_as(files, f, v, root, home, class).map(|local| (local, 0))
    };
    let Some((local, from)) = known else {
        return Some(Vec::new());
    };
    let heir = |outer: Node| -> Option<&'a str> {
        let def = undecorated(outer);
        if def.kind() != "class_definition"
            || outer.start_byte() < from
            || def.child_by_field_name("type_parameters").is_some()
        {
            return None;
        }
        let bases = children(def.child_by_field_name("superclasses")?);
        let [base] = bases.as_slice() else {
            return None;
        };
        if base.kind() != "identifier" || text(*base, src)? != local {
            return None;
        }
        let name = def_name(def, src)?;
        (!read_decorator(root, outer, src)? && bindings(root, name, src) == 1).then_some(name)
    };
    Some(children(root).into_iter().filter_map(heir).collect())
}

/// Whether one of `versions` of `f` has a decorated class `name` with bases,
/// at any depth. In doubt, it has.
fn may_have_had(f: &FileAnalysis, versions: [usize; 2], name: &str) -> bool {
    f.lang == Language::Python
        && versions.into_iter().any(|v| {
            let src = f.src[v];
            if !mentions(src, name) {
                return false;
            }
            let Some(tree) = f.tree(v).filter(|_| f.tree_ok(v)) else {
                return true;
            };
            let found = any_under(tree.root_node(), |n| {
                n.kind() == "class_definition"
                    && def_name(n, src) == Some(name)
                    && n.child_by_field_name("superclasses").is_some()
                    && n.parent()
                        .is_some_and(|p| p.kind() == "decorated_definition")
            });
            found
        })
}

/// How many of `writes` are in the same place, to the same field of the same
/// receiver, as `like`.
fn count<'w, 'a: 'w>(writes: impl IntoIterator<Item = &'w Write<'a>>, like: &Write) -> usize {
    writes
        .into_iter()
        .filter(|w| w.receiver == like.receiver && w.field == like.field && w.place == like.place)
        .count()
}

/// How many sure writes `after` surely has that `before` doesn't: by how many
/// writes it grew, whatever their receivers, less those that may be new ones
/// with an unsure receiver.
fn added<'w, 'a: 'w>(
    before: impl IntoIterator<Item = &'w Write<'a>>,
    after: impl IntoIterator<Item = &'w Write<'a>>,
) -> usize {
    let (mut old, mut unsure) = (0usize, 0usize);
    let mut left: HashMap<_, usize> = HashMap::new();
    for w in before {
        old += 1;
        *left
            .entry((w.place.as_str(), w.receiver, w.field))
            .or_default() += 1;
    }
    let mut new = 0usize;
    for w in after {
        new += 1;
        if w.sure {
            continue;
        }
        match left.get_mut(&(w.place.as_str(), w.receiver, w.field)) {
            Some(n) if *n > 0 => *n -= 1,
            _ => unsure += 1,
        }
    }
    new.saturating_sub(old + unsure)
}

/// Whether `text` has a `__setattr__` or `__delattr__` other than `object`'s,
/// which may make a frozen class writable again.
fn thaws(text: &str) -> bool {
    ["__setattr__", "__delattr__"].iter().any(|name| {
        text.match_indices(name)
            .any(|(i, _)| !text.get(..i).is_some_and(|t| t.ends_with("object.")))
    })
}

/// Whether a merged Python file may subclass `class`, replace its
/// `__setattr__`, or replace the class itself in its module.
fn may_thaw(files: &[FileAnalysis], class: &str) -> bool {
    files.iter().any(|f| {
        let src = f.src[MERGED];
        if f.lang != Language::Python || !mentions(src, class) {
            return false;
        }
        if thaws(src) {
            return true;
        }
        let Some(tree) = f.tree(MERGED).filter(|_| f.tree_ok(MERGED)) else {
            return true;
        };
        let mut names = vec![class];
        let mut bases = Vec::new();
        let mut replaced = false;
        walk(&tree, |n| match n.kind() {
            // `a.P = Fake`: `a.P(..)` looks the class up when it runs.
            "attribute" => {
                replaced |= n
                    .child_by_field_name("attribute")
                    .and_then(|a| text(a, src))
                    == Some(class)
                    && is_write(n);
            }
            "class_definition" => bases.extend(
                n.child_by_field_name("superclasses")
                    .and_then(|b| text(b, src)),
            ),
            "aliased_import" if text(n, src).is_some_and(|t| mentions(t, class)) => {
                names.extend(n.child_by_field_name("alias").and_then(|a| text(a, src)));
            }
            _ => {}
        });
        replaced || bases.iter().any(|b| names.iter().any(|n| mentions(b, n)))
    })
}

/// Whether `f` is a Python file whose four versions all parse.
fn readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v))
}

/// Whether the text of a file makes what its names and attributes mean unsure.
fn dynamic(src: &str) -> bool {
    ["setattr", "patch", "globals"]
        .iter()
        .any(|word| mentions(src, word))
}

/// The dataclass `class` in the version with this `root` and `src`; `None`
/// when it isn't surely a standard one, or something about it is unclear.
fn read_class<'a>(root: Node, src: &'a str, class: &str) -> Option<Class<'a>> {
    if dynamic(src) {
        return None;
    }
    let (outer, def) = find_class(root, src, class)?;
    if def.child_by_field_name("superclasses").is_some()
        || def.child_by_field_name("type_parameters").is_some()
        || any_under(root, |n| n.kind() == "wildcard_import")
    {
        return None;
    }
    let frozen = read_decorator(root, outer, src)?;

    // Each name that the body binds, with the annotation of a field.
    let mut bound: Vec<(&str, Option<&str>)> = Vec::new();
    for stmt in children(def.child_by_field_name("body")?) {
        let inner = undecorated(stmt);
        match inner.kind() {
            "pass_statement" => {}
            "function_definition" => bound.push((def_name(inner, src)?, None)),
            "expression_statement" => match children(inner).as_slice() {
                [only] if matches!(only.kind(), "string" | "ellipsis") => {}
                [only] if only.kind() == "assignment" => {
                    let left = only.child_by_field_name("left")?;
                    if left.kind() != "identifier" {
                        return None;
                    }
                    let annotation = match only.child_by_field_name("type") {
                        Some(t) => Some(text(t, src)?),
                        None => None,
                    };
                    bound.push((text(left, src)?, annotation));
                }
                _ => return None,
            },
            _ => return None,
        }
    }
    if bound
        .iter()
        .any(|(name, _)| matches!(*name, "__setattr__" | "__delattr__" | "__new__"))
    {
        return None;
    }
    let is_field = |name: &str, annotation: &str| {
        !["ClassVar", "InitVar", "KW_ONLY"]
            .iter()
            .any(|word| mentions(annotation, word))
            && bound.iter().filter(|(n, _)| *n == name).count() == 1
    };
    let fields = bound
        .iter()
        .filter(|(name, annotation)| annotation.is_some_and(|a| is_field(name, a)))
        .map(|(name, _)| *name)
        .collect();
    Some(Class { frozen, fields })
}

/// Whether the only decorator of `outer`, the standard `dataclass`, makes the
/// class frozen; `None` when it is another one or can't be read.
fn read_decorator(root: Node, outer: Node, src: &str) -> Option<bool> {
    if outer.kind() != "decorated_definition" {
        return None;
    }
    let decorators: Vec<_> = children(outer)
        .into_iter()
        .filter(|d| d.kind() == "decorator")
        .collect();
    let [decorator] = decorators.as_slice() else {
        return None;
    };
    let expression = *children(*decorator).first()?;
    let (function, arguments) = match expression.kind() {
        "call" => (
            expression.child_by_field_name("function")?,
            Some(expression.child_by_field_name("arguments")?),
        ),
        _ => (expression, None),
    };
    let standard = match text(function, src)? {
        "dataclass" => imports_dataclass(root, src) && bindings(root, "dataclass", src) == 1,
        "dataclasses.dataclass" => {
            imports_dataclasses(root, src) && bindings(root, "dataclasses", src) == 1
        }
        _ => false,
    };
    if !standard {
        return None;
    }
    let mut frozen = None;
    for a in arguments.map(children).unwrap_or_default() {
        if a.kind() != "keyword_argument" {
            return None; // Positional, or `**opts`.
        }
        if text(a.child_by_field_name("name")?, src)? != "frozen" {
            continue;
        }
        let value = match a.child_by_field_name("value")?.kind() {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        if frozen.replace(value).is_some() {
            return None;
        }
    }
    Some(frozen.unwrap_or(false))
}

/// Whether a top-level `from dataclasses import dataclass` binds that name.
fn imports_dataclass(root: Node, src: &str) -> bool {
    children(root).into_iter().any(|s| {
        s.kind() == "import_from_statement"
            && s.child_by_field_name("module_name")
                .and_then(|m| text(m, src))
                == Some("dataclasses")
            && s.children_by_field_name("name", &mut s.walk())
                .any(|n| text(n, src) == Some("dataclass"))
    })
}

/// Whether a top-level `import dataclasses` binds that name.
fn imports_dataclasses(root: Node, src: &str) -> bool {
    children(root).into_iter().any(|s| {
        s.kind() == "import_statement"
            && s.children_by_field_name("name", &mut s.walk())
                .any(|n| text(n, src) == Some("dataclasses"))
    })
}

/// The writes in version `v` of `f` to an attribute called like one of
/// `fields`, on any receiver, in order. `None` when the version can't be read.
fn writes<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    home: &FileAnalysis<'a>,
    class: &str,
    fields: &[&str],
) -> Option<Vec<Write<'a>>> {
    let src = f.src[v];
    if !fields.iter().any(|name| mentions(src, name)) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut star = false;
    let mut found = Vec::new();
    walk(&tree, |n| {
        star |= n.kind() == "wildcard_import";
        if n.kind() == "attribute" && is_write(n) {
            let name = n
                .child_by_field_name("attribute")
                .and_then(|a| text(a, src));
            if let Some(name) = name.filter(|name| fields.contains(name)) {
                found.push((n, name));
            }
        }
    });
    if found.is_empty() {
        return Some(Vec::new());
    }
    let unsure = star
        || dynamic(src)
        || mentions(src, "FrozenInstanceError")
        || mentions(src, "pytestmark") && mentions(src, "xfail");
    // What the file calls the class. Without a name no receiver is sure.
    let local = if unsure {
        None
    } else if std::ptr::eq(f, home) {
        find_class(root, src, class).and_then(|(_, def)| def_name(def, src))
    } else {
        imported_as(files, f, v, root, home, class)
    };
    // What it calls the module, if another file has the class.
    let module = if unsure || std::ptr::eq(f, home) {
        None
    } else {
        module_as(files, f, v, root, home, class)
    };
    let mut out = Vec::new();
    for (n, field) in found {
        let object = n.child_by_field_name("object")?;
        let is = |made: Made| is_instance(object, made, src);
        let member = module.is_some_and(|module| is(Made::Member(module, class)));
        let instance = member || local.is_some_and(|local| is(Made::Name(local)));
        out.push(Write {
            place: place(n, src),
            receiver: text(object, src)?,
            field,
            sure: instance && !guarded(n, src),
            text: shown(n, src)?,
            line: member.then(|| n.start_position().row + 1),
        });
    }
    Some(out)
}

/// Whether a statement writes to the `attribute` node: `p.x: int` alone
/// doesn't.
fn is_write(attribute: Node) -> bool {
    is_target(attribute)
        && !ancestors(attribute)
            .find(|n| n.kind() == "assignment")
            .is_some_and(|n| n.child_by_field_name("right").is_none())
}

/// The text a message shows for the write to `attribute`.
fn shown<'a>(attribute: Node, src: &'a str) -> Option<&'a str> {
    let whole = ancestors(attribute)
        .find(|n| n.kind().ends_with("_statement"))
        .filter(|n| matches!(n.kind(), "expression_statement" | "delete_statement"))
        .and_then(|n| text(n, src))
        .filter(|t| !t.contains(['\n', '\r', '`']) && t.chars().count() <= MAX_SHOWN);
    whole.or_else(|| {
        text(attribute, src)
            .filter(|t| !t.contains(['\n', '\r', '`']))
            .or_else(|| text(attribute.child_by_field_name("attribute")?, src))
    })
}

/// Whether the expression `object` surely is an instance of the class that the
/// file names as `made` says: a name whose one binding in its function is a call
/// of it (see [`constructed`]). For a [`Made::Name`] it may also be annotated
/// with exactly that, or at module level be as [`is_module_instance`] says.
fn is_instance(object: Node, made: Made, src: &str) -> bool {
    if object.kind() != "identifier" {
        return false;
    }
    // Not just outside a running function: a default value is, too.
    if !ancestors(object).any(|n| matches!(n.kind(), "function_definition" | "class_definition")) {
        return match made {
            Made::Name(local) => is_module_instance(object, local, src).unwrap_or(false),
            Made::Member(..) => false,
        };
    }
    let (Some(name), Some(function)) = (text(object, src), running_function(object)) else {
        return false;
    };
    let mut binding = None;
    let several = any_under(function, |n| {
        n.kind() == "identifier"
            && text(n, src) == Some(name)
            && binds(n)
            && binding.replace(n).is_some()
    });
    let (false, Some(parent)) = (several, binding.and_then(|b| b.parent())) else {
        return false;
    };
    if parent.child_by_field_name("type").is_none()
        && constructed(parent, object, function, made, src)
    {
        return true;
    }
    let Made::Name(local) = made else {
        return false;
    };
    let annotated = parent.child_by_field_name("type").is_some_and(|t| {
        matches!(children(t).as_slice(), [only] if only.kind() == "identifier")
            && text(t, src) == Some(local)
    });
    annotated
        && match parent.kind() {
            "typed_parameter" | "typed_default_parameter" => {
                parent.parent().map(|n| n.id())
                    == function.child_by_field_name("parameters").map(|n| n.id())
            }
            "assignment" => {
                ancestors(parent)
                    .find(|n| matches!(n.kind(), "function_definition" | "class_definition"))
                    .is_some_and(|n| n.id() == function.id())
                    && parent
                        .child_by_field_name("right")
                        .and_then(|r| text(r, src))
                        .is_some_and(|r| !r.contains("Mock"))
            }
            _ => false,
        }
}

/// Whether `assignment`, the parent of the one binding in `function` of the name
/// `object`, is a plain `p = P(..)` of the class, named as `made` says, and
/// surely ran before `object` is read: it is an earlier statement of a block
/// around `object`.
fn constructed(assignment: Node, object: Node, function: Node, made: Made, src: &str) -> bool {
    if assignment.kind() != "assignment" {
        return false;
    }
    // A chained `q = p = P(..)` has another assignment as its parent.
    let Some(statement) = assignment
        .parent()
        .filter(|n| n.kind() == "expression_statement")
    else {
        return false;
    };
    let (Some(left), Some(right), Some(block)) = (
        assignment.child_by_field_name("left"),
        assignment.child_by_field_name("right"),
        statement.parent(),
    ) else {
        return false;
    };
    let Some(callee) = right.child_by_field_name("function") else {
        return false;
    };
    left.kind() == "identifier"
        && right.kind() == "call"
        && calls(callee, made, src)
        // Not in the body of a class inside the function.
        && ancestors(assignment)
            .find(|n| matches!(n.kind(), "function_definition" | "class_definition"))
            .is_some_and(|n| n.id() == function.id())
        && statement.end_byte() <= object.start_byte()
        && ancestors(object).any(|n| n.id() == block.id())
}

/// Whether `callee`, the function of a call, is the class named as `made` says.
fn calls(callee: Node, made: Made, src: &str) -> bool {
    let is = |n: Option<Node>, name: &str| {
        n.is_some_and(|n| n.kind() == "identifier" && text(n, src) == Some(name))
    };
    match made {
        Made::Name(local) => is(Some(callee), local),
        Made::Member(module, class) => {
            callee.kind() == "attribute"
                && is(callee.child_by_field_name("object"), module)
                && is(callee.child_by_field_name("attribute"), class)
        }
    }
}

/// Whether the name `object`, in a statement directly in the module, surely is
/// an instance of the class that the file calls `local`: its one binding in the
/// file is an earlier `p = P(..)` directly in the module.
fn is_module_instance(object: Node, local: &str, src: &str) -> Option<bool> {
    let name = text(object, src)?;
    let in_module = |n: Node| n.parent().is_some_and(|p| p.kind() == "module");
    // The targets of `for`, `with` and a comprehension may never be assigned.
    let write = ancestors(object)
        .find(|n| n.kind() == "for_in_clause" || n.kind().ends_with("_statement"))
        .filter(|n| matches!(n.kind(), "expression_statement" | "delete_statement"))?;
    let root = write.parent().filter(|_| in_module(write))?;
    let mut binding = None;
    let several = any_under(root, |n| {
        n.kind() == "identifier"
            && text(n, src) == Some(name)
            && binds(n)
            && binding.replace(n).is_some()
    });
    if several {
        return None;
    }
    let left = binding?;
    let assignment = left.parent().filter(|n| n.kind() == "assignment")?;
    let statement = assignment
        .parent()
        .filter(|n| n.kind() == "expression_statement")?;
    let right = assignment.child_by_field_name("right")?;
    let function = right.child_by_field_name("function")?;
    let annotation = assignment.child_by_field_name("type");
    Some(
        in_module(statement)
            && statement.end_byte() <= write.start_byte()
            && assignment.child_by_field_name("left")?.id() == left.id()
            && annotation.map_or(true, |t| text(t, src) == Some(local))
            && right.kind() == "call"
            && function.kind() == "identifier"
            && text(function, src) == Some(local),
    )
}

/// What version `v` of `f` calls `class` of `home`: `None` if it doesn't
/// import it, or when that name may mean something else.
fn imported_as<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    root: Node,
    home: &FileAnalysis<'a>,
    class: &str,
) -> Option<&'a str> {
    let src = f.src[v];
    if !mentions(src, class) {
        return None;
    }
    let mut locals = Vec::new();
    for stmt in children(root) {
        if stmt.kind() != "import_from_statement" {
            continue;
        }
        let Some(module) = stmt.child_by_field_name("module_name") else {
            continue;
        };
        for name in stmt.children_by_field_name("name", &mut stmt.walk()) {
            let (original, local) = match name.kind() {
                "aliased_import" => (
                    name.child_by_field_name("name")?,
                    name.child_by_field_name("alias")?,
                ),
                _ => (name, name),
            };
            if text(original, src) == Some(class) && reaches(files, f, home, v, module) {
                locals.push(text(local, src)?);
            }
        }
    }
    match locals.as_slice() {
        [local] if bindings(root, local, src) == 1 => Some(local),
        _ => None,
    }
}

/// What version `v` of `f` calls the module `home`, after a top-level
/// `import a` or `import a as m`: `None` if it doesn't import it so, or when
/// that name may mean something else.
fn module_as<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    v: usize,
    root: Node,
    home: &FileAnalysis<'a>,
    class: &str,
) -> Option<&'a str> {
    let src = f.src[v];
    if !mentions(src, class) || src.contains("sys.modules") {
        return None;
    }
    let mut locals = Vec::new();
    for stmt in children(root) {
        if stmt.kind() != "import_statement" {
            continue;
        }
        for name in stmt.children_by_field_name("name", &mut stmt.walk()) {
            let (module, local) = match name.kind() {
                "aliased_import" => (
                    name.child_by_field_name("name")?,
                    name.child_by_field_name("alias")?,
                ),
                _ => (name, name),
            };
            // `import pkg.a` binds `pkg`.
            if children(module).len() == 1 && reaches(files, f, home, v, module) {
                locals.push(text(local, src)?);
            }
        }
    }
    match locals.as_slice() {
        [local] if bindings(root, local, src) == 1 => Some(local),
        _ => None,
    }
}

/// Whether the code around `node` expects that the write may fail, or tests
/// what it got.
fn guarded(node: Node, src: &str) -> bool {
    // In doubt, it does.
    let has = |n: Node, words: &[&str]| {
        text(n, src).map_or(true, |t| {
            let t = t.to_lowercase();
            words.iter().any(|w| t.contains(w))
        })
    };
    ancestors(node).any(|n| match n.kind() {
        "try_statement" => true,
        // `pytest.raises`, `assertRaises`, `suppress`, `expect_error`, ...
        "with_statement" => children(n)
            .into_iter()
            .filter(|c| c.kind() == "with_clause")
            .any(|c| has(c, &["rais", "suppress", "err", "exc", "fail"])),
        "decorated_definition" => children(n)
            .into_iter()
            .filter(|d| d.kind() == "decorator")
            .any(|d| has(d, &["fail", "rais"])),
        "function_definition" => has(
            n,
            &[
                "callable(",
                "hasattr(",
                "getattr(",
                "isinstance(",
                "issubclass(",
                "type(",
            ],
        ),
        _ => false,
    })
}

/// Whether `module`, the name of a module that `f` imports, is `home` in
/// version `v` and no other file of the merge.
fn reaches<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> bool {
    let paths = f.path.and_then(|p| py_module_paths(module, p, f.src[v]));
    let mut present = files.iter().filter(|m| {
        m.lang == Language::Python
            && !m.src[v].is_empty()
            && m.path
                .is_some_and(|p| paths.iter().flatten().any(|c| c == p))
    });
    match (present.next(), present.next()) {
        (Some(only), None) => std::ptr::eq(only, home),
        _ => false,
    }
}

/// The names of the functions and classes around `node`.
fn place(node: Node, src: &str) -> String {
    let mut out = String::new();
    for n in ancestors(node) {
        if matches!(n.kind(), "function_definition" | "class_definition") {
            out.push_str(def_name(n, src).unwrap_or(""));
            out.push('.');
        }
    }
    out
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

/// The named children of `node` without comments.
fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    node.named_children(&mut node.walk())
        .filter(|c| c.kind() != "comment")
        .collect()
}

/// The nodes around `node`, inside out.
fn ancestors(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(node.parent(), |n| n.parent())
}

/// The statement `outer`, or the definition a `decorated_definition` wraps.
fn undecorated(outer: Node) -> Node {
    match outer.kind() {
        "decorated_definition" => outer.child_by_field_name("definition").unwrap_or(outer),
        _ => outer,
    }
}

fn def_name<'a>(def: Node, src: &'a str) -> Option<&'a str> {
    text(def.child_by_field_name("name")?, src)
}

/// The only top-level class called `class`, as (statement, definition), if
/// nothing else in the file binds its name.
fn find_class<'t>(root: Node<'t>, src: &str, class: &str) -> Option<(Node<'t>, Node<'t>)> {
    let (outer, def) = children(root)
        .into_iter()
        .map(|outer| (outer, undecorated(outer)))
        .find(|(_, def)| def.kind() == "class_definition" && def_name(*def, src) == Some(class))?;
    (bindings(root, class, src) == 1).then_some((outer, def))
}

fn nearest_function(node: Node) -> Option<Node> {
    // `Node::parent` ties the result to the tree, not to `node`.
    let mut at = node;
    while let Some(parent) = at.parent() {
        if parent.kind() == "function_definition" {
            return Some(parent);
        }
        at = parent;
    }
    None
}

/// The innermost function around `node`, if its body has `node`: a default
/// value and an annotation run outside.
fn running_function(node: Node) -> Option<Node> {
    let at = node;
    nearest_function(at).filter(|f| {
        f.child_by_field_name("body")
            .is_some_and(|b| b.start_byte() <= at.start_byte() && at.end_byte() <= b.end_byte())
    })
}

/// How often `name` is bound under `root`, in any scope.
fn bindings(root: Node, name: &str, src: &str) -> usize {
    let mut count = 0;
    any_under(root, |n| {
        if n.kind() == "identifier" && text(n, src) == Some(name) && binds(n) {
            count += 1;
        }
        false
    });
    count
}

/// Whether `found` holds for `node` or a node under it.
fn any_under<'t>(node: Node<'t>, mut found: impl FnMut(Node<'t>) -> bool) -> bool {
    let mut c = node.walk();
    loop {
        if found(c.node()) {
            return true;
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return false;
            }
        }
    }
}

/// Whether a statement assigns to `node` or deletes it.
fn is_target(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "expression_list"
            | "tuple"
            | "list"
            | "parenthesized_expression" => at = parent,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return parent
                    .child_by_field_name("left")
                    .is_some_and(|left| left.id() == at.id());
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether the `identifier` node `name` is bound there: by a statement, as a
/// parameter, by a pattern or as a type parameter. In doubt, it is.
fn binds(name: Node) -> bool {
    let Some(parent) = name.parent() else {
        return true;
    };
    let is = |n: Option<Node>| n.is_some_and(|n| n.id() == name.id());
    match parent.kind() {
        // Imports and `case` patterns.
        // The module of a `from .. import` isn't bound.
        "dotted_name" => !parent.parent().is_some_and(|s| {
            s.kind() == "import_from_statement"
                && s.child_by_field_name("module_name").map(|m| m.id()) == Some(parent.id())
        }),
        "aliased_import" | "splat_pattern" => true,
        "global_statement" | "nonlocal_statement" => true,
        "parameters" | "lambda_parameters" | "typed_parameter" => true,
        "list_splat_pattern" | "dictionary_splat_pattern" => true,
        "tuple_pattern" | "list_pattern" | "pattern_list" => true,
        "default_parameter"
        | "typed_default_parameter"
        | "named_expression"
        | "function_definition"
        | "class_definition" => is(parent.child_by_field_name("name")),
        // `case .. as k`; for `with k as x`, `x` is an `as_pattern_target`.
        "as_pattern" => !is(parent.named_child(0)),
        "splat_type" | "constrained_type" => true,
        "type" => parent.parent().is_some_and(|p| match p.kind() {
            "constrained_type" => true,
            "type_alias_statement" => p
                .child_by_field_name("left")
                .is_some_and(|l| l.id() == parent.id()),
            // Also the `[K]` of `list[K]`, which binds nothing.
            "type_parameter" => p
                .parent()
                .is_some_and(|d| matches!(d.kind(), "function_definition" | "class_definition")),
            _ => false,
        }),
        _ => is_target(name),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    const PLAIN: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n";
    const WRITER: &str = "from a import P\n\n\ndef f(p: P):\n    p.x = 2\n";
    const LOCAL: &str = "from a import P\n\n\ndef f():\n    p = P(1)\n    p.x = 2\n";

    /// The most source bytes re-parsed at once by [`run`] when `a.py` went
    /// from [`PLAIN`] to `new`, `b.py` from `before` to `after` on the other
    /// side and every tree was dropped, and its findings.
    fn cost(new: &str, before: &str, after: &str) -> (usize, usize) {
        let a = ("a.py", PLAIN, new, PLAIN, new);
        let b = ("b.py", before, before, after, after);
        let files: Vec<_> = [a, b]
            .into_iter()
            .map(|(path, base, ours, theirs, merged)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).expect("it parses")
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (peak, out.len())
    }

    #[test]
    fn reads_no_tree_without_a_newly_frozen_class() {
        let frozen = PLAIN.replace("@dataclass", "@dataclass(frozen=True)");
        for writer in [WRITER, LOCAL] {
            // An edit of the class that doesn't freeze it.
            assert_eq!(cost(&PLAIN.replace("int", "str"), "", writer), (0, 0));
            // The other side changed no file with the class.
            assert_eq!(cost(&frozen, writer, writer), (0, 0));
            // One tree at a time when there is one.
            assert_eq!(cost(&frozen, "", writer), (frozen.len(), 1));
        }
        assert_eq!(cost(&frozen, "", "def g(q):\n    q.x = 2\n"), (0, 0));
    }

    #[test]
    fn reads_one_tree_at_a_time_for_an_heir() {
        let frozen = PLAIN.replace("@dataclass", "@dataclass(frozen=True)");
        // Longer than `a.py`, so that the peak shows whether it was parsed.
        let import = "from dataclasses import dataclass\nfrom a import P\n";
        let plain = format!("{import}\n\nclass Q(P):\n    y: int\n{}", "#\n".repeat(99));
        let heir = plain.replace("class Q", "@dataclass\nclass Q");
        assert!(plain.len() > frozen.len());
        // No other dataclass: only the frozen class itself is read.
        assert_eq!(cost(&frozen, "", &plain), (frozen.len(), 0));
        assert_eq!(cost(&frozen, "", &heir), (heir.len(), 1));
    }
}
