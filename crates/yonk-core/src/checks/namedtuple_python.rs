//! A Python named tuple that one side gives other fields, while the other
//! side adds code that only works with the old fields. The edits don't touch,
//! so the merge is clean and the program raises. Three kinds of code are
//! reported, each once per file:
//!
//! - **A call.** `P(1, 2)`, by position or by keyword, after the other side
//!   added a field to `P = namedtuple("P", ["x", "y"])`, or `a.P(1, 2)` after
//!   a top-level `import a`. It raises a `TypeError` and is a
//!   [`FindingKind::MissingField`]. The same call of a `class P(NamedTuple)`
//!   belongs to [`super::dataclass_python`].
//! - **An unpacking.** `(x,) = load()`, `x, = load()` or `[x] = load()` into
//!   the old number of names, where the function `load` returns `P(..)` and
//!   `P` is a named tuple of either form. It raises a `ValueError` and is a
//!   [`FindingKind::ArityMismatch`]. A field with a default counts too, and
//!   then `load` itself may be unchanged.
//! - **A `_replace`.** `P(1, 2)._replace(x=3)`, or `p._replace(x=3)` on a
//!   local of a function that is assigned once, by `p = P(..)`, after the other
//!   side removed or renamed the field `x`. It raises and is a
//!   [`FindingKind::MissingField`], unless the keyword is reported already as a
//!   broken reference in that file.
//!
//! # What counts
//!
//! The fields are known in all four versions, the other side left them alone,
//! and the merge has them as the first side wrote them. For a call or unpacking
//! that side added at least one field and removed none; for a `_replace` it
//! removed at least one. The other side added the use, counted by its text, in the file that defines the name or in one with a top-level
//! `from M import P` (or `load`), or `import M` for a call `M.P(..)`. Every
//! call and unpacking in base, ours and theirs must fit the fields of its own
//! version, or the code was already broken before the merge.
//!
//! A finding can make the merge driver refuse a clean merge, so every doubt
//! means no finding:
//!
//! - **The factory** ([`File::factory`]) is `collections.namedtuple`, called
//!   with exactly a plain string and a literal field list: a list or tuple of
//!   plain strings, or one plain string. Any keyword (`defaults=`, `rename=`),
//!   prefix, escape or splat is a doubt, and so is a field name that Python
//!   refuses.
//! - **The class** ([`File::class`]) has `typing.NamedTuple` as its only base,
//!   no decorator and no type parameters. Its body has only fields, methods,
//!   strings, `pass` and plain assignments, without `__new__`, `__init__`,
//!   `__iter__`, a `ClassVar` or a name bound twice.
//! - **The function** ([`returns`]) is top-level, defined once in every version,
//!   undecorated, not `async` and no generator. Its only `return` is the last
//!   statement of its body and returns a call of `P` that fits.
//! - **The names.** Each file that mentions `P` (or `load`) binds it at most
//!   once, at the top level, and has no star import ([`scan`]). An import of it
//!   with `as` anywhere is a doubt for the whole merge, as it may be an old use
//!   that nobody checked. So is a call `x.load()` of any `x`, and a call
//!   `x.P(..)` unless the file binds `x` once, by a top-level `import x` that
//!   is surely the defining file ([`Merge::through_module`]).
//! - **The module** of an import can only be the defining file: no other file
//!   of the merge, nor an unchanged one of the repository if it can be read,
//!   may be meant ([`Merge::reaches`]).
//! - **Replacing.** No file that mentions the name, even an unreadable one, has
//!   a word that may change it at run time ([`REPLACES`]).
//! - **A `_replace`** has only keywords, and no file that mentions `P` assigns
//!   an attribute `_replace` or has a `def _replace`.
//! - **The use** has no `*args`, `**kwargs`, generator argument or starred
//!   target, and is not there to fail ([`may_fail`]): in a `try`, a lambda, a
//!   `with` that expects an exception, or a test marked as failing.
//!
//! # Missed
//!
//! `a.load()` through a module, and `a.P(..)` after `import a as m`,
//! `from p import a` or `import p.a`, or beside an `x.P(..)` of another `x`.
//! Aliases, imports inside a function or an `if`, `r = load()` that is unpacked
//! later, methods, `async` functions, functions with several or nested
//! `return`s or that a side added, `typing.NamedTuple("P", [..])`, subclasses of
//! `namedtuple(..)`, calls and unpackings broken by fields that were removed or
//! renamed, `_replace` on a module-level name, a parameter, a result of another
//! `_replace` or a local that is used in an unusual way, and files that the
//! merge did not change.
//!
//! # Cost
//!
//! No tree is read unless the entities show that one side changed the
//! arguments of a `namedtuple(..)`, or added or removed an annotated member of
//! a class in a file that mentions `NamedTuple` ([`candidates`]), and the other side
//! changed a file that mentions the tuple, or a function that names it. A file
//! with calls `x.P(..)` is walked once more for each such `x`.

use super::arity::py_module_paths;
use super::{
    mentions, node_field, strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, MergeSide,
    RepoFiles, BASE, MERGED,
};
use crate::{EntityKind, Language};
use std::collections::BTreeSet;
use tree_sitter::{Node, Tree};

