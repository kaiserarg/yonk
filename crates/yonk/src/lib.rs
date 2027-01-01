//! `yonk`: agent-native semantic merge, as a library that is the whole command line.
//!
//! [`start`] is the `yonk` program. Give it a [`Program`] of your own to start Yonk
//! with your own commands added. This is not a stable API: any release may change
//! it, so depend on one exact version. To call the merge engine, use `yonk-core`.

use std::process::ExitCode;

use anyhow::Result;
use clap::{FromArgMatches, Parser, Subcommand};

// One module per command, so parallel agents working on different commands
// never edit the same file. Add new arguments in the module, not here.
mod absorbed;
mod agent_out;
mod audit_cmd;
mod autoclaim;
mod bench;
mod blame;
mod capabilities;
mod changelog_order;
mod check;
mod check_cmd;
mod check_history;
mod ci_cmd;
mod ci_init;
mod ci_per_landing;
mod ci_savings;
mod claim_board;
mod claims_cmd;
mod completions;
mod conflict_hook;
mod conflicts_cmd;
mod context;
mod daemon;
mod demo;
mod diff_cmd;
mod doctor;
mod dupes;
mod dupes_hook;
mod edit_cmd;
mod env_cmd;
mod explain;
mod extend;
mod find;
mod gitread;
mod goose;
mod headsup_cmd;
mod init;
mod jj;
mod json_out;
mod land;
mod lock_cmd;
mod log_cmd;
mod mcp;
mod mcp_ci;
mod mcp_dupes;
mod mcp_edit;
mod mcp_headsup;
mod mcp_queue;
mod mcp_refactor;
mod mcp_views;
mod merge_cmd;
mod orient;
mod outline;
mod plan_cmd;
mod policy_cmd;
mod policy_history;
mod preview;
mod queue;
mod radar;
mod refactor_cmd;
mod refactor_replay;
mod report;
mod resolve;
mod restack;
mod run_cmd;
mod save;
mod setup;
mod show;
mod stats_cmd;
mod status;
mod symbol;
mod sync_cmd;
mod sync_pr;
#[cfg(test)]
mod test_support;
mod tests_for;
mod undo;
mod verify_cmd;
mod who_hook;
mod why_cmd;

pub use capabilities::{CommandSpec, DryRun, QUEUE_COMMANDS};
pub use extend::{
    builtin_queue, builtin_verify, queue_command, verify_command, Call, Extension, Program,
};
pub use queue::{blame_with, tell_with, Note, Told};
pub use verify_cmd::{full_test_commands, Changed, Selection, TestCommand};
// In the types above, so an extension must use these versions.
pub use {anyhow, clap, yonk_core};

