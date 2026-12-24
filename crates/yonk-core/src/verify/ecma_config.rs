//! Static reading of Vitest and Jest configs: the `include` /
//! `typecheck.include` globs of each Vitest project and Jest's `testMatch`,
//! so [`Ecma::config_test`](super::ecma::Ecma) can match a file against them
//! exactly. Only literal configs are read (an object literal, optionally
//! behind `defineConfig` / `defineProject` / `defineWorkspace`, `satisfies`
//! or a top-level `const`); anything computed (a spread, a function config,
//! `mergeConfig`, a `root`, `dir` or `rootDir` option, a project that
//! `extends` a file not read on its own, Jest `testRegex` or `projects`, a
//! `module.exports` changed after it is set, a glob this dialect can't model)
//! makes the config [`Rules::Unknown`] and the caller keeps its old, wider text
//! match.
//!
//! [`aliases`] reads the import aliases of the same configs for
//! `ecma_resolve.rs`, on its own: a config whose globs are literal may
//! compute its aliases, and the other way round.

use super::ecma_glob::Glob;
use serde_json::Value as Json;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::{Node, Parser};

/// A non-standard project config reference in `test.projects` or a workspace.
#[derive(Debug)]
pub(super) enum ConfigRef {
    /// A literal relative path (`pkg/vitest.unit.config.ts`).
    Literal(String),
    /// A glob relative to the config's directory (`packages/*/vitest.unit.config.ts`).
    Glob {
        /// Literal prefix before the first glob metacharacter, used to narrow
        /// the indexed-file scan.
        prefix: String,
        glob: Glob,
    },
}

/// What one runner config says about which files are tests.
#[derive(Debug)]
pub(super) enum Rules {
    /// The config can't be read statically.
    Unknown,
    Known {
        /// Each project's test globs, relative to the config's directory.
        projects: Vec<Project>,
        /// Text that can still name patterns we don't parse (a
        /// `package.json`'s `scripts`, CLI flags): matched the old way.
        cli: String,
        /// Vitest project configs with non-standard file names
        /// (`vitest.unit.config.ts`) that `projects` / a workspace lists,
        /// relative to the config's directory: the caller expands globs and
        /// reads each one.
        refs: Vec<ConfigRef>,
    },
}

#[derive(Debug, Default)]
pub(super) struct Project {
    include: Vec<Glob>,
    exclude: Vec<Glob>,
}

impl Rules {
    /// Whether a statically read config surely runs the file at `rel`
    /// (relative to the config's directory) through one of its projects'
    /// globs. An unreadable config says no: only the marker check keeps a
    /// text fallback.
    pub(super) fn names(&self, rel: &str) -> bool {
        match self {
            Rules::Known { projects, .. } => projects.iter().any(|p| p.matches(rel)),
            Rules::Unknown => false,
        }
    }
}

impl Project {
    pub(super) fn matches(&self, rel: &str) -> bool {
        self.include.iter().any(|g| g.matches(rel)) && !self.exclude.iter().any(|g| g.matches(rel))
    }
}

/// Vitest's default `include` and typecheck `include`.
const VITEST_INCLUDE: &str = "**/*.{test,spec}.?(c|m)[jt]s?(x)";
const VITEST_TYPECHECK: &str = "**/*.{test,spec}-d.?(c|m)[jt]s?(x)";
/// Jest's default `testMatch`.
const JEST_TEST_MATCH: &[&str] = &[
    "**/__tests__/**/*.?([mc])[jt]s?(x)",
    "**/?(*.)+(spec|test).?([mc])[jt]s?(x)",
];

/// Configs read per thread, by file name and text: a repo's configs are
/// read once per test-candidate file, but parsed once.
type Memo = HashMap<(String, String), Arc<Rules>>;
const MEMO_CAP: usize = 64;

thread_local! {
    static MEMO: RefCell<Memo> = RefCell::new(HashMap::new());
}

/// The rules of the config file `name` (a file name from `RUNNER_CONFIGS`)
/// whose contents are `text`.
pub(super) fn rules(name: &str, text: &str) -> Arc<Rules> {
    let key = (name.to_string(), text.to_string());
    if let Ok(Some(hit)) = MEMO.try_with(|m| m.try_borrow().ok()?.get(&key).cloned()) {
        return hit;
    }
    let rules = Arc::new(read(name, text));
    let _ = MEMO.try_with(|m| {
        if let Ok(mut m) = m.try_borrow_mut() {
            if m.len() >= MEMO_CAP {
                m.clear();
            }
            m.insert(key, rules.clone());
        }
    });
    rules
}

fn read(name: &str, text: &str) -> Rules {
    let mut refs = Vec::new();
    let known = |projects: Option<Vec<Project>>, refs: Vec<ConfigRef>| match projects {
        Some(projects) => Rules::Known {
            projects,
            cli: String::new(),
            refs,
        },
        None => Rules::Unknown,
    };
    if name == "package.json" {
        return package_json(text);
    }
    if name.ends_with(".json") {
        let Ok(json) = serde_json::from_str::<Json>(text) else {
            return Rules::Unknown;
        };
        let val = Val::from_json(&json);
        let projects = if name.starts_with("jest") {
            jest(&val)
        } else {
            workspace(&val, &mut refs)
        };
        return known(projects, refs);
    }
    let Some(val) = js_export(text) else {
        return Rules::Unknown;
    };
    let projects = if name.starts_with("jest") {
        jest(&val)
    } else if name.starts_with("vitest.workspace") {
        workspace(&val, &mut refs)
    } else {
        vitest(&val, &mut refs)
    };
    known(projects, refs)
}

/// `package.json`: Jest's `jest` key, plus `scripts` (CLI patterns) for
/// the text match.
fn package_json(text: &str) -> Rules {
    let Ok(Json::Object(pkg)) = serde_json::from_str::<Json>(text) else {
        return Rules::Unknown;
    };
    let projects = match pkg.get("jest") {
        Some(j) => match jest(&Val::from_json(j)) {
            Some(p) => p,
            None => return Rules::Unknown,
        },
        None => Vec::new(),
    };
    let cli = pkg
        .get("scripts")
        .map(|s| s.to_string())
        .unwrap_or_default();
    Rules::Known {
        projects,
        cli,
        refs: Vec::new(),
    }
}

/// A statically known value. `Obj` with `open` set has a spread or a
/// computed key, so keys not listed may still be present (or overridden: only
/// entries after the last such key are listed).
#[derive(Debug)]
enum Val {
    Obj {
        entries: Vec<(String, Val)>,
        open: bool,
    },
    Arr(Vec<Val>),
    Str(String),
    Bool(bool),
    Unknown,
}

impl Val {
    fn from_json(j: &Json) -> Val {
        match j {
            Json::Object(m) => Val::Obj {
                entries: m
                    .iter()
                    .map(|(k, v)| (k.clone(), Val::from_json(v)))
                    .collect(),
                open: false,
            },
            Json::Array(a) => Val::Arr(a.iter().map(Val::from_json).collect()),
            Json::String(s) => Val::Str(s.clone()),
            Json::Bool(b) => Val::Bool(*b),
            _ => Val::Unknown,
        }
    }

    /// `Some(value)` for a present key, `Some(None)` if surely absent,
    /// `None` if it may come from a spread.
    fn get(&self, key: &str) -> Option<Option<&Val>> {
        match self {
            Val::Obj { entries, open } => match entries.iter().rev().find(|(k, _)| k == key) {
                Some((_, v)) => Some(Some(v)),
                None if *open => None,
                None => Some(None),
            },
            _ => None,
        }
    }

    fn is_obj(&self) -> bool {
        matches!(self, Val::Obj { .. })
    }
}

/// Literal string globs, or `None` if any entry isn't one (or the list
/// isn't an array). Leading `./` is dropped; a pattern that leaves the
/// config's directory or uses unsupported syntax is unknown.
fn globs(v: &Val) -> Option<Vec<Glob>> {
    let Val::Arr(items) = v else { return None };
    items
        .iter()
        .map(|i| match i {
            Val::Str(s) => glob(s),
            _ => None,
        })
        .collect()
}

fn glob(s: &str) -> Option<Glob> {
    let s = s.trim_start_matches("./");
    if s.starts_with('/') || s.starts_with("../") || s.starts_with('!') {
        return None;
    }
    Glob::new(s)
}

