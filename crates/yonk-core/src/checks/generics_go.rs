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
//! # Cost
//!
//! A look at the text of the type declarations in changed Go files. Trees are
//! read only when one side made a type of base generic and the other side
//! changed a file that has the type's name and is in the type's directory or
//! has its import path; then only those of the files in the type's directory
//! that have the name and, for an exported type, of the files that have both
//! the name and the import path.

use super::{
    arity::GoModules, go_dir, mentions, node_field, walk, FileAnalysis, Finding, FindingKind,
    GoUses, MergeSide, BASE, MERGED, OURS, THEIRS,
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
            let mut used = false;
            for (_, f) in go_files(files).filter(|(d, _)| d == dir) {
                for text in type_texts(f, BASE) {
                    if generic_names(text).any(|n| n == name) {
                        return false;
                    }
                    in_base |= mentions(text, name);
                }
                let user = f.src[side.other().version()];
                used |= user != f.src[BASE] && user.contains(name);
            }
            if let (true, false, true, Some((_, path))) = (in_base, used, exported(name), &import) {
                let user = side.other().version();
                used = go_files(files)
                    .any(|(_, f)| f.src[user] != f.src[BASE] && has_both(f.src[user], name, path));
            }
            in_base && used
        });
        !types.is_empty()
    });
    found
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
        let params = rest.trim_start_matches([' ', '\t']).strip_prefix('[')?;
        let (_, rest) = identifier(params.trim_start())?;
        rest.starts_with(|c: char| c.is_whitespace() || c == ',')
            .then_some(name)
    })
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
            // The package itself can't import its own path, its `_test` can.
            let own = sure_import(dir, self.modules).map_or(true, |(at, path)| {
                at != self.module || (path == self.path && in_package(f.src[MERGED], package))
            });
            if own || !added(f) || constrained(f) {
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
}
