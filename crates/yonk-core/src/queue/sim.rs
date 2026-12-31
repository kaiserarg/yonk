//! Simulation tests: the queue engine against a fake PR stream and a fake
//! Git/CI. The fake records every candidate it built and tested and checks,
//! on every landing, that the exact commit landing was built on the current
//! main and passed its tests; that no batch holds two overlapping PRs; and,
//! at the end, that no broken PR or broken combination is on main and every
//! clean PR landed.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::Duration;

use super::engine::{
    apply, batch, step, step_holding, step_reported, step_with, Backend, Blamed, BrokenMain, Build,
    Entry, Event, Flaky, MainWatch, Options, Outcome, Progress, State, Step, Touch, Verdict,
    QUICK_FAILED,
};
use super::error::{bail, Result};
use crate::failure::{Report, Stage};

/// Deterministic xorshift, so failures replay from the seed.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub(super) fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    pub(super) fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// What the fake CI knows about the PRs.
#[derive(Default)]
pub(super) struct World {
    /// PRs whose tests fail on their own, by head.
    pub(super) bad: BTreeSet<String>,
    /// Heads that pass alone but fail together (a semantic conflict).
    pub(super) clash: Vec<(String, String)>,
    /// Heads whose merge conflicts textually when both are in.
    pub(super) conflict: Vec<(String, String)>,
    /// Main fails its own tests until this head is in it.
    pub(super) repair: Option<String>,
}

impl World {
    pub(super) fn passes(&self, heads: &BTreeSet<String>) -> bool {
        self.repair.as_ref().is_none_or(|r| heads.contains(r))
            && heads.iter().all(|h| !self.bad.contains(h))
            && !self
                .clash
                .iter()
                .any(|(a, b)| heads.contains(a) && heads.contains(b))
    }
    pub(super) fn conflicts(&self, heads: &BTreeSet<String>) -> bool {
        self.conflict
            .iter()
            .any(|(a, b)| heads.contains(a) && heads.contains(b))
    }
}

/// Names who broke the last of these commits, built from the batch on the first.
pub(super) type Culprits =
    Box<dyn FnMut(&World, &BTreeSet<String>, &[&Entry]) -> Result<Vec<Blamed>>>;

/// A fake Git + CI. A commit is the set of PR heads it contains.
pub(super) struct Fake {
    pub(super) world: World,
    /// What the quick check knows; `None` for a backend without one.
    pub(super) quick: Option<World>,
    pub(super) commits: HashMap<String, BTreeSet<String>>,
    pub(super) main: String,
    /// Candidate -> (the tip it was built on, the batch's touches).
    pub(super) built: HashMap<String, String>,
    /// (tip, candidate) pairs whose tests passed.
    passed: BTreeSet<(String, String)>,
    /// Percent chance that someone pushes to main between test and land.
    interference: u64,
    rng: Rng,
    pub(super) landings: usize,
    pub(super) main_moves: usize,
    pub(super) tests_run: usize,
    pub(super) main_tests: usize,
    /// The PRs of each quick check; empty for main itself.
    pub(super) quick_runs: Vec<Vec<u64>>,
    /// `None` for a backend that can't tell who broke a batch.
    pub(super) culprits: Option<Culprits>,
    /// The batches it was asked about.
    pub(super) asked: Vec<Vec<u64>>,
}

impl Fake {
    pub(super) fn new(world: World, seed: u64, interference: u64) -> Fake {
        let mut commits = HashMap::new();
        commits.insert("c0".to_string(), BTreeSet::new());
        Fake {
            world,
            quick: None,
            commits,
            main: "c0".into(),
            built: HashMap::new(),
            passed: BTreeSet::new(),
            interference,
            rng: Rng(seed | 1),
            landings: 0,
            main_moves: 0,
            tests_run: 0,
            main_tests: 0,
            quick_runs: Vec::new(),
            culprits: None,
            asked: Vec::new(),
        }
    }

    fn quick_verdict(&mut self, commit: &str, batch: &[&Entry]) -> Verdict {
        self.quick_runs.push(batch.iter().map(|e| e.pr).collect());
        let quick = self.quick.as_ref().expect("no quick check is enabled");
        match quick.passes(&self.commits[commit]) {
            true => Verdict::Pass,
            false => Verdict::Fail(QUICK_FAILED.into()),
        }
    }

    pub(super) fn new_commit(&mut self, heads: BTreeSet<String>) -> String {
        let id = format!("c{}", self.commits.len());
        self.commits.insert(id.clone(), heads);
        id
    }

    pub(super) fn main_heads(&self) -> &BTreeSet<String> {
        &self.commits[&self.main]
    }
}

impl Backend for Fake {
    fn tip(&mut self) -> Result<String> {
        Ok(self.main.clone())
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        // Overlapping PRs serialize: never two in one batch.
        for (i, a) in batch.iter().enumerate() {
            for b in &batch[i + 1..] {
                if a.overlaps(b) {
                    bail!("batch holds overlapping PRs #{} and #{}", a.pr, b.pr);
                }
            }
        }
        let mut heads = self.commits[tip].clone();
        heads.extend(batch.iter().map(|e| e.head.clone()));
        if self.world.conflicts(&heads) {
            return Ok(Build::Conflict("conflict".into()));
        }
        let c = self.new_commit(heads);
        self.built.insert(c.clone(), tip.to_string());
        Ok(Build::Merged(c))
    }

    fn test(&mut self, tip: &str, candidate: &str, _batch: &[&Entry]) -> Result<Verdict> {
        self.tests_run += 1;
        if self.world.passes(&self.commits[candidate]) {
            self.passed.insert((tip.to_string(), candidate.to_string()));
            Ok(Verdict::Pass)
        } else {
            Ok(Verdict::Fail("tests failed".into()))
        }
    }

    fn test_main(&mut self, tip: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
        self.main_tests += 1;
        Ok(Some(if self.world.passes(&self.commits[tip]) {
            Verdict::Pass
        } else {
            Verdict::Fail("main fails".into())
        }))
    }

    fn quick_enabled(&self) -> bool {
        self.quick.is_some()
    }

    fn quick_test(
        &mut self,
        _: &str,
        candidate: &str,
        batch: &[&Entry],
        _: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        Ok((self.quick_verdict(candidate, batch), None))
    }

    fn quick_test_main(&mut self, tip: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
        Ok(Some(self.quick_verdict(tip, &[])))
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        _: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        // Not `bail!`: an error only means that nobody can tell.
        assert!(batch.len() > 1, "asked about a lone PR");
        assert_eq!(self.built.get(candidate).map(String::as_str), Some(tip));
        let mut heads = self.commits[tip].clone();
        heads.extend(batch.iter().map(|e| e.head.clone()));
        assert_eq!(heads, self.commits[candidate]);
        let Some(culprits) = &mut self.culprits else {
            return Ok(Vec::new());
        };
        self.asked.push(batch.iter().map(|e| e.pr).collect());
        culprits(&self.world, &self.commits[tip], batch)
    }

    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        if self.rng.chance(self.interference) {
            // Someone else pushed a harmless commit to main.
            let heads = self.main_heads().clone();
            self.main = self.new_commit(heads);
            self.main_moves += 1;
        }
        if self.main != tip {
            return Ok(false);
        }
        // The invariant: only a candidate built on this very tip, and tested
        // green as that exact commit, may land.
        if self.built.get(candidate).map(String::as_str) != Some(tip)
            || !self
                .passed
                .contains(&(tip.to_string(), candidate.to_string()))
        {
            bail!("untested combination {candidate} landing on {tip}");
        }
        let quick = self.quick.as_ref();
        if quick.is_some_and(|quick| !quick.passes(&self.commits[candidate])) {
            bail!("{candidate} lands on {tip} but fails the quick check");
        }
        self.main = candidate.to_string();
        self.landings += 1;
        Ok(true)
    }
}

