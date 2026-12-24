//! Drift radar for agents: feed the built binary Claude Code `PreToolUse`
//! payloads (`yonk dupes --from-hook`) and call the MCP `similar` tool in a
//! temp repo, and check they point at the helper that already exists. Local
//! git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

/// The existing helper.
const HELPER: &str = r#"export function formatDate(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}
"#;

/// The same helper, alpha-renamed: what a second agent writes.
const COPY: &str = r#"export function fmtDay(x: Date): string {
  const year = x.getFullYear();
  const month = String(x.getMonth() + 1).padStart(2, "0");
  const dd = String(x.getDate()).padStart(2, "0");
  return `${year}-${month}-${dd}`;
}
"#;

/// New logic with nothing like it in the repo.
const UNRELATED: &str = r#"export function totalPrice(items: Item[], tax: number): number {
  let sum = 0;
  for (const item of items) {
    if (item.qty > 0 && !item.free) {
      sum += item.price * item.qty;
    }
  }
  return Math.round(sum * (1 + tax) * 100) / 100;
}
"#;

/// A temp git repo on `main`, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-dupes-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir);
        repo.git(&["init", "-q", "-b", "main"]);
        repo.write("README.md", "# demo\n");
        repo.commit("init");
        repo
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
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
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_DUPES_HOOK")
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    output_with_stdin(cmd, stdin)
}

/// Run `cmd` (stdio already piped) with `input` on its stdin and collect
/// its output, as `verify_hooks` does (#565).
///
/// The hook may exit before it reads stdin (for example when it is
/// disabled), so the write races its exit. The input is written on its own
/// thread while the output is read, so neither side can block the other,
/// and a broken pipe counts as "the hook didn't want it". Any other write
/// error still fails the test.
fn output_with_stdin(mut cmd: Command, input: &[u8]) -> Output {
    let mut child = cmd.spawn().expect("spawn the hook");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let input = input.to_vec();
    let writer = std::thread::spawn(move || match stdin.write_all(&input) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e),
        _ => Ok(()),
    });
    let out = child.wait_with_output().expect("waiting for the hook");
    writer
        .join()
        .expect("stdin writer thread")
        .expect("writing the hook's stdin");
    out
}

/// Pins the race `output_with_stdin` handles, without timing luck: 1 MiB
/// is far more than a pipe buffer, so a child that exits without reading
/// always breaks the pipe mid-write, and a child that reads must still get
/// every byte and its exit code.
#[test]
fn stdin_helper_survives_an_early_exit_and_delivers_all_input() {
    let big = vec![b'x'; 1 << 20];
    let piped = |script: &str| {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    };

    let out = output_with_stdin(piped("exit 3"), &big);
    assert_eq!(out.status.code(), Some(3));

    let out = output_with_stdin(piped("wc -c; exit 4"), &big);
    assert_eq!(out.status.code(), Some(4));
    let n = String::from_utf8_lossy(&out.stdout);
    assert_eq!(n.trim(), (1usize << 20).to_string(), "{n}");
}

/// Runs the hook on `payload`; asserts it exits 0 and returns stdout.
fn hook(repo: &Repo, payload: &[u8], env: &[(&str, &str)]) -> String {
    let out = yonk(repo.path(), &["dupes", "--from-hook"], payload, env);
    assert!(out.status.success(), "hook must always exit 0");
    String::from_utf8(out.stdout).unwrap()
}

fn write_payload(repo: &Repo, rel: &str, content: &str) -> Vec<u8> {
    json!({
        "session_id": "abc123",
        "cwd": repo.path(),
        "hook_event_name": "PreToolUse",
        "tool_name": "Write",
        "tool_input": { "file_path": repo.path().join(rel), "content": content },
    })
    .to_string()
    .into_bytes()
}

