//! The pre-edit hook in `integrations/claude-code/hooks/`: feed it the
//! harness's pre-tool-use payload and check the block decision (exit 2) and
//! the message it hands back to the agent. Runs the real script with
//! `python3` against the built `yonk` binary in a temp repo with worktrees.
//! Local git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const SCRIPT: &str = "integrations/claude-code/hooks/yonk-radar.py";
const SETTINGS: &str = "integrations/claude-code/hooks/settings.json";

const BASE: &str =
    "export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// Temp dir with the main repo (`main/`) and its worktrees, removed on drop.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("main")).unwrap();
        let f = Fixture(dir);
        f.git("main", &["init", "-q", "-b", "main"]);
        f.write("main", "src/a.ts", BASE);
        f.write("main", "src/b.ts", BASE);
        f.write("main", "notes.txt", "hello\n");
        f.commit("main", "base");
        f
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

    /// Runs the hook from worktree `wt` with `payload` on stdin.
    fn hook(&self, wt: &str, payload: &serde_json::Value, env: &[(&str, &str)]) -> Output {
        run_hook(&self.dir(wt), payload.to_string().as_bytes(), env, &self.0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_hook(cwd: &Path, stdin: &[u8], env: &[(&str, &str)], ceiling: &Path) -> Output {
    let mut cmd = Command::new("python3");
    cmd.arg(repo_root().join(SCRIPT))
        .current_dir(cwd)
        .env("YONK_BIN", env!("CARGO_BIN_EXE_yonk"))
        .env_remove("YONK_RADAR_HOOK")
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", ceiling)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("python3 is installed");
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().expect("hook ran")
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("hook exited normally")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

/// A Claude Code `PreToolUse` payload.
fn claude_code(tool: &str, cwd: &Path, tool_input: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "session_id": "sess-1",
        "transcript_path": "/tmp/transcript.jsonl",
        "cwd": cwd,
        "permission_mode": "default",
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": tool_input,
    })
}

/// `main` (where the agent edits), `alpha` (committed change to `foo` in
/// a.ts) and `beta` (uncommitted change to `bar` in a.ts).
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
fn claude_code_edit_tools_are_blocked_with_radar_message() {
    let f = three_worktrees("tools");
    let main = f.dir("main");
    let a = main.join("src/a.ts");
    let a = a.to_str().unwrap();
    // Each edit tool's input shape, as Claude Code sends it.
    let cases = [
        (
            "Edit",
            serde_json::json!({"file_path": a, "old_string": "return 1", "new_string": "return 5"}),
        ),
        (
            "MultiEdit",
            serde_json::json!({"file_path": a, "edits": [{"old_string": "return 1", "new_string": "return 5"}]}),
        ),
        (
            "Write",
            serde_json::json!({"file_path": a, "content": BASE}),
        ),
        // Relative to the payload's `cwd`.
        (
            "Edit",
            serde_json::json!({"file_path": "src/a.ts", "old_string": "x", "new_string": "y"}),
        ),
    ];
    for (tool, input) in cases {
        let o = f.hook(
            "main",
            &claude_code(tool, &main, input.clone()),
            &[("YONK_RADAR_HOOK", "always")],
        );
        let err = stderr(&o);
        assert_eq!(code(&o), 2, "{tool} {input}: {err}");
        // What changed and where.
        assert!(
            err.contains("src/a.ts is changed elsewhere"),
            "{tool}: {err}"
        );
        assert!(
            err.contains("modified function foo on agent/alpha"),
            "{tool}: {err}"
        );
        assert!(err.contains("| export function foo() {"), "{tool}: {err}");
        assert!(err.contains("  return 10;"), "{tool}: {err}");
        assert!(
            err.contains("modified function bar on agent/beta") && err.contains(", uncommitted"),
            "{tool}: {err}"
        );
        // The suggested next step for each.
        assert!(err.contains("Suggested next step:"), "{tool}: {err}");
        assert!(
            err.contains("wait until agent/alpha lands and merge main first"),
            "{tool}: {err}"
        );
        assert!(
            err.contains("is editing function bar right now (uncommitted)")
                && err.contains("`yonk claim`"),
            "{tool}: {err}"
        );
    }
}

#[test]
fn clear_targets_and_other_tools_are_allowed() {
    let f = three_worktrees("allow");
    let main = f.dir("main");
    let p = |rel: &str| main.join(rel).to_str().unwrap().to_string();
    let outside = std::env::temp_dir().join("yonk-hook-outside.txt");
    let cases = [
        // Nobody else touched these files.
        claude_code(
            "Edit",
            &main,
            serde_json::json!({"file_path": p("src/b.ts"), "old_string": "1", "new_string": "2"}),
        ),
        claude_code(
            "Write",
            &main,
            serde_json::json!({"file_path": p("src/new/c.ts"), "content": "x"}),
        ),
        // Not an edit tool.
        claude_code(
            "Read",
            &main,
            serde_json::json!({"file_path": p("src/a.ts")}),
        ),
        claude_code("Bash", &main, serde_json::json!({"command": "ls src/a.ts"})),
        // Outside the repository.
        claude_code(
            "Write",
            &main,
            serde_json::json!({"file_path": outside, "content": "x"}),
        ),
        // Malformed input.
        claude_code("Edit", &main, serde_json::json!({"file_path": 7})),
        claude_code("Edit", &main, serde_json::json!("src/a.ts")),
    ];
    for payload in &cases {
        let o = f.hook("main", payload, &[("YONK_RADAR_HOOK", "always")]);
        assert_eq!(code(&o), 0, "{payload}: {}", stderr(&o));
    }
}

#[test]
fn main_moved_suggests_merging_main() {
    let f = Fixture::new("main-moved");
    f.worktree("work");
    f.write("main", "src/a.ts", &BASE.replace("return 1", "return 100"));
    f.commit("main", "main changes foo");
    let work = f.dir("work");
    let payload = claude_code(
        "Edit",
        &work,
        serde_json::json!({"file_path": work.join("src/a.ts"), "old_string": "return 1", "new_string": "return 5"}),
    );
    let o = f.hook("work", &payload, &[]);
    let err = stderr(&o);
    assert_eq!(code(&o), 2, "{err}");
    assert!(err.contains("modified function foo on main"), "{err}");
    assert!(
        err.contains("merge it (`git merge main`) or rebase"),
        "{err}"
    );
}

#[test]
fn claims_by_other_agents_suggest_coordinating() {
    let f = Fixture::new("claim");
    f.worktree("alpha");
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["claim", "--agent", "bob", "src/b.ts::bar"])
        .current_dir(f.dir("alpha"))
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        .env("GIT_CEILING_DIRECTORIES", &f.0)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let main = f.dir("main");
    let payload = claude_code(
        "Edit",
        &main,
        serde_json::json!({"file_path": main.join("src/b.ts"), "old_string": "return 2", "new_string": "return 5"}),
    );
    let o = f.hook("main", &payload, &[]);
    let err = stderr(&o);
    assert_eq!(code(&o), 2, "{err}");
    assert!(err.contains("claimed bar on agent/alpha by bob"), "{err}");
    assert!(
        err.contains("bob claimed bar: run `yonk who` and coordinate"),
        "{err}"
    );
}

