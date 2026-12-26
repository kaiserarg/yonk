//! Part of check 1, [`FindingKind::BrokenReference`]: one side gives a Go type
//! type parameters (`type Set[T comparable] ...`), the other adds a use of it
//! as it was (`func use(s Set)`). Git merges this cleanly, but Go never infers
//! the arguments of a generic type, so the result does not compile.
//!
//! # What counts
//!
//! The type must be declared exactly once in every version of the merge's
//! files of one package (a directory and a package name): without type
//! parameters in base and on the side that adds the use, with them on the
//! other side and in the merge. The side that made it generic must have no
//! use without arguments left, or it was broken before the merge.
//!
//! Uses in the type's own declaration and methods are not reported. Anything
//! unclear is left out: aliases, a name that a file of the package also gives
//! to something else (a local, a type parameter), build constraints (another
//! file may declare the type again), files that can't be read, and a file
//! without a path (its package is unknown).
//!
//! # Other packages
//!
//! A use from another package (`var s a.Set`) is reported when the file
//! imports exactly the path of the type's package: a `go.mod` that every
//! version agrees on holds both directories. The name must be exported, no
//! local or type parameter may hide the package's name, and no file of the
//! type's directory in the merge may have a build constraint. The side that
//! made the type generic must have no such use left in any file, not even as a
//! value.
//!
//! Missed on purpose: uses the grammar can't tell from a value or a call, like
//! the conversions `Set(v)` and `a.Set(v)` and the type argument in
//! `Map[a.Set](x)` where it is parsed as an index, dot imports, and uses from
//! other packages when no `go.mod` is known.
//!
//! # Narrowed constraints
//!
//! The same break with a type parameter's constraint (bead yonk-1lp83.327):
//! one side narrows it (`~int | ~string` to `~int`, or `any` to
//! `comparable`), the other adds a use with a type argument that only the old
//! one allows. The argument is written (`a.Sum[string]`, `a.Set[[]string]`) or
//! follows from a literal (`a.Sum("x")`), in the package itself or in one that
//! imports it.
//!
//! Only constraints that are surely known count: `any`, `comparable`, and
//! unions of predeclared basic types, written in the list or as the only
//! element of a plain interface of the package. So do only arguments that are
//! predeclared basic types, or slices, maps, functions and arrays of these,
//! which no `comparable` and no such union allows. The type or function must be
//! declared once in every version, with as many type parameters, and no file of
//! its directory may have a build constraint. The side that narrowed the
//! constraint must have no such use left in any file.
//!
//! Missed on purpose: constraints with methods, several elements or embedded
//! interfaces, or from outside the merge or the package; named types, aliases,
//! type parameters, structs, interfaces, pointers and channels as arguments;
//! dot imports. In calls without type arguments also: variables and other
//! expressions as arguments, functions with several type parameters, variadic
//! ones or ones with a parameter like `[]T`, and a number where one exact type
//! is left (`interface{ float64 }`), as Go then infers that type.
//!
//! # Cost
//!
//! A look at the text of the type declarations in changed Go files. Trees are
//! read only when one side made a type of base generic and the other side
//! changed a file that has the type's name and is in the type's directory or
//! has its import path; then only those of the files in the type's directory
//! that have the name and, for an exported type, of the files that have both
//! the name and the import path.
//!
//! For constraints, a look at the type parameter lists in changed Go files, and
//! at the package's other lists when an interface without methods changed.
//! Trees are read only when a list, or such an interface that it names,
//! changed, under the same condition on the other side's files. The uses are
//! looked for only when a known constraint surely changed.

use super::{
    arity::GoModules, go_dir, mentions, node_field, strip_dup_suffix, walk, FileAnalysis, Finding,
    FindingKind, GoUses, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::entity::EntityKind;
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};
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
    for (dir, types) in candidates(files, modules) {
        let own: Vec<&FileAnalysis> = go_files(files)
            .filter(|(d, _)| *d == dir)
            .map(|(_, f)| f)
            .collect();
        // A file that can't be read may declare anything.
        if skipped_dir(dir) || !own.iter().all(|f| (0..4).all(|v| f.tree_ok(v))) {
            continue;
        }
        let names: Vec<&str> = types.iter().map(|&(name, _)| name).collect();
        let facts: Option<Vec<[Facts; 4]>> = own
            .iter()
            .map(|f| {
                Some([
                    Facts::read(f, BASE, &names)?,
                    Facts::read(f, OURS, &names)?,
                    Facts::read(f, THEIRS, &names)?,
                    Facts::read(f, MERGED, &names)?,
                ])
            })
            .collect();
        let Some(facts) = facts else { continue };
        let others = sure_import(dir, modules).map(|(module, path)| Others {
            files,
            modules,
            module,
            path,
        });
        for (name, side) in types {
            judge(&own, &facts, opaque, name, side, others.as_ref(), out);
        }
    }
    for (dir, names) in narrowed(files, modules) {
        let own: Vec<&FileAnalysis> = go_files(files)
            .filter(|(d, _)| *d == dir)
            .map(|(_, f)| f)
            .collect();
        let sure = |f: &&FileAnalysis| (0..4).all(|v| f.tree_ok(v)) && !constrained(f);
        if skipped_dir(dir) || !own.iter().all(sure) {
            continue;
        }
        let others = sure_import(dir, modules).map(|(module, path)| Others {
            files,
            modules,
            module,
            path,
        });
        for (name, side) in names {
            judge_narrowed(files, &own, opaque, name, side, others.as_ref(), out);
        }
    }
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

/// By directory, the types that one side seems to have made generic, with that
/// side, when the other side changed a file that has the name and is in the
/// directory or has its import path. Reads no tree.
fn candidates<'a>(
    files: &[FileAnalysis<'a>],
    modules: &GoModules,
) -> BTreeMap<&'a str, BTreeSet<(&'a str, MergeSide)>> {
    let mut found: BTreeMap<&str, BTreeSet<(&str, MergeSide)>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        for (dir, f) in go_files(files) {
            let v = side.version();
            if f.src[v] == f.src[BASE] {
                continue;
            }
            for name in type_texts(f, v).flat_map(generic_names) {
                found.entry(dir).or_default().insert((name, side));
            }
        }
    }
    found.retain(|dir, types| {
        let import = sure_import(dir, modules);
        types.retain(|&(name, side)| {
            let mut in_base = false;
            for (_, f) in go_files(files).filter(|(d, _)| d == dir) {
                for text in type_texts(f, BASE) {
                    if generic_names(text).any(|n| n == name) {
                        return false;
                    }
                    in_base |= mentions(text, name);
                }
            }
            in_base && may_use(files, dir, name, side.other().version(), import.as_ref())
        });
        !types.is_empty()
    });
    found
}

/// Whether version `user` changed a file that has the name and is in `dir` or
/// has its import path, by their texts.
fn may_use(
    files: &[FileAnalysis],
    dir: &str,
    name: &str,
    user: usize,
    import: Option<&(&str, String)>,
) -> bool {
    let path = import.filter(|_| exported(name)).map(|(_, path)| path);
    go_files(files).any(|(d, f)| {
        let text = f.src[user];
        text != f.src[BASE]
            && ((d == dir && text.contains(name))
                || path.is_some_and(|path| has_both(text, name, path)))
    })
}

