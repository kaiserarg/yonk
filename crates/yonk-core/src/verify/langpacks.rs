//! The test map for the Rust and Java language packs.
//!
//! **Rust** (`cargo test`). Tests are `#[test]` functions, usually in a
//! `#[cfg(test)] mod tests` inside the source file they test, plus the
//! integration test crates under `tests/`. A file with `#[test]` or
//! `#[cfg(test)]` is a test file; a change to any of its entities reaches it
//! (the seed's own file is always selected). Dependencies come from `use`
//! trees, `mod x;` declarations and paths written inline
//! (`crate::geom::area(..)`), resolved through the module tree: `crate`,
//! `self`, `super`, child modules (`a.rs`, `a/mod.rs`) and the other crates
//! of the workspace by their `Cargo.toml` name. A path may also start at a
//! name the file binds with `use crate::a;` or gets from a glob (`a::f()`
//! after `use super::*;`), and one that goes through a type
//! (`crate::a::S::new()`) depends on the type. An inherent `impl Point<T>`
//! counts as part of `Point`; a trait impl (`impl Display for Point`) as
//! top-level code of its file, so changing one selects every user of the file.
//!
//! **Java** (JUnit). Test files are classes with a JUnit test annotation, or
//! files named like Surefire's defaults (`*Test.java`, `Test*.java`,
//! `*Tests.java`, `*TestCase.java`) under `src/test/`. Imports resolve
//! against every source root found from the files' `package` clauses, so a
//! test under `src/test/java` sees the classes of `src/main/java` (the
//! mirror layout), and every file sees its own package without importing it.
//! A fully qualified name used without an import (`com.acme.util.Strings`
//! in `com.acme.util.Strings.shout(..)` or `new com.acme.geo.Circle(..)`)
//! binds its class's simple name, as an import of that class would. Such a
//! name may have uppercase package segments (`com.Acme.tools.Hammer`) or go
//! on into a nested class (`a.b.C.Inner`): it resolves to its longest prefix
//! that is a class file. A nested class, imported (`import a.b.C.Inner;`,
//! `import a.b.C.*;`) or written out, stands for its top-level class `C`.
//!
//! A `#[path = "x.rs"] mod m;` outside inline modules puts `m` in `x.rs`
//! (relative to the declaring file's directory), and `super` in `x.rs` is the
//! declaring module. A path that walks into a module declared inline in
//! another file (`use crate::a::inner::f`, `inner` being `mod inner { .. }`
//! in `a.rs`) depends on that inline module's symbol `inner` of `a.rs`, not
//! on all of `a.rs`.
//!
//! Blind spots, which only lose precision where noted: `#[path]` inside an
//! inline module or under `cfg_attr` (the module's file is then not found),
//! the child modules of a `#[path]` file, macros that expand to items, and
//! Java fully qualified names that start with an uppercase segment
//! (`Acme.tools.Hammer`, read as a class's member, not as a package).
//!
//! One blind spot misses tests: when a top-level Java class is deleted and
//! its file stays, the classes of its own package that still name it without
//! an import are not reached.

use super::ecma::{join, normalize, parent};
use super::scan::{top_symbol, FileScan, Import, ImportScan, MODULE};
use super::{FileRec, Framework, LangSupport, Repo};
use crate::parse::{named_children, text};
use crate::EntityKind;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use tree_sitter::Node;

// ---------------------------------------------------------------- Rust ---

pub(super) struct Rust;

/// Directories whose `.rs` children are crate roots of their own.
const TARGET_DIRS: &[&str] = &["tests", "examples", "benches", "bin"];

impl LangSupport for Rust {
    /// An integration test crate: `tests/x.rs` or `tests/x/main.rs`.
    fn is_test(&self, path: &str) -> bool {
        if !path.ends_with(".rs") {
            return false;
        }
        let dir = parent(path);
        base(dir) == "tests" || (base(path) == "main.rs" && base(parent(dir)) == "tests")
    }

    /// Unit tests live next to the code: any file with `#[test]` or
    /// `#[cfg(test)]`. A file that could not be scanned may hold tests too.
    fn holds_tests(&self, path: &str, scan: Option<&FileScan>) -> bool {
        self.is_test(path) || scan.map_or(true, |s| s.tests)
    }

    fn framework(&self, _path: &str, _repo: &Repo) -> Framework {
        Framework::CargoTest
    }

    /// Inherent impls (`Point<T>`, `Point<T>.new`) belong to their type's
    /// symbol, so users of `Point` reach them. A trait impl can be used
    /// without naming its type or its trait (method calls on a value), so it
    /// counts as top-level code, like other unclear entities.
    fn symbol<'a>(&self, kind: Option<EntityKind>, name: &'a str) -> &'a str {
        let sym = top_symbol(kind, name);
        if sym == MODULE {
            return MODULE;
        }
        // `top_symbol` cuts at the first space, '.' or '#'; the owner of a
        // member is everything before the first '.'.
        let owner = name.split(['.', '#']).next().unwrap_or(name);
        if owner.contains(" for ") || owner.starts_with('!') || owner == "use" {
            return MODULE;
        }
        let ty = owner.split('<').next().unwrap_or(owner);
        let ty = ty.rsplit("::").next().unwrap_or(ty).trim();
        if !ty.is_empty() && ty.chars().all(|c| c.is_alphanumeric() || c == '_') {
            // `ty` is a prefix-free slice of `name` only when no `::` was
            // cut; find it in `name` to keep the borrow.
            if let Some(at) = name.find(ty) {
                return &name[at..at + ty.len()];
            }
        }
        if owner == sym {
            sym
        } else {
            MODULE
        }
    }

    fn scan_imports(&self, root: Node, src: &str, out: &mut ImportScan) {
        // (node, depth of inline `mod x { .. }` blocks around it)
        let mut stack = vec![(root, 0usize)];
        let mut inline_paths = BTreeSet::new();
        while let Some((node, depth)) = stack.pop() {
            match node.kind() {
                "use_declaration" => {
                    out.ranges.push(node.byte_range());
                    if let Some(arg) = node.child_by_field_name("argument") {
                        use_tree(arg, "", depth, src, out);
                    }
                    continue;
                }
                "mod_item" if node.child_by_field_name("body").is_none() => {
                    // `mod geom;`: `geom` names the child module's file.
                    out.ranges.push(node.byte_range());
                    if let Some(name) = node.child_by_field_name("name") {
                        let name = text(name, src);
                        if depth == 0 {
                            if let Some(path) = path_attribute(node, src) {
                                out.imports.push(Import::ModPath {
                                    name: name.to_string(),
                                    path,
                                });
                            }
                        }
                        out.imports.push(Import::Named {
                            local: name.to_string(),
                            spec: "self".to_string(),
                            name: name.to_string(),
                        });
                    }
                    continue;
                }
                "extern_crate_declaration" => {
                    out.ranges.push(node.byte_range());
                    continue;
                }
                "attribute_item" | "inner_attribute_item" => {
                    out.tests |= is_test_attribute(text(node, src));
                    continue;
                }
                "scoped_identifier" | "scoped_type_identifier" => {
                    // A path written inline: `crate::geom::area(..)`.
                    let path = squash(text(node, src));
                    if let Some(path) = relative_path(&path, depth) {
                        inline_paths.insert(path);
                    }
                    // `<a::S as T>::f`, `a::S<b::T>::f`: paths in the path.
                    if !text(node, src).contains('<') {
                        continue;
                    }
                }
                "token_tree" => {
                    // Macro arguments are bare tokens: `assert_eq!(a::f(), 1)`.
                    for path in token_paths(node, src) {
                        if let Some(path) = relative_path(&path, depth) {
                            inline_paths.insert(path);
                        }
                    }
                }
                _ => {}
            }
            let depth = depth + usize::from(node.kind() == "mod_item");
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor).map(|c| (c, depth)));
        }
        let bound = bound_paths(&out.imports);
        for path in inline_paths {
            if let Some((path, name)) = item_path(&path) {
                bind(&path, &name, out);
            }
        }
        expand_first_segments(&bound, out);
    }

    fn resolve(&self, spec: &str, from: &str, repo: &Repo) -> Vec<String> {
        rust_path(spec, from, repo).0
    }

    /// The first segment of `spec` past its last module file: an inline
    /// module, a type or an enum of that file (`inner` in `a::inner`).
    fn inner_item(&self, spec: &str, from: &str, repo: &Repo) -> Option<String> {
        rust_walk(spec, from, repo).1
    }

    /// `use a::b` binds module `b` when `a::b` is a module file.
    fn submodule(&self, spec: &str, name: &str, from: &str, repo: &Repo) -> Vec<String> {
        let (files, complete) = rust_path(&format!("{spec}::{name}"), from, repo);
        if complete {
            files
        } else {
            Vec::new()
        }
    }
}

