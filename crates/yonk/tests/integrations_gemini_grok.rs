//! The Gemini CLI and Grok Build kits under `integrations/`: their configs
//! parse, start `yonk mcp` with the `claim` and `who` tools, register the
//! pre-edit hook in each harness's documented shape, and their docs name only
//! real subcommands. (`integrations_drift.rs` also covers the docs.)

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

fn json(rel: &str) -> serde_json::Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("{rel}: invalid JSON: {e}"))
}

// --- A strict TOML subset ---------------------------------------------------

/// A TOML value in the subset our config uses.
#[derive(Debug, PartialEq)]
enum Toml {
    Str(String),
    Arr(Vec<String>),
}

/// Parses `[table.path]` headers and `key = "string"` / `key = ["a", "b"]`
/// pairs, with `#` comments and blank lines. Anything else is an error, so the
/// shipped file stays within what this parser (and any TOML reader) agrees on.
/// Returns `table.path.key -> value`.
fn parse_toml(text: &str) -> Result<BTreeMap<String, Toml>, String> {
    let mut out = BTreeMap::new();
    let mut table = String::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let err = |m: &str| format!("line {}: {m}: {raw:?}", i + 1);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest
                .strip_suffix(']')
                .ok_or_else(|| err("bad table header"))?;
            if name.is_empty() || !name.split('.').all(is_bare_key) {
                return Err(err("bad table name"));
            }
            table = name.to_string();
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| err("expected key = value"))?;
        let key = key.trim();
        if !is_bare_key(key) {
            return Err(err("bad key"));
        }
        let value = parse_value(value.trim()).ok_or_else(|| err("unsupported value"))?;
        let full = if table.is_empty() {
            key.to_string()
        } else {
            format!("{table}.{key}")
        };
        if out.insert(full, value).is_some() {
            return Err(err("duplicate key"));
        }
    }
    Ok(out)
}

fn is_bare_key(k: &str) -> bool {
    !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn parse_value(v: &str) -> Option<Toml> {
    if let Some(inner) = v.strip_prefix('[') {
        let inner = inner.strip_suffix(']')?.trim();
        if inner.is_empty() {
            return Some(Toml::Arr(Vec::new()));
        }
        inner
            .split(',')
            .map(|s| parse_str(s.trim()))
            .collect::<Option<Vec<_>>>()
            .map(Toml::Arr)
    } else {
        parse_str(v).map(Toml::Str)
    }
}

/// A basic string without escapes, commas or inner quotes.
fn parse_str(s: &str) -> Option<String> {
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains(['"', '\\', ','])).then(|| inner.to_string())
}

#[test]
fn toml_subset_parser_table() {
    let ok = parse_toml("# c\n[a.b]\ncommand = \"yonk\"\nargs = [\"mcp\", \"x\"]\n\n[c]\nk = []\n")
        .unwrap();
    assert_eq!(ok["a.b.command"], Toml::Str("yonk".into()));
    assert_eq!(ok["a.b.args"], Toml::Arr(vec!["mcp".into(), "x".into()]));
    assert_eq!(ok["c.k"], Toml::Arr(vec![]));
    for bad in [
        "[a\nk = \"v\"",
        "k = v",
        "k = 1",
        "k \"v\"",
        "[a]\nk = \"v\"\nk = \"w\"",
        "k = [\"a\" \"b\"]",
        "bad key = \"v\"",
    ] {
        assert!(parse_toml(bad).is_err(), "accepted {bad:?}");
    }
}

// --- MCP server -------------------------------------------------------------

/// Starts the server the way a client config does (`command` + `args`, with
/// `yonk` swapped for the built binary) and returns the tool names it lists.
fn served_tools(command: &str, args: &[String]) -> BTreeSet<String> {
    assert_eq!(command, "yonk", "config must start the yonk binary");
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
    } // Dropping stdin sends EOF, so the server exits.
    let out = child.wait_with_output().expect("wait for yonk mcp");
    assert!(out.status.success(), "yonk mcp failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let list: serde_json::Value = stdout
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).expect("JSON response"))
        .find(|v| v["id"] == 2)
        .expect("tools/list response");
    list["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect()
}

fn assert_runs_yonk_mcp(rel: &str, command: &str, args: &[String]) {
    assert_eq!(args, ["mcp"], "{rel}: server must run `yonk mcp`");
    let tools = served_tools(command, args);
    for t in ["claim", "who"] {
        assert!(tools.contains(t), "{rel}: server lacks `{t}`: {tools:?}");
    }
}