/// The texts of the type declarations in version `v`, without the members the
/// parser splits off.
fn type_texts<'f, 'a>(f: &'f FileAnalysis<'a>, v: usize) -> impl Iterator<Item = &'a str> + 'f {
    let src = f.src[v];
    f.entities[v]
        .iter()
        .filter(|e| e.kind == EntityKind::Type && !e.name.contains('.'))
        .filter_map(move |e| src.get(e.span.clone()))
}

/// The names that a line of a type declaration's text seems to declare with
/// type parameters: `Set[T any]`, but not `Set [4]int` or `Set []int`.
fn generic_names(text: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    text.split_inclusive('\n').filter_map(move |line| {
        let rest = text.get(start..)?.trim_start_matches([' ', '\t']);
        start += line.len();
        let rest = match rest.strip_prefix("type") {
            Some(spec) if spec.starts_with([' ', '\t']) => spec.trim_start_matches([' ', '\t']),
            _ => rest,
        };
        let (name, rest) = identifier(rest)?;
        type_parameters(rest).map(|_| name)
    })
}

/// The text from the type parameters on, if `rest`, what follows a declared
/// name, seems to start with a list of them.
fn type_parameters(rest: &str) -> Option<&str> {
    let params = rest.trim_start_matches([' ', '\t']).strip_prefix('[')?;
    let (_, rest) = identifier(params.trim_start())?;
    rest.starts_with(|c: char| c.is_whitespace() || c == ',')
        .then_some(params)
}

/// The identifier `text` starts with, and what follows it.
fn identifier(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(text.len());
    (end > 0 && !text.starts_with(char::is_numeric)).then(|| text.split_at(end))
}

/// Report the added uses of `name`, which `side` seems to have made generic,
/// once per file. `facts` has the four versions of each of `files`, those of
/// the type's directory.
fn judge(
    files: &[&FileAnalysis],
    facts: &[[Facts; 4]],
    opaque: &[&str],
    name: &str,
    side: MergeSide,
    others: Option<&Others>,
    out: &mut Vec<Finding>,
) {
    let (generic, user) = (side.version(), side.other().version());
    let packages: BTreeSet<&str> = facts
        .iter()
        .filter(|f| f[MERGED].of(name).is_some_and(|t| !t.decls.is_empty()))
        .map(|f| f[MERGED].package)
        .collect();
    for package in packages {
        // What each file of the package says about the name in version `v`.
        let of = |v: usize| {
            facts
                .iter()
                .enumerate()
                .filter(move |(_, f)| f[v].package == package)
                .filter_map(move |(i, f)| Some((i, f[v].of(name)?)))
        };
        let declared = (0..4).all(|v| {
            let want = match v == generic || v == MERGED {
                true => Decl::Generic,
                false => Decl::Plain,
            };
            let mut decls = of(v).flat_map(|(i, t)| t.decls.iter().map(move |d| (i, *d)));
            match (decls.next(), decls.next()) {
                (Some((i, decl)), None) => {
                    decl == want && files.get(i).is_some_and(|f| !constrained(f))
                }
                _ => false,
            }
        });
        if !declared
            || (0..4).any(|v| of(v).any(|(_, t)| t.rebound))
            || of(generic).any(|(_, t)| t.own + t.other > 0)
            || opaque.iter().any(|t| in_package(t, package))
        {
            continue;
        }
        for (f, facts) in files.iter().zip(facts) {
            let uses = |v: usize| facts[v].of(name).map_or(0, |t| t.other);
            if facts[MERGED].package != package
                || facts[user].package != package
                || uses(MERGED) == 0
                || uses(user) <= uses(BASE)
                || constrained(f)
            {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} made `{name}` generic, but {} added a use of `{name}` with no type \
                     arguments",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
        // Other packages can't import `main`, nor what a test file declares.
        let in_test = |(i, t): (usize, &TypeFacts)| {
            let path = files.get(i).and_then(|f| f.path);
            !t.decls.is_empty() && path.map_or(true, |p| p.ends_with("_test.go"))
        };
        if let Some(others) = others {
            if exported(name)
                && package != "main"
                && !of(MERGED).any(in_test)
                && !files.iter().any(|f| constrained(f))
            {
                others.judge(opaque, name, package, side, out);
            }
        }
    }
}

/// Where uses of a type from other packages are looked for.
struct Others<'x, 'a> {
    /// Every file of the merge.
    files: &'x [FileAnalysis<'a>],
    modules: &'x GoModules<'x>,
    /// The directory of the module that holds the type.
    module: &'x str,
    /// The import path of the type's package.
    path: String,
}

impl Others<'_, '_> {
    /// Report the added uses of `name`, a type of `package` that `side` surely
    /// made generic, once per file that imports the package.
    fn judge(
        &self,
        opaque: &[&str],
        name: &str,
        package: &str,
        side: MergeSide,
        out: &mut Vec<Finding>,
    ) {
        let (generic, user) = (side.version(), side.other().version());
        let has = |text: &str| has_both(text, name, &self.path);
        let added = |f: &FileAnalysis| f.src[user] != f.src[BASE] && has(f.src[user]);
        if !go_files(self.files).any(|(_, f)| added(f)) || opaque.iter().any(|t| has(t)) {
            return;
        }
        let importers: Vec<_> = go_files(self.files)
            .filter(|(_, f)| f.src.iter().any(|t| has(t)))
            .collect();
        // A file that can't be read may be broken already.
        if !importers.iter().all(|(_, f)| (0..4).all(|v| f.tree_ok(v))) {
            return;
        }
        let uses = |f: &FileAnalysis, v: usize| qualified_uses(f, v, name, &self.path, package);
        for (_, f) in &importers {
            if uses(f, generic).map_or(true, |all| !all.is_empty()) {
                return;
            }
        }
        for (dir, f) in importers {
            if !self.can_import(dir, f, package) || !added(f) || constrained(f) {
                continue;
            }
            let types = |v: usize| -> Option<Vec<String>> {
                let all = uses(f, v)?.into_iter().filter(|u| u.in_type);
                Some(all.map(|u| u.package).collect())
            };
            let (Some(base), Some(added), Some(merged)) = (types(BASE), types(user), types(MERGED))
            else {
                continue;
            };
            let Some(local) = merged.iter().find(|l| added.contains(l)) else {
                continue;
            };
            if added.len() <= base.len() {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} made `{name}` generic, but {} added a use of `{local}.{name}` with no \
                     type arguments",
                    side.name(),
                    side.other().name(),
                ),
            });
        }
    }
}

impl Others<'_, '_> {
    /// Whether `f` in `dir` surely gets this module's `package` by the import
    /// path. The package itself can't import its own path, its `_test` can.
    fn can_import(&self, dir: &str, f: &FileAnalysis, package: &str) -> bool {
        sure_import(dir, self.modules).is_some_and(|(at, path)| {
            at == self.module && (path != self.path || !in_package(f.src[MERGED], package))
        })
    }
}

/// A use `package.name` without type arguments.
struct Qualified {
    /// The package's name in the file.
    package: String,
    /// Whether it is surely a type there, not a value or a conversion.
    in_type: bool,
}

