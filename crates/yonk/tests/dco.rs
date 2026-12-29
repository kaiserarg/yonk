//! yonk-ccmsd.3: pull requests from forks need a DCO sign-off on every commit.
//! Runs `.github/scripts/dco.sh` on throwaway repositories, and checks that
//! `.github/workflows/dco.yml` is read-only and leaves this repository's own
//! branches alone.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

struct Repo(test_support::TempDir);

impl Repo {
    fn new(name: &str) -> Self {
        let repo = Repo(test_support::TempDir::new(&format!("dco-{name}")));
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit("base");
        repo.git(&["tag", "base"]);
        repo
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=Ada", "-c", "user.email=Ada@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn commit(&self, message: &str) {
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
    }

    /// Exit code and stdout of the check over `base..HEAD`.
    fn check(&self) -> (i32, String) {
        run(self.0.path(), &["base", "HEAD"])
    }
}

fn run(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new("bash")
        .arg(root().join(".github/scripts/dco.sh"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

#[test]
fn each_commit_needs_its_authors_sign_off() {
    let cases: &[(&str, &str, i32)] = &[
        (
            "signed",
            "feat: a\n\nSigned-off-by: Ada <ada@example.com>",
            0,
        ),
        (
            "second-trailer",
            "feat: a\n\nSigned-off-by: Bo <bo@example.com>\nSigned-off-by: Ada <Ada@Example.com>",
            0,
        ),
        ("unsigned", "feat: a", 1),
        (
            "other-person",
            "feat: a\n\nSigned-off-by: Bo <bo@example.com>",
            1,
        ),
        ("no-email", "feat: a\n\nSigned-off-by: ada@example.com", 1),
        (
            "not-a-trailer",
            "feat: a\n\nSigned-off-by: Ada <ada@example.com>\n\nmore text after it",
            1,
        ),
    ];
    for (name, message, want) in cases {
        let repo = Repo::new(name);
        repo.commit(message);
        let (code, out) = repo.check();
        assert_eq!(code, *want, "{name}: {out}");
    }
}

#[test]
fn failure_names_the_commit_and_the_fix() {
    let repo = Repo::new("message");
    repo.commit("fix: good\n\nSigned-off-by: Ada <ada@example.com>");
    repo.commit("fix: forgot it");
    let (code, out) = repo.check();
    assert_eq!(code, 1);
    assert!(
        out.contains("fix: forgot it") && !out.contains("fix: good"),
        "{out}"
    );
    assert!(out.contains("1 of 2 commits"), "{out}");
    // The printed command really fixes the branch.
    let fix = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("git rebase --signoff "))
        .expect("the fix command");
    repo.git(&["rebase", "-q", "--signoff", "--keep-empty", fix]);
    assert_eq!(repo.check().0, 0);
}

#[test]
fn merge_commits_are_skipped() {
    let repo = Repo::new("merge");
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.commit("feat: side\n\nSigned-off-by: Ada <ada@example.com>");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
    let (code, out) = repo.check();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 commits"), "{out}");
}

/// An error is never a pass.
#[test]
fn bad_arguments_fail() {
    let repo = Repo::new("args");
    for args in [&["base"][..], &["base", "nope"], &["--all", "HEAD"]] {
        assert_eq!(run(repo.0.path(), args).0, 2, "{args:?}");
    }
}

#[test]
fn workflow_is_read_only_and_only_checks_forks() {
    let wf = std::fs::read_to_string(root().join(".github/workflows/dco.yml")).unwrap();
    assert!(wf.contains("\non:\n  pull_request:\n"));
    assert!(!wf.contains("pull_request_target"));
    assert!(wf.contains("\npermissions:\n  contents: read\n"));
    assert!(!wf.contains("write") && !wf.contains("secrets."));
    // Maintainer and automation branches live here, so the job is skipped.
    assert!(wf.contains(
        "    if: ${{ github.event.pull_request.head.repo.full_name != github.repository }}\n"
    ));
    // The script comes from the base commit, never from the pull request.
    assert!(wf.contains("ref: ${{ github.event.pull_request.base.sha }}"));
    assert!(wf.contains("bash .github/scripts/dco.sh \"$BASE\" \"$HEAD\""));
    // No third-party action.
    for uses in wf.lines().filter_map(|l| l.split_once("uses: ")) {
        assert!(uses.1.starts_with("actions/"), "{}", uses.1);
    }
}
