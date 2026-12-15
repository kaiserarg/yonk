//! Per-blob fingerprint cache for drift radar ([`super::scan`]).
//!
//! Fingerprinting means parsing, and `yonk dupes` (and its pre-edit hook)
//! runs often on repos whose files rarely change. The cache maps a git blob
//! id to the fingerprints of every function in that blob, so an unchanged
//! file is never parsed twice.
//!
//! * Location: `<git-common-dir>/yonk/dupes-cache.v1`, shared by every
//!   worktree of the repo.
//! * Content: every function and method with at least one normalised
//!   token. [`super::DupesOptions::min_tokens`] is applied on load, so one
//!   cache serves every `--min-tokens`.
//! * Format: compact little-endian binary behind a magic, a format version
//!   and a *probe*: the fingerprint of a fixed snippet. When the
//!   fingerprinting algorithm changes, the probe changes and the old cache
//!   is ignored instead of returning stale prints.
//! * Writes are atomic (temp file + rename); a concurrent writer simply
//!   wins. A missing, truncated or corrupt cache is ignored, never an error.
//! * Size is bounded: past [`MAX_ENTRIES`] blobs, entries not used by the
//!   current run are dropped on save.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{fingerprint_source, DupesOptions, Fingerprint};
use crate::{EntityKind, Language};

/// File name under `<git-common-dir>/yonk/`.
pub const FILE_NAME: &str = "dupes-cache.v1";
/// Blobs kept before unused entries are pruned.
pub const MAX_ENTRIES: usize = 20_000;

const MAGIC: &[u8; 8] = b"YONKDUPC";
const FORMAT: u32 = 1;

/// One function of a cached blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedFn {
    pub name: String,
    /// [`EntityKind::Function`] or [`EntityKind::Method`].
    pub kind: EntityKind,
    /// 1-based first and last line.
    pub lines: (u32, u32),
    pub print: Fingerprint,
}

