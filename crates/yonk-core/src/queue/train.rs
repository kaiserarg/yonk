//! Testing several batches at once: a train of slots, where each batch is built
//! on the candidate of the one before it. When the first lands, main is its
//! candidate, so the second was built on the tip of main and tested as that
//! exact commit: it lands with no rebuild.
//!
//! The rules, on top of the engine's (see [`super::engine`]):
//!
//! 1. Only the first slot, the head, lands, one commit at a time. A later slot
//!    that passes first waits.
//! 2. No slot is skipped: what is built on a failed batch holds that batch.
//! 3. A verdict on a candidate that is not main yet is a guess. A batch is
//!    split, and a PR ejected, only at the head, while main is the commit it
//!    was built on. If that base never lands, the verdict is forgotten.
//! 4. Nothing is built on a slot that can't land: when one fails with no retry
//!    left, every slot after it is cancelled at once.
//! 5. The result of a cancelled run is ignored, even a pass.
//! 6. The overlap rule covers the whole train: a slot takes no PR that
//!    overlaps a PR of another slot, or an earlier PR that was left out.
//! 7. A run that couldn't test ([`Error::Untested`]) has no verdict. At the
//!    head, that error ends the train. In a later slot, that slot and those
//!    after it are dropped; the ones before it finish, and nothing new starts
//!    until they have. Then the error is returned.
//!
//! The train lives only in memory; the queue state is as with
//! [`super::engine::step`]. A backend with a
//! [`parallel_limit`](Backend::parallel_limit) of 1 gets a train of one slot,
//! tested with [`Backend::test_report`].

use super::engine::{
    apply, build_batch, conclude, judge, must_wait, remove_waiting, Backend, Built, Entry, Failed,
    Failure, Flaky, Judged, MainWatch, Options, Progress, Quick, State, Step, Ticket, Verdict,
};
use std::time::Instant;

use super::size::Sizes;
use super::{Error, Result};
use crate::failure::Report;

/// The batches under test, the head first. Keep one per run of the queue, and
/// call [`Train::cancel`] before dropping it early.
#[derive(Default)]
pub struct Train {
    slots: Vec<Slot>,
    /// The batches started so far, later cancelled ones included.
    started: usize,
    /// The most that may be started; `None` sets no limit.
    max: Option<usize>,
    /// Why a later slot could not be tested, until the slots ahead are done.
    untested: Option<Error>,
}

/// What one [`Train::advance`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
// One is made per finished run, so its size is nothing to save.
#[allow(clippy::large_enum_variant)]
pub enum Turn {
    /// Nothing to record yet: reload the state and call again.
    Waiting,
    /// As [`super::engine::step_reported`]: save it, reload and call again.
    Progress(Progress, Option<Report>),
}

struct Slot {
    /// The commit the batch was built on: main, or the slot before's candidate.
    base: String,
    /// The PRs in the candidate, or those that failed to make one.
    entries: Vec<Entry>,
    /// Heads that passed the quick check alone on `base`.
    quick_passed: Vec<String>,
    run: Run,
}

enum Run {
    Testing {
        candidate: String,
        /// `None` for a serial backend, which tests when it is waited for.
        ticket: Option<Ticket>,
        /// When the first run was started.
        began: Instant,
        retried: u32,
        flaky: Option<Flaky>,
    },
    Passed {
        candidate: String,
        flaky: Option<Flaky>,
    },
    /// The batch failed; it is split, or its lone PR ejected, at the head.
    Failed(Failure),
    /// One PR is ejected at the head, whatever the rest of the batch does.
    Rejected(Judged),
}

fn refs(entries: &[Entry]) -> Vec<&Entry> {
    entries.iter().collect()
}

impl Slot {
    /// What a later batch can be built on: the candidate, while it may land.
    fn candidate(&self) -> Option<&str> {
        match &self.run {
            Run::Testing { candidate, .. } | Run::Passed { candidate, .. } => Some(candidate),
            Run::Failed(_) | Run::Rejected(_) => None,
        }
    }

    fn decided(&self) -> bool {
        !matches!(self.run, Run::Testing { .. })
    }
}

impl Train {
    pub fn new() -> Train {
        Train::default()
    }

    /// A train that starts at most `max` batches, counting those that are
    /// cancelled later and those that fail to build. Once that many are
    /// started it only finishes the ones it has: see [`Train::is_done`].
    pub fn limited(max: usize) -> Train {
        Train {
            max: Some(max),
            ..Train::default()
        }
    }

    /// Whether the limit of [`Train::limited`] is used up and no batch is
    /// left: [`Train::advance`] would do nothing more, not even say that a
    /// batch could not be tested.
    pub fn is_done(&self) -> bool {
        self.slots.is_empty() && self.spent() && self.untested.is_none()
    }

    /// Start no more batches: as if the limit of [`Train::limited`] were used
    /// up now. After an error, call it again.
    pub fn start_no_more(&mut self) {
        self.max = Some(self.started);
    }

    fn spent(&self) -> bool {
        self.max.is_some_and(|max| self.started >= max)
    }

    /// The PRs of the first batch, the one that lands next; none if the train
    /// is empty.
    pub fn head(&self) -> Vec<u64> {
        let head = self.slots.first();
        head.map_or_else(Vec::new, |s| s.entries.iter().map(|e| e.pr).collect())
    }

    /// Do the next thing: act on the head's verdict if it has one, else start
    /// runs up to `sizes.train` (and the backend's limit) and wait for one to
    /// end. `state` is the queue as just loaded. It changes only when
    /// [`Turn::Progress`] is returned, as by
    /// [`step_reported`](super::engine::step_reported). On error nothing
    /// landed, `state` is unchanged and every run is cancelled. After
    /// [`Error::Untested`] the batches count as not started: wait, then call
    /// again.
    pub fn advance(
        &mut self,
        state: &mut State,
        backend: &mut dyn Backend,
        sizes: Sizes,
        options: &Options,
        watch: &mut MainWatch,
    ) -> Result<Turn> {
        // Those that ended before this call: they keep counting.
        let finished = self.started - self.slots.len();
        let turn = self.turn(state, backend, sizes, options, watch);
        if let Err(e) = &turn {
            self.drop_from(backend, 0);
            if e.is_untested() {
                self.started = finished;
            }
        }
        turn
    }

