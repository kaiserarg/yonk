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
//!   With `--ci-changes send-back`, a PR that changes GitHub workflows or
//!   actions is ejected before any test ([`ci_files`]).
//!   With `--method squash` each PR lands as one commit instead of a merge
//!   commit; the commits are built before the tests.
//! - `yonk queue status` and `yonk queue dequeue --pr N`. `status --pr N` says
//!   why the PR was ejected: the failing tests, the end of the log, the clash.
//!   `status --mine` says what became of the PRs this agent queued ([`mine`]).
//!   `--fix-command` runs the caller's command on a PR that was sent back and
//!   queues what it committed ([`fix`]).
//!   With `--record`, each PR that lands or is sent back gets an entry in the
//!   audit log ([`yonk_core::queue::record`]).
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use yonk_core::checks::FindingKind;
use yonk_core::failure::{ReasonKind, Report, Stage};
use yonk_core::policy::ActorKind;
use yonk_core::queue::ci_files;
use yonk_core::queue::engine::{
    self, apply, BrokenMain, Entry, Event, MainWatch, Options, Outcome, Progress, Step,
};
use yonk_core::queue::git::{self, Check, Git, GitBackend, QuickBackend};
use yonk_core::queue::policy::{Actors, PolicyBackend};
use yonk_core::queue::record::{Record, RecordBackend};
use yonk_core::queue::size::{self, Sizes};
use yonk_core::queue::slots::Slots;
use yonk_core::queue::train::{Train, Turn};
use yonk_core::queue::{state, Error};

use crate::policy_cmd::Actor;

pub mod env;
mod fix;
pub mod init;
pub mod mine;
pub mod send;
pub mod stats;
pub mod wait;
pub mod watch;

/// `yonk queue run` stopped with PRs held because main fails its own tests.
const MAIN_BROKEN: u8 = 3;

/// The exit code after Ctrl-C, as a shell reports a process it ended.
const INTERRUPTED: u8 = 130;

/// How long to give Ctrl-C to be noticed before a failure is recorded: what it
/// ended, such as a git command, must not send a PR back.
const INTERRUPT_GRACE: Duration = Duration::from_millis(50);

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

/// The values of `run --ci-changes`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiChanges {
    Allow,
    SendBack,
}

