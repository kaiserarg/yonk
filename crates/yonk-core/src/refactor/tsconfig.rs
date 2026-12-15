//! `tsconfig.json` / `jsconfig.json` loading for [`super::Project`]: the
//! options that decide how a bare specifier resolves (`baseUrl`, `paths`),
//! with `extends` followed, and the `files` / `include` / `exclude` and
//! `references` that decide which project owns a file.
//!
//! As tsc does:
//! - `extends` (a string or, since TypeScript 5.0, an array, later entries
//!   winning) inherits `compilerOptions`, `files`, `include` and `exclude`;
//!   the config's own values replace inherited ones whole. Relative values
//!   stay relative to the config that wrote them, and `${configDir}` names
//!   the directory of the config being resolved.
//! - `paths` substitutions are relative to `baseUrl` when one is set,
//!   else to the config that wrote `paths`.
//! - `references` are not inherited.
//!
//! Everything is best effort and never panics on a malformed config: one
//! that does not parse is ignored, an `extends` target that is not among
//! the files is skipped, and a config whose `extends` chain loops or runs
//! deeper than [`MAX_EXTENDS_DEPTH`] is dropped (tsc rejects it too). No
//! file is read here: only the files [`super::Project::from_files`] got.

use std::collections::HashMap;

use super::super::scan::{dir_of, join};
use super::super::SourceFile;

/// How deep an `extends` chain may go before the config is dropped.
pub(super) const MAX_EXTENDS_DEPTH: usize = 16;

/// How many projects a `references` search visits at most.
pub(super) const MAX_REFERENCED: usize = 64;

/// A `paths` substitution: `(directory, relative template)`.
pub(super) type Substitution = (String, String);

/// One config, `extends` followed, its paths resolved to repository paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TsConfig {
    /// Path of the config file.
    pub(super) path: String,
    /// Directory of the config file.
    pub(super) dir: String,
    /// `baseUrl`, as a repository path.
    pub(super) base_url: Option<String>,
    /// `paths` patterns and their substitutions, in file order. Each
    /// substitution is `(directory, relative template)`: the `*` is filled
    /// in before joining, as tsc does.
    pub(super) paths: Vec<(String, Vec<Substitution>)>,
    /// `files`, as repository paths.
    files: Option<Vec<String>>,
    /// `include` patterns, as repository globs.
    include: Option<Vec<String>>,
    /// `exclude` patterns, as repository globs.
    exclude: Vec<String>,
    /// Paths of the configs named by `references`.
    pub(super) references: Vec<String>,
    /// `tsconfig.json` rather than `jsconfig.json` (preferred when a
    /// directory has both).
    pub(super) ts: bool,
    /// Named `tsconfig.json` / `jsconfig.json`, so tsc finds it by walking
    /// up from a source file (other configs are reached only through
    /// `references`).
    pub(super) discoverable: bool,
}

impl TsConfig {
    /// Whether this project's `files` / `include` / `exclude` take in
    /// `file`. Without `files` and `include`, everything below the config.
    pub(super) fn owns(&self, file: &str) -> bool {
        if self
            .files
            .as_ref()
            .is_some_and(|fs| fs.iter().any(|f| f == file))
        {
            return true;
        }
        let included = match (&self.include, &self.files) {
            (Some(inc), _) => inc.iter().any(|p| include_matches(p, file)),
            (None, Some(_)) => false,
            (None, None) => super::is_within(dir_of(file), &self.dir),
        };
        included && !self.exclude.iter().any(|p| exclude_matches(p, file))
    }
}

/// Every config tsc could use, from the files given: each `tsconfig.json`
/// / `jsconfig.json`, and each config a `references` entry reaches.
pub(super) fn load(files: &[SourceFile]) -> Vec<TsConfig> {
    let mut l = Loader {
        texts: files
            .iter()
            .filter(|f| f.path.ends_with(".json"))
            .map(|f| (f.path, f.text))
            .collect(),
        raw: HashMap::new(),
        layers: HashMap::new(),
    };
    let mut queue: Vec<String> = files
        .iter()
        .filter(|f| is_discoverable(f.path))
        .map(|f| f.path.to_string())
        .collect();
    let mut out: Vec<TsConfig> = Vec::new();
    let mut i = 0;
    while i < queue.len() {
        let path = queue[i].clone();
        i += 1;
        if out.iter().any(|tc| tc.path == path) {
            continue;
        }
        if let Some(tc) = l.effective(&path) {
            for r in &tc.references {
                if !queue.contains(r) {
                    queue.push(r.clone());
                }
            }
            out.push(tc);
        }
    }
    out
}

