//! `yonk queue status --mine` against a local bare remote: a developer clone
//! queues PRs, and a runner clone lands them or sends them back.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use yonk_core::queue::{engine::Event, git::Git, state};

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
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_PAGE_CHILD")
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

fn ok(out: Output) -> String {
    assert!(out.status.success(), "yonk failed: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// `yonk queue` in `dir`, through the remote.
fn origin(dir: &Path, args: &[&str]) -> String {
    ok(queue(dir, &[&["--remote", "origin"], args].concat())
        .output()
        .unwrap())
}

/// `yonk queue status --mine`, without `--remote`.
fn mine(dir: &Path) -> String {
    ok(queue(dir, &["status", "--mine"]).output().unwrap())
}

/// The PRs in `yonk queue status --mine --json`.
fn mine_json(dir: &Path) -> Vec<Value> {
    let args = ["status", "--mine", "--json"];
    let text = ok(queue(dir, &args).output().unwrap());
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["schema"], "yonk/queue-status");
    assert_eq!(doc["schema_version"], 1);
    doc["mine"].as_array().unwrap().clone()
}

struct Setup {
    base: PathBuf,
    remote: PathBuf,
    dev: PathBuf,
    runner: PathBuf,
}

/// Branches `pr1` (adds `two` to the file), `pr2` (adds another file) and
/// `pr3` (conflicts with `pr1`), pushed as the heads of PRs 1 to 3.
fn setup(name: &str) -> Setup {
    let base = std::env::temp_dir().join(format!("yonk-queue-mine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (remote, dev, runner) = (
        base.join("remote.git"),
        base.join("dev"),
        base.join("runner"),
    );
    std::fs::create_dir_all(&dev).unwrap();
    git(&dev, &["init", "-q", "-b", "main"]);
    std::fs::write(dev.join("notes.txt"), "one\n").unwrap();
    git(&dev, &["add", "-A"]);
    git(&dev, &["commit", "-q", "-m", "init"]);
    let (dev_s, remote_s) = (dev.to_str().unwrap(), remote.to_str().unwrap());
    git(&base, &["clone", "-q", "--bare", dev_s, remote_s]);
    git(&base, &["clone", "-q", remote_s, runner.to_str().unwrap()]);
    git(&dev, &["remote", "add", "origin", remote_s]);
    for (n, file, text) in [
        (1, "notes.txt", "one\ntwo\n"),
        (2, "other.txt", "other\n"),
        (3, "notes.txt", "one\nthree\n"),
    ] {
        let branch = format!("pr{n}");
        git(&dev, &["checkout", "-q", "-b", &branch, "main"]);
        std::fs::write(dev.join(file), text).unwrap();
        git(&dev, &["add", "-A"]);
        git(&dev, &["commit", "-q", "-m", &branch]);
        let spec = format!("{branch}:refs/pull/{n}/head");
        git(&dev, &["push", "-q", "origin", &spec]);
    }
    git(&dev, &["checkout", "-q", "-b", "scratch", "main"]);
    Setup {
        base,
        remote,
        dev,
        runner,
    }
}

impl Setup {
    fn enqueue(&self, dir: &Path, n: u64) {
        let (n, head) = (n.to_string(), format!("pr{n}"));
        origin(dir, &["enqueue", "--pr", &n, "--head", &head]);
    }

    fn run(&self, test_cmd: &str) -> String {
        origin(&self.runner, &["run", "--test-cmd", test_cmd])
    }

    /// Send PR 1 back. Main passes: if it failed too, the PR would be held.
    fn eject_1(&self) {
        let out = self.run("! grep -q two notes.txt");
        assert!(out.contains("ejected #1: tests failed"), "{out}");
    }

    fn main(&self) -> String {
        git(&self.remote, &["rev-parse", "refs/heads/main"])
    }

    fn file(&self) -> PathBuf {
        self.dev.join(".git/yonk/queue-mine.json")
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.file()).unwrap()
    }
}

#[test]
fn landed_is_reported_once_with_its_commit() {
    let s = setup("landed");
    s.enqueue(&s.dev, 1);
    s.run("true");
    assert_eq!(mine(&s.dev), format!("landed #1 as {}\n", s.main()));
    assert_eq!(mine(&s.dev), "", "reported before");

    s.enqueue(&s.dev, 2);
    s.run("true");
    let want = json!({
        "pr": 2, "head": git(&s.dev, &["rev-parse", "pr2"]), "remote": "origin",
        "main": "main", "outcome": "landed", "commit": s.main(), "reason": null,
        "failure": null,
    });
    assert_eq!(mine_json(&s.dev), [want]);
    let again = queue(&s.dev, &["status", "--mine", "--json"]).output();
    assert_eq!(ok(again.unwrap()), "");
}

#[test]
fn sent_back_shows_the_stage_and_the_failing_tests() {
    let s = setup("tests");
    let output = s.base.join("output.txt");
    std::fs::write(&output, include_str!("fixtures/run/pytest-fail.txt")).unwrap();
    let cmd = format!(
        "grep -q two notes.txt || exit 0; cat '{}'; exit 1",
        output.display()
    );
    s.enqueue(&s.dev, 1);
    s.run(&cmd);
    // `--dry-run` forgets nothing, so the JSON is about the same PR.
    let dry = queue(&s.dev, &["status", "--mine", "--dry-run"])
        .output()
        .unwrap();
    let text = ok(dry);
    assert!(text.starts_with("ejected #1: tests failed"), "{text}");
    assert!(text.contains("- `test_calc.py::test_negative`"), "{text}");

    let got = mine_json(&s.dev);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["outcome"], "ejected");
    assert_eq!(got[0]["commit"], Value::Null);
    let reason = got[0]["reason"].as_str().unwrap();
    assert!(reason.starts_with("tests failed"), "{reason}");
    assert_eq!(got[0]["failure"]["stage"], "tests");
    let tests = got[0]["failure"]["tests"].as_array().unwrap();
    assert_eq!(tests[0]["name"], "test_calc.py::test_negative");
    assert_eq!(mine(&s.dev), "", "reported before");
}

