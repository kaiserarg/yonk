//! `yonk queue` end to end against local temp git repos (and a local bare
//! "remote"): batching of non-overlapping PRs merged with the yonk driver,
//! serializing of overlapping PRs, bisection of a failing batch, conflict
//! ejection, and the remote round trip. No network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = hermetic(Command::new("git").arg("-C").arg(dir).args(args))
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    hermetic(
        Command::new(YONK)
            .arg("queue")
            .arg("-C")
            .arg(dir)
            .args(args),
    )
    .env("HOME", dir) // keep `yonk merge` stats out of the real home
    .output()
    .expect("yonk runs")
}

fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "yonk failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

const APP: &str =
    "export function f() {\n  return 1;\n}\n\nexport function g() {\n  return 2;\n}\n";

/// A repo with `main` holding `app.ts` and `notes.txt`, checked out on a
/// scratch branch so the queue can move `main` freely.
fn repo(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("yonk-queue-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("app.ts"), APP).unwrap();
    std::fs::write(dir.join("notes.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    git(&dir, &["checkout", "-q", "-b", "scratch"]);
    dir
}

/// Branch `pr<n>` off main with `edit` applied to the files; returns its head.
type Edit<'a> = (&'a str, &'a dyn Fn(&str) -> String);

fn pr(dir: &Path, n: u64, edit: &[Edit]) -> String {
    git(dir, &["checkout", "-q", "-B", &format!("pr{n}"), "main"]);
    for (file, f) in edit {
        let path = dir.join(file);
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, f(&old)).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", &format!("pr {n}")]);
    let head = git(dir, &["rev-parse", "HEAD"]).trim().to_string();
    git(dir, &["checkout", "-q", "scratch"]);
    head
}

fn show(dir: &Path, rev_path: &str) -> String {
    git(dir, &["show", rev_path])
}

fn status(dir: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["status", "--json"];
    args.extend(extra);
    serde_json::from_str(&ok(yonk(dir, &args))).unwrap()
}

/// A test command that logs the batch and fails if `BROKEN` is in the tree.
fn test_cmd(log: &Path) -> String {
    format!(
        "echo \"$YONK_QUEUE_PRS\" >> '{}'; test ! -e BROKEN",
        log.display()
    )
}

#[test]
fn batches_non_overlapping_prs_and_serializes_overlapping_ones() {
    let dir = repo("batch");
    let log = dir.parent().unwrap().join("tests.log");
    // 1 and 2 add different functions at the same spot (a line conflict for
    // plain git, clean for yonk); 3 edits notes.txt like 1 does.
    let h1 = pr(
        &dir,
        1,
        &[
            ("app.ts", &|s: &str| {
                format!("{s}\nexport function h1() {{\n  return 3;\n}}\n")
            }),
            ("notes.txt", &|s: &str| format!("zero\n{s}")),
        ],
    );
    let h2 = pr(
        &dir,
        2,
        &[("app.ts", &|s: &str| {
            format!("{s}\nexport function h2() {{\n  return 4;\n}}\n")
        })],
    );
    let h3 = pr(&dir, 3, &[("notes.txt", &|s: &str| format!("{s}six\n"))]);
    for (n, h) in [(1, &h1), (2, &h2), (3, &h3)] {
        ok(yonk(
            &dir,
            &["enqueue", "--pr", &n.to_string(), "--head", h],
        ));
    }

    let st = status(&dir, &[]);
    assert_eq!(st["next_batch"], serde_json::json!([1, 2]));
    let touches = &st["entries"][1]["touches"];
    assert_eq!(
        touches,
        &serde_json::json!([{"path": "app.ts", "entity": "h2"}])
    );

    let out = ok(yonk(&dir, &["run", "--test-cmd", &test_cmd(&log)]));
    assert!(out.contains("landed #1 #2"), "{out}");
    assert!(out.contains("landed #3"), "{out}");
    // Overlapping PRs serialize: 3 was tested after (and without) 1.
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "1 2\n3\n");

    let app = show(&dir, "main:app.ts");
    assert!(
        app.contains("function h1") && app.contains("function h2"),
        "{app}"
    );
    assert_eq!(
        show(&dir, "main:notes.txt"),
        "zero\none\ntwo\nthree\nfour\nfive\nsix\n"
    );
    // Every PR head is in main's history.
    for h in [&h1, &h2, &h3] {
        git(&dir, &["merge-base", "--is-ancestor", h, "main"]);
    }
    let st = status(&dir, &[]);
    assert_eq!(st["entries"], serde_json::json!([]));
    assert_eq!(st["log"].as_array().unwrap().len(), 2);
}

#[test]
fn failing_batch_is_bisected_and_only_tested_merges_land() {
    let dir = repo("bisect");
    let log = dir.parent().unwrap().join("tests.log");
    let mut heads = Vec::new();
    for n in 1..=4u64 {
        let file = format!("f{n}.txt");
        let add = |_: &str| "x\n".to_string();
        heads.push(if n == 3 {
            pr(&dir, n, &[(file.as_str(), &add), ("BROKEN", &add)])
        } else {
            pr(&dir, n, &[(file.as_str(), &add)])
        });
    }
    for (i, h) in heads.iter().enumerate() {
        ok(yonk(
            &dir,
            &["enqueue", "--pr", &(i + 1).to_string(), "--head", h],
        ));
    }
    let out = ok(yonk(&dir, &["run", "--test-cmd", &test_cmd(&log)]));
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "1 2 3 4\n1 2\n3 4\n3\n3\n4\n",
        "{out}"
    );
    assert!(out.contains("ejected #3: tests failed"), "{out}");
    let files = git(&dir, &["ls-tree", "--name-only", "main"]);
    assert!(!files.contains("BROKEN"), "{files}");
    for f in ["f1.txt", "f2.txt", "f4.txt"] {
        assert!(files.contains(f), "{files}");
    }
    // Each landing is a commit that was tested: its PRs and base are logged,
    // and main's first-parent chain is exactly the landed commits.
    let st = status(&dir, &[]);
    let landed: Vec<&Value> = st["log"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"] == "landed")
        .collect();
    assert_eq!(landed.len(), 2);
    assert_eq!(
        landed[1]["commit"].as_str().unwrap(),
        git(&dir, &["rev-parse", "main"]).trim()
    );
    assert_eq!(landed[1]["base"], landed[0]["commit"]);
}

#[test]
fn conflicting_pr_is_ejected_and_main_untouched() {
    let dir = repo("conflict");
    let h1 = pr(
        &dir,
        1,
        &[("notes.txt", &|s: &str| s.replace("three", "THREE"))],
    );
    let h2 = pr(
        &dir,
        2,
        &[("notes.txt", &|s: &str| s.replace("three", "3"))],
    );
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &h1]));
    ok(yonk(&dir, &["enqueue", "--pr", "2", "--head", &h2]));
    let out = ok(yonk(&dir, &["run", "--test-cmd", "true"]));
    assert!(out.contains("landed #1"), "{out}");
    assert!(out.contains("ejected #2"), "{out}");
    assert!(show(&dir, "main:notes.txt").contains("THREE"));
    // A PR that is already on main is ejected, not landed twice.
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &h1]));
    let out = ok(yonk(&dir, &["run", "--once", "--test-cmd", "true"]));
    assert!(out.contains("ejected #1: already on main"), "{out}");
}

