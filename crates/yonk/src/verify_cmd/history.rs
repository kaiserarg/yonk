//! `yonk verify --history N`: replay the last N first-parent commits of
//! `HEAD` and report how many tests each would have run (bead
//! `yonk-z9wn5.1`). Runs no test.
//!
//! Each commit is checked out in one temporary detached worktree and goes
//! through the same selection as `yonk verify` ([`super::plan_with_map`])
//! with its first parent as the base. The test map's cache is keyed by blob
//! and shared by every worktree of a repo, so only changed files are scanned
//! again. In the user's own worktree only `rev-parse`, `rev-list`,
//! `diff-tree` and `worktree add`/`remove` run: `status` or `diff` could
//! rewrite its index.
//!
//! A commit whose replay can't be trusted (a missing object, a checkout that
//! differs from the commit) is listed with the reason and left out of every
//! average. The worktree is removed by a drop guard: after an error, a panic or
//! Ctrl-C, but not after SIGTERM or SIGKILL, which end the process at once.
//! What those leave behind is one `yonk-history-*` folder in the temp dir;
//! `git worktree remove --force` takes it away.
//!
//! Durations (`--junit`) are those of the given reports, matched to the test
//! files of each commit. Whatever can't be matched to exactly one test file
//! is unknown, never zero: a commit that skips only such tests has no seconds.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use yonk_core::verify::{Framework, TestFile, TestMap};

use super::{test_id, Mode};

/// Variables that point git at another repository, index or attribute source.
/// The selection runs plain `git` in the temporary worktree, so with one of
/// these set it would read (or write) the wrong place.
const GIT_REDIRECTS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ATTR_SOURCE",
];

/// How many reasons for full runs the summary lists.
const TOP_REASONS: usize = 3;

pub(super) fn run(n: u32, junit: &[PathBuf], as_json: bool) -> Result<ExitCode> {
    if let Some(var) = GIT_REDIRECTS.iter().find(|v| std::env::var_os(v).is_some()) {
        bail!("--history can't run with {var} set (as in a git hook): unset it and run again");
    }
    // Bad reports are refused before anything is created.
    let durations = if junit.is_empty() {
        None
    } else {
        Some(Durations::load(junit)?)
    };
    let cwd = std::env::current_dir().context("reading current directory")?;
    let root = super::git(&cwd, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root.trim_end_matches(['\r', '\n']));
    let cancel = crate::bench::pool::ctrl_c_flag()?;
    let shallow = git(&root, &["rev-parse", "--is-shallow-repository"])?.trim() == "true";
    let commits = list_commits(&root, n)?;
    let rows = replay_all(&root, &commits, shallow, durations.as_ref(), &cancel)?;
    let report = Report {
        requested: n,
        shallow,
        timed: durations.is_some(),
        rows,
    };
    if report.nothing_matched() {
        eprintln!(
            "yonk: warning: no test case in the JUnit reports matches a test file \
             of the replayed commits, so every duration is unknown"
        );
    }
    if as_json {
        let doc = crate::json_out::stamp("verify-history", report.json());
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else {
        print!("{}", report.markdown());
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// Replay.

/// The last `n` first-parent commits of `HEAD`, newest first, each with its
/// first parent if this clone has one.
fn list_commits(root: &Path, n: u32) -> Result<Vec<(String, Option<String>)>> {
    let n = n.to_string();
    let args = [
        "rev-list",
        "--first-parent",
        "--parents",
        "-n",
        &n,
        "HEAD",
        "--",
    ];
    let out = git(root, &args).context("listing the commits of HEAD")?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let mut ids = line.split_whitespace().map(str::to_string);
            Some((ids.next()?, ids.next()))
        })
        .collect())
}

fn replay_all(
    root: &Path,
    commits: &[(String, Option<String>)],
    shallow: bool,
    durations: Option<&Durations>,
    cancel: &AtomicBool,
) -> Result<Vec<Row>> {
    let mut worktree: Option<TempWorktree> = None;
    let mut rows = Vec::with_capacity(commits.len());
    let mut progress = Progress::new(commits.len());
    for (commit, base) in commits {
        progress.tick(rows.len() + 1);
        let outcome = match base {
            None if shallow => {
                Err("no parent in this clone (the boundary of a shallow clone)".to_string())
            }
            None => Err("root commit: no parent to compare with".to_string()),
            Some(base) => {
                let replayed = replay(root, &mut worktree, base, commit, durations, cancel);
                if replayed.is_err() {
                    // Whatever the failure left behind goes with the worktree.
                    worktree = None;
                }
                replayed.map_err(|e| one_line(&format!("{e:#}")))
            }
        };
        // Before the outcome is kept: Ctrl-C also kills the git child, and
        // that is no fault of the commit.
        check(cancel)?;
        rows.push(Row {
            commit: commit.clone(),
            base: base.clone(),
            outcome,
        });
    }
    Ok(rows)
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        bail!("interrupted");
    }
    Ok(())
}