#[test]
fn blocks_once_per_finding_then_lets_the_retry_through() {
    let f = three_worktrees("once");
    let main = f.dir("main");
    let edit = claude_code(
        "Edit",
        &main,
        serde_json::json!({"file_path": main.join("src/a.ts"), "old_string": "return 2", "new_string": "return 5"}),
    );
    assert_eq!(code(&f.hook("main", &edit, &[])), 2, "first attempt blocks");
    let o = f.hook("main", &edit, &[]);
    assert_eq!(code(&o), 0, "retry goes through: {}", stderr(&o));
    // A new finding (beta edits foo too) blocks again.
    f.write(
        "beta",
        "src/a.ts",
        &BASE
            .replace("return 2", "return 20")
            .replace("return 1", "return 11"),
    );
    assert_eq!(code(&f.hook("main", &edit, &[])), 2, "new finding blocks");
    // `off` disables the hook.
    f.write("beta", "src/a.ts", &BASE.replace("return 2", "return 21"));
    assert_eq!(
        code(&f.hook("main", &edit, &[("YONK_RADAR_HOOK", "off")])),
        0
    );
}

#[test]
fn fails_open_without_yonk_or_valid_payload() {
    let f = three_worktrees("open");
    let main = f.dir("main");
    let edit = claude_code(
        "Edit",
        &main,
        serde_json::json!({"file_path": main.join("src/a.ts"), "old_string": "a", "new_string": "b"}),
    );
    let missing = f.0.join("no-such-yonk");
    let o = f.hook(
        "main",
        &edit,
        &[
            ("YONK_BIN", missing.to_str().unwrap()),
            ("YONK_RADAR_HOOK", "always"),
        ],
    );
    assert_eq!(code(&o), 0);
    assert!(stderr(&o).contains("not found"), "{}", stderr(&o));

    for junk in [&b"not json"[..], b"", b"[1,2]", b"\xff\xfe"] {
        let o = run_hook(&main, junk, &[], &f.0);
        assert_eq!(code(&o), 0, "{junk:?}: {}", stderr(&o));
    }
}