/// One `use` tree under `prefix` (`a::b` for `use a::b::{..}`).
fn use_tree(node: Node, prefix: &str, depth: usize, src: &str, out: &mut ImportScan) {
    let path_of = |n: Option<Node>| n.map(|n| squash(text(n, src))).unwrap_or_default();
    match node.kind() {
        "use_list" => {
            for child in named_children(node) {
                use_tree(child, prefix, depth, src, out);
            }
        }
        "scoped_use_list" => {
            let path = join_path(prefix, &path_of(node.child_by_field_name("path")));
            if let Some(list) = node.child_by_field_name("list") {
                use_tree(list, &path, depth, src, out);
            }
        }
        "use_wildcard" => {
            let inner = named_children(node).into_iter().next();
            let path = join_path(prefix, &path_of(inner));
            if let Some(spec) = relative_path(&path, depth) {
                out.imports.push(Import::Star { spec });
            }
        }
        "use_as_clause" => {
            let path = join_path(prefix, &path_of(node.child_by_field_name("path")));
            let alias = path_of(node.child_by_field_name("alias"));
            let Some(path) = relative_path(&path, depth) else {
                return;
            };
            if alias == "_" {
                // `use Trait as _`: its methods are called without a name.
                out.imports.push(Import::Opaque { spec: path });
            } else {
                bind(&path, &alias, out);
            }
        }
        "attribute_item" => {}
        _ => {
            // `identifier`, `scoped_identifier`, `self`, `crate`, `super`.
            let mut path = join_path(prefix, &squash(text(node, src)));
            if let Some(stripped) = path.strip_suffix("::self") {
                path = stripped.to_string();
            }
            let Some(path) = relative_path(&path, depth) else {
                return;
            };
            let local = path.rsplit("::").next().unwrap_or(&path).to_string();
            bind(&path, &local, out);
        }
    }
}

/// The path of the item an inline `path` names or goes through, and that
/// item's name: `a::f` for `a::f`, and `a::S` for `a::S::new` and
/// `a::S<T>::new`. `None` when no module comes first: `Point::new` is a
/// plain reference to `Point`.
fn item_path(path: &str) -> Option<(String, String)> {
    let segs: Vec<&str> = path.split("::").collect();
    let modules = segs.iter().take_while(|s| is_module_segment(s)).count();
    let last = modules.min(segs.len() - 1);
    if last == 0 {
        return None;
    }
    let name = segs[last].split('<').next().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    Some((
        format!("{}::{name}", segs[..last].join("::")),
        name.to_string(),
    ))
}

/// How an import uses the path it names.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PathUse {
    /// Bound to this local name.
    Bind(String),
    Star,
    Opaque,
}

/// The whole path `imp` names, and how it uses it.
fn import_path(imp: &Import) -> Option<(PathUse, String)> {
    match imp {
        Import::Named { local, spec, name } => {
            Some((PathUse::Bind(local.clone()), format!("{spec}::{name}")))
        }
        Import::Namespace { local, spec } => Some((PathUse::Bind(local.clone()), spec.clone())),
        Import::Star { spec } => Some((PathUse::Star, spec.clone())),
        Import::Opaque { spec } => Some((PathUse::Opaque, spec.clone())),
        _ => None,
    }
}

/// Local name -> the paths `imports` bind it to.
fn bound_paths(imports: &[Import]) -> HashMap<String, Vec<String>> {
    let mut bound: HashMap<String, Vec<String>> = HashMap::new();
    for (how, path) in imports.iter().filter_map(import_path) {
        if let PathUse::Bind(local) = how {
            bound.entry(local).or_default().push(path);
        }
    }
    bound
}

/// Times one path's first segment is replaced (`use a::b; use b::c; c::f()`
/// takes two); it ends cycles such as `use a::a;`.
const MAX_REWRITES: usize = 4;

/// Most glob imports of one file looked through for a first segment.
const MAX_GLOBS: usize = 16;

/// Most imports added to one file by [`expand_first_segments`].
const MAX_EXPANDED: usize = 4096;

