//! Part of check 5, [`FindingKind::MissingField`]: one side gives a Go method a
//! pointer receiver (`func (c *C) Do()`), the other assigns a value of the type
//! to an interface that lists the method (`var X I = C{}`), returns one as that
//! interface (`func New() I { return C{} }`), or passes one to a function or
//! method that takes the interface (`Use(C{})`, `s.Use(C{})`). Git merges this
//! cleanly, but only `*C` has the method now, so the result does not compile.
//!
//! # What counts
//!
//! A `var` with an interface's plain name as its type and a literal `C{..}` as
//! its value, at the top level or in a function. Or a `return` of such a
//! literal in a function or method whose only result has an interface's plain
//! name as its type; `C` must then embed nothing.
//!
//! Or such a literal as an argument of a call `Use(C{})`, where `Use` is a
//! function of the package and that parameter's type is an interface's plain
//! name; `C` must then embed nothing. `Use` must be declared exactly once, by
//! the merge's files of the package, without type parameters or a variadic
//! parameter, in a file without a build constraint, and the call must have an
//! argument for each parameter. No local, parameter or type parameter may hide
//! the function's name.
//!
//! Or as an argument of a call `s.Use(C{})`, where `Use` is a method of the
//! package's own type `S`, by the same rules, and `s` is surely an `S` or a
//! `*S`: a parameter, a receiver or a `var` of that type, or a variable
//! declared with `S{..}` or `&S{..}`. Exactly one declaration in the file may
//! give `s` a meaning at the call, and `S` may not be the name of a local type
//! or a type parameter. The side that changed the receiver must have no call
//! `x.Use(C{})` that can't be judged: it may have been broken before the merge.
//!
//! For such a call of a method, `run_in` can also read the package's files that
//! the merge did not change, through a [`RepoFiles`]: `C`, the interface, `S`
//! and `Use` may then be declared there, but not in a `_test.go` file, and `S`
//! must be found. All of those files count for the rules of doubt, and there is
//! no finding from them if one can't be listed, read or parsed. **`yonk check`
//! does not do this yet:** `checks/mod.rs` calls `run`, which has no
//! [`RepoFiles`], so all these declarations must be in files that a side
//! changed.
//!
//! In another package, only a `var` whose type and literal both go through one
//! import counts (`var X a.I = a.C{}`), with an empty literal or one that names
//! its fields; `C` must embed nothing. The import must surely lead to the
//! changed package: every version has the `go.mod` of one module that holds
//! both directories, and the import path is exactly the module's path and the
//! package's directory. No local, parameter or type parameter may hide the
//! import's name, and no changed file of either package may have a build
//! constraint.
//!
//! The type, the method and the interface must each be declared exactly once,
//! by the files read of one package (a directory and a package name), and
//! every method the interface lists must have been a value method of `C` on the
//! side that adds the assignment, the return or the argument.
//!
//! Anything unclear is left out: aliases, generic types, a name that the
//! package also gives to a local type or a type parameter, build constraints
//! (another file may declare the type again), files that can't be read, and a
//! file without a path (its package is unknown). So is a side that changed the
//! receiver and has such an assignment, return or argument itself: it was
//! broken before the merge.
//!
//! Missed on purpose: a `return` in a function literal, from a function with
//! several results, or of a type that embeds another; plain assignments,
//! conversions (`I(C{})`), and a variable as the value (`var X I = c`). A
//! `var`, a `return` or a call of a function that needs a type, an interface or
//! a function from a file that the merge did not change; a call of a method
//! too, as long as `run` gets no [`RepoFiles`]. Of arguments: those of function
//! values, generic or variadic functions and methods, and functions and methods
//! of another package; a variable (`Use(c)`); and a type that embeds another.
//! Of methods also those promoted from an embedded type, and any receiver but a
//! local variable of clear type: `S{}.Use(C{})`, `x.f.Use(C{})`,
//! `newS().Use(C{})`, a package-level variable, and one declared from a call
//! (`s := newS()`). A parameter that became the interface is missed if the
//! call's file is unchanged. In another package also a `return`, an argument, a dot import, a
//! literal without field names (`a.C{1}`), an interface and a type of two
//! packages (`var X I = a.C{}`, `var X a.I = C{}`), and a `package a_test` in
//! the same directory.
//!
//! # Cost
//!
//! A look at the first line of the methods in changed Go files. Trees are read
//! only when one side gave a value method of base a pointer receiver and the
//! other side changed a file that has the type's name and `var` or `return`, or
//! the type's literal right after a `(` or a `,` (in another directory: the
//! name, `var` and the package's import path); then only those of the files in
//! the type's directory, and of the files elsewhere that have the import path
//! and `var`, the merged ones first. A file that passes a literal in a call is
//! walked once more for the names it binds, and once more for the types of its
//! variables if the call is one of a method.
//!
//! With a [`RepoFiles`], the directory is listed once and its unchanged Go files
//! are read in one call and parsed once each, only if the merge passes a literal
//! of the changed type to a method. The merge's own files in the directory are
//! then parsed again.

use super::{
    analyze, analyze_parsed, arity::GoModules, go_dir, mentions, node_field, strip_dup_suffix,
    unwrapped, walk, FileAnalysis, Finding, FindingKind, GoUses, MergeSide, RepoFiles, BASE,
    MAX_FILE_BYTES, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

/// The longest value a message shows in full, in bytes.
const MAX_SHOWN: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]), without the
/// files that the merge did not change.
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    run_in(files, opaque, modules, None, out);
}

/// [`run`], which also looks up a method's call in the package's unchanged
/// files if `repo` can read them.
pub(super) fn run_in(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for (path, methods) in candidates(files, modules) {
        let own: Vec<&FileAnalysis> = go_files(files)
            .filter(|(d, _)| *d == path)
            .map(|(_, f)| f)
            .collect();
        // A file that can't be read may declare anything.
        if skipped_dir(path) || !own.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let Some(merged) = collect(&own, MERGED) else {
            continue;
        };
        let repo = repo.filter(|_| methods.iter().any(|m| passed_to_method(&merged, m.ty)));
        let dir = Dir { path, own, methods };
        let reported = with_changed(files, &dir, merged, opaque, modules, out);
        if let Some(repo) = repo {
            with_unchanged(&dir, opaque, repo, reported, out);
        }
    }
}

/// A directory with a method that may have got a pointer receiver.
struct Dir<'f, 'a> {
    path: &'f str,
    /// The merge's files in it.
    own: Vec<&'f FileAnalysis<'a>>,
    methods: BTreeSet<Changed<'f>>,
}

/// The package, type and interface of each finding.
type Reported = BTreeSet<[String; 3]>;

/// Whether a literal of `ty` is an argument of a method, clear or not.
fn passed_to_method(pkgs: &BTreeMap<&str, Pkg>, ty: &str) -> bool {
    pkgs.values().any(|p| {
        p.unclear.iter().any(|(_, t)| *t == ty)
            || p.assigns.iter().any(|a| a.recv.is_some() && a.ty == ty)
    })
}

/// Judge the uses that the merge's files alone make clear.
fn with_changed<'a>(
    files: &[FileAnalysis<'a>],
    dir: &Dir<'_, 'a>,
    mut merged: BTreeMap<&'a str, Pkg<'a>>,
    opaque: &[&str],
    modules: &GoModules,
    out: &mut Vec<Finding>,
) -> Reported {
    let mut reported = Reported::new();
    let own = &dir.own;
    let importers = Importers::new(files, own, dir.path, &merged, modules);
    let mut foreign = match &importers {
        Some(i) => i.uses(MERGED, opaque),
        None => Vec::new(),
    };
    let assigned = |ty: &str| {
        let mut assigns = merged.values().flat_map(|p| &p.assigns);
        assigns.any(|a| a.ty == ty) || foreign.iter().flatten().flatten().any(|a| a.ty == ty)
    };
    if !dir.methods.iter().any(|m| assigned(m.ty)) {
        return reported;
    }
    let (Some(mut base), Some(mut ours), Some(mut theirs)) =
        (collect(own, BASE), collect(own, OURS), collect(own, THEIRS))
    else {
        return reported;
    };
    // `Assign::file` is an index into these.
    let mut all = own.clone();
    if let Some(importers) = importers {
        if foreign.iter().flatten().any(|uses| !uses.is_empty()) {
            let uses = [
                importers.uses(BASE, opaque),
                importers.uses(OURS, opaque),
                importers.uses(THEIRS, opaque),
                std::mem::take(&mut foreign),
            ];
            importers.add(uses, [&mut base, &mut ours, &mut theirs, &mut merged]);
        }
        all.extend(importers.dirs.into_iter().flatten());
    }
    let versions = Versions {
        files: &all,
        pkgs: [base, ours, theirs, merged],
        unchanged: None,
    };
    versions.report(&dir.methods, opaque, &mut reported, out);
    reported
}

