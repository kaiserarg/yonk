//! The MCP `claim` and `who` tools with `sync` / `remote`: two clones of one
//! bare remote (each its own "machine" with its own local board) see each
//! other's claims through `refs/yonk/claims`. No network: the remote is a
//! local bare repo.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git is installed");
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// A bare remote plus clones under one temp dir, removed on drop.
struct World(PathBuf);

impl World {
    fn new(name: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "yonk-mcp-sync-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "--quiet", "--bare", "remote.git"]);
        World(root)
    }

    fn clone(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "--quiet"]);
        let url = self.0.join("remote.git");
        git(&dir, &["remote", "add", "origin", url.to_str().unwrap()]);
        dir
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Call one tool in a fresh `yonk mcp` session in `dir` as `agent`.
fn call(dir: &Path, agent: &str, name: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .current_dir(dir)
        .env_remove("YONK_AGENT_ID")
        .env("YONK_AGENT", agent)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn yonk mcp");
    {
        let mut stdin = child.stdin.take().unwrap();
        let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                         "params":{"name":name,"arguments":arguments}});
        writeln!(stdin, "{req}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "clean exit: {}", out.status);
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    // Sync progress must never leak into the protocol stream.
    assert_eq!(lines.len(), 1, "exactly one JSON-RPC line: {stdout}");
    serde_json::from_str(lines[0]).expect("JSON-RPC response")
}

