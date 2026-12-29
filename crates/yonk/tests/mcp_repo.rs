//! `yonk mcp --repo <dir>`: serve a repository's claim board when the MCP
//! client starts the server outside the workspace.

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use test_support::TempDir;

use serde_json::{json, Value};

/// A fresh scratch directory (not a git repo) under the temp dir, removed
/// when the guard drops.
fn scratch(name: &str) -> TempDir {
    TempDir::new(&format!("mcp-repo-{name}"))
}

fn git_init(dir: &Path) {
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git init");
}

/// Run `yonk mcp <extra>` with working directory `cwd`, feeding `lines`.
/// GIT_CEILING_DIRECTORIES stops git from finding a repo above the temp dir.
fn run(cwd: &Path, extra: &[&str], lines: &[Value]) -> Output {
    let ceiling = std::env::temp_dir();
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .args(extra)
        .current_dir(cwd)
        .env_remove("YONK_AGENT_ID")
        .env("YONK_AGENT", "agent-r")
        .env("GIT_CEILING_DIRECTORIES", &ceiling)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn yonk mcp");
    {
        let mut stdin = child.stdin.take().unwrap();
        for l in lines {
            // The server may exit before reading (bad --repo); ignore EPIPE.
            let _ = writeln!(stdin, "{l}");
        }
    }
    child.wait_with_output().unwrap()
}

fn responses(out: &Output) -> Vec<Value> {
    String::from_utf8(out.stdout.clone())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("each output line is JSON"))
        .collect()
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
           "params":{"name":name,"arguments":arguments}})
}

fn payload(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// Claim then who, started from `outside` with `--repo <arg>`; the claim
/// must land on `repo`'s board.
fn claim_via_repo_flag(outside: &Path, repo: &Path, arg: &Path) {
    let out = run(
        outside,
        &["--repo", arg.to_str().unwrap()],
        &[
            call(1, "claim", json!({"targets":["src/a.ts::foo"]})),
            call(2, "who", json!({})),
        ],
    );
    assert!(out.status.success(), "{out:?}");
    let resp = responses(&out);
    assert_eq!(resp.len(), 2);
    assert_eq!(payload(&resp[0])["claimed"], true);
    let who = payload(&resp[1]);
    assert_eq!(who.as_array().unwrap().len(), 1, "{who}");
    assert_eq!(who[0]["target"], "src/a.ts::foo");
    assert_eq!(who[0]["agent"], "agent-r");
    assert!(
        repo.join(".git/yonk/claims.json").is_file(),
        "board written inside the --repo repository"
    );
}

#[test]
fn repo_flag_serves_that_repo_from_outside_the_workspace() {
    let base = scratch("root");
    let (repo, outside) = (base.join("repo"), base.join("elsewhere"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    git_init(&repo);
    claim_via_repo_flag(&outside, &repo, &repo);
    assert!(!outside.join(".git").exists());
}

#[test]
fn repo_flag_accepts_a_subdirectory_and_a_relative_path() {
    let base = scratch("sub");
    let repo = base.join("repo");
    std::fs::create_dir_all(repo.join("pkg/inner")).unwrap();
    git_init(&repo);
    // Relative to the server's working directory (`base`).
    claim_via_repo_flag(&base, &repo, Path::new("repo/pkg/inner"));
}

#[test]
fn bad_repo_flag_fails_at_startup_with_a_clear_error() {
    let base = scratch("bad");
    let plain = base.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let file = base.join("file.txt");
    std::fs::write(&file, "x").unwrap();
    let cases: &[(PathBuf, &str)] = &[
        (base.join("missing"), "not a directory"),
        (file, "not a directory"),
        (plain, "not inside a git repository"),
    ];
    for (dir, want) in cases {
        let out = run(
            &base,
            &["--repo", dir.to_str().unwrap()],
            &[json!({"jsonrpc":"2.0","id":1,"method":"ping"})],
        );
        assert!(!out.status.success(), "{}: should fail", dir.display());
        assert!(out.stdout.is_empty(), "no session served");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("--repo") && err.contains(want), "{err}");
    }
}
