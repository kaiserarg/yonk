//! Part of check 5, [`FindingKind::MissingField`]: one side adds a method to
//! a Go interface, the other adds a type with an assertion that it implements
//! that interface (`var _ I = T{}`, `&T{}` or `(*T)(nil)`), or a function that
//! returns it as one, written for the old method set. Git merges this cleanly,
//! but the result does not compile.
//!
//! # What counts
//!
//! Go interfaces are implicit, so only two explicit uses are judged: a
//! package-level assertion, and a `return T{}` (or `&T{}`, `(*T)(nil)`) from a
//! function or method whose only result is `I`. The type and the interface must
//! both be declared, in full, by the merge's files of one package (a directory
//! and a package name).
//!
//! The check can't see the files of the package that the merge left alone, and
//! one of them may define the method. So the type must be new: base declares
//! no `T` in the merge's files, and an unchanged file can't have a method of a
//! type that base lacks.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: embedded fields and interfaces, type parameters, aliases of the type,
//! names declared twice, build constraints (another file may declare the
//! interface again), `//go:generate` (it may write the method), and a file
//! without a path (its package is unknown). A return is also left out in a
//! file that uses cgo and in a directory that the `go` command ignores. A type
//! that is both asserted and returned gives one finding, for the assertion.
//!
//! # An interface of another package
//!
//! The same two uses of an imported interface are judged too: `var _ a.I =
//! C{}`, and a `return C{}` where the only result is `a.I`. The type and the use
//! are in one package, the interface in another one of the same module, and
//! both keep the rules above.
//!
//! The nearest `go.mod` decides which directory an import path names, so
//! without a known one nothing is reported here. Nor is it when the import has
//! an alias, when the package's name is not the one used, when a module or the
//! import path differs between versions, or when a directory is one that the
//! `go` command ignores or `vendor`. [`super::check_merge`] sees only the
//! `go.mod` files of the merge; [`super::check_merge_in`], which the CLI uses,
//! reads the others from the repository.
//!
//! # Still missed
//!
//! In either package: a result in parentheses or one of several, a return
//! inside a closure, generic functions and methods of generic types, a variable
//! with a name (`var x I = C{}`, and `return x`), arguments and assignments.
//! Also aliased and dot imports, and a return as an interface of the same
//! package when a `type (...)` group that shares lines between its types
//! declares the interface or the type.
//!
//! # Cost
//!
//! The top-level declarations of the merged files, when their text has the
//! word `interface` and either `var` or, if a `go.mod` is known, `return`, and
//! the bodies of the functions with a result like `a.I`; those of the other
//! versions only when the merged files have a use to judge.
//!
//! For a return as an interface of the same package, the entities and texts
//! are enough to see that one side changed an interface and the other added a
//! type in its directory ([`grown_interfaces`]). Only then are the
//! declarations read for it, and the bodies of the functions with such an
//! interface as the result.

