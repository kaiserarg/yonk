//! Replay engine for `yonk bench`: redo a repo's past merge commits once with
//! plain git and once with Yonk as the merge driver, and record what each did.
//!
//! Every merge runs in a temporary, detached git worktree under the OS temp
//! dir. The user's working tree, index, refs and config are never touched:
//! Yonk is configured for the replay only, with `-c` options and a temp
//! attributes file, and each temp worktree is removed again (also on error,
//! through a drop guard). All git access goes through the `git` CLI.
//!
//! Isolation details a reviewer may want to check:
//! - hooks are disabled (`core.hooksPath` points at an empty temp dir), and
//!   so are rerere, auto-gc and auto-maintenance, which would write to the
//!   user's repo;
//! - the Yonk driver runs with `YONK_STATS=0`, so replays don't pollute the
//!   user's `yonk stats`;
//! - the Yonk driver appends one line per file merge whose clean entity
//!   result validation rejected to the file named by [`REJECTIONS_ENV`], a
//!   per-merge file in the temp dir, so the replay can count them;
//! - for the plain-git run, a `merge.yonk.driver` the user may already have
//!   (from `yonk setup`) is overridden with `git merge-file`, git's own text
//!   merge, so "plain git" really is plain git;
//! - for the Yonk run, the repo's own `.gitattributes` would outrank the temp
//!   attributes file (`core.attributesFile` has the lowest precedence), so a
//!   repo marking a file `merge=text` would keep Yonk out where `yonk setup`
//!   lets it in. On git 2.42+ the Yonk run therefore reads attributes from a
//!   synthetic tree (`GIT_ATTR_SOURCE`): the first parent's `.gitattributes`
//!   files, with the root one followed by exactly the lines `yonk setup`
//!   writes (Yonk's lines, then the repo's own `merge=union`, custom driver,
//!   `-merge` and `merge=binary` lines repeated, which stay the repo's:
//!   beads yonk-m7lb and yonk-9m6a, see
//!   [`super::attrs`]). The tree's objects are unreachable loose objects
//!   that `git gc` prunes. Only the user's own `$GIT_DIR/info/attributes`
//!   still outranks it. Older git uses the temp attributes file alone and
//!   skips (as an error) a merge whose root `.gitattributes` would then keep
//!   Yonk out of a file both sides changed, so every git version counts the
//!   same merges the same way.
//! - a commit can hold files its own `.gitattributes` would normalize (CRLF
//!   blobs under `text eol=lf`, as in numpy). A fresh checkout of it can then
//!   look modified (git's racy-timestamp check), and `git merge` refuses
//!   ("Your local changes ... would be overwritten", next to CRLF warnings).
//!   Success is decided by git's exit status alone, never by stderr; but when
//!   a merge fails on a worktree that already looked modified, the replay
//!   redoes both runs with in-tree content conversion switched off
//!   (`GIT_ATTR_SOURCE` = a tree of the same attribute files, each ending
//!   with a line that unsets `text`, `eol`, `filter` and the like, git
//!   2.42+). Every `merge` line stays, so plain git keeps the repo's union
//!   or custom drivers and the Yonk run keeps the synthetic tree's lines
//!   (bead yonk-1u56). A worktree still dirty after that is an error (a
//!   skipped merge), never a result.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};

use anyhow::{bail, Context, Result};

/// The `.gitattributes` text that routes files to Yonk in the replay, one
/// line each with a trailing newline: exactly the lines `yonk setup` writes
/// (one `*.<ext>` line per extension of every registered language pack, one
/// line per pack file name such as `BUILD` or `Dockerfile.*`, then the
/// manifests and lockfiles of
/// `yonk_core::structured::ATTR_PATTERNS` and the changelog globs of
/// `structured::changelog::ATTR_PATTERNS`, matched by file name at any
/// depth, and last the directory patterns of
/// `structured::ATTR_PATH_PATTERNS` such as `**/requirements/*.txt`), so the bench measures what a user of `yonk setup` gets. This is
/// the single source: `yonk setup` writes this text into its block, and
/// [`routed_to_yonk`] matches the same registry and patterns. It is built
/// from the registry, so a new pack is routed without touching this file.
pub fn yonk_attr_text() -> String {
    let mut s = String::with_capacity(640);
    for lang in yonk_core::Language::all() {
        for ext in lang.extensions() {
            s.push_str("*.");
            s.push_str(ext);
            s.push_str(" merge=yonk\n");
        }
    }
    // Then each pack file name (`BUILD`, `Dockerfile.*`), once.
    let names = yonk_core::Language::all().flat_map(|lang| lang.filenames().iter().copied());
    let mut seen: Vec<String> = Vec::new();
    for line in name_lines(names) {
        if !seen.contains(&line) {
            s.push_str(&line);
            s.push('\n');
            seen.push(line);
        }
    }
    for name in attr_patterns().chain(yonk_core::structured::ATTR_PATH_PATTERNS) {
        s.push_str(name);
        s.push_str(" merge=yonk\n");
    }
    s
}

/// Whether git matches the path pattern `pattern` (one of
/// `yonk_core::structured::ATTR_PATH_PATTERNS`: `**/<dir>/*<suffix>`, where
/// `<dir>` may hold several components such as `.github/workflows`) to
/// `path`: its parent directory is `<dir>` or ends with `/<dir>`, and its
/// file name ends with `<suffix>` (git's `*` also matches nothing, never a
/// slash).
fn path_pattern_routed(pattern: &str, path: &str) -> bool {
    let Some((dir, glob)) = pattern
        .strip_prefix("**/")
        .and_then(|rel| rel.rsplit_once('/'))
    else {
        return false;
    };
    let Some(suffix) = glob.strip_prefix('*') else {
        return false;
    };
    if dir.is_empty() || suffix.contains(['*', '?', '[', '\\']) {
        return false;
    }
    let Some((parent, name)) = path.rsplit_once('/') else {
        return false;
    };
    let dir_matches = parent
        .strip_suffix(dir)
        .is_some_and(|above| above.is_empty() || above.ends_with('/'));
    dir_matches && name.ends_with(suffix)
}

/// The file-name patterns routed to Yonk: the structured files, then the
/// changelog globs (`CHANGELOG*`, ...).
fn attr_patterns() -> impl Iterator<Item = &'static &'static str> {
    yonk_core::structured::ATTR_PATTERNS
        .iter()
        .chain(yonk_core::structured::changelog::ATTR_PATTERNS)
}

/// Environment variable naming a file the `yonk merge` driver appends one
/// line (`<reason>\t<path>`) to for each file merge whose clean entity result
/// validation rejected (see `yonk_core::validate`). Set by the replay only.
pub const REJECTIONS_ENV: &str = "YONK_BENCH_REJECTIONS";

/// A `merge.yonk.driver` builder for the Yonk run in place of `yonk merge`
/// (`yonk bench --driver`, see `bench/external.rs`): given the yonk binary's
/// path, the driver line. Set once per process, before replaying.
static YONK_RUN_DRIVER: std::sync::OnceLock<DriverLine> = std::sync::OnceLock::new();

/// See [`YONK_RUN_DRIVER`].
pub type DriverLine = Box<dyn Fn(&str) -> String + Send + Sync>;

/// Make the Yonk run call another driver line (see [`YONK_RUN_DRIVER`]).
/// Fails if one is already set.
pub fn set_yonk_run_driver(line: DriverLine) -> Result<()> {
    if YONK_RUN_DRIVER.set(line).is_err() {
        bail!("the bench's merge driver is already set");
    }
    Ok(())
}

/// Whether the Yonk run calls an external driver ([`set_yonk_run_driver`]
/// was called). Then the Yonk engine's own verdicts on a conflict (such as
/// [`MergeRecord::refused_clean_files`]) say nothing about why that driver
/// conflicted, so the replay leaves them out (bead yonk-s88m).
pub fn external_driver_set() -> bool {
    YONK_RUN_DRIVER.get().is_some()
}

/// The Yonk run's driver line set by [`set_yonk_run_driver`], if any.
fn yonk_run_driver_line(yonk_bin: &str) -> Option<String> {
    YONK_RUN_DRIVER.get().map(|f| f(yonk_bin))
}

/// Driver used for the plain-git run if the repo's attributes already name
/// `merge=yonk`: git's own 3-way text merge.
const PLAIN_GIT_DRIVER: &str = "git merge-file --marker-size=%L %A %O %B";

/// Git's well-known empty tree: as `GIT_ATTR_SOURCE`, it switches off every
/// in-tree `.gitattributes` (git resolves this id without it being stored).
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// What to replay.
#[derive(Debug, Clone)]
pub struct ReplayOptions {
    /// Any directory inside the repository.
    pub repo: PathBuf,
    /// The `yonk` binary git should call as the merge driver.
    pub yonk_bin: PathBuf,
    /// Replay at most this many (non-octopus) merges, newest first.
    pub limit: Option<usize>,
    /// Only merges newer than this (`git rev-list --since`).
    pub since: Option<String>,
    /// Replay the merges listed in this file instead of HEAD's history
    /// (`bench/merge_list.rs`); `limit` keeps its first lines.
    pub merges: Option<PathBuf>,
}

/// A two-parent merge commit to replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeCommit {
    pub commit: String,
    pub parent1: String,
    pub parent2: String,
}

/// What plain git and Yonk did with one past merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRecord {
    /// The merge commit's full hash.
    pub commit: String,
    /// Files both plain git and Yonk merged cleanly but to different
    /// contents, sorted by path. Empty when the two agree everywhere.
    pub clean_diffs: Vec<CleanDiff>,
    /// Files plain git left conflicted, sorted.
    pub git_conflicted_files: Vec<String>,
    /// Files still conflicted with Yonk as the merge driver, sorted.
    pub yonk_conflicted_files: Vec<String>,
    /// Whether Yonk's clean result equals the committed (human) resolution
    /// for every file git conflicted on. `None` when git had no conflict or
    /// Yonk did not merge cleanly, so there is nothing to compare.
    pub yonk_matches_human: Option<bool>,
    /// File merges whose clean entity result validation rejected, so Yonk
    /// returned the line merge instead.
    pub validation_rejected: usize,
    /// Each conflict Yonk removed (a file git conflicted on that Yonk merged
    /// cleanly), sorted, with whether Yonk's result equals the committed
    /// (human) resolution of that file. Checked per file, so it is filled
    /// even when other files of the merge still conflict with Yonk.
    pub removed_vs_human: Vec<(String, bool)>,
    /// Caught breaks, sorted: files Yonk left conflicted that plain git
    /// merged cleanly, where git's clean result has a broken reference (a
    /// use of a name one side deleted or renamed, found by `yonk check`'s
    /// semantic checks, or a break the merge driver counts, such as a
    /// literal key both sides added differently; see
    /// [`super::checked::classify_added`]). Yonk's
    /// conflict there is wanted, so these are not [`Self::conflicts_added`].
    pub caught_break_files: Vec<String>,
    /// Clean merges refused, sorted: of the [conflicts added](Self::conflicts_added),
    /// the files the merge driver conflicts on on structure alone, with no
    /// finding in git's clean result (`MergeReport::refused_clean`, such as
    /// an edit or move against a delete). Still conflicts added; this only
    /// says why (bead yonk-bokd). Always empty with an external driver
    /// (`yonk bench --driver`): `refused_clean` is the Yonk engine's reason,
    /// not that driver's (bead yonk-s88m).
    pub refused_clean_files: Vec<String>,
}

impl MergeRecord {
    /// Files git conflicted on that Yonk merged cleanly.
    pub fn conflicts_removed(&self) -> usize {
        self.git_conflicted_files
            .iter()
            .filter(|f| !self.yonk_conflicted_files.contains(f))
            .count()
    }

    /// Files Yonk left conflicted that plain git merged cleanly, minus the
    /// [caught breaks](Self::caught_breaks): conflicts Yonk added over a
    /// sound git result. "Never worse than git" means this should stay at
    /// zero.
    pub fn conflicts_added(&self) -> usize {
        self.yonk_conflicted_files
            .iter()
            .filter(|f| {
                !self.git_conflicted_files.contains(f) && !self.caught_break_files.contains(f)
            })
            .count()
    }

    /// Files Yonk conflicted on where git's clean result has a broken
    /// reference (see [`Self::caught_break_files`]).
    pub fn caught_breaks(&self) -> usize {
        self.caught_break_files.len()
    }

    /// Of the [conflicts added](Self::conflicts_added), the clean merges
    /// the driver refused on structure alone (see
    /// [`Self::refused_clean_files`]).
    pub fn clean_merges_refused(&self) -> usize {
        self.refused_clean_files
            .iter()
            .filter(|f| {
                self.yonk_conflicted_files.contains(f)
                    && !self.git_conflicted_files.contains(f)
                    && !self.caught_break_files.contains(f)
            })
            .count()
    }
}

/// A file plain git and Yonk both merged cleanly, with different results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanDiff {
    pub path: String,
    /// Whether git's result equals the committed (human) version of the file.
    pub git_matches_human: bool,
    /// Whether Yonk's result equals the committed (human) version of the file.
    pub yonk_matches_human: bool,
}

/// Totals over a replay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BenchSummary {
    /// Merges replayed successfully.
    pub merges: usize,
    /// Merges that could not be replayed (errors), not counted elsewhere.
    pub skipped: usize,
    /// Files both git and Yonk merged cleanly but differently, summed.
    pub clean_diffs: usize,
    /// Of those, files where git's result equals the human resolution.
    pub clean_diffs_git_matches_human: usize,
    /// Of those, files where Yonk's result equals the human resolution.
    pub clean_diffs_yonk_matches_human: usize,
    /// Merges where plain git left at least one conflicted file.
    pub git_conflicted_merges: usize,
    /// Merges where Yonk left at least one conflicted file.
    pub yonk_conflicted_merges: usize,
    /// Conflicted files with plain git, summed over all merges.
    pub git_conflicts: usize,
    /// Conflicted files with Yonk, summed over all merges.
    pub yonk_conflicts: usize,
    /// Files git conflicted on that Yonk merged cleanly, summed.
    pub conflicts_removed: usize,
    /// Files Yonk conflicted on that plain git merged cleanly, minus the
    /// caught breaks, summed.
    pub conflicts_added: usize,
    /// Files Yonk conflicted on whose clean git result has a broken
    /// reference, summed (see [`MergeRecord::caught_break_files`]).
    pub caught_breaks: usize,
    /// Of `conflicts_added`, the clean merges the driver refused on
    /// structure alone, summed (see [`MergeRecord::refused_clean_files`]).
    pub clean_merges_refused: usize,
    /// Merges whose clean Yonk result equals the human resolution.
    pub matches_human: usize,
    /// Merges whose clean Yonk result differs from the human resolution.
    pub differs_from_human: usize,
    /// File merges whose clean entity result validation rejected, summed.
    pub validation_rejected: usize,
    /// Removed conflicts (files) whose Yonk result equals the human
    /// resolution, counted per file, whether or not the merge turned clean.
    pub removed_match_human: usize,
    /// Removed conflicts (files) whose Yonk result differs from the human
    /// resolution, counted per file.
    pub removed_differ_human: usize,
}

