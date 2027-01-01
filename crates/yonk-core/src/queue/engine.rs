//! The merge queue's decision logic, free of Git and I/O so it can be
//! simulated: which PRs go into the next batch, what happens when a batch
//! passes or fails, and when a batch may land.
//!
//! # The one invariant
//!
//! A commit lands on main only if that exact commit was built on the current
//! tip of main and its tests passed. [`step`] calls [`Backend::land`] only
//! with the candidate it just built and tested, and the backend's `land` is a
//! compare-and-swap on the tip the candidate was built from: if main moved in
//! between, nothing lands and the batch is rebuilt and retested on the new
//! tip. Every error leaves the queue state untouched.
//!
//! # Batching
//!
//! Each queued PR carries its *touches*: the entities (or whole files) it
//! changes. A batch takes PRs in queue order and skips any PR that overlaps
//! a PR already in the batch, or an earlier PR that was skipped, so PRs that
//! touch the same entity serialize in arrival order and never share a batch.
//!
//! # Urgent PRs
//!
//! [`State::enqueue_front`] puts a PR ahead of every PR that is not urgent and
//! of the halves of a split batch, behind the urgent PRs that arrived before
//! it. A step that is running is not interrupted. The rules above stay: a PR
//! that overlaps an urgent one waits for it.
//!
//! # Bisection
//!
//! When a batch fails (tests fail, or the PRs don't merge cleanly together),
//! it is split in two halves that are queued ahead of everything else. Each
//! half is rebuilt on the then-current main and tested again, so a half that
//! passes lands as tested, and a single PR that fails on its own is ejected.
//! With [`Options::retries`], the tests of that single PR first run again on
//! the same candidate, so a flaky test doesn't eject a good PR; a batch that
//! is about to be split is never retried.
//! A PR enqueued again while its batch was running may now sit behind an
//! entry it overlaps; it then waits for that entry, in a half or not.
//!
//! # Short batches
//!
//! A backend may end a batch early ([`Backend::build_prefix`]), before a PR
//! that is fine on main but clashes with the PRs ahead of it. Only the PRs in
//! the candidate are tested, landed or split; the others stay queued and are
//! built again on the then-current main.
//!
//! # A broken main
//!
//! When main fails its own tests, every PR built on it fails too, and none of
//! them is to blame. [`step_holding`] tests main before it ejects a PR whose
//! tests failed, and holds the PR in the queue if main fails as well. A held
//! PR is skipped rather than waited for, so a PR behind it that repairs main
//! still lands. While main is known to be broken, PRs are tested one at a time
//! and no halves are kept: a batch fails because of main, and halves left over
//! from it would run ahead of the held PRs once main is good again.
//! [`step`] and [`step_with`] never test main.
//!
//! # Who broke the batch
//!
//! A backend may know which PRs broke a batch whose full tests failed
//! ([`Backend::blame`]). [`step_holding`] then splits the batch into the rest
//! and the blamed PRs instead of two halves, and the next steps send the blamed
//! ones back, one a step, with no more tests. The rest is a batch like any
//! other: it lands only once its own full tests passed. A PR that is blamed
//! wrongly is sent back; it never makes anything land.
//!
//! Nobody is blamed unless main passed its tests: if it fails them, or can't
//! be tested, the batch is split in halves. So it is if the answer is empty, an
//! error, the whole batch, or names a PR twice or one that isn't in the batch.
//! Who is blamed is kept in [`MainWatch`] only, for one commit of main and one
//! head: if the queue stops before they are sent back, or main moves, both
//! parts are simply tested again. [`step`] and [`step_with`] never ask.
//!
//! # The quick check
//!
//! A backend may have a cheap command, such as a type check, next to the full
//! tests ([`Backend::quick_enabled`]). It then runs on each PR of a batch
//! alone on main, before the batch is built, and a PR that fails is ejected
//! without a full test run. It also runs on the merged batch before the full
//! tests; a failure there splits the batch, again without a full run. The
//! quick check only ever refuses: what lands has passed the full tests too.
//!
//! The rules for blame are the same: a lone PR gets its retries, and main must
//! pass the quick check itself before a PR is ejected for failing it. What the
//! quick check and the full tests say about main is kept apart, and each
//! failure is judged by the command that failed. [`MainWatch`] remembers which
//! heads passed alone on the current main, so they aren't checked again.
//!
//! # When the tests can't run
//!
//! A backend that can't test, because CI is down, returns
//! [`Error::Untested`](super::Error::Untested), from any of its test methods.
//! Like every error it leaves the state as it was: nothing lands, nobody is
//! split off, held or ejected, and no retry is used up. The next step starts
//! the same batch again.

use crate::policy::ActorKind;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::error::bail;
use super::Result;
use crate::failure::Report;

/// The most events [`State::log`] keeps.
pub const LOG_LIMIT: usize = 100;

/// How the reason of a failed quick check starts. [`MainWatch::resume`] tells
/// by it which command found main broken.
pub const QUICK_FAILED: &str = "quick check failed";

/// Something a PR changes: one entity of a file, or the whole file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Touch {
    /// Repo-relative path with `/` separators.
    pub path: String,
    /// The entity's name, or `None` for the whole file.
    pub entity: Option<String>,
}

impl Touch {
    pub fn file(path: impl Into<String>) -> Touch {
        Touch {
            path: path.into(),
            entity: None,
        }
    }

    #[cfg(test)]
    pub fn entity(path: impl Into<String>, name: impl Into<String>) -> Touch {
        Touch {
            path: path.into(),
            entity: Some(name.into()),
        }
    }

    /// Same file, and either side is the whole file or both are the same
    /// entity.
    pub fn overlaps(&self, other: &Touch) -> bool {
        self.path == other.path
            && (self.entity.is_none() || other.entity.is_none() || self.entity == other.entity)
    }
}

/// A queued pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub pr: u64,
    /// The head commit that was enqueued. A new push means a new enqueue.
    pub head: String,
    pub touches: Vec<Touch>,
}

impl Entry {
    pub fn overlaps(&self, other: &Entry) -> bool {
        self.touches
            .iter()
            .any(|a| other.touches.iter().any(|b| a.overlaps(b)))
    }
}

/// Something that happened, newest last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `commit` (built on `base` and tested) became main.
    Landed {
        prs: Vec<u64>,
        commit: String,
        base: String,
        /// The [`VERSION`](super::VERSION) of the Yonk that built it. `None`
        /// if that one didn't say, or if an older one, which drops it, saved
        /// the queue since.
        yonk_version: Option<String>,
    },
    /// The PR left the queue without landing.
    Ejected { pr: u64, reason: String },
}

