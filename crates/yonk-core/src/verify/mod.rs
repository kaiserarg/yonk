//! Entity-to-test map from static imports. Owned by bead `yonk-85m.1`.
//!
//! [`TestMap::build`] answers "which tests reach these changed entities?"
//! without running anything:
//!
//! 1. Walk the repo and discover test files per framework (Vitest/Jest
//!    `*.test.*`, `*.spec.*` and `__tests__/`; pytest `test_*.py` and
//!    `*_test.py`; Bun's `*.test.*`, `*_test.*`, `*.spec.*` and `*_spec.*`
//!    where `bun:test` or a `bun test` script says so; `go test`
//!    `*_test.go`; `cargo test` `tests/*.rs` and files with `#[test]` or
//!    `#[cfg(test)]`; JUnit `@Test` classes and `src/test/**/*Test.java`).
//! 2. Scan every TypeScript/JavaScript, Python and Go file once with
//!    tree-sitter: its top-level symbols, the identifiers each symbol
//!    mentions, and its imports. Scans are cached by content hash in
//!    `<git-common-dir>/yonk/testmap-cache.json` ([`cache_path`]), so a
//!    rebuild only parses changed files, and worktrees share one cache.
//! 3. Link the scans into a graph whose nodes are `(file, top-level symbol)`
//!    plus one `<module>` node per file for its top-level code. A symbol
//!    depends on the symbols its identifiers resolve to (same file, same Go
//!    package, `conftest.py` fixtures and those of the `pytest_plugins`
//!    modules, config `-p` plugins and `pytest11` entry points, imports,
//!    re-exports), and on its own file's `<module>`,
//!    which depends on the `<module>` of every file it imports or lists in
//!    `pytest_plugins` (loading runs that code).
//! 4. [`TestMap::affected`] walks the graph backwards from the changed
//!    entities and returns every test file it reaches.
//!
//! Per-language import scanning and module resolution live in their own
//! files (`ecma.rs`, `python.rs`, `go.rs`) behind `LangSupport`, so a new
//! language is one new file plus one arm in `support`.
//!
//! # Conservative by design
//!
//! A missed test is worse than an extra one, so anything uncertain widens the
//! selection: a class member's change counts as a change to its class; a
//! change between entities (top-level statements, imports) counts as a change
//! to the whole file; a name imported from a file that doesn't define it, a
//! namespace used without a recognizable member, a file that doesn't parse
//! and an opaque `require()` all make the user depend on the whole file, and
//! a file that doesn't parse depends on all it may name (`unparsed.rs`). A
//! deleted name counts as a change to its whole file too, except in Go
//! (every use spells it) and for a deleted non-default TS/JS function
//! declaration or plain Python `def` (no decorator,
//! no call in its signature; [`ChangedEntity::removed_plain_def`]): loading
//! its module ran no code for it, so only code that names it, imports it,
//! spells it in a string, star-imports or introspects the module can notice
//! (a module that lists its own globals stays a whole-file change). A
//! deleted top-level Java type also reaches the code of its package that
//! still names it (`java_types.rs`). A
//! Python symbol whose definition runs code on import (a registering
//! decorator or initializer: `@app.route(...)`, `JSON = register(...)`)
//! is a load dependency of its module, so a change to it reaches every
//! file that loads the module. A
//! changed path the map doesn't know (deleted or renamed files, other
//! languages, config and fixture data) is reported in
//! [`Selection::unmapped`]; callers should then run every test. A TS/JS
//! import of a workspace package by its `package.json` name whose entry is
//! not a source file git tracks (`exports` naming a built `dist/index.js`),
//! or only leads to one that isn't (a stub, `module.exports =
//! require("./dist")`), depends on every source file of that package
//! (`ecma_resolve.rs`). Resolution runs on every build and is never cached,
//! so a renamed or added `package.json` takes effect at once.
//!
//! Known blind spots: name-based reference matching (a local variable that
//! shadows an import still counts as a use, which only widens), dynamic
//! imports with computed specifiers, tsconfig `paths` and `#` imports, a
//! workspace package installed under another name (`"x": "npm:@acme/y"`, `link:`), and
//! dynamically generated pytest plugin declarations.

mod cache;
pub mod coverage;
mod ecma;
mod ecma_classes; // bead yonk-gcah
mod ecma_config;
mod ecma_glob;
mod ecma_resolve; // bead yonk-z9wn5.6
mod explain;
#[cfg(test)]
mod fingerprint; // bead yonk-uftk: unit tests only; build.rs includes the file
pub mod flaky; // bead yonk-85m.4
pub mod go; // `test_functions`: bead yonk-85m.12
mod graph;
mod java_types;
mod langpacks;
mod pytest_config;
mod python;
mod python_classes;
mod scan;
mod unparsed;

#[cfg(test)]
mod tests;

use crate::parse::parse_with_tree;
use crate::{EntityKind, Language};
pub use explain::{Explanation, Hop};
use scan::{top_symbol, FileScan, Import, ImportScan, MODULE};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tree_sitter::Node;

/// Python names that look attributes or globals up by a computed name
/// (`getattr(m, key)`, `globals()`, `sys.modules[__name__]`), so code
/// using them may notice that any name is gone. Sorted.
const INTROSPECTION: &[&str] = &[
    "__dict__",
    "__getattribute__",
    "attrgetter",
    "delattr",
    "dir",
    "getattr",
    "getattr_static",
    "getmembers",
    "globals",
    "hasattr",
    "locals",
    "modules",
    "setattr",
    "vars",
];

/// Whether a top-level Python def `name` of the file at `path` may be
/// called without anything naming it: test-framework hooks (`pytest_*`,
/// xunit-style `setup_module`, unittest `load_tests`), dunders (a module
/// `__getattr__` serves every missing attribute), and anything in a
/// `conftest.py`, which pytest loads by location (modules named in a
/// `pytest_plugins` list get the same treatment in [`TestMap::affected`]).
/// Deleting one is a whole-file change, not a deleted plain def.
fn called_unnamed(path: &str, name: &str) -> bool {
    const HOOKS: &[&str] = &[
        "load_tests",
        "setUpModule",
        "setup",
        "setup_function",
        "setup_module",
        "tearDownModule",
        "teardown",
        "teardown_function",
        "teardown_module",
    ];
    let file = path.rsplit('/').next().unwrap_or(path);
    file == "conftest.py"
        || name.starts_with("pytest_")
        || (name.starts_with("__") && name.ends_with("__"))
        || HOOKS.contains(&name)
}

