//! `yonk queue` when PRs change under it, with the real command on local temp
//! git repos: a new push or a dequeue while the PR is being tested, and a
//! branch stacked on another PR's branch. The test command waits for a file,
//! so a test can change the queue in the middle of a run. No network.
//!
//! Some of this pins today's behaviour rather than an ideal: a PR dequeued or
//! pushed to while its tests run still lands the head that passed, and a
//! stacked PR brings the commits of the PR below it even if that one was
//! ejected or dequeued. In every case only a commit that passed lands.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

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

fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A repo whose main holds only `base.txt`, checked out on a scratch branch so
/// the queue can move main. Its parent directory holds the test command's files.
struct Repo {
    dir: PathBuf,
}

/// A file to write (`Some`) or delete (`None`).
type Edit<'a> = (&'a str, Option<&'a str>);

impl Repo {
    fn new(name: &str) -> Repo {
        let base =
            std::env::temp_dir().join(format!("yonk-queue-changed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo { dir };
        repo.git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.dir.join("base.txt"), "base\n").unwrap();
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "init"]);
        repo.git(&["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn outside(&self, file: &str) -> PathBuf {
        self.dir.parent().unwrap().join(file)
    }

    fn git(&self, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        ok(hermetic(cmd.arg("-C").arg(&self.dir).args(args))
            .output()
            .expect("git runs"))
    }

    fn yonk(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(YONK);
        hermetic(cmd.arg("queue").arg("-C").arg(&self.dir).args(args)).env("HOME", &self.dir);
        cmd
    }

    /// Commit `edits` on top of `from`; returns the new head.
    fn commit(&self, from: &str, edits: &[Edit]) -> String {
        self.git(&["checkout", "-q", "--detach", from]);
        for (file, text) in edits {
            let path = self.dir.join(file);
            match text {
                Some(text) => std::fs::write(path, text).unwrap(),
                None => std::fs::remove_file(path).unwrap(),
            }
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "change"]);
        let head = self.git(&["rev-parse", "HEAD"]).trim().to_string();
        self.git(&["checkout", "-q", "scratch"]);
        head
    }

    fn enqueue(&self, pr: u64, head: &str) {
        let out = self
            .yonk(&["enqueue", "--pr", &pr.to_string(), "--head", head])
            .output();
        let out = ok(out.unwrap());
        assert!(
            out.starts_with(&format!("queued #{pr} at {}", &head[..10])),
            "{out}"
        );
    }

    fn dequeue(&self, pr: u64) {
        let out = self.yonk(&["dequeue", "--pr", &pr.to_string()]).output();
        assert_eq!(ok(out.unwrap()), format!("dequeued #{pr}\n"));
    }

    /// `queue run`, without retries so each batch is tested once. The test
    /// command logs each run, fails if `BROKEN` is in the tree and logs each
    /// pass; if `hold`, the first run waits for the file `go`.
    fn run_cmd(&self, hold: bool, extra: &[&str]) -> Command {
        let wait = "touch \"$T/started\"; i=0; until test -e \"$T/go\"; do \
                    i=$((i+1)); test $i -lt 1200 || exit 9; sleep 0.05; done; ";
        let cmd = format!(
            "T='{}'; echo \"$YONK_QUEUE_PRS\" >> \"$T/tested\"; {}\
             test ! -e BROKEN || exit 1; echo \"$YONK_QUEUE_CANDIDATE\" >> \"$T/passed\"",
            self.dir.parent().unwrap().display(),
            if hold {
                format!("if test ! -e \"$T/started\"; then {wait}fi; ")
            } else {
                String::new()
            }
        );
        let mut args = vec!["run", "--retries", "0", "--test-cmd", &cmd];
        args.extend(extra);
        self.yonk(&args)
    }

    /// Run the queue until it is empty; returns the printed lines.
    fn run(&self) -> Vec<String> {
        lines(&ok(self.run_cmd(false, &[]).output().unwrap()))
    }

