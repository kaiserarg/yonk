//! Two breaks between a Python class and a subclass.
//!
//! Part of check 5, [`FindingKind::MissingField`]: one side adds an abstract
//! method to a Python abstract base class, the other adds a subclass (or a
//! call that creates one) without it. Git merges this cleanly, but creating
//! the subclass raises a `TypeError`. The same goes for a new `K()`, in the file
//! of `K` or another, once the other side made `K` itself abstract.
//!
//! Part of check 4, [`FindingKind::ArityMismatch`]: one side changes the
//! parameters of a method `K.run` and a `self.run(..)` in `K` with them, the
//! other adds a subclass that overrides `run` with the old ones. The call in `K`
//! then raises a `TypeError` on the subclass.
//!
//! # What counts: a subclass that lacks a method
//!
//! In one version of a merge, a class is *bad* when its file creates it by name
//! (`T()`) and it still has an abstract method. A class is reported when it is
//! bad in the merged text only, and every method it misses is one that the
//! same single side made abstract.
//!
//! The `T()` call has to be in the file of the class. A base may be in another
//! Python file of the merge, when a top-level `from M import I` (or `I as J`)
//! names it and exactly one file of the merge can be `M`. `M` has to define the
//! class itself. The base may also be written through its module, after a
//! top-level import that is the only thing to bind the module's name:
//!
//! - `import k`, then `k.I`;
//! - `import a.b`, then `a.b.I`;
//! - `import k as m` or `import a.b as m`, then `m.I`.
//!
//! The file may use that name only to read attributes: `k.I = X`, `x = k` or
//! `f(k)` may change what `k.I` is. For `a.b`, no `__init__.py` of the merge
//! above the module may bind `b` itself: one that names `b`, has a `*`, or may
//! set names unseen counts, and so does any file that can't be read and names
//! `b`.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a file with a star import, or a merge that mentions
//!   `__abstractmethods__`;
//! - a class that is decorated, nested, generic, defined twice or under an
//!   `if`, whose name is bound in any other way anywhere in the file, or that
//!   has `__new__`, `__init_subclass__` or a statement in its body that may
//!   bind names unseen; and any class with such a base;
//! - a class with a base from outside the merge, from a module that only
//!   re-exports it, or from an import that is not at the top level or whose name
//!   is bound again;
//! - a base `mod.I` after `from pkg import mod`, or through one of two imports
//!   that bind the same first name (`import a.b` and `import a.c`);
//! - a class with abstract methods of its own, which is abstract on purpose,
//!   unless one side made it so (next section);
//! - a method that any class of the hierarchy also binds to something else,
//!   whatever the method resolution order says;
//! - a `T()` in a `try`, a lambda, or a `with` that expects an exception.
//!
//! An `a/__init__.py` that the merge didn't change is not read, so one that
//! binds `b` itself goes unnoticed.
//!
//! # What counts: a new `K()` of a class made abstract
//!
//! One side gives `K` an abstract method of its own, or makes a class that has
//! one an ABC, and the other side adds `K()` to a Python file of the merge, the
//! file of `K` or another. That file gets one finding, with the lines of its
//! calls, when
//!
//! - `K` misses methods in the merged text and on the side that made it
//!   abstract, and none in base and on the other side;
//! - the file defines `K`, has it from a top-level `from M import K` (or
//!   `K as L`), or calls it through its module (below), in the merged text and
//!   on the side that calls it;
//! - the use is new: the abstract side has no call left of anything named `K`
//!   (or `L`), in any Python file, except in a `with` that expects an
//!   exception. This is loose on purpose: a call that only moved, or that was
//!   written `m.K()` or in a `try`, was broken on that side already.
//!
//! A file of the merge that can't be read, such as one that doesn't parse, and
//! that mentions `K` (or `L`) counts as such a call.
//!
//! `K` may be written through its module after one of these top-level imports,
//! under the rules for a base `k.I`: nothing else binds the module's name, and
//! the file uses it only to read attributes.
//!
//! - `import a`, then `a.K()`, or `import p.a`, then `p.a.K()`;
//! - `import a as x` or `import p.a as x`, then `x.K()`;
//! - `from p import a` (or `a as x`), then `a.K()` (or `x.K()`), when `p` is a
//!   package: no file of the merge may be the module `p.py`, and exactly one
//!   may be `a` in the directory of `p`. No `__init__.py` of the merge above it
//!   may name `a` or `__getattr__`, have a `*`, or set names unseen.
//!
//! What is unclear above is left out here too, except that `K` has abstract
//! methods of its own. A calling file that mentions `patch`, `xfail` or
//! `expectedFailure` is also left out.
//!
//! Still missed: `cls()` or `type(self)()` in `K` itself; an import in a
//! function, or from a module that only re-exports `K`; `a.K()` after only `import a.b`, after
//! `import p.a as a`, or through one of two imports that bind the same first
//! name; `x = a.K` with `x()`; files outside the merge; a class that is abstract
//! only through its bases; and any merge where the abstract side still calls
//! something named `K`. As above, a `p/__init__.py` that the merge didn't change
//! is not read, so one that binds `a` itself goes unnoticed.
//!
//! # What counts: an override that doesn't fit the call in its base
//!
//! One side, X, changes the parameters of `K.run`, and the other, Y, adds
//! `S.run` in a subclass `S` of `K`, direct or not. `S.run` gets one finding,
//! with the lines of the calls, when
//!
//! - a method `K.go` that X changed or added calls `self.run(..)` with more
//!   positional arguments than `S.run` takes, or a keyword it can't take, and
//!   `K.run` takes the same call;
//! - the file of `S` creates it (`S()`), and it has no abstract method left;
//! - `S` leads to that very `K` in the merged text and in Y, by the rules for
//!   bases above, and no other class on the way binds `go`;
//! - no `S.run` was in base or in X, in any Python file, and every `self.run`
//!   in Y's `K` is a call that fits `S.run`.
//!
//! What may be there on purpose, or may run something else, is left out:
//!
//! - an `S.run` with `*args` or `**kwargs`, and any method (`K.run`, `S.run`,
//!   `K.go`) that is decorated, bound twice or bound by an assignment;
//! - a private `__run`, which is mangled, so that `S` doesn't override it;
//! - a `K.go` with any `self.run` that is no such failing call, that is in a
//!   `try`, a lambda, a nested `def` or class, or a `with` that expects an
//!   exception, or that passes `*` or `**`;
//! - a `K.go` that binds `self` again, or has one of [`INSPECTS`];
//! - a merge that assigns to an attribute `run` or `go`, names one in a file
//!   with `setattr` or `patch`, or has a file that can't be read and may do so;
//! - a class whose file has `__getattribute__`, and an `S` whose file mentions
//!   `TypeError`, `xfail` or `expectedFailure`;
//! - a merge where a class with a method `run` that X still had is gone: `S` may
//!   be that class under a new name.
//!
//! Still missed: an `S` that only other files create; a call that passes too few
//! arguments; a call that changed while the parameters didn't; a class that had
//! its `run` before and only gains the base `K`; a decorated or abstract `run`; a
//! caller that `K` inherits; bases outside the merge; and `x.run(..)` on any
//! receiver but `self`.
//!
//! # Standard names
//!
//! `ABC` and `abstractmethod` count as the ones from `abc` unless the file
//! binds them to something else.
//!
//! # Cost
//!
//! Nothing is walked unless both sides changed a Python file, and a merged text
//! has the word `abstractmethod` or there is a candidate for an override that
//! doesn't fit. Candidates come from the entities and their texts alone: a method
//! whose parameters one side changed, in a file with `self.run`, and a new method
//! of that name in another class on the other side. For one, the files of the
//! classes are read in the merged text and in Y, and last, when all else says that
//! the call is broken, the merged files that mention `run` or `go`.
//!
//! For abstract methods, the merged tree of each file with a class
//! is walked once, and the other versions only if there is a bad class: of its
//! file, and of the files its bases are in. A map from path to file, built once,
//! finds the file of an imported base. A tree is dropped once its file is read.
//!
//! For a class with abstract methods, other versions are read only if its own
//! file creates it or another file names it, and that file has a merged text
//! that the abstract side doesn't have. The Python files of that side that name it are walked last, when all
//! else says that the call is broken.

