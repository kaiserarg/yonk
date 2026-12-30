//! `yonk radar <path>[::symbol]`: before editing, check whether another local
//! worktree, branch or live claim already changed the same entity. Bead
//! yonk-dff.1; the scan itself is `yonk_core::radar`.
//!
//! Exit codes: 0 clear, 2 another branch changed (or claimed) the entity,
//! 1 on error. Pre-edit hooks block on 2.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::claims::{self, Target};
use yonk_core::radar::{self, ChangeKind, Hit, RadarOptions, Report};

/// Exit code when another branch changed or claimed the target.
const EXIT_HIT: u8 = 2;
/// Exit code on error (git missing, not a repository, bad target).
const EXIT_ERROR: u8 = 1;

#[derive(Args, Debug)]
pub struct RadarArgs {
    /// `<path>` or `<path>::<symbol>` you are about to edit.
    pub target: String,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
    /// Agent id whose own claims are ignored (default: $YONK_AGENT_ID, else
    /// $YONK_AGENT, else the worktree path and this
    /// clone's id).
    #[arg(long)]
    pub agent: Option<String>,
}

pub fn run(args: RadarArgs) -> Result<ExitCode> {
    // Errors exit 1 here (main maps errors to 2, which radar reserves for hits).
    match scan(&args) {
        Ok(report) => {
            print(&report, args.json);
            Ok(ExitCode::from(if report.clear { 0 } else { EXIT_HIT }))
        }
        Err(err) => Ok(crate::capabilities::report_error(
            "yonk radar",
            &err,
            args.json,
            EXIT_ERROR,
        )),
    }
}

fn scan(args: &RadarArgs) -> Result<Report> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top =
        git(&cwd, &["rev-parse", "--show-toplevel"]).context("not inside a git repository")?;
    let mut target = Target::parse(&args.target)?;
    target.path = repo_relative(&cwd, Path::new(&top), &target.path);
    let agent = args
        .agent
        .clone()
        .filter(|a| !a.is_empty())
        .or_else(crate::claim_board::env_agent)
        .unwrap_or_else(|| crate::claim_board::cwd_default_agent_id(&top));
    let opts = RadarOptions {
        repo: PathBuf::from(&top),
        agent,
        now: claims::now_secs(),
    };
    Ok(radar::scan(&opts, &target)?)
}

/// A path that exists relative to the current directory is made relative to
/// the repo root; anything else is taken as repo-relative already.
fn repo_relative(cwd: &Path, top: &Path, path: &str) -> String {
    let abs = cwd.join(path);
    if let (Ok(abs), Ok(top)) = (abs.canonicalize(), top.canonicalize()) {
        if let Ok(rel) = abs.strip_prefix(&top) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() {
                return rel;
            }
        }
    }
    path.to_string()
}

fn print(report: &Report, json: bool) {
    if json {
        // Pretty, as `Report::to_json` prints it, with the envelope added.
        let doc = serde_json::to_value(report)
            .and_then(|v| serde_json::to_string_pretty(&crate::json_out::stamp("radar", v)));
        println!("{}", doc.unwrap_or_else(|_| report.to_json()));
        return;
    }
    let target = match &report.symbol {
        Some(s) => format!("{}::{s}", report.path),
        None => report.path.clone(),
    };
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    let c = &report.checked;
    if report.clear {
        println!(
            "clear: no other branch changed {target} (checked {} worktree(s), {} branch(es), {} claim(s))",
            c.worktrees, c.branches, c.claims
        );
        return;
    }
    println!("{target} is changed elsewhere; coordinate before editing:");
    let now = claims::now_secs();
    for h in &report.hits {
        println!("  {}", describe(h, now));
        if let Some(text) = &h.theirs {
            for line in text.lines() {
                println!("    | {line}");
            }
        }
    }
}

fn describe(h: &Hit, now: u64) -> String {
    let what = match (&h.kind, &h.entity) {
        (Some(k), Some(e)) => format!("{k} {e}"),
        (None, Some(e)) => e.clone(),
        _ => format!("file {}", h.path),
    };
    let change = match h.change {
        ChangeKind::Added => "added",
        ChangeKind::Modified => "modified",
        ChangeKind::Deleted => "deleted",
        ChangeKind::File => "changed",
        ChangeKind::Claimed => "claimed",
    };
    let mut place = format!("on {}", if h.branch.is_empty() { "?" } else { &h.branch });
    if let Some(w) = &h.worktree {
        place.push_str(&format!(" ({w})"));
    }
    let ago = now.saturating_sub(h.time) / 60;
    let pending = if h.uncommitted { ", uncommitted" } else { "" };
    format!(
        "{change} {what} {place} by {}, {ago}m ago{pending}",
        h.agent
    )
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
