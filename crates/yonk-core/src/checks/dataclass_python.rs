//! Python dataclasses and `NamedTuple`s: one side adds a field without a
//! default to a class (or removes the default of one) while the other side
//! adds a call that creates it without that field. The edits don't touch, so
//! the merge is clean, and the call raises a `TypeError` at runtime. It is
//! reported as a [`FindingKind::MissingField`] in the file of the call.
//!
//! The same happens when one side makes a field keyword-only, with
//! `kw_only=True` on the class or the field or with `_: KW_ONLY` before it,
//! while the other side adds a call that passes the field by position. That is
//! a [`FindingKind::ArityMismatch`] in the file of the call.
//!
//! # What counts
//!
//! The fields of a top-level class are known in all four versions, changed on
//! exactly one side, and merged as that side wrote them. A finding needs a
//! merged call `P(..)` that fits the old fields and not the new ones: it leaves
//! a required one unset, or passes by position one that is now keyword-only.
//! The other side added the call, in the file of the class or in one that has a
//! top-level `from M import P`, or `from M import P as Q` for a call `Q(..)`.
//! The call may also be `a.P(..)` in a file whose only binding of `a` is a
//! top-level `import a`, or `from p import a` for a module in a package, or
//! `m.P(..)` with `import a as m`. Every call in base, ours and theirs must fit
//! the fields of its own version.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a class with a base class, a decorator other than the standard
//!   `dataclass`, `init` in its arguments, an `__init__` or `__new__`, type
//!   parameters, or a statement in its body that may bind names unseen;
//! - a class that had `kw_only` in base, even `False`, on itself or a field, or
//!   whose file mentioned `KW_ONLY` there, even for another class;
//! - a `kw_only` other than `True` or `False`, a `KW_ONLY` that is aliased,
//!   quoted or there twice, and a private name;
//! - a file that uses the class's name in a way that may bind it to something
//!   else, has a star import, or mentions `setattr`, `patch` or `globals`;
//! - a class `P` when any file of the merge but prose, even an unreadable one,
//!   names `P.__init__` or `P.__new__`, or does so with a `Q` that any of them
//!   writes as `P as Q`, which may patch the constructor;
//! - a call `a.P(..)`, `m.P(..)` or `Q(..)` where the name before the dot or
//!   the parenthesis is bound twice or in another way;
//! - a call `a.P(..)` or `m.P(..)` where a second file of the merge may be the
//!   module or its package, or in a file that mentions `sys.modules`;
//! - `from p import a` when the `__init__.py` of `p`, or a file of the merge
//!   that Yonk can't read, names `a`, has a star import or mentions a way to
//!   bind names unseen, such as `__getattr__` ([`may_bind`]);
//! - a file that calls `P` through a form below that is not followed;
//! - a call with `*args`, `**kwargs` or a generator argument, or one that may
//!   be there to fail: in a `try`, a lambda, a `with` that expects an
//!   exception, a test marked `xfail` or `expectedFailure`, or a file whose
//!   `pytestmark` may mark every test `xfail`.
//!
//! Also missed: once a side brings in `kw_only` or `KW_ONLY`, a call that only
//! lacks a field that side made required; and a call whose positional argument
//! now sets another field without an error.
//!
//! Not followed: `import p.a`, `import p.a as m`, `from p import a as m`,
//! `from . import a`, a class with any base class, a subclass, and
//! `namedtuple(..)`.
//!
//! Not seen: a `p/__init__.py` that binds `a` but is not in the merge, since
//! neither side changed it. `from p import a` is then taken for the module.
//!
//! # Cost
//!
//! Nothing is walked, and no version parsed again, unless the entities show
//! that one side changed an annotated member of a class, or brought `kw_only`
//! into its decorator, and the other side changed a file that mentions the
//! class ([`candidates`]). A calling file is walked once more for each name
//! `P` is imported as, and for each `x` of its calls `x.P(..)` that may be the
//! module. One more walk looks for aliases of the module, only if some `x` is
//! not the module's own name.

use super::arity::py_module_paths;
use super::{
    mentions, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED,
    OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::{Node, Tree};

/// A longer call is shown as `P(..)`.
const MAX_SHOWN: usize = 60;

/// A parameter of the generated constructor.
#[derive(Debug, PartialEq, Eq)]
struct Field<'a> {
    name: &'a str,
    required: bool,
    /// It can only be passed by keyword.
    kw: bool,
}

/// What is known of a class in one version.
#[derive(Debug, PartialEq, Eq)]
struct Class<'a> {
    /// In the order of the class body.
    fields: Vec<Field<'a>>,
    /// The source mentions `kw_only` or `KW_ONLY`, whatever its value.
    kw_only: bool,
}

/// One `P(..)` call whose arguments are known.
struct Call<'a> {
    text: &'a str,
    positional: usize,
    keywords: Vec<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
enum Fit {
    Fits,
    /// Only required fields are missing.
    Missing,
    /// Too many arguments, or a keyword that is no open field.
    Wrong,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for home in files {
        for class in candidates(files, home) {
            check_class(files, opaque, home, class, out);
        }
    }
}

/// Whether `f` is a Python file whose four versions all parse.
fn readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && (0..4).all(|v| f.tree_ok(v))
}

