//! Check the heads-up queue against an in-memory model: no note is lost,
//! repeated or delivered to another agent, whatever else is in the files.
use std::{
    cell::Cell,
    fmt,
    fs::{self, File},
    io::Write,
};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::headsup::queue::{note_id, queue_file_stem, Change, Note, NoteTarget, Queue};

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

/// Different agent ids that a careless file name would mix up.
fn confusable() -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = [
        ("Agent-B", "agent-b"),
        ("wt/Lane", "wt/lane"),
        ("a/b", "a_b"),
        ("a/b", "a\\b"),
        ("wt/x.1", "wt/x_1"),
        ("naïve", "naive"),
        (".hidden", "hidden"),
        ("", ".."),
        ("a", "a.jsonl"),
    ]
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .into();
    pairs.push(("x".repeat(100), "x".repeat(101)));
    let tail = "/deep".repeat(60);
    pairs.push((format!("a{tail}"), format!("b{tail}")));
    pairs.push(("a/b".to_string(), queue_file_stem("a/b")));
    pairs
}

fn random_id() -> impl Strategy<Value = String> {
    "[A-Za-z0-9._/~é-]{0,8}"
}

/// 2 to 4 distinct agent ids, the first two confusable.
fn agents() -> impl Strategy<Value = Vec<String>> {
    let pair = prop_oneof![
        1 => Just(("Agent-B".to_string(), "agent-b".to_string())),
        4 => prop::sample::select(confusable()),
    ];
    (pair, prop::collection::vec(random_id(), 0..3)).prop_map(|((a, b), extra)| {
        let mut ids = vec![a, b];
        for id in extra {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    })
}

/// The parts of a note that its id covers, for one of a few keys, so ids
/// repeat often. Keys from 6 up are never queued.
fn content(key: u8) -> (String, String, String, String) {
    (
        format!("agent/{}", key % 2),
        format!("src/é.rs::f{}", key / 2),
        "signature".to_string(),
        "src/b.rs::\"g\"".to_string(),
    )
}

fn id_of(key: u8) -> String {
    let (branch, entity, kind, target) = content(key);
    note_id(&branch, &entity, &kind, &target)
}

/// Text that is awkward inside a line-based file.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(vec![
            "fn f(a: &str) -> \"q\"",
            "two\nlines\r\n",
            "\r",
            "sep\u{2028}\u{85}\0",
            "naïve 🦀 \\",
            "",
        ])
        .prop_map(str::to_string),
        any::<String>(),
    ]
}

/// A note for agent number `.0`; `to_agent` is filled in once agents are known.
fn note() -> impl Strategy<Value = (usize, Note)> {
    (
        0usize..12,
        0u8..6,
        0u64..20,
        text(),
        prop::option::of(text()),
        prop::option::of(text()),
        prop::option::of(any::<u32>()),
    )
        .prop_map(|(to, key, created, from, before, after, line)| {
            let (branch, entity, kind, target) = content(key);
            let change = Change {
                entity,
                kind,
                before,
                after,
            };
            let target = NoteTarget {
                entity: target,
                line,
            };
            (to, Note::new("", &from, &branch, change, target, created))
        })
}

fn blank(line: &[u8]) -> bool {
    line.iter().all(u8::is_ascii_whitespace)
}

/// One non-blank line that is not a note: truncated, garbage or another shape.
fn bad_line() -> impl Strategy<Value = Bytes> {
    let json = || note().prop_map(|(_, n)| serde_json::to_vec(&n).unwrap());
    prop_oneof![
        // A write cut short, possibly inside a UTF-8 character.
        3 => (json(), any::<prop::sample::Index>()).prop_map(|(mut j, at)| {
            j.truncate(1 + at.index(j.len() - 1));
            j
        }),
        // A whole note but for one invalid byte inside a string.
        2 => json().prop_map(|mut j| {
            let key = b"\"from_agent\":\"";
            let at = j.windows(key.len()).position(|w| w == key).unwrap() + key.len();
            j.insert(at, 0xff);
            j
        }),
        2 => prop::sample::select(vec![
            &b"{\"id\":\"x\"}"[..], b"null", b"[]", b"{bad\r", b"\xc2\xa0",
        ])
        .prop_map(<[u8]>::to_vec),
        2 => prop::collection::vec(any::<u8>(), 1..20),
    ]
    .prop_filter("one non-blank line that is not a note", |l| {
        !l.contains(&b'\n') && !blank(l) && serde_json::from_slice::<Note>(l).is_err()
    })
    .prop_map(Bytes)
}

