//! Per-agent heads-up note queue, shared by every worktree of a repo.
//!
//! When one agent changes an entity that another agent's code uses, a
//! heads-up [`Note`] is queued for that other agent. Notes live under the
//! repo's common git dir (`git rev-parse --git-common-dir`), so every
//! worktree reads and writes the same queues:
//! `<common>/yonk/headsup/<agent>.jsonl`, one JSON note per line.
//!
//! - Notes are deduplicated by [`Note::id`], a stable hash of the source
//!   branch, the changed entity, the change kind and the target entity:
//!   re-scanning the same change never queues it twice.
//! - Every write is a read-modify-write under the shared state-file lock
//!   ([`crate::file_lock`], as the claim board and audit log), and is atomic:
//!   the new file is written to a temp file and renamed over the old one.
//!   Readers need no lock; they always see a whole file.
//! - A line that does not parse (corrupt, or written by a future version
//!   with an incompatible shape) is skipped on read and kept verbatim on
//!   rewrite, so one bad line never hides or destroys the others. Only
//!   [`Queue::prune`] drops such lines.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::file_lock::{Lock, LockError};

/// Longest agent id used as a file name as-is.
const MAX_PLAIN_NAME: usize = 100;

/// Errors from the heads-up queue.
#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("heads-up queue I/O on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("timed out waiting for the heads-up queue lock {0}")]
    LockTimeout(PathBuf),
    #[error("cannot encode heads-up note: {0}")]
    Encode(#[source] serde_json::Error),
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> QueueError + '_ {
    move |source| QueueError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// What changed on the source branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// The changed entity, as `path::entity`.
    pub entity: String,
    /// The kind of change (e.g. `signature`, `removed`, `behavior`), as named
    /// by the contract classifier.
    pub kind: String,
    /// The entity's contract (e.g. signature) before the change, if any.
    #[serde(default)]
    pub before: Option<String>,
    /// The entity's contract after the change, if any.
    #[serde(default)]
    pub after: Option<String>,
}

/// The code of the receiving agent that uses the changed entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteTarget {
    /// The using entity, as `path::entity`.
    pub entity: String,
    /// 1-based line of the use, when known.
    #[serde(default)]
    pub line: Option<u32>,
}

/// One heads-up for one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Stable id: see [`note_id`]. Set by [`Note::new`].
    pub id: String,
    /// The agent the note is for; picks the queue file.
    pub to_agent: String,
    /// The agent that made the change.
    pub from_agent: String,
    /// The branch the change is on.
    pub from_branch: String,
    pub change: Change,
    pub target: NoteTarget,
    /// When the note was queued (Unix seconds).
    pub created: u64,
    /// When the note was shown to its agent (Unix seconds), or `None`.
    #[serde(default)]
    pub delivered: Option<u64>,
}

impl Note {
    /// A new, undelivered note with its id computed from its content.
    pub fn new(
        to_agent: &str,
        from_agent: &str,
        from_branch: &str,
        change: Change,
        target: NoteTarget,
        created: u64,
    ) -> Self {
        Note {
            id: note_id(from_branch, &change.entity, &change.kind, &target.entity),
            to_agent: to_agent.to_string(),
            from_agent: from_agent.to_string(),
            from_branch: from_branch.to_string(),
            change,
            target,
            created,
            delivered: None,
        }
    }
}

/// The stable id of a note: 32 hex digits of a 128-bit FNV-1a hash over the
/// source branch, changed entity, change kind and target entity. Each part
/// is length-prefixed, so no two different tuples hash the same input.
pub fn note_id(from_branch: &str, changed: &str, kind: &str, target: &str) -> String {
    let mut h = Fnv128::new();
    for part in [from_branch, changed, kind, target] {
        h.write(&(part.len() as u64).to_le_bytes());
        h.write(part.as_bytes());
    }
    format!("{:032x}", h.0)
}

struct Fnv128(u128);