/// The classes of `home` with an annotated member that one side added or
/// changed, or with a decorator it gave `kw_only`, while the other side changed
/// a file that mentions the class. Reads only the texts and entities.
fn candidates<'f>(files: &[FileAnalysis], home: &'f FileAnalysis) -> BTreeSet<&'f str> {
    let mut found = BTreeSet::new();
    if !readable(home)
        || !["dataclass", "NamedTuple"]
            .iter()
            .any(|word| mentions(home.src[MERGED], word))
    {
        return found;
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (v, other) = (side.version(), side.other().version());
        if home.src[v] == home.src[BASE]
            || !files
                .iter()
                .any(|f| f.lang == Language::Python && f.src[other] != f.src[BASE])
        {
            continue;
        }
        let members = |v: usize| {
            home.entities[v].iter().filter_map(move |e| {
                let name = strip_dup_suffix(&e.name);
                let (class, member) = name.split_once('.')?;
                let text = home.src[v].get(e.span.clone())?.trim();
                (!member.contains('.')).then_some((class, member, text))
            })
        };
        let before: BTreeSet<_> = members(BASE).collect();
        let changed = members(v)
            .filter(|m| annotates(m.2, m.1) && !before.contains(m))
            .map(|(class, ..)| class);
        // The entity of a class ends before its first member.
        let kw_only = |v: usize| {
            home.entities[v].iter().filter_map(move |e| {
                let text = home.src[v].get(e.span.clone())?;
                (e.kind == EntityKind::Class && mentions(text, "kw_only"))
                    .then(|| strip_dup_suffix(&e.name))
            })
        };
        let decorated = kw_only(v).filter(|class| !kw_only(BASE).any(|old| old == *class));
        for class in changed.chain(decorated) {
            if home.defs[BASE].contains_key(class)
                && !found.contains(class)
                && files.iter().any(|f| {
                    f.lang == Language::Python
                        && f.src[other] != f.src[BASE]
                        && mentions(f.src[MERGED], class)
                })
            {
                found.insert(class);
            }
        }
    }
    found
}

/// Whether a line of `text` starts with `name:`.
fn annotates(text: &str, name: &str) -> bool {
    text.lines().any(|line| {
        line.trim_start()
            .strip_prefix(name)
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    })
}

fn check_class<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    class: &str,
    out: &mut Vec<Finding>,
) {
    let read = |v: usize| read_class(&*home.tree(v)?, home.src[v], class);
    let (Some(base), Some(ours), Some(theirs)) = (read(BASE), read(OURS), read(THEIRS)) else {
        return;
    };
    if base.kw_only {
        return;
    }
    let (side, new) = match (ours != base, theirs != base) {
        (true, false) => (MergeSide::Ours, &ours),
        (false, true) => (MergeSide::Theirs, &theirs),
        _ => return,
    };
    // The fields that may break a call: now keyword-only, or newly required.
    let suspects: Vec<&str> = new
        .fields
        .iter()
        .filter(|f| {
            let mut old = base.fields.iter().filter(|b| b.name == f.name);
            match new.kw_only {
                true => f.kw && old.next().is_some(),
                false => f.required && !old.any(|b| b.required),
            }
        })
        .map(|f| f.name)
        .collect();
    if suspects.is_empty() || read(MERGED).as_ref() != Some(new) {
        return;
    }
    if patched(files, opaque, class) {
        return;
    }
    let mut found = Vec::new();
    for f in files.iter().filter(|f| readable(f)) {
        let known = [BASE, OURS, THEIRS, MERGED].map(|v| calls(files, opaque, f, home, v, class));
        let [Some(in_base), Some(in_ours), Some(in_theirs), Some(in_merged)] = known else {
            if std::ptr::eq(f, home) {
                return;
            }
            continue;
        };
        let fits = [(&in_base, &base), (&in_ours, &ours), (&in_theirs, &theirs)]
            .into_iter()
            .all(|(calls, class)| calls.iter().all(|c| fit(class, c) == Fit::Fits));
        if !fits {
            // Already broken before the merge.
            return;
        }
        let caller = match side {
            MergeSide::Ours => &in_theirs,
            MergeSide::Theirs => &in_ours,
        };
        let count = |calls: &[Call], text: &str| calls.iter().filter(|c| c.text == text).count();
        let mut causes = BTreeSet::new();
        let mut broken = Vec::new();
        for call in &in_merged {
            let breaks = match fit(new, call) {
                Fit::Fits => false,
                Fit::Missing => true,
                Fit::Wrong => new.kw_only,
            };
            if !breaks
                || fit(&base, call) != Fit::Fits
                || count(caller, call.text) <= count(&in_base, call.text)
            {
                continue;
            }
            let why: Vec<&str> = suspects
                .iter()
                .copied()
                .filter(|name| match new.kw_only {
                    true => by_position(&base, call, name),
                    // A field the call already set is not why it breaks.
                    false => !call.keywords.contains(name) && !by_position(&base, call, name),
                })
                .collect();
            if !why.is_empty() {
                causes.extend(why);
                broken.push(call);
            }
        }
        if let Some(first) = broken.first() {
            let causes = suspects.iter().copied().filter(|n| causes.contains(n));
            let (kind, change) = if new.kw_only {
                let moved: Vec<&str> = causes.collect();
                let change = format!("made the {} of `{class}` keyword-only", list(&moved));
                (FindingKind::ArityMismatch, change)
            } else {
                let (added, changed): (Vec<&str>, Vec<&str>) =
                    causes.partition(|name| !base.fields.iter().any(|b| b.name == *name));
                (FindingKind::MissingField, required(class, &added, &changed))
            };
            found.push(Finding {
                path: f.path.map(str::to_string),
                kind,
                symbol: class.to_string(),
                side: Some(side),
                message: format!(
                    "{} {change}, but {} added {}",
                    side.name(),
                    side.other().name(),
                    shown(class, first.text, broken.len()),
                ),
            });
        }
    }
    out.append(&mut found);
}

