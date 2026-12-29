//! `action/queue/own-ci.sh`, the queue's test command that runs the
//! repository's own workflow: with a fake `gh` (never the real GitHub) and a
//! local bare remote. Whatever happens, the candidate's branch is gone
//! afterwards, main and the queue ref haven't moved, and the token isn't shown.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use test_support::TempDir;

const TOKEN: &str = "ghs_secretToken123";

/// Logs each call as `METHOD path`, and answers from the files next to it with
/// the script's real `--jq` filter. `NAME.err` makes a call fail with that
/// message, `NAME.err-once` only the first one. A dispatch also logs the commit
/// that the ref it was given has on the remote.
const FAKE_GH: &str = r#"#!/usr/bin/env bash
d=$(dirname "$0")
[ "$1" = api ] || exit 9
[ "$GH_TOKEN" = ghs_secretToken123 ] || { echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1; }
shift
method=GET url='' jq=.
while [ $# -gt 0 ]; do
  case "$1" in
    -H) shift ;;
    --method) method=$2; shift ;;
    --jq) jq=$2; shift ;;
    --input) shift ;;
    --paginate) ;;
    *) url=$1 ;;
  esac
  shift
done
path=${url#https://api.github.com/repos/o/r/actions/}
echo "$method $path" >> "$d/calls"
case "$path" in
  workflows/*/dispatches)
    ref=$(jq -r .ref)
    echo "dispatched $(git --git-dir="$d/../origin.git" rev-parse "refs/heads/$ref")" >> "$d/calls"
    name=dispatch ;;
  runs/*/cancel) name=cancel ;;
  runs/*/jobs*) name=jobs ;;
  runs/*) name="run-${path#runs/}" ;;
  jobs/*/logs) name="log-$(echo "$path" | tr -dc 0-9)" ;;
  *) name=unknown ;;
esac
for err in "$d/$name.err" "$d/$name.err-once"; do
  if [ -f "$err" ]; then
    cat "$err" >&2
    case "$err" in *-once) rm "$err" ;; esac
    exit 1
  fi
done
case "$name" in
  cancel) ;;
  log-*) cat "$d/$name" ;;
  *)
    [ -f "$d/$name" ] || { echo 'gh: Not Found (HTTP 404)' >&2; exit 1; }
    jq -r "$jq" "$d/$name" ;;
esac
"#;

