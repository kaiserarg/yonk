//! The scan cache: file scans keyed by language and content hash, shared by
//! every worktree of a repo (`<git-common-dir>/yonk/testmap-cache.json`).

use super::scan::FileScan;
use crate::Language;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::Path;

/// The cache version: a fingerprint of the scanner, parser and manifest
/// sources, computed by `build.rs` (see `fingerprint.rs`). There is nothing to
/// bump: any change to those sources, a tree-sitter grammar bump included,
/// invalidates the cache, and parallel changes never share a version.
pub(super) const VERSION: &str = env!("YONK_SCAN_FINGERPRINT");

/// Entries kept from earlier builds (other worktrees, other branches) on top
/// of the ones the current build used.
const MAX_ENTRIES: usize = 50_000;

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: String,
    entries: HashMap<String, Option<FileScan>>,
}

/// The cache key of a file: language, length and FNV-1a hash of its bytes.
pub(super) fn key(lang: Language, bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{lang:?}-{}-{hash:016x}", bytes.len())
}

/// The cached scans at `path`; empty if missing, unreadable, corrupt or
/// from another cache version.
pub(super) fn load(path: &Path) -> HashMap<String, Option<FileScan>> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    match serde_json::from_str::<CacheFile>(&text) {
        Ok(file) if file.version == VERSION => file.entries,
        _ => HashMap::new(),
    }
}

/// Write `used` plus as many `old` entries as fit under [`MAX_ENTRIES`].
/// Written to a temporary file and renamed, so concurrent readers never see
/// a partial cache.
pub(super) fn save(
    path: &Path,
    mut used: HashMap<String, Option<FileScan>>,
    old: HashMap<String, Option<FileScan>>,
) -> io::Result<()> {
    for (k, v) in old {
        if used.len() >= MAX_ENTRIES {
            break;
        }
        used.entry(k).or_insert(v);
    }
    let file = CacheFile {
        version: VERSION.to_string(),
        entries: used,
    };
    let text = serde_json::to_string(&file).map_err(io::Error::other)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = dir.join(format!(".testmap-cache.{}.{nanos}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
