//! MCP `headsup` tool (bead yonk-dff.28.6): `tools/list` shows it with a
//! short description, and a call returns a queued note once, with the same
//! document `yonk headsup --json` prints.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use yonk_core::headsup::queue::{Change, Note, NoteTarget, Queue};

struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-mcp-headsup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        std::fs::write(r.0.join("a.ts"), "export function f() {}\n").unwrap();
        r.git(&["add", "."]);
        r.git(&["commit", "-q", "-m", "init"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.0)
            .env("GIT_CONFIG_GLOBAL", self.0.join(".no-global-config"))
            .env("GIT_CEILING_DIRECTORIES", self.0.parent().unwrap())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_AGENT")
            .env("YONK_AGENT_ID", "b")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        c
    }

    fn git(&self, args: &[&str]) {
        let out = self.cmd("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn yonk(&self, args: &[&str], stdin: &[u8]) -> Output {
        let mut child = self
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        child.wait_with_output().unwrap()
    }

    /// Queue one note from agent `a` for agent `b`.
    fn queue_note(&self) {
        let note = Note::new(
            "b",
            "a",
            "agent/a",
            Change {
                entity: "src/billing.ts::charge".into(),
                kind: "signature".into(),
                before: Some("charge(amount)".into()),
                after: Some("charge(amount, currency)".into()),
            },
            NoteTarget {
                entity: "src/cart.ts::checkout".into(),
                line: Some(8),
            },
            1_700_000_000,
        );
        let queue = Queue::for_git_dir(&self.0.join(".git"));
        assert_eq!(queue.enqueue(&[note]).unwrap(), 1);
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run `yonk mcp` on `calls` (each a `tools/call` params object, ids from
/// 3) after `initialize` and `tools/list`; returns the responses by id.
fn session(repo: &Repo, calls: &[Value]) -> Vec<Value> {
    let mut lines = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"test","version":"0"}}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    for (i, c) in calls.iter().enumerate() {
        lines.push(json!({"jsonrpc":"2.0","id":3 + i,"method":"tools/call","params":c}));
    }
    let mut stdin = Vec::new();
    for l in &lines {
        stdin.extend_from_slice(format!("{l}\n").as_bytes());
    }
    let out = repo.yonk(&["mcp"], &stdin);
    assert!(out.status.success(), "{out:?}");
    let mut resp: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .filter(|v: &Value| v.get("id").is_some())
        .collect();
    resp.sort_by_key(|v| v["id"].as_u64());
    assert_eq!(resp.len(), lines.len(), "{resp:?}");
    resp
}

fn text(r: &Value) -> Value {
    assert_eq!(r["result"]["isError"], false, "{r}");
    let t = r["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(t).unwrap_or_else(|e| panic!("not JSON ({e}): {t}"))
}

#[test]
fn tools_list_shows_headsup_with_a_short_description() {
    let repo = Repo::new("list");
    let resp = session(&repo, &[]);
    let tools = resp[1]["result"]["tools"].as_array().unwrap();
    let t = tools
        .iter()
        .find(|t| t["name"] == "headsup")
        .expect("headsup listed");
    let d = t["description"].as_str().unwrap();
    assert!(!d.is_empty() && d.chars().count() < 300, "{d}");
    assert_eq!(t["inputSchema"]["properties"]["peek"]["type"], "boolean");
    assert_eq!(t["inputSchema"]["properties"]["impact"]["type"], "string");
}

#[test]
fn a_call_returns_a_queued_note_once() {
    let repo = Repo::new("once");
    repo.queue_note();
    // What the command prints, without consuming the note.
    let cli = repo.yonk(&["headsup", "--json", "--peek"], b"");
    assert!(cli.status.success(), "{cli:?}");
    let cli: Value = serde_json::from_slice(&cli.stdout).unwrap();

    let call = |args: Value| json!({"name": "headsup", "arguments": args});
    let resp = session(
        &repo,
        &[
            call(json!({"peek": true})),
            call(json!({})),
            call(json!({})),
            call(json!({"peek": true, "impact": "a.ts::f"})),
        ],
    );

    // peek: same document as `yonk headsup --json --peek`, note still pending.
    let peek = text(&resp[2]);
    assert_eq!(peek, cli);
    assert_eq!(peek["schema"], "yonk/headsup");
    assert_eq!(peek["agent"], "b");
    assert_eq!(peek["delivered"], false);
    assert_eq!(peek["notes"].as_array().unwrap().len(), 1);
    assert_eq!(
        peek["notes"][0]["change"]["entity"],
        "src/billing.ts::charge"
    );

    // First real call returns it and marks it delivered...
    let first = text(&resp[3]);
    assert_eq!(first["delivered"], true);
    assert_eq!(first["notes"].as_array().unwrap().len(), 1);
    assert_eq!(first["notes"][0]["id"], peek["notes"][0]["id"]);
    // ...the second returns nothing.
    let second = text(&resp[4]);
    assert_eq!(second["notes"], json!([]));
    assert_eq!(second["more"], 0);

    // Bad arguments are tool errors.
    assert_eq!(resp[5]["result"]["isError"], true, "{}", resp[5]);

    // The CLI agrees: nothing pending.
    let after = repo.yonk(&["headsup", "--json"], b"");
    let after: Value = serde_json::from_slice(&after.stdout).unwrap();
    assert_eq!(after["notes"], json!([]));
    assert!(repo.path().exists());
}

#[test]
fn impact_returns_the_impact_document() {
    let repo = Repo::new("impact");
    let resp = session(
        &repo,
        &[json!({"name": "headsup", "arguments": {"impact": "a.ts::f"}})],
    );
    let doc = text(&resp[2]);
    assert_eq!(doc["schema"], "yonk/headsup");
    assert_eq!(doc["entity"], "a.ts::f");
    assert_eq!(doc["targets"], json!([]));
}