/// Select tests for `commit` as `yonk verify --base <base>` would in a clean
/// checkout of it.
fn replay(
    root: &Path,
    worktree: &mut Option<TempWorktree>,
    base: &str,
    commit: &str,
    durations: Option<&Durations>,
    cancel: &AtomicBool,
) -> Result<Replayed> {
    let diff = [
        "diff-tree",
        "-r",
        "--name-only",
        "--no-renames",
        "-z",
        base,
        commit,
    ];
    let expected: BTreeSet<String> = git(root, &diff)?
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    check(cancel)?;
    // Reads both versions of every changed file: the selection would take a
    // missing old version for an added file and select too much.
    let read = [
        "diff-tree",
        "-r",
        "--numstat",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        base,
        commit,
    ];
    git(root, &read)?;
    check(cancel)?;

    let wt = match worktree {
        Some(wt) => wt,
        None => worktree.insert(TempWorktree::add(root)?),
    };
    let dir = wt.dir.as_path();
    let checkout = [
        "checkout",
        "--quiet",
        "--force",
        "--detach",
        "--no-recurse-submodules",
        commit,
    ];
    git(dir, &checkout)?;
    check(cancel)?;
    let found: BTreeSet<String> = super::changed_paths(dir, base)?.into_iter().collect();
    if found != expected {
        let odd: Vec<String> = found.symmetric_difference(&expected).cloned().collect();
        bail!(
            "the checkout differs from the commit: {}",
            super::preview(&odd)
        );
    }
    check(cancel)?;

    let map = TestMap::build_cached(dir).context("building the test map")?;
    check(cancel)?;
    let plan = super::plan_with_map(dir, base, &map)?;
    let seconds = durations.map(|d| {
        let tests = map.tests();
        let ids = tests.iter().map(|t| (test_id(dir, t), t)).collect();
        let selected = plan.tests.iter().map(|t| test_id(dir, t)).collect();
        d.skipped(&Units::new(dir, ids), &selected)
    });
    Ok(Replayed {
        mode: plan.mode,
        selected: plan.tests.len(),
        total: plan.total_tests,
        reason: plan.reason,
        unmapped: plan.unmapped,
        seconds,
    })
}

/// A detached worktree under the temp dir, removed with its admin entry on
/// drop.
struct TempWorktree {
    root: PathBuf,
    dir: PathBuf,
}

impl TempWorktree {
    fn add(root: &Path) -> Result<TempWorktree> {
        let mut tmp = std::env::temp_dir();
        // Not on Windows: git may refuse the `\\?\` path it gives there.
        if !cfg!(windows) {
            tmp = tmp
                .canonicalize()
                .with_context(|| format!("finding the temp dir {}", tmp.display()))?;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = tmp.join(format!("yonk-history-{}-{nanos}", std::process::id()));
        // Fails if the path exists, so the guard only ever removes our own.
        private_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
        // The guard comes first: a failed `add` is cleaned up too.
        let wt = TempWorktree {
            root: root.to_path_buf(),
            dir,
        };
        let path = wt.dir.to_str().context("the temp dir is not UTF-8")?;
        let add = [
            "worktree",
            "add",
            "--quiet",
            "--no-checkout",
            "--detach",
            path,
            "HEAD",
        ];
        git(root, &add).context("creating a temporary worktree")?;
        Ok(wt)
    }

    fn remove(&self) -> bool {
        // Twice `--force`: an interrupted `add` leaves its entry locked.
        command(&self.root)
            .args(["worktree", "remove", "--force", "--force"])
            .arg(&self.dir)
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

impl Drop for TempWorktree {
    fn drop(&mut self) {
        // Never `worktree prune`: it could drop the user's own worktrees.
        if !self.remove() {
            let _ = std::fs::remove_dir_all(&self.dir);
            self.remove();
        }
        if self.dir.exists() && std::fs::remove_dir_all(&self.dir).is_err() {
            eprintln!(
                "yonk: warning: could not remove the temporary worktree {}",
                self.dir.display()
            );
        }
    }
}

/// Create `dir`, readable by the user only: it will hold their code.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[allow(unused_mut)]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// `git` in `dir`, without hooks (Yonk's own post-checkout hook starts
/// environments), sparse checkouts, LFS downloads or lazy fetches.
fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for config in [
        "core.hooksPath=/dev/null",
        "core.sparseCheckout=false",
        "core.fsmonitor=false",
    ] {
        cmd.args(["-c", config]);
    }
    cmd.current_dir(dir)
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(parent) = dir.parent() {
        // A broken worktree must not resolve to a repo above it.
        cmd.env("GIT_CEILING_DIRECTORIES", parent);
    }
    cmd
}

/// Run git in `dir`; stdout on success.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = command(dir).args(args).output().context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    String::from_utf8(out.stdout).context("git printed non-UTF-8 output")
}

/// `text` with every run of whitespace and control characters as one space.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `replaying commit 3/50` on stderr, on a terminal only.
struct Progress {
    total: usize,
    enabled: bool,
}

impl Progress {
    fn new(total: usize) -> Progress {
        Progress {
            total,
            enabled: std::io::stderr().is_terminal(),
        }
    }

    fn tick(&mut self, done: usize) {
        if self.enabled {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2Kreplaying commit {done}/{}", self.total);
            let _ = err.flush();
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if self.enabled {
            let _ = write!(std::io::stderr(), "\r\x1b[2K");
        }
    }
}

// ---------------------------------------------------------------------------
// Report.

/// One commit of the history.
struct Row {
    commit: String,
    base: Option<String>,
    /// The selection, or why the commit couldn't be replayed.
    outcome: Result<Replayed, String>,
}

struct Replayed {
    mode: Mode,
    reason: Option<String>,
    unmapped: Vec<String>,
    selected: usize,
    total: usize,
    /// With `--junit` only.
    seconds: Option<Skipped>,
}

impl Replayed {
    /// Selected of total, or `None` in a commit without tests.
    fn share(&self) -> Option<f64> {
        (self.total > 0).then_some(self.selected as f64 / self.total as f64)
    }
}

/// The time of the tests one commit would not have run.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Skipped {
    /// `None` if tests were skipped and none of them has a known duration.
    /// A lower bound if `unknown` is not zero.
    seconds: Option<f64>,
    /// Skipped test ids without a known duration, not in `seconds`.
    unknown: usize,
    /// Test ids of this commit with a known duration, skipped or not.
    timed_tests: usize,
    /// Test ids of this commit that a report has a case of, timed or not.
    matched: usize,
    /// Seconds of the tests in `timed_tests`, over all seconds in the reports.
    timed_share: Option<f64>,
}

impl Skipped {
    fn cell(&self) -> String {
        match self.seconds {
            None => "unknown".to_string(),
            Some(s) if self.unknown > 0 => format!("at least {s:.1} s"),
            Some(s) => format!("{s:.1} s"),
        }
    }
}

/// The summary of the commits' [`Skipped`].
struct Times {
    median: Option<f64>,
    mean: Option<f64>,
    /// Commits without seconds, in neither average.
    left_out: usize,
    /// Whether a commit in the averages skips a test of unknown duration.
    at_least: bool,
    /// The median of the commits' shares.
    timed_share: Option<f64>,
}

struct Report {
    requested: u32,
    shallow: bool,
    timed: bool,
    /// Newest first.
    rows: Vec<Row>,
}

impl Report {
    fn replayed(&self) -> impl Iterator<Item = &Replayed> {
        self.rows.iter().filter_map(|r| r.outcome.as_ref().ok())
    }

