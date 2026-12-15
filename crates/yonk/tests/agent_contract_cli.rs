//! The agent contract (bead yonk-dff.5), end to end through the built binary:
//! `yonk capabilities --json`, `yonk/error` documents in `--json` mode, and
//! `--dry-run` writing nothing for the commands that write. Offline: only a
//! local `git init`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// A fresh git repo under the temp dir, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = scratch(name);
        let st = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git is installed");
        assert!(st.success(), "git init failed");
        Repo(dir)
    }

    fn board(&self) -> PathBuf {
        self.0.join(".git").join("yonk").join("claims.json")
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An empty directory (not a repository) under the temp dir.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-contract-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("YONK_STATS", "0")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .output()
        .expect("run yonk")
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("yonk exited normally")
}

/// stdout as exactly one line of JSON.
fn doc(o: &Output) -> Value {
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        out.trim_end().lines().count(),
        1,
        "stdout: {out}\nstderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_str(out.trim()).expect("stdout is JSON")
}

fn assert_error(o: &Output, code_name: &str, exit: i32) -> Value {
    assert_eq!(
        code(o),
        exit,
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let d = doc(o);
    assert_eq!(d["schema"], "yonk/error");
    assert_eq!(d["schema_version"], 1);
    assert_eq!(d["code"], code_name, "{d}");
    assert_eq!(d["exit_code"], exit);
    assert!(!d["message"].as_str().unwrap().is_empty());
    assert!(!d["next_step"].as_str().unwrap().is_empty());
    assert!(d["retryable"].is_boolean());
    // The text form still goes to stderr.
    assert!(!o.stderr.is_empty());
    d
}

#[test]
fn capabilities_json_lists_every_command() {
    let dir = scratch("caps");
    let o = yonk(&dir, &["capabilities", "--json"]);
    assert_eq!(code(&o), 0);
    let d = doc(&o);
    assert_eq!(d["schema"], "yonk/capabilities");
    assert_eq!(d["yonk_version"], env!("CARGO_PKG_VERSION"));
    let names: Vec<&str> = d["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for want in [
        "setup",
        "merge",
        "claim",
        "who",
        "queue run",
        "capabilities",
    ] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }
    let claim = d["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "claim")
        .unwrap();
    assert_eq!(claim["changes_files"], true);
    assert_eq!(claim["dry_run"], "preview");
    assert!(claim["exit_codes"]["4"].is_string());
    assert!(d["error_codes"].as_array().unwrap().len() >= 10);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn json_errors_carry_a_code_and_a_next_step() {
    let repo = Repo::new("errors");
    // Rejected by clap: still a JSON document.
    assert_error(&yonk(&repo.0, &["who", "--json", "--bogus"]), "usage", 2);
    // Rejected by the claim board.
    assert_error(
        &yonk(&repo.0, &["claim", "--json", "--ttl", "soon", "a.ts"]),
        "invalid-argument",
        2,
    );
    // Missing input file.
    assert_error(
        &yonk(&repo.0, &["merge", "--json", "nope", "nope", "nope"]),
        "not-found",
        2,
    );
    // A refused --dry-run runs nothing (mcp would otherwise serve stdin).
    let d = assert_error(&yonk(&repo.0, &["--dry-run", "mcp", "--json"]), "usage", 2);
    assert!(d["message"].as_str().unwrap().contains("--json"));
    assert_error(
        &yonk(&repo.0, &["--dry-run", "queue", "run", "--json"]),
        "usage",
        2,
    );
    let d = assert_error(
        &yonk(&repo.0, &["--dry-run", "who", "--sync", "--json"]),
        "dry-run-unsupported",
        2,
    );
    assert!(d["message"].as_str().unwrap().contains("drop --sync"));
    // Commands that reserve exit 2 for a result report errors with exit 1.
    let outside = scratch("errors-outside");
    assert_error(&yonk(&outside, &["who", "--json"]), "not-a-repo", 2);
    assert_error(
        &yonk(&outside, &["radar", "--json", "a.ts"]),
        "not-a-repo",
        1,
    );
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn text_mode_errors_are_unchanged() {
    let repo = Repo::new("text");
    let o = yonk(&repo.0, &["claim", "--ttl", "soon", "a.ts"]);
    assert_eq!(code(&o), 2);
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).starts_with("yonk: "));
    let o = yonk(&repo.0, &["--dry-run", "mcp"]);
    assert_eq!(code(&o), 2);
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).contains("has no dry run"));
}