/// Longer code is not quoted in a message.
const MAX_SHOWN: usize = 60;

/// Words of a file that may replace a name, or change what the tuple does, at
/// run time.
const REPLACES: [&str; 10] = [
    "setattr",
    "patch",
    "globals",
    "vars",
    "sys.modules",
    "exec",
    "__dict__",
    "__new__",
    "__defaults__",
    "__iter__",
];

/// Names that `namedtuple` refuses.
const KEYWORDS: [&str; 35] = [
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// A named tuple in one version.
#[derive(Debug, PartialEq, Eq)]
struct Tuple<'a> {
    /// In order, each with whether it has no default.
    fields: Vec<(&'a str, bool)>,
    /// `class P(NamedTuple)`, not `P = namedtuple(..)`.
    is_class: bool,
}

/// The arguments of one `P(..)`.
struct Arguments<'a> {
    positional: usize,
    keywords: Vec<&'a str>,
}

/// How a call or unpacking goes with the fields of a version.
#[derive(Debug, PartialEq, Eq)]
enum Fit {
    Fits,
    /// It lacks only what a new field needs.
    Short,
    Wrong,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let merge = Merge {
        files,
        opaque,
        repo,
    };
    for home in files {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in candidates(home, side.version()) {
                merge.check(home, side, name, out);
            }
        }
    }
}

/// Whether `f` is a Python file whose four versions all parse.
fn readable(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && (0..4).all(|v| f.tree_ok(v))
}

/// The names in `home` that may be a named tuple whose fields version `x`
/// changed. Reads only the text and entities.
fn candidates<'f>(home: &'f FileAnalysis, x: usize) -> BTreeSet<&'f str> {
    let mut found = BTreeSet::new();
    if !readable(home) || home.src[x] == home.src[BASE] {
        return found;
    }
    if mentions(home.src[MERGED], "namedtuple") {
        let factories = |v: usize| {
            home.entities[v].iter().filter_map(move |e| {
                let text = home.src[v].get(e.span.clone())?;
                let call = text.get(text.find("namedtuple")?..)?.trim_end();
                (e.kind == EntityKind::Constant).then_some((e.name.as_str(), call))
            })
        };
        let old: Vec<_> = factories(BASE).collect();
        let changed = factories(x)
            .filter(|new| old.iter().any(|o| o.0 == new.0) && !old.contains(new))
            .map(|(name, _)| name);
        found.extend(changed);
    }
    if mentions(home.src[MERGED], "NamedTuple") {
        let fields = |v: usize| {
            home.entities[v].iter().filter_map(move |e| {
                let (class, member) = strip_dup_suffix(&e.name).split_once('.')?;
                let text = home.src[v].get(e.span.clone())?;
                annotates(text, member).then_some((class, member))
            })
        };
        let old: BTreeSet<_> = fields(BASE).collect();
        let changed = fields(x)
            .filter(|new| !old.contains(new) && home.defs[BASE].contains_key(new.0))
            .map(|(class, _)| class);
        found.extend(changed);
        let new: BTreeSet<_> = fields(x).collect();
        let lost = old
            .iter()
            .filter(|old| !new.contains(*old) && home.defs[x].contains_key(old.0))
            .map(|&(class, _)| class);
        found.extend(lost);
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

/// The files of a merge and what may be read beside them.
struct Merge<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    opaque: &'f [&'f str],
    repo: Option<&'f dyn RepoFiles>,
}

