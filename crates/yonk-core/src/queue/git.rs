//! The queue's Git side: running git, computing a PR's touches, and the
//! [`Backend`] that builds candidates with the yonk merge driver, tests them
//! in a throwaway worktree and lands them by compare-and-swap.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::blame::FailedBatch;
use super::ci_files::{CiChanges, CI_FILES};
use super::engine::{
    Backend, Blamed, Build, Ended, Entry, Ticket, Touch, Verdict, Waiting, QUICK_FAILED,
};
use super::error::{bail, Context, Error, Result};
use super::nothing_lost::{self, Merged};
use super::pause;
use super::runs::{RunEnd, TestRun};
use super::slots::{FailedRun, Run, Slots};
use super::state;
use super::time_limit::TimeLimit;
use crate::failure::{Report, Stage};
use crate::verify::diff_entities;
use crate::{merge, packet, test_output};

/// Identity for the commits the queue writes (state and merge commits), so
/// it works on CI runners with no git identity configured.
const NAME: &str = "yonk queue";
const EMAIL: &str = "yonk-queue@users.noreply.github.com";

/// A repository, and how to run git in it.
pub struct Git {
    pub repo: PathBuf,
}

impl Git {
    pub(super) fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", NAME)
            .env("GIT_AUTHOR_EMAIL", EMAIL)
            .env("GIT_COMMITTER_NAME", NAME)
            .env("GIT_COMMITTER_EMAIL", EMAIL)
            .env("GIT_TERMINAL_PROMPT", "0");
        cmd
    }

    /// Run git; fail with its stderr if it exits non-zero.
    pub fn run(&self, args: &[&str]) -> Result<String> {
        let out = self
            .command(args)
            .stdin(Stdio::null())
            .output()
            .context("running git (is it installed?)")?;
        if !out.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        String::from_utf8(out.stdout).context("git printed non-UTF-8 output")
    }

    /// Run git with `input` on stdin.
    pub fn run_stdin(&self, args: &[&str], input: &[u8]) -> Result<String> {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("running git (is it installed?)")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input).context("writing to git")?;
        }
        let out = child.wait_with_output().context("waiting for git")?;
        if !out.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        String::from_utf8(out.stdout).context("git printed non-UTF-8 output")
    }

    /// The commit `rev` names, or `None` if it names nothing.
    pub fn rev_parse(&self, rev: &str) -> Result<Option<String>> {
        if rev.starts_with('-') {
            bail!("invalid revision `{rev}`");
        }
        let spec = format!("{rev}^{{commit}}");
        let out = self
            .command(&["rev-parse", "--verify", "--quiet", &spec])
            .stdin(Stdio::null())
            .output()
            .context("running git (is it installed?)")?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(Some(
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        ))
    }

    /// Like [`Git::rev_parse`], but a missing commit is an error.
    pub fn commit(&self, rev: &str) -> Result<String> {
        self.rev_parse(rev)?
            .with_context(|| format!("unknown revision `{rev}`"))
    }

    /// Move `name` to `new` if it is at `old` (`None`: if it doesn't exist).
    /// Returns false if the ref was elsewhere.
    pub fn update_ref(&self, name: &str, new: &str, old: Option<&str>) -> Result<bool> {
        let out = self
            .command(&["update-ref", name, new, old.unwrap_or("")])
            .stdin(Stdio::null())
            .output()
            .context("running git (is it installed?)")?;
        Ok(out.status.success())
    }

    pub(super) fn is_ancestor(&self, a: &str, b: &str) -> Result<bool> {
        let st = self
            .command(&["merge-base", "--is-ancestor", a, b])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("running git (is it installed?)")?;
        Ok(st.success())
    }
}

/// What PR `head` changes relative to its merge base with `main_tip`: the
/// entities of modified supported source files, and every other changed
/// file whole (added, deleted, binary, unsupported language, unparseable,
/// top-level code changed, or a change no entity shows, such as the mode).
pub fn touches(git: &Git, main_tip: &str, head: &str) -> Result<Vec<Touch>> {
    let base = git
        .run(&["merge-base", main_tip, head])
        .context("the PR and main have no common history")?;
    let base = base.trim();
    let raw = git.run(&[
        "diff",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        "--no-ext-diff",
        base,
        head,
    ])?;
    let mut out = Vec::new();
    let mut fields = raw.split('\0');
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = fields.next() else { break };
        // ":<old mode> <new mode> <old id> <new id> <status>"
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, status] = parts[..] else {
            bail!("unexpected `git diff --raw` line: {meta}");
        };
        let regular = |m: &str| m == "100644" || m == "100755";
        if status != "M" || !regular(old_mode) || !regular(new_mode) {
            out.push(Touch::file(path));
            continue;
        }
        let (Some(old), Some(new)) = (blob_text(git, old_id), blob_text(git, new_id)) else {
            out.push(Touch::file(path));
            continue;
        };
        let changes = diff_entities(path, &old, &new);
        if changes.is_empty() {
            // Only the mode, or blank lines between entities.
            out.push(Touch::file(path));
        }
        out.extend(changes.into_iter().map(|c| Touch {
            path: c.path,
            entity: c.entity,
        }));
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn blob_text(git: &Git, id: &str) -> Option<String> {
    let out = git
        .command(&["cat-file", "blob", id])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// Quote `s` for `sh`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A unique path in the temp dir. The counter tells apart two threads that
/// read the same clock tick: slots make their worktrees at the same time.
pub(super) fn temp_path(what: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "yonk-queue-{what}-{}-{nanos}-{n}",
        std::process::id()
    ))
}

/// Run `cmd` for at most `limit`: `None` if it took longer and was killed,
/// with every process in its group. Without a limit and without `own_group` it
/// stays in our own process group, so Ctrl-C reaches it. `tick` is called
/// while it runs; an error from it kills the group and ends the wait.
pub(super) fn run_limited(
    cmd: &mut Command,
    limit: Option<Duration>,
    own_group: bool,
    mut tick: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<Option<ExitStatus>> {
    #[cfg(unix)]
    if own_group || limit.is_some() {
        std::os::unix::process::CommandExt::process_group(cmd, 0);
    }
    let mut child = cmd.spawn()?;
    // Not `start + limit`: that panics on a huge limit.
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) => {}
            Err(e) => {
                kill_group(&mut child);
                return Err(e);
            }
        }
        if let Err(e) = tick() {
            kill_group(&mut child);
            return Err(e);
        }
        let mut pause = Duration::from_millis(20);
        if let Some(limit) = limit {
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                kill_group(&mut child);
                return Ok(None);
            }
            pause = pause.min(left);
        }
        std::thread::sleep(pause);
    }
}

/// The most of a test log that is searched for failing tests, from its end.
pub(super) const LOG_READ: u64 = 64 * 1024 * 1024;
/// The most of it that is shown at a time while the tests run, so that a
/// command that never stops printing still meets its time limit.
pub(super) const LOG_ECHO: u64 = 1024 * 1024;

/// The output of a test command: a file outside its worktree, removed on drop.
/// Not a pipe: a background process that outlives the tests would hold it open
/// and hang the reader.
pub(super) struct TestLog {
    path: PathBuf,
    /// Reads what was not shown yet.
    unseen: File,
}

impl TestLog {
    /// The log, and the handles for the command's stdout and stderr.
    pub(super) fn create() -> std::io::Result<(TestLog, File, File)> {
        let path = temp_path("log");
        let mut options = File::options();
        options.append(true).create_new(true);
        // Tests may print secrets.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let out = options.open(&path)?;
        let opened = File::open(&path).and_then(|unseen| Ok((unseen, out.try_clone()?)));
        match opened {
            Ok((unseen, err)) => Ok((TestLog { path, unseen }, out, err)),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                Err(e)
            }
        }
    }

    /// Copy at most `max` new bytes to our stderr. Only for people to watch,
    /// so errors don't matter.
    pub(super) fn echo(&mut self, max: u64) {
        let _ = std::io::copy(&mut (&mut self.unseen).take(max), &mut std::io::stderr());
    }

    /// Show the rest. What a surviving process prints from now on is left out.
    pub(super) fn finish(&mut self) {
        let end = self.unseen.metadata().map_or(0, |m| m.len());
        let at = self.unseen.stream_position().unwrap_or(end);
        self.echo(end.saturating_sub(at));
    }

    /// Another handle on the whole log, which outlives this one.
    pub(super) fn reader(&self) -> Option<File> {
        File::open(&self.path).ok()
    }

    /// The end of the log, from the start of a line.
    pub(super) fn text(&self) -> Option<String> {
        let mut file = File::open(&self.path).ok()?;
        let len = file.metadata().ok()?.len();
        let skipped = len.saturating_sub(LOG_READ);
        file.seek(SeekFrom::Start(skipped)).ok()?;
        let mut bytes = Vec::new();
        file.take(LOG_READ).read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        Some(match text.split_once('\n') {
            Some((_, rest)) if skipped > 0 => rest.to_string(),
            _ => text.into_owned(),
        })
    }
}

