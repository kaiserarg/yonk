//! `yonk verify --history N`: replay the last N first-parent commits of
//! `HEAD` and report how many tests each would have run (bead
//! `yonk-z9wn5.1`). Runs no test, unless asked to with `--run-skipped`.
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
//! average. The worktree is removed by a drop guard: after an error, a panic,
//! Ctrl-C, SIGTERM or SIGHUP, but not after SIGKILL, which ends the process at
//! once. What that leaves behind is one `yonk-history-*` folder in the temp
//! dir; `git worktree remove --force` takes it away.
//!
//! Durations (`--junit`) are those of the given reports, matched to the test
//! files of each commit. Whatever can't be matched to exactly one test file
//! is unknown, never zero: a commit that skips only such tests has no seconds.
//!
//! `--run-skipped` (bead `yonk-dr33y`) also runs, in the temporary worktree,
//! the tests each commit's selection leaves out. One that fails there and
//! passes on the parent (in a second, fresh worktree) is a miss of the
//! selection; one that fails on both is reported apart. Both are told by the
//! runner's own report of each test case, never by the exit code alone: a file
//! that skips itself passes no test, and an old failure must not hide a new
//! one beside it. Whatever gives no clear answer (no runner, a build error, no
//! test collected) is listed as not run, with the reason, and never counts as
//! a pass. The same goes for a commit that can't be replayed, such as the
//! boundary of a shallow clone, whose parent is not known: it is an error. A
//! real root commit is not: it has no parent, so there is no selection that
//! could skip a test, and the report says so. A flaky test can look like a
//! miss. Nothing is written to the flaky history.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use yonk_core::verify::{Framework, TestFile, TestMap};

use super::{test_id, Mode, Plan, RunCmd};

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

pub(super) fn run(n: u32, junit: &[PathBuf], as_json: bool, run_skipped: bool) -> Result<ExitCode> {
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
    let opts = Options {
        durations: durations.as_ref(),
        run_skipped,
        cancel: &cancel,
    };
    let rows = replay_all(&root, &commits, shallow, &opts)?;
    let report = Report {
        requested: n,
        shallow,
        timed: durations.is_some(),
        run_skipped,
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
    Ok(if report.skipped_totals().is_clean() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

// ---------------------------------------------------------------------------
// Replay.

/// What every commit of one run is replayed with.
struct Options<'a> {
    durations: Option<&'a Durations>,
    /// `--run-skipped`: also run the tests the selection leaves out.
    run_skipped: bool,
    cancel: &'a AtomicBool,
}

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
    opts: &Options,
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
                let replayed = replay(root, &mut worktree, base, commit, opts);
                if replayed.is_err() {
                    // Whatever the failure left behind goes with the worktree.
                    worktree = None;
                }
                replayed.map_err(|e| one_line(&format!("{e:#}")))
            }
        };
        // Before the outcome is kept: Ctrl-C also kills the git child, and
        // that is no fault of the commit.
        check(opts.cancel)?;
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
    opts: &Options,
) -> Result<Replayed> {
    let cancel = opts.cancel;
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
    checkout(dir, commit)?;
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
    let seconds = opts.durations.map(|d| {
        let tests = map.tests();
        let ids = tests.iter().map(|t| (test_id(dir, t), t)).collect();
        let selected = plan.tests.iter().map(|t| test_id(dir, t)).collect();
        d.skipped(&Units::new(dir, ids), &selected)
    });
    let tests = if opts.run_skipped {
        let units = skipped_units(dir, map.tests(), &plan);
        let ran = run_skipped(root, worktree, base, &units, &plan.tests, cancel);
        if !units.is_empty() {
            // Tests leave files behind that could change the next commit's.
            *worktree = None;
        }
        // Before an error is kept: Ctrl-C is no fault of the commit.
        check(cancel)?;
        Some(ran.map_err(|e| one_line(&format!("{e:#}"))))
    } else {
        None
    };
    Ok(Replayed {
        mode: plan.mode,
        selected: plan.tests.len(),
        total: plan.total_tests,
        reason: plan.reason,
        unmapped: plan.unmapped,
        seconds,
        tests,
    })
}

/// Check out `commit` in the temporary worktree `dir`.
fn checkout(dir: &Path, commit: &str) -> Result<()> {
    let args = [
        "checkout",
        "--quiet",
        "--force",
        "--detach",
        "--no-recurse-submodules",
        commit,
    ];
    git(dir, &args).map(drop)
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
// Skipped tests (`--run-skipped`).

/// How the tests one commit's selection skips ended.
#[derive(Debug, Default, PartialEq)]
struct SkippedRun {
    /// Skipped tests with a result: they passed, or are in `missed` or
    /// `failed_before`.
    ran: usize,
    /// They fail on the commit and not on its parent.
    missed: Vec<Failure>,
    /// They fail on the parent too. A test file can be here and in `missed`,
    /// with different cases.
    failed_before: Vec<Failure>,
    /// Test and reason: no clear result, which is never a pass.
    not_run: Vec<(String, String)>,
}

/// A failing test file (or Go package, or crate).
#[derive(Debug, PartialEq)]
struct Failure {
    test: String,
    /// Its failing test cases; empty if it broke before any could run.
    cases: Vec<String>,
}

/// The end of one unit in one run.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Pass,
    /// At least one of its test cases failed.
    Failed(Cases),
    /// The runner is content, but reports no test case that ran.
    NoTest,
    /// It failed, and nothing shows that a test did; the reason.
    Broken(String),
}

/// The test cases of one unit that ran, by name.
#[derive(Debug, Clone, Default, PartialEq)]
struct Cases {
    /// How often each name passed and failed: names can repeat.
    counts: BTreeMap<String, (usize, usize)>,
    /// Some cases may be missing: the run stopped early, or part of the file
    /// failed outside any test.
    partial: bool,
}

impl Cases {
    fn add(&mut self, name: String, passed: usize, failed: usize) {
        let slot = self.counts.entry(name).or_default();
        slot.0 += passed;
        slot.1 += failed;
    }

    fn failing(&self) -> impl Iterator<Item = (&String, usize)> {
        let failed = self
            .counts
            .iter()
            .map(|(name, (_, failed))| (name, *failed));
        failed.filter(|(_, failed)| *failed > 0)
    }

    fn failing_names(&self) -> Vec<String> {
        self.failing().map(|(name, _)| name.clone()).collect()
    }
}

/// What a commit's outcome and its parent's say together. More than one can
/// hold for a unit with several test cases.
#[derive(Debug, Default, PartialEq)]
struct Verdict {
    missed: Option<Vec<String>>,
    failed_before: Option<Vec<String>>,
    not_run: Option<String>,
}

const NO_TEST: &str = "no test is known to have run";
const TOGETHER: &str = "fails only together with others";
const UNCLEAR: &str = "fails on the parent too, and a new failure can't be ruled out";