/// The random PRs of `seed`, the fake that knows their defects, and the batch
/// size; the generator goes on to say when the PRs arrive.
pub(super) fn stream(seed: u64, interference: Option<u64>) -> (Rng, Fake, Vec<Entry>, usize) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let n = 5 + rng.below(30);
    let files = ["a.ts", "b.ts", "c.py", "d.go", "e.txt"];
    let names = ["f", "g", "h"];
    let mut prs = Vec::new();
    for pr in 1..=n {
        let mut touches = Vec::new();
        for _ in 0..1 + rng.below(3) {
            let path = files[rng.below(files.len() as u64) as usize];
            touches.push(if rng.chance(20) || path.ends_with(".txt") {
                Touch::file(path)
            } else {
                Touch::entity(path, names[rng.below(names.len() as u64) as usize])
            });
        }
        prs.push(Entry {
            pr,
            head: format!("h{pr}"),
            touches,
        });
    }
    let mut world = World::default();
    for e in &prs {
        if rng.chance(15) {
            world.bad.insert(e.head.clone());
        }
    }
    for _ in 0..rng.below(4) {
        let a = &prs[rng.below(n) as usize];
        let b = &prs[rng.below(n) as usize];
        if a.pr == b.pr {
            continue;
        }
        if a.overlaps(b) && rng.chance(50) {
            world.conflict.push((a.head.clone(), b.head.clone()));
        } else {
            world.clash.push((a.head.clone(), b.head.clone()));
        }
    }
    let random = rng.below(30);
    let interference = interference.unwrap_or(random);
    let fake = Fake::new(world, seed, interference);
    let max_batch = 1 + rng.below(8) as usize;
    (rng, fake, prs, max_batch)
}

/// A random PR stream run to completion, with some PRs queued at the front.
/// Returns the fake for inspection.
fn simulate(seed: u64) -> (Fake, State, Vec<Entry>) {
    simulate_urgent(seed, None, 15, |_| None, step)
}

/// [`simulate`] with this stepper, and this interference instead of a random
/// one.
fn simulate_with(
    seed: u64,
    interference: Option<u64>,
    step: impl FnMut(&mut State, &mut dyn Backend, usize) -> Result<Step>,
) -> (Fake, State, Vec<Entry>) {
    simulate_quick(seed, interference, |_| None, step)
}

/// [`simulate_with`] a quick check that knows `quick` about the PRs.
fn simulate_quick(
    seed: u64,
    interference: Option<u64>,
    quick: impl FnOnce(&[Entry]) -> Option<World>,
    step: impl FnMut(&mut State, &mut dyn Backend, usize) -> Result<Step>,
) -> (Fake, State, Vec<Entry>) {
    simulate_urgent(seed, interference, 0, quick, step)
}

/// [`simulate_quick`] with this percentage of the PRs queued at the front.
fn simulate_urgent(
    seed: u64,
    interference: Option<u64>,
    urgent_percent: u64,
    quick: impl FnOnce(&[Entry]) -> Option<World>,
    mut step: impl FnMut(&mut State, &mut dyn Backend, usize) -> Result<Step>,
) -> (Fake, State, Vec<Entry>) {
    let (mut rng, mut fake, prs, max_batch) = stream(seed, interference);
    fake.quick = quick(&prs);
    let mut state = State::default();

    // PRs arrive a few at a time between steps.
    // Drawn apart, so the other choices don't depend on which PRs are urgent.
    let mut urgent = Rng(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
    let mut pending = prs.clone().into_iter();
    let mut idle_steps = 0;
    for _ in 0..10_000 {
        for _ in 0..rng.below(3) {
            if let Some(e) = pending.next() {
                match urgent.chance(urgent_percent) {
                    true => state.enqueue_front(e),
                    false => state.enqueue(e),
                }
            }
        }
        match step(&mut state, &mut fake, max_batch) {
            Ok(Step::Idle) => {
                idle_steps += 1;
                if pending.len() == 0 && idle_steps > 2 {
                    break;
                }
            }
            Ok(_) => {}
            Err(err) => panic!("seed {seed}: {err:#}"),
        }
    }
    assert!(state.entries.is_empty(), "seed {seed}: queue never drained");
    (fake, state, prs)
}

#[test]
fn no_untested_combination_ever_lands() {
    for seed in 1..=400 {
        let (fake, state, prs) = simulate(seed);
        let main = fake.main_heads().clone();
        // Main is green as a whole.
        assert!(
            fake.world.passes(&main),
            "seed {seed}: main is red: {main:?}"
        );
        assert!(!fake.world.conflicts(&main), "seed {seed}");
        // Every PR left the queue exactly once, landed or ejected.
        let mut landed = BTreeSet::new();
        let mut ejected = BTreeSet::new();
        for ev in &state.log {
            match ev {
                Event::Landed { prs, .. } => {
                    for p in prs {
                        assert!(landed.insert(*p), "seed {seed}: #{p} landed twice");
                    }
                }
                Event::Ejected { pr, .. } => {
                    assert!(ejected.insert(*pr), "seed {seed}: #{pr} ejected twice");
                }
            }
        }
        assert!(landed.is_disjoint(&ejected), "seed {seed}");
        if state.log.len() < super::engine::LOG_LIMIT {
            assert_eq!(landed.len() + ejected.len(), prs.len(), "seed {seed}");
        }
        for e in &prs {
            let on_main = main.contains(&e.head);
            assert_eq!(on_main, landed.contains(&e.pr), "seed {seed}: #{}", e.pr);
            // A broken PR never lands; a PR with no defect always does.
            if fake.world.bad.contains(&e.head) {
                assert!(!on_main, "seed {seed}: bad #{} landed", e.pr);
            }
            let involved = |pairs: &[(String, String)]| {
                pairs.iter().any(|(a, b)| a == &e.head || b == &e.head)
            };
            if !fake.world.bad.contains(&e.head)
                && !involved(&fake.world.clash)
                && !involved(&fake.world.conflict)
            {
                assert!(on_main, "seed {seed}: clean #{} was ejected", e.pr);
            }
        }
    }
}

#[test]
fn overlapping_prs_serialize() {
    // Every PR touches `a.ts` `f`: each batch holds exactly one, in order.
    let mut fake = Fake::new(World::default(), 7, 0);
    let mut state = State::default();
    for pr in 1..=4 {
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![
                Touch::entity("a.ts", "f"),
                Touch::entity("b.ts", format!("x{pr}")),
            ],
        });
    }
    let mut order = Vec::new();
    loop {
        match step(&mut state, &mut fake, 8).unwrap() {
            Step::Landed { prs, .. } => order.push(prs.iter().map(|p| p.0).collect::<Vec<_>>()),
            Step::Idle => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(order, vec![vec![1], vec![2], vec![3], vec![4]]);

    // Non-overlapping PRs share one batch and one test run.
    let mut fake = Fake::new(World::default(), 7, 0);
    let mut state = State::default();
    for pr in 1..=4 {
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![Touch::entity("a.ts", format!("f{pr}"))],
        });
    }
    assert!(matches!(
        step(&mut state, &mut fake, 8).unwrap(),
        Step::Landed { ref prs, .. } if prs.len() == 4
    ));
    assert_eq!(fake.tests_run, 1);
}

#[test]
fn bisection_lands_the_good_halves() {
    let world = World {
        bad: ["h4".to_string()].into(),
        ..World::default()
    };
    let mut fake = Fake::new(world, 3, 0);
    let mut state = State::default();
    for pr in 1..=4 {
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![Touch::file(format!("f{pr}"))],
        });
    }
    let mut seen = Vec::new();
    loop {
        let s = step(&mut state, &mut fake, 8).unwrap();
        if s == Step::Idle {
            break;
        }
        seen.push(match s {
            Step::Landed { prs, .. } => {
                format!("land {:?}", prs.iter().map(|p| p.0).collect::<Vec<_>>())
            }
            Step::Ejected { pr, .. } => format!("eject {pr}"),
            Step::Split { left, right, .. } => format!("split {left:?} {right:?}"),
            other => format!("{other:?}"),
        });
    }
    assert_eq!(
        seen,
        [
            "split [1, 2] [3, 4]",
            "land [1, 2]",
            "split [3] [4]",
            "land [3]",
            "eject 4",
        ]
    );
    assert_eq!(fake.landings, 2);
    assert!(fake.main_heads().iter().all(|h| h != "h4"));
}

#[test]
fn a_pair_that_only_fails_together_lands_one_and_ejects_the_other() {
    let world = World {
        clash: vec![("h1".into(), "h2".into())],
        ..World::default()
    };
    let mut fake = Fake::new(world, 5, 0);
    let mut state = State::default();
    for pr in 1..=2 {
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![Touch::entity("a.ts", format!("f{pr}"))],
        });
    }
    while step(&mut state, &mut fake, 8).unwrap() != Step::Idle {}
    assert_eq!(fake.main_heads(), &BTreeSet::from(["h1".to_string()]));
    assert!(matches!(
        state.log.last(),
        Some(Event::Ejected { pr: 2, .. })
    ));
}

