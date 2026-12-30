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
//!   `--quick-cmd` names a cheap check, such as a type check. It runs on each
//!   PR alone on main before the batch is built, and on the batch before its
//!   tests, so a PR that doesn't compile costs no full test run. Heads that
//!   passed alone are kept in the messages of the queue ref until main moves.
//!   Exit codes: 0 done, 2 error, 3 PRs are held because main is broken.
//!   With `--method squash` each PR lands as one commit instead of a merge
//!   commit; the commits are built before the tests.
//! - `yonk queue status` and `yonk queue dequeue --pr N`. `status --pr N` says
//!   why the PR was ejected: the failing tests, the end of the log, the clash.
//!   `status --mine` says what became of the PRs this agent queued ([`mine`]).
//! - `yonk queue stats` sums up what the queue did over a period ([`stats`]).
//! - `yonk queue wait --pr N` ends when the PR has landed or was ejected.
//! - `yonk queue init` writes the GitHub workflow that runs all this ([`init`]).
//!
//! With `--remote origin` the queue ref, main and PR heads are fetched from
//! and pushed to the remote (what the GitHub Action in `action/queue` does);
//! without it the local refs are used. The queue itself is
//! [`yonk_core::queue`]; see [`engine`] for the invariant.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use yonk_core::checks::FindingKind;
use yonk_core::failure::{Report, Stage};
use yonk_core::queue::engine::{
    self, apply, BrokenMain, Entry, Event, MainWatch, Options, Outcome, Progress, Step,
};
use yonk_core::queue::git::{self, Check, Git, GitBackend, QuickBackend};
use yonk_core::queue::{state, Error};

pub mod env;
pub mod init;
pub mod mine;
pub mod stats;
pub mod wait;
pub mod watch;

/// `yonk queue run` stopped with PRs held because main fails its own tests.
const MAIN_BROKEN: u8 = 3;

/// The values of `run --method`.
#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum Method {
    Merge,
    Squash,
}

impl From<Method> for git::Method {
    fn from(method: Method) -> git::Method {
        match method {
            Method::Merge => git::Method::Merge,
            Method::Squash => git::Method::Squash,
        }
    }
}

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
    /// The branch PRs land on [default: main].
    #[arg(long, global = true)]
    pub main: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum QueueCmd {
    /// Write the GitHub workflow that runs the queue, .github/workflows/yonk-queue.yml.
    /// The main branch, the toolchains and the test command come from this
    /// repository; without tests to run it stops.
    Init(init::InitArgs),
    /// Add a PR to the queue (again, after a new push: it goes to the back).
    Enqueue {
        /// PR number.
        #[arg(long)]
        pr: u64,
        /// The PR's head commit.
        #[arg(long, default_value = "HEAD")]
        head: String,
        /// For an urgent PR: put it ahead of the queued PRs and of the halves
        /// of a split batch, to be built next, with the same tests. The batch
        /// being tested is not interrupted, and urgent PRs keep their order of
        /// arrival.
        #[arg(long)]
        front: bool,
        /// The PR's title, for its commit with `run --method squash` [default:
        /// the subject of its first commit].
        #[arg(long)]
        title: Option<String>,
    },
    /// Take a PR out of the queue.
    Dequeue {
        #[arg(long)]
        pr: u64,
    },
    /// Show the queue, the next batch and recent events.
    Status {
        /// Show only this PR, and why it failed if it was ejected: the stage,
        /// the failing tests, the end of the log and what it clashed with. The
        /// queue keeps this for the last 50 ejected PRs in `refs/yonk/queue`,
        /// where anyone who can read the repository can read it. What looks
        /// like a secret is removed from the log first, but that can miss
        /// some: don't print secrets in tests.
        #[arg(long, value_name = "N")]
        pr: Option<u64>,
        /// Show what became of the PRs this agent queued from this clone:
        /// landed and as which commit, sent back and why, or still queued. A PR
        /// that left the queue is shown once, then forgotten (not with
        /// `--dry-run`, `--budget` or `--cursor`). Prints nothing if there is
        /// none. The agent is $YONK_AGENT_ID, else $YONK_AGENT, else the
        /// worktree's `yonk.agent` setting, else the worktree path.
        #[arg(long, conflicts_with = "pr")]
        mine: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show what the queue did over a period: the PRs that landed and in how many
    /// batches, those sent back and why, retries, how long main was held as
    /// broken, and the time from queued to landed.
    Stats(stats::StatsArgs),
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
        /// Shell command for a quick check, such as `npm run typecheck`, run
        /// like the test command: on each PR alone on main before it joins a
        /// batch, and on the batch before its tests. A PR that fails it is
        /// ejected without a full test run. `--retries` and `--test-timeout`
        /// apply to it too [default: no quick check].
        #[arg(long, value_name = "CMD")]
        quick_cmd: Option<String>,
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
        /// How PRs land: `merge` keeps their commits under one merge commit
        /// each; `squash` puts one commit per PR on main, with its title,
        /// number and `Co-authored-by` lines. The tests run on those commits.
        #[arg(long, value_enum, default_value_t = Method::Merge)]
        method: Method,
        /// Eject PRs that `yonk check` finds would break main.
        #[arg(long)]
        strict_check: bool,
        /// Try the queue: build and test as usual, and print what would land
        /// and what would be sent back, and why. Main, the queue and the pull
        /// requests stay as they are. The test commands do run.
        #[arg(long)]
        watch_only: bool,
    },
}