/// Whether a merged text names the constructor of `class`, by its own name or
/// one it is imported as: `P.__new__.__defaults__ = ..` gives fields a default
/// from outside.
fn patched(files: &[FileAnalysis], opaque: &[&str], class: &str) -> bool {
    let texts = || {
        let read = files.iter().map(|f| f.src[MERGED]);
        read.chain(opaque.iter().copied())
    };
    let mut names: BTreeSet<&str> = texts().flat_map(|t| aliases(t, class)).collect();
    names.insert(class);
    names.into_iter().any(|name| {
        let methods = ["__init__", "__new__"].map(|method| format!("{name}.{method}"));
        texts().any(|t| methods.iter().any(|m| t.contains(m.as_str())))
    })
}

/// Every `NAME` in a `name as NAME` of `text`.
fn aliases<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    let in_word = |c: char| c == '_' || c.is_alphanumeric();
    // The backslash continues a line.
    let gap = |c: char| c == '\\' || c.is_whitespace();
    let after_gap = move |s: &'a str| {
        let rest = s.trim_start_matches(gap);
        (rest.len() < s.len()).then_some(rest)
    };
    text.match_indices(name).filter_map(move |(at, _)| {
        if text[..at].ends_with(in_word) {
            return None;
        }
        let rest = after_gap(&text[at + name.len()..])?.strip_prefix("as")?;
        let alias = after_gap(rest)?.split(|c| !in_word(c)).next()?;
        (!alias.is_empty()).then_some(alias)
    })
}

fn list(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    let plural = if names.len() == 1 { "" } else { "s" };
    format!("field{plural} {}", quoted.join(", "))
}

/// What the side did that made fields of `class` required.
fn required(class: &str, added: &[&str], changed: &[&str]) -> String {
    match (added, changed) {
        (_, []) => format!("added the required {} to `{class}`", list(added)),
        ([], _) => format!("made the {} of `{class}` required", list(changed)),
        _ => format!(
            "added the required {} to `{class}` and made its {} required",
            list(added),
            list(changed)
        ),
    }
}

fn shown(class: &str, call: &str, count: usize) -> String {
    let short = call.len() <= MAX_SHOWN && !call.contains(['\n', '\r', '`']);
    let call = if short {
        format!("`{call}`")
    } else {
        format!("`{class}(..)`")
    };
    match count {
        0 | 1 => call,
        2 => format!("{call} and 1 more such call"),
        _ => format!("{call} and {} more such calls", count - 1),
    }
}

/// Whether `call` passes the field `name` of `class`, which has no
/// keyword-only fields, by position.
fn by_position(class: &Class, call: &Call, name: &str) -> bool {
    let mut passed = class.fields.iter().take(call.positional);
    passed.any(|field| field.name == name)
}

fn fit(class: &Class, call: &Call) -> Fit {
    let positional = class.fields.iter().filter(|f| !f.kw);
    if call.positional > positional.clone().count() {
        return Fit::Wrong;
    }
    let mut open = positional
        .skip(call.positional)
        .chain(class.fields.iter().filter(|f| f.kw));
    if !call
        .keywords
        .iter()
        .all(|k| open.clone().any(|f| f.name == *k))
    {
        return Fit::Wrong;
    }
    match open.any(|f| f.required && !call.keywords.contains(&f.name)) {
        true => Fit::Missing,
        false => Fit::Fits,
    }
}

/// The calls in version `v` of `f` to the class `name` of `home`, without
/// those whose arguments are unknown or that may be there to fail. `None`
/// when the name may mean something else there.
fn calls<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    name: &str,
) -> Option<Vec<Call<'a>>> {
    let src = f.src[v];
    if !mentions(src, name) {
        return Some(Vec::new());
    }
    if ["setattr", "patch", "globals"]
        .iter()
        .any(|word| mentions(src, word))
    {
        return None;
    }
    // `pytestmark = pytest.mark.xfail` marks every test in the file.
    if mentions(src, "pytestmark") && mentions(src, "xfail") {
        return None;
    }
    let tree = f.tree(v)?;
    let uses = scan(&tree, src, name)?;
    // The class has a second name in its own file.
    if std::ptr::eq(f, home) && !uses.renamed.is_empty() {
        return None;
    }
    let reached = match uses.binding {
        Some(Binding::Class(_)) => std::ptr::eq(f, home),
        Some(Binding::From(module)) => reaches(files, f, home, v, module),
        Some(Binding::Module(_) | Binding::Alias(_)) | None => false,
    };
    let mut found = if reached { uses.calls } else { Vec::new() };
    for import in uses.renamed {
        let module = import.parent()?.child_by_field_name("module_name")?;
        if !reaches(files, f, home, v, module) {
            continue;
        }
        let alias = text(import.child_by_field_name("alias")?, src)?;
        let renamed = scan(&tree, src, alias)?;
        match renamed.binding {
            Some(Binding::Alias(bound)) if bound == import => found.extend(renamed.calls),
            _ => return None,
        }
    }
    found.extend(module_calls(
        files,
        opaque,
        f,
        home,
        v,
        &tree,
        uses.members,
    )?);
    Some(
        found
            .into_iter()
            .filter(|&call| !may_fail(call, src))
            .filter_map(|call| read_call(call, src))
            .collect(),
    )
}