#[test]
fn main_moving_before_land_means_rebuild_and_retest() {
    let mut fake = Fake::new(World::default(), 11, 100);
    let mut state = State::default();
    state.enqueue(Entry {
        pr: 1,
        head: "h1".into(),
        touches: vec![],
    });
    // With 100% interference, nothing ever lands and the PR stays queued.
    for _ in 0..5 {
        assert_eq!(step(&mut state, &mut fake, 8).unwrap(), Step::MainMoved);
    }
    assert_eq!(fake.landings, 0);
    assert_eq!(fake.tests_run, 5);
    assert_eq!(state.entries.len(), 1);
    fake.interference = 0;
    assert!(matches!(
        step(&mut state, &mut fake, 8).unwrap(),
        Step::Landed { .. }
    ));
    assert_eq!(fake.tests_run, 6);
}

#[test]
fn backend_errors_leave_the_state_alone() {
    struct Broken;
    impl Backend for Broken {
        fn tip(&mut self) -> Result<String> {
            Ok("t".into())
        }
        fn build(&mut self, _: &str, _: &[&Entry]) -> Result<Build> {
            Ok(Build::Merged("c".into()))
        }
        fn test(&mut self, _: &str, _: &str, _: &[&Entry]) -> Result<Verdict> {
            bail!("runner crashed")
        }
        fn land(&mut self, _: &str, _: &str) -> Result<bool> {
            panic!("must not land after a test error")
        }
    }
    let mut state = State::default();
    state.enqueue(Entry {
        pr: 1,
        head: "h1".into(),
        touches: vec![],
    });
    let before = state.clone();
    assert!(step(&mut state, &mut Broken, 8).is_err());
    assert_eq!(state, before);
}

#[test]
fn outcome_applied_to_a_reloaded_state_keeps_a_new_head_queued() {
    let mut state = State::default();
    for pr in 1..=3 {
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![],
        });
    }
    let landed = Step::Landed {
        prs: vec![(1, "h1".into()), (2, "h2".into())],
        commit: "c".into(),
        base: "b".into(),
    };
    // Meanwhile PR 2 got a new push and was re-enqueued.
    let mut fresh = state.clone();
    fresh.enqueue(Entry {
        pr: 2,
        head: "h2b".into(),
        touches: vec![],
    });
    apply(&mut fresh, &landed);
    let queued: Vec<(u64, &str)> = fresh
        .entries
        .iter()
        .map(|e| (e.pr, e.head.as_str()))
        .collect();
    assert_eq!(queued, vec![(3, "h3"), (2, "h2b")]);
    // Ejecting an old head leaves the new one alone too.
    apply(
        &mut fresh,
        &Step::Ejected {
            pr: 2,
            head: "h2".into(),
            reason: "x".into(),
        },
    );
    assert_eq!(fresh.entries.len(), 2);
    // Batches never mix overlapping PRs regardless of state shape.
    assert_eq!(batch(&fresh.entries, 8), vec![3, 2]);
}

/// A backend whose test runs return a script of results; an unscripted run
/// panics.
#[derive(Default)]
struct Scripted {
    verdicts: VecDeque<Result<Verdict>>,
    /// Results of testing main; with none left, the backend cannot tell.
    main: VecDeque<Result<Verdict>>,
    main_tests: usize,
    conflict: bool,
    main_moved: bool,
    /// (tip, candidate) of each test run.
    runs: Vec<(String, String)>,
    builds: usize,
    landed: Option<String>,
}

impl Scripted {
    fn new(verdicts: impl IntoIterator<Item = Result<Verdict>>) -> Scripted {
        Scripted {
            verdicts: verdicts.into_iter().collect(),
            ..Scripted::default()
        }
    }
}

impl Backend for Scripted {
    fn tip(&mut self) -> Result<String> {
        Ok("tip".into())
    }
    fn build(&mut self, _: &str, _: &[&Entry]) -> Result<Build> {
        self.builds += 1;
        Ok(if self.conflict {
            Build::Conflict("conflict".into())
        } else {
            Build::Merged(format!("c{}", self.builds))
        })
    }
    fn test(&mut self, tip: &str, candidate: &str, _: &[&Entry]) -> Result<Verdict> {
        self.runs.push((tip.into(), candidate.into()));
        self.verdicts.pop_front().expect("an unexpected test run")
    }
    fn test_main(&mut self, _: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
        self.main_tests += 1;
        self.main.pop_front().transpose()
    }
    fn land(&mut self, _: &str, candidate: &str) -> Result<bool> {
        if !self.main_moved {
            self.landed = Some(candidate.into());
        }
        Ok(!self.main_moved)
    }
}

fn fail(reason: &str) -> Result<Verdict> {
    Ok(Verdict::Fail(reason.into()))
}

fn retries(retries: u32) -> Options {
    Options {
        retries,
        ..Options::default()
    }
}

/// `n` queued PRs that don't overlap.
pub(super) fn queued(n: u64) -> State {
    let mut state = State::default();
    for pr in 1..=n {
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![Touch::file(format!("f{pr}"))],
        });
    }
    state
}

#[test]
fn a_flaky_pr_lands_the_commit_it_was_tested_as() {
    let mut fake = Scripted::new([fail("first"), Ok(Verdict::Pass)]);
    let mut state = queued(1);
    let outcome = step_with(&mut state, &mut fake, 8, &retries(1)).unwrap();
    assert_eq!(
        outcome,
        Outcome {
            step: Step::Landed {
                prs: vec![(1, "h1".into())],
                commit: "c1".into(),
                base: "tip".into(),
            },
            flaky: Some(Flaky {
                pr: 1,
                reason: "first".into(),
                tests: Vec::new(),
                tests_omitted: 0,
                secs: Some(0),
            }),
        }
    );
    assert_eq!(fake.builds, 1);
    assert_eq!(fake.runs, vec![("tip".into(), "c1".into()); 2]);
    assert_eq!(fake.landed.as_deref(), Some("c1"));
    assert!(state.entries.is_empty());
    assert!(matches!(state.log[..], [Event::Landed { .. }]));
}

#[test]
fn a_pr_that_keeps_failing_is_ejected_after_its_retries() {
    for (n, last) in [(0, "run 1"), (1, "run 2"), (3, "run 4")] {
        let mut fake = Scripted::new((0..=n).map(|i| fail(&format!("run {}", i + 1))));
        let mut state = queued(1);
        let outcome = step_with(&mut state, &mut fake, 8, &retries(n)).unwrap();
        assert_eq!(
            outcome,
            Step::Ejected {
                pr: 1,
                head: "h1".into(),
                reason: last.into()
            }
            .into()
        );
        assert_eq!(fake.runs.len(), n as usize + 1);
        assert_eq!(fake.landed, None);
        assert!(state.entries.is_empty());
    }
    // `step` never retries.
    let mut fake = Scripted::new([fail("only")]);
    let outcome = step(&mut queued(1), &mut fake, 8).unwrap();
    assert!(matches!(outcome, Step::Ejected { .. }));
}

#[test]
fn one_bad_pr_in_a_batch_of_four_costs_one_extra_run() {
    // 1-4, 1-2, 3-4, 3, 4; with a retry, 4 runs twice.
    for (n, runs) in [(0, 5), (1, 6)] {
        let world = World {
            bad: ["h4".to_string()].into(),
            ..World::default()
        };
        let mut fake = Fake::new(world, 3, 0);
        let mut state = queued(4);
        loop {
            let outcome = step_with(&mut state, &mut fake, 8, &retries(n)).unwrap();
            assert_eq!(outcome.flaky, None);
            if outcome.step == Step::Idle {
                break;
            }
        }
        assert_eq!(fake.tests_run, runs, "retries: {n}");
        let landed: BTreeSet<String> = ["h1", "h2", "h3"].map(String::from).into();
        assert_eq!(fake.main_heads(), &landed);
    }
}

#[test]
fn an_error_on_the_retry_leaves_the_state_alone() {
    let mut fake = Scripted::new([fail("first"), Err(super::Error::other("crashed"))]);
    let mut state = queued(1);
    let before = state.clone();
    assert!(step_with(&mut state, &mut fake, 8, &retries(2)).is_err());
    assert_eq!(state, before);
    assert_eq!(fake.landed, None);
}

#[test]
fn main_moving_after_a_flaky_pass_lands_nothing() {
    let mut fake = Scripted::new([fail("first"), Ok(Verdict::Pass)]);
    fake.main_moved = true;
    let mut state = queued(1);
    let outcome = step_with(&mut state, &mut fake, 8, &retries(1)).unwrap();
    assert_eq!(outcome, Step::MainMoved.into());
    assert_eq!(state, queued(1));
}

