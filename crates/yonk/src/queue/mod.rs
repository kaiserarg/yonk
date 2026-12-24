//! `yonk queue`: a merge queue for agent PR volume, with no server.
//!
//! - `yonk queue enqueue --pr N --head REV` records the PR and what it
//!   touches (entities, or whole files) in the queue ref `refs/yonk/queue`.
//! - `yonk queue run` takes PRs whose touches don't overlap as one batch,
//!   merges them onto main with the yonk merge driver (`git merge-tree`, no
//!   worktree), runs the test command (default `yonk verify`) on that exact
//!   merge in a throwaway worktree, and moves main to it by compare-and-swap
//!   only if the tests passed and main has not moved. A failing batch is
//!   bisected; a PR that fails alone is tested once more (`--retries`) and
//!   ejected if it fails again. `--test-timeout` stops tests that hang.
//!   Before a PR whose tests failed is ejected, the tests run on main itself
//!   (once per commit of main), with `YONK_QUEUE_PRS` empty and every file
//!   changed since `YONK_QUEUE_BASE`. If main fails too, the PR is held: it
//!   keeps its place, `status` shows `main is broken at <commit>`, and a PR
//!   that passes, and so repairs main, still lands. The hold ends when main
//!   moves. The next run of the same test command skips the held PRs while
//!   there are others to try, so `--once` gets past them too; when all are
//!   held, it starts over.
//!   Exit codes: 0 done, 2 error, 3 PRs are held because main is broken.
//! - `yonk queue status` and `yonk queue dequeue --pr N`.
//! - `yonk queue wait --pr N` ends when the PR has landed or was ejected.
//!
//! With `--remote origin` the queue ref, main and PR heads are fetched from
//! and pushed to the remote (what the GitHub Action in `action/queue` does);
//! without it the local refs are used. The queue itself is
//! [`yonk_core::queue`]; see [`engine`] for the invariant.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde_json::json;
use yonk_core::checks::FindingKind;
use yonk_core::queue::engine::{
    self, apply, BrokenMain, Entry, Event, MainWatch, Options, Outcome, Progress, Step,
};
use yonk_core::queue::git::{self, Check, Git, GitBackend};
use yonk_core::queue::{state, Error};

pub mod env;
pub mod wait;

/// `yonk queue run` stopped with PRs held because main fails its own tests.
const MAIN_BROKEN: u8 = 3;

#[derive(Args, Debug)]
pub struct QueueArgs {
    #[command(subcommand)]
    pub cmd: QueueCmd,
    /// The repository (default: the current directory).
    #[arg(long, short = 'C', global = true)]
    pub repo: Option<PathBuf>,
    /// Fetch and push the queue, main and PR heads through this remote
    /// (default: work on local refs only).
    #[arg(long, global = true)]
    pub remote: Option<String>,
    /// The branch PRs land on.
    #[arg(long, global = true, default_value = "main")]
    pub main: String,
}

#[derive(Subcommand, Debug)]
pub enum QueueCmd {
    /// Add a PR to the queue (again, after a new push: it goes to the back).
    Enqueue {
        /// PR number.
        #[arg(long)]
        pr: u64,
        /// The PR's head commit.
        #[arg(long, default_value = "HEAD")]
        head: String,
    },
    /// Take a PR out of the queue.
    Dequeue {
        #[arg(long)]
        pr: u64,
    },
    /// Show the queue, the next batch and recent events.
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Wait until a PR has landed, or print why it was ejected. Exits 0 when it
    /// landed, 1 when it left the queue without landing, 2 on an error (such as
    /// a PR that was never queued) and 3 on `--timeout`.
    Wait(wait::WaitArgs),
    /// Build, test and land batches until the queue is empty. Exits 0 when done,
    /// 2 on an error and 3 when PRs are held because main fails its own tests.
    Run {
        /// Shell command that tests a candidate, run in a worktree of it with
        /// `YONK_QUEUE_BASE` (the main it was built on), `YONK_QUEUE_CANDIDATE`
        /// and `YONK_QUEUE_PRS` set [default: yonk verify --base "$YONK_QUEUE_BASE"].
        #[arg(long)]
        test_cmd: Option<String>,
        /// Test a PR that failed on its own up to this many more times before
        /// ejecting it; if a run passes, it lands and is reported as flaky.
        #[arg(long, value_name = "N", default_value_t = 1)]
        retries: u32,
        /// Stop the test command and everything it started after this many
        /// seconds; the run counts as failed [default: no limit]. With a limit,
        /// Ctrl-C stops the queue but not a test command that is running.
        #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
        test_timeout: Option<u64>,
        /// Most PRs in one batch.
        #[arg(long, default_value_t = 8)]
        max_batch: usize,
        /// Stop after this many steps (builds), even if PRs remain.
        #[arg(long, default_value_t = 100)]
        max_steps: usize,
        /// Run one step only.
        #[arg(long)]
        once: bool,
        /// Eject PRs that `yonk check` finds would break main.
        #[arg(long)]
        strict_check: bool,
    },
}

