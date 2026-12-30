//! Per-session cost: what Yonk adds to every agent session, per harness
//! (bead yonk-dff.29.1, part of the footprint epic yonk-dff.29).
//!
//! For each harness `yonk init --agent --harness <h>` knows, the bench runs
//! that command in a scratch git repo and reads its receipt. What the harness
//! loads at the start of every session counts as **always loaded**:
//!
//! - a skill's frontmatter (name and description; the harness lists it so the
//!   model knows when to trigger the skill);
//! - an instruction file (`AGENTS.md`, `CLAUDE.md`, a rules file, an
//!   OpenCode instructions file): the whole of Yonk's text, unless its
//!   frontmatter says `alwaysApply: false`, in which case only the frontmatter;
//! - the MCP server's `tools/list` result (and the `initialize` result's
//!   `instructions`, if it ever has one), when `yonk init` registers the
//!   server or its receipt tells the user the command that does
//!   (Codex keeps MCP servers in a user-global file `yonk init` never writes).
//!
//! A skill's body is counted separately, as **on trigger**: the harness loads
//! it only when the skill fires. Hooks are not counted: they cost nothing
//! until they fire, and then only their output, which depends on the edit.
//!
//! Bytes are the files' bytes as installed and the compact JSON of the MCP
//! results; tokens are `ceil(bytes / 4)`, the bench's method. CI keeps every
//! harness's always-loaded bytes under [`CAP_BYTES`] (`tests/footprint.rs`).

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::tokens::Interrupted;

/// The cap, in bytes, on what any harness loads every session.
pub const CAP_BYTES: usize = 4000;

/// The harnesses `yonk init --agent` knows, in its order.
pub const HARNESSES: [&str; 6] = [
    "claude-code",
    "codex",
    "cursor",
    "opencode",
    "grok-build",
    "gemini-cli",
];

/// One piece of loaded text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// What it is (`skill frontmatter`, `instructions`, `MCP tools/list`, ...).
    pub what: String,
    /// Where it comes from: a repo-relative path, or the MCP method.
    pub source: String,
    pub bytes: usize,
}

/// One harness's per-session cost.
#[derive(Debug, Clone, Default)]
pub struct Footprint {
    pub harness: String,
    /// Loaded at the start of every session.
    pub always: Vec<Part>,
    /// Loaded when a skill triggers.
    pub on_trigger: Vec<Part>,
}

fn total(parts: &[Part]) -> usize {
    parts.iter().map(|p| p.bytes).sum()
}

fn tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

/// Removes a scratch directory on drop.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::AtomicU64;
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "yonk-bench-footprint-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        return Err(Interrupted.into());
    }
    Ok(())
}

/// Runs `program args` in `dir` with `stdin`; returns (exit code, stdout, stderr).
fn exec(
    dir: &Path,
    program: &Path,
    args: &[&str],
    stdin: &str,
    path: Option<&OsStr>,
    cancel: &AtomicBool,
) -> Result<(i32, String, String)> {
    check_cancel(cancel)?;
    let mut command = Command::new(program);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = command
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("NO_COLOR", "1")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("running {}", program.display()))?;
    if let Some(mut s) = child.stdin.take() {
        let _ = s.write_all(stdin.as_bytes());
    }
    let out = child.wait_with_output()?;
    check_cancel(cancel)?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// `PATH` with a `yonk` in `dir` first. `yonk init` refuses to run without one
/// on `PATH`, and what it writes into a scratch repo never has to merge there.
fn path_with_yonk(yonk: &Path, dir: &Path) -> Result<OsString> {
    std::fs::create_dir_all(dir)?;
    let link = dir.join(format!("yonk{}", std::env::consts::EXE_SUFFIX));
    let yonk = std::path::absolute(yonk)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&yonk, &link)?;
    #[cfg(not(unix))]
    std::fs::copy(&yonk, &link).map(drop)?;
    let system = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&system));
    Ok(std::env::join_paths(dirs)?)
}

/// Every harness, each set up alone in its own scratch repo.
pub fn measure(yonk: &Path, cancel: &AtomicBool) -> Result<Vec<Footprint>> {
    let base = Scratch(scratch_dir("init"));
    let mcp_dir = base.0.join("mcp");
    std::fs::create_dir_all(&mcp_dir)?;
    git_init(&mcp_dir, cancel)?;
    let mcp = mcp_parts(yonk, &mcp_dir, cancel).context("measuring `yonk mcp`")?;
    let path = path_with_yonk(yonk, &base.0.join("bin"))?;
    HARNESSES
        .iter()
        .map(|h| {
            let dir = base.0.join(h);
            std::fs::create_dir_all(&dir)?;
            measure_harness(yonk, &dir, h, &mcp, &path, cancel)
                .with_context(|| format!("measuring the per-session cost of {h}"))
        })
        .collect()
}