/// Judge the arguments of methods again, with the files of the directory that
/// the merge did not change. Gives up if one of them can't be read.
fn with_unchanged(
    dir: &Dir,
    opaque: &[&str],
    repo: &dyn RepoFiles,
    mut reported: Reported,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let mut paths = repo.files_in(dir.path)?;
    // `yonk check` on a merge commit also lists the files that the merge changed.
    let changed = |p: &str| dir.own.iter().any(|f| f.path == Some(p));
    paths.retain(|p| p.ends_with(".go") && !changed(p));
    if paths.is_empty() {
        return None; // Nothing new to learn.
    }
    let texts = repo.read(&paths);
    if texts.len() != paths.len() {
        return None;
    }
    let texts: Vec<String> = texts.into_iter().collect::<Option<_>>()?;
    if texts.iter().any(|t| t.len() > MAX_FILE_BYTES) {
        return None;
    }
    let parse = |text: &String| parse_with_tree(Language::Go, text).ok();
    let parsed: Vec<Parsed> = texts.iter().map(parse).collect::<Option<_>>()?;
    // The merge's files are analyzed again: the borrows of an analysis can't
    // be shortened to those of `texts`.
    let own = dir.own.iter().map(|f| analyze(f.lang, f.path, f.src));
    let mut files: Vec<FileAnalysis> = own.collect::<Option<_>>()?;
    for ((path, text), parsed) in paths.iter().zip(&texts).zip(&parsed) {
        package_name(parsed.tree.root_node(), text)?;
        let text: [&str; 4] = [text; 4];
        let f = analyze_parsed(Language::Go, Some(path), text, [Some(parsed); 4])?;
        if !f.tree_ok(MERGED) {
            return None;
        }
        files.push(f);
    }
    let all: Vec<&FileAnalysis> = files.iter().collect();
    let versions = Versions {
        files: &all,
        pkgs: [
            collect(&all, BASE)?,
            collect(&all, OURS)?,
            collect(&all, THEIRS)?,
            collect(&all, MERGED)?,
        ],
        unchanged: Some(dir.own.len()),
    };
    versions.report(&dir.methods, opaque, &mut reported, out);
    Some(())
}

/// The packages of a directory in the four versions.
struct Versions<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    pkgs: [BTreeMap<&'a str, Pkg<'a>>; 4],
    /// See [`Merge::unchanged`].
    unchanged: Option<usize>,
}

impl Versions<'_, '_> {
    /// Add one finding for a type and an interface, by the first method, unless
    /// it is in `reported`.
    fn report(
        &self,
        methods: &BTreeSet<Changed>,
        opaque: &[&str],
        reported: &mut Reported,
        out: &mut Vec<Finding>,
    ) {
        let [base, ours, theirs, merged] = &self.pkgs;
        for (package, merged) in merged {
            let (Some(base), Some(ours), Some(theirs)) =
                (base.get(package), ours.get(package), theirs.get(package))
            else {
                continue; // The package is not in every version.
            };
            if opaque.iter().any(|t| in_package(t, package)) {
                continue;
            }
            let merge = Merge {
                files: self.files,
                pkgs: [base, ours, theirs, merged],
                unchanged: self.unchanged,
            };
            for foreign in [false, true] {
                for m in methods {
                    let ifaces: BTreeSet<&str> = merged
                        .uses(foreign)
                        .iter()
                        .filter(|a| a.ty == m.ty && merge.counts(a))
                        .map(|a| a.iface)
                        .collect();
                    for iface in ifaces {
                        let key = [*package, m.ty, iface].map(str::to_string);
                        if reported.contains(&key) {
                            continue;
                        }
                        if let Some(finding) = merge.judge(m, iface, foreign) {
                            reported.insert(key);
                            out.push(finding);
                        }
                    }
                }
            }
        }
    }
}

/// The files that may use a changed package from another directory.
struct Importers<'f, 'a> {
    /// The package's name and import path.
    package: &'a str,
    path: String,
    /// The files, by directory.
    dirs: Vec<Vec<&'f FileAnalysis<'a>>>,
    /// The index of the first one.
    start: usize,
}

/// The uses in each directory of [`Importers`]; `None` for an unclear one.
type ForeignUses<'a> = Vec<Option<Vec<Assign<'a>>>>;

impl<'f, 'a> Importers<'f, 'a> {
    /// The importers of the package in `dir`, whose files are `own`; `None` if
    /// it is unclear which package that is, or what it declares.
    fn new(
        files: &'f [FileAnalysis<'a>],
        own: &[&FileAnalysis<'a>],
        dir: &str,
        merged: &BTreeMap<&'a str, Pkg<'a>>,
        modules: &GoModules,
    ) -> Option<Self> {
        let package = *merged.keys().find(|name| !name.ends_with("_test"))?;
        let (module, path) = proven(dir, modules)?;
        if package == "main" {
            return None; // Nothing can import it.
        }
        let mut found: BTreeMap<&str, Vec<&FileAnalysis>> = BTreeMap::new();
        for (d, f) in go_files(files) {
            let may_use = |src: &&str| src.contains("var") && src.contains(&path);
            if d != dir && f.src.iter().any(may_use) {
                found.entry(d).or_default().push(f);
            }
        }
        found.retain(|d, _| {
            proven(d, modules).is_some_and(|(at, _)| at == module)
                && go_files(files)
                    .filter(|(other, _)| other == d)
                    .all(|(_, f)| (0..4).all(|v| f.tree_ok(v)) && !constrained(f))
        });
        if found.is_empty() || own.iter().any(|f| constrained(f)) {
            return None;
        }
        Some(Importers {
            package,
            path,
            dirs: found.into_values().collect(),
            start: own.len(),
        })
    }

    /// The uses in version `v`.
    fn uses(&self, v: usize, opaque: &[&str]) -> ForeignUses<'a> {
        let mut file = self.start;
        let mut all = Vec::new();
        for dir in &self.dirs {
            let mut uses = Some(Vec::new());
            for f in dir {
                let found = foreign_assigns(f, v, file, &self.path, self.package, opaque);
                uses = uses.zip(found).map(|(mut uses, found)| {
                    uses.extend(found);
                    uses
                });
                file += 1;
            }
            all.push(uses);
        }
        all
    }

    /// Add the uses in base, ours, theirs and the merge to the package of each,
    /// without the directories that are unclear in some version. Adds nothing
    /// if a version has another package in the directory.
    fn add(&self, uses: [ForeignUses<'a>; 4], versions: [&mut BTreeMap<&'a str, Pkg<'a>>; 4]) {
        let ours = |name: &&str| name.strip_suffix("_test").unwrap_or(name) == self.package;
        if !versions.iter().all(|pkgs| pkgs.keys().all(&ours)) {
            return;
        }
        let clear: Vec<bool> = (0..self.dirs.len())
            .map(|i| uses.iter().all(|u| matches!(u.get(i), Some(Some(_)))))
            .collect();
        for (uses, pkgs) in uses.into_iter().zip(versions) {
            if let Some(pkg) = pkgs.get_mut(self.package) {
                let kept = uses.into_iter().zip(&clear).filter(|(_, clear)| **clear);
                pkg.foreign = kept.filter_map(|(uses, _)| uses).flatten().collect();
            }
        }
    }
}

/// The directory of the module that holds `dir`, and the import path of the
/// package in `dir`, if all versions agree on them and the `go` command does
/// not ignore it.
fn proven<'m>(dir: &str, modules: &GoModules<'m>) -> Option<(&'m str, String)> {
    if skipped_dir(dir) {
        return None;
    }
    let first = import_path(dir, &modules[MERGED])?;
    [BASE, OURS, THEIRS]
        .into_iter()
        .all(|v| import_path(dir, &modules[v]).as_ref() == Some(&first))
        .then_some(first)
}

