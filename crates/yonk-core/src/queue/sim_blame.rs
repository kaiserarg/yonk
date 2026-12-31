//! What the engine makes of an answer to who broke a batch, one rule a test,
//! against the fake of [`super::sim`]. The random streams are in
//! [`super::sim_train`].

use std::collections::BTreeSet;
use std::time::Duration;

use super::engine::{
    step_reported, step_with, Backend, Blamed, Build, Entry, Event, MainWatch, Options, Progress,
    State, Step, Verdict,
};
use super::error::{bail, Error, Result};
use super::sim::{drain, queued, Fake, World};
use super::state::{from_json, to_json};
use crate::failure::{Report, Stage};

/// A fake with these bad PRs that always blames `blamed`.
fn blaming(bad: &[u64], blamed: &'static [u64]) -> Fake {
    let world = World {
        bad: bad.iter().map(|pr| format!("h{pr}")).collect(),
        ..World::default()
    };
    let mut fake = Fake::new(world, 1, 0);
    fake.culprits = Some(Box::new(move |_, _, _| {
        Ok(blamed.iter().map(|&pr| named(pr)).collect())
    }));
    fake
}

fn named(pr: u64) -> Blamed {
    let mut report = Report::new(Stage::Tests);
    report.add_test(&format!("test_{pr}"), "it broke");
    Blamed {
        pr,
        reason: format!("broke test_{pr}"),
        report,
    }
}

fn one(
    state: &mut State,
    fake: &mut dyn Backend,
    watch: &mut MainWatch,
) -> Result<(Step, Option<Report>)> {
    match step_reported(state, fake, 4, &Options::default(), watch)? {
        (Progress::Done(outcome), report) => Ok((outcome.step, report)),
        (other, _) => panic!("{other:?}"),
    }
}

#[test]
fn the_blamed_are_sent_back_and_the_rest_is_one_batch_at_the_front() {
    // 5 and 6 wait behind the batch of 4.
    let (mut state, mut fake) = (queued(6), blaming(&[2, 4], &[4, 2]));
    let mut watch = MainWatch::default();
    let (step, report) = one(&mut state, &mut fake, &mut watch).unwrap();
    let split = Step::Split {
        left: vec![1, 3],
        right: vec![2, 4],
        reason: "tests failed".into(),
    };
    assert_eq!((step, report), (split, None));
    assert_eq!((fake.tests_run, fake.main_tests), (1, 1));

    for pr in [2, 4] {
        assert!(watch.sends_back());
        let (step, report) = one(&mut state, &mut fake, &mut watch).unwrap();
        let ejected = Step::Ejected {
            pr,
            head: format!("h{pr}"),
            reason: format!("broke test_{pr}"),
        };
        assert_eq!(step, ejected);
        let report = report.expect("a report");
        assert_eq!(report.tests()[0].name(), format!("test_{pr}"));
        assert_eq!(report.main(), Some("c0"));
        assert_eq!(report.head(), Some(&*format!("h{pr}")));
    }
    assert!(!watch.sends_back());
    assert_eq!((fake.tests_run, fake.main_tests), (1, 1));
    assert_eq!(state.splits, [[1, 3]]);

    assert_eq!(
        drain(&mut state, &mut fake, &mut watch),
        ["land [1, 3]", "land [5, 6]"]
    );
    // The rest had its own full run: `land` of the fake insists on it.
    assert_eq!(fake.tests_run, 3);
}

#[test]
fn an_answer_that_cannot_be_right_splits_in_halves() {
    let answers: &[&[u64]] = &[&[], &[1, 2, 3, 4], &[9], &[2, 9], &[2, 2]];
    for &answer in answers {
        let (mut state, mut fake) = (queued(4), blaming(&[2], answer));
        let mut watch = MainWatch::default();
        let (step, _) = one(&mut state, &mut fake, &mut watch).unwrap();
        assert!(
            matches!(&step, Step::Split { left, right, .. } if *left == [1, 2] && *right == [3, 4]),
            "{answer:?}: {step:?}"
        );
        assert!(!watch.sends_back());
        assert_eq!((fake.asked.len(), fake.main_tests), (1, 0), "{answer:?}");
    }
    let untested = || Error::untested("CI is down", &[]);
    for error in [untested, || Error::other("no idea")] {
        let (mut state, mut fake) = (queued(4), blaming(&[2], &[]));
        fake.culprits = Some(Box::new(move |_, _, _| Err(error())));
        let mut watch = MainWatch::default();
        one(&mut state, &mut fake, &mut watch).unwrap();
        assert_eq!(state.splits, [[1, 2], [3, 4]]);
    }
}

#[test]
fn on_a_broken_main_nobody_is_blamed() {
    let (mut state, mut fake) = (queued(4), blaming(&[], &[2]));
    fake.world.repair = Some("h4".into());
    // Without 4, main and so every batch fails.
    state.remove(4);
    let seen = drain(&mut state, &mut fake, &mut MainWatch::default());
    let held = ["split [1] [2, 3]", "hold 1", "hold 2", "hold 3"];
    assert_eq!(seen[..4], held);
    assert!(state.log.is_empty(), "{:?}", state.log);
    assert_eq!(fake.main_tests, 1);
}

/// [`Fake`], where this comes of testing main.
struct MainSays(Fake, fn() -> Result<Option<Verdict>>);

