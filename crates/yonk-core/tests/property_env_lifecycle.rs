//! Hook planning never destroys a live environment, never loses track of what
//! exists, and settles after one run without failures. The runtime is in
//! memory; what must survive is worked out from the snapshot alone.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::env::{
    compose::{project_name, PortRegistry},
    lifecycle::{
        hook_block, install_hook, parse_post_checkout, plan_actions, reconcile, Action, EnvRecord,
        EnvState, GitSnapshot, HookEvent, LifecycleError, Runtime, Worktree,
    },
    postgres::database_name,
};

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

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit(&self, name: &'static str) {
        *self.0.borrow_mut().entry(name).or_default() += 1;
    }

    fn at_least(&self, floor: usize, names: &[&str]) {
        let counts = self.0.borrow();
        for name in names {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

const REPO: &str = "app";
const CLONE: &str = "/src/app/.git";
const BRANCHES: [&str; 4] = ["topic", "feat/a", "feat-a", "修正"];
const FOREIGN: &str = "other-project";
const ORPHAN: &str = "yonk-orphan-00000000";

fn key(branch: &str) -> String {
    format!("{CLONE}#{branch}")
}

fn record(branch: &str, worktree: PathBuf, base: &str) -> EnvRecord {
    let env_key = key(branch);
    EnvRecord {
        branch: branch.into(),
        worktree,
        base: base.into(),
        project: project_name(REPO, branch, CLONE),
        databases: vec![database_name(&env_key)],
        env_key,
    }
}

/// How one runtime call goes. A failure strikes before or after the database
/// work; the project is left behind either way.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    Works,
    FailsEarly,
    FailsLate,
}

fn outcomes() -> impl Strategy<Value = Vec<Outcome>> {
    use Outcome::*;
    let one = prop_oneof![3 => Just(Works), 1 => Just(FailsEarly), 1 => Just(FailsLate)];
    let broken = prop_oneof![Just(FailsEarly), Just(FailsLate)];
    prop_oneof![
        3 => Just(vec![]),
        3 => prop::collection::vec(one, 1..8),
        2 => prop::collection::vec(broken, 1..12),
    ]
}

#[derive(Debug)]
struct Call {
    create: bool,
    ok: bool,
    /// The project was already there when the call was made.
    existed: bool,
    record: EnvRecord,
}

#[derive(Default)]
struct Memory {
    projects: BTreeSet<String>,
    databases: BTreeSet<String>,
    outcomes: VecDeque<Outcome>,
    list_fails: bool,
    calls: Vec<Call>,
}

impl Memory {
    fn call(&mut self, create: bool, r: &EnvRecord) -> Outcome {
        let outcome = self.outcomes.pop_front().unwrap_or(Outcome::Works);
        self.calls.push(Call {
            create,
            ok: outcome == Outcome::Works,
            existed: self.projects.contains(&r.project),
            record: r.clone(),
        });
        outcome
    }
}

fn verdict(outcome: Outcome) -> Result<(), LifecycleError> {
    match outcome {
        Outcome::Works => Ok(()),
        _ => Err(LifecycleError::Runtime("injected".into())),
    }
}

impl Runtime for Memory {
    fn create(&mut self, r: &EnvRecord) -> Result<(), LifecycleError> {
        let outcome = self.call(true, r);
        self.projects.insert(r.project.clone());
        if outcome != Outcome::FailsEarly {
            self.databases.extend(r.databases.iter().cloned());
        }
        verdict(outcome)
    }

    fn destroy(&mut self, r: &EnvRecord) -> Result<(), LifecycleError> {
        let outcome = self.call(false, r);
        if outcome != Outcome::FailsEarly {
            for db in &r.databases {
                self.databases.remove(db);
            }
        }
        if outcome == Outcome::Works {
            self.projects.remove(&r.project);
        }
        verdict(outcome)
    }

    fn list_projects(&self) -> Result<Vec<String>, LifecycleError> {
        if self.list_fails {
            return Err(LifecycleError::Runtime("injected".into()));
        }
        Ok(self.projects.iter().cloned().collect())
    }
}

/// The tip at which `branch` is checked out and up to date, if it is.
fn active_tip<'a>(git: &'a GitSnapshot, branch: &str) -> Option<&'a str> {
    let tip = git.branch_tips.get(branch)?;
    git.worktrees
        .iter()
        .any(|w| w.branch.as_deref() == Some(branch) && w.tip == *tip)
        .then_some(tip)
}

