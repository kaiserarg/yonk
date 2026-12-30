//! Imports of a workspace package by its name (`@acme/shared`,
//! `@acme/shared/sub`), as pnpm, npm, Yarn and Bun monorepos write them.
//! Owned by bead `yonk-z9wn5.6`.
//!
//! Packages are the named `package.json` files of the repo. An entry point
//! is trusted only when every target `package.json` gives for it is a source
//! file git tracks (outside a git repo, one on disk). Otherwise (`exports`
//! naming an unbuilt `dist/index.js`) the import depends on every source file
//! of the package, whatever names it binds: an extra test is cheap, a missed
//! one is not. The same goes for a *stub*, a tracked entry that only leads to
//! such output (`module.exports = require("./dist/index.js")`).
//!
//! Aliases (bead `yonk-z9wn5.7`) resolve here too: tsconfig `paths` and
//! `baseUrl`, `package.json` `imports` (`#x`), and the literal ones of Vite,
//! Vitest and Jest configs. Everything an alias may mean is linked, since
//! which config applies depends on how the tests are run. An import that
//! stays *unknown* ([`Packages::unknown`]) is taken to reach any code that
//! some test reaches ([`add_net`]).
//!
//! Known limit: where tsconfig or `imports` resolves an import, that is
//! trusted, even if a runner alias we can't read sends it to another file.

use super::ecma::{self, candidates, join, normalize};
use super::ecma_config::{self, Alias};
use super::graph::Graph;
use super::scan::{FileScan, Import};
use super::{read_small_file, FileRec, Repo};
use crate::refactor::{tsconfig_links, Project, SourceFile};
use crate::Language;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// What module resolution needs of one `package.json`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Manifest {
    name: String,
    /// Repo-relative directory (`""` is the root).
    dir: String,
    exports: Option<Value>,
    module: Option<String>,
    main: Option<String>,
    types: Option<String>,
    /// Bundlers may swap any file through `browser`.
    browser: bool,
}

impl Manifest {
    /// `None` for invalid JSON or a package without a name, which nothing
    /// can import by name. Fields of the wrong type count as absent.
    pub(super) fn parse(text: &str, dir: &str) -> Option<Manifest> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let json: Value = serde_json::from_str(text).ok()?;
        let field = |key: &str| json.get(key).and_then(Value::as_str).map(str::to_string);
        Some(Manifest {
            name: field("name").filter(|n| !n.is_empty())?,
            dir: dir.to_string(),
            exports: json.get("exports").filter(|e| !e.is_null()).cloned(),
            module: field("module"),
            main: field("main"),
            types: field("types"),
            browser: json.get("browser").is_some_and(|b| !b.is_null()),
        })
    }

    /// The paths, relative to the package, that `sub` (`""` for the package
    /// itself) may resolve to under any condition. Empty when unknown.
    fn targets(&self, sub: &str) -> Vec<String> {
        if let Some(exports) = &self.exports {
            return export_targets(exports, sub);
        }
        if !sub.is_empty() {
            return vec![sub.to_string()];
        }
        let mut out: Vec<String> = [&self.module, &self.main, &self.types]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        // `types` alone doesn't name what runs: that is still `index`.
        if self.module.is_none() && self.main.is_none() {
            out.push("index".to_string());
        }
        out
    }

    /// Whether repo-relative `path` is the package's directory or inside it.
    fn contains(&self, path: &str) -> bool {
        self.dir.is_empty()
            || path
                .strip_prefix(&self.dir)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

/// The targets of the `exports` entry for `sub`, whatever their conditions.
fn export_targets(exports: &Value, sub: &str) -> Vec<String> {
    let mut out = Vec::new();
    let subpaths = exports
        .as_object()
        .filter(|map| map.keys().any(|k| k.starts_with('.')));
    let Some(map) = subpaths else {
        // One entry point: a target, a list of them, or conditions.
        if sub.is_empty() {
            leaves(exports, &mut out);
        }
        return out;
    };
    let key = if sub.is_empty() {
        ".".to_string()
    } else {
        format!("./{sub}")
    };
    keyed_targets(map, &key)
}

/// The targets of `key` in the `exports` or `imports` map `map`.
fn keyed_targets(map: &Map<String, Value>, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(entry) = map.get(key) {
        leaves(entry, &mut out);
        return out;
    }
    // The pattern with the longest prefix wins, as in Node.
    let best = map
        .iter()
        .filter_map(|(pattern, entry)| {
            let (prefix, suffix) = pattern.split_once('*')?;
            let star = key.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some(((prefix.len(), pattern.len()), star, entry))
        })
        .max_by_key(|(rank, _, _)| *rank);
    if let Some((_, star, entry)) = best {
        leaves(entry, &mut out);
        for target in &mut out {
            *target = target.replace('*', star);
        }
    }
    out
}

/// Every string in `value`, through arrays and condition objects.
fn leaves(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => items.iter().for_each(|v| leaves(v, out)),
        Value::Object(map) => map.values().for_each(|v| leaves(v, out)),
        _ => {}
    }
}

/// The package name and subpath of a bare specifier; `None` for relative,
/// absolute and `#` specifiers.
fn split_spec(spec: &str) -> Option<(&str, &str)> {
    if spec.is_empty() || spec.starts_with(['/', '#']) || ecma::is_relative(spec) {
        return None;
    }
    let mut slashes = spec.match_indices('/').map(|(i, _)| i);
    let end = if spec.starts_with('@') {
        slashes.next()?;
        slashes.next()
    } else {
        slashes.next()
    };
    Some(match end {
        Some(i) => (&spec[..i], &spec[i + 1..]),
        None => (spec, ""),
    })
}

/// The packages of one repo snapshot, by name.
pub(super) struct Packages {
    root: PathBuf,
    /// Each package with its source files. A name declared twice keeps both.
    by_name: HashMap<String, Vec<(Manifest, Vec<String>)>>,
    /// The files git tracks, listed on first use. `None` outside a git repo.
    tracked: OnceLock<Option<HashSet<String>>>,
    /// Entry files that lead to code the repo doesn't hold
    /// ([`Packages::mark_stubs`]).
    stubs: HashSet<String>,
    aliases: AliasIndex,
}

impl Packages {
    /// `paths` are the repo's indexed files, sorted.
    pub(super) fn new(
        root: &Path,
        manifests: Vec<Manifest>,
        paths: &[(String, Language)],
    ) -> Packages {
        let mut by_name: HashMap<String, Vec<(Manifest, Vec<String>)>> = HashMap::new();
        for m in manifests {
            let prefix = if m.dir.is_empty() {
                String::new()
            } else {
                format!("{}/", m.dir)
            };
            let start = paths.partition_point(|(p, _)| *p < prefix);
            let sources = paths[start..]
                .iter()
                .take_while(|(p, _)| p.starts_with(&prefix))
                .filter(|(p, lang)| ecma::supports(*lang) && !ecma::has_test_marker(p))
                .map(|(p, _)| p.clone())
                .collect();
            by_name
                .entry(m.name.clone())
                .or_default()
                .push((m, sources));
        }
        Packages {
            root: root.to_path_buf(),
            by_name,
            tracked: OnceLock::new(),
            stubs: HashSet::new(),
            aliases: AliasIndex::default(),
        }
    }

    /// Read the aliases that apply to `files`, and find the stubs among the
    /// entry files that their imports name. Call it once, before anything is
    /// resolved.
    pub(super) fn mark_stubs(&mut self, files: &[FileRec], exists: &dyn Fn(&str) -> bool) {
        self.aliases = AliasIndex::load(&self.root, files);
        let specs: BTreeSet<&str> = files
            .iter()
            .filter(|f| ecma::supports(f.lang))
            .flat_map(|f| f.scan.iter().flat_map(|s| &s.imports))
            .filter_map(import_spec)
            .collect();
        let mut entries = BTreeSet::new();
        for (name, sub) in specs.into_iter().filter_map(split_spec) {
            for (manifest, _) in self.by_name.get(name).into_iter().flatten() {
                entries.extend(self.entry_files(manifest, sub, exists).unwrap_or_default());
            }
        }
        let stubs = entries
            .into_iter()
            .filter(|path| {
                files
                    .binary_search_by(|f| f.path.as_str().cmp(path))
                    .is_ok_and(|i| self.is_stub(&files[i], exists))
            })
            .collect();
        self.stubs = stubs;
    }

    /// Whether `f` imports a relative path that is no tracked file, or can't
    /// be scanned, so that what it imports is unknown.
    fn is_stub(&self, f: &FileRec, exists: &dyn Fn(&str) -> bool) -> bool {
        let Some(scan) = &f.scan else { return true };
        let mut specs = scan.imports.iter().filter_map(import_spec);
        specs.any(|spec| {
            ecma::is_relative(spec)
                && !normalize(&join(ecma::parent(&f.path), spec)).is_some_and(|base| {
                    self.is_asset(&base)
                        || candidates(&base)
                            .iter()
                            .any(|c| exists(c) && !self.untracked(c))
                })
        })
    }

