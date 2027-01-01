//! The test commands of a [`GitBackend`](super::git::GitBackend) that run side
//! by side: one child per slot, each in its own worktree and process group.
//! No threads: the children are polled.
//!
//! Only the head's log is streamed, the run whose base is the tip of main. The
//! output of the others is shown once their base is main.
//!
//! A run that is cancelled, times out or is dropped has its whole process group
//! killed and its worktree removed. So do all of them once the flag given to
//! [`Slots::stop_on`] is set: a program's answer to Ctrl-C, which these groups
//! don't get.

use std::fs::File;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::blame::Culprits;
use super::engine::{Ended, Ticket, Verdict};
use super::error::{bail, Context, Result};
use super::git::{kill_group, log_report, outcome, TestLog, Worktree, LOG_ECHO};
use super::runs::{Observer, RunEnd, TestRun};
use super::time_limit::TimeLimit;
use crate::failure::Report;

/// How long to sleep between two looks at the running children.
const POLL: Duration = Duration::from_millis(20);

/// How many test commands a backend may run at once, and those that run now.
/// The default is one: the backend stays serial.
#[derive(Default)]
pub struct Slots {
    limit: usize,
    pool: Mutex<Pool>,
    stop: Arc<AtomicBool>,
    culprits: Option<Culprits>,
    time_limit: Option<Arc<TimeLimit>>,
    observer: Option<Observer>,
}

#[derive(Default)]
struct Pool {
    last_ticket: u64,
    /// The tip of main, as the backend last saw it.
    tip: String,
    running: Vec<Run>,
    done: Vec<Done>,
    /// How long each run that ended took, until [`Slots::took`] asks.
    took: Vec<(Ticket, Duration)>,
    /// The logs of ended runs that were not shown yet.
    unshown: Vec<Unshown>,
    /// The failed batches that nobody was asked about yet, oldest first.
    failed: Vec<FailedRun>,
    /// Whether [`Pool::over`] is to be filled: somebody is told.
    observed: bool,
    /// The runs that are over and were not told of yet.
    over: Vec<Over>,
}

/// A run that is over, as [`TestRun`] tells it.
struct Over {
    base: String,
    candidate: String,
    prs: Vec<u64>,
    took: Duration,
    end: RunEnd,
}

impl Over {
    fn of(run: &Run, end: RunEnd) -> Over {
        Over {
            base: run.base.clone(),
            candidate: run.candidate.clone(),
            prs: run.prs.clone(),
            took: run.started.elapsed(),
            end,
        }
    }
}

/// A batch whose full tests failed.
pub(super) struct FailedRun {
    candidate: String,
    /// The time limit stopped the tests.
    pub timed_out: bool,
    pub took: Duration,
    pub log: Option<File>,
}

impl FailedRun {
    pub fn new(
        candidate: &str,
        timed_out: bool,
        took: Duration,
        log: Option<&TestLog>,
    ) -> FailedRun {
        FailedRun {
            candidate: candidate.to_string(),
            timed_out,
            took,
            log: log.and_then(TestLog::reader),
        }
    }
}

/// A test command that runs.
pub(super) struct Run {
    /// Set by [`Slots::add`].
    pub ticket: Ticket,
    pub slot: usize,
    pub base: String,
    pub candidate: String,
    pub child: Child,
    /// Set once the child is waited for: its process id may be reused then.
    pub reaped: bool,
    pub log: Option<TestLog>,
    /// Removed when the run drops.
    pub _worktree: Worktree,
    pub started: Instant,
    pub timeout: Option<Duration>,
    /// For [`TimeLimit::stops`].
    pub late_decided: bool,
    pub want_report: bool,
    /// Keep the log of a failure for [`Slots::take`].
    pub keep_log: bool,
    pub prs: Vec<u64>,
}

/// Kills the group before the fields drop, which removes the worktree.
impl Drop for Run {
    fn drop(&mut self) {
        if !self.reaped {
            kill_group(&mut self.child);
        }
    }
}

struct Done {
    ticket: Ticket,
    tested: Result<(Verdict, Option<Report>)>,
}

struct Unshown {
    ticket: Ticket,
    base: String,
    candidate: String,
    log: TestLog,
}

impl Slots {
    /// Room for `limit` runs at once.
    pub fn new(limit: usize) -> Slots {
        Slots {
            limit,
            pool: Mutex::default(),
            stop: Arc::default(),
            culprits: None,
            time_limit: None,
            observer: None,
        }
    }

    /// Tell `observer` of each full test run once it is over.
    pub fn tell_with(mut self, observer: Observer) -> Slots {
        self.pool
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .observed = true;
        self.observer = Some(observer);
        self
    }

    /// Tell of one run. Call it without the pool's lock.
    pub(super) fn tell(&self, run: &TestRun<'_>) {
        if let Some(observer) = &self.observer {
            observer(run);
        }
    }

    /// Tell of the started runs that are over.
    fn tell_over(&self) {
        let over = std::mem::take(&mut self.pool().over);
        for run in over {
            self.tell(&TestRun {
                base: &run.base,
                candidate: Some(&run.candidate),
                prs: &run.prs,
                took: run.took,
                end: run.end,
            });
        }
    }

