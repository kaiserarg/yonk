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
//!   A test command that exits with 75 could not test, because CI is down:
//!   nobody is blamed, and the run tries again a few times ([`outage`]). One
//!   that exits with 78 is set up wrong, which is an error.
//!   `--stop-after` ends a run in time for what it pushes with, such as a token
//!   that lasts an hour ([`yonk_core::queue::time_limit`]).
//!   Exit codes: 0 done, 2 error, 3 PRs are held because main is broken, 4 the
//!   tests could not run.
//!   With `--ci-changes send-back`, a PR that changes GitHub workflows or
//!   actions is ejected before any test ([`ci_files`]).
//!   With `--verify-cmd`, an entry lands only if that command confirms it, when
//!   its batch is built and again right before the push
//!   ([`yonk_core::queue::verify`]).
//!   With `--reviews`, a PR that a `review` rule of the policy matches waits in
//!   its place until a person has approved it ([`yonk_core::queue::reviews`]).
//!   With `--method squash` each PR lands as one commit instead of a merge
//!   commit; the commits are built before the tests.
//! - `yonk queue status` and `yonk queue dequeue --pr N`. `status --pr N` says
//!   why the PR was ejected: the failing tests, the end of the log, the clash.
//!   `status --mine` says what became of the PRs this agent queued ([`mine`]).
//!   `--fix-command` runs the caller's command on a PR that was sent back and
//!   queues what it committed ([`fix`]).
//!   With `--record`, each PR that lands or is sent back gets an entry in the
//!   audit log ([`yonk_core::queue::record`]).
//! - `yonk queue pause --reason WHY` stops all landing until `yonk queue
//!   resume`; with `--drain`, what is queued still lands ([`pause`]).
//! - `yonk queue stats` sums up what the queue did over a period ([`stats`]).
//! - `yonk queue wait --pr N` ends when the PR has landed or was ejected.
//! - `yonk queue init` writes the GitHub workflow that runs all this ([`init`]).
//!
//! With `--remote origin` the queue ref, main and PR heads are fetched from
//! and pushed to the remote (what the GitHub Action in `action/queue` does);
//! without it the local refs are used. The queue itself is
//! [`yonk_core::queue`]; see [`engine`] for the invariant.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use yonk_core::checks::FindingKind;
use yonk_core::failure::{ReasonKind, Report, Stage};
use yonk_core::policy::ActorKind;
use yonk_core::queue::blame::FailedBatch;
use yonk_core::queue::ci_files;
use yonk_core::queue::engine::{
    self, apply, BrokenMain, Entry, Event, MainWatch, Options, Outcome, Progress, Step, Waiting,
};
use yonk_core::queue::git::{self, Check, Git, GitBackend, QuickBackend};
use yonk_core::queue::pause::{left_out, Pause};
use yonk_core::queue::policy::{Actors, GitQueue, PolicyBackend};
use yonk_core::queue::record::{Record, RecordBackend};
use yonk_core::queue::reviews::Reviews;
use yonk_core::queue::size::{self, Sizes};
use yonk_core::queue::slots::Slots;
use yonk_core::queue::time_limit::TimeLimit;
use yonk_core::queue::train::{Train, Turn};
use yonk_core::queue::verify::{Verify, VerifyBackend};
use yonk_core::queue::{state, Error};

use crate::policy_cmd::Actor;

pub mod env;
mod fix;
mod from_mergify;
pub mod init;
pub mod mine;
mod outage;
pub(crate) mod pause;
mod recheck;
pub mod send;
pub use send::{Note, Told};
pub mod stats;
pub mod wait;
pub mod watch;

/// `yonk queue run` stopped with PRs held because main fails its own tests.
const MAIN_BROKEN: u8 = 3;

/// `yonk queue run` stopped because the tests could not run.
const UNTESTED: u8 = 4;

/// The exit code after Ctrl-C, as a shell reports a process it ended.
const INTERRUPTED: u8 = 130;