fn is_discoverable(path: &str) -> bool {
    matches!(
        path.rsplit('/').next(),
        Some("tsconfig.json" | "jsconfig.json")
    )
}

/// A value and the directory of the config that wrote it.
#[derive(Debug, Clone)]
struct Located<T> {
    dir: String,
    value: T,
}

/// A `paths` pattern and its substitutions, as written.
type RawPath = (String, Vec<String>);

/// The options `extends` passes on.
#[derive(Debug, Clone, Default)]
struct Layer {
    base_url: Option<Located<String>>,
    paths: Option<Located<Vec<RawPath>>>,
    files: Option<Located<Vec<String>>>,
    include: Option<Located<Vec<String>>>,
    exclude: Option<Located<Vec<String>>>,
}

impl Layer {
    /// `top`'s options replace this layer's, one option at a time.
    fn overlay(&mut self, top: &Layer) {
        fn set<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
            if src.is_some() {
                dst.clone_from(src);
            }
        }
        set(&mut self.base_url, &top.base_url);
        set(&mut self.paths, &top.paths);
        set(&mut self.files, &top.files);
        set(&mut self.include, &top.include);
        set(&mut self.exclude, &top.exclude);
    }
}

/// One config file as written, before `extends` is followed.
#[derive(Debug, Clone)]
struct Raw {
    dir: String,
    extends: Vec<String>,
    references: Vec<String>,
    own: Layer,
}

/// Why an `extends` target gives no layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chain {
    /// Not among the files, or does not parse: skipped.
    Missing,
    /// The chain loops or is too deep: the config that started it is
    /// dropped.
    Broken,
}

struct Loader<'a> {
    texts: HashMap<&'a str, &'a str>,
    raw: HashMap<String, Option<Raw>>,
    /// The merged layer of each config, `extends` followed.
    layers: HashMap<String, Result<Layer, Chain>>,
}