#[test]
fn a_conflict_is_not_retried() {
    let mut fake = Scripted::new([]);
    fake.conflict = true;
    let outcome = step_with(&mut queued(1), &mut fake, 8, &retries(5)).unwrap();
    assert!(matches!(outcome.step, Step::Ejected { .. }));
    assert_eq!((fake.builds, fake.runs.len()), (1, 0));
}

#[test]
fn a_backend_without_timeouts_refuses_one() {
    let mut fake = Scripted::new([]);
    let mut state = queued(1);
    let options = Options {
        test_timeout: Some(Duration::from_secs(1)),
        ..Options::default()
    };
    assert!(step_with(&mut state, &mut fake, 8, &options).is_err());
    assert!(fake.runs.is_empty());
    assert_eq!(state, queued(1));
}

/// Builds only the first `built` PRs of each batch; the tests pass or not.
struct Short {
    built: usize,
    pass: bool,
    main_passes: bool,
    main_tests: usize,
    /// The PRs of each test run.
    runs: Vec<Vec<u64>>,
    landed: usize,
}

impl Backend for Short {
    fn tip(&mut self) -> Result<String> {
        Ok("tip".into())
    }
    fn build(&mut self, _: &str, _: &[&Entry]) -> Result<Build> {
        panic!("the engine must call build_prefix")
    }
    fn build_prefix(&mut self, _: &str, _: &[&Entry]) -> Result<(Build, usize)> {
        Ok((Build::Merged("c".into()), self.built))
    }
    fn test(&mut self, _: &str, _: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.runs.push(batch.iter().map(|e| e.pr).collect());
        Ok(if self.pass {
            Verdict::Pass
        } else {
            Verdict::Fail("red".into())
        })
    }
    fn test_main(&mut self, _: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
        self.main_tests += 1;
        Ok(Some(if self.main_passes {
            Verdict::Pass
        } else {
            Verdict::Fail("main is red".into())
        }))
    }
    fn land(&mut self, _: &str, _: &str) -> Result<bool> {
        self.landed += 1;
        Ok(true)
    }
}

#[test]
fn only_the_prs_in_a_short_batch_are_tested_landed_or_split() {
    let landed = Step::Landed {
        prs: vec![(1, "h1".into())],
        commit: "c".into(),
        base: "tip".into(),
    };
    let ejected = Step::Ejected {
        pr: 1,
        head: "h1".into(),
        reason: "red".into(),
    };
    let split = Step::Split {
        left: vec![1],
        right: vec![2],
        reason: "red".into(),
    };
    // (built, pass, step, test runs, still queued, splits)
    type Case = (usize, bool, Step, Vec<Vec<u64>>, Vec<u64>, Vec<Vec<u64>>);
    let cases: [Case; 3] = [
        (1, true, landed, vec![vec![1]], vec![2, 3], vec![]),
        // Alone in the candidate, so it is retried and then ejected.
        (1, false, ejected, vec![vec![1]; 2], vec![2, 3], vec![]),
        (
            2,
            false,
            split,
            vec![vec![1, 2]],
            vec![1, 2, 3],
            vec![vec![1], vec![2]],
        ),
    ];
    for (built, pass, step, runs, left, splits) in cases {
        let mut fake = Short {
            built,
            pass,
            main_passes: true,
            main_tests: 0,
            runs: vec![],
            landed: 0,
        };
        let mut state = queued(3);
        let outcome = step_with(&mut state, &mut fake, 8, &retries(1)).unwrap();
        assert_eq!(outcome, step.into());
        assert_eq!(fake.runs, runs);
        assert_eq!(fake.landed, usize::from(pass));
        let prs: Vec<u64> = state.entries.iter().map(|e| e.pr).collect();
        assert_eq!(prs, left);
        assert_eq!(state.splits, splits);
    }
}

#[test]
fn an_impossible_batch_length_is_an_error() {
    for built in [0, 4] {
        let mut fake = Short {
            built,
            pass: true,
            main_passes: true,
            main_tests: 0,
            runs: vec![],
            landed: 0,
        };
        let mut state = queued(3);
        assert!(step(&mut state, &mut fake, 8).is_err(), "{built}");
        assert_eq!(state, queued(3));
        assert_eq!((fake.runs.len(), fake.landed), (0, 0));
    }
}

/// Step until the queue is empty or stopped; what each step did, in words.
pub(super) fn drain(
    state: &mut State,
    fake: &mut dyn Backend,
    watch: &mut MainWatch,
) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..100 {
        let before = state.clone();
        let progress = step_holding(state, fake, 8, &Options::default(), watch).unwrap();
        seen.push(match progress {
            Progress::Held { pr, .. } => {
                assert_eq!(state.entries, before.entries);
                assert_eq!(state.log, before.log);
                assert!(state.splits.is_empty());
                format!("hold {pr}")
            }
            Progress::Stopped(main) => {
                assert_eq!(watch.broken().as_ref(), Some(&main));
                seen.push(format!("stop at {}: {}", main.commit, main.reason));
                return seen;
            }
            Progress::Done(outcome) => match outcome.step {
                Step::Idle => return seen,
                Step::Landed { prs, .. } => {
                    format!("land {:?}", prs.iter().map(|p| p.0).collect::<Vec<_>>())
                }
                Step::Ejected { pr, .. } => format!("eject {pr}"),
                Step::Split { left, right, .. } => format!("split {left:?} {right:?}"),
                Step::MainMoved => "moved".into(),
            },
        });
    }
    panic!("the queue never settled: {seen:?}");
}

/// A fake whose main fails until `head` is in it.
fn broken_until(head: &str) -> Fake {
    let world = World {
        repair: Some(head.into()),
        ..World::default()
    };
    Fake::new(world, 3, 0)
}

#[test]
fn a_broken_main_ejects_nobody_and_a_good_one_resumes_in_order() {
    let mut fake = broken_until("fix");
    let mut state = queued(3);
    let mut watch = MainWatch::default();
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(
        seen,
        [
            "split [1] [2, 3]",
            "hold 1",
            "hold 2",
            "hold 3",
            "stop at c0: main fails",
        ]
    );
    // Same PRs, same order, nothing logged, and main was tested once.
    assert_eq!(state, queued(3));
    assert_eq!((fake.main_tests, fake.landings), (1, 0));
    // Still held while main stays put, with no further test runs.
    let runs = fake.tests_run;
    assert_eq!(
        drain(&mut state, &mut fake, &mut watch),
        ["stop at c0: main fails"]
    );
    assert_eq!(fake.tests_run, runs);

    // Someone repairs main: the same run of the queue carries on.
    fake.main = fake.new_commit(BTreeSet::from(["fix".to_string()]));
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["land [1, 2, 3]"]);
    assert_eq!(watch.broken(), None);
    assert_eq!(fake.main_tests, 1);
}

/// Main is repaired after any number of steps, in the same run or before the
/// next one: no half of a batch that failed because of main jumps the queue.
#[test]
fn main_repaired_partway_through_the_holds_keeps_the_order() {
    // Two splits, five holds and the stop take 8 steps.
    for (steps, restart) in (0..=8).flat_map(|n| [(n, false), (n, true)]) {
        let mut fake = broken_until("fix");
        let mut state = queued(5);
        let mut watch = MainWatch::default();
        for _ in 0..steps {
            step_holding(&mut state, &mut fake, 8, &Options::default(), &mut watch).unwrap();
        }
        if restart {
            watch = match watch.broken() {
                Some(main) => MainWatch::resume(main, watch.held().to_vec(), &state),
                None => MainWatch::default(),
            };
        }
        fake.main = fake.new_commit(BTreeSet::from(["fix".to_string()]));
        drain(&mut state, &mut fake, &mut watch);
        let landed: Vec<u64> = state
            .log
            .iter()
            .flat_map(|ev| match ev {
                Event::Landed { prs, .. } => prs.clone(),
                Event::Ejected { pr, .. } => panic!("{steps} {restart}: #{pr} ejected"),
            })
            .collect();
        assert_eq!(landed, [1, 2, 3, 4, 5], "{steps} {restart}");
    }
}

