//! Seeded simulation of the train: the PR streams of [`super::sim`], tested by
//! a fake that ends the runs in a random order and reports cancelled runs as
//! passed. Around it, main is pushed to, PRs are dequeued and tests flake.
//! After every call, what landed and what was ejected is checked against what
//! the fake knows about the PRs.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::engine::{
    step_reported, Backend, Blamed, Build, Ended, Entry, Event, MainWatch, Options, Progress,
    State, Step, Ticket, Verdict,
};
use super::error::{bail, Error, Result};
use super::sim::{quick_world, stream, Culprits, Fake, Rng, World};
use super::size::Sizes;
use super::state::{from_json, to_json};
use super::train::{Train, Turn};
use crate::failure::{Report, Stage};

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
    /// Percent chance that a test, of any kind, can't run.
    down: u64,
    /// Apart from the others, so that they don't depend on `down`.
    down_rng: Rng,
    /// Tests that could not run.
    outages: usize,
    /// The commits of main that were tested; main is never broken.
    tested_mains: BTreeSet<String>,
}

impl Parallel {
    /// Fails if CI is down.
    fn reach_ci(&mut self) -> Result<()> {
        if self.down > 0 && self.down_rng.chance(self.down) {
            self.outages += 1;
            return Err(Error::untested("CI is down", &[]));
        }
        Ok(())
    }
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
        self.reach_ci()?;
        // At most once per candidate, so one retry always gets past it.
        if self.ran.insert(candidate.to_string()) && self.rng.chance(self.flaky) {
            self.inner.tests_run += 1;
            return Ok(Verdict::Fail("flaked".into()));
        }
        self.inner.test(tip, candidate, batch)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.reach_ci()?;
        self.tested_mains.insert(tip.to_string());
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
        self.reach_ci()?;
        self.inner.quick_test(tip, candidate, batch, timeout)
    }

    fn quick_test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.reach_ci()?;
        self.inner.quick_test_main(tip, timeout)
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        self.inner.blame(tip, candidate, batch, timeout)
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

    fn next_result(&mut self) -> Result<Ended> {
        if self.rng.chance(self.pushes) {
            let heads = self.inner.main_heads().clone();
            self.inner.main = self.inner.new_commit(heads);
            self.inner.main_moves += 1;
        }
        // A cancelled run says it passed, whether or not its candidate would.
        if !self.cancelled.is_empty() && self.rng.chance(30) {
            let at = self.rng.below(self.cancelled.len() as u64) as usize;
            self.late += 1;
            let ticket = Ticket(self.cancelled.swap_remove(at));
            return Ok((ticket, Ok((Verdict::Pass, None))));
        }
        let at = self.rng.below(self.running.len() as u64) as usize;
        let Some(&ticket) = self.running.keys().nth(at) else {
            bail!("waiting with no run under way");
        };
        let Some((base, candidate, _)) = self.running.remove(&ticket) else {
            bail!("run {ticket} is gone");
        };
        let tested = self.test(&base, &candidate, &[]);
        Ok((Ticket(ticket), tested.map(|verdict| (verdict, None))))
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
    /// The PRs that were sent back with nothing wrong with them alone.
    blamed: BTreeSet<u64>,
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
    simulate_down(seed, driver, 0)
}

/// [`simulate`], where this percentage of the tests can't run.
fn simulate_down(seed: u64, driver: Driver, down: u64) -> Ran {
    simulate_blaming(seed, driver, down, None, 0)
}