/// A path may start at a name the file itself binds: `use crate::a;` then
/// `a::b::f()` or `use a::f as g;`, and `use super::*;` then `a::f()`. For
/// each such path, also import the path with its first segment replaced by
/// what binds it. Imports are only ever added. A segment that a glob may
/// bring in is marked `?`: the path counts only if it is a module file there
/// (see [`rust_walk`]), since most (`mem` in `mem::swap`) are not.
fn expand_first_segments(bound: &HashMap<String, Vec<String>>, out: &mut ImportScan) {
    let mut paths: Vec<(PathUse, String)> = out.imports.iter().filter_map(import_path).collect();
    let written = paths.len();
    let mut seen: BTreeSet<(PathUse, String)> = paths.iter().cloned().collect();
    let mut start = 0;
    for _ in 0..MAX_REWRITES {
        let end = paths.len();
        for i in start..end {
            let (how, path) = paths[i].clone();
            let Some((first, rest)) = first_segment(&path) else {
                continue;
            };
            for to in bound.get(first).into_iter().flatten() {
                let new = (how.clone(), join_path(to, rest));
                if seen.len() < MAX_EXPANDED && seen.insert(new.clone()) {
                    paths.push(new);
                }
            }
        }
        start = end;
    }
    // `use super::*;` in `mod tests` is `self`: nothing to look through.
    let mut globs: Vec<String> = paths
        .iter()
        .filter(|(how, path)| *how == PathUse::Star && path != "self")
        .map(|(_, path)| path.clone())
        .take(MAX_GLOBS)
        .collect();
    // A glob may itself start at a name another one brings in.
    let mut at = 0;
    while at < globs.len() {
        for i in 0..globs.len() {
            if i != at && globs.len() < MAX_GLOBS {
                let new = first_segment(&globs[at])
                    .map(|(first, rest)| through_glob(&globs[i], first, rest));
                globs.extend(new.filter(|new| !globs.contains(new)));
            }
        }
        at += 1;
    }
    for (how, path) in paths.clone() {
        let Some((first, rest)) = first_segment(&path) else {
            continue;
        };
        for glob in &globs {
            let new = (how.clone(), through_glob(glob, first, rest));
            if seen.len() < MAX_EXPANDED && seen.insert(new.clone()) {
                paths.push(new);
            }
        }
    }
    for (how, spec) in paths.drain(written..) {
        match how {
            PathUse::Star => out.imports.push(Import::Star { spec }),
            PathUse::Opaque => out.imports.push(Import::Opaque { spec }),
            PathUse::Bind(local) => bind(&spec, &local, out),
        }
    }
}

/// The first segment of `path` that names something, and what follows it;
/// `None` when the path starts at `crate` or `super`.
fn first_segment(path: &str) -> Option<(&str, &str)> {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("self::") {
        path = rest;
    }
    let (first, rest) = path.split_once("::").unwrap_or((path, ""));
    (!matches!(first, "crate" | "self" | "super")).then_some((first, rest))
}

fn through_glob(glob: &str, first: &str, rest: &str) -> String {
    join_path(&format!("{glob}::?{first}"), rest)
}

/// The `a::b::c` paths spelled by the direct tokens of a macro's token tree.
fn token_paths(node: Node, src: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut segs: Vec<&str> = Vec::new();
    let mut after_colons = false;
    let flush = |segs: &mut Vec<&str>, paths: &mut Vec<String>| {
        if segs.len() >= 2 {
            paths.push(segs.join("::"));
        }
        segs.clear();
    };
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "identifier" | "crate" | "self" | "super" => {
                if !after_colons {
                    flush(&mut segs, &mut paths);
                }
                segs.push(text(child, src));
                after_colons = false;
            }
            "::" if !segs.is_empty() => after_colons = true,
            _ => {
                flush(&mut segs, &mut paths);
                after_colons = false;
            }
        }
    }
    flush(&mut segs, &mut paths);
    paths
}

/// Bind `local` to the item or module at `path`.
fn bind(path: &str, local: &str, out: &mut ImportScan) {
    match path.rsplit_once("::") {
        // A name a glob may bring in counts only as a module file.
        Some((spec, name)) if !name.starts_with('?') => out.imports.push(Import::Named {
            local: local.to_string(),
            spec: spec.to_string(),
            name: name.to_string(),
        }),
        _ => out.imports.push(Import::Namespace {
            local: local.to_string(),
            spec: path.to_string(),
        }),
    }
}

fn join_path(prefix: &str, path: &str) -> String {
    match (prefix.is_empty(), path.is_empty()) {
        (true, _) => path.to_string(),
        (_, true) => prefix.to_string(),
        _ => format!("{prefix}::{path}"),
    }
}

/// `path` as seen from the file rather than from the inline modules it is
/// written in: a leading `super` inside `mod tests { .. }` names the file's
/// own module. `None` for paths that can't name a repo file (`std::..`).
fn relative_path(path: &str, depth: usize) -> Option<String> {
    let path = path.trim_start_matches("::");
    let mut segs: Vec<&str> = path.split("::").collect();
    let first = *segs.first()?;
    if matches!(first, "std" | "core" | "alloc" | "Self" | "") {
        return None;
    }
    let supers = segs.iter().take_while(|s| **s == "super").count();
    let eaten = supers.min(depth);
    if eaten > 0 {
        segs.drain(..eaten);
        segs.insert(0, "self");
    }
    Some(segs.join("::"))
}

/// Whether a path segment can name a module or crate: `crate`, `self`,
/// `super` or a snake_case identifier (types are CamelCase).
fn is_module_segment(seg: &str) -> bool {
    matches!(seg, "crate" | "self" | "super")
        || seg
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && seg.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// `#[test]`, `#[tokio::test]`, `#[cfg(test)]`, `#[cfg(all(test, ..))]`.
fn is_test_attribute(attr: &str) -> bool {
    let inner = attr
        .trim_start_matches('#')
        .trim_start_matches('!')
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let (path, args) = inner.split_once('(').unwrap_or((inner, ""));
    let path = squash(path);
    let last = path.rsplit("::").next().unwrap_or(&path);
    if matches!(
        last,
        "test" | "rstest" | "test_case" | "quickcheck" | "proptest"
    ) {
        return true;
    }
    path == "cfg"
        && args
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|w| w == "test")
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect()
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether `file` is the root of a crate: `lib.rs`, `main.rs`, `build.rs`,
/// or a direct child of `tests/`, `examples/`, `benches/`, `src/bin/`.
fn is_crate_root(file: &str) -> bool {
    matches!(base(file), "lib.rs" | "main.rs" | "build.rs")
        || TARGET_DIRS.contains(&base(parent(file)))
}

/// The directory holding the child modules of the module in `file`.
fn module_dir(file: &str) -> String {
    if is_crate_root(file) || base(file) == "mod.rs" {
        parent(file).to_string()
    } else {
        file.strip_suffix(".rs").unwrap_or(file).to_string()
    }
}

/// The child module `name` of the module in `file`.
fn child_module(file: &str, name: &str, repo: &Repo) -> Option<String> {
    if let Some(path) = repo
        .rust_mod_paths
        .get(&(file.to_string(), name.to_string()))
    {
        return Some(path.clone());
    }
    let dir = module_dir(file);
    [
        join(&dir, &format!("{name}.rs")),
        join(&dir, &format!("{name}/mod.rs")),
    ]
    .into_iter()
    .find(|c| repo.has_file(c))
}

/// The files of the module that owns directory `dir`.
fn module_of_dir(dir: &str, repo: &Repo) -> Vec<String> {
    let own = join(dir, "mod.rs");
    if repo.has_file(&own) {
        return vec![own];
    }
    if !dir.is_empty() {
        let file = format!("{dir}.rs");
        if repo.has_file(&file) {
            return vec![file];
        }
    }
    ["lib.rs", "main.rs"]
        .iter()
        .map(|f| join(dir, f))
        .filter(|f| repo.has_file(f))
        .collect()
}

/// The parent module of the module in `file`.
fn super_module(file: &str, repo: &Repo) -> Vec<String> {
    if let Some(parent) = repo.rust_mod_parents.get(file) {
        return vec![parent.clone()];
    }
    if is_crate_root(file) {
        return Vec::new();
    }
    let dir = parent(file);
    let owner = if base(file) == "mod.rs" {
        parent(dir)
    } else {
        dir
    };
    module_of_dir(owner, repo)
}

/// The crate directory (nearest `Cargo.toml`) of `file`.
fn crate_dir<'a>(file: &str, repo: &'a Repo) -> Option<&'a str> {
    repo.cargo_crates
        .iter()
        .map(|(_, dir)| dir.as_str())
        .filter(|dir| dir.is_empty() || file.starts_with(&format!("{dir}/")))
        .max_by_key(|dir| dir.len())
}