impl Event {
    /// Whether two saves of the queue mean the same event. An older Yonk drops
    /// the version of a landing when it saves the queue, so `==` would take an
    /// old landing for a new one.
    pub fn is_same(&self, other: &Event) -> bool {
        match (self, other) {
            (
                Event::Landed {
                    prs, commit, base, ..
                },
                Event::Landed {
                    prs: other_prs,
                    commit: other_commit,
                    base: other_base,
                    ..
                },
            ) => (prs, commit, base) == (other_prs, other_commit, other_base),
            _ => self == other,
        }
    }

    /// Whether two logs hold the same events ([`Event::is_same`]).
    pub fn same_log(a: &[Event], b: &[Event]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.is_same(b))
    }
}

/// The whole queue, as stored in the queue ref.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// Queued PRs, in queue order: the urgent ones first, each group in
    /// arrival order.
    pub entries: Vec<Entry>,
    /// Halves of failed batches still to try, first one next.
    pub splits: Vec<Vec<u64>>,
    /// Recent events, at most [`LOG_LIMIT`].
    pub log: Vec<Event>,
    /// The queued PRs that are urgent (see [`State::enqueue_front`]).
    pub urgent: Vec<u64>,
    /// The titles of queued PRs, where one was given when it was queued.
    pub titles: BTreeMap<u64, String>,
    /// Who queued a PR, where it was not an agent. The repository's policy
    /// judges by it ([`super::policy`]).
    pub actors: BTreeMap<u64, ActorKind>,
}

impl State {
    /// Queue `entry`, replacing an earlier entry for the same PR (a new
    /// head goes to the back of the queue and must be tested afresh).
    pub fn enqueue(&mut self, entry: Entry) {
        self.remove(entry.pr);
        self.entries.push(entry);
    }

    /// Queue `entry` as urgent, replacing an earlier entry for the same PR:
    /// behind the urgent PRs, ahead of all others.
    pub fn enqueue_front(&mut self, entry: Entry) {
        self.remove(entry.pr);
        let at = self
            .entries
            .iter()
            .take_while(|e| self.urgent.contains(&e.pr))
            .count();
        self.urgent.push(entry.pr);
        self.entries.insert(at, entry);
    }

    /// Take PR `pr` out of the queue. Returns whether it was queued.
    pub fn remove(&mut self, pr: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.pr != pr);
        self.urgent.retain(|&p| p != pr);
        self.titles.remove(&pr);
        self.actors.remove(&pr);
        for split in &mut self.splits {
            split.retain(|&p| p != pr);
        }
        self.splits.retain(|s| !s.is_empty());
        before != self.entries.len()
    }

    pub(super) fn entry(&self, pr: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.pr == pr)
    }

    fn record(&mut self, event: Event) {
        self.log.push(event);
        if self.log.len() > LOG_LIMIT {
            let extra = self.log.len() - LOG_LIMIT;
            self.log.drain(..extra);
        }
    }

    /// The PRs the next step will build: those of the first split with a PR
    /// that may run now, else a fresh [`batch`]. Urgent PRs go first: the
    /// splits that hold one, then a batch of the urgent PRs in no split, then
    /// the other splits. A PR of a split waits while
    /// an earlier entry overlaps it: it may have been enqueued again, behind
    /// that entry, while its batch was running.
    pub fn next_batch(&self, max_batch: usize) -> Vec<u64> {
        let urgent = |split: &&Vec<u64>| split.iter().any(|p| self.urgent.contains(p));
        if let Some(live) = self.first_live(self.splits.iter().filter(urgent)) {
            return live;
        }
        // Without splits, the batch below takes the urgent PRs first anyway.
        if !self.splits.is_empty() {
            let fresh: Vec<Entry> = self
                .entries
                .iter()
                .filter(|e| self.urgent.contains(&e.pr) && self.may_run(e.pr))
                .filter(|e| !self.splits.iter().any(|s| s.contains(&e.pr)))
                .cloned()
                .collect();
            if !fresh.is_empty() {
                return batch(&fresh, max_batch);
            }
        }
        self.first_live(self.splits.iter())
            .unwrap_or_else(|| batch(&self.entries, max_batch))
    }

    /// The PRs that may run now of the first split that has any.
    fn first_live<'a>(&self, splits: impl Iterator<Item = &'a Vec<u64>>) -> Option<Vec<u64>> {
        for split in splits {
            let mut live: Vec<u64> = Vec::with_capacity(split.len());
            for &pr in split {
                if !live.contains(&pr) && self.may_run(pr) {
                    live.push(pr);
                }
            }
            if !live.is_empty() {
                return Some(live);
            }
        }
        None
    }

    /// Whether `pr` is queued and overlaps no entry ahead of it.
    pub(super) fn may_run(&self, pr: u64) -> bool {
        let Some(at) = self.entries.iter().position(|e| e.pr == pr) else {
            return false;
        };
        let (ahead, rest) = self.entries.split_at(at);
        !ahead.iter().any(|e| e.overlaps(&rest[0]))
    }
}

/// Pick the next batch from `entries` (queue order): up to `max_batch` PRs,
/// none overlapping another in the batch or an earlier PR left out.
pub fn batch(entries: &[Entry], max_batch: usize) -> Vec<u64> {
    let max_batch = max_batch.max(1);
    let mut taken: Vec<&Entry> = Vec::new();
    let mut skipped: Vec<&Entry> = Vec::new();
    for e in entries {
        if taken.len() == max_batch {
            break;
        }
        if taken.iter().chain(&skipped).any(|t| t.overlaps(e)) {
            skipped.push(e);
        } else {
            taken.push(e);
        }
    }
    taken.iter().map(|e| e.pr).collect()
}

/// The result of building a batch on main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Build {
    /// The batch merged cleanly into this candidate commit.
    Merged(String),
    /// The batch does not merge cleanly as a whole; it is bisected.
    Conflict(String),
    /// This PR can never land as queued (head missing, no common history,
    /// semantic findings in strict mode); it is ejected.
    Reject { pr: u64, reason: String },
}

/// The result of testing a candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail(String),
}

/// A PR that broke a batch, as [`Backend::blame`] tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blamed {
    pub pr: u64,
    /// Why it is sent back, in one line.
    pub reason: String,
    /// What failed because of it. The engine adds the commits it is about.
    pub report: Report,
}

/// Names one run started with [`Backend::start_test`]. A backend never hands
/// out the same ticket twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticket(pub u64);

/// A run that ended, and what [`Backend::test_report`] would have returned.
pub type Ended = (Ticket, Result<(Verdict, Option<Report>)>);

/// A queued PR that the backend won't build for now, such as one that needs a
/// person's approval first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub pr: u64,
    /// The head this is about; another head of the same PR doesn't wait.
    pub head: String,
    /// What it waits for.
    pub reason: String,
}

