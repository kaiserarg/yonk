//! The orchestrator kit in `integrations/orchestrators/`: the worktree setup
//! script registers the merge driver idempotently, and the README covers the
//! four orchestrators. Runs the real `sh` script, and its PowerShell twin
//! when `pwsh` is installed, against the built `yonk` binary in a temp repo.
//! Local git only, no network.
//!
//! The PowerShell tests skip when `pwsh` is missing or crashes before it can
//! run a trivial probe script, or crashes while running the real one (a
//! `Stack overflow` or a signal before it prints anything); `YONK_TEST_PWSH`
//! names another executable. `YONK_TEST_PWSH_REQUIRED=1` turns that skip into a
//! failure; the Windows CI job (`.github/workflows/windows.yml`) sets it.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SCRIPT: &str = "integrations/orchestrators/yonk-worktree.sh";
const PS1_SCRIPT: &str = "integrations/orchestrators/yonk-worktree.ps1";
const README: &str = "integrations/orchestrators/README.md";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// Temp directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-orch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git is installed")
}

/// `PATH` with the built `yonk` first: `yonk setup` and `yonk init` refuse
/// without one.
fn path_with_built_yonk() -> std::ffi::OsString {
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_yonk"))
        .parent()
        .unwrap();
    let system = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&system)))
        .unwrap()
}

fn run_script(dir: &Path, yonk_bin: &str) -> Output {
    Command::new("sh")
        .arg(repo_root().join(SCRIPT))
        .arg(dir)
        .env("YONK_BIN", yonk_bin)
        .env("PATH", path_with_built_yonk())
        .env_remove("YONK_WORKTREE_STRICT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("sh is installed")
}

/// The PowerShell executable, or `None` (the test skips) when it is missing
/// or crashes before it can run a script. Panics instead of skipping under
/// `YONK_TEST_PWSH_REQUIRED=1`.
fn pwsh() -> Option<String> {
    let exe = std::env::var("YONK_TEST_PWSH").unwrap_or_else(|_| "pwsh".to_string());
    let required = std::env::var("YONK_TEST_PWSH_REQUIRED").as_deref() == Ok("1");
    pwsh_at(exe, required)
}

/// `exe` if it passes [`pwsh_probe`]; otherwise `None` with the reason on
/// stderr, or a panic when `required`.
fn pwsh_at(exe: String, required: bool) -> Option<String> {
    match pwsh_probe(&exe) {
        Ok(()) => Some(exe),
        Err(why) => {
            assert!(
                !required,
                "YONK_TEST_PWSH_REQUIRED=1 but `{exe}` does not run: {why}"
            );
            eprintln!("skipping: `{exe}` does not run: {why}");
            None
        }
    }
}

/// A trivial script run the way [`run_ps1`] runs the real one (same flags,
/// `-File`, a directory argument, a native `git` call, and the
/// `System.Collections.Specialized` assembly that failed to load), so a
/// PowerShell that is missing or crashes at startup (seen on a runner:
/// `Unhandled exception. System.IO.FileLoadException` before any script ran)
/// counts as absent.
/// Only the probe decides the skip: errors in the real script still fail.
const PWSH_PROBE: &str = "param([string]$Dir = '.')
if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { exit 3 }
Set-Location -LiteralPath $Dir
$null = git --version 2>$null
$null = Get-Command git -ErrorAction SilentlyContinue
$d = New-Object System.Collections.Specialized.OrderedDictionary
$d['ok'] = 1
Write-Output \"yonk-pwsh-probe-ok $($PSVersionTable.PSVersion)\"
exit 0
";

/// `Ok` when `exe` runs [`PWSH_PROBE`] to completion, else why it did not.
fn pwsh_probe(exe: &str) -> Result<(), String> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = TempDir::new(&format!("pwsh-probe-{n}"));
    let script = tmp.0.join("probe.ps1");
    std::fs::write(&script, PWSH_PROBE).map_err(|e| format!("writing the probe: {e}"))?;
    let out = Command::new(exe)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(&script)
        .arg(&tmp.0)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .map_err(|e| format!("not found ({e})"))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if out.status.success()
        && stdout(&out).contains("yonk-pwsh-probe-ok")
        && !err.contains("Unhandled exception")
    {
        return Ok(());
    }
    let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    Err(format!(
        "probe script exited with {} ({})",
        out.status,
        first.trim()
    ))
}