/// The root file(s) of the crate `file` belongs to.
fn crate_root(file: &str, repo: &Repo) -> Vec<String> {
    let Some(dir) = crate_dir(file, repo) else {
        // No `Cargo.toml`: the nearest directory with a `lib.rs`/`main.rs`.
        let mut dir = parent(file);
        loop {
            let roots = ["lib.rs", "main.rs"]
                .iter()
                .map(|f| join(dir, f))
                .filter(|f| repo.has_file(f))
                .collect::<Vec<_>>();
            if !roots.is_empty() || dir.is_empty() {
                return roots;
            }
            dir = parent(dir);
        }
    };
    let rel = file[dir.len()..].trim_start_matches('/');
    let mut parts = rel.split('/');
    let first = parts.next().unwrap_or("");
    let target = match first {
        "tests" | "examples" | "benches" => Some(join(dir, first)),
        "src" if rel.starts_with("src/bin/") => Some(join(dir, "src/bin")),
        _ => None,
    };
    if let Some(target) = target {
        // `tests/x.rs` is its own root; `tests/x/..` has `tests/x/main.rs`.
        let rest = file[target.len()..].trim_start_matches('/');
        let top = rest.split('/').next().unwrap_or(rest);
        let root = if rest.contains('/') {
            join(&target, &format!("{top}/main.rs"))
        } else {
            join(&target, top)
        };
        return if repo.has_file(&root) {
            vec![root]
        } else {
            Vec::new()
        };
    }
    ["src/lib.rs", "src/main.rs"]
        .iter()
        .map(|f| join(dir, f))
        .filter(|f| repo.has_file(f))
        .collect()
}

/// The library root of the workspace crate called `name`.
fn named_crate(name: &str, repo: &Repo) -> Vec<String> {
    repo.cargo_crates
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, dir)| join(dir, "src/lib.rs"))
        .filter(|f| repo.has_file(f))
        .collect()
}

/// The files the module path `spec` leads to from `from`, and whether every
/// segment named a module file. When a segment names an item or an inline
/// module, the walk stops at the last file reached (the item lives there).
fn rust_path(spec: &str, from: &str, repo: &Repo) -> (Vec<String>, bool) {
    let (files, stop) = rust_walk(spec, from, repo);
    let complete = stop.is_none() && !files.is_empty();
    (files, complete)
}

/// [`rust_path`]'s walk: the files reached, and the segment it stopped at
/// (one that names no module file of theirs) if it stopped early. A segment
/// marked `?` (see [`expand_first_segments`]) is a guess: a walk that stops
/// at or before it reached nothing.
fn rust_walk(spec: &str, from: &str, repo: &Repo) -> (Vec<String>, Option<String>) {
    let mut segs = spec.split("::").filter(|s| !s.is_empty());
    let mut guesses = spec.matches('?').count();
    let Some(first) = segs.next() else {
        return (Vec::new(), None);
    };
    let mut cur = match first {
        "crate" => crate_root(from, repo),
        "self" => vec![from.to_string()],
        "super" => super_module(from, repo),
        name => match child_module(from, name, repo) {
            Some(child) => vec![child],
            None => named_crate(name, repo),
        },
    };
    for seg in segs {
        if cur.is_empty() {
            return (cur, None);
        }
        let (seg, guess) = match seg.strip_prefix('?') {
            Some(seg) => (seg, true),
            None => (seg, false),
        };
        let next: Vec<String> = if seg == "super" {
            cur.iter().flat_map(|f| super_module(f, repo)).collect()
        } else if seg == "self" {
            continue;
        } else {
            cur.iter()
                .filter_map(|f| child_module(f, seg, repo))
                .collect()
        };
        if next.is_empty() && guesses > 0 {
            return (next, None);
        }
        guesses -= usize::from(guess);
        if next.is_empty() {
            let item = (seg != "super" && is_identifier(seg)).then(|| seg.to_string());
            return (cur, item);
        }
        cur = next;
    }
    (cur, None)
}

/// A plain Rust identifier (`r#` raw identifiers excluded).
fn is_identifier(seg: &str) -> bool {
    seg.chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && seg.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// The file of a `#[path = "x.rs"]` attribute directly above the `mod`
/// item `node` (doc comments and other attributes may sit between). `None`
/// without one, or for a value with escapes.
fn path_attribute(node: Node, src: &str) -> Option<String> {
    let mut prev = node.prev_named_sibling();
    while let Some(p) = prev {
        match p.kind() {
            "attribute_item" => {
                let t = squash(text(p, src));
                if let Some(value) = t
                    .strip_prefix("#[path=\"")
                    .and_then(|v| v.strip_suffix("\"]"))
                {
                    if value.is_empty() || value.contains(['\\', '"']) {
                        return None;
                    }
                    return Some(value.to_string());
                }
            }
            "line_comment" | "block_comment" => {}
            _ => return None,
        }
        prev = p.prev_named_sibling();
    }
    None
}

/// Every `#[path]` module of the indexed Rust files, both ways:
/// `(declaring file, module name) -> file` and `file -> declaring file`.
/// Targets that are not indexed files are left out.
#[allow(clippy::type_complexity)]
pub(super) fn rust_mod_paths(
    files: &[FileRec],
    repo: &Repo,
) -> (HashMap<(String, String), String>, HashMap<String, String>) {
    let mut down = HashMap::new();
    let mut up = HashMap::new();
    for f in files {
        if f.lang.name() != "rust" {
            continue;
        }
        for imp in f.scan.iter().flat_map(|s| &s.imports) {
            let Import::ModPath { name, path } = imp else {
                continue;
            };
            let Some(target) = normalize(&join(parent(&f.path), path)) else {
                continue;
            };
            if !repo.has_file(&target) {
                continue;
            }
            up.entry(target.clone()).or_insert_with(|| f.path.clone());
            down.insert((f.path.clone(), name.clone()), target);
        }
    }
    (down, up)
}

/// The crate names a `Cargo.toml` declares: its `[package]` name and its
/// `[lib]` name, with `-` read as `_` (as Rust code spells them).
pub(super) fn cargo_crate_names(path: &Path) -> Vec<String> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() > super::MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut section = "";
    let mut names = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if section != "[package]" && section != "[lib]" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "name" {
            continue;
        }
        let value = value.trim().trim_matches(['"', '\'']).replace('-', "_");
        if !value.is_empty() && !names.contains(&value) {
            names.push(value);
        }
    }
    // A workspace root with no `[package]` still bounds `crate_dir`.
    if names.is_empty() {
        names.push(String::new());
    }
    names
}