    fn count(&self, mode: Mode) -> usize {
        self.replayed().filter(|r| r.mode == mode).count()
    }

    fn shares(&self) -> Vec<f64> {
        self.replayed().filter_map(Replayed::share).collect()
    }

    /// Of the commits with a share, so both averages cover the same ones.
    fn seconds(&self) -> Vec<Skipped> {
        self.replayed()
            .filter(|r| r.share().is_some())
            .filter_map(|r| r.seconds)
            .collect()
    }

    fn times(&self) -> Times {
        let all = self.seconds();
        let known: Vec<f64> = all.iter().filter_map(|s| s.seconds).collect();
        let shares: Vec<f64> = all.iter().filter_map(|s| s.timed_share).collect();
        Times {
            median: median(&known),
            mean: mean(&known),
            left_out: all.len() - known.len(),
            at_least: all.iter().any(|s| s.seconds.is_some() && s.unknown > 0),
            timed_share: median(&shares),
        }
    }

    /// Whether the reports name no test of any replayed commit: most likely
    /// they are of another project, or name their tests in an unknown way.
    fn nothing_matched(&self) -> bool {
        let all = self.seconds();
        !all.is_empty() && all.iter().all(|s| s.matched == 0)
    }

    /// The most common causes of full runs, with the number of commits each
    /// appears in. A commit counts once under each path the map doesn't know.
    fn top_reasons(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for r in self.replayed().filter(|r| r.mode == Mode::Full) {
            let causes: BTreeSet<String> = if r.unmapped.is_empty() {
                r.reason.iter().cloned().collect()
            } else {
                r.unmapped
                    .iter()
                    .map(|p| format!("changed path outside the test map: {p}"))
                    .collect()
            };
            for cause in causes {
                *counts.entry(cause).or_default() += 1;
            }
        }
        let mut top: Vec<_> = counts.into_iter().collect();
        // Stable, so ties stay in alphabetical order.
        top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        top.truncate(TOP_REASONS);
        top
    }

    fn json(&self) -> Value {
        let commits: Vec<Value> = self
            .rows
            .iter()
            .map(|row| {
                let ok = row.outcome.as_ref().ok();
                let seconds = ok.and_then(|r| r.seconds);
                json!({
                    "commit": row.commit,
                    "base": row.base,
                    "mode": ok.map(|r| r.mode.as_str()),
                    "reason": ok.and_then(|r| r.reason.as_ref()),
                    "selected": ok.map(|r| r.selected),
                    "total_tests": ok.map(|r| r.total),
                    "share": ok.and_then(Replayed::share),
                    "error": row.outcome.as_ref().err(),
                    "skipped_seconds": seconds.and_then(|s| s.seconds),
                    "skipped_unknown": seconds.map(|s| s.unknown),
                    "timed_tests": seconds.map(|s| s.timed_tests),
                    "timed_share": seconds.and_then(|s| s.timed_share),
                })
            })
            .collect();
        let shares = self.shares();
        let times = self.times();
        let reasons: Vec<Value> = self
            .top_reasons()
            .into_iter()
            .map(|(reason, commits)| json!({ "reason": reason, "commits": commits }))
            .collect();
        json!({
            "commits": commits,
            "summary": {
                "median_share": median(&shares),
                "mean_share": mean(&shares),
                "requested": self.requested,
                "found": self.rows.len(),
                "replayed": self.replayed().count(),
                "shallow": self.shallow,
                "selected_runs": self.count(Mode::Selected),
                "full_runs": self.count(Mode::Full),
                "none_runs": self.count(Mode::None),
                "top_full_run_reasons": reasons,
                "median_skipped_seconds": times.median,
                "mean_skipped_seconds": times.mean,
                "unknown_seconds_commits": self.timed.then_some(times.left_out),
                "timed_share": times.timed_share,
            },
        })
    }