/// Why `out` looks like pwsh itself crashed while running the real script
/// (it printed `Stack overflow` or `Unhandled exception`, or was ended by a
/// signal, so `status.code()` is `None`) before the script printed any
/// `yonk:` line; `None` when the script ran normally, pass or fail. Seen on
/// the Linux runner after the probe had passed, so the probe cannot catch it.
fn pwsh_crash(out: &Output) -> Option<String> {
    let text = stdout(out);
    let err = String::from_utf8_lossy(&out.stderr);
    if text.lines().any(|l| l.starts_with("yonk:")) {
        return None;
    }
    let crash_line = text
        .lines()
        .chain(err.lines())
        .find(|l| l.contains("Stack overflow") || l.contains("Unhandled exception"));
    match (crash_line, out.status.code()) {
        (Some(line), _) => Some(format!("pwsh crashed ({}): {}", out.status, line.trim())),
        (None, None) => Some(format!("pwsh was killed ({})", out.status)),
        (None, Some(_)) => None,
    }
}

/// [`run_ps1`], or `None` (the test skips, printing why) when pwsh itself
/// crashed (see [`pwsh_crash`]). Panics instead under
/// `YONK_TEST_PWSH_REQUIRED=1`.
fn run_ps1_or_skip(pwsh: &str, dir: &Path, yonk_bin: &str, strict: bool) -> Option<Output> {
    let required = std::env::var("YONK_TEST_PWSH_REQUIRED").as_deref() == Ok("1");
    skip_on_crash(run_ps1(pwsh, dir, yonk_bin, strict), required)
}

/// `Some(out)` unless pwsh crashed; then `None` with the reason on stderr, or
/// a panic when `required`.
fn skip_on_crash(out: Output, required: bool) -> Option<Output> {
    match pwsh_crash(&out) {
        None => Some(out),
        Some(why) => {
            assert!(!required, "YONK_TEST_PWSH_REQUIRED=1 but {why}");
            eprintln!("skipping: {why}");
            None
        }
    }
}

fn run_ps1(pwsh: &str, dir: &Path, yonk_bin: &str, strict: bool) -> Output {
    let mut cmd = Command::new(pwsh);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(repo_root().join(PS1_SCRIPT))
        .arg(dir)
        .env("YONK_BIN", yonk_bin)
        .env("PATH", path_with_built_yonk())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE");
    if strict {
        cmd.env("YONK_WORKTREE_STRICT", "1");
    } else {
        cmd.env_remove("YONK_WORKTREE_STRICT");
    }
    cmd.output().expect("pwsh runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn orchestrator_script_is_idempotent() {
    let tmp = TempDir::new("idem");
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(git(&repo, &["init", "-q"]).status.success());
    // A pre-existing attributes line must survive untouched.
    std::fs::write(repo.join(".gitattributes"), "*.png binary\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_yonk");
    for run in 1..=2 {
        let out = run_script(&repo, bin);
        assert!(
            out.status.success(),
            "run {run}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = stdout(&out);
        assert_eq!(
            text.lines().count(),
            1,
            "run {run} prints one line: {text:?}"
        );
        assert!(
            text.starts_with("yonk: merge driver ready in "),
            "run {run}: {text:?}"
        );
    }

    // git config: exactly one value per key.
    for key in ["merge.yonk.driver", "merge.yonk.name"] {
        let out = git(&repo, &["config", "--local", "--get-all", key]);
        assert!(out.status.success(), "{key} is set");
        assert_eq!(stdout(&out).lines().count(), 1, "{key}: {}", stdout(&out));
    }
    let driver = stdout(&git(&repo, &["config", "--get", "merge.yonk.driver"]));
    assert!(driver.trim_start().starts_with("yonk merge"), "{driver}");

    // .gitattributes: one yonk block, one entry per pattern, user line kept.
    let attrs = std::fs::read_to_string(repo.join(".gitattributes")).unwrap();
    assert_eq!(attrs.matches("# >>> yonk").count(), 1, "{attrs}");
    assert_eq!(attrs.matches("# <<< yonk").count(), 1, "{attrs}");
    assert_eq!(
        attrs.lines().filter(|l| *l == "*.ts merge=yonk").count(),
        1,
        "{attrs}"
    );
    assert_eq!(attrs.matches("*.png binary").count(), 1, "{attrs}");

    // Git actually routes a TypeScript file to the driver.
    let check = stdout(&git(&repo, &["check-attr", "merge", "--", "src/a.ts"]));
    assert!(check.trim_end().ends_with("merge: yonk"), "{check}");
}

#[test]
fn orchestrator_script_works_in_a_linked_worktree() {
    let tmp = TempDir::new("wt");
    let main = tmp.0.join("main");
    std::fs::create_dir_all(&main).unwrap();
    assert!(git(&main, &["init", "-q", "-b", "main"]).status.success());
    std::fs::write(main.join("a.ts"), "export const a = 1;\n").unwrap();
    assert!(git(&main, &["add", "-A"]).status.success());
    let commit = git(
        &main,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "-m",
            "base",
        ],
    );
    assert!(commit.status.success());
    let wt = tmp.0.join("agent-1");
    let add = git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/1",
            wt.to_str().unwrap(),
        ],
    );
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );

    let out = run_script(&wt, env!("CARGO_BIN_EXE_yonk"));
    assert!(out.status.success());
    assert_eq!(stdout(&out).lines().count(), 1);
    // The driver config lands in the shared repo config, so the main checkout sees it.
    let driver = git(&main, &["config", "--get-all", "merge.yonk.driver"]);
    assert_eq!(stdout(&driver).lines().count(), 1);
    assert!(wt.join(".gitattributes").is_file());
}

