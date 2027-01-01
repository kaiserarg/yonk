//! Audit log of agent merges and collisions. Owned by bead yonk-mub.4.
//!
//! An append-only, tamper-evident record of who (which agent) landed what,
//! which checks ran and which policies applied. One JSON object per line in
//! `yonk/audit.jsonl` under the repo's common git dir, so every worktree of a
//! repo shares one log and nothing leaves the machine.
//!
//! Each line is a [`Sealed`] record: the caller's [`Entry`] plus a sequence
//! number, the hash of the previous record and its own hash. The hash is
//! SHA-256 over a canonical (sorted-key, compact) JSON encoding of the record
//! without its `hash` field, so editing, deleting, reordering or inserting a
//! line breaks the chain and [`AuditLog::verify`] reports where.
//!
//! A hash chain alone cannot catch someone rewriting the whole file with a
//! fresh, valid chain. So the log of a repo ([`AuditLog::for_git_dir`]) also
//! anchors its head outside the file (bead yonk-ocuk): every append points
//! the git ref [`ANCHOR_REF`] at a blob holding the new record's sequence
//! number and hash, and every read checks that the record at that sequence
//! number still has that hash. A full rewrite, or a truncation below the
//! anchor, is then reported as tampering. The ref can be pushed to a remote
//! (`git push origin refs/yonk/audit-head`), where a local rewrite cannot
//! reach it. A log with no anchor ref (an older log, or one read with
//! `--log FILE`) verifies as before, unanchored.
//!
//! Appends are serialized by the shared state-file lock ([`crate::file_lock`]:
//! an OS lock queueing waiters plus a token lock file that a holder removes
//! only while it is still its own) and written with one `write` call, so
//! concurrent agents never interleave or fork the chain.
//!
//! `yonk queue run --record` writes one record per pull request that lands or
//! is sent back. With a remote, the same lines are kept in a Git ref there
//! instead of this file: see [`crate::queue::audit_ref`].

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::file_lock::{Lock, LockError};

/// `prev` of the first record: 64 zeros.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The git ref that anchors the log's head (see the module docs).
pub const ANCHOR_REF: &str = "refs/yonk/audit-head";
/// First line of the anchor blob.
const ANCHOR_MAGIC: &str = "yonk-audit-anchor 1";

/// Errors from the audit log.
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("audit log I/O on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("timed out waiting for the audit log lock {0}")]
    LockTimeout(PathBuf),
    #[error("incomplete audit record: {0}")]
    Incomplete(String),
    #[error("audit log anchor ({ANCHOR_REF}): {0}")]
    Anchor(String),
    #[error("audit log in {0}")]
    Ref(String, #[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("audit log {path} is broken at line {line}: {reason}")]
    Tampered {
        path: PathBuf,
        /// 1-based line number of the first bad record.
        line: usize,
        reason: String,
    },
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> AuditError + '_ {
    move |source| AuditError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// A change landed through the merge queue (or `yonk ci`).
    Landing,
    /// A merge ran (e.g. the merge driver) without landing anything.
    Merge,
    /// Two agents' changes collided (claim overlap or merge conflict).
    Collision,
}

/// Result of one check run before landing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Fail,
    Skipped,
}

/// One check (test suite, lint, semantic check, ...) and its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRun {
    pub name: String,
    pub status: CheckStatus,
    /// Wall time in milliseconds, if measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// What the caller records. [`AuditLog::append`] seals it into the chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: EventKind,
    /// Unix seconds.
    pub time: u64,
    /// The agent that acted (who landed, or who hit the collision).
    pub agent: String,
    /// Branch the change came from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// Branch the change landed on (e.g. `main`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// Commit that landed (or was merged).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
    /// The pull request, if one landed or was sent back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    /// Files involved: changed files for a landing, contested files for a collision.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Checks that ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckRun>,
    /// Policies that applied (by name).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub policies: Vec<String>,
    /// Who approved the change, where someone had to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approved_by: Vec<String>,
    /// The other agent in a collision.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub other_agent: String,
    /// Outcome in a word or two (`landed`, `rejected`, `clean`, `conflict`, ...).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outcome: String,
    /// Free text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The version of the Yonk whose queue landed it or sent it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yonk_version: Option<String>,
}

impl Entry {
    /// A bare entry; fill the other fields directly.
    pub fn new(kind: EventKind, agent: &str, time: u64) -> Self {
        Entry {
            kind,
            time,
            agent: agent.to_string(),
            branch: String::new(),
            target: String::new(),
            commit: String::new(),
            pr: None,
            files: Vec::new(),
            checks: Vec::new(),
            policies: Vec::new(),
            approved_by: Vec::new(),
            other_agent: String::new(),
            outcome: String::new(),
            note: String::new(),
            yonk_version: None,
        }
    }

    /// A queue landing: `agent` landed `commit` from `branch` onto `target`.
    pub fn landing(agent: &str, branch: &str, target: &str, commit: &str, time: u64) -> Self {
        Entry {
            branch: branch.to_string(),
            target: target.to_string(),
            commit: commit.to_string(),
            outcome: "landed".to_string(),
            ..Entry::new(EventKind::Landing, agent, time)
        }
    }

    /// A collision between `agent` and `other_agent` on `files`.
    pub fn collision(agent: &str, other_agent: &str, files: Vec<String>, time: u64) -> Self {
        Entry {
            other_agent: other_agent.to_string(),
            files,
            ..Entry::new(EventKind::Collision, agent, time)
        }
    }