    /// Whether `path` is a tracked file that holds no code (`data.json`).
    fn is_asset(&self, path: &str) -> bool {
        Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| !ecma::EXTS.contains(&e))
            && !self.untracked(path)
            && self.root.join(path).is_file()
    }

    /// The files `spec` names as a package of this repo, which wins over a
    /// published one of the same name, whatever the aliases.
    #[cfg(test)]
    fn resolve(&self, spec: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.lookup(spec, exists).0
    }

    /// The files `spec`, written in `from`, names, sorted: as an alias, or as
    /// a package of this repo. For a relative `spec`, only aliases count.
    pub(super) fn resolve_from(
        &self,
        spec: &str,
        from: &str,
        exists: &dyn Fn(&str) -> bool,
    ) -> Vec<String> {
        if let Some(path) = spec.strip_prefix(RESERVED) {
            return vec![path.to_string()];
        }
        self.find(spec, from, exists).files.into_iter().collect()
    }

    /// Everything `spec`, written in `from`, may name.
    fn find(&self, spec: &str, from: &str, exists: &dyn Fn(&str) -> bool) -> Found {
        // `@/icon.svg?react`: how a bundler loads the file.
        let spec = spec.split_once('?').map_or(spec, |(path, _)| path);
        let mut found = Found::default();
        let bare = !spec.is_empty() && !spec.starts_with('/') && !ecma::is_relative(spec);
        if bare {
            // As tsc does: the first target that exists. One that only holds
            // types doesn't tell what runs.
            for target in self.aliases.ts.ts_targets(from, spec) {
                if !in_node_modules(&target) && self.place(&target, exists, &mut found.files) {
                    found.sure = true;
                    break;
                }
            }
        }
        for (dir, scope) in self.aliases.above(from) {
            for (config, alias) in &scope.runner {
                let Some(targets) = alias.apply(spec) else {
                    continue;
                };
                // Every target counts, not just the first that hits.
                let hits = targets.iter().flatten();
                let hits = hits.filter(|t| self.runner_target(t, dir, from, exists, &mut found));
                let hit = hits.count() > 0;
                found.named |= hit;
                if !hit {
                    let computed = targets.is_none().then(|| config.clone());
                    if computed.is_some() || found.broken.is_none() {
                        found.broken = Some(computed);
                    }
                }
            }
        }
        if spec.starts_with('#') {
            self.package_import(spec, from, exists, &mut found);
        } else if bare {
            let (files, whole) = self.lookup(spec, exists);
            found.named |= !files.is_empty();
            found.files.extend(files);
            found.whole |= whole;
        }
        found
    }

    /// Resolve `#x` through the `imports` of the nearest `package.json`.
    fn package_import(
        &self,
        spec: &str,
        from: &str,
        exists: &dyn Fn(&str) -> bool,
        found: &mut Found,
    ) {
        let nearest = self
            .aliases
            .above(from)
            .find_map(|(dir, scope)| Some((dir, scope.package.as_ref()?)));
        let Some((dir, package)) = nearest else {
            return;
        };
        let targets = keyed_targets(&package.imports, spec);
        let mut all = !targets.is_empty();
        for target in &targets {
            // Whatever the condition: which ones hold depends on the runner.
            all &= if ecma::is_relative(target) {
                self.place(&join(dir, target), exists, &mut found.files)
            } else {
                self.package_target(target, from, exists, found)
            };
        }
        found.sure |= all;
    }

    /// Resolve `target`, what an alias of a runner config in `dir` makes of a
    /// specifier in `from`. Whether it names something known.
    fn runner_target(
        &self,
        target: &str,
        dir: &str,
        from: &str,
        exists: &dyn Fn(&str) -> bool,
        found: &mut Found,
    ) -> bool {
        if let Some((_, package)) = target.rsplit_once("node_modules/") {
            self.package_target(package, from, exists, found);
            return true;
        }
        if let Some(path) = target.strip_prefix('/') {
            return self.place(&join(dir, path), exists, &mut found.files);
        }
        // `./src` is taken as written, so relative to the importer; most
        // who write it mean the config's directory.
        let by_importer = ecma::is_relative(target)
            && self.place(&join(ecma::parent(from), target), exists, &mut found.files);
        by_importer
            || self.place(&join(dir, target), exists, &mut found.files)
            || self.package_target(target, from, exists, found)
    }

    /// Resolve the package name `target` of an alias, once: never through
    /// another alias. Whether it names a known package.
    fn package_target(
        &self,
        target: &str,
        from: &str,
        exists: &dyn Fn(&str) -> bool,
        found: &mut Found,
    ) -> bool {
        let (files, whole) = self.lookup(target, exists);
        let known = !files.is_empty() || is_builtin(target) || self.aliases.declares(from, target);
        found.files.extend(files);
        found.whole |= whole;
        known
    }

    /// Add the file that module path `base` stands for to `files`. Whether
    /// that is all there is to know: `false` for a path that names nothing
    /// the map has, build output git doesn't track, or only types.
    fn place(
        &self,
        base: &str,
        exists: &dyn Fn(&str) -> bool,
        files: &mut BTreeSet<String>,
    ) -> bool {
        let Some(base) = normalize(base) else {
            return false;
        };
        let hits: Vec<String> = candidates(&base)
            .into_iter()
            .filter(|c| exists(c))
            .collect();
        let tracked = hits.iter().find(|c| !self.untracked(c));
        let sure = tracked.is_some_and(|c| !types_only(c));
        match tracked.or(hits.first()) {
            Some(file) => {
                files.insert(file.clone());
                sure
            }
            None => self.is_asset(&base),
        }
    }

    /// Why nobody can tell what `spec`, written in `from` and resolved as
    /// `found`, names; `None` if that is known, or nothing in this repo.
    ///
    /// A bare specifier is unknown unless it resolves, is a runtime built-in,
    /// or is a declared dependency of a `package.json` at or above the file.
    /// Any specifier is if a runner alias matches it and leads nowhere we
    /// know. Without a `package.json` nothing is declared, so only what looks
    /// like an alias counts, or anything if a config can't be read.
    fn unknown(&self, spec: &str, from: &str, found: &Found) -> Option<String> {
        if found.sure {
            return None;
        }
        let reason = |config: Option<&String>| {
            Some(match config {
                Some(config) => format!("{UNRESOLVED}\"{spec}\" (can't read {config})"),
                None => format!("{UNRESOLVED}\"{spec}\""),
            })
        };
        let unread = || {
            self.aliases
                .above(from)
                .find_map(|(_, scope)| scope.unreadable.first())
        };
        let relative = ecma::is_relative(spec);
        match &found.broken {
            Some(Some(config)) => return reason(Some(config)),
            // A relative path names its file, whatever a mapper adds.
            Some(None) if !relative => return reason(unread()),
            _ => {}
        }
        let bare = !spec.is_empty() && !spec.starts_with('/') && !relative;
        let url = ["http:", "https:", "data:"]
            .iter()
            .any(|p| spec.starts_with(p));
        if found.named || !bare || url || is_builtin(spec) {
            return None;
        }
        if self.aliases.declares(from, spec) {
            return None;
        }
        let packaged = self
            .aliases
            .above(from)
            .any(|(_, scope)| scope.package.is_some());
        let alias_like = spec.starts_with(['#', '~', '$']) || spec.starts_with("@/");
        let config = unread();
        (packaged || alias_like || config.is_some())
            .then(|| reason(config))
            .flatten()
    }

    /// The files `spec` names as a package of this repo, and whether they are
    /// those of a whole package because its entry is unknown.
    fn lookup(&self, spec: &str, exists: &dyn Fn(&str) -> bool) -> (Vec<String>, bool) {
        let Some((name, sub)) = split_spec(spec) else {
            return (Vec::new(), false);
        };
        let mut out = BTreeSet::new();
        let mut whole = false;
        for (manifest, sources) in self.by_name.get(name).into_iter().flatten() {
            match self.entry_files(manifest, sub, exists) {
                Some(files) => out.extend(files),
                None => {
                    whole = true;
                    out.extend(sources.iter().cloned());
                }
            }
        }
        (out.into_iter().collect(), whole)
    }

    /// The source files behind `sub` of `manifest`'s package; `None` unless
    /// every target is one, none is a stub, and some target holds code, not
    /// only types.
    fn entry_files(
        &self,
        manifest: &Manifest,
        sub: &str,
        exists: &dyn Fn(&str) -> bool,
    ) -> Option<Vec<String>> {
        let sub = sub.trim_end_matches('/');
        if manifest.exports.is_none() {
            // `sub/package.json` may name another entry than `sub/index`.
            let nested = || normalize(&join(&manifest.dir, &format!("{sub}/package.json")));
            if manifest.browser
                || !sub.is_empty() && nested().is_some_and(|p| self.root.join(p).is_file())
            {
                return None;
            }
        }
        let mut files = Vec::new();
        for target in manifest.targets(sub) {
            let base = normalize(&join(&manifest.dir, &target))?;
            let before = files.len();
            files.extend(
                candidates(&base)
                    .into_iter()
                    .filter(|c| manifest.contains(c) && exists(c) && !self.untracked(c)),
            );
            if files.len() == before {
                return None;
            }
        }
        let trusted =
            !files.iter().all(|f| types_only(f)) && !files.iter().any(|f| self.stubs.contains(f));
        trusted.then_some(files)
    }

    /// Whether `path` is in a git repo that doesn't track it: maybe build
    /// output (`lib/index.js`) that its source no longer matches.
    fn untracked(&self, path: &str) -> bool {
        self.tracked
            .get_or_init(|| tracked_files(&self.root))
            .as_ref()
            .is_some_and(|files| !files.contains(path))
    }
}