/// `before` is `None` if the parent has none of the test's files.
fn verdict(commit: Outcome, before: Option<Outcome>) -> Verdict {
    let not_run = |why: String| Verdict {
        not_run: Some(why),
        ..Verdict::default()
    };
    let missed = |cases| Verdict {
        missed: Some(cases),
        ..Verdict::default()
    };
    match (commit, before) {
        (Outcome::Pass, _) => not_run("it did not fail".to_string()),
        (Outcome::NoTest, _) => not_run(NO_TEST.to_string()),
        (Outcome::Broken(_), Some(Outcome::Pass)) => missed(Vec::new()),
        (Outcome::Broken(why), _) => not_run(why),
        (Outcome::Failed(now), None | Some(Outcome::Pass)) => missed(now.failing_names()),
        (Outcome::Failed(now), Some(Outcome::Failed(old))) => compare(&now, &old),
        (Outcome::Failed(_), Some(Outcome::NoTest)) => {
            not_run(format!("fails, but the parent can't be tested: {NO_TEST}"))
        }
        (Outcome::Failed(_), Some(Outcome::Broken(why))) => {
            not_run(format!("fails, but the parent can't be tested: {why}"))
        }
    }
}

/// Tell the failures of `now` that `old` has too from the new ones.
fn compare(now: &Cases, old: &Cases) -> Verdict {
    let (mut missed, mut before) = (Vec::new(), Vec::new());
    let mut unclear = now.partial;
    for (name, failed) in now.failing() {
        match old.counts.get(name) {
            Some((0, was)) if *was >= failed => before.push(name.clone()),
            Some((passed, 0)) if *passed > 0 => missed.push(name.clone()),
            // New on the commit, unless the parent just never got to it.
            None if !old.partial => missed.push(name.clone()),
            _ => unclear = true,
        }
    }
    Verdict {
        missed: (!missed.is_empty()).then_some(missed),
        failed_before: (!before.is_empty()).then_some(before),
        not_run: unclear.then(|| UNCLEAR.to_string()),
    }
}

/// The smallest piece of a test suite that is run and reported by itself.
#[derive(Debug, PartialEq)]
struct Unit {
    framework: Framework,
    id: String,
    files: Vec<TestFile>,
}

/// The unit `test` belongs to: its [`test_id`], or for Rust unit tests their
/// crate, because only a bare `cargo test` runs them.
fn unit_id(dir: &Path, test: &TestFile) -> String {
    if test.framework == Framework::CargoTest {
        let krate = crate_dir(dir, test);
        let rel = test.path.strip_prefix(&krate).unwrap_or(&test.path);
        if super::cargo_test_target(rel.trim_start_matches('/')).is_empty() {
            let krate = if krate.is_empty() { "." } else { &krate };
            return format!("{krate} (cargo test)");
        }
    }
    test_id(dir, test)
}

fn crate_dir(dir: &Path, test: &TestFile) -> String {
    super::nearest(dir, super::parent(&test.path), "Cargo.toml")
}

/// The tests of `all` that `plan` doesn't run, ordered by framework. Whole
/// files are compared, not ids: a Go package can be half selected.
fn skipped_units(dir: &Path, all: Vec<TestFile>, plan: &Plan) -> Vec<Unit> {
    if plan.mode == Mode::Full {
        return Vec::new();
    }
    let selected: BTreeSet<&TestFile> = plan.tests.iter().collect();
    let cmds = super::commands(dir, plan);
    let mut units: BTreeMap<(Framework, String), Vec<TestFile>> = BTreeMap::new();
    for test in all {
        if !selected.contains(&test) && !cmds.iter().any(|c| runs_too(dir, c, &test)) {
            let key = (test.framework, unit_id(dir, &test));
            units.entry(key).or_default().push(test);
        }
    }
    units
        .into_iter()
        .map(|((framework, id), files)| Unit {
            framework,
            id,
            files,
        })
        .collect()
}

/// Whether `cmd` runs `test` whether it was asked to or not, because it runs
/// a whole Go package or Rust crate.
fn runs_too(dir: &Path, cmd: &RunCmd, test: &TestFile) -> bool {
    match test.framework {
        Framework::GoTest => {
            cmd.program == "go" && cmd.funcs.is_empty() && cmd.tests.contains(&test_id(dir, test))
        }
        Framework::CargoTest => {
            cmd.program == "cargo" && cmd.args == ["test"] && cmd.dir == crate_dir(dir, test)
        }
        _ => false,
    }
}

/// The commands that run `files` and as little else as possible.
fn commands_for(dir: &Path, files: Vec<TestFile>) -> Vec<RunCmd> {
    let plan = Plan {
        base: String::new(),
        mode: Mode::Selected,
        reason: None,
        changed: Vec::new(),
        unmapped: Vec::new(),
        total_tests: files.len(),
        tests: files,
    };
    super::commands(dir, &plan)
}

/// Whether `outcome` is surely a failure of `unit` itself, even if its command
/// runs selected tests too. Cargo names the program each test case belongs to
/// ([`cargo_cases`]), so a failed case is proof; a build error is not. Go
/// names only the package, which a selected test file can share.
fn attributed(unit: &Unit, outcome: &Outcome) -> bool {
    unit.framework == Framework::CargoTest && matches!(outcome, Outcome::Failed(_))
}

/// Run `units` on the commit checked out in `worktree`, and those that don't
/// pass on its parent `base` too, in a new worktree: files a test run leaves
/// behind (a stale `.pyc`) could make the second run pass.
fn run_skipped(
    root: &Path,
    worktree: &mut Option<TempWorktree>,
    base: &str,
    units: &[Unit],
    selected: &[TestFile],
    cancel: &AtomicBool,
) -> Result<SkippedRun> {
    let mut out = SkippedRun::default();
    if units.is_empty() {
        return Ok(out);
    }
    let dir = &worktree.as_ref().context("no temporary worktree")?.dir;
    let mut bad: Vec<(&Unit, Outcome)> = Vec::new();
    // Per framework, so an id names one unit.
    for group in units.chunk_by(|a, b| a.framework == b.framework) {
        let files = group.iter().flat_map(|u| u.files.iter().cloned()).collect();
        for cmd in commands_for(dir, files) {
            let in_cmd = |u: &&Unit| u.files.iter().any(|t| cmd.tests.contains(&test_id(dir, t)));
            let own: Vec<&Unit> = group.iter().filter(in_cmd).collect();
            let outcomes = run_cmd(dir, &cmd, &own, cancel)?;
            let mut open = Vec::new();
            for (unit, outcome) in own.iter().copied().zip(outcomes) {
                match outcome {
                    Outcome::Pass => out.ran += 1,
                    Outcome::NoTest => out.not_run.push((unit.id.clone(), NO_TEST.to_string())),
                    outcome => open.push((unit, outcome)),
                }
            }
            if open.is_empty() {
                continue;
            }
            let mut alone = Vec::new();
            for (unit, together) in open {
                if own.len() == 1 {
                    alone.push((unit, together));
                    continue;
                }
                let outcome = run_alone(dir, unit, cancel)?;
                if outcome == Outcome::Pass && matches!(together, Outcome::Failed(_)) {
                    out.not_run.push((unit.id.clone(), TOGETHER.to_string()));
                } else {
                    alone.push((unit, outcome));
                }
            }
            if alone.is_empty() {
                continue;
            }
            if alone.iter().all(|(_, o)| *o == Outcome::Pass) {
                let ids: Vec<String> = alone.iter().map(|(u, _)| u.id.clone()).collect();
                out.not_run
                    .push((super::preview(&ids), TOGETHER.to_string()));
                continue;
            }
            for (unit, outcome) in alone {
                if outcome == Outcome::Pass {
                    out.ran += 1;
                } else if outcome == Outcome::NoTest {
                    out.not_run.push((unit.id.clone(), NO_TEST.to_string()));
                } else if !attributed(unit, &outcome)
                    && commands_for(dir, unit.files.clone())
                        .iter()
                        .any(|c| selected.iter().any(|t| runs_too(dir, c, t)))
                {
                    let why = "fails, but can't tell it from the selected tests";
                    out.not_run.push((unit.id.clone(), why.to_string()));
                } else {
                    bad.push((unit, outcome));
                }
            }
        }
    }
    if bad.is_empty() {
        return Ok(out);
    }

    *worktree = None;
    let dir = &worktree.insert(TempWorktree::add(root)?).dir;
    checkout(dir, base).context("checking out the parent")?;
    for (unit, outcome) in bad {
        let there = |t: &&TestFile| dir.join(&t.path).is_file();
        let files: Vec<TestFile> = unit.files.iter().filter(there).cloned().collect();
        let before = if files.is_empty() {
            None
        } else {
            let there = Unit {
                framework: unit.framework,
                id: unit.id.clone(),
                files,
            };
            Some(run_alone(dir, &there, cancel)?)
        };
        let verdict = verdict(outcome, before);
        if verdict.missed.is_some() || verdict.failed_before.is_some() {
            out.ran += 1;
        }
        let failure = |cases| Failure {
            test: unit.id.clone(),
            cases,
        };
        out.missed.extend(verdict.missed.map(failure));
        out.failed_before.extend(verdict.failed_before.map(failure));
        let not_run = verdict.not_run.map(|why| (unit.id.clone(), why));
        out.not_run.extend(not_run);
    }
    Ok(out)
}

