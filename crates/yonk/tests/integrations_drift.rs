//! Keeps the ready-made agent integrations under `integrations/` in step with
//! the CLI: every agent-facing file must mention exactly the subcommands that
//! `yonk --help` lists, and no file may mention a command that does not exist.
//! The command tables in those files are generated from the CLI: after adding,
//! renaming or removing a command, run [`REGENERATE`] once.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Rewrites the generated command tables (between `<!-- yonk:commands:begin -->`
/// and `<!-- yonk:commands:end -->`) and `crates/yonk/assets/` from the CLI. The
/// unit test it runs, `init::tests::agent_docs`, fails when they are stale.
const REGENERATE: &str = "UPDATE_AGENT_DOCS=1 cargo test -p yonk --bin yonk agent_docs";

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// Instruction files that agents read on demand. Each must mention every command.
const AGENT_FILES: &[&str] = &[
    "integrations/grok-build/yonk.md",
    "llms.txt",
    "llms-full.txt",
];

/// Instruction files that the harness loads in every session: the ones
/// `yonk init` installs (Codex, Cursor, OpenCode) and the copy-paste
/// `AGENTS.md` and `GEMINI.md` snippets. They must fit the per-session cap
/// (yonk-8y2d; at most 1,200 bytes, yonk-dff.29.2), so instead of every
/// command they name the ones an agent reaches for ([`LEAN_COMMANDS`]), only
/// real ones, and point at `yonk capabilities --json` for the rest. The hooks
/// and CI do the routine work (merges, radar, heads-up, `yonk check`).
const COMPACT_AGENT_FILES: &[&str] = &[
    "integrations/codex/AGENTS.snippet.md",
    "integrations/cursor/rules/yonk.mdc",
    "integrations/opencode/yonk.md",
    "integrations/agents-md/AGENTS.snippet.md",
    "integrations/gemini-cli/GEMINI.snippet.md",
];

const LEAN_COMMANDS: &[&str] = &[
    "orient",
    "conflicts",
    "resolve",
    "show",
    "edit",
    "run",
    "capabilities",
];

/// Other files in the integration folders. They may mention a subset of the
/// commands, but only real ones.
const OTHER_FILES: &[&str] = &[
    "integrations/codex/README.md",
    "integrations/cursor/README.md",
    "integrations/hooks/README.md",
    "integrations/opencode/README.md",
    "integrations/gemini-cli/README.md",
    "integrations/grok-build/README.md",
    "integrations/claude-plugin/README.md",
    "integrations/README.md",
    "integrations/orchestrators/README.md",
    "integrations/orchestrators/OUTREACH.md",
    "integrations/vscode/README.md",
];

fn help_text() -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("--help")
        .output()
        .expect("run yonk --help");
    assert!(out.status.success(), "yonk --help failed");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Subcommands from `yonk --help` (the `Commands:` section), minus clap's `help`.
fn help_commands() -> BTreeSet<String> {
    parse_help(&help_text())
}

/// The one-line description `yonk --help` gives a command, for fix hints.
fn help_line(help: &str, cmd: &str) -> String {
    help.lines()
        .find(|l| l.starts_with("  ") && l.split_whitespace().next() == Some(cmd))
        .map(|l| l.trim_start().trim_start_matches(cmd).trim().to_string())
        .unwrap_or_default()
}

fn parse_help(help: &str) -> BTreeSet<String> {
    help.lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        // Subcommand rows are indented by two spaces; wrapped descriptions by more.
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(str::to_string)
        .collect()
}