use super::arity::GoModules;
use super::fields::go_struct_members;
use super::{
    go_dir, mentions, strip_dup_suffix, FileAnalysis, Finding, FindingKind, MergeSide, BASE,
    MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
    "386",
    "amd64",
    "amd64p32",
    "arm",
    "armbe",
    "arm64",
    "arm64be",
    "loong64",
    "mips",
    "mipsle",
    "mips64",
    "mips64le",
    "mips64p32",
    "mips64p32le",
    "ppc",
    "ppc64",
    "ppc64le",
    "riscv",
    "riscv64",
    "s390",
    "s390x",
    "sparc",
    "sparc64",
    "wasm",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    modules: &GoModules,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| f.lang == Language::Go && f.path.is_some())
        .collect();
    let any_has = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    let resolves = !modules[MERGED].is_empty();
    if !any_has("interface") {
        return;
    }
    let returning = any_has("return");
    let grown = match returning {
        true => grown_interfaces(&files),
        false => Names::new(),
    };
    if grown.is_empty() && !(any_has("var") || resolves && returning) {
        return;
    }
    // A file that can't be read may define anything.
    let readable = |f: &&FileAnalysis| (0..4).all(|v| f.tree_ok(v));
    if !files.iter().all(readable) {
        return;
    }
    let Some(merged) = collect(&files, MERGED, &grown) else {
        return;
    };
    let used = |p: &Pkg| {
        !p.asserts.is_empty() || !p.returned.is_empty() || resolves && !p.foreign.is_empty()
    };
    if !merged.values().any(used) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        collect(&files, BASE, &grown),
        collect(&files, OURS, &grown),
        collect(&files, THEIRS, &grown),
    ) else {
        return;
    };
    let versions = [base, ours, theirs, merged];
    let merge = Merge {
        files: &files,
        versions: &versions,
        modules,
    };
    let may_change = |key: PkgKey, pkg: &Pkg| {
        let generates = |&i: &usize| files[i].src[MERGED].contains("//go:generate");
        pkg.files.iter().any(generates) || opaque.iter().any(|t| in_package(t, key.1))
    };
    for (&key, pkg) in &versions[MERGED] {
        if may_change(key, pkg) {
            continue;
        }
        let hidden = |ty: &str| opaque.iter().any(|t| mentions(t, ty));
        if let Some(pkgs) = merge.everywhere(key) {
            let mut reported = BTreeSet::new();
            for (&(ty, iface), at) in &pkg.asserts {
                if hidden(ty) {
                    continue;
                }
                if let Some(finding) = merge.judge(pkgs, ty, iface, at) {
                    reported.insert((ty, iface));
                    out.push(finding);
                }
            }
            let mut pairs: BTreeMap<(&str, &str), Vec<&Foreign>> = BTreeMap::new();
            for u in pkg.returned.iter().filter(|u| !hidden(u.ty)) {
                pairs.entry((u.ty, u.iface)).or_default().push(u);
            }
            pairs.retain(|pair, _| !reported.contains(pair));
            for uses in pairs.values() {
                out.extend(merge.judge_returned(key, pkgs, uses));
            }
        }
        if !resolves {
            continue;
        }
        // The uses of each pair of a type and an interface.
        let mut pairs: BTreeMap<(&str, PkgKey, &str), Vec<&Foreign>> = BTreeMap::new();
        for u in pkg.foreign.iter().filter(|u| !hidden(u.ty)) {
            if let Some(from) = merge.imported(key, u, MERGED) {
                pairs.entry((u.ty, from, u.iface)).or_default().push(u);
            }
        }
        for ((_, from, _), uses) in pairs {
            let source = versions[MERGED].get(&from);
            if source.is_some_and(|p| !may_change(from, p)) {
                out.extend(merge.judge_foreign(key, from, &uses));
            }
        }
    }
}

/// Names of interfaces, each after the directory of its package.
type Names<'f> = BTreeSet<(&'f str, &'f str)>;

/// The interfaces of base that one side may have given a method while the
/// other side added a type to the directory and changed a file there that has
/// a `return`. Reads no tree, so what it finds is only worth a closer look.
fn grown_interfaces<'f>(files: &[&'f FileAnalysis]) -> Names<'f> {
    let changed = |v: usize| {
        let files = files
            .iter()
            .copied()
            .filter(move |f| f.src[v] != f.src[BASE]);
        files.filter_map(|f| Some((go_dir(f.path?), f)))
    };
    let dirs = |v: usize| changed(v).map(|(dir, _)| dir).collect::<HashSet<_>>();
    let (ours, theirs) = (dirs(OURS), dirs(THEIRS));
    let mut grown = Names::new();
    if ours.is_disjoint(&theirs) {
        return grown;
    }
    let base: HashMap<(&str, &str), &str> = files
        .iter()
        .filter_map(|f| Some((go_dir(f.path?), *f)))
        .flat_map(|(dir, f)| types(f, BASE).map(move |(name, text)| ((dir, name), text)))
        .collect();
    // Not a member (`I.Run`), a closing brace (`I }`) or a group (`type (`).
    let plain = |name: &str| !name.contains(['.', ' ', '(']);
    for (v, user) in [(OURS, THEIRS), (THEIRS, OURS)] {
        let returning: HashSet<&str> = changed(user)
            .filter(|(_, f)| f.src[user].contains("return"))
            .map(|(dir, _)| dir)
            .collect();
        let typed: HashSet<&str> = changed(user)
            .filter(|(dir, f)| {
                let is_new = |name| plain(name) && !base.contains_key(&(*dir, name));
                returning.contains(dir) && types(f, user).any(|(name, _)| is_new(name))
            })
            .map(|(dir, _)| dir)
            .collect();
        for (dir, f) in changed(v).filter(|(dir, _)| typed.contains(dir)) {
            // An interface on several lines has an entity for each method.
            let gained: HashSet<&str> = types(f, v)
                .filter(|&(name, _)| !base.contains_key(&(dir, name)))
                .filter_map(|(name, _)| Some(name.split_once('.')?.0))
                .collect();
            for (name, text) in types(f, v) {
                let before = base.get(&(dir, name));
                if plain(name)
                    && text.contains("interface")
                    && before.is_some_and(|&old| old != text || gained.contains(name))
                {
                    grown.insert((dir, name));
                }
            }
        }
    }
    grown
}

