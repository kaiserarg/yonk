//! Part of check 5, [`FindingKind::MissingField`]: one side turns a Go type
//! into an interface (often moving its methods to a new struct), the other
//! adds code written for the type as it was: a method on it, a literal `K{}`,
//! or a call `k.Run()` on a `*K`. Git merges this cleanly, but Go allows no
//! methods on an interface type, has no literals of one, and gives a pointer
//! to one no methods, so the result does not compile.
//!
//! Or one side removes a method from an interface, and the other adds a call
//! of it on a value of that type ("Removed methods" below).
//!
//! # What counts
//!
//! The type must be declared exactly once in every version of the merge's
//! files of one package (a directory and a package name): written out as a
//! struct, map, slice, array, function or channel in base and on the side that
//! adds the code, and as an interface on the other side and in the merge.
//!
//! - *Method*: its receiver must be exactly that type or a pointer to it.
//! - *Literal*: `K{..}` or `&K{..}`, if the type had literals (no function or
//!   channel has).
//! - *Call*: `k.Run(..)`, where the file declares `k` with the written type
//!   `*K`, as a parameter, named result or variable, or as `k := new(K)`, and
//!   `Run` was a method of the type itself. On a `k` of type `K` the call
//!   still compiles. A `k := new(K)` counts only if nothing assigns to `k`
//!   again, no other `k` of the file is visible in a part of its scope, and
//!   the file does not declare a `new` of its own.
//!
//! A literal or call is reported once per file and type, and not next to an
//! added method. The side with the interface must have none left, or it was
//! broken before the merge.
//!
//! # Other packages
//!
//! Literals `a.K{}` and calls `k.Run()` on a `k` written as `*a.K` or
//! `k := new(a.K)` are reported in the other directories of the same module
//! too. The import path must be exactly the one that a known `go.mod` gives
//! the package's directory, the same in all versions; the name before the dot
//! is the import's alias, or else the name in the package's own clause. The
//! rules are stricter here:
//!
//! - The type and the method are exported, and neither is declared in a
//!   `_test.go` file. The directory has one package, which is not `main`.
//! - No Go file of either directory has a build constraint.
//! - The literal is empty or has only exported field names as keys.
//! - `k` is never assigned again and shares its name with no other variable
//!   in a part of its scope, also when it is written as `*a.K`.
//! - The side with the interface has no use left in any file of the merge.
//!
//! # Removed methods
//!
//! One side removes the method `Stop` from the interface `I`, and the other
//! adds the call `i.Stop()` in the same package. The broken-reference check
//! reports that only if nothing else is named `Stop`; this one reads the types:
//!
//! - `i` is a parameter, named result or variable that the file declares with
//!   exactly the type `I`, and no inner `i` (of a type switch, `:=`, ...) hides
//!   it at the call; or
//! - the call is `Get(..).Stop()`, where `Get` is a function of the package,
//!   declared once, whose one written result is `I`.
//!
//! `I` must be declared exactly once in every version, as an interface that
//! embeds nothing, and list `Stop` in base and on the side that adds the call,
//! but not on the other side and in the merge. The side without the method must
//! have no such call left, or it was broken before the merge. One finding per
//! file and method, and none where another check reported the method.
//!
//! Missed on purpose: calls in other packages; an interface that embeds another
//! one; method values (`i.Stop` without a call); calls on a field, on `(i)`, on
//! a `:=` variable, on a package-level variable of another file, and on the
//! result of a method or a generic function; and an `I` or `Get` declared in a
//! file outside the merge.
//!
//! # Left out
//!
//! Anything unclear is left out: aliases, types named after other types, type
//! parameters, build constraints (another file may declare the type again), a
//! side that already had a method on its own interface, a file that gives the
//! type's name another meaning, files that can't be read, and a file without a
//! path (its package is unknown).
//!
//! Missed on purpose: calls on any other `:=` variable (`k := &K{}` too, though
//! its literal is reported), on `var k = new(K)`, on a package-level variable
//! of another file, on a field or a call's result (`new(K).Run()`), and on
//! `(k)`; method values (`k.Run` without a call); promoted methods; literals
//! without their type (`[]K{{}}`); and types in a `type (...)` group that the
//! parser keeps whole. In other packages also: dot imports; another module, or
//! one without a known `go.mod`; literals with positional or unexported fields,
//! or with the elements of a map, slice or array; and the package `a_test` in
//! the directory of `a`.
//!
//! # Cost
//!
//! The top-level declarations of the merged files, when their text has the
//! word `interface`; those of the other versions only when a merged file
//! declares a method on an interface, or when one side made a type an
//! interface and the other changed a file that names it, in the directory or
//! with the package's import path. In that last case the files the other side
//! changed are walked too, if they have the name (and the path), and after a
//! new literal or call those of the first side.
//!
//! For a removed method: nothing but the entities and the text, unless an
//! interface lost a method and the other side changed a file of the directory
//! that selects the name (`.Stop`). Then the merged files of the directory are
//! walked, one tree at a time, and after a call the other versions too.

use super::{
    arity::GoModules, go_dir, mentions, node_field, strip_dup_suffix, walk, FileAnalysis, Finding,
    FindingKind, GoUses, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::Node;

/// `GOOS` and `GOARCH` values that constrain a file by its name
/// (`x_linux.go`), from Go's `internal/syslist`.
const PLATFORMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl \
    netbsd openbsd plan9 solaris wasip1 windows zos 386 amd64 amd64p32 arm armbe arm64 arm64be \
    loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 \
    s390 s390x sparc sparc64 wasm";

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
    if !files.iter().any(|f| f.src[MERGED].contains("interface")) {
        return;
    }
    // A file that can't be read may declare anything.
    if !files.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
        return;
    }
    // `None` means something is unclear: report nothing.
    let removed = removed_methods(&files, opaque, out).unwrap_or_default();
    out.extend(removed);
    let Some(merged) = collect(&files, MERGED) else {
        return;
    };
    let converted = conversions(&files, modules);
    if converted.is_empty() && merged.values().all(|p| p.candidates().next().is_none()) {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (
        collect(&files, BASE),
        collect(&files, OURS),
        collect(&files, THEIRS),
    ) else {
        return;
    };
    // Whether an import of the directory can only mean one package.
    let one_package = |dir: &str| {
        [&base, &ours, &theirs, &merged].iter().all(|pkgs| {
            let names = pkgs.keys().filter(|(d, _)| *d == dir);
            names.filter(|(_, name)| !name.ends_with("_test")).count() == 1
        })
    };
    for (key, merged) in &merged {
        let (Some(base), Some(ours), Some(theirs)) =
            (base.get(key), ours.get(key), theirs.get(key))
        else {
            continue; // The package is not in every version.
        };
        if opaque.iter().any(|t| in_package(t, key.1)) {
            continue;
        }
        let merge = Merge {
            files: &files,
            dir: key.0,
            package: key.1,
            pkgs: [base, ours, theirs, merged],
        };
        let mut reported = BTreeSet::new();
        for (ty, method) in merged.candidates() {
            if let Some(finding) = merge.judge(ty, method) {
                reported.insert(ty);
                out.push(finding);
            }
        }
        for &(_, ty) in converted.iter().filter(|(dir, _)| *dir == key.0) {
            if !reported.contains(ty) {
                // `None` means something is unclear: report nothing.
                let found = merge.judge_uses(ty, out).unwrap_or_default();
                out.extend(found);
                if one_package(key.0) {
                    let found = merge.judge_foreign(ty, modules, opaque, out);
                    out.extend(found.unwrap_or_default());
                }
            }
        }
    }
}

