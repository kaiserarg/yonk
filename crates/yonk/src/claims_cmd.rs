//! `yonk claim` and `yonk who`: the local claim board.
//! Spec (seeded into Beads): `swarm/seed/090-claim-board.md`.
//! `--sync` / `--remote` share claims across machines through the
//! `refs/yonk/claims` ref (see `yonk_core::claims_sync`). Sync failures
//! never block local work: they print a warning and fall back to local
//! claims plus the last synced remote view.
//!
//! `--intent replace|extend|remove|read` says what the agent plans to do
//! (bead yonk-dff.10). Only clashing plans block: extend+extend and anything
//! against read are compatible (`yonk_core::claims::Intent::clashes_with`).
//! `yonk who <target> --intent <i>` lists just the claims that would clash.

use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::claims::{self, Board, Claim, Intent, Target};
use yonk_core::claims_sync::{self, SyncOptions};

use crate::claim_board::{self, board, current_branch};
use crate::json_out;

/// Exit code when another agent holds an overlapping claim.
const EXIT_CONFLICT: u8 = 4;

/// Accepted `--intent` values, for clap's help and validation.
const INTENTS: [&str; 4] = ["replace", "extend", "remove", "read"];

#[derive(Args, Debug)]
pub struct ClaimArgs {
    /// `<path>` or `<path>::<symbol>` targets to claim. With `--release` and no
    /// targets, releases all of this agent's claims.
    pub targets: Vec<String>,
    /// Release the targets instead of claiming them.
    #[arg(long)]
    pub release: bool,
    /// How long the claim lives, e.g. 30m, 2h, 1d.
    #[arg(long, default_value = "2h")]
    pub ttl: String,
    /// Claim even when another agent holds an overlapping claim.
    #[arg(long)]
    pub force: bool,
    /// What you plan to do: replace (rewrite), extend (only add), remove
    /// (delete) or read. extend+extend and anything+read don't clash;
    /// replace or remove clash with every other writer.
    #[arg(long, default_value = "replace", value_parser = INTENTS)]
    pub intent: String,
    /// Agent id (default: $YONK_AGENT_ID, else $YONK_AGENT, else the worktree
    /// path and this clone's id).
    #[arg(long)]
    pub agent: Option<String>,
    /// Print a `yonk/claim` JSON report instead of text (exit codes unchanged).
    #[arg(long, conflicts_with = "auto")]
    pub json: bool,
    #[command(flatten)]
    pub sync: SyncArgs,
    #[command(flatten)]
    pub auto: crate::autoclaim::AutoArgs,
    /// Set by the global `--dry-run` (`capabilities::apply_dry_run`).
    #[arg(skip)]
    pub dry_run: bool,
}

/// Flags shared by `yonk claim` and `yonk who` to sync with a Git remote.
#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Share claims across machines: sync with the remote's refs/yonk/claims
    /// first (falls back to local claims with a warning when offline).
    #[arg(long)]
    pub sync: bool,
    /// Remote to sync claims with (default: origin). Implies --sync.
    #[arg(long, value_name = "NAME")]
    pub remote: Option<String>,
}

impl SyncArgs {
    /// Sync options when `--sync` or `--remote` was given.
    fn options(&self) -> Result<Option<SyncOptions>> {
        claim_board::sync_options(self.sync || self.remote.is_some(), self.remote.as_deref())
    }
}

#[derive(Args, Debug)]
pub struct WhoArgs {
    /// Optional `<path>` or `<path>::<symbol>` to filter by.
    pub target: Option<String>,
    /// Print a `yonk/who` JSON document (see docs/EMBEDDING.md).
    #[arg(long)]
    pub json: bool,
    /// Only list other agents' claims that clash with a plan to do this to
    /// the target (replace, extend, remove or read). Exits 4 if any clash.
    #[arg(long, value_parser = INTENTS, requires = "target")]
    pub intent: Option<String>,
    /// Agent id whose own claims `--intent` ignores (default: $YONK_AGENT,
    /// else the worktree path
    /// and this clone's id).
    #[arg(long)]
    pub agent: Option<String>,
    #[command(flatten)]
    pub sync: SyncArgs,
    #[command(flatten)]
    pub hook: crate::who_hook::HookArgs,
}