/// Git, the test runner and the remote, as the engine sees them.
pub trait Backend {
    /// The current tip of main.
    fn tip(&mut self) -> Result<String>;
    /// Merge `batch` (in order) onto `tip`.
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build>;
    /// Like [`Backend::build`], but the backend may end the batch early. For
    /// [`Build::Merged`], the number is how many PRs from the front of `batch`
    /// the candidate holds (at least 1); the rest stay queued. It means
    /// nothing for the other results. The default builds the whole batch. A
    /// backend that wraps another should pass this on.
    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        Ok((self.build(tip, batch)?, batch.len()))
    }
    /// Test `candidate`, built on `tip` from `batch`.
    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict>;
    /// Like [`Backend::test`], but stop the tests and fail the candidate once
    /// they have run for `timeout`. The default supports no timeout: it is an
    /// error to ask for one. A backend that wraps another must pass this on.
    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        if timeout.is_some() {
            bail!("this queue backend cannot enforce a test timeout");
        }
        self.test(tip, candidate, batch)
    }
    /// Test main itself at `tip`, with no PR, the way a candidate is tested.
    /// `None` (the default) means this backend cannot tell; [`step_holding`]
    /// then blames the PR, as [`step`] does. A backend that wraps another
    /// should pass this on.
    fn test_main(&mut self, _tip: &str, _timeout: Option<Duration>) -> Result<Option<Verdict>> {
        Ok(None)
    }
    /// Like [`Backend::test_within`], and say more about a failure if the
    /// backend can. The report is only a note: the verdict alone decides. The
    /// default has none.
    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        Ok((self.test_within(tip, candidate, batch, timeout)?, None))
    }
    /// Whether there is a quick check to run before the full tests. If so,
    /// implement [`Backend::quick_test`] and [`Backend::quick_test_main`] too.
    /// The default has none. A backend that wraps another should pass all
    /// three on; if it doesn't, no quick check runs.
    fn quick_enabled(&self) -> bool {
        false
    }
    /// Like [`Backend::test_report`], with the quick check. The reason of a
    /// failure must start with [`QUICK_FAILED`]. Called only if
    /// [`Backend::quick_enabled`].
    fn quick_test(
        &mut self,
        _tip: &str,
        _candidate: &str,
        _batch: &[&Entry],
        _timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        bail!("this queue backend has no quick check")
    }
    /// Like [`Backend::test_main`], with the quick check.
    fn quick_test_main(
        &mut self,
        _tip: &str,
        _timeout: Option<Duration>,
    ) -> Result<Option<Verdict>> {
        Ok(None)
    }
    /// Say more about why `entry` can't be built on `tip`: `build` is the
    /// conflict or rejection it is being ejected for. Called once that is
    /// decided, so it can't change the outcome. The default says nothing.
    fn explain_build(&mut self, _tip: &str, _entry: &Entry, _build: &Build) -> Option<Report> {
        None
    }
    /// The PRs that broke `candidate`, built on `tip` from `batch`: two or more
    /// PRs whose full tests have just failed. None (the default) means that
    /// this backend can't tell, and so does an error; the batch is then split
    /// in halves. Tests that fail now and then are for the backend to rule
    /// out: who is blamed gets no other run. A backend that wraps another
    /// should pass this on.
    fn blame(
        &mut self,
        _tip: &str,
        _candidate: &str,
        _batch: &[&Entry],
        _timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        Ok(Vec::new())
    }
    /// The PRs that wait for something. [`step_holding`] and
    /// [`super::train::Train`] leave them in the queue, in their place, and go
    /// past them. A build that finds that a PR must wait adds it here and
    /// returns [`Build::Reject`] for it: it is then not ejected, and the next
    /// batch is chosen without it. The default has none. A backend that wraps
    /// another must pass this on, or those PRs are ejected.
    fn waiting(&self) -> Vec<Waiting> {
        Vec::new()
    }
    /// How many test runs this backend can have at once. Above 1,
    /// [`super::train::Train`] tests with [`Backend::start_test`],
    /// [`Backend::next_result`] and [`Backend::cancel`], which must then all
    /// be implemented. The default, 1, is a serial backend: a wrapper that
    /// doesn't pass these four on stays serial.
    fn parallel_limit(&self) -> usize {
        1
    }
    /// Start testing `candidate`, built on `base` from `batch`, the way
    /// [`Backend::test_report`] does, and return at once. `base` need not be
    /// on main yet.
    fn start_test(
        &mut self,
        _base: &str,
        _candidate: &str,
        _batch: &[&Entry],
        _timeout: Option<Duration>,
    ) -> Result<Ticket> {
        bail!("this queue backend cannot run tests in parallel")
    }
    /// Wait for one started run to end. A cancelled run may still be reported.
    /// The outer error means that waiting failed; the inner one is the run's
    /// own, such as [`Error::Untested`](super::Error::Untested).
    fn next_result(&mut self) -> Result<Ended> {
        bail!("this queue backend cannot run tests in parallel")
    }
    /// Stop the run `ticket`; its result is not wanted any more.
    fn cancel(&mut self, _ticket: Ticket) -> Result<()> {
        bail!("this queue backend cannot run tests in parallel")
    }
    /// Move main from `tip` to `candidate` if main is still at `tip`.
    /// Returns false (and changes nothing) if main moved.
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool>;
}

/// What one [`step`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The queue is empty.
    Idle,
    /// `commit`, built on `base` from these PRs at these heads, is main now.
    Landed {
        prs: Vec<(u64, String)>,
        commit: String,
        base: String,
    },
    /// PR `pr` at `head` left the queue without landing.
    Ejected {
        pr: u64,
        head: String,
        reason: String,
    },
    /// The batch failed and was split: in halves, or into the rest and the
    /// PRs that [`Backend::blame`] named.
    Split {
        left: Vec<u64>,
        right: Vec<u64>,
        reason: String,
    },
    /// Main moved after the batch was built; nothing changed, try again.
    MainMoved,
}

/// How [`step_with`] tests a candidate; the quick check, if the backend has
/// one, follows the same options. The default is what [`step`] does:
/// no retry and no timeout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// How many more times to test a PR that failed on its own before it is
    /// ejected. The first run that passes lands it.
    pub retries: u32,
    /// Stop a test run that takes longer than this; it counts as failed.
    pub test_timeout: Option<Duration>,
}

/// A PR that landed although its tests failed at first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flaky {
    pub pr: u64,
    /// Why the first run failed.
    pub reason: String,
    /// The tests its report named as failing; empty if it named none.
    pub tests: Vec<String>,
    /// Failing tests the report counted but did not name.
    pub tests_omitted: usize,
    /// How long the first run took, in seconds.
    pub secs: Option<u64>,
}