#[test]
fn a_resumed_hold_skips_held_prs_and_starts_over_when_all_are_held() {
    let mut fake = broken_until("fix");
    let mut state = queued(2);
    let main = BrokenMain {
        commit: "c0".into(),
        reason: "main fails".into(),
    };
    let one = vec![(1, "h1".to_string())];
    let mut watch = MainWatch::resume(main.clone(), one.clone(), &state);
    assert_eq!(watch.broken(), Some(main.clone()));
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["hold 2", "stop at c0: main fails"]);
    assert_eq!(fake.main_tests, 0);

    let both = watch.held().to_vec();
    let mut watch = MainWatch::resume(main.clone(), both.clone(), &state);
    assert_eq!(watch.broken(), None);
    drain(&mut state, &mut fake, &mut watch);
    assert_eq!(fake.main_tests, 1);

    // A new head is worth trying; a hold on another commit is over.
    state.entries[0].head = "h1b".into();
    let mut watch = MainWatch::resume(main, both, &state);
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["hold 1", "stop at c0: main fails"]);
    let old = BrokenMain {
        commit: "gone".into(),
        reason: "old".into(),
    };
    let mut watch = MainWatch::resume(old, one, &queued(2));
    let seen = drain(&mut queued(2), &mut fake, &mut watch);
    assert_eq!(seen[0], "split [1] [2]");
}

#[test]
fn an_urgent_pr_is_tried_first_on_a_held_main_and_held_like_any_other() {
    let mut fake = broken_until("h3");
    let mut state = queued(2);
    let mut watch = MainWatch::default();
    drain(&mut state, &mut fake, &mut watch);
    assert!(watch.broken().is_some());
    // Urgent and broken like the rest: held, not ejected, and not in the way.
    for (pr, head) in [(4, "h4"), (3, "h3")] {
        state.enqueue_front(Entry {
            pr,
            head: head.into(),
            touches: vec![],
        });
    }
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen[..2], ["hold 4", "land [3]"]);
    assert!(state.entries.is_empty() && state.urgent.is_empty());
}

#[test]
fn a_pr_that_repairs_main_lands_past_the_held_ones() {
    let mut fake = broken_until("h3");
    let mut state = State::default();
    for pr in 1..=3 {
        // All overlap, so each is tested alone, in arrival order.
        state.enqueue(Entry {
            pr,
            head: format!("h{pr}"),
            touches: vec![Touch::file("a.ts")],
        });
    }
    let mut watch = MainWatch::default();
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(
        seen,
        ["hold 1", "hold 2", "land [3]", "land [1]", "land [2]"]
    );
    assert_eq!(watch.broken(), None);
    assert_eq!(fake.main_tests, 1);
    assert!(state.entries.is_empty());
}

#[test]
fn a_pr_held_on_a_broken_main_is_ejected_if_it_fails_on_the_good_one() {
    let mut fake = broken_until("h2");
    fake.world.bad.insert("h1".into());
    let mut state = queued(2);
    let seen = drain(&mut state, &mut fake, &mut MainWatch::default());
    assert_eq!(seen, ["split [1] [2]", "hold 1", "land [2]", "eject 1"]);
    // Main was tested at both commits.
    assert_eq!(fake.main_tests, 2);
    assert!(!fake.main_heads().contains("h1"));
}

#[test]
fn three_bad_prs_on_a_good_main_test_main_once() {
    let mut fake = Fake::new(World::default(), 3, 0);
    fake.world.bad = ["h1", "h2", "h3"].map(String::from).into();
    let mut state = queued(3);
    let mut watch = MainWatch::default();
    let seen = drain(&mut state, &mut fake, &mut watch);
    let ejected: Vec<&String> = seen.iter().filter(|s| s.starts_with("eject")).collect();
    assert_eq!(ejected, ["eject 1", "eject 2", "eject 3"]);
    assert_eq!(fake.main_tests, 1);
    assert_eq!((watch.passed(), watch.broken()), (Some("c0"), None));
}

#[test]
fn a_held_pr_with_a_new_head_is_tried_again() {
    let mut fake = broken_until("h1b");
    let mut state = queued(1);
    let mut watch = MainWatch::default();
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["hold 1", "stop at c0: main fails"]);
    state.enqueue(Entry {
        pr: 1,
        head: "h1b".into(),
        touches: vec![],
    });
    assert_eq!(drain(&mut state, &mut fake, &mut watch), ["land [1]"]);

    // Taking the held PR out of the queue ends the hold too.
    let mut fake = broken_until("fix");
    let mut state = queued(1);
    let mut watch = MainWatch::default();
    drain(&mut state, &mut fake, &mut watch);
    assert!(watch.broken().is_some());
    state.remove(1);
    assert!(drain(&mut state, &mut fake, &mut watch).is_empty());
    assert_eq!(watch.broken(), None);
}

#[test]
fn main_is_tested_only_when_a_lone_pr_fails_its_tests() {
    // (verdicts for the PR, for main, retries) -> (main's test runs, held)
    let broken = || fail("main");
    type Runs = Vec<Result<Verdict>>;
    let cases: [(&str, Runs, Runs, u32, usize, bool); 6] = [
        ("cannot tell", vec![fail("pr")], vec![], 0, 1, false),
        ("broken", vec![fail("pr")], vec![broken()], 0, 1, true),
        (
            "good",
            vec![fail("pr")],
            vec![Ok(Verdict::Pass)],
            0,
            1,
            false,
        ),
        (
            "flaky",
            vec![fail("pr"), fail("pr")],
            vec![broken(), Ok(Verdict::Pass)],
            1,
            2,
            false,
        ),
        (
            "broken twice",
            vec![fail("pr"), fail("pr")],
            vec![broken(), broken()],
            1,
            2,
            true,
        ),
        ("conflict", vec![], vec![broken()], 0, 0, false),
    ];
    for (name, verdicts, main, n, main_tests, held) in cases {
        let mut fake = Scripted::new(verdicts);
        fake.main = main.into();
        fake.conflict = name == "conflict";
        let mut state = queued(1);
        let mut watch = MainWatch::default();
        let progress = step_holding(&mut state, &mut fake, 8, &retries(n), &mut watch).unwrap();
        assert_eq!(fake.main_tests, main_tests, "{name}");
        assert_eq!(fake.landed, None, "{name}");
        if held {
            let main = BrokenMain {
                commit: "tip".into(),
                reason: "main".into(),
            };
            assert_eq!(progress, Progress::Held { pr: 1, main }, "{name}");
            assert_eq!(state, queued(1), "{name}");
        } else {
            assert!(
                matches!(&progress, Progress::Done(o) if matches!(o.step, Step::Ejected { .. })),
                "{name}: {progress:?}"
            );
            assert!(state.entries.is_empty(), "{name}");
        }
    }
}

#[test]
fn a_rejected_pr_is_ejected_without_testing_main() {
    struct Rejects;
    impl Backend for Rejects {
        fn tip(&mut self) -> Result<String> {
            Ok("t".into())
        }
        fn build(&mut self, _: &str, batch: &[&Entry]) -> Result<Build> {
            Ok(Build::Reject {
                pr: batch[0].pr,
                reason: "no".into(),
            })
        }
        fn test(&mut self, _: &str, _: &str, _: &[&Entry]) -> Result<Verdict> {
            panic!("nothing to test")
        }
        fn test_main(&mut self, _: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
            panic!("main must not be tested")
        }
        fn land(&mut self, _: &str, _: &str) -> Result<bool> {
            panic!("nothing to land")
        }
    }
    let mut state = queued(1);
    let mut watch = MainWatch::default();
    let options = Options::default();
    step_holding(&mut state, &mut Rejects, 8, &options, &mut watch).unwrap();
    assert!(matches!(
        state.log[..],
        [Event::Ejected { pr: 1, ref reason }] if reason == "no"
    ));
}

#[test]
fn an_error_testing_main_leaves_the_state_alone() {
    let mut fake = Scripted::new([fail("pr")]);
    fake.main = [Err(super::Error::other("crashed"))].into();
    let mut state = queued(1);
    let mut watch = MainWatch::default();
    assert!(step_holding(&mut state, &mut fake, 8, &retries(0), &mut watch).is_err());
    assert_eq!(state, queued(1));
    assert_eq!(watch.broken(), None);

    // Nor does a crash on main's retry leave main known as broken.
    let mut fake = Scripted::new([fail("pr"), fail("pr"), fail("pr"), fail("pr")]);
    fake.main = [
        fail("main"),
        Err(super::Error::other("crashed")),
        Ok(Verdict::Pass),
    ]
    .into();
    assert!(step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch).is_err());
    assert_eq!(state, queued(1));
    step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch).unwrap();
    assert_eq!((fake.main_tests, watch.passed()), (3, Some("tip")));
    assert!(state.entries.is_empty());
}

fn down() -> Result<Verdict> {
    Err(super::Error::untested("CI is down", &[]))
}

/// One step that can't test: nothing changes.
#[track_caller]
fn stays(state: &mut State, fake: &mut Scripted, options: &Options, watch: &mut MainWatch) {
    let before = state.clone();
    let err = step_holding(state, fake, 8, options, watch).unwrap_err();
    assert!(err.is_untested(), "{err}");
    assert_eq!(*state, before);
    assert_eq!(watch.broken(), None);
    assert!(watch.held().is_empty());
}

