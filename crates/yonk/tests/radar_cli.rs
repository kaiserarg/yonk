//! `yonk radar`: run the built binary against a repo with several local
//! worktrees and branches. Local git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

const BASE: &str =
    "export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n";

/// A temp dir holding the main repo (`main/`) and its worktrees, removed on drop.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-radar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("main")).unwrap();
        let f = Fixture(dir);
        f.git("main", &["init", "-q", "-b", "main"]);
        f.write("main", "src/a.ts", BASE);
        f.write("main", "notes.txt", "hello\n");
        f.commit("main", "base");
        f
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn dir(&self, wt: &str) -> PathBuf {
        self.0.join(wt)
    }

    fn git(&self, wt: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.dir(wt))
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
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, wt: &str, rel: &str, text: &str) {
        let p = self.dir(wt).join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, wt: &str, msg: &str) {
        self.git(wt, &["add", "-A"]);
        self.git(wt, &["commit", "-q", "-m", msg]);
    }

    /// `git worktree add ../<name> -b agent/<name>` from main.
    fn worktree(&self, name: &str) {
        let path = self.dir(name);
        self.git(
            "main",
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("agent/{name}"),
                path.to_str().unwrap(),
            ],
        );
    }

    fn yonk(&self, wt: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.dir(wt))
            .env_remove("YONK_AGENT_ID")
            .env_remove("YONK_AGENT")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", self.root())
            .output()
            .expect("run yonk")
    }

    fn radar_json(&self, wt: &str, target: &str) -> (i32, serde_json::Value) {
        let o = self.yonk(wt, &["radar", "--json", target]);
        let v = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
            panic!(
                "radar JSON: {e}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        });
        (code(&o), v)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("yonk exited normally")
}

/// (branch, entity, change, uncommitted) of each hit.
fn hits(v: &serde_json::Value) -> Vec<(String, String, String, bool)> {
    v["hits"]
        .as_array()
        .expect("hits array")
        .iter()
        .map(|h| {
            (
                h["branch"].as_str().unwrap_or_default().to_string(),
                h["entity"].as_str().unwrap_or("<file>").to_string(),
                h["change"].as_str().unwrap().to_string(),
                h["uncommitted"].as_bool().unwrap(),
            )
        })
        .collect()
}

/// Three worktrees: `main` (where radar runs), `alpha` (committed change to
/// `foo`) and `beta` (uncommitted change to `bar`).
fn three_worktrees(name: &str) -> Fixture {
    let f = Fixture::new(name);
    f.worktree("alpha");
    f.worktree("beta");
    f.write("alpha", "src/a.ts", &BASE.replace("return 1", "return 10"));
    f.commit("alpha", "alpha changes foo");
    f.write("beta", "src/a.ts", &BASE.replace("return 2", "return 20"));
    f
}

#[test]
fn same_function_is_reported_different_functions_are_not() {
    let f = three_worktrees("three");
    let s = |x: &str| x.to_string();

    let (c, v) = f.radar_json("main", "src/a.ts::foo");
    assert_eq!(c, 2, "{v}");
    assert_eq!(v["clear"], false);
    assert_eq!(
        hits(&v),
        vec![(s("agent/alpha"), s("foo"), s("modified"), false)]
    );
    let h = &v["hits"][0];
    assert_eq!(h["source"], "worktree");
    assert_eq!(h["kind"], "function");
    assert!(h["theirs"].as_str().unwrap().contains("return 10"));
    assert!(h["worktree"].as_str().unwrap().ends_with("alpha"));
    assert!(h["time"].as_u64().unwrap() > 0);

    // beta's edit is uncommitted, and only to bar.
    let (c, v) = f.radar_json("main", "src/a.ts::bar");
    assert_eq!(c, 2, "{v}");
    assert_eq!(
        hits(&v),
        vec![(s("agent/beta"), s("bar"), s("modified"), true)]
    );

    // From alpha: its own foo change is not reported; beta's bar is not foo.
    let (c, v) = f.radar_json("alpha", "src/a.ts::foo");
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["clear"], true);
    assert_eq!(v["checked"]["worktrees"], 2);

    // Whole file: both entities.
    let (c, v) = f.radar_json("main", "src/a.ts");
    assert_eq!(c, 2);
    assert_eq!(hits(&v).len(), 2, "{v}");

    // An untouched file is clear, with exit 0 in text mode too.
    let o = f.yonk("main", &["radar", "notes.txt"]);
    assert_eq!(code(&o), 0);
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("clear:"));
}

#[test]
fn text_output_names_branch_and_shows_their_version() {
    let f = three_worktrees("text");
    let o = f.yonk("main", &["radar", "src/a.ts::foo"]);
    assert_eq!(code(&o), 2);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("modified function foo on agent/alpha"),
        "{out}"
    );
    assert!(out.contains("| export function foo() {"), "{out}");
    assert!(out.contains("return 10"), "{out}");
}