#[test]
fn sent_back_for_a_conflict_names_the_other_pr() {
    let s = setup("clash");
    s.enqueue(&s.dev, 1);
    s.enqueue(&s.dev, 3);
    s.run("true");
    let text = mine(&s.dev);
    let landed = format!("landed #1 as {}\nejected #3: ", s.main());
    assert!(text.starts_with(&landed), "{text}");
    assert!(text.contains("Clashes with PR #1"), "{text}");
    assert_eq!(mine(&s.dev), "", "reported before");
}

#[test]
fn a_dequeued_pr_is_not_reported_with_an_older_outcome() {
    let s = setup("dequeued");
    s.enqueue(&s.dev, 1);
    s.eject_1();
    s.enqueue(&s.dev, 1);
    origin(&s.dev, &["dequeue", "--pr", "1"]);
    // Later changes to the queue are about other PRs.
    s.enqueue(&s.dev, 2);
    s.run("true");
    let got = mine_json(&s.dev);
    let outcomes: Vec<_> = got.iter().map(|pr| (&pr["pr"], &pr["outcome"])).collect();
    assert_eq!(
        outcomes,
        [
            (&json!(1), &json!("dequeued")),
            (&json!(2), &json!("landed"))
        ]
    );
    assert_eq!(got[0]["reason"], Value::Null);
    assert_eq!(got[0]["failure"], Value::Null);

    s.enqueue(&s.dev, 1);
    origin(&s.dev, &["dequeue", "--pr", "1"]);
    let want = "#1 was taken out of the queue without landing\n";
    assert_eq!(mine(&s.dev), want);
    assert_eq!(mine(&s.dev), "", "reported before");

    // PR 2 landed. An older yonk, which drops the version of a landing, takes
    // it out after it was queued again.
    s.enqueue(&s.dev, 2);
    git(&s.dev, &["config", "user.name", "t"]);
    git(&s.dev, &["config", "user.email", "t@example.com"]);
    let repo = Git {
        repo: s.dev.clone(),
    };
    let stored = state::load(&repo, Some("origin")).unwrap();
    let (mut old, at) = (stored.state, stored.commit);
    old.remove(2);
    let mut dropped = 0;
    for event in &mut old.log {
        if let Event::Landed { yonk_version, .. } = event {
            dropped += u32::from(yonk_version.take().is_some());
        }
    }
    assert_eq!(dropped, 1);
    state::save(&repo, Some("origin"), at.as_deref(), &old, "dequeue #2").unwrap();
    assert_eq!(mine(&s.dev), want.replace("#1", "#2"));
}

#[test]
fn a_queued_pr_gets_one_line_every_time() {
    let s = setup("queued");
    s.enqueue(&s.dev, 1);
    for _ in 0..2 {
        assert_eq!(mine(&s.dev), "#1 is still queued\n");
    }
    assert_eq!(mine_json(&s.dev)[0]["outcome"], "queued");
}

#[test]
fn queued_again_after_being_sent_back() {
    let s = setup("again");
    s.enqueue(&s.dev, 1);
    s.eject_1();
    s.enqueue(&s.dev, 1);
    assert_eq!(mine(&s.dev), "#1 is still queued\n");
    s.run("true");
    assert_eq!(mine(&s.dev), format!("landed #1 as {}\n", s.main()));
    assert_eq!(mine(&s.dev), "");
}