    /// Kill every run.
    fn stop_running(&self) {
        let mut pool = self.pool();
        let running = std::mem::take(&mut pool.running);
        for run in &running {
            pool.ended(run, RunEnd::Stopped);
        }
        drop(pool);
        // Dropping a run kills its group and removes its worktree.
        drop(running);
        self.tell_over();
    }

    /// Once `flag` is set, kill every run, start none and fail every wait for
    /// one.
    pub fn stop_on(mut self, flag: Arc<AtomicBool>) -> Slots {
        self.stop = flag;
        self
    }

    /// Ask `culprits` who broke a batch of two or more PRs whose full tests
    /// failed. Without it, such a batch is split in halves.
    pub fn blame_with(mut self, culprits: Culprits) -> Slots {
        self.culprits = Some(culprits);
        self
    }

    /// Stop a test that may not go on after `limit`, as [`TimeLimit`] says. It
    /// ends with [`Error::Untested`](super::Error::Untested). Every test command
    /// then has a process group of its own, which Ctrl-C doesn't reach: use
    /// [`Slots::stop_on`] too. Starting no new batch is the caller's part.
    pub fn stop_after(mut self, limit: Arc<TimeLimit>) -> Slots {
        self.time_limit = Some(limit);
        self
    }

    pub(super) fn time_limit(&self) -> Option<&TimeLimit> {
        self.time_limit.as_deref()
    }

    /// Whether a test command gets a process group of its own, so that it can
    /// be stopped with all it started.
    pub(super) fn own_groups(&self) -> bool {
        self.limit() > 1 || self.time_limit.is_some()
    }

    pub(super) fn culprits(&self) -> Option<&Culprits> {
        self.culprits.as_ref()
    }

    /// Whether to [`keep`](Slots::keep) the failed tests of this many PRs.
    pub(super) fn keeps_log_of(&self, prs: usize) -> bool {
        prs > 1 && self.culprits.is_some()
    }

    /// Keep a failed run until [`Slots::take`] asks for it. No more of them
    /// than can be under way: the others were split or thrown away.
    pub(super) fn keep(&self, run: FailedRun) {
        self.pool().keep(run, self.limit());
    }

    /// The failed run of `candidate`. Forgets the others: what was built on it
    /// can't land, and what it was built on has landed.
    pub(super) fn take(&self, candidate: &str) -> Option<FailedRun> {
        let mut failed = std::mem::take(&mut self.pool().failed).into_iter();
        failed.find(|run| run.candidate == candidate)
    }

    /// Whether the flag of [`Slots::stop_on`] is set.
    pub(super) fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Fails once the flag of [`Slots::stop_on`] is set.
    pub(super) fn check_stop(&self) -> Result<()> {
        if self.stopping() {
            self.stop_running();
            bail!("interrupted");
        }
        Ok(())
    }

    /// At least 1.
    pub fn limit(&self) -> usize {
        self.limit.max(1)
    }

    fn pool(&self) -> MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lowest slot number no running command has.
    pub(super) fn free(&self) -> Option<usize> {
        let pool = self.pool();
        (0..self.limit()).find(|&n| pool.running.iter().all(|r| r.slot != n))
    }

    /// Main is at `tip` now: show what ended runs on it printed.
    pub(super) fn set_tip(&self, tip: &str) {
        let mut pool = self.pool();
        pool.tip = tip.to_string();
        pool.show();
    }

    /// Note the runs that ended and stop those past their time limit, without
    /// printing anything. Call it while something else blocks, so that a time
    /// limit is still enforced.
    pub(super) fn poll(&self) -> Result<()> {
        let polled = self.pool().poll(self.limit(), self.time_limit());
        self.tell_over();
        polled
    }

    /// Take over a started run.
    pub(super) fn add(&self, mut run: Run) -> Ticket {
        let mut pool = self.pool();
        // What an earlier candidate on this base printed is of no use now.
        pool.unshown
            .retain(|u| u.base != run.base || u.candidate == run.candidate);
        pool.last_ticket += 1;
        run.ticket = Ticket(pool.last_ticket);
        let ticket = run.ticket;
        pool.running.push(run);
        ticket
    }

    /// Wait for one run to end.
    pub(super) fn next(&self) -> Result<Ended> {
        loop {
            let mut pause = POLL;
            self.check_stop()?;
            {
                self.poll()?;
                let mut pool = self.pool();
                pool.show();
                // Before a result is returned, so that what the head printed
                // until then comes before what the caller says about it.
                let tip = pool.tip.clone();
                for run in &mut pool.running {
                    if run.base == tip {
                        if let Some(log) = &mut run.log {
                            log.echo(LOG_ECHO);
                        }
                    }
                    if let Some(limit) = run.timeout {
                        pause = pause.min(limit.saturating_sub(run.started.elapsed()));
                    }
                }
                if !pool.done.is_empty() {
                    let done = pool.done.remove(0);
                    return Ok((done.ticket, done.tested));
                }
                if pool.running.is_empty() {
                    bail!("no test run to wait for");
                }
            }
            std::thread::sleep(pause);
        }
    }