/// Every function of `src` with at least one token, or nothing when the
/// file does not parse.
pub fn fingerprint_all(lang: Language, src: &str) -> Vec<CachedFn> {
    let opts = DupesOptions {
        min_tokens: 1,
        ..DupesOptions::default()
    };
    fingerprint_source(lang, src, &opts)
        .map(|v| {
            v.into_iter()
                .map(|f| CachedFn {
                    name: f.name,
                    kind: f.kind,
                    lines: f.lines,
                    print: f.print,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Functions of one blob, shared between the cache and its readers.
pub type Prints = Arc<Vec<CachedFn>>;

#[derive(Debug, Default)]
struct Inner {
    /// Blob id -> (functions, used by this run).
    entries: HashMap<String, (Prints, bool)>,
    dirty: bool,
}

/// The fingerprint cache. `get` and `put` may be called from many threads.
#[derive(Debug, Default)]
pub struct Cache {
    /// `None`: caching is disabled; `get` misses and `save` does nothing.
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
}

impl Cache {
    /// A cache that never hits and never writes.
    pub fn disabled() -> Self {
        Cache::default()
    }

    /// Load the cache at `path`; a missing or unreadable file gives an
    /// empty cache.
    pub fn load(path: PathBuf) -> Self {
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|bytes| decode(&bytes, probe()))
            .unwrap_or_default();
        Cache {
            path: Some(path),
            inner: Mutex::new(Inner {
                entries: entries
                    .into_iter()
                    .map(|(k, v)| (k, (Arc::new(v), false)))
                    .collect(),
                dirty: false,
            }),
        }
    }

    /// The cache file of the repo whose git common dir is `common`.
    pub fn path_for(common: &Path) -> PathBuf {
        common.join("yonk").join(FILE_NAME)
    }

    pub fn enabled(&self) -> bool {
        self.path.is_some()
    }

    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A poisoned lock only means another thread panicked mid-insert;
        // the map itself is still consistent.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The functions of blob `oid`, marking it used.
    pub fn get(&self, oid: &str) -> Option<Prints> {
        if !self.enabled() {
            return None;
        }
        let mut inner = self.lock();
        let slot = inner.entries.get_mut(oid)?;
        slot.1 = true;
        Some(Arc::clone(&slot.0))
    }

    /// Remember the functions of blob `oid`.
    pub fn put(&self, oid: &str, prints: Prints) {
        if !self.enabled() {
            return;
        }
        let mut inner = self.lock();
        inner.entries.insert(oid.to_string(), (prints, true));
        inner.dirty = true;
    }

    /// Write the cache back if it changed (or must be pruned). Errors are
    /// ignored: the cache is an optimisation.
    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let mut inner = self.lock();
        if inner.entries.len() > MAX_ENTRIES {
            inner.entries.retain(|_, (_, used)| *used);
            inner.dirty = true;
        }
        if !inner.dirty {
            return;
        }
        let bytes = encode(
            inner.entries.iter().map(|(k, (v, _))| (k.as_str(), &v[..])),
            probe(),
        );
        if write_atomic(path, &bytes).is_ok() {
            inner.dirty = false;
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A hash of the fingerprints of a fixed snippet: changes whenever the
/// fingerprinting algorithm does.
pub fn probe() -> u64 {
    const SNIPPET: &str = "function probe(a, b) {\n  // c\n  const x = a.size + \"s\" + 1;\n  if (x > b) { return [x, b]; }\n  return null;\n}\nclass K { m(q) { return q.r(2); } }\n";
    let mut h = u64::from(FORMAT);
    for f in fingerprint_all(Language::TypeScript, SNIPPET) {
        h = h.rotate_left(7) ^ f.print.exact;
        h = h.rotate_left(7) ^ u64::from(f.print.tokens);
        for s in &f.print.shingles {
            h = h.rotate_left(3) ^ s;
        }
    }
    h
}

fn kind_code(k: EntityKind) -> u8 {
    match k {
        EntityKind::Method => 1,
        _ => 0,
    }
}

/// Serialize entries (any order).
pub fn encode<'a>(entries: impl Iterator<Item = (&'a str, &'a [CachedFn])>, probe: u64) -> Vec<u8> {
    let entries: Vec<_> = entries.collect();
    let mut out = Vec::with_capacity(64 + entries.len() * 128);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_le_bytes());
    out.extend_from_slice(&probe.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    let put_str = |out: &mut Vec<u8>, s: &str| {
        // Names are short; a longer one is cut at a char boundary.
        let mut n = s.len().min(u16::MAX as usize);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        out.extend_from_slice(&(n as u16).to_le_bytes());
        out.extend_from_slice(&s.as_bytes()[..n]);
    };
    for (key, fns) in entries {
        put_str(&mut out, key);
        out.extend_from_slice(&(fns.len() as u32).to_le_bytes());
        for f in fns {
            put_str(&mut out, &f.name);
            out.push(kind_code(f.kind));
            out.extend_from_slice(&f.lines.0.to_le_bytes());
            out.extend_from_slice(&f.lines.1.to_le_bytes());
            out.extend_from_slice(&f.print.exact.to_le_bytes());
            out.extend_from_slice(&f.print.tokens.to_le_bytes());
            out.extend_from_slice(&(f.print.shingles.len() as u32).to_le_bytes());
            for s in &f.print.shingles {
                out.extend_from_slice(&s.to_le_bytes());
            }
        }
    }
    out
}

struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.buf.len() < n {
            return None;
        }
        let (head, rest) = self.buf.split_at(n);
        self.buf = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2)?.try_into().ok().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8)?.try_into().ok().map(u64::from_le_bytes)
    }
    fn str(&mut self) -> Option<String> {
        let n = usize::from(self.u16()?);
        std::str::from_utf8(self.take(n)?).ok().map(str::to_string)
    }
}

/// Parse a cache file; `None` when it is corrupt or from another version
/// of the format or the algorithm.
pub fn decode(bytes: &[u8], probe: u64) -> Option<Vec<(String, Vec<CachedFn>)>> {
    let mut r = Reader { buf: bytes };
    if r.take(MAGIC.len())? != MAGIC || r.u32()? != FORMAT || r.u64()? != probe {
        return None;
    }
    let count = r.u32()? as usize;
    // Every entry takes at least 6 bytes: reject absurd counts up front.
    let mut out = Vec::with_capacity(count.min(r.buf.len() / 6));
    for _ in 0..count {
        let key = r.str()?;
        let n = r.u32()? as usize;
        let mut fns = Vec::with_capacity(n.min(r.buf.len() / 31));
        for _ in 0..n {
            let name = r.str()?;
            let kind = match r.u8()? {
                0 => EntityKind::Function,
                1 => EntityKind::Method,
                _ => return None,
            };
            let lines = (r.u32()?, r.u32()?);
            let exact = r.u64()?;
            let tokens = r.u32()?;
            let ns = r.u32()? as usize;
            let raw = r.take(ns.checked_mul(8)?)?;
            let shingles = raw
                .chunks_exact(8)
                .map(|c| u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                .collect();
            fns.push(CachedFn {
                name,
                kind,
                lines,
                print: Fingerprint::from_parts(exact, tokens, shingles),
            });
        }
        out.push((key, fns));
    }
    if !r.buf.is_empty() {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "export function a(x: number) {\n  return x * 2 + 1;\n}\n\nclass C {\n  m(y) { return this.q(y); }\n}\n";

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yonk-dupes-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("yonk").join(FILE_NAME)
    }

    #[test]
    fn encode_decode_round_trip() {
        let fns = fingerprint_all(Language::TypeScript, SRC);
        assert_eq!(fns.len(), 2, "{fns:?}");
        assert_eq!(fns[1].kind, EntityKind::Method);
        let bytes = encode([("abc", &fns[..]), ("empty", &[][..])].into_iter(), 7);
        let back = decode(&bytes, 7).expect("decodes");
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].0, "abc");
        assert_eq!(back[0].1, fns);
        assert!(back[1].1.is_empty());
        // Another probe (algorithm change): ignored.
        assert!(decode(&bytes, 8).is_none());
        // Truncated anywhere, or trailing junk: ignored, never a panic.
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut], 7).is_none(), "cut at {cut}");
        }
        let mut junk = bytes.clone();
        junk.push(0);
        assert!(decode(&junk, 7).is_none());
        assert!(decode(b"garbage", 7).is_none());
    }

    #[test]
    fn save_and_load_through_the_file() {
        let path = tmp("file");
        let fns = Arc::new(fingerprint_all(Language::TypeScript, SRC));
        let cache = Cache::load(path.clone());
        assert!(cache.is_empty());
        assert!(cache.get("oid1").is_none());
        cache.put("oid1", Arc::clone(&fns));
        cache.save();
        assert!(path.is_file());

        let again = Cache::load(path.clone());
        assert_eq!(again.len(), 1);
        assert_eq!(again.get("oid1").as_deref(), Some(&*fns));

        // A corrupt file is an empty cache, and is replaced on save.
        std::fs::write(&path, b"YONKDUPC\x01\0\0\0broken").unwrap();
        let broken = Cache::load(path.clone());
        assert!(broken.is_empty());
        broken.put("oid2", fns);
        broken.save();
        assert_eq!(Cache::load(path.clone()).len(), 1);

        // Disabled: never hits, never writes.
        let off = Cache::disabled();
        off.put("x", Arc::new(Vec::new()));
        assert!(off.get("x").is_none());
        off.save();
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn probe_is_stable_within_a_build() {
        assert_eq!(probe(), probe());
        assert_ne!(probe(), u64::from(FORMAT));
    }
}
