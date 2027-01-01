//! `yonk radar`: tell an agent, before it edits, which other branches already
//! changed the same entity. Bead yonk-dff.1.
//!
//! [`scan`] looks at every *other* local worktree and local branch, plus live
//! claims, and reports the entities they changed since the merge base with
//! the current `HEAD`:
//!
//! 1. One `git rev-parse`, one `git worktree list` and one `git for-each-ref`
//!    find the sources. Remote-tracking refs are ignored: radar reads local
//!    refs only and never touches the network.
//! 2. Each source is checked on its own thread with two git processes:
//!    `git merge-base` and one `git cat-file --batch` that returns the base
//!    blob, the tip blob and the tip commit (for the time and author).
//!    Worktrees also contribute their uncommitted edits: the file is read
//!    straight from the worktree.
//! 3. [`entity_changes`] parses base and theirs once each and compares
//!    entities by identity (kind + name), so edits to different functions
//!    of one file are not reported. Edits that change no entity (comments
//!    between them, a reorder) are one file-level change, and only when the
//!    whole file was asked about.
//!
//! When the file cannot be split into entities (unsupported language, syntax
//! error, binary), radar reports a file-level change instead: a missed
//! collision is worse than a noisy one.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::claims::{Board, Claim, Target};
use crate::claims_sync;
use crate::parse::{canonical, names_key, parse_entities};
use crate::{EntityKind, Language};

/// Version of the JSON report (`yonk radar --json`).
pub const SCHEMA_VERSION: u32 = 1;

/// Errors that stop a scan. Problems with one source are warnings instead.
#[derive(Debug, thiserror::Error)]
pub enum RadarError {
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("git {args} failed: {stderr}")]
    Git { args: String, stderr: String },
    #[error("unexpected output from git {0}")]
    Parse(String),
    #[error("invalid path {0:?}: expected a path inside the repository")]
    BadPath(String),
}

/// What to scan.
#[derive(Debug, Clone)]
pub struct RadarOptions {
    /// Any directory inside the worktree the agent works in.
    pub repo: PathBuf,
    /// This agent's id: its own claims are not reported.
    pub agent: String,
    /// Unix seconds, used to filter expired claims.
    pub now: u64,
}

/// Where a hit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// Another worktree of this repo (committed and uncommitted edits).
    Worktree,
    /// A local branch with commits not in `HEAD`, not checked out anywhere.
    Branch,
    /// A live claim by another agent.
    Claim,
}

/// How the entity changed on the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    /// The file changed but could not be compared entity by entity.
    File,
    /// Not changed yet: another agent claimed it.
    Claimed,
}

/// One entity changed (or claimed) elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub source: SourceKind,
    /// Short branch name (`agent/x`), or `(detached)`.
    pub branch: String,
    /// Absolute worktree path, for worktree sources.
    pub worktree: Option<String>,
    /// Agent id: a live claim's agent on that branch, else the worktree path,
    /// else the tip commit's author.
    pub agent: String,
    /// Unix seconds: file mtime for uncommitted edits, else the tip commit
    /// time, or the claim time.
    pub time: u64,
    pub path: String,
    /// Entity name (`Class.method`); `null` for file-level hits.
    pub entity: Option<String>,
    /// Entity kind (`function`, `class`, ...); `null` for file-level hits.
    pub kind: Option<String>,
    pub change: ChangeKind,
    /// True when the change is only in the worktree, not yet committed.
    pub uncommitted: bool,
    /// Their version of the entity (or the whole file for file-level hits);
    /// `null` when deleted, claimed or not text.
    pub theirs: Option<String>,
}

/// How many sources were looked at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub worktrees: usize,
    pub branches: usize,
    pub claims: usize,
}

/// Result of [`scan`]; serializes to the `--json` schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub version: u32,
    pub path: String,
    pub symbol: Option<String>,
    /// True when nothing else touches the target.
    pub clear: bool,
    pub checked: Checked,
    pub hits: Vec<Hit>,
    /// Sources that could not be checked (unrelated history, git errors).
    pub warnings: Vec<String>,
}