impl Drop for TestLog {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What the log of a failed test run says.
pub(super) fn log_report(stage: Stage, log: Option<&str>) -> Report {
    let mut report = Report::new(stage);
    let Some(log) = log else { return report };
    let plain = strip_colors(log);
    let lines: Vec<&str> = plain.lines().collect();
    if let Some(found) = test_output::recognize(&lines, 3) {
        for test in &found.failures {
            report.add_test(&test.name, &test.lines.join("\n"));
        }
    }
    report.set_log(log);
    report
}

/// `text` without its well-formed color (`ESC[...m`) and erase (`ESC[...K`)
/// codes, for the recognizers. Anything else stays for [`Report`] to clean: a
/// greedier strip could eat the first letter of a secret, which hides it.
pub fn strip_colors(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("\x1b[") {
        out.push_str(before);
        let args = after
            .bytes()
            .take_while(|b| b.is_ascii_digit() || matches!(b, b';' | b':'))
            .count();
        rest = match after.as_bytes().get(args) {
            Some(b'm' | b'K') => &after[args + 1..],
            _ => {
                out.push_str("\x1b[");
                after
            }
        };
    }
    out.push_str(rest);
    out
}

/// Kill `child`, the leader of its process group, and the whole group.
pub(super) fn kill_group(child: &mut Child) {
    // Before `wait`: until the leader is reaped, no other process or group
    // can get its id.
    #[cfg(unix)]
    let _ = Command::new("sh")
        .args(["-c", r#"kill -s KILL -- "-$1""#, "sh"])
        .arg(child.id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// The exit code of a test command that could not test (`EX_TEMPFAIL`): no
/// verdict, and nobody is blamed.
pub const COULD_NOT_TEST: i32 = 75;
/// The exit code of a test command that is set up wrong (`EX_CONFIG`): the
/// queue stops, and nobody is blamed.
pub const SET_UP_WRONG: i32 = 78;

/// The last line in `log`, without what looks like a secret.
pub(super) fn last_line(log: &TestLog) -> Option<String> {
    let mut report = Report::new(Stage::Tests);
    report.set_log(&log.text()?);
    let mut last = report.log().lines().rev().map(one_line);
    last.find(|line| !line.is_empty())
}

/// How a test command for `prs` ended: the verdict, and the stage of a
/// failure. `status` is `None` if the command ran past `timeout`. An error if
/// it says that it is not about the PRs, with the end of `log` as the reason.
pub(super) fn outcome(
    status: Option<ExitStatus>,
    quick: bool,
    timeout: Option<Duration>,
    prs: &[u64],
    log: Option<&TestLog>,
) -> Result<(Verdict, Option<Stage>)> {
    let code = status.and_then(|s| s.code());
    if let Some(code @ (COULD_NOT_TEST | SET_UP_WRONG)) = code {
        let command = match quick {
            true => "the quick check",
            false => "the test command",
        };
        let said = log.and_then(last_line);
        let said = said.unwrap_or_else(|| "it printed nothing".into());
        if code == COULD_NOT_TEST {
            let reason = format!("{command} could not test (exit code {code}): {said}");
            return Err(Error::untested(reason, prs));
        }
        bail!("{command} is set up wrong (exit code {code}), so nobody is sent back: {said}");
    }
    let limit = timeout.unwrap_or_default().as_secs_f64();
    let (stage, reason) = match (status, quick) {
        (Some(status), _) if status.success() => return Ok((Verdict::Pass, None)),
        (Some(status), false) => (Stage::Tests, format!("tests failed ({status})")),
        (Some(status), true) => (Stage::Quick, format!("{QUICK_FAILED} ({status})")),
        (None, false) => (Stage::Timeout, format!("tests timed out after {limit} s")),
        (None, true) => (
            Stage::Timeout,
            format!("{QUICK_FAILED}: timed out after {limit} s"),
        ),
    };
    Ok((Verdict::Fail(reason), Some(stage)))
}

/// A throwaway worktree in the temp dir, removed on drop.
pub struct Worktree {
    repo: PathBuf,
    dir: PathBuf,
}

impl Worktree {
    /// Check out `commit`.
    pub fn add(git: &Git, commit: &str) -> Result<Worktree> {
        // Made before the `?`: when a `post-checkout` hook fails, `worktree
        // add` does too but keeps the worktree, so it must still be removed.
        let worktree = Worktree {
            repo: git.repo.clone(),
            dir: temp_path("worktree"),
        };
        let dir = worktree.dir.to_string_lossy();
        git.run(&["worktree", "add", "--quiet", "--detach", &dir, commit])?;
        Ok(worktree)
    }

    /// Where the files are.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Worktree {
    fn drop(&mut self) {
        let git = Git {
            repo: std::mem::take(&mut self.repo),
        };
        let dir = self.dir.to_string_lossy();
        let _ = git.run(&["worktree", "remove", "--force", &dir]);
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = git.run(&["worktree", "prune"]);
    }
}

/// The command that tests `candidate` in `dir`, and its log. `slot` is set
/// only when several may run at once.
fn test_command(
    test: &str,
    dir: &Path,
    base: &str,
    candidate: &str,
    batch: &[&Entry],
    slot: Option<usize>,
) -> (Command, Option<TestLog>) {
    let prs: Vec<String> = batch.iter().map(|e| e.pr.to_string()).collect();
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(test)
        .current_dir(dir)
        .env("YONK_QUEUE_BASE", base)
        .env("YONK_QUEUE_CANDIDATE", candidate)
        .env("YONK_QUEUE_PRS", prs.join(" "))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null());
    if let Some(slot) = slot {
        cmd.env("YONK_QUEUE_SLOT", slot.to_string());
    }
    let mut log = None;
    // Without a log (a full disk?) the tests still run.
    if let Ok((created, out, err)) = TestLog::create() {
        cmd.stdout(out).stderr(err);
        log = Some(created);
    }
    (cmd, log)
}

fn numbers(batch: &[&Entry]) -> Vec<u64> {
    batch.iter().map(|e| e.pr).collect()
}

/// An extra check on each PR: called with the repository, a commit the PR is
/// to be merged into and the PR's head. That commit is the tip of main first,
/// where `Some(reason)` ejects the PR with that reason; then main plus the PRs
/// ahead of it in the batch, where it ends the batch before the PR. It may
/// also be an older commit of main, to find which PR a rejected one clashes
/// with. An error on the first two aborts the step and leaves the queue as it
/// was.
pub type Check = Box<dyn Fn(&Path, &str, &str) -> Result<Option<String>> + Send + Sync>;

/// A throwaway git directory for one `git merge-tree`, removed on drop. It
/// shares everything with the repository except `HEAD`, which is the commit
/// merged into: a merge driver takes that side from `HEAD`, and the
/// repository's own is whatever is checked out.
struct MergeDir {
    dir: PathBuf,
    /// The top of the work tree; `None` in a bare repository.
    top: Option<String>,
    /// The full id of the commit being merged.
    theirs: String,
}

impl Drop for MergeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The [`MergeDir`] for merging `theirs` into `ours`. `None` if it can't be
/// made, or if the commits have several merge bases: a driver reads what each
/// side did since *the* merge base.
fn merge_dir(git: &Git, ours: &str, theirs: &str) -> Option<MergeDir> {
    let ours = git.rev_parse(ours).ok()??;
    let theirs = git.rev_parse(theirs).ok()??;
    let bases = git.run(&["merge-base", "--all", &ours, &theirs]).ok()?;
    if bases.lines().count() != 1 {
        return None;
    }
    let path = |args: &[&str]| {
        let mut all = vec!["rev-parse", "--path-format=absolute"];
        all.extend(args);
        let out = git.run(&all).ok()?;
        out.strip_suffix('\n').map(str::to_string)
    };
    let common = path(&["--git-common-dir"])?;
    let worktree_config = path(&["--git-path", "config.worktree"])?;
    let top = path(&["--show-toplevel"]);

    let dir = temp_path("gitdir");
    std::fs::create_dir(&dir).ok()?;
    let made = MergeDir { dir, top, theirs };
    std::fs::write(made.dir.join("HEAD"), format!("{ours}\n")).ok()?;
    std::fs::write(made.dir.join("commondir"), format!("{common}\n")).ok()?;
    // Settings of this work tree alone (`extensions.worktreeConfig`).
    match std::fs::read(worktree_config) {
        Ok(config) => std::fs::write(made.dir.join("config.worktree"), config).ok()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    // Git must read it as meant, whatever the repository's format.
    let head = git
        .command(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .env("GIT_DIR", &made.dir)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let read = head.status.success() && String::from_utf8_lossy(&head.stdout).trim() == ours;
    read.then_some(made)
}

/// How a batch becomes commits on main. Either way each commit is built before
/// the tests, the tests run on the last one, and main moves to exactly that
/// commit. The files are the same with both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    /// One merge commit per pull request, its head the second parent.
    #[default]
    Merge,
    /// One commit per pull request with one parent, so main stays linear. It
    /// has the pull request's title and number and its `Co-authored-by`
    /// lines, and records the head it was made from: a later pull request that
    /// builds on that head is merged as if it had landed with [`Method::Merge`].
    Squash,
}

/// How the trailer of a squash commit starts: `#<pr> <head>`.
const SQUASHED: &str = "Yonk-Queue: ";

/// How the trailer that says which Yonk built a landing starts, in the commits
/// of both [`Method`]s. In a squash commit it is never the last line: every
/// version finds the head there (`Yonk-Queue: `), and one that doesn't would merge
/// a pull request that builds on it wrongly.
pub const VERSION_TRAILER: &str = "Yonk-Version: ";

/// The message of a [`GitBackend::with_heads`] commit.
const HISTORY: &str = "history (yonk queue)";

/// Longest title a squash commit takes.
const TITLE_LIMIT: usize = 200;

/// The real backend.
pub struct GitBackend<'a> {
    pub git: &'a Git,
    /// Remote to fetch main and PR heads from and push to; `None` works on
    /// the local refs.
    pub remote: Option<String>,
    /// Branch name of main (without `refs/heads/`).
    pub main: String,
    /// Shell command that tests a candidate (run in its worktree).
    pub test_cmd: String,
    /// The program used as the merge driver: the yonk binary, or any program
    /// that supports `<program> merge %O %A %B %P` as `yonk merge` does. As in
    /// a `git merge`, `HEAD` is the commit merged into and a
    /// `GITHEAD_<commit>` variable names the one being merged; if that can't
    /// be arranged (or there are several merge bases), no such variable is set.
    pub yonk: PathBuf,
    /// Reject PRs this check has a reason against; `None` checks nothing.
    pub strict_check: Option<Check>,
    /// The test runs going on at once, for [`super::train::Train`]. The
    /// default is one at a time.
    pub slots: Slots,
}

/// A command to test a commit with.
#[derive(Clone, Copy)]
struct TestCommand<'a> {
    cmd: &'a str,
    /// The quick check, not the full tests: a failure says so.
    quick: bool,
}

impl GitBackend<'_> {
    pub(super) fn main_ref(&self) -> String {
        format!("refs/heads/{}", self.main)
    }

    /// Where the remote's main is tracked locally.
    pub(super) const TRACK: &'static str = "refs/yonk/main";

    /// Make sure `entry.head` is in the object database, fetching it from
    /// the remote if needed. A head that is no commit id never is.
    pub(super) fn have_head(&self, entry: &Entry) -> Result<bool> {
        if !is_commit_id(&entry.head) {
            return Ok(false);
        }
        if self.git.rev_parse(&entry.head)?.is_some() {
            return Ok(true);
        }
        if let Some(remote) = &self.remote {
            let pull = format!("refs/pull/{}/head", entry.pr);
            for spec in [entry.head.as_str(), pull.as_str()] {
                let _ = self
                    .git
                    .run(&["fetch", "--quiet", "--no-tags", remote, spec]);
                if self.git.rev_parse(&entry.head)?.is_some() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Merge `theirs` into `ours` with yonk as the merge driver, without a
    /// worktree: `Ok(Ok(tree))`, or `Ok(Err(paths))` when it conflicts.
    ///
    /// The driver learns both commits as in a `git merge` (see [`MergeDir`]):
    /// `yonk merge` needs them to replay recorded refactors and to check new
    /// imports against `package.json`. A merge that fails or conflicts with
    /// them is never retried without them: that could turn a refusal into a
    /// wrong clean merge.
    fn merge_tree(
        &self,
        ours: &str,
        theirs: &str,
    ) -> Result<std::result::Result<String, Vec<String>>> {
        let (tree, conflicts) = self.merge_trees(&self.yonk_driver(), ours, theirs)?;
        Ok(match conflicts {
            None => Ok(tree),
            Some(files) => Err(files),
        })
    }

    /// The merge driver command that runs yonk.
    fn yonk_driver(&self) -> String {
        format!(
            "{} merge %O %A %B %P",
            // Git expands `%A` and the like inside quotes too.
            sh_quote(&self.yonk.to_string_lossy()).replace('%', "%%")
        )
    }

    /// The merge of `theirs` into `ours` as this queue builds it, to compare a
    /// landing with: the tree, and the paths that conflict in it. Writes only
    /// objects.
    pub fn replay(&self, ours: &str, theirs: &str) -> Result<(String, Vec<String>)> {
        let (tree, conflicts) = self.merge_trees(&self.yonk_driver(), ours, theirs)?;
        Ok((tree, conflicts.unwrap_or_default()))
    }

    /// [`GitBackend::replay`] with Git's line merge for every file.
    pub fn replay_lines(&self, ours: &str, theirs: &str) -> Result<(String, Vec<String>)> {
        let (tree, conflicts) = self.merge_trees("git merge-file -q %A %O %B", ours, theirs)?;
        Ok((tree, conflicts.unwrap_or_default()))
    }

    /// `git merge-tree` with `command` as the merge driver of every file: the
    /// tree, and the conflicting paths if it conflicts.
    fn merge_trees(
        &self,
        command: &str,
        ours: &str,
        theirs: &str,
    ) -> Result<(String, Option<Vec<String>>)> {
        let attrs = temp_path("attrs");
        std::fs::write(&attrs, "* merge=yonk\n").context("writing a temp attributes file")?;
        let driver = format!("merge.yonk.driver={command}");
        let attrs_cfg = format!("core.attributesFile={}", attrs.display());
        let mut cmd = self.git.command(&[
            "-c",
            "merge.yonk.name=yonk",
            "-c",
            &driver,
            "-c",
            &attrs_cfg,
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            ours,
            theirs,
        ]);
        // Set if a `git merge` started this queue: not the merge made here.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GITHEAD_") {
                cmd.env_remove(&key);
            }
        }
        let commits = merge_dir(self.git, ours, theirs);
        if let Some(m) = &commits {
            cmd.env("GIT_DIR", &m.dir)
                .env(format!("GITHEAD_{}", m.theirs), &m.theirs);
            if let Some(top) = &m.top {
                cmd.env("GIT_WORK_TREE", top);
            }
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .context("running git merge-tree (needs git 2.38 or later)");
        drop(commits);
        let _ = std::fs::remove_file(&attrs);
        let out = out?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let tree = lines.next().unwrap_or_default().trim().to_string();
        match out.status.code() {
            Some(0) => Ok((tree, None)),
            Some(1) => {
                let mut files: Vec<String> = lines
                    .take_while(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect();
                files.dedup();
                Ok((tree, Some(files)))
            }
            _ => bail!(
                "git merge-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        }
    }

    fn full_tests(&self) -> TestCommand<'_> {
        TestCommand {
            cmd: &self.test_cmd,
            quick: false,
        }
    }

    /// Run `test` in a throwaway worktree of `candidate`. The verdict
    /// comes only from how the command ended. Its output is shown on stderr,
    /// and searched for the report of a failure if `batch` is one PR. It is
    /// empty for main itself.
    /// `main` is main's tip when main itself is tested, for
    /// [`Slots::tell_with`], which is told of every run but a quick check.
    fn run_tests(
        &self,
        test: TestCommand,
        main: Option<&str>,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        // Other runs may be going on: see `Slots`.
        self.slots.check_stop()?;
        let quick = test.quick;
        let started = Instant::now();
        let tested = self.run_command(test, base, candidate, batch, timeout);
        if !quick {
            let end = match &tested {
                Ok((Verdict::Pass, _)) => RunEnd::Passed,
                Ok((Verdict::Fail(_), _)) => RunEnd::Failed,
                Err(e) if TimeLimit::stopped(e) || self.slots.stopping() => RunEnd::Stopped,
                Err(_) => RunEnd::Untested,
            };
            self.slots.tell(&TestRun {
                base: main.unwrap_or(base),
                candidate: main.is_none().then_some(candidate),
                prs: &numbers(batch),
                took: started.elapsed(),
                end,
            });
        }
        tested
    }

    fn run_command(
        &self,
        test: TestCommand,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        // With several at once, or a time limit for the run, Ctrl-C is the
        // caller's to handle: a command it killed by itself would look like
        // failed tests.
        let own_group = self.slots.own_groups();
        let (mut decided, mut out_of_time) = (false, false);
        let slot = (self.slots.limit() > 1).then(|| self.slots.free().unwrap_or(0));
        let worktree = Worktree::add(self.git, candidate);
        // A larger batch is split and tested again: no one is ejected yet.
        let want_report = batch.len() == 1;
        let (mut log, mut took) = (None, Duration::ZERO);
        let status = worktree.as_ref().ok().map(|worktree| {
            let (mut cmd, created) =
                test_command(test.cmd, &worktree.dir, base, candidate, batch, slot);
            log = created;
            let started = Instant::now();
            let status = run_limited(&mut cmd, timeout, own_group, || {
                if let Some(log) = &mut log {
                    log.echo(LOG_ECHO);
                }
                // An error comes up again in `next_result`.
                let _ = self.slots.poll();
                let limit = self.slots.time_limit();
                if limit.is_some_and(|limit| limit.stops(&mut decided)) {
                    out_of_time = true;
                    return Err(std::io::Error::other("out of time"));
                }
                self.slots.check_stop().map_err(std::io::Error::other)
            });
            took = started.elapsed();
            if let Some(log) = &mut log {
                log.finish();
            }
            status
        });
        // The error of `worktree add`, or removes the worktree.
        drop(worktree?);
        self.slots.check_stop()?;
        if out_of_time {
            return Err(TimeLimit::error(&numbers(batch)));
        }
        let status = status
            .context("no worktree to test in")?
            .context("running the test command")?;
        let (verdict, stage) = outcome(status, test.quick, timeout, &numbers(batch), log.as_ref())?;
        if let Some(limit) = self.slots.time_limit().filter(|_| !test.quick) {
            limit.note(took);
        }
        if stage.is_some() && !test.quick && self.slots.keeps_log_of(batch.len()) {
            self.slots.keep(FailedRun::new(
                candidate,
                status.is_none(),
                took,
                log.as_ref(),
            ));
        }
        let report = stage.filter(|_| want_report).map(|stage| {
            let text = log.as_ref().and_then(TestLog::text);
            log_report(stage, text.as_deref())
        });
        Ok((verdict, report))
    }

    /// Run `test` on `candidate`, built on `tip` from `batch`.
    fn test_batch(
        &self,
        test: TestCommand,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.run_tests(test, None, tip, candidate, batch, timeout)
    }

    /// Run `test` on a commit with main's exact tree whose merge base with
    /// `YONK_QUEUE_BASE` is an empty commit, so that a test command that looks
    /// at what changed (`yonk verify`) sees every file of main as changed.
    fn run_on_main(
        &self,
        test: TestCommand,
        tip: &str,
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        let commit = |args: &[&str]| Ok(self.git.run(args)?.trim().to_string());
        let no_files = self.git.run_stdin(&["mktree"], b"")?;
        let empty = commit(&["commit-tree", no_files.trim(), "-m", "empty (yonk queue)"])?;
        let tree = format!("{tip}^{{tree}}");
        let msg = "Test main (yonk queue)";
        let main = commit(&["commit-tree", &tree, "-p", tip, "-p", &empty, "-m", msg])?;
        Ok(self
            .run_tests(test, Some(tip), &empty, &main, &[], timeout)?
            .0)
    }

    /// Merge `batch` onto `tip`: the result, how many PRs from the front of
    /// `batch` a merged candidate holds, and, if that is not all of them, why
    /// the batch ends there.
    pub(super) fn merge_batch(
        &self,
        method: Method,
        tip: &str,
        batch: &[&Entry],
    ) -> Result<(Build, usize, Option<String>)> {
        let all = batch.len();
        // Heads that main holds as squash commits only.
        let mut squashed = BTreeSet::new();
        // Every PR must be fine on main by itself, even one that an earlier PR
        // of the batch would fix.
        for e in batch {
            let reject = |reason: String| Ok((Build::Reject { pr: e.pr, reason }, all, None));
            if !self.have_head(e)? {
                return reject(head_not_found(e));
            }
            if self.git.is_ancestor(&e.head, tip)? {
                return reject("already on main".into());
            }
            if self.git.run(&["merge-base", tip, &e.head]).is_err() {
                return reject("no common history with main".into());
            }
            let landed = match self.squashed_heads(tip, &e.head)? {
                Ok(heads) => heads,
                Err(pr) => {
                    return reject(format!(
                        "main holds PR #{pr} as a squash commit and its head can't be \
                         fetched: update this PR with main"
                    ))
                }
            };
            let history = self.with_heads(tip, &landed)?;
            if !landed.is_empty() && self.git.is_ancestor(&e.head, &history)? {
                return reject("already on main".into());
            }
            squashed.extend(landed);
            if let Some(check) = &self.strict_check {
                if let Some(reason) = check(&self.git.repo, &history, &e.head)? {
                    return reject(match self.clashing_pr(check, tip, &e.head, &reason) {
                        Some(pr) => clash_reason(&reason, pr),
                        None => reason,
                    });
                }
            }
        }
        let titles = match method {
            Method::Merge => BTreeMap::new(),
            Method::Squash => state::load(self.git, self.remote.as_deref())?.state.titles,
        };
        // Merges happen on a chain of merge commits, so that a PR that builds
        // on an earlier one has the same merge base with both methods. With
        // squash, `candidate` follows it with the same trees.
        let mut cur = self.with_heads(tip, &squashed)?;
        let mut candidate = tip.to_string();
        let mut merges = Vec::new();
        let mut clash = None;
        for (i, e) in batch.iter().enumerate() {
            let ids = |prs: &[&Entry]| {
                let ids: Vec<String> = prs.iter().map(|e| format!("#{}", e.pr)).collect();
                ids.join(" ")
            };
            let tree = match self.merge_tree(&cur, &e.head)? {
                Ok(tree) => tree,
                Err(files) => {
                    let mut with = "main".to_string();
                    if i > 0 {
                        with = format!("main + {}", ids(&batch[..i]));
                    }
                    let reason =
                        format!("PR #{} conflicts with {with}: {}", e.pr, files.join(", "));
                    return Ok((Build::Conflict(reason), all, None));
                }
            };
            // The first PR was checked against `tip` above. A later one that
            // clashes with the PRs before it may be fine without them, so the
            // batch ends here and it is checked again on the next main.
            if let (Some(check), true) = (&self.strict_check, i > 0) {
                if let Some(reason) = check(&self.git.repo, &cur, &e.head)? {
                    clash = Some(format!(
                        "PR #{} clashes with {} in its batch: {reason}",
                        e.pr,
                        ids(&batch[..i])
                    ));
                    break;
                }
            }
            let subject = queue_merge_subject(e.pr);
            let parents = ["commit-tree", &tree, "-p", &cur, "-p", &e.head];
            let message = ["-m", &subject, "-m", &version_trailer()];
            let merge = self
                .git
                .run(&[&parents[..], &message].concat())?
                .trim()
                .to_string();
            candidate = match method {
                Method::Merge => merge.clone(),
                Method::Squash => {
                    let title = titles.get(&e.pr).map(String::as_str);
                    self.squash_commit(&tree, &candidate, &cur, e, title)?
                }
            };
            merges.push(Merged {
                pr: e.pr,
                head: &e.head,
                into: std::mem::replace(&mut cur, merge),
            });
        }
        // Whatever built the candidate, nothing runs on it unless it kept
        // every change.
        let count = nothing_lost::check(self.git, tip, &candidate, &merges)?;
        let prs: Vec<String> = merges.iter().map(|m| format!("#{}", m.pr)).collect();
        eprintln!(
            "yonk: the merge of {} lost nothing: {} paths checked, {} left to the merge",
            prs.join(" "),
            count.checked,
            count.left_out
        );
        Ok((Build::Merged(candidate), merges.len(), clash))
    }

    /// The commits of `args`, a `git rev-list`, with their messages.
    fn messages(&self, args: &[&str]) -> Result<Vec<(String, String)>> {
        let format = [
            "rev-list",
            "--no-commit-header",
            "--encoding=UTF-8",
            "--format=%H%x00%B%x00",
        ];
        let out = self.git.run(&[&format[..], args].concat())?;
        let mut fields = out.split('\0');
        let mut commits = Vec::new();
        while let (Some(id), Some(message)) = (fields.next(), fields.next()) {
            commits.push((id.trim_start().to_string(), message.to_string()));
        }
        Ok(commits)
    }

    /// The PRs of `candidate`, built on `tip`, with their heads. `None` if one
    /// of its commits doesn't say.
    pub(super) fn prs_in(&self, tip: &str, candidate: &str) -> Result<Option<Vec<(u64, String)>>> {
        let range = format!("{tip}..{candidate}");
        let mut prs = Vec::new();
        for (id, message) in self.messages(&["--first-parent", &range, "--"])? {
            if message.trim_end() == HISTORY {
                continue;
            }
            if let Some(pr) = message.lines().next().and_then(queue_merge_pr) {
                prs.push((pr, self.git.commit(&format!("{id}^2"))?));
            } else if let Some((pr, head)) = squashed(&message) {
                prs.push((pr, head.to_string()));
            } else {
                return Ok(None);
            }
        }
        Ok(Some(prs))
    }

    /// The heads of the PRs that main got as squash commits since `head`
    /// branched off, present in the repository. `Err` names a PR whose head
    /// can't be had: merging without it could undo what `head` did to it.
    pub fn squashed_heads(
        &self,
        tip: &str,
        head: &str,
    ) -> Result<std::result::Result<BTreeSet<String>, u64>> {
        let grep = format!("--grep=^{SQUASHED}");
        let not_head = format!("^{head}");
        let log = self.messages(&["--first-parent", &grep, tip, &not_head, "--"])?;
        let mut heads = BTreeSet::new();
        for (_, message) in log {
            let Some((pr, head)) = squashed(&message) else {
                continue;
            };
            let entry = Entry {
                pr,
                head: head.to_string(),
                touches: Vec::new(),
            };
            if !self.have_head(&entry)? {
                return Ok(Err(pr));
            }
            heads.insert(entry.head);
        }
        Ok(Ok(heads))
    }

    /// `tip` as main would be had the squashed `heads` been merged instead: a
    /// commit with its tree that also has them as parents. Never lands.
    pub fn with_heads(&self, tip: &str, heads: &BTreeSet<String>) -> Result<String> {
        if heads.is_empty() {
            return Ok(tip.to_string());
        }
        let tree = format!("{tip}^{{tree}}");
        let mut args = vec!["commit-tree", &tree, "-m", HISTORY, "-p", tip];
        for head in heads {
            args.extend(["-p", head]);
        }
        Ok(self.git.run(&args)?.trim().to_string())
    }

    /// The squash commit of `entry` on `parent`: `tree`, with the message and
    /// author taken from the commits `entry` adds to `before`.
    fn squash_commit(
        &self,
        tree: &str,
        parent: &str,
        before: &str,
        entry: &Entry,
        title: Option<&str>,
    ) -> Result<String> {
        const FORMAT: &str = "--format=%an%x00%ae%x00%s%x00\
                              %(trailers:key=Co-authored-by,valueonly,separator=%x01)%x00";
        let not_before = format!("^{before}");
        let log = |args: &[&str]| {
            let start = ["log", "--no-show-signature", "--encoding=UTF-8", FORMAT];
            self.git.run(&[&start[..], args].concat())
        };
        let mut out = log(&[
            "--no-merges",
            "--topo-order",
            "--reverse",
            &entry.head,
            &not_before,
            "--",
        ])?;
        // Only merges: take the head.
        if out.trim().is_empty() {
            out = log(&["-n", "1", &entry.head, "--"])?;
        }
        let fields: Vec<&str> = out.split('\0').collect();
        let commits: Vec<[&str; 4]> = fields
            .chunks_exact(4)
            .map(|c| [c[0].trim_start(), c[1], c[2], c[3]])
            .collect();
        let [name, email, subject, _] = *commits.first().context("the PR has no commit")?;

        let title = [title.unwrap_or_default(), subject]
            .into_iter()
            .map(one_line)
            .find(|t| !t.is_empty())
            .unwrap_or_else(|| "Pull request".into());
        let number = format!("(#{})", entry.pr);
        let subject = match title.ends_with(&number) {
            true => title,
            false => format!("{title} {number}"),
        };

        // Everyone but the author, once per address.
        let mut seen = BTreeSet::from([email.to_lowercase()]);
        let mut trailers = String::new();
        for [name, email, _, listed] in &commits {
            let own = format!("{name} <{email}>");
            for who in std::iter::once(own.as_str()).chain(listed.split('\x01')) {
                let who = one_line(who);
                let address = who
                    .rsplit_once('<')
                    .map_or(who.as_str(), |(_, rest)| rest.trim_end_matches('>'));
                if !who.is_empty() && seen.insert(address.to_lowercase()) {
                    trailers.push_str(&format!("Co-authored-by: {who}\n"));
                }
            }
        }
        trailers.push_str(&version_trailer());
        // Always the last line: see `VERSION_TRAILER`.
        trailers.push_str(&format!("\n{SQUASHED}#{} {}", entry.pr, entry.head));

        let mut cmd = self.git.command(&[
            "commit-tree",
            tree,
            "-p",
            parent,
            "-m",
            &subject,
            "-m",
            &trailers,
        ]);
        if !name.is_empty() && !email.is_empty() {
            cmd.env("GIT_AUTHOR_NAME", name)
                .env("GIT_AUTHOR_EMAIL", email);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .context("running git commit-tree")?;
        if !out.status.success() {
            bail!(
                "git commit-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// The PR landed by this queue that made `check` report `reason` for
    /// `head` on `tip`, if that is clear. It only improves the message, so any
    /// error here means `None`.
    fn clashing_pr(&self, check: &Check, tip: &str, head: &str, reason: &str) -> Option<u64> {
        let base = self.git.run(&["merge-base", tip, head]).ok()?;
        let not_base = format!("^{}", base.trim());
        let log = self
            .messages(&["--first-parent", "--reverse", tip, &not_base])
            .ok()?;
        // Main since the PR branched off, oldest first.
        let commits: Vec<(&str, Option<u64>)> = log
            .iter()
            .map(|(id, message)| (id.as_str(), queued_pr(message)))
            .collect();
        if commits.iter().all(|(_, pr)| pr.is_none()) {
            return None;
        }
        let finding = |commit: &str| check(&self.git.repo, commit, head).ok();
        let before = self.git.rev_parse(&format!("{}^1", commits[0].0)).ok()??;
        if finding(&before)?.is_some() {
            return None;
        }
        // Bisect for a commit with a finding whose parent has none: `commits`
        // before `lo` ends clean, and `commits[hi]` has `found`.
        let (mut lo, mut hi) = (0, commits.len() - 1);
        let mut found = reason.to_string();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match finding(commits[mid].0)? {
                Some(f) => (hi, found) = (mid, f),
                None => lo = mid + 1,
            }
        }
        commits[hi].1.filter(|_| found == reason)
    }

    /// Why `entry` conflicts with `tip`: the first function both changed, and
    /// the queued PR that landed the other change, as far as they are known.
    fn explain_conflict(&self, tip: &str, entry: &Entry, reason: &str) -> Report {
        /// Conflicted files to look for a function in.
        const FILES: usize = 20;
        /// Longest `path::function` a report shows whole.
        const LONGEST: usize = 160;

        let mut report = Report::new(Stage::Conflict);
        // It names every conflicted file.
        report.set_log(reason);
        let Some(history) = self.history(tip, &entry.head) else {
            return report;
        };
        let Ok(Err(paths)) = self.merge_tree(&history, &entry.head) else {
            return report;
        };
        let Ok(base) = self.git.run(&["merge-base", &history, &entry.head]) else {
            return report;
        };
        let base = base.trim();
        let named = paths.iter().take(FILES).find_map(|path| {
            let name = self.conflicted_entity(base, tip, &entry.head, path)?;
            Some((path, name))
        });
        let (path, name) = match (&named, &paths[..]) {
            (Some((path, name)), _) => (*path, Some(name.as_str())),
            (None, [path, ..]) => (path, None),
            (None, []) => return report,
        };
        let function = name.map(|name| {
            let full = format!("{path}::{name}");
            match full.len() > LONGEST {
                true => name.to_string(),
                false => full,
            }
        });
        report.set_clash(self.changed_by(base, tip, path, name), function.as_deref());
        report
    }

    /// The first entity of `path` that conflicts when `theirs` is merged into
    /// `ours`.
    fn conflicted_entity(
        &self,
        base: &str,
        ours: &str,
        theirs: &str,
        path: &str,
    ) -> Option<String> {
        let read = |rev: &str| blob_text(self.git, &format!("{rev}:{path}"));
        // Added by both: no base. Deleted by one: no function to name.
        let (base, ours, theirs) = (read(base).unwrap_or_default(), read(ours)?, read(theirs)?);
        let options = merge::MergeOptions::default();
        let merged =
            merge::merge_files_report(Path::new(path), &base, &ours, &theirs, &options).ok()?;
        let input = packet::PacketInput {
            path,
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: merged.outcome.text(),
            marker_size: 0,
        };
        let packet = packet::build(&input, packet::Intent::default());
        packet.conflicts.into_iter().find_map(|c| c.entity)
    }

    /// The queued PR that changed `entity` of `path` (or the file, if no
    /// entity is known) on main after `base`, if nothing else did.
    fn changed_by(&self, base: &str, tip: &str, path: &str, entity: Option<&str>) -> Option<u64> {
        /// More changes to one file than this are not looked at.
        const COMMITS: usize = 200;
        let commits = self
            .messages(&[
                "--first-parent",
                &format!("--max-count={}", COMMITS + 1),
                tip,
                &format!("^{base}"),
                "--",
                // From the root: the repository path may be a subdirectory.
                &format!(":(top,literal){path}"),
            ])
            .ok()?;
        if commits.len() > COMMITS {
            return None;
        }
        let changed = |commit: &str| {
            let Some(name) = entity else { return true };
            let read = |rev: &str| blob_text(self.git, &format!("{rev}:{path}"));
            match (read(&format!("{commit}^1")), read(commit)) {
                (Some(old), Some(new)) => diff_entities(path, &old, &new)
                    .iter()
                    .any(|c| c.entity.as_deref() == Some(name)),
                // Added or deleted.
                _ => true,
            }
        };
        let mut by = commits.iter().filter(|(id, _)| changed(id));
        match (by.next(), by.next()) {
            (Some((_, message)), None) => queued_pr(message),
            _ => None,
        }
    }

    /// Whether a rejection of `entry` on `tip` came from the strict check, not
    /// from one of the reasons the queue has itself.
    fn rejected_by_check(&self, tip: &str, entry: &Entry) -> bool {
        self.strict_check.is_some()
            && is_commit_id(&entry.head)
            && matches!(self.git.rev_parse(&entry.head), Ok(Some(_)))
            && self
                .history(tip, &entry.head)
                .is_some_and(|h| matches!(self.git.is_ancestor(&entry.head, &h), Ok(false)))
            && self.git.run(&["merge-base", tip, &entry.head]).is_ok()
    }

    /// [`GitBackend::with_heads`] for one PR, if it can be told.
    pub(super) fn history(&self, tip: &str, head: &str) -> Option<String> {
        let heads = self.squashed_heads(tip, head).ok()?.ok()?;
        self.with_heads(tip, &heads).ok()
    }
}

/// Whether `head` is a full commit id. Whoever can push writes the heads in the
/// queue's ref, and git takes one like `+a:b` or `--option` for more than a
/// commit: none reaches git without this check.
pub(super) fn is_commit_id(head: &str) -> bool {
    matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `head` to show or record: quoted, on one line and never blank unless it is
/// a commit id.
pub(super) fn head_name(head: &str) -> String {
    match is_commit_id(head) {
        true => head.to_string(),
        false => format!("{:?}", one_line(head)).replace("##[", "## ["),
    }
}

/// Why `entry` is sent back if [`GitBackend::have_head`] says no.
pub(super) fn head_not_found(entry: &Entry) -> String {
    format!("head {} not found", head_name(&entry.head))
}

/// The PR and head of a squash commit of this queue, from its message.
fn squashed(message: &str) -> Option<(u64, &str)> {
    let message = message.trim_end();
    let subject = message.lines().next()?;
    let trailer = message.lines().next_back()?.strip_prefix(SQUASHED)?;
    let (pr, head) = trailer.strip_prefix('#')?.split_once(' ')?;
    let pr: u64 = pr.parse().ok()?;
    // A copy of the trailer in another commit, such as a revert, doesn't count.
    (is_commit_id(head) && subject.ends_with(&format!("(#{pr})"))).then_some((pr, head))
}

/// A commit of main that the queue made, as its message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landing {
    /// [`Method::Merge`]: the head is the second parent.
    Merge { pr: u64 },
    /// [`Method::Squash`]: `head` is what it was made from.
    Squash { pr: u64, head: String },
}

/// The [`Landing`] that `message` is of, if the queue made the commit.
pub fn landing(message: &str) -> Option<Landing> {
    match message.lines().next().and_then(queue_merge_pr) {
        Some(pr) => Some(Landing::Merge { pr }),
        None => squashed(message).map(|(pr, head)| Landing::Squash {
            pr,
            head: head.to_string(),
        }),
    }
}

/// The PR a commit of main was made from, by either [`Method`].
fn queued_pr(message: &str) -> Option<u64> {
    let merged = message.lines().next().and_then(queue_merge_pr);
    merged.or_else(|| squashed(message).map(|(pr, _)| pr))
}

/// `text` without line breaks and other control characters, at most
/// [`TITLE_LIMIT`] characters.
pub(super) fn one_line(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    let line: String = words.join(" ").chars().take(TITLE_LIMIT).collect();
    line.trim_end().to_string()
}

/// `reason`, with the PR that caused it.
fn clash_reason(reason: &str, pr: u64) -> String {
    format!("{reason} (clashes with PR #{pr})")
}

/// The PR of a [`clash_reason`].
fn clash_reason_pr(reason: &str) -> Option<u64> {
    let (_, pr) = reason
        .strip_suffix(')')?
        .rsplit_once(" (clashes with PR #")?;
    pr.parse().ok()
}

/// The line that says which Yonk built a commit.
fn version_trailer() -> String {
    format!("{VERSION_TRAILER}{}", super::VERSION)
}

/// The subject of the commit that merges PR `pr` into a candidate.
fn queue_merge_subject(pr: u64) -> String {
    format!("Merge PR #{pr} (yonk queue)")
}

/// The PR of a [`queue_merge_subject`].
fn queue_merge_pr(subject: &str) -> Option<u64> {
    subject
        .strip_prefix("Merge PR #")?
        .strip_suffix(" (yonk queue)")?
        .parse()
        .ok()
}

impl Backend for GitBackend<'_> {
    fn tip(&mut self) -> Result<String> {
        let tip = match &self.remote {
            None => self.git.commit(&self.main_ref())?,
            Some(remote) => {
                let spec = format!("+{}:{}", self.main_ref(), Self::TRACK);
                self.git
                    .run(&["fetch", "--quiet", "--no-tags", remote, &spec])?;
                self.git.commit(Self::TRACK)?
            }
        };
        self.slots.set_tip(&tip);
        Ok(tip)
    }

    /// Never a candidate that lacks some of `batch`: a caller that knows only
    /// this method would take them all as landed. A batch that
    /// [`Backend::build_prefix`] would end early is a conflict here.
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        Ok(match self.merge_batch(Method::Merge, tip, batch)? {
            (_, _, Some(clash)) => Build::Conflict(clash),
            (build, _, None) => build,
        })
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        let (build, built, _) = self.merge_batch(Method::Merge, tip, batch)?;
        Ok((build, built))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.test_within(tip, candidate, batch, None)
    }

    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        match build {
            Build::Merged(_) => None,
            Build::Conflict(reason) => Some(self.explain_conflict(tip, entry, reason)),
            Build::Reject { reason, .. } => self.rejected_by_check(tip, entry).then(|| {
                let mut report = Report::new(Stage::SemanticCheck);
                report.set_log(reason);
                report.set_clash(clash_reason_pr(reason), None);
                report
            }),
        }
    }

    /// The answer of the function given to [`Slots::blame_with`], if any.
    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        let (Some(culprits), Some(run)) = (self.slots.culprits(), self.slots.take(candidate))
        else {
            return Ok(Vec::new());
        };
        culprits(&FailedBatch {
            base: tip,
            candidate,
            batch,
            timeout,
            timed_out: run.timed_out,
            took: run.took,
            log: run.log.as_ref(),
            backend: self,
        })
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        Ok(self.test_report(tip, candidate, batch, timeout)?.0)
    }

    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.test_batch(self.full_tests(), tip, candidate, batch, timeout)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        Ok(Some(self.run_on_main(self.full_tests(), tip, timeout)?))
    }

    fn parallel_limit(&self) -> usize {
        self.slots.limit()
    }

    fn start_test(
        &mut self,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Ticket> {
        self.slots.check_stop()?;
        let Some(slot) = self.slots.free() else {
            bail!("all {} test slots are busy", self.slots.limit());
        };
        // Nothing started, so the slots can't tell of it.
        let untested = |_: &Error| {
            self.slots.tell(&TestRun {
                base,
                candidate: Some(candidate),
                prs: &numbers(batch),
                took: Duration::ZERO,
                end: RunEnd::Untested,
            });
        };
        let worktree = Worktree::add(self.git, candidate).inspect_err(untested)?;
        let (mut cmd, log) = test_command(
            &self.test_cmd,
            &worktree.dir,
            base,
            candidate,
            batch,
            (self.slots.limit() > 1).then_some(slot),
        );
        // Its own group, so that it can be stopped with all it started.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let child = cmd
            .spawn()
            .context("running the test command")
            .inspect_err(untested)?;
        Ok(self.slots.add(Run {
            ticket: Ticket(0),
            slot,
            base: base.to_string(),
            candidate: candidate.to_string(),
            child,
            reaped: false,
            log,
            _worktree: worktree,
            started: Instant::now(),
            timeout,
            late_decided: false,
            want_report: batch.len() == 1,
            keep_log: self.slots.keeps_log_of(batch.len()),
            prs: numbers(batch),
        }))
    }

    fn next_result(&mut self) -> Result<Ended> {
        self.slots.next()
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<()> {
        self.slots.cancel(ticket);
        Ok(())
    }

    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        let main = self.main_ref();
        let Some(remote) = self.remote.clone() else {
            return pause::land_local(self, tip, candidate);
        };
        for _ in 0..pause::TRIES {
            let gate = pause::Gate::open(self, &remote, tip, candidate)?;
            if gate.push(self.git, &remote, &main, tip, candidate)? {
                self.git.run(&["update-ref", Self::TRACK, candidate])?;
                return Ok(true);
            }
            // Rejected because main moved, because the queue was paused
            // meanwhile, or a real failure?
            if self.tip()? != tip {
                return Ok(false);
            }
            if !gate.moved(self.git, &remote)? {
                bail!("pushing {candidate} to {remote} {main} failed")
            }
        }
        Ok(false)
    }
}

/// [`GitBackend`] with the choices a run makes: a quick check, a shell command
/// that runs like the test command, before it, the [`Method`], and what to do
/// about changed CI files. Without a command, with [`Method::Merge`] and
/// [`CiChanges::Allow`] it is the same as the inner backend.
pub struct QuickBackend<'a> {
    pub inner: GitBackend<'a>,
    pub quick_cmd: Option<String>,
    pub method: Method,
    pub ci_changes: CiChanges,
}

impl QuickBackend<'_> {
    fn quick(&self) -> Result<TestCommand<'_>> {
        let cmd = self.quick_cmd.as_deref().context("no quick check is set")?;
        Ok(TestCommand { cmd, quick: true })
    }
}

/// Forwards every method: one left out would silently get its default.
impl Backend for QuickBackend<'_> {
    fn tip(&mut self) -> Result<String> {
        self.inner.tip()
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        Ok(
            match self
                .inner
                .guarded_batch(self.ci_changes, self.method, tip, batch)?
            {
                (_, _, Some(clash)) => Build::Conflict(clash),
                (build, _, None) => build,
            },
        )
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        let (build, built, _) =
            self.inner
                .guarded_batch(self.ci_changes, self.method, tip, batch)?;
        Ok((build, built))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.inner.test(tip, candidate, batch)
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        self.inner.test_within(tip, candidate, batch, timeout)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.test_main(tip, timeout)
    }

    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner.test_report(tip, candidate, batch, timeout)
    }