    /// Check the fields a record of this kind must have. A landing needs
    /// agent, branch, target, commit and outcome; a collision needs agent and
    /// at least one file; a merge needs agent.
    pub fn validate(&self) -> Result<(), AuditError> {
        let mut missing = Vec::new();
        if self.agent.trim().is_empty() {
            missing.push("agent");
        }
        match self.kind {
            EventKind::Landing => {
                for (name, v) in [
                    ("branch", &self.branch),
                    ("target", &self.target),
                    ("commit", &self.commit),
                    ("outcome", &self.outcome),
                ] {
                    if v.trim().is_empty() {
                        missing.push(name);
                    }
                }
            }
            EventKind::Collision => {
                if self.files.is_empty() {
                    missing.push("files");
                }
            }
            EventKind::Merge => {}
        }
        if self.checks.iter().any(|c| c.name.trim().is_empty()) {
            missing.push("checks[].name");
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(AuditError::Incomplete(format!(
                "{:?} record is missing {}",
                self.kind,
                missing.join(", ")
            )))
        }
    }
}

/// A record as stored: the entry plus its place in the hash chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    /// 0-based position in the log.
    pub seq: u64,
    /// Hash of the previous record ([`GENESIS`] for the first).
    pub prev: String,
    /// SHA-256 (hex) of this record without the `hash` field.
    pub hash: String,
    #[serde(flatten)]
    pub entry: Entry,
}

/// Filter for [`AuditLog::query`]. Unset fields match everything.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub kind: Option<EventKind>,
    /// Matches the acting agent or, for collisions, the other agent.
    pub agent: Option<String>,
    pub branch: Option<String>,
    /// Matches records whose `files` contain this path.
    pub file: Option<String>,
    /// Inclusive lower bound on `time`.
    pub since: Option<u64>,
    /// Exclusive upper bound on `time`.
    pub until: Option<u64>,
    /// Keep only the newest `limit` matches.
    pub limit: Option<usize>,
}

impl Query {
    pub fn matches(&self, r: &Sealed) -> bool {
        let e = &r.entry;
        self.kind.map_or(true, |k| k == e.kind)
            && self
                .agent
                .as_deref()
                .map_or(true, |a| e.agent == a || e.other_agent == a)
            && self.branch.as_deref().map_or(true, |b| e.branch == b)
            && self
                .file
                .as_deref()
                .map_or(true, |f| e.files.iter().any(|x| x == f))
            && self.since.map_or(true, |s| e.time >= s)
            && self.until.map_or(true, |u| e.time < u)
    }

    /// The `records` that match, in their order, down to the newest `limit`.
    pub fn select(&self, records: Vec<Sealed>) -> Vec<Sealed> {
        let mut hits: Vec<Sealed> = records.into_iter().filter(|r| self.matches(r)).collect();
        if let Some(n) = self.limit {
            let drop = hits.len().saturating_sub(n);
            hits.drain(..drop);
        }
        hits
    }
}

/// Result of a successful [`AuditLog::verify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub records: u64,
    /// Hash of the last record ([`GENESIS`] for an empty log).
    pub head: String,
    /// The anchor the log was checked against; `None` when unanchored.
    pub anchor: Option<Anchor>,
}

/// Result of a successful [`AuditLog::verify_partial`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialReport {
    pub records: u64,
    /// Sequence numbers of the first and last record; `None` for an empty file.
    pub range: Option<(u64, u64)>,
    /// Hash of the last record ([`GENESIS`] for an empty file).
    pub head: String,
}

/// The head recorded outside the log, in [`ANCHOR_REF`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    /// Sequence number of the anchored record.
    pub seq: u64,
    /// Its hash.
    pub hash: String,
}

/// The audit log of one repo.
#[derive(Debug, Clone)]
pub struct AuditLog {
    file: PathBuf,
    /// The git dir holding [`ANCHOR_REF`], when the log is anchored.
    git_dir: Option<PathBuf>,
}

impl AuditLog {
    /// The log for a repo whose common git dir is `git_common_dir`
    /// (`<git_common_dir>/yonk/audit.jsonl`), anchored in its
    /// [`ANCHOR_REF`] when `git_common_dir` is a git dir.
    pub fn for_git_dir(git_common_dir: &Path) -> Self {
        AuditLog {
            file: git_common_dir.join("yonk").join("audit.jsonl"),
            git_dir: Some(git_common_dir.to_path_buf()),
        }
    }

    /// A log stored at an explicit path, not anchored.
    pub fn at(file: PathBuf) -> Self {
        AuditLog {
            file,
            git_dir: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Validate `entry`, chain it after the last record and append it.
    /// Verifies the existing chain first and refuses to extend a broken one
    /// (an edit, a torn write), so tampering is never papered over.
    pub fn append(&self, entry: Entry) -> Result<Sealed, AuditError> {
        let (mut sealed, anchored) = self.write_if(vec![entry], || true)?;
        anchored?;
        sealed
            .pop()
            .ok_or_else(|| AuditError::Incomplete("nothing was written".into()))
    }

    /// Append `entries` together with what they are about: they are written
    /// first, then `act` runs, and unless it returns true they are taken out
    /// again. So if the log is broken or can't be written, `act` never runs.
    /// An anchor that can't be moved is only a warning by then: the next append
    /// moves it.
    pub fn append_if(
        &self,
        entries: Vec<Entry>,
        act: impl FnOnce() -> bool,
    ) -> Result<(), AuditError> {
        if let (_, Err(e)) = self.write_if(entries, act)? {
            eprintln!("yonk: warning: {e}");
        }
        Ok(())
    }

    /// See [`AuditLog::append_if`]. Returns the new records, none if they were
    /// taken out again, and how moving the anchor went.
    #[allow(clippy::type_complexity)]
    fn write_if(
        &self,
        entries: Vec<Entry>,
        act: impl FnOnce() -> bool,
    ) -> Result<(Vec<Sealed>, Result<(), AuditError>), AuditError> {
        for entry in &entries {
            entry.validate()?;
        }
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir).map_err(io_err(dir))?;
        }
        let _lock = Lock::acquire(&self.file)?;
        // Check the whole chain, not just the tail: never extend a broken log.
        let records = self.read_all()?;
        let (sealed, lines) = seal(records.last(), entries)?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .map_err(io_err(&self.file))?;
        let before = f.metadata().map_err(io_err(&self.file))?.len();
        if let Err(e) = f.write_all(lines.as_bytes()).and_then(|()| f.sync_data()) {
            // A torn line would block every later append.
            let _ = f.set_len(before);
            return Err(io_err(&self.file)(e));
        }
        if !act() {
            f.set_len(before)
                .and_then(|()| f.sync_data())
                .map_err(io_err(&self.file))?;
            return Ok((Vec::new(), Ok(())));
        }
        // Still under the lock, so anchors move in record order. If this
        // fails the record stays (the chain is intact) and the next append
        // anchors again.
        let anchored = match (self.anchor_dir(), sealed.last()) {
            (Some(dir), Some(last)) => write_anchor(dir, last),
            _ => Ok(()),
        };
        Ok((sealed, anchored))
    }

