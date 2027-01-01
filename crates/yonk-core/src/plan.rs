//! `yonk plan`: before any code exists, predict which tasks in a list will
//! touch the same functions and suggest an order. Bead yonk-dff.12.
//!
//! 1. [`parse_tasks`] reads a task list: JSON (an array of tasks, or
//!    `{"tasks": [...]}`) or markdown (one list item or heading per task,
//!    with optional `paths:` / `symbols:` lines under it). Backticked words in
//!    a title are hints too: `` `src/a.ts` `` is a path, `` `parseConfig` `` a
//!    symbol.
//! 2. [`EntityIndex`] parses the repo's supported source files once and
//!    indexes their named entities, so a symbol like `area` or `Circle.area`
//!    resolves to `src/shapes.ts::Circle.area`.
//! 3. [`plan`] maps every task to a footprint (entities, whole files or
//!    directories, and symbols not found in the repo), builds the overlap
//!    graph and colours it greedily: each group can run in parallel, groups
//!    run in order, and every overlapping pair is listed with its reasons.
//!
//! The prediction errs on the side of overlap: an ambiguous symbol maps to
//! every entity with that name, a class covers its methods, and two tasks
//! naming the same unknown symbol are serialised. A missed collision costs a
//! merge conflict; a spurious one only costs some parallelism.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::parse::{last_part, member_keys, names_key, parse_entities};
use crate::{EntityKind, Language};

/// Version of the JSON plan (`yonk plan --json`).
pub const SCHEMA_VERSION: u32 = 1;

/// Files larger than this are not parsed (same cap as the merge driver).
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Directories never walked when the repo is not a git repository.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "vendor", "dist", "build"];

/// Errors that stop planning.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("invalid task list JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("task {0} has an empty title")]
    EmptyTitle(usize),
    #[error("duplicate task id {0:?}")]
    DuplicateId(String),
    #[error("the task list is empty")]
    NoTasks,
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// One task of the list, as written by the orchestrator.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Task {
    /// Short id; defaults to `T1`, `T2`, ... in list order.
    #[serde(default)]
    pub id: String,
    pub title: String,
    /// Files or directories the task will edit, repo-relative.
    #[serde(default, alias = "files")]
    pub paths: Vec<String>,
    /// Functions, classes or methods the task will edit: `name`,
    /// `Class.method` or `path::name`.
    #[serde(default)]
    pub symbols: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TaskList {
    Bare(Vec<Task>),
    Wrapped { tasks: Vec<Task> },
}

/// Parse a JSON or markdown task list. JSON is detected by its first
/// non-blank character (`[` or `{`).
pub fn parse_tasks(text: &str) -> Result<Vec<Task>, PlanError> {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    let mut tasks = if trimmed.starts_with('[') || trimmed.starts_with('{') {
        match serde_json::from_str::<TaskList>(trimmed)? {
            TaskList::Bare(t) | TaskList::Wrapped { tasks: t } => t,
        }
    } else {
        // Not `trimmed`: that would un-indent the first line.
        parse_markdown(text.trim_start_matches('\u{feff}'))
    };
    if tasks.is_empty() {
        return Err(PlanError::NoTasks);
    }
    let mut seen = BTreeSet::new();
    for (i, task) in tasks.iter_mut().enumerate() {
        task.title = task.title.trim().to_string();
        if task.title.is_empty() {
            return Err(PlanError::EmptyTitle(i + 1));
        }
        task.id = task.id.trim().to_string();
        if task.id.is_empty() {
            task.id = format!("T{}", i + 1);
        }
        if !seen.insert(task.id.clone()) {
            return Err(PlanError::DuplicateId(task.id.clone()));
        }
    }
    Ok(tasks)
}

