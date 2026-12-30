//! Part of check 1, [`FindingKind::BrokenReference`]: one side changes what a
//! Go function returns, and the other adds a use written for the old results
//! that is no plain assignment: `return Load()`, `g(Load())`, `Load()[0]`,
//! `x += Load()`, `for range Load()` or `Get() == nil`. Git merges this
//! cleanly, but the result does not compile. The arity check ([`super::arity`]) covers
//! `x, err := Load()` and `Load() + 1`.
//!
//! # What counts
//!
//! In one package (a directory and a package name) of the merge's files, the
//! function must be declared once in every version, with base's results on the
//! side that adds the use and the other side's in the merge. Reported, once
//! per file and function:
//!
//! - *`return Load()`* in a function or function literal with another number
//!   of results than `Load` has now. The nearest one around it counts.
//! - *A use as a value* when `Load` now returns nothing: an argument, one of
//!   several values in a list, `Load().N`, an element of a literal, the
//!   condition of an `if`, what a `for` ranges over, and the forms below.
//! - *A use as exactly one value* when `Load` now returns several: `Load()[0]`,
//!   `Load()[1:]`, `Load().N`, `x += Load()` (or another such operator) and
//!   `range Load()`. The message gives the line in the merge.
//! - *`range a.Load()`* in another package of the module, when `Load` returned
//!   one result and now returns several. The file must import exactly the path
//!   that the innermost `go.mod` in or above the package's directory gives it,
//!   be in the same module and not give the import's name to something else.
//!   The package must not be `main` or an external test package.
//! - *`Get() == nil`* and `!=`, in either order, when the only result was a
//!   pointer and is now a basic type, or a type that the merge's files declare
//!   as a struct or a basic type.
//!
//! # Doubt
//!
//! Nothing is reported when:
//!
//! - the call is where the file gives the name to something else, or the file
//!   has a dot import, or an import, type or type parameter of that name;
//! - the package declares the name again, or a file of the directory can't be
//!   read, or some builds leave out a file that matters;
//! - the new type of a `nil` comparison is anything else: `error`, an
//!   interface, map, slice, function or channel, `pkg.T`, an alias, a generic
//!   type, or a name that is not declared in the merge;
//! - such a use was broken before the merge: the side that changed the results
//!   still has one, or base or the other side has one that never compiled.
//!
//! Missed on purpose: methods, calls from other packages (`a.Load()`) but for
//! `range`, generic functions, one value among several (`return Load(), nil`) when `Load` still
//! returns something, `switch Get() { case nil: }`, and results whose number
//! still fits but whose types don't. When `Load` now returns several, also
//! `xs[Load()]`, the bounds of a slice, `Load().(T)`, `Load()()`, `if Load()`
//! and an element of a literal.
//!
//! # Cost
//!
//! A look at the text of the functions in changed Go files. Trees are read only
//! when one side changed the number of results, or a pointer to something else,
//! and the other side changed a file that has the function's name; then only
//! those of the files in that directory that have the names involved, each
//! distinct version once. For another package, only after such a change to an
//! exported function, when the other side changed a file elsewhere that has the
//! name, `range` and `import`; then the `go.mod` files are read from the
//! repository, and the trees of the files with the import path and the name.

use super::{
    arity::{go_param_list, ParamRole},
    count, go_dir, mentions, node_field, strip_dup_suffix, walk, FileAnalysis, Finding,
    FindingKind, GoUses, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// Names that are never looked at: Go's special ones, and the predeclared
/// ones, which still mean something without a declaration.
const SKIPPED: &str = "_ init main any append bool byte cap clear close comparable complex \
    complex128 complex64 copy delete error false float32 float64 imag int int16 int32 int64 int8 \
    iota len make max min new nil panic print println real recover rune string true uint uint16 \
    uint32 uint64 uint8 uintptr";

/// The predeclared types that have no `nil`.
const BASIC: &str = "bool byte complex128 complex64 float32 float64 int int16 int32 int64 int8 \
    rune string uint uint16 uint32 uint64 uint8 uintptr";

/// A function whose results `side` seems to have changed.
struct Candidate<'a> {
    name: &'a str,
    side: MergeSide,
    /// The text of the new results.
    results: &'a str,
    /// Whether another package may have got a use.
    imported: bool,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut dirs: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
    let go: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang == Language::Go).collect();
    for &f in &go {
        if let Some(path) = f.path {
            dirs.entry(go_dir(path)).or_default().push(f);
        }
    }
    for (dir, files) in dirs {
        if skipped_dir(dir) {
            continue;
        }
        let candidates = candidates(&files, &go);
        // A file that can't be read may declare anything.
        if candidates.is_empty() || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        // The functions, and the names in their new results: a file that
        // declares one of those types need not have the function's name.
        let functions: BTreeSet<&str> = candidates.iter().map(|c| c.name).collect();
        let mut names = functions.clone();
        for c in &candidates {
            let words = c.results.split(|c: char| !c.is_alphanumeric() && c != '_');
            names.extend(words.filter(|w| !w.is_empty() && !listed(SKIPPED, w)));
        }
        let facts: Option<Vec<Versions>> =
            files.iter().map(|f| read(f, &names, &functions)).collect();
        let Some(facts) = facts else { continue };
        let package = Package {
            files: &files,
            facts: &facts,
        };
        for c in &candidates {
            // `None` means something is unclear: report nothing.
            let _ = package.judge(c, opaque, out);
            if c.imported {
                let _ = package.judge_importers(c, &go, opaque, repo, out);
            }
        }
    }
}

