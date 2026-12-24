//! One lock for every shared state file Yonk read-modify-writes: the claim
//! board, the audit log, the heads-up queues and the env port registry
//! (bead yonk-5359). Each of them used to carry its own copy of this code.
//!
//! [`Lock::acquire`] on a data file `<data>` serializes its writers:
//!
//! - Waiters queue on an OS advisory lock (`flock` on `<data>.flock`, a file
//!   that is never removed). They sleep in the kernel and wake as soon as the
//!   holder releases, and the kernel releases the lock when its holder dies,
//!   so among current binaries no one has to judge a lock stale.
//! - Inside the OS lock, the holder still takes the lock file `<data>.lock`
//!   (created with `create_new`, holding a token unique to this
//!   acquisition). Mutual exclusion rests on it alone, so older yonk
//!   binaries (which only know the lock file) and platforms or file systems
//!   without `flock` stay safe.
//! - A lock file older than [`STALE_LOCK`] is assumed to belong to a crashed
//!   process and is broken; the age and the token are checked again right
//!   before removing it, so two waiters that judge the same file stale never
//!   remove the fresh lock one of them took. A lock file left by a crashed
//!   holder of the OS lock (its token starts with [`UNDER_OS_LOCK`]) is
//!   broken at once, since whoever holds the OS lock now knows its owner is
//!   gone.
//! - Drop removes the lock file only while it still holds this lock's token:
//!   a slow holder whose lock was broken as stale must not delete the live
//!   lock of whoever took it next.
//! - Fair handoff to older binaries: a holder that had to wait for the OS
//!   lock keeps it for `HANDOFF_GAP` (60 ms) after removing the lock file (at most
//!   once per `HANDOFF_EVERY` (1 s)). Current binaries are all queued on the OS
//!   lock and would re-create the lock file within microseconds, starving an
//!   older binary that polls the lock file every few milliseconds; during
//!   the gap the poller gets it. Exclusion still rests on the lock file.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long [`Lock::acquire`] waits before giving up.
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(10);
/// A lock file older than this is assumed to belong to a crashed process.
pub const STALE_LOCK: Duration = Duration::from_secs(30);
/// Token prefix of a lock file taken while holding the OS lock.
pub const UNDER_OS_LOCK: &str = "os-locked ";

/// How long a contended holder keeps the OS lock after removing the lock
/// file, so a binary that only polls the lock file can take it. Longer than
/// the slowest retry interval of older binaries (50 ms).
const HANDOFF_GAP: Duration = Duration::from_millis(60);
/// The handoff gap is left at most this often (tracked through the mtime of
/// the `.flock` file), which bounds its cost to a few percent of throughput.
const HANDOFF_EVERY: Duration = Duration::from_secs(1);

/// The wait when the caller's timeout is too long to have a deadline.
const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// Whether a handoff gap is due: the last one (`None` if unknown) was at
/// least [`HANDOFF_EVERY`] before `now`, or lies in the future (clock set back).
fn handoff_due(last: Option<SystemTime>, now: SystemTime) -> bool {
    match last {
        None => true,
        Some(last) => match now.duration_since(last) {
            Ok(age) => age >= HANDOFF_EVERY,
            Err(_) => true,
        },
    }
}

/// The wait [`Lock::acquire`] allows: [`LOCK_TIMEOUT`], except in this
/// crate's unit tests. Those hammer one lock from many threads and helper
/// processes while the rest of the suite (and often clippy) loads the
/// machine; `flock` is not fair, so a waiter there could be starved past
/// 10 s although no lock is ever leaked, and the test would fail on the
/// timeout instead of on what it checks (bead yonk-d1i3). Timing out is
/// tested through [`Lock::acquire_within`] with short timeouts.
const ACQUIRE_TIMEOUT: Duration = if cfg!(test) {
    Duration::from_secs(120)
} else {
    LOCK_TIMEOUT
};

/// Errors from taking a lock.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    /// The lock (at this lock-file path) was still held at the deadline.
    #[error("timed out waiting for the lock {0}")]
    Timeout(PathBuf),
    #[error("lock file I/O on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// `<data>` with `suffix` appended to its file name.