    fn markdown(&self) -> String {
        let mut out = format!("## yonk verify --history {}\n\n", self.requested);
        let shares = self.shares();
        out.push_str(&match (median(&shares), mean(&shares)) {
            (Some(median), Some(mean)) => format!(
                "**Median: {} of the test files selected per commit** (mean {}).\n\n",
                percent(median),
                percent(mean)
            ),
            _ => "**Median: no data** (no commit with tests could be replayed).\n\n".to_string(),
        });

        let found = self.rows.len();
        let replayed = self.replayed().count();
        out.push_str(&format!(
            "- Replayed {replayed} of {found} commits: {} selected, {} full, {} none.\n",
            self.count(Mode::Selected),
            self.count(Mode::Full),
            self.count(Mode::None)
        ));
        if found < self.requested as usize {
            out.push_str(&format!(
                "- {} commits asked for, {found} found{}.\n",
                self.requested,
                if self.shallow {
                    " (this is a shallow clone)"
                } else {
                    ""
                }
            ));
        }
        if replayed < found {
            out.push_str("- Commits that could not be replayed are not in the averages.\n");
        }
        if self.timed {
            let times = self.times();
            if let (Some(median), Some(mean)) = (times.median, times.mean) {
                let bound = if times.at_least { "at least " } else { "" };
                out.push_str(&format!(
                    "- Median {bound}{median:.1} s of tests skipped per commit \
                     (mean {bound}{mean:.1} s). Skipped tests without a duration \
                     are counted as unknown, not in the seconds.\n"
                ));
            }
            if times.left_out > 0 {
                let s = if times.left_out == 1 { "" } else { "s" };
                out.push_str(&format!(
                    "- {} commit{s} left out of the seconds: no skipped test has a duration.\n",
                    times.left_out
                ));
            }
            if let Some(share) = times.timed_share {
                out.push_str(&format!(
                    "- {} of the time in the JUnit reports is matched to a known test file \
                     (median over the commits).\n",
                    percent(share)
                ));
            }
        } else {
            out.push_str("- Test counts are not minutes. Pass `--junit <file>` to add seconds.\n");
        }
        let reasons = self.top_reasons();
        if !reasons.is_empty() {
            out.push_str("- Top reasons for full runs (one commit can count under several):\n");
            for (reason, n) in reasons {
                let s = if n == 1 { "" } else { "s" };
                out.push_str(&format!("  - {}: {n} commit{s}\n", code(&reason)));
            }
        }

        out.push_str("\n| Commit | Mode | Tests | Share |");
        out.push_str(if self.timed {
            " Skipped | Unknown | Reason |\n|---|---|---:|---:|---:|---:|---|\n"
        } else {
            " Reason |\n|---|---|---:|---:|---|\n"
        });
        for row in &self.rows {
            let short = row.commit.get(..10).unwrap_or(&row.commit);
            let dash = || "-".to_string();
            let (mode, tests, share, seconds, reason) = match &row.outcome {
                Ok(r) => (
                    r.mode.as_str(),
                    format!("{} of {}", r.selected, r.total),
                    r.share().map_or_else(dash, percent),
                    r.seconds,
                    r.reason.as_ref(),
                ),
                Err(e) => ("not replayed", dash(), dash(), None, Some(e)),
            };
            out.push_str(&format!("| `{short}` | {mode} | {tests} | {share} |"));
            if self.timed {
                out.push_str(&match seconds {
                    Some(s) => format!(" {} | {} |", s.cell(), s.unknown),
                    None => " - | - |".to_string(),
                });
            }
            // In a table, `|` ends the cell even inside a code span.
            let reason = reason.map_or_else(String::new, |r| code(r).replace('|', "\\|"));
            out.push_str(&format!(" {reason} |\n"));
        }
        out
    }
}

fn percent(share: f64) -> String {
    format!("{:.1}%", share * 100.0)
}

/// The middle value, or the mean of the middle two; `None` without data.
fn median(values: &[f64]) -> Option<f64> {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let hi = v.get(v.len() / 2)?;
    if v.len() % 2 == 1 {
        return Some(*hi);
    }
    let lo = v.get(v.len() / 2 - 1)?;
    Some((lo + hi) / 2.0)
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

/// `text` as a one-line Markdown code span, so a path like `@scope/x` pings
/// nobody and nothing in it is markup.
fn code(text: &str) -> String {
    let text = one_line(text);
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

// ---------------------------------------------------------------------------
// Test durations.

/// What a JUnit report says about where a test case lives.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Origin {
    file: String,
    class: String,
    suite: String,
}

#[derive(Debug, PartialEq)]
struct Case {
    origin: Origin,
    name: String,
    /// `None` if the report gives no usable time.
    seconds: Option<f64>,
}

/// The durations of the given reports, per origin.
struct Durations {
    /// Seconds of the timed cases, and whether every case was timed.
    origins: BTreeMap<Origin, (f64, bool)>,
    total: f64,
}

impl Durations {
    fn load(files: &[PathBuf]) -> Result<Durations> {
        let mut seen = BTreeSet::new();
        let mut reports = Vec::new();
        for file in files {
            let named = || format!("reading the JUnit report {}", file.display());
            let bytes = std::fs::read(file).with_context(named)?;
            // The same file twice would count its cases twice.
            if !seen.insert(file.canonicalize().with_context(named)?) {
                continue;
            }
            let text = String::from_utf8(bytes)
                .map_err(|_| anyhow!("not UTF-8"))
                .with_context(named)?;
            reports.push(
                parse_junit(&text)
                    .map_err(|e| anyhow!(e))
                    .with_context(named)?,
            );
        }
        Ok(Durations::new(reports))
    }

    fn new(reports: Vec<Vec<Case>>) -> Durations {
        // Within a report, cases of one name add up (parameterized tests).
        // Across reports it is the same case run again (a CI matrix): the
        // slowest run counts, and one timed run is enough.
        let mut cases: BTreeMap<(Origin, String), Option<f64>> = BTreeMap::new();
        for report in reports {
            let mut own: BTreeMap<(Origin, String), Option<f64>> = BTreeMap::new();
            for case in report {
                own.entry((case.origin, case.name))
                    .and_modify(|sum| *sum = sum.zip(case.seconds).map(|(a, b)| a + b))
                    .or_insert(case.seconds);
            }
            for (key, seconds) in own {
                let slot = cases.entry(key).or_default();
                *slot = match (*slot, seconds) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
            }
        }
        let mut origins: BTreeMap<Origin, (f64, bool)> = BTreeMap::new();
        for ((origin, _), seconds) in cases {
            let slot = origins.entry(origin).or_insert((0.0, true));
            slot.0 += seconds.unwrap_or(0.0);
            slot.1 &= seconds.is_some();
        }
        let total = origins.values().map(|(s, _)| s).sum();
        Durations { origins, total }
    }

    /// The time of the tests in `units` that are not `selected`.
    fn skipped(&self, units: &Units, selected: &BTreeSet<String>) -> Skipped {
        // Ordered, so the sums come out the same on every run.
        let mut known: BTreeMap<&str, (f64, bool)> = BTreeMap::new();
        for (origin, (seconds, complete)) in &self.origins {
            let Some(id) = units.find(origin) else {
                continue;
            };
            let slot = known.entry(id).or_insert((0.0, true));
            slot.0 += seconds;
            slot.1 &= complete;
        }
        let matched = known.len();
        // One untimed case makes the whole test unknown, here as below.
        known.retain(|_, (_, complete)| *complete);
        let timed: f64 = known.values().map(|(seconds, _)| seconds).sum();

        let (mut seconds, mut counted, mut unknown) = (0.0, 0, 0);
        for id in units.ids.iter().filter(|id| !selected.contains(*id)) {
            match known.get(id.as_str()) {
                Some((s, _)) => {
                    seconds += s;
                    counted += 1;
                }
                None => unknown += 1,
            }
        }
        Skipped {
            seconds: (counted > 0 || unknown == 0).then_some(seconds),
            unknown,
            timed_tests: known.len(),
            matched,
            timed_share: (self.total > 0.0).then_some(timed / self.total),
        }
    }
}

/// The tests of one commit, by the names a JUnit report may give them.
struct Units {
    ids: BTreeSet<String>,
    /// Test file path -> id.
    paths: BTreeMap<String, String>,
    /// Go import path, or Java class -> id; `None` if several share it.
    names: HashMap<String, Option<String>>,
    /// The paths of the pytest files.
    pytest: BTreeSet<String>,
}

impl Units {
    fn new(root: &Path, tests: Vec<(String, &TestFile)>) -> Units {
        let mut units = Units {
            ids: BTreeSet::new(),
            paths: BTreeMap::new(),
            names: HashMap::new(),
            pytest: BTreeSet::new(),
        };
        let mut modules: HashMap<String, Option<String>> = HashMap::new();
        for (id, test) in tests {
            let name = match test.framework {
                Framework::GoTest => {
                    let dir = super::parent(&test.path);
                    let module = super::nearest(root, dir, "go.mod");
                    let import = modules
                        .entry(module.clone())
                        .or_insert_with(|| go_module(&root.join(&module).join("go.mod")));
                    let rel = dir.strip_prefix(&module).unwrap_or(dir);
                    let rel = rel.trim_start_matches('/');
                    import.as_ref().map(|import| match rel {
                        "" => import.clone(),
                        rel => format!("{import}/{rel}"),
                    })
                }
                Framework::JUnit => Some(super::java_class(&test.path)),
                Framework::Pytest => {
                    units.pytest.insert(test.path.clone());
                    None
                }
                _ => None,
            };
            if let Some(name) = name {
                units
                    .names
                    .entry(name)
                    .and_modify(|known| {
                        if known.as_ref() != Some(&id) {
                            *known = None;
                        }
                    })
                    .or_insert_with(|| Some(id.clone()));
            }
            units.paths.insert(test.path.clone(), id.clone());
            units.ids.insert(id);
        }
        units
    }

    /// The one test `origin` belongs to, or `None` if there is none or it
    /// can't be told apart from another.
    fn find(&self, origin: &Origin) -> Option<&str> {
        // A file the report names is the answer, even when this commit has no
        // such test: its suite may be named after another file.
        if !origin.file.is_empty() {
            let only = Origin {
                suite: origin.file.clone(),
                ..Origin::default()
            };
            return self.find(&only);
        }
        let hints = [&origin.class, &origin.suite].map(|h| h.replace('\\', "/"));
        let hints = || {
            hints
                .iter()
                .map(|h| h.trim_start_matches("./"))
                .filter(|h| !h.is_empty())
        };
        if let Some(id) = hints().find_map(|h| self.paths.get(h)) {
            return Some(id);
        }
        // pytest: `tests.test_a.TestX` is a class in `tests/test_a.py`.
        let modules: Vec<String> = dotted_files(&origin.class);
        if let Some(path) = modules.iter().find(|m| self.pytest.contains(*m)) {
            return self.paths.get(path).map(String::as_str);
        }
        for hint in [&origin.class, &origin.suite] {
            let class = hint.split('$').next().unwrap_or(hint);
            if let Some(id) = self.names.get(class) {
                return id.as_deref();
            }
        }
        // Absolute paths, and reports of a run in a subdirectory.
        for hint in hints() {
            let mut near = self
                .paths
                .iter()
                .filter(|(path, _)| ends_with_path(path, hint) || ends_with_path(hint, path));
            if let Some((_, id)) = near.next() {
                return near.next().is_none().then_some(id);
            }
        }
        for module in &modules {
            let mut near = self.pytest.iter().filter(|p| ends_with_path(p, module));
            if let Some(path) = near.next() {
                let id = self.paths.get(path).map(String::as_str);
                return id.filter(|_| near.next().is_none());
            }
        }
        None
    }
}

/// Whether `path` ends with the whole path segments of `tail`.
fn ends_with_path(path: &str, tail: &str) -> bool {
    path.strip_suffix(tail).is_some_and(|p| p.ends_with('/'))
}

/// The Python files a dotted name may live in, the longest first:
/// `a.b.C` gives `a/b/C.py`, `a/b.py`, `a.py`.
fn dotted_files(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = Some(name).filter(|n| !n.is_empty() && !n.contains(['/', ' ']));
    while let Some(module) = rest {
        out.push(format!("{}.py", module.replace('.', "/")));
        rest = module.rsplit_once('.').map(|(head, _)| head);
    }
    out
}

/// The module path a `go.mod` declares.
fn go_module(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("module"))
            .then(|| words.next())
            .flatten()
            .map(|m| m.trim_matches('"').to_string())
    })
}

