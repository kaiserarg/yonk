//! `yonk claim --auto --from-hook`: feed the built binary a recorded Claude
//! Code `PostToolUse` payload in a temp repo and check the claims with
//! `yonk who --json`. Local git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const HOOK: &str = "integrations/claude-code/hooks/autoclaim.json";
/// A recorded Claude Code `PostToolUse` payload for an `Edit`; `FILE` and
/// `CWD` are filled in per test.
const PAYLOAD: &str = r#"{
  "session_id": "abc123",
  "transcript_path": "/home/u/.claude/projects/p/abc123.jsonl",
  "cwd": "CWD",
  "permission_mode": "default",
  "hook_event_name": "PostToolUse",
  "tool_name": "Edit",
  "tool_input": {
    "file_path": "FILE",
    "old_string": "return 1;",
    "new_string": "return 10;",
    "replace_all": false
  },
  "tool_response": {
    "filePath": "FILE",
    "success": true
  }
}"#;

const BASE: &str = "export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n\nexport function baz() {\n  return 3;\n}\n";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// A temp git repo with one commit, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-autoclaim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r.write("src/a.ts", BASE);
        r.write("notes.txt", "hello\n");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "base"]);
        r
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.0.join(rel), text).unwrap();
    }

    /// The recorded payload, pointing at `file` with `cwd` = the repo.
    fn payload(&self, file: &str) -> String {
        PAYLOAD
            .replace("FILE", &self.0.join(file).to_string_lossy())
            .replace("CWD", &self.0.to_string_lossy())
    }

    fn who(&self) -> Vec<serde_json::Value> {
        let out = yonk(&self.0, &["who", "--json"], b"", &[]);
        assert!(out.status.success());
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["claims"].as_array().cloned().unwrap_or_default()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn yonk(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    cmd.args(args)
        .current_dir(dir)
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("run yonk");
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().expect("yonk ran")
}

fn hook(dir: &Path, stdin: &[u8], env: &[(&str, &str)]) -> Output {
    yonk(dir, &["claim", "--auto", "--from-hook"], stdin, env)
}

/// `(agent, target)` pairs of the live claims, sorted.
fn claims(who: &[serde_json::Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = who
        .iter()
        .map(|c| {
            let path = c["path"].as_str().unwrap_or_default();
            let target = match c["symbol"].as_str() {
                Some(s) => format!("{path}::{s}"),
                None => path.to_string(),
            };
            (c["agent"].as_str().unwrap_or_default().to_string(), target)
        })
        .collect();
    out.sort();
    out
}

fn pairs(agent: &str, targets: &[&str]) -> Vec<(String, String)> {
    targets
        .iter()
        .map(|t| (agent.to_string(), t.to_string()))
        .collect()
}

fn assert_silent_success(out: &Output, what: &str) {
    assert_eq!(out.status.code(), Some(0), "{what}: {out:?}");
    assert!(
        out.stdout.is_empty(),
        "{what}: stdout {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        out.stderr.is_empty(),
        "{what}: stderr {:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn autoclaim_claims_changed_entities() {
    let repo = Repo::new("changed");
    // foo modified, baz deleted, qux added, bar untouched.
    repo.write(
        "src/a.ts",
        "import { x } from './x';\n\nexport function foo() {\n  return 10;\n}\n\nexport function bar() {\n  return 2;\n}\n\nexport function qux() {\n  return 4;\n}\n",
    );
    let out = hook(
        repo.path(),
        repo.payload("src/a.ts").as_bytes(),
        &[("YONK_AGENT_ID", "agent-a")],
    );
    assert_silent_success(&out, "hook");
    assert_eq!(
        claims(&repo.who()),
        pairs(
            "agent-a",
            &["src/a.ts::baz", "src/a.ts::foo", "src/a.ts::qux"]
        ),
        "imports and unchanged entities are not claimed"
    );
    let ttl = repo.who()[0]["ttl_secs"].as_u64();
    assert_eq!(ttl, Some(2 * 3600), "default TTL");

    // A file yonk can't split into entities is claimed whole; the owner
    // falls back to the worktree path. A relative path resolves against cwd.
    repo.write("notes.txt", "hello\nworld\n");
    let payload = repo.payload("src/a.ts").replace(
        &repo.path().join("src/a.ts").to_string_lossy().to_string(),
        "notes.txt",
    );
    assert_silent_success(&hook(repo.path(), payload.as_bytes(), &[]), "relative path");
    let top = repo.path().canonicalize().unwrap();
    let all = claims(&repo.who());
    assert!(
        all.iter().any(|(a, t)| t == "notes.txt" && Path::new(a).canonicalize().ok() == Some(top.clone())),
        "{all:?}"
    );

    // An unchanged file claims nothing.
    let before = repo.who().len();
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "next"]);
    repo.write("src/b.ts", BASE);
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "b"]);
    assert_silent_success(
        &hook(repo.path(), repo.payload("src/b.ts").as_bytes(), &[]),
        "unchanged",
    );
    assert_eq!(repo.who().len(), before);
}

