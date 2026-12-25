//! Part of check 1, [`FindingKind::BrokenReference`]: one side turns a Go
//! function into a method (`func Load(c C)` to `func (c C) Load()`) or a
//! method into a function, and the other adds a call written for the old
//! form. Git merges this cleanly, but the result does not compile.
//!
//! # What counts
//!
//! In one package (a directory and a package name) of the merge's files, the
//! old form must be declared once in base and on the side that adds the call,
//! the new form once on the other side and in the merge, and neither anywhere
//! else. The function must take the method's type, `C` or `*C`, and nothing
//! else in the merged package may have the function's name. The side that
//! made the change must have no call of the old form left, or it was broken
//! before the merge.
//!
//! - *Function to method*: a call `Load(..)` counts unless the file gives
//!   `Load` to something else where the call is.
//! - *Method to function*: a call `v.Load(..)` counts if `v` is a parameter,
//!   receiver, named result or local variable whose type `C` or `*C` is
//!   written where it is declared. `C` must be declared in the merge's files,
//!   without embedded fields (one could promote another `Load`).
//!
//! - *Function to method, from another package*: a call `a.Load(..)` counts
//!   if the file imports exactly the package's import path, which the nearest
//!   `go.mod` decides, and no local has the name `a` there. The file must be
//!   in the same module, and no file of the converted package that is in the
//!   merge may have a build constraint. Only [`run_in_modules`] can report it:
//!   [`run`], which [`super::run`] calls, knows no `go.mod`, so `yonk check`
//!   still misses these calls (bead yonk-1lp83.77).
//!
//! Not seen: files of the package that the merge did not change. One that also
//! declares `Load`, or that has a build constraint, does not silence a finding.
//!
//! Missed on purpose: method calls from other packages (`v.Load()` with
//! `v a.C`), packages imported with a dot, importers in another module or with
//! no known `go.mod`, functions used as values, method expressions
//! (`C.Load`), receivers of unknown type (a field, a call result, a
//! package-level variable), functions named like a builtin, and packages with
//! build constraints or files that can't be read where they matter.
//!
//! # Cost
//!
//! A look at the names that changed Go files define. Trees are read only when
//! one side converted a function or method and the other side changed a file
//! that has its name, in that directory or beside the package's import path;
//! then only those of the files in that directory that have the names
//! involved, and of the files that have the import path too, each distinct
//! version once.

use super::{
    arity::GoModules, count, fields::go_struct_members, go_dir, mentions, node_field,
    strip_dup_suffix, walk, FileAnalysis, Finding, FindingKind, GoUses, MergeSide, BASE, MERGED,
    OURS, THEIRS,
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

/// What a side did to a definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    ToMethod,
    ToFunc,
}

/// A name whose definition `side` seems to have converted, and the types that
/// have the method before or after.
struct Candidate<'a> {
    name: &'a str,
    side: MergeSide,
    change: Change,
    types: BTreeSet<&'a str>,
    /// Whether the other side changed a file that has the name and the
    /// package's import path.
    imported: bool,
}

/// Run this check over the analyzed files (see [`super::run`]), without the
/// calls from other packages.
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    run_in_modules(files, opaque, &GoModules::default(), out);
}

/// [`run`], with the Go `modules` that decide which package an import path
/// leads to: also reports the calls from other packages.
fn run_in_modules(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    let all: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    let mut dirs: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
    for &f in &all {
        dirs.entry(dir_of(f)).or_default().push(f);
    }
    for (dir, files) in dirs {
        let import = own_import(dir, modules);
        let path = import.as_ref().map(|(_, path)| path.as_str());
        let candidates = candidates(&files, &all, path);
        // A file that can't be read may declare anything.
        if candidates.is_empty()
            || skipped_dir(dir)
            || !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v)))
        {
            continue;
        }
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for c in &candidates {
            names.insert(c.name);
            if c.change == Change::ToFunc {
                names.extend(&c.types);
            }
        }
        let facts: Option<Vec<Versions>> = files.iter().map(|f| read(f, &names)).collect();
        let Some(facts) = facts else { continue };
        let importers = import
            .as_ref()
            .and_then(|import| importers(&all, opaque, &candidates, import, modules));
        let package = Package {
            files: &files,
            facts: &facts,
            importers,
        };
        for c in &candidates {
            // `None` means something is unclear: report nothing.
            let _ = package.judge(c, opaque, out);
        }
    }
}

