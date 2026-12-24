//! Imports of a workspace package by its name (`@acme/shared`,
//! `@acme/shared/sub`), as pnpm, npm, Yarn and Bun monorepos write them.
//! Owned by bead `yonk-z9wn5.6`.
//!
//! Packages are the named `package.json` files of the repo. An entry point
//! is trusted only when every target `package.json` gives for it is a source
//! file git tracks (outside a git repo, one on disk). Otherwise (`exports`
//! naming an unbuilt `dist/index.js`) the import depends on every source file
//! of the package, whatever names it binds: an extra test is cheap, a missed
//! one is not. The same goes for a *stub*, a tracked entry that leads to such
//! output (`module.exports = require("./dist/index.js")`), directly or through
//! other files it imports.

use super::ecma::{self, candidates, join, normalize};
use super::scan::Import;
use super::{FileRec, Repo};
use crate::Language;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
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
    if let Some(entry) = map.get(&key) {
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
    /// Files that lead to code the repo doesn't hold, directly or through
    /// other files they import ([`Packages::mark_stubs`]).
    stubs: HashSet<String>,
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
        }
    }

    /// Find the stubs among the entry files that the imports of `files` name,
    /// and the files those import by relative paths. `files` are sorted.
    /// Call it once, before anything is resolved.
    pub(super) fn mark_stubs(&mut self, files: &[FileRec], exists: &dyn Fn(&str) -> bool) {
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
        let index = |path: &String| files.binary_search_by(|f| f.path.cmp(path)).ok();
        // Worklists, not recursion: import chains may be long, or cycles.
        let mut pending: Vec<usize> = entries.iter().filter_map(index).collect();
        let mut seen: HashSet<usize> = pending.iter().copied().collect();
        let mut importers: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut broken = Vec::new();
        while let Some(current) = pending.pop() {
            let Some(targets) = self.relative_targets(&files[current], exists) else {
                broken.push(current);
                continue;
            };
            for target in targets.iter().filter_map(index) {
                if !ecma::supports(files[target].lang) {
                    continue;
                }
                importers.entry(target).or_default().push(current);
                if seen.insert(target) {
                    pending.push(target);
                }
            }
        }
        // Whatever imports a broken file is broken too.
        let mut stubs = HashSet::new();
        while let Some(current) = broken.pop() {
            if stubs.insert(files[current].path.clone()) {
                broken.extend(importers.remove(&current).unwrap_or_default());
            }
        }
        self.stubs = stubs;
    }

    /// The tracked files that the relative imports of `f` may name. `None` if
    /// one names no tracked file, or `f` can't be scanned, so that what it
    /// imports is unknown.
    fn relative_targets(&self, f: &FileRec, exists: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
        let mut out = Vec::new();
        let specs = f.scan.as_ref()?.imports.iter().filter_map(import_spec);
        for spec in specs.filter(|spec| ecma::is_relative(spec)) {
            let base = normalize(&join(ecma::parent(&f.path), spec))?;
            if self.is_asset(&base) {
                continue;
            }
            let before = out.len();
            out.extend(
                candidates(&base)
                    .into_iter()
                    .filter(|c| exists(c) && !self.untracked(c)),
            );
            if out.len() == before {
                return None;
            }
        }
        Some(out)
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

    /// The files `spec` names, sorted. Empty unless it names a package of
    /// this repo, which wins over a published one of the same name.
    pub(super) fn resolve(&self, spec: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.lookup(spec, exists).0
    }

    /// [`Packages::resolve`], and whether the files are those of a whole
    /// package because its entry is unknown.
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
        let types_only = |f: &String| [".d.ts", ".d.mts", ".d.cts"].iter().any(|e| f.ends_with(e));
        let trusted =
            !files.iter().all(types_only) && !files.iter().any(|f| self.stubs.contains(f));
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

/// Make each file depend as a whole on a package it imports, in any form,
/// when the package's entry is unknown; and on one it binds as a namespace
/// (`import * as s`, `require`) or passes on with `export *`, when the
/// package's name stands for several files. The graph stops at the first
/// file with a symbol of the imported name, and among several that may be an
/// internal one, not the export.
pub(super) fn widen(files: &mut [FileRec], repo: &Repo) {
    let exists = |c: &str| repo.has_file(c);
    // Each specifier is looked up once: packages don't depend on the importer.
    let mut seen: HashMap<String, (usize, bool)> = HashMap::new();
    for f in files.iter_mut().filter(|f| ecma::supports(f.lang)) {
        let Some(scan) = &mut f.scan else { continue };
        let specs: BTreeSet<String> = scan
            .imports
            .iter()
            .filter_map(|import| {
                let spec = import_spec(import)?;
                let (count, whole) = *seen.entry(spec.to_string()).or_insert_with(|| {
                    let (targets, whole) = repo.ecma_packages.lookup(spec, &exists);
                    (targets.len(), whole)
                });
                let all = matches!(
                    import,
                    Import::Namespace { .. } | Import::ReExportAll { .. }
                );
                (whole || all && count > 1).then(|| spec.to_string())
            })
            .collect();
        scan.imports
            .extend(specs.into_iter().map(|spec| Import::Opaque { spec }));
    }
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
    fn a_stub_behind_the_entry_stands_for_the_whole_package() {
        const LIB: &str = "export * from \"./lib\";\n";
        const ADD: &str = "export * from \"./src/add\";\n";
        // The files besides `s/src/add.ts`, and whether they lead to a gap.
        let cases: [(Files, bool); 7] = [
            (
                &[
                    ("s/index.js", LIB),
                    ("s/lib.js", "export * from \"./dist/index.js\";\n"),
                ],
                true,
            ),
            (
                &[
                    ("s/index.js", "module.exports = require(\"./lib.js\");\n"),
                    (
                        "s/lib.js",
                        "module.exports = require(\"./dist/index.js\");\n",
                    ),
                ],
                true,
            ),
            (
                &[
                    ("s/index.js", "export * from \"./a\";\n"),
                    ("s/a.js", "export * from \"./b\";\n"),
                    ("s/b.js", "export * from \"./dist\";\n"),
                ],
                true,
            ),
            // Cycles.
            (
                &[
                    ("s/index.js", LIB),
                    (
                        "s/lib.js",
                        "import \"./index\";\nexport * from \"./dist\";\n",
                    ),
                ],
                true,
            ),
            (
                &[
                    ("s/index.js", LIB),
                    (
                        "s/lib.js",
                        "import \"./index\";\nexport * from \"./src/add\";\n",
                    ),
                ],
                false,
            ),
            (
                &[
                    ("s/index.js", LIB),
                    (
                        "s/lib.js",
                        "import d from \"./data.json\";\nexport * from \"./src/add\";\n",
                    ),
                    ("s/data.json", "{}"),
                ],
                false,
            ),
            // A stub no entry leads to.
            (
                &[
                    ("s/index.js", ADD),
                    ("s/lib.js", "export * from \"./dist\";\n"),
                ],
                false,
            ),
        ];
        let common: Files = &[
            ("s/package.json", "{\"name\": \"s\"}"),
            ("s/src/add.ts", "export function add() { return 1; }\n"),
            (
                "app/t.test.ts",
                "import { add } from \"s\";\ntest(\"t\", () => { add(); });\n",
            ),
            ("app/none.test.ts", "test(\"n\", () => {});\n"),
        ];
        for (files, gap) in cases {
            let dir = repo("ws-deep-stub", common);
            write(&dir, files);
            let mut want = vec!["s/index.js"];
            if gap {
                let sources = files.iter().chain(common).map(|(p, _)| *p);
                want = sources
                    .filter(|p| p.starts_with("s/") && !p.ends_with(".json"))
                    .collect();
                want.sort_unstable();
            }
            for in_git in [false, true] {
                if in_git {
                    git(&dir, &["init", "-q"]);
                    git(&dir, &["add", "."]);
                    // Built, but not tracked.
                    write(&dir, &[("s/dist/index.js", "exports.add = () => 1;\n")]);
                }
                let map = build(&dir);
                assert_eq!(resolve(&map, "s"), want, "{files:?} {in_git}");
                let change = ChangedEntity::entity("s/src/add.ts", "add");
                assert_eq!(affected(&map, change), ["app/t.test.ts"], "{files:?}");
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
        let files: Vec<(&str, &str)> = paths
            .iter()
            .copied()
            .zip(texts.iter().map(String::as_str))
            .collect();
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
}