impl Loader<'_> {
    fn raw(&mut self, path: &str) -> Option<Raw> {
        if let Some(r) = self.raw.get(path) {
            return r.clone();
        }
        let r = self
            .texts
            .get(path)
            .and_then(|text| parse_raw(dir_of(path), text));
        self.raw.insert(path.to_string(), r.clone());
        r
    }

    /// The config at `path`, `extends` followed and resolved.
    fn effective(&mut self, path: &str) -> Option<TsConfig> {
        let raw = self.raw(path)?;
        let layer = self.layer(path, &mut Vec::new()).ok()?;
        let leaf = raw.dir.as_str();
        let rel = |l: &Located<String>| resolve(&l.dir, leaf, &l.value);
        let globs = |l: &Option<Located<Vec<String>>>| {
            l.as_ref().map(|l| {
                l.value
                    .iter()
                    .filter_map(|v| resolve(&l.dir, leaf, v))
                    .collect::<Vec<_>>()
            })
        };
        // A `baseUrl` that climbs out of the repository is unusable;
        // drop the config rather than guess.
        let base_url = match &layer.base_url {
            Some(b) => Some(rel(b)?),
            None => None,
        };
        let paths = layer
            .paths
            .as_ref()
            .map(|l| {
                let root = base_url.as_deref().unwrap_or(&l.dir);
                l.value
                    .iter()
                    .map(|(pat, subs)| {
                        let subs = subs
                            .iter()
                            .map(|s| match s.strip_prefix("${configDir}") {
                                Some(rest) => {
                                    (leaf.to_string(), rest.trim_start_matches('/').to_string())
                                }
                                None => (root.to_string(), s.clone()),
                            })
                            .collect();
                        (pat.clone(), subs)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let references = raw
            .references
            .iter()
            .filter_map(|r| self.reference_target(leaf, r))
            .collect();
        Some(TsConfig {
            path: path.to_string(),
            dir: leaf.to_string(),
            base_url,
            paths,
            files: globs(&layer.files),
            include: globs(&layer.include),
            exclude: globs(&layer.exclude).unwrap_or_default(),
            references,
            ts: !path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .starts_with("jsconfig"),
            discoverable: is_discoverable(path),
        })
    }

    /// The merged layer of `path`: its bases in order, then its own.
    fn layer(&mut self, path: &str, stack: &mut Vec<String>) -> Result<Layer, Chain> {
        if let Some(l) = self.layers.get(path) {
            return l.clone();
        }
        if stack.iter().any(|p| p == path) {
            return Err(Chain::Broken);
        }
        if stack.len() >= MAX_EXTENDS_DEPTH {
            return Err(Chain::Broken);
        }
        let Some(raw) = self.raw(path) else {
            return Err(Chain::Missing);
        };
        stack.push(path.to_string());
        let mut merged = Layer::default();
        let mut result = Ok(());
        for ext in &raw.extends {
            let Some(base) = self.extends_target(&raw.dir, ext) else {
                continue;
            };
            match self.layer(&base, stack) {
                Ok(l) => merged.overlay(&l),
                Err(Chain::Missing) => {}
                Err(Chain::Broken) => {
                    result = Err(Chain::Broken);
                    break;
                }
            }
        }
        stack.pop();
        let out = result.map(|()| {
            merged.overlay(&raw.own);
            merged
        });
        // Only successes are stored: a depth failure depends on where the
        // chain started, and a failure returns at its first broken base,
        // so recomputing one costs at most one chain.
        if out.is_ok() {
            self.layers.insert(path.to_string(), out.clone());
        }
        out
    }

    /// The config file an `extends` value names: the first of
    /// [`extends_candidates`] that was given.
    fn extends_target(&self, dir: &str, ext: &str) -> Option<String> {
        extends_candidates(dir, ext)
            .into_iter()
            .find(|c| self.texts.contains_key(c.as_str()))
    }

    /// The config file a `references` entry names: the first of
    /// [`reference_candidates`] that was given.
    fn reference_target(&self, dir: &str, r: &str) -> Option<String> {
        reference_candidates(dir, r)
            .into_iter()
            .find(|c| self.texts.contains_key(c.as_str()))
    }
}

/// The files an `extends` value in a config in `dir` may name, in the
/// order tsc tries them: a relative path (with `.json` optional, or a
/// directory holding a `tsconfig.json`), or a package's config under a
/// `node_modules` directory at or above `dir`.
fn extends_candidates(dir: &str, ext: &str) -> Vec<String> {
    let mut cands = Vec::new();
    let mut push = |base: Option<String>| {
        if let Some(b) = base {
            let bare = !b.ends_with(".json");
            cands.push(b.clone());
            if bare {
                cands.push(format!("{b}.json"));
                cands.push(format!("{b}/tsconfig.json"));
            }
        }
    };
    if ext.starts_with("./") || ext.starts_with("../") || ext == "." || ext == ".." {
        push(join(dir, ext));
    } else if !ext.starts_with('/') && !ext.is_empty() {
        let mut d = Some(dir);
        while let Some(cur) = d {
            push(join(cur, &format!("node_modules/{ext}")));
            d = (!cur.is_empty()).then(|| dir_of(cur));
        }
    }
    cands
}

/// The files a `references` entry in a config in `dir` may name: a config
/// file, or a directory holding a `tsconfig.json`.
fn reference_candidates(dir: &str, r: &str) -> Vec<String> {
    let Some(p) = join(dir, r) else {
        return Vec::new();
    };
    let mut cands = Vec::with_capacity(2);
    if p.ends_with(".json") {
        cands.push(p.clone());
    }
    if let Some(t) = join(&p, "tsconfig.json") {
        cands.push(t);
    }
    cands
}

/// For each `extends` and `references` entry of the config at `path`, the
/// repository paths it may name, in the order tsc tries them (the first
/// that exists wins). Empty when `text` does not parse. A caller that
/// reads files from disk uses this to find bases with any file name.
pub(crate) fn linked_configs(path: &str, text: &str) -> Vec<Vec<String>> {
    let dir = dir_of(path);
    let Some(raw) = parse_raw(dir, text) else {
        return Vec::new();
    };
    raw.extends
        .iter()
        .map(|e| extends_candidates(dir, e))
        .chain(raw.references.iter().map(|r| reference_candidates(dir, r)))
        .filter(|c| !c.is_empty())
        .collect()
}

/// `value` from the config in `def_dir`, as a repository path:
/// `${configDir}` is the directory of the config being resolved.
fn resolve(def_dir: &str, leaf_dir: &str, value: &str) -> Option<String> {
    match value.strip_prefix("${configDir}") {
        Some(rest) => join(leaf_dir, rest.trim_start_matches('/')),
        None if value.starts_with('/') => None,
        None => join(def_dir, value),
    }
}

fn parse_raw(dir: &str, text: &str) -> Option<Raw> {
    let v: serde_json::Value = serde_json::from_str(&super::strip_jsonc(text)).ok()?;
    let v = v.as_object()?;
    fn located<T>(dir: &str, value: T) -> Located<T> {
        Located {
            dir: dir.to_string(),
            value,
        }
    }
    let strings = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut own = Layer::default();
    if let Some(opts) = v.get("compilerOptions").and_then(|o| o.as_object()) {
        if let Some(b) = opts.get("baseUrl") {
            own.base_url = Some(located(dir, b.as_str()?.to_string()));
        }
        own.paths = opts.get("paths").and_then(|p| p.as_object()).map(|m| {
            located(
                dir,
                m.iter()
                    .filter(|(pat, _)| pat.matches('*').count() <= 1)
                    .map(|(pat, subs)| {
                        let subs = strings(subs)
                            .into_iter()
                            .filter(|s| s.matches('*').count() <= 1 && !s.starts_with('/'))
                            .collect();
                        (pat.clone(), subs)
                    })
                    .collect(),
            )
        });
    }
    let list = |key: &str| {
        v.get(key)
            .filter(|x| x.is_array())
            .map(|x| located(dir, strings(x)))
    };
    own.files = list("files");
    own.include = list("include");
    own.exclude = list("exclude");
    let extends = match v.get("extends") {
        Some(serde_json::Value::String(s)) => vec![s.clone()],
        Some(a @ serde_json::Value::Array(_)) => strings(a),
        _ => Vec::new(),
    };
    let references = v
        .get("references")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|r| r.get("path")?.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(Raw {
        dir: dir.to_string(),
        extends,
        references,
        own,
    })
}

/// An `include` pattern: a path glob, or a directory (no wildcard and no
/// extension in its last segment) taking in everything below it.
fn include_matches(pattern: &str, file: &str) -> bool {
    let last = pattern.rsplit('/').next().unwrap_or(pattern);
    if last.contains(['*', '?']) || last.contains('.') {
        glob(pattern, file)
    } else {
        super::is_within(dir_of(file), pattern)
    }
}

/// An `exclude` pattern matches the file or one of its directories.
fn exclude_matches(pattern: &str, file: &str) -> bool {
    let mut p = Some(file);
    while let Some(cur) = p {
        if glob(pattern, cur) {
            return true;
        }
        p = (!cur.is_empty()).then(|| dir_of(cur));
    }
    false
}

/// A `/`-separated glob: `**` is any number of directories, `*` and `?`
/// match within one segment. Linear in pattern times path segments.
fn glob(pattern: &str, path: &str) -> bool {
    let pat: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // ok[j]: pat[i..] matches segs[j..], filled from the end.
    let mut ok = vec![false; segs.len() + 1];
    ok[segs.len()] = true;
    for p in pat.iter().rev() {
        let mut next = vec![false; segs.len() + 1];
        for j in (0..=segs.len()).rev() {
            next[j] = if *p == "**" {
                ok[j] || (j < segs.len() && next[j + 1])
            } else {
                j < segs.len() && ok[j + 1] && segment_matches(p, segs[j])
            };
        }
        ok = next;
    }
    ok[0]
}

/// One segment against `*` / `?` wildcards.
fn segment_matches(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let s: Vec<char> = s.chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < s.len() {
        if i < p.len() && (p[i] == '?' || p[i] == s[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}