/// Those of `members`, the calls `x.P(..)` in version `v` of `f`, where `x` is
/// the module `home`, imported at the top level with `import x`,
/// `import a as x` or `from p import x`. `None` when an `x` may mean the module
/// in a way that is not followed.
fn module_calls<'t, 'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    tree: &Tree,
    members: Vec<Node<'t>>,
) -> Option<Vec<Node<'t>>> {
    let src = f.src[v];
    let Some(path) = home.path.filter(|_| !members.is_empty()) else {
        return Some(Vec::new());
    };
    if std::ptr::eq(f, home) {
        return Some(Vec::new());
    }
    let Some(full) = module_path(path) else {
        return Some(Vec::new());
    };
    let stem = last(full, '/');
    let mut by_object: BTreeMap<&str, Vec<Node>> = BTreeMap::new();
    for call in members {
        let object = call
            .child_by_field_name("function")
            .and_then(|function| function.child_by_field_name("object"))?;
        match object.kind() {
            "identifier" => by_object.entry(text(object, src)?).or_default().push(call),
            // `p.a.P(..)`: the other side may only have rewritten it.
            "attribute" if top_module(path).is_none() => {
                let name = object.child_by_field_name("attribute")?;
                if text(name, src) == Some(stem) {
                    return None;
                }
            }
            _ => {}
        }
    }
    let renamed = match by_object.keys().any(|x| *x != stem) {
        true => names_of_module(tree, src, stem),
        false => BTreeSet::new(),
    };
    by_object.retain(|x, _| *x == stem || renamed.contains(x));
    // `sys.modules["a"] = ..` replaces the module.
    if !by_object.is_empty() && src.contains("sys.modules") {
        return None;
    }
    let mut found = Vec::new();
    for (x, calls) in by_object {
        let uses = scan(tree, src, x)?;
        if !uses.renamed.is_empty() {
            return None;
        }
        let is_home = match uses.binding {
            None | Some(Binding::Class(_)) => false,
            Some(Binding::Module(module)) => imports_home(files, f, home, v, module)?,
            Some(Binding::Alias(import)) => {
                let module = import.child_by_field_name("name")?;
                let plain = import.parent()?.kind() == "import_statement";
                // `import p.a as m` and `from p import a as m`
                if !plain || module.named_child_count() != 1 {
                    return None;
                }
                imports_home(files, f, home, v, module)?
            }
            Some(Binding::From(package)) => {
                package_has_home(files, opaque, home, v, package, src, x)?
            }
        };
        if is_home {
            found.extend(calls);
        }
    }
    Some(found)
}

/// The other names that imports anywhere in a file give to a module `stem`.
fn names_of_module<'a>(tree: &Tree, src: &'a str, stem: &str) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    walk(tree, |node| {
        if node.kind() != "aliased_import" {
            return;
        }
        let field = |name: &str| text(node.child_by_field_name(name)?, src);
        if let (Some(name), Some(alias)) = (field("name"), field("alias")) {
            if last(name, '.').trim() == stem {
                names.insert(alias);
            }
        }
    });
    names
}

/// Whether `import module` in version `v` of `f` imports `home`. `None` when
/// another file of the merge may be the module.
fn imports_home<'a>(
    files: &[FileAnalysis<'a>],
    f: &FileAnalysis<'a>,
    home: &FileAnalysis<'a>,
    v: usize,
    module: Node,
) -> Option<bool> {
    let name = text(module, f.src[v])?;
    if home.path.and_then(top_module) != Some(name) {
        return Some(false);
    }
    // A script's own directory comes first on the path, which `reaches` doesn't
    // know: `tools/u.py` may import `tools/a.py`. An empty file counts too.
    let shadowed = other_modules(files, home).any(|(path, _)| last(path, '/') == name);
    (!shadowed && reaches(files, f, home, v, module)).then_some(true)
}