/// The environments that must survive: their branch still exists and is
/// checked out in the same worktree, they aren't pending cleanup, and the
/// branch is not known to be merged. Tips that disagree mean that a commit
/// landed while the snapshot was taken, so nothing is known about the merge.
fn protected(state: &EnvState, git: &GitSnapshot, counts: &Counts) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for (key, r) in &state.envs {
        let here = |w: &&Worktree| w.path == r.worktree && w.branch.as_ref() == Some(&r.branch);
        let (Some(w), Some(tip)) = (
            git.worktrees.iter().find(here),
            git.branch_tips.get(&r.branch),
        ) else {
            continue;
        };
        let raced = w.tip != *tip;
        let merged = git.merged_into_target.contains(&r.branch) && w.tip != r.base;
        if state.pending_cleanup.contains(key) || (merged && !raced) {
            continue;
        }
        counts.hit("protected");
        if raced {
            counts.hit("race");
        }
        let same_branch = |w: &&Worktree| w.branch.as_ref() == Some(&r.branch);
        if git.worktrees.iter().filter(same_branch).count() > 1 {
            counts.hit("duplicate");
        }
        keys.insert(key.clone());
    }
    keys
}

struct World {
    state: EnvState,
    ports: PortRegistry,
    rt: Memory,
    /// Environments torn down after a merge, with the tip they were at.
    dormant: BTreeMap<String, String>,
}

impl World {
    fn new(state: EnvState) -> Self {
        let mut rt = Memory::default();
        rt.projects.insert(FOREIGN.into());
        let mut ports = PortRegistry::default();
        for (key, r) in &state.envs {
            rt.projects.insert(r.project.clone());
            rt.databases.extend(r.databases.iter().cloned());
            ports.envs.insert(key.clone(), vec![]);
        }
        World {
            dormant: state.retired.clone(),
            state,
            ports,
            rt,
        }
    }

    /// Run `reconcile` once and check everything that must hold after it.
    fn run(
        &mut self,
        git: &GitSnapshot,
        outcomes: Vec<Outcome>,
        list_fails: bool,
        counts: &Counts,
    ) -> Result<(), TestCaseError> {
        let protected = protected(&self.state, git, counts);
        for action in plan_actions(&self.state, git) {
            if let Action::Destroy(key) = action {
                prop_assert!(!protected.contains(&key), "plan destroys live {}", key);
            }
        }
        let known = |k: &&String| self.state.envs.contains_key(*k);
        let (retrying, stale): (BTreeSet<String>, BTreeSet<String>) = {
            let pending = &self.state.pending_cleanup;
            (
                pending.iter().filter(known).cloned().collect(),
                pending.iter().filter(|k| !known(k)).cloned().collect(),
            )
        };

        self.rt.calls.clear();
        self.rt.outcomes = outcomes.into();
        self.rt.list_fails = list_fails;
        let result = reconcile(&mut self.state, &mut self.ports, git, &mut self.rt);
        prop_assert_eq!(result.is_err(), list_fails);

        self.dormant.retain(|key, tip| {
            BRANCHES
                .iter()
                .any(|b| *key == self::key(b) && active_tip(git, b) == Some(tip))
        });
        self.check_calls(git, &protected, &retrying, &stale, counts)?;
        self.check_state(git, counts)
    }