#[test]
fn unmerged_branches_without_a_worktree_are_checked() {
    let f = Fixture::new("branch");
    f.git("main", &["checkout", "-q", "-b", "agent/gamma"]);
    f.write("main", "src/a.ts", &BASE.replace("return 1", "return 11"));
    f.commit("main", "gamma changes foo");
    f.git("main", &["checkout", "-q", "main"]);
    // A branch already merged into HEAD (no unmerged commits) is ignored.
    f.git("main", &["branch", "agent/old"]);

    let (c, v) = f.radar_json("main", "src/a.ts::foo");
    assert_eq!(c, 2, "{v}");
    let h = &v["hits"][0];
    assert_eq!(h["source"], "branch");
    assert_eq!(h["branch"], "agent/gamma");
    assert_eq!(h["agent"], "Tester");
    assert_eq!(h["worktree"], serde_json::Value::Null);
    assert_eq!(v["checked"]["branches"], 1);
    let (c, _) = f.radar_json("main", "src/a.ts::bar");
    assert_eq!(c, 0);
}

#[test]
fn live_claims_by_other_agents_are_reported() {
    let f = Fixture::new("claims");
    let o = f.yonk("main", &["claim", "--agent", "bob", "src/a.ts::foo"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));

    let (c, v) = f.radar_json("main", "src/a.ts::foo");
    assert_eq!(c, 2, "{v}");
    assert_eq!(v["hits"][0]["source"], "claim");
    assert_eq!(v["hits"][0]["agent"], "bob");
    assert_eq!(v["hits"][0]["change"], "claimed");
    // Bob's own claim does not block bob; other symbols are clear.
    let o = f.yonk("main", &["radar", "--agent", "bob", "src/a.ts::foo"]);
    assert_eq!(code(&o), 0);
    let (c, _) = f.radar_json("main", "src/a.ts::bar");
    assert_eq!(c, 0);
}

/// With no `--agent`, radar ignores the claims of the agent named by
/// `$YONK_AGENT_ID` (which wins over `$YONK_AGENT`).
#[test]
fn own_claims_are_ignored_for_yonk_agent_id() {
    let f = Fixture::new("envagentid");
    let o = f.yonk("main", &["claim", "--agent", "bob", "src/a.ts::foo"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    let radar = |env: &[(&str, &str)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
        cmd.args(["radar", "src/a.ts::foo"])
            .current_dir(f.dir("main"))
            .env_remove("YONK_AGENT_ID")
            .env_remove("YONK_AGENT")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CEILING_DIRECTORIES", f.root());
        for (k, v) in env {
            cmd.env(k, v);
        }
        code(&cmd.output().unwrap())
    };
    assert_eq!(radar(&[("YONK_AGENT_ID", "bob")]), 0);
    assert_eq!(
        radar(&[("YONK_AGENT_ID", "bob"), ("YONK_AGENT", "carol")]),
        0
    );
    assert_eq!(
        radar(&[("YONK_AGENT_ID", "carol"), ("YONK_AGENT", "bob")]),
        2
    );
    assert_eq!(radar(&[("YONK_AGENT_ID", ""), ("YONK_AGENT", "bob")]), 0);
    assert_eq!(radar(&[]), 2);
}

#[test]
fn claim_agent_names_the_worktree_branch() {
    let f = three_worktrees("agentid");
    let o = f.yonk("alpha", &["claim", "--agent", "alice", "src/other.ts"]);
    assert_eq!(code(&o), 0);
    let (_, v) = f.radar_json("main", "src/a.ts::foo");
    assert_eq!(v["hits"][0]["agent"], "alice", "{v}");
}

#[test]
fn json_output_matches_the_schema() {
    let f = three_worktrees("schema");
    let (_, v) = f.radar_json("main", "src/a.ts::foo");
    let keys = |o: &serde_json::Value| -> Vec<String> {
        o.as_object().unwrap().keys().cloned().collect::<Vec<_>>()
    };
    let mut top = keys(&v);
    top.sort();
    assert_eq!(
        top,
        [
            "checked",
            "clear",
            "hits",
            "path",
            "schema",
            "schema_version",
            "symbol",
            "version",
            "warnings"
        ]
    );
    assert_eq!(v["schema"], "yonk/radar");
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["version"], 1);
    assert_eq!(v["path"], "src/a.ts");
    assert_eq!(v["symbol"], "foo");
    let mut hit = keys(&v["hits"][0]);
    hit.sort();
    assert_eq!(
        hit,
        [
            "agent",
            "branch",
            "change",
            "entity",
            "kind",
            "path",
            "source",
            "theirs",
            "time",
            "uncommitted",
            "worktree"
        ]
    );
}

#[test]
fn paths_relative_to_a_subdirectory_resolve_to_the_repo_root() {
    let f = three_worktrees("subdir");
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["radar", "--json", "a.ts::foo"])
        .current_dir(f.dir("main").join("src"))
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env("GIT_CEILING_DIRECTORIES", f.root())
        .output()
        .unwrap();
    assert_eq!(code(&o), 2);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["path"], "src/a.ts");
}