fn with_suffix(data: &Path, suffix: &str) -> PathBuf {
    let mut s: OsString = data.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// The lock file guarding `data`: `<data>.lock`.
pub fn lock_path(data: &Path) -> PathBuf {
    with_suffix(data, ".lock")
}

/// The file the OS lock for `data` is taken on: `<data>.flock`. It is never
/// removed (removing it would let two processes lock two different files).
pub fn os_lock_path(data: &Path) -> PathBuf {
    with_suffix(data, ".flock")
}

/// An exclusive lock on a data file: the OS lock that queues waiters, plus
/// the lock file. Released on drop.
#[derive(Debug)]
pub struct Lock {
    // The lock file is removed (by `Drop for Lock`) before the OS lock is
    // released, so the next holder of the OS lock finds no lock file.
    file: FileLock,
    os: Option<File>,
    /// The OS lock was not free at once: other current binaries are queued.
    contended: bool,
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.file.release();
        if !self.contended {
            return;
        }
        let Some(os) = &self.os else { return };
        let now = SystemTime::now();
        let last = os.metadata().and_then(|m| m.modified()).ok();
        if handoff_due(last, now) {
            let _ = os.set_modified(now);
            thread::sleep(HANDOFF_GAP);
        }
    }
}

impl Lock {
    /// Lock `data` (the file being read-modify-written), waiting up to
    /// [`LOCK_TIMEOUT`]. The parent directory must exist.
    pub fn acquire(data: &Path) -> Result<Self, LockError> {
        Self::acquire_within(data, ACQUIRE_TIMEOUT)
    }

    /// [`Lock::acquire`] with a custom timeout.
    pub fn acquire_within(data: &Path, timeout: Duration) -> Result<Self, LockError> {
        let now = Instant::now();
        // A huge timeout (`Duration::MAX`) has no deadline; a year will do.
        let deadline = now.checked_add(timeout).unwrap_or_else(|| now + YEAR);
        let lock_path = lock_path(data);
        let (os, contended) = match os_lock::acquire(&os_lock_path(data), deadline)
            .map_err(|()| LockError::Timeout(lock_path.clone()))?
        {
            Some((f, c)) => (Some(f), c),
            None => (None, false),
        };
        let file = FileLock::acquire(&lock_path, deadline, os.is_some())?;
        Ok(Lock {
            file,
            os,
            contended,
        })
    }

    /// Whether the OS lock is held too (false where `flock` is unavailable).
    pub fn holds_os_lock(&self) -> bool {
        self.os.is_some()
    }

    /// This acquisition's token, as written to the lock file.
    pub fn token(&self) -> &str {
        &self.file.token
    }
}

/// `flock(2)` through rustix's safe API, where the platform has it.
#[cfg(all(
    unix,
    not(any(
        target_os = "solaris",
        target_os = "espidf",
        target_os = "horizon",
        target_os = "vita"
    ))
))]
mod os_lock {
    use rustix::fs::{flock, FlockOperation};
    use std::fs::{File, OpenOptions};
    use std::io::ErrorKind;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Instant;

    /// Take the OS lock on `path` by `deadline`. `Ok(None)` means no OS
    /// lock is available here (the file cannot be opened, or its file
    /// system does not support `flock`): the caller relies on the lock file
    /// alone. `Err(())` means the deadline passed while waiting. The `bool`
    /// is true when the lock was held by someone else and we had to wait.
    pub(super) fn acquire(path: &Path, deadline: Instant) -> Result<Option<(File, bool)>, ()> {
        let Ok(file) = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
        else {
            return Ok(None);
        };
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(Some((file, false))),
            Err(e) if std::io::Error::from(e).kind() == ErrorKind::WouldBlock => {}
            Err(_) => return Ok(None),
        }
        // Contended: block in the kernel on a helper thread, so the wait
        // can still time out. If it does, the thread keeps waiting and,
        // once it gets the lock, finds the receiver gone and drops the
        // file, which releases the lock.
        let (tx, rx) = mpsc::channel();
        let waiter = std::thread::Builder::new()
            .name("yonk-lock".into())
            .spawn(move || {
                let res = flock(&file, FlockOperation::LockExclusive).map(|()| file);
                let _ = tx.send(res);
            });
        if waiter.is_err() {
            return Ok(None);
        }
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Ok(file)) => Ok(Some((file, true))),
            Ok(Err(_)) => Ok(None),
            Err(_) => Err(()),
        }
    }
}