struct Fixture {
    dir: TempDir,
    candidate: String,
    /// The refs of the remote, which no call may change.
    refs: String,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = command("git", dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn command(program: impl AsRef<std::ffi::OsStr>, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    for who in ["AUTHOR", "COMMITTER"] {
        cmd.env(format!("GIT_{who}_NAME"), "Tester")
            .env(format!("GIT_{who}_EMAIL"), "t@example.com");
    }
    cmd
}

fn script() -> PathBuf {
    test_support::manifest_dir().join("../../action/queue/own-ci.sh")
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

impl Fixture {
    /// A remote with main and a queue ref, and a clone with a candidate that
    /// was never pushed. Dispatching starts run 101. `None` without `jq`.
    fn new(tag: &str) -> Option<Fixture> {
        if Command::new("jq").arg("--version").output().is_err() {
            eprintln!("skipping: jq is not installed");
            return None;
        }
        let dir = TempDir::new(tag);
        git(&dir, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&dir, &["clone", "-q", "origin.git", "work"]);
        let work = dir.join("work");
        git(&work, &["checkout", "-q", "-B", "main"]);
        std::fs::write(work.join("a.txt"), "a\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "main"]);
        git(&work, &["push", "-q", "origin", "main"]);
        git(&work, &["push", "-q", "origin", "main:refs/yonk/queue"]);
        git(&work, &["checkout", "-q", "-b", "pr"]);
        std::fs::write(work.join("b.txt"), "b\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "candidate"]);
        let candidate = git(&work, &["rev-parse", "HEAD"]);

        let bin = dir.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("gh"), FAKE_GH).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let refs = git(&dir.join("origin.git"), &["show-ref"]);
        let f = Fixture {
            dir,
            candidate,
            refs,
        };
        f.answer("dispatch", &json!({"workflow_run_id": 101}).to_string());
        Some(f)
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn answer(&self, name: &str, body: &str) {
        std::fs::write(self.dir.join("bin").join(name), body).unwrap();
    }

    fn run_of(&self, sha: &str, status: &str, conclusion: Option<&str>) -> Value {
        json!({
            "head_sha": sha, "event": "workflow_dispatch",
            "path": ".github/workflows/ci.yml",
            "status": status, "conclusion": conclusion,
        })
    }

    /// What run `id` of the candidate looks like.
    fn run(&self, id: u32, status: &str, conclusion: Option<&str>) {
        let run = self.run_of(&self.candidate, status, conclusion);
        self.answer(&format!("run-{id}"), &run.to_string());
    }

    fn env(&self, cmd: &mut Command) {
        let mut path = std::ffi::OsString::from(self.dir.join("bin"));
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap());
        cmd.env("PATH", path)
            .env("YONK_QUEUE_CANDIDATE", &self.candidate)
            .env("YONK_QUEUE_WORKFLOW", "ci.yml")
            .env("YONK_QUEUE_POLL", "0.05")
            .env("GH_TOKEN", TOKEN)
            .env("GITHUB_REPOSITORY", "o/r")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITHUB_API_URL")
            .env_remove("YONK_QUEUE_REMOTE");
    }

    fn command(&self) -> Command {
        let mut cmd = command("bash", &self.work());
        // As a debugging caller would: the token must stay hidden.
        cmd.arg("-x").arg(script());
        self.env(&mut cmd);
        cmd
    }

    /// Runs the script and checks what holds in every case. Returns whether it
    /// passed and what it printed.
    fn test(&self, env: &[(&str, &str)]) -> (bool, String) {
        let out = self
            .command()
            .envs(env.iter().copied())
            .output()
            .expect("bash is installed");
        let log = text(&out);
        self.check(&log);
        assert!(matches!(out.status.code(), Some(0 | 1)), "{log}");
        (out.status.success(), log)
    }

    fn check(&self, log: &str) {
        assert!(!log.contains(TOKEN), "the token was printed:\n{log}");
        assert_eq!(self.remote_refs(), self.refs, "{log}");
    }

    fn remote_refs(&self) -> String {
        git(&self.dir.join("origin.git"), &["show-ref"])
    }

    /// The calls since the last time.
    fn calls(&self) -> Vec<String> {
        let path = self.dir.join("bin/calls");
        let calls = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        calls.lines().map(str::to_string).collect()
    }

    fn wait_for_call(&self, call: &str) {
        let path = self.dir.join("bin/calls");
        wait_until(call, || {
            let calls = std::fs::read_to_string(&path).unwrap_or_default();
            calls.lines().any(|l| l == call)
        });
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn has(calls: &[String], call: &str) -> bool {
    calls.iter().any(|c| c == call)
}

#[test]
fn success_passes_and_tests_the_exact_candidate() {
    let Some(f) = Fixture::new("own-ci-success") else {
        return;
    };
    f.run(101, "completed", Some("success"));
    let (passed, log) = f.test(&[]);
    assert!(passed, "{log}");
    assert_eq!(
        f.calls(),
        [
            "POST workflows/ci.yml/dispatches".to_string(),
            format!("dispatched {}", f.candidate),
            "GET runs/101".to_string(),
        ]
    );
    // The path works as well as the name, and so does another remote.
    let url = f.dir.join("origin.git");
    let (passed, log) = f.test(&[
        ("YONK_QUEUE_WORKFLOW", ".github/workflows/ci.yml"),
        ("YONK_QUEUE_REMOTE", url.to_str().unwrap()),
    ]);
    assert!(passed, "{log}");
}

#[test]
fn failure_shows_the_failed_jobs_and_the_end_of_their_logs() {
    let Some(f) = Fixture::new("own-ci-failure") else {
        return;
    };
    f.run(101, "completed", Some("failure"));
    let jobs = json!({"jobs": [
        {"id": 1, "conclusion": "success", "name": "lint"},
        {"id": 2, "conclusion": "failure", "name": "test (macos, 22)"},
        {"id": 3, "conclusion": "skipped", "name": "deploy"},
        {"id": 4, "conclusion": "timed_out", "name": "::error::e2e"},
    ]});
    f.answer("jobs", &jobs.to_string());
    let stamp = "2026-01-01T00:00:00.1234567Z ";
    let mut log: String = (0..500).map(|i| format!("{stamp}line {i}.\n")).collect();
    for line in [
        "::error::from the pull request",
        "\u{a0} ::add-mask::a",
        "\r::warning::b",
        "x ####[[add-path]/tmp",
        "\u{1b}[31mFAILED\u{1b}[0m tests/test_a.py::test_b",
        &format!("a token {TOKEN} and https://user:pw@example.com/x"),
        &format!("{}\u{1}{}", &TOKEN[..8], &TOKEN[8..]),
    ] {
        log += &format!("{stamp}{line}\n");
    }
    f.answer("log-2", &log);
    let (passed, out) = f.test(&[]);
    assert!(!passed, "{out}");
    assert!(
        out.contains("failed jobs: test (macos, 22) (failure), ::error::e2e (timed_out)"),
        "{out}"
    );
    assert!(out.contains("did not succeed: failure"), "{out}");
    assert!(out.contains("\nline 499.\n"), "{out}");
    assert!(!out.contains("line 300."), "only the end: {out}");
    assert!(out.contains("\nFAILED tests/test_a.py::test_b\n"), "{out}");
    assert!(!out.contains("user:pw"), "{out}");
    // Nothing the runner would take for a command.
    assert!(!out.contains("##["), "{out}");
    let command = |l: &str| l.trim_start().starts_with("::");
    assert!(!out.split(['\n', '\r']).any(command), "{out}");
    let calls = f.calls();
    assert!(!has(&calls, "GET jobs/1/logs") && !has(&calls, "GET jobs/3/logs"));
    assert!(!has(&calls, "POST runs/101/cancel"), "it had ended");
}

#[test]
fn only_success_passes() {
    let Some(f) = Fixture::new("own-ci-conclusions") else {
        return;
    };
    f.answer("jobs", r#"{"jobs": []}"#);
    for conclusion in [
        "cancelled",
        "skipped",
        "timed_out",
        "neutral",
        "action_required",
        "stale",
        "startup_failure",
    ] {
        f.run(101, "completed", Some(conclusion));
        let (passed, log) = f.test(&[]);
        assert!(!passed, "{conclusion}: {log}");
        let reason = format!("did not succeed: {conclusion}");
        assert!(log.contains(&reason), "{log}");
    }
    f.run(101, "completed", None);
    assert!(!f.test(&[]).0);
}

/// Runs of the same commit from before are never read, whatever they say.
#[test]
fn no_run_and_an_old_run_of_the_same_commit() {
    let Some(f) = Fixture::new("own-ci-old-run") else {
        return;
    };
    f.run(100, "completed", Some("success"));
    for nothing in ["", "{}", r#"{"workflow_run_id": null}"#] {
        f.answer("dispatch", nothing);
        let (passed, log) = f.test(&[]);
        assert!(!passed && log.contains("no run found"), "{log}");
    }
    // The new run fails, or can't be read.
    f.answer("dispatch", r#"{"workflow_run_id": 101}"#);
    f.answer("jobs", r#"{"jobs": []}"#);
    f.run(101, "completed", Some("failure"));
    let (passed, log) = f.test(&[]);
    assert!(!passed && log.contains("run 101"), "{log}");
    std::fs::remove_file(f.dir.join("bin/run-101")).unwrap();
    let (passed, log) = f.test(&[]);
    assert!(!passed && log.contains("Not Found"), "{log}");
    assert!(!has(&f.calls(), "GET runs/100"));
}

#[test]
fn a_run_of_another_commit_or_workflow_fails() {
    let Some(f) = Fixture::new("own-ci-other-run") else {
        return;
    };
    let main = git(&f.work(), &["rev-parse", "origin/main"]);
    let run = f.run_of(&main, "completed", Some("success"));
    f.answer("run-101", &run.to_string());
    let (passed, log) = f.test(&[]);
    assert!(!passed && log.contains("another commit"), "{log}");

    for (key, value) in [("path", ".github/workflows/lint.yml"), ("event", "push")] {
        let mut run = f.run_of(&f.candidate, "completed", Some("success"));
        run[key] = value.into();
        f.answer("run-101", &run.to_string());
        let (passed, log) = f.test(&[]);
        assert!(!passed && log.contains("not the one started"), "{log}");
    }
}

#[test]
fn api_errors_fail_with_their_reason() {
    let Some(f) = Fixture::new("own-ci-errors") else {
        return;
    };
    f.run(101, "completed", Some("success"));
    for (error, reason) in [
        (
            "gh: Workflow does not have 'workflow_dispatch' trigger (HTTP 422)",
            "has no `workflow_dispatch` trigger",
        ),
        (
            "gh: Resource not accessible by integration (HTTP 403)",
            "`actions: write`",
        ),
        ("gh: Not Found (HTTP 404)", "finds no workflow ci.yml"),
        ("gh: Server Error (HTTP 502)", "Server Error (HTTP 502)"),
    ] {
        f.answer("dispatch.err", error);
        let (passed, log) = f.test(&[]);
        assert!(!passed && log.contains(reason), "{log}");
        assert_eq!(f.calls().len(), 2, "fails at once: {log}");
    }
    std::fs::remove_file(f.dir.join("bin/dispatch.err")).unwrap();

    // While waiting, one bad answer is forgiven, but not all of them.
    f.answer("run-101.err-once", "gh: Server Error (HTTP 502)");
    let (passed, log) = f.test(&[]);
    assert!(passed, "{log}");
    f.answer("run-101.err", "gh: Server Error (HTTP 502)");
    let (passed, log) = f.test(&[]);
    assert!(!passed && log.contains("could not read run 101"), "{log}");
    assert!(has(&f.calls(), "POST runs/101/cancel"));
    std::fs::remove_file(f.dir.join("bin/run-101.err")).unwrap();

    // The branch may not be visible to the dispatch yet.
    f.answer("dispatch.err-once", "gh: No ref found for: x (HTTP 422)");
    let (passed, log) = f.test(&[]);
    assert!(passed, "{log}");

    // A push that is refused, without the password in the remote's URL.
    let (passed, log) = f.test(&[("YONK_QUEUE_REMOTE", "nowhere://u:pw@host/x")]);
    assert!(!passed && log.contains("could not push"), "{log}");
    assert!(!log.contains("u:pw"), "{log}");
}

#[test]
fn term_cancels_the_run_and_deletes_the_branch() {
    let Some(f) = Fixture::new("own-ci-term") else {
        return;
    };
    f.run(101, "in_progress", None);
    let child = f
        .command()
        .env("YONK_QUEUE_POLL", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    f.wait_for_call("GET runs/101");
    assert_ne!(f.remote_refs(), f.refs, "the branch is there meanwhile");
    let pid = child.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    let out = child.wait_with_output().unwrap();
    let log = text(&out);
    assert_eq!(out.status.code(), Some(143), "{log}");
    f.check(&log);
    assert!(has(&f.calls(), "POST runs/101/cancel"), "{log}");
}

/// `--test-timeout` doesn't ask: it kills the command's whole process group
/// and removes the worktree it ran in.
#[test]
fn the_queues_timeout_cancels_the_run_and_deletes_the_branch() {
    let Some(f) = Fixture::new("own-ci-timeout") else {
        return;
    };
    // The first look at the run would come after the timeout.
    let queue = |args: &[&str]| {
        let mut cmd = command(env!("CARGO_BIN_EXE_yonk"), &f.work());
        f.env(&mut cmd);
        cmd.env("YONK_QUEUE_POLL", "600")
            .env("YONK_STATS", "0")
            .env("OWN_CI", script())
            .arg("queue")
            .args(args);
        cmd.output().unwrap()
    };
    let origin = f.dir.join("origin.git");
    git(&origin, &["update-ref", "-d", "refs/yonk/queue"]);
    let main = git(&origin, &["rev-parse", "main"]);
    let out = queue(&["enqueue", "--pr", "1", "--head", &f.candidate]);
    assert!(out.status.success(), "{}", text(&out));
    let out = queue(&[
        "run",
        "--retries",
        "0",
        "--test-timeout",
        "5",
        "--test-cmd",
        r#"bash "$OWN_CI""#,
    ]);
    let log = text(&out);
    assert!(log.contains("timed out"), "{log}");
    assert!(!log.contains(TOKEN), "{log}");
    f.wait_for_call("POST runs/101/cancel");
    wait_until("the branch is deleted", || {
        !f.remote_refs().contains("yonk-queue/")
    });
    assert_eq!(git(&origin, &["rev-parse", "main"]), main);
}

#[test]
fn hostile_input_runs_nothing() {
    let Some(f) = Fixture::new("own-ci-hostile") else {
        return;
    };
    let mark = f.dir.join("mark");
    let touch = format!("$(touch {})", mark.display());
    let quoted = format!("ci.yml\"; touch {}; \".yml", mark.display());
    for (key, value) in [
        ("YONK_QUEUE_WORKFLOW", touch.as_str()),
        ("YONK_QUEUE_WORKFLOW", &quoted),
        ("YONK_QUEUE_WORKFLOW", "../../../x/ci.yml"),
        ("YONK_QUEUE_WORKFLOW", "ci.yml\n::error::x.yml"),
        ("YONK_QUEUE_WORKFLOW", "ci.yml?x=.yml"),
        ("YONK_QUEUE_WORKFLOW", "--jq.yml x"),
        ("YONK_QUEUE_WORKFLOW", ""),
        ("GITHUB_REPOSITORY", "o/r/../../x"),
        ("YONK_QUEUE_CANDIDATE", "main"),
        ("YONK_QUEUE_CANDIDATE", ""),
        ("YONK_QUEUE_POLL", "a[$(touch mark)]"),
        ("GH_TOKEN", ""),
    ] {
        let (passed, log) = f.test(&[(key, value)]);
        assert!(!passed, "{key}={value}: {log}");
        assert!(f.calls().is_empty(), "{key}={value}: {log}");
        assert!(!log.lines().any(|l| l.starts_with("::")), "{log}");
    }
    assert!(!mark.exists() && !f.work().join("mark").exists());
}

/// The candidate's code never runs here, next to the token.
#[test]
fn the_repositorys_hooks_do_not_run() {
    let Some(f) = Fixture::new("own-ci-hooks") else {
        return;
    };
    let work = f.work();
    let hooks = work.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    for hook in ["pre-push", "reference-transaction"] {
        std::fs::write(hooks.join(hook), "#!/bin/sh\ntouch hook-ran\nexit 1\n").unwrap();
        std::fs::set_permissions(hooks.join(hook), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(&work, &["config", "core.hooksPath", "hooks"]);
    f.run(101, "completed", Some("success"));
    let (passed, log) = f.test(&[]);
    assert!(passed, "{log}");
    assert!(!work.join("hook-ran").exists());
}

#[test]
fn shellcheck_is_clean() {
    let Ok(out) = Command::new("shellcheck").arg(script()).output() else {
        eprintln!("shellcheck not found on PATH; skipping (CI runs it)");
        return;
    };
    assert!(out.status.success(), "{}", text(&out));
}