/// The names and texts of the type entities in version `v` of `f`.
fn types<'f>(f: &'f FileAnalysis, v: usize) -> impl Iterator<Item = (&'f str, &'f str)> {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Type)
        .filter_map(move |e| Some((strip_dup_suffix(&e.name), src.get(e.span.clone())?)))
}

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

/// The merge's files and what their versions declare.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    versions: &'m [Pkgs<'a>; 4],
    modules: &'m GoModules<'m>,
}

/// One package in the four versions.
type Versions<'m, 'a> = [&'m Pkg<'a>; 4];

/// A type that lacks methods its interface gained in the merge.
struct Broken<'m> {
    /// The side that added the methods.
    grower: MergeSide,
    missing: Vec<&'m str>,
    /// The files that declare the interface and the type.
    declared: Vec<usize>,
}

impl<'m, 'a> Merge<'m, 'a> {
    /// The package `key`, if every version has it.
    fn everywhere(&self, key: PkgKey<'a>) -> Option<Versions<'m, 'a>> {
        let [base, ours, theirs, merged] = self.versions;
        Some([
            base.get(&key)?,
            ours.get(&key)?,
            theirs.get(&key)?,
            merged.get(&key)?,
        ])
    }

    /// The finding for the assertion that `ty` implements `iface`, which the
    /// merged files in `at` make, if the merge broke it.
    fn judge(
        &self,
        pkgs: Versions<'m, 'a>,
        ty: &str,
        iface: &str,
        at: &[usize],
    ) -> Option<Finding> {
        let broken = broken(pkgs, pkgs, ty, iface)?;
        let author = pkgs[broken.grower.other().version()];
        if !author.asserts.contains_key(&(ty, iface))
            || broken.declared.iter().any(|&i| self.constrained(i))
        {
            return None;
        }
        let file = at.iter().copied().find(|&i| !self.constrained(i))?;
        Some(Finding {
            path: self.files[file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: ty.to_string(),
            side: Some(broken.grower),
            message: message(ty, iface, &broken),
        })
    }

    /// The finding for `uses`, all of one type of package `key` as one
    /// interface of package `from`, if the merge broke them.
    fn judge_foreign(
        &self,
        key: PkgKey<'a>,
        from: PkgKey<'a>,
        uses: &[&Foreign<'a>],
    ) -> Option<Finding> {
        let &Foreign { ty, iface, .. } = *uses.first()?;
        // The package of the type may be new.
        let none = Pkg::default();
        let types = [BASE, OURS, THEIRS, MERGED].map(|v| self.versions[v].get(&key));
        let types = types.map(|p| p.unwrap_or(&none));
        let ifaces = self.everywhere(from)?;
        let broken = broken(types, ifaces, ty, iface)?;
        let v = broken.grower.other().version();
        let author = types[v];
        // Another package can't implement a method that is not exported.
        let (_, kept) = ifaces[v].interface(iface)?;
        let exported = |name: &str| name.starts_with(char::is_uppercase);
        if !exported(iface) || !kept.iter().all(|m| exported(m)) {
            return None;
        }
        let in_test = |p: &Pkg| p.interface(iface).map_or(true, |(i, _)| self.is_test(i));
        if ifaces.into_iter().any(in_test)
            || broken.declared.iter().any(|&i| self.in_some_builds(i))
        {
            return None;
        }
        let from_there = |u: &Foreign<'a>| self.imported(key, u, v) == Some(from);
        let before = author.foreign.iter().filter(|w| from_there(w)).collect();
        self.used(uses, before, author, kept, &broken)
    }

    /// The finding for `uses`, returns of one type of package `key` as one
    /// interface of the same package, if the merge broke them.
    fn judge_returned(
        &self,
        key: PkgKey<'a>,
        pkgs: Versions<'m, 'a>,
        uses: &[&Foreign<'a>],
    ) -> Option<Finding> {
        let &Foreign { ty, iface, .. } = *uses.first()?;
        let broken = broken(pkgs, pkgs, ty, iface)?;
        if ignored_dir(key.0) || broken.declared.iter().any(|&i| self.in_some_builds(i)) {
            return None;
        }
        let author = pkgs[broken.grower.other().version()];
        let (_, kept) = author.interface(iface)?;
        // Other files can't see what a test file declares.
        let only_tests = broken.declared.iter().any(|&i| self.is_test(i));
        let mut uses = uses.to_vec();
        uses.retain(|u| !only_tests || self.is_test(u.file));
        let before = author.returned.iter().collect();
        self.used(&uses, before, author, kept, &broken)
    }

    /// The finding for the first of `uses`, all of one type as one interface,
    /// that is in every build and compiled in `author`, the version that added
    /// the type. That one has the uses `before`, and `kept` are the methods the
    /// interface has there.
    fn used(
        &self,
        uses: &[&Foreign<'a>],
        before: Vec<&Foreign<'a>>,
        author: &Pkg<'a>,
        kept: &BTreeSet<&str>,
        broken: &Broken,
    ) -> Option<Finding> {
        let was_fine = |u: &Foreign<'a>| {
            // `C{}` lacks the methods of `*C`.
            let has_all = u.pointer || kept.iter().all(|m| author.value_has(u.ty, m));
            let same = |w: &&Foreign<'a>| {
                (w.file, w.ty, w.qualifier, w.iface) == (u.file, u.ty, u.qualifier, u.iface)
                    && (w.pointer || !u.pointer)
            };
            has_all && before.iter().any(same)
        };
        let first = uses
            .iter()
            .filter(|u| !self.in_some_builds(u.file) && was_fine(u))
            .min_by_key(|u| (u.file, u.line))?;
        let (grew, them) = gained(broken);
        let iface = match first.qualifier {
            "" => first.iface.to_string(),
            qualifier => format!("{qualifier}.{}", first.iface),
        };
        Some(Finding {
            path: self.files[first.file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: first.ty.to_string(),
            side: Some(broken.grower),
            message: format!(
                "`{iface}` {grew}, but `{}` from {} is used as it (line {}) and lacks {them}",
                first.ty,
                broken.grower.other().name(),
                first.line,
            ),
        })
    }

    /// The package that `u`, in version `v` of package `key`, takes its
    /// interface from: one of the merge's, in the same module.
    fn imported(&self, key: PkgKey<'a>, u: &Foreign<'a>, v: usize) -> Option<PkgKey<'a>> {
        let imports = self.versions[v].get(&key)?.imports.get(&u.file)?;
        if imports.iter().any(|i| i.alias == Some(u.qualifier)) {
            return None;
        }
        let (module, _) = self.import_path(key.0)?;
        let dirs = self.versions[MERGED].keys().filter(|k| k.1 == u.qualifier);
        let from = dirs.copied().find(|k| {
            self.import_path(k.0).is_some_and(|(at, path)| {
                at == module && imports.iter().any(|i| i.alias.is_none() && i.path == path)
            })
        })?;
        // The other files of the directory must agree on the package's name.
        let named = self.versions.iter().flatten().all(|(k, p)| {
            k.0 != from.0 || k.1 == from.1 || p.files.iter().all(|&i| self.is_test(i))
        });
        named.then_some(from)
    }

    /// The module directory and the import path of the package in `dir`, if
    /// all versions agree on them and the `go` command does not ignore it.
    fn import_path(&self, dir: &str) -> Option<(&'m str, String)> {
        if ignored_dir(dir) {
            return None;
        }
        let first = import_path(dir, &self.modules[MERGED])?;
        [BASE, OURS, THEIRS]
            .into_iter()
            .all(|v| import_path(dir, &self.modules[v]).as_ref() == Some(&first))
            .then_some(first)
    }

    fn is_test(&self, i: usize) -> bool {
        self.files[i].path.map_or(true, |p| p.ends_with("_test.go"))
    }

    /// Whether file `i` imports `"C"` in any version: builds without cgo leave
    /// it out.
    fn uses_cgo(&self, i: usize) -> bool {
        self.versions
            .iter()
            .flat_map(|pkgs| pkgs.values())
            .filter_map(|p| p.imports.get(&i))
            .flatten()
            .any(|import| import.path == "C")
    }

    /// Whether some builds leave file `i` out, also those without cgo.
    fn in_some_builds(&self, i: usize) -> bool {
        self.constrained(i) || self.uses_cgo(i)
    }

    /// Whether some builds leave file `i` out, in any version.
    fn constrained(&self, i: usize) -> bool {
        let f = self.files[i];
        f.path.map_or(true, constrained_name)
            || f.src.iter().any(|s| {
                s.lines()
                    .map(str::trim_start)
                    .any(|l| l.starts_with("//go:build") || is_plus_build(l))
            })
    }
}

/// How the merge left type `ty` without methods of `iface`, given the packages
/// that declare each: one side added the type, the other the methods.
fn broken<'m>(
    types: Versions<'m, '_>,
    ifaces: Versions<'m, '_>,
    ty: &str,
    iface: &str,
) -> Option<Broken<'m>> {
    let [base, ours, theirs, merged] = types;
    let side = match (ours.types.get(ty), theirs.types.get(ty)) {
        (Some(_), None) => MergeSide::Ours,
        (None, Some(_)) => MergeSide::Theirs,
        _ => return None,
    };
    let grower = side.other();
    let author = types[side.version()];
    if base.types.contains_key(ty) || merged.aliases.iter().any(|a| mentions(a, ty)) {
        return None;
    }
    let mut declared = vec![author.concrete(ty)?, merged.concrete(ty)?];