/// The directory of the module that holds `dir`, the innermost of `modules`
/// (directory, module path), and the import path of the package in `dir`.
fn import_path<'m>(dir: &str, modules: &[(&'m str, &'m str)]) -> Option<(&'m str, String)> {
    let below = |at: &str| match at {
        "" => Some(dir),
        _ if dir == at => Some(""),
        _ => dir.strip_prefix(at)?.strip_prefix('/'),
    };
    let (at, module, rest) = modules
        .iter()
        .filter_map(|&(at, module)| Some((at, module, below(at)?)))
        .max_by_key(|(at, ..)| at.len())?;
    let path = match rest {
        "" => module.to_string(),
        _ => format!("{module}/{rest}"),
    };
    Some((at, path))
}

/// The Go files with a path, and their directories.
fn go_files<'f, 'a>(
    files: &'f [FileAnalysis<'a>],
) -> impl Iterator<Item = (&'a str, &'f FileAnalysis<'a>)> {
    files
        .iter()
        .filter(|f| f.lang == Language::Go)
        .filter_map(|f| Some((go_dir(f.path?), f)))
}

/// A method that `side` seems to have given a pointer receiver.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Changed<'a> {
    ty: &'a str,
    method: &'a str,
    side: MergeSide,
}

/// By directory, the methods that have a value receiver in base and a pointer
/// receiver on one side, when the other side changed a file that has the
/// type's name and `var` or `return`, or [`passes`] a literal of it; in another
/// directory, the name, `var` and the import path of the method's package.
/// Reads no tree.
fn candidates<'a>(
    files: &'a [FileAnalysis],
    modules: &GoModules,
) -> BTreeMap<&'a str, BTreeSet<Changed<'a>>> {
    let mut found: BTreeMap<&str, BTreeSet<Changed>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (v, user) = (side.version(), side.other().version());
        for (dir, f) in go_files(files).filter(|(_, f)| f.src[v] != f.src[BASE]) {
            let import = OnceCell::new();
            for (ty, method) in methods(f, v, true) {
                let used = go_files(files).any(|(d, f)| {
                    let src = f.src[user];
                    if src == f.src[BASE] || !src.contains(ty) {
                        return false;
                    }
                    if d == dir {
                        return src.contains("var") || src.contains("return") || passes(src, ty);
                    }
                    src.contains("var")
                        && import
                            .get_or_init(|| proven(dir, modules))
                            .as_ref()
                            .is_some_and(|(_, path)| src.contains(path))
                });
                if used {
                    let changed = Changed { ty, method, side };
                    found.entry(dir).or_default().insert(changed);
                }
            }
        }
    }
    found.retain(|dir, changed| {
        let by_value: BTreeSet<(&str, &str)> = go_files(files)
            .filter(|(d, _)| d == dir)
            .flat_map(|(_, f)| methods(f, BASE, false))
            .collect();
        changed.retain(|c| by_value.contains(&(c.ty, c.method)));
        !changed.is_empty()
    });
    found
}

/// Whether the text seems to pass a literal `ty{..}` to a call.
fn passes(src: &str, ty: &str) -> bool {
    src.match_indices(ty).any(|(at, _)| {
        let after = src.get(at + ty.len()..);
        let before = src.get(..at).map(str::trim_end);
        after.is_some_and(|s| s.starts_with('{')) && before.is_some_and(|s| s.ends_with(['(', ',']))
    })
}

/// The type and name of version `v`'s methods whose receiver seems to be a
/// pointer, or a value.
fn methods<'f>(
    f: &'f FileAnalysis,
    v: usize,
    pointer: bool,
) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Method)
        .filter(move |e| {
            let text = src.get(e.span.clone());
            text.and_then(pointer_receiver) == Some(pointer)
        })
        .filter_map(|e| strip_dup_suffix(&e.name).split_once('.'))
}

/// Whether the receiver of the method with this text (and maybe a comment
/// before it) is a pointer; `None` if that is unclear.
fn pointer_receiver(text: &str) -> Option<bool> {
    let mut start = 0;
    let rest = text.split_inclusive('\n').find_map(|line| {
        let rest = text.get(start..)?.trim_start_matches([' ', '\t']);
        start += line.len();
        rest.strip_prefix("func")
    })?;
    let receiver = rest.trim_start().strip_prefix('(')?;
    Some(receiver.get(..receiver.find(')')?)?.contains('*'))
}

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    pkgs: [&'m Pkg<'a>; 4],
    /// The index of the first file that the merge did not change; `None` if
    /// those were not read. If they were, only arguments of methods count.
    unchanged: Option<usize>,
}

impl Merge<'_, '_> {
    /// Whether this pass judges the use at all.
    fn counts(&self, a: &Assign) -> bool {
        self.unchanged.is_none() || a.recv.is_some()
    }

    /// Whether file `i` is a `_test.go` file that the merge did not change:
    /// other files may not see what it declares.
    fn unchanged_test(&self, i: usize) -> bool {
        let path = self.files.get(i).and_then(|f| f.path);
        self.unchanged.is_some_and(|first| i >= first)
            && path.map_or(true, |p| p.ends_with("_test.go"))
    }

    /// The finding for the assignment of a `changed.ty` literal to `iface`, or
    /// its return or use as an argument as `iface`, if the merge broke it.
    /// `foreign`: in another package.
    fn judge(&self, changed: &Changed, iface: &str, foreign: bool) -> Option<Finding> {
        let &Changed { ty, method, side } = changed;
        let [base, _, _, merged] = self.pkgs;
        let changer = self.pkgs[side.version()];
        let user = self.pkgs[side.other().version()];
        // The files whose declarations the finding relies on.
        let mut relied = Vec::new();
        let mut embedding = false;
        for (v, pkg) in self.pkgs.iter().enumerate() {
            let (file, def) = pkg.only_type(ty)?;
            let (method_file, pointer) = pkg.only_method(ty, method)?;
            let Def::Plain { embeds } = def else {
                return None;
            };
            embedding |= embeds;
            if pointer != (v == side.version() || v == MERGED)
                || pkg.rebound.contains(ty)
                || pkg.rebound.contains(iface)
            {
                return None;
            }
            relied.extend([file, method_file]);
        }
        for pkg in [user, merged] {
            let (file, Def::Interface(listed)) = pkg.only_type(iface)? else {
                return None;
            };
            if !listed.contains(method) {
                return None;
            }
            relied.push(file);
        }
        // Otherwise the assignment may not have compiled before the merge.
        let (_, Def::Interface(listed)) = user.only_type(iface)? else {
            return None;
        };
        let by_value = |m: &&str| matches!(user.only_method(ty, m), Some((_, false)));
        if !listed.iter().all(by_value) {
            return None;
        }
        let of = |a: &&Assign| a.ty == ty && a.iface == iface;
        if changer.assigns.iter().any(|a| of(&a)) {
            return None;
        }
        // Other packages see no declarations of `_test.go` files.
        let in_test = |&i: &usize| {
            let path = self.files.get(i).and_then(|f| f.path);
            path.map_or(true, |p| p.ends_with("_test.go"))
        };
        if foreign
            && (embedding || changer.foreign.iter().any(|a| of(&a)) || relied.iter().any(in_test))
        {
            return None;
        }
        // Arguments are counted apart: one that became a `var` or a `return`
        // must not hide it.
        let in_file = |p: &Pkg, a: &Assign| {
            let same = p.uses(foreign).iter().filter(of);
            same.filter(|b| b.file == a.file && (b.kind == Kind::Arg) == (a.kind == Kind::Arg))
                .count()
        };
        let same = |p: &Pkg, a: &Assign| p.uses(foreign).iter().filter(|b| *b == a).count();
        let callable = |a: &Assign| {
            let declared = |p: &Pkg| {
                let clear = |i: usize| {
                    let file = self.files.get(i);
                    file.is_some_and(|f| !constrained(f)) && !self.unchanged_test(i)
                };
                let recv = a.recv.and_then(|ty| p.only_type(ty));
                // With the unchanged files, the type must be found.
                p.only_func(a.recv, a.name).is_some_and(|(i, _)| clear(i))
                    && recv.map_or(self.unchanged.is_none(), |(i, _)| clear(i))
            };
            // The changing side may have been broken by a call like this one.
            let doubt = a.recv.is_some() && changer.unclear.contains(&(a.name, a.ty));
            a.kind != Kind::Arg || (!doubt && declared(user) && declared(merged))
        };
        let added = merged.uses(foreign).iter().filter(of).find(|a| {
            self.counts(a)
                && !(a.kind != Kind::Var && embedding)
                && in_file(user, a) > in_file(base, a)
                && same(user, a) > same(base, a)
                && callable(a)
                && self.files.get(a.file).is_some_and(|f| !constrained(f))
        })?;
        if relied
            .iter()
            .any(|&i| self.unchanged_test(i) || self.files.get(i).map_or(true, |f| constrained(f)))
        {
            return None;
        }
        let through = match added.qualifier {
            "" => String::new(),
            package => format!("{package}."),
        };
        let value = match added.value.len() > MAX_SHOWN || added.value.contains('\n') {
            true => format!("{through}{ty}{{...}}"),
            false => added.value.to_string(),
        };
        let name = added.name;
        let added_as = match added.kind {
            Kind::Var => format!("added `var {name} {through}{iface} = {value}`"),
            Kind::Return => format!("made `{name}` return `{value}` as `{through}{iface}`"),
            Kind::Arg => {
                let of = added.recv.map(|ty| format!("{ty}.")).unwrap_or_default();
                format!("passed `{value}` to `{of}{name}` as `{through}{iface}`")
            }
        };
        Some(Finding {
            path: self.files.get(added.file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: format!("{ty}.{method}"),
            side: Some(side),
            message: format!(
                "{} gave `{ty}.{method}` a pointer receiver, so `{through}{ty}{{}}` no longer \
                 implements `{through}{iface}`, but {} {added_as}",
                side.name(),
                side.other().name(),
            ),
        })
    }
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

// -------------------------------------------------------------- Packages

/// What a type declaration says the type is.
enum Def<'a> {
    /// The methods it lists itself, without those of embedded interfaces.
    Interface(BTreeSet<&'a str>),
    /// A type literal that can have methods, and whether it is a struct that
    /// embeds another type.
    Plain { embeds: bool },
    /// An alias, a generic type, or a type named after another.
    Unknown,
}

/// How a literal is used as an interface.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `var name iface = ty{..}`.
    Var,
    /// The function or method `name` returns it as its only result.
    Return,
    /// An argument of a call of the function or method `name`.
    Arg,
}

/// A literal of the type `ty` that is used as the type `iface`.
#[derive(PartialEq, Eq)]
struct Assign<'a> {
    file: usize,
    /// The name of the import that `ty` and `iface` go through; empty in their
    /// own package.
    qualifier: &'a str,
    ty: &'a str,
    iface: &'a str,
    /// The type whose method `name` is, for an argument of a method.
    recv: Option<&'a str>,
    name: &'a str,
    value: &'a str,
    kind: Kind,
}