/// Whether `name` is one of the space-separated `list`.
fn listed(list: &str, name: &str) -> bool {
    list.split(' ').any(|s| s == name)
}

// ------------------------------------------------------------ Candidates

/// The functions of one directory whose results one side changed in a way
/// that can break a use, when the other side changed a file that has the
/// name: one of the directory, or one of `all` that may import it. Goes by the
/// text alone and reads no tree.
fn candidates<'f>(files: &[&'f FileAnalysis], all: &[&FileAnalysis]) -> Vec<Candidate<'f>> {
    let mut found: BTreeMap<(&str, MergeSide), (&str, bool)> = BTreeMap::new();
    let mut base = None;
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        if files.iter().all(|f| f.src[x] == f.src[BASE])
            || all.iter().all(|f| f.src[y] == f.src[BASE])
        {
            continue;
        }
        let base = base.get_or_insert_with(|| all_results(files, BASE));
        let user = all_results(files, y);
        for (name, (new, now)) in all_results(files, x) {
            let Some(&(old, was)) = base.get(name) else {
                continue;
            };
            let pointer = was == 1 && now == 1 && old.contains('*') && !new.contains('*');
            let defined = |v: usize| files.iter().map(|f| count(&f.defs[v], name)).sum::<usize>();
            if !((was != now || pointer)
                && !listed(SKIPPED, name)
                && user.get(name) == Some(&(old, was))
                && (0..4).all(|v| defined(v) == 1))
            {
                continue;
            }
            let used = |f: &&FileAnalysis| {
                f.src[y] != f.src[BASE] && mentions(f.src[y], name) && mentions(f.src[MERGED], name)
            };
            let imported = was == 1
                && now > 1
                && exported(name)
                && all.iter().any(|f| {
                    let text = f.src[y];
                    used(f) && mentions(text, "range") && mentions(text, "import")
                });
            if imported || files.iter().any(used) {
                found.insert((name, side), (new, imported));
            }
        }
    }
    found
        .into_iter()
        .map(|((name, side), (results, imported))| Candidate {
            name,
            side,
            results,
            imported,
        })
        .collect()
}

/// [`result_text`] of each function in version `v` of the directory.
fn all_results<'f>(files: &[&'f FileAnalysis], v: usize) -> HashMap<&'f str, (&'f str, usize)> {
    let functions = files.iter().flat_map(|f| {
        let entities = f.entities[v].iter();
        entities.filter_map(|e| {
            if e.kind != EntityKind::Function {
                return None;
            }
            let name = strip_dup_suffix(&e.name);
            let text = f.src[v].get(e.span.clone())?;
            Some((name, result_text(text, name)?))
        })
    });
    functions.collect()
}

/// The results in the text of the function `name`, and how many there are.
/// `None` for a generic function, or if the text can't be told. Only a guess,
/// as it doesn't know about comments: the trees decide.
fn result_text<'a>(text: &'a str, name: &str) -> Option<(&'a str, usize)> {
    // A doc comment may come first.
    let rest = text.match_indices("func ").find_map(|(i, func)| {
        let starts_line = i == 0 || text.get(..i)?.ends_with('\n');
        let rest = text.get(i + func.len()..)?.trim_start();
        let rest = rest.strip_prefix(name)?.trim_start();
        (starts_line && rest.starts_with('(')).then_some(rest)
    })?;
    let rest = balanced(rest)?.1.trim_start_matches([' ', '\t']);
    if rest.starts_with('(') {
        let list = balanced(rest)?.0.trim();
        let list = list.strip_suffix(',').unwrap_or(list);
        let mut depth = 0usize;
        let mut commas = 0;
        for c in list.chars() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => commas += 1,
                _ => {}
            }
        }
        return Some((list, if list.is_empty() { 0 } else { commas + 1 }));
    }
    let ty = rest.split(['{', '\n']).next().unwrap_or(rest).trim();
    Some((ty, usize::from(!ty.is_empty())))
}

/// What is in the parentheses that `text` starts with, and what follows them.
fn balanced(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some((text.get(1..i)?, text.get(i + 1..)?));
                }
            }
            _ => {}
        }
    }
    None
}

// --------------------------------------------------------------- Package