pub fn run(args: QueueArgs) -> Result<ExitCode> {
    let repo = match &args.repo {
        Some(p) => p.clone(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    let git = Git { repo };
    let remote = args.remote.as_deref();
    let backend = |test_cmd: Option<String>, strict_check: bool| -> Result<GitBackend<'_>> {
        let yonk = std::env::current_exe().context("locating the yonk binary")?;
        Ok(GitBackend {
            git: &git,
            remote: args.remote.clone(),
            main: args.main.clone(),
            test_cmd: test_cmd.unwrap_or_else(|| git::default_test_cmd(&yonk)),
            yonk,
            strict_check: strict_check.then(semantic_check),
        })
    };
    match args.cmd {
        QueueCmd::Enqueue { pr, ref head } => {
            let head = match git.rev_parse(head)? {
                Some(h) => h,
                None => bail!("unknown revision `{head}`"),
            };
            let mut backend = backend(None, false)?;
            let tip = engine::Backend::tip(&mut backend)?;
            let touches = git::touches(&git, &tip, &head)?;
            let n = touches.len();
            update(&git, remote, &format!("enqueue #{pr}"), |s| {
                s.enqueue(Entry {
                    pr,
                    head: head.clone(),
                    touches: touches.clone(),
                })
            })?;
            println!("queued #{pr} at {} ({n} touches)", short(&head));
            Ok(ExitCode::SUCCESS)
        }
        QueueCmd::Dequeue { pr } => {
            let mut found = false;
            update(&git, remote, &format!("dequeue #{pr}"), |s| {
                found = s.remove(pr)
            })?;
            if found {
                println!("dequeued #{pr}");
                Ok(ExitCode::SUCCESS)
            } else {
                eprintln!("#{pr} is not queued");
                Ok(ExitCode::from(1))
            }
        }
        QueueCmd::Status { json } => {
            let stored = state::load(&git, remote)?;
            let next = stored.state.next_batch(8);
            // Only a note: never fail `status` over it.
            let broken = stored
                .commit
                .as_deref()
                .and_then(|at| state::last_hold(&git, at).ok().flatten())
                .map(|hold| hold.main)
                .filter(|main| {
                    let tip =
                        backend(None, false).and_then(|mut b| Ok(engine::Backend::tip(&mut b)?));
                    tip.map_or(true, |tip| tip == main.commit)
                });
            if json {
                let mut v = state::to_json(&stored.state);
                v["next_batch"] = json!(next);
                v["main_broken"] = match &broken {
                    Some(BrokenMain { commit, reason }) => {
                        json!({"commit": commit, "reason": reason})
                    }
                    None => json!(null),
                };
                let v = crate::json_out::stamp("queue-status", v);
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                if let Some(main) = &broken {
                    println!("{}", describe_broken(main));
                }
                println!(
                    "{} queued; next batch: {next:?}",
                    stored.state.entries.len()
                );
                for e in &stored.state.entries {
                    let touches: Vec<String> = e
                        .touches
                        .iter()
                        .map(|t| match &t.entity {
                            Some(n) => format!("{}:{n}", t.path),
                            None => t.path.clone(),
                        })
                        .collect();
                    println!("  #{} {} {}", e.pr, short(&e.head), touches.join(" "));
                }
                // Only a note: never fail `status` over it.
                let flaky = stored
                    .commit
                    .as_deref()
                    .and_then(|at| state::flaky_landings(&git, at).ok())
                    .unwrap_or_default();
                for ev in stored.state.log.iter().rev().take(10) {
                    let note = match ev {
                        Event::Landed { commit, .. } => flaky
                            .iter()
                            .find(|(landed, _)| landed == commit)
                            .map(|(_, reason)| flaky_note(reason)),
                        Event::Ejected { .. } => None,
                    };
                    println!("  {}{}", describe(ev), note.unwrap_or_default());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        QueueCmd::Wait(ref args) => wait::run(&git, remote, args),
        QueueCmd::Run {
            ref test_cmd,
            retries,
            test_timeout,
            max_batch,
            max_steps,
            once,
            strict_check,
        } => {
            let mut backend = backend(test_cmd.clone(), strict_check)?;
            let options = Options {
                retries,
                test_timeout: test_timeout.map(Duration::from_secs),
            };
            let steps = if once { 1 } else { max_steps };
            // A hold is only good for the tests that found main broken.
            let tests = format!("{:?} {}", options.test_timeout, backend.test_cmd);
            // Hashed only when a hold is read or saved: most runs have none.
            let tests_id = || -> Result<String> {
                let id = git.run_stdin(&["hash-object", "--stdin"], tests.as_bytes())?;
                Ok(id.trim().to_string())
            };
            let mut watch = MainWatch::default();
            for n in 0..steps {
                let stored = state::load(&git, remote)?;
                if n == 0 {
                    let at = stored.commit.as_deref();
                    // Only saves work: never fail the run over it.
                    let hold = at.and_then(|at| state::last_hold(&git, at).ok().flatten());
                    let same_tests =
                        |hold: &state::Hold| tests_id().is_ok_and(|id| id == hold.tests);
                    if let Some(hold) = hold.filter(same_tests) {
                        watch = MainWatch::resume(hold.main, hold.held, &stored.state);
                    }
                }
                let mut state = stored.state.clone();
                let progress = engine::step_holding(
                    &mut state,
                    &mut backend,
                    max_batch,
                    &options,
                    &mut watch,
                )?;
                let Outcome { step, flaky } = match progress {
                    Progress::Done(outcome) => outcome,
                    Progress::Held { ref main, .. } | Progress::Stopped(ref main) => {
                        let broken = describe_broken(main);
                        match progress {
                            Progress::Held { pr, .. } => println!("held #{pr}: {broken}"),
                            _ => println!("{broken}; every queued PR is held"),
                        }
                        let why = state::hold_message(&state::Hold {
                            main: main.clone(),
                            tests: tests_id()?,
                            held: watch.held().to_vec(),
                        });
                        let old = stored.commit.as_deref();
                        if state::save(&git, remote, old, &state, &why).is_err() {
                            update(&git, remote, &why, |s| s.splits.clear())?;
                        }
                        if matches!(progress, Progress::Stopped(_)) {
                            break;
                        }
                        continue;
                    }
                };
                let note = flaky.as_ref().map(|f| flaky_note(&f.reason));
                println!("{}{}", describe_step(&step), note.unwrap_or_default());
                let why = match (&step, &flaky) {
                    (Step::Idle, _) => break,
                    (Step::MainMoved, _) => continue,
                    (Step::Landed { commit, .. }, Some(f)) => {
                        state::flaky_message(commit, &f.reason)
                    }
                    // Clears a hold recorded for this same commit.
                    (Step::Ejected { .. }, _) => match watch.passed() {
                        Some(main) => state::main_message(main, None),
                        None => "run".into(),
                    },
                    _ => "run".into(),
                };
                // Save; if the queue changed meanwhile (an enqueue during the
                // test run), apply the same outcome to the new state.
                if state::save(&git, remote, stored.commit.as_deref(), &state, &why).is_err() {
                    update(&git, remote, &why, |s| apply(s, &step))?;
                }
            }
            Ok(match watch.broken() {
                Some(_) => ExitCode::from(MAIN_BROKEN),
                None => ExitCode::SUCCESS,
            })
        }
    }
}

/// The `--strict-check` hook: reject a PR that `yonk check` says breaks main.
/// A both-edited note is no break: it asks for a review, and two changes to
/// one function are common when many PRs land. The tests decide on those.
fn semantic_check() -> Check {
    Box::new(|repo, tip, head| {
        let report = crate::check_cmd::check_refs(repo, tip, head).map_err(Error::other)?;
        let breaks: Vec<_> = report
            .findings
            .iter()
            .filter(|l| l.finding.kind != FindingKind::BothEdited)
            .collect();
        Ok(breaks.first().map(|first| {
            format!(
                "yonk check: {} finding(s), first: {}",
                breaks.len(),
                first.finding.message
            )
        }))
    })
}

/// Load, change and save the queue, retrying a few times if another
/// process saved in between.
fn update(
    git: &Git,
    remote: Option<&str>,
    why: &str,
    mut change: impl FnMut(&mut engine::State),
) -> Result<()> {
    let mut last = None;
    for _ in 0..5 {
        let stored = state::load(git, remote)?;
        let mut state = stored.state;
        change(&mut state);
        match state::save(git, remote, stored.commit.as_deref(), &state, why) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e.into()),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("saving the queue failed")))
}

fn short(id: &str) -> &str {
    &id[..id.len().min(10)]
}

fn flaky_note(reason: &str) -> String {
    format!(" (flaky: passed on retry after {reason})")
}

fn describe_broken(main: &BrokenMain) -> String {
    format!("main is broken at {}: {}", short(&main.commit), main.reason)
}

fn describe(ev: &Event) -> String {
    match ev {
        Event::Landed { prs, commit, .. } => format!("landed {prs:?} as {}", short(commit)),
        Event::Ejected { pr, reason } => format!("ejected #{pr}: {reason}"),
    }
}

fn describe_step(step: &Step) -> String {
    match step {
        Step::Idle => "queue empty".into(),
        Step::Landed { prs, commit, .. } => {
            let prs: Vec<String> = prs.iter().map(|(p, _)| format!("#{p}")).collect();
            format!("landed {} as {}", prs.join(" "), short(commit))
        }
        Step::Ejected { pr, reason, .. } => format!("ejected #{pr}: {reason}"),
        Step::Split {
            left,
            right,
            reason,
        } => format!("batch failed ({reason}); bisecting {left:?} | {right:?}"),
        Step::MainMoved => "main moved before landing; rebuilding".into(),
    }
}
