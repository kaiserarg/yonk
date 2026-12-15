//! Spawns `yonk mcp` inside a scratch git repo and calls the claim and who tools.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn scratch_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ok = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git init");
    dir
}

/// Run one MCP session in `dir` as `agent`; returns responses keyed by order.
fn session(dir: &Path, agent: &str, lines: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .current_dir(dir)
        .env_remove("YONK_AGENT_ID")
        .env("YONK_AGENT", agent)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn yonk mcp");
    {
        let mut stdin = child.stdin.take().unwrap();
        for l in lines {
            writeln!(stdin, "{l}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "clean exit: {}", out.status);
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("each output line is JSON"))
        .collect()
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
           "params":{"name":name,"arguments":arguments}})
}

/// The JSON payload of a successful tool call's text content.
fn payload(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn initialize_list_and_claim_over_stdio() {
    let repo = scratch_repo("claim");
    let resp = session(
        &repo,
        "agent-a",
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-06-18","capabilities":{},
                "clientInfo":{"name":"test","version":"0"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call(
                3,
                "claim",
                json!({"targets":["src/a.ts::foo","src/b.py"],"ttl":"30m"}),
            ),
            call(4, "who", json!({})),
            call(5, "who", json!({"target":"src/a.ts"})),
            call(6, "who", json!({"target":"src/other.go"})),
        ],
    );
    assert_eq!(resp.len(), 6, "{resp:?}");

    assert_eq!(resp[0]["result"]["serverInfo"]["name"], "yonk");

    let tools = resp[1]["result"]["tools"].as_array().unwrap();
    for name in ["claim", "who"] {
        let t = tools.iter().find(|t| t["name"] == name).expect(name);
        assert_eq!(t["inputSchema"]["type"], "object");
        let desc = t["description"].as_str().unwrap();
        assert!(desc.contains("Call it before"), "{name}: {desc}");
    }
    let claim = tools.iter().find(|t| t["name"] == "claim").unwrap();
    for prop in ["targets", "ttl", "release"] {
        assert!(
            claim["inputSchema"]["properties"][prop].is_object(),
            "{prop}"
        );
    }

    assert_eq!(resp[2]["id"], 3);
    let c = payload(&resp[2]);
    assert_eq!(c["claimed"], true);
    assert_eq!(c["agent"], "agent-a");
    assert_eq!(c["ttl_secs"], 1800);
    assert_eq!(c["targets"], json!(["src/a.ts::foo", "src/b.py"]));
    assert_eq!(c["conflicts"], json!([]));

    let all = payload(&resp[3]);
    assert_eq!(all.as_array().unwrap().len(), 2);
    let a = payload(&resp[4]);
    assert_eq!(a.as_array().unwrap().len(), 1);
    assert_eq!(a[0]["target"], "src/a.ts::foo");
    assert_eq!(a[0]["agent"], "agent-a");
    assert!(a[0]["expires_in_secs"].as_u64().unwrap() <= 1800);
    assert_eq!(payload(&resp[5]), json!([]));

    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn overlapping_claim_is_refused_then_release_frees_it() {
    let repo = scratch_repo("overlap");
    let first = session(
        &repo,
        "agent-a",
        &[call(1, "claim", json!({"targets":["src/a.ts"]}))],
    );
    assert_eq!(payload(&first[0])["claimed"], true);

    let second = session(
        &repo,
        "agent-b",
        &[
            call(1, "claim", json!({"targets":["src/a.ts::foo"]})),
            call(2, "who", json!({"target":"src/a.ts::foo"})),
        ],
    );
    let refused = payload(&second[0]);
    assert_eq!(refused["claimed"], false);
    assert_eq!(refused["conflicts"][0]["agent"], "agent-a");
    let who = payload(&second[1]);
    assert_eq!(who.as_array().unwrap().len(), 1, "agent-b was not written");

    let rel = session(
        &repo,
        "agent-a",
        &[call(1, "claim", json!({"release":true}))],
    );
    assert_eq!(payload(&rel[0])["released"], 1);

    let third = session(
        &repo,
        "agent-b",
        &[call(1, "claim", json!({"targets":["src/a.ts::foo"]}))],
    );
    assert_eq!(payload(&third[0])["claimed"], true);

    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn bad_arguments_are_tool_errors_not_crashes() {
    let repo = scratch_repo("bad");
    let cases = [
        json!({}),
        json!({"targets":[42]}),
        json!({"targets":["::f"]}),
        json!({"targets":["a.rs"],"ttl":"forever"}),
        json!({"targets":["a.rs"],"release":"yes"}),
        json!({"targets":{}}),
    ];
    let lines: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(i, a)| call(i as u64 + 1, "claim", a.clone()))
        .chain([call(99, "who", json!({"target": 7}))])
        .collect();
    let resp = session(&repo, "agent-a", &lines);
    assert_eq!(resp.len(), lines.len());
    for r in &resp {
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(r["result"]["content"][0]["text"].is_string());
    }
    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn outside_a_git_repo_tools_report_an_error() {
    let dir = std::env::temp_dir().join(format!("yonk-mcp-nogit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .current_dir(&dir)
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", call(1, "who", json!({}))).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let r: Value = serde_json::from_str(String::from_utf8(out.stdout).unwrap().trim()).unwrap();
    assert_eq!(r["result"]["isError"], true, "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn intents_decide_clashes_and_are_reported() {
    let repo = scratch_repo("intent");
    let first = session(
        &repo,
        "agent-a",
        &[call(
            1,
            "claim",
            json!({"targets":["src/a.ts"],"intent":"extend"}),
        )],
    );
    let a = payload(&first[0]);
    assert_eq!(a["claimed"], true);
    assert_eq!(a["intent"], "extend");

    let second = session(
        &repo,
        "agent-b",
        &[
            // extend + extend is compatible.
            call(
                1,
                "claim",
                json!({"targets":["src/a.ts::foo"],"intent":"extend"}),
            ),
            // replace against a's extend clashes; the result names a's intent.
            call(
                2,
                "claim",
                json!({"targets":["src/a.ts::bar"],"intent":"replace"}),
            ),
            call(
                3,
                "who",
                json!({"target":"src/a.ts::bar","intent":"remove"}),
            ),
            call(4, "who", json!({"target":"src/a.ts::bar","intent":"read"})),
            call(5, "who", json!({})),
            call(6, "claim", json!({"targets":["x.ts"],"intent":"write"})),
            call(7, "who", json!({"intent":"read"})),
        ],
    );
    assert_eq!(payload(&second[0])["claimed"], true);
    let refused = payload(&second[1]);
    assert_eq!(refused["claimed"], false);
    assert_eq!(refused["conflicts"][0]["agent"], "agent-a");
    assert_eq!(refused["conflicts"][0]["intent"], "extend");
    let msg = refused["message"].as_str().unwrap();
    assert!(msg.contains("agent-a plans to extend src/a.ts"), "{msg}");
    let clashes = payload(&second[2]);
    assert_eq!(clashes.as_array().unwrap().len(), 1, "{clashes}");
    assert_eq!(clashes[0]["intent"], "extend");
    assert_eq!(payload(&second[3]), json!([]));
    let all = payload(&second[4]);
    let intents: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["intent"].as_str().unwrap())
        .collect();
    assert_eq!(intents, ["extend", "extend"]);
    for r in &second[5..] {
        assert_eq!(r["result"]["isError"], true, "{r}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}
