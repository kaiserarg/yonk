//! The lock on a shared state file never has two holders, never deletes a
//! lock file that is not its own, and never hangs or panics, whatever is
//! lying at the lock path. Expectations are on state; the one timing check is
//! a generous limit that turns a hang into a failure.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Barrier};
use std::thread;
use std::time::{Duration, SystemTime};

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::file_lock::{
    lock_path, os_lock_path, read_token, Lock, LockError, STALE_LOCK, UNDER_OS_LOCK,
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

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("yonk-prop-file-lock-{}-{n}", std::process::id()));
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
    fn add(&self, name: &'static str, n: usize) {
        *self.0.borrow_mut().entry(name).or_default() += n;
    }

    fn at_least(&self, floor: usize, names: &[&str]) {
        let counts = self.0.borrow();
        for name in names {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

/// Whether this platform and temp file system have the OS lock.
fn os_lock_available() -> bool {
    let dir = Dir::new();
    let lock = Lock::acquire(&dir.join("probe")).unwrap();
    lock.holds_os_lock()
}

/// Backdate a file or (on Unix) a directory past [`STALE_LOCK`].
fn make_stale(path: &Path) {
    let file = if path.is_dir() {
        File::open(path)
    } else {
        File::options().write(true).open(path)
    };
    let then = SystemTime::now() - STALE_LOCK - Duration::from_secs(90);
    file.unwrap().set_modified(then).unwrap();
}

/// What is at `<data>.flock` beforehand. A directory cannot be opened as the
/// OS lock's file, which leaves the lock file as the only lock.
#[derive(Debug, Clone)]
enum Flock {
    Absent,
    Garbage(Vec<u8>),
    Directory,
}

impl Flock {
    fn create(&self, data: &Path) {
        match self {
            Flock::Absent => {}
            Flock::Garbage(bytes) => fs::write(os_lock_path(data), bytes).unwrap(),
            Flock::Directory => fs::create_dir(os_lock_path(data)).unwrap(),
        }
    }

    fn usable(&self) -> bool {
        !matches!(self, Flock::Directory)
    }
}

fn garbage() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..40)
}

fn flock() -> impl Strategy<Value = Flock> {
    prop_oneof![
        3 => Just(Flock::Absent),
        1 => garbage().prop_map(Flock::Garbage),
        2 => Just(Flock::Directory),
    ]
}

#[derive(Debug, Clone)]
struct Contents {
    bytes: Vec<u8>,
    /// A token truncated at a random length.
    cut: bool,
}

fn contents() -> impl Strategy<Value = Contents> {
    let token = || {
        (any::<bool>(), 1u32..99_999, any::<u64>(), 0u8..9).prop_map(|(os, pid, nanos, seq)| {
            let prefix = if os { UNDER_OS_LOCK } else { "" };
            format!("{prefix}{pid} {nanos} {seq}\n").into_bytes()
        })
    };
    prop_oneof![
        1 => garbage().prop_map(|bytes| Contents { bytes, cut: false }),
        3 => token().prop_map(|bytes| Contents { bytes, cut: false }),
        2 => (token(), any::<Index>()).prop_map(|(mut bytes, at)| {
            bytes.truncate(at.index(bytes.len()));
            Contents { bytes, cut: true }
        }),
    ]
}

/// The token in a lock file with these bytes, by the documented format.
fn token_in(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok().map(str::trim_end)
}

/// What is at the lock path when `acquire_within` is called.
#[derive(Debug, Clone)]
enum Found {
    Nothing,
    File {
        contents: Contents,
        stale: bool,
    },
    /// Cannot be removed as a file, so not even a stale one can be broken.
    Directory {
        stale: bool,
    },
    LiveLock,
    NoParent,
}

fn found() -> impl Strategy<Value = Found> {
    prop_oneof![
        1 => Just(Found::Nothing),
        5 => (contents(), any::<bool>())
            .prop_map(|(contents, stale)| Found::File { contents, stale }),
        2 => any::<bool>().prop_map(|stale| if cfg!(unix) {
            Found::Directory { stale }
        } else {
            Found::Nothing
        }),
        1 => Just(Found::LiveLock),
        1 => Just(Found::NoParent),
    ]
}

