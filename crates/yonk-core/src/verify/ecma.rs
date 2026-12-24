//! TypeScript / JavaScript: Vitest and Jest test discovery, ES module and
//! CommonJS imports, relative specifier resolution (`ecma_resolve.rs` resolves
//! the names of workspace packages, and aliases).

use super::ecma_config::{self, ConfigRef, Rules};
use super::ecma_resolve::{is_net, Packages};
use super::scan::{unquote, Import, ImportScan, ANY_MEMBER};
use super::{Framework, LangSupport, Repo, TestMap, MAX_FILE_BYTES};
use crate::parse::{field_text, named_children, text};
use crate::Language;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use tree_sitter::Node;

pub(super) struct Ecma;

/// Extensions tried, in order, for an extensionless relative specifier.
pub(super) const EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

impl LangSupport for Ecma {
    /// Vitest's and Jest's default patterns: `*.test.*`, `*.spec.*`, and
    /// anything under `__tests__/`.
    fn is_test(&self, path: &str) -> bool {
        has_test_marker(path) || parent(path).split('/').any(|d| d == "__tests__")
    }

    /// Vitest typecheck files (`*.test-d.ts`, its default typecheck
    /// pattern) and other `*.test-<x>.*` / `*.spec-<x>.*` files a runner
    /// config between the file and the repo root selects: a Vitest
    /// project's `include` or `typecheck.include`, or Jest's `testMatch`,
    /// matched exactly as globs (`ecma_config`). A config that can't be
    /// read statically falls back to a text match ([`names_marker`]), so
    /// an unreadable config never drops a test. Without a selecting config
    /// the runner wouldn't run the file, so it stays a source file (a
    /// test helper).
    ///
    /// A file without any test marker (`test/sum.ts`) is a test when a
    /// statically read config's globs name it (`include: ["test/**/*.ts"]`,
    /// `testMatch: ["**/checks/**/*.js"]`), minus that project's `exclude`.
    /// There is no text fallback for these: an unreadable config leaves
    /// plain files as source files, as before.
    fn config_test(&self, path: &str, repo: &Repo) -> bool {
        match custom_marker(path) {
            Some(suffix) => marker_config_test(path, suffix, repo),
            None => plain_config_test(path, repo),
        }
    }

    fn framework(&self, path: &str, repo: &Repo) -> Framework {
        // The nearest package.json that names a runner decides.
        let mut dir = parent(path);
        loop {
            let pkg = join(dir, "package.json");
            if let Some(text) = repo.read(&pkg) {
                if text.contains("\"vitest\"") {
                    return Framework::Vitest;
                }
                if text.contains("\"jest\"") {
                    return Framework::Jest;
                }
            }
            if dir.is_empty() {
                return Framework::Jest;
            }
            dir = parent(dir);
        }
    }

    /// `obj["run"]`, `jest.spyOn(obj, "run")`: a string names a member
    /// (see `ecma_classes.rs`).
    fn string_mentions(&self) -> bool {
        true
    }

    fn scan_imports(&self, root: Node, src: &str, out: &mut ImportScan) {
        super::ecma_classes::scan(root, src, out);
        let mut subscripts = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "import_statement" => {
                    out.ranges.push(node.byte_range());
                    import_statement(node, src, out);
                    continue;
                }
                "export_statement" => {
                    if export_statement(node, src, out) {
                        out.ranges.push(node.byte_range());
                        continue;
                    }
                }
                "variable_declarator" => {
                    if require_declarator(node, src, out, &mut stack) {
                        continue;
                    }
                }
                "call_expression" => {
                    // A bare `require('x')` or dynamic `import('x')`: the
                    // module is loaded and its value used opaquely.
                    if let Some(spec) = required_spec(node, src) {
                        out.imports.push(Import::Opaque { spec });
                    }
                }
                "subscript_expression" => subscripts.extend(subscript(node, src)),
                _ => {}
            }
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor));
        }
        subscript_members(&subscripts, out);
    }

    fn resolve(&self, spec: &str, from: &str, repo: &Repo) -> Vec<String> {
        resolve(spec, from, &repo.ecma_packages, &|c| repo.has_file(c))
    }
}

/// Whether the file name of `path` is `*.test.*` or `*.spec.*`.
pub(super) fn has_test_marker(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let parts: Vec<&str> = file.split('.').collect();
    parts.len() >= 3
        && parts[1..parts.len() - 1]
            .iter()
            .any(|p| *p == "test" || *p == "spec")
}