impl From<CiChanges> for ci_files::CiChanges {
    fn from(ci: CiChanges) -> ci_files::CiChanges {
        match ci {
            CiChanges::Allow => ci_files::CiChanges::Allow,
            CiChanges::SendBack => ci_files::CiChanges::SendBack,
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
        /// Who made the change, for the rules of `.yonk/policy.json`. The
        /// queue takes your word for it.
        #[arg(long, value_enum, default_value_t = Actor::Agent)]
        actor: Actor,
        /// Who queues it, such as a login, for the entries of `run --record`.
        /// The queue takes your word for it [default: only what `--actor`
        /// says].
        #[arg(long, value_name = "NAME")]
        by: Option<String>,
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
        /// Ctrl-C stops the queue but not a test command that is running,
        /// except with `--parallel`, where it stops them all.
        #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
        test_timeout: Option<u64>,
        /// Most PRs in one batch.
        #[arg(long, default_value_t = 8)]
        max_batch: usize,
        /// Stop after this many steps (builds), even if PRs remain. With
        /// `--parallel`, every batch that is started counts, also one that is
        /// cancelled later.
        #[arg(long, default_value_t = 100)]
        max_steps: usize,
        /// Test up to N batches at once, each built on the one before it, so
        /// that it lands with no rebuild if that one passes; if it fails, the
        /// later runs are thrown away. The test commands run side by side on
        /// this machine, each with `YONK_QUEUE_SLOT` (0 to N-1): give them
        /// their own ports, databases and build directories. Suggested: at
        /// most 4. `--once` and `--watch-only` test one batch at a time.
        #[arg(long, value_name = "N", default_value_t = 1,
              value_parser = clap::value_parser!(u64).range(1..))]
        parallel: u64,
        /// Make batches, and with `--parallel` the number tested at once,
        /// smaller while pull requests often fail their tests: from the last
        /// 20 that landed or failed them. `--max-batch` and `--parallel` stay
        /// the ceilings.
        #[arg(long)]
        adaptive_batch: bool,
        /// Run one step only.
        #[arg(long)]
        once: bool,
        /// How PRs land: `merge` keeps their commits under one merge commit
        /// each; `squash` puts one commit per PR on main, with its title,
        /// number and `Co-authored-by` lines. The tests run on those commits.
        #[arg(long, value_enum, default_value_t = Method::Merge)]
        method: Method,
        /// What to do with a PR that changes files in `.github/workflows/` or
        /// `.github/actions/`, so that a workflow testing it would run in the
        /// PR's own version. `allow` lands it like any other and says so;
        /// `send-back` ejects it before any test, for a person to land by hand,
        /// also when the files can't be compared with main's.
        #[arg(long, value_enum, default_value_t = CiChanges::Allow)]
        ci_changes: CiChanges,
        /// Eject PRs that `yonk check` finds would break main.
        #[arg(long)]
        strict_check: bool,
        /// Try the queue: build and test as usual, and print what would land
        /// and what would be sent back, and why. Main, the queue and the pull
        /// requests stay as they are. The test commands do run.
        #[arg(long)]
        watch_only: bool,
        /// Shell command, such as your coding agent, that may repair a PR sent
        /// back for a conflict, a finding or failed tests. It runs in a
        /// throwaway worktree of the PR's head, with what `status --pr N
        /// --json` prints on stdin and `YONK_QUEUE_BASE` set to main. If it
        /// exits 0 with new commits, they are pushed to the PR's branch (never
        /// forced) and queued again. Once per PR until a person queues it
        /// again; not for forks. It runs the PR's code with the rights of
        /// this job. Needs `--remote` [default: no repairs].
        #[arg(long, value_name = "CMD", conflicts_with = "watch_only")]
        fix_command: Option<String>,
        /// Stop the fix command and everything it started after this many
        /// seconds.
        #[arg(long, value_name = "SECS", requires = "fix_command", default_value_t = 900,
              value_parser = clap::value_parser!(u64).range(1..))]
        fix_timeout: u64,
        /// After each batch, post its result to this address, on a server you
        /// choose: commit ids, pull request numbers, the result and times, and
        /// no code or logs. It is signed with a GitHub Actions OIDC token for
        /// that audience, so it needs `id-token: write`; the test commands
        /// don't get that right. A report that fails, or takes over 10 seconds,
        /// is a warning and changes nothing. Ignored with `--watch-only`.
        #[arg(long, value_name = "URL")]
        report_url: Option<String>,
        /// Write one entry to the audit log for each PR that lands or is sent
        /// back: who queued it, the branches, the commit, the files, each check
        /// with its result and time, and the policy rules that applied; no
        /// code, diff or test output. Without `--remote` it is the log of this
        /// repository. With it, the log is in `refs/yonk/audit` there, and is
        /// pushed together with main: neither moves without the other. A log
        /// that was tampered with stops the run. `yonk audit` reads it.
        /// Ignored with `--watch-only`.
        #[arg(long)]
        record: bool,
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
            slots: Default::default(),
        })
    };
    match args.cmd {
        QueueCmd::Init(_) => unreachable!("handled above"),
        QueueCmd::Enqueue {
            pr,
            ref head,
            front,
            ref title,
            actor,
            ref by,
        } => {
            let head = match git.rev_parse(head)? {
                Some(h) => h,
                None => bail!("unknown revision `{head}`"),
            };
            let mut backend = backend(None, false)?;
            let tip = engine::Backend::tip(&mut backend)?;
            let touches = git::touches(&git, &tip, &head)?;
            let n = touches.len();
            let why = state::enqueue_message(pr, by.as_deref());
            update(&git, remote, &why, |s| {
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
                if actor != Actor::Agent {
                    s.actors.insert(pr, actor.into());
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
                    let actor = match stored.state.actors.get(&e.pr) {
                        Some(ActorKind::Human) => "human ",
                        Some(ActorKind::Bot) => "bot ",
                        Some(ActorKind::Agent) | None => "",
                    };
                    println!("  #{} {} {urgent}{actor}{touches}", e.pr, short(&e.head));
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
            parallel,
            adaptive_batch,
            once,
            strict_check,
            watch_only,
            method,
            ci_changes,
            ref fix_command,
            fix_timeout,
            ref report_url,
            record,
        } => {
            let steps = if once { 1 } else { max_steps };
            let parallel = usize::try_from(parallel).unwrap_or(usize::MAX);
            // A trial is serial, and so is a single step.
            let train_mode = parallel > 1 && !once && !watch_only;
            let interrupted = Arc::new(AtomicBool::new(false));
            let fix = match fix_command {
                Some(cmd) if cmd.trim().is_empty() => {
                    bail!("`--fix-command` is blank; leave it out to repair nothing")
                }
                Some(cmd) => Some(fix::Fix {
                    git: &git,
                    remote: remote.context(
                        "`--fix-command` needs `--remote`: it pushes a repair to the pull request's branch",
                    )?,
                    main,
                    cmd,
                    limit: Duration::from_secs(fix_timeout),
                    stop: &interrupted,
                }),
                None => None,
            };
            if quick_cmd.as_ref().is_some_and(|cmd| cmd.trim().is_empty()) {
                bail!("`--quick-cmd` is blank; leave it out to run no quick check");
            }
            let mut real = QuickBackend {
                inner: backend(test_cmd.clone(), strict_check)?,
                quick_cmd: quick_cmd.clone(),
                method: method.into(),
                ci_changes: ci_changes.into(),
            };
            let test_cmd = real.inner.test_cmd.clone();
            // For the notes on what landed: the engine has `real`.
            let reader = backend(None, strict_check)?;
            if train_mode {
                // The test commands run in process groups of their own, which
                // Ctrl-C doesn't reach: the queue stops them.
                let flag = Arc::clone(&interrupted);
                ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))
                    .context("installing the Ctrl-C handler")?;
                real.inner.slots = Slots::new(parallel).stop_on(Arc::clone(&interrupted));
            }
            let record = (record && !watch_only).then(Record::new);
            if let Some(record) = &record {
                let check = real.inner.strict_check.take();
                real.inner.strict_check = check.map(|check| record.timed(check));
            }
            // The policy is outside the trial, so that it reads the tip the
            // trial would have moved main to.
            let actors = Actors::default();
            let mut backend: Box<dyn engine::Backend + '_> = match (watch_only, &record) {
                (true, _) => Box::new(PolicyBackend::new(
                    watch::WatchBackend::new(real, &git)?,
                    actors.clone(),
                )),
                (false, None) => Box::new(PolicyBackend::new(real, actors.clone())),
                (false, Some(record)) => {
                    let recorded = RecordBackend::new(real, record.clone());
                    let policed = PolicyBackend::new(recorded, actors.clone());
                    Box::new(policed.note_rules(record.applied()))
                }
            };
            // Before any test command starts: it takes the OIDC variables out
            // of the environment they would inherit.
            let mut sender = report_url
                .as_deref()
                .filter(|url| !url.is_empty())
                .and_then(send::Sender::new)
                .filter(|_| !watch_only);
            if let Some(sender) = &sender {
                backend = sender.watch(backend);
            }
            let options = Options {
                retries,
                test_timeout: test_timeout.map(Duration::from_secs),
            };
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
            let mut train = train_mode.then(|| Train::limited(steps));
            let (mut taken, mut first) = (0, true);
            loop {
                let done = match &train {
                    Some(train) => train.is_done(),
                    None => taken == steps,
                };
                if done || interrupted.load(Ordering::SeqCst) {
                    break;
                }
                taken += 1;
                let stored = match trial.take() {
                    Some(stored) => stored,
                    None => state::load(&git, remote)?,
                };
                if std::mem::take(&mut first) {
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
                // Before either way of stepping: it may judge a PR.
                actors.set(&state.actors);
                if let Some(record) = &record {
                    record.set(&state, stored.commit.as_deref());
                }
                // Computed from the log as it is now.
                let sizes = match adaptive_batch {
                    true => size::sizes(&state.log, max_batch, parallel),
                    false => Sizes {
                        batch: max_batch,
                        train: parallel,
                    },
                };
                let stepped = match &mut train {
                    Some(train) => {
                        if let Some(sender) = &sender {
                            sender.head(train.head());
                        }
                        let turn =
                            train.advance(&mut state, &mut *backend, sizes, &options, &mut watch);
                        match turn {
                            // A run ended: look at the queue again.
                            Ok(Turn::Waiting) => continue,
                            Ok(Turn::Progress(progress, report)) => Ok((progress, report)),
                            Err(e) => Err(e),
                        }
                    }
                    None => {
                        if let Some(sender) = &mut sender {
                            sender.start();
                        }
                        engine::step_reported(
                            &mut state,
                            &mut *backend,
                            sizes.batch,
                            &options,
                            &mut watch,
                        )
                    }
                };
                // A landing is saved, whatever happened meanwhile.
                let landed = matches!(
                    &stepped,
                    Ok((
                        Progress::Done(Outcome {
                            step: Step::Landed { .. },
                            ..
                        }),
                        _
                    ))
                );
                if train_mode && !landed {
                    std::thread::sleep(INTERRUPT_GRACE);
                    if interrupted.load(Ordering::SeqCst) {
                        break;
                    }
                }
                if let (Err(_), Some(sender)) = (&stepped, &sender) {
                    sender.error();
                }
                let (progress, mut report) = stepped?;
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
                        if let (Progress::Held { pr, .. }, Some(sender)) = (&progress, &sender) {
                            sender.held(*pr);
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
                // With `send-back`, nothing that lands changed any.
                let ci_notes = match (&step, ci_changes) {
                    (Step::Landed { prs, commit, base }, CiChanges::Allow) => {
                        reader.ci_notes(base, commit, prs)
                    }
                    _ => Vec::new(),
                };
                for (pr, note) in &ci_notes {
                    watch::say(watch_only, &format!("#{pr}: {note}"));
                }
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
                    (Step::MainMoved, _) => {
                        if let Some(sender) = &sender {
                            sender.step(&step);
                        }
                        continue;
                    }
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
                let why = match &step {
                    Step::Landed { commit, .. } => state::with_ci_notes(why, commit, &ci_notes),
                    _ => why,
                };
                let why = with_passes(why, &watch);
                // Save; if the queue changed meanwhile (an enqueue during the
                // test run), apply the same outcome to the new state.
                let (old, report) = (stored.commit.as_deref(), report.as_ref());
                // `None`: what was ejected is no longer what was queued.
                let saved = state::save_step(&git, remote, old, &state, &why, &step, report)
                    .map(Some)
                    .or_else(|_| save_again(&git, remote, &why, &step, report));
                // Even if the queue could not be saved: main may have moved.
                if let Some(sender) = &sender {
                    sender.step(&step);
                }
                let saved = saved?;
                // Before a repair queues it again.
                if let (Some(record), Step::Ejected { pr, reason, .. }, Some(_)) =
                    (&record, &step, &saved)
                {
                    let refused = report.is_some_and(|r| r.stage() == Stage::SemanticCheck);
                    if let Some(entry) = stored.state.entries.iter().find(|e| e.pr == *pr) {
                        let reason = match refused {
                            true => without_finding(reason),
                            false => reason,
                        };
                        record.rejected(&reader, entry, reason, refused)?;
                    }
                }
                // Only a PR with a report failed a merge, a check or tests. No
                // repair is tried for the policy: a person decides those.
                let report = report.filter(|r| r.kind() != Some(ReasonKind::Policy));
                if let (Some(fix), Step::Ejected { pr, head, .. }, Some(at), Some(_)) =
                    (&fix, &step, &saved, report)
                {
                    let ejected = fix::Ejected {
                        pr: *pr,
                        head,
                        at,
                        before: &stored.state,
                    };
                    fix.run(&ejected, || Ok(backend.tip()?));
                }
            }
            if let Some(train) = &mut train {
                train.cancel(&mut *backend);
            }
            if interrupted.load(Ordering::SeqCst) {
                eprintln!("yonk: interrupted; the test commands were stopped");
                return Ok(ExitCode::from(INTERRUPTED));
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
    // Only a note, like the failures.
    let repair = stored
        .commit
        .as_deref()
        .and_then(|at| state::last_repair(git, at, pr).ok().flatten());
    // Likewise.
    let ci_note = match (entry, event.map(|at| &state.log[at]), &stored.commit) {
        (None, Some(Event::Landed { commit, .. }), Some(at)) => {
            state::ci_note(git, at, pr, commit).ok().flatten()
        }
        _ => None,
    };
    if entry.is_none() && event.is_none() && failure.is_none() {
        bail!("#{pr} is not queued, and no recent queue event names it");
    }
    if json {
        let mut v = pr_json(state, broken, pr, event, failure);
        if let Some(repair) = repair {
            v["pr_status"]["repair"] = json!(repair);
        }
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
    // Before the report: the Action's comment reads both up to the first blank line.
    if let Some(note) = ci_note {
        println!("{note}");
    }
    if let Some(repair) = repair {
        println!("Repair: {repair}");
    }
    if let Some(failure) = failure {
        if entry.is_some() {
            println!("It failed before it was queued again:");
        }
        print!("\n{}", failure.report.to_markdown());
    }
    Ok(ExitCode::SUCCESS)
}

/// The document of `yonk queue status --pr N --json`. `event` is the index of
/// the PR's last event in the log.
fn pr_json(
    state: &engine::State,
    broken: Option<&BrokenMain>,
    pr: u64,
    event: Option<usize>,
    failure: Option<state::Failure>,
) -> serde_json::Value {
    let mut v = status_json(state, broken);
    let event = event.map(|at| v["log"][at].clone());
    v["pr_status"] = json!({
        "pr": pr,
        "queued": state.entries.iter().any(|e| e.pr == pr),
        "event": event,
        "failure": failure.map(|f| f.report),
    });
    crate::json_out::stamp("queue-status", v)
}

/// [`pr_json`] of the queue on `remote` now, with main at `tip`: what the fix
/// command reads.
fn status_value(git: &Git, remote: &str, pr: u64, tip: &str) -> Result<serde_json::Value> {
    let stored = state::load(git, Some(remote))?;
    let at = stored.commit.as_deref();
    let broken = at
        .and_then(|at| state::last_hold(git, at).ok().flatten())
        .map(|hold| hold.main)
        .filter(|main| main.commit == tip);
    let event = stored.state.log.iter().rposition(|ev| match ev {
        Event::Landed { prs, .. } => prs.contains(&pr),
        Event::Ejected { pr: ejected, .. } => *ejected == pr,
    });
    let failures = at.and_then(|at| state::load_failures(git, at).ok());
    let failure = failures.and_then(|f| f.into_iter().rfind(|f| f.pr == pr));
    Ok(pr_json(&stored.state, broken.as_ref(), pr, event, failure))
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

/// Between the count and the first finding in the reason of
/// [`semantic_check`].
const FIRST_FINDING: &str = ", first: ";

/// The reason of [`semantic_check`] without the finding, which can quote code.
fn without_finding(reason: &str) -> &str {
    reason
        .split_once(FIRST_FINDING)
        .map_or(reason, |(count, _)| count)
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
                "yonk check: {} finding(s){FIRST_FINDING}{}",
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
) -> Result<Option<String>> {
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
            Ok(commit) => return Ok((!stale).then_some(commit)),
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