/// Markdown: a task starts at a top-level list item (`-`, `*`, `+`, `1.`) or
/// a heading; indented lines or plain lines after it may carry
/// `paths: a, b` / `files: ...` / `symbols: ...`. Other lines are ignored.
fn parse_markdown(text: &str) -> Vec<Task> {
    let mut tasks: Vec<Task> = Vec::new();
    for line in text.lines() {
        let indented = line.starts_with(' ') || line.starts_with('\t');
        let body = strip_bullet(line.trim());
        if let Some((key, value)) = body.split_once(':') {
            let list = || {
                value
                    .split([',', ' '])
                    .map(|s| s.trim().trim_matches('`'))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            let key = key.trim().to_ascii_lowercase();
            if let Some(task) = tasks.last_mut() {
                match key.as_str() {
                    "paths" | "path" | "files" | "file" => {
                        task.paths.extend(list());
                        continue;
                    }
                    "symbols" | "symbol" | "functions" => {
                        task.symbols.extend(list());
                        continue;
                    }
                    _ => {}
                }
            }
        }
        let trimmed = line.trim();
        let heading = trimmed.starts_with('#');
        let item = !indented && body.len() < trimmed.len() && !heading;
        if heading || item {
            let title = if heading {
                trimmed.trim_start_matches('#').trim()
            } else {
                body
            };
            // `- [ ] title` checkboxes.
            let title = title
                .strip_prefix("[ ]")
                .or_else(|| title.strip_prefix("[x]"))
                .unwrap_or(title)
                .trim();
            if !title.is_empty() {
                tasks.push(Task {
                    title: title.to_string(),
                    ..Task::default()
                });
            }
        }
    }
    tasks
}

/// `- x`, `* x`, `+ x`, `12. x` -> `x`; anything else unchanged.
fn strip_bullet(s: &str) -> &str {
    for b in ["- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(b) {
            return rest.trim_start();
        }
    }
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        if let Some(rest) = s[digits..]
            .strip_prefix(". ")
            .or_else(|| s[digits..].strip_prefix(") "))
        {
            return rest.trim_start();
        }
    }
    s
}

/// A named entity in the repo: `path::name`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityRef {
    pub path: String,
    pub name: String,
}

impl std::fmt::Display for EntityRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}::{}", self.path, self.name)
    }
}

/// Every named entity of the repo's supported source files.
#[derive(Debug, Default, Clone)]
pub struct EntityIndex {
    entities: Vec<EntityRef>,
    /// Full name (`Circle.area`) and last segment (`area`) -> indices.
    by_name: HashMap<String, Vec<usize>>,
    /// Files that could not be parsed (syntax error, not UTF-8).
    pub skipped: Vec<String>,
}

impl EntityIndex {
    /// Index `(repo-relative path, source)` pairs; unsupported languages are
    /// ignored and files that fail to parse are listed in `skipped`.
    pub fn from_sources<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut index = Self::default();
        for (path, src) in files {
            index.add(path, src);
        }
        index
    }

    /// Index every supported file of the repo at `root`: tracked and
    /// untracked-but-not-ignored files when `root` is in a git repository,
    /// else a directory walk that skips hidden and build directories.
    pub fn from_repo(root: &Path) -> Result<Self, PlanError> {
        let files = match git_files(root) {
            Some(files) => files,
            None => {
                let mut files = Vec::new();
                walk(root, root, &mut files).map_err(|source| PlanError::Io {
                    path: root.display().to_string(),
                    source,
                })?;
                files
            }
        };
        let mut index = Self::default();
        for rel in files {
            let abs = root.join(&rel);
            if Language::from_path(&abs).is_none() {
                continue;
            }
            match std::fs::metadata(&abs) {
                Ok(m) if m.is_file() && m.len() <= MAX_FILE_BYTES => {}
                _ => continue,
            }
            match std::fs::read_to_string(&abs) {
                Ok(src) => index.add(&rel, &src),
                Err(_) => index.skipped.push(rel),
            }
        }
        Ok(index)
    }

    fn add(&mut self, path: &str, src: &str) {
        let path = normalize(path);
        let Some(lang) = Language::from_path(Path::new(&path)) else {
            return;
        };
        let Ok(entities) = parse_entities(lang, src) else {
            self.skipped.push(path);
            return;
        };
        for e in entities {
            if matches!(e.kind, EntityKind::Interstitial | EntityKind::Import) {
                continue;
            }
            let i = self.entities.len();
            let last = last_segment(&e.name).to_string();
            if last != e.name {
                self.by_name.entry(last).or_default().push(i);
            }
            self.by_name.entry(e.name.clone()).or_default().push(i);
            self.entities.push(EntityRef {
                path: path.clone(),
                name: e.name,
            });
        }
    }

    /// Number of indexed entities.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// Entities a symbol may name: exact name or last segment. A TS/JS member
    /// also answers to the other spellings of its name (`C['k']` for `C.k`).
    fn lookup(&self, symbol: &str) -> impl Iterator<Item = &EntityRef> {
        let named = |name: &str| self.by_name.get(name).into_iter().flatten();
        let keys = match self.by_name.contains_key(symbol) {
            true => Vec::new(),
            false => member_keys(Language::TypeScript, symbol),
        };
        let spelled = keys.into_iter().flat_map(move |key| {
            named(&key).filter(move |&&i| {
                let e = &self.entities[i];
                last_segment(&e.name) != e.name && names_key(&e.path, &key, symbol)
            })
        });
        let hits: Vec<usize> = named(symbol).chain(spelled).copied().collect();
        hits.into_iter().map(|i| &self.entities[i])
    }
}

