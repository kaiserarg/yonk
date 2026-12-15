//! End to end: a real `git merge` with yonk registered as the merge driver.
//!
//! Two branches each add a different function at the end of the same file.
//! Git's own line merge conflicts on that; with `merge.yonk.driver` pointing
//! at the built binary the merge succeeds and keeps both functions.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str = "export function add(a: number, b: number): number {
  return a + b;
}
";
const OURS_ADD: &str = "
export function mul(a: number, b: number): number {
  return a * b;
}
";
const THEIRS_ADD: &str = "
export function div(a: number, b: number): number {
  return a / b;
}
";

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        // Keep the user's and system git config out of the test.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_GLOBAL", dir.join(".no-global-config"))
        .env("GIT_AUTHOR_NAME", "yonk-test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yonk-test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("git runs")
}

fn ok(dir: &Path, args: &[&str]) {
    let out = git(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Removes the temp repo even when an assertion fails.
struct TempRepo(PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempRepo {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

/// A repo with `main` (ours) and `feature` (theirs) diverged from one base.
fn diverged_repo(name: &str, with_yonk: bool) -> TempRepo {
    let dir = std::env::temp_dir().join(format!("yonk-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = TempRepo(dir);
    ok(&dir, &["init", "-q", "-b", "main"]);
    if with_yonk {
        let bin = env!("CARGO_BIN_EXE_yonk").replace('\\', "/");
        let driver = format!("\"{bin}\" merge %O %A %B %P");
        ok(&dir, &["config", "merge.yonk.name", "Yonk semantic merge"]);
        ok(&dir, &["config", "merge.yonk.driver", &driver]);
        std::fs::write(dir.join(".gitattributes"), "*.ts merge=yonk\n").unwrap();
    }
    std::fs::write(dir.join("math.ts"), BASE).unwrap();
    ok(&dir, &["add", "-A"]);
    ok(&dir, &["commit", "-q", "-m", "base"]);
    ok(&dir, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(dir.join("math.ts"), format!("{BASE}{THEIRS_ADD}")).unwrap();
    ok(&dir, &["commit", "-q", "-am", "theirs: add div"]);
    ok(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("math.ts"), format!("{BASE}{OURS_ADD}")).unwrap();
    ok(&dir, &["commit", "-q", "-am", "ours: add mul"]);
    dir
}

#[test]
fn git_merge_conflicts_without_yonk() {
    let dir = diverged_repo("plain", false);
    let out = git(&dir, &["merge", "--no-edit", "feature"]);
    assert!(!out.status.success(), "plain git merge should conflict");
    let text = std::fs::read_to_string(dir.join("math.ts")).unwrap();
    assert!(text.contains("<<<<<<<"), "{text}");
}

#[test]
fn git_merge_succeeds_with_yonk_driver() {
    let dir = diverged_repo("yonk", true);
    let out = git(&dir, &["merge", "--no-edit", "feature"]);
    assert!(
        out.status.success(),
        "merge with yonk failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(dir.join("math.ts")).unwrap();
    assert_eq!(text, format!("{BASE}{OURS_ADD}{THEIRS_ADD}"));
    // The merge commit exists and the tree is clean.
    let parents = git(&dir, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(
        String::from_utf8_lossy(&parents.stdout)
            .split_whitespace()
            .count(),
        3
    );
    let status = git(&dir, &["status", "--porcelain"]);
    assert!(
        status.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn git_merge_with_yonk_still_reports_real_conflicts() {
    let dir = diverged_repo("real", true);
    // Both sides change the same line of `add` differently.
    ok(&dir, &["checkout", "-q", "feature"]);
    std::fs::write(
        dir.join("math.ts"),
        format!("{}{THEIRS_ADD}", BASE.replace("a + b", "a + b + 2")),
    )
    .unwrap();
    ok(&dir, &["commit", "-q", "-am", "theirs: edit add"]);
    ok(&dir, &["checkout", "-q", "main"]);
    std::fs::write(
        dir.join("math.ts"),
        format!("{}{OURS_ADD}", BASE.replace("a + b", "a + b + 1")),
    )
    .unwrap();
    ok(&dir, &["commit", "-q", "-am", "ours: edit add"]);
    let out = git(&dir, &["merge", "--no-edit", "feature"]);
    assert!(
        !out.status.success(),
        "a real conflict must not merge cleanly"
    );
    let text = std::fs::read_to_string(dir.join("math.ts")).unwrap();
    assert!(
        text.contains("<<<<<<<") && text.contains("a + b + 1") && text.contains("a + b + 2"),
        "{text}"
    );
}
