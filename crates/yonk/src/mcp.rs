//! `yonk mcp`: stdio MCP server exposing claim and who. Spec (seeded into Beads): `swarm/seed/100-mcp-server.md`.
//!
//! This is the protocol half: JSON-RPC 2.0 over newline-delimited stdio, with
//! `initialize`, `notifications/initialized`, `ping`, `tools/list` and
//! `tools/call`, plus a small tool registry. Hand-written on `serde_json`
//! rather than the `rmcp` SDK, which needs an async runtime (tokio) that the
//! rest of the CLI doesn't use; the protocol surface we need is tiny.
//!
//! Tools: `claim` and `who` on the local claim board (`yonk_core::claims`),
//! plus `yonk_version` (callable but left out of `tools/list`, see `UNLISTED`).
//! Setup for Claude Code, Codex and Cursor: `docs/mcp.md`.
//! With `sync: true` (or a `remote`), `claim` and `who` share claims across
//! machines through `refs/yonk/claims`, like `yonk claim --sync`. Sync
//! failures never fail the call: the result carries a `warning` instead.
//!
//! MCP v2 (bead yonk-dff.7): `radar`, `conflicts` and `resolve` tools, and
//! the claim board as the resource `yonk://claims`. A client that calls
//! `resources/subscribe` on it gets `notifications/resources/updated` when
//! another branch or worktree commits a change to an entity the client's
//! agent claimed, so agents stop polling `radar`. A background thread rescans
//! the agent's claims every `$YONK_MCP_POLL_MS` milliseconds (default 2000).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::{self, Board, Claim, Intent, Target};
use yonk_core::claims_sync::{self, SyncOptions};
use yonk_core::radar::{self, RadarOptions, SourceKind};

use crate::claim_board::{self, current_branch, publish};

/// MCP protocol revision this server speaks by default.
const PROTOCOL_VERSION: &str = "2025-06-18";
/// Revisions we can also speak; a client asking for one of these gets it echoed.
const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

// JSON-RPC 2.0 error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

#[derive(Args, Debug)]
pub struct McpArgs {
    /// Repository (or any directory inside it) whose claim board to serve.
    /// Default: the working directory. Use it when the MCP client starts the
    /// server outside the workspace, e.g. from a global config.
    #[arg(long, value_name = "DIR")]
    pub repo: Option<PathBuf>,
}

pub fn run(args: McpArgs) -> Result<ExitCode> {
    if let Some(dir) = &args.repo {
        enter_repo(dir)?;
    }
    let stdin = std::io::stdin();
    let out = SharedOut(Arc::new(Mutex::new(std::io::stdout())));
    let session = Session::default();
    spawn_watcher(session.clone(), out.clone(), poll_interval());
    serve_session(stdin.lock(), out, &registry(), &session)?;
    Ok(ExitCode::SUCCESS)
}

/// Make `dir` the working directory, so every git lookup (board, agent id,
/// branch) resolves against that repository. Fails up front, before serving,
/// if `dir` is missing or not inside a git repository: a client with a bad
/// `--repo` gets a clear startup error instead of a server whose every call fails.
fn enter_repo(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        bail!("--repo {}: not a directory", dir.display());
    }
    std::env::set_current_dir(dir)
        .with_context(|| format!("--repo {}: cannot enter directory", dir.display()))?;
    if claim_board::git(&["rev-parse", "--git-common-dir"]).is_err() {
        bail!("--repo {}: not inside a git repository", dir.display());
    }
    Ok(())
}

/// A tool handler: takes the call's `arguments` object, returns the result
/// text or an error message (reported as `isError: true`, not a protocol error).
type Handler = fn(&Value) -> std::result::Result<String, String>;

/// One registered tool.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON Schema for the tool's `arguments`.
    pub input_schema: fn() -> Value,
    pub handler: Handler,
}

/// Tools that `tools/call` serves but `tools/list` leaves out, to keep the
/// listing's footprint small. `yonk_version` duplicates the
/// `serverInfo.version` every client gets from `initialize`.
/// `can_i_land` and `queue` wait for room in the listing budget.
const UNLISTED: &[&str] = &["yonk_version", "can_i_land", "queue"];

/// The tools this server exposes.
pub fn registry() -> Vec<Tool> {
    vec![
        Tool {
            name: "claim",
            description: CLAIM_DESCRIPTION,
            input_schema: claim_schema,
            handler: claim_tool,
        },
        Tool {
            name: "who",
            description: WHO_DESCRIPTION,
            input_schema: who_schema,
            handler: who_tool,
        },
        Tool {
            name: "radar",
            description: RADAR_DESCRIPTION,
            input_schema: radar_schema,
            handler: radar_tool,
        },
        Tool {
            name: "conflicts",
            description: CONFLICTS_DESCRIPTION,
            input_schema: conflicts_schema,
            handler: conflicts_tool,
        },
        Tool {
            name: "resolve",
            description: RESOLVE_DESCRIPTION,
            input_schema: resolve_schema,
            handler: resolve_tool,
        },
        Tool {
            name: "yonk_version",
            description: "The yonk version.",
            input_schema: || json!({ "type": "object", "properties": {} }),
            handler: |_| Ok(env!("CARGO_PKG_VERSION").to_string()),
        },
    ]
    .into_iter()
    .chain(crate::mcp_views::tools())
    .chain(crate::mcp_refactor::tools())
    .chain(crate::mcp_edit::tools())
    .chain(crate::mcp_dupes::tools())
    .chain(crate::mcp_headsup::tools())
    .chain(crate::mcp_ci::tools())
    .chain(crate::mcp_queue::tools())
    .collect()
}

// Tool definitions are loaded into every agent session, so each description is
// one short sentence and each schema lists only the arguments most calls need
// (the `tools_list_fits_the_footprint_budget` test holds `tools/list` under
// 3,000 bytes). The other arguments (`agent`, `force`, `intent`, conflicts' `paths`, ...)
// still work; they, the examples and the edge cases live in `docs/mcp.md`
// and in the tools' error messages.

const CLAIM_DESCRIPTION: &str = "Call it before editing: claim `<path>[::<symbol>]` so others \
avoid it; release=true frees, sync=true shares via Git.";

const WHO_DESCRIPTION: &str =
    "Call it before editing: list live claims on `target` (or all); sync=true adds remote ones.";

fn claim_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "targets": { "type": "array", "items": { "type": "string" } },
            "ttl": { "type": "string" },
            "release": { "type": "boolean" },
            "sync": { "type": "boolean" }
        }
    })
}

fn who_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "target": { "type": "string" },
            "sync": { "type": "boolean" }
        }
    })
}

type Res<T> = std::result::Result<T, String>;
type ToolResult = Res<String>;