/// `git ls-files` relative to `root`, or `None` when git is unavailable or
/// `root` is not in a repository.
fn git_files(root: &Path) -> Option<Vec<String>> {
    let out = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut files: Vec<String> = text
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    files.dedup();
    Some(files)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = std::fs::symlink_metadata(&path).map(|m| m.file_type()) else {
            continue;
        };
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name) {
                walk(root, &path, out)?;
            }
        } else if ft.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(())
}

/// `./src//a.ts/` and `app/../src/a.ts` -> `src/a.ts`. A `..` that leaves the
/// repo is kept.
fn normalize(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let mut segments: Vec<&str> = Vec::new();
    for s in path.split('/') {
        match s {
            "" | "." => {}
            ".." if segments.last().is_some_and(|last| *last != "..") => {
                segments.pop();
            }
            _ => segments.push(s),
        }
    }
    segments.join("/")
}

/// `outer` is `inner` or a directory containing it.
fn covers(outer: &str, inner: &str) -> bool {
    outer.is_empty()
        || inner == outer
        || (inner.len() > outer.len()
            && inner.starts_with(outer)
            && inner.as_bytes()[outer.len()] == b'/')
}

/// `C.k` -> `k`, `C.'a.b'` -> `'a.b'`, `C.[A.b]` -> `[A.b]`.
fn last_segment(name: &str) -> &str {
    if name.ends_with(['\'', '"', ']']) {
        last_part(name)
    } else {
        name.rsplit('.').next().unwrap_or(name)
    }
}

/// Two entity names of one file overlap when equal or one is a class and
/// the other its member (`Circle` and `Circle.area`).
fn names_overlap(a: &str, b: &str) -> bool {
    a == b || covers_member(a, b) || covers_member(b, a)
}

fn covers_member(outer: &str, inner: &str) -> bool {
    inner.len() > outer.len() && inner.starts_with(outer) && inner.as_bytes()[outer.len()] == b'.'
}

/// What one task is predicted to touch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Footprint {
    /// Entities, as `path::name`.
    pub entities: BTreeSet<String>,
    /// Whole files or directories (paths with no resolved symbol inside).
    pub paths: BTreeSet<String>,
    /// Symbols not found in the repo (new code, or a typo).
    pub unresolved: BTreeSet<String>,
}

impl Footprint {
    fn is_empty(&self) -> bool {
        self.entities.is_empty() && self.paths.is_empty() && self.unresolved.is_empty()
    }
}

/// One task with its predicted footprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedTask {
    pub id: String,
    pub title: String,
    #[serde(flatten)]
    pub footprint: Footprint,
}

/// Two tasks predicted to touch the same code: run them one after another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Overlap {
    /// The task that runs first (earlier in the list).
    pub first: String,
    pub then: String,
    /// What they share: `path::name`, a path, or `symbol name`.
    pub reasons: Vec<String>,
}