#[test]
fn dequeue_and_requeue() {
    let dir = repo("dequeue");
    let h1 = pr(&dir, 1, &[("notes.txt", &|s: &str| format!("{s}x\n"))]);
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &h1]));
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &h1]));
    assert_eq!(status(&dir, &[])["entries"].as_array().unwrap().len(), 1);
    ok(yonk(&dir, &["dequeue", "--pr", "1"]));
    let out = yonk(&dir, &["dequeue", "--pr", "1"]);
    assert_eq!(out.status.code(), Some(1));
    let out = ok(yonk(&dir, &["run", "--test-cmd", "false"]));
    assert!(out.contains("queue empty"), "{out}");
    // Bad input is an error, not a panic.
    let out = yonk(&dir, &["enqueue", "--pr", "2", "--head", "no-such-rev"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn remote_round_trip() {
    let dir = repo("remote");
    let remote = dir.parent().unwrap().join("remote.git");
    git(
        dir.parent().unwrap(),
        &[
            "clone",
            "-q",
            "--bare",
            dir.to_str().unwrap(),
            remote.to_str().unwrap(),
        ],
    );
    git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
    let h1 = pr(&dir, 1, &[("notes.txt", &|s: &str| format!("{s}x\n"))]);
    // The remote has the PR head only (like refs/pull/1/head on GitHub).
    git(
        &dir,
        &["push", "-q", "origin", &format!("{h1}:refs/pull/1/head")],
    );

    // A second clone runs the queue: it fetches the queue ref and the head.
    let runner = dir.parent().unwrap().join("runner");
    git(
        dir.parent().unwrap(),
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            runner.to_str().unwrap(),
        ],
    );
    ok(yonk(
        &dir,
        &["--remote", "origin", "enqueue", "--pr", "1", "--head", &h1],
    ));
    let out = ok(yonk(
        &runner,
        &["--remote", "origin", "run", "--test-cmd", "true"],
    ));
    assert!(out.contains("landed #1"), "{out}");
    let main = git(&remote, &["rev-parse", "refs/heads/main"]);
    git(
        &remote,
        &["merge-base", "--is-ancestor", h1.trim(), main.trim()],
    );
    let state = show(&remote, "refs/yonk/queue:queue.json");
    let v: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(v["entries"], serde_json::json!([]));
    assert_eq!(v["log"][0]["event"], "landed");
}

#[test]
fn strict_check_ejects_a_pr_that_breaks_main() {
    let dir = repo("strict");
    // The PR deletes g; meanwhile main gained a caller of g in another file,
    // so the textual merge is clean and only `yonk check` sees the break.
    // (A new caller in the same file is already a merge conflict.)
    let h1 = pr(
        &dir,
        1,
        &[("app.ts", &|s: &str| {
            s.replace("\nexport function g() {\n  return 2;\n}\n", "")
        })],
    );
    git(&dir, &["checkout", "-q", "main"]);
    let caller = "import { g } from \"./app\";\n\nexport function k() {\n  return g();\n}\n";
    std::fs::write(dir.join("caller.ts"), caller).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "call g"]);
    git(&dir, &["checkout", "-q", "scratch"]);
    let main = git(&dir, &["rev-parse", "main"]);
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &h1]));
    let out = ok(yonk(&dir, &["run", "--strict-check", "--test-cmd", "true"]));
    assert!(out.contains("ejected #1: yonk check"), "{out}");
    assert_eq!(git(&dir, &["rev-parse", "main"]), main);
}

