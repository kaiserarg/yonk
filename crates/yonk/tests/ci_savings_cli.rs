//! `yonk ci savings` on a saved history: the text, the JSON, and the
//! deployments it leaves alone.

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use test_support::TempDir;

/// 100 commits, one an hour. `ci` fails on three; `slow` on one of those;
/// `deploy` never.
fn repo(tag: &str) -> TempDir {
    let dir = TempDir::new(tag);
    let mut files = serde_json::Map::new();
    let (mut runs, mut jobs, mut sampled) = (vec![], vec![], vec![]);
    let start = 1_798_000_000u64;
    for (w, name) in ["ci", "slow", "deploy"].iter().enumerate() {
        let file = format!(".github/workflows/{name}.yml");
        let body = if *name == "deploy" {
            "on: push\npermissions: {}\njobs:\n  a:\n    environment: production\n"
        } else {
            "on: [push, pull_request]\npermissions: {}\njobs: {}\n"
        };
        files.insert(file.clone(), json!(body));
        for i in 0..100u64 {
            let failed = match *name {
                "ci" => [10, 20, 30].contains(&i),
                "slow" => i == 20,
                _ => false,
            };
            let id = w as u64 * 1000 + i;
            runs.push(json!({
                "id": id, "workflow": file, "event": "pull_request",
                "commit": format!("c{i}"), "tree": format!("t{i}"),
                "end": if failed { "failed" } else { "passed" },
                "started": start + i * 3600, "ended": start + i * 3600 + 600,
            }));
            if i % 10 == 0 {
                sampled.push(json!([id, file]));
                jobs.push(json!({"run": id, "workflow": file, "seconds": 570, "rate": 0.006}));
            }
        }
    }
    let history = json!({"days": 5, "files": files, "runs": runs, "jobs": jobs, "sampled": sampled});
    fs::write(dir.path().join("history.json"), history.to_string()).unwrap();
    dir
}

fn savings(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["ci", "savings"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn says_what_to_run_less_and_what_that_costs() {
    let dir = repo("ci-savings-text");
    let o = savings(dir.path(), &["--from", "history.json"]);
    let text = String::from_utf8(o.stdout).unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    for want in [
        "3000 billed minutes",
        "Running 1 of them every 6 hours",
        "0 would have been found up to 6 hours later",
        "keep (may do more than check)",
        "cron: \"17 */6 * * *\"",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
}

#[test]
fn json_and_errors() {
    let dir = repo("ci-savings-json");
    let args = ["--from", "history.json", "--json", "--every", "24"];
    let o = savings(dir.path(), &args);
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "yonk/ci-savings");
    let advice = |name: &str| {
        let flows = doc["workflows"].as_array().unwrap();
        let w = flows
            .iter()
            .find(|w| w["workflow"] == format!(".github/workflows/{name}.yml"))
            .unwrap();
        (w["advice"].clone(), w["alone"].clone())
    };
    assert_eq!(advice("ci"), (json!("keep"), json!(3)));
    assert_eq!(advice("slow"), (json!("less"), json!(0)));
    assert_eq!(advice("deploy"), (json!("acts"), json!(0)));

    fs::write(dir.path().join("bad.json"), "{}").unwrap();
    let o = savings(dir.path(), &["--from", "bad.json"]);
    assert_eq!(o.status.code(), Some(2));
    let o = savings(dir.path(), &["--from", "history.json", "--every", "5"]);
    assert_eq!(o.status.code(), Some(2));
    for days in ["0", "91", "9223372036854775808"] {
        let text = fs::read_to_string(dir.path().join("history.json")).unwrap();
        let text = text.replace("\"days\":5", &format!("\"days\":{days}"));
        fs::write(dir.path().join("days.json"), text).unwrap();
        let o = savings(dir.path(), &["--from", "days.json"]);
        assert_eq!(o.status.code(), Some(2), "{days} days");
    }
    let o = savings(dir.path(), &["--github", "a/b?c"]);
    assert_eq!(o.status.code(), Some(2));
}

/// Reads a history through a stand-in for `gh` whose first `failures` requests
/// for the jobs of the one run say `error`. The answer, and how often the jobs
/// were asked for.
#[cfg(unix)]
fn with_failing_jobs(tag: &str, failures: usize, error: &str) -> (Output, usize) {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new(tag);
    let runs = json!({"total_count": 1, "workflow_runs": [{
        "id": 7, "path": ".github/workflows/ci.yml", "event": "push", "head_sha": "c",
        "conclusion": "success", "run_started_at": "2026-12-20T00:00:00Z",
        "updated_at": "2026-12-20T00:10:00Z",
    }]});
    let jobs = json!({"total_count": 1, "jobs": [{
        "name": "a", "runner_name": "r", "conclusion": "success", "labels": ["ubuntu-latest"],
        "started_at": "2026-12-20T00:00:00Z", "completed_at": "2026-12-20T00:10:00Z",
    }]});
    let gh = format!(
        r#"#!/bin/sh
case "$*" in
  *"/runs/7/jobs"*)
    echo x >> asked
    if [ "$(wc -l < asked)" -le {failures} ]; then echo '{error}' >&2; exit 1; fi
    echo '{jobs}' ;;
  *"/actions/runs?"*) echo '{runs}' ;;
  *"/actions/workflows"*) echo '{{"total_count": 0, "workflows": []}}' ;;
  *"/contents/"*) echo 'on: push' ;;
  *"/pulls?"*) echo '[]' ;;
  *) echo '{{"default_branch": "main"}}' ;;
esac
"#
    );
    let bin = dir.path().join("gh");
    fs::write(&bin, gh).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["ci", "savings", "--github", "a/b", "--days", "1", "--json"])
        .current_dir(dir.path())
        .env("PATH", path)
        .output()
        .unwrap();
    let asked = fs::read_to_string(dir.path().join("asked")).unwrap();
    (o, asked.lines().count())
}

#[cfg(unix)]
#[test]
fn a_server_error_of_github_is_asked_again() {
    let error = "gh: Server Error (HTTP 502)";
    let (o, asked) = with_failing_jobs("ci-savings-502", 1, error);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert_eq!(asked, 2);
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], "yonk/ci-savings");
}

#[cfg(unix)]
#[test]
fn a_lasting_server_error_ends_and_a_refusal_is_not_asked_again() {
    for (tag, error, times) in [
        ("ci-savings-503", "gh: HTTP 503", 4),
        ("ci-savings-404", "gh: Not Found (HTTP 404)", 1),
    ] {
        let (o, asked) = with_failing_jobs(tag, 99, error);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{err}");
        assert!(err.contains(error), "{err}");
        assert_eq!(asked, times, "{error}");
    }
}
