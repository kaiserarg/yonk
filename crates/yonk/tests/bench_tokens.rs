//! `yonk bench tokens` (bead yonk-5ns.5): the scenario runner on a fixture
//! repo. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::enospc;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const APP_TS: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function sub(a: number, b: number): number {\n  return a - b;\n}\n";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = enospc::output_ok(
        Command::new("git")
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output(),
        "running git",
    );
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn commit(dir: &Path, rel: &str, text: &str, msg: &str) -> String {
    let p = dir.join(rel);
    enospc::io_ok(
        std::fs::create_dir_all(p.parent().unwrap()),
        "creating the fixture dirs",
    );
    enospc::io_ok(std::fs::write(p, text), "writing a test file");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"]).trim()[..12].to_string()
}

/// A repo whose newest commit changes only the README, so the runner must
/// skip it for the TypeScript commit before it.
fn fixture() -> (TempDir, String, String) {
    let dir = scratch("bench-tokens");
    git(&dir, &["init", "-q", "-b", "main"]);
    commit(&dir, "src/app.ts", APP_TS, "app: add and sub");
    commit(&dir, "README.md", "# app\n", "docs: readme");
    let ts = commit(
        &dir,
        "src/app.ts",
        &format!(
            "{APP_TS}\nexport function mul(a: number, b: number): number {{\n  return a * b;\n}}\n"
        )
        .replace("a + b", "b + a"),
        "app: mul",
    );
    let docs = commit(&dir, "README.md", "# app\n\nMaths.\n", "docs: more readme");
    (dir, ts, docs)
}

/// Runs a private snapshot of yonk (it is also the merge driver of the
/// conflict scenarios), so a relink mid-test cannot flake it.
fn yonk(dir: &Path, args: &[&str]) -> Output {
    let bin = scratch("bench-tokens-bin");
    let snap = yonk_snapshot::YonkSnapshot::new(&bin);
    enospc::output_ok(
        Command::new(snap.path())
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(args)
            .output(),
        "running yonk bench tokens",
    )
}

/// A fresh scratch directory (the fallible [`TempDir::try_new`], bead
/// yonk-6tbj): a full disk is an environment error, not a panic about the
/// temp dir.
fn scratch(tag: &str) -> TempDir {
    enospc::io_ok(TempDir::try_new(tag), "creating a scratch dir")
}

/// Bead yonk-6tbj: `try_new` makes the same fresh, unique, dropped-with-
/// everything scratch dir `new` does; the caller decides how a failure
/// reads.
#[test]
fn try_new_makes_the_same_scratch_dir_as_new() {
    let a = scratch("bench-tokens-try");
    let b = scratch("bench-tokens-try");
    assert!(a.is_dir() && b.is_dir());
    assert_ne!(a.path(), b.path());
    let name = a.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with(&format!("yonk-bench-tokens-try-{}-", std::process::id())),
        "{name}"
    );
    let plain = TempDir::new("bench-tokens-plain");
    assert!(plain.is_dir());
    assert_ne!(a.path(), plain.path());
}

fn run_json(dir: &Path, args: &[&str]) -> Value {
    let out = yonk(dir, args);
    assert_eq!(
        out.status.code(),
        Some(0),
        "yonk {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn runs_every_scenario_on_a_fixture_repo_and_leaves_it_untouched() {
    let (dir, ts, _) = fixture();
    let before = git(&dir, &["status", "--porcelain"]);
    let doc = run_json(&dir, &["bench", "tokens", "--json"]);

    assert_eq!(doc["schema"], "yonk/bench-tokens");
    assert!(doc["method"].as_str().unwrap().contains("bytes / 4"));
    let repo = &doc["repos"][0];
    assert_eq!(repo["commit"], ts.as_str(), "skips the README-only commit");
    let names: Vec<&str> = repo["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "status",
            "log -20",
            "diff of a recent commit",
            "orient",
            "conflict read",
            "conflict resolve"
        ]
    );
    for s in repo["scenarios"].as_array().unwrap() {
        for side in ["git", "yonk"] {
            let t = s[side]["tokens"].as_u64().unwrap();
            let b = s[side]["bytes"].as_u64().unwrap();
            assert!(t > 0, "{} {side}: no tokens", s["name"]);
            assert!(
                t >= b.div_ceil(4) && t <= b.div_ceil(4) + 3,
                "{} {side}",
                s["name"]
            );
            let cmds = s[side]["commands"].as_array().unwrap();
            assert!(!cmds.is_empty(), "{} {side}: no commands", s["name"]);
        }
    }
    let diff = &repo["scenarios"][2];
    assert_eq!(diff["git"]["commands"][0], format!("git diff {ts}~1 {ts}"));
    assert_eq!(
        diff["yonk"]["commands"][0],
        format!("yonk diff {ts}~1..{ts}")
    );
    let resolve = &repo["scenarios"][5];
    assert_eq!(
        resolve["yonk"]["commands"][0],
        "yonk resolve src/cart.ts::total --with -"
    );

    // The temporary worktree is gone and the checkout is as it was.
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&dir, &["status", "--porcelain"]), before);
}