impl Report {
    fn new(target: &Target, checked: Checked, mut hits: Vec<Hit>, warnings: Vec<String>) -> Self {
        hits.sort_by(|a, b| {
            (a.source, &a.branch, &a.entity, a.change)
                .cmp(&(b.source, &b.branch, &b.entity, b.change))
        });
        Report {
            version: SCHEMA_VERSION,
            path: target.path.clone(),
            symbol: target.symbol.clone(),
            clear: hits.is_empty(),
            checked,
            hits,
            warnings,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }
}

/// One entity that differs between base and theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityChange {
    /// `None` for a file-level change.
    pub name: Option<String>,
    pub kind: Option<EntityKind>,
    /// Display label of the entity ([`entity_label`]): [`kind_name`] of its
    /// kind, or the language's finer container label (`interface`, `enum`)
    /// or member label (`field`, `method`, `member`). `None` for a
    /// file-level change.
    pub label: Option<&'static str>,
    pub change: ChangeKind,
    pub theirs: Option<String>,
}

/// Lower-case name of an entity kind, as used in the JSON report.
pub fn kind_name(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Function => "function",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "constant",
        EntityKind::Import => "import",
        EntityKind::Statement => "statement",
        EntityKind::Interstitial => "interstitial",
    }
}

/// Whether entity `name` is covered by the queried `symbol`: the same name,
/// a repeat of it (the parser names a second overload of `f` `f#2`), or a
/// member of either (`Class.method` under `Class`).
fn covers(symbol: &str, name: &str) -> bool {
    let Some(rest) = name.strip_prefix(symbol) else {
        return false;
    };
    let rest = match rest.strip_prefix('#') {
        Some(n) => {
            let tail = n.trim_start_matches(|c: char| c.is_ascii_digit());
            if tail.len() == n.len() {
                return false; // `#` without a number
            }
            tail
        }
        None => rest,
    };
    rest.is_empty() || rest.starts_with('.')
}

/// Entities of one side of a file, keyed by (kind name, entity name).
type EntityMap = BTreeMap<(&'static str, String), (EntityKind, Vec<String>)>;

/// Display only: the label of entity `name` (kind `kind`, source `text`):
/// a container's language label (TypeScript `interface`, `enum`), a member
/// `C.m` of such a container its member label (`field`, `method`,
/// `member`), else [`kind_name`]. `container` looks up an entity of the
/// same side by name, returning its kind and source. The merge never uses it.
pub fn entity_label<'a>(
    lang: Language,
    kind: EntityKind,
    name: &str,
    text: &str,
    container: impl Fn(&str) -> Option<(EntityKind, &'a str)>,
) -> &'static str {
    if let Some(label) = lang.container_label(kind, text) {
        return label;
    }
    let member = || {
        let (outer, _) = name.split_once('.')?;
        let (ckind, ctext) = container(outer)?;
        lang.member_label(lang.container_label(ckind, ctext)?, text)
    };
    (if kind == EntityKind::Method {
        member()
    } else {
        None
    })
    .unwrap_or_else(|| kind_name(kind))
}

