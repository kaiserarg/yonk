//! `yonk queue pause` and `resume`: the real `yonk` on a bare remote, with the
//! pause set at chosen moments. Nothing depends on timing: the test command, or
//! a pre-push hook, sets the pause itself. No network.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

use serde_json::{json, Value};
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

/// Logs its PRs in `$DIR/runs`. While `$DIR/pause-in-test` exists, its first
/// run pauses the queue with the arguments in it. Fails on a file `bad.txt`.
const TEST: &str = r#"echo "${YONK_QUEUE_PRS:-main}" >> "$DIR/runs"
if mv "$DIR/pause-in-test" "$DIR/args" 2>/dev/null; then sh "$DIR/pause.sh" >&2 || exit 9; fi
test ! -e bad.txt"#;

/// Pauses the queue from another clone, as another machine would.
const PAUSE: &str = r#"unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_QUARANTINE_PATH
cd "$DIR/dev" && "$YONK" queue --remote origin pause --by alice --reason freeze $(cat "$DIR/args")
"#;

/// The same, once the push of main has begun: git has asked the remote where
/// its refs are, and sends nothing before this hook has ended.
const HOOK: &str = r#"#!/bin/sh
grep -q ' refs/heads/main ' || exit 0
if mv "$DIR/pause-in-push" "$DIR/args" 2>/dev/null; then sh "$DIR/pause.sh" >&2; fi
"#;

struct Fixture {
    tmp: TempDir,
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

impl Fixture {
    /// A remote queue of one pull request per file, 1 for the first. `dev`
    /// queues and pauses; `runner` runs the queue.
    fn new(name: &str, files: &[&str]) -> Fixture {
        let f = Fixture {
            tmp: TempDir::new(&format!("queue-pause-{name}")),
        };
        f.git("", &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        f.git("", &["init", "-q", "-b", "main", "dev"]);
        f.git("dev", &["commit", "-q", "--allow-empty", "-m", "init"]);
        f.git("dev", &["remote", "add", "origin", "../remote.git"]);
        f.git("dev", &["push", "-q", "origin", "main"]);
        f.git("", &["clone", "-q", "remote.git", "runner"]);
        std::fs::write(f.tmp.join("pause.sh"), PAUSE).unwrap();
        let hook = f.tmp.join("runner/.git/hooks/pre-push");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, HOOK).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (i, file) in files.iter().enumerate() {
            f.enqueue(i as u64 + 1, file, &[]);
        }
        f
    }

    fn command(&self, program: &str, dir: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(self.tmp.join(dir))
            .env("HOME", self.tmp.path())
            .env("DIR", self.tmp.path())
            .env("YONK", YONK)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        for who in ["AUTHOR", "COMMITTER"] {
            cmd.env(format!("GIT_{who}_NAME"), "t")
                .env(format!("GIT_{who}_EMAIL"), "t@example.com");
        }
        cmd
    }

