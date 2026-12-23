//! Drift radar sources: build an [`Index`] of the functions in this
//! worktree and of the functions other local worktrees and local branches
//! added or changed since their merge base with `HEAD`.
//!
//! [`build_index`] reads, like `yonk radar`, local refs only and never
//! touches the network:
//!
//! 1. **This worktree** ([`Origin::Here`]): every file `git ls-files`
//!    lists (tracked and untracked, ignored files excluded) in a supported
//!    language, up to [`MAX_FILE_BYTES`], read from disk so uncommitted
//!    edits count. Files are parsed in parallel.
//! 2. **Other worktrees** (`git worktree list`) and **local branches**
//!    (`git for-each-ref refs/heads`) not checked out anywhere, each on its
//!    own thread. Branches whose tip is already in `HEAD` are skipped. Only
//!    files changed since the merge base count (worktrees: committed and
//!    uncommitted, read from disk), and of those only functions that are new
//!    or changed: a function whose exact fingerprint the base version of the
//!    file already had under the same name is unchanged, and one whose exact
//!    fingerprint belonged to a base function that no longer exists by name
//!    in its file, in any changed file of that source, is a rename or a move
//!    to another file, not a new copy; so is one with that gone function's
//!    name and a similar fingerprint, a move with light edits
//!    ([`super::since::added_fns`]). So a
//!    branch that moves a function out of a file is not reported against
//!    the original this worktree still has. Blobs come from one
//!    `git cat-file --batch`.
//!
//! Paths [`ScanOptions::exclude`] matches (test fixtures and vendored code
//! by default, plus `.yonkignore`; see [`super::exclude`]) are skipped in
//! every source.
//!
//! With [`ScanOptions::cache`], fingerprints are cached per blob id
//! ([`super::cache`]): clean tracked files are keyed by their index blob id,
//! and other sources' base and tip blobs by theirs. Files with uncommitted
//! edits are always parsed.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::Serialize;

use super::cache::{fingerprint_all, Cache, CachedFn, Prints};
use super::exclude::Exclude;
use super::{DupesOptions, Index};
use crate::radar::kind_name;
use crate::Language;

/// Files larger than this are not fingerprinted (generated or vendored).
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Errors that stop a scan. Problems with one source are warnings instead.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("git {args} failed: {stderr}")]
    Git { args: String, stderr: String },
    #[error("unexpected output from git {0}")]
    Parse(String),
}

/// Where a fingerprinted function lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// This worktree (tracked and untracked files, uncommitted edits
    /// included).
    Here,
    /// Another worktree of this repo: functions it added or changed since
    /// its merge base with `HEAD`, uncommitted edits included.
    Worktree,
    /// A local branch not checked out anywhere: functions it added or
    /// changed since its merge base with `HEAD`.
    Branch,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Here => "here",
            Origin::Worktree => "worktree",
            Origin::Branch => "branch",
        }
    }
}

/// One fingerprinted function's location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Loc {
    pub origin: Origin,
    /// Short branch name (`agent/x`), `(detached)`, or for [`Origin::Here`]
    /// the current branch.
    pub branch: String,
    /// Absolute worktree path for [`Origin::Worktree`] (and `Here`).
    pub worktree: Option<String>,
    /// Repo-relative path with `/` separators.
    pub path: String,
    /// Entity name (`Class.method` for methods).
    pub name: String,
    /// `function` or `method`.
    pub kind: &'static str,
    /// 1-based first and last line in that version of the file.
    pub start_line: u32,
    pub end_line: u32,
}

impl Loc {
    /// Whether two locations come from the same source (origin, branch and
    /// worktree).
    pub fn same_source(&self, other: &Loc) -> bool {
        self.origin == other.origin
            && self.branch == other.branch
            && self.worktree == other.worktree
    }
}

/// What to scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Any directory inside the worktree to scan from.
    pub repo: PathBuf,
    pub dupes: DupesOptions,
    /// Also scan other worktrees and local branches.
    pub branches: bool,
    /// Keep a per-blob fingerprint cache under the git common dir.
    pub cache: bool,
    /// Paths to skip (fixtures and vendored code by default).
    pub exclude: Exclude,
}