#[test]
fn two_worktrees_see_only_their_own() {
    let s = setup("worktrees");
    let other = s.base.join("other");
    let other_s = other.to_str().unwrap();
    git(
        &s.dev,
        &["worktree", "add", "-q", "--detach", other_s, "main"],
    );
    s.enqueue(&s.dev, 1);
    s.enqueue(&other, 2);
    s.run("true");
    let landed = |out: &str, n: u64| {
        assert!(out.starts_with(&format!("landed #{n} as ")), "{out}");
        assert_eq!(out.lines().count(), 1, "{out}");
    };
    landed(&mine(&s.dev), 1);
    assert_eq!(mine(&s.dev), "");
    landed(&mine(&other), 2);
    assert_eq!(mine(&other), "");
}

#[test]
fn the_agent_id_comes_from_the_environment_or_the_worktree_setting() {
    let s = setup("ids");
    let enqueue = [
        "--remote", "origin", "enqueue", "--pr", "1", "--head", "pr1",
    ];
    let status = ["status", "--mine"];
    ok(queue(&s.dev, &enqueue)
        .env("YONK_AGENT_ID", "ann")
        .output()
        .unwrap());
    assert_eq!(mine(&s.dev), "", "the worktree itself queued nothing");
    let ann = queue(&s.dev, &status)
        .env("YONK_AGENT_ID", "ann")
        .output()
        .unwrap();
    assert_eq!(ok(ann), "#1 is still queued\n");

    git(&s.dev, &["config", "extensions.worktreeConfig", "true"]);
    git(&s.dev, &["config", "--worktree", "yonk.agent", "bob"]);
    s.enqueue(&s.dev, 2);
    assert_eq!(mine(&s.dev), "#2 is still queued\n");
    let bob = queue(&s.dev, &status)
        .env("YONK_AGENT", "bob")
        .output()
        .unwrap();
    assert_eq!(ok(bob), "#2 is still queued\n");
}

#[test]
fn nothing_remembered_prints_nothing_and_reads_no_remote() {
    let s = setup("nothing");
    for extra in [&[][..], &["--json"]] {
        let args = ["--remote", "/nonexistent", "status", "--mine"];
        let out = queue(&s.dev, &args).args(extra).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
    }
    assert!(!s.file().exists());
}

#[test]
fn an_unreachable_remote_forgets_nothing() {
    let s = setup("unreachable");
    s.enqueue(&s.dev, 1);
    s.run("true");
    let before = s.bytes();
    let away = s.base.join("away.git");
    std::fs::rename(&s.remote, &away).unwrap();
    let out = queue(&s.dev, &["status", "--mine"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("the queue of remote `origin`"), "{err}");
    assert_eq!(s.bytes(), before);
    std::fs::rename(&away, &s.remote).unwrap();
    assert_eq!(mine(&s.dev), format!("landed #1 as {}\n", s.main()));
}

#[test]
fn a_damaged_file_is_reported_and_does_not_stop_enqueue() {
    let s = setup("damaged");
    s.enqueue(&s.dev, 1);
    let damaged = &s.bytes()[..20];
    std::fs::write(s.file(), damaged).unwrap();
    let out = queue(&s.dev, &["status", "--mine"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("queue-mine.json is damaged"), "{err}");

    let enqueue = [
        "--remote", "origin", "enqueue", "--pr", "2", "--head", "pr2",
    ];
    let warns = || {
        let out = queue(&s.dev, &enqueue).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.starts_with("queued #2 at "), "{text}");
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(err.contains("warning: "), "{err}");
        err
    };
    assert!(warns().contains("queue-mine.json is damaged"));
    assert_eq!(s.bytes(), damaged, "kept as it was");

    // A file where the directory should be.
    let dir = s.dev.join(".git/yonk");
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::write(&dir, "").unwrap();
    warns();
}

#[test]
fn a_preview_or_a_page_forgets_nothing() {
    let s = setup("pages");
    s.enqueue(&s.dev, 1);
    s.enqueue(&s.dev, 2);
    s.run("true");
    let before = s.bytes();
    let run = |extra: &[&str]| {
        let args = [&["status", "--mine"], extra].concat();
        ok(queue(&s.dev, &args).output().unwrap())
    };
    let whole = run(&["--dry-run"]);
    assert_eq!(whole.lines().count(), 2, "{whole}");
    // One line per page.
    let first = run(&["--budget", "1"]);
    let cursor = first.trim_end().rsplit(' ').next().unwrap();
    let second = run(&["--budget", "1", "--cursor", cursor]);
    let lines: Vec<&str> = whole.lines().collect();
    assert!(first.starts_with(lines[0]), "{first}");
    assert!(second.starts_with(lines[1]), "{second}");
    assert_eq!(s.bytes(), before);
    assert_eq!(mine(&s.dev), whole);
    assert_eq!(mine(&s.dev), "");
}