/// A top-level function or a method.
struct Func<'a> {
    file: usize,
    /// The type of each parameter, empty if it is not a plain name; `None` for
    /// a generic or variadic function.
    params: Option<Vec<&'a str>>,
}

/// A literal `ty{..}` as argument `index` of `count` in the call `func(..)` or
/// `recv.func(..)`.
struct Call<'a> {
    file: usize,
    /// The offset of the call.
    at: usize,
    /// `None` for a plain name. Otherwise the variable before the dot, which
    /// [`collect`] replaces by its type; empty if it is unclear.
    recv: Option<&'a str>,
    func: &'a str,
    ty: &'a str,
    value: &'a str,
    index: usize,
    count: usize,
}

/// What one version of the merge's files says in one package. Files are
/// indices.
#[derive(Default)]
struct Pkg<'a> {
    /// The types declared at the top level.
    types: BTreeMap<&'a str, Vec<(usize, Def<'a>)>>,
    /// (type, method) -> the files that declare it, and whether the receiver
    /// is a pointer.
    methods: BTreeMap<(&'a str, &'a str), Vec<(usize, bool)>>,
    /// The functions declared at the top level.
    funcs: BTreeMap<&'a str, Vec<Func<'a>>>,
    /// Type -> method -> its declarations.
    method_funcs: BTreeMap<&'a str, BTreeMap<&'a str, Vec<Func<'a>>>>,
    /// The method and the literal's type of the calls `x.method(ty{..})` that
    /// can't be judged.
    unclear: BTreeSet<(&'a str, &'a str)>,
    /// The calls that [`Pkg::resolve_calls`] has not looked at yet.
    calls: Vec<Call<'a>>,
    assigns: Vec<Assign<'a>>,
    /// Those of other packages, all with a `qualifier`.
    foreign: Vec<Assign<'a>>,
    /// The names of local types and type parameters.
    rebound: BTreeSet<&'a str>,
}

impl<'a> Pkg<'a> {
    /// The assignments in the package, or the `foreign` ones.
    fn uses(&self, foreign: bool) -> &[Assign<'a>] {
        match foreign {
            true => &self.foreign,
            false => &self.assigns,
        }
    }

    /// The only declaration of the type `name`: its file and what it is.
    fn only_type(&self, name: &str) -> Option<(usize, &Def<'a>)> {
        match self.types.get(name)?.as_slice() {
            [(file, def)] => Some((*file, def)),
            _ => None,
        }
    }