/// Entities of `path` that differ between `base` and `theirs` (`None` =
/// the file does not exist on that side), optionally only those covered by
/// `symbol`. Falls back to one file-level change when the file can't be
/// split into entities on either side, or when the whole file was asked
/// about and it differs but no entity does.
pub fn entity_changes(
    path: &str,
    base: Option<&[u8]>,
    theirs: Option<&[u8]>,
    symbol: Option<&str>,
) -> Vec<EntityChange> {
    if base == theirs {
        return Vec::new();
    }
    let file_level = || {
        vec![EntityChange {
            name: None,
            kind: None,
            label: None,
            change: match (base, theirs) {
                (None, _) => ChangeKind::Added,
                (_, None) => ChangeKind::Deleted,
                _ => ChangeKind::File,
            },
            theirs: theirs.and_then(|t| std::str::from_utf8(t).ok().map(str::to_string)),
        }]
    };
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return file_level();
    };
    let decode = |b: Option<&[u8]>| -> Option<Option<String>> {
        match b {
            None => Some(None),
            Some(b) => std::str::from_utf8(b).ok().map(|s| Some(s.to_string())),
        }
    };
    let (Some(base_src), Some(their_src)) = (decode(base), decode(theirs)) else {
        return file_level();
    };
    let base_src = base_src.unwrap_or_default();
    let their_src = their_src.unwrap_or_default();
    let (Ok(base_ents), Ok(their_ents)) = (
        parse_entities(lang, &base_src),
        parse_entities(lang, &their_src),
    ) else {
        return file_level();
    };
    let index = |src: &'_ str, ents: &[crate::Entity]| {
        let mut map: EntityMap = BTreeMap::new();
        for e in ents.iter().filter(|e| e.kind != EntityKind::Interstitial) {
            let text = src.get(e.span.clone()).unwrap_or_default().to_string();
            map.entry((kind_name(e.kind), e.name.clone()))
                .or_insert_with(|| (e.kind, Vec::new()))
                .1
                .push(text);
        }
        map
    };
    let symbol = symbol.map(|s| canonical(path, s));
    let base_map = index(&base_src, &base_ents);
    let their_map = index(&their_src, &their_ents);

    let keys: BTreeSet<&(&'static str, String)> = base_map.keys().chain(their_map.keys()).collect();
    let mut out = Vec::new();
    for key in keys {
        if symbol
            .as_deref()
            .is_some_and(|s| !covers(s, &key.1) && !names_key(path, &key.1, s))
        {
            continue;
        }
        let (b, t) = (base_map.get(key), their_map.get(key));
        if b == t {
            continue;
        }
        let kind = b.or(t).map(|(k, _)| *k);
        let (b, t) = (b.map(|(_, v)| v), t.map(|(_, v)| v));
        // Theirs' text when it has one, else base's (a deletion).
        let side = if t.is_some() { &their_map } else { &base_map };
        let container = |outer: &str| {
            side.iter().find_map(|((_, n), (k, texts))| {
                (n == outer && *k != EntityKind::Method)
                    .then(|| texts.first().map(|t| (*k, t.as_str())))
                    .flatten()
            })
        };
        let label = kind.map(|k| match t.or(b).and_then(|v| v.first()) {
            Some(text) => entity_label(lang, k, &key.1, text, container),
            None => kind_name(k),
        });
        out.push(EntityChange {
            name: Some(key.1.clone()),
            kind,
            label,
            change: match (b, t) {
                (None, _) => ChangeKind::Added,
                (_, None) => ChangeKind::Deleted,
                _ => ChangeKind::Modified,
            },
            theirs: t.map(|v| v.join("")),
        });
    }
    // The file differs but no entity does (comments, a reorder, a file with
    // no entities): that matters only when the whole file was asked about.
    if symbol.is_none() && out.is_empty() {
        return file_level();
    }
    out
}

// ---------------------------------------------------------------------------
// Git plumbing.

