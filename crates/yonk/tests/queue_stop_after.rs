//! `yonk queue run --stop-after`: the real `yonk` on a local repository. No
//! network.
//!
//! The limits are seconds, so the tests that depend on one leave room for a slow
//! machine: a test command that must be running when the limit passes sleeps
//! until well after it. When a test may go on is a table in
//! `yonk_core::queue::time_limit`.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

/// A repository with `main`, pull requests as branches off it, and a
/// directory `$SEEN` for what the test commands write.
struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let f = Fixture {
            tmp: TempDir::new(&format!("queue-stop-after-{name}")),
        };
        for dir in ["repo", "seen", "tmp"] {
            std::fs::create_dir(f.tmp.join(dir)).unwrap();
        }
        f.git(&["init", "-q", "-b", "main"]);
        f.commit("base.txt");
        f.git(&["checkout", "-q", "-b", "scratch"]);
        f
    }

    fn repo(&self) -> PathBuf {
        self.tmp.join("repo")
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(self.repo())
            .env("HOME", self.tmp.path())
            // What the queue leaves behind would be here.
            .env("TMPDIR", self.tmp.join("tmp"))
            .env("SEEN", self.tmp.join("seen"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_QUEUE_SLOT");
        cmd
    }

    fn git(&self, args: &[&str]) -> String {
        ok(&self.command("git").args(args).output().unwrap())
            .trim()
            .to_string()
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.repo().join(file), "x\n").unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", file]);
    }

    /// Queue pull request `pr`, which adds the file `<pr>.txt`.
    fn enqueue(&self, pr: u64) {
        self.git(&["checkout", "-q", "-b", &format!("pr{pr}"), "main"]);
        self.commit(&format!("{pr}.txt"));
        self.git(&["checkout", "-q", "scratch"]);
        let (n, head) = (pr.to_string(), format!("pr{pr}"));
        let mut cmd = self.command(YONK);
        cmd.args(["queue", "enqueue", "--pr", &n, "--head", &head]);
        ok(&cmd.output().unwrap());
    }

    /// `queue run --retries 0 --test-cmd test` with `args`.
    fn run_command(&self, test: &str, args: &[&str]) -> Command {
        let mut cmd = self.command(YONK);
        cmd.args(["queue", "run", "--retries", "0", "--test-cmd"])
            .arg(test)
            .args(args);
        cmd
    }

    fn run(&self, test: &str, args: &[&str]) -> Output {
        self.run_command(test, args).output().unwrap()
    }

    fn status(&self) -> Value {
        let mut cmd = self.command(YONK);
        cmd.args(["queue", "status", "--json"]);
        serde_json::from_str(&ok(&cmd.output().unwrap())).unwrap()
    }

    fn queued(&self) -> Vec<u64> {
        let status = self.status();
        let entries = status["entries"].as_array().unwrap();
        entries.iter().map(|e| e["pr"].as_u64().unwrap()).collect()
    }

    /// The lines of `$SEEN/runs`.
    fn runs(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.tmp.join("seen/runs")).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    /// No worktree, and nothing in the temp dir.
    #[track_caller]
    fn assert_clean(&self) {
        let worktrees = self.git(&["worktree", "list"]);
        assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
        let left: Vec<_> = std::fs::read_dir(self.tmp.join("tmp"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

#[track_caller]
fn ok(out: &Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// Every line, without the commit of a landing.
fn lines(out: &str) -> Vec<String> {
    let cut = |l: &str| match l.split_once(" as ") {
        Some((landed, _)) if landed.starts_with("landed ") => landed.to_string(),
        _ => l.to_string(),
    };
    out.lines().map(cut).collect()
}

/// A test command that notes that it ran, then does what `cases` say about
/// `$YONK_QUEUE_PRS`.
fn test(cases: &str) -> String {
    format!("echo \"$YONK_QUEUE_PRS\" >> \"$SEEN/runs\"; case \"$YONK_QUEUE_PRS\" in {cases} esac")
}

const ONE_EACH: [&str; 2] = ["--max-batch", "1"];

#[test]
fn no_batch_starts_after_the_limit() {
    for parallel in [&[][..], &["--parallel", "2"]] {
        let f = Fixture::new("between");
        // With `--parallel`, two that can't be tested side by side.
        f.enqueue(1);
        f.git(&["checkout", "-q", "-b", "same", "pr1"]);
        std::fs::write(f.repo().join("1.txt"), "x\ny\n").unwrap();
        f.git(&["commit", "-q", "-am", "same file"]);
        f.git(&["checkout", "-q", "scratch"]);
        let mut cmd = f.command(YONK);
        ok(&cmd
            .args(["queue", "enqueue", "--pr", "2", "--head", "same"])
            .output()
            .unwrap());
        // The first test outlasts the limit. No earlier one: it goes on.
        let args = [&ONE_EACH[..], &["--stop-after", "4"], parallel].concat();
        let out = ok(&f.run(&test("1) sleep 5;;"), &args));
        assert_eq!(
            lines(&out),
            [
                "landed #1",
                "stopped for the time limit of 4 s; 1 still queued: #2"
            ]
        );
        assert_eq!(f.runs(), ["1"]);
        assert_eq!(f.queued(), [2]);
        f.assert_clean();
        // The next run goes on with it.
        let out = ok(&f.run("true", &["--stop-after", "600"]));
        assert_eq!(lines(&out), ["landed #2", "queue empty"]);
    }
}

#[test]
fn a_test_that_runs_at_the_limit_goes_on_if_the_last_one_fits() {
    let f = Fixture::new("fits");
    f.enqueue(1);
    f.enqueue(2);
    f.enqueue(3);
    // 4 s are left after 20, and the first test took a moment.
    let args = [&ONE_EACH[..], &["--stop-after", "20"]].concat();
    let out = ok(&f.run(&test("2) sleep 21;;"), &args));
    assert_eq!(
        lines(&out),
        [
            "landed #1",
            "landed #2",
            "stopped for the time limit of 20 s; 1 still queued: #3"
        ]
    );
}

#[test]
fn a_test_that_runs_at_the_limit_is_stopped_if_the_last_one_does_not_fit() {
    for parallel in [&[][..], &["--parallel", "2"]] {
        let f = Fixture::new("stopped");
        f.enqueue(1);
        f.enqueue(2);
        f.enqueue(3);
        // 2 s are left after 10, and the first test took 3.
        let args = [&ONE_EACH[..], &["--stop-after", "10"], parallel].concat();
        let began = Instant::now();
        let slow = test("1) sleep 3;; *) sleep 100 & wait; touch \"$SEEN/over\";;");
        let out = ok(&f.run(&slow, &args));
        assert!(began.elapsed() < Duration::from_secs(60));
        assert_eq!(
            lines(&out),
            [
                "landed #1",
                "stopped for the time limit of 10 s; 2 still queued: #2 #3"
            ]
        );
        // Nobody was sent back or moved, and nothing was noted about CI.
        assert_eq!(f.queued(), [2, 3]);
        let status = f.status();
        assert_eq!(status["log"].as_array().unwrap().len(), 1, "{status}");
        assert!(
            !ok(&f.command(YONK).args(["queue", "status"]).output().unwrap()).contains("waiting:")
        );
        assert!(!f.tmp.join("seen/over").exists());
        f.assert_clean();
    }
}

/// The retry of a PR that failed is part of its batch. Stopped, it decides
/// nothing, and the line says that the run got nowhere.
#[test]
fn a_stopped_retry_sends_nobody_back() {
    let f = Fixture::new("retry");
    f.enqueue(1);
    let twice = "if [ -e \"$SEEN/again\" ]; then sleep 100; fi; \
                 touch \"$SEEN/again\"; sleep 4; exit 1";
    let mut cmd = f.command(YONK);
    cmd.args(["queue", "run", "--stop-after", "5", "--test-cmd", twice]);
    let out = cmd.output().unwrap();
    assert_eq!(
        lines(&ok(&out)),
        ["stopped for the time limit of 5 s; 1 still queued: #1; no batch was finished"]
    );
    assert_eq!(f.queued(), [1]);
    f.assert_clean();
}

#[test]
fn an_empty_or_paused_queue_says_so_and_not_that_time_is_up() {
    let f = Fixture::new("empty");
    let args = ["--stop-after", "4"];
    assert_eq!(lines(&ok(&f.run("true", &args))), ["queue empty"]);
    // It became empty after the limit.
    f.enqueue(1);
    let out = ok(&f.run("sleep 5", &args));
    assert_eq!(lines(&out), ["landed #1", "queue empty"]);

    // Paused while the limit passes.
    f.enqueue(2);
    f.enqueue(3);
    let pause = format!(
        "sleep 5; '{YONK}' queue -C \"{}\" pause --reason freeze",
        f.repo().display()
    );
    let args = [&ONE_EACH[..], &args].concat();
    let out = ok(&f.run(&pause, &args));
    assert!(out.contains("the queue is paused by"), "{out}");
    assert!(!out.contains("time limit"), "{out}");
    assert_eq!(f.queued(), [2, 3]);
}

/// CI that is down is not a time limit: whoever starts the next run must know.
#[test]
fn an_outage_at_the_limit_is_still_an_outage() {
    for parallel in [&[][..], &["--parallel", "2"]] {
        let f = Fixture::new("outage");
        f.enqueue(1);
        let args = [&["--stop-after", "4"][..], parallel].concat();
        let out = f
            .run_command("sleep 5; exit 75", &args)
            .env("YONK_QUEUE_OUTAGE_WAIT", "0")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(4), "{out:?}");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(!said.contains("stopped for the time limit"), "{said}");
        assert_eq!(f.queued(), [1]);
    }
}

/// Main fails, and every PR is held for it: starting again would not help.
#[test]
fn a_broken_main_at_the_limit_keeps_its_exit_code() {
    let f = Fixture::new("broken");
    f.enqueue(1);
    let out = f.run("sleep 5; exit 1", &["--stop-after", "4"]);
    // The PR and then main fail, or the limit stops the test of main.
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    match out.status.code() {
        Some(3) => assert!(!said.contains("stopped for the time limit"), "{said}"),
        code => assert!(
            code == Some(0) && said.ends_with("no batch was finished\n"),
            "{out:?}"
        ),
    }
    assert_eq!(f.queued(), [1]);
}

/// The test command is in a process group of its own then.
#[test]
fn an_interrupt_stops_the_test_command_too() {
    let f = Fixture::new("interrupt");
    f.enqueue(1);
    let slow = "touch \"$SEEN/started\"; sleep 100 & wait; touch \"$SEEN/over\"";
    let mut cmd = f.run_command(slow, &["--stop-after", "600"]);
    let child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let began = Instant::now();
    while !f.tmp.join("seen/started").exists() {
        assert!(began.elapsed() < Duration::from_secs(60), "never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let id = child.id().to_string();
    assert!(Command::new("kill")
        .args(["-INT", &id])
        .status()
        .unwrap()
        .success());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(130), "{out:?}");
    assert!(began.elapsed() < Duration::from_secs(90));
    assert_eq!(f.queued(), [1]);
    f.assert_clean();
}