/// The types, by directory, that one side seems to have made an interface
/// while the other changed a file that has the name, in the directory or, for
/// an exported type, with the import path of the package. Reads no tree.
fn conversions<'f>(
    files: &[&'f FileAnalysis],
    modules: &GoModules,
) -> BTreeSet<(&'f str, &'f str)> {
    let mut found = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            let Some(dir) = f.path.map(go_dir) else {
                continue;
            };
            let in_dir = || files.iter().filter(|g| g.path.map(go_dir) == Some(dir));
            let import = OnceCell::new();
            let imported = |ty: &str| {
                let import = import.get_or_init(|| proven(dir, modules));
                exported(ty)
                    && import
                        .as_ref()
                        .is_some_and(|(_, path)| files.iter().any(|g| may_use(g, y, dir, path, ty)))
            };
            for (ty, interface) in type_entities(f, x) {
                if interface
                    && in_dir()
                        .flat_map(|g| type_entities(g, BASE))
                        .any(|(name, interface)| name == ty && !interface)
                    && (in_dir().any(|g| g.src[y] != g.src[BASE] && mentions(g.src[y], ty))
                        || imported(ty))
                {
                    found.insert((dir, ty));
                }
            }
        }
    }
    found
}

/// Whether version `y` changed the file, which is outside `dir`, and the text
/// has the import path `path` and the name `ty`, there and in the merge.
fn may_use(f: &FileAnalysis, y: usize, dir: &str, path: &str, ty: &str) -> bool {
    f.src[y] != f.src[BASE]
        && f.path.is_some_and(|p| go_dir(p) != dir)
        && [y, MERGED]
            .into_iter()
            .all(|v| f.src[v].contains(path) && mentions(f.src[v], ty))
}

/// The directory of the module that holds `dir`, and the import path of the
/// package in `dir`, if all versions agree on them and the `go` command does
/// not ignore it.
fn proven<'m>(dir: &str, modules: &GoModules<'m>) -> Option<(&'m str, String)> {
    if ignored(dir) {
        return None;
    }
    let first = import_path(dir, &modules[MERGED])?;
    [BASE, OURS, THEIRS]
        .into_iter()
        .all(|v| import_path(dir, &modules[v]).as_ref() == Some(&first))
        .then_some(first)
}

/// Whether the `go` command ignores the directory.
fn ignored(dir: &str) -> bool {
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

/// Whether other packages can use the name.
fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// The types that are entities in version `v`, and whether their declaration
/// reads `K interface`.
fn type_entities<'f>(
    f: &'f FileAnalysis<'_>,
    v: usize,
) -> impl Iterator<Item = (&'f str, bool)> + 'f {
    let src: &'f str = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Type)
        .map(|e| (strip_dup_suffix(&e.name), e))
        // Members (`K.x`), and the ends of types and groups (`K }`).
        .filter(|(name, _)| !name.contains(['.', ' ']))
        .map(move |(name, e)| {
            let text = src.get(e.span.clone()).unwrap_or_default();
            (name, reads_interface(text, name))
        })
}

/// Whether the first line of `text` that declares `name`, below any doc
/// comment, makes it an interface.
fn reads_interface(text: &str, name: &str) -> bool {
    text.lines()
        .find_map(|line| {
            let line = line.trim_start();
            let spec = line.strip_prefix("type").map_or(line, str::trim_start);
            let rest = [spec, line].iter().find_map(|l| l.strip_prefix(name))?;
            rest.starts_with([' ', '\t']).then(|| rest.trim_start())
        })
        .is_some_and(|ty| ty.starts_with("interface"))
}

/// One package in the four versions.
struct Merge<'m, 'a> {
    files: &'m [&'m FileAnalysis<'a>],
    dir: &'a str,
    package: &'a str,
    pkgs: [&'m Pkg<'a>; 4],
}

impl<'m, 'a> Merge<'m, 'a> {
    /// The side that made `ty` an interface, if the other side still has it
    /// as it was in base and every build has all of its declarations.
    fn conversion(&self, ty: &str) -> Option<MergeSide> {
        let [base, ours, theirs, merged] = self.pkgs;
        let side = match (ours.only_type(ty)?.1, theirs.only_type(ty)?.1) {
            (Def::Interface, Def::Concrete { .. }) => MergeSide::Ours,
            (Def::Concrete { .. }, Def::Interface) => MergeSide::Theirs,
            _ => return None,
        };
        let converter = self.pkgs[side.version()];
        if !matches!(base.only_type(ty)?.1, Def::Concrete { .. })
            || merged.only_type(ty)?.1 != Def::Interface
            || converter.methods.keys().any(|&(t, _)| t == ty)
        {
            return None;
        }
        let mut types = self.pkgs.iter().filter_map(|p| p.only_type(ty));
        types
            .all(|(file, _)| self.for_every_build(file))
            .then_some(side)
    }

    fn for_every_build(&self, file: usize) -> bool {
        self.files.get(file).is_some_and(|f| !constrained(f))
    }

    /// The finding for `method`, which the merge declares on the interface
    /// `ty`, if the merge broke it.
    fn judge(&self, ty: &str, method: &str) -> Option<Finding> {
        let side = self.conversion(ty)?;
        let [base, _, _, merged] = self.pkgs;
        let adder = self.pkgs[side.other().version()];
        if base.methods.contains_key(&(ty, method)) {
            return None;
        }
        let added = adder.methods.get(&(ty, method))?;
        let kept = merged.methods.get(&(ty, method))?;
        if !added
            .iter()
            .chain(kept)
            .all(|&(file, _)| self.for_every_build(file))
        {
            return None;
        }
        let &(file, pointer) = kept.first()?;
        let shown = match pointer {
            true => format!("(*{ty}).{method}"),
            false => format!("{ty}.{method}"),
        };
        Some(Finding {
            path: self.files.get(file)?.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: format!("{ty}.{method}"),
            side: Some(side),
            message: format!(
                "{} made `{ty}` an interface, but {} added the method `{shown}`; \
                 Go allows no methods on an interface type",
                side.name(),
                side.other().name(),
            ),
        })
    }

    /// The findings, one per file, for the literals and calls that only
    /// compile while `ty` is no interface. `out` has what other checks found.
    fn judge_uses(&self, ty: &str, out: &[Finding]) -> Option<Vec<Finding>> {
        let side = self.conversion(ty)?;
        let (x, y) = (side.version(), side.other().version());
        let read = |f: &FileAnalysis<'a>, v| read_uses(f, v, self.package, ty, None);
        // Otherwise it was broken before, or is promoted.
        let had = |m: &str| self.pkgs[y].methods.contains_key(&(ty, m));
        let found: Vec<Finding> = self
            .in_dir(self.dir)
            .filter(|f| f.src[y] != f.src[BASE] && !constrained(f))
            .filter_map(|f| self.new_use(f, side, ty, read, had, out))
            .collect();
        // A use on the converting side was broken before the merge.
        if !found.is_empty() {
            for f in self.in_dir(self.dir) {
                if !read(f, x)?.is_empty() {
                    return None;
                }
            }
        }
        Some(found)
    }

    /// The findings of [`judge_uses`](Self::judge_uses) for the files of the
    /// module's other directories. The package must be the only one of its own.
    fn judge_foreign(
        &self,
        ty: &str,
        modules: &GoModules,
        opaque: &[&str],
        out: &[Finding],
    ) -> Option<Vec<Finding>> {
        if !exported(ty) || self.package == "main" || self.package.ends_with("_test") {
            return None;
        }
        let side = self.conversion(ty)?;
        let (x, y) = (side.version(), side.other().version());
        let (module, path) = proven(self.dir, modules)?;
        let importers: Vec<&FileAnalysis<'a>> = self
            .files
            .iter()
            .copied()
            .filter(|f| may_use(f, y, self.dir, &path, ty))
            .collect();
        let for_every_build = |dir: &str| !self.in_dir(dir).any(constrained);
        let in_test = |file: usize| {
            let file = self.files.get(file);
            file.map_or(true, |f| is_test(f))
        };
        let mut types = self.pkgs.iter().filter_map(|p| p.only_type(ty));
        if importers.is_empty()
            || types.any(|(file, _)| in_test(file))
            || !for_every_build(self.dir)
        {
            return None;
        }
        let read = |f: &FileAnalysis<'a>, v| read_uses(f, v, self.package, ty, Some(&path));
        let had = |m: &str| {
            let declared = self.pkgs[y].methods.get(&(ty, m));
            exported(m) && declared.is_some_and(|all| !all.iter().any(|&(file, _)| in_test(file)))
        };
        let mut found = Vec::new();
        for f in importers {
            let dir = f.path.map(go_dir)?;
            if proven(dir, modules).map(|(at, _)| at) != Some(module) || !for_every_build(dir) {
                continue;
            }
            let Some(finding) = self.new_use(f, side, ty, read, had, out) else {
                continue;
            };
            // A file that can't be read may be of the importer's package.
            if !opaque.is_empty() {
                let tree = f.tree(MERGED)?;
                let name = package_name(&children(tree.root_node()), f.src[MERGED])?;
                if opaque.iter().any(|t| in_package(t, name)) {
                    continue;
                }
            }
            found.push(finding);
        }
        // A use on the converting side was broken before the merge.
        if !found.is_empty() {
            for f in self.in_dir(self.dir) {
                if !read_uses(f, x, self.package, ty, None)?.is_empty() {
                    return None;
                }
            }
            for f in self.files {
                if !read(f, x)?.is_empty() {
                    return None;
                }
            }
        }
        Some(found)
    }

    /// The files of a directory.
    fn in_dir<'s>(&'s self, dir: &'s str) -> impl Iterator<Item = &'m FileAnalysis<'a>> + 's {
        let files = self.files.iter().copied();
        files.filter(move |f| f.path.map(go_dir) == Some(dir))
    }

    /// The finding for the first use in `f` that the side without the
    /// interface added, if the merge broke it. `read` gives a version's uses,
    /// and `had` says whether `ty` had a method that `f` could call.
    fn new_use(
        &self,
        f: &FileAnalysis<'a>,
        side: MergeSide,
        ty: &str,
        read: impl Fn(&FileAnalysis<'a>, usize) -> Option<Vec<Use<'a>>>,
        had: impl Fn(&str) -> bool,
        out: &[Finding],
    ) -> Option<Finding> {
        let y = side.other().version();
        let Def::Concrete { literal } = self.pkgs[y].only_type(ty)?.1 else {
            return None;
        };
        // Each only if the one before has a use.
        let merged = read(f, MERGED).filter(|m| !m.is_empty())?;
        let added = read(f, y).filter(|a| !a.is_empty())?;
        let base = read(f, BASE)?;
        let times = |all: &[Use], u: &Use| all.iter().filter(|o| o.text == u.text).count();
        let reported = |symbol: &str| {
            out.iter()
                .any(|o| o.path.as_deref() == f.path && o.symbol == symbol)
        };
        let new = merged.iter().find(|u| {
            !u.unsure
                && times(&added, u) > times(&base, u)
                && match u.method {
                    None => literal && !reported(ty),
                    Some(m) => had(m) && !reported(m),
                }
        })?;
        let (symbol, what) = match new.method {
            None => (
                ty.to_string(),
                format!(
                    "the literal `{}`; an interface type has no literals",
                    new.shown
                ),
            ),
            Some(method) => (
                format!("{ty}.{method}"),
                format!(
                    "the call `{}` on a `*{}`; a pointer to an interface has no methods",
                    new.shown, new.written
                ),
            ),
        };
        Some(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol,
            side: Some(side),
            message: format!(
                "{} made `{ty}` an interface, but {} added {what}",
                side.name(),
                side.other().name(),
            ),
        })
    }
}

// ------------------------------------------------------------------ Uses

/// Longer literals and calls are not shown whole.
const SHOWN_MAX: usize = 40;

/// The expression as a message shows it: whole, or `short` if it is long.
fn shown(whole: &str, short: impl FnOnce() -> String) -> String {
    if whole.len() > SHOWN_MAX || whole.contains(['\n', '`']) {
        short()
    } else {
        whole.to_string()
    }
}

fn single_spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A literal of a type, or a call on a variable that is a pointer to it.
struct Use<'a> {
    /// The called method; `None` for a literal.
    method: Option<&'a str>,
    /// The whole expression, with single spaces.
    text: String,
    /// The expression as a message shows it.
    shown: String,
    /// The type as the file writes it: `K` or `a.K`.
    written: String,
    /// The variable is assigned again or shares its name, or another package
    /// may not write the literal: counted, not reported.
    unsure: bool,
}