pub(crate) fn git(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, RadarError> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RadarError::Spawn)?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // A few short lines: they fit in the pipe buffer before git answers.
        pipe.write_all(input).map_err(RadarError::Spawn)?;
    }
    let out = child.wait_with_output().map_err(RadarError::Spawn)?;
    if !out.status.success() {
        return Err(RadarError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

pub(crate) fn git_lines(dir: &Path, args: &[&str]) -> Result<Vec<String>, RadarError> {
    Ok(String::from_utf8_lossy(&git(dir, args, None)?)
        .lines()
        .map(str::to_string)
        .collect())
}

/// One object from `git cat-file --batch`; `None` when missing.
pub(crate) fn parse_batch(
    mut out: &[u8],
    count: usize,
) -> Result<Vec<Option<Vec<u8>>>, RadarError> {
    let bad = || RadarError::Parse("cat-file --batch".to_string());
    let mut objects = Vec::with_capacity(count);
    for _ in 0..count {
        let nl = out.iter().position(|&b| b == b'\n').ok_or_else(bad)?;
        let header = std::str::from_utf8(&out[..nl]).map_err(|_| bad())?;
        out = &out[nl + 1..];
        let fields: Vec<&str> = header.split(' ').collect();
        if fields.len() == 3 {
            let size: usize = fields[2].parse().map_err(|_| bad())?;
            let body = out.get(..size).ok_or_else(bad)?.to_vec();
            out = out.get(size + 1..).ok_or_else(bad)?;
            objects.push(Some(body));
        } else {
            // `<name> missing` or `<name> ambiguous`.
            objects.push(None);
        }
    }
    Ok(objects)
}

/// Commit time and author name from a raw commit object.
fn commit_meta(raw: &[u8]) -> (u64, String) {
    let text = String::from_utf8_lossy(raw);
    let mut time = 0;
    let mut author = String::new();
    for line in text.lines() {
        if line.is_empty() {
            break;
        }
        if let Some(rest) = line.strip_prefix("author ") {
            author = rest.split(" <").next().unwrap_or_default().to_string();
        } else if let Some(rest) = line.strip_prefix("committer ") {
            let mut words = rest.rsplit(' ');
            let _tz = words.next();
            time = words.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        }
    }
    (time, author)
}

/// A worktree or branch to check.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub kind: SourceKind,
    pub branch: String,
    pub worktree: Option<PathBuf>,
    pub tip: String,
}

#[derive(Debug)]
struct Worktree {
    path: PathBuf,
    head: Option<String>,
    branch: Option<String>,
}

fn parse_worktrees(lines: &[String]) -> Vec<Worktree> {
    let mut out: Vec<Worktree> = Vec::new();
    for line in lines {
        if let Some(p) = line.strip_prefix("worktree ") {
            out.push(Worktree {
                path: PathBuf::from(p),
                head: None,
                branch: None,
            });
        } else if let Some(w) = out.last_mut() {
            if let Some(h) = line.strip_prefix("HEAD ") {
                w.head = Some(h.to_string());
            } else if let Some(b) = line.strip_prefix("branch ") {
                w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            }
        }
    }
    out
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
}

/// What [`discover`] found: this worktree and the other sources to check.
#[derive(Debug, Clone)]
pub(crate) struct Discovered {
    /// Top-level directory of this worktree.
    pub top: PathBuf,
    /// The repo's common git dir.
    pub common: String,
    /// This worktree's `HEAD` commit.
    pub head: String,
    /// This worktree's branch, if not detached.
    pub my_branch: Option<String>,
    /// Other worktrees first, then local branches not checked out anywhere.
    pub sources: Vec<Source>,
    /// How many of `sources` are worktrees.
    pub worktrees: usize,
}

/// Find the other local worktrees and local branches of the repo holding
/// `repo`: one `git rev-parse`, one `git worktree list` and one
/// `git for-each-ref`. Shared by radar and the heads-up scan.
pub(crate) fn discover(repo: &Path) -> Result<Discovered, RadarError> {
    let info = git_lines(
        repo,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
            "--verify",
            "HEAD",
        ],
    )?;
    let [top, common, head] = info.as_slice() else {
        return Err(RadarError::Parse("rev-parse".to_string()));
    };
    let top = PathBuf::from(top);
    let worktrees = parse_worktrees(&git_lines(&top, &["worktree", "list", "--porcelain"])?);
    let mine = worktrees.iter().find(|w| same_dir(&w.path, &top));
    let my_branch = mine.and_then(|w| w.branch.clone());

    let mut sources = Vec::new();
    let mut checked_out: BTreeSet<String> = BTreeSet::new();
    for w in &worktrees {
        if let Some(b) = &w.branch {
            checked_out.insert(b.clone());
        }
        if same_dir(&w.path, &top) {
            continue;
        }
        let Some(tip) = &w.head else { continue };
        if !w.path.is_dir() {
            continue; // prunable: the directory is gone
        }
        sources.push(Source {
            kind: SourceKind::Worktree,
            branch: w.branch.clone().unwrap_or_else(|| "(detached)".to_string()),
            worktree: Some(w.path.clone()),
            tip: tip.clone(),
        });
    }
    let checked_worktrees = sources.len();
    for line in git_lines(
        &top,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname:short)",
            "refs/heads",
        ],
    )? {
        let Some((tip, name)) = line.split_once(' ') else {
            continue;
        };
        if checked_out.contains(name) || my_branch.as_deref() == Some(name) || tip == head {
            continue;
        }
        sources.push(Source {
            kind: SourceKind::Branch,
            branch: name.to_string(),
            worktree: None,
            tip: tip.to_string(),
        });
    }
    Ok(Discovered {
        top,
        common: common.clone(),
        head: head.clone(),
        my_branch,
        sources,
        worktrees: checked_worktrees,
    })
}