impl<'f, 'a> Merge<'f, 'a> {
    /// Report the uses of the tuple `name` of `home`, and the unpackings of
    /// functions that return it, that broke because `side` changed its fields.
    fn check(&self, home: &FileAnalysis<'a>, side: MergeSide, name: &str, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let called = self.is_used(name, y);
        let functions: Vec<_> = self
            .functions(name)
            .into_iter()
            .filter(|(_, function)| self.is_used(function, y))
            .collect();
        if !(called || !functions.is_empty()) || self.is_replaced(name) {
            return;
        }
        let read = |v: usize| read_tuple(&*home.tree(v)?, home.src[v], name);
        let (Some(old), Some(new)) = (read(BASE), read(x)) else {
            return;
        };
        let has = |tuple: &Tuple, field: &str| tuple.fields.iter().any(|f| f.0 == field);
        let added: Vec<&str> = new
            .fields
            .iter()
            .map(|f| f.0)
            .filter(|field| !has(&old, field))
            .collect();
        let removed: Vec<&str> = old
            .fields
            .iter()
            .map(|f| f.0)
            .filter(|field| !has(&new, field))
            .collect();
        if read(y).as_ref() != Some(&old) || read(MERGED).as_ref() != Some(&new) {
            return;
        }
        if !removed.is_empty() {
            if called {
                self.check_replace(home, side, name, (&old, &new), &removed, out);
            }
            return;
        }
        if added.is_empty() {
            return;
        }
        let change = format!("{} added the {}", side.name(), list(&added));
        let adder = side.other().name();
        if called && !old.is_class {
            let stale = self.stale(home, name, (x, y), true, read_call, |tuple_is_new, call| {
                fit(if tuple_is_new { &new } else { &old }, call)
            });
            for (path, texts) in stale.unwrap_or_default() {
                let shown = shown(&texts, &format!("`{name}(..)`"), "call");
                out.push(Finding {
                    path,
                    kind: FindingKind::MissingField,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{change} to the namedtuple `{name}`, but {adder} added {shown}"
                    ),
                });
            }
        }
        for (file, function) in functions {
            let returns_it = |v: usize| {
                let tuple = if v == x || v == MERGED { &new } else { &old };
                self.returns(file, v, function, (home, name), tuple)
            };
            if self.is_replaced(function)
                || ![BASE, x, y, MERGED]
                    .into_iter()
                    .all(|v| returns_it(v).is_some())
            {
                continue;
            }
            let (before, after) = (old.fields.len(), new.fields.len());
            let stale = self.stale(
                file,
                function,
                (x, y),
                false,
                unpacking,
                |tuple_is_new, &size| match (size == before, size == after) {
                    (true, _) if tuple_is_new => Fit::Short,
                    (true, _) => Fit::Fits,
                    (_, true) if tuple_is_new => Fit::Fits,
                    _ => Fit::Wrong,
                },
            );
            for (path, texts) in stale.unwrap_or_default() {
                let long = format!("an unpacking of `{function}(..)`");
                let shown = shown(&texts, &long, "unpacking");
                out.push(Finding {
                    path,
                    kind: FindingKind::ArityMismatch,
                    symbol: function.to_string(),
                    side: Some(side),
                    message: format!(
                        "{change} to `{name}`, which `{function}` returns, but {adder} added {shown}"
                    ),
                });
            }
        }
    }

    /// Report the `_replace` calls on the tuple `name` of `home` that name a
    /// field which `side` removed.
    fn check_replace(
        &self,
        home: &FileAnalysis<'a>,
        side: MergeSide,
        name: &str,
        (old, new): (&Tuple, &Tuple),
        removed: &[&str],
        out: &mut Vec<Finding>,
    ) {
        let (x, y) = (side.version(), side.other().version());
        let added = self.files.iter().any(|f| {
            f.src[y] != f.src[BASE]
                && mentions(f.src[MERGED], name)
                && mentions(f.src[MERGED], "_replace")
        });
        if !added || self.redefines_replace(name) {
            return;
        }
        let fits = |tuple_is_new: bool, (call, keywords): &(Arguments, Vec<&str>)| {
            let tuple = if tuple_is_new { new } else { old };
            let has = |k: &&str| tuple.fields.iter().any(|f| f.0 == *k);
            let named = keywords.iter().all(has);
            match (tuple_is_new, fit(tuple, call)) {
                (_, Fit::Fits) if named => Fit::Fits,
                // The merge may break the constructor too.
                (true, _) if !named => Fit::Short,
                _ => Fit::Wrong,
            }
        };
        let stale = self.stale(home, name, (x, y), true, read_replaces, fits);
        for (path, texts) in stale.unwrap_or_default() {
            // The keyword may be reported already, as it is for a class member.
            let reported = out.iter().any(|f| {
                f.kind == FindingKind::BrokenReference
                    && f.path == path
                    && removed.contains(&f.symbol.as_str())
            });
            if reported {
                continue;
            }
            let shown = shown(&texts, &format!("`{name}(..)._replace(..)`"), "call");
            out.push(Finding {
                path,
                kind: FindingKind::MissingField,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} removed the {} from the namedtuple `{name}`, but {} added {shown}",
                    side.name(),
                    list(removed),
                    side.other().name()
                ),
            });
        }
    }

    /// Whether a merged text that mentions `name` may give it another
    /// `_replace`.
    fn redefines_replace(&self, name: &str) -> bool {
        let read = self.files.iter().map(|f| f.src[MERGED]);
        read.chain(self.opaque.iter().copied()).any(|text| {
            mentions(text, name)
                && text.match_indices("_replace").any(|(at, word)| {
                    let before = text[..at].trim_end();
                    let after = text[at + word.len()..].trim_start();
                    before.ends_with("def")
                        || before.ends_with('.')
                            && after.starts_with('=')
                            && !after.starts_with("==")
                })
        })
    }

    /// Whether version `y` changed a file that mentions `name` in the merge.
    fn is_used(&self, name: &str, y: usize) -> bool {
        self.files.iter().any(|f| {
            f.lang == Language::Python && f.src[y] != f.src[BASE] && mentions(f.src[MERGED], name)
        })
    }

    /// The top-level functions that every version defines once and whose merged
    /// text mentions `tuple`, each with its file. Reads only the text and
    /// entities.
    fn functions(&self, tuple: &str) -> Vec<(&'f FileAnalysis<'a>, &'f str)> {
        let files = self.files.iter().filter(|f| readable(f));
        files
            .flat_map(|f| f.entities[MERGED].iter().map(move |e| (f, e)))
            .filter(|(f, e)| {
                e.kind == EntityKind::Function
                    && !e.name.contains(['.', '/', '#'])
                    && f.defs.iter().all(|defs| defs.get(&e.name) == Some(&1))
                    && f.src[MERGED]
                        .get(e.span.clone())
                        .is_some_and(|text| mentions(text, tuple))
            })
            .map(|(f, e)| (f, e.name.as_str()))
            .collect()
    }

    /// Whether a merged text that mentions `name` has one of [`REPLACES`].
    fn is_replaced(&self, name: &str) -> bool {
        let read = self.files.iter().map(|f| f.src[MERGED]);
        read.chain(self.opaque.iter().copied())
            .any(|text| mentions(text, name) && REPLACES.iter().any(|word| mentions(text, word)))
    }

    /// The uses of `name`, which `home` defines, that version `y` added and that
    /// only the fields of version `x` break: their texts for each file with
    /// some. `by_module` is as in [`Merge::uses`]. `read` reads a use from a
    /// call of `name`, and `fit` tells how it goes with the new (`true`) or old
    /// fields. `None` when a use is unsure or was broken before the merge.
    fn stale<T, R: IntoIterator<Item = (&'a str, T)>>(
        &self,
        home: &FileAnalysis<'a>,
        name: &str,
        (x, y): (usize, usize),
        by_module: bool,
        read: impl Fn(Node, &'a str) -> R,
        fit: impl Fn(bool, &T) -> Fit,
    ) -> Option<Vec<(Option<String>, Vec<&'a str>)>> {
        let mut found = Vec::new();
        for f in self.files.iter().filter(|f| f.lang == Language::Python) {
            let uses = |v: usize| self.uses(f, v, home, name, by_module, &read);
            let (before, changed, adding) = (uses(BASE)?, uses(x)?, uses(y)?);
            let fits = |uses: &[(&str, T)], is_new: bool| {
                uses.iter().all(|(_, what)| fit(is_new, what) == Fit::Fits)
            };
            if !fits(&before, false) || !fits(&adding, false) || !fits(&changed, true) {
                return None;
            }
            let count =
                |uses: &[(&str, T)], text: &str| uses.iter().filter(|u| u.0 == text).count();
            let texts: Vec<&str> = uses(MERGED)?
                .into_iter()
                .filter(|(text, what)| {
                    fit(false, what) == Fit::Fits
                        && fit(true, what) == Fit::Short
                        && count(&adding, text) > count(&before, text)
                })
                .map(|(text, _)| text)
                .collect();
            if !texts.is_empty() {
                found.push((f.path.map(str::to_string), texts));
            }
        }
        Some(found)
    }

    /// What `read` makes of the calls in version `v` of `f` to `name`, which
    /// `home` defines, in the order of the source and without those that may be
    /// there to fail. `None` when the name may mean something else there. Calls
    /// `x.name(..)` count only if `by_module`, and are a doubt otherwise.
    fn uses<R: IntoIterator>(
        &self,
        f: &FileAnalysis<'a>,
        v: usize,
        home: &FileAnalysis<'a>,
        name: &str,
        by_module: bool,
        read: impl Fn(Node, &'a str) -> R,
    ) -> Option<Vec<R::Item>> {
        let src = f.src[v];
        if !mentions(src, name) {
            return Some(Vec::new());
        }
        // `pytestmark = pytest.mark.xfail` marks every test in the file.
        if !f.tree_ok(v) || mentions(src, "pytestmark") && mentions(src, "xfail") {
            return None;
        }
        let tree = f.tree(v)?;
        let names = scan(&tree, src, name)?;
        if !names.members.is_empty() && !by_module {
            return None;
        }
        let mut calls = match self.is_home(f, v, names.binding, home)? {
            true => names.calls,
            false => Vec::new(),
        };
        if !names.members.is_empty() {
            self.through_module(f, v, &tree, &names.members, home)?;
            calls.extend(names.members);
            calls.sort_by_key(|call| call.start_byte());
        }
        let calls = calls.into_iter().filter(|&call| !may_fail(call, src));
        Some(calls.flat_map(|call| read(call, src)).collect())
    }

    /// `Some` if the `x` of every call `x.name(..)` in `members`, from the
    /// `tree` of version `v` of `f`, is certainly the module `home`: bound once,
    /// by a top-level `import x`. Any other `x` may be the module too, so its
    /// call may be an old use that nobody checked.
    fn through_module(
        &self,
        f: &FileAnalysis<'a>,
        v: usize,
        tree: &Tree,
        members: &[Node],
        home: &FileAnalysis<'a>,
    ) -> Option<()> {
        if std::ptr::eq(f, home) {
            return None;
        }
        let src = f.src[v];
        let mut objects = BTreeSet::new();
        for member in members {
            let object = member
                .child_by_field_name("function")?
                .child_by_field_name("object")
                .filter(|o| o.kind() == "identifier")?;
            objects.insert(text(object, src)?);
        }
        for object in objects {
            let Some(Binding::Module(module)) = scan(tree, src, object)?.binding else {
                return None;
            };
            if !self.reaches(f, v, module, home)? {
                return None;
            }
        }
        Some(())
    }

    /// Whether `binding`, in version `v` of `f`, is the definition in `home`.
    /// `None` if it may be.
    fn is_home(
        &self,
        f: &FileAnalysis<'a>,
        v: usize,
        binding: Option<Binding>,
        home: &FileAnalysis<'a>,
    ) -> Option<bool> {
        match binding {
            Some(Binding::Class(_) | Binding::Value(_) | Binding::Function(_)) => {
                Some(std::ptr::eq(f, home))
            }
            Some(Binding::From(module)) => self.reaches(f, v, module, home),
            Some(Binding::Module(_)) | None => Some(false),
        }
    }

    /// Whether `module`, the name of a module that version `v` of `f` imports
    /// from, is `home`. `None` when another file may be meant as well, or when
    /// `home` is only found from a script's own directory.
    fn reaches(
        &self,
        f: &FileAnalysis<'a>,
        v: usize,
        module: Node,
        home: &FileAnalysis<'a>,
    ) -> Option<bool> {
        let (importer, target) = (f.path?, home.path?);
        let mut paths = py_module_paths(module, importer, f.src[v])?;
        let is_target = |p: &String| p == target;
        let exact = paths.iter().any(is_target);
        if module.kind() == "dotted_name" {
            if let Some((dir, _)) = importer.rsplit_once('/') {
                // The first two are from the root, the others from `src`.
                let beside: Vec<String> =
                    paths.iter().take(2).map(|p| format!("{dir}/{p}")).collect();
                paths.extend(beside);
            }
        }
        if !exact {
            return (!paths.iter().any(is_target)).then_some(false);
        }
        paths.retain(|p| !is_target(p));
        // An empty file counts too: `a/__init__.py` hides `a.py`.
        let in_merge = |p: &String| self.files.iter().any(|m| m.path == Some(p.as_str()));
        if paths.iter().any(in_merge) {
            return None;
        }
        // Once is enough, and the merged version is read last.
        let repo = self.repo.filter(|_| v == MERGED);
        let hidden = repo.is_some_and(|repo| repo.read(&paths).iter().any(Option::is_some));
        (!hidden).then_some(true)
    }

    /// `Some` if every call of `function`, in version `v` of `f`, certainly
    /// returns the `tuple` that `home` calls `name`.
    fn returns(
        &self,
        f: &FileAnalysis<'a>,
        v: usize,
        function: &str,
        (home, name): (&FileAnalysis<'a>, &str),
        tuple: &Tuple,
    ) -> Option<()> {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let Some(Binding::Function(def)) = scan(&tree, src, function)?.binding else {
            return None;
        };
        let call = returned_call(def)?;
        let names = scan(&tree, src, name)?;
        let (_, arguments) = read_call(call, src)?;
        let sure = names.calls.contains(&call)
            && self.is_home(f, v, names.binding, home)?
            && fit(tuple, &arguments) == Fit::Fits;
        sure.then_some(())
    }
}

/// The call that the function `def` returns, if its only `return` is the last
/// statement of its body, and it is neither `async` nor a generator.
fn returned_call(def: Node) -> Option<Node> {
    let mut c = def.walk();
    if def.children(&mut c).any(|n| n.kind() == "async") {
        return None;
    }
    let body = def.child_by_field_name("body")?;
    let last = children(body)
        .pop()
        .filter(|n| n.kind() == "return_statement")?;
    let mut c = body.walk();
    let mut returns = 0;
    'nodes: loop {
        let inner = match c.node().kind() {
            "yield" => return None,
            "function_definition" | "class_definition" | "lambda" => false,
            "return_statement" => {
                returns += 1;
                true
            }
            _ => true,
        };
        if inner && c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'nodes;
            }
        }
    }
    let mut value = children(last).into_iter().next()?;
    while value.kind() == "parenthesized_expression" {
        value = children(value).into_iter().next()?;
    }
    (returns == 1 && value.kind() == "call").then_some(value)
}