/// The conversions in one directory, when the other side changed a file that
/// has the name: one of the directory's `files`, or one of `all` files that
/// has the package's import path `path` too. Reads no tree.
fn candidates<'f>(
    files: &[&'f FileAnalysis],
    all: &[&FileAnalysis],
    path: Option<&str>,
) -> Vec<Candidate<'f>> {
    let mut found: BTreeMap<(&str, MergeSide, Change), BTreeSet<&str>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let total = |v: usize, name: &str| files.iter().map(|f| count(&f.defs[v], name)).sum();
        // How often the name is defined in base, on both sides and in the merge.
        let totals = |name: &str| -> [usize; 4] {
            [
                total(BASE, name),
                total(y, name),
                total(x, name),
                total(MERGED, name),
            ]
        };
        let gone = |name: &str| totals(name) == [1, 1, 0, 0];
        let came = |name: &str| totals(name) == [0, 0, 1, 1];
        let changed = || files.iter().filter(|f| f.src[x] != f.src[BASE]);
        for f in changed() {
            for (kind, full) in definitions(f, x) {
                if count(&f.defs[BASE], full) > 0 {
                    continue;
                }
                let method = (kind == EntityKind::Method)
                    .then(|| full.split_once('.'))
                    .flatten();
                if let Some((ty, name)) = method {
                    if gone(name) && came(full) {
                        let types = found.entry((name, side, Change::ToMethod)).or_default();
                        types.insert(ty);
                    }
                } else if kind == EntityKind::Function && came(full) {
                    for (kind, old) in changed().flat_map(|f| definitions(f, BASE)) {
                        let Some((ty, name)) = old.split_once('.') else {
                            continue;
                        };
                        if kind == EntityKind::Method && name == full && gone(old) {
                            let types = found.entry((name, side, Change::ToFunc)).or_default();
                            types.insert(ty);
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for ((name, side, change), types) in found {
        if SKIPPED.split(' ').any(|s| s == name) {
            continue;
        }
        let y = side.other().version();
        let used = |f: &FileAnalysis| {
            f.src[y] != f.src[BASE] && mentions(f.src[y], name) && mentions(f.src[MERGED], name)
        };
        let imported = change == Change::ToMethod
            && name.starts_with(char::is_uppercase)
            && path.is_some_and(|path| {
                all.iter()
                    .any(|f| f.src[y].contains(path) && f.src[MERGED].contains(path) && used(f))
            });
        if imported || files.iter().any(|f| used(f)) {
            out.push(Candidate {
                name,
                side,
                change,
                types,
                imported,
            });
        }
    }
    out
}

/// The definitions of version `v`, by kind and name.
fn definitions<'f>(
    f: &'f FileAnalysis<'_>,
    v: usize,
) -> impl Iterator<Item = (EntityKind, &'f str)> {
    f.entities[v]
        .iter()
        .map(|e| (e.kind, strip_dup_suffix(&e.name)))
}

/// The files that may call a package's functions through its import path.
struct Importers<'p, 'a> {
    path: &'p str,
    files: Vec<Importer<'p, 'a>>,
}

struct Importer<'p, 'a> {
    file: &'p FileAnalysis<'a>,
    facts: Versions<'a>,
    /// Whether the import path surely leads to the package from here, in
    /// every build.
    sure: bool,
}

/// The files that have the import path and the name of a function that some
/// candidate converted. `None` if there is no such candidate, or a file can't
/// be read.
fn importers<'p, 'a>(
    all: &[&'p FileAnalysis<'a>],
    opaque: &[&str],
    candidates: &[Candidate],
    (module, path): &'p (&str, String),
    modules: &GoModules,
) -> Option<Importers<'p, 'a>> {
    let imported = candidates.iter().filter(|c| c.imported);
    let names: BTreeSet<&str> = imported.map(|c| c.name).collect();
    if names.is_empty() {
        return None;
    }
    let has_both =
        |src: &&str| src.contains(path.as_str()) && names.iter().any(|name| mentions(src, name));
    if opaque.iter().any(has_both) {
        return None;
    }
    let mut files = Vec::new();
    for &file in all {
        if !file.src.iter().any(has_both) {
            continue;
        }
        if !(0..4).all(|v| file.tree_ok(v)) {
            return None;
        }
        let dir = dir_of(file);
        let same_module =
            |m: &Vec<(&str, &str)>| import_path(dir, m).is_some_and(|(at, _)| at == *module);
        files.push(Importer {
            file,
            facts: read(file, &names)?,
            sure: !constrained(file) && !skipped_dir(dir) && modules.iter().all(same_module),
        });
    }
    Some(Importers { path, files })
}

/// The Go files of a directory, and what their versions say.
struct Package<'p, 'a> {
    files: &'p [&'p FileAnalysis<'a>],
    facts: &'p [Versions<'a>],
    /// `None` if calls from other packages can't be told.
    importers: Option<Importers<'p, 'a>>,
}

impl<'a> Package<'_, 'a> {
    /// What version `v` of file `i` says, if it is in package `package`.
    fn at(&self, i: usize, v: usize, package: &str) -> Option<&Facts<'a>> {
        let facts = self.facts.get(i)?[v].as_deref()?;
        (facts.package == package).then_some(facts)
    }

    /// The one file that defines the entity in version `v`: its index and
    /// facts. `None` if some builds leave it out.
    fn defined(&self, v: usize, name: &str) -> Option<(usize, &Facts<'a>)> {
        let i = self
            .files
            .iter()
            .position(|f| count(&f.defs[v], name) > 0)?;
        if constrained(self.files.get(i)?) {
            return None;
        }
        Some((i, self.facts.get(i)?[v].as_deref()?))
    }

    /// Report the calls that `c` breaks, once per file.
    fn judge(&self, c: &Candidate, opaque: &[&str], out: &mut Vec<Finding>) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let name = c.name;
        let func_in = match c.change {
            Change::ToMethod => BASE,
            Change::ToFunc => x,
        };
        // The one type that the function takes and that has the method.
        let (_, facts) = self.defined(func_in, name)?;
        let package = facts.package;
        let takes = facts.takes.get(name)?;
        let mut types = c.types.iter().filter(|t| takes.contains(*t));
        let (Some(&ty), None) = (types.next(), types.next()) else {
            return None;
        };
        let method = format!("{ty}.{name}");
        let (old, new) = match c.change {
            Change::ToMethod => (name, method.as_str()),
            Change::ToFunc => (method.as_str(), name),
        };
        for (v, entity) in [(BASE, old), (y, old), (x, new), (MERGED, new)] {
            if self.defined(v, entity)?.1.package != package {
                return None;
            }
        }
        let of = |v: usize| (0..self.files.len()).filter_map(move |i| self.at(i, v, package));
        let declared_again = of(MERGED).any(|f| {
            let bound = f.uses.bindings.get(name);
            bound.is_some_and(|all| all.iter().any(|b| b.range.start == 0))
        });
        if declared_again
            || opaque.iter().any(|t| in_package(t, package))
            || (c.change == Change::ToFunc
                && !(0..4).all(|v| self.known_type(ty, name, v, package)))
        {
            return None;
        }
        let calls = |f: &Facts<'a>| match c.change {
            Change::ToMethod => f.function_calls(name),
            Change::ToFunc => f.method_calls(name, ty),
        };
        for f in of(x) {
            if !calls(f)?.is_empty() {
                return None;
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            let (Some(merged), Some(user)) = (self.at(i, MERGED, package), self.at(i, y, package))
            else {
                continue;
            };
            let base = self.facts.get(i)?[BASE].as_deref();
            if let Some(call) = added_call([base, Some(user), Some(merged)], calls) {
                report(c, &method, f, &call, out);
            }
        }
        if c.imported {
            self.judge_importers(c, &method, package, out)?;
        }
        Some(())
    }

    /// Report the calls from other packages that `c` breaks, once per file,
    /// after [`judge`](Self::judge) found that it turned the function of the
    /// package named `package` into `method`.
    fn judge_importers(
        &self,
        c: &Candidate,
        method: &str,
        package: &str,
        out: &mut Vec<Finding>,
    ) -> Option<()> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let importers = self.importers.as_ref()?;
        // No other package sees what a test file declares.
        let in_test = |v: usize| {
            let mut all = self.files.iter().filter(|f| count(&f.defs[v], c.name) > 0);
            all.any(|f| f.path.map_or(true, |p| p.ends_with("_test.go")))
        };
        if package == "main"
            || in_test(BASE)
            || in_test(y)
            || self.files.iter().any(|f| constrained(f))
        {
            return None;
        }
        let calls = |f: &Facts<'a>| f.package_calls(c.name, importers.path, package);
        for user in &importers.files {
            if let Some(facts) = user.facts[x].as_deref() {
                if !calls(facts)?.is_empty() {
                    return None;
                }
            }
        }
        for user in importers.files.iter().filter(|user| user.sure) {
            let versions = [BASE, y, MERGED].map(|v| user.facts[v].as_deref());
            if let Some(call) = added_call(versions, calls) {
                report(c, method, user.file, &call, out);
            }
        }
        Some(())
    }

    /// Whether version `v` of the package declares the type `ty` once, for
    /// every build, and it can have no member `name` but a method of its own.
    fn known_type(&self, ty: &str, name: &str, v: usize, package: &str) -> bool {
        let mut decls = self.files.iter().enumerate().flat_map(|(i, f)| {
            let facts = self.at(i, v, package);
            let decls = facts.and_then(|facts| facts.types.get(ty));
            decls.into_iter().flatten().map(move |d| (f, d))
        });
        match (decls.next(), decls.next()) {
            (Some((f, Some(fields))), None) => !fields.contains(&name) && !constrained(f),
            _ => false,
        }
    }
}