impl Flaky {
    /// The first run of `pr`: it failed with `reason` and `report` after `took`.
    pub(super) fn first(pr: u64, reason: String, report: Option<&Report>, took: Duration) -> Flaky {
        let tests = report.map_or(&[][..], Report::tests);
        Flaky {
            pr,
            reason,
            tests: tests.iter().map(|t| t.name().to_string()).collect(),
            tests_omitted: report.map_or(0, Report::tests_omitted),
            secs: Some(took.as_secs()),
        }
    }
}

/// What one [`step_with`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub step: Step,
    /// Set only when `step` is [`Step::Landed`] and it took a retry.
    pub flaky: Option<Flaky>,
}

impl From<Step> for Outcome {
    fn from(step: Step) -> Outcome {
        Outcome { step, flaky: None }
    }
}

/// [`step_with`] the default [`Options`].
pub fn step(state: &mut State, backend: &mut dyn Backend, max_batch: usize) -> Result<Step> {
    Ok(step_with(state, backend, max_batch, &Options::default())?.step)
}

/// Build, test and (if green) land the next batch, and record the outcome
/// in `state` (see [`apply`]). On error, `state` is unchanged and nothing
/// landed.
pub fn step_with(
    state: &mut State,
    backend: &mut dyn Backend,
    max_batch: usize,
    options: &Options,
) -> Result<Outcome> {
    let prs = state.next_batch(max_batch);
    if prs.is_empty() {
        apply(state, &Step::Idle);
        return Ok(Step::Idle.into());
    }
    let tip = backend.tip()?;
    let mut quick = Quick::default();
    let (outcome, ..) = attempt(state, backend, &prs, tip, options, &mut quick)?;
    apply(state, &outcome.step);
    Ok(outcome)
}

/// Main fails its own tests at `commit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokenMain {
    pub commit: String,
    pub reason: String,
}

/// What [`step_holding`] knows about main between steps. Use one per run of
/// the queue and test command: it remembers main's result, so a row of failing
/// PRs tests main once.
#[derive(Debug, Clone, Default)]
pub struct MainWatch {
    /// The commit of main tested last, and its result.
    tested: Option<(String, Verdict)>,
    /// PRs, at these heads, that failed on that commit, or on `quick.tip`,
    /// while it was broken.
    pub(super) held: Vec<(u64, String)>,
    /// Apart from `tested`: passing one command says nothing about the other.
    pub(super) quick: Quick,
    /// See [`MainWatch::leave_out`].
    left_out: Vec<(u64, String)>,
    /// The PRs still to be sent back for breaking a batch.
    blamed: Vec<SendBack>,
}

/// A PR to eject without another test, because it broke a batch.
#[derive(Debug, Clone)]
struct SendBack {
    /// The tip of main that the batch was built on.
    tip: String,
    pr: u64,
    head: String,
    reason: String,
    report: Option<Report>,
}

/// What the quick check found on one commit of main.
#[derive(Debug, Clone, Default)]
pub(super) struct Quick {
    pub(super) tip: String,
    /// The result for main itself, once known.
    main: Option<Verdict>,
    /// Heads that passed, each merged alone onto `tip`.
    pub(super) passed: Vec<String>,
}

impl Quick {
    pub(super) fn at(tip: &str) -> Quick {
        Quick {
            tip: tip.to_string(),
            ..Quick::default()
        }
    }

    fn has_passed(&self, head: &str) -> bool {
        self.passed.iter().any(|p| p == head)
    }

    pub(super) fn pass(&mut self, head: &str) {
        if !self.has_passed(head) {
            self.passed.push(head.to_string());
        }
    }
}

/// Run `test` on main up to `1 + retries` times until it passes. `None` if the
/// backend cannot tell.
fn settle(
    options: &Options,
    mut test: impl FnMut() -> Result<Option<Verdict>>,
) -> Result<Option<Verdict>> {
    let mut result = None;
    for _ in 0..=options.retries {
        let Some(verdict) = test()? else {
            return Ok(None);
        };
        let passed = verdict == Verdict::Pass;
        result = Some(verdict);
        if passed {
            break;
        }
    }
    Ok(result)
}

/// The broken main that `verdict` on `commit` stands for, if it is a failure.
fn broken_main(commit: &str, verdict: &Verdict) -> Option<BrokenMain> {
    match verdict {
        Verdict::Pass => None,
        Verdict::Fail(reason) => Some(BrokenMain {
            commit: commit.to_string(),
            reason: reason.clone(),
        }),
    }
}

impl MainWatch {
    /// Carry on from an earlier run of the same test command that found `main`
    /// broken and `held` these PRs, so that short runs get past them. If that
    /// leaves nothing in `state` to try, start over instead: the PRs and main
    /// are tested again, in case the machine was at fault and not main.
    pub fn resume(main: BrokenMain, held: Vec<(u64, String)>, state: &State) -> MainWatch {
        let is_held = |e: &Entry| held.iter().any(|(pr, head)| *pr == e.pr && *head == e.head);
        if state.entries.iter().all(is_held) {
            return MainWatch::default();
        }
        let mut watch = MainWatch {
            held,
            ..MainWatch::default()
        };
        if main.reason.starts_with(QUICK_FAILED) {
            watch.quick = Quick::at(&main.commit);
            watch.quick.main = Some(Verdict::Fail(main.reason));
        } else {
            watch.tested = Some((main.commit, Verdict::Fail(main.reason)));
        }
        watch
    }

    /// Carry on from an earlier run of the same quick check, in which `heads`
    /// passed, each alone on `tip`. Call it after [`MainWatch::resume`]; it
    /// does nothing if that restored a result for another commit of main.
    pub fn remember_quick(&mut self, tip: &str, heads: &[String]) {
        if self.quick.tip != tip {
            if self.quick.main.is_some() {
                return;
            }
            self.quick = Quick::at(tip);
        }
        for head in heads {
            self.quick.pass(head);
        }
    }

    /// The heads that passed the quick check alone, and the commit of main
    /// they were merged onto; `None` if there are none.
    pub fn quick_passes(&self) -> Option<(&str, &[String])> {
        let quick = &self.quick;
        (!quick.passed.is_empty()).then_some((&quick.tip, &quick.passed))
    }

    /// The commit of main that itself passed the quick check, if any.
    pub fn quick_main_passed(&self) -> Option<&str> {
        (self.quick.main == Some(Verdict::Pass)).then_some(&self.quick.tip)
    }

    /// Until this is called again, go past these PRs, at these heads, and leave
    /// them in their places: they wait for a draining queue to be resumed
    /// ([`Pause::waiting`](super::pause::Pause::waiting)). Call it before every
    /// step: a landing forgets it.
    pub fn leave_out(&mut self, prs: Vec<(u64, String)>) {
        self.left_out = prs;
    }

