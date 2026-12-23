//! `yonk ci run` lands code on the runner's verdict: a pass that a required
//! step stopped would land a broken change.
use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{RngSeed, TestRunner},
};
use std::{cell::RefCell, collections::BTreeMap, fmt::Debug, time::Duration};
use yonk_core::ci::{
    self, AuditSink, Config, Outcome, Registry, RunReport, Status, Step, StepConfig, StepKind,
};

fn config() -> ProptestConfig {
    let env = ProptestConfig::default();
    ProptestConfig {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// How often each shape was reached, so a test can't pass vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, u32>>);

impl Counts {
    fn hit_if(&self, what: &'static str, reached: bool) {
        if reached {
            *self.0.borrow_mut().entry(what).or_default() += 1;
        }
    }
    fn require(&self, min: u32, shapes: &[&'static str]) {
        let counts = self.0.borrow();
        for what in shapes {
            let n = counts.get(what).copied().unwrap_or(0);
            assert!(
                n >= min,
                "{what}: reached {n} times, want {min}: {counts:?}"
            );
        }
    }
}

fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: Debug,
{
    if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
        panic!("{e}");
    }
}

const KINDS: [StepKind; 7] = [
    StepKind::Claim,
    StepKind::Env,
    StepKind::Check,
    StepKind::Verify,
    StepKind::Policy,
    StepKind::Queue,
    StepKind::Run,
];

/// What a step's `run` returns.
#[derive(Debug, Clone)]
enum Act {
    Pass,
    Fail(String),
    Error(String),
}

#[derive(Debug, Clone)]
struct Plan {
    kind: StepKind,
    name: String,
    required: bool,
    strict: bool,
    act: Act,
    /// The error its cleanup returns.
    clean: Option<String>,
}

/// `None`: no sink. `Some(None)`: a sink that succeeds. `Some(Some(e))`: one
/// that fails.
type Audit = Option<Option<String>>;

#[derive(Debug, Clone)]
struct Case {
    plans: Vec<Plan>,
    /// Which of `KINDS` have a runner.
    runners: [bool; 7],
    audit: Audit,
}

impl Case {
    fn config(&self) -> Config {
        let steps = self.plans.iter().enumerate().map(|(line, p)| StepConfig {
            kind: p.kind,
            name: p.name.clone(),
            required: p.required,
            command: (p.kind == StepKind::Run).then(|| "x".into()),
            strict: p.strict,
            line,
        });
        Config {
            main: "main".into(),
            remote: None,
            steps: steps.collect(),
        }
    }
    fn toml(&self) -> String {
        let mut text = String::from("main='m'\n");
        for p in &self.plans {
            let kind = p.kind.as_str();
            text += &format!("[[step]]\nkind='{kind}'\nrequired={}\n", p.required);
            if p.kind == StepKind::Run {
                text += "command='x'\n";
            }
        }
        text
    }
    fn verify(&self, config: &Config) -> Result<RunReport, TestCaseError> {
        verify(config, &self.plans, &self.runners, &self.audit)
    }
}

/// Empty, duplicated and garbage names and reasons.
fn word() -> impl Strategy<Value = String> {
    "[a-c \0\n\"é✓]{0,6}"
}

fn plan() -> impl Strategy<Value = Plan> {
    let act = prop_oneof![
        4 => Just(Act::Pass),
        1 => word().prop_map(Act::Fail),
        1 => word().prop_map(Act::Error),
    ];
    (
        select(KINDS.to_vec()),
        word(),
        any::<bool>(),
        any::<bool>(),
        act,
        prop::option::weighted(0.25, word()),
    )
        .prop_map(|(kind, name, required, strict, act, clean)| Plan {
            kind,
            name,
            required,
            strict,
            act,
            clean,
        })
}

fn case(min_steps: usize) -> impl Strategy<Value = Case> {
    let audit = prop_oneof![
        Just(None),
        Just(Some(None)),
        word().prop_map(|e| Some(Some(e))),
    ];
    (
        prop::collection::vec(plan(), min_steps..=8),
        prop::array::uniform7(prop::bool::weighted(0.85)),
        audit,
    )
        .prop_map(|(plans, runners, audit)| Case {
            plans,
            runners,
            audit,
        })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    Make(usize),
    Run(usize),
    Clean(usize),
}

struct Fake<'a> {
    index: usize,
    plan: &'a Plan,
    config: &'a Config,
    log: &'a RefCell<Vec<Event>>,
}

impl Step for Fake<'_> {
    fn run(&mut self, config: &Config, step: &StepConfig) -> Result<Outcome, String> {
        self.log.borrow_mut().push(Event::Run(self.index));
        assert_eq!(config, self.config);
        assert_eq!(step, &self.config.steps[self.index]);
        match &self.plan.act {
            Act::Pass => Ok(Outcome::Passed),
            Act::Fail(e) => Ok(Outcome::Failed(e.clone())),
            Act::Error(e) => Err(e.clone()),
        }
    }
    fn cleanup(&mut self) -> Result<(), String> {
        self.log.borrow_mut().push(Event::Clean(self.index));
        self.plan.clean.clone().map_or(Ok(()), Err)
    }
}