    /// Every record, oldest first, after checking the whole chain and the
    /// anchor.
    pub fn read_all(&self) -> Result<Vec<Sealed>, AuditError> {
        self.read_checked().map(|(records, _)| records)
    }

    /// The records and the anchor they were checked against. The anchor is
    /// read before the file: an append writes its record before it moves the
    /// anchor, so a concurrent append never makes the file look shorter than
    /// the anchor.
    fn read_checked(&self) -> Result<(Vec<Sealed>, Option<Anchor>), AuditError> {
        let anchor = self.anchor()?;
        let out = self.parse(&self.read_text()?)?;
        if let Some(a) = &anchor {
            self.check_anchor(&out, a, ANCHOR_REF)?;
        }
        Ok((out, anchor))
    }

    /// The records of `text`, the content of a log, after checking the whole
    /// chain.
    pub(crate) fn parse(&self, text: &str) -> Result<Vec<Sealed>, AuditError> {
        self.parse_chain(text, false)
    }

    /// [`Self::parse`], where with `partial` the first record may be any in the
    /// log: its `seq` and `prev` are then where the chain starts.
    fn parse_chain(&self, text: &str, partial: bool) -> Result<Vec<Sealed>, AuditError> {
        let mut out = Vec::new();
        let mut prev = GENESIS.to_string();
        let mut first = 0;
        for (i, line) in text.lines().enumerate() {
            let line_no = i + 1;
            if line.trim().is_empty() {
                return Err(self.tampered(line_no, "blank line"));
            }
            let r = self.parse_line(line_no, line)?;
            // Record 0 starts the chain, so it is held to `GENESIS` either way.
            if partial && i == 0 && r.seq != 0 {
                first = r.seq;
                prev.clone_from(&r.prev);
            }
            let expected = first.checked_add(i as u64);
            if Some(r.seq) != expected {
                let reason = match expected {
                    Some(n) => format!("sequence number {} where {n} was expected", r.seq),
                    None => format!("sequence number {} after the last possible one", r.seq),
                };
                return Err(self.tampered(line_no, &reason));
            }
            if r.prev != prev {
                return Err(
                    self.tampered(line_no, "prev does not match the previous record's hash")
                );
            }
            prev.clone_from(&r.hash);
            out.push(r);
        }
        if !text.is_empty() && !text.ends_with('\n') {
            return Err(self.tampered(out.len(), "last record is truncated"));
        }
        Ok(out)
    }

    /// Check the hash chain end to end, and the anchor.
    pub fn verify(&self) -> Result<VerifyReport, AuditError> {
        let (all, anchor) = self.read_checked()?;
        Ok(VerifyReport {
            records: all.len() as u64,
            head: all
                .last()
                .map_or_else(|| GENESIS.to_string(), |r| r.hash.clone()),
            anchor,
        })
    }

    /// Check a file that holds only part of a log, such as an export of a
    /// period: every record's hash, and the chain and sequence numbers from the
    /// file's first record on. What came before that record is not checked, and
    /// no anchor is. A missing file is an error: an export that is not there is
    /// not an empty one.
    pub fn verify_partial(&self) -> Result<PartialReport, AuditError> {
        let text = fs::read_to_string(&self.file).map_err(io_err(&self.file))?;
        let all = self.parse_chain(&text, true)?;
        Ok(PartialReport {
            records: all.len() as u64,
            range: all.first().zip(all.last()).map(|(a, b)| (a.seq, b.seq)),
            head: all
                .last()
                .map_or_else(|| GENESIS.to_string(), |r| r.hash.clone()),
        })
    }

    /// The anchor's current value; `None` when the log is not anchored or
    /// no anchor was written yet.
    pub fn anchor(&self) -> Result<Option<Anchor>, AuditError> {
        match self.anchor_dir() {
            Some(dir) => read_anchor(dir),
            None => Ok(None),
        }
    }

    /// The git dir to anchor in: only a real git dir (one with a `HEAD`),
    /// so a log kept in a plain directory stays unanchored.
    fn anchor_dir(&self) -> Option<&Path> {
        self.git_dir.as_deref().filter(|d| d.join("HEAD").is_file())
    }

    /// The record the anchor names must be in the log with the anchored
    /// hash: a rewritten or truncated log breaks this. `place` is where the
    /// anchor is.
    pub(crate) fn check_anchor(
        &self,
        records: &[Sealed],
        a: &Anchor,
        place: &str,
    ) -> Result<(), AuditError> {
        let line = usize::try_from(a.seq).map_or(usize::MAX, |s| s.saturating_add(1));
        match usize::try_from(a.seq).ok().and_then(|i| records.get(i)) {
            Some(r) if r.hash == a.hash => Ok(()),
            Some(_) => Err(self.tampered(
                line,
                &format!(
                    "the hash does not match the one anchored in {place}: the log was rewritten"
                ),
            )),
            None => Err(self.tampered(
                line,
                &format!(
                    "the log has {} record(s) but {place} anchors record #{}: the log was truncated or replaced",
                    records.len(),
                    a.seq
                ),
            )),
        }
    }

    /// Records matching `q`, oldest first. Verifies the chain first: a query
    /// over a tampered log is an error, not a silently wrong answer.
    pub fn query(&self, q: &Query) -> Result<Vec<Sealed>, AuditError> {
        Ok(q.select(self.read_all()?))
    }

