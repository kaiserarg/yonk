//! The merge queue's saved state reads back as written or is refused: random
//! states survive the text form, damaged texts never read as something else,
//! and of two savers over the same old version exactly one wins.
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::thread;

use proptest::{
    collection::vec,
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestRunner},
};
use serde_json::{json, Value};
use yonk_core::queue::{
    engine::{Entry, Event, State, Touch},
    git::Git,
    state::{from_json, load, save, to_json, to_text, QUEUE_REF},
};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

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

/// 64 cases unless `PROPTEST_CASES` is set: a case spawns about 40 gits, so 256
/// take over 30 seconds in a debug build.
fn git_config() -> Config {
    let config = config();
    Config {
        cases: match std::env::var_os("PROPTEST_CASES") {
            Some(_) => Config::default().cases,
            None => 64,
        },
        ..config
    }
}

const ODD: [&str; 12] = [
    "",
    "a.ts",
    "a b.ts",
    "\"quoted\".ts",
    "it's.ts",
    "back\\slash",
    "\n",
    "\0",
    "é/日本.ts",
    "🦀.rs",
    "\u{2028}",
    "null",
];

fn text() -> impl Strategy<Value = String> + Clone {
    prop_oneof![3 => select(&ODD[..]).prop_map(String::from), 1 => any::<String>()]
}

fn pr() -> impl Strategy<Value = u64> + Clone {
    prop_oneof![6 => 0u64..12, 1 => Just(u64::MAX), 1 => any::<u64>()]
}

fn state() -> impl Strategy<Value = State> {
    let touch =
        (text(), prop::option::of(text())).prop_map(|(path, entity)| Touch { path, entity });
    let entry = (pr(), text(), vec(touch, 0..4)).prop_map(|(pr, head, touches)| Entry {
        pr,
        head,
        touches,
    });
    let event = prop_oneof![
        (vec(pr(), 0..4), text(), text(), prop::option::of(text())).prop_map(
            |(prs, commit, base, yonk_version)| Event::Landed {
                prs,
                commit,
                base,
                yonk_version,
            }
        ),
        (pr(), text()).prop_map(|(pr, reason)| Event::Ejected { pr, reason }),
    ];
    (
        prop_oneof![5 => vec(entry.clone(), 0..=10), 1 => vec(entry, 10)],
        vec(vec(pr(), 0..4), 0..4),
        vec(event, 0..5),
        prop_oneof![2 => Just(Vec::new()), 1 => vec(pr(), 1..4)],
    )
        .prop_map(|(entries, splits, log, urgent)| State {
            entries,
            splits,
            log,
            urgent,
            titles: Default::default(),
            actors: Default::default(),
        })
}