fn git_init(dir: &Path, cancel: &AtomicBool) -> Result<()> {
    let (code, out, err) = exec(dir, Path::new("git"), &["init", "-q"], "", None, cancel)?;
    if code != 0 {
        bail!("git init exited {code}: {}{}", out.trim(), err.trim());
    }
    Ok(())
}

fn measure_harness(
    yonk: &Path,
    dir: &Path,
    harness: &str,
    mcp: &[Part],
    path: &OsStr,
    cancel: &AtomicBool,
) -> Result<Footprint> {
    git_init(dir, cancel)?;
    let (code, out, err) = exec(
        dir,
        yonk,
        &["init", "--agent", "--harness", harness],
        "",
        Some(path),
        cancel,
    )?;
    if code != 0 {
        bail!(
            "yonk init --agent --harness {harness} exited {code}: {}",
            err.trim()
        );
    }
    let receipt: Value = serde_json::from_str(&out)
        .with_context(|| format!("parsing the receipt of yonk init --harness {harness}"))?;
    from_receipt(dir, harness, &receipt, mcp)
}

/// The footprint of one harness from `yonk init`'s receipt and the files it
/// wrote under `dir`. `mcp` is what the MCP server costs once registered.
pub fn from_receipt(dir: &Path, harness: &str, receipt: &Value, mcp: &[Part]) -> Result<Footprint> {
    let mut fp = Footprint {
        harness: harness.to_string(),
        ..Footprint::default()
    };
    let mut has_mcp = false;
    let changes = receipt["changes"]
        .as_array()
        .context("receipt without `changes`")?;
    for c in changes.iter().filter(|c| c["harness"] == harness) {
        if !matches!(
            c["action"].as_str(),
            Some("created" | "updated" | "unchanged")
        ) {
            continue;
        }
        let what = c["what"].as_str().unwrap_or_default();
        let path = c["path"].as_str().unwrap_or_default();
        match what {
            "skill" => {
                let text = read(dir, path)?;
                let (front, body) = split_frontmatter(&text);
                fp.always.push(part("skill frontmatter", path, front.len()));
                fp.on_trigger.push(part("skill body", path, body.len()));
            }
            "instructions" => {
                let text = read(dir, path)?;
                let (front, body) = split_frontmatter(&text);
                if always_apply_false(front) {
                    fp.always.push(part("rule frontmatter", path, front.len()));
                    fp.on_trigger.push(part("rule body", path, body.len()));
                } else {
                    fp.always.push(part("instructions", path, text.len()));
                }
            }
            "mcp" => has_mcp = true,
            _ => {}
        }
    }
    // A harness whose MCP config `yonk init` does not write, but whose
    // receipt gives the command that registers the server (Codex).
    let mcp_by_hand = receipt["skipped"].as_array().is_some_and(|s| {
        s.iter().any(|s| {
            s["harness"] == harness
                && s["what"] == "mcp"
                && s["reason"].as_str().is_some_and(|r| r.contains("mcp add"))
        })
    });
    if has_mcp || mcp_by_hand {
        fp.always.extend(mcp.iter().cloned());
    }
    Ok(fp)
}

fn part(what: &str, source: &str, bytes: usize) -> Part {
    Part {
        what: what.to_string(),
        source: source.to_string(),
        bytes,
    }
}

fn read(dir: &Path, rel: &str) -> Result<String> {
    if rel.is_empty() || Path::new(rel).is_absolute() || rel.contains("..") {
        bail!("receipt path {rel:?} is not inside the repo");
    }
    std::fs::read_to_string(dir.join(rel)).with_context(|| format!("reading {rel}"))
}

/// (`---` frontmatter block with its fences, the rest). No frontmatter: ("", text).
pub fn split_frontmatter(text: &str) -> (&str, &str) {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return ("", text);
    };
    let opener = text.len() - rest.len();
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        pos += line.len();
        if line.trim_end() == "---" {
            let end = opener + pos;
            return (&text[..end], &text[end..]);
        }
    }
    ("", text)
}