use super::arity::{py_module_paths, py_param_list, ParamRole};
use super::{
    def_texts, mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS,
    THEIRS,
};
use crate::{EntityKind, Language};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// A class with more ancestors than this is not analyzed.
const MAX_ANCESTORS: usize = 64;

/// Names that change what is abstract after a class exists.
const DYNAMIC: &[&str] = &["__abstractmethods__", "update_abstractmethods"];

/// Texts of a file that may replace a class, or expects a test to fail.
const EXCUSES: &[&str] = &["patch", "xfail", "expectedFailure"];

/// Texts of a package that may bind names without writing them.
const UNSEEN: &[&str] = &["*", "globals", "setattr", "sys.modules"];

/// Names in a method that may choose the call by what `self` is.
const INSPECTS: &[&str] = &[
    "isinstance",
    "issubclass",
    "hasattr",
    "getattr",
    "signature",
    "type",
    "__class__",
];

/// Texts of a subclass's file that may expect its call to fail.
const EXPECTS: &[&str] = &["TypeError", "xfail", "expectedFailure"];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let python: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Python)
        .collect();
    let changed = |v: usize| python.iter().any(|f| f.src[v] != f.src[BASE]);
    if !changed(OURS) || !changed(THEIRS) {
        return;
    }
    let has_abstract = python
        .iter()
        .any(|f| f.src[MERGED].contains("abstractmethod"));
    let hooks = hook_candidates(&python);
    if !has_abstract && hooks.is_empty() {
        return;
    }
    let mut homes = Homes::new();
    for (file, f) in python.iter().enumerate() {
        if let Some(path) = f.path {
            homes
                .entry(path)
                .and_modify(|home| *home = None)
                .or_insert(Some(file));
        }
    }
    let merged = Version::new(&python, &homes, opaque, MERGED);
    let before = [BASE, OURS, THEIRS].map(|v| Version::new(&python, &homes, opaque, v));
    let [_, ours, theirs] = &before;
    for hook in &hooks {
        let y = match hook.side {
            MergeSide::Ours => theirs,
            MergeSide::Theirs => ours,
        };
        out.extend(check_hook(hook, &merged, y, opaque));
    }
    if !has_abstract {
        return;
    }
    let mut found = Vec::new();
    for (file, f) in python.iter().enumerate() {
        if f.src[MERGED].contains("class ") {
            check_file(file, &merged, &before, &mut found);
        }
        if f.src[MERGED].contains("abstractmethod") {
            check_creations(file, &merged, &before, opaque, &mut found);
        }
    }
    if found.is_empty() {
        return;
    }
    let dynamic = files
        .iter()
        .map(|f| f.src[MERGED])
        .chain(opaque.iter().copied())
        .any(|text| DYNAMIC.iter().any(|name| text.contains(name)));
    if !dynamic {
        out.append(&mut found);
    }
}

fn check_file<'a>(
    file: usize,
    merged: &Version<'_, 'a>,
    before: &[Version<'_, 'a>; 3],
    out: &mut Vec<Finding>,
) {
    // The file can't be read in full, so nothing is known.
    let Some(module) = merged.module(file) else {
        return;
    };
    for name in &module.created {
        let id = (file, *name);
        if !module.class(name).is_some_and(|c| c.methods.is_empty()) {
            continue;
        }
        let Some(missing) = merged.missing(id).filter(|m| !m.is_empty()) else {
            continue;
        };
        if !before.iter().all(|v| v.is_fine(id)) {
            continue;
        }
        let Some(side) = added_by(before, &missing) else {
            continue;
        };
        out.push(Finding {
            path: merged.path(file).map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: message(id, side, &missing, merged),
        });
    }
}

/// Report the new calls, in any file, of the classes in the file `home` that one
/// side made abstract.
fn check_creations<'a>(
    home: usize,
    merged: &Version<'_, 'a>,
    before: &[Version<'_, 'a>; 3],
    opaque: &[&str],
    out: &mut Vec<Finding>,
) {
    let Some(module) = merged.module(home) else {
        return;
    };
    let mut classes: Vec<&'a str> = module
        .classes
        .iter()
        .filter(|(_, c)| c.as_ref().is_some_and(|c| !c.methods.is_empty()))
        .map(|(name, _)| *name)
        .collect();
    classes.sort_unstable();
    let [base, ours, theirs] = before;
    for name in classes {
        // Known from the walk of `home`, so no other version is read in vain.
        let created_here = module.created.contains(name);
        for (side, x, y) in [
            (MergeSide::Ours, ours, theirs),
            (MergeSide::Theirs, theirs, ours),
        ] {
            let users: Vec<usize> = merged
                .files
                .iter()
                .enumerate()
                .filter(|(file, f)| {
                    (*file != home || created_here)
                        && f.src[MERGED] != f.src[x.v]
                        && mentions(f.src[MERGED], name)
                        && !EXCUSES.iter().any(|e| f.src[MERGED].contains(e))
                })
                .map(|(file, _)| file)
                .collect();
            if users.is_empty() {
                continue;
            }
            let id = (home, name);
            let Some(missing) = made_abstract(id, merged, base, x, y) else {
                continue;
            };
            for file in users {
                let Some((mut names, lines)) = merged.creations(file, id) else {
                    continue;
                };
                let is_new =
                    !lines.is_empty() && y.creations(file, id).is_some_and(|(_, l)| !l.is_empty());
                names.insert(name);
                // A file that doesn't parse may have had the call before.
                let unread = |text: &&str| names.iter().any(|n| mentions(text, n));
                if !is_new || opaque.iter().any(unread) || x.still_creates(name, &names) {
                    continue;
                }
                out.push(Finding {
                    path: merged.path(file).map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: creation_message((file, name), side, &missing, &lines, merged),
                });
            }
        }
    }
}

/// The methods the class `id` misses in the merged text, if some are its own
/// and the version `x` alone made it miss them.
fn made_abstract<'a>(
    id: ClassId<'a>,
    merged: &Version<'_, 'a>,
    base: &Version<'_, 'a>,
    x: &Version<'_, 'a>,
    y: &Version<'_, 'a>,
) -> Option<BTreeSet<Method<'a>>> {
    let missing = merged.missing(id)?;
    let by_x = missing.iter().any(|(class, _)| *class == id)
        && base.missing(id)?.is_empty()
        && y.missing(id)?.is_empty()
        && missing.is_subset(&x.missing(id)?);
    by_x.then_some(missing)
}

/// The one side that made every method in `missing` abstract.
fn added_by(before: &[Version; 3], missing: &BTreeSet<Method>) -> Option<MergeSide> {
    let mut side = None;
    for method in missing {
        let [base, ours, theirs] = before;
        let by = match (
            base.is_abstract(method)?,
            ours.is_abstract(method)?,
            theirs.is_abstract(method)?,
        ) {
            (false, true, false) => MergeSide::Ours,
            (false, false, true) => MergeSide::Theirs,
            _ => return None,
        };
        if side.is_some_and(|s| s != by) {
            return None;
        }
        side = Some(by);
    }
    side
}