/// No OS lock on this platform: the lock file alone serializes writers.
#[cfg(not(all(
    unix,
    not(any(
        target_os = "solaris",
        target_os = "espidf",
        target_os = "horizon",
        target_os = "vita"
    ))
)))]
mod os_lock {
    use std::fs::File;
    use std::path::Path;
    use std::time::Instant;

    pub(super) fn acquire(_path: &Path, _deadline: Instant) -> Result<Option<(File, bool)>, ()> {
        Ok(None)
    }
}

/// An exclusive lock file, removed on drop if it is still ours.
#[derive(Debug)]
struct FileLock {
    path: PathBuf,
    token: String,
    released: bool,
}

/// A token no other lock acquisition (in this or another process) shares:
/// process id, wall-clock nanoseconds and a per-process counter. Tokens
/// taken under the OS lock start with [`UNDER_OS_LOCK`].
fn lock_token(under_os_lock: bool) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}{} {nanos} {}",
        if under_os_lock { UNDER_OS_LOCK } else { "" },
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// The token in a lock file, or `None` when it cannot be read.
pub fn read_token(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim_end().to_string())
}

/// How long ago the lock file was last modified, or `None` when unknown.
fn lock_age(path: &Path) -> Option<Duration> {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
}

/// Remove a lock file; true if it is gone (perhaps someone else removed it).
fn remove(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(e) => e.kind() == ErrorKind::NotFound,
    }
}

impl FileLock {
    /// Take the lock file at `path`, waiting until `deadline`. With
    /// `under_os_lock`, the caller holds the OS lock: a lock file another
    /// holder of the OS lock left behind belongs to a process that died
    /// (it would still hold the OS lock otherwise) and is broken at once.
    fn acquire(path: &Path, deadline: Instant, under_os_lock: bool) -> Result<Self, LockError> {
        let io_err = |source| LockError::Io {
            path: path.to_path_buf(),
            source,
        };
        let mut backoff = Duration::from_millis(1);
        loop {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut f) => {
                    let token = lock_token(under_os_lock);
                    // A reader that catches the file before the token lands
                    // sees no token: not its own (so Drop never removes it)
                    // and not stale (the file is brand new).
                    if let Err(e) = f.write_all(format!("{token}\n").as_bytes()) {
                        let _ = fs::remove_file(path);
                        return Err(io_err(e));
                    }
                    return Ok(FileLock {
                        path: path.to_path_buf(),
                        released: false,
                        token,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let seen = read_token(path);
                    let orphaned = under_os_lock
                        && seen
                            .as_deref()
                            .is_some_and(|t| t.starts_with(UNDER_OS_LOCK));
                    if orphaned {
                        // Its owner died holding the OS lock (we hold it
                        // now). Re-check the token: an older yonk may have
                        // broken it as stale and taken its own meanwhile.
                        if read_token(path) == seen && remove(path) {
                            continue;
                        }
                    } else if lock_age(path).is_some_and(|age| age > STALE_LOCK)
                        && Self::break_stale(path, seen)
                    {
                        continue;
                    }
                    // Held, or left behind but not removable (a directory,
                    // say): wait, but never past the deadline.
                    if Instant::now() > deadline {
                        return Err(LockError::Timeout(path.to_path_buf()));
                    }
                    std::thread::sleep(backoff);
                    // Keep the cap short: a write holds the lock for a few
                    // milliseconds, so a long sleep leaves the lock idle while
                    // waiters doze, and under 8 contending agents some waited
                    // seconds (risking the timeout) with a 50ms cap.
                    backoff = (backoff * 2).min(Duration::from_millis(5));
                }
                Err(e) => return Err(io_err(e)),
            }
        }
    }

    /// Remove a lock file judged stale, unless it changed hands meanwhile.
    ///
    /// Two waiters can judge the same file stale; the first removes it and
    /// creates a fresh lock. The second must not then remove that fresh lock,
    /// so it re-checks the age and the token (read before the first age
    /// check) right before removing. Returns whether the file is gone, so
    /// that the lock can be tried again at once.
    fn break_stale(path: &Path, seen: Option<String>) -> bool {
        lock_age(path).is_some_and(|age| age > STALE_LOCK)
            && read_token(path) == seen
            && remove(path)
    }

    /// True when the lock file still holds this acquisition's token.
    fn still_owned(&self) -> bool {
        read_token(&self.path).as_deref() == Some(self.token.as_str())
    }

