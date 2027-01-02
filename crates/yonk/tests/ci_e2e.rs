//! `yonk ci run` from claim to merged main, through the merge queue (bead
//! yonk-mub.1.3). `pytest` is a stand-in script. No network, no Docker.

#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const CALC: &str = "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n";
const GOOD: &str = "def add(a, b):\n    return b + a\n\n\ndef sub(a, b):\n    return a - b\n";
const TEST_CALC: &str = "from calc import add\n\n\ndef test_add():\n    assert add(1, 2) == 3\n";

/// A pipeline of the given step tables.
fn pipeline(steps: &[&str]) -> String {
    let mut s = String::from("main = \"main\"\n");
    for step in steps {
        s.push_str("[[step]]\n");
        s.push_str(step);
        s.push('\n');
    }
    s
}

const CLAIM: &str = "kind = \"claim\"";
const CHECK: &str = "kind = \"check\"";
const VERIFY: &str = "kind = \"verify\"";
const QUEUE: &str = "kind = \"queue\"";
const FAIL: &str = "kind = \"run\"\nname = \"lint\"\ncommand = \"false\"";

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    /// `repo/` with `calc.py`, its test and `.yonk/ci.toml` on `main`, and a
    /// `pytest` that runs `pytest_body` after printing to stdout.
    fn new(config: &str) -> Self {
        let f = Fixture {
            dir: TempDir::new("ci-e2e"),
        };
        for d in ["repo", "bin", "home"] {
            fs::create_dir_all(f.path().join(d)).unwrap();
        }
        f.pytest("true");
        f.git(&["init", "-q", "-b", "main"]);
        f.write("calc.py", CALC);
        f.write("tests/test_calc.py", TEST_CALC);
        f.write(".yonk/ci.toml", config);
        f.commit("init");
        f
    }

    fn pytest(&self, body: &str) {
        self.script("pytest", &format!("echo 'pytest noise on stdout'\n{body}"));
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
    fn repo(&self) -> PathBuf {
        self.path().join("repo")
    }

    fn script(&self, name: &str, body: &str) {
        let p = self.path().join("bin").join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn cmd(&self, program: &str) -> Command {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(self.path().join("bin")).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let mut c = Command::new(program);
        c.current_dir(self.repo())
            .env("PATH", path)
            .env("HOME", self.path().join("home"))
            .env("YONK_AGENT", "a1")
            .env_remove("YONK_AGENT_ID")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.repo().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Check out a new `feature` branch and commit `files` on it.
    fn feature(&self, files: &[(&str, &str)]) {
        self.git(&["checkout", "-q", "-b", "feature"]);
        for (rel, text) in files {
            self.write(rel, text);
        }
        self.commit("feature");
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    /// `yonk ci run --json`: the exit code and the report.
    fn run(&self, extra: &[&str]) -> (i32, Value) {
        let out = self.yonk(&[&["ci", "run", "--json"], extra].concat());
        let report = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {}", text(&out)));
        (out.status.code().unwrap(), report)
    }

    fn claims(&self) -> Vec<(String, String)> {
        let out = self.yonk(&["who", "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        doc["claims"]
            .as_array()
            .unwrap_or_else(|| panic!("{doc}"))
            .iter()
            .map(|c| {
                (
                    c["agent"].as_str().unwrap().to_string(),
                    c["symbol"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    fn rev(&self, rev: &str) -> String {
        self.git(&["rev-parse", rev]).trim().to_string()
    }

    /// Commit `files` on `main` after `feature` forked, ending on `feature`.
    fn advance_main(&self, files: &[(&str, &str)]) {
        self.git(&["checkout", "-q", "main"]);
        for (rel, text) in files {
            self.write(rel, text);
        }
        self.commit("main moves");
        self.git(&["checkout", "-q", "feature"]);
    }

    fn is_on_main(&self, commit: &str) -> bool {
        self.cmd("git")
            .args(["merge-base", "--is-ancestor", commit, "main"])
            .status()
            .unwrap()
            .success()
    }

    /// The ids in the queue ref.
    fn queued(&self) -> Vec<u64> {
        let out = self.yonk(&["queue", "status", "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        doc["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["pr"].as_u64().unwrap())
            .collect()
    }

    /// Nothing of a finished run is left behind.
    fn assert_clean(&self) {
        assert_eq!(self.queued(), Vec::<u64>::new());
        assert!(self.claims().is_empty());
        let list = self.git(&["worktree", "list"]);
        assert_eq!(list.lines().count(), 1, "{list}");
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn statuses(report: &Value) -> Vec<&str> {
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["status"].as_str().unwrap())
        .collect()
}

fn detail(report: &Value, step: usize) -> &str {
    report["steps"][step]["detail"].as_str().unwrap_or_default()
}

#[test]
fn claim_to_merged_main() {
    let dir = TempDir::new("ci-e2e-claims");
    let saved = dir.path().join("who.json");
    let record = format!(
        "kind = \"run\"\ncommand = \"'{}' who --json > '{}'\"",
        env!("CARGO_BIN_EXE_yonk"),
        saved.display()
    );
    let f = Fixture::new(&pipeline(&[CLAIM, CHECK, VERIFY, &record, QUEUE]));
    f.feature(&[("calc.py", GOOD)]);
    f.advance_main(&[("other.py", "X = 1\n")]);
    let head = f.rev("feature");
    let before = f.rev("main");

    // `run` checks that stdout is one JSON document.
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(statuses(&report), ["passed"; 5], "{report}");

    let who: Value = serde_json::from_str(&fs::read_to_string(&saved).unwrap()).unwrap();
    let claimed: Vec<&str> = who["claims"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["symbol"].as_str())
        .collect();
    assert_eq!(claimed, ["add"], "{who}");

    assert_ne!(f.rev("main"), before);
    assert_eq!(f.git(&["show", "main:calc.py"]), GOOD);
    assert_eq!(f.git(&["show", "main:other.py"]), "X = 1\n");
    assert!(f.is_on_main(&head));
    f.assert_clean();
}

#[test]
fn a_failed_required_step_enqueues_nothing() {
    let f = Fixture::new(&pipeline(&[CLAIM, FAIL, QUEUE]));
    f.feature(&[("calc.py", GOOD)]);
    let before = f.rev("main");

    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(
        statuses(&report),
        ["passed", "failed", "not-run"],
        "{report}"
    );
    assert_eq!(f.git(&["for-each-ref", "refs/yonk/queue"]), "");
    assert_eq!(f.rev("main"), before);
    assert!(f.claims().is_empty());
}

#[test]
fn a_conflict_is_rejected() {
    // No check step, so the queue is what finds the conflict.
    let f = Fixture::new(&pipeline(&[CLAIM, QUEUE]));
    f.feature(&[("calc.py", GOOD)]);
    f.advance_main(&[("calc.py", &CALC.replace("a + b", "a + b + 0"))]);
    let before = f.rev("main");

    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["passed", "failed"], "{report}");
    assert!(detail(&report, 1).contains("conflicts"), "{report}");
    assert_eq!(f.rev("main"), before);
    f.assert_clean();
}

#[test]
fn failing_tests_on_the_merged_result_are_rejected() {
    let f = Fixture::new(&pipeline(&[CLAIM, CHECK, VERIFY, QUEUE]));
    // Fails only when the change and main's new file are together.
    f.pytest("! { grep -q 'b + a' calc.py && test -f limits.py; }");
    f.feature(&[("calc.py", GOOD)]);
    f.advance_main(&[("limits.py", "LIMIT = 1\n")]);
    let before = f.rev("main");

    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(
        statuses(&report),
        ["passed", "passed", "passed", "failed"],
        "{report}"
    );
    assert!(detail(&report, 3).contains("tests failed"), "{report}");
    assert_eq!(f.rev("main"), before);
    f.assert_clean();
}

#[test]
fn a_real_pr_in_the_queue_is_kept() {
    let f = Fixture::new(&pipeline(&[QUEUE]));
    f.git(&["checkout", "-q", "-b", "pr"]);
    f.write("other.py", "X = 1\n");
    f.commit("pr");
    let pr = f.rev("pr");
    f.git(&["checkout", "-q", "main"]);
    f.feature(&[("calc.py", GOOD)]);
    let head = f.rev("feature");
    let out = f.yonk(&["queue", "enqueue", "--pr", "1", "--head", "pr"]);
    assert!(out.status.success(), "{}", text(&out));

    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert!(f.is_on_main(&pr), "{report}");
    assert!(f.is_on_main(&head), "{report}");
    f.assert_clean();
}

const POLICY: &str = r#"{ "rules": [
  { "name": "no-agent-payments", "effect": "deny", "actors": ["agent"], "paths": ["payments/"] },
  { "name": "auth-review", "effect": "review", "paths": ["auth/"] }
] }"#;

/// A pipeline of the queue step alone, with [`POLICY`] on `main`, and `feature`
/// checked out with `files`.
fn under_policy(files: &[(&str, &str)]) -> Fixture {
    let f = Fixture::new(&pipeline(&[QUEUE]));
    f.write(".yonk/policy.json", POLICY);
    f.commit("policy");
    f.feature(files);
    f
}

/// Queue a branch off `main` that adds `path` as #`pr`; its head.
fn queue_pr(f: &Fixture, pr: u64, path: &str, extra: &[&str]) -> String {
    let name = format!("pr{pr}");
    f.git(&["checkout", "-q", "-b", &name, "main"]);
    f.write(path, "X = 1\n");
    f.commit(&name);
    f.git(&["checkout", "-q", "feature"]);
    let args = ["queue", "enqueue", "--pr", &pr.to_string(), "--head", &name];
    let out = f.yonk(&[&args[..], extra].concat());
    assert!(out.status.success(), "{}", text(&out));
    f.rev(&name)
}

#[test]
fn a_pr_queued_earlier_that_the_policy_denies_does_not_land() {
    let f = under_policy(&[("calc.py", GOOD)]);
    let denied = queue_pr(&f, 1, "payments/agent.py", &[]);
    let allowed = queue_pr(&f, 2, "other.py", &[]);
    let person = queue_pr(&f, 3, "payments/person.py", &["--actor", "human"]);
    let unread = queue_pr(&f, 4, "auth/login.py", &["--actor", "human"]);

    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert!(!f.is_on_main(&denied), "{report}");
    assert!(!f.is_on_main(&unread), "{report}");
    for landed in [&allowed, &person, &f.rev("feature")] {
        assert!(f.is_on_main(landed), "{report}");
    }
    for (pr, rule) in [("1", "no-agent-payments"), ("4", "auth-review")] {
        let status = text(&f.yonk(&["queue", "status", "--pr", pr]));
        assert!(status.contains("policy: "), "{status}");
        assert!(status.contains(rule), "{status}");
    }
    f.assert_clean();
}

#[test]
fn the_queue_step_judges_its_own_change_by_its_actor() {
    // (path, --actor, the rule that keeps it out)
    let cases = [
        ("payments/a.py", "agent", Some("no-agent-payments")),
        ("payments/a.py", "human", None),
        ("auth/a.py", "human", Some("auth-review")),
    ];
    for (path, actor, rule) in cases {
        let f = under_policy(&[(path, "X = 1\n")]);
        let (code, report) = f.run(&["--actor", actor]);
        assert_eq!(code, i32::from(rule.is_some()), "{path} {actor}: {report}");
        assert_eq!(f.is_on_main(&f.rev("feature")), rule.is_none(), "{report}");
        if let Some(rule) = rule {
            assert!(detail(&report, 0).contains(rule), "{report}");
        }
        f.assert_clean();
    }
}

#[test]
fn a_policy_that_cannot_be_read_lands_nothing_and_ejects_nobody() {
    let f = under_policy(&[("calc.py", GOOD)]);
    f.advance_main(&[(".yonk/policy.json", "{")]);
    queue_pr(&f, 1, "other.py", &[]);
    let before = f.rev("main");

    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert!(detail(&report, 0).contains("invalid policy"), "{report}");
    assert_eq!(f.rev("main"), before);
    assert_eq!(f.queued(), [1]);
}

#[test]
fn lands_on_the_remote() {
    let f = Fixture::new(&format!("remote = \"origin\"\n{}", pipeline(&[QUEUE])));
    let bare = f.path().join("origin.git").display().to_string();
    f.git(&["init", "-q", "--bare", "-b", "main", &bare]);
    f.git(&["remote", "add", "origin", &bare]);
    f.git(&["push", "-q", "origin", "main"]);
    f.feature(&[("calc.py", GOOD)]);
    let head = f.rev("feature");

    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    f.git(&[
        "--git-dir",
        &bare,
        "merge-base",
        "--is-ancestor",
        &head,
        "main",
    ]);
}

#[test]
fn a_change_cannot_drop_a_gate_to_land_on_the_remote() {
    let config = |steps: &[&str]| format!("remote = \"origin\"\n{}", pipeline(steps));
    let f = Fixture::new(&config(&[FAIL, QUEUE]));
    let bare = f.path().join("origin.git").display().to_string();
    f.git(&["init", "-q", "--bare", "-b", "main", &bare]);
    f.git(&["remote", "add", "origin", &bare]);
    f.git(&["push", "-q", "origin", "main"]);
    let before = f.rev("main");
    f.feature(&[(".yonk/ci.toml", &config(&[QUEUE]))]);

    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["failed", "not-run"], "{report}");
    let landed = f.git(&["--git-dir", &bare, "rev-parse", "main"]);
    assert_eq!(landed.trim(), before);
}

// ------------------------------------------------------------------- a pause

/// A pipeline of the queue step alone, `feature` checked out with a good change,
/// and a `pytest` that first runs `first` and logs each run in `runs`.
fn counted(first: &str) -> Fixture {
    let f = Fixture::new(&pipeline(&[QUEUE]));
    let runs = f.path().join("runs");
    f.pytest(&format!("{first}\necho run >> '{}'", runs.display()));
    f.feature(&[("calc.py", GOOD)]);
    f
}

/// How often the tests ran.
fn test_runs(f: &Fixture) -> usize {
    let runs = fs::read_to_string(f.path().join("runs")).unwrap_or_default();
    runs.lines().count()
}

const PAUSE: [&str; 6] = ["queue", "pause", "--by", "alice", "--reason", "freeze"];

fn pause(f: &Fixture, extra: &[&str]) {
    let out = f.yonk(&[&PAUSE[..], extra].concat());
    assert!(out.status.success(), "{}", text(&out));
}

fn resume(f: &Fixture) {
    let out = f.yonk(&["queue", "resume"]);
    assert!(out.status.success(), "{}", text(&out));
}

/// The run ended for the pause, and says so.
#[track_caller]
fn assert_paused((code, report): (i32, Value)) {
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["passed"], false, "{report}");
    assert_eq!(statuses(&report), ["not-run"], "{report}");
    let why = detail(&report, 0);
    assert!(why.contains(" by alice since "), "{why}");
    assert!(why.contains(": freeze; the change is not queued"), "{why}");
}

/// A shell line that pauses the queue during the first test run.
fn pause_in_test(extra: &str) -> String {
    format!(
        "if mkdir \"$HOME/paused\" 2>/dev/null; then\n  '{}' {} {extra} >&2 || exit 9\nfi",
        env!("CARGO_BIN_EXE_yonk"),
        PAUSE.join(" ")
    )
}

#[test]
fn a_paused_queue_tests_nothing_until_the_resume() {
    let f = counted("");
    let pr = queue_pr(&f, 1, "other.py", &[]);
    let (head, main) = (f.rev("feature"), f.rev("main"));
    pause(&f, &[]);
    let queue = f.rev("refs/yonk/queue");

    assert_paused(f.run(&[]));
    let out = f.yonk(&["ci", "run"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let last = text(&out);
    let said = "yonk ci: not landed: the queue is paused by alice since ";
    assert!(last.contains(said), "{last}");
    assert_eq!(test_runs(&f), 0);
    assert_eq!(f.rev("main"), main);
    // Nobody joined, left or was sent back.
    assert_eq!(f.rev("refs/yonk/queue"), queue);

    resume(&f);
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(test_runs(&f), 1);
    assert!(f.is_on_main(&pr) && f.is_on_main(&head), "{report}");
    f.assert_clean();
}

#[test]
fn a_draining_queue_lands_only_what_was_queued_before() {
    let f = counted("");
    let before = queue_pr(&f, 1, "other.py", &[]);
    pause(&f, &["--drain"]);
    let after = queue_pr(&f, 2, "later.py", &[]);
    let head = f.rev("feature");

    assert_paused(f.run(&[]));
    assert_eq!(test_runs(&f), 1);
    assert!(f.is_on_main(&before));
    assert!(!f.is_on_main(&after) && !f.is_on_main(&head));
    assert_eq!(f.queued(), [2]);

    // All that may land has landed.
    assert_paused(f.run(&[]));
    assert_eq!(test_runs(&f), 1);
    assert_eq!(f.queued(), [2]);

    resume(&f);
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert!(f.is_on_main(&after) && f.is_on_main(&head), "{report}");
    f.assert_clean();
}

#[test]
fn a_pause_during_the_test_stops_the_landing() {
    let f = counted(&pause_in_test(""));
    let (head, main) = (f.rev("feature"), f.rev("main"));

    assert_paused(f.run(&[]));
    assert_eq!(test_runs(&f), 1);
    assert_eq!(f.rev("main"), main);
    f.assert_clean();

    resume(&f);
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert!(f.is_on_main(&head), "{report}");
}

#[test]
fn a_drain_during_the_test_lets_the_batch_land() {
    let f = counted(&pause_in_test("--drain"));
    let head = f.rev("feature");
    let (code, report) = f.run(&[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(test_runs(&f), 1);
    assert!(f.is_on_main(&head), "{report}");
}

#[test]
fn a_failed_gate_still_fails_in_a_pause() {
    let f = Fixture::new(&pipeline(&[FAIL, QUEUE]));
    f.feature(&[("calc.py", GOOD)]);
    pause(&f, &[]);
    let (code, report) = f.run(&[]);
    assert_eq!(code, 1, "{report}");
    assert_eq!(statuses(&report), ["failed", "not-run"], "{report}");
}
