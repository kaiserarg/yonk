//! Static reading of Vitest and Jest configs: the `include` /
//! `typecheck.include` globs of each Vitest project and Jest's `testMatch`,
//! so [`Ecma::config_test`](super::ecma::Ecma) can match a file against them
//! exactly. Only literal configs are read (an object literal, optionally
//! behind `defineConfig` / `defineProject` / `defineWorkspace`, `satisfies`
//! or a top-level `const`); anything computed (a spread, a function config,
//! `mergeConfig`, a `root`, `dir` or `rootDir` option, Jest `testRegex` or
//! `projects`, a glob this dialect can't model) makes the config
//! [`Rules::Unknown`] and the caller keeps its old, wider text match.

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
/// computed key, so keys not listed may still be present.
#[derive(Debug)]
enum Val {
    Obj {
        entries: Vec<(String, Val)>,
        open: bool,
    },
    Arr(Vec<Val>),
    Str(String),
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
                let inherit = item.get("extends")?.and(parent);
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
        }
    }
    let eval = Eval { src: text, root };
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
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    match child.kind() {
                        "pair" => {
                            let key = child.child_by_field_name("key").and_then(|k| self.key(k));
                            let value = child.child_by_field_name("value");
                            match (key, value) {
                                (Some(k), Some(v)) => entries.push((k, self.val(v, d))),
                                _ => open = true,
                            }
                        }
                        "shorthand_property_identifier" => {
                            let name = node_text(child, self.src);
                            entries.push((name.to_string(), self.ident(name, d)));
                        }
                        "method_definition" => {
                            match child.child_by_field_name("name").and_then(|k| self.key(k)) {
                                Some(k) => entries.push((k, Val::Unknown)),
                                None => open = true,
                            }
                        }
                        "comment" => {}
                        _ => open = true,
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
            | "non_null_expression" => node
                .named_child(0)
                .map_or(Val::Unknown, |inner| self.val(inner, d)),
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

    fn key(&self, node: Node) -> Option<String> {
        match node.kind() {
            "property_identifier" => Some(node_text(node, self.src).to_string()),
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
