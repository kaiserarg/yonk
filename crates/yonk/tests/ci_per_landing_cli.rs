//! `yonk ci savings`, the part about each pull request that landed, on saved
//! histories and on a stand-in for `gh`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use test_support::TempDir;

/// 2026-12-30T00:00:00Z; the history is of the ten days before it.
const UNTIL: u64 = 1_798_588_800;
const HOUR: u64 = 3600;

/// Seconds since 1970, `day` of December 2026 at `hour`.
fn at(day: u64, hour: u64) -> u64 {
    UNTIL - (30 - day) * 24 * HOUR + hour * HOUR
}

#[derive(Default)]
struct History {
    runs: Vec<Value>,
    heads: serde_json::Map<String, Value>,
    pulls: Vec<Value>,
}

impl History {
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        event: &str,
        commit: &str,
        branch: &str,
        repo: &str,
        created: u64,
        end: &str,
        attempt: u64,
    ) {
        let id = self.runs.len() as u64 + 1;
        self.runs.push(json!({
            "id": id, "workflow": ".github/workflows/ci.yml", "event": event,
            "commit": commit, "end": end, "started": created, "ended": created + 90,
        }));
        self.heads.insert(
            id.to_string(),
            json!({"branch": branch, "repo": repo, "attempt": attempt, "created": created}),
        );
    }

    /// A run on the repository's own branch that passed at the first try.
    fn passed(&mut self, event: &str, commit: &str, branch: &str, created: u64) {
        self.run(event, commit, branch, "o/r", created, "passed", 1);
    }

    fn pull(
        &mut self,
        number: u64,
        branch: &str,
        repo: &str,
        shas: [&str; 2],
        [created, merged]: [u64; 2],
    ) {
        self.pulls.push(json!({
            "number": number, "branch": branch, "repo": repo, "head": shas[0],
            "landed": shas[1], "created": created, "merged": merged,
        }));
    }

    fn save(&self, dir: &Path) {
        // Each run was billed two minutes.
        let history = json!({
            "days": 10, "files": {}, "runs": self.runs,
            "jobs": [{"run": 1, "workflow": ".github/workflows/ci.yml", "seconds": 90, "rate": 0.006}],
            "sampled": [[1, ".github/workflows/ci.yml"]],
            "landings": {"repo": "o/r", "main": "main", "until": UNTIL,
                         "heads": self.heads, "pulls": self.pulls},
        });
        fs::write(dir.join("history.json"), history.to_string()).unwrap();
    }
}

/// A squash, a merge and a rebase landing and one through a queue of our own.
fn four_landings() -> History {
    let mut h = History::default();
    // 1, squashed: two commits pushed, then the landed one on main.
    h.pull(1, "fix1", "o/r", ["h1", "squash1"], [at(21, 0), at(22, 10)]);
    h.run("pull_request", "h0", "fix1", "o/r", at(21, 1), "failed", 1);
    h.passed("pull_request", "h1", "fix1", at(22, 8));
    h.passed("push", "squash1", "main", at(22, 10));
    // 2, merged from a fork, whose run was started again twice; main fails.
    h.pull(
        2,
        "main",
        "fork/r",
        ["h2", "merge2"],
        [at(23, 0), at(23, 12)],
    );
    h.run(
        "pull_request",
        "h2",
        "main",
        "fork/r",
        at(23, 6),
        "passed",
        3,
    );
    h.run("push", "merge2", "main", "o/r", at(23, 12), "failed", 1);
    // 3, rebased through GitHub's merge queue; its run was started a second time.
    h.pull(3, "fix3", "o/r", ["h3", "rebase3"], [at(25, 0), at(26, 0)]);
    h.passed("pull_request", "h3", "fix3", at(25, 23));
    h.passed("pull_request", "h3", "fix3", at(25, 23));
    h.passed(
        "merge_group",
        "q3",
        "gh-readonly-queue/main/pr-3-abc",
        at(25, 23),
    );
    h.passed("push", "rebase3", "main", at(26, 0));
    // 4, landed by `yonk queue`, whose branch names only the commit.
    h.pull(4, "fix4", "o/r", ["h4", "queued4"], [at(27, 0), at(27, 9)]);
    h.passed("pull_request", "h4", "fix4", at(27, 6));
    h.passed(
        "workflow_dispatch",
        "queued4",
        "yonk-queue/queued4",
        at(27, 8),
    );
    h.passed("push", "queued4", "main", at(27, 9));
    // None of a landed pull request: a direct push, a schedule, open work.
    h.passed("push", "direct", "main", at(28, 0));
    h.passed("schedule", "direct", "main", at(28, 3));
    h.passed("pull_request", "w", "wip", at(29, 0));
    // Nothing ran, so it is no run.
    h.run("pull_request", "h4", "fix4", "o/r", at(27, 7), "skipped", 1);
    h
}

