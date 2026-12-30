//! Checks the agent-directory listing files: the Claude Code plugin in
//! `integrations/claude-plugin/` and the marketplace that lists it, the MCP
//! registry entry `server.json`, and `llms.txt` / `llms-full.txt`. (Which
//! commands they mention is checked by `integrations_drift.rs`; which flags,
//! by `integrations_docs.rs`.)
//!
//! `claude plugin validate --strict integrations/claude-plugin` and validation
//! of `server.json` against the registry's JSON schema are run by hand (no
//! network or Claude Code in CI); these tests pin the rules those validators
//! enforce so a later edit cannot quietly break them.

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const PLUGIN: &str = "integrations/claude-plugin";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

fn json(rel: &str) -> Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("{rel} is not valid JSON: {e}"))
}

/// Kebab-case, as Claude Code requires for plugin and skill names.
fn is_kebab(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[test]
fn plugin_manifest_is_complete() {
    let m = json(&format!("{PLUGIN}/.claude-plugin/plugin.json"));
    let name = m["name"].as_str().expect("name");
    assert!(is_kebab(name), "plugin name {name:?} is not kebab-case");
    assert_eq!(name, "yonk");
    assert_eq!(
        m["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "plugin.json version must match the workspace version"
    );
    for key in ["description", "homepage", "repository", "license"] {
        assert!(
            m[key].as_str().is_some_and(|s| !s.is_empty()),
            "plugin.json lacks {key}"
        );
    }
    assert!(m["author"]["name"].as_str().is_some());
    // The plugin reaches no network hosts; the directory asks plugins to say so.
    assert_eq!(m["network"]["hosts"], serde_json::json!([]));
    // The directory refuses a submission without a README.
    assert!(repo_root().join(PLUGIN).join("README.md").is_file());
}

/// The keys of a JSON object, for "no field Claude Code does not know".
fn assert_only_keys(value: &Value, known: &[&str], what: &str) {
    for key in value.as_object().expect(what).keys() {
        assert!(
            known.contains(&key.as_str()),
            "{what} has unknown field {key:?}"
        );
    }
}

#[test]
fn marketplace_lists_the_plugin() {
    let m = json(".claude-plugin/marketplace.json");
    assert_only_keys(
        &m,
        &["name", "owner", "description", "plugins"],
        "marketplace",
    );
    // Users have it in their settings by this name: it never changes.
    assert_eq!(m["name"], "yonk-dev");
    assert_only_keys(&m["owner"], &["name", "email"], "owner");
    assert!(m["owner"]["name"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(m["description"].as_str().is_some_and(|s| !s.is_empty()));

    let plugins = m["plugins"].as_array().expect("plugins");
    assert_eq!(plugins.len(), 1);
    let entry = &plugins[0];
    // No `version` here: plugin.json's is the one that counts.
    assert_only_keys(entry, &["name", "source", "description"], "plugin entry");
    let source = entry["source"].as_str().expect("source");
    assert_eq!(source, "./integrations/claude-plugin");
    assert!(repo_root().join(source).is_dir());
    let manifest = json(&format!("{source}/.claude-plugin/plugin.json"));
    assert_eq!(entry["name"], manifest["name"]);

    let readme = read(&format!("{PLUGIN}/README.md"));
    let by_name = format!(
        "{}@{}",
        manifest["name"].as_str().expect("name"),
        m["name"].as_str().expect("name")
    );
    assert!(
        readme.contains(&format!("claude plugin install {by_name}")),
        "the plugin README must install {by_name}"
    );
}

#[test]
fn plugin_skill_is_the_claude_code_skill() {
    let skill = read(&format!("{PLUGIN}/skills/yonk/SKILL.md"));
    assert_eq!(
        skill,
        read("integrations/claude-code/skills/yonk/SKILL.md"),
        "copy integrations/claude-code/skills/yonk/SKILL.md into the plugin"
    );
    let front = skill
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .map(|(f, _)| f)
        .expect("SKILL.md front matter");
    assert!(front.lines().any(|l| l == "name: yonk"));
    assert!(front.lines().any(|l| l.starts_with("description: ")));
}

/// Starts `yonk` with `args` and returns the tool names `tools/list` reports.
fn served_tools(args: &[String]) -> Vec<String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start yonk mcp");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        stdin
            .write_all(
                concat!(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
                    "\n",
                    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                    "\n",
                    r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
                    "\n",
                )
                .as_bytes(),
            )
            .expect("write requests");
    }
    let out = child.wait_with_output().expect("wait for yonk mcp");
    assert!(out.status.success(), "yonk mcp failed");
    let list = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("JSON response"))
        .find(|v| v["id"] == 2)
        .expect("tools/list response");
    list["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("array of strings")
        .iter()
        .map(|s| s.as_str().expect("string").to_string())
        .collect()
}

#[test]
fn plugin_mcp_config_starts_a_server_with_claim_and_who() {
    let v = json(&format!("{PLUGIN}/.mcp.json"));
    let servers = v["mcpServers"].as_object().expect("mcpServers");
    assert_eq!(servers.len(), 1, "only the yonk server");
    let server = &v["mcpServers"]["yonk"];
    assert_eq!(server["command"], "yonk");
    let args = strings(&server["args"]);
    assert_eq!(args, ["mcp"]);
    let tools = served_tools(&args);
    for t in ["claim", "who"] {
        assert!(tools.iter().any(|x| x == t), "no `{t}` tool in {tools:?}");
    }
}

/// Every hook command in hooks.json, as (event, command).
fn hook_commands() -> Vec<(String, String)> {
    let v = json(&format!("{PLUGIN}/hooks/hooks.json"));
    let mut out = Vec::new();
    for (event, groups) in v["hooks"].as_object().expect("hooks object") {
        for group in groups.as_array().expect("hook groups") {
            for h in group["hooks"].as_array().expect("hooks array") {
                assert_eq!(h["type"], "command", "{event}: only command hooks");
                assert!(
                    h["timeout"].as_u64().is_some_and(|t| t <= 30),
                    "{event}: radar hook needs a short timeout"
                );
                let cmd = h["command"].as_str().expect("command").to_string();
                out.push((event.clone(), cmd));
            }
        }
    }
    out
}

#[test]
fn radar_hook_runs_the_bundled_script_on_valid_events() {
    let hooks = hook_commands();
    let mut events: Vec<&str> = hooks.iter().map(|(e, _)| e.as_str()).collect();
    events.sort_unstable();
    assert_eq!(events, ["PreToolUse", "SessionStart", "UserPromptSubmit"]);
    for (event, cmd) in &hooks {
        // The per-edit radar (`yonk who --from-hook`) runs before edits.
        let script = if event == "PreToolUse" {
            "who"
        } else {
            "radar"
        };
        assert_eq!(
            cmd,
            &format!(r#"sh "${{CLAUDE_PLUGIN_ROOT}}/hooks/{script}.sh""#),
            "{event}: hook must run the bundled {script} script"
        );
    }
    for script in ["radar.sh", "who.sh"] {
        assert!(repo_root()
            .join(PLUGIN)
            .join("hooks")
            .join(script)
            .is_file());
    }
    let v = json(&format!("{PLUGIN}/hooks/hooks.json"));
    assert_eq!(
        v["hooks"]["PreToolUse"][0]["matcher"],
        "Edit|MultiEdit|Write|NotebookEdit"
    );
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .status()
        .expect("run git")
        .success();
    assert!(ok, "git {args:?} failed");
}

/// Runs radar.sh in `dir` with `path` as PATH; returns (exit ok, stdout).
fn run_radar(dir: &Path, path: &str) -> (bool, String) {
    let script = repo_root().join(PLUGIN).join("hooks/radar.sh");
    let out = Command::new("/bin/sh")
        .arg(&script)
        .current_dir(dir)
        .env("PATH", path)
        .env_remove("YONK_AGENT_ID")
        .env_remove("YONK_AGENT")
        // Never find a git repository above the temp dir.
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .output()
        .expect("run radar.sh");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// Copies the yonk binary that cargo built to `to`, to run it from there.
///
/// Not `std::fs::copy` on Unix: that holds a writable fd on `to` in this
/// multi-threaded test process, and a child that another test forks
/// meanwhile inherits it until its own exec, so running `to` can fail with
/// ETXTBSY ("Text file busy"). `cp` writes from its own short-lived process.
/// Same fix as `copy_exe` in packaging_aur.rs.
fn copy_exe(to: &Path) {
    if cfg!(unix) {
        let out = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_yonk"))
            .arg(to)
            .output()
            .expect("run cp");
        assert!(
            out.status.success(),
            "cp yonk {}: {}",
            to.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    } else {
        std::fs::copy(env!("CARGO_BIN_EXE_yonk"), to).expect("copy yonk");
    }
}

/// A PATH holding the built `yonk` first, then the system PATH (for git, sh).
fn path_with_yonk(bin_dir: &Path) -> String {
    let link = bin_dir.join(if cfg!(windows) { "yonk.exe" } else { "yonk" });
    copy_exe(&link);
    let sys = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin_dir.to_path_buf()];
    paths.extend(std::env::split_paths(&sys));
    std::env::join_paths(paths)
        .expect("join PATH")
        .to_string_lossy()
        .into_owned()
}

#[test]
#[cfg(unix)]
fn radar_script_is_silent_without_claims_and_lists_live_claims() {
    let tmp = std::env::temp_dir().join(format!("yonk-listings-radar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("mkdir tmp");
    let bin = tmp.join("bin");
    let repo = tmp.join("repo");
    let outside = tmp.join("outside");
    for d in [&bin, &repo, &outside] {
        std::fs::create_dir(d).expect("mkdir");
    }
    git(&repo, &["init", "-q"]);
    let path = path_with_yonk(&bin);

    // Table: (case, dir, PATH) -> silent success.
    let silent: &[(&str, &Path, &str)] = &[
        ("yonk not installed", &repo, "/nonexistent"),
        ("no live claims", &repo, &path),
        ("not a git repository", &outside, &path),
    ];
    for (case, dir, p) in silent {
        let (ok, out) = run_radar(dir, p);
        assert!(ok, "{case}: radar.sh must exit 0");
        assert_eq!(out, "", "{case}: radar.sh must print nothing");
    }

    let claimed = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["claim", "--agent", "other-agent", "src/api.ts::handleLogin"])
        .current_dir(&repo)
        .output()
        .expect("yonk claim");
    assert!(claimed.status.success(), "yonk claim failed");
    let (ok, out) = run_radar(&repo, &path);
    assert!(ok);
    assert!(out.starts_with("Yonk radar:"), "{out}");
    assert!(out.contains("src/api.ts::handleLogin"), "{out}");
    assert!(out.contains("other-agent"), "{out}");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Runs who.sh in `dir` with `path` as PATH and `payload` on stdin;
/// returns (exit ok, stdout).
fn run_who_hook(dir: &Path, path: &str, payload: &str) -> (bool, String) {
    let script = repo_root().join(PLUGIN).join("hooks/who.sh");
    let mut child = Command::new("/bin/sh")
        .arg(&script)
        .current_dir(dir)
        .env("PATH", path)
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run who.sh");
    let _ = child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.as_bytes());
    let out = child.wait_with_output().expect("who.sh exits");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
#[cfg(unix)]
fn who_hook_script_passes_the_payload_to_yonk_who() {
    let tmp = std::env::temp_dir().join(format!("yonk-listings-who-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    let repo = tmp.join("repo");
    for d in [&bin, &repo] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    git(&repo, &["init", "-q"]);
    let path = path_with_yonk(&bin);
    let payload = serde_json::json!({
        "cwd": repo,
        "hook_event_name": "PreToolUse",
        "tool_name": "Edit",
        "tool_input": { "file_path": "src/api.ts" }
    })
    .to_string();

    assert_eq!(
        run_who_hook(&repo, "/nonexistent", &payload),
        (true, String::new()),
        "yonk not installed"
    );
    assert_eq!(
        run_who_hook(&repo, &path, &payload),
        (true, String::new()),
        "no claims"
    );
    let claimed = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["claim", "--agent", "other-agent", "src/api.ts::handleLogin"])
        .current_dir(&repo)
        .output()
        .expect("yonk claim");
    assert!(claimed.status.success(), "yonk claim failed");
    let (ok, out) = run_who_hook(&repo, &path, &payload);
    assert!(ok);
    let v: Value = serde_json::from_str(&out).expect("hook JSON");
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext");
    assert!(
        ctx.contains("src/api.ts::handleLogin  other-agent"),
        "{ctx}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn server_json_meets_the_registry_schema_rules() {
    let s = json("server.json");
    assert!(s["$schema"].as_str().is_some_and(|u| u
        .starts_with("https://static.modelcontextprotocol.io/schemas/")
        && u.ends_with("/server.schema.json")));
    // name: ^[a-zA-Z0-9.-]+/[a-zA-Z0-9._-]+$, and the io.github namespace
    // must be the repository owner's for GitHub login to publish it.
    let name = s["name"].as_str().expect("name");
    let (ns, server) = name.split_once('/').expect("one slash in name");
    assert!(
        !ns.is_empty()
            && ns
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
    );
    assert!(
        !server.is_empty()
            && server
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    );
    assert_eq!(name, "io.github.kaiserarg/yonk");
    assert_eq!(s["repository"]["url"], "https://github.com/kaiserarg/yonk");
    assert_eq!(s["repository"]["source"], "github");
    let desc = s["description"].as_str().expect("description");
    assert!(
        (1..=100).contains(&desc.chars().count()),
        "description must be 1 to 100 characters, is {}",
        desc.chars().count()
    );
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(s["version"], version, "server.json version != workspace");

    let packages = s["packages"].as_array().expect("packages");
    assert_eq!(packages.len(), 1);
    let p = &packages[0];
    assert_eq!(p["registryType"], "npm");
    assert_eq!(p["registryBaseUrl"], "https://registry.npmjs.org");
    // The npm package the registry points at is the one this repo publishes.
    let npm = json("npm/yonk-cli/package.json");
    assert_eq!(p["identifier"], npm["name"]);
    // The registry proves the npm package belongs to this server by reading
    // `mcpName` from the published package.json; it must equal the name.
    assert_eq!(
        npm["mcpName"], s["name"],
        "npm/yonk-cli/package.json mcpName must be the server.json name"
    );
    assert_eq!(p["version"], version, "package version != workspace");
    assert_eq!(p["transport"]["type"], "stdio");
    assert_eq!(p["runtimeHint"], "npx");
    // `npx yonk-cli mcp`: the positional argument starts the MCP server.
    let args = p["packageArguments"].as_array().expect("packageArguments");
    assert_eq!(args.len(), 1);
    assert_eq!(args[0]["type"], "positional");
    assert_eq!(args[0]["value"], "mcp");
    // claim, who, the lean views yonk_outline, yonk_show, yonk_blame,
    // yonk_edit, drift radar's similar, refactor, and the agent loop's radar,
    // conflicts and resolve, and headsup (yonk_version is callable but
    // unlisted).
    assert_eq!(served_tools(&["mcp".to_string()]).len(), 12);
}

#[test]
fn llms_txt_follows_the_llms_txt_format() {
    for rel in ["llms.txt", "llms-full.txt"] {
        let text = read(rel);
        let mut lines = text.lines();
        assert!(
            lines.next().is_some_and(|l| l.starts_with("# Yonk")),
            "{rel}: first line must be the `# Yonk` title"
        );
        assert!(
            text.lines().any(|l| l.starts_with("> ")),
            "{rel}: needs a `>` summary line"
        );
        for needle in [
            "cargo install yonk",
            "yonk-cli",
            "https://github.com/kaiserarg/yonk",
        ] {
            assert!(text.contains(needle), "{rel} does not mention {needle}");
        }
    }
    // llms.txt links to the full guide; both name the registry entry or plugin.
    assert!(read("llms.txt").contains("llms-full.txt"));
    assert!(read("llms-full.txt").contains("io.github.kaiserarg/yonk"));
}