/// The version of Yonk.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(name = "yonk", version, about, long_about = None)]
struct Cli {
    /// Change nothing: preview what the command would write (read-only commands run as usual). See `yonk capabilities`.
    #[arg(long, global = true)]
    dry_run: bool,
    #[command(subcommand)]
    command: Cmd,
    #[command(flatten)]
    out: agent_out::OutArgs,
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
    /// Check that yonk is set up to merge this repo's files (`--json` for machine output).
    Doctor(doctor::DoctorArgs),
    /// Watch 8 scripted agent branches merge with git, then with yonk (offline).
    Demo(demo::DemoArgs),
    /// Before editing: did another worktree or branch change this entity? Exits 2 if so.
    Radar(radar::RadarArgs),
    /// Drift radar: functions duplicated across this worktree and other agents' worktrees and branches (`--check` exits 2).
    Dupes(dupes::DupesArgs),
    /// The commits that changed one entity (`path::entity`), across renames; no diffs.
    Blame(blame::BlameArgs),
    /// One line per commit: hash, agent or person, subject, Bead; `--entities` adds what changed; `-- path::entity` for one entity.
    Log(log_cmd::LogArgs),
    /// Adopt yonk in one command: merge driver, plus agent hooks, skill and MCP server (`--agent`).
    Init(init::InitArgs),
    /// After a merge, or on a PR with `--base`/`--head`: flag breaks across files (a rename here, a new caller of the old name there). Exits 2 if found.
    Check(check::CheckArgs),
    /// Show which side won in each function of a merge commit (`--json`).
    Explain(explain::ExplainArgs),
    /// List a file's entities (kind, name, line range) in a few tokens; members indented.
    Outline(outline::OutlineArgs),
    /// Dry-run merging a branch in memory: per-file clean or conflict, and where git would conflict. Exits 1 on conflicts.
    Preview(preview::PreviewArgs),
    /// Print one entity's source and line range: `yonk show <path>::<name>` (members as `Class.member`).
    Show(show::ShowArgs),
    /// Write code by entity: `yonk edit replace|insert-after|insert-before|delete|rename|patch <path>::<name>`. Re-parses before writing; claims the entity.
    Edit(edit_cmd::EditArgs),
    /// One entity's source, its callers (`path::entity  line: text`) and the tests that reach it, in a token budget.
    Context(context::ContextArgs),
    /// Search entities by name across the repo: one `path::Entity  kind start-end` line each.
    Find(find::FindArgs),
    /// List or run only the tests a diff against a base ref affects.
    Verify(verify_cmd::VerifyArgs),
    /// The tests that reach one entity (`path::entity`): ids, `--json`, or runnable `--cmd`.
    TestsFor(tests_for::TestsForArgs),
    /// Keep the test map warm so `yonk verify --list` answers in milliseconds.
    Daemon(daemon::DaemonArgs),
    /// Changed entities in the worktree vs HEAD, one line per file (untracked and conflicted too).
    Status(status::StatusArgs),
    /// List and filter the audit log of agent merges (`--agent`, `--since`, `--path`), or `verify` its hash chain (exits 1 if tampered).
    Audit(audit_cmd::AuditArgs),
    /// Run the policy rules (`.yonk/policy.json` on the base) on a branch's changes: `yonk policy check --base <rev>`. Exits 1 on deny.
    Policy(policy_cmd::PolicyArgs),
    /// Run the .yonk/ci.toml pipeline on a change: claim, env, check, verify, policy, run.
    Ci(ci_cmd::CiArgs),
    /// Merge queue: batch non-overlapping PRs, test the merge, land it.
    Queue(queue::QueueArgs),
    /// Catch up with main: fetch, merge (or `--rebase`) with the yonk driver, re-run the semantic checks. Exits 1 on conflicts or breaks.
    Sync(sync_cmd::SyncArgs),
    /// For CI: merge the base into a PR branch with the yonk driver in a temp worktree, run `yonk check`, push only a clean merge (never forced). Exits 1 on conflicts (files listed) or breaks.
    SyncPr(sync_pr::SyncPrArgs),
    /// Ship the branch: sync, run the `[land] check`, push (never forced), open or update the PR via gh. `--dry-run` prints the plan.
    Land(land::LandArgs),
    /// Bundle the files of a bad merge (base, ours, theirs, results) into a redacted repro for an issue; no path: every conflicted file.
    Report(report::ReportArgs),
    /// Rename a function or change its signature, rewriting every caller; records a `Yonk-Refactor:` trailer replayed at merge.
    Refactor(refactor_cmd::RefactorArgs),
    /// For agents: every command's flags, exit codes, error codes and whether it changes files (`--json`).
    Capabilities(capabilities::CapabilitiesArgs),
    /// After a lockfile conflict: `yonk lock fix` prints the command that regenerates each lockfile with its package manager.
    Lock(lock_cmd::LockArgs),
    /// Print a shell completion script: `yonk completions bash|zsh|fish|powershell`.
    Completions(completions::CompletionsArgs),
    /// After a merge stops with conflicts: per conflicted file, why yonk left it (reason, entity or key) and the next step.
    Why(why_cmd::WhyArgs),
    /// After a conflicted merge: list the open conflict packets, or show one in full with `yonk conflicts <path>` (the conflicted functions, each block's ours/base/theirs and both sides' commit subjects).
    Conflicts(conflicts_cmd::ConflictsArgs),
    /// After a conflicted merge: fix one conflicted function (`<path>::<entity> --with <file|->`, `--take ours|theirs|union`, or `--resolver <cmd>`), or several by short id (`<path> c1=ours c2=@fix.py`), re-check the file, stage it once clean. Exits 2 with reasons as JSON if refused.
    Resolve(resolve::ResolveArgs),
    /// Per-worktree services from docker-compose, on ports unique to the branch.
    Env(env_cmd::EnvArgs),
    /// Run a test command, print only the exit code, a summary and each failing test's first error lines: `yonk run -- cargo test`. Exits with the command's code.
    Run(run_cmd::RunArgs),
    /// Rebase a stack of branches onto a moved base with the Yonk driver; never pushes.
    Restack(restack::RestackArgs),
    /// A diff by function: per file, the entities added, deleted, modified or renamed, with +/- lines; `--entity <path>::<name>` opens one.
    Diff(diff_cmd::DiffArgs),
    /// Before work starts: predict which tasks in a list touch the same functions and suggest an order (`--json`).
    Plan(plan_cmd::PlanArgs),
    /// Start of a session: branch, ahead/behind, changed entities, untracked count, other agents' claims on those files, open conflict packets, last 5 commits; in about 150 tokens (`--json`).
    Orient(orient::OrientArgs),
    /// Commit with intent: stage tracked changes (or `--staged`), add `Yonk-Entities:`, `Yonk-Intent:` and `Bead:` (`--bead`) trailers. Exits 1 if nothing to save.
    Save(save::SaveArgs),
    /// Undo the last Yonk command that changed the repo (sync, land, save, resolve, setup): prints what changes, then restores HEAD, the branch, the index and the files; `N` goes N ops back, `--list` shows the log.
    Undo(undo::UndoArgs),
    /// Heads-up notes between agents: `scan` queues a note for each agent whose code uses a function you changed; bare, prints and delivers yours (`--peek`, `--json`); `--impact <path>::<fn>` lists who uses it before you change it.
    Headsup(headsup_cmd::HeadsupArgs),
}