/// The files git tracks under `root`; `None` outside a git repo. Empty if git
/// can't tell, so that no entry is trusted.
fn tracked_files(root: &Path) -> Option<HashSet<String>> {
    let mut cmd = Command::new("git");
    cmd.args(["ls-files", "-z", "--cached"]).current_dir(root);
    // A git hook sets these, maybe for another repo or index.
    for var in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(var);
    }
    let Some(out) = cmd.output().ok().filter(|out| out.status.success()) else {
        return crate::stats::find_git_common_dir(root, None, None).map(|_| HashSet::new());
    };
    Some(
        String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// The module specifier of `import`, if it has one.
fn import_spec(import: &Import) -> Option<&str> {
    match import {
        Import::Named { spec, .. }
        | Import::Namespace { spec, .. }
        | Import::Star { spec }
        | Import::Opaque { spec }
        | Import::SideEffect { spec }
        | Import::ReExport { spec, .. }
        | Import::ReExportAll { spec } => Some(spec),
        Import::Alias { .. } | Import::ModPath { .. } => None,
    }
}

/// What [`Packages::find`] made of a specifier.
#[derive(Default)]
struct Found {
    files: BTreeSet<String>,
    /// The files are those of a whole package, whose entry is unknown.
    whole: bool,
    /// tsconfig or `imports` says what it is.
    sure: bool,
    /// A runner alias or the name of a package of this repo does.
    named: bool,
    /// A runner alias matches but leads nowhere we know: the config that
    /// computes the target, or `None` if the target is literal.
    broken: Option<Option<String>>,
}

fn types_only(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|e| path.ends_with(e))
}

fn in_node_modules(path: &str) -> bool {
    path.split('/').any(|part| part == "node_modules")
}

/// Node's built-in modules that need no `node:`, with the subpaths it has: any
/// other path under such a name (`util/x`) is not Node's. Sorted.
const BUILTINS: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// Whether the runtime provides `spec` (`fs`, `fs/promises`, `node:test`).
fn is_builtin(spec: &str) -> bool {
    spec.starts_with("node:") || spec.starts_with("bun:") || BUILTINS.binary_search(&spec).is_ok()
}

/// The aliases and dependencies that the configs of one directory set.
#[derive(Default)]
struct Scope {
    /// Aliases of Vite, Vitest and Jest configs, each with its config's path.
    runner: Vec<(String, Alias)>,
    /// Configs that may set aliases we can't read.
    unreadable: Vec<String>,
    package: Option<Dependencies>,
}

/// What resolving an import *from* a package needs of its `package.json`.
#[derive(Default)]
struct Dependencies {
    imports: Map<String, Value>,
    /// The names in all its dependency lists.
    names: HashSet<String>,
}

impl Dependencies {
    /// Malformed JSON declares nothing.
    fn parse(text: &str) -> Dependencies {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let Ok(Value::Object(mut json)) = serde_json::from_str(text) else {
            return Dependencies::default();
        };
        let mut object = |key: &str| match json.remove(key) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let lists = [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ];
        Dependencies {
            names: lists
                .into_iter()
                .flat_map(&mut object)
                .map(|e| e.0)
                .collect(),
            imports: object("imports"),
        }
    }

    /// Whether package `name` is declared, or its types are.
    fn declares(&self, name: &str) -> bool {
        // `@types/x` is for `x`, `@types/a__b` for `@a/b`.
        let types = match name.strip_prefix('@') {
            Some(scoped) => format!("@types/{}", scoped.replacen('/', "__", 1)),
            None => format!("@types/{name}"),
        };
        self.names.contains(name)
            || self.names.contains(&types)
            || name == "@jest/globals" && self.names.contains("jest")
    }
}

/// Every alias that applies to the repo's JavaScript and TypeScript files.
#[derive(Default)]
struct AliasIndex {
    /// By directory (`""` is the root); only those that set something.
    scopes: HashMap<String, Scope>,
    ts: Project,
}

/// How many configs that a tsconfig names by `extends` or `references` are
/// read at most.
const MAX_LINKED: usize = 256;

impl AliasIndex {
    /// Read the configs at or above each JavaScript and TypeScript file.
    fn load(root: &Path, files: &[FileRec]) -> AliasIndex {
        let mut dirs: BTreeSet<&str> = BTreeSet::new();
        let mut configs: Vec<&str> = Vec::new();
        for f in files.iter().filter(|f| ecma::supports(f.lang)) {
            let mut dir = ecma::parent(&f.path);
            while dirs.insert(dir) && !dir.is_empty() {
                dir = ecma::parent(dir);
            }
            if is_runner_config(&f.path) {
                configs.push(&f.path);
            }
        }
        let mut index = AliasIndex::default();
        let mut tsconfigs: BTreeMap<String, String> = BTreeMap::new();
        for dir in dirs {
            let read = |name: &str| {
                let path = join(dir, name);
                read_small_file(&root.join(&path)).map(|text| (path, text))
            };
            tsconfigs.extend(
                ["tsconfig.json", "jsconfig.json"]
                    .into_iter()
                    .filter_map(read),
            );
            if let Some((path, text)) = read("package.json") {
                index.scope(dir).package = Some(Dependencies::parse(&text));
                index.add_runner(&path, &text);
            }
            for name in ["jest.config.json", "vitest.workspace.json"] {
                if let Some((path, text)) = read(name) {
                    index.add_runner(&path, &text);
                }
            }
        }
        for path in configs {
            match read_small_file(&root.join(path)) {
                Some(text) => index.add_runner(path, &text),
                None => index.unreadable(path),
            }
        }
        index.load_tsconfigs(root, tsconfigs);
        index
    }

    fn scope(&mut self, dir: &str) -> &mut Scope {
        self.scopes.entry(dir.to_string()).or_default()
    }

    fn unreadable(&mut self, config: &str) {
        let scope = self.scope(ecma::parent(config));
        scope.unreadable.push(config.to_string());
    }

    fn add_runner(&mut self, path: &str, text: &str) {
        let name = path.rsplit('/').next().unwrap_or(path);
        let aliases = ecma_config::aliases(name, text);
        if aliases.unreadable {
            self.unreadable(path);
        }
        if !aliases.entries.is_empty() {
            let entries = aliases.entries.into_iter();
            self.scope(ecma::parent(path))
                .runner
                .extend(entries.map(|alias| (path.to_string(), alias)));
        }
    }

    /// Load the configs `texts` (by path), and those they link to.
    fn load_tsconfigs(&mut self, root: &Path, mut texts: BTreeMap<String, String>) {
        let own: Vec<String> = texts.keys().cloned().collect();
        let mut broken: BTreeSet<String> = BTreeSet::new();
        // Each config with the one of `own` that led to it.
        let mut queue: Vec<(String, String)> = own.iter().map(|p| (p.clone(), p.clone())).collect();
        let mut linked = 0;
        while let Some((path, origin)) = queue.pop() {
            let links = texts.get(&path).map(|text| tsconfig_links(&path, text));
            for names in links.into_iter().flatten() {
                // The first that exists, loaded before or not.
                let hit = names.iter().find_map(|name| {
                    if texts.contains_key(name) {
                        return Some(None);
                    }
                    let text = (linked < MAX_LINKED).then(|| read_small_file(&root.join(name)));
                    Some(Some((name.clone(), text.flatten()?)))
                });
                match hit {
                    Some(Some((name, text))) => {
                        linked += 1;
                        texts.insert(name.clone(), text);
                        queue.push((name, origin.clone()));
                    }
                    Some(None) => {}
                    None => {
                        broken.insert(origin.clone());
                    }
                }
            }
        }
        let files: Vec<SourceFile> = texts
            .iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect();
        self.ts = Project::from_files(&files);
        broken.extend(own.into_iter().filter(|path| !self.ts.has_tsconfig(path)));
        for path in broken {
            self.unreadable(&path);
        }
    }

    /// The directories at or above `file` that set something, nearest first.
    fn above<'a>(&'a self, file: &'a str) -> impl Iterator<Item = (&'a str, &'a Scope)> + 'a {
        let mut next = Some(ecma::parent(file));
        std::iter::from_fn(move || {
            let dir = next?;
            next = (!dir.is_empty()).then(|| ecma::parent(dir));
            Some(dir)
        })
        .filter_map(|dir| Some((dir, self.scopes.get(dir)?)))
    }

    /// Whether a `package.json` at or above `file` declares the package that
    /// `spec` names.
    fn declares(&self, file: &str, spec: &str) -> bool {
        split_spec(spec).is_some_and(|(name, _)| {
            self.above(file)
                .filter_map(|(_, scope)| scope.package.as_ref())
                .any(|package| package.declares(name))
        })
    }
}

/// Whether `path` is a JavaScript or TypeScript config of Vite, Vitest
/// (`vitest.unit.config.ts` too) or Jest.
fn is_runner_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ["vite.", "vitest.", "jest."]
        .iter()
        .any(|p| name.starts_with(p))
        && (name.contains(".config.") || name.contains(".workspace."))
}