/// A `time` attribute in seconds. Some writers group thousands (`1,234.5`);
/// a comma alone could be a decimal comma, so that is unknown.
fn parse_seconds(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = if text.contains('.') {
        text.replace(',', "")
    } else {
        text.to_string()
    };
    let seconds: f64 = text.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// The test cases of a JUnit XML report. A small scanner, not a validator,
/// but anything unterminated or unbalanced is an error: half a report would
/// pass for a fast suite.
fn parse_junit(text: &str) -> Result<Vec<Case>, String> {
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut cases = Vec::new();
    // Open elements, each with the origin its test cases inherit.
    let mut open: Vec<(&str, Origin)> = Vec::new();
    let mut seen_root = false;
    let until = |s: &'_ str, end: &str| -> Option<usize> { s.find(end).map(|i| i + end.len()) };
    while let Some((before, tail)) = rest.find('<').and_then(|i| rest.split_at_checked(i)) {
        if open.is_empty() && !before.trim().is_empty() {
            return Err("text outside the root element".into());
        }
        let skip = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
            .into_iter()
            .find_map(|(start, end)| Some((tail.strip_prefix(start)?, end)));
        if let Some((body, end)) = skip {
            let at = until(body, end).ok_or_else(|| format!("no closing {end}"))?;
            rest = body.get(at..).unwrap_or_default();
            continue;
        }
        if let Some(decl) = tail.strip_prefix("<!") {
            let (decl, after) = decl.split_once('>').ok_or("unterminated declaration")?;
            if decl.contains('[') || seen_root {
                return Err("unsupported document type declaration".into());
            }
            rest = after;
            continue;
        }
        if let Some(end) = tail.strip_prefix("</") {
            let (name, after) = end.split_once('>').ok_or("unterminated end tag")?;
            match open.pop() {
                Some((expected, _)) if expected == name.trim() => {}
                _ => return Err(format!("unexpected </{}>", name.trim())),
            }
            rest = after;
            continue;
        }
        let tag = open_tag(tail.strip_prefix('<').unwrap_or(tail))?;
        rest = tag.rest;
        if open.is_empty() {
            if seen_root {
                return Err("more than one root element".into());
            }
            if !matches!(tag.name, "testsuites" | "testsuite") {
                return Err(format!(
                    "the root element is <{}>, not <testsuites> or <testsuite>",
                    tag.name
                ));
            }
            seen_root = true;
        }
        let mut origin = open.last().map(|(_, o)| o.clone()).unwrap_or_default();
        match tag.name {
            "testsuite" => {
                origin.suite = tag.attr("name")?.unwrap_or_default();
                if let Some(file) = tag.attr("file")? {
                    origin.file = file;
                }
            }
            "testcase" => {
                let mut origin = origin.clone();
                origin.class = tag.attr("classname")?.unwrap_or_default();
                if let Some(file) = tag.attr("file")? {
                    origin.file = file;
                }
                cases.push(Case {
                    origin,
                    name: tag.attr("name")?.unwrap_or_default(),
                    seconds: tag.attr("time")?.as_deref().and_then(parse_seconds),
                });
            }
            _ => {}
        }
        if !tag.empty {
            open.push((tag.name, origin));
        }
    }
    if let Some((name, _)) = open.last() {
        return Err(format!("<{name}> is never closed"));
    }
    if !seen_root {
        return Err("no <testsuites> or <testsuite> element".into());
    }
    if !rest.trim().is_empty() {
        return Err("text outside the root element".into());
    }
    Ok(cases)
}

struct Tag<'a> {
    name: &'a str,
    /// Raw values, entities not decoded.
    attrs: Vec<(&'a str, &'a str)>,
    empty: bool,
    /// The text after the tag.
    rest: &'a str,
}

