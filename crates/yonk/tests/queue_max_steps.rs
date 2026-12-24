//! What `yonk queue run` prints last when it runs out of steps (`--max-steps`,
//! `--once`): the PRs that are still queued, or `queue empty`. The real command
//! on local temp git repos. No network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

fn yonk(dir: &Path, args: &[&str]) -> Output {
    hermetic(
        Command::new(YONK)
            .arg("queue")
            .arg("-C")
            .arg(dir)
            .args(args),
    )
    .env("HOME", dir) // keep `yonk merge` stats out of the real home
    .output()
    .expect("yonk runs")
}

/// A repo with `main` holding `notes.txt`, checked out on a scratch branch so
/// the queue can move `main` freely.
fn repo(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "yonk-queue-max-steps-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("notes.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    git(&dir, &["checkout", "-q", "-b", "scratch"]);
    dir
}

/// Branch `pr<n>` off main with `file` changed by `edit`.
fn pr(dir: &Path, n: u64, file: &str, edit: impl Fn(&str) -> String) {
    git(dir, &["checkout", "-q", "-B", &format!("pr{n}"), "main"]);
    let path = dir.join(file);
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, edit(&old)).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", &format!("pr {n}")]);
    git(dir, &["checkout", "-q", "scratch"]);
}

fn enqueue(dir: &Path, n: u64) {
    let (n, head) = (n.to_string(), format!("pr{n}"));
    let out = yonk(dir, &["enqueue", "--pr", &n, "--head", &head]);
    assert!(out.status.success(), "{out:?}");
}

/// A repo with PRs 1 to `n` queued, each adding a file of its own.
fn separate(name: &str, n: u64) -> PathBuf {
    let dir = repo(name);
    for n in 1..=n {
        pr(&dir, n, &format!("f{n}.txt"), |_| "x\n".into());
        enqueue(&dir, n);
    }
    dir
}

/// A repo with two PRs queued that edit different lines of `notes.txt`, so
/// they can't share a batch.
fn shared(name: &str) -> PathBuf {
    let dir = repo(name);
    pr(&dir, 1, "notes.txt", |s| format!("zero\n{s}"));
    pr(&dir, 2, "notes.txt", |s| format!("{s}six\n"));
    enqueue(&dir, 1);
    enqueue(&dir, 2);
    dir
}

/// `queue run` with `test_cmd`: checks the exit code and returns every line of
/// stdout, with the commit cut off each `landed ... as`.
#[track_caller]
fn run(dir: &Path, test_cmd: &str, extra: &[&str], code: i32) -> Vec<String> {
    let out = yonk(dir, &[&["run", "--test-cmd", test_cmd], extra].concat());
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    let cut = |l: &str| match l.split_once(" as ") {
        Some((landed, _)) if landed.starts_with("landed ") => landed.to_string(),
        _ => l.to_string(),
    };
    let stdout = String::from_utf8(out.stdout).unwrap();
    stdout.lines().map(cut).collect()
}

#[test]
fn max_steps_names_the_prs_it_leaves() {
    let dir = separate("leaves", 3);
    assert_eq!(
        run(&dir, "true", &["--max-batch", "1", "--max-steps", "1"], 0),
        ["landed #1", "stopped after 1 step; 2 still queued: #2 #3"]
    );
}

#[test]
fn once_names_the_pr_that_shares_a_file() {
    let dir = shared("once");
    assert_eq!(
        run(&dir, "true", &["--once"], 0),
        ["landed #1", "stopped after 1 step; 1 still queued: #2"]
    );
}

#[test]
fn last_step_that_empties_the_queue_says_queue_empty() {
    let dir = separate("empties-once", 1);
    assert_eq!(
        run(&dir, "true", &["--once"], 0),
        ["landed #1", "queue empty"]
    );

    let dir = shared("empties-two");
    assert_eq!(
        run(&dir, "true", &["--max-steps", "2"], 0),
        ["landed #1", "landed #2", "queue empty"]
    );
}

#[test]
fn main_that_moves_on_every_step_leaves_the_pr_queued() {
    let dir = separate("moves", 1);
    let d = dir.display();
    let move_main = format!(
        "c=$(git -C '{d}' commit-tree 'main^{{tree}}' -p main -m move) && \
         git -C '{d}' update-ref refs/heads/main \"$c\""
    );
    let moved = "main moved before landing; rebuilding";
    assert_eq!(
        run(&dir, &move_main, &["--max-steps", "2"], 0),
        [
            moved,
            moved,
            "stopped after 2 steps; 1 still queued: #1"
        ]
    );
}

#[test]
fn pr_queued_during_the_last_step_is_counted() {
    let dir = separate("during", 1);
    pr(&dir, 2, "f2.txt", |_| "x\n".into());
    let enqueue_2 = format!(
        "'{YONK}' queue -C '{}' enqueue --pr 2 --head pr2",
        dir.display()
    );
    assert_eq!(
        run(&dir, &enqueue_2, &["--once"], 0),
        ["landed #1", "stopped after 1 step; 1 still queued: #2"]
    );
}

#[test]
fn broken_main_keeps_its_exit_code_and_last_line() {
    let dir = separate("broken", 2);
    // One PR at a time: a failing batch of two is bisected before main is tested.
    let out = run(&dir, "exit 1", &["--max-batch", "1", "--once"], 3);
    assert_eq!(
        out.last().unwrap(),
        "stopped after 1 step; 2 still queued: #1 #2"
    );

    // Without a limit the run stops because every PR is held, and says that.
    let out = run(&dir, "exit 1", &[], 3);
    assert!(
        out.last().unwrap().ends_with("every queued PR is held"),
        "{out:#?}"
    );
    assert!(!out.iter().any(|l| l.contains("stopped after")), "{out:#?}");
}