/// The result of [`build_index`].
#[derive(Debug, Default)]
pub struct Scan {
    pub index: Index<Loc>,
    /// How many sources were read: this worktree counts as one.
    pub worktrees: usize,
    pub branches: usize,
    pub files: usize,
    /// Files of a supported language skipped by [`ScanOptions::exclude`]
    /// (counted once per path, across sources).
    pub excluded: usize,
    /// Sources or files that could not be read (unrelated history, git
    /// errors). Parse errors are skipped silently.
    pub warnings: Vec<String>,
    /// Absolute path of this worktree's top level.
    pub top: PathBuf,
}

/// Fingerprint this worktree and, with `opts.branches`, every other local
/// worktree and branch (see the module docs).
pub fn build_index(opts: &ScanOptions) -> Result<Scan, ScanError> {
    let info = git_lines(
        &opts.repo,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )?;
    let [top, common] = info.as_slice() else {
        return Err(ScanError::Parse("rev-parse".to_string()));
    };
    let top = PathBuf::from(top);
    let exclude = opts.exclude.matcher(&top);
    let skipped: std::sync::Mutex<HashSet<String>> = Default::default();
    let skip = |path: &str| -> bool {
        let out = exclude.excludes(path);
        if out {
            if let Ok(mut s) = skipped.lock() {
                s.insert(path.to_string());
            }
        }
        out
    };
    // No HEAD yet (a fresh repo): only this worktree can be scanned.
    let head = git(&top, &["rev-parse", "--verify", "-q", "HEAD"], None)
        .ok()
        .map(|o| String::from_utf8_lossy(&o).trim().to_string())
        .filter(|h| !h.is_empty());
    let cache = if opts.cache {
        Cache::load(Cache::path_for(Path::new(common)))
    } else {
        Cache::disabled()
    };

    let worktrees = parse_worktrees(&git_lines(&top, &["worktree", "list", "--porcelain"])?);
    let my_branch = worktrees
        .iter()
        .find(|w| same_dir(&w.path, &top))
        .and_then(|w| w.branch.clone());
    let sources = match (&head, opts.branches) {
        (Some(head), true) => list_sources(&top, head, &worktrees, my_branch.as_deref())?,
        _ => Vec::new(),
    };

    let here_loc = Loc {
        origin: Origin::Here,
        branch: my_branch.unwrap_or_else(|| "(detached)".to_string()),
        worktree: Some(top.display().to_string()),
        path: String::new(),
        name: String::new(),
        kind: "function",
        start_line: 0,
        end_line: 0,
    };

    let (here, others) = std::thread::scope(|s| {
        let handles: Vec<_> = sources
            .iter()
            .map(|src| {
                let (top, cache, skip) = (&top, &cache, &skip);
                let head = head.as_deref().unwrap_or_default();
                s.spawn(move || check_source(top, head, src, cache, skip))
            })
            .collect();
        let here = scan_here(&top, &cache, &skip);
        let others: Vec<Result<SourceFiles, String>> = handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err("dupes thread panicked".to_string()))
            })
            .collect();
        (here, others)
    });
    let here = here?;

    let mut scan = Scan {
        worktrees: 1 + sources
            .iter()
            .filter(|s| s.origin == Origin::Worktree)
            .count(),
        branches: sources
            .iter()
            .filter(|s| s.origin == Origin::Branch)
            .count(),
        top: top.clone(),
        ..Scan::default()
    };
    let min = opts.dupes.min_tokens.max(1);
    for (path, fns) in &here {
        add(&mut scan.index, &here_loc, path, fns.iter(), min);
    }
    scan.files += here.len();
    for (src, res) in sources.iter().zip(others) {
        match res {
            Ok(files) => {
                let template = Loc {
                    origin: src.origin,
                    branch: src.branch.clone(),
                    worktree: src.worktree.as_ref().map(|w| w.display().to_string()),
                    ..here_loc.clone()
                };
                scan.files += files.len();
                for f in &files {
                    let fns = f.changed.iter().map(|&i| &f.tip[i]);
                    add(&mut scan.index, &template, &f.path, fns, min);
                }
            }
            Err(w) => scan.warnings.push(w),
        }
    }
    scan.excluded = skipped.lock().map_or(0, |s| s.len());
    cache.save();
    Ok(scan)
}

