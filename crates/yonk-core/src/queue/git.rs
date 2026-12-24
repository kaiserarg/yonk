//! The queue's Git side: running git, computing a PR's touches, and the
//! [`Backend`] that builds candidates with the yonk merge driver, tests them
//! in a throwaway worktree and lands them by compare-and-swap.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::engine::{Backend, Build, Entry, Touch, Verdict};
use super::error::{bail, Context, Result};
use crate::verify::diff_entities;

/// Identity for the commits the queue writes (state and merge commits), so
/// it works on CI runners with no git identity configured.
const NAME: &str = "yonk queue";
const EMAIL: &str = "yonk-queue@users.noreply.github.com";

/// A repository, and how to run git in it.
pub struct Git {
    pub repo: PathBuf,
}

impl Git {
    fn command(&self, args: &[&str]) -> Command {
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

    fn is_ancestor(&self, a: &str, b: &str) -> Result<bool> {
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

/// A unique path in the temp dir.
fn temp_path(what: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("yonk-queue-{what}-{}-{nanos}", std::process::id()))
}

/// Run `cmd` for at most `limit`: `None` if it took longer and was killed,
/// with every process in its group. Without a limit it stays in our own
/// process group, so Ctrl-C reaches it.
fn run_limited(cmd: &mut Command, limit: Option<Duration>) -> std::io::Result<Option<ExitStatus>> {
    let Some(limit) = limit else {
        return cmd.status().map(Some);
    };
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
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
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() {
            kill_group(&mut child);
            return Ok(None);
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
}

/// Kill `child`, the leader of its process group, and the whole group.
fn kill_group(child: &mut Child) {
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

/// An extra check on each PR: called with the repository, a commit the PR is
/// to be merged into and the PR's head. That commit is the tip of main first,
/// where `Some(reason)` ejects the PR with that reason; then main plus the PRs
/// ahead of it in the batch, where it ends the batch before the PR. It may
/// also be an older commit of main, to find which PR a rejected one clashes
/// with. An error on the first two aborts the step and leaves the queue as it
/// was.
pub type Check = Box<dyn Fn(&Path, &str, &str) -> Result<Option<String>> + Send + Sync>;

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
    /// that supports `<program> merge %O %A %B %P` as `yonk merge` does.
    pub yonk: PathBuf,
    /// Reject PRs this check has a reason against; `None` checks nothing.
    pub strict_check: Option<Check>,
}

impl GitBackend<'_> {
    fn main_ref(&self) -> String {
        format!("refs/heads/{}", self.main)
    }

    /// Where the remote's main is tracked locally.
    const TRACK: &'static str = "refs/yonk/main";

    /// Make sure `entry.head` is in the object database, fetching it from
    /// the remote if needed.
    fn have_head(&self, entry: &Entry) -> Result<bool> {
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
    fn merge_tree(&self, ours: &str, theirs: &str) -> Result<std::result::Result<String, String>> {
        let attrs = temp_path("attrs");
        std::fs::write(&attrs, "* merge=yonk\n").context("writing a temp attributes file")?;
        let driver = format!(
            "merge.yonk.driver={} merge %O %A %B %P",
            // Git expands `%A` and the like inside quotes too.
            sh_quote(&self.yonk.to_string_lossy()).replace('%', "%%")
        );
        let attrs_cfg = format!("core.attributesFile={}", attrs.display());
        let out = self
            .git
            .command(&[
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
            ])
            .stdin(Stdio::null())
            .output()
            .context("running git merge-tree (needs git 2.38 or later)");
        let _ = std::fs::remove_file(&attrs);
        let out = out?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let tree = lines.next().unwrap_or_default().trim().to_string();
        match out.status.code() {
            Some(0) => Ok(Ok(tree)),
            Some(1) => {
                let mut files: Vec<&str> = lines.take_while(|l| !l.is_empty()).collect();
                files.dedup();
                Ok(Err(files.join(", ")))
            }
            _ => bail!(
                "git merge-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        }
    }

    /// Run the test command in a throwaway worktree of `candidate`.
    fn run_tests(
        &self,
        base: &str,
        candidate: &str,
        prs: &str,
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        let dir = temp_path("worktree");
        let dir_s = dir.to_string_lossy().to_string();
        // Not `?` yet: when a `post-checkout` hook fails, `worktree add` does
        // too but keeps the worktree, so the cleanup below must still run.
        let added = self
            .git
            .run(&["worktree", "add", "--quiet", "--detach", &dir_s, candidate]);
        let status = added.map(|_| {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg(&self.test_cmd)
                .current_dir(&dir)
                .env("YONK_QUEUE_BASE", base)
                .env("YONK_QUEUE_CANDIDATE", candidate)
                .env("YONK_QUEUE_PRS", prs)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .stdin(Stdio::null());
            run_limited(&mut cmd, timeout)
        });
        let _ = self.git.run(&["worktree", "remove", "--force", &dir_s]);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = self.git.run(&["worktree", "prune"]);
        let status = status?.context("running the test command")?;
        Ok(match status {
            Some(status) if status.success() => Verdict::Pass,
            Some(status) => Verdict::Fail(format!("tests failed ({status})")),
            None => Verdict::Fail(format!(
                "tests timed out after {} s",
                timeout.unwrap_or_default().as_secs_f64()
            )),
        })
    }

    /// Merge `batch` onto `tip`: the result, how many PRs from the front of
    /// `batch` a merged candidate holds, and, if that is not all of them, why
    /// the batch ends there.
    fn merge_batch(&self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize, Option<String>)> {
        let all = batch.len();
        // Every PR must be fine on main by itself, even one that an earlier PR
        // of the batch would fix.
        for e in batch {
            let reject = |reason: String| Ok((Build::Reject { pr: e.pr, reason }, all, None));
            if !self.have_head(e)? {
                return reject(format!("head {} not found", e.head));
            }
            if self.git.is_ancestor(&e.head, tip)? {
                return reject("already on main".into());
            }
            if self.git.run(&["merge-base", tip, &e.head]).is_err() {
                return reject("no common history with main".into());
            }
            if let Some(check) = &self.strict_check {
                if let Some(reason) = check(&self.git.repo, tip, &e.head)? {
                    return reject(match self.clashing_pr(check, tip, &e.head, &reason) {
                        Some(pr) => format!("{reason} (clashes with PR #{pr})"),
                        None => reason,
                    });
                }
            }
        }
        let mut cur = tip.to_string();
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
                    let reason = format!("PR #{} conflicts with {with}: {files}", e.pr);
                    return Ok((Build::Conflict(reason), all, None));
                }
            };
            // The first PR was checked against `tip` above. A later one that
            // clashes with the PRs before it may be fine without them, so the
            // batch ends here and it is checked again on the next main.
            if let (Some(check), true) = (&self.strict_check, i > 0) {
                if let Some(reason) = check(&self.git.repo, &cur, &e.head)? {
                    let clash = format!(
                        "PR #{} clashes with {} in its batch: {reason}",
                        e.pr,
                        ids(&batch[..i])
                    );
                    return Ok((Build::Merged(cur), i, Some(clash)));
                }
            }
            let msg = queue_merge_subject(e.pr);
            cur = self
                .git
                .run(&["commit-tree", &tree, "-p", &cur, "-p", &e.head, "-m", &msg])?
                .trim()
                .to_string();
        }
        Ok((Build::Merged(cur), all, None))
    }

    /// The PR landed by this queue that made `check` report `reason` for
    /// `head` on `tip`, if that is clear. It only improves the message, so any
    /// error here means `None`.
    fn clashing_pr(&self, check: &Check, tip: &str, head: &str, reason: &str) -> Option<u64> {
        let base = self.git.run(&["merge-base", tip, head]).ok()?;
        let not_base = format!("^{}", base.trim());
        let log = self
            .git
            .run(&[
                "rev-list",
                "--first-parent",
                "--reverse",
                "--no-commit-header",
                "--format=%H %s",
                tip,
                &not_base,
            ])
            .ok()?;
        // Main since the PR branched off, oldest first.
        let commits: Vec<(&str, Option<u64>)> = log
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(id, subject)| (id, queue_merge_pr(subject)))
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
        match &self.remote {
            None => self.git.commit(&self.main_ref()),
            Some(remote) => {
                let spec = format!("+{}:{}", self.main_ref(), Self::TRACK);
                self.git
                    .run(&["fetch", "--quiet", "--no-tags", remote, &spec])?;
                self.git.commit(Self::TRACK)
            }
        }
    }

    /// Never a candidate that lacks some of `batch`: a caller that knows only
    /// this method would take them all as landed. A batch that
    /// [`Backend::build_prefix`] would end early is a conflict here.
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        Ok(match self.merge_batch(tip, batch)? {
            (_, _, Some(clash)) => Build::Conflict(clash),
            (build, _, None) => build,
        })
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        let (build, built, _) = self.merge_batch(tip, batch)?;
        Ok((build, built))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.test_within(tip, candidate, batch, None)
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        let prs: Vec<String> = batch.iter().map(|e| e.pr.to_string()).collect();
        self.run_tests(tip, candidate, &prs.join(" "), timeout)
    }

