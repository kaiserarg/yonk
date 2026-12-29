//! `yonk who --from-hook`: feed the built binary a recorded Claude Code
//! `PreToolUse` payload in a temp repo and check what it tells Claude about
//! other agents' claims on the file. Local git only, no network.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// A recorded Claude Code `PreToolUse` payload for an `Edit`; `FILE` and
/// `CWD` are filled in per test.
const PAYLOAD: &str = r#"{
  "session_id": "abc123",
  "transcript_path": "/home/u/.claude/projects/p/abc123.jsonl",
  "cwd": "CWD",
  "permission_mode": "default",
  "hook_event_name": "PreToolUse",
  "tool_name": "Edit",
  "tool_input": {
    "file_path": "FILE",
    "old_string": "return 1;",
    "new_string": "return 10;",
    "replace_all": false
  }
}"#;

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-who-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let out = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("git is installed");
        assert!(out.status.success());
        std::fs::write(dir.join("src/a.ts"), "export function foo() {}\n").unwrap();
        Repo(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// `yonk claim` as `agent`.
    fn claim(&self, agent: &str, target: &str) {
        let out = yonk(self.path(), &["claim", "--agent", agent, target], b"", None);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs yonk in `dir` with `stdin`, as agent `me` (`YONK_AGENT`).
fn yonk(dir: &Path, args: &[&str], stdin: &[u8], me: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    cmd.args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(me) = me {
        cmd.env("YONK_AGENT", me);
    }
    let mut child = cmd.spawn().expect("run yonk");
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().expect("yonk exits")
}

fn payload(file: &str, cwd: &Path) -> Vec<u8> {
    PAYLOAD
        .replace("FILE", file)
        .replace("CWD", &cwd.to_string_lossy().replace('\\', "\\\\"))
        .into_bytes()
}

/// `yonk who --from-hook` as `me`: (exit ok, stdout, stderr).
fn hook(dir: &Path, input: &[u8], me: &str) -> (bool, String, String) {
    let out = yonk(dir, &["who", "--from-hook"], input, Some(me));
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn who_hook_reports_other_agents_claims_on_the_edited_file() {
    let repo = Repo::new("others");
    repo.claim("agent-b", "src/a.ts::foo");
    repo.claim("me", "src/a.ts::bar");
    repo.claim("agent-c", "src/other.ts");

    // Relative path against the payload's cwd, from a different process cwd.
    let (ok, out, err) = hook(
        &std::env::temp_dir(),
        &payload("src/a.ts", repo.path()),
        "me",
    );
    assert!(ok, "{err}");
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let hso = &v["hookSpecificOutput"];
    assert_eq!(hso["hookEventName"], "PreToolUse");
    assert!(
        hso.get("permissionDecision").is_none(),
        "never decides: {v}"
    );
    let ctx = hso["additionalContext"].as_str().unwrap();
    assert!(ctx.contains("src/a.ts::foo  agent-b on "), "{ctx}");
    assert!(!ctx.contains("src/a.ts::bar"), "own claim listed: {ctx}");
    assert!(!ctx.contains("other.ts"), "other file listed: {ctx}");
    assert_eq!(
        v["systemMessage"],
        "yonk: 1 live claim by other agents on src/a.ts"
    );

    // A whole-file claim covers the file too; absolute path.
    let out = yonk(
        repo.path(),
        &["claim", "--force", "--agent", "agent-d", "src/a.ts"],
        b"",
        None,
    );
    assert!(out.status.success());
    let abs = repo.path().join("src/a.ts");
    let (ok, out, _) = hook(
        repo.path(),
        &payload(&abs.to_string_lossy().replace('\\', "\\\\"), repo.path()),
        "me",
    );
    assert!(ok);
    let v: Value = serde_json::from_str(&out).unwrap();
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(ctx.contains("agent-b") && ctx.contains("agent-d"), "{ctx}");

    // A `Write` that creates a file in directories that do not exist yet.
    repo.claim("agent-e", "src/new/deep/b.ts");
    let (ok, out, _) = hook(
        repo.path(),
        &payload("src/new/deep/b.ts", repo.path()),
        "me",
    );
    assert!(ok);
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(ctx.contains("src/new/deep/b.ts  agent-e"), "{ctx}");
}

#[test]
fn who_hook_is_silent_without_others_claims_and_never_fails() {
    let repo = Repo::new("silent");
    let outside =
        std::env::temp_dir().join(format!("yonk-who-hook-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("x.ts"), "x\n").unwrap();

    repo.claim("me", "src/a.ts::foo");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("only own claims", payload("src/a.ts", repo.path())),
        ("no claims on this file", payload("src/new.ts", repo.path())),
        ("malformed json", b"{not json".to_vec()),
        ("empty stdin", Vec::new()),
        ("binary stdin", vec![0xff, 0x00, 0xfe]),
        (
            "no file in payload",
            br#"{"tool_input":{"command":"ls"}}"#.to_vec(),
        ),
        ("outside a git repo", payload("x.ts", &outside)),
        ("missing directory", payload("nope/dir/x.ts", repo.path())),
        ("the .git dir", payload(".git/config", repo.path())),
    ];
    for (case, input) in cases {
        let (ok, out, err) = hook(repo.path(), &input, "me");
        assert!(ok, "{case}: must exit 0");
        assert_eq!(out, "", "{case}: must print nothing");
        assert_eq!(err, "", "{case}: must print nothing on stderr");
    }
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn from_hook_conflicts_with_target_and_json() {
    let repo = Repo::new("flags");
    for args in [
        &["who", "--from-hook", "src/a.ts"][..],
        &["who", "--from-hook", "--json"],
    ] {
        let out = yonk(repo.path(), args, b"", None);
        assert!(!out.status.success(), "{args:?} should be rejected");
    }
}
