//! `yonk queue wait` against local temp git repos: a `wait` process runs while
//! other `yonk` processes change the queue under it. A test changes the queue
//! only after `wait` has said it is waiting, so nothing depends on timing.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const QUEUE_REF: &str = "refs/yonk/queue";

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
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn queue(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(YONK);
    hermetic(cmd.arg("queue").arg("-C").arg(dir).args(args)).env("HOME", dir);
    cmd
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    queue(dir, args).output().expect("yonk runs")
}

fn ok(out: Output) -> String {
    assert!(out.status.success(), "yonk failed: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// A repo whose `main` has one file, and PR 1 (branch `pr1`) that edits it.
fn repo(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("yonk-queue-wait-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("notes.txt"), "one\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    git(&dir, &["checkout", "-q", "-b", "pr1"]);
    std::fs::write(dir.join("notes.txt"), "one\ntwo\n").unwrap();
    git(&dir, &["commit", "-q", "-a", "-m", "pr 1"]);
    git(&dir, &["checkout", "-q", "-b", "scratch", "main"]);
    dir
}

fn enqueue(dir: &Path) {
    ok(yonk(dir, &["enqueue", "--pr", "1", "--head", "pr1"]));
}

fn eject(dir: &Path) {
    // Fails only with the PR's edit: if main failed too, the PR would be held.
    let cmd = "! grep -q two notes.txt";
    let out = ok(yonk(dir, &["run", "--test-cmd", cmd]));
    assert!(out.contains("ejected #1"), "{out}");
}

fn land(dir: &Path) {
    let out = ok(yonk(dir, &["run", "--test-cmd", "true"]));
    assert!(out.contains("landed #1"), "{out}");
}

/// Commit `text` as the queue state on top of the current one, as another
/// queue process would; returns the commit.
fn save_state(dir: &Path, text: &str) -> String {
    let file = dir.parent().unwrap().join("queue.json");
    std::fs::write(&file, text).unwrap();
    let blob = git(dir, &["hash-object", "-w", file.to_str().unwrap()]);
    let entry = dir.parent().unwrap().join("index");
    let index = |args: &[&str]| {
        let out = hermetic(Command::new("git").arg("-C").arg(dir).args(args))
            .env("GIT_INDEX_FILE", &entry)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    index(&["read-tree", "--empty"]);
    let info = format!("100644,{blob},queue.json");
    index(&["update-index", "--add", "--cacheinfo", &info]);
    let tree = index(&["write-tree"]);
    let commit = git(dir, &["commit-tree", &tree, "-p", QUEUE_REF, "-m", "run"]);
    git(dir, &["update-ref", QUEUE_REF, &commit]);
    commit
}

/// A running `yonk queue wait --pr 1`.
struct Waiting {
    child: Child,
    stderr: BufReader<ChildStderr>,
}

impl Waiting {
    /// One that has seen the PR in the queue.
    fn start(dir: &Path, extra: &[&str]) -> Waiting {
        let mut waiting = Waiting::spawn(dir, extra);
        assert_eq!(waiting.line(), "waiting for #1 (1 queued)\n");
        waiting
    }

    /// One with `--join-timeout` that has read the queue without the PR.
    fn joining(dir: &Path) -> Waiting {
        let mut waiting = Waiting::spawn(dir, &["--join-timeout", "50"]);
        assert_eq!(waiting.line(), "waiting for #1 to join the queue\n");
        waiting
    }

    fn spawn(dir: &Path, extra: &[&str]) -> Waiting {
        let mut child = queue(dir, &["wait", "--pr", "1", "--timeout", "60"])
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("yonk runs");
        let stderr = BufReader::new(child.stderr.take().unwrap());
        Waiting { child, stderr }
    }

    /// The next line on stderr.
    fn line(&mut self) -> String {
        let mut line = String::new();
        self.stderr.read_line(&mut line).unwrap();
        line
    }

    /// The exit code, stdout and the rest of stderr.
    fn finish(mut self) -> (Option<i32>, String, String) {
        let mut err = String::new();
        self.stderr.read_to_string(&mut err).unwrap();
        let out = self.child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        (out.status.code(), text, err)
    }
}

/// `wait` on a PR that is no longer queued: exit code and stdout.
fn wait_now(dir: &Path, extra: &[&str]) -> (Option<i32>, String) {
    let out = queue(dir, &["wait", "--pr", "1", "--timeout", "60"])
        .args(extra)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

fn doc(text: &str) -> Value {
    assert_eq!(text.lines().count(), 1, "one document: {text}");
    serde_json::from_str(text).unwrap()
}

#[test]
fn landed_through_a_remote_prints_the_commit() {
    let dir = repo("landed");
    let base = dir.parent().unwrap().to_path_buf();
    let remote = base.join("remote.git");
    let runner = base.join("runner");
    let (dir_s, remote_s) = (dir.to_str().unwrap(), remote.to_str().unwrap());
    git(&base, &["clone", "-q", "--bare", dir_s, remote_s]);
    git(&base, &["clone", "-q", remote_s, runner.to_str().unwrap()]);
    git(&dir, &["remote", "add", "origin", remote_s]);
    git(&dir, &["push", "-q", "origin", "pr1:refs/pull/1/head"]);
    let origin = ["--remote", "origin"];
    let enqueue = ["enqueue", "--pr", "1", "--head", "pr1"];
    ok(yonk(&dir, &[&origin[..], &enqueue].concat()));

    let waiting = Waiting::start(&dir, &origin);
    let run = ["run", "--test-cmd", "true"];
    ok(yonk(&runner, &[&origin[..], &run].concat()));
    let (code, out, err) = waiting.finish();
    let main = git(&remote, &["rev-parse", "refs/heads/main"]);
    assert_eq!((code, out), (Some(0), format!("landed #1 as {main}\n")));
    assert_eq!(err, "", "one line for the whole wait");
}

#[test]
fn ejected_names_the_failing_test() {
    let dir = repo("ejected");
    enqueue(&dir);
    let waiting = Waiting::start(&dir, &[]);
    let text = git(&dir, &["show", &format!("{QUEUE_REF}:queue.json")]);
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let reason = "tests failed: tests/test_cart.py::test_total";
    state["entries"] = json!([]);
    state["log"] = json!([{"event": "ejected", "pr": 1, "reason": reason}]);
    save_state(&dir, &state.to_string());

    let (code, out, _) = waiting.finish();
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with("## #1 was ejected from the merge queue\n"),
        "{out}"
    );
    assert!(out.contains(&format!("```text\n{reason}\n```\n")), "{out}");
    assert!(out.contains("`yonk queue enqueue --pr 1`"), "{out}");

    let (code, out) = wait_now(&dir, &["--json"]);
    assert_eq!(code, Some(1), "{out}");
    let want = json!({
        "schema": "yonk/queue-wait", "schema_version": 1, "pr": 1,
        "outcome": "ejected", "commit": null, "reason": reason,
    });
    assert_eq!(doc(&out), want);
}

#[test]
fn ejected_by_a_real_run() {
    let dir = repo("real-eject");
    enqueue(&dir);
    let waiting = Waiting::start(&dir, &[]);
    eject(&dir);
    let (code, out, _) = waiting.finish();
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("tests failed"), "{out}");
}

#[test]
fn timeout_has_its_own_exit_code() {
    let dir = repo("timeout");
    enqueue(&dir);
    let wait = ["wait", "--pr", "1", "--timeout", "1"];
    let out = yonk(&dir, &wait);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let out = yonk(&dir, &[&wait[..], &["--json"]].concat());
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let doc = doc(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(doc["outcome"], "timeout");
    assert_eq!((&doc["commit"], &doc["reason"]), (&json!(null), &json!(null)));
}

#[test]
fn never_queued_is_an_error_at_once() {
    let dir = repo("never");
    // No queue at all, then a queue that never had PR 2.
    for pr in ["1", "2"] {
        let out = yonk(&dir, &["wait", "--pr", pr, "--json"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(&format!("#{pr} is not queued")), "{err}");
        let doc = doc(&String::from_utf8(out.stdout).unwrap());
        assert_eq!(doc["schema"], "yonk/error");
        enqueue(&dir);
    }
}

#[test]
fn queued_again_after_an_ejection_waits_for_the_new_outcome() {
    let dir = repo("again");
    enqueue(&dir);
    eject(&dir);
    enqueue(&dir);
    let waiting = Waiting::start(&dir, &[]);
    land(&dir);
    let (code, out, _) = waiting.finish();
    let main = git(&dir, &["rev-parse", "main"]);
    assert_eq!((code, out), (Some(0), format!("landed #1 as {main}\n")));
    // Started after the landing: the answer is there at once.
    let (code, out) = wait_now(&dir, &["--json"]);
    assert_eq!(code, Some(0), "{out}");
    let doc = doc(&out);
    assert_eq!(doc["outcome"], "landed");
    assert_eq!(doc["commit"], main);
}

#[test]
fn a_dequeue_is_not_reported_as_an_older_outcome() {
    let dir = repo("stale");
    enqueue(&dir);
    eject(&dir);
    enqueue(&dir);
    ok(yonk(&dir, &["dequeue", "--pr", "1"]));
    let (code, out) = wait_now(&dir, &["--json"]);
    assert_eq!(code, Some(1), "{out}");
    let dequeued = doc(&out);
    assert_eq!(dequeued["outcome"], "dequeued");
    assert_eq!(dequeued["reason"], json!(null));

    // An old landing is no success for a later stay in the queue either.
    enqueue(&dir);
    land(&dir);
    enqueue(&dir);
    ok(yonk(&dir, &["dequeue", "--pr", "1"]));
    let (code, out) = wait_now(&dir, &["--json"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(doc(&out)["outcome"], "dequeued");

    // Nor if an older yonk takes it out, which drops the landing's version.
    enqueue(&dir);
    let text = git(&dir, &["show", &format!("{QUEUE_REF}:queue.json")]);
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let before = state["log"].clone();
    state["entries"] = json!([]);
    for event in state["log"].as_array_mut().unwrap() {
        event.as_object_mut().unwrap().remove("yonk_version");
    }
    assert_ne!(state["log"], before);
    save_state(&dir, &state.to_string());
    let (code, out) = wait_now(&dir, &["--json"]);
    assert_eq!(code, Some(1), "{out}");
    assert_eq!(doc(&out)["outcome"], "dequeued");
}

#[test]
fn a_failed_read_is_retried_not_taken_for_an_outcome() {
    let dir = repo("retry");
    enqueue(&dir);
    let good = git(&dir, &["rev-parse", QUEUE_REF]);
    let mut waiting = Waiting::start(&dir, &[]);
    save_state(&dir, "not a queue");
    let warning = waiting.line();
    assert!(warning.contains("trying again"), "{warning}");
    git(&dir, &["update-ref", QUEUE_REF, &good]);
    land(&dir);
    let (code, out, _) = waiting.finish();
    assert_eq!(code, Some(0), "{out}");
}

#[test]
fn joins_late_and_lands() {
    // No queue at all when the wait starts.
    let dir = repo("join-land");
    let mut waiting = Waiting::joining(&dir);
    enqueue(&dir);
    assert_eq!(waiting.line(), "waiting for #1 (1 queued)\n");
    land(&dir);
    let (code, out, _) = waiting.finish();
    let main = git(&dir, &["rev-parse", "main"]);
    assert_eq!((code, out), (Some(0), format!("landed #1 as {main}\n")));
}

#[test]
fn joins_late_and_is_sent_back_between_two_reads() {
    let dir = repo("join-eject");
    let waiting = Waiting::joining(&dir);
    // Both within one pause: the wait may never read the PR as queued.
    enqueue(&dir);
    eject(&dir);
    let (code, out, err) = waiting.finish();
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(out.contains("tests failed"), "{out}");
}

#[test]
fn never_joins() {
    let dir = repo("join-never");
    let out = yonk(&dir, &["wait", "--pr", "1", "--join-timeout", "1", "--json"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("#1 wasn't queued within 1 seconds"), "{err}");
    let doc = doc(&String::from_utf8(out.stdout).unwrap());
    assert_eq!(doc["schema"], "yonk/error");
}

#[test]
fn an_earlier_ejection_is_not_the_outcome_of_a_pr_labeled_again() {
    let dir = repo("join-again");
    enqueue(&dir);
    eject(&dir);
    let out = yonk(&dir, &["wait", "--pr", "1", "--join-timeout", "1"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(out.stdout, b"", "{out:?}");

    let mut waiting = Waiting::joining(&dir);
    enqueue(&dir);
    assert_eq!(waiting.line(), "waiting for #1 (1 queued)\n");
    land(&dir);
    let (code, out, _) = waiting.finish();
    assert_eq!(code, Some(0), "{out}");
}

#[test]
fn a_timeout_shorter_than_the_join_timeout_limits_the_wait() {
    let dir = repo("join-short");
    let start = Instant::now();
    let wait = ["wait", "--pr", "1", "--timeout", "1", "--join-timeout", "300"];
    let out = yonk(&dir, &wait);
    assert!(start.elapsed() < Duration::from_secs(100));
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("wasn't queued within 1 seconds"), "{err}");

    // Once it has joined, `--timeout` ends the wait as it always did.
    enqueue(&dir);
    let out = yonk(&dir, &wait);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
}