/// The uses without type arguments in version `v` of `name` from the package
/// `package`, imported from exactly `path`. `None` if the version can't be
/// read.
fn qualified_uses(
    f: &FileAnalysis,
    v: usize,
    name: &str,
    path: &str,
    package: &str,
) -> Option<Vec<Qualified>> {
    let src = f.src[v];
    if !has_both(src, name, path) {
        return Some(Vec::new());
    }
    let tree = f.tree(v).filter(|_| f.tree_ok(v))?;
    let mut locals = BTreeSet::new();
    let mut parameters = BTreeSet::new();
    let mut found = Vec::new();
    walk(&tree, |node| match node.kind() {
        "import_spec" => {
            let imported = node_field(node, "path", src);
            if imported.map(|p| p.trim_matches(['"', '`'])) == Some(path) {
                locals.insert(node_field(node, "name", src).unwrap_or(package));
            }
        }
        "type_parameter_declaration" => {
            let mut c = node.walk();
            let names = node.children_by_field_name("name", &mut c);
            parameters.extend(names.filter_map(|n| src.get(n.byte_range())));
        }
        kind @ ("qualified_type" | "selector_expression") => {
            let in_type = kind == "qualified_type";
            let (left, right) = match in_type {
                true => ("package", "name"),
                false => ("operand", "field"),
            };
            if node_field(node, right, src) == Some(name) && !has_arguments(node, src) {
                let local = node_field(node, left, src);
                found.extend(local.map(|l| (node.start_byte(), l, in_type)));
            }
        }
        _ => {}
    });
    found.retain(|(_, local, _)| locals.contains(local) && !parameters.contains(local));
    if found.is_empty() {
        return Some(Vec::new());
    }
    let bound = GoUses::new(&tree, src, "");
    found.retain(|(at, local, _)| {
        let all = bound.bindings.get(local);
        !all.is_some_and(|all| all.iter().any(|b| b.range.contains(at)))
    });
    let uses = found.into_iter().map(|(_, local, in_type)| Qualified {
        package: local.to_string(),
        in_type,
    });
    Some(uses.collect())
}

/// Whether type arguments follow the qualified name `node`. The text decides
/// too, as the grammar reads some of them as an index or an array.
fn has_arguments(node: Node, src: &str) -> bool {
    let parent = node.parent().is_some_and(|p| {
        matches!(
            p.kind(),
            "generic_type" | "type_instantiation_expression" | "type_conversion_expression"
        ) && p.child_by_field_name("type") == Some(node)
    });
    let after = src.get(node.end_byte()..).unwrap_or_default();
    parent || after.trim_start_matches([' ', '\t']).starts_with('[')
}

/// Whether `text` has the word `name` and the import path `path`.
fn has_both(text: &str, name: &str, path: &str) -> bool {
    text.contains(path) && mentions(text, name)
}

/// Whether other packages see the name.
fn exported(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// The directory of the module that holds `dir` and the import path of the
/// package in `dir`, if they are known and the same in every version.
fn sure_import<'m>(dir: &str, modules: &GoModules<'m>) -> Option<(&'m str, String)> {
    if skipped_dir(dir) {
        return None;
    }
    let base = import_path(dir, &modules[BASE])?;
    let same = |v: usize| import_path(dir, &modules[v]).as_ref() == Some(&base);
    [OURS, THEIRS, MERGED].into_iter().all(same).then_some(base)
}

/// The same for one version, whose modules (directory, module path) are
/// `modules`: the innermost that holds `dir` decides.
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

// ----------------------------------------------------------------- Files

/// How a type is declared at the top level.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decl {
    Plain,
    Generic,
    Alias,
}

/// What one version of a file says about one type name.
#[derive(Default)]
struct TypeFacts {
    decls: Vec<Decl>,
    /// Uses without type arguments in the type's own declaration or methods.
    own: usize,
    /// The other uses without type arguments.
    other: usize,
    /// Whether the file also gives the name to something else.
    rebound: bool,
}

/// What one version of a file says about the wanted type names. Empty when its
/// text has none of them.
#[derive(Default)]
struct Facts<'a> {
    package: &'a str,
    types: BTreeMap<&'a str, TypeFacts>,
}

impl<'a> Facts<'a> {
    fn of(&self, name: &str) -> Option<&TypeFacts> {
        self.types.get(name)
    }

    /// `None` if the version can't be read.
    fn read(f: &FileAnalysis<'a>, v: usize, names: &[&'a str]) -> Option<Self> {
        let src = f.src[v];
        let mut types: BTreeMap<&str, TypeFacts> = names
            .iter()
            .filter(|n| src.contains(**n))
            .map(|n| (*n, TypeFacts::default()))
            .collect();
        if types.is_empty() {
            return Some(Self::default());
        }
        let tree = f.tree(v)?;
        let mut package = None;
        for decl in children(tree.root_node()) {
            match decl.kind() {
                "package_clause" => {
                    package = children(decl).first().and_then(|n| src.get(n.byte_range()));
                }
                "type_declaration" => {
                    for spec in children(decl) {
                        let name = node_field(spec, "name", src);
                        if let Some(t) = name.and_then(|n| types.get_mut(n)) {
                            t.decls.push(declaration(spec));
                        }
                    }
                }
                _ => {}
            }
        }
        walk(&tree, |node| match node.kind() {
            "type_identifier" => {
                let Some(name) = src.get(node.byte_range()) else {
                    return;
                };
                if let Some(t) = types.get_mut(name) {
                    match role(node, name, src) {
                        Role::Not => {}
                        Role::Own => t.own += 1,
                        Role::Other => t.other += 1,
                        Role::Binds => t.rebound = true,
                    }
                }
            }
            "type_parameter_declaration" => {
                let mut c = node.walk();
                for name in node.children_by_field_name("name", &mut c) {
                    let name = src.get(name.byte_range());
                    if let Some(t) = name.and_then(|n| types.get_mut(n)) {
                        t.rebound = true;
                    }
                }
            }
            _ => {}
        });
        let bound = GoUses::new(&tree, src, "");
        for (name, t) in &mut types {
            let bindings = bound.bindings.get(name).map_or(0, Vec::len);
            t.rebound |= bindings > t.decls.len() || bound.imports.contains_key(name);
        }
        Some(Self {
            package: package?,
            types,
        })
    }
}

/// What a `type_spec` or a `type_alias` declares.
fn declaration(spec: Node) -> Decl {
    if spec.kind() != "type_spec" {
        Decl::Alias
    } else if spec.child_by_field_name("type_parameters").is_some() {
        Decl::Generic
    } else {
        Decl::Plain
    }
}

/// What a type identifier is to the type of that name.
enum Role {
    /// Its declaration, a use with type arguments, or another package's type.
    Not,
    /// A use without arguments in the type's own declaration or methods.
    Own,
    Other,
    /// A type parameter that a method's receiver names: `func (b *Box[Set])`.
    Binds,
}

