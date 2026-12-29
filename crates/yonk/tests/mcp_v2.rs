//! MCP v2 (bead yonk-dff.7): the `radar`, `conflicts` and `resolve` tools,
//! the `yonk://claims` resource, and a `notifications/resources/updated`
//! push when a second worktree commits a change to a claimed function.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const BASE: &str = "def helper():\n    return 1\n\n\ndef main():\n    return 0\n";

struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-mcp-v2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn cmd(&self, program: &str, dir: &Path) -> Command {
        let mut c = Command::new(program);
        c.current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("YONK_AGENT_ID")
            .env("GIT_CONFIG_GLOBAL", self.0.join(".no-global-config"))
            .env("GIT_CEILING_DIRECTORIES", self.0.parent().unwrap())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        c
    }

    fn git_in(&self, dir: &Path, args: &[&str]) -> Output {
        let out = self.cmd("git", dir).args(args).output().unwrap();
        assert!(
            out.status.success() || args[0] == "merge",
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn git(&self, args: &[&str]) -> Output {
        self.git_in(&self.0, args)
    }

    fn write_in(&self, dir: &Path, name: &str, text: &str) {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn write(&self, name: &str, text: &str) {
        self.write_in(&self.0, name, text)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    /// `main` with BASE committed, plus a second worktree on `feature`.
    fn with_worktree(name: &str) -> (Self, PathBuf) {
        let r = Repo::new(name);
        r.write("src/app.py", BASE);
        r.git(&["add", "."]);
        r.git(&["commit", "-qm", "base"]);
        let wt =
            r.0.with_file_name(format!("yonk-mcp-v2-{name}-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&wt);
        r.git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            wt.to_str().unwrap(),
        ]);
        (r, wt)
    }

    /// Ours renames `helper` to `assist`; theirs makes `main` call `helper`.
    /// The merge with yonk as driver conflicts in `main` only.
    fn conflicted(name: &str) -> Self {
        let r = Repo::new(name);
        let bin = env!("CARGO_BIN_EXE_yonk");
        r.git(&[
            "config",
            "merge.yonk.driver",
            &format!("'{bin}' merge --marker-size %L %O %A %B %P"),
        ]);
        r.write(".gitattributes", "*.py merge=yonk\n");
        r.write("src/app.py", BASE);
        r.git(&["add", "."]);
        r.git(&["commit", "-qm", "base"]);
        r.git(&["checkout", "-qb", "feature"]);
        r.write(
            "src/app.py",
            &BASE.replace("return 0", "return helper() * 2"),
        );
        r.git(&["commit", "-qam", "feat: double the helper"]);
        r.git(&["checkout", "-q", "main"]);
        r.write(
            "src/app.py",
            &BASE
                .replace("helper", "assist")
                .replace("return 0", "return assist() + 1"),
        );
        r.git(&["commit", "-qam", "refactor: rename helper to assist"]);
        let out = r.git(&["merge", "-q", "feature"]);
        assert!(!out.status.success(), "the merge conflicts");
        r
    }

    /// One whole MCP session: send `lines`, close stdin, collect responses.
    fn session(&self, lines: &[Value]) -> Vec<Value> {
        let mut child = self
            .cmd(env!("CARGO_BIN_EXE_yonk"), &self.0)
            .arg("mcp")
            .env("YONK_AGENT", "agent-a")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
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
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn init() -> Value {
    json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"test","version":"0"}}})
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
           "params":{"name":name,"arguments":arguments}})
}