    /// Tests a commit with main's exact tree whose merge base with
    /// `YONK_QUEUE_BASE` is an empty commit, so that a test command that looks
    /// at what changed (`yonk verify`) sees every file of main as changed.
    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        let commit = |args: &[&str]| Ok(self.git.run(args)?.trim().to_string());
        let no_files = self.git.run_stdin(&["mktree"], b"")?;
        let empty = commit(&["commit-tree", no_files.trim(), "-m", "empty (yonk queue)"])?;
        let tree = format!("{tip}^{{tree}}");
        let msg = "Test main (yonk queue)";
        let main = commit(&["commit-tree", &tree, "-p", tip, "-p", &empty, "-m", msg])?;
        self.run_tests(&empty, &main, "", timeout).map(Some)
    }

    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        let main = self.main_ref();
        match self.remote.clone() {
            None => self.git.update_ref(&main, candidate, Some(tip)),
            Some(remote) => {
                let lease = format!("--force-with-lease={main}:{tip}");
                let spec = format!("{candidate}:{main}");
                if self
                    .git
                    .run(&["push", "--quiet", &lease, &remote, &spec])
                    .is_ok()
                {
                    self.git.run(&["update-ref", Self::TRACK, candidate])?;
                    return Ok(true);
                }
                // Rejected because main moved, or a real failure?
                if self.tip()? != tip {
                    Ok(false)
                } else {
                    bail!("pushing {candidate} to {remote} {main} failed")
                }
            }
        }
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
    use std::sync::{Arc, Mutex};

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
}