    /// The queue was paused: cancel every run but the head's, whose test may
    /// end. Returns whether there is something left to do for the head: while
    /// there is, call [`Train::advance`] with a train of one slot, so that
    /// nothing new starts. A head that passed can't land and is forgotten.
    pub fn finish_head(&mut self, backend: &mut dyn Backend) -> bool {
        let passed = |s: &Slot| matches!(s.run, Run::Passed { .. });
        let keep = usize::from(!self.slots.first().is_some_and(passed));
        self.drop_from(backend, keep);
        !self.slots.is_empty()
    }

    /// Cancel every run and forget every verdict.
    pub fn cancel(&mut self, backend: &mut dyn Backend) {
        self.drop_from(backend, 0);
    }

    /// Cancel the slots from `from` on.
    fn drop_from(&mut self, backend: &mut dyn Backend, from: usize) {
        for slot in self.slots.drain(from.min(self.slots.len())..) {
            if let Run::Testing {
                ticket: Some(ticket),
                ..
            } = slot.run
            {
                // Its result is ignored whether or not it stops, and an error
                // here must not lose a landing that is already made.
                let _ = backend.cancel(ticket);
            }
        }
    }

    fn turn(
        &mut self,
        state: &mut State,
        backend: &mut dyn Backend,
        sizes: Sizes,
        options: &Options,
        watch: &mut MainWatch,
    ) -> Result<Turn> {
        if self.slots.is_empty() && state.entries.is_empty() {
            self.untested = None;
            watch.clear();
            apply(state, &Step::Idle);
            return Ok(progress(Step::Idle));
        }
        if self.slots.is_empty() {
            if let Some(untested) = self.untested.take() {
                return Err(untested);
            }
        }
        let tip = backend.tip()?;
        watch.refresh(&tip, state);
        // The train is empty then: a batch that fails ends it.
        if let Some((progress, report)) = watch.send_back(state) {
            return Ok(Turn::Progress(progress, report));
        }
        if let Some(head) = self.slots.first() {
            if head.base != tip {
                self.drop_from(backend, 0);
                return Ok(progress(Step::MainMoved));
            }
            for passed in &head.quick_passed {
                watch.quick.pass(passed);
            }
        }
        let broken = !watch.held.is_empty()
            || watch.tests_broken().is_some()
            || watch.quick_broken().is_some();
        self.drop_stale(state, backend, broken, watch);
        if self.slots.first().is_some_and(Slot::decided) {
            return self.settle(state, backend, tip, broken, options, watch);
        }
        self.fill(state, backend, &tip, broken, sizes, options, watch)?;
        match self.slots.first() {
            None => {
                let Some(main) = watch.broken() else {
                    return Ok(progress(Step::Idle));
                };
                state.splits.clear();
                Ok(Turn::Progress(Progress::Stopped(main), None))
            }
            // Acted on by the next call, on the state as it is then.
            Some(head) if head.decided() => Ok(Turn::Waiting),
            Some(_) => {
                self.wait(backend, options)?;
                Ok(Turn::Waiting)
            }
        }
    }

    /// Cancel the slots that the queue, as it is now, no longer wants. The
    /// head stays: as with a serial queue, it may still land what it tested.
    fn drop_stale(
        &mut self,
        state: &State,
        backend: &mut dyn Backend,
        broken: bool,
        watch: &MainWatch,
    ) {
        // A PR that was taken out, or has a new head.
        let changed = |slot: &Slot| {
            slot.entries
                .iter()
                .any(|e| !state.entry(e.pr).is_some_and(|now| now.head == e.head))
        };
        if let Some(at) = self.slots.iter().skip(1).position(changed) {
            self.drop_from(backend, at + 1);
        }
        if broken {
            self.drop_from(backend, 1);
        }
        // An urgent PR that could run instead of slots that aren't urgent.
        let urgent = |pr: &u64| state.urgent.contains(pr);
        let holds_urgent = |slot: &Slot| slot.entries.iter().any(|e| urgent(&e.pr));
        let Some(at) = self.slots.iter().skip(1).position(|s| !holds_urgent(s)) else {
            return;
        };
        let view = self.view(state, at + 1, backend, watch, broken);
        let waiting = state.urgent.iter().any(|&pr| {
            let in_a_slot = self
                .slots
                .iter()
                .any(|s| s.entries.iter().any(|e| e.pr == pr));
            !in_a_slot && view.may_run(pr)
        });
        if waiting {
            self.drop_from(backend, at + 1);
        }
    }

    /// The queue as the slot after the first `slots` ones sees it: without held
    /// and waiting PRs, the PRs of those slots and the PRs that must wait for one of them.
    fn view(
        &self,
        state: &State,
        slots: usize,
        backend: &dyn Backend,
        watch: &MainWatch,
        broken: bool,
    ) -> State {
        let mut view = state.clone();
        watch.remove_held(&mut view);
        remove_waiting(&mut view, backend);
        let mut ahead: Vec<&Entry> = self.slots[..slots]
            .iter()
            .flat_map(|s| &s.entries)
            .collect();
        let busy: Vec<u64> = ahead.iter().map(|e| e.pr).collect();
        let mut out = busy.clone();
        for entry in &view.entries {
            if !busy.contains(&entry.pr) && ahead.iter().any(|a| a.overlaps(entry)) {
                ahead.push(entry);
                out.push(entry.pr);
            }
        }
        for pr in out {
            view.remove(pr);
        }
        if broken {
            view.splits.clear();
        }
        view
    }