fn message(
    (file, name): ClassId,
    side: MergeSide,
    missing: &BTreeSet<Method>,
    merged: &Version,
) -> String {
    let names = method_names(file, missing, merged);
    let (methods, them) = match names.len() {
        1 => ("method", "it"),
        _ => ("methods", "all of them"),
    };
    format!(
        "{} added abstract {methods} {}, but `{name}` in {} doesn't define {them}, \
         so `{name}()` raises a TypeError",
        side.name(),
        names.join(", "),
        side.other().name(),
    )
}

/// The message for new calls of the class `name`, at `lines` of `file`.
fn creation_message(
    (file, name): ClassId,
    side: MergeSide,
    missing: &BTreeSet<Method>,
    lines: &[usize],
    merged: &Version,
) -> String {
    let at: Vec<String> = lines.iter().map(usize::to_string).collect();
    format!(
        "{} made {} abstract, but {} added `{name}()` at line{} {}, which raises a TypeError",
        side.name(),
        method_names(file, missing, merged).join(", "),
        side.other().name(),
        if at.len() == 1 { "" } else { "s" },
        at.join(", "),
    )
}

/// Each method in backticks, with its file unless that is `file`.
fn method_names(file: usize, missing: &BTreeSet<Method>, merged: &Version) -> Vec<String> {
    missing
        .iter()
        .map(|((home, class), method)| match merged.path(*home) {
            Some(path) if *home != file => format!("`{class}.{method}` (in {path})"),
            _ => format!("`{class}.{method}`"),
        })
        .collect()
}

/// A method `K.run` whose parameters one side changed, and an `S.run` that the
/// other side added.
struct Hook<'f> {
    /// The side that changed `K.run`.
    side: MergeSide,
    /// The file of `K`, and its name.
    base: (usize, &'f str),
    /// The file of `S`, and its name.
    sub: (usize, &'f str),
    /// `run`.
    method: &'f str,
}

/// The pairs of methods that [`check_hook`] has to look at, from the entities
/// and their texts alone.
fn hook_candidates<'f>(files: &[&'f FileAnalysis]) -> Vec<Hook<'f>> {
    let mut out = Vec::new();
    for (side, x, y) in [
        (MergeSide::Ours, OURS, THEIRS),
        (MergeSide::Theirs, THEIRS, OURS),
    ] {
        for (home, f) in files.iter().enumerate() {
            if f.src[x] == f.src[BASE] || !f.src[x].contains("self.") {
                continue;
            }
            let base = headers(f, BASE);
            let mut changed = headers(f, x);
            changed.retain(|name, header| base.get(name).is_some_and(|old| old != header));
            if changed.is_empty() {
                continue;
            }
            let (other, merged) = (headers(f, y), headers(f, MERGED));
            for (name, header) in &changed {
                let Some((class, method)) = name.split_once('.') else {
                    continue;
                };
                let is_private = method.starts_with("__") && !method.ends_with("__");
                if is_private
                    || other.get(name) != base.get(name)
                    || merged.get(name) != Some(header)
                    || !f.src[x].contains(&format!("self.{method}"))
                    || lost_method(files, x, method)
                {
                    continue;
                }
                let subs = new_overrides(files, x, y, method);
                out.extend(subs.into_iter().map(|sub| Hook {
                    side,
                    base: (home, class),
                    sub,
                    method,
                }));
            }
        }
    }
    out
}

/// The text up to the end of the parameters of each undecorated method that
/// version `v` defines once, in a top-level class, by its name `K.run`.
fn headers<'f>(f: &'f FileAnalysis, v: usize) -> BTreeMap<&'f str, &'f str> {
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Method && f.defs[v].get(&e.name) == Some(&1))
        .filter(|e| e.name.matches('.').count() == 1 && !e.name.contains(['/', '#']))
        .filter_map(|e| Some((e.name.as_str(), header(f.src[v].get(e.span.clone())?)?)))
        .collect()
}

/// `def run(self, x)` of a method's text. A bracket in a string may end it
/// elsewhere, so this only picks candidates.
fn header(entity: &str) -> Option<&str> {
    let mut rest = entity.trim_start();
    while rest.starts_with('#') {
        rest = rest.split_once('\n')?.1.trim_start();
    }
    if !rest.starts_with("def ") && !rest.starts_with("async def ") {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth <= 1 => return rest.get(..=i),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Whether the merge lost a method `method` of any class that version `x` has.
/// The other side may have renamed that class.
fn lost_method(files: &[&FileAnalysis], x: usize, method: &str) -> bool {
    files.iter().any(|f| {
        f.defs[x].keys().any(|name| {
            name.rsplit_once('.').is_some_and(|(_, m)| m == method)
                && !f.defs[MERGED].contains_key(name)
        })
    })
}

/// The files and classes of each `method` that only version `y` added.
fn new_overrides<'f>(
    files: &[&'f FileAnalysis],
    x: usize,
    y: usize,
    method: &str,
) -> Vec<(usize, &'f str)> {
    let mut out = Vec::new();
    for (file, f) in files.iter().enumerate() {
        if f.src[y] == f.src[BASE] {
            continue;
        }
        for e in f.entities[y].iter() {
            let class = match e.name.split_once('.') {
                Some((class, m)) if m == method && !class.contains(['/', '#']) => class,
                _ => continue,
            };
            let once = |v: usize| f.defs[v].get(&e.name) == Some(&1);
            let is_old = |g: &&FileAnalysis| {
                g.defs[BASE].contains_key(&e.name) || g.defs[x].contains_key(&e.name)
            };
            if once(y) && once(MERGED) && !files.iter().any(is_old) {
                out.push((file, class));
            }
        }
    }
    out
}

/// The finding for a call of `self.run(..)` in `K` that `S.run` can't take.
/// `None` when there is none, or anything is unclear.
fn check_hook<'a>(
    hook: &Hook,
    merged: &Version<'_, 'a>,
    y: &Version<'_, 'a>,
    opaque: &[&str],
) -> Option<Finding> {
    let method = hook.method;
    let class_id = |(file, name): (usize, &str)| -> Option<ClassId<'a>> {
        let (name, _) = merged.module(file)?.classes.get_key_value(name)?;
        Some((file, *name))
    };
    let (base, sub) = (class_id(hook.base)?, class_id(hook.sub)?);
    let created = |v: &Version<'_, 'a>| Some(v.module(sub.0)?.created.contains(sub.1));
    if !created(merged)? || !created(y)? || !merged.missing(sub)?.is_empty() {
        return None;
    }
    let (family, _) = merged.ancestors(sub)?;
    let (old_family, _) = y.ancestors(sub)?;
    if !family.iter().any(|(id, _)| *id == base) || !old_family.iter().any(|(id, _)| *id == base) {
        return None;
    }

    let (written, takes) = merged.signature(sub, method)?;
    if takes.any_count || takes.any_keyword || y.signature(sub, method)?.0 != written {
        return None;
    }
    // The candidates come from a reading of the text that brackets can mislead.
    if merged.signature(base, method)?.0 == y.signature(base, method)?.0 {
        return None;
    }
    let x = match hook.side {
        MergeSide::Ours => OURS,
        MergeSide::Theirs => THEIRS,
    };
    let is_replaced = |go: &str| {
        family.iter().any(|(id, class)| {
            *id != base && (class.concrete.contains(go) || class.methods.contains(go))
        })
    };
    let calls: Vec<(&'a str, Vec<usize>)> = merged
        .failing_calls(base, method, &takes)?
        .into_iter()
        .filter(|(go, _)| !is_replaced(go) && merged.is_text_of(base, go, x, y.v))
        .collect();
    if calls.is_empty() || !y.all_calls_fit(base, method, &takes)? {
        return None;
    }

    let mut names: Vec<&str> = calls.iter().map(|(go, _)| *go).collect();
    names.push(method);
    let excused = |file: usize, words: &[&str]| {
        merged
            .files
            .get(file)
            .map_or(true, |f| words.iter().any(|w| f.src[MERGED].contains(w)))
    };
    let unread = |text: &&str| {
        names.iter().any(|name| mentions(text, name))
            && (mentions(text, base.1) || mentions(text, sub.1))
    };
    if excused(sub.0, EXPECTS)
        || family
            .iter()
            .any(|((file, _), _)| excused(*file, &["__getattribute__"]))
        || opaque.iter().any(unread)
        || merged.may_replace(&names)
    {
        return None;
    }
    Some(Finding {
        path: merged.path(sub.0).map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: format!("{}.{method}", sub.1),
        side: Some(hook.side),
        message: hook_message(hook, &calls, merged),
    })
}

fn hook_message(hook: &Hook, calls: &[(&str, Vec<usize>)], merged: &Version) -> String {
    let (home, class) = hook.base;
    let method = hook.method;
    let place = match merged.path(home) {
        Some(path) if home != hook.sub.0 => format!(" (in {path})"),
        _ => String::new(),
    };
    let callers: Vec<String> = calls
        .iter()
        .map(|(go, _)| format!("`{class}.{go}`"))
        .collect();
    let lines: BTreeSet<usize> = calls.iter().flat_map(|(_, l)| l.iter().copied()).collect();
    let at: Vec<String> = lines.iter().map(usize::to_string).collect();
    let (s, fails) = match at.len() {
        1 => ("", "call raises"),
        _ => ("s", "calls raise"),
    };
    format!(
        "{} changed the parameters of `{class}.{method}`{place} and calls `self.{method}(..)` \
         with them in {} at line{s} {}, but {} added `{}.{method}`, which doesn't take those \
         arguments, so the {fails} a TypeError",
        hook.side.name(),
        callers.join(", "),
        at.join(", "),
        hook.side.other().name(),
        hook.sub.1,
    )
}

/// What a method takes after `self`.
struct Takes<'a> {
    /// The parameters that a position fills.
    positional: Vec<Param<'a>>,
    /// The ones after `*`.
    keyword_only: Vec<Param<'a>>,
    /// It has `*args`.
    any_count: bool,
    /// It has `**kwargs`.
    any_keyword: bool,
}