/// Run one unit by itself.
fn run_alone(dir: &Path, unit: &Unit, cancel: &AtomicBool) -> Result<Outcome> {
    let cmds = commands_for(dir, unit.files.clone());
    let [cmd] = &cmds[..] else {
        return Ok(Outcome::Broken("no single command runs it".to_string()));
    };
    let outcome = run_cmd(dir, cmd, &[unit], cancel)?.pop();
    outcome.context("no outcome for a test")
}

/// Run `cmd` in the worktree `dir`; the outcome of each of `units`, in order.
/// An error means Yonk itself failed, or was interrupted; a runner that can't
/// start is [`Outcome::Broken`].
fn run_cmd(dir: &Path, cmd: &RunCmd, units: &[&Unit], cancel: &AtomicBool) -> Result<Vec<Outcome>> {
    check(cancel)?;
    // A file, not pipes: a process the tests leave behind would keep a pipe
    // open, and reading it would never end.
    let log = Scratch::create(dir, ".log")?;
    let report = Scratch::create(dir, ".report")?;
    let run_dir = dir.join(&cmd.dir);
    if is_java(cmd) {
        // An earlier run's report must not speak for this one.
        for old in java_reports(&run_dir) {
            std::fs::remove_file(&old).with_context(|| format!("removing {}", old.display()))?;
        }
    }
    let mut command = Command::new(&cmd.program);
    command
        .args(reporting_args(cmd, &report.path)?)
        .current_dir(&run_dir)
        // Shared build output could be that of the user's own checkout.
        .env_remove("CARGO_TARGET_DIR")
        // `cargo_cases` reads its headings.
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_TERM_QUIET", "false")
        .stdin(Stdio::null())
        .stdout(log.file.try_clone().context("opening the test log")?)
        .stderr(log.file.try_clone().context("opening the test log")?);
    if cmd.program == "pytest" {
        // First on the path: an editable install would test the user's
        // checkout instead of this one.
        let src = Some(dir.join("src")).filter(|src| src.is_dir());
        let old = std::env::var_os("PYTHONPATH").unwrap_or_default();
        let old = std::env::split_paths(&old).filter(|p| !p.as_os_str().is_empty());
        let paths = src.into_iter().chain([dir.to_path_buf()]).chain(old);
        let paths = std::env::join_paths(paths).context("setting PYTHONPATH")?;
        command.env("PYTHONPATH", paths);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let e = super::not_started(&cmd.program, e);
            let broken = Outcome::Broken(one_line(&format!("{e:#}")));
            return Ok(vec![broken; units.len()]);
        }
    };
    let status = wait(&mut child, cancel);
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = status?;
    // Ctrl-C reaches the runner too, and that is no result.
    check(cancel)?;
    let text = log.read()?;
    let cases = match cmd.program.as_str() {
        "go" => go_cases(dir, units, &text),
        "cargo" => cargo_cases(dir, units, &text),
        "npx" => json_cases(dir, units, &report.read()?),
        "pytest" | "bun" => junit_cases(dir, cmd, units, &[report.read()?]),
        _ => {
            let reports: Vec<String> = java_reports(&run_dir)
                .iter()
                .filter_map(|path| std::fs::read(path).ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .collect();
            junit_cases(dir, cmd, units, &reports)
        }
    };
    let (code, status) = (status.code(), status.to_string());
    Ok(cases
        .into_iter()
        .map(|cases| classify(cmd, code, &status, &text, cases))
        .collect())
}

/// The arguments of `cmd` with those that make it report every test case,
/// into the file `report` if it can, and not stop at the first failure.
fn reporting_args(cmd: &RunCmd, report: &Path) -> Result<Vec<String>> {
    let report = report.to_str().context("the temp dir is not UTF-8")?;
    let vitest = cmd.args.iter().any(|a| a == "vitest");
    let (at, extra) = match cmd.program.as_str() {
        "pytest" => (
            0,
            vec![
                // The family that names each case's file.
                "-o".to_string(),
                "junit_family=xunit1".to_string(),
                "--maxfail=0".to_string(),
                format!("--junitxml={report}"),
            ],
        ),
        "go" => (1, vec!["-json".to_string()]),
        "cargo" => (1, vec!["--no-fail-fast".to_string()]),
        "bun" => (
            1,
            vec![
                "--reporter=junit".to_string(),
                format!("--reporter-outfile={report}"),
            ],
        ),
        // After `--no-install vitest run` and `--no-install jest`.
        "npx" if vitest => (
            3,
            vec![
                "--bail=0".to_string(),
                "--reporter=json".to_string(),
                format!("--outputFile={report}"),
            ],
        ),
        "npx" => (
            2,
            vec!["--json".to_string(), format!("--outputFile={report}")],
        ),
        _ => (0, Vec::new()),
    };
    let mut args = cmd.args.clone();
    let at = at.min(args.len());
    args.splice(at..at, extra);
    Ok(args)
}