    fn read_text(&self) -> Result<String, AuditError> {
        match fs::read_to_string(&self.file) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(io_err(&self.file)(e)),
        }
    }

    /// Parse one line and check its own hash.
    fn parse_line(&self, line_no: usize, line: &str) -> Result<Sealed, AuditError> {
        let mut value: Value = serde_json::from_str(line)
            .map_err(|e| self.tampered(line_no, &format!("not valid JSON: {e}")))?;
        let stored = match value.as_object_mut().and_then(|o| o.remove("hash")) {
            Some(Value::String(h)) => h,
            _ => return Err(self.tampered(line_no, "missing hash")),
        };
        // Hash every field as stored (unknown ones included), with `hash` empty,
        // exactly as `append` did.
        if let Some(o) = value.as_object_mut() {
            o.insert("hash".into(), Value::String(String::new()));
        }
        let mut buf = String::new();
        canonical(&value, &mut buf);
        if hex(&sha256(buf.as_bytes())) != stored {
            return Err(self.tampered(line_no, "hash does not match the record's contents"));
        }
        // The hash covers the parsed value, and the parser keeps only the last
        // of a repeated key, so text can be added to a line without changing
        // it. `append` writes compact JSON, the shortest text for a value:
        // anything longer (`buf` lacks only the hash itself) was added later.
        if buf.len() + stored.len() != line.len() {
            return Err(self.tampered(
                line_no,
                "not in the form yonk writes (repeated key, spacing or escapes)",
            ));
        }
        if let Some(o) = value.as_object_mut() {
            o.insert("hash".into(), Value::String(stored));
        }
        serde_json::from_value(value)
            .map_err(|e| self.tampered(line_no, &format!("not an audit record: {e}")))
    }

    pub(crate) fn tampered(&self, line: usize, reason: &str) -> AuditError {
        AuditError::Tampered {
            path: self.file.clone(),
            line,
            reason: reason.to_string(),
        }
    }
}

/// Chain `entries` after the record `last`: the records, and their lines as a
/// log stores them.
pub(crate) fn seal(
    last: Option<&Sealed>,
    entries: Vec<Entry>,
) -> Result<(Vec<Sealed>, String), AuditError> {
    let incomplete = |e: serde_json::Error| AuditError::Incomplete(e.to_string());
    let (mut seq, mut prev) = match last {
        None => (0, GENESIS.to_string()),
        Some(last) => (last.seq + 1, last.hash.clone()),
    };
    let (mut records, mut lines) = (Vec::with_capacity(entries.len()), String::new());
    for entry in entries {
        entry.validate()?;
        let mut sealed = Sealed {
            seq,
            prev,
            hash: String::new(),
            entry,
        };
        sealed.hash = hash_value(&serde_json::to_value(&sealed).map_err(incomplete)?);
        lines.push_str(&serde_json::to_string(&sealed).map_err(incomplete)?);
        lines.push('\n');
        seq += 1;
        prev = sealed.hash.clone();
        records.push(sealed);
    }
    Ok((records, lines))
}

/// `git --git-dir <dir> <args>` with `stdin`; stdout, trimmed. Variables
/// that would point git elsewhere (set when yonk runs from a git hook) are
/// cleared.
fn git(dir: &Path, args: &[&str], stdin: Option<&str>) -> Result<String, AuditError> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("git");
    cmd.arg("--git-dir")
        .arg(dir)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        cmd.env_remove(var);
    }
    let failed = |e: std::io::Error| AuditError::Anchor(format!("running git: {e}"));
    let mut child = cmd.spawn().map_err(failed)?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(input.as_bytes()).map_err(failed)?;
    }
    let out = child.wait_with_output().map_err(failed)?;
    if !out.status.success() {
        return Err(AuditError::Anchor(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Point [`ANCHOR_REF`] at a blob naming `r` as the head.
fn write_anchor(dir: &Path, r: &Sealed) -> Result<(), AuditError> {
    let body = anchor_text(r);
    let oid = git(dir, &["hash-object", "-w", "--stdin"], Some(&body))?;
    git(
        dir,
        &["update-ref", "-m", "yonk audit append", ANCHOR_REF, &oid],
        None,
    )?;
    Ok(())
}

/// The anchor in [`ANCHOR_REF`], `None` when the ref does not exist. A ref
/// that does not hold a well-formed anchor is an error: it was tampered with.
fn read_anchor(dir: &Path) -> Result<Option<Anchor>, AuditError> {
    let spec = format!("{ANCHOR_REF}^{{blob}}");
    let Ok(oid) = git(dir, &["rev-parse", "-q", "--verify", &spec], None) else {
        // Missing ref (or not a blob): tell the two apart.
        return match git(dir, &["rev-parse", "-q", "--verify", ANCHOR_REF], None) {
            Ok(_) => Err(AuditError::Anchor(
                "does not point to an anchor blob".into(),
            )),
            Err(_) => Ok(None),
        };
    };
    let body = git(dir, &["cat-file", "blob", &oid], None)?;
    parse_anchor(&body)
        .map(Some)
        .ok_or_else(|| AuditError::Anchor(format!("malformed anchor blob {oid}")))
}

/// What names `r` as the head of a log; [`parse_anchor`] reads it.
pub(crate) fn anchor_text(r: &Sealed) -> String {
    format!("{ANCHOR_MAGIC}\nseq {}\nhead {}\n", r.seq, r.hash)
}

pub(crate) fn parse_anchor(body: &str) -> Option<Anchor> {
    let mut lines = body.lines();
    if lines.next()? != ANCHOR_MAGIC {
        return None;
    }
    let seq = lines.next()?.strip_prefix("seq ")?.parse().ok()?;
    let hash = lines.next()?.strip_prefix("head ")?.to_string();
    let hex = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    hex.then_some(Anchor { seq, hash })
}

/// SHA-256 (hex) of `text`.
pub(crate) fn hash_text(text: &str) -> String {
    hex(&sha256(text.as_bytes()))
}

/// SHA-256 (hex) of the canonical encoding of `v`.
fn hash_value(v: &Value) -> String {
    let mut buf = String::new();
    canonical(v, &mut buf);
    hash_text(&buf)
}

/// Compact JSON with object keys sorted, independent of serde_json's map
/// ordering features.
fn canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(&map[k], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 0xf)] as char);
    }
    s
}