/// Raw bytes that print as an escaped string in a shrunk case.
#[derive(Clone, PartialEq)]
struct Bytes(Vec<u8>);

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "b\"{}\"", self.0.escape_ascii())
    }
}

/// One step. Agents are numbers, taken modulo the number of agents.
#[derive(Debug, Clone)]
enum Op {
    Enqueue(Vec<(usize, Note)>),
    Mark {
        agent: usize,
        keys: Vec<u8>,
        now: u64,
    },
    Pending(usize),
    Prune(u64),
    Bad {
        agent: usize,
        line: Bytes,
        newline: bool,
    },
}

fn op() -> impl Strategy<Value = Op> {
    let agent = 0usize..12;
    prop_oneof![
        5 => prop::collection::vec(note(), 0..5).prop_map(Op::Enqueue),
        7 => (agent.clone(), prop::collection::vec(0u8..8, 0..10), 0u64..100)
            .prop_map(|(agent, keys, now)| Op::Mark { agent, keys, now }),
        1 => agent.clone().prop_map(Op::Pending),
        2 => (0u64..25).prop_map(Op::Prune),
        3 => (agent, bad_line(), any::<bool>())
            .prop_map(|(agent, line, newline)| Op::Bad { agent, line, newline }),
    ]
}

/// A line of the model's queue.
#[derive(Debug, Clone)]
enum Line {
    Good(Box<Note>),
    Bad(Bytes),
}

impl Line {
    fn good(&self) -> Option<&Note> {
        match self {
            Line::Good(n) => Some(n),
            Line::Bad(_) => None,
        }
    }
}

/// The interesting things a case can do, with the least number of cases (of
/// at least 256) that must do each: about half of what the fixed seed gives.
const FLOORS: [(&str, u32); 8] = [
    ("repeat skipped while undelivered", 50),
    ("repeat skipped after delivery", 8),
    ("one id queued for two agents", 65),
    ("second mark on a delivered note", 13),
    ("rewrite with a bad line present", 50),
    ("prune drops one note and keeps another", 14),
    ("prune removes a bad line", 45),
    ("ids differing only in case, both with notes", 25),
];
const REPEAT_PENDING: usize = 0;
const REPEAT_DELIVERED: usize = 1;
const ID_FOR_TWO: usize = 2;
const SECOND_MARK: usize = 3;
const REWRITE_WITH_BAD: usize = 4;
const PRUNE_SPLITS: usize = 5;
const PRUNE_BAD: usize = 6;
const CASE_PAIR: usize = 7;

type Seen = [bool; FLOORS.len()];

/// Append `line` the way another writer would: on a line of its own.
fn append(q: &Queue, agent: &str, line: &[u8], newline: bool) {
    fs::create_dir_all(q.dir()).unwrap();
    let path = q.file_for(agent);
    let old = fs::read(&path).unwrap_or_default();
    let mut buf = Vec::new();
    // Two fragments on one line could add up to a valid note.
    if old.last().is_some_and(|b| *b != b'\n') {
        buf.push(b'\n');
    }
    buf.extend_from_slice(line);
    if newline {
        buf.push(b'\n');
    }
    File::options()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(&buf)
        .unwrap();
}

