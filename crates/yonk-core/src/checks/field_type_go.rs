//! A Go operator between a struct field and a literal, after the other side
//! changed the field to another basic type: one side turns `N int` of `T` into
//! `N string`, and the other adds `t.N + 1`. Git merges this cleanly, but the
//! result does not compile.
//!
//! # What counts
//!
//! The types fall into three classes: numbers, `string` and `bool`. In one
//! package (a directory and a package name) of the merge's files, the field
//! must be of one class in base and on the side that adds the use, and of
//! another on the other side and in the merge. Its type is a basic one, or a
//! type that the package declares in the merge's files and that leads to a
//! basic one (`type ID string`).
//!
//! A use is a binary expression of any operator whose operands are `t.N` and a
//! literal of the old class, or the assignment of such a literal to it
//! (`t.N = 1`), each with or without parentheses. `t` must be a parameter,
//! receiver, named result or local variable whose type `T` or `*T` is written
//! where it is declared.
//!
//! Two more uses count in the package itself:
//!
//! - The field of a call's result in such a binary expression, `Get().N + 1`.
//!   `Get` must be a function without type parameters that the package declares
//!   once in the merge's files, on the side that adds the use and in the merge,
//!   with the struct itself as its only result.
//! - `var n int = t.N` (or `= Get().N`) of one name, when the written type is
//!   basic and exactly the one the field is written with on that side.
//!
//! The side that changed the field must have no such use left, or it was broken
//! before the merge.
//!
//! # Other packages
//!
//! A use where `t` is written as an `a.T` or `*a.T` counts too. The file must
//! import exactly the path that the innermost `go.mod` in or above the
//! package's directory gives it, and be in the same module. `a` is the
//! import's alias or the package's own name.
//!
//! Such uses are not reported at all if the package is `main` or an external
//! test package, a `_test.go` file declares the struct, or a file that may have
//! such a use can't be read. If the side that changed the field still has one,
//! nothing is reported for the field, in its own package either.
//!
//! # Missed on purpose
//!
//! - A change between two number types: an untyped constant may still fit. A
//!   `var n int = t.N` that no longer does is missed too.
//! - Fields of a value of unknown type: a package-level variable, `a.b.N`, and
//!   the result of a method, of another package's function (`b.Get().N`), of a
//!   function that returns `*T`, or of one that a `_test.go` file or a file
//!   with build constraints declares.
//! - A `var` with a named type or an alias (`var n ID = t.N`, `byte` for a
//!   `uint8`), without a type or of several names, `n := t.N`, and both uses of
//!   a call's result and of a `var` in other packages.
//! - Any other operand or assigned value (a variable, a constant, a call,
//!   `-1`), `t.N += 1`, assignments of several values (`t.N, x = 1, 2`),
//!   arguments and the cases of a `switch`.
//! - A field whose written type stayed the same while the declaration of that
//!   type changed, and a named type that leads to a basic one through a file
//!   that has neither its name nor the struct's.
//! - Generic structs, structs in a one-line `type (...)` group, embedded
//!   fields, and types that the package declares twice.
//! - Files with build constraints, and packages with files that can't be read.
//! - From other packages: dot imports, files that use cgo, another module,
//!   importers that the merge did not change, and any import when no `go.mod`
//!   is known or it is unclear which one counts.
//!
//! # Cost
//!
//! A look at the text of the types in changed Go files. Trees are read only
//! when one side seems to have changed a field's class and the other side
//! changed a file that has the names of the field and its struct, in the
//! directory or with the package's import path, or of the field and a function
//! of the directory that seems to return the struct; then only those of the
//! directory's files that have the name of the struct, of a type of the field
//! or of such a function, and those of the files with the import path and both
//! names, each distinct version once. The `go.mod` files are read from the
//! repository at most once, after such a change to an exported field of an
//! exported struct.

use super::{
    count, fields::go_struct_members, go_dir, mentions, node_field, strip_dup_suffix, walk,
    FileAnalysis, Finding, FindingKind, GoUses, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// What a literal can be mixed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Number,
    Text,
    Bool,
}

/// The class of a predeclared type.
fn basic(name: &str) -> Option<Class> {
    match name {
        "int" | "int8" | "int16" | "int32" | "int64" | "uint" | "uint8" | "uint16" | "uint32"
        | "uint64" | "uintptr" | "byte" | "rune" | "float32" | "float64" | "complex64"
        | "complex128" => Some(Class::Number),
        "string" => Some(Class::Text),
        "bool" => Some(Class::Bool),
        _ => None,
    }
}

/// A field that `side` seems to have changed to another class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate<'a> {
    /// The struct.
    ty: &'a str,
    name: &'a str,
    side: MergeSide,
}

