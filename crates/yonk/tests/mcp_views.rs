//! Spawns `yonk mcp` in a scratch git repo and calls the lean-view tools
//! `yonk_outline`, `yonk_show` and `yonk_blame`. Local git only, no network.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

const TS: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport class Counter {\n  count = 0;\n\n  inc(): void {\n    this.count = add(this.count, 1);\n  }\n}\n";

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A repo with `src/a.ts` committed once.
fn scratch_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-mcp-views-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/a.ts"), TS).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "Add a.ts"]);
    dir
}

fn session(dir: &Path, lines: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("mcp")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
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

fn init() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"test","version":"0"}}})
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
           "params":{"name":name,"arguments":arguments}})
}

fn text(resp: &Value) -> &str {
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    resp["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn tools_list_has_the_three_views_with_input_schemas() {
    let repo = scratch_repo("list");
    let resp = session(
        &repo,
        &[
            init(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        ],
    );
    let tools = resp[1]["result"]["tools"].as_array().unwrap();
    for (name, required) in [
        ("yonk_outline", "paths"),
        ("yonk_show", "target"),
        ("yonk_blame", "target"),
    ] {
        let t = tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {tools:?}"));
        assert!(!t["description"].as_str().unwrap().is_empty());
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        assert!(schema["properties"][required].is_object(), "{name}");
        assert_eq!(schema["required"], json!([required]), "{name}");
    }
}

#[test]
fn show_outline_and_blame_return_the_cli_output() {
    let repo = scratch_repo("call");
    let resp = session(
        &repo,
        &[
            init(),
            call(2, "yonk_show", json!({"target":"src/a.ts::add"})),
            call(
                3,
                "yonk_show",
                json!({"target":"src/a.ts::inc","json":true}),
            ),
            call(4, "yonk_outline", json!({"paths":["src/a.ts"]})),
            call(5, "yonk_blame", json!({"target":"src/a.ts::add"})),
            call(6, "yonk_show", json!({"target":"src/a.ts::nope"})),
            call(7, "yonk_show", json!({})),
        ],
    );
    assert_eq!(
        text(&resp[1]),
        "# src/a.ts:1-3 fn add\nexport function add(a: number, b: number): number {\n  return a + b;\n}\n"
    );
    let v: Value = serde_json::from_str(text(&resp[2])).unwrap();
    assert_eq!(v["name"], "Counter.inc");
    assert_eq!(
        v["text"],
        "  inc(): void {\n    this.count = add(this.count, 1);\n  }\n"
    );
    assert_eq!(
        text(&resp[3]),
        "class Counter 5-11\n  method count 6-6\n  method inc 8-10\n"
            .replace("class", "fn add 1-3\nclass")
    );
    let blame = text(&resp[4]);
    assert!(blame.contains("Ann Add a.ts"), "{blame}");
    assert!(blame.contains("[added add]"), "{blame}");

    // A missing entity and a missing target are tool errors, not crashes.
    assert_eq!(resp[5]["result"]["isError"], true, "{}", resp[5]);
    let msg = resp[5]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(msg.contains("no entity `nope`"), "{msg}");
    assert_eq!(resp[6]["result"]["isError"], true, "{}", resp[6]);
}

/// The last part of an overload set's name is a tool error that names every
/// overload.
#[test]
fn show_bare_name_of_overloads_is_a_tool_error() {
    let repo = scratch_repo("overloads");
    std::fs::write(
        repo.join("src/c.ts"),
        "class C {\n  f(a: string): void;\n  f(a: any) {}\n}\n",
    )
    .unwrap();
    let resp = session(
        &repo,
        &[
            init(),
            call(2, "yonk_show", json!({"target":"src/c.ts::f"})),
        ],
    );
    assert_eq!(resp[1]["result"]["isError"], true, "{}", resp[1]);
    let msg = resp[1]["result"]["content"][0]["text"].as_str().unwrap();
    for key in ["src/c.ts::C.f  (", "src/c.ts::C.f#2  ("] {
        assert!(msg.contains(key), "{msg}");
    }
}