    /// Add slots while there is room and something to build them on.
    #[allow(clippy::too_many_arguments)]
    fn fill(
        &mut self,
        state: &State,
        backend: &mut dyn Backend,
        tip: &str,
        broken: bool,
        sizes: Sizes,
        options: &Options,
        watch: &mut MainWatch,
    ) -> Result<()> {
        let parallel = backend.parallel_limit() > 1;
        let (length, max_batch) = match broken {
            true => (1, 1),
            false => (
                sizes.train.min(backend.parallel_limit()).max(1),
                sizes.batch,
            ),
        };
        while self.slots.len() < length && !self.spent() && self.untested.is_none() {
            let base = match self.slots.last() {
                None => tip.to_string(),
                Some(last) => match last.candidate() {
                    Some(candidate) => candidate.to_string(),
                    None => break,
                },
            };
            let view = self.view(state, self.slots.len(), backend, watch, broken);
            let prs = view.next_batch(max_batch);
            if prs.is_empty() {
                break;
            }
            // What passes on a base that isn't main yet is kept with the slot.
            let mut apart = Quick::at(&base);
            let head = self.slots.is_empty();
            let quick = if head { &mut watch.quick } else { &mut apart };
            let built = match build_batch(&view, backend, &prs, &base, options, quick) {
                // The quick check couldn't run: the slots ahead still can land.
                Err(e) if e.is_untested() && !head => {
                    self.untested = Some(e);
                    break;
                }
                built => built?,
            };
            let quick_passed = apart.passed;
            let (entries, run) = match built {
                Built::Candidate { entries, commit } => {
                    let began = Instant::now();
                    let ticket = match parallel {
                        true => Some(backend.start_test(
                            &base,
                            &commit,
                            &entries,
                            options.test_timeout,
                        )?),
                        false => None,
                    };
                    let run = Run::Testing {
                        candidate: commit,
                        ticket,
                        began,
                        retried: 0,
                        flaky: None,
                    };
                    (entries.into_iter().cloned().collect(), run)
                }
                Built::Failed { entries, failure } => {
                    (entries.into_iter().cloned().collect(), Run::Failed(failure))
                }
                // Choose again without it. This ends, as in `step_reported`.
                Built::Eject(judged) if must_wait(&judged, backend) => continue,
                Built::Eject(judged) => {
                    let entries = prs.iter().filter_map(|&pr| view.entry(pr));
                    (entries.cloned().collect(), Run::Rejected(judged))
                }
            };
            self.started += 1;
            self.slots.push(Slot {
                base,
                entries,
                quick_passed,
                run,
            });
        }
        Ok(())
    }

    /// Wait for one run to end, and note its result.
    fn wait(&mut self, backend: &mut dyn Backend, options: &Options) -> Result<()> {
        let parallel = backend.parallel_limit() > 1;
        // A serial backend tests during this call.
        let called = Instant::now();
        let (at, tested) = if parallel {
            let (done, tested) = backend.next_result()?;
            let of_done = |slot: &Slot| matches!(slot.run, Run::Testing { ticket, .. } if ticket == Some(done));
            // A cancelled run has no slot.
            let Some(at) = self.slots.iter().position(of_done) else {
                return Ok(());
            };
            (at, tested)
        } else {
            let Some(Slot {
                base,
                entries,
                run: Run::Testing { candidate, .. },
                ..
            }) = self.slots.first()
            else {
                return Ok(());
            };
            let tested = backend.test_report(base, candidate, &refs(entries), options.test_timeout);
            (0, tested)
        };
        let (verdict, report) = match tested {
            Err(e) if e.is_untested() && at > 0 => {
                self.started -= self.slots.len() - at;
                self.drop_from(backend, at + 1);
                // Its run is over, so there is nothing to cancel.
                self.slots.truncate(at);
                self.untested = Some(e);
                return Ok(());
            }
            tested => tested?,
        };
        let slot = &mut self.slots[at];
        let Run::Testing {
            candidate,
            ticket,
            began,
            retried,
            flaky,
        } = &mut slot.run
        else {
            return Ok(());
        };
        let took = if parallel { *began } else { called }.elapsed();
        let reason = match verdict {
            Verdict::Pass => {
                slot.run = Run::Passed {
                    candidate: std::mem::take(candidate),
                    flaky: flaky.take(),
                };
                return Ok(());
            }
            Verdict::Fail(reason) => reason,
        };
        // Only a PR about to be ejected is worth another run.
        if let [one] = &slot.entries[..] {
            if *retried < options.retries {
                *retried += 1;
                flaky.get_or_insert_with(|| Flaky::first(one.pr, reason, report.as_ref(), took));
                // The old ticket's run is over; without a new one the slot
                // must not be left pointing at it.
                if ticket.take().is_some() {
                    *ticket = Some(backend.start_test(
                        &slot.base,
                        candidate,
                        &[one],
                        options.test_timeout,
                    )?);
                }
                return Ok(());
            }
        }
        let candidate = std::mem::take(candidate);
        slot.run = Run::Failed(Failure {
            reason,
            report,
            failed: Failed::Tests,
            tested: Some(candidate),
        });
        self.drop_from(backend, at + 1);
        Ok(())
    }

    /// Act on the head's verdict. Its base is `tip`, the tip of main.
    fn settle(
        &mut self,
        state: &mut State,
        backend: &mut dyn Backend,
        tip: String,
        broken: bool,
        options: &Options,
        watch: &mut MainWatch,
    ) -> Result<Turn> {
        let slot = self.slots.remove(0);
        let judged = match slot.run {
            Run::Passed { candidate, flaky } => {
                let entries = refs(&slot.entries);
                judge(backend, slot.base, &entries, Ok((candidate, flaky)))?
            }
            Run::Failed(failure) => judge(backend, slot.base, &refs(&slot.entries), Err(failure))?,
            Run::Rejected(judged) => judged,
            // Not decided: put it back.
            run @ Run::Testing { .. } => {
                self.slots.insert(0, Slot { run, ..slot });
                return Ok(Turn::Waiting);
            }
        };
        let landed = matches!(judged.0.step, Step::Landed { .. });
        if !landed {
            // Nothing built on this slot, or on the old main, can land.
            self.drop_from(backend, 0);
        }
        // Testing main takes a while, and nobody is ejected on a base that is
        // no longer main: run it first, then look at main again.
        if let Step::Ejected { pr, .. } = judged.0.step {
            let waits = |e: Error| e.waited_for_by(pr);
            let tested = match judged.2 {
                Failed::No | Failed::Batch { .. } => false,
                Failed::Quick => {
                    watch.quick_main_fails(backend, options).map_err(waits)?;
                    true
                }
                Failed::Tests => {
                    watch.main_fails(backend, &tip, options).map_err(waits)?;
                    true
                }
            };
            if tested && backend.tip()? != tip {
                return Ok(progress(Step::MainMoved));
            }
        }
        let (progress, report) = conclude(state, backend, judged, &tip, broken, options, watch)?;
        Ok(Turn::Progress(progress, report))
    }
}