fn role(node: Node, name: &str, src: &str) -> Role {
    let Some(parent) = node.parent() else {
        return Role::Not;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    let not_a_use = match parent.kind() {
        "type_spec" | "type_alias" => is("name"),
        "generic_type" | "type_instantiation_expression" => is("type"),
        "qualified_type" => true,
        _ => false,
    };
    if not_a_use {
        return Role::Not;
    }
    let mut child = node;
    let mut argument = false;
    let mut own = false;
    while let Some(up) = child.parent() {
        match up.kind() {
            "type_arguments" => argument = true,
            "type_spec" => own |= node_field(up, "name", src) == Some(name),
            "method_declaration" => {
                if argument && up.child_by_field_name("receiver") == Some(child) {
                    return Role::Binds;
                }
                own |= receiver(up, src) == Some(name);
            }
            _ => {}
        }
        child = up;
    }
    match own {
        true => Role::Own,
        false => Role::Other,
    }
}

/// The base type of a method's receiver: `Set` for `(s *Set[T])`.
fn receiver<'a>(method: Node, src: &'a str) -> Option<&'a str> {
    let params = children(method.child_by_field_name("receiver")?);
    let mut ty = params.first()?.child_by_field_name("type")?;
    loop {
        ty = match ty.kind() {
            "pointer_type" | "parenthesized_type" => *children(ty).first()?,
            "generic_type" => ty.child_by_field_name("type")?,
            _ => return src.get(ty.byte_range()),
        };
    }
}

// ----------------------------------------------------------- Constraints

/// By directory, the generic types and functions whose constraints one side
/// seems to have changed, with that side, when the other side may use them
/// (see [`may_use`]). Reads no tree.
fn narrowed<'a>(
    files: &[FileAnalysis<'a>],
    modules: &GoModules,
) -> BTreeMap<&'a str, BTreeSet<(&'a str, MergeSide)>> {
    let mut found: BTreeMap<&str, BTreeSet<(&str, MergeSide)>> = BTreeMap::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (v, user) = (side.version(), side.other().version());
        let changed = |f: &FileAnalysis| f.src[v] != f.src[BASE];
        if !go_files(files).any(|(_, f)| f.src[user] != f.src[BASE]) {
            continue;
        }
        let dirs: BTreeSet<&str> = go_files(files)
            .filter(|(_, f)| changed(f))
            .map(|(dir, _)| dir)
            .collect();
        for dir in dirs {
            let own = || go_files(files).filter(|(d, _)| *d == dir).map(|(_, f)| f);
            let old: Vec<_> = own().filter(|f| changed(f)).collect();
            let old: Vec<_> = old.iter().flat_map(|f| interfaces(f, BASE)).collect();
            let interfaces: Vec<&str> = own()
                .filter(|f| changed(f))
                .flat_map(|f| interfaces(f, v))
                .filter(|(name, text)| old.iter().any(|(n, t)| n == name && !same_text(t, text)))
                .map(|(name, _)| name)
                .collect();
            let mut known = None;
            for f in own().filter(|f| changed(f) || !interfaces.is_empty()) {
                for (name, list) in parameter_lists(f, v) {
                    let named = interfaces.iter().any(|i| mentions(list, i));
                    let (before, import) = known.get_or_insert_with(|| {
                        let mut before: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
                        for (name, list) in own().flat_map(|f| parameter_lists(f, BASE)) {
                            before.entry(name).or_default().push(list);
                        }
                        (before, sure_import(dir, modules))
                    });
                    let before = before.get(name).map_or(&[][..], Vec::as_slice);
                    let differs = before.iter().any(|old| named || !same_text(old, list));
                    if differs && may_use(files, dir, name, user, import.as_ref()) {
                        found.entry(dir).or_default().insert((name, side));
                    }
                }
            }
        }
    }
    found
}

/// The names and texts of the top-level declarations of `kinds` in version
/// `v`, from the declaration on: without the comment lines above it and the
/// keyword.
fn declared_texts<'f, 'a>(
    f: &'f FileAnalysis<'a>,
    v: usize,
    kinds: &'static [EntityKind],
) -> impl Iterator<Item = (&'a str, &'a str)> + 'f {
    let src = f.src[v];
    f.entities[v]
        .iter()
        .filter(move |e| kinds.contains(&e.kind) && !e.name.contains('.'))
        .filter_map(move |e| {
            let mut text = src.get(e.span.clone())?.trim_start();
            while text.starts_with("//") {
                text = text.split_once('\n')?.1.trim_start();
            }
            for keyword in ["type", "func"] {
                let spec = text.strip_prefix(keyword);
                text = spec
                    .filter(|t| t.starts_with([' ', '\t']))
                    .unwrap_or(text)
                    .trim_start();
            }
            let (name, rest) = identifier(text)?;
            (name == strip_dup_suffix(&e.name)).then_some((name, rest))
        })
}

/// The type parameter lists of the types and functions in version `v`, by name.
fn parameter_lists<'f, 'a>(
    f: &'f FileAnalysis<'a>,
    v: usize,
) -> impl Iterator<Item = (&'a str, &'a str)> + 'f {
    declared_texts(f, v, &[EntityKind::Type, EntityKind::Function]).filter_map(|(name, rest)| {
        let list = type_parameters(rest)?;
        let mut depth = 1usize;
        let end = list.find(|c| {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            depth == 0
        })?;
        Some((name, list.get(..end)?))
    })
}

/// The interfaces without methods in version `v`: their names and texts.
fn interfaces<'f, 'a>(
    f: &'f FileAnalysis<'a>,
    v: usize,
) -> impl Iterator<Item = (&'a str, &'a str)> + 'f {
    declared_texts(f, v, &[EntityKind::Type])
        .filter(|(_, text)| text.trim_start().starts_with("interface") && !text.contains('('))
}

/// Whether the texts differ at most in whitespace.
fn same_text(a: &str, b: &str) -> bool {
    let dense = |c: &char| !c.is_whitespace();
    a == b || a.chars().filter(dense).eq(b.chars().filter(dense))
}

/// What a constraint allows, where that is surely known.
#[derive(Clone, PartialEq, Eq)]
enum Set {
    Any,
    Comparable,
    /// A union of basic types, and whether each has a `~`.
    Terms(Vec<(bool, &'static str)>),
}

impl Set {
    fn allows(&self, arg: &Arg) -> bool {
        match (self, arg.basic) {
            (Set::Any, _) | (Set::Comparable, Some(_)) => true,
            (Set::Comparable | Set::Terms(_), None) => false,
            (Set::Terms(terms), Some(basic)) => terms.iter().any(|(_, t)| *t == basic),
        }
    }

    /// Whether it is one exact type, which Go infers for an untyped number.
    fn is_exact(&self) -> bool {
        matches!(self, Set::Terms(terms) if matches!(terms[..], [(false, _)]))
    }
}

/// A constraint as written.
#[derive(Clone)]
enum Constraint<'a> {
    Known(Set),
    /// The name of a type, to be looked up in the package.
    Named(&'a str),
    Unclear,
}

/// The type of one value parameter.
#[derive(PartialEq, Eq)]
enum Value {
    /// Exactly the type parameter.
    Param,
    /// A type without it.
    Other(String),
}

/// A generic declaration in one version, with constraints of the type `C`.
struct Params<'a, C> {
    function: bool,
    names: Vec<&'a str>,
    constraints: Vec<C>,
    /// The value parameters, if a call's literals can decide the only type
    /// parameter.
    values: Option<Vec<Value>>,
}

/// The predeclared basic type of that name, `byte` and `rune` by their other
/// names.
fn basic(name: &str) -> Option<&'static str> {
    const BASIC: [&str; 17] = [
        "bool",
        "string",
        "int",
        "int8",
        "int16",
        "int32",
        "int64",
        "uint",
        "uint8",
        "uint16",
        "uint32",
        "uint64",
        "uintptr",
        "float32",
        "float64",
        "complex64",
        "complex128",
    ];
    match name {
        "byte" => Some("uint8"),
        "rune" => Some("int32"),
        _ => BASIC.into_iter().find(|b| *b == name),
    }
}