fn context(out: &str) -> String {
    let v: Value = serde_json::from_str(out.trim()).expect("hook output is JSON");
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert!(v["hookSpecificOutput"].get("permissionDecision").is_none());
    assert!(v["systemMessage"].as_str().is_some_and(|s| !s.is_empty()));
    v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn hook_warns_on_duplicate_helper() {
    let repo = Repo::new("dup");
    repo.write("src/util/date.ts", HELPER);
    repo.commit("add formatDate");

    // Writing a new file with a renamed copy.
    let out = hook(&repo, &write_payload(&repo, "src/a.ts", COPY), &[]);
    let ctx = context(&out);
    assert!(ctx.contains("fmtDay (src/a.ts)"), "{ctx}");
    assert!(
        ctx.contains(
            "100% structurally similar to formatDate at src/util/date.ts:1-6 (this worktree)"
        ),
        "{ctx}"
    );

    // An Edit that appends the copy to an existing file warns too.
    repo.write("src/b.ts", "export const x = 1;\n");
    let edit = json!({
        "tool_name": "Edit",
        "cwd": repo.path(),
        "tool_input": {
            "file_path": "src/b.ts",
            "old_string": "export const x = 1;\n",
            "new_string": format!("export const x = 1;\n\n{COPY}"),
        },
    });
    let ctx = context(&hook(&repo, edit.to_string().as_bytes(), &[]));
    assert!(ctx.contains("formatDate at src/util/date.ts"), "{ctx}");

    // Re-writing the helper's own file unchanged is not a duplicate of itself.
    let out = hook(
        &repo,
        &write_payload(&repo, "src/util/date.ts", HELPER),
        &[],
    );
    assert_eq!(out, "");
}

#[test]
fn hook_is_silent_on_new_logic_and_bad_payloads() {
    let repo = Repo::new("silent");
    repo.write("src/util/date.ts", HELPER);
    repo.write("notes.txt", "hello\n");
    repo.commit("add formatDate");

    let copy = write_payload(&repo, "src/a.ts", COPY);
    let read = json!({
        "tool_name": "Read",
        "tool_input": { "file_path": repo.path().join("src/util/date.ts") },
    })
    .to_string()
    .into_bytes();
    type Case<'a> = (&'a str, Vec<u8>, Vec<(&'a str, &'a str)>);
    let cases: Vec<Case> = vec![
        (
            "unrelated function",
            write_payload(&repo, "src/a.ts", UNRELATED),
            vec![],
        ),
        ("garbage JSON", b"{not json".to_vec(), vec![]),
        ("empty stdin", Vec::new(), vec![]),
        ("Read tool", read, vec![]),
        (
            "unsupported extension",
            write_payload(&repo, "notes.txt", COPY),
            vec![],
        ),
        (
            "edit that does not apply",
            json!({
                "tool_name": "Edit",
                "tool_input": {
                    "file_path": repo.path().join("src/util/date.ts"),
                    "old_string": "not in the file",
                    "new_string": COPY,
                },
            })
            .to_string()
            .into_bytes(),
            vec![],
        ),
        ("disabled", copy.clone(), vec![("YONK_DUPES_HOOK", "off")]),
    ];
    for (name, payload, env) in cases {
        assert_eq!(hook(&repo, &payload, &env), "", "{name}");
    }
    // The same copy, enabled, does warn: the table above is silent for its
    // own reasons.
    assert!(!hook(&repo, &copy, &[]).is_empty());
}

/// The flake of bead yonk-ipx7, with the real hook and no timing luck: a
/// disabled hook exits without reading its stdin, and a 1 MiB payload is far
/// more than a pipe buffer, so writing it always breaks the pipe. The hook
/// must still exit 0 and print nothing, and the test must not fail on the
/// broken pipe. Before #565 this failed about 1 run in 8 under load (the
/// small payloads above lose the race only sometimes).
#[test]
fn disabled_hook_ignores_a_payload_it_never_reads() {
    let repo = Repo::new("bigoff");
    repo.write("src/util/date.ts", HELPER);
    repo.commit("add formatDate");
    let mut big = write_payload(&repo, "src/a.ts", COPY);
    big.resize(1 << 20, b' ');
    for _ in 0..3 {
        assert_eq!(hook(&repo, &big, &[("YONK_DUPES_HOOK", "off")]), "");
    }
}

#[test]
fn hook_warns_on_copy_from_other_branch() {
    let repo = Repo::new("branch");
    repo.git(&["checkout", "-q", "-b", "agent/x"]);
    repo.write("src/util/date.ts", HELPER);
    repo.commit("agent x adds formatDate");
    repo.git(&["checkout", "-q", "main"]);
    assert!(!repo.path().join("src/util/date.ts").exists());

    let out = hook(&repo, &write_payload(&repo, "src/a.ts", COPY), &[]);
    let ctx = context(&out);
    assert!(
        ctx.contains("formatDate at src/util/date.ts:1-6 on branch agent/x"),
        "{ctx}"
    );
}

