//! `yonk queue enqueue --front` end to end against a local temp git repo: the
//! urgent PR is built and tested before the ones queued earlier, `status`
//! marks it, and a queue file without urgent PRs stays as it was. No network.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = hermetic(Command::new("git").arg("-C").arg(dir).args(args))
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn yonk(dir: &Path, args: &[&str]) -> String {
    let out = hermetic(
        Command::new(YONK)
            .arg("queue")
            .arg("-C")
            .arg(dir)
            .args(args),
    )
    .env("HOME", dir)
    .output()
    .expect("yonk runs");
    assert!(
        out.status.success(),
        "yonk {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A repo with one commit on `main`, checked out on a scratch branch.
fn repo() -> PathBuf {
    let base = std::env::temp_dir().join(format!("yonk-queue-front-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("notes.txt"), "one\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    git(&dir, &["checkout", "-q", "-b", "scratch"]);
    dir
}

/// Branch `pr<n>` off main that adds its own file; returns its head.
fn pr(dir: &Path, n: u64) -> String {
    git(dir, &["checkout", "-q", "-B", &format!("pr{n}"), "main"]);
    std::fs::write(dir.join(format!("f{n}.txt")), "x\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", &format!("pr {n}")]);
    let head = git(dir, &["rev-parse", "HEAD"]).trim().to_string();
    git(dir, &["checkout", "-q", "scratch"]);
    head
}

fn status(dir: &Path) -> Value {
    serde_json::from_str(&yonk(dir, &["status", "--json"])).unwrap()
}

#[test]
fn an_urgent_pr_is_built_next_and_marked() {
    let dir = repo();
    for n in [1, 2] {
        let head = pr(&dir, n);
        yonk(
            &dir,
            &["enqueue", "--pr", &n.to_string(), "--head", &head],
        );
    }
    // A queue with nothing urgent stays readable by older versions.
    let file = git(&dir, &["cat-file", "blob", "refs/yonk/queue:queue.json"]);
    assert!(file.contains("\"version\": 1,"), "{file}");
    assert!(!file.contains("urgent"), "{file}");
    assert_eq!(status(&dir).get("urgent"), None);

    let head = pr(&dir, 9);
    let out = yonk(&dir, &["enqueue", "--pr", "9", "--head", &head, "--front"]);
    assert!(out.trim_end().ends_with(", urgent"), "{out}");
    let file = git(&dir, &["cat-file", "blob", "refs/yonk/queue:queue.json"]);
    assert!(file.contains("\"version\": 2,"), "{file}");

    let st = status(&dir);
    assert_eq!(st["version"], json!(1));
    assert_eq!(st["urgent"], json!([9]));
    assert_eq!(st["next_batch"], json!([9, 1, 2]));
    let text = yonk(&dir, &["status"]);
    let marked: Vec<&str> = text.lines().filter(|l| l.contains("urgent")).collect();
    assert!(
        marked.len() == 1 && marked[0].starts_with("  #9 "),
        "{text}"
    );
    let one = yonk(&dir, &["status", "--pr", "9"]);
    assert!(one.contains("urgent"), "{one}");

    let log = dir.parent().unwrap().join("tests.log");
    let test = format!("echo \"$YONK_QUEUE_PRS\" >> '{}'", log.display());
    let out = yonk(
        &dir,
        &["run", "--test-cmd", &test, "--max-batch", "1", "--once"],
    );
    assert!(out.contains("landed #9"), "{out}");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "9\n");
    // It left the queue, and with it the mark and the newer format.
    let file = git(&dir, &["cat-file", "blob", "refs/yonk/queue:queue.json"]);
    assert!(file.contains("\"version\": 1,"), "{file}");
}