    let (_, old) = ifaces[BASE].interface(iface)?;
    let (_, kept) = ifaces[side.version()].interface(iface)?;
    let (_, grown) = ifaces[grower.version()].interface(iface)?;
    let (_, methods) = ifaces[MERGED].interface(iface)?;
    if !kept.iter().all(|m| author.has(ty, m)) {
        return None; // Broken before the merge.
    }
    let missing: Vec<&str> = methods
        .iter()
        .copied()
        .filter(|m| !merged.has(ty, m))
        .collect();
    let added = |m: &&str| grown.contains(m) && !kept.contains(m) && !old.contains(m);
    if missing.is_empty() || !missing.iter().all(added) {
        return None;
    }
    let interfaces = ifaces.iter().filter_map(|p| p.interface(iface));
    declared.extend(interfaces.map(|(file, _)| file));
    Some(Broken {
        grower,
        missing,
        declared,
    })
}

/// Whether the `go` command leaves `dir` out of `./...`, or it is `vendor`.
fn ignored_dir(dir: &str) -> bool {
    dir.split('/')
        .any(|d| matches!(d, "testdata" | "vendor") || d.starts_with(['_', '.']))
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

/// An old-style constraint: `// +build linux`.
fn is_plus_build(line: &str) -> bool {
    line.strip_prefix("//")
        .is_some_and(|l| l.trim_start().starts_with("+build"))
}

/// Whether Go leaves out a file of this name in some builds (`x_linux.go`),
/// or in all of them (`_x.go`, `.x.go`).
fn constrained_name(path: &str) -> bool {
    let name = path.rsplit_once('/').map_or(path, |(_, n)| n);
    let stem = name.strip_suffix(".go").unwrap_or(name);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    name.starts_with(['_', '.'])
        || stem
            .rsplit_once('_')
            .is_some_and(|(_, last)| PLATFORMS.contains(&last))
}

fn message(ty: &str, iface: &str, broken: &Broken) -> String {
    let (grew, them) = gained(broken);
    format!(
        "`{iface}` {grew}, but `{ty}` from {} is asserted to implement it and lacks {them}",
        broken.grower.other().name(),
    )
}

/// "gained method `B` in ours", and the pronoun for what was gained.
fn gained(broken: &Broken) -> (String, &'static str) {
    let names: Vec<String> = broken.missing.iter().map(|m| format!("`{m}`")).collect();
    let (methods, them) = match names.len() {
        1 => ("method", "it"),
        _ => ("methods", "them"),
    };
    let (names, side) = (names.join(", "), broken.grower.name());
    (format!("gained {methods} {names} in {side}"), them)
}

// -------------------------------------------------------------- Packages

/// A type declaration, as far as its method set can be read.
enum TypeDef<'a> {
    /// An interface that lists all its methods.
    Interface(BTreeSet<&'a str>),
    /// A type whose only methods are those declared on it.
    Concrete,
    Unknown,
}

/// What one version of the merge's files declares at the top level of one
/// package. Files are indices.
#[derive(Default)]
struct Pkg<'a> {
    files: Vec<usize>,
    types: BTreeMap<&'a str, Vec<(usize, TypeDef<'a>)>>,
    /// The types that aliases stand for, as written.
    aliases: Vec<&'a str>,
    /// Receiver, as written, and name.
    methods: Vec<(&'a str, &'a str)>,
    /// (type, interface) -> the files that assert it.
    asserts: BTreeMap<(&'a str, &'a str), Vec<usize>>,
    /// The uses of a type as an interface of another package.
    foreign: Vec<Foreign<'a>>,
    /// The returns of a type as one of the [`grown_interfaces`] of this
    /// package.
    returned: Vec<Foreign<'a>>,
    /// By file.
    imports: BTreeMap<usize, Vec<Import<'a>>>,
}