#[test]
fn orchestrator_script_fails_open() {
    let tmp = TempDir::new("open");
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(git(&repo, &["init", "-q"]).status.success());
    let not_repo = tmp.0.join("plain");
    std::fs::create_dir_all(&not_repo).unwrap();

    let cases: &[(&Path, &str, &str)] = &[
        (&repo, "/nonexistent/yonk-missing", "yonk not found"),
        (
            &not_repo,
            env!("CARGO_BIN_EXE_yonk"),
            "not a git repository",
        ),
    ];
    for (dir, bin, reason) in cases {
        let out = run_script(dir, bin);
        assert!(out.status.success(), "{reason}: exits 0");
        let text = stdout(&out);
        assert_eq!(text.lines().count(), 1, "{text:?}");
        assert!(text.starts_with("yonk: skipped"), "{text:?}");
        assert!(text.contains(reason), "{text:?}");
    }
    assert!(!repo.join(".gitattributes").exists());
}

#[test]
fn orchestrator_readme_covers_four_tools() {
    let readme = std::fs::read_to_string(repo_root().join(README)).unwrap();
    let headings: Vec<&str> = readme
        .lines()
        .filter_map(|l| l.strip_prefix("## "))
        .map(str::trim)
        .collect();
    // Vibe Kanban, whose company shut down, comes after the others.
    let tools = ["Conductor", "OpenHands", "Claude Squad", "Vibe Kanban"];
    let sections: Vec<&str> = headings
        .iter()
        .copied()
        .filter(|h| tools.contains(h))
        .collect();
    assert_eq!(sections, tools, "README tool sections in {headings:?}");
    // The table says for each tool whether its merges run the driver.
    let table = readme
        .split("\n## Which merges use Yonk\n")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("README has a `## Which merges use Yonk` table");
    for tool in tools.into_iter().chain(["GitButler", "Jujutsu"]) {
        assert!(
            table.contains(&format!("\n| {tool} |")),
            "no row for {tool}"
        );
    }
    // The scripts the README names exist.
    for script in ["yonk-worktree.sh", "yonk-worktree.ps1"] {
        assert!(readme.contains(script), "README mentions {script}");
        assert!(repo_root()
            .join("integrations/orchestrators")
            .join(script)
            .is_file());
    }
}

