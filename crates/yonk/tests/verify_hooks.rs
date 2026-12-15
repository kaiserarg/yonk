//! The agent hooks under `integrations/hooks/` (bead `yonk-85m.8`): the
//! Claude Code and Codex `PreToolUse` configs and the git `pre-push` hook all
//! call `yonk-verify-hook.sh`, which runs `yonk verify --json`, then the
//! affected tests, and surfaces a failure (exit 2, reason on stderr).
//!
//! The script is tested twice: against a fake `yonk` that logs its
//! arguments (every branch of the script), and end to end with the real
//! binary in a temp repo whose `pytest` is a shim, through a real `git push`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

use serde_json::Value;

fn hooks_dir() -> PathBuf {
    test_support::manifest_dir().join("../../integrations/hooks")
}

fn read(rel: &str) -> String {
    let path = hooks_dir().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// The single hook command of a Claude-style hooks config, and its entry.
fn pre_tool_use(rel: &str) -> (Value, Value) {
    let v: Value = serde_json::from_str(&read(rel)).expect("valid JSON");
    let groups = v["hooks"]["PreToolUse"].as_array().expect("PreToolUse");
    assert_eq!(groups.len(), 1, "{rel}");
    let hooks = groups[0]["hooks"].as_array().expect("hooks");
    assert_eq!(hooks.len(), 1, "{rel}");
    (groups[0].clone(), hooks[0].clone())
}

#[test]
fn claude_code_config_runs_the_hook_before_bash_and_pr_tools() {
    let (group, hook) = pre_tool_use("claude-code/settings.json");
    let matcher = group["matcher"].as_str().expect("matcher");
    assert!(matcher.split('|').any(|m| m == "Bash"), "{matcher}");
    assert!(matcher.contains("create_pull_request"), "{matcher}");
    assert_eq!(hook["type"], "command");
    let cmd = hook["command"].as_str().unwrap();
    assert!(cmd.contains("$CLAUDE_PROJECT_DIR"), "{cmd}");
    assert!(
        cmd.ends_with("/.claude/hooks/yonk-verify-hook.sh\""),
        "{cmd}"
    );
    // `sh <script>`, like the radar hook: no exec bit needed after a copy.
    assert!(cmd.starts_with("sh "), "{cmd}");
    // Tests take a while; Claude Code's default 60s timeout is too short.
    assert!(hook["timeout"].as_u64().unwrap() >= 600);
}

#[test]
fn codex_config_runs_the_hook_on_every_tool() {
    let (group, hook) = pre_tool_use("codex/hooks.json");
    // No matcher: the script filters for publishing commands itself.
    assert!(group.get("matcher").is_none());
    assert_eq!(hook["type"], "command");
    let cmd = hook["command"].as_str().unwrap();
    assert!(
        cmd.ends_with("/.codex/hooks/yonk-verify-hook.sh\""),
        "{cmd}"
    );
    assert!(cmd.starts_with("sh "), "{cmd}");
    assert!(hook["timeout"].as_u64().unwrap() >= 600);
}

/// `yonk init --agent` installs the radar hook into the same settings files.
/// The verify group must sit next to it as a separate `PreToolUse` group: a
/// different hook directory entry, a matcher that never fires on edit tools,
/// and no `yonk-radar.py` in its command (init finds and removes its own
/// hook by that name, so it must never take the verify hook with it).
#[test]
fn verify_groups_coexist_with_the_init_radar_hook() {
    let integrations = hooks_dir().join("..");
    for (radar_rel, verify_rel, dir) in [
        (
            "claude-code/hooks/settings.json",
            "claude-code/settings.json",
            "/.claude/hooks/",
        ),
        (
            "codex/hooks/hooks.json",
            "codex/hooks.json",
            "/.codex/hooks/",
        ),
    ] {
        let radar_text = std::fs::read_to_string(integrations.join(radar_rel)).expect(radar_rel);
        let mut merged: Value = serde_json::from_str(&radar_text).expect("radar JSON");
        let (verify_group, verify_hook) = pre_tool_use(verify_rel);
        let radar_group = merged["hooks"]["PreToolUse"][0].clone();
        let radar_cmd = radar_group["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .to_owned();
        let verify_cmd = verify_hook["command"].as_str().unwrap();
        assert!(
            radar_cmd.contains("yonk-radar.py") && radar_cmd.contains(dir),
            "{radar_cmd}"
        );
        assert!(verify_cmd.contains(dir), "{verify_cmd}");
        assert!(!verify_cmd.contains("yonk-radar.py"), "{verify_cmd}");
        if let Some(m) = verify_group["matcher"].as_str() {
            for edit_tool in ["Edit", "MultiEdit", "Write", "NotebookEdit", "apply_patch"] {
                assert!(!m.split('|').any(|t| t == edit_tool), "{verify_rel}: {m}");
            }
        }
        // Appending the verify group keeps both hooks.
        merged["hooks"]["PreToolUse"]
            .as_array_mut()
            .unwrap()
            .push(verify_group);
        let cmds: Vec<&str> = merged["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|g| g["hooks"][0]["command"].as_str())
            .collect();
        assert_eq!(cmds, [radar_cmd.as_str(), verify_cmd], "{verify_rel}");
    }
}

#[test]
fn git_hook_and_script_call_yonk_verify_json() {
    assert!(read("git/pre-push").contains("yonk-verify-hook.sh\" --always"));
    let script = read("yonk-verify-hook.sh");
    assert!(script.contains("verify --json"));
    assert!(script.starts_with("#!/bin/sh\n"));
    // The README documents every file it ships.
    let readme = read("README.md");
    for f in [
        "yonk-verify-hook.sh",
        "claude-code/settings.json",
        "codex/hooks.json",
        "git/pre-push",
        "yonk verify --json",
        "yonk init --agent",
    ] {
        assert!(readme.contains(f), "README.md lacks {f}");
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Output, Stdio};

    fn executable(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yonk-verify-hooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script() -> PathBuf {
        hooks_dir().join("yonk-verify-hook.sh")
    }

    fn stderr(out: &Output) -> String {
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    /// A fake `yonk` in `dir`: logs its arguments, answers `verify --json`
    /// with `$FAKE_JSON` (exit `$FAKE_JSON_EXIT`) and `verify` with a test
    /// failure line (exit `$FAKE_RUN_EXIT`).
    fn fake_yonk(dir: &Path) -> (PathBuf, PathBuf) {
        let bin = dir.join("yonk");
        let log = dir.join("yonk.log");
        executable(
            &bin,
            &format!(
                r#"#!/bin/sh
echo "$*" >> '{log}'
case " $* " in
  *" --json "*) printf '%s\n' "$FAKE_JSON"; echo "$FAKE_JSON_ERR" >&2; exit ${{FAKE_JSON_EXIT:-0}} ;;
  *) echo "FAIL tests/test_area.py::test_area"; exit ${{FAKE_RUN_EXIT:-0}} ;;
esac
"#,
                log = log.display()
            ),
        );
        (bin, log)
    }

    fn plan_json(mode: &str, selected: usize) -> String {
        let reason = match mode {
            "none" => Value::from("no code, test or config changes"),
            "full" => Value::from("changed paths outside the test map: go.sum"),
            _ => Value::Null,
        };
        serde_json::to_string_pretty(&serde_json::json!({
            "base": "abc123",
            "changed_entities": [{ "path": "app/\"mode\": \"none\".py", "entity": null }],
            "head": "worktree",
            "mode": mode,
            "reason": reason,
            "selected": selected,
            "tests": [],
            "total_tests": 6,
            "unmapped": [],
        }))
        .unwrap()
    }

    /// Run `cmd` with `input` on its stdin and collect its output.
    ///
    /// The hook may exit before it reads stdin (`--always`, a skip, a
    /// missing yonk), so the write races its exit: under load the pipe is
    /// often closed first (`yonk-ragt`). The input is written on its own
    /// thread while the output is read, so neither side can block the
    /// other, and a broken pipe counts as "the hook didn't want it". Any
    /// other write error still fails the test.
    fn output_with_stdin(mut cmd: Command, input: &str) -> Output {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("sh is installed");
        let mut stdin = child.stdin.take().expect("piped stdin");
        let input = input.as_bytes().to_vec();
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

    /// Pins the race `output_with_stdin` handles (`yonk-1qch`), without
    /// timing luck: 1 MiB is far more than a pipe buffer, so a child that
    /// exits without reading always breaks the pipe mid-write, and a child
    /// that reads must still get every byte and its exit code.
    #[test]
    fn stdin_helper_survives_an_early_exit_and_delivers_all_input() {
        let big = "x".repeat(1 << 20);

        let mut early = Command::new("sh");
        early.args(["-c", "exit 3"]);
        let out = output_with_stdin(early, &big);
        assert_eq!(out.status.code(), Some(3));

        let mut reader = Command::new("sh");
        reader.args(["-c", "wc -c; exit 4"]);
        let out = output_with_stdin(reader, &big);
        assert_eq!(out.status.code(), Some(4));
        let n = String::from_utf8_lossy(&out.stdout);
        assert_eq!(n.trim(), (1usize << 20).to_string(), "{n}");
    }

    fn run_hook(args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new("sh");
        cmd.arg(script())
            .args(args)
            .env_remove("YONK_VERIFY_SKIP")
            .env_remove("YONK_VERIFY_ARGS");
        for (k, v) in env {
            cmd.env(k, v);
        }
        output_with_stdin(cmd, stdin)
    }

    fn bash_event(command: &str) -> String {
        serde_json::json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": command },
        })
        .to_string()
    }

    struct Case {
        name: &'static str,
        args: &'static [&'static str],
        stdin: String,
        env: Vec<(&'static str, String)>,
        code: i32,
        /// Expected `yonk` invocations, in order.
        calls: &'static [&'static str],
        /// Substrings the hook's stderr must contain.
        stderr: &'static [&'static str],
    }

    #[test]
    fn hook_script_gates_publishing_and_surfaces_failures() {
        let dir = scratch("fake");
        let (bin, log) = fake_yonk(&dir);
        let selected = plan_json("selected", 1);
        let env = |extra: &[(&'static str, &str)]| -> Vec<(&'static str, String)> {
            let mut v = vec![("FAKE_JSON", selected.clone())];
            for (k, val) in extra {
                v.retain(|(key, _)| key != k);
                v.push((k, val.to_string()));
            }
            v
        };
        let both: &[&str] = &["verify --json", "verify"];
        let cases = vec![
            Case {
                name: "unrelated command passes untouched",
                args: &[],
                stdin: bash_event("cargo test && git status"),
                env: env(&[]),
                code: 0,
                calls: &[],
                stderr: &[],
            },
            Case {
                name: "push with passing tests",
                args: &[],
                stdin: bash_event("git push -u origin HEAD"),
                env: env(&[]),
                code: 0,
                calls: both,
                stderr: &["yonk verify: passed (mode selected, 1 of 6 test files)"],
            },
            Case {
                name: "gh pr create with failing tests is blocked",
                args: &[],
                stdin: bash_event("gh pr create --fill"),
                env: env(&[("FAKE_RUN_EXIT", "1")]),
                code: 2,
                calls: both,
                stderr: &[
                    "yonk verify failed (exit 1): mode selected, 1 of 6 test files",
                    "FAIL tests/test_area.py::test_area",
                ],
            },
            Case {
                name: "full mode runs and reports the reason",
                args: &[],
                stdin: bash_event("cd web && git -C .. push"),
                env: env(&[
                    ("FAKE_JSON", &plan_json("full", 6)),
                    ("FAKE_RUN_EXIT", "1"),
                ]),
                code: 2,
                calls: both,
                stderr: &["mode full, 6 of 6 test files (changed paths outside the test map: go.sum)"],
            },
            Case {
                name: "selection error is blocked and shown",
                args: &[],
                stdin: bash_event("gh pr ready 12"),
                env: env(&[
                    ("FAKE_JSON_EXIT", "2"),
                    ("FAKE_JSON_ERR", "yonk: no base ref found"),
                ]),
                code: 2,
                calls: &["verify --json"],
                stderr: &["yonk verify --json failed (exit 2)", "yonk: no base ref found"],
            },
            Case {
                name: "nothing affected runs nothing",
                args: &[],
                stdin: bash_event("git push"),
                env: env(&[("FAKE_JSON", &plan_json("none", 0)), ("FAKE_RUN_EXIT", "1")]),
                code: 0,
                calls: &["verify --json"],
                stderr: &["no affected tests (no code, test or config changes)"],
            },
            Case {
                name: "unparseable plan still runs the tests",
                args: &[],
                stdin: bash_event("git push"),
                env: env(&[("FAKE_JSON", "garbage"), ("FAKE_RUN_EXIT", "1")]),
                code: 2,
                calls: both,
                stderr: &["mode unknown"],
            },
            Case {
                name: "MCP pull request tool is gated",
                args: &[],
                stdin: r#"{"tool_name":"mcp__github__create_pull_request","tool_input":{"title":"x"}}"#
                    .into(),
                env: env(&[("FAKE_RUN_EXIT", "1")]),
                code: 2,
                calls: both,
                stderr: &["yonk verify failed"],
            },
            Case {
                name: "Codex argv-style shell command is gated",
                args: &[],
                stdin: r#"{"tool_name":"shell","tool_input":{"command":["bash","-lc","git push origin HEAD"]}}"#
                    .into(),
                env: env(&[]),
                code: 0,
                calls: both,
                stderr: &["passed"],
            },
            Case {
                name: "--always ignores stdin (git pre-push)",
                args: &["--always"],
                stdin: String::new(),
                env: env(&[("FAKE_RUN_EXIT", "1")]),
                code: 2,
                calls: both,
                stderr: &["yonk verify failed"],
            },
            Case {
                name: "YONK_VERIFY_ARGS reach both calls",
                args: &[],
                stdin: bash_event("git push"),
                env: env(&[("YONK_VERIFY_ARGS", "--base develop")]),
                code: 0,
                calls: &["verify --json --base develop", "verify --base develop"],
                stderr: &[],
            },
            Case {
                name: "YONK_VERIFY_SKIP bypasses",
                args: &[],
                stdin: bash_event("git push"),
                env: env(&[("YONK_VERIFY_SKIP", "1"), ("FAKE_RUN_EXIT", "1")]),
                code: 0,
                calls: &[],
                stderr: &["skipped"],
            },
        ];

        for case in &cases {
            let _ = std::fs::remove_file(&log);
            let mut env: Vec<(&str, &str)> = vec![("YONK_BIN", bin.to_str().unwrap())];
            env.extend(case.env.iter().map(|(k, v)| (*k, v.as_str())));
            let out = run_hook(case.args, &case.stdin, &env);
            let err = stderr(&out);
            assert_eq!(out.status.code(), Some(case.code), "{}: {err}", case.name);
            let calls: Vec<String> = std::fs::read_to_string(&log)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect();
            assert_eq!(calls, case.calls, "{}", case.name);
            for want in case.stderr {
                assert!(
                    err.contains(want),
                    "{}: stderr lacks {want:?}:\n{err}",
                    case.name
                );
            }
        }

        // Without yonk installed the hook warns and lets the call through.
        let missing = dir.join("no-such-yonk");
        let out = run_hook(
            &[],
            &bash_event("git push"),
            &[("YONK_BIN", missing.to_str().unwrap())],
        );
        assert_eq!(out.status.code(), Some(0));
        assert!(stderr(&out).contains("not on PATH"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new("git");
        cmd.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
            .arg("commit.gpgsign=false")
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_VERIFY_SKIP")
            .env_remove("YONK_VERIFY_ARGS");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.output().expect("git is installed")
    }

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = git(dir, args, &[]);
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let dest = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &dest);
            } else {
                std::fs::copy(entry.path(), dest).unwrap();
            }
        }
    }

    /// The real `yonk verify` through the installed git pre-push hook and
    /// through the agent hook, with `pytest` replaced by a shim.
    #[test]
    fn real_yonk_verify_blocks_a_push_and_an_agent_pr() {
        let base = scratch("e2e");
        let remote = base.join("remote.git");
        let repo = base.join("repo");
        git_ok(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        copy_dir(
            &test_support::manifest_dir().join("../yonk-core/src/verify/fixtures/py"),
            &repo,
        );
        git_ok(&repo, &["init", "-q", "-b", "main"]);
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-q", "-m", "init"]);
        git_ok(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git_ok(&repo, &["push", "-q", "origin", "main"]);

        // PATH: the real yonk and a pytest shim that logs and exits $FAKE_EXIT.
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_yonk"), bin.join("yonk")).unwrap();
        let log = base.join("pytest.log");
        executable(
            &bin.join("pytest"),
            &format!(
                "#!/bin/sh\necho \"pytest $*\" >> '{}'\necho 'E   assert 2.0 > 3'\nexit ${{FAKE_EXIT:-0}}\n",
                log.display()
            ),
        );
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        // Install the git hook as the README says.
        let hooks = repo.join(".git/hooks");
        for f in ["yonk-verify-hook.sh", "git/pre-push"] {
            let src = hooks_dir().join(f);
            let dest = hooks.join(Path::new(f).file_name().unwrap());
            std::fs::copy(&src, &dest).unwrap();
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let core = repo.join("app/core.py");
        let text = std::fs::read_to_string(&core).unwrap();
        std::fs::write(&core, text.replace("PI * r * r", "PI * r ** 2")).unwrap();
        git_ok(&repo, &["commit", "-q", "-am", "area"]);

        // Failing tests abort the push, and say which test file ran.
        let push = ["push", "-q", "origin", "HEAD:feature"];
        let out = git(&repo, &push, &[("PATH", &path), ("FAKE_EXIT", "1")]);
        let err = stderr(&out);
        assert!(!out.status.success(), "push should fail: {err}");
        assert!(
            err.contains("yonk verify failed (exit 1): mode selected"),
            "{err}"
        );
        assert!(err.contains("assert 2.0 > 3"), "{err}");
        let ran = std::fs::read_to_string(&log).unwrap();
        assert!(ran.contains("tests/test_area.py"), "{ran}");
        assert!(
            !ran.contains("test_ring.py"),
            "only affected tests run: {ran}"
        );
        let refs = git(&remote, &["branch", "--list", "feature"], &[]);
        assert!(String::from_utf8_lossy(&refs.stdout).trim().is_empty());

        // The agent hook (Claude Code / Codex) blocks `gh pr create` too.
        let mut cmd = Command::new("sh");
        cmd.arg(script())
            .current_dir(&repo)
            .env("PATH", &path)
            .env("FAKE_EXIT", "1")
            .env_remove("GIT_DIR")
            .env_remove("YONK_VERIFY_SKIP")
            .env_remove("YONK_VERIFY_ARGS");
        let out = output_with_stdin(cmd, &bash_event("gh pr create --fill"));
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        assert!(stderr(&out).contains("1 of"), "{}", stderr(&out));

        // Passing tests let the push through.
        let out = git(&repo, &push, &[("PATH", &path), ("FAKE_EXIT", "0")]);
        assert!(out.status.success(), "{}", stderr(&out));
        let refs = git(&remote, &["branch", "--list", "feature"], &[]);
        assert!(String::from_utf8_lossy(&refs.stdout).contains("feature"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