/// Every agent's queue, read through a fresh handle, equals the model.
fn check(q: &Queue, agents: &[String], model: &[Vec<Line>]) -> Result<(), TestCaseError> {
    let q = Queue::at(q.dir().to_path_buf());
    for (agent, lines) in agents.iter().zip(model) {
        let want: Vec<Note> = lines.iter().filter_map(Line::good).cloned().collect();
        let notes = q.notes(agent).unwrap();
        prop_assert!(notes.iter().all(|n| n.to_agent == *agent), "misdelivered");
        prop_assert_eq!(&notes, &want, "notes of {:?}", agent);
        let mut undelivered = want;
        undelivered.retain(|n| n.delivered.is_none());
        prop_assert_eq!(q.pending(agent).unwrap(), undelivered, "of {:?}", agent);

        // The file itself: bad lines are kept byte for byte, in place.
        let path = q.file_for(agent);
        let bytes = if path.exists() {
            fs::read(path).unwrap()
        } else {
            Vec::new()
        };
        let on_disk: Vec<&[u8]> = bytes.split(|b| *b == b'\n').filter(|l| !blank(l)).collect();
        prop_assert_eq!(on_disk.len(), lines.len(), "lines of {:?}", agent);
        for (got, want) in on_disk.into_iter().zip(lines) {
            match want {
                Line::Bad(b) => prop_assert_eq!(&Bytes(got.to_vec()), b),
                Line::Good(n) => {
                    prop_assert_eq!(&serde_json::from_slice::<Note>(got).unwrap(), &**n)
                }
            }
        }
    }
    Ok(())
}

fn run_case(agents: &[String], ops: Vec<Op>) -> Result<Seen, TestCaseError> {
    let dir = TempDir::new("prop-headsup");
    let q = Queue::for_git_dir(&dir);
    let mut model: Vec<Vec<Line>> = vec![Vec::new(); agents.len()];
    let mut seen: Seen = Default::default();
    let has_bad = |lines: &[Line]| lines.iter().any(|l| l.good().is_none());

    for op in ops {
        match op {
            Op::Enqueue(batch) => {
                let mut notes = Vec::new();
                let mut want = 0;
                for (to, mut n) in batch {
                    let to = to % agents.len();
                    n.to_agent = agents[to].clone();
                    notes.push(n.clone());
                    let old = model[to]
                        .iter()
                        .filter_map(Line::good)
                        .find(|o| o.id == n.id);
                    if let Some(old) = old {
                        seen[if old.delivered.is_some() {
                            REPEAT_DELIVERED
                        } else {
                            REPEAT_PENDING
                        }] = true;
                        continue;
                    }
                    seen[ID_FOR_TWO] |= model
                        .iter()
                        .flatten()
                        .filter_map(Line::good)
                        .any(|o| o.id == n.id);
                    seen[REWRITE_WITH_BAD] |= has_bad(&model[to]);
                    model[to].push(Line::Good(Box::new(n)));
                    want += 1;
                }
                prop_assert_eq!(q.enqueue(&notes).unwrap(), want, "enqueue count");
            }
            Op::Mark { agent, keys, now } => {
                let agent = agent % agents.len();
                let ids: Vec<String> = keys.into_iter().map(id_of).collect();
                let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                let bad = has_bad(&model[agent]);
                let mut want = 0;
                for l in &mut model[agent] {
                    let Line::Good(n) = l else { continue };
                    if !ids.contains(&n.id.as_str()) {
                        continue;
                    }
                    if n.delivered.is_some() {
                        seen[SECOND_MARK] = true;
                    } else {
                        n.delivered = Some(now);
                        want += 1;
                        seen[REWRITE_WITH_BAD] |= bad;
                    }
                }
                let got = q.mark_delivered(&agents[agent], &ids, now).unwrap();
                prop_assert_eq!(got, want, "mark_delivered count");
            }
            // `check` compares the result; this one uses the long-lived handle.
            Op::Pending(agent) => {
                let agent = agent % agents.len();
                let got = q.pending(&agents[agent]).unwrap();
                let want = model[agent]
                    .iter()
                    .filter_map(Line::good)
                    .filter(|n| n.delivered.is_none());
                prop_assert!(got.iter().eq(want), "pending of {:?}", agents[agent]);
            }
            Op::Prune(cutoff) => {
                let mut dropped = 0;
                for lines in &mut model {
                    seen[PRUNE_BAD] |= has_bad(lines);
                    let before = lines.iter().filter_map(Line::good).count();
                    lines.retain(|l| l.good().is_some_and(|n| n.created >= cutoff));
                    dropped += before - lines.len();
                    seen[PRUNE_SPLITS] |= before > lines.len() && !lines.is_empty();
                }
                prop_assert_eq!(q.prune(cutoff).unwrap(), dropped, "prune count");
            }
            Op::Bad {
                agent,
                line,
                newline,
            } => {
                let agent = agent % agents.len();
                append(&q, &agents[agent], &line.0, newline);
                model[agent].push(Line::Bad(line));
            }
        }
        check(&q, agents, &model)?;
        // The confusable pair comes first.
        seen[CASE_PAIR] |= agents[0].eq_ignore_ascii_case(&agents[1])
            && model[..2]
                .iter()
                .all(|lines| lines.iter().any(|l| l.good().is_some()));
    }
    Ok(seen)
}