struct Sink<'a> {
    error: &'a Option<String>,
    seen: Vec<RunReport>,
}

impl AuditSink for Sink<'_> {
    fn record(&mut self, report: &RunReport) -> Result<(), String> {
        self.seen.push(report.clone());
        self.error.clone().map_or(Ok(()), Err)
    }
}

/// Run the pipeline and compare everything it did with a model. Step `i`
/// behaves as `plans[i % plans.len()]`: damaged text can add steps.
fn verify(
    config: &Config,
    plans: &[Plan],
    runners: &[bool; 7],
    audit: &Audit,
) -> Result<RunReport, TestCaseError> {
    let steps = &config.steps;
    let plan = |i: usize| &plans[i % plans.len()];
    let has_runner = |kind| KINDS.iter().zip(runners).any(|(k, on)| *k == kind && *on);

    // The model, from the plans only.
    let own = |i: usize| match &plan(i).act {
        _ if !has_runner(steps[i].kind) => Status::NoRunner,
        Act::Pass => Status::Passed,
        Act::Fail(e) => Status::Failed(e.clone()),
        Act::Error(e) => Status::Errored(e.clone()),
    };
    let stop = (0..steps.len()).find(|&i| steps[i].required && own(i) != Status::Passed);
    let reached = stop.map_or(steps.len(), |i| i + 1);
    let ran: Vec<usize> = (0..reached)
        .filter(|&i| has_runner(steps[i].kind))
        .collect();
    let want_pass = !steps.is_empty() && stop.is_none();
    let mut want_log = Vec::new();
    for &i in &ran {
        want_log.extend([Event::Make(i), Event::Run(i)]);
    }
    want_log.extend(ran.iter().rev().map(|&i| Event::Clean(i)));

    let log = RefCell::new(Vec::new());
    let mut registry = Registry::new();
    for kind in KINDS.into_iter().filter(|&k| has_runner(k)) {
        let log = &log;
        registry.register(kind, move |spec| {
            // Only the line is unique: names and kinds repeat.
            let index = steps
                .iter()
                .position(|s| s.line == spec.line)
                .expect("a configured step");
            log.borrow_mut().push(Event::Make(index));
            Box::new(Fake {
                index,
                plan: plan(index),
                config,
                log,
            })
        });
    }
    let mut sink = audit.as_ref().map(|error| Sink {
        error,
        seen: Vec::new(),
    });
    let report = ci::run(
        config,
        &registry,
        sink.as_mut().map(|s| s as &mut dyn AuditSink),
    );

    prop_assert_eq!(report.steps.len(), steps.len());
    for (i, (got, spec)) in report.steps.iter().zip(steps).enumerate() {
        prop_assert_eq!(&got.name, &spec.name, "step {}", i);
        prop_assert_eq!(got.kind, spec.kind, "step {}", i);
        prop_assert_eq!(got.required, spec.required, "step {}", i);
        let want = if i < reached { own(i) } else { Status::NotRun };
        prop_assert_eq!(&got.status, &want, "step {}", i);
        let did_run = ran.contains(&i);
        let clean = plan(i).clean.as_ref().filter(|_| did_run);
        prop_assert_eq!(got.cleanup_error.as_ref(), clean, "step {}", i);
        if !did_run {
            prop_assert_eq!(got.duration, Duration::ZERO, "step {}", i);
        }
    }
    let log = log.borrow();
    prop_assert_eq!(&*log, &want_log);
    prop_assert_eq!(report.passed(), want_pass);
    if report.passed() {
        // The promise itself, without the model's `stop`.
        for i in (0..steps.len()).filter(|&i| steps[i].required) {
            prop_assert!(log.contains(&Event::Run(i)), "step {} never ran", i);
            prop_assert!(matches!(plan(i).act, Act::Pass), "step {} did not pass", i);
        }
    }

    prop_assert_eq!(&report.audit_error, &audit.clone().flatten());
    if let Some(sink) = sink {
        let recorded = RunReport {
            audit_error: None,
            ..report.clone()
        };
        prop_assert_eq!(sink.seen, vec![recorded]);
    }
    Ok(report)
}

