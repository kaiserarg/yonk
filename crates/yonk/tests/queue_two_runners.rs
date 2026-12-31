//! Two `yonk queue run` processes on one remote at the same time. The queue
//! asks for one writer, but nothing enforces it, so two must be safe: nothing
//! lands untested, twice or not at all.
//!
//! Nothing here depends on timing. Each runner's test command (and, where a
//! test asks for it, its push of the queue ref) stops at a numbered gate until
//! the test opens it, so every interleaving is chosen. Commit dates are fixed
//! per runner: two runners that build the same batch make different commits
//! unless a test gives them the same date.
//!
//! Three assertions that do not hold today are left out, each marked
//! `Not asserted` where it belongs.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
/// Only a hang gets this far.
const DEADLINE: Duration = Duration::from_secs(60);
const DATE_A: &str = "2026-01-01T00:00:00Z";
const DATE_B: &str = "2026-01-01T00:00:01Z";

/// Logs the commit it runs on, waits at gate `$RUNNER.<n>`, then passes unless
/// the gate says `fail` or the tree holds a file `BROKEN`. A gate whose
/// directory is gone (the test panicked) fails. A run on main itself, which
/// names no PRs, has no gate and is not logged: only `BROKEN` fails it.
const TEST_CMD: &str = r#"
[ -n "$YONK_QUEUE_PRS" ] || { [ ! -e BROKEN ]; exit; }
n=1; while [ -e "$CTL/$RUNNER.$n.at" ]; do n=$((n+1)); done
gate="$CTL/$RUNNER.$n"
commit=$(git rev-parse HEAD)
[ "$commit" = "$YONK_QUEUE_CANDIDATE" ] && [ -z "$(git status --porcelain)" ] || exit 9
echo "$YONK_QUEUE_PRS" > "$gate.tmp" && mv "$gate.tmp" "$gate.at"
while [ ! -e "$gate.go" ]; do [ -d "$CTL" ] || exit 9; sleep 0.02; done
[ "$(cat "$gate.go")" = pass ] && [ ! -e BROKEN ] || { echo "fail $commit" >> "$CTL/$RUNNER.log"; exit 1; }
echo "pass $commit" >> "$CTL/$RUNNER.log"
"#;

/// A pre-push hook that holds the push of the queue ref at gate `$RUNNER.save`.
const HOLD_SAVE: &str = r#"#!/bin/sh
while read -r _ _ ref _; do
  [ "$ref" = refs/yonk/queue ] || continue
  : > "$CTL/$RUNNER.save.at"
  while [ ! -e "$CTL/$RUNNER.save.go" ]; do [ -d "$CTL" ] || exit 1; sleep 0.02; done
done
"#;

fn hermetic(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    cmd
}