#[test]
fn autoclaim_skips_entities_another_agent_holds() {
    let repo = Repo::new("others");
    let out = yonk(
        repo.path(),
        &["claim", "src/a.ts::foo"],
        b"",
        &[("YONK_AGENT", "agent-b")],
    );
    assert!(out.status.success(), "{out:?}");
    repo.write(
        "src/a.ts",
        &BASE
            .replace("return 1", "return 10")
            .replace("return 2", "return 20"),
    );
    let out = hook(
        repo.path(),
        repo.payload("src/a.ts").as_bytes(),
        &[("YONK_AGENT_ID", "agent-a")],
    );
    assert_silent_success(&out, "hook");
    let mut want = pairs("agent-a", &["src/a.ts::bar"]);
    want.extend(pairs("agent-b", &["src/a.ts::foo"]));
    assert_eq!(claims(&repo.who()), want);
}

#[test]
fn autoclaim_refreshes_own_claim() {
    let repo = Repo::new("refresh");
    let env = [("YONK_AGENT_ID", "agent-a")];
    let out = yonk(
        repo.path(),
        &[
            "claim",
            "--ttl",
            "1m",
            "--agent",
            "agent-a",
            "src/a.ts::foo",
        ],
        b"",
        &[],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(repo.who()[0]["ttl_secs"].as_u64(), Some(60));

    repo.write("src/a.ts", &BASE.replace("return 1", "return 10"));
    assert_silent_success(
        &hook(repo.path(), repo.payload("src/a.ts").as_bytes(), &env),
        "hook",
    );
    let who = repo.who();
    assert_eq!(
        claims(&who),
        pairs("agent-a", &["src/a.ts::foo"]),
        "one claim, not two"
    );
    assert_eq!(
        who[0]["ttl_secs"].as_u64(),
        Some(2 * 3600),
        "refreshed to the default TTL"
    );
}

#[test]
fn autoclaim_never_fails() {
    let repo = Repo::new("never-fails");
    repo.write("src/a.ts", &BASE.replace("return 1", "return 10"));
    let outside =
        std::env::temp_dir().join(format!("yonk-autoclaim-outside-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.ts"), BASE).unwrap();
    let outside_payload = PAYLOAD
        .replace("FILE", &outside.join("a.ts").to_string_lossy())
        .replace("CWD", &outside.to_string_lossy());
    let cases: Vec<(&str, PathBuf, Vec<u8>)> = vec![
        ("empty stdin", repo.path().to_path_buf(), Vec::new()),
        ("not json", repo.path().to_path_buf(), b"{not json".to_vec()),
        ("binary", repo.path().to_path_buf(), vec![0xff, 0xfe, 0, 1]),
        (
            "wrong shape",
            repo.path().to_path_buf(),
            br#"{"tool_input":"x"}"#.to_vec(),
        ),
        (
            "no file_path",
            repo.path().to_path_buf(),
            br#"{"tool_input":{}}"#.to_vec(),
        ),
        ("json array", repo.path().to_path_buf(), b"[1,2]".to_vec()),
        (
            "missing dir",
            repo.path().to_path_buf(),
            repo.payload("nope/a.ts").into_bytes(),
        ),
        (
            "outside a git repo",
            outside.clone(),
            outside_payload.into_bytes(),
        ),
        (
            "git dir",
            repo.path().to_path_buf(),
            repo.payload(".git/config").into_bytes(),
        ),
    ];
    for (what, dir, stdin) in &cases {
        assert_silent_success(&hook(dir, stdin, &[]), what);
    }
    // A bad --ttl is an error too, and still silent.
    let out = yonk(
        repo.path(),
        &["claim", "--auto", "--from-hook", "--ttl", "soon"],
        repo.payload("src/a.ts").as_bytes(),
        &[],
    );
    assert_silent_success(&out, "bad ttl");
    assert!(repo.who().is_empty(), "nothing claimed by the failed runs");
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn auto_without_hook_claims_changed_files_and_reports() {
    let repo = Repo::new("manual");
    repo.write("src/a.ts", &BASE.replace("return 3", "return 30"));
    let env = [("YONK_AGENT_ID", "agent-a")];
    let out = yonk(repo.path(), &["claim", "--auto"], b"", &env);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "claimed src/a.ts::baz as agent-a\n"
    );
    let out = yonk(
        repo.path(),
        &["claim", "--auto", "src/a.ts::foo"],
        b"",
        &env,
    );
    assert!(!out.status.success(), "symbols are rejected with --auto");
    let out = yonk(repo.path(), &["claim", "--from-hook"], b"", &env);
    assert!(!out.status.success(), "--from-hook requires --auto");
}

#[test]
fn hook_entry_is_a_post_tool_use_hook_for_edit_tools() {
    let text = std::fs::read_to_string(repo_root().join(HOOK)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let groups = v["hooks"]["PostToolUse"]
        .as_array()
        .expect("PostToolUse array");
    assert_eq!(groups.len(), 1);
    let mut tools: Vec<&str> = groups[0]["matcher"].as_str().unwrap().split('|').collect();
    tools.sort();
    assert_eq!(tools, ["Edit", "MultiEdit", "Write"]);
    let hooks = groups[0]["hooks"].as_array().unwrap();
    assert_eq!(hooks[0]["type"], "command");
    assert_eq!(hooks[0]["command"], "yonk claim --auto --from-hook");
}

const CLAIMS_REF: &str = "refs/yonk/claims";
const SYNC_HOOK: &[&str] = &["claim", "--auto", "--from-hook", "--sync"];

/// A bare repository to use as a remote, removed on drop.
fn bare(name: &str) -> test_support::TempDir {
    let dir = test_support::TempDir::new(&format!("autoclaim-remote-{name}"));
    let out = git_in(&dir, &["init", "-q", "--bare"]);
    assert!(out.status.success(), "{out:?}");
    dir
}

fn git_in(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git is installed")
}

fn has_claims_ref(remote: &Path) -> bool {
    git_in(remote, &["rev-parse", "--verify", "--quiet", CLAIMS_REF])
        .status
        .success()
}

impl Repo {
    /// A repo whose `foo` was just edited, with `remote` pointing at `url`.
    fn edited(name: &str, remote: &str, url: &Path) -> Self {
        let repo = Repo::new(name);
        repo.git(&["remote", "add", remote, &url.to_string_lossy()]);
        repo.write("src/a.ts", &BASE.replace("return 1", "return 10"));
        repo
    }

    /// The claims `yonk who <args> --json` lists here.
    fn who_synced(&self, args: &[&str]) -> Vec<(String, String)> {
        let args = [&["who", "--json"], args].concat();
        let out = yonk(&self.0, &args, b"", &[]);
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.is_empty(), "sync warned: {out:?}");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        claims(v["claims"].as_array().unwrap())
    }
}

#[test]
fn sync_hook_shares_claims_with_another_clone() {
    let remote = bare("share");
    let a = Repo::edited("share-a", "origin", &remote);
    let b = Repo::new("share-b");
    b.git(&["remote", "add", "origin", &remote.to_string_lossy()]);
    let env = [("YONK_AGENT_ID", "agent-a")];
    let payload = a.payload("src/a.ts");

    // Without --sync nothing leaves the clone.
    assert_silent_success(&hook(a.path(), payload.as_bytes(), &env), "local hook");
    assert_eq!(claims(&a.who()), pairs("agent-a", &["src/a.ts::foo"]));
    assert!(!has_claims_ref(&remote), "the local hook pushed claims");

    let out = yonk(a.path(), SYNC_HOOK, payload.as_bytes(), &env);
    assert_silent_success(&out, "sync hook");
    assert_eq!(
        b.who_synced(&["--sync"]),
        pairs("agent-a", &["src/a.ts::foo"])
    );
}

#[test]
fn sync_hook_uses_the_edited_files_repo_not_the_cwd() {
    let remote = bare("cwd");
    let other_remote = bare("cwd-other");
    let a = Repo::edited("cwd-a", "origin", &remote);
    let elsewhere = Repo::new("cwd-elsewhere");
    elsewhere.git(&["remote", "add", "origin", &other_remote.to_string_lossy()]);
    let out = yonk(
        elsewhere.path(),
        SYNC_HOOK,
        a.payload("src/a.ts").as_bytes(),
        &[("YONK_AGENT_ID", "agent-a")],
    );
    assert_silent_success(&out, "sync hook");
    assert!(has_claims_ref(&remote));
    assert!(!has_claims_ref(&other_remote));
    assert!(elsewhere.who().is_empty());
}

#[test]
fn hook_remote_flag_picks_the_remote() {
    let team = bare("team");
    let origin = bare("team-origin");
    let a = Repo::edited("team-a", "team", &team);
    a.git(&["remote", "add", "origin", &origin.to_string_lossy()]);
    let out = yonk(
        a.path(),
        &["claim", "--auto", "--from-hook", "--remote", "team"],
        a.payload("src/a.ts").as_bytes(),
        &[("YONK_AGENT_ID", "agent-a")],
    );
    assert_silent_success(&out, "remote hook");
    assert!(has_claims_ref(&team));
    assert!(!has_claims_ref(&origin));
    let b = Repo::new("team-b");
    b.git(&["remote", "add", "team", &team.to_string_lossy()]);
    assert_eq!(
        b.who_synced(&["--remote", "team"]),
        pairs("agent-a", &["src/a.ts::foo"])
    );
}

/// A sync that fails is as silent as any other hook error, and the local
/// claim is made all the same.
#[test]
fn sync_hook_failures_are_silent_and_keep_the_local_claim() {
    let env = [("YONK_AGENT_ID", "agent-a")];
    let check = |repo: &Repo, what: &str| {
        let out = yonk(
            repo.path(),
            SYNC_HOOK,
            repo.payload("src/a.ts").as_bytes(),
            &env,
        );
        assert_silent_success(&out, what);
        assert_eq!(
            claims(&repo.who()),
            pairs("agent-a", &["src/a.ts::foo"]),
            "{what}"
        );
    };

    let none = Repo::new("fail-none");
    none.write("src/a.ts", &BASE.replace("return 1", "return 10"));
    check(&none, "no origin");

    let gone = std::env::temp_dir().join(format!("yonk-autoclaim-gone-{}", std::process::id()));
    check(&Repo::edited("fail-gone", "origin", &gone), "bad path");

    // A claims ref that is not valid JSON is never overwritten.
    let remote = bare("corrupt");
    let repo = Repo::edited("fail-corrupt", "origin", &remote);
    let junk = Repo::new("fail-junk");
    junk.write("claims.json", "{not json");
    junk.git(&["add", "-A"]);
    junk.git(&["commit", "-q", "-m", "junk"]);
    let refspec = format!("HEAD:{CLAIMS_REF}");
    junk.git(&["push", "-q", &remote.to_string_lossy(), &refspec]);
    check(&repo, "corrupt claims");
    let blob = git_in(&remote, &["show", &format!("{CLAIMS_REF}:claims.json")]);
    assert_eq!(blob.stdout, b"{not json");
}
