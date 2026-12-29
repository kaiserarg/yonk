//! Check flaky-test scores against a direct recount of the whole run history.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::{
    collections::BTreeMap,
    fs,
    ops::Deref,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};
use yonk_core::verify::flaky::{FlakyPolicy, History, Outcome, Run, Score, WINDOW};
use Outcome::{Fail, Pass};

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

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("yonk-prop-flaky-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const IDS: [&str; 3] = ["tests/a.test.ts", "say \"hé\"\nüber", ""];
const ALWAYS_FAIL: &str = "always-fail";
const NEVER_RUN: &str = "never-run";
const FINGERPRINTS: [&str; 3] = ["a", "b", "é\""];

/// One recorded run: test id, fingerprint, outcome.
type Event = (&'static str, &'static str, Outcome);
/// Every run of every test, oldest first, never trimmed.
type Model = BTreeMap<String, Vec<Run>>;

fn outcome() -> impl Strategy<Value = Outcome> {
    prop_oneof![Just(Pass), Just(Fail)]
}

fn outcomes() -> impl Strategy<Value = Vec<Outcome>> {
    prop_oneof![
        3 => (1usize..20).prop_map(|n| vec![Pass; n]),
        2 => (1usize..20).prop_map(|n| vec![Fail; n]),
        1 => (1usize..20, any::<bool>()).prop_map(|(n, odd)| {
            (0..n).map(|i| if (i % 2 == 1) == odd { Pass } else { Fail }).collect()
        }),
        2 => prop::collection::vec(outcome(), 1..20),
    ]
}

/// Bursts of reruns of three tests, plus one test that fails once per burst.
fn histories() -> impl Strategy<Value = Vec<Event>> {
    prop::collection::vec((0usize..3, 0usize..3, outcomes()), 4..40).prop_map(|bursts| {
        let mut events = Vec::new();
        for (id, fp, outcomes) in bursts {
            events.extend(outcomes.into_iter().map(|o| (IDS[id], FINGERPRINTS[fp], o)));
            events.push((ALWAYS_FAIL, FINGERPRINTS[fp], Fail));
        }
        events
    })
}

fn record(h: &mut History, model: &mut Model, (id, fp, outcome): Event) {
    h.record(id, outcome, fp);
    model.entry(id.to_string()).or_default().push(Run {
        outcome,
        fingerprint: fp.to_string(),
    });
}

fn build(events: &[Event]) -> (History, Model) {
    let (mut h, mut model) = (History::new(), Model::new());
    for e in events {
        record(&mut h, &mut model, *e);
    }
    (h, model)
}

fn all_runs<'a>(model: &'a Model, id: &str) -> &'a [Run] {
    model.get(id).map_or(&[], Vec::as_slice)
}

fn last_window(runs: &[Run]) -> &[Run] {
    &runs[runs.len().saturating_sub(WINDOW)..]
}

/// Recount by splitting the runs into stretches with one fingerprint: all but
/// the first run of a stretch are reruns, and each change of outcome inside
/// one is a flip.
fn recount(runs: &[Run]) -> Score {
    let mut stretches: Vec<(&str, Vec<Outcome>)> = Vec::new();
    for run in runs {
        match stretches.last_mut() {
            Some((fp, outcomes)) if *fp == run.fingerprint => outcomes.push(run.outcome),
            _ => stretches.push((&run.fingerprint, vec![run.outcome])),
        }
    }
    let mut total = Score::default();
    for (_, mut outcomes) in stretches {
        total.reruns += outcomes.len() - 1;
        outcomes.dedup();
        total.flips += outcomes.len() - 1;
    }
    total
}

fn expected(model: &Model, id: &str) -> Score {
    recount(last_window(all_runs(model, id)))
}

fn known_ids() -> [&'static str; 5] {
    [IDS[0], IDS[1], IDS[2], ALWAYS_FAIL, NEVER_RUN]
}