fn fit(tuple: &Tuple, call: &Arguments) -> Fit {
    let Some(open) = tuple.fields.get(call.positional..) else {
        return Fit::Wrong;
    };
    if !call.keywords.iter().all(|k| open.iter().any(|f| f.0 == *k)) {
        return Fit::Wrong;
    }
    match open.iter().any(|f| f.1 && !call.keywords.contains(&f.0)) {
        true => Fit::Short,
        false => Fit::Fits,
    }
}

fn list(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    let plural = if names.len() == 1 { "" } else { "s" };
    format!("field{plural} {}", quoted.join(", "))
}

/// The first of `texts`, or `long` if that can't be quoted, and how many more
/// of the same `kind` there are.
fn shown(texts: &[&str], long: &str, kind: &str) -> String {
    let short = texts
        .first()
        .filter(|t| t.chars().count() <= MAX_SHOWN && !t.contains(['\n', '\r', '`']));
    let first = short.map_or(long.to_string(), |text| format!("`{text}`"));
    match texts.len() {
        0 | 1 => first,
        2 => format!("{first} and 1 more such {kind}"),
        n => format!("{first} and {} more such {kind}s", n - 1),
    }
}

/// The text and arguments of a `call`; `None` if their number or names are
/// unknown.
fn read_call<'a>(call: Node, src: &'a str) -> Option<(&'a str, Arguments<'a>)> {
    let list = call
        .child_by_field_name("arguments")
        .filter(|a| a.kind() == "argument_list")?;
    let mut out = Arguments {
        positional: 0,
        keywords: Vec::new(),
    };
    for arg in children(list) {
        match arg.kind() {
            "list_splat" | "dictionary_splat" | "parenthesized_list_splat" => return None,
            "keyword_argument" => out.keywords.push(node_field(arg, "name", src)?),
            _ => out.positional += 1,
        }
    }
    Some((text(call, src)?, out))
}