impl<'a> Use<'a> {
    /// `head` and `short` make the shown text of a long expression.
    fn new(
        node: Node,
        head: &str,
        short: &str,
        method: Option<&'a str>,
        names: &Names<'_, 'a>,
    ) -> Option<Self> {
        let whole = text(node, names.src)?;
        Some(Self {
            method,
            text: single_spaced(whole),
            shown: shown(whole, || format!("{head}{short}")),
            written: names.written(),
            unsure: false,
        })
    }
}

/// How a file writes a type: `K` in its own package, `a.K` in another.
struct Names<'s, 'a> {
    ty: &'s str,
    /// The name of the import; `None` in the type's own package.
    qualifier: Option<&'s str>,
    scan: &'s GoUses<'a>,
    src: &'a str,
}

impl Names<'_, '_> {
    /// Whether the type node names the type.
    fn matches(&self, node: Node) -> bool {
        let Some(qualifier) = self.qualifier else {
            return node.kind() == "type_identifier" && text(node, self.src) == Some(self.ty);
        };
        let hidden = || {
            let bindings = self.scan.bindings.get(qualifier);
            let at = node.start_byte();
            bindings.is_some_and(|all| all.iter().any(|b| b.range.contains(&at)))
        };
        node.kind() == "qualified_type"
            && node_field(node, "package", self.src) == Some(qualifier)
            && node_field(node, "name", self.src) == Some(self.ty)
            && !hidden()
    }

    fn written(&self) -> String {
        match self.qualifier {
            Some(qualifier) => format!("{qualifier}.{}", self.ty),
            None => self.ty.to_string(),
        }
    }
}

/// The name that a file with these top-level nodes gives the import of exactly
/// `path`, a package named `package`: `Some(None)` if it has none, and `None`
/// if that is unclear.
fn import_name<'s>(
    decls: &[Node],
    path: &str,
    package: &'s str,
    src: &'s str,
) -> Option<Option<&'s str>> {
    let mut specs = Vec::new();
    for decl in decls.iter().filter(|d| d.kind() == "import_declaration") {
        for node in children(*decl) {
            match node.kind() {
                "import_spec_list" => specs.extend(children(node)),
                _ => specs.push(node),
            }
        }
    }
    let read = |spec: &Node| {
        let path = node_field(*spec, "path", src)?.trim_matches(['"', '`']);
        Some((node_field(*spec, "name", src), path))
    };
    let imports: Vec<(Option<&str>, &str)> = specs.iter().map(read).collect::<Option<_>>()?;
    let mut ours = imports.iter().filter(|(_, p)| *p == path);
    let alias = match (ours.next(), ours.next()) {
        (None, _) => return Some(None),
        (Some((alias, _)), None) => alias,
        (Some(_), Some(_)) => return None,
    };
    let name = match alias.unwrap_or(package) {
        "." => return None,
        "_" => return Some(None),
        name => name,
    };
    // Another import may have the same name.
    let last = |p: &'s str| p.rsplit('/').next().unwrap_or(p);
    let mut others = imports.iter().filter(|(_, p)| *p != path);
    (!others.any(|(alias, p)| alias.unwrap_or(last(p)) == name)).then_some(Some(name))
}