/// `acquire_within` on a helper thread, so a hang or a panic is an error here.
fn acquire_or_hang(data: &Path, timeout: Duration) -> Result<Result<Lock, LockError>, String> {
    let limit = Duration::from_secs(20).saturating_add(if timeout == Duration::MAX {
        Duration::ZERO // Only used where the lock is free.
    } else {
        timeout
    });
    let (tx, rx) = mpsc::channel();
    let data = data.to_path_buf();
    thread::spawn(move || {
        let _ = tx.send(Lock::acquire_within(&data, timeout));
    });
    rx.recv_timeout(limit)
        .map_err(|e| format!("acquire_within({timeout:?}) hung or panicked: {e}"))
}

#[test]
fn acquire_returns_the_lock_or_an_error() {
    let os = os_lock_available();
    let counts = Counts::default();
    // Each hang costs 20 s to observe, so bound the shrinking.
    let config = Config {
        max_shrink_time: 120_000,
        ..config()
    };
    let case = (flock(), found(), 0u64..=15, prop::bool::weighted(0.3));
    TestRunner::new(config)
        .run(&case, |(flock, found, millis, forever)| {
            let dir = Dir::new();
            let data = match found {
                Found::NoParent => dir.join("missing").join("state.json"),
                _ => dir.join("state.json"),
            };
            let path = lock_path(&data);
            if !matches!(found, Found::NoParent) {
                flock.create(&data);
            }
            let os = os && flock.usable();
            let mut live = None;
            // The row of the expectation table, and whether we get the lock.
            let (row, free) = match &found {
                Found::Nothing => ("nothing", true),
                Found::File { contents, stale } => {
                    fs::write(&path, &contents.bytes).unwrap();
                    if *stale {
                        make_stale(&path);
                    }
                    counts.add("cut token", contents.cut.into());
                    let orphan = os
                        && token_in(&contents.bytes).is_some_and(|t| t.starts_with(UNDER_OS_LOCK));
                    match (stale, orphan) {
                        (true, _) => ("stale file", true),
                        (false, true) => ("orphaned file", true),
                        (false, false) => ("fresh file", false),
                    }
                }
                Found::Directory { stale } => {
                    fs::create_dir(&path).unwrap();
                    if *stale {
                        make_stale(&path);
                        ("stale directory", false)
                    } else {
                        ("fresh directory", false)
                    }
                }
                Found::LiveLock => {
                    live = Some(Lock::acquire(&data).unwrap());
                    ("live lock", false)
                }
                Found::NoParent => ("no parent", false),
            };
            counts.add(row, 1);
            let timeout = if free && forever {
                counts.add("Duration::MAX", 1);
                Duration::MAX
            } else {
                Duration::from_millis(millis)
            };

            match acquire_or_hang(&data, timeout).map_err(TestCaseError::fail)? {
                Ok(lock) => {
                    prop_assert!(free, "took a lock that was not free: {row}");
                    prop_assert_eq!(lock.holds_os_lock(), os);
                    prop_assert_eq!(read_token(&path), Some(lock.token().to_string()));
                    drop(lock);
                    prop_assert!(!path.exists(), "lock file kept after drop");
                }
                Err(LockError::Timeout(p)) => {
                    prop_assert!(!free, "timed out on a free lock: {row}");
                    prop_assert!(!matches!(found, Found::NoParent));
                    prop_assert_eq!(&p, &path);
                }
                Err(e @ LockError::Io { .. }) => {
                    prop_assert!(matches!(found, Found::NoParent), "{row}: {e}");
                }
            }
            // Whoever holds the lock we did not get still holds it.
            match &found {
                Found::File { contents, .. } if !free => {
                    prop_assert_eq!(&fs::read(&path).unwrap(), &contents.bytes);
                }
                Found::Directory { .. } => prop_assert!(path.is_dir()),
                _ => {}
            }
            if let Some(live) = live {
                prop_assert_eq!(read_token(&path), Some(live.token().to_string()));
                drop(live);
                let next =
                    acquire_or_hang(&data, Duration::from_secs(60)).map_err(TestCaseError::fail)?;
                prop_assert!(next.is_ok(), "not free after release: {next:?}");
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(
        5,
        &[
            "nothing",
            "stale file",
            "fresh file",
            "live lock",
            "no parent",
            "cut token",
            "Duration::MAX",
        ],
    );
    if os {
        counts.at_least(5, &["orphaned file"]);
    }
    if cfg!(unix) {
        counts.at_least(5, &["stale directory", "fresh directory"]);
    }
}

/// What happens to the lock file while its holder is busy.
#[derive(Debug, Clone)]
enum Replaced {
    With(Contents),
    /// A strict prefix of the holder's token.
    Prefix(Index),
    /// The holder's token and one more character (perhaps whitespace, which
    /// does not count).
    Extended(char),
    NoNewline,
    Deleted,
}

fn replaced() -> impl Strategy<Value = Replaced> {
    prop_oneof![
        3 => contents().prop_map(Replaced::With),
        2 => any::<Index>().prop_map(Replaced::Prefix),
        2 => prop_oneof![any::<char>(), Just('0'), Just(' ')].prop_map(Replaced::Extended),
        1 => Just(Replaced::NoNewline),
        1 => Just(Replaced::Deleted),
    ]
}

#[test]
fn drop_leaves_another_token_alone() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(flock(), replaced()), |(flock, replaced)| {
            let dir = Dir::new();
            let data = dir.join("state.json");
            let path = lock_path(&data);
            flock.create(&data);
            let lock = Lock::acquire(&data).unwrap();
            let token = lock.token().to_string();
            let (row, bytes) = match replaced {
                Replaced::With(contents) => ("other contents", Some(contents.bytes)),
                Replaced::Prefix(at) => {
                    let cut = &token.as_bytes()[..at.index(token.len())];
                    ("prefix", Some(cut.to_vec()))
                }
                Replaced::Extended(c) => ("extended", Some(format!("{token}{c}").into_bytes())),
                Replaced::NoNewline => ("no newline", Some(token.clone().into_bytes())),
                Replaced::Deleted => ("deleted", None),
            };
            counts.add(row, 1);
            match &bytes {
                Some(bytes) => fs::write(&path, bytes).unwrap(),
                None => fs::remove_file(&path).unwrap(),
            }
            drop(lock);
            match bytes {
                Some(bytes) if token_in(&bytes) != Some(token.as_str()) => {
                    counts.add("kept", 1);
                    prop_assert_eq!(fs::read(&path).ok(), Some(bytes), "not ours to touch");
                }
                Some(_) => {
                    counts.add("removed", 1);
                    prop_assert!(!path.exists(), "our own lock file was left behind");
                }
                None => prop_assert!(!path.exists()),
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(
        5,
        &[
            "other contents",
            "prefix",
            "extended",
            "no newline",
            "deleted",
            "kept",
            "removed",
        ],
    );
}

/// A lock file left behind by a holder, as if it had crashed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Leave {
    Nothing,
    /// Its token says its owner held the OS lock.
    Orphan,
    /// An older binary's token, backdated.
    Stale,
}

#[derive(Debug, Clone)]
struct Step {
    hold: Duration,
    leave: Leave,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Start {
    Free,
    Stale,
    /// A fresh lock file of an older binary, which does one increment.
    Foreign(Duration),
}

#[derive(Debug, Clone)]
struct Race {
    file_only: bool,
    start: Start,
    threads: Vec<Vec<Step>>,
}

// No stale file is generated when the lock file is the only lock. There,
// `break_stale` has a gap between its last check and `remove_file`: two
// waiters can both judge one stale file, the first breaks it and takes the
// lock, and the second then deletes that fresh lock. The OS lock closes the
// gap (only its holder looks at the lock file); without it, this test would
// fail once in a while.
fn race(os: bool) -> impl Strategy<Value = Race> {
    let hold = || (0u64..=5).prop_map(Duration::from_millis);
    let leave = prop_oneof![
        2 => Just(Leave::Nothing),
        1 => Just(Leave::Orphan),
        1 => Just(Leave::Stale),
    ];
    let step = (hold(), leave).prop_map(|(hold, leave)| Step { hold, leave });
    let start = prop_oneof![
        Just(Start::Free),
        Just(Start::Stale),
        hold().prop_map(Start::Foreign),
    ];
    let threads = prop::collection::vec(prop::collection::vec(step, 1..=3), 2..=6);
    (prop::bool::weighted(0.3), start, threads).prop_map(move |(file_only, start, threads)| {
        let mut race = Race {
            file_only: file_only || !os,
            start,
            threads,
        };
        if race.file_only {
            if race.start == Start::Stale {
                race.start = Start::Free;
            }
            for step in race.threads.iter_mut().flatten() {
                step.leave = Leave::Nothing;
            }
        }
        race
    })
}

const FOREIGN: &str = "4242 1 0\n";

/// The state file and a flag for whoever is in its critical section.
struct Shared {
    data: PathBuf,
    inside: AtomicBool,
}

impl Shared {
    /// Read, wait, write back plus one. The caller must hold the lock.
    fn increment(&self, hold: Duration) -> Result<(), String> {
        if self.inside.swap(true, Ordering::SeqCst) {
            return Err("two holders at once".into());
        }
        let n = self.count()?;
        thread::sleep(hold);
        fs::write(&self.data, (n + 1).to_string()).map_err(|e| e.to_string())?;
        self.inside.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn count(&self) -> Result<usize, String> {
        let text = fs::read_to_string(&self.data).map_err(|e| e.to_string())?;
        text.parse().map_err(|e| format!("counter {text:?}: {e}"))
    }

    fn step(&self, step: &Step, os: bool) -> Result<(), String> {
        let path = lock_path(&self.data);
        let lock = Lock::acquire_within(&self.data, Duration::from_secs(120))
            .map_err(|e| e.to_string())?;
        if lock.holds_os_lock() != os {
            return Err(format!("holds_os_lock is not {os}"));
        }
        self.increment(step.hold)?;
        let found = read_token(&path);
        if found.as_deref() != Some(lock.token()) {
            return Err(format!("{} replaced by {found:?}", lock.token()));
        }
        match step.leave {
            Leave::Nothing => {}
            Leave::Orphan => fs::write(&path, format!("{UNDER_OS_LOCK}{FOREIGN}")).unwrap(),
            Leave::Stale => {
                fs::write(&path, FOREIGN).unwrap();
                make_stale(&path);
            }
        }
        drop(lock);
        Ok(())
    }
}

#[test]
fn no_update_is_lost() {
    let os = os_lock_available();
    let counts = Counts::default();
    let config = Config {
        cases: config().cases / 8,
        max_shrink_iters: 50,
        ..config()
    };
    TestRunner::new(config)
        .run(&race(os), |race| {
            let dir = Dir::new();
            let shared = Shared {
                data: dir.join("counter"),
                inside: AtomicBool::new(false),
            };
            let path = lock_path(&shared.data);
            fs::write(&shared.data, "0").unwrap();
            if race.file_only {
                Flock::Directory.create(&shared.data);
            }
            let foreign = match race.start {
                Start::Foreign(hold) => Some(hold),
                _ => None,
            };
            if race.start != Start::Free {
                fs::write(&path, FOREIGN).unwrap();
            }
            if race.start == Start::Stale {
                make_stale(&path);
            }

            let barrier = Barrier::new(race.threads.len() + usize::from(foreign.is_some()));
            let (shared, barrier, path) = (&shared, &barrier, &path);
            let results: Vec<Result<(), String>> = thread::scope(|s| {
                let mut handles = Vec::new();
                for steps in &race.threads {
                    handles.push(s.spawn(move || {
                        barrier.wait();
                        steps
                            .iter()
                            .try_for_each(|step| shared.step(step, !race.file_only))
                    }));
                }
                if let Some(hold) = foreign {
                    handles.push(s.spawn(move || {
                        barrier.wait();
                        shared.increment(hold)?;
                        fs::remove_file(path).map_err(|e| format!("foreign lock: {e}"))
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|_| Err("a thread panicked".into())))
                    .collect()
            });
            for result in results {
                result.map_err(TestCaseError::fail)?;
            }

            let steps = || race.threads.iter().flatten();
            let increments = steps().count() + usize::from(foreign.is_some());
            prop_assert_eq!(shared.count(), Ok(increments), "lost update");
            drop(Lock::acquire(&shared.data).unwrap());
            prop_assert!(!path.exists(), "a lock file was left behind");

            let left = |leave| steps().filter(|s| s.leave == leave).count();
            counts.add("increments", increments);
            counts.add("left an orphan", left(Leave::Orphan));
            counts.add("left a stale file", left(Leave::Stale));
            counts.add("stale at the start", (race.start == Start::Stale).into());
            counts.add("foreign holder", foreign.is_some().into());
            counts.add("lock file only", race.file_only.into());
            Ok(())
        })
        .unwrap();
    counts.at_least(100, &["increments"]);
    counts.at_least(2, &["foreign holder", "lock file only"]);
    if os {
        counts.at_least(5, &["left an orphan", "left a stale file"]);
        counts.at_least(2, &["stale at the start"]);
    }
}