impl Tag<'_> {
    /// Attribute `name`, decoded. Only the ones read are checked, so a bad
    /// entity in a failure message doesn't cost the whole report.
    fn attr(&self, name: &str) -> Result<Option<String>, String> {
        let Some((_, raw)) = self.attrs.iter().find(|(n, _)| *n == name) else {
            return Ok(None);
        };
        unescape(raw)
            .map(Some)
            .ok_or_else(|| format!("bad entity in the {name} attribute of <{}>", self.name))
    }
}

/// Scan a start tag, `text` beginning right after its `<`.
fn open_tag(text: &str) -> Result<Tag<'_>, String> {
    let end = text
        .find(|c: char| c.is_whitespace() || matches!(c, '/' | '>' | '<'))
        .ok_or("unterminated tag")?;
    let (name, mut rest) = text.split_at_checked(end).ok_or("unterminated tag")?;
    if name.is_empty() {
        return Err("a tag without a name".into());
    }
    let bad = || format!("malformed <{name}> tag");
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start();
        let closed = match rest.strip_prefix("/>") {
            Some(after) => Some((true, after)),
            None => rest.strip_prefix('>').map(|after| (false, after)),
        };
        if let Some((empty, rest)) = closed {
            return Ok(Tag {
                name,
                attrs,
                empty,
                rest,
            });
        }
        let (key, after) = rest.split_once('=').ok_or_else(bad)?;
        let key = key.trim_end();
        if key.is_empty() || key.contains(|c: char| c.is_whitespace() || "<>/\"'".contains(c)) {
            return Err(bad());
        }
        let after = after.trim_start();
        let (value, after) = match after.strip_prefix('"') {
            Some(v) => v.split_once('"'),
            None => after.strip_prefix('\'').and_then(|v| v.split_once('\'')),
        }
        .ok_or_else(bad)?;
        attrs.push((key, value));
        rest = after;
    }
}

