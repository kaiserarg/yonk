//! The MCP tool `queue` over stdio, on real repositories with a real merge
//! queue. Local git only, no network.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

fn run(dir: &Path, program: &str, args: &[&str]) -> String {
    let mut cmd = Command::new(program);
    let out = hermetic(cmd.args(args).current_dir(dir))
        .env("HOME", dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    run(dir, "git", args)
}

fn queue(dir: &Path, args: &[&str]) -> String {
    run(dir, YONK, &[&["queue"], args].concat())
}

/// A repo whose `main` has one file, with a branch `pr<N>` that adds a file of
/// its own for each of `prs`.
fn repo(name: &str, prs: &[u64]) -> PathBuf {
    let base = std::env::temp_dir().join(format!("yonk-mcp-queue-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("notes.txt"), "one\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    for pr in prs {
        git(&dir, &["checkout", "-q", "-b", &format!("pr{pr}"), "main"]);
        std::fs::write(dir.join(format!("file-{pr}.txt")), "x\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "pr"]);
    }
    git(&dir, &["checkout", "-q", "-b", "scratch", "main"]);
    dir
}

fn enqueue(dir: &Path, pr: u64) {
    let (number, head) = (pr.to_string(), format!("pr{pr}"));
    queue(dir, &["enqueue", "--pr", &number, "--head", &head]);
}

/// One `queue` call per item of `calls`; returns `(is_error, text)` for each.
fn ask(dir: &Path, calls: &[Value]) -> Vec<(bool, String)> {
    let mut child = hermetic(Command::new(YONK).arg("mcp").current_dir(dir))
        .env("HOME", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn yonk mcp");
    {
        let mut stdin = child.stdin.take().unwrap();
        for (id, arguments) in calls.iter().enumerate() {
            let line = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "queue", "arguments": arguments}});
            writeln!(stdin, "{line}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "clean exit: {}", out.status);
    let answers: Vec<(bool, String)> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).expect("each output line is JSON");
            (
                v["result"]["isError"].as_bool().unwrap(),
                v["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            )
        })
        .collect();
    assert_eq!(answers.len(), calls.len());
    answers
}

fn one(dir: &Path, arguments: Value) -> String {
    let (is_error, text) = ask(dir, &[arguments]).remove(0);
    assert!(!is_error, "{text}");
    text
}

#[test]
fn no_queue_and_an_empty_queue_and_an_unknown_number() {
    let dir = repo("empty", &[1]);
    assert!(one(&dir, json!({})).starts_with("no merge queue here"));
    let (is_error, text) = ask(&dir, &[json!({"pr": 1})]).remove(0);
    assert!(is_error && text.contains("#1 is not queued"), "{text}");

    enqueue(&dir, 1);
    queue(&dir, &["dequeue", "--pr", "1"]);
    assert_eq!(one(&dir, json!({})), "the queue is empty");
    let (is_error, text) = ask(&dir, &[json!({"pr": 99})]).remove(0);
    assert!(is_error && text.contains("#99 is not queued"), "{text}");
}

#[test]
fn waiting_then_landed() {
    let dir = repo("landed", &[1, 2]);
    enqueue(&dir, 1);
    enqueue(&dir, 2);
    let before = git(&dir, &["rev-parse", "refs/yonk/queue", "main"]);
    let all = one(&dir, json!({}));
    assert!(
        all.contains("2 queued") && all.contains("#1 #2"),
        "{all}"
    );
    assert!(all.find("1. #1 ").unwrap() < all.find("2. #2 ").unwrap(), "{all}");
    let second = one(&dir, json!({"pr": 2}));
    assert!(second.starts_with("#2 is queued at "), "{second}");
    assert!(second.contains("place 2 of 2"), "{second}");
    // Asking changes nothing.
    assert_eq!(git(&dir, &["rev-parse", "refs/yonk/queue", "main"]), before);

    queue(&dir, &["run", "--test-cmd", "true"]);
    let landed = one(&dir, json!({"pr": 1}));
    let main = git(&dir, &["rev-parse", "main"]);
    assert_eq!(landed, format!("#1 landed as {main}\nin one batch: #1 #2"));
}

#[test]
fn sent_back_then_queued_again() {
    let dir = repo("sent-back", &[1]);
    enqueue(&dir, 1);
    queue(&dir, &["run", "--test-cmd", "test ! -e file-1.txt"]);
    let sent = one(&dir, json!({"pr": 1}));
    for want in [
        "#1 was sent back\n",
        "\nreason: ",
        "\nkind: tests\n",
        "\nshow the log: yonk queue status --pr 1",
    ] {
        assert!(sent.contains(want), "{want:?} not in {sent}");
    }
    enqueue(&dir, 1);
    let again = one(&dir, json!({"pr": 1}));
    assert!(again.starts_with("#1 is queued at "), "{again}");
    assert!(again.contains("sent back before"), "{again}");
}

#[test]
fn the_remote_is_read_when_asked() {
    let dir = repo("remote", &[1]);
    let other = dir.parent().unwrap().join("other");
    git(&dir, &["clone", "-q", ".", other.to_str().unwrap()]);
    enqueue(&dir, 1);
    assert!(one(&other, json!({})).starts_with("no merge queue here"));
    let there = one(&other, json!({"remote": "origin"}));
    assert!(there.contains("1. #1 "), "{there}");
}

#[test]
fn a_long_answer_is_cut_at_an_entry() {
    let prs: Vec<u64> = (1..=90).collect();
    let dir = repo("cut", &prs);
    for pr in &prs {
        enqueue(&dir, *pr);
    }
    let text = one(&dir, json!({}));
    assert!(text.len() <= 2_000, "{}", text.len());
    let (body, note) = text.rsplit_once('\n').unwrap();
    assert!(note.ends_with("more lines: run `yonk queue status`"), "{note}");
    let shown = body.lines().filter(|l| l.contains(". #")).count();
    assert!(shown > 20 && shown < 90, "{text}");
    assert!(note.starts_with(&format!("{} more", 90 - shown)), "{note}");
    assert!(body.ends_with(&format!("file-{shown}.txt")), "{body}");
}