struct Param<'a> {
    name: &'a str,
    required: bool,
    /// A keyword may pass it: it is not before a `/`.
    by_name: bool,
}

/// The arguments of a call without `*` and `**`.
struct Args<'a> {
    positional: usize,
    keywords: Vec<&'a str>,
}

impl<'a> Takes<'a> {
    /// Read a `parameters` node; `None` for a form that is not understood, or
    /// without a `self`.
    fn read(parameters: Node, src: &'a str) -> Option<Self> {
        let mut takes = Takes {
            positional: Vec::new(),
            keyword_only: Vec::new(),
            any_count: false,
            any_keyword: false,
        };
        for p in py_param_list(parameters) {
            match p.role {
                ParamRole::Variadic => takes.any_count = true,
                ParamRole::KeywordSplat => takes.any_keyword = true,
                ParamRole::Separator => {
                    if p.node.kind() == "positional_separator" {
                        takes.positional.iter_mut().for_each(|p| p.by_name = false);
                    }
                }
                ParamRole::Required | ParamRole::Optional | ParamRole::KeywordOnly => {
                    let (name, required) = match p.node.kind() {
                        "identifier" => (p.node, true),
                        "typed_parameter" => (p.node.named_child(0)?, true),
                        "default_parameter" | "typed_default_parameter" => {
                            (p.node.child_by_field_name("name")?, false)
                        }
                        _ => return None,
                    };
                    if name.kind() != "identifier" {
                        return None;
                    }
                    let param = Param {
                        name: text(name, src)?,
                        required,
                        by_name: true,
                    };
                    match p.role {
                        ParamRole::KeywordOnly => takes.keyword_only.push(param),
                        _ => takes.positional.push(param),
                    }
                }
                ParamRole::NotArgument | ParamRole::Unknown => return None,
            }
        }
        if takes.positional.is_empty() {
            return None;
        }
        takes.positional.remove(0);
        Some(takes)
    }

    /// Whether a call passes too many arguments, or a keyword that is unknown or
    /// already filled by position. One that only passes too few is not refused.
    fn refuses(&self, args: &Args) -> bool {
        let takes = |keyword: &str| {
            self.keyword_only.iter().any(|p| p.name == keyword)
                || match self
                    .positional
                    .iter()
                    .position(|p| p.by_name && p.name == keyword)
                {
                    Some(at) => at >= args.positional,
                    None => self.any_keyword,
                }
        };
        (!self.any_count && args.positional > self.positional.len())
            || !args.keywords.iter().all(|k| takes(k))
    }

    /// Whether a call passes all it has to, and nothing else.
    fn fits(&self, args: &Args) -> bool {
        let open = self.positional.iter().skip(args.positional);
        !self.refuses(args)
            && open
                .chain(&self.keyword_only)
                .all(|p| !p.required || (p.by_name && args.keywords.contains(&p.name)))
    }
}

impl<'a> Args<'a> {
    /// The arguments of the call that `function` is called in; `None` if it is
    /// not called, or with arguments that can't be counted.
    fn read(function: Node, src: &'a str) -> Option<Self> {
        let call = function.parent().filter(|p| {
            p.kind() == "call" && p.child_by_field_name("function") == Some(function)
        })?;
        let list = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "argument_list")?;
        let mut args = Args {
            positional: 0,
            keywords: Vec::new(),
        };
        for argument in children(list) {
            match argument.kind() {
                "list_splat" | "dictionary_splat" => return None,
                "keyword_argument" => {
                    let name = argument.child_by_field_name("name")?;
                    args.keywords.push(text(name, src)?);
                }
                _ => args.positional += 1,
            }
        }
        Some(args)
    }
}

/// The top-level, undecorated class `name`, which the file must bind only once.
fn class_node<'t>(tree: &'t Tree, name: &str, src: &str) -> Option<Node<'t>> {
    children(tree.root_node()).into_iter().find(|n| {
        n.kind() == "class_definition"
            && n.child_by_field_name("name").and_then(|n| text(n, src)) == Some(name)
    })
}

/// The `def` of the method `name`, if it is undecorated and nothing else in the
/// body of the class binds the name.
fn own_method<'t>(class: Node<'t>, name: &str, src: &str) -> Option<Node<'t>> {
    let mut found = None;
    for statement in children(class.child_by_field_name("body")?) {
        let bound = match statement.kind() {
            "function_definition" | "class_definition" => statement.child_by_field_name("name"),
            "decorated_definition" => statement
                .child_by_field_name("definition")
                .and_then(|d| d.child_by_field_name("name")),
            "expression_statement" => statement
                .named_child(0)
                .and_then(|a| a.child_by_field_name("left")),
            _ => None,
        };
        if bound.and_then(|n| text(n, src)) != Some(name) {
            continue;
        }
        if found.is_some() || statement.kind() != "function_definition" {
            return None;
        }
        found = Some(statement);
    }
    found
}

/// Visit `top` and every node below it, like [`walk`].
fn walk_below<'t>(top: Node<'t>, mut visit: impl FnMut(Node<'t>)) {
    let mut cursor = top.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// Every `self.name` in `scope`.
fn self_attributes<'t>(scope: Node<'t>, name: &str, src: &str) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    walk_below(scope, |node| {
        let is = |field: &str, want: &str| {
            node.child_by_field_name(field)
                .is_some_and(|n| n.kind() == "identifier" && text(n, src) == Some(want))
        };
        if node.kind() == "attribute" && is("object", "self") && is("attribute", name) {
            out.push(node);
        }
    });
    out
}