/// The `_replace` calls on what `call` returns, each with its text, the
/// arguments of `call` and the fields it names. None for a use that is unsure or
/// may be there to fail.
fn read_replaces<'a>(call: Node, src: &'a str) -> Vec<(&'a str, (Arguments<'a>, Vec<&'a str>))> {
    let mut value = call;
    while let Some(parent) = value
        .parent()
        .filter(|p| p.kind() == "parenthesized_expression")
    {
        value = parent;
    }
    let receivers = match value.parent() {
        Some(p) if p.kind() == "attribute" => vec![value],
        Some(p) if p.kind() == "assignment" => local_reads(p, value, src),
        _ => Vec::new(),
    };
    receivers
        .into_iter()
        .filter_map(|receiver| {
            let attribute = receiver.parent().filter(|p| {
                p.kind() == "attribute"
                    && p.child_by_field_name("object") == Some(receiver)
                    && node_field(*p, "attribute", src) == Some("_replace")
            })?;
            let replace = attribute.parent().filter(|p| {
                p.kind() == "call" && p.child_by_field_name("function") == Some(attribute)
            })?;
            let (written, replaced) = read_call(replace, src)?;
            if replaced.positional > 0 || may_fail(replace, src) {
                return None;
            }
            let (_, arguments) = read_call(call, src)?;
            Some((written, (arguments, replaced.keywords)))
        })
        .collect()
}