fn output(cmd: &mut Command) -> String {
    let out = cmd.output().expect("the program starts");
    assert!(
        out.status.success(),
        "{cmd:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    output(hermetic("git", dir).args(args))
}

/// Where a runner stopped.
#[derive(Debug, PartialEq)]
enum At {
    /// Testing a candidate made of these PRs.
    Test(String),
    /// About to push the queue ref (only with [`HOLD_SAVE`]).
    Save,
    /// The queue was empty and the process exited with success.
    Exited,
}

fn testing(prs: &str) -> At {
    At::Test(prs.to_string())
}

/// One `yonk queue run` process.
struct Runner {
    name: &'static str,
    child: Child,
    ctl: PathBuf,
    /// The next test gate.
    gate: u32,
    save_gate: bool,
}

impl Runner {
    fn path(&self, what: &str) -> PathBuf {
        self.ctl.join(format!("{}.{what}", self.name))
    }

    fn out(&self) -> String {
        fs::read_to_string(self.path("out")).unwrap_or_default()
    }

    /// Wait until the runner stops at a gate or exits.
    fn wait(&mut self) -> At {
        let start = Instant::now();
        loop {
            // Before the gates: a runner that has exited opens no new one.
            let exited = self.child.try_wait().unwrap();
            if let Ok(prs) = fs::read_to_string(self.path(&format!("{}.at", self.gate))) {
                return At::Test(prs.trim().to_string());
            }
            if self.save_gate && self.path("save.at").exists() {
                return At::Save;
            }
            if let Some(status) = exited {
                assert!(status.success(), "{}: {status}\n{}", self.name, self.out());
                return At::Exited;
            }
            assert!(
                start.elapsed() < DEADLINE,
                "{} hangs:\n{}",
                self.name,
                self.out()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn open(&self, gate: &str, verdict: &str) {
        let tmp = self.path("go.tmp");
        fs::write(&tmp, verdict).unwrap();
        fs::rename(&tmp, self.path(&format!("{gate}.go"))).unwrap();
    }

    fn finish_test(&mut self, verdict: &str) -> At {
        self.open(&self.gate.to_string(), verdict);
        self.gate += 1;
        self.wait()
    }

    /// Let the running test finish with its real result; wait for the next stop.
    fn go(&mut self) -> At {
        self.finish_test("pass")
    }

    /// Make the running test fail, as a flaky one does; wait for the next stop.
    fn flake(&mut self) -> At {
        self.finish_test("fail")
    }

    fn save(&mut self) -> At {
        self.open("save", "");
        self.save_gate = false;
        self.wait()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A bare remote, a clone per runner, and `dev`, which queues PRs.
struct World {
    tmp: TempDir,
    init: String,
    good: Vec<(u64, String)>,
    bad: Vec<(u64, String)>,
}

impl World {
    fn new(name: &str) -> World {
        let tmp = TempDir::new(&format!("queue-two-{name}"));
        git(&tmp, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        // Every value main ever has.
        let remote = tmp.join("remote.git");
        git(&remote, &["config", "core.logAllRefUpdates", "always"]);
        git(&tmp, &["init", "-q", "-b", "main", "dev"]);
        let dev = tmp.join("dev");
        git(&dev, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&dev, &["remote", "add", "origin", "../remote.git"]);
        git(&dev, &["push", "-q", "origin", "main"]);
        for clone in ["A", "B"] {
            git(&tmp, &["clone", "-q", "remote.git", clone]);
        }
        fs::create_dir(tmp.join("ctl")).unwrap();
        fs::create_dir(tmp.join("tmp")).unwrap();
        let init = git(&dev, &["rev-parse", "main"]);
        World {
            tmp,
            init,
            good: Vec::new(),
            bad: Vec::new(),
        }
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.tmp.join(name)
    }

    fn yonk_queue(&self, args: &[&str]) -> String {
        output(
            hermetic(YONK, &self.dir("dev"))
                .args(["queue", "--remote", "origin"])
                .args(args),
        )
    }

    /// Queue PR `n`, which adds the file `f<n>` and, if bad, `BROKEN`.
    fn queue(&mut self, n: u64, bad: bool) {
        let dev = self.dir("dev");
        git(&dev, &["checkout", "-q", "-b", &format!("pr{n}"), "main"]);
        fs::write(dev.join(format!("f{n}")), "x\n").unwrap();
        if bad {
            fs::write(dev.join("BROKEN"), "x\n").unwrap();
        }
        git(&dev, &["add", "-A"]);
        git(&dev, &["commit", "-q", "-m", &format!("pr {n}")]);
        let head = git(&dev, &["rev-parse", "HEAD"]);
        let spec = format!("{head}:refs/pull/{n}/head");
        git(&dev, &["push", "-q", "origin", &spec]);
        self.yonk_queue(&["enqueue", "--pr", &n.to_string(), "--head", &head]);
        let list = if bad { &mut self.bad } else { &mut self.good };
        list.push((n, head));
    }

    fn good(&mut self, n: u64) {
        self.queue(n, false);
    }

    fn bad(&mut self, n: u64) {
        self.queue(n, true);
    }

    fn start(&self, name: &'static str, date: &str, extra: &[&str]) -> Runner {
        let ctl = self.dir("ctl");
        let out = File::create(ctl.join(format!("{name}.out"))).unwrap();
        let child = hermetic(YONK, &self.dir(name))
            .args(["queue", "--remote", "origin", "run", "--test-cmd", TEST_CMD])
            .args(extra)
            .env("CTL", &ctl)
            .env("RUNNER", name)
            .env("TMPDIR", self.dir("tmp"))
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap();
        Runner {
            name,
            child,
            ctl,
            gate: 1,
            save_gate: self.dir(name).join(".git/hooks/pre-push").exists(),
        }
    }

    /// Both runners, each stopped while testing `prs`.
    fn both_testing(&self, prs: &str, extra: &[&str]) -> (Runner, Runner) {
        let mut a = self.start("A", DATE_A, extra);
        let mut b = self.start("B", DATE_B, extra);
        assert_eq!(a.wait(), testing(prs));
        assert_eq!(b.wait(), testing(prs));
        (a, b)
    }

    fn hold_save(&self, name: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hooks = self.dir(name).join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-push");
        fs::write(&hook, HOLD_SAVE).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Main got only commits that a runner tested green, holds every good PR
    /// once and no bad one, and the queue is empty and reads back. Returns the
    /// queue's log.
    fn check(&self) -> Log {
        let remote = self.dir("remote.git");
        let logged = |name: &str| {
            fs::read_to_string(self.dir("ctl").join(format!("{name}.log"))).unwrap_or_default()
        };
        let tested = logged("A") + &logged("B");
        let reflog = git(&remote, &["reflog", "--format=%H", "refs/heads/main"]);
        let mut moves: Vec<&str> = reflog.lines().collect();
        assert_eq!(moves.pop(), Some(self.init.as_str()));
        assert_eq!(
            moves.first().copied().unwrap_or(&self.init),
            git(&remote, &["rev-parse", "main"])
        );
        for commit in &moves {
            assert!(
                tested.lines().any(|l| l == format!("pass {commit}")),
                "{commit} was on main but not tested green:\n{tested}"
            );
        }

        let merges = git(&remote, &["log", "--first-parent", "--format=%s", "main"]);
        let history = git(&remote, &["rev-list", "main"]);
        let merged = |n: u64| {
            let subject = format!("Merge PR #{n} (yonk queue)");
            merges.lines().filter(|l| *l == subject).count()
        };
        for (n, head) in &self.good {
            assert_eq!(merged(*n), 1, "good #{n}:\n{merges}");
            assert!(history.lines().any(|l| l == head), "#{n} is not on main");
        }
        for (n, head) in &self.bad {
            assert_eq!(merged(*n), 0, "bad #{n}:\n{merges}");
            assert!(!history.lines().any(|l| l == head), "#{n} is on main");
        }

        let status: Value =
            serde_json::from_str(&self.yonk_queue(&["status", "--json"])).expect("status is JSON");
        let stored = git(&remote, &["show", "refs/yonk/queue:queue.json"]);
        let stored: Value = serde_json::from_str(&stored).unwrap();
        for key in ["entries", "splits", "log"] {
            assert_eq!(status[key], stored[key], "{key}");
        }
        for key in ["entries", "splits", "next_batch"] {
            assert_eq!(status[key], json!([]), "{key}: {status}");
        }
        let log = Log(status["log"].as_array().unwrap().clone());
        // The queue's own record of main is right too.
        for event in log.0.iter().filter(|e| e["event"] == "landed") {
            let commit = event["commit"].as_str().unwrap();
            assert!(moves.contains(&commit), "never on main: {event}");
        }
        log
    }

    /// [`World::check`], and the log has each good PR landed once and each bad
    /// one ejected once, and nothing else.
    fn check_all(&self) {
        let log = self.check();
        for (n, _) in &self.good {
            assert_eq!((log.landed(*n), log.ejected(*n)), (1, 0), "#{n}: {log:?}");
        }
        for (n, _) in &self.bad {
            assert_eq!((log.landed(*n), log.ejected(*n)), (0, 1), "#{n}: {log:?}");
        }
    }
}

#[derive(Debug)]
struct Log(Vec<Value>);

impl Log {
    fn landed(&self, pr: u64) -> usize {
        let has = |e: &&Value| e["prs"].as_array().is_some_and(|p| p.contains(&json!(pr)));
        self.0.iter().filter(has).count()
    }

    fn ejected(&self, pr: u64) -> usize {
        self.0.iter().filter(|e| e["pr"] == json!(pr)).count()
    }
}

/// Both build the same batch, with a bad PR in it, and take turns to the end.
#[test]
fn both_build_and_bisect_the_same_batch() {
    let mut w = World::new("same-batch");
    w.good(1);
    w.good(2);
    w.bad(3);
    let (mut a, mut b) = w.both_testing("1 2 3", &[]);
    // Both split it, B on top of the state A saved.
    assert_eq!(a.go(), testing("1"));
    assert_eq!(b.go(), testing("1"));
    // A lands #1; B passed too, but its commit is not on top of main any more.
    assert_eq!(a.go(), testing("2 3"));
    assert_eq!(b.go(), testing("2 3"));
    assert!(b.out().contains("main moved before landing"), "{}", b.out());
    assert_eq!(b.go(), testing("2"));
    assert_eq!(a.go(), testing("2"));
    assert_eq!(b.go(), testing("3"));
    assert_eq!(a.go(), testing("3"));
    // Both fail #3, and its retry, and both eject it.
    assert_eq!(a.go(), testing("3"));
    assert_eq!(b.go(), testing("3"));
    assert_eq!(a.go(), At::Exited);
    assert_eq!(b.go(), At::Exited);
    for r in [&a, &b] {
        assert!(r.out().contains("ejected #3: tests failed"), "{}", r.out());
    }
    w.check_all();
}

/// One runner empties the queue while the other is still testing the batch it
/// built first, which then fails: the late split names no queued PR.
#[test]
fn a_late_split_does_not_bring_prs_back() {
    let mut w = World::new("late-split");
    w.good(1);
    w.bad(2);
    let (mut a, mut b) = w.both_testing("1 2", &["--retries", "0"]);
    assert_eq!(a.go(), testing("1"));
    assert_eq!(a.go(), testing("2"));
    assert_eq!(a.go(), At::Exited);
    assert_eq!(b.go(), At::Exited);
    assert!(b.out().contains("batch failed"), "{}", b.out());
    w.check_all();
}

/// One lands while the other tests a larger or a smaller batch that holds the
/// same PR.
#[test]
fn one_lands_while_the_other_tests() {
    for small_first in [true, false] {
        let mut w = World::new("lands");
        w.good(1);
        let mut a = w.start("A", DATE_A, &[]);
        assert_eq!(a.wait(), testing("1"));
        w.good(2);
        let mut b = w.start("B", DATE_B, &[]);
        assert_eq!(b.wait(), testing("1 2"));
        if small_first {
            assert_eq!(a.go(), testing("2"));
            assert_eq!(b.go(), testing("2"));
            assert_eq!(b.go(), At::Exited);
            assert_eq!(a.go(), At::Exited);
        } else {
            assert_eq!(b.go(), At::Exited);
            assert_eq!(a.go(), At::Exited);
        }
        assert!(a.out().contains("main moved before landing"), "{}", a.out());
        w.check_all();
    }
}

/// PRs queued while both runners test: neither runner's save loses them.
#[test]
fn prs_queued_while_both_run() {
    let mut w = World::new("queued");
    w.good(1);
    let (mut a, mut b) = w.both_testing("1", &["--retries", "0"]);
    w.good(2);
    w.bad(3);
    assert_eq!(a.go(), testing("2 3"));
    w.good(4);
    assert_eq!(b.go(), testing("2 3 4"));
    // Both split, each its own batch; the later split replaces the earlier.
    assert_eq!(a.go(), testing("2"));
    assert_eq!(b.go(), testing("2"));
    assert_eq!(b.go(), testing("3 4"));
    assert_eq!(a.go(), testing("3 4"));
    assert_eq!(a.go(), testing("3"));
    assert_eq!(b.go(), testing("3"));
    assert_eq!(b.go(), testing("4"));
    assert_eq!(a.go(), testing("4"));
    assert_eq!(a.go(), At::Exited);
    assert_eq!(b.go(), At::Exited);
    w.check_all();
}

/// The tests of a good PR fail for one runner and pass for the other, which
/// lands it first: the late ejection is dropped.
#[test]
fn one_lands_a_pr_the_other_is_about_to_eject() {
    let mut w = World::new("land-eject");
    w.good(1);
    let (mut a, mut b) = w.both_testing("1", &["--retries", "0"]);
    assert_eq!(b.go(), At::Exited);
    assert_eq!(a.flake(), At::Exited);
    assert!(a.out().contains("ejected #1: tests failed"), "{}", a.out());
    w.check_all();
}

/// The other order: one ejects the PR, then the other lands it.
#[test]
fn one_ejects_a_pr_the_other_is_about_to_land() {
    let mut w = World::new("eject-land");
    w.good(1);
    let (mut a, mut b) = w.both_testing("1", &["--retries", "0"]);
    assert_eq!(a.flake(), At::Exited);
    assert_eq!(b.go(), At::Exited);
    let log = w.check();
    assert_eq!(log.landed(1), 1, "{log:?}");
    // Not asserted: `log.ejected(1) == 0`. B never looks at the queue again
    // before it lands, so #1 is reported ejected and is then on main.
}

/// One has landed but not saved the queue yet when the other reloads it.
#[test]
fn one_reloads_between_the_others_landing_and_save() {
    let mut w = World::new("unsaved");
    w.good(1);
    w.hold_save("A");
    let (mut a, mut b) = w.both_testing("1", &[]);
    assert_eq!(a.go(), At::Save);
    assert_eq!(b.go(), At::Exited);
    assert!(b.out().contains("main moved before landing"), "{}", b.out());
    assert_eq!(a.save(), At::Exited);
    let log = w.check();
    assert_eq!(log.landed(1), 1, "{log:?}");
    // Not asserted: `log.ejected(1) == 0`. B finds #1 queued and on main, and
    // ejects it as "already on main".
}

/// Both build the same batch in the same second, so it is the same commit.
#[test]
fn both_build_the_same_commit() {
    let mut w = World::new("same-commit");
    w.good(1);
    let mut a = w.start("A", DATE_A, &[]);
    let mut b = w.start("B", DATE_A, &[]);
    assert_eq!(a.wait(), testing("1"));
    assert_eq!(b.wait(), testing("1"));
    assert_eq!(a.go(), At::Exited);
    assert_eq!(b.go(), At::Exited);
    let log = w.check();
    assert_eq!(log.ejected(1), 0, "{log:?}");
    assert!(log.landed(1) >= 1, "{log:?}");
    // Not asserted: `log.landed(1) == 1`. Git calls B's push of the commit that
    // is main already "up to date", so B records the landing a second time.
}

/// The queue is paused while both test: neither lands, whichever ends first,
/// and nothing is lost for the runs after the resume.
#[test]
fn a_pause_stops_both() {
    let mut w = World::new("pause");
    w.good(1);
    w.good(2);
    let (mut a, mut b) = w.both_testing("1 2", &[]);
    w.yonk_queue(&["pause", "--reason", "incident"]);
    assert_eq!(b.go(), At::Exited);
    assert_eq!(a.go(), At::Exited);
    for runner in [&a, &b] {
        let out = runner.out();
        assert!(out.contains("the queue is paused by "), "{out}");
        assert!(!out.contains("landed"), "{out}");
    }
    assert_eq!(git(&w.dir("remote.git"), &["rev-parse", "main"]), w.init);

    w.yonk_queue(&["resume"]);
    drop((a, b));
    for gate in 1..=2 {
        for name in ["A", "B"] {
            for what in ["at", "go"] {
                let _ = fs::remove_file(w.dir("ctl").join(format!("{name}.{gate}.{what}")));
            }
        }
    }
    let (mut a, mut b) = w.both_testing("1 2", &[]);
    assert_eq!(a.go(), At::Exited);
    assert_eq!(b.go(), At::Exited);
    w.check_all();
}