/// The files `spec`, written in `from`, names: a relative path, a package of
/// this repo by its name, or an alias.
fn resolve(
    spec: &str,
    from: &str,
    packages: &Packages,
    exists: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut files = packages.resolve_from(spec, from, exists);
    if is_relative(spec) {
        files.extend(resolve_relative(spec, from, exists).filter(|f| !files.contains(f)));
    }
    files
}

pub(super) fn is_relative(spec: &str) -> bool {
    spec.starts_with("./") || spec.starts_with("../") || spec == "." || spec == ".."
}

pub(super) fn resolve_relative(
    spec: &str,
    from: &str,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    let base = normalize(&join(parent(from), spec))?;
    candidates(&base).into_iter().find(|c| exists(c))
}

/// The files a module path `base` (repo-relative, normalized) may stand for,
/// in the order they are tried.
pub(super) fn candidates(base: &str) -> Vec<String> {
    let mut candidates: Vec<String> = vec![base.to_string()];
    // TypeScript ESM imports name the emitted `.js` file.
    for (js, ts) in [
        (".js", ".ts"),
        (".jsx", ".tsx"),
        (".mjs", ".mts"),
        (".cjs", ".cts"),
    ] {
        if let Some(stem) = base.strip_suffix(js) {
            candidates.push(format!("{stem}{ts}"));
            if js == ".js" {
                candidates.push(format!("{stem}.tsx"));
            }
        }
    }
    candidates.extend(EXTS.iter().map(|e| format!("{base}.{e}")));
    candidates.extend(EXTS.iter().map(|e| join(base, &format!("index.{e}"))));
    candidates
}

pub(super) fn supports(lang: Language) -> bool {
    matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    )
}

/// Function bodies and parameter defaults run only on invocation.
/// Default exports can be imported without spelling the deleted name.
pub(super) fn plain_function(lang: Language, src: &str) -> bool {
    let Ok(parsed) = crate::parse::parse_with_tree(lang, src) else {
        return false;
    };
    let root = parsed.tree.root_node();
    if root.has_error() {
        return false;
    }
    let mut nodes = named_children(root)
        .into_iter()
        .filter(|n| n.kind() != "comment");
    let Some(mut node) = nodes.next() else {
        return false;
    };
    if nodes.next().is_some() {
        return false;
    }
    if node.kind() == "export_statement" {
        if node
            .children(&mut node.walk())
            .any(|n| n.kind() == "default")
        {
            return false;
        }
        let Some(decl) = node.child_by_field_name("declaration") else {
            return false;
        };
        node = decl;
    }
    matches!(
        node.kind(),
        "function_declaration" | "generator_function_declaration"
    )
}