/// The name of the package that a file's tree declares.
fn package_name<'a>(root: Node, src: &'a str) -> Option<&'a str> {
    let clause = children(root)
        .into_iter()
        .find(|n| n.kind() == "package_clause")?;
    src.get(children(clause).first()?.byte_range())
}

/// The package of version `v` of `f`, and its top-level declarations of
/// `name`: `None` for one that is not a generic type or function. `None` in
/// all if the version can't be read.
#[allow(clippy::type_complexity)]
fn generic_declarations<'a>(
    f: &FileAnalysis<'a>,
    v: usize,
    name: &str,
    own: &[&FileAnalysis],
) -> Option<(&'a str, Vec<Option<Params<'a, Constraint<'a>>>>)> {
    let src = f.src[v];
    if !mentions(src, name) {
        return Some(("", Vec::new()));
    }
    let tree = f.tree(v)?;
    let root = tree.root_node();
    let mut found = Vec::new();
    for decl in children(root) {
        match decl.kind() {
            "function_declaration" => found.push(decl),
            "type_declaration" => found.extend(children(decl)),
            _ => {}
        }
    }
    found.retain(|d| node_field(*d, "name", src) == Some(name));
    let package = package_name(root, src)?;
    if found.is_empty() {
        return Some((package, Vec::new()));
    }
    let imports = GoUses::new(&tree, src, "").imports;
    let hidden = |n: &str| imports.contains_key(n) || defines(own, v, n);
    let read = |d: Node| generic_params(d, src, &hidden);
    Some((package, found.into_iter().map(read).collect()))
}

/// Whether one of `files` defines `name` in version `v`.
fn defines(files: &[&FileAnalysis], v: usize, name: &str) -> bool {
    files.iter().any(|f| f.simple[v].contains(name))
}

/// Read a generic declaration. `hidden` tells whether a predeclared name means
/// something else in the file.
fn generic_params<'a>(
    decl: Node,
    src: &'a str,
    hidden: &dyn Fn(&str) -> bool,
) -> Option<Params<'a, Constraint<'a>>> {
    let function = decl.kind() == "function_declaration";
    if !function && decl.kind() != "type_spec" {
        return None;
    }
    let list = children(decl.child_by_field_name("type_parameters")?);
    let mut names = Vec::new();
    let mut nodes = Vec::new();
    for group in list {
        let ty = group.child_by_field_name("type")?;
        let mut c = group.walk();
        for name in group.children_by_field_name("name", &mut c) {
            names.push(src.get(name.byte_range())?);
            nodes.push(ty);
        }
    }
    let hidden = |n: &str| names.contains(&n) || hidden(n);
    let constraints = nodes
        .into_iter()
        .map(|n| match constraint(n, src, &hidden) {
            Constraint::Named(n) if names.contains(&n) => Constraint::Unclear,
            c => c,
        })
        .collect();
    let values = match names[..] {
        [only] if function => value_params(decl, src, only),
        _ => None,
    };
    Some(Params {
        function,
        names,
        constraints,
        values,
    })
}

/// The value parameters of a function, unless one is variadic or has a type
/// that only mentions the type parameter `param`.
fn value_params(function: Node, src: &str, param: &str) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    for p in children(function.child_by_field_name("parameters")?) {
        if p.kind() != "parameter_declaration" {
            return None;
        }
        let ty = node_field(p, "type", src)?;
        let mut c = p.walk();
        let names = p.children_by_field_name("name", &mut c).count();
        for _ in 0..names.max(1) {
            out.push(match ty == param {
                true => Value::Param,
                false if mentions(ty, param) => return None,
                false => Value::Other(one_line(ty)),
            });
        }
    }
    Some(out)
}

/// What a `type_constraint` allows.
fn constraint<'a>(node: Node, src: &'a str, hidden: &dyn Fn(&str) -> bool) -> Constraint<'a> {
    let elements = children(node);
    if let [only] = elements[..] {
        if only.kind() == "interface_type" {
            return interface(only, src, hidden).map_or(Constraint::Unclear, Constraint::Known);
        }
        if only.kind() == "type_identifier" {
            match src.get(only.byte_range()) {
                Some("any") if !hidden("any") => return Constraint::Known(Set::Any),
                Some("comparable") if !hidden("comparable") => {
                    return Constraint::Known(Set::Comparable)
                }
                Some(name) if basic(name).is_none() => return Constraint::Named(name),
                _ => {}
            }
        }
    }
    terms(&elements, src, hidden).map_or(Constraint::Unclear, Constraint::Known)
}

/// What an `interface_type` allows: empty, or one union of basic types.
fn interface(node: Node, src: &str, hidden: &dyn Fn(&str) -> bool) -> Option<Set> {
    match children(node)[..] {
        [] => Some(Set::Any),
        [only] if only.kind() == "type_elem" => terms(&children(only), src, hidden),
        _ => None,
    }
}

/// The union of `elements`, if all are basic types.
fn terms(elements: &[Node], src: &str, hidden: &dyn Fn(&str) -> bool) -> Option<Set> {
    let term = |node: &Node| {
        let tilde = node.kind() == "negated_type";
        let ty = match tilde {
            true => *children(*node).first()?,
            false => *node,
        };
        let name = src.get(ty.byte_range())?;
        (ty.kind() == "type_identifier" && !hidden(name)).then_some((tilde, basic(name)?))
    };
    let all: Option<Vec<_>> = elements.iter().map(term).collect();
    all.filter(|all| !all.is_empty()).map(Set::Terms)
}

/// What the interface `name` of `package` allows in version `v`, if it is
/// declared once in the files `own` of its directory.
fn named_set(own: &[&FileAnalysis], v: usize, package: &str, name: &str) -> Option<Set> {
    let mut found = Vec::new();
    for f in own.iter().filter(|f| mentions(f.src[v], name)) {
        let src = f.src[v];
        let tree = f.tree(v)?;
        let root = tree.root_node();
        if package_name(root, src)? != package {
            continue;
        }
        let specs = children(root)
            .into_iter()
            .filter(|d| d.kind() == "type_declaration")
            .flat_map(children)
            .filter(|s| node_field(*s, "name", src) == Some(name));
        for spec in specs {
            let ty = spec
                .child_by_field_name("type")
                .filter(|t| t.kind() == "interface_type" && declaration(spec) == Decl::Plain);
            let imports = GoUses::new(&tree, src, "").imports;
            let hidden = |n: &str| imports.contains_key(n) || defines(own, v, n);
            found.push(ty.and_then(|t| interface(t, src, &hidden)));
        }
    }
    match found.len() {
        1 => found.pop()?,
        _ => None,
    }
}

/// The only declaration of `name` in `package` in version `v`, with what its
/// constraints allow. `None` if it is not one generic type or function.
fn resolved<'a>(
    own: &[&FileAnalysis<'a>],
    v: usize,
    package: &str,
    name: &str,
) -> Option<Params<'a, Option<Set>>> {
    let mut found = Vec::new();
    for f in own {
        let (at, all) = generic_declarations(f, v, name, own)?;
        if at == package {
            found.extend(all);
        }
    }
    let only = found.pop().filter(|_| found.is_empty())??;
    let constraints = only.constraints.into_iter().map(|c| match c {
        Constraint::Known(set) => Some(set),
        Constraint::Named(n) => named_set(own, v, package, n),
        Constraint::Unclear => None,
    });
    Some(Params {
        function: only.function,
        constraints: constraints.collect(),
        names: only.names,
        values: only.values,
    })
}