#[test]
fn an_outage_in_the_first_batch_starts_the_same_batch_again() {
    // Three in a row, then CI is back.
    let mut fake = Scripted::new([down(), down(), down(), Ok(Verdict::Pass)]);
    let (mut state, mut watch) = (queued(4), MainWatch::default());
    for _ in 0..3 {
        stays(&mut state, &mut fake, &retries(1), &mut watch);
        assert_eq!(state.next_batch(8), [1, 2, 3, 4]);
    }
    step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch).unwrap();
    assert_eq!(fake.landed.as_deref(), Some("c4"));
    assert!(state.entries.is_empty());
}

#[test]
fn an_outage_during_a_split_keeps_the_halves() {
    let mut fake = Scripted::new([fail("red"), down(), Ok(Verdict::Pass)]);
    let (mut state, mut watch) = (queued(4), MainWatch::default());
    step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch).unwrap();
    assert_eq!(state.splits, [[1, 2], [3, 4]]);
    stays(&mut state, &mut fake, &retries(1), &mut watch);
    step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch).unwrap();
    assert_eq!(state.splits, [[3, 4]]);
}

#[test]
fn an_outage_uses_up_no_retry() {
    // One retry each time: the failure before the outage doesn't count.
    let mut fake = Scripted::new([fail("a"), down(), fail("b"), Ok(Verdict::Pass)]);
    let (mut state, mut watch) = (queued(1), MainWatch::default());
    stays(&mut state, &mut fake, &retries(1), &mut watch);
    step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch).unwrap();
    assert_eq!(fake.landed.as_deref(), Some("c2"));
}

#[test]
fn an_outage_in_the_test_of_main_blames_nobody() {
    let mut fake = Scripted::new([fail("pr"), fail("pr")]);
    fake.main = [down(), Ok(Verdict::Pass)].into();
    let (mut state, mut watch) = (queued(1), MainWatch::default());
    let err = step_holding(&mut state, &mut fake, 8, &retries(0), &mut watch).unwrap_err();
    // The PR that waits for main is named.
    let super::Error::Untested { reason, prs } = err else {
        panic!("{err}");
    };
    assert_eq!((&*reason, &prs[..]), ("CI is down", &[1][..]));
    assert_eq!(state, queued(1));
    // Only once main has passed is the PR to blame.
    step_holding(&mut state, &mut fake, 8, &retries(0), &mut watch).unwrap();
    assert!(state.entries.is_empty());
}

#[test]
fn an_outage_in_the_quick_check_changes_nothing() {
    // Alone, the other alone, then the batch.
    for before in 0..3 {
        let passes = (0..before).map(|_| Ok(Verdict::Pass));
        let quick = passes.chain([down()]).collect::<Vec<_>>();
        let mut fake = Quicked::new(Scripted::new([]), quick);
        let (mut state, mut watch) = (queued(2), MainWatch::default());
        let result = step_holding(&mut state, &mut fake, 8, &retries(1), &mut watch);
        assert!(result.unwrap_err().is_untested(), "{before}");
        assert_eq!(state, queued(2));
    }
}

#[test]
fn on_a_good_main_holding_changes_nothing() {
    for seed in 1..=400 {
        let (plain, plain_state, _) = simulate_with(seed, Some(0), step);
        let mut watch = MainWatch::default();
        let (held, held_state, _) =
            simulate_with(
                seed,
                Some(0),
                |state, backend, max_batch| match step_holding(
                    state,
                    backend,
                    max_batch,
                    &Options::default(),
                    &mut watch,
                )? {
                    Progress::Done(outcome) => Ok(outcome.step),
                    other => panic!("seed {seed}: {other:?}"),
                },
            );
        assert_eq!(held_state, plain_state, "seed {seed}");
        assert_eq!(held.main_heads(), plain.main_heads(), "seed {seed}");
        assert_eq!(held.tests_run, plain.tests_run, "seed {seed}");
    }
}

#[test]
fn only_the_prs_in_a_short_batch_are_held_ejected_or_split() {
    let held = Progress::Held {
        pr: 1,
        main: BrokenMain {
            commit: "tip".into(),
            reason: "main is red".into(),
        },
    };
    let ejected = Step::Ejected {
        pr: 1,
        head: "h1".into(),
        reason: "red".into(),
    };
    let split = Step::Split {
        left: vec![1],
        right: vec![2],
        reason: "red".into(),
    };
    // (built, main passes, progress, main's test runs, held, still queued, splits)
    type Case = (
        usize,
        bool,
        Progress,
        usize,
        Vec<u64>,
        Vec<u64>,
        Vec<Vec<u64>>,
    );
    let cases: [Case; 3] = [
        (1, false, held, 1, vec![1], vec![1, 2, 3], vec![]),
        (
            1,
            true,
            Progress::Done(ejected.into()),
            1,
            vec![],
            vec![2, 3],
            vec![],
        ),
        (
            2,
            false,
            Progress::Done(split.into()),
            0,
            vec![],
            vec![1, 2, 3],
            vec![vec![1], vec![2]],
        ),
    ];
    for (built, main_passes, want, main_tests, held, left, splits) in cases {
        let mut fake = Short {
            built,
            pass: false,
            main_passes,
            main_tests: 0,
            runs: vec![],
            landed: 0,
        };
        let mut state = queued(3);
        let mut watch = MainWatch::default();
        let progress = step_holding(&mut state, &mut fake, 8, &retries(0), &mut watch).unwrap();
        assert_eq!(progress, want);
        assert_eq!((fake.main_tests, fake.landed), (main_tests, 0));
        let prs: Vec<u64> = watch.held().iter().map(|(pr, _)| *pr).collect();
        assert_eq!(prs, held);
        let prs: Vec<u64> = state.entries.iter().map(|e| e.pr).collect();
        assert_eq!(prs, left);
        assert_eq!(state.splits, splits);
    }
}

/// Reports every failure: the log says which test run or build it was.
struct Reporting(Scripted);

fn report(log: &str) -> Report {
    let mut report = Report::new(Stage::Tests);
    report.set_log(log);
    report
}

impl Backend for Reporting {
    fn tip(&mut self) -> Result<String> {
        self.0.tip()
    }
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        self.0.build(tip, batch)
    }
    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.0.test(tip, candidate, batch)
    }
    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        _: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        let verdict = self.test(tip, candidate, batch)?;
        // Even for a pass, which the engine must then ignore.
        Ok((verdict, Some(report(&format!("run {}", self.0.runs.len())))))
    }
    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.0.test_main(tip, timeout)
    }
    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        Some(report(&format!("{build:?} of #{} on {tip}", entry.pr)))
    }
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        self.0.land(tip, candidate)
    }
}

/// One step over `prs` queued PRs, with one retry.
fn progressed(fake: Scripted, prs: u64) -> (Progress, Option<Report>) {
    let mut watch = MainWatch::default();
    step_reported(
        &mut queued(prs),
        &mut Reporting(fake),
        8,
        &retries(1),
        &mut watch,
    )
    .unwrap()
}

/// [`progressed`], for a step that holds nothing.
fn reported(fake: Scripted, prs: u64) -> (Step, Option<Report>) {
    match progressed(fake, prs) {
        (Progress::Done(outcome), report) => (outcome.step, report),
        (other, _) => panic!("{other:?}"),
    }
}

#[test]
fn an_ejection_carries_the_report_of_the_last_run() {
    let (step, report) = reported(Scripted::new([fail("a"), fail("b")]), 1);
    assert!(matches!(step, Step::Ejected { .. }));
    let report = report.unwrap();
    assert_eq!(report.log(), "run 2");
    assert_eq!((report.main(), report.head()), (Some("tip"), Some("h1")));
}

#[test]
fn a_conflict_carries_the_backends_explanation() {
    let mut fake = Scripted::new([]);
    fake.conflict = true;
    let (step, report) = reported(fake, 1);
    assert!(matches!(step, Step::Ejected { .. }));
    let report = report.unwrap();
    assert_eq!(report.log(), "Conflict(\"conflict\") of #1 on tip");
    assert_eq!((report.main(), report.head()), (Some("tip"), Some("h1")));
}

