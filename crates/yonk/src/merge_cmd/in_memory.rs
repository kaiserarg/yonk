//! Whether git runs the driver for a merge that it keeps in memory: `git
//! merge-tree`, `git replay`, `git show --remerge-diff`. Its result goes into
//! a tree or a diff and no file of the work tree gets its conflicts, so there
//! is nothing for `yonk conflicts` to list, and a packet that is there belongs
//! to another merge. Such a run leaves the packets alone and keeps git's plain
//! markers, which name no packet.
//!
//! Git says nothing of this to a driver, but a git command that merges into
//! the work tree (merge, rebase, cherry-pick, revert, am, stash, checkout
//! `-m`, apply `--3way`, rerere) holds the index lock while its drivers run,
//! and one that merges in memory has no index to lock. In doubt the merge
//! counts as one into the work tree: a packet too many goes once `yonk
//! conflicts` sees the file without markers, a missing one helps nobody.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::{driver_git_dir, git_heads};

/// Set by a caller that puts the result of its `git merge-tree` into a work
/// tree itself and then reads the packets (`yonk sync-pr`).
pub(crate) const KEEP_PACKETS_ENV: &str = "YONK_MERGE_TREE_PACKETS";

/// Whether git merges in memory with this driver run, whose OURS is `ours`.
pub(super) fn is_in_memory(ours: &Path) -> bool {
    is_git_temp(ours)
        && std::env::var_os(KEEP_PACKETS_ENV).is_none()
        // Only `git merge` sets these, and it merges into the work tree.
        && git_heads().next().is_none()
        && driver_git_dir().is_some_and(|dir| !is_locked(&index_file(&dir)))
}

/// Whether `ours` is a temporary file as git names those it hands a driver.
/// Someone who runs the driver by hand, or another tool, holds no index lock
/// either, and may well write the result to the work tree.
fn is_git_temp(ours: &Path) -> bool {
    ours.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(".merge_file_"))
}

/// The index of this git run: `$GIT_INDEX_FILE`, or the one in `git_dir`.
pub(super) fn index_file(git_dir: &Path) -> PathBuf {
    std::env::var_os("GIT_INDEX_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| git_dir.join("index"))
}

/// The lock git makes next to `index` to change it.
pub(super) fn lock_of(index: &Path) -> PathBuf {
    let mut lock = OsString::from(index);
    lock.push(".lock");
    PathBuf::from(lock)
}

/// Whether git holds the lock of `index`. Of a symlinked index, git locks the
/// file that the link names.
fn is_locked(index: &Path) -> bool {
    lock_of(index).exists()
        || index
            .canonicalize()
            .is_ok_and(|real| lock_of(&real).exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn only_gits_own_temporary_files_count() {
        for (ours, git) in [
            (".merge_file_a1B2c3", true),
            ("./.merge_file_a1B2c3", true),
            ("src/app.py", false),
            ("m/ours.py", false),
            ("/tmp/merge_file_a1B2c3", false),
            ("", false),
        ] {
            assert_eq!(is_git_temp(Path::new(ours)), git, "{ours:?}");
        }
    }

    #[test]
    fn a_lock_next_to_the_index_or_its_target_is_seen() {
        let dir = TempDir::new("in-memory-lock");
        let index = dir.path().join("index");
        assert!(!is_locked(&index), "no index at all");
        std::fs::write(&index, "").unwrap();
        assert!(!is_locked(&index));
        std::fs::write(dir.path().join("index.lock"), "").unwrap();
        assert!(is_locked(&index));

        #[cfg(unix)]
        {
            let link = dir.path().join("linked");
            std::os::unix::fs::symlink(&index, &link).unwrap();
            assert!(is_locked(&link));
            std::fs::remove_file(dir.path().join("index.lock")).unwrap();
            assert!(!is_locked(&link));
        }
    }
}