    fn check_calls(
        &mut self,
        git: &GitSnapshot,
        protected: &BTreeSet<String>,
        retrying: &BTreeSet<String>,
        stale: &BTreeSet<String>,
        counts: &Counts,
    ) -> Result<(), TestCaseError> {
        let mut attempted = BTreeSet::new();
        let mut failed_creates = BTreeSet::new();
        let mut destroyed = BTreeSet::new();
        for call in &self.rt.calls {
            let r = &call.record;
            let key = &r.env_key;
            if call.create {
                prop_assert!(attempted.insert(key), "{} created twice", key);
                prop_assert!(!call.existed, "{} created over a live one", key);
                prop_assert_ne!(self.dormant.get(key), Some(&r.base), "{} is retired", key);
                if stale.contains(key) {
                    counts.hit("stale pending");
                }
                if !call.ok {
                    counts.hit("failed create");
                    failed_creates.insert(key);
                    continue;
                }
                counts.hit("create");
                if destroyed.contains(key) {
                    counts.hit("replace");
                }
                continue;
            }
            if failed_creates.contains(key) {
                if !call.ok {
                    counts.hit("failed cleanup");
                }
            } else {
                prop_assert!(!protected.contains(key), "destroyed live {}", key);
                let live = self.state.envs.iter().find(|(_, e)| e.project == r.project);
                prop_assert!(
                    !live.is_some_and(|(k, _)| protected.contains(k)),
                    "swept live {}",
                    r.project
                );
                if !call.ok {
                    counts.hit("failed destroy");
                }
            }
            if !call.ok {
                // An orphan has no key; the next sweep finds it again.
                prop_assert!(
                    key.is_empty()
                        || (self.state.envs.contains_key(key)
                            && self.state.pending_cleanup.contains(key)),
                    "{} forgotten after a failed destroy",
                    key
                );
                continue;
            }
            if key.is_empty() {
                counts.hit("sweep");
                continue;
            }
            if failed_creates.contains(key) {
                continue;
            }
            counts.hit("destroy");
            destroyed.insert(key);
            if retrying.contains(key) {
                counts.hit("retry finished");
            }
            if let Some(tip) = active_tip(git, &r.branch) {
                if git.merged_into_target.contains(&r.branch) && tip != r.base {
                    counts.hit("retire");
                    self.dormant.insert(key.clone(), tip.into());
                }
            }
        }
        Ok(())
    }

    fn check_state(&mut self, git: &GitSnapshot, counts: &Counts) -> Result<(), TestCaseError> {
        let envs = &self.state.envs;
        let mut projects: BTreeSet<_> = envs.values().map(|r| r.project.clone()).collect();
        let databases: BTreeSet<_> = envs.values().flat_map(|r| r.databases.clone()).collect();
        projects.insert(FOREIGN.into());
        let clean = !self.rt.list_fails && self.rt.calls.iter().all(|c| c.ok);
        if clean {
            prop_assert_eq!(plan_actions(&self.state, git), vec![]);
            prop_assert_eq!(&self.rt.projects, &projects);
            prop_assert_eq!(&self.rt.databases, &databases);
            prop_assert!(self.state.pending_cleanup.is_empty());
            counts.hit("clean run");
        } else {
            projects.insert(ORPHAN.into());
            prop_assert!(self.rt.projects.is_subset(&projects));
            prop_assert!(self.rt.projects.contains(FOREIGN));
            prop_assert!(self.rt.databases.is_subset(&databases));
            // Only a pending record may be partly torn down.
            for (key, r) in envs {
                let whole = self.rt.projects.contains(&r.project)
                    && r.databases.iter().all(|d| self.rt.databases.contains(d));
                prop_assert!(whole || self.state.pending_cleanup.contains(key));
            }
            counts.hit("failed run");
        }
        prop_assert!(self.ports.envs.keys().all(|k| envs.contains_key(k)));
        for key in envs.keys() {
            self.ports.envs.entry(key.clone()).or_default();
        }
        Ok(())
    }
}

/// Everything about one branch, before the hook runs.
#[derive(Debug, Clone)]
struct Case {
    /// Base, worktree slot, pending cleanup.
    env: Option<(u8, u8, bool)>,
    retired: Option<u8>,
    stale_pending: bool,
    tip: Option<u8>,
    merged: bool,
    /// Slot, detached, tip that differs from the branch's.
    worktrees: Vec<(u8, bool, bool)>,
}