/// The literals of the type `ty` of `package` in version `v` of the file, and
/// the calls on variables written as `*ty` or `k := new(ty)`, in source order.
/// Without `import` the file must be in `package`, or it has none; with it, the
/// file is in another package and must import exactly that path. `None` if the
/// version can't be read or may give the type's name another meaning.
fn read_uses<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    package: &str,
    ty: &str,
    import: Option<&str>,
) -> Option<Vec<Use<'a>>> {
    let src = f.src[v];
    if import.is_some_and(|path| !src.contains(path)) || !mentions(src, ty) {
        return Some(Vec::new());
    }
    let tree = f.tree(v)?;
    let decls = children(tree.root_node());
    let qualifier = match import {
        Some(path) => import_name(&decls, path, package, src)?,
        None => None,
    };
    if match import {
        Some(_) => qualifier.is_none(),
        None => package_name(&decls, src)? != package,
    } {
        return Some(Vec::new());
    }
    let scan = GoUses::new(&tree, src, "");
    let bound = scan.bindings.get(ty);
    if import.is_none()
        && (scan.imports.contains_key(ty)
            || bound.is_some_and(|all| all.iter().any(|b| b.range.start != 0)))
    {
        return None;
    }
    let names = Names {
        ty,
        qualifier,
        scan: &scan,
        src,
    };
    // The name that decides what the type is.
    let first = qualifier.unwrap_or(ty);
    let mut other_meaning = false;
    let mut found: Vec<Use> = Vec::new();
    // The variables written as `*ty`, by name and start of their binding.
    let mut pointers: HashSet<(&str, usize)> = HashSet::new();
    let mut note = |node: Node, start: usize| {
        let ty_node = node.child_by_field_name("type");
        if ty_node.is_some_and(|t| is_pointer_to(t, &names)) {
            let mut c = node.walk();
            let vars = node.children_by_field_name("name", &mut c);
            pointers.extend(vars.filter_map(|n| Some((text(n, src)?, start))));
        }
    };
    // The variables of `k := new(ty)`, in the same way.
    let mut made: HashSet<(&str, usize)> = HashSet::new();
    // The variables that are assigned to, and where.
    let mut assigned: Vec<(&str, usize)> = Vec::new();
    let mut own_new = scan.imports.contains_key("new") || scan.bindings.contains_key("new");
    // The calls in `found`: their index, variable and offset. Judged after the
    // walk, as a package-level variable may be declared below its use.
    let mut calls: Vec<(usize, &str, usize)> = Vec::new();
    walk(&tree, |node| match node.kind() {
        "function_declaration" | "method_declaration" | "func_literal" => {
            own_new |= node.kind() == "function_declaration"
                && node.child_by_field_name("name").and_then(|n| text(n, src)) == Some("new");
            // `[K, V]` of `func (m *Map[K, V])` binds names too.
            let receiver = node.child_by_field_name("receiver");
            let args = receiver
                .and_then(|r| text(r, src))
                .and_then(|r| r.split_once('['));
            other_meaning |= args.is_some_and(|(_, args)| mentions(args, first));
            if let Some(body) = node.child_by_field_name("body") {
                for list in ["parameters", "result"] {
                    let list = node.child_by_field_name(list);
                    for p in list.map(children).unwrap_or_default() {
                        if p.kind() == "parameter_declaration" {
                            note(p, body.start_byte());
                        }
                    }
                }
            }
        }
        "var_spec" => {
            let start = if package_level(node) {
                0
            } else {
                node.end_byte()
            };
            note(node, start);
        }
        "type_parameter_declaration" => {
            let mut c = node.walk();
            for name in node.children_by_field_name("name", &mut c) {
                let name = text(name, src);
                other_meaning |= name == Some(first);
                own_new |= name == Some("new");
            }
        }
        "short_var_declaration" => {
            let list = |field| node.child_by_field_name(field).map(children);
            let (left, right) = (list("left"), list("right"));
            let (left, right) = (left.unwrap_or_default(), right.unwrap_or_default());
            if left.len() == right.len() {
                let pairs = left.into_iter().zip(right);
                let new = pairs.filter(|(_, value)| is_new_of(*value, &names));
                made.extend(new.filter_map(|(k, _)| Some((text(k, src)?, node.end_byte()))));
            }
        }
        // With `:=` the last two declare; that is a second binding anyway.
        "assignment_statement" | "range_clause" | "receive_statement" => {
            let left = node.child_by_field_name("left").map(children);
            let vars = left.unwrap_or_default().into_iter();
            let vars = vars.filter(|n| n.kind() == "identifier");
            assigned.extend(vars.filter_map(|n| Some((text(n, src)?, n.start_byte()))));
        }
        "composite_literal" => {
            let literal = node.child_by_field_name("type");
            if literal.is_some_and(|t| names.matches(t)) {
                let literal = Use::new(node, &names.written(), "{...}", None, &names);
                found.extend(literal.map(|literal| Use {
                    unsure: qualifier.is_some() && !names_its_fields(node, src),
                    ..literal
                }));
            }
        }
        "call_expression" => {
            if let Some((on, method)) = called(node, src) {
                let head = format!("{on}.{method}");
                if let Some(call) = Use::new(node, &head, "(...)", Some(method), &names) {
                    calls.push((found.len(), on, node.start_byte()));
                    found.push(call);
                }
            }
        }
        _ => {}
    });
    if other_meaning {
        return None;
    }
    let mut dropped: HashSet<usize> = HashSet::new();
    for (i, on, at) in calls {
        let all = scan.bindings.get(on).map_or(&[][..], Vec::as_slice);
        let around = || all.iter().filter(|b| b.range.contains(&at));
        let innermost = around().max_by_key(|b| b.range.start);
        // In another package these must be as sure as those of `new`.
        let strict = qualifier.is_some();
        if !strict && innermost.is_some_and(|b| pointers.contains(&(on, b.range.start))) {
            continue;
        }
        // `k, err := f()` in the same scope assigns to the `k` before it.
        let variable = innermost.and_then(|inner| {
            around().find(|b| {
                let at = (on, b.range.start);
                b.range.end == inner.range.end
                    && (made.contains(&at) || strict && pointers.contains(&at))
            })
        });
        let Some(variable) = variable else {
            dropped.insert(i);
            continue;
        };
        let scope = &variable.range;
        let shared = all
            .iter()
            .filter(|b| b.range.start < scope.end && scope.start < b.range.end)
            .count()
            > 1;
        let again = || {
            assigned
                .iter()
                .any(|(k, at)| *k == on && scope.contains(at))
        };
        if let Some(call) = found.get_mut(i) {
            let by_new = made.contains(&(on, scope.start));
            call.unsure = (by_new && own_new) || shared || again();
        }
    }
    let mut i = 0;
    found.retain(|_| {
        i += 1;
        !dropped.contains(&(i - 1))
    });
    Some(found)
}

/// `k` and `Run` of a call `k.Run(..)` on a plain identifier.
fn called<'a>(call: Node, src: &'a str) -> Option<(&'a str, &'a str)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "selector_expression" {
        return None;
    }
    let on = function.child_by_field_name("operand")?;
    if on.kind() != "identifier" {
        return None;
    }
    let method = function.child_by_field_name("field")?;
    Some((text(on, src)?, text(method, src)?))
}

/// Whether a literal is empty or has only exported fields with their names:
/// another package may not be able to write any other one.
fn names_its_fields(literal: Node, src: &str) -> bool {
    let named = |element: Node| {
        let mut key = children(element).into_iter().next()?;
        if key.kind() == "literal_element" {
            key = only(key)?;
        }
        let field = element.kind() == "keyed_element" && key.kind() == "identifier";
        Some(field && exported(text(key, src)?))
    };
    literal.child_by_field_name("body").is_some_and(|body| {
        let mut elements = children(body).into_iter();
        elements.all(|e| named(e) == Some(true))
    })
}

/// Whether the type is a pointer to the named type, like `*K`.
fn is_pointer_to(ty: Node, names: &Names) -> bool {
    ty.kind() == "pointer_type" && only(ty).is_some_and(|t| names.matches(t))
}