    #[track_caller]
    fn git(&self, dir: &str, args: &[&str]) -> String {
        let out = self.command("git", dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// `yonk queue --remote origin` in `dev`.
    fn try_queue(&self, args: &[&str]) -> Output {
        let mut cmd = self.command(YONK, "dev");
        cmd.args(["queue", "--remote", "origin"]).args(args);
        cmd.output().unwrap()
    }

    #[track_caller]
    fn queue(&self, args: &[&str]) -> String {
        let out = self.try_queue(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        text(&out)
    }

    /// Queue `pr`, whose new head adds `file` to main.
    fn enqueue(&self, pr: u64, file: &str, args: &[&str]) -> String {
        self.git("dev", &["checkout", "-q", "--detach", "main"]);
        std::fs::write(self.tmp.join("dev").join(file), format!("{pr}\n")).unwrap();
        self.git("dev", &["add", file]);
        self.git("dev", &["commit", "-q", "-m", file]);
        let head = format!("+HEAD:refs/pull/{pr}/head");
        self.git("dev", &["push", "-q", "origin", &head]);
        self.queue(&[&["enqueue", "--pr", &pr.to_string()], args].concat())
    }

    fn pause(&self, args: &[&str]) -> String {
        self.queue(&[&["pause", "--by", "alice", "--reason", "freeze"], args].concat())
    }

    /// Pause at `moment`: `pause-in-test` or `pause-in-push`.
    fn pause_later(&self, moment: &str, args: &str) {
        std::fs::write(self.tmp.join(moment), args).unwrap();
    }

    /// `yonk queue run` in `runner`: its exit code and what it printed.
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let mut cmd = self.command(YONK, "runner");
        cmd.args(["queue", "--remote", "origin", "run", "--test-cmd", TEST]);
        let out = cmd.args(args).output().unwrap();
        (out.status.code(), text(&out))
    }

    /// The PRs of each test run since the last time.
    fn runs(&self) -> Vec<String> {
        let path = self.tmp.join("runs");
        let runs = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        runs.lines().map(str::to_string).collect()
    }

    fn main(&self) -> String {
        self.git("remote.git", &["rev-parse", "main"])
    }

    /// The PRs on main, in the order they landed.
    fn landed(&self) -> Vec<u64> {
        let args = ["log", "--first-parent", "--reverse", "--format=%s", "main"];
        let subjects = self.git("remote.git", &args);
        let pr = |l: &str| l.strip_prefix("Merge PR #")?.split(' ').next()?.parse().ok();
        subjects.lines().filter_map(pr).collect()
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.queue(&["status", "--json"])).unwrap()
    }

    fn queued(&self) -> Vec<u64> {
        let status = self.status();
        let entries = status["entries"].as_array().unwrap();
        entries.iter().map(|e| e["pr"].as_u64().unwrap()).collect()
    }
}

const PAUSED: &str = "the queue is paused by alice since 20";

#[test]
fn nothing_starts_in_a_pause_and_everybody_is_told() {
    let f = Fixture::new("before", &["a.txt", "b.txt", "c.txt"]);
    let main = f.main();
    let said = f.pause(&[]);
    assert!(said.starts_with(PAUSED) && said.ends_with(" UTC: freeze\n"), "{said}");

    for args in [&[][..], &["--parallel", "2"], &["--watch-only"], &["--once"]] {
        let (code, log) = f.run(args);
        assert_eq!(code, Some(0), "{log}");
        assert!(log.contains(PAUSED), "{log}");
        assert_eq!(log.lines().count(), 1, "{log}");
    }
    assert!(f.runs().is_empty());

    // Joining, leaving and going first still work.
    let said = f.enqueue(4, "d.txt", &[]);
    assert!(said.contains("#4 keeps its place and waits until"), "{said}");
    f.enqueue(5, "e.txt", &["--front"]);
    f.queue(&["dequeue", "--pr", "2"]);
    assert_eq!(f.queued(), [5, 1, 3, 4]);

    let status = f.status();
    let pause = &status["pause"];
    assert_eq!(pause["by"], "alice");
    assert_eq!(pause["reason"], "freeze");
    assert!(pause["since"].as_u64().unwrap() > 1_700_000_000, "{pause}");
    assert_eq!(pause["drain"], Value::Null);
    assert_eq!(status["next_batch"], json!([]));
    assert!(f.queue(&["status"]).starts_with(PAUSED));
    let one = f.queue(&["status", "--pr", "3"]);
    assert!(one.contains("\nPaused: by alice since 20"), "{one}");

    let out = f.try_queue(&["wait", "--pr", "3", "--timeout", "1"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    for said in [&out.stdout, &out.stderr] {
        let said = String::from_utf8_lossy(said);
        assert!(said.contains(PAUSED), "{said}");
        assert!(said.contains("#3 keeps its place"), "{said}");
    }
    let out = f.try_queue(&["wait", "--pr", "3", "--timeout", "1", "--json"]);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((&doc["outcome"], &doc["pause"]), (&json!("timeout"), pause));

    // An older yonk reads versions 1 and 2 only, so it stops there.
    let stored = f.git("remote.git", &["show", "refs/yonk/queue:queue.json"]);
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored["version"], 3);
    assert_eq!(f.main(), main);

    let said = f.queue(&["resume", "--by", "bob"]);
    assert!(said.contains("resumed, with 4 queued"), "{said}");
    assert_eq!(f.queue(&["resume"]), "the queue is not paused\n");
    assert_eq!(f.status()["pause"], Value::Null);
    let log = f.git("remote.git", &["log", "--format=%B", "refs/yonk/queue"]);
    assert!(log.contains("Yonk-Pause: alice: freeze\n"), "{log}");
    assert!(log.contains("Yonk-Resume: bob\n"), "{log}");
    let (code, log) = f.run(&[]);
    assert_eq!(code, Some(0), "{log}");
    assert_eq!(f.landed(), [5, 1, 3, 4]);
}

/// Every way to land, with the pause at every moment before the push.
#[test]
fn a_pause_before_the_push_stops_it() {
    let ways: [&[&str]; 4] = [
        &[],
        &["--parallel", "3", "--max-batch", "1"],
        &["--record"],
        &["--method", "squash"],
    ];
    for (n, args) in ways.iter().enumerate() {
        for moment in ["pause-in-test", "pause-in-push"] {
            let f = Fixture::new(&format!("{moment}-{n}"), &["a.txt", "b.txt", "c.txt"]);
            let main = f.main();
            f.pause_later(moment, "");
            let (code, log) = f.run(args);
            let case = format!("{args:?} {moment}: {log}");
            assert!(!f.tmp.join(moment).exists(), "no pause: {case}");
            assert_eq!(code, Some(0), "{case}");
            assert_eq!(f.main(), main, "{case}");
            assert_eq!(f.queued(), [1, 2, 3], "{case}");
            assert!(log.contains(PAUSED), "{case}");
            assert!(!log.contains("landed"), "{case}");
            let refs = f.git("remote.git", &["for-each-ref", "refs/yonk/audit"]);
            assert_eq!(refs, "", "{case}");
            assert!(!f.runs().is_empty());

            // Tested again, as nothing was kept, and landed in order.
            f.queue(&["resume"]);
            let (code, log) = f.run(args);
            assert_eq!(code, Some(0), "{log}");
            assert!(!f.runs().is_empty());
            assert!(f.queued().is_empty(), "{log}");
            if *args != ["--method", "squash"] {
                assert_eq!(f.landed(), [1, 2, 3], "{log}");
            }
            assert_ne!(f.main(), main);
        }
    }
}

/// The verdict of a test that ends in the pause counts if it is a failure.
#[test]
fn a_batch_that_fails_in_a_pause_is_split_or_sent_back() {
    for parallel in ["1", "2"] {
        let args = ["--parallel", parallel, "--retries", "0"];
        let f = Fixture::new(&format!("bad-{parallel}"), &["bad.txt"]);
        f.pause_later("pause-in-test", "");
        let (code, log) = f.run(&args);
        assert_eq!(code, Some(0), "{log}");
        assert!(log.contains("ejected #1"), "{log}");
        assert!(log.contains(PAUSED), "{log}");
        assert!(f.queued().is_empty());

        let f = Fixture::new(&format!("split-{parallel}"), &["a.txt", "bad.txt"]);
        let main = f.main();
        f.pause_later("pause-in-test", "");
        let (code, log) = f.run(&args);
        assert_eq!(code, Some(0), "{log}");
        assert!(log.contains("bisecting [1] | [2]"), "{log}");
        assert_eq!((f.runs().len(), f.queued()), (1, vec![1, 2]), "{log}");
        assert_eq!(f.main(), main);
    }
}

#[test]
fn drain_lands_what_was_queued_and_nothing_else() {
    for parallel in ["1", "2"] {
        let f = Fixture::new(&format!("drain-{parallel}"), &["a.txt", "b.txt", "c.txt"]);
        let said = f.pause(&["--drain"]);
        assert!(said.starts_with("the queue is paused for new pull requests by alice"), "{said}");
        // New: another PR, an urgent one that touches what #1 does, and a new
        // head of #2.
        f.enqueue(4, "d.txt", &[]);
        f.enqueue(5, "a.txt", &["--front"]);
        f.enqueue(2, "b2.txt", &[]);
        // Said again, it lets in no more.
        f.pause(&["--drain"]);
        let status = f.status();
        assert_eq!(status["pause"]["drain"], json!([1, 2, 3]));
        assert_eq!(status["next_batch"], json!([1, 3]));
        assert!(f.queue(&["status", "--pr", "1"]).contains("\nDraining: paused for new"));
        assert!(f.queue(&["status", "--pr", "2"]).contains("\nPaused: by alice"));

        let args = ["--parallel", parallel];
        let (code, log) = f.run(&args);
        assert_eq!(code, Some(0), "{log}");
        assert_eq!(f.landed(), [1, 3], "{log}");
        assert_eq!(f.queued(), [5, 4, 2], "{log}");
        assert!(log.contains("3 pull requests still queued, waiting\n"), "{log}");
        assert!(log.contains("the queue is paused for new pull requests"), "{log}");
        f.runs();
        assert_eq!(f.run(&args).0, Some(0));
        assert!(f.runs().is_empty());

        // From draining to a full stop, and on.
        f.pause(&[]);
        assert_eq!(f.status()["pause"]["drain"], Value::Null);
        f.queue(&["resume"]);
        let (_, log) = f.run(&args);
        // #5 conflicts with #1, which landed before it.
        assert!(log.contains("ejected #5"), "{log}");
        assert_eq!(f.landed(), [1, 3, 4, 2], "{log}");
    }
}

/// A drain that comes while its batch is tested or pushed doesn't stop it, but
/// a PR that was taken out before the drain no longer lands with it.
#[test]
fn a_drain_during_a_batch_lets_it_land() {
    for moment in ["pause-in-test", "pause-in-push"] {
        for args in [&[][..], &["--record"], &["--method", "squash"]] {
            let f = Fixture::new(&format!("drain-{moment}-{}", args.len()), &["a.txt", "b.txt"]);
            f.pause_later(moment, "--drain");
            let (code, log) = f.run(args);
            assert_eq!(code, Some(0), "{log}");
            assert!(f.queued().is_empty(), "{args:?} {moment}: {log}");
            assert!(log.contains("landed #1 #2"), "{args:?} {moment}: {log}");
        }
    }
    let f = Fixture::new("drain-left", &["a.txt", "b.txt"]);
    f.pause_later("pause-in-test", "--drain");
    let leave = r#"cd "$DIR/dev" && "$YONK" queue --remote origin dequeue --pr 2 && cd - || exit 9"#;
    let test = format!("[ ! -e \"$DIR/pause-in-test\" ] || {{ {leave}; }}\n{TEST}");
    let mut cmd = f.command(YONK, "runner");
    cmd.args(["queue", "--remote", "origin", "run", "--test-cmd", &test]);
    let log = text(&cmd.output().unwrap());
    assert!(log.contains("not landed: the queue is paused for new"), "{log}");
    assert_eq!(f.landed(), [1], "{log}");
}

/// Without `--remote`: the same on the refs of one repository.
#[test]
fn a_local_queue_can_be_paused() {
    let f = Fixture::new("local", &[]);
    let queue = |args: &[&str]| {
        let mut cmd = f.command(YONK, "dev");
        let out = cmd.arg("queue").args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        text(&out)
    };
    f.git("dev", &["checkout", "-q", "-b", "pr1"]);
    f.git("dev", &["commit", "-q", "--allow-empty", "-m", "one"]);
    queue(&["enqueue", "--pr", "1"]);
    f.git("dev", &["config", "user.name", "Carol"]);
    let main = f.git("dev", &["rev-parse", "main"]);
    let pause = r#"cd "$DIR/dev" && "$YONK" queue pause --reason "a
b""#;
    let log = queue(&["run", "--test-cmd", pause]);
    assert!(log.contains("the queue is paused by Carol since 20"), "{log}");
    assert!(log.contains(" UTC: a b\n"), "one line: {log}");
    assert_eq!(f.git("dev", &["rev-parse", "main"]), main);
    queue(&["resume"]);
    let log = queue(&["run", "--test-cmd", "true"]);
    assert!(log.contains("landed #1"), "{log}");
    assert_ne!(f.git("dev", &["rev-parse", "main"]), main);
}

#[test]
fn a_blank_reason_pauses_nothing() {
    let f = Fixture::new("blank", &["a.txt"]);
    for args in [&["pause"][..], &["pause", "--reason", " \n"]] {
        let out = f.try_queue(args);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    }
    assert_eq!(f.status()["pause"], Value::Null);
}

/// A server that can't push atomically still gets its landings, and a pause
/// that is set before the push still stops them.
#[test]
fn a_server_without_atomic_pushes_works_too() {
    let f = Fixture::new("not-atomic", &["a.txt"]);
    f.git("remote.git", &["config", "receive.advertiseAtomic", "false"]);
    let main = f.main();
    f.pause_later("pause-in-test", "");
    let (code, log) = f.run(&[]);
    assert_eq!((code, f.main()), (Some(0), main), "{log}");
    f.queue(&["resume"]);
    let (code, log) = f.run(&[]);
    assert_eq!(code, Some(0), "{log}");
    assert_eq!(f.landed(), [1], "{log}");
}