/// The Go files of a directory, and what their versions say.
struct Package<'p, 'a> {
    files: &'p [&'p FileAnalysis<'a>],
    facts: &'p [Versions<'a>],
}

impl<'a> Package<'_, 'a> {
    /// What version `v` of file `i` says, if it is in package `package`.
    fn at(&self, i: usize, v: usize, package: &str) -> Option<&Facts<'a>> {
        let facts = self.facts.get(i)?[v].as_deref()?;
        (facts.package == package).then_some(facts)
    }

    /// The package of the function `name` in version `v`, and its results.
    /// `None` if they are unclear or some builds leave the function out.
    fn declared(&self, v: usize, name: &str) -> Option<(&'a str, &Results<'a>)> {
        let i = self
            .files
            .iter()
            .position(|f| count(&f.defs[v], name) > 0)?;
        if constrained(self.files.get(i)?) {
            return None;
        }
        let facts = self.facts.get(i)?[v].as_deref()?;
        Some((facts.package, facts.functions.get(name)?))
    }

    /// Report the uses that `c` breaks, once per file.
    fn judge(&self, c: &Candidate, opaque: &[&str], out: &mut Vec<Finding>) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let name = c.name;
        let (package, old) = self.declared(BASE, name)?;
        let (_, new) = self.declared(x, name)?;
        for (v, results) in [(BASE, old), (y, old), (x, new), (MERGED, new)] {
            if self.declared(v, name)? != (package, results) {
                return None;
            }
        }
        let of = |v: usize| (0..self.files.len()).filter_map(move |i| self.at(i, v, package));
        let declared_again = of(MERGED).any(|f| {
            let bound = f.uses.bindings.get(name);
            bound.is_some_and(|all| all.iter().any(|b| b.range.start == 0))
        });
        if declared_again || opaque.iter().any(|t| in_package(t, package)) {
            return None;
        }
        let lost_nil = match (old.only, new.only) {
            (Some(old), Some(new)) => {
                old.pointer && !new.pointer && self.never_nil(new.text, package)
            }
            _ => false,
        };
        let broken = |u: &Use| match u.kind {
            UseKind::Return(n) => new.count == 0 || n != new.count,
            UseKind::Value { .. } => new.count == 0,
            UseKind::Single => new.count > 1,
            UseKind::Nil => lost_nil,
        };
        for f in of(x) {
            if f.uses_of(name)?.any(broken) {
                return None;
            }
        }
        let never_compiled = |u: &Use| match u.kind {
            UseKind::Return(n) => old.count == 0 || n != old.count,
            UseKind::Value { spreads } => old.count == 0 || (old.count > 1 && !spreads),
            UseKind::Single | UseKind::Nil => old.count != 1,
        };
        for f in of(BASE).chain(of(y)) {
            // A file that may mean something else by the name is judged below.
            if f.uses_of(name).is_some_and(|mut u| u.any(never_compiled)) {
                return None;
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            let (Some(merged), Some(user)) = (self.at(i, MERGED, package), self.at(i, y, package))
            else {
                continue;
            };
            let (Some(mut merged), Some(user)) = (merged.uses_of(name), user.uses_of(name)) else {
                continue;
            };
            let base: Vec<&Use> = match self.facts.get(i)?[BASE].as_deref() {
                Some(base) => match base.uses_of(name) {
                    Some(uses) => uses.collect(),
                    None => continue,
                },
                None => Vec::new(),
            };
            let user: Vec<&Use> = user.collect();
            let times = |all: &[&Use], u: &Use| {
                let same = |o: &&&Use| (o.within, &o.text) == (u.within, &u.text);
                all.iter().filter(same).count()
            };
            let added = merged.find(|u| broken(u) && times(&user, u) > times(&base, u));
            let Some(added) = added.filter(|_| !constrained(f)) else {
                continue;
            };
            let reported = out.iter().any(|o| {
                o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
            });
            if reported {
                continue;
            }
            let text = &added.text;
            let (now, use_) = match added.kind {
                UseKind::Nil => (
                    format!("`{}` instead of `{}`", new.only?.text, old.only?.text),
                    format!("`{text}`"),
                ),
                UseKind::Return(_) if new.count == 0 => (
                    "nothing".to_string(),
                    format!("`{text}`, which uses its result"),
                ),
                UseKind::Return(n) => (
                    results(new.count),
                    format!("`{text}` in a function with {}", results(n)),
                ),
                UseKind::Value { .. } => {
                    ("nothing".to_string(), format!("`{text}` used as a value"))
                }
                UseKind::Single => (results(new.count), one_value(f, added)),
            };
            out.push(finding(f, c, &now, &use_));
        }
        Some(())
    }

    /// Report `range a.Load()` in another package, once per file.
    fn judge_importers(
        &self,
        c: &Candidate,
        all: &[&FileAnalysis<'a>],
        opaque: &[&str],
        repo: Option<&dyn RepoFiles>,
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let name = c.name;
        let (package, old) = self.declared(BASE, name)?;
        let (_, new) = self.declared(x, name)?;
        for (v, results) in [(BASE, old), (y, old), (x, new), (MERGED, new)] {
            if self.declared(v, name)? != (package, results) {
                return None;
            }
        }
        let declaring = self
            .files
            .iter()
            .find(|f| count(&f.defs[MERGED], name) > 0)?
            .path?;
        if package == "main" || package.ends_with("_test") || declaring.ends_with("_test.go") {
            return None;
        }
        if old.count != 1 || new.count < 2 || opaque.iter().any(|t| in_package(t, package)) {
            return None;
        }
        // The side that changed the results must have no broken use at home.
        for f in (0..self.files.len()).filter_map(|i| self.at(i, x, package)) {
            let broken = |u: &Use| match u.kind {
                UseKind::Return(n) => n != new.count,
                UseKind::Single => true,
                UseKind::Value { .. } | UseKind::Nil => false,
            };
            if f.uses_of(name)?.any(broken) {
                return None;
            }
        }
        let dir = go_dir(declaring);
        let may_use = |text: &str| mentions(text, name) && mentions(text, "range");
        let users: Vec<&FileAnalysis> = all
            .iter()
            .copied()
            .filter(|f| {
                f.path.is_some_and(|p| !skipped_dir(go_dir(p))) && f.src.iter().any(|s| may_use(s))
            })
            .collect();
        let dirs = users.iter().filter_map(|f| Some(go_dir(f.path?)));
        let modules = modules(dirs.chain([dir]), opaque, repo);
        let (module, path) = import_path(dir, &modules)?;
        if opaque.iter().any(|t| t.contains(&path) && may_use(t)) {
            return None;
        }
        let mut found = Vec::new();
        for f in users {
            let at = go_dir(f.path?);
            if innermost(&modules, at).map(|m| m.0) != Some(module) {
                continue;
            }
            let mut uses: [Vec<Use>; 4] = Default::default();
            for v in [BASE, OURS, THEIRS, MERGED] {
                let src = f.src[v];
                if src.contains(&path) && may_use(src) {
                    if !f.tree_ok(v) {
                        return None;
                    }
                    uses[v] = imported_ranges(f, v, name, &path, package)?;
                }
            }
            if !uses[x].is_empty() {
                return None;
            }
            let times = |v: usize, u: &Use| {
                let same = |o: &&Use| (o.within, &o.text) == (u.within, &u.text);
                uses[v].iter().filter(same).count()
            };
            let added = uses[MERGED].iter().find(|u| times(y, u) > times(BASE, u));
            if let Some(added) = added.filter(|_| !constrained(f)) {
                found.push(finding(f, c, &results(new.count), &one_value(f, added)));
            }
        }
        for new in found {
            let reported = out.iter().any(|o| {
                o.kind != FindingKind::BothEdited && o.path == new.path && o.symbol == new.symbol
            });
            if !reported {
                out.push(new);
            }
        }
        Some(())
    }

    /// Whether the merged package surely can't compare a `ty` with `nil`.
    fn never_nil(&self, ty: &str, package: &str) -> bool {
        // How often any file defines the name, which needs no tree.
        let defined = |name: &str| -> usize {
            self.files
                .iter()
                .map(|f| count(&f.defs[MERGED], name))
                .sum()
        };
        let declared = |name: &str| {
            let all = self.files.iter().enumerate().flat_map(|(i, f)| {
                let types = self.at(i, MERGED, package).map(|f| f.types.as_slice());
                let named = types.unwrap_or_default().iter().filter(|t| t.0 == name);
                named.map(|t| (*f, t.1)).collect::<Vec<_>>()
            });
            all.collect::<Vec<_>>()
        };
        let basic =
            |name: &str| listed(BASIC, name) && defined(name) == 0 && declared(name).is_empty();
        if basic(ty) {
            return true;
        }
        match declared(ty).as_slice() {
            &[(f, underlying)] if defined(ty) <= 1 && !constrained(f) => match underlying {
                Underlying::Struct => true,
                Underlying::Named(name) => basic(name),
                Underlying::Other => false,
            },
            _ => false,
        }
    }
}