const LIB: &str = "export function total(xs: number[]): number {\n  return xs.length;\n}\n";

/// A repo whose main has `lib.ts` with `total`, PR 1 that renames it and PR 2
/// that calls it from a new file, queued in `order`; and the test log.
fn clashing_pair(name: &str, order: [u64; 2]) -> (PathBuf, PathBuf) {
    let dir = repo(name);
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("lib.ts"), LIB).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "add total"]);
    git(&dir, &["checkout", "-q", "scratch"]);
    let rename = |s: &str| s.replace("total", "sum");
    let caller = |_: &str| {
        "import { total } from \"./lib\";\n\nexport function report() {\n  return total([1]);\n}\n"
            .to_string()
    };
    let heads = [
        pr(&dir, 1, &[("lib.ts", &rename)]),
        pr(&dir, 2, &[("report.ts", &caller)]),
    ];
    for n in order {
        let head = &heads[n as usize - 1];
        ok(yonk(
            &dir,
            &["enqueue", "--pr", &n.to_string(), "--head", head],
        ));
    }
    // They don't overlap, so only the check keeps them apart.
    assert_eq!(status(&dir, &[])["next_batch"], serde_json::json!(order));
    let log = dir.parent().unwrap().join("tests.log");
    (dir, log)
}

fn strict_run(dir: &Path, log: &Path) -> String {
    ok(yonk(
        dir,
        &["run", "--strict-check", "--test-cmd", &test_cmd(log)],
    ))
}

/// The output line that ejects PR `n`.
fn ejection(out: &str, n: u64) -> &str {
    out.lines()
        .find(|l| l.starts_with(&format!("ejected #{n}: yonk check")))
        .unwrap_or_else(|| panic!("#{n} was not ejected by the check: {out}"))
}

