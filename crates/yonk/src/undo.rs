//! `yonk undo [N|--list]`: put the repository back the way it was before the
//! last Yonk command that changed it (bead yonk-5ns.8).
//!
//! `sync`, `land`, `save`, `resolve` and `setup` record an op first
//! ([`record_before`], called from `main`): HEAD, the branch, the index and
//! a snapshot of the dirty tree, the conflict packets and the merge's
//! cross-file record (`.git/yonk/merge-run`) under `refs/yonk/oplog/` (see
//! [`yonk_core::oplog`]). `yonk undo` prints what it will change, then
//! restores the state before the last op; `yonk undo 3` the state before the
//! third most recent one. The undo is recorded too, so a second `yonk undo`
//! redoes. `--dry-run` prints the plan and changes nothing; `--list` shows
//! the log (the last 50 ops). Pushes, git config and stashes are not undone.
//! `--json` prints one `yonk/undo` document instead (bead yonk-p0g8; schema
//! in `schemas/undo.schema.json`).

use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::oplog::{self, HeadState, Op, OplogError, Plan};

use crate::Cmd;

#[derive(Args, Debug)]
pub struct UndoArgs {
    /// How many ops to undo: restore the state before the Nth most recent one.
    #[arg(default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=50))]
    pub n: u32,
    /// List the op log (newest first) instead of undoing.
    #[arg(long)]
    pub list: bool,
    /// Print one `yonk/undo` JSON document (the log, or the plan and whether it was applied) instead of text.
    #[arg(long)]
    pub json: bool,
    /// Set by the global `--dry-run`: print what would change, change nothing.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

/// The op name to record before `cmd` runs, when it changes refs, the index
/// or files (a dry run, global or the command's own, records nothing).
pub fn op_name(cmd: &Cmd, dry_run: bool) -> Option<&'static str> {
    if dry_run {
        return None;
    }
    match cmd {
        Cmd::Sync(a) if !a.opts.dry_run => Some("sync"),
        Cmd::Land(a) if !a.opts.dry_run => Some("land"),
        Cmd::Save(a) if !a.dry_run => Some("save"),
        Cmd::Resolve(a) if !a.dry_run => Some("resolve"),
        Cmd::Setup(a) if !a.dry_run => Some("setup"),
        _ => None,
    }
}

/// Records an undo point before a command that changes the repository.
/// Outside a git worktree it does nothing; any other failure is a warning,
/// never a reason to stop the command.
pub fn record_before(cmd: &Cmd, dry_run: bool) -> Option<Op> {
    let name = op_name(cmd, dry_run)?;
    let cwd = std::env::current_dir().ok()?;
    match oplog::record(&cwd, name) {
        Ok(op) => op,
        Err(OplogError::NotARepo) => None,
        Err(e) => {
            eprintln!("yonk: warning: no undo point recorded for `{name}`: {e}");
            None
        }
    }
}

/// After the command: drop its op when it changed nothing (a refusal, or
/// nothing to do), so `yonk undo` always undoes something real.
pub fn after(op: Option<Op>) {
    let (Some(op), Ok(cwd)) = (op, std::env::current_dir()) else {
        return;
    };
    let _ = oplog::discard_if_unchanged(&cwd, &op);
}