fn case() -> impl Strategy<Value = Case> {
    let tip = 0u8..3;
    let worktree = (
        0u8..3,
        prop::bool::weighted(0.1),
        prop::bool::weighted(0.25),
    );
    (
        prop::option::weighted(0.7, (tip.clone(), 0u8..3, prop::bool::weighted(0.2))),
        prop::option::weighted(0.3, tip.clone()),
        prop::bool::weighted(0.4),
        prop::option::weighted(0.9, tip),
        any::<bool>(),
        prop::collection::vec(worktree, 0..4),
    )
        .prop_map(
            |(env, retired, stale_pending, tip, merged, mut worktrees)| {
                let mut seen = BTreeSet::new();
                worktrees.retain(|w| seen.insert(w.0));
                Case {
                    env,
                    retired,
                    stale_pending,
                    tip,
                    merged,
                    worktrees,
                }
            },
        )
}

fn cases() -> impl Strategy<Value = Vec<Case>> {
    prop::collection::vec(case(), BRANCHES.len())
}

fn build(cases: &[Case]) -> (EnvState, GitSnapshot) {
    let mut state = EnvState::default();
    let mut git = GitSnapshot {
        repo: REPO.into(),
        clone_id: CLONE.into(),
        postgres: true,
        ..Default::default()
    };
    let tip = |t: u8| format!("t{t}");
    for (i, (branch, case)) in BRANCHES.iter().zip(cases).enumerate() {
        let path = |slot: u8| PathBuf::from(format!("/wt/{i}/{slot}"));
        if let Some((base, slot, pending)) = case.env {
            let r = record(branch, path(slot), &tip(base));
            if pending {
                state.pending_cleanup.insert(r.env_key.clone());
            }
            state.envs.insert(r.env_key.clone(), r);
        } else if case.stale_pending {
            state.pending_cleanup.insert(key(branch));
        }
        if let Some(t) = case.retired {
            state.retired.insert(key(branch), tip(t));
        }
        if let Some(t) = case.tip {
            git.branch_tips.insert(branch.to_string(), tip(t));
            if case.merged {
                git.merged_into_target.insert(branch.to_string());
            }
        }
        for &(slot, detached, differs) in &case.worktrees {
            git.worktrees.push(Worktree {
                path: path(slot),
                branch: (!detached).then(|| branch.to_string()),
                tip: match case.tip {
                    Some(t) if !differs => tip(t),
                    _ => "elsewhere".into(),
                },
            });
        }
    }
    (state, git)
}

#[test]
fn random_states() {
    let counts = Counts::default();
    let strategy = (
        cases(),
        any::<bool>(),
        outcomes(),
        prop::bool::weighted(0.15),
    );
    TestRunner::new(config())
        .run(&strategy, |(cases, orphan, outcomes, list_fails)| {
            let (state, git) = build(&cases);
            let mut world = World::new(state);
            if orphan {
                world.rt.projects.insert(ORPHAN.into());
            }
            world.run(&git, outcomes, list_fails, &counts)?;
            world.run(&git, vec![], false, &counts)
        })
        .unwrap();
    counts.at_least(
        20,
        &[
            "create",
            "destroy",
            "replace",
            "retire",
            "protected",
            "duplicate",
            "race",
            "stale pending",
            "failed create",
            "failed cleanup",
            "failed destroy",
            "retry finished",
            "sweep",
            "clean run",
            "failed run",
        ],
    );
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Add,
    ForceAdd,
    Move,
    Remove,
    Detach,
    Advance,
    Merge,
    /// A new commit that is merged before the next hook.
    Land,
    DeleteBranch,
    Race,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => Just(Op::Add),
        2 => Just(Op::ForceAdd),
        2 => Just(Op::Move),
        1 => Just(Op::Remove),
        1 => Just(Op::Detach),
        3 => Just(Op::Advance),
        2 => Just(Op::Merge),
        2 => Just(Op::Land),
        1 => Just(Op::DeleteBranch),
        2 => Just(Op::Race),
    ]
}

#[derive(Default)]
struct Repo {
    /// Tip and whether it is merged into the target.
    branches: BTreeMap<&'static str, (String, bool)>,
    worktrees: Vec<(PathBuf, Option<&'static str>, String)>,
    commits: usize,
}

impl Repo {
    fn commit(&mut self, branch: &'static str, merged: bool) {
        self.commits += 1;
        let tip = format!("c{}", self.commits);
        for w in &mut self.worktrees {
            if w.1 == Some(branch) {
                w.2 = tip.clone();
            }
        }
        self.branches.insert(branch, (tip, merged));
    }