/// Insert the functions of one file with at least `min` tokens.
fn add<'a>(
    index: &mut Index<Loc>,
    template: &Loc,
    path: &str,
    fns: impl Iterator<Item = &'a CachedFn>,
    min: usize,
) {
    for f in fns {
        if (f.print.tokens as usize) < min {
            continue;
        }
        let loc = Loc {
            path: path.to_string(),
            name: f.name.clone(),
            kind: kind_name(f.kind),
            start_line: f.lines.0,
            end_line: f.lines.1,
            ..template.clone()
        };
        index.insert(loc, f.print.clone());
    }
}

/// Fingerprint one source file that is not in any index (for example code
/// an agent is about to write), keeping functions of at least
/// `opts.min_tokens` tokens.
pub fn fingerprint_code(lang: Language, src: &str, opts: &DupesOptions) -> Vec<CachedFn> {
    let min = opts.min_tokens.max(1);
    fingerprint_all(lang, src)
        .into_iter()
        .filter(|f| f.print.tokens as usize >= min)
        .collect()
}

// ---------------------------------------------------------------------------
// This worktree.

/// One file of this worktree to fingerprint: its index blob id when the
/// file on disk matches the index (a cache key), else `None`.
struct Job {
    path: String,
    oid: Option<String>,
}

fn here_jobs(top: &Path, skip: &dyn Fn(&str) -> bool) -> Result<Vec<Job>, ScanError> {
    let staged = git(top, &["ls-files", "-s", "-z"], None)?;
    let dirty = git(top, &["diff-files", "--name-only", "-z"], None)?;
    let untracked = git(
        top,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        None,
    )?;
    let dirty: HashSet<&[u8]> = split_z(&dirty).collect();
    let mut jobs = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for rec in split_z(&staged) {
        let Some(tab) = rec.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let (meta, path) = (&rec[..tab], &rec[tab + 1..]);
        let meta = String::from_utf8_lossy(meta);
        let mut f = meta.split(' ');
        let (Some(mode), Some(oid), Some(stage)) = (f.next(), f.next(), f.next()) else {
            return Err(ScanError::Parse("ls-files -s".to_string()));
        };
        // Symlinks and submodules are not source files.
        if mode == "120000" || mode == "160000" {
            continue;
        }
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        if Language::from_path(Path::new(path)).is_none()
            || !seen.insert(path.to_string())
            || skip(path)
        {
            continue;
        }
        // Conflicted (stage > 0) or modified files are read uncached.
        let clean = stage == "0" && !dirty.contains(path.as_bytes());
        jobs.push(Job {
            path: path.to_string(),
            oid: clean.then(|| oid.to_string()),
        });
    }
    for path in split_z(&untracked) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        if Language::from_path(Path::new(path)).is_some()
            && seen.insert(path.to_string())
            && !skip(path)
        {
            jobs.push(Job {
                path: path.to_string(),
                oid: None,
            });
        }
    }
    Ok(jobs)
}

/// Every function of every supported file of this worktree, in path order
/// of the listing.
fn scan_here(
    top: &Path,
    cache: &Cache,
    skip: &(dyn Fn(&str) -> bool + Sync),
) -> Result<Vec<(String, Prints)>, ScanError> {
    let jobs = here_jobs(top, skip)?;
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16)
        .min(jobs.len().div_ceil(8).max(1));
    // Threads take the next file from a shared counter, so one huge file
    // does not hold up a whole chunk of others.
    let next = AtomicUsize::new(0);
    let work = || -> Vec<(usize, Prints)> {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(job) = jobs.get(i) else { break done };
            if let Some(p) = here_file(top, job, cache) {
                done.push((i, p));
            }
        }
    };
    let mut results: Vec<(usize, Prints)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    results.sort_unstable_by_key(|r| r.0);
    Ok(results
        .into_iter()
        .map(|(i, p)| (jobs[i].path.clone(), p))
        .collect())
}

