//! A private snapshot of the yonk binary under test, shared by the bench
//! integration tests (`#[path = "support/yonk_snapshot.rs"] mod yonk_snapshot;`).
//!
//! Those tests run yonk as git's merge driver, many times per test. Running
//! cargo's `target/debug/yonk` (`CARGO_BIN_EXE_yonk`) directly lets another
//! `cargo build` or `cargo test` that relinks that file mid-test (a target
//! dir shared by parallel worktrees, as on the swarm machine) make some
//! driver runs fail to exec; git counts a failed driver as a conflict, and
//! the test sees different records (beads yonk-6qk9, yonk-ofn4). A snapshot
//! taken when the test starts keeps running the same program to the end.
//!
//! A full disk is an environment error, not a broken snapshot (bead
//! yonk-6tbj): [`enospc`] tells ENOSPC from an ordinary failure, so the
//! panic after the retries says which it was.

#![allow(dead_code)]

/// The environment-error (ENOSPC) checks every bench test shares (bead
/// yonk-eiqw's module, made public here by bead yonk-6tbj). `pub(crate)`
/// so the tests reach it as `yonk_snapshot::enospc`.
#[path = "enospc.rs"]
pub(crate) mod enospc;

use std::path::{Path, PathBuf};
use std::process::Command;

/// One attempt at snapshotting: `Ok` once `dst` is in place, `Err` with
/// what to report if the retries run out.
#[derive(Debug)]
pub(crate) enum Attempt {
    /// `dst` is in place: a hard link, or a copy that exited 0.
    Done,
    /// Neither worked.
    Failed(Failure),
}

/// Why an attempt at `dst` failed, for the panic after the retries.
#[derive(Debug)]
pub(crate) struct Failure {
    /// The hard-link and `cp` errors, as the panic prints them.
    pub(crate) detail: String,
    /// Whether either says no space is left on the device (an environment
    /// error, bead yonk-6tbj), rather than an ordinary snapshot failure.
    pub(crate) full: bool,
}

/// What the external `cp` did after a hard link failed.
#[derive(Debug)]
pub(crate) enum Cp {
    /// It ran and exited non-zero; its stderr.
    Failed(String),
    /// It never ran; the spawn error.
    NotRun(std::io::Error),
}

/// Classify one attempt's two failures — the hard link's error and what
/// `cp` then did — without doing the I/O, so the tests can inject a full
/// disk instead of filling one (bead yonk-6tbj).
pub(crate) fn classify(link: std::io::Error, cp: Cp) -> Failure {
    let mut full = enospc::io(&link);
    let copied = match cp {
        Cp::Failed(stderr) => {
            full |= enospc::in_text(&stderr);
            stderr
        }
        Cp::NotRun(e) => {
            full |= enospc::io(&e);
            e.to_string()
        }
    };
    Failure {
        detail: format!("hard link: {link}; cp: {copied}"),
        full,
    }
}

/// One real attempt at putting `src` at `dst`: a hard link, else a copy by
/// `cp`, whose short-lived process holds the only writable fd (a copy made
/// in this multi-threaded process could leak one into a sibling test's
/// child and make `dst` fail with ETXTBSY, see tests/packaging_aur.rs).
pub(crate) fn try_once(src: &Path, dst: &Path) -> Attempt {
    let _ = std::fs::remove_file(dst);
    let link = match std::fs::hard_link(src, dst) {
        Ok(()) => return Attempt::Done,
        Err(e) => e,
    };
    let cp = match Command::new("cp").arg(src).arg(dst).output() {
        Ok(out) if out.status.success() => return Attempt::Done,
        Ok(out) => Cp::Failed(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        Err(e) => Cp::NotRun(e),
    };
    Attempt::Failed(classify(link, cp))
}

/// Drive the attempts at (`src`, `dst`), returning on the first success.
/// After the last, an ENOSPC failure is an environment error (bead
/// yonk-6tbj), anything else the ordinary snapshot panic. The attempts are
/// a parameter so the tests can inject them without touching the disk.
#[track_caller]
pub(crate) fn finish<I: IntoIterator<Item = Attempt>>(src: &Path, dst: &Path, attempts: I) {
    let mut last = None;
    for (n, a) in attempts.into_iter().enumerate() {
        match a {
            Attempt::Done => return,
            Attempt::Failed(f) => last = Some(f),
        }
        std::thread::sleep(std::time::Duration::from_millis(25 * (n as u64 + 1)));
    }
    let f = last.expect("snapshot: no attempts");
    if f.full {
        enospc::fail(
            &format!("snapshotting {} to {}", src.display(), dst.display()),
            &f.detail,
        );
    }
    panic!(
        "snapshot {} to {}: {}",
        src.display(),
        dst.display(),
        f.detail
    );
}

/// Snapshot the executable `src` at `dst`, so later changes to `src` (cargo
/// relinking it for another build) cannot reach a running test: a hard link
/// keeps the current inode (cargo and the linkers replace the file, they
/// don't rewrite it), else a copy by `cp`. `src` can be missing for a
/// moment while it is being replaced, so failures are retried briefly.
pub fn snapshot_exe(src: &Path, dst: &Path) {
    finish(src, dst, (0..20).map(|_| try_once(src, dst)))
}

/// A snapshot of `CARGO_BIN_EXE_yonk` at `<dir>/yonk`, removed on drop (a
/// hard link left behind would keep a replaced 100+ MB binary alive).
pub struct YonkSnapshot {
    exe: PathBuf,
}

impl YonkSnapshot {
    /// Snapshot the yonk binary into `dir` (created if missing).
    pub fn new(dir: &Path) -> YonkSnapshot {
        enospc::io_ok(std::fs::create_dir_all(dir), "creating the snapshot dir");
        let exe = dir.join("yonk");
        snapshot_exe(Path::new(env!("CARGO_BIN_EXE_yonk")), &exe);
        YonkSnapshot { exe }
    }

    /// The snapshot's path: run this instead of `CARGO_BIN_EXE_yonk`.
    pub fn path(&self) -> &Path {
        &self.exe
    }

    /// A `Command` running the snapshot.
    pub fn command(&self) -> Command {
        Command::new(&self.exe)
    }
}

impl Drop for YonkSnapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.exe);
        if let Some(dir) = self.exe.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}