#[test]
fn strict_check_sees_the_prs_ahead_in_the_batch() {
    let (dir, log) = clashing_pair("strict-pair", [1, 2]);
    let out = strict_run(&dir, &log);
    assert!(out.contains("landed #1 as "), "{out}");
    let ejected = ejection(&out, 2);
    assert!(ejected.contains("total"), "{out}");
    assert!(ejected.contains("clashes with PR #1"), "{out}");
    let files = git(&dir, &["ls-tree", "--name-only", "main"]);
    assert!(!files.contains("report.ts"), "{files}");
    assert!(show(&dir, "main:lib.ts").contains("function sum"));
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "1\n");
}

#[test]
fn strict_check_keeps_the_pair_apart_in_the_other_order() {
    let (dir, log) = clashing_pair("strict-pair-reversed", [2, 1]);
    let out = strict_run(&dir, &log);
    assert!(out.contains("landed #2 as "), "{out}");
    let ejected = ejection(&out, 1);
    assert!(ejected.contains("total"), "{out}");
    assert!(ejected.contains("clashes with PR #2"), "{out}");
    assert_eq!(show(&dir, "main:lib.ts"), LIB);
    assert!(show(&dir, "main:report.ts").contains("total([1])"));
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "2\n");
}

#[test]
fn strict_check_lands_unrelated_prs_in_one_batch() {
    let dir = repo("strict-unrelated");
    let log = dir.parent().unwrap().join("tests.log");
    let heads = [
        pr(&dir, 1, &[("app.ts", &|s| s.replace("1;", "10;"))]),
        pr(&dir, 2, &[("app.ts", &|s| s.replace("2;", "20;"))]),
        pr(
            &dir,
            3,
            &[("new.ts", &|_| {
                "export function n() {\n  return 3;\n}\n".into()
            })],
        ),
    ];
    for (i, h) in heads.iter().enumerate() {
        ok(yonk(
            &dir,
            &["enqueue", "--pr", &(i + 1).to_string(), "--head", h],
        ));
    }
    let out = strict_run(&dir, &log);
    assert!(out.contains("landed #1 #2 #3 as "), "{out}");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "1 2 3\n");
}

#[test]
fn strict_check_still_ejects_a_pr_broken_against_main_alone() {
    let dir = repo("strict-alone");
    let log = dir.parent().unwrap().join("tests.log");
    let good = pr(&dir, 1, &[("notes.txt", &|s| format!("{s}six\n"))]);
    let broken = pr(
        &dir,
        2,
        &[("app.ts", &|s| {
            s.replace("\nexport function g() {\n  return 2;\n}\n", "")
        })],
    );
    git(&dir, &["checkout", "-q", "main"]);
    let caller = "import { g } from \"./app\";\n\nexport function k() {\n  return g();\n}\n";
    std::fs::write(dir.join("caller.ts"), caller).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "call g"]);
    git(&dir, &["checkout", "-q", "scratch"]);
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &good]));
    ok(yonk(&dir, &["enqueue", "--pr", "2", "--head", &broken]));
    let out = strict_run(&dir, &log);
    assert!(out.starts_with("ejected #2: yonk check"), "{out}");
    assert!(!out.contains("clashes with"), "{out}");
    assert!(out.contains("landed #1 as "), "{out}");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "1\n");
}

/// A repo with PR 1 queued, and a directory outside every worktree.
fn one_queued(name: &str) -> (PathBuf, PathBuf) {
    let dir = repo(name);
    let h1 = pr(&dir, 1, &[("notes.txt", &|s: &str| format!("{s}x\n"))]);
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &h1]));
    let outside = dir.parent().unwrap().to_path_buf();
    (dir, outside)
}

#[test]
fn flaky_pr_lands_and_is_logged_as_flaky() {
    let (dir, outside) = one_queued("flaky");
    let marker = outside.join("ran");
    let cmd = format!(
        "test -e '{0}' || {{ touch '{0}'; exit 3; }}",
        marker.display()
    );
    let out = ok(yonk(&dir, &["run", "--test-cmd", &cmd]));
    let note = "(flaky: passed on retry after tests failed (exit status: 3))";
    assert!(out.contains("landed #1 as "), "{out}");
    assert!(out.contains(note), "{out}");
    assert!(show(&dir, "main:notes.txt").ends_with("x\n"));

    // A later landing that passes at once is not marked.
    let h2 = pr(&dir, 2, &[("two.txt", &|_: &str| "2\n".into())]);
    ok(yonk(&dir, &["enqueue", "--pr", "2", "--head", &h2]));
    let out = ok(yonk(&dir, &["run", "--test-cmd", &cmd]));
    assert!(!out.contains("flaky"), "{out}");
    let text = ok(yonk(&dir, &["status"]));
    let flaky: Vec<&str> = text.lines().filter(|l| l.contains("flaky")).collect();
    assert_eq!(flaky.len(), 1, "{text}");
    assert!(
        flaky[0].contains("landed [1]") && flaky[0].ends_with(note),
        "{text}"
    );
    // The state file keeps its format.
    let st = status(&dir, &[]);
    assert_eq!(st["log"][0]["event"], "landed");
    assert_eq!(st["log"].as_array().unwrap().len(), 2);
}