/// The name pytest's `pytest_plugins` would end a Python file's module
/// path with: the file stem, or the package directory of an `__init__.py`.
fn python_module_stem(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    let stem = file.strip_suffix(".py").unwrap_or(file);
    if stem == "__init__" {
        parts.next().unwrap_or(stem)
    } else {
        stem
    }
}

/// The [`INTROSPECTION`] names that can list a module's own globals from
/// inside it (`globals()`, `dir()`, `vars()`, `sys.modules[__name__]`).
/// `getattr(sys, "x")` inside the module looks at another object. Sorted.
const SELF_INTROSPECTION: &[&str] = &["__dict__", "dir", "globals", "locals", "modules", "vars"];

/// Files larger than this are not parsed; they count as one opaque unit.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Directories never walked: VCS data, dependencies, build output, caches.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "vendor",
    "dist",
    "build",
    "out",
    "coverage",
    "__pycache__",
    "venv",
    "site-packages",
];

/// The test runner a test file belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Framework {
    Vitest,
    Jest,
    /// `bun test`.
    Bun,
    Pytest,
    GoTest,
    /// `cargo test`: Rust `#[test]` functions and `tests/` integration files.
    CargoTest,
    /// JUnit, through Maven or Gradle.
    #[serde(rename = "junit")]
    JUnit,
}

/// A discovered test file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct TestFile {
    /// Repo-relative path with `/` separators.
    pub path: String,
    pub framework: Framework,
}

/// One changed entity, or a whole changed file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangedEntity {
    /// Repo-relative path with `/` separators.
    pub path: String,
    /// The entity's name as [`crate::parse::parse_entities`] reports it
    /// (`f`, `Class.method`, `T.Method`), or `None` for the whole file.
    pub entity: Option<String>,
    /// The entity was deleted, and its old definition ran no code when its
    /// module loaded (a non-default TS/JS function declaration or a Python
    /// `def` with no decorator and no call in its
    /// signature), so only code that names it can notice it is gone. Set by
    /// [`diff_entities`]; lets [`TestMap::affected`] select the code that
    /// names it instead of everything that loads its file.
    pub removed_plain_def: bool,
    /// The top-level Java types that went with this change: the old version
    /// of the file declared them and the new one doesn't, or not in the same
    /// package. Set by [`diff_entities`]; [`TestMap::affected`] also selects
    /// the code of their package that still names them.
    pub removed_types: Vec<RemovedType>,
}

/// A top-level Java type that a file no longer declares.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemovedType {
    /// The package it was in, empty for the default one, or `None` if that
    /// can't be told.
    pub package: Option<String>,
    pub name: String,
}

impl ChangedEntity {
    /// The whole file at `path` changed (added, deleted, unparseable).
    pub fn file(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            entity: None,
            removed_plain_def: false,
            removed_types: Vec::new(),
        }
    }

    /// Entity `name` of the file at `path` changed.
    pub fn entity(path: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            entity: Some(name.into()),
            removed_plain_def: false,
            removed_types: Vec::new(),
        }
    }

    /// Entity `name` of the file at `path` was deleted, and its old
    /// definition ran no code on import (see
    /// [`removed_plain_def`](Self::removed_plain_def)).
    pub fn removed_plain_def(path: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            removed_plain_def: true,
            ..Self::entity(path, name)
        }
    }
}

/// The tests a set of changes reaches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Selection {
    /// Affected test files, sorted by path.
    pub tests: Vec<TestFile>,
    /// Changed paths the map has no file for. Their effect is unknown:
    /// callers should run every test when this is non-empty.
    pub unmapped: Vec<String>,
}

