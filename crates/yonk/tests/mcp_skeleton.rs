//! Spawns `yonk mcp` and speaks MCP over its stdio.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn session(lines: &[Value]) -> (Vec<Value>, std::process::ExitStatus) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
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
        // Dropping stdin sends EOF; the server must exit cleanly.
    }
    let out = child.wait_with_output().unwrap();
    let responses = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).expect("each output line is JSON"))
        .collect();
    (responses, out.status)
}

#[test]
fn initialize_list_and_call_version() {
    let (resp, status) = session(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"test","version":"0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
               "params":{"name":"yonk_version","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"no/such/method"}),
    ]);
    assert!(status.success(), "exit on EOF should be clean: {status}");
    assert_eq!(resp.len(), 4, "the notification gets no response: {resp:?}");

    let init = &resp[0];
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "yonk");
    assert!(init["result"]["capabilities"]["tools"].is_object());

    let list = &resp[1];
    assert_eq!(list["id"], 2);
    let tools = list["result"]["tools"].as_array().unwrap();
    // `yonk_version` is callable but unlisted: `serverInfo.version` already
    // carries the version, and `tools/list` has a 3,000-byte budget.
    assert!(
        tools.iter().all(|t| t["name"] != "yonk_version"),
        "yonk_version should not be listed: {tools:?}"
    );
    let v = tools.iter().find(|t| t["name"] == "claim").unwrap();
    assert_eq!(v["inputSchema"]["type"], "object");
    assert!(v["description"].is_string());
    assert_eq!(
        init["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    let call = &resp[2];
    assert_eq!(call["id"], 3);
    assert_eq!(call["result"]["isError"], false);
    assert_eq!(
        call["result"]["content"][0],
        json!({"type":"text","text": env!("CARGO_PKG_VERSION")})
    );

    assert_eq!(resp[3]["id"], 4);
    assert_eq!(resp[3]["error"]["code"], -32601);
}

#[test]
fn malformed_input_does_not_kill_the_server() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(b"{not json\n{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n")
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["error"]["code"], -32700);
    assert_eq!(lines[1], json!({"jsonrpc":"2.0","id":9,"result":{}}));
}

#[test]
fn empty_session_exits_cleanly() {
    let (resp, status) = session(&[]);
    assert!(status.success());
    assert!(resp.is_empty());
}