/// The suggested schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub schema_version: u32,
    pub tasks: Vec<PlannedTask>,
    /// Groups of task ids: the tasks of a group can run in parallel; groups
    /// run in order.
    pub groups: Vec<Vec<String>>,
    /// Every overlapping pair, in list order.
    pub serialize: Vec<Overlap>,
    /// Tasks with no paths and no symbols: their footprint is unknown, so
    /// the plan cannot see their collisions.
    pub unmapped: Vec<String>,
}

impl Plan {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }
}

/// Backticked words of a title: `(paths, symbols)`.
fn title_hints(title: &str) -> (Vec<String>, Vec<String>) {
    let (mut paths, mut symbols) = (Vec::new(), Vec::new());
    for (i, word) in title.split('`').enumerate() {
        if i % 2 == 0 {
            continue; // outside backticks
        }
        let word = word.trim().trim_end_matches("()");
        if word.is_empty() || word.contains(char::is_whitespace) {
            continue;
        }
        if word.contains("::") || is_identifier(word) && !looks_like_file(word) {
            symbols.push(word.to_string());
        } else if word.contains('/') || looks_like_file(word) {
            paths.push(word.to_string());
        }
    }
    (paths, symbols)
}

fn is_identifier(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '.')
}

fn looks_like_file(s: &str) -> bool {
    Language::from_path(Path::new(s)).is_some()
}

/// Map one task to its footprint.
fn footprint(task: &Task, index: &EntityIndex) -> Footprint {
    let (hint_paths, hint_symbols) = title_hints(&task.title);
    let paths: BTreeSet<String> = task
        .paths
        .iter()
        .chain(&hint_paths)
        .map(|p| normalize(p))
        .collect();
    let mut fp = Footprint::default();
    let mut used_paths = BTreeSet::new();
    for sym in task.symbols.iter().chain(&hint_symbols) {
        let sym = sym.trim().trim_end_matches("()");
        if sym.is_empty() {
            continue;
        }
        // `path::name` pins the symbol to one path. The name itself may hold
        // `::` (Rust's `fmt::Display for Point.fmt`), so split at the first.
        let (pinned, name) = match sym.split_once("::") {
            Some((p, n)) if !p.is_empty() && !n.is_empty() => (Some(normalize(p)), n),
            _ => (None, sym),
        };
        let hits: Vec<&EntityRef> = index.lookup(name).collect();
        let within = |e: &&EntityRef, scope: &str| covers(scope, &e.path);
        let chosen: Vec<&EntityRef> = match &pinned {
            Some(p) => hits.iter().copied().filter(|e| within(e, p)).collect(),
            None => {
                // Prefer matches inside the task's own paths.
                let scoped: Vec<&EntityRef> = hits
                    .iter()
                    .copied()
                    .filter(|e| paths.iter().any(|p| within(e, p)))
                    .collect();
                if scoped.is_empty() {
                    hits
                } else {
                    scoped
                }
            }
        };
        if chosen.is_empty() {
            match pinned {
                // A new symbol in a known file: the task touches that file.
                Some(p) => {
                    fp.paths.insert(p);
                }
                None => {
                    fp.unresolved.insert(name.to_string());
                }
            }
            continue;
        }
        for e in chosen {
            for p in paths.iter().filter(|p| covers(p, &e.path)) {
                used_paths.insert(p.clone());
            }
            fp.entities.insert(e.to_string());
        }
    }
    // A path with a resolved symbol inside is narrowed to that symbol.
    fp.paths
        .extend(paths.into_iter().filter(|p| !used_paths.contains(p)));
    fp
}

/// Split a `path::name` entity string at the first `::`; the name may hold more.
fn split_entity(e: &str) -> (&str, &str) {
    e.split_once("::").unwrap_or((e, ""))
}