/// The JSON payload of a successful tool call.
fn payload(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn agents(claims: &Value) -> Vec<String> {
    claims
        .as_array()
        .expect("claims array")
        .iter()
        .map(|c| c["agent"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_synced_claim_is_visible_from_another_clone() {
    let w = World::new("visible");
    let a = w.clone("a");
    let b = w.clone("b");

    let r = payload(&call(
        &a,
        "alice",
        "claim",
        json!({"targets":["src/api.ts::login"],"sync":true}),
    ));
    assert_eq!(r["claimed"], true, "{r}");
    assert_eq!(r["synced"], true, "{r}");
    assert_eq!(r["remote"], "origin");
    assert!(r.get("warning").is_none(), "{r}");

    // Without sync, b's local board is empty and the result stays an array.
    let local = payload(&call(&b, "bob", "who", json!({})));
    assert_eq!(local, json!([]));

    let r = payload(&call(&b, "bob", "who", json!({"sync":true})));
    assert_eq!(r["synced"], true, "{r}");
    assert_eq!(agents(&r["claims"]), vec!["alice"]);
    assert_eq!(r["claims"][0]["target"], "src/api.ts::login");

    // `remote` alone implies sync; a target filter still applies.
    let r = payload(&call(
        &b,
        "bob",
        "who",
        json!({"remote":"origin","target":"src/other.ts"}),
    ));
    assert_eq!(r["synced"], true, "{r}");
    assert_eq!(r["claims"], json!([]));
}

#[test]
fn overlapping_remote_claim_is_refused_unless_forced() {
    let w = World::new("overlap");
    let a = w.clone("a");
    let b = w.clone("b");
    payload(&call(
        &a,
        "alice",
        "claim",
        json!({"targets":["src/api.ts"],"sync":true}),
    ));

    let r = payload(&call(
        &b,
        "bob",
        "claim",
        json!({"targets":["src/api.ts::login"],"sync":true}),
    ));
    assert_eq!(r["claimed"], false, "{r}");
    assert_eq!(agents(&r["conflicts"]), vec!["alice"]);
    // Nothing was written to b's board.
    assert_eq!(payload(&call(&b, "bob", "who", json!({}))), json!([]));

    // Non-overlapping work is fine.
    let r = payload(&call(
        &b,
        "bob",
        "claim",
        json!({"targets":["src/db.ts"],"sync":true}),
    ));
    assert_eq!(r["claimed"], true, "{r}");

    let r = payload(&call(
        &b,
        "bob",
        "claim",
        json!({"targets":["src/api.ts::login"],"sync":true,"force":true}),
    ));
    assert_eq!(r["claimed"], true, "{r}");
    assert_eq!(
        agents(&r["conflicts"]),
        vec!["alice"],
        "forced claims still report holders"
    );
    assert_eq!(r["synced"], true, "{r}");

    let r = payload(&call(
        &a,
        "alice",
        "who",
        json!({"sync":true,"target":"src/api.ts"}),
    ));
    let mut seen = agents(&r["claims"]);
    seen.sort();
    assert_eq!(seen, vec!["alice", "bob"]);
}

#[test]
fn synced_claims_respect_intent() {
    let w = World::new("intent");
    let a = w.clone("a");
    let b = w.clone("b");
    let r = payload(&call(
        &a,
        "alice",
        "claim",
        json!({"targets":["src/api.ts"],"intent":"extend","sync":true}),
    ));
    assert_eq!(r["claimed"], true, "{r}");

    // A remote replace clashes with alice's extend and names her plan.
    let r = payload(&call(
        &b,
        "bob",
        "claim",
        json!({"targets":["src/api.ts::login"],"intent":"replace","sync":true}),
    ));
    assert_eq!(r["claimed"], false, "{r}");
    assert_eq!(agents(&r["conflicts"]), vec!["alice"]);
    assert_eq!(r["conflicts"][0]["intent"], "extend", "{r}");
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("alice plans to extend"),
        "{r}"
    );

    // `who` with an intent lists only clashing remote claims.
    let r = payload(&call(
        &b,
        "bob",
        "who",
        json!({"target":"src/api.ts","intent":"replace","sync":true}),
    ));
    assert_eq!(agents(&r["claims"]), vec!["alice"], "{r}");
    let r = payload(&call(
        &b,
        "bob",
        "who",
        json!({"target":"src/api.ts","intent":"extend","sync":true}),
    ));
    assert_eq!(r["claims"], json!([]), "{r}");

    // Extend + extend is compatible across machines.
    let r = payload(&call(
        &b,
        "bob",
        "claim",
        json!({"targets":["src/api.ts::login"],"intent":"extend","sync":true}),
    ));
    assert_eq!(r["claimed"], true, "{r}");
}

#[test]
fn a_synced_release_frees_the_target_for_other_clones() {
    let w = World::new("release");
    let a = w.clone("a");
    let b = w.clone("b");
    payload(&call(
        &a,
        "alice",
        "claim",
        json!({"targets":["src/x.go::Run"],"sync":true}),
    ));

    let r = payload(&call(
        &a,
        "alice",
        "claim",
        json!({"release":true,"sync":true}),
    ));
    assert_eq!(r["released"], 1, "{r}");
    assert_eq!(r["synced"], true, "{r}");

    let r = payload(&call(&b, "bob", "who", json!({"sync":true})));
    assert_eq!(r["claims"], json!([]), "{r}");
    let r = payload(&call(
        &b,
        "bob",
        "claim",
        json!({"targets":["src/x.go::Run"],"sync":true}),
    ));
    assert_eq!(r["claimed"], true, "{r}");
}

#[test]
fn unreachable_remote_falls_back_to_local_claims_with_a_warning() {
    let w = World::new("offline");
    let a = w.clone("a");

    let r = payload(&call(
        &a,
        "alice",
        "claim",
        json!({"targets":["src/a.py"],"remote":"nowhere"}),
    ));
    assert_eq!(r["claimed"], true, "local claim still made: {r}");
    assert_eq!(r["synced"], false, "{r}");
    assert_eq!(r["remote"], "nowhere");
    assert!(r["warning"].as_str().unwrap().contains("nowhere"), "{r}");

    let r = payload(&call(&a, "bob", "who", json!({"remote":"nowhere"})));
    assert_eq!(r["synced"], false, "{r}");
    assert!(r["warning"].is_string(), "{r}");
    assert_eq!(agents(&r["claims"]), vec!["alice"]);

    // A local overlap is still refused while offline.
    let r = payload(&call(
        &a,
        "bob",
        "claim",
        json!({"targets":["src/a.py"],"remote":"nowhere"}),
    ));
    assert_eq!(r["claimed"], false, "{r}");
    assert_eq!(agents(&r["conflicts"]), vec!["alice"]);
}

#[test]
fn bad_sync_arguments_are_tool_errors() {
    let w = World::new("badargs");
    let a = w.clone("a");
    for (tool, args) in [
        ("claim", json!({"targets":["a.rs"],"sync":"yes"})),
        ("claim", json!({"targets":["a.rs"],"remote":5})),
        ("who", json!({"sync":1})),
        ("who", json!({"remote":["origin"]})),
    ] {
        let resp = call(&a, "alice", tool, args.clone());
        assert_eq!(resp["result"]["isError"], true, "{tool} {args}: {resp}");
    }
}

#[test]
fn tools_list_advertises_sync_and_remote() {
    let w = World::new("list");
    let a = w.clone("a");
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .current_dir(&a)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    let resp: Value = serde_json::from_slice(&out.stdout).unwrap();
    for name in ["claim", "who"] {
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap();
        let props = &tool["inputSchema"]["properties"];
        assert_eq!(props["sync"]["type"], "boolean", "{name}");
        assert_eq!(props["remote"]["type"], "string", "{name}");
        assert!(tool["description"].as_str().unwrap().contains("sync=true"));
    }
}