#[test]
fn report_matches_the_model() {
    let counts = Counts::default();
    check(case(0), |case| {
        let full = case.config();
        for n in 0..full.steps.len() {
            let mut cut = full.clone();
            cut.steps.truncate(n);
            case.verify(&cut)?;
        }
        let report = case.verify(&full)?;

        let steps = &report.steps;
        for kind in KINDS {
            counts.hit_if(kind.as_str(), steps.iter().any(|s| s.kind == kind));
        }
        counts.hit_if("empty", steps.is_empty());
        counts.hit_if("8 steps", steps.len() == 8);
        counts.hit_if("no audit sink", case.audit.is_none());
        let not_passed = |s: &&ci::StepReport| s.status != Status::Passed;
        if report.passed() {
            counts.hit_if("passed, required step", steps.iter().any(|s| s.required));
            counts.hit_if(
                "passed, optional failure",
                steps.iter().any(|s| not_passed(&s)),
            );
            counts.hit_if(
                "passed, cleanup error",
                steps.iter().any(|s| s.cleanup_error.is_some()),
            );
            counts.hit_if("passed, audit error", report.audit_error.is_some());
        }
        if let Some(stop) = steps.iter().filter(|s| s.required).find(not_passed) {
            counts.hit_if(
                "stopped by Failed",
                matches!(stop.status, Status::Failed(_)),
            );
            counts.hit_if(
                "stopped by Errored",
                matches!(stop.status, Status::Errored(_)),
            );
            counts.hit_if("stopped by NoRunner", stop.status == Status::NoRunner);
            counts.hit_if("NotRun", steps.iter().any(|s| s.status == Status::NotRun));
            let ran = |s: &&ci::StepReport| !matches!(s.status, Status::NoRunner | Status::NotRun);
            counts.hit_if("cleanup after a stop", steps.iter().filter(ran).count() > 1);
        }
        Ok(())
    });
    counts.require(10, &KINDS.map(StepKind::as_str));
    counts.require(
        10,
        &[
            "empty",
            "8 steps",
            "no audit sink",
            "passed, required step",
            "passed, optional failure",
            "passed, cleanup error",
            "passed, audit error",
            "stopped by Failed",
            "stopped by Errored",
            "stopped by NoRunner",
            "NotRun",
            "cleanup after a stop",
        ],
    );
}

#[test]
fn damaged_config_never_panics_or_passes_wrongly() {
    let junk = select(vec![
        "\0",
        "\"",
        "# x\n",
        "[[step]]\nkind='env'\n",
        "required=false\n",
        "é=[\n",
    ]);
    let counts = Counts::default();
    let strategy = (case(1), junk, any::<Index>(), any::<Index>());
    check(strategy, |(case, junk, at, cut)| {
        let text = case.toml();
        let starts: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let mut damaged = text.clone();
        damaged.insert_str(*at.get(&starts), junk);
        let ends: Vec<usize> = (0..text.len())
            .filter(|&i| text.is_char_boundary(i))
            .collect();
        let truncated = &text[..*cut.get(&ends)];
        for (what, text) in [("damaged but ran", &*damaged), ("cut but ran", truncated)] {
            let parsed = Config::parse(text);
            counts.hit_if(what, parsed.is_ok());
            counts.hit_if("refused", parsed.is_err());
            if let Ok(config) = parsed {
                case.verify(&config)?;
            }
        }
        Ok(())
    });
    counts.require(10, &["damaged but ran", "cut but ran", "refused"]);
}

#[test]
fn empty_and_all_optional_pipelines() {
    let step = |required, act| Plan {
        kind: StepKind::Check,
        name: "check".into(),
        required,
        strict: false,
        act,
        clean: None,
    };
    let fail = || Act::Fail("no".into());
    let table = [
        ("empty", vec![], true, false),
        ("optional failure", vec![step(false, fail())], true, true),
        ("required failure", vec![step(true, fail())], true, false),
        ("no runner", vec![step(true, Act::Pass)], false, false),
    ];
    for (what, plans, runner, want) in table {
        let case = Case {
            plans,
            runners: [runner; 7],
            audit: None,
        };
        match case.verify(&case.config()) {
            Ok(report) => assert_eq!(report.passed(), want, "{what}"),
            Err(e) => panic!("{what}: {e}"),
        }
    }
}