pub fn claim(args: ClaimArgs) -> Result<ExitCode> {
    if args.auto.auto {
        return crate::autoclaim::run(&args);
    }
    let targets = args
        .targets
        .iter()
        .map(|s| Target::parse(s))
        .collect::<Result<Vec<_>, _>>()?;
    let board = board()?;
    let agent = agent_id(args.agent.clone())?;
    let now = claims::now_secs();
    if args.dry_run {
        return dry_run(&args, &board, &agent, &targets, now);
    }
    let sync = args.sync.options()?;

    if args.release {
        let n = board.release(&agent, &targets, now)?;
        if args.json {
            json_out::print(&json_out::release(&agent, &targets, n));
        } else {
            println!("released {n} claim(s)");
        }
        if let Some(opts) = &sync {
            publish(&board, opts, now, args.json);
        }
        return Ok(ExitCode::SUCCESS);
    }
    if targets.is_empty() {
        bail!("nothing to claim: pass one or more <path>[::<symbol>] targets");
    }
    let ttl = claims::parse_duration(&args.ttl)?;
    let intent = Intent::parse(&args.intent)?;
    if let Some(opts) = &sync {
        // Check teammates' claims (and this clone's) before writing anything.
        let view = claims_sync::who_synced(&board, opts, None, now)?;
        if let Some(w) = &view.warning {
            eprintln!("warning: {w}");
        }
        let overlaps = claims_sync::conflicts_with_intent(&view.claims, &agent, &targets, intent);
        if args.json && !overlaps.is_empty() && !args.force {
            let branch = current_branch();
            json_out::print(&json_out::claim(
                &agent, &branch, &targets, false, &overlaps,
            ));
            return Ok(ExitCode::from(EXIT_CONFLICT));
        }
        for c in &overlaps {
            eprintln!("overlap: {}", clash_line(c, intent, now));
        }
        if !overlaps.is_empty() && !args.force {
            eprintln!(
                "not claimed: another agent holds an overlapping claim (use --force to claim anyway)"
            );
            return Ok(ExitCode::from(EXIT_CONFLICT));
        }
    }
    let branch = current_branch();
    let report =
        board.claim_with_intent(&agent, &branch, &targets, intent, ttl, args.force, now)?;
    if args.json {
        let doc = json_out::claim(&agent, &branch, &targets, report.written, &report.conflicts);
        json_out::print(&doc);
        if report.written {
            if let Some(opts) = &sync {
                publish(&board, opts, now, args.json);
            }
        }
        return Ok(if report.written {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(EXIT_CONFLICT)
        });
    }

    if sync.is_none() || !report.written {
        // With --sync the overlaps (local ones included) were printed above,
        // unless a local claim raced in after the check.
        for c in &report.conflicts {
            eprintln!("overlap: {}", clash_line(c, intent, now));
        }
    }
    if report.written {
        for t in &targets {
            println!("claimed {t} as {agent} ({intent})");
        }
        if let Some(opts) = &sync {
            publish(&board, opts, now, args.json);
        }
        Ok(ExitCode::SUCCESS)
    } else {
        eprintln!(
            "not claimed: another agent holds an overlapping claim (use --force to claim anyway)"
        );
        Ok(ExitCode::from(EXIT_CONFLICT))
    }
}

