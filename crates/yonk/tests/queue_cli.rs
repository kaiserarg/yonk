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

const STEPS: &str = "export function steps(n: number) {\n  const a = n + 1;\n  const b = a * 2;\n  \
                     const c = b - 3;\n  const d = c * 5;\n  const e = d + 7;\n  return e;\n}\n\n\
                     export function old() {\n  return 1;\n}\n";

/// Main and PR 1 both edit `steps`, on lines apart. With `break_it`, PR 1 also
/// deletes `old`, which main calls from a new file. Returns the run's output.
fn both_edit_steps(name: &str, break_it: bool) -> (PathBuf, String) {
    let dir = repo(name);
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("steps.ts"), STEPS).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "add steps"]);
    git(&dir, &["checkout", "-q", "scratch"]);
    let change = |s: &str| {
        let s = s.replace("n + 1", "n + 10");
        match break_it {
            true => s.replace("\nexport function old() {\n  return 1;\n}\n", ""),
            false => s,
        }
    };
    let head = pr(&dir, 1, &[("steps.ts", &change)]);
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("steps.ts"), STEPS.replace("d + 7", "d + 70")).unwrap();
    let caller = "import { old } from \"./steps\";\n\nexport function k() {\n  return old();\n}\n";
    std::fs::write(dir.join("caller.ts"), caller).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "edit steps, call old"]);
    git(&dir, &["checkout", "-q", "scratch"]);
    ok(yonk(&dir, &["enqueue", "--pr", "1", "--head", &head]));
    let out = ok(yonk(&dir, &["run", "--strict-check", "--test-cmd", "true"]));
    (dir, out)
}

#[test]
fn strict_check_lands_a_pr_that_only_edits_the_same_function() {
    let (dir, out) = both_edit_steps("strict-both-edited", false);
    assert!(out.contains("landed #1 as "), "{out}");
    let steps = show(&dir, "main:steps.ts");
    assert!(steps.contains("n + 10") && steps.contains("d + 70"), "{steps}");
}

#[test]
fn strict_check_names_the_break_and_not_the_shared_edit() {
    let (_, out) = both_edit_steps("strict-both-edited-break", true);
    let ejected = ejection(&out, 1);
    assert!(ejected.contains("1 finding(s)") && ejected.contains("old"), "{out}");
    assert!(!ejected.contains("both sides edited"), "{out}");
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