/// A call that the side which changed the file added and the merge kept, given
/// what base, that side and the merge say and how to list a version's calls.
fn added_call<'a>(
    [base, user, merged]: [Option<&Facts<'a>>; 3],
    calls: impl Fn(&Facts<'a>) -> Option<Vec<String>>,
) -> Option<String> {
    let of = |f: Option<&Facts<'a>>| f.map_or_else(|| Some(Vec::new()), &calls);
    let (base, user, merged) = (of(base)?, of(user)?, of(merged)?);
    if user.len() <= base.len() {
        return None;
    }
    let times = |all: &[String], call: &String| all.iter().filter(|c| *c == call).count();
    merged
        .into_iter()
        .find(|call| times(&user, call) > times(&base, call))
}

/// Report that `c` breaks `call` in `f`, unless some builds leave the file out
/// or another check reported the name there. `method` is `Type.name`.
fn report(c: &Candidate, method: &str, f: &FileAnalysis, call: &str, out: &mut Vec<Finding>) {
    let name = c.name;
    let reported = || {
        out.iter().any(|o| {
            o.kind != FindingKind::BothEdited && o.path.as_deref() == f.path && o.symbol == name
        })
    };
    if constrained(f) || reported() {
        return;
    }
    let did = match c.change {
        Change::ToMethod => {
            let ty = method.split_once('.').map_or(method, |(ty, _)| ty);
            format!("made `{name}` a method of `{ty}`")
        }
        Change::ToFunc => format!("made the method `{method}` a function"),
    };
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: Some(c.side),
        message: format!(
            "{} {did}, but {} added a call `{call}`",
            c.side.name(),
            c.side.other().name(),
        ),
    });
}