// ---------------------------------------------------------------- Java ---

pub(super) struct Java;

/// JUnit 4 and 5 annotations that mark a test method.
const TEST_ANNOTATIONS: &[&str] = &[
    "Test",
    "ParameterizedTest",
    "RepeatedTest",
    "TestFactory",
    "TestTemplate",
];

fn in_test_tree(path: &str) -> bool {
    path.starts_with("src/test/") || path.contains("/src/test/")
}

impl LangSupport for Java {
    /// Surefire's default includes, under a `src/test/` tree.
    fn is_test(&self, path: &str) -> bool {
        let Some(stem) = base(path).strip_suffix(".java") else {
            return false;
        };
        in_test_tree(path)
            && (stem.starts_with("Test")
                || stem.ends_with("Test")
                || stem.ends_with("Tests")
                || stem.ends_with("TestCase"))
    }

    /// Any class with a JUnit test annotation; a file under `src/test/` that
    /// could not be scanned may be one.
    fn holds_tests(&self, path: &str, scan: Option<&FileScan>) -> bool {
        self.is_test(path) || scan.map_or(in_test_tree(path), |s| s.tests)
    }

    fn framework(&self, _path: &str, _repo: &Repo) -> Framework {
        Framework::JUnit
    }

    /// The `package` clause is top-level code: changing it moves every class.
    fn symbol<'a>(&self, kind: Option<EntityKind>, name: &'a str) -> &'a str {
        if name == "package" {
            MODULE
        } else {
            top_symbol(kind, name)
        }
    }

    fn scan_imports(&self, root: Node, src: &str, out: &mut ImportScan) {
        for child in named_children(root) {
            match child.kind() {
                "package_declaration" => {
                    out.ranges.push(child.byte_range());
                    out.package = named_children(child)
                        .into_iter()
                        .find(|n| matches!(n.kind(), "scoped_identifier" | "identifier"))
                        .map(|n| squash(text(n, src)));
                }
                "import_declaration" => {
                    out.ranges.push(child.byte_range());
                    java_import(child, src, out);
                }
                _ => {}
            }
        }
        java_qualified_names(root, src, out);
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if matches!(node.kind(), "marker_annotation" | "annotation") {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| text(n, src))
                    .unwrap_or_default();
                let last = name.rsplit('.').next().unwrap_or(name).trim();
                if TEST_ANNOTATIONS.contains(&last) {
                    out.tests = true;
                    return;
                }
                continue;
            }
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor));
        }
    }

    /// A class (`a.b.C`, or the class holding a nested one, `a.b.C.Inner`)
    /// or a package (`a.b`, for `import a.b.*`) under any source root.
    fn resolve(&self, spec: &str, _from: &str, repo: &Repo) -> Vec<String> {
        let segs: Vec<&str> = spec.split('.').filter(|s| !s.is_empty()).collect();
        java_target(&segs, repo).1
    }

    /// The top-level class `spec` names or leads into: `C` for `a.b.C`, for
    /// the nested `a.b.C.Inner` and for the members of `import a.b.C.*`, so
    /// a name bound from it stands for the class `C` of `C.java` (a nested
    /// class is no top-level symbol of its own). `None` for a package.
    fn inner_item(&self, spec: &str, _from: &str, repo: &Repo) -> Option<String> {
        let segs: Vec<&str> = spec.split('.').filter(|s| !s.is_empty()).collect();
        let k = java_target(&segs, repo).0?;
        Some(segs[k - 1].to_string())
    }

    /// Every class of the same package, in every source root (main code
    /// does not see test code).
    fn peers(&self, path: &str, repo: &Repo) -> Vec<String> {
        let dir = parent(path);
        let Some(rel) = repo
            .java_roots
            .iter()
            .filter(|r| r.is_empty() || dir == r.as_str() || dir.starts_with(&format!("{r}/")))
            .max_by_key(|r| r.len())
            .map(|r| dir[r.len()..].trim_start_matches('/'))
        else {
            return Vec::new();
        };
        let with_tests = in_test_tree(path);
        package_files(rel, repo, with_tests)
            .into_iter()
            .filter(|f| f != path)
            .collect()
    }

    /// A class is loaded when used, not because a same-package class is.
    fn peers_are_loaded(&self) -> bool {
        false
    }
}

/// What the dotted name `segs` names: the class file of its longest prefix
/// `segs[..k]` that is one (`a/b/C.java` under some source root), with that
/// `k`; or, when `segs` as a whole is no class but a package, the package's
/// files with no `k`.
fn java_target(segs: &[&str], repo: &Repo) -> (Option<usize>, Vec<String>) {
    for k in (1..=segs.len()).rev() {
        let rel = segs[..k].join("/");
        let class: Vec<String> = repo
            .java_roots
            .iter()
            .map(|r| join(r, &format!("{rel}.java")))
            .filter(|f| repo.has_file(f))
            .collect();
        if !class.is_empty() {
            return (Some(k), class);
        }
        if k == segs.len() {
            let package = package_files(&rel, repo, true);
            if !package.is_empty() {
                return (None, package);
            }
        }
    }
    (None, Vec::new())
}

/// The `.java` files of package dir `rel` in every source root.
fn package_files(rel: &str, repo: &Repo, with_tests: bool) -> Vec<String> {
    let mut out = Vec::new();
    for root in &repo.java_roots {
        let dir = join(root, rel);
        out.extend(
            repo.files_in_dir(&dir)
                .filter(|f| f.ends_with(".java") && (with_tests || !in_test_tree(f)))
                .map(str::to_string),
        );
    }
    out
}