/// `yonk --dry-run claim`: what the claim or release would do, from the
/// local board. Writes nothing (no lock, no board file) and skips `--sync`.
/// Exit codes match the real run (4 when the claim would be refused).
fn dry_run(
    args: &ClaimArgs,
    board: &Board,
    agent: &str,
    targets: &[Target],
    now: u64,
) -> Result<ExitCode> {
    if args.sync.sync || args.sync.remote.is_some() {
        eprintln!("dry run: --sync skipped; checked the local board only");
    }
    let live = board.who(None, now)?;
    if args.release {
        let n = live
            .iter()
            .filter(|c| {
                c.agent == agent
                    && (targets.is_empty() || targets.iter().any(|t| c.target().overlaps(t)))
            })
            .count();
        if args.json {
            json_out::print(&json_out::dry_run(json_out::release(agent, targets, n)));
        } else {
            println!("dry run: would release {n} claim(s)");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if targets.is_empty() {
        bail!("nothing to claim: pass one or more <path>[::<symbol>] targets");
    }
    claims::parse_duration(&args.ttl)?;
    let overlaps = claims_sync::conflicts(&live, agent, targets);
    let would = overlaps.is_empty() || args.force;
    let branch = current_branch();
    if args.json {
        let doc = json_out::claim(agent, &branch, targets, would, &overlaps);
        json_out::print(&json_out::dry_run(doc));
    } else {
        for c in &overlaps {
            eprintln!("overlap: {}", describe(c, now));
        }
        if would {
            for t in targets {
                println!("dry run: would claim {t} as {agent}");
            }
        } else {
            eprintln!(
                "dry run: would not claim: another agent holds an overlapping claim \
                 (use --force to claim anyway)"
            );
        }
    }
    Ok(if would {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_CONFLICT)
    })
}

pub fn who(args: WhoArgs) -> Result<ExitCode> {
    if args.hook.from_hook {
        return Ok(crate::who_hook::run(&args));
    }
    let filter = args.target.as_deref().map(Target::parse).transpose()?;
    let intent = args.intent.as_deref().map(Intent::parse).transpose()?;
    let now = claims::now_secs();
    let board = board()?;
    let live = match args.sync.options()? {
        Some(opts) => {
            let view = claims_sync::who_synced(&board, &opts, filter.as_ref(), now)?;
            if let Some(w) = &view.warning {
                eprintln!("warning: {w}");
            }
            view.claims
        }
        None => board.who(filter.as_ref(), now)?,
    };
    // With --intent (clap requires a target), keep only other agents'
    // claims that clash with the planned intent.
    let (live, intent) = match (intent, filter) {
        (Some(intent), Some(target)) => {
            let agent = agent_id(args.agent)?;
            let targets = [target];
            (
                claims_sync::conflicts_with_intent(&live, &agent, &targets, intent),
                Some(intent),
            )
        }
        _ => (live, None),
    };
    if args.json {
        json_out::print(&json_out::who(&live));
    } else if live.is_empty() {
        match intent {
            Some(i) => println!("no clashing claims: free to {i}"),
            None => println!("no live claims"),
        }
    } else {
        for c in &live {
            match intent {
                Some(i) => println!("clash: {}", clash_line(c, i, now)),
                None => println!("{}", describe(c, now)),
            }
        }
    }
    if intent.is_some() && !live.is_empty() {
        return Ok(ExitCode::from(EXIT_CONFLICT));
    }
    Ok(ExitCode::SUCCESS)
}

/// Push this clone's claims (and releases) to the remote. A failure is a
/// warning: the local board is already updated and the next sync retries.
/// With `json`, the success note goes to stderr so stdout stays one JSON document.
fn publish(board: &Board, opts: &SyncOptions, now: u64, json: bool) {
    match claim_board::publish(board, opts, now) {
        None if json => eprintln!("synced claims with {}", opts.remote),
        None => println!("synced claims with {}", opts.remote),
        Some(w) => eprintln!("warning: {w}"),
    }
}

pub(crate) fn describe(c: &Claim, now: u64) -> String {
    let mins = c.expires_at().saturating_sub(now).div_ceil(60);
    let branch = if c.branch.is_empty() { "?" } else { &c.branch };
    format!(
        "{}  {} on {branch}  intent={}  (expires in {mins}m)",
        c.target(),
        c.agent,
        c.intent
    )
}

/// A held claim that blocks a plan to do `wanted`, naming both intents.
fn clash_line(c: &Claim, wanted: Intent, now: u64) -> String {
    format!(
        "{}  [{} clashes with your {wanted}]",
        describe(c, now),
        c.intent
    )
}

fn agent_id(flag: Option<String>) -> Result<String> {
    claim_board::agent_id(flag).context("cannot determine agent id; pass --agent")
}
