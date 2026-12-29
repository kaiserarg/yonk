//! Tampering with the audit log is always reported: every edit, removal,
//! reorder or insertion of a record makes `verify`, `read_all` and `query`
//! fail. The one exception is dropping whole records from the end of a log
//! that has no anchor, which nothing in the file can reveal.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use serde_json::{json, Value};
use yonk_core::audit::{AuditLog, CheckRun, CheckStatus, Entry, EventKind, Query, Sealed, GENESIS};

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
        let dir = std::env::temp_dir().join(format!("yonk-prop-audit-{}-{n}", std::process::id()));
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

const AGENTS: [&str; 5] = ["alice", "bob", "zoë \"q\"", "back\\slash", "日本"];
const BRANCHES: [&str; 3] = ["agent/a", "agent/\"é\"", "修正"];
const FILES: [&str; 4] = ["src/a.ts", "src/b \"c\".py", "dir\\d.go", "データ.rs"];
const NOBODY: &str = "nobody";

fn note() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        ".{0,20}",
        "[a\n\r\t\"\\\\\u{1}\u{2028}é]{1,12}",
    ]
}

fn checks() -> impl Strategy<Value = Vec<CheckRun>> {
    let check = (
        select(vec!["verify", "tests \"unit\"", "検査"]),
        select(vec![
            CheckStatus::Pass,
            CheckStatus::Fail,
            CheckStatus::Skipped,
        ]),
        prop::option::of(any::<u64>()),
    )
        .prop_map(|(name, status, duration_ms)| CheckRun {
            name: name.into(),
            status,
            duration_ms,
        });
    prop::collection::vec(check, 0..3)
}

fn files(min: usize) -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(select(&FILES[..]).prop_map(String::from), min..4)
}

fn entry() -> impl Strategy<Value = Entry> {
    let agent = || select(&AGENTS[..]);
    let landing = (agent(), select(&BRANCHES[..]), "[0-9a-f]{8}", files(0)).prop_map(
        |(agent, branch, commit, files)| Entry {
            files,
            ..Entry::landing(agent, branch, "main", &commit, 0)
        },
    );
    let collision = (agent(), agent(), files(1))
        .prop_map(|(agent, other, files)| Entry::collision(agent, other, files, 0));
    let policies = prop::collection::vec(
        select(vec!["require-green", "no \"unsafe\""]).prop_map(String::from),
        0..3,
    );
    (
        prop_oneof![landing, collision],
        0u64..20,
        checks(),
        policies,
        note(),
    )
        .prop_map(|(entry, time, checks, policies, note)| Entry {
            time,
            checks,
            policies,
            note,
            ..entry
        })
}

fn entries() -> impl Strategy<Value = Vec<Entry>> {
    prop::collection::vec(entry(), 0..=12)
}

fn append_all(log: &AuditLog, entries: &[Entry]) -> Vec<Sealed> {
    entries
        .iter()
        .map(|e| log.append(e.clone()).unwrap())
        .collect()
}

/// The log's bytes; a log nothing was appended to has no file.
fn bytes_of(log: &AuditLog) -> Vec<u8> {
    fs::read(log.path()).unwrap_or_default()
}

/// The log's lines, each with its newline.
fn split(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .split_inclusive(|&b| b == b'\n')
        .map(<[u8]>::to_vec)
        .collect()
}

/// A forged record that follows `before` with a correct `seq`, `prev` and
/// hash, made by appending to a copy of the log.
fn forge_after(dir: &Path, before: &[Vec<u8>]) -> Vec<u8> {
    let copy = AuditLog::at(dir.join("forged.jsonl"));
    fs::write(copy.path(), before.concat()).unwrap();
    let forged = Entry::landing("mallory", "agent/m", "main", "bad", 7);
    copy.append(forged).unwrap();
    split(&bytes_of(&copy)).pop().unwrap()
}

fn assert_reported(log: &AuditLog, what: &str) -> Result<(), TestCaseError> {
    prop_assert!(log.verify().is_err(), "verify accepted {what}");
    prop_assert!(log.read_all().is_err(), "read_all accepted {what}");
    prop_assert!(
        log.query(&Query::default()).is_err(),
        "query accepted {what}"
    );
    Ok(())
}