#[test]
fn claude_code_settings_register_the_hook_for_edit_tools() {
    let text = std::fs::read_to_string(repo_root().join(SETTINGS)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    let entries = v["hooks"]["PreToolUse"]
        .as_array()
        .expect("PreToolUse array");
    assert_eq!(entries.len(), 1);
    let matcher = entries[0]["matcher"].as_str().expect("matcher");
    let tools: Vec<&str> = matcher.split('|').collect();
    for t in ["Edit", "MultiEdit", "Write"] {
        assert!(tools.contains(&t), "matcher {matcher} lacks {t}");
    }
    let hook = &entries[0]["hooks"][0];
    assert_eq!(hook["type"], "command");
    let command = hook["command"].as_str().unwrap();
    assert!(
        command.contains("$CLAUDE_PROJECT_DIR/.claude/hooks/yonk-radar.py"),
        "{command}"
    );
    // The install docs copy the script to the path the command runs.
    let readme = std::fs::read_to_string(repo_root().join("integrations/README.md")).unwrap();
    assert!(readme.contains(&format!("cp {SCRIPT} .claude/hooks/yonk-radar.py")));
    assert!(readme.contains(SETTINGS));
}

/// A Codex `PreToolUse` payload for `apply_patch`
/// (https://developers.openai.com/codex/hooks): the patch is in
/// `tool_input.command`.
fn codex_patch(cwd: &Path, patch: &str) -> serde_json::Value {
    serde_json::json!({
        "session_id": "codex-1",
        "transcript_path": null,
        "cwd": cwd,
        "hook_event_name": "PreToolUse",
        "model": "gpt-5",
        "turn_id": "turn-1",
        "permission_mode": "default",
        "tool_name": "apply_patch",
        "tool_use_id": "call-1",
        "tool_input": { "command": patch },
    })
}

#[test]
fn codex_apply_patch_is_blocked_with_radar_message() {
    let f = three_worktrees("codex");
    let main = f.dir("main");
    let abs = main.join("src/a.ts");
    let abs = abs.to_str().unwrap();
    let cases = [
        "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-  return 1;\n+  return 5;\n*** End Patch\n"
            .to_string(),
        // Absolute path, whitespace around markers, other files first.
        format!(
            "*** Begin Patch\n*** Add File: src/new.ts\n+x\n  *** Update File: {abs}  \n@@\n-  return 2;\n+  return 3;\n*** End Patch"
        ),
        // A rename away from the changed file.
        "*** Begin Patch\n*** Update File: src/a.ts\n*** Move to: src/z.ts\n*** End Patch\n"
            .to_string(),
        "*** Begin Patch\n*** Delete File: src/a.ts\n*** End Patch\n".to_string(),
    ];
    for patch in &cases {
        let o = f.hook(
            "main",
            &codex_patch(&main, patch),
            &[("YONK_RADAR_HOOK", "always")],
        );
        let err = stderr(&o);
        assert_eq!(code(&o), 2, "{patch}: {err}");
        assert!(err.contains("src/a.ts is changed elsewhere"), "{err}");
        assert!(
            err.contains("modified function foo on agent/alpha"),
            "{err}"
        );
        assert!(err.contains("Suggested next step:"), "{err}");
    }
}

#[test]
fn codex_patches_of_clear_files_and_markers_in_content_are_allowed() {
    let f = three_worktrees("codex-allow");
    let main = f.dir("main");
    let cases = [
        "*** Begin Patch\n*** Update File: src/b.ts\n@@\n-  return 1;\n+  return 5;\n*** End Patch\n",
        "*** Begin Patch\n*** Add File: src/new/c.ts\n+x\n*** End Patch\n",
        // `src/a.ts` only appears inside added and removed lines.
        "*** Begin Patch\n*** Add File: docs/x.md\n+*** Update File: src/a.ts\n*** Update File: notes.txt\n@@\n-*** Delete File: src/a.ts\n+hi\n*** End Patch\n",
        // Not a patch.
        "ls src/a.ts",
        "",
    ];
    for patch in cases {
        let o = f.hook(
            "main",
            &codex_patch(&main, patch),
            &[("YONK_RADAR_HOOK", "always")],
        );
        assert_eq!(code(&o), 0, "{patch}: {}", stderr(&o));
    }
    // Malformed input and other tools fail open.
    for input in [
        serde_json::json!({"command": 7}),
        serde_json::json!(null),
        serde_json::json!(["*** Update File: src/a.ts"]),
    ] {
        let mut payload = codex_patch(&main, "");
        payload["tool_input"] = input.clone();
        let o = f.hook("main", &payload, &[("YONK_RADAR_HOOK", "always")]);
        assert_eq!(code(&o), 0, "{input}: {}", stderr(&o));
    }
    let mut shell = codex_patch(&main, "");
    shell["tool_name"] = "Bash".into();
    shell["tool_input"] = serde_json::json!({"command": "*** Update File: src/a.ts"});
    let o = f.hook("main", &shell, &[("YONK_RADAR_HOOK", "always")]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

#[test]
fn codex_hooks_json_registers_the_hook_for_apply_patch() {
    let rel = "integrations/codex/hooks/hooks.json";
    let text = std::fs::read_to_string(repo_root().join(rel)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    let entries = v["hooks"]["PreToolUse"]
        .as_array()
        .expect("PreToolUse array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["matcher"], "apply_patch");
    let hook = &entries[0]["hooks"][0];
    assert_eq!(hook["type"], "command");
    let command = hook["command"].as_str().unwrap();
    assert!(
        command.contains("$(git rev-parse --show-toplevel)/.codex/hooks/yonk-radar.py"),
        "{command}"
    );
    let readme = std::fs::read_to_string(repo_root().join("integrations/README.md")).unwrap();
    assert!(readme.contains(&format!("cp {SCRIPT} .codex/hooks/yonk-radar.py")));
    assert!(readme.contains(rel));
}

/// A Grok Build `PreToolUse` payload from `tests/fixtures/grok-build/` with
/// `@CWD@` and `@FILE@` filled in (the shape Grok Build sends, snake_case
/// copies included; sources in `integrations/grok-build/README.md`).
fn grok_fixture(name: &str, cwd: &Path, file: &str) -> serde_json::Value {
    fn fill(v: &mut serde_json::Value, cwd: &str, file: &str) {
        match v {
            serde_json::Value::String(s) => *s = s.replace("@CWD@", cwd).replace("@FILE@", file),
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| fill(x, cwd, file)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| fill(x, cwd, file)),
            _ => {}
        }
    }
    let path = test_support::manifest_dir()
        .join("tests/fixtures/grok-build")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&text).expect("fixture is JSON");
    fill(&mut v, cwd.to_str().unwrap(), file);
    v
}

/// Grok Build clips a deny `reason` to this many characters before the model
/// sees it (`MAX_REASON_CHARS` in grok-build's `xai-grok-hooks/src/event.rs`).
const GROK_REASON_MAX: usize = 256;

#[test]
fn grok_build_edits_are_denied_with_radar_message() {
    let f = three_worktrees("grok");
    let main = f.dir("main");
    let abs = main.join("src/a.ts");
    let abs = abs.to_str().unwrap();
    // (fixture, file): every Grok edit tool, absolute and `cwd`-relative
    // paths, `workspaceRoot` standing in for a missing `cwd`
    // (hashline_edit.json), and inputs Grok truncated to JSON text.
    let cases = [
        ("search_replace.json", abs),
        ("search_replace.json", "src/a.ts"),
        ("search_replace_create.json", "src/a.ts"),
        ("hashline_edit.json", "src/a.ts"),
        ("write.json", "src/a.ts"),
        ("edit.json", "src/a.ts"),
        ("apply_patch.json", "src/a.ts"),
        ("apply_patch.json", abs),
        ("truncated.json", "src/a.ts"),
        ("truncated_patch.json", "src/a.ts"),
    ];
    for (fixture, file) in cases {
        let payload = grok_fixture(fixture, &main, file);
        // Real payloads carry the snake_case copies too.
        assert_eq!(payload["tool_name"], payload["toolName"], "{fixture}");
        let o = f.hook("main", &payload, &[("YONK_RADAR_HOOK", "always")]);
        let err = stderr(&o);
        assert_eq!(code(&o), 2, "{fixture} {file}: {err}");
        // The full report goes to stderr (Grok Build's log).
        assert!(err.contains("src/a.ts is changed elsewhere"), "{err}");
        assert!(err.contains("Suggested next step:"), "{err}");
        // Grok Build's deny answer on stdout: a one-line reason that fits in
        // what Grok hands the model, naming the change and the command that
        // prints the full report.
        let out: serde_json::Value =
            serde_json::from_slice(&o.stdout).expect("deny answer is JSON");
        assert_eq!(out["decision"], "deny", "{out}");
        let reason = out["reason"].as_str().unwrap();
        assert!(reason.chars().count() <= GROK_REASON_MAX, "{reason}");
        assert!(!reason.contains('\n'), "{reason}");
        assert!(
            reason.contains("src/a.ts: modified function foo on agent/alpha"),
            "{reason}"
        );
        assert!(reason.contains("`yonk radar src/a.ts`"), "{reason}");
    }
}

#[test]
fn grok_build_reason_stays_within_the_limit_for_long_reports() {
    // Two changed files with long paths in one patch: the reason must still
    // fit in what Grok Build keeps, on one line, starting with the summary.
    let f = Fixture::new("grok-long");
    let long_a = format!("src/{}/a.ts", "d".repeat(150));
    let long_b = format!("src/{}/b.ts", "e".repeat(150));
    f.write("main", &long_a, BASE);
    f.write("main", &long_b, BASE);
    f.commit("main", "long paths");
    f.worktree("alpha");
    f.write("alpha", &long_a, &BASE.replace("return 1", "return 10"));
    f.write("alpha", &long_b, &BASE.replace("return 2", "return 20"));
    f.commit("alpha", "alpha changes both");
    let main = f.dir("main");
    let patch = format!(
        "*** Begin Patch\n*** Update File: {long_a}\n@@\n-x\n+y\n*** Update File: {long_b}\n@@\n-x\n+y\n*** End Patch\n"
    );
    let mut payload = grok_fixture("apply_patch.json", &main, "src/a.ts");
    payload["toolInput"] = serde_json::json!({ "patch": patch });
    let o = f.hook("main", &payload, &[("YONK_RADAR_HOOK", "always")]);
    assert_eq!(code(&o), 2, "{}", stderr(&o));
    // Both files are in the full report on stderr.
    let err = stderr(&o);
    assert!(err.contains(&long_a) && err.contains(&long_b), "{err}");
    let out: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let reason = out["reason"].as_str().unwrap();
    assert!(reason.chars().count() <= GROK_REASON_MAX, "{reason}");
    assert!(!reason.contains('\n'), "{reason}");
    assert!(reason.starts_with("yonk radar: "), "{reason}");
}

#[test]
fn grok_build_once_mode_uses_the_session_id() {
    let f = three_worktrees("grok-once");
    let main = f.dir("main");
    let payload = grok_fixture("search_replace.json", &main, "src/a.ts");
    assert_eq!(code(&f.hook("main", &payload, &[])), 2);
    // The retry in the same session goes through.
    assert_eq!(code(&f.hook("main", &payload, &[])), 0);
    // Another session hears about it once.
    let mut other = payload.clone();
    other["sessionId"] = "grok-2".into();
    other["session_id"] = "grok-2".into();
    assert_eq!(code(&f.hook("main", &other, &[])), 2);
}

#[test]
fn grok_build_unknown_payloads_fall_through_silently() {
    let f = three_worktrees("grok-allow");
    let main = f.dir("main");
    let mut cases = vec![
        // A clear file.
        grok_fixture("search_replace.json", &main, "src/b.ts"),
        // Grok truncated the input inside the file path.
        grok_fixture("truncated_cut_path.json", &main, "src/a.ts"),
        // Not an edit tool.
        grok_fixture("run_terminal_command.json", &main, "src/a.ts"),
    ];
    let base = grok_fixture("search_replace.json", &main, "src/a.ts");
    // An unknown tool name, an unknown file field, no input, a wrong type,
    // a truncated input with no file field.
    for (key, value) in [
        ("toolName", serde_json::json!("write_everything")),
        ("toolName", serde_json::json!(7)),
        ("toolInput", serde_json::json!({"path": "src/a.ts"})),
        ("toolInput", serde_json::json!({"file_path": 7})),
        ("toolInput", serde_json::json!({"filePath": "src/a.ts"})),
        ("toolInput", serde_json::json!(null)),
        ("toolInput", serde_json::json!(["src/a.ts"])),
        (
            "toolInput",
            serde_json::json!("{\"old_string\":\"src/a.ts [truncated]"),
        ),
        (
            "toolInput",
            serde_json::json!("{\"file_path\":7 [truncated]"),
        ),
        // A file path that only appears inside another string value.
        (
            "toolInput",
            serde_json::json!("{\"new_string\":\"\\\"file_path\\\":\\\"src/a.ts\\\" [truncated]"),
        ),
    ] {
        let mut p = base.clone();
        p[key] = value;
        cases.push(p);
    }
    // The `edit` tool names its file `filePath`, not `file_path`.
    let mut edit = grok_fixture("edit.json", &main, "src/a.ts");
    edit["toolInput"] = serde_json::json!({"file_path": "src/a.ts"});
    cases.push(edit);
    // `apply_patch` carries its patch in `patch`, not Codex's `command`.
    let mut patch = grok_fixture("apply_patch.json", &main, "src/a.ts");
    patch["toolInput"] = serde_json::json!({"command": "*** Begin Patch\n*** Update File: src/a.ts\n*** End Patch\n"});
    cases.push(patch);
    let mut no_input = base.clone();
    no_input.as_object_mut().unwrap().remove("toolInput");
    cases.push(no_input);
    for (i, payload) in cases.iter().enumerate() {
        let o = f.hook("main", payload, &[("YONK_RADAR_HOOK", "always")]);
        assert_eq!(code(&o), 0, "{payload}: {}", stderr(&o));
        assert!(o.stdout.is_empty(), "{payload}");
        // Unrecognised payloads are silent; the clear file (case 0) ran radar,
        // which may print warnings.
        if i > 0 {
            assert!(stderr(&o).is_empty(), "{payload}: {}", stderr(&o));
        }
    }
}

#[test]
fn grok_build_hook_config_matches_the_script_table() {
    let rel = "integrations/grok-build/hooks/yonk.json";
    let text = std::fs::read_to_string(repo_root().join(rel)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    let entries = v["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let matcher = entries[0]["matcher"].as_str().unwrap();
    // Every tool in the matcher is one the script handles, and Grok Build's
    // own edit tools are matched.
    let script = std::fs::read_to_string(repo_root().join(SCRIPT)).unwrap();
    let table = script
        .split("GROK_EDIT_FIELDS = {")
        .nth(1)
        .and_then(|t| t.split('}').next())
        .expect("GROK_EDIT_FIELDS table");
    let mut handled: Vec<&str> = table
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"'))
        .filter_map(|l| l.split('"').next())
        .collect();
    let patch_tool = script
        .lines()
        .find_map(|l| l.strip_prefix("GROK_PATCH_TOOL = "))
        .expect("GROK_PATCH_TOOL")
        .trim_matches('"');
    handled.push(patch_tool);
    for tool in matcher.split('|') {
        assert!(handled.contains(&tool), "{tool} not in {handled:?}");
    }
    // Every tool set Grok Build can load (bead yonk-whir): its own
    // (`search_replace`), hashline (`hashline_edit`), OpenCode-style (`write`,
    // `edit`) and Codex-style (`apply_patch`). The matcher must name them all.
    for tool in [
        "search_replace",
        "hashline_edit",
        "write",
        "edit",
        "apply_patch",
    ] {
        assert!(matcher.split('|').any(|t| t == tool), "{matcher}");
    }
    let command = entries[0]["hooks"][0]["command"].as_str().unwrap();
    assert!(
        command.contains("$(git rev-parse --show-toplevel)/.grok/hooks/yonk-radar.py"),
        "{command}"
    );
    // Grok Build's documented `PreToolUse` timeout is 5 s, too short for a
    // radar run: the config sets its own, above the script's radar timeout.
    let timeout = entries[0]["hooks"][0]["timeout"].as_u64().expect("timeout");
    let radar = script
        .lines()
        .find_map(|l| l.strip_prefix("RADAR_TIMEOUT_SECS = "))
        .and_then(|n| n.trim().parse::<u64>().ok())
        .expect("RADAR_TIMEOUT_SECS");
    assert!(timeout > radar, "timeout {timeout} <= radar {radar}");
    // The hook fails open: never ask Grok Build to deny on a hook failure.
    assert!(!text.contains("failClosed"), "{text}");
    // The reason limit in the script is Grok Build's.
    assert!(
        script.contains(&format!("GROK_REASON_MAX = {GROK_REASON_MAX}")),
        "GROK_REASON_MAX"
    );
    // Each field is documented with its source and status.
    let readme =
        std::fs::read_to_string(repo_root().join("integrations/grok-build/README.md")).unwrap();
    assert!(readme.contains("https://docs.grok.com/build/features/hooks"));
    assert!(readme.contains("https://github.com/xai-org/grok-build/blob/2bdd1d6a"));
    for row in [
        "| Edit tool names |",
        "| File field |",
        "| Snake_case copies |",
        "| Deny reason |",
    ] {
        let line = readme
            .lines()
            .find(|l| l.starts_with(row))
            .unwrap_or_else(|| panic!("{row} row"));
        assert!(line.contains("Confirmed"), "{line}");
    }
    assert!(readme.contains(&format!("cp {SCRIPT} .grok/hooks/yonk-radar.py")));
    assert!(readme.contains(&format!("cp {rel} .grok/hooks/yonk.json")));
}

// --- Cursor (provisional payload) -------------------------------------------

/// Assumed Cursor `preToolUse` payloads (https://cursor.com/docs/agent/hooks;
/// the `tool_input` fields are PROVISIONAL, see `CURSOR_EDIT_FIELDS` in the
/// script). `{{ROOT}}` is the worktree the agent edits in.
const CURSOR_FIXTURES: &str = "crates/yonk/tests/fixtures/cursor_pretooluse";

fn cursor_fixture(name: &str, root: &Path) -> Vec<u8> {
    let path = repo_root().join(CURSOR_FIXTURES).join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
    let text = text.replace("{{ROOT}}", root.to_str().unwrap());
    serde_json::from_str::<serde_json::Value>(&text).expect("fixture is valid JSON");
    text.into_bytes()
}

#[test]
fn cursor_edits_of_a_changed_file_are_denied_with_radar_message() {
    let f = three_worktrees("cursor");
    let main = f.dir("main");
    // (fixture, directory the hook runs in): Cursor runs project hooks from
    // the project root; without `cwd` the first workspace root is used.
    for (name, run_in) in [
        ("write_absolute.json", main.clone()),
        ("write_relative_no_cwd.json", f.0.clone()),
        ("delete.json", main.clone()),
    ] {
        let o = run_hook(
            &run_in,
            &cursor_fixture(name, &main),
            &[("YONK_RADAR_HOOK", "always")],
            &f.0,
        );
        let err = stderr(&o);
        assert_eq!(code(&o), 2, "{name}: {err}");
        assert!(
            err.contains("src/a.ts is changed elsewhere"),
            "{name}: {err}"
        );
        assert!(
            err.contains("modified function foo on agent/alpha"),
            "{name}: {err}"
        );
        // Cursor's answer on stdout: deny, with the radar report for the agent.
        let out: serde_json::Value =
            serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(out["permission"], "deny", "{name}");
        let agent = out["agent_message"].as_str().unwrap();
        assert!(agent.contains("Suggested next step:"), "{name}: {agent}");
        assert!(out["user_message"].as_str().is_some(), "{name}");
    }
    // Once per finding, keyed by Cursor's conversation: the retry goes through.
    let payload = cursor_fixture("write_absolute.json", &main);
    assert_eq!(code(&run_hook(&main, &payload, &[], &f.0)), 2);
    let retry = run_hook(&main, &payload, &[], &f.0);
    assert_eq!(code(&retry), 0, "{}", stderr(&retry));
}

#[test]
fn cursor_unknown_payloads_fall_through_silently() {
    let f = three_worktrees("cursor-allow");
    let main = f.dir("main");
    for name in [
        // A clear file: radar runs and finds nothing.
        "write_clear_file.json",
        // Field names other than the provisional ones.
        "write_unknown_field.json",
        "write_input_not_object.json",
        // Tools and events outside the table.
        "unknown_edit_tool.json",
        "shell.json",
        "before_read_file.json",
    ] {
        let o = run_hook(
            &main,
            &cursor_fixture(name, &main),
            &[("YONK_RADAR_HOOK", "always")],
            &f.0,
        );
        assert_eq!(code(&o), 0, "{name}: {}", stderr(&o));
        assert!(o.stdout.is_empty(), "{name}: stdout {:?}", o.stdout);
        assert!(o.stderr.is_empty(), "{name}: stderr {}", stderr(&o));
    }
}

#[test]
fn cursor_hooks_json_registers_the_hook_for_write_and_delete() {
    let rel = "integrations/cursor/hooks/hooks.json";
    let text = std::fs::read_to_string(repo_root().join(rel)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(v["version"], 1);
    let entries = v["hooks"]["preToolUse"]
        .as_array()
        .expect("preToolUse array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["matcher"], "Write|Delete");
    // Project hooks run from the project root.
    assert_eq!(entries[0]["command"], "python3 .cursor/hooks/yonk-radar.py");
    // The script's provisional table names the same tools as the matcher.
    let script = std::fs::read_to_string(repo_root().join(SCRIPT)).unwrap();
    for tool in [
        "\"Write\": (\"file_path\",)",
        "\"Delete\": (\"file_path\",)",
    ] {
        assert!(script.contains(tool), "CURSOR_EDIT_FIELDS lacks {tool}");
    }
    // The docs give the install step, the provisional fields and their source.
    let readme =
        std::fs::read_to_string(repo_root().join("integrations/cursor/README.md")).unwrap();
    assert!(readme.contains(&format!("cp {SCRIPT} .cursor/hooks/yonk-radar.py")));
    assert!(readme.contains(rel));
    for needle in [
        "provisional",
        "`file_path`",
        "https://cursor.com/docs/agent/hooks",
        "yonk-cs6",
    ] {
        assert!(readme.contains(needle), "cursor README lacks {needle}");
    }
}