/// A Codex `PreToolUse` payload for `apply_patch`, with the fields the Codex
/// hook docs list (https://developers.openai.com/codex/hooks).
fn codex_payload(repo: &Repo, patch: &str) -> Vec<u8> {
    json!({
        "session_id": "s1",
        "transcript_path": null,
        "cwd": repo.path(),
        "hook_event_name": "PreToolUse",
        "model": "gpt-5-codex",
        "permission_mode": "default",
        "turn_id": "t1",
        "tool_name": "apply_patch",
        "tool_use_id": "call_1",
        "tool_input": { "command": patch },
    })
    .to_string()
    .into_bytes()
}

/// `text` as the `+` lines of a patch.
fn plus(text: &str) -> String {
    text.lines().map(|l| format!("+{l}\n")).collect()
}

#[test]
fn codex_apply_patch_add_and_update_warn() {
    let repo = Repo::new("codex");
    repo.write("src/util/date.ts", HELPER);
    repo.write("src/b.ts", "export const x = 1;\n");
    repo.commit("add formatDate");

    // `*** Add File:` with a renamed copy.
    let add = format!(
        "*** Begin Patch\n*** Add File: src/a.ts\n{}*** End Patch\n",
        plus(COPY)
    );
    let ctx = context(&hook(&repo, &codex_payload(&repo, &add), &[]));
    assert!(ctx.contains("fmtDay (src/a.ts)"), "{ctx}");
    assert!(
        ctx.contains("100% structurally similar to formatDate at src/util/date.ts:1-6"),
        "{ctx}"
    );

    // `*** Update File:` with a hunk that appends the copy after context.
    let update = format!(
        "*** Begin Patch\n*** Update File: src/b.ts\n@@\n export const x = 1;\n+\n{}*** End Patch\n",
        plus(COPY)
    );
    let ctx = context(&hook(&repo, &codex_payload(&repo, &update), &[]));
    assert!(ctx.contains("fmtDay (src/b.ts)"), "{ctx}");

    // Two files in one patch: one report naming both.
    let both = format!(
        "*** Begin Patch\n*** Add File: src/a.ts\n{}*** Update File: src/b.ts\n@@\n export const x = 1;\n+\n{}*** End Patch\n",
        plus(COPY),
        plus(COPY)
    );
    let out = hook(&repo, &codex_payload(&repo, &both), &[]);
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(
        v["systemMessage"],
        "yonk: 2 functions in 2 files look like copies of existing ones"
    );
    let ctx = context(&out);
    assert!(
        ctx.contains("(src/a.ts)") && ctx.contains("(src/b.ts)"),
        "{ctx}"
    );
}

#[test]
fn codex_apply_patch_is_silent_when_nothing_is_copied_or_the_patch_does_not_apply() {
    let repo = Repo::new("codex-silent");
    repo.write("src/util/date.ts", HELPER);
    repo.write("src/b.ts", "export const x = 1;\n");
    repo.commit("add formatDate");
    let cases: Vec<(&str, String)> = vec![
        (
            "new logic",
            format!(
                "*** Begin Patch\n*** Add File: src/a.ts\n{}*** End Patch\n",
                plus(UNRELATED)
            ),
        ),
        (
            "delete only",
            "*** Begin Patch\n*** Delete File: src/util/date.ts\n*** End Patch\n".into(),
        ),
        (
            "hunk that does not match the file",
            format!(
                "*** Begin Patch\n*** Update File: src/b.ts\n@@\n export const nope = 2;\n+\n{}*** End Patch\n",
                plus(COPY)
            ),
        ),
        (
            "not a patch",
            format!("+{COPY}"),
        ),
        (
            "unsupported extension",
            format!(
                "*** Begin Patch\n*** Add File: notes.txt\n{}*** End Patch\n",
                plus(COPY)
            ),
        ),
        // The helper moved and changed (81% like its old self): its old copy
        // here is the same function, not a duplicate.
        (
            "moved file",
            "*** Begin Patch\n*** Update File: src/util/date.ts\n*** Move to: src/util/dates.ts\n@@\n-  const day = String(d.getDate()).padStart(2, \"0\");\n+  const day = String(d.getUTCDate()).padStart(2, \"0\");\n*** End Patch\n".into(),
        ),
    ];
    for (name, patch) in cases {
        assert_eq!(
            hook(&repo, &codex_payload(&repo, &patch), &[]),
            "",
            "{name}"
        );
    }
    let off = format!(
        "*** Begin Patch\n*** Add File: src/a.ts\n{}*** End Patch\n",
        plus(COPY)
    );
    assert_eq!(
        hook(
            &repo,
            &codex_payload(&repo, &off),
            &[("YONK_DUPES_HOOK", "off")]
        ),
        ""
    );
}