/// Per-language hooks: test discovery, import scanning, module resolution.
pub(crate) trait LangSupport: Sync {
    /// Whether the repo-relative `path` is a test file for this language.
    fn is_test(&self, path: &str) -> bool;
    /// The runner for test file `path`.
    fn framework(&self, path: &str, repo: &Repo) -> Framework;
    /// The runner of `path` if it is a test file, given its scan (`None` if
    /// it could not be scanned).
    fn test_framework(
        &self,
        path: &str,
        scan: Option<&FileScan>,
        repo: &Repo,
    ) -> Option<Framework> {
        (self.holds_tests(path, scan) || self.config_test(path, repo))
            .then(|| self.framework(path, repo))
    }
    /// Record the imports under `root` and the byte ranges of the
    /// statements that hold them.
    fn scan_imports(&self, root: Node, src: &str, out: &mut ImportScan);
    /// The repo files module specifier `spec`, written in `from`, names.
    /// Empty for packages outside the repo.
    fn resolve(&self, spec: &str, from: &str, repo: &Repo) -> Vec<String>;
    /// The top-level symbol of the files [`resolve`](Self::resolve) returns
    /// that `spec` itself leads into, when `spec` goes on past them (Rust
    /// `a::inner` with `inner` an inline `mod` of `a.rs`: `inner`). A name
    /// imported from `spec` then stands for that symbol, not for a symbol of
    /// its own. `None` when `spec` names whole files.
    fn inner_item(&self, _spec: &str, _from: &str, _repo: &Repo) -> Option<String> {
        None
    }
    /// The files `name` names when imported from `spec` and `name` is
    /// itself a module (Python `from pkg import submodule`).
    fn submodule(&self, _spec: &str, _name: &str, _from: &str, _repo: &Repo) -> Vec<String> {
        Vec::new()
    }
    /// Files whose top-level names `path` sees without importing them
    /// (Go package siblings, pytest `conftest.py`).
    fn peers(&self, _path: &str, _repo: &Repo) -> Vec<String> {
        Vec::new()
    }
    /// Whether loading a file loads its [`peers`](Self::peers) too, so
    /// its top-level code (and every whole-file dependency of a peer)
    /// reaches it. True for Go package siblings, which compile together,
    /// and pytest's `conftest.py` files, which always run. A language whose
    /// peers are only visible (Java same-package classes, loaded when used)
    /// returns false: the references to a peer's symbols already carry its
    /// dependencies, and a file-level dependency of one class (`import
    /// static a.b.C.*`) must not spread to every class of its package.
    fn peers_are_loaded(&self) -> bool {
        true
    }
    /// When `file` (scanned as `scan`) imports names from `target` only to
    /// re-export them (a Python package `__init__.py`), the attribute of
    /// `file` that `target` itself is reachable as (`pkg.types`). Loading
    /// `file` then doesn't make every such `target` a dependency of the
    /// files that load it: they depend on the names they use instead, and
    /// fall back to the whole closure when a name can't be resolved.
    /// `target_scan` is `target`'s scan (`None` if it could not be scanned).
    /// `None` keeps the load.
    fn reexport_attr(
        &self,
        _file: &str,
        _scan: &FileScan,
        _target: &str,
        _target_scan: Option<&FileScan>,
    ) -> Option<String> {
        None
    }
    /// Whether the file holds tests, given its scan (`None` if it could not
    /// be scanned). Languages whose tests live inside source files (Rust
    /// `#[cfg(test)]`, JUnit `@Test`) look at the scan too.
    fn holds_tests(&self, path: &str, _scan: Option<&FileScan>) -> bool {
        self.is_test(path)
    }
    /// Whether `path` is a test file only because the runner's config in
    /// `repo` says so (a Vitest project `include` or typecheck pattern).
    /// Checked after [`holds_tests`](Self::holds_tests) says no.
    fn config_test(&self, _path: &str, _repo: &Repo) -> bool {
        false
    }
    /// Whether string literals shaped like an identifier count as mentions
    /// of a split-out class member (see [`scan::ClassInfo`]): Python's
    /// `getattr(obj, "run")` calls `run` by name.
    fn string_mentions(&self) -> bool {
        false
    }
    /// Whether every use of a top-level name spells it as an identifier
    /// (no string lookups such as Python `getattr` or JS `obj[key]`), so
    /// the users of a deleted symbol are the symbols that mention its name.
    fn textual_refs(&self) -> bool {
        false
    }
    /// Whether top-level symbol `name` runs without anything naming it
    /// (Go `init`, `var _ = f()`, `TestMain`), so a change to it counts as
    /// a change to its whole file.
    fn runs_unnamed(&self, _name: &str) -> bool {
        false
    }
    /// Whether identifier `name` is a blank that refers to nothing (Go's
    /// `_`), so it is never a reference to a symbol of that name.
    fn is_blank(&self, _name: &str) -> bool {
        false
    }
    /// Whether identifier leaf `node` uses the value it names as a whole
    /// rather than through an attribute (Python `getattr(ns, x)`, `f(ns)`,
    /// `ns = ...`, but not `ns.member`). A namespace used so is opaque:
    /// its users depend on all of it, whatever other names they mention
    /// (see [`Symbol::bare`](scan::Symbol::bare)). `false` keeps the
    /// name-matching resolution for every use.
    fn bare_use(&self, _node: Node) -> bool {
        false
    }
    /// The member identifier leaf `node` is looked up by when it names a
    /// literal one by string, as Python `getattr(ns, "Kind")` does: such a
    /// use counts as `ns.Kind`, so it narrows to that member instead of
    /// making the namespace opaque (bead yonk-6niz). `None` leaves the use
    /// to [`bare_use`](Self::bare_use).
    fn literal_member<'s>(&self, _node: Node, _src: &'s str) -> Option<&'s str> {
        None
    }
    /// The top-level symbol entity `name` (of `kind`, if known) belongs to.
    fn symbol<'a>(&self, kind: Option<EntityKind>, name: &'a str) -> &'a str {
        top_symbol(kind, name)
    }
}

/// The [`LangSupport`] for `lang`, or `None` for a language pack the test
/// map does not cover yet (its files are left out of the map, so changes to
/// them are reported as unmapped rather than mapped to no tests).
pub(crate) fn support(lang: Language) -> Option<&'static dyn LangSupport> {
    match lang {
        Language::TypeScript | Language::Tsx | Language::JavaScript => Some(&ecma::Ecma),
        Language::Python => Some(&python::Python),
        Language::Go => Some(&go::Go),
        _ if lang.name() == "rust" => Some(&langpacks::Rust),
        _ if lang.name() == "java" => Some(&langpacks::Java),
        _ => None,
    }
}

/// The repo's file layout, for module resolution.
pub(crate) struct Repo {
    root: PathBuf,
    /// Repo-relative paths of every source file the map indexes.
    files: BTreeSet<String>,
    /// `(module path, repo-relative dir)` of every `go.mod`.
    go_modules: Vec<(String, String)>,
    /// `(crate name, repo-relative dir)` of every `Cargo.toml` package.
    cargo_crates: Vec<(String, String)>,
    /// Java source roots (`src/main/java`), from the files' package clauses.
    java_roots: BTreeSet<String>,
    /// Rust `#[path]` modules: `(declaring file, module name)` -> file.
    rust_mod_paths: HashMap<(String, String), String>,
    /// Rust `#[path]` module files -> the file that declares them.
    rust_mod_parents: HashMap<String, String>,
    /// Vitest/Jest configs read per directory, for plain files a config's
    /// globs name (`ecma::Ecma::config_test`).
    ecma_configs: ecma::ConfigCache,
    /// The `package.json` packages of the repo, for imports by name.
    ecma_packages: ecma_resolve::Packages,
    /// Plugin files named by `-p` in the pytest configs of each directory.
    pytest_configs: Mutex<HashMap<String, Arc<[String]>>>,
    /// Autoloaded by pytest across directory boundaries.
    pytest_entry_points: Arc<[String]>,
}

impl Repo {
    pub(crate) fn has_file(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    /// Indexed files directly inside `dir` (`""` is the root).
    pub(crate) fn files_in_dir<'a>(&'a self, dir: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let len = prefix.len();
        self.files
            .range(prefix.clone()..)
            .take_while(move |f| f.starts_with(&prefix))
            .filter(move |f| !f[len..].contains('/'))
            .map(String::as_str)
    }

    pub(crate) fn go_modules(&self) -> &[(String, String)] {
        &self.go_modules
    }

    /// Resolve relative to the declaration, then try suffixes for src layouts.
    fn resolve_pytest_plugin(&self, spec: &str, from: &str) -> Vec<String> {
        let hits = python::Python.resolve(spec, from, self);
        if hits.is_empty() {
            self.files_ending_with(spec)
        } else {
            hits
        }
    }