    /// Remove the lock file if it is still ours. Idempotent.
    fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        // Only remove our own lock. If a waiter broke it as stale (we held it
        // past STALE_LOCK) and re-created it, the file is theirs now.
        if self.still_owned() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    /// Env vars that turn [`lock_child`] into a helper process.
    const CHILD_ROLE: &str = "YONK_TEST_LOCK_CHILD";
    const CHILD_DIR: &str = "YONK_TEST_LOCK_DIR";
    /// The data file every test locks.
    const DATA: &str = "state.json";

    fn temp_dir(name: &str) -> TempDir {
        TempDir::new(&format!("file-lock-{name}"))
    }

    /// Re-run this test binary as a helper process playing `role`.
    fn spawn_child(role: &str, dir: &Path) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "file_lock::tests::lock_child",
                "--test-threads=1",
            ])
            .env(CHILD_ROLE, role)
            .env(CHILD_DIR, dir)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    fn wait_for(path: &Path) {
        let start = Instant::now();
        while !path.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(120),
                "timed out waiting for {}",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Backdate a file past [`STALE_LOCK`].
    fn make_stale(path: &Path) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - STALE_LOCK - Duration::from_secs(90))
            .unwrap();
    }

    /// The lock file alone, without the OS lock (as an older yonk takes it).
    fn file_lock(path: &Path) -> FileLock {
        FileLock::acquire(path, Instant::now() + ACQUIRE_TIMEOUT, false).unwrap()
    }

    /// Helper process body; a no-op in a normal test run. Roles:
    /// `steal` takes the lock file (breaking it if stale), reports its token
    /// in `acquired`, and holds it until `release` appears; `crash` takes the
    /// lock and holds it until killed; `count` does 50 locked
    /// read-increment-writes of `counter` under the lock
    /// (`count-file-only`: under the lock file alone, as an older yonk),
    /// failing if it ever finds another process inside the critical section.
    #[test]
    fn lock_child() {
        let (Ok(role), Some(dir)) = (std::env::var(CHILD_ROLE), std::env::var_os(CHILD_DIR)) else {
            return;
        };
        let dir = PathBuf::from(dir);
        let data = dir.join(DATA);
        let path = lock_path(&data);
        match role.as_str() {
            "steal" => {
                let lock = file_lock(&path);
                fs::write(dir.join("acquired.tmp"), &lock.token).unwrap();
                fs::rename(dir.join("acquired.tmp"), dir.join("acquired")).unwrap();
                wait_for(&dir.join("release"));
                drop(lock);
            }
            "crash" => {
                let _lock = Lock::acquire(&data).unwrap();
                fs::write(dir.join("acquired"), "").unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            "count" | "count-file-only" => {
                for _ in 0..50 {
                    let _lock = match role.as_str() {
                        "count" => (Some(Lock::acquire(&data).unwrap()), None),
                        _ => (None, Some(file_lock(&path))),
                    };
                    let inside = dir.join("inside");
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&inside)
                        .expect("two processes held the lock at once");
                    let counter = dir.join("counter");
                    let n: u64 = fs::read_to_string(&counter)
                        .ok()
                        .and_then(|s| s.trim().parse().ok())
                        .unwrap_or(0);
                    std::thread::yield_now();
                    fs::write(&counter, format!("{}", n + 1)).unwrap();
                    fs::remove_file(&inside).unwrap();
                }
            }
            other => panic!("unknown child role {other}"),
        }
    }

    #[test]
    fn paths_append_to_the_data_file_name() {
        let cases = [
            ("claims.json", "claims.json.lock", "claims.json.flock"),
            ("audit.jsonl", "audit.jsonl.lock", "audit.jsonl.flock"),
            ("a.b.jsonl", "a.b.jsonl.lock", "a.b.jsonl.flock"),
            ("noext", "noext.lock", "noext.flock"),
        ];
        for (data, lock, os) in cases {
            let dir = Path::new("/x/yonk");
            assert_eq!(lock_path(&dir.join(data)), dir.join(lock), "{data}");
            assert_eq!(os_lock_path(&dir.join(data)), dir.join(os), "{data}");
        }
    }

    #[test]
    fn drop_keeps_a_lock_another_process_took_over() {
        let dir = temp_dir("takeover");
        let path = lock_path(&dir.join(DATA));
        let ours = file_lock(&path);
        // We stall past STALE_LOCK: another process breaks the lock and
        // takes it.
        make_stale(&path);
        let mut child = spawn_child("steal", &dir);
        wait_for(&dir.join("acquired"));
        let theirs = fs::read_to_string(dir.join("acquired")).unwrap();
        assert_ne!(theirs, ours.token);
        assert_eq!(read_token(&path).as_deref(), Some(theirs.as_str()));

        // Releasing our (lost) lock must leave theirs in place.
        drop(ours);
        assert_eq!(read_token(&path).as_deref(), Some(theirs.as_str()));

        fs::write(dir.join("release"), "").unwrap();
        assert!(child.wait().unwrap().success());
        assert!(!path.exists(), "the owner removes its own lock");
    }

    #[test]
    fn a_lock_that_changed_hands_is_not_removed_on_drop() {
        let dir = temp_dir("drop");
        let path = lock_path(&dir.join(DATA));
        let lock = file_lock(&path);
        assert!(lock.still_owned());
        // We stalled past STALE_LOCK: another process broke our lock and
        // holds its own now.
        fs::write(&path, "someone-else 1 2\n").unwrap();
        drop(lock);
        assert_eq!(read_token(&path).as_deref(), Some("someone-else 1 2"));
        // Our own lock is removed on drop.
        fs::remove_file(&path).unwrap();
        drop(file_lock(&path));
        assert!(!path.exists());
    }

    #[test]
    fn breaking_a_stale_lock_spares_a_fresh_one() {
        let dir = temp_dir("rebreak");
        let path = lock_path(&dir.join(DATA));
        let stale_token = Some("1 2 3".to_string());
        // Another waiter already broke the stale lock and took a fresh one.
        let fresh = file_lock(&path);
        FileLock::break_stale(&path, stale_token.clone());
        assert!(fresh.still_owned(), "a fresh lock is never removed");
        // Even once the fresh lock looks old, a token seen before is not it.
        make_stale(&path);
        FileLock::break_stale(&path, stale_token);
        assert!(fresh.still_owned(), "a lock that changed hands is kept");
        // A lock that really is stale and unchanged is removed.
        drop(fresh);
        fs::write(&path, "1 2 3\n").unwrap();
        make_stale(&path);
        FileLock::break_stale(&path, read_token(&path));
        assert!(!path.exists(), "a stale, unchanged lock is broken");
    }

    #[test]
    fn a_stale_lock_is_broken_and_a_fresh_one_waits() {
        let dir = temp_dir("stale");
        let data = dir.join(DATA);
        let path = lock_path(&data);
        fs::write(&path, "4242 1 0\n").unwrap();
        let short = Duration::from_millis(100);
        let err = Lock::acquire_within(&data, short).unwrap_err();
        assert!(matches!(&err, LockError::Timeout(p) if *p == path), "{err}");
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(path.exists(), "a fresh lock is left alone");
        make_stale(&path);
        let lock = Lock::acquire_within(&data, short).unwrap();
        assert_eq!(read_token(&path).as_deref(), Some(lock.token()));
    }

    #[test]
    fn a_timeout_too_long_for_a_deadline_does_not_panic() {
        let dir = temp_dir("forever");
        let data = dir.join(DATA);
        let lock = Lock::acquire_within(&data, Duration::MAX).unwrap();
        assert_eq!(read_token(&lock_path(&data)).as_deref(), Some(lock.token()));
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_lock_that_cannot_be_removed_times_out() {
        // It used to be retried forever, without a look at the deadline.
        let dir = temp_dir("unremovable");
        let data = dir.join(DATA);
        let path = lock_path(&data);
        fs::create_dir(&path).unwrap();
        File::open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - STALE_LOCK - Duration::from_secs(90))
            .unwrap();
        let err = Lock::acquire_within(&data, Duration::ZERO).unwrap_err();
        assert!(matches!(&err, LockError::Timeout(p) if *p == path), "{err}");
        assert!(path.is_dir(), "left in place");
    }

    #[test]
    fn tokens_are_unique_and_marked_under_the_os_lock() {
        let a = lock_token(false);
        let b = lock_token(false);
        assert_ne!(a, b);
        assert!(!a.starts_with(UNDER_OS_LOCK));
        assert!(lock_token(true).starts_with(UNDER_OS_LOCK));
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_file_orphaned_under_the_os_lock_is_broken_at_once() {
        let dir = temp_dir("orphan");
        let data = dir.join(DATA);
        let path = lock_path(&data);
        // A yonk that held the OS lock died before removing its lock file.
        fs::write(&path, format!("{UNDER_OS_LOCK}4242 1 0\n")).unwrap();
        let start = Instant::now();
        let lock = Lock::acquire(&data).unwrap();
        assert!(start.elapsed() < STALE_LOCK / 3, "not waited out as stale");
        assert!(lock.holds_os_lock(), "flock is available here");
        assert!(lock.token().starts_with(UNDER_OS_LOCK));
        assert_eq!(read_token(&path).as_deref(), Some(lock.token()));
        drop(lock);
        assert!(!path.exists(), "lock file released");
        assert!(os_lock_path(&data).exists(), "flock file kept");
    }

    #[test]
    fn concurrent_threads_never_lose_an_update() {
        let dir = temp_dir("threads");
        let data = dir.join(DATA);
        let counter = dir.join("counter");
        fs::write(&counter, "0").unwrap();
        // Start from a stale lock file, so the waiters race to break it.
        fs::write(lock_path(&data), "4242 1 0\n").unwrap();
        make_stale(&lock_path(&data));
        let (threads, rounds) = (8, 25);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    for _ in 0..rounds {
                        let _lock = Lock::acquire(&data).unwrap();
                        let n: u32 = fs::read_to_string(&counter).unwrap().parse().unwrap();
                        std::thread::yield_now();
                        fs::write(&counter, (n + 1).to_string()).unwrap();
                    }
                });
            }
        });
        let n: u32 = fs::read_to_string(&counter).unwrap().parse().unwrap();
        assert_eq!(n, threads * rounds);
        assert!(!lock_path(&data).exists());
    }

    #[test]
    fn processes_never_share_the_lock() {
        // Four processes queue on the OS lock; two more (older yonk
        // binaries, say) only know the lock file. Nobody's write is lost.
        let dir = temp_dir("processes");
        let roles = [
            "count",
            "count",
            "count",
            "count",
            "count-file-only",
            "count-file-only",
        ];
        let children: Vec<_> = roles.iter().map(|r| spawn_child(r, &dir)).collect();
        for mut c in children {
            assert!(c.wait().unwrap().success(), "a helper process failed");
        }
        let n = fs::read_to_string(dir.join("counter")).unwrap();
        assert_eq!(n.trim(), "300", "a locked increment was lost");
        assert!(!lock_path(&dir.join(DATA)).exists());
    }

    #[test]
    fn a_crashed_holder_does_not_block_the_lock() {
        // Killed while holding the lock: the kernel drops its OS lock and
        // its lock file is broken at once, not after STALE_LOCK.
        let dir = temp_dir("crash");
        let data = dir.join(DATA);
        let mut child = spawn_child("crash", &dir);
        wait_for(&dir.join("acquired"));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(lock_path(&data).exists(), "left behind by the crash");
        let start = Instant::now();
        let lock = Lock::acquire(&data).unwrap();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert!(lock.holds_os_lock(), "flock is available here");
        }
        if lock.holds_os_lock() {
            assert!(
                start.elapsed() < STALE_LOCK / 3,
                "waited {:?} for a dead holder",
                start.elapsed()
            );
        }
        drop(lock);
        assert!(!lock_path(&data).exists());
    }

    #[test]
    fn an_abandoned_os_lock_wait_releases_the_lock() {
        let dir = temp_dir("abandoned");
        let path = os_lock_path(&dir.join(DATA));
        let soon = || Instant::now() + Duration::from_millis(200);
        let Ok(Some((held, contended))) = os_lock::acquire(&path, soon()) else {
            return; // No OS lock on this platform or file system.
        };
        assert!(!contended, "initial acquisition should be uncontended");
        // A waiter that times out gives up...
        assert!(os_lock::acquire(&path, soon()).is_err());
        drop(held);
        // ...and its helper thread, which gets the lock after the release,
        // lets it go again instead of keeping it.
        // (A generous wait: the helper thread may be slow to run under load.)
        let again = os_lock::acquire(&path, Instant::now() + ACQUIRE_TIMEOUT);
        assert!(matches!(again, Ok(Some((_, _)))));
    }

    #[test]
    fn handoff_due_table() {
        let now = SystemTime::now();
        let ago = |d: Duration| now.checked_sub(d);
        let cases = [
            (None, true),
            (ago(Duration::from_millis(10)), false),
            (ago(HANDOFF_EVERY + Duration::from_millis(1)), true),
            (Some(now + Duration::from_secs(5)), true),
        ];
        for (last, want) in cases {
            assert_eq!(handoff_due(last, now), want, "{last:?}");
        }
    }

    fn modified(path: &Path) -> SystemTime {
        fs::metadata(path).unwrap().modified().unwrap()
    }

    #[test]
    fn an_uncontended_release_does_not_wait() {
        let dir = temp_dir("uncontended");
        let mut fastest = Duration::MAX;
        for round in 0..20 {
            // A new file each round: a process forked by another test can
            // hold on to the last round's OS lock for a moment.
            let data = dir.join(format!("{round}.json"));
            let lock = Lock::acquire(&data).expect("lock");
            assert!(!lock.contended, "nobody else locks this file");
            // Make a handoff gap due, so only `contended` keeps it away.
            let os_path = os_lock_path(&data);
            let before = lock.holds_os_lock().then(|| {
                make_stale(&os_path);
                modified(&os_path)
            });
            let start = Instant::now();
            drop(lock);
            fastest = fastest.min(start.elapsed());
            if let Some(before) = before {
                let after = modified(&os_path);
                assert_eq!(after, before, "the release left a handoff gap");
            }
        }
        // A release that waits does so every round; a busy machine doesn't
        // slow down all of them.
        assert!(fastest < HANDOFF_GAP, "fastest release: {fastest:?}");
    }

    /// The control for the test above: the same release, but contended, does
    /// leave the gap and stamps the OS lock's file.
    #[test]
    fn a_contended_release_leaves_a_due_handoff_gap() {
        let dir = temp_dir("contended");
        let data = dir.join(DATA);
        let mut lock = Lock::acquire(&data).expect("lock");
        if !lock.holds_os_lock() {
            return;
        }
        let os_path = os_lock_path(&data);
        make_stale(&os_path);
        let before = modified(&os_path);
        lock.contended = true;
        let start = Instant::now();
        drop(lock);
        let elapsed = start.elapsed();
        assert!(elapsed >= HANDOFF_GAP, "{elapsed:?}");
        assert_ne!(modified(&os_path), before, "the gap was not recorded");
    }

    #[cfg(unix)]
    #[test]
    fn an_old_binary_is_not_starved_by_flock_users() {
        use std::sync::atomic::AtomicBool;
        use std::sync::{mpsc, Arc, Barrier};
        let dir = temp_dir("starve");
        let data = dir.join(DATA);
        let initial = Lock::acquire(&data).expect("lock");
        if !initial.holds_os_lock() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let start = Arc::new(Barrier::new(5));
        let (ready, handoffs) = mpsc::channel();
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (data, stop) = (data.clone(), stop.clone());
                let (start, ready) = (start.clone(), ready.clone());
                thread::spawn(move || {
                    start.wait();
                    while !stop.load(Ordering::Relaxed) {
                        let lock = Lock::acquire(&data).expect("lock");
                        thread::sleep(Duration::from_millis(1));
                        if lock.contended {
                            let os = lock.os.as_ref().unwrap();
                            let last = os.metadata().unwrap().modified().unwrap();
                            if handoff_due(Some(last), SystemTime::now()) {
                                // Identify this particular release so a lucky
                                // create between unrelated holders cannot pass.
                                let done = Arc::new(AtomicBool::new(false));
                                ready.send((last, done.clone())).unwrap();
                                drop(lock);
                                done.store(true, Ordering::Release);
                            }
                        }
                    }
                })
            })
            .collect();
        start.wait();
        drop(initial);
        let path = lock_path(&data);
        let deadline = Instant::now() + LOCK_TIMEOUT;
        let mut got = false;
        while let Ok((last, done)) =
            handoffs.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            // An older binary polls every 50 ms. If descheduled through
            // the entire gap, try again at the next contended release.
            thread::sleep(Duration::from_millis(50));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => {
                    let modified = fs::metadata(os_lock_path(&data))
                        .unwrap()
                        .modified()
                        .unwrap();
                    got = modified != last && !done.load(Ordering::Acquire);
                    fs::remove_file(&path).unwrap();
                    if got {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => panic!("{e}"),
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        for t in threads {
            t.join().expect("thread");
        }
        assert!(got, "older binary starved");
    }
}
