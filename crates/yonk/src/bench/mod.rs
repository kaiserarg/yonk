//! `yonk bench`: replay past merges and count conflicts removed. Spec (seeded into Beads): `swarm/seed/080-bench.md`.
//!
//! The replay engine lives in [`replay`]; this module holds the CLI arguments
//! wiring; the report, `--json` and progress output live in [`report`].
//! `--jobs` builds on [`replay::MergeRecord`] and [`replay::BenchSummary`].

use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};

// `replay::replay` and `BenchSummary::one_line` are library API used by the
// replay tests; the CLI goes through `pool::replay_parallel` (`--jobs`).
pub mod attrs;
pub mod checked;
pub mod compare;
pub mod crossfile;
pub mod edit;
pub mod external;
pub mod footprint;
pub mod human;
pub mod hunks;
pub mod kinds;
pub mod markdown;
pub mod merge_list;
pub mod pool;
#[allow(dead_code)]
pub mod replay;
// `report::replay_with_progress` is the serial path, superseded by `pool`.
#[allow(dead_code)]
pub mod report;
pub mod tokens;
pub mod why;

#[derive(Args, Debug, Default)]
#[command(args_conflicts_with_subcommands = true)]
pub struct BenchArgs {
    #[command(subcommand)]
    pub command: Option<BenchCmd>,
    /// Replay at most this many merge commits (newest first).
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Only replay merges newer than this date (anything `git log --since` accepts).
    #[arg(long, value_name = "DATE")]
    pub since: Option<String>,
    /// Replay the merges listed in FILE, in file order, instead of HEAD's
    /// history: one per line, `<merge>` or `<merge> <ours> <theirs>` (`bench/merge_list.rs`).
    #[arg(long, value_name = "FILE", conflicts_with = "since")]
    pub merges: Option<std::path::PathBuf>,
    /// Print one JSON document on stdout instead of the report (fields: `bench/report.rs`).
    #[arg(long)]
    pub json: bool,
    /// Give every file Yonk leaves conflicted a reason (`bench/why.rs`).
    #[arg(long)]
    pub why: bool,
    /// Replay this many merges at once (default: the number of CPUs).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub jobs: Option<u32>,
    /// Print the docs/BENCHMARK.md table for a benchmark run's JSON instead of replaying (`bench/markdown.rs`).
    #[arg(long, value_name = "RUN.json", conflicts_with_all = ["limit", "since", "merges", "json", "why"])]
    pub markdown: Option<std::path::PathBuf>,
    /// Merge with this external git merge-driver command instead of Yonk's
    /// engine (`%O %A %B %P %L` as in git), scored the same way (`bench/external.rs`).
    #[arg(long, value_name = "CMD", conflicts_with_all = ["markdown", "why"])]
    pub driver: Option<String>,
    /// Per-file timeout for `--driver`, in seconds; a driver that runs longer is a driver error.
    #[arg(long, value_name = "SECS", requires = "driver", default_value_t = external::DEFAULT_TIMEOUT_SECS)]
    pub driver_timeout: u64,
    /// Internal: run `--driver` for one file as git's merge driver (%O %A %B %P %L).
    #[arg(long, hide = true, num_args = 5, allow_hyphen_values = true, value_names = ["O", "A", "B", "P", "L"], requires = "driver")]
    pub exec_driver: Option<Vec<String>>,
}

#[derive(Subcommand, Debug)]
pub enum BenchCmd {
    /// Compare two benchmark runs; exits 1 on any regression (`bench/compare.rs`).
    Compare(compare::CompareArgs),
    /// Benchmark editing by entity name against search-and-replace (`bench/edit.rs`).
    Edit(edit::EditBenchArgs),
    /// Count an agent's tokens for status, log, diff, orient and a conflict, with git and with yonk (`bench/tokens.rs`).
    Tokens(tokens::TokensArgs),
}