/// The directory of a Go file, `""` at the root.
fn dir_of<'a>(f: &FileAnalysis<'a>) -> &'a str {
    f.path.map_or("", go_dir)
}

/// What follows `at` in the slash-separated `path`, if that is `at` or below.
fn below<'p>(path: &'p str, at: &str) -> Option<&'p str> {
    match path.strip_prefix(at)? {
        rest if at.is_empty() || rest.is_empty() => Some(rest),
        rest => rest.strip_prefix('/'),
    }
}

/// The directory of the module that holds `dir`, the innermost of `modules`
/// (directory, module path), and the import path of the package in `dir`.
fn import_path<'m>(dir: &str, modules: &[(&'m str, &'m str)]) -> Option<(&'m str, String)> {
    let (at, module, rest) = modules
        .iter()
        .filter_map(|&(at, module)| Some((at, module, below(dir, at)?)))
        .max_by_key(|(at, ..)| at.len())?;
    let path = match rest {
        "" => module.to_string(),
        _ => format!("{module}/{rest}"),
    };
    Some((at, path))
}

/// [`import_path`], if it is the same in every version and no other module
/// could have that path too.
fn own_import<'m>(dir: &str, modules: &GoModules<'m>) -> Option<(&'m str, String)> {
    let import = import_path(dir, &modules[BASE])?;
    let (at, path) = &import;
    let sure = modules.iter().all(|all| {
        let own = all.iter().find(|(dir, _)| dir == at);
        import_path(dir, all).as_ref() == Some(&import)
            && own.is_some_and(|(_, own)| {
                !all.iter().any(|(dir, module)| {
                    dir != at && module.len() >= own.len() && below(path, module).is_some()
                })
            })
    });
    sure.then_some(import)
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
/// constraint, by its name (`x_linux.go`, `_x.go`), or for using cgo, which
/// can be off.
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
            let l = l.trim();
            imports_c(l)
                || l.strip_prefix("//").is_some_and(|l| {
                    l.starts_with("go:build") || l.trim_start().starts_with("+build")
                })
        })
}

/// Whether a trimmed line imports cgo's `"C"`, alone or in a grouped import.
fn imports_c(line: &str) -> bool {
    let spec = line.strip_prefix("import").unwrap_or(line);
    let spec = spec.trim_start_matches([' ', '\t', '(']);
    spec.strip_prefix("\"C\"").is_some_and(|rest| {
        let rest = rest.trim_start();
        rest.is_empty() || ["//", "/*", ")", ";"].iter().any(|p| rest.starts_with(p))
    })
}

// ----------------------------------------------------------------- Files

/// The facts of a file's four versions; `None` for one whose text has none of
/// the wanted names.
type Versions<'a> = [Option<Rc<Facts<'a>>>; 4];

/// `None` if a version can't be read. Equal versions are read once.
fn read<'a>(f: &FileAnalysis<'a>, names: &BTreeSet<&str>) -> Option<Versions<'a>> {
    let mut out: Versions = Default::default();
    for v in [BASE, OURS, THEIRS, MERGED] {
        let src = f.src[v];
        out[v] = if let Some(same) = (0..v).find(|&w| f.src[w] == src) {
            out[same].clone()
        } else if names.iter().any(|n| mentions(src, n)) {
            Some(Rc::new(Facts::read(f, v, names)?))
        } else {
            None
        };
    }
    Some(out)
}

/// A call `name(..)`, or `on.name(..)` on a plain identifier.
struct Call<'a> {
    on: Option<&'a str>,
    name: &'a str,
    at: usize,
    text: &'a str,
}

/// What one version of a file says, apart from any tree.
struct Facts<'a> {
    package: &'a str,
    /// What the file binds, and where.
    uses: GoUses<'a>,
    /// The type `T` of the bindings in `uses` that are written as a `T` or
    /// `*T`, by name and start of the range.
    typed: HashMap<(&'a str, usize), &'a str>,
    /// The calls of the wanted names.
    calls: Vec<Call<'a>>,
    /// The functions with a wanted name: the types `T` of their parameters
    /// that are a `T` or `*T`.
    takes: HashMap<&'a str, Vec<&'a str>>,
    /// The package-level types: their field names, or `None` for one that may
    /// have members of another type, or is generic.
    types: HashMap<&'a str, Vec<Option<Vec<&'a str>>>>,
    type_identifiers: HashSet<&'a str>,
    type_parameters: HashSet<&'a str>,
    /// The type arguments of the methods' receivers, which bind names too:
    /// `[K, V]` of `func (m *Map[K, V])`.
    receiver_arguments: Vec<&'a str>,
    dot_import: bool,
    /// The written local name, if any, and the path of each import.
    imports: Vec<(Option<&'a str>, &'a str)>,
}