fn savings(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["ci", "savings"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn out(o: Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

fn json_of(dir: &Path, more: &[&str]) -> Value {
    let args = [&["--from", "history.json", "--json"], more].concat();
    serde_json::from_str::<Value>(&out(savings(dir, &args))).unwrap()["per_landing"].take()
}

fn spread(median: f64, mean: f64, slowest: f64) -> Value {
    json!({"median": median, "mean": mean, "slowest_tenth": slowest})
}

#[test]
fn counts_what_each_landed_pull_request_took() {
    let dir = TempDir::new("ci-per-landing");
    four_landings().save(dir.path());
    let part = json_of(dir.path(), &[]);
    assert_eq!(part["too_few_to_compare"], false);
    let p = &part["periods"][0];
    assert_eq!(p["landed"], 4);
    assert_eq!(p["before_landing"]["runs"], spread(1.5, 1.5, 2.0));
    assert_eq!(p["before_landing"]["minutes"], spread(3.0, 3.0, 4.0));
    assert_eq!(p["on_queue"]["runs"], spread(0.5, 0.5, 1.0));
    assert_eq!(p["on_main"]["runs"], spread(1.0, 1.0, 1.0));
    assert_eq!(
        p["push_to_landing"],
        json!({"pulls": 4, "median": 2.5 * 3600.0, "slowest_tenth": 6.0 * 3600.0})
    );
    assert_eq!(p["started_again"], 3);
    assert_eq!((&p["main_runs"], &p["main_failed"]), (&json!(5), &json!(1)));
    assert_eq!(p["unmatched"], json!({"main": 2, "queue": 0, "other": 1}));

    let text = out(savings(dir.path(), &["--from", "history.json"]));
    for want in [
        "for each pull request that landed\n4 pull requests landed, 2026-12-20 to 2026-12-30",
        "runs before landing           1.5     1.5      2.0",
        "last push to landing: median 2.5 h, slow 10% 6.0 h (4 of 4 pull requests)",
        "runs started again on the same commit: 3",
        "runs of pushes to main that failed: 1 of 5",
        "no landed pull request: 2 on main, 0 on queue branches, 1 elsewhere",
        "a sample of each workflow's runs (up to 1 of one)",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
}

#[test]
fn compares_the_two_sides_of_a_day_and_says_when_it_cannot() {
    let dir = TempDir::new("ci-per-landing-before");
    four_landings().save(dir.path());
    let part = json_of(dir.path(), &["--before", "2026-12-25"]);
    assert_eq!(part["too_few_to_compare"], true);
    let (a, b) = (&part["periods"][0], &part["periods"][1]);
    assert_eq!((&a["landed"], &b["landed"]), (&json!(2), &json!(2)));
    assert_eq!(a["on_queue"]["runs"], spread(0.0, 0.0, 0.0));
    assert_eq!(b["on_queue"]["runs"], spread(1.0, 1.0, 1.0));
    assert_eq!(
        (&a["started_again"], &b["started_again"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(
        (&a["main_failed"], &b["main_failed"]),
        (&json!(1), &json!(0))
    );
    let text = out(savings(
        dir.path(),
        &["--from", "history.json", "--before", "2026-12-25"],
    ));
    for want in [
        "before 2026-12-25: 2 pull requests landed, 2026-12-20 to 2026-12-24",
        "from 2026-12-25 on: 2 pull requests landed, 2026-12-25 to 2026-12-30",
        "too few to compare: a side has fewer than 20",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
    // A day outside the history leaves one side empty.
    let part = json_of(dir.path(), &["--before", "2020-01-01"]);
    assert_eq!(part["periods"][0]["landed"], 0);
    assert_eq!(part["periods"][1]["landed"], 4);

    // Twenty on each side are enough.
    let mut h = History::default();
    for i in 0..40 {
        let (branch, sha) = (format!("b{i}"), format!("s{i}"));
        let day = if i < 20 { 22 } else { 27 };
        h.pull(i, &branch, "o/r", [&sha, &sha], [at(day, 0), at(day, 2)]);
        h.passed("pull_request", &sha, &branch, at(day, 1));
    }
    h.save(dir.path());
    let part = json_of(dir.path(), &["--before", "2026-12-25"]);
    assert_eq!(part["too_few_to_compare"], false);
}

#[test]
fn an_old_history_has_no_such_part_and_bad_days_are_refused() {
    let dir = TempDir::new("ci-per-landing-old");
    let h = four_landings();
    h.save(dir.path());
    let file = dir.path().join("history.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    doc.as_object_mut().unwrap().remove("landings");
    fs::write(&file, doc.to_string()).unwrap();
    let text = out(savings(dir.path(), &["--from", "history.json"]));
    assert!(!text.contains("pull request that landed"), "{text}");
    assert_eq!(json_of(dir.path(), &[]), Value::Null);
    for day in ["2026-12-25", "yesterday"] {
        let o = savings(dir.path(), &["--from", "history.json", "--before", day]);
        assert_eq!(o.status.code(), Some(2), "{day}");
    }
}

/// `--save` writes what was read from GitHub, and `--from` says the same of it.
#[cfg(unix)]
#[test]
fn a_saved_history_says_what_github_said() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("ci-per-landing-gh");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let today = |secs: u64| {
        let o = Command::new("date")
            .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
            .arg(if cfg!(target_os = "macos") {
                format!("-r{secs}")
            } else {
                format!("--date=@{secs}")
            })
            .output()
            .unwrap();
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    let run = json!({"id": 7, "path": ".github/workflows/ci.yml@main", "event": "pull_request",
        "head_sha": "h", "conclusion": "success", "head_branch": "fix",
        "head_repository": {"full_name": "o/r"}, "run_attempt": 2,
        "created_at": today(now - 7200), "run_started_at": today(now - 7000),
        "updated_at": today(now - 6900)});
    let pull = json!({"number": 1, "created_at": today(now - 8000), "merged_at": today(now - 3600),
        "updated_at": today(now - 3600), "merge_commit_sha": "m",
        "head": {"ref": "fix", "sha": "h", "repo": {"full_name": "o/r"}}});
    let gh = format!(
        r#"#!/bin/sh
for a in "$@"; do path=$a; done
case "$path" in
  */jobs*) echo '{{"total_count":0,"jobs":[]}}' ;;
  */actions/runs*) echo '{{"total_count":1,"workflow_runs":[{run}]}}' ;;
  */actions/workflows*) echo '{{"total_count":0,"workflows":[]}}' ;;
  */pulls*base=main*) echo '[{pull}]' ;;
  */contents/*) echo 'on: push' ;;
  repos/o/r) echo '{{"default_branch":"main"}}' ;;
  *) echo "unexpected $path" >&2; exit 1 ;;
esac
"#
    );
    fs::write(dir.path().join("gh"), gh).unwrap();
    fs::set_permissions(dir.path().join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    let read = out(Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["ci", "savings", "--github", "o/r", "--days", "2"])
        .args(["--save", "saved.json"])
        .env("PATH", path)
        .current_dir(dir.path())
        .output()
        .unwrap());
    assert!(
        read.contains("runs started again on the same commit: 1"),
        "{read}"
    );
    assert!(read.contains("(1 of 1 pull requests)"), "{read}");
    assert_eq!(out(savings(dir.path(), &["--from", "saved.json"])), read);
}