/// `var _ a.I = C{}`, or `return C{}` where the result is an `a.I` or, in
/// [`Pkg::returned`], an `I`.
struct Foreign<'a> {
    file: usize,
    /// From 1.
    line: usize,
    /// `C`.
    ty: &'a str,
    /// The value is a `*C`, not a `C`.
    pointer: bool,
    /// `a`; empty for an interface of the same package.
    qualifier: &'a str,
    /// `I`.
    iface: &'a str,
}

struct Import<'a> {
    /// The name given to it, also `.` or `_`.
    alias: Option<&'a str>,
    path: &'a str,
}

/// A package's directory and name.
type PkgKey<'a> = (&'a str, &'a str);

/// The packages of one version.
type Pkgs<'a> = BTreeMap<PkgKey<'a>, Pkg<'a>>;

/// The packages of version `v`, with the returns as an interface of `grown`;
/// `None` if a file can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize, grown: &Names) -> Option<Pkgs<'a>> {
    let mut pkgs = Pkgs::new();
    for (i, f) in files.iter().enumerate() {
        let Some(path) = f.path else { continue };
        let tree = f.tree(v)?;
        let src = f.src[v];
        let decls = children(tree.root_node());
        let Some(name) = decls
            .iter()
            .find(|n| n.kind() == "package_clause")
            .and_then(|&n| text(*children(n).first()?, src))
        else {
            continue; // No such file in this version.
        };
        let pkg = pkgs.entry((go_dir(path), name)).or_default();
        pkg.files.push(i);
        let grew = |name: &str| grown.contains(&(go_dir(path), name));
        for decl in decls {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        pkg.add_type(i, spec, src);
                    }
                }
                "import_declaration" => {
                    let specs = decl_specs(decl, "import_spec_list");
                    let imports = specs.into_iter().filter_map(|s| import(s, src));
                    pkg.imports.entry(i).or_default().extend(imports);
                }
                "function_declaration" => returns(i, decl, src, grew, pkg),
                "method_declaration" => {
                    let field = |name| text(decl.child_by_field_name(name)?, src);
                    pkg.methods.extend(field("receiver").zip(field("name")));
                    returns(i, decl, src, grew, pkg);
                }
                "var_declaration" => {
                    for spec in decl_specs(decl, "var_spec_list") {
                        if let Some(pair) = assertion(spec, src) {
                            pkg.asserts.entry(pair).or_default().push(i);
                        }
                        pkg.foreign.extend(foreign_assertion(i, spec, src));
                    }
                }
                _ => {}
            }
        }
    }
    Some(pkgs)
}