/// That the side of `c` changed the results to `now`, and the other added
/// `use_` to `f`.
fn finding(f: &FileAnalysis, c: &Candidate, now: &str, use_: &str) -> Finding {
    Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: c.name.to_string(),
        side: Some(c.side),
        message: format!(
            "{} changed `{}` to return {now}, but {} added {use_}",
            c.side.name(),
            c.name,
            c.side.other().name(),
        ),
    }
}

/// The text of a use that takes one value, and its line in the merge.
fn one_value(f: &FileAnalysis, u: &Use) -> String {
    let before = f.src[MERGED].bytes().take(u.at);
    let line = 1 + before.filter(|&b| b == b'\n').count();
    format!("`{}` on line {line}, which takes one value", u.text)
}

/// `1 result`, `2 results`.
fn results(n: usize) -> String {
    format!("{n} result{}", if n == 1 { "" } else { "s" })
}

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

/// Whether `./...` leaves the directory out, or it holds others' code.
fn skipped_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
}

/// Whether some builds leave the file out, in any version: by a build
/// constraint, or by its name (`x_linux.go`, `_x.go`).
fn constrained(f: &FileAnalysis) -> bool {
    let Some(path) = f.path else { return true };
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| listed(PLATFORMS, last))
        || f.src.iter().flat_map(|s| s.lines()).any(|l| {
            l.trim_start()
                .strip_prefix("//")
                .is_some_and(|l| l.starts_with("go:build") || l.trim_start().starts_with("+build"))
        })
}