impl Candidate<'_> {
    /// Whether other packages see the field.
    fn exported(&self) -> bool {
        exported(self.ty) && exported(self.name)
    }
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let mut dirs: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
    let mut all: Vec<&FileAnalysis> = Vec::new();
    for f in files.iter().filter(|f| f.lang == Language::Go) {
        if let Some(path) = f.path {
            dirs.entry(go_dir(path)).or_default().push(f);
            all.push(f);
        }
    }
    let known = OnceCell::new();
    let known = || known.get_or_init(|| modules(&all, opaque, repo)).as_slice();
    for (dir, files) in dirs {
        if skipped_dir(dir) {
            continue;
        }
        let import = OnceCell::new();
        let import = || import.get_or_init(|| import_path(dir, known())).as_ref();
        // Whether side `y` changed a file that may use the field `name` of the
        // package's `ty` through an import.
        let elsewhere = |ty: &str, name: &str, y: usize| {
            exported(ty)
                && exported(name)
                && import().is_some_and(|(_, path)| {
                    let may_use = |text: &str| may_use(text, path, ty, name);
                    all.iter().any(|f| {
                        f.src[y] != f.src[BASE] && may_use(f.src[y]) && may_use(f.src[MERGED])
                    })
                })
        };
        let mut wanted = Wanted::default();
        let candidates = candidates(&files, &elsewhere, &mut wanted);
        // A file that can't be read may declare anything.
        if candidates.is_empty() || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let facts: Option<Vec<Versions>> = files.iter().map(|f| read(f, &wanted)).collect();
        let Some(facts) = facts else { continue };
        let package = Package {
            files: &files,
            facts: &facts,
        };
        // Only an exported field needs the `go.mod` files.
        let visible = candidates.iter().any(|c| c.exported());
        let others = visible.then(import).flatten().map(|(module, path)| Others {
            files: &all,
            facts: all.iter().map(|_| OnceCell::new()).collect(),
            wanted: &wanted,
            modules: known(),
            dir,
            module,
            path,
        });
        for c in &candidates {
            for name in package.declaring(c.ty, c.side.version()) {
                // `None` means something is unclear: report nothing.
                let _ = package.judge(c, name, others.as_ref(), opaque, out);
            }
        }
    }
}

/// The names to read the files for.
#[derive(Default)]
struct Wanted<'a> {
    /// The structs, and the named types of their fields.
    types: BTreeSet<&'a str>,
    fields: BTreeSet<&'a str>,
    /// The functions that seem to return one of the structs.
    functions: BTreeSet<&'a str>,
}

/// The fields of one directory that a side changed, when the other side
/// changed a file that has the names, in the directory or, as `elsewhere` tells
/// for the struct, the field and that side's version, in another one. Reads no
/// tree: the types are the text's.
fn candidates<'f>(
    files: &[&'f FileAnalysis],
    elsewhere: &dyn Fn(&str, &str, usize) -> bool,
    wanted: &mut Wanted<'f>,
) -> BTreeSet<Candidate<'f>> {
    let mut found = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let mut fields: [BTreeMap<(&str, &str), BTreeSet<&str>>; 2] = Default::default();
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            for (all, v) in fields.iter_mut().zip([BASE, x]) {
                written_fields(f, v, all);
            }
        }
        let [before, after] = &fields;
        let known = |ty: &str| {
            basic(ty).is_some()
                || files
                    .iter()
                    .any(|f| f.defs.iter().any(|d| count(d, ty) > 0))
        };
        for (&(ty, name), old) in before {
            let Some(new) = after.get(&(ty, name)) else {
                continue;
            };
            let changed = old.iter().any(|&old| {
                new.iter().any(|&new| {
                    let same = old == new || (basic(old).is_some() && basic(old) == basic(new));
                    !same && known(old) && known(new)
                })
            });
            if !changed {
                continue;
            }
            let getters = getters_in_text(files, ty);
            let used = || {
                let may_use = |text: &str| {
                    mentions(text, name)
                        && (mentions(text, ty) || getters.iter().any(|get| mentions(text, get)))
                };
                files
                    .iter()
                    .any(|f| f.src[y] != f.src[BASE] && may_use(f.src[y]) && may_use(f.src[MERGED]))
            };
            if used() || elsewhere(ty, name, y) {
                found.insert(Candidate { ty, name, side });
                wanted.fields.insert(name);
                wanted.types.insert(ty);
                let types = old.iter().chain(new);
                wanted.types.extend(types.filter(|t| basic(t).is_none()));
                wanted.functions.extend(getters);
            }
        }
    }
    found
}

/// The functions whose text in the merge has the name of the struct `ty` where
/// a result is written. It may name too many: the trees decide.
fn getters_in_text<'f>(files: &[&'f FileAnalysis], ty: &str) -> BTreeSet<&'f str> {
    let mut found = BTreeSet::new();
    for f in files {
        let functions = f.entities[MERGED]
            .iter()
            .filter(|e| e.kind == EntityKind::Function);
        for e in functions {
            let text = f.src[MERGED].get(e.span.clone()).unwrap_or_default();
            let returns = text
                .split(['{', '\n'])
                .filter_map(|piece| piece.split_once(')'))
                .any(|(_, result)| mentions(result, ty));
            if returns {
                found.insert(strip_dup_suffix(&e.name));
            }
        }
    }
    found
}