#[test]
fn failing_pr_is_ejected_after_its_retries() {
    for (args, runs) in [
        (&[][..], "1\n1\n"),
        (&["--retries", "0"], "1\n"),
        (&["--retries", "2"], "1\n1\n1\n"),
    ] {
        let (dir, outside) = one_queued("retries");
        let main = git(&dir, &["rev-parse", "main"]);
        let log = outside.join("tests.log");
        let cmd = format!("{}; false", test_cmd(&log));
        let mut run = vec!["run", "--test-cmd", &cmd];
        run.extend(args);
        let out = ok(yonk(&dir, &run));
        assert!(out.contains("ejected #1: tests failed"), "{out}");
        assert!(!out.contains("flaky"), "{out}");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), runs, "{args:?}");
        assert_eq!(git(&dir, &["rev-parse", "main"]), main);
    }
}

#[cfg(unix)]
#[test]
fn hanging_tests_are_stopped_with_their_children() {
    let (dir, outside) = one_queued("hang");
    let main = git(&dir, &["rev-parse", "main"]);
    let (started, survived) = (outside.join("started"), outside.join("survived"));
    let cmd = format!(
        "(touch '{}'; sleep 3; touch '{}') & wait",
        started.display(),
        survived.display()
    );
    let out = ok(yonk(
        &dir,
        &[
            "run",
            "--test-timeout",
            "1",
            "--retries",
            "0",
            "--test-cmd",
            &cmd,
        ],
    ));
    assert!(
        out.contains("ejected #1: tests timed out after 1 s"),
        "{out}"
    );
    assert_eq!(git(&dir, &["rev-parse", "main"]), main);
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 1);
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(started.exists());
    assert!(!survived.exists(), "the test's child outlived the timeout");
}

#[test]
fn tests_within_the_timeout_land() {
    let (dir, _) = one_queued("in-time");
    let out = yonk(&dir, &["run", "--test-timeout", "0", "--test-cmd", "true"]);
    assert_eq!(out.status.code(), Some(2));
    // The largest limit must not overflow.
    let max = u64::MAX.to_string();
    let out = ok(yonk(
        &dir,
        &["run", "--test-timeout", &max, "--test-cmd", "true"],
    ));
    assert!(out.contains("landed #1"), "{out}");
}

/// `status --pr <n> --json`, only the part about the PR.
fn pr_status(dir: &Path, n: u64) -> Value {
    status(dir, &["--pr", &n.to_string()])["pr_status"].clone()
}

/// The stored failures as they are in the queue ref.
fn raw_failures(dir: &Path) -> String {
    show(dir, "refs/yonk/queue:failures.json")
}

fn has_failures(dir: &Path) -> bool {
    git(dir, &["ls-tree", "--name-only", "refs/yonk/queue"]).contains("failures.json")
}

/// Queue one PR whose tests print `output` and fail; the repository.
fn failed_with(name: &str, output: &[u8]) -> PathBuf {
    let (dir, outside) = one_queued(name);
    let file = outside.join("output.txt");
    std::fs::write(&file, output).unwrap();
    let cmd = format!("cat '{}'; exit 1", file.display());
    let out = ok(yonk(&dir, &["run", "--test-cmd", &cmd]));
    // The output is not mixed into ours.
    assert_eq!(out.lines().count(), 2, "{out}");
    assert!(out.starts_with("ejected #1: tests failed"), "{out}");
    dir
}