/// Exclusion globs: entries we can't read are dropped, which only widens
/// the match.
fn exclude_globs(v: Option<&Val>) -> Vec<Glob> {
    match v {
        Some(Val::Arr(items)) => items
            .iter()
            .filter_map(|i| match i {
                Val::Str(s) => glob(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A Vitest/Vite config object; project configs it lists by a
/// non-standard file name go to `refs`.
fn vitest(config: &Val, refs: &mut Vec<ConfigRef>) -> Option<Vec<Project>> {
    if !config.is_obj() || config.get("root")?.is_some() {
        return None;
    }
    let Some(test) = config.get("test")? else {
        // Default `include`: plain `*.test.*` files only.
        return Some(vec![default_project()]);
    };
    let mut out = test_projects(test, None)?;
    for key in ["projects", "workspace"] {
        if let Some(list) = test.get(key)? {
            out.extend(project_list(list, Some(test), refs)?);
        }
    }
    Some(out)
}

fn default_project() -> Project {
    Project {
        include: Glob::new(VITEST_INCLUDE).into_iter().collect(),
        exclude: Vec::new(),
    }
}

/// The projects of one `test` object: its runtime `include` and, when it
/// configures `typecheck`, the typecheck `include`. `parent` is the root
/// `test` object a project may inherit `include` from (`extends`).
fn test_projects(test: &Val, parent: Option<&Val>) -> Option<Vec<Project>> {
    // `root` and `dir` move the base the globs are relative to.
    if !test.is_obj() || test.get("root")?.is_some() || test.get("dir")?.is_some() {
        return None;
    }
    let mut include = match test.get("include")? {
        Some(v) => globs(v)?,
        None => Glob::new(VITEST_INCLUDE).into_iter().collect(),
    };
    if let Some(parent) = parent {
        if let Some(Some(v)) = parent.get("include") {
            include.extend(globs(v)?);
        }
    }
    let mut out = vec![Project {
        include,
        exclude: exclude_globs(test.get("exclude")?),
    }];
    // Typecheck runs when enabled here or by `--typecheck`; any mention
    // counts.
    if let Some(tc) = test.get("typecheck")? {
        if !tc.is_obj() {
            return None;
        }
        let include = match tc.get("include")? {
            Some(v) => globs(v)?,
            None => Glob::new(VITEST_TYPECHECK).into_iter().collect(),
        };
        out.push(Project {
            include,
            exclude: exclude_globs(tc.get("exclude")?),
        });
    }
    Some(out)
}

/// `test.projects` or a workspace file's list: inline project configs, or
/// paths/globs of other configs. Standard-named configs are read on their
/// own when they sit between a file and the root; a literal path or glob
/// naming JS/TS configs with a non-standard file name goes to `refs`, for
/// the caller to expand against indexed files and read. A JSON file, a path
/// leaving the config's directory, or a glob this dialect can't model
/// makes the list unknown.
fn project_list(
    list: &Val,
    parent: Option<&Val>,
    refs: &mut Vec<ConfigRef>,
) -> Option<Vec<Project>> {
    let Val::Arr(items) = list else { return None };
    let mut out = Vec::new();
    for item in items {
        match item {
            Val::Str(s) => {
                // Negations only narrow the list; skipping one widens it.
                if s.starts_with('!') {
                    continue;
                }
                let last = s.rsplit('/').next().unwrap_or(s);
                if is_config_entry(last)
                    && !(last.starts_with("vitest.config.") || last.starts_with("vite.config."))
                {
                    refs.push(config_ref(s)?);
                }
            }
            Val::Obj { .. } => {
                if item.get("root")?.is_some() {
                    return None;
                }
                let inherit = inherited(item, parent)?;
                match item.get("test")? {
                    Some(test) => out.extend(test_projects(test, inherit)?),
                    None => out.push(default_project()),
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The root `test` object the inline project `item` inherits from
/// (`Some(None)`: none we need), or `None` if its `extends` names a config
/// whose globs we never read.
fn inherited<'a>(item: &Val, parent: Option<&'a Val>) -> Option<Option<&'a Val>> {
    match item.get("extends")? {
        None | Some(Val::Bool(false)) => Some(None),
        Some(Val::Bool(true)) => Some(parent),
        // A sibling runner config is read on its own, for the same files.
        Some(Val::Str(s)) if is_sibling_config(s) => Some(parent),
        Some(_) => None,
    }
}

/// Whether `s` names a `vitest.config.*` / `vite.config.*` next to the config.
fn is_sibling_config(s: &str) -> bool {
    let name = s.strip_prefix("./").unwrap_or(s);
    name.strip_prefix("vitest.config.")
        .or_else(|| name.strip_prefix("vite.config."))
        .is_some_and(|ext| matches!(ext, "ts" | "mts" | "cts" | "js" | "mjs" | "cjs"))
}

/// A `vitest.workspace.*` file: a list of projects.
fn workspace(val: &Val, refs: &mut Vec<ConfigRef>) -> Option<Vec<Project>> {
    project_list(val, None, refs)
}

fn is_config_entry(last: &str) -> bool {
    let Some((_, ext)) = last.rsplit_once('.') else {
        return false;
    };
    const EXTS: &[&str] = &["ts", "mts", "cts", "js", "mjs", "cjs", "json"];
    EXTS.contains(&ext) || ext.contains(['*', '?', '[', ']', '{', '}', '(', ')'])
}

/// A literal relative path or glob naming JS/TS configs inside the config's
/// directory, normalized (`./` and `.` segments dropped), or `None`.
fn config_ref(s: &str) -> Option<ConfigRef> {
    if s.ends_with(".json") || s.starts_with('/') || s.contains('\\') {
        return None;
    }
    let mut parts = Vec::new();
    for part in s.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let norm = parts.join("/");
    if !norm.contains(['*', '?', '[', ']', '{', '}', '(', ')']) {
        return Some(ConfigRef::Literal(norm));
    }
    let glob = Glob::new(&norm)?;
    let meta = norm
        .find(['*', '?', '+', '@', '!', '[', ']', '{', '}', '(', ')'])
        .unwrap_or(norm.len());
    Some(ConfigRef::Glob {
        prefix: norm[..meta].to_string(),
        glob,
    })
}

/// A Jest config object.
fn jest(config: &Val) -> Option<Vec<Project>> {
    if !config.is_obj() {
        return None;
    }
    for key in ["rootDir", "testRegex", "projects"] {
        if config.get(key)?.is_some() {
            return None;
        }
    }
    // A preset may set `testMatch` when the config doesn't.
    if config.get("testMatch")?.is_none() && config.get("preset")?.is_some() {
        return None;
    }
    let include = match config.get("testMatch")? {
        Some(Val::Arr(items)) => {
            let mut out = Vec::new();
            for item in items {
                let Val::Str(s) = item else { return None };
                // Negations only narrow the match: skipping one widens it.
                if s.starts_with('!') {
                    continue;
                }
                let s = s.strip_prefix("<rootDir>/").unwrap_or(s);
                if s.contains('<') {
                    return None;
                }
                out.push(glob(s)?);
            }
            out
        }
        Some(_) => return None,
        None => JEST_TEST_MATCH
            .iter()
            .filter_map(|p| Glob::new(p))
            .collect(),
    };
    Some(vec![Project {
        include,
        exclude: Vec::new(),
    }])
}

/// The import aliases one runner config sets (`resolve.alias`, `test.alias`,
/// `moduleNameMapper`), of all its inline projects.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Aliases {
    pub(super) entries: Vec<Alias>,
    /// The config may set aliases that aren't in `entries`: it is computed,
    /// or uses a pattern we don't model.
    pub(super) unreadable: bool,
}

#[derive(Debug, PartialEq)]
pub(super) struct Alias {
    find: Find,
    /// What replaces the match, in the order tried. A leading `/` stands for
    /// the config's directory. `None` when computed.
    targets: Option<Vec<String>>,
}

#[derive(Debug, PartialEq)]
enum Find {
    /// Vite: this specifier, or one that goes on after it with a `/`.
    Prefix(String),
    /// Jest: `^pre(.*)post$`, the anchors and the group optional.
    Regex {
        start: bool,
        pre: String,
        /// The group and what follows it; the group is `(.+)` if set.
        group: Option<(bool, String)>,
        end: bool,
    },
}

impl Alias {
    /// `None` if the alias doesn't match `spec`, `Some(None)` if it does but
    /// its target is computed, else what `spec` becomes.
    pub(super) fn apply(&self, spec: &str) -> Option<Option<Vec<String>>> {
        let rest = match &self.find {
            Find::Prefix(key) => {
                let rest = spec.strip_prefix(key.as_str())?;
                let whole = rest.is_empty() || key.ends_with('/') || rest.starts_with('/');
                whole.then_some(rest)?
            }
            Find::Regex {
                start,
                pre,
                group,
                end,
            } => captured(spec, *start, pre, group.as_ref(), *end)?,
        };
        let fill = |target: &String| match self.find {
            Find::Prefix(_) => format!("{target}{rest}"),
            Find::Regex { .. } => target.replace("$1", rest),
        };
        Some(self.targets.as_ref().map(|t| t.iter().map(fill).collect()))
    }
}

/// What the group of a [`Find::Regex`] captures in `spec` (`""` without a
/// group), or `None` if the pattern doesn't match.
fn captured<'s>(
    spec: &'s str,
    start: bool,
    pre: &str,
    group: Option<&(bool, String)>,
    end: bool,
) -> Option<&'s str> {
    let Some((plus, post)) = group else {
        let found = match (start, end) {
            (true, true) => spec == pre,
            (true, false) => spec.starts_with(pre),
            (false, true) => spec.ends_with(pre),
            (false, false) => spec.contains(pre),
        };
        return found.then_some("");
    };
    let rest = if start {
        spec.strip_prefix(pre)?
    } else {
        &spec[spec.find(pre)? + pre.len()..]
    };
    // Greedy: up to the last `post`.
    let hit = if end {
        rest.strip_suffix(post.as_str())?
    } else {
        &rest[..rest.rfind(post.as_str())?]
    };
    (!plus || !hit.is_empty()).then_some(hit)
}

/// The pattern of a `moduleNameMapper` key, or `None` for one that isn't
/// literal text around at most one `(.*)` or `(.+)`.
fn jest_find(pattern: &str) -> Option<Find> {
    let (start, mut rest) = match pattern.strip_prefix('^') {
        Some(rest) => (true, rest),
        None => (false, pattern),
    };
    let mut pre = String::new();
    let mut group: Option<(bool, String)> = None;
    let mut end = false;
    while let Some(c) = rest.chars().next() {
        let any = rest.strip_prefix("(.*)").map(|r| (false, r));
        if let Some((plus, r)) = any.or_else(|| rest.strip_prefix("(.+)").map(|r| (true, r))) {
            if group.replace((plus, String::new())).is_some() {
                return None;
            }
            rest = r;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        let literal = match c {
            '\\' => {
                let escaped = rest.chars().next()?;
                rest = &rest[escaped.len_utf8()..];
                // `\d`, `\w`, `\1`: a class or a back reference.
                if escaped.is_alphanumeric() {
                    return None;
                }
                escaped
            }
            '$' if rest.is_empty() => {
                end = true;
                break;
            }
            '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '^' | '$' => {
                return None
            }
            c => c,
        };
        group
            .as_mut()
            .map_or(&mut pre, |(_, post)| post)
            .push(literal);
    }
    Some(Find::Regex {
        start,
        pre,
        group,
        end,
    })
}

/// The aliases of the runner config `name` whose contents are `text`.
pub(super) fn aliases(name: &str, text: &str) -> Aliases {
    let mut out = Aliases::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let val = if name.ends_with(".json") {
        serde_json::from_str::<Json>(text)
            .ok()
            .map(|j| Val::from_json(&j))
    } else {
        js_export(text)
    };
    let Some(val) = val else {
        out.unreadable = true;
        return out;
    };
    if name == "package.json" {
        if let Some(Some(jest)) = val.get("jest") {
            out.jest(jest, "/");
        }
    } else if name.starts_with("jest") {
        out.jest(&val, "/");
    } else if name.starts_with("vitest.workspace") {
        out.projects(&val, "/", Aliases::vite);
    } else {
        out.vite(&val, "/");
    }
    out
}

/// `dir` (a target, see [`Alias::targets`]) moved by a `root` / `rootDir`
/// option; `None` if that isn't a literal relative path.
fn moved(dir: &str, option: &Val) -> Option<String> {
    let Val::Str(path) = option else { return None };
    let path = path
        .strip_prefix("<rootDir>")
        .map_or(path.as_str(), |p| p.strip_prefix('/').unwrap_or(p));
    (!path.starts_with('/')).then(|| format!("{dir}{path}/"))
}

impl Aliases {
    /// The value of `key`, if set. A spread that may set it makes the config
    /// unreadable.
    fn field<'v>(&mut self, val: &'v Val, key: &str) -> Option<&'v Val> {
        val.get(key).unwrap_or_else(|| {
            self.unreadable = true;
            None
        })
    }

    /// The directory `key` moves `dir` to; `""` if that is unknown.
    fn root(&mut self, val: &Val, key: &str, dir: &str) -> String {
        match self.field(val, key) {
            Some(option) => moved(dir, option).unwrap_or_default(),
            None => dir.to_string(),
        }
    }

    fn projects(&mut self, list: &Val, dir: &str, read: fn(&mut Aliases, &Val, &str)) {
        let Val::Arr(items) = list else {
            self.unreadable = true;
            return;
        };
        for item in items {
            match item {
                // Another config, which is read on its own.
                Val::Str(_) => {}
                item => read(self, item, dir),
            }
        }
    }

    /// A Vite or Vitest config whose root is `dir`.
    fn vite(&mut self, config: &Val, dir: &str) {
        let dir = self.root(config, "root", dir);
        for key in ["resolve", "test"] {
            let Some(options) = self.field(config, key) else {
                continue;
            };
            if let Some(alias) = self.field(options, "alias") {
                self.vite_alias(alias, &dir);
            }
            if key == "test" {
                for list in ["projects", "workspace"] {
                    if let Some(list) = self.field(options, list) {
                        self.projects(list, &dir, Aliases::vite);
                    }
                }
            }
        }
    }

    fn vite_alias(&mut self, alias: &Val, dir: &str) {
        let mut add = |find: &str, target: Option<&Val>| {
            let target = match target {
                // `/src` is the root's `src`.
                Some(Val::Str(t)) => match t.strip_prefix('/') {
                    Some(rest) => (!dir.is_empty()).then(|| format!("{dir}{rest}")),
                    None => Some(t.clone()),
                },
                _ => None,
            };
            if !find.is_empty() {
                self.entries.push(Alias {
                    find: Find::Prefix(find.to_string()),
                    targets: target.map(|t| vec![t]),
                });
            }
        };
        match alias {
            Val::Obj { entries, open } => {
                for (find, target) in entries {
                    add(find, Some(target));
                }
                self.unreadable |= open;
            }
            Val::Arr(items) => {
                let mut unread = false;
                for item in items {
                    match item.get("find") {
                        Some(Some(Val::Str(find))) => {
                            add(find, item.get("replacement").flatten());
                        }
                        _ => unread = true,
                    }
                }
                self.unreadable |= unread;
            }
            _ => self.unreadable = true,
        }
    }

    /// A Jest config whose `rootDir` is `dir`.
    fn jest(&mut self, config: &Val, dir: &str) {
        let dir = self.root(config, "rootDir", dir);
        if let Some(list) = self.field(config, "projects") {
            self.projects(list, &dir, Aliases::jest);
        }
        let Some(mapper) = self.field(config, "moduleNameMapper") else {
            return;
        };
        let Val::Obj { entries, open } = mapper else {
            self.unreadable = true;
            return;
        };
        self.unreadable |= open;
        for (pattern, target) in entries {
            let Some(find) = jest_find(pattern) else {
                self.unreadable = true;
                continue;
            };
            let targets = match target {
                Val::Arr(items) => items.iter().map(|t| jest_target(t, &find, &dir)).collect(),
                target => jest_target(target, &find, &dir).map(|t| vec![t]),
            };
            self.entries.push(Alias { find, targets });
        }
    }
}

/// A `moduleNameMapper` target; `None` if it is computed, or uses a group
/// `find` doesn't have.
fn jest_target(target: &Val, find: &Find, dir: &str) -> Option<String> {
    let Val::Str(target) = target else {
        return None;
    };
    let target = match target.strip_prefix("<rootDir>") {
        Some(_) if dir.is_empty() => return None,
        Some(rest) => format!("{dir}{}", rest.strip_prefix('/').unwrap_or(rest)),
        // An absolute path of some machine.
        None if target.starts_with('/') => return None,
        None => target.clone(),
    };
    let grouped = matches!(find, Find::Regex { group: Some(_), .. });
    let other = target.replace("$1", if grouped { "" } else { "$1" });
    let refers = other
        .split('$')
        .skip(1)
        .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c == '&'));
    (!refers).then_some(target)
}

/// The default export of a JS/TS config (`export default …` or
/// `module.exports = …`), evaluated statically.
fn js_export(text: &str) -> Option<Val> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        .ok()?;
    let tree = parser.parse(text, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut export = None;
    let mut commonjs = false;
    let mut cursor = root.walk();
    for stmt in root.named_children(&mut cursor) {
        let value = match stmt.kind() {
            "export_statement" => stmt.child_by_field_name("value"),
            "expression_statement" => stmt
                .named_child(0)
                .filter(|e| e.kind() == "assignment_expression")
                .filter(|e| {
                    e.child_by_field_name("left")
                        .is_some_and(|l| node_text(l, text) == "module.exports")
                })
                .and_then(|e| e.child_by_field_name("right")),
            _ => None,
        };
        if let Some(v) = value {
            if export.replace(v).is_some() {
                return None;
            }
            commonjs = stmt.kind() == "expression_statement";
        }
    }
    let eval = Eval { src: text, root };
    // Any other mention may change the exported object
    // (`module.exports.testMatch = …`).
    if commonjs && (eval.uses(root, "module") > 1 || eval.uses(root, "exports") > 0) {
        return None;
    }
    Some(eval.val(export?, 0))
}

fn node_text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

struct Eval<'a> {
    src: &'a str,
    root: Node<'a>,
}

