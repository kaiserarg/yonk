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
/// Could not test: the queue waits and tries again.
const NO_CI: i32 = 75;
/// Set up wrong: the queue stops.
const BAD_SETUP: i32 = 78;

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
    body=$(cat)
    echo "$body" > "$d/body"
    ref=$(jq -r .ref <<<"$body")
    echo "dispatched $(git --git-dir="$d/../origin.git" rev-parse "refs/heads/$ref")" >> "$d/calls"
    name=dispatch ;;
  runs/*/cancel) name=cancel ;;
  runs/*/jobs*) name=jobs ;;
  runs/*) name="run-${path#runs/}" ;;
  *check-runs/*/annotations) name=annotations ;;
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
        let (code, log) = self.ends(env);
        (code == 0, log)
    }

    /// The same, with the exit code. For 75 and 78, the last line says why.
    fn ends(&self, env: &[(&str, &str)]) -> (i32, String) {
        let out = self
            .command()
            .envs(env.iter().copied())
            .output()
            .expect("bash is installed");
        let log = text(&out);
        self.check(&log);
        let code = out.status.code().unwrap_or(-1);
        assert!(matches!(code, 0 | 1 | NO_CI | BAD_SETUP), "{code}: {log}");
        if code > 1 {
            let last = String::from_utf8_lossy(&out.stdout);
            let last = last.lines().last().unwrap_or_default();
            assert!(last.starts_with("own-ci: "), "{log}");
        }
        (code, log)
    }

    /// Commits a change to the workflow on the candidate, as a pull request
    /// would, and returns the environment the queue gives a batch with it.
    fn change_workflow(&mut self) -> [(&'static str, String); 2] {
        let work = self.work();
        std::fs::create_dir_all(work.join(".github/workflows")).unwrap();
        std::fs::write(work.join(".github/workflows/ci.yml"), "on: [\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "ci"]);
        self.candidate = git(&work, &["rev-parse", "HEAD"]);
        let base = git(&work, &["rev-parse", "origin/main"]);
        [("YONK_QUEUE_BASE", base), ("YONK_QUEUE_PRS", "1".into())]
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
        ":\0:error::c",
        "#\0#[error]d",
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

/// With `YONK_QUEUE_WHOLE_LOGS=1`, whatever is missing is said.
#[test]
fn whole_logs_are_printed_from_their_start_or_called_incomplete() {
    let Some(f) = Fixture::new("own-ci-whole") else {
        return;
    };
    f.run(101, "completed", Some("failure"));
    let whole = [("YONK_QUEUE_WHOLE_LOGS", "1")];
    let jobs = |conclusion: &str| {
        let job = json!({"id": 2, "conclusion": conclusion, "name": "unit"});
        f.answer("jobs", &json!({ "jobs": [job] }).to_string());
    };
    let stamp = "2026-01-01T00:00:00.1234567Z ";
    let log: String = (0..500).map(|i| format!("{stamp}line {i}.\n")).collect();
    f.answer("log-2", &(log + stamp + "a token " + TOKEN + "\n"));
    jobs("failure");
    let (code, out) = f.ends(&whole);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("\nline 0.\n") && out.contains("\nline 499.\n"), "{out}");
    assert!(!out.contains("own-ci: incomplete"), "{out}");
    // By default only the end, and not a word about the rest.
    let (_, out) = f.ends(&[]);
    assert!(!out.contains("line 300.") && !out.contains("incomplete"), "{out}");

    for conclusion in ["cancelled", "timed_out"] {
        jobs(conclusion);
        let (_, out) = f.ends(&whole);
        let want = format!("\nown-ci: incomplete: unit did not run to its end ({conclusion})\n");
        assert!(out.contains(&want), "{out}");
    }
    jobs("failure");
    f.answer("log-2", "");
    let (_, out) = f.ends(&whole);
    assert!(out.contains("incomplete: the log of unit is empty"), "{out}");
    f.answer("log-2.err", "gh: Gone (HTTP 410)");
    let (_, out) = f.ends(&whole);
    assert!(out.contains("incomplete: the log of unit could not be read"), "{out}");
    f.answer("jobs.err", "gh: Server Error (HTTP 502)");
    let (_, out) = f.ends(&whole);
    assert!(out.contains("incomplete: the jobs are not known"), "{out}");

    // A run that failed without a failed job.
    std::fs::remove_file(f.dir.join("bin/jobs.err")).unwrap();
    f.answer("jobs", r#"{"jobs": []}"#);
    let (_, out) = f.ends(&whole);
    assert!(out.contains("incomplete: no failed job was found"), "{out}");

    // 50 logs are read.
    let many = |n: u32| {
        let job = |i| json!({"id": i, "conclusion": "failure", "name": format!("job-{i}")});
        let jobs: Vec<Value> = (1..=n).map(job).collect();
        f.answer("jobs", &json!({ "jobs": jobs }).to_string());
        (1..=n).for_each(|i| f.answer(&format!("log-{i}"), "x\n"));
    };
    std::fs::remove_file(f.dir.join("bin/log-2.err")).unwrap();
    many(50);
    assert!(!f.ends(&whole).1.contains("incomplete"));
    many(51);
    let (_, out) = f.ends(&whole);
    assert!(out.contains("incomplete: the log of job-51 was not read"), "{out}");

    // Too much for the queue to read: the end of the long one, all of the next,
    // and what is missing after both.
    many(2);
    let long = format!("first\n{}last\n", ("x".repeat(99_999) + "\n").repeat(301));
    f.answer("log-1", &long);
    let (_, out) = f.ends(&whole);
    assert!(!out.contains("\nfirst\n") && out.contains("\nlast\n"));
    let (_, rest) = out.split_once("own-ci: job job-2 (failure), its log:\nx\n").unwrap();
    assert!(rest.contains("incomplete: the log of job-1 is too long"), "{rest}");
}

#[test]
fn the_inputs_reach_the_workflow_as_they_are() {
    let Some(f) = Fixture::new("own-ci-inputs") else {
        return;
    };
    f.run(101, "completed", Some("success"));
    let body = || -> Value {
        let body = std::fs::read_to_string(f.dir.join("bin/body")).unwrap();
        serde_json::from_str(&body).expect("one JSON object")
    };
    assert!(f.test(&[]).0);
    assert!(body().get("inputs").is_none(), "{}", body());

    let inputs = json!({"list": "a \"b\" $(touch x) `c` \\ é\nsecond"});
    let file = f.dir.join("inputs.json");
    std::fs::write(&file, inputs.to_string()).unwrap();
    let env = [("YONK_QUEUE_INPUTS", file.to_str().unwrap())];
    assert!(f.test(&env).0);
    assert_eq!(body()["inputs"], inputs);
    assert_eq!(body()["ref"], format!("yonk-queue/{}", f.candidate));
    f.calls();

    // They can't name another branch.
    std::fs::write(&file, r#"{}, "ref": "main", "x": {}"#).unwrap();
    assert!(f.test(&env).0);
    assert_eq!(body()["ref"], format!("yonk-queue/{}", f.candidate));
    f.calls();

    for content in [Some(""), Some("[]"), Some("null"), None] {
        match content {
            Some(content) => std::fs::write(&file, content).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        let (code, log) = f.ends(&env);
        assert_eq!(code, BAD_SETUP, "{content:?}: {log}");
        assert!(f.calls().is_empty(), "{content:?}: nothing was started");
    }
}

#[test]
fn only_success_passes() {
    let Some(f) = Fixture::new("own-ci-conclusions") else {
        return;
    };
    f.answer("jobs", r#"{"jobs": []}"#);
    for (conclusion, want) in [
        ("failure", 1),
        ("timed_out", 1),
        ("skipped", 1),
        ("neutral", 1),
        ("action_required", 1),
        ("stale", 1),
        ("cancelled", NO_CI),
        ("startup_failure", NO_CI),
    ] {
        f.run(101, "completed", Some(conclusion));
        let (code, log) = f.ends(&[]);
        assert_eq!(code, want, "{conclusion}: {log}");
        let reason = format!("did not succeed: {conclusion}");
        assert!(log.contains(&reason), "{log}");
    }
    f.run(101, "completed", None);
    assert!(!f.test(&[]).0);
}

/// GitHub calls a job that ran past its `timeout-minutes` cancelled. That is the
/// pull request's own doing, or it would hold up the queue for good.
#[test]
fn a_job_past_its_time_limit_is_a_failure() {
    let Some(f) = Fixture::new("own-ci-over-time") else {
        return;
    };
    f.run(101, "completed", Some("cancelled"));
    let jobs = json!({"jobs": [{"id": 2, "conclusion": "cancelled", "name": "test"}]});
    f.answer("jobs", &jobs.to_string());
    let says = |message: &str| f.answer("annotations", &json!([{"message": message}]).to_string());
    says("The operation was canceled.");
    assert_eq!(f.ends(&[]).0, NO_CI);
    // No runner took the job: an outage.
    says("The job has exceeded the maximum execution time while awaiting a runner for 24h0m0s");
    assert_eq!(f.ends(&[]).0, NO_CI);
    says("The job running on runner X has exceeded the maximum execution time of 5 minutes.");
    let (code, log) = f.ends(&[]);
    assert_eq!(code, 1, "{log}");
    assert!(log.contains("past its time limit"), "{log}");
    // Without the right to read them, nobody is blamed.
    f.answer("annotations.err", "gh: Resource not accessible (HTTP 403)");
    assert_eq!(f.ends(&[]).0, NO_CI);
}

/// A pull request that breaks the workflow must not hold up the queue, and an
/// innocent one is not blamed for a run that didn't start.
#[test]
fn a_run_that_a_changed_workflow_can_have_stopped_is_a_failure() {
    let Some(mut f) = Fixture::new("own-ci-changed") else {
        return;
    };
    f.run(101, "completed", Some("startup_failure"));
    let base = git(&f.work(), &["rev-parse", "origin/main"]);
    let batch = [("YONK_QUEUE_BASE", &*base), ("YONK_QUEUE_PRS", "1")];
    assert_eq!(f.ends(&batch).0, NO_CI, "it changes no workflow");

    let env = f.change_workflow();
    let batch = [(env[0].0, &*env[0].1), (env[1].0, &*env[1].1)];
    let of_main = [batch[0], ("YONK_QUEUE_PRS", "")];
    f.run(101, "completed", Some("startup_failure"));
    let (code, log) = f.ends(&batch);
    assert_eq!(code, 1, "{log}");
    assert!(log.contains("changes .github/workflows"), "{log}");
    assert_eq!(f.ends(&of_main).0, NO_CI, "main itself");

    f.answer(
        "dispatch.err",
        "gh: Workflow does not have 'workflow_dispatch' trigger (HTTP 422)",
    );
    assert_eq!(f.ends(&batch).0, 1);
    assert_eq!(f.ends(&of_main).0, BAD_SETUP);
    // GitHub being down is never its doing.
    f.answer("dispatch.err", "gh: Server Error (HTTP 502)");
    assert_eq!(f.ends(&batch).0, NO_CI);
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
    for (error, reason, want) in [
        (
            "gh: Workflow does not have 'workflow_dispatch' trigger (HTTP 422)",
            "has no `workflow_dispatch` trigger",
            BAD_SETUP,
        ),
        (
            "gh: Resource not accessible by integration (HTTP 403)",
            "`actions: write`",
            BAD_SETUP,
        ),
        (
            "gh: Not Found (HTTP 404)",
            "finds no workflow ci.yml",
            BAD_SETUP,
        ),
        ("gh: Bad credentials (HTTP 401)", "Bad credentials", BAD_SETUP),
        ("gh: Server Error (HTTP 502)", "Server Error", NO_CI),
        (
            "gh: API rate limit exceeded for installation (HTTP 403)",
            "rate limit",
            NO_CI,
        ),
        (
            "gh: You have exceeded a secondary rate limit (HTTP 429)",
            "rate limit",
            NO_CI,
        ),
        ("error connecting to api.github.com", "connecting", NO_CI),
    ] {
        f.answer("dispatch.err", error);
        let (code, log) = f.ends(&[]);
        assert!(code == want && log.contains(reason), "{code}: {log}");
        assert_eq!(f.calls().len(), 2, "fails at once: {log}");
    }
    std::fs::remove_file(f.dir.join("bin/dispatch.err")).unwrap();

    // While waiting, one bad answer is forgiven, but not all of them.
    f.answer("run-101.err-once", "gh: Server Error (HTTP 502)");
    let (passed, log) = f.test(&[]);
    assert!(passed, "{log}");
    f.answer("run-101.err", "gh: Server Error (HTTP 502)");
    let (code, log) = f.ends(&[]);
    assert_eq!(code, NO_CI, "{log}");
    assert!(log.contains("could not read run 101"), "{log}");
    assert!(has(&f.calls(), "POST runs/101/cancel"));
    std::fs::remove_file(f.dir.join("bin/run-101.err")).unwrap();

    // The branch may not be visible to the dispatch yet.
    f.answer("dispatch.err-once", "gh: No ref found for: x (HTTP 422)");
    let (passed, log) = f.test(&[]);
    assert!(passed, "{log}");

    // A push that is refused, without the password in the remote's URL.
    let (code, log) = f.ends(&[("YONK_QUEUE_REMOTE", "nowhere://u:pw@host/x")]);
    assert_eq!(code, NO_CI, "{log}");
    assert!(log.contains("could not push"), "{log}");
    assert!(!log.contains("u:pw"), "{log}");
}

/// The remote refuses the push itself, with GitHub's words.
#[test]
fn a_refused_push_names_the_permission_or_the_changed_workflow() {
    let Some(mut f) = Fixture::new("own-ci-refused") else {
        return;
    };
    let hook = f.dir.join("origin.git/hooks/pre-receive");
    let refuse = |why: &str| {
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\necho '{why}' >&2\nexit 1\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    refuse("Permission to o/r.git denied to github-actions[bot].");
    let (code, log) = f.ends(&[]);
    assert_eq!(code, BAD_SETUP, "{log}");
    assert!(log.contains("`contents: write`"), "{log}");
    refuse("Internal Server Error");
    assert_eq!(f.ends(&[]).0, NO_CI);

    refuse(
        "refusing to allow a GitHub App to create or update workflow \
         `.github/workflows/ci.yml` without `workflows` permission",
    );
    assert_eq!(f.ends(&[]).0, BAD_SETUP);
    let env = f.change_workflow();
    let batch = [(env[0].0, &*env[0].1), (env[1].0, &*env[1].1)];
    let (code, log) = f.ends(&batch);
    assert_eq!(code, 1, "{log}");
    assert!(f.calls().is_empty(), "nothing was started");
}

/// The queue and the script together: nobody is sent back, and once GitHub
/// answers again the same batch lands.
#[test]
fn the_queue_waits_out_an_outage_and_stops_for_a_wrong_setup() {
    let Some(f) = Fixture::new("own-ci-queue") else {
        return;
    };
    let origin = f.dir.join("origin.git");
    git(&origin, &["update-ref", "-d", "refs/yonk/queue"]);
    let queue = |args: &[&str]| {
        let mut cmd = command(env!("CARGO_BIN_EXE_yonk"), &f.work());
        f.env(&mut cmd);
        cmd.env("YONK_QUEUE_OUTAGE_WAIT", "0")
            .env("YONK_STATS", "0")
            .env("OWN_CI", script())
            .args(["queue", "--remote", "origin"])
            .args(args);
        let out = cmd.output().unwrap();
        (out.status.code(), text(&out))
    };
    let run = ["run", "--test-cmd", r#"bash "$OWN_CI""#];
    let (code, log) = queue(&["enqueue", "--pr", "1", "--head", &f.candidate]);
    assert_eq!(code, Some(0), "{log}");
    let main = git(&origin, &["rev-parse", "main"]);

    f.answer("dispatch.err", "gh: Not Found (HTTP 404)");
    let (code, log) = queue(&run);
    assert_eq!(code, Some(2), "{log}");
    assert!(log.contains("finds no workflow ci.yml"), "{log}");
    let tried = |calls: Vec<String>| calls.iter().filter(|c| c.starts_with("POST")).count();
    assert_eq!(tried(f.calls()), 1, "it stops at once: {log}");

    f.answer("dispatch.err", "gh: Server Error (HTTP 502)");
    let (code, log) = queue(&run);
    assert_eq!(code, Some(4), "{log}");
    assert_eq!(tried(f.calls()), 3, "{log}");
    assert_eq!(git(&origin, &["rev-parse", "main"]), main);
    let (_, status) = queue(&["status", "--pr", "1"]);
    assert!(status.starts_with("#1 is queued at "), "{status}");
    assert!(
        status.contains("\nwaiting: CI could not be reached since 20"),
        "{status}"
    );
    assert!(status.contains("Server Error (HTTP 502)"), "{status}");
    assert!(!status.contains(TOKEN), "{status}");

    std::fs::remove_file(f.dir.join("bin/dispatch.err")).unwrap();
    // The candidate is a merge now, made anew by each run.
    let gh = f.dir.join("bin/gh");
    let answer = "runs/*) sha=$(git --git-dir=\"$d/../origin.git\" for-each-ref \
                  --format='%(refname:lstrip=3)' refs/heads/yonk-queue); \
                  jq -n -r --arg s \"$sha\" '[$s, \"workflow_dispatch\", \
                  \".github/workflows/ci.yml\", \"completed\", \"success\"] | @tsv'; exit ;;";
    let fake = FAKE_GH.replace(r#"runs/*) name="run-${path#runs/}" ;;"#, answer);
    assert_ne!(fake, FAKE_GH);
    std::fs::write(&gh, fake).unwrap();
    let (code, log) = queue(&run);
    assert_eq!(code, Some(0), "{log}");
    assert!(log.contains("landed #1"), "{log}");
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
        let (code, log) = f.ends(&[(key, value)]);
        assert_eq!(code, BAD_SETUP, "{key}={value}: {log}");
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
