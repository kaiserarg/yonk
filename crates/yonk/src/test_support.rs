//! Test-only helpers (a copy of `yonk-core/src/test_support.rs`, whose unit
//! tests cover it; `TempDir::try_new` is this crate's addition, bead
//! yonk-6tbj) shared by unit tests (`#[cfg(test)] mod test_support`) and
//! integration tests (`#[path = "../src/test_support.rs"] mod test_support;`).

use std::path::{Path, PathBuf};

/// The crate's manifest directory, for tests that read docs and fixtures.
///
/// `env!("CARGO_MANIFEST_DIR")` is baked in at compile time, so when several
/// worktrees share one `CARGO_TARGET_DIR`, a test binary built in another
/// checkout reads that checkout's files. `cargo test` also sets the variable
/// when it runs the binary, so prefer that runtime value and fall back to the
/// compile-time one (for a binary run by hand).
#[allow(dead_code)]
pub fn manifest_dir() -> PathBuf {
    resolve(std::env::var_os("CARGO_MANIFEST_DIR"))
}

/// [`manifest_dir`] with the runtime value passed in, so it can be tested.
#[allow(dead_code)]
pub fn resolve(runtime: Option<std::ffi::OsString>) -> PathBuf {
    match runtime {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    }
}

/// Where this copy of the file starts counting. The integration tests are
/// modules of one program (`tests/suite.rs`), each with its own copy of this
/// file and its own counter, so each copy counts from its module path's hash.
fn copy_base() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    module_path!().hash(&mut h);
    (h.finish() >> 40) * 1_000_000
}

/// A fresh scratch directory under the system temp dir, removed (with
/// everything in it) when the guard drops: also when the test panics, so a
/// failing run never leaves `yonk-*` dirs behind in `/tmp` (bead yonk-7vwt).
///
/// The name is `yonk-<tag>-<pid>-<n>`, with `n` counting up per process, so
/// parallel tests and parallel test binaries never share a directory.
#[allow(dead_code)]
#[derive(Debug)]
pub struct TempDir(PathBuf);

#[allow(dead_code)]
impl TempDir {
    /// Creates `yonk-<tag>-<pid>-<n>`, clearing any leftover of that name.
    pub fn new(tag: &str) -> TempDir {
        Self::try_new(tag).expect("create a scratch dir under the temp dir")
    }

    /// Like [`new`], but fallible, so a caller can tell a full disk from a
    /// real failure (see `tests/support/enospc.rs`, bead yonk-6tbj):
    /// `Err` is the raw I/O error, the caller's to classify.
    pub fn try_new(tag: &str) -> std::io::Result<TempDir> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "yonk-{tag}-{}-{}",
            std::process::id(),
            copy_base() + N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(TempDir(path))
    }

    /// The directory's path.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
