//! `yonk who --from-hook`: per-edit radar for Claude Code. Bead yonk-jac5.
//!
//! Reads a Claude Code `PreToolUse` payload on stdin (`tool_input.file_path`,
//! or `tool_input.notebook_path` for `NotebookEdit`; relative paths resolve
//! against the payload's `cwd`) and looks up the live claims on that file
//! held by *other* agents. When there are some, it prints the hook's JSON
//! output with the claims in `hookSpecificOutput.additionalContext`, so
//! Claude reads them before the edit runs, and a one-line `systemMessage`
//! for the user. The edit is never blocked and no permission decision is
//! made: the claims are a heads-up (Yonk merges edits to different functions
//! of one file cleanly).
//!
//! Silent by design: no claims by others, a malformed payload, a file outside
//! any git repository or a board error all print nothing and exit 0, so the
//! hook never gets in an agent's way.
//!
//! "Other agents" means every agent id but this one, resolved as
//! `yonk claim --auto` resolves it (`$YONK_AGENT_ID`, else `$YONK_AGENT`,
//! else the worktree path), so the claims the auto-claim hook makes for this
//! agent never warn it about itself.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::claims::{self, Claim, Target};
use yonk_core::claims_sync::{self, SyncOptions};

use crate::autoclaim::{agent_id, Repo};
use crate::claims_cmd::WhoArgs;

/// Hook payloads are a few KB; anything past this is not a payload.
const MAX_PAYLOAD: u64 = 16 * 1024 * 1024;

#[derive(Args, Debug, Default)]
pub struct HookArgs {
    /// Read a Claude Code PreToolUse hook payload (JSON) on stdin and report
    /// other agents' live claims on the file about to be edited, as hook
    /// output for Claude. Prints nothing when there are none; always exits 0.
    #[arg(long, conflicts_with_all = ["target", "json"])]
    pub from_hook: bool,
}

pub fn run(args: &WhoArgs) -> ExitCode {
    let mut input = Vec::new();
    if std::io::stdin()
        .take(MAX_PAYLOAD)
        .read_to_end(&mut input)
        .is_ok()
    {
        // Silent by design: a pre-edit hook must never disturb the agent.
        if let Ok(Some(out)) = from_hook(&input, args) {
            println!("{out}");
        }
    }
    ExitCode::SUCCESS
}

/// The hook output for `input`, or `None` when no other agent holds a live
/// claim on the edited file.
fn from_hook(input: &[u8], args: &WhoArgs) -> Result<Option<Value>> {
    let file = hook_file(input).context("no file in the hook payload")?;
    let (repo, rel) = locate(&file)?;
    let me = agent_id(None, &repo.top);
    let target = Target {
        path: rel.clone(),
        symbol: None,
    };
    let now = claims::now_secs();
    let board = repo.board();
    let live = if args.sync.sync || args.sync.remote.is_some() {
        let remote = args
            .sync
            .remote
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or(crate::claim_board::DEFAULT_REMOTE);
        let opts = SyncOptions::new(repo.top.clone(), remote.to_string());
        claims_sync::who_synced(&board, &opts, Some(&target), now)?.claims
    } else {
        board.who(Some(&target), now)?
    };
    let others: Vec<&Claim> = live.iter().filter(|c| c.agent != me).collect();
    Ok(render(&rel, &others, now))
}

/// The worktree holding `file` and its repo-relative path (`/` separators).
/// A `Write` may create the file in directories that do not exist yet, so the
/// repository is found from the nearest existing ancestor directory.
pub(crate) fn locate(file: &Path) -> Result<(Repo, String)> {
    let mut dir = file.parent().context("not a file path")?;
    let mut missing = Vec::new();
    while !dir.is_dir() {
        missing.push(dir.file_name().context("no existing directory")?);
        dir = dir.parent().context("no existing directory")?;
    }
    let repo = Repo::open(dir)?;
    if missing.is_empty() {
        let rel = repo.relative(file)?;
        return Ok((repo, rel));
    }
    // `relative` needs an existing directory: resolve a stand-in file in the
    // nearest existing one, then append the missing directories.
    let name = file.file_name().context("not a file path")?;
    let base = repo.relative(&dir.join(name))?;
    let (prefix, _) = base.rsplit_once('/').unwrap_or(("", &base));
    let mut parts: Vec<String> = Vec::new();
    if !prefix.is_empty() {
        parts.push(prefix.to_string());
    }
    for m in missing.iter().rev() {
        let m = m.to_str().context("path is not UTF-8")?;
        if m == ".." || m == "." {
            bail!("unnormalized path: {}", file.display());
        }
        parts.push(m.to_string());
    }
    parts.push(name.to_string_lossy().into_owned());
    Ok((repo, parts.join("/")))
}