impl TestMap {
    /// Include namespace observers through transitive star exports. Computed
    /// globalThis[key] in a classic script can still hide a global name.
    pub(super) fn naming_removed_ecma(&self, removed: &[(u32, &str)], out: &mut Vec<u32>) {
        let mut barrels: HashMap<u32, Vec<u32>> = HashMap::new();
        let names: HashSet<_> = removed.iter().map(|&(_, name)| name).collect();
        for (i, f) in self.files.iter().enumerate() {
            // The safety net's files are on no disk and name nothing.
            if !supports(f.lang) || is_net(&f.path) {
                continue;
            }
            let id = i as u32;
            let path = self.root.join(&f.path);
            let src = std::fs::metadata(&path)
                .ok()
                .filter(|m| m.len() <= MAX_FILE_BYTES)
                .and_then(|_| std::fs::read_to_string(path).ok());
            let Some(scan) = &f.scan else {
                if src.is_none() {
                    self.graph.whole(id, out);
                } else {
                    out.push(self.graph.module(id));
                }
                continue;
            };
            for import in &scan.imports {
                match import {
                    Import::Named { name, .. } | Import::ReExport { name, .. }
                        if names.contains(name.as_str()) =>
                    {
                        out.push(self.graph.module(id));
                    }
                    Import::ReExportAll { spec } => {
                        let exists = |c: &str| self.index.contains_key(c);
                        for path in resolve(spec, &f.path, &self.ecma_packages, &exists) {
                            if let Some(&target) = self.index.get(&path) {
                                barrels.entry(target).or_default().push(id);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let Some(src) = src else {
                self.graph.whole(id, out);
                continue;
            };
            let dynamic = |refs: &[String]| {
                refs.iter()
                    .any(|r| matches!(r.as_str(), "eval" | "Function"))
            };
            if dynamic(&scan.module_refs) || scan.symbols.iter().any(|s| dynamic(&s.refs)) {
                self.graph.whole(id, out);
                continue;
            }
            for &name in &names {
                let has = |refs: &[String]| refs.binary_search_by(|r| r.as_str().cmp(name)).is_ok();
                let mut found = has(&scan.module_refs) || has(&scan.module_strs);
                if found {
                    out.push(self.graph.module(id));
                }
                for sym in &scan.symbols {
                    if has(&sym.refs) || has(&sym.strs) {
                        found = true;
                        out.extend(self.graph.node(id, &sym.name))
                    }
                }
                if !found && super::python::has_word(&src, name) {
                    self.graph.whole(id, out);
                    break;
                }
            }
        }
        let mut pending: Vec<_> = removed.iter().map(|&(id, _)| id).collect();
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                out.push(self.graph.names(id));
                pending.extend(barrels.remove(&id).unwrap_or_default());
            }
        }
    }
}

/// [`Ecma::config_test`] for a `*.test-<suffix>.*` file.
fn marker_config_test(path: &str, suffix: &str, repo: &Repo) -> bool {
    let mut dir = parent(path);
    loop {
        let rel = relative(path, dir);
        for name in RUNNER_CONFIGS {
            let config = join(dir, name);
            // JS/TS configs are indexed; JSON ones are read only if present.
            let indexed = !name.ends_with(".json");
            if indexed && !repo.has_file(&config) {
                continue;
            }
            let Some(text) = repo.read(&config) else {
                continue;
            };
            let read_ref = |r: &str| repo.read(&join(dir, r));
            let list_refs = |prefix: &str| indexed_config_refs(repo, dir, prefix);
            if config_selects(name, &text, rel, suffix, &read_ref, &list_refs) {
                return true;
            }
        }
        if dir.is_empty() {
            return false;
        }
        dir = parent(dir);
    }
}

/// [`Ecma::config_test`] for a file without a test marker: whether a
/// statically read config at or above it names it.
fn plain_config_test(path: &str, repo: &Repo) -> bool {
    let mut dir = parent(path);
    loop {
        let rel = relative(path, dir);
        if dir_configs(dir, repo).iter().any(|(config_dir, rules)| {
            rebase(rel, config_dir).is_some_and(|rebased| rules.names(rebased))
        }) {
            return true;
        }
        if dir.is_empty() {
            return false;
        }
        dir = parent(dir);
    }
}

/// `path` rebased inside `base` (`""` leaves `path` as is).
fn rebase<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    if base.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('/'))
    }
}

/// The runner configs reachable from each directory, read once per map build:
/// every plain JS/TS file asks for the configs of all its ancestors. Each entry
/// pairs rules with the config's directory relative to the cached ancestor.
pub(super) type ConfigCache = Mutex<HashMap<String, Arc<[(String, Arc<Rules>)]>>>;

/// The statically read configs rooted at `dir`, including Vitest project
/// configs they list by non-standard names.
fn dir_configs(dir: &str, repo: &Repo) -> Arc<[(String, Arc<Rules>)]> {
    if let Some(hit) = repo
        .ecma_configs
        .lock()
        .ok()
        .and_then(|c| c.get(dir).cloned())
    {
        return hit;
    }
    // Repo reads and parsing stay outside the cache lock. Besides avoiding
    // recursive locking, concurrent callers only risk duplicate reads.
    let found = collect_dir_configs(dir, repo);
    if let Ok(mut cache) = repo.ecma_configs.lock() {
        cache.insert(dir.to_string(), found.clone());
    }
    found
}

