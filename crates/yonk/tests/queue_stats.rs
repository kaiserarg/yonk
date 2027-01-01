//! `yonk queue stats` against queues that really ran: the commands get their
//! time from `GIT_COMMITTER_DATE`, so minutes and days pass in no time.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const QUEUE_REF: &str = "refs/yonk/queue";
const DAY: i64 = 86_400;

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

/// Run git in `dir` with `input` on stdin.
fn git_in(dir: &Path, args: &[&str], input: &[u8]) -> String {
    let mut child = hermetic(Command::new("git").arg("-C").arg(dir).args(args))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("git runs");
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_in(dir, args, b"")
}

fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_secs() as i64
}

/// `yonk queue <args>` in `dir`.
fn queue(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(YONK);
    hermetic(cmd.arg("queue").arg("-C").arg(dir).args(args)).env("HOME", dir);
    cmd
}

fn ok(out: Output) -> String {
    assert!(out.status.success(), "yonk failed: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// `yonk queue stats --json <args>`.
fn stats(dir: &Path, args: &[&str]) -> Value {
    let args = [&["stats", "--json"], args].concat();
    let text = ok(queue(dir, &args).output().unwrap());
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["schema"], "yonk/queue-stats");
    assert_eq!(doc["schema_version"], 1);
    doc
}

fn has_note(doc: &Value, part: &str) -> bool {
    let notes = doc["notes"].as_array().unwrap();
    notes.iter().any(|n| n.as_str().unwrap().contains(part))
}

/// How many were sent back, by stage, without the zeros.
fn sent_back(doc: &Value) -> Value {
    let mut stages = doc["sent_back"].as_object().unwrap().clone();
    stages.retain(|_, n| *n != 0);
    Value::Object(stages)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-queue-stats-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A repository with one commit on main and a checked out branch `scratch`.
struct Repo {
    dir: PathBuf,
    /// Minute 0: six days ago.
    start: i64,
}

impl Repo {
    fn new(dir: PathBuf) -> Repo {
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let start = now() - 6 * DAY;
        let repo = Repo { dir, start };
        repo.commit("notes.txt", "one\n");
        git(&repo.dir, &["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn commit(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
        git(&self.dir, &["add", "-A"]);
        git(&self.dir, &["commit", "-q", "-m", file]);
    }

    /// Branch `name` off `from`, with `text` in `file`.
    fn branch(&self, name: &str, from: &str, file: &str, text: &str) {
        git(&self.dir, &["checkout", "-q", "-b", name, from]);
        self.commit(file, text);
        git(&self.dir, &["checkout", "-q", "scratch"]);
    }

    /// `yonk queue <args>` in `dir`, at `minute`.
    fn at(&self, dir: &Path, minute: i64, args: &[&str]) -> Output {
        let date = format!("@{} +0000", self.start + minute * 60);
        let mut cmd = queue(dir, args);
        cmd.env("GIT_COMMITTER_DATE", date).output().unwrap()
    }

    fn enqueue(&self, minute: i64, pr: &str, head: &str) {
        ok(self.at(&self.dir, minute, &["enqueue", "--pr", pr, "--head", head]));
    }

    fn run(&self, minute: i64, args: &[&str]) -> String {
        ok(self.at(&self.dir, minute, &[&["run"], args].concat()))
    }

    /// Run the queue while main fails its own tests.
    fn hold(&self, minute: i64) {
        let out = self.at(&self.dir, minute, &["run", "--test-cmd", "exit 1"]);
        assert_eq!(out.status.code(), Some(3), "{out:?}");
    }

    /// Save `text` as the queue's state at `time`, on top of the one before.
    fn save(&self, time: i64, text: &str) {
        self.save_as(time, "run", text);
    }

    /// [`Repo::save`] with the message of the commit.
    fn save_as(&self, time: i64, message: &str, text: &str) {
        let blob = git_in(
            &self.dir,
            &["hash-object", "-w", "--stdin"],
            text.as_bytes(),
        );
        let tree = format!("100644 blob {blob}\tqueue.json\n");
        let tree = git_in(&self.dir, &["mktree"], tree.as_bytes());
        let old = git(
            &self.dir,
            &["for-each-ref", "--format=%(objectname)", QUEUE_REF],
        );
        let mut cmd = Command::new("git");
        hermetic(cmd.arg("-C").arg(&self.dir))
            .env("GIT_COMMITTER_DATE", format!("@{time} +0000"))
            .args(["commit-tree", "-m", message, &tree]);
        if !old.is_empty() {
            cmd.args(["-p", &old]);
        }
        let id = ok(cmd.output().unwrap());
        git(&self.dir, &["update-ref", QUEUE_REF, id.trim()]);
    }
}

fn state(entries: &[u64], log: &[Value]) -> String {
    let entry = |pr| json!({"pr": pr, "head": "abc", "touches": []});
    let entries: Vec<Value> = entries.iter().map(entry).collect();
    json!({"version": 1, "entries": entries, "splits": [], "log": log}).to_string()
}

fn landed(pr: u64) -> Value {
    json!({"event": "landed", "prs": [pr], "commit": format!("c{pr}"), "base": format!("b{pr}")})
}

#[test]
fn every_number_of_a_busy_queue() {
    let base = scratch("busy");
    let dev = Repo::new(base.join("dev"));
    let (remote, runner) = (base.join("remote.git"), base.join("runner"));
    let (dev_s, remote_s) = (dev.dir.to_str().unwrap(), remote.to_str().unwrap());
    git(&base, &["clone", "-q", "--bare", dev_s, remote_s]);
    git(&base, &["clone", "-q", remote_s, runner.to_str().unwrap()]);
    git(&dev.dir, &["remote", "add", "origin", remote_s]);

    let enqueue = |minute, pr: &str, file: &str, text: &str| {
        let branch = format!("pr{pr}-{minute}");
        dev.branch(&branch, "main", file, text);
        let spec = format!("+{branch}:refs/pull/{pr}/head");
        git(&dev.dir, &["push", "-q", "origin", &spec]);
        let args = ["--remote", "origin", "enqueue", "--pr", pr, "--head"];
        ok(dev.at(&dev.dir, minute, &[&args[..], &[&branch]].concat()));
    };
    let run = |minute, test: &str| {
        let args = ["--remote", "origin", "run", "--test-cmd", test];
        dev.at(&runner, minute, &args)
    };
    let expect = |out: Output, part: &str| {
        let out = ok(out);
        assert!(out.contains(part), "{out}");
    };

    enqueue(0, "1", "notes.txt", "one\ntwo\n");
    expect(run(10, "true"), "landed #1 as");
    enqueue(20, "2", "two.txt", "2\n");
    enqueue(25, "3", "three.txt", "3\n");
    expect(run(35, "true"), "landed #2 #3 as");
    enqueue(40, "4", "four.txt", "bad\n");
    expect(
        run(50, "! grep -q bad four.txt"),
        "ejected #4: tests failed",
    );
    enqueue(60, "5", "notes.txt", "one\nfive\n");
    expect(run(70, "true"), "ejected #5: PR #5 conflicts with main");
    enqueue(80, "6", "six.txt", "6\n");
    let mark = base.join("ran-once");
    let flaky = format!(
        "test -e '{0}' || {{ touch '{0}'; exit 1; }}",
        mark.display()
    );
    expect(run(90, &flaky), "flaky");
    enqueue(100, "4", "four.txt", "good\n");
    expect(run(120, "! grep -q bad four.txt"), "landed #4 as");
    enqueue(130, "7", "seven.txt", "7\n");
    let held = run(140, "exit 1");
    assert_eq!(held.status.code(), Some(3), "{held:?}");
    expect(run(170, "true"), "landed #7 as");

    // From a clone that has never seen the queue.
    let fresh = base.join("fresh");
    git(&base, &["clone", "-q", remote_s, fresh.to_str().unwrap()]);
    let mut got = stats(&fresh, &["--remote", "origin"]);
    let to = got["to"].as_i64().unwrap();
    assert!((now() - to).abs() < 60, "{got}");
    assert_eq!(got["from"], to - 7 * DAY);
    assert!(has_note(&got, "history starts"), "{got}");
    assert_eq!(got["notes"].as_array().unwrap().len(), 1, "{got}");
    for key in ["from", "to", "notes"] {
        got.as_object_mut().unwrap().remove(key);
    }
    let want = json!({
        "schema": "yonk/queue-stats", "schema_version": 1, "since": "7d",
        "history": {"covers_period": false, "starts": dev.start, "shallow": false},
        "landed": {"pull_requests": 6, "batches": 5, "after_retry": 1},
        "sent_back": {
            "total": 2, "conflict": 1, "check": 0, "quick": 0, "tests": 1,
            "ci_files": 0,
            "other": 0, "unknown": 0, "policy": 0,
        },
        "could_not_test": 0,
        "main_held": {"seconds": 1800, "at_least": false},
        "queued_to_landed": {"median_seconds": 750, "longest_seconds": 2400, "unknown": 0},
    });
    // The flaky run printed no test names.
    let flaky = got.as_object_mut().unwrap().remove("flaky").unwrap();
    assert_eq!(flaky["failures"], 1, "{flaky}");
    assert_eq!(flaky["names_unknown"], 1, "{flaky}");
    assert_eq!(flaky["tests"], json!([]), "{flaky}");
    assert_eq!(flaky["first_runs"]["unknown"], 0, "{flaky}");
    assert_eq!(got, want);

    let text = ok(queue(&fresh, &["--remote", "origin", "stats"])
        .output()
        .unwrap());
    let (table, notes) = text.split_once("note: ").unwrap();
    let want = "\
merge queue, last 7d
  pull requests landed       6 in 5 batches
    only after a retry       1
  sent back                  2
    merge conflict           1
    yonk check               0
    quick check              0
    tests                    1
  main held as broken        30m
  queued to landed, median   12m 30s
  queued to landed, longest  40m
flaky tests: 1 failure passed on a retry; test time of the first runs: 0s
    1x  test names unknown
";
    assert_eq!(table, want);
    assert!(notes.starts_with("the queue's history starts "), "{text}");
    assert!(!text.contains("would have"), "{text}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn pull_requests_sent_back_count_by_stage_and_each_time() {
    let r = Repo::new(scratch("stages"));
    // The quick check, twice for the same pull request.
    r.branch("quick", "main", "quick.txt", "q\n");
    let quick = ["--quick-cmd", "! test -e quick.txt", "--test-cmd", "true"];
    for minute in [0, 10] {
        r.enqueue(minute, "1", "quick");
        let out = r.run(minute + 5, &quick);
        assert!(out.contains("ejected #1: quick check failed"), "{out}");
    }
    // `yonk check`: main renames a function that the pull request calls.
    let lib = "def load(path):\n    return path\n";
    r.branch("lib", "main", "lib.py", lib);
    git(&r.dir, &["update-ref", "refs/heads/main", "lib"]);
    let call = "from lib import load\n\n\ndef go():\n    return load(1)\n";
    r.branch("caller", "main", "app.py", call);
    let renamed = lib.replace("load", "fetch");
    r.branch("renamed", "main", "lib.py", &renamed);
    git(&r.dir, &["update-ref", "refs/heads/main", "renamed"]);
    r.enqueue(20, "2", "caller");
    let out = r.run(25, &["--strict-check", "--test-cmd", "true"]);
    assert!(out.contains("ejected #2: yonk check: "), "{out}");
    // Nothing to land.
    r.enqueue(30, "3", "main");
    let out = r.run(35, &["--test-cmd", "true"]);
    assert!(out.contains("ejected #3: already on main"), "{out}");
    // Tests that hang.
    r.branch("slow", "main", "slow.txt", "s\n");
    r.enqueue(40, "4", "slow");
    let slow = "! test -e slow.txt || sleep 30";
    let args = ["--retries", "0", "--test-timeout", "1", "--test-cmd", slow];
    let out = r.run(45, &args);
    assert!(out.contains("ejected #4: tests timed out"), "{out}");

    let got = stats(&r.dir, &[]);
    let want = json!({"total": 5, "quick": 2, "check": 1, "other": 1, "tests": 1});
    assert_eq!(sent_back(&got), want);
    // Nothing landed, so there is no time and no retry to speak of.
    let want = json!({"pull_requests": 0, "batches": 0, "after_retry": null});
    assert_eq!(got["landed"], want);
    let want = json!({"median_seconds": null, "longest_seconds": null, "unknown": 0});
    assert_eq!(got["queued_to_landed"], want);
    let text = ok(queue(&r.dir, &["stats"]).output().unwrap());
    for row in [
        "\n  pull requests landed       0\n    only after a retry       n/a\n",
        "\n    could not be tried       1\n",
        "\n  queued to landed, median   n/a\n  queued to landed, longest  n/a\n",
    ] {
        assert!(text.contains(row), "{text}");
    }
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_cause_that_is_not_stored_is_said_to_be_unknown() {
    let r = Repo::new(scratch("cause"));
    let ejected = json!({"event": "ejected", "pr": 1, "reason": "the bot said no"});
    r.save(r.start, &state(&[1], &[]));
    r.save(r.start + 60, &state(&[], &[ejected]));
    let got = stats(&r.dir, &[]);
    assert_eq!(sent_back(&got), json!({"total": 1, "unknown": 1}));
    assert!(
        has_note(&got, "why the queue sent back 1 pull request"),
        "{got}"
    );
    let text = ok(queue(&r.dir, &["stats"]).output().unwrap());
    assert!(
        text.contains("\n    cause not stored         1\n"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_hold_that_ends_outside_the_queue_is_at_least_that_long() {
    let r = Repo::new(scratch("outside"));
    r.branch("pr1", "main", "one.txt", "1\n");
    r.enqueue(0, "1", "pr1");
    r.hold(10);
    r.hold(25);
    // Someone repairs main by a direct push.
    r.branch("repair", "main", "repair.txt", "r\n");
    git(&r.dir, &["update-ref", "refs/heads/main", "repair"]);
    let want = json!({"seconds": 900, "at_least": true});
    assert_eq!(stats(&r.dir, &[])["main_held"], want, "before a landing");
    r.run(60, &["--test-cmd", "true"]);
    let got = stats(&r.dir, &[]);
    assert_eq!(got["main_held"], want);
    assert!(has_note(&got, "main moved outside the queue"), "{got}");
    let text = ok(queue(&r.dir, &["stats"]).output().unwrap());
    let row = "\n  main held as broken        at least 15m\n";
    assert!(text.contains(row), "{text}");
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_hold_and_a_queue_time_can_begin_before_the_period() {
    let r = Repo::new(scratch("before"));
    let day = 24 * 60;
    r.branch("pr1", "main", "one.txt", "1\n");
    r.enqueue(0, "1", "pr1");
    r.hold(10);
    // Something in between, so that the hold isn't in the save just before.
    r.branch("pr2", "main", "two.txt", "2\n");
    r.enqueue(20, "2", "pr2");
    ok(r.at(&r.dir, 30, &["dequeue", "--pr", "2"]));
    let secs = |doc: &Value| doc["main_held"]["seconds"].as_i64().unwrap();
    let near = |got: i64, want: i64| assert!((got - want).abs() < 60, "{got}, not {want}");

    // Still held: from the start of the period until now.
    let got = stats(&r.dir, &["--since", "5d"]);
    near(secs(&got), 5 * DAY);
    assert_eq!(got["main_held"]["at_least"], false);
    // Repaired three days ago.
    r.run(3 * day, &["--test-cmd", "true"]);
    let got = stats(&r.dir, &["--since", "5d"]);
    near(secs(&got), 2 * DAY);
    assert_eq!(got["main_held"]["at_least"], false);
    assert_eq!(got["queued_to_landed"]["longest_seconds"], 3 * DAY);
    let want = json!({"covers_period": true, "starts": null, "shallow": false});
    assert_eq!(got["history"], want);
    assert_eq!(got["notes"], json!([]));
    // And before this period.
    let got = stats(&r.dir, &["--since", "1d"]);
    let want = json!({"seconds": 0, "at_least": false});
    assert_eq!(got["main_held"], want);
    assert_eq!(got["landed"]["pull_requests"], 0);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn an_empty_queue_and_no_queue() {
    let r = Repo::new(scratch("empty"));
    let zero = |doc: &Value| {
        assert_eq!(doc["landed"]["pull_requests"], 0, "{doc}");
        assert_eq!(doc["landed"]["after_retry"], Value::Null, "{doc}");
        assert_eq!(sent_back(doc), json!({}));
        assert_eq!(doc["main_held"]["seconds"], 0, "{doc}");
    };
    let got = stats(&r.dir, &[]);
    zero(&got);
    assert_eq!(got["history"], Value::Null);
    assert!(has_note(&got, "has no merge queue"), "{got}");
    let text = ok(queue(&r.dir, &["stats"]).output().unwrap());
    assert!(
        text.contains("note: this repository has no merge queue"),
        "{text}"
    );

    r.branch("pr1", "main", "one.txt", "1\n");
    r.enqueue(0, "1", "pr1");
    ok(r.at(&r.dir, 10, &["dequeue", "--pr", "1"]));
    let got = stats(&r.dir, &[]);
    zero(&got);
    assert_eq!(got["history"]["starts"], r.start);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_shallow_history_says_what_it_does_not_know() {
    let r = Repo::new(scratch("shallow"));
    for (n, minute) in [("1", 0), ("2", 20)] {
        r.branch(n, "main", n, "x\n");
        r.enqueue(minute, n, n);
        r.run(minute + 10, &["--test-cmd", "true"]);
    }
    let clone = r.dir.join("clone");
    std::fs::create_dir(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "main"]);
    let url = format!("file://{}", r.dir.display());
    let spec = format!("{QUEUE_REF}:{QUEUE_REF}");
    git(&clone, &["fetch", "-q", "--depth", "2", &url, &spec]);

    // The two saves left are #2 being queued, on top of an unknown state, and
    // its landing.
    let got = stats(&clone, &[]);
    assert_eq!(got["landed"]["pull_requests"], 1);
    let want = json!({"median_seconds": null, "longest_seconds": null, "unknown": 1});
    assert_eq!(got["queued_to_landed"], want);
    let starts = r.start + 20 * 60;
    let want = json!({"covers_period": false, "starts": starts, "shallow": true});
    assert_eq!(got["history"], want);
    for note in [
        "--unshallow",
        "history starts",
        "joined the queue isn't stored",
    ] {
        assert!(has_note(&got, note), "{note}: {got}");
    }
    // The whole history knows both.
    let got = stats(&r.dir, &[]);
    let want = json!({"median_seconds": 600, "longest_seconds": 600, "unknown": 0});
    assert_eq!(got["queued_to_landed"], want);
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// A test command whose first run fails and names `tests`; later runs pass.
fn flaky_once(mark: &Path, tests: &[&str]) -> String {
    let named: String = tests
        .iter()
        .map(|t| format!("echo '--- FAIL: {t} (0.00s)'; "))
        .collect();
    let mark = mark.display();
    format!("test -e '{mark}' || {{ touch '{mark}'; {named}exit 1; }}")
}

#[test]
fn flaky_tests_are_named_with_how_often_and_for_which_pull_requests() {
    let r = Repo::new(scratch("flaky"));
    let day = 24 * 60;
    let land = |minute: i64, pr: &str, tests: &[&str]| {
        r.branch(&format!("pr{pr}"), "main", &format!("{pr}.txt"), "x\n");
        r.enqueue(minute, pr, &format!("pr{pr}"));
        let cmd = flaky_once(&r.dir.join(format!(".git/ran-{pr}")), tests);
        let out = r.run(minute + 5, &["--test-cmd", &cmd]);
        assert!(out.contains("(flaky: "), "{out}");
    };
    // Six days ago, so a period of five days leaves it out.
    land(0, "1", &["TestOld"]);
    land(2 * day, "2", &["TestLogin"]);
    land(3 * day, "3", &["TestLogin", "TestSave"]);
    // No test name in what it printed.
    land(4 * day, "4", &[]);
    // Failed twice: it is sent back, and no test of it is flaky.
    r.branch("pr5", "main", "bad.txt", "x\n");
    r.enqueue(5 * day, "5", "pr5");
    let out = r.run(
        5 * day + 5,
        &[
            "--test-cmd",
            "! test -e bad.txt || { echo '--- FAIL: TestBroken (0.00s)'; exit 1; }",
        ],
    );
    assert!(out.contains("ejected #5"), "{out}");

    let got = stats(&r.dir, &["--since", "5d"]);
    let flaky = &got["flaky"];
    assert_eq!(flaky["failures"], 3, "{got}");
    assert_eq!(flaky["names_unknown"], 1, "{got}");
    assert_eq!(flaky["tests_omitted"], 0, "{got}");
    assert_eq!(flaky["first_runs"]["unknown"], 0, "{got}");
    assert!(flaky["first_runs"]["seconds"].is_u64(), "{got}");
    let last = |day_: i64| r.start + (day_ * day + 5) * 60;
    assert_eq!(
        flaky["tests"],
        json!([
            {"name": "TestLogin", "failures": 2, "pull_requests": [2, 3], "last": last(3)},
            {"name": "TestSave", "failures": 1, "pull_requests": [3], "last": last(3)},
        ]),
    );
    let text = ok(queue(&r.dir, &["stats", "--since", "5d"]).output().unwrap());
    for part in [
        "flaky tests: 3 failures passed on a retry",
        "\n    2x  TestLogin  (#2, #3; last 2d",
        "\n    1x  test names unknown\n",
    ] {
        assert!(text.contains(part), "{part:?}: {text}");
    }
    assert!(
        !text.contains("TestOld") && !text.contains("TestBroken"),
        "{text}"
    );
    // All of it in a longer period.
    assert_eq!(stats(&r.dir, &["--since", "7d"])["flaky"]["failures"], 4);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_flaky_landing_saved_without_names_or_time_is_unknown() {
    let r = Repo::new(scratch("flaky-old"));
    r.save(r.start, &state(&[9], &[]));
    r.save_as(
        r.start + 60,
        "run\n\nYonk-Flaky: c9 tests failed (exit status: 1)",
        &state(&[], &[landed(9)]),
    );
    let got = stats(&r.dir, &[]);
    assert_eq!(
        got["flaky"],
        json!({"failures": 1, "tests": [], "names_unknown": 1, "tests_omitted": 0,
               "first_runs": {"seconds": null, "unknown": 1}}),
    );
    let text = ok(queue(&r.dir, &["stats"]).output().unwrap());
    assert!(
        text.contains("test time of the first runs: unknown\n"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&r.dir);
}

fn landed_by(pr: u64, version: &str) -> Value {
    let mut event = landed(pr);
    event["yonk_version"] = json!(version);
    event
}

#[test]
fn the_versions_of_a_period_show_when_there_are_several() {
    let r = Repo::new(scratch("versions"));
    let built_by = |args: &[&str]| {
        let text = ok(queue(&r.dir, &[&["stats"], args].concat())
            .output()
            .unwrap());
        let line = text.lines().find_map(|l| l.strip_prefix("built by yonk: "));
        (stats(&r.dir, args)["versions"].clone(), line.map(str::to_string))
    };
    // Before the period, so it must not show.
    let mut log = vec![landed_by(1, "0.0.1")];
    r.save(now() - 30 * DAY, &state(&[], &[]));
    r.save(now() - 20 * DAY, &state(&[], &log));
    for (minute, pr) in [(0, 2), (1, 3)] {
        log.push(landed_by(pr, "0.0.2"));
        r.save(r.start + minute * 60, &state(&[], &log));
    }
    assert_eq!(built_by(&[]), (Value::Null, None), "one version");

    // An older yonk lands, and drops the versions of what landed before.
    log = vec![landed(1), landed(2), landed(3), landed(4)];
    r.save(r.start + 120, &state(&[], &log));
    log.push(landed_by(5, "0.0.3\u{1b}"));
    r.save(r.start + 180, &state(&[], &log));
    let (json, text) = built_by(&[]);
    let want = json!([
        {"version": "0.0.3\u{1b}", "batches": 1},
        {"version": null, "batches": 1},
        {"version": "0.0.2", "batches": 2},
    ]);
    assert_eq!(json, want);
    let want = "0.0.3? (1 batch), not stored (1 batch), 0.0.2 (2 batches)";
    assert_eq!(text.as_deref(), Some(want));
    let got = stats(&r.dir, &[]);
    assert_eq!(got["landed"]["batches"], 4, "{got}");
    assert!(!has_note(&got, "can't be compared"), "{got}");

    let (json, _) = built_by(&["--since", "30d"]);
    assert_eq!(json[3], json!({"version": "0.0.1", "batches": 1}), "{json}");
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_bad_period_is_an_error() {
    let r = Repo::new(scratch("since"));
    for bad in ["", "7", "0d", "7x", "é", "-1d", "99999999999999999999w"] {
        let since = format!("--since={bad}");
        let out = queue(&r.dir, &["stats", &since]).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {err}");
        assert!(err.contains("such as 90m, 12h or 7d"), "{bad:?}: {err}");
        assert!(!err.contains("panicked"), "{bad:?}: {err}");
    }
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_short_period_does_not_read_the_whole_history() {
    let r = Repo::new(scratch("short"));
    let now = now();
    r.save(now - 100 * DAY, "not a queue state");
    r.save(now - 50 * DAY, &state(&[], &[]));
    r.save(now - 2 * DAY, &state(&[1], &[]));
    r.save(now - DAY, &state(&[], &[landed(1)]));
    let got = stats(&r.dir, &["--since", "7d"]);
    assert_eq!(got["landed"]["pull_requests"], 1);
    assert_eq!(got["queued_to_landed"]["median_seconds"], DAY);
    assert_eq!(got["history"]["covers_period"], true);

    let out = queue(&r.dir, &["stats", "--since", "20w"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("reading the queue state saved in"), "{err}");
    let _ = std::fs::remove_dir_all(&r.dir);
}

/// A queue that saves once a minute, from three days ago: every save lands one
/// pull request, with `message(pr)`, and keeps the next one queued.
fn landing_every_minute(name: &str, saves: u64, message: impl Fn(u64) -> String) -> Repo {
    let r = Repo::new(scratch(name));
    let start = now() - 3 * DAY;
    let mut import = String::new();
    for i in 0..saves {
        let log: Vec<Value> = (i.saturating_sub(99).max(1)..=i).map(landed).collect();
        let (text, message) = (state(&[i + 1], &log), message(i));
        let time = start + 60 * i as i64;
        write!(
            import,
            "commit {QUEUE_REF}\ncommitter t <t@example.com> {time} +0000\n\
             data {}\n{message}\nM 100644 inline queue.json\ndata {}\n{text}\n",
            message.len(),
            text.len()
        )
        .unwrap();
    }
    git_in(&r.dir, &["fast-import", "--quiet"], import.as_bytes());
    r
}

#[test]
fn every_retry_counts_however_many_there_are() {
    // The queue's own reader returns the latest 100 only.
    let r = landing_every_minute("retries", 260, |pr| match pr {
        0 => "run".into(),
        _ => format!("run\n\nYonk-Flaky: c{pr} tests failed"),
    });
    let got = stats(&r.dir, &[]);
    let want = json!({"pull_requests": 259, "batches": 259, "after_retry": 259});
    assert_eq!(got["landed"], want);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[test]
fn a_pull_request_counts_once_but_a_reused_ci_id_each_time() {
    // `yonk ci` numbers its changes from here, and may use a number again.
    for (pr, prs, waits) in [(7, 1, [60, 60]), (1_000_000_001, 2, [90, 120])] {
        let r = Repo::new(scratch(&format!("again-{pr}")));
        let landing = |n| json!({"event": "landed", "prs": [pr], "commit": n, "base": "b"});
        let (first, second) = (landing("c1"), landing("c2"));
        let log = [first.clone(), second];
        for (at, text) in [
            (0, state(&[pr], &[])),
            (60, state(&[], std::slice::from_ref(&first))),
            (100, state(&[pr], std::slice::from_ref(&first))),
            (220, state(&[], &log)),
        ] {
            r.save(r.start + at, &text);
        }
        let got = stats(&r.dir, &[]);
        let want = json!({"pull_requests": prs, "batches": 2, "after_retry": 0});
        assert_eq!(got["landed"], want);
        let [median, longest] = waits;
        let want = json!({"median_seconds": median, "longest_seconds": longest, "unknown": 0});
        assert_eq!(got["queued_to_landed"], want, "{pr}");
        let _ = std::fs::remove_dir_all(&r.dir);
    }
}

#[test]
fn two_thousand_saves_are_read_in_five_seconds() {
    const SAVES: u64 = 2000;
    let r = landing_every_minute("speed", SAVES, |_| "run".into());
    // The best of three: other tests may keep the machine busy.
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let began = Instant::now();
        let got = stats(&r.dir, &[]);
        best = best.min(began.elapsed());
        let want = json!({"pull_requests": SAVES - 1, "batches": SAVES - 1, "after_retry": 0});
        assert_eq!(got["landed"], want);
        let want = json!({"median_seconds": 60, "longest_seconds": 60, "unknown": 0});
        assert_eq!(got["queued_to_landed"], want);
        if best < Duration::from_secs(5) {
            break;
        }
    }
    eprintln!("{SAVES} saves in {best:?}");
    assert!(best < Duration::from_secs(5), "{best:?}");
    let _ = std::fs::remove_dir_all(&r.dir);
}