/// Commands mentioned as `yonk <cmd>` inside inline code or fenced code blocks.
/// Prose ("yonk is a merge driver") is ignored; so are `yonk --flag` and
/// `cargo install yonk`.
fn mentioned_commands(text: &str) -> BTreeSet<String> {
    // Each code span (one inline span, or one line of a fence) is scanned on
    // its own, so `cargo install yonk` followed by `yonk setup` reads as two.
    let mut spans: Vec<&str> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if in_fence {
            spans.push(line);
        } else {
            // Odd-numbered pieces between backticks are inline code.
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

/// [`OTHER_FILES`] that exist: OUTREACH.md stays out of the public export
/// (swarm/export/exclude.txt).
fn other_files() -> Vec<&'static str> {
    OTHER_FILES
        .iter()
        .copied()
        .filter(|rel| {
            *rel != "integrations/orchestrators/OUTREACH.md" || repo_root().join(rel).exists()
        })
        .collect()
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Claude Code skill files under `integrations/claude-code/` and the plugin
/// in `integrations/claude-plugin/`.
fn claude_code_skills() -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p
                .file_name()
                .is_some_and(|n| n == "SKILL.md" || n == "reference.md")
            {
                out.push(p);
            }
        }
    }
    let root = repo_root();
    let mut found = Vec::new();
    walk(&root.join("integrations/claude-code"), &mut found);
    walk(&root.join("integrations/claude-plugin"), &mut found);
    found
        .iter()
        .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
        .collect()
}

#[test]
fn help_parser_finds_the_agent_commands() {
    let cmds = help_commands();
    for core in ["claim", "who", "setup", "merge"] {
        assert!(cmds.contains(core), "`{core}` missing from {cmds:?}");
    }
    assert!(!cmds.contains("help"));
}

#[test]
fn agent_files_mention_exactly_the_cli_commands() {
    let cli = help_commands();
    let mut files: Vec<String> = AGENT_FILES.iter().map(|s| s.to_string()).collect();
    let skills = claude_code_skills();
    assert!(
        skills.iter().any(|s| s.ends_with("skills/yonk/SKILL.md")),
        "Claude Code skill not found: {skills:?}"
    );
    files.extend(skills);
    let help = help_text();
    // Collect every file's drift and say exactly what to change, so an agent
    // whose branch added or renamed a command can fix all files in one go.
    let mut fixes = String::new();
    for rel in &files {
        let mentioned = mentioned_commands(&read(rel));
        let missing: Vec<_> = cli
            .difference(&mentioned)
            .filter(|_| !rel.ends_with("/SKILL.md"))
            .collect();
        let unknown: Vec<_> = mentioned.difference(&cli).collect();
        if missing.is_empty() && unknown.is_empty() {
            continue;
        }
        fixes.push_str(&format!("\n  {rel}:\n"));
        for c in missing {
            fixes.push_str(&format!(
                "    add a bullet: - `yonk {c}`: {}\n",
                help_line(&help, c)
            ));
        }
        for c in unknown {
            fixes.push_str(&format!(
                "    remove or rename `yonk {c}` (not a command in `yonk --help`)\n"
            ));
        }
    }
    assert!(
        fixes.is_empty(),
        "agent integration files drifted from `yonk --help`. Each full reference must name every \
         command as `yonk <cmd>` in inline code or a code block. Their command \
         tables are generated: first run\n  {REGENERATE}\nthen fix what is left \
         by hand:{fixes}"
    );
}

/// Agents should check a branch before it becomes a PR, and know the same
/// check runs in CI: every on-demand agent file names PR mode and the GitHub
/// Action, and the PR-mode flags they name are real `yonk check` flags. (The
/// always-loaded [`COMPACT_AGENT_FILES`] leave that to CI and the skill.)
#[test]
fn agent_files_mention_pr_mode_and_the_github_action() {
    let mut files: Vec<String> = AGENT_FILES.iter().map(|s| s.to_string()).collect();
    files.extend(claude_code_skills());
    files.push("README.md".to_string());
    for rel in &files {
        let text = read(rel);
        for needle in ["yonk check --base", "--head", "kaiserarg/yonk/action"] {
            assert!(text.contains(needle), "{rel} does not mention {needle:?}");
        }
    }
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["check", "--help"])
        .output()
        .expect("run yonk check --help");
    let help = String::from_utf8_lossy(&out.stdout);
    for flag in ["--base <BASE>", "--head <HEAD>"] {
        assert!(help.contains(flag), "`yonk check --help` lacks {flag}");
    }
    assert!(
        repo_root().join("action/action.yml").is_file(),
        "the docs point at action/action.yml, which is missing"
    );
}