/// Collect direct configs and their project refs breadth-first. The queue holds
/// each config's directory relative to `dir`, its rules, and the ref depth left.
fn collect_dir_configs(dir: &str, repo: &Repo) -> Arc<[(String, Arc<Rules>)]> {
    let mut pending = VecDeque::new();
    let mut seen = HashSet::new();
    for name in RUNNER_CONFIGS {
        let config = join(dir, name);
        if !name.ends_with(".json") && !repo.has_file(&config) {
            continue;
        }
        let Some(text) = repo.read(&config) else {
            continue;
        };
        let rules = ecma_config::rules(name, &text);
        if has_plain_rules(&rules) {
            seen.insert(config);
            pending.push_back((String::new(), rules, MAX_REF_DEPTH));
        }
    }

    let mut found = Vec::new();
    while let Some((config_dir, rules, depth)) = pending.pop_front() {
        let Rules::Known { refs, .. } = &*rules else {
            continue;
        };
        found.push((config_dir.clone(), rules.clone()));
        // A config at the limit still contributes its own projects, but none
        // of the configs it lists.
        if depth == 0 {
            continue;
        }
        for reference in refs {
            let base = join(dir, &config_dir);
            let list_refs = |prefix: &str| indexed_config_refs(repo, &base, prefix);
            for rel_ref in expand_ref(reference, &list_refs) {
                let resolved = join(&config_dir, &rel_ref);
                let config = join(dir, &resolved);
                if !seen.insert(config.clone()) {
                    continue;
                }
                let Some(text) = repo.read(&config) else {
                    continue;
                };
                // Vitest reads any referenced file name as a Vitest config.
                let rules = ecma_config::rules("vitest.config.ts", &text);
                if has_plain_rules(&rules) {
                    pending.push_back((parent(&resolved).to_string(), rules, depth - 1));
                }
            }
        }
    }
    found.into()
}

/// Indexed JS/TS config candidates under `dir` whose relative path starts
/// with `prefix`.
fn indexed_config_refs(repo: &Repo, dir: &str, prefix: &str) -> Vec<String> {
    let base_prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let full_prefix = format!("{base_prefix}{prefix}");
    let len = base_prefix.len();
    repo.files
        .range(full_prefix.clone()..)
        .take_while(|f| f.starts_with(&full_prefix))
        .map(|f| &f[len..])
        .filter(|rel| is_js_ts_config(rel))
        .map(str::to_string)
        .collect()
}

fn is_js_ts_config(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.')
        .is_some_and(|(_, ext)| matches!(ext, "ts" | "mts" | "cts" | "js" | "mjs" | "cjs"))
}

fn is_runner_config_name(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    RUNNER_CONFIGS.contains(&file)
}

fn expand_ref(reference: &ConfigRef, list_refs: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
    match reference {
        ConfigRef::Literal(path) => vec![path.clone()],
        ConfigRef::Glob { prefix, glob } => list_refs(prefix)
            .into_iter()
            .filter(|rel| !is_runner_config_name(rel) && glob.matches(rel))
            .collect(),
    }
}

fn has_plain_rules(rules: &Rules) -> bool {
    matches!(rules, Rules::Known { projects, refs, .. } if !projects.is_empty() || !refs.is_empty())
}

/// `path` relative to its ancestor directory `dir` (`""` is the root).
fn relative<'a>(path: &'a str, dir: &str) -> &'a str {
    if dir.is_empty() {
        path
    } else {
        path.get(dir.len() + 1..).unwrap_or(path)
    }
}

/// Whether the runner config `name` (with contents `text`) surely runs the
/// file at `rel` (relative to the config's directory) that has no test
/// marker: only globs read statically count.
#[cfg(test)]
pub(super) fn config_names_plain(name: &str, text: &str, rel: &str) -> bool {
    ecma_config::rules(name, text).names(rel)
}

/// Files whose text can name a Vitest or Jest test pattern, per directory.
const RUNNER_CONFIGS: &[&str] = &[
    "vitest.config.ts",
    "vitest.config.mts",
    "vitest.config.cts",
    "vitest.config.js",
    "vitest.config.mjs",
    "vitest.config.cjs",
    "vite.config.ts",
    "vite.config.mts",
    "vite.config.cts",
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.cjs",
    "vitest.workspace.ts",
    "vitest.workspace.mts",
    "vitest.workspace.js",
    "vitest.workspace.mjs",
    "vitest.workspace.json",
    "jest.config.ts",
    "jest.config.mts",
    "jest.config.js",
    "jest.config.mjs",
    "jest.config.cjs",
    "jest.config.json",
    "package.json",
];