/// Add the fields that the text of the types in version `v` seems to declare
/// with a plain type, by struct and name.
fn written_fields<'f>(
    f: &'f FileAnalysis,
    v: usize,
    out: &mut BTreeMap<(&'f str, &'f str), BTreeSet<&'f str>>,
) {
    let src = f.src[v];
    for e in f.entities[v].iter().filter(|e| e.kind == EntityKind::Type) {
        // `T`, or `T.N` for a member split from it; not `T }` or `type (`.
        let full = strip_dup_suffix(&e.name);
        let ty = full.split('.').next().unwrap_or(full);
        if full.contains(' ') {
            continue;
        }
        let Some(text) = src.get(e.span.clone()) else {
            continue;
        };
        for piece in text.split(['\n', ';', '{', '}']) {
            let end = ["//", "/*", "`", "\""]
                .iter()
                .filter_map(|m| piece.find(m))
                .min();
            let piece = end
                .map_or(piece, |end| piece.get(..end).unwrap_or(piece))
                .trim();
            let Some((names, kind)) = piece.rsplit_once([' ', '\t']) else {
                continue;
            };
            let names: Vec<&str> = names.split(',').map(str::trim).collect();
            if !is_name(kind) || !names.iter().all(|n| is_name(n)) {
                continue;
            }
            for name in names {
                out.entry((ty, name)).or_default().insert(kind);
            }
        }
    }
}

/// Whether the text is one identifier.
fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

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

    /// The names of the directory's packages that declare the type `ty` in
    /// version `v`.
    fn declaring(&self, ty: &str, v: usize) -> BTreeSet<&'a str> {
        let facts = self.facts.iter().filter_map(|all| all[v].as_deref());
        facts
            .filter(|f| f.types.contains_key(ty))
            .map(|f| f.package)
            .collect()
    }

    /// Report the uses that `c` breaks, in the package and through an import
    /// of it, once per file.
    fn judge(
        &self,
        c: &Candidate,
        package: &str,
        others: Option<&Others<'_, 'a>>,
        opaque: &[&str],
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let field = |v: usize| self.field(c, v, package);
        let ((old, before), (new, after)) = (field(BASE)?, field(x)?);
        let (class, written) = field(y)?;
        if old == new || class != old || field(MERGED)?.0 != new {
            return None;
        }
        if opaque.iter().any(|t| in_package(t, package)) {
            return None;
        }
        let getters = self.getters(c, y, package);
        let uses = |f: &Facts<'a>| f.field_uses(c, old, written, &getters);
        for i in 0..self.files.len() {
            // Broken before the merge.
            if let Some(f) = self.at(i, x, package) {
                if !uses(f)?.is_empty() {
                    return None;
                }
            }
        }
        let importers = others.and_then(|o| self.importers(c, old, package, o, opaque));
        let importers = importers.unwrap_or_default();
        // Broken before the merge, too.
        if importers.iter().any(|(_, uses)| !uses[x].is_empty()) {
            return None;
        }
        for (i, f) in self.files.iter().enumerate() {
            let (Some(merged), Some(user)) = (self.at(i, MERGED, package), self.at(i, y, package))
            else {
                continue;
            };
            let base = match self.facts.get(i)?[BASE].as_deref() {
                Some(base) => uses(base),
                None => Some(Vec::new()),
            };
            let (Some(merged), Some(user), Some(base)) = (uses(merged), uses(user), base) else {
                continue;
            };
            report(c, f, [before, after], [&base, &user, &merged], out);
        }
        for (f, [base, ours, theirs, merged]) in &importers {
            let user = if y == OURS { ours } else { theirs };
            // Without cgo, the build leaves the file out.
            if !uses_cgo(f) {
                report(c, f, [before, after], [base, user, merged], out);
            }
        }
        Some(())
    }

    /// The files that may use the field through an import of the package, which
    /// is named `package`, with the uses in each version. `None` if they are
    /// not all known, or no other package can use the field.
    fn importers<'o>(
        &self,
        c: &Candidate,
        class: Class,
        package: &str,
        others: &Others<'o, 'a>,
        opaque: &[&str],
    ) -> Option<Vec<Importer<'o, 'a>>> {
        // Other packages don't see what a `_test.go` file declares.
        let in_test = |(i, f): (usize, &&FileAnalysis)| {
            let declares = |v| {
                self.at(i, v, package)
                    .is_some_and(|facts| facts.types.contains_key(c.ty))
            };
            f.path.is_some_and(|p| p.ends_with("_test.go")) && (0..4).any(declares)
        };
        let path = others.path;
        if !c.exported()
            || package == "main"
            || package.ends_with("_test")
            || self.files.iter().enumerate().any(in_test)
            || opaque
                .iter()
                .any(|t| t.contains(path) && mentions(t, c.name))
        {
            return None;
        }
        let mut found = Vec::new();
        for (i, f) in others.files.iter().enumerate() {
            let dir = go_dir(f.path?);
            if !f.src.iter().any(|t| may_use(t, path, c.ty, c.name))
                || skipped_dir(dir)
                || innermost(others.modules, dir).map(|(at, _)| at) != Some(others.module)
            {
                continue;
            }
            // `None` if the file can't be read: it may have been broken before.
            let facts = others.read(i)?;
            let uses = [BASE, OURS, THEIRS, MERGED].map(|v| match facts[v].as_deref() {
                // The package itself, which `judge` looks at.
                Some(facts) if dir == others.dir && facts.package == package => Vec::new(),
                Some(facts) => facts.foreign_uses(c, class, path, package),
                None => Vec::new(),
            });
            found.push((*f, uses));
        }
        Some(found)
    }

    /// The class of the field in version `v`, and its type as written. `None`
    /// if it is unclear.
    fn field(&self, c: &Candidate, v: usize, package: &str) -> Option<(Class, &'a str)> {
        let Decl::Struct(fields) = self.declared(c.ty, v, package)? else {
            return None;
        };
        let written = (*fields.get(c.name)?)?;
        let mut ty = written;
        // A type can't lead to itself, but the text may say so.
        for _ in 0..8 {
            if let Some(class) = basic(ty) {
                return (!self.redeclared(ty)).then_some((class, written));
            }
            let Decl::Named(next) = self.declared(ty, v, package)? else {
                return None;
            };
            ty = next;
        }
        None
    }

    /// What the package declares as the type `ty` in version `v`. `None`
    /// unless it does so once, for every build.
    fn declared(&self, ty: &str, v: usize, package: &str) -> Option<&Decl<'a>> {
        let mut decls = self.files.iter().enumerate().flat_map(|(i, f)| {
            let facts = self.at(i, v, package);
            let decls = facts.and_then(|facts| facts.types.get(ty));
            decls.into_iter().flatten().map(move |d| (f, d))
        });
        match (decls.next(), decls.next()) {
            (Some((f, decl)), None) if !constrained(f) => Some(decl),
            _ => None,
        }
    }

    /// The functions that return the struct itself, in version `y` and in the
    /// merge, and that the package declares once, for every build.
    fn getters(&self, c: &Candidate, y: usize, package: &str) -> BTreeSet<&'a str> {
        let returning = |v: usize| {
            let mut declared: BTreeMap<&'a str, (usize, bool)> = BTreeMap::new();
            for (i, f) in self.files.iter().enumerate() {
                let Some(facts) = self.at(i, v, package) else {
                    continue;
                };
                for (&name, results) in &facts.functions {
                    let (times, fits) = declared.entry(name).or_default();
                    *times += results.len();
                    *fits = results.contains(&Some(c.ty))
                        && !constrained(f)
                        && !f.path.is_some_and(|p| p.ends_with("_test.go"));
                }
            }
            let once = declared.into_iter().filter(|(_, d)| *d == (1, true));
            once.map(|(name, _)| name).collect::<BTreeSet<_>>()
        };
        &returning(y) & &returning(MERGED)
    }

    /// Whether a file of the directory gives the name of a basic type to
    /// something else.
    fn redeclared(&self, basic: &str) -> bool {
        let defined = |f: &&FileAnalysis| f.defs.iter().any(|defs| count(defs, basic) > 0);
        let mut facts = self.facts.iter().flatten().flatten();
        self.files.iter().any(defined) || facts.any(|f| f.types.contains_key(basic))
    }
}