/// Live claims: the local board plus the last synced remote view (no
/// fetch). A board that can't be read becomes a warning.
pub(crate) fn live_claims(common: &Path, now: u64, warnings: &mut Vec<String>) -> Vec<Claim> {
    let board = Board::for_git_dir(common);
    let local = board.who(None, now).unwrap_or_else(|e| {
        warnings.push(format!("claims: {e}"));
        Vec::new()
    });
    let cached = claims_sync::cached_remote(&board, now);
    claims_sync::merge_claims([local.as_slice(), cached.as_slice()], now)
}

/// Scan other worktrees, branches and claims for changes to `target`.
pub fn scan(opts: &RadarOptions, target: &Target) -> Result<Report, RadarError> {
    // The path goes into `git cat-file --batch` input (one name per line) and
    // is joined onto worktree paths: keep it a plain repo-relative path.
    let p = Path::new(&target.path);
    if target.path.contains(['\n', '\r'])
        || p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(RadarError::BadPath(target.path.clone()));
    }
    let Discovered {
        top,
        common,
        head,
        sources,
        worktrees: checked_worktrees,
        ..
    } = discover(&opts.repo)?;
    let head = head.as_str();
    let checked_branches = sources.len() - checked_worktrees;

    // Live claims (local board plus the last synced remote view; no fetch).
    let mut warnings = Vec::new();
    let claims = live_claims(Path::new(&common), opts.now, &mut warnings);

    let results: Vec<Result<Vec<Hit>, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| s.spawn(|| check_source(&top, head, src, target, &claims)))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("radar thread panicked".to_string()))
            })
            .collect()
    });
    let mut hits = Vec::new();
    for r in results {
        match r {
            Ok(h) => hits.extend(h),
            Err(w) => warnings.push(w),
        }
    }
    let other_claims: Vec<&Claim> = claims
        .iter()
        .filter(|c| c.agent != opts.agent && c.target().overlaps(target))
        .collect();
    for c in &other_claims {
        hits.push(Hit {
            source: SourceKind::Claim,
            branch: c.branch.clone(),
            worktree: None,
            agent: c.agent.clone(),
            time: c.created_at,
            path: c.path.clone(),
            entity: c.symbol.clone(),
            kind: None,
            change: ChangeKind::Claimed,
            uncommitted: false,
            theirs: None,
        });
    }
    let checked = Checked {
        worktrees: checked_worktrees,
        branches: checked_branches,
        claims: claims.len(),
    };
    Ok(Report::new(target, checked, hits, warnings))
}

fn check_source(
    top: &Path,
    head: &str,
    src: &Source,
    target: &Target,
    claims: &[Claim],
) -> Result<Vec<Hit>, String> {
    let warn = |e: RadarError| format!("{} {}: {e}", source_label(src.kind), src.branch);
    let base =
        String::from_utf8_lossy(&git(top, &["merge-base", head, &src.tip], None).map_err(warn)?)
            .trim()
            .to_string();
    if src.kind == SourceKind::Branch && base == src.tip {
        return Ok(Vec::new()); // no unmerged commits
    }
    let input = format!(
        "{base}:{p}\n{tip}:{p}\n{tip}\n",
        p = target.path,
        tip = src.tip
    );
    let out = git(top, &["cat-file", "--batch"], Some(input.as_bytes())).map_err(warn)?;
    let objs = parse_batch(&out, 3).map_err(warn)?;
    let [base_blob, tip_blob, commit] = <[Option<Vec<u8>>; 3]>::try_from(objs)
        .map_err(|_| warn(RadarError::Parse("cat-file --batch".to_string())))?;
    let (mut time, author) = commit.as_deref().map(commit_meta).unwrap_or_default();

    let mut theirs = tip_blob.clone();
    let mut uncommitted = false;
    if let Some(wt) = &src.worktree {
        let file = wt.join(&target.path);
        let working = match std::fs::read(&file) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(format!(
                    "worktree {}: {}: {e}",
                    wt.display(),
                    file.display()
                ))
            }
        };
        if working != tip_blob {
            uncommitted = true;
            time = std::fs::metadata(&file)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(time, |d| d.as_secs());
            theirs = working;
        }
    }
    let changes = entity_changes(
        &target.path,
        base_blob.as_deref(),
        theirs.as_deref(),
        target.symbol.as_deref(),
    );
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    // `uncommitted` means the worktree file differs from its tip commit:
    // the edit is not on the branch yet.
    let agent = claims
        .iter()
        .find(|c| c.branch == src.branch)
        .map(|c| c.agent.clone())
        .or_else(|| src.worktree.as_ref().map(|w| w.display().to_string()))
        .unwrap_or(author);
    Ok(changes
        .into_iter()
        .map(|c| Hit {
            source: src.kind,
            branch: src.branch.clone(),
            worktree: src.worktree.as_ref().map(|w| w.display().to_string()),
            agent: agent.clone(),
            time,
            path: target.path.clone(),
            entity: c.name,
            kind: c.label.map(str::to_string),
            change: c.change,
            uncommitted,
            theirs: c.theirs,
        })
        .collect())
}