/// The places that read the name which `assignment` gives `value`, if that is
/// a local of a function which nothing else there may bind. Empty otherwise.
fn local_reads<'t>(assignment: Node<'t>, value: Node<'t>, src: &str) -> Vec<Node<'t>> {
    let plain = assignment.child_by_field_name("right") == Some(value)
        && assignment
            .parent()
            .is_some_and(|p| p.kind() == "expression_statement");
    let left = assignment
        .child_by_field_name("left")
        .filter(|l| plain && l.kind() == "identifier");
    let function = std::iter::successors(assignment.parent(), |n| n.parent())
        .find(|n| matches!(n.kind(), "function_definition" | "class_definition"));
    let (Some(left), Some(function)) = (left, function) else {
        return Vec::new();
    };
    if function.kind() != "function_definition" {
        return Vec::new();
    }
    let name = text(left, src);
    let mut reads = Vec::new();
    let mut nodes = vec![function];
    while let Some(node) = nodes.pop() {
        nodes.extend(children(node));
        if node.kind() != "identifier" || node == left || text(node, src) != name {
            continue;
        }
        let Some(parent) = node.parent() else {
            return Vec::new();
        };
        let is = |field: &str| parent.child_by_field_name(field) == Some(node);
        // `o.p` is not the local.
        if parent.kind() == "attribute" && is("attribute") {
            continue;
        }
        let read = match parent.kind() {
            "assignment" => is("right"),
            "assert_statement" | "expression_statement" => true,
            "if_statement" | "while_statement" => is("condition"),
            _ => matches!(role(node), Role::Read | Role::Call(_)),
        };
        if !read {
            return Vec::new();
        }
        reads.push(node);
    }
    reads
}

