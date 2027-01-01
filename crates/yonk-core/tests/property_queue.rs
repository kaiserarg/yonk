//! The merge queue engine lands only batches that passed, in order, whatever
//! fails: random queues, changed between and during runs, are driven through
//! [`engine::step`] and [`engine::apply`] against a fake Git and CI.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::queue::{
    engine::{self, Backend, Build, Entry, Event, State, Step, Touch, Verdict, LOG_LIMIT},
    state::{from_json, to_text},
    Error, Result as QueueResult,
};

/// 256 cases of both properties take about a second in a debug build.
fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

type Heads = BTreeSet<String>;

/// Which heads can't land, alone or together.
#[derive(Debug, Clone, Default)]
struct Rules {
    /// Tests fail whenever this head is in.
    bad: Heads,
    /// The head can't be built at all.
    reject: Heads,
    /// Tests fail when the whole set is in.
    clash: Vec<Heads>,
    /// The merge conflicts when the whole set is in.
    conflict: Vec<Heads>,
}

impl Rules {
    fn conflict(&self, heads: &Heads) -> Option<String> {
        let set = self.conflict.iter().find(|s| s.is_subset(heads))?;
        Some(format!("conflict {set:?}"))
    }

    fn red(&self, heads: &Heads) -> Option<String> {
        if let Some(h) = heads.iter().find(|h| self.bad.contains(*h)) {
            return Some(format!("bad {h}"));
        }
        let set = self.clash.iter().find(|s| s.is_subset(heads))?;
        Some(format!("clash {set:?}"))
    }

    /// Why `head` can't land on a main that holds `main`.
    fn refuses(&self, main: &Heads, head: &str) -> Option<String> {
        if self.reject.contains(head) {
            return Some(format!("reject {head}"));
        }
        let mut heads = main.clone();
        heads.insert(head.to_string());
        self.conflict(&heads).or_else(|| self.red(&heads))
    }
}

/// One call of [`Backend::build`] and what came of it.
#[derive(Debug, Clone, PartialEq)]
struct Run {
    tip: String,
    batch: Vec<(u64, String)>,
    candidate: Option<String>,
    passed: bool,
}

/// A fake Git and CI. A commit is the set of heads it contains.
struct Fake<'a> {
    rules: &'a Rules,
    commits: HashMap<String, Heads>,
    main: String,
    journal: Vec<Run>,
    /// Someone else pushes to main just before the next landing.
    moved: bool,
    /// The next test run crashes.
    crash: bool,
    main_moves: usize,
    crashes: usize,
}