pub fn run(args: UndoArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let mut out = String::new();
    if args.list {
        let ops = oplog::list(&cwd)?;
        if args.json {
            crate::json_out::print(&document(true, args.dry_run, false, &ops, None));
            return Ok(ExitCode::SUCCESS);
        }
        list_text(&ops, now(), &mut out);
        print!("{out}");
        return Ok(ExitCode::SUCCESS);
    }
    let n = args.n as usize;
    if args.dry_run {
        let plan = oplog::plan(&cwd, n)?;
        if args.json {
            crate::json_out::print(&document(false, true, false, &plan.undone, Some(&plan)));
            return Ok(ExitCode::SUCCESS);
        }
        plan_text(&plan, &mut out);
        out.push_str("dry run: nothing changed\n");
        print!("{out}");
        return Ok(ExitCode::SUCCESS);
    }
    if args.json {
        // One document after the fact: the plan that was applied. A refused
        // undo is a `yonk/error` document (from `main`) and changes nothing.
        let done = oplog::undo(&cwd, n)?;
        crate::json_out::print(&document(false, false, true, &done.undone, Some(&done)));
        return Ok(ExitCode::SUCCESS);
    }
    // Print the plan before changing anything, as the agent contract asks.
    let plan = oplog::plan(&cwd, n)?;
    plan_text(&plan, &mut out);
    print!("{out}");
    let done = oplog::undo(&cwd, n)?;
    println!(
        "restored the state before op {} `{}`; `yonk undo` again redoes it",
        done.target.seq, done.target.command
    );
    Ok(ExitCode::SUCCESS)
}

/// The `yonk/undo` document. Every key is always present: with `--list`,
/// `ops` is the log (newest first) and `target` and `plan` are null;
/// otherwise `ops` are the ops undone (newest first), `target` the op whose
/// recorded state is restored and `plan` what changes. `undone` is true only
/// once the undo has changed the repository.
fn document(list: bool, dry_run: bool, undone: bool, ops: &[Op], plan: Option<&Plan>) -> Value {
    let ops: Vec<Value> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| op_json(i + 1, op))
        .collect();
    crate::json_out::stamp(
        "undo",
        json!({
            "list": list,
            "dry_run": dry_run,
            "undone": undone,
            "ops": ops,
            "target": plan.map(|p| op_json(p.undone.len(), &p.target)),
            "plan": plan.map(plan_json),
        }),
    )
}

/// One op; `n` is what `yonk undo N` takes to restore the state before it.
fn op_json(n: usize, op: &Op) -> Value {
    json!({
        "n": n,
        "seq": op.seq,
        "command": op.command,
        "time": op.time,
        "commit": op.commit,
    })
}

fn head_json(h: &HeadState) -> Value {
    json!({ "branch": h.branch, "head": h.head, "rebase": h.rebase })
}