    fn free_path(&self) -> PathBuf {
        (0..)
            .map(|i| PathBuf::from(format!("/wt/{i}")))
            .find(|p| self.worktrees.iter().all(|w| w.0 != *p))
            .unwrap()
    }

    /// Apply `op` and return what the hook sees right after it.
    fn apply(&mut self, op: Op, at: Index) -> GitSnapshot {
        // Existing branches come first, so most operations have an effect.
        let existing: Vec<_> = self.branches.keys().copied().collect();
        let any = BRANCHES[at.index(BRANCHES.len())];
        let branch = match op {
            Op::Add => any,
            _ if existing.is_empty() => any,
            _ => existing[at.index(existing.len())],
        };
        let worktree = (!self.worktrees.is_empty()).then(|| at.index(self.worktrees.len()));
        let checked_out = self.worktrees.iter().any(|w| w.1 == Some(branch));
        match (op, worktree) {
            (Op::Add, _) if checked_out && self.branches.contains_key(branch) => {}
            (Op::ForceAdd, _) if !checked_out => {}
            (Op::Add | Op::ForceAdd, _) => {
                if !self.branches.contains_key(branch) {
                    self.commit(branch, true);
                }
                if !(matches!(op, Op::Add) && checked_out) {
                    let tip = self.branches[branch].0.clone();
                    self.worktrees.push((self.free_path(), Some(branch), tip));
                }
            }
            (Op::Move, Some(i)) => self.worktrees[i].0 = self.free_path(),
            (Op::Remove, Some(i)) => drop(self.worktrees.remove(i)),
            (Op::Detach, Some(i)) => self.worktrees[i].1 = None,
            (Op::Advance, _) if self.branches.contains_key(branch) => self.commit(branch, false),
            (Op::Land, _) if self.branches.contains_key(branch) => self.commit(branch, true),
            (Op::Merge, _) => {
                if let Some(b) = self.branches.get_mut(branch) {
                    b.1 = true;
                }
            }
            (Op::DeleteBranch, _) => drop(self.branches.remove(branch)),
            (Op::Race, _) if self.branches.contains_key(branch) => {
                // The branches were listed before the commit, the worktrees after.
                let before = self.branches[branch].clone();
                self.commit(branch, false);
                let after = self.branches.insert(branch, before).unwrap();
                let git = self.snapshot();
                self.branches.insert(branch, after);
                return git;
            }
            _ => {}
        }
        self.snapshot()
    }