    /// The repo files the pytest configs of `dir` load with `-p` (in
    /// `addopts`), cached per directory.
    pub(crate) fn pytest_config_plugins(&self, dir: &str) -> Arc<[String]> {
        if let Some(hit) = self
            .pytest_configs
            .lock()
            .ok()
            .and_then(|c| c.get(dir).cloned())
        {
            return hit;
        }
        let mut found: Vec<String> = Vec::new();
        let from = ecma::join(dir, "conftest.py");
        for name in pytest_config::CONFIG_FILES {
            let Some(text) = self.read(&ecma::join(dir, name)) else {
                continue;
            };
            for spec in pytest_config::addopts_plugins(name, &text) {
                for h in self.resolve_pytest_plugin(&spec, &from) {
                    if !found.contains(&h) {
                        found.push(h);
                    }
                }
            }
        }
        let found: Arc<[String]> = found.into();
        if let Ok(mut cache) = self.pytest_configs.lock() {
            cache.insert(dir.to_string(), found.clone());
        }
        found
    }

    /// Indexed `.py` files whose path ends with the module `spec`
    /// (`a/b.py` or `a/b/__init__.py`) at a `/` boundary.
    fn files_ending_with(&self, spec: &str) -> Vec<String> {
        let rel = spec.replace('.', "/");
        let (m, p) = (format!("{rel}.py"), format!("{rel}/__init__.py"));
        let at_boundary = |f: &str, suffix: &str| {
            f.strip_suffix(suffix)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
        };
        self.files
            .iter()
            .filter(|f| at_boundary(f, &m) || at_boundary(f, &p))
            .cloned()
            .collect()
    }

    /// Read a small repo file (a `package.json`), if present.
    pub(crate) fn read(&self, path: &str) -> Option<String> {
        read_small_file(&self.root.join(path))
    }
}

fn read_small_file(full: &Path) -> Option<String> {
    let meta = std::fs::metadata(full).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(full).ok()
}

/// One indexed source file.
pub(crate) struct FileRec {
    pub path: String,
    pub lang: Language,
    /// `None` if the file is too large, not UTF-8 or doesn't parse.
    pub scan: Option<FileScan>,
    /// What an unscanned file's text says it may use (`unparsed.rs`).
    pub guess: Option<Box<unparsed::Guess>>,
    pub test: Option<Framework>,
    /// Made up to stand under unknown imports (`ecma_resolve.rs`).
    pub net: bool,
}

/// The entity-to-test map of one repo snapshot.
pub struct TestMap {
    /// The working tree the map was built from.
    root: PathBuf,
    files: Vec<FileRec>,
    index: HashMap<String, u32>,
    graph: graph::Graph,
    ecma_packages: ecma_resolve::Packages,
    /// Plugins loaded through `-p` or `pytest11`.
    config_plugins: BTreeSet<u32>,
    /// Files a `bunfig.toml` preloads into every `bun test` run.
    bun_preloads: BTreeSet<u32>,
}