fn plan_json(plan: &Plan) -> Value {
    let files: Vec<Value> = plan
        .files
        .iter()
        .map(|(status, path)| {
            let action = match status {
                'A' => "restore",
                'D' => "delete",
                _ => "revert",
            };
            json!({ "action": action, "path": path })
        })
        .collect();
    let packets: Vec<Value> = plan
        .packets
        .iter()
        .map(|(status, rel)| {
            let action = if *status == 'D' { "clear" } else { "restore" };
            let path = rel.strip_suffix(".json").unwrap_or(rel);
            json!({ "action": action, "path": path })
        })
        .collect();
    json!({
        "noop": plan.is_noop(),
        "head_from": head_json(&plan.from),
        "head_to": head_json(&plan.to),
        "quits_rebase": plan.quits_rebase,
        "index_changes": plan.index_changes,
        "state_removed": plan.state_removed,
        "state_restored": plan.state_restored,
        "files": files,
        "conflict_packets": packets,
        "kept": plan.kept,
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn age(now: u64, then: u64) -> String {
    let s = now.saturating_sub(then);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// `N  #seq  command  age`, newest first; N is what `yonk undo N` takes.
fn list_text(ops: &[Op], now: u64, out: &mut String) {
    if ops.is_empty() {
        out.push_str("the op log is empty: nothing to undo\n");
        return;
    }
    for (i, op) in ops.iter().enumerate() {
        out.push_str(&format!(
            "{:>2}  #{:<4} {:<8} {}\n",
            i + 1,
            op.seq,
            op.command,
            age(now, op.time)
        ));
    }
}

fn short(oid: &Option<String>) -> &str {
    oid.as_deref()
        .map_or("(unborn)", |o| o.get(..7).unwrap_or(o))
}

fn where_(h: &HeadState) -> String {
    let branch = h
        .branch
        .as_deref()
        .map_or("detached", |b| b.strip_prefix("refs/heads/").unwrap_or(b));
    format!("{branch} {}", short(&h.head))
}

fn plan_text(plan: &Plan, out: &mut String) {
    let undone: Vec<String> = plan
        .undone
        .iter()
        .map(|o| format!("#{} {}", o.seq, o.command))
        .collect();
    out.push_str(&format!(
        "undo {}: restore the state before op #{} `{}`\n",
        undone.join(", "),
        plan.target.seq,
        plan.target.command
    ));
    if plan.is_noop() {
        out.push_str("  nothing changes\n");
        return;
    }
    if plan.from != plan.to {
        out.push_str(&format!(
            "  HEAD: {} -> {}\n",
            where_(&plan.from),
            where_(&plan.to)
        ));
    }
    if plan.quits_rebase {
        out.push_str("  abandons the rebase in progress\n");
    }
    if !plan.state_removed.is_empty() {
        out.push_str(&format!("  clears {}\n", plan.state_removed.join(", ")));
    }
    if !plan.state_restored.is_empty() {
        out.push_str(&format!("  restores {}\n", plan.state_restored.join(", ")));
    }
    if plan.index_changes {
        out.push_str("  restores the index (staged changes and conflicts)\n");
    }
    if !plan.files.is_empty() {
        out.push_str(&format!("  {} file(s):\n", plan.files.len()));
        for (status, path) in &plan.files {
            let verb = match status {
                'A' => "restore",
                'D' => "delete",
                _ => "revert",
            };
            out.push_str(&format!("    {verb:<8}{path}\n"));
        }
    }
    packets_text(&plan.packets, out);
    if !plan.kept.is_empty() {
        out.push_str(&format!(
            "  left in place (nested repos or worktrees): {}\n",
            plan.kept.join(", ")
        ));
    }
    out.push_str("  not undone: pushes, git config, stashes, ignored files\n");
}

/// The conflict packets an undo restores or clears, by the repo path each
/// one belongs to (`a/b.py.json` is the packet of `a/b.py`).
fn packets_text(packets: &[(char, String)], out: &mut String) {
    if packets.is_empty() {
        return;
    }
    out.push_str(&format!(
        "  {} conflict packet(s) under .git/yonk/conflicts:\n",
        packets.len()
    ));
    for (status, rel) in packets {
        let verb = if *status == 'D' { "clear" } else { "restore" };
        let path = rel.strip_suffix(".json").unwrap_or(rel);
        out.push_str(&format!("    {verb:<8}{path}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_lines_name_the_conflicted_path() {
        let mut out = String::new();
        packets_text(&[], &mut out);
        assert_eq!(out, "");
        packets_text(
            &[('D', "src/a.py.json".into()), ('A', "b.go.json".into())],
            &mut out,
        );
        assert_eq!(
            out,
            "  2 conflict packet(s) under .git/yonk/conflicts:\n    clear   src/a.py\n    restore b.go\n"
        );
    }

    #[test]
    fn ages() {
        assert_eq!(age(100, 70), "30s ago");
        assert_eq!(age(10_000, 10_000 - 120), "2m ago");
        assert_eq!(age(100_000, 100_000 - 7200), "2h ago");
        assert_eq!(age(1_000_000, 0), "11d ago");
    }

    #[test]
    fn list_numbers_newest_first() {
        let op = |seq, command: &str| Op {
            seq,
            refname: String::new(),
            commit: String::new(),
            command: command.into(),
            time: 0,
        };
        let mut out = String::new();
        list_text(&[op(2, "sync"), op(1, "save")], 60, &mut out);
        assert_eq!(
            out,
            " 1  #2    sync     1m ago\n 2  #1    save     1m ago\n"
        );
        let mut out = String::new();
        list_text(&[], 0, &mut out);
        assert!(out.contains("empty"));
    }
}