#[test]
fn orchestrator_ps1_is_idempotent() {
    let Some(pwsh) = pwsh() else { return };
    let tmp = TempDir::new("ps1-idem");
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(git(&repo, &["init", "-q"]).status.success());
    std::fs::write(repo.join(".gitattributes"), "*.png binary\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_yonk");
    for run in 1..=2 {
        let Some(out) = run_ps1_or_skip(&pwsh, &repo, bin, false) else {
            return;
        };
        let text = stdout(&out);
        assert!(
            out.status.success(),
            "run {run}: {text} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            text.lines().count(),
            1,
            "run {run} prints one line: {text:?}"
        );
        assert!(
            text.starts_with("yonk: merge driver ready in "),
            "run {run}: {text:?}"
        );
    }

    for key in ["merge.yonk.driver", "merge.yonk.name"] {
        let out = git(&repo, &["config", "--local", "--get-all", key]);
        assert!(out.status.success(), "{key} is set");
        assert_eq!(stdout(&out).lines().count(), 1, "{key}: {}", stdout(&out));
    }
    let attrs = std::fs::read_to_string(repo.join(".gitattributes")).unwrap();
    assert_eq!(attrs.matches("# >>> yonk").count(), 1, "{attrs}");
    assert_eq!(attrs.matches("*.png binary").count(), 1, "{attrs}");
    let check = stdout(&git(&repo, &["check-attr", "merge", "--", "src/a.ts"]));
    assert!(check.trim_end().ends_with("merge: yonk"), "{check}");
}

#[test]
fn orchestrator_ps1_fails_open_and_strict_fails() {
    let Some(pwsh) = pwsh() else { return };
    let tmp = TempDir::new("ps1-open");
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(git(&repo, &["init", "-q"]).status.success());
    let not_repo = tmp.0.join("plain");
    std::fs::create_dir_all(&not_repo).unwrap();
    let missing_dir = tmp.0.join("missing");
    let missing_bin = tmp.0.join("no-such-yonk");
    let missing_bin = missing_bin.to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_yonk");

    let cases: &[(&Path, &str, &str)] = &[
        (&repo, missing_bin, "yonk not found"),
        (&not_repo, bin, "not a git repository"),
        (&missing_dir, bin, "no such directory"),
    ];
    for (dir, yonk, reason) in cases {
        for strict in [false, true] {
            let Some(out) = run_ps1_or_skip(&pwsh, dir, yonk, strict) else {
                return;
            };
            let want = if strict { 1 } else { 0 };
            assert_eq!(out.status.code(), Some(want), "{reason} (strict={strict})");
            let text = stdout(&out);
            assert_eq!(text.lines().count(), 1, "{text:?}");
            assert!(text.starts_with("yonk: skipped"), "{text:?}");
            assert!(text.contains(reason), "{text:?}");
        }
    }
    assert!(!repo.join(".gitattributes").exists());
}

/// A pwsh that is missing, or starts but crashes or exits non-zero before the
/// probe finishes, counts as absent (the ps1 tests skip); one that runs the
/// probe counts as present. Fake executables are `sh` scripts.
#[cfg(unix)]
#[test]
fn pwsh_probe_treats_a_crashing_pwsh_as_absent() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("fake-pwsh");
    let crash = "echo 'Unhandled exception. System.IO.FileLoadException: \
The given assembly name was invalid.' >&2; exit 134";
    let cases: &[(&str, &str, bool)] = &[
        ("crashes", crash, false),
        ("exits-1", "exit 1", false),
        ("silent-ok", "exit 0", false),
        (
            "crash-exit-0",
            "echo yonk-pwsh-probe-ok; echo 'Unhandled exception.' >&2; exit 0",
            false,
        ),
        ("works", "echo yonk-pwsh-probe-ok 7.4.0; exit 0", true),
    ];
    for (name, body, present) in cases {
        let exe = tmp.0.join(name);
        std::fs::write(&exe, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let exe = exe.to_str().unwrap().to_string();
        assert_eq!(pwsh_probe(&exe).is_ok(), *present, "{name}");
        assert_eq!(pwsh_at(exe.clone(), false).is_some(), *present, "{name}");
        if !present {
            let required = std::panic::catch_unwind(|| pwsh_at(exe.clone(), true));
            assert!(required.is_err(), "{name}: required pwsh must fail");
        }
    }
    let missing = tmp.0.join("no-such-pwsh").to_str().unwrap().to_string();
    assert!(pwsh_probe(&missing).is_err());
    assert!(pwsh_at(missing, false).is_none());
}