/// Decode XML's predefined and numeric entities; `None` on any other.
fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tail)) = rest.split_once('&') {
        let (entity, after) = tail.split_once(';')?;
        out.push_str(before);
        out.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = entity.strip_prefix('#')?;
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(code)?
            }
        });
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(file: &str, class: &str, suite: &str) -> Origin {
        Origin {
            file: file.into(),
            class: class.into(),
            suite: suite.into(),
        }
    }

    fn case(origin: Origin, name: &str, seconds: Option<f64>) -> Case {
        Case {
            origin,
            name: name.into(),
            seconds,
        }
    }

    #[test]
    fn junit_scanner_reads_cases() {
        let one = |o: Origin, s| vec![case(o, "t", s)];
        for (xml, want) in [
            // A `>` in a quoted attribute, both quote kinds, an XML header.
            (
                "\u{feff}<?xml version=\"1.0\"?>\n<!DOCTYPE testsuites>\n<testsuites>\
                 <testsuite name='a > b'><testcase classname=\"c\" name='t' time=\"1.5\"/>\
                 </testsuite></testsuites>\n",
                one(origin("", "c", "a > b"), Some(1.5)),
            ),
            // Entities, and a file inherited from the suite.
            (
                "<testsuite name='&lt;s&#62;&#x41;' file='a.ts'>\
                 <testcase name='t' time='2'></testcase></testsuite>",
                one(origin("a.ts", "", "<s>A"), Some(2.0)),
            ),
            // The case's own file wins; a comment, CDATA and a bad entity in
            // an attribute nobody reads hold no cases.
            (
                "<testsuite file='a.ts'><!-- <testcase name='x'/> -->\
                 <testcase name='t' file='b.ts'><failure message='&nbsp;'>\
                 <![CDATA[<testcase name='y'/></oops>]]></failure></testcase></testsuite>",
                one(origin("b.ts", "", ""), None),
            ),
            ("<testsuites/>", vec![]),
        ] {
            assert_eq!(parse_junit(xml), Ok(want), "{xml}");
        }
    }

    #[test]
    fn junit_scanner_refuses_malformed_reports() {
        for xml in [
            "",
            "not xml",
            "<html></html>",
            "<testsuites>",
            "<testsuites></testsuite>",
            "<testsuites></testsuites></testsuites>",
            "<testsuites/><testsuites/>",
            "<testsuites/>trailing",
            "<testsuites><testcase name='a</testsuites>",
            "<testsuites><testcase name=a/></testsuites>",
            "<testsuites><testcase name/></testsuites>",
            "<testsuites><testcase name='&bad;'/></testsuites>",
            "<testsuites><!-- </testsuites>",
            "<testsuites><![CDATA[ </testsuites>",
            "<testsuites",
            "<",
            "< a='é'>",
            "<!DOCTYPE t [<!ENTITY a 'b'>]><testsuites/>",
        ] {
            assert!(parse_junit(xml).is_err(), "{xml}");
        }
    }

    #[test]
    fn seconds_are_finite_and_not_negative_or_unknown() {
        for (text, want) in [
            ("0", Some(0.0)),
            (" 1.25 ", Some(1.25)),
            ("1,234.5", Some(1234.5)),
            ("1,5", None),
            ("", None),
            ("NaN", None),
            ("inf", None),
            ("-1", None),
            ("1s", None),
        ] {
            assert_eq!(parse_seconds(text), want, "{text:?}");
        }
    }

    #[test]
    fn durations_add_up_within_a_report_and_take_the_slowest_across() {
        let a = || origin("a.ts", "", "");
        let b = || origin("b.ts", "", "");
        let d = Durations::new(vec![
            vec![
                case(a(), "x", Some(1.0)),
                case(a(), "x", Some(2.0)),
                case(b(), "y", None),
            ],
            vec![case(a(), "x", Some(2.5)), case(b(), "y", Some(4.0))],
        ]);
        assert_eq!(d.origins[&a()], (3.0, true));
        // Untimed in one run, timed in the other.
        assert_eq!(d.origins[&b()], (4.0, true));
        assert_eq!(d.total, 7.0);
        // One untimed case makes the whole file unknown.
        let d = Durations::new(vec![vec![case(a(), "x", Some(1.0)), case(a(), "z", None)]]);
        assert_eq!(d.origins[&a()], (1.0, false));
    }

    #[test]
    fn cases_are_matched_to_the_one_test_they_name() {
        let dir = crate::test_support::TempDir::new("history-units");
        std::fs::write(dir.join("go.mod"), "// x\nmodule ex.com/m // y\n").unwrap();
        let tests: Vec<TestFile> = [
            ("web/src/a.test.ts", Framework::Vitest),
            ("web/x/b.test.ts", Framework::Jest),
            ("api/x/b.test.ts", Framework::Jest),
            ("tests/test_a.py", Framework::Pytest),
            ("svc/tests/test_b.py", Framework::Pytest),
            ("calc/calc_test.go", Framework::GoTest),
            ("calc/more_test.go", Framework::GoTest),
            ("root_test.go", Framework::GoTest),
            ("app/src/test/java/a/b/CTest.java", Framework::JUnit),
            ("p/src/test/java/a/DTest.java", Framework::JUnit),
            ("q/src/test/java/a/DTest.java", Framework::JUnit),
            ("src/lib.rs", Framework::CargoTest),
        ]
        .into_iter()
        .map(|(path, framework)| TestFile {
            path: path.into(),
            framework,
        })
        .collect();
        let ids = tests.iter().map(|t| (test_id(&dir, t), t)).collect();
        let units = Units::new(&dir, ids);
        for (file, class, suite, want) in [
            // Vitest and jest: a path in any of the three.
            ("web/src/a.test.ts", "", "", Some("web/src/a.test.ts")),
            ("", "./web/src/a.test.ts", "", Some("web/src/a.test.ts")),
            ("", "", "web\\src\\a.test.ts", Some("web/src/a.test.ts")),
            // Run in `web/`, or an absolute path of another machine.
            ("src/a.test.ts", "", "", Some("web/src/a.test.ts")),
            ("/ci/web/src/a.test.ts", "", "", Some("web/src/a.test.ts")),
            ("x/b.test.ts", "", "", None),
            ("rc/a.test.ts", "", "", None),
            // pytest.
            ("", "tests.test_a", "pytest", Some("tests/test_a.py")),
            ("", "tests.test_a.TestX", "pytest", Some("tests/test_a.py")),
            ("", "tests.test_b.TestX", "", Some("svc/tests/test_b.py")),
            // Go: a package, whatever its number of files.
            ("", "calc", "ex.com/m/calc", Some("./calc")),
            ("", "ex.com/m", "", Some(".")),
            // Java, with a nested class, and a class two modules have.
            (
                "",
                "a.b.CTest$Inner",
                "",
                Some("app/src/test/java/a/b/CTest.java"),
            ),
            ("", "a.DTest", "", None),
            // A Rust unit test names no file.
            ("", "mycrate", "mycrate", None),
            ("", "", "", None),
        ] {
            let got = units.find(&origin(file, class, suite));
            assert_eq!(got, want, "{file:?} {class:?} {suite:?}");
        }
    }

    #[test]
    fn median_and_mean() {
        for (values, mid, avg) in [
            (&[][..], None, None),
            (&[3.0][..], Some(3.0), Some(3.0)),
            (&[9.0, 0.0, 3.0][..], Some(3.0), Some(4.0)),
            (&[8.0, 0.0, 1.0, 3.0][..], Some(2.0), Some(3.0)),
        ] {
            assert_eq!(median(values), mid, "{values:?}");
            assert_eq!(mean(values), avg, "{values:?}");
        }
    }

    #[test]
    fn code_spans_hold_any_text() {
        for (text, want) in [
            ("@scope/x", "`@scope/x`"),
            ("a\nb\tc\u{1b}[0m", "`a b c [0m`"),
            ("a`b``c", "```a`b``c```"),
            ("`a", "`` `a ``"),
        ] {
            assert_eq!(code(text), want, "{text:?}");
        }
    }

    fn full(reason: &str, unmapped: &[&str]) -> Row {
        Row {
            commit: "c".repeat(40),
            base: Some("b".repeat(40)),
            outcome: Ok(Replayed {
                mode: Mode::Full,
                reason: Some(reason.into()),
                unmapped: unmapped.iter().map(|p| p.to_string()).collect(),
                selected: 2,
                total: 2,
                seconds: None,
            }),
        }
    }

    #[test]
    fn shares_without_a_total_are_none() {
        for (selected, total, want) in [(0, 0, None), (1, 2, Some(0.5))] {
            let mut row = full("r", &[]);
            let Ok(r) = &mut row.outcome else {
                unreachable!("`full` is a replayed commit");
            };
            (r.selected, r.total) = (selected, total);
            assert_eq!(r.share(), want, "{selected} of {total}");
        }

        let dir = crate::test_support::TempDir::new("history-no-durations");
        let units = Units::new(&dir, vec![]);
        let skipped = Durations::new(vec![]).skipped(&units, &BTreeSet::new());
        assert_eq!(skipped.timed_share, None);
    }

    #[test]
    fn seconds_are_averaged_over_the_commits_that_have_them() {
        let timed = |seconds, unknown, share| {
            let mut row = full("r", &[]);
            if let Ok(r) = &mut row.outcome {
                r.seconds = Some(Skipped {
                    seconds,
                    unknown,
                    timed_tests: 1,
                    matched: 1,
                    timed_share: Some(share),
                });
            }
            row
        };
        let mut report = Report {
            requested: 3,
            shallow: false,
            timed: true,
            rows: vec![
                timed(None, 2, 0.1),
                timed(Some(6.0), 0, 0.5),
                timed(Some(2.0), 0, 0.9),
            ],
        };
        let summary = &report.json()["summary"];
        assert_eq!(summary["median_skipped_seconds"], 4.0);
        assert_eq!(summary["mean_skipped_seconds"], 4.0);
        assert_eq!(summary["unknown_seconds_commits"], 1);
        // The median, not the newest commit's.
        assert_eq!(summary["timed_share"], 0.5);
        let text = report.markdown();
        assert!(text.contains("Median 4.0 s of tests skipped"), "{text}");
        assert!(text.contains("- 1 commit left out of the seconds"));
        assert!(text.contains("| unknown | 2 |"), "{text}");
        assert!(text.contains("| 6.0 s | 0 |"), "{text}");
        assert!(!text.contains("at least"), "{text}");

        // One lower bound among them makes the averages lower bounds.
        report.rows.push(timed(Some(1.0), 1, 0.5));
        let text = report.markdown();
        assert!(text.contains("Median at least 2.0 s"), "{text}");
        assert!(text.contains("(mean at least 3.0 s)"), "{text}");
        assert!(text.contains("| at least 1.0 s | 1 |"), "{text}");
    }

    #[test]
    fn report_ranks_reasons_and_escapes_table_cells() {
        let mut report = Report {
            requested: 4,
            shallow: false,
            timed: false,
            rows: vec![
                full("outside: a|b, z", &["a|b", "z"]),
                full("outside: z", &["z"]),
                full("changed code reaches no test", &[]),
                full("outside: m", &["m"]),
            ],
        };
        let path = |p: &str| format!("changed path outside the test map: {p}");
        assert_eq!(
            report.top_reasons(),
            [
                (path("z"), 2),
                ("changed code reaches no test".to_string(), 1),
                (path("a|b"), 1),
            ]
        );
        let text = report.markdown();
        assert!(text.contains("| `outside: a\\|b, z` |\n"), "{text}");
        assert!(text.contains(&format!("  - `{}`: 1 commit\n", path("a|b"))));

        // A commit without tests is in neither average.
        if let Some(Ok(r)) = report.rows.first_mut().map(|r| &mut r.outcome) {
            (r.selected, r.total) = (0, 0);
            r.seconds = Some(Skipped {
                seconds: Some(0.0),
                unknown: 0,
                timed_tests: 0,
                matched: 0,
                timed_share: None,
            });
        }
        assert_eq!(report.shares().len(), 3);
        assert_eq!(report.seconds(), []);

        // Nothing to average: null, never NaN.
        report.rows = vec![Row {
            commit: "c".into(),
            base: None,
            outcome: Err("why".into()),
        }];
        let summary = &report.json()["summary"];
        assert_eq!(summary["median_share"], Value::Null);
        assert_eq!(summary["mean_share"], Value::Null);
        assert!(report.markdown().contains("**Median: no data**"));
    }
}