/// A Grok Build `PreToolUse` payload as Grok Build sends it: the camelCase
/// envelope plus its snake_case copies (`tool_name`, `tool_input`, ...;
/// `SNAKE_CASE_ALIASES` in grok-build's `xai-grok-hooks/src/event.rs`).
fn grok_payload(repo: &Repo, tool: &str, input: Value) -> Vec<u8> {
    json!({
        "hookEventName": "pre_tool_use",
        "hook_event_name": "PreToolUse",
        "sessionId": "g1",
        "session_id": "g1",
        "cwd": repo.path(),
        "workspaceRoot": repo.path(),
        "toolName": tool,
        "tool_name": tool,
        "toolUseId": "call-1",
        "tool_use_id": "call-1",
        "toolInput": input,
        "tool_input": input,
        "toolInputTruncated": false,
    })
    .to_string()
    .into_bytes()
}

/// Agents write LF in `old_string` whatever the file has, and Claude Code and
/// Grok Build both apply that to a CRLF file, so the hook must too.
#[test]
fn hook_warns_on_an_lf_edit_of_a_crlf_file() {
    let repo = Repo::new("crlf");
    repo.write("src/util/date.ts", HELPER);
    repo.commit("add formatDate");
    repo.write("src/b.ts", "export const x = 1;\r\nexport const y = 2;\r\n");
    let lines = "export const x = 1;\nexport const y = 2;\n";
    let input = json!({
        "file_path": repo.path().join("src/b.ts"),
        "old_string": lines,
        "new_string": format!("{lines}\n{COPY}"),
    });
    let claude = json!({
        "tool_name": "Edit",
        "cwd": repo.path(),
        "tool_input": input,
    });
    for (agent, payload) in [
        ("Claude Code", claude.to_string().into_bytes()),
        ("Grok Build", grok_payload(&repo, "search_replace", input)),
    ] {
        let out = hook(&repo, &payload, &[]);
        assert!(!out.is_empty(), "{agent}: silent");
        let ctx = context(&out);
        assert!(
            ctx.contains("formatDate at src/util/date.ts"),
            "{agent}: {ctx}"
        );
    }
}