pub fn run(args: QueueArgs) -> Result<ExitCode> {
    let repo = match &args.repo {
        Some(p) => p.clone(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    if let QueueCmd::Init(a) = &args.cmd {
        return init::run(&repo, args.main.as_deref(), a);
    }
    let git = Git { repo };
    let main = args.main.as_deref().unwrap_or("main");
    let remote = args.remote.as_deref();
    let functions = Functions::default();
    let backend = |test_cmd: Option<String>, strict_check: bool| -> Result<GitBackend<'_>> {
        let yonk = std::env::current_exe().context("locating the yonk binary")?;
        Ok(GitBackend {
            git: &git,
            remote: args.remote.clone(),
            main: main.to_string(),
            test_cmd: test_cmd.unwrap_or_else(|| git::default_test_cmd(&yonk)),
            yonk,
            strict_check: strict_check.then(|| semantic_check(functions.clone())),
        })
    };
    match args.cmd {
        QueueCmd::Init(_) => unreachable!("handled above"),
        QueueCmd::Enqueue {
            pr,
            ref head,
            front,
            ref title,
        } => {
            let head = match git.rev_parse(head)? {
                Some(h) => h,
                None => bail!("unknown revision `{head}`"),
            };
            let mut backend = backend(None, false)?;
            let tip = engine::Backend::tip(&mut backend)?;
            let touches = git::touches(&git, &tip, &head)?;
            let n = touches.len();
            update(&git, remote, &format!("enqueue #{pr}"), |s| {
                let entry = Entry {
                    pr,
                    head: head.clone(),
                    touches: touches.clone(),
                };
                match front {
                    true => s.enqueue_front(entry),
                    false => s.enqueue(entry),
                }
                if let Some(title) = title.as_deref().filter(|t| !t.trim().is_empty()) {
                    s.titles.insert(pr, title.to_string());
                }
            })?;
            // The PR is queued: a note that can't be written is no failure.
            if let Err(e) = mine::remember(&git, pr, &head, remote, main) {
                eprintln!("yonk: warning: `yonk queue status --mine` won't show #{pr}: {e:#}");
            }
            let urgent = if front { ", urgent" } else { "" };
            println!("queued #{pr} at {} ({n} touches){urgent}", short(&head));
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
        QueueCmd::Status { pr, mine, json } => {
            if mine {
                return mine::run(&git, remote, json);
            }
            let stored = state::load(&git, remote)?;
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
            if let Some(pr) = pr {
                return pr_status(&git, &stored, broken.as_ref(), pr, json);
            }
            if json {
                let v = status_json(&stored.state, broken.as_ref());
                let v = crate::json_out::stamp("queue-status", v);
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                if let Some(main) = &broken {
                    println!("{}", describe_broken(main));
                }
                let next = stored.state.next_batch(8);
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
                    let urgent = match stored.state.urgent.contains(&e.pr) {
                        true => "urgent ",
                        false => "",
                    };
                    let touches = touches.join(" ");
                    println!("  #{} {} {urgent}{touches}", e.pr, short(&e.head));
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
        QueueCmd::Stats(ref args) => stats::run(&git, remote, args, || {
            Ok(engine::Backend::tip(&mut backend(None, false)?)?)
        }),
        QueueCmd::Wait(ref args) => wait::run(&git, remote, args),
        QueueCmd::Run {
            ref test_cmd,
            ref quick_cmd,
            retries,
            test_timeout,
            max_batch,
            max_steps,
            once,
            strict_check,
            watch_only,
            method,
        } => {
            if quick_cmd.as_ref().is_some_and(|cmd| cmd.trim().is_empty()) {
                bail!("`--quick-cmd` is blank; leave it out to run no quick check");
            }
            let real = QuickBackend {
                inner: backend(test_cmd.clone(), strict_check)?,
                quick_cmd: quick_cmd.clone(),
                method: method.into(),
            };
            let test_cmd = real.inner.test_cmd.clone();
            let mut backend: Box<dyn engine::Backend + '_> = match watch_only {
                true => Box::new(watch::WatchBackend::new(real, &git)?),
                false => Box::new(real),
            };
            let options = Options {
                retries,
                test_timeout: test_timeout.map(Duration::from_secs),
            };
            let steps = if once { 1 } else { max_steps };
            // A hold is only good for the tests that found main broken.
            let mut tests = format!("{:?} {test_cmd}", options.test_timeout);
            if let Some(cmd) = quick_cmd {
                // No argument can hold a NUL, so no test command looks like this.
                tests.push_str(&format!("\0{cmd:?}"));
            }
            // Hashed only when a hold is read or saved: most runs have none.
            let tests_id = || hash(&git, &tests);
            let quick_id = match quick_cmd {
                Some(cmd) => Some(hash(&git, cmd)?),
                None => None,
            };
            let with_passes = |why: String, watch: &MainWatch| match &quick_id {
                Some(id) => with_quick_passes(why, id, watch),
                None => why,
            };
            let mut watch = MainWatch::default();
            let mut out_of_steps = true;
            // A trial's queue, changed in memory only.
            let mut trial: Option<state::Stored> = None;
            for n in 0..steps {
                let stored = match trial.take() {
                    Some(stored) => stored,
                    None => state::load(&git, remote)?,
                };
                if n == 0 {
                    let at = stored.commit.as_deref();
                    // Only saves work: never fail the run over it.
                    let hold = at.and_then(|at| state::last_hold(&git, at).ok().flatten());
                    let same_tests =
                        |hold: &state::Hold| tests_id().is_ok_and(|id| id == hold.tests);
                    if let Some(hold) = hold.filter(same_tests) {
                        watch = MainWatch::resume(hold.main, hold.held, &stored.state);
                    }
                    // Likewise.
                    let passes = at
                        .zip(quick_id.as_deref())
                        .and_then(|(at, id)| last_quick_passes(&git, at, id));
                    if let Some((main, heads)) = passes {
                        watch.remember_quick(&main, &heads);
                    }
                }
                let mut state = stored.state.clone();
                let (progress, mut report) = engine::step_reported(
                    &mut state,
                    &mut *backend,
                    max_batch,
                    &options,
                    &mut watch,
                )?;
                let Outcome { step, flaky } = match progress {
                    Progress::Done(outcome) => outcome,
                    Progress::Held { ref main, .. } | Progress::Stopped(ref main) => {
                        let broken = describe_broken(main);
                        let (hold, held) = match watch_only {
                            true => ("would hold", "would be held"),
                            false => ("held", "is held"),
                        };
                        let line = match progress {
                            Progress::Held { pr, .. } => format!("{hold} #{pr}: {broken}"),
                            _ => format!("{broken}; every queued PR {held}"),
                        };
                        watch::say(watch_only, &line);
                        if watch_only {
                            if matches!(progress, Progress::Stopped(_)) {
                                out_of_steps = false;
                                break;
                            }
                            trial = Some(state::Stored {
                                state,
                                commit: stored.commit,
                            });
                            continue;
                        }
                        let why = state::hold_message(&state::Hold {
                            main: main.clone(),
                            tests: tests_id()?,
                            held: watch.held().to_vec(),
                        });
                        let why = with_passes(why, &watch);
                        let old = stored.commit.as_deref();
                        if state::save(&git, remote, old, &state, &why).is_err() {
                            update(&git, remote, &why, |s| s.splits.clear())?;
                        }
                        if matches!(progress, Progress::Stopped(_)) {
                            out_of_steps = false;
                            break;
                        }
                        continue;
                    }
                };
                if let (Step::Ejected { reason, .. }, Some(report)) = (&step, &mut report) {
                    functions.add_to(report, reason);
                }
                let note = flaky.as_ref().map(|f| flaky_note(&f.reason));
                let line = watch_only.then(|| watch::would(&step)).flatten();
                let line = line.unwrap_or_else(|| describe_step(&step));
                watch::say(watch_only, &(line + &note.unwrap_or_default()));
                if watch_only {
                    if step == Step::Idle {
                        out_of_steps = false;
                        break;
                    }
                    trial = Some(state::Stored {
                        state,
                        commit: stored.commit,
                    });
                    continue;
                }
                let why = match (&step, &flaky) {
                    (Step::Idle, _) => {
                        out_of_steps = false;
                        break;
                    }
                    (Step::MainMoved, _) => continue,
                    (Step::Landed { commit, .. }, Some(f)) => {
                        state::flaky_message(commit, &f.reason)
                    }
                    // Clears a hold recorded for this same commit, unless PRs
                    // are held on it now.
                    (Step::Ejected { .. }, _) => {
                        let passed = watch.passed().or(watch.quick_main_passed());
                        match passed.filter(|_| watch.broken().is_none()) {
                            Some(main) => state::main_message(main, None),
                            None => "run".into(),
                        }
                    }
                    _ => "run".into(),
                };
                let why = with_passes(why, &watch);
                // Save; if the queue changed meanwhile (an enqueue during the
                // test run), apply the same outcome to the new state.
                let (old, report) = (stored.commit.as_deref(), report.as_ref());
                if state::save_step(&git, remote, old, &state, &why, &step, report).is_err() {
                    save_again(&git, remote, &why, &step, report)?;
                }
            }
            if out_of_steps {
                // Loaded again: a PR may have been queued during the last step.
                // Only a note: the steps are done, so never fail the run over it.
                let left = match trial {
                    Some(stored) => Ok(stored),
                    None => state::load(&git, remote),
                };
                match left {
                    Ok(stored) => {
                        watch::say(watch_only, &describe_stop(steps, &stored.state.entries))
                    }
                    Err(e) => {
                        let e = anyhow::Error::from(e);
                        eprintln!("yonk: warning: can't tell which PRs are still queued: {e:#}");
                    }
                }
            }
            Ok(match watch.broken() {
                Some(_) => ExitCode::from(MAIN_BROKEN),
                None => ExitCode::SUCCESS,
            })
        }
    }
}

/// The Git hash of `text`, to name a command by one word.
fn hash(git: &Git, text: &str) -> Result<String> {
    let id = git.run_stdin(&["hash-object", "--stdin"], text.as_bytes())?;
    Ok(id.trim().to_string())
}

/// Marks the line of a saved state's message that lists the heads that passed
/// the quick check alone: `<main> <hash of the command> <head>...`. The state
/// file has no place for it: older versions of yonk must still read it.
const QUICK: &str = "Yonk-Quick: ";

/// `why`, with the quick passes in `watch` as its last line. They come last
/// because [`state::last_hold`] reads the line right after main's result.
fn with_quick_passes(mut why: String, id: &str, watch: &MainWatch) -> String {
    if let Some((main, heads)) = watch.quick_passes() {
        // A message of one line has no body yet.
        why.push_str(if why.contains('\n') { "\n" } else { "\n\n" });
        why.push_str(&format!("{QUICK}{main} {id} {}", heads.join(" ")));
    }
    why
}

/// The heads that passed the quick check named `id`, and the main they passed
/// on, as recorded last up to the state commit `at`. They only save work, so
/// any error counts as none.
fn last_quick_passes(git: &Git, at: &str, id: &str) -> Option<(String, Vec<String>)> {
    let grep = format!("--grep={QUICK}");
    let args = ["log", "--fixed-strings", &grep, "-n", "100"];
    let messages = git.run(&[&args[..], &["--format=%B", at, "--"]].concat());
    messages.ok()?.lines().find_map(|line| {
        let mut words = line.strip_prefix(QUICK)?.split(' ');
        let main = words.next()?.to_string();
        (words.next()? == id).then(|| (main, words.map(str::to_string).collect()))
    })
}

/// What `yonk queue status --json` prints, with or without `--pr`.
fn status_json(state: &engine::State, broken: Option<&BrokenMain>) -> serde_json::Value {
    let mut v = state::to_json(state);
    // The stored version only warns older yonks; this document's stays 1.
    v["version"] = json!(1);
    v["next_batch"] = json!(state.next_batch(8));
    v["main_broken"] = match broken {
        Some(BrokenMain { commit, reason }) => json!({"commit": commit, "reason": reason}),
        None => json!(null),
    };
    v
}

/// `yonk queue status --pr N`.
fn pr_status(
    git: &Git,
    stored: &state::Stored,
    broken: Option<&BrokenMain>,
    pr: u64,
    json: bool,
) -> Result<ExitCode> {
    let state = &stored.state;
    let entry = state.entries.iter().find(|e| e.pr == pr);
    let event = state.log.iter().rposition(|ev| match ev {
        Event::Landed { prs, .. } => prs.contains(&pr),
        Event::Ejected { pr: ejected, .. } => *ejected == pr,
    });
    // Unreadable failures must not hide the rest.
    let failures = match &stored.commit {
        Some(at) => state::load_failures(git, at).unwrap_or_else(|e| {
            let e = anyhow::Error::from(e);
            eprintln!("yonk: warning: the stored failures can't be read: {e:#}");
            Vec::new()
        }),
        None => Vec::new(),
    };
    let failure = failures.into_iter().rfind(|f| f.pr == pr);
    if entry.is_none() && event.is_none() && failure.is_none() {
        bail!("#{pr} is not queued, and no recent queue event names it");
    }
    if json {
        let mut v = status_json(state, broken);
        let event = event.map(|at| v["log"][at].clone());
        v["pr_status"] = json!({
            "pr": pr,
            "queued": entry.is_some(),
            "event": event,
            "failure": failure.map(|f| f.report),
        });
        let v = crate::json_out::stamp("queue-status", v);
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(entry) = entry {
        let urgent = match state.urgent.contains(&pr) {
            true => ", urgent",
            false => "",
        };
        println!("#{pr} is queued at {}{urgent}", short(&entry.head));
        if let Some(main) = broken {
            println!("{}", describe_broken(main));
        }
    } else if let Some(at) = event {
        println!("{}", describe(&state.log[at]));
    }
    if let Some(failure) = failure {
        if entry.is_some() {
            println!("It failed before it was queued again:");
        }
        print!("\n{}", failure.report.to_markdown());
    }
    Ok(ExitCode::SUCCESS)
}

/// The function each rejection by [`semantic_check`] is about, by its reason:
/// a [`Check`] can only return the reason.
#[derive(Clone, Default)]
struct Functions(Arc<Mutex<BTreeMap<String, String>>>);

impl Functions {
    /// Longest `path::function` a report shows whole.
    const LONGEST: usize = 160;

    fn insert(&self, reason: &str, path: Option<&str>, symbol: &str) {
        let function = match path {
            Some(path) if path.len() + 2 + symbol.len() <= Self::LONGEST => {
                format!("{path}::{symbol}")
            }
            _ => symbol.to_string(),
        };
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(reason.to_string(), function);
    }

    /// Name the function in the report of a PR ejected for `reason`.
    fn add_to(&self, report: &mut Report, reason: &str) {
        if report.stage() != Stage::SemanticCheck {
            return;
        }
        let pr = report.clash().and_then(|c| c.pr());
        // The queue adds the PR to the check's reason.
        let suffix = pr.map(|pr| format!(" (clashes with PR #{pr})"));
        let reason = suffix
            .and_then(|s| reason.strip_suffix(s.as_str()))
            .unwrap_or(reason);
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(function) = known.get(reason) {
            report.set_clash(pr, Some(function));
        }
    }
}

/// The `--strict-check` hook: reject a PR that `yonk check` says breaks main.
/// A both-edited note is no break: it asks for a review, and two changes to
/// one function are common when many PRs land. The tests decide on those.
fn semantic_check(functions: Functions) -> Check {
    Box::new(move |repo, tip, head| {
        let report = crate::check_cmd::check_refs(repo, tip, head).map_err(Error::other)?;
        let breaks: Vec<_> = report
            .findings
            .iter()
            .filter(|l| l.finding.kind != FindingKind::BothEdited)
            .collect();
        Ok(breaks.first().map(|first| {
            let finding = &first.finding;
            let reason = format!(
                "yonk check: {} finding(s), first: {}",
                breaks.len(),
                finding.message
            );
            functions.insert(&reason, finding.path.as_deref(), &finding.symbol);
            reason
        }))
    })
}

/// Save the outcome of a step on a queue that changed while the step ran.
fn save_again(
    git: &Git,
    remote: Option<&str>,
    why: &str,
    step: &Step,
    report: Option<&Report>,
) -> Result<()> {
    let mut last = None;
    for _ in 0..5 {
        let stored = state::load(git, remote)?;
        let mut state = stored.state;
        // A PR that was queued again with a new head, or taken out, was not
        // ejected: the report is not about it.
        let stale = match step {
            Step::Ejected { pr, head, .. } => {
                !state.entries.iter().any(|e| e.pr == *pr && e.head == *head)
            }
            _ => false,
        };
        apply(&mut state, step);
        let old = stored.commit.as_deref();
        let saved = match stale {
            true => state::save(git, remote, old, &state, why),
            false => state::save_step(git, remote, old, &state, why, step, report),
        };
        match saved {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e.into()),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("saving the queue failed")))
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

/// The last line of a run that used up its `steps` with `left` in the queue.
fn describe_stop(steps: usize, left: &[Entry]) -> String {
    if left.is_empty() {
        return describe_step(&Step::Idle);
    }
    let s = if steps == 1 { "" } else { "s" };
    let prs: Vec<String> = left.iter().map(|e| format!("#{}", e.pr)).collect();
    format!(
        "stopped after {steps} step{s}; {} still queued: {}",
        prs.len(),
        prs.join(" ")
    )
}