fn source_label(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Worktree => "worktree",
        SourceKind::Branch => "branch",
        SourceKind::Claim => "claim",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "function foo() {\n  return 1;\n}\n\nfunction bar() {\n  return 2;\n}\n";

    fn names(changes: &[EntityChange]) -> Vec<(Option<&str>, ChangeKind)> {
        changes
            .iter()
            .map(|c| (c.name.as_deref(), c.change))
            .collect()
    }

    #[test]
    fn entity_changes_table() {
        let foo_changed = BASE.replace("return 1", "return 10");
        let bar_changed = BASE.replace("return 2", "return 20");
        let added = format!("{BASE}\nfunction baz() {{}}\n");
        let comment = format!("{BASE}\nconsole.log(1);\n");
        type Case<'a> = (
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
            Vec<(Option<&'a str>, ChangeKind)>,
        );
        let cases: Vec<Case> = vec![
            ("a.ts", Some(BASE), Some(BASE), Some("foo"), vec![]),
            (
                "a.ts",
                Some(BASE),
                Some(&foo_changed),
                Some("foo"),
                vec![(Some("foo"), ChangeKind::Modified)],
            ),
            ("a.ts", Some(BASE), Some(&bar_changed), Some("foo"), vec![]),
            (
                "a.ts",
                Some(BASE),
                Some(&bar_changed),
                None,
                vec![(Some("bar"), ChangeKind::Modified)],
            ),
            (
                "a.ts",
                Some(BASE),
                Some(&added),
                None,
                vec![(Some("baz"), ChangeKind::Added)],
            ),
            ("a.ts", Some(BASE), Some(&comment), Some("foo"), vec![]),
            (
                "a.ts",
                Some(BASE),
                Some(&comment),
                None,
                vec![(None, ChangeKind::File)],
            ),
            (
                "a.ts",
                Some(BASE),
                None,
                Some("foo"),
                vec![(Some("foo"), ChangeKind::Deleted)],
            ),
            (
                "a.ts",
                None,
                Some(BASE),
                Some("foo"),
                vec![(Some("foo"), ChangeKind::Added)],
            ),
            // Unsupported language: file-level, even for a symbol query.
            (
                "a.txt",
                Some("x\n"),
                Some("y\n"),
                Some("foo"),
                vec![(None, ChangeKind::File)],
            ),
            // Syntax error on their side: file-level, never silently clear.
            (
                "a.ts",
                Some(BASE),
                Some("function foo( {"),
                Some("bar"),
                vec![(None, ChangeKind::File)],
            ),
        ];
        let swapped = "function bar() {\n  return 2;\n}\n\nfunction foo() {\n  return 1;\n}\n";
        let overloads = "class K {\n  m() { return 1; }\n\n  m() { return 2; }\n}\n";
        let second = overloads.replace("return 2", "return 3");
        let file = |change| vec![(None, change)];
        let more: Vec<Case> = vec![
            // No entity on either side: still added or deleted, never empty.
            ("a.py", None, Some("# x\n"), None, file(ChangeKind::Added)),
            ("a.py", Some("# x\n"), None, None, file(ChangeKind::Deleted)),
            ("a.py", None, Some(""), None, file(ChangeKind::Added)),
            ("a.py", Some(""), None, None, file(ChangeKind::Deleted)),
            ("a.py", None, Some("# x\n"), Some("f"), vec![]),
            // A reorder with the same gaps.
            (
                "a.ts",
                Some(BASE),
                Some(swapped),
                None,
                file(ChangeKind::File),
            ),
            ("a.ts", Some(BASE), Some(swapped), Some("foo"), vec![]),
            // The second `K.m` is named `K.m#2`.
            (
                "a.ts",
                Some(overloads),
                Some(&second),
                Some("K.m"),
                vec![(Some("K.m#2"), ChangeKind::Modified)],
            ),
        ];
        for (path, base, theirs, sym, want) in cases.into_iter().chain(more) {
            let got = entity_changes(
                path,
                base.map(str::as_bytes),
                theirs.map(str::as_bytes),
                sym,
            );
            assert_eq!(names(&got), want, "{path} {sym:?} {theirs:?}");
            for c in got {
                let gone = c.change == ChangeKind::Deleted;
                assert_eq!(c.theirs.is_none(), gone, "{path} {sym:?} {theirs:?}");
            }
        }
    }

    #[test]
    fn modified_entity_carries_their_text() {
        let theirs = BASE.replace("return 1", "return 10");
        let got = entity_changes(
            "a.ts",
            Some(BASE.as_bytes()),
            Some(theirs.as_bytes()),
            Some("foo"),
        );
        assert_eq!(got[0].kind, Some(EntityKind::Function));
        assert!(got[0].theirs.as_deref().unwrap().contains("return 10"));
    }

    /// Hits label a TypeScript interface or enum by its keyword (from
    /// theirs, or base's text when they deleted it); the kind is unchanged.
    #[test]
    fn ts_interfaces_and_enums_are_labelled() {
        let base = "interface Tag { id: string }\n\nenum Color {\n  Red = 1,\n}\n\nfunction f() {\n  return 1;\n}\n";
        let theirs = "interface Tag { id: number }\n\nfunction f() {\n  return 2;\n}\n";
        let got = entity_changes("a.ts", Some(base.as_bytes()), Some(theirs.as_bytes()), None);
        let labels: Vec<_> = got
            .iter()
            .map(|c| (c.name.as_deref().unwrap_or(""), c.label, c.change))
            .collect();
        for want in [
            ("Tag", Some("interface"), ChangeKind::Modified),
            ("Color", Some("enum"), ChangeKind::Deleted),
            ("f", Some("function"), ChangeKind::Modified),
        ] {
            assert!(labels.contains(&want), "{want:?} in {labels:?}");
        }
        let color = got.iter().find(|c| c.name.as_deref() == Some("Color"));
        assert_ne!(color.and_then(|c| c.kind), Some(EntityKind::Function));
        // A file-level change has no label.
        let got = entity_changes("a.txt", Some(b"x\n"), Some(b"y\n"), None);
        assert_eq!(got[0].label, None);
    }

    /// Members of a TypeScript interface or enum are labelled `field`,
    /// `method` or `member` (from the side their text comes from); class
    /// methods keep `method`.
    #[test]
    fn ts_interface_and_enum_members_are_labelled() {
        let base = "interface Tag {\n  id: string;\n}\n\nenum Color {\n  Red = 1,\n}\n\nclass A {\n  m() { return 1; }\n}\n";
        let theirs = "interface Tag {\n  id: number;\n  greet(): string;\n}\n\nclass A {\n  m() { return 2; }\n}\n";
        let got = entity_changes("a.ts", Some(base.as_bytes()), Some(theirs.as_bytes()), None);
        let labels: Vec<_> = got
            .iter()
            .map(|c| (c.name.as_deref().unwrap_or(""), c.label, c.change))
            .collect();
        for want in [
            ("Tag.id", Some("field"), ChangeKind::Modified),
            ("Tag.greet", Some("method"), ChangeKind::Added),
            ("Color.Red", Some("member"), ChangeKind::Deleted),
            ("A.m", Some("method"), ChangeKind::Modified),
        ] {
            assert!(labels.contains(&want), "{want:?} in {labels:?}");
        }
    }

    #[test]
    fn class_symbol_covers_its_methods() {
        let base = "class A {\n  m() { return 1; }\n  n() { return 2; }\n}\n";
        let theirs = base.replace("return 1", "return 3");
        let got = entity_changes(
            "a.ts",
            Some(base.as_bytes()),
            Some(theirs.as_bytes()),
            Some("A"),
        );
        assert_eq!(names(&got), vec![(Some("A.m"), ChangeKind::Modified)]);
        let got = entity_changes(
            "a.ts",
            Some(base.as_bytes()),
            Some(theirs.as_bytes()),
            Some("A.n"),
        );
        assert!(got.is_empty());
        assert!(covers("A", "A.m") && !covers("A", "AB.m") && !covers("A.m", "A"));
    }

    #[test]
    fn a_member_is_asked_for_in_any_spelling() {
        let base = "class A {\n  'm'() { return 1; }\n  n() { return 2; }\n}\n";
        let theirs = base.replace("return 1", "return 3");
        for symbol in ["A.m", "A.'m'", "A[\"m\"]", "A.'n'"] {
            let got = entity_changes(
                "a.ts",
                Some(base.as_bytes()),
                Some(theirs.as_bytes()),
                Some(symbol),
            );
            assert_eq!(got.len(), usize::from(symbol != "A.'n'"), "{symbol}");
        }
    }

    #[test]
    fn symbol_covers_its_repeats() {
        for (symbol, name, want) in [
            ("f", "f#2", true),
            ("f", "f#12", true),
            ("K.m", "K.m#2", true),
            ("K", "K#2.m", true),
            ("K", "K.m#2", true),
            ("f#2", "f#2", true),
            ("f", "f1", false),
            ("f", "f#", false),
            ("f", "f#x", false),
            ("f", "f#2x", false),
            ("f#1", "f#12", false),
            ("f#2", "f", false),
        ] {
            assert_eq!(covers(symbol, name), want, "{symbol} {name}");
        }
    }

    #[test]
    fn batch_parser_handles_missing_objects() {
        let out = b"abc blob 3\nfoo\nx:y missing\ndef commit 0\n\n";
        let got = parse_batch(out, 3).unwrap();
        assert_eq!(got, vec![Some(b"foo".to_vec()), None, Some(Vec::new())]);
        assert!(parse_batch(b"abc blob 9\nfoo\n", 1).is_err());
    }

    #[test]
    fn commit_meta_reads_author_and_time() {
        let raw = b"tree t\nauthor Ann Lee <a@x> 100 +0000\ncommitter Bob <b@x> 1700000000 +0100\n\nmsg\n";
        assert_eq!(commit_meta(raw), (1_700_000_000, "Ann Lee".to_string()));
    }

    #[test]
    fn json_schema_snapshot() {
        let target = Target::parse("src/a.ts::foo").unwrap();
        let hits = vec![
            Hit {
                source: SourceKind::Claim,
                branch: "agent/b".into(),
                worktree: None,
                agent: "bob".into(),
                time: 20,
                path: "src/a.ts".into(),
                entity: Some("foo".into()),
                kind: None,
                change: ChangeKind::Claimed,
                uncommitted: false,
                theirs: None,
            },
            Hit {
                source: SourceKind::Worktree,
                branch: "agent/a".into(),
                worktree: Some("/wt/a".into()),
                agent: "alice".into(),
                time: 10,
                path: "src/a.ts".into(),
                entity: Some("foo".into()),
                kind: Some("function".into()),
                change: ChangeKind::Modified,
                uncommitted: true,
                theirs: Some("function foo() {}".into()),
            },
        ];
        let checked = Checked {
            worktrees: 2,
            branches: 1,
            claims: 1,
        };
        let report = Report::new(&target, checked, hits, vec!["branch x: oops".into()]);
        let want = r#"{
  "version": 1,
  "path": "src/a.ts",
  "symbol": "foo",
  "clear": false,
  "checked": {
    "worktrees": 2,
    "branches": 1,
    "claims": 1
  },
  "hits": [
    {
      "source": "worktree",
      "branch": "agent/a",
      "worktree": "/wt/a",
      "agent": "alice",
      "time": 10,
      "path": "src/a.ts",
      "entity": "foo",
      "kind": "function",
      "change": "modified",
      "uncommitted": true,
      "theirs": "function foo() {}"
    },
    {
      "source": "claim",
      "branch": "agent/b",
      "worktree": null,
      "agent": "bob",
      "time": 20,
      "path": "src/a.ts",
      "entity": "foo",
      "kind": null,
      "change": "claimed",
      "uncommitted": false,
      "theirs": null
    }
  ],
  "warnings": [
    "branch x: oops"
  ]
}"#;
        assert_eq!(report.to_json(), want);
    }
}