fn claim_tool(args: &Value) -> ToolResult {
    let targets = match args.get("targets") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .ok_or_else(|| "`targets` must be an array of strings".to_string())
                    .and_then(|s| Target::parse(s).map_err(|e| e.to_string()))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?,
        Some(Value::String(s)) => vec![Target::parse(s).map_err(|e| e.to_string())?],
        Some(_) => return Err("`targets` must be an array of strings".to_string()),
    };
    let release = bool_arg(args, "release")?;
    let force = bool_arg(args, "force")?;
    let ttl = match args.get("ttl") {
        None | Some(Value::Null) => "2h".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => return Err("`ttl` must be a string such as \"30m\"".to_string()),
    };
    let agent = string_arg(args, "agent")?;
    let intent = intent_arg(args)?.unwrap_or_default();
    let sync = sync_options(args)?;

    let board = board()?;
    let agent = agent_id(agent)?;
    let now = claims::now_secs();
    let names: Vec<String> = targets.iter().map(ToString::to_string).collect();

    if release {
        let n = board
            .release(&agent, &targets, now)
            .map_err(|e| e.to_string())?;
        let mut out = json!({ "released": n, "agent": agent, "targets": names });
        if let Some(opts) = &sync {
            add_sync_status(&mut out, opts, publish(&board, opts, now));
        }
        return Ok(out.to_string());
    }
    if targets.is_empty() {
        return Err("nothing to claim: pass `targets`, e.g. [\"src/a.ts::foo\"]".to_string());
    }
    // With sync, check teammates' claims on other machines before writing.
    let mut remote_overlaps = Vec::new();
    if let Some(opts) = &sync {
        let view = claims_sync::who_synced(&board, opts, None, now).map_err(|e| e.to_string())?;
        remote_overlaps =
            claims_sync::conflicts_with_intent(&view.claims, &agent, &targets, intent);
        if !remote_overlaps.is_empty() && !force {
            let mut out = json!({
                "claimed": false,
                "agent": agent,
                "targets": names,
                "conflicts": claims_value(&remote_overlaps, now),
                "intent": intent.as_str(),
                "message": not_claimed(&remote_overlaps, intent),
            });
            add_sync_status(&mut out, opts, view.warning);
            return Ok(out.to_string());
        }
    }
    let ttl_secs = claims::parse_duration(&ttl).map_err(|e| e.to_string())?;
    let branch = current_branch();
    let report = board
        .claim_with_intent(&agent, &branch, &targets, intent, ttl_secs, force, now)
        .map_err(|e| e.to_string())?;
    if report.written {
        remember_agent(&agent);
    }
    let mut overlaps = report.conflicts;
    for c in remote_overlaps {
        if !overlaps.contains(&c) {
            overlaps.push(c);
        }
    }
    let conflicts = claims_value(&overlaps, now);
    let message = if report.written {
        format!("claimed {} target(s) to {intent} for {ttl}", names.len())
    } else {
        not_claimed(&overlaps, intent)
    };
    let mut out = json!({
        "claimed": report.written,
        "agent": agent,
        "branch": branch,
        "targets": names,
        "intent": intent.as_str(),
        "ttl_secs": ttl_secs,
        "conflicts": conflicts,
        "message": message,
    });
    if let Some(opts) = &sync {
        let warning = if report.written {
            publish(&board, opts, now)
        } else {
            None
        };
        add_sync_status(&mut out, opts, warning);
    }
    Ok(out.to_string())
}

/// Why a claim was refused: each clashing holder and what it plans.
fn not_claimed(conflicts: &[Claim], intent: Intent) -> String {
    let plans: Vec<String> = conflicts
        .iter()
        .map(|c| format!("{} plans to {} {}", c.agent, c.intent, c.target()))
        .collect();
    format!(
        "not claimed: your plan to {intent} clashes ({}); choose other work, narrow the target, or retry with force=true",
        plans.join("; ")
    )
}

/// Sync options when the call passed `sync: true` or a non-empty `remote`.
/// The clone is the server's working directory.
fn sync_options(args: &Value) -> Res<Option<SyncOptions>> {
    let remote = match args.get("remote") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(_) => return Err("`remote` must be a string".to_string()),
    };
    let enabled = bool_arg(args, "sync")? || remote.is_some();
    claim_board::sync_options(enabled, remote.as_deref()).map_err(|e| format!("{e:#}"))
}

/// Record the sync outcome in a tool result: `remote`, `synced` and, when the
/// sync failed, `warning`.
fn add_sync_status(out: &mut Value, opts: &SyncOptions, warning: Option<String>) {
    out["remote"] = json!(opts.remote);
    out["synced"] = json!(warning.is_none());
    if let Some(w) = warning {
        out["warning"] = json!(w);
    }
}

fn who_tool(args: &Value) -> ToolResult {
    let filter = match args.get("target") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(Target::parse(s).map_err(|e| e.to_string())?),
        Some(_) => return Err("`target` must be a string".to_string()),
    };
    let intent = intent_arg(args)?;
    let sync = sync_options(args)?;
    // With `intent`, keep only other agents' claims that clash with that plan.
    let clash_filter = match (intent, &filter) {
        (None, _) => None,
        (Some(intent), Some(target)) => {
            Some((agent_id(string_arg(args, "agent")?)?, target, intent))
        }
        (Some(_), None) => return Err("`intent` needs a `target` to check".to_string()),
    };
    let now = claims::now_secs();
    let board = board()?;
    let Some(opts) = sync else {
        let live = match &clash_filter {
            None => board.who(filter.as_ref(), now),
            Some((agent, target, intent)) => board.clashes(agent, target, *intent, now),
        }
        .map_err(|e| e.to_string())?;
        return Ok(claims_value(&live, now).to_string());
    };
    let view =
        claims_sync::who_synced(&board, &opts, filter.as_ref(), now).map_err(|e| e.to_string())?;
    let claims = match &clash_filter {
        None => view.claims,
        Some((agent, target, intent)) => claims_sync::conflicts_with_intent(
            &view.claims,
            agent,
            std::slice::from_ref(*target),
            *intent,
        ),
    };
    let mut out = json!({ "claims": claims_value(&claims, now) });
    add_sync_status(&mut out, &opts, view.warning);
    Ok(out.to_string())
}

fn string_arg(args: &Value, key: &str) -> Res<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

/// The optional `intent` argument: replace, extend, remove or read.
fn intent_arg(args: &Value) -> Res<Option<Intent>> {
    match string_arg(args, "intent")? {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => Intent::parse(&s).map(Some).map_err(|e| e.to_string()),
    }
}

fn bool_arg(args: &Value, key: &str) -> std::result::Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

/// Claims as JSON objects, each with its target and remaining seconds.
fn claims_value(list: &[claims::Claim], now: u64) -> Value {
    Value::Array(
        list.iter()
            .map(|c| {
                json!({
                    "target": c.target().to_string(),
                    "agent": c.agent,
                    "branch": c.branch,
                    "path": c.path,
                    "symbol": c.symbol,
                    "intent": c.intent.as_str(),
                    "expires_at": c.expires_at(),
                    "expires_in_secs": c.expires_at().saturating_sub(now),
                })
            })
            .collect(),
    )
}

/// The claim board of the repository the server runs in.
fn board() -> Res<Board> {
    claim_board::board()
        .map_err(|_| "not inside a git repository: start `yonk mcp` from your repo".to_string())
}

fn agent_id(flag: Option<String>) -> Res<String> {
    claim_board::agent_id(flag).map_err(|_| "cannot determine agent id; pass `agent`".to_string())
}

/// Serve requests from `input` until EOF, writing one response line per
/// request. Malformed input yields JSON-RPC errors, never a panic.
/// Subscriptions land in `session`, which a watcher thread may serve.
fn serve_session<R: BufRead, W: Write>(
    mut input: R,
    mut output: W,
    tools: &[Tool],
    session: &Session,
) -> Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        // Parse bytes directly: invalid UTF-8 becomes a parse error, not an exit.
        if let Some(resp) = handle_line(&line, tools, session) {
            write_message(&mut output, &resp)?;
        }
    }
}

/// Write one JSON-RPC message as a single line, in one `write_all`, so a
/// notification from the watcher thread never interleaves with a response.
fn write_message<W: Write>(output: &mut W, msg: &Value) -> std::io::Result<()> {
    let mut buf = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    buf.push(b'\n');
    output.write_all(&buf)?;
    output.flush()
}

/// Handle one line of input. Returns `None` for notifications.
fn handle_line(line: &[u8], tools: &[Tool], session: &Session) -> Option<Value> {
    let msg: Value = match serde_json::from_slice(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error(
                Value::Null,
                PARSE_ERROR,
                &format!("parse error: {e}"),
            ))
        }
    };
    if msg.is_array() {
        // Batches were removed from MCP in 2025-06-18.
        return Some(error(
            Value::Null,
            INVALID_REQUEST,
            "batch requests are not supported",
        ));
    }
    let Some(obj) = msg.as_object() else {
        return Some(error(
            Value::Null,
            INVALID_REQUEST,
            "request must be an object",
        ));
    };
    // Absent: a notification, never answered. An id of the wrong type can't be
    // echoed (JSON-RPC allows a string, a number or null): answer with null.
    let id = obj.get("id").map(|id| match id {
        Value::String(_) | Value::Number(_) => id.clone(),
        _ => Value::Null,
    });
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        // Answer only if it has an id; a notification never gets a response.
        return id.map(|id| error(id, INVALID_REQUEST, "jsonrpc must be \"2.0\""));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A response from the client (or junk); answer junk only if it has an id.
        return match id {
            Some(id) if !obj.contains_key("result") && !obj.contains_key("error") => {
                Some(error(id, INVALID_REQUEST, "missing method"))
            }
            _ => None,
        };
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    let Some(id) = id else {
        // Notification: no response, whatever the method.
        return None;
    };
    if id.is_null() {
        return Some(error(
            Value::Null,
            INVALID_REQUEST,
            "id must be a string or number",
        ));
    }
    Some(match dispatch(method, &params, tools, session) {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => error(id, code, &message),
    })
}