/// Whether the expression is `new` of the named type.
fn is_new_of(value: Node, names: &Names) -> bool {
    let field = |field| value.child_by_field_name(field);
    value.kind() == "call_expression"
        && field("function")
            .is_some_and(|f| f.kind() == "identifier" && text(f, names.src) == Some("new"))
        && field("arguments")
            .and_then(only)
            .is_some_and(|t| names.matches(t))
}

/// Whether a `var_spec` stands outside any function.
fn package_level(spec: Node) -> bool {
    let mut up = spec.parent();
    while let Some(node) = up.filter(|n| matches!(n.kind(), "var_spec_list" | "var_declaration")) {
        up = node.parent();
    }
    up.is_some_and(|n| n.kind() == "source_file")
}

/// Whether a line of `text` starts with the clause `package <name>`.
fn in_package(text: &str, name: &str) -> bool {
    text.lines().any(|l| {
        l.trim_start()
            .strip_prefix("package")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && mentions(rest, name))
    })
}

/// Whether only tests are built with the file, or its path is unknown.
fn is_test(f: &FileAnalysis) -> bool {
    f.path.map_or(true, |p| p.ends_with("_test.go"))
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

// ------------------------------------------------------- Removed methods

/// A method that one side seems to have removed from an interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Lost<'f> {
    dir: &'f str,
    ty: &'f str,
    method: &'f str,
    side: MergeSide,
}

/// The findings for calls that one side added of a method that the other
/// removed from an interface. `out` has what other checks found. `None` if a
/// file can't be read.
fn removed_methods(
    files: &[&FileAnalysis],
    opaque: &[&str],
    out: &[Finding],
) -> Option<Vec<Finding>> {
    let lost = lost_methods(files);
    if lost.is_empty() {
        return Some(Vec::new());
    }
    let merged = read_facts(files, MERGED, &lost)?;
    let called = |l: &Lost| {
        let mut pkgs = merged.iter().filter(|((dir, _), _)| *dir == l.dir);
        pkgs.any(|(_, pkg)| !calls_of(files, pkg, l).is_empty())
    };
    if !lost.iter().any(called) {
        return Some(Vec::new());
    }
    let base = read_facts(files, BASE, &lost)?;
    let ours = read_facts(files, OURS, &lost)?;
    let theirs = read_facts(files, THEIRS, &lost)?;
    let mut found = Vec::new();
    for l in &lost {
        for (key, merged) in merged.iter().filter(|((dir, _), _)| *dir == l.dir) {
            if opaque.iter().any(|t| in_package(t, key.1)) {
                continue;
            }
            if let (Some(base), Some(ours), Some(theirs)) =
                (base.get(key), ours.get(key), theirs.get(key))
            {
                let pkgs = [base, ours, theirs, merged].map(Vec::as_slice);
                found.extend(judge_removed(files, pkgs, l, out).unwrap_or_default());
            }
        }
    }
    Some(found)
}

/// The methods that no file of the directory lists any more on one side, while
/// the other changed a file there that selects the name. Reads no tree.
fn lost_methods<'f>(files: &[&'f FileAnalysis]) -> BTreeSet<Lost<'f>> {
    let mut lost = BTreeSet::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        for f in files.iter().filter(|f| f.src[x] != f.src[BASE]) {
            let Some(dir) = f.path.map(go_dir) else {
                continue;
            };
            let mut gone = interface_methods(f, BASE);
            if gone.is_empty() || ignored(dir) {
                continue;
            }
            for kept in interface_methods(f, x) {
                gone.remove(&kept);
            }
            let in_dir = || files.iter().filter(|g| g.path.map(go_dir) == Some(dir));
            gone.retain(|(_, method)| {
                in_dir().any(|g| {
                    g.src[y] != g.src[BASE]
                        && [y, MERGED].iter().all(|&v| selects(g.src[v], method))
                })
            });
            // The interface may have moved to another file.
            gone.retain(|pair| {
                in_dir().any(|g| type_entities(g, x).any(|t| t == (pair.0, true)))
                    && !in_dir().any(|g| interface_methods(g, x).contains(pair))
            });
            lost.extend(gone.into_iter().map(|(ty, method)| Lost {
                dir,
                ty,
                method,
                side,
            }));
        }
    }
    lost
}

/// The interfaces that are entities in version `v`, each with the names that
/// look like its methods.
fn interface_methods<'f>(f: &'f FileAnalysis, v: usize) -> BTreeSet<(&'f str, &'f str)> {
    let interfaces: BTreeSet<&str> = type_entities(f, v)
        .filter_map(|(name, interface)| interface.then_some(name))
        .collect();
    let mut found = BTreeSet::new();
    if interfaces.is_empty() {
        return found;
    }
    for e in f.entities[v].iter() {
        let name = strip_dup_suffix(&e.name);
        let text = f.src[v].get(e.span.clone()).unwrap_or_default();
        if let Some(&ty) = interfaces.get(name) {
            // An interface on one line is one entity.
            let code = text.lines().filter_map(|l| l.split("//").next());
            for line in code {
                let mut before: Vec<&str> = line.split('(').collect();
                before.pop();
                let words = before.into_iter().filter_map(|b| b.rsplit(not_word).next());
                found.extend(words.filter(|w| !w.is_empty()).map(|w| (ty, w)));
            }
        } else if let Some((ty, method)) = name.split_once('.') {
            if interfaces.contains(ty) && !method.contains('.') && text.contains('(') {
                found.insert((ty, method));
            }
        }
    }
    found
}

fn not_word(c: char) -> bool {
    !(c.is_alphanumeric() || c == '_')
}

/// Whether the text has `.name`, also with white space after the dot.
fn selects(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        let before = text.get(..i).unwrap_or_default();
        let after = text.get(i + name.len()..).unwrap_or_default();
        before.trim_end().ends_with('.') && (after.is_empty() || after.starts_with(not_word))
    })
}

/// What one version of a file says about interfaces and calls on them.
struct Facts<'a> {
    /// The index of the file.
    file: usize,
    /// The top-level types; `None` for any that is not an interface.
    types: Vec<(&'a str, Option<Interface<'a>>)>,
    /// The functions, with the name of their only result's type.
    functions: Vec<(&'a str, Option<&'a str>)>,
    calls: Vec<Call<'a>>,
    /// Names that may be something else than the package's in a part of the
    /// file. Only read for a file with calls or functions that return a type.
    hidden: HashSet<&'a str>,
}

struct Interface<'a> {
    methods: Vec<&'a str>,
    /// It has an element that is not a method.
    embeds: bool,
}

/// What a method is called on.
enum Operand<'a> {
    /// A variable written with this type.
    Variable(&'a str),
    /// The result of this function.
    Function(&'a str),
}

struct Call<'a> {
    on: Operand<'a>,
    method: &'a str,
    /// The whole call, with single spaces.
    text: String,
    /// The call as a message shows it.
    shown: String,
}

/// The [`Facts`] of a version's files, by directory and package name.
type PkgFacts<'a> = BTreeMap<(&'a str, &'a str), Vec<Facts<'a>>>;