/// Whether the runner config `name` (with contents `text`) runs the file
/// at `rel` (relative to the config's directory) whose marker is
/// `test-<suffix>` / `spec-<suffix>`. `read_ref` reads a file by its path
/// relative to the config's directory, and `list_refs` lists indexed JS/TS
/// config candidates whose relative path starts with a prefix: the Vitest
/// project configs with non-standard names (`vitest.unit.config.ts`) that
/// it lists literally or by glob.
pub(super) fn config_selects(
    name: &str,
    text: &str,
    rel: &str,
    suffix: &str,
    read_ref: &dyn Fn(&str) -> Option<String>,
    list_refs: &dyn Fn(&str) -> Vec<String>,
) -> bool {
    selects(name, text, rel, suffix, read_ref, list_refs, MAX_REF_DEPTH)
}

/// How deep project configs listing project configs are followed.
const MAX_REF_DEPTH: usize = 4;

fn selects(
    name: &str,
    text: &str,
    rel: &str,
    suffix: &str,
    read_ref: &dyn Fn(&str) -> Option<String>,
    list_refs: &dyn Fn(&str) -> Vec<String>,
    depth: usize,
) -> bool {
    let rules = ecma_config::rules(name, text);
    let Rules::Known {
        projects,
        cli,
        refs,
    } = &*rules
    else {
        return names_marker(name, text, suffix);
    };
    if projects.iter().any(|p| p.matches(rel)) || names_marker(name, cli, suffix) {
        return true;
    }
    refs.iter().any(|reference| {
        expand_ref(reference, list_refs).into_iter().any(|r| {
            // A config that can't be followed (missing, too deep): the text
            // match over the list that names it, as before.
            let Some(ref_text) = read_ref(&r).filter(|_| depth > 0) else {
                return names_marker(name, text, suffix);
            };
            let ref_dir = parent(&r);
            // Any file name: Vitest reads it as a Vitest config.
            const AS: &str = "vitest.config.ts";
            match rebase(rel, ref_dir) {
                Some(sub) => {
                    let read_sub = |p: &str| read_ref(&join(ref_dir, p));
                    let list_sub = |prefix: &str| {
                        let full_prefix = if ref_dir.is_empty() {
                            prefix.to_string()
                        } else {
                            format!("{ref_dir}/{prefix}")
                        };
                        list_refs(&full_prefix)
                            .into_iter()
                            .filter_map(|p| rebase(&p, ref_dir).map(str::to_string))
                            .collect()
                    };
                    selects(AS, &ref_text, sub, suffix, &read_sub, &list_sub, depth - 1)
                }
                // Outside the project's directory its globs can't match, but
                // one we can't read (or that lists further configs) may move
                // its root: the text match.
                None => {
                    let follow = match &*ecma_config::rules(AS, &ref_text) {
                        Rules::Known { refs, .. } => !refs.is_empty(),
                        Rules::Unknown => true,
                    };
                    follow && names_marker(AS, &ref_text, suffix)
                }
            }
        })
    })
}

/// The text match for configs we can't read: `text` mentions `test-<x>`,
/// `spec-<x>` or `}-<x>` (`{test,spec}-d`), or, for `-d`, is a Vitest
/// config that mentions `typecheck`.
fn names_marker(name: &str, text: &str, suffix: &str) -> bool {
    ["test-", "spec-", "}-"].iter().any(|p| {
        text.match_indices(p)
            .any(|(i, _)| text[i + p.len()..].starts_with(suffix))
    }) || (suffix == "d" && name.starts_with("vite") && text.contains("typecheck"))
}

/// `x` when the file name of `path` is `<name>.test-x.<ext>` or
/// `<name>.spec-x.<ext>` (`x` a word: letters, digits, `_`).
pub(super) fn custom_marker(path: &str) -> Option<&str> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let parts: Vec<&str> = file.split('.').collect();
    if parts.len() < 3 {
        return None;
    }
    parts[1..parts.len() - 1].iter().find_map(|p| {
        let x = p
            .strip_prefix("test-")
            .or_else(|| p.strip_prefix("spec-"))?;
        (!x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some(x)
    })
}