/// A file that may use a field through an import, and its uses per version.
type Importer<'o, 'a> = (&'o FileAnalysis<'a>, [Vec<String>; 4]);

/// What is needed to find a package's uses through an import.
struct Others<'o, 'a> {
    /// Every Go file of the merge.
    files: &'o [&'o FileAnalysis<'a>],
    /// What each of `files` says, once read; `None` inside if it can't be.
    facts: Vec<OnceCell<Option<Versions<'a>>>>,
    wanted: &'o Wanted<'o>,
    modules: &'o [Module],
    /// The package's directory, that of its module, and its import path.
    dir: &'o str,
    module: &'o str,
    path: &'o str,
}

impl<'a> Others<'_, 'a> {
    /// The facts of file `i`. `None` if a version can't be read.
    fn read(&self, i: usize) -> Option<&Versions<'a>> {
        let f = self.files.get(i)?;
        let facts = self.facts.get(i)?.get_or_init(|| {
            let readable = (0..4).all(|v| f.tree_ok(v));
            readable.then(|| read(f, self.wanted)).flatten()
        });
        facts.as_ref()
    }
}

/// Report the first use in `f` that the side which didn't make the change `c`
/// added, given the field's types before and after it, and the uses in base,
/// on that side and in the merge.
fn report(
    c: &Candidate,
    f: &FileAnalysis,
    [before, after]: [&str; 2],
    [base, user, merged]: [&[String]; 3],
    out: &mut Vec<Finding>,
) {
    let Candidate { ty, name, side } = *c;
    let times = |all: &[String], text: &String| all.iter().filter(|u| *u == text).count();
    let added = merged
        .iter()
        .find(|text| times(user, text) > times(base, text));
    let Some(text) = added.filter(|_| user.len() > base.len() && !constrained(f)) else {
        return;
    };
    let reported = out.iter().any(|o| {
        o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
    });
    if reported {
        return;
    }
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} changed the field `{name}` of `{ty}` from `{before}` to `{after}`, \
             but {} adds `{text}`",
            side.name(),
            side.other().name(),
        ),
    });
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
            .is_some_and(|(_, last)| PLATFORMS.split(' ').any(|p| p == last))
        || f.src.iter().flat_map(|s| s.lines()).any(|l| {
            l.trim_start()
                .strip_prefix("//")
                .is_some_and(|l| l.starts_with("go:build") || l.trim_start().starts_with("+build"))
        })
}