    /// How long the run `ticket` took, once it ended. Tells it once.
    pub(super) fn took(&self, ticket: Ticket) -> Option<Duration> {
        let mut pool = self.pool();
        let at = pool.took.iter().position(|(t, _)| *t == ticket)?;
        Some(pool.took.remove(at).1)
    }

    /// Stop the run `ticket` and forget its result. Unknown tickets are fine.
    pub(super) fn cancel(&self, ticket: Ticket) {
        let mut pool = self.pool();
        let end = match self.stopping() {
            true => RunEnd::Stopped,
            false => RunEnd::Cancelled,
        };
        let running = pool.running.iter().position(|r| r.ticket == ticket);
        let running = running.map(|at| pool.running.remove(at));
        if let Some(run) = &running {
            pool.ended(run, end);
        }
        pool.done.retain(|d| d.ticket != ticket);
        pool.took.retain(|(t, _)| *t != ticket);
        pool.unshown.retain(|u| u.ticket != ticket);
        drop(pool);
        drop(running);
        self.tell_over();
    }
}

/// What still runs is killed: a run that is given up on an error.
impl Drop for Slots {
    fn drop(&mut self) {
        self.stop_running();
    }
}

impl Pool {
    fn keep(&mut self, run: FailedRun, most: usize) {
        self.failed.push(run);
        let extra = self.failed.len().saturating_sub(most);
        self.failed.drain(..extra);
    }

    fn poll(&mut self, limit: usize, time_limit: Option<&TimeLimit>) -> Result<()> {
        let mut at = 0;
        while at < self.running.len() {
            let run = &mut self.running[at];
            let status = run.child.try_wait().context("waiting for a test command")?;
            let late = run.timeout.is_some_and(|l| run.started.elapsed() >= l);
            match status {
                Some(status) => {
                    run.reaped = true;
                    let took = run.started.elapsed();
                    self.end(at, Some(status), limit);
                    self.note(time_limit, took);
                }
                None if late => {
                    kill_group(&mut run.child);
                    run.reaped = true;
                    let took = run.started.elapsed();
                    self.end(at, None, limit);
                    self.note(time_limit, took);
                }
                None if time_limit.is_some_and(|l| l.stops(&mut run.late_decided)) => {
                    // Dropping it kills its group and removes its worktree.
                    let run = self.running.remove(at);
                    self.ended(&run, RunEnd::Stopped);
                    self.done.push(Done {
                        ticket: run.ticket,
                        tested: Err(TimeLimit::error(&run.prs)),
                    });
                }
                None => at += 1,
            }
        }
        Ok(())
    }

    /// Note that `run` is over, to be told of.
    fn ended(&mut self, run: &Run, end: RunEnd) {
        if self.observed {
            self.over.push(Over::of(run, end));
        }
    }

    /// Tell `time_limit` how long the run that just ended took, if it came to a
    /// verdict.
    fn note(&self, time_limit: Option<&TimeLimit>, took: Duration) {
        let tested = self.done.last().is_some_and(|d| d.tested.is_ok());
        if let Some(limit) = time_limit.filter(|_| tested) {
            limit.note(took);
        }
    }

    /// The run at `at` ended with `status`; `None` means it timed out.
    /// At most `limit` runs go on at once.
    fn end(&mut self, at: usize, status: Option<ExitStatus>, limit: usize) {
        let mut run = self.running.remove(at);
        let mut over = self.observed.then(|| Over::of(&run, RunEnd::Untested));
        let ticket = run.ticket;
        self.took.push((ticket, run.started.elapsed()));
        let log = run.log.as_ref();
        let tested = outcome(status, false, run.timeout, &run.prs, log).map(|(verdict, stage)| {
            let report = stage.filter(|_| run.want_report).map(|stage| {
                let text = log.and_then(TestLog::text);
                log_report(stage, text.as_deref())
            });
            (verdict, report)
        });
        if let Some(mut over) = over.take() {
            over.end = match &tested {
                Ok((Verdict::Pass, _)) => RunEnd::Passed,
                Ok((Verdict::Fail(_), _)) => RunEnd::Failed,
                Err(_) => RunEnd::Untested,
            };
            self.over.push(over);
        }
        if run.keep_log && matches!(tested, Ok((Verdict::Fail(_), _))) {
            let failed = FailedRun::new(
                &run.candidate,
                status.is_none(),
                run.started.elapsed(),
                run.log.as_ref(),
            );
            self.keep(failed, limit);
        }
        if let Some(log) = run.log.take() {
            self.unshown.push(Unshown {
                ticket,
                base: std::mem::take(&mut run.base),
                candidate: std::mem::take(&mut run.candidate),
                log,
            });
        }
        self.done.push(Done { ticket, tested });
    }

    /// Show the rest of the logs of the ended runs on the tip.
    fn show(&mut self) {
        let tip = &self.tip;
        self.unshown.retain_mut(|u| {
            let head = u.base == *tip;
            if head {
                u.log.finish();
            }
            !head
        });
    }
}