/// A type argument: a basic type, or one that is surely neither comparable
/// nor in a union of basic types.
struct Arg {
    basic: Option<&'static str>,
    /// How it is reported.
    text: String,
    /// Whether it is the default type of an untyped number.
    number: bool,
}

/// One type argument of a use.
struct ArgUse<'a> {
    /// The name of the used type's package in the file, if it is imported.
    package: Option<&'a str>,
    /// Which type parameter it is for.
    index: usize,
    arg: Arg,
}

/// How a file gets the generic type or function.
#[derive(Clone, Copy)]
enum Source<'x> {
    /// It is in the package.
    Own,
    /// It imports the package of that path and name.
    Import(&'x str, &'x str),
}

/// What the uses are matched with: the same in every version.
struct Shape<'x> {
    name: &'x str,
    function: bool,
    /// The number of type parameters.
    count: usize,
    /// See [`Params::values`].
    values: Option<&'x [Value]>,
}

/// The text on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The clear type arguments of the uses in version `v` of `f`, a file of
/// `files`. `None` if the version can't be read or the package's file also
/// gives the name to something else.
fn argument_uses<'a>(
    files: &[FileAnalysis],
    f: &FileAnalysis<'a>,
    v: usize,
    shape: &Shape,
    source: Source,
) -> Option<Vec<ArgUse<'a>>> {
    let src = f.src[v];
    let name = shape.name;
    let present = match source {
        Source::Own => mentions(src, name),
        Source::Import(path, _) => has_both(src, name, path),
    };
    if !present {
        return Some(Vec::new());
    }
    let tree = f.tree(v).filter(|_| f.tree_ok(v))?;
    let mut locals = BTreeSet::new();
    let mut parameters = BTreeSet::new();
    let mut declared = 0;
    // Where a use starts, its package, and its arguments: their type
    // parameter, themselves and the predeclared name they rely on.
    let mut found = Vec::new();
    walk(&tree, |node| match node.kind() {
        "import_spec" => {
            let imported = node_field(node, "path", src).map(|p| p.trim_matches(['"', '`']));
            if let Source::Import(path, package) = source {
                if imported == Some(path) {
                    locals.insert(node_field(node, "name", src).unwrap_or(package));
                }
            }
        }
        "type_declaration" if node.parent() == Some(tree.root_node()) => {
            let specs = children(node).into_iter();
            declared += specs
                .filter(|s| node_field(*s, "name", src) == Some(name))
                .count();
        }
        "type_parameter_declaration" => {
            let mut c = node.walk();
            let names = node.children_by_field_name("name", &mut c);
            parameters.extend(names.filter_map(|n| src.get(n.byte_range())));
        }
        "method_declaration" => parameters.extend(receiver_parameters(node, src)),
        "generic_type"
        | "type_instantiation_expression"
        | "index_expression"
        | "call_expression" => {
            let Some((callee, package)) = callee(node, name, src) else {
                return;
            };
            let args = match written(node, callee) {
                Some(args) => {
                    let fits = match shape.function {
                        true => args.len() <= shape.count,
                        false => args.len() == shape.count,
                    };
                    let args = args.into_iter().filter(|_| fits).enumerate();
                    args.filter_map(|(i, a)| Some((i, type_argument(a, src)?)))
                        .collect()
                }
                None => {
                    let arg = shape.values.and_then(|v| inferred(node, v, src));
                    Vec::from_iter(arg.map(|a| (0, a)))
                }
            };
            found.push((callee.start_byte(), package, args));
        }
        _ => {}
    });
    found.retain(|(_, package, _)| match (package, source) {
        (None, Source::Own) => true,
        (Some(p), Source::Import(..)) => locals.contains(p) && !parameters.contains(p),
        _ => false,
    });
    if found.is_empty() {
        return Some(Vec::new());
    }
    let bound = GoUses::new(&tree, src, "");
    if matches!(source, Source::Own)
        && (bound.bindings.get(name).map_or(0, Vec::len) > declared
            || bound.imports.contains_key(name)
            || parameters.contains(name))
    {
        return None;
    }
    let dir = f.path.map(go_dir);
    let hidden = |n: &str| {
        bound.bindings.contains_key(n)
            || bound.imports.contains_key(n)
            || parameters.contains(n)
            || go_files(files).any(|(d, f)| Some(d) == dir && f.simple[v].contains(n))
    };
    let mut uses = Vec::new();
    for (at, package, args) in found {
        let all = package.and_then(|p| bound.bindings.get(p));
        if all.is_some_and(|all| all.iter().any(|b| b.range.contains(&at))) {
            continue;
        }
        for (index, (arg, relies)) in args {
            if !relies.is_some_and(hidden) {
                uses.push(ArgUse {
                    package,
                    index,
                    arg,
                });
            }
        }
    }
    Some(uses)
}

/// The names a method's receiver gives to the type parameters.
fn receiver_parameters<'a>(method: Node, src: &'a str) -> Vec<&'a str> {
    let list = method.child_by_field_name("receiver").map(children);
    let mut ty = list.and_then(|l| l.first()?.child_by_field_name("type"));
    while let Some(node) = ty {
        ty = match node.kind() {
            "pointer_type" | "parenthesized_type" => children(node).first().copied(),
            "generic_type" => {
                let args = node.child_by_field_name("type_arguments").map(children);
                let names = args.unwrap_or_default().into_iter();
                return names.filter_map(|n| src.get(n.byte_range())).collect();
            }
            _ => None,
        };
    }
    Vec::new()
}

/// What `node` instantiates or calls, if it is `name` or `package.name`, and
/// that package.
fn callee<'t, 'a>(node: Node<'t>, name: &str, src: &'a str) -> Option<(Node<'t>, Option<&'a str>)> {
    let field = match node.kind() {
        "index_expression" => "operand",
        "call_expression" => "function",
        _ => "type",
    };
    let callee = node.child_by_field_name(field)?;
    let (left, right) = match callee.kind() {
        "identifier" | "type_identifier" => {
            return (src.get(callee.byte_range()) == Some(name)).then_some((callee, None));
        }
        "qualified_type" => ("package", "name"),
        "selector_expression" => ("operand", "field"),
        _ => return None,
    };
    let package = node_field(callee, left, src)?;
    (node_field(callee, right, src) == Some(name)).then_some((callee, Some(package)))
}

/// The type arguments written after `callee` in `node`, if it has any.
fn written<'t>(node: Node<'t>, callee: Node<'t>) -> Option<Vec<Node<'t>>> {
    match node.kind() {
        "index_expression" => Some(vec![node.child_by_field_name("index")?]),
        "type_instantiation_expression" => {
            let all = children(node).into_iter();
            Some(all.filter(|n| *n != callee).collect())
        }
        _ => node.child_by_field_name("type_arguments").map(children),
    }
}