fn import_statement(node: Node, src: &str, out: &mut ImportScan) {
    let Some(spec) = node
        .child_by_field_name("source")
        .map(|s| unquote(text(s, src)))
    else {
        // `import x = require('y')`.
        for child in named_children(node) {
            if child.kind() == "import_require_clause" {
                let local = named_children(child)
                    .into_iter()
                    .find(|n| n.kind() == "identifier");
                let source = child.child_by_field_name("source");
                if let (Some(local), Some(source)) = (local, source) {
                    out.imports.push(Import::Namespace {
                        local: text(local, src).to_string(),
                        spec: unquote(text(source, src)),
                    });
                }
            }
        }
        return;
    };
    let Some(clause) = named_children(node)
        .into_iter()
        .find(|n| n.kind() == "import_clause")
    else {
        out.imports.push(Import::SideEffect { spec });
        return;
    };
    for part in named_children(clause) {
        match part.kind() {
            "identifier" => out.imports.push(Import::Named {
                local: text(part, src).to_string(),
                spec: spec.clone(),
                name: "default".to_string(),
            }),
            "namespace_import" => {
                if let Some(id) = named_children(part)
                    .into_iter()
                    .find(|n| n.kind() == "identifier")
                {
                    out.imports.push(Import::Namespace {
                        local: text(id, src).to_string(),
                        spec: spec.clone(),
                    });
                }
            }
            "named_imports" => {
                for spec_node in named_children(part) {
                    if spec_node.kind() != "import_specifier" {
                        continue;
                    }
                    let Some(name) = field_text(spec_node, "name", src) else {
                        continue;
                    };
                    let local = field_text(spec_node, "alias", src).unwrap_or(name);
                    out.imports.push(Import::Named {
                        local: local.to_string(),
                        spec: spec.clone(),
                        name: unquote(name),
                    });
                }
            }
            _ => {}
        }
    }
}

/// Record re-exports and export aliases. Returns whether `node` is only an
/// export list (`export { a }`, `export ... from`), whose identifiers are
/// not uses.
fn export_statement(node: Node, src: &str, out: &mut ImportScan) -> bool {
    let source = node
        .child_by_field_name("source")
        .map(|s| unquote(text(s, src)));
    let clause = named_children(node)
        .into_iter()
        .find(|n| n.kind() == "export_clause");
    let mut cursor = node.walk();
    let is_default = node.children(&mut cursor).any(|c| c.kind() == "default");

    if let Some(spec) = source {
        match clause {
            Some(clause) => {
                for (name, exported) in export_specifiers(clause, src) {
                    out.imports.push(Import::ReExport {
                        exported,
                        spec: spec.clone(),
                        name,
                    });
                }
            }
            None => {
                let ns = named_children(node)
                    .into_iter()
                    .find(|n| n.kind() == "namespace_export");
                match ns.and_then(|ns| named_children(ns).into_iter().next()) {
                    // `export * as ns from 'x'`: a namespace bound and exported.
                    Some(id) => out.imports.push(Import::Namespace {
                        local: unquote(text(id, src)),
                        spec,
                    }),
                    None => out.imports.push(Import::ReExportAll { spec }),
                }
            }
        }
        return true;
    }
    if let Some(clause) = clause {
        for (local, exported) in export_specifiers(clause, src) {
            out.imports.push(Import::Alias { exported, local });
        }
        // `export { a }` names what is exported; it doesn't use `a`.
        return true;
    } else if is_default {
        // `export default foo` / `export default function foo() {}`.
        let target = node
            .child_by_field_name("declaration")
            .or_else(|| node.child_by_field_name("value"));
        let local = target.and_then(|t| match t.kind() {
            "identifier" => Some(text(t, src)),
            _ => field_text(t, "name", src),
        });
        if let Some(local) = local {
            out.imports.push(Import::Alias {
                exported: "default".to_string(),
                local: local.to_string(),
            });
        }
    }
    false
}

/// `(name, exported)` pairs of an `export { a as b }` clause.
fn export_specifiers(clause: Node, src: &str) -> Vec<(String, String)> {
    named_children(clause)
        .into_iter()
        .filter(|n| n.kind() == "export_specifier")
        .filter_map(|n| {
            let name = unquote(field_text(n, "name", src)?);
            let exported = field_text(n, "alias", src).map_or_else(|| name.clone(), unquote);
            Some((name, exported))
        })
        .collect()
}

/// The object and member of `obj["member"]`; [`ANY_MEMBER`] for `obj[key]`.
fn subscript<'s>(node: Node, src: &'s str) -> Option<(&'s str, String)> {
    let object = node.child_by_field_name("object")?;
    let index = node.child_by_field_name("index")?;
    let member = match index.kind() {
        "string" => unquote(text(index, src)),
        _ => ANY_MEMBER.to_string(),
    };
    (object.kind() == "identifier").then(|| (text(object, src), member))
}