// --------------------------------------------------------------- Modules

fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// The directory of a `go.mod`, and the module's path.
type Module = (String, String);

/// The modules in or above `from`. Empty if there is none, or it is unclear
/// which there are.
fn modules<'d>(
    from: impl Iterator<Item = &'d str>,
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
) -> Vec<Module> {
    let mut dirs: BTreeSet<&str> = BTreeSet::new();
    for mut at in from {
        while dirs.insert(at) && !at.is_empty() {
            at = go_dir(at);
        }
    }
    let paths: Vec<String> = dirs
        .iter()
        .map(|d| match *d {
            "" => "go.mod".to_string(),
            d => format!("{d}/go.mod"),
        })
        .collect();
    let read = repo.map(|r| r.read(&paths)).unwrap_or_default();
    let mut known = Vec::new();
    for (dir, text) in dirs.iter().zip(read) {
        let Some(text) = text else { continue };
        let Some(module) = module_line(&text) else {
            return Vec::new();
        };
        known.push((dir.to_string(), module.to_string()));
    }
    // A changed `go.mod` is only here, without its path. At the root it is the
    // common one; elsewhere no import path fits it.
    let changed: Vec<&str> = opaque.iter().filter_map(|t| module_line(t)).collect();
    match (known.is_empty(), changed.as_slice()) {
        (_, []) => known,
        (true, [module]) => vec![(String::new(), module.to_string())],
        _ => Vec::new(),
    }
}

/// The path in the `module` line of a `go.mod`, which must be the first line
/// that is not a comment.
fn module_line(text: &str) -> Option<&str> {
    let mut lines = text
        .lines()
        .filter_map(|l| Some(l.split("//").next()?.trim()));
    let rest = lines.find(|l| !l.is_empty())?.strip_prefix("module")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let path = rest.trim().trim_matches(['"', '`']);
    (!path.is_empty() && !path.contains(char::is_whitespace)).then_some(path)
}

/// `dir` relative to the directory `at`, if it is that or below it.
fn below<'d>(dir: &'d str, at: &str) -> Option<&'d str> {
    match at {
        "" => Some(dir),
        _ if dir == at => Some(""),
        _ => dir.strip_prefix(at)?.strip_prefix('/'),
    }
}

/// The module that holds `dir`: its directory and path.
fn innermost<'m>(modules: &'m [Module], dir: &str) -> Option<(&'m str, &'m str)> {
    modules
        .iter()
        .filter(|(at, _)| below(dir, at).is_some())
        .max_by_key(|(at, _)| at.len())
        .map(|(at, module)| (at.as_str(), module.as_str()))
}

/// The directory of the module that holds `dir`, and the import path of the
/// package in `dir`.
fn import_path<'m>(dir: &str, modules: &'m [Module]) -> Option<(&'m str, String)> {
    let (at, module) = innermost(modules, dir)?;
    let path = match below(dir, at)? {
        "" => module.to_string(),
        rest => format!("{module}/{rest}"),
    };
    Some((at, path))
}