/// A secret for `--verify-cmd` alone, such as a token. No other command that the
/// queue starts gets it.
const VERIFY_TOKEN: &str = "YONK_QUEUE_VERIFY_TOKEN";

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
    /// Stop landing, such as for a release or an incident. PRs can still join and
    /// leave the queue and keep their order, but `run` starts no batch and lands
    /// nothing until `yonk queue resume`, on every machine. A batch that is
    /// being tested may finish its test; if it passes, it is tested again after
    /// the resume.
    Pause(pause::PauseArgs),
    /// Let a paused queue land again. Start `yonk queue run` then: this doesn't.
    Resume {
        /// Who resumes it [default: Git's user.name].
        #[arg(long, value_name = "NAME")]
        by: Option<String>,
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
    /// Merge past landings of main again with this yonk and list those that
    /// come out differently. Changes no ref, worktree or index. Exit 1 if one
    /// differs.
    Recheck(recheck::RecheckArgs),
    /// Wait until a PR has landed, or print why it was ejected. Exits 0 when it
    /// landed, 1 when it left the queue without landing, 2 on an error (such as
    /// a PR that was never queued) and 3 on `--timeout`.
    Wait(wait::WaitArgs),
    /// Build, test and land batches until the queue is empty. Exits 0 when done
    /// or when the queue is paused, 2 on an error, 3 when PRs are held because
    /// main fails its own tests and 4 when the tests could not run (see
    /// `--test-cmd`).
    Run {
        /// Shell command that tests a candidate, run in a worktree of it with
        /// `YONK_QUEUE_BASE` (the main it was built on), `YONK_QUEUE_CANDIDATE`
        /// and `YONK_QUEUE_PRS` set. Exit code 0 passes and any other fails, but
        /// 75 means that it could not test, such as when CI is down: nobody is
        /// sent back, every PR keeps its place, and the batch is tried again
        /// after 30 s and 60 s; then the run ends with exit code 4. 78 means
        /// that the command is set up wrong: the run stops with an error
        /// [default: yonk verify --base "$YONK_QUEUE_BASE"].
        #[arg(long)]
        test_cmd: Option<String>,
        /// Shell command for a quick check, such as `npm run typecheck`, run
        /// like the test command: on each PR alone on main before it joins a
        /// batch, and on the batch before its tests. A PR that fails it is
        /// ejected without a full test run. `--retries`, `--test-timeout` and the
        /// exit codes 75 and 78 apply to it too [default: no quick check].
        #[arg(long, value_name = "CMD")]
        quick_cmd: Option<String>,
        /// Test a PR that failed on its own up to this many more times before
        /// ejecting it; if a run passes, it lands and is reported as flaky.
        #[arg(long, value_name = "N", default_value_t = 1)]
        retries: u32,
        /// Stop the test command and everything it started after this many
        /// seconds; the run counts as failed [default: no limit]. With a limit,
        /// Ctrl-C stops the queue but not a test command that is running,
        /// except with `--parallel` or `--stop-after`, where it stops them all.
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
        /// Start no new batch once this many seconds have passed, such as when
        /// the key to push with lasts only an hour. The batch being tested goes
        /// on if the last full test fits in what is left: a fifth of SECS more,
        /// so 10 minutes after 3000. With no earlier test it goes on too. Else
        /// its tests are stopped, nobody is sent back and every PR keeps its
        /// place. The run says how many wait and exits 0. Ctrl-C then stops the
        /// test commands too [default: no limit].
        #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
        stop_after: Option<u64>,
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
        /// What GitHub answered about the reviews of the queued PRs, one JSON
        /// object per line: the GitHub Action writes this file. A PR that a
        /// `review` rule of `.yonk/policy.json` matches then waits in its place
        /// until a person has approved its head, also when the file says
        /// nothing about it [default: such a PR is ejected].
        #[arg(long, value_name = "FILE")]
        reviews: Option<PathBuf>,
        /// Shell command that confirms the queued PRs, such as one that asks
        /// GitHub: whoever can push can write the queue, so an entry alone
        /// proves nothing. It runs when a batch is built, before any code of the
        /// PRs, and again right before the push, with
        /// `{"target":"main","entries":[{"pr":7,"head":"<commit>"}]}` on stdin.
        /// It answers with the entries to eject:
        /// `{"drop":[{"pr":7,"head":"<commit>","reason":"..."}]}`; an empty list
        /// confirms them all. Exit code 75 means that it could not find out:
        /// nothing lands, nobody is ejected, and the batch is tried again as for
        /// `--test-cmd`. Any other failure or answer stops the run with an
        /// error. `YONK_QUEUE_VERIFY_TOKEN` is passed on to this command only
        /// [default: the queue is trusted].
        #[arg(long, value_name = "CMD")]
        verify_cmd: Option<String>,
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
        /// is a warning and changes nothing. With `--watch-only`, it posts what
        /// would have become of each batch, marked `watch_only`; for a PR that
        /// would be sent back, also `conflict`, `check` or `tests`, and the
        /// numbers of the PRs it clashes with.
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

/// Names the pull requests that broke a batch; none if it can't tell.
type Culprits = fn(&FailedBatch<'_>) -> yonk_core::queue::Result<Vec<engine::Blamed>>;

static CULPRITS: OnceLock<Culprits> = OnceLock::new();

/// For a program with extensions: `yonk queue run` asks `culprits` who broke a
/// batch whose tests failed, and sends those back. When it names nobody, and
/// without it, the batch is split in halves. Call it before
/// [`start`](crate::start); the first call wins.
pub fn blame_with(culprits: Culprits) {
    let _ = CULPRITS.set(culprits);
}

static TELL: OnceLock<send::Tell> = OnceLock::new();

/// For a program with extensions: `yonk queue run` calls `tell` once for each
/// full test run, of a batch or of main alone, and once for each step after its
/// batch report ([`Told`]). With `--report-url`, and not `--watch-only`, a
/// [`Note`] it returns is posted there; else nothing is posted. Neither the
/// note nor an error changes what the queue does; an error is a warning. The
/// call is awaited, so keep it short. Call this before
/// [`start`](crate::start); the first call wins.
pub fn tell_with(tell: send::Tell) {
    let _ = TELL.set(tell);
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
            let paused = update_paused(&git, remote, &why, |s| {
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
            if let Some(pause) = paused {
                println!("{}", pause::describe_for(&pause, pr, &head));
            }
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
        QueueCmd::Pause(ref args) => pause::pause(&git, remote, args),
        QueueCmd::Resume { ref by } => pause::resume(&git, remote, by.as_deref()),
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
            // Likewise. Without queued PRs nothing waits.
            let outage = stored
                .commit
                .as_deref()
                .filter(|_| !stored.state.entries.is_empty())
                .and_then(|at| state::last_outage(&git, at).ok().flatten());
            let outage = outage.as_ref();
            if let Some(pr) = pr {
                return pr_status(&git, &stored, broken.as_ref(), outage, pr, json);
            }
            if json {
                let v = status_json(&stored, broken.as_ref(), outage);
                let v = crate::json_out::stamp("queue-status", v);
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                if let Some(pause) = &stored.pause {
                    println!("{}", pause::describe(pause));
                }
                if let Some(main) = &broken {
                    println!("{}", describe_broken(main));
                }
                if let Some(outage) = outage {
                    println!("{}", outage::describe(outage));
                }
                let next = pause::next_batch(&stored);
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
                for w in stored_waiting(&git, &stored) {
                    println!("  #{} waits: {}", w.pr, w.reason);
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
        QueueCmd::Recheck(ref args) => recheck::run(&git, remote, main, args),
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
            stop_after,
            parallel,
            adaptive_batch,
            once,
            strict_check,
            watch_only,
            method,
            ci_changes,
            ref reviews,
            ref verify_cmd,
            ref fix_command,
            fix_timeout,
            ref report_url,
            record,
        } => {
            let time_limit = stop_after.map(|s| Arc::new(TimeLimit::new(Duration::from_secs(s))));
            // Before any command is started below, so that none inherits it.
            let token = std::env::var(VERIFY_TOKEN);
            std::env::remove_var(VERIFY_TOKEN);
            let verify = match verify_cmd {
                Some(cmd) if cmd.trim().is_empty() => {
                    bail!("`--verify-cmd` is blank; leave it out to trust the queue")
                }
                Some(cmd) => {
                    let token = token.ok().map(|token| (VERIFY_TOKEN.to_string(), token));
                    Some(Verify::new(cmd, token.into_iter().collect()))
                }
                None => None,
            };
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
            let own_groups = train_mode || time_limit.is_some();
            // One handler for the whole run: see `on_stop_signal`.
            if watch_only {
                watch::on_stop_signal(&git, &interrupted)?;
            } else if own_groups {
                let flag = Arc::clone(&interrupted);
                on_stop_signal(move || flag.store(true, Ordering::SeqCst))?;
            }
            if own_groups {
                // The test commands run in process groups of their own, which
                // Ctrl-C doesn't reach: the queue stops them.
                let slots = Slots::new(if train_mode { parallel } else { 1 });
                real.inner.slots = slots.stop_on(Arc::clone(&interrupted));
            }
            if let Some(limit) = &time_limit {
                let slots = std::mem::take(&mut real.inner.slots);
                real.inner.slots = slots.stop_after(Arc::clone(limit));
            }
            // Before any test command starts: it takes the OIDC variables out
            // of the environment they would inherit.
            let url = report_url.as_deref().filter(|url| !url.is_empty());
            let mut sender = send::Sender::new(url, watch_only, TELL.get().copied());
            if let Some(observer) = sender.as_ref().and_then(send::Sender::observer) {
                let slots = std::mem::take(&mut real.inner.slots);
                real.inner.slots = slots.tell_with(observer);
            }
            if let Some(culprits) = CULPRITS.get() {
                let slots = std::mem::take(&mut real.inner.slots);
                real.inner.slots = slots.blame_with(Box::new(culprits));
            }
            let record = (record && !watch_only).then(Record::new);
            if let Some(record) = &record {
                let check = real.inner.strict_check.take();
                real.inner.strict_check = check.map(|check| record.timed(check));
            }
            // The policy is outside the trial, so that it reads the tip the
            // trial would have moved main to.
            let actors = Actors::default();
            // Read before any code of a PR runs, which could change the file.
            let reviews = reviews.as_deref().map(read_reviews);
            let reviews = reviews.as_ref();
            let mut backend: Box<dyn engine::Backend + '_> = match (watch_only, &record) {
                (true, _) => {
                    let trial = watch::WatchBackend::new(real, &interrupted);
                    let trial = VerifyBackend::new(trial, verify.clone());
                    Box::new(judged(trial, &actors, reviews))
                }
                (false, None) => {
                    let verified = VerifyBackend::new(real, verify.clone());
                    Box::new(judged(verified, &actors, reviews))
                }
                (false, Some(record)) => {
                    let recorded = RecordBackend::new(real, record.clone());
                    // Around it: recording pushes main itself.
                    let verified = VerifyBackend::new(recorded, verify.clone());
                    let policed = judged(verified, &actors, reviews);
                    Box::new(policed.note_rules(record.applied()))
                }
            };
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
            let mut waiter = outage::Waiter::new(&git, remote, watch_only, &interrupted)?;
            let mut watch = MainWatch::default();
            let (mut out_of_steps, mut gave_up) = (true, false);
            // A trial's queue, changed in memory only.
            let mut trial: Option<state::Stored> = None;
            let mut train = train_mode.then(|| Train::limited(steps));
            let (mut taken, mut first) = (0, true);
            let mut noted = Noted::default();
            let mut paused = None;
            // With `--stop-after`: whether that ended the run, and whether a
            // batch came to an end before.
            let (mut out_of_time, mut finished) = (false, false);
            loop {
                // What the last step found, before the queue is loaded again.
                note_waiting(&git, remote, watch_only, &backend.waiting(), &mut noted);
                let late = time_limit.as_ref().is_some_and(|limit| limit.passed());
                let done = match &mut train {
                    Some(train) => {
                        if late {
                            train.start_no_more();
                        }
                        train.is_done()
                    }
                    None => late || taken >= steps,
                };
                // Sending back who broke the last batch is part of its step.
                if (done && !watch.sends_back()) || interrupted.load(Ordering::SeqCst) {
                    out_of_time = late;
                    // Not in time for another try: that is for the next run, and
                    // a program that starts it must know that CI is down.
                    if late && waiter.going_on() {
                        watch::say(
                            watch_only,
                            "stopped: the time limit passed before CI was back",
                        );
                        gave_up = true;
                    }
                    break;
                }
                taken += 1;
                let stored = match trial.take() {
                    Some(stored) => stored,
                    None => match state::load(&git, remote) {
                        Ok(stored) => stored,
                        // The queue is on the server that is down.
                        Err(e) if waiter.going_on() => {
                            taken -= 1;
                            let e = anyhow::Error::from(e);
                            if waiter.again(&format!("the queue can't be read: {e:#}"), &[]) {
                                continue;
                            }
                            gave_up = true;
                            break;
                        }
                        Err(e) => return Err(e.into()),
                    },
                };
                let mut sizes_now = None;
                let left_out = match left_out(&stored) {
                    Ok(left_out) => left_out,
                    Err(pause) => {
                        // Only the batch that would land next may end its test.
                        let ending = |train: &mut Train| train.finish_head(&mut *backend);
                        if !train.as_mut().is_some_and(ending) {
                            paused = Some(pause.clone());
                            break;
                        }
                        sizes_now = Some(Sizes { batch: 1, train: 1 });
                        pause.waiting(&stored.state)
                    }
                };
                if std::mem::take(&mut first) {
                    let at = stored.commit.as_deref();
                    // Only saves work: never fail the run over it.
                    let hold = at.and_then(|at| state::last_hold(&git, at).ok().flatten());
                    let same_tests =
                        |hold: &state::Hold| tests_id().is_ok_and(|id| id == hold.tests);
                    if let Some(hold) = hold.filter(same_tests) {
                        // One that waits is not left to try: with the others
                        // held, the run must start over.
                        let mut to_try = stored.state.clone();
                        for waiting in stored_waiting(&git, &stored) {
                            to_try.remove(waiting.pr);
                        }
                        for (pr, _) in &left_out {
                            to_try.remove(*pr);
                        }
                        watch = MainWatch::resume(hold.main, hold.held, &to_try);
                    }
                    // Likewise.
                    let passes = at
                        .zip(quick_id.as_deref())
                        .and_then(|(at, id)| last_quick_passes(&git, at, id));
                    if let Some((main, heads)) = passes {
                        watch.remember_quick(&main, &heads);
                    }
                }
                watch.leave_out(left_out);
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
                let sizes = sizes_now.unwrap_or(sizes);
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
                        // Who is sent back now is of the batch before.
                        if let Some(sender) = sender.as_mut().filter(|_| !watch.sends_back()) {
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
                if own_groups && !landed {
                    std::thread::sleep(INTERRUPT_GRACE);
                    if interrupted.load(Ordering::SeqCst) {
                        break;
                    }
                }
                match (&stepped, &sender) {
                    (Err(e), _) if TimeLimit::stopped(e) => {
                        out_of_time = true;
                        // A trial goes on with what it had.
                        trial = watch_only.then_some(stored);
                        break;
                    }
                    (Err(_), Some(sender)) => sender.error(),
                    _ => {}
                }
                let (progress, mut report) = match stepped {
                    Ok(stepped) => stepped,
                    // No verdict: the state is as it was, and so is a trial's.
                    Err(Error::Untested { reason, prs }) => {
                        taken -= 1;
                        if !waiter.again(&reason, &prs) {
                            gave_up = true;
                            break;
                        }
                        if watch_only {
                            trial = Some(stored);
                        }
                        continue;
                    }
                    // Set during the test. While the queue drains, only this
                    // batch may not land: go on with the others.
                    Err(Error::Paused(pause)) if pause.drain.is_some() => {
                        watch::say(
                            watch_only,
                            &format!("not landed: {}", pause::describe(&pause)),
                        );
                        continue;
                    }
                    Err(Error::Paused(pause)) => {
                        paused = Some(*pause);
                        break;
                    }
                    Err(e) => return Err(e.into()),
                };
                waiter.over();
                finished = true;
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
                            if let (Progress::Held { pr, .. }, Some(sender)) = (&progress, &sender)
                            {
                                sender.held(*pr);
                            }
                            if matches!(progress, Progress::Stopped(_)) {
                                out_of_steps = false;
                                break;
                            }
                            trial = Some(state::Stored {
                                state,
                                commit: stored.commit,
                                pause: stored.pause,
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
                let waiting = match step {
                    Step::Idle => backend.waiting(),
                    _ => Vec::new(),
                };
                let still = match (&step, &stored.pause) {
                    // Also those that wait for the resume.
                    (Step::Idle, Some(_)) => state.entries.len(),
                    _ => waiting.len(),
                };
                let called_off = verify.as_ref().is_some_and(Verify::called_off);
                let line = line.unwrap_or_else(|| match still {
                    0 if step == Step::MainMoved && called_off => {
                        "a pull request changed before landing; rebuilding".into()
                    }
                    0 => match &step {
                        Step::Split {
                            left,
                            right,
                            reason,
                        } if watch.sends_back() => format!(
                            "batch failed ({reason}); sending back {right:?}, then testing {left:?}"
                        ),
                        _ => describe_step(&step),
                    },
                    1 => "1 pull request still queued, waiting".into(),
                    n => format!("{n} pull requests still queued, waiting"),
                });
                note_waiting(&git, remote, watch_only, &waiting, &mut noted);
                watch::say(watch_only, &(line + &note.unwrap_or_default()));
                if let (Step::Idle, Some(pause)) = (&step, &stored.pause) {
                    watch::say(watch_only, &pause::describe(pause));
                }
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
                    if let Some(sender) = &sender {
                        sender.step(&step, report.as_ref());
                    }
                    if step == Step::Idle {
                        out_of_steps = false;
                        break;
                    }
                    trial = Some(state::Stored {
                        state,
                        commit: stored.commit,
                        pause: stored.pause,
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
                            sender.step(&step, None);
                        }
                        continue;
                    }
                    (Step::Landed { commit, .. }, Some(f)) => state::flaky_message(commit, f),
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
                    sender.step(&step, report);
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
            let waiting = backend.waiting();
            note_waiting(&git, remote, watch_only, &waiting, &mut noted);
            if let (Some(reviews), false) = (reviews, watch_only) {
                if let Err(e) = note_approved(&git, remote, reviews, &waiting) {
                    eprintln!("yonk: warning: can't save which PRs are approved: {e:#}");
                }
            }
            if interrupted.load(Ordering::SeqCst) {
                eprintln!("yonk: interrupted; the test commands were stopped");
                return Ok(ExitCode::from(INTERRUPTED));
            }
            if gave_up {
                return Ok(ExitCode::from(UNTESTED));
            }
            if let Some(pause) = paused {
                watch::say(watch_only, &pause::describe(&pause));
                return Ok(ExitCode::SUCCESS);
            }
            if let (true, Some(limit)) = (out_of_time, &time_limit) {
                let stored = match trial {
                    Some(stored) => stored,
                    None => state::load(&git, remote)?,
                };
                let held = watch.held().iter();
                let mut later: Vec<(u64, String)> = held.cloned().collect();
                later.extend(waiting.iter().map(|w| (w.pr, w.head.clone())));
                let pause = stored.pause.as_ref();
                later.extend(pause.map_or_else(Vec::new, |p| p.waiting(&stored.state)));
                let (line, go_on) =
                    describe_late(limit.limit(), &stored.state.entries, &later, finished);
                if let Some(pause) = pause {
                    watch::say(watch_only, &pause::describe(pause));
                }
                watch::say(watch_only, &line);
                // Others are still to be tried: the run has not found out yet
                // whether main holds them all up.
                if go_on {
                    return Ok(ExitCode::SUCCESS);
                }
            } else if out_of_steps {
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

/// Call `stop` on another thread at Ctrl-C and SIGTERM, and at a hangup unless
/// this process was started with that ignored, as `nohup` does: then it stays
/// ignored, here and in the commands the queue runs. Once in a process: Windows
/// takes no second handler, so a second one is an error everywhere.
fn on_stop_signal(stop: impl FnMut() + Send + 'static) -> Result<()> {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        bail!("the Ctrl-C handler is installed already");
    }
    install_stop_handler(stop)
}

#[cfg(unix)]
fn install_stop_handler(mut stop: impl FnMut() + Send + 'static) -> Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = vec![SIGINT, SIGTERM];
    if !hangup_ignored() {
        signals.push(SIGHUP);
    }
    let mut signals =
        signal_hook::iterator::Signals::new(signals).context("installing the Ctrl-C handler")?;
    std::thread::Builder::new()
        .name("signals".to_string())
        .spawn(move || signals.forever().for_each(|_| stop()))
        .context("starting the Ctrl-C handler")?;
    Ok(())
}

/// Windows has no SIGHUP to leave alone.
#[cfg(not(unix))]
fn install_stop_handler(stop: impl FnMut() + Send + 'static) -> Result<()> {
    ctrlc::set_handler(stop).context("installing the Ctrl-C handler")
}

/// Whether this process ignores SIGHUP. Only `unsafe` code can ask the system,
/// but a child inherits it: a shell that hangs up on itself lives on if so.
/// Ask before a handler is installed, which a child doesn't inherit.
#[cfg(unix)]
fn hangup_ignored() -> bool {
    use std::process::{Command, Stdio};
    Command::new("sh")
        .args(["-c", "kill -s HUP $$"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// `inner`, under the policy.
fn judged<B: GitQueue>(inner: B, actors: &Actors, reviews: Option<&Reviews>) -> PolicyBackend<B> {
    let backend = PolicyBackend::new(inner, actors.clone());
    match reviews {
        Some(reviews) => backend.with_reviews(reviews.clone()),
        None => backend,
    }
}

/// The answers in the file `path`. Without it nothing is approved, and the PRs
/// that need that wait.
fn read_reviews(path: &Path) -> Reviews {
    let text = std::fs::read(path).unwrap_or_else(|e| {
        eprintln!(
            "yonk: warning: can't read the reviews in {}: {e}",
            path.display()
        );
        Vec::new()
    });
    Reviews::parse(&String::from_utf8_lossy(&text))
}

/// What [`note_waiting`] has done in this run.
#[derive(Default)]
struct Noted {
    said: Vec<Waiting>,
    saved: Vec<Waiting>,
}

/// Say which PRs wait, and save it for `status`, as far as `noted` has neither.
/// They stay queued either way, so a failure to save is only a warning, given
/// once with the line about the PR; the next call tries to save it again.
fn note_waiting(
    git: &Git,
    remote: Option<&str>,
    trial: bool,
    waiting: &[Waiting],
    noted: &mut Noted,
) {
    let without = |done: &[Waiting]| -> Vec<Waiting> {
        let new = waiting.iter().filter(|w| !done.contains(w));
        new.cloned().collect()
    };
    let to_say = without(&noted.said);
    let waits = if trial { "would wait" } else { "waits" };
    for w in &to_say {
        watch::say(trial, &format!("#{} {waits}: {}", w.pr, w.reason));
    }
    let warn = !to_say.is_empty();
    noted.said.extend(to_say);
    let to_save = without(&noted.saved);
    if trial || to_save.is_empty() {
        return;
    }
    let saved = state::load(git, remote)
        .map_err(anyhow::Error::from)
        .and_then(|stored| {
            // Most runs find what the last one did.
            let known = stored_waiting(git, &stored);
            let mut new = to_save.clone();
            new.retain(|w| !known.contains(w));
            if new.is_empty() {
                return Ok(());
            }
            update(git, remote, &state::wait_message(&new, &[]), |_| {})
        });
    match saved {
        Ok(()) => noted.saved.extend(to_save),
        Err(e) if warn => eprintln!("yonk: warning: can't save which PRs wait: {e:#}"),
        Err(_) => {}
    }
}

/// Take back what earlier runs saved about PRs that `reviews` has an approval
/// for and that are still queued, such as while main is broken.
fn note_approved(
    git: &Git,
    remote: Option<&str>,
    reviews: &Reviews,
    waiting: &[Waiting],
) -> Result<()> {
    let stored = state::load(git, remote)?;
    let known = stored_waiting(git, &stored);
    let approved = |w: &&Waiting| {
        let entry = stored.state.entries.iter().find(|e| e.pr == w.pr);
        entry.is_some_and(|e| reviews.missing(e).is_none())
            && !waiting.iter().any(|now| now.pr == w.pr)
    };
    let done: Vec<(u64, String)> = known
        .iter()
        .filter(approved)
        .map(|w| (w.pr, w.head.clone()))
        .collect();
    if done.is_empty() {
        return Ok(());
    }
    update(git, remote, &state::wait_message(&[], &done), |_| {})
}

/// The queued PRs that waited when a run looked at them last. Only a note:
/// none if it can't be read.
fn stored_waiting(git: &Git, stored: &state::Stored) -> Vec<Waiting> {
    let at = stored.commit.as_deref();
    at.and_then(|at| state::waiting(git, at, &stored.state).ok())
        .unwrap_or_default()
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
fn status_json(
    stored: &state::Stored,
    broken: Option<&BrokenMain>,
    outage: Option<&state::Outage>,
) -> serde_json::Value {
    let mut v = state::to_json(&stored.state);
    // The stored version only warns older yonks; this document's stays 1.
    v["version"] = json!(1);
    v["next_batch"] = json!(pause::next_batch(stored));
    v["pause"] = json!(stored.pause.as_ref().map(pause::to_json));
    v["main_broken"] = match broken {
        Some(BrokenMain { commit, reason }) => json!({"commit": commit, "reason": reason}),
        None => json!(null),
    };
    v["outage"] = match outage {
        Some(outage) => json!({"since": outage.since, "reason": outage.reason}),
        None => json!(null),
    };
    v
}

/// `yonk queue status --pr N`.
fn pr_status(
    git: &Git,
    stored: &state::Stored,
    broken: Option<&BrokenMain>,
    outage: Option<&state::Outage>,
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
    let waiting = stored_waiting(git, stored).into_iter().find(|w| w.pr == pr);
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
        let mut v = pr_json(stored, broken, outage, pr, event, failure);
        if let Some(repair) = repair {
            v["pr_status"]["repair"] = json!(repair);
        }
        if let Some(waiting) = waiting {
            v["pr_status"]["waiting"] = json!(waiting.reason);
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
        if let Some(pause) = &stored.pause {
            println!("{}", pause::pr_line(pause, entry));
        }
        if let Some(main) = broken {
            println!("{}", describe_broken(main));
        }
        // One that waits for an approval doesn't wait for CI.
        if let (Some(outage), None) = (outage, &waiting) {
            println!("{}", outage::describe(outage));
        }
    } else if let Some(at) = event {
        println!("{}", describe(&state.log[at]));
    }
    // Before the report: the Action's comment reads these up to the first blank line.
    if let Some(waiting) = waiting {
        println!("Waiting: {}", waiting.reason);
    }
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
    stored: &state::Stored,
    broken: Option<&BrokenMain>,
    outage: Option<&state::Outage>,
    pr: u64,
    event: Option<usize>,
    failure: Option<state::Failure>,
) -> serde_json::Value {
    let mut v = status_json(stored, broken, outage);
    let event = event.map(|at| v["log"][at].clone());
    v["pr_status"] = json!({
        "pr": pr,
        "queued": stored.state.entries.iter().any(|e| e.pr == pr),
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
    Ok(pr_json(&stored, broken.as_ref(), None, pr, event, failure))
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
    change: impl FnMut(&mut engine::State),
) -> Result<()> {
    update_paused(git, remote, why, change).map(|_| ())
}

/// [`update`], and the pause that the queue is in.
fn update_paused(
    git: &Git,
    remote: Option<&str>,
    why: &str,
    mut change: impl FnMut(&mut engine::State),
) -> Result<Option<Pause>> {
    let mut last = None;
    for _ in 0..5 {
        let stored = state::load(git, remote)?;
        let mut state = stored.state;
        change(&mut state);
        match state::save(git, remote, stored.commit.as_deref(), &state, why) {
            Ok(_) => return Ok(stored.pause),
            Err(e) => last = Some(e.into()),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("saving the queue failed")))
}

fn short(id: &str) -> &str {
    // Not a slice: a forged head can hold any text.
    id.get(..10).unwrap_or(id)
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

/// The last line of a run that its time `limit` stopped with `left` in the
/// queue, and whether a next run could go on at once. Those in `later` can't:
/// they wait for an approval, a resume or another main. The Action reads how the
/// line starts and ends.
fn describe_late(
    limit: Duration,
    left: &[Entry],
    later: &[(u64, String)],
    finished: bool,
) -> (String, bool) {
    let waits = |e: &&Entry| {
        later
            .iter()
            .any(|(pr, head)| *pr == e.pr && *head == e.head)
    };
    match (left.len(), left.iter().filter(waits).count()) {
        (0, _) => return (describe_step(&Step::Idle), false),
        (1, 1) => return ("1 pull request still queued, waiting".into(), false),
        (n, later) if n == later => {
            return (format!("{n} pull requests still queued, waiting"), false)
        }
        _ => {}
    }
    let prs: Vec<String> = left.iter().map(|e| format!("#{}", e.pr)).collect();
    let none = if finished {
        ""
    } else {
        "; no batch was finished"
    };
    let line = format!(
        "stopped for the time limit of {} s; {} still queued: {}{none}",
        limit.as_secs(),
        prs.len(),
        prs.join(" ")
    );
    (line, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    use crate::test_support::TempDir;

    /// The queue that [`culprits`] pauses when it blames PR 912.
    static TO_PAUSE: OnceLock<PathBuf> = OnceLock::new();

    /// Knows only PRs 902 and 912, so that no other test in this process is
    /// affected.
    fn culprits(failed: &FailedBatch<'_>) -> yonk_core::queue::Result<Vec<engine::Blamed>> {
        if failed.batch.iter().any(|e| e.pr == 912) {
            queue(TO_PAUSE.get().unwrap(), &["pause", "--reason", "freeze"]);
        }
        let guilty = failed.batch.iter().filter(|e| [902, 912].contains(&e.pr));
        let blamed = guilty.map(|e| {
            let mut report = Report::new(Stage::Tests);
            report.set_log(&failed.log().unwrap_or_default());
            engine::Blamed {
                pr: e.pr,
                reason: "it broke the batch".into(),
                report,
            }
        });
        Ok(blamed.collect())
    }

    /// `yonk queue` in this process, on the queue of the repository `repo`.
    #[track_caller]
    fn queue(repo: &Path, args: &[&str]) {
        let argv = ["yonk", "queue", "-C", repo.to_str().unwrap()]
            .into_iter()
            .chain(args.iter().copied());
        let cli = crate::Cli::try_parse_from(argv).unwrap();
        let crate::Cmd::Queue(args) = cli.command else {
            panic!("not a queue command");
        };
        assert_eq!(run(args).unwrap(), ExitCode::SUCCESS);
    }

    /// A repository with `prs` queued; each adds a file named like itself.
    fn queue_of(name: &str, prs: &[&str]) -> (TempDir, Git) {
        let dir = TempDir::new(name);
        let git = Git {
            repo: dir.path().to_path_buf(),
        };
        git.run(&["init", "-q", "-b", "main"]).unwrap();
        git.run(&["commit", "-q", "--allow-empty", "-m", "init"])
            .unwrap();
        for pr in prs {
            git.run(&["checkout", "-q", "--detach", "main"]).unwrap();
            std::fs::write(dir.path().join(pr), "x\n").unwrap();
            git.run(&["add", "-A"]).unwrap();
            git.run(&["commit", "-q", "-m", pr]).unwrap();
            queue(dir.path(), &["enqueue", "--pr", pr, "--head", "HEAD"]);
        }
        (dir, git)
    }

    /// The function a program gave to [`blame_with`] is asked by `queue run`,
    /// and `--once` also sends back whom it names.
    #[test]
    fn a_program_can_name_who_broke_the_batch() {
        blame_with(culprits);
        let (dir, git) = queue_of("queue-blame-with", &["901", "902", "903"]);
        let step = ["run", "--once", "--test-cmd", "echo ran; [ ! -e 902 ]"];

        queue(dir.path(), &step);
        let stored = state::load(&git, None).unwrap();
        assert_eq!(stored.state.splits, [[901, 903]]);
        assert_eq!(
            stored.state.log,
            [Event::Ejected {
                pr: 902,
                reason: "it broke the batch".into()
            }]
        );
        let failures = state::load_failures(&git, &stored.commit.unwrap()).unwrap();
        assert_eq!(failures.len(), 1);

        queue(dir.path(), &step);
        let state = state::load(&git, None).unwrap().state;
        assert!(state.entries.is_empty());
        assert!(matches!(&state.log[1], Event::Landed { prs, .. } if *prs == [901, 903]));
    }

    /// A pause after the batch was split by blame, before the blamed PR was
    /// sent back: the run stops there. Who was blamed is forgotten, so after
    /// the resume each part is tested again.
    #[test]
    fn a_pause_between_the_blame_and_the_send_back_stops_the_run() {
        blame_with(culprits);
        let (dir, git) = queue_of("queue-blame-pause", &["911", "912", "913"]);
        TO_PAUSE.set(dir.path().to_path_buf()).unwrap();
        let runs = dir.path().join(".git/runs");
        let test = format!(
            "echo \"${{YONK_QUEUE_PRS:-main}}\" >> '{}'; [ ! -e 912 ]",
            runs.display()
        );
        let run = ["run", "--retries", "0", "--test-cmd", &test];
        let main = git.run(&["rev-parse", "main"]).unwrap();
        let tested = || {
            let log = std::fs::read_to_string(&runs).unwrap();
            std::fs::remove_file(&runs).unwrap();
            log
        };

        queue(dir.path(), &run);
        assert_eq!(tested(), "911 912 913\nmain\n");
        let stored = state::load(&git, None).unwrap();
        assert!(stored.pause.is_some());
        let queued: Vec<u64> = stored.state.entries.iter().map(|e| e.pr).collect();
        assert_eq!(queued, [911, 912, 913]);
        assert_eq!(stored.state.splits, [vec![911, 913], vec![912]]);
        assert_eq!(stored.state.log, []);
        assert_eq!(git.run(&["rev-parse", "main"]).unwrap(), main);

        queue(dir.path(), &["resume"]);
        queue(dir.path(), &run);
        let state = state::load(&git, None).unwrap().state;
        assert!(state.entries.is_empty());
        assert!(matches!(&state.log[0], Event::Landed { prs, .. } if *prs == [911, 913]));
        assert!(matches!(&state.log[1], Event::Ejected { pr: 912, reason }
            if reason != "it broke the batch"));
        assert_eq!(state.log.len(), 2);
        assert_eq!(tested(), "911 913\n912\nmain\n");
    }
}