fn dispatch(
    method: &str,
    params: &Value,
    tools: &[Tool],
    session: &Session,
) -> std::result::Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| SUPPORTED_VERSIONS.contains(v));
            Ok(json!({
                "protocolVersion": requested.unwrap_or(PROTOCOL_VERSION),
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": true, "listChanged": false },
                },
                "serverInfo": { "name": "yonk", "version": env!("CARGO_PKG_VERSION") },
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": tools.iter().filter(|t| !UNLISTED.contains(&t.name)).map(|t| json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": (t.input_schema)(),
            })).collect::<Vec<_>>()
        })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).ok_or((
                INVALID_PARAMS,
                "tools/call needs a string `name`".to_string(),
            ))?;
            let tool = tools
                .iter()
                .find(|t| t.name == name)
                .ok_or_else(|| (INVALID_PARAMS, format!("unknown tool: {name}")))?;
            let empty = json!({});
            let args = params.get("arguments").unwrap_or(&empty);
            let (text, is_error) = match (tool.handler)(args) {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "isError": is_error,
            }))
        }
        "resources/list" => Ok(json!({ "resources": [claims_resource()] })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        "resources/read" => {
            resource_uri(params)?;
            let text = read_claims_resource().map_err(|e| (INVALID_PARAMS, e))?;
            Ok(json!({ "contents": [{
                "uri": CLAIMS_URI,
                "mimeType": "application/json",
                "text": text,
            }] }))
        }
        "resources/subscribe" => {
            resource_uri(params)?;
            session.subscribe();
            Ok(json!({}))
        }
        "resources/unsubscribe" => {
            resource_uri(params)?;
            session.unsubscribe();
            Ok(json!({}))
        }
        other => Err((METHOD_NOT_FOUND, format!("method not found: {other}"))),
    }
}

/// The `uri` of a resources/* request; only [`CLAIMS_URI`] exists.
fn resource_uri(params: &Value) -> std::result::Result<(), (i64, String)> {
    match params.get("uri").and_then(Value::as_str) {
        Some(CLAIMS_URI) => Ok(()),
        Some(other) => Err((INVALID_PARAMS, format!("unknown resource: {other}"))),
        None => Err((INVALID_PARAMS, "needs a string `uri`".to_string())),
    }
}

// ---------------------------------------------------------------------------
// MCP v2: radar, conflicts and resolve tools (bead yonk-dff.7).
// ---------------------------------------------------------------------------

const RADAR_DESCRIPTION: &str =
    "Check if another branch, worktree or claim already touched `target`.";

const CONFLICTS_DESCRIPTION: &str = "List a merge's conflicts per entity; fix each with `resolve`.";

const RESOLVE_DESCRIPTION: &str =
    "Fix a `conflicts` entity with new `text`, or `take` ours, theirs or union.";

fn radar_schema() -> Value {
    json!({
        "type": "object",
        "required": ["target"],
        "properties": { "target": { "type": "string" } }
    })
}

fn conflicts_schema() -> Value {
    json!({ "type": "object", "properties": {} })
}

fn resolve_schema() -> Value {
    json!({
        "type": "object",
        "required": ["target"],
        "properties": {
            "target": { "type": "string" },
            "text": { "type": "string" },
            "take": { "type": "string" }
        }
    })
}

fn radar_tool(args: &Value) -> ToolResult {
    let target = match string_arg(args, "target")? {
        Some(t) if !t.trim().is_empty() => Target::parse(t.trim()).map_err(|e| e.to_string())?,
        _ => return Err("`target` is required, e.g. \"src/a.ts::foo\"".to_string()),
    };
    let agent = agent_id(string_arg(args, "agent")?)?;
    let repo =
        std::env::current_dir().map_err(|e| format!("reading the current directory: {e}"))?;
    let opts = RadarOptions {
        repo,
        agent,
        now: claims::now_secs(),
    };
    let report = radar::scan(&opts, &target).map_err(|e| e.to_string())?;
    Ok(report.to_json())
}

fn conflicts_tool(args: &Value) -> ToolResult {
    let mut argv = vec!["conflicts".to_string(), "--json".to_string()];
    match args.get("max_bytes") {
        None | Some(Value::Null) => {}
        Some(v) => match v.as_u64().filter(|n| *n > 0) {
            Some(n) => argv.extend(["--max-bytes".to_string(), n.to_string()]),
            None => return Err("`max_bytes` must be a positive integer".to_string()),
        },
    }
    let paths = match args.get("paths") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "`paths` must be an array of strings".to_string())
            })
            .collect::<Res<Vec<_>>>()?,
        Some(_) => return Err("`paths` must be an array of strings".to_string()),
    };
    if !paths.is_empty() {
        argv.push("--".to_string());
        argv.extend(paths);
    }
    let out = run_self(&argv, None)?;
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(out.error_text())
    }
}

fn resolve_tool(args: &Value) -> ToolResult {
    let target = match string_arg(args, "target")? {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => return Err("`target` is required, e.g. \"src/app.py::main\"".to_string()),
    };
    if target.starts_with('-') {
        return Err("`target` must be `<path>::<entity>`".to_string());
    }
    let text = string_arg(args, "text")?;
    let take = string_arg(args, "take")?.filter(|t| !t.trim().is_empty());
    let mut argv = Vec::new();
    if bool_arg(args, "dry_run")? {
        argv.push("--dry-run".to_string());
    }
    argv.extend(["resolve".to_string(), target]);
    let stdin = match (text, take) {
        (Some(_), Some(_)) => return Err("give `text` or `take`, not both".to_string()),
        (None, None) => {
            return Err(
                "give the entity's new `text`, or `take` a side: ours, theirs or union".to_string(),
            )
        }
        (Some(text), None) => {
            argv.extend(["--with".to_string(), "-".to_string()]);
            Some(text)
        }
        (None, Some(take)) => {
            let take = take.trim().to_ascii_lowercase();
            if !["ours", "theirs", "union"].contains(&take.as_str()) {
                return Err(format!(
                    "`take` must be ours, theirs or union, not {take:?}"
                ));
            }
            argv.extend(["--take".to_string(), take]);
            None
        }
    };
    let out = run_self(&argv, stdin.as_deref())?;
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(out.error_text())
    }
}

