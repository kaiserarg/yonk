//! The absorbed-tip walk: find the commit of a branch that a target already
//! holds as a squash merge. Shared git helper (bead yonk-b9fo), moved out of
//! `yonk restack` (bead yonk-6pc6) so `yonk sync-pr` and `yonk land`
//! (bead yonk-367i) can use the same walk.
//!
//! It only reads refs; `git merge-tree --write-tree` writes loose objects but
//! never touches the worktree, the index, the config or a ref.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

/// Most commits of one branch tested for an absorbed parent tip. Each test is
/// one `git merge-tree`; a parent tip deeper than this is not looked for.
pub const MAX_ABSORB_WALK: usize = 200;

/// The newest commit of `target..tip` that `target` absorbs: merging it into
/// `target` (git's own line merge, over their real merge base) changes
/// nothing, so every change it made is already in `target`. That is what a
/// squash merge of a parent branch leaves behind, so this commit is the
/// parent's tip (or `tip` itself when the whole branch was squash-merged).
///
/// `None` when no commit is absorbed, for example because `target` changed
/// the parent's lines after the squash: the caller then rebases as before,
/// which is never cleaner than the truth. Commits with no net change against
/// their merge base (a revert back to it) are skipped: they say nothing
/// about a parent. A commit `target` holds as the same patch is left to
/// the rebase (`None`).
///
/// `repo` is any directory of the repository (`git -C <repo>`).
pub fn absorbed_tip(repo: &Path, target: &str, tip: &str) -> Result<Option<String>> {
    let tree = |rev: &str| {
        ok(
            repo,
            &["rev-parse", "--verify", "-q", &format!("{rev}^{{tree}}")],
        )
    };
    let target_tree = tree(target)?;
    let commits = ok(
        repo,
        &[
            "rev-list",
            "--topo-order",
            &format!("--max-count={MAX_ABSORB_WALK}"),
            &format!("{target}..{tip}"),
        ],
    )?;
    for p in commits.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (code, out) = run(
            repo,
            &["merge-tree", "--write-tree", "--no-messages", target, p],
        )?;
        if code != 0 || out.lines().next().map(str::trim) != Some(&target_tree) {
            continue;
        }
        let (code, mb) = run(repo, &["merge-base", target, p])?;
        if code != 0 || tree(mb.trim())? == tree(p)? {
            continue;
        }
        // Already in `target` as the same patch (a cherry-pick, or a parent of
        // one commit squashed as is): the rebase skips it by patch-id and
        // keeps the branch's own commits, so leave it to the rebase.
        let (code, cherry) = run(repo, &["cherry", target, p, &format!("{p}~1")])?;
        if code == 0 && cherry.lines().any(|l| l.starts_with('-')) {
            return Ok(None);
        }
        return Ok(Some(p.to_string()));
    }
    Ok(None)
}

/// Runs `git -C <repo> <args>`: its exit code and stdout.
fn run(repo: &Path, args: &[&str]) -> Result<(i32, String)> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

/// Runs git and returns its trimmed stdout; fails with its stderr.
fn ok(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        anyhow::bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    struct Repo(TempDir);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let r = Repo(TempDir::new(tag));
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "user.name", "t"]);
            r.git(&["config", "user.email", "t@example.com"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            r
        }
        fn git(&self, args: &[&str]) -> String {
            ok(self.0.path(), args).expect("git")
        }
        fn commit(&self, file: &str, body: &str, msg: &str) -> String {
            std::fs::write(self.0.path().join(file), body).expect("write");
            self.git(&["add", file]);
            self.git(&["commit", "-q", "-m", msg]);
            self.git(&["rev-parse", "HEAD"])
        }
        fn tip(&self, tag: &str, target: &str, tip: &str) -> Option<String> {
            absorbed_tip(self.0.path(), target, tip).unwrap_or_else(|e| panic!("{tag}: {e:#}"))
        }
    }

    /// main: base; parent: p1, p2 (squash-merged into main); child: c1 on p2.
    fn stack(tag: &str) -> (Repo, String, String) {
        let r = Repo::new(tag);
        r.commit("a.txt", "one\n", "base");
        r.commit("m.txt", "main side\n", "main work");
        r.git(&["checkout", "-q", "-b", "parent", "HEAD~1"]);
        r.commit("p.txt", "p1\n", "p1");
        let p2 = r.commit("p.txt", "p1\np2\n", "p2");
        r.git(&["checkout", "-q", "-b", "child"]);
        let c1 = r.commit("c.txt", "child\n", "c1");
        (r, p2, c1)
    }

    fn squash_parent(r: &Repo) {
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--squash", "parent"]);
        r.git(&["commit", "-q", "-m", "squash parent"]);
    }

    #[test]
    fn finds_the_parent_tip_of_a_squash_merged_parent() {
        let (r, p2, _) = stack("absorb-parent");
        squash_parent(&r);
        assert_eq!(r.tip("parent", "main", "child"), Some(p2));
    }

    #[test]
    fn a_branch_squash_merged_whole_is_its_own_tip() {
        let (r, p2, _) = stack("absorb-whole");
        squash_parent(&r);
        assert_eq!(r.tip("whole", "main", "parent"), Some(p2));
    }

    #[test]
    fn nothing_absorbed_without_a_squash() {
        let (r, _, _) = stack("absorb-none");
        assert_eq!(r.tip("none", "main", "child"), None);
    }

    #[test]
    fn nothing_absorbed_when_target_changed_the_parent_lines_after_the_squash() {
        let (r, _, _) = stack("absorb-changed");
        squash_parent(&r);
        r.commit("p.txt", "p1\nchanged\n", "edit parent lines");
        assert_eq!(r.tip("changed", "main", "child"), None);
    }

    #[test]
    fn a_cherry_picked_single_commit_parent_is_left_to_the_rebase() {
        let r = Repo::new("absorb-cherry");
        r.commit("a.txt", "one\n", "base");
        r.git(&["checkout", "-q", "-b", "child"]);
        let p = r.commit("p.txt", "p\n", "parent");
        r.commit("c.txt", "c\n", "child");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["cherry-pick", p.as_str()]);
        assert_eq!(r.tip("cherry", "main", "child"), None);
    }

    #[test]
    fn an_unknown_target_is_an_error_not_a_panic() {
        let (r, _, _) = stack("absorb-unknown");
        assert!(absorbed_tip(r.0.path(), "no-such-ref", "child").is_err());
    }
}