/// Fingerprint one file of this worktree; `None` when it is gone, too big
/// or unreadable.
fn here_file(top: &Path, job: &Job, cache: &Cache) -> Option<Prints> {
    if let Some(hit) = job.oid.as_deref().and_then(|o| cache.get(o)) {
        return Some(hit);
    }
    let file = top.join(&job.path);
    let meta = std::fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(&file).ok()?;
    let prints = Arc::new(prints_of(&job.path, &bytes));
    if let Some(oid) = &job.oid {
        cache.put(oid, Arc::clone(&prints));
    }
    Some(prints)
}

/// Every function of a file's bytes; nothing when it is not UTF-8, not a
/// supported language or does not parse.
pub(super) fn prints_of(path: &str, bytes: &[u8]) -> Vec<CachedFn> {
    match (
        Language::from_path(Path::new(path)),
        std::str::from_utf8(bytes),
    ) {
        (Some(lang), Ok(src)) => fingerprint_all(lang, src),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Other worktrees and branches.

/// A worktree or branch to check.
#[derive(Debug, Clone)]
struct Source {
    origin: Origin,
    branch: String,
    worktree: Option<PathBuf>,
    tip: String,
}

fn list_sources(
    top: &Path,
    head: &str,
    worktrees: &[Worktree],
    my_branch: Option<&str>,
) -> Result<Vec<Source>, ScanError> {
    let mut sources = Vec::new();
    let mut checked_out: HashSet<&str> = HashSet::new();
    for w in worktrees {
        if let Some(b) = &w.branch {
            checked_out.insert(b);
        }
        if same_dir(&w.path, top) {
            continue;
        }
        let Some(tip) = &w.head else { continue };
        if !w.path.is_dir() {
            continue; // prunable: the directory is gone
        }
        sources.push(Source {
            origin: Origin::Worktree,
            branch: w.branch.clone().unwrap_or_else(|| "(detached)".to_string()),
            worktree: Some(w.path.clone()),
            tip: tip.clone(),
        });
    }
    for line in git_lines(
        top,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname:short)",
            "refs/heads",
        ],
    )? {
        let Some((tip, name)) = line.split_once(' ') else {
            continue;
        };
        if checked_out.contains(name) || my_branch == Some(name) || tip == head {
            continue;
        }
        sources.push(Source {
            origin: Origin::Branch,
            branch: name.to_string(),
            worktree: None,
            tip: tip.to_string(),
        });
    }
    Ok(sources)
}

/// One changed file of another source: all functions of its tip version
/// and the indices of those that are new or changed since the merge base.
struct ChangedFile {
    path: String,
    tip: Prints,
    changed: Vec<usize>,
}

type SourceFiles = Vec<ChangedFile>;