/// Whether the file imports `"C"` in any version.
fn uses_cgo(f: &FileAnalysis) -> bool {
    f.src.iter().flat_map(|s| s.lines()).any(|l| {
        let l = l.trim_start();
        let spec = l.strip_prefix("import").unwrap_or(l);
        spec.trim_start_matches([' ', '\t', '('])
            .starts_with("\"C\"")
    })
}

/// Whether other packages see the name.
fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// Whether a file with this text may import `path` and use the field `name` of
/// its type `ty`.
fn may_use(text: &str, path: &str, ty: &str, name: &str) -> bool {
    text.contains(path) && mentions(text, ty) && mentions(text, name)
}

// --------------------------------------------------------------- Modules

/// The directory of a `go.mod`, and the module's path.
type Module = (String, String);

/// The modules in or above the directories of `files`. Empty if there is none,
/// or it is unclear which there are.
fn modules(files: &[&FileAnalysis], opaque: &[&str], repo: Option<&dyn RepoFiles>) -> Vec<Module> {
    let mut dirs: BTreeSet<&str> = BTreeSet::new();
    for mut at in files.iter().filter_map(|f| Some(go_dir(f.path?))) {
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

// ----------------------------------------------------------------- Files

/// The facts of a file's four versions; `None` for one whose text has none of
/// the wanted types and functions.
type Versions<'a> = [Option<Rc<Facts<'a>>>; 4];

/// `None` if a version can't be read. Equal versions are read once.
fn read<'a>(f: &FileAnalysis<'a>, wanted: &Wanted) -> Option<Versions<'a>> {
    let mut out: Versions = Default::default();
    for v in [BASE, OURS, THEIRS, MERGED] {
        let src = f.src[v];
        out[v] = if let Some(same) = (0..v).find(|&w| f.src[w] == src) {
            out[same].clone()
        } else if wanted
            .types
            .union(&wanted.functions)
            .any(|n| mentions(src, n))
        {
            Some(Rc::new(Facts::read(f, v, wanted)?))
        } else {
            None
        };
    }
    Some(out)
}

/// A read or an assignment of a field, `on.name` or `on().name`.
struct Field<'a> {
    /// The variable, or the function that is called.
    on: &'a str,
    call: bool,
    name: &'a str,
    at: usize,
}

/// A field and a literal, as the operands of a binary expression or the two
/// sides of an assignment, or a field as the value of a `var` with a type.
struct Use<'a> {
    field: Field<'a>,
    /// The class of the literal, or of the type of the `var`.
    class: Class,
    /// The type of the `var`, as written.
    var: Option<&'a str>,
    /// The whole expression or assignment, `t.N + 1`, or the `var` without its
    /// keyword: `n int = t.N`.
    text: &'a str,
}

/// What a package-level type is declared as.
enum Decl<'a> {
    /// A struct: its fields, each with its type if that is a plain name.
    Struct(HashMap<&'a str, Option<&'a str>>),
    /// Another type of the package, or a basic one.
    Named(&'a str),
    /// Anything else, and every generic type.
    Other,
}

/// A type as written: the name before the dot of `a.T`, and `T`.
type TypeName<'a> = (Option<&'a str>, &'a str);

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The imports: the name, if one is written (also `.` and `_`), and the
    /// path.
    imported: Vec<(Option<&'a str>, &'a str)>,
    /// The type `T` of the bindings in `uses` that are written as `T` or `*T`,
    /// also of another package (`a.T`), by name and start of the range.
    typed: HashMap<(&'a str, usize), TypeName<'a>>,
    /// The uses of the wanted fields.
    values: Vec<Use<'a>>,
    /// The package-level types.
    types: HashMap<&'a str, Vec<Decl<'a>>>,
    /// The wanted functions (no methods), each declaration with its result if
    /// that is one plain type.
    functions: HashMap<&'a str, Vec<Option<&'a str>>>,
    type_parameters: HashSet<&'a str>,
    /// The type arguments of the methods' receivers, which bind names too:
    /// `[K, V]` of `func (m *Map[K, V])`.
    receiver_arguments: Vec<&'a str>,
}