/// The lines where the method `go` calls `self.name(..)`, if `own` takes each of
/// these calls and `sub` refuses each. `None` when it has no such call, or may
/// choose between calls, or expect one to fail.
fn failing_lines(go: Node, name: &str, own: &Takes, sub: &Takes, src: &str) -> Option<Vec<usize>> {
    let first = py_param_list(go.child_by_field_name("parameters")?)
        .first()
        .map(|p| p.node)?;
    if first.kind() != "identifier" || text(first, src)? != "self" {
        return None;
    }
    let uses = self_attributes(go, name, src);
    if uses.is_empty() {
        return None;
    }
    let body = text(go, src)?;
    if INSPECTS.iter().any(|word| mentions(body, word)) {
        return None;
    }
    let mut rebound = false;
    walk_below(go, |node| {
        if node.kind() == "identifier" && text(node, src) == Some("self") {
            rebound |= is_target(node)
                || node.parent().is_some_and(|p| {
                    p.kind() == "named_expression" && p.child_by_field_name("name") == Some(node)
                });
        }
    });
    if rebound {
        return None;
    }
    let mut lines = Vec::new();
    for function in uses {
        let nested = std::iter::successors(function.parent(), Node::parent)
            .take_while(|n| *n != go)
            .any(|n| matches!(n.kind(), "function_definition" | "class_definition"));
        let args = Args::read(function, src)?;
        if nested || may_fail(function, src) || !sub.refuses(&args) || !own.fits(&args) {
            return None;
        }
        lines.push(function.start_position().row + 1);
    }
    Some(lines)
}

/// A top-level class: the index of its file in [`Version::files`], and its name.
type ClassId<'a> = (usize, &'a str);

/// A class and a method it declares.
type Method<'a> = (ClassId<'a>, &'a str);

/// The classes of one version of a file.
struct Module<'a> {
    /// Every identifier in the file.
    seen: HashSet<&'a str>,
    /// The top-level classes; `None` for one that can't be read.
    classes: HashMap<&'a str, Option<Class<'a>>>,
    /// The classes that the file creates by name.
    created: BTreeSet<&'a str>,
}

struct Class<'a> {
    start: usize,
    /// Its bases, without the ones from the standard library.
    bases: Vec<Base<'a>>,
    /// `ABC` or `metaclass=ABCMeta` is among its bases.
    abc: bool,
    /// The abstract methods in its body.
    methods: BTreeSet<&'a str>,
    /// Every other name its body binds.
    concrete: HashSet<&'a str>,
}

/// Where a base class is.
enum Base<'a> {
    /// In the same file.
    Here(&'a str),
    /// In the module that may live at one of `paths`.
    Imported {
        paths: Vec<String>,
        name: &'a str,
        /// The names that a package above the module must not bind: the
        /// submodules that `import a.b` reads as attributes (`b`), or for
        /// `from p import a`, `a` and `__getattr__`.
        parts: Vec<&'a str>,
    },
}

/// What one walk of a file finds.
struct Scan<'t, 'a> {
    names: Names<'t, 'a>,
    /// Every identifier in the file.
    seen: HashSet<&'a str>,
    /// The function of each call of a plain name (`K`) or an attribute (`a.K`).
    calls: Vec<Node<'t>>,
}

/// Walk a file; `None` when it can't be read in full.
fn scan<'t, 'a>(tree: &'t Tree, src: &'a str, path: Option<&'a str>) -> Option<Scan<'t, 'a>> {
    if tree.root_node().has_error() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut names = Names {
        src,
        path,
        classes: HashMap::new(),
        imports: HashMap::new(),
        modules: HashMap::new(),
        unsure: HashSet::new(),
        loose: HashSet::new(),
    };
    let mut calls = Vec::new();
    let mut star = false;
    walk(tree, |node| match node.kind() {
        "wildcard_import" => star = true,
        "call" => calls.extend(
            node.child_by_field_name("function")
                .filter(|f| matches!(f.kind(), "identifier" | "attribute")),
        ),
        "identifier" => {
            let Some(name) = text(node, src) else { return };
            seen.insert(name);
            match role(node, name, src) {
                Role::Read => {
                    if !keeps_module(node) {
                        names.loose.insert(name);
                    }
                }
                Role::Class(class) => {
                    if names.classes.insert(name, class).is_some()
                        || names.imports.contains_key(name)
                        || names.modules.contains_key(name)
                    {
                        names.unsure.insert(name);
                    }
                }
                Role::Import { module, target } => {
                    if names.imports.insert(name, (module, target)).is_some()
                        || names.classes.contains_key(name)
                        || names.modules.contains_key(name)
                    {
                        names.unsure.insert(name);
                    }
                }
                Role::Module { module, alias } => {
                    if names.modules.insert(name, (module, alias)).is_some()
                        || names.classes.contains_key(name)
                        || names.imports.contains_key(name)
                    {
                        names.unsure.insert(name);
                    }
                }
                Role::Unsure => {
                    names.unsure.insert(name);
                }
            }
        }
        _ => {}
    });
    if star {
        return None;
    }
    Some(Scan { names, seen, calls })
}

impl<'a> Module<'a> {
    fn read(tree: &Tree, src: &'a str, path: Option<&'a str>) -> Option<Self> {
        let Scan { names, seen, calls } = scan(tree, src, path)?;
        let created = calls
            .into_iter()
            .filter(|f| f.kind() == "identifier")
            .filter_map(|f| Some((text(f, src)?, f)))
            .filter(|(name, f)| names.classes.contains_key(name) && !may_fail(*f, src))
            .map(|(name, _)| name)
            .collect();
        let classes = names
            .classes
            .iter()
            .map(|(name, node)| {
                let sure = !names.unsure.contains(name);
                (*name, sure.then(|| names.class(*node)).flatten())
            })
            .collect();
        Some(Module {
            seen,
            classes,
            created,
        })
    }

    fn class(&self, name: &str) -> Option<&Class<'a>> {
        self.classes.get(name)?.as_ref()
    }
}

/// The index of the file at each path; `None` for a path given twice.
type Homes<'a> = HashMap<&'a str, Option<usize>>;

/// One version of the merge's Python files, each read on first use.
struct Version<'f, 'a> {
    files: &'f [&'f FileAnalysis<'a>],
    homes: &'f Homes<'a>,
    /// The texts that can't be read.
    opaque: &'f [&'f str],
    v: usize,
    /// By file; `None` inside for one that can't be read in full.
    modules: Vec<OnceCell<Option<Module<'a>>>>,
}