impl BenchSummary {
    pub fn from_records(records: &[MergeRecord], skipped: usize) -> BenchSummary {
        let mut s = BenchSummary {
            skipped,
            ..BenchSummary::default()
        };
        for r in records {
            s.merges += 1;
            s.clean_diffs += r.clean_diffs.len();
            for d in &r.clean_diffs {
                s.clean_diffs_git_matches_human += usize::from(d.git_matches_human);
                s.clean_diffs_yonk_matches_human += usize::from(d.yonk_matches_human);
            }
            s.git_conflicted_merges += usize::from(!r.git_conflicted_files.is_empty());
            s.yonk_conflicted_merges += usize::from(!r.yonk_conflicted_files.is_empty());
            s.git_conflicts += r.git_conflicted_files.len();
            s.yonk_conflicts += r.yonk_conflicted_files.len();
            s.conflicts_removed += r.conflicts_removed();
            s.validation_rejected += r.validation_rejected;
            s.conflicts_added += r.conflicts_added();
            s.caught_breaks += r.caught_breaks();
            s.clean_merges_refused += r.clean_merges_refused();
            match r.yonk_matches_human {
                Some(true) => s.matches_human += 1,
                Some(false) => s.differs_from_human += 1,
                None => {}
            }
            for (_, same) in &r.removed_vs_human {
                if *same {
                    s.removed_match_human += 1;
                } else {
                    s.removed_differ_human += 1;
                }
            }
        }
        s
    }

    /// The plain one-line summary `yonk bench` prints.
    pub fn one_line(&self) -> String {
        let mut line = format!(
            "Yonk would have removed {} of {} merge conflicts ({} merges replayed, {} conflicted with git, {} with yonk; {} of {} clean yonk results match the human resolution; {} conflicts added",
            self.conflicts_removed,
            self.git_conflicts,
            self.merges,
            self.git_conflicted_merges,
            self.yonk_conflicted_merges,
            self.matches_human,
            self.matches_human + self.differs_from_human,
            self.conflicts_added,
        );
        line.push_str(&format!("; {} caught breaks", self.caught_breaks));
        line.push_str(&format!(
            "; {} of the conflicts added are clean merges refused",
            self.clean_merges_refused
        ));
        line.push_str(&format!(
            "; {} file merges rejected by validation",
            self.validation_rejected
        ));
        line.push_str(&format!(
            "; {} of {} removed conflicts match the human resolution file by file",
            self.removed_match_human,
            self.removed_match_human + self.removed_differ_human,
        ));
        if self.skipped > 0 {
            line.push_str(&format!("; {} skipped", self.skipped));
        }
        line.push_str(&format!(
            "; {} files merged cleanly by both but differently (git matches the human resolution on {}, yonk on {})",
            self.clean_diffs, self.clean_diffs_git_matches_human, self.clean_diffs_yonk_matches_human,
        ));
        line.push(')');
        line
    }
}

/// Replay every selected merge in order. A merge that fails to replay is
/// reported through `on_error` and counted as skipped; errors that affect the
/// whole run (not a repo, no `git`) are returned.
pub fn replay(
    opts: &ReplayOptions,
    mut on_error: impl FnMut(&str, &anyhow::Error),
) -> Result<(Vec<MergeRecord>, BenchSummary)> {
    let merges = list_merges(opts)?;
    let scratch = Scratch::new()?;
    let mut records = Vec::with_capacity(merges.len());
    let mut skipped = 0;
    for (i, m) in merges.iter().enumerate() {
        match replay_merge(&opts.repo, &scratch, &opts.yonk_bin, m, i) {
            Ok(r) => records.push(r),
            Err(e) => {
                skipped += 1;
                on_error(&m.commit, &e);
            }
        }
    }
    let summary = BenchSummary::from_records(&records, skipped);
    Ok((records, summary))
}

/// Two-parent merges reachable from HEAD, newest first; octopus merges skipped.
/// With [`ReplayOptions::merges`], the listed merges in file order instead.
pub fn list_merges(opts: &ReplayOptions) -> Result<Vec<MergeCommit>> {
    if let Some(file) = &opts.merges {
        return super::merge_list::load(&opts.repo, file, opts.limit);
    }
    let mut cmd = git_cmd(&opts.repo, None);
    cmd.args(["rev-list", "--merges", "--parents"]);
    if let Some(since) = &opts.since {
        cmd.arg(format!("--since={since}"));
    }
    cmd.args(["HEAD", "--"]);
    let out = run_ok(
        &mut cmd,
        "listing merge commits (is this a git repo with commits?)",
    )?;
    let text = String::from_utf8_lossy(&out.stdout);
    let merges = text.lines().filter_map(|line| {
        let mut it = line.split_whitespace();
        let (commit, parent1, parent2) = (it.next()?, it.next()?, it.next()?);
        // Octopus merges (3+ parents) are skipped.
        it.next().is_none().then(|| MergeCommit {
            commit: commit.to_owned(),
            parent1: parent1.to_owned(),
            parent2: parent2.to_owned(),
        })
    });
    Ok(match opts.limit {
        Some(n) => merges.take(n).collect(),
        None => merges.collect(),
    })
}

/// Per-run temp dir: an empty hooks dir, Yonk's attributes file and the
/// temp worktrees. Removed on drop.
pub struct Scratch {
    root: PathBuf,
    /// Unique per call (`<pid>-<nanos>-<seq>`), part of every temp worktree's
    /// name.
    tag: String,
    hooks: PathBuf,
    attributes: PathBuf,
    /// Whether git supports `GIT_ATTR_SOURCE` (git 2.42+).
    attr_source: bool,
    /// Bounds the source text the run's merges load at once.
    gate: ByteGate,
}

/// Per-process sequence number for [`Scratch`] roots: `<pid>-<nanos>` alone
/// can repeat when two threads (or two quick calls) read the clock at the
/// same subsecond, making `create_dir` fail with "File exists".
static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

impl Scratch {
    pub fn new() -> Result<Scratch> {
        Scratch::with_budget(DEFAULT_BUDGET)
    }

    /// [`Scratch::new`] with another [`ByteGate`] budget, in bytes.
    pub fn with_budget(budget: u64) -> Result<Scratch> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir();
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let tag = format!("{}-{nanos}-{seq}", std::process::id());
        let root = tmp.join(format!("yonk-bench-{tag}"));
        std::fs::create_dir_all(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        std::fs::create_dir(&root).with_context(|| format!("creating {}", root.display()))?;
        let scratch = Scratch {
            hooks: root.join("hooks"),
            attributes: root.join("attributes"),
            attr_source: git_supports_attr_source(),
            root,
            tag,
            gate: ByteGate::new(budget),
        };
        std::fs::create_dir(&scratch.hooks).context("creating the empty hooks dir")?;
        std::fs::write(&scratch.attributes, yonk_attr_text())
            .context("writing the attributes file")?;
        Ok(scratch)
    }

    /// What the run's [`ByteGate`] has admitted so far.
    pub fn gate_stats(&self) -> GateStats {
        self.gate.stats()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The default [`ByteGate`] budget: 32 MiB of source text. The semantic
/// checks keep every version of every changed file until they end, and its
/// syntax trees, measured at 50 to 60 times the source text, for up to 8 MiB
/// of source text per merge (`TREE_BUDGET_BYTES` in `yonk_core::checks`); the
/// trees of the rest are parsed again when needed, one file at a time. So a
/// single wide merge stays near half a gigabyte of live memory, but many
/// smaller ones that fill the budget together keep all their trees, up to
/// about 2 GB. The process can hold more: glibc keeps
/// freed trees in per-thread arenas (`MALLOC_ARENA_MAX=1` avoids that).
pub const DEFAULT_BUDGET: u64 = 32 << 20;

/// Bounds the source text held at once by the merges of a `--jobs N` run.
/// Only the steps that load every changed file of a merge take a [`Permit`]
/// (the checks on Yonk's result and `classify_added`), so narrow merges
/// still run in parallel and only wide ones wait for each other.
///
/// A merge wider than the whole budget runs alone: the bound is
/// max(budget, widest merge), in estimated source bytes ([`merge_weight`]).
/// Nothing is skipped or truncated to fit, so results don't depend on it.
///
/// Lock order: take a permit before the pool's inspector lock, never while
/// holding it, and never two permits in one job.
pub struct ByteGate {
    budget: u64,
    state: Mutex<GateState>,
    freed: Condvar,
}

#[derive(Default)]
struct GateState {
    /// `u128`, so that no sum of weights can overflow.
    held: u128,
    running: usize,
    stats: GateStats,
}

/// What a [`ByteGate`] admitted over a run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GateStats {
    /// The most bytes held at once.
    pub peak: u128,
    /// The heaviest single permit.
    pub widest: u64,
    /// The most permits held at once.
    pub max_running: usize,
}

impl ByteGate {
    pub fn new(budget: u64) -> ByteGate {
        ByteGate {
            budget,
            state: Mutex::default(),
            freed: Condvar::new(),
        }
    }

    /// Wait until `weight` bytes fit in the budget, or nothing is held.
    pub fn acquire(&self, weight: u64) -> Permit<'_> {
        let mut st = self
            .freed
            .wait_while(self.lock(), |st| {
                st.running > 0 && st.held + u128::from(weight) > u128::from(self.budget)
            })
            .unwrap_or_else(|e| e.into_inner());
        st.held += u128::from(weight);
        st.running += 1;
        st.stats.peak = st.stats.peak.max(st.held);
        st.stats.widest = st.stats.widest.max(weight);
        st.stats.max_running = st.stats.max_running.max(st.running);
        Permit { gate: self, weight }
    }

    pub fn stats(&self) -> GateStats {
        self.lock().stats
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Bytes held in a [`ByteGate`], given back on drop (also on a panic).
#[must_use]
pub struct Permit<'a> {
    gate: &'a ByteGate,
    weight: u64,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut st = self.gate.lock();
        st.held -= u128::from(self.weight);
        st.running -= 1;
        drop(st);
        self.gate.freed.notify_all();
    }
}

/// Run `f` on a thread of its own and wait for it. A step that loads every
/// changed file leaves freed memory behind in its thread's malloc arena
/// (glibc). On the pool's long-lived workers that adds up once per job; the
/// arena of a thread that ended goes to the next one instead. A panic in
/// `f` goes on in the caller; if no thread can start, `f` runs here.
pub fn on_fresh_thread<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    let f = Mutex::new(Some(f));
    let run = || {
        let f = f.lock().unwrap_or_else(|e| e.into_inner()).take();
        f.map(|f| f())
    };
    std::thread::scope(|s| {
        match std::thread::Builder::new().spawn_scoped(s, run) {
            Ok(t) => t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)),
            Err(_) => run(),
        }
        .expect("the closure is taken once")
    })
}

/// One merge's way into the run's [`ByteGate`]; its weight is computed on
/// first use, so a merge that never loads its files costs nothing.
struct MergeGate<'a> {
    gate: &'a ByteGate,
    wt: &'a Path,
    hooks: &'a Path,
    merge: &'a MergeCommit,
    weight: OnceCell<u64>,
}

impl<'a> MergeGate<'a> {
    fn new(gate: &'a ByteGate, wt: &'a Path, hooks: &'a Path, merge: &'a MergeCommit) -> Self {
        MergeGate {
            gate,
            wt,
            hooks,
            merge,
            weight: OnceCell::new(),
        }
    }

    /// A merge that can't be weighed takes the whole budget (it runs
    /// alone); its result is not affected.
    fn acquire(&self) -> Permit<'a> {
        let weight = *self.weight.get_or_init(|| {
            merge_weight(self.wt, self.hooks, self.merge).unwrap_or(self.gate.budget)
        });
        self.gate.acquire(weight)
    }
}

/// The source text the checks load for `m`, in bytes: base, ours, theirs
/// and the merged text (taken as the larger side) of every file either side
/// changed. Sizes come from git's object headers; no blob is read.
fn merge_weight(wt: &Path, hooks: &Path, m: &MergeCommit) -> Result<u64> {
    let out = run_ok(
        git_cmd(wt, Some(hooks)).args(["merge-base", &m.parent1, &m.parent2]),
        "finding the merge base",
    )?;
    let base = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    // Path -> blob ids (base, ours, theirs); an unchanged side has the base's.
    let mut paths: BTreeMap<Vec<u8>, [Option<String>; 3]> = BTreeMap::new();
    for (slot, side) in [(1, &m.parent1), (2, &m.parent2)] {
        let raw = run_ok(
            git_cmd(wt, Some(hooks)).args([
                "diff",
                "--raw",
                "-z",
                "--no-renames",
                "--no-abbrev",
                "--no-ext-diff",
                &base,
                side,
            ]),
            "listing changed files",
        )?
        .stdout;
        // `:<old mode> <new mode> <old id> <new id> <status>\0<path>\0`
        let mut fields = raw.split(|&b| b == 0);
        while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
            let meta = String::from_utf8_lossy(meta);
            let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old, new, _] = parts[..] else {
                bail!("unexpected git diff --raw output: {meta}");
            };
            // A submodule's id names a commit, not text; all zeros is absent.
            let blob = |mode: &str, id: &str| {
                (mode != "160000" && id.bytes().any(|b| b != b'0')).then(|| id.to_owned())
            };
            let old = blob(old_mode, old);
            paths
                .entry(path.to_vec())
                .or_insert_with(|| [old.clone(), old.clone(), old])[slot] = blob(new_mode, new);
        }
    }
    let ids: BTreeSet<&str> = paths.values().flatten().flatten().map(|s| &**s).collect();
    let sizes = blob_sizes(wt, hooks, &ids)?;
    let mut total = 0u64;
    for ids in paths.values() {
        let mut size = [0u64; 3];
        for (n, id) in size.iter_mut().zip(ids) {
            if let Some(id) = id {
                *n = *sizes.get(id).context("git cat-file left out a blob")?;
            }
        }
        let [b, o, t] = size;
        for n in [b, o, t, o.max(t)] {
            total = total.saturating_add(n);
        }
    }
    Ok(total)
}