#[test]
fn help_line_reads_the_command_description() {
    let help = "Commands:\n  setup  Install the merge driver\n  who    List claims\n";
    assert_eq!(help_line(help, "who"), "List claims");
    assert_eq!(help_line(help, "nope"), "");
}

#[test]
fn every_integration_doc_is_drift_checked() {
    // A new instruction file (another skill, another agent) must be added to
    // one of the checks above instead of silently escaping them.
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir)
            .expect("read integrations dir")
            .flatten()
        {
            let p = e.path();
            if p.is_dir() {
                // Installed npm packages of integrations/vscode are not ours.
                if p.file_name().is_some_and(|n| n == "node_modules") {
                    continue;
                }
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "md" || x == "mdc") {
                out.push(p);
            }
        }
    }
    let root = repo_root();
    let mut docs = Vec::new();
    walk(&root.join("integrations"), &mut docs);
    let skills = claude_code_skills();
    let checked: BTreeSet<&str> = AGENT_FILES
        .iter()
        .chain(COMPACT_AGENT_FILES)
        .chain(OTHER_FILES)
        .copied()
        .chain(skills.iter().map(String::as_str))
        .collect();
    for p in &docs {
        let rel = p.strip_prefix(&root).unwrap().display().to_string();
        assert!(
            checked.contains(rel.as_str()),
            "{rel} is not covered by the drift check; add it to AGENT_FILES, \
             COMPACT_AGENT_FILES or OTHER_FILES"
        );
    }
}

#[test]
fn compact_agent_files_name_the_core_commands_and_point_at_capabilities() {
    let cli = help_commands();
    for rel in COMPACT_AGENT_FILES {
        let text = read(rel);
        let mentioned = mentioned_commands(&text);
        let unknown: Vec<_> = mentioned.difference(&cli).collect();
        assert!(
            unknown.is_empty(),
            "{rel} mentions unknown commands {unknown:?}"
        );
        for c in LEAN_COMMANDS {
            assert!(cli.contains(*c), "`yonk {c}` is not a command any more");
            assert!(mentioned.contains(*c), "{rel} does not mention `yonk {c}`");
        }
        // Cursor's hook is provisional and OpenCode has none: their READMEs
        // say the instructions tell the agent to run the radar itself.
        if rel.contains("cursor") || rel.contains("opencode") {
            assert!(
                mentioned.contains("radar"),
                "{rel} does not mention `yonk radar`"
            );
        }
        assert!(
            text.contains("`yonk capabilities --json`"),
            "{rel} does not point at `yonk capabilities --json`"
        );
        assert!(
            !text.contains("<!-- yonk:commands:begin -->"),
            "{rel} is loaded every session: no command table (the skill has it)"
        );
    }
}

#[test]
fn other_integration_files_mention_only_real_commands() {
    let cli = help_commands();
    for rel in other_files() {
        let mentioned = mentioned_commands(&read(rel));
        let unknown: Vec<_> = mentioned.difference(&cli).collect();
        assert!(
            unknown.is_empty(),
            "{rel} mentions unknown commands {unknown:?}"
        );
        // Every README tells the user to run `yonk setup` and names claim/who.
        for c in ["setup", "claim", "who"] {
            assert!(mentioned.contains(c), "{rel} does not mention `yonk {c}`");
        }
    }
}

#[test]
fn install_page_covers_each_harness_and_is_linked_from_readme() {
    let page = read("integrations/README.md");
    for h in [
        "### Install in Claude Code",
        "### Install in Codex",
        "### Install in Cursor",
        "### Install in OpenCode",
    ] {
        assert!(
            page.contains(h),
            "integrations/README.md has no {h:?} section"
        );
    }
    let cmds = mentioned_commands(&page);
    for cmd in ["setup", "mcp", "who", "claim"] {
        assert!(
            cmds.contains(cmd),
            "integrations/README.md does not mention `yonk {cmd}`"
        );
    }
    assert!(
        page.contains("](../docs/mcp.md)"),
        "integrations/README.md does not link docs/mcp.md"
    );
    for file in [
        "claude-code/skills/yonk/SKILL.md",
        "codex/AGENTS.snippet.md",
        "cursor/rules/yonk.mdc",
        "cursor/mcp.json",
        "opencode/yonk.md",
        "opencode/opencode.json",
        "orchestrators/README.md",
        "claude-plugin/README.md",
    ] {
        assert!(
            page.contains(&format!("]({file})")),
            "integrations/README.md does not link {file}"
        );
        assert!(
            repo_root().join("integrations").join(file).is_file(),
            "integrations/{file} is linked but missing"
        );
    }
    assert!(
        read("README.md").contains("](integrations/README.md)"),
        "README.md does not link integrations/README.md"
    );
}