fn text(resp: &Value) -> Value {
    let t = resp["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(t).unwrap_or_else(|e| panic!("{e}: {t}"))
}

fn ok(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    text(resp)
}

#[test]
fn initialize_lists_the_new_tools_and_the_claims_resource() {
    let r = Repo::new("list");
    let resp = r.session(&[
        init(),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":2,"method":"resources/list"}),
        call(3, "claim", json!({"targets":["src/app.py::main"]})),
        json!({"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"yonk://claims"}}),
        json!({"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"yonk://nope"}}),
        json!({"jsonrpc":"2.0","id":6,"method":"resources/subscribe","params":{"uri":"yonk://claims"}}),
        json!({"jsonrpc":"2.0","id":7,"method":"resources/unsubscribe","params":{"uri":"yonk://claims"}}),
    ]);
    assert_eq!(resp.len(), 8, "{resp:?}");
    assert_eq!(
        resp[0]["result"]["capabilities"]["resources"]["subscribe"],
        true
    );
    let tools = resp[1]["result"]["tools"].as_array().unwrap();
    for (name, required) in [("radar", true), ("conflicts", false), ("resolve", true)] {
        let t = tools.iter().find(|t| t["name"] == name).expect(name);
        assert_eq!(t["inputSchema"]["type"], "object", "{name}");
        assert_eq!(t["inputSchema"]["required"].is_array(), required, "{name}");
        assert!(!t["description"].as_str().unwrap().is_empty());
    }
    assert_eq!(resp[2]["result"]["resources"][0]["uri"], "yonk://claims");

    let contents = &resp[4]["result"]["contents"][0];
    assert_eq!(contents["uri"], "yonk://claims");
    let board: Value = serde_json::from_str(contents["text"].as_str().unwrap()).unwrap();
    assert_eq!(board["agent"], "agent-a");
    assert_eq!(board["claims"][0]["target"], "src/app.py::main");
    assert_eq!(board["changed"], json!([]));

    assert_eq!(resp[5]["error"]["code"], -32602, "{}", resp[5]);
    assert_eq!(resp[6]["result"], json!({}));
    assert_eq!(resp[7]["result"], json!({}));
}

#[test]
fn radar_reports_a_function_another_worktree_changed() {
    let (r, wt) = Repo::with_worktree("radar");
    r.write_in(&wt, "src/app.py", &BASE.replace("return 1", "return 2"));
    r.git_in(&wt, &["commit", "-qam", "feat: helper returns 2"]);
    let resp = r.session(&[
        call(1, "radar", json!({"target":"src/app.py::helper"})),
        call(2, "radar", json!({"target":"src/app.py::main"})),
        call(3, "radar", json!({})),
        call(4, "radar", json!({"target":"../outside.py"})),
    ]);
    let hit = ok(&resp[0]);
    assert_eq!(hit["clear"], false, "{hit}");
    assert_eq!(hit["hits"][0]["branch"], "feature");
    assert_eq!(hit["hits"][0]["entity"], "helper");
    assert_eq!(hit["hits"][0]["change"], "modified");
    let clear = ok(&resp[1]);
    assert_eq!(clear["clear"], true, "{clear}");
    assert_eq!(resp[2]["result"]["isError"], true);
    assert_eq!(resp[3]["result"]["isError"], true);
    let _ = std::fs::remove_dir_all(&wt);
}

#[test]
fn conflicts_and_resolve_fix_one_function() {
    let r = Repo::conflicted("resolve");
    let resp = r.session(&[
        call(1, "conflicts", json!({})),
        call(
            2,
            "conflicts",
            json!({"paths":["src/app.py"], "max_bytes": 100000}),
        ),
        call(
            3,
            "resolve",
            json!({"target":"src/app.py::main",
            "text":"def main():\n    return helper() * 2 + 1\n"}),
        ),
        call(4, "resolve", json!({"target":"src/app.py::main"})),
        call(
            5,
            "resolve",
            json!({"target":"src/app.py::main",
            "text":"def main():\n    return assist() * 2 + 1\n", "dry_run": true}),
        ),
    ]);
    let all = ok(&resp[0]);
    let s = all.to_string();
    assert!(s.contains("src/app.py") && s.contains("main"), "{s}");
    let one = ok(&resp[1]);
    assert!(one.to_string().contains("src/app.py"), "{one}");

    // A fix that still calls the renamed `helper` is refused with reasons.
    assert_eq!(resp[2]["result"]["isError"], true, "{}", resp[2]);
    let refused = text(&resp[2]);
    assert_eq!(refused["status"], "refused");
    assert_eq!(refused["reasons"][0]["kind"], "unresolved-name");
    // Neither text nor take: a tool error, not a crash.
    assert_eq!(resp[3]["result"]["isError"], true);
    // A dry run of a good fix passes and writes nothing.
    let dry = ok(&resp[4]);
    assert_eq!(dry["status"], "would-resolve", "{dry}");
    assert!(r.read("src/app.py").contains("<<<<<<<"));

    let resp = r.session(&[call(
        1,
        "resolve",
        json!({"target":"src/app.py::main",
        "text":"def main():\n    return assist() * 2 + 1\n"}),
    )]);
    let done = ok(&resp[0]);
    assert_eq!(done["status"], "resolved", "{done}");
    assert_eq!(done["clean"], true);
    assert_eq!(
        r.read("src/app.py"),
        "def assist():\n    return 1\n\n\ndef main():\n    return assist() * 2 + 1\n"
    );
}

/// A live MCP server whose output lines arrive on a channel.
struct Live {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Value>,
}

impl Live {
    fn start(r: &Repo) -> Self {
        Self::start_polling(r, 100)
    }

    fn start_polling(r: &Repo, poll_ms: u64) -> Self {
        let mut child = r
            .cmd(env!("CARGO_BIN_EXE_yonk"), r.path())
            .arg("mcp")
            .env("YONK_AGENT", "agent-a")
            .env("YONK_MCP_POLL_MS", poll_ms.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let v: Value = serde_json::from_str(&line).expect("each output line is JSON");
                if tx.send(v).is_err() {
                    return;
                }
            }
        });
        Live {
            child,
            stdin,
            lines: rx,
        }
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Next message matching `pred` within `wait`; other messages are kept.
    fn expect(&mut self, wait: Duration, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let end = Instant::now() + wait;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.lines.recv_timeout(left) {
                Ok(v) if pred(&v) => return Some(v),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }

    fn response(&mut self, id: u64) -> Value {
        self.expect(Duration::from_secs(30), |v| v["id"] == id)
            .unwrap_or_else(|| panic!("no response to {id}"))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_update(v: &Value) -> bool {
    v["method"] == "notifications/resources/updated"
}

#[test]
fn a_commit_in_a_second_worktree_to_a_claimed_function_is_pushed() {
    let (r, wt) = Repo::with_worktree("notify");
    let mut live = Live::start(&r);
    live.send(init());
    live.response(0);
    live.send(call(1, "claim", json!({"targets":["src/app.py::main"]})));
    assert_eq!(ok(&live.response(1))["claimed"], true);
    live.send(
        json!({"jsonrpc":"2.0","id":2,"method":"resources/subscribe",
        "params":{"uri":"yonk://claims"}}),
    );
    assert_eq!(live.response(2)["result"], json!({}));

    // An uncommitted edit, and a commit to a function nobody claimed: no push.
    r.write_in(&wt, "src/app.py", &BASE.replace("return 1", "return 2"));
    r.git_in(&wt, &["commit", "-qam", "feat: helper returns 2"]);
    r.write_in(
        &wt,
        "src/app.py",
        &BASE
            .replace("return 1", "return 2")
            .replace("return 0", "return 42"),
    );
    assert!(
        live.expect(Duration::from_millis(1500), is_update)
            .is_none(),
        "no notice before the claimed function's change is committed"
    );

    // Committing the change to the claimed `main` is pushed.
    r.git_in(&wt, &["commit", "-qam", "feat: main returns 42"]);
    let note = live
        .expect(Duration::from_secs(30), is_update)
        .expect("a resources/updated notification");
    assert!(note.get("id").is_none(), "a notification has no id: {note}");
    assert_eq!(note["params"]["uri"], "yonk://claims");
    let changed = &note["params"]["_meta"]["yonk/changed"];
    assert_eq!(changed.as_array().unwrap().len(), 1, "{note}");
    assert_eq!(changed[0]["target"], "src/app.py::main");
    assert_eq!(changed[0]["branch"], "feature");
    assert_eq!(changed[0]["entity"], "main");

    // The same commit is not pushed twice, and reading shows the change.
    assert!(live.expect(Duration::from_millis(800), is_update).is_none());
    live.send(json!({"jsonrpc":"2.0","id":3,"method":"resources/read",
        "params":{"uri":"yonk://claims"}}));
    let read = live.response(3);
    let board: Value =
        serde_json::from_str(read["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(board["changed"][0]["entity"], "main", "{board}");

    drop(live);
    let _ = std::fs::remove_dir_all(&wt);
}

/// Bead yonk-8w6o: a claim made while subscribed takes its baseline at claim
/// time, so a commit landing before the watcher's next poll is still pushed.
/// The slow poll makes the commit land before that poll on any normal run;
/// if it lands after, the regular path pushes it, so the test never flakes.
#[test]
fn a_commit_right_after_a_new_claim_is_pushed_not_absorbed() {
    let (r, wt) = Repo::with_worktree("claim-baseline");
    let mut live = Live::start_polling(&r, 4000);
    live.send(init());
    live.response(0);
    live.send(
        json!({"jsonrpc":"2.0","id":1,"method":"resources/subscribe",
        "params":{"uri":"yonk://claims"}}),
    );
    assert_eq!(live.response(1)["result"], json!({}));
    live.send(call(2, "claim", json!({"targets":["src/app.py::main"]})));
    assert_eq!(ok(&live.response(2))["claimed"], true);

    r.write_in(&wt, "src/app.py", &BASE.replace("return 0", "return 42"));
    r.git_in(&wt, &["commit", "-qam", "feat: main returns 42"]);
    let note = live
        .expect(Duration::from_secs(30), is_update)
        .expect("the commit after the claim is pushed");
    let changed = &note["params"]["_meta"]["yonk/changed"];
    assert_eq!(changed.as_array().unwrap().len(), 1, "{note}");
    assert_eq!(changed[0]["target"], "src/app.py::main");
    assert_eq!(changed[0]["branch"], "feature");

    drop(live);
    let _ = std::fs::remove_dir_all(&wt);
}