/// Use a loaded history the way `verify` does.
fn exercise(mut h: History) {
    for id in known_ids() {
        assert!(h.runs(id).len() <= WINDOW);
        h.record(id, Fail, "a");
        assert_eq!(h.score(id), recount(h.runs(id)));
    }
    h.flaky_among(&known_ids(), &FlakyPolicy::default());
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn score_matches_recount(events in histories()) {
        let (mut h, mut model) = (History::new(), Model::new());
        for e in events {
            record(&mut h, &mut model, e);
            prop_assert_eq!(h.score(e.0), expected(&model, e.0));
        }
        for id in known_ids() {
            prop_assert_eq!(h.runs(id), last_window(all_runs(&model, id)));
            prop_assert_eq!(h.score(id), expected(&model, id));
        }
    }

    #[test]
    fn changes_and_steady_failures_are_never_flaky(events in histories()) {
        let zero = FlakyPolicy { min_flips: 0, min_score: 0.0 };
        let mut changed = History::new();
        for (i, (id, _, outcome)) in events.iter().enumerate() {
            changed.record(id, *outcome, &i.to_string());
        }
        for id in known_ids() {
            prop_assert_eq!(changed.score(id), Score::default());
        }
        prop_assert!(changed.flaky_among(&known_ids(), &zero).is_empty());

        let (h, _) = build(&events);
        prop_assert!(!h.runs(ALWAYS_FAIL).is_empty());
        prop_assert_eq!(h.score(ALWAYS_FAIL).flips, 0);
        prop_assert!(h.flaky_among(&[ALWAYS_FAIL], &zero).is_empty());
    }

    #[test]
    fn flaky_among_only_reports(
        events in histories(),
        picks in prop::collection::vec(0usize..5, 0..12),
        min_flips in 0usize..5,
        k in 0usize..=20,
    ) {
        let (h, model) = build(&events);
        let selected: Vec<String> = picks.iter().map(|i| known_ids()[*i].to_string()).collect();
        let (h_before, selected_before) = (h.clone(), selected.clone());
        let policy = FlakyPolicy { min_flips, min_score: k as f64 / 20.0 };
        let flaky = h.flaky_among(&selected, &policy);
        prop_assert_eq!(&selected, &selected_before);
        prop_assert_eq!(&h, &h_before);

        let mut want: Vec<(&str, Score)> = Vec::new();
        for (i, id) in selected.iter().enumerate() {
            let s = expected(&model, id);
            // Whole numbers: flips / reruns >= k / 20.
            let is_flaky = s.flips > 0 && s.flips >= min_flips && s.flips * 20 >= k * s.reruns;
            if is_flaky && !selected[..i].contains(id) {
                want.push((id, s));
            }
        }
        let got: Vec<(&str, Score)> = flaky
            .iter()
            .map(|t| (t.id.as_str(), Score { reruns: t.reruns, flips: t.flips }))
            .collect();
        prop_assert_eq!(got, want);
        for t in &flaky {
            prop_assert!((t.score - t.flips as f64 / t.reruns as f64).abs() < 1e-12);
        }
    }

    #[test]
    fn save_load_round_trip(events in histories(), split in any::<prop::sample::Index>()) {
        let dir = Dir::new();
        let path = dir.join("yonk").join("flaky-history.json");
        for mut h in [History::new(), History::default()] {
            let (first, second) = events.split_at(split.index(events.len()));
            for part in [first, second] {
                for (id, fp, outcome) in part {
                    h.record(id, *outcome, fp);
                }
                h.save(&path).unwrap();
                prop_assert_eq!(&History::load(&path), &h);
            }
        }
        let files: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|f| f.unwrap().file_name())
            .collect();
        prop_assert_eq!(files, ["flaky-history.json"]);
    }

    #[test]
    fn damaged_files(
        events in histories(),
        at in any::<prop::sample::Index>(),
        noise in prop::collection::vec(any::<u8>(), 1..20),
        text in any::<String>(),
    ) {
        let dir = Dir::new();
        let path = dir.join("flaky-history.json");
        build(&events).0.save(&path).unwrap();
        let good = fs::read(&path).unwrap();
        let at = at.index(good.len());

        let not_utf8 = [&[0xff], noise.as_slice()].concat();
        for bad in [&good[..at], &not_utf8, format!("x{text}").as_bytes()] {
            fs::write(&path, bad).unwrap();
            let h = History::load(&path);
            prop_assert_eq!(&h, &History::new());
            exercise(h);
        }

        // These may still be valid JSON, so only the use must be safe.
        let digits: Vec<u8> = noise.iter().map(|b| b'0' + b % 10).collect();
        for junk in [&noise, &digits] {
            let inserted = [&good[..at], junk, &good[at..]].concat();
            let end = (at + junk.len()).min(good.len());
            let overwritten = [&good[..at], junk, &good[end..]].concat();
            for bytes in [inserted, overwritten] {
                fs::write(&path, bytes).unwrap();
                exercise(History::load(&path));
            }
        }
    }

    #[test]
    fn edited_files_stay_in_the_window(events in histories(), last in outcome()) {
        let dir = Dir::new();
        let path = dir.join("flaky-history.json");
        let (h, mut model) = build(&events);
        h.save(&path).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let id = events[0].0;
        json["clock"] = u64::MAX.into();
        json["tests"][id]["runs"] = serde_json::to_value(all_runs(&model, id)).unwrap();
        fs::write(&path, json.to_string()).unwrap();

        let mut h = History::load(&path);
        prop_assert_eq!(h.runs(id), last_window(all_runs(&model, id)));
        for id in known_ids() {
            prop_assert_eq!(h.score(id), expected(&model, id));
        }
        record(&mut h, &mut model, (id, FINGERPRINTS[0], last));
        prop_assert_eq!(h.score(id), expected(&model, id));
    }
}

/// The generator must reach every interesting shape, or the properties above
/// could pass vacuously.
#[test]
fn generator_reaches_the_score() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..256 {
        let events = histories().new_tree(&mut runner).unwrap().current();
        let (h, model) = build(&events);
        let any = |hit: &dyn Fn(&str, &[Run]) -> bool| {
            usize::from(IDS.iter().any(|id| hit(id, all_runs(&model, id))))
        };
        let flaky = |id: &str| !h.flaky_among(&[id], &FlakyPolicy::default()).is_empty();
        let changes = |runs: &[Run], same_inputs: bool| {
            last_window(runs).windows(2).any(|w| {
                w[0].outcome != w[1].outcome
                    && (w[0].fingerprint == w[1].fingerprint) == same_inputs
            })
        };
        for (name, hit) in [
            ("longer than the window", any(&|_, r| r.len() > WINDOW)),
            ("flip in the window", any(&|_, r| changes(r, true))),
            ("change across fingerprints", any(&|_, r| changes(r, false))),
            ("window matters", any(&|id, r| h.score(id) != recount(r))),
            ("flaky", any(&|id, _| flaky(id))),
            (
                "changed but not flaky",
                any(&|id, r| !flaky(id) && (changes(r, true) || changes(r, false))),
            ),
        ] {
            *counts.entry(name).or_default() += hit;
        }
    }
    println!("{counts:?}");
    for (name, n) in &counts {
        assert!(*n >= 20, "{name}: {n} < 20 in {counts:?}");
    }
}