    /// The only declaration of a method: its file, and whether the receiver is
    /// a pointer.
    fn only_method(&self, ty: &str, name: &str) -> Option<(usize, bool)> {
        match self.methods.get(&(ty, name))?.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// The only declaration of a function, or of a method of the type `recv`,
    /// with clear parameters: its file, and the types of the parameters.
    fn only_func(&self, recv: Option<&str>, name: &str) -> Option<(usize, &[&'a str])> {
        let declared = match recv {
            None => self.funcs.get(name),
            Some(ty) => self.method_funcs.get(ty)?.get(name),
        };
        match declared?.as_slice() {
            [only] => Some((only.file, only.params.as_deref()?)),
            _ => None,
        }
    }

    /// Whether `recv` is the name of one type of the package, as far as the
    /// merge's files tell. An embedded type's methods are not looked for.
    fn clear_receiver(&self, recv: &str) -> bool {
        !self.rebound.contains(recv)
            && (!self.types.contains_key(recv)
                || matches!(self.only_type(recv), Some((_, Def::Plain { .. }))))
    }

    /// Turn the calls of the package's own functions and methods into
    /// assignments to the parameters; call this once every file is added.
    fn resolve_calls(&mut self) {
        for call in std::mem::take(&mut self.calls) {
            let clear = match call.recv {
                None => !self.rebound.contains(call.func),
                Some(recv) => self.clear_receiver(recv),
            };
            let param = self
                .only_func(call.recv, call.func)
                .filter(|(_, params)| clear && params.len() == call.count)
                .and_then(|(_, params)| params.get(call.index).copied());
            let Some(iface) = param else {
                if call.recv.is_some() {
                    self.unclear.insert((call.func, call.ty));
                }
                continue;
            };
            if iface.is_empty() || iface == call.ty {
                continue;
            }
            self.assigns.push(Assign {
                file: call.file,
                qualifier: "",
                ty: call.ty,
                iface,
                recv: call.recv,
                name: call.func,
                value: call.value,
                kind: Kind::Arg,
            });
        }
    }

    /// Add what `node` of file `file` declares.
    fn add(&mut self, node: Node, src: &'a str, file: usize) {
        match node.kind() {
            "type_spec" | "type_alias" => {
                let Some(name) = node_field(node, "name", src) else {
                    return;
                };
                let outer = node.parent().and_then(|n| n.parent());
                if outer.is_some_and(|n| n.kind() == "source_file") {
                    let defs = self.types.entry(name).or_default();
                    defs.push((file, def(node, src)));
                } else {
                    self.rebound.insert(name);
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                self.rebound.extend(names.filter_map(|n| text(n, src)));
            }
            "method_declaration" => {
                if let Some((ty, method, pointer)) = method(node, src) {
                    let at = self.methods.entry((ty, method)).or_default();
                    at.push((file, pointer));
                    let params = params(node, src);
                    let all = self.method_funcs.entry(ty).or_default();
                    all.entry(method).or_default().push(Func { file, params });
                } else if let Some(receiver) = node.child_by_field_name("receiver") {
                    // The arguments of `func (b *Box[T])` are type parameters.
                    let mut todo = vec![receiver];
                    while let Some(n) = todo.pop() {
                        if n.kind() == "type_identifier" {
                            self.rebound.extend(text(n, src));
                        }
                        todo.extend(children(n));
                    }
                }
            }
            "function_declaration" => {
                if let Some(name) = node_field(node, "name", src) {
                    let params = params(node, src);
                    let all = self.funcs.entry(name).or_default();
                    all.push(Func { file, params });
                }
            }
            "call_expression" => {
                self.add_calls(node, src, file);
            }
            "var_spec" => {
                self.add_assigns(node, src, file);
            }
            "return_statement" => {
                self.add_return(node, src, file);
            }
            _ => {}
        }
    }

    /// Add the variables of a `var_spec` that get a literal; `None` if it has
    /// no plain type name or no value for each name.
    fn add_assigns(&mut self, spec: Node, src: &'a str, file: usize) -> Option<()> {
        let iface = spec.child_by_field_name("type")?;
        if iface.kind() != "type_identifier" {
            return None;
        }
        let iface = text(iface, src)?;
        let mut c = spec.walk();
        let names: Vec<Node> = spec.children_by_field_name("name", &mut c).collect();
        let names: Vec<Node> = names.into_iter().filter(|n| n.is_named()).collect();
        let values = children(spec.child_by_field_name("value")?);
        if names.len() != values.len() {
            return None;
        }
        for (name, value) in names.into_iter().zip(values) {
            let value = unwrapped(value);
            let Some(ty) = value.child_by_field_name("type") else {
                continue;
            };
            if value.kind() == "composite_literal" && ty.kind() == "type_identifier" {
                self.assigns.push(Assign {
                    file,
                    qualifier: "",
                    ty: text(ty, src)?,
                    iface,
                    recv: None,
                    name: text(name, src)?,
                    value: text(value, src)?,
                    kind: Kind::Var,
                });
            }
        }
        Some(())
    }

    /// Add a `return` of one literal; `None` for any other value, in a function
    /// literal, or if the function's result is not one plain type name.
    fn add_return(&mut self, stmt: Node, src: &'a str, file: usize) -> Option<()> {
        let list = only(stmt)?;
        if list.kind() != "expression_list" {
            return None;
        }
        let value = unwrapped(only(list)?);
        if value.kind() != "composite_literal" {
            return None;
        }
        let ty = value.child_by_field_name("type")?;
        if ty.kind() != "type_identifier" {
            return None;
        }
        let mut func = stmt.parent()?;
        while !matches!(func.kind(), "function_declaration" | "method_declaration") {
            if func.kind() == "func_literal" {
                return None;
            }
            func = func.parent()?;
        }
        let mut iface = func.child_by_field_name("result")?;
        if iface.kind() == "parameter_list" {
            let param = only(iface)?;
            let mut c = param.walk();
            if param.kind() != "parameter_declaration"
                || param.children_by_field_name("name", &mut c).count() > 1
            {
                return None;
            }
            iface = param.child_by_field_name("type")?;
        }
        if iface.kind() != "type_identifier" {
            return None;
        }
        self.assigns.push(Assign {
            file,
            qualifier: "",
            ty: text(ty, src)?,
            iface: text(iface, src)?,
            recv: None,
            name: node_field(func, "name", src)?,
            value: text(value, src)?,
            kind: Kind::Return,
        });
        Some(())
    }

    /// Add the literals among the arguments of a call; `None` if it is not a
    /// plain call of a plain name or of a method.
    fn add_calls(&mut self, call: Node, src: &'a str, file: usize) -> Option<()> {
        let func = call.child_by_field_name("function")?;
        if call.child_by_field_name("type_arguments").is_some() {
            return None;
        }
        let (recv, func) = match func.kind() {
            "identifier" => (None, text(func, src)?),
            "selector_expression" => {
                let of = func.child_by_field_name("operand")?;
                let of = Some(of).filter(|n| n.kind() == "identifier");
                let var = of.and_then(|n| text(n, src)).unwrap_or_default();
                (Some(var), node_field(func, "field", src)?)
            }
            _ => return None,
        };
        let args = children(call.child_by_field_name("arguments")?);
        if args.iter().any(|a| a.kind() == "variadic_argument") {
            return None;
        }
        let count = args.len();
        for (index, arg) in args.into_iter().enumerate() {
            let value = unwrapped(arg);
            let Some(ty) = value.child_by_field_name("type") else {
                continue;
            };
            if value.kind() == "composite_literal" && ty.kind() == "type_identifier" {
                self.calls.push(Call {
                    file,
                    at: call.start_byte(),
                    recv,
                    func,
                    ty: text(ty, src)?,
                    value: text(value, src)?,
                    index,
                    count,
                });
            }
        }
        Some(())
    }
}

/// The packages of one directory in version `v`, by name; `None` if a file
/// can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<BTreeMap<&'a str, Pkg<'a>>> {
    let mut pkgs: BTreeMap<&'a str, Pkg<'a>> = BTreeMap::new();
    for (i, f) in files.iter().enumerate() {
        let tree = f.tree(v)?;
        let src = f.src[v];
        let Some(name) = package_name(tree.root_node(), src) else {
            continue; // No such file in this version.
        };
        let pkg = pkgs.entry(name).or_default();
        walk(&tree, |node| pkg.add(node, src, i));
        if pkg.calls.iter().any(|c| c.file == i) {
            let scan = GoUses::new(&tree, src, "");
            pkg.calls
                .retain(|c| c.file != i || c.recv.is_some() || !hidden(&scan, c.at, c.func));
            let mut types = None;
            for call in pkg.calls.iter_mut().filter(|c| c.file == i) {
                if let Some(var) = call.recv {
                    let types = types.get_or_insert_with(|| local_types(&tree, src));
                    call.recv = Some(type_of(&scan, types, call.at, var).unwrap_or_default());
                }
            }
        }
    }
    pkgs.values_mut().for_each(Pkg::resolve_calls);
    Some(pkgs)
}

/// Whether a declaration in the file hides the package's or the import's
/// `name` at the offset `at`.
fn hidden(scan: &GoUses, at: usize, name: &str) -> bool {
    let bindings = scan.bindings.get(name);
    bindings.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
}

/// The local variables of a file whose type is clear: the name and where its
/// scope starts, as in [`GoUses::bindings`], and the `S` of `S` or `*S`.
type LocalTypes<'a> = BTreeMap<(&'a str, usize), &'a str>;

/// The type of the variable `var` at the offset `at`, if exactly one
/// declaration of the name is visible there, and its type is clear.
fn type_of<'a>(scan: &GoUses, types: &LocalTypes<'a>, at: usize, var: &'a str) -> Option<&'a str> {
    let mut visible = scan.bindings.get(var)?.iter();
    let binding = visible.find(|b| b.range.contains(&at))?;
    if visible.any(|b| b.range.contains(&at)) {
        return None;
    }
    types.get(&(var, binding.range.start)).copied()
}

/// The parameters, receivers and variables with a clear type. A package-level
/// variable is never found by its scope, which starts at 0.
fn local_types<'a>(tree: &tree_sitter::Tree, src: &'a str) -> LocalTypes<'a> {
    let mut types = LocalTypes::new();
    walk(tree, |node| match node.kind() {
        "function_declaration" | "method_declaration" | "func_literal" => {
            let Some(body) = node.child_by_field_name("body") else {
                return;
            };
            let lists = ["receiver", "parameters"].map(|f| node.child_by_field_name(f));
            for param in lists.into_iter().flatten().flat_map(children) {
                if param.kind() == "parameter_declaration" {
                    let ty = param.child_by_field_name("type");
                    if let Some(ty) = ty.and_then(|t| pointed(t, src)) {
                        let names = names(param, src).into_iter().flatten();
                        types.extend(names.map(|name| ((name, body.start_byte()), ty)));
                    }
                }
            }
        }
        "var_spec" | "short_var_declaration" => {
            let (names, values) = match node.kind() {
                "var_spec" => (names(node, src), node.child_by_field_name("value")),
                _ => {
                    let left = node.child_by_field_name("left").map(children);
                    let left = left.unwrap_or_default().into_iter();
                    let names = left.map(|n| text(n, src)).collect();
                    (names, node.child_by_field_name("right"))
                }
            };
            let found: Vec<Option<&str>> = match node.child_by_field_name("type") {
                Some(ty) => vec![pointed(ty, src); names.len()],
                None => {
                    let values = values.map(children).unwrap_or_default().into_iter();
                    values.map(|v| literal_type(v, src)).collect()
                }
            };
            if names.len() == found.len() {
                let typed = names.into_iter().zip(found);
                types.extend(typed.filter_map(|(n, ty)| Some(((n?, node.end_byte()), ty?))));
            }
        }
        _ => {}
    });
    types
}