#[test]
fn grok_build_edit_gets_additional_context_and_never_blocks() {
    let repo = Repo::new("grok");
    repo.write("src/util/date.ts", HELPER);
    repo.write("src/b.ts", "export const x = 1;\n");
    repo.commit("add formatDate");
    let run = |payload: Vec<u8>| {
        let out = yonk(repo.path(), &["dupes", "--from-hook"], &payload, &[]);
        assert!(out.status.success(), "never blocks: exit 0");
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    // Grok Build reads `hookSpecificOutput.additionalContext` and hands it to
    // the model; no permission decision, so the edit is never blocked.
    let context = |stdout: &str| -> String {
        let v: Value = serde_json::from_str(stdout.trim()).expect("hook JSON on stdout");
        assert!(v.get("decision").is_none(), "{v}");
        assert!(
            v["hookSpecificOutput"].get("permissionDecision").is_none(),
            "{v}"
        );
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // `search_replace` creating a file (empty old_string).
    let (stdout, _) = run(grok_payload(
        &repo,
        "search_replace",
        json!({"file_path": "src/a.ts", "old_string": "", "new_string": COPY}),
    ));
    let ctx = context(&stdout);
    assert!(ctx.contains("yonk drift radar"), "{ctx}");
    assert!(ctx.contains("formatDate at src/util/date.ts:1-6"), "{ctx}");
    // `search_replace` editing an existing file.
    let (stdout, _) = run(grok_payload(
        &repo,
        "search_replace",
        json!({
            "file_path": repo.path().join("src/b.ts"),
            "old_string": "export const x = 1;\n",
            "new_string": format!("export const x = 1;\n\n{COPY}"),
        }),
    ));
    assert!(context(&stdout).contains("fmtDay (src/b.ts)"));
    // `write`, `edit` (camelCase fields) and `apply_patch` (patch in `patch`).
    let (stdout, _) = run(grok_payload(
        &repo,
        "write",
        json!({"file_path": "src/c.ts", "content": COPY}),
    ));
    assert!(context(&stdout).contains("fmtDay (src/c.ts)"));
    let (stdout, _) = run(grok_payload(
        &repo,
        "edit",
        json!({"filePath": "src/b.ts", "oldString": "export const x = 1;\n",
               "newString": format!("export const x = 1;\n\n{COPY}")}),
    ));
    assert!(context(&stdout).contains("fmtDay (src/b.ts)"));
    let added: String = COPY.lines().map(|l| format!("+{l}\n")).collect();
    let (stdout, _) = run(grok_payload(
        &repo,
        "apply_patch",
        json!({"patch": format!("*** Begin Patch\n*** Add File: src/d.ts\n{added}*** End Patch\n")}),
    ));
    assert!(context(&stdout).contains("fmtDay (src/d.ts)"));
    // Claude Code tool names, kept in case Grok Build sends them.
    let (stdout, _) = run(grok_payload(
        &repo,
        "Write",
        json!({"file_path": "src/c.ts", "content": COPY}),
    ));
    assert!(context(&stdout).contains("fmtDay (src/c.ts)"));
    // Silent: a tool whose result we cannot work out, new logic, odd input.
    for (tool, input) in [
        (
            "hashline_edit",
            json!({"file_path": "src/a.ts", "edits": []}),
        ),
        ("run_terminal_command", json!({"command": "ls"})),
        (
            "search_replace",
            json!({"file_path": "src/a.ts", "old_string": "", "new_string": UNRELATED}),
        ),
        (
            "search_replace",
            json!("{\"file_path\":\"src/a.ts\" [truncated]"),
        ),
        // `edit` with Claude-style field names, `apply_patch` with Codex's.
        (
            "edit",
            json!({"file_path": "src/c.ts", "old_string": "", "new_string": COPY}),
        ),
        (
            "apply_patch",
            json!({"command": format!("*** Begin Patch\n*** Add File: src/e.ts\n{added}*** End Patch\n")}),
        ),
    ] {
        assert_eq!(
            run(grok_payload(&repo, tool, input.clone())),
            (String::new(), String::new()),
            "{tool} {input}"
        );
    }
}

/// Grok Build also runs the hooks in `.claude/settings.json`, so with Claude
/// Code's and Grok Build's copy installed, `yonk dupes --from-hook` runs twice
/// for one tool call (yonk-8m1x). The first copy answers, the other stays
/// silent; a new call, or a Claude Code payload, still gets its warning.
#[test]
fn grok_build_call_seen_by_two_installed_hooks_warns_once() {
    let repo = Repo::new("grok-twice");
    repo.write("src/util/date.ts", HELPER);
    repo.commit("add formatDate");
    let write = |id: &str| -> Vec<u8> {
        let input = json!({"file_path": "src/a.ts", "content": COPY});
        let mut v: Value = serde_json::from_slice(&grok_payload(&repo, "write", input)).unwrap();
        v["toolUseId"] = json!(id);
        v["tool_use_id"] = json!(id);
        v.to_string().into_bytes()
    };
    // Sequential: the `.grok/hooks` copy, then the `.claude/settings.json` one.
    let first = hook(&repo, &write("call-a"), &[]);
    assert!(context(&first).contains("formatDate at src/util/date.ts:1-6"));
    assert_eq!(
        hook(&repo, &write("call-a"), &[]),
        "",
        "second copy is silent"
    );
    // Parallel: exactly one of two copies started together answers.
    let payload = write("call-b");
    let runs: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..2)
            .map(|_| s.spawn(|| hook(&repo, &payload, &[])))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(runs.iter().filter(|o| !o.is_empty()).count(), 1, "{runs:?}");
    // The next tool call (a new `toolUseId`) warns again.
    assert!(context(&hook(&repo, &write("call-c"), &[])).contains("formatDate"));
    // A mark past its lifetime belongs to no live call: answer again.
    let seen = repo.path().join(".git/yonk/dupes-hook-seen");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for e in std::fs::read_dir(&seen).unwrap() {
        std::fs::File::options()
            .write(true)
            .open(e.unwrap().path())
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    assert!(context(&hook(&repo, &write("call-a"), &[])).contains("formatDate"));
    // ...and the stale marks of other calls are pruned.
    assert_eq!(std::fs::read_dir(&seen).unwrap().count(), 1);
    // Without a `toolUseId` there is nothing to tell calls apart: answer.
    let mut v: Value = serde_json::from_slice(&write("x")).unwrap();
    v.as_object_mut().unwrap().remove("toolUseId");
    let bare = v.to_string().into_bytes();
    assert!(!hook(&repo, &bare, &[]).is_empty());
    assert!(!hook(&repo, &bare, &[]).is_empty());
    // Claude Code payloads are one hook per call: never deduplicated.
    let claude = write_payload(&repo, "src/b.ts", COPY);
    assert!(!hook(&repo, &claude, &[]).is_empty());
    assert!(!hook(&repo, &claude, &[]).is_empty());
}

#[test]
fn mcp_similar_tool_lists_matches() {
    let repo = Repo::new("mcp");
    repo.write("src/util/date.ts", HELPER);
    repo.commit("add formatDate");

    let lines = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"test","version":"0"}}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"similar","arguments":{"code": COPY, "path": "src/a.ts"}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
            "name":"similar","arguments":{"code": UNRELATED, "path": "src/a.ts"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{
            "name":"similar","arguments":{"target": "src/util/date.ts::formatDate"}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{
            "name":"similar","arguments":{"code": COPY}}}),
    ];
    let mut stdin = Vec::new();
    for l in &lines {
        stdin.extend_from_slice(format!("{l}\n").as_bytes());
    }
    let out = yonk(repo.path(), &["mcp"], &stdin, &[]);
    assert!(out.status.success());
    let resp: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resp.len(), 6, "{resp:?}");

    let tools = resp[1]["result"]["tools"].as_array().unwrap();
    let t = tools
        .iter()
        .find(|t| t["name"] == "similar")
        .expect("similar");
    assert!(t["description"]
        .as_str()
        .unwrap()
        .contains("Call it before writing a new helper"));
    assert!(t["inputSchema"]["properties"]["code"].is_object());

    let text = |r: &Value| {
        assert_eq!(r["result"]["isError"], false, "{r}");
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let hit = text(&resp[2]);
    assert!(hit.contains("fmtDay (src/a.ts) is similar to:"), "{hit}");
    assert!(
        hit.contains("100% formatDate at src/util/date.ts:1-6 (this worktree)"),
        "{hit}"
    );
    assert_eq!(text(&resp[3]), "no similar function found");
    // An existing function is not its own duplicate.
    assert_eq!(text(&resp[4]), "no similar function found");
    assert_eq!(resp[5]["result"]["isError"], true, "{}", resp[5]);
}

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// The single `PreToolUse` group of a shipped hook config: (matcher, hook).
fn pre_tool_use(rel: &str) -> (String, Value) {
    let text = std::fs::read_to_string(repo_root().join(rel)).unwrap();
    let v: Value = serde_json::from_str(&text).expect("valid JSON");
    let groups = v["hooks"]["PreToolUse"].as_array().expect("PreToolUse");
    assert_eq!(groups.len(), 1, "{rel}");
    assert!(!text.contains("failClosed"), "{rel} must fail open");
    let hook = groups[0]["hooks"][0].clone();
    assert_eq!(hook["type"], "command", "{rel}");
    assert_eq!(hook["command"], "yonk dupes --from-hook", "{rel}");
    // Both harnesses' default PreToolUse timeouts are short for a scan.
    assert!(hook["timeout"].as_u64().unwrap() >= 30, "{rel}");
    (groups[0]["matcher"].as_str().unwrap().to_owned(), hook)
}