impl Fnv128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    fn new() -> Self {
        Fnv128(Self::OFFSET)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u128::from(b);
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }
}

/// The agent id, resolved the way `yonk claim --auto` does: `flag` if
/// non-empty, else `$YONK_AGENT_ID`, else `$YONK_AGENT` (each if non-empty),
/// else the worktree's top-level path `top`. `env` reads a variable.
pub fn resolve_agent_id(
    flag: Option<String>,
    env: impl Fn(&str) -> Option<String>,
    top: &Path,
) -> String {
    [flag, env("YONK_AGENT_ID"), env("YONK_AGENT")]
        .into_iter()
        .flatten()
        .find(|a| !a.is_empty())
        .unwrap_or_else(|| top.to_string_lossy().into_owned())
}

/// The file name (without `.jsonl`) of an agent's queue. Simple lowercase ids
/// are used as-is; any other id (a worktree path, say) is reduced to safe
/// characters and suffixed with a hash of the full id, so distinct ids never
/// share a file and no id can escape the queue directory. An id with an
/// uppercase letter is hashed too: on a case-insensitive file system (macOS,
/// Windows) `Agent-B.jsonl` and `agent-b.jsonl` are the same file.
pub fn queue_file_stem(agent: &str) -> String {
    let plain = !agent.is_empty()
        && agent.len() <= MAX_PLAIN_NAME
        && !agent.starts_with('.')
        && agent.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        });
    if plain {
        return agent.to_string();
    }
    let mut safe: String = agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Keep the readable part short and from the end (a path's last
    // components say the most).
    if safe.len() > 48 {
        safe = safe[safe.len() - 48..].to_string();
    }
    let safe = safe.trim_matches('_');
    let mut h = Fnv128::new();
    h.write(agent.as_bytes());
    format!("{safe}~{:016x}", h.0 as u64)
}

/// The heads-up queues of one repo.
#[derive(Debug, Clone)]
pub struct Queue {
    dir: PathBuf,
}

impl Queue {
    /// The queues of the repo whose common git dir is `git_common_dir`:
    /// `<dir>/yonk/headsup/`.
    pub fn for_git_dir(git_common_dir: &Path) -> Self {
        Self::at(git_common_dir.join("yonk").join("headsup"))
    }

    /// Queues kept in `dir`.
    pub fn at(dir: PathBuf) -> Self {
        Queue { dir }
    }

    /// The directory holding the queue files.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The queue file of `agent`.
    pub fn file_for(&self, agent: &str) -> PathBuf {
        self.dir.join(format!("{}.jsonl", queue_file_stem(agent)))
    }

    /// Queue `notes`, each for its [`Note::to_agent`]. A note whose id is
    /// already in its agent's queue (delivered or not), or repeated within
    /// `notes`, is skipped. Returns how many notes were added.
    pub fn enqueue(&self, notes: &[Note]) -> Result<usize, QueueError> {
        let mut by_agent: BTreeMap<&str, Vec<&Note>> = BTreeMap::new();
        for n in notes {
            by_agent.entry(n.to_agent.as_str()).or_default().push(n);
        }
        let mut added = 0;
        for (agent, notes) in by_agent {
            added += self.update(agent, |lines| {
                let mut seen: HashSet<String> = lines
                    .iter()
                    .filter_map(|l| match l {
                        Line::Note(n) => Some(n.id.clone()),
                        Line::Raw(_) => None,
                    })
                    .collect();
                let mut added = 0;
                for n in notes {
                    if seen.insert(n.id.clone()) {
                        lines.push(Line::Note(Box::new((*n).clone())));
                        added += 1;
                    }
                }
                (added > 0, added)
            })?;
        }
        Ok(added)
    }

    /// `agent`'s undelivered notes, oldest first (queue order). Lines that do
    /// not parse are skipped. A missing queue is empty.
    pub fn pending(&self, agent: &str) -> Result<Vec<Note>, QueueError> {
        Ok(self
            .notes(agent)?
            .into_iter()
            .filter(|n| n.delivered.is_none())
            .collect())
    }