/// The `PreToolUse` hook output naming `others`' claims on `rel`.
fn render(rel: &str, others: &[&Claim], now: u64) -> Option<Value> {
    if others.is_empty() {
        return None;
    }
    let mut context = format!("Yonk: other agents hold live claims on {rel}:\n");
    for c in others {
        context.push_str("- ");
        context.push_str(&crate::claims_cmd::describe(c, now));
        context.push('\n');
    }
    context.push_str(
        "If your edit changes a claimed function, coordinate with its owner first \
         (`yonk who` shows the board); edits to other functions merge cleanly.",
    );
    let n = others.len();
    let system = format!(
        "yonk: {n} live claim{} by other agents on {rel}",
        if n == 1 { "" } else { "s" }
    );
    Some(json!({
        "systemMessage": system,
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "additionalContext": context,
        }
    }))
}

/// The absolute path a `PreToolUse` payload's tool is about to change:
/// `tool_input.file_path`, else `tool_input.notebook_path`, resolved against
/// the payload's `cwd` (else the process's) when relative.
pub(crate) fn hook_file(input: &[u8]) -> Option<PathBuf> {
    let v: Value = serde_json::from_slice(input).ok()?;
    let tool_input = v.get("tool_input")?;
    let path = ["file_path", "notebook_path"]
        .iter()
        .find_map(|k| tool_input.get(k).and_then(Value::as_str))
        .filter(|p| !p.is_empty())?;
    let path = PathBuf::from(path);
    if path.is_absolute() {
        return Some(path);
    }
    let base = match v
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
    {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir().ok()?,
    };
    Some(base.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_file_reads_the_edited_path() {
        let abs = if cfg!(windows) {
            r"C:\r\a.ts"
        } else {
            "/r/a.ts"
        };
        let cwd = if cfg!(windows) { r"C:\r" } else { "/r" };
        let cases: Vec<(String, Option<PathBuf>)> = vec![
            (
                json!({ "tool_input": { "file_path": abs } }).to_string(),
                Some(PathBuf::from(abs)),
            ),
            (
                json!({ "cwd": cwd, "tool_input": { "file_path": "src/a.py" } }).to_string(),
                Some(PathBuf::from(cwd).join("src/a.py")),
            ),
            (
                json!({ "cwd": cwd, "tool_input": { "notebook_path": "n.ipynb" } }).to_string(),
                Some(PathBuf::from(cwd).join("n.ipynb")),
            ),
            (
                json!({ "tool_input": { "file_path": "" } }).to_string(),
                None,
            ),
            (
                json!({ "tool_input": { "command": "ls" } }).to_string(),
                None,
            ),
            (
                json!({ "tool_input": { "file_path": 3 } }).to_string(),
                None,
            ),
            (json!([1, 2]).to_string(), None),
            ("not json".to_owned(), None),
            (String::new(), None),
        ];
        for (input, want) in cases {
            assert_eq!(hook_file(input.as_bytes()), want, "{input}");
        }
    }

    #[test]
    fn render_is_none_without_others_and_names_each_claim() {
        assert_eq!(render("a.ts", &[], 0), None);
        let claim = Claim {
            agent: "agent-b".into(),
            branch: "feat/x".into(),
            path: "a.ts".into(),
            symbol: Some("login".into()),
            intent: yonk_core::claims::Intent::default(),
            created_at: 0,
            ttl_secs: 600,
        };
        let out = render("a.ts", &[&claim], 0).expect("output");
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert!(out["hookSpecificOutput"]
            .get("permissionDecision")
            .is_none());
        let ctx = out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(ctx.contains("a.ts::login  agent-b on feat/x"), "{ctx}");
        assert_eq!(
            out["systemMessage"],
            "yonk: 1 live claim by other agents on a.ts"
        );
    }
}