fn always_apply_false(front: &str) -> bool {
    front.lines().any(|l| {
        l.split_once(':').is_some_and(|(k, v)| {
            k.trim() == "alwaysApply" && v.trim().eq_ignore_ascii_case("false")
        })
    })
}

/// What `yonk mcp` sends a client at the start of a session.
fn mcp_parts(yonk: &Path, dir: &Path, cancel: &AtomicBool) -> Result<Vec<Part>> {
    let input = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "yonk-bench", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    ]
    .iter()
    .map(|m| format!("{m}\n"))
    .collect::<String>();
    let (code, out, err) = exec(dir, yonk, &["mcp"], &input, None, cancel)?;
    if code != 0 {
        bail!("yonk mcp exited {code}: {}", err.trim());
    }
    parse_mcp(&out)
}

/// The always-loaded parts of an MCP session transcript (one JSON-RPC
/// response per line).
pub fn parse_mcp(out: &str) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    let mut tools = None;
    for line in out.lines().filter(|l| !l.trim().is_empty()) {
        let msg: Value = serde_json::from_str(line).context("yonk mcp printed a non-JSON line")?;
        match msg["id"].as_u64() {
            Some(1) => {
                if let Some(i) = msg["result"]["instructions"].as_str() {
                    parts.push(part("MCP instructions", "initialize", i.len()));
                }
            }
            Some(2) => {
                let list = msg["result"]["tools"]
                    .as_array()
                    .context("tools/list without a `tools` list")?;
                tools = Some(part(
                    &format!("MCP tools/list ({} tools)", list.len()),
                    "tools/list",
                    serde_json::to_string(list)?.len(),
                ));
            }
            _ => {}
        }
    }
    parts.push(tools.context("yonk mcp did not answer tools/list")?);
    Ok(parts)
}

// ---------- output ----------

fn parts_json(parts: &[Part]) -> Value {
    let bytes = total(parts);
    json!({
        "bytes": bytes,
        "tokens": tokens(bytes),
        "parts": parts.iter().map(|p| json!({
            "what": p.what,
            "source": p.source,
            "bytes": p.bytes,
        })).collect::<Vec<_>>(),
    })
}

/// The `per_session` member of the `yonk/bench-tokens` document.
pub fn to_json(fps: &[Footprint]) -> Value {
    json!({
        "cap_bytes": CAP_BYTES,
        "harnesses": fps.iter().map(|f| json!({
            "harness": f.harness,
            "always": parts_json(&f.always),
            "on_trigger": parts_json(&f.on_trigger),
        })).collect::<Vec<_>>(),
    })
}

/// One row read back from JSON.
struct Row<'a> {
    harness: &'a str,
    always: u64,
    trigger: u64,
    parts: Vec<(&'a str, &'a str, u64)>,
}