impl<'f, 'a> Version<'f, 'a> {
    fn new(
        files: &'f [&'f FileAnalysis<'a>],
        homes: &'f Homes<'a>,
        opaque: &'f [&'f str],
        v: usize,
    ) -> Self {
        let modules = files.iter().map(|_| OnceCell::new()).collect();
        Version {
            files,
            homes,
            opaque,
            v,
            modules,
        }
    }

    fn path(&self, file: usize) -> Option<&'a str> {
        self.files.get(file)?.path
    }

    fn module(&self, file: usize) -> Option<&Module<'a>> {
        let f = self.files.get(file)?;
        self.modules
            .get(file)?
            .get_or_init(|| Module::read(&*f.tree(self.v)?, f.src[self.v], f.path))
            .as_ref()
    }

    fn class(&self, (file, name): ClassId<'a>) -> Option<&Class<'a>> {
        self.module(file)?.class(name)
    }

    /// The class that `base`, written in `file`, stands for. `None` when no
    /// file of the merge, or more than one, can be the module it is from.
    fn resolve(&self, file: usize, base: &Base<'a>) -> Option<ClassId<'a>> {
        match base {
            Base::Here(name) => Some((file, *name)),
            Base::Imported { paths, name, parts } => {
                let mut homes = paths.iter().filter_map(|p| self.homes.get(p.as_str()));
                let home = match (homes.next(), homes.next()) {
                    (Some(home), None) => (*home)?,
                    _ => return None,
                };
                (!self.may_hide(home, parts)).then_some((home, *name))
            }
        }
    }

    /// Whether a package above the file `home` may bind one of `parts`, the
    /// submodules on the way to it, to something else.
    fn may_hide(&self, home: usize, parts: &[&str]) -> bool {
        if parts.is_empty() {
            return false;
        }
        let names_part = |text: &str| parts.iter().any(|part| mentions(text, part));
        let Some(path) = self.path(home) else {
            return true;
        };
        self.opaque.iter().any(|text| names_part(text))
            || self.files.iter().enumerate().any(|(file, f)| {
                let src = f.src[self.v];
                file != home
                    && f.path
                        .and_then(|p| p.strip_suffix("__init__.py"))
                        .is_some_and(|dir| {
                            (dir.is_empty() || dir.ends_with('/')) && path.starts_with(dir)
                        })
                    && (names_part(src) || UNSEEN.iter().any(|how| src.contains(how)))
            })
    }

    /// The class `id` and all its ancestors, and whether `ABC` is one. `None`
    /// when one of them can't be read.
    fn ancestors(&self, id: ClassId<'a>) -> Option<(Vec<(ClassId<'a>, &Class<'a>)>, bool)> {
        let mut all = vec![(id, self.class(id)?)];
        let mut next = 0;
        while let Some(&((file, _), class)) = all.get(next) {
            next += 1;
            for base in &class.bases {
                let base = self.resolve(file, base)?;
                let found = self.class(base)?;
                // A base has to exist first, which rules out cycles in a file.
                // One across files ends as no class is added twice.
                if (base.0 == file && found.start >= class.start)
                    || base == id
                    || all.len() >= MAX_ANCESTORS
                {
                    return None;
                }
                if all.iter().any(|(known, _)| *known == base) {
                    continue;
                }
                all.push((base, found));
            }
        }
        let abc = all.iter().any(|(_, c)| c.abc);
        Some((all, abc))
    }

    /// The abstract methods the class `id` still has; `None` when it can't be
    /// read in full.
    fn missing(&self, id: ClassId<'a>) -> Option<BTreeSet<Method<'a>>> {
        let (all, _) = self.ancestors(id)?;
        let mut missing = BTreeSet::new();
        for (declaring, class) in &all {
            // Python ignores `@abstractmethod` in a class that is no ABC.
            if class.methods.is_empty() || !self.ancestors(*declaring)?.1 {
                continue;
            }
            for method in &class.methods {
                if !all.iter().any(|(_, c)| c.concrete.contains(method)) {
                    missing.insert((*declaring, *method));
                }
            }
        }
        Some(missing)
    }

    /// Whether this version surely doesn't have the problem with the class.
    fn is_fine(&self, id: ClassId<'a>) -> bool {
        let (file, name) = id;
        self.module(file).is_some_and(|module| {
            !module.seen.contains(name)
                || self
                    .missing(id)
                    .is_some_and(|m| m.is_empty() || !module.created.contains(name))
        })
    }

    /// The names `file` defines or imports the class `id` under, and the lines
    /// where it calls one of them, or the class through its module, and nothing may
    /// expect that to fail. `None` when the file can't be read in full.
    fn creations(&self, file: usize, id: ClassId<'a>) -> Option<(BTreeSet<&'a str>, Vec<usize>)> {
        let f = self.files.get(file)?;
        let src = f.src[self.v];
        let tree = f.tree(self.v)?;
        let Scan { names, calls, .. } = scan(&tree, src, f.path)?;
        let mut locals: BTreeSet<&'a str> = names
            .imports
            .iter()
            .filter(|(_, (_, target))| text(*target, src) == Some(id.1))
            .map(|(local, _)| *local)
            .filter(|local| {
                names
                    .base(local)
                    .is_some_and(|b| self.resolve(file, &b) == Some(id))
            })
            .collect();
        if file == id.0 && names.classes.contains_key(id.1) && !names.unsure.contains(id.1) {
            locals.insert(id.1);
        }
        // Whether each module, as written, has the class.
        let mut modules: HashMap<&'a str, bool> = HashMap::new();
        let mut creates = |function: Node| {
            if function.kind() == "identifier" {
                return text(function, src).is_some_and(|name| locals.contains(name));
            }
            let field = |name| text(function.child_by_field_name(name)?, src);
            field("attribute") == Some(id.1)
                && field("object").is_some_and(|written| {
                    *modules.entry(written).or_insert_with(|| {
                        self.through_module(file, &names, written, id.1) == Some(id)
                    })
                })
        };
        let mut lines: Vec<usize> = calls
            .into_iter()
            .filter(|c| creates(*c) && !may_fail(*c, src))
            .map(|c| c.start_position().row + 1)
            .collect();
        lines.dedup();
        Some((locals, lines))
    }

    /// The class that `written.class` in `file` stands for, if `written` is a
    /// module that a top-level import of the file binds.
    fn through_module(
        &self,
        file: usize,
        names: &Names<'_, 'a>,
        written: &'a str,
        class: &'a str,
    ) -> Option<ClassId<'a>> {
        let Some((package, target)) = names.imports.get(written) else {
            return self.resolve(file, &names.module_base(written, class)?);
        };
        if names.unsure.contains(written) || names.loose.contains(written) {
            return None;
        }
        let target = text(*target, names.src)?;
        let mut paths = Vec::new();
        for path in py_module_paths(*package, names.path?, names.src)? {
            let dir = path
                .strip_suffix("__init__.py")
                .filter(|dir| dir.is_empty() || dir.ends_with('/'));
            match dir {
                Some(dir) => {
                    paths.push(format!("{dir}{target}.py"));
                    paths.push(format!("{dir}{target}/__init__.py"));
                }
                // `target` may be anything that the module `p.py` binds.
                None if self.homes.contains_key(path.as_str()) => return None,
                None => {}
            }
        }
        let base = Base::Imported {
            paths,
            name: class,
            // The import asks the package for the name before it looks for a file.
            parts: vec![target, "__getattr__"],
        };
        self.resolve(file, &base)
    }

    /// Whether any file may call something with one of `names`, or with an
    /// alias it imports `class` under, and not expect that to fail.
    fn still_creates(&self, class: &str, names: &BTreeSet<&str>) -> bool {
        self.files.iter().any(|f| {
            let src = f.src[self.v];
            if !names.iter().any(|name| mentions(src, name)) {
                return false;
            }
            let Some(tree) = f.tree(self.v).filter(|t| !t.root_node().has_error()) else {
                return true;
            };
            let mut aliases = HashSet::new();
            let mut called = HashSet::new();
            walk(&tree, |node| match node.kind() {
                "aliased_import" => {
                    let field = |name| text(node.child_by_field_name(name)?, src);
                    if field("name") == Some(class) {
                        aliases.extend(field("alias"));
                    }
                }
                "call" => {
                    let name = node
                        .child_by_field_name("function")
                        .and_then(|f| match f.kind() {
                            "identifier" => text(f, src),
                            "attribute" => text(f.child_by_field_name("attribute")?, src),
                            _ => None,
                        });
                    if let Some(name) = name.filter(|_| !is_expected_to_fail(node, src)) {
                        called.insert(name);
                    }
                }
                _ => {}
            });
            called
                .iter()
                .any(|name| names.contains(name) || aliases.contains(name))
        })
    }

    /// The parameters of the plain method `name` in the body of the class `id`,
    /// as written and as read.
    fn signature(&self, (file, class): ClassId<'a>, name: &str) -> Option<(&'a str, Takes<'a>)> {
        let f = self.files.get(file)?;
        let src = f.src[self.v];
        let tree = f.tree(self.v)?;
        let method = own_method(class_node(&tree, class, src)?, name, src)?;
        let parameters = method.child_by_field_name("parameters")?;
        Some((text(parameters, src)?, Takes::read(parameters, src)?))
    }

    /// The methods of the class `id` whose calls of `self.name(..)` fit its own
    /// `name` but not `sub`, with the lines of the calls.
    fn failing_calls(
        &self,
        (file, class): ClassId<'a>,
        name: &str,
        sub: &Takes,
    ) -> Option<Vec<(&'a str, Vec<usize>)>> {
        let f = self.files.get(file)?;
        let src = f.src[self.v];
        let tree = f.tree(self.v)?;
        let class = class_node(&tree, class, src)?;
        let parameters = own_method(class, name, src)?.child_by_field_name("parameters")?;
        let own = Takes::read(parameters, src)?;
        let mut out = Vec::new();
        for statement in children(class.child_by_field_name("body")?) {
            if statement.kind() != "function_definition" {
                continue;
            }
            let go = text(statement.child_by_field_name("name")?, src)?;
            if own_method(class, go, src).is_none() {
                continue;
            }
            if let Some(lines) = failing_lines(statement, name, &own, sub, src) {
                out.push((go, lines));
            }
        }
        Some(out)
    }

    /// Whether every `self.name` in the class `id` is a call that `sub` takes.
    fn all_calls_fit(&self, (file, class): ClassId, name: &str, sub: &Takes) -> Option<bool> {
        let f = self.files.get(file)?;
        let src = f.src[self.v];
        let tree = f.tree(self.v)?;
        let uses = self_attributes(class_node(&tree, class, src)?, name, src);
        let fits = |function: Node| Args::read(function, src).is_some_and(|args| sub.fits(&args));
        Some(uses.into_iter().all(fits))
    }

    /// Whether the method `go` of the class is as in version `x`, and not as in
    /// version `y`.
    fn is_text_of(&self, (file, class): ClassId, go: &str, x: usize, y: usize) -> bool {
        let name = format!("{class}.{go}");
        self.files.get(file).is_some_and(|f| {
            let here = def_texts(f, self.v, &name);
            here.len() == 1 && here == def_texts(f, x, &name) && here != def_texts(f, y, &name)
        })
    }

    /// Whether any file may set one of the attributes `names`, on a class or an
    /// object.
    fn may_replace(&self, names: &[&str]) -> bool {
        self.files.iter().any(|f| {
            let src = f.src[self.v];
            if !names.iter().any(|name| mentions(src, name)) {
                return false;
            }
            let quoted = |name: &&str| {
                src.contains(&format!("{name}\"")) || src.contains(&format!("{name}'"))
            };
            if (src.contains("setattr") || src.contains("patch")) && names.iter().any(quoted) {
                return true;
            }
            let Some(tree) = f.tree(self.v).filter(|t| !t.root_node().has_error()) else {
                return true;
            };
            let mut set = false;
            walk(&tree, |node| {
                set |= node.kind() == "attribute"
                    && node
                        .child_by_field_name("attribute")
                        .and_then(|n| text(n, src))
                        .is_some_and(|name| names.contains(&name))
                    && is_target(node);
            });
            set
        })
    }

    /// Whether the class declares the method abstract; `None` if unknown.
    fn is_abstract(&self, ((file, class), method): &Method) -> Option<bool> {
        let module = self.module(*file)?;
        if !module.seen.contains(class) {
            return Some(false);
        }
        Some(module.class(class)?.methods.contains(method))
    }
}

/// What an identifier does to its name.
enum Role<'t> {
    /// It binds nothing in the file's scopes, or `abc`'s own names as usual.
    Read,
    /// It names this top-level, undecorated class.
    Class(Node<'t>),
    /// A top-level `from module import target` binds it, maybe with an alias.
    Import { module: Node<'t>, target: Node<'t> },
    /// A top-level `import module` binds it, or `import module as` it (`alias`).
    Module { module: Node<'t>, alias: bool },
    /// It binds the name, or may.
    Unsure,
}

fn role<'t>(node: Node<'t>, name: &str, src: &str) -> Role<'t> {
    let Some(parent) = node.parent() else {
        return Role::Unsure;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let read = match parent.kind() {
        "argument_list"
        | "decorator"
        | "subscript"
        | "return_statement"
        | "comparison_operator"
        | "binary_operator"
        | "attribute"
        | "keyword_argument" => true,
        // Also how `with f() as (a, b)`, `del (a, b)` and `type A = B` parse.
        "type" | "list" | "tuple" => {
            let mut above = Some(parent);
            while let Some(n) = above.filter(|n| matches!(n.kind(), "type" | "list" | "tuple")) {
                above = n.parent();
            }
            above.is_some_and(|n| {
                !matches!(
                    n.kind(),
                    "as_pattern_target" | "delete_statement" | "type_alias_statement"
                )
            })
        }
        "call" => is("function"),
        "assignment" => is("right"),
        "default_parameter" => is("value"),
        "dotted_name" if is_abc_import(parent, name, src) => true,
        // The `a` of `import a.b`, which binds only that.
        "dotted_name" if parent.named_child(0) == Some(node) => {
            return import_role(parent, parent.parent(), false);
        }
        "aliased_import" if is("alias") => {
            return match parent.child_by_field_name("name") {
                Some(target) => import_role(target, parent.parent(), true),
                None => Role::Unsure,
            };
        }
        "class_definition" if parent.parent().is_some_and(|p| p.kind() == "module") => {
            return Role::Class(parent);
        }
        _ => false,
    };
    match read {
        true => Role::Read,
        false => Role::Unsure,
    }
}

/// The role of the name that `statement` binds to `target`, which it imports,
/// under an `alias` or not.
fn import_role<'t>(target: Node<'t>, statement: Option<Node<'t>>, alias: bool) -> Role<'t> {
    let top = statement.filter(|s| s.parent().is_some_and(|p| p.kind() == "module"));
    if top.is_some_and(|s| s.kind() == "import_statement") {
        return Role::Module {
            module: target,
            alias,
        };
    }
    let module = top
        .filter(|s| s.kind() == "import_from_statement" && target.named_child_count() == 1)
        .and_then(|s| s.child_by_field_name("module_name"));
    match module {
        Some(module) => Role::Import { module, target },
        None => Role::Unsure,
    }
}

/// Whether the use of a name at `node`, which binds nothing, leaves a module of
/// that name as it is: it only reads an attribute, or it is no use of it.
fn keeps_module(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "attribute" if is("object") => {
            let mut whole = parent;
            while let Some(above) = whole.parent().filter(|p| {
                p.kind() == "attribute" && p.child_by_field_name("object") == Some(whole)
            }) {
                whole = above;
            }
            !is_target(whole)
        }
        "attribute" => is("attribute"),
        "keyword_argument" => is("name"),
        "dotted_name" | "aliased_import" => true,
        _ => false,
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
                return parent.child_by_field_name("left") == Some(at);
            }
            "delete_statement" | "as_pattern_target" => return true,
            _ => return false,
        }
    }
    false
}