/// The assignment that unpacks the result of `call`, and into how many
/// targets; `None` if there is none, or one of them is starred.
fn unpacking<'a>(call: Node, src: &'a str) -> Option<(&'a str, usize)> {
    let mut value = call;
    let mut statement = value.parent()?;
    while statement.kind() == "parenthesized_expression" {
        value = statement;
        statement = value.parent()?;
    }
    if statement.kind() != "assignment" || statement.child_by_field_name("right") != Some(value) {
        return None;
    }
    let mut left = statement.child_by_field_name("left")?;
    let targets = loop {
        let targets = children(left);
        let mut c = left.walk();
        match (left.kind(), targets.as_slice()) {
            // `(x) = ..` only has parentheses around its target.
            ("tuple_pattern", [only]) if !left.children(&mut c).any(|n| n.kind() == ",") => {
                left = *only;
            }
            ("pattern_list" | "tuple_pattern" | "list_pattern", _) => break targets,
            _ => return None,
        }
    };
    let starred = targets.iter().any(|t| t.kind() == "list_splat_pattern");
    (!starred).then_some((text(statement, src)?, targets.len()))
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

/// The one thing that binds a name in a file, a statement of the module.
#[derive(Clone, Copy)]
enum Binding<'t> {
    /// This `class_definition`, decorated or not.
    Class(Node<'t>),
    /// This undecorated `function_definition`.
    Function(Node<'t>),
    /// `name = value`, with the node of `value`.
    Value(Node<'t>),
    /// `from M import name`, with the node of `M`.
    From(Node<'t>),
    /// `import name`, with the node of `name` as a `dotted_name`.
    Module(Node<'t>),
}

enum Role<'t> {
    /// It binds nothing.
    Read,
    /// It is the function of this call.
    Call(Node<'t>),
    /// It is the attribute in this call `x.name(..)`.
    Member(Node<'t>),
    Binds(Binding<'t>),
    /// It binds the name some other way, or may.
    Unsure,
}

struct Names<'t> {
    binding: Option<Binding<'t>>,
    calls: Vec<Node<'t>>,
    /// The calls `x.name(..)`.
    members: Vec<Node<'t>>,
}

/// What binds `name` in a file, and the calls of it. `None` when that is
/// unsure: bound twice or in another way, renamed by an import, or the file has
/// a star import.
fn scan<'t>(tree: &'t Tree, src: &str, name: &str) -> Option<Names<'t>> {
    let mut unsure = false;
    let mut out = Names {
        binding: None,
        calls: Vec::new(),
        members: Vec::new(),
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
        "attribute" if is("object") => true,
        "attribute" => {
            let user = parent.parent();
            let has =
                |field: &str| user.is_some_and(|u| u.child_by_field_name(field) == Some(parent));
            if let Some(call) = user.filter(|u| u.kind() == "call" && has("function")) {
                return Role::Member(call);
            }
            // Neither `m.P = ..` nor the alias `Q = m.P`.
            !is_target(parent) && !has("right")
        }
        "type" | "generic_type" | "union_type" => is_annotation(parent),
        "class_definition" if is("name") && at_top(parent) => {
            return Role::Binds(Binding::Class(parent));
        }
        "function_definition"
            if is("name") && parent.parent().is_some_and(|p| p.kind() == "module") =>
        {
            return Role::Binds(Binding::Function(parent));
        }
        "assignment"
            if is("left")
                && parent.child_by_field_name("type").is_none()
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == "expression_statement" && at_top(p)) =>
        {
            return match parent.child_by_field_name("right") {
                Some(value) => Role::Binds(Binding::Value(value)),
                None => Role::Unsure,
            };
        }
        "dotted_name" => return dotted_role(parent),
        _ => false,
    };
    match read {
        true => Role::Read,
        false => Role::Unsure,
    }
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
        // `case P.x:`, but `case P:` binds it.
        "case_pattern" if !single => Role::Read,
        // Also every import with `as`.
        _ => Role::Unsure,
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

/// The named tuple `name` that a file defines; `None` when its fields are not
/// known for sure.
fn read_tuple<'a>(tree: &Tree, src: &'a str, name: &str) -> Option<Tuple<'a>> {
    let file = File { tree, src };
    let (fields, is_class) = match scan(tree, src, name)?.binding? {
        Binding::Value(value) => (file.factory(value)?, false),
        Binding::Class(class) => (file.class(class)?, true),
        _ => return None,
    };
    Some(Tuple { fields, is_class })
}

/// One version of the file of a named tuple.
struct File<'t, 'a> {
    tree: &'t Tree,
    src: &'a str,
}

impl<'a> File<'_, 'a> {
    /// Whether `node` is `name` or `module.name` of the standard library.
    fn is_std(&self, node: Node, module: &str, name: &str) -> bool {
        let binding = |of: &str| scan(self.tree, self.src, of).and_then(|names| names.binding);
        match node.kind() {
            "identifier" => {
                text(node, self.src) == Some(name)
                    && matches!(binding(name), Some(Binding::From(m)) if text(m, self.src) == Some(module))
            }
            "attribute" => {
                node_field(node, "object", self.src) == Some(module)
                    && node_field(node, "attribute", self.src) == Some(name)
                    && matches!(binding(module), Some(Binding::Module(_)))
            }
            _ => false,
        }
    }

    /// The fields of `namedtuple("P", ..)`.
    fn factory(&self, call: Node) -> Option<Vec<(&'a str, bool)>> {
        if call.kind() != "call" {
            return None;
        }
        let arguments = call
            .child_by_field_name("arguments")
            .filter(|a| a.kind() == "argument_list")?;
        let arguments = children(arguments);
        // A keyword or splat is neither a string nor a list.
        let [title, list] = arguments.as_slice() else {
            return None;
        };
        let title = plain_string(*title, self.src)?;
        let names: Vec<&str> = match list.kind() {
            "string" => plain_string(*list, self.src)?
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|name| !name.is_empty())
                .collect(),
            "list" | "tuple" => children(*list)
                .into_iter()
                .map(|item| plain_string(item, self.src))
                .collect::<Option<_>>()?,
            _ => return None,
        };
        let distinct: BTreeSet<&str> = names.iter().copied().collect();
        let valid = is_name(title)
            && distinct.len() == names.len()
            && names.iter().all(|n| is_name(n) && !n.starts_with('_'))
            && self.is_std(
                call.child_by_field_name("function")?,
                "collections",
                "namedtuple",
            );
        valid.then(|| names.into_iter().map(|name| (name, true)).collect())
    }

    /// The fields of a `class P(NamedTuple)`.
    fn class(&self, class: Node) -> Option<Vec<(&'a str, bool)>> {
        let src = self.src;
        let bases = children(class.child_by_field_name("superclasses")?);
        let [base] = bases.as_slice() else {
            return None;
        };
        if class.child_by_field_name("type_parameters").is_some()
            || class.parent()?.kind() == "decorated_definition"
            || !self.is_std(*base, "typing", "NamedTuple")
        {
            return None;
        }
        let mut fields: Vec<(&str, bool)> = Vec::new();
        let mut bound = Vec::new();
        for statement in children(class.child_by_field_name("body")?) {
            let def = match statement.kind() {
                "decorated_definition" => statement.child_by_field_name("definition")?,
                _ => statement,
            };
            match def.kind() {
                "pass_statement" => continue,
                "function_definition" => {
                    bound.push(node_field(def, "name", src)?);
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
            bound.push(name);
            let right = only.child_by_field_name("right");
            // `a = b = 1` binds `b` too.
            if right.is_some_and(|r| r.kind().ends_with("assignment")) {
                return None;
            }
            let Some(annotation) = only.child_by_field_name("type") else {
                continue;
            };
            let required = right.is_none();
            // Python refuses a required field after an optional one.
            if name.starts_with('_')
                || mentions(text(annotation, src)?, "ClassVar")
                || required && fields.last().is_some_and(|last| !last.1)
            {
                return None;
            }
            fields.push((name, required));
        }
        let once = |name: &str| bound.iter().filter(|b| **b == name).count() == 1;
        let plain = !["__new__", "__init__", "__iter__"]
            .iter()
            .any(|method| bound.contains(method));
        (plain && fields.iter().all(|f| once(f.0))).then_some(fields)
    }
}

/// The value of a string literal without a prefix or escapes.
fn plain_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let written = text(node, src).filter(|_| node.kind() == "string")?;
    let quote = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| written.starts_with(q))?;
    let value = written.strip_prefix(quote)?.strip_suffix(quote)?;
    (!value.contains('\\')).then_some(value)
}