/// The facts of version `v` of the files in the directories of `lost`; `None`
/// if one can't be read. Holds one tree at a time.
fn read_facts<'a>(
    files: &[&FileAnalysis<'a>],
    v: usize,
    lost: &BTreeSet<Lost>,
) -> Option<PkgFacts<'a>> {
    let mut pkgs = PkgFacts::new();
    for (i, f) in files.iter().enumerate() {
        let Some(dir) = f.path.map(go_dir) else {
            continue;
        };
        let here: Vec<&Lost> = lost.iter().filter(|l| l.dir == dir).collect();
        if here.is_empty() {
            continue;
        }
        let tree = f.tree(v)?;
        let src = f.src[v];
        let decls = children(tree.root_node());
        let Some(package) = package_name(&decls, src) else {
            continue; // No such file in this version.
        };
        let mut facts = Facts {
            file: i,
            types: Vec::new(),
            functions: Vec::new(),
            calls: Vec::new(),
            hidden: HashSet::new(),
        };
        for decl in decls {
            match decl.kind() {
                "type_declaration" => {
                    let specs = children(decl).into_iter();
                    let named = specs.filter_map(|s| Some((node_field(s, "name", src)?, s)));
                    facts
                        .types
                        .extend(named.map(|(name, s)| (name, interface(s, src))));
                }
                "function_declaration" => {
                    let name = node_field(decl, "name", src);
                    facts
                        .functions
                        .extend(name.map(|name| (name, only_result(decl, src))));
                }
                _ => {}
            }
        }
        let returns = |l: &&Lost| facts.functions.iter().any(|(_, ty)| *ty == Some(l.ty));
        if here.iter().any(|l| selects(src, l.method)) || here.iter().any(returns) {
            read_calls(&tree, src, &here, &mut facts);
        }
        pkgs.entry((dir, package)).or_default().push(facts);
    }
    Some(pkgs)
}

/// The methods of the interface that a `type_spec` declares.
fn interface<'a>(spec: Node, src: &'a str) -> Option<Interface<'a>> {
    if def(spec) != Def::Interface {
        return None;
    }
    let elements = children(spec.child_by_field_name("type")?);
    let named = elements.iter().filter(|e| e.kind() == "method_elem");
    let methods: Vec<&str> = named.filter_map(|e| node_field(*e, "name", src)).collect();
    Some(Interface {
        embeds: methods.len() != elements.len(),
        methods,
    })
}

/// The type of a function's only result, if that is a plain name and the
/// function is not generic.
fn only_result<'a>(function: Node, src: &'a str) -> Option<&'a str> {
    if function.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut result = function.child_by_field_name("result")?;
    if result.kind() == "parameter_list" {
        let param = only(result)?;
        let mut c = param.walk();
        if param.kind() != "parameter_declaration"
            || param.children_by_field_name("name", &mut c).count() > 1
        {
            return None;
        }
        result = param.child_by_field_name("type")?;
    }
    (result.kind() == "type_identifier").then(|| text(result, src))?
}

/// Add the calls of the methods in `lost`, and the hidden names.
fn read_calls<'a>(tree: &tree_sitter::Tree, src: &'a str, lost: &[&Lost], facts: &mut Facts<'a>) {
    let scan = GoUses::new(tree, src, "");
    let hidden = &mut facts.hidden;
    hidden.extend(scan.imports.keys());
    let inner = scan.bindings.iter();
    let inner = inner.filter(|(_, all)| all.iter().any(|b| b.range.start != 0));
    hidden.extend(inner.map(|(name, _)| name));
    let mut type_params: HashSet<&str> = HashSet::new();
    // The variables written with a plain type name, by name and start of
    // their binding.
    let mut typed: BTreeMap<(&str, usize), &str> = BTreeMap::new();
    let mut note = |node: Node, start: usize| {
        let ty = node.child_by_field_name("type");
        let ty = ty.filter(|t| t.kind() == "type_identifier");
        if let Some(ty) = ty.and_then(|t| text(t, src)) {
            let mut c = node.walk();
            let vars = node.children_by_field_name("name", &mut c);
            typed.extend(vars.filter_map(|n| Some(((text(n, src)?, start), ty))));
        }
    };
    // The calls, with the called identifier. Resolved after the walk, as a
    // package-level variable may be declared below its use.
    let mut calls: Vec<(Node, Node, &str)> = Vec::new();
    walk(tree, |node| match node.kind() {
        "function_declaration" | "method_declaration" | "func_literal" => {
            // `[K, V]` of `func (m *Map[K, V])` binds names too.
            let receiver = node_field(node, "receiver", src);
            if let Some((_, args)) = receiver.and_then(|r| r.split_once('[')) {
                type_params.extend(args.split(not_word));
            }
            if let Some(body) = node.child_by_field_name("body") {
                for list in ["parameters", "result"] {
                    let list = node.child_by_field_name(list);
                    for p in list.map(children).unwrap_or_default() {
                        if p.kind() == "parameter_declaration" {
                            note(p, body.start_byte());
                        }
                    }
                }
            }
        }
        "var_spec" => {
            let start = if package_level(node) {
                0
            } else {
                node.end_byte()
            };
            note(node, start);
        }
        "type_parameter_declaration" => {
            let mut c = node.walk();
            let names = node.children_by_field_name("name", &mut c);
            type_params.extend(names.filter_map(|n| text(n, src)));
        }
        "call_expression" => {
            let function = node.child_by_field_name("function");
            if let Some(function) = function.filter(|f| f.kind() == "selector_expression") {
                let method = node_field(function, "field", src);
                let method = method.filter(|m| lost.iter().any(|l| l.method == *m));
                let on = function.child_by_field_name("operand");
                calls.extend(on.zip(method).map(|(on, method)| (node, on, method)));
            }
        }
        _ => {}
    });
    let around = |name: &str, at: usize| {
        let all = scan.bindings.get(name).map_or(&[][..], Vec::as_slice);
        let around = all.iter().filter(move |b| b.range.contains(&at));
        around.map(|b| b.range.start).max()
    };
    let read = |(node, on, method): (Node, Node, &'a str)| {
        let at = node.start_byte();
        let (on, head) = match on.kind() {
            "identifier" => {
                let name = text(on, src)?;
                let ty = typed.get(&(name, around(name, at)?))?;
                (Operand::Variable(ty), name.to_string())
            }
            "call_expression" => {
                let callee = on.child_by_field_name("function")?;
                let name = text(callee, src)?;
                if callee.kind() != "identifier"
                    || on.child_by_field_name("type_arguments").is_some()
                    || around(name, at).is_some()
                    || scan.imports.contains_key(name)
                    || type_params.contains(name)
                {
                    return None;
                }
                (Operand::Function(name), format!("{name}(...)"))
            }
            _ => return None,
        };
        let whole = text(node, src)?;
        Some(Call {
            on,
            method,
            text: single_spaced(whole),
            shown: shown(whole, || format!("{head}.{method}(...)")),
        })
    };
    facts.calls = calls.into_iter().filter_map(read).collect();
    facts.hidden.extend(type_params);
}

/// The calls of the lost method on a value of its interface in one version of
/// a package: the index of the file, the call, and whether that is certain.
fn calls_of<'p, 'a>(
    files: &[&FileAnalysis],
    pkg: &'p [Facts<'a>],
    lost: &Lost,
) -> Vec<(usize, &'p Call<'a>, bool)> {
    let mut found = Vec::new();
    for facts in pkg {
        for call in facts.calls.iter().filter(|c| c.method == lost.method) {
            let sure = !facts.hidden.contains(lost.ty);
            let sure = match call.on {
                Operand::Variable(ty) if ty == lost.ty => sure,
                Operand::Variable(_) => continue,
                Operand::Function(name) => {
                    let all = pkg
                        .iter()
                        .flat_map(|p| p.functions.iter().map(move |f| (p, f)));
                    let mut all = all.filter(|(_, (n, _))| *n == name);
                    let (Some((at, (_, result))), None) = (all.next(), all.next()) else {
                        continue;
                    };
                    if *result != Some(lost.ty) {
                        continue;
                    }
                    sure && !at.hidden.contains(lost.ty)
                        && files.get(at.file).is_some_and(|f| !constrained(f))
                }
            };
            found.push((facts.file, call, sure));
        }
    }
    found
}