#[test]
fn codex_and_grok_dupes_hook_configs_match_the_hook() {
    let (codex, _) = pre_tool_use("integrations/codex/hooks/dupes.json");
    assert_eq!(codex, "apply_patch");

    // The Grok matcher lists exactly the tools in `GROK_TOOLS`.
    let (grok, _) = pre_tool_use("integrations/grok-build/hooks/dupes.json");
    let src = std::fs::read_to_string(repo_root().join("crates/yonk/src/dupes_hook.rs")).unwrap();
    let table = src
        .split("const GROK_TOOLS: &[(&str, &str)] = &[")
        .nth(1)
        .and_then(|t| t.split("];").next())
        .expect("GROK_TOOLS table");
    let mut listed: Vec<&str> = table
        .lines()
        .filter_map(|l| l.trim().strip_prefix("(\""))
        .filter_map(|l| l.split('"').next())
        .collect();
    listed.sort_unstable();
    let mut matched: Vec<&str> = grok.split('|').collect();
    matched.sort_unstable();
    assert_eq!(matched, listed);

    let readme = std::fs::read_to_string(repo_root().join("integrations/README.md")).unwrap();
    assert!(readme.contains("codex/hooks/dupes.json"));
    assert!(readme.contains("grok-build/hooks/dupes.json"));
    let grok_readme =
        std::fs::read_to_string(repo_root().join("integrations/grok-build/README.md")).unwrap();
    assert!(grok_readme.contains("## Drift radar hook (provisional)"));
    assert!(grok_readme.contains("UNCONFIRMED"));
}