/// Why two footprints overlap; empty when they don't.
fn overlap(a: &Footprint, b: &Footprint) -> Vec<String> {
    let mut reasons = BTreeSet::new();
    for ea in &a.entities {
        let (pa, na) = split_entity(ea);
        for eb in &b.entities {
            let (pb, nb) = split_entity(eb);
            if pa == pb && names_overlap(na, nb) {
                reasons.insert(if na.len() <= nb.len() { ea } else { eb }.clone());
            }
        }
    }
    let path_vs_entities =
        |paths: &BTreeSet<String>, ents: &BTreeSet<String>, out: &mut BTreeSet<String>| {
            for p in paths {
                for e in ents {
                    if covers(p, split_entity(e).0) {
                        out.insert(e.clone());
                    }
                }
            }
        };
    path_vs_entities(&a.paths, &b.entities, &mut reasons);
    path_vs_entities(&b.paths, &a.entities, &mut reasons);
    for pa in &a.paths {
        for pb in &b.paths {
            if covers(pa, pb) {
                reasons.insert(pb.clone());
            } else if covers(pb, pa) {
                reasons.insert(pa.clone());
            }
        }
    }
    for s in a.unresolved.intersection(&b.unresolved) {
        reasons.insert(format!("symbol {s} (not found in the repo)"));
    }
    reasons.into_iter().collect()
}

