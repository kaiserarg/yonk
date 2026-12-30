//! Seeded simulation of the train: the PR streams of [`super::sim`], tested by
//! a fake that ends the runs in a random order and reports cancelled runs as
//! passed. Around it, main is pushed to, PRs are dequeued and tests flake.
//! After every call, what landed and what was ejected is checked against what
//! the fake knows about the PRs.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::engine::{
    step_reported, Backend, Build, Entry, Event, MainWatch, Options, Progress, State, Step, Ticket,
    Verdict,
};
use super::error::{bail, Result};
use super::sim::{quick_world, stream, Fake, Rng, World};
use super::size::Sizes;
use super::train::{Train, Turn};
use crate::failure::Report;

/// The most runs the parallel fake allows.
const LIMIT: usize = 5;

/// [`Fake`], with runs that can be under way at once.
struct Parallel {
    inner: Fake,
    /// 1 for a serial backend.
    limit: usize,
    /// Apart from the generator of the PR stream, so it stays the same.
    rng: Rng,
    /// Percent chance that the first run of a candidate fails for no reason.
    flaky: u64,
    /// Percent chance that someone pushes to main while runs are under way.
    pushes: u64,
    /// PRs that a batch ends before, unless they are its first.
    cut: BTreeSet<u64>,
    /// Candidates that had a run.
    ran: BTreeSet<String>,
    /// Ticket -> (base, candidate, batch).
    running: BTreeMap<u64, (String, String, Vec<Entry>)>,
    cancelled: Vec<u64>,
    tickets: u64,
    peak: usize,
    /// Results of cancelled runs that were reported.
    late: usize,
}

impl Backend for Parallel {
    fn tip(&mut self) -> Result<String> {
        self.inner.tip()
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        self.inner.build(tip, batch)
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        let cut = batch.iter().skip(1).position(|e| self.cut.contains(&e.pr));
        let built = cut.map_or(batch.len(), |at| at + 1);
        Ok((self.inner.build(tip, &batch[..built])?, built))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        // At most once per candidate, so one retry always gets past it.
        if self.ran.insert(candidate.to_string()) && self.rng.chance(self.flaky) {
            self.inner.tests_run += 1;
            return Ok(Verdict::Fail("flaked".into()));
        }
        self.inner.test(tip, candidate, batch)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.test_main(tip, timeout)
    }

    fn quick_enabled(&self) -> bool {
        self.inner.quick_enabled()
    }

    fn quick_test(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner.quick_test(tip, candidate, batch, timeout)
    }

    fn quick_test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.quick_test_main(tip, timeout)
    }

    fn parallel_limit(&self) -> usize {
        self.limit
    }

    fn start_test(
        &mut self,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        _: Option<Duration>,
    ) -> Result<Ticket> {
        if self.inner.built.get(candidate).map(String::as_str) != Some(base) {
            bail!("{candidate} was not built on {base}");
        }
        let running = self.running.values().flat_map(|(.., other)| other);
        for other in running {
            if batch.iter().any(|e| e.overlaps(other)) {
                bail!("overlapping batches under test, with #{}", other.pr);
            }
        }
        self.tickets += 1;
        let batch = batch.iter().map(|&e| e.clone()).collect();
        let run = (base.to_string(), candidate.to_string(), batch);
        self.running.insert(self.tickets, run);
        self.peak = self.peak.max(self.running.len());
        if self.running.len() > self.limit {
            bail!("{} runs at once", self.running.len());
        }
        Ok(Ticket(self.tickets))
    }

    fn next_result(&mut self) -> Result<(Ticket, Verdict, Option<Report>)> {
        if self.rng.chance(self.pushes) {
            let heads = self.inner.main_heads().clone();
            self.inner.main = self.inner.new_commit(heads);
            self.inner.main_moves += 1;
        }
        // A cancelled run says it passed, whether or not its candidate would.
        if !self.cancelled.is_empty() && self.rng.chance(30) {
            let at = self.rng.below(self.cancelled.len() as u64) as usize;
            self.late += 1;
            return Ok((Ticket(self.cancelled.swap_remove(at)), Verdict::Pass, None));
        }
        let at = self.rng.below(self.running.len() as u64) as usize;
        let Some(&ticket) = self.running.keys().nth(at) else {
            bail!("waiting with no run under way");
        };
        let Some((base, candidate, _)) = self.running.remove(&ticket) else {
            bail!("run {ticket} is gone");
        };
        let verdict = self.test(&base, &candidate, &[])?;
        Ok((Ticket(ticket), verdict, None))
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<()> {
        if self.running.remove(&ticket.0).is_none() {
            bail!("run {} is not under way", ticket.0);
        }
        self.cancelled.push(ticket.0);
        Ok(())
    }

    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        // Only the head lands, on the main its base is: any other landing
        // would be refused by the real compare-and-swap, or worse.
        if self.inner.main != tip {
            bail!(
                "{candidate} lands on {tip}, but main is {}",
                self.inner.main
            );
        }
        self.inner.land(tip, candidate)
    }
}