    fn snapshot(&self) -> GitSnapshot {
        let merged = self.branches.iter().filter(|(_, b)| b.1);
        GitSnapshot {
            worktrees: self
                .worktrees
                .iter()
                .map(|(path, branch, tip)| Worktree {
                    path: path.clone(),
                    branch: branch.map(String::from),
                    tip: tip.clone(),
                })
                .collect(),
            merged_into_target: merged.map(|(b, _)| b.to_string()).collect(),
            branch_tips: self
                .branches
                .iter()
                .map(|(b, (tip, _))| (b.to_string(), tip.clone()))
                .collect(),
            repo: REPO.into(),
            clone_id: CLONE.into(),
            postgres: true,
        }
    }
}

#[test]
fn histories() {
    let counts = Counts::default();
    let step = (op(), any::<Index>(), outcomes(), prop::bool::weighted(0.1));
    TestRunner::new(config())
        .run(&prop::collection::vec(step, 1..=12), |steps| {
            let mut repo = Repo::default();
            let mut world = World::new(EnvState::default());
            for (op, at, outcomes, list_fails) in steps {
                let git = repo.apply(op, at);
                world.run(&git, outcomes, list_fails, &counts)?;
            }
            world.run(&repo.snapshot(), vec![], false, &counts)
        })
        .unwrap();
    counts.at_least(
        20,
        &[
            "create",
            "destroy",
            "replace",
            "retire",
            "protected",
            "duplicate",
            "race",
            "failed create",
            "failed cleanup",
            "failed destroy",
            "retry finished",
            "clean run",
            "failed run",
        ],
    );
}

/// Strings that sometimes match each other and sometimes are junk.
fn word() -> impl Strategy<Value = String> {
    prop_oneof![
        2 => select(vec!["", "topic", "a#b", "#", "t0", CLONE]).prop_map(String::from),
        1 => select(BRANCHES.map(key).to_vec()),
        1 => any::<String>(),
    ]
}

fn wild_record() -> impl Strategy<Value = EnvRecord> {
    let databases = prop::collection::vec(word(), 0..3);
    (word(), word(), word(), word(), word(), databases).prop_map(
        |(env_key, branch, worktree, base, project, databases)| EnvRecord {
            env_key,
            branch,
            worktree: worktree.into(),
            base,
            project,
            databases,
        },
    )
}

fn wild_state() -> impl Strategy<Value = EnvState> {
    (
        any::<u32>(),
        prop::collection::btree_map(word(), wild_record(), 0..5),
        prop::collection::btree_map(word(), word(), 0..4),
        prop::collection::btree_set(word(), 0..4),
    )
        .prop_map(|(version, envs, retired, pending_cleanup)| EnvState {
            version,
            envs,
            retired,
            pending_cleanup,
        })
}

fn wild_snapshot() -> impl Strategy<Value = GitSnapshot> {
    let worktree = (word(), prop::option::of(word()), word());
    (
        prop::collection::vec(worktree, 0..6),
        prop::collection::btree_map(word(), word(), 0..5),
        prop::collection::btree_set(word(), 0..4),
        word(),
        word(),
        any::<bool>(),
    )
        .prop_map(
            |(worktrees, branch_tips, merged_into_target, repo, clone_id, postgres)| GitSnapshot {
                worktrees: worktrees
                    .into_iter()
                    .map(|(path, branch, tip)| Worktree {
                        path: Path::new(&path).into(),
                        branch,
                        tip,
                    })
                    .collect(),
                branch_tips,
                merged_into_target,
                repo,
                clone_id,
                postgres,
            },
        )
}

fn checkout_args() -> impl Strategy<Value = Vec<String>> {
    let arg = prop_oneof![
        select(vec!["0".repeat(40), "a1".repeat(20), "f".repeat(64)]),
        select(vec!["0", "1", "2", ""]).prop_map(String::from),
        any::<String>(),
        // As long as an object name in bytes, but not ASCII.
        Just("é".repeat(20)),
    ];
    let name = || select(vec!["0".repeat(40), "a1".repeat(20)]);
    let flag = select(vec!["0", "1", "2"]).prop_map(String::from);
    prop_oneof![
        prop::collection::vec(arg, 0..5),
        (name(), name(), flag).prop_map(|(prev, next, flag)| vec![prev, next, flag]),
    ]
}

#[test]
fn garbage_never_panics() {
    let counts = Counts::default();
    let edit = prop_oneof![
        (any::<Index>(), Just(None)),
        (
            any::<Index>(),
            prop_oneof![any::<u8>(), select(b"{}[]\",:#0a".to_vec())].prop_map(Some)
        ),
    ];
    let strategy = (
        (wild_state(), wild_snapshot()),
        cases(),
        edit,
        outcomes(),
        checkout_args(),
    );
    let run = |mut state: EnvState, git: &GitSnapshot, outcomes: &[Outcome]| {
        let mut rt = Memory {
            outcomes: outcomes.to_vec().into(),
            ..Default::default()
        };
        rt.projects.insert(ORPHAN.into());
        plan_actions(&state, git);
        let _ = reconcile(&mut state, &mut PortRegistry::default(), git, &mut rt);
        if !rt.calls.is_empty() {
            counts.hit("runtime called");
        }
    };
    TestRunner::new(config())
        .run(&strategy, |((state, wild), cases, edit, outcomes, args)| {
            run(state, &wild, &outcomes);
            let (state, git) = build(&cases);
            let mut json = serde_json::to_vec(&state).unwrap();
            let at = edit.0.index(json.len());
            match edit.1 {
                None => json.truncate(at),
                Some(byte) => json[at] = byte,
            }
            match serde_json::from_slice::<EnvState>(&json) {
                Ok(state) => {
                    counts.hit("json parsed");
                    run(state, &git, &outcomes);
                }
                Err(_) => counts.hit("json rejected"),
            }
            counts.hit(match parse_post_checkout(&args) {
                Ok(_) => "arguments parsed",
                Err(_) => "arguments rejected",
            });
            Ok(())
        })
        .unwrap();
    counts.at_least(
        20,
        &[
            "runtime called",
            "json parsed",
            "json rejected",
            "arguments parsed",
            "arguments rejected",
        ],
    );
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Piece {
    User,
    /// A complete block with this many body lines.
    Block(u8),
    LoneStart,
}

const EVENTS: [HookEvent; 3] = [
    HookEvent::PostCheckout,
    HookEvent::PostMerge,
    HookEvent::ReferenceTransaction,
];

fn markers() -> (String, String) {
    let block = hook_block(HookEvent::PostMerge);
    let mut lines = block.lines();
    (
        lines.next().unwrap().into(),
        lines.next_back().unwrap().into(),
    )
}

#[test]
fn hooks_keep_text() {
    let counts = Counts::default();
    let (start, end) = markers();
    let piece = prop_oneof![
        4 => Just(Piece::User),
        2 => (0u8..3).prop_map(Piece::Block),
        3 => Just(Piece::LoneStart),
    ];
    let pieces = prop_oneof![
        4 => prop::collection::vec(piece, 1..10),
        1 => prop::collection::vec(Just(Piece::User), 0..5),
    ];
    let noise = prop_oneof![
        Just(start.clone()),
        Just(end.clone()),
        Just(format!("  {start}")),
        Just(format!("{end} \t")),
        ".{0,10}",
    ];
    let noise = prop::collection::vec((noise, select(vec!["\n", "\r\n", "\r", ""])), 0..8);
    let strategy = (
        select(EVENTS.to_vec()),
        pieces,
        any::<bool>(),
        any::<bool>(),
        noise,
    );
    TestRunner::new(config())
        .run(&strategy, |(event, pieces, crlf, final_newline, noise)| {
            let mut lines = Vec::new();
            let mut user = Vec::new();
            for (i, piece) in pieces.iter().enumerate() {
                match piece {
                    Piece::User => {
                        user.push(format!("  echo user-{i}"));
                        lines.push(format!("  echo user-{i}"));
                    }
                    Piece::Block(n) => {
                        lines.push(start.clone());
                        lines.extend((0..*n).map(|n| format!("old-{i}-{n}")));
                        lines.push(end.clone());
                    }
                    Piece::LoneStart => lines.push(start.clone()),
                }
            }
            let newline = if crlf { "\r\n" } else { "\n" };
            let mut text = lines.join(newline);
            if final_newline && !lines.is_empty() {
                text.push_str(newline);
            }

            let installed = install_hook(Some(&text), event);
            let block = hook_block(event);
            prop_assert_eq!(installed.matches(&start).count(), 1, "{:?}", installed);
            prop_assert_eq!(installed.matches(&block).count(), 1, "{:?}", installed);
            let rest = installed.replacen(&block, "", 1);
            let kept: Vec<_> = rest.lines().filter(|l| !l.is_empty()).collect();
            prop_assert_eq!(kept, user, "{:?}", text);
            prop_assert_eq!(install_hook(Some(&installed), event), installed.clone());
            if pieces.iter().all(|p| *p == Piece::User) {
                counts.hit("no marker");
                prop_assert!(installed.starts_with(&text));
            } else {
                counts.hit("marker");
            }
            let nested = |w: &[Piece]| {
                w[0] == Piece::LoneStart
                    && w[1] == Piece::User
                    && w[1..].iter().any(|p| matches!(p, Piece::Block(_)))
            };
            if (0..pieces.len().saturating_sub(1)).any(|i| nested(&pieces[i..])) {
                counts.hit("nested START");
            }

            let noise: String = noise.into_iter().flat_map(|(a, b)| [a, b.into()]).collect();
            let once = install_hook(Some(&noise), event);
            prop_assert_eq!(install_hook(Some(&once), event), once);
            Ok(())
        })
        .unwrap();
    counts.at_least(20, &["marker", "no marker", "nested START"]);
    for event in EVENTS {
        let fresh = install_hook(None, event);
        assert!(fresh.starts_with("#!/bin/sh\n") && fresh.ends_with(&hook_block(event)));
        assert_eq!(install_hook(Some(&fresh), event), fresh);
    }
}
