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

/// An extra check on each PR: called with the repository, a base commit and
/// the PR's head, possibly several times per PR. The base is
/// - the tip of main: `Some(reason)` ejects the PR with that reason; an error
///   aborts the step and leaves the queue as it was;
/// - main plus the PRs ahead in the batch: a reason or an error ends the batch
///   before the PR, which stays queued;
/// - a recent commit of main, to name the PR a rejected one clashes with.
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

    /// Build `batch` on `tip`, stopping before the first PR the strict check
    /// has a reason against (or fails on) only once the PRs ahead of it are
    /// merged. Then the build is the candidate without that PR, and comes
    /// with the PR's index in `batch` (never 0) and why it stopped.
    fn build_upto(&self, tip: &str, batch: &[&Entry]) -> Result<(Build, Option<(usize, String)>)> {
        for e in batch {
            let reject = |reason: String| Ok((Build::Reject { pr: e.pr, reason }, None));
            if !self.have_head(e)? {
                return reject(format!("head {} not found", e.head));
            }
            if self.git.is_ancestor(&e.head, tip)? {
                return reject("already on main".into());
            }
            if self.git.run(&["merge-base", tip, &e.head]).is_err() {
                return reject("no common history with main".into());
            }
            // Against main alone first: a PR ahead in the batch could hide a
            // break that is there without it.
            if let Some(check) = &self.strict_check {
                if let Some(mut reason) = check(&self.git.repo, tip, &e.head)? {
                    if let Some(pr) = self.blame(check, tip, &e.head) {
                        reason.push_str(&format!(" (clashes with PR #{pr}, already on main)"));
                    }
                    return reject(reason);
                }
            }
        }
        let mut cur = tip.to_string();
        for (i, e) in batch.iter().enumerate() {
            let ids = |prs: &[&Entry]| -> String {
                let ids: Vec<String> = prs.iter().map(|e| format!("#{}", e.pr)).collect();
                ids.join(" ")
            };
            let tree = match self.merge_tree(&cur, &e.head)? {
                Ok(tree) => tree,
                Err(files) => {
                    let conflict =
                        format!("PR #{} conflicts with main + {}: {files}", e.pr, ids(batch));
                    return Ok((Build::Conflict(conflict), None));
                }
            };
            if let (Some(check), true) = (&self.strict_check, i > 0) {
                // An error holds the PR too: if it lasts, the check against
                // main reports it once the PRs ahead are out of the way.
                let clash = match check(&self.git.repo, &cur, &e.head) {
                    Ok(reason) => reason,
                    Err(err) => Some(format!("the check failed: {err}")),
                };
                if let Some(reason) = clash {
                    let ahead = ids(&batch[..i]);
                    let clash = format!("PR #{} clashes with {ahead}: {reason}", e.pr);
                    return Ok((Build::Merged(cur), Some((i, clash))));
                }
            }
            let msg = merge_subject(e.pr);
            cur = self
                .git
                .run(&["commit-tree", &tree, "-p", &cur, "-p", &e.head, "-m", &msg])?
                .trim()
                .to_string();
        }
        Ok((Build::Merged(cur), None))
    }

    /// The PR whose landing made `check` object to `head` on `tip`, if it is
    /// one of the last few commits on main and all since are the queue's.
    /// Only improves a message, so any doubt or error is `None`.
    fn blame(&self, check: &Check, tip: &str, head: &str) -> Option<u64> {
        let range = format!("{head}..{tip}");
        let format = "--format=%P%x09%s";
        let log = self
            .git
            .run(&["log", "--first-parent", "-n", "8", format, &range])
            .ok()?;
        for line in log.lines() {
            let (parents, subject) = line.split_once('\t')?;
            let pr = merged_pr(subject)?;
            let before = parents.split(' ').next().filter(|p| !p.is_empty())?;
            if check(&self.git.repo, before, head).ok()?.is_none() {
                return Some(pr);
            }
        }
        None
    }
}

/// The subject of the commit that merges PR `pr`.
fn merge_subject(pr: u64) -> String {
    format!("Merge PR #{pr} (yonk queue)")
}