/// Whether `from package import x`, in version `v` of a file with the text
/// `src`, imports `home`. `None` when `x` may be another file of the merge or a
/// name that the package binds.
fn package_has_home<'a>(
    files: &[FileAnalysis<'a>],
    opaque: &[&str],
    home: &FileAnalysis<'a>,
    v: usize,
    package: Node,
    src: &str,
    x: &str,
) -> Option<bool> {
    // `from . import a`
    if package.kind() != "dotted_name" {
        return None;
    }
    let parts: Option<Vec<&str>> = children(package)
        .into_iter()
        .map(|n| text(n, src))
        .collect();
    let package = parts?.join("/");
    let module = format!("{package}/{x}");
    let full = module_path(home.path?)?;
    if full.strip_prefix("src/").unwrap_or(full) != module {
        return Some(false);
    }
    // The package may be found from a script's own directory (`tools/p/a.py`),
    // and `p/a/__init__.py` hides `p/a.py` even when it is empty.
    let ends_with = |path: &str, name: &str| {
        path.strip_suffix(name)
            .is_some_and(|dir| dir.is_empty() || dir.ends_with('/'))
    };
    let init = full
        .strip_suffix(x)
        .map(|dir| format!("{dir}__init__.py"))?;
    let doubt = other_modules(files, home).any(|(path, m)| {
        ends_with(path, &module)
            || ends_with(path, &package) && (m.path != Some(init.as_str()) || may_bind(m.src[v], x))
    });
    // An `__init__.py` that doesn't parse is among the opaque texts.
    (!doubt && !opaque.iter().any(|text| may_bind(text, x))).then_some(true)
}

/// The Python files of the merge other than `home`, even empty ones, each with
/// its [`module_path`].
fn other_modules<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
    home: &'f FileAnalysis<'a>,
) -> impl Iterator<Item = (&'a str, &'f FileAnalysis<'a>)> {
    files
        .iter()
        .filter(move |m| m.lang == Language::Python && !std::ptr::eq(*m, home))
        .filter_map(|m| Some((module_path(m.path?)?, m)))
}

/// Whether the `__init__.py` with this `text` may bind `name`, so that
/// `from p import name` is not the module. Broad on purpose: any mention counts.
fn may_bind(text: &str, name: &str) -> bool {
    let unseen = [
        "__getattr__",
        "__path__",
        "modules",
        "globals",
        "locals",
        "vars",
        "setattr",
        "__dict__",
        "exec",
        "eval",
    ];
    mentions(text, name)
        || unseen.iter().any(|word| mentions(text, word))
        || text
            .split("import")
            .skip(1)
            .any(|rest| rest.trim_start().starts_with('*'))
}

/// The path of a Python file without `.py` and `/__init__`.
fn module_path(path: &str) -> Option<&str> {
    let path = path.strip_suffix(".py")?;
    Some(path.strip_suffix("/__init__").unwrap_or(path))
}

/// What follows the last `separator` in `path`, or all of it.
fn last(path: &str, separator: char) -> &str {
    path.rsplit(separator).next().unwrap_or(path)
}

/// The name that `import` uses for the file at `path`; `None` for a module in
/// a package.
fn top_module(path: &str) -> Option<&str> {
    let path = module_path(path)?;
    let name = path.strip_prefix("src/").unwrap_or(path);
    (!name.contains('/')).then_some(name)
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

/// The arguments of a `call`; `None` if their number or names are unknown.
fn read_call<'a>(call: Node, src: &'a str) -> Option<Call<'a>> {
    let args = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut out = Call {
        text: text(call, src)?,
        positional: 0,
        keywords: Vec::new(),
    };
    for arg in children(args) {
        match arg.kind() {
            "list_splat" | "dictionary_splat" | "parenthesized_list_splat" => return None,
            "keyword_argument" => out
                .keywords
                .push(text(arg.child_by_field_name("name")?, src)?),
            _ => out.positional += 1,
        }
    }
    Some(out)
}

/// Whether `call` may be there to fail, or never run.
fn may_fail(call: Node, src: &str) -> bool {
    let has = |n: Node, words: &[&str]| {
        text(n, src).map_or(true, |t| words.iter().any(|w| t.contains(w)))
    };
    std::iter::successors(call.parent(), |n| n.parent()).any(|n| match n.kind() {
        "try_statement" | "lambda" => true,
        // `pytest.raises`, `assertRaises`, `contextlib.suppress`
        "with_statement" => has(n, &["aises", "suppress"]),
        "decorated_definition" => children(n)
            .into_iter()
            .any(|d| d.kind() == "decorator" && has(d, &["xfail", "aises", "expectedFailure"])),
        _ => false,
    })
}