/// The size of each object in `ids`, with one `git cat-file --batch-check`.
fn blob_sizes(wt: &Path, hooks: &Path, ids: &BTreeSet<&str>) -> Result<HashMap<String, u64>> {
    use std::io::Write;
    let mut child = git_cmd(wt, Some(hooks))
        .args(["cat-file", "--batch-check=%(objectname) %(objectsize)"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running git cat-file")?;
    let mut stdin = child.stdin.take().context("git cat-file's stdin")?;
    // Written from another thread: with thousands of ids both pipes fill up,
    // and writing before reading would deadlock.
    let out = std::thread::scope(|s| {
        s.spawn(move || {
            // A failed write shows up as a missing size.
            let _ = ids.iter().try_for_each(|id| writeln!(stdin, "{id}"));
        });
        child.wait_with_output()
    })
    .context("reading blob sizes")?;
    if !out.status.success() {
        bail!("git cat-file failed");
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| {
            let (id, size) = line.split_once(' ').context("a git cat-file line")?;
            let size = size
                .parse()
                .with_context(|| format!("unexpected git cat-file output: {line}"))?;
            Ok((id.to_owned(), size))
        })
        .collect()
}

/// Serializes `git worktree add` and `git worktree remove` across the
/// threads of a `--jobs N` run. Both commands walk every entry of
/// `.git/worktrees/`; one that another thread is creating or deleting at
/// that moment makes them fail ("failed to read .git/worktrees/wt-86/
/// commondir", "Invalid path .git/worktrees/wt-0"), which skipped merges in
/// the public benchmark. Only these two short commands take the lock; the
/// merges themselves still run in parallel.
static WORKTREE_LOCK: Mutex<()> = Mutex::new(());

fn worktree_lock() -> MutexGuard<'static, ()> {
    // A panic while holding it leaves nothing half-done on our side.
    WORKTREE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A detached temp worktree, removed (with its admin dir) on drop.
struct TempWorktree {
    repo: PathBuf,
    path: PathBuf,
    hooks: PathBuf,
    admin: Option<PathBuf>,
}

impl Drop for TempWorktree {
    fn drop(&mut self) {
        let _lock = worktree_lock();
        let removed = git_cmd(&self.repo, Some(&self.hooks))
            .args(["worktree", "remove", "--force", "--force"])
            .arg(&self.path)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !removed {
            // Best effort by hand, so `git worktree list` is left as we found it.
            let _ = std::fs::remove_dir_all(&self.path);
            if let Some(admin) = &self.admin {
                let _ = std::fs::remove_dir_all(admin);
            }
        }
    }
}

/// Which of a replay's two merges just ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// Plain git (git's own text merge for every file).
    Git,
    /// Yonk as the merge driver for its files.
    Yonk,
}

/// A replay's temp worktree right after one of its two merges, before it is
/// reset: index stages, conflict markers and merged files are all still
/// there, so a report (`--why`, ...) can read the merge's outcome instead of
/// running the merge again. Inspectors must only read: the replay compares
/// the index with the human resolution afterwards.
pub struct MergeView<'a> {
    pub run: Run,
    pub merge: &'a MergeCommit,
    /// The temp worktree the merge ran in.
    pub worktree: &'a Path,
    /// Files this run left conflicted, sorted.
    pub conflicted: &'a [String],
    /// Files plain git left conflicted, sorted (equal to `conflicted` for
    /// [`Run::Git`]).
    pub git_conflicted: &'a [String],
    /// What the merge wrote on stderr (the Yonk driver's notes, such as a
    /// cross-file conflict link; see [`super::crossfile`]), lossily decoded.
    pub stderr: &'a str,
    hooks: &'a Path,
    /// The run's `-c` options (the Yonk run's driver and attributes file).
    config: &'a [String],
    /// The tree the run read attributes from (`GIT_ATTR_SOURCE`), if any.
    attr_source: Option<&'a str>,
}

impl MergeView<'_> {
    /// A `git` command in the temp worktree, isolated like the replay's own.
    pub fn git(&self) -> Command {
        git_cmd(self.worktree, Some(self.hooks))
    }

    /// Run `git args` in the temp worktree; its stdout, or an error unless
    /// it exits 0.
    pub fn git_stdout(&self, args: &[&str], what: &str) -> Result<Vec<u8>> {
        Ok(run_ok(self.git().args(args), what)?.stdout)
    }

    /// A `git` command that resolves attributes the way this run's merge
    /// did: its `-c` options and attribute tree.
    pub fn run_attr_git(&self) -> Command {
        let mut c = self.git();
        for cfg in self.config {
            c.arg("-c").arg(cfg);
        }
        if let Some(tree) = self.attr_source {
            c.env("GIT_ATTR_SOURCE", tree);
        }
        c
    }

    /// A `git` command that resolves attributes from the first parent's own
    /// `.gitattributes` files alone (no Yonk lines), as plain git's merge
    /// read them. `None` on git older than 2.42 (no `GIT_ATTR_SOURCE`),
    /// where the replay already skips merges whose in-tree attributes Yonk
    /// would override.
    pub fn in_tree_attr_git(&self) -> Option<Command> {
        self.attr_source?;
        let mut c = self.git();
        c.env("GIT_ATTR_SOURCE", &self.merge.parent1);
        Some(c)
    }
}

/// Whether the replay routes `path` to Yonk (matches a line of
/// [`yonk_attr_text`]): every other file is merged by git's text merge in
/// both runs. Language lines are `*.ext` suffixes; structured-file lines are
/// bare file names or `*.csproj`-style suffix globs, and changelog lines name prefixes (`CHANGELOG*`), which
/// git matches against the last path component at any depth
/// (case-sensitively, like git without `core.ignoreCase`); the directory
/// lines (`**/requirements/*.txt`, `**/.github/workflows/*.yml`) also look
/// at the parent directories.
///
/// Yonk's lines only: a repo's kept driver line or a deeper
/// `.gitattributes` can still keep a matching file from Yonk. `bench --why`
/// therefore asks git for the attribute the Yonk run resolved
/// ([`MergeView::run_attr_git`]) and uses this only when git can't tell.
pub fn routed_to_yonk(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    yonk_core::Language::all()
        .flat_map(|lang| lang.extensions().iter())
        .any(|ext| name.strip_suffix(ext).is_some_and(|s| s.ends_with('.')))
        || yonk_core::Language::all()
            .flat_map(|lang| lang.filenames().iter())
            .any(|entry| pack_file_name_routed(entry, name))
        || attr_patterns().any(|p| {
            if let Some(prefix) = p.strip_suffix('*') {
                name.starts_with(prefix)
            } else if let Some(suffix) = p.strip_prefix('*') {
                name.len() > suffix.len() && name.ends_with(suffix)
            } else if let Some((prefix, suffix)) = p.split_once('*') {
                // `compose.*.yml`: git's `*` also matches nothing.
                name.len() >= prefix.len() + suffix.len()
                    && name.starts_with(prefix)
                    && name.ends_with(suffix)
            } else {
                *p == name
            }
        })
        || yonk_core::structured::ATTR_PATH_PATTERNS
            .iter()
            .any(|p| path_pattern_routed(p, path))
}

/// `<pattern> merge=yonk` for each pack file name that can be written as a
/// plain attributes pattern (see [`name_pattern`]); others are skipped.
pub(crate) fn name_lines<'a>(
    names: impl Iterator<Item = &'a str> + 'a,
) -> impl Iterator<Item = String> + 'a {
    names.filter_map(|name| Some(format!("{} merge=yonk", name_pattern(name)?)))
}