#[test]
fn queue_matches_the_model() {
    let counts: [Cell<u32>; FLOORS.len()] = Default::default();
    let strategy = (agents(), prop::collection::vec(op(), 4..17));
    TestRunner::new(config())
        .run(&strategy, |(agents, ops)| {
            let seen = run_case(&agents, ops)?;
            for (count, seen) in counts.iter().zip(seen) {
                count.set(count.get() + u32::from(seen));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    for ((what, floor), count) in FLOORS.iter().zip(&counts) {
        println!("{what}: {} cases", count.get());
        assert!(
            count.get() >= *floor,
            "{what}: only {} cases, want {floor}",
            count.get()
        );
    }
}

/// Different ids get different files, directly inside the queue directory.
///
/// Names are compared ignoring ASCII case because the file systems of macOS
/// and Windows usually do: there `Agent-B.jsonl` and `agent-b.jsonl` are one
/// file. So the queue uses an id as its file name only if it has no uppercase
/// letter; any other id gets a hash of its exact bytes as a suffix. File names
/// are pure ASCII, so Unicode case folding and normalization don't matter.
fn check_distinct(a: &str, b: &str) -> Result<(), TestCaseError> {
    let q = Queue::at("queues".into());
    let mut names = Vec::new();
    for id in [a, b] {
        let path = q.file_for(id);
        prop_assert_eq!(path.parent(), Some(q.dir()), "{:?} escapes", id);
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        prop_assert!(name.is_ascii(), "{:?} -> {:?}", id, name);
        let stem = name.strip_suffix(".jsonl").unwrap();
        prop_assert!(!stem.is_empty() && stem.len() <= 100, "{:?}", name);
        names.push(name);
    }
    if a != b {
        prop_assert!(
            !names[0].eq_ignore_ascii_case(&names[1]),
            "{a:?} and {b:?} share {names:?}"
        );
    }
    Ok(())
}

#[test]
fn distinct_ids_never_share_a_file() {
    for (a, b) in confusable() {
        assert_ne!(a, b);
        check_distinct(&a, &b).unwrap_or_else(|e| panic!("{e}"));
    }
    let flips = Cell::new(0u32);
    let id = || prop_oneof![3 => random_id(), 1 => any::<String>()];
    TestRunner::new(config())
        .run(&(id(), id()), |(a, b)| {
            check_distinct(&a, &b)?;
            let flipped: String = a
                .chars()
                .map(|c| {
                    if c.is_ascii_lowercase() {
                        c.to_ascii_uppercase()
                    } else {
                        c.to_ascii_lowercase()
                    }
                })
                .collect();
            flips.set(flips.get() + u32::from(flipped != a));
            check_distinct(&a, &flipped)
        })
        .unwrap_or_else(|e| panic!("{e}"));
    println!("ids with a case-flipped twin: {}", flips.get());
    assert!(flips.get() >= 100, "only {} flips", flips.get());
}
