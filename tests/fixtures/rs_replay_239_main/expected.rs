//! `yonk`: agent-native semantic merge.

use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

// One module per command, so parallel agents working on different commands
// never edit the same file. Add new arguments in the module, not here.
mod bench;
mod check;
mod check_cmd;
mod claim_board;
mod claims_cmd;
mod conflicts_cmd;
mod demo;
mod init;
mod jj;
mod mcp;
mod merge_cmd;
mod radar;
mod setup;
mod stats_cmd;

#[derive(Parser)]
#[command(name = "yonk", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Register yonk as a git merge driver (git config + .gitattributes).
    Setup(setup::SetupArgs),
    /// Git merge driver entry point: `yonk merge --marker-size %L %O %A %B %P`.
    /// Writes the result to OURS (or to `--output`); exits 1 when conflicts remain.
    Merge(merge_cmd::MergeArgs),
    /// Replay a repo's past merges and report conflicts yonk would remove.
    Bench(bench::BenchArgs),
    /// Claim files or symbols you are about to edit so other agents avoid them.
    Claim(claims_cmd::ClaimArgs),
    /// Show who else is touching a file or symbol.
    Who(claims_cmd::WhoArgs),
    /// Run the MCP server (tools: claim, who).
    Mcp(mcp::McpArgs),
    /// Show local merge totals, or a README badge (`--badge`). No telemetry.
    Stats(stats_cmd::StatsArgs),
    /// Watch 8 scripted agent branches merge with git, then with yonk (offline).
    Demo(demo::DemoArgs),
    /// List open conflict packets (one JSON per conflicted file, per function).
    Conflicts(conflicts_cmd::ConflictsArgs),
    /// Before editing: did another worktree or branch change this entity? Exits 2 if so.
    Radar(radar::RadarArgs),
    /// Adopt yonk in one command: merge driver, plus agent hooks, skill and MCP server (`--agent`).
    Init(init::InitArgs),
    /// After a merge: flag breaks across files (a rename here, a new caller of the old name there). Exits 2 if found.
    Check(check::CheckArgs),
}

/// Exit code for commands that are still stubs (none right now; kept for new ones).
#[allow(dead_code)]
pub(crate) fn not_implemented(cmd: &str) -> Result<ExitCode> {
    eprintln!("yonk {cmd}: not implemented yet (run `bd ready` to see planned work)");
    Ok(ExitCode::from(3))
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("yonk: {err:#}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Cmd::Merge(args) => merge_cmd::run(args),
        Cmd::Setup(args) => setup::run(args),
        Cmd::Bench(args) => bench::run(args),
        Cmd::Claim(args) => claims_cmd::claim(args),
        Cmd::Who(args) => claims_cmd::who(args),
        Cmd::Mcp(args) => mcp::run(args),
        Cmd::Stats(args) => stats_cmd::run(args),
        Cmd::Demo(args) => demo::run(args),
        Cmd::Conflicts(args) => conflicts_cmd::run(args),
        Cmd::Radar(args) => radar::run(args),
        Cmd::Init(args) => init::run(args),
        Cmd::Check(args) => check::run(args),
    }
}