fn check_source(
    top: &Path,
    head: &str,
    src: &Source,
    cache: &Cache,
    skip: &(dyn Fn(&str) -> bool + Sync),
) -> Result<SourceFiles, String> {
    let label = format!("{} {}", src.origin.as_str(), src.branch);
    let warn = |e: ScanError| format!("{label}: {e}");
    let base = match git(top, &["merge-base", head, &src.tip], None) {
        Ok(out) => String::from_utf8_lossy(&out).trim().to_string(),
        Err(ScanError::Git { stderr, .. }) if stderr.is_empty() => {
            return Err(format!(
                "{label}: no common history with HEAD (unrelated history); skipped"
            ))
        }
        Err(e) => return Err(warn(e)),
    };
    if src.origin == Origin::Branch && base == src.tip {
        return Ok(Vec::new()); // no unmerged commits
    }
    let mut paths: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |raw: &[u8], paths: &mut Vec<String>| {
        if let Ok(p) = std::str::from_utf8(raw) {
            if !p.contains('\n')
                && Language::from_path(Path::new(p)).is_some()
                && seen.insert(p.to_string())
                && !skip(p)
            {
                paths.push(p.to_string());
            }
        }
    };
    match &src.worktree {
        // Working tree (committed and uncommitted) against the base, plus
        // untracked files.
        Some(wt) => {
            let diff = git(
                wt,
                &["diff", "--name-only", "--no-renames", "-z", &base],
                None,
            )
            .map_err(warn)?;
            let untracked = git(
                wt,
                &["ls-files", "-z", "--others", "--exclude-standard"],
                None,
            )
            .map_err(warn)?;
            for p in split_z(&diff).chain(split_z(&untracked)) {
                push(p, &mut paths);
            }
        }
        None => {
            let diff = git(
                top,
                &["diff", "--name-only", "--no-renames", "-z", &base, &src.tip],
                None,
            )
            .map_err(warn)?;
            for p in split_z(&diff) {
                push(p, &mut paths);
            }
        }
    }
    if paths.is_empty() {
        return Ok(Vec::new());
    }

    // Base blobs (and tip blobs for branches) by blob id, through the cache.
    let mut specs: Vec<String> = paths.iter().map(|p| format!("{base}:{p}")).collect();
    if src.worktree.is_none() {
        specs.extend(paths.iter().map(|p| format!("{}:{p}", src.tip)));
    }
    let blobs = read_blobs(top, &specs, &paths, cache).map_err(warn)?;
    let (base_prints, tip_blobs) = blobs.split_at(paths.len());

    // Tip functions of every path (`None`: deleted or too big), so that a
    // function moved from one changed file to another is seen as a move.
    let mut files: Vec<super::since::ChangedFile> = Vec::with_capacity(paths.len());
    for (i, path) in paths.iter().enumerate() {
        let tip: Option<Prints> = match &src.worktree {
            Some(wt) => {
                let file = wt.join(path);
                match std::fs::symlink_metadata(&file) {
                    Ok(meta) if meta.is_file() && meta.len() <= MAX_FILE_BYTES => {
                        match std::fs::read(&file) {
                            Ok(bytes) => Some(Arc::new(prints_of(path, &bytes))),
                            Err(e) => {
                                return Err(format!("{label}: {}: {e}", file.display()));
                            }
                        }
                    }
                    _ => None, // deleted, not a file or too big
                }
            }
            None => tip_blobs[i].clone(),
        };
        files.push(super::since::ChangedFile {
            path: path.clone(),
            base: base_prints[i].clone(),
            here: tip,
        });
    }
    // New or changed, minus moves and renames across the source's files.
    let added = super::since::added_fns(&files);
    let mut out = Vec::new();
    for f in files {
        let Some(tip) = f.here else { continue };
        let changed: Vec<usize> = tip
            .iter()
            .enumerate()
            .filter(|(_, g)| added.contains(&(f.path.clone(), g.name.clone(), g.lines.0)))
            .map(|(i, _)| i)
            .collect();
        if !changed.is_empty() {
            out.push(ChangedFile {
                path: f.path,
                tip,
                changed,
            });
        }
    }
    Ok(out)
}

/// The functions of each `rev:path` spec (`None` when missing or too big),
/// from the cache or one `git cat-file --batch`. `paths[i % paths.len()]`
/// is the path of `specs[i]` (for language detection).
pub(super) fn read_blobs(
    top: &Path,
    specs: &[String],
    paths: &[String],
    cache: &Cache,
) -> Result<Vec<Option<Prints>>, ScanError> {
    let mut input = String::new();
    for s in specs {
        input.push_str(s);
        input.push('\n');
    }
    let out = git(top, &["cat-file", "--batch-check"], Some(input.as_bytes()))?;
    let checks = parse_batch_check(&out, specs.len())?;
    let mut result: Vec<Option<Prints>> = vec![None; specs.len()];
    let mut want: Vec<(usize, String)> = Vec::new();
    for (i, check) in checks.into_iter().enumerate() {
        let Some((oid, size)) = check else { continue };
        if size > MAX_FILE_BYTES {
            continue;
        }
        match cache.get(&oid) {
            Some(hit) => result[i] = Some(hit),
            None => want.push((i, oid)),
        }
    }
    if want.is_empty() {
        return Ok(result);
    }
    let mut input = String::new();
    for (_, oid) in &want {
        input.push_str(oid);
        input.push('\n');
    }
    let out = git(top, &["cat-file", "--batch"], Some(input.as_bytes()))?;
    let bodies = parse_batch(&out, want.len())?;
    for ((i, oid), body) in want.into_iter().zip(bodies) {
        let Some(body) = body else { continue };
        let prints = Arc::new(prints_of(&paths[i % paths.len()], &body));
        cache.put(&oid, Arc::clone(&prints));
        result[i] = Some(prints);
    }
    Ok(result)
}