/// Whether `name` is an ASCII identifier and no keyword.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
        && !KEYWORDS.contains(&name)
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
    use super::super::{analyze, reparsed};
    use super::*;

    const FACTORY: &str =
        "from collections import namedtuple\n\nP = namedtuple(\"P\", [\"x\"])\nN = 1\n";
    const CLASS: &str = "from typing import NamedTuple\n\n\nclass P(NamedTuple):\n    x: int\n\n    def m(self):\n        return 1\n\n\ndef load():\n    return P(1)\n";
    const CALL: &str = "from a import P\n\nO = P(1)\n";
    const UNPACK: &str = "from a import load\n\n(x,) = load()\n";

    /// How many findings there are when ours changes `a.py` from `base` to
    /// `ours` and theirs adds `b.py`, and the most source bytes parsed again at
    /// once: 0 if no tree was asked for, as none is kept.
    fn run_without_trees(base: &str, ours: &str, caller: &str) -> (usize, usize) {
        let files = [
            ("a.py", [base, ours, base, ours]),
            ("b.py", ["", "", caller, caller]),
        ]
        .map(|(path, src)| {
            let mut f = analyze(Language::Python, Some(path), src).unwrap();
            f.trees = Default::default();
            f.reparse = true;
            f
        });
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak)
    }

    #[test]
    fn no_tree_is_read_without_both_kinds_of_change() {
        let field = FACTORY.replace("[\"x\"]", "[\"x\", \"y\"]");
        let member = CLASS.replace("x: int\n", "x: int\n    y: int = 0\n");
        for (name, base, ours, caller) in [
            ("nothing", FACTORY, FACTORY.to_string(), CALL),
            (
                "comment",
                FACTORY,
                FACTORY.replace("P =", "# One.\nP ="),
                CALL,
            ),
            (
                "other constant",
                FACTORY,
                FACTORY.replace("N = 1", "N = 2"),
                CALL,
            ),
            ("no caller", FACTORY, field.clone(), ""),
            ("P is not named", FACTORY, field.clone(), "O = 1\n"),
            (
                "method edited",
                CLASS,
                CLASS.replace("return 1\n", "return 2\n"),
                UNPACK,
            ),
            (
                "method added",
                CLASS,
                CLASS.replace("def m", "def k(self):\n        pass\n\n    def m"),
                UNPACK,
            ),
            ("load is not named", CLASS, member.clone(), "O = 1\n"),
        ] {
            assert_eq!(run_without_trees(base, &ours, caller), (0, 0), "{name}");
        }
        // One tree at a time, and the count above does see a parse.
        for (base, ours, caller) in [
            (FACTORY, &field, CALL),
            (FACTORY, &field, "import a\n\nO = a.P(1)\n"),
            (CLASS, &member, UNPACK),
        ] {
            let peak = ours.len().max(caller.len());
            assert_eq!(run_without_trees(base, ours, caller), (1, peak), "{ours}");
        }
    }
}