/// `import a.b.C;`, `import a.b.*;`, `import static a.b.C.m;`,
/// `import static a.b.C.*;`.
fn java_import(node: Node, src: &str, out: &mut ImportScan) {
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    let is_static = children.iter().any(|c| c.kind() == "static");
    let star = children.iter().any(|c| c.kind() == "asterisk");
    let Some(path) = children
        .iter()
        .find(|c| matches!(c.kind(), "scoped_identifier" | "identifier"))
        .map(|n| squash(text(*n, src)))
    else {
        return;
    };
    match (is_static, star) {
        (false, false) => {
            let name = path.rsplit('.').next().unwrap_or(&path).to_string();
            out.imports.push(Import::Named {
                local: name.clone(),
                spec: path,
                name,
            });
        }
        (false, true) => out.imports.push(Import::Star { spec: path }),
        (true, false) => {
            // `m` is a member of class `a.b.C`.
            let Some((class, member)) = path.rsplit_once('.') else {
                return;
            };
            let name = class.rsplit('.').next().unwrap_or(class).to_string();
            out.imports.push(Import::Named {
                local: member.to_string(),
                spec: class.to_string(),
                name,
            });
        }
        (true, true) => out.imports.push(Import::Opaque { spec: path }),
    }
}

/// Fully qualified class names used in code without an import: each
/// longest dotted name (`a.b.C.m`, a type `a.b.C<T>`, the `a.b.C` of
/// `a.b.C.m().x`) that starts with a lowercase segment and has a capitalized
/// one after it. Which prefix is the class is only known against the repo (`com.Acme.tools.Hammer` has an
/// uppercase package segment, `a.b.C.Inner` a nested class), so the whole
/// name is the spec, resolved to its longest prefix that is a class file,
/// and each capitalized segment is bound to it like `import a.b.C;` binds
/// `C`. Names of the JDK (`java.`, `javax.`, `jdk.`) are skipped: they are
/// never repo files.
fn java_qualified_names(root: Node, src: &str, out: &mut ImportScan) {
    let mut seen = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "import_declaration" | "package_declaration" => continue,
            "field_access" | "scoped_type_identifier" | "scoped_identifier" => {
                if let Some(path) = dotted_name(node, src, &mut stack) {
                    if let Some(locals) = qualified_locals(&path) {
                        seen.extend(locals.into_iter().map(|l| (path.clone(), l.to_string())));
                    }
                }
                continue;
            }
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    for (spec, local) in seen {
        out.imports.push(Import::Named {
            name: local.clone(),
            local,
            spec,
        });
    }
}

/// The dotted name `node` spells (`a.b.C`), without comments and
/// annotations. `None` if it starts at anything but a name (`a.b.C.m().x`,
/// `a.b.C<T>.In`): that start is pushed on `stack`, to be searched for names
/// of its own, and so are the annotations.
fn dotted_name<'t>(node: Node<'t>, src: &str, stack: &mut Vec<Node<'t>>) -> Option<String> {
    let mut segs = Vec::new();
    let mut head = node;
    while matches!(
        head.kind(),
        "field_access" | "scoped_type_identifier" | "scoped_identifier"
    ) {
        let mut parts = named_children(head);
        parts.retain(|n| !n.is_extra());
        let last = parts.pop()?;
        let (&first, between) = parts.split_first()?;
        segs.push(text(last, src));
        stack.extend(between);
        head = first;
    }
    if !matches!(head.kind(), "identifier" | "type_identifier") {
        stack.push(head);
        return None;
    }
    segs.push(text(head, src));
    segs.reverse();
    Some(segs.join("."))
}

/// The capitalized segments (after the first) of a dotted name `a.b.C...`
/// that may be a fully qualified class name: identifiers only, a lowercase
/// first segment, and at least one capitalized segment. `None` otherwise,
/// for the JDK's packages, or for a dotted name with anything but
/// identifiers in it (`this.x`, calls, generics).
fn qualified_locals(path: &str) -> Option<Vec<&str>> {
    let segs: Vec<&str> = path.split('.').collect();
    let ident = |s: &str| {
        s.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
            && s.chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    };
    let upper = |s: &&str| s.starts_with(|c: char| c.is_uppercase());
    let first = segs[0];
    if segs.len() < 2
        || upper(&first)
        || matches!(first, "java" | "javax" | "jdk" | "this" | "super")
        || !segs.iter().all(|s| ident(s))
    {
        return None;
    }
    let locals: Vec<&str> = segs[1..].iter().copied().filter(upper).collect();
    (!locals.is_empty()).then_some(locals)
}

