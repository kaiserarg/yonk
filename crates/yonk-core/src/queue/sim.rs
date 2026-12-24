//! Simulation tests: the queue engine against a fake PR stream and a fake
//! Git/CI. The fake records every candidate it built and tested and checks,
//! on every landing, that the exact commit landing was built on the current
//! main and passed its tests; that no batch holds two overlapping PRs; and,
//! at the end, that no broken PR or broken combination is on main and every
//! clean PR landed.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::Duration;

use super::engine::{
    apply, batch, step, step_holding, step_reported, step_with, Backend, BrokenMain, Build, Entry,
    Event, Flaky, MainWatch, Options, Outcome, Progress, State, Step, Touch, Verdict,
};
use super::error::{bail, Result};
use crate::failure::{Report, Stage};

/// Deterministic xorshift, so failures replay from the seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// What the fake CI knows about the PRs.
#[derive(Default)]
struct World {
    /// PRs whose tests fail on their own, by head.
    bad: BTreeSet<String>,
    /// Heads that pass alone but fail together (a semantic conflict).
    clash: Vec<(String, String)>,
    /// Heads whose merge conflicts textually when both are in.
    conflict: Vec<(String, String)>,
    /// Main fails its own tests until this head is in it.
    repair: Option<String>,
}

impl World {
    fn passes(&self, heads: &BTreeSet<String>) -> bool {
        self.repair.as_ref().is_none_or(|r| heads.contains(r))
            && heads.iter().all(|h| !self.bad.contains(h))
            && !self
                .clash
                .iter()
                .any(|(a, b)| heads.contains(a) && heads.contains(b))
    }
    fn conflicts(&self, heads: &BTreeSet<String>) -> bool {
        self.conflict
            .iter()
            .any(|(a, b)| heads.contains(a) && heads.contains(b))
    }
}

/// A fake Git + CI. A commit is the set of PR heads it contains.
struct Fake {
    world: World,
    commits: HashMap<String, BTreeSet<String>>,
    main: String,
    /// Candidate -> (the tip it was built on, the batch's touches).
    built: HashMap<String, String>,
    /// (tip, candidate) pairs whose tests passed.
    passed: BTreeSet<(String, String)>,
    /// Percent chance that someone pushes to main between test and land.
    interference: u64,
    rng: Rng,
    landings: usize,
    main_moves: usize,
    tests_run: usize,
    main_tests: usize,
}

impl Fake {
    fn new(world: World, seed: u64, interference: u64) -> Fake {
        let mut commits = HashMap::new();
        commits.insert("c0".to_string(), BTreeSet::new());
        Fake {
            world,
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
        }
    }

    fn new_commit(&mut self, heads: BTreeSet<String>) -> String {
        let id = format!("c{}", self.commits.len());
        self.commits.insert(id.clone(), heads);
        id
    }

    fn main_heads(&self) -> &BTreeSet<String> {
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
        self.main = candidate.to_string();
        self.landings += 1;
        Ok(true)
    }
}

/// A random PR stream run to completion. Returns the fake for inspection.
fn simulate(seed: u64) -> (Fake, State, Vec<Entry>) {
    simulate_with(seed, None, step)
}

/// [`simulate`] with this stepper, and this interference instead of a random
/// one.
fn simulate_with(
    seed: u64,
    interference: Option<u64>,
    mut step: impl FnMut(&mut State, &mut dyn Backend, usize) -> Result<Step>,
) -> (Fake, State, Vec<Entry>) {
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
    let mut fake = Fake::new(world, seed, interference);
    let mut state = State::default();
    let max_batch = 1 + rng.below(8) as usize;

    // PRs arrive a few at a time between steps.
    let mut pending = prs.clone().into_iter();
    let mut idle_steps = 0;
    for _ in 0..10_000 {
        for _ in 0..rng.below(3) {
            if let Some(e) = pending.next() {
                state.enqueue(e);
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
fn queued(n: u64) -> State {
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
                reason: "first".into()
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
fn drain(state: &mut State, fake: &mut Fake, watch: &mut MainWatch) -> Vec<String> {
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