fn wait(child: &mut Child, cancel: &AtomicBool) -> Result<std::process::ExitStatus> {
    loop {
        if let Some(status) = child.try_wait().context("waiting for the tests")? {
            return Ok(status);
        }
        check(cancel)?;
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What the exit `code` of `cmd` and one unit's test `cases` say. Neither a
/// pass nor a failure counts without a test case that shows it: runners also
/// succeed when every test is skipped, and fail when they can't build.
fn classify(cmd: &RunCmd, code: Option<i32>, status: &str, log: &str, cases: Cases) -> Outcome {
    // Whatever the exit code: a build can be told to ignore failures.
    if cases.failing().next().is_some() {
        return Outcome::Failed(cases);
    }
    // Cargo runs each target by itself, so another's failure says nothing.
    let own = cmd.program == "cargo" && !cases.partial && !cases.counts.is_empty();
    if code == Some(0) || own {
        return if cases.counts.is_empty() {
            Outcome::NoTest
        } else {
            Outcome::Pass
        };
    }
    if cmd.program == "pytest" && code == Some(5) {
        return Outcome::NoTest;
    }
    let text;
    let log = if cmd.program == "go" {
        text = go_output(log);
        &text
    } else {
        log
    };
    let last = log.lines().rev().map(one_line).find(|l| !l.is_empty());
    let last: String = last.unwrap_or_default().chars().take(200).collect();
    let mut why = format!("{} ended with {status}", cmd.program);
    if !last.is_empty() {
        why.push_str(&format!(": {last}"));
    }
    Outcome::Broken(why)
}

/// Sorts the test cases of one run by the unit they belong to.
struct Sorter {
    known: Units,
    ids: Vec<String>,
    cases: Vec<Cases>,
}

impl Sorter {
    fn new(dir: &Path, units: &[&Unit]) -> Sorter {
        let files = units.iter().flat_map(|u| &u.files);
        Sorter {
            known: Units::new(dir, files.map(|t| (test_id(dir, t), t)).collect()),
            ids: units.iter().map(|u| u.id.clone()).collect(),
            cases: vec![Cases::default(); units.len()],
        }
    }

    /// The cases of the unit `origin` belongs to, if that is certain.
    fn of(&mut self, origin: &Origin) -> Option<&mut Cases> {
        let id = self.known.find(origin)?;
        let at = self.ids.iter().position(|i| i == id)?;
        self.cases.get_mut(at)
    }
}

/// Pytest, Bun, Maven and Gradle.
fn junit_cases(dir: &Path, cmd: &RunCmd, units: &[&Unit], reports: &[String]) -> Vec<Cases> {
    let mut sorter = Sorter::new(dir, units);
    let mut stray = false;
    // A report that can't be read shows nothing, so nothing passes by it.
    for case in reports
        .iter()
        .flat_map(|r| parse_junit(r).unwrap_or_default())
    {
        let mut origin = case.origin;
        if cmd.program == "bun" && !cmd.dir.is_empty() {
            for path in [&mut origin.file, &mut origin.suite] {
                if !path.is_empty() {
                    *path = format!("{}/{path}", cmd.dir);
                }
            }
        }
        // Pytest's entry for a file it can't import: its cases are unknown.
        let whole_file = cmd.program == "pytest" && origin.class.is_empty() && case.failures > 0;
        let Some(cases) = sorter.of(&origin) else {
            stray |= case.failures > 0;
            continue;
        };
        if whole_file {
            cases.partial = true;
        } else if case.failures > 0 || !case.skipped {
            let name = match origin.class.as_str() {
                "" => case.name,
                class => format!("{class}::{}", case.name),
            };
            cases.add(name, usize::from(case.failures == 0), case.failures);
        }
    }
    for cases in &mut sorter.cases {
        // It could be the failure of any of them.
        cases.partial |= stray;
    }
    sorter.cases
}

/// The JSON report of Jest, which Vitest writes too.
fn json_cases(dir: &Path, units: &[&Unit], report: &str) -> Vec<Cases> {
    let mut sorter = Sorter::new(dir, units);
    let doc: Value = serde_json::from_str(report).unwrap_or_default();
    for file in doc["testResults"].as_array().into_iter().flatten() {
        let path = Path::new(file["name"].as_str().unwrap_or_default());
        let path = path.strip_prefix(dir).unwrap_or(path).to_string_lossy();
        let origin = Origin {
            file: path.replace('\\', "/"),
            ..Origin::default()
        };
        let Some(cases) = sorter.of(&origin) else {
            continue;
        };
        let results = file["assertionResults"].as_array();
        for result in results.into_iter().flatten() {
            let name = || result["fullName"].as_str().unwrap_or_default().to_string();
            match result["status"].as_str() {
                Some("passed") => cases.add(name(), 1, 0),
                Some("failed") => cases.add(name(), 0, 1),
                _ => {}
            }
        }
        // An error outside any test. Jest's message also lists the failed
        // tests; Vitest's is empty for those.
        let message = file["message"].as_str().unwrap_or_default();
        let jest = message.trim_start().starts_with('\u{25cf}');
        cases.partial |= if jest {
            message.contains("Test suite failed to run")
        } else {
            !message.is_empty()
        };
    }
    sorter.cases
}

/// The events of `go test -json`, and whatever else is in the log.
fn go_events(log: &str) -> impl Iterator<Item = Result<Value, &str>> {
    log.lines().map(|line| {
        let event = serde_json::from_str::<Value>(line).ok();
        event.filter(Value::is_object).ok_or(line)
    })
}

/// What `go test` would have printed without `-json`.
fn go_output(log: &str) -> String {
    go_events(log)
        .map(|event| match event {
            Ok(event) => event["Output"].as_str().unwrap_or_default().to_string(),
            Err(line) => format!("{line}\n"),
        })
        .collect()
}

fn go_cases(dir: &Path, units: &[&Unit], log: &str) -> Vec<Cases> {
    let mut sorter = Sorter::new(dir, units);
    for cases in &mut sorter.cases {
        cases.partial = true;
    }
    for event in go_events(log).filter_map(Result::ok) {
        let origin = Origin {
            class: event["Package"].as_str().unwrap_or_default().to_string(),
            ..Origin::default()
        };
        let Some(cases) = sorter.of(&origin) else {
            continue;
        };
        match (event["Action"].as_str(), event["Test"].as_str()) {
            (Some("pass"), Some(test)) => cases.add(test.to_string(), 1, 0),
            (Some("fail"), Some(test)) => cases.add(test.to_string(), 0, 1),
            // The test program prints this once every test has ended: not
            // after a panic, a timeout or `os.Exit`.
            (Some("output"), None) if event["Output"] == "FAIL\n" => cases.partial = false,
            _ => {}
        }
    }
    sorter.cases
}

/// From Cargo's heading of each test program and libtest's line per test. A
/// crate's unit tests are those of its unit test programs and doc tests.
fn cargo_cases(dir: &Path, units: &[&Unit], log: &str) -> Vec<Cases> {
    // The `--test` target of each unit; empty for a crate's unit tests.
    let targets: Vec<String> = units
        .iter()
        .map(|unit| {
            unit.files.first().map_or_else(String::new, |test| {
                let krate = crate_dir(dir, test);
                let rel = test.path.strip_prefix(&krate).unwrap_or(&test.path);
                super::cargo_test_target(rel.trim_start_matches('/'))
            })
        })
        .collect();
    let mut all = vec![Cases::default(); units.len()];
    // Tests announced and not yet listed, per unit.
    let mut due = vec![0i64; units.len()];
    let mut seen = BTreeSet::new();
    let mut twice = BTreeSet::new();
    let mut current: Option<(usize, &str)> = None;
    let mut listing = false;
    for line in log.lines() {
        let doc = line.strip_prefix("   Doc-tests ");
        if let Some(program) = doc.or_else(|| line.strip_prefix("     Running ")) {
            let source = program.split(" (").next().unwrap_or(program);
            let unit_tests = doc.is_some() || source.starts_with("unittests");
            let target = super::cargo_test_target(source);
            let at = targets.iter().position(|t| {
                if unit_tests {
                    t.is_empty()
                } else {
                    !t.is_empty() && *t == target
                }
            });
            if !seen.insert(source) {
                // Several packages in one run: whose tests these are is unknown.
                twice.extend(at);
            }
            current = at.map(|at| (at, source));
            listing = false;
            continue;
        }
        let Some((at, source)) = current else {
            continue;
        };
        let mut words = line.split(' ');
        if let (Some("running"), Some(Ok(n)), Some("test" | "tests"), None) = (
            words.next(),
            words.next().map(str::parse::<i64>),
            words.next(),
            words.next(),
        ) {
            due[at] += n;
            listing = true;
        } else if line == "failures:" {
            // The output of failed tests follows.
            listing = false;
        } else if let Some((name, end)) = line
            .strip_prefix("test ")
            .filter(|_| listing)
            .and_then(|test| test.rsplit_once(" ... "))
        {
            let failed = end.starts_with("FAILED");
            if failed || end.starts_with("ok") {
                // A doc test's line number changes with the code above it.
                let name = name.split(" (line ").next().unwrap_or(name);
                let name = format!("{source}: {name}");
                all[at].add(name, usize::from(!failed), usize::from(failed));
            } else if !end.starts_with("ignored") {
                continue;
            }
            due[at] -= 1;
        }
    }
    for (at, cases) in all.iter_mut().enumerate() {
        cases.partial = due[at] != 0;
        if twice.contains(&at) {
            *cases = Cases {
                partial: true,
                ..Cases::default()
            };
        }
    }
    all
}

fn is_java(cmd: &RunCmd) -> bool {
    !matches!(
        cmd.program.as_str(),
        "pytest" | "go" | "cargo" | "bun" | "npx"
    )
}

/// The JUnit reports Maven and Gradle leave in the build at `dir`.
fn java_reports(dir: &Path) -> Vec<PathBuf> {
    let entries = |dir: PathBuf| {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path())
    };
    // Gradle has a folder per test task.
    let mut out: Vec<PathBuf> = entries(dir.join("build/test-results"))
        .chain([dir.join("target/surefire-reports")])
        .flat_map(entries)
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("TEST-") && name.ends_with(".xml")
        })
        .collect();
    out.sort();
    out
}