/// What binds a name in a file.
#[derive(Clone, Copy)]
enum Binding<'t> {
    /// This top-level `class_definition`.
    Class(Node<'t>),
    /// A top-level `from M import name`, with the node of `M`.
    From(Node<'t>),
    /// A top-level `import name`, with the node of `name`.
    Module(Node<'t>),
    /// This `aliased_import` of a top-level `import a as name` or
    /// `from M import x as name`.
    Alias(Node<'t>),
}

enum Role<'t> {
    /// It binds nothing.
    Read,
    /// It is the function of this call.
    Call(Node<'t>),
    /// It is the attribute in this call `x.name(..)`.
    Member(Node<'t>),
    Binds(Binding<'t>),
    /// It is what this `aliased_import` of a top-level `from M import name as x`
    /// imports, which binds only `x`.
    Renamed(Node<'t>),
    /// It binds the name some other way, or may.
    Unsure,
}

struct Uses<'t> {
    binding: Option<Binding<'t>>,
    calls: Vec<Node<'t>>,
    /// The calls `x.name(..)`, whatever `x` is.
    members: Vec<Node<'t>>,
    /// The imports of `name` under another name ([`Role::Renamed`]).
    renamed: Vec<Node<'t>>,
}

/// Like [`scan`], but also `None` when an import renames `name`, or something
/// else to `name`.
fn uses<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Uses<'t>> {
    scan(tree, src, name)
        .filter(|u| u.renamed.is_empty() && !matches!(u.binding, Some(Binding::Alias(_))))
}

/// What binds `name` in a file, and the calls of it. `None` when that is
/// unsure: bound twice or in another way, or the file has a star import.
fn scan<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Uses<'t>> {
    let mut unsure = false;
    let mut out = Uses {
        binding: None,
        calls: Vec::new(),
        members: Vec::new(),
        renamed: Vec::new(),
    };
    walk(tree, |node| {
        if node.kind() == "wildcard_import" {
            unsure = true;
        }
        if unsure || node.kind() != "identifier" || text(node, src) != Some(name) {
            return;
        }
        match role(node) {
            Role::Read => {}
            Role::Call(call) => out.calls.push(call),
            Role::Member(call) => out.members.push(call),
            Role::Binds(binding) => unsure = out.binding.replace(binding).is_some(),
            Role::Renamed(import) => out.renamed.push(import),
            Role::Unsure => unsure = true,
        }
    });
    (!unsure).then_some(out)
}

fn role(node: Node) -> Role {
    let Some(parent) = node.parent() else {
        return Role::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    if parent.kind() == "attribute" && is("attribute") {
        let call = parent.parent().filter(|call| {
            call.kind() == "call" && call.child_by_field_name("function") == Some(parent)
        });
        if let Some(call) = call {
            return Role::Member(call);
        }
    }
    let read = match parent.kind() {
        "call" if is("function") => return Role::Call(parent),
        "argument_list"
        | "keyword_argument"
        | "decorator"
        | "subscript"
        | "return_statement"
        | "comparison_operator"
        | "binary_operator"
        | "boolean_operator"
        | "not_operator"
        | "conditional_expression"
        | "interpolation"
        | "pair"
        | "set" => true,
        "list" | "tuple" | "expression_list" | "parenthesized_expression" => !is_target(node),
        "default_parameter" | "typed_default_parameter" => is("value"),
        // `P.x`; for `m.P`, not `m.P = ..` nor the alias `Q = m.P`.
        "attribute" => {
            is("object")
                || !is_target(parent)
                    && !parent
                        .parent()
                        .is_some_and(|p| p.child_by_field_name("right") == Some(parent))
        }
        "type" | "generic_type" | "union_type" => is_annotation(parent),
        "class_definition" if is("name") && at_top(parent) => {
            return Role::Binds(Binding::Class(parent));
        }
        "aliased_import" if is("alias") && parent.parent().is_some_and(at_top) => {
            return Role::Binds(Binding::Alias(parent));
        }
        "dotted_name" => return dotted_role(parent),
        _ => false,
    };
    match read {
        true => Role::Read,
        false => Role::Unsure,
    }
}

/// Whether `node`, a type, is no type parameter (`def f[P]`) and not in a
/// `type P = ..`.
fn is_annotation(node: Node) -> bool {
    let mut below = node;
    while let Some(parent) = below.parent() {
        match parent.kind() {
            "type" | "generic_type" | "union_type" | "type_parameter" => below = parent,
            "type_alias_statement" => return false,
            _ => return below.kind() != "type_parameter",
        }
    }
    false
}

/// The role of a name in `dotted`, a `dotted_name`.
fn dotted_role(dotted: Node) -> Role {
    let Some(parent) = dotted.parent() else {
        return Role::Unsure;
    };
    let single = dotted.named_child_count() == 1;
    match parent.kind() {
        // `from .m import x` and `case P(x=1):`
        "relative_import" | "class_pattern" => Role::Read,
        "import_from_statement" => match parent.child_by_field_name("module_name") {
            Some(module) if module == dotted => Role::Read,
            Some(module) if single && at_top(parent) => Role::Binds(Binding::From(module)),
            _ => Role::Unsure,
        },
        "import_statement" if single && at_top(parent) => Role::Binds(Binding::Module(dotted)),
        "aliased_import"
            if single
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == "import_from_statement" && at_top(p)) =>
        {
            Role::Renamed(parent)
        }
        // `case P.x:`, but `case P:` binds it.
        "case_pattern" if !single => Role::Read,
        // Also `import P as x`.
        _ => Role::Unsure,
    }
}

/// Whether `node` is a statement of the module itself, decorated or not.
fn at_top(node: Node) -> bool {
    let parent = match node.parent() {
        Some(p) if p.kind() == "decorated_definition" => p.parent(),
        p => p,
    };
    parent.is_some_and(|p| p.kind() == "module")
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
                return parent.child_by_field_name("left") == Some(at);
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// The parameters of the constructor that `@dataclass` or `NamedTuple` writes
/// for the class `name`; `None` when they are not known for sure.
fn read_class<'a>(tree: &Tree, src: &'a str, name: &str) -> Option<Class<'a>> {
    let marker = mentions(src, "KW_ONLY");
    if marker {
        // Unsure for an alias too, which would hide a marker.
        uses(tree, src, "KW_ONLY")?;
    }
    let Some(Binding::Class(class)) = uses(tree, src, name)?.binding else {
        return None;
    };
    if class.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let file = File { tree, src };
    let bases = class
        .child_by_field_name("superclasses")
        .map(children)
        .unwrap_or_default();
    let decorators: Vec<Node> = class
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| n.kind() == "decorator")
        .collect();
    let made = match (decorators.as_slice(), bases.as_slice()) {
        ([], [base]) if file.is_std(*base, "typing", "NamedTuple") => None,
        ([decorator], []) => Some(file.dataclass(*decorator)?),
        ([decorator], [base]) if text(*base, src) == Some("object") => {
            Some(file.dataclass(*decorator)?)
        }
        _ => return None,
    };
    let mut class = file.fields(class.child_by_field_name("body")?, made)?;
    class.kw_only |= marker;
    Some(class)
}

/// The arguments of a `@dataclass` that matter here.
#[derive(Clone, Copy)]
struct Dataclass {
    kw_only: Option<bool>,
}

/// One version of the file of a class.
struct File<'t, 'a> {
    tree: &'t Tree,
    src: &'a str,
}

impl<'a> File<'_, 'a> {
    /// Whether `node` is `name` or `module.name` of the standard library.
    fn is_std(&self, node: Node, module: &str, name: &str) -> bool {
        text(node, self.src).is_some_and(|written| self.names_std(written, module, name))
    }

    fn names_std(&self, written: &str, module: &str, name: &str) -> bool {
        if written == name {
            let binding = uses(self.tree, self.src, name).and_then(|u| u.binding);
            return matches!(binding, Some(Binding::From(m)) if text(m, self.src) == Some(module));
        }
        written
            .strip_prefix(module)
            .and_then(|rest| rest.strip_prefix('.'))
            == Some(name)
            && matches!(
                uses(self.tree, self.src, module).and_then(|u| u.binding),
                Some(Binding::Module(_))
            )
    }

    /// What `decorator` says when it is the standard `dataclass`, with
    /// arguments whose effect on the constructor is known.
    fn dataclass(&self, decorator: Node) -> Option<Dataclass> {
        let parts = children(decorator);
        let [what] = parts.as_slice() else {
            return None;
        };
        let mut kw_only = None;
        let mut function = *what;
        if what.kind() == "call" {
            function = what.child_by_field_name("function")?;
            let args = what
                .child_by_field_name("arguments")
                .filter(|a| a.kind() == "argument_list")?;
            for arg in children(args) {
                if arg.kind() != "keyword_argument" {
                    return None;
                }
                match text(arg.child_by_field_name("name")?, self.src)? {
                    "init" => return None,
                    "kw_only" => kw_only = Some(literal(arg.child_by_field_name("value")?)?),
                    _ => {}
                }
            }
        }
        self.is_std(function, "dataclasses", "dataclass")
            .then_some(Dataclass { kw_only })
    }

    /// The fields in `body`, of a class that `dataclass` decorates or else a
    /// `NamedTuple`.
    fn fields(&self, body: Node, dataclass: Option<Dataclass>) -> Option<Class<'a>> {
        let src = self.src;
        let mut fields: Vec<Field> = Vec::new();
        let mut bound: HashMap<&str, usize> = HashMap::new();
        let of_class = dataclass.and_then(|d| d.kw_only);
        let mut kw_only = of_class.is_some();
        // The name before `: KW_ONLY`.
        let mut marker = None;
        for statement in children(body) {
            let def = match statement.kind() {
                "decorated_definition" => statement.child_by_field_name("definition")?,
                _ => statement,
            };
            match def.kind() {
                "pass_statement" => continue,
                "function_definition" | "class_definition" => {
                    let name = text(def.child_by_field_name("name")?, src)?;
                    if matches!(name, "__init__" | "__new__") {
                        return None;
                    }
                    *bound.entry(name).or_default() += 1;
                    continue;
                }
                "expression_statement" => {}
                _ => return None,
            }
            let parts = children(def);
            let [only] = parts.as_slice() else {
                return None;
            };
            match only.kind() {
                "string" | "concatenated_string" | "ellipsis" => continue,
                "assignment" => {}
                _ => return None,
            }
            let left = only
                .child_by_field_name("left")
                .filter(|l| l.kind() == "identifier")?;
            let name = text(left, src)?;
            *bound.entry(name).or_default() += 1;
            let right = only.child_by_field_name("right");
            if right.is_some_and(|r| r.kind().ends_with("assignment")) {
                return None;
            }
            let Some(annotation) = only.child_by_field_name("type") else {
                continue;
            };
            let class_var = self.is_class_var(annotation)?;
            if dataclass.is_none() && (class_var || name.starts_with('_')) {
                return None;
            }
            if class_var {
                continue;
            }
            if mentions(text(annotation, src)?, "KW_ONLY") {
                let plain = dataclass.is_some()
                    && right.is_none()
                    && self.is_std(annotation, "dataclasses", "KW_ONLY");
                // A second one raises.
                if !plain || marker.replace(name).is_some() {
                    return None;
                }
                continue;
            }
            // Its keyword is mangled.
            if name.starts_with("__") && !name.ends_with("__") {
                return None;
            }
            let mut kw = marker.is_some() || of_class == Some(true);
            let required = match right {
                None => true,
                Some(right) if dataclass.is_some() => {
                    let (default, of_field) = self.default(right)?;
                    kw_only |= of_field.is_some();
                    kw = of_field.unwrap_or(kw);
                    match default {
                        Default::Set => false,
                        Default::Unset => true,
                        Default::NoInit => continue,
                    }
                }
                Some(_) => false,
            };
            // The class itself raises.
            if required && !kw && fields.iter().any(|f| !f.required && !f.kw) {
                return None;
            }
            fields.push(Field { name, required, kw });
        }
        // Bound again, a name may have another annotation.
        fields
            .iter()
            .map(|f| f.name)
            .chain(marker)
            .all(|name| bound.get(name) == Some(&1))
            .then_some(Class { fields, kw_only })
    }

    /// Whether `annotation` is `ClassVar` or `ClassVar[..]`; `None` if it may
    /// be under another name.
    fn is_class_var(&self, annotation: Node) -> Option<bool> {
        if !mentions(self.src, "ClassVar") {
            return Some(false);
        }
        // Unsure for an alias too: `ClassVar as V` and `V = ClassVar`.
        uses(self.tree, self.src, "ClassVar")?;
        let written = text(annotation, self.src)?;
        if !mentions(written, "ClassVar") {
            return Some(false);
        }
        let written = written.trim_matches(['"', '\'']);
        let head = written.split('[').next().unwrap_or(written).trim();
        self.names_std(head, "typing", "ClassVar").then_some(true)
    }

    /// What `right`, the value of a dataclass field, says about its default,
    /// and its `kw_only` if it has one.
    fn default(&self, right: Node) -> Option<(Default, Option<bool>)> {
        if right.kind() != "call" {
            return Some((Default::Set, None));
        }
        let function = right.child_by_field_name("function")?;
        if !self.is_std(function, "dataclasses", "field") {
            // Neither `dc.field(..)` nor an alias of `field`.
            let last = text(function, self.src)?.rsplit('.').next()?.trim();
            let known = last != "field"
                && (!mentions(self.src, "field") || uses(self.tree, self.src, "field").is_some());
            return known.then_some((Default::Set, None));
        }
        let args = right
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "argument_list")?;
        let mut default = Default::Unset;
        let mut init = true;
        let mut kw_only = None;
        for arg in children(args) {
            if arg.kind() != "keyword_argument" {
                return None;
            }
            let value = arg.child_by_field_name("value")?;
            match text(arg.child_by_field_name("name")?, self.src)? {
                "kw_only" => kw_only = Some(literal(value)?),
                "init" => init = literal(value)?,
                // `default=MISSING` is no default.
                "default" | "default_factory"
                    if text(value, self.src).map_or(true, |t| mentions(t, "MISSING")) =>
                {
                    return None;
                }
                "default" | "default_factory" => default = Default::Set,
                _ => {}
            }
        }
        Some((if init { default } else { Default::NoInit }, kw_only))
    }
}