/// Exit code for commands that are still stubs (none right now; kept for new ones).
#[allow(dead_code)]
pub(crate) fn not_implemented(cmd: &str) -> Result<ExitCode> {
    eprintln!("yonk {cmd}: not implemented yet (run `bd ready` to see planned work)");
    Ok(ExitCode::from(3))
}

/// Runs the program on this process's arguments, and returns its exit code.
pub fn start(program: Program) -> ExitCode {
    extend::set_program(program);
    let argv: Vec<_> = std::env::args_os().collect();
    if conflict_hook::requested(&argv) {
        return conflict_hook::run();
    }
    // With --json, errors are also a `yonk/error` document on stdout.
    let json = capabilities::json_requested(std::env::args_os());
    let (matches, session) = match agent_out::parse(program.cli()) {
        Ok(parsed) => parsed,
        Err(err) => return capabilities::parse_error(err, json),
    };
    if let Some(code) = session.paginate() {
        return code;
    }
    if let Some(result) = program.run(&matches) {
        return exit(result, json);
    }
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(err) => return capabilities::parse_error(err, json),
    };
    // An undo point before commands that change the repo (`yonk undo`).
    let op = undo::record_before(&cli.command, cli.dry_run);
    let result = run(cli);
    undo::after(op);
    exit(result, json)
}

fn run_verify(args: &clap::ArgMatches, dry_run: bool) -> Result<ExitCode> {
    let args = verify_cmd::VerifyArgs::from_arg_matches(args)?;
    match capabilities::apply_dry_run(Cmd::Verify(args), dry_run)? {
        Cmd::Verify(args) => verify_cmd::run(args),
        _ => unreachable!("apply_dry_run keeps the command"),
    }
}

fn run_queue(args: &clap::ArgMatches, dry_run: bool) -> Result<ExitCode> {
    let args = queue::QueueArgs::from_arg_matches(args)?;
    match capabilities::apply_dry_run(Cmd::Queue(args), dry_run)? {
        Cmd::Queue(args) => queue::run(args),
        _ => unreachable!("apply_dry_run keeps the command"),
    }
}

/// The exit code of a command, after reporting its error if it failed.
fn exit(result: Result<ExitCode>, json: bool) -> ExitCode {
    match result {
        Ok(code) => code,
        Err(err) => capabilities::report_error("yonk", &err, json, 2),
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    match capabilities::apply_dry_run(cli.command, cli.dry_run)? {
        Cmd::Merge(args) => merge_cmd::run(args),
        Cmd::Setup(args) => setup::run(args),
        Cmd::Bench(args) => bench::run(args),
        Cmd::Claim(args) => claims_cmd::claim(args),
        Cmd::Who(args) => claims_cmd::who(args),
        Cmd::Mcp(args) => mcp::run(args),
        Cmd::Stats(args) => stats_cmd::run(args),
        Cmd::Doctor(args) => doctor::run(args),
        Cmd::Demo(args) => demo::run(args),
        Cmd::Radar(args) => radar::run(args),
        Cmd::Dupes(args) => dupes::run(args),
        Cmd::Blame(args) => blame::run(args),
        Cmd::Log(args) => log_cmd::run(args),
        Cmd::Init(args) => init::run(args),
        Cmd::Check(args) => check::run(args),
        Cmd::Explain(args) => explain::run(args),
        Cmd::Outline(args) => outline::run(args),
        Cmd::Preview(args) => preview::run(args),
        Cmd::Show(args) => show::run(args),
        Cmd::Verify(args) => verify_cmd::run(args),
        Cmd::Context(args) => context::run(args),
        Cmd::TestsFor(args) => tests_for::run(args),
        Cmd::Daemon(args) => daemon::run(args),
        Cmd::Status(args) => status::run(args),
        Cmd::Find(args) => find::run(args),
        Cmd::Edit(args) => edit_cmd::run(args),
        Cmd::Audit(args) => audit_cmd::run(args),
        Cmd::Policy(args) => policy_cmd::run(args),
        Cmd::Ci(args) => ci_cmd::run(args),
        Cmd::Queue(args) => queue::run(args),
        Cmd::Sync(args) => sync_cmd::run(args),
        Cmd::SyncPr(args) => sync_pr::run(args),
        Cmd::Land(args) => land::run(args),
        Cmd::Report(args) => report::run(args),
        Cmd::Refactor(args) => refactor_cmd::run(args),
        Cmd::Capabilities(args) => capabilities::run(args),
        Cmd::Lock(args) => lock_cmd::run(args),
        Cmd::Completions(args) => completions::run(args),
        Cmd::Why(args) => why_cmd::run(args),
        Cmd::Conflicts(args) => conflicts_cmd::run(args),
        Cmd::Resolve(args) => resolve::run(args),
        Cmd::Env(args) => env_cmd::run(args),
        Cmd::Run(args) => run_cmd::run(args),
        Cmd::Restack(args) => restack::run(args),
        Cmd::Diff(args) => diff_cmd::run(args),
        Cmd::Plan(args) => plan_cmd::run(args),
        Cmd::Orient(args) => orient::run(args),
        Cmd::Save(args) => save::run(args),
        Cmd::Undo(args) => undo::run(args),
        Cmd::Headsup(args) => headsup_cmd::run(args),
    }
}