/// Build the plan: footprints, the overlap graph, and parallel groups.
///
/// Groups come from a greedy colouring in list order: each task joins the
/// first group holding no task it overlaps (and no earlier than the group
/// after its latest overlapping predecessor), so list order is kept between
/// overlapping tasks.
pub fn plan(tasks: &[Task], index: &EntityIndex) -> Plan {
    let planned: Vec<PlannedTask> = tasks
        .iter()
        .map(|t| PlannedTask {
            id: t.id.clone(),
            title: t.title.clone(),
            footprint: footprint(t, index),
        })
        .collect();
    let n = planned.len();
    let mut serialize = Vec::new();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        for j in i + 1..n {
            let reasons = overlap(&planned[i].footprint, &planned[j].footprint);
            if !reasons.is_empty() {
                preds[j].push(i);
                serialize.push(Overlap {
                    first: planned[i].id.clone(),
                    then: planned[j].id.clone(),
                    reasons,
                });
            }
        }
    }
    let mut group_of = vec![0usize; n];
    let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for j in 0..n {
        let g = preds[j].iter().map(|&i| group_of[i] + 1).max().unwrap_or(0);
        group_of[j] = g;
        groups.entry(g).or_default().push(planned[j].id.clone());
    }
    let unmapped = planned
        .iter()
        .filter(|t| t.footprint.is_empty())
        .map(|t| t.id.clone())
        .collect();
    Plan {
        schema_version: SCHEMA_VERSION,
        tasks: planned,
        groups: groups.into_values().collect(),
        serialize,
        unmapped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: &str = "export function area(r: number) {\n  return r * r;\n}\n\nexport function perimeter(r: number) {\n  return 2 * r;\n}\n";
    const CONFIG: &str =
        "def load_config(path):\n    return {}\n\n\ndef save_config(path, data):\n    pass\n";
    const CIRCLE: &str =
        "export class Circle {\n  radius = 1;\n  grow() {\n    this.radius++;\n  }\n}\n";

    fn index() -> EntityIndex {
        EntityIndex::from_sources([
            ("src/shapes.ts", SHAPES),
            ("app/config.py", CONFIG),
            ("src/circle.ts", CIRCLE),
            ("README.md", "# readme\n"),
        ])
    }

    fn task(title: &str, paths: &[&str], symbols: &[&str]) -> Task {
        Task {
            id: String::new(),
            title: title.into(),
            paths: paths.iter().map(|s| s.to_string()).collect(),
            symbols: symbols.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn run(tasks: Vec<Task>) -> Plan {
        let mut tasks = tasks;
        for (i, t) in tasks.iter_mut().enumerate() {
            t.id = format!("T{}", i + 1);
        }
        plan(&tasks, &index())
    }

    #[test]
    fn plan_overlap_detects_shared_function() {
        let p = run(vec![
            task("Speed up area", &[], &["area"]),
            task("Add units to area", &["src/shapes.ts"], &["area"]),
            task("Fix perimeter", &[], &["perimeter"]),
        ]);
        assert_eq!(p.serialize.len(), 1, "{p:#?}");
        assert_eq!(p.serialize[0].first, "T1");
        assert_eq!(p.serialize[0].then, "T2");
        assert_eq!(p.serialize[0].reasons, vec!["src/shapes.ts::area"]);
        assert_eq!(p.groups, vec![vec!["T1", "T3"], vec!["T2"]]);
        // The path was narrowed to the symbol, so it doesn't collide with T3.
        assert!(p.tasks[1].footprint.paths.is_empty());
    }

    #[test]
    fn plan_disjoint_tasks_run_in_parallel() {
        let p = run(vec![
            task("Area", &[], &["area"]),
            task("Perimeter", &[], &["src/shapes.ts::perimeter"]),
            task("Config loading", &[], &["load_config"]),
            task("Grow circles", &[], &["Circle.grow"]),
            task("Docs", &["docs/"], &[]),
        ]);
        assert!(p.serialize.is_empty(), "{p:#?}");
        assert_eq!(p.groups, vec![vec!["T1", "T2", "T3", "T4", "T5"]]);
        assert!(p.unmapped.is_empty());
    }

    /// Table: footprints of two tasks -> whether they overlap.
    #[test]
    fn overlap_table() {
        let cases: &[(&str, Task, Task, bool)] = &[
            (
                "class covers its method",
                task("a", &[], &["Circle"]),
                task("b", &[], &["grow"]),
                true,
            ),
            (
                "directory covers entity",
                task("a", &["src"], &[]),
                task("b", &[], &["load_config", "area"]),
                true,
            ),
            (
                "file covers entity",
                task("a", &["app/config.py"], &[]),
                task("b", &[], &["save_config"]),
                true,
            ),
            (
                "sibling directories",
                task("a", &["src/a"], &[]),
                task("b", &["src/ab"], &[]),
                false,
            ),
            (
                "same unknown symbol",
                task("a", &[], &["newThing"]),
                task("b", &[], &["newThing"]),
                true,
            ),
            (
                "different unknown symbols",
                task("a", &[], &["newThing"]),
                task("b", &[], &["otherThing"]),
                false,
            ),
            (
                "title backtick hints",
                task("Rework `area()`", &[], &[]),
                task("Touch `src/shapes.ts`", &[], &[]),
                true,
            ),
            (
                "pinned new symbol touches its file",
                task("a", &[], &["src/shapes.ts::volume"]),
                task("b", &[], &["perimeter"]),
                true,
            ),
        ];
        for (name, a, b, want) in cases {
            let p = run(vec![a.clone(), b.clone()]);
            assert_eq!(!p.serialize.is_empty(), *want, "{name}: {p:#?}");
        }
    }

    #[test]
    fn a_member_is_named_in_any_spelling() {
        let src = "class C {\n  'k'() {}\n  \"a.b\"() {}\n  [A.b]() {}\n}\nfunction f() {}\n";
        let idx = EntityIndex::from_sources([("a.ts", src), ("b.py", "class C:\n    k = 1\n")]);
        for (symbol, want) in [
            ("C.'k'", &["C.k"][..]),
            ("C[\"k\"]", &["C.k"]),
            ("'k'", &["C.k"]),
            ("\"a.b\"", &["C.'a.b'"]),
            ("C['a.b']", &["C.'a.b'"]),
            ("[A.b]", &["C.[A.b]"]),
            ("[A['b']]", &["C.[A.b]"]),
            ("b]", &[]),
            ("'f'", &[]),
            ("'j'", &[]),
        ] {
            let got: Vec<&str> = idx.lookup(symbol).map(|e| e.name.as_str()).collect();
            assert_eq!(got, want, "{symbol}");
            assert!(idx.lookup(symbol).all(|e| e.path == "a.ts"), "{symbol}");
        }
    }

    /// Rust trait impls are named after the trait's path (`fmt::Display`).
    #[test]
    fn entity_names_with_colons_overlap_their_file() {
        let src = "use std::fmt;\n\nstruct Point;\n\nimpl fmt::Display for Point {\n    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {\n        Ok(())\n    }\n}\n";
        let idx = EntityIndex::from_sources([("src/point.rs", src)]);
        let entity = "src/point.rs::fmt::Display for Point.fmt";
        for (a, b) in [
            (task("a", &[], &["fmt"]), task("b", &["src/point.rs"], &[])),
            (task("a", &[], &["fmt"]), task("b", &["src"], &[])),
            (task("a", &[], &[entity]), task("b", &[], &["fmt"])),
        ] {
            let p = plan(&[a, b], &idx);
            assert!(p.tasks[0].footprint.entities.contains(entity), "{p:#?}");
            assert_eq!(p.serialize.len(), 1, "{p:#?}");
            assert_eq!(p.serialize[0].reasons, vec![entity]);
            assert_eq!(p.groups.len(), 2, "{p:#?}");
        }
    }

    #[test]
    fn normalize_table() {
        for (path, want) in [
            ("./src//a.ts/", "src/a.ts"),
            ("src\\a.ts", "src/a.ts"),
            ("app/../src/a.ts", "src/a.ts"),
            ("a/b/../../c", "c"),
            ("src/..", ""),
            (".", ""),
            ("../x", "../x"),
            ("../../x", "../../x"),
            ("a/../../x", "../x"),
        ] {
            assert_eq!(normalize(path), want, "{path}");
        }
    }

    #[test]
    fn bom_does_not_hide_the_first_markdown_task() {
        let t = parse_tasks("\u{feff}- A\n  paths: src\n").unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].title, "A");
        assert_eq!(t[0].paths, ["src"]);
    }

    #[test]
    fn chain_of_overlaps_keeps_list_order() {
        let p = run(vec![
            task("a", &[], &["area"]),
            task("b", &[], &["area", "perimeter"]),
            task("c", &[], &["perimeter"]),
            task("d", &[], &["load_config"]),
        ]);
        assert_eq!(p.groups, vec![vec!["T1", "T4"], vec!["T2"], vec!["T3"]]);
    }

    #[test]
    fn unmapped_tasks_are_reported() {
        let p = run(vec![task("Something vague", &[], &[])]);
        assert_eq!(p.unmapped, vec!["T1"]);
        assert_eq!(p.groups, vec![vec!["T1"]]);
    }

    #[test]
    fn parses_json_and_markdown() {
        let json = r#"{"tasks": [{"title": "A", "symbols": ["area"]}, {"id": "x", "title": "B", "files": ["src"]}]}"#;
        let t = parse_tasks(json).unwrap();
        assert_eq!(t[0].id, "T1");
        assert_eq!(t[1].id, "x");
        assert_eq!(t[1].paths, vec!["src"]);
        assert_eq!(parse_tasks(r#"[{"title": "A"}]"#).unwrap().len(), 1);

        let md = "# Sprint\n\nSome intro.\n\n- [ ] Speed up area\n  - symbols: area, `perimeter`\n  - paths: src/shapes.ts\n* Fix config\n  paths: app/config.py\n1. Third\n";
        let t = parse_tasks(md).unwrap();
        let titles: Vec<_> = t.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["Sprint", "Speed up area", "Fix config", "Third"]);
        assert_eq!(t[1].symbols, ["area", "perimeter"]);
        assert_eq!(t[1].paths, ["src/shapes.ts"]);
        assert_eq!(t[2].paths, ["app/config.py"]);
    }

    #[test]
    fn bad_task_lists_are_errors_not_panics() {
        assert!(matches!(parse_tasks("[]"), Err(PlanError::NoTasks)));
        assert!(matches!(parse_tasks(""), Err(PlanError::NoTasks)));
        assert!(matches!(parse_tasks("[{]"), Err(PlanError::Json(_))));
        assert!(matches!(
            parse_tasks(r#"[{"title": " "}]"#),
            Err(PlanError::EmptyTitle(1))
        ));
        assert!(matches!(
            parse_tasks(r#"[{"id":"a","title":"x"},{"id":"a","title":"y"}]"#),
            Err(PlanError::DuplicateId(_))
        ));
    }

    #[test]
    fn index_skips_unparseable_files() {
        let idx = EntityIndex::from_sources([("bad.py", "def (:\n"), ("ok.py", CONFIG)]);
        assert_eq!(idx.skipped, vec!["bad.py"]);
        assert_eq!(idx.len(), 2);
    }
}