/// The names that a parameter or a `var_spec` declares.
fn names<'a>(node: Node, src: &'a str) -> Vec<Option<&'a str>> {
    let mut c = node.walk();
    node.children_by_field_name("name", &mut c)
        .filter(|n| n.is_named())
        .map(|n| text(n, src))
        .collect()
}

/// The `S` of the type `S` or `*S`.
fn pointed<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    let ty = match ty.kind() {
        "pointer_type" => only(ty)?,
        _ => ty,
    };
    (ty.kind() == "type_identifier").then(|| text(ty, src))?
}

/// The `S` of the value `S{..}` or `&S{..}`.
fn literal_type<'a>(value: Node, src: &'a str) -> Option<&'a str> {
    let mut value = unwrapped(value);
    if value.kind() == "unary_expression" && node_field(value, "operator", src) == Some("&") {
        value = unwrapped(value.child_by_field_name("operand")?);
    }
    let ty = value.child_by_field_name("type")?;
    let plain = value.kind() == "composite_literal" && ty.kind() == "type_identifier";
    plain.then(|| text(ty, src))?
}

/// The name in the file's `package` clause.
fn package_name<'a>(root: Node, src: &'a str) -> Option<&'a str> {
    let clause = children(root)
        .into_iter()
        .find(|n| n.kind() == "package_clause")?;
    text(only(clause)?, src)
}

/// The variables in version `v` of `f`, file `file` of the merge, that are
/// declared with an interface of the package `package`, imported from exactly
/// `path`, and a literal of a type of it. `None` if that is unclear.
fn foreign_assigns<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    file: usize,
    path: &str,
    package: &'a str,
    opaque: &[&str],
) -> Option<Vec<Assign<'a>>> {
    let src = f.src[v];
    if !src.contains(path) || !src.contains("var") {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let importer = package_name(tree.root_node(), src)?;
    if opaque.iter().any(|t| in_package(t, importer)) {
        return None;
    }
    let mut locals = Vec::new();
    let mut found = Vec::new();
    // Only for the names of type parameters, which `GoUses` leaves out.
    let mut names = Pkg::default();
    walk(&tree, |node| match node.kind() {
        "import_spec" => {
            let imported = node_field(node, "path", src);
            if imported.map(|p| p.trim_matches(['"', '`'])) == Some(path) {
                let local = node_field(node, "name", src).unwrap_or(package);
                if !matches!(local, "." | "_") {
                    locals.push(local);
                }
            }
        }
        "var_spec" => {
            let uses = qualified_assigns(node, src, file).unwrap_or_default();
            found.extend(uses.into_iter().map(|a| (node.start_byte(), a)));
        }
        "type_parameter_declaration" | "method_declaration" => names.add(node, src, file),
        _ => {}
    });
    found.retain(|(_, a)| locals.contains(&a.qualifier) && !names.rebound.contains(a.qualifier));
    if found.is_empty() {
        return Some(Vec::new());
    }
    let scan = GoUses::new(&tree, src, "");
    found.retain(|(at, a)| !hidden(&scan, *at, a.qualifier));
    Some(found.into_iter().map(|(_, a)| a).collect())
}

/// The variables of a `var_spec` like `x a.I = a.C{}`; `None` if it has no such
/// type or no value for each name.
fn qualified_assigns<'a>(spec: Node, src: &'a str, file: usize) -> Option<Vec<Assign<'a>>> {
    let (qualifier, iface) = qualified(spec.child_by_field_name("type")?, src)?;
    let mut c = spec.walk();
    let names: Vec<Node> = spec
        .children_by_field_name("name", &mut c)
        .filter(|n| n.is_named())
        .collect();
    let values = children(spec.child_by_field_name("value")?);
    if names.len() != values.len() {
        return None;
    }
    let assign = |(name, value): (Node, Node)| {
        let value = unwrapped(value);
        if value.kind() != "composite_literal" || !names_its_fields(value, src) {
            return None;
        }
        let (package, ty) = qualified(value.child_by_field_name("type")?, src)?;
        (package == qualifier).then_some(Assign {
            file,
            qualifier,
            ty,
            iface,
            recv: None,
            name: text(name, src)?,
            value: text(value, src)?,
            kind: Kind::Var,
        })
    };
    Some(names.into_iter().zip(values).filter_map(assign).collect())
}

/// The package and the name of an exported type `a.T`.
fn qualified<'a>(ty: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    if ty.kind() != "qualified_type" {
        return None;
    }
    let name = node_field(ty, "name", src)?;
    let package = node_field(ty, "package", src)?;
    name.starts_with(char::is_uppercase)
        .then_some((package, name))
}

/// Whether a literal is empty or has only exported fields with their names:
/// another package may not be able to write any other one.
fn names_its_fields(literal: Node, src: &str) -> bool {
    let exported = |element: Node| {
        let mut key = children(element).into_iter().next()?;
        if key.kind() == "literal_element" {
            key = only(key)?;
        }
        let name = text(key, src)?;
        let named = element.kind() == "keyed_element" && key.kind() == "identifier";
        Some(named && name.starts_with(char::is_uppercase))
    };
    literal.child_by_field_name("body").is_some_and(|body| {
        let mut elements = children(body).into_iter();
        elements.all(|e| exported(e) == Some(true))
    })
}

/// What a `type_spec` or a `type_alias` declares.
fn def<'a>(spec: Node, src: &'a str) -> Def<'a> {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return Def::Unknown;
    }
    let Some(ty) = spec.child_by_field_name("type") else {
        return Def::Unknown;
    };
    match ty.kind() {
        "interface_type" => Def::Interface(
            children(ty)
                .into_iter()
                .filter(|n| n.kind() == "method_elem")
                .filter_map(|n| node_field(n, "name", src))
                .collect(),
        ),
        "struct_type" => Def::Plain {
            embeds: children(ty).into_iter().flat_map(children).any(|f| {
                f.kind() == "field_declaration" && f.child_by_field_name("name").is_none()
            }),
        },
        "map_type" | "slice_type" | "array_type" | "function_type" | "channel_type" => {
            Def::Plain { embeds: false }
        }
        _ => Def::Unknown,
    }
}

/// The type of each parameter of a function, empty if it is not a plain name.
/// `None` if the function is generic or variadic, or its parameters are unclear.
fn params<'a>(func: Node, src: &'a str) -> Option<Vec<&'a str>> {
    if func.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut types = Vec::new();
    let (mut named, mut unnamed) = (false, false);
    for param in children(func.child_by_field_name("parameters")?) {
        if param.kind() != "parameter_declaration" {
            return None;
        }
        let ty = param.child_by_field_name("type")?;
        let ty = match ty.kind() {
            "type_identifier" => text(ty, src)?,
            _ => "",
        };
        let mut c = param.walk();
        let names = param.children_by_field_name("name", &mut c);
        let names = names.filter(|n| n.is_named()).count();
        named |= names > 0;
        unnamed |= names == 0;
        types.extend(std::iter::repeat(ty).take(names.max(1)));
    }
    (!(named && unnamed)).then_some(types)
}

/// The receiver's type, the name, and whether the receiver is a pointer;
/// `None` for a receiver that is not a plain type name.
fn method<'a>(decl: Node, src: &'a str) -> Option<(&'a str, &'a str, bool)> {
    let name = text(decl.child_by_field_name("name")?, src)?;
    let param = only(decl.child_by_field_name("receiver")?)?;
    if param.kind() != "parameter_declaration" {
        return None;
    }
    let mut ty = param.child_by_field_name("type")?;
    let mut pointer = false;
    loop {
        match ty.kind() {
            "type_identifier" => return Some((text(ty, src)?, name, pointer)),
            "parenthesized_type" => {}
            "pointer_type" if !pointer => pointer = true,
            _ => return None,
        }
        ty = only(ty)?;
    }
}

/// The named children, without comments.
fn children(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    node.named_children(&mut c)
        .filter(|n| n.kind() != "comment")
        .collect()
}