    /// Run one step and call `change` while its tests are running.
    fn step_while(&self, change: impl FnOnce()) -> Vec<String> {
        let mut child = self
            .run_cmd(true, &["--once"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("yonk runs");
        let start = Instant::now();
        while !self.outside("started").exists() {
            if child.try_wait().unwrap().is_some() || start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let out = child.wait_with_output().unwrap();
                panic!("the test command did not start: {out:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        change();
        // Still running, so `change` really came in the middle.
        assert!(child.try_wait().unwrap().is_none());
        std::fs::write(self.outside("go"), "").unwrap();
        lines(&ok(child.wait_with_output().unwrap()))
    }

    /// The PRs of each run of the test command, in order.
    fn tested(&self) -> Vec<String> {
        lines(&std::fs::read_to_string(self.outside("tested")).unwrap_or_default())
    }

    fn status(&self) -> Value {
        let out = self.yonk(&["status", "--json"]).output();
        serde_json::from_str(&ok(out.unwrap())).unwrap()
    }

    /// The queued PRs with their heads.
    fn queued(&self) -> Vec<(u64, String)> {
        let entries = self.status()["entries"].as_array().unwrap().clone();
        let entry = |e: &Value| {
            let head = e["head"].as_str().unwrap().to_string();
            (e["pr"].as_u64().unwrap(), head)
        };
        entries.iter().map(entry).collect()
    }

    /// The queue's log as `landed [1]` or `ejected 1`. Also checks that main
    /// got where it is only through logged landings, each of which passed.
    fn log(&self) -> Vec<String> {
        let passed = std::fs::read_to_string(self.outside("passed")).unwrap_or_default();
        let mut tip = self
            .git(&["rev-list", "--max-parents=0", "scratch"])
            .trim()
            .to_string();
        let mut events = Vec::new();
        for e in self.status()["log"].as_array().unwrap() {
            if e["event"] == "landed" {
                let commit = e["commit"].as_str().unwrap();
                assert!(passed.lines().any(|p| p == commit), "untested: {e}");
                assert_eq!(e["base"], json!(tip));
                tip = commit.to_string();
                events.push(format!("landed {}", e["prs"]));
            } else {
                events.push(format!("ejected {}", e["pr"]));
            }
        }
        assert_eq!(self.git(&["rev-parse", "main"]).trim(), tip);
        events
    }

    /// The files on main besides `base.txt`, as `name=text`.
    fn main_files(&self) -> Vec<String> {
        self.git(&["ls-tree", "-r", "--name-only", "main"])
            .lines()
            .filter(|f| *f != "base.txt")
            .map(|f| format!("{f}={}", self.git(&["show", &format!("main:{f}")]).trim()))
            .collect()
    }

    fn on_main(&self, head: &str) -> bool {
        self.git(&["rev-list", "main"]).lines().any(|c| c == head)
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

/// Checks the printed lines, with the commit cut off each `landed ... as`.
#[track_caller]
fn assert_printed(out: &[String], want: &[&str]) {
    let cut = |l: &String| match l.split_once(" as ") {
        Some((landed, _)) => landed.to_string(),
        None => l.clone(),
    };
    assert_eq!(out.iter().map(cut).collect::<Vec<_>>(), want, "{out:#?}");
}

const FAILED_1: &str = "ejected #1: tests failed (exit status: 1)";
const FAILED_2: &str = "ejected #2: tests failed (exit status: 1)";
const NONE: [&str; 0] = [];

#[test]
fn new_head_stays_queued_when_its_old_head_lands() {
    let r = Repo::new("push-pass");
    let old = r.commit("main", &[("one.txt", Some("old"))]);
    let new = r.commit(&old, &[("one.txt", Some("new"))]);
    r.enqueue(1, &old);
    let out = r.step_while(|| r.enqueue(1, &new));
    assert_printed(&out, &["landed #1", "stopped after 1 step; 1 still queued: #1"]);
    assert_eq!(r.main_files(), ["one.txt=old"]);
    assert!(r.on_main(&old) && !r.on_main(&new));
    assert_eq!(r.queued(), [(1, new.clone())]);
    assert_eq!(r.log(), ["landed [1]"]);

    assert_printed(&r.run(), &["landed #1", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=new"]);
    assert!(r.on_main(&new));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1]", "landed [1]"]);
    assert_eq!(r.tested(), ["1", "1"]);
}

#[test]
fn new_head_stays_queued_when_its_old_head_fails() {
    let r = Repo::new("push-fail");
    let old = r.commit("main", &[("one.txt", Some("old")), ("BROKEN", Some("x"))]);
    // A force push: the new head doesn't contain the old one.
    let new = r.commit("main", &[("one.txt", Some("new"))]);
    r.enqueue(1, &old);
    let out = r.step_while(|| r.enqueue(1, &new));
    // The line is about the old head; the PR is not out of the queue.
    assert_printed(&out, &[FAILED_1, "stopped after 1 step; 1 still queued: #1"]);
    assert_eq!(r.main_files(), NONE);
    assert_eq!(r.queued(), [(1, new.clone())]);
    assert_eq!(r.log(), NONE);

    assert_printed(&r.run(), &["landed #1", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=new"]);
    assert!(r.on_main(&new) && !r.on_main(&old));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1]"]);
}

#[test]
fn new_head_stays_queued_when_a_batch_with_its_old_head_lands() {
    let r = Repo::new("push-batch-pass");
    let one = r.commit("main", &[("one.txt", Some("1"))]);
    let old = r.commit("main", &[("two.txt", Some("old"))]);
    let new = r.commit(&old, &[("two.txt", Some("new"))]);
    r.enqueue(1, &one);
    r.enqueue(2, &old);
    let out = r.step_while(|| r.enqueue(2, &new));
    assert_printed(&out, &["landed #1 #2", "stopped after 1 step; 1 still queued: #2"]);
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=old"]);
    assert!(!r.on_main(&new));
    assert_eq!(r.queued(), [(2, new)]);
    assert_eq!(r.log(), ["landed [1,2]"]);

    assert_printed(&r.run(), &["landed #2", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=new"]);
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1,2]", "landed [2]"]);
    assert_eq!(r.tested(), ["1 2", "2"]);
}

#[test]
fn new_head_is_tested_after_a_batch_with_its_old_head_fails() {
    let r = Repo::new("push-batch-fail");
    let one = r.commit("main", &[("one.txt", Some("1"))]);
    let old = r.commit("main", &[("two.txt", Some("old")), ("BROKEN", Some("x"))]);
    let new = r.commit("main", &[("two.txt", Some("new"))]);
    r.enqueue(1, &one);
    r.enqueue(2, &old);
    let out = r.step_while(|| r.enqueue(2, &new));
    let split = "batch failed (tests failed (exit status: 1)); bisecting [1] | [2]";
    assert_printed(&out, &[split, "stopped after 1 step; 2 still queued: #1 #2"]);
    assert_eq!(r.main_files(), NONE);
    assert_eq!(r.queued(), [(1, one), (2, new.clone())]);
    assert_eq!(r.status()["splits"], json!([[1], [2]]));
    assert_eq!(r.log(), NONE);

    assert_printed(&r.run(), &["landed #1", "landed #2", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=new"]);
    assert!(r.on_main(&new) && !r.on_main(&old));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1]", "landed [2]"]);
    assert_eq!(r.tested(), ["1 2", "1", "2"]);
}

#[test]
fn pr_dequeued_while_its_tests_pass_still_lands() {
    let r = Repo::new("dequeue-pass");
    let one = r.commit("main", &[("one.txt", Some("1"))]);
    r.enqueue(1, &one);
    let out = r.step_while(|| r.dequeue(1));
    // Today a dequeue doesn't stop a run that has started.
    assert_printed(&out, &["landed #1", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1"]);
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1]"]);
    assert_printed(&r.run(), &["queue empty"]);
}

#[test]
fn pr_dequeued_while_its_tests_fail_is_not_logged_as_ejected() {
    let r = Repo::new("dequeue-fail");
    let one = r.commit("main", &[("BROKEN", Some("x"))]);
    r.enqueue(1, &one);
    let out = r.step_while(|| r.dequeue(1));
    assert_printed(&out, &[FAILED_1, "queue empty"]);
    assert_eq!(r.main_files(), NONE);
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), NONE);
    assert_printed(&r.run(), &["queue empty"]);
}

#[test]
fn pr_dequeued_from_a_failing_batch_is_not_tested_again() {
    let r = Repo::new("dequeue-batch");
    let one = r.commit("main", &[("one.txt", Some("1"))]);
    let two = r.commit("main", &[("BROKEN", Some("x"))]);
    r.enqueue(1, &one);
    r.enqueue(2, &two);
    let out = r.step_while(|| r.dequeue(2));
    let split = "batch failed (tests failed (exit status: 1)); bisecting [1] | [2]";
    assert_printed(&out, &[split, "stopped after 1 step; 1 still queued: #1"]);
    assert_eq!(r.main_files(), NONE);
    assert_eq!(r.queued(), [(1, one)]);
    assert_eq!(r.status()["splits"], json!([[1]]));

    assert_printed(&r.run(), &["landed #1", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1"]);
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1]"]);
    assert_eq!(r.tested(), ["1 2", "1"]);
}

/// PR 1 with `lower`, and PR 2 with `upper` on top of PR 1's head, both queued.
fn stack(name: &str, lower: &[Edit], upper: &[Edit]) -> (Repo, String, String) {
    let r = Repo::new(name);
    let one = r.commit("main", lower);
    let two = r.commit(&one, upper);
    r.enqueue(1, &one);
    r.enqueue(2, &two);
    (r, one, two)
}

#[test]
fn stacked_pr_lands_after_the_pr_below_it() {
    let (r, one, two) = stack(
        "stack-lands",
        &[("one.txt", Some("1"))],
        &[("two.txt", Some("2"))],
    );
    // PR 2 also touches what PR 1 does, so they don't share a batch.
    assert_eq!(r.status()["next_batch"], json!([1]));
    assert_printed(&r.run(), &["landed #1", "landed #2", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=2"]);
    assert!(r.on_main(&one) && r.on_main(&two));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1]", "landed [2]"]);
    assert_eq!(r.tested(), ["1", "2"]);
}

#[test]
fn stacked_pr_that_keeps_the_break_of_an_ejected_pr_is_ejected_too() {
    let (r, ..) = stack(
        "stack-broken",
        &[("one.txt", Some("1")), ("BROKEN", Some("x"))],
        &[("two.txt", Some("2"))],
    );
    assert_printed(&r.run(), &[FAILED_1, FAILED_2, "queue empty"]);
    assert_eq!(r.main_files(), NONE);
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["ejected 1", "ejected 2"]);
    // The empty run is main, tested before #1 is blamed.
    assert_eq!(r.tested(), ["1", "", "2"]);
}

#[test]
fn stacked_pr_that_passes_brings_the_code_of_an_ejected_pr() {
    let (r, one, _) = stack(
        "stack-fixed",
        &[("one.txt", Some("1")), ("BROKEN", Some("x"))],
        &[("two.txt", Some("2")), ("BROKEN", None)],
    );
    assert_printed(&r.run(), &[FAILED_1, "landed #2", "queue empty"]);
    // PR 1's code is on main, but only as PR 2 passed with it (see `log`).
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=2"]);
    assert!(r.on_main(&one));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["ejected 1", "landed [2]"]);
    // The empty run is main, tested before #1 is blamed.
    assert_eq!(r.tested(), ["1", "", "2"]);

    r.enqueue(1, &one);
    assert_printed(&r.run(), &["ejected #1: already on main", "queue empty"]);
}

#[test]
fn stacked_pr_brings_the_code_of_a_pr_dequeued_before_the_run() {
    let (r, one, _) = stack(
        "stack-dequeued",
        &[("one.txt", Some("1"))],
        &[("two.txt", Some("2"))],
    );
    r.dequeue(1);
    assert_printed(&r.run(), &["landed #2", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=2"]);
    assert!(r.on_main(&one));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [2]"]);
    assert_eq!(r.tested(), ["2"]);
}

#[test]
fn stacked_pr_is_tested_itself_when_the_pr_below_is_dequeued_mid_run() {
    let (r, _, two) = stack(
        "stack-dequeued-mid-run",
        &[("one.txt", Some("1")), ("BROKEN", Some("x"))],
        &[("two.txt", Some("2")), ("BROKEN", None)],
    );
    let out = r.step_while(|| r.dequeue(1));
    assert_printed(&out, &[FAILED_1, "stopped after 1 step; 1 still queued: #2"]);
    assert_eq!(r.main_files(), NONE);
    assert_eq!(r.queued(), [(2, two)]);
    assert_eq!(r.log(), NONE);

    assert_printed(&r.run(), &["landed #2", "queue empty"]);
    assert_eq!(r.main_files(), ["one.txt=1", "two.txt=2"]);
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [2]"]);
    // The empty run is main, tested before #1 is blamed.
    assert_eq!(r.tested(), ["1", "", "2"]);
}

#[test]
fn stacked_pair_in_one_batch_lands_as_the_upper_pr_left_it() {
    // PR 2 takes PR 1's change back, so its own diff from main doesn't overlap
    // PR 1's: the only way a stacked pair gets into one batch.
    let (r, one, two) = stack(
        "stack-batch",
        &[("one.txt", Some("1"))],
        &[("one.txt", None), ("two.txt", Some("2"))],
    );
    assert_eq!(r.status()["next_batch"], json!([1, 2]));
    assert_printed(&r.run(), &["landed #1 #2", "queue empty"]);
    assert_eq!(r.main_files(), ["two.txt=2"]);
    assert!(r.on_main(&one) && r.on_main(&two));
    assert_eq!(r.queued(), []);
    assert_eq!(r.log(), ["landed [1,2]"]);
    assert_eq!(r.tested(), ["1 2"]);
}