/// The findings, one per file, for the calls of a lost method that the merge
/// broke. `pkgs` is one package in the four versions.
fn judge_removed(
    files: &[&FileAnalysis],
    pkgs: [&[Facts]; 4],
    lost: &Lost,
    out: &[Finding],
) -> Option<Vec<Finding>> {
    let &Lost {
        ty, method, side, ..
    } = lost;
    let (x, y) = (side.version(), side.other().version());
    let mut only_tests = false;
    for (v, pkg) in pkgs.iter().enumerate() {
        let all = pkg.iter().flat_map(|p| p.types.iter().map(|t| (p.file, t)));
        let mut all = all.filter(|(_, (name, _))| *name == ty);
        let (Some((file, (_, Some(interface)))), None) = (all.next(), all.next()) else {
            return None;
        };
        let file = files.get(file)?;
        let listed = interface.methods.contains(&method);
        if interface.embeds || listed != (v == BASE || v == y) || constrained(file) {
            return None;
        }
        only_tests |= is_test(file);
    }
    // A call on the side without the method was broken before the merge.
    if !calls_of(files, pkgs[x], lost).is_empty() {
        return None;
    }
    let [base, added, merged] = [BASE, y, MERGED].map(|v| calls_of(files, pkgs[v], lost));
    let symbol = format!("{ty}.{method}");
    let mut found: Vec<Finding> = Vec::new();
    let mut done = BTreeSet::new();
    for (i, call, sure) in merged {
        let times = |all: &[(usize, &Call, bool)]| {
            let same = all
                .iter()
                .filter(|(j, c, _)| *j == i && c.text == call.text);
            same.count()
        };
        if !sure || done.contains(&i) || times(&added) <= times(&base) {
            continue;
        }
        done.insert(i);
        let f = files.get(i)?;
        let reported = out
            .iter()
            .any(|o| o.path.as_deref() == f.path && (o.symbol == method || o.symbol == symbol));
        if reported || constrained(f) || (only_tests && !is_test(f)) {
            continue;
        }
        found.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: symbol.clone(),
            side: Some(side),
            message: format!(
                "{} removed the method `{method}` from the interface `{ty}`, \
                 but {} added the call `{}` on a value of that type",
                side.name(),
                side.other().name(),
                call.shown,
            ),
        });
    }
    Some(found)
}

// -------------------------------------------------------------- Packages

/// What a type declaration says the type is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Def {
    Interface,
    /// A type literal that can have methods, and whether it has composite
    /// literals (`K{}`).
    Concrete {
        literal: bool,
    },
    /// An alias, a generic type, or a type named after another.
    Unknown,
}

/// What one version of the merge's files declares at the top level of one
/// package. Files are indices.
#[derive(Default)]
struct Pkg<'a> {
    types: BTreeMap<&'a str, Vec<(usize, Def)>>,
    /// (type, method) -> the files that declare it, and whether the receiver
    /// is a pointer.
    methods: BTreeMap<(&'a str, &'a str), Vec<(usize, bool)>>,
}

/// The packages of one version, by directory and name.
type Pkgs<'a> = BTreeMap<(&'a str, &'a str), Pkg<'a>>;

impl<'a> Pkg<'a> {
    /// The only declaration of `name`: its file and what it is.
    fn only_type(&self, name: &str) -> Option<(usize, Def)> {
        match self.types.get(name)?.as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// The methods declared on an interface, with their type.
    fn candidates(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.methods
            .keys()
            .copied()
            .filter(|(ty, _)| matches!(self.only_type(ty), Some((_, Def::Interface))))
    }
}

/// The packages of version `v`; `None` if a file can't be read.
fn collect<'a>(files: &[&FileAnalysis<'a>], v: usize) -> Option<Pkgs<'a>> {
    let mut pkgs = Pkgs::new();
    for (i, f) in files.iter().enumerate() {
        let Some(path) = f.path else { continue };
        let tree = f.tree(v)?;
        let src = f.src[v];
        let decls = children(tree.root_node());
        let Some(name) = package_name(&decls, src) else {
            continue; // No such file in this version.
        };
        let dir = go_dir(path);
        let pkg = pkgs.entry((dir, name)).or_default();
        for decl in decls {
            match decl.kind() {
                "type_declaration" => {
                    for spec in children(decl) {
                        if let Some(name) =
                            spec.child_by_field_name("name").and_then(|n| text(n, src))
                        {
                            pkg.types.entry(name).or_default().push((i, def(spec)));
                        }
                    }
                }
                "method_declaration" => {
                    if let Some((ty, method, pointer)) = method(decl, src) {
                        let at = pkg.methods.entry((ty, method)).or_default();
                        at.push((i, pointer));
                    }
                }
                _ => {}
            }
        }
    }
    Some(pkgs)
}

/// The name in the package clause among a file's top-level nodes.
fn package_name<'a>(decls: &[Node], src: &'a str) -> Option<&'a str> {
    let clause = decls.iter().find(|n| n.kind() == "package_clause")?;
    text(*children(*clause).first()?, src)
}