/// A written type argument, and the predeclared name it relies on.
fn type_argument<'a>(mut node: Node, src: &'a str) -> Option<(Arg, Option<&'a str>)> {
    if node.kind() == "type_elem" {
        node = match children(node)[..] {
            [only] => only,
            _ => return None,
        };
    }
    let text = src.get(node.byte_range())?;
    let arg = |basic| Arg {
        basic,
        text: one_line(text),
        number: false,
    };
    if matches!(node.kind(), "identifier" | "type_identifier") {
        return Some((arg(Some(basic(text)?)), Some(text)));
    }
    while node.kind() == "array_type" {
        node = node.child_by_field_name("element")?;
    }
    matches!(node.kind(), "slice_type" | "map_type" | "function_type").then(|| (arg(None), None))
}

/// The type argument that the literals of a call without type arguments
/// decide, for a function with the value parameters `values`.
fn inferred<'a>(call: Node, values: &[Value], src: &'a str) -> Option<(Arg, Option<&'a str>)> {
    let args = children(call.child_by_field_name("arguments")?);
    if args.len() != values.len() {
        return None;
    }
    let mut decided: Option<(Arg, Option<&str>)> = None;
    for (node, _) in args.iter().zip(values).filter(|(_, v)| **v == Value::Param) {
        let next = literal(*node, src)?;
        match &decided {
            Some((arg, _)) if arg.text != next.0.text => return None,
            Some(_) => {}
            None => decided = Some(next),
        }
    }
    decided
}

/// The type of a literal, and the predeclared name it relies on.
fn literal<'a>(node: Node, src: &'a str) -> Option<(Arg, Option<&'a str>)> {
    let known = |name: &'static str, number| Arg {
        basic: basic(name),
        text: name.to_string(),
        number,
    };
    let incomparable = |text: &str| Arg {
        basic: None,
        text: one_line(text),
        number: false,
    };
    let arg = match node.kind() {
        "interpreted_string_literal" | "raw_string_literal" => known("string", false),
        "int_literal" => known("int", true),
        "float_literal" => known("float64", true),
        "rune_literal" => known("rune", true),
        "imaginary_literal" => known("complex128", true),
        "true" | "false" => return Some((known("bool", false), src.get(node.byte_range()))),
        "composite_literal" => {
            let ty = node.child_by_field_name("type")?;
            if !matches!(ty.kind(), "slice_type" | "map_type") {
                return None;
            }
            incomparable(src.get(ty.byte_range())?)
        }
        "func_literal" => {
            let body = node.child_by_field_name("body")?;
            incomparable(src.get(node.start_byte()..body.start_byte())?)
        }
        _ => return None,
    };
    Some((arg, None))
}