/// The `range q.name()` of version `v` of a file, where `q` is its import of
/// `path`, whose package is `package`. `None` if the version can't be read.
fn imported_ranges<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    path: &str,
    package: &'a str,
) -> Option<Vec<Use<'a>>> {
    let src = f.src[v];
    let tree = f.tree(v)?;
    let text = |n: Node| src.get(n.byte_range());
    let uses = GoUses::new(&tree, src, "");
    let mut names: Vec<&str> = Vec::new();
    let mut type_parameters: HashSet<&str> = HashSet::new();
    let mut around: Vec<(usize, &str)> = Vec::new();
    let mut found = Vec::new();
    walk(&tree, |node| {
        while around.last().is_some_and(|f| f.0 <= node.start_byte()) {
            around.pop();
        }
        match node.kind() {
            "import_spec" => {
                let at = node_field(node, "path", src);
                if at.is_some_and(|p| p.trim_matches(['"', '`']) == path) {
                    match node.child_by_field_name("name") {
                        None => names.push(package),
                        Some(n) if n.kind() == "package_identifier" => names.extend(text(n)),
                        Some(_) => {}
                    }
                }
            }
            "function_declaration" | "method_declaration" => {
                let within = node_field(node, "name", src).unwrap_or_default();
                around.push((node.end_byte(), within));
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let declared = node.children_by_field_name("name", &mut c);
                type_parameters.extend(declared.filter_map(text));
            }
            "range_clause" => {
                let call = node.child_by_field_name("right").map(unwrapped);
                let function = call
                    .filter(|c| c.kind() == "call_expression")
                    .and_then(|c| c.child_by_field_name("function"))
                    .filter(|f| f.kind() == "selector_expression");
                let part = |field| function?.child_by_field_name(field);
                let (Some(call), Some(operand), Some(member)) =
                    (call, part("operand"), part("field"))
                else {
                    return;
                };
                let qualifier = text(operand).filter(|_| operand.kind() == "identifier");
                let Some((qualifier, whole)) = qualifier.zip(text(node)) else {
                    return;
                };
                let at = call.start_byte();
                let shadowed = uses
                    .bindings
                    .get(qualifier)
                    .is_some_and(|all| all.iter().any(|b| b.range.contains(&at)));
                let Some(name) = text(member).filter(|&m| m == name) else {
                    return;
                };
                if !names.contains(&qualifier) || type_parameters.contains(qualifier) || shadowed {
                    return;
                }
                found.push(Use {
                    name,
                    kind: UseKind::Single,
                    at,
                    within: around.last().map_or("", |f| f.1),
                    text: whole.split_whitespace().collect::<Vec<_>>().join(" "),
                });
            }
            _ => {}
        }
    });
    Some(found)
}

// ----------------------------------------------------------------- Files

/// The facts of a file's four versions; `None` for one whose text has none of
/// the wanted names.
type Versions<'a> = [Option<Rc<Facts<'a>>>; 4];

/// `None` if a version can't be read. Equal versions are read once.
fn read<'a>(
    f: &FileAnalysis<'a>,
    names: &BTreeSet<&str>,
    functions: &BTreeSet<&str>,
) -> Option<Versions<'a>> {
    let mut out: Versions = Default::default();
    for v in [BASE, OURS, THEIRS, MERGED] {
        let src = f.src[v];
        out[v] = if let Some(same) = (0..v).find(|&w| f.src[w] == src) {
            out[same].clone()
        } else if names.iter().any(|n| mentions(src, n)) {
            Some(Rc::new(Facts::read(f, v, functions)?))
        } else {
            None
        };
    }
    Some(out)
}

/// What a function returns.
#[derive(Debug, PartialEq)]
struct Results<'a> {
    count: usize,
    /// The type, if there is one result.
    only: Option<ResultType<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ResultType<'a> {
    text: &'a str,
    pointer: bool,
}

/// What a package-level type is declared as.
#[derive(Clone, Copy)]
enum Underlying<'a> {
    Struct,
    /// Another type's name.
    Named(&'a str),
    /// Anything else, an alias or a generic type.
    Other,
}

/// How a call's results are used.
#[derive(Clone, Copy)]
enum UseKind {
    /// All that a function with so many results returns.
    Return(usize),
    /// As a value; `spreads` if it may be several, as in `g(Load())`.
    Value { spreads: bool },
    /// Where Go takes exactly one value: `Load()[0]`, `Load()[1:]`, `Load().N`,
    /// `range Load()` or `x += Load()`. Each is also a `Value`, for when `Load` returns nothing.
    Single,
    /// Compared with `nil`.
    Nil,
}

/// A use of the results of `name(..)`.
struct Use<'a> {
    name: &'a str,
    kind: UseKind,
    /// Where the call starts.
    at: usize,
    /// The declared function it is in, empty at the top level.
    within: &'a str,
    /// The statement, comparison, call or expression around it, on one line.
    text: String,
}

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The uses of the results of the wanted functions.
    results: Vec<Use<'a>>,
    /// The wanted functions that the file declares, if their results are clear.
    functions: HashMap<&'a str, Results<'a>>,
    /// The package-level types.
    types: Vec<(&'a str, Underlying<'a>)>,
    type_identifiers: HashSet<&'a str>,
    type_parameters: HashSet<&'a str>,
    dot_import: bool,
}

/// A function around the current node: its end, its number of results and the
/// name of the declared function it is or is in.
type Enclosing<'a> = (usize, usize, &'a str);