/// Whether the dotted name in an import binds nothing, or is `import abc` or
/// one of `abc`'s names under its own name.
fn is_abc_import(dotted: Node, name: &str, src: &str) -> bool {
    let Some(import) = dotted.parent() else {
        return false;
    };
    match import.kind() {
        "relative_import" => true,
        // `from m import I as J` binds only `J`.
        "aliased_import" => {
            import.child_by_field_name("name") == Some(dotted)
                && import
                    .parent()
                    .is_some_and(|p| p.kind() == "import_from_statement")
        }
        "import_statement" => text(dotted, src) == Some("abc"),
        "import_from_statement" => {
            let module = import.child_by_field_name("module_name");
            module == Some(dotted)
                || (module.and_then(|m| text(m, src)) == Some("abc")
                    && matches!(name, "ABC" | "ABCMeta" | "abstractmethod"))
        }
        _ => false,
    }
}

/// Whether the call of `function` may be there to fail, or never run.
fn may_fail(function: Node, src: &str) -> bool {
    let mut above = function.parent();
    while let Some(n) = above {
        match n.kind() {
            "try_statement" | "lambda" => return true,
            _ if expects_error(n, src) => return true,
            _ => above = n.parent(),
        }
    }
    false
}

/// Whether `node` is in a `with` that expects an exception.
fn is_expected_to_fail(node: Node, src: &str) -> bool {
    std::iter::successors(node.parent(), Node::parent).any(|n| expects_error(n, src))
}