/// The PR a commit with this subject merged, if [`merge_subject`] wrote it.
fn merged_pr(subject: &str) -> Option<u64> {
    let pr = subject.strip_prefix("Merge PR #")?;
    pr.strip_suffix(" (yonk queue)")?.parse().ok()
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

    /// A batch with a PR that clashes with the ones ahead of it is a
    /// [`Build::Conflict`]: the caller expects all of `batch` in the
    /// candidate, so it must not get a shorter one.
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        Ok(match self.build_upto(tip, batch)? {
            (_, Some((_, clash))) => Build::Conflict(clash),
            (build, None) => build,
        })
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(usize, Build)> {
        Ok(match self.build_upto(tip, batch)? {
            (build, Some((built, _))) => (built, build),
            (build, None) => (batch.len(), build),
        })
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
        let dir = temp_path("worktree");
        let dir_s = dir.to_string_lossy().to_string();
        // Not `?` yet: when a `post-checkout` hook fails, `worktree add` does
        // too but keeps the worktree, so the cleanup below must still run.
        let added = self
            .git
            .run(&["worktree", "add", "--quiet", "--detach", &dir_s, candidate]);
        let prs: Vec<String> = batch.iter().map(|e| e.pr.to_string()).collect();
        let status = added.map(|_| {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg(&self.test_cmd)
                .current_dir(&dir)
                .env("YONK_QUEUE_BASE", tip)
                .env("YONK_QUEUE_CANDIDATE", candidate)
                .env("YONK_QUEUE_PRS", prs.join(" "))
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
    use crate::test_support::TempDir;

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn merge_subjects_round_trip() {
        assert_eq!(merged_pr(&merge_subject(42)), Some(42));
        for other in ["Merge PR #x (yonk queue)", "Merge PR #4", "fix: a bug"] {
            assert_eq!(merged_pr(other), None, "{other}");
        }
    }

    /// A repo with a commit on `main`, and PRs 1 to `n` that each add
    /// `f<pr>.txt`.
    fn repo(n: u64) -> (TempDir, Git, String, Vec<Entry>) {
        let dir = TempDir::new("queue-git");
        let git = Git {
            repo: dir.path().to_path_buf(),
        };
        git.run(&["init", "-q", "-b", "main"]).unwrap();
        git.run(&["commit", "-q", "--allow-empty", "-m", "init"])
            .unwrap();
        let tip = git.commit("main").unwrap();
        let prs = (1..=n)
            .map(|pr| {
                let file = format!("f{pr}.txt");
                git.run(&["checkout", "-q", "--detach", "main"]).unwrap();
                std::fs::write(dir.join(&file), "x\n").unwrap();
                git.run(&["add", "-A"]).unwrap();
                git.run(&["commit", "-q", "-m", &file]).unwrap();
                Entry {
                    pr,
                    head: git.commit("HEAD").unwrap(),
                    touches: vec![Touch::file(file)],
                }
            })
            .collect();
        (dir, git, tip, prs)
    }

    fn backend(git: &Git, check: Check) -> GitBackend<'_> {
        GitBackend {
            git,
            remote: None,
            main: "main".into(),
            test_cmd: "true".into(),
            yonk: PathBuf::from("/nonexistent/yonk"),
            strict_check: Some(check),
        }
    }

    fn files(git: &Git, commit: &str) -> String {
        git.run(&["ls-tree", "--name-only", commit]).unwrap()
    }

    /// Both a finding and an error against the batch so far end it there.
    #[test]
    fn a_pr_that_clashes_with_the_batch_ends_it() {
        for crash in [false, true] {
            let (_dir, git, tip, prs) = repo(3);
            let batch: Vec<&Entry> = prs.iter().collect();
            let (main, second) = (tip.clone(), prs[1].head.clone());
            let check: Check = Box::new(move |repo, base, head| {
                // Every base is a commit in the repo the check runs in.
                let git = Git { repo: repo.into() };
                assert_eq!(git.commit(base)?, base);
                match base != main && head == second {
                    true if crash => Err(crate::queue::Error::other("crashed")),
                    clash => Ok(clash.then(|| "uses total".to_string())),
                }
            });
            let mut backend = backend(&git, check);

            let (built, build) = backend.build_prefix(&tip, &batch).unwrap();
            let Build::Merged(candidate) = build else {
                panic!("{build:?}");
            };
            assert_eq!(built, 1);
            assert_eq!(files(&git, &candidate), "f1.txt\n");

            // `build` promises the whole batch, so it must not say `Merged`.
            let why = if crash {
                "the check failed: crashed"
            } else {
                "uses total"
            };
            assert_eq!(
                backend.build(&tip, &batch).unwrap(),
                Build::Conflict(format!("PR #2 clashes with #1: {why}"))
            );
        }
    }

    #[test]
    fn a_break_hidden_by_the_batch_is_still_rejected() {
        let (_dir, git, tip, prs) = repo(2);
        let batch: Vec<&Entry> = prs.iter().collect();
        let (main, second) = (tip.clone(), prs[1].head.clone());
        let check: Check = Box::new(move |_, base, head| {
            Ok((base == main && head == second).then(|| "broken alone".to_string()))
        });
        let want = Build::Reject {
            pr: 2,
            reason: "broken alone".into(),
        };
        let mut backend = backend(&git, check);
        assert_eq!(backend.build(&tip, &batch).unwrap(), want);
        assert_eq!(backend.build_prefix(&tip, &batch).unwrap(), (2, want));
    }

    #[test]
    fn a_rejection_names_the_landed_pr_it_clashes_with() {
        let (_dir, git, tip, prs) = repo(3);
        // PRs 1 and 2 land; 3 clashes with 1 only.
        let landed: Vec<&Entry> = prs[..2].iter().collect();
        let pass: Check = Box::new(|_, _, _| Ok(None));
        let build = backend(&git, pass).build(&tip, &landed).unwrap();
        let Build::Merged(new_tip) = build else {
            panic!("{build:?}");
        };
        let first = prs[0].head.clone();
        let reason = |crash: bool| {
            let (first, tip, new_tip2) = (first.clone(), tip.clone(), new_tip.clone());
            let check: Check = Box::new(move |repo, base, _| {
                if crash && base != new_tip2 {
                    return Err(crate::queue::Error::other("crashed"));
                }
                let git = Git { repo: repo.into() };
                assert!(base == tip || git.is_ancestor(&tip, base)?);
                Ok(git.is_ancestor(&first, base)?.then(|| "x".to_string()))
            });
            backend(&git, check).build(&new_tip, &[&prs[2]]).unwrap()
        };
        let rejected = |reason: &str| Build::Reject {
            pr: 3,
            reason: reason.into(),
        };
        assert_eq!(
            reason(false),
            rejected("x (clashes with PR #1, already on main)")
        );
        // An error while looking for the PR keeps the rejection as it is.
        assert_eq!(reason(true), rejected("x"));
    }
}