/// Java source roots: each file's directory minus its package path.
pub(super) fn java_roots(files: &[FileRec]) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    for f in files {
        if f.lang.name() != "java" {
            continue;
        }
        // A file that could not be scanned has an unknown package, not the
        // default one: taking its directory for a root would make its
        // parseable neighbours look like default-package classes of that
        // root and hide them from each other as peers.
        let Some(scan) = &f.scan else {
            continue;
        };
        let dir = parent(&f.path);
        let package = scan.package.as_deref().unwrap_or("").replace('.', "/");
        let root = if package.is_empty() {
            Some(dir)
        } else if dir == package {
            Some("")
        } else {
            dir.strip_suffix(&format!("/{package}"))
        };
        if let Some(root) = root {
            roots.insert(root.to_string());
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::super::{ChangedEntity, Framework, TestMap};

    fn map(name: &str) -> TestMap {
        let root = crate::test_support::manifest_dir().join("../../tests/fixtures");
        TestMap::build(&root.join(name), None).expect("fixture builds")
    }

    /// `(changed file, changed entity or None for the whole file, tests)`.
    type Case<'a> = (&'a str, Option<&'a str>, &'a [&'a str]);

    fn check(map: &TestMap, cases: &[Case]) {
        for (path, entity, want) in cases {
            let change = match entity {
                Some(e) => ChangedEntity::entity(*path, *e),
                None => ChangedEntity::file(*path),
            };
            let sel = map.affected(&[change]);
            assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
            let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
            assert_eq!(got, want.to_vec(), "change {path} {entity:?}");
        }
    }

    #[test]
    fn rust_test_map_finds_unit_and_integration_tests() {
        let map = map("verify_rust");
        let tests: Vec<(String, Framework)> = map
            .tests()
            .into_iter()
            .map(|t| (t.path, t.framework))
            .collect();
        let want = [
            "app/src/main.rs",
            "geo/src/lib.rs",
            "geo/src/util.rs",
            "geo/tests/area.rs",
            "geo/tests/perimeter.rs",
            "geo/tests/version.rs",
        ];
        // `shapes.rs` has no tests; `tests/common/mod.rs` is a helper.
        assert_eq!(
            tests,
            want.map(|p| (p.to_string(), Framework::CargoTest)).to_vec()
        );
        check(
            &map,
            &[
                // Its own `#[cfg(test)] mod tests`, and through
                // `crate::util::square` -> `Circle` -> `pub use` in lib.rs ->
                // `use geo_core::Circle` in an integration test.
                (
                    "geo/src/util.rs",
                    Some("square"),
                    &["geo/src/util.rs", "geo/tests/area.rs"],
                ),
                ("geo/src/util.rs", Some("cube"), &["geo/src/util.rs"]),
                // A method of an inherent impl counts as its type.
                (
                    "geo/src/shapes.rs",
                    Some("Circle.area"),
                    &["geo/tests/area.rs"],
                ),
                // `use geo_core::shapes::perimeter` from another crate too.
                (
                    "geo/src/shapes.rs",
                    Some("perimeter"),
                    &["app/src/main.rs", "geo/tests/perimeter.rs"],
                ),
                // An inline path inside a macro, `assert_eq!(geo_core::version(), 1)`.
                (
                    "geo/src/lib.rs",
                    Some("version"),
                    &["geo/src/lib.rs", "geo/tests/version.rs"],
                ),
                // `mod common;` in an integration test.
                (
                    "geo/tests/common/mod.rs",
                    Some("check"),
                    &["geo/tests/perimeter.rs"],
                ),
            ],
        );
    }

    /// `#[path]` modules and `use` of inline modules declared in another
    /// file (bead yonk-4grs).
    #[test]
    fn rust_test_map_follows_path_attributes_and_inline_modules() {
        let map = map("verify_rust_paths");
        check(
            &map,
            &[
                // `#[path = "impl/engine.rs"] pub mod engine;` in lib.rs.
                ("src/impl/engine.rs", Some("start"), &["tests/engine.rs"]),
                ("src/impl/engine.rs", Some("stop"), &["tests/stop.rs"]),
                // `super::nested::gamma()` in the `#[path]` file reaches
                // lib.rs's `nested`, so `gamma` reaches the users of `stop`.
                (
                    "src/nested.rs",
                    Some("gamma"),
                    &["tests/gamma.rs", "tests/stop.rs"],
                ),
                // `use paths::nested::inner::alpha` and `inner::*` depend on
                // the inline module `inner`, not on all of nested.rs.
                (
                    "src/nested.rs",
                    Some("inner.alpha"),
                    &["tests/glob.rs", "tests/inner.rs"],
                ),
                ("src/nested.rs", Some("other.beta"), &["tests/other.rs"]),
                // A whole-file change still reaches every user (engine.rs
                // loads nested.rs, so all of it counts).
                (
                    "src/nested.rs",
                    None,
                    &[
                        "tests/engine.rs",
                        "tests/gamma.rs",
                        "tests/glob.rs",
                        "tests/inner.rs",
                        "tests/other.rs",
                        "tests/stop.rs",
                    ],
                ),
            ],
        );
    }

    #[test]
    fn rust_path_attributes_parse() {
        use super::path_attribute;
        use crate::parse::named_children;
        for (src, want) in [
            ("#[path = \"a/b.rs\"]\nmod m;\n", Some("a/b.rs")),
            (
                "#[path=\"x.rs\"]\n/// Doc.\n#[cfg(unix)]\nmod m;\n",
                Some("x.rs"),
            ),
            ("#[cfg_attr(unix, path = \"x.rs\")]\nmod m;\n", None),
            ("#[path = \"a\\\\b.rs\"]\nmod m;\n", None),
            ("#[path = \"x.rs\"]\nfn f() {}\nmod m;\n", None),
            ("mod m;\n", None),
        ] {
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&tree_sitter_rust::LANGUAGE.into())
                .unwrap();
            let tree = parser.parse(src, None).unwrap();
            let root = tree.root_node();
            let m = named_children(root)
                .into_iter()
                .rfind(|n| n.kind() == "mod_item")
                .unwrap();
            assert_eq!(path_attribute(m, src).as_deref(), want, "{src:?}");
        }
    }

    #[test]
    fn java_test_map_follows_imports() {
        let map = map("verify_java");
        let tests: Vec<(String, Framework)> = map
            .tests()
            .into_iter()
            .map(|t| (t.path, t.framework))
            .collect();
        let want = [
            "src/test/java/com/acme/app/ShapesSpec.java",
            "src/test/java/com/acme/app/StringsCheck.java",
            "src/test/java/com/acme/geo/CircleTest.java",
        ];
        // `Fixtures.java` has no `@Test`: a helper, not a test.
        assert_eq!(
            tests,
            want.map(|p| (p.to_string(), Framework::JUnit)).to_vec()
        );
        check(
            &map,
            &[
                // `CircleTest` sees `Circle` without an import: same package
                // in the mirrored `src/test/java` root. `ShapesSpec` imports
                // `square` statically.
                (
                    "src/main/java/com/acme/util/MathUtil.java",
                    Some("MathUtil.square"),
                    &[
                        "src/test/java/com/acme/app/ShapesSpec.java",
                        "src/test/java/com/acme/geo/CircleTest.java",
                    ],
                ),
                (
                    "src/main/java/com/acme/geo/Circle.java",
                    Some("Circle.area"),
                    &["src/test/java/com/acme/geo/CircleTest.java"],
                ),
                (
                    "src/main/java/com/acme/geo/Square.java",
                    Some("Square.side"),
                    &["src/test/java/com/acme/app/ShapesSpec.java"],
                ),
                // `import com.acme.util.*` uses `Strings`, not `MathUtil`.
                (
                    "src/main/java/com/acme/util/Strings.java",
                    Some("Strings.shout"),
                    &["src/test/java/com/acme/app/StringsCheck.java"],
                ),
                // A package change moves the class: a whole-file change,
                // which reaches the classes that use it. Same-package peers
                // are not loaded by each other (bead yonk-vw6r), so neither
                // `CircleTest` (a peer of `Square`) nor `StringsCheck` (a
                // peer of `ShapesSpec`) is reached.
                (
                    "src/main/java/com/acme/geo/Square.java",
                    Some("package"),
                    &["src/test/java/com/acme/app/ShapesSpec.java"],
                ),
            ],
        );
    }

    /// Fully qualified names used without an import (bead yonk-lbh4).
    #[test]
    fn java_test_map_follows_fully_qualified_names() {
        let map = map("verify_java_fqn");
        let tests: Vec<String> = map.tests().into_iter().map(|t| t.path).collect();
        assert_eq!(
            tests,
            [
                "src/test/java/com/acme/app/CircleTest.java",
                "src/test/java/com/acme/app/ShoutTest.java",
            ]
        );
        check(
            &map,
            &[
                // `com.acme.util.Strings.shout("a")` in a test.
                (
                    "src/main/java/com/acme/util/Strings.java",
                    Some("Strings.shout"),
                    &["src/test/java/com/acme/app/ShoutTest.java"],
                ),
                // `new com.acme.geo.Circle(1)` and the type
                // `java.util.List<com.acme.geo.Circle>`.
                (
                    "src/main/java/com/acme/geo/Circle.java",
                    Some("Circle.area"),
                    &["src/test/java/com/acme/app/CircleTest.java"],
                ),
                // Main code too: `com.acme.util.MathUtil.square(r)` in Circle.
                (
                    "src/main/java/com/acme/util/MathUtil.java",
                    Some("MathUtil.square"),
                    &["src/test/java/com/acme/app/CircleTest.java"],
                ),
                // Named by no test, directly or through other classes.
                (
                    "src/main/java/com/acme/geo/Square.java",
                    Some("Square.side"),
                    &[],
                ),
            ],
        );
    }

    /// Fully qualified names with an uppercase package segment, and nested
    /// classes imported or written out (bead yonk-2ryk).
    #[test]
    fn java_test_map_follows_nested_classes_and_uppercase_packages() {
        let map = map("verify_java_fqn_nested");
        let tests: Vec<String> = map.tests().into_iter().map(|t| t.path).collect();
        assert_eq!(
            tests,
            [
                "src/test/java/com/acme/app/BoxFqnTest.java",
                "src/test/java/com/acme/app/BoxImportTest.java",
                "src/test/java/com/acme/app/HammerTest.java",
                "src/test/java/com/acme/star/BoxStarTest.java",
            ]
        );
        // `BoxStarTest`'s star import makes its whole file depend on
        // `Shapes`; that no longer spreads to its package peers
        // (`java_file_level_dependencies_do_not_spread_to_package_peers`).
        let boxes: &[&str] = &[
            "src/test/java/com/acme/app/BoxFqnTest.java",
            "src/test/java/com/acme/app/BoxImportTest.java",
            "src/test/java/com/acme/star/BoxStarTest.java",
        ];
        check(
            &map,
            &[
                // `new org.Example.tools.Hammer()`: the package segment
                // `Example` is capitalized.
                (
                    "src/main/java/org/Example/tools/Hammer.java",
                    Some("Hammer.hit"),
                    &["src/test/java/com/acme/app/HammerTest.java"],
                ),
                (
                    "src/main/java/org/Example/tools/Saw.java",
                    Some("Saw.cut"),
                    &[],
                ),
                // `import com.acme.geo.Shapes.Box;`, `import
                // com.acme.geo.Shapes.*;` and `com.acme.geo.Shapes.Box`
                // written out all depend on the class `Shapes`.
                (
                    "src/main/java/com/acme/geo/Shapes.java",
                    Some("Shapes.Box.size"),
                    boxes,
                ),
                (
                    "src/main/java/com/acme/geo/Shapes.java",
                    Some("Shapes.count"),
                    boxes,
                ),
                // Not on all of Shapes.java: its other top-level class
                // `Helper` reaches none of them.
                (
                    "src/main/java/com/acme/geo/Shapes.java",
                    Some("Helper.help"),
                    &[],
                ),
            ],
        );
    }

    /// A file-level dependency of one class (an opaque `import static
    /// a.b.C.*`, a class star import) reaches the classes that use it, not
    /// every class of its package (bead yonk-vw6r).
    #[test]
    fn java_file_level_dependencies_do_not_spread_to_package_peers() {
        let map = map("verify_java_peers");
        let tests: Vec<String> = map.tests().into_iter().map(|t| t.path).collect();
        let broken = "src/test/java/com/acme/app/Broken.java";
        let class_star = "src/test/java/com/acme/app/ClassStarTest.java";
        let loud = "src/test/java/com/acme/app/LoudTest.java";
        let numbers = "src/test/java/com/acme/app/NumbersTest.java";
        let static_star = "src/test/java/com/acme/app/StaticStarTest.java";
        // Broken.java does not parse; under src/test/ it may hold tests.
        assert_eq!(tests, [broken, class_star, loud, numbers, static_star]);
        check(
            &map,
            &[
                // `import static com.acme.util.Strings.*;` is opaque: the
                // whole of StaticStarTest.java and Loud.java depend on
                // Strings. LoudTest uses `Loud`, so it is reached through
                // that reference; the other classes of the package are not.
                (
                    "src/main/java/com/acme/util/Strings.java",
                    Some("Strings.shout"),
                    &[loud, static_star],
                ),
                (
                    "src/main/java/com/acme/util/Strings.java",
                    None,
                    &[loud, static_star],
                ),
                // `import com.acme.geo.Shapes.*;` depends on the class
                // `Shapes`, for ClassStarTest alone.
                (
                    "src/main/java/com/acme/geo/Shapes.java",
                    Some("Shapes.Box.size"),
                    &[class_star],
                ),
                // A plain import stays a plain import.
                (
                    "src/main/java/com/acme/util/Numbers.java",
                    Some("Numbers.one"),
                    &[numbers],
                ),
                // A peer the scanner could not read still reaches every
                // class of its package: nothing tells which use it.
                (
                    broken,
                    None,
                    &[broken, class_star, loud, numbers, static_star],
                ),
            ],
        );
    }

    #[test]
    fn java_qualified_names_bind_capitalized_segments() {
        use super::qualified_locals;
        for (path, want) in [
            ("com.acme.util.Strings", Some(&["Strings"][..])),
            ("com.acme.util.Strings.shout", Some(&["Strings"][..])),
            ("com.acme.geo.Circle.Inner", Some(&["Circle", "Inner"][..])),
            ("org.Example.tools.Hammer", Some(&["Example", "Hammer"][..])),
            ("acme.Strings", Some(&["Strings"][..])),
            ("java.util.List", None),
            ("javax.inject.Inject", None),
            ("jdk.internal.Misc", None),
            ("Strings.shout", None),
            ("Acme.tools.Hammer", None),
            ("this.r", None),
            ("this.Strings", None),
            ("super.Strings", None),
            ("x.y", None),
            ("Strings", None),
            ("a.b().C", None),
        ] {
            assert_eq!(qualified_locals(path).as_deref(), want, "{path}");
        }
    }

    #[test]
    fn rust_symbols_and_test_attributes() {
        use super::{is_test_attribute, Rust};
        use crate::verify::LangSupport;
        use crate::EntityKind;
        let cases: &[(&str, &str)] = &[
            ("Point<T>", "Point"),
            ("Point<T>.new", "Point"),
            ("fmt::Display for Point<T>", "<module>"),
            ("fmt::Display for Point<T>.fmt", "<module>"),
            ("tests.use super::*", "tests"),
            ("build", "build"),
            ("f#2", "f"),
        ];
        for (name, want) in cases {
            assert_eq!(Rust.symbol(None, name), *want, "{name}");
        }
        assert_eq!(Rust.symbol(Some(EntityKind::Import), "use"), "<module>");
        for (attr, want) in [
            ("#[test]", true),
            ("#[tokio::test]", true),
            ("#[cfg(test)]", true),
            ("#[cfg(all(test, unix))]", true),
            ("#[cfg(feature = \"testing\")]", false),
            ("#[derive(Debug)]", false),
        ] {
            assert_eq!(is_test_attribute(attr), want, "{attr}");
        }
    }
}