/// [`simulate_down`] with these answers about who broke a batch. After this
/// percentage of the calls, the process dies and another one goes on.
fn simulate_blaming(
    seed: u64,
    driver: Driver,
    down: u64,
    culprits: Option<Culprits>,
    crashes: u64,
) -> Ran {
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
        down,
        down_rng: Rng(seed.wrapping_mul(0xC2B2_AE3D_27D4_EB4F) | 1),
        outages: 0,
        tested_mains: BTreeSet::new(),
    };
    fake.inner.culprits = culprits;
    // Apart from the others, so that they don't depend on `crashes`.
    let mut crash = Rng(seed.wrapping_mul(0xE703_7ED1_A0B4_28DB) | 1);

    let mut state = State::default();
    let mut train = Train::new();
    let mut watch = MainWatch::default();
    let mut pending = prs.clone().into_iter();
    let mut dequeued = BTreeSet::new();
    let mut steps = Vec::new();
    let mut blamed = BTreeSet::new();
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
        if crashes > 0 && crash.chance(crashes) {
            train.cancel(&mut fake);
            (train, watch) = (Train::new(), MainWatch::default());
            state = from_json(&to_json(&state).to_string()).unwrap();
            changes = true;
        }
        let before = state.clone();
        let sends_back = watch.sends_back();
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
            Err(err) if err.is_untested() && down > 0 => {
                assert_eq!(state, before, "seed {seed}: an outage changed the queue");
                assert!(fake.running.is_empty(), "seed {seed}: a run was left");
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
                    blamed,
                };
            }
            Step::Ejected { pr, head, .. } if sends_back => {
                let main = &fake.inner.main;
                assert!(fake.tested_mains.contains(main), "seed {seed}: #{pr}");
                if !at_fault(&fake.inner, head) {
                    blamed.insert(*pr);
                }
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

/// Main is good, and every PR left the queue once, the right way.
fn check(seed: u64, ran: &Ran) {
    let Ran {
        fake,
        state,
        prs,
        dequeued,
        blamed,
        ..
    } = ran;
    let fake = &fake.inner;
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
    for e in prs {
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
        let clean = clean && !blamed.contains(&e.pr);
        assert!(!clean || on_main, "seed {seed}: clean #{} ejected", e.pr);
    }
}

#[test]
fn train_never_lands_an_untested_commit() {
    let (mut peak, mut late) = (0, 0);
    for seed in 1..=400 {
        let ran = simulate(seed, Driver::Train);
        peak = peak.max(ran.fake.peak);
        late += ran.fake.late;
        check(seed, &ran);
    }
    // The seeds do reach long trains and late results.
    assert_eq!(peak, LIMIT);
    assert!(late > 100, "{late}");
}

/// `simulate` also checks that whoever is ejected is at fault, and that an
/// outage changes nothing.
#[test]
fn an_outage_never_ejects_a_good_pr() {
    for driver in [Driver::Serial, Driver::TrainOfOne, Driver::Train] {
        let mut outages = 0;
        for seed in 1..=400 {
            let ran = simulate_down(seed, driver, 5 + seed % 40);
            outages += ran.fake.outages;
            check(seed, &ran);
        }
        assert!(outages > 1000, "{outages}");
    }
}

#[test]
fn train_of_one_matches_step_reported() {
    train_of_one_matches(simulate);
}

fn train_of_one_matches(simulate: impl Fn(u64, Driver) -> Ran) {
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

/// FNV-1a of `text`, which no toolchain changes.
fn fnv(hash: u64, text: &str) -> u64 {
    text.bytes().fold(hash, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The steps, the queue and the runs of all seeds, as one number for each
/// driver.
fn all_steps(run: impl Fn(u64, Driver) -> Ran) -> [u64; 3] {
    [Driver::Serial, Driver::TrainOfOne, Driver::Train].map(|driver| {
        (1..=400).fold(0xcbf2_9ce4_8422_2325, |hash, seed| {
            let ran = run(seed, driver);
            let fake = &ran.fake.inner;
            let runs = (fake.tests_run, fake.main_tests, fake.commits.len());
            // Without the version, which the numbers are older than.
            let version = Some(crate::queue::VERSION.to_string());
            let version = format!(", yonk_version: {version:?}");
            let state = format!("{:?}", ran.state).replace(&version, "");
            fnv(hash, &format!("{:?} {state} {runs:?}", ran.steps))
        })
    })
}

#[test]
fn without_an_answer_every_step_is_as_before() {
    // From the commit before `Backend::blame`.
    let before = [
        3761721882561574347,
        3761721882561574347,
        5907886716771748000,
    ];
    assert_eq!(all_steps(simulate), before);
    // Nor does an answer that can't be right cost a run, not even of main.
    let nobody = |_: &World, _: &BTreeSet<String>, _: &[&Entry]| Ok(Vec::new());
    let everybody = |_: &World, _: &BTreeSet<String>, batch: &[&Entry]| {
        Ok(batch.iter().map(|e| blame(e)).collect())
    };
    for culprits in [nobody, everybody] as [fn(&World, &BTreeSet<String>, &[&Entry]) -> _; 2] {
        let run = |seed, driver| simulate_blaming(seed, driver, 0, Some(Box::new(culprits)), 0);
        assert_eq!(all_steps(run), before);
    }
}

fn blame(e: &Entry) -> Blamed {
    Blamed {
        pr: e.pr,
        reason: "blamed".into(),
        report: Report::new(Stage::Tests),
    }
}

/// Whoever makes the batch fail, given main and the PRs ahead that don't.
fn rightly() -> Culprits {
    Box::new(|world, main, batch| {
        let mut good = main.clone();
        let mut culprits = Vec::new();
        for e in batch {
            good.insert(e.head.clone());
            if !world.passes(&good) {
                good.remove(&e.head);
                culprits.push(blame(e));
            }
        }
        Ok(culprits)
    })
}

/// A PR that is fine, if there is one.
fn wrongly() -> Culprits {
    let mut rightly = rightly();
    Box::new(move |world, main, batch| {
        let guilty = rightly(world, main, batch)?;
        let good = |e: &&&Entry| guilty.iter().all(|b| b.pr != e.pr);
        Ok(batch
            .iter()
            .find(good)
            .map(|e| blame(e))
            .into_iter()
            .collect())
    })
}

fn at_random(seed: u64) -> Culprits {
    let mut rng = Rng(seed.wrapping_mul(0x9FB2_1C65_1E98_DF25) | 1);
    Box::new(move |_, _, batch| {
        if rng.chance(10) {
            bail!("no idea");
        }
        let mut blamed: Vec<Blamed> = Vec::new();
        for e in batch {
            if rng.chance(40) {
                blamed.push(blame(e));
            }
        }
        if rng.chance(10) {
            blamed.push(blame(&Entry {
                pr: 1000,
                head: String::new(),
                touches: Vec::new(),
            }));
        }
        Ok(blamed)
    })
}

/// Whoever answers, main stays good and only the blamed are sent back; `check`
/// and the asserts of `simulate_blaming` say so. Crashes and outages included.
#[test]
fn whoever_is_blamed_main_stays_good_and_nobody_is_lost() {
    type Answers = fn(u64) -> Culprits;
    let answers: [(&str, Answers, bool); 3] = [
        ("rightly", |_| rightly(), false),
        ("wrongly", |_| wrongly(), true),
        ("at random", at_random, true),
    ];
    for (name, answers, harms) in answers {
        for driver in [Driver::Serial, Driver::TrainOfOne, Driver::Train] {
            for (down, crashes) in [(0, 0), (20, 0), (0, 20)] {
                let (mut asked, mut blamed) = (0, 0);
                for seed in 1..=300 {
                    let culprits = Some(answers(seed));
                    let mut ran = simulate_blaming(seed, driver, down, culprits, crashes);
                    asked += ran.fake.inner.asked.len();
                    blamed += ran.blamed.len();
                    if !harms {
                        // One of a pair that clashes, at most: `check` then
                        // wants every PR without a defect on main.
                        ran.blamed.clear();
                    }
                    check(seed, &ran);
                }
                assert!(asked > 200, "{name}: {asked}");
                assert_eq!(blamed > 50, harms, "{name}: {blamed}");
            }
        }
    }
}

#[test]
fn a_train_of_one_blames_as_the_serial_queue() {
    for answers in [|_| rightly(), |_| wrongly(), at_random] as [fn(u64) -> Culprits; 3] {
        train_of_one_matches(|seed, driver| {
            simulate_blaming(seed, driver, 0, Some(answers(seed)), 0)
        });
    }
}

#[test]
fn a_right_answer_saves_test_runs() {
    let runs = |culprits: fn() -> Option<Culprits>| -> usize {
        let ran = (1..=400).map(|seed| simulate_blaming(seed, Driver::Serial, 0, culprits(), 0));
        ran.map(|r| r.fake.inner.tests_run).sum()
    };
    let (halves, blamed) = (runs(|| None), runs(|| Some(rightly())));
    assert!(blamed * 10 < halves * 9, "{blamed} of {halves}");
}