#[test]
fn errors_exit_1() {
    let dir = std::env::temp_dir().join(format!("yonk-radar-norepo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["radar", "a.ts::foo"])
        .current_dir(&dir)
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code(&o), 1);

    let f = Fixture::new("badtarget");
    assert_eq!(code(&f.yonk("main", &["radar", "a.ts::"])), 1);
    for bad in ["../outside.ts::foo", "/etc/passwd", "src/a\nb.ts::foo"] {
        assert_eq!(code(&f.yonk("main", &["radar", bad])), 1, "{bad:?}");
    }
}

#[test]
fn ten_worktrees_answer_quickly() {
    let f = Fixture::new("ten");
    for i in 0..10 {
        let name = format!("w{i}");
        f.worktree(&name);
        f.write(
            &name,
            "src/a.ts",
            &BASE.replace("return 2", &format!("return {}", 100 + i)),
        );
        f.commit(&name, "change bar");
    }
    let start = Instant::now();
    let (c, v) = f.radar_json("main", "src/a.ts::foo");
    let elapsed = start.elapsed();
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["checked"]["worktrees"], 10);
    let (c, v) = f.radar_json("main", "src/a.ts::bar");
    assert_eq!(c, 2);
    assert_eq!(v["hits"].as_array().unwrap().len(), 10);
    // The budget is 200 ms on a release build; debug builds and loaded CI
    // machines get headroom so the test is not flaky.
    eprintln!("radar over 10 worktrees: {elapsed:?}");
    assert!(elapsed.as_millis() < 2000, "radar took {elapsed:?}");
}

/// Runs the pre-edit hook script on `payload`, as a harness would.
fn run_hook(f: &Fixture, payload: serde_json::Value) -> Output {
    use std::io::Write;
    let script = test_support::manifest_dir().join("assets/yonk-radar.py");
    let mut child = Command::new("python3")
        .arg(script)
        .current_dir(f.dir("main"))
        .env("YONK_BIN", env!("CARGO_BIN_EXE_yonk"))
        .env_remove("YONK_RADAR_HOOK")
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("python3 is installed");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// A Gemini CLI `BeforeTool` payload for `tool` on `src/a.ts`.
fn gemini_payload(f: &Fixture, tool: &str, input: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "session_id": tool,
        "hook_event_name": "BeforeTool",
        "tool_name": tool,
        "tool_input": input,
        "cwd": f.dir("main"),
    })
}

fn assert_blocks(out: Output) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(code(&out), 2, "{err}");
    assert!(err.contains("src/a.ts is changed elsewhere"), "{err}");
    assert!(out.stdout.is_empty(), "Gemini CLI parses stdout as JSON");
}

#[test]
fn hook_reads_gemini_write_file() {
    let f = three_worktrees("gemini-write");
    let input = serde_json::json!({"file_path": "src/a.ts", "content": "x"});
    assert_blocks(run_hook(&f, gemini_payload(&f, "write_file", input)));
}

#[test]
fn hook_reads_gemini_replace() {
    let f = three_worktrees("gemini-replace");
    let input = serde_json::json!({
        "file_path": f.dir("main").join("src/a.ts"),
        "old_string": "return 1",
        "new_string": "return 3",
    });
    assert_blocks(run_hook(&f, gemini_payload(&f, "replace", input)));
}

#[test]
fn hook_is_silent_on_unknown_gemini_payloads() {
    let f = three_worktrees("gemini-unknown");
    let path = serde_json::json!({"file_path": "src/a.ts"});
    for payload in [
        gemini_payload(&f, "read_file", path.clone()),
        gemini_payload(&f, "run_shell_command", path),
        gemini_payload(&f, "write_file", serde_json::json!({"content": "x"})),
        gemini_payload(&f, "replace", serde_json::json!({"file_path": 3})),
        gemini_payload(&f, "replace", serde_json::json!("src/a.ts")),
        serde_json::json!({"hook_event_name": "BeforeTool", "tool_name": ["replace"]}),
    ] {
        let out = run_hook(&f, payload.clone());
        assert_eq!(code(&out), 0, "{payload}");
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{payload}");
    }
}