/// SHA-256 (FIPS 180-4). Small and dependency-free; the log hashes a few
/// hundred bytes per landing, so speed is not a concern.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (chunk, word) in out.chunks_exact_mut(4).zip(h) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    out
}

impl From<LockError> for AuditError {
    fn from(e: LockError) -> Self {
        match e {
            LockError::Timeout(path) => AuditError::LockTimeout(path),
            LockError::Io { path, source } => AuditError::Io { path, source },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::time::Duration;

    /// A log in a fresh scratch git dir; the dir goes when the guard drops.
    fn temp_log(name: &str) -> (TempDir, AuditLog) {
        let dir = TempDir::new(&format!("audit-{name}"));
        let log = AuditLog::for_git_dir(&dir);
        (dir, log)
    }

    fn landing(agent: &str, n: u64) -> Entry {
        let mut e = Entry::landing(
            agent,
            &format!("agent/{agent}"),
            "main",
            &format!("c{n}"),
            1000 + n,
        );
        e.files = vec!["src/a.ts".into()];
        e.checks = vec![
            CheckRun {
                name: "verify".into(),
                status: CheckStatus::Pass,
                duration_ms: Some(1200),
            },
            CheckRun {
                name: "semantic".into(),
                status: CheckStatus::Skipped,
                duration_ms: None,
            },
        ];
        e.policies = vec!["require-green".into(), "no-unsafe".into()];
        e
    }

    fn lines(log: &AuditLog) -> Vec<String> {
        fs::read_to_string(log.path())
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn write_lines(log: &AuditLog, lines: &[String]) {
        let mut s = lines.join("\n");
        s.push('\n');
        fs::write(log.path(), s).unwrap();
    }

    #[test]
    fn sha256_known_vectors() {
        let cases: [(&[u8], &str); 3] = [
            (
                b"",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(hex(&sha256(input)), want);
        }
        // Multi-block input.
        let million_a = vec![b'a'; 1_000_000];
        assert_eq!(
            hex(&sha256(&million_a)),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn every_landing_writes_one_complete_record() {
        let (_dir, log) = temp_log("landing");
        for n in 0..3 {
            let sealed = log.append(landing("alice", n)).unwrap();
            assert_eq!(sealed.seq, n);
            assert_eq!(lines(&log).len() as u64, n + 1, "one line per landing");
        }
        let all = log.read_all().unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].prev, GENESIS);
        for (i, r) in all.iter().enumerate() {
            // Round-trips every field the caller recorded.
            assert_eq!(r.entry, landing("alice", i as u64));
            assert_eq!(r.hash.len(), 64);
            if i > 0 {
                assert_eq!(r.prev, all[i - 1].hash);
            }
        }
        let report = log.verify().unwrap();
        assert_eq!(report.records, 3);
        assert_eq!(report.head, all[2].hash);
    }

    #[test]
    fn incomplete_landing_is_rejected_and_not_written() {
        let (_dir, log) = temp_log("incomplete");
        let blank = |f: fn(&mut Entry)| {
            let mut e = landing("alice", 0);
            f(&mut e);
            e
        };
        let bad = [
            blank(|e| e.agent.clear()),
            blank(|e| e.branch.clear()),
            blank(|e| e.target.clear()),
            blank(|e| e.commit = "  ".into()),
            blank(|e| e.outcome.clear()),
            blank(|e| e.checks[0].name.clear()),
            Entry::collision("alice", "bob", vec![], 1),
        ];
        for e in bad {
            assert!(matches!(log.append(e), Err(AuditError::Incomplete(_))));
        }
        assert!(!log.path().exists());
        assert!(log.append(Entry::new(EventKind::Merge, "alice", 1)).is_ok());
        assert!(log
            .append(Entry::collision("alice", "bob", vec!["a.go".into()], 2))
            .is_ok());
    }

    #[test]
    fn empty_log_verifies() {
        let (_dir, log) = temp_log("empty");
        assert_eq!(
            log.verify().unwrap(),
            VerifyReport {
                records: 0,
                head: GENESIS.into(),
                anchor: None,
            }
        );
        assert!(log.query(&Query::default()).unwrap().is_empty());
    }

    #[test]
    fn tampering_is_detected() {
        type Tamper = fn(&mut Vec<String>);
        let cases: [(&str, Tamper, usize); 7] = [
            (
                "edit a field",
                |l| l[1] = l[1].replace("alice", "mallory"),
                2,
            ),
            (
                "add a field",
                |l| l[1] = l[1].replacen('{', "{\"x\":1,", 1),
                2,
            ),
            (
                "delete a middle record",
                |l| {
                    l.remove(1);
                },
                2,
            ),
            ("swap records", |l| l.swap(1, 2), 2),
            (
                "duplicate a record",
                |l| {
                    let d = l[1].clone();
                    l.insert(2, d);
                },
                3,
            ),
            ("garbage line", |l| l[2] = "not json".into(), 3),
            ("blank line", |l| l.insert(1, String::new()), 2),
        ];
        for (name, tamper, bad_line) in cases {
            let (_dir, log) = temp_log("tamper");
            for n in 0..4 {
                log.append(landing("alice", n)).unwrap();
            }
            let mut l = lines(&log);
            tamper(&mut l);
            write_lines(&log, &l);
            match log.verify() {
                Err(AuditError::Tampered { line, .. }) => assert_eq!(line, bad_line, "{name}"),
                other => panic!("{name}: expected Tampered, got {other:?}"),
            }
            assert!(log.query(&Query::default()).is_err(), "{name}");
            assert!(
                matches!(
                    log.append(landing("bob", 9)),
                    Err(AuditError::Tampered { .. })
                ),
                "{name}: append must not extend a broken chain"
            );
        }
    }

    #[test]
    fn a_part_of_a_log_verifies_only_as_a_part() {
        let (dir, log) = temp_log("partial");
        for n in 0..5 {
            log.append(landing("a", n)).unwrap();
        }
        let all = lines(&log);
        let part = AuditLog::at(dir.join("part.jsonl"));

        write_lines(&part, &all[2..]);
        assert!(matches!(
            part.verify(),
            Err(AuditError::Tampered { line: 1, .. })
        ));
        let report = part.verify_partial().unwrap();
        assert_eq!((report.records, report.range), (3, Some((2, 4))));
        assert_eq!(report.head, log.verify().unwrap().head);

        // One record, and a whole log.
        write_lines(&part, &all[3..4]);
        assert_eq!(part.verify_partial().unwrap().range, Some((3, 3)));
        write_lines(&part, &all);
        assert_eq!(part.verify_partial().unwrap().range, Some((0, 4)));

        let mut rehashed = all.clone();
        rehashed[3] = forged(&all[3], "prev", Value::from(GENESIS));
        let cases: Vec<(&str, Vec<String>, usize)> = vec![
            (
                "changed first",
                vec![all[2].replace("\"c2\"", "\"cx\""), all[3].clone()],
                1,
            ),
            (
                "changed later",
                vec![all[2].clone(), all[3].replace("\"c3\"", "\"cx\"")],
                2,
            ),
            ("missing", vec![all[2].clone(), all[4].clone()], 2),
            (
                "reordered",
                vec![all[2].clone(), all[4].clone(), all[3].clone()],
                2,
            ),
            ("repeated", vec![all[2].clone(), all[2].clone()], 2),
            ("another chain", rehashed[2..].to_vec(), 2),
            ("blank first", vec![String::new(), all[2].clone()], 1),
            (
                "record 0 without its start",
                vec![forged(&all[0], "prev", Value::from("ab"))],
                1,
            ),
            (
                "past the last number",
                vec![
                    forged(&all[2], "seq", Value::from(u64::MAX)),
                    all[3].clone(),
                ],
                2,
            ),
        ];
        for (name, rows, bad_line) in cases {
            write_lines(&part, &rows);
            match part.verify_partial() {
                Err(AuditError::Tampered { line, .. }) => assert_eq!(line, bad_line, "{name}"),
                other => panic!("{name}: expected Tampered, got {other:?}"),
            }
        }

        fs::write(part.path(), &all[2]).unwrap();
        assert!(part.verify_partial().is_err(), "cut off");
        fs::write(part.path(), "").unwrap();
        let empty = part.verify_partial().unwrap();
        assert_eq!((empty.records, empty.range), (0, None));
        assert_eq!(empty.head, GENESIS);
        fs::remove_file(part.path()).unwrap();
        assert!(matches!(part.verify_partial(), Err(AuditError::Io { .. })));
    }

    /// `line` with `key` set to `value` and the hash made to fit again.
    fn forged(line: &str, key: &str, value: Value) -> String {
        let mut record: Value = serde_json::from_str(line).unwrap();
        record[key] = value;
        record["hash"] = Value::String(String::new());
        record["hash"] = Value::String(hash_value(&record));
        // As `append` writes it, fields in the record's own order.
        let sealed: Sealed = serde_json::from_value(record).unwrap();
        serde_json::to_string(&sealed).unwrap()
    }

    #[test]
    fn a_repeated_key_is_tampering() {
        // The parser keeps the last of a repeated key, so each of these lines
        // still parses to the record that was hashed.
        for (i, extra) in [r#""agent":"mallory","#, r#""hash":"x","#, " "]
            .into_iter()
            .enumerate()
        {
            let (_dir, log) = temp_log(&format!("repeated-{i}"));
            log.append(landing("alice", 0)).unwrap();
            log.append(landing("alice", 1)).unwrap();
            let mut l = lines(&log);
            l[1] = l[1].replacen('{', &format!("{{{extra}"), 1);
            write_lines(&log, &l);
            let r = log.verify();
            assert!(
                matches!(r, Err(AuditError::Tampered { line: 2, .. })),
                "{extra:?}: {r:?}"
            );
            assert!(log.read_all().is_err(), "{extra:?}");
            assert!(log.query(&Query::default()).is_err(), "{extra:?}");
        }
    }

    #[test]
    fn rewriting_a_record_with_a_fresh_hash_still_breaks_the_chain() {
        let (_dir, log) = temp_log("rehash");
        for n in 0..3 {
            log.append(landing("alice", n)).unwrap();
        }
        let mut all = log.read_all().unwrap();
        all[1].entry.agent = "mallory".into();
        all[1].hash = String::new();
        all[1].hash = hash_value(&serde_json::to_value(&all[1]).unwrap());
        let l: Vec<String> = all
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect();
        write_lines(&log, &l);
        match log.verify() {
            Err(AuditError::Tampered { line: 3, .. }) => {}
            other => panic!("expected break at line 3, got {other:?}"),
        }
    }

    #[test]
    fn truncated_tail_is_detected_and_blocks_append() {
        let (_dir, log) = temp_log("torn");
        log.append(landing("alice", 0)).unwrap();
        log.append(landing("alice", 1)).unwrap();
        let text = fs::read_to_string(log.path()).unwrap();
        fs::write(log.path(), &text[..text.len() - 1]).unwrap(); // drop final newline
        assert!(log.verify().is_err());
        assert!(matches!(
            log.append(landing("alice", 2)),
            Err(AuditError::Tampered { .. })
        ));
    }

    #[test]
    fn query_filters() {
        let (_dir, log) = temp_log("query");
        log.append(landing("alice", 0)).unwrap();
        log.append(landing("bob", 1)).unwrap();
        let mut c = Entry::collision("carol", "alice", vec!["src/b.py".into()], 1005);
        c.outcome = "conflict".into();
        log.append(c).unwrap();
        log.append(landing("alice", 10)).unwrap();

        let seqs =
            |q: Query| -> Vec<u64> { log.query(&q).unwrap().iter().map(|r| r.seq).collect() };
        assert_eq!(seqs(Query::default()), vec![0, 1, 2, 3]);
        let agent = |a: &str| Query {
            agent: Some(a.into()),
            ..Query::default()
        };
        assert_eq!(seqs(agent("alice")), vec![0, 2, 3]);
        assert_eq!(seqs(agent("bob")), vec![1]);
        assert_eq!(
            seqs(Query {
                kind: Some(EventKind::Collision),
                ..Query::default()
            }),
            vec![2]
        );
        assert_eq!(
            seqs(Query {
                kind: Some(EventKind::Landing),
                agent: Some("alice".into()),
                ..Query::default()
            }),
            vec![0, 3]
        );
        assert_eq!(
            seqs(Query {
                file: Some("src/b.py".into()),
                ..Query::default()
            }),
            vec![2]
        );
        assert_eq!(
            seqs(Query {
                branch: Some("agent/bob".into()),
                ..Query::default()
            }),
            vec![1]
        );
        assert_eq!(
            seqs(Query {
                since: Some(1001),
                until: Some(1010),
                ..Query::default()
            }),
            vec![1, 2]
        );
        assert_eq!(
            seqs(Query {
                limit: Some(2),
                ..Query::default()
            }),
            vec![2, 3]
        );
    }

    #[test]
    fn concurrent_appends_keep_one_unbroken_chain() {
        let (_dir, log) = temp_log("concurrent");
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for n in 0..10 {
                        log.append(landing(&format!("agent{t}"), n)).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let report = log.verify().unwrap();
        assert_eq!(report.records, 80);
        for t in 0..8 {
            let q = Query {
                agent: Some(format!("agent{t}")),
                ..Query::default()
            };
            assert_eq!(log.query(&q).unwrap().len(), 10);
        }
    }

    #[test]
    fn hash_ignores_key_order() {
        let a: Value = serde_json::from_str(r#"{"b":1,"a":{"y":[1,"x"],"x":null}}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":{"x":null,"y":[1,"x"]},"b":1}"#).unwrap();
        assert_eq!(hash_value(&a), hash_value(&b));
        let mut s = String::new();
        canonical(&a, &mut s);
        assert_eq!(s, r#"{"a":{"x":null,"y":[1,"x"]},"b":1}"#);
    }

    // ------------------------------------------------ lock ownership (yonk-gil3)

    /// Env vars that turn [`audit_lock_child`] into a helper process.
    const CHILD_ROLE: &str = "YONK_TEST_AUDIT_LOCK_CHILD";
    const CHILD_DIR: &str = "YONK_TEST_AUDIT_LOCK_DIR";

    fn temp_dir(name: &str) -> TempDir {
        TempDir::new(&format!("audit-{name}"))
    }

    /// Re-run this test binary as a helper process playing `role`.
    fn spawn_child(role: &str, dir: &Path) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audit::tests::audit_lock_child",
                "--test-threads=1",
            ])
            .env(CHILD_ROLE, role)
            .env(CHILD_DIR, dir)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    fn age(path: &Path) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
            .unwrap();
    }

    /// Helper process body; a no-op in a normal test run. Role `append`
    /// adds 25 records to the log in `dir`. (The lock-ownership tests that
    /// used a `steal` role live in `file_lock` now.)
    #[test]
    fn audit_lock_child() {
        let (Ok(role), Some(dir)) = (std::env::var(CHILD_ROLE), std::env::var_os(CHILD_DIR)) else {
            return;
        };
        let dir = PathBuf::from(dir);
        let log = AuditLog::at(dir.join("audit.jsonl"));
        match role.as_str() {
            "append" => {
                for n in 0..25 {
                    log.append(landing(&format!("p{}", std::process::id()), n))
                        .unwrap();
                }
            }
            other => panic!("unknown child role {other}"),
        }
    }

    #[test]
    fn a_lock_file_left_under_the_os_lock_is_broken_at_once() {
        // Appends take the shared lock (crate::file_lock), OS lock
        // included: a lock file a crashed holder of the OS lock left
        // behind does not block the log until it goes stale.
        let (_dir, log) = temp_log("orphan");
        let lock = log.path().with_extension("jsonl.lock");
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(
            &lock,
            format!("{}4242 1 0\n", crate::file_lock::UNDER_OS_LOCK),
        )
        .unwrap();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            log.append(landing("a", 0)).unwrap();
            assert!(!lock.exists());
            assert!(log.path().with_extension("jsonl.flock").exists());
        }
    }

    #[test]
    fn lock_timeout_maps_to_the_audit_error() {
        let p = PathBuf::from("/x/audit.jsonl.lock");
        let e = AuditError::from(LockError::Timeout(p.clone()));
        assert!(matches!(&e, AuditError::LockTimeout(q) if *q == p));
        assert!(e.to_string().contains("audit log lock"), "{e}");
    }

    #[test]
    fn a_stale_audit_lock_is_broken_and_appends_go_on() {
        let (_dir, log) = temp_log("stale");
        let lock = log.path().with_extension("jsonl.lock");
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(&lock, "99999 0 0\n").unwrap();
        age(&lock);
        log.append(landing("a", 0)).unwrap();
        assert!(!lock.exists());
        assert_eq!(log.verify().unwrap().records, 1);
    }

    #[test]
    fn processes_appending_at_once_keep_one_chain() {
        let dir = temp_dir("processes");
        let children: Vec<_> = (0..4).map(|_| spawn_child("append", &dir)).collect();
        for mut c in children {
            assert!(c.wait().unwrap().success(), "a helper process failed");
        }
        let log = AuditLog::at(dir.join("audit.jsonl"));
        assert_eq!(log.verify().unwrap().records, 100);
        assert!(!dir.join("audit.jsonl.lock").exists());
    }

    // ------------------------------------------------- head anchor (yonk-ocuk)

    /// A log in a fresh `git init` repo, so it is anchored.
    fn git_log(name: &str) -> (TempDir, AuditLog) {
        let dir = temp_dir(&format!("anchor-{name}"));
        let st = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .status()
            .expect("git is installed");
        assert!(st.success());
        let log = AuditLog::for_git_dir(&dir.join(".git"));
        (dir, log)
    }

    fn tampered_reason(r: Result<impl std::fmt::Debug, AuditError>) -> (usize, String) {
        match r {
            Err(AuditError::Tampered { line, reason, .. }) => (line, reason),
            other => panic!("expected tampering, got {other:?}"),
        }
    }

    #[test]
    fn appends_anchor_the_head_in_a_git_ref() {
        let (_dir, log) = git_log("ref");
        for n in 0..3 {
            log.append(landing("a", n)).unwrap();
        }
        let report = log.verify().unwrap();
        assert_eq!(
            report.anchor,
            Some(Anchor {
                seq: 2,
                hash: report.head.clone()
            })
        );
    }

    #[test]
    fn a_full_rewrite_with_a_valid_chain_is_caught_by_the_anchor() {
        let (dir, log) = git_log("rewrite");
        for n in 0..3 {
            log.append(landing("alice", n)).unwrap();
        }
        // Forge a log with its own, internally valid chain and swap it in.
        let forged = AuditLog::at(dir.join("forged.jsonl"));
        for n in 0..3 {
            forged.append(landing("mallory", n)).unwrap();
        }
        assert_eq!(
            forged.verify().unwrap().records,
            3,
            "the forgery is a valid chain"
        );
        fs::copy(forged.path(), log.path()).unwrap();

        let (line, reason) = tampered_reason(log.verify());
        assert_eq!(line, 3, "the anchored record #2");
        assert!(reason.contains(ANCHOR_REF), "{reason}");
        // Never extended, never listed.
        assert!(log.append(landing("alice", 9)).is_err());
        assert!(log.query(&Query::default()).is_err());
    }

    #[test]
    fn truncation_below_the_anchor_is_caught() {
        let (_dir, log) = git_log("truncate");
        for n in 0..3 {
            log.append(landing("a", n)).unwrap();
        }
        // Dropping whole records from the end keeps a valid chain...
        let keep = lines(&log)[..1].to_vec();
        write_lines(&log, &keep);
        assert_eq!(
            AuditLog::at(log.path().to_path_buf())
                .verify()
                .unwrap()
                .records,
            1
        );
        // ...but not the anchor.
        let (_, reason) = tampered_reason(log.verify());
        assert!(reason.contains("truncated"), "{reason}");
        // Deleting the file entirely is caught too.
        fs::remove_file(log.path()).unwrap();
        let (_, reason) = tampered_reason(log.verify());
        assert!(reason.contains("0 record(s)"), "{reason}");
    }

    #[test]
    fn a_log_without_an_anchor_verifies_and_the_next_append_anchors_it() {
        let (_dir, log) = git_log("legacy");
        // Written before anchoring existed: same file, no ref.
        let old = AuditLog::at(log.path().to_path_buf());
        old.append(landing("a", 0)).unwrap();
        let report = log.verify().unwrap();
        assert_eq!(report.records, 1);
        assert_eq!(report.anchor, None);
        log.append(landing("a", 1)).unwrap();
        assert_eq!(log.verify().unwrap().anchor.map(|a| a.seq), Some(1));
    }

    #[test]
    fn a_plain_directory_is_not_anchored() {
        let (_dir, log) = temp_log("plain");
        log.append(landing("a", 0)).unwrap();
        assert_eq!(log.verify().unwrap().anchor, None);
    }

    #[test]
    fn a_malformed_anchor_is_an_error() {
        let (dir, log) = git_log("malformed");
        log.append(landing("a", 0)).unwrap();
        let git_dir = dir.join(".git");
        let oid = git(&git_dir, &["hash-object", "-w", "--stdin"], Some("junk\n")).unwrap();
        git(&git_dir, &["update-ref", ANCHOR_REF, &oid], None).unwrap();
        assert!(matches!(log.verify(), Err(AuditError::Anchor(_))));
    }

    #[test]
    fn anchor_blobs_parse() {
        let h = "a".repeat(64);
        assert_eq!(
            parse_anchor(&format!("{ANCHOR_MAGIC}\nseq 4\nhead {h}\n")),
            Some(Anchor {
                seq: 4,
                hash: h.clone()
            })
        );
        for bad in [
            String::new(),
            format!("other\nseq 4\nhead {h}\n"),
            format!("{ANCHOR_MAGIC}\nseq x\nhead {h}\n"),
            format!("{ANCHOR_MAGIC}\nseq 4\nhead zz\n"),
        ] {
            assert_eq!(parse_anchor(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn entries_of_what_did_not_happen_are_taken_out_again() {
        let (_dir, log) = temp_log("append-if");
        log.append(landing("a", 1)).unwrap();
        let before = fs::read(log.path()).unwrap();
        let two = || vec![landing("b", 2), landing("c", 3)];
        let mut ran = false;
        log.append_if(two(), || {
            // Written first: from here on nothing can fail but the act.
            ran = log.read_all().unwrap().len() == 3;
            false
        })
        .unwrap();
        assert!(ran);
        assert_eq!(fs::read(log.path()).unwrap(), before);

        log.append_if(two(), || true).unwrap();
        let all = log.read_all().unwrap();
        let agents: Vec<&str> = all.iter().map(|r| r.entry.agent.as_str()).collect();
        assert_eq!(agents, ["a", "b", "c"]);

        // On a broken log, or with a bad entry, the act never runs.
        let never = || -> bool { panic!("it ran") };
        let mut bad = landing("d", 4);
        bad.target.clear();
        assert!(log.append_if(vec![bad], never).is_err());
        let text = fs::read_to_string(log.path()).unwrap();
        fs::write(log.path(), text.replace("\"a\"", "\"x\"")).unwrap();
        assert!(log.append_if(two(), never).is_err());
    }
}