#[test]
fn cursor_rule_has_front_matter() {
    let text = read("integrations/cursor/rules/yonk.mdc");
    let mut parts = text.splitn(3, "---\n");
    assert_eq!(parts.next(), Some(""), "rule must start with ---");
    let front = parts.next().expect("front matter");
    assert!(front.contains("description:"));
    assert!(front.contains("alwaysApply: true"));
}

#[test]
fn opencode_config_loads_the_instructions_file() {
    let v: serde_json::Value =
        serde_json::from_str(&read("integrations/opencode/opencode.json")).expect("valid JSON");
    let instr = v["instructions"].as_array().expect("instructions array");
    assert!(instr
        .iter()
        .any(|i| i.as_str() == Some(".opencode/yonk.md")));
}

/// Starts the server the way a client config does (`command` + `args`, with
/// `yonk` swapped for the built binary), in `cwd` if given (a global client
/// config may start it outside any repository), lists its tools and calls
/// `who`. Returns the responses by request id: 2 is `tools/list`, 3 is `who`.
fn serve(
    cwd: Option<&Path>,
    command: &str,
    args: &[String],
) -> std::collections::BTreeMap<u64, serde_json::Value> {
    use std::io::Write;
    use std::process::Stdio;
    assert_eq!(command, "yonk", "config must start the yonk binary");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd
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
                    r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"who","arguments":{}}}"#,
                    "\n",
                )
                .as_bytes(),
            )
            .expect("write requests");
    } // Dropping stdin sends EOF, so the server exits.
    let out = child.wait_with_output().expect("wait for yonk mcp");
    assert!(out.status.success(), "yonk mcp failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).expect("JSON response"))
        .filter_map(|v| v["id"].as_u64().map(|id| (id, v)))
        .collect()
}

fn assert_serves_claim_and_who(rel: &str, command: &str, args: &[String]) {
    assert_serves_claim_and_who_in(rel, None, command, args);
}

/// The server lists `claim` and `who`, and a `who` call finds a repository.
fn assert_serves_claim_and_who_in(rel: &str, cwd: Option<&Path>, command: &str, args: &[String]) {
    let responses = serve(cwd, command, args);
    let tools: BTreeSet<String> = responses[&2]["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    for t in ["claim", "who"] {
        assert!(
            tools.contains(t),
            "{rel}: server lacks `{t}` tool: {tools:?}"
        );
    }
    let who = &responses[&3]["result"];
    assert_ne!(who["isError"], true, "{rel}: `who` failed: {who}");
}

fn strings(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .expect("array of strings")
        .iter()
        .map(|s| s.as_str().expect("string").to_string())
        .collect()
}

#[test]
fn cursor_mcp_config_starts_a_server_with_claim_and_who() {
    let rel = "integrations/cursor/mcp.json";
    let v: serde_json::Value = serde_json::from_str(&read(rel)).expect("valid JSON");
    let server = &v["mcpServers"]["yonk"];
    let command = server["command"].as_str().expect("command string");
    let args = strings(&server["args"]);
    assert_eq!(args, ["mcp"]);
    assert_serves_claim_and_who(rel, command, &args);
}

/// JSON code blocks of a markdown file, in order.
fn json_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        let t = line.trim_start();
        match &mut current {
            None if t.starts_with("```json") => current = Some(String::new()),
            Some(buf) if t.starts_with("```") => {
                blocks.push(std::mem::take(buf));
                current = None;
            }
            Some(buf) => {
                buf.push_str(line);
                buf.push('\n');
            }
            None => {}
        }
    }
    blocks
}