    /// Take the held PRs and those of [`MainWatch::leave_out`] out of `view`.
    pub(super) fn remove_held(&self, view: &mut State) {
        for (pr, _) in &self.held {
            view.remove(*pr);
        }
        for (pr, head) in &self.left_out {
            if view.entry(*pr).is_some_and(|e| e.head == *head) {
                view.remove(*pr);
            }
        }
    }

    /// The PRs held for the broken main, at these heads.
    pub fn held(&self) -> &[(u64, String)] {
        &self.held
    }

    /// Whether the next step only sends back a PR that broke the last batch,
    /// and tests nothing.
    pub fn sends_back(&self) -> bool {
        !self.blamed.is_empty()
    }

    /// Eject the next PR that broke a batch. Call it after
    /// [`MainWatch::refresh`], which forgets those that no longer count.
    pub(super) fn send_back(&mut self, state: &mut State) -> Option<(Progress, Option<Report>)> {
        if self.blamed.is_empty() {
            return None;
        }
        let blamed = self.blamed.remove(0);
        let step = Step::Ejected {
            pr: blamed.pr,
            head: blamed.head,
            reason: blamed.reason,
        };
        apply(state, &step);
        Some((Progress::Done(step.into()), blamed.report))
    }

    /// Nothing is queued, so nobody is held or to be sent back.
    pub(super) fn clear(&mut self) {
        self.held.clear();
        self.blamed.clear();
    }

    /// The broken main that PRs are held for, if any.
    pub fn broken(&self) -> Option<BrokenMain> {
        if self.held.is_empty() {
            return None;
        }
        self.tests_broken().or_else(|| self.quick_broken())
    }

    /// The failure of main's full tests, if they ran and failed.
    pub(super) fn tests_broken(&self) -> Option<BrokenMain> {
        let (commit, verdict) = self.tested.as_ref()?;
        broken_main(commit, verdict)
    }

    /// The failure of the quick check on main, if it ran and failed.
    pub(super) fn quick_broken(&self) -> Option<BrokenMain> {
        broken_main(&self.quick.tip, self.quick.main.as_ref()?)
    }

    /// The commit of main that was tested and passed, if any.
    pub fn passed(&self) -> Option<&str> {
        match &self.tested {
            Some((commit, Verdict::Pass)) => Some(commit),
            _ => None,
        }
    }

    /// Whether main fails its tests at `tip`: remembered, or tested now up to
    /// `1 + retries` times until it passes.
    pub(super) fn main_fails(
        &mut self,
        backend: &mut dyn Backend,
        tip: &str,
        options: &Options,
    ) -> Result<Option<BrokenMain>> {
        if self.tested.is_none() {
            // Remembered only once settled: an error on a retry leaves nothing.
            let verdict = settle(options, || backend.test_main(tip, options.test_timeout))?;
            self.tested = verdict.map(|verdict| (tip.to_string(), verdict));
        }
        Ok(self.tests_broken())
    }

    /// Like `main_fails`, for the quick check at `self.quick.tip`.
    pub(super) fn quick_main_fails(
        &mut self,
        backend: &mut dyn Backend,
        options: &Options,
    ) -> Result<Option<BrokenMain>> {
        if self.quick.main.is_none() {
            let tip = &self.quick.tip;
            self.quick.main = settle(options, || {
                backend.quick_test_main(tip, options.test_timeout)
            })?;
        }
        Ok(self.quick_broken())
    }

    /// Forget what was found on other commits of main than `tip`, and about
    /// PRs that have a new head or are no longer queued in `state`.
    pub(super) fn refresh(&mut self, tip: &str, state: &State) {
        if self.tested.as_ref().is_some_and(|(at, _)| at != tip) {
            self.tested = None;
            self.held.clear();
        }
        if self.quick.tip != tip {
            if self.quick_broken().is_some() {
                self.held.clear();
            }
            self.quick = Quick::at(tip);
        }
        let queued = |pr: u64, head: &str| state.entry(pr).is_some_and(|e| e.head == head);
        self.held.retain(|(pr, head)| queued(*pr, head));
        self.blamed
            .retain(|b| b.tip == tip && queued(b.pr, &b.head));
        self.quick
            .passed
            .retain(|head| state.entries.iter().any(|e| e.head == *head));
    }
}

/// What one [`step_holding`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// The same as [`step_with`].
    Done(Outcome),
    /// PR `pr` failed, but so does main: it stays queued.
    Held { pr: u64, main: BrokenMain },
    /// Every queued PR is held: nothing to do until main moves or a PR is
    /// enqueued.
    Stopped(BrokenMain),
}

/// [`step_with`], but a PR is blamed for failing tests only if main passes
/// them without it. While main is broken, a PR that fails stays queued, in its
/// place, and later steps skip it; a PR that passes on the broken main repairs
/// it and lands as usual. The hold ends when main moves. A hold drops
/// [`State::splits`] and changes nothing else in `state`. On error, `state` is
/// unchanged and nothing landed.
pub fn step_holding(
    state: &mut State,
    backend: &mut dyn Backend,
    max_batch: usize,
    options: &Options,
    watch: &mut MainWatch,
) -> Result<Progress> {
    Ok(step_reported(state, backend, max_batch, options, watch)?.0)
}

/// [`step_holding`], and why the PR failed if it was ejected
/// ([`Step::Ejected`]) and the backend can tell. Store it with
/// [`super::state::save_step`]. A held PR was not ejected, so it has none.
pub fn step_reported(
    state: &mut State,
    backend: &mut dyn Backend,
    max_batch: usize,
    options: &Options,
    watch: &mut MainWatch,
) -> Result<(Progress, Option<Report>)> {
    if state.entries.is_empty() {
        watch.clear();
        apply(state, &Step::Idle);
        return Ok((Progress::Done(Step::Idle.into()), None));
    }
    let tip = backend.tip()?;
    watch.refresh(&tip, state);
    if let Some(sent_back) = watch.send_back(state) {
        return Ok(sent_back);
    }
    let known_broken = watch.tests_broken().or_else(|| watch.quick_broken());
    let known_broken = known_broken.is_some();
    let judged = loop {
        let mut view = state.clone();
        watch.remove_held(&mut view);
        remove_waiting(&mut view, backend);
        if known_broken {
            view.splits.clear();
        }
        let prs = view.next_batch(if known_broken { 1 } else { max_batch });
        if prs.is_empty() {
            let Some(main) = watch.broken() else {
                return Ok((Progress::Done(Step::Idle.into()), None));
            };
            state.splits.clear();
            return Ok((Progress::Stopped(main), None));
        }
        let quick = &mut watch.quick;
        let judged = attempt(&view, backend, &prs, tip.clone(), options, quick)?;
        // Ends: the PR was in the view, and is not in the next one.
        if !must_wait(&judged, backend) {
            break judged;
        }
    };
    conclude(state, backend, judged, &tip, known_broken, options, watch)
}

