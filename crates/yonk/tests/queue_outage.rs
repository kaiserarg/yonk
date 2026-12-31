//! `yonk queue run` while the tests can't run (exit code 75) or are set up
//! wrong (78): the real `yonk` on a local repository. No network.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

/// A test command that can't test while `$DIR/down` exists, and counts its
/// runs in `$DIR/runs`.
const TEST: &str = r#"echo run >> "$DIR/runs"
if [ -e "$DIR/down" ]; then echo starting; echo "GitHub gave no answer"; exit 75; fi
test ! -e bad.txt"#;

struct Fixture {
    tmp: TempDir,
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

impl Fixture {
    /// A queue of one pull request per file, 1 for the first, on `main`.
    fn new(name: &str, files: &[&str]) -> Fixture {
        let f = Fixture {
            tmp: TempDir::new(&format!("queue-outage-{name}")),
        };
        std::fs::create_dir(f.repo()).unwrap();
        f.git(&["init", "-q", "-b", "main"]);
        f.commit("base.txt");
        for (i, file) in files.iter().enumerate() {
            let pr = (i + 1).to_string();
            f.git(&["checkout", "-q", "--detach", "main"]);
            f.commit(file);
            let out = f.queue(&["enqueue", "--pr", &pr]);
            assert!(out.status.success(), "{}", text(&out));
        }
        f.down(true);
        f
    }