fn strings(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .expect("array of strings")
        .iter()
        .map(|s| s.as_str().expect("string").to_string())
        .collect()
}

/// The single command hook registered for `event` in a Claude-style hooks
/// object (`hooks.<event>[].hooks[]`, shared by Gemini CLI and Grok Build):
/// its matcher alternatives and the hook entry.
fn only_hook(
    rel: &str,
    v: &serde_json::Value,
    event: &str,
) -> (BTreeSet<String>, serde_json::Value) {
    let groups = v["hooks"][event]
        .as_array()
        .unwrap_or_else(|| panic!("{rel}: no hooks.{event} array"));
    assert_eq!(groups.len(), 1, "{rel}: one {event} group");
    let matcher: BTreeSet<String> = groups[0]["matcher"]
        .as_str()
        .unwrap_or_else(|| panic!("{rel}: matcher string"))
        .split('|')
        .map(str::to_string)
        .collect();
    let hooks = groups[0]["hooks"].as_array().expect("hooks array");
    assert_eq!(hooks.len(), 1, "{rel}: one hook");
    assert_eq!(hooks[0]["type"], "command", "{rel}: command hook");
    (matcher, hooks[0].clone())
}

#[test]
fn gemini_and_grok_configs_parse() {
    // Gemini CLI: `mcpServers` in .gemini/settings.json, like Cursor's.
    let rel = "integrations/gemini-cli/settings.json";
    let v = json(rel);
    let server = &v["mcpServers"]["yonk"];
    let command = server["command"].as_str().expect("command string");
    assert_runs_yonk_mcp(rel, command, &strings(&server["args"]));

    // Grok Build: `[mcp_servers.<name>]` in .grok/config.toml.
    let rel = "integrations/grok-build/config.toml";
    let t = parse_toml(&read(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
    let keys: BTreeSet<&str> = t.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        BTreeSet::from(["mcp_servers.yonk.args", "mcp_servers.yonk.command"]),
        "{rel}: only the yonk server"
    );
    let Toml::Str(command) = &t["mcp_servers.yonk.command"] else {
        panic!("{rel}: command must be a string");
    };
    let Toml::Arr(args) = &t["mcp_servers.yonk.args"] else {
        panic!("{rel}: args must be an array");
    };
    assert_runs_yonk_mcp(rel, command, args);

    // Gemini CLI hook: `BeforeTool` on its file-writing tools; timeout in ms.
    let rel = "integrations/gemini-cli/hooks/settings.json";
    let (matcher, hook) = only_hook(rel, &json(rel), "BeforeTool");
    assert_eq!(
        matcher,
        BTreeSet::from(["write_file".into(), "replace".into()])
    );
    let cmd = hook["command"].as_str().expect("command");
    assert!(
        cmd.contains("$GEMINI_PROJECT_DIR/.gemini/hooks/yonk-radar.py"),
        "{cmd}"
    );
    let timeout = hook["timeout"].as_u64().expect("timeout");
    assert!(
        (5_000..=60_000).contains(&timeout),
        "{rel}: timeout {timeout} ms"
    );

    // Grok Build hook: `PreToolUse` on the edit tools of every Grok tool set
    // (grok-build, hashline, OpenCode-style, Codex-style); timeout in seconds.
    let rel = "integrations/grok-build/hooks/yonk.json";
    let (matcher, hook) = only_hook(rel, &json(rel), "PreToolUse");
    for t in [
        "search_replace",
        "hashline_edit",
        "write",
        "edit",
        "apply_patch",
    ] {
        assert!(matcher.contains(t), "{rel}: matcher lacks {t}");
    }
    let cmd = hook["command"].as_str().expect("command");
    assert!(cmd.contains(".grok/hooks/yonk-radar.py"), "{cmd}");
    let timeout = hook["timeout"].as_u64().expect("timeout");
    assert!((5..=60).contains(&timeout), "{rel}: timeout {timeout} s");
}

/// Installing a hook snippet now must never block an ordinary edit: the radar
/// script fails open on these payloads (outside a repository, and for tool
/// names it does not know).
#[test]
fn gemini_and_grok_hook_payloads_never_block_a_plain_edit() {
    let script = repo_root().join("integrations/claude-code/hooks/yonk-radar.py");
    let dir = std::env::temp_dir().join(format!("yonk-gemini-grok-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.ts");
    let file = file.to_str().unwrap();
    let cwd = dir.to_str().unwrap();
    let payloads = [
        serde_json::json!({"hook_event_name": "BeforeTool", "tool_name": "write_file",
            "tool_input": {"file_path": file, "content": "x"}, "cwd": cwd}),
        serde_json::json!({"hook_event_name": "BeforeTool", "tool_name": "replace",
            "tool_input": {"file_path": file, "old_string": "a", "new_string": "b"}, "cwd": cwd}),
        serde_json::json!({"hookEventName": "PreToolUse", "toolName": "Edit",
            "toolInput": {"file_path": file}, "cwd": cwd, "workspaceRoot": cwd}),
    ];
    for p in payloads {
        let mut child = Command::new("python3")
            .arg(&script)
            .current_dir(&dir)
            .env("YONK_BIN", env!("CARGO_BIN_EXE_yonk"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("python3 is installed");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(p.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "blocked {p}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// --- Docs -------------------------------------------------------------------

const SNIPPETS: &[&str] = &[
    "integrations/gemini-cli/GEMINI.snippet.md",
    "integrations/grok-build/yonk.md",
];
const READMES: &[&str] = &[
    "integrations/gemini-cli/README.md",
    "integrations/grok-build/README.md",
];

/// Subcommands from `yonk --help` (the `Commands:` section), minus `help`.
fn help_commands() -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("--help")
        .output()
        .expect("run yonk --help");
    assert!(out.status.success(), "yonk --help failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(str::to_string)
        .collect()
}

/// `yonk <cmd>` inside inline code or fenced code blocks (prose ignored).
fn mentioned_commands(text: &str) -> BTreeSet<String> {
    let mut spans: Vec<&str> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if in_fence {
            spans.push(line);
        } else {
            spans.extend(line.split('`').skip(1).step_by(2));
        }
    }
    let mut found = BTreeSet::new();
    for span in spans {
        let words: Vec<&str> = span.split_whitespace().collect();
        for w in words.windows(2) {
            if w[0] == "yonk" && w[1].starts_with(|ch: char| ch.is_ascii_lowercase()) {
                let cmd = w[1].trim_end_matches(|ch: char| !ch.is_ascii_alphanumeric());
                found.insert(cmd.to_string());
            }
        }
    }
    found
}

#[test]
fn gemini_and_grok_snippets_name_real_commands() {
    let cli = help_commands();
    // The GEMINI.md snippet is always loaded, so it is lean (checked with the
    // other lean files in integrations_drift.rs); Grok's rules and the READMEs
    // name the core commands.
    for rel in SNIPPETS[1..].iter().chain(READMES) {
        let mentioned = mentioned_commands(&read(rel));
        let unknown: Vec<_> = mentioned.difference(&cli).collect();
        assert!(
            unknown.is_empty(),
            "{rel} names unknown commands {unknown:?}"
        );
        for c in ["setup", "claim", "who", "radar", "mcp"] {
            assert!(mentioned.contains(c), "{rel} does not mention `yonk {c}`");
        }
    }
    // Grok's rules teach every command, like the skill.
    for rel in &SNIPPETS[1..] {
        let mentioned = mentioned_commands(&read(rel));
        let missing: Vec<_> = cli.difference(&mentioned).collect();
        assert!(missing.is_empty(), "{rel} misses commands {missing:?}");
    }
    // The GEMINI.md snippet is a replaceable block.
    let gem = read(SNIPPETS[0]);
    assert!(gem.starts_with("<!-- yonk: begin"));
    assert!(gem.trim_end().ends_with("<!-- yonk: end -->"));
    // Grok rules are plain Markdown: no front matter.
    assert!(!read(SNIPPETS[1]).starts_with("---"));
}

#[test]
fn mention_scanner_table() {
    let cases: &[(&str, &[&str])] = &[
        ("prose: yonk is a merge driver", &[]),
        ("run `yonk setup` then `yonk who --json`", &["setup", "who"]),
        ("`cargo install yonk`, `yonk setup`", &["setup"]),
        ("```bash\nyonk claim a.ts::f\n```\nyonk prose", &["claim"]),
        ("`\"args\": [\"mcp\"]` and `yonk mcp`", &["mcp"]),
    ];
    for (text, want) in cases {
        let want: BTreeSet<String> = want.iter().map(|s| s.to_string()).collect();
        assert_eq!(mentioned_commands(text), want, "for {text:?}");
    }
}