impl<'a> Facts<'a> {
    /// `None` if the version can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize, names: &BTreeSet<&str>) -> Option<Self> {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let text = |n: Node| src.get(n.byte_range());
        let root = children(tree.root_node());
        let clause = root.iter().find(|n| n.kind() == "package_clause")?;
        let mut facts = Self {
            package: text(*children(*clause).first()?)?,
            uses: GoUses::new(&tree, src, ""),
            typed: HashMap::new(),
            calls: Vec::new(),
            takes: HashMap::new(),
            types: HashMap::new(),
            type_identifiers: HashSet::new(),
            type_parameters: HashSet::new(),
            receiver_arguments: Vec::new(),
            dot_import: false,
            imports: Vec::new(),
        };
        for decl in root {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        if let Some(name) = node_field(spec, "name", src) {
                            let all = facts.types.entry(name).or_default();
                            all.push(field_names(spec, src));
                        }
                    }
                }
                "function_declaration" => {
                    if let Some(name) = node_field(decl, "name", src).filter(|n| names.contains(n))
                    {
                        facts.takes.insert(name, parameter_types(decl, src));
                    }
                }
                _ => {}
            }
        }
        walk(&tree, |node| match node.kind() {
            "call_expression" => {
                let call = called(node, src).filter(|c| names.contains(c.name));
                facts.calls.extend(call);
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
            "var_spec" => facts.type_names(node, node.end_byte(), src),
            "short_var_declaration" => {
                if let Some((name, ty)) = typed_value(node, src) {
                    facts.typed.insert((name, node.end_byte()), ty);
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
                if let Some(path) = node_field(node, "path", src) {
                    let path = path.trim_matches(['"', '`']);
                    facts.imports.push((name.and_then(text), path));
                }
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

    /// The calls of the package's function `name`. `None` if the file may
    /// give the name to something else.
    fn function_calls(&self, name: &str) -> Option<Vec<String>> {
        if self.dot_import
            || self.uses.imports.contains_key(name)
            || self.type_identifiers.contains(name)
            || self.type_parameters.contains(name)
        {
            return None;
        }
        let bound = self.uses.bindings.get(name).map_or(&[][..], Vec::as_slice);
        Some(self.texts(|c| {
            c.on.is_none() && c.name == name && !bound.iter().any(|b| b.range.contains(&c.at))
        }))
    }

    /// The calls of the function `name` through an import of `path`, whose
    /// package clause says `package`. `None` if the file may give the import's
    /// name to something else, or imports the package with a dot.
    fn package_calls(&self, name: &str, path: &str, package: &str) -> Option<Vec<String>> {
        let mut locals = Vec::new();
        for (alias, _) in self.imports.iter().filter(|(_, p)| *p == path) {
            match alias.unwrap_or(package) {
                "_" => {}
                "." => return None,
                local => locals.push(local),
            }
        }
        let retyped = |local: &str| {
            self.type_parameters.contains(local)
                || self
                    .receiver_arguments
                    .iter()
                    .any(|args| mentions(args, local))
        };
        if locals.iter().any(|local| retyped(local)) {
            return None;
        }
        let hidden = |local: &str, at: usize| {
            let bound = self.uses.bindings.get(local);
            bound.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
        };
        Some(self.texts(|c| {
            c.name == name
                && c.on
                    .is_some_and(|on| locals.contains(&on) && !hidden(on, c.at))
        }))
    }

    /// The calls of the method `name` on variables of the package's type
    /// `ty`. `None` if the file gives `ty` to something else.
    fn method_calls(&self, name: &str, ty: &str) -> Option<Vec<String>> {
        let bound = self.uses.bindings.get(ty);
        if bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0))
            || self.uses.imports.contains_key(ty)
            || self.type_parameters.contains(ty)
            || self
                .receiver_arguments
                .iter()
                .any(|args| mentions(args, ty))
        {
            return None;
        }
        Some(self.texts(|c| c.name == name && self.type_of(c) == Some(ty)))
    }

    /// The type of the variable that `call` is on, if it is written.
    fn type_of(&self, call: &Call<'a>) -> Option<&'a str> {
        let on = call.on?;
        let start = self
            .uses
            .bindings
            .get(on)?
            .iter()
            .filter(|b| b.range.contains(&call.at))
            .map(|b| b.range.start)
            .max()?;
        self.typed.get(&(on, start)).copied()
    }

    /// The texts of the calls that `keep` picks, each on one line.
    fn texts(&self, keep: impl Fn(&Call<'a>) -> bool) -> Vec<String> {
        self.calls
            .iter()
            .filter(|c| keep(c))
            .map(|c| c.text.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }
}

/// The call of a plain name, or of a member of one.
fn called<'a>(node: Node, src: &'a str) -> Option<Call<'a>> {
    let function = node.child_by_field_name("function")?;
    let (on, name) = match function.kind() {
        "identifier" => (None, src.get(function.byte_range())?),
        "selector_expression" => {
            let on = function.child_by_field_name("operand")?;
            if on.kind() != "identifier" {
                return None;
            }
            let name = node_field(function, "field", src)?;
            (Some(src.get(on.byte_range())?), name)
        }
        _ => return None,
    };
    Some(Call {
        on,
        name,
        at: node.start_byte(),
        text: src.get(node.byte_range())?,
    })
}

/// `T` for the type `T` or `*T`, where `T` is a plain name.
fn type_name<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let ty = match ty.kind() {
        "pointer_type" => *children(ty).first()?,
        _ => ty,
    };
    (ty.kind() == "type_identifier")
        .then(|| src.get(ty.byte_range()))
        .flatten()
}

/// The types `T` of a function's parameters that are a `T` or `*T`, without
/// its type parameters.
fn parameter_types<'a>(function: Node, src: &'a str) -> Vec<&'a str> {
    let mut own = Vec::new();
    let list = function.child_by_field_name("type_parameters");
    for p in list.map(children).unwrap_or_default() {
        let mut c = p.walk();
        let names = p.children_by_field_name("name", &mut c);
        own.extend(names.filter_map(|n| src.get(n.byte_range())));
    }
    let list = function.child_by_field_name("parameters");
    list.map(children)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.kind() == "parameter_declaration")
        .filter_map(|p| type_name(p.child_by_field_name("type")?, src))
        .filter(|t| !own.contains(t))
        .collect()
}