impl<'a> Facts<'a> {
    /// `None` if the version can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize, functions: &BTreeSet<&str>) -> Option<Self> {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let text = |n: Node| src.get(n.byte_range());
        let root = children(tree.root_node());
        let clause = root.iter().find(|n| n.kind() == "package_clause")?;
        let mut facts = Self {
            package: text(*children(*clause).first()?)?,
            uses: GoUses::new(&tree, src, ""),
            results: Vec::new(),
            functions: HashMap::new(),
            types: Vec::new(),
            type_identifiers: HashSet::new(),
            type_parameters: HashSet::new(),
            dot_import: false,
        };
        for decl in root {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        if let Some(name) = node_field(spec, "name", src) {
                            facts.types.push((name, underlying(spec, src)));
                        }
                    }
                }
                "function_declaration" if decl.child_by_field_name("type_parameters").is_none() => {
                    let name = node_field(decl, "name", src).filter(|n| functions.contains(n));
                    if let (Some(name), Some(results)) = (name, results_of(decl, src)) {
                        facts.functions.insert(name, results);
                    }
                }
                _ => {}
            }
        }
        let mut unclear = false;
        let mut around: Vec<Enclosing> = Vec::new();
        walk(&tree, |node| {
            while around.last().is_some_and(|f| f.0 <= node.start_byte()) {
                around.pop();
            }
            let within = around.last().map_or("", |f| f.2);
            let mut add = |value: Node<'_>, kind: UseKind, whole: Option<Node<'_>>| {
                let call = unwrapped(value);
                let name = called(call, src).filter(|n| functions.contains(n));
                let Some((name, text)) = name.zip(text(whole.unwrap_or(call))) else {
                    return;
                };
                facts.results.push(Use {
                    name,
                    kind,
                    at: call.start_byte(),
                    within,
                    text: text.split_whitespace().collect::<Vec<_>>().join(" "),
                });
            };
            let value = UseKind::Value { spreads: false };
            match node.kind() {
                "function_declaration" | "method_declaration" | "func_literal" => {
                    let Some(results) = results_of(node, src) else {
                        unclear = true;
                        return;
                    };
                    let name = node_field(node, "name", src).unwrap_or(within);
                    around.push((node.end_byte(), results.count, name));
                }
                "return_statement" => {
                    let list = children(node).first().map(|n| children(*n));
                    if let (Some(&[one]), Some(f)) = (list.as_deref(), around.last()) {
                        add(one, UseKind::Return(f.1), Some(node));
                    }
                }
                "binary_expression" => {
                    let operator = node.child_by_field_name("operator");
                    if !operator.is_some_and(|o| matches!(o.kind(), "==" | "!=")) {
                        return;
                    }
                    let side = |field| node.child_by_field_name(field).map(unwrapped);
                    if let (Some(left), Some(right)) = (side("left"), side("right")) {
                        if right.kind() == "nil" {
                            add(left, UseKind::Nil, Some(node));
                        } else if left.kind() == "nil" {
                            add(right, UseKind::Nil, Some(node));
                        }
                    }
                }
                "argument_list" => {
                    let arguments = children(node);
                    let spreads = arguments.len() == 1;
                    for a in arguments {
                        add(a, UseKind::Value { spreads }, None);
                    }
                }
                "expression_list" => {
                    let values = children(node);
                    if values.len() > 1 {
                        for v in values {
                            add(v, value, None);
                        }
                    }
                }
                "literal_element" => {
                    for v in children(node) {
                        add(v, value, None);
                    }
                }
                "selector_expression" | "index_expression" | "slice_expression" => {
                    if let Some(v) = node.child_by_field_name("operand") {
                        add(v, value, None);
                        add(v, UseKind::Single, Some(node));
                    }
                }
                "assignment_statement" => {
                    let operator = node.child_by_field_name("operator");
                    if !operator.is_some_and(|o| o.kind() != "=") {
                        return;
                    }
                    let side = |field| node.child_by_field_name(field).map(children);
                    let (left, right) = (side("left"), side("right"));
                    if let (Some(&[_]), Some(&[v])) = (left.as_deref(), right.as_deref()) {
                        add(v, value, None);
                        add(v, UseKind::Single, Some(node));
                    }
                }
                "if_statement" | "range_clause" => {
                    let field = match node.kind() {
                        "if_statement" => "condition",
                        _ => "right",
                    };
                    if let Some(v) = node.child_by_field_name(field) {
                        add(v, value, None);
                        if field == "right" {
                            add(v, UseKind::Single, Some(node));
                        }
                    }
                }
                "type_identifier" => facts.type_identifiers.extend(text(node)),
                "type_parameter_declaration" => {
                    let mut c = node.walk();
                    let names = node.children_by_field_name("name", &mut c);
                    facts.type_parameters.extend(names.filter_map(text));
                }
                "import_spec" => {
                    let name = node.child_by_field_name("name");
                    facts.dot_import |= name.is_some_and(|n| n.kind() == "dot");
                }
                _ => {}
            }
        });
        (!unclear).then_some(facts)
    }

    /// The uses of the package's function `name`. `None` if the file may give
    /// the name, or `nil`, to something else.
    fn uses_of<'s>(&'s self, name: &'s str) -> Option<impl Iterator<Item = &'s Use<'a>>> {
        if self.dot_import
            || self.uses.imports.contains_key(name)
            || self.type_identifiers.contains(name)
            || self.type_parameters.contains(name)
            || self.uses.bindings.contains_key("nil")
        {
            return None;
        }
        let bound = self.uses.bindings.get(name).map_or(&[][..], Vec::as_slice);
        Some(
            self.results
                .iter()
                .filter(move |u| u.name == name && !bound.iter().any(|b| b.range.contains(&u.at))),
        )
    }
}