/// Make each file depend as a whole on a package it imports, in any form,
/// when the package's entry is unknown; and on one it binds as a namespace
/// (`import * as s`, `require`) or passes on with `export *`, when the
/// specifier stands for several files. The graph stops at the first
/// file with a symbol of the imported name, and among several that may be an
/// internal one, not the export. Then add the safety net for the imports
/// nobody can resolve ([`add_net`]).
pub(super) fn widen(files: &mut Vec<FileRec>, repo: &Repo) {
    let exists = |c: &str| repo.has_file(c);
    // Each file with the reasons its unknown imports give.
    let mut unknown: Vec<(usize, BTreeSet<String>)> = Vec::new();
    for (i, f) in files.iter_mut().enumerate() {
        if !ecma::supports(f.lang) {
            continue;
        }
        let Some(scan) = &mut f.scan else {
            // An unscanned file's imports are guessed, and as unknown.
            let mut reasons = BTreeSet::new();
            for spec in f.guess.iter().flat_map(|g| &g.imports) {
                let found = repo.ecma_packages.find(spec, &f.path, &exists);
                reasons.extend(repo.ecma_packages.unknown(spec, &f.path, &found));
            }
            if !reasons.is_empty() {
                unknown.push((i, reasons));
            }
            continue;
        };
        // A file imports many names from one module: look it up once.
        let mut seen: HashMap<&str, (usize, bool)> = HashMap::new();
        let mut specs: BTreeSet<String> = BTreeSet::new();
        let mut reasons = BTreeSet::new();
        for import in &scan.imports {
            let Some(spec) = import_spec(import) else {
                continue;
            };
            let (count, whole) = *seen.entry(spec).or_insert_with(|| {
                let mut found = repo.ecma_packages.find(spec, &f.path, &exists);
                reasons.extend(repo.ecma_packages.unknown(spec, &f.path, &found));
                if ecma::is_relative(spec) {
                    let own = ecma::resolve_relative(spec, &f.path, exists);
                    found.files.extend(own);
                }
                (found.files.len(), found.whole)
            });
            let all = matches!(
                import,
                Import::Namespace { .. } | Import::ReExportAll { .. }
            );
            if whole || all && count > 1 {
                specs.insert(spec.to_string());
            }
        }
        scan.imports
            .extend(specs.into_iter().map(|spec| Import::Opaque { spec }));
        if !reasons.is_empty() {
            unknown.push((i, reasons));
        }
    }
    if !unknown.is_empty() {
        add_net(files, repo, &unknown);
    }
}

/// Marks a specifier made here: the rest is the path it names.
const RESERVED: char = '\0';
/// The path of the synthetic file that depends on all code some test reaches.
const NET: &str = "unresolved imports";
/// The paths of the synthetic files that stand for one unknown import each
/// start with this.
const UNRESOLVED: &str = "unresolved import ";

/// Whether `path` is that of a synthetic file of [`add_net`].
pub(super) fn is_net(path: &str) -> bool {
    path == NET
        || path
            .strip_prefix(UNRESOLVED)
            .is_some_and(|rest| rest.starts_with('"'))
}

/// Link each file of `unknown` (index, reasons) to all code some test
/// reaches, so that a test reaching the import is selected whenever any test
/// is. Code no test reaches gets no link: a change to it must still select
/// nothing, which makes `yonk verify` run every test, not just these. (One
/// exception: a class member that one test names while only another reaches
/// its class counts as reached, since the net joins the two.)
///
/// The links go through synthetic files, one per reason, whose paths are what
/// `yonk verify --why` prints.
fn add_net(files: &mut Vec<FileRec>, repo: &Repo, unknown: &[(usize, BTreeSet<String>)]) {
    let graph = Graph::build(files, repo);
    let live = live_nodes(files, &graph);
    let is_live = |node: u32| live[node as usize];
    let reached: Vec<_> = unknown
        .iter()
        .filter(|(i, _)| is_live(graph.module(*i as u32)))
        .collect();
    if reached.is_empty() {
        return;
    }
    let reserved = |path: &str| format!("{RESERVED}{path}");
    let link = |path: &str| Import::Opaque {
        spec: reserved(path),
    };
    let mut all = FileScan::default();
    for (i, f) in files.iter().enumerate() {
        let file = i as u32;
        // A file used as a whole, or one we can't look into.
        if is_live(graph.names(file)) || f.scan.is_none() && is_live(graph.module(file)) {
            all.imports.push(link(&f.path));
            continue;
        }
        if is_live(graph.module(file)) {
            all.imports.push(Import::SideEffect {
                spec: reserved(&f.path),
            });
        }
        for symbol in f.scan.iter().flat_map(|scan| &scan.symbols) {
            if graph.node(file, &symbol.name).is_some_and(is_live) {
                // No code can spell this local name.
                let local = format!("{RESERVED}{}", all.module_refs.len());
                all.module_refs.push(local.clone());
                all.imports.push(Import::Named {
                    local,
                    spec: reserved(&f.path),
                    name: symbol.name.clone(),
                });
            }
        }
    }
    // The graph expects references sorted.
    all.module_refs.sort_unstable();
    let mut made: BTreeMap<&str, FileScan> = BTreeMap::from([(NET, all)]);
    for (i, reasons) in reached {
        for reason in reasons {
            made.entry(reason).or_insert_with(|| FileScan {
                imports: vec![link(NET)],
                ..FileScan::default()
            });
            let file = &mut files[*i];
            if let Some(scan) = &mut file.scan {
                scan.imports.push(link(reason));
            } else if let Some(guess) = &mut file.guess {
                guess.specs.insert(reserved(reason));
            }
        }
    }
    files.extend(made.into_iter().map(|(path, scan)| FileRec {
        path: path.to_string(),
        lang: Language::JavaScript,
        scan: Some(scan),
        guess: None,
        test: None,
        net: true,
    }));
    files.sort_by(|a, b| a.path.cmp(&b.path));
}