/// The only named child.
fn only(node: Node) -> Option<Node> {
    match children(node).as_slice() {
        [child] => Some(*child),
        _ => None,
    }
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn a_pointer_receiver_is_seen_in_the_text() {
        for (text, want) in [
            ("func (c *C) Do() {}", Some(true)),
            ("func (*C) Do() {}", Some(true)),
            ("func (c C) Do(p *int) {}", Some(false)),
            ("// Do does (*C) things.\nfunc (c C) Do() {}", Some(false)),
            ("func (\n\tc *C,\n) Do() {}", Some(true)),
            ("func(c *C) Do() {}", Some(true)),
            ("func (c", None),
            ("func", None),
            ("é\n", None),
            ("", None),
        ] {
            assert_eq!(pointer_receiver(text), want, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        cost_in(["a/a.go", "a/b.go"], &Default::default(), files)
    }

    /// [`cost`] of files at these `paths`, in these `modules`.
    fn cost_in(paths: [&str; 2], modules: &GoModules, files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(paths)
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
        let peak = reparsed::peak_of(|| run(&files, &[], modules, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_receiver_became_a_pointer() {
        const VALUE: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                             func (c C) Do() {}\n";
        const USE: &str = "package a\n\nvar X I = C{}\n";
        let pointer = VALUE.replace("(c C)", "(c *C)");
        let edited = VALUE.replace("Do() {}", "Do() { _ = c.n }");
        let more = format!("{VALUE}\nfunc (c *C) More() {{}}\n");
        let used = ["", "", USE, USE];
        let changed = [VALUE, &pointer, VALUE, &pointer];
        let returned = "package a\n\nfunc New() I { return C{} }\n";
        let returns = ["", "", returned, returned];
        let passed = "package a\n\nfunc use(i I) {}\n\nfunc f() { use(C{}) }\n";
        let passes = ["", "", passed, passed];
        let method = "package a\n\ntype S struct{}\n\nfunc (S) Use(i I) {}\n\n\
                      func f(s S) { s.Use(C{}) }\n";
        let to_method = ["", "", method, method];
        let neither = "package a\n\nfunc f() { _ = C{} }\n";
        assert_eq!(cost(&[changed, used]), (1, true));
        assert_eq!(cost(&[changed, returns]), (1, true));
        assert_eq!(cost(&[changed, passes]), (1, true));
        assert_eq!(cost(&[changed, to_method]), (1, true));
        for (name, files) in [
            ("an edited body", [[VALUE, &edited, VALUE, &edited], used]),
            (
                "an edited body and a return",
                [[VALUE, &edited, VALUE, &edited], returns],
            ),
            (
                "an edited body and an argument",
                [[VALUE, &edited, VALUE, &edited], passes],
            ),
            (
                "an edited body and an argument of a method",
                [[VALUE, &edited, VALUE, &edited], to_method],
            ),
            (
                "an argument of a method on the same side",
                [changed, ["", method, "", method]],
            ),
            ("a new pointer method", [[VALUE, &more, VALUE, &more], used]),
            (
                "no `var`, `return` or argument added",
                [changed, ["", "", neither, neither]],
            ),
            ("a use on the same side", [changed, ["", USE, "", USE]]),
            (
                "a return on the same side",
                [changed, ["", returned, "", returned]],
            ),
            (
                "an argument on the same side",
                [changed, ["", passed, "", passed]],
            ),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn trees_of_other_packages_are_read_only_after_a_receiver_became_a_pointer() {
        const VALUE: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                             func (c C) Do() {}\n";
        const USE: &str = "package b\n\nimport \"m/a\"\n\nvar X a.I = a.C{}\n";
        let modules: GoModules = [(); 4].map(|()| vec![("", "m")]);
        let cost = |files: [[&str; 4]; 2]| cost_in(["a/a.go", "b/b.go"], &modules, &files);
        let pointer = VALUE.replace("(c C)", "(c *C)");
        let edited = VALUE.replace("Do() {}", "Do() { _ = c.n }");
        let changed = [VALUE, &pointer, VALUE, &pointer];
        let used = ["", "", USE, USE];
        let neither = "package b\n\nimport \"m/a\"\n\nfunc f() { _ = a.C{} }\n";
        let other = USE.replace("m/a", "x/a");
        assert_eq!(cost([changed, used]), (1, true));
        for (name, files) in [
            ("an edited body", [[VALUE, &edited, VALUE, &edited], used]),
            ("a use on the same side", [changed, ["", USE, "", USE]]),
            ("no `var` added", [changed, ["", "", neither, neither]]),
            ("another import", [changed, ["", "", &other, &other]]),
        ] {
            assert_eq!(cost(files), (0, false), "{name}");
        }
        let unknown = cost_in(["a/a.go", "b/b.go"], &Default::default(), &[changed, used]);
        assert_eq!(unknown, (0, false), "no module");
    }
    /// The files of `b/` that the merge did not change.
    struct Repo<'t> {
        /// `None` for a file that can't be read.
        files: Vec<(&'t str, Option<String>)>,
        /// Whether the directory can be listed.
        listed: bool,
        /// How many texts `read` leaves out.
        short: usize,
        /// The calls of `files_in` and of `read`.
        calls: std::cell::Cell<(usize, usize)>,
    }

    impl RepoFiles for Repo<'_> {
        fn files_in(&self, dir: &str) -> Option<Vec<String>> {
            let (lists, reads) = self.calls.get();
            self.calls.set((lists + 1, reads));
            assert_eq!(dir, "b");
            let paths = self.files.iter().map(|(path, _)| path.to_string());
            self.listed.then(|| paths.collect())
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            let (lists, reads) = self.calls.get();
            self.calls.set((lists, reads + 1));
            let text = |path: &String| {
                assert!(path.ends_with(".go"), "{path}");
                let file = self.files.iter().find(|(p, _)| p == path);
                file.and_then(|(_, text)| text.clone())
            };
            let wanted = paths.len().saturating_sub(self.short);
            paths.iter().take(wanted).map(text).collect()
        }
    }

    /// The files `path` of `package b` with these bodies.
    fn repo<'t>(files: &[(&'t str, &str)]) -> Repo<'t> {
        let text = |body: &str| Some(format!("package b\n\n{body}\n"));
        Repo {
            files: files.iter().map(|(p, body)| (*p, text(body))).collect(),
            listed: true,
            short: 0,
            calls: Default::default(),
        }
    }

    /// A file in base, on the side that changes the receiver and on the other
    /// side; one of the last two is the same as base or as the other.
    type Sides<'t> = (&'t str, [&'t str; 3]);

    const I: &str = "type I interface{ A() }";
    const S: &str = "type S struct{}\n\nfunc (S) Use(i I) { i.A() }";
    const H: &str = "package b\n\ntype C struct{}\n\nfunc (c C) A() {}\n";
    const H_POINTER: &str = "package b\n\ntype C struct{}\n\nfunc (c *C) A() {}\n";
    const B: &str = "package b\n\nfunc Z() int { return 0 }\n";
    const B_USE: &str = "package b\n\nfunc Z() int {\n\ts := S{}\n\ts.Use(C{})\n\treturn 0\n}\n";
    const BEAD: [Sides; 2] = [("b/h.go", [H, H_POINTER, H]), ("b/b.go", [B, B, B_USE])];

    /// The findings with `repo` when `side` changes the receiver, and the calls
    /// of the repository.
    fn with_repo(files: &[Sides], repo: &Repo, side: MergeSide) -> (Vec<Finding>, (usize, usize)) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|&(path, [base, changer, user])| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changer, user),
                    MergeSide::Theirs => (user, changer),
                };
                let merged = if changer == base { user } else { changer };
                assert!(user == base || user == merged, "{path}");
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
        repo.calls.set((0, 0));
        let mut out = Vec::new();
        run_in(&files, &[], &Default::default(), Some(repo), &mut out);
        (out, repo.calls.get())
    }

    const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

    /// One finding on `s.Use(C{})`, in both side orders.
    fn found_in_repo(name: &str, files: &[Sides], repo: &Repo) {
        for side in SIDES {
            let (found, calls) = with_repo(files, repo, side);
            let message = format!(
                "{} gave `C.A` a pointer receiver, so `C{{}}` no longer implements `I`, but {} \
                 passed `C{{}}` to `S.Use` as `I`",
                side.name(),
                side.other().name()
            );
            let want = Finding {
                path: Some("b/b.go".to_string()),
                kind: FindingKind::MissingField,
                symbol: "C.A".to_string(),
                side: Some(side),
                message,
            };
            assert_eq!(found, [want], "{name} ({side:?})");
            assert_eq!(calls, (1, 1), "{name} ({side:?})");
        }
    }

    /// No finding in either side order, with these calls of the repository.
    fn quiet_in_repo(name: &str, files: &[Sides], repo: &Repo, calls: (usize, usize)) {
        for side in SIDES {
            assert_eq!(
                with_repo(files, repo, side),
                (vec![], calls),
                "{name} ({side:?})"
            );
        }
    }

    #[test]
    fn a_method_in_an_unchanged_file_is_reported() {
        let both = format!("{I}\n\n{S}");
        let mut holder = repo(&[("b/i.go", &both)]);
        holder.files.push(("b/notes.txt", None));
        found_in_repo("the bead's case", &BEAD, &holder);
        // Those of the merge may be listed too, but are not read again.
        holder.files.extend([("b/b.go", None), ("b/h.go", None)]);
        found_in_repo("changed files are listed", &BEAD, &holder);
        found_in_repo("two files", &BEAD, &repo(&[("b/i.go", I), ("b/s.go", S)]));
        // The rest is in a file that the merge changed.
        let [h, b] = BEAD;
        for (name, changed, unchanged) in [("only `I`", S, I), ("only `S` and `Use`", I, S)] {
            let old = format!("package b\n\n{changed}\n");
            let new = format!("{old}\nfunc more() {{}}\n");
            let files = [h, b, ("b/c.go", [old.as_str(), &old, &new])];
            found_in_repo(name, &files, &repo(&[("b/i.go", unchanged)]));
        }
        let value = format!("package b\n\n{both}\n\nfunc (c C) A() {{}}\n");
        let pointer = value.replace("(c C)", "(c *C)");
        let files = [("b/h.go", [value.as_str(), &pointer, &value]), b];
        found_in_repo("only `C`", &files, &repo(&[("b/c.go", "type C struct{}")]));
    }

    #[test]
    fn unchanged_files_are_read_only_for_a_literal_passed_to_a_method() {
        let holder = repo(&[("b/i.go", &format!("{I}\n\n{S}"))]);
        let [h, b] = BEAD;
        let edited = H.replace("A() {}", "A() { _ = 1 }");
        let pointer = B_USE.replace("C{}", "&C{}");
        let value = B_USE.replace("s.Use(C{})", "_, _ = s, C{}");
        for (name, files) in [
            ("an edited body", [("b/h.go", [H, &edited, H]), b]),
            ("a pointer", [h, ("b/b.go", [B, B, &pointer])]),
            ("not an argument", [h, ("b/b.go", [B, B, &value])]),
            ("one side did both", [h, ("b/b.go", [B, B_USE, B])]),
        ] {
            quiet_in_repo(name, &files, &holder, (0, 0));
        }
    }

    #[test]
    fn a_finding_is_not_repeated_with_the_unchanged_files() {
        let [_, b] = BEAD;
        let value = format!("{H}\n{I}\n");
        let changed = value.replace("(c C)", "(c *C)");
        let user = format!("{B_USE}\nvar X I = C{{}}\n");
        let files = [
            ("b/h.go", [value.as_str(), &changed, &value]),
            (b.0, [B, B, &user]),
        ];
        for side in SIDES {
            let (found, calls) = with_repo(&files, &repo(&[("b/s.go", S)]), side);
            assert_eq!(calls, (1, 1));
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(
                found[0].message.contains("added `var X I = C{}`"),
                "{found:?}"
            );
        }
    }

    #[test]
    fn an_unchanged_file_that_cannot_be_read_is_quiet() {
        let both = format!("{I}\n\n{S}");
        let with = |more: Option<String>| {
            let mut repo = repo(&[("b/i.go", &both)]);
            repo.files.push(("b/x.go", more));
            repo
        };
        let clear = with(Some("package b\n".to_string()));
        found_in_repo("control", &BEAD, &clear);
        let unlisted = Repo {
            listed: false,
            ..with(Some("package b\n".to_string()))
        };
        quiet_in_repo("not listed", &BEAD, &unlisted, (1, 0));
        let short = Repo { short: 1, ..clear };
        quiet_in_repo("a text is missing", &BEAD, &short, (1, 1));
        let big = format!("package b\n{}", "// pad\n".repeat(MAX_FILE_BYTES / 7 + 1));
        for (name, more) in [
            ("not read", None),
            ("a syntax error", Some("package b\n\nfunc {\n".to_string())),
            ("no package", Some("// nothing\n".to_string())),
            ("too large", Some(big)),
        ] {
            quiet_in_repo(name, &BEAD, &with(more), (1, 1));
        }
        quiet_in_repo("nothing there", &BEAD, &repo(&[]), (1, 0));
    }

    #[test]
    fn unchanged_files_that_make_a_name_unclear_are_quiet() {
        let both = format!("{I}\n\n{S}");
        for more in [
            // Declared twice.
            I,
            "type S struct{}",
            "func (S) Use(i I) {}",
            "type C struct{}",
            "func (c C) A() {}",
            // A local type or a type parameter of the name.
            "func f() { type I int }",
            "func f() { type S int }",
            "func f() { type C int }",
            "func f[I any]() {}",
            "func f[S any]() {}",
            "func f[C any]() {}",
            // The changing side was broken before the merge.
            "func old(s S) { s.Use(C{}) }",
            "func old() { S{}.Use(C{}) }",
            "var _ I = C{}",
            "func old() I { return C{} }",
        ] {
            let repo = repo(&[("b/i.go", &both), ("b/x.go", more)]);
            quiet_in_repo(more, &BEAD, &repo, (1, 1));
        }
        for decl in [
            "type B struct{}\n\nfunc (B) Use(i I) {}\n\ntype S struct{ B }",
            "type A struct{}\n\nfunc (A) Use(i I) {}\n\ntype B struct{}\n\n\
             func (B) Use(i I) {}\n\ntype S struct {\n\tA\n\tB\n}",
            "type S[T any] struct{}\n\nfunc (S[T]) Use(i I) {}",
            "type S struct{}\n\nfunc (S) Use(i ...I) {}",
            "type S struct{}\n\nfunc (S) Use(i any) {}",
            "type S struct{}\n\nfunc (S) Use(i *I) {}",
            "type T struct{}\n\ntype S = T\n\nfunc (S) Use(i I) {}",
            "type S interface{ Use(i I) }",
            // The type is not found.
            "func (S) Use(i I) {}",
        ] {
            let repo = repo(&[("b/i.go", I), ("b/s.go", decl)]);
            quiet_in_repo(decl, &BEAD, &repo, (1, 1));
        }
        let decl = "type J interface{ B() }\n\ntype I interface{}";
        quiet_in_repo(
            "no method",
            &BEAD,
            &repo(&[("b/i.go", decl), ("b/s.go", S)]),
            (1, 1),
        );
    }

    #[test]
    fn a_type_in_an_unchanged_file_that_embeds_another_is_quiet() {
        let value = format!("package b\n\n{I}\n\n{S}\n\nfunc (c C) A() {{}}\n");
        let pointer = value.replace("(c C)", "(c *C)");
        let files = [("b/h.go", [value.as_str(), &pointer, &value]), BEAD[1]];
        for embedded in ["B", "*B"] {
            let decl =
                format!("type B struct{{}}\n\nfunc (B) A() {{}}\n\ntype C struct{{ {embedded} }}");
            quiet_in_repo(embedded, &files, &repo(&[("b/c.go", &decl)]), (1, 1));
        }
    }

    #[test]
    fn unchanged_files_outside_the_build_or_package_are_quiet() {
        let (ty, method) = S.split_once("\n\n").unwrap();
        // Each part in turn is in the file that some builds leave out.
        for part in 0..3 {
            for (path, tag) in [
                ("b/x_linux.go", ""),
                ("b/x_test.go", ""),
                ("b/x.go", "//go:build linux\n\n"),
            ] {
                let parts = [I, ty, method];
                let mut repo = repo(&[
                    ("b/0.go", parts[0]),
                    ("b/1.go", parts[1]),
                    ("b/2.go", parts[2]),
                ]);
                repo.files[part] = (path, Some(format!("{tag}package b\n\n{}\n", parts[part])));
                let name = format!("{} in {path} {tag:?}", parts[part]);
                quiet_in_repo(&name, &BEAD, &repo, (1, 1));
            }
        }
        let other = Repo {
            files: vec![("b/i.go", Some(format!("package b_test\n\n{I}\n\n{S}\n")))],
            ..repo(&[])
        };
        quiet_in_repo("another package", &BEAD, &other, (1, 1));
    }
}