#[test]
fn a_failure_names_the_tests_and_their_first_error() {
    type Case = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
    );
    let cases: [Case; 3] = [
        (
            "jest",
            include_str!("fixtures/run/jest-fail.txt"),
            &[(
                "add › adds negatives",
                "expect(received).toBe(expected) // Object.is equality",
            )],
        ),
        (
            "pytest",
            include_str!("fixtures/run/pytest-fail.txt"),
            &[
                (
                    "test_calc.py::test_negative",
                    "E       AssertionError: negative sums",
                ),
                (
                    "test_calc.py::TestCart::test_total",
                    "E       assert 3 == 4",
                ),
            ],
        ),
        (
            "go",
            include_str!("fixtures/run/go-fail.txt"),
            &[
                (
                    "TestAddNegative",
                    "calc_test.go:15: Add(-2, -2) = -4, want -5",
                ),
                ("TestTable/two", "calc_test.go:23: got 4, want 5"),
            ],
        ),
    ];
    for (runner, output, tests) in cases {
        let dir = failed_with(&format!("report-{runner}"), output.as_bytes());
        let got = pr_status(&dir, 1);
        assert_eq!(got["pr"], 1);
        assert_eq!(got["queued"], false);
        assert_eq!(got["event"]["event"], "ejected");
        let failure = &got["failure"];
        assert_eq!(failure["stage"], "tests");
        let found = failure["tests"].as_array().unwrap();
        assert_eq!(found.len(), tests.len(), "{runner}: {failure:#}");
        for (found, (name, error)) in found.iter().zip(tests) {
            assert_eq!(found["name"], *name, "{runner}");
            assert_eq!(found["errors"][0], *error, "{runner}");
        }
        let rev = |r: &str| git(&dir, &["rev-parse", r]).trim().to_string();
        assert_eq!(failure["main"], rev("main"));
        assert_eq!(failure["head"], rev("pr1"));
        let last = output.trim_end().lines().last().unwrap();
        assert!(failure["log"].as_str().unwrap().ends_with(last));

        let text = ok(yonk(&dir, &["status", "--pr", "1"]));
        assert!(text.starts_with("ejected #1: tests failed"), "{text}");
        for (name, _) in tests {
            assert!(text.contains(&format!("- `{name}`")), "{text}");
        }
    }
}