impl<'a> Facts<'a> {
    /// `None` if the version can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize, wanted: &Wanted) -> Option<Self> {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let text = |n: Node| src.get(n.byte_range());
        let root = children(tree.root_node());
        let clause = root.iter().find(|n| n.kind() == "package_clause")?;
        let mut facts = Self {
            package: text(*children(*clause).first()?)?,
            uses: GoUses::new(&tree, src, ""),
            imported: Vec::new(),
            typed: HashMap::new(),
            values: Vec::new(),
            types: HashMap::new(),
            functions: HashMap::new(),
            type_parameters: HashSet::new(),
            receiver_arguments: Vec::new(),
        };
        for node in root {
            match node.kind() {
                "type_declaration" => {
                    for spec in children(node) {
                        if let Some(name) = node_field(spec, "name", src) {
                            let all = facts.types.entry(name).or_default();
                            all.push(declaration(spec, src));
                        }
                    }
                }
                "function_declaration" => {
                    let name = node_field(node, "name", src);
                    if let Some(name) = name.filter(|n| wanted.functions.contains(n)) {
                        let all = facts.functions.entry(name).or_default();
                        all.push(plain_result(node, src));
                    }
                }
                _ => {}
            }
        }
        walk(&tree, |node| match node.kind() {
            "binary_expression" | "assignment_statement" => {
                let found = field_and_literal(node, src);
                let found = found.filter(|u| wanted.fields.contains(u.field.name));
                facts.values.extend(found);
            }
            "function_declaration" | "method_declaration" | "func_literal" => {
                let receiver = node.child_by_field_name("receiver");
                if let Some((_, args)) = receiver.and_then(text).and_then(|t| t.split_once('[')) {
                    facts.receiver_arguments.push(args);
                }
                let Some(body) = node.child_by_field_name("body") else {
                    return;
                };
                for list in ["receiver", "parameters", "result"] {
                    let list = node.child_by_field_name(list);
                    for p in list.map(children).unwrap_or_default() {
                        if p.kind() == "parameter_declaration" {
                            facts.type_names(p, body.start_byte(), src);
                        }
                    }
                }
            }
            "var_spec" => {
                facts.type_names(node, node.end_byte(), src);
                let found = field_and_type(node, src);
                let found = found.filter(|u| wanted.fields.contains(u.field.name));
                facts.values.extend(found);
            }
            "short_var_declaration" => {
                if let Some((name, ty)) = typed_value(node, src) {
                    facts.typed.insert((name, node.end_byte()), ty);
                }
            }
            "import_spec" => {
                if let Some(path) = node_field(node, "path", src) {
                    let name = node_field(node, "name", src);
                    let path = path.trim_matches(['"', '`']);
                    facts.imported.push((name, path));
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                facts.type_parameters.extend(names.filter_map(text));
            }
            _ => {}
        });
        Some(facts)
    }

    /// Note the written type of the names of a parameter or `var` spec, bound
    /// from `start`.
    fn type_names(&mut self, node: Node, start: usize, src: &'a str) {
        let Some(ty) = node
            .child_by_field_name("type")
            .and_then(|t| type_name(t, src))
        else {
            return;
        };
        let mut c = node.walk();
        for name in node.children_by_field_name("name", &mut c) {
            if let Some(name) = src.get(name.byte_range()) {
                self.typed.insert((name, start), ty);
            }
        }
    }

    /// The uses of the field with a literal of `class` or as the value of a
    /// `var` of the type `written`, on a variable or a call of one of
    /// `getters`. `None` if the file gives the struct's name to something else.
    fn field_uses(
        &self,
        c: &Candidate,
        class: Class,
        written: &str,
        getters: &BTreeSet<&str>,
    ) -> Option<Vec<String>> {
        let bound = self.uses.bindings.get(c.ty);
        if bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
            || self.uses.imports.contains_key(c.ty)
            || self.binds_type(c.ty)
        {
            return None;
        }
        let hides_type = self.uses.bindings.contains_key(written)
            || self.uses.imports.contains_key(written)
            || self.binds_type(written);
        Some(self.texts(c, class, |u| {
            let on_struct = if u.field.call {
                getters.contains(u.field.on) && !self.hides(u.field.on, u.field.at)
            } else {
                self.type_of(&u.field) == Some((None, c.ty))
            };
            on_struct && u.var.map_or(true, |ty| ty == written && !hides_type)
        }))
    }

    /// The uses of the field with a literal of `class` through an import of
    /// exactly `path`, the package named `package`.
    fn foreign_uses(&self, c: &Candidate, class: Class, path: &str, package: &str) -> Vec<String> {
        let imports = self.imported.iter().filter(|(_, p)| *p == path);
        let locals: Vec<&str> = imports
            .map(|(alias, _)| alias.unwrap_or(package))
            .filter(|local| !matches!(*local, "." | "_"))
            .collect();
        self.texts(c, class, |u| {
            u.var.is_none()
                && self.type_of(&u.field).is_some_and(|(from, ty)| {
                    ty == c.ty && from.is_some_and(|from| locals.contains(&from))
                })
        })
    }