#[test]
fn cursor_readme_documents_a_global_config_with_repo() {
    let rel = "integrations/cursor/README.md";
    let text = read(rel);
    assert!(
        text.contains("~/.cursor/mcp.json"),
        "{rel}: no global config"
    );
    assert!(
        text.contains("`yonk mcp --repo"),
        "{rel} does not mention `yonk mcp --repo`"
    );
    // The documented global entry must start a working server even when the
    // client launches it outside any repository: point `--repo` at this
    // checkout and run it from the filesystem root.
    let global = json_blocks(&text)
        .into_iter()
        .find(|b| b.contains("--repo"))
        .unwrap_or_else(|| panic!("{rel}: no JSON example using --repo"));
    let v: serde_json::Value = serde_json::from_str(&global).expect("valid JSON");
    let server = &v["mcpServers"]["yonk"];
    let command = server["command"].as_str().expect("command string");
    let mut args = strings(&server["args"]);
    assert_eq!(args[..2], ["mcp", "--repo"]);
    assert_eq!(args.len(), 3, "--repo takes one path");
    let root = repo_root().canonicalize().expect("repo root");
    args[2] = root.display().to_string();
    let outside = Path::new("/");
    assert_serves_claim_and_who_in(rel, Some(outside), command, &args);
}

#[test]
fn opencode_config_starts_a_server_with_claim_and_who() {
    let rel = "integrations/opencode/opencode.json";
    let v: serde_json::Value = serde_json::from_str(&read(rel)).expect("valid JSON");
    let server = &v["mcp"]["yonk"];
    assert_eq!(server["type"], "local");
    assert_eq!(server["enabled"], true);
    // OpenCode takes the whole command line as one array.
    let cmd = strings(&server["command"]);
    let (command, args) = cmd.split_first().expect("non-empty command");
    assert_eq!(args, ["mcp"]);
    assert_serves_claim_and_who(rel, command, args);
}

#[test]
fn mcp_docs_point_at_the_ready_made_configs() {
    let docs = read("docs/mcp.md");
    for rel in [
        "integrations/cursor/mcp.json",
        "integrations/opencode/opencode.json",
    ] {
        assert!(docs.contains(rel), "docs/mcp.md does not mention {rel}");
    }
    for rel in other_files() {
        if rel.contains("cursor") || rel.contains("opencode") {
            let mentioned = mentioned_commands(&read(rel));
            assert!(
                mentioned.contains("mcp"),
                "{rel} does not mention `yonk mcp`"
            );
        }
    }
}

#[test]
fn mention_scanner_table() {
    let cases: &[(&str, &[&str])] = &[
        ("prose: yonk is a merge driver", &[]),
        ("run `yonk setup` then `yonk who --json`", &["setup", "who"]),
        ("`cargo install yonk` and `yonk --help`", &[]),
        ("`cargo install yonk`, `yonk setup`", &["setup"]),
        ("```bash\nyonk claim a.ts::f\n```\nyonk prose", &["claim"]),
        ("| `yonk stats` | totals |", &["stats"]),
        ("`yonk claim`, then `yonk merge`.", &["claim", "merge"]),
    ];
    for (text, want) in cases {
        let got = mentioned_commands(text);
        let want: BTreeSet<String> = want.iter().map(|s| s.to_string()).collect();
        assert_eq!(got, want, "for {text:?}");
    }
}

#[test]
fn help_parser_table() {
    let help = "Usage: yonk <COMMAND>\n\nCommands:\n  setup  Register\n  merge  Long text\n         wrapped\n  help   Print\n\nOptions:\n  -h, --help  Print help\n";
    let got: Vec<_> = parse_help(help).into_iter().collect();
    assert_eq!(got, ["merge", "setup"]);
}

#[test]
fn regenerate_command_is_the_one_documented() {
    for rel in ["crates/yonk/src/init.rs", "CLAUDE.md"] {
        // CLAUDE.md stays out of the public export (swarm/export/exclude.txt).
        if !repo_root().join(rel).exists() && rel == "CLAUDE.md" {
            continue;
        }
        assert!(
            read(rel).contains(REGENERATE),
            "{rel} does not give the regenerate command `{REGENERATE}`"
        );
    }
}