impl<'a> Pkg<'a> {
    /// Add a `type_spec` or a `type_alias` of file `file`.
    fn add_type(&mut self, file: usize, spec: Node, src: &'a str) {
        let field = |name| spec.child_by_field_name(name);
        let Some(name) = field("name").and_then(|n| text(n, src)) else {
            return;
        };
        let def = if spec.kind() == "type_alias" {
            self.aliases
                .extend(field("type").and_then(|t| text(t, src)));
            TypeDef::Unknown
        } else if field("type_parameters").is_some() {
            TypeDef::Unknown
        } else {
            field("type").map_or(TypeDef::Unknown, |t| type_def(t, src))
        };
        self.types.entry(name).or_default().push((file, def));
    }

    /// The file of the only declaration of `name`, if it is a type whose
    /// methods can all be read.
    fn concrete(&self, name: &str) -> Option<usize> {
        match self.types.get(name)?.as_slice() {
            [(file, TypeDef::Concrete)] => Some(*file),
            _ => None,
        }
    }

    /// The only declaration of `name`, if it is a readable interface: its file
    /// and methods.
    fn interface(&self, name: &str) -> Option<(usize, &BTreeSet<&'a str>)> {
        match self.types.get(name)?.as_slice() {
            [(file, TypeDef::Interface(methods))] => Some((*file, methods)),
            _ => None,
        }
    }

    /// Whether type `ty` may have the method: one with a pointer receiver counts
    /// too, even where the assertion is about the value.
    fn has(&self, ty: &str, method: &str) -> bool {
        self.methods
            .iter()
            .any(|(receiver, name)| *name == method && mentions(receiver, ty))
    }