const MAX_DEPTH: usize = 32;

impl Eval<'_> {
    fn val(&self, node: Node, depth: usize) -> Val {
        if depth > MAX_DEPTH {
            return Val::Unknown;
        }
        let d = depth + 1;
        match node.kind() {
            "object" => {
                let mut entries = Vec::new();
                let mut open = false;
                // A key we can't name may override any key before it.
                let unnamed = |entries: &mut Vec<(String, Val)>, open: &mut bool| {
                    entries.clear();
                    *open = true;
                };
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    match child.kind() {
                        "pair" => {
                            let key = child.child_by_field_name("key").and_then(|k| self.key(k));
                            let value = child.child_by_field_name("value");
                            match (key, value) {
                                (Some(k), Some(v)) => entries.push((k, self.val(v, d))),
                                _ => unnamed(&mut entries, &mut open),
                            }
                        }
                        "shorthand_property_identifier" => {
                            let name = node_text(child, self.src);
                            if name.contains('\\') {
                                unnamed(&mut entries, &mut open);
                            } else {
                                entries.push((name.to_string(), self.ident(name, d)));
                            }
                        }
                        "method_definition" => {
                            match child.child_by_field_name("name").and_then(|k| self.key(k)) {
                                Some(k) => entries.push((k, Val::Unknown)),
                                None => unnamed(&mut entries, &mut open),
                            }
                        }
                        "comment" => {}
                        _ => unnamed(&mut entries, &mut open),
                    }
                }
                Val::Obj { entries, open }
            }
            "array" => {
                let mut cursor = node.walk();
                Val::Arr(
                    node.named_children(&mut cursor)
                        .filter(|c| c.kind() != "comment")
                        .map(|c| self.val(c, d))
                        .collect(),
                )
            }
            "string" | "template_string" => self.string(node).map_or(Val::Unknown, Val::Str),
            "parenthesized_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression" => {
                let mut cursor = node.walk();
                let inner = node
                    .named_children(&mut cursor)
                    .find(|c| c.kind() != "comment");
                inner.map_or(Val::Unknown, |inner| self.val(inner, d))
            }
            "true" => Val::Bool(true),
            "false" => Val::Bool(false),
            "identifier" => self.ident(node_text(node, self.src), d),
            "call_expression" => {
                let callee = node
                    .child_by_field_name("function")
                    .map(|f| node_text(f, self.src));
                let args = node.child_by_field_name("arguments");
                let Some(args) = args else {
                    return Val::Unknown;
                };
                let mut cursor = args.walk();
                let list: Vec<Node> = args
                    .named_children(&mut cursor)
                    .filter(|c| c.kind() != "comment")
                    .collect();
                match (callee, list.as_slice()) {
                    (Some("defineConfig" | "defineProject" | "defineWorkspace"), [arg]) => {
                        self.val(*arg, d)
                    }
                    _ => Val::Unknown,
                }
            }
            _ => Val::Unknown,
        }
    }

    /// A key's name, or `None` if it is computed or has an escape.
    fn key(&self, node: Node) -> Option<String> {
        match node.kind() {
            "property_identifier" => {
                let name = node_text(node, self.src);
                (!name.contains('\\')).then(|| name.to_string())
            }
            "string" => self.string(node),
            _ => None,
        }
    }

    /// A string literal without escapes or substitutions.
    fn string(&self, node: Node) -> Option<String> {
        let mut cursor = node.walk();
        if node
            .named_children(&mut cursor)
            .any(|c| c.kind() != "string_fragment")
        {
            return None;
        }
        let raw = node_text(node, self.src);
        let inner = raw.get(1..raw.len().checked_sub(1)?)?;
        Some(inner.to_string())
    }

    /// The value of a top-level `const` / `let` / `var` named `name`.
    fn ident(&self, name: &str, depth: usize) -> Val {
        let mut found = None;
        let mut cursor = self.root.walk();
        for stmt in self.root.named_children(&mut cursor) {
            let decl = match stmt.kind() {
                "export_statement" => stmt.child_by_field_name("declaration"),
                _ => Some(stmt),
            };
            let Some(decl) =
                decl.filter(|d| matches!(d.kind(), "lexical_declaration" | "variable_declaration"))
            else {
                continue;
            };
            let mut c2 = decl.walk();
            for v in decl.named_children(&mut c2) {
                if v.kind() == "variable_declarator"
                    && v.child_by_field_name("name")
                        .is_some_and(|n| node_text(n, self.src) == name)
                {
                    if found.is_some() {
                        return Val::Unknown;
                    }
                    found = v.child_by_field_name("value");
                    if found.is_none() {
                        return Val::Unknown;
                    }
                }
            }
        }
        // Used anywhere but its declaration and one read, the binding may
        // be reassigned or mutated (`config.test = …`): not static.
        if self.uses(self.root, name) > 2 {
            return Val::Unknown;
        }
        found.map_or(Val::Unknown, |v| self.val(v, depth))
    }

    /// How many identifiers in `node` are spelled `name`.
    fn uses(&self, node: Node, name: &str) -> usize {
        let mut n = 0;
        let mut stack = vec![node];
        while let Some(node) = stack.pop() {
            if matches!(
                node.kind(),
                "identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
            ) && node_text(node, self.src) == name
            {
                n += 1;
            }
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor));
        }
        n
    }
}