/// The plain name that `node` calls, if it is such a call.
fn called<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    (function.kind() == "identifier").then(|| src.get(function.byte_range()))?
}

/// The expression without the parentheses around it.
fn unwrapped(mut node: Node) -> Node {
    while node.kind() == "parenthesized_expression" {
        let &[inner] = children(node).as_slice() else {
            break;
        };
        node = inner;
    }
    node
}

/// What a function, method or function literal returns. `None` if unclear.
fn results_of<'a>(function: Node, src: &'a str) -> Option<Results<'a>> {
    let one = |ty: Node| {
        Some(ResultType {
            text: src.get(ty.byte_range())?,
            pointer: ty.kind() == "pointer_type",
        })
    };
    let (count, only) = match function.child_by_field_name("result") {
        None => (0, None),
        Some(list) if list.kind() == "parameter_list" => {
            let results = go_param_list(list);
            if results.iter().any(|r| r.role != ParamRole::Required) {
                return None;
            }
            let only = match results.as_slice() {
                [r] => Some(one(r.node.child_by_field_name("type")?)?),
                _ => None,
            };
            (results.len(), only)
        }
        Some(ty) => (1, Some(one(ty)?)),
    };
    Some(Results { count, only })
}

/// What a type spec declares its type as.
fn underlying<'a>(spec: Node, src: &'a str) -> Underlying<'a> {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return Underlying::Other;
    }
    let ty = spec.child_by_field_name("type");
    match ty.map(|t| (t.kind(), src.get(t.byte_range()))) {
        Some(("struct_type", _)) => Underlying::Struct,
        Some(("type_identifier", Some(name))) => Underlying::Named(name),
        _ => Underlying::Other,
    }
}

/// The named children, without comments.
fn children(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    node.named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["a/a.go", "a/b.go"])
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_change_of_results() {
        const ONE: &str = "package a\n\nfunc Load() int { return 1 }\n";
        const EDITED: &str = "package a\n\nfunc Load() int { return 2 }\n";
        const STRING: &str = "package a\n\nfunc Load() string { return \"\" }\n";
        const TWO: &str = "package a\n\nfunc Load() (int, error) { return 1, nil }\n";
        const MORE: &str = "package a\n\nfunc Load() int { return 1 }\n\nfunc More() {}\n";
        const POINTER: &str = "package a\n\nfunc Load() *int { return nil }\n";
        const USE: &str = "package a\n\nfunc use() int { return Load() }\n";
        const NIL: &str = "package a\n\nfunc use() bool { return Load() == nil }\n";
        const OTHER: &str = "package a\n\nfunc use() int { return 1 }\n";
        let ours = |base, ours| [base, ours, base, ours];
        let added = |text| ["", "", text, text];
        for (name, files, want) in [
            ("two results", [ours(ONE, TWO), added(USE)], (1, true)),
            ("no pointer", [ours(POINTER, ONE), added(NIL)], (1, true)),
            ("a body edit", [ours(ONE, EDITED), added(USE)], (0, false)),
            ("another type", [ours(ONE, STRING), added(USE)], (0, false)),
            ("a new function", [ours(ONE, MORE), added(USE)], (0, false)),
            ("no use", [ours(ONE, TWO), added(OTHER)], (0, false)),
        ] {
            assert_eq!(cost(&files), want, "{name}");
        }
    }

    #[test]
    fn results_are_read_from_the_text() {
        for (text, want) in [
            ("func Load() {}", Some(("", 0))),
            ("func Load()", Some(("", 0))),
            ("func Load() () {}", Some(("", 0))),
            ("func Load() int { return 1 }", Some(("int", 1))),
            ("func Load(f func(int) (a, b int)) *K {", Some(("*K", 1))),
            ("func Load() (a, b int) {", Some(("a, b int", 2))),
            (
                "func Load() (\n\tint,\n\terror,\n) {",
                Some(("int,\n\terror", 2)),
            ),
            (
                "func Load() (func(int, int), error) {",
                Some(("func(int, int), error", 2)),
            ),
            ("func Load() map[K]V {", Some(("map[K]V", 1))),
            ("// func Load() is é.\nfunc Load() int {", Some(("int", 1))),
            ("func Load[T any]() T {", None),
            ("func Loader() int {", None),
            ("func Load(", None),
            ("", None),
        ] {
            assert_eq!(result_text(text, "Load"), want, "{text}");
        }
    }
}