    /// The uses of a field `c.name` as a value of `class` that `counts`
    /// accepts, each on one line.
    fn texts(&self, c: &Candidate, class: Class, counts: impl Fn(&Use<'a>) -> bool) -> Vec<String> {
        self.values
            .iter()
            .filter(|u| u.field.name == c.name && u.class == class && counts(u))
            .map(|u| {
                let keyword = u.var.map(|_| "var");
                let words = keyword.into_iter().chain(u.text.split_whitespace());
                words.collect::<Vec<_>>().join(" ")
            })
            .collect()
    }

    /// Whether a type parameter of the file has the name.
    fn binds_type(&self, name: &str) -> bool {
        let mut arguments = self.receiver_arguments.iter();
        self.type_parameters.contains(name) || arguments.any(|args| mentions(args, name))
    }

    /// Whether a parameter, a local name or the like has the name of a
    /// package-level function at the offset `at`.
    fn hides(&self, function: &str, at: usize) -> bool {
        let bound = self.uses.bindings.get(function);
        bound.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
    }

    /// The type of the variable that `u` is a field of, if it is written.
    /// `None` for the result of a call.
    fn type_of(&self, u: &Field<'a>) -> Option<TypeName<'a>> {
        if u.call {
            return None;
        }
        let start = self
            .uses
            .bindings
            .get(u.on)?
            .iter()
            .filter(|b| b.range.contains(&u.at))
            .map(|b| b.range.start)
            .max()?;
        self.typed.get(&(u.on, start)).copied()
    }
}

/// The use that a binary expression is, if one operand is `t.N` or `f().N` and
/// the other a literal, in any order and without parentheses, or that an
/// assignment `t.N = 1` of one value is.
fn field_and_literal<'a>(node: Node, src: &'a str) -> Option<Use<'a>> {
    let mut left = node.child_by_field_name("left")?;
    let mut right = node.child_by_field_name("right")?;
    let assigns = node.kind() == "assignment_statement";
    if assigns {
        // Not `t.N += 1`, or `t.N, x = 1, 2`.
        if node_field(node, "operator", src) != Some("=") {
            return None;
        }
        (left, right) = (only(left)?, only(right)?);
    }
    let (left, right) = (unwrapped(left)?, unwrapped(right)?);
    let (field, class) = match (literal(left), literal(right)) {
        (None, Some(class)) => (left, class),
        (Some(class), None) if !assigns => (right, class),
        _ => return None,
    };
    let field = field_read(field, src)?;
    // Go never lets `f().N = 1` through.
    if assigns && field.call {
        return None;
    }
    Some(Use {
        field,
        class,
        var: None,
        text: src.get(node.byte_range())?,
    })
}

/// The use that a `var` spec is, if it is `n int = t.N`: one name, a basic type
/// and a field.
fn field_and_type<'a>(spec: Node, src: &'a str) -> Option<Use<'a>> {
    let mut c = spec.walk();
    if spec.children_by_field_name("name", &mut c).count() != 1 {
        return None;
    }
    let ty = plain_type(spec.child_by_field_name("type")?, src)?;
    let value = only(spec.child_by_field_name("value")?)?;
    Some(Use {
        field: field_read(unwrapped(value)?, src)?,
        class: basic(ty)?,
        var: Some(ty),
        text: src.get(spec.byte_range())?,
    })
}

/// The field that `t.N` or `f(..).N` is.
fn field_read<'a>(node: Node, src: &'a str) -> Option<Field<'a>> {
    if node.kind() != "selector_expression" {
        return None;
    }
    let mut on = node.child_by_field_name("operand")?;
    let call = on.kind() == "call_expression";
    if call {
        on = on.child_by_field_name("function")?;
    }
    if on.kind() != "identifier" {
        return None;
    }
    Some(Field {
        on: src.get(on.byte_range())?,
        call,
        name: node_field(node, "field", src)?,
        at: node.start_byte(),
    })
}

/// The type `T` that a function returns: `T`, `(T)` or `(t T)`. `None` if it is
/// generic or has any other result.
fn plain_result<'a>(function: Node, src: &'a str) -> Option<&'a str> {
    if function.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let result = function.child_by_field_name("result")?;
    if result.kind() != "parameter_list" {
        return plain_type(result, src);
    }
    let one = only(result).filter(|p| p.kind() == "parameter_declaration")?;
    let mut c = one.walk();
    if one.children_by_field_name("name", &mut c).count() > 1 {
        return None;
    }
    plain_type(one.child_by_field_name("type")?, src)
}

/// The class of a literal.
fn literal(node: Node) -> Option<Class> {
    match node.kind() {
        "int_literal" | "float_literal" | "imaginary_literal" | "rune_literal" => {
            Some(Class::Number)
        }
        "interpreted_string_literal" | "raw_string_literal" => Some(Class::Text),
        "true" | "false" => Some(Class::Bool),
        _ => None,
    }
}

/// The expression inside any parentheses.
fn unwrapped(mut node: Node) -> Option<Node> {
    while node.kind() == "parenthesized_expression" {
        node = *children(node).first()?;
    }
    Some(node)
}

/// The type `T` or `a.T`, also of a pointer to it.
fn type_name<'a>(ty: Node, src: &'a str) -> Option<TypeName<'a>> {
    match ty.kind() {
        "pointer_type" => named_type(*children(ty).first()?, src),
        _ => named_type(ty, src),
    }
}

/// The type `T` or `a.T`.
fn named_type<'a>(ty: Node, src: &'a str) -> Option<TypeName<'a>> {
    if ty.kind() == "qualified_type" {
        let package = node_field(ty, "package", src)?;
        return Some((Some(package), node_field(ty, "name", src)?));
    }
    Some((None, plain_type(ty, src)?))
}

/// The type `T`.
fn plain_type<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let plain = ty.kind() == "type_identifier";
    plain.then(|| src.get(ty.byte_range())).flatten()
}