#[test]
fn claim_dry_run_writes_nothing() {
    let repo = Repo::new("claim");
    let o = yonk(&repo.0, &["--dry-run", "claim", "--agent", "a", "x.ts::f"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("would claim x.ts::f as a"));
    assert!(!repo.board().exists(), "dry run created the board");

    // A real claim by another agent: the dry run sees the overlap, exits 4
    // like the real run, and leaves the board byte for byte as it was.
    assert_eq!(code(&yonk(&repo.0, &["claim", "--agent", "b", "x.ts"])), 0);
    let before = std::fs::read(repo.board()).unwrap();
    let o = yonk(
        &repo.0,
        &["claim", "--json", "--dry-run", "--agent", "a", "x.ts::f"],
    );
    assert_eq!(code(&o), 4);
    let d = doc(&o);
    assert_eq!(d["schema"], "yonk/claim");
    assert_eq!(d["dry_run"], true);
    assert_eq!(d["claimed"], false);
    assert_eq!(d["conflicts"][0]["agent"], "b");
    let o = yonk(
        &repo.0,
        &[
            "claim",
            "--json",
            "--dry-run",
            "--force",
            "--agent",
            "a",
            "x.ts::f",
        ],
    );
    assert_eq!(code(&o), 0);
    assert_eq!(doc(&o)["claimed"], true);

    // Release: counted, not removed.
    let o = yonk(
        &repo.0,
        &["claim", "--json", "--dry-run", "--release", "--agent", "b"],
    );
    assert_eq!(code(&o), 0);
    let d = doc(&o);
    assert_eq!(
        (d["released"].clone(), d["dry_run"].clone()),
        (1.into(), true.into())
    );
    assert_eq!(std::fs::read(repo.board()).unwrap(), before);

    // The real run reports dry_run: false.
    let o = yonk(&repo.0, &["claim", "--json", "--agent", "c", "y.ts"]);
    assert_eq!(doc(&o)["dry_run"], false);
}

#[test]
fn merge_dry_run_leaves_ours_untouched() {
    let dir = scratch("merge");
    let w = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
    w(
        "base.py",
        "def f():\n    return 1\n\ndef g():\n    return 2\n",
    );
    w(
        "ours.py",
        "def f():\n    return 10\n\ndef g():\n    return 2\n",
    );
    w(
        "theirs.py",
        "def f():\n    return 1\n\ndef g():\n    return 20\n",
    );
    let ours_before = std::fs::read(dir.join("ours.py")).unwrap();

    let o = yonk(
        &dir,
        &[
            "--dry-run",
            "merge",
            "--json",
            "base.py",
            "ours.py",
            "theirs.py",
            "m.py",
        ],
    );
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    let d = doc(&o);
    assert_eq!(d["schema"], "yonk/merge");
    assert_eq!(
        (d["clean"].clone(), d["dry_run"].clone()),
        (true.into(), true.into())
    );
    assert_eq!(std::fs::read(dir.join("ours.py")).unwrap(), ours_before);

    // A conflict: exit 1 as in the real run, and still nothing written.
    w(
        "theirs.py",
        "def f():\n    return 99\n\ndef g():\n    return 2\n",
    );
    let o = yonk(
        &dir,
        &[
            "merge",
            "--dry-run",
            "-o",
            "out.py",
            "base.py",
            "ours.py",
            "theirs.py",
        ],
    );
    assert_eq!(code(&o), 1);
    assert!(String::from_utf8_lossy(&o.stdout).contains("would write out.py (1 conflict(s))"));
    assert!(!dir.join("out.py").exists());
    assert_eq!(std::fs::read(dir.join("ours.py")).unwrap(), ours_before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn setup_global_dry_run_writes_nothing() {
    let repo = Repo::new("setup");
    let o = yonk(&repo.0, &["--dry-run", "setup"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!repo.0.join(".gitattributes").exists());
}