impl TestMap {
    /// Build the map for the working tree at `root`. With `cache` (see
    /// [`cache_path`]), file scans are reused by content hash and the cache
    /// is updated; a missing, stale or corrupt cache is ignored and failing to
    /// write it is not an error.
    pub fn build(root: &Path, cache: Option<&Path>) -> io::Result<TestMap> {
        let (paths, go_modules, cargo_crates, entry_points, manifests, bunfigs) = walk(root)?;
        let ecma_packages = ecma_resolve::Packages::new(root, manifests, &paths);
        let mut repo = Repo {
            root: root.to_path_buf(),
            files: paths.iter().map(|(p, _)| p.clone()).collect(),
            go_modules,
            cargo_crates,
            java_roots: BTreeSet::new(),
            rust_mod_paths: HashMap::new(),
            rust_mod_parents: HashMap::new(),
            ecma_configs: Default::default(),
            ecma_packages,
            pytest_configs: Default::default(),
            pytest_entry_points: Default::default(),
        };
        let mut plugins = BTreeSet::new();
        for (spec, dir) in entry_points {
            let from = ecma::join(&dir, "conftest.py");
            plugins.extend(repo.resolve_pytest_plugin(&spec, &from));
        }
        repo.pytest_entry_points = plugins.into_iter().collect();
        let old_cache = cache.map(cache::load).unwrap_or_default();
        let scanned = scan_all(root, &paths, &old_cache);

        let mut files = Vec::with_capacity(paths.len());
        let mut used = HashMap::with_capacity(paths.len());
        for ((path, lang), (key, scan)) in paths.into_iter().zip(scanned) {
            if let Some(key) = key {
                used.insert(key, scan.clone());
            }
            let test = support(lang).and_then(|s| s.test_framework(&path, scan.as_ref(), &repo));
            let guess = (scan.is_none() && support(lang).is_some())
                .then(|| Box::new(unparsed::guess(root, &path, lang)));
            files.push(FileRec {
                path,
                lang,
                guess,
                scan,
                test,
                net: false,
            });
        }
        if let Some(cache) = cache {
            // Best effort: a read-only common dir only costs speed.
            let _ = cache::save(cache, used, old_cache);
        }
        repo.java_roots = langpacks::java_roots(&files);
        (repo.rust_mod_paths, repo.rust_mod_parents) = langpacks::rust_mod_paths(&files, &repo);
        let indexed = &repo.files;
        repo.ecma_packages
            .mark_stubs(&files, &|c| indexed.contains(c));
        // After the cache is written: this depends on more than a file's bytes.
        ecma_resolve::widen(&mut files, &repo);
        let graph = graph::Graph::build(&files, &repo);
        let index: HashMap<String, u32> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i as u32))
            .collect();
        let config_plugins = repo
            .pytest_configs
            .lock()
            .map(|c| {
                c.values()
                    .flat_map(|v| v.iter())
                    .chain(repo.pytest_entry_points.iter())
                    .filter_map(|p| index.get(p).copied())
                    .collect()
            })
            .unwrap_or_default();
        let bun_preloads = bunfigs
            .iter()
            .flat_map(|dir| ecma::bun_preload_files(dir, &repo))
            .filter_map(|p| index.get(&p).copied())
            .collect();
        Ok(TestMap {
            root: root.to_path_buf(),
            files,
            index,
            graph,
            ecma_packages: repo.ecma_packages,
            config_plugins,
            bun_preloads,
        })
    }

    /// Build the map for the working tree at `root`, cached in the common
    /// git dir of the repo `root` is in (if any).
    pub fn build_cached(root: &Path) -> io::Result<TestMap> {
        let common = crate::stats::find_git_common_dir(root, None, None);
        TestMap::build(root, common.map(|c| cache_path(&c)).as_deref())
    }

    /// Every discovered test file, sorted by path.
    pub fn tests(&self) -> Vec<TestFile> {
        self.files
            .iter()
            .filter_map(|f| {
                f.test.map(|framework| TestFile {
                    path: f.path.clone(),
                    framework,
                })
            })
            .collect()
    }

    /// The tests that reach any of `changes`, transitively through imports
    /// and references. A change that reaches a Bun preload file selects every
    /// test: it runs before them all, whatever they import.
    pub fn affected(&self, changes: &[ChangedEntity]) -> Selection {
        let mut unmapped = BTreeSet::new();
        let seeds = self.seeds(changes, &mut unmapped);
        let reached = self.graph.reaching(&seeds, |f| {
            self.files[f as usize].test.is_some() || self.bun_preloads.contains(&f)
        });
        if self.bun_preloads.iter().any(|f| reached.contains(f)) {
            return Selection {
                tests: self.tests(),
                unmapped: unmapped.into_iter().collect(),
            };
        }
        let tests: BTreeSet<TestFile> = reached
            .into_iter()
            .filter_map(|file| {
                let f = &self.files[file as usize];
                f.test.map(|framework| TestFile {
                    path: f.path.clone(),
                    framework,
                })
            })
            .collect();
        Selection {
            tests: tests.into_iter().collect(),
            unmapped: unmapped.into_iter().collect(),
        }
    }

    /// The unscanned files that alone lead `changes` to a test: the changes
    /// reach tests ([`TestMap::affected`]), but none without what was guessed
    /// from those files' text (`unparsed.rs`). Empty otherwise.
    pub fn only_guessed(&self, changes: &[ChangedEntity]) -> Vec<String> {
        let guessing = |f: u32| self.files[f as usize].guess.is_some();
        if !(0..self.files.len() as u32).any(guessing) {
            return Vec::new();
        }
        let seeds = self.seeds(changes, &mut BTreeSet::new());
        let test = |f: u32| self.files[f as usize].test.is_some();
        if self
            .graph
            .reaching_surely(&seeds, test)
            .into_iter()
            .any(test)
        {
            return Vec::new();
        }
        self.graph
            .guesses_between(&seeds, test, guessing)
            .into_iter()
            .map(|f| self.files[f as usize].path.clone())
            .collect()
    }

    /// The first Bun preload file (`bunfig.toml`) that `changes` reach, if
    /// any: why [`TestMap::affected`] selects every test.
    pub fn reached_bun_preload(&self, changes: &[ChangedEntity]) -> Option<String> {
        if self.bun_preloads.is_empty() {
            return None;
        }
        let seeds = self.seeds(changes, &mut BTreeSet::new());
        let reached = self
            .graph
            .reaching(&seeds, |f| self.bun_preloads.contains(&f));
        self.bun_preloads
            .iter()
            .find(|f| reached.contains(f))
            .map(|&f| self.files[f as usize].path.clone())
    }

    /// The graph nodes `changes` start from, as [`TestMap::affected`]
    /// walks them; paths the map doesn't know go to `unmapped`.
    pub(crate) fn seeds(
        &self,
        changes: &[ChangedEntity],
        unmapped: &mut BTreeSet<String>,
    ) -> Vec<u32> {
        let mut seeds = Vec::new();
        // Deleted plain Python defs: `(file, name)`, resolved in one pass.
        let mut removed_ecma = Vec::new();
        let mut removed: Vec<(u32, &str)> = Vec::new();
        let mut removed_java = BTreeSet::new();
        for change in changes {
            let path = normalize_path(&change.path);
            let Some(&file) = self.index.get(&path) else {
                unmapped.insert(path);
                continue;
            };
            removed_java.extend(change.removed_types.iter().map(|t| (file, t.clone())));
            // A class member split out of its class (`Class.method`).
            if let Some(node) = change
                .entity
                .as_deref()
                .and_then(|name| self.member_node(file, name))
            {
                seeds.push(node);
                continue;
            }
            let lang = support(self.files[file as usize].lang);
            let symbol = change.entity.as_deref().map_or(MODULE, |name| {
                lang.map_or_else(|| top_symbol(None, name), |l| l.symbol(None, name))
            });
            // Code that runs without being named (Go `init`): a change to
            // it is a change to the whole file.
            if lang.is_some_and(|l| l.runs_unnamed(symbol)) {
                seeds.push(self.graph.module(file));
                continue;
            }
            match self.graph.node(file, symbol) {
                Some(node) => seeds.push(node),
                // A symbol the file no longer defines (deleted, renamed) may
                // still be used somewhere. Where every use spells the name,
                // its users are the symbols that mention it; elsewhere,
                // treat it as a whole-file change.
                None if lang.is_some_and(|l| l.textual_refs()) => {
                    self.mentioning(self.files[file as usize].lang, symbol, &mut seeds);
                }
                // A deleted plain Python `def` changes nothing at import:
                // only code that names it, imports it, looks it up by a
                // string or uses its module wholesale can notice.
                None if change.removed_plain_def
                    && self.files[file as usize].lang == Language::Python
                    && !called_unnamed(&path, symbol) =>
                {
                    removed.push((file, symbol));
                }
                None if change.removed_plain_def
                    && ecma::supports(self.files[file as usize].lang) =>
                {
                    removed_ecma.push((file, symbol))
                }
                None => {
                    seeds.push(self.graph.module(file));
                    // A Java type named by a caller that knows no package.
                    let f = &self.files[file as usize];
                    if f.lang.name() == "java" && change.removed_types.is_empty() {
                        let package = f.scan.as_ref();
                        let package = package.map(|s| s.package.clone().unwrap_or_default());
                        let name = symbol.to_string();
                        removed_java.insert((file, RemovedType { package, name }));
                    }
                }
            }
        }
        if !removed_java.is_empty() {
            self.naming_removed_java(&removed_java, &mut seeds);
        }
        if !removed_ecma.is_empty() {
            self.naming_removed_ecma(&removed_ecma, &mut seeds);
        }
        if !removed.is_empty() {
            // Modules named in a `pytest_plugins` list are loaded by pytest
            // like a `conftest.py`: a deleted def there is a whole-file
            // change. pytest loads them through the file that lists them,
            // whether or not it imports them, so that file is seeded too
            // (the graph links the entries it can resolve; this word-level
            // match also covers the ones it can't).
            let plugins = self.pytest_plugin_names();
            removed.retain(|&(file, _)| {
                if self.config_plugins.contains(&file) {
                    seeds.push(self.graph.module(file));
                    return false;
                }
                let stem = python_module_stem(&self.files[file as usize].path);
                let Some(listers) = plugins.get(stem) else {
                    return true;
                };
                seeds.push(self.graph.module(file));
                seeds.extend(listers.iter().map(|&l| self.graph.module(l)));
                false
            });
            self.naming_removed(&removed, &mut seeds);
        }
        seeds
    }

    /// Every identifier-shaped word in a string of a Python file that sets
    /// `pytest_plugins` (`["pkg.plugin"]` gives `pkg` and `plugin`), with
    /// the files whose strings hold it: the last component of each module
    /// pytest loads as a plugin is among them. Word-level, so it can only
    /// over-match, which widens.
    fn pytest_plugin_names(&self) -> BTreeMap<&str, Vec<u32>> {
        const PLUGINS: &str = "pytest_plugins";
        let has = |refs: &[String]| refs.binary_search_by(|r| r.as_str().cmp(PLUGINS)).is_ok();
        let mut out: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for (i, f) in self.files.iter().enumerate() {
            if f.lang != Language::Python {
                continue;
            }
            let Some(scan) = &f.scan else { continue };
            let sets = has(&scan.module_refs)
                || scan
                    .symbols
                    .iter()
                    .any(|s| s.name == PLUGINS || has(&s.refs));
            if !sets {
                continue;
            }
            let words: BTreeSet<&str> = scan
                .module_strs
                .iter()
                .chain(scan.symbols.iter().flat_map(|s| s.strs.iter()))
                .map(String::as_str)
                .collect();
            for w in words {
                out.entry(w).or_default().push(i as u32);
            }
        }
        out
    }

    /// Push the nodes of `lang` files that mention identifier `name`: each
    /// symbol whose references hold it, the `<module>` of a file whose
    /// top-level code does, and the `<module>` of every file that could
    /// not be scanned (it may mention anything).
    fn mentioning(&self, lang: Language, name: &str, out: &mut Vec<u32>) {
        for (i, f) in self.files.iter().enumerate() {
            if f.lang != lang {
                continue;
            }
            let file = i as u32;
            let Some(scan) = &f.scan else {
                out.push(self.graph.module(file));
                continue;
            };
            let has = |refs: &[String]| refs.binary_search_by(|r| r.as_str().cmp(name)).is_ok();
            if has(&scan.module_refs) {
                out.push(self.graph.module(file));
            }
            for sym in &scan.symbols {
                if has(&sym.refs) {
                    out.extend(self.graph.node(file, &sym.name));
                }
            }
        }
    }

    /// Push the nodes that can notice that the top-level names `removed`
    /// (`(Python file, name)`) are gone:
    ///
    /// - every symbol that mentions a name ([`Self::mentioning`]);
    /// - the `<module>` of every file that imports a name (`from m import
    ///   name` fails at load; import statements are not references);
    /// - every symbol holding a string literal that spells a name
    ///   (`monkeypatch.setattr("pkg.m.name", ...)`, `getattr(m, "name")`);
    /// - the users of the file as a whole (`#names`: opaque imports, a
    ///   namespace with no recognizable member);
    /// - the direct users of the file that introspect ([`INTROSPECTION`]:
    ///   `getattr(m, key)` next to `m.known`), and files that star-import
    ///   it, whose namespace changes;
    /// - the whole file, when it introspects its own namespace
    ///   (`globals()`, `dir()`, `sys.modules[__name__]`).
    ///
    /// Each Python file is read once. A file that can't be read or parsed
    /// now counts as mentioning every name everywhere.
    fn naming_removed(&self, removed: &[(u32, &str)], out: &mut Vec<u32>) {
        let mut files: BTreeSet<u32> = BTreeSet::new();
        for &(file, name) in removed {
            files.insert(file);
            self.mentioning(Language::Python, name, out);
        }
        let introspects = |refs: &[String]| {
            INTROSPECTION
                .iter()
                .any(|n| refs.binary_search_by(|r| r.as_str().cmp(n)).is_ok())
        };
        for &file in &files {
            out.push(self.graph.names(file));
            let Some(scan) = &self.files[file as usize].scan else {
                self.graph.whole(file, out);
                continue;
            };
            let own_ns = |refs: &[String]| {
                SELF_INTROSPECTION
                    .iter()
                    .any(|n| refs.binary_search_by(|r| r.as_str().cmp(n)).is_ok())
            };
            if own_ns(&scan.module_refs) || scan.symbols.iter().any(|s| own_ns(&s.refs)) {
                self.graph.whole(file, out);
            }
            // Direct users of the file's nodes that look names up, or that
            // star-import it.
            let own: Vec<u32> = std::iter::once(self.graph.module(file))
                .chain(
                    scan.symbols
                        .iter()
                        .filter_map(|s| self.graph.node(file, &s.name)),
                )
                .collect();
            for &n in &own {
                for &d in self.graph.dependents(n) {
                    let (df, sym) = self.graph.describe(d);
                    if df == file {
                        continue;
                    }
                    let Some(dscan) = &self.files[df as usize].scan else {
                        out.push(d);
                        continue;
                    };
                    let hit = if sym == MODULE {
                        introspects(&dscan.module_refs)
                            || dscan
                                .imports
                                .iter()
                                .any(|i| matches!(i, Import::Star { .. }))
                    } else {
                        dscan
                            .symbols
                            .iter()
                            .find(|s| s.name == sym)
                            .map_or(true, |s| introspects(&s.refs))
                    };
                    if hit {
                        out.push(d);
                    }
                }
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            if f.lang != Language::Python {
                continue;
            }
            let id = i as u32;
            let Some(scan) = &f.scan else {
                continue; // `mentioning` already seeded its `<module>`.
            };
            let imports_one = scan.imports.iter().any(|imp| match imp {
                Import::Named { name: n, .. } | Import::ReExport { name: n, .. } => {
                    removed.iter().any(|(_, r)| r == n)
                }
                _ => false,
            });
            if imports_one {
                out.push(self.graph.module(id));
            }
            let full = self.root.join(&f.path);
            let src = match std::fs::metadata(&full) {
                Ok(m) if m.len() <= MAX_FILE_BYTES => std::fs::read_to_string(&full).ok(),
                _ => None,
            };
            let Some(src) = src else {
                self.graph.whole(id, out);
                continue;
            };
            for &(_, name) in removed {
                if !python::has_word(&src, name) {
                    continue;
                }
                match python::string_owners(&src, name) {
                    Some(owners) => {
                        for owner in owners {
                            match self.graph.node(id, &owner) {
                                Some(node) => out.push(node),
                                // Edited since the map was built.
                                None => self.graph.whole(id, out),
                            }
                        }
                    }
                    None => self.graph.whole(id, out),
                }
            }
        }
    }

    /// The node of entity `name` (`Class.method`, `Class.prop#2`) of
    /// `file` if the map splits it out of its class.
    fn member_node(&self, file: u32, name: &str) -> Option<u32> {
        let member = name.split('#').next().unwrap_or(name);
        member
            .contains('.')
            .then(|| self.graph.node(file, member))
            .flatten()
    }

    /// The node of entity `name` of `file`: a split-out class member
    /// (`Class.method`, `Class.prop#2`) if the map has one, else the
    /// top-level symbol it belongs to.
    fn entity_node(&self, file: u32, name: &str) -> Option<u32> {
        if let Some(node) = self.member_node(file, name) {
            return Some(node);
        }
        let lang = support(self.files[file as usize].lang);
        let symbol = lang.map_or_else(|| top_symbol(None, name), |l| l.symbol(None, name));
        self.graph.node(file, symbol)
    }

    /// The `(path, symbol)` pairs that depend directly on entity `name` of
    /// the file at `path` (`<module>` for a file's top-level code), sorted.
    /// A class member resolves to its class, or to itself where the map
    /// splits it out (a Python `Class.method`, whose dependents are the
    /// symbols mentioning `method`), so callers should check the text for
    /// the member. Empty when the map has no
    /// such file or symbol.
    pub fn dependents(&self, path: &str, name: &str) -> Vec<(String, String)> {
        let path = normalize_path(path);
        let Some(&file) = self.index.get(&path) else {
            return Vec::new();
        };
        let Some(node) = self.entity_node(file, name) else {
            return Vec::new();
        };
        let mentioned = self
            .graph
            .mentioned_by(node)
            .map_or([&[][..], &[][..]], |(_, by)| by);
        let mut out: Vec<(String, String)> = self
            .graph
            .dependents(node)
            .iter()
            .chain(mentioned[0])
            .chain(mentioned[1])
            .map(|&d| {
                let (f, sym) = self.graph.describe(d);
                (self.files[f as usize].path.clone(), sym.to_string())
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Where [`TestMap::build_cached`] keeps its cache for a repo whose common
/// git dir is `git_common_dir`.
pub fn cache_path(git_common_dir: &Path) -> PathBuf {
    git_common_dir.join("yonk").join("testmap-cache.json")
}

/// The entities that differ between two versions of the file at `path`, as
/// [`ChangedEntity`] values for [`TestMap::affected`]. Added and deleted
/// entities count as changed. If either version can't be parsed into
/// entities, the whole file is reported as changed.
pub fn diff_entities(path: &str, old: &str, new: &str) -> Vec<ChangedEntity> {
    let file = || vec![ChangedEntity::file(path)];
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return file();
    };
    let (before, after) = (parse_with_tree(lang, old), parse_with_tree(lang, new));
    let gone = if lang.name() == "java" {
        java_types::gone(
            (old, before.as_ref().ok().map(|p| &p.tree)),
            (new, after.as_ref().ok().map(|p| &p.tree)),
        )
    } else {
        Vec::new()
    };
    let whole = || {
        vec![ChangedEntity {
            removed_types: gone.clone(),
            ..ChangedEntity::file(path)
        }]
    };
    let (Ok(before), Ok(after)) = (before, after) else {
        return whole();
    };
    let (before_named, before_module, before_rest) = split_entities(old, &before.entities);
    let (after_named, after_module, after_rest) = split_entities(new, &after.entities);
    let mut changed: BTreeSet<String> = BTreeSet::new();
    // Top-level code changed (whitespace-only gaps aside): the whole file,
    // unless only Go imports changed and their users are known.
    if before_module != after_module {
        if lang != Language::Go || before_rest != after_rest {
            return whole();
        }
        match go::import_users((old, &before), (new, &after)) {
            Some(users) => changed.extend(users),
            None => return whole(),
        }
    }
    // Deleted entities whose definition ran no code on import.
    let mut plain_removed: BTreeSet<String> = BTreeSet::new();
    for key in before_named.keys().chain(after_named.keys()) {
        if before_named.get(key) != after_named.get(key) {
            changed.insert(key.1.to_string());
        }
    }
    // A Python entity whose old definition ran code on import (a
    // registering decorator or initializer) and whose new one doesn't: the
    // new scan can't tell that loading the module changed.
    if lang == Language::Python && !changed.is_empty() {
        let (old_runs, new_runs) = (python::load_runner(old), python::load_runner(new));
        let dropped = before_named.iter().any(|((_, name), text)| {
            let mut now = after_named.iter().filter(|(k, _)| k.1 == *name).peekable();
            now.peek().is_some()
                && changed.contains(*name)
                && old_runs(text)
                && now.all(|(_, t)| !new_runs(t))
        });
        if dropped {
            return whole();
        }
    }
    if lang == Language::Python || ecma::supports(lang) {
        let after_names: BTreeSet<&str> = after_named.keys().map(|k| k.1).collect();
        for ((kind, name), text) in &before_named {
            if kind != "Function" || after_names.contains(name) {
                continue;
            }
            let plain = if lang == Language::Python {
                python::plain_def(text)
            } else {
                // Nested declarations have qualified keys and overloads have numbered keys.
                !name.contains(['/', '#'])
                    && !before_named.contains_key(&(kind.clone(), format!("{name}#2").as_str()))
                    && ecma::plain_function(lang, text)
            };
            if plain {
                plain_removed.insert(name.to_string());
            }
        }
    }
    // A lost type goes with the change of its name, or with that of the
    // `package` clause that moved it.
    let gone: Vec<(&str, &RemovedType)> = gone
        .iter()
        .map(|t| match changed.contains(&t.name) {
            true => (t.name.as_str(), t),
            false => ("package", t),
        })
        .collect();
    if gone.iter().any(|(of, _)| !changed.contains(*of)) {
        return whole();
    }
    changed
        .into_iter()
        .map(|name| {
            let own = gone.iter().filter(|(of, _)| *of == name);
            let removed_types: Vec<RemovedType> = own.map(|(_, t)| (*t).clone()).collect();
            if !removed_types.is_empty() {
                ChangedEntity {
                    removed_types,
                    ..ChangedEntity::entity(path, name)
                }
            } else if plain_removed.contains(&name) {
                ChangedEntity::removed_plain_def(path, name)
            } else {
                ChangedEntity::entity(path, name)
            }
        })
        .collect()
}

/// Named entities keyed by `(kind, name)`, the trimmed texts of the
/// non-blank top-level code between them, in order, and the same without
/// import entities.
#[allow(clippy::type_complexity)]
fn split_entities<'a>(
    src: &'a str,
    entities: &'a [crate::Entity],
) -> (
    BTreeMap<(String, &'a str), &'a str>,
    Vec<&'a str>,
    Vec<&'a str>,
) {
    let mut named = BTreeMap::new();
    let mut module = Vec::new();
    let mut rest = Vec::new();
    for e in entities {
        let text = src.get(e.span.clone()).unwrap_or_default();
        match e.kind {
            EntityKind::Interstitial | EntityKind::Import => {
                let text = text.trim();
                if !text.is_empty() {
                    module.push(text);
                    if e.kind == EntityKind::Interstitial {
                        rest.push(text);
                    }
                }
            }
            kind => {
                named.insert((format!("{kind:?}"), e.name.as_str()), text);
            }
        }
    }
    (named, module, rest)
}

fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut path = path.as_str();
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    path.to_string()
}

/// Every supported source file under `root` (sorted, repo-relative), and the
/// `go.mod` modules, `Cargo.toml` crates, pytest entry points, named
/// `package.json` packages and directories with a `bunfig.toml` found on the
/// way.
#[allow(clippy::type_complexity)]
fn walk(
    root: &Path,
) -> io::Result<(
    Vec<(String, Language)>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<ecma_resolve::Manifest>,
    Vec<String>,
)> {
    let mut files = Vec::new();
    let mut go_modules = Vec::new();
    let mut cargo_crates = Vec::new();
    let mut entry_points = Vec::new();
    let mut manifests = Vec::new();
    let mut bunfigs = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            // The root must be readable; unreadable subdirectories are skipped.
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            // `file_type` does not follow symlinks, so links are skipped.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let child_rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((entry.path(), child_rel));
                }
            } else if kind.is_file() {
                if matches!(name.as_str(), "pyproject.toml" | "setup.cfg" | "setup.py") {
                    if let Some(text) = read_small_file(&entry.path()) {
                        for spec in pytest_config::entry_point_plugins(&name, &text) {
                            entry_points.push((spec, rel.clone()));
                        }
                    }
                }
                if name == "package.json" {
                    manifests.extend(
                        read_small_file(&entry.path())
                            .and_then(|text| ecma_resolve::Manifest::parse(&text, &rel)),
                    );
                } else if name == "bunfig.toml" {
                    bunfigs.push(rel.clone());
                } else if name == "go.mod" {
                    if let Some(module) = go_module(&entry.path()) {
                        go_modules.push((module, rel.clone()));
                    }
                } else if name == "Cargo.toml" {
                    for krate in langpacks::cargo_crate_names(&entry.path()) {
                        cargo_crates.push((krate, rel.clone()));
                    }
                } else if let Some(lang) =
                    Language::from_path(Path::new(&name)).filter(|lang| support(*lang).is_some())
                {
                    files.push((child_rel, lang));
                }
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    go_modules.sort();
    cargo_crates.sort();
    Ok((
        files,
        go_modules,
        cargo_crates,
        entry_points,
        manifests,
        bunfigs,
    ))
}

/// The module path a `go.mod` declares.
fn go_module(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("module")?;
        if !rest.starts_with([' ', '\t']) {
            return None;
        }
        let module = scan::unquote(rest.trim());
        (!module.is_empty()).then_some(module)
    })
}