/// What runs the queue.
#[derive(Clone, Copy, PartialEq)]
enum Driver {
    /// [`step_reported`].
    Serial,
    /// A [`Train`] on a serial backend.
    TrainOfOne,
    /// A [`Train`] on a backend that runs up to [`LIMIT`] tests at once.
    Train,
}

struct Ran {
    fake: Parallel,
    state: State,
    prs: Vec<Entry>,
    dequeued: BTreeSet<u64>,
    steps: Vec<Progress>,
}

/// Why the PR at `head` may be ejected while main is as it is now: something
/// must be wrong with main and that PR alone.
fn at_fault(fake: &Fake, head: &str) -> bool {
    let mut heads = fake.main_heads().clone();
    heads.insert(head.to_string());
    let refuses = |w: &World| !w.passes(&heads) || w.conflicts(&heads);
    refuses(&fake.world) || fake.quick.as_ref().is_some_and(refuses)
}

fn simulate(seed: u64, driver: Driver) -> Ran {
    let (mut arrivals, mut inner, prs, max_batch) = stream(seed, None);
    let mut rng = Rng(seed.wrapping_mul(0xA24B_AED4_963E_E407) | 1);
    if rng.chance(50) {
        inner.quick = Some(quick_world(seed, &prs));
    }
    let options = Options {
        retries: rng.below(3) as u32,
        ..Options::default()
    };
    let sizes = Sizes {
        batch: max_batch,
        train: 1 + rng.below(LIMIT as u64) as usize,
    };
    let cut = prs
        .iter()
        .map(|e| e.pr)
        .filter(|_| rng.chance(10))
        .collect();
    let flaky = match options.retries {
        0 => 0,
        _ => rng.below(25),
    };
    let pushes = rng.below(8);
    let dequeues = rng.below(4);
    let mut fake = Parallel {
        inner,
        limit: match driver {
            Driver::Train => LIMIT,
            Driver::Serial | Driver::TrainOfOne => 1,
        },
        // Drawn apart from the choices above, which the driver doesn't change.
        rng: Rng(seed.wrapping_mul(0x8CB9_2BA7_2F3D_8DD7) | 1),
        flaky,
        pushes,
        cut,
        ran: BTreeSet::new(),
        running: BTreeMap::new(),
        cancelled: Vec::new(),
        tickets: 0,
        peak: 0,
        late: 0,
    };

    let mut state = State::default();
    let mut train = Train::new();
    let mut watch = MainWatch::default();
    let mut pending = prs.clone().into_iter();
    let mut dequeued = BTreeSet::new();
    let mut steps = Vec::new();
    let mut urgent = Rng(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
    let mut changes = true;
    for _ in 0..20_000 {
        // The queue changes between calls. A train of one only sees changes
        // between steps, as the serial queue does.
        if changes {
            for _ in 0..arrivals.below(3) {
                if let Some(e) = pending.next() {
                    match urgent.chance(15) {
                        true => state.enqueue_front(e),
                        false => state.enqueue(e),
                    }
                }
            }
            if rng.chance(dequeues) && !state.entries.is_empty() {
                let at = rng.below(state.entries.len() as u64) as usize;
                let pr = state.entries[at].pr;
                state.remove(pr);
                dequeued.insert(pr);
            }
        }
        let turn = match driver {
            Driver::Serial => step_reported(&mut state, &mut fake, max_batch, &options, &mut watch)
                .map(|(progress, report)| Turn::Progress(progress, report)),
            Driver::TrainOfOne | Driver::Train => {
                train.advance(&mut state, &mut fake, sizes, &options, &mut watch)
            }
        };
        let progress = match turn {
            Ok(Turn::Progress(progress, _)) => progress,
            Ok(Turn::Waiting) => {
                changes = driver == Driver::Train;
                continue;
            }
            Err(err) => panic!("seed {seed}: {err:#}"),
        };
        changes = true;
        let Progress::Done(outcome) = &progress else {
            panic!("seed {seed}: main is never broken: {progress:?}");
        };
        match &outcome.step {
            Step::Idle if pending.len() == 0 && state.entries.is_empty() => {
                train.cancel(&mut fake);
                assert!(fake.running.is_empty(), "seed {seed}: a run was left");
                return Ran {
                    fake,
                    state,
                    prs,
                    dequeued,
                    steps,
                };
            }
            Step::Ejected { pr, head, reason } => assert!(
                at_fault(&fake.inner, head),
                "seed {seed}: #{pr} ejected for nothing of its own: {reason}"
            ),
            _ => {}
        }
        steps.push(progress);
    }
    panic!("seed {seed}: the queue never drained: {:?}", state.entries);
}

#[test]
fn train_never_lands_an_untested_commit() {
    let (mut peak, mut late) = (0, 0);
    for seed in 1..=400 {
        let Ran {
            fake,
            state,
            prs,
            dequeued,
            ..
        } = simulate(seed, Driver::Train);
        peak = peak.max(fake.peak);
        late += fake.late;
        let fake = fake.inner;
        let main = fake.main_heads();
        assert!(fake.world.passes(main), "seed {seed}: main is red");
        assert!(!fake.world.conflicts(main), "seed {seed}");
        let quick = fake.quick.as_ref();
        assert!(quick.is_none_or(|q| q.passes(main)), "seed {seed}");
        let (mut landed, mut ejected) = (BTreeSet::new(), BTreeSet::new());
        for event in &state.log {
            match event {
                Event::Landed { prs, .. } => {
                    for pr in prs {
                        assert!(landed.insert(*pr), "seed {seed}: #{pr} landed twice");
                    }
                }
                Event::Ejected { pr, .. } => {
                    assert!(ejected.insert(*pr), "seed {seed}: #{pr} ejected twice");
                }
            }
        }
        assert!(landed.is_disjoint(&ejected), "seed {seed}");
        assert!(state.log.len() < super::engine::LOG_LIMIT, "seed {seed}");
        for e in &prs {
            let on_main = main.contains(&e.head);
            assert_eq!(on_main, landed.contains(&e.pr), "seed {seed}: #{}", e.pr);
            // A dequeued PR may have landed first, or from the head.
            if dequeued.contains(&e.pr) {
                continue;
            }
            assert!(
                on_main || ejected.contains(&e.pr),
                "seed {seed}: #{} was lost",
                e.pr
            );
            let clean = [Some(&fake.world), quick].into_iter().flatten().all(|w| {
                let paired = |pairs: &[(String, String)]| {
                    pairs.iter().any(|(a, b)| *a == e.head || *b == e.head)
                };
                !w.bad.contains(&e.head) && !paired(&w.clash) && !paired(&w.conflict)
            });
            assert!(!clean || on_main, "seed {seed}: clean #{} ejected", e.pr);
        }
    }
    // The seeds do reach long trains and late results.
    assert_eq!(peak, LIMIT);
    assert!(late > 100, "{late}");
}

#[test]
fn train_of_one_matches_step_reported() {
    for seed in 1..=400 {
        let serial = simulate(seed, Driver::Serial);
        let train = simulate(seed, Driver::TrainOfOne);
        assert_eq!(train.steps, serial.steps, "seed {seed}");
        assert_eq!(train.state, serial.state, "seed {seed}");
        assert_eq!(train.dequeued, serial.dequeued, "seed {seed}");
        let count = |r: &Ran| {
            let fake = &r.fake.inner;
            (
                fake.tests_run,
                fake.main_tests,
                fake.quick_runs.clone(),
                fake.commits.len(),
                fake.landings,
            )
        };
        assert_eq!(count(&train), count(&serial), "seed {seed}");
        assert_eq!(train.fake.tickets, 0, "seed {seed}");
    }
}