/// A file for one command's output, beside the worktree so no test sees it.
/// Deleted on drop.
struct Scratch {
    path: PathBuf,
    file: std::fs::File,
}

impl Scratch {
    fn create(dir: &Path, suffix: &str) -> Result<Scratch> {
        let mut path = dir.as_os_str().to_os_string();
        path.push(suffix);
        let path = PathBuf::from(path);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Before the runner writes to it: it can hold the user's code.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options
            .open(&path)
            .with_context(|| format!("creating {}", path.display()))?;
        Ok(Scratch { path, file })
    }

    fn read(&self) -> Result<String> {
        let named = || format!("reading {}", self.path.display());
        let bytes = std::fs::read(&self.path).with_context(named)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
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
    /// With `--run-skipped` only: how the skipped tests ended, or why they
    /// couldn't be run at all.
    tests: Option<Result<SkippedRun, String>>,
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

/// How many of each the whole history has, with `--run-skipped`.
#[derive(Debug, Default, PartialEq)]
struct SkippedTotals {
    ran: usize,
    missed: usize,
    failed_before: usize,
    not_run: usize,
    /// Commits that couldn't be replayed, or whose skipped tests couldn't be
    /// run at all.
    errors: usize,
}

impl SkippedTotals {
    /// Whether nothing was missed and nothing is unknown.
    fn is_clean(&self) -> bool {
        self.missed + self.not_run + self.errors == 0
    }
}

struct Report {
    requested: u32,
    shallow: bool,
    timed: bool,
    run_skipped: bool,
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

    /// Whether `row` is a real root commit. At the boundary of a shallow
    /// clone the parent exists, but is not known.
    fn is_root(&self, row: &Row) -> bool {
        row.base.is_none() && !self.shallow
    }

    /// How `row`'s skipped tests ended, or why that is unknown. `None` without
    /// `--run-skipped`, and for a root commit, which skips no test.
    fn skipped_run<'a>(&self, row: &'a Row) -> Option<Result<&'a SkippedRun, &'a str>> {
        if !self.run_skipped {
            return None;
        }
        match &row.outcome {
            Ok(r) => r.tests.as_ref().map(|t| t.as_ref().map_err(String::as_str)),
            Err(_) if self.is_root(row) => None,
            Err(e) => Some(Err(e)),
        }
    }

    /// Every commit that has a [`Report::skipped_run`].
    fn skipped_runs(&self) -> impl Iterator<Item = (&Row, Result<&SkippedRun, &str>)> {
        self.rows
            .iter()
            .filter_map(|row| Some((row, self.skipped_run(row)?)))
    }

    fn skipped_totals(&self) -> SkippedTotals {
        let mut sum = SkippedTotals::default();
        for (_, tests) in self.skipped_runs() {
            match tests {
                Ok(t) => {
                    sum.ran += t.ran;
                    sum.missed += t.missed.len();
                    sum.failed_before += t.failed_before.len();
                    sum.not_run += t.not_run.len();
                }
                Err(_) => sum.errors += 1,
            }
        }
        sum
    }

    fn json(&self) -> Value {
        let mut doc = self.selection_json();
        if !self.run_skipped {
            return doc;
        }
        if let Some(commits) = doc["commits"].as_array_mut() {
            for (commit, row) in commits.iter_mut().zip(&self.rows) {
                commit["skipped_tests"] = json!(self.skipped_run(row).map(skipped_json));
            }
        }
        let sum = self.skipped_totals();
        doc["summary"]["skipped_tests"] = json!({
            "ran": sum.ran,
            "missed": sum.missed,
            "failed_before": sum.failed_before,
            "not_run": sum.not_run,
            "errors": sum.errors,
        });
        doc
    }

    fn selection_json(&self) -> Value {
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
        if self.run_skipped {
            self.skipped_markdown(&mut out);
        }
        out
    }

    fn skipped_markdown(&self, out: &mut String) {
        let (mut missed, mut before, mut not_run) = (Vec::new(), Vec::new(), Vec::new());
        for (row, tests) in self.skipped_runs() {
            let short = row.commit.get(..10).unwrap_or(&row.commit);
            match tests {
                Ok(t) => {
                    let line = |f: &Failure| match &f.cases[..] {
                        [] => format!("- `{short}`: {}\n", code(&f.test)),
                        cases => {
                            let cases = code(&super::preview(cases));
                            format!("- `{short}`: {}: {cases}\n", code(&f.test))
                        }
                    };
                    missed.extend(t.missed.iter().map(line));
                    before.extend(t.failed_before.iter().map(line));
                    not_run.extend(t.not_run.iter().map(|(id, reason)| {
                        format!("- `{short}`: {}: {}\n", code(id), code(reason))
                    }));
                }
                Err(e) => {
                    let what = if row.outcome.is_err() {
                        "commit not replayed"
                    } else {
                        "all skipped tests"
                    };
                    not_run.push(format!("- `{short}`: {what}: {}\n", code(e)));
                }
            }
        }
        let sum = self.skipped_totals();
        out.push_str(&format!(
            "\n### Skipped tests\n\n{} skipped test{} ran, counted once per commit.",
            sum.ran,
            if sum.ran == 1 { "" } else { "s" }
        ));
        if sum.is_clean() && sum.ran > 0 {
            out.push_str(if sum.failed_before == 0 {
                " No skipped test failed."
            } else {
                " No skipped test failed that passes on the parent."
            });
        }
        out.push('\n');
        if self.rows.iter().any(|row| self.is_root(row)) {
            out.push_str("\nThe root commit has no parent to compare with, so it skips no test.\n");
        }
        for (title, lines) in [
            ("Missed", missed),
            ("Already failing on the parent", before),
            ("Could not run", not_run),
        ] {
            if !lines.is_empty() {
                out.push_str(&format!("\n#### {title}\n\n{}", lines.concat()));
            }
        }
    }
}

fn skipped_json(tests: Result<&SkippedRun, &str>) -> Value {
    let none = SkippedRun::default();
    let (t, error) = match tests {
        Ok(t) => (t, None),
        Err(e) => (&none, Some(e)),
    };
    let not_run: Vec<Value> = t
        .not_run
        .iter()
        .map(|(test, reason)| json!({ "test": test, "reason": reason }))
        .collect();
    let failures = |all: &[Failure]| -> Vec<Value> {
        all.iter()
            .map(|f| json!({ "test": f.test, "cases": f.cases }))
            .collect()
    };
    json!({
        "ran": t.ran,
        "missed": failures(&t.missed),
        "failed_before": failures(&t.failed_before),
        "not_run": not_run,
        "error": error,
    })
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
    /// How many failures and errors it lists.
    failures: usize,
    skipped: bool,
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
                    failures: 0,
                    skipped: false,
                });
            }
            "failure" | "error" | "skipped" if open.last().is_some_and(|o| o.0 == "testcase") => {
                if let Some(case) = cases.last_mut() {
                    if tag.name != "skipped" {
                        case.failures += 1;
                    } else if !tag.attrs.contains(&("type", "pytest.xfail")) {
                        // An expected failure ran.
                        case.skipped = true;
                    }
                }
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
            failures: 0,
            skipped: false,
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
                vec![Case {
                    failures: 1,
                    ..case(origin("b.ts", "", ""), "t", None)
                }],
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
                tests: None,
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
            run_skipped: false,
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
            run_skipped: false,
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

    fn cmd(program: &str) -> RunCmd {
        RunCmd {
            dir: String::new(),
            program: program.into(),
            args: Vec::new(),
            tests: Vec::new(),
            exact: true,
            funcs: Vec::new(),
            run_ids: Vec::new(),
        }
    }

    fn cases(all: &[(&str, usize, usize)], partial: bool) -> Cases {
        let mut out = Cases {
            partial,
            ..Cases::default()
        };
        for (name, passed, failed) in all {
            out.add(name.to_string(), *passed, *failed);
        }
        out
    }

    #[test]
    fn an_outcome_needs_a_test_case_that_shows_it() {
        let none = || cases(&[], false);
        let pass = || cases(&[("a", 1, 0)], false);
        let fail = || cases(&[("a", 1, 0), ("b", 0, 1)], false);
        let broken = |why: &str| Outcome::Broken(why.into());
        for (program, code, log, cases, want) in [
            ("pytest", 0, "3 passed", pass(), Outcome::Pass),
            ("pytest", 0, "3 skipped", none(), Outcome::NoTest),
            ("pytest", 1, "1 failed", fail(), Outcome::Failed(fail())),
            ("pytest", 1, "boom", pass(), broken("pytest ended with status 1: boom")),
            ("pytest", 2, "a\n1 error\n\n", none(), broken("pytest ended with status 2: 1 error")),
            ("pytest", 5, "no tests ran", none(), Outcome::NoTest),
            // A build that ignores failures.
            ("mvn", 0, "BUILD SUCCESS", fail(), Outcome::Failed(fail())),
            ("mvn", 1, "BUILD FAILURE", none(), broken("mvn ended with status 1: BUILD FAILURE")),
            // Another target of the same `cargo test` failed.
            ("cargo", 101, "error: x", pass(), Outcome::Pass),
            ("cargo", 101, "error: x", none(), broken("cargo ended with status 101: error: x")),
            (
                "go",
                1,
                "{\"Action\":\"output\",\"Output\":\"FAIL m [build failed]\\n\"}\n{\"Action\":\"fail\"}",
                none(),
                broken("go ended with status 1: FAIL m [build failed]"),
            ),
        ] {
            let status = format!("status {code}");
            let got = classify(&cmd(program), Some(code), &status, log, cases);
            assert_eq!(got, want, "{program} {code} {log:?}");
        }
        // Killed, silent, and a long line of wide characters.
        let killed = classify(&cmd("pytest"), None, "signal: 9", "", none());
        assert_eq!(killed, broken("pytest ended with signal: 9"));
        let long = classify(&cmd("bun"), Some(1), "s", &"é".repeat(900), none());
        let Outcome::Broken(why) = long else {
            panic!("no proof, yet not broken");
        };
        assert_eq!(why.matches('é').count(), 200);
    }

    #[test]
    fn the_parent_decides_what_a_failure_means() {
        use Outcome::{Failed, NoTest, Pass};
        let broken = |why: &str| Outcome::Broken(why.into());
        let a = || Failed(cases(&[("a", 0, 1)], false));
        let ab = || Failed(cases(&[("a", 0, 1), ("b", 0, 1)], false));
        let partial = |all: &[(&str, usize, usize)]| Failed(cases(all, true));
        let names = |all: &[&str]| -> Option<Vec<String>> {
            Some(all.iter().map(|n| n.to_string()).collect())
        };
        let gone = "fails, but the parent can't be tested:";
        for (commit, before, missed, failed_before, not_run) in [
            (a(), Some(Pass), names(&["a"]), None, None),
            (a(), None, names(&["a"]), None, None),
            (broken("c"), Some(Pass), names(&[]), None, None),
            (a(), Some(a()), None, names(&["a"]), None),
            (a(), Some(ab()), None, names(&["a"]), None),
            // Both kinds in one file.
            (ab(), Some(a()), names(&["b"]), names(&["a"]), None),
            (
                ab(),
                Some(Failed(cases(&[("a", 0, 1), ("b", 1, 0)], false))),
                names(&["b"]),
                names(&["a"]),
                None,
            ),
            // One of two cases with the same name: which one is unknown.
            (
                a(),
                Some(Failed(cases(&[("a", 1, 1)], false))),
                None,
                None,
                Some(UNCLEAR.to_string()),
            ),
            (
                Failed(cases(&[("a", 0, 2)], false)),
                Some(a()),
                None,
                None,
                Some(UNCLEAR.to_string()),
            ),
            // The parent stopped before `b`, or the commit before the rest.
            (
                ab(),
                Some(partial(&[("a", 0, 1)])),
                None,
                names(&["a"]),
                Some(UNCLEAR.to_string()),
            ),
            (
                partial(&[("a", 0, 1)]),
                Some(a()),
                None,
                names(&["a"]),
                Some(UNCLEAR.to_string()),
            ),
            (
                a(),
                Some(broken("p")),
                None,
                None,
                Some(format!("{gone} p")),
            ),
            (
                a(),
                Some(NoTest),
                None,
                None,
                Some(format!("{gone} {NO_TEST}")),
            ),
            (NoTest, Some(Pass), None, None, Some(NO_TEST.to_string())),
            (broken("c"), None, None, None, Some("c".to_string())),
            (broken("c"), Some(a()), None, None, Some("c".to_string())),
            (
                broken("c"),
                Some(broken("p")),
                None,
                None,
                Some("c".to_string()),
            ),
        ] {
            let label = format!("{commit:?} {before:?}");
            let want = Verdict {
                missed,
                failed_before,
                not_run,
            };
            assert_eq!(verdict(commit, before), want, "{label}");
        }
    }

    fn unit(framework: Framework, id: &str, path: &str) -> Unit {
        Unit {
            framework,
            id: id.into(),
            files: vec![TestFile {
                path: path.into(),
                framework,
            }],
        }
    }

    #[test]
    fn junit_reports_are_split_by_file() {
        let none = Path::new("/nonexistent");
        let xml = r#"<testsuites><testsuite name="pytest">
<testcase classname="" name="t.test_s" file="t/test_s.py"><skipped message="collection skipped"/></testcase>
<testcase classname="t.test_a" name="ok" file="t/test_a.py"/>
<testcase classname="t.test_a" name="x[a - b]" file="t/test_a.py"><failure/><error/></testcase>
<testcase classname="t.test_x" name="xf" file="t/test_x.py"><skipped type="pytest.xfail" message=""/></testcase>
<testcase classname="" name="t.test_e" file="t/test_e.py"><error message="collection failure"/></testcase>
</testsuite></testsuites>"#;
        let units = ["s", "a", "x", "e"].map(|n| {
            let path = format!("t/test_{n}.py");
            unit(Framework::Pytest, &path, &path)
        });
        let units: Vec<&Unit> = units.iter().collect();
        let got = junit_cases(none, &cmd("pytest"), &units, &[xml.to_string()]);
        let want = [
            cases(&[], false),
            cases(
                &[("t.test_a::ok", 1, 0), ("t.test_a::x[a - b]", 0, 2)],
                false,
            ),
            cases(&[("t.test_x::xf", 1, 0)], false),
            cases(&[], true),
        ];
        assert_eq!(got, want);
        // A failure of an unknown file could be anyone's; half a report is none.
        let got = junit_cases(none, &cmd("pytest"), &units[..1], &[xml.to_string()]);
        assert_eq!(got, [cases(&[], true)]);
        let half = xml[..xml.len() - 5].to_string();
        let got = junit_cases(none, &cmd("pytest"), &units[1..2], &[half]);
        assert_eq!(got, [cases(&[], false)]);

        // Bun's paths are relative to where it runs, Java names classes.
        let bun = RunCmd {
            dir: "pkg".into(),
            ..cmd("bun")
        };
        let xml = r#"<testsuites><testsuite name="t/a.test.ts" file="t/a.test.ts">
<testsuite name="d" file="t/a.test.ts"><testcase name="n" classname="d" file="t/a.test.ts"/></testsuite>
</testsuite></testsuites>"#;
        let near = unit(Framework::Bun, "pkg/t/a.test.ts", "pkg/t/a.test.ts");
        let far = unit(Framework::Bun, "pkg/x/t/a.test.ts", "pkg/x/t/a.test.ts");
        let got = junit_cases(none, &bun, &[&far, &near], &[xml.to_string()]);
        assert_eq!(got, [cases(&[], false), cases(&[("d::n", 1, 0)], false)]);
        let xml = r#"<testsuite name="a.BTest"><testcase name="n" classname="a.BTest$In"><failure/></testcase></testsuite>"#;
        let path = "src/test/java/a/BTest.java";
        let java = unit(Framework::JUnit, path, path);
        let got = junit_cases(none, &cmd("mvn"), &[&java], &[xml.to_string()]);
        assert_eq!(got, [cases(&[("a.BTest$In::n", 0, 1)], false)]);
    }

    #[test]
    fn jest_and_vitest_reports_are_split_by_file() {
        let result = |name: &str, status: &str| json!({ "fullName": name, "status": status });
        let file = |name: &str, message: &str, results: Value| json!({ "name": format!("/w/{name}"), "message": message, "assertionResults": results });
        let doc = json!({ "testResults": [
            file("a.test.js", "  \u{25cf} bad\n", json!([
                result("ok", "passed"), result("bad", "failed"), result("s", "pending"), result("t", "todo"),
            ])),
            file("b.test.js", "  \u{25cf} Test suite failed to run\n", json!([])),
            file("c.test.js", "", json!([result("s", "skipped")])),
            file("d.test.js", "afterAll threw", json!([result("p", "passed")])),
        ]});
        let units = ["a", "b", "c", "d"].map(|n| {
            let path = format!("{n}.test.js");
            unit(Framework::Vitest, &path, &path)
        });
        let units: Vec<&Unit> = units.iter().collect();
        let want = [
            cases(&[("ok", 1, 0), ("bad", 0, 1)], false),
            cases(&[], true),
            cases(&[], false),
            cases(&[("p", 1, 0)], true),
        ];
        assert_eq!(json_cases(Path::new("/w"), &units, &doc.to_string()), want);
        assert_eq!(
            json_cases(Path::new("/w"), &units[..1], ""),
            [cases(&[], false)]
        );
    }

    #[test]
    fn go_events_are_split_by_package() {
        let dir = crate::test_support::TempDir::new("history-go");
        std::fs::write(dir.join("go.mod"), "module ex.com/m\n").unwrap();
        let units = ["a", "b", "s"].map(|n| {
            unit(
                Framework::GoTest,
                &format!("./{n}"),
                &format!("{n}/x_test.go"),
            )
        });
        let log = r#"go: downloading x
{"Action":"pass","Package":"ex.com/m/a","Test":"TestOK"}
{"Action":"fail","Package":"ex.com/m/a","Test":"TestBad/x_y"}
{"Action":"fail","Package":"ex.com/m/a","Test":"TestBad"}
{"Action":"output","Package":"ex.com/m/a","Output":"FAIL\n"}
{"Action":"fail","Package":"ex.com/m/a"}
{"Action":"output","Package":"ex.com/m/b","Test":"TestP","Output":"panic: x\n"}
{"Action":"fail","Package":"ex.com/m/b","Test":"TestP"}
{"Action":"fail","Package":"ex.com/m/b"}
{"Action":"skip","Package":"ex.com/m/s","Test":"TestS"}
{"Action":"pass","Package":"ex.com/m/s"}"#;
        let units: Vec<&Unit> = units.iter().collect();
        let want = [
            cases(
                &[("TestOK", 1, 0), ("TestBad", 0, 1), ("TestBad/x_y", 0, 1)],
                false,
            ),
            // After a panic the other tests are unknown.
            cases(&[("TestP", 0, 1)], true),
            cases(&[], true),
        ];
        assert_eq!(go_cases(&dir, &units, log), want);
    }

    #[test]
    fn cargo_output_is_split_by_test_program() {
        let dir = crate::test_support::TempDir::new("history-cargo");
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        let units = [
            "src/lib.rs",
            "tests/it.rs",
            "tests/dir/main.rs",
            "tests/empty.rs",
        ]
        .map(|path| unit(Framework::CargoTest, path, path));
        let log = "     Running unittests src/lib.rs (target/x)

running 4 tests
test t::ig ... ignored
test t::ok ... ok
test t::bad ... FAILED
test t::sp - should panic ... ok

failures:

---- t::bad stdout ----
test fake ... FAILED

test result: FAILED. 2 passed; 1 failed; 1 ignored

     Running tests/dir/main.rs (target/x)

running 2 tests
test j ... ok
error: test failed, to rerun pass `--test dir`
     Running tests/empty.rs (target/x)

running 0 tests

     Running tests/it.rs (target/x)

running 1 test
test i ... ok

   Doc-tests my_c

running 1 test
test src/lib.rs - f (line 12) ... FAILED
";
        let refs: Vec<&Unit> = units.iter().collect();
        let want = [
            cases(
                &[
                    ("unittests src/lib.rs: t::ok", 1, 0),
                    ("unittests src/lib.rs: t::bad", 0, 1),
                    ("unittests src/lib.rs: t::sp - should panic", 1, 0),
                    ("my_c: src/lib.rs - f", 0, 1),
                ],
                false,
            ),
            cases(&[("tests/it.rs: i", 1, 0)], false),
            // It aborted before its second test.
            cases(&[("tests/dir/main.rs: j", 1, 0)], true),
            cases(&[], false),
        ];
        assert_eq!(cargo_cases(&dir, &refs, log), want);
        // Two packages in one run: neither speaks for the unit.
        let twice = cargo_cases(&dir, &refs[1..2], &log.repeat(2));
        assert_eq!(twice, [cases(&[], true)]);
    }

    #[test]
    fn java_reports_are_found_in_both_builds() {
        let dir = crate::test_support::TempDir::new("history-java");
        for path in [
            "build/test-results/test/TEST-a.B.xml",
            "build/test-results/test/binary/results.bin",
            "target/surefire-reports/TEST-a.C.xml",
            "target/surefire-reports/a.C.txt",
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let want = [
            dir.join("build/test-results/test/TEST-a.B.xml"),
            dir.join("target/surefire-reports/TEST-a.C.xml"),
        ];
        assert_eq!(java_reports(&dir), want);
    }

    #[test]
    fn units_are_what_the_selection_really_leaves_out() {
        let dir = crate::test_support::TempDir::new("history-skipped");
        for (path, text) in [
            ("go.mod", "module m\n"),
            ("a/x_test.go", "package a\nfunc TestX(t *testing.T) {}\n"),
            ("a/y_test.go", "package a\nfunc TestY(t *testing.T) {}\n"),
            ("b/x_test.go", "package b\nfunc TestMain(m *testing.M) {}\n"),
            ("b/y_test.go", "package b\nfunc TestY(t *testing.T) {}\n"),
            ("k/Cargo.toml", ""),
            ("l/Cargo.toml", ""),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let file = |path: &str| TestFile {
            path: path.into(),
            framework: match path.rsplit('.').next() {
                Some("go") => Framework::GoTest,
                Some("rs") => Framework::CargoTest,
                _ => Framework::Pytest,
            },
        };
        let all: Vec<TestFile> = [
            "a/x_test.go",
            "a/y_test.go",
            "b/x_test.go",
            "b/y_test.go",
            "k/src/lib.rs",
            "k/tests/it.rs",
            "l/src/lib.rs",
            "l/src/m.rs",
            "l/tests/it.rs",
            "t/test_a.py",
        ]
        .map(file)
        .to_vec();
        let units = |mode: Mode, selected: &[&str]| -> Vec<(String, usize)> {
            let plan = Plan {
                base: String::new(),
                mode,
                reason: None,
                changed: Vec::new(),
                unmapped: Vec::new(),
                tests: selected.iter().map(|p| file(p)).collect(),
                total_tests: all.len(),
            };
            skipped_units(&dir, all.clone(), &plan)
                .into_iter()
                .map(|u| (u.id, u.files.len()))
                .collect()
        };
        let own = |want: &[(&str, usize)]| -> Vec<(String, usize)> {
            want.iter().map(|(id, n)| (id.to_string(), *n)).collect()
        };
        assert_eq!(units(Mode::Full, &[]), []);
        // `./b` has a `TestMain` and `k` selects unit tests: both run whole.
        // `./a` is half selected, and `l` runs only its integration test.
        let picked = [
            "a/x_test.go",
            "b/y_test.go",
            "k/src/lib.rs",
            "l/tests/it.rs",
        ];
        assert_eq!(
            units(Mode::Selected, &picked),
            own(&[("t/test_a.py", 1), ("./a", 1), ("l (cargo test)", 2)])
        );
        assert_eq!(
            units(Mode::None, &[]),
            own(&[
                ("t/test_a.py", 1),
                ("./a", 2),
                ("./b", 2),
                ("k (cargo test)", 1),
                ("k/tests/it.rs", 1),
                ("l (cargo test)", 2),
                ("l/tests/it.rs", 1),
            ])
        );
        // Unit tests of `l` can't run without its selected integration test.
        let l = commands_for(&dir, vec![file("l/src/lib.rs")]);
        assert!(l.iter().any(|c| runs_too(&dir, c, &file("l/tests/it.rs"))));
        let a = commands_for(&dir, vec![file("a/y_test.go")]);
        assert!(!a.iter().any(|c| runs_too(&dir, c, &file("a/x_test.go"))));
    }

    #[test]
    fn an_error_is_reported_and_is_never_a_pass() {
        let mut row = full("r", &[]);
        if let Ok(r) = &mut row.outcome {
            r.tests = Some(Err("disk full".into()));
        }
        let report = Report {
            requested: 1,
            shallow: false,
            timed: false,
            run_skipped: true,
            rows: vec![row],
        };
        assert!(!report.skipped_totals().is_clean());
        let doc = report.json();
        assert_eq!(doc["commits"][0]["skipped_tests"]["error"], "disk full");
        assert_eq!(doc["summary"]["skipped_tests"]["errors"], 1);
        let text = report.markdown();
        let line = "#### Could not run\n\n- `cccccccccc`: all skipped tests: `disk full`\n";
        assert!(text.contains(line), "{text}");
        assert!(!text.contains("No skipped test failed"), "{text}");
    }

    #[test]
    fn a_commit_that_was_not_replayed_is_an_error_unless_it_is_the_root() {
        let base = || Some("b".repeat(40));
        let root_note = "The root commit has no parent to compare with";
        for (name, base, shallow, run_skipped, errors) in [
            ("missing object", base(), false, true, 1),
            ("shallow boundary", None, true, true, 1),
            ("root", None, false, true, 0),
            ("without the flag", base(), false, false, 0),
        ] {
            let is_root = name == "root";
            let mut good = full("r", &[]);
            if let Ok(r) = &mut good.outcome {
                r.tests = run_skipped.then(|| {
                    Ok(SkippedRun {
                        ran: 1,
                        ..SkippedRun::default()
                    })
                });
            }
            let bad = Row {
                commit: "d".repeat(40),
                base,
                outcome: Err("bad object".into()),
            };
            let report = Report {
                requested: 2,
                shallow,
                timed: false,
                run_skipped,
                rows: vec![good, bad],
            };
            let sum = report.skipped_totals();
            assert_eq!(sum.errors, errors, "{name}");
            assert_eq!(sum.is_clean(), errors == 0, "{name}");
            let text = report.markdown();
            let line = "#### Could not run\n\n- `dddddddddd`: commit not replayed: `bad object`\n";
            assert_eq!(text.contains(line), errors == 1, "{name}: {text}");
            let clean = text.contains("No skipped test failed");
            assert_eq!(clean, is_root, "{name}: {text}");
            assert_eq!(text.contains(root_note), is_root, "{name}: {text}");
            let doc = report.json();
            let tests = doc["commits"][1].get("skipped_tests");
            if !run_skipped {
                assert_eq!(tests, None, "{name}");
            } else if is_root {
                assert_eq!(tests, Some(&Value::Null), "{name}");
            } else {
                assert_eq!(tests.unwrap()["error"], "bad object", "{name}");
                assert_eq!(doc["summary"]["skipped_tests"]["errors"], 1, "{name}");
            }
        }
    }
}