#[cfg(test)]
mod tests {
    //! Configs rendered from a small model in many layouts: a literal config
    //! must read as exactly the model's globs, and one hazard anywhere in it
    //! must make it [`Rules::Unknown`].

    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};
    use std::collections::BTreeMap;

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

    // ---- the model ------------------------------------------------------

    /// Globs as written and as read.
    const GLOBS: &[(&str, &str)] = &[
        ("src/**/*.test.ts", "src/**/*.test.ts"),
        ("./unit/*.ts", "unit/*.ts"),
        ("e2e/*.{spec,e2e}.ts", "e2e/*.{spec,e2e}.ts"),
        ("types/**/*.test-d.ts", "types/**/*.test-d.ts"),
        ("lib/[a-c]?.?(m)js", "lib/[a-c]?.?(m)js"),
        ("**/*.prop.ts", "**/*.prop.ts"),
    ];
    /// Extra Jest entries; a negation is dropped.
    const JEST_GLOBS: &[(&str, Option<&str>)] = &[
        ("<rootDir>/it/**/*.js", Some("it/**/*.js")),
        ("!**/skip/**", None),
    ];
    const LITERAL_REF: (&str, &str) = (
        "./packages/a/vitest.unit.config.ts",
        "packages/a/vitest.unit.config.ts",
    );
    const GLOB_REF: (&str, &str) = ("packages/*/vitest.unit.config.ts", "packages/");

    #[derive(Clone, Debug, Default)]
    struct Lists {
        include: Option<Vec<usize>>,
        exclude: Option<Vec<usize>>,
    }

    #[derive(Clone, Debug, Default)]
    struct Test {
        lists: Lists,
        typecheck: Option<Lists>,
    }

    #[derive(Clone, Debug)]
    enum Item {
        Inline {
            extends: Option<bool>,
            test: Option<Test>,
        },
        /// `packages/*`: its configs are read on their own.
        Dir,
        LiteralRef,
        GlobRef,
    }

    #[derive(Clone, Debug)]
    enum Model {
        Vitest(Option<(Test, Option<Vec<Item>>)>),
        Workspace(Vec<Item>),
        /// Indexes into `GLOBS`, then `JEST_GLOBS`.
        Jest(Option<Vec<usize>>),
    }

    fn lists() -> impl Strategy<Value = Lists> {
        let list = || prop::collection::vec(0..GLOBS.len(), 0..4);
        (
            prop::option::weighted(0.7, list()),
            prop::option::weighted(0.4, list()),
        )
            .prop_map(|(include, exclude)| Lists { include, exclude })
    }

    fn test_config() -> impl Strategy<Value = Test> {
        (lists(), prop::option::of(lists()))
            .prop_map(|(lists, typecheck)| Test { lists, typecheck })
    }

    fn items() -> impl Strategy<Value = Vec<Item>> {
        let item = prop_oneof![
            4 => (
                prop_oneof![2 => Just(None), 1 => Just(Some(false)), 5 => Just(Some(true))],
                prop::option::weighted(0.8, test_config()),
            )
                .prop_map(|(extends, test)| Item::Inline { extends, test }),
            1 => Just(Item::Dir),
            1 => Just(Item::LiteralRef),
            1 => Just(Item::GlobRef),
        ];
        prop::collection::vec(item, 0..4)
    }

    fn model() -> impl Strategy<Value = Model> {
        let jest = prop::collection::vec(0..GLOBS.len() + JEST_GLOBS.len(), 0..5);
        prop_oneof![
            4 => prop::option::weighted(0.9, (test_config(), prop::option::weighted(0.7, items())))
                .prop_map(Model::Vitest),
            2 => items().prop_map(Model::Workspace),
            2 => prop::option::weighted(0.8, jest).prop_map(Model::Jest),
        ]
    }

    fn compile(patterns: &[&str]) -> Vec<Glob> {
        patterns
            .iter()
            .map(|p| Glob::new(p).expect("a supported glob"))
            .collect()
    }

    fn read_as(list: &Option<Vec<usize>>, default: &[&str]) -> Vec<Glob> {
        match list {
            Some(l) => compile(&l.iter().map(|&i| GLOBS[i].1).collect::<Vec<_>>()),
            None => compile(default),
        }
    }

    impl Lists {
        fn project(&self, default: &str) -> Project {
            Project {
                include: read_as(&self.include, &[default]),
                exclude: read_as(&self.exclude, &[]),
            }
        }
    }

    impl Test {
        fn projects(&self, inherited: Option<&Test>) -> Vec<Project> {
            let mut main = self.lists.project(VITEST_INCLUDE);
            if let Some(parent) = inherited {
                main.include.extend(read_as(&parent.lists.include, &[]));
            }
            let typecheck = self.typecheck.as_ref().map(|t| t.project(VITEST_TYPECHECK));
            std::iter::once(main).chain(typecheck).collect()
        }
    }

    impl Model {
        fn file(&self) -> &'static str {
            match self {
                Model::Vitest(_) => "vitest.config.ts",
                Model::Workspace(_) => "vitest.workspace.ts",
                Model::Jest(_) => "jest.config.js",
            }
        }

        /// What `read` must return, as `Debug` text (globs have no `Eq`).
        fn expected(&self) -> String {
            let mut projects = Vec::new();
            let mut refs = Vec::new();
            let mut list = |items: &[Item], parent: Option<&Test>, projects: &mut Vec<Project>| {
                for item in items {
                    match item {
                        Item::Inline { extends, test } => {
                            let parent = parent.filter(|_| *extends == Some(true));
                            match test {
                                Some(t) => projects.extend(t.projects(parent)),
                                None => projects.extend(Test::default().projects(None)),
                            }
                        }
                        Item::Dir => {}
                        Item::LiteralRef => refs.push(ConfigRef::Literal(LITERAL_REF.1.into())),
                        Item::GlobRef => refs.push(ConfigRef::Glob {
                            prefix: GLOB_REF.1.into(),
                            glob: Glob::new(GLOB_REF.0).expect("a supported glob"),
                        }),
                    }
                }
            };
            match self {
                Model::Vitest(None) => projects.extend(Test::default().projects(None)),
                Model::Vitest(Some((test, items))) => {
                    projects.extend(test.projects(None));
                    list(items.as_deref().unwrap_or(&[]), Some(test), &mut projects);
                }
                Model::Workspace(items) => list(items, None, &mut projects),
                Model::Jest(None) => projects.push(Project {
                    include: compile(JEST_TEST_MATCH),
                    exclude: Vec::new(),
                }),
                Model::Jest(Some(l)) => {
                    let globs: Vec<&str> = l
                        .iter()
                        .filter_map(|&i| match GLOBS.get(i) {
                            Some(g) => Some(g.1),
                            None => JEST_GLOBS[i - GLOBS.len()].1,
                        })
                        .collect();
                    projects.push(Project {
                        include: compile(&globs),
                        exclude: Vec::new(),
                    });
                }
            }
            debug(&Rules::Known {
                projects,
                cli: String::new(),
                refs,
            })
        }

        fn tree(&self) -> J {
            match self {
                Model::Vitest(None) => J::Obj(vec![]),
                Model::Vitest(Some((test, items))) => {
                    let mut t = test.entries();
                    if let Some(items) = items {
                        t.push(pair("projects", items_tree(items)));
                    }
                    J::Obj(vec![pair("test", J::Obj(t))])
                }
                Model::Workspace(items) => items_tree(items),
                Model::Jest(None) => J::Obj(vec![]),
                Model::Jest(Some(l)) => {
                    let text = |&i: &usize| match GLOBS.get(i) {
                        Some(g) => J::Str(g.0.into()),
                        None => J::Str(JEST_GLOBS[i - GLOBS.len()].0.into()),
                    };
                    J::Obj(vec![pair(
                        "testMatch",
                        J::Arr(l.iter().map(text).collect()),
                    )])
                }
            }
        }
    }

    fn debug(rules: &Rules) -> String {
        format!("{rules:?}")
    }

    // ---- syntax ---------------------------------------------------------

    /// A config's syntax. An entry without a key is raw text (`...shared`),
    /// always rendered last.
    #[derive(Clone, Debug)]
    enum J {
        Obj(Vec<(Option<String>, J)>),
        Arr(Vec<J>),
        Str(String),
        Raw(String),
    }

    fn pair(key: &str, value: J) -> (Option<String>, J) {
        (Some(key.into()), value)
    }

    impl Lists {
        fn entries(&self) -> Vec<(Option<String>, J)> {
            [("include", &self.include), ("exclude", &self.exclude)]
                .into_iter()
                .filter_map(|(key, list)| {
                    let globs = list.as_ref()?.iter().map(|&i| J::Str(GLOBS[i].0.into()));
                    Some(pair(key, J::Arr(globs.collect())))
                })
                .collect()
        }
    }

    impl Test {
        fn entries(&self) -> Vec<(Option<String>, J)> {
            let mut out = self.lists.entries();
            if let Some(tc) = &self.typecheck {
                out.push(pair("typecheck", J::Obj(tc.entries())));
            }
            out
        }
    }

    fn items_tree(items: &[Item]) -> J {
        let item = |item: &Item| match item {
            Item::Inline { extends, test } => {
                let mut out = Vec::new();
                if let Some(e) = extends {
                    out.push(pair("extends", J::Raw(e.to_string())));
                }
                if let Some(t) = test {
                    out.push(pair("test", J::Obj(t.entries())));
                }
                J::Obj(out)
            }
            Item::Dir => J::Str("packages/*".into()),
            Item::LiteralRef => J::Str(LITERAL_REF.0.into()),
            Item::GlobRef => J::Str(GLOB_REF.0.into()),
        };
        J::Arr(items.iter().map(item).collect())
    }

    /// The tree as JSON (no raw entries but `true` and `false`).
    fn json(j: &J) -> String {
        match j {
            J::Obj(entries) => {
                let body: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{:?}: {}", k.as_deref().unwrap_or(""), json(v)))
                    .collect();
                format!("{{{}}}", body.join(", "))
            }
            J::Arr(items) => format!("[{}]", items.iter().map(json).collect::<Vec<_>>().join(",")),
            J::Str(s) => format!("{s:?}"),
            J::Raw(s) => s.clone(),
        }
    }

    /// Layout choices, read cyclically; 0 is always the plain choice.
    struct Render<'a> {
        style: &'a [u8],
        at: usize,
        /// Top-level declarations values were moved to.
        decls: String,
        consts: usize,
    }

    impl Render<'_> {
        fn pick(&mut self, n: u8) -> u8 {
            let b = self.style[self.at % self.style.len()];
            self.at += 1;
            b % n
        }

        /// Whitespace or a comment. Decoys sit in line comments only: a glob
        /// may contain `*/`.
        fn gap(&mut self) -> &'static str {
            match self.pick(7) {
                1 => " ",
                2 => "\n  ",
                3 => "/* include: [] */",
                4 => " // include: ['nope/**'], ...x\n",
                5 => "\n// testMatch: [\"nope/*.ts\"] }\n",
                _ => "",
            }
        }

        fn key(&mut self, key: &str) -> String {
            match self.pick(4) {
                2 => format!("'{key}'"),
                3 => format!("\"{key}\""),
                _ => key.to_string(),
            }
        }

        /// `open`, the comma-separated `parts`, `close`.
        fn list(&mut self, open: char, parts: Vec<String>, close: char) -> String {
            let mut out = String::from(open);
            out.push_str(self.gap());
            let n = parts.len();
            for (i, part) in parts.into_iter().enumerate() {
                out.push_str(&part);
                out.push_str(self.gap());
                if i + 1 < n || self.pick(2) == 1 {
                    out.push(',');
                    out.push_str(self.gap());
                }
            }
            out.push(close);
            out
        }

        fn value(&mut self, j: &J) -> String {
            let text = match j {
                J::Raw(s) => return s.clone(),
                J::Str(s) => {
                    let q = ['\'', '"', '`'][self.pick(3) as usize];
                    format!("{q}{s}{q}")
                }
                J::Arr(items) => {
                    let parts = items.iter().map(|i| self.value(i)).collect();
                    self.list('[', parts, ']')
                }
                J::Obj(entries) => {
                    let (mut keyed, raw): (Vec<_>, Vec<_>) =
                        entries.iter().partition(|(k, _)| k.is_some());
                    for i in (1..keyed.len()).rev() {
                        let back = self.pick(i as u8 + 1) as usize;
                        keyed.swap(i, i - back);
                    }
                    let mut parts = Vec::new();
                    // A key that says nothing about test files.
                    if self.pick(4) == 3 {
                        parts.push("reporters: [custom()]".to_string());
                    }
                    for (key, value) in keyed.into_iter().chain(raw) {
                        parts.push(match key {
                            Some(k) => {
                                let (k, a, b) = (self.key(k), self.gap(), self.gap());
                                format!("{k}{a}:{b}{}", self.value(value))
                            }
                            None => self.value(value),
                        });
                    }
                    self.list('{', parts, '}')
                }
            };
            self.wrap(text)
        }

        fn wrap(&mut self, text: String) -> String {
            match self.pick(10) {
                1 => format!("({}{text}{})", self.gap(), self.gap()),
                2 => format!("{text} as const"),
                3 => format!("{text} satisfies T"),
                4 => {
                    self.consts += 1;
                    let name = format!("c{}", self.consts);
                    let decl =
                        ["const", "let", "var", "export const"][self.pick(4) as usize].to_string();
                    let ty = ["", ": T"][self.pick(2) as usize];
                    self.decls
                        .push_str(&format!("{decl} {name}{ty} = {text};\n"));
                    name
                }
                _ => text,
            }
        }
    }

    struct Rendered {
        decls: String,
        expr: String,
        commonjs: bool,
        consts: usize,
    }

    impl Rendered {
        fn text(&self) -> String {
            let Rendered { decls, expr, .. } = self;
            if self.commonjs {
                format!("{decls}module.exports = {expr};\n")
            } else {
                format!("import {{ x }} from 'y';\n{decls}export default {expr};\n")
            }
        }
    }

    fn render(file: &str, tree: &J, style: &[u8]) -> Rendered {
        let mut r = Render {
            style,
            at: 0,
            decls: String::new(),
            consts: 0,
        };
        let mut expr = r.value(tree);
        if r.pick(3) == 1 && !file.starts_with("jest") {
            let call = match file {
                "vitest.workspace.ts" => "defineWorkspace",
                _ => ["defineConfig", "defineProject"][r.pick(2) as usize],
            };
            let (a, b) = (r.gap(), r.gap());
            let comma = ["", ","][r.pick(2) as usize];
            expr = format!("{call}({a}{expr}{comma}{b})");
        }
        let commonjs = r.pick(2) == 1;
        Rendered {
            expr: format!("{}{expr}", r.gap()),
            decls: r.decls,
            commonjs,
            consts: r.consts,
        }
    }

    fn style() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(any::<u8>(), 1..80)
    }

    fn parses(text: &str) -> bool {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            .expect("the grammar loads");
        !parser
            .parse(text, None)
            .expect("a tree")
            .root_node()
            .has_error()
    }

    // ---- hazards --------------------------------------------------------

    /// One change that makes a config unreadable.
    enum Hazard {
        /// Replaces a whole `include`, `testMatch` or project list.
        List(&'static str),
        /// Replaces one entry of such a list.
        Entry(&'static str),
        /// Added at the end of an object in one of these roles.
        Add(&'static [&'static str], &'static str),
        /// One key spelled with a unicode escape.
        EscapedKey,
        /// The whole file, from the declarations and the config expression.
        File(fn(&Rendered) -> String),
    }

    const ANY: &[&str] = &["config", "jest", "test", "typecheck", "project"];

    const HAZARDS: &[(&str, Hazard)] = &[
        ("variable list", Hazard::List("shared")),
        ("called list", Hazard::List("globs('a/*.ts')")),
        ("spread list", Hazard::List("[...shared, 'a/*.ts']")),
        ("chosen list", Hazard::List("ci ? ['a/*.ts'] : ['b/*.ts']")),
        ("variable entry", Hazard::Entry("shared")),
        ("called entry", Hazard::Entry("glob('a')")),
        ("spread entry", Hazard::Entry("...shared")),
        ("template entry", Hazard::Entry("`${dir}/*.ts`")),
        ("spread", Hazard::Add(ANY, "...shared")),
        ("computed key", Hazard::Add(ANY, "[key]: ['a/*.ts']")),
        (
            "shorthand include",
            Hazard::Add(&["test", "typecheck"], "include"),
        ),
        (
            "include getter",
            Hazard::Add(&["test", "typecheck"], "get include() { return x; }"),
        ),
        (
            "root",
            Hazard::Add(&["config", "test", "project"], "root: 'pkg'"),
        ),
        ("dir", Hazard::Add(&["test"], "dir: 'src'")),
        ("rootDir", Hazard::Add(&["jest"], "rootDir: 'pkg'")),
        ("testRegex", Hazard::Add(&["jest"], "testRegex: 'x'")),
        ("jest projects", Hazard::Add(&["jest"], "projects: ['a']")),
        (
            "extends variable",
            Hazard::Add(&["project"], "extends: shared"),
        ),
        (
            "extends file",
            Hazard::Add(&["project"], "extends: './vitest.shared.ts'"),
        ),
        ("escaped key", Hazard::EscapedKey),
        (
            "function config",
            Hazard::File(|r| format!("{}export default () => ({});", r.decls, r.expr)),
        ),
        (
            "merged config",
            Hazard::File(|r| format!("{}export default mergeConfig({}, x);", r.decls, r.expr)),
        ),
        (
            "mutated const",
            Hazard::File(|r| {
                format!(
                    "{}const cfg = {};\ncfg.test = x;\nexport default cfg;",
                    r.decls, r.expr
                )
            }),
        ),
        (
            "reassigned let",
            Hazard::File(|r| {
                format!(
                    "{}let cfg = {};\nif (ci) {{ cfg = x; }}\nexport default cfg;",
                    r.decls, r.expr
                )
            }),
        ),
        (
            "mutated exports",
            Hazard::File(|r| {
                format!(
                    "{}module.exports = {};\nmodule.exports.testMatch = x;",
                    r.decls, r.expr
                )
            }),
        ),
        (
            "conditional exports",
            Hazard::File(|r| {
                format!(
                    "{}module.exports = {};\nif (ci) {{ module.exports = x; }}",
                    r.decls, r.expr
                )
            }),
        ),
    ];

    /// Visit every value with its role: the key it sits under, `project` for
    /// a project list's items, `glob` for an include list's.
    fn walk(j: &mut J, role: &str, visit: &mut dyn FnMut(&str, &mut J)) {
        visit(role, j);
        match j {
            J::Obj(entries) => {
                for (key, value) in entries {
                    walk(value, key.as_deref().unwrap_or("raw"), visit);
                }
            }
            J::Arr(items) => {
                let role = match role {
                    "projects" => "project",
                    "include" | "testMatch" => "glob",
                    _ => "excluded",
                };
                for item in items {
                    walk(item, role, visit);
                }
            }
            J::Str(_) | J::Raw(_) => {}
        }
    }

    /// `model` with `hazard` in one of the places it fits, chosen by `slot`,
    /// and that place's role; `None` if it fits nowhere.
    fn inject(
        model: &Model,
        hazard: &Hazard,
        slot: usize,
        style: &[u8],
    ) -> Option<(String, String)> {
        let file = model.file();
        let mut tree = model.tree();
        if let Hazard::File(f) = hazard {
            return Some((f(&render(file, &tree, style)), "file".into()));
        }
        let root = match model {
            Model::Vitest(_) => "config",
            Model::Workspace(_) => "projects",
            Model::Jest(_) => "jest",
        };
        let fits = |role: &str, j: &J| match hazard {
            Hazard::List(_) => matches!(role, "include" | "testMatch" | "projects"),
            Hazard::Entry(_) => matches!(role, "glob" | "project"),
            Hazard::Add(roles, _) => roles.contains(&role) && matches!(j, J::Obj(_)),
            Hazard::EscapedKey => matches!(j, J::Obj(e) if !e.is_empty()),
            Hazard::File(_) => false,
        };
        let mut places = 0;
        walk(&mut tree, root, &mut |role, j| {
            places += usize::from(fits(role, j));
        });
        let target = slot.checked_rem(places)?;
        let mut seen = 0;
        let mut hit = String::new();
        walk(&mut tree, root, &mut |role, j| {
            if !fits(role, j) {
                return;
            }
            seen += 1;
            if seen != target + 1 {
                return;
            }
            hit = role.to_string();
            match (hazard, j) {
                (Hazard::List(raw) | Hazard::Entry(raw), j) => *j = J::Raw(raw.to_string()),
                (Hazard::Add(_, raw), J::Obj(e)) => e.push((None, J::Raw(raw.to_string()))),
                (Hazard::EscapedKey, J::Obj(e)) => {
                    let n = e.len();
                    if let Some(k) = &mut e[slot % n].0 {
                        *k = format!("\\u{:04x}{}", k.as_bytes()[0], &k[1..]);
                    }
                }
                _ => {}
            }
        });
        Some((render(file, &tree, style).text(), hit))
    }

    // ---- properties -----------------------------------------------------

    /// How often the generator reached each shape.
    #[derive(Default)]
    struct Reach(RefCell<BTreeMap<String, usize>>);

    impl Reach {
        fn hit(&self, what: &str, when: bool) {
            *self.0.borrow_mut().entry(what.into()).or_default() += usize::from(when);
        }

        fn assert_each_at_least(&self, min: usize) {
            let counts = self.0.borrow();
            assert!(!counts.is_empty());
            for (what, n) in counts.iter() {
                assert!(*n >= min, "{what}: only {n} cases, {counts:?}");
            }
        }
    }

    #[test]
    fn literal_configs_read_exactly() {
        let reach = Reach::default();
        TestRunner::new(config())
            .run(&(model(), style()), |(model, style)| {
                let tree = model.tree();
                let rendered = render(model.file(), &tree, &style);
                let text = rendered.text();
                let expected = model.expected();
                prop_assert_eq!(&debug(&read(model.file(), &text)), &expected, "{}", text);

                // The same tree as JSON, where that is a config too.
                let json = json(&tree);
                match model {
                    Model::Vitest(_) => {}
                    Model::Workspace(_) => {
                        prop_assert_eq!(&debug(&read("vitest.workspace.json", &json)), &expected);
                    }
                    Model::Jest(_) => {
                        prop_assert_eq!(&debug(&read("jest.config.json", &json)), &expected);
                        let pkg = format!("{{\"jest\": {json}}}");
                        prop_assert_eq!(&debug(&read("package.json", &pkg)), &expected);
                    }
                }

                let (mut include, mut typecheck, mut inherit) = (false, false, false);
                let (mut inline, mut refs, mut test_match) = (false, false, false);
                walk(&mut model.tree(), "root", &mut |role, j| match (role, j) {
                    ("include", J::Arr(l)) => include |= !l.is_empty(),
                    ("testMatch", J::Arr(l)) => test_match |= !l.is_empty(),
                    ("typecheck", _) => typecheck = true,
                    _ => {}
                });
                if let Model::Vitest(Some((_, Some(items)))) | Model::Workspace(items) = &model {
                    for item in items {
                        inline |= matches!(item, Item::Inline { .. });
                        refs |= matches!(item, Item::LiteralRef | Item::GlobRef);
                    }
                }
                if let Model::Vitest(Some((test, Some(items)))) = &model {
                    inherit = test.lists.include.as_ref().is_some_and(|l| !l.is_empty())
                        && items.iter().any(|i| {
                            matches!(
                                i,
                                Item::Inline {
                                    extends: Some(true),
                                    test: Some(_)
                                }
                            )
                        });
                }
                for (what, when) in [
                    ("explicit include", include),
                    ("typecheck", typecheck),
                    ("inline project", inline),
                    ("project extending the root", inherit),
                    ("config reference", refs),
                    ("testMatch", test_match),
                    ("const", rendered.consts > 0),
                    ("define call", text.contains("define")),
                    ("as const", text.contains(" as const")),
                    ("satisfies", text.contains(" satisfies ")),
                    ("comment", text.contains("// ") || text.contains("/* ")),
                    ("module.exports", rendered.commonjs),
                    ("export default", !rendered.commonjs),
                ] {
                    reach.hit(what, when);
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        reach.assert_each_at_least(10);
    }

    #[test]
    fn non_literal_values_are_unknown() {
        let reach = Reach::default();
        TestRunner::new(config())
            .run(
                &(model(), style(), any::<usize>()),
                |(model, style, slot)| {
                    for (name, hazard) in HAZARDS {
                        let Some((text, role)) = inject(&model, hazard, slot, &style) else {
                            continue;
                        };
                        // Unknown because of the hazard, not a syntax error.
                        prop_assert!(parses(&text), "{name} doesn't parse:\n{text}");
                        let rules = read(model.file(), &text);
                        prop_assert!(
                            matches!(rules, Rules::Unknown),
                            "{name} in {role} read as {rules:?}:\n{text}"
                        );
                        reach.hit(name, true);
                        if let Hazard::Add(..) = hazard {
                            reach.hit(&format!("{name} in {role}"), true);
                        }
                    }
                    Ok(())
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            HAZARDS
                .iter()
                .all(|(name, _)| reach.0.borrow().contains_key(*name)),
            "a hazard was never injected"
        );
        for role in ANY {
            assert!(reach.0.borrow().contains_key(&format!("spread in {role}")));
        }
        reach.assert_each_at_least(10);
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn layout_does_not_matter(model in model(), a in style(), b in style()) {
            let tree = model.tree();
            let [a, b] = [a, b].map(|s| render(model.file(), &tree, &s).text());
            let [ra, rb] = [&a, &b].map(|t| debug(&read(model.file(), t)));
            prop_assert_eq!(&ra, &rb, "{}\n---\n{}", a, b);
            prop_assert_eq!(ra, model.expected());
        }

        #[test]
        fn never_panics(
            model in model(),
            style in style(),
            cut in any::<prop::sample::Index>(),
            garbage in prop_oneof![
                prop::collection::vec(any::<char>(), 0..12),
                prop::collection::vec(
                    prop::sample::select("{}[]()'\"`\\/*!?$.,:;=<>@+|-\n\u{e9}a".chars().collect::<Vec<_>>()),
                    0..12,
                ),
            ],
            random in prop::collection::vec(any::<char>(), 0..80),
        ) {
            let tree = model.tree();
            let garbage: String = garbage.into_iter().collect();
            let mut texts = vec![random.into_iter().collect::<String>()];
            for text in [render(model.file(), &tree, &style).text(), json(&tree)] {
                let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
                let (head, tail) = text.split_at(cuts[cut.index(cuts.len())]);
                texts.push(head.to_string());
                texts.push(format!("{head}{garbage}"));
                texts.push(format!("{head}{garbage}{tail}"));
            }
            // Garbage in a glob, where it can't break the config's syntax.
            texts.push(format!("export default {{ test: {{ include: [{garbage:?}] }} }}"));
            texts.push(format!("{{\"jest\": {{\"testMatch\": [{}]}}}}", Json::from(garbage.as_str())));
            for text in &texts {
                for name in [
                    "vitest.config.ts",
                    "vitest.workspace.ts",
                    "jest.config.js",
                    "jest.config.json",
                    "vitest.workspace.json",
                    "package.json",
                ] {
                    read(name, text).names("src/a.test.ts");
                }
            }
        }
    }

    /// Bugs the properties cover, as named cases. `None` is unknown;
    /// otherwise each project's `include`.
    #[test]
    fn regressions() {
        type Want = Option<&'static [&'static [&'static str]]>;
        let cases: &[(&str, &str, &str, Want)] = &[
            (
                "a spread after `include` may override it",
                "vitest.config.ts",
                "export default { test: { typecheck: { include: ['a/*.ts'], exclude: ['b/*.ts'], ...shared } } };",
                None,
            ),
            (
                "keys after a spread are certain",
                "vitest.config.ts",
                "export default { test: { typecheck: { ...shared, include: ['a/*.ts'], exclude: [] } } };",
                Some(&[&[VITEST_INCLUDE], &["a/*.ts"]]),
            ),
            (
                "module.exports changed after it is set",
                "jest.config.js",
                "module.exports = { testMatch: ['a/*.js'] };\nmodule.exports.testMatch = ['b/*.js'];",
                None,
            ),
            (
                "a comment first in parentheses",
                "vitest.config.ts",
                "export default { test: { include: (/* c */ ['a/*.ts']) } };",
                Some(&[&["a/*.ts"]]),
            ),
            (
                "extends a variable",
                "vitest.workspace.ts",
                "export default [{ extends: shared, test: { include: ['a/*.ts'] } }];",
                None,
            ),
            (
                "extends a file we don't read",
                "vitest.workspace.ts",
                "export default [{ extends: './vitest.shared.ts', test: { include: ['a/*.ts'] } }];",
                None,
            ),
            (
                "extends a sibling config, which is read on its own",
                "vitest.workspace.ts",
                "export default [{ extends: './vitest.config.ts', test: { include: ['a/*.ts'] } }];",
                Some(&[&["a/*.ts"]]),
            ),
            (
                "`extends: false` inherits nothing",
                "vitest.config.ts",
                "export default { test: { include: ['a/*.ts'], projects: [{ extends: false, test: { include: ['b/*.ts'] } }] } };",
                Some(&[&["a/*.ts"], &["b/*.ts"]]),
            ),
            (
                "an escaped key",
                "vitest.config.ts",
                r"export default { test: { incl\u0075de: ['a/*.ts'] } };",
                None,
            ),
            (
                "an escaped shorthand key",
                "vitest.config.ts",
                r"const include = ['a/*.ts']; export default { test: { incl\u0075de } };",
                None,
            ),
        ];
        let mut failed = Vec::new();
        for (what, name, text, want) in cases {
            assert!(parses(text), "{what}: {text}");
            let want = match want {
                None => debug(&Rules::Unknown),
                Some(projects) => debug(&Rules::Known {
                    projects: projects
                        .iter()
                        .map(|p| Project {
                            include: compile(p),
                            exclude: Vec::new(),
                        })
                        .collect(),
                    cli: String::new(),
                    refs: Vec::new(),
                }),
            };
            if debug(&read(name, text)) != want {
                failed.push(*what);
            }
        }
        assert!(failed.is_empty(), "wrong rules: {failed:#?}");
    }
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    /// What `spec` becomes under each alias that matches it (`?` when
    /// computed), and whether the config is unreadable.
    fn applied(name: &str, text: &str, spec: &str) -> (Vec<String>, bool) {
        let aliases = aliases(name, text);
        let hits = aliases.entries.iter().filter_map(|a| a.apply(spec));
        let hits = hits.flat_map(|t| t.unwrap_or_else(|| vec!["?".to_string()]));
        (hits.collect(), aliases.unreadable)
    }

    #[test]
    fn vite_aliases() {
        // `(config, spec, results, unreadable)`
        let cases: &[(&str, &str, &[&str], bool)] = &[
            (
                "{ resolve: { alias: { '@': '/src' } } }",
                "@/a",
                &["/src/a"],
                false,
            ),
            (
                "{ resolve: { alias: { '@': '/src' } } }",
                "@",
                &["/src"],
                false,
            ),
            (
                "{ resolve: { alias: { '@': '/src' } } }",
                "@x/a",
                &[],
                false,
            ),
            (
                "{ resolve: { alias: { '@/': './src/' } } }",
                "@/a",
                &["./src/a"],
                false,
            ),
            ("{ resolve: { alias: { a: 'b' } } }", "a/c", &["b/c"], false),
            (
                "{ test: { alias: { '~': '/t' } } }",
                "~/a",
                &["/t/a"],
                false,
            ),
            (
                "{ resolve: { alias: [{ find: '@', replacement: '/src' }] } }",
                "@/a",
                &["/src/a"],
                false,
            ),
            (
                "{ test: { projects: ['packages/*', { test: { alias: { p: '/p' } } }] } }",
                "p",
                &["/p"],
                false,
            ),
            (
                "{ root: 'web', resolve: { alias: { '@': '/src' } } }",
                "@/a",
                &["/web/src/a"],
                false,
            ),
            (
                "{ root: dir(), resolve: { alias: { '@': '/src' } } }",
                "@/a",
                &["?"],
                false,
            ),
            (
                "{ resolve: { alias: { '@': resolve('src') } } }",
                "@/a",
                &["?"],
                false,
            ),
            ("{ resolve: { alias: { '': '/src' } } }", "a", &[], false),
            // Not readable, at least not all of it.
            (
                "{ resolve: { alias: { ...x, '@': '/src' } } }",
                "@/a",
                &["/src/a"],
                true,
            ),
            (
                "{ resolve: { alias: [{ find: /^@/, replacement: '/s' }] } }",
                "@/a",
                &[],
                true,
            ),
            ("{ resolve: { alias: [...x] } }", "@/a", &[], true),
            ("{ resolve: { alias: make() } }", "@/a", &[], true),
            ("{ ...base }", "@/a", &[], true),
            ("mergeConfig(a, b)", "@/a", &[], true),
            ("defineConfig(() => ({}))", "@/a", &[], true),
            // No alias at all.
            (
                "{ plugins: [react()], test: { globals: true } }",
                "@/a",
                &[],
                false,
            ),
        ];
        for (config, spec, want, unreadable) in cases {
            let text = format!("export default {config};\n");
            let got = applied("vite.config.ts", &text, spec);
            assert_eq!(
                got,
                (want.iter().map(|w| w.to_string()).collect(), *unreadable),
                "{config}"
            );
        }
        let workspace = "export default ['a', { resolve: { alias: { '@': '/src' } } }];\n";
        let got = applied("vitest.workspace.ts", workspace, "@/a");
        assert_eq!(got, (vec!["/src/a".to_string()], false));
        assert!(aliases("vite.config.ts", "const a = 1;\n").unreadable);
    }

    #[test]
    fn jest_aliases() {
        // `(pattern, target, spec, results, unreadable)`, as JSON.
        let cases: &[(&str, &str, &str, &[&str], bool)] = &[
            (
                "^@/(.*)$",
                r#""<rootDir>/src/$1""#,
                "@/a/b",
                &["/src/a/b"],
                false,
            ),
            ("^@/(.*)$", r#""<rootDir>/src/$1""#, "x/@/a", &[], false),
            ("^@/(.+)$", r#""<rootDir>/src/$1""#, "@/", &[], false),
            (
                "^@/(.*)$",
                r#"["<rootDir>/a/$1", "./b/$1"]"#,
                "@/x",
                &["/a/x", "./b/x"],
                false,
            ),
            ("^(.*)\\\\.js$", r#""$1""#, "./a.js", &["./a"], false),
            ("^a(.*)a$", r#""$1""#, "a", &[], false),
            ("^x$", r#""y""#, "x", &["y"], false),
            ("^x$", r#""y""#, "xx", &[], false),
            ("^x", r#""y""#, "xx", &["y"], false),
            ("x$", r#""y""#, "ax", &["y"], false),
            ("é", r#""y""#, "aéb", &["y"], false),
            ("/(.*)/", r#""$1""#, "a/b/c/d", &["b/c"], false),
            (
                "\\\\.css$",
                r#""<rootDir>/style.js""#,
                "./a.css",
                &["/style.js"],
                false,
            ),
            ("^x$", r#""$1""#, "x", &["?"], false),
            ("^(.*)$", r#""$2""#, "x", &["?"], false),
            ("^(.*)$", r#""/abs/$1""#, "x", &["?"], false),
            ("^(.*)$", "null", "x", &["?"], false),
            (
                "^\\\\$lib/(.*)$",
                r#""<rootDir>/$lib/$1""#,
                "$lib/a",
                &["/$lib/a"],
                false,
            ),
            ("\\\\.(css|less)$", r#""y""#, "./a.css", &[], true),
            ("^\\\\w+$", r#""y""#, "x", &[], true),
            ("^(.*)/(.*)$", r#""$1""#, "a/b", &[], true),
            ("a.b", r#""y""#, "a.b", &[], true),
            ("\\\\", r#""y""#, "a", &[], true),
        ];
        for (pattern, target, spec, want, unreadable) in cases {
            let config = format!("{{\"moduleNameMapper\": {{\"{pattern}\": {target}}}}}");
            let want: (Vec<String>, bool) =
                (want.iter().map(|w| w.to_string()).collect(), *unreadable);
            assert_eq!(applied("jest.config.json", &config, spec), want, "{config}");
            let package = format!("{{\"jest\": {config}}}");
            assert_eq!(applied("package.json", &package, spec), want, "{config}");
        }
        for (config, want) in [
            (
                r#"{"rootDir": "..", "moduleNameMapper": {"^x$": "<rootDir>/x"}}"#,
                "/../x",
            ),
            (
                r#"{"projects": ["a", {"rootDir": "<rootDir>/p", "moduleNameMapper": {"^x$": "<rootDir>/x"}}]}"#,
                "/p/x",
            ),
            (
                r#"{"rootDir": 1, "moduleNameMapper": {"^x$": "<rootDir>/x"}}"#,
                "?",
            ),
        ] {
            let got = applied("jest.config.json", config, "x");
            assert_eq!(got, (vec![want.to_string()], false), "{config}");
        }
        assert_eq!(aliases("package.json", "{}"), Aliases::default());
        assert!(aliases("package.json", "{").unreadable);
        assert!(aliases("jest.config.js", "module.exports = make();\n").unreadable);
    }
}