/// The graph nodes that some test of `files` reaches.
fn live_nodes(files: &[FileRec], graph: &Graph) -> Vec<bool> {
    let tests: Vec<u32> = (0..files.len())
        .filter(|&i| files[i].test.is_some())
        .map(|i| i as u32)
        .collect();
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8)
        .min(tests.len() / 16 + 1);
    let merge = |mut all: Vec<bool>, some: Vec<bool>| {
        all.iter_mut().zip(some).for_each(|(a, s)| *a |= s);
        all
    };
    let none = || vec![false; graph.len()];
    // One walk per test: what a mention of a class member reaches depends on
    // the classes that very test reaches (`Graph::closure`).
    let walk = |tests: &[u32]| {
        let reached = tests.iter().map(|&t| graph.closure(t, |_| false).0);
        reached.fold(none(), merge)
    };
    std::thread::scope(|scope| {
        let walk = &walk;
        let handles: Vec<_> = tests
            .chunks(tests.len().div_ceil(threads).max(1))
            .map(|part| scope.spawn(move || walk(part)))
            .collect();
        handles
            .into_iter()
            // A thread that died says nothing: take all as reached.
            .map(|handle| handle.join().unwrap_or_else(|_| vec![true; graph.len()]))
            .fold(none(), merge)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{ChangedEntity, TestMap};
    use super::*;
    use crate::test_support::{manifest_dir, TempDir};

    type Files<'a> = &'a [(&'a str, &'a str)];

    fn write(root: &Path, files: Files) {
        for (path, text) in files {
            let full = root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
    }

    fn repo(tag: &str, files: Files) -> TempDir {
        let dir = TempDir::new(tag);
        write(&dir, files);
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = Command::new("git");
        for var in [
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
        ] {
            cmd.env_remove(var);
        }
        let status = cmd.args(args).current_dir(dir).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn build(root: &Path) -> TestMap {
        TestMap::build(root, None).unwrap()
    }

    fn affected(map: &TestMap, change: ChangedEntity) -> Vec<String> {
        let sel = map.affected(&[change]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        sel.tests.into_iter().map(|t| t.path).collect()
    }

    fn resolve(map: &TestMap, spec: &str) -> Vec<String> {
        let exists = |c: &str| map.index.contains_key(c);
        map.ecma_packages.resolve(spec, &exists)
    }

    #[test]
    fn fixture_selects_the_tests_of_both_packages() {
        let map = build(&manifest_dir().join("src/verify/fixtures/ts-workspace"));
        for (file, entity, want) in [
            (
                "packages/shared/src/add.ts",
                "add",
                [
                    "packages/app/src/total.test.ts",
                    "packages/shared/src/add.test.ts",
                ],
            ),
            (
                "packages/shared/src/shout.ts",
                "shout",
                [
                    "packages/app/src/banner.test.ts",
                    "packages/shared/src/shout.test.ts",
                ],
            ),
        ] {
            let tests = affected(&map, ChangedEntity::entity(file, entity));
            assert_eq!(tests, want);
            assert!(!tests.contains(&"packages/app/src/plain.test.ts".to_string()));
        }
    }

    /// `@acme/lib` with manifest fields `fields`, imported as `spec` by the
    /// tested `packages/app`. Names the files of `@acme/lib` that `spec`
    /// resolves to, and checks that a change to `add` selects the app's test.
    fn lib_files(fields: &str, spec: &str) -> Vec<String> {
        let manifest = format!("{{\"name\": \"@acme/lib\"{fields}}}");
        let test = format!(
            "import {{ add }} from \"{spec}\";\ntest(\"t\", () => {{ expect(add(1)).toBe(2); }});\n"
        );
        let dir = repo(
            "ws-table",
            &[
                ("packages/lib/package.json", manifest.as_str()),
                (
                    "packages/lib/src/index.ts",
                    "export { add } from \"./math/add\";\n",
                ),
                (
                    "packages/lib/src/math/add.ts",
                    "export function add(a: number) { return a + 1; }\n",
                ),
                ("packages/lib/src/node.ts", "export * from \"./index\";\n"),
                ("packages/lib/src/types.d.ts", "export {};\n"),
                ("packages/lib/src/add.test.ts", "test(\"x\", () => {});\n"),
                ("packages/library/src/other.ts", "export const o = 1;\n"),
                ("packages/app/package.json", "{\"name\": \"@acme/app\"}"),
                ("packages/app/a.test.ts", test.as_str()),
                ("packages/app/b.test.ts", "test(\"b\", () => {});\n"),
            ],
        );
        let map = build(&dir);
        let change = ChangedEntity::entity("packages/lib/src/math/add.ts", "add");
        assert_eq!(
            affected(&map, change),
            ["packages/app/a.test.ts"],
            "{fields} {spec}"
        );
        resolve(&map, spec)
            .into_iter()
            .map(|f| f.strip_prefix("packages/lib/").unwrap().to_string())
            .collect()
    }

    /// Every source file of `lib_files`' package.
    const ALL: &[&str] = &[
        "src/index.ts",
        "src/math/add.ts",
        "src/node.ts",
        "src/types.d.ts",
    ];

    #[test]
    fn entry_points() {
        const INDEX: &[&str] = &["src/index.ts"];
        const ADD: &[&str] = &["src/math/add.ts"];
        let cases: &[(&str, &str, &[&str])] = &[
            // `exports`: a string, conditions, a list.
            (r#", "exports": "./src/index.ts""#, "@acme/lib", INDEX),
            (r#", "exports": "./src/index.js""#, "@acme/lib", INDEX),
            (r#", "exports": ["./src/index.ts"]"#, "@acme/lib", INDEX),
            (
                r#", "exports": {"node": {"import": "./src/node.ts"}, "default": "./src/index.ts"}"#,
                "@acme/lib",
                &["src/index.ts", "src/node.ts"],
            ),
            // Subpaths and patterns; the longest prefix wins.
            (
                r#", "exports": {".": "./src/index.ts", "./add": "./src/math/add.ts"}"#,
                "@acme/lib/add",
                ADD,
            ),
            (
                r#", "exports": {"./*": "./src/*.ts", "./math/*": "./src/math/*.ts"}"#,
                "@acme/lib/math/add",
                ADD,
            ),
            (
                r#", "exports": {"./*.js": "./src/math/*.ts"}"#,
                "@acme/lib/add.js",
                ADD,
            ),
            // No `exports`.
            (r#", "main": "src/index.ts""#, "@acme/lib", INDEX),
            (r#", "main": "./src""#, "@acme/lib/", INDEX),
            (
                r#", "main": "src/index", "module": "src/node.ts", "types": "src/types.d.ts""#,
                "@acme/lib",
                &["src/index.ts", "src/node.ts", "src/types.d.ts"],
            ),
            ("", "@acme/lib/src/math/add", ADD),
            // No tracked source file with code: the whole package.
            (r#", "exports": "./dist/index.js""#, "@acme/lib", ALL),
            (
                r#", "exports": {"types": "./src/index.ts", "default": "./dist/index.js"}"#,
                "@acme/lib",
                ALL,
            ),
            (r#", "main": "dist/index.js""#, "@acme/lib", ALL),
            (r#", "types": "src/index.ts""#, "@acme/lib", ALL),
            (r#", "main": "src/types.d.ts""#, "@acme/lib", ALL),
            ("", "@acme/lib", ALL),
            ("", "@acme/lib/dist/add", ALL),
            // Malformed or closed `exports`.
            (r#", "exports": null"#, "@acme/lib", ALL),
            (r#", "exports": {}"#, "@acme/lib", ALL),
            (r#", "exports": 3"#, "@acme/lib", ALL),
            (r#", "exports": {".": null}"#, "@acme/lib", ALL),
            (r#", "exports": "./src/index.ts""#, "@acme/lib/no", ALL),
            (r#", "exports": {"./a*z": "./src/*"}"#, "@acme/lib/a", ALL),
            (
                r#", "exports": "../library/src/other.ts""#,
                "@acme/lib",
                ALL,
            ),
            (r#", "exports": "../../../../x""#, "@acme/lib", ALL),
            (r#", "main": ["x"], "module": 1"#, "@acme/lib", ALL),
            // `browser` may swap any file, unless `exports` decides.
            (
                r#", "main": "src/index.ts", "browser": {"./src/index.ts": "./b.js"}"#,
                "@acme/lib",
                ALL,
            ),
            (
                r#", "exports": "./src/index.ts", "browser": "./b.js""#,
                "@acme/lib",
                INDEX,
            ),
        ];
        for (fields, spec, want) in cases {
            assert_eq!(lib_files(fields, spec), *want, "{fields} {spec}");
        }
    }

    #[test]
    fn other_specifiers_name_no_package() {
        let dir = repo(
            "ws-specs",
            &[
                ("package.json", "{\"name\": \"root\"}"),
                ("index.ts", "export const r = 1;\n"),
                ("bad/package.json", "{\"name\": "),
                ("anon/package.json", "{\"name\": \"\"}"),
                ("num/package.json", "{\"name\": 1}"),
                ("bom/package.json", "\u{feff}{\"name\": \"bom\"}"),
                ("bom/index.ts", "export const b = 1;\n"),
                // One name, two packages: both.
                ("d1/package.json", "{\"name\": \"@acme/dup\"}"),
                ("d1/index.ts", "export const d = 1;\n"),
                ("d2/package.json", "{\"name\": \"@acme/dup\"}"),
                ("d2/index.ts", "export const d = 2;\n"),
            ],
        );
        let map = build(&dir);
        for spec in [
            "",
            "@",
            "@acme",
            "@acme/",
            "@acme/none",
            "react",
            "node:fs",
            "/root",
            "#root",
            ".",
            "..",
            "./root",
            "../root",
        ] {
            assert!(resolve(&map, spec).is_empty(), "{spec:?}");
        }
        assert_eq!(resolve(&map, "root"), ["index.ts"]);
        assert_eq!(resolve(&map, "bom"), ["bom/index.ts"]);
        assert_eq!(resolve(&map, "@acme/dup"), ["d1/index.ts", "d2/index.ts"]);
    }

    #[test]
    fn a_chain_of_three_packages_is_followed() {
        // The middle package is resolved exactly, then as a whole.
        for exports in ["./src/index.ts", "./dist/index.js"] {
            let b = format!("{{\"name\": \"@acme/b\", \"exports\": \"{exports}\"}}");
            let dir = repo(
                "ws-chain",
                &[
                    ("a/package.json", "{\"name\": \"a\", \"main\": \"a.ts\"}"),
                    ("a/a.ts", "export function one() { return 1; }\nexport function two() { return 2; }\n"),
                    ("b/package.json", b.as_str()),
                    ("b/src/index.ts", "export * from \"./b\";\nexport { two } from \"a\";\n"),
                    ("b/src/b.ts", "import { one } from \"a\";\nexport function inc(n: number) { return n + one(); }\n"),
                    ("c/package.json", "{\"name\": \"c\"}"),
                    ("c/inc.test.ts", "import { inc } from \"@acme/b\";\ntest(\"i\", () => { inc(1); });\n"),
                    ("c/two.test.ts", "import { two } from \"@acme/b\";\ntest(\"t\", () => { two(); });\n"),
                    ("c/none.test.ts", "test(\"n\", () => {});\n"),
                ],
            );
            let map = build(&dir);
            let one = affected(&map, ChangedEntity::entity("a/a.ts", "one"));
            let two = affected(&map, ChangedEntity::entity("a/a.ts", "two"));
            assert!(one.contains(&"c/inc.test.ts".to_string()), "{one:?}");
            assert!(two.contains(&"c/two.test.ts".to_string()), "{two:?}");
            assert!(!one.contains(&"c/none.test.ts".to_string()), "{one:?}");
            if exports.starts_with("./src") {
                assert_eq!((one.len(), two.len()), (1, 1), "{one:?} {two:?}");
            }
        }
    }

    #[test]
    fn untracked_build_output_is_not_trusted() {
        let dir = repo(
            "ws-ignored",
            &[
                (".gitignore", "lib/\n"),
                (
                    "p/package.json",
                    "{\"name\": \"p\", \"main\": \"lib/index.js\"}",
                ),
                (
                    "p/lib/index.js",
                    "exports.f = function f() { return 1; };\n",
                ),
                ("p/src/index.ts", "export function f() { return 1; }\n"),
                (
                    "app/f.test.ts",
                    "import { f } from \"p\";\ntest(\"f\", () => { f(); });\n",
                ),
            ],
        );
        git(&dir, &["init", "-q"]);
        let whole = ["p/lib/index.js", "p/src/index.ts"];
        let change = || ChangedEntity::entity("p/src/index.ts", "f");
        assert_eq!(affected(&build(&dir), change()), ["app/f.test.ts"]);
        assert_eq!(resolve(&build(&dir), "p"), whole);
        // Not ignored, but still untracked.
        std::fs::remove_file(dir.join(".gitignore")).unwrap();
        assert_eq!(affected(&build(&dir), change()), ["app/f.test.ts"]);
        assert_eq!(resolve(&build(&dir), "p"), whole);
        // Tracked: it is the source.
        git(&dir, &["add", "p/lib"]);
        assert_eq!(resolve(&build(&dir), "p"), ["p/lib/index.js"]);
        // A repo git can't read: nothing is trusted.
        std::fs::write(dir.join(".git/config"), "[broken").unwrap();
        assert_eq!(resolve(&build(&dir), "p"), whole);
    }

    #[test]
    fn a_stub_entry_stands_for_the_whole_package() {
        let test = "import { add } from \"s\";\ntest(\"t\", () => { add(); });\n";
        let files = |entry| {
            [
                ("s/package.json", "{\"name\": \"s\"}"),
                ("s/index.js", entry),
                ("s/data.json", "{}"),
                ("s/src/add.ts", "export function add() { return 1; }\n"),
                ("app/t.test.ts", test),
                ("app/none.test.ts", "test(\"n\", () => {});\n"),
            ]
        };
        let whole: &[&str] = &["s/index.js", "s/src/add.ts"];
        let exact: &[&str] = &["s/index.js"];
        let cases = [
            ("module.exports = require(\"./dist/index.js\");\n", whole),
            ("export * from \"./dist/index.js\";\n", whole),
            ("export { add } from \"./dist\";\n", whole),
            // Outside the repo.
            ("export { add } from \"../../../x\";\n", whole),
            ("import \"./gone.json\";\n", whole),
            (
                "import d from \"./data.json\";\nexport { add } from \"./src/add\";\n",
                exact,
            ),
        ];
        for (entry, want) in cases {
            let dir = repo("ws-stub", &files(entry));
            for in_git in [false, true] {
                if in_git {
                    git(&dir, &["init", "-q"]);
                    git(&dir, &["add", "."]);
                    // Built, but not tracked.
                    write(&dir, &[("s/dist/index.js", "exports.add = () => 1;\n")]);
                }
                let map = build(&dir);
                assert_eq!(resolve(&map, "s"), want, "{entry} {in_git}");
                let change = ChangedEntity::entity("s/src/add.ts", "add");
                assert_eq!(affected(&map, change), ["app/t.test.ts"], "{entry}");
            }
        }
    }

    #[test]
    fn a_nested_manifest_makes_a_subpath_unknown() {
        let dir = repo(
            "ws-nested",
            &[
                ("s/package.json", "{\"name\": \"s\"}"),
                ("s/sub/package.json", "{\"main\": \"../dist/sub.js\"}"),
                ("s/sub/index.ts", "export const old = 1;\n"),
                ("s/src/sub.ts", "export function f() { return 1; }\n"),
                (
                    "app/t.test.ts",
                    "import { f } from \"s/sub\";\ntest(\"t\", () => { f(); });\n",
                ),
            ],
        );
        let change = ChangedEntity::entity("s/src/sub.ts", "f");
        assert_eq!(affected(&build(&dir), change), ["app/t.test.ts"]);
    }

    #[test]
    fn an_outside_package_changes_nothing() {
        let root = manifest_dir().join("src/verify/fixtures/ts-workspace/packages");
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let paths = [
            "shared/package.json",
            "shared/src/index.ts",
            "shared/src/add.ts",
            "shared/src/shout.ts",
            "app/src/total.ts",
            "app/src/total.test.ts",
            "app/src/banner.ts",
            "app/src/banner.test.ts",
        ];
        let texts: Vec<String> = paths.iter().map(|p| read(p)).collect();
        let mut files: Vec<(&str, &str)> = paths
            .iter()
            .copied()
            .zip(texts.iter().map(String::as_str))
            .collect();
        files.push((
            "package.json",
            "{\"dependencies\": {\"react\": \"1\", \"@other/y\": \"1\", \"z\": \"1\"}, \"devDependencies\": {\"vitest\": \"1\"}}",
        ));
        let dir = repo("ws-outside", &files);
        let before = build(&dir);
        let import = format!(
            "import x from \"react\";\nimport * as y from \"@other/y\";\nexport * from \"z/sub\";\n{}",
            read("app/src/total.ts")
        );
        write(&dir, &[("app/src/total.ts", &import)]);
        let after = build(&dir);
        for path in paths.iter().filter(|p| p.ends_with(".ts")) {
            let change = || ChangedEntity::file(*path);
            assert_eq!(
                affected(&before, change()),
                affected(&after, change()),
                "{path}"
            );
        }
    }

    #[test]
    fn a_deleted_function_reaches_users_of_a_star_reexport() {
        for exports in ["./src/index.ts", "./dist/index.js"] {
            let manifest = format!("{{\"name\": \"s\", \"exports\": \"{exports}\"}}");
            let dir = repo(
                "ws-deleted",
                &[
                    ("s/package.json", manifest.as_str()),
                    ("s/src/index.ts", "export function kept() { return 1; }\n"),
                    ("app/all.ts", "export * from \"s\";\n"),
                    ("app/keys.test.ts", "import * as ns from \"./all\";\ntest(\"k\", () => { expect(Object.keys(ns)).toHaveLength(2); });\n"),
                    ("app/none.test.ts", "test(\"n\", () => {});\n"),
                ],
            );
            let change = ChangedEntity::removed_plain_def("s/src/index.ts", "gone");
            assert_eq!(
                affected(&build(&dir), change),
                ["app/keys.test.ts"],
                "{exports}"
            );
        }
    }

    /// An internal `add` in an unbuilt package must not hide the exported
    /// one, which the scanner doesn't see.
    #[test]
    fn an_internal_name_does_not_hide_the_export() {
        for (user, test) in [
            (
                "export {};\n",
                "import * as s from \"s\";\ntest(\"t\", () => { s.add(); });\n",
            ),
            (
                "export {};\n",
                "const s = require(\"s\");\ntest(\"t\", () => { s.add(); });\n",
            ),
            (
                "export * from \"s\";\n",
                "import { add } from \"./user\";\ntest(\"t\", () => { add(); });\n",
            ),
        ] {
            let dir = repo(
                "ws-internal",
                &[
                    (
                        "s/package.json",
                        "{\"name\": \"s\", \"main\": \"dist/index.js\"}",
                    ),
                    (
                        "s/src/index.ts",
                        "import { make } from \"./make\";\nexport const { add } = make();\n",
                    ),
                    (
                        "s/src/make.ts",
                        "export function make() { return { add: () => 1 }; }\n",
                    ),
                    (
                        "s/src/internal.ts",
                        "function add() { return 0; }\nexport const zero = add();\n",
                    ),
                    ("app/user.ts", user),
                    ("app/t.test.ts", test),
                ],
            );
            let change = ChangedEntity::entity("s/src/make.ts", "make");
            assert_eq!(affected(&build(&dir), change), ["app/t.test.ts"], "{test}");
        }
    }

    /// Nor does it hide the rest of the package from an import by name.
    #[test]
    fn an_import_of_an_unbuilt_package_covers_all_of_it() {
        let by_name = "import { add } from \"s\";\ntest(\"t\", () => { add(); });\n";
        let by_user = "import { add } from \"./user\";\ntest(\"t\", () => { add(); });\n";
        for (user, test) in [
            ("export {};\n", by_name),
            ("export {};\n", "import \"s\";\ntest(\"t\", () => {});\n"),
            ("export { add } from \"s\";\n", by_user),
        ] {
            let dir = repo(
                "ws-whole",
                &[
                    (
                        "s/package.json",
                        "{\"name\": \"s\", \"main\": \"dist/index.js\"}",
                    ),
                    (
                        "s/src/internal.ts",
                        "function add() { return 0; }\nexport function helper() { return 1; }\n",
                    ),
                    ("app/user.ts", user),
                    ("app/t.test.ts", test),
                    ("app/none.test.ts", "test(\"n\", () => {});\n"),
                ],
            );
            let change = ChangedEntity::entity("s/src/internal.ts", "helper");
            assert_eq!(affected(&build(&dir), change), ["app/t.test.ts"], "{test}");
        }
    }

    #[test]
    fn a_cached_map_sees_a_renamed_or_added_package() {
        let dir = repo(
            "ws-cache",
            &[
                ("s/package.json", "{\"name\": \"old\", \"main\": \"i.ts\"}"),
                ("s/i.ts", "export function f() { return 1; }\n"),
                (
                    "app/old.test.ts",
                    "import { f } from \"old\";\ntest(\"o\", () => { f(); });\n",
                ),
                (
                    "app/new.test.ts",
                    "import { f } from \"new\";\ntest(\"n\", () => { f(); });\n",
                ),
                (
                    "app/added.test.ts",
                    "import { g } from \"added\";\ntest(\"a\", () => { g(); });\n",
                ),
                ("t/i.ts", "export function g() { return 1; }\n"),
            ],
        );
        let cache = dir.join("cache.json");
        // Selections of a cached and a fresh map, which must agree.
        let both = |path: &str, name: &str| {
            let cached = TestMap::build(&dir, Some(&cache)).unwrap();
            assert!(cache.is_file());
            let [a, b] =
                [&cached, &build(&dir)].map(|m| affected(m, ChangedEntity::entity(path, name)));
            assert_eq!(a, b);
            a
        };
        assert_eq!(both("s/i.ts", "f"), ["app/old.test.ts"]);
        assert!(both("t/i.ts", "g").is_empty());
        write(
            &dir,
            &[
                ("s/package.json", "{\"name\": \"new\", \"main\": \"i.ts\"}"),
                (
                    "t/package.json",
                    "{\"name\": \"added\", \"main\": \"i.ts\"}",
                ),
            ],
        );
        assert_eq!(both("s/i.ts", "f"), ["app/new.test.ts"]);
        assert_eq!(both("t/i.ts", "g"), ["app/added.test.ts"]);
    }

    #[test]
    fn aliased_imports_select_the_test_behind_them() {
        for name in ["paths", "imports", "baseurl", "vitest", "jest"] {
            let root = format!("src/verify/fixtures/ts-alias-{name}");
            let map = build(&manifest_dir().join(root));
            let add = ChangedEntity::entity("src/lib/add.ts", "add");
            assert_eq!(
                affected(&map, add),
                ["src/app/total.test.ts", "src/lib/add.test.ts"],
                "{name}"
            );
            let shout = ChangedEntity::entity("src/lib/shout.ts", "shout");
            assert_eq!(affected(&map, shout), ["src/app/shout.test.ts"], "{name}");
        }
    }

    const PACKAGE: (&str, &str) = (
        "package.json",
        r#"{"dependencies": {"react": "1", "lodash": "4", "@types/estree": "1", "@types/a__b": "1"},
            "peerDependencies": {"peer": "1"}, "optionalDependencies": {"opt": "1"},
            "devDependencies": {"jest": "1", "vitest": "1"}}"#,
    );
    const COMPUTED: (&str, &str) = (
        "vitest.config.ts",
        "import path from \"node:path\";\nexport default { resolve: { alias: { \"@\": path.resolve(__dirname, \"src\") } } };\n",
    );

    /// `src/user.ts` imports `spec`, `t.test.ts` imports it, and `u.test.ts`
    /// imports `other.ts`; `extra` files on top.
    fn user(tag: &str, spec: &str, extra: Files) -> TempDir {
        let import =
            format!("import * as x from \"{spec}\";\nexport function use() {{ return x; }}\n");
        let dir = repo(
            tag,
            &[
                ("src/user.ts", import.as_str()),
                (
                    "t.test.ts",
                    "import { use } from \"./src/user\";\ntest(\"t\", () => { use(); });\n",
                ),
                (
                    "other.ts",
                    "export function other() { return 1; }\nexport function unused() { return 2; }\n",
                ),
                (
                    "u.test.ts",
                    "import { other } from \"./other\";\ntest(\"u\", () => { other(); });\n",
                ),
                ("plain.test.ts", "test(\"p\", () => {});\n"),
                ("orphan.ts", "export const o = 1;\n"),
            ],
        );
        write(&dir, extra);
        dir
    }

    fn other() -> ChangedEntity {
        ChangedEntity::entity("other.ts", "other")
    }

    /// The path of the hop that names the unknown import, if `t.test.ts` is
    /// selected for a change it doesn't reach.
    fn reason(map: &TestMap) -> Option<String> {
        let tests = affected(map, other());
        let hops = map.explain(&other(), "t.test.ts");
        assert_eq!(hops.is_some(), tests.contains(&"t.test.ts".to_string()));
        assert!(!tests.contains(&"plain.test.ts".to_string()), "{tests:?}");
        assert!(tests.contains(&"u.test.ts".to_string()), "{tests:?}");
        let mut hops = hops?.into_iter().map(|h| h.path);
        Some(hops.find(|p| p.starts_with(UNRESOLVED)).unwrap())
    }

    #[test]
    fn a_computed_alias_always_selects_the_tests_behind_it() {
        let dir = user("alias-computed", "@/x", &[PACKAGE, COMPUTED]);
        let map = build(&dir);
        let want = "unresolved import \"@/x\" (can't read vitest.config.ts)";
        assert_eq!(reason(&map).as_deref(), Some(want));
        let hops = map.explain(&other(), "t.test.ts").unwrap();
        let paths: Vec<&str> = hops.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(paths, ["other.ts", NET, want, "src/user.ts", "t.test.ts"]);
        // The made-up files are neither tests nor lost in a cached map.
        assert_eq!(map.tests().len(), 3);
        let cache = dir.join("cache.json");
        for _ in 0..2 {
            let cached = TestMap::build(&dir, Some(&cache)).unwrap();
            assert_eq!(affected(&cached, other()), ["t.test.ts", "u.test.ts"]);
        }
        // Code no test reaches still selects none, so that every test runs.
        for change in [
            ChangedEntity::entity("other.ts", "unused"),
            ChangedEntity::file("orphan.ts"),
            ChangedEntity::removed_plain_def("other.ts", "gone"),
        ] {
            assert!(affected(&map, change.clone()).is_empty(), "{change:?}");
        }
    }

    #[test]
    fn an_unknown_import_no_test_reaches_changes_nothing() {
        let dir = user("alias-unreached", "react", &[PACKAGE, COMPUTED]);
        write(
            &dir,
            &[("orphan.ts", "import \"@/x\";\nexport const o = 1;\n")],
        );
        let map = build(&dir);
        assert_eq!(reason(&map), None);
        assert!(!map.index.contains_key(NET));
    }

    /// Which imports are unknown: `(spec, extra files, reason's suffix)`.
    #[test]
    fn unknown_imports() {
        const NONE: Files = &[];
        const P: Files = &[PACKAGE];
        const PC: Files = &[PACKAGE, COMPUTED];
        const C: Files = &[COMPUTED];
        const PATHS: (&str, &str) = (
            "tsconfig.json",
            r#"{"compilerOptions": {"paths": {"@/*": ["./src/*"]}}}"#,
        );
        const T: Files = &[
            PACKAGE,
            PATHS,
            ("src/a.css", "a {}"),
            ("src/x.ts", "export const x = 1;\n"),
        ];
        // tsconfig says what the computed alias doesn't.
        const TC: Files = &[
            PACKAGE,
            COMPUTED,
            PATHS,
            ("src/x.ts", "export const x = 1;\n"),
        ];
        const REACT: Files = &[
            PACKAGE,
            (
                "vitest.config.ts",
                "export default { resolve: { alias: { react: shim() } } };\n",
            ),
        ];
        const MISSING_BASE: Files = &[(
            "tsconfig.json",
            r#"{"extends": "@tsconfig/node20/tsconfig.json"}"#,
        )];
        const FUNCTION: Files = &[
            PACKAGE,
            (
                "vitest.config.ts",
                "export default defineConfig(() => ({ resolve: { alias: { util: \"/src\" } } }));\n",
            ),
        ];
        const MODULE_PATHS: Files = &[
            PACKAGE,
            (
                "jest.config.js",
                "module.exports = { modulePaths: [\"<rootDir>/src\"] };\n",
            ),
        ];
        const BAD_TS: Files = &[("tsconfig.json", "{")];
        const BAD_PACKAGE: Files = &[("package.json", "{\"dependencies\": ")];
        const MAPPER: Files = &[
            PACKAGE,
            (
                "jest.config.js",
                "module.exports = { moduleNameMapper: { \"^@/(.*)$\": \"<rootDir>/dist/$1\", \"^style$\": \"identity\", \"^r$\": \"react\", \"map\": \"<rootDir>/dist/m\", \"mapped\": f() } };\n",
            ),
        ];
        let cases: &[(&str, Files, Option<&str>)] = &[
            ("react", P, None),
            ("react", PC, None),
            ("node:fs", PC, None),
            ("node:made-up", PC, None),
            ("bun:test", PC, None),
            ("fs/promises", PC, None),
            ("path/posix", PC, None),
            ("util", PC, None),
            // Node has no such subpaths.
            ("util/x", P, Some("")),
            ("util/x", PC, Some("")),
            ("util/x", MISSING_BASE, Some(" (can't read tsconfig.json)")),
            ("util/x", FUNCTION, Some(" (can't read vitest.config.ts)")),
            ("constants/x", P, Some("")),
            ("constants/x", PC, Some("")),
            ("constants/x", MODULE_PATHS, Some("")),
            ("fs/promises/x", P, Some("")),
            ("lodash/get", PC, None),
            ("vitest/config", PC, None),
            ("peer", PC, None),
            ("opt", PC, None),
            ("estree", PC, None),
            ("@a/b", PC, None),
            ("@jest/globals", PC, None),
            ("https://esm.sh/x", PC, None),
            ("./gone", PC, None),
            ("/abs", PC, None),
            ("undeclared", P, Some("")),
            ("reactive", P, Some("")),
            ("undeclared", PC, Some("")),
            ("#x", P, Some("")),
            ("@", P, Some("")),
            ("é/ü", P, Some("")),
            ("@/x", T, None),
            ("@/a.css", T, None),
            ("@/a.css?inline", T, None),
            ("@/gone", T, Some("")),
            ("@/../../../gone", T, Some("")),
            ("@/x", TC, None),
            ("react", REACT, Some(" (can't read vitest.config.ts)")),
            ("@/x", MAPPER, Some("")),
            ("style", MAPPER, Some("")),
            ("r", MAPPER, None),
            ("./mapped", MAPPER, Some(" (can't read jest.config.js)")),
            // Nothing is declared without a `package.json`.
            ("zod", NONE, None),
            ("@/x", NONE, Some("")),
            ("#x", NONE, Some("")),
            ("~/x", NONE, Some("")),
            ("$lib/x", NONE, Some("")),
            ("@/x", C, Some(" (can't read vitest.config.ts)")),
            ("zod", C, None),
            ("zod", MISSING_BASE, Some(" (can't read tsconfig.json)")),
            ("zod", BAD_TS, Some(" (can't read tsconfig.json)")),
            ("zod", BAD_PACKAGE, Some(" (can't read package.json)")),
        ];
        for (spec, extra, want) in cases {
            let map = build(&user("alias-unknown", spec, extra));
            let want = want.map(|config| format!("{UNRESOLVED}\"{spec}\"{config}"));
            assert_eq!(reason(&map), want, "{spec} {extra:?}");
        }
    }

    #[test]
    fn package_imports() {
        let cases: &[(&str, &str, &[&str], bool)] = &[
            (r##"{"#x": "./src/x.ts"}"##, "#x", &["src/x.ts"], true),
            (r##"{"#x": "./src/x.js"}"##, "#x", &["src/x.ts"], true),
            (r##"{"#l/*": "./src/*.ts"}"##, "#l/x", &["src/x.ts"], true),
            (r##"{"#*": "./src/*"}"##, "#x", &["src/x.ts"], true),
            // Every condition; the longest prefix wins.
            (
                r##"{"#x": {"node": {"import": "./src/x.ts"}, "default": ["./src/y.ts"]}}"##,
                "#x",
                &["src/x.ts", "src/y.ts"],
                true,
            ),
            (
                r##"{"#*": "./src/x.ts", "#l/*": "./src/y.ts"}"##,
                "#l/a",
                &["src/y.ts"],
                true,
            ),
            // A dependency, a package of the repo, a built-in.
            (r##"{"#x": "react"}"##, "#x", &[], true),
            (r##"{"#x": "fs"}"##, "#x", &[], true),
            (r##"{"#x": "inner"}"##, "#x", &["inner/i.ts"], true),
            // Not all of it is source.
            (
                r##"{"#x": {"types": "./src/x.ts", "default": "./dist/x.js"}}"##,
                "#x",
                &["src/x.ts"],
                false,
            ),
            (r##"{"#x": "nobody"}"##, "#x", &[], false),
            (r##"{"#x": "#y", "#y": "./src/x.ts"}"##, "#x", &[], false),
            (r##"{"#x": null}"##, "#x", &[], false),
            (r##"{"#x": "../../x.ts"}"##, "#x", &[], false),
            (r##"{"#a*a": "./src/*.ts"}"##, "#a", &[], false),
            (r##"["#x"]"##, "#x", &[], false),
        ];
        for (imports, spec, want, known) in cases {
            let package =
                format!("{{\"dependencies\": {{\"react\": \"1\"}}, \"imports\": {imports}}}");
            let dir = repo(
                "alias-imports",
                &[
                    ("package.json", package.as_str()),
                    ("src/x.ts", "export const x = 1;\n"),
                    ("src/y.ts", "export const y = 1;\n"),
                    ("inner/package.json", r#"{"name": "inner", "main": "i.ts"}"#),
                    ("inner/i.ts", "export const i = 1;\n"),
                ],
            );
            let map = build(&dir);
            let exists = |c: &str| map.index.contains_key(c);
            let packages = &map.ecma_packages;
            let found = packages.find(spec, "src/a.ts", &exists);
            assert_eq!(Vec::from_iter(&found.files), *want, "{imports}");
            let unknown = packages.unknown(spec, "src/a.ts", &found);
            assert_eq!(unknown.is_none(), *known, "{imports}");
            // The nearest `package.json` decides, and `inner` has no imports.
            assert!(packages.find(spec, "inner/i.ts", &exists).files.is_empty());
        }
    }

    /// An alias to built output links nothing sure, and one to a package
    /// follows that package.
    #[test]
    fn aliases_to_untracked_files_and_packages() {
        let mapper = |target: &str| {
            format!("{{\"name\": \"app\", \"jest\": {{\"moduleNameMapper\": {{\"^s$\": \"{target}\"}}}}}}")
        };
        let files: Files = &[
            ("lib/s.ts", "export const s = 1;\n"),
            ("pkg/package.json", r#"{"name": "real", "main": "r.ts"}"#),
            ("pkg/r.ts", "export const r = 1;\n"),
        ];
        let dir = user("alias-untracked", "s", files);
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "."]);
        write(&dir, &[("built/s.js", "exports.s = 1;\n")]);
        for (target, file, known) in [
            ("<rootDir>/lib/s", "lib/s.ts", true),
            ("<rootDir>/built/s", "built/s.js", false),
            ("real", "pkg/r.ts", true),
        ] {
            write(&dir, &[("package.json", &mapper(target))]);
            let map = build(&dir);
            assert_eq!(reason(&map).is_none(), known, "{target}");
            let tests = affected(&map, ChangedEntity::file(file));
            assert_eq!(tests, ["t.test.ts"], "{target}");
        }
    }

    /// Code reached only as a whole, through a class member or in another
    /// language is code a test reaches.
    #[test]
    fn the_net_covers_all_that_tests_reach() {
        let extra: Files = &[
            PACKAGE,
            COMPUTED,
            (
                "c.ts",
                "export class C {\n  run() { return 1; }\n  idle() { return 2; }\n}\n",
            ),
            (
                "c.test.ts",
                "import { C } from \"./c\";\ntest(\"c\", () => { new C().run(); });\n",
            ),
            ("w.ts", "export function w() { return 1; }\n"),
            (
                "w.test.ts",
                "const w = await import(\"./w\");\ntest(\"w\", () => { go(w); });\n",
            ),
            ("broken.ts", "export function ( {\n"),
            (
                "b.test.ts",
                "import { b } from \"./broken\";\ntest(\"b\", () => { b(); });\n",
            ),
            ("m.py", "def f():\n    return 1\n"),
            (
                "test_m.py",
                "from m import f\n\ndef test_f():\n    assert f()\n",
            ),
        ];
        let map = build(&user("alias-live", "@/x", extra));
        for (change, test) in [
            (ChangedEntity::entity("c.ts", "C.run"), "c.test.ts"),
            (ChangedEntity::entity("w.ts", "w"), "w.test.ts"),
            (
                ChangedEntity::removed_plain_def("w.ts", "gone"),
                "w.test.ts",
            ),
            (ChangedEntity::file("broken.ts"), "b.test.ts"),
            (ChangedEntity::entity("m.py", "f"), "test_m.py"),
            (ChangedEntity::file("plain.test.ts"), "plain.test.ts"),
        ] {
            let tests = affected(&map, change.clone());
            for want in [test, "t.test.ts"] {
                assert!(tests.contains(&want.to_string()), "{change:?}: {tests:?}");
            }
        }
        // `broken.ts` may call any method, but no test reaching it reaches
        // `C`. Only the net joins the two.
        let idle = ChangedEntity::entity("c.ts", "C.idle");
        assert_eq!(affected(&map, idle), ["t.test.ts"]);
    }

    /// `ts_targets` and `ts_resolve` pick the same pattern.
    #[test]
    fn ts_targets_agree_with_ts_resolve() {
        let config = r#"{"compilerOptions": {"baseUrl": "b", "paths": {
            "@/*": ["one/*", "two/*"], "@/deep/*": ["deep/*"], "@/deep/x": ["exact"],
            "*.css": ["css/*"], "a*a": ["aa/*"], "é*": ["e/*"]}}}"#;
        for (spec, want) in [
            ("@/x", &["b/one/x", "b/two/x"][..]),
            ("@/deep/y", &["b/deep/y"]),
            ("@/deep/x", &["b/exact"]),
            ("x.css", &["b/css/x"]),
            ("a", &["b/a"]),
            ("aba", &["b/aa/b"]),
            ("éü", &["b/e/ü"]),
            ("plain", &["b/plain"]),
            ("@/../../../x", &[]),
        ] {
            let modules: Vec<String> = want.iter().map(|w| format!("{w}.ts")).collect();
            // With each target alone in the repo, it is the one found.
            for i in 0..=modules.len() {
                let mut files = vec![SourceFile {
                    path: "tsconfig.json",
                    text: config,
                }];
                files.extend(modules.get(i).map(|path| SourceFile { path, text: "" }));
                let project = Project::from_files(&files);
                assert_eq!(project.ts_targets("a.ts", spec), want, "{spec}");
                let found = project.ts_resolve("a.ts", spec);
                assert_eq!(found.as_deref(), want.get(i).copied(), "{spec}");
            }
        }
    }

    #[test]
    fn builtins_are_sorted() {
        assert!(BUILTINS.windows(2).all(|w| w[0] < w[1]));
    }
}