/// Link `ns["f"]` and `ns[key]` on a namespace `ns`. A string is no
/// reference, so next to `ns.g` only `g` would be linked. The member becomes
/// a second binding of `ns`: its users depend on `f` too, or on the whole
/// module for a computed key (no module exports [`ANY_MEMBER`]). The
/// namespace binding stays, so this only ever adds dependencies.
fn subscript_members(subscripts: &[(&str, String)], out: &mut ImportScan) {
    let mut added = Vec::new();
    for import in &out.imports {
        let Import::Namespace { local, spec } = import else {
            continue;
        };
        for (_, name) in subscripts.iter().filter(|(object, _)| object == local) {
            let member = Import::Named {
                local: local.clone(),
                spec: spec.clone(),
                name: name.clone(),
            };
            if !added.contains(&member) {
                added.push(member);
            }
        }
    }
    out.imports.extend(added);
}

/// `const x = require('y')` and `const { a, b: c, d = e, ...rest } =
/// require('y')`. Records the byte ranges that bind names; default values,
/// nested patterns and computed keys hold ordinary code, so they stay out of
/// the ranges and go on `stack`.
fn require_declarator<'t>(
    node: Node<'t>,
    src: &str,
    out: &mut ImportScan,
    stack: &mut Vec<Node<'t>>,
) -> bool {
    let Some(spec) = node
        .child_by_field_name("value")
        .and_then(|v| required_spec(v, src))
    else {
        return false;
    };
    let Some(name) = node.child_by_field_name("name") else {
        return false;
    };
    let mut start = node.start_byte();
    match name.kind() {
        "identifier" => out.imports.push(Import::Namespace {
            local: text(name, src).to_string(),
            spec,
        }),
        "object_pattern" => {
            for prop in named_children(name) {
                let (key, mut target) = match prop.kind() {
                    "comment" => continue,
                    "pair_pattern" => (
                        prop.child_by_field_name("key"),
                        prop.child_by_field_name("value"),
                    ),
                    _ => (None, Some(prop)),
                };
                // The part of `prop` that is code, not a name being bound.
                let mut code = None;
                if let Some(t) = target.filter(|t| {
                    matches!(t.kind(), "object_assignment_pattern" | "assignment_pattern")
                }) {
                    target = t.child_by_field_name("left");
                    code = t.child_by_field_name("right");
                }
                let rest = target
                    .filter(|t| t.kind() == "rest_pattern")
                    .and_then(|t| t.named_child(0));
                let key = key.or(target);
                out.imports.push(match (key, target, rest) {
                    // The other exports, as an object.
                    (_, _, Some(rest)) if rest.kind() == "identifier" => Import::Namespace {
                        local: text(rest, src).to_string(),
                        spec: spec.clone(),
                    },
                    (Some(key), Some(target), None)
                        if key.kind() != "computed_property_name"
                            && matches!(
                                target.kind(),
                                "identifier" | "shorthand_property_identifier_pattern"
                            ) =>
                    {
                        Import::Named {
                            local: text(target, src).to_string(),
                            spec: spec.clone(),
                            name: unquote(text(key, src)),
                        }
                    }
                    // A nested pattern or a computed key.
                    _ => {
                        code = Some(prop);
                        Import::Opaque { spec: spec.clone() }
                    }
                });
                if let Some(code) = code {
                    out.ranges.push(start..code.start_byte());
                    start = code.end_byte();
                    stack.push(code);
                }
            }
        }
        _ => out.imports.push(Import::Opaque { spec }),
    }
    out.ranges.push(start..node.end_byte());
    true
}

/// The specifier of `require('x')` or `import('x')` with a literal argument.
fn required_spec(call: Node, src: &str) -> Option<String> {
    if call.kind() != "call_expression" {
        return None;
    }
    let func = call.child_by_field_name("function")?;
    let is_loader = match func.kind() {
        "import" => true,
        "identifier" => text(func, src) == "require",
        _ => false,
    };
    if !is_loader {
        return None;
    }
    let args = call.child_by_field_name("arguments")?;
    let arg = args.named_child(0)?;
    (arg.kind() == "string").then(|| unquote(text(arg, src)))
}

/// The directory part of a repo-relative path (`""` at the root).
pub(super) fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

pub(super) fn join(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else if rel.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

/// Collapse `.` and `..` components; `None` if the path escapes the root.
pub(super) fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}