    fn quick_enabled(&self) -> bool {
        self.quick_cmd.is_some()
    }

    fn quick_test(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner
            .test_batch(self.quick()?, tip, candidate, batch, timeout)
    }

    fn quick_test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        Ok(Some(self.inner.run_on_main(self.quick()?, tip, timeout)?))
    }

    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        match build {
            // Not a finding of the strict check. The reason says it all, and
            // without a report no `--fix-command` runs on it.
            Build::Reject { reason, .. } if reason.starts_with(CI_FILES) => None,
            _ => self.inner.explain_build(tip, entry, build),
        }
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        self.inner.blame(tip, candidate, batch, timeout)
    }

    fn waiting(&self) -> Vec<Waiting> {
        self.inner.waiting()
    }

    fn parallel_limit(&self) -> usize {
        self.inner.parallel_limit()
    }

    fn start_test(
        &mut self,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Ticket> {
        self.inner.start_test(base, candidate, batch, timeout)
    }

    fn next_result(&mut self) -> Result<Ended> {
        self.inner.next_result()
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<()> {
        self.inner.cancel(ticket)
    }

    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        self.inner.land(tip, candidate)
    }
}

/// The default test command: `yonk verify` against the tip the candidate
/// was built on.
pub fn default_test_cmd(yonk: &Path) -> String {
    format!(
        "{} verify --base \"$YONK_QUEUE_BASE\"",
        sh_quote(&yonk.to_string_lossy())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[test]
    fn temp_paths_made_at_the_same_time_differ() {
        let paths: Vec<PathBuf> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| (0..2000).map(|_| temp_path("t")).collect::<Vec<_>>()))
                .collect();
            threads
                .into_iter()
                .flat_map(|t| t.join().unwrap())
                .collect()
        });
        assert_eq!(paths.iter().collect::<BTreeSet<_>>().len(), 16_000);
    }

    #[test]
    fn queue_merge_subjects() {
        assert_eq!(queue_merge_pr(&queue_merge_subject(12)), Some(12));
        for s in [
            "Merge PR #x (yonk queue)",
            "Merge PR #1",
            "Revert \"Merge PR #1 (yonk queue)\"",
            "",
        ] {
            assert_eq!(queue_merge_pr(s), None, "{s}");
        }
    }

    #[test]
    fn clash_reasons() {
        assert_eq!(clash_reason_pr(&clash_reason("a (b)", 12)), Some(12));
        for s in ["a", "a (clashes with PR #x)", "a (clashes with PR #1) b"] {
            assert_eq!(clash_reason_pr(s), None, "{s}");
        }
    }

    #[test]
    fn only_whole_color_codes_are_stripped() {
        for (text, want) in [
            ("\x1b[1;31mFAIL\x1b[0m \x1b[2Kx\x1b[m", "FAIL x"),
            ("\x1b[ghp_x", "\x1b[ghp_x"),
            ("\x1b[31", "\x1b[31"),
            ("a\x1b[", "a\x1b["),
            ("\x1b[é", "\x1b[é"),
        ] {
            assert_eq!(strip_colors(text), want, "{text:?}");
        }
    }

    /// A repository in the temp dir, removed on drop.
    struct Repo(Git);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.repo);
        }
    }

    impl Repo {
        fn new(name: &str) -> Repo {
            let repo = temp_path(name);
            std::fs::create_dir_all(&repo).unwrap();
            let git = Git { repo };
            git.run(&["init", "-q", "-b", "main"]).unwrap();
            git.run(&["commit", "-q", "--allow-empty", "-m", "init"])
                .unwrap();
            Repo(git)
        }

        /// A commit on top of `main` that adds `file`, queued as PR `pr`.
        fn pr(&self, pr: u64, file: &str) -> Entry {
            let git = &self.0;
            git.run(&["checkout", "-q", "--detach", "main"]).unwrap();
            std::fs::write(git.repo.join(file), "x\n").unwrap();
            git.run(&["add", "-A"]).unwrap();
            git.run(&["commit", "-q", "-m", file]).unwrap();
            Entry {
                pr,
                head: git.commit("HEAD").unwrap(),
                touches: vec![Touch::file(file)],
            }
        }

        fn backend(&self, check: Check) -> GitBackend<'_> {
            GitBackend {
                git: &self.0,
                remote: None,
                main: "main".into(),
                test_cmd: "true".into(),
                // No file changes on both sides, so no merge driver runs.
                yonk: "false".into(),
                strict_check: Some(check),
                slots: Default::default(),
            }
        }
    }

    /// Whether `commit` has `file`.
    fn has(repo: &Path, commit: &str, file: &str) -> bool {
        let git = Git { repo: repo.into() };
        !git.run(&["ls-tree", "--name-only", commit, file])
            .unwrap()
            .is_empty()
    }

    /// A finding when one side has `a` and the other has `b`.
    fn a_clashes_with_b(repo: &Path, base: &str, head: &str) -> Option<String> {
        let clash = |x, y| has(repo, x, "a") && has(repo, y, "b");
        (clash(base, head) || clash(head, base)).then(|| "a and b".to_string())
    }

    /// Runs that are killed or never start are told of too.
    #[cfg(unix)]
    #[test]
    fn whoever_listens_is_told_how_each_run_ended() {
        let repo = Repo::new("told");
        let one = repo.pr(1, "a");
        let told = Arc::new(Mutex::new(Vec::new()));
        let seen = told.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let mut backend = repo.backend(Box::new(|_, _, _| Ok(None)));
        backend.slots = Slots::new(2)
            .stop_on(stop.clone())
            .tell_with(Box::new(move |run| {
                let candidate = run.candidate.map(str::to_string);
                let mut seen = seen.lock().unwrap();
                seen.push((run.end, candidate, run.prs.to_vec()));
            }));
        let tip = backend.tip().unwrap();
        let Build::Merged(built) = backend.build(&tip, &[&one]).unwrap() else {
            panic!("no merge");
        };
        let start = |backend: &mut GitBackend, cmd: &str| {
            backend.test_cmd = cmd.into();
            backend.start_test(&tip, &built, &[&one], None)
        };

        let cancelled = start(&mut backend, "sleep 30").unwrap();
        backend.cancel(cancelled).unwrap();
        start(&mut backend, "exit 75").unwrap();
        assert!(backend.next_result().unwrap().1.is_err());
        start(&mut backend, "sleep 30").unwrap();
        stop.store(true, Ordering::SeqCst);
        assert!(backend.next_result().is_err());
        stop.store(false, Ordering::SeqCst);
        // Given up with the backend.
        start(&mut backend, "sleep 30").unwrap();
        drop(backend);

        let ends = [
            RunEnd::Cancelled,
            RunEnd::Untested,
            RunEnd::Stopped,
            RunEnd::Stopped,
        ];
        let want = ends.map(|end| (end, Some(built.clone()), vec![1]));
        assert_eq!(*told.lock().unwrap(), want);
    }

    #[test]
    fn a_clash_in_the_batch_ends_it_and_is_named_once_landed() {
        let repo = Repo::new("clash");
        let (one, two) = (repo.pr(1, "a"), repo.pr(2, "b"));
        let bases = Arc::new(Mutex::new(Vec::new()));
        let seen = bases.clone();
        let mut backend = repo.backend(Box::new(move |repo, base, head| {
            // The commit must exist in the repository the check runs in.
            let git = Git { repo: repo.into() };
            seen.lock().unwrap().push(git.commit(base)?);
            Ok(a_clashes_with_b(repo, base, head))
        }));
        let tip = backend.tip().unwrap();

        let (build, built) = backend.build_prefix(&tip, &[&one, &two]).unwrap();
        let Build::Merged(candidate) = build else {
            panic!("{build:?}");
        };
        assert_eq!(built, 1);
        assert!(has(&repo.0.repo, &candidate, "a"));
        assert!(!has(&repo.0.repo, &candidate, "b"));
        assert_eq!(
            *bases.lock().unwrap(),
            [tip.clone(), tip.clone(), candidate.clone()]
        );

        // `build` can't say that PR 2 is missing, so it must not merge.
        assert_eq!(
            backend.build(&tip, &[&one, &two]).unwrap(),
            Build::Conflict("PR #2 clashes with #1 in its batch: a and b".into())
        );

        // Once PR 1 is on main, PR 2 is rejected on its own.
        assert!(backend.land(&tip, &candidate).unwrap());
        assert_eq!(
            backend.build_prefix(&candidate, &[&two]).unwrap().0,
            Build::Reject {
                pr: 2,
                reason: "a and b (clashes with PR #1)".into()
            }
        );
    }

    #[test]
    fn the_clashing_pr_is_found_among_others_and_only_if_clear() {
        let repo = Repo::new("culprit");
        let late = repo.pr(9, "b");
        let batch = [repo.pr(1, "x"), repo.pr(2, "a"), repo.pr(3, "y")];
        let batch: Vec<&Entry> = batch.iter().collect();
        let mut backend = repo.backend(Box::new(|r, b, h| Ok(a_clashes_with_b(r, b, h))));
        let tip = backend.tip().unwrap();
        let (build, built) = backend.build_prefix(&tip, &batch).unwrap();
        let Build::Merged(main) = build else {
            panic!("{build:?}");
        };
        assert_eq!(built, 3);
        let mut reason = |check: Check| {
            backend.strict_check = Some(check);
            match backend.build(&main, &[&late]).unwrap() {
                Build::Reject { pr: 9, reason } => reason,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            reason(Box::new(|r, b, h| Ok(a_clashes_with_b(r, b, h)))),
            "a and b (clashes with PR #2)"
        );
        // Broken before any of them landed: no PR of the queue is to blame.
        assert_eq!(
            reason(Box::new(|_, _, _| Ok(Some("broken".into())))),
            "broken"
        );
        // A different finding at the commit that brought the first one.
        assert_eq!(
            reason(Box::new(|r, b, h| {
                Ok(a_clashes_with_b(r, b, h).map(|f| format!("{f}, y: {}", has(r, b, "y"))))
            })),
            "a and b, y: true"
        );
        // Failing to find the PR doesn't change the rejection.
        let at = main.clone();
        assert_eq!(
            reason(Box::new(move |_, base, _| {
                if base != at {
                    bail!("check crashed");
                }
                Ok(Some("broken".into()))
            })),
            "broken"
        );
    }

    #[test]
    fn a_pr_broken_on_main_is_rejected_even_if_the_batch_fixes_it() {
        let repo = Repo::new("fixed");
        let (one, two) = (repo.pr(1, "a"), repo.pr(2, "b"));
        let mut backend = repo.backend(Box::new(|repo, base, head| {
            let broken = has(repo, head, "b") && !has(repo, base, "a");
            Ok(broken.then(|| "b needs a".to_string()))
        }));
        let tip = backend.tip().unwrap();
        assert_eq!(
            backend.build_prefix(&tip, &[&one, &two]).unwrap().0,
            Build::Reject {
                pr: 2,
                reason: "b needs a".into()
            }
        );
    }

    #[test]
    fn an_error_from_the_check_on_the_batch_aborts() {
        let repo = Repo::new("error");
        let (one, two) = (repo.pr(1, "a"), repo.pr(2, "b"));
        let mut backend = repo.backend(Box::new(|repo, base, _| {
            if has(repo, base, "a") {
                bail!("check crashed");
            }
            Ok(None)
        }));
        let tip = backend.tip().unwrap();
        let err = backend.build_prefix(&tip, &[&one, &two]).unwrap_err();
        assert_eq!(err.to_string(), "check crashed");
    }

    /// Git runs `sh merge %O %A %B %P` at the top of the work tree, so this
    /// file there is the driver: it logs what it is told, then merges lines.
    #[cfg(unix)]
    const DRIVER: &str = r#"{
  echo "dir=$GIT_DIR"
  env | sed -n 's/^\(GITHEAD_[^=]*\)=.*/\1/p'
  echo "head=$(git rev-parse HEAD)"
} >> driver.log
git merge-file "$2" "$1" "$3"
"#;

    #[cfg(unix)]
    impl Repo {
        /// Commit `text` as `f.txt` on top of `parents`.
        fn commit_text(&self, text: &str, parents: &[&str]) -> String {
            let git = &self.0;
            let blob = git
                .run_stdin(&["hash-object", "-w", "--stdin"], text.as_bytes())
                .unwrap();
            let entry = format!("100644 blob {}\tf.txt\n", blob.trim());
            let tree = git.run_stdin(&["mktree"], entry.as_bytes()).unwrap();
            let mut args = vec!["commit-tree", tree.trim(), "-m", "x"];
            for p in parents {
                args.extend(["-p", p]);
            }
            git.run(&args).unwrap().trim().to_string()
        }

        /// Merge with [`DRIVER`], git running in `at`: the merged `f.txt` and
        /// the driver's log.
        fn merge_logged(&self, at: &Path, ours: &str, theirs: &str) -> (String, String) {
            let top = &self.0.repo;
            std::fs::write(top.join("merge"), DRIVER).unwrap();
            let git = Git { repo: at.into() };
            let backend = GitBackend {
                git: &git,
                yonk: "/bin/sh".into(),
                strict_check: None,
                ..self.backend(Box::new(|_, _, _| Ok(None)))
            };
            let tree = backend.merge_tree(ours, theirs).unwrap().unwrap();
            let log = std::fs::read_to_string(top.join("driver.log")).unwrap();
            std::fs::remove_file(top.join("driver.log")).unwrap();
            let text = self.0.run(&["show", &format!("{tree}:f.txt")]).unwrap();
            (text, log)
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_driver_is_told_both_commits() {
        let repo = Repo::new("commits");
        let head = repo.0.commit("HEAD").unwrap();
        let base = repo.commit_text("1\n2\n3\n4\n5\n6\n7\n", &[&head]);
        let ours = repo.commit_text("one\n2\n3\n4\n5\n6\n7\n", &[&base]);
        let theirs = repo.commit_text("1\n2\n3\n4\n5\n6\nseven\n", &[&base]);
        let sub = repo.0.repo.join("sub");
        std::fs::create_dir(&sub).unwrap();
        for at in [&repo.0.repo, &sub] {
            let (text, log) = repo.merge_logged(at, &ours, &theirs);
            assert_eq!(text, "one\n2\n3\n4\n5\n6\nseven\n");
            let lines: Vec<&str> = log.lines().collect();
            let [dir, githead, driver_head] = lines[..] else {
                panic!("{log}");
            };
            assert_eq!(githead, format!("GITHEAD_{theirs}"));
            assert_eq!(driver_head, format!("head={ours}"));
            let dir = Path::new(dir.strip_prefix("dir=").unwrap());
            assert!(dir.is_absolute() && !dir.exists(), "{log}");
            assert_eq!(repo.0.commit("HEAD").unwrap(), head);
        }
    }

    #[cfg(unix)]
    #[test]
    fn several_merge_bases_merge_without_the_commits() {
        let repo = Repo::new("criss-cross");
        let head = repo.0.commit("HEAD").unwrap();
        let base = repo.commit_text("1\n2\n3\n4\n5\n6\n7\n", &[&head]);
        let a = repo.commit_text("one\n2\n3\n4\n5\n6\n7\n", &[&base]);
        let b = repo.commit_text("1\n2\n3\n4\n5\n6\nseven\n", &[&base]);
        let ours = repo.commit_text("ONE\n2\n3\n4\n5\n6\nseven\n", &[&a, &b]);
        let theirs = repo.commit_text("one\n2\n3\n4\n5\n6\nSEVEN\n", &[&b, &a]);
        assert!(merge_dir(&repo.0, &ours, &theirs).is_none());
        let (text, log) = repo.merge_logged(&repo.0.repo, &ours, &theirs);
        assert_eq!(text, "ONE\n2\n3\n4\n5\n6\nSEVEN\n");
        assert!(!log.contains("GITHEAD_"), "{log}");
        assert!(log.contains(&format!("head={head}")), "{log}");
    }
}

#[cfg(test)]
mod squash_tests {
    use super::*;

    #[test]
    fn only_a_squash_commit_of_this_queue_names_its_pr_and_head() {
        let head = "a".repeat(40);
        let trailer = format!("Yonk-Queue: #7 {head}");
        let squash = format!("Fix it (#7)\n\nCo-authored-by: A <a@b>\n{trailer}\n");
        assert_eq!(squashed(&squash), Some((7, head.as_str())));
        assert_eq!(queued_pr(&squash), Some(7));
        assert_eq!(queued_pr("Merge PR #3 (yonk queue)\n"), Some(3));
        let version = version_trailer();
        let merge = format!("Merge PR #3 (yonk queue)\n\n{version}\n");
        assert_eq!(queued_pr(&merge), Some(3));
        let squash = format!("Fix it (#7)\n\n{version}\n{trailer}\n");
        assert_eq!(squashed(&squash), Some((7, head.as_str())));
        for message in [
            format!("Revert \"Fix it (#7)\"\n\n{trailer}"),
            format!("Fix it (#7)\n\n{trailer}\n\nReverted."),
            format!("Fix it (#8)\n\n{trailer}"),
            "Fix it (#7)\n\nYonk-Queue: #7 HEAD".to_string(),
            "Fix it (#7)".to_string(),
        ] {
            assert_eq!(squashed(&message), None, "{message}");
        }
    }

    #[test]
    fn a_title_is_one_bounded_line() {
        assert_eq!(one_line(" a\r\n\nb\t\u{1b}c "), "a b c");
        assert_eq!(one_line(&"é".repeat(300)).chars().count(), TITLE_LIMIT);
        assert_eq!(one_line("\n"), "");
    }

    #[test]
    fn a_pr_is_refused_if_a_squashed_head_cannot_be_had() {
        let dir = temp_path("squash-gone");
        std::fs::create_dir_all(&dir).unwrap();
        let git = Git { repo: dir.clone() };
        let run = |args: &[&str]| git.run(args).unwrap().trim().to_string();
        run(&["init", "-q", "-b", "main"]);
        run(&["commit", "-q", "--allow-empty", "-m", "init"]);
        run(&["checkout", "-q", "-b", "pr"]);
        run(&["commit", "-q", "--allow-empty", "-m", "work"]);
        let head = run(&["rev-parse", "HEAD"]);
        run(&["checkout", "-q", "main"]);
        let trailer = format!("Yonk-Queue: #1 {}", "b".repeat(40));
        run(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x (#1)",
            "-m",
            &trailer,
        ]);
        let mut backend = GitBackend {
            git: &git,
            remote: None,
            main: "main".into(),
            test_cmd: "true".into(),
            yonk: "false".into(),
            strict_check: None,
            slots: Default::default(),
        };
        let tip = backend.tip().unwrap();
        let entry = Entry {
            pr: 2,
            head,
            touches: Vec::new(),
        };
        let Build::Reject { pr: 2, reason } = backend.build(&tip, &[&entry]).unwrap() else {
            panic!("built without the squashed head");
        };
        assert!(reason.contains("PR #1"), "{reason}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