pub fn run(args: BenchArgs) -> Result<ExitCode> {
    match args.command {
        Some(BenchCmd::Compare(c)) => return compare::run(c),
        Some(BenchCmd::Edit(e)) => return edit::run(e),
        Some(BenchCmd::Tokens(t)) => return tokens::run(t),
        None => {}
    }
    let driver = match &args.driver {
        Some(cmd) => Some(external::ExternalDriver::new(cmd, args.driver_timeout)?),
        None => None,
    };
    if let (Some(files), Some(d)) = (&args.exec_driver, &driver) {
        return Ok(external::exec(d, files));
    }
    if let Some(path) = &args.markdown {
        print!("{}", markdown::load(path)?.render());
        return Ok(ExitCode::SUCCESS);
    }
    let repo = std::env::current_dir().context("reading the current directory")?;
    let yonk_bin = std::env::current_exe().context("locating the yonk binary")?;
    let opts = replay::ReplayOptions {
        repo,
        yonk_bin,
        limit: args.limit,
        since: args.since,
        merges: args.merges,
    };
    if !replay::git_supports_attr_source() {
        eprintln!(
            "yonk bench: git is older than 2.42 (no --attr-source); a merge where the repo's root .gitattributes would keep Yonk out of a file `yonk setup` routes to it is skipped"
        );
    }
    let tool = driver.as_ref().map(external::ExternalDriver::tool);
    if let Some(d) = driver.clone() {
        external::install(d)?;
    }
    let mut driver_errors = external::DriverErrors::default();
    let mut why = args.why.then(why::Why::default);
    let mut hunks = hunks::Hunks::default();
    let mut checked = checked::Checked::default();
    let mut human = human::Human::default();
    let mut bumps = report::BumpRemovals::default();
    let mut crossfile = crossfile::CrossFile::default();
    let jobs = args.jobs.map_or_else(pool::default_jobs, |n| n as usize);
    let cancel = pool::ctrl_c_flag()?;
    let outcome = pool::replay_parallel(
        &opts,
        jobs,
        &cancel,
        |commit, err| {
            eprintln!("yonk bench: skipping {commit}: {err:#}");
        },
        &mut |view| {
            hunks.inspect(view);
            checked.inspect(view);
            human.inspect(view);
            // The bump rule is the Yonk engine's: an external driver's
            // removals are not "removed by bump" (bead yonk-s88m).
            if tool.is_none() {
                bumps.inspect(view);
            }
            crossfile.inspect(view);
            if tool.is_some() {
                driver_errors.inspect(view);
            }
            if let Some(w) = why.as_mut() {
                w.inspect(view);
            }
        },
    )?;
    let pool::Outcome::Done(records, summary) = outcome else {
        eprintln!("yonk bench: interrupted; temp worktrees removed");
        return Ok(ExitCode::from(130));
    };
    // Inspectors ran in completion order; report their errors in commit order.
    let order: std::collections::HashMap<&str, usize> = records
        .iter()
        .enumerate()
        .map(|(i, r)| (r.commit.as_str(), i))
        .collect();
    checked
        .errors
        .sort_by_key(|(c, _)| order.get(c.as_str()).copied().unwrap_or(usize::MAX));
    for (commit, err) in &checked.errors {
        eprintln!("yonk bench: could not check {commit}: {err}");
    }
    for (commit, err) in &human.errors {
        eprintln!("yonk bench: could not compare {commit} with the human resolution: {err}");
    }
    if args.json {
        let mut doc = report::json_document(&summary, &records);
        hunks.add_to_json(&mut doc, &records);
        checked.add_to_json(&mut doc, &records);
        human.add_to_json(&mut doc, &records);
        if tool.is_none() {
            bumps.add_to_json(&mut doc, &records);
        }
        crossfile.add_to_json(&mut doc, &records);
        if let Some(w) = &why {
            w.add_to_json(&mut doc, &records);
        }
        if let Some(tool) = &tool {
            driver_errors.add_to_json(&mut doc, &records, tool);
            external::strip_engine_verdicts(&mut doc);
            if let Some(d) = &driver {
                d.add_limits_to_json(&mut doc);
            }
        }
        let doc = crate::json_out::stamp("bench", doc);
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else {
        print!("{}", report::render_text(&summary, &records));
        print!("{}", bumps.render_text(&records));
        print!("{}", crossfile.render_text(&records));
        print!("{}", hunks.render_text(&records));
        print!("{}", checked.render_text(&records));
        print!("{}", human.render_text(&records));
        if let Some(w) = &why {
            print!("{}", w.render_text(&records));
        }
        if let Some(tool) = &tool {
            print!("{}", driver_errors.render_text(&records, tool));
        }
    }
    Ok(ExitCode::SUCCESS)
}