/// Output of a `yonk` subcommand run by the server.
pub(crate) struct SelfRun {
    pub(crate) ok: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl SelfRun {
    /// The tool error: the command's JSON document when it printed one (a
    /// refused fix carries its reasons there), else its stderr.
    pub(crate) fn error_text(&self) -> String {
        if !self.stdout.trim().is_empty() {
            self.stdout.clone()
        } else if !self.stderr.trim().is_empty() {
            self.stderr.trim().to_string()
        } else {
            "yonk exited with an error".to_string()
        }
    }
}

/// Run this yonk binary with `argv` in the server's working directory. The
/// commands print to stdout, which in-process would corrupt the protocol
/// stream, so they run as a child: same code, same output as the CLI.
pub(crate) fn run_self(argv: &[String], stdin: Option<&str>) -> Res<SelfRun> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the yonk binary: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.args(argv)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot run yonk {}: {e}", argv.join(" ")))?;
    // Feed stdin from a thread so a large fix can't deadlock against a
    // child that fills its output pipe first. A child that exits early
    // closes the pipe; its output says why.
    let feeder = match (stdin, child.stdin.take()) {
        (Some(text), Some(mut pipe)) => {
            let text = text.to_string();
            Some(std::thread::spawn(move || {
                let _ = pipe.write_all(text.as_bytes());
            }))
        }
        _ => None,
    };
    let out = child
        .wait_with_output()
        .map_err(|e| format!("yonk {}: {e}", argv.join(" ")))?;
    if let Some(f) = feeder {
        let _ = f.join();
    }
    Ok(SelfRun {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

// ---------------------------------------------------------------------------
// The claim board as a resource, and push notices on claimed entities.
// ---------------------------------------------------------------------------

/// URI of the claim board resource.
const CLAIMS_URI: &str = "yonk://claims";
/// Default watcher interval when `$YONK_MCP_POLL_MS` is unset.
const DEFAULT_POLL_MS: u64 = 2000;
/// Floor for `$YONK_MCP_POLL_MS`, so a typo can't spin a core.
const MIN_POLL_MS: u64 = 50;

fn claims_resource() -> Value {
    json!({
        "uri": CLAIMS_URI,
        "name": "claims",
        "title": "Yonk claim board",
        "description": "Live claims in this repository, and the changes other branches and \
    worktrees committed to the entities your agent claimed. Subscribe to get \
    notifications/resources/updated when another branch commits a change to one of them.",
        "mimeType": "application/json",
    })
}

/// The resource's text: every live claim, plus, for each of this agent's
/// claims, the committed changes other branches made to it.
fn read_claims_resource() -> Res<String> {
    let board = board()?;
    let agent = agent_id(None)?;
    let now = claims::now_secs();
    let live = board.who(None, now).map_err(|e| e.to_string())?;
    let mut changed = Vec::new();
    for t in own_targets(&live, &session_agents(&agent)) {
        for change in committed_changes(&t.agent, &t.target, now) {
            changed.push(change.value);
        }
    }
    Ok(json!({
        "agent": agent,
        "claims": claims_value(&live, now),
        "changed": changed,
    })
    .to_string())
}

/// Agent ids that `claim` calls in this session claimed for, besides the
/// default one: their claims are watched too.
static CLAIM_AGENTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn remember_agent(agent: &str) {
    let mut set = CLAIM_AGENTS.lock().unwrap_or_else(|e| e.into_inner());
    set.insert(agent.to_string());
}

/// The agents whose claims this session watches: `default` plus every
/// agent a `claim` call claimed for.
fn session_agents(default: &str) -> BTreeSet<String> {
    let mut set = CLAIM_AGENTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    set.insert(default.to_string());
    set
}

/// One live claim of this session's agents, as the watcher sees it.
struct OwnTarget {
    agent: String,
    target: Target,
    /// Unix second of the earliest live claim on it: the watch baseline.
    since: u64,
}

/// Distinct (agent, target) pairs of `agents`' live claims, in board order.
fn own_targets(live: &[Claim], agents: &BTreeSet<String>) -> Vec<OwnTarget> {
    let mut out: Vec<OwnTarget> = Vec::new();
    let mut index: BTreeMap<(String, String), usize> = BTreeMap::new();
    for c in live.iter().filter(|c| agents.contains(&c.agent)) {
        let target = c.target();
        match index.entry((c.agent.clone(), target.to_string())) {
            std::collections::btree_map::Entry::Occupied(e) => {
                let t = &mut out[*e.get()];
                t.since = t.since.min(c.created_at);
            }
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(out.len());
                out.push(OwnTarget {
                    agent: c.agent.clone(),
                    target,
                    since: c.created_at,
                });
            }
        }
    }
    out
}

/// One committed change another branch made to a claimed target.
struct Change {
    /// Identity of the change: a new key means a new commit touched it.
    key: String,
    /// Unix seconds of the commit (the branch tip's committer time).
    time: u64,
    value: Value,
}

/// Committed changes by other worktrees and branches to `target` (radar
/// hits, minus claims and uncommitted edits). A scan error yields nothing:
/// the next poll retries.
fn committed_changes(agent: &str, target: &Target, now: u64) -> Vec<Change> {
    let Ok(repo) = std::env::current_dir() else {
        return Vec::new();
    };
    let opts = RadarOptions {
        repo,
        agent: agent.to_string(),
        now,
    };
    let Ok(report) = radar::scan(&opts, target) else {
        return Vec::new();
    };
    report
        .hits
        .into_iter()
        .filter(|h| h.source != SourceKind::Claim && !h.uncommitted)
        .map(|h| {
            let value = json!({
                "target": target.to_string(),
                "branch": h.branch,
                "worktree": h.worktree,
                "agent": h.agent,
                "path": h.path,
                "entity": h.entity,
                "change": h.change,
                "time": h.time,
            });
            let key = json!([h.branch, h.path, h.entity, h.change, h.time, h.theirs]).to_string();
            Change {
                key,
                time: h.time,
                value,
            }
        })
        .collect()
}

/// Subscription state shared by the request loop and the watcher thread.
#[derive(Clone, Default)]
struct Session(Arc<Mutex<WatchState>>);

#[derive(Default)]
struct WatchState {
    subscribed: bool,
    /// Change keys already seen, per watched claim ([`watch_key`]). A claim's
    /// baseline is its claim time: on a target's first scan, changes committed
    /// before the claim are absorbed and later ones are pushed, so a commit
    /// landing between the claim and the next poll is not lost. Subscribing
    /// takes the baseline at subscribe time instead.
    seen: BTreeMap<String, BTreeSet<String>>,
}

impl Session {
    fn lock(&self) -> std::sync::MutexGuard<'_, WatchState> {
        // A panicked holder leaves plain data behind; keep serving.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Subscribe and take the baseline now, so a commit landing right after
    /// the subscribe call is reported rather than absorbed into it.
    fn subscribe(&self) {
        let mut state = self.lock();
        state.subscribed = true;
        state.seen.clear();
        poll_into(&mut state);
    }

    fn unsubscribe(&self) {
        let mut state = self.lock();
        state.subscribed = false;
        state.seen.clear();
    }

    /// Rescan the agent's claims; returns a notification when another branch
    /// committed a change to one of them since the last scan.
    fn poll(&self) -> Option<Value> {
        let mut state = self.lock();
        if !state.subscribed {
            return None;
        }
        let fresh = poll_into(&mut state);
        (!fresh.is_empty()).then(|| {
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/resources/updated",
                "params": {
                    "uri": CLAIMS_URI,
                    "title": "Another branch changed an entity you claimed",
                    "_meta": { "yonk/changed": fresh },
                },
            })
        })
    }
}

/// Scan every live claim of this agent and record its changes; returns the
/// ones not seen before (see [`absorb`]).
fn poll_into(state: &mut WatchState) -> Vec<Value> {
    let (Ok(board), Ok(agent)) = (board(), agent_id(None)) else {
        return Vec::new();
    };
    let now = claims::now_secs();
    let Ok(live) = board.who(None, now) else {
        return Vec::new();
    };
    let targets = own_targets(&live, &session_agents(&agent));
    let names: BTreeSet<String> = targets
        .iter()
        .map(|t| watch_key(&t.agent, &t.target))
        .collect();
    state.seen.retain(|t, _| names.contains(t));
    let mut fresh = Vec::new();
    for t in targets {
        let changes = committed_changes(&t.agent, &t.target, now);
        let key = watch_key(&t.agent, &t.target);
        fresh.extend(absorb(&mut state.seen, key, t.since, changes));
    }
    fresh
}

/// Record `changes` to the watched claim `key` in `seen`; returns the new
/// ones. On the claim's first scan, a change committed at or after `since`
/// (the claim time) is new too: it landed after the claim, even if before
/// this poll. A same-second commit is reported, since a duplicate notice is
/// cheaper than a missed one.
fn absorb(
    seen: &mut BTreeMap<String, BTreeSet<String>>,
    key: String,
    since: u64,
    changes: Vec<Change>,
) -> Vec<Value> {
    let first = !seen.contains_key(&key);
    let known = seen.entry(key).or_default();
    changes
        .into_iter()
        .filter_map(|c| {
            let new = known.insert(c.key);
            (new && (!first || c.time >= since)).then_some(c.value)
        })
        .collect()
}

/// Key of one watched claim in [`WatchState::seen`].
fn watch_key(agent: &str, target: &Target) -> String {
    format!("{agent}\n{target}")
}