/// Take the PRs that wait out of `view`.
pub(super) fn remove_waiting(view: &mut State, backend: &dyn Backend) {
    for waiting in backend.waiting() {
        if view
            .entry(waiting.pr)
            .is_some_and(|e| e.head == waiting.head)
        {
            view.remove(waiting.pr);
        }
    }
}

/// Whether the PR that `judged` ejects was not refused, but has to wait.
pub(super) fn must_wait((outcome, _, failed): &Judged, backend: &dyn Backend) -> bool {
    let (Step::Ejected { pr, head, .. }, Failed::No) = (&outcome.step, failed) else {
        return false;
    };
    let waiting = backend.waiting();
    waiting.iter().any(|w| w.pr == *pr && w.head == *head)
}

/// Record what was `judged` of a batch built on `tip`, the current tip of
/// main: hold the PR instead of ejecting it if main fails too, and split a
/// batch by who broke it if the backend can tell.
pub(super) fn conclude(
    state: &mut State,
    backend: &mut dyn Backend,
    (mut outcome, report, failed): Judged,
    tip: &str,
    known_broken: bool,
    options: &Options,
    watch: &mut MainWatch,
) -> Result<(Progress, Option<Report>)> {
    if let Step::Ejected { pr, head, .. } = &outcome.step {
        // Main is judged by the command that the PR failed.
        let broken = match failed {
            Failed::No | Failed::Batch { .. } => Ok(None),
            Failed::Quick => watch.quick_main_fails(backend, options),
            Failed::Tests => watch.main_fails(backend, tip, options),
        }
        .map_err(|e| e.waited_for_by(*pr))?;
        if let Some(main) = broken {
            watch.held.push((*pr, head.clone()));
            state.splits.clear();
            return Ok((Progress::Held { pr: *pr, main }, None));
        }
    }
    let mut blamed = Vec::new();
    if let (Step::Split { left, right, .. }, Failed::Batch { candidate, entries }) =
        (&mut outcome.step, &failed)
    {
        blamed = who_broke(backend, tip, candidate, entries, options, watch)?;
        if !blamed.is_empty() {
            let is_blamed = |pr: &u64| blamed.iter().any(|b| b.pr == *pr);
            (*right, *left) = entries.iter().map(|e| e.pr).partition(is_blamed);
        }
    }
    if known_broken {
        state.splits.clear();
    }
    apply(state, &outcome.step);
    if matches!(outcome.step, Step::Landed { .. } | Step::MainMoved) {
        *watch = MainWatch::default();
    }
    // Only now: if the process ends before they are ejected, they are still
    // queued, as the second part of the split.
    watch.blamed = blamed;
    Ok((Progress::Done(outcome), report))
}

/// Ask the backend who broke `candidate`, built on `tip` from `entries`. Empty
/// if that can't be told for sure, or main isn't known to pass its tests.
fn who_broke(
    backend: &mut dyn Backend,
    tip: &str,
    candidate: &str,
    entries: &[Entry],
    options: &Options,
    watch: &mut MainWatch,
) -> Result<Vec<SendBack>> {
    let batch: Vec<&Entry> = entries.iter().collect();
    let Ok(mut answer) = backend.blame(tip, candidate, &batch, options.test_timeout) else {
        return Ok(Vec::new());
    };
    let mut blamed = Vec::new();
    for entry in entries {
        if let Some(at) = answer.iter().position(|b| b.pr == entry.pr) {
            let Blamed { reason, report, .. } = answer.swap_remove(at);
            blamed.push(SendBack {
                tip: tip.to_string(),
                pr: entry.pr,
                head: entry.head.clone(),
                reason,
                report: about(Some(report), tip, entry),
            });
        }
    }
    // What is left was named twice, or isn't in the batch.
    if blamed.is_empty() || blamed.len() == entries.len() || !answer.is_empty() {
        return Ok(Vec::new());
    }
    // As for a lone PR, but only a main that passed will do: the halves blame
    // nobody yet.
    let first = blamed[0].pr;
    let broken = watch.main_fails(backend, tip, options);
    broken.map_err(|e| e.waited_for_by(first))?;
    if watch.passed() != Some(tip) {
        return Ok(Vec::new());
    }
    Ok(blamed)
}

/// Which command a lone PR is being ejected for, or that a batch is split
/// because of the full tests.
pub(super) enum Failed {
    /// None: it can't be built, or nothing is ejected.
    No,
    Quick,
    Tests,
    /// The full tests of `candidate`, which holds two or more `entries`.
    Batch {
        candidate: String,
        entries: Vec<Entry>,
    },
}

/// Run the quick check on `candidate`, built on `tip` from `entries`. Like the
/// full tests, it runs again only for a lone PR.
fn run_quick(
    backend: &mut dyn Backend,
    tip: &str,
    candidate: &str,
    entries: &[&Entry],
    options: &Options,
) -> Result<(Verdict, Option<Report>)> {
    let retries = if entries.len() == 1 {
        options.retries
    } else {
        0
    };
    let mut result = backend.quick_test(tip, candidate, entries, options.test_timeout)?;
    for _ in 0..retries {
        if result.0 == Verdict::Pass {
            break;
        }
        result = backend.quick_test(tip, candidate, entries, options.test_timeout)?;
    }
    Ok(result)
}

/// A step with what goes along with it. The report is there only if the step
/// ejects a PR and the backend can say why; [`Failed`] names a command only if
/// it ejects a lone PR for failing that command, or splits a batch for the full
/// tests.
pub(super) type Judged = (Outcome, Option<Report>, Failed);

/// Why a batch failed.
pub(super) struct Failure {
    pub(super) reason: String,
    pub(super) report: Option<Report>,
    /// The command that failed, if one ran.
    pub(super) failed: Failed,
    /// The commit whose full tests failed, if that is what happened.
    pub(super) tested: Option<String>,
}

/// What [`build_batch`] made of a batch.
pub(super) enum Built<'a> {
    /// `commit` holds these PRs and is ready for the full tests.
    Candidate {
        entries: Vec<&'a Entry>,
        commit: String,
    },
    /// These PRs failed together before the full tests; [`judge`] them.
    Failed {
        entries: Vec<&'a Entry>,
        failure: Failure,
    },
    /// One PR is to be ejected, whatever the rest of the batch does.
    Eject(Judged),
}

/// The report about `entry`, built on `base`.
fn about(report: Option<Report>, base: &str, entry: &Entry) -> Option<Report> {
    report.map(|mut report| {
        report.set_main(base);
        report.set_head(&entry.head);
        report
    })
}