/// A pwsh that crashes mid-script (`Stack overflow`, or killed by a signal)
/// before the script prints a `yonk:` line is classified as a crash and the
/// test skips; a normal failing run is not, so the test still fails on it.
#[cfg(unix)]
#[test]
fn pwsh_crash_classifier_skips_only_real_crashes() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    let exited = |code: i32| ExitStatus::from_raw(code << 8);
    let signal = |sig: i32| ExitStatus::from_raw(sig);
    let output = |status: ExitStatus, out: &str, err: &str| Output {
        status,
        stdout: out.as_bytes().to_vec(),
        stderr: err.as_bytes().to_vec(),
    };
    let cases: &[(&str, Output, bool)] = &[
        (
            "stack overflow on stdout",
            output(exited(134), "Stack overflow.\n", ""),
            true,
        ),
        (
            "stack overflow on stderr",
            output(exited(0), "", "Stack overflow.\n   at X\n"),
            true,
        ),
        (
            "stack overflow and signal",
            output(signal(6), "", "Stack overflow.\n"),
            true,
        ),
        ("killed by a signal", output(signal(11), "", ""), true),
        (
            "unhandled exception",
            output(exited(134), "", "Unhandled exception. Boom\n"),
            true,
        ),
        (
            "normal failure",
            output(exited(1), "", "Something broke\n"),
            false,
        ),
        (
            "strict skip exits 1",
            output(exited(1), "yonk: skipped (yonk not found)\n", ""),
            false,
        ),
        ("silent wrong exit", output(exited(2), "", ""), false),
        (
            "success",
            output(exited(0), "yonk: merge driver ready in /r\n", ""),
            false,
        ),
        (
            "crash after the script printed",
            output(
                signal(6),
                "yonk: merge driver ready in /r\n",
                "Stack overflow.\n",
            ),
            false,
        ),
    ];
    for (name, out, crashed) in cases {
        assert_eq!(pwsh_crash(out).is_some(), *crashed, "{name}");
        let kept = skip_on_crash(out.clone(), false);
        assert_eq!(kept.is_none(), *crashed, "{name}");
        if *crashed {
            let required = std::panic::catch_unwind(|| skip_on_crash(out.clone(), true));
            assert!(required.is_err(), "{name}: required pwsh must fail");
        } else {
            assert!(skip_on_crash(out.clone(), true).is_some(), "{name}");
        }
    }
}

const HOOK: &str = "integrations/orchestrators/yonk-post-checkout.sh";

#[cfg(unix)]
/// A committed repository at `dir` with one TypeScript file, on branch `main`.
fn committed_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    assert!(git(dir, &["init", "-q", "-b", "main"]).status.success());
    std::fs::write(dir.join("a.ts"), "export const a = 1;\n").unwrap();
    assert!(git(dir, &["add", "-A"]).status.success());
    let commit = git(
        dir,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "-m",
            "base",
        ],
    );
    assert!(commit.status.success());
}