/// The name and type `T` of `v := T{..}`, `v := &T{..}` or `v := new(T)`, also
/// with an `a.T`.
fn typed_value<'a>(node: Node, src: &'a str) -> Option<(&'a str, TypeName<'a>)> {
    let name = only(node.child_by_field_name("left")?)?;
    let mut value = only(node.child_by_field_name("right")?)?;
    let name = src.get(name.byte_range())?;
    if value.kind() == "call_expression" {
        if node_field(value, "function", src) != Some("new") {
            return None;
        }
        let args = children(value.child_by_field_name("arguments")?);
        return Some((name, named_type(*args.first()?, src)?));
    }
    if value.kind() == "unary_expression" && node_field(value, "operator", src) == Some("&") {
        value = value.child_by_field_name("operand")?;
    }
    if value.kind() != "composite_literal" {
        return None;
    }
    Some((name, named_type(value.child_by_field_name("type")?, src)?))
}

/// What a `type_spec` or `type_alias` declares.
fn declaration<'a>(spec: Node, src: &'a str) -> Decl<'a> {
    let ty = match spec.child_by_field_name("type") {
        Some(ty) if spec.child_by_field_name("type_parameters").is_none() => ty,
        _ => return Decl::Other,
    };
    if let Some(name) = plain_type(ty, src) {
        return Decl::Named(name);
    }
    if spec.kind() != "type_spec" || ty.kind() != "struct_type" {
        return Decl::Other;
    }
    let members = children(ty)
        .into_iter()
        .flat_map(|list| go_struct_members(list, src));
    let fields = members.filter(|f| !f.embedded).filter_map(|f| {
        let ty = f.node.child_by_field_name("type");
        Some((f.name?, ty.and_then(|ty| plain_type(ty, src))))
    });
    Decl::Struct(fields.collect())
}

/// The only named child.
fn only(node: Node) -> Option<Node> {
    match children(node).as_slice() {
        [one] => Some(*one),
        _ => None,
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
    fn cost(files: &[(&str, [&str; 4])]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|&(path, [base, ours, theirs, merged])| {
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
        let peak = reparsed::peak_of(|| run(&files, &["module m\n"], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_change_of_class() {
        const INT: &str = "package a\n\ntype T struct {\n\tN int\n\tM int\n}\n";
        const USE: &str = "package a\n\nfunc use(t T) int { return t.N + 1 }\n";
        const NO_FIELD: &str = "package a\n\nfunc use(t T) int { return t.M + 1 }\n";
        const NO_STRUCT: &str = "package a\n\nfunc use(t U) int { return t.N + 1 }\n";
        let text = INT.replace("N int", "N string");
        let wider = INT.replace("N int", "N int64");
        let slice = INT.replace("N int", "N []int");
        let unknown = INT.replace("N int", "N ID");
        let gone = INT.replace("\tN int\n", "");
        let unrelated = INT.replace("M int", "M int\n\tO string");
        for (name, ours, user, want) in [
            ("changed", text.as_str(), USE, (1, true)),
            ("no use", &text, NO_FIELD, (0, false)),
            ("another struct", &text, NO_STRUCT, (0, false)),
            ("a wider number", &wider, USE, (0, false)),
            ("no plain type", &slice, USE, (0, false)),
            ("a type that is not in the merge", &unknown, USE, (0, false)),
            ("deleted", &gone, USE, (0, false)),
            ("an unrelated edit", &unrelated, USE, (0, false)),
            ("no change", INT, USE, (0, false)),
        ] {
            let files = [
                ("a/a.go", [INT, ours, INT, ours]),
                ("a/b.go", ["", "", user, user]),
            ];
            assert_eq!(cost(&files), want, "{name}");
        }
        const GET: &str = "\nfunc get() T { return T{} }\n\ntype U struct{ N int }\n";
        const CALL: &str = "package a\n\nfunc use() int { return get().N + 1 }\n";
        let another = GET.replace("T {", "U {").replace("T{}", "U{}");
        for (name, ours, get, want) in [
            ("changed", text.as_str(), GET, (1, true)),
            ("no change", INT, GET, (0, false)),
            ("a wider number", &wider, GET, (0, false)),
            ("another struct", &text, &another, (0, false)),
        ] {
            let [base, ours] = [INT, ours].map(|shape| format!("{shape}{get}"));
            let files = [
                ("a/a.go", [base.as_str(), &ours, &base, &ours]),
                ("a/b.go", ["", "", CALL, CALL]),
            ];
            assert_eq!(cost(&files), want, "called: {name}");
        }
        const FROM_B: &str =
            "package b\n\nimport \"m/a\"\n\nfunc use(t a.T) int { return t.N + 1 }\n";
        let no_field = FROM_B.replace("t.N", "t.M");
        for (name, ours, user, want) in [
            ("changed", text.as_str(), FROM_B, (1, true)),
            ("a wider number", &wider, FROM_B, (0, false)),
            ("no change", INT, FROM_B, (0, false)),
            ("no use", &text, &no_field, (0, false)),
        ] {
            let files = [
                ("a/a.go", [INT, ours, INT, ours]),
                ("b/b.go", ["", "", user, user]),
            ];
            assert_eq!(cost(&files), want, "imported: {name}");
        }
    }
}
