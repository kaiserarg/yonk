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

impl super::Project {
    /// The paths [`ts_resolve`](super::Project::ts_resolve) tries, in order,
    /// whether they exist or not: a caller that knows other files than
    /// modules checks them. Both must pick the same `paths` pattern.
    pub(crate) fn ts_targets(&self, importer: &str, spec: &str) -> Vec<String> {
        let Some(tc) = self.tsconfig_for(importer) else {
            return Vec::new();
        };
        // An exact pattern beats every wildcard, then the longest prefix
        // does; the first of equals.
        let mut best: Option<(usize, &str, &[Substitution])> = None;
        for (pattern, subs) in &tc.paths {
            let (rank, star) = match pattern.split_once('*') {
                None if pattern == spec => (usize::MAX, ""),
                None => continue,
                Some((pre, suf)) => {
                    let rest = spec.strip_prefix(pre);
                    match rest.and_then(|rest| rest.strip_suffix(suf)) {
                        Some(star) => (pre.len(), star),
                        None => continue,
                    }
                }
            };
            if best.map_or(true, |(r, _, _)| rank > r) {
                best = Some((rank, star, subs));
            }
        }
        if let Some((_, star, subs)) = best {
            return subs
                .iter()
                .filter_map(|(root, s)| join(root, &s.replacen('*', star, 1)))
                .collect();
        }
        let base = tc.base_url.as_deref();
        base.and_then(|b| join(b, spec)).into_iter().collect()
    }