    /// Whether a value of type `ty`, not only a pointer to one, has the method.
    fn value_has(&self, ty: &str, method: &str) -> bool {
        self.methods.iter().any(|(receiver, name)| {
            *name == method && mentions(receiver, ty) && !receiver.contains('*')
        })
    }
}

/// The specs of a declaration, alone or grouped in a node of kind `list`.
fn decl_specs<'t>(decl: Node<'t>, list: &str) -> Vec<Node<'t>> {
    let specs = children(decl).into_iter();
    specs
        .flat_map(|n| match n.kind() == list {
            true => children(n),
            false => vec![n],
        })
        .collect()
}

fn import<'a>(spec: Node, src: &'a str) -> Option<Import<'a>> {
    let path = text(spec.child_by_field_name("path")?, src)?;
    Some(Import {
        alias: spec.child_by_field_name("name").and_then(|n| text(n, src)),
        path: path.trim_matches(['"', '`']),
    })
}

fn type_def<'a>(ty: Node, src: &'a str) -> TypeDef<'a> {
    match ty.kind() {
        "interface_type" => children(ty)
            .into_iter()
            .map(|m| match m.kind() {
                "method_elem" => text(m.child_by_field_name("name")?, src),
                _ => None, // An embedded interface or a union.
            })
            .collect::<Option<_>>()
            .map_or(TypeDef::Unknown, TypeDef::Interface),
        "struct_type" => {
            let embeds = children(ty)
                .into_iter()
                .flat_map(|list| go_struct_members(list, src))
                .any(|m| m.embedded);
            match embeds {
                true => TypeDef::Unknown,
                false => TypeDef::Concrete,
            }
        }
        "map_type" | "slice_type" | "function_type" => TypeDef::Concrete,
        _ => TypeDef::Unknown,
    }
}

/// The type and the interface of a `var_spec` like `_ I = T{}`.
fn assertion<'a>(spec: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let (ty, value) = blank_var(spec, src)?;
    let iface = of_kind(ty, "type_identifier")?;
    Some((asserted(value, src)?, text(iface, src)?))
}

/// The use that a `var_spec` like `_ a.I = C{}` of file `file` makes.
fn foreign_assertion<'a>(file: usize, spec: Node, src: &'a str) -> Option<Foreign<'a>> {
    let (ty, value) = blank_var(spec, src)?;
    foreign(file, value, qualified(ty, src)?, src)
}

/// The use of `value`, in file `file`, as the interface `iface` of the package
/// `qualifier`.
fn foreign<'a>(
    file: usize,
    value: Node,
    (qualifier, iface): (&'a str, &'a str),
    src: &'a str,
) -> Option<Foreign<'a>> {
    Some(Foreign {
        file,
        line: value.start_position().row + 1,
        ty: asserted(value, src)?,
        pointer: value.kind() != "composite_literal",
        qualifier,
        iface,
    })
}

/// `a` and `I` in the type `a.I`.
fn qualified<'a>(ty: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let ty = of_kind(ty, "qualified_type")?;
    let field = |name| text(ty.child_by_field_name(name)?, src);
    Some((field("package")?, field("name")?))
}

/// Add each `return C{}` of a function or method whose result is an `a.I`, or
/// an `I` that `grew`. The body of any other function is not read.
fn returns<'a>(
    file: usize,
    decl: Node,
    src: &'a str,
    grew: impl Fn(&str) -> bool,
    pkg: &mut Pkg<'a>,
) {
    let field = |name| decl.child_by_field_name(name);
    let Some(result) = field("result") else {
        return;
    };
    let plain = || text(of_kind(result, "type_identifier")?, src).filter(|name| grew(name));
    let (result, out) = if let Some(foreign) = qualified(result, src) {
        (foreign, &mut pkg.foreign)
    } else if let Some(iface) = plain() {
        (("", iface), &mut pkg.returned)
    } else {
        return;
    };
    // `C` may be a type parameter.
    let receiver = field("receiver").and_then(|r| text(r, src));
    if field("type_parameters").is_some() || receiver.is_some_and(|r| r.contains('[')) {
        return;
    }
    let mut found = Vec::new();
    // The names that the function declares, which may hide the type.
    let mut locals = BTreeSet::new();
    let mut stack = vec![decl];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "func_literal" => continue,
            "return_statement" => {
                let value = only(node).and_then(|list| only(of_kind(list, "expression_list")?));
                found.extend(value.and_then(|v| foreign(file, v, result, src)));
            }
            "type_spec" | "type_alias" | "var_spec" | "const_spec" | "parameter_declaration" => {
                let mut c = node.walk();
                let names = node.children_by_field_name("name", &mut c);
                locals.extend(names.filter_map(|n| text(n, src)));
            }
            "short_var_declaration" | "range_clause" => {
                let left = node.child_by_field_name("left").map_or(vec![], children);
                locals.extend(left.into_iter().filter_map(|n| text(n, src)));
            }
            _ => {}
        }
        stack.extend(children(node));
    }
    out.extend(found.into_iter().filter(|u| !locals.contains(u.ty)));
}