impl Backend for MainSays {
    fn tip(&mut self) -> Result<String> {
        self.0.tip()
    }
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        self.0.build(tip, batch)
    }
    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.0.test(tip, candidate, batch)
    }
    fn test_main(&mut self, _: &str, _: Option<Duration>) -> Result<Option<Verdict>> {
        self.1()
    }
    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        self.0.blame(tip, candidate, batch, timeout)
    }
    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        self.0.land(tip, candidate)
    }
}

#[test]
fn main_must_be_known_to_pass() {
    // It can't be tested: nobody is blamed.
    let mut fake = MainSays(blaming(&[2], &[2]), || Ok(None));
    let (mut state, mut watch) = (queued(4), MainWatch::default());
    one(&mut state, &mut fake, &mut watch).unwrap();
    assert_eq!(state.splits, [[1, 2], [3, 4]]);
    assert!(!watch.sends_back());

    // The test itself fails: as for a lone PR, nothing has happened.
    fake.1 = || bail!("CI is down");
    let mut state = queued(4);
    assert!(one(&mut state, &mut fake, &mut watch).is_err());
    assert_eq!(state, queued(4));
    assert!(!watch.sends_back());

    fake.1 = || Ok(Some(Verdict::Pass));
    let seen = drain(&mut state, &mut fake, &mut watch);
    assert_eq!(seen, ["split [1, 3, 4] [2]", "eject 2", "land [1, 3, 4]"]);
}

#[test]
fn only_a_batch_whose_full_tests_failed_is_asked_about() {
    // A lone PR.
    let mut fake = blaming(&[1], &[1]);
    let seen = drain(&mut queued(1), &mut fake, &mut MainWatch::default());
    assert_eq!((seen, fake.asked.len()), (vec!["eject 1".into()], 0));

    // A conflict.
    let mut fake = blaming(&[], &[1]);
    fake.world.conflict = vec![("h1".into(), "h2".into())];
    one(&mut queued(2), &mut fake, &mut MainWatch::default()).unwrap();
    assert_eq!((fake.tests_run, fake.asked.len()), (0, 0));

    // The quick check.
    let mut fake = blaming(&[], &[1]);
    fake.quick = Some(World {
        clash: vec![("h1".into(), "h2".into())],
        ..World::default()
    });
    one(&mut queued(2), &mut fake, &mut MainWatch::default()).unwrap();
    assert_eq!((fake.tests_run, fake.asked.len()), (0, 0));

    // Stepping without a `MainWatch`, which never tests main.
    let mut fake = blaming(&[1], &[1]);
    let mut state = queued(4);
    step_with(&mut state, &mut fake, 4, &Options::default()).unwrap();
    assert_eq!(state.splits, [[1, 2], [3, 4]]);
    assert_eq!((fake.main_tests, fake.asked.len()), (0, 0));
}

/// After the split, before 2 is sent back.
fn about_to_send_back() -> (State, Fake, MainWatch) {
    // 2 is blamed for nothing, so it lands if it gets another run.
    let (mut state, mut fake) = (queued(4), blaming(&[3], &[2]));
    let mut watch = MainWatch::default();
    one(&mut state, &mut fake, &mut watch).unwrap();
    assert!(watch.sends_back());
    fake.culprits = None;
    fake.world.bad = BTreeSet::new();
    (state, fake, watch)
}

#[test]
fn a_crash_before_they_are_sent_back_only_means_another_test() {
    let (state, mut fake, _) = about_to_send_back();
    // What is on disk is a split as an older version writes and reads it.
    let text = to_json(&state).to_string();
    let mut halves = queued(4);
    halves.splits = vec![vec![1, 3, 4], vec![2]];
    assert_eq!(text, to_json(&halves).to_string());
    let mut state = from_json(&text).unwrap();
    let seen = drain(&mut state, &mut fake, &mut MainWatch::default());
    assert_eq!(seen, ["land [1, 3, 4]", "land [2]"]);
}

#[test]
fn a_blame_ends_when_main_moves_or_the_pr_changes() {
    type Change = fn(&mut State, &mut Fake);
    let changes: [(Change, &[&str]); 4] = [
        (|_, _| {}, &["eject 2", "land [1, 3, 4]"]),
        (
            |_, fake| fake.main = fake.new_commit(BTreeSet::new()),
            &["land [1, 3, 4]", "land [2]"],
        ),
        (
            |state, _| {
                let mut entry = state.entries[1].clone();
                entry.head = "h2b".into();
                state.enqueue(entry);
            },
            &["land [1, 3, 4]", "land [2]"],
        ),
        (
            |state, _| {
                state.remove(2);
            },
            &["land [1, 3, 4]"],
        ),
    ];
    for (at, (change, want)) in changes.into_iter().enumerate() {
        let (mut state, mut fake, mut watch) = about_to_send_back();
        change(&mut state, &mut fake);
        assert_eq!(drain(&mut state, &mut fake, &mut watch), want, "{at}");
    }

    // The queue was empty in between: it is as if nothing had been.
    let (_, mut fake, mut watch) = about_to_send_back();
    assert_eq!(drain(&mut State::default(), &mut fake, &mut watch), [""; 0]);
    let mut state = queued(2);
    assert_eq!(drain(&mut state, &mut fake, &mut watch), ["land [1, 2]"]);
    assert!(matches!(&state.log[..], [Event::Landed { .. }]));
}