#[test]
fn only_an_ejection_carries_a_report() {
    let moved = |verdicts: Vec<Result<Verdict>>| {
        let mut fake = Scripted::new(verdicts);
        fake.main_moved = true;
        fake
    };
    let mut conflict = Scripted::new([]);
    conflict.conflict = true;
    let pass = || Ok(Verdict::Pass);
    for (what, fake, prs) in [
        ("landed", Scripted::new([pass()]), 1),
        ("flaky", Scripted::new([fail("a"), pass()]), 1),
        ("main moved", moved(vec![fail("a"), pass()]), 1),
        ("split", Scripted::new([fail("a")]), 2),
        ("conflict split", conflict, 2),
        ("idle", Scripted::new([]), 0),
    ] {
        let (step, report) = reported(fake, prs);
        assert!(!matches!(step, Step::Ejected { .. }), "{what}: {step:?}");
        assert_eq!(report, None, "{what}");
    }
}

#[test]
fn a_held_pr_carries_no_report() {
    let failing = || Scripted::new([fail("a"), fail("b")]);
    let mut fake = failing();
    fake.main = [fail("main"), fail("main")].into();
    let (progress, report) = progressed(fake, 1);
    assert!(
        matches!(progress, Progress::Held { pr: 1, .. }),
        "{progress:?}"
    );
    assert_eq!(report, None);

    let mut fake = failing();
    fake.main = [Ok(Verdict::Pass)].into();
    let (step, report) = reported(fake, 1);
    assert!(matches!(step, Step::Ejected { pr: 1, .. }), "{step:?}");
    assert_eq!(report.unwrap().log(), "run 2");
}

#[test]
fn a_backend_without_reports_gives_none() {
    let mut conflict = Scripted::new([]);
    conflict.conflict = true;
    for mut fake in [Scripted::new([fail("a")]), conflict] {
        let mut watch = MainWatch::default();
        let (progress, report) =
            step_reported(&mut queued(1), &mut fake, 8, &retries(0), &mut watch).unwrap();
        assert!(
            matches!(&progress, Progress::Done(o) if matches!(o.step, Step::Ejected { .. })),
            "{progress:?}"
        );
        assert_eq!(report, None);
    }
}

/// A good main, `n` PRs, and a quick check that fails these heads and pairs.
fn quick_fake(bad: &[&str], clash: &[(&str, &str)]) -> Fake {
    let mut fake = Fake::new(World::default(), 3, 0);
    fake.quick = Some(World {
        bad: bad.iter().map(|h| h.to_string()).collect(),
        clash: clash
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        ..World::default()
    });
    fake
}

#[test]
fn a_pr_that_fails_the_quick_check_costs_no_full_run() {
    let mut fake = quick_fake(&["h3"], &[]);
    let mut state = queued(4);
    let mut watch = MainWatch::default();
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["eject 3", "land [1, 2, 4]"]);
    assert_eq!((fake.tests_run, fake.main_tests), (1, 0));
    // Each PR alone once, main before 3 is blamed, then the batch.
    let want: [&[u64]; 6] = [&[1], &[2], &[3], &[], &[4], &[1, 2, 4]];
    assert_eq!(fake.quick_runs, want);
    assert!(matches!(
        &state.log[0],
        Event::Ejected { pr: 3, reason } if reason == QUICK_FAILED
    ));

    // `step_with` too, which has no memory and never tests main.
    let mut fake = quick_fake(&["h3"], &[]);
    let mut state = queued(4);
    while step(&mut state, &mut fake, 8).unwrap() != Step::Idle {}
    assert_eq!((fake.tests_run, fake.landings), (1, 1));
    assert!(!fake.quick_runs.contains(&vec![]));
}

#[test]
fn a_pair_that_fails_the_quick_check_together_never_lands_together() {
    let mut fake = quick_fake(&[], &[("h1", "h2")]);
    let mut state = queued(2);
    let mut watch = MainWatch::default();
    let options = Options::default();
    let progress = step_holding(&mut state, &mut fake, 8, &options, &mut watch).unwrap();
    assert!(
        matches!(&progress, Progress::Done(o) if matches!(o.step, Step::Split { .. })),
        "{progress:?}"
    );
    assert_eq!(fake.tests_run, 0);
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["land [1]", "eject 2"]);
    // Only for the landing; and 1 is not checked alone again after the split.
    assert_eq!((fake.tests_run, fake.main_tests), (1, 0));
    let want: [&[u64]; 5] = [&[1], &[2], &[1, 2], &[2], &[]];
    assert_eq!(fake.quick_runs, want);
}

#[test]
fn a_main_that_fails_the_quick_check_holds_the_prs() {
    let mut fake = quick_fake(&[], &[]);
    fake.quick.as_mut().unwrap().repair = Some("h3".into());
    let mut state = queued(3);
    let mut watch = MainWatch::default();
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["hold 1", "hold 2", "land [3]", "land [1, 2]"]);
    assert_eq!((fake.tests_run, fake.main_tests), (2, 0));

    // Nothing repairs it: all are held, main was checked once, and the hold
    // ends when main moves.
    let mut fake = quick_fake(&[], &[]);
    fake.quick.as_mut().unwrap().repair = Some("fix".into());
    let mut state = queued(2);
    let mut watch = MainWatch::default();
    let stop = format!("stop at c0: {QUICK_FAILED}");
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["hold 1", "hold 2", stop.as_str()]);
    assert_eq!(state, queued(2));
    assert_eq!(fake.quick_runs.iter().filter(|r| r.is_empty()).count(), 1);
    assert_eq!(fake.tests_run, 0);

    // A later run carries on from the hold, as a result of the quick check.
    let main = watch.broken().unwrap();
    let one = vec![(1, "h1".to_string())];
    let mut resumed = MainWatch::resume(main, one, &state);
    assert!(resumed.broken().is_some());
    // Passes on another commit of main than the broken one are not kept.
    resumed.remember_quick("other", &["h2".to_string()]);
    assert_eq!(resumed.quick_passes(), None);
    let runs = fake.quick_runs.len();
    let seen = drain(&mut state, &mut fake, &mut resumed);
    assert_eq!(seen, ["hold 2", stop.as_str()]);
    assert_eq!(fake.quick_runs[runs..], [vec![2]]);

    fake.main = fake.new_commit(BTreeSet::from(["fix".to_string()]));
    for mut watch in [watch, resumed] {
        let mut state = state.clone();
        let mut fake = Fake {
            commits: fake.commits.clone(),
            main: fake.main.clone(),
            ..quick_fake(&[], &[])
        };
        let seen = drain(&mut state, &mut fake, &mut watch);
        assert_eq!(seen, ["land [1, 2]"]);
        assert_eq!(watch.broken(), None);
    }
}

#[test]
fn each_failure_is_judged_by_its_own_command() {
    // Main passes the quick check and fails the full tests.
    let mut fake = quick_fake(&["h1"], &[]);
    fake.world.repair = Some("fix".into());
    let mut watch = MainWatch::default();
    let seen = drain(&mut queued(2), &mut fake, &mut watch);
    assert_eq!(seen, ["eject 1", "hold 2", "stop at c0: main fails"]);
    assert_eq!(watch.quick_main_passed(), Some("c0"));

    // The reverse: 1 repairs the quick check but fails the full tests.
    let mut fake = quick_fake(&[], &[]);
    fake.quick.as_mut().unwrap().repair = Some("h1".into());
    fake.world.bad.insert("h1".into());
    let mut watch = MainWatch::default();
    let seen = drain(&mut queued(2), &mut fake, &mut watch);
    let stop = format!("stop at c0: {QUICK_FAILED}");
    // 2 fails alone, before the batch; then 1 is tried.
    assert_eq!(seen, ["hold 2", "eject 1", stop.as_str()]);
    assert_eq!(
        (watch.passed(), watch.quick_main_passed()),
        (Some("c0"), None)
    );
}

#[test]
fn quick_passes_last_until_main_moves_or_the_head_changes() {
    let mut fake = quick_fake(&[], &[]);
    let mut state = queued(3);
    let mut watch = MainWatch::default();
    watch.remember_quick("c0", &["h1".into(), "h2".into(), "gone".into()]);
    assert_eq!(watch.quick_passes().unwrap().1.len(), 3);
    state.entries[1].head = "h2b".into();
    // The full tests fail, so that the passes stay.
    fake.world.repair = Some("fix".into());
    let options = Options::default();
    step_holding(&mut state, &mut fake, 8, &options, &mut watch).unwrap();
    let want: [&[u64]; 3] = [&[2], &[3], &[1, 2, 3]];
    assert_eq!(fake.quick_runs, want);
    let heads = ["h1", "h2b", "h3"].map(String::from);
    assert_eq!(watch.quick_passes(), Some(("c0", &heads[..])));

    fake.main = fake.new_commit(BTreeSet::new());
    fake.quick_runs.clear();
    step_holding(&mut state, &mut fake, 8, &options, &mut watch).unwrap();
    // The first half of the split: checked again on the new main.
    assert_eq!(fake.quick_runs, [vec![1]]);
}

