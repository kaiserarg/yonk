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

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Snapshot the executable `src` at `dst`, so later changes to `src` (cargo
/// relinking it for another build) cannot reach a running test: a hard link
/// keeps the current inode (cargo and the linkers replace the file, they
/// don't rewrite it), else a copy by `cp`, whose short-lived process holds
/// the only writable fd (a copy made in this multi-threaded process could
/// leak one into a sibling test's child and make `dst` fail with ETXTBSY,
/// see tests/packaging_aur.rs). `src` can be missing for a moment while it
/// is being replaced, so failures are retried briefly.
pub fn snapshot_exe(src: &Path, dst: &Path) {
    let mut last = String::new();
    for attempt in 0..20u64 {
        let _ = std::fs::remove_file(dst);
        let linked = match std::fs::hard_link(src, dst) {
            Ok(()) => return,
            Err(e) => e,
        };
        let copied = match Command::new("cp").arg(src).arg(dst).output() {
            Ok(out) if out.status.success() => return,
            Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            Err(e) => e.to_string(),
        };
        last = format!("hard link: {linked}; cp: {copied}");
        std::thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1)));
    }
    panic!("snapshot {} to {}: {last}", src.display(), dst.display());
}

/// A snapshot of `CARGO_BIN_EXE_yonk` at `<dir>/yonk`, removed on drop (a
/// hard link left behind would keep a replaced 100+ MB binary alive).
pub struct YonkSnapshot {
    exe: PathBuf,
}

impl YonkSnapshot {
    /// Snapshot the yonk binary into `dir` (created if missing).
    pub fn new(dir: &Path) -> YonkSnapshot {
        std::fs::create_dir_all(dir).unwrap();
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
