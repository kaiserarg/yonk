//! `yonk queue run --parallel` and `--adaptive-batch`: the real `yonk` on a
//! local repository. No network.
//!
//! No test depends on how fast anything is: a test command that needs another
//! one to be running waits for the file it writes.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

/// Shell to put in a test command: wait up to 30 s until `$1` exists.
const AWAIT: &str = "await() { i=0; until [ -e \"$1\" ]; do i=$((i+1)); \
                     [ $i -lt 600 ] || exit 9; sleep 0.05; done; }; ";

/// A repository with `main`, pull requests as branches off it, and a
/// directory `$SEEN` for what the test commands write.
struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let f = Fixture {
            tmp: TempDir::new(&format!("queue-parallel-{name}")),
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
            .arg(format!("{AWAIT}{test}"))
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

    /// The pull requests whose files are on main.
    fn on_main(&self) -> Vec<u64> {
        let files = self.git(&["ls-tree", "--name-only", "main"]);
        let mut prs: Vec<u64> = files
            .lines()
            .filter_map(|f| f.strip_suffix(".txt")?.parse().ok())
            .collect();
        prs.sort_unstable();
        prs
    }

    /// The lines of `$SEEN/<name>`.
    fn seen(&self, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.tmp.join("seen").join(name)).unwrap_or_default();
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

const ONE_EACH: [&str; 4] = ["--parallel", "2", "--max-batch", "1"];

#[test]
fn two_batches_are_tested_at_once_and_the_second_lands_as_tested() {
    let f = Fixture::new("overlap");
    f.enqueue(1);
    f.enqueue(2);
    // Each run ends only once the other has started.
    let test = "echo \"$YONK_QUEUE_PRS $YONK_QUEUE_SLOT $YONK_QUEUE_CANDIDATE\" >> \"$SEEN/runs\"; \
                touch \"$SEEN/started-$YONK_QUEUE_PRS\"; \
                await \"$SEEN/started-1\"; await \"$SEEN/started-2\"";
    let out = f.run(test, &ONE_EACH);
    assert_eq!(lines(&ok(&out)), ["landed #1", "landed #2", "queue empty"]);
    let mut runs = f.seen("runs");
    runs.sort();
    assert_eq!(runs.len(), 2, "no rebuild: {runs:?}");
    let slot = |run: &str| run.split(' ').nth(1).unwrap().to_string();
    assert_ne!(slot(&runs[0]), slot(&runs[1]));
    // Main is the very commit the second run tested.
    let tested = runs[1].rsplit(' ').next().unwrap();
    assert_eq!(f.git(&["rev-parse", "main"]), tested);
    f.assert_clean();
}

/// The second batch passes, but it holds the first, which fails: it must not
/// land, and its PR is tested again on main.
#[test]
fn a_pass_on_top_of_a_failed_batch_is_thrown_away() {
    let f = Fixture::new("first-fails");
    f.enqueue(1);
    f.enqueue(2);
    let test = "echo \"$YONK_QUEUE_PRS\" >> \"$SEEN/runs\"; \
                if [ \"$YONK_QUEUE_PRS\" = 1 ]; then await \"$SEEN/passed-2\"; exit 1; fi; \
                [ -z \"$YONK_QUEUE_PRS\" ] || touch \"$SEEN/passed-2\"";
    let out = ok(&f.run(test, &ONE_EACH));
    let out = lines(&out);
    assert!(out[0].starts_with("ejected #1: tests failed"), "{out:?}");
    assert_eq!(out[1..], ["landed #2", "queue empty"]);
    assert_eq!(f.on_main(), [2]);
    let of_two = f.seen("runs").iter().filter(|r| *r == "2").count();
    assert_eq!(of_two, 2, "{:?}", f.seen("runs"));
    f.assert_clean();
}

#[test]
fn a_moved_main_rebuilds_the_whole_train() {
    let f = Fixture::new("moved");
    f.enqueue(1);
    f.enqueue(2);
    // The first run of PR 1 pushes someone else's commit to main.
    let test = "echo \"$YONK_QUEUE_PRS\" >> \"$SEEN/runs\"; touch \"$SEEN/started-$YONK_QUEUE_PRS\"; \
                if [ \"$YONK_QUEUE_PRS\" = 1 ] && [ ! -e \"$SEEN/moved\" ]; then \
                await \"$SEEN/started-2\"; touch \"$SEEN/moved\"; git update-ref refs/heads/main \
                \"$(git commit-tree -p main -m other 'main^{tree}')\"; fi";
    let out = ok(&f.run(test, &ONE_EACH));
    let out = lines(&out);
    assert_eq!(out[0], "main moved before landing; rebuilding", "{out:?}");
    assert_eq!(out[1..], ["landed #1", "landed #2", "queue empty"]);
    assert_eq!(f.on_main(), [1, 2]);
    let log = f.git(&["log", "--format=%s", "main"]);
    assert!(log.lines().any(|s| s == "other"), "{log}");
    assert_eq!(f.seen("runs").iter().filter(|r| *r == "1").count(), 2);
    f.assert_clean();
}

/// The runs are read from the queue as it is after each result.
#[test]
fn a_pull_request_dequeued_behind_the_head_is_not_landed() {
    let f = Fixture::new("dequeued");
    f.enqueue(1);
    f.enqueue(2);
    let test = format!(
        "touch \"$SEEN/started-$YONK_QUEUE_PRS\"; if [ \"$YONK_QUEUE_PRS\" = 1 ]; then \
         await \"$SEEN/started-2\"; '{YONK}' queue -C '{}' dequeue --pr 2; else \
         await \"$SEEN/never\"; fi",
        f.repo().display()
    );
    let out = ok(&f.run(&test, &ONE_EACH));
    assert_eq!(lines(&out).last().unwrap(), "queue empty", "{out}");
    assert_eq!(f.on_main(), [1]);
    f.assert_clean();
}

#[test]
fn a_broken_main_holds_the_prs_and_ejects_nobody() {
    let f = Fixture::new("broken");
    f.enqueue(1);
    f.enqueue(2);
    let out = f.run("false", &ONE_EACH);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(f.queued(), [1, 2]);
    assert_eq!(f.status()["log"], json!([]));
    f.assert_clean();
}

#[test]
fn max_steps_counts_the_batches_that_are_thrown_away() {
    let f = Fixture::new("max-steps");
    for pr in 1..=3 {
        f.enqueue(pr);
    }
    // PR 1 breaks the tests: the batch built on it is cancelled.
    let test = "echo \"$YONK_QUEUE_PRS\" >> \"$SEEN/runs\"; touch \"$SEEN/started-$YONK_QUEUE_PRS\"; \
                if [ \"$YONK_QUEUE_PRS\" = 1 ]; then await \"$SEEN/started-2\"; fi; test ! -e 1.txt";
    let out = f.run(
        test,
        &["--parallel", "2", "--max-batch", "1", "--max-steps", "2"],
    );
    let out = lines(&ok(&out));
    assert_eq!(
        out.last().unwrap(),
        "stopped after 2 steps; 2 still queued: #2 #3",
        "{out:?}"
    );
    let mut runs = f.seen("runs");
    runs.sort();
    // The last is main's own test, which is no batch.
    assert_eq!(runs, ["", "1", "2"]);
    f.assert_clean();
}

#[test]
fn once_and_watch_only_stay_serial() {
    for (name, flag) in [("once", "--once"), ("watch", "--watch-only")] {
        let f = Fixture::new(name);
        f.enqueue(1);
        f.enqueue(2);
        // Serial runs get no slot number.
        let test = "test -z \"$YONK_QUEUE_SLOT\" && echo \"$YONK_QUEUE_PRS\" >> \"$SEEN/runs\"";
        let out = f.run(test, &["--parallel", "2", "--max-batch", "1", flag]);
        ok(&out);
        let runs = if flag == "--once" { 1 } else { 2 };
        assert_eq!(f.seen("runs").len(), runs, "{flag}: {out:?}");
    }
}

/// After a failed PR, batches are smaller with `--adaptive-batch`, and only
/// with it.
#[test]
fn adaptive_batch_follows_the_failures_in_the_log() {
    for (args, first) in [
        (&["--adaptive-batch"][..], "landed #2"),
        (&[][..], "landed #2 #3 #4"),
    ] {
        let f = Fixture::new(&format!("adaptive-{}", args.len()));
        f.enqueue(1);
        ok(&f.run("test ! -e 1.txt || test -z \"$YONK_QUEUE_PRS\"", &[]));
        assert!(f.queued().is_empty());
        for pr in 2..=4 {
            f.enqueue(pr);
        }
        let out = ok(&f.run("true", &[args, &["--once"]].concat()));
        assert_eq!(lines(&out)[0], first);
    }
}

#[test]
fn zero_parallel_is_refused() {
    let f = Fixture::new("zero");
    let out = f.run("true", &["--parallel", "0"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// A running `queue run`, killed if the test fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Send `signal` to `queue run` once the commands have written the files
/// `started`, each with its process group in it; all of those must die.
#[track_caller]
fn interrupt(f: &Fixture, signal: &str, test: &str, args: &[&str], started: &[&str]) {
    let main = f.git(&["rev-parse", "main"]);
    let queued = f.queued();
    let mut cmd = f.run_command(test, args);
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut run = Running(cmd.spawn().unwrap());
    wait_for("the tests to start", || {
        started.iter().all(|name| !f.seen(name).is_empty())
    });
    let groups: Vec<String> = started.iter().map(|name| f.seen(name)[0].clone()).collect();
    let kill = |signal: &str, target: &str| {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", r#"kill -s "$1" -- "$2""#, "sh", signal, target])
            .stderr(Stdio::null());
        cmd.status().unwrap().success()
    };
    assert!(kill(signal, &run.0.id().to_string()));
    let mut code = None;
    wait_for("yonk to exit", || {
        code = run.0.try_wait().unwrap();
        code.is_some()
    });
    assert_eq!(code.unwrap().code(), Some(130));
    for group in groups {
        wait_for("the test commands to die", || {
            !kill("0", &format!("-{group}"))
        });
    }
    assert_eq!(f.git(&["rev-parse", "main"]), main);
    assert_eq!(f.queued(), queued);
    assert_eq!(f.status()["log"], json!([]));
    f.assert_clean();
}

#[test]
fn ctrl_c_stops_every_test_run_and_changes_nothing() {
    for (name, signal) in [("int", "INT"), ("term", "TERM"), ("hup", "HUP")] {
        let f = Fixture::new(name);
        f.enqueue(1);
        f.enqueue(2);
        // `$$` leads the command's process group, and `sleep` is in it.
        let test = "echo $$ > \"$SEEN/$YONK_QUEUE_PRS\"; sleep 60";
        interrupt(&f, signal, test, &ONE_EACH, &["1", "2"]);
    }
}

/// The quick check runs while the queue waits for it, with no time limit: it
/// is stopped too, and its death sends no PR back.
#[test]
fn ctrl_c_stops_a_quick_check_and_sends_nothing_back() {
    let f = Fixture::new("quick");
    f.enqueue(1);
    let quick = "echo $$ > \"$SEEN/quick\"; sleep 60";
    interrupt(
        &f,
        "INT",
        "true",
        &["--parallel", "2", "--quick-cmd", quick],
        &["quick"],
    );
}

/// The fix command has a process group of its own too.
#[test]
fn ctrl_c_stops_the_fix_command() {
    let f = Fixture::new("fix");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "origin", "main"]);
    f.enqueue(1);
    f.git(&["push", "-q", "origin", "pr1"]);
    let mut cmd = f.command(YONK);
    cmd.args(["queue", "--remote", "origin", "enqueue", "--pr", "1", "--head", "pr1"]);
    ok(&cmd.output().unwrap());
    let mut cmd = f.run_command(
        "test ! -e 1.txt",
        &[
            "--parallel",
            "2",
            "--fix-command",
            "echo $$ > \"$SEEN/fix\"; sleep 60",
        ],
    );
    cmd.args(["--remote", "origin"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut run = Running(cmd.spawn().unwrap());
    wait_for("the fix command", || !f.seen("fix").is_empty());
    let group = format!("-{}", f.seen("fix")[0]);
    let kill = |args: &[&str]| {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", r#"kill -s "$1" -- "$2""#, "sh"]).args(args);
        cmd.stderr(Stdio::null()).status().unwrap().success()
    };
    assert!(kill(&["INT", &run.0.id().to_string()]));
    let mut code = None;
    wait_for("yonk to exit", || {
        code = run.0.try_wait().unwrap();
        code.is_some()
    });
    assert_eq!(code.unwrap().code(), Some(130));
    wait_for("the fix command to die", || !kill(&["0", &group]));
    f.assert_clean();
}

/// How `queue run` ends, and what it printed, when its process group is hung
/// up on during the tests, as by a terminal that closes. With `ignored`, it is
/// started as `nohup` does.
fn hung_up(f: &Fixture, args: &[&str], ignored: bool) -> Output {
    use std::os::unix::process::CommandExt;
    f.enqueue(1);
    // Long enough for a run that does stop to do so before the tests pass.
    let run = f.run_command("echo > \"$SEEN/started\"; sleep 2", args);
    let trap = if ignored { "trap '' HUP; " } else { "" };
    let mut cmd = f.command("sh");
    cmd.arg("-c")
        .arg(format!("{trap}exec \"$0\" \"$@\""))
        .arg(YONK)
        .args(run.get_args())
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd.spawn().unwrap();
    wait_for("the tests to start", || !f.seen("started").is_empty());
    let group = format!("-{}", child.id());
    let kill = ["-c", r#"kill -s HUP -- "$1""#, "sh", &group];
    assert!(Command::new("sh").args(kill).status().unwrap().success());
    child.wait_with_output().unwrap()
}

/// Every way to run the queue that answers signals itself, and the plain one.
const MODES: [&[&str]; 4] = [
    &["--parallel", "2"],
    &["--stop-after", "60"],
    &["--watch-only"],
    &["--parallel", "1"],
];

#[test]
fn a_hangup_ignored_from_the_start_stays_ignored() {
    for args in MODES {
        let f = Fixture::new("nohup");
        let out = hung_up(&f, args, true);
        let text = ok(&out);
        if args == ["--watch-only"] {
            assert!(text.contains("would land #1"), "{out:?}");
        } else {
            assert_eq!(f.on_main(), [1], "{args:?}: {out:?}");
        }
        f.assert_clean();
    }
}

/// This one fails if the tests themselves run under `nohup`: nothing here can
/// undo that.
#[test]
fn a_hangup_stops_the_run_and_lands_nothing() {
    use std::os::unix::process::ExitStatusExt;
    for args in MODES {
        let f = Fixture::new("hangup");
        let out = hung_up(&f, args, false);
        if args == ["--parallel", "1"] {
            // It has no handler, so the signal ends it.
            assert_eq!(out.status.signal(), Some(1), "{out:?}");
        } else {
            assert_eq!(out.status.code(), Some(130), "{args:?}: {out:?}");
            f.assert_clean();
        }
        assert_eq!(f.on_main(), [0u64; 0], "{args:?}");
        assert_eq!(f.queued(), [1], "{args:?}");
    }
}