    /// All of `agent`'s notes that parse, delivered or not, in queue order.
    pub fn notes(&self, agent: &str) -> Result<Vec<Note>, QueueError> {
        Ok(load(&self.file_for(agent))?
            .into_iter()
            .filter_map(|l| match l {
                Line::Note(n) => Some(*n),
                Line::Raw(_) => None,
            })
            .collect())
    }

    /// Mark `agent`'s notes with these ids delivered at `now`. Notes already
    /// delivered keep their first delivery time. Returns how many notes
    /// changed.
    pub fn mark_delivered(&self, agent: &str, ids: &[&str], now: u64) -> Result<usize, QueueError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let ids: HashSet<&str> = ids.iter().copied().collect();
        self.update(agent, |lines| {
            let mut changed = 0;
            for l in lines.iter_mut() {
                if let Line::Note(n) = l {
                    if n.delivered.is_none() && ids.contains(n.id.as_str()) {
                        n.delivered = Some(now);
                        changed += 1;
                    }
                }
            }
            (changed > 0, changed)
        })
    }

    /// Drop every note created before `cutoff` (Unix seconds), delivered or
    /// not, from every agent's queue, along with lines that do not parse.
    /// Returns how many notes were dropped (unparsable lines not counted).
    pub fn prune(&self, cutoff: u64) -> Result<usize, QueueError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(io_err(&self.dir)(e)),
        };
        let mut dropped = 0;
        for entry in entries {
            let path = entry.map_err(io_err(&self.dir))?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            dropped += update_file(&path, |lines| {
                let before = lines.len();
                let mut notes_dropped = 0;
                lines.retain(|l| match l {
                    Line::Note(n) if n.created < cutoff => {
                        notes_dropped += 1;
                        false
                    }
                    Line::Note(_) => true,
                    Line::Raw(_) => false,
                });
                (lines.len() != before, notes_dropped)
            })?;
        }
        Ok(dropped)
    }

    /// Read-modify-write `agent`'s queue under its lock.
    fn update<R>(
        &self,
        agent: &str,
        f: impl FnOnce(&mut Vec<Line>) -> (bool, R),
    ) -> Result<R, QueueError> {
        fs::create_dir_all(&self.dir).map_err(io_err(&self.dir))?;
        update_file(&self.file_for(agent), f)
    }
}

/// One line of a queue file: a note, or a line kept as it was because it
/// does not parse. Raw lines are bytes, since they may not be UTF-8.
enum Line {
    Note(Box<Note>),
    Raw(Vec<u8>),
}

/// The lines of the queue file at `path`; a missing file has none. Blank
/// lines are dropped.
fn load(path: &Path) -> Result<Vec<Line>, QueueError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(path)(e)),
    };
    Ok(bytes
        .split(|b| *b == b'\n')
        .filter(|l| !l.iter().all(u8::is_ascii_whitespace))
        .map(|l| match serde_json::from_slice::<Note>(l) {
            Ok(n) => Line::Note(Box::new(n)),
            Err(_) => Line::Raw(l.to_vec()),
        })
        .collect())
}

/// Read-modify-write the queue file at `path` under its lock. `f` returns
/// whether to write.
fn update_file<R>(
    path: &Path,
    f: impl FnOnce(&mut Vec<Line>) -> (bool, R),
) -> Result<R, QueueError> {
    let _lock = Lock::acquire(path)?;
    let mut lines = load(path)?;
    let (write, result) = f(&mut lines);
    if write {
        write_atomic(path, &lines)?;
    }
    Ok(result)
}