#[test]
fn commit_picks_where_to_look_and_markdown_renders_the_run() {
    let (dir, ts, docs) = fixture();
    let doc = run_json(&dir, &["bench", "tokens", ".", "--commit", &docs, "--json"]);
    assert_eq!(doc["repos"][0]["commit"], ts.as_str());

    let run = dir.join("run.json");
    enospc::io_ok(
        std::fs::write(&run, serde_json::to_string(&doc).unwrap()),
        "writing the run file",
    );
    let out = yonk(
        &dir,
        &["bench", "tokens", "--markdown", run.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0));
    let md = String::from_utf8(out.stdout).unwrap();
    assert!(
        md.starts_with("<!-- Generated by `yonk bench tokens --markdown"),
        "{md}"
    );
    assert!(md.contains(&format!("(commit `{ts}`)")), "{md}");
    assert!(md.contains("| conflict resolve |"), "{md}");
}

#[test]
fn a_repo_without_a_parsed_commit_is_an_error_not_a_panic() {
    let dir = scratch("bench-tokens-none");
    git(&dir, &["init", "-q", "-b", "main"]);
    commit(&dir, "README.md", "# x\n", "one");
    commit(&dir, "README.md", "# y\n", "two");
    let out = yonk(&dir, &["bench", "tokens"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("changes a file Yonk parses"), "{err}");
}

/// Ctrl-C mid-run (bead yonk-a4j0): the run exits 130 and leaves no temp
/// worktree, no `.git/worktrees` entry and no scratch dir behind. A `git`
/// shim on PATH holds `git log -5` (the orient scenario, inside the temp
/// worktree) until the test has sent SIGINT.
#[cfg(unix)]
#[test]
fn ctrl_c_mid_run_removes_the_temp_worktree() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let (dir, _, _) = fixture();
    let before = git(&dir, &["status", "--porcelain"]);
    let shim = scratch("bench-tokens-shim");
    let tmp = scratch("bench-tokens-tmp");
    let real = enospc::output_ok(
        Command::new("sh").args(["-c", "command -v git"]).output(),
        "finding git on PATH",
    );
    let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
    let marker = shim.join("held");
    let release = shim.join("release");
    enospc::io_ok(
        std::fs::write(
            shim.join("git"),
            format!(
                "#!/bin/sh\ncase \" $* \" in *' log -5 '*)\n  : > '{m}'\n  i=0; while [ ! -e '{r}' ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done ;;\nesac\nexec '{real}' \"$@\"\n",
                m = marker.display(),
                r = release.display(),
            ),
        ),
        "writing the git shim",
    );
    enospc::io_ok(
        std::fs::set_permissions(shim.join("git"), std::fs::Permissions::from_mode(0o755)),
        "making the git shim executable",
    );

    let bin = scratch("bench-tokens-bin");
    let snap = yonk_snapshot::YonkSnapshot::new(&bin);
    let path = format!(
        "{}:{}",
        shim.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut child = enospc::io_ok(
        Command::new(snap.path())
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", path)
            .env("TMPDIR", tmp.path())
            .args(["bench", "tokens", "--json"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn(),
        "starting yonk bench tokens",
    );

    let start = Instant::now();
    while !marker.exists() {
        let waited = enospc::io_ok(child.try_wait(), "waiting for yonk bench tokens");
        if let Some(status) = waited {
            let out = enospc::io_ok(child.wait_with_output(), "waiting for yonk bench tokens");
            panic!(
                "yonk exited {status} before orient: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "orient never ran"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Mid-run, the temp worktree is there.
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 2);
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&child),
        rustix::process::Signal::INT,
    )
    .unwrap();
    // Let the held `git log -5` finish only after the signal has landed.
    std::thread::sleep(Duration::from_millis(200));
    enospc::io_ok(std::fs::write(&release, ""), "releasing the git shim");
    let out = enospc::io_ok(child.wait_with_output(), "waiting for yonk bench tokens");

    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{err}");
    assert!(err.contains("interrupted"), "{err}");
    assert!(out.stdout.is_empty(), "no partial result on stdout");
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 1);
    let admin = dir.join(".git/worktrees");
    assert!(
        !admin.exists() || std::fs::read_dir(&admin).unwrap().next().is_none(),
        "a .git/worktrees entry is left"
    );
    let left: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "scratch left in TMPDIR: {left:?}");
    assert_eq!(git(&dir, &["status", "--porcelain"]), before);
}