/// Build `prs` on `base`, with the quick checks around it. `quick` holds what
/// is known on `base`, and gains the heads that pass.
pub(super) fn build_batch<'a>(
    state: &'a State,
    backend: &mut dyn Backend,
    prs: &[u64],
    base: &str,
    options: &Options,
    quick: &mut Quick,
) -> Result<Built<'a>> {
    let mut entries: Vec<&Entry> = prs.iter().filter_map(|&p| state.entry(p)).collect();
    let quick_enabled = backend.quick_enabled();
    // A lone PR is checked below, as the candidate it is.
    if quick_enabled && entries.len() > 1 {
        for &one in &entries {
            if quick.has_passed(&one.head) {
                continue;
            }
            let (build, built) = backend.build_prefix(base, &[one])?;
            // If it can't be built, the build of the batch decides.
            let Build::Merged(candidate) = build else {
                continue;
            };
            if built != 1 {
                bail!("the queue backend built {built} PRs of a batch of 1");
            }
            match run_quick(backend, base, &candidate, &[one], options)? {
                (Verdict::Pass, _) => quick.pass(&one.head),
                (Verdict::Fail(reason), report) => {
                    let step = Step::Ejected {
                        pr: one.pr,
                        head: one.head.clone(),
                        reason,
                    };
                    let report = about(report, base, one);
                    return Ok(Built::Eject((step.into(), report, Failed::Quick)));
                }
            }
        }
    }
    let (build, built) = backend.build_prefix(base, &entries)?;
    match build {
        Build::Reject { pr, ref reason } => {
            let entry = state.entry(pr);
            let report = entry.and_then(|e| about(backend.explain_build(base, e, &build), base, e));
            let step = Step::Ejected {
                pr,
                head: entry.map(|e| e.head.clone()).unwrap_or_default(),
                reason: reason.clone(),
            };
            Ok(Built::Eject((step.into(), report, Failed::No)))
        }
        Build::Conflict(ref reason) => {
            let report = match entries[..] {
                [one] => backend.explain_build(base, one, &build),
                _ => None,
            };
            let failure = Failure {
                reason: reason.clone(),
                report,
                failed: Failed::No,
                tested: None,
            };
            Ok(Built::Failed { entries, failure })
        }
        Build::Merged(commit) => {
            if built == 0 || built > entries.len() {
                bail!(
                    "the queue backend built {built} PRs of a batch of {}",
                    entries.len()
                );
            }
            // From here on, only the PRs in the candidate count.
            entries.truncate(built);
            let known = matches!(entries[..], [one] if quick.has_passed(&one.head));
            if quick_enabled && !known {
                let checked = run_quick(backend, base, &commit, &entries, options)?;
                if let (Verdict::Fail(reason), report) = checked {
                    let failure = Failure {
                        reason,
                        report,
                        failed: Failed::Quick,
                        tested: None,
                    };
                    return Ok(Built::Failed { entries, failure });
                }
            }
            if let (true, [one]) = (quick_enabled, &entries[..]) {
                quick.pass(&one.head);
            }
            Ok(Built::Candidate { entries, commit })
        }
    }
}

/// Turn the results of `entries`, built on `base`, into a step: land the
/// candidate that passed (with the retry it took, if any), or eject or split
/// the batch that failed.
pub(super) fn judge(
    backend: &mut dyn Backend,
    base: String,
    entries: &[&Entry],
    result: std::result::Result<(String, Option<Flaky>), Failure>,
) -> Result<Judged> {
    let Failure {
        reason,
        report,
        failed,
        tested,
    } = match result {
        Ok((commit, flaky)) => {
            if !backend.land(&base, &commit)? {
                return Ok((Step::MainMoved.into(), None, Failed::No));
            }
            let step = Step::Landed {
                prs: entries.iter().map(|e| (e.pr, e.head.clone())).collect(),
                commit,
                base,
            };
            return Ok((Outcome { step, flaky }, None, Failed::No));
        }
        Err(failure) => failure,
    };
    if let [one] = entries[..] {
        let step = Step::Ejected {
            pr: one.pr,
            head: one.head.clone(),
            reason,
        };
        return Ok((step.into(), about(report, &base, one), failed));
    }
    let prs: Vec<u64> = entries.iter().map(|e| e.pr).collect();
    let (left, right) = prs.split_at(prs.len() / 2);
    let step = Step::Split {
        left: left.to_vec(),
        right: right.to_vec(),
        reason,
    };
    let failed = match tested {
        Some(candidate) => Failed::Batch {
            candidate,
            entries: entries.iter().map(|&e| e.clone()).collect(),
        },
        None => Failed::No,
    };
    Ok((step.into(), None, failed))
}

/// Build and test `prs` on `tip`, and land them if green. `quick` holds what
/// is known on `tip`, and gains the heads that pass.
fn attempt(
    state: &State,
    backend: &mut dyn Backend,
    prs: &[u64],
    tip: String,
    options: &Options,
    quick: &mut Quick,
) -> Result<Judged> {
    let (entries, candidate) = match build_batch(state, backend, prs, &tip, options, quick)? {
        Built::Candidate { entries, commit } => (entries, commit),
        Built::Failed { entries, failure } => {
            return judge(backend, tip, &entries, Err(failure));
        }
        Built::Eject(judged) => return Ok(judged),
    };
    let mut test = || backend.test_report(&tip, &candidate, &entries, options.test_timeout);
    let started = Instant::now();
    let (mut verdict, mut report) = test()?;
    let took = started.elapsed();
    let mut flaky = None;
    // Only a PR about to be ejected is worth another run: a larger batch is
    // split, and its halves are tested again anyway.
    if let [one] = entries[..] {
        for _ in 0..options.retries {
            let Verdict::Fail(reason) = verdict else {
                break;
            };
            flaky.get_or_insert_with(|| Flaky::first(one.pr, reason, report.as_ref(), took));
            (verdict, report) = test()?;
        }
    }
    let result = match verdict {
        Verdict::Pass => Ok((candidate, flaky)),
        Verdict::Fail(reason) => Err(Failure {
            reason,
            report,
            failed: Failed::Tests,
            tested: Some(candidate),
        }),
    };
    judge(backend, tip, &entries, result)
}