fn assert_holds(log: &AuditLog, want: &[Sealed]) -> Result<(), TestCaseError> {
    let report = log.verify().unwrap();
    prop_assert_eq!(report.records, want.len() as u64);
    prop_assert_eq!(
        report.head.as_str(),
        want.last().map_or(GENESIS, |r| r.hash.as_str())
    );
    prop_assert_eq!(report.anchor, None);
    prop_assert_eq!(log.read_all().unwrap(), want);
    prop_assert_eq!(log.query(&Query::default()).unwrap(), want);
    Ok(())
}

fn queries() -> impl Strategy<Value = Query> {
    fn text(pool: &[&'static str]) -> impl Strategy<Value = Option<String>> {
        let mut pool = pool.to_vec();
        pool.push(NOBODY);
        prop::option::weighted(0.3, select(pool).prop_map(String::from))
    }
    (
        prop::option::weighted(
            0.3,
            select(vec![
                EventKind::Landing,
                EventKind::Collision,
                EventKind::Merge,
            ]),
        ),
        text(&AGENTS),
        text(&BRANCHES),
        text(&FILES),
        prop::option::weighted(0.3, 0u64..21),
        prop::option::weighted(0.3, 0u64..21),
        prop::option::weighted(0.3, 0usize..5),
    )
        .prop_map(|(kind, agent, branch, file, since, until, limit)| Query {
            kind,
            agent,
            branch,
            file,
            since,
            until,
            limit,
        })
}

/// The documented filter, written without `Query::matches`: the matches and
/// then the newest `limit` of them, oldest first.
fn expected(q: &Query, all: &[Sealed]) -> Vec<Sealed> {
    let mut hits = Vec::new();
    for r in all {
        let e = &r.entry;
        let misses = [
            matches!(q.kind, Some(k) if k != e.kind),
            matches!(&q.agent, Some(a) if *a != e.agent && *a != e.other_agent),
            matches!(&q.branch, Some(b) if *b != e.branch),
            matches!(&q.file, Some(f) if !e.files.contains(f)),
            matches!(q.since, Some(s) if e.time < s),
            matches!(q.until, Some(u) if e.time >= u),
        ];
        if !misses.contains(&true) {
            hits.push(r.clone());
        }
    }
    let keep = q.limit.unwrap_or(hits.len()).min(hits.len());
    hits.split_off(hits.len() - keep)
}

#[test]
fn untouched_log_verifies_and_queries() {
    let counts = Counts::default();
    let strategy = (entries(), prop::collection::vec(queries(), 1..6));
    TestRunner::new(config())
        .run(&strategy, |(entries, queries)| {
            let dir = Dir::new();
            let log = AuditLog::at(dir.join("audit.jsonl"));
            let sealed = append_all(&log, &entries);
            assert_holds(&log, &sealed)?;
            let read: Vec<Entry> = sealed.iter().map(|r| r.entry.clone()).collect();
            prop_assert_eq!(&read, &entries);
            counts.hit(if entries.is_empty() {
                "empty"
            } else {
                "non-empty"
            });
            for q in &queries {
                let want = expected(q, &sealed);
                if !want.is_empty() && want.len() < sealed.len() {
                    counts.hit("partial query");
                }
                if q.limit.is_some_and(|n| n > 0 && n == want.len()) {
                    counts.hit("limited query");
                }
                prop_assert_eq!(log.query(q).unwrap(), want, "{:?}", q);
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(5, &["empty"]);
    counts.at_least(100, &["non-empty", "partial query"]);
    counts.at_least(20, &["limited query"]);
}

/// A change to one field of a record. Never a no-op.
#[derive(Debug, Clone)]
enum Edit {
    /// Append `x` to one of the record's text fields.
    Text(Index),
    Time,
    Seq,
    Kind,
    Prev,
    Hash,
    /// Remove one of the record's optional fields.
    Remove(Index),
    AddKey,
}

impl Edit {
    fn apply(&self, line: &[u8]) -> Vec<u8> {
        let mut v: Value = serde_json::from_slice(line).unwrap();
        let o = v.as_object_mut().unwrap();
        match self {
            Edit::Text(i) => {
                let texts: Vec<String> = o
                    .iter()
                    .filter(|(_, v)| v.is_string())
                    .map(|(k, _)| k.clone())
                    .collect();
                let key = i.get(&texts);
                o[key] = json!(format!("{}x", o[key].as_str().unwrap()));
            }
            Edit::Time => o["time"] = json!(o["time"].as_u64().unwrap() + 1),
            Edit::Seq => o["seq"] = json!(o["seq"].as_u64().unwrap() + 1),
            Edit::Kind => {
                let landing = o["kind"] == "landing";
                o["kind"] = json!(if landing { "collision" } else { "landing" });
            }
            Edit::Prev => {
                let same = o["prev"] == "f".repeat(64);
                o["prev"] = json!(if same { "e" } else { "f" }.repeat(64));
            }
            Edit::Hash => {
                let hash = o["hash"].as_str().unwrap();
                let first = if hash.starts_with('0') { "1" } else { "0" };
                o["hash"] = json!(format!("{first}{}", &hash[1..]));
            }
            Edit::Remove(i) => {
                let optional: Vec<&str> = [
                    "branch", "target", "commit", "files", "checks", "policies", "outcome", "note",
                ]
                .into_iter()
                .filter(|k| o.contains_key(*k))
                .collect();
                o.remove(*i.get(&optional));
            }
            Edit::AddKey => {
                o.insert("approved_by".into(), json!("mallory"));
            }
        }
        let mut out = serde_json::to_vec(&v).unwrap();
        out.push(b'\n');
        out
    }
}

#[derive(Debug, Clone)]
enum Mutation {
    Edit(Index, Edit),
    /// Put a second, false value for a key before the true one.
    RepeatKey(Index),
    /// The same inside the record's first check.
    RepeatCheckKey(Index),
    Delete(Index),
    Swap(Index, Index),
    Duplicate(Index, Index),
    /// Insert an edited copy of a record that keeps the copied hash.
    ForgeStaleHash(Index, Index),
    /// Insert a record whose own `seq`, `prev` and hash are right.
    ForgeValidHash(Index),
    /// Cut the file at a byte.
    Cut(Index),
    /// Keep this many whole records.
    CutLines(Index),
}

fn mutation() -> impl Strategy<Value = Mutation> {
    let ix = any::<Index>;
    let edit = prop_oneof![
        3 => ix().prop_map(Edit::Text),
        1 => Just(Edit::Time),
        1 => Just(Edit::Seq),
        1 => Just(Edit::Kind),
        1 => Just(Edit::Prev),
        1 => Just(Edit::Hash),
        2 => ix().prop_map(Edit::Remove),
        1 => Just(Edit::AddKey),
    ];
    prop_oneof![
        4 => (ix(), edit).prop_map(|(i, e)| Mutation::Edit(i, e)),
        1 => ix().prop_map(Mutation::RepeatKey),
        2 => ix().prop_map(Mutation::RepeatCheckKey),
        2 => ix().prop_map(Mutation::Delete),
        1 => (ix(), ix()).prop_map(|(i, j)| Mutation::Swap(i, j)),
        1 => (ix(), ix()).prop_map(|(i, at)| Mutation::Duplicate(i, at)),
        1 => (ix(), ix()).prop_map(|(i, at)| Mutation::ForgeStaleHash(i, at)),
        1 => ix().prop_map(Mutation::ForgeValidHash),
        2 => ix().prop_map(Mutation::Cut),
        1 => ix().prop_map(Mutation::CutLines),
    ]
}

fn insert_after(line: &[u8], open: &str, extra: &str) -> Option<Vec<u8>> {
    let line = std::str::from_utf8(line).unwrap();
    // A quote inside a text field is escaped, so `open` only matches syntax.
    let at = line.find(open)? + open.len();
    Some(format!("{}{extra}{}", &line[..at], &line[at..]).into_bytes())
}

enum Outcome {
    /// Must be reported.
    Reported(&'static str, Vec<u8>),
    /// The exception: this many whole records are left, and nothing else.
    Prefix(Vec<u8>, usize),
}

/// The mutated file, or `None` when the mutation doesn't fit the log.
fn mutate(dir: &Path, lines: &[Vec<u8>], m: &Mutation) -> Option<Outcome> {
    use Outcome::{Prefix, Reported};
    let n = lines.len();
    if n == 0 {
        return None;
    }
    let mut new = lines.to_vec();
    let name = match m {
        Mutation::Edit(i, edit) => {
            let i = i.index(n);
            new[i] = edit.apply(&lines[i]);
            "edit"
        }
        Mutation::RepeatKey(i) => {
            let i = i.index(n);
            new[i] = insert_after(&lines[i], "{", r#""agent":"mallory","#)?;
            "repeat key"
        }
        Mutation::RepeatCheckKey(i) => {
            let i = i.index(n);
            new[i] = insert_after(&lines[i], r#""checks":[{"#, r#""status":"pass","#)?;
            "repeat check key"
        }
        Mutation::Delete(i) => {
            let i = i.index(n);
            new.remove(i);
            if i == n - 1 {
                return Some(Prefix(new.concat(), n - 1));
            }
            "delete"
        }
        Mutation::Swap(i, j) => {
            let (i, j) = (i.index(n), j.index(n));
            if i == j {
                return None;
            }
            new.swap(i, j);
            "swap"
        }
        Mutation::Duplicate(i, at) => {
            new.insert(at.index(n + 1), lines[i.index(n)].clone());
            "duplicate"
        }
        Mutation::ForgeStaleHash(i, at) => {
            let mut v: Value = serde_json::from_slice(&lines[i.index(n)]).unwrap();
            v["agent"] = json!("mallory");
            new.insert(at.index(n + 1), format!("{v}\n").into_bytes());
            "forge, stale hash"
        }
        Mutation::ForgeValidHash(at) => {
            // Never at the end: there it is simply a valid append, which an
            // unanchored log can't tell from yonk's own.
            let at = at.index(n);
            new.insert(at, forge_after(dir, &lines[..at]));
            "forge, valid hash"
        }
        Mutation::Cut(c) => {
            let mut bytes = lines.concat();
            bytes.truncate(c.index(bytes.len()));
            if bytes.last().map_or(true, |&b| b == b'\n') {
                let left = split(&bytes).len();
                return Some(Prefix(bytes, left));
            }
            // This may split a character, which is an I/O error (not UTF-8).
            return Some(Reported("cut mid-line", bytes));
        }
        Mutation::CutLines(k) => {
            let k = k.index(n);
            return Some(Prefix(lines[..k].concat(), k));
        }
    };
    Some(Reported(name, new.concat()))
}

#[test]
fn every_mutation_is_reported() {
    let counts = Counts::default();
    let strategy = (entries(), prop::collection::vec(mutation(), 1..6));
    TestRunner::new(config())
        .run(&strategy, |(entries, mutations)| {
            let dir = Dir::new();
            let log = AuditLog::at(dir.join("audit.jsonl"));
            let sealed = append_all(&log, &entries);
            let lines = split(&bytes_of(&log));
            prop_assert_eq!(lines.len(), sealed.len());
            for m in &mutations {
                match mutate(&dir, &lines, m) {
                    None => {}
                    Some(Outcome::Reported(name, bytes)) => {
                        counts.hit(name);
                        fs::write(log.path(), bytes).unwrap();
                        assert_reported(&log, &format!("{m:?}"))?;
                    }
                    // Nothing in the file says that later records existed.
                    Some(Outcome::Prefix(bytes, left)) => {
                        counts.hit("dropped tail");
                        fs::write(log.path(), bytes).unwrap();
                        assert_holds(&log, &sealed[..left])?;
                    }
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(
        20,
        &[
            "edit",
            "repeat key",
            "repeat check key",
            "delete",
            "swap",
            "duplicate",
            "forge, stale hash",
            "forge, valid hash",
            "cut mid-line",
            "dropped tail",
        ],
    );
}

#[derive(Debug, Clone, Copy)]
enum Splice {
    Overwrite,
    Insert,
    Append,
    Replace,
}

#[test]
fn garbage_never_panics() {
    let counts = Counts::default();
    let byte = prop_oneof![any::<u8>(), select(b"{}[]\",:\\\r\n 0".to_vec())];
    let splice = select(vec![
        Splice::Overwrite,
        Splice::Insert,
        Splice::Append,
        Splice::Replace,
    ]);
    let garbage = (splice, any::<Index>(), prop::collection::vec(byte, 0..40));
    let strategy = (entries(), prop::collection::vec(garbage, 1..4));
    TestRunner::new(config())
        .run(&strategy, |(entries, garbage)| {
            let dir = Dir::new();
            let log = AuditLog::at(dir.join("audit.jsonl"));
            let sealed = append_all(&log, &entries);
            let pristine = bytes_of(&log);
            for (splice, at, junk) in garbage {
                let mut bytes = pristine.clone();
                let at = at.index(bytes.len() + 1);
                match splice {
                    Splice::Overwrite => {
                        let end = (at + junk.len()).min(bytes.len());
                        bytes.splice(at..end, junk);
                    }
                    Splice::Insert => drop(bytes.splice(at..at, junk)),
                    Splice::Append => bytes.extend(junk),
                    Splice::Replace => bytes = junk,
                }
                fs::write(log.path(), &bytes).unwrap();
                // Not every splice is an error: a CRLF line ending changes
                // nothing, for one. But an accepted file must tell the truth.
                if log.verify().is_ok() {
                    let read = log.read_all().unwrap();
                    prop_assert!(sealed.starts_with(&read), "{:?}: {:?}", splice, read);
                    assert_holds(&log, &read)?;
                } else {
                    counts.hit("garbage reported");
                    assert_reported(&log, "garbage")?;
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(100, &["garbage reported"]);
}

fn git_init(dir: &Path) {
    let mut cmd = Command::new("git");
    cmd.args(["init", "-q"]).current_dir(dir);
    for var in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(var);
    }
    assert!(cmd.status().unwrap().success());
}

#[test]
fn anchored_log_reports_truncation() {
    // Fewer cases than the rest: every append and every read of an anchored
    // log spawns git, several times.
    let config = Config {
        cases: (config().cases / 16).max(12),
        ..config()
    };
    let counts = Counts::default();
    TestRunner::new(config)
        .run(&prop::collection::vec(entry(), 1..=4), |entries| {
            let dir = Dir::new();
            git_init(&dir);
            let log = AuditLog::for_git_dir(&dir.join(".git"));
            let sealed = append_all(&log, &entries);
            let n = sealed.len();
            let report = log.verify().unwrap();
            prop_assert_eq!(report.records, n as u64);
            prop_assert_eq!(&report.head, &sealed[n - 1].hash);
            prop_assert_eq!(report.anchor.map(|a| a.seq), Some(n as u64 - 1));
            prop_assert_eq!(&log.read_all().unwrap(), &sealed);

            let lines = split(&bytes_of(&log));
            let unanchored = AuditLog::at(log.path().to_path_buf());
            for k in 0..n {
                fs::write(log.path(), lines[..k].concat()).unwrap();
                assert_reported(&log, &format!("{k} of {n} records"))?;
                assert_holds(&unanchored, &sealed[..k])?;
                counts.hit("truncated");
            }
            // A last record replaced by a valid one breaks only the anchor.
            let mut forged = lines[..n - 1].to_vec();
            forged.push(forge_after(&dir, &lines[..n - 1]));
            fs::write(log.path(), forged.concat()).unwrap();
            prop_assert!(unanchored.verify().is_ok());
            assert_reported(&log, "a replaced last record")?;

            fs::remove_file(log.path()).unwrap();
            assert_reported(&log, "a deleted log")
        })
        .unwrap();
    counts.at_least(12, &["truncated"]);
}