/// Adds a quick check with a script of results to another fake.
struct Quicked<B> {
    inner: B,
    verdicts: VecDeque<Result<Verdict>>,
    runs: Vec<Vec<u64>>,
}

impl<B> Quicked<B> {
    fn new(inner: B, verdicts: impl IntoIterator<Item = Result<Verdict>>) -> Quicked<B> {
        Quicked {
            inner,
            verdicts: verdicts.into_iter().collect(),
            runs: Vec::new(),
        }
    }
}

impl<B: Backend> Backend for Quicked<B> {
    fn tip(&mut self) -> Result<String> {
        self.inner.tip()
    }
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        self.inner.build(tip, batch)
    }
    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        self.inner.build_prefix(tip, batch)
    }
    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.inner.test(tip, candidate, batch)
    }
    fn quick_enabled(&self) -> bool {
        true
    }
    fn quick_test(
        &mut self,
        _: &str,
        _: &str,
        batch: &[&Entry],
        _: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.runs.push(batch.iter().map(|e| e.pr).collect());
        let verdict = self.verdicts.pop_front().expect("an unexpected check")?;
        let log = format!("quick {}", self.runs.len());
        Ok((verdict, Some(report(&log))))
    }
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        self.inner.land(tip, candidate)
    }
}

#[test]
fn a_quick_check_is_retried_only_for_a_lone_pr() {
    let pass = || Ok(Verdict::Pass);
    // 1 passes on its retry; that is no flaky landing.
    let mut fake = Quicked::new(Scripted::new([pass()]), [fail("q"), pass()]);
    let outcome = step_with(&mut queued(1), &mut fake, 8, &retries(1)).unwrap();
    assert!(matches!(outcome.step, Step::Landed { .. }), "{outcome:?}");
    assert_eq!(outcome.flaky, None);

    // Alone before the batch: the same. The batch itself is split at once.
    let script = [fail("q"), pass(), pass(), fail("together")];
    let mut fake = Quicked::new(Scripted::new([]), script);
    let outcome = step_with(&mut queued(2), &mut fake, 8, &retries(1)).unwrap();
    assert!(matches!(outcome.step, Step::Split { .. }), "{outcome:?}");
    assert_eq!(fake.runs, [vec![1], vec![1], vec![2], vec![1, 2]]);

    // Out of retries: ejected, with the report of the last run.
    for prs in [1, 2] {
        let mut fake = Quicked::new(Scripted::new([]), [fail("a"), fail("b")]);
        let mut watch = MainWatch::default();
        let mut state = queued(prs);
        let (progress, report) =
            step_reported(&mut state, &mut fake, 8, &retries(1), &mut watch).unwrap();
        let ejected = Step::Ejected {
            pr: 1,
            head: "h1".into(),
            reason: "b".into(),
        };
        assert_eq!(progress, Progress::Done(ejected.into()));
        let report = report.unwrap();
        assert_eq!(report.log(), "quick 2");
        assert_eq!((report.main(), report.head()), (Some("tip"), Some("h1")));
    }
}

#[test]
fn an_error_in_the_quick_check_leaves_the_state_alone() {
    let crash = || Err(super::Error::other("crashed"));
    let pass = || Ok(Verdict::Pass);
    let scripts = [
        vec![crash()],
        vec![fail("q"), crash()],
        vec![pass(), pass(), crash()],
    ];
    for script in scripts {
        let mut fake = Quicked::new(Scripted::new([]), script);
        let mut state = queued(2);
        assert!(step_with(&mut state, &mut fake, 8, &retries(1)).is_err());
        assert_eq!(state, queued(2));
        assert_eq!(fake.inner.landed, None);
    }
}

#[test]
fn a_pr_that_cannot_be_built_is_left_to_the_batch() {
    // 1 conflicts with main, where h0 is: the batch is bisected as without a
    // quick check, and 1 is ejected for the conflict.
    let mut seen = Vec::new();
    for quick in [None, Some(World::default())] {
        let mut fake = Fake::new(World::default(), 3, 0);
        fake.world.conflict.push(("h0".into(), "h1".into()));
        fake.main = fake.new_commit(BTreeSet::from(["h0".to_string()]));
        fake.quick = quick;
        let mut state = queued(2);
        seen.push(drain(&mut state, &mut fake, &mut MainWatch::default()));
        assert!(matches!(
            &state.log[0],
            Event::Ejected { pr: 1, reason } if reason == "conflict"
        ));
    }
    assert_eq!(seen[0], ["split [1] [2]", "eject 1", "land [2]"]);
    assert_eq!(seen[1], seen[0]);
}

#[test]
fn a_short_batch_with_a_quick_check() {
    let short = |built| Short {
        built,
        pass: true,
        main_passes: true,
        main_tests: 0,
        runs: vec![],
        landed: 0,
    };
    // Only 1 is in the candidate, and it has passed alone.
    let mut fake = Quicked::new(short(1), [Ok(Verdict::Pass), Ok(Verdict::Pass)]);
    let mut state = queued(2);
    let landed = step(&mut state, &mut fake, 8).unwrap();
    assert!(matches!(landed, Step::Landed { ref prs, .. } if prs.len() == 1));
    assert_eq!(fake.runs, [vec![1], vec![2]]);
    assert_eq!(fake.inner.runs, [vec![1]]);
    assert_eq!(state.entries.len(), 1);

    // A lone PR can't be built as two.
    let mut fake = Quicked::new(short(2), []);
    assert!(step(&mut queued(2), &mut fake, 8).is_err());
}

/// Steps with `watch`, on a main that is never broken.
fn hold_none(
    watch: &mut MainWatch,
) -> impl FnMut(&mut State, &mut dyn Backend, usize) -> Result<Step> + '_ {
    |state, backend, max_batch| match step_holding(
        state,
        backend,
        max_batch,
        &Options::default(),
        watch,
    )? {
        Progress::Done(outcome) => Ok(outcome.step),
        other => panic!("{other:?}"),
    }
}

#[test]
fn without_a_quick_check_nothing_changes() {
    // (landings, commits, test runs, runs on main) of all seeds: these are the
    // numbers from before there was a quick check.
    let mut total = (0, 0, 0, 0);
    for seed in 1..=400 {
        let mut watch = MainWatch::default();
        let (fake, ..) = simulate_with(seed, None, hold_none(&mut watch));
        assert!(fake.quick_runs.is_empty(), "seed {seed}");
        assert_eq!(watch.quick_passes(), None);
        total.0 += fake.landings;
        total.1 += fake.commits.len();
        total.2 += fake.tests_run;
        total.3 += fake.main_tests;
    }
    assert_eq!(total, (4872, 9189, 7938, 1179));
}

/// What a random quick check knows about `prs`.
pub(super) fn quick_world(seed: u64, prs: &[Entry]) -> World {
    let mut rng = Rng(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
    let mut world = World::default();
    for e in prs {
        if rng.chance(15) {
            world.bad.insert(e.head.clone());
        }
    }
    for _ in 0..rng.below(4) {
        let a = rng.below(prs.len() as u64) as usize;
        let b = rng.below(prs.len() as u64) as usize;
        if a != b {
            let pair = (prs[a].head.clone(), prs[b].head.clone());
            world.clash.push(pair);
        }
    }
    world
}

#[test]
fn with_a_quick_check_main_always_passes_both() {
    for seed in 1..=400u64 {
        let quick = |prs: &[Entry]| Some(quick_world(seed, prs));
        let mut watch = MainWatch::default();
        let (fake, state, prs) = simulate_quick(seed, None, quick, hold_none(&mut watch));
        let main = fake.main_heads();
        let quick = fake.quick.as_ref().unwrap();
        assert!(fake.world.passes(main), "seed {seed}");
        assert!(quick.passes(main), "seed {seed}");
        assert!(!fake.world.conflicts(main), "seed {seed}");
        assert!(state.entries.is_empty(), "seed {seed}");
        for e in &prs {
            let paired = |pairs: &[(String, String)]| {
                pairs.iter().any(|(a, b)| *a == e.head || *b == e.head)
            };
            let clean = [&fake.world, quick]
                .iter()
                .all(|w| !w.bad.contains(&e.head) && !paired(&w.clash) && !paired(&w.conflict));
            assert!(!clean || main.contains(&e.head), "seed {seed}: #{}", e.pr);
        }
    }
}