/// A scanned file: its cache key (if it could be read) and its scan.
type Scanned = (Option<String>, Option<FileScan>);

/// Scan `paths` in parallel, reusing `cached` scans by content key.
fn scan_all(
    root: &Path,
    paths: &[(String, Language)],
    cached: &HashMap<String, Option<FileScan>>,
) -> Vec<Scanned> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8)
        .min(paths.len() / 16 + 1);
    let chunk = paths.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                let handle = scope.spawn(move || {
                    part.iter()
                        .map(|(p, lang)| scan_one(root, p, *lang, cached))
                        .collect::<Vec<_>>()
                });
                (part.len(), handle)
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|(len, handle)| {
                // A scanner thread that died leaves its files opaque.
                handle.join().unwrap_or_else(|_| vec![(None, None); len])
            })
            .collect()
    })
}

fn scan_one(
    root: &Path,
    path: &str,
    lang: Language,
    cached: &HashMap<String, Option<FileScan>>,
) -> Scanned {
    let full = root.join(path);
    let too_large = std::fs::metadata(&full).map_or(true, |m| m.len() > MAX_FILE_BYTES);
    if too_large {
        return (None, None);
    }
    let Ok(bytes) = std::fs::read(&full) else {
        return (None, None);
    };
    let key = cache::key(lang, &bytes);
    if let Some(scan) = cached.get(&key) {
        return (Some(key), scan.clone());
    }
    let scan = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|src| scan::scan_file(lang, src));
    (Some(key), scan)
}