#[test]
fn status_of_one_pr() {
    let (dir, _) = one_queued("status-pr");
    let got = pr_status(&dir, 1);
    let want = serde_json::json!({"pr": 1, "queued": true, "event": null, "failure": null});
    assert_eq!(got, want);
    let text = ok(yonk(&dir, &["status", "--pr", "1"]));
    assert!(text.starts_with("#1 is queued at "), "{text}");
    let out = yonk(&dir, &["status", "--pr", "2"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("#2 is not queued"));
    // Without `--pr` nothing is new.
    assert!(status(&dir, &[]).get("pr_status").is_none());
    // Queued again after a failure: both are shown.
    ok(yonk(&dir, &["run", "--test-cmd", "echo broken; false"]));
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", "pr1"]));
    let got = pr_status(&dir, 1);
    assert_eq!(got["queued"], true);
    assert_eq!(got["failure"]["log"], "broken");
    // Landed: the failure is history.
    ok(yonk(&dir, &["run", "--test-cmd", "true"]));
    let got = pr_status(&dir, 1);
    assert_eq!(got["event"]["event"], "landed");
    assert_eq!(got["failure"], Value::Null);
    assert!(!has_failures(&dir));
}

#[test]
fn help_says_who_can_read_the_log() {
    let (dir, _) = one_queued("status-help");
    let help = ok(yonk(&dir, &["status", "--help"]));
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(help.contains("refs/yonk/queue"), "{help}");
    assert!(help.contains("anyone who can read the repository"), "{help}");
}

/// Two PRs that make `edits` to `file`; the first lands, the second conflicts.
fn conflicting(name: &str, file: &str, edits: [(&str, &str); 2]) -> (PathBuf, Value) {
    let dir = repo(name);
    for (n, (from, to)) in (1..).zip(edits) {
        let edit = |s: &str| s.replace(from, to);
        let head = pr(&dir, n, &[(file, &edit)]);
        let n = n.to_string();
        ok(yonk(&dir, &["enqueue", "--pr", &n, "--head", &head]));
    }
    let out = ok(yonk(&dir, &["run", "--test-cmd", "true"]));
    assert!(out.contains("landed #1 as "), "{out}");
    assert!(
        out.contains(&format!(
            "ejected #2: PR #2 conflicts with main + #2: {file}"
        )),
        "{out}"
    );
    let failure = pr_status(&dir, 2)["failure"].clone();
    assert_eq!(failure["stage"], "conflict");
    assert!(failure["log"].as_str().unwrap().contains(file));
    let main = git(&dir, &["rev-parse", "main"]);
    assert_eq!(failure["main"], main.trim());
    (dir, failure)
}

#[test]
fn a_conflict_names_the_function_the_file_and_the_other_pr() {
    let edits = [("return 1;", "return 10;"), ("return 1;", "return 11;")];
    let (dir, failure) = conflicting("clash-entity", "app.ts", edits);
    let want = serde_json::json!({"pr": 1, "function": "app.ts::f"});
    assert_eq!(failure["clash"], want);
    let text = ok(yonk(&dir, &["status", "--pr", "2"]));
    assert!(text.contains("Clashes with PR #1 in `app.ts::f`"), "{text}");

    // No functions in a text file.
    let edits = [("three", "THREE"), ("three", "3")];
    let (_, failure) = conflicting("clash-file", "notes.txt", edits);
    assert_eq!(failure["clash"], serde_json::json!({"pr": 1}));
}

#[test]
fn a_conflict_with_a_direct_push_blames_no_pr() {
    let dir = repo("clash-direct");
    let edit = |s: &str| s.replace("return 1;", "return 11;");
    let head = pr(&dir, 2, &[("app.ts", &edit)]);
    // PR 1 lands a change to the other function; someone pushes one to `f`.
    let other = |s: &str| s.replace("return 2;", "return 20;");
    let first = pr(&dir, 1, &[("app.ts", &other)]);
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &first]));
    ok(yonk(&dir, &["run", "--test-cmd", "true"]));
    git(&dir, &["checkout", "-q", "main"]);
    let app = std::fs::read_to_string(dir.join("app.ts")).unwrap();
    std::fs::write(dir.join("app.ts"), app.replace("return 1;", "return 10;")).unwrap();
    git(&dir, &["commit", "-q", "-am", "direct"]);
    git(&dir, &["checkout", "-q", "scratch"]);
    ok(yonk(&dir, &["enqueue", "--pr", "2", "--head", &head]));
    ok(yonk(&dir, &["run", "--test-cmd", "true"]));
    let clash = &pr_status(&dir, 2)["failure"]["clash"];
    assert_eq!(*clash, serde_json::json!({"function": "app.ts::f"}));
}

#[test]
fn a_rejection_that_is_no_clash_has_no_report() {
    let (dir, _) = one_queued("on-main");
    ok(yonk(&dir, &["run", "--test-cmd", "true"]));
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", "pr1"]));
    let out = strict_run(&dir, &dir.parent().unwrap().join("tests.log"));
    assert!(out.contains("ejected #1: already on main"), "{out}");
    let got = pr_status(&dir, 1);
    assert_eq!(got["event"]["reason"], "already on main");
    assert_eq!(got["failure"], Value::Null);
}

#[test]
fn a_semantic_clash_names_the_function_and_the_pr() {
    let (dir, log) = clashing_pair("strict-report", [1, 2]);
    strict_run(&dir, &log);
    let failure = &pr_status(&dir, 2)["failure"];
    assert_eq!(failure["stage"], "semantic-check");
    assert_eq!(failure["clash"]["pr"], 1);
    let function = failure["clash"]["function"].as_str().unwrap();
    assert_eq!(function, "report.ts::total");
    assert!(failure["log"].as_str().unwrap().contains("yonk check"));
}

#[test]
fn a_huge_log_stores_only_its_end() {
    let (dir, _) = one_queued("huge-log");
    let cmd = "yes 'a line of the log' | head -c 10000000; echo; echo the end; exit 1";
    ok(yonk(&dir, &["run", "--retries", "0", "--test-cmd", cmd]));
    let failure = &pr_status(&dir, 1)["failure"];
    let log = failure["log"].as_str().unwrap();
    assert!(log.len() <= 4096 && log.len() > 4000, "{}", log.len());
    assert!(log.ends_with("the end"));
    assert_eq!(failure["log_cut"], true);
    assert!(raw_failures(&dir).len() < 8192);
}