    /// Whether the config at `path` was loaded: it parses, and its
    /// `extends` chain ends.
    pub(crate) fn has_tsconfig(&self, path: &str) -> bool {
        self.tsconfigs.iter().any(|tc| tc.path == path)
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
    /// The merged layer of each config, `extends` followed, and how many
    /// configs its longest chain holds (itself included).
    layers: HashMap<String, (Layer, usize)>,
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
        let (layer, _) = self.layer(path, &mut Vec::new()).ok()?;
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

    /// The merged layer of `path`: its bases in order, then its own; and
    /// the length of its longest chain. `stack` holds the configs that led
    /// here.
    fn layer(&mut self, path: &str, stack: &mut Vec<String>) -> Result<(Layer, usize), Chain> {
        if let Some((layer, height)) = self.layers.get(path) {
            // The limit counts from the config that started the chain, so
            // a stored layer can still be too deep for this one.
            if stack.len() + height > MAX_EXTENDS_DEPTH {
                return Err(Chain::Broken);
            }
            return Ok((layer.clone(), *height));
        }
        if stack.iter().any(|p| p == path) {
            return Err(Chain::Broken);
        }
        // Before the depth check: a base that does not parse is skipped at
        // any depth.
        let Some(raw) = self.raw(path) else {
            return Err(Chain::Missing);
        };
        if stack.len() >= MAX_EXTENDS_DEPTH {
            return Err(Chain::Broken);
        }
        stack.push(path.to_string());
        let mut merged = Layer::default();
        let mut height = 1;
        let mut result = Ok(());
        for ext in &raw.extends {
            let Some(base) = self.extends_target(&raw.dir, ext) else {
                continue;
            };
            match self.layer(&base, stack) {
                Ok((l, h)) => {
                    merged.overlay(&l);
                    height = height.max(h + 1);
                }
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
            (merged, height)
        });
        // Only successes are stored: a depth failure depends on where the
        // chain started, and a failure returns at its first broken base,
        // so recomputing one costs at most one chain.
        if let Ok(done) = &out {
            self.layers.insert(path.to_string(), done.clone());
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
            // The repository root itself, which can only be a directory.
            if b.is_empty() {
                cands.push("tsconfig.json".to_string());
                return;
            }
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
    // tsc accepts a byte order mark; serde_json does not.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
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

/// Generated config trees against a direct model of the options, plus
/// damaged configs and deep chains.
#[cfg(test)]
mod property_tests {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::{
        prelude::*,
        sample::{select, subsequence, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };

    use super::super::Project;
    use super::*;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    const PATHS: [&str; 7] = [
        "tsconfig.json",
        "jsconfig.json",
        "app/tsconfig.json",
        "app/tsconfig.base.json",
        "app/web/tsconfig.json",
        "config/base.json",
        PACKAGE,
    ];
    const PACKAGE: &str = "node_modules/@org/cfg/base.json";

    /// Source files whose owner is checked.
    const PROBES: [&str; 12] = [
        "main.ts",
        "main.test.ts",
        "src/lib.ts",
        "src/deep/x.test.ts",
        "app/main.ts",
        "app/src/lib.ts",
        "app/src/deep/a.test.ts",
        "app/web/main.ts",
        "app/web/src/page.tsx",
        "shared/util.ts",
        "config/src/lib.ts",
        "node_modules/@org/cfg/src/i.ts",
    ];

    // ---- The generated configs ------------------------------------------

    /// An `extends` or `references` entry.
    #[derive(Debug, Clone)]
    enum Link {
        /// A generated config, and which of its spellings to write.
        To(usize, usize),
        Missing(&'static str),
    }

    /// The shape of a `files` / `include` / `exclude` entry.
    #[derive(Debug, Clone, Copy)]
    enum Shape {
        /// `d`
        Dir,
        /// `d/**/*`
        All,
        /// `d/*.ts`
        Direct,
        /// `d/**/*.test.ts`
        Tests,
        /// A file, named by the entry's path itself.
        Exact,
    }

    #[derive(Debug, Clone)]
    struct Entry {
        /// `""`, `../` or `${configDir}/`.
        prefix: &'static str,
        /// The directory, or the file of [`Shape::Exact`].
        path: &'static str,
        shape: Shape,
    }

    type Paths = Vec<(&'static str, Vec<&'static str>)>;

    #[derive(Debug, Clone)]
    struct Spec {
        path: &'static str,
        extends: Vec<Link>,
        /// Write a single `extends` as an array too.
        array: bool,
        base_url: Option<&'static str>,
        paths: Option<Paths>,
        files: Option<Vec<Entry>>,
        include: Option<Vec<Entry>>,
        exclude: Option<Vec<Entry>>,
        references: Option<Vec<Link>>,
        comments: bool,
        trailing: bool,
        bom: bool,
    }

    /// `n` configs; `rising` says which way most `extends` point, so that
    /// most chains end, while any config (itself too) stays possible.
    fn extends_link(i: usize, n: usize, rising: bool) -> BoxedStrategy<Link> {
        let ahead: Vec<usize> = if rising { i + 1..n } else { 0..i }.collect();
        let missing = select(vec![
            "./missing.json",
            "../nope",
            "@org/none/base.json",
            "/abs.json",
            "../../../../../up.json",
        ])
        .prop_map(Link::Missing);
        let any = (0..n, 0usize..3).prop_map(|(t, s)| Link::To(t, s));
        if ahead.is_empty() {
            prop_oneof![3 => missing, 1 => any].boxed()
        } else {
            let ahead = (select(ahead), 0usize..3).prop_map(|(t, s)| Link::To(t, s));
            prop_oneof![8 => ahead, 2 => missing, 1 => any].boxed()
        }
    }

    fn reference(n: usize) -> impl Strategy<Value = Link> {
        prop_oneof![
            5 => (0..n, 0usize..3).prop_map(|(t, s)| Link::To(t, s)),
            1 => select(vec!["./nope", "./nope.json", "../../../../../up"]).prop_map(Link::Missing),
        ]
    }

    fn prefix() -> impl Strategy<Value = &'static str> {
        prop_oneof![4 => Just(""), 1 => Just("../"), 1 => Just("${configDir}/")]
    }

    fn file_entry() -> impl Strategy<Value = Entry> {
        let path = select(vec!["main.ts", "src/lib.ts", "shared/util.ts"]);
        (prefix(), path).prop_map(|(prefix, path)| Entry {
            prefix,
            path,
            shape: Shape::Exact,
        })
    }

    fn glob_entry() -> impl Strategy<Value = Entry> {
        let shape = select(vec![Shape::Dir, Shape::All, Shape::Direct, Shape::Tests]);
        let dir = select(vec!["", "src", "src/deep", "web", "shared"]);
        prop_oneof![
            1 => file_entry(),
            5 => (prefix(), dir, shape).prop_map(|(prefix, path, shape)| Entry {
                prefix,
                path,
                shape,
            }),
        ]
    }

    fn paths() -> impl Strategy<Value = Paths> {
        let keys = subsequence(vec!["@/*", "~/*", "lib", "@x/*-y", "a*b*"], 0..=3);
        let subs = select(vec![
            "src/*",
            "./src/*",
            "../shared/*",
            "src/lib.ts",
            "${configDir}/gen/*",
            "/abs/*",
        ]);
        keys.prop_flat_map(move |keys| {
            let n = keys.len();
            prop::collection::vec(prop::collection::vec(subs.clone(), 0..3), n)
                .prop_map(move |subs| keys.iter().copied().zip(subs).collect())
        })
    }

    fn spec(path: &'static str, i: usize, n: usize, rising: bool) -> impl Strategy<Value = Spec> {
        let extends = prop_oneof![
            1 => Just(Vec::new()),
            3 => prop::collection::vec(extends_link(i, n, rising), 1..=3),
        ];
        let base_url = prop_oneof![
            10 => Just(None),
            8 => select(vec![".", "src", "${configDir}/src"]).prop_map(Some),
            1 => Just(Some("..")),
            1 => Just(Some("../../..")),
        ];
        let list = || prop::option::weighted(0.4, prop::collection::vec(glob_entry(), 0..3));
        (
            (extends, any::<bool>()),
            base_url,
            prop::option::of(paths()),
            prop::option::weighted(0.2, prop::collection::vec(file_entry(), 0..3)),
            list(),
            list(),
            prop::option::weighted(0.75, prop::collection::vec(reference(n), 0..4)),
            (any::<bool>(), any::<bool>(), prop::bool::weighted(0.1)),
        )
            .prop_map(
                move |(
                    (extends, array),
                    base_url,
                    paths,
                    files,
                    include,
                    exclude,
                    references,
                    style,
                )| Spec {
                    path,
                    array: array || extends.len() > 1,
                    extends,
                    base_url,
                    paths,
                    files,
                    include,
                    exclude,
                    references,
                    comments: style.0,
                    trailing: style.1,
                    bom: style.2,
                },
            )
    }

    /// 1 to 4 configs, and an order to pass them in.
    fn tree() -> impl Strategy<Value = (Vec<Spec>, Vec<usize>)> {
        (subsequence(PATHS.to_vec(), 1..=4), any::<bool>()).prop_flat_map(|(paths, rising)| {
            let n = paths.len();
            let specs: Vec<_> = paths
                .into_iter()
                .enumerate()
                .map(|(i, p)| spec(p, i, n, rising))
                .collect();
            (specs, Just((0..n).collect::<Vec<_>>()).prop_shuffle())
        })
    }

    // ---- Rendering ------------------------------------------------------

    /// `to` as a path relative to `dir`, starting with `./` or `../`.
    fn relative(dir: &str, to: &str) -> String {
        let from: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
        let to: Vec<&str> = to.split('/').collect();
        let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
        let ups = "../".repeat(from.len() - same);
        let start = if ups.is_empty() { "./" } else { &ups };
        format!("{start}{}", to[same..].join("/"))
    }

    impl Spec {
        fn extends_text(&self, link: &Link, specs: &[Spec]) -> String {
            let (to, spelling) = match link {
                Link::Missing(s) => return s.to_string(),
                Link::To(t, s) => (specs[*t].path, *s),
            };
            let dir = dir_of(self.path);
            let full = if to == PACKAGE {
                "@org/cfg/base.json".to_string()
            } else {
                relative(dir, to)
            };
            match spelling {
                0 => full,
                1 => full.trim_end_matches(".json").to_string(),
                _ if full == "./tsconfig.json" => ".".into(),
                _ if full == "../tsconfig.json" => "..".into(),
                _ => full,
            }
        }

        fn reference_text(&self, link: &Link, specs: &[Spec]) -> String {
            match link {
                Link::Missing(s) => s.to_string(),
                Link::To(t, s) => {
                    let full = relative(dir_of(self.path), specs[*t].path);
                    match full.strip_suffix("/tsconfig.json") {
                        Some(dir) if *s > 0 => dir.to_string(),
                        _ => full,
                    }
                }
            }
        }

        /// `items` between brackets, in this config's style.
        fn block(&self, open: char, items: &[String], close: char) -> String {
            let mut s = String::from(open);
            for (i, item) in items.iter().enumerate() {
                if self.comments {
                    s.push_str(" // it's \"a\", {\n");
                }
                s.push_str(item);
                if self.trailing || i + 1 < items.len() {
                    s.push(',');
                }
            }
            if self.comments {
                s.push_str(" /* , ] \" } */ ");
            }
            s.push(close);
            s
        }

        fn strings<S: AsRef<str>>(&self, items: impl IntoIterator<Item = S>) -> String {
            let items: Vec<String> = items
                .into_iter()
                .map(|s| format!("\"{}\"", s.as_ref()))
                .collect();
            self.block('[', &items, ']')
        }

        fn render(&self, specs: &[Spec]) -> String {
            let mut top = Vec::new();
            let extends: Vec<String> = self
                .extends
                .iter()
                .map(|l| self.extends_text(l, specs))
                .collect();
            match extends.as_slice() {
                [] => {}
                [one] if !self.array => top.push(format!("\"extends\": \"{one}\"")),
                all => top.push(format!("\"extends\": {}", self.strings(all))),
            }
            let mut opts = Vec::new();
            if let Some(b) = self.base_url {
                opts.push(format!("\"baseUrl\": \"{b}\""));
            }
            if let Some(paths) = &self.paths {
                let items: Vec<String> = paths
                    .iter()
                    .map(|(k, subs)| format!("\"{k}\": {}", self.strings(subs)))
                    .collect();
                opts.push(format!("\"paths\": {}", self.block('{', &items, '}')));
            }
            if !opts.is_empty() {
                let opts = self.block('{', &opts, '}');
                top.push(format!("\"compilerOptions\": {opts}"));
            }
            for (key, list) in [
                ("files", &self.files),
                ("include", &self.include),
                ("exclude", &self.exclude),
            ] {
                if let Some(list) = list {
                    let list = self.strings(list.iter().map(Entry::text));
                    top.push(format!("\"{key}\": {list}"));
                }
            }
            if let Some(refs) = &self.references {
                let items: Vec<String> = refs
                    .iter()
                    .map(|l| format!("{{\"path\": \"{}\"}}", self.reference_text(l, specs)))
                    .collect();
                top.push(format!("\"references\": {}", self.block('[', &items, ']')));
            }
            let bom = if self.bom { "\u{feff}" } else { "" };
            format!("{bom}{}", self.block('{', &top, '}'))
        }
    }

    impl Entry {
        fn text(&self) -> String {
            let (dir, pre) = (self.path, self.prefix);
            let below = if dir.is_empty() {
                String::new()
            } else {
                format!("{dir}/")
            };
            match self.shape {
                Shape::Exact => format!("{pre}{dir}"),
                Shape::Dir if dir.is_empty() => format!("{pre}."),
                Shape::Dir => format!("{pre}{dir}"),
                Shape::All => format!("{pre}{below}**/*"),
                Shape::Direct => format!("{pre}{below}*.ts"),
                Shape::Tests => format!("{pre}{below}**/*.test.ts"),
            }
        }
    }

    // ---- The model ------------------------------------------------------

    /// `value` written in `dir`, for the config in `leaf`.
    fn place(dir: &str, leaf: &str, value: &str) -> Option<String> {
        match value.strip_prefix("${configDir}/") {
            Some(rest) => join(leaf, rest),
            None => join(dir, value),
        }
    }

    /// What `file` is called below `dir`, if it is there.
    fn below<'a>(file: &'a str, dir: &str) -> Option<&'a str> {
        if dir.is_empty() {
            return Some(file);
        }
        file.strip_prefix(dir)?.strip_prefix('/')
    }

    struct Model {
        path: &'static str,
        base_url: Option<String>,
        /// Each substitution joined; `None` climbs out of the repository.
        paths: BTreeMap<String, Vec<Option<String>>>,
        references: Vec<&'static str>,
        files: Option<Vec<(String, Shape)>>,
        include: Option<Vec<(String, Shape)>>,
        exclude: Vec<(String, Shape)>,
    }

    /// The configs whose options `i` sees, the strongest last; `None` when
    /// a chain loops.
    fn flatten(specs: &[Spec], i: usize, above: &[usize]) -> Option<Vec<usize>> {
        if above.contains(&i) {
            return None;
        }
        let above = [above, &[i]].concat();
        let mut out = Vec::new();
        for link in &specs[i].extends {
            if let Link::To(t, _) = link {
                out.extend(flatten(specs, *t, &above)?);
            }
        }
        out.push(i);
        Some(out)
    }

    type Seen = BTreeSet<&'static str>;

    impl Model {
        fn new(specs: &[Spec], i: usize, seen: &mut Seen) -> Option<Model> {
            let Some(chain) = flatten(specs, i, &[]) else {
                seen.insert("cycle dropped");
                return None;
            };
            let me = &specs[i];
            let leaf = dir_of(me.path);
            // The strongest config that sets an option.
            let setter = |has: &dyn Fn(&Spec) -> bool| {
                let at = chain.iter().rev().find(|c| has(&specs[**c]))?;
                Some((&specs[*at], *at != i))
            };

            let mut base_url = None;
            if let Some((c, inherited)) = setter(&|c| c.base_url.is_some()) {
                let value = c.base_url?;
                base_url = Some(place(dir_of(c.path), leaf, value)?);
                if inherited {
                    seen.insert("baseUrl from a base");
                    seen.insert("option inherited");
                    if value.starts_with("${configDir}") {
                        seen.insert("${configDir} from a base");
                    }
                }
            }

            let mut paths = BTreeMap::new();
            if let Some((c, inherited)) = setter(&|c| c.paths.is_some()) {
                let root = base_url.as_deref().unwrap_or(dir_of(c.path));
                for (key, subs) in c.paths.iter().flatten() {
                    if *key != "a*b*" {
                        let subs = subs.iter().filter(|s| !s.starts_with('/'));
                        let subs = subs.map(|s| place(root, leaf, s)).collect();
                        paths.insert(key.to_string(), subs);
                    }
                }
                if inherited {
                    seen.insert("option inherited");
                    let mut subs = c.paths.iter().flatten().flat_map(|(_, subs)| subs);
                    if subs.any(|s| s.starts_with("${configDir}")) {
                        seen.insert("${configDir} from a base");
                    }
                }
                // A merge would have kept a key that the winner lacks.
                let lost = |k: &str| !c.paths.iter().flatten().any(|(key, _)| *key == k);
                let all = chain.iter().flat_map(|c| specs[*c].paths.iter().flatten());
                if all.into_iter().any(|(k, _)| lost(k)) {
                    seen.insert("paths replaced");
                }
            }

            let mut list = |get: fn(&Spec) -> &Option<Vec<Entry>>| {
                let (c, inherited) = setter(&|c| get(c).is_some())?;
                let entries = get(c).iter().flatten();
                if inherited {
                    seen.insert("option inherited");
                    if entries.clone().any(|e| e.prefix == "${configDir}/") {
                        seen.insert("${configDir} from a base");
                    }
                }
                Some(
                    entries
                        .filter_map(|e| {
                            let written = format!("{}{}", e.prefix, e.path);
                            Some((place(dir_of(c.path), leaf, &written)?, e.shape))
                        })
                        .collect::<Vec<_>>(),
                )
            };
            let files = list(|c| &c.files);
            let include = list(|c| &c.include);
            let exclude = list(|c| &c.exclude).unwrap_or_default();

            if me.array && !me.extends.is_empty() {
                seen.insert("array extends");
            }
            if me.extends.iter().any(|l| matches!(l, Link::Missing(_))) {
                seen.insert("missing target");
            }
            let references = me.references.iter().flatten();
            Some(Model {
                path: me.path,
                base_url,
                paths,
                references: references
                    .filter_map(|l| match l {
                        Link::To(t, _) => Some(specs[*t].path),
                        Link::Missing(_) => None,
                    })
                    .collect(),
                files,
                include,
                exclude,
            })
        }

        fn owns(&self, file: &str) -> bool {
            let hit = |list: &[(String, Shape)]| {
                list.iter().any(|(at, shape)| match shape {
                    Shape::Exact => file == at,
                    Shape::Dir | Shape::All => below(file, at).is_some(),
                    Shape::Direct => {
                        below(file, at).is_some_and(|f| !f.contains('/') && f.ends_with(".ts"))
                    }
                    Shape::Tests => below(file, at).is_some_and(|f| f.ends_with(".test.ts")),
                })
            };
            if self.files.as_deref().is_some_and(hit) {
                return true;
            }
            let included = match &self.include {
                Some(list) => hit(list),
                None => self.files.is_none() && below(file, dir_of(self.path)).is_some(),
            };
            included && !hit(&self.exclude)
        }

        fn file_name(&self) -> &str {
            self.path.rsplit('/').next().unwrap_or_default()
        }
    }

    /// Every config that loads, by path.
    fn model_load(specs: &[Spec], seen: &mut Seen) -> BTreeMap<&'static str, Model> {
        let mut todo: Vec<&str> = specs.iter().map(|s| s.path).collect();
        todo.retain(|p| p.ends_with("tsconfig.json") || p.ends_with("jsconfig.json"));
        let mut out = BTreeMap::new();
        while let Some(path) = todo.pop() {
            let i = specs.iter().position(|s| s.path == path).unwrap();
            if out.contains_key(path) {
                continue;
            }
            if let Some(m) = Model::new(specs, i, seen) {
                todo.extend(&m.references);
                out.insert(m.path, m);
            }
        }
        out
    }

    /// The config that decides how `file`'s imports resolve.
    fn model_owner(
        loaded: &BTreeMap<&'static str, Model>,
        file: &str,
        seen: &mut Seen,
    ) -> Option<&'static str> {
        // The nearest directory first, and `tsconfig.json` first in it.
        let mut dir = dir_of(file);
        let nearest = loop {
            let at = |name: &str| {
                loaded
                    .values()
                    .find(|m| dir_of(m.path) == dir && m.file_name() == name)
            };
            if let Some(m) = at("tsconfig.json").or_else(|| at("jsconfig.json")) {
                break m;
            }
            if dir.is_empty() {
                return None;
            }
            dir = dir_of(dir);
        };
        let mut level = vec![nearest];
        let mut visited = BTreeSet::from([nearest.path]);
        while !level.is_empty() {
            if let Some(m) = level.iter().find(|m| m.owns(file)) {
                if m.path != nearest.path {
                    seen.insert("owned through a reference");
                }
                return Some(m.path);
            }
            let next = level.iter().flat_map(|m| &m.references);
            level = next
                .filter_map(|r| loaded.get(r))
                .filter(|m| visited.insert(m.path))
                .collect();
        }
        Some(nearest.path)
    }

    // ---- The checks -----------------------------------------------------

    fn sources<'a>(files: &[(&'a str, &'a str)]) -> Vec<SourceFile<'a>> {
        files
            .iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect()
    }

    fn load_sorted(files: &[(&str, &str)]) -> Vec<TsConfig> {
        let mut out = load(&sources(files));
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    fn owners(files: &[(&str, &str)]) -> Vec<Option<String>> {
        let project = Project::from_files(&sources(files));
        let owner = |f: &&str| project.tsconfig_for(f).map(|tc| tc.path.clone());
        PROBES.iter().map(owner).collect()
    }

    fn check(specs: &[Spec], order: &[usize], seen: &mut Seen) -> Result<(), TestCaseError> {
        let texts: Vec<String> = specs.iter().map(|s| s.render(specs)).collect();
        let files: Vec<(&str, &str)> = specs
            .iter()
            .zip(&texts)
            .map(|(s, t)| (s.path, t.as_str()))
            .collect();
        let got = load_sorted(&files);
        let want = model_load(specs, seen);

        let loaded: Vec<&str> = got.iter().map(|tc| tc.path.as_str()).collect();
        prop_assert_eq!(loaded, want.keys().copied().collect::<Vec<_>>());
        for (tc, m) in got.iter().zip(want.values()) {
            prop_assert_eq!(&tc.base_url, &m.base_url, "baseUrl of {}", m.path);
            prop_assert_eq!(&tc.references, &m.references, "references of {}", m.path);
            prop_assert_eq!(tc.paths.len(), m.paths.len(), "paths of {}", m.path);
            let paths: BTreeMap<String, Vec<Option<String>>> = tc
                .paths
                .iter()
                .map(|(k, subs)| (k.clone(), subs.iter().map(|(d, s)| join(d, s)).collect()))
                .collect();
            prop_assert_eq!(&paths, &m.paths, "paths of {}", m.path);
            for file in PROBES {
                let owns = m.owns(file);
                prop_assert_eq!(tc.owns(file), owns, "{} owns {}", m.path, file);
                seen.insert(if owns { "owns" } else { "does not own" });
            }
        }

        let got_owners = owners(&files);
        for (file, got) in PROBES.iter().zip(&got_owners) {
            let want = model_owner(&want, file, seen);
            prop_assert_eq!(got.as_deref(), want, "config for {}", file);
        }

        let reversed: Vec<_> = files.iter().rev().copied().collect();
        let shuffled: Vec<_> = order.iter().map(|i| files[*i]).collect();
        for other in [reversed, shuffled] {
            prop_assert_eq!(&load_sorted(&other), &got);
            prop_assert_eq!(&owners(&other), &got_owners);
        }
        Ok(())
    }

    #[test]
    fn matches_model() {
        let config = config();
        let cases = config.cases;
        // How many cases reached each behaviour. The rarest, a file owned
        // through a reference, is in about 1 of 18.
        let counts = RefCell::new(BTreeMap::<&str, u32>::new());
        let result = TestRunner::new(config).run(&tree(), |(specs, order)| {
            let mut seen = Seen::new();
            check(&specs, &order, &mut seen)?;
            for what in seen {
                *counts.borrow_mut().entry(what).or_default() += 1;
            }
            Ok(())
        });
        if let Err(e) = result {
            panic!("{e}");
        }
        let counts = counts.into_inner();
        for what in [
            "option inherited",
            "paths replaced",
            "array extends",
            "missing target",
            "cycle dropped",
            "${configDir} from a base",
            "baseUrl from a base",
            "owned through a reference",
            "owns",
            "does not own",
        ] {
            let n = counts.get(what).copied().unwrap_or(0);
            assert!(
                n >= cases / 40,
                "{what}: {n} of {cases} cases; all: {counts:?}"
            );
        }
    }

    /// Damage to one config: where to cut it, and what to insert where.
    type Damage = (Option<Index>, Vec<(Index, String)>);

    fn damage() -> impl Strategy<Value = Damage> {
        let garbage = select("{}[],:\"\\/*é\u{feff}".chars().collect::<Vec<_>>());
        let garbage = prop::collection::vec(garbage, 1..5).prop_map(String::from_iter);
        (
            prop::option::weighted(0.3, any::<Index>()),
            prop::collection::vec((any::<Index>(), garbage), 0..3),
        )
    }

    fn apply((cut, inserts): &Damage, text: &str) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        if let Some(cut) = cut {
            chars.truncate(cut.index(chars.len() + 1));
        }
        for (at, garbage) in inserts {
            let at = at.index(chars.len() + 1);
            chars.splice(at..at, garbage.chars());
        }
        chars.into_iter().collect()
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn damaged_configs_never_panic(
            (specs, _) in tree(),
            damages in prop::collection::vec(damage(), 4),
        ) {
            let texts: Vec<String> = specs
                .iter()
                .zip(&damages)
                .map(|(s, d)| apply(d, &s.render(&specs)))
                .collect();
            let mut files: Vec<(&str, &str)> = specs
                .iter()
                .zip(&texts)
                .map(|(s, t)| (s.path, t.as_str()))
                .collect();
            files.extend(PROBES.map(|p| (p, "")));
            let run = |files: &[(&str, &str)]| {
                let project = Project::from_files(&sources(files));
                let resolved: Vec<_> = PROBES
                    .iter()
                    .flat_map(|p| ["@/lib", "~/", "lib", "é"].map(|s| project.ts_resolve(p, s)))
                    .collect();
                let loaded = load_sorted(files);
                let owns: Vec<bool> = loaded
                    .iter()
                    .flat_map(|tc| PROBES.map(|p| tc.owns(p)))
                    .collect();
                (loaded, owns, resolved)
            };
            for (path, text) in &files {
                linked_configs(path, text);
            }
            let reversed: Vec<_> = files.iter().rev().copied().collect();
            prop_assert_eq!(run(&files), run(&reversed));
        }
    }

    // ---- Regressions ----------------------------------------------------

    /// Paths of the configs that load, in either file order.
    fn loaded_both_ways(files: &[(String, String)]) -> Vec<String> {
        let mut files: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let forward = load_sorted(&files);
        files.reverse();
        assert_eq!(forward, load_sorted(&files), "file order matters");
        forward.into_iter().map(|tc| tc.path).collect()
    }

    /// `d/d/../tsconfig.json`, each extending the one above; `root` is the
    /// text of the first.
    fn nested(n: usize, root: &str) -> Vec<(String, String)> {
        (0..n)
            .map(|i| {
                let text = if i == 0 {
                    root
                } else {
                    r#"{"extends": "../tsconfig.json"}"#
                };
                (format!("{}tsconfig.json", "d/".repeat(i)), text.to_string())
            })
            .collect()
    }

    /// The depth limit used to be skipped for a base loaded earlier, so
    /// which deep configs loaded depended on the file order.
    #[test]
    fn deep_chains_ignore_file_order() {
        for n in MAX_EXTENDS_DEPTH - 1..=MAX_EXTENDS_DEPTH + 3 {
            let files = nested(n, "{}");
            let mut want: Vec<String> = files
                .iter()
                .take(MAX_EXTENDS_DEPTH)
                .map(|(p, _)| p.clone())
                .collect();
            want.sort();
            assert_eq!(loaded_both_ways(&files), want, "{n} configs");
        }
        // An unparseable base is skipped at any depth.
        let mut files = nested(MAX_EXTENDS_DEPTH, r#"{"extends": "./broken.json"}"#);
        files.push(("broken.json".into(), "{".into()));
        assert_eq!(loaded_both_ways(&files).len(), MAX_EXTENDS_DEPTH);
    }

    #[test]
    fn extends_a_directory_and_a_bom() {
        let base = r#"{"compilerOptions": {"baseUrl": "src"}}"#;
        let bom = format!("\u{feff}{base}");
        for (what, base_path, base, leaf_path, extends, want) in [
            (
                "`..` at the root",
                "tsconfig.json",
                base,
                "app/tsconfig.json",
                "..",
                "src",
            ),
            (
                "`../` at the root",
                "tsconfig.json",
                base,
                "app/tsconfig.json",
                "../",
                "src",
            ),
            (
                "`.` at the root",
                "tsconfig.json",
                base,
                "jsconfig.json",
                ".",
                "src",
            ),
            (
                "`..` below it",
                "a/tsconfig.json",
                base,
                "a/b/tsconfig.json",
                "..",
                "a/src",
            ),
            (
                "`.` below it",
                "a/tsconfig.json",
                base,
                "a/jsconfig.json",
                ".",
                "a/src",
            ),
            (
                "a BOM",
                "base.json",
                &bom,
                "tsconfig.json",
                "./base.json",
                "src",
            ),
        ] {
            let leaf = format!(r#"{{"extends": "{extends}"}}"#);
            let got = load_sorted(&[(base_path, base), (leaf_path, &leaf)]);
            let leaf = got.iter().find(|tc| tc.path == leaf_path);
            let base_url = leaf.and_then(|tc| tc.base_url.as_deref());
            assert_eq!(base_url, Some(want), "{what}");
        }
    }
}