/// Replace the file at `path` with `lines`: write a temp file, then rename.
fn write_atomic(path: &Path, lines: &[Line]) -> Result<(), QueueError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut buf = Vec::new();
    for l in lines {
        match l {
            Line::Note(n) => serde_json::to_writer(&mut buf, n).map_err(QueueError::Encode)?,
            Line::Raw(raw) => buf.extend_from_slice(raw),
        }
        buf.push(b'\n');
    }
    let tmp = path.with_extension(format!(
        "jsonl.tmp.{}.{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let res = (|| {
        let mut f = File::create(&tmp)?;
        f.write_all(&buf)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(io_err(path))
}

impl From<LockError> for QueueError {
    fn from(e: LockError) -> Self {
        match e {
            LockError::Timeout(path) => QueueError::LockTimeout(path),
            LockError::Io { path, source } => QueueError::Io { path, source },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::time::Duration;

    fn queue(tag: &str) -> (TempDir, Queue) {
        let dir = TempDir::new(&format!("headsup-{tag}"));
        let q = Queue::for_git_dir(&dir);
        (dir, q)
    }

    fn note(to: &str, changed: &str, target: &str, created: u64) -> Note {
        Note::new(
            to,
            "agent-a",
            "agent/a",
            Change {
                entity: changed.to_string(),
                kind: "signature".to_string(),
                before: Some("fn f(a: u32)".to_string()),
                after: Some("fn f(a: u32, b: u32)".to_string()),
            },
            NoteTarget {
                entity: target.to_string(),
                line: Some(12),
            },
            created,
        )
    }

    #[test]
    fn lives_under_the_common_git_dir() {
        let (dir, q) = queue("path");
        assert_eq!(q.dir(), dir.join("yonk").join("headsup"));
        assert_eq!(q.file_for("agent-b"), q.dir().join("agent-b.jsonl"));
        q.enqueue(&[note("agent-b", "src/a.rs::f", "src/b.rs::g", 1)])
            .unwrap();
        let text = fs::read_to_string(q.file_for("agent-b")).unwrap();
        assert_eq!(text.lines().count(), 1);
        let v: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        for key in [
            "id",
            "from_agent",
            "from_branch",
            "change",
            "target",
            "created",
        ] {
            assert!(v.get(key).is_some(), "missing {key}: {v}");
        }
        assert!(v["delivered"].is_null());
        assert_eq!(v["change"]["entity"], "src/a.rs::f");
        assert_eq!(v["target"]["line"], 12);
    }

    #[test]
    fn enqueue_twice_dedupes() {
        let (_dir, q) = queue("dedupe");
        let n1 = note("agent-b", "src/a.rs::f", "src/b.rs::g", 1);
        let n2 = note("agent-b", "src/a.rs::f", "src/b.rs::h", 1);
        assert_eq!(q.enqueue(&[n1.clone(), n2.clone()]).unwrap(), 2);
        // Same content, later time: same id, skipped.
        let again = note("agent-b", "src/a.rs::f", "src/b.rs::g", 99);
        assert_eq!(again.id, n1.id);
        assert_eq!(q.enqueue(&[again, n2.clone()]).unwrap(), 0);
        // Duplicates within one call are skipped too.
        let n3 = note("agent-b", "src/a.rs::k", "src/b.rs::g", 1);
        assert_eq!(q.enqueue(&[n3.clone(), n3]).unwrap(), 1);
        assert_eq!(q.notes("agent-b").unwrap().len(), 3);
        // Still deduped after delivery: a re-scan does not re-notify.
        q.mark_delivered("agent-b", &[&n1.id], 5).unwrap();
        assert_eq!(q.enqueue(&[n1]).unwrap(), 0);
    }

    #[test]
    fn note_id_is_stable_and_covers_each_part() {
        let base = note_id("agent/a", "a.rs::f", "signature", "b.rs::g");
        assert_eq!(base.len(), 32);
        assert_eq!(base, note_id("agent/a", "a.rs::f", "signature", "b.rs::g"));
        let others = [
            note_id("agent/x", "a.rs::f", "signature", "b.rs::g"),
            note_id("agent/a", "a.rs::x", "signature", "b.rs::g"),
            note_id("agent/a", "a.rs::f", "removed", "b.rs::g"),
            note_id("agent/a", "a.rs::f", "signature", "b.rs::x"),
            // Shifting a boundary between parts changes the id.
            note_id("agent/a", "a.rs::fsignature", "", "b.rs::g"),
        ];
        for o in others {
            assert_ne!(o, base);
        }
        // Pinned so the id never changes between versions (queued notes on
        // disk must keep deduping after an upgrade).
        assert_eq!(
            note_id("b", "c", "k", "t"),
            "5e68772fbdc15d506ae8ae26dc73c6d1"
        );
    }

    #[test]
    fn pending_returns_only_undelivered() {
        let (_dir, q) = queue("pending");
        assert!(
            q.pending("agent-b").unwrap().is_empty(),
            "missing queue is empty"
        );
        let n1 = note("agent-b", "a::f", "b::g", 1);
        let n2 = note("agent-b", "a::f", "b::h", 2);
        let n3 = note("agent-b", "a::f", "b::i", 3);
        q.enqueue(&[n1.clone(), n2.clone(), n3.clone()]).unwrap();
        q.mark_delivered("agent-b", &[&n2.id], 10).unwrap();
        let ids: Vec<String> = q
            .pending("agent-b")
            .unwrap()
            .into_iter()
            .map(|n| n.id)
            .collect();
        assert_eq!(ids, vec![n1.id, n3.id]);
    }

    #[test]
    fn mark_delivered_persists() {
        let (dir, q) = queue("delivered");
        let n1 = note("agent-b", "a::f", "b::g", 1);
        let n2 = note("agent-b", "a::f", "b::h", 2);
        q.enqueue(&[n1.clone(), n2.clone()]).unwrap();
        assert_eq!(
            q.mark_delivered("agent-b", &[&n1.id, "nope"], 10).unwrap(),
            1
        );
        // A second mark keeps the first delivery time.
        assert_eq!(q.mark_delivered("agent-b", &[&n1.id], 20).unwrap(), 0);
        // A fresh handle (another worktree, another process) sees it.
        let fresh = Queue::for_git_dir(&dir);
        let notes = fresh.notes("agent-b").unwrap();
        assert_eq!(notes[0].delivered, Some(10));
        assert_eq!(notes[1].delivered, None);
        assert_eq!(fresh.pending("agent-b").unwrap(), vec![n2]);
    }

    #[test]
    fn queues_are_per_agent() {
        let (_dir, q) = queue("agents");
        let for_b = note("agent-b", "a::f", "b::g", 1);
        let for_c = note("agent-c", "a::f", "b::g", 1);
        assert_eq!(q.enqueue(&[for_b.clone(), for_c.clone()]).unwrap(), 2);
        assert_eq!(q.pending("agent-b").unwrap(), vec![for_b.clone()]);
        assert_eq!(q.pending("agent-c").unwrap(), vec![for_c]);
        q.mark_delivered("agent-c", &[&for_b.id], 3).unwrap();
        assert_eq!(q.pending("agent-b").unwrap(), vec![for_b]);
    }

    #[test]
    fn two_threads_enqueueing_at_once_lose_nothing() {
        let (dir, _q) = queue("threads");
        const THREADS: usize = 4;
        const PER: usize = 25;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
        let handles: Vec<_> = (0..THREADS)
            .map(|t| {
                let q = Queue::for_git_dir(&dir);
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for i in 0..PER {
                        let n = note("agent-b", &format!("a::f{t}"), &format!("b::g{i}"), 1);
                        assert_eq!(q.enqueue(&[n]).unwrap(), 1);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let q = Queue::for_git_dir(&dir);
        let ids: HashSet<String> = q
            .pending("agent-b")
            .unwrap()
            .into_iter()
            .map(|n| n.id)
            .collect();
        assert_eq!(ids.len(), THREADS * PER);
        assert!(
            !q.dir().join("agent-b.jsonl.lock").exists(),
            "lock released"
        );
    }

    #[test]
    fn corrupt_lines_are_skipped_and_kept() {
        let (_dir, q) = queue("corrupt");
        let n1 = note("agent-b", "a::f", "b::g", 1);
        q.enqueue(std::slice::from_ref(&n1)).unwrap();
        let path = q.file_for("agent-b");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("{not json\n\n\u{0}\u{1}garbage\n{\"id\":\"x\"}\n");
        fs::write(&path, text).unwrap();
        assert_eq!(q.pending("agent-b").unwrap(), vec![n1.clone()]);
        // Writes go on, and keep the unreadable lines for a newer reader.
        let n2 = note("agent-b", "a::f", "b::h", 2);
        assert_eq!(q.enqueue(std::slice::from_ref(&n2)).unwrap(), 1);
        assert_eq!(q.mark_delivered("agent-b", &[&n1.id], 3).unwrap(), 1);
        assert_eq!(q.pending("agent-b").unwrap(), vec![n2]);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("{not json"), "{text}");
        // Invalid UTF-8 does not stop the read either.
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(b"\xff\xfe\n");
        fs::write(&path, bytes).unwrap();
        assert_eq!(q.notes("agent-b").unwrap().len(), 2);
    }

    #[test]
    fn bad_lines_are_kept_byte_for_byte() {
        let (_dir, q) = queue("bytes");
        let n1 = note("agent-b", "a::f", "b::g", 1);
        q.enqueue(std::slice::from_ref(&n1)).unwrap();
        let path = q.file_for("agent-b");
        // Not UTF-8, and ending in a carriage return.
        let bad = b"\xff{bad\r\n";
        let has_bad = || {
            let bytes = fs::read(&path).unwrap();
            bytes.windows(bad.len()).any(|w| w == bad)
        };
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(bad);
        fs::write(&path, bytes).unwrap();
        let n2 = note("agent-b", "a::f", "b::h", 2);
        assert_eq!(q.enqueue(std::slice::from_ref(&n2)).unwrap(), 1);
        assert!(has_bad(), "kept by enqueue");
        assert_eq!(q.mark_delivered("agent-b", &[&n1.id], 3).unwrap(), 1);
        assert!(has_bad(), "kept by mark_delivered");
        assert_eq!(q.pending("agent-b").unwrap(), vec![n2]);
        assert_eq!(q.prune(0).unwrap(), 0);
        assert!(!has_bad(), "dropped by prune");
        assert_eq!(q.notes("agent-b").unwrap().len(), 2);
    }

    #[test]
    fn prune_drops_old_notes_in_every_queue() {
        let (_dir, q) = queue("prune");
        assert_eq!(q.prune(100).unwrap(), 0, "no queue dir yet");
        let old_b = note("agent-b", "a::f", "b::g", 10);
        let new_b = note("agent-b", "a::f", "b::h", 200);
        let old_c = note("agent-c", "a::f", "b::g", 50);
        q.enqueue(&[old_b, new_b.clone(), old_c]).unwrap();
        let path = q.file_for("agent-b");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("junk\n");
        fs::write(&path, text).unwrap();
        assert_eq!(q.prune(100).unwrap(), 2);
        assert_eq!(q.notes("agent-b").unwrap(), vec![new_b]);
        assert!(q.notes("agent-c").unwrap().is_empty());
        assert!(!fs::read_to_string(&path).unwrap().contains("junk"));
        assert_eq!(q.prune(100).unwrap(), 0);
    }

    #[test]
    fn stale_lock_is_broken() {
        let (_dir, q) = queue("stale");
        fs::create_dir_all(q.dir()).unwrap();
        let lock = q.file_for("agent-b").with_extension("jsonl.lock");
        fs::write(&lock, "dead 1 2\n").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(120);
        File::options()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(q.enqueue(&[note("agent-b", "a::f", "b::g", 1)]).unwrap(), 1);
    }

    #[test]
    fn a_lock_file_left_under_the_os_lock_is_broken_at_once() {
        // Queue writes take the shared lock (crate::file_lock), OS lock
        // included: a lock file a crashed holder of the OS lock left
        // behind does not block the queue until it goes stale.
        let (_dir, q) = queue("orphan");
        fs::create_dir_all(q.dir()).unwrap();
        let lock = q.file_for("agent-b").with_extension("jsonl.lock");
        fs::write(
            &lock,
            format!("{}4242 1 0\n", crate::file_lock::UNDER_OS_LOCK),
        )
        .unwrap();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert_eq!(q.enqueue(&[note("agent-b", "a::f", "b::g", 1)]).unwrap(), 1);
            assert!(!lock.exists());
            // The OS-lock file is never removed, and prune skips it.
            let flock = q.file_for("agent-b").with_extension("jsonl.flock");
            assert!(flock.exists());
            assert_eq!(q.prune(u64::MAX).unwrap(), 1);
            assert!(flock.exists());
        }
    }

    #[test]
    fn lock_timeout_maps_to_the_queue_error() {
        let p = PathBuf::from("/x/agent-b.jsonl.lock");
        let e = QueueError::from(LockError::Timeout(p.clone()));
        assert!(matches!(&e, QueueError::LockTimeout(q) if *q == p));
        assert!(e.to_string().contains("heads-up queue lock"), "{e}");
    }

    #[test]
    fn agent_file_names_are_safe_and_distinct() {
        let cases = [("agent-b", "agent-b"), ("worker_1.2", "worker_1.2")];
        for (id, want) in cases {
            assert_eq!(queue_file_stem(id), want);
        }
        let tricky = [
            "/home/user/wt/yonk-dff.28.2",
            "/home/user/wt/yonk-dff_28_2",
            "..",
            ".hidden",
            "",
            "a/b",
            "a_b~x",
            "a\\b",
            "naïve",
            &"x".repeat(300),
        ];
        let mut stems = HashSet::new();
        for id in tricky {
            let stem = queue_file_stem(id);
            assert!(
                !stem.is_empty() && !stem.starts_with('.'),
                "{id:?} -> {stem:?}"
            );
            assert!(
                stem.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b)),
                "{id:?} -> {stem:?}"
            );
            assert!(stem.len() <= MAX_PLAIN_NAME, "{id:?} -> {stem:?}");
            assert!(stems.insert(stem), "{id:?} collides");
        }
        assert!(queue_file_stem("/home/user/wt/yonk-dff.28.2").contains("yonk-dff"));
    }

    #[test]
    fn ids_differing_only_in_case_get_distinct_files() {
        // One file on a case-insensitive file system would mix the queues.
        for (a, b) in [("Agent-B", "agent-b"), ("WT", "wt"), ("wT", "Wt")] {
            assert_ne!(
                queue_file_stem(a).to_ascii_lowercase(),
                queue_file_stem(b).to_ascii_lowercase(),
                "{a} and {b}"
            );
        }
        assert_eq!(queue_file_stem("agent-b"), "agent-b");
    }

    #[test]
    fn agent_id_resolves_like_claim_auto() {
        let top = Path::new("/repo/wt");
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        type Vars = &'static [(&'static str, &'static str)];
        let cases: &[(Option<&str>, Vars, &str)] = &[
            (
                Some("flag"),
                &[("YONK_AGENT_ID", "id"), ("YONK_AGENT", "ag")],
                "flag",
            ),
            (
                Some(""),
                &[("YONK_AGENT_ID", "id"), ("YONK_AGENT", "ag")],
                "id",
            ),
            (None, &[("YONK_AGENT_ID", ""), ("YONK_AGENT", "ag")], "ag"),
            (None, &[("YONK_AGENT", "")], "/repo/wt"),
            (None, &[], "/repo/wt"),
        ];
        for (flag, vars, want) in cases {
            let got = resolve_agent_id(flag.map(str::to_string), env(vars), top);
            assert_eq!(&got, want, "flag {flag:?} env {vars:?}");
        }
    }
}