/// Counts per label, checked against a floor so no test passes vacuously.
struct Counts<const N: usize>([(&'static str, u32); N], [Cell<u32>; N]);

impl<const N: usize> Counts<N> {
    fn new(floors: [(&'static str, u32); N]) -> Self {
        Counts(floors, [const { Cell::new(0) }; N])
    }

    fn add(&self, what: &str, hit: bool) {
        let i = self.0.iter().position(|f| f.0 == what).expect("a label");
        self.1[i].set(self.1[i].get() + u32::from(hit));
    }

    /// The floors are for `of` cases; `cases` ran. A run of fewer is too small
    /// a sample to hold to them.
    fn check(&self, cases: u32, of: u32) {
        for ((what, floor), count) in self.0.iter().zip(&self.1) {
            let (count, floor) = (count.get(), if cases < of { 0 } else { *floor });
            println!("{what}: {count}");
            assert!(count >= floor, "{what}: {count}, want {floor}");
        }
    }
}

#[test]
fn round_trip() {
    let counts = Counts::new([
        ("landed", 115),
        ("ejected", 125),
        ("non-ASCII path", 170),
        ("entity", 175),
        ("empty queue", 8),
        ("10 entries", 40),
    ]);
    TestRunner::new(config())
        .run(&state(), |s| {
            let text = to_text(&s).unwrap();
            prop_assert_eq!(&from_json(&text).unwrap(), &s);
            let value: Value = serde_json::from_str(&text).unwrap();
            prop_assert_eq!(value, to_json(&s));

            let landed = |e: &Event| matches!(e, Event::Landed { .. });
            counts.add("landed", s.log.iter().any(landed));
            counts.add("ejected", s.log.iter().any(|e| !landed(e)));
            let mut touches = s.entries.iter().flat_map(|e| &e.touches);
            counts.add(
                "non-ASCII path",
                touches.clone().any(|t| !t.path.is_ascii()),
            );
            counts.add("entity", touches.any(|t| t.entity.is_some()));
            counts.add("empty queue", s.entries.is_empty());
            counts.add("10 entries", s.entries.len() == 10);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.check(256, 256);
}

/// JSON pointers to every object field (`fields`) and array element (`items`)
/// under `v`. No key in a state file needs escaping in a pointer.
fn pointers(v: &Value, at: &str, fields: &mut Vec<String>, items: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (key, v) in o {
                fields.push(format!("{at}/{key}"));
                pointers(v, &format!("{at}/{key}"), fields, items);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                items.push(format!("{at}/{i}"));
                pointers(v, &format!("{at}/{i}"), fields, items);
            }
        }
        _ => {}
    }
}

/// Take the field at `pointer` out of `v`, and put it back as `rename`.
fn take(v: &mut Value, pointer: &str, rename: Option<String>) {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    let object = v.pointer_mut(parent).unwrap().as_object_mut().unwrap();
    let old = object.remove(key).unwrap();
    if let Some(name) = rename {
        object.insert(name, old);
    }
}

/// Whatever parses must say exactly what the text says. Returns whether it
/// parsed.
fn exact_or_refused(text: &str) -> Result<bool, TestCaseError> {
    let Ok(got) = from_json(text) else {
        return Ok(false);
    };
    let value: Value = serde_json::from_str(text).unwrap();
    prop_assert_eq!(to_json(&got), value, "misread {:?}", text);
    Ok(true)
}

/// The version of a landing is an optional note, which reads as unknown if it
/// is damaged (see the tests of `queue/state.rs`). Every other field is exact.
fn without_versions(mut state: State) -> State {
    for event in &mut state.log {
        if let Event::Landed { yonk_version, .. } = event {
            *yonk_version = None;
        }
    }
    state
}

#[test]
fn damaged_text_is_refused_or_read_exactly() {
    let counts = Counts::new([
        ("cut", 256),
        ("removed", 256),
        ("renamed", 256),
        ("retyped", 1080),
        ("entity retyped", 9),
        ("garbled but parses", 85),
        ("garbled and refused", 720),
    ]);
    let removed = RefCell::new(BTreeSet::new());
    let junk = || {
        prop_oneof![
            4 => select(vec!['{', '}', '[', ']', '"', ',', ':', '\\', '-', '.', 'e', ' ']),
            3 => prop::char::range('0', '9'),
            2 => any::<char>(),
        ]
    };
    let splice = (any::<Index>(), 0usize..3, vec(junk(), 1..=2));
    let garbage = prop_oneof![
        any::<String>(),
        vec(junk(), 0..12).prop_map(String::from_iter),
    ];
    let other = select(vec![
        json!(null),
        json!(true),
        json!(-1),
        json!(1.5),
        json!("x"),
        json!(7),
        json!([]),
        json!({}),
    ]);
    let strategy = (
        state().prop_map(without_versions),
        any::<[Index; 3]>(),
        vec(splice, 4),
        garbage,
        vec((any::<Index>(), other), 6),
    );
    TestRunner::new(config())
        .run(&strategy, |(s, at, splices, garbage, retypes)| {
            let text = to_text(&s).unwrap();
            let chars: Vec<char> = text.chars().collect();

            // Cut short: only the final newline may go.
            prop_assert_eq!(&from_json(text.trim_end()).unwrap(), &s);
            let kept = at[0].index(chars.len() - 1);
            let kept: String = chars[..kept].iter().collect();
            prop_assert!(from_json(&kept).is_err(), "parsed {:?}", kept);
            counts.add("cut", true);

            // A field removed or renamed.
            let value = to_json(&s);
            let (mut fields, mut slots) = (Vec::new(), Vec::new());
            pointers(&value, "", &mut fields, &mut slots);
            for (at, renamed) in [(at[1], false), (at[2], true)] {
                let pointer = at.get(&fields);
                let key = pointer.rsplit('/').next().unwrap();
                let mut v = value.clone();
                take(&mut v, pointer, renamed.then(|| format!("{key}_")));
                let v = v.to_string();
                prop_assert!(from_json(&v).is_err(), "no {}: {:?}", pointer, v);
                counts.add(if renamed { "renamed" } else { "removed" }, true);
                removed.borrow_mut().insert(key.to_string());
            }

            // A field or array element of another type.
            slots.extend(fields);
            for (at, other) in retypes {
                let pointer = at.get(&slots);
                let mut v = value.clone();
                let slot = v.pointer_mut(pointer).unwrap();
                let kind = std::mem::discriminant::<Value>;
                if kind(slot) != kind(&other) || (other.is_number() && !other.is_u64()) {
                    let entity =
                        pointer.ends_with("/entity") && (other.is_null() || other.is_string());
                    *slot = other;
                    let v = v.to_string();
                    let parsed = exact_or_refused(&v)?;
                    prop_assert_eq!(parsed, entity, "retyped {}: {:?}", pointer, v);
                    counts.add("retyped", !entity);
                    counts.add("entity retyped", entity);
                }
            }

            // A few characters replaced or added.
            for (at, gone, new) in splices {
                let mut chars = chars.clone();
                let from = at.index(chars.len());
                let to = (from + gone).min(chars.len());
                chars.splice(from..to, new);
                let parsed = exact_or_refused(&chars.iter().collect::<String>())?;
                counts.add("garbled but parses", parsed);
                counts.add("garbled and refused", !parsed);
            }
            exact_or_refused(&garbage)?;
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.check(256, 256);
    let every = [
        "base", "commit", "entity", "entries", "event", "head", "log", "path", "pr", "prs",
        "reason", "splits", "touches", "urgent", "version",
    ];
    assert!(removed.borrow().iter().eq(every.iter()), "{removed:?}");
}

/// Shrunk: this used to read as a PR that touches nothing, which may share a
/// batch with any other.
#[test]
fn an_entry_without_touches_is_refused() {
    let text = r#"{"version":1,"entries":[{"pr":0,"head":""}],"splits":[],"log":[]}"#;
    assert!(from_json(text).is_err());
}

/// Two savers of one queue. With `remote`, each has its own clone and the
/// queue is in a shared bare repo; without, both work in that repo.
struct Pair {
    _dir: TempDir,
    remote: Option<String>,
    git: [Git; 2],
}

impl Pair {
    fn new(remote: bool) -> Pair {
        let dir = TempDir::new("queue-state");
        let init = |name: &str, bare: bool| {
            let repo = dir.join(name);
            std::fs::create_dir(&repo).unwrap();
            let git = Git { repo };
            let args = ["init", "--quiet", "--bare"];
            git.run(&args[..if bare { 3 } else { 2 }]).unwrap();
            git
        };
        let hub = init("hub.git", true);
        let path = hub.repo.to_str().unwrap().to_string();
        let git = match remote {
            true => [init("a", false), init("b", false)],
            false => [
                Git { repo: hub.repo },
                Git {
                    repo: path.clone().into(),
                },
            ],
        };
        Pair {
            remote: remote.then_some(path),
            git,
            _dir: dir,
        }
    }

    fn load(&self, who: usize) -> (State, Option<String>) {
        let stored = load(&self.git[who], self.remote.as_deref()).unwrap();
        (stored.state, stored.commit)
    }

    /// The new commit, or `None` if the save was refused.
    fn save(&self, who: usize, old: Option<&str>, state: &State) -> Option<String> {
        save(&self.git[who], self.remote.as_deref(), old, state, "run").ok()
    }
}

/// Save `states` over the same old version, at once if `concurrent`; then the
/// loser reloads and retries.
fn race(pair: &Pair, base: Option<&State>, states: [&State; 2], concurrent: bool) {
    let first = base.map(|s| pair.save(0, None, s).expect("nobody else saves"));
    let expected = (base.cloned().unwrap_or_default(), first.clone());
    assert_eq!(pair.load(0), expected);
    assert_eq!(pair.load(1), expected);

    let old = first.as_deref();
    let saved = if concurrent {
        thread::scope(|scope| {
            let a = scope.spawn(|| pair.save(0, old, states[0]));
            let b = pair.save(1, old, states[1]);
            [a.join().unwrap(), b]
        })
    } else {
        [pair.save(0, old, states[0]), pair.save(1, old, states[1])]
    };
    let winner = match &saved {
        [Some(_), None] => 0,
        [None, Some(_)] => 1,
        _ => panic!("not exactly one winner: {saved:?}"),
    };
    assert!(concurrent || winner == 0);
    let loser = 1 - winner;
    if pair.remote.is_some() {
        let local = pair.git[loser].rev_parse(QUEUE_REF).unwrap();
        assert_eq!(local, first, "a refused save moved the loser's own ref");
    }

    let won = (states[winner].clone(), saved[winner].clone());
    assert_eq!(pair.load(loser), won);
    let retried = pair.save(loser, won.1.as_deref(), states[loser]);
    assert!(retried.is_some(), "the retry was refused");
    assert_eq!(pair.load(winner), (states[loser].clone(), retried));
}

#[test]
fn one_of_two_savers_wins() {
    let config = git_config();
    let cases = config.cases;
    let counts = Counts::new([
        ("remote", 20),
        ("local", 20),
        ("same state", 20),
        ("concurrent", 16),
        ("in order", 20),
        ("first save", 20),
        ("remote, same state, at once", 2),
    ]);
    let strategy = (
        prop::option::of(state()),
        state(),
        state(),
        any::<[bool; 3]>(),
    );
    TestRunner::new(config)
        .run(&strategy, |(base, a, b, [same, remote, concurrent])| {
            let b = if same { &a } else { &b };
            race(&Pair::new(remote), base.as_ref(), [&a, b], concurrent);
            counts.add("remote", remote);
            counts.add("local", !remote);
            counts.add("same state", same);
            counts.add("concurrent", concurrent);
            counts.add("in order", !concurrent);
            counts.add("first save", base.is_none());
            counts.add("remote, same state, at once", remote && same && concurrent);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.check(cases, 64);
}

/// The same state saved twice in one second is the same commit, and Git calls
/// the second push "up to date": both savers used to win. Five tries each
/// way, so that a change of second between the saves can't hide it.
#[test]
fn identical_saves_have_one_winner() {
    let state = State::default();
    for _ in 0..5 {
        for concurrent in [false, true] {
            race(&Pair::new(true), None, [&state, &state], concurrent);
        }
    }
}

/// A pre-push hook shares Git's stdout; what it prints is not a lost race.
#[cfg(unix)]
#[test]
fn a_chatty_pre_push_hook_does_not_lose_the_save() {
    use std::os::unix::fs::PermissionsExt;
    let pair = Pair::new(true);
    let hooks = pair.git[0].repo.join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("pre-push");
    std::fs::write(&hook, "#!/bin/sh\necho '=== checks ==='\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = hooks.to_str().unwrap();
    pair.git[0]
        .run(&["config", "core.hooksPath", path])
        .unwrap();
    let state = State::default();
    race(&pair, None, [&state, &state], false);
}