/// What a `type_spec` or a `type_alias` declares.
fn def(spec: Node) -> Def {
    if spec.kind() != "type_spec" || spec.child_by_field_name("type_parameters").is_some() {
        return Def::Unknown;
    }
    match spec.child_by_field_name("type").map(|t| t.kind()) {
        Some("interface_type") => Def::Interface,
        Some("struct_type" | "map_type" | "slice_type" | "array_type") => {
            Def::Concrete { literal: true }
        }
        Some("function_type" | "channel_type") => Def::Concrete { literal: false },
        _ => Def::Unknown,
    }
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

    const K: &str = "package a\n\ntype K struct{}\n";
    const INTERFACE: &str = "package a\n\ntype K interface{ Run() }\n";
    const USE: &str = "package a\n\nfunc G() { _ = K{} }\n";
    const NEW: &str = "package a\n\nfunc G() {\n\tk := new(K)\n\tk.Run()\n}\n";
    const OTHER: &str = "package a\n\nfunc G() {}\n";
    const FOREIGN: &str = "package b\n\nimport \"m/a\"\n\nvar X = a.K{}\n";
    /// The paths of two files of one package, and of two packages.
    const OWN: [&str; 2] = ["a/k.go", "a/u.go"];
    const APART: [&str; 2] = ["a/k.go", "b/u.go"];

    /// The files as `[base, ours, theirs, merged]`, without their trees.
    fn analyzed<'a>(files: &[[&'a str; 4]], paths: [&'a str; 2]) -> Vec<FileAnalysis<'a>> {
        files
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
            .collect()
    }

    /// The findings, and the most source bytes parsed again at once.
    fn cost(files: &[[&str; 4]]) -> (usize, usize) {
        cost_in(files, OWN, &Default::default())
    }

    /// [`cost`] of files at these `paths`, in these `modules`.
    fn cost_in(files: &[[&str; 4]], paths: [&str; 2], modules: &GoModules) -> (usize, usize) {
        let files = analyzed(files, paths);
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], modules, &mut out));
        (out.len(), peak)
    }

    #[test]
    fn a_conversion_needs_an_interface_and_a_use_of_the_name() {
        let doc =
            |text: &str| text.replace("type K", "// K interface\n// type K interface\ntype K");
        let grouped =
            |ty: &str| format!("package a\n\ntype (\n\tN int\n\n\t// K is a type.\n\tK {ty}\n)\n");
        let two = INTERFACE.replace("{ Run() }", "{\n\tRun()\n\tStop()\n}");
        let field = K.replace("{}", "{\n\tx interface{}\n}");
        let one_line = K.replace("{}", "{ x interface{} }");
        let alias = K.replace("K struct{}", "K = interface{}");
        let (doc_k, doc_i) = (doc(K), doc(INTERFACE));
        let (group_k, group_i) = (grouped("struct{}"), grouped("interface{ Run() }"));
        let ours = |base, ours| [base, ours, base, ours];
        let added = |text| ["", "", text, text];
        for (name, files, want) in [
            ("converted", [ours(K, INTERFACE), added(USE)], true),
            ("doc comment", [ours(&doc_k, &doc_i), added(USE)], true),
            ("group", [ours(&group_k, &group_i), added(USE)], true),
            ("a new method", [ours(INTERFACE, &two), added(USE)], false),
            ("a new field", [ours(K, &field), added(USE)], false),
            ("a one-line field", [ours(K, &one_line), added(USE)], false),
            ("an alias", [ours(K, &alias), added(USE)], false),
            ("a new interface", [ours("", INTERFACE), added(USE)], false),
            ("no use", [ours(K, INTERFACE), added(OTHER)], false),
            ("one side", [ours(K, INTERFACE), ours("", USE)], false),
        ] {
            let files = analyzed(&files, OWN);
            let files: Vec<&FileAnalysis> = files.iter().collect();
            let mut found = BTreeSet::new();
            let peak = reparsed::peak_of(|| found = conversions(&files, &Default::default()));
            let want: BTreeSet<_> = want.then_some(("a", "K")).into_iter().collect();
            assert_eq!((found, peak), (want, 0), "{name}");
        }
    }

    #[test]
    fn no_tree_is_read_without_an_interface() {
        let edited = K.replace("{}", "{ n int }");
        for used in [USE, NEW] {
            let files = [[K, &edited, K, &edited], ["", "", used, used]];
            assert_eq!(cost(&files), (0, 0));
        }
    }

    #[test]
    fn only_the_merge_is_read_without_a_conversion() {
        let padded = format!("{INTERFACE}\n// {}\n", "x".repeat(500));
        let edited = INTERFACE.replace("Run()", "Run(); Stop()");
        let (found, peak) = cost(&[[&padded, &edited, &padded, &edited], ["", "", USE, USE]]);
        assert_eq!(found, 0);
        assert!(peak <= edited.len().max(USE.len()), "{peak}");
    }

    #[test]
    fn a_conversion_with_a_use_reads_one_tree_at_a_time() {
        let method = format!("{K}\nfunc (K) Run() {{}}\n");
        for (k, used) in [(K, USE), (method.as_str(), NEW)] {
            let files = [[k, INTERFACE, k, INTERFACE], ["", "", used, used]];
            let (found, peak) = cost(&files);
            assert_eq!(found, 1, "{used}");
            let longest = k.len().max(INTERFACE.len()).max(used.len());
            assert!(peak <= longest, "{peak}");
        }
    }

    #[test]
    fn a_conversion_is_seen_from_another_package_without_a_tree() {
        let known: GoModules = [(); 4].map(|()| vec![("", "m")]);
        let unknown = GoModules::default();
        let edited = K.replace("{}", "{ n int }");
        let converted = [K, INTERFACE, K, INTERFACE];
        let used = ["", "", FOREIGN, FOREIGN];
        let other_import = FOREIGN.replace("m/a", "x/a");
        let other_type = FOREIGN.replace("a.K", "a.J");
        let (lower_k, lower_i) = (K.replace('K', "k"), INTERFACE.replace('K', "k"));
        let lower_use = FOREIGN.replace("a.K", "a.k");
        for (name, files, modules, want) in [
            ("converted", [converted, used], &known, true),
            ("no go.mod", [converted, used], &unknown, false),
            (
                "a new field",
                [[K, &edited, K, &edited], used],
                &known,
                false,
            ),
            (
                "one side",
                [converted, ["", FOREIGN, "", FOREIGN]],
                &known,
                false,
            ),
            (
                "another import",
                [converted, ["", "", &other_import, &other_import]],
                &known,
                false,
            ),
            (
                "another type",
                [converted, ["", "", &other_type, &other_type]],
                &known,
                false,
            ),
            (
                "not exported",
                [
                    [&lower_k, &lower_i, &lower_k, &lower_i],
                    ["", "", &lower_use, &lower_use],
                ],
                &known,
                false,
            ),
        ] {
            let analyses = analyzed(&files, APART);
            let analyses: Vec<&FileAnalysis> = analyses.iter().collect();
            let mut found = BTreeSet::new();
            let peak = reparsed::peak_of(|| found = conversions(&analyses, modules));
            let expected: BTreeSet<_> = want.then_some(("a", "K")).into_iter().collect();
            assert_eq!((found, peak), (expected, 0), "{name}");
            let (count, peak) = cost_in(&files, APART, modules);
            assert_eq!(count, usize::from(want), "{name}");
            let longest = files.iter().flatten().map(|t| t.len()).max();
            assert!(Some(peak) <= longest, "{name}: {peak}");
        }
        let edited = [[K, &edited, K, &edited], used];
        assert_eq!(cost_in(&edited, APART, &known), (0, 0));
    }

    const STOPS: &str = "package a\n\ntype I interface {\n\tRun()\n\tStop()\n}\n\n\
                         type D struct{}\n\nfunc (D) Stop() {}\n";
    const CALL: &str = "package a\n\nfunc G(i I) { i.Stop() }\n";

    /// What `removed_methods` finds, and the most bytes parsed again at once.
    fn removal_cost(files: &[[&str; 4]]) -> (usize, usize) {
        let files = analyzed(files, OWN);
        let files: Vec<&FileAnalysis> = files.iter().collect();
        let mut found = None;
        let peak = reparsed::peak_of(|| found = removed_methods(&files, &[], &[]));
        (found.unwrap().len(), peak)
    }

    #[test]
    fn no_tree_is_read_unless_an_interface_lost_a_method_that_is_selected() {
        let gone = STOPS.replace("\tStop()\n", "");
        let added = STOPS.replace("\tStop()\n", "\tStop()\n\tHalt()\n");
        let commented = STOPS.replace("\tStop()\n", "\t// Stop() stops.\n\tStop()\n");
        let doc = STOPS.replace("type I", "// I has Old() too.\ntype I");
        let of_type = STOPS.replace("func (D) Stop() {}\n", "");
        let one_line = "package a\n\ntype I interface{ Run(); Stop() }\n";
        let one_line_gone = "package a\n\n// Not Stop().\ntype I interface{ Run() }\n";
        let mention = CALL.replace("i.Stop()", "Stop(); i.Stopped()");
        for (name, base, x, used, want) in [
            ("removed", STOPS, gone.as_str(), CALL, true),
            ("removed from one line", one_line, one_line_gone, CALL, true),
            ("only added", STOPS, &added, CALL, false),
            ("only commented", STOPS, &commented, CALL, false),
            ("only another doc comment", &doc, STOPS, CALL, false),
            ("only the method of a type", STOPS, &of_type, CALL, false),
            ("no selection", STOPS, &gone, OTHER, false),
            ("another name", STOPS, &gone, &mention, false),
            ("no interface any more", STOPS, K, CALL, false),
        ] {
            let (found, peak) = removal_cost(&[[base, x, base, x], ["", "", used, used]]);
            assert_eq!((found, peak > 0), (usize::from(want), want), "{name}");
            let longest = base.len().max(x.len()).max(used.len());
            assert!(peak <= longest, "{name}: {peak}");
        }
        let one_side = [[STOPS, &gone, STOPS, &gone], ["", CALL, "", CALL]];
        assert_eq!(removal_cost(&one_side), (0, 0), "one side");
    }

    #[test]
    fn only_the_merge_is_read_without_a_call_on_the_interface() {
        let gone = STOPS.replace("\tStop()\n", "");
        let padded = format!("{STOPS}\n// {}\n", "x".repeat(500));
        let used = CALL.replace("i I", "i D");
        let (found, peak) =
            removal_cost(&[[&padded, &gone, &padded, &gone], ["", "", &used, &used]]);
        assert_eq!(found, 0);
        assert!(peak > 0 && peak <= gone.len().max(used.len()), "{peak}");
    }

    #[test]
    fn a_selected_name_is_a_whole_word_after_a_dot() {
        for (text, want) in [
            ("i.Stop()", true),
            ("i.\n\tStop()", true),
            ("i.Stop", true),
            ("Stop()", false),
            ("i.Stopped()", false),
            ("i.NonStop()", false),
            ("é.Stopé", false),
        ] {
            assert_eq!(selects(text, "Stop"), want, "{text}");
        }
    }
}