/// Indices, ascending, of the functions of `tip` that are new or changed
/// against `base`: not unchanged (same name, same exact fingerprint in the
/// base) and not a rename (same exact fingerprint as a base function whose
/// name is gone from the tip).
///
/// Names are compared as written in the source, without the parser's `#n`
/// suffix, so reordering functions that share a name (overloads, Go `init`)
/// changes nothing. Functions are counted, not only looked up: each base
/// function excuses one tip function, so a second copy under the same name,
/// or a copy next to a rename, is still reported.
pub fn changed_fns(base: &[CachedFn], tip: &[CachedFn]) -> Vec<usize> {
    type Key = (u64, u32);
    let key = |f: &CachedFn| -> Key { (f.print.exact, f.print.tokens) };
    // Take one from a count, if there is one left.
    fn take(count: Option<&mut usize>) -> bool {
        match count {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        }
    }

    // Base functions without an unchanged counterpart in the tip.
    let mut left: HashMap<&str, HashMap<Key, usize>> = HashMap::new();
    for f in base {
        let keys = left.entry(written_name(&f.name)).or_default();
        *keys.entry(key(f)).or_insert(0) += 1;
    }
    let mut rest: Vec<usize> = Vec::new();
    // Tip functions in `rest`, per name.
    let mut extra: HashMap<&str, usize> = HashMap::new();
    for (i, f) in tip.iter().enumerate() {
        let name = written_name(&f.name);
        if !take(left.get_mut(name).and_then(|keys| keys.get_mut(&key(f)))) {
            rest.push(i);
            *extra.entry(name).or_insert(0) += 1;
        }
    }
    // A name the tip has fewer of lost a function: it may have been renamed.
    let mut gone: HashMap<Key, usize> = HashMap::new();
    for (name, keys) in left {
        if keys.values().sum::<usize>() > extra.get(name).copied().unwrap_or(0) {
            for (k, n) in keys {
                *gone.entry(k).or_insert(0) += n;
            }
        }
    }
    rest.retain(|&i| !tip.get(i).is_some_and(|f| take(gone.get_mut(&key(f)))));
    rest
}