#[test]
fn a_token_in_the_log_is_not_stored() {
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let (start, end) = token.split_at(12);
    // Plain, coloured, cut by a colour code, and in a test's error line.
    let output = format!(
        "token {token}\n\x1b[31m{token}\x1b[0m\n{start}\x1b[1m{end}\n\
         --- FAIL: TestLogin (0.00s)\n    login_test.go:3: got \x1b[31m{token}\x1b[0m\n\
         FAIL\nFAIL\texample.com/login\t0.01s\n"
    );
    let dir = failed_with("token", output.as_bytes());
    let failure = &pr_status(&dir, 1)["failure"];
    assert_eq!(failure["tests"][0]["name"], "TestLogin", "{failure:#}");
    for text in [
        raw_failures(&dir),
        show(&dir, "refs/yonk/queue:queue.json"),
        ok(yonk(&dir, &["status", "--pr", "1"])),
    ] {
        assert!(!text.contains("a1B2"), "{text}");
    }
    assert!(raw_failures(&dir).contains("[redacted]"));
}

#[test]
fn control_characters_and_broken_utf8_are_not_stored() {
    let dir = failed_with("control", b"a\x07b\x1b[2Jc \xff d\r\nend\n");
    let failure = &pr_status(&dir, 1)["failure"];
    assert_eq!(failure["log"], "abc \u{fffd} d\nend");
}

#[cfg(unix)]
#[test]
fn a_timeout_is_its_own_stage_and_keeps_the_log() {
    let (dir, _) = one_queued("timeout-report");
    let mut run = vec!["run", "--retries", "0", "--test-timeout", "1"];
    run.extend(["--test-cmd", "echo started; yes stuck | head -c 3000; sleep 60"]);
    ok(yonk(&dir, &run));
    let failure = &pr_status(&dir, 1)["failure"];
    assert_eq!(failure["stage"], "timeout");
    let log = failure["log"].as_str().unwrap();
    assert!(log.starts_with("started\nstuck"), "{log}");
}

#[test]
fn a_flaky_landing_stores_no_failure() {
    let (dir, outside) = one_queued("flaky-report");
    let marker = outside.join("ran");
    let cmd = format!("test -e '{0}' || {{ touch '{0}'; exit 3; }}", marker.display());
    let out = ok(yonk(&dir, &["run", "--test-cmd", &cmd]));
    assert!(out.contains("(flaky: "), "{out}");
    assert!(!has_failures(&dir));
}

#[cfg(unix)]
#[test]
fn a_background_process_that_holds_the_log_does_not_hang_the_queue() {
    let (dir, _) = one_queued("background");
    let start = std::time::Instant::now();
    let cmd = "echo broken; sleep 30 & exit 1";
    ok(yonk(&dir, &["run", "--retries", "0", "--test-cmd", cmd]));
    let took = start.elapsed();
    assert!(took < std::time::Duration::from_secs(25), "{took:?}");
    assert_eq!(pr_status(&dir, 1)["failure"]["log"], "broken");
}

#[test]
fn a_queue_changed_during_the_tests_keeps_the_right_report() {
    let queue = |dir: &Path, pr: u64, rev: &str| {
        format!(
            "'{YONK}' queue -C '{}' enqueue --pr {pr} --head {rev}; exit 1",
            dir.display()
        )
    };
    // Another PR arrived: the failure is stored all the same.
    let (dir, _) = one_queued("race-other");
    pr(&dir, 2, &[("two.txt", &|_: &str| "2\n".into())]);
    let cmd = queue(&dir, 2, "pr2");
    let run = ["run", "--once", "--retries", "0", "--test-cmd"];
    ok(yonk(&dir, &[&run[..], &[&cmd]].concat()));
    assert_eq!(pr_status(&dir, 2)["queued"], true);
    assert_eq!(pr_status(&dir, 1)["failure"]["stage"], "tests");

    // The PR itself got a new head: that one was not tested.
    let (dir, _) = one_queued("race-same");
    pr(&dir, 3, &[("three.txt", &|_: &str| "3\n".into())]);
    let cmd = queue(&dir, 1, "pr3");
    ok(yonk(&dir, &[&run[..], &[&cmd]].concat()));
    let got = pr_status(&dir, 1);
    assert_eq!((&got["queued"], &got["failure"]), (&true.into(), &Value::Null));
}