impl<'a> Fake<'a> {
    fn new(rules: &'a Rules) -> Fake<'a> {
        Fake {
            rules,
            commits: HashMap::from([("c0".to_string(), Heads::new())]),
            main: "c0".into(),
            journal: Vec::new(),
            moved: false,
            crash: false,
            main_moves: 0,
            crashes: 0,
        }
    }

    fn commit(&mut self, heads: Heads) -> String {
        let id = format!("c{}", self.commits.len());
        self.commits.insert(id.clone(), heads);
        id
    }

    fn main_heads(&self) -> &Heads {
        &self.commits[&self.main]
    }
}

impl Backend for Fake<'_> {
    fn tip(&mut self) -> QueueResult<String> {
        Ok(self.main.clone())
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> QueueResult<Build> {
        self.journal.push(Run {
            tip: tip.to_string(),
            batch: batch.iter().map(|e| (e.pr, e.head.clone())).collect(),
            candidate: None,
            passed: false,
        });
        if let Some(e) = batch.iter().find(|e| self.rules.reject.contains(&e.head)) {
            return Ok(Build::Reject {
                pr: e.pr,
                reason: format!("reject {}", e.head),
            });
        }
        let mut heads = self.commits[tip].clone();
        heads.extend(batch.iter().map(|e| e.head.clone()));
        if let Some(reason) = self.rules.conflict(&heads) {
            return Ok(Build::Conflict(reason));
        }
        let candidate = self.commit(heads);
        self.journal.last_mut().unwrap().candidate = Some(candidate.clone());
        Ok(Build::Merged(candidate))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> QueueResult<Verdict> {
        let run = self.journal.last_mut().unwrap();
        assert_eq!(run.tip, tip);
        assert_eq!(run.candidate.as_deref(), Some(candidate));
        assert_eq!(run.batch.len(), batch.len());
        if std::mem::take(&mut self.crash) {
            self.crashes += 1;
            return Err(Error::other("crash"));
        }
        Ok(match self.rules.red(&self.commits[candidate]) {
            Some(reason) => Verdict::Fail(reason),
            None => {
                run.passed = true;
                Verdict::Pass
            }
        })
    }

    fn land(&mut self, tip: &str, candidate: &str) -> QueueResult<bool> {
        // Whatever the queue looks like, only the commit just tested may land.
        let run = self.journal.last().expect("landing without a run");
        assert!(run.passed, "landing a run that did not pass: {run:?}");
        assert_eq!(run.candidate.as_deref(), Some(candidate));
        assert_eq!(run.tip, tip);
        if std::mem::take(&mut self.moved) {
            let heads = self.main_heads().clone();
            self.main = self.commit(heads);
            self.main_moves += 1;
        }
        if self.main != tip {
            return Ok(false);
        }
        self.main = candidate.to_string();
        Ok(true)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Flaw {
    None,
    Bad,
    Reject,
}

#[derive(Debug, Clone)]
struct Spec {
    touches: Vec<Touch>,
    flaw: Flaw,
}

/// A change to the queue. Indexes are taken modulo the queue's length.
#[derive(Debug, Clone)]
enum Op {
    Add(Spec),
    /// A new push to a queued PR.
    Update(usize, Spec),
    /// The same head enqueued again.
    Requeue(usize),
    Remove(usize),
}

/// One step of the engine and what happens around it.
#[derive(Debug, Clone, Default)]
struct Tick {
    before: Vec<Op>,
    /// Changes made by other processes while the batch is running.
    during: Vec<Op>,
    moved: bool,
    crash: bool,
}

#[derive(Debug, Clone)]
struct Case {
    initial: Vec<Spec>,
    ticks: Vec<Tick>,
    max_batch: usize,
    /// Serial numbers (order of enqueueing, from 0) that fail only together.
    clash: Vec<BTreeSet<usize>>,
    conflict: Vec<BTreeSet<usize>>,
}

fn touch(path: &str, entity: Option<&str>) -> Touch {
    Touch {
        path: path.into(),
        entity: entity.map(str::to_string),
    }
}

fn touches() -> impl Strategy<Value = Vec<Touch>> {
    let one = (
        prop::sample::select(vec!["a.ts", "b.ts", "c.py", "d.go"]),
        prop::sample::select(vec![None, Some("f"), Some("g")]),
    )
        .prop_map(|(path, entity)| touch(path, entity));
    prop::collection::vec(one, 0..=2)
}

fn spec() -> impl Strategy<Value = Spec> {
    let flaw = prop_oneof![8 => Just(Flaw::None), 1 => Just(Flaw::Bad), 1 => Just(Flaw::Reject)];
    (touches(), flaw).prop_map(|(touches, flaw)| Spec { touches, flaw })
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        2 => spec().prop_map(Op::Add),
        3 => (0usize..8, spec()).prop_map(|(i, s)| Op::Update(i, s)),
        1 => (0usize..8).prop_map(Op::Requeue),
        1 => (0usize..8).prop_map(Op::Remove),
    ]
}

fn tick() -> impl Strategy<Value = Tick> {
    (
        prop::collection::vec(op(), 0..=2),
        prop::collection::vec(op(), 0..=2),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.1),
    )
        .prop_map(|(before, during, moved, crash)| Tick {
            before,
            during,
            moved,
            crash,
        })
}

fn max_batch() -> impl Strategy<Value = usize> {
    prop_oneof![10 => 1usize..=8, 1 => Just(0), 2 => Just(usize::MAX)]
}

fn case() -> impl Strategy<Value = Case> {
    let together = || prop::collection::vec(prop::collection::btree_set(0usize..10, 2..=3), 0..=4);
    (
        prop::collection::vec(spec(), 1..=8),
        prop::collection::vec(tick(), 0..=6),
        max_batch(),
        together(),
        together(),
    )
        .prop_map(|(initial, ticks, max_batch, clash, conflict)| Case {
            initial,
            ticks,
            max_batch,
            clash,
            conflict,
        })
}

fn head(serial: usize) -> String {
    format!("h{serial}")
}

/// Every spec of the case in the order it would be enqueued. An `Update` that
/// finds an empty queue keeps its serial, so the rules don't depend on the run.
fn rules(case: &Case) -> Rules {
    let ops = case
        .ticks
        .iter()
        .flat_map(|t| t.before.iter().chain(&t.during));
    let specs = case.initial.iter().chain(ops.filter_map(|op| match op {
        Op::Add(s) | Op::Update(_, s) => Some(s),
        Op::Requeue(_) | Op::Remove(_) => None,
    }));
    let mut rules = Rules::default();
    for (serial, spec) in specs.enumerate() {
        match spec.flaw {
            Flaw::None => false,
            Flaw::Bad => rules.bad.insert(head(serial)),
            Flaw::Reject => rules.reject.insert(head(serial)),
        };
    }
    let named = |sets: &[BTreeSet<usize>]| -> Vec<Heads> {
        sets.iter()
            .map(|s| s.iter().map(|&n| head(n)).collect())
            .collect()
    };
    rules.clash = named(&case.clash);
    rules.conflict = named(&case.conflict);
    rules
}

/// Applies ops to a queue and remembers every head that was in it.
#[derive(Default)]
struct Client {
    serial: usize,
    prs: u64,
    /// Every head ever queued -> it was removed or replaced by the client.
    withdrawn: BTreeMap<String, bool>,
}

impl Client {
    fn entry(&mut self, pr: u64, spec: &Spec) -> Entry {
        let entry = Entry {
            pr,
            head: head(self.serial - 1),
            touches: spec.touches.clone(),
        };
        self.withdrawn.insert(entry.head.clone(), false);
        entry
    }

    fn add(&mut self, state: &mut State, spec: &Spec) {
        self.serial += 1;
        self.prs += 1;
        let entry = self.entry(self.prs, spec);
        state.enqueue(entry);
    }

    /// Returns the PR that got a new head, if any.
    fn run(&mut self, state: &mut State, op: &Op) -> Option<u64> {
        let pick = |i: usize| {
            let n = state.entries.len();
            (n > 0).then(|| state.entries[i % n].clone())
        };
        match op {
            Op::Add(spec) => self.add(state, spec),
            Op::Update(i, spec) => {
                self.serial += 1;
                let old = pick(*i)?;
                self.withdrawn.insert(old.head, true);
                let entry = self.entry(old.pr, spec);
                state.enqueue(entry);
                return Some(old.pr);
            }
            Op::Requeue(i) => {
                let old = pick(*i)?;
                state.enqueue(old);
            }
            Op::Remove(i) => {
                let old = pick(*i)?;
                assert!(state.remove(old.pr));
                self.withdrawn.insert(old.head, true);
            }
        }
        None
    }
}

/// PRs that overlap an entry queued before them.
fn blocked(state: &State) -> BTreeSet<u64> {
    let entries = &state.entries;
    (0..entries.len())
        .filter(|&i| entries[..i].iter().any(|e| e.overlaps(&entries[i])))
        .map(|i| entries[i].pr)
        .collect()
}

fn reload(state: &mut State, wanted: bool) {
    if wanted {
        let read = from_json(&to_text(state).unwrap()).unwrap();
        assert_eq!(&read, state, "state changed by writing and reading it");
        *state = read;
    }
}

/// What the 256 default cases must reach, at most half of what each of 40
/// seeds did. `config` never runs fewer cases.
const FLOORS: [(&str, u32); 12] = [
    ("landed batches of two or more", 110),
    ("splits", 100),
    ("ejected: bad", 50),
    ("ejected: reject", 60),
    ("ejected: clash", 15),
    ("ejected: conflict", 20),
    ("main moves", 20),
    ("crashes", 20),
    ("steps that held an entry back", 300),
    ("splits of a batch with a PR updated meanwhile", 10),
    ("steps with a split member behind an earlier entry", 5),
    ("landings with a PR updated meanwhile", 25),
];
const BIG_LANDING: usize = 0;
const SPLITS: usize = 1;
const EJECTED: [(&str, usize); 4] = [("bad", 2), ("reject", 3), ("clash", 4), ("conflict", 5)];
const MAIN_MOVES: usize = 6;
const CRASHES: usize = 7;
const HELD_BACK: usize = 8;
const SPLIT_UPDATED: usize = 9;
const SPLIT_BLOCKED: usize = 10;
const LANDED_UPDATED: usize = 11;

/// Everything a run of a case did, to compare two runs.
#[derive(Debug, PartialEq)]
struct Trace {
    /// The outcome of each step (an error's text if it failed).
    outcomes: Vec<Result<Step, String>>,
    states: Vec<State>,
    journal: Vec<Run>,
    seen: [u32; FLOORS.len()],
}

/// Run `case` to the end and check every step. With `reloading`, the state is
/// written and read back wherever another process could pick it up.
fn run_case(case: &Case, reloading: bool) -> Trace {
    let rules = rules(case);
    let mut fake = Fake::new(&rules);
    let mut client = Client::default();
    let mut state = State::default();
    let mut seen = [0u32; FLOORS.len()];
    let (mut outcomes, mut states) = (Vec::new(), Vec::new());
    let (mut landed, mut ejected) = (Heads::new(), Heads::new());
    let mut log = Vec::new();

    for spec in &case.initial {
        client.add(&mut state, spec);
    }
    let ops: usize = case
        .ticks
        .iter()
        .map(|t| t.before.len() + t.during.len())
        .sum();
    // Weigh an entry outside `splits` 2 and a split of k PRs 2k - 1. A run
    // that ejects, splits or lands lowers the sum by at least 1: a failed
    // fresh batch of k goes from 2k to 2k - 2, and a failed split of k from
    // 2k - 1 to 2k - 2, also when some of its PRs were held back (they fall
    // out of the split and weigh 2 again). An op adds at most 2, and one made
    // during a run can also waste that run, by replacing the PR it was about.
    // The only other runs are those a main move or a crash wasted.
    let bound = 2 * case.initial.len() + 3 * ops;

    let quiet = Tick::default();
    let mut ticks = case.ticks.iter();
    loop {
        let scheduled = ticks.next();
        let tick = scheduled.unwrap_or(&quiet);
        for op in &tick.before {
            client.run(&mut state, op);
        }
        reload(&mut state, reloading);

        let held = blocked(&state);
        let queued: BTreeMap<u64, String> = state
            .entries
            .iter()
            .map(|e| (e.pr, e.head.clone()))
            .collect();
        seen[HELD_BACK] += u32::from(!held.is_empty());
        seen[SPLIT_BLOCKED] += u32::from(state.splits.iter().flatten().any(|p| held.contains(p)));
        let main = fake.main.clone();
        let main_heads = fake.main_heads().clone();
        let runs = fake.journal.len();
        (fake.moved, fake.crash) = (tick.moved, tick.crash);
        let mut stepped = state.clone();
        let outcome = engine::step(&mut stepped, &mut fake, case.max_batch);
        (fake.moved, fake.crash) = (false, false);

        // At most one run per step, of heads queued right now, none of them
        // overlapping an entry ahead of it.
        assert!(fake.journal.len() <= runs + 1);
        let run = fake.journal.get(runs).cloned();
        if let Some(run) = &run {
            assert_eq!(run.tip, main);
            assert!(!run.batch.is_empty());
            let prs: BTreeSet<u64> = run.batch.iter().map(|b| b.0).collect();
            assert_eq!(prs.len(), run.batch.len(), "a PR twice in {run:?}");
            for (pr, head) in &run.batch {
                assert_eq!(queued.get(pr), Some(head), "stale head in {run:?}");
                assert!(
                    !held.contains(pr),
                    "#{pr} jumped the queue: {run:?} {state:?}"
                );
            }
        } else {
            assert!(matches!(outcome, Ok(Step::Idle)));
        }
        let limit = bound + fake.main_moves + fake.crashes;
        assert!(fake.journal.len() <= limit, "more than {limit} runs");

        let mut updated = BTreeSet::new();
        for op in &tick.during {
            updated.extend(client.run(&mut state, op));
        }
        reload(&mut state, reloading);

        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(e) => {
                assert_eq!(e.to_string(), "crash");
                assert_eq!(fake.main, main, "main moved on an error");
                if tick.during.is_empty() {
                    assert_eq!(stepped, state, "an error changed the state");
                }
                outcomes.push(Err(e.to_string()));
                states.push(state.clone());
                continue;
            }
        };
        let live: Heads = state.entries.iter().map(|e| e.head.clone()).collect();
        engine::apply(&mut state, &outcome);
        if tick.during.is_empty() {
            assert_eq!(stepped, state, "step and apply disagree");
        }
        reload(&mut state, reloading);

        let hit = |run: &Run| run.batch.iter().any(|(pr, _)| updated.contains(pr));
        match &outcome {
            Step::Idle => {
                assert!(queued.is_empty(), "idle with {queued:?} queued");
                assert_eq!(fake.main, main);
            }
            Step::MainMoved => {
                assert!(tick.moved);
                assert_eq!(fake.main_heads(), &main_heads);
            }
            Step::Landed { prs, commit, base } => {
                let run = run.expect("landed without a run");
                assert!(run.passed, "landed without a pass: {run:?}");
                assert_eq!(&run.batch, prs);
                assert_eq!((&run.tip, base), (&main, &main));
                assert_eq!(run.candidate.as_ref(), Some(commit));
                assert_eq!(&fake.main, commit);
                let mut want = main_heads;
                for (_, head) in prs {
                    assert!(landed.insert(head.clone()), "{head} landed twice");
                    want.insert(head.clone());
                }
                assert_eq!(fake.main_heads(), &want);
                log.push(Event::Landed {
                    prs: prs.iter().map(|p| p.0).collect(),
                    commit: commit.clone(),
                    base: base.clone(),
                    yonk_version: Some(yonk_core::queue::VERSION.to_string()),
                });
                seen[BIG_LANDING] += u32::from(prs.len() >= 2);
                seen[LANDED_UPDATED] += u32::from(hit(&run));
            }
            Step::Ejected { pr, head, reason } => {
                assert_eq!(fake.main, main);
                assert_eq!(queued.get(pr), Some(head));
                assert_eq!(rules.refuses(&main_heads, head).as_ref(), Some(reason));
                if live.contains(head) {
                    assert!(ejected.insert(head.clone()), "{head} ejected twice");
                    log.push(Event::Ejected {
                        pr: *pr,
                        reason: reason.clone(),
                    });
                    let cause = reason.split(' ').next().unwrap();
                    let (_, i) = EJECTED.iter().find(|(c, _)| *c == cause).unwrap();
                    seen[*i] += 1;
                }
            }
            Step::Split { left, right, .. } => {
                let run = run.expect("split without a run");
                assert_eq!(fake.main, main);
                assert!(!run.passed && !left.is_empty() && !right.is_empty());
                let batch: Vec<u64> = run.batch.iter().map(|b| b.0).collect();
                assert_eq!([&left[..], &right[..]].concat(), batch);
                seen[SPLITS] += 1;
                seen[SPLIT_UPDATED] += u32::from(hit(&run));
            }
        }
        let idle = outcome == Step::Idle;
        outcomes.push(Ok(outcome));
        states.push(state.clone());
        if idle && scheduled.is_none() {
            break;
        }
    }

    assert!(state.entries.is_empty() && state.splits.is_empty());
    assert!(log.len() < LOG_LIMIT, "the log no longer holds every event");
    assert_eq!(state.log, log);
    for (head, withdrawn) in &client.withdrawn {
        let fates = u32::from(landed.contains(head)) + u32::from(ejected.contains(head));
        if *withdrawn {
            assert!(!ejected.contains(head), "{head} was ejected and withdrawn");
        } else {
            assert_eq!(fates, 1, "{head} was lost, or landed and was ejected");
        }
    }
    assert_eq!(fake.main_heads(), &landed);
    assert_eq!(rules.conflict(&landed).or_else(|| rules.red(&landed)), None);
    seen[MAIN_MOVES] = fake.main_moves as u32;
    seen[CRASHES] = fake.crashes as u32;
    Trace {
        outcomes,
        states,
        journal: fake.journal,
        seen,
    }
}

fn check_floors(floors: &[(&str, u32)], counts: &[u32]) {
    for ((what, floor), count) in floors.iter().zip(counts) {
        println!("{what}: {count}");
        assert!(count >= floor, "{what}: only {count}, want {floor}");
    }
}

#[test]
fn only_passing_batches_land_and_nothing_is_lost() {
    let counts = RefCell::new([0u32; FLOORS.len()]);
    TestRunner::new(config())
        .run(&case(), |case| {
            let trace = run_case(&case, false);
            prop_assert_eq!(&trace, &run_case(&case, true), "reloading changed the run");
            for (count, seen) in counts.borrow_mut().iter_mut().zip(trace.seen) {
                *count += seen;
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    check_floors(&FLOORS, &*counts.borrow());
}

fn plain(touches: &[&str]) -> Spec {
    Spec {
        touches: touches.iter().map(|p| touch(p, None)).collect(),
        flaw: Flaw::None,
    }
}

/// The PRs of every run of a case where all of `initial` clash and `during`
/// happens while the first batch, which holds them all, is running.
fn runs_after(initial: Vec<Spec>, during: Vec<Op>) -> Vec<Vec<u64>> {
    let case = Case {
        clash: vec![(0..initial.len()).collect()],
        initial,
        ticks: vec![Tick {
            during,
            ..Tick::default()
        }],
        max_batch: 8,
        conflict: vec![],
    };
    let trace = run_case(&case, false);
    assert_eq!(trace, run_case(&case, true));
    let prs = |run: &Run| run.batch.iter().map(|b| b.0).collect();
    trace.journal.iter().map(prs).collect()
}

/// PR 1 gets a push that overlaps PR 2 while both run, so it is behind PR 2
/// now. The failed batch's left half, PR 1, used to run first all the same.
#[test]
fn a_pr_updated_during_a_failing_run_waits_for_the_one_it_now_overlaps() {
    let during = vec![Op::Update(0, plain(&["b.ts"]))];
    let runs = runs_after(vec![plain(&["a.ts"]), plain(&["b.ts"])], during);
    assert_eq!(runs, [vec![1, 2], vec![2], vec![1]]);
}

/// PR 2 gets a push that overlaps PR 3 while they run. Both are in the failed
/// batch's right half, and used to share the next batch.
#[test]
fn a_split_never_holds_two_overlapping_prs() {
    let initial = vec![plain(&["a.ts"]), plain(&["b.ts"]), plain(&["c.py"])];
    let runs = runs_after(initial, vec![Op::Update(1, plain(&["c.py"]))]);
    assert_eq!(runs, [vec![1, 2, 3], vec![1], vec![3], vec![2]]);
}

/// States no queue would write: repeated PRs, splits that name unknown PRs,
/// repeat one or are empty, and any string or number.
fn wild_state() -> impl Strategy<Value = State> {
    let pr = || prop_oneof![8 => 0u64..6, 1 => Just(u64::MAX), 1 => any::<u64>()];
    let text = || prop_oneof![4 => (0usize..8).prop_map(head), 1 => any::<String>()];
    let wild_touch = (any::<String>(), prop::option::of(any::<String>()))
        .prop_map(|(path, entity)| Touch { path, entity });
    let entry = (
        pr(),
        text(),
        prop_oneof![4 => touches(), 1 => prop::collection::vec(wild_touch, 0..3)],
    )
        .prop_map(|(pr, head, touches)| Entry { pr, head, touches });
    let event = prop_oneof![
        (prop::collection::vec(pr(), 0..3), text(), text())
            .prop_map(|(prs, commit, base)| Event::Landed { prs, commit, base, yonk_version: None }),
        (pr(), text()).prop_map(|(pr, reason)| Event::Ejected { pr, reason }),
    ];
    (
        prop::collection::vec(entry, 0..8),
        prop::collection::vec(prop::collection::vec(pr(), 0..5), 0..4),
        prop::collection::vec(event, 0..3),
    )
        .prop_map(|(entries, splits, log)| State {
            entries,
            splits,
            log,
            urgent: Vec::new(),
            titles: Default::default(),
            actors: Default::default(),
        })
}

fn wild_rules() -> impl Strategy<Value = Rules> {
    let heads = |size| prop::collection::btree_set((0usize..8).prop_map(head), size);
    (
        heads(0..=2),
        heads(0..=1),
        prop::collection::vec(heads(2..=3), 0..=2),
        prop::collection::vec(heads(2..=3), 0..=2),
    )
        .prop_map(|(bad, reject, clash, conflict)| Rules {
            bad,
            reject,
            clash,
            conflict,
        })
}

/// Round-trip `state`, then run it until it is empty. The fake checks that
/// only the candidate it just passed lands. Returns the number of runs.
fn drain(mut state: State, rules: &Rules, max_batch: usize) -> usize {
    reload(&mut state, true);
    let items: usize = state.splits.iter().map(Vec::len).sum();
    let limit = 4 * (state.entries.len() + items) + 4;
    let mut fake = Fake::new(rules);
    while engine::step(&mut state, &mut fake, max_batch).unwrap() != Step::Idle {
        assert!(fake.journal.len() <= limit, "more than {limit} runs");
        reload(&mut state, true);
    }
    assert!(state.entries.is_empty() && state.splits.is_empty());
    let main = fake.main_heads();
    assert_eq!(rules.conflict(main).or_else(|| rules.red(main)), None);
    fake.journal.len()
}

#[test]
fn truncated_and_garbage_states_never_panic() {
    let (cut, parsed, runs) = (Cell::new(0u32), Cell::new(0u32), Cell::new(0u32));
    let junk = prop_oneof![
        4 => prop::sample::select(vec!['{', '}', '[', ']', '"', ',', ':', '\\', '-', '.']),
        4 => prop::char::range('0', '9'),
        2 => any::<char>(),
    ];
    // Where, how many characters go, and what comes in their place.
    let splice = (
        any::<prop::sample::Index>(),
        0usize..3,
        prop::collection::vec(junk, 0..3),
    );
    let strategy = (
        wild_state(),
        wild_rules(),
        max_batch(),
        any::<prop::sample::Index>(),
        prop::collection::vec(prop::collection::vec(splice, 1..3), 8),
    );
    TestRunner::new(config())
        .run(&strategy, |(state, rules, max_batch, at, garbled)| {
            let text = to_text(&state).unwrap();
            let chars: Vec<char> = text.chars().collect();
            let kept: String = chars[..at.index(chars.len())].iter().collect();
            if kept.len() + 1 == text.len() {
                prop_assert_eq!(&from_json(&kept).unwrap(), &state);
            } else {
                prop_assert!(from_json(&kept).is_err(), "parsed {:?}", kept);
                cut.set(cut.get() + 1);
            }
            for splices in garbled {
                let mut chars = chars.clone();
                for (at, gone, new) in splices {
                    let from = at.index(chars.len());
                    let to = (from + gone).min(chars.len());
                    chars.splice(from..to, new);
                }
                if let Ok(state) = from_json(&chars.iter().collect::<String>()) {
                    parsed.set(parsed.get() + 1);
                    drain(state, &rules, max_batch);
                }
            }
            runs.set(runs.get() + drain(state, &rules, max_batch) as u32);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let floors = [
        ("truncated states refused", 200),
        ("garbled states that still parse", 220),
        ("runs of wild states", 260),
    ];
    check_floors(&floors, &[cut.get(), parsed.get(), runs.get()]);
}