/// A step with nothing to say about it.
fn progress(step: Step) -> Turn {
    Turn::Progress(Progress::Done(step.into()), None)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, VecDeque};
    use std::time::Duration;

    use super::super::engine::{step_reported, Build, Ended, Event, Outcome, Touch, Waiting};
    use super::super::error::bail;
    use super::*;

    /// A commit is main's name and the PRs on it, such as `m+1+2`. A test
    /// says which run ends next, and how.
    #[derive(Default)]
    struct Fake {
        tip: String,
        limit: usize,
        /// The candidate of each run; ticket `n` is `started[n - 1]`.
        started: Vec<String>,
        running: BTreeSet<u64>,
        cancelled: Vec<u64>,
        peak: usize,
        results: VecDeque<(u64, bool)>,
        passed: BTreeSet<(String, String)>,
        landed: Vec<String>,
        rejects: BTreeSet<u64>,
        /// PRs that must wait, and those that a build found waiting.
        waits: BTreeSet<u64>,
        waiting: Vec<Waiting>,
        quick_bad: BTreeSet<u64>,
        quick: bool,
        /// A batch ends before any of these that is not its first PR.
        cut: BTreeSet<u64>,
        main_bad: bool,
        /// Someone else pushes while main is tested.
        moves_in_main_test: bool,
        /// Someone else pushes just before the next landing.
        moves_on_land: bool,
        /// Serial runs: PRs whose tests fail.
        bad: BTreeSet<u64>,
        serial_runs: usize,
        /// The next run that ends could not test.
        outage: bool,
        /// Main can't be tested.
        main_outage: bool,
        /// This many quick checks run before one that can't.
        quick_outage: Option<usize>,
    }

    fn holds(commit: &str, pr: u64) -> bool {
        commit.split('+').skip(1).any(|p| p == pr.to_string())
    }

    impl Backend for Fake {
        fn tip(&mut self) -> Result<String> {
            Ok(self.tip.clone())
        }

        fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
            if let Some(e) = batch.iter().find(|e| self.waits.contains(&e.pr)) {
                self.waiting.push(Waiting {
                    pr: e.pr,
                    head: e.head.clone(),
                    reason: "waits".into(),
                });
                return Ok(Build::Reject {
                    pr: e.pr,
                    reason: "waits".into(),
                });
            }
            if let Some(e) = batch.iter().find(|e| self.rejects.contains(&e.pr)) {
                return Ok(Build::Reject {
                    pr: e.pr,
                    reason: "rejected".into(),
                });
            }
            let prs: String = batch.iter().map(|e| format!("+{}", e.pr)).collect();
            Ok(Build::Merged(format!("{tip}{prs}")))
        }

        fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
            let cut = batch.iter().skip(1).position(|e| self.cut.contains(&e.pr));
            let built = cut.map_or(batch.len(), |at| at + 1);
            Ok((self.build(tip, &batch[..built])?, built))
        }

        fn test(&mut self, tip: &str, candidate: &str, _: &[&Entry]) -> Result<Verdict> {
            self.serial_runs += 1;
            if self.bad.iter().any(|&pr| holds(candidate, pr)) {
                return Ok(Verdict::Fail("tests failed".into()));
            }
            self.passed.insert((tip.into(), candidate.into()));
            Ok(Verdict::Pass)
        }

        fn test_main(&mut self, _: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
            if self.main_outage {
                return Err(Error::untested("CI is down", &[]));
            }
            if self.moves_in_main_test {
                self.tip = "x".into();
            }
            Ok(Some(match self.main_bad {
                true => Verdict::Fail("main fails".into()),
                false => Verdict::Pass,
            }))
        }

        fn quick_enabled(&self) -> bool {
            self.quick
        }

        fn quick_test(
            &mut self,
            _: &str,
            candidate: &str,
            _: &[&Entry],
            _: Option<Duration>,
        ) -> Result<(Verdict, Option<Report>)> {
            match &mut self.quick_outage {
                Some(0) => return Err(Error::untested("CI is down", &[])),
                Some(left) => *left -= 1,
                None => {}
            }
            let bad = self.quick_bad.iter().any(|&pr| holds(candidate, pr));
            let verdict = match bad {
                true => Verdict::Fail("quick check failed".into()),
                false => Verdict::Pass,
            };
            Ok((verdict, None))
        }

        fn quick_test_main(&mut self, _: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
            Ok(Some(Verdict::Pass))
        }

        fn waiting(&self) -> Vec<Waiting> {
            self.waiting.clone()
        }

        fn parallel_limit(&self) -> usize {
            self.limit
        }

        fn start_test(
            &mut self,
            base: &str,
            candidate: &str,
            _: &[&Entry],
            _: Option<Duration>,
        ) -> Result<Ticket> {
            assert!(candidate.starts_with(base), "{candidate} on {base}");
            self.started.push(candidate.into());
            let ticket = self.started.len() as u64;
            self.running.insert(ticket);
            self.peak = self.peak.max(self.running.len());
            Ok(Ticket(ticket))
        }

        fn next_result(&mut self) -> Result<Ended> {
            let Some((ticket, pass)) = self.results.pop_front() else {
                bail!("no run ended");
            };
            self.running.remove(&ticket);
            if std::mem::take(&mut self.outage) {
                return Ok((Ticket(ticket), Err(Error::untested("CI is down", &[]))));
            }
            let candidate = &self.started[ticket as usize - 1];
            let verdict = match pass {
                true => {
                    let base = candidate.rsplit_once('+').map_or("", |(base, _)| base);
                    self.passed.insert((base.into(), candidate.clone()));
                    Verdict::Pass
                }
                false => Verdict::Fail("tests failed".into()),
            };
            Ok((Ticket(ticket), Ok((verdict, None))))
        }

        fn cancel(&mut self, ticket: Ticket) -> Result<()> {
            self.running.remove(&ticket.0);
            self.cancelled.push(ticket.0);
            Ok(())
        }

        fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
            if std::mem::take(&mut self.moves_on_land) {
                self.tip = "x".into();
            }
            if self.tip != tip {
                return Ok(false);
            }
            // Batches of several PRs have the base further back.
            assert!(
                self.passed
                    .iter()
                    .any(|(base, c)| c == candidate && tip.starts_with(base.as_str())),
                "{candidate} lands on {tip} untested"
            );
            self.tip = candidate.into();
            self.landed.push(candidate.into());
            Ok(true)
        }
    }

    fn entry(pr: u64, file: &str) -> Entry {
        Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![Touch::file(file)],
        }
    }

    struct Run {
        state: State,
        fake: Fake,
        train: Train,
        watch: MainWatch,
        sizes: Sizes,
        options: Options,
    }

    /// PRs 1 to `prs`, none overlapping another.
    fn run(prs: u64, batch: usize, train: usize) -> Run {
        let mut state = State::default();
        for pr in 1..=prs {
            state.enqueue(entry(pr, &format!("f{pr}")));
        }
        Run {
            state,
            fake: Fake {
                tip: "m".into(),
                limit: train,
                ..Fake::default()
            },
            train: Train::new(),
            watch: MainWatch::default(),
            sizes: Sizes { batch, train },
            options: Options::default(),
        }
    }

    impl Run {
        fn advance(&mut self) -> Result<Turn> {
            self.train.advance(
                &mut self.state,
                &mut self.fake,
                self.sizes,
                &self.options,
                &mut self.watch,
            )
        }

        /// Run `ticket` ends; nothing is recorded yet.
        #[track_caller]
        fn ends(&mut self, ticket: u64, pass: bool) {
            self.fake.results.push_back((ticket, pass));
            let before = self.state.clone();
            assert_eq!(self.advance().unwrap(), Turn::Waiting);
            assert!(self.fake.results.is_empty(), "run {ticket} not waited for");
            assert_eq!(self.state, before);
        }

        #[track_caller]
        fn step(&mut self) -> Progress {
            match self.advance().unwrap() {
                Turn::Progress(progress, _) => progress,
                Turn::Waiting => panic!("nothing to record"),
            }
        }

        /// The step that lands `commit`.
        #[track_caller]
        fn lands(&mut self, commit: &str) {
            match self.step() {
                Progress::Done(outcome) => match outcome.step {
                    Step::Landed { commit: got, .. } => assert_eq!(got, commit),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            }
            assert_eq!(self.fake.landed.last().map(String::as_str), Some(commit));
        }

        #[track_caller]
        fn ejects(&mut self, want: u64) {
            match self.step() {
                Progress::Done(outcome) => match outcome.step {
                    Step::Ejected { pr, .. } => assert_eq!(pr, want),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            }
        }

        #[track_caller]
        fn main_moved(&mut self) {
            assert_eq!(self.step(), Progress::Done(Step::MainMoved.into()));
        }

        fn queued(&self) -> Vec<u64> {
            self.state.entries.iter().map(|e| e.pr).collect()
        }
    }

    #[test]
    fn a_passing_successor_of_a_failed_batch_is_discarded() {
        let mut r = run(3, 1, 3);
        r.ends(2, true);
        r.ends(1, false);
        assert_eq!(r.fake.started, ["m+1", "m+1+2", "m+1+2+3"]);
        assert_eq!(r.fake.cancelled, [3]);
        r.ejects(1);
        assert!(r.fake.landed.is_empty());
        r.ends(4, true);
        r.lands("m+2");
    }

    #[test]
    fn a_waiting_pr_keeps_its_place_and_blocks_no_slot() {
        let mut r = run(4, 1, 3);
        // One that overlaps it may go first.
        r.state.entries[2].touches = r.state.entries[1].touches.clone();
        r.fake.waits.insert(2);
        r.ends(1, true);
        assert_eq!(r.fake.started, ["m+1", "m+1+3", "m+1+3+4"]);
        r.lands("m+1");
        r.ends(2, true);
        r.lands("m+1+3");
        r.ends(3, true);
        r.lands("m+1+3+4");
        assert!(r.fake.cancelled.is_empty());
        assert_eq!(r.step(), Progress::Done(Step::Idle.into()));
        assert_eq!(r.queued(), [2]);
        assert_eq!(r.state.log.len(), 3, "{:?}", r.state.log);
    }

    #[test]
    fn a_waiting_pr_is_left_out_of_a_serial_batch() {
        let mut r = run(3, 8, 1);
        r.fake.waits.extend([1, 2]);
        let mut step = || {
            let (state, fake) = (&mut r.state, &mut r.fake);
            let done = step_reported(state, fake, 8, &r.options, &mut r.watch);
            done.unwrap().0
        };
        assert!(matches!(
            step(),
            Progress::Done(Outcome { step: Step::Landed { commit, .. }, .. }) if commit == "m+3"
        ));
        assert_eq!(step(), Progress::Done(Step::Idle.into()));
        assert_eq!(r.queued(), [1, 2]);

        // Another head of it is looked at afresh.
        r.fake.waits.clear();
        r.state.entries[0].head = "new".into();
        assert_eq!(r.advance().unwrap(), Turn::Waiting);
        r.lands("m+3+1");
        assert_eq!(r.queued(), [2]);
    }

    #[test]
    fn an_early_pass_waits_for_its_base() {
        let mut r = run(3, 1, 3);
        r.ends(3, true);
        r.ends(2, true);
        assert!(r.fake.landed.is_empty());
        r.ends(1, true);
        r.lands("m+1");
        r.lands("m+1+2");
        r.lands("m+1+2+3");
        assert_eq!(r.fake.started.len(), 3, "a slot was rebuilt");
        assert_eq!(r.step(), Progress::Done(Step::Idle.into()));
    }

    #[test]
    fn a_speculative_failure_blames_nobody_until_its_base_lands() {
        let mut r = run(3, 1, 3);
        r.ends(2, false);
        assert_eq!(r.fake.cancelled, [3], "nothing stays on a failed slot");
        assert!(r.state.log.is_empty());
        r.ends(1, true);
        r.lands("m+1");
        r.ejects(2);

        // Its base fails instead: the verdict is forgotten.
        let mut r = run(2, 1, 2);
        r.ends(2, false);
        r.ends(1, false);
        r.ejects(1);
        assert_eq!(r.queued(), [2]);
        assert_eq!(r.state.log.len(), 1);
    }

    #[test]
    fn a_speculative_rejection_or_quick_failure_waits_too() {
        let reject: fn(&mut Fake) = |fake| {
            fake.rejects.insert(2);
        };
        let quick: fn(&mut Fake) = |fake| {
            fake.quick = true;
            fake.quick_bad.insert(2);
        };
        for set in [reject, quick] {
            let mut r = run(3, 1, 3);
            set(&mut r.fake);
            r.ends(1, true);
            assert_eq!(r.fake.started, ["m+1"], "nothing is built on it");
            assert_eq!(r.queued(), [1, 2, 3]);
            r.lands("m+1");
            r.ejects(2);
        }
    }

    #[test]
    fn main_moving_discards_every_verdict() {
        // Seen when a result arrives.
        let mut r = run(3, 1, 3);
        r.ends(2, true);
        r.ends(1, true);
        r.fake.tip = "x".into();
        r.main_moved();
        assert!(r.fake.running.is_empty());
        assert_eq!(r.queued(), [1, 2, 3]);
        assert!(r.state.log.is_empty());
        r.ends(4, true);
        assert_eq!(r.fake.started[3], "x+1");
        r.lands("x+1");

        // Seen by the landing itself.
        let mut r = run(2, 1, 2);
        r.ends(1, true);
        r.fake.moves_on_land = true;
        r.main_moved();
        assert_eq!(r.fake.cancelled, [2]);
        assert!(r.fake.landed.is_empty() && r.state.log.is_empty());

        // While main is tested, before an ejection.
        let mut r = run(2, 1, 2);
        r.ends(1, false);
        r.fake.moves_in_main_test = true;
        r.main_moved();
        assert_eq!(r.queued(), [1, 2]);
        assert!(r.state.log.is_empty());
    }

    #[test]
    fn a_cancelled_pass_is_ignored() {
        let mut r = run(3, 1, 3);
        r.ends(1, false);
        assert_eq!(r.fake.cancelled, [2, 3]);
        r.ejects(1);
        // The pass of the dropped `m+1+2` arrives late.
        r.ends(2, true);
        assert!(r.fake.landed.is_empty());
        assert_eq!(r.queued(), [2, 3]);
        r.ends(4, true);
        r.lands("m+2");
    }

    #[test]
    fn a_dequeued_or_repushed_pr_drops_its_slot_and_later_ones() {
        let dequeue: fn(&mut State) = |state| {
            state.remove(2);
        };
        let repush: fn(&mut State) = |state| {
            state.enqueue(Entry {
                head: "new".into(),
                ..entry(2, "f2")
            });
        };
        for (change, next) in [(dequeue, "m+1+3"), (repush, "m+1+3")] {
            let mut r = run(3, 1, 3);
            r.ends(2, true);
            change(&mut r.state);
            r.ends(1, true);
            assert_eq!(r.fake.cancelled, [3]);
            assert_eq!(r.fake.started[3], next);
            r.lands("m+1");
            // The old pass of `m+1+2` went with its slot.
            r.ends(4, true);
            r.lands("m+1+3");
        }
        // The head may still land what it tested; a new head stays queued.
        let mut r = run(2, 1, 2);
        r.ends(2, true);
        r.state.enqueue(Entry {
            head: "new".into(),
            ..entry(1, "f1")
        });
        r.ends(1, true);
        r.lands("m+1");
        assert!(r.queued().contains(&1));
    }

    #[test]
    fn an_urgent_pr_takes_the_place_of_slots_behind_the_head() {
        let mut r = run(3, 1, 3);
        r.ends(3, true);
        r.state.enqueue_front(entry(9, "f9"));
        r.ends(1, true);
        assert_eq!(r.fake.cancelled, [2]);
        assert_eq!(r.fake.started[3..], ["m+1+9", "m+1+9+2"]);

        // One that must wait for the head cancels nothing.
        let mut r = run(3, 1, 3);
        r.ends(3, true);
        r.state.enqueue_front(entry(9, "f1"));
        r.ends(2, true);
        assert!(r.fake.cancelled.is_empty());
    }

    #[test]
    fn the_overlap_rule_covers_the_whole_train() {
        let mut r = run(0, 1, 3);
        for (pr, file) in [(1, "a"), (2, "a"), (3, "b")] {
            r.state.enqueue(entry(pr, file));
        }
        // 2 also touches c, so 4 waits behind it.
        r.state.entries[1].touches.push(Touch::file("c"));
        r.state.enqueue(entry(4, "c"));
        r.ends(1, true);
        assert_eq!(r.fake.started, ["m+1", "m+1+3"]);
    }

    #[test]
    fn a_short_batch_leaves_the_rest_to_later_slots() {
        let mut r = run(3, 3, 3);
        r.fake.cut.insert(2);
        r.ends(1, true);
        assert_eq!(r.fake.started, ["m+1", "m+1+2+3"]);
    }

    #[test]
    fn a_flaky_retry_keeps_the_train_a_flaky_batch_splits_it() {
        let mut r = run(2, 1, 2);
        r.options.retries = 1;
        r.ends(2, true);
        r.ends(1, false);
        assert!(r.fake.cancelled.is_empty());
        r.ends(3, true);
        assert_eq!(r.fake.started, ["m+1", "m+1+2", "m+1"]);
        match r.step() {
            Progress::Done(outcome) => assert_eq!(outcome.flaky.map(|f| f.pr), Some(1)),
            other => panic!("{other:?}"),
        }
        r.lands("m+1+2");

        // A slot that is not the head retries the same way.
        let mut r = run(3, 1, 3);
        r.options.retries = 1;
        r.ends(2, false);
        assert!(r.fake.cancelled.is_empty());
        assert_eq!(r.fake.started[3], "m+1+2");
        r.ends(4, false);
        assert_eq!(r.fake.cancelled, [3]);

        // A batch is split, not retried, and the right half goes on the left.
        let mut r = run(4, 2, 2);
        r.options.retries = 1;
        r.ends(1, false);
        assert_eq!(r.fake.cancelled, [2]);
        assert!(matches!(
            r.step(),
            Progress::Done(Outcome {
                step: Step::Split { .. },
                ..
            })
        ));
        r.ends(3, true);
        assert_eq!(r.fake.started[2..], ["m+1", "m+1+2"]);
    }

    #[test]
    fn a_broken_main_holds_prs_with_a_long_train() {
        let mut r = run(3, 3, 3);
        r.sizes.batch = 1;
        r.fake.main_bad = true;
        r.ends(1, false);
        assert!(matches!(r.step(), Progress::Held { pr: 1, .. }));
        assert!(r.fake.running.is_empty(), "a hold cancels the train");
        r.sizes.batch = 3;
        // One PR at a time from now on.
        r.ends(4, false);
        assert_eq!(r.fake.running.len(), 0);
        assert_eq!(r.fake.started[3..], ["m+2"]);
        assert!(matches!(r.step(), Progress::Held { pr: 2, .. }));
        r.ends(5, false);
        assert!(matches!(r.step(), Progress::Held { pr: 3, .. }));
        assert!(matches!(r.step(), Progress::Stopped(_)));
        assert_eq!(r.queued(), [1, 2, 3]);
        assert!(r.state.log.is_empty());
    }

    #[test]
    fn runs_stay_within_the_limit() {
        for (asked, limit, want) in [(5, 2, 2), (2, 5, 2), (0, 5, 1)] {
            let mut r = run(8, 1, asked);
            r.fake.limit = limit;
            r.options.retries = 1;
            // The newest run ends first; every third fails.
            for _ in 0..200 {
                let newest = r.fake.running.last().copied();
                let next = r.fake.started.len() as u64 + 1;
                let ticket = newest.unwrap_or(next);
                r.fake.results = VecDeque::from([(ticket, ticket % 3 != 0)]);
                if r.advance().unwrap() == Turn::Progress(Progress::Done(Step::Idle.into()), None) {
                    break;
                }
            }
            assert!(r.state.entries.is_empty(), "{:?}", r.queued());
            assert_eq!(r.fake.peak, want, "asked {asked}, limit {limit}");
        }
    }

    impl Run {
        /// The next advance can't test, and changes nothing.
        #[track_caller]
        fn untested(&mut self) {
            let before = self.state.clone();
            let err = self.advance().unwrap_err();
            assert!(err.is_untested(), "{err}");
            assert_eq!(self.state, before);
            assert!(self.fake.running.is_empty());
        }
    }

    #[test]
    fn an_outage_of_the_head_ends_the_train_without_a_verdict() {
        let mut r = run(3, 1, 3);
        r.train = Train::limited(3);
        for down in 0..3 {
            r.fake.outage = true;
            r.fake.results.push_back((3 * down + 1, false));
            r.untested();
            assert!(!r.train.is_done(), "an outage uses up no step");
        }
        // CI is back: the same batches again.
        assert_eq!(r.fake.started[6..], ["m+1", "m+1+2", "m+1+2+3"]);
        for (ticket, commit) in [(10, "m+1"), (11, "m+1+2"), (12, "m+1+2+3")] {
            r.ends(ticket, true);
            r.lands(commit);
        }
        assert!(r.train.is_done());
    }

    #[test]
    fn start_no_more_finishes_what_was_started() {
        let mut r = run(4, 1, 2);
        r.ends(1, true);
        assert_eq!(r.fake.started, ["m+1", "m+1+2"]);
        r.train.start_no_more();
        assert!(!r.train.is_done());
        r.lands("m+1");
        // The second could not test: the caller hears of it, then it is over.
        r.fake.outage = true;
        r.fake.results.push_back((2, false));
        r.untested();
        r.train.start_no_more();
        assert!(r.train.is_done());
        assert_eq!(r.fake.started.len(), 2);
        assert_eq!(r.queued(), [2, 3, 4]);

        // The same if it was a later slot: not done before that is said.
        let mut r = run(3, 1, 2);
        r.fake.outage = true;
        r.ends(2, false);
        r.train.start_no_more();
        r.ends(1, true);
        r.lands("m+1");
        assert!(!r.train.is_done());
        r.untested();
        r.train.start_no_more();
        assert!(r.train.is_done());
    }

    #[test]
    fn an_outage_of_a_later_slot_lets_the_ones_ahead_land_first() {
        let mut r = run(3, 1, 3);
        r.train = Train::limited(3);
        r.fake.outage = true;
        r.ends(2, false);
        assert_eq!(r.fake.cancelled, [3], "the slot behind it");
        // Nothing new starts meanwhile.
        r.ends(1, true);
        assert_eq!(r.fake.started.len(), 3);
        r.lands("m+1");
        r.untested();
        assert_eq!(r.queued(), [2, 3]);
        r.ends(4, true);
        assert_eq!(r.fake.started[3..], ["m+1+2", "m+1+2+3"]);
        r.lands("m+1+2");
        r.ends(5, true);
        r.lands("m+1+2+3");
        assert!(r.train.is_done());
    }

    #[test]
    fn an_outage_behind_a_failing_head_ejects_only_the_head() {
        let mut r = run(2, 1, 2);
        r.fake.outage = true;
        r.ends(2, false);
        r.ends(1, false);
        r.ejects(1);
        r.untested();
        r.ends(3, true);
        r.lands("m+2");
    }

    #[test]
    fn an_outage_on_a_retry_is_no_flaky_run_and_uses_up_no_retry() {
        let mut r = run(1, 1, 2);
        r.options.retries = 1;
        r.ends(1, false);
        r.fake.outage = true;
        r.fake.results.push_back((2, false));
        r.untested();
        // CI is back. The failure before doesn't count: this is a first run.
        r.ends(3, true);
        match r.step() {
            Progress::Done(outcome) => {
                assert!(matches!(outcome.step, Step::Landed { .. }), "{outcome:?}");
                assert_eq!(outcome.flaky, None);
            }
            other => panic!("{other:?}"),
        }

        // And the one retry is still there.
        let mut r = run(1, 1, 2);
        r.options.retries = 1;
        r.ends(1, false);
        r.fake.outage = true;
        r.fake.results.push_back((2, false));
        r.untested();
        r.ends(3, false);
        r.ends(4, true);
        r.lands("m+1");
        assert_eq!(r.fake.started, ["m+1"; 4]);
    }

    #[test]
    fn an_outage_on_the_test_of_main_ejects_nobody() {
        let mut r = run(2, 1, 2);
        r.fake.main_outage = true;
        r.ends(1, false);
        r.untested();
        r.fake.main_outage = false;
        r.ends(3, false);
        r.ejects(1);
    }

    #[test]
    fn an_outage_in_the_quick_check_of_a_later_slot_keeps_the_head() {
        let mut r = run(2, 1, 2);
        r.fake.quick = true;
        r.fake.quick_outage = Some(1);
        r.ends(1, true);
        assert_eq!(r.fake.started, ["m+1"]);
        r.lands("m+1");
        r.untested();
        r.fake.quick_outage = None;
        r.ends(2, true);
        r.lands("m+1+2");
    }

    #[test]
    fn the_outage_of_a_cancelled_run_is_ignored() {
        let mut r = run(3, 1, 3);
        r.ends(2, false);
        assert_eq!(r.fake.cancelled, [3]);
        r.fake.outage = true;
        r.ends(3, false);
        r.ends(1, true);
        r.lands("m+1");
    }

    #[test]
    fn an_error_cancels_every_run_and_keeps_the_state() {
        let mut r = run(3, 1, 3);
        let before = r.state.clone();
        assert!(r.advance().is_err(), "no run ended");
        assert!(r.fake.running.is_empty());
        assert_eq!(r.fake.cancelled, [1, 2, 3]);
        assert_eq!(r.state, before);
    }

    #[test]
    fn a_serial_backend_gets_the_steps_of_step_reported() {
        let prepare = |r: &mut Run| {
            r.fake.limit = 1;
            r.fake.bad.extend([2, 5]);
            r.options.retries = 1;
        };
        let mut train = run(7, 3, 4);
        prepare(&mut train);
        let mut steps = Vec::new();
        loop {
            match train.advance().unwrap() {
                Turn::Waiting => {}
                Turn::Progress(Progress::Done(o), _) if o.step == Step::Idle => break,
                Turn::Progress(progress, _) => steps.push(progress),
            }
        }
        let mut serial = run(7, 3, 4);
        prepare(&mut serial);
        let mut want = Vec::new();
        loop {
            let (progress, _) = step_reported(
                &mut serial.state,
                &mut serial.fake,
                3,
                &serial.options,
                &mut serial.watch,
            )
            .unwrap();
            if progress == Progress::Done(Step::Idle.into()) {
                break;
            }
            want.push(progress);
        }
        assert_eq!(steps, want);
        assert_eq!(train.state, serial.state);
        assert_eq!(train.fake.serial_runs, serial.fake.serial_runs);
        assert!(train.fake.started.is_empty());
        assert!(train
            .state
            .log
            .iter()
            .any(|e| matches!(e, Event::Ejected { pr: 2, .. })));
    }

    /// Paused: only the head's test may end, and a pass is forgotten.
    #[test]
    fn a_pause_lets_only_the_head_finish() {
        // Another run ended when the pause is seen.
        let mut r = run(4, 1, 3);
        r.ends(2, true);
        assert!(r.train.finish_head(&mut r.fake));
        assert_eq!(r.fake.cancelled, [3], "the second has ended");
        r.sizes = Sizes { batch: 1, train: 1 };
        r.ends(1, true);
        assert!(!r.train.finish_head(&mut r.fake));
        assert_eq!(r.fake.started.len(), 3, "nothing new");
        assert!(r.fake.landed.is_empty() && r.fake.running.is_empty());
        assert_eq!(r.queued(), [1, 2, 3, 4]);
        // Resumed: all are tested again.
        r.ends(4, true);
        r.lands("m+1");

        // A failure of the head counts.
        let mut r = run(2, 1, 2);
        r.ends(1, false);
        assert!(r.train.finish_head(&mut r.fake));
        r.ejects(1);
        assert!(!r.train.finish_head(&mut r.fake));
        assert_eq!(r.queued(), [2]);
    }

    /// In a draining queue, a train goes past the PRs that joined later.
    #[test]
    fn prs_left_out_keep_their_places_and_block_nobody() {
        let mut r = run(4, 1, 3);
        r.state.entries[2].touches = r.state.entries[1].touches.clone();
        let out = vec![(2, "h2".to_string()), (4, "old".to_string())];
        for landing in ["m+1", "m+1+3", "m+1+3+4"] {
            r.watch.leave_out(out.clone());
            r.ends(r.fake.landed.len() as u64 + 1, true);
            r.watch.leave_out(out.clone());
            r.lands(landing);
        }
        r.watch.leave_out(out);
        assert_eq!(r.step(), Progress::Done(Step::Idle.into()));
        assert_eq!(r.queued(), [2]);
    }
}