/// Record `outcome` in `state`. Works on a state reloaded after another
/// process changed the queue meanwhile: a PR re-enqueued with a new head is
/// left queued (its new head was neither tested nor landed).
pub fn apply(state: &mut State, outcome: &Step) {
    let same_head =
        |state: &State, pr: u64, head: &str| state.entry(pr).is_some_and(|e| e.head == head);
    match outcome {
        Step::Idle | Step::MainMoved => {}
        Step::Landed { prs, commit, base } => {
            for (pr, head) in prs {
                if same_head(state, *pr, head) {
                    state.remove(*pr);
                }
            }
            state.record(Event::Landed {
                prs: prs.iter().map(|(pr, _)| *pr).collect(),
                commit: commit.clone(),
                base: base.clone(),
                yonk_version: Some(super::VERSION.to_string()),
            });
        }
        Step::Ejected { pr, head, reason } => {
            if same_head(state, *pr, head) {
                state.remove(*pr);
                state.record(Event::Ejected {
                    pr: *pr,
                    reason: reason.clone(),
                });
            }
        }
        Step::Split { left, right, .. } => {
            let used = |s: &Vec<u64>| s.iter().any(|p| left.contains(p) || right.contains(p));
            state.splits.retain(|s| !used(s));
            state.splits.insert(0, right.clone());
            state.splits.insert(0, left.clone());
        }
    }
    // Splits only ever name queued PRs.
    let queued: Vec<u64> = state.entries.iter().map(|e| e.pr).collect();
    for split in &mut state.splits {
        split.retain(|p| queued.contains(p));
    }
    state.splits.retain(|s| !s.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pr: u64, touches: &[(&str, Option<&str>)]) -> Entry {
        Entry {
            pr,
            head: format!("h{pr}"),
            touches: touches
                .iter()
                .map(|(p, e)| Touch {
                    path: p.to_string(),
                    entity: e.map(str::to_string),
                })
                .collect(),
        }
    }

    #[test]
    fn overlap_rules() {
        let cases = [
            (Touch::entity("a.ts", "f"), Touch::entity("a.ts", "f"), true),
            (
                Touch::entity("a.ts", "f"),
                Touch::entity("a.ts", "g"),
                false,
            ),
            (Touch::entity("a.ts", "f"), Touch::file("a.ts"), true),
            (Touch::file("a.ts"), Touch::file("a.ts"), true),
            (Touch::file("a.ts"), Touch::file("b.ts"), false),
            (
                Touch::entity("a.ts", "f"),
                Touch::entity("b.ts", "f"),
                false,
            ),
        ];
        for (a, b, want) in cases {
            assert_eq!(a.overlaps(&b), want, "{a:?} vs {b:?}");
            assert_eq!(b.overlaps(&a), want, "{b:?} vs {a:?}");
        }
    }

    #[test]
    fn batch_skips_overlaps_and_keeps_their_order() {
        let entries = vec![
            entry(1, &[("a.ts", Some("f"))]),
            entry(2, &[("a.ts", Some("f"))]), // overlaps 1
            entry(3, &[("a.ts", Some("g"))]),
            entry(4, &[("b.py", None), ("a.ts", Some("f"))]), // overlaps 1 and 2
            entry(5, &[("c.go", Some("F"))]),
        ];
        assert_eq!(batch(&entries, 10), vec![1, 3, 5]);
        assert_eq!(batch(&entries, 2), vec![1, 3]);
        assert_eq!(batch(&entries, 0), vec![1]);
        // Without 1, 2 goes first and 4 still waits behind it.
        assert_eq!(batch(&entries[1..], 10), vec![2, 3, 5]);
        // A PR that overlaps only a skipped PR waits behind it too.
        let chain = vec![
            entry(1, &[("a", None)]),
            entry(2, &[("a", None), ("b", None)]),
            entry(3, &[("b", None)]),
        ];
        assert_eq!(batch(&chain, 10), vec![1]);
    }

    #[test]
    fn enqueue_replaces_and_remove_cleans_splits() {
        let mut s = State::default();
        s.enqueue(entry(1, &[]));
        s.enqueue(entry(2, &[]));
        s.splits = vec![vec![1], vec![2]];
        s.enqueue(entry(1, &[("x", None)]));
        assert_eq!(
            s.entries.iter().map(|e| e.pr).collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert_eq!(s.splits, vec![vec![2]]);
        assert!(s.remove(2));
        assert!(!s.remove(2));
        assert!(s.splits.is_empty());
    }

    fn order(s: &State) -> Vec<u64> {
        s.entries.iter().map(|e| e.pr).collect()
    }

    #[test]
    fn an_urgent_pr_goes_ahead_of_a_plain_queue() {
        let mut s = State::default();
        for pr in 1..=3 {
            s.enqueue(entry(pr, &[]));
        }
        s.enqueue_front(entry(9, &[]));
        assert_eq!(order(&s), [9, 1, 2, 3]);
        assert_eq!(s.next_batch(1), [9]);
        assert_eq!(s.next_batch(8), [9, 1, 2, 3]);
    }

    #[test]
    fn urgent_prs_go_ahead_of_split_halves_in_arrival_order() {
        let mut s = State::default();
        for pr in 1..=4 {
            s.enqueue(entry(pr, &[]));
        }
        s.splits = vec![vec![1, 2], vec![3, 4]];
        s.enqueue_front(entry(8, &[]));
        s.enqueue_front(entry(9, &[]));
        assert_eq!(order(&s), [8, 9, 1, 2, 3, 4]);
        assert_eq!(s.next_batch(8), [8, 9]);
        assert_eq!(s.next_batch(1), [8]);
        // The urgent batch fails: its halves go before a later urgent PR.
        apply(
            &mut s,
            &Step::Split {
                left: vec![8],
                right: vec![9],
                reason: "x".into(),
            },
        );
        s.enqueue_front(entry(10, &[]));
        assert_eq!(s.next_batch(8), [8]);
        s.remove(8);
        assert_eq!(s.next_batch(8), [9]);
        s.remove(9);
        assert_eq!(s.next_batch(8), [10]);
        s.remove(10);
        assert_eq!(s.next_batch(8), [1, 2]);
        assert!(s.urgent.is_empty());
    }

    #[test]
    fn a_queued_pr_that_overlaps_an_urgent_one_waits_for_it() {
        let mut s = State::default();
        for pr in 1..=3 {
            s.enqueue(entry(pr, &[("a", None)]));
        }
        s.splits = vec![vec![1], vec![2, 3]];
        s.enqueue_front(entry(9, &[("a", None)]));
        assert_eq!(s.next_batch(8), [9]);
        s.splits.clear();
        assert_eq!(s.next_batch(8), [9]);
        // Two urgent ones that overlap keep their order.
        s.enqueue_front(entry(7, &[("a", None)]));
        assert_eq!(s.next_batch(8), [9]);
        // Queued again without the flag, it is urgent no longer.
        s.enqueue(entry(9, &[("a", None)]));
        assert_eq!(order(&s), [7, 1, 2, 3, 9]);
        assert_eq!(s.urgent, [7]);
    }

    #[test]
    fn log_is_capped() {
        let mut s = State::default();
        for pr in 0..(LOG_LIMIT as u64 + 7) {
            s.record(Event::Ejected {
                pr,
                reason: String::new(),
            });
        }
        assert_eq!(s.log.len(), LOG_LIMIT);
        assert_eq!(
            s.log[0],
            Event::Ejected {
                pr: 7,
                reason: String::new()
            }
        );
    }
}
