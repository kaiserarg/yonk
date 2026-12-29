//! Test-only helpers shared by unit tests (`#[cfg(test)] mod test_support`)
//! and integration tests (`#[path = "../src/test_support.rs"] mod test_support;`).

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
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "yonk-{tag}-{}-{}",
            std::process::id(),
            copy_base() + N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create a scratch dir under the temp dir");
        TempDir(path)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_the_runtime_value() {
        let p = resolve(Some("/elsewhere/checkout/crate".into()));
        assert_eq!(p, PathBuf::from("/elsewhere/checkout/crate"));
    }

    #[test]
    fn falls_back_to_the_compile_time_value() {
        let baked = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(resolve(None), baked);
        assert_eq!(resolve(Some("".into())), baked);
    }

    #[test]
    fn matches_cargo_test_runtime_dir() {
        // `cargo test` sets the variable to this crate's directory.
        let dir = manifest_dir();
        assert!(dir.join("Cargo.toml").is_file(), "{}", dir.display());
    }

    #[test]
    fn temp_dir_is_fresh_unique_and_removed_on_drop() {
        let a = TempDir::new("ts-guard");
        let b = TempDir::new("ts-guard");
        assert!(a.is_dir() && b.is_dir());
        assert_ne!(a.path(), b.path());
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with(&format!("yonk-ts-guard-{}-", std::process::id())),
            "{name}"
        );
        std::fs::create_dir_all(a.join("nested/deeper")).unwrap();
        std::fs::write(a.join("nested/deeper/f"), "x").unwrap();
        let (pa, pb) = (a.path().to_path_buf(), b.path().to_path_buf());
        drop(a);
        assert!(!pa.exists(), "{} survived its guard", pa.display());
        assert!(pb.exists(), "dropping one guard must not touch another");
        drop(b);
        assert!(!pb.exists());
    }

    #[test]
    fn temp_dir_is_removed_when_the_test_panics() {
        let path = std::sync::Mutex::new(None);
        let res = std::panic::catch_unwind(|| {
            let d = TempDir::new("ts-panic");
            std::fs::write(d.join("f"), "x").unwrap();
            *path.lock().unwrap() = Some(d.path().to_path_buf());
            panic!("a failing test");
        });
        assert!(res.is_err());
        let path = path.into_inner().unwrap().unwrap();
        assert!(!path.exists(), "{} survived a panic", path.display());
    }

    /// Guard: Rust sources read the manifest dir through this helper only, so
    /// a stale test binary from another worktree never reads that worktree.
    #[test]
    fn no_compile_time_manifest_dir_outside_this_helper() {
        let needle = concat!("env!(", "\"CARGO_MANIFEST_DIR\")");
        let crates = manifest_dir().join("..");
        let mut stack = vec![crates];
        let mut offenders = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let name = entry.file_name();
                if path.is_dir() {
                    if name != "target" && name != "fixtures" {
                        stack.push(path);
                    }
                } else if path.extension().is_some_and(|e| e == "rs")
                    && name != "test_support.rs"
                    && std::fs::read_to_string(&path).is_ok_and(|s| s.contains(needle))
                {
                    offenders.push(path.display().to_string());
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "use test_support::manifest_dir() instead of the compile-time value in: {offenders:?}"
        );
    }
}