#[cfg(unix)]
/// Installs the hook as the README says: `post-checkout` plus
/// `yonk-worktree.sh` next to it, in the repository's hooks directory.
fn install_hook(repo: &Path) {
    let hooks = stdout(&git(repo, &["rev-parse", "--git-path", "hooks"]));
    let hooks = repo.join(hooks.trim());
    std::fs::create_dir_all(&hooks).unwrap();
    let dst = hooks.join("post-checkout");
    std::fs::copy(repo_root().join(HOOK), &dst).unwrap();
    std::fs::copy(repo_root().join(SCRIPT), hooks.join("yonk-worktree.sh")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
/// `git worktree add` exactly as Claude Squad runs it (new branch at a commit),
/// with the yonk binary on PATH under the name `yonk`.
/// `yonk_bin` sets `YONK_BIN`, which `yonk-worktree.sh` honours.
fn claude_squad_worktree_add(
    repo: &Path,
    wt: &Path,
    branch: &str,
    path_env: &str,
    yonk_bin: Option<&str>,
) -> Output {
    let head = stdout(&git(repo, &["rev-parse", "HEAD"]));
    let mut cmd = Command::new("git");
    if let Some(bin) = yonk_bin {
        cmd.env("YONK_BIN", bin);
    } else {
        cmd.env_remove("YONK_BIN");
    }
    cmd.args(["worktree", "add", "-b", branch])
        .arg(wt)
        .arg(head.trim())
        .current_dir(repo)
        .env("PATH", path_env)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_WORKTREE_SCRIPT")
        .env_remove("YONK_WORKTREE_STRICT")
        .output()
        .expect("git is installed")
}

#[cfg(unix)]
/// PATH with a directory holding `yonk` (a copy of the built binary) first.
fn path_with_yonk(bin_dir: &Path) -> String {
    std::fs::create_dir_all(bin_dir).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_yonk"), bin_dir.join("yonk")).unwrap();
    format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

#[cfg(unix)]
#[test]
fn claude_squad_post_checkout_hook_sets_up_new_worktrees() {
    let tmp = TempDir::new("cs-hook");
    let main = tmp.0.join("main");
    committed_repo(&main);
    install_hook(&main);
    let path_env = path_with_yonk(&tmp.0.join("bin"));

    // Two sessions, as Claude Squad creates them: each worktree gets the block.
    for n in 1..=2 {
        let wt = tmp.0.join(format!("session-{n}"));
        let out = claude_squad_worktree_add(&main, &wt, &format!("cs/s{n}"), &path_env, None);
        assert!(
            out.status.success(),
            "worktree add {n}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let said = hook_output(&out);
        assert_eq!(said.matches("yonk:").count(), 1, "{said}");
        assert!(said.contains("yonk: merge driver ready in "), "{said}");
        let attrs = std::fs::read_to_string(wt.join(".gitattributes")).unwrap();
        assert_eq!(attrs.matches("# >>> yonk").count(), 1, "{attrs}");
        let check = stdout(&git(&wt, &["check-attr", "merge", "--", "src/a.ts"]));
        assert!(check.trim_end().ends_with("merge: yonk"), "{check}");
    }
    // The driver lands once in the shared config.
    let driver = git(&main, &["config", "--get-all", "merge.yonk.driver"]);
    assert_eq!(stdout(&driver).lines().count(), 1, "{}", stdout(&driver));

    // An ordinary checkout in an existing worktree does nothing.
    let wt = tmp.0.join("session-1");
    std::fs::remove_file(wt.join(".gitattributes")).unwrap();
    let out = Command::new("git")
        .args(["checkout", "-q", "-b", "cs/other"])
        .current_dir(&wt)
        .env("PATH", &path_env)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!hook_output(&out).contains("yonk:"));
    assert!(!wt.join(".gitattributes").exists());
}

#[cfg(unix)]
#[test]
fn claude_squad_post_checkout_hook_fails_open() {
    let tmp = TempDir::new("cs-open");
    let main = tmp.0.join("main");
    committed_repo(&main);
    install_hook(&main);

    // yonk is missing: the session is still created, with one skipped line.
    let path_env = std::env::var("PATH").unwrap_or_default();
    let missing = Some("/nonexistent/yonk-missing");
    let wt = tmp.0.join("session");
    let out = claude_squad_worktree_add(&main, &wt, "cs/s", &path_env, missing);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Git sends hook output to stderr.
    let said = hook_output(&out);
    assert_eq!(said.matches("yonk:").count(), 1, "{said}");
    assert!(said.contains("yonk: skipped"), "{said}");
    assert!(said.contains("yonk not found"), "{said}");
    assert!(wt.join("a.ts").is_file());
    assert!(!wt.join(".gitattributes").exists());

    // yonk-worktree.sh missing next to the hook: still exit 0, one skipped line.
    let hooks = stdout(&git(&main, &["rev-parse", "--git-path", "hooks"]));
    std::fs::remove_file(main.join(hooks.trim()).join("yonk-worktree.sh")).unwrap();
    let wt2 = tmp.0.join("session-2");
    let out = claude_squad_worktree_add(&main, &wt2, "cs/s2", &path_env, None);
    assert!(out.status.success());
    let said = hook_output(&out);
    assert!(said.contains("yonk-worktree.sh not found"), "{said}");
}

#[cfg(unix)]
/// Everything git printed, stdout and stderr (hooks print to stderr).
fn hook_output(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn claude_squad_readme_documents_the_hook() {
    let readme = std::fs::read_to_string(repo_root().join(README)).unwrap();
    let section = readme
        .split("\n## Claude Squad\n")
        .nth(1)
        .and_then(|s| s.split("\n## ").next())
        .expect("README has a Claude Squad section");
    for needle in [
        "yonk-post-checkout.sh",
        "post-checkout",
        "git worktree add",
        "claude_squad_post_checkout_hook_sets_up_new_worktrees",
    ] {
        assert!(
            section.contains(needle),
            "Claude Squad section names {needle}"
        );
    }
    assert!(repo_root().join(HOOK).is_file());
}