/// The value of a literal `True` or `False`.
fn literal(value: Node) -> Option<bool> {
    match value.kind() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

enum Default {
    Set,
    Unset,
    /// `init=False`: no parameter at all.
    NoInit,
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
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
    use super::super::analyze;
    use super::*;

    const HOME: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n\n    def m(self):\n        return 1\n";
    const CALLER: &str = "from a import P\n\nO = P(1)\n";

    /// The candidates of `a.py`, which ours changes to `ours`, when theirs
    /// changes `b.py` from nothing to `caller`.
    fn found(ours: &str, caller: &str) -> Vec<String> {
        let files = [
            analyze(Language::Python, Some("a.py"), [HOME, ours, HOME, ours]).unwrap(),
            analyze(Language::Python, Some("b.py"), ["", "", caller, caller]).unwrap(),
        ];
        candidates(&files, &files[0])
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn no_candidates_without_both_kinds_of_change() {
        let field = HOME.replace("x: int\n", "x: int\n    y: int\n");
        assert_eq!(found(&field, CALLER), ["P"]);
        let method = HOME.replace("return 1", "return 2");
        assert!(found(&method, CALLER).is_empty(), "method edit");
        let module = "import a\n\nO = a.P(1)\n";
        assert_eq!(found(&field, module), ["P"]);
        assert!(found(&method, module).is_empty(), "method edit, a.P");
        assert!(found(HOME, module).is_empty(), "class unchanged, a.P");
        for alias in [
            "import a as m\n\nO = m.P(1)\n",
            "from a import P as Q\n\nO = Q(1)\n",
            "from p import a\n\nO = a.P(1)\n",
        ] {
            assert_eq!(found(&field, alias), ["P"], "{alias}");
            assert!(found(&method, alias).is_empty(), "method edit, {alias}");
            assert!(found(HOME, alias).is_empty(), "class unchanged, {alias}");
        }
        assert!(found(&field, "").is_empty(), "one side only");
        assert!(found(&field, "O = 1\n").is_empty(), "no mention of P");
        assert!(found(HOME, CALLER).is_empty(), "class unchanged");
        let decorated = |args: &str| HOME.replace("@dataclass", &format!("@dataclass({args})"));
        let kw_only = decorated("kw_only=True");
        assert_eq!(found(&kw_only, CALLER), ["P"]);
        assert!(found(&decorated("frozen=True"), CALLER).is_empty());
        assert!(found(&kw_only, "").is_empty(), "kw_only, one side only");
        assert!(found(&kw_only, "O = 1\n").is_empty(), "kw_only, no P");
    }
}