/// Whether `node` is a `with` that expects an exception: `pytest.raises`,
/// `assertRaises`, `contextlib.suppress`.
fn expects_error(node: Node, src: &str) -> bool {
    node.kind() == "with_statement"
        && text(node, src).map_or(true, |t| t.contains("aises") || t.contains("suppress"))
}

/// What a file's names stand for, to read its classes with.
struct Names<'t, 'a> {
    src: &'a str,
    path: Option<&'a str>,
    /// The top-level classes.
    classes: HashMap<&'a str, Node<'t>>,
    /// The module and the name there of each top-level `from` import.
    imports: HashMap<&'a str, (Node<'t>, Node<'t>)>,
    /// The module that each top-level `import` binds a name for, and whether
    /// the name is an alias. Without one, it is the module's first part.
    modules: HashMap<&'a str, (Node<'t>, bool)>,
    /// The names that something else may bind too.
    unsure: HashSet<&'a str>,
    /// The names used in a way that may change a module of that name, which an
    /// `import` or a `from` import may bind. Says nothing about a class.
    loose: HashSet<&'a str>,
}

impl<'a> Names<'_, 'a> {
    /// Whether `node` is `name`, or `abc.name`, of the standard library.
    fn is_std(&self, node: Node, name: &str) -> bool {
        let Some(written) = text(node, self.src) else {
            return false;
        };
        let first = match written.strip_prefix("abc.") {
            Some(rest) if rest == name => "abc",
            None if written == name => name,
            _ => return false,
        };
        !self.unsure.contains(first)
            && !self.classes.contains_key(first)
            && !self.imports.contains_key(first)
            && !self.modules.contains_key(first)
    }

    /// The class of the merge that `name` may stand for as a base.
    fn base(&self, name: &'a str) -> Option<Base<'a>> {
        if let Some((module, class)) = name.rsplit_once('.') {
            return self.module_base(module, class);
        }
        if self.classes.contains_key(name) {
            return Some(Base::Here(name));
        }
        if self.unsure.contains(name) {
            return None;
        }
        let (module, target) = self.imports.get(name)?;
        Some(Base::Imported {
            paths: py_module_paths(*module, self.path?, self.src)?,
            name: text(*target, self.src)?,
            parts: Vec::new(),
        })
    }

    /// The class that `written.class` may stand for, if `written` is a module.
    fn module_base(&self, written: &'a str, class: &'a str) -> Option<Base<'a>> {
        let first = written.split('.').next()?;
        // A name that a class or a `from` import binds too is unsure.
        if self.unsure.contains(first) || self.loose.contains(first) {
            return None;
        }
        let (module, alias) = *self.modules.get(first)?;
        let bound = if alias {
            first
        } else {
            text(module, self.src)?
        };
        if written != bound {
            return None;
        }
        Some(Base::Imported {
            paths: py_module_paths(module, self.path?, self.src)?,
            name: class,
            parts: children(module)
                .into_iter()
                .skip(1)
                .map(|part| text(part, self.src))
                .collect::<Option<_>>()?,
        })
    }

    /// Read a class; `None` when something in it is unclear.
    fn class(&self, node: Node) -> Option<Class<'a>> {
        if node.child_by_field_name("type_parameters").is_some() {
            return None;
        }
        let mut class = Class {
            start: node.start_byte(),
            bases: Vec::new(),
            abc: false,
            methods: BTreeSet::new(),
            concrete: HashSet::new(),
        };
        if let Some(bases) = node.child_by_field_name("superclasses") {
            for base in children(bases) {
                if self.is_std(base, "ABC") {
                    class.abc = true;
                } else if base.kind() == "keyword_argument" {
                    let key = base.child_by_field_name("name")?;
                    let value = base.child_by_field_name("value")?;
                    if text(key, self.src)? != "metaclass" || !self.is_std(value, "ABCMeta") {
                        return None;
                    }
                    class.abc = true;
                } else if !self.is_std(base, "object") {
                    class.bases.push(self.base(text(base, self.src)?)?);
                }
            }
        }
        let mut bound: BTreeMap<&str, bool> = BTreeMap::new();
        for statement in children(node.child_by_field_name("body")?) {
            let Some((name, is_abstract)) = self.binding(statement)? else {
                continue;
            };
            if matches!(name, "__new__" | "__init_subclass__") {
                return None;
            }
            // A private name is mangled, and `__eq__` alone sets `__hash__`.
            let plain = name != "__hash__" && (!name.starts_with("__") || name.ends_with("__"));
            bound
                .entry(name)
                .and_modify(|a| *a = false)
                .or_insert(is_abstract && plain);
        }
        for (name, is_abstract) in bound {
            if is_abstract {
                class.methods.insert(name);
            } else {
                class.concrete.insert(name);
            }
        }
        Some(class)
    }

    /// The name a statement of a class body binds, if any, and whether to an
    /// abstract method. `None` for a statement that is not understood.
    fn binding(&self, statement: Node) -> Option<Option<(&'a str, bool)>> {
        let name = |n: Node| text(n.child_by_field_name("name")?, self.src);
        match statement.kind() {
            "pass_statement" => Some(None),
            "function_definition" | "class_definition" => Some(Some((name(statement)?, false))),
            "decorated_definition" => {
                let function = statement.child_by_field_name("definition")?;
                if function.kind() != "function_definition" {
                    return None;
                }
                Some(Some((name(function)?, self.is_abstract(statement))))
            }
            "expression_statement" => {
                let parts = children(statement);
                let [only] = parts.as_slice() else {
                    return None;
                };
                match only.kind() {
                    "string" | "concatenated_string" | "ellipsis" => Some(None),
                    "assignment" => {
                        let left = only.child_by_field_name("left")?;
                        let chained = only
                            .child_by_field_name("right")
                            .is_some_and(|r| r.kind().ends_with("assignment"));
                        if left.kind() != "identifier" || chained {
                            return None;
                        }
                        Some(Some((text(left, self.src)?, false)))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether the decorators make an abstract method, and do nothing else.
    fn is_abstract(&self, decorated: Node) -> bool {
        let mut marks = 0;
        for decorator in children(decorated) {
            if decorator.kind() != "decorator" {
                continue;
            }
            let parts = children(decorator);
            let [what] = parts.as_slice() else {
                return false;
            };
            if self.is_std(*what, "abstractmethod") {
                marks += 1;
            } else if !["property", "classmethod", "staticmethod"]
                .iter()
                .any(|name| self.is_std(*what, name))
            {
                return false;
            }
        }
        marks == 1
    }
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