/// The watcher interval: `$YONK_MCP_POLL_MS`, else [`DEFAULT_POLL_MS`].
fn poll_interval() -> Duration {
    let ms = std::env::var("YONK_MCP_POLL_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_POLL_MS)
        .max(MIN_POLL_MS);
    Duration::from_millis(ms)
}

/// Push notifications for `session` to `out` until the process exits.
fn spawn_watcher(session: Session, mut out: SharedOut, every: Duration) {
    std::thread::spawn(move || loop {
        std::thread::sleep(every);
        if let Some(note) = session.poll() {
            if write_message(&mut out, &note).is_err() {
                return; // stdout closed: the client is gone.
            }
        }
    });
}

/// Stdout shared by the request loop and the watcher. Each `write` holds the
/// lock for the whole buffer, and [`write_message`] writes a message in one
/// call, so lines never interleave.
#[derive(Clone)]
struct SharedOut(Arc<Mutex<std::io::Stdout>>);

impl Write for SharedOut {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut out = self.0.lock().unwrap_or_else(|e| e.into_inner());
        out.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).flush()
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_lines(input: &[u8]) -> Vec<Value> {
        let mut out = Vec::new();
        serve_session(input, &mut out, &registry(), &Session::default()).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn malformed_and_unknown_inputs_get_errors_not_panics() {
        let cases: &[(&str, Option<i64>)] = &[
            ("not json", Some(PARSE_ERROR)),
            ("[1,2]", Some(INVALID_REQUEST)),
            ("42", Some(INVALID_REQUEST)),
            (
                r#"{"jsonrpc":"1.0","id":2,"method":"ping"}"#,
                Some(INVALID_REQUEST),
            ),
            (r#"{"id":2,"method":"ping"}"#, Some(INVALID_REQUEST)),
            (r#"{"method":"notifications/initialized"}"#, None),
            (r#"{"jsonrpc":"2.0","id":1}"#, Some(INVALID_REQUEST)),
            (
                r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
                Some(INVALID_REQUEST),
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#,
                Some(METHOD_NOT_FOUND),
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#,
                Some(INVALID_PARAMS),
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"x"}}"#,
                Some(INVALID_PARAMS),
            ),
            (
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                None,
            ),
            (r#"{"jsonrpc":"2.0","method":"unknown/notification"}"#, None),
            (r#"{"jsonrpc":"2.0","id":1,"result":{}}"#, None),
            ("   ", None),
        ];
        for (input, want) in cases {
            let out = run_lines(input.as_bytes());
            match want {
                Some(code) => {
                    assert_eq!(out.len(), 1, "{input}");
                    assert_eq!(out[0]["error"]["code"], json!(code), "{input}");
                }
                None => assert!(out.is_empty(), "{input}: {out:?}"),
            }
        }
    }

    /// Found by `properties`: an envelope error used to echo any id.
    #[test]
    fn a_structured_id_is_answered_with_null() {
        for input in [
            r#"{"id":false,"method":"ping"}"#,
            r#"{"jsonrpc":"1.0","id":{},"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":[1]}"#,
            r#"{"jsonrpc":"2.0","id":true}"#,
            r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#,
        ] {
            let out = run_lines(input.as_bytes());
            assert_eq!(out.len(), 1, "{input}");
            assert_eq!(out[0].get("id"), Some(&Value::Null), "{input}");
            assert_eq!(out[0]["error"]["code"], json!(INVALID_REQUEST), "{input}");
        }
    }

    #[test]
    fn invalid_utf8_is_a_parse_error_and_the_server_keeps_going() {
        let out = run_lines(b"\xff\xfe\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["error"]["code"], json!(PARSE_ERROR));
        assert_eq!(out[1]["result"], json!({}));
    }

    #[test]
    fn ping_returns_empty_result() {
        let out = run_lines(br#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#);
        assert_eq!(out[0], json!({"jsonrpc":"2.0","id":"a","result":{}}));
    }

    #[test]
    fn v2_tools_reject_bad_arguments_without_running_anything() {
        let cases: &[(Handler, Value)] = &[
            (radar_tool, json!({})),
            (radar_tool, json!({"target": 3})),
            (conflicts_tool, json!({"paths": [1]})),
            (conflicts_tool, json!({"max_bytes": 0})),
            (resolve_tool, json!({})),
            (resolve_tool, json!({"target": "-x"})),
            (resolve_tool, json!({"target": "a.py::f"})),
            (
                resolve_tool,
                json!({"target": "a.py::f", "text": "x", "take": "ours"}),
            ),
            (resolve_tool, json!({"target": "a.py::f", "take": "mine"})),
        ];
        for (handler, args) in cases {
            assert!(handler(args).is_err(), "{args}");
        }
    }

    #[test]
    fn resources_need_the_claims_uri() {
        let session = Session::default();
        for params in [json!({}), json!({"uri": "yonk://other"}), json!({"uri": 1})] {
            for method in [
                "resources/read",
                "resources/subscribe",
                "resources/unsubscribe",
            ] {
                let err = dispatch(method, &params, &[], &session).unwrap_err();
                assert_eq!(err.0, INVALID_PARAMS, "{method} {params}");
            }
        }
        let list = dispatch("resources/list", &Value::Null, &[], &session).unwrap();
        assert_eq!(list["resources"][0]["uri"], CLAIMS_URI);
        assert!(
            session.poll().is_none(),
            "nothing is pushed before a subscribe"
        );
    }

    fn change(key: &str, time: u64) -> Change {
        Change {
            key: key.to_string(),
            time,
            value: json!(key),
        }
    }

    /// Bead yonk-8w6o: a claim's baseline is its claim time, so a commit that
    /// lands after the claim but before the watcher's first scan is pushed.
    #[test]
    fn first_scan_of_a_claim_pushes_changes_committed_after_the_claim() {
        let mut seen = BTreeMap::new();
        // First scan: before the claim (9) is absorbed; at (10) and after are new.
        let fresh = absorb(
            &mut seen,
            "k".into(),
            10,
            vec![change("old", 9), change("same", 10), change("new", 11)],
        );
        assert_eq!(fresh, vec![json!("same"), json!("new")]);
        // Later scans push only unseen keys, whatever their time.
        let fresh = absorb(
            &mut seen,
            "k".into(),
            10,
            vec![change("old", 9), change("new", 11), change("rebased", 5)],
        );
        assert_eq!(fresh, vec![json!("rebased")]);
        // Another claim's first scan has its own baseline.
        let fresh = absorb(&mut seen, "k2".into(), 100, vec![change("old", 9)]);
        assert!(fresh.is_empty());
        assert!(seen["k2"].contains("old"), "absorbed into the baseline");
    }

    #[test]
    fn own_targets_dedupe_and_keep_the_earliest_claim_time() {
        let claim = |agent: &str, symbol: &str, created_at: u64| Claim {
            agent: agent.to_string(),
            branch: "b".to_string(),
            path: "a.py".to_string(),
            symbol: Some(symbol.to_string()),
            intent: Intent::default(),
            created_at,
            ttl_secs: 60,
        };
        let live = [
            claim("me", "f", 20),
            claim("other", "f", 1),
            claim("me", "g", 30),
            claim("me", "f", 10),
        ];
        let agents = BTreeSet::from(["me".to_string()]);
        let got: Vec<(String, u64)> = own_targets(&live, &agents)
            .into_iter()
            .map(|t| (t.target.to_string(), t.since))
            .collect();
        assert_eq!(
            got,
            vec![("a.py::f".to_string(), 10), ("a.py::g".to_string(), 30)]
        );
    }

    /// Tool definitions are loaded into every agent session: keep the whole
    /// `tools/list` result under 3,000 bytes and every description one short
    /// sentence. Details live in `docs/mcp.md` and in the tools' errors.
    #[test]
    fn tools_list_fits_the_footprint_budget() {
        let tools = registry();
        let list = dispatch("tools/list", &Value::Null, &tools, &Session::default()).unwrap();
        let bytes = serde_json::to_string(&list).unwrap().len();
        let sizes: Vec<String> = tools
            .iter()
            .map(|t| {
                let schema = (t.input_schema)().to_string().len();
                format!("{} {}+{schema}", t.name, t.description.len())
            })
            .collect();
        assert!(
            bytes < 3_000,
            "tools/list is {bytes} bytes, budget 3,000 (name description+schema: {sizes:?})"
        );
        // `yonk_version` is unlisted (the version is in `serverInfo`) but
        // still callable, which frees its ~100 bytes for the heads-up tool; `remote` (claim, who),
        // `threshold` (similar) and `dry_run` (refactor) are likewise callable but unlisted.
        let names: Vec<&str> = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(!names.contains(&"yonk_version"), "{names:?}");
        assert_eq!(names.len(), tools.len() - UNLISTED.len());
        let call = dispatch(
            "tools/call",
            &json!({"name": "yonk_version"}),
            &tools,
            &Session::default(),
        )
        .unwrap();
        assert_eq!(call["content"][0]["text"], env!("CARGO_PKG_VERSION"));
        // Every tool listed today stays under 200 characters; a new one (the
        // heads-up tool) may take up to 300.
        const SHORT: &[&str] = &[
            "claim",
            "who",
            "radar",
            "conflicts",
            "resolve",
            "yonk_version",
            "yonk_outline",
            "yonk_show",
            "yonk_blame",
            "refactor",
            "yonk_edit",
            "similar",
        ];
        for t in &tools {
            let cap = if SHORT.contains(&t.name) { 200 } else { 300 };
            assert!(
                t.description.chars().count() < cap,
                "{}: description over {cap} characters: {}",
                t.name,
                t.description
            );
            assert!(!t.description.is_empty(), "{}", t.name);
        }
        // Each listed argument is a bare type, at most a few words.
        for t in &tools {
            let schema = (t.input_schema)();
            for (arg, prop) in schema["properties"].as_object().unwrap() {
                let words = prop["description"]
                    .as_str()
                    .map_or(0, |d| d.split_whitespace().count());
                assert!(words <= 5, "{}.{arg}: {prop}", t.name);
            }
        }
    }
}

/// The request loop answers every request exactly once, in order, with valid
/// JSON-RPC, whatever else is on the wire. No line here reaches git or a child
/// process: tools are called only with arguments they reject, and
/// `yonk://claims` is never read.
#[cfg(test)]
mod properties {
    use std::cell::Cell;
    use std::io::BufReader;

    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::{select, Index};
    use proptest::strategy::Union;
    use proptest::test_runner::{RngSeed, TestRunner};

    use super::*;

    type Check = std::result::Result<(), TestCaseError>;

    /// 256 cases unless `PROPTEST_CASES` is set, which may also lower it.
    fn config() -> ProptestConfig {
        let env = ProptestConfig::default();
        ProptestConfig {
            cases: if std::env::var_os("PROPTEST_CASES").is_some() {
                env.cases
            } else {
                256
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// Runs the property, then checks that each counter reached its minimum.
    /// Minimums are for 256 cases and scale with the case count; a run of
    /// fewer than 128 is too small to judge.
    fn check<S: Strategy>(
        strategy: S,
        reach: &[(&str, &Cell<u32>, u32)],
        test: impl Fn(S::Value) -> Check,
    ) {
        let config = config();
        let cases = config.cases;
        if let Err(e) = TestRunner::new(config).run(&strategy, test) {
            panic!("{e}");
        }
        for (what, seen, min) in reach {
            let seen = seen.get();
            println!("{what}: {seen} in {cases} cases");
            assert!(
                cases < 128 || u64::from(seen) * 256 >= u64::from(*min) * u64::from(cases),
                "{what}: only {seen} in {cases} cases, want {min} per 256"
            );
        }
    }

    fn count(c: &Cell<u32>, hit: bool) {
        c.set(c.get() + u32::from(hit));
    }

    // ---------------------------------------------------------- generator

    /// The answer a line must get, fixed when the line is built.
    #[derive(Debug, Clone)]
    enum Want {
        Nothing,
        /// Error with this id and code.
        Error(Value, i64),
        /// Result with this id.
        Success(Value),
        /// The empty result of a `ping` with this id.
        Pong(Value),
        /// Result with this id, `isError: true` and this fragment in its text.
        ToolError(Value, &'static str),
    }

    /// Kinds of line, with the least number expected in 256 cases (about half
    /// of what the fixed seed gives).
    const KINDS: [(&str, u32); 12] = [
        ("valid request", 100),
        ("unknown method", 100),
        ("notification", 100),
        ("client response", 100),
        ("bad envelope", 100),
        ("bad id", 100),
        ("bad params", 100),
        ("rejected tool arguments", 215),
        ("not JSON", 215),
        ("nested params", 100),
        ("not an object", 100),
        ("blank", 100),
    ];

    #[derive(Debug, Clone, Copy)]
    enum Kind {
        Valid,
        UnknownMethod,
        Notification,
        ClientResponse,
        BadEnvelope,
        BadId,
        BadParams,
        RejectedArgs,
        NotJson,
        Nested,
        NotAnObject,
        Blank,
    }

    #[derive(Clone)]
    struct Line {
        bytes: Vec<u8>,
        want: Want,
        kind: Kind,
    }

    /// Shows the line as text, so a shrunk case can be read.
    impl std::fmt::Debug for Line {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let text = String::from_utf8_lossy(&self.bytes);
            write!(f, "{:?} {text:?} wants {:?}", self.kind, self.want)
        }
    }

    fn line(kind: Kind, bytes: impl Into<Vec<u8>>, want: Want) -> Line {
        let bytes = bytes.into();
        assert!(!bytes.contains(&b'\n'), "one line only: {bytes:?}");
        Line { bytes, want, kind }
    }

    /// Tool calls refused while reading the arguments, before any git or child
    /// process: tool, arguments, a fragment of the error that proves it.
    /// Accepted arguments (`{}` for `who`, say) must never be listed.
    fn rejected_calls() -> Vec<(&'static str, Value, &'static str)> {
        vec![
            ("claim", json!({"targets": 3}), "`targets`"),
            ("claim", json!({"release": "y"}), "`release`"),
            ("claim", json!({"ttl": []}), "`ttl`"),
            ("claim", json!({"intent": "nope"}), "intent"),
            ("claim", json!({"remote": 5}), "`remote`"),
            ("who", json!({"target": 1}), "`target`"),
            ("who", json!({"intent": "read"}), "needs a `target`"),
            ("who", json!({"sync": 1}), "`sync`"),
            ("radar", json!({}), "`target`"),
            ("conflicts", json!({"paths": [1]}), "`paths`"),
            ("conflicts", json!({"max_bytes": 0}), "`max_bytes`"),
            ("resolve", json!({}), "`target`"),
            ("resolve", json!({"target": "a.py::f"}), "`take`"),
            (
                "resolve",
                json!({"target": "a.py::f", "take": "mine"}),
                "`take`",
            ),
            ("yonk_outline", json!({"paths": []}), "`paths`"),
            ("yonk_show", json!({}), "`target`"),
            (
                "yonk_blame",
                json!({"target": "a::f", "limit": 0}),
                "`limit`",
            ),
            ("refactor", json!(5), "must be an object"),
            ("refactor", json!({"op": "nope"}), "invalid refactor"),
            (
                "yonk_edit",
                json!({"target": "a::f", "op": "move"}),
                "unknown op",
            ),
            ("similar", json!({"threshold": 2}), "`threshold`"),
            ("similar", json!({"code": "x"}), "`path`"),
            ("headsup", json!({"peek": 1}), "`peek`"),
            ("headsup", json!({"impact": 1}), "`impact`"),
            ("can_i_land", json!({"run_tests": "no"}), "run_tests"),
            ("queue", json!({"pr": 0}), "`pr`"),
        ]
    }

    /// Ids that must come back unchanged. Left out: integers above `u64::MAX`
    /// and arbitrary floats, which `serde_json` may round while parsing.
    fn id() -> impl Strategy<Value = Value> {
        prop_oneof![
            any::<i64>().prop_map(|n| json!(n)),
            any::<u64>().prop_map(|n| json!(n)),
            any::<String>().prop_map(|s| json!(s)),
            "[\"\\\\\n\r\t{}]{0,4}".prop_map(|s| json!(s)),
            any::<i16>().prop_map(|n| json!(f64::from(n) / 2.0)),
        ]
    }

    /// Any JSON value without deep nesting.
    fn junk() -> impl Strategy<Value = Value> {
        prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(|b| json!(b)),
            any::<i64>().prop_map(|n| json!(n)),
            any::<String>().prop_map(|s| json!(s)),
            vec(any::<i32>(), 0..4).prop_map(|v| json!(v)),
            (any::<String>(), any::<i32>()).prop_map(|(k, v)| json!({ k: v })),
        ]
    }

    /// A message with the given members; `None` leaves the member out.
    fn message(members: [(&str, Option<Value>); 4]) -> String {
        Value::Object(
            members
                .into_iter()
                .filter_map(|(k, v)| Some((k.to_string(), v?)))
                .collect(),
        )
        .to_string()
    }

    fn request(id: Option<Value>, method: &str, params: Option<Value>) -> String {
        message([
            ("jsonrpc", Some(json!("2.0"))),
            ("id", id),
            ("method", Some(json!(method))),
            ("params", params),
        ])
    }

    fn valid() -> impl Strategy<Value = Line> {
        let version = prop_oneof![
            select(SUPPORTED_VERSIONS).prop_map(|v| json!(v)),
            Just(json!("1999-01-01")),
            junk(),
        ];
        let params = prop_oneof![
            Just(None),
            junk().prop_map(Some),
            version.prop_map(|v| Some(json!({ "protocolVersion": v }))),
        ];
        let method = select(vec![
            "initialize",
            "ping",
            "tools/list",
            "resources/list",
            "resources/templates/list",
        ]);
        (id(), method, params).prop_map(|(id, method, params)| {
            let want = if method == "ping" {
                Want::Pong(id.clone())
            } else {
                Want::Success(id.clone())
            };
            line(Kind::Valid, request(Some(id), method, params), want)
        })
    }

    fn unknown_method() -> impl Strategy<Value = Line> {
        (id(), any::<String>(), junk()).prop_map(|(id, name, params)| {
            line(
                Kind::UnknownMethod,
                request(Some(id.clone()), &format!("x/{name}"), Some(params)),
                Want::Error(id, METHOD_NOT_FOUND),
            )
        })
    }

    fn notification() -> impl Strategy<Value = Line> {
        let call = select(rejected_calls()).prop_map(|(name, args, _)| {
            request(
                None,
                "tools/call",
                Some(json!({ "name": name, "arguments": args })),
            )
        });
        let method = select(vec![
            "notifications/initialized",
            "notifications/cancelled",
            "initialize",
            "ping",
            "tools/list",
            "nope",
        ]);
        prop_oneof![
            call,
            (method, junk()).prop_map(|(m, p)| request(None, m, Some(p))),
            // Even a malformed message is a notification when it has no id.
            junk().prop_map(|p| json!({ "method": "ping", "params": p }).to_string()),
            Just(json!({ "jsonrpc": "2.0" }).to_string()),
        ]
        .prop_map(|text| line(Kind::Notification, text, Want::Nothing))
    }

    fn client_response() -> impl Strategy<Value = Line> {
        (id(), select(vec!["result", "error"]), junk()).prop_map(|(id, key, value)| {
            let text = json!({ "jsonrpc": "2.0", "id": id, key: value }).to_string();
            line(Kind::ClientResponse, text, Want::Nothing)
        })
    }

    /// `jsonrpc` and `method`, at least one of them missing or wrong.
    fn bad_members() -> impl Strategy<Value = (Option<Value>, Option<Value>)> {
        let not_a_string = || {
            prop_oneof![
                Just(None),
                junk()
                    .prop_filter("a string", |v| !v.is_string())
                    .prop_map(Some),
            ]
        };
        prop_oneof![
            (
                prop_oneof![not_a_string(), Just(Some(json!("1.0")))],
                Just(Some(json!("ping"))),
            ),
            (Just(Some(json!("2.0"))), not_a_string()),
            (not_a_string(), not_a_string()),
        ]
    }

    fn bad_envelope() -> impl Strategy<Value = Line> {
        (id(), bad_members()).prop_map(|(id, (jsonrpc, method))| {
            let text = message([
                ("jsonrpc", jsonrpc),
                ("id", Some(id.clone())),
                ("method", method),
                ("params", None),
            ]);
            line(Kind::BadEnvelope, text, Want::Error(id, INVALID_REQUEST))
        })
    }

    /// An id that is not a string or a number can't be echoed: answered with
    /// id null, whether or not the rest of the message is valid.
    fn bad_id() -> impl Strategy<Value = Line> {
        let good = Just((Some(json!("2.0")), Some(json!("ping"))));
        let id = junk().prop_filter("a valid id", |v| !v.is_string() && !v.is_number());
        (id, prop_oneof![good, bad_members()]).prop_map(|(id, (jsonrpc, method))| {
            let text = message([
                ("jsonrpc", jsonrpc),
                ("id", Some(id)),
                ("method", method),
                ("params", None),
            ]);
            line(Kind::BadId, text, Want::Error(Value::Null, INVALID_REQUEST))
        })
    }

    fn bad_params() -> impl Strategy<Value = Line> {
        // A missing, non-string or unknown value for a required string.
        let member = |key: &'static str| {
            prop_oneof![
                Just(None),
                Just(Some(json!({}))),
                junk()
                    .prop_filter("a string", |v| !v.is_string())
                    .prop_map(move |v| Some(json!({ key: v }))),
                any::<String>().prop_map(move |s| Some(json!({ key: format!("x/{s}") }))),
                any::<i64>().prop_map(|n| Some(json!(n))),
                vec(any::<i32>(), 0..3).prop_map(|v| Some(json!(v))),
            ]
        };
        let resource = select(vec![
            "resources/read",
            "resources/subscribe",
            "resources/unsubscribe",
        ]);
        let call = prop_oneof![
            (Just("tools/call"), member("name")),
            (resource, member("uri")),
        ];
        (id(), call).prop_map(|(id, (method, params))| {
            line(
                Kind::BadParams,
                request(Some(id.clone()), method, params),
                Want::Error(id, INVALID_PARAMS),
            )
        })
    }

    fn rejected_args() -> impl Strategy<Value = Line> {
        (id(), select(rejected_calls())).prop_map(|(id, (name, args, fragment))| {
            let params = json!({ "name": name, "arguments": args });
            line(
                Kind::RejectedArgs,
                request(Some(id.clone()), "tools/call", Some(params)),
                Want::ToolError(id, fragment),
            )
        })
    }

    /// `depth` nested arrays, or objects, around nothing or a number.
    fn nested(depth: usize, objects: bool) -> String {
        if objects {
            format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth))
        } else {
            format!("{}{}", "[".repeat(depth), "]".repeat(depth))
        }
    }

    fn nested_ping(id: &Value, depth: usize, objects: bool) -> String {
        let params = nested(depth, objects);
        format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping","params":{params}}}"#)
    }

    fn not_json() -> impl Strategy<Value = Line> {
        let truncated = (id(), junk(), any::<Index>()).prop_map(|(id, params, at)| {
            let mut bytes = request(Some(id), "ping", Some(params)).into_bytes();
            bytes.truncate(1 + at.index(bytes.len() - 2));
            bytes
        });
        let garbage = (select(b"},x\xff\0".to_vec()), vec(any::<u8>(), 0..40)).prop_map(
            |(first, mut rest)| {
                rest.retain(|b| *b != b'\n');
                rest.insert(0, first);
                rest
            },
        );
        let invalid_utf8 = (any::<i64>(), 0..=4usize).prop_map(|(id, at)| {
            let mut bytes = request(Some(json!(id)), "ping", None).into_bytes();
            let start = bytes.windows(4).position(|w| w == b"ping").unwrap();
            bytes.insert(start + at, 0xff);
            bytes
        });
        let too_deep = prop_oneof![
            (200..5000usize).prop_map(|n| "[".repeat(n)),
            (200..5000usize).prop_map(|n| nested(n, false)),
            (id(), any::<bool>()).prop_map(|(id, objects)| nested_ping(&id, 200, objects)),
        ]
        .prop_map(String::into_bytes);
        prop_oneof![truncated, garbage, invalid_utf8, too_deep]
            .prop_map(|bytes| line(Kind::NotJson, bytes, Want::Error(Value::Null, PARSE_ERROR)))
    }

    fn nested_params() -> impl Strategy<Value = Line> {
        (id(), 1..=100usize, any::<bool>()).prop_map(|(id, depth, objects)| {
            line(
                Kind::Nested,
                nested_ping(&id, depth, objects),
                Want::Pong(id),
            )
        })
    }

    fn not_an_object() -> impl Strategy<Value = Line> {
        prop_oneof![
            (1..=100usize).prop_map(|depth| nested(depth, false)),
            // A batch, which this protocol revision dropped.
            id().prop_map(|id| format!("[{}]", request(Some(id), "ping", None))),
            junk()
                .prop_filter("an object", |v| !v.is_object())
                .prop_map(|v| v.to_string()),
        ]
        .prop_map(|text| {
            line(
                Kind::NotAnObject,
                text,
                Want::Error(Value::Null, INVALID_REQUEST),
            )
        })
    }

    fn blank() -> impl Strategy<Value = Line> {
        vec(select(b" \t\r\x0c".to_vec()), 0..6)
            .prop_map(|bytes| line(Kind::Blank, bytes, Want::Nothing))
    }

    fn any_line() -> impl Strategy<Value = Line> {
        // Not `prop_oneof!`, which takes at most ten weighted arms.
        Union::new_weighted(vec![
            (1, valid().boxed()),
            (1, unknown_method().boxed()),
            (1, notification().boxed()),
            (1, client_response().boxed()),
            (1, bad_envelope().boxed()),
            (1, bad_id().boxed()),
            (1, bad_params().boxed()),
            (2, rejected_args().boxed()),
            (2, not_json().boxed()),
            (1, nested_params().boxed()),
            (1, not_an_object().boxed()),
            (1, blank().boxed()),
        ])
    }

    // ------------------------------------------------------------- checks

    /// Runs one session over `input`, read `capacity` bytes at a time, and
    /// returns its answers after checking that each is a JSON-RPC response.
    fn serve(input: &[u8], capacity: usize) -> std::result::Result<Vec<Value>, TestCaseError> {
        let mut out = Vec::new();
        let reader = BufReader::with_capacity(capacity, input);
        let served = serve_session(reader, &mut out, &registry(), &Session::default());
        prop_assert!(served.is_ok(), "the loop ended early: {served:?}");
        let text = String::from_utf8(out)
            .map_err(|e| TestCaseError::fail(format!("output is not UTF-8: {e}")))?;
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let Some(body) = text.strip_suffix('\n') else {
            return Err(TestCaseError::fail(format!("unfinished line: {text:?}")));
        };
        let mut answers = Vec::new();
        // Not `lines()`, which would hide a stray `\r`.
        for l in body.split('\n') {
            let answer: Value = serde_json::from_str(l)
                .map_err(|e| TestCaseError::fail(format!("not one JSON value: {e}: {l:?}")))?;
            well_formed(&answer)?;
            answers.push(answer);
        }
        Ok(answers)
    }

    fn well_formed(answer: &Value) -> Check {
        let Some(obj) = answer.as_object() else {
            return Err(TestCaseError::fail(format!("not an object: {answer}")));
        };
        prop_assert_eq!(obj.get("jsonrpc"), Some(&json!("2.0")), "{}", answer);
        prop_assert!(
            matches!(
                obj.get("id"),
                Some(Value::String(_) | Value::Number(_) | Value::Null)
            ),
            "bad or missing id: {answer}"
        );
        prop_assert!(
            obj.contains_key("result") != obj.contains_key("error"),
            "want exactly one of result and error: {answer}"
        );
        if let Some(error) = obj.get("error") {
            prop_assert!(
                error["code"].is_i64() && error["message"].is_string(),
                "bad error object: {answer}"
            );
        }
        Ok(())
    }

    fn matches_want(answer: &Value, want: &Want) -> Check {
        let id = match want {
            Want::Nothing => return Err(TestCaseError::fail(format!("unexpected: {answer}"))),
            Want::Error(id, _) | Want::Success(id) | Want::Pong(id) | Want::ToolError(id, _) => id,
        };
        prop_assert_eq!(&answer["id"], id, "{:?}: {}", want, answer);
        match want {
            Want::Nothing => {}
            Want::Error(_, code) => {
                prop_assert_eq!(&answer["error"]["code"], &json!(code), "{}", answer);
            }
            Want::Success(_) => {
                prop_assert!(answer["result"].is_object(), "{want:?}: {answer}");
            }
            Want::Pong(_) => {
                prop_assert_eq!(answer.get("result"), Some(&json!({})), "{}", answer);
            }
            Want::ToolError(_, fragment) => {
                let result = &answer["result"];
                let text = result["content"][0]["text"].as_str().unwrap_or_default();
                prop_assert!(
                    result["isError"] == json!(true) && text.contains(fragment),
                    "want a tool error with {fragment:?}: {answer}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn every_request_is_answered_once_in_order() {
        let seen: [Cell<u32>; KINDS.len()] = Default::default();
        let reach: Vec<_> = KINDS
            .iter()
            .zip(&seen)
            .map(|((what, min), cell)| (*what, cell, *min))
            .collect();
        let session = (
            vec((any_line(), any::<bool>()), 1..24),
            any::<bool>(),
            1..64usize,
        );
        check(session, &reach, |(lines, final_newline, capacity)| {
            let mut input = Vec::new();
            let mut wants = Vec::new();
            for (i, (l, crlf)) in lines.iter().enumerate() {
                let end: &[u8] = if *crlf { b"\r\n" } else { b"\n" };
                input.extend_from_slice(&l.bytes);
                input.extend_from_slice(end);
                wants.push(l.want.clone());
                // Whatever the line was, a ping right after it is answered.
                let id = json!(format!("after-{i}"));
                input.extend_from_slice(request(Some(id.clone()), "ping", None).as_bytes());
                if i + 1 < lines.len() || final_newline {
                    input.extend_from_slice(end);
                }
                wants.push(Want::Pong(id));
            }
            wants.retain(|w| !matches!(w, Want::Nothing));

            let answers = serve(&input, capacity)?;
            for (answer, want) in answers.iter().zip(&wants) {
                matches_want(answer, want)?;
            }
            prop_assert_eq!(answers.len(), wants.len(), "number of answers");
            for (l, _) in &lines {
                count(&seen[l.kind as usize], true);
            }
            Ok(())
        });
    }

    #[derive(Debug, Clone)]
    enum Edit {
        Flip(Index, u8),
        Insert(Index, u8),
        Delete(Index),
    }

    /// Bytes no model predicts: damaged `ping` and `initialize` requests (so
    /// no tool is in reach) or plain noise, which may contain newlines.
    fn damaged() -> impl Strategy<Value = Vec<u8>> {
        let edit = prop_oneof![
            (any::<Index>(), 1..=255u8).prop_map(|(at, mask)| Edit::Flip(at, mask)),
            (any::<Index>(), any::<u8>()).prop_map(|(at, b)| Edit::Insert(at, b)),
            any::<Index>().prop_map(Edit::Delete),
        ];
        let method = select(vec!["ping", "initialize"]);
        // Half get a single edit, which more often leaves valid JSON.
        let edits = prop_oneof![vec(edit.clone(), 1), vec(edit, 1..=8)];
        let mutated = (id(), method, edits).prop_map(|(id, method, edits)| {
            let params = json!({ "protocolVersion": PROTOCOL_VERSION });
            let mut bytes = request(Some(id), method, Some(params)).into_bytes();
            for edit in edits {
                match edit {
                    Edit::Flip(at, mask) => {
                        let at = at.index(bytes.len());
                        bytes[at] ^= mask;
                    }
                    Edit::Insert(at, b) => bytes.insert(at.index(bytes.len() + 1), b),
                    Edit::Delete(at) => {
                        bytes.remove(at.index(bytes.len()));
                    }
                }
            }
            bytes
        });
        prop_oneof![4 => mutated, 1 => vec(any::<u8>(), 0..200)]
    }

    #[test]
    fn mutated_bytes_never_break_the_loop() {
        let (results, errors) = (Cell::new(0), Cell::new(0));
        let reach = [
            ("damaged but still answered with a result", &results, 15),
            ("damaged and answered with an error", &errors, 110),
        ];
        check((damaged(), 1..64usize), &reach, |(mut input, capacity)| {
            input.push(b'\n');
            input.extend_from_slice(request(Some(json!("sentinel")), "ping", None).as_bytes());
            input.push(b'\n');
            let requests = input
                .split(|b| *b == b'\n')
                .filter(|l| !l.iter().all(u8::is_ascii_whitespace))
                .count();

            let answers = serve(&input, capacity)?;
            prop_assert!(
                answers.len() <= requests,
                "{} answers to {requests} lines",
                answers.len()
            );
            let Some((last, rest)) = answers.split_last() else {
                return Err(TestCaseError::fail("the last ping got no answer"));
            };
            matches_want(last, &Want::Pong(json!("sentinel")))?;
            count(&results, rest.iter().any(|a| a.get("result").is_some()));
            count(&errors, rest.iter().any(|a| a.get("error").is_some()));
            Ok(())
        });
    }

    /// A new tool needs a row in `rejected_calls`, or the property misses it.
    #[test]
    fn every_tool_has_a_rejected_call() {
        let covered: BTreeSet<&str> = rejected_calls().iter().map(|(name, ..)| *name).collect();
        let tools: BTreeSet<&str> = registry()
            .iter()
            .map(|t| t.name)
            // Takes no arguments, so it rejects none.
            .filter(|name| *name != "yonk_version")
            .collect();
        assert_eq!(covered, tools);
    }
}