/// Report the added uses of `name` with a type argument that only the
/// constraint before `side`'s change allows, once per file. `own` are the files
/// of the declaration's directory.
fn judge_narrowed<'a>(
    files: &[FileAnalysis<'a>],
    own: &[&FileAnalysis<'a>],
    opaque: &[&str],
    name: &str,
    side: MergeSide,
    others: Option<&Others>,
    out: &mut Vec<Finding>,
) {
    let mut packages = BTreeMap::new();
    for f in own {
        match generic_declarations(f, MERGED, name, own) {
            Some((_, all)) if all.is_empty() => {}
            Some((package, _)) => {
                let in_test = f.path.map_or(true, |p| p.ends_with("_test.go"));
                *packages.entry(package).or_insert(false) |= in_test;
            }
            None => return,
        }
    }
    let path = others.map(|o| o.path.as_str()).filter(|_| exported(name));
    for (package, in_test) in packages {
        // Other packages can't import `main`, nor what a test file declares.
        let others = others.filter(|_| exported(name) && package != "main" && !in_test);
        let hides = |t: &&str| in_package(t, package) || path.is_some_and(|p| has_both(t, name, p));
        if !opaque.iter().any(hides) {
            // `None` is a doubt: no finding.
            let _ = report_narrowed(files, own, (package, name), side, others, out);
        }
    }
}

/// [`judge_narrowed`] for the declaration in one package. `None` if anything
/// about it is unclear.
fn report_narrowed<'a>(
    files: &[FileAnalysis<'a>],
    own: &[&FileAnalysis<'a>],
    (package, name): (&str, &str),
    side: MergeSide,
    others: Option<&Others>,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let user = side.other().version();
    let base = resolved(own, BASE, package, name)?;
    let added = resolved(own, user, package, name)?;
    let changed = resolved(own, side.version(), package, name)?;
    let merged = resolved(own, MERGED, package, name)?;
    let all = [&base, &added, &changed, &merged];
    let alike = |p: &&Params<_>| p.function == base.function && p.names.len() == base.names.len();
    if !all.iter().all(alike) {
        return None;
    }
    let shape = Shape {
        name,
        function: base.function,
        count: base.names.len(),
        values: base
            .values
            .as_deref()
            .filter(|_| all.iter().all(|p| p.values == base.values)),
    };
    let set = |p: &Params<'_, Option<Set>>, i: usize| p.constraints.get(i).cloned().flatten();
    // Per type parameter, the constraints that must allow an argument to be
    // reported, and those that must not.
    let sets: Vec<Option<[Set; 4]>> = (0..shape.count)
        .map(|i| {
            let sets = [
                set(&base, i)?,
                set(&added, i)?,
                set(&changed, i)?,
                set(&merged, i)?,
            ];
            (sets[0] != sets[2]).then_some(sets)
        })
        .collect();
    if sets.iter().all(Option::is_none) {
        return None;
    }
    let is_bad = |u: &ArgUse| {
        let Some(Some([base, added, changed, merged])) = sets.get(u.index) else {
            return false;
        };
        let refuses = |s: &Set| !s.allows(&u.arg) && !(u.arg.number && s.is_exact());
        base.allows(&u.arg) && added.allows(&u.arg) && refuses(changed) && refuses(merged)
    };
    let mut places: Vec<(&FileAnalysis, Source)> = own
        .iter()
        .filter(|f| f.src.iter().any(|t| in_package(t, package)))
        .map(|f| (*f, Source::Own))
        .collect();
    if let Some(others) = others {
        let has = |f: &FileAnalysis| f.src.iter().any(|t| has_both(t, name, &others.path));
        for (_, f) in go_files(files).filter(|(_, f)| has(f)) {
            // One that can't be read may be broken already.
            if !(0..4).all(|v| f.tree_ok(v)) {
                return None;
            }
            places.push((f, Source::Import(&others.path, package)));
        }
    }
    let bad = |f, source, v| -> Option<Vec<ArgUse>> {
        let mut all = argument_uses(files, f, v, &shape, source)?;
        all.retain(is_bad);
        Some(all)
    };
    for (f, source) in &places {
        if !bad(f, *source, side.version())?.is_empty() {
            return None;
        }
    }
    for (f, source) in places {
        let reachable = match (source, others) {
            (Source::Own, _) => in_package(f.src[MERGED], package),
            (_, Some(others)) => others.can_import(go_dir(f.path?), f, package),
            _ => false,
        };
        if !reachable || f.src[user] == f.src[BASE] || constrained(f) {
            continue;
        }
        let Some(added) = bad(f, source, user).filter(|all| !all.is_empty()) else {
            continue;
        };
        let (Some(before), Some(merged)) = (bad(f, source, BASE), bad(f, source, MERGED)) else {
            continue;
        };
        let count = |all: &[ArgUse], u: &ArgUse| {
            let same = |o: &&ArgUse| o.index == u.index && o.arg.text == u.arg.text;
            all.iter().filter(same).count()
        };
        let Some(found) = merged.iter().find(|u| count(&added, u) > count(&before, u)) else {
            continue;
        };
        let param = changed.names.get(found.index)?;
        let used = match found.package {
            Some(local) => format!("{local}.{name}"),
            None => name.to_string(),
        };
        let arg = &found.arg.text;
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} narrowed the constraint of `{param}` in `{name}`, which no longer allows \
                 `{arg}`, but {} added a use of `{used}` with `{arg}`",
                side.name(),
                side.other().name(),
            ),
        });
    }
    Some(())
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

    #[test]
    fn a_type_that_becomes_generic_is_seen_in_its_text() {
        for (text, want) in [
            ("type Set[T any] struct{}", &["Set"][..]),
            ("// Set is a set.\ntype Set[K, V any] struct{}", &["Set"]),
            ("type Set[\n\tK comparable,\n] struct{}", &["Set"]),
            ("\tSet [T any] int\n", &["Set"]),
            ("type (\n\tA[T any] int\n\tB[T any] int\n)", &["A", "B"]),
            ("type Set struct{ m [4]int }", &[]),
            ("type Set [4]int", &[]),
            ("type Set [N]int", &[]),
            ("type Set []int", &[]),
            ("type Set map[string]bool", &[]),
            ("type é[", &[]),
            ("type", &[]),
            ("", &[]),
        ] {
            assert_eq!(generic_names(text).collect::<Vec<_>>(), want, "{text:?}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]], paths: [&str; 2], modules: &GoModules) -> (usize, bool) {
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
    fn trees_are_read_only_after_a_type_became_generic() {
        const PLAIN: &str = "package a\n\ntype Set struct{}\n";
        const GENERIC: &str = "package a\n\ntype Set[T any] struct{}\n";
        const EDITED: &str = "package a\n\ntype Set struct{ n int }\n";
        const USE: &str = "package a\n\nvar use Set\n";
        const OTHER: &str = "package a\n\nvar use int\n";
        let used = ["", "", USE, USE];
        let set = [PLAIN, GENERIC, PLAIN, GENERIC];
        let cost = |files: &[[&str; 4]]| cost(files, ["a/a.go", "a/b.go"], &Default::default());
        assert_eq!(cost(&[set, used]), (1, true));
        for (name, files) in [
            ("an edited type", [[PLAIN, EDITED, PLAIN, EDITED], used]),
            ("generic before", [[GENERIC; 4], used]),
            ("a new generic type", [["", GENERIC, "", GENERIC], used]),
            ("no use of the name", [set, ["", "", OTHER, OTHER]]),
            ("a use on the same side", [set, ["", USE, "", USE]]),
        ] {
            assert_eq!(cost(&files), (0, false), "{name}");
        }
    }

    #[test]
    fn other_packages_are_read_only_after_a_type_became_generic() {
        const PLAIN: &str = "package a\n\ntype Set struct{}\n";
        const GENERIC: &str = "package a\n\ntype Set[T any] struct{}\n";
        const EDITED: &str = "package a\n\ntype Set struct{ n int }\n";
        const USE: &str = "package b\n\nimport \"m/a\"\n\nvar B a.Set\n";
        const NO_PATH: &str = "package b\n\nimport \"x/a\"\n\nvar B a.Set\n";
        const NO_NAME: &str = "package b\n\nimport \"m/a\"\n\nvar B a.Map\n";
        let module: GoModules = std::array::from_fn(|_| vec![("", "m")]);
        let none = GoModules::default();
        let set = [PLAIN, GENERIC, PLAIN, GENERIC];
        let added = |text| ["", "", text, text];
        let cost = |files: &[[&str; 4]], modules| cost(files, ["a/a.go", "b/b.go"], modules);
        assert_eq!(cost(&[set, added(USE)], &module), (1, true));
        let edited = [PLAIN, EDITED, PLAIN, EDITED];
        for (name, files, modules) in [
            ("an edited type", [edited, added(USE)], &module),
            ("no known module", [set, added(USE)], &none),
            ("another path", [set, added(NO_PATH)], &module),
            ("another name", [set, added(NO_NAME)], &module),
            ("a use on the same side", [set, ["", USE, "", USE]], &module),
        ] {
            assert_eq!(cost(&files, modules), (0, false), "{name}");
        }
    }

    #[test]
    fn a_type_parameter_list_is_read_from_the_text() {
        for (text, want) in [
            ("func Sum[T Num](x T) {}", Some(("Sum", "T Num"))),
            (
                "// Sum is\n// a sum.\nfunc Sum[T any]() {}",
                Some(("Sum", "T any")),
            ),
            (
                "type Set[K [2]int, V any] int",
                Some(("Set", "K [2]int, V any")),
            ),
            ("type (\n\tSet[T any] int\n)", Some(("Set", "T any"))),
            ("type Set [4]int", None),
            ("func Sum(x [4]int) {}", None),
        ] {
            let text = format!("package a\n\n{text}\n");
            let f = FileVersions {
                path: "a/a.go",
                base: &text,
                ours: &text,
                theirs: &text,
                merged: &text,
            };
            let f = analyze_file(&f, true).unwrap();
            let all: Vec<_> = parameter_lists(&f, BASE).collect();
            assert_eq!(all, Vec::from_iter(want), "{text}");
        }
    }

    #[test]
    fn trees_are_read_only_after_a_constraint_changed() {
        const OLD: &str = "package a\n\n// Num is.\ntype Num interface{ ~int | ~string }\n\n\
             type M interface{ Len() int }\n\nfunc Sum[T Num](x T) T { return x }\n\n\
             func Len[T M](x T) {}\n";
        const USE: &str = "package b\n\nimport \"m/a\"\n\nvar B = a.Sum(\"x\")\n";
        const LEN: &str = "package b\n\nimport \"m/a\"\n\nvar B = a.Len\n";
        const OTHER: &str = "package b\n\nimport \"m/a\"\n\nvar B = a.Max(\"x\")\n";
        const NO_PATH: &str = "package b\n\nimport \"x/a\"\n\nvar B = a.Sum(\"x\")\n";
        let module: GoModules = std::array::from_fn(|_| vec![("", "m")]);
        let cost = |old: &str, new: &str, user: &str| {
            let new = OLD.replace(old, new);
            assert_ne!(new, OLD);
            let files = [[OLD, &new, OLD, &new], ["", "", user, user]];
            cost(&files, ["a/a.go", "b/b.go"], &module)
        };
        assert_eq!(cost("~int | ~string", "~int", USE), (1, true));
        assert_eq!(cost("T Num", "T ~int", USE), (1, true));
        for (name, old, new, user) in [
            ("a function body", "return x", "return (x)", USE),
            ("a doc comment", "Num is.", "Num is a number.", USE),
            ("an interface's method", "Len() int", "Len() uint", LEN),
            ("whitespace", "~int | ~string", "~int  |  ~string", USE),
            ("no use", "~int | ~string", "~int", OTHER),
            ("another path", "~int | ~string", "~int", NO_PATH),
        ] {
            assert_eq!(cost(old, new, user), (0, false), "{name}");
        }
    }
}