/// `init#2` -> `init`: the name without the parser's suffix for repeated
/// names. A private `C.#x` stays whole.
fn written_name(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

// ---------------------------------------------------------------------------
// Git plumbing (modelled on `crate::radar`).

pub(super) fn git(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, ScanError> {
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
        .map_err(ScanError::Spawn)?;
    // Input can be large (one line per file): write it from another thread
    // so git never blocks on a full stdout pipe while we block on stdin.
    let pipe = child.stdin.take();
    let out = std::thread::scope(|s| {
        let writer = stdin.zip(pipe).map(|(input, mut pipe)| {
            s.spawn(move || {
                let _ = pipe.write_all(input);
            })
        });
        let out = child.wait_with_output();
        if let Some(w) = writer {
            let _ = w.join();
        }
        out
    })
    .map_err(ScanError::Spawn)?;
    if !out.status.success() {
        return Err(ScanError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

fn git_lines(dir: &Path, args: &[&str]) -> Result<Vec<String>, ScanError> {
    Ok(String::from_utf8_lossy(&git(dir, args, None)?)
        .lines()
        .map(str::to_string)
        .collect())
}

/// NUL-separated records, without empty ones.
pub(super) fn split_z(out: &[u8]) -> impl Iterator<Item = &[u8]> {
    out.split(|&b| b == 0).filter(|r| !r.is_empty())
}

/// `(blob id, size)` per line of `git cat-file --batch-check`; `None` for
/// missing objects and non-blobs.
fn parse_batch_check(out: &[u8], count: usize) -> Result<Vec<Option<(String, u64)>>, ScanError> {
    let text = String::from_utf8_lossy(out);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() != count {
        return Err(ScanError::Parse("cat-file --batch-check".to_string()));
    }
    Ok(lines
        .into_iter()
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            match f.as_slice() {
                [oid, "blob", size] => size.parse().ok().map(|s| (oid.to_string(), s)),
                _ => None,
            }
        })
        .collect())
}

/// One object from `git cat-file --batch`; `None` when missing.
fn parse_batch(mut out: &[u8], count: usize) -> Result<Vec<Option<Vec<u8>>>, ScanError> {
    let bad = || ScanError::Parse("cat-file --batch".to_string());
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
            objects.push(None);
        }
    }
    Ok(objects)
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

#[cfg(test)]
mod tests {
    use super::*;

    const HELPER: &str = "export function chunk(items, size) {\n  const out = [];\n  for (let i = 0; i < items.length; i += size) {\n    out.push(items.slice(i, i + size));\n  }\n  return out;\n}\n";
    const OTHER: &str = "export function sum(xs) {\n  let t = 0;\n  for (const x of xs) {\n    t += x;\n  }\n  return t;\n}\n";

    fn fns(src: &str) -> Vec<CachedFn> {
        fingerprint_all(Language::TypeScript, src)
    }

    fn names(base: &str, tip: &str) -> Vec<String> {
        let (b, t) = (fns(base), fns(tip));
        changed_fns(&b, &t)
            .into_iter()
            .map(|i| t[i].name.clone())
            .collect()
    }

    #[test]
    fn only_new_or_changed_functions_count() {
        let both = format!("{HELPER}\n{OTHER}");
        let s = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // The bodies A (`chunk`) and B (`sum`) under other names.
        let a = |name: &str| HELPER.replace("chunk", name);
        let b = |name: &str| OTHER.replace("sum", name);
        // (base, tip, functions reported)
        let cases: Vec<(String, String, Vec<String>)> = vec![
            // Unchanged file: nothing.
            (both.clone(), both.clone(), s(&[])),
            // New file: everything.
            (String::new(), both.clone(), s(&["chunk", "sum"])),
            // One function added.
            (HELPER.to_string(), both.clone(), s(&["sum"])),
            // Only formatting and comments changed: same fingerprint.
            (
                both.clone(),
                both.replace("  return out;", "  // done\n  return    out;"),
                s(&[]),
            ),
            // A real change to one function.
            (
                both.clone(),
                both.replace("t += x;", "t += x * 2;"),
                s(&["sum"]),
            ),
            // A rename in place is not a new copy.
            (
                both.clone(),
                both.replace("function chunk", "function batches"),
                s(&[]),
            ),
            // A copy under a new name while the original stays: reported.
            (
                both.clone(),
                format!("{both}\n{}", HELPER.replace("chunk", "batches")),
                s(&["batches"]),
            ),
            // Functions sharing a name, swapped: the parser numbers them the
            // other way round, but nothing changed.
            (a("init") + &b("init"), b("init") + &a("init"), s(&[])),
            // One added above another of the same name: only the new one.
            (a("init"), b("init") + &a("init"), s(&["init"])),
            // A second copy under the same name.
            (a("init"), a("init") + &a("init"), s(&["init#2"])),
            // One of two functions sharing a name renamed.
            (a("init") + &b("init"), a("init") + &b("setup"), s(&[])),
            // The first of two deleted, the second copied.
            (a("init") + &b("init"), b("init") + &b("copy"), s(&["copy"])),
            // A rename and a copy: one gone function excuses only one.
            (
                HELPER.to_string(),
                a("batches") + &a("pieces"),
                s(&["pieces"]),
            ),
        ];
        for (base, tip, want) in cases {
            assert_eq!(names(&base, &tip), want, "tip:\n{tip}");
        }
    }

    #[test]
    fn batch_check_parser() {
        let out = b"abc blob 12\nx:y missing\ndef tree 40\n";
        let got = parse_batch_check(out, 3).unwrap();
        assert_eq!(got, vec![Some(("abc".to_string(), 12)), None, None]);
        assert!(parse_batch_check(out, 2).is_err());
    }

    #[test]
    fn batch_parser_handles_missing_objects() {
        let out = b"abc blob 3\nfoo\nx missing\n";
        let got = parse_batch(out, 2).unwrap();
        assert_eq!(got, vec![Some(b"foo".to_vec()), None]);
        assert!(parse_batch(b"abc blob 9\nfoo\n", 1).is_err());
    }

    #[test]
    fn split_z_skips_empty_records() {
        let got: Vec<&[u8]> = split_z(b"a\0\0b c\0").collect();
        assert_eq!(got, vec![&b"a"[..], &b"b c"[..]]);
    }
}