fn rows(per_session: &Value) -> Result<(u64, Vec<Row<'_>>)> {
    let cap = per_session["cap_bytes"]
        .as_u64()
        .context("`per_session` without `cap_bytes`")?;
    let list = per_session["harnesses"]
        .as_array()
        .context("`per_session.harnesses` is not a list")?;
    let rows = list
        .iter()
        .map(|h| {
            Ok(Row {
                harness: h["harness"].as_str().context("harness without a name")?,
                always: h["always"]["bytes"].as_u64().context("no always bytes")?,
                trigger: h["on_trigger"]["bytes"].as_u64().unwrap_or(0),
                parts: h["always"]["parts"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|p| {
                                (
                                    p["what"].as_str().unwrap_or("?"),
                                    p["source"].as_str().unwrap_or("?"),
                                    p["bytes"].as_u64().unwrap_or(0),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((cap, rows))
}

fn verdict(bytes: u64, cap: u64) -> &'static str {
    if bytes <= cap {
        "yes"
    } else {
        "no"
    }
}

/// The plain report's section.
pub fn render_text(per_session: &Value) -> Result<String> {
    let (cap, rows) = rows(per_session)?;
    let mut out = String::new();
    writeln!(
        out,
        "per-session cost (bytes; tokens = ceil(bytes / 4); cap {cap} bytes always loaded)"
    )?;
    writeln!(
        out,
        "  {:<12} {:>8} {:>8} {:>10} {:>8} {:>6}",
        "harness", "always", "tokens", "on trigger", "tokens", "<=cap"
    )?;
    for r in &rows {
        writeln!(
            out,
            "  {:<12} {:>8} {:>8} {:>10} {:>8} {:>6}",
            r.harness,
            r.always,
            r.always.div_ceil(4),
            r.trigger,
            r.trigger.div_ceil(4),
            verdict(r.always, cap)
        )?;
    }
    Ok(out)
}

/// The docs/AGENT_TOKENS.md section.
pub fn render_markdown(per_session: &Value) -> Result<String> {
    let (cap, rows) = rows(per_session)?;
    let mut out = String::new();
    out.push_str("## Per-session cost\n\n");
    out.push_str(
        "What Yonk adds to every agent session, per harness: `yonk init --agent --harness <h>` \
         in an empty repo, then the text that harness loads at the start of every session. \
         That is a skill's frontmatter (name and description), an instruction or rules file \
         (only its frontmatter when it says `alwaysApply: false`), and the MCP server's \
         `tools/list` result when `yonk init` registers the server or names the command that does \
         (Codex). A skill's body loads only when the skill triggers and is counted apart. \
         Hooks cost nothing until they fire and are not counted.\n\n",
    );
    writeln!(
        out,
        "The cap on always-loaded text is {cap} bytes per harness, checked by \
         `crates/yonk/tests/footprint.rs`.\n"
    )?;
    out.push_str(
        "| Harness | Always loaded (bytes) | Tokens | What | Skill body (bytes) | Tokens | Under cap |\n",
    );
    out.push_str("|---|---:|---:|---|---:|---:|---|\n");
    for r in &rows {
        let what = if r.parts.is_empty() {
            "nothing (hooks only)".to_string()
        } else {
            r.parts
                .iter()
                .map(|(what, source, bytes)| {
                    if what.starts_with("MCP") {
                        format!("{what} {bytes}")
                    } else {
                        format!("{what} `{source}` {bytes}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            r.harness,
            r.always,
            r.always.div_ceil(4),
            what.replace('|', "\\|"),
            r.trigger,
            r.trigger.div_ceil(4),
            verdict(r.always, cap)
        )?;
    }
    out.push_str(
        "\n### Before and after the footprint cut\n\n\
         The Dec 14 estimates \
         cover individual components. For Cursor and OpenCode we estimate instructions from the shared Codex snippet, \
         excluding Cursor's rules header. The Claude Code skill body loads on demand.\n\n\
         | Harness | Dec 14 (approximate tokens) | Now (tokens per session) | Now on trigger |\n\
         |---|---|---:|---:|\n",
    );
    for r in &rows {
        let before = match r.harness {
            "claude-code" => "3,100 MCP + 2,900 on trigger",
            "codex" | "cursor" | "opencode" => "2,600 instructions + 3,100 with MCP",
            "grok-build" => "0 (hooks only)",
            "gemini-cli" => "none (harness added later)",
            _ => "unknown",
        };
        writeln!(
            out,
            "| {} | {before} | {} | {} |",
            r.harness,
            r.always.div_ceil(4),
            r.trigger.div_ceil(4)
        )?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_splits_at_the_closing_fence() {
        for (text, front, body) in [
            ("---\nname: a\n---\nbody\n", "---\nname: a\n---\n", "body\n"),
            (
                "---\r\nname: a\r\n---\r\nbody",
                "---\r\nname: a\r\n---\r\n",
                "body",
            ),
            ("# no front\n", "", "# no front\n"),
            ("---\nunclosed\n", "", "---\nunclosed\n"),
            ("", "", ""),
        ] {
            assert_eq!(split_frontmatter(text), (front, body), "{text:?}");
        }
    }

    #[test]
    fn always_apply_false_is_read_from_the_frontmatter() {
        assert!(always_apply_false("---\nalwaysApply: false\n---\n"));
        assert!(!always_apply_false("---\nalwaysApply: true\n---\n"));
        assert!(!always_apply_false(""));
    }

    #[test]
    fn mcp_transcript_counts_the_compact_tool_list_and_any_instructions() {
        let out = concat!(
            r#"{"jsonrpc":"2.0","id":1,"result":{"instructions":"abcd"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"x"}]}}"#,
            "\n"
        );
        let parts = parse_mcp(out).unwrap();
        assert_eq!(parts[0], part("MCP instructions", "initialize", 4));
        assert_eq!(parts[1].bytes, r#"[{"name":"x"}]"#.len());
        assert!(parse_mcp(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#).is_err());
        assert!(parse_mcp("not json").is_err());
    }

    fn scratch_with(files: &[(&str, &str)]) -> Scratch {
        let s = Scratch(scratch_dir("unit"));
        for (rel, text) in files {
            let p = s.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        s
    }

    #[test]
    fn receipt_sorts_files_into_always_and_on_trigger() {
        let s = scratch_with(&[
            ("skill.md", "---\nname: y\n---\nBODY\n"),
            ("AGENTS.md", "rules\n"),
            ("lazy.mdc", "---\nalwaysApply: false\n---\nlazy body\n"),
        ]);
        let receipt = json!({
            "changes": [
                {"harness": "h", "what": "skill", "path": "skill.md", "action": "created"},
                {"harness": "h", "what": "instructions", "path": "AGENTS.md", "action": "created"},
                {"harness": "h", "what": "instructions", "path": "lazy.mdc", "action": "created"},
                {"harness": "h", "what": "hook", "path": "hook.py", "action": "created"},
                {"harness": "other", "what": "instructions", "path": "AGENTS.md", "action": "created"},
                {"harness": "h", "what": "mcp", "path": ".mcp.json", "action": "created"},
            ],
            "skipped": [],
        });
        let mcp = [part("MCP tools/list (1 tools)", "tools/list", 100)];
        let fp = from_receipt(&s.0, "h", &receipt, &mcp).unwrap();
        assert_eq!(
            fp.always,
            vec![
                part("skill frontmatter", "skill.md", 16),
                part("instructions", "AGENTS.md", 6),
                part("rule frontmatter", "lazy.mdc", 27),
                mcp[0].clone(),
            ]
        );
        assert_eq!(
            fp.on_trigger,
            vec![
                part("skill body", "skill.md", 5),
                part("rule body", "lazy.mdc", 10)
            ]
        );
        assert_eq!(total(&fp.always), 149);
        assert_eq!(total(&fp.on_trigger), 15);
    }

    #[test]
    fn an_mcp_command_in_the_receipt_counts_the_server_and_hooks_only_count_nothing() {
        let s = scratch_with(&[]);
        let mcp = [part("MCP tools/list (1 tools)", "tools/list", 100)];
        let by_hand = json!({"changes": [], "skipped": [
            {"harness": "codex", "what": "mcp", "reason": "run `codex mcp add yonk -- yonk mcp`"}
        ]});
        let fp = from_receipt(&s.0, "codex", &by_hand, &mcp).unwrap();
        assert_eq!(total(&fp.always), 100);
        let none = json!({"changes": [], "skipped": [
            {"harness": "grok-build", "what": "mcp", "reason": "no confirmed format"}
        ]});
        let fp = from_receipt(&s.0, "grok-build", &none, &mcp).unwrap();
        assert!(fp.always.is_empty() && fp.on_trigger.is_empty());
        let escape = json!({"changes": [
            {"harness": "h", "what": "skill", "path": "../x", "action": "created"}
        ]});
        assert!(from_receipt(&s.0, "h", &escape, &mcp).is_err());
    }

    #[test]
    fn every_harness_gets_a_row_with_its_cap_verdict() {
        let fps = [
            Footprint {
                harness: "claude-code".into(),
                always: vec![
                    part("skill frontmatter", ".claude/skills/yonk/SKILL.md", 400),
                    part("MCP tools/list (2 tools)", "tools/list", 4000),
                ],
                on_trigger: vec![part("skill body", ".claude/skills/yonk/SKILL.md", 9)],
            },
            Footprint {
                harness: "grok-build".into(),
                ..Footprint::default()
            },
        ];
        let doc = to_json(&fps);
        assert_eq!(doc["cap_bytes"], CAP_BYTES);
        assert_eq!(doc["harnesses"][0]["always"]["tokens"], 1100);
        let md = render_markdown(&doc).unwrap();
        assert!(md.starts_with("## Per-session cost\n"), "{md}");
        assert!(
            md.contains(
                "| claude-code | 4400 | 1100 | skill frontmatter `.claude/skills/yonk/SKILL.md` 400, \
                 MCP tools/list (2 tools) 4000 | 9 | 3 | no |"
            ),
            "{md}"
        );
        assert!(
            md.contains("| grok-build | 0 | 0 | nothing (hooks only) | 0 | 0 | yes |"),
            "{md}"
        );
        let txt = render_text(&doc).unwrap();
        assert!(
            txt.contains("claude-code") && txt.contains("grok-build"),
            "{txt}"
        );
        assert!(render_markdown(&json!({})).is_err());
    }
}