/// The name and type `T` of `v := T{..}`, `v := &T{..}` or `v := new(T)`.
fn typed_value<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let only = |field: &str| match children(node.child_by_field_name(field)?).as_slice() {
        [one] => Some(*one),
        _ => None,
    };
    let (name, mut value) = (only("left")?, only("right")?);
    if value.kind() == "call_expression" {
        if node_field(value, "function", src) != Some("new") {
            return None;
        }
        let args = children(value.child_by_field_name("arguments")?);
        let ty = args.first().filter(|t| t.kind() == "type_identifier")?;
        return Some((src.get(name.byte_range())?, src.get(ty.byte_range())?));
    }
    if value.kind() == "unary_expression" && node_field(value, "operator", src) == Some("&") {
        value = value.child_by_field_name("operand")?;
    }
    if value.kind() != "composite_literal" {
        return None;
    }
    let ty = value.child_by_field_name("type")?;
    (ty.kind() == "type_identifier")
        .then(|| Some((src.get(name.byte_range())?, src.get(ty.byte_range())?)))
        .flatten()
}

/// The field names of a type that is written out, none for one that is no
/// struct. `None` for an alias, a generic type, a struct that embeds another
/// type, and anything that may get its members elsewhere.
fn field_names<'a>(spec: Node, src: &'a str) -> Option<Vec<&'a str>> {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let ty = spec.child_by_field_name("type")?;
    match ty.kind() {
        "struct_type" => children(ty)
            .into_iter()
            .flat_map(|list| go_struct_members(list, src))
            .map(|f| f.name.filter(|_| !f.embedded))
            .collect(),
        "map_type" | "slice_type" | "array_type" | "function_type" | "channel_type" => {
            Some(Vec::new())
        }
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
    use super::super::{analyze_file, arity, reparsed, FileVersions};
    use super::*;
    use crate::line::{merge_lines, Labels};

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]], user: &str) -> (usize, bool) {
        let root = vec![("", "ex.com/m")];
        let modules = [root.clone(), root.clone(), root.clone(), root];
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["a/a.go", user])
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
        let peak = reparsed::peak_of(|| run_in_modules(&files, &[], &modules, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_conversion() {
        const FUNC: &str = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 1 }\n";
        const METHOD: &str = "package a\n\ntype C struct{}\n\nfunc (c C) Load() int { return 1 }\n";
        const EDITED: &str = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 2 }\n";
        const BOTH: &str = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 1 }\n\n\
             func (c C) Load() int { return 1 }\n";
        const NEITHER: &str = "package a\n\ntype C struct{}\n";
        const CALL: &str = "package a\n\nfunc use(c C) int { return Load(c) }\n";
        const METHOD_CALL: &str = "package a\n\nfunc use(c C) int { return c.Load() }\n";
        const OTHER: &str = "package a\n\nfunc use(c C) int { return 1 }\n";
        let ours = |base, ours| [base, ours, base, ours];
        let added = |text| ["", "", text, text];
        for (name, files, want) in [
            ("to method", [ours(FUNC, METHOD), added(CALL)], (1, true)),
            (
                "to function",
                [ours(METHOD, FUNC), added(METHOD_CALL)],
                (1, true),
            ),
            ("a body edit", [ours(FUNC, EDITED), added(CALL)], (0, false)),
            ("a new method", [ours(FUNC, BOTH), added(CALL)], (0, false)),
            (
                "a deleted function",
                [ours(FUNC, NEITHER), added(CALL)],
                (0, false),
            ),
            (
                "no use of the name",
                [ours(FUNC, METHOD), added(OTHER)],
                (0, false),
            ),
            (
                "no use of the method's name",
                [ours(METHOD, FUNC), added(OTHER)],
                (0, false),
            ),
        ] {
            assert_eq!(cost(&files, "a/b.go"), want, "{name}");
        }
        const FAR: &str = "package b\n\nimport \"ex.com/m/a\"\n\nvar B = a.Load(a.C{})\n";
        const NO_PATH: &str = "package b\n\nimport \"ex.com/x/a\"\n\nvar B = a.Load(a.C{})\n";
        for (name, changed, user, want) in [
            ("to method", METHOD, FAR, (1, true)),
            ("a body edit", EDITED, FAR, (0, false)),
            ("a new method", BOTH, FAR, (0, false)),
            ("a deleted function", NEITHER, FAR, (0, false)),
            ("another path", METHOD, NO_PATH, (0, false)),
        ] {
            let files = [ours(FUNC, changed), added(user)];
            assert_eq!(cost(&files, "b/b.go"), want, "{name}, from another package");
        }
    }

    // ---------------------------------------------- Calls from other packages

    /// A path, and its text in base, on the side that converts the function
    /// and on the side that adds the call.
    type File = [String; 4];

    const FUNC: &str = "func Load(c C) int { return 1 }";
    const METHOD: &str = "func (c C) Load() int { return 1 }";

    fn file(path: &str, base: &str, shape: &str, user: &str) -> File {
        [path, base, shape, user].map(str::to_string)
    }

    fn same(path: &str, text: &str) -> File {
        file(path, text, text, text)
    }

    /// A file that only the side that adds the call has.
    fn new(path: &str, text: &str) -> File {
        file(path, "", "", text)
    }

    fn go_mod() -> File {
        same("go.mod", "module ex.com/m\n\ngo 1.22\n")
    }

    /// A file at `path` where one side turns `Load` into a method, after `head`.
    fn converted(path: &str, head: &str) -> File {
        let text = |decl: &str| format!("{head}\n\ntype C struct{{}}\n\n{decl}\n");
        file(path, &text(FUNC), &text(METHOD), &text(FUNC))
    }

    fn a_go() -> File {
        converted("a/a.go", "package a")
    }

    /// `b/b.go`, which gains an import of the package and `body`.
    fn b_go(body: &str) -> File {
        let text = format!("package b\n\nimport \"ex.com/m/a\"\n\n{body}\n");
        file("b/b.go", "package b\n", "package b\n", &text)
    }

    const CALL: &str = "var B = a.Load(a.C{})";

    /// The bead's case and one more file.
    fn bead_and(extra: File) -> Vec<File> {
        vec![go_mod(), a_go(), b_go(CALL), extra]
    }

    /// The path, side and message of what this check reports of Git's merge
    /// when `side` converts the function.
    fn reports(name: &str, files: &[File], side: MergeSide) -> Vec<(String, MergeSide, String)> {
        let merged: Vec<String> = files
            .iter()
            .map(|[path, base, shape, user]| {
                let m = merge_lines(base, shape, user, &Labels::default());
                assert!(m.is_clean(), "{name}: {path} conflicts\n{}", m.text);
                m.text
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&merged)
            .map(|([path, base, shape, user], merged)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (shape, user),
                    MergeSide::Theirs => (user, shape),
                };
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            })
            .collect();
        let mut analyses = Vec::new();
        let mut opaque = Vec::new();
        for f in versions.iter().filter(|f| f.path.ends_with(".go")) {
            match analyze_file(f, true) {
                Some(a) => analyses.push(a),
                None => opaque.push(f.merged),
            }
        }
        let modules = arity::go_modules(&versions);
        let mut out = Vec::new();
        run_in_modules(&analyses, &opaque, &modules, &mut out);
        out.into_iter()
            .map(|f| {
                assert_eq!(f.kind, FindingKind::BrokenReference);
                assert_eq!(f.symbol, "Load");
                (f.path.unwrap(), f.side.unwrap(), f.message)
            })
            .collect()
    }

    /// Exactly one finding, for `call` in `path`, in both side orders.
    fn found(name: &str, files: &[File], path: &str, call: &str) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let message = format!(
                "{} made `Load` a method of `C`, but {} added a call `{call}`",
                side.name(),
                side.other().name()
            );
            let want = [(path.to_string(), side, message)];
            assert_eq!(reports(name, files, side), want, "{name} ({side:?})");
        }
    }

    fn quiet(name: &str, files: &[File]) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(reports(name, files, side), [], "{name} ({side:?})");
        }
    }

    #[test]
    fn a_call_from_another_package_is_reported() {
        let bead = [go_mod(), a_go(), b_go(CALL)];
        found("go-shape-other-pkg", &bead, "b/b.go", "a.Load(a.C{})");
        for body in [
            "func use() int { return a.Load(a.C{}) }",
            "func use() {\n\ta := a.Load(a.C{})\n\t_ = a\n}",
            "func use() {\n\t{\n\t\ta := 1\n\t\t_ = a\n\t}\n\ta.Load(a.C{})\n}",
        ] {
            let files = [go_mod(), a_go(), b_go(body)];
            found(body, &files, "b/b.go", "a.Load(a.C{})");
        }
        let text = "package b\n\nimport x \"ex.com/m/a\"\n\nvar B = x.Load(x.C{})\n";
        let files = [go_mod(), a_go(), new("b/b.go", text)];
        found("alias", &files, "b/b.go", "x.Load(x.C{})");
        let named = [
            go_mod(),
            converted("a/a.go", "package other"),
            b_go("var B = other.Load(other.C{})"),
        ];
        found("package name", &named, "b/b.go", "other.Load(other.C{})");
        let test = "package a_test\n\nimport \"ex.com/m/a\"\n\nvar B = a.Load(a.C{})\n";
        let files = [go_mod(), a_go(), new("a/x_test.go", test)];
        found("external test", &files, "a/x_test.go", "a.Load(a.C{})");
        let nested = [
            go_mod(),
            same("sub/go.mod", "module ex.com/sub\n"),
            converted("sub/a/a.go", "package a"),
            new(
                "sub/b/b.go",
                &b_go(CALL)[3].replace("ex.com/m", "ex.com/sub"),
            ),
        ];
        found("nested module", &nested, "sub/b/b.go", "a.Load(a.C{})");
        let root = [
            go_mod(),
            converted("a.go", "package a"),
            new("b/b.go", &b_go(CALL)[3].replace("ex.com/m/a", "ex.com/m")),
        ];
        found("package at the root", &root, "b/b.go", "a.Load(a.C{})");
    }

    #[test]
    fn a_name_the_imported_package_still_declares_is_quiet() {
        for body in [
            "func Load(c C) int { return 2 }",
            "var Load = func(c C) int { return 2 }",
            "type Load C",
        ] {
            let text = format!("package a\n\n{body}\n");
            quiet(body, &bead_and(file("a/c.go", "", &text, "")));
            quiet(body, &bead_and(new("a/c.go", &text)));
            quiet(body, &bead_and(same("a/c.go", &text)));
        }
    }

    #[test]
    fn a_shadowed_package_name_is_quiet() {
        for body in [
            "func use(a T) { a.Load(1) }",
            "func (a T) use() { a.Load(1) }",
            "func use() {\n\ta := T{}\n\ta.Load(1)\n}",
            "func use() {\n\tvar a T\n\ta.Load(1)\n}",
            "func use(all []T) {\n\tfor _, a := range all {\n\t\ta.Load(1)\n\t}\n}",
            "func use(x any) {\n\tswitch a := x.(type) {\n\tcase T:\n\t\ta.Load(1)\n\t}\n}",
            "func use() { _ = func(a T) { a.Load(1) } }",
        ] {
            let body = format!("type T struct{{}}\n\nvar c a.C\n\n{body}");
            quiet(&body, &[go_mod(), a_go(), b_go(&body)]);
        }
    }

    #[test]
    fn build_constraints_keep_other_packages_quiet() {
        let user = || b_go(CALL);
        for head in ["//go:build linux\n\npackage a", "package a\n\nimport \"C\""] {
            quiet(head, &[go_mod(), converted("a/a.go", head), user()]);
        }
        let linux = converted("a/a_linux.go", "package a");
        quiet("file name", &[go_mod(), linux, user()]);
        let test = converted("a/a_test.go", "package a");
        quiet("test file", &[go_mod(), test, user()]);
        let main = converted("a/a.go", "package main");
        quiet(
            "main",
            &[go_mod(), main, b_go("var B = main.Load(main.C{})")],
        );
        let tagged = same("a/c.go", "//go:build linux\n\npackage a\n");
        quiet("tagged neighbour", &bead_and(tagged));
        let text = format!("//go:build linux\n\n{}", user()[3]);
        quiet("tagged call", &[go_mod(), a_go(), new("b/b.go", &text)]);
        for path in ["b/b_linux.go", "b/testdata/b.go", "vendor/b/b.go"] {
            quiet(path, &[go_mod(), a_go(), new(path, &user()[3])]);
        }
    }

    #[test]
    fn an_import_that_may_lead_elsewhere_is_quiet() {
        quiet("no go.mod", &[a_go(), b_go(CALL)]);
        for import in ["\"other.com/x/a\"", ". \"ex.com/m/a\"", "_ \"ex.com/m/a\""] {
            let text = b_go(CALL)[3].replace("\"ex.com/m/a\"", import);
            quiet(import, &[go_mod(), a_go(), new("b/b.go", &text)]);
        }
        quiet(
            "importer in another module",
            &bead_and(same("b/go.mod", "module ex.com/b\n")),
        );
        quiet(
            "another module with the path",
            &bead_and(same("z/go.mod", "module ex.com/m/a\n")),
        );
        let renamed = file(
            "go.mod",
            "module ex.com/m\n",
            "module ex.com/n\n",
            "module ex.com/m\n",
        );
        quiet("module renamed", &[renamed, a_go(), b_go(CALL)]);
    }

    #[test]
    fn a_break_of_an_importer_the_merge_did_not_make_is_quiet() {
        let user = b_go(CALL);
        let one_side = file("b/b.go", &user[1], &user[3], &user[1]);
        quiet("one side did both", &[go_mod(), a_go(), one_side]);
        let mut both = a_go();
        both[3] = both[2].clone();
        quiet("both converted", &[go_mod(), both, b_go(CALL)]);
        quiet("already broken", &bead_and(same("d/d.go", &user[3])));
        let more = format!("{}\nfunc more() {{}}\n", user[3]);
        let fixed = "package b\n";
        // Base has the call, which the converting side left or removed.
        quiet(
            "in base",
            &[go_mod(), a_go(), file("b/b.go", &user[3], &user[3], &more)],
        );
        let removed = file("b/b.go", &user[3], fixed, &user[3]);
        quiet("removed", &[go_mod(), a_go(), removed]);
    }

    #[test]
    fn an_importer_that_cannot_be_read_hides_only_the_other_packages() {
        let broken = new("d/d.go", &format!("{}\nfunc (\n", b_go(CALL)[3]));
        let near = new(
            "a/b.go",
            "package a\n\nfunc use(c C) int { return Load(c) }\n",
        );
        let files = [go_mod(), a_go(), b_go(CALL), near, broken];
        found("same package only", &files, "a/b.go", "Load(c)");
    }
}