    fn repo(&self) -> PathBuf {
        self.tmp.join("repo")
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(self.repo())
            .env("HOME", self.tmp.path())
            .env("DIR", self.tmp.path())
            .env("YONK_QUEUE_OUTAGE_WAIT", "0")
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

    fn git(&self, args: &[&str]) -> String {
        let out = self.command("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, file: &str) {
        std::fs::write(self.repo().join(file), "x\n").unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", file]);
    }

    fn queue(&self, args: &[&str]) -> Output {
        let mut cmd = self.command(env!("CARGO_BIN_EXE_yonk"));
        cmd.arg("queue").args(args).output().unwrap()
    }

    fn down(&self, down: bool) {
        let mark = self.tmp.join("down");
        match down {
            true => std::fs::write(mark, "").unwrap(),
            false => std::fs::remove_file(mark).unwrap(),
        }
    }

    /// `yonk queue run` with [`TEST`]: its exit code and what it printed.
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let out = self.queue(&[&["run", "--test-cmd", TEST], args].concat());
        (out.status.code(), text(&out))
    }

    /// How often the test command ran since the last time.
    fn runs(&self) -> usize {
        let path = self.tmp.join("runs");
        let runs = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        runs.lines().count()
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.queue(&[args, &["--json"]].concat());
        assert!(out.status.success(), "{}", text(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The numbers of the queued pull requests.
    fn queued(&self) -> Vec<u64> {
        let status = self.json(&["status"]);
        let entries = status["entries"].as_array().unwrap();
        entries.iter().map(|e| e["pr"].as_u64().unwrap()).collect()
    }
}

#[test]
fn an_outage_keeps_the_queue_and_the_next_run_goes_on() {
    for parallel in ["1", "2"] {
        let f = Fixture::new(&format!("keeps-{parallel}"), &["a.txt", "bad.txt", "c.txt"]);
        let args = ["--max-batch", "2", "--parallel", parallel];
        let (main, before) = (f.git(&["rev-parse", "main"]), f.json(&["status"]));
        let (code, log) = f.run(&args);
        assert_eq!(code, Some(4), "{log}");
        if parallel == "1" {
            assert_eq!(f.runs(), 3, "{log}");
        }
        assert_eq!(log.matches("; trying again in 0 s").count(), 2, "{log}");
        let last = "stopped after 3 tries: the test command could not test (exit code 75): \
                    GitHub gave no answer; nobody was sent back";
        assert!(log.contains(last), "{log}");
        assert_eq!(f.git(&["rev-parse", "main"]), main);

        let status = f.json(&["status"]);
        for key in ["entries", "splits", "log", "next_batch"] {
            assert_eq!(status[key], before[key], "{key}");
        }
        let since = status["outage"]["since"].as_u64().unwrap();
        let reason = status["outage"]["reason"].as_str().unwrap();
        assert!(reason.ends_with("GitHub gave no answer"), "{reason}");
        for args in [&["status"][..], &["status", "--pr", "3"]] {
            let said = text(&f.queue(args));
            assert!(
                said.contains("waiting: CI could not be reached since 20"),
                "{said}"
            );
        }
        // Not a failure, and not one of `sent_back`.
        let stats = f.json(&["stats"]);
        assert_eq!(stats["could_not_test"], 3, "{stats}");
        assert_eq!(stats["sent_back"]["total"], 0, "{stats}");
        assert!(text(&f.queue(&["stats"])).contains("tries without CI           3\n"));

        // Another run in the same outage: it began when it began.
        let (code, log) = f.run(&args);
        assert_eq!(code, Some(4), "{log}");
        assert_eq!(f.json(&["status"])["outage"]["since"], since);

        // CI is back: the good ones land, the bad one alone is sent back.
        f.down(false);
        let (code, log) = f.run(&args);
        assert_eq!(code, Some(0), "{log}");
        assert!(log.contains("ejected #2"), "{log}");
        assert!(f.queued().is_empty());
        let files = f.git(&["ls-tree", "--name-only", "main"]);
        assert_eq!(files, "a.txt\nbase.txt\nc.txt");
        // Whoever is queued next doesn't wait for an outage that is over.
        f.git(&["checkout", "-q", "--detach", "main"]);
        f.commit("d.txt");
        f.queue(&["enqueue", "--pr", "4"]);
        assert!(f.json(&["status"])["outage"].is_null());
    }
}

/// CI comes back between two tries, or goes away when only main is left to
/// test: a step that could not test doesn't count either.
#[test]
fn a_short_outage_is_waited_out_in_one_run() {
    let f = Fixture::new("short", &["bad.txt"]);
    let test = r#"echo run >> "$DIR/runs"
case $(wc -l < "$DIR/runs") in *1|*3) exit 75 ;; esac
test ! -e bad.txt"#;
    // No CI; the PR fails; main can't be tested; the PR fails; main passes.
    let args = ["run", "--once", "--retries", "0", "--test-cmd", test];
    let out = f.queue(&args);
    let log = text(&out);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert_eq!(f.runs(), 5, "{log}");
    assert!(log.contains("it printed nothing; trying again"), "{log}");
    assert_eq!(log.matches("ejected #1").count(), 1, "{log}");
}

#[test]
fn the_quick_check_can_also_not_test() {
    let f = Fixture::new("quick", &["a.txt", "b.txt"]);
    let (code, log) = f.run(&["--quick-cmd", "echo offline; exit 75"]);
    assert_eq!(code, Some(4), "{log}");
    let reason = "the quick check could not test (exit code 75): offline";
    assert!(log.contains(reason), "{log}");
    assert_eq!((f.runs(), f.queued()), (0, vec![1, 2]));
}

#[test]
fn a_wrong_setup_stops_the_run_at_once() {
    for parallel in ["1", "2"] {
        let f = Fixture::new(&format!("setup-{parallel}"), &["a.txt"]);
        let test = r#"echo run >> "$DIR/runs"; echo "no workflow ci.yml"; exit 78"#;
        let out = f.queue(&["run", "--parallel", parallel, "--test-cmd", test]);
        let log = text(&out);
        assert_eq!(out.status.code(), Some(2), "{log}");
        assert!(log.contains("set up wrong (exit code 78)"), "{log}");
        assert!(log.contains("nobody is sent back: no workflow ci.yml"));
        assert_eq!((f.runs(), f.queued()), (1, vec![1]));
        assert!(f.json(&["status"])["outage"].is_null());
    }
}

#[test]
fn a_trial_waits_too_but_writes_nothing() {
    let f = Fixture::new("trial", &["a.txt", "b.txt"]);
    f.down(false);
    let before = f.git(&["rev-parse", "refs/yonk/queue", "main"]);
    // The second batch can't be tested the first time.
    let test = r#"echo run >> "$DIR/runs"
case $(wc -l < "$DIR/runs") in *2) exit 75 ;; esac"#;
    let args = ["run", "--watch-only", "--max-batch", "1", "--test-cmd"];
    let out = f.queue(&[&args[..], &[test]].concat());
    let log = text(&out);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert_eq!(f.runs(), 3, "{log}");
    assert_eq!(log.matches("would land #1").count(), 1, "{log}");
    assert_eq!(log.matches("would land #2").count(), 1, "{log}");
    assert!(log.contains("trial: the test command could not"), "{log}");
    assert_eq!(f.git(&["rev-parse", "refs/yonk/queue", "main"]), before);
}

/// When the server is down, the queue on it can't be read or written either.
#[test]
fn a_queue_that_cannot_be_read_during_an_outage_is_part_of_it() {
    let f = Fixture::new("remote", &["a.txt"]);
    let bare = f.tmp.join("origin.git");
    let url = bare.to_str().unwrap();
    f.git(&["clone", "-q", "--bare", ".", url]);
    f.git(&["push", "-q", url, "refs/yonk/queue"]);
    f.git(&["remote", "add", "origin", url]);
    let test = r#"mv "$DIR/origin.git" "$DIR/gone"; echo offline; exit 75"#;
    let out = f.queue(&["--remote", "origin", "run", "--test-cmd", test]);
    let log = text(&out);
    assert_eq!(out.status.code(), Some(4), "{log}");
    assert!(log.contains("the queue can't be read"), "{log}");
    std::fs::rename(f.tmp.join("gone"), &bare).unwrap();
    f.down(false);
    let args = ["--remote", "origin", "run", "--test-cmd", "true"];
    assert!(text(&f.queue(&args)).contains("landed #1"));
}
