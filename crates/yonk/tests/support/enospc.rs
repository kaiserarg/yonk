//! Bead yonk-eiqw: tell "the disk is full" apart from a real failure.
//!
//! Each check panics with a message that starts with [`PREFIX`] when the
//! error (an I/O error, an anyhow chain, or a child's stderr) says no space
//! is left on the device, and otherwise does nothing, so the real
//! assertion that follows still decides the test. Nothing is skipped: a
//! full disk still fails the run, just with a cause a person can act on.
//!
//! Shared by every bench test as `yonk_snapshot::enospc` (bead yonk-6tbj);
//! the helpers a given test does not use are allowed to sit unused.

#![allow(dead_code)]

use std::fmt::Display;

/// The start of every environment-error panic.
pub const PREFIX: &str = "environment error (not a yonk bug): no space left on device";

/// `ENOSPC` on Linux and macOS. (`ErrorKind::StorageFull` needs Rust
/// 1.83; the workspace's MSRV is 1.80.)
const ENOSPC: i32 = 28;

/// Whether `text` (a child's stderr, a formatted error) reports ENOSPC.
pub fn in_text(text: &str) -> bool {
    text.contains("No space left on device") || text.contains("ENOSPC")
}

pub fn io(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(ENOSPC) || in_text(&e.to_string())
}

pub fn anyhow(e: &anyhow::Error) -> bool {
    e.chain()
        .any(|c| c.downcast_ref::<std::io::Error>().is_some_and(io))
        || in_text(&format!("{e:#}"))
}

#[track_caller]
pub fn fail(what: &str, detail: &dyn Display) -> ! {
    panic!(
        "{PREFIX} while {what} (temp dir {}); free some disk space and re-run.\n{detail}",
        std::env::temp_dir().display()
    )
}

/// `r`'s value; panics with the environment error on ENOSPC, and with
/// the plain error otherwise.
#[track_caller]
pub fn io_ok<T>(r: std::io::Result<T>, what: &str) -> T {
    match r {
        Ok(v) => v,
        Err(e) if io(&e) => fail(what, &e),
        Err(e) => panic!("{what}: {e}"),
    }
}

/// Like [`io_ok`], for a whole-run error from the pool.
#[track_caller]
pub fn run_ok<T>(r: anyhow::Result<T>, what: &str) -> T {
    match r {
        Ok(v) => v,
        Err(e) if anyhow(&e) => fail(what, &format!("{e:#}")),
        Err(e) => panic!("{what}: {e:#}"),
    }
}

/// Like [`run_ok`], for a call the test expects to fail: the environment
/// error on ENOSPC (a full disk must never pass for the expected
/// failure, bead yonk-6tbj), the error itself otherwise.
#[track_caller]
pub fn run_err<T>(r: anyhow::Result<T>, what: &str) -> anyhow::Error {
    match r {
        Ok(_) => panic!("{what}: expected an error, got a result"),
        Err(e) if anyhow(&e) => fail(what, &format!("{e:#}")),
        Err(e) => e,
    }
}

/// Panics with the environment error if any message reports ENOSPC.
#[track_caller]
pub fn check_texts<S: AsRef<str>>(texts: &[S], what: &str) {
    if let Some(t) = texts.iter().find(|t| in_text(t.as_ref())) {
        fail(what, &t.as_ref());
    }
}

/// A child's `output()`: panics with the environment error when the child
/// could not be run, or its stderr says no space is left, whatever the
/// exit status; the status is still the caller's to interpret (bead
/// yonk-6tbj: a failed `yonk bench --jobs 0` or a merge that conflicts
/// must not pass for a full disk, or the other way round).
#[track_caller]
pub fn output_ok(r: std::io::Result<std::process::Output>, what: &str) -> std::process::Output {
    let out = io_ok(r, what);
    check_texts(&[String::from_utf8_lossy(&out.stderr)], what);
    out
}