/// The `.gitattributes` pattern `yonk setup` writes for a pack `filenames()`
/// entry, matching that file name in any directory: no slash, so git matches
/// it at any depth. An entry's single `*` stays a glob (`Dockerfile.*`, as the pack means it);
/// the other glob characters (`? [ \`) and a leading `#` or `!` are escaped
/// by a backslash. `None` for an entry a plain pattern cannot hold (empty, a
/// slash, whitespace, a quote) or that never matches a file (more than one
/// `*`): such a file just keeps git's line merge.
pub(crate) fn name_pattern(name: &str) -> Option<String> {
    if name.is_empty()
        || name.matches('*').count() > 1
        || name
            .chars()
            .any(|c| c == '/' || c == '"' || c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let mut pat = String::with_capacity(name.len() + 2);
    for (i, c) in name.chars().enumerate() {
        if matches!(c, '?' | '[' | '\\') || (i == 0 && matches!(c, '#' | '!')) {
            pat.push('\\');
        }
        pat.push(c);
    }
    Some(pat)
}

/// Whether git routes the file name `name` by the line `yonk setup` writes
/// for the pack `filenames()` entry `entry` (see
/// [`name_pattern`]): the exact name, or for an entry with one
/// `*`, any name with its prefix and suffix (git's `*` also matches nothing).
pub(crate) fn pack_file_name_routed(entry: &str, name: &str) -> bool {
    if name_pattern(entry).is_none() {
        return false;
    }
    match entry.split_once('*') {
        Some((prefix, suffix)) => {
            name.len() >= prefix.len() + suffix.len()
                && name.starts_with(prefix)
                && name.ends_with(suffix)
        }
        None => entry == name,
    }
}

/// Replay one merge: plain git first, then Yonk, in one temp worktree.
pub fn replay_merge(
    repo: &Path,
    scratch: &Scratch,
    yonk_bin: &Path,
    m: &MergeCommit,
    index: usize,
) -> Result<MergeRecord> {
    replay_merge_inspect(repo, scratch, yonk_bin, m, index, &mut |_| {})
}

/// [`replay_merge`], calling `inspect` right after each of the two merges
/// (plain git, then Yonk) with a read-only [`MergeView`] of the worktree.
pub fn replay_merge_inspect(
    repo: &Path,
    scratch: &Scratch,
    yonk_bin: &Path,
    m: &MergeCommit,
    index: usize,
    inspect: &mut dyn FnMut(&MergeView<'_>),
) -> Result<MergeRecord> {
    let mut wt = TempWorktree {
        repo: repo.to_path_buf(),
        // Unique across runs too: git names the admin dir after the basename.
        path: scratch.root.join(format!("wt-{}-{index}", scratch.tag)),
        hooks: scratch.hooks.clone(),
        admin: None,
    };
    let mut add = git_cmd(repo, Some(&scratch.hooks));
    add.args(["worktree", "add", "--detach", "--quiet"])
        .arg(&wt.path)
        .arg(&m.parent1);
    let added = {
        let _lock = worktree_lock();
        run_ok(&mut add, "creating a temp worktree")
    };
    // Lock released before `wt`'s drop (which takes it again) can run.
    added?;
    let admin = run_ok(
        git_cmd(&wt.path, Some(&scratch.hooks)).args(["rev-parse", "--absolute-git-dir"]),
        "locating the temp worktree's git dir",
    )?;
    wt.admin = Some(PathBuf::from(
        String::from_utf8_lossy(&admin.stdout).trim_end(),
    ));

    // 1. Plain git, then 2. Yonk as the merge driver, for this worktree's
    // commands only.
    let bin = yonk_bin
        .to_str()
        .context("the yonk binary's path is not valid UTF-8")?;
    let attrs = scratch
        .attributes
        .to_str()
        .context("the temp dir's path is not valid UTF-8")?;
    let yonk = [
        "merge.yonk.name=Yonk semantic merge (bench)".to_owned(),
        format!(
            "merge.yonk.driver={}",
            yonk_run_driver_line(bin)
                .unwrap_or_else(|| format!("{} merge --marker-size %L %O %A %B %P", sh_quote(bin)))
        ),
        format!("core.attributesFile={attrs}"),
    ];
    let rejections = scratch.root.join(format!("rejected-{index}"));
    let retry_index = scratch.root.join(format!("retry-index-{index}"));
    let attr_tree = if scratch.attr_source {
        let index_file = scratch.root.join(format!("attr-index-{index}"));
        let tree = attr_source_tree(&wt.path, &scratch.hooks, &index_file, &m.parent1);
        let _ = std::fs::remove_file(&index_file);
        Some(tree?)
    } else {
        check_without_attr_source(&wt.path, &scratch.hooks, m)?;
        None
    };
    let gate = MergeGate::new(&scratch.gate, &wt.path, &scratch.hooks, m);
    let both = BothRuns {
        wt: &wt.path,
        hooks: &scratch.hooks,
        merge: m,
        gate: &gate,
        yonk: &yonk,
        yonk_attr_source: attr_tree.as_deref(),
        rejections: &rejections,
        retry_index: scratch.attr_source.then_some(retry_index.as_path()),
    };
    let result = both.run_retrying(inspect);
    let _ = std::fs::remove_file(&rejections);
    let _ = std::fs::remove_file(&retry_index);
    let RunsDone {
        git_conflicted,
        git_clean,
        yonk_conflicted,
        validation_rejected,
    } = result?;
    let yonk_clean = clean_entries(&wt.path, &scratch.hooks)?;

    // Of the files Yonk conflicted on and git merged cleanly, the caught
    // breaks: git's result has a broken reference. If the check fails, none
    // is caught, so the file stays counted as a conflict added.
    let added: Vec<String> = yonk_conflicted
        .iter()
        .filter(|f| !git_conflicted.contains(f))
        .cloned()
        .collect();
    let verdicts = if added.is_empty() {
        super::checked::AddedVerdicts::default()
    } else {
        let view = MergeView {
            run: Run::Git,
            merge: m,
            worktree: &wt.path,
            conflicted: &git_conflicted,
            git_conflicted: &git_conflicted,
            stderr: "",
            hooks: &scratch.hooks,
            config: &[],
            attr_source: None,
        };
        let _permit = gate.acquire();
        on_fresh_thread(|| super::checked::classify_added(&view, &git_clean, &added))
            .unwrap_or_default()
    };
    let mut clean_diffs = Vec::new();
    for (path, yonk_oid) in &yonk_clean {
        let Some(git_oid) = git_clean.get(path) else {
            continue;
        };
        if git_oid == yonk_oid {
            continue;
        }
        let human = blob(&wt.path, &scratch.hooks, &format!("{}:{path}", m.commit))?;
        clean_diffs.push(CleanDiff {
            path: path.clone(),
            git_matches_human: human.as_deref() == Some(entry_oid(git_oid)),
            yonk_matches_human: human.as_deref() == Some(entry_oid(yonk_oid)),
        });
    }

    // 3. Compare Yonk's result with the committed resolution, file by file,
    // for every conflict Yonk removed, even if other files of the merge still
    // conflict (stage 0 holds Yonk's result for the files it merged).
    let mut removed_vs_human = Vec::new();
    for f in git_conflicted
        .iter()
        .filter(|f| !yonk_conflicted.contains(f))
    {
        let human = blob(&wt.path, &scratch.hooks, &format!("{}:{f}", m.commit))?;
        let ours = blob(&wt.path, &scratch.hooks, &format!(":0:{f}"))?;
        removed_vs_human.push((f.clone(), human == ours));
    }
    // The whole merge: only when Yonk left nothing conflicted, so every
    // file git conflicted on is in `removed_vs_human`.
    let yonk_matches_human = (!git_conflicted.is_empty() && yonk_conflicted.is_empty())
        .then(|| removed_vs_human.iter().all(|(_, same)| *same));

    drop(wt);
    Ok(MergeRecord {
        commit: m.commit.clone(),
        clean_diffs,
        git_conflicted_files: git_conflicted,
        yonk_conflicted_files: yonk_conflicted,
        yonk_matches_human,
        validation_rejected,
        removed_vs_human,
        caught_break_files: verdicts.caught_breaks,
        refused_clean_files: if external_driver_set() {
            Vec::new()
        } else {
            verdicts.refused_clean
        },
    })
}

/// The two merges of one replay (plain git, then Yonk) in its temp worktree.
struct BothRuns<'a> {
    wt: &'a Path,
    hooks: &'a Path,
    merge: &'a MergeCommit,
    gate: &'a MergeGate<'a>,
    /// `-c` options of the Yonk run.
    yonk: &'a [String],
    /// The tree the Yonk run reads attributes from (see the module docs).
    yonk_attr_source: Option<&'a str>,
    /// Where the Yonk driver logs validation rejections.
    rejections: &'a Path,
    /// A temp index file for building the retry's attribute trees, on git
    /// 2.42+; `None` retries under the empty tree instead (see
    /// [`BothRuns::run_retrying`]).
    retry_index: Option<&'a Path>,
}

/// What the plain-git run and the Yonk run left behind.
#[derive(Debug)]
struct RunsDone {
    git_conflicted: Vec<String>,
    /// Plain git's cleanly merged entries (see [`clean_entries`]).
    git_clean: BTreeMap<String, String>,
    yonk_conflicted: Vec<String>,
    validation_rejected: usize,
}

impl BothRuns<'_> {
    /// [`BothRuns::run`], redone once with content conversion off if it
    /// failed on a worktree that already looked modified (see the module
    /// docs). Either run can hit that: whether git sees a fresh checkout's
    /// unnormalized blob as modified depends on file timestamps. The retry
    /// redoes both runs, so plain git and Yonk always merge under the same
    /// attributes; `inspect` then sees the retried runs again (inspectors
    /// keep the last view of each run per merge).
    ///
    /// The retry's attributes switch off only content conversion
    /// ([`CONVERSIONS_OFF`]): every `merge` line stays (bead yonk-1u56), so
    /// a repo's `merge=union` or custom driver still decides its files in
    /// both runs, and the Yonk run still reads Yonk's lines as `yonk setup`
    /// writes them. Without `retry_index` (git older than 2.42) both runs
    /// fall back to the empty tree, which such git ignores, so the worktree
    /// stays dirty and the merge is an error (skipped), never a result.
    fn run_retrying(&self, inspect: &mut dyn FnMut(&MergeView<'_>)) -> Result<RunsDone> {
        let err = match self.run(None, inspect) {
            Ok(r) => return Ok(r),
            Err(e) => e,
        };
        // A merge git refuses puts HEAD, the index and the worktree's files
        // back (at most with normalized line ends, which still look
        // modified), so a dirty worktree here was dirty before the merge: a
        // checkout artifact, not a property of the merge. Anything else
        // stays an error.
        if !worktree_dirty(self.wt, self.hooks, None)? {
            return Err(err);
        }
        let trees = match self.retry_index {
            Some(index_file) => {
                let rev = &self.merge.parent1;
                let build = |yonk_lines: bool| {
                    let _ = std::fs::remove_file(index_file);
                    let tree = attr_tree(self.wt, self.hooks, index_file, rev, yonk_lines, true);
                    let _ = std::fs::remove_file(index_file);
                    tree
                };
                let git = build(false)?;
                let yonk = build(self.yonk_attr_source.is_some())?;
                RetryTrees { git, yonk }
            }
            None => RetryTrees {
                git: EMPTY_TREE.to_owned(),
                yonk: EMPTY_TREE.to_owned(),
            },
        };
        reset_worktree(self.wt, self.hooks, Some(&trees.git))?;
        if worktree_dirty(self.wt, self.hooks, Some(&trees.git))? {
            return Err(err.context(
                "the fresh temp worktree looks modified even with in-tree content conversion off (git older than 2.42, or a filter?)",
            ));
        }
        self.run(Some(&trees), inspect)
    }

    /// Plain git, then (after a reset) Yonk, calling `inspect` after each.
    /// The worktree is left with Yonk's merge in it. With `retry`, each run
    /// reads attributes from its retry tree.
    fn run(
        &self,
        retry: Option<&RetryTrees>,
        inspect: &mut dyn FnMut(&MergeView<'_>),
    ) -> Result<RunsDone> {
        let (wt, hooks, m) = (self.wt, self.hooks, self.merge);
        let git_source = retry.map(|t| t.git.as_str());
        let plain = [format!("merge.yonk.driver={PLAIN_GIT_DRIVER}")];
        let (git_conflicted, git_stderr) =
            merge_in(wt, hooks, &plain, git_source, &m.parent2, None)?;
        let git_clean = clean_entries(wt, hooks)?;
        inspect(&MergeView {
            run: Run::Git,
            merge: m,
            worktree: wt,
            conflicted: &git_conflicted,
            git_conflicted: &git_conflicted,
            stderr: &git_stderr,
            hooks,
            config: &plain,
            attr_source: git_source,
        });
        reset_worktree(wt, hooks, git_source)?;

        // A rejections file from a failed first attempt must not count.
        let _ = std::fs::remove_file(self.rejections);
        let yonk_source = retry.map(|t| t.yonk.as_str()).or(self.yonk_attr_source);
        let (yonk_conflicted, yonk_stderr) = merge_in(
            wt,
            hooks,
            self.yonk,
            yonk_source,
            &m.parent2,
            Some(self.rejections),
        )?;
        // Missing file: nothing was rejected.
        let validation_rejected = std::fs::read_to_string(self.rejections)
            .map(|t| t.lines().count())
            .unwrap_or(0);
        // The checks load every changed file, but only when Yonk removed a
        // conflict (`Checked::inspect`). Freed at the end of this function,
        // before the caller's own permit.
        let _permit = git_conflicted
            .iter()
            .any(|f| !yonk_conflicted.contains(f))
            .then(|| self.gate.acquire());
        inspect(&MergeView {
            run: Run::Yonk,
            merge: m,
            worktree: wt,
            conflicted: &yonk_conflicted,
            git_conflicted: &git_conflicted,
            stderr: &yonk_stderr,
            hooks,
            config: self.yonk,
            attr_source: yonk_source,
        });
        Ok(RunsDone {
            git_conflicted,
            git_clean,
            yonk_conflicted,
            validation_rejected,
        })
    }
}

/// The attribute trees of [`BothRuns::run_retrying`]'s retry, one per run.
struct RetryTrees {
    git: String,
    yonk: String,
}

/// Whether the worktree differs from the index (tracked files only).
fn worktree_dirty(wt: &Path, hooks: &Path, attr_source: Option<&str>) -> Result<bool> {
    let out = wt_git(wt, hooks, attr_source)
        .args(["diff", "--quiet", "--no-ext-diff", "--no-textconv"])
        .output()
        .context("running git diff")?;
    match out.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => bail!(
            "checking the temp worktree: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// Throw away a merge: back to HEAD, untracked files removed.
fn reset_worktree(wt: &Path, hooks: &Path, attr_source: Option<&str>) -> Result<()> {
    run_ok(
        wt_git(wt, hooks, attr_source).args(["reset", "--hard", "--quiet"]),
        "resetting the temp worktree",
    )?;
    run_ok(
        wt_git(wt, hooks, attr_source).args(["clean", "-fdxq"]),
        "cleaning the temp worktree",
    )?;
    Ok(())
}

/// [`git_cmd`] for the temp worktree, reading attributes from
/// `attr_source` (a tree) instead of the worktree if given.
fn wt_git(wt: &Path, hooks: &Path, attr_source: Option<&str>) -> Command {
    let mut c = git_cmd(wt, Some(hooks));
    if let Some(tree) = attr_source {
        c.env("GIT_ATTR_SOURCE", tree);
    }
    c
}

/// Merge `theirs` into the worktree's HEAD without committing; return the
/// sorted conflicted paths. A failed merge with no conflicted path is an
/// error, never a clean result. Success is decided by git's exit status
/// alone: stderr warnings (CRLF notices and the like) are not failures. `attr_source` is a tree git reads
/// attributes from instead of the worktree. `rejections`: where the Yonk
/// driver logs validation rejections ([`REJECTIONS_ENV`]).
fn merge_in(
    wt: &Path,
    hooks: &Path,
    config: &[String],
    attr_source: Option<&str>,
    theirs: &str,
    rejections: Option<&Path>,
) -> Result<(Vec<String>, String)> {
    let mut cmd = git_cmd(wt, Some(hooks));
    for c in config {
        cmd.arg("-c").arg(c);
    }
    if let Some(tree) = attr_source {
        cmd.env("GIT_ATTR_SOURCE", tree);
    }
    match rejections {
        Some(path) => cmd.env(REJECTIONS_ENV, path),
        None => cmd.env_remove(REJECTIONS_ENV),
    };
    let out = cmd
        .args([
            "merge",
            "--no-commit",
            "--no-ff",
            "--no-verify",
            "--no-verify-signatures",
            "--quiet",
            theirs,
        ])
        .env("YONK_STATS", "0")
        .output()
        .context("running git merge")?;
    let unmerged = run_ok(
        git_cmd(wt, Some(hooks)).args(["ls-files", "--unmerged", "-z"]),
        "listing conflicted files",
    )?;
    let files: BTreeSet<String> = unmerged
        .stdout
        .split(|&b| b == 0)
        .filter_map(|entry| {
            let tab = entry.iter().position(|&b| b == b'\t')?;
            Some(String::from_utf8_lossy(&entry[tab + 1..]).into_owned())
        })
        .collect();
    if !out.status.success() && files.is_empty() {
        bail!(
            "git merge failed without conflicts: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    Ok((files.into_iter().collect(), stderr))
}

/// Cleanly merged index entries (stage 0) after a merge: path to blob id
/// (mode included, so a mode-only difference counts too).
fn clean_entries(wt: &Path, hooks: &Path) -> Result<BTreeMap<String, String>> {
    let out = run_ok(
        git_cmd(wt, Some(hooks)).args(["ls-files", "--stage", "-z"]),
        "listing merged files",
    )?;
    Ok(parse_clean_entries(&out.stdout))
}

/// Parse `git ls-files --stage -z` (`<mode> <oid> <stage>\t<path>\0`),
/// keeping stage-0 entries as path -> "<mode> <oid>".
fn parse_clean_entries(stdout: &[u8]) -> BTreeMap<String, String> {
    stdout
        .split(|&b| b == 0)
        .filter_map(|entry| {
            let tab = entry.iter().position(|&b| b == b'\t')?;
            let meta = std::str::from_utf8(&entry[..tab]).ok()?;
            let (mode_oid, stage) = meta.rsplit_once(' ')?;
            (stage == "0").then(|| {
                (
                    String::from_utf8_lossy(&entry[tab + 1..]).into_owned(),
                    mode_oid.to_owned(),
                )
            })
        })
        .collect()
}

/// The blob id of a [`clean_entries`] value (`"<mode> <oid>"`).
fn entry_oid(entry: &str) -> &str {
    entry.rsplit(' ').next().unwrap_or(entry)
}

/// Whether the `git` on PATH supports `--attr-source` / `GIT_ATTR_SOURCE`
/// (git 2.42+). Older git rejects the option before running anything; the
/// tree-ish is only resolved when attributes are read, so `version` is safe.
pub fn git_supports_attr_source() -> bool {
    Command::new("git")
        .args(["--attr-source=HEAD", "version"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Root `.gitattributes` text with Yonk's lines appended, so they win over
/// any earlier line of the file for the same paths, then the repo's own
/// driver lines repeated (see [`super::attrs`]): exactly what `yonk setup`
/// writes into its block.
fn with_yonk_lines(orig: &[u8]) -> Vec<u8> {
    let lines = super::attrs::yonk_lines_for(&String::from_utf8_lossy(orig));
    let mut out = Vec::with_capacity(orig.len() + lines.len() + 64);
    out.extend_from_slice(orig);
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    out.extend_from_slice(b"# yonk bench: Yonk's lines, as `yonk setup` writes them\n");
    out.extend_from_slice(lines.as_bytes());
    out
}

/// A tree holding only `rev`'s `.gitattributes` files, for
/// `GIT_ATTR_SOURCE`, resolving attributes as a repo after `yonk setup`
/// does: the root file gets Yonk's lines appended ([`with_yonk_lines`]; a
/// root file is made if `rev` has none), the deeper files stay as they are
/// (git gives a deeper file precedence, so their `merge` lines win over Yonk
/// here as they do after `yonk setup`). Built through a temp index at
/// `index_file`.
fn attr_source_tree(wt: &Path, hooks: &Path, index_file: &Path, rev: &str) -> Result<String> {
    attr_tree(wt, hooks, index_file, rev, true, false)
}

/// The line [`attr_tree`] appends to every `.gitattributes` file to switch
/// off the attributes that convert content between blob and worktree (EOL
/// normalization, filters, `ident`, encodings), and only those: a later
/// matching line wins in its file, and the deepest file wins over the root,
/// so every path ends up with these unspecified, as under the empty tree,
/// while `merge` keeps what the repo's (and Yonk's) lines say.
const CONVERSIONS_OFF: &str = "* !text !eol !crlf !ident !filter !working-tree-encoding
";

/// A tree holding only `rev`'s `.gitattributes` files (regular files only),
/// for `GIT_ATTR_SOURCE`. With `yonk_lines`, the root file gets Yonk's lines
/// appended as [`attr_source_tree`] documents. With `conversions_off`, every
/// file, the root one included (made if missing), ends with
/// [`CONVERSIONS_OFF`]: the CRLF retry's tree (see the module docs). Built
/// through a temp index at `index_file`.
fn attr_tree(
    wt: &Path,
    hooks: &Path,
    index_file: &Path,
    rev: &str,
    yonk_lines: bool,
    conversions_off: bool,
) -> Result<String> {
    let ls = run_ok(
        git_cmd(wt, Some(hooks)).args(["ls-tree", "-r", "-z", "--full-tree", rev]),
        "listing the merge's .gitattributes files",
    )?;
    let read = |oid: &str| -> Result<Vec<u8>> {
        Ok(run_ok(
            git_cmd(wt, Some(hooks)).args(["cat-file", "blob", oid]),
            "reading a .gitattributes file",
        )?
        .stdout)
    };
    let mut index_info: Vec<u8> = Vec::new();
    let mut root_orig: Option<Vec<u8>> = None;
    for entry in ls.stdout.split(|&b| b == 0) {
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let path = &entry[tab + 1..];
        if path.rsplit(|&b| b == b'/').next() != Some(b".gitattributes".as_slice()) {
            continue;
        }
        let meta = String::from_utf8_lossy(&entry[..tab]);
        let mut it = meta.split(' ');
        let (mode, kind, oid) = match (it.next(), it.next(), it.next()) {
            (Some(m), Some(k), Some(o)) => (m, k, o),
            _ => bail!("unexpected git ls-tree output: {meta}"),
        };
        // A submodule named .gitattributes holds no attributes, and git
        // ignores a symlinked .gitattributes in the worktree, so only
        // regular files contribute lines.
        if kind != "blob" || !(mode == "100644" || mode == "100755") {
            continue;
        }
        if path == b".gitattributes" {
            root_orig = Some(read(oid)?);
        } else if conversions_off {
            let blob = write_blob(wt, hooks, &with_conversions_off(read(oid)?))?;
            push_index_info(&mut index_info, &blob, path);
        } else {
            push_index_info(&mut index_info, oid, path);
        }
    }
    if root_orig.is_some() || yonk_lines || conversions_off {
        let mut root = root_orig.unwrap_or_default();
        if yonk_lines {
            root = with_yonk_lines(&root);
        }
        if conversions_off {
            root = with_conversions_off(root);
        }
        let blob = write_blob(wt, hooks, &root)?;
        push_index_info(&mut index_info, &blob, b".gitattributes");
    }
    let mut update = git_cmd(wt, Some(hooks));
    update
        .args(["update-index", "-z", "--index-info"])
        .env("GIT_INDEX_FILE", index_file);
    run_stdin(&mut update, &index_info, "building the attributes tree")?;
    let mut write = git_cmd(wt, Some(hooks));
    write.arg("write-tree").env("GIT_INDEX_FILE", index_file);
    let out = run_ok(&mut write, "writing the attributes tree")?;
    let tree = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if tree.is_empty() {
        bail!("writing the attributes tree: git printed no tree id");
    }
    Ok(tree)
}

/// `text` (an attributes file) ending with [`CONVERSIONS_OFF`].
fn with_conversions_off(mut text: Vec<u8>) -> Vec<u8> {
    if !text.is_empty() && !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    text.extend_from_slice(CONVERSIONS_OFF.as_bytes());
    text
}

/// On git older than 2.42 (no `GIT_ATTR_SOURCE`), the Yonk run gets Yonk's
/// lines from the temp attributes file only, which every in-tree line
/// outranks. Fails (the merge is skipped) when the root `.gitattributes` of
/// `m.parent1` would then keep Yonk out of a file both sides changed that
/// `yonk setup` routes to Yonk, so old git never counts such a merge
/// differently from git 2.42+.
fn check_without_attr_source(wt: &Path, hooks: &Path, m: &MergeCommit) -> Result<()> {
    let ls = run_ok(
        git_cmd(wt, Some(hooks)).args(["ls-tree", "-z", &m.parent1, "--", ".gitattributes"]),
        "reading the root .gitattributes",
    )?;
    let Some(meta) = ls.stdout.split(|&b| b == 0).find_map(|e| {
        e.iter()
            .position(|&b| b == b'\t')
            .map(|t| String::from_utf8_lossy(&e[..t]).into_owned())
    }) else {
        return Ok(());
    };
    let mut it = meta.split(' ');
    let (Some(mode), Some("blob"), Some(oid)) = (it.next(), it.next(), it.next()) else {
        return Ok(());
    };
    if mode != "100644" && mode != "100755" {
        return Ok(());
    }
    let text = run_ok(
        git_cmd(wt, Some(hooks)).args(["cat-file", "blob", oid]),
        "reading the root .gitattributes",
    )?
    .stdout;
    let attrs = super::attrs::MergeAttrs::parse(&String::from_utf8_lossy(&text));
    let base = run_ok(
        git_cmd(wt, Some(hooks)).args(["merge-base", &m.parent1, &m.parent2]),
        "finding the merge base",
    )?;
    let base = String::from_utf8_lossy(&base.stdout).trim().to_owned();
    if base.is_empty() {
        return Ok(()); // no merge base: git finds none either and refuses
    }
    let changed = |side: &str| -> Result<BTreeSet<String>> {
        let out = run_ok(
            git_cmd(wt, Some(hooks)).args([
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                &base,
                side,
            ]),
            "listing changed files",
        )?;
        Ok(out
            .stdout
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect())
    };
    let ours = changed(&m.parent1)?;
    let theirs = changed(&m.parent2)?;
    if let Some(path) =
        attrs.differs_without_attr_source(ours.intersection(&theirs).map(String::as_str))
    {
        bail!(
            "the repo's root .gitattributes keeps Yonk out of {path}, which `yonk setup` routes to Yonk; \
             replaying this merge as `yonk setup` resolves attributes needs git 2.42+ (--attr-source)"
        );
    }
    Ok(())
}

fn push_index_info(buf: &mut Vec<u8>, blob: &str, path: &[u8]) {
    buf.extend_from_slice(b"100644 ");
    buf.extend_from_slice(blob.as_bytes());
    buf.push(b'\t');
    buf.extend_from_slice(path);
    buf.push(0);
}

/// Store `data` as a blob in the repo's object store; return its id.
fn write_blob(wt: &Path, hooks: &Path, data: &[u8]) -> Result<String> {
    let mut cmd = git_cmd(wt, Some(hooks));
    cmd.args(["hash-object", "-w", "--no-filters", "--stdin"]);
    let out = run_stdin(&mut cmd, data, "writing an attributes blob")?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if id.is_empty() {
        bail!("writing an attributes blob: git printed no object id");
    }
    Ok(id)
}

/// Run `cmd` with `input` on stdin; fail unless it exits 0.
fn run_stdin(cmd: &mut Command, input: &[u8], what: &str) -> Result<Output> {
    use std::io::Write;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{what}: running git"))?;
    let mut stdin = child.stdin.take().context("git's stdin")?;
    // Inputs are small (attribute files, one index line per file), and the
    // commands print little, so writing before reading can't deadlock.
    let written = stdin.write_all(input);
    drop(stdin);
    let out = child
        .wait_with_output()
        .with_context(|| format!("{what}: waiting for git"))?;
    if !out.status.success() {
        bail!("{what}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    written.with_context(|| format!("{what}: writing to git"))?;
    Ok(out)
}

/// The blob id at `rev` (`<commit>:<path>` or `:0:<path>`), or `None` if absent.
fn blob(wt: &Path, hooks: &Path, rev: &str) -> Result<Option<String>> {
    let out = git_cmd(wt, Some(hooks))
        .args(["rev-parse", "--verify", "--quiet", rev])
        .output()
        .context("running git rev-parse")?;
    Ok(out
        .status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()))
}

/// A `git` command in `dir` that can't write to the user's repo behind our
/// back: no hooks, rerere, auto-gc or maintenance; inherited `GIT_DIR` and
/// friends dropped so `dir` decides the repo.
pub(super) fn git_cmd(dir: &Path, hooks: Option<&Path>) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir);
    if let Some(h) = hooks {
        let mut v = std::ffi::OsString::from("core.hooksPath=");
        v.push(h);
        c.arg("-c").arg(v);
    }
    for cfg in [
        "rerere.enabled=false",
        "gc.auto=0",
        "maintenance.auto=false",
        "core.fsmonitor=false",
        "advice.detachedHead=false",
        // Replays never create commits anyone keeps, but git still wants an
        // identity for merges; don't fail on machines (CI runners) without one.
        // GIT_AUTHOR_*/GIT_COMMITTER_* in the environment still take precedence.
        "user.name=yonk bench",
        "user.email=bench@yonk.invalid",
    ] {
        c.arg("-c").arg(cfg);
    }
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ATTR_SOURCE",
    ] {
        c.env_remove(var);
    }
    c.env("GIT_TERMINAL_PROMPT", "0");
    c
}

fn run_ok(cmd: &mut Command, what: &str) -> Result<Output> {
    let out = cmd
        .output()
        .with_context(|| format!("{what}: running git"))?;
    if !out.status.success() {
        bail!("{what}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out)
}

/// Quote `s` for the POSIX shell git runs merge drivers with.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_roots_are_unique_across_threads() {
        // Many Scratch dirs created at once from several threads must all
        // succeed with distinct roots (pid + subsec nanos alone collided).
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    (0..16)
                        .map(|_| Scratch::new().expect("creating a scratch dir"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let scratches: Vec<Scratch> = handles
            .into_iter()
            .flat_map(|h| h.join().expect("scratch thread panicked"))
            .collect();
        let roots: BTreeSet<&Path> = scratches.iter().map(|s| s.root.as_path()).collect();
        let tags: BTreeSet<&str> = scratches.iter().map(|s| s.tag.as_str()).collect();
        assert_eq!(roots.len(), 8 * 16);
        assert_eq!(tags.len(), 8 * 16);
        assert!(scratches.iter().all(|s| s.root.is_dir()));
    }

    #[test]
    fn a_fresh_thread_returns_the_value_and_passes_panics_on() {
        let here = std::thread::current().id();
        let id = on_fresh_thread(|| std::thread::current().id());
        assert_ne!(id, here);
        let r = std::panic::catch_unwind(|| on_fresh_thread(|| panic!("step panic")));
        let payload = r.unwrap_err();
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"step panic"));
    }

    /// Run `weights` through a gate, one thread each; its stats.
    fn crowd(budget: u64, weights: &[u64]) -> GateStats {
        let gate = ByteGate::new(budget);
        std::thread::scope(|s| {
            for &w in weights {
                let gate = &gate;
                s.spawn(move || {
                    let _permit = gate.acquire(w);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                });
            }
        });
        let st = gate.lock();
        assert_eq!((st.held, st.running), (0, 0));
        st.stats
    }

    #[test]
    fn gate_never_holds_more_than_its_budget() {
        let weights: Vec<u64> = (0..64).map(|i| i % 10 + 1).collect();
        let stats = crowd(25, &weights);
        assert!(stats.peak <= 25, "{stats:?}");
        assert_eq!(stats.widest, 10);
    }

    #[test]
    fn gate_runs_an_oversized_weight_alone() {
        let stats = crowd(10, &[50, 50, 50, 50]);
        assert_eq!((stats.peak, stats.max_running), (50, 1));
        // Beside small ones too, and with sums past `u64`.
        assert_eq!(crowd(10, &[1, 2, 50, 3, 4]).peak, 50);
        let huge = crowd(u64::MAX, &[u64::MAX, u64::MAX, 1]);
        assert_eq!(huge.peak, u128::from(u64::MAX));
    }

    #[test]
    fn a_panic_gives_its_permit_back() {
        let gate = ByteGate::new(10);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _permit = gate.acquire(10);
            panic!("job panic");
        }));
        assert!(r.is_err());
        let _permit = gate.acquire(10); // hangs if it was kept
        assert_eq!(gate.stats().max_running, 1);
    }

    fn rec(git: &[&str], yonk: &[&str], human: Option<bool>) -> MergeRecord {
        MergeRecord {
            commit: "c".into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: git.iter().map(|s| s.to_string()).collect(),
            yonk_conflicted_files: yonk.iter().map(|s| s.to_string()).collect(),
            yonk_matches_human: human,
            validation_rejected: 0,
            removed_vs_human: Vec::new(),
            caught_break_files: Vec::new(),
            refused_clean_files: Vec::new(),
        }
    }

    #[test]
    fn summary_totals() {
        let mut rejected = rec(&[], &[], None);
        rejected.validation_rejected = 2;
        let records = [
            rejected,
            rec(&["a.py", "b.py"], &[], Some(true)),
            rec(&["c.go"], &["c.go"], None),
            rec(&[], &[], None),
            rec(&["d.ts"], &[], Some(false)),
            rec(&["e.py"], &["e.py", "f.go"], None),
        ];
        let s = BenchSummary::from_records(&records, 2);
        assert_eq!(
            s,
            BenchSummary {
                merges: 6,
                skipped: 2,
                clean_diffs: 0,
                clean_diffs_git_matches_human: 0,
                clean_diffs_yonk_matches_human: 0,
                git_conflicted_merges: 4,
                yonk_conflicted_merges: 2,
                git_conflicts: 5,
                yonk_conflicts: 3,
                conflicts_removed: 3,
                conflicts_added: 1,
                caught_breaks: 0,
                clean_merges_refused: 0,
                matches_human: 1,
                differs_from_human: 1,
                validation_rejected: 2,
                removed_match_human: 0,
                removed_differ_human: 0,
            }
        );
        let line = s.one_line();
        assert!(
            line.starts_with("Yonk would have removed 3 of 5 merge conflicts"),
            "{line}"
        );
        assert!(line.contains("; 1 conflicts added"), "{line}");
        assert!(line.contains("2 skipped"), "{line}");
        assert!(
            line.contains("2 file merges rejected by validation"),
            "{line}"
        );
    }

    /// A temp dir removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let p = std::env::temp_dir().join(format!(
                "yonk-replay-test-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = git_cmd(dir, None)
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(["-c", "init.defaultBranch=main"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// The numpy case in small: `a.txt` was committed with CRLF line endings
    /// before `.gitattributes` said `* text eol=lf`, so its blob is not
    /// normalized. Main then changes `b.txt`, a side branch rewrites `a.txt`
    /// (normalized, LF), and main merges the side branch. Returns the merge.
    fn crlf_repo(dir: &Path) -> MergeCommit {
        crlf_repo_with(dir, "", false)
    }

    /// [`crlf_repo`] with `more_attrs` appended to the root `.gitattributes`;
    /// with `changelog`, `CHANGES.md` also gets a different line appended
    /// on each side (git's text merge conflicts, `merge=union` doesn't).
    fn crlf_repo_with(dir: &Path, more_attrs: &str, changelog: bool) -> MergeCommit {
        git(dir, &["init", "--quiet"]);
        std::fs::write(dir.join("a.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
        std::fs::write(dir.join("b.txt"), "x\n").unwrap();
        if changelog {
            std::fs::write(dir.join("CHANGES.md"), "# Changes\n").unwrap();
        }
        git(dir, &["add", "."]);
        git(dir, &["commit", "--quiet", "-m", "crlf"]);
        let attrs = format!("* text eol=lf\n{more_attrs}");
        std::fs::write(dir.join(".gitattributes"), attrs).unwrap();
        git(dir, &["add", ".gitattributes"]);
        git(dir, &["commit", "--quiet", "-m", "attributes"]);
        git(dir, &["checkout", "--quiet", "-b", "side"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\nTHREE\n").unwrap();
        if changelog {
            std::fs::write(dir.join("CHANGES.md"), "# Changes\n- side\n").unwrap();
        }
        // Named files only: `git add .` could renormalize the CRLF blob.
        git(dir, &["add", "a.txt"]);
        if changelog {
            git(dir, &["add", "CHANGES.md"]);
        }
        git(dir, &["commit", "--quiet", "-m", "side"]);
        git(dir, &["checkout", "--quiet", "main"]);
        std::fs::write(dir.join("b.txt"), "y\n").unwrap();
        if changelog {
            std::fs::write(dir.join("CHANGES.md"), "# Changes\n- main\n").unwrap();
            git(dir, &["add", "CHANGES.md"]);
        }
        git(dir, &["add", "b.txt"]);
        git(dir, &["commit", "--quiet", "-m", "main"]);
        let parent1 = git(dir, &["rev-parse", "HEAD"]);
        let parent2 = git(dir, &["rev-parse", "side"]);
        // Merged with plumbing: a porcelain merge here could itself hit the
        // dirty-checkout refusal this fixture is about.
        let tree = git(dir, &["merge-tree", "--write-tree", &parent1, &parent2]);
        let commit = git(
            dir,
            &[
                "commit-tree",
                &tree,
                "-p",
                &parent1,
                "-p",
                &parent2,
                "-m",
                "merge",
            ],
        );
        git(dir, &["update-ref", "refs/heads/main", &commit]);
        MergeCommit {
            commit,
            parent1,
            parent2,
        }
    }

    /// A temp worktree of `m.parent1` in `scratch`, removed on drop.
    fn crlf_worktree(repo: &Path, scratch: &Scratch, m: &MergeCommit) -> TempWorktree {
        let wt = TempWorktree {
            repo: repo.to_path_buf(),
            path: scratch.root.join("wt"),
            hooks: scratch.hooks.clone(),
            admin: None,
        };
        let wt_path = wt.path.to_str().unwrap().to_owned();
        git(
            repo,
            &[
                "worktree", "add", "--detach", "--quiet", &wt_path, &m.parent1,
            ],
        );
        wt
    }

    /// Make the fresh checkout's CRLF blob look modified, deterministically:
    /// drop the index's stat data for it, which is what git's racy-timestamp
    /// handling does at random.
    fn make_a_txt_look_modified(wt: &Path, hooks: &Path) {
        let blob = git(wt, &["rev-parse", ":a.txt"]);
        let info = format!("100644,{blob},a.txt");
        git(wt, &["update-index", "--cacheinfo", &info]);
        assert!(worktree_dirty(wt, hooks, None).unwrap());
    }

    /// Assert the worktree is clean under `tree`'s attributes; if it is
    /// not, panic with everything needed to explain it. Written for the
    /// flake of bead yonk-vhs9: this check failed once in 45 parallel
    /// stress runs and never again in 200 eight-binary stress runs or in
    /// 550 runs of the test's git sequence alone, so a repeat needs the
    /// full state. `what` names the
    /// check and carries the refused merge's error (git's stderr says why
    /// it thought the worktree was dirty). Every diagnostic command runs
    /// under `tree` and prints whatever comes back, so it cannot fail first
    /// and hide the message: `git status`, `git diff --stat` and the index
    /// entries with their cached stat data, whether a merge is still in
    /// progress (`git rev-parse` on `MERGE_HEAD`, which finds the linked
    /// worktree's git dir where a path lookup would not), and the raw bytes
    /// of `a.txt`, the file whose racy checkout the fixture is about.
    fn assert_clean_under(wt: &Path, hooks: &Path, tree: &str, what: &str) {
        if !worktree_dirty(wt, hooks, Some(tree)).unwrap() {
            return;
        }
        let dump = |args: &[&str]| {
            let run = wt_git(wt, hooks, Some(tree)).args(args).output();
            match run {
                Ok(out) => format!(
                    "$ git {} (exit {:?})\nstdout:\n{}stderr:\n{}",
                    args.join(" "),
                    out.status.code(),
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                ),
                Err(e) => format!("$ git {}: did not run: {e}", args.join(" ")),
            }
        };
        let a_txt = match std::fs::read(wt.join("a.txt")) {
            Ok(bytes) => format!("{bytes:?}"),
            Err(e) => format!("<unreadable: {e}>"),
        };
        panic!(
            "the temp worktree must be clean under {what}, but git says it is modified\n\
             {}\n{}\n{}\n{}\n\
             a.txt: {a_txt}",
            dump(&["status", "--porcelain", "--untracked-files=no"]),
            dump(&["diff", "--stat"]),
            dump(&["ls-files", "-s", "--debug"]),
            dump(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]),
        );
    }

    /// [`assert_clean_under`] on a worktree that really is dirty panics with
    /// the whole state, so a repeat of the bead yonk-vhs9 flake explains
    /// itself: the check's name, the three git dumps (each run under the
    /// empty tree's attributes), `MERGE_HEAD` resolved through git (missing
    /// here, and a diagnostics command that fails must print, not panic),
    /// and `a.txt`'s raw bytes.
    #[test]
    fn crlf_dirty_worktree_dumps_diagnostics() {
        let tmp = TempDir::new("crlf-dump");
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let m = crlf_repo(&repo);
        let scratch = Scratch::new().unwrap();
        let wt = crlf_worktree(&repo, &scratch, &m);
        // Dirty under any attributes: b.txt changed on disk.
        std::fs::write(wt.path.join("b.txt"), "x\nchanged\n").unwrap();
        let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_clean_under(&wt.path, &scratch.hooks, EMPTY_TREE, "the diagnostics test");
        }))
        .expect_err("a dirty worktree must panic");
        let msg = p.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(
            msg.contains("must be clean under the diagnostics test"),
            "{msg}"
        );
        assert!(msg.contains(" M b.txt"), "{msg}");
        assert!(
            msg.contains("$ git status --porcelain --untracked-files=no (exit Some(0))"),
            "{msg}"
        );
        assert!(msg.contains("$ git diff --stat"), "{msg}");
        assert!(
            msg.contains("$ git ls-files -s --debug (exit Some(0))"),
            "{msg}"
        );
        // No merge is in progress: the command fails, and its failure is
        // printed (exit 1), not unwrapped into a panic of its own.
        assert!(
            msg.contains("$ git rev-parse -q --verify MERGE_HEAD (exit Some(1))"),
            "{msg}"
        );
        let bytes = std::fs::read(wt.path.join("a.txt")).unwrap();
        assert!(msg.contains(&format!("a.txt: {bytes:?}")), "{msg}");
    }

    type TrackedState = (String, String, Vec<(String, Vec<u8>)>);

    // Compare the fixture's raw bytes and staged blobs independently of
    // attribute conversion and the index's cached timestamps.
    fn tracked_state(wt: &Path) -> TrackedState {
        let head = git(wt, &["rev-parse", "HEAD"]);
        let index = git(wt, &["ls-files", "-s"]);
        let files = git(wt, &["ls-files"])
            .lines()
            .map(|path| (path.to_owned(), std::fs::read(wt.join(path)).unwrap()))
            .collect();
        (head, index, files)
    }

    /// Assert a refused merge left `wt` in the state `before`, but for the
    /// line ends of `a.txt`, which are git's to choose. Since git 2.38 a
    /// refused `git merge` stashes the local changes, resets, and applies the
    /// stash. The stash holds `a.txt` normalized to LF. Whether applying it
    /// writes that, or is refused and leaves the CRLF blob the reset checked
    /// out, depends on whether the clock reached a new second between the
    /// reset's write of `a.txt` and its write of the index (git compares
    /// whole seconds to tell a racy entry).
    fn assert_refused_merge_kept(wt: &Path, before: &TrackedState) {
        let lf = |state: &TrackedState| {
            let mut state = state.clone();
            for (path, bytes) in &mut state.2 {
                if path == "a.txt" {
                    *bytes = String::from_utf8_lossy(bytes)
                        .replace("\r\n", "\n")
                        .into_bytes();
                }
            }
            state
        };
        assert_eq!(
            lf(&tracked_state(wt)),
            lf(before),
            "refused merge changed tracked state"
        );
        assert_no_merge(wt);
    }

    fn assert_no_merge(wt: &Path) {
        let out = git_cmd(wt, None)
            .args(["rev-parse", "-q", "--verify", "MERGE_HEAD"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
    }

    /// Plain git refuses the CRLF checkout without changing tracked content.
    /// Replay merges cleanly with GIT_ATTR_SOURCE (git 2.42+). Older git
    /// must report the dirty checkout without exposing a merge view.
    #[test]
    fn crlf_blob_under_text_attribute_is_replayed_not_skipped() {
        let tmp = TempDir::new("crlf");
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let m = crlf_repo(&repo);
        let scratch = Scratch::new().unwrap();
        let wt = crlf_worktree(&repo, &scratch, &m);
        make_a_txt_look_modified(&wt.path, &scratch.hooks);

        // The bug: git refuses, with only warnings and no conflicted file.
        let plain = [format!("merge.yonk.driver={PLAIN_GIT_DRIVER}")];
        let before = tracked_state(&wt.path);
        let err = merge_in(&wt.path, &scratch.hooks, &plain, None, &m.parent2, None).unwrap_err();
        assert!(format!("{err:#}").contains("without conflicts"), "{err:#}");
        assert_refused_merge_kept(&wt.path, &before);
        for entry in before.1.lines() {
            assert_eq!(entry.split_whitespace().nth(2), Some("0"), "{entry}");
        }

        let supported = git_supports_attr_source();
        if supported {
            // Match run_retrying's reset before checking cleanliness. Reset
            // refreshes cached stat data, so recreate the original condition.
            reset_worktree(&wt.path, &scratch.hooks, Some(EMPTY_TREE)).unwrap();
            assert_clean_under(
                &wt.path,
                &scratch.hooks,
                EMPTY_TREE,
                &format!("the retry tree, after the refused merge: {err:#}"),
            );
            make_a_txt_look_modified(&wt.path, &scratch.hooks);
        }

        // Both runs are redone with attributes off; the "Yonk" run uses
        // git's own text merge here, so no binary is needed.
        let rejections = scratch.root.join("rejected");
        std::fs::write(&rejections, "stale\ta.txt\n").unwrap();
        let gate = MergeGate::new(&scratch.gate, &wt.path, &scratch.hooks, &m);
        let both = BothRuns {
            wt: &wt.path,
            hooks: &scratch.hooks,
            merge: &m,
            gate: &gate,
            yonk: &plain,
            yonk_attr_source: None,
            rejections: &rejections,
            retry_index: None,
        };
        let mut seen = Vec::new();
        let result = both.run_retrying(&mut |v: &MergeView<'_>| seen.push(v.run));
        if supported {
            let done = result.unwrap();
            assert!(done.git_conflicted.is_empty(), "{:?}", done.git_conflicted);
            assert!(
                done.yonk_conflicted.is_empty(),
                "{:?}",
                done.yonk_conflicted
            );
            assert_eq!(done.validation_rejected, 0, "a stale log must not count");
            assert_eq!(seen.last(), Some(&Run::Yonk));
            // The merge really happened: theirs' a.txt and ours' b.txt.
            assert_eq!(
                std::fs::read_to_string(wt.path.join("a.txt")).unwrap(),
                "one\ntwo\nTHREE\n"
            );
            assert_eq!(
                std::fs::read_to_string(wt.path.join("b.txt")).unwrap(),
                "y\n"
            );
        } else {
            let err = result.unwrap_err();
            assert!(
                format!("{err:#}")
                    .contains("looks modified even with in-tree content conversion off"),
                "{err:#}"
            );
            assert!(seen.is_empty(), "{seen:?}");
            assert_refused_merge_kept(&wt.path, &before);
        }
        drop(wt);
        assert!(!git(&repo, &["worktree", "list"]).contains("wt"));
    }

    /// The clock reaches a new second while git puts a refused merge back, so
    /// `a.txt` comes back with LF line ends (see
    /// [`assert_refused_merge_kept`]). Made certain here by a slow filter on
    /// `b.txt`, which the reset writes after `a.txt` and before the index. The
    /// worktree must still look modified, or the replay would not retry, and
    /// the retry's reset must clean it.
    #[test]
    fn refused_crlf_merge_put_back_across_a_second_can_still_be_retried() {
        let tmp = TempDir::new("crlf-slow");
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let m = crlf_repo_with(&repo, "b.txt filter=slow\n", false);
        let scratch = Scratch::new().unwrap();
        let wt = crlf_worktree(&repo, &scratch, &m);
        make_a_txt_look_modified(&wt.path, &scratch.hooks);
        // The reset only writes files that differ from the index.
        std::fs::write(wt.path.join("b.txt"), "local\n").unwrap();

        let config = [
            format!("merge.yonk.driver={PLAIN_GIT_DRIVER}"),
            "filter.slow.smudge=sleep 1.1 && cat".to_owned(),
        ];
        let before = tracked_state(&wt.path);
        let err = merge_in(&wt.path, &scratch.hooks, &config, None, &m.parent2, None).unwrap_err();
        assert!(format!("{err:#}").contains("without conflicts"), "{err:#}");
        assert_refused_merge_kept(&wt.path, &before);
        let changed = git(&wt.path, &["diff", "--name-only"]);
        assert_eq!(changed, "a.txt\nb.txt");

        if git_supports_attr_source() {
            reset_worktree(&wt.path, &scratch.hooks, Some(EMPTY_TREE)).unwrap();
            assert_clean_under(
                &wt.path,
                &scratch.hooks,
                EMPTY_TREE,
                &format!("the retry tree, after the slow refused merge: {err:#}"),
            );
        }
    }

    /// Bead yonk-1u56: the CRLF retry switches off content conversion only,
    /// so the repo's `CHANGES.md merge=union` still merges the changelog
    /// cleanly in the retried plain-git run and in the retried Yonk run
    /// (under the empty tree both conflicted on it).
    #[test]
    fn crlf_retry_keeps_in_tree_merge_drivers() {
        if !git_supports_attr_source() {
            return; // older git cannot retry at all (the merge is skipped)
        }
        let tmp = TempDir::new("crlf-union");
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let m = crlf_repo_with(&repo, "CHANGES.md merge=union\n", true);
        let scratch = Scratch::new().unwrap();
        let wt = crlf_worktree(&repo, &scratch, &m);
        let yonk_tree = attr_source_tree(
            &wt.path,
            &scratch.hooks,
            &scratch.root.join("idx"),
            &m.parent1,
        )
        .unwrap();
        make_a_txt_look_modified(&wt.path, &scratch.hooks);

        // The "Yonk" run uses git's own text merge, so no binary is needed;
        // what decides CHANGES.md is the attribute tree each run reads.
        let plain = [format!("merge.yonk.driver={PLAIN_GIT_DRIVER}")];
        let rejections = scratch.root.join("rejected");
        let retry_index = scratch.root.join("retry-index");
        let gate = MergeGate::new(&scratch.gate, &wt.path, &scratch.hooks, &m);
        let both = BothRuns {
            wt: &wt.path,
            hooks: &scratch.hooks,
            merge: &m,
            gate: &gate,
            yonk: &plain,
            yonk_attr_source: Some(&yonk_tree),
            rejections: &rejections,
            retry_index: Some(&retry_index),
        };
        let mut seen = Vec::new();
        let done = both
            .run_retrying(&mut |v: &MergeView<'_>| {
                let text = std::fs::read_to_string(v.worktree.join("CHANGES.md")).unwrap();
                seen.push((v.run, text));
            })
            .unwrap();
        assert!(done.git_conflicted.is_empty(), "{:?}", done.git_conflicted);
        assert!(
            done.yonk_conflicted.is_empty(),
            "{:?}",
            done.yonk_conflicted
        );
        // Both retried runs merged the changelog with union.
        let union = "# Changes\n- main\n- side\n";
        let n = seen.len();
        assert!(n >= 2, "{seen:?}");
        assert_eq!(seen[n - 2], (Run::Git, union.to_owned()));
        assert_eq!(seen[n - 1], (Run::Yonk, union.to_owned()));
        assert_eq!(
            std::fs::read_to_string(wt.path.join("a.txt")).unwrap(),
            "one\ntwo\nTHREE\n"
        );
        assert!(!retry_index.exists(), "the temp index is removed");
    }

    /// The retry's trees: content conversion unspecified for every path
    /// (also under a deeper `.gitattributes` that sets it), every `merge`
    /// line kept; Yonk's lines only in the Yonk run's tree.
    #[test]
    fn retry_tree_turns_off_conversion_only() {
        if !git_supports_attr_source() {
            return;
        }
        let tmp = TempDir::new("conv-off");
        let repo = tmp.0.join("repo");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        git(&repo, &["init", "--quiet"]);
        std::fs::write(
            repo.join(".gitattributes"),
            "* text=auto eol=crlf\n*.bin filter=lfs\nCHANGES.md merge=union\npackage-lock.json -merge\npackage.json merge=text",
        )
        .unwrap();
        std::fs::write(
            repo.join("sub/.gitattributes"),
            "*.txt text eol=lf ident\n*.ts -merge\n",
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let hooks = tmp.0.join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let idx = tmp.0.join("idx");
        let git_tree = attr_tree(&repo, &hooks, &idx, &head, false, true).unwrap();
        let _ = std::fs::remove_file(&idx);
        let yonk_tree = attr_tree(&repo, &hooks, &idx, &head, true, true).unwrap();
        let check = |tree: &str, attr: &str, path: &str| {
            let out = git_cmd(&repo, Some(&hooks))
                .env("GIT_ATTR_SOURCE", tree)
                .args(["check-attr", attr, "--", path])
                .output()
                .unwrap();
            assert!(out.status.success());
            let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            line.rsplit(": ").next().unwrap().to_owned()
        };
        for tree in [&git_tree, &yonk_tree] {
            for path in ["a.txt", "x.bin", "sub/b.txt", "CHANGES.md"] {
                for attr in ["text", "eol", "filter", "ident", "crlf"] {
                    assert_eq!(check(tree, attr, path), "unspecified", "{attr} {path}");
                }
            }
            assert_eq!(check(tree, "merge", "CHANGES.md"), "union");
            assert_eq!(check(tree, "merge", "sub/c.ts"), "unset");
        }
        assert_eq!(check(&git_tree, "merge", "package-lock.json"), "unset");
        // yonk-9m6a: the repo's `-merge` stays; its `merge=text` does not.
        assert_eq!(check(&yonk_tree, "merge", "package-lock.json"), "unset");
        assert_eq!(check(&git_tree, "merge", "package.json"), "text");
        assert_eq!(check(&yonk_tree, "merge", "package.json"), "yonk");
        assert_eq!(check(&git_tree, "merge", "a.ts"), "unspecified");
        assert_eq!(check(&yonk_tree, "merge", "a.ts"), "yonk");
    }

    /// Beads yonk-0s3p and yonk-m7lb: flask's `.gitattributes` says
    /// `CHANGES.rst merge=union`. The Yonk run's attribute tree keeps that
    /// (as `yonk setup` does), so the file stays with union in both runs;
    /// the repo's `-merge` on a lockfile is kept too (yonk-9m6a), its
    /// `merge=text` is overridden, a custom driver is kept, and a deeper
    /// `.gitattributes` still wins, as it does over `yonk setup`'s root
    /// block.
    #[test]
    fn yonk_run_keeps_in_tree_drivers_like_setup() {
        if !git_supports_attr_source() {
            return; // older git: see `check_without_attr_source_skips_overridden_files`
        }
        let tmp = TempDir::new("union");
        let repo = tmp.0.join("repo");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        git(&repo, &["init", "--quiet"]);
        std::fs::write(
            repo.join(".gitattributes"),
            "CHANGES.rst merge=union\npackage-lock.json -diff -merge\npackage.json merge=text\n*.py merge=custom\n",
        )
        .unwrap();
        std::fs::write(repo.join("sub/.gitattributes"), "*.ts -merge\n").unwrap();
        std::fs::write(repo.join("CHANGES.rst"), "Changelog\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let hooks = tmp.0.join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let tree = attr_source_tree(&repo, &hooks, &tmp.0.join("idx"), &head).unwrap();
        let merge_attr = |source: Option<&str>, path: &str| {
            let mut cmd = git_cmd(&repo, Some(&hooks));
            if let Some(t) = source {
                cmd.env("GIT_ATTR_SOURCE", t);
            }
            let out = cmd
                .args(["check-attr", "merge", "--", path])
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        assert_eq!(merge_attr(None, "CHANGES.rst"), "CHANGES.rst: merge: union");
        for (path, want) in [
            ("CHANGES.rst", "union"),
            ("docs/CHANGES.rst", "union"),
            ("CHANGELOG.md", "yonk"),
            ("package-lock.json", "unset"),
            ("package.json", "yonk"),
            ("m.py", "custom"),
            ("a.ts", "yonk"),
            ("sub/b.ts", "unset"),
            ("logo.png", "unspecified"),
        ] {
            assert_eq!(
                merge_attr(Some(&tree), path),
                format!("{path}: merge: {want}")
            );
        }
    }

    /// Without `--attr-source`, a merge whose root `.gitattributes` would
    /// keep Yonk out of a file both sides changed is refused (skipped);
    /// kept lines (a driver, `-merge`) and files only one side changed are
    /// no reason to.
    #[test]
    fn check_without_attr_source_skips_overridden_files() {
        let tmp = TempDir::new("oldgit");
        let repo = tmp.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "-b", "main"]);
        let hooks = tmp.0.join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
        write(
            ".gitattributes",
            "CHANGES.rst merge=union\nyarn.lock -merge\npackage-lock.json merge=text\n",
        );
        for f in ["CHANGES.rst", "yarn.lock", "package-lock.json", "a.py"] {
            write(f, "0\n");
        }
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let side = |name: &str, files: &[&str]| -> String {
            git(&repo, &["checkout", "--quiet", "-B", name, &base]);
            for f in files {
                write(f, &format!("{name}\n"));
            }
            git(&repo, &["commit", "--quiet", "-am", name]);
            git(&repo, &["rev-parse", "HEAD"])
        };
        let merge = |a: &str, b: &str| MergeCommit {
            commit: String::new(),
            parent1: a.to_owned(),
            parent2: b.to_owned(),
        };
        // Both change CHANGES.rst (kept union), yarn.lock (kept `-merge`)
        // and a.py: fine.
        let a = side(
            "a",
            &["CHANGES.rst", "a.py", "yarn.lock", "package-lock.json"],
        );
        let b = side("b", &["CHANGES.rst", "a.py", "yarn.lock"]);
        check_without_attr_source(&repo, &hooks, &merge(&a, &b)).unwrap();
        // Both change the `merge=text` lockfile: refused.
        let c = side("c", &["package-lock.json"]);
        let err = check_without_attr_source(&repo, &hooks, &merge(&a, &c)).unwrap_err();
        assert!(format!("{err:#}").contains("package-lock.json"), "{err:#}");
        assert!(format!("{err:#}").contains("2.42"), "{err:#}");
    }

    /// A merge that fails for a reason other than a dirty fresh worktree is
    /// still an error (a skipped merge), never retried into a result.
    #[test]
    fn clean_worktree_failure_is_not_retried() {
        let tmp = TempDir::new("noretry");
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let m = crlf_repo(&repo);
        let scratch = Scratch::new().unwrap();
        let wt = crlf_worktree(&repo, &scratch, &m);
        let bad = MergeCommit {
            parent2: "no-such-rev".to_owned(),
            ..m.clone()
        };
        let plain = [format!("merge.yonk.driver={PLAIN_GIT_DRIVER}")];
        let rejections = scratch.root.join("rejected");
        let gate = MergeGate::new(&scratch.gate, &wt.path, &scratch.hooks, &bad);
        let both = BothRuns {
            wt: &wt.path,
            hooks: &scratch.hooks,
            merge: &bad,
            gate: &gate,
            yonk: &plain,
            yonk_attr_source: None,
            rejections: &rejections,
            retry_index: None,
        };
        let err = both.run_retrying(&mut |_| {}).unwrap_err();
        assert!(format!("{err:#}").contains("without conflicts"), "{err:#}");
    }

    /// End to end over the CRLF fixture repo: the merge is replayed (whether
    /// or not this checkout happens to hit git's racy-timestamp path), not
    /// skipped, and git's CRLF warnings on stderr don't count as failure.
    #[test]
    fn replay_of_crlf_repo_skips_nothing() {
        let tmp = TempDir::new("e2e");
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let m = crlf_repo(&repo);
        let opts = ReplayOptions {
            repo: repo.clone(),
            yonk_bin: PathBuf::from("true"),
            limit: None,
            since: None,
            merges: None,
        };
        let mut errors = Vec::new();
        let (records, summary) = replay(&opts, |c, e| errors.push(format!("{c}: {e:#}"))).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(summary.merges, 1);
        assert_eq!(summary.skipped, 0);
        assert_eq!(records[0].commit, m.commit);
        assert!(records[0].git_conflicted_files.is_empty());
        assert!(records[0].yonk_conflicted_files.is_empty());
        assert_eq!(git(&repo, &["worktree", "list"]).lines().count(), 1);
    }

    const LIB_BASE: &str = "\
var depd = require('depd');
var deprecate = depd('lib');

function helper() {
  return 1;
}

function a() {
  return 2;
}

function z() {
  return 3;
}

module.exports = { a, z };
";

    /// A repo with `lib.js` = `base` whose main branch writes `ours` and
    /// whose side branch writes `theirs`, and a commit merging the side
    /// branch into main, which plain git must merge cleanly. `side_only`
    /// files, `(path, base, theirs)`, change on the side branch alone.
    /// Returns the merge.
    fn js_repo(
        dir: &Path,
        base: &str,
        ours: &str,
        theirs: &str,
        side_only: &[(&str, &str, &str)],
    ) -> MergeCommit {
        git(dir, &["init", "--quiet"]);
        std::fs::write(dir.join("lib.js"), base).unwrap();
        for (path, base, _) in side_only {
            std::fs::write(dir.join(path), base).unwrap();
        }
        git(dir, &["add", "."]);
        git(dir, &["commit", "--quiet", "-m", "base"]);
        git(dir, &["checkout", "--quiet", "-b", "side"]);
        std::fs::write(dir.join("lib.js"), theirs).unwrap();
        for (path, _, theirs) in side_only {
            std::fs::write(dir.join(path), theirs).unwrap();
        }
        git(dir, &["commit", "--quiet", "-am", "theirs"]);
        git(dir, &["checkout", "--quiet", "main"]);
        std::fs::write(dir.join("lib.js"), ours).unwrap();
        git(dir, &["commit", "--quiet", "-am", "ours"]);
        git(dir, &["merge", "--quiet", "--no-edit", "side"]);
        MergeCommit {
            commit: git(dir, &["rev-parse", "HEAD"]),
            parent1: git(dir, &["rev-parse", "HEAD^1"]),
            parent2: git(dir, &["rev-parse", "HEAD^2"]),
        }
    }

    /// Replay `js_repo(ours, theirs)` with a merge driver that always
    /// conflicts (`false`), so Yonk conflicts on `lib.js` where git does not.
    fn replay_js(tag: &str, ours: &str, theirs: &str) -> (Vec<MergeRecord>, BenchSummary) {
        replay_js_from(tag, LIB_BASE, ours, theirs, &[])
    }

    /// [`replay_js`] from another base for `lib.js`, with `side_only` files
    /// (see [`js_repo`]).
    fn replay_js_from(
        tag: &str,
        base: &str,
        ours: &str,
        theirs: &str,
        side_only: &[(&str, &str, &str)],
    ) -> (Vec<MergeRecord>, BenchSummary) {
        let tmp = TempDir::new(tag);
        let repo = tmp.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        js_repo(&repo, base, ours, theirs, side_only);
        let opts = ReplayOptions {
            repo: repo.clone(),
            yonk_bin: PathBuf::from("false"),
            limit: None,
            since: None,
            merges: None,
        };
        let mut errors = Vec::new();
        let out = replay(&opts, |c, e| errors.push(format!("{c}: {e:#}"))).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert!(out.0[0].git_conflicted_files.is_empty());
        assert_eq!(out.0[0].yonk_conflicted_files, ["lib.js"]);
        out
    }

    /// One side deletes a function (or a require), the other adds a call
    /// to it; git merges cleanly into a call of nothing. Yonk's conflict
    /// there is a caught break, not a conflict added.
    #[test]
    fn caught_break_not_counted_as_added() {
        let theirs_calls = |extra: &str| {
            LIB_BASE.replace(
                "module.exports",
                &format!("function b() {{\n  {extra}\n}}\n\nmodule.exports"),
            )
        };
        let cases = [
            // ours deletes `helper`, theirs adds `helper()`.
            (
                "fn",
                LIB_BASE.replace("function helper() {\n  return 1;\n}\n\n", ""),
                theirs_calls("return helper();"),
            ),
            // express 8a5ecd3d8934 in small: ours deletes the require of
            // `deprecate`, theirs adds a call.
            (
                "require",
                LIB_BASE.replace("var deprecate = depd('lib');\n", ""),
                theirs_calls("deprecate('b is deprecated');"),
            ),
        ];
        for (tag, ours, theirs) in cases {
            let (records, summary) = replay_js(tag, &ours, &theirs);
            assert_eq!(records[0].caught_break_files, ["lib.js"], "{tag}");
            assert_eq!(records[0].conflicts_added(), 0, "{tag}");
            assert_eq!(records[0].caught_breaks(), 1, "{tag}");
            assert_eq!(summary.conflicts_added, 0, "{tag}");
            assert_eq!(summary.caught_breaks, 1, "{tag}");
            assert!(summary
                .one_line()
                .contains("; 0 conflicts added; 1 caught breaks"));
        }
    }

    /// express 8a5ecd3d8934 lib/request.js, as the smoke bench pins it: ours
    /// deletes `var deprecate = require('depd')(...)` and its uses, theirs
    /// adds a `deprecate(...)` call inside a method it edits. Another file
    /// theirs changed (`app.js`, like express's lib/application.js) still
    /// defines its own `deprecate`, so the repo-wide checks, which resolve
    /// names across files, miss the dangling one; the merge driver counts
    /// it as a break in git's clean result of `lib.js` and conflicts, so it
    /// is a caught break.
    #[test]
    fn express_request_js_is_a_caught_break() {
        let base = "\
var accepts = require('accepts');
var deprecate = require('depd')('express');

var req = exports = module.exports = {};

req.acceptsEncodings = function(){
  return accepts(this).encodings();
};

req.acceptsEncoding = deprecate.function(req.acceptsEncodings,
  'req.acceptsEncoding: Use acceptsEncodings instead');

req.param = function(name, defaultValue){
  var params = this.params || {};
  if (null != params[name]) return params[name];
  return defaultValue;
};
";
        let ours = base
            .replace("var deprecate = require('depd')('express');\n", "")
            .replace(
                "req.acceptsEncoding = deprecate.function(req.acceptsEncodings,\n  \
                 'req.acceptsEncoding: Use acceptsEncodings instead');\n\n",
                "",
            );
        let theirs = base.replace(
            "  var params = this.params || {};\n",
            "  var params = this.params || {};\n  deprecate('req.param(name): Use req.params');\n",
        );
        assert_ne!(ours, base);
        assert_ne!(theirs, base);
        let app = "var deprecate = require('depd')('express');\n\nexports.init = deprecate.function(function init() {});\n";
        let app_theirs = format!("{app}\nexports.listen = function listen() {{}};\n");
        let (records, summary) = replay_js_from(
            "express",
            base,
            &ours,
            &theirs,
            &[("app.js", app, &app_theirs)],
        );
        assert_eq!(records[0].caught_break_files, ["lib.js"]);
        assert_eq!(records[0].conflicts_added(), 0);
        assert_eq!((summary.conflicts_added, summary.caught_breaks), (0, 1));
    }

    /// Yonk conflicts on a file git merged cleanly with no broken reference:
    /// still a conflict added.
    #[test]
    fn conflict_on_sound_git_merge_counts_as_added() {
        let ours = LIB_BASE.replace("return 1;", "return 10;");
        let theirs = LIB_BASE.replace("return 3;", "return helper() + 3;");
        let (records, summary) = replay_js("sound", &ours, &theirs);
        assert!(records[0].caught_break_files.is_empty());
        assert_eq!(records[0].conflicts_added(), 1);
        assert_eq!((summary.conflicts_added, summary.caught_breaks), (1, 0));
    }

    /// Ours deletes `helper`, theirs moves it to the end of the file: git's
    /// line merge is clean and keeps the moved `helper`; the merge driver
    /// keeps the conflict on structure alone, with no finding in git's
    /// result. Still a conflict added, counted as a clean merge refused
    /// (bead yonk-bokd).
    #[test]
    fn move_versus_delete_is_a_refused_clean_merge_among_added() {
        let helper = "function helper() {\n  return 1;\n}\n\n";
        let ours = LIB_BASE.replace(helper, "");
        let theirs = LIB_BASE
            .replace(helper, "")
            .replace("module.exports", &format!("{helper}module.exports"));
        for (tag, o, t) in [("del-move", &ours, &theirs), ("move-del", &theirs, &ours)] {
            let (records, summary) = replay_js(tag, o, t);
            assert!(records[0].caught_break_files.is_empty(), "{tag}");
            assert_eq!(records[0].refused_clean_files, ["lib.js"], "{tag}");
            assert_eq!(records[0].conflicts_added(), 1, "{tag}");
            assert_eq!(records[0].clean_merges_refused(), 1, "{tag}");
            assert_eq!(
                (
                    summary.conflicts_added,
                    summary.caught_breaks,
                    summary.clean_merges_refused
                ),
                (1, 0, 1),
                "{tag}"
            );
        }
    }

    /// A caught break is never also counted as a clean merge refused.
    #[test]
    fn caught_break_is_not_a_refused_clean_merge() {
        let ours = LIB_BASE.replace("function helper() {\n  return 1;\n}\n\n", "");
        let theirs = LIB_BASE.replace("return 3;", "return helper() + 3;");
        let (records, summary) = replay_js("caught-not-refused", &ours, &theirs);
        assert_eq!(records[0].caught_break_files, ["lib.js"]);
        assert!(records[0].refused_clean_files.is_empty());
        assert_eq!(summary.clean_merges_refused, 0);
    }

    #[test]
    fn removed_conflicts_are_compared_per_file() {
        // A merge Yonk did not fully resolve still has its removed files
        // compared with the human resolution.
        let mut partial = rec(&["a.py", "b.py", "c.py"], &["c.py"], None);
        partial.removed_vs_human = vec![("a.py".into(), true), ("b.py".into(), false)];
        let mut clean = rec(&["d.ts"], &[], Some(true));
        clean.removed_vs_human = vec![("d.ts".into(), true)];
        let s = BenchSummary::from_records(&[partial, clean], 0);
        assert_eq!(s.removed_match_human, 2);
        assert_eq!(s.removed_differ_human, 1);
        assert_eq!((s.matches_human, s.differs_from_human), (1, 0));
        let line = s.one_line();
        assert!(
            line.contains("; 2 of 3 removed conflicts match the human resolution file by file"),
            "{line}"
        );
    }

    #[test]
    fn yonk_lines_are_appended_last() {
        let all = yonk_attr_text();
        let empty = String::from_utf8(with_yonk_lines(b"")).unwrap();
        assert!(empty.ends_with(&all), "{empty}");
        // A file without a trailing newline gets one before Yonk's lines.
        let out = String::from_utf8(with_yonk_lines(b"*.py merge=text")).unwrap();
        assert!(out.starts_with("*.py merge=text\n#"), "{out}");
        assert!(out.ends_with(&all), "{out}");
        // The repo's own driver lines come last, as in `yonk setup`'s block.
        let out = String::from_utf8(with_yonk_lines(b"*.ts merge=other\n")).unwrap();
        assert!(out.starts_with("*.ts merge=other\n#"), "{out}");
        assert!(out.contains(&all), "{out}");
        assert!(out.ends_with("\n*.ts merge=other\n"), "{out}");
    }

    /// Pack file-name entries route like the lines `yonk setup` writes:
    /// exact names, one-`*` globs (git's `*` may match nothing), and nothing
    /// for an entry setup skips.
    #[test]
    fn pack_file_names_are_routed_like_yonk_setup() {
        let table: &[(&str, &str, bool)] = &[
            ("BUILD", "BUILD", true),
            ("BUILD", "BUILD.bak", false),
            ("BUILD", "build", false),
            ("Dockerfile.*", "Dockerfile.dev", true),
            ("Dockerfile.*", "Dockerfile.", true),
            ("Dockerfile.*", "Dockerfile", false),
            ("*.Dockerfile", "api.Dockerfile", true),
            ("*.Dockerfile", "api.Dockerfile.bak", false),
            ("ab*ba", "aba", false),
            ("a**", "abc", false),
            ("has space", "has space", false),
            ("", "", false),
        ];
        for (entry, name, want) in table {
            assert_eq!(
                pack_file_name_routed(entry, name),
                *want,
                "{entry:?} {name:?}"
            );
        }
    }

    /// Directory patterns (`**/<dir>/*<suffix>`) route like git: `<dir>`
    /// may span several components and must match whole components.
    #[test]
    fn path_patterns_are_routed_like_git() {
        let table: &[(&str, &str, bool)] = &[
            ("**/requirements/*.txt", "requirements/dev.txt", true),
            ("**/requirements/*.txt", "a/requirements/dev.txt", true),
            ("**/requirements/*.txt", "my-requirements/dev.txt", false),
            ("**/requirements/*.txt", "dev.txt", false),
            (
                "**/.github/workflows/*.yml",
                ".github/workflows/ci.yml",
                true,
            ),
            ("**/.github/workflows/*.yml", ".github/workflows/.yml", true),
            (
                "**/.github/workflows/*.yml",
                "a/.github/workflows/ci.yml",
                true,
            ),
            (
                "**/.github/workflows/*.yml",
                "x.github/workflows/ci.yml",
                false,
            ),
            (
                "**/.github/workflows/*.yml",
                "a/x.github/workflows/ci.yml",
                false,
            ),
            (
                "**/.github/workflows/*.yml",
                ".github/workflows/a/ci.yml",
                false,
            ),
            ("**/.github/workflows/*.yml", "workflows/ci.yml", false),
            ("**/.github/workflows/*.yml", ".github/ci.yml", false),
            (
                "**/.github/workflows/*.yaml",
                ".github/workflows/ci.yml",
                false,
            ),
            // Not of the supported form: never routed.
            ("requirements/*.txt", "requirements/dev.txt", false),
            ("**/*.txt", "dev.txt", false),
            ("**/req/dev.txt", "req/dev.txt", false),
            ("**/req/*.t?t", "req/a.txt", false),
        ];
        for (pattern, path, want) in table {
            assert_eq!(
                path_pattern_routed(pattern, path),
                *want,
                "{pattern:?} {path:?}"
            );
        }
    }

    #[test]
    fn structured_files_are_routed_like_yonk_setup() {
        let attrs = yonk_attr_text();
        for line in [
            "*.ts merge=yonk",
            "Cargo.lock merge=yonk",
            "go.sum merge=yonk",
            "CHANGELOG* merge=yonk",
        ] {
            assert!(attrs.lines().any(|l| l == line), "{line} missing:\n{attrs}");
        }
        for name in yonk_core::structured::ATTR_PATTERNS {
            assert!(routed_to_yonk(name), "{name}");
            assert!(routed_to_yonk(&format!("a/b/{name}")), "a/b/{name}");
        }
        for pattern in yonk_core::structured::ATTR_PATH_PATTERNS {
            let line = format!("{pattern} merge=yonk");
            assert!(attrs.lines().any(|l| l == line), "{line} missing:\n{attrs}");
            let rel = pattern.strip_prefix("**/").unwrap().replace('*', "dev");
            assert!(routed_to_yonk(&rel), "{rel}");
            assert!(routed_to_yonk(&format!("a/b/{rel}")), "a/b/{rel}");
        }
        let table = [
            ("src/app.ts", true),
            ("crates/x/src/lib.rs", true),
            ("lib.rsx", false),
            ("src/Main.java", true),
            ("Main.javax", false),
            ("svc/pom.xml", true),
            ("src/Api/Api.csproj", true),
            ("Api.csproj.user", false),
            ("src/Lib/Lib.fsproj", true),
            ("App.vbproj", true),
            ("Directory.Packages.props", true),
            ("Directory.Build.props", false),
            ("CHANGELOG-1.x.md", true),
            ("docs/news", true),
            ("History.py", true),
            ("m.py", true),
            ("Cargo.lock", true),
            ("crates/x/Cargo.lock", true),
            ("go.sum", true),
            ("web/package.json", true),
            ("yarn.lock", true),
            ("docs/CHANGELOG.md", true),
            ("NEWS", true),
            ("History.md", true),
            // Bare-name patterns match the whole file name only, case-sensitively.
            ("Cargo.lock.bak", false),
            ("myCargo.lock", false),
            ("go.sum/readme.txt", true),
            // The changelog globs match any case form yonk setup lists.
            ("changelog.md", true),
            // Every other Markdown file goes to the Markdown driver (`*.md`).
            ("ChangeLog.md", true),
            ("README.md", true),
            ("docs/guide.markdown", true),
            // Any `*.txt` or YAML file, Prisma schemas and `.env.example`.
            ("notes.txt", true),
            ("notes.rst", false),
            ("notes.txt.bak", false),
            ("conf/app.yaml", true),
            ("conf/app.YML", false),
            ("db/schema.prisma", true),
            ("web/.env.example", true),
            (".env", false),
            (".env.example.local", false),
            // yonk-7v72: Docker Compose files, plain and `.<variant>`.
            ("docker-compose.yml", true),
            ("deploy/compose.yaml", true),
            ("docker-compose.override.yml", true),
            ("compose.prod.yaml", true),
            ("compose.yml.bak", false),
            ("composer.yml", true),
            ("docker-compose-dev.yml", true),
            ("my-compose.yml", true),
            // git's `*` also matches nothing; the driver then line merges.
            ("compose..yml", true),
            // Mid-name globs route like git: `requirements*.txt`.
            ("requirements-dev.txt", true),
            ("py/constraints.txt", true),
            // yonk-slg.58: TOML config files (`*.toml`).
            ("Cargo.toml", true),
            ("py/pyproject.toml", true),
            // yonk-fqdj: requirements files named by their directory.
            ("requirements/dev.txt", true),
            ("requirements/docs.in", true),
            ("backend/requirements/prod.txt", true),
            ("constraints/py311.txt", true),
            ("a/b/constraints/pins.in", true),
            ("requirements/.txt", true), // git's `*` matches nothing too
            ("requirements/README.md", true), // by `*.md`
            ("requirements/sub/dev.txt", true),
            ("my-requirements/dev.txt", true),
            ("Requirements/dev.txt", true),
            ("requirements/dev.TXT", false),
            ("requirements/dev.cfg", false),
            ("docs/pins.in", false),
            ("requirements.txt/a.txt", true),
        ];
        for (path, want) in table {
            assert_eq!(routed_to_yonk(path), want, "{path}");
        }
    }

    #[test]
    fn clean_diffs_are_totalled() {
        let d = |path: &str, git: bool, yonk: bool| CleanDiff {
            path: path.into(),
            git_matches_human: git,
            yonk_matches_human: yonk,
        };
        let mut a = rec(&[], &[], None);
        a.clean_diffs = vec![d("a.js", true, false), d("b.py", false, false)];
        let mut b = rec(&["c.go"], &[], Some(true));
        b.clean_diffs = vec![d("d.ts", false, true)];
        let s = BenchSummary::from_records(&[a, b], 0);
        assert_eq!(s.clean_diffs, 3);
        assert_eq!(s.clean_diffs_git_matches_human, 1);
        assert_eq!(s.clean_diffs_yonk_matches_human, 1);
        let line = s.one_line();
        assert!(
            line.contains("; 3 files merged cleanly by both but differently (git matches the human resolution on 1, yonk on 1)"),
            "{line}"
        );
    }

    #[test]
    fn ls_files_stage_parsing_keeps_stage_zero() {
        let out = b"100644 aaa 0\tm.py\x00100644 bbb 1\tr.py\x00100644 ccc 2\tr.py\x00100755 ddd 0\tdir/a b.sh\0";
        let map = parse_clean_entries(out);
        assert_eq!(
            map.into_iter().collect::<Vec<_>>(),
            vec![
                ("dir/a b.sh".to_owned(), "100755 ddd".to_owned()),
                ("m.py".to_owned(), "100644 aaa".to_owned()),
            ]
        );
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(sh_quote("/a b/yonk"), "'/a b/yonk'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }
}