/// The type and the value of a `var_spec` like `_ I = T{}`.
fn blank_var<'t>(spec: Node<'t>, src: &str) -> Option<(Node<'t>, Node<'t>)> {
    let mut c = spec.walk();
    let mut names = spec.children_by_field_name("name", &mut c);
    let name = names.next()?;
    if names.next().is_some() || text(name, src)? != "_" {
        return None;
    }
    let value = only(spec.child_by_field_name("value")?)?;
    Some((spec.child_by_field_name("type")?, value))
}

/// `T` in `T{}`, `&T{}` or `(*T)(nil)`.
fn asserted<'a>(value: Node, src: &'a str) -> Option<&'a str> {
    let name = match value.kind() {
        "composite_literal" => literal_type(value)?,
        "unary_expression" => literal_type(operand(value, "&", src)?)?,
        // `(*T)(nil)` reads as a call or as a conversion.
        "call_expression" => {
            let arg = only(value.child_by_field_name("arguments")?)?;
            of_kind(arg, "nil")?;
            let function = value.child_by_field_name("function")?;
            let deref = only(of_kind(function, "parenthesized_expression")?)?;
            of_kind(operand(deref, "*", src)?, "identifier")?
        }
        "type_conversion_expression" => {
            of_kind(value.child_by_field_name("operand")?, "nil")?;
            let ty = value.child_by_field_name("type")?;
            let pointer = only(of_kind(ty, "parenthesized_type")?)?;
            of_kind(only(of_kind(pointer, "pointer_type")?)?, "type_identifier")?
        }
        _ => return None,
    };
    text(name, src)
}

/// The plain type name of a composite literal.
fn literal_type(node: Node) -> Option<Node> {
    let ty = of_kind(node, "composite_literal")?.child_by_field_name("type")?;
    of_kind(ty, "type_identifier")
}

/// The operand of a unary expression with operator `op`.
fn operand<'t>(node: Node<'t>, op: &str, src: &str) -> Option<Node<'t>> {
    let node = of_kind(node, "unary_expression")?;
    (text(node.child_by_field_name("operator")?, src)? == op)
        .then(|| node.child_by_field_name("operand"))?
}

fn of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    (node.kind() == kind).then_some(node)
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

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["a/i.go", "a/u.go"])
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
        let peak = reparsed::peak_of(|| run(&files, &[], &Default::default(), &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_an_interface_grew_and_a_type_was_added() {
        const IFACE: &str = "package a\n\ntype I interface {\n\tRun()\n}\n";
        const USER: &str = "package a\n\nfunc F() int { return 1 }\n";
        const TYPE: &str = "\ntype C struct{}\n\nfunc (C) Run() {}\n";
        let grown = IFACE.replace("Run()\n", "Run()\n\tStop()\n");
        let used = format!("{USER}{TYPE}\nfunc G() I {{ return C{{}} }}\n");
        let called = format!("{USER}\nfunc G() int {{ return F() }}\n");
        let unused = format!("package a\n{TYPE}");
        let commented = format!("// Package a.\n{IFACE}");
        let grows = [IFACE, &grown, IFACE, &grown];
        let by_theirs = |text| [USER, USER, text, text];
        assert_eq!(cost(&[grows, by_theirs(&used)]), (1, true));
        for (name, files) in [
            ("only the interface grows", [grows, [USER; 4]]),
            ("only the type is added", [[IFACE; 4], by_theirs(&used)]),
            ("neither", [[IFACE; 4], by_theirs(&called)]),
            ("no type is added", [grows, by_theirs(&called)]),
            (
                "no return",
                [grows, ["package a\n", "package a\n", &unused, &unused]],
            ),
            (
                "the interface does not change",
                [[IFACE, &commented, IFACE, &commented], by_theirs(&used)],
            ),
            ("one side does both", [grows, [USER, &used, USER, &used]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }
}
