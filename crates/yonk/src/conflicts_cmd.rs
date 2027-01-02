//! Conflict packets (bead yonk-dff.3.2): after a conflicted merge the
//! driver writes `<git-dir>/yonk/conflicts/<path>.json`, and
//! `yonk conflicts [--json]` lists the open ones and `yonk conflicts <path>`
//! shows one in full (bead yonk-dff.26). Packets in yonk-core's format
//! (`yonk_core::packet`) are read too, so the listing works whichever
//! writer made them.
//!
//! A packet holds, for one conflicted file: the entities left in conflict
//! (kind, name and how each side changed them, from the merge's trace),
//! every conflict block (its line in the merged file and the ours, base and
//! theirs text), and both sides' `Yonk-Intent:` or subjects (`intent`), so an agent
//! can fix one function at a time instead of reading a file of markers.
//!
//! Since packet version 2 (bead yonk-vqca) the driver builds the packet from
//! `yonk_core::packet` too, so each file also carries yonk-core's
//! per-entity `conflicts` (each entity's base, ours and theirs text, the
//! entities in the file that call it, and the semantic-check findings about
//! it), the file-level `findings`, the entity parser's `language` and what
//! the size budget `trimmed`. The driver trims a packet to
//! [`core_packet::DEFAULT_MAX_BYTES`]; `yonk conflicts --max-bytes` trims
//! what it prints further. Version 1 packets (and yonk-core's own format)
//! are still read; they just have no callers or findings.
//!
//! The file is yonk-core's packet itself (bead yonk-flpf): the driver
//! serializes `yonk_core::packet::Packet` with yonk-core's own serde and
//! adds this format's `entities` and `hunks`, and `yonk conflicts` reads the
//! core part back the same way. Where a packet lives, when its file counts
//! as resolved and how it is removed are yonk-core's helpers too, so
//! `yonk conflicts` and `yonk resolve` always agree.
//!
//! A packet is removed once its file is resolved: when the driver merges
//! the path cleanly, and when `yonk conflicts` finds the file without
//! conflict markers (resolved by hand, by an agent, or by `git checkout`).
//!
//! Next to each conflict, `yonk conflicts` lists the linked files (bead
//! yonk-0hko): other files of the same merge whose new code uses an entity
//! that conflicts here, read from the driver's cross-file record
//! (`.git/yonk/merge-run`, bead yonk-slg.60) when it belongs to the merge in
//! progress. A linked file may have merged cleanly, so resolving this
//! conflict can break it; review both together. Rival tests (bead
//! yonk-s7emb) are listed the same way: a test from each side, in one test
//! file, that both use an entity that conflicts here, so they may expect
//! opposite behaviour of it.
//!
//! Writing a packet must never change a merge: the driver calls
//! [`after_merge`] only after the result is written, every failure is a
//! note on stderr, and nothing here touches the merged text or exit code.
//! Clean merges spawn no git; they only check whether a stale packet exists.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::checks::crossfile_conflicts::{Link, RivalTests, RunLog};
use yonk_core::line::{DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE};
use yonk_core::packet as core_packet;
use yonk_core::parse::shown_name;
use yonk_core::provenance::{self, Decision, Trace};

use crate::json_out;

/// Packet file format version (the `version` field of each packet). 2 added
/// yonk-core's `conflicts`, `findings`, `language` and `trimmed`.
const PACKET_VERSION: u32 = 2;
/// The first format: `entities` and `hunks` only. Still read.
const LEGACY_VERSION: u32 = 1;
// yonk-core's own packets are told apart by `version == 1` plus a
// `conflicts` key ([`Packet::read`]); a core version bump must revisit that.
const _: () = assert!(core_packet::VERSION == LEGACY_VERSION);
#[derive(Args, Debug)]
pub struct ConflictsArgs {
    /// Show these files' packets in full, or those of files under these directories (default: list every open packet).
    pub paths: Vec<String>,
    /// Print one `yonk/conflicts` JSON document (see `schemas/conflicts.schema.json`).
    #[arg(long)]
    pub json: bool,
    /// Trim each packet to about this many bytes of JSON: callers go first, then findings; the conflicting texts are never cut.
    #[arg(long, value_name = "BYTES")]
    pub max_bytes: Option<usize>,
    /// Set by the global `--dry-run`: list as usual but keep the packets of
    /// resolved files on disk.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

/// One conflicted file, as written to `<git-dir>/yonk/conflicts/<path>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub version: u32,
    /// The file's path in the repository (git's `%P`).
    pub path: String,
    /// Length of the conflict markers in the merged file.
    pub marker_size: usize,
    /// Both sides' `Yonk-Intent:` trailers, else commit subjects: why each
    /// side changed the file.
    pub intent: Intent,
    /// Entities left in conflict; empty when the file was merged line by line.
    pub entities: Vec<PacketEntity>,
    /// Every conflict block in the merged file, in order.
    pub hunks: Vec<Hunk>,
    /// Entity parser used (`"python"`), or `None` for a line-level file.
    pub language: Option<String>,
    /// yonk-core's entries: per conflicted entity (or loose block) its
    /// base, ours and theirs text, callers and findings.
    pub conflicts: Vec<core_packet::EntityConflict>,
    /// Findings not tied to any conflicted entity.
    pub findings: Vec<core_packet::PacketFinding>,
    /// Callers and findings dropped to fit the size budget.
    pub trimmed: core_packet::Trimmed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Intent {
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketEntity {
    pub kind: String,
    pub name: String,
    /// How ours changed it relative to base (`modified`, `deleted`, ...).
    pub ours: String,
    /// How theirs changed it relative to base.
    pub theirs: String,
}

/// One conflict block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// 1-based line of the opening marker in the merged file.
    pub line: usize,
    pub ours: String,
    /// The base section, when the conflict style writes one (diff3, zdiff3).
    pub base: Option<String>,
    pub theirs: String,
}

impl Packet {
    /// The packet as JSON (the file format, and each entry of `--json`):
    /// yonk-core's packet ([`Packet::core`], serialized by yonk-core
    /// itself) with this format's `version`, `entities` and `hunks` added.
    /// So every packet file is a valid `yonk_core::packet::Packet` (serde
    /// skips the added keys), and a field yonk-core adds reaches the file
    /// without a change here.
    fn to_json(&self) -> Value {
        let mut v = serde_json::to_value(self.core()).unwrap_or_else(|_| json!({}));
        if let Some(obj) = v.as_object_mut() {
            // Replaces core's version in place, so `version` stays first.
            obj.insert("version".into(), json!(self.version));
            obj.insert(
                "entities".into(),
                self.entities
                    .iter()
                    .map(|e| json!({ "kind": e.kind, "name": e.name, "ours": e.ours, "theirs": e.theirs }))
                    .collect(),
            );
            obj.insert(
                "hunks".into(),
                self.hunks
                    .iter()
                    .map(|h| json!({ "line": h.line, "ours": h.ours, "base": h.base, "theirs": h.theirs }))
                    .collect(),
            );
        }
        v
    }

    /// The packet file's text: pretty JSON and a newline.
    fn to_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(&self.to_json()).unwrap_or_default();
        s.push('\n');
        s
    }

    /// The yonk-core part of the packet, as a core packet.
    fn core(&self) -> core_packet::Packet {
        core_packet::Packet {
            version: core_packet::VERSION,
            path: self.path.clone(),
            language: self.language.clone(),
            marker_size: self.marker_size,
            intent: core_packet::Intent {
                ours: self.intent.ours.clone(),
                theirs: self.intent.theirs.clone(),
            },
            conflicts: self.conflicts.clone(),
            findings: self.findings.clone(),
            trimmed: self.trimmed,
        }
    }

    /// Drop callers (last ones first), then findings, until the packet's
    /// JSON fits about `max_bytes` (`core_packet::trim`). The entities,
    /// blocks and conflicting texts are never cut, so a packet whose texts
    /// alone exceed the budget stays over it.
    fn trim(&mut self, max_bytes: usize) {
        let full = self.to_text().len();
        if full <= max_bytes {
            return;
        }
        let mut core = self.core();
        // What this format adds to the core JSON (entities and hunks) does
        // not shrink, so give core the budget that is left for its part.
        let extra = full.saturating_sub(core_packet::to_json(&core).len());
        core_packet::trim(&mut core, max_bytes.saturating_sub(extra));
        self.conflicts = core.conflicts;
        self.findings = core.findings;
        self.trimmed = core.trimmed;
    }

    /// Read a packet file in any format: the one [`after_merge`] writes
    /// (version 2), the first one (version 1: `entities` and `hunks` only),
    /// or yonk-core's per-entity packet (`yonk_core::packet`, which carries
    /// `conflicts` instead of `entities` and `hunks`). `None` for any other
    /// shape or version.
    fn read(v: &Value) -> Option<Packet> {
        let version = v.get("version")?.as_u64()?;
        if version == u64::from(LEGACY_VERSION) && v.get("conflicts").is_some() {
            Self::from_core(v)
        } else {
            Self::from_json(v)
        }
    }

    /// A yonk-core packet in this module's shape. Its entries without an
    /// entity (loose lines) are not entities; its hunks are left empty and
    /// read from the work tree file by [`open_packets`], since the core
    /// packet keeps whole entity texts rather than conflict blocks.
    fn from_core(v: &Value) -> Option<Packet> {
        let core: core_packet::Packet = serde_json::from_value(v.clone()).ok()?;
        if core.version != LEGACY_VERSION || core.marker_size == 0 {
            return None;
        }
        let entities = core
            .conflicts
            .iter()
            .filter_map(|c| {
                Some(PacketEntity {
                    kind: c.kind.clone(),
                    name: c.entity.clone()?,
                    ours: change(c.base.as_deref(), c.ours.as_deref()).to_owned(),
                    theirs: change(c.base.as_deref(), c.theirs.as_deref()).to_owned(),
                })
            })
            .collect();
        Some(Packet {
            version: PACKET_VERSION,
            path: core.path,
            marker_size: core.marker_size,
            intent: Intent {
                ours: core.intent.ours,
                theirs: core.intent.theirs,
            },
            entities,
            hunks: Vec::new(),
            language: core.language,
            conflicts: core.conflicts,
            findings: core.findings,
            trimmed: core.trimmed,
        })
    }

    /// Read a packet file's JSON (version 2, or 1 without yonk-core's
    /// parts); `None` for any other shape or version. Version 2's core
    /// part (path, intent, language, conflicts, findings, trimmed) is read
    /// by yonk-core's own deserializer, the same one `yonk resolve` uses.
    fn from_json(v: &Value) -> Option<Packet> {
        let s = |v: &Value, k: &str| v.get(k)?.as_str().map(str::to_owned);
        let opt = |v: &Value, k: &str| match v.get(k)? {
            Value::Null => Some(None),
            Value::String(s) => Some(Some(s.clone())),
            _ => None,
        };
        let n = |v: &Value, k: &str| usize::try_from(v.get(k)?.as_u64()?).ok();
        let version = v.get("version")?.as_u64()?;
        let legacy = version == u64::from(LEGACY_VERSION);
        if !legacy && version != u64::from(PACKET_VERSION) {
            return None;
        }
        let entities = v
            .get("entities")?
            .as_array()?
            .iter()
            .map(|e| {
                Some(PacketEntity {
                    kind: s(e, "kind")?,
                    name: s(e, "name")?,
                    ours: s(e, "ours")?,
                    theirs: s(e, "theirs")?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let hunks = v
            .get("hunks")?
            .as_array()?
            .iter()
            .map(|h| {
                Some(Hunk {
                    line: n(h, "line")?,
                    ours: s(h, "ours")?,
                    base: opt(h, "base")?,
                    theirs: s(h, "theirs")?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        if !legacy {
            // `conflicts` is what makes it version 2: required, unlike in
            // a bare core packet.
            v.get("conflicts")?;
            let core: core_packet::Packet = serde_json::from_value(v.clone()).ok()?;
            if core.marker_size == 0 {
                return None;
            }
            return Some(Packet {
                version: PACKET_VERSION,
                path: core.path,
                marker_size: core.marker_size,
                intent: Intent {
                    ours: core.intent.ours,
                    theirs: core.intent.theirs,
                },
                entities,
                hunks,
                language: core.language,
                conflicts: core.conflicts,
                findings: core.findings,
                trimmed: core.trimmed,
            });
        }
        let intent = v.get("intent")?;
        Some(Packet {
            version: PACKET_VERSION,
            path: s(v, "path")?,
            marker_size: n(v, "marker_size").filter(|&m| m > 0)?,
            intent: Intent {
                ours: opt(intent, "ours")?,
                theirs: opt(intent, "theirs")?,
            },
            entities,
            hunks,
            language: None,
            conflicts: Vec::new(),
            findings: Vec::new(),
            trimmed: core_packet::Trimmed::default(),
        })
    }
}

/// How one side changed an entity relative to base, from its texts.
fn change(base: Option<&str>, side: Option<&str>) -> &'static str {
    match (base, side) {
        (None, None) => "absent",
        (None, Some(_)) => "added",
        (Some(_), None) => "deleted",
        (Some(b), Some(s)) if b == s => "unchanged",
        (Some(_), Some(_)) => "modified",
    }
}

// ---------------------------------------------------------------------------
// The merge driver side.

/// What `yonk merge` hands [`after_merge`]: the three versions, the result
/// it wrote, and the yonk-core packet it already built from them to
/// annotate the markers (`None`: build it here), so each version is parsed
/// once.
pub struct MergeResult<'a> {
    pub base: &'a str,
    pub ours: &'a str,
    pub theirs: &'a str,
    pub merged: &'a str,
    pub core: Option<core_packet::Packet>,
}

/// Called by `yonk merge` after it wrote the result of merging repo path
/// `path`: on a conflict, write the file's packet; on a clean merge, remove
/// a packet left from an earlier conflict. Never fails: problems are noted
/// on stderr and the merge result stands as written.
pub fn after_merge(
    path: &Path,
    result: MergeResult<'_>,
    conflicted: bool,
    trace: &Trace,
    marker_size: usize,
) {
    let Some(rel) = repo_rel(path) else {
        return;
    };
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let git_dir_env = std::env::var_os("GIT_DIR").map(PathBuf::from);
    let Some(git_dir) = provenance::find_git_dir(&cwd, git_dir_env.as_deref()) else {
        return;
    };
    let Some(file) = core_packet::packet_file(&git_dir, &rel) else {
        return;
    };
    if !conflicted {
        if file.exists() {
            if let Err(e) = core_packet::remove_packet(&git_dir, &file) {
                eprintln!("yonk merge: could not remove {}: {e}", file.display());
            }
        }
        return;
    }
    let core = result.core.unwrap_or_else(|| {
        let input = core_packet::PacketInput {
            path: &rel,
            base: result.base,
            ours: result.ours,
            theirs: result.theirs,
            merged: result.merged,
            marker_size,
        };
        core_packet::build(&input, core_packet::Intent::default())
    });
    let mut packet = build(
        &rel,
        result.merged,
        trace,
        marker_size,
        intent(&git_dir, &rel),
        core,
    );
    packet.trim(core_packet::DEFAULT_MAX_BYTES);
    if let Err(e) = write_packet(&file, &packet) {
        eprintln!(
            "yonk merge: could not write conflict packet {}: {e}",
            file.display()
        );
    }
}

/// The packet for one conflicted merge result; `core` is yonk-core's packet
/// of the same merge (its callers and findings).
fn build(
    rel: &str,
    merged: &str,
    trace: &Trace,
    marker_size: usize,
    intent: Intent,
    core: core_packet::Packet,
) -> Packet {
    let marker_size = marker_len(marker_size);
    let entities = trace
        .entities
        .iter()
        .filter(|e| e.decision == Decision::Conflict)
        .map(|e| PacketEntity {
            kind: e.kind.clone(),
            name: e.name.clone(),
            ours: e.ours.clone(),
            theirs: e.theirs.clone(),
        })
        .collect();
    Packet {
        version: PACKET_VERSION,
        path: rel.to_owned(),
        marker_size,
        intent,
        entities,
        hunks: hunks(merged, marker_size),
        language: core.language,
        conflicts: core.conflicts,
        findings: core.findings,
        trimmed: core.trimmed,
    }
}

/// Write `packet` to `file` atomically (a temp file renamed over it).
fn write_packet(file: &Path, packet: &Packet) -> std::io::Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::other("packet path has no parent"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = file.with_extension(format!("json.tmp{}", std::process::id()));
    std::fs::write(&tmp, packet.to_text())?;
    std::fs::rename(&tmp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `path` as a repository-relative path with `/` separators, or `None` when
/// it could leave the packet directory (absolute, `..`, empty).
fn repo_rel(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(p) => parts.push(p.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// A command-line path (relative to the current directory, `prefix` from
/// the top) as a repo-relative path; `""` is the whole repository. `None`
/// when it leaves the work tree.
fn filter_path(prefix: &str, arg: &str) -> Option<String> {
    let joined = Path::new(prefix).join(arg);
    let mut parts: Vec<&str> = Vec::new();
    for c in joined.components() {
        match c {
            Component::Normal(p) => parts.push(p.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// Whether repo path `rel` has an open conflict packet under `git_dir`, so
/// `yonk conflicts <path>` has something to show (used by `yonk why`).
/// Open as [`open_packets`] judges it: the packet reads, and its file in
/// the work tree under `top` still has conflict markers (or cannot be read
/// as text). A stale packet, whose markers are gone or whose file was
/// deleted, does not count: `yonk conflicts` would only remove it (bead
/// yonk-onhw).
pub(crate) fn has_packet(git_dir: &Path, top: &Path, rel: &str) -> bool {
    let Some(file) = core_packet::packet_file(git_dir, rel) else {
        return false;
    };
    let Some(packet) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| Packet::read(&v))
    else {
        return false;
    };
    if repo_rel(Path::new(&packet.path)).as_deref() != Some(rel) {
        return false;
    }
    match std::fs::read_to_string(top.join(rel)) {
        Ok(t) => !core_packet::is_resolved(&t, packet.marker_size),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

// ---------------------------------------------------------------------------
// Conflict markers.

/// Marker length as the merge writes it: 0 is the default, and a larger
/// size than [`MAX_MARKER_SIZE`] is capped.
fn marker_len(size: usize) -> usize {
    match size {
        0 => DEFAULT_MARKER_SIZE,
        n => n.min(MAX_MARKER_SIZE),
    }
}

/// Which marker a line is: `<`, `|`, `=` or `>` repeated exactly `size`
/// times, followed by the end of the line or (except `=`) a space.
fn marker(line: &str, size: usize) -> Option<u8> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let first = *line.as_bytes().first()?;
    if !matches!(first, b'<' | b'|' | b'=' | b'>') {
        return None;
    }
    let bytes = line.as_bytes();
    if bytes.len() < size || bytes[..size].iter().any(|&b| b != first) {
        return None;
    }
    match bytes.get(size) {
        None => Some(first),
        Some(b' ') if first != b'=' => Some(first),
        _ => None,
    }
}

/// The conflict blocks of a merged text written with marker size `size`
/// (capped as the merge caps it).
fn hunks(merged: &str, size: usize) -> Vec<Hunk> {
    let size = marker_len(size);
    #[derive(PartialEq)]
    enum In {
        Out,
        Ours,
        Base,
        Theirs,
    }
    let mut out = Vec::new();
    let mut state = In::Out;
    let (mut start, mut ours, mut base, mut theirs) = (0, String::new(), None, String::new());
    for (i, line) in merged.split_inclusive('\n').enumerate() {
        let text = line.strip_suffix('\n').unwrap_or(line);
        match (&state, marker(text, size)) {
            (In::Out, Some(b'<')) => {
                state = In::Ours;
                start = i + 1;
                ours.clear();
                theirs.clear();
                base = None;
            }
            (In::Ours, Some(b'|')) => {
                state = In::Base;
                base = Some(String::new());
            }
            (In::Ours | In::Base, Some(b'=')) => state = In::Theirs,
            (In::Theirs, Some(b'>')) => {
                state = In::Out;
                out.push(Hunk {
                    line: start,
                    ours: std::mem::take(&mut ours),
                    base: base.take(),
                    theirs: std::mem::take(&mut theirs),
                });
            }
            (In::Ours, _) => ours.push_str(line),
            (In::Base, _) => base.get_or_insert_with(String::new).push_str(line),
            (In::Theirs, _) => theirs.push_str(line),
            (In::Out, _) => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Intent: both sides' `Yonk-Intent:` trailers (bead yonk-5ns.6), else
// their commit subjects.

/// `git <args>` in the current directory: trimmed stdout on success.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
        .filter(|s| !s.is_empty())
}

/// What the last commit on each side that touched `path` (else the side's
/// tip) meant: its `Yonk-Intent:` trailer (`yonk save`), else its subject. Theirs is the other `GITHEAD_<sha>` git passes to merge
/// drivers, else the commit being merged, cherry-picked, reverted or rebased.
fn intent(git_dir: &Path, path: &str) -> Intent {
    let subject = |rev: &str| {
        git(&["log", "-1", "--format=%B", rev, "--", path])
            .or_else(|| git(&["log", "-1", "--format=%B", rev]))
            .and_then(|msg| yonk_core::trailers::intent_of(&msg))
    };
    let head = git(&["rev-parse", "HEAD"]).unwrap_or_default();
    let theirs = theirs_from_env(std::env::vars(), &head).or_else(|| {
        [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
        ]
        .into_iter()
        .find(|h| git_dir.join(h).is_file())
        .map(str::to_owned)
    });
    Intent {
        ours: subject("HEAD"),
        theirs: theirs.as_deref().and_then(subject),
    }
}

/// The `GITHEAD_<sha>` variable whose sha is not `head`, as a revision.
fn theirs_from_env(vars: impl Iterator<Item = (String, String)>, head: &str) -> Option<String> {
    let mut shas: Vec<String> = vars
        .filter_map(|(k, _)| k.strip_prefix("GITHEAD_").map(str::to_owned))
        .filter(|sha| !sha.is_empty() && sha.bytes().all(|b| b.is_ascii_hexdigit()) && sha != head)
        .collect();
    shas.sort();
    shas.into_iter().next()
}

// ---------------------------------------------------------------------------
// `yonk conflicts`.

pub fn run(args: ConflictsArgs) -> Result<ExitCode> {
    let Some(out) = git(&["rev-parse", "--git-dir", "--show-toplevel", "--show-prefix"]) else {
        bail!("not inside a git work tree");
    };
    let mut lines = out.lines();
    let (Some(git_dir), Some(top)) = (lines.next(), lines.next()) else {
        bail!("not inside a git work tree");
    };
    let prefix = lines.next().unwrap_or("");
    let (git_dir, top) = (PathBuf::from(git_dir), PathBuf::from(top));
    let mut wanted = Vec::new();
    for p in &args.paths {
        match filter_path(prefix, p) {
            Some(w) => wanted.push(w),
            None => bail!("{p} is outside the repository"),
        }
    }
    let (mut open, removed) = open_packets(&git_dir, &top, &wanted, args.dry_run)?;
    let run_log = current_run_log(&git_dir);
    let linked = |p: &Packet| -> Vec<&Link> {
        run_log
            .as_ref()
            .map(|l| l.links_to(&p.path))
            .unwrap_or_default()
    };
    let rivals = |p: &Packet| -> Vec<(&str, &RivalTests)> {
        run_log
            .as_ref()
            .map(|l| l.rivals_to(&p.path))
            .unwrap_or_default()
    };
    if let Some(max) = args.max_bytes {
        for (_, p) in &mut open {
            p.trim(max);
        }
    }
    if removed > 0 && !args.json {
        let verb = if args.dry_run {
            "would remove"
        } else {
            "removed"
        };
        eprintln!("yonk conflicts: {verb} {removed} packet(s) of resolved files");
    }
    if args.json {
        let packets: Vec<Value> = open
            .iter()
            .map(|(file, p)| {
                let mut v = p.to_json();
                add_display(&mut v, &p.path);
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("packet_file".into(), json!(repo_relative(file, &top)));
                    let ids: serde_json::Map<String, Value> =
                        crate::resolve::short_ids(&p.conflicts)
                            .into_iter()
                            .map(|(id, name)| (id, json!(name)))
                            .collect();
                    obj.insert("ids".into(), Value::Object(ids));
                    obj.insert("linked".into(), links_json(&linked(p)));
                    obj.insert("rival_tests".into(), rivals_json(&rivals(p)));
                }
                v
            })
            .collect();
        json_out::print(&json_out::stamp(
            "conflicts",
            json!({ "packets": packets, "removed": removed }),
        ));
    } else if open.is_empty() {
        println!("no open conflicts");
    } else if !args.paths.is_empty() {
        let mut out = String::new();
        for (i, (file, p)) in open.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            show(&mut out, p, &display(file), &linked(p), &rivals(p));
        }
        print!("{out}");
    } else {
        for (file, p) in &open {
            println!(
                "{}  ({} block(s), {})",
                p.path,
                p.hunks.len(),
                display(file)
            );
            for e in &p.entities {
                println!(
                    "  {} {}  ours: {}, theirs: {}",
                    e.kind,
                    shown_name(&p.path, &e.name),
                    e.ours,
                    e.theirs
                );
            }
            for l in linked(p) {
                println!("  {}", link_line(l));
            }
            for (path, r) in rivals(p) {
                println!("  {}", rival_line(path, r));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The cross-file record of the merge in progress (`<git-dir>/yonk/merge-run`,
/// written by `yonk merge`), or `None` when there is none or it belongs to
/// another merge: its key must name the current `HEAD` and a commit that
/// `MERGE_HEAD` names (only `git merge` sets the `GITHEAD_` variables the
/// record is keyed on). For an annotated tag `MERGE_HEAD` holds the tag's own
/// id, and `GITHEAD_` the commit's. Any read error is `None`: links are a
/// hint, never a failure.
fn current_run_log(git_dir: &Path) -> Option<RunLog> {
    let text = std::fs::read_to_string(git_dir.join("yonk").join("merge-run")).ok()?;
    let log = RunLog::parse(&text)?;
    let merge_head = std::fs::read_to_string(git_dir.join("MERGE_HEAD")).ok()?;
    let merged: Vec<String> = merge_head
        .split_whitespace()
        .map(|id| format!("{id}^{{commit}}"))
        .collect();
    let mut args = vec!["rev-parse", "HEAD"];
    args.extend(merged.iter().map(String::as_str));
    let commits = git(&args)?;
    let mut commits = commits.lines().map(str::to_owned);
    let head = commits.next()?;
    let merging: Vec<String> = commits.collect();
    log_is_for(&log.key, &head, &merging).then_some(log)
}

/// Whether a run log's key (`<HEAD> GITHEAD_<sha>=<name> ... [pid=<n>]`)
/// names `head` and one of the `merging` commits.
fn log_is_for(key: &str, head: &str, merging: &[String]) -> bool {
    let mut words = key.split(' ');
    words.next() == Some(head)
        && words.any(|w| {
            w.strip_prefix("GITHEAD_")
                .and_then(|w| w.split_once('='))
                .is_some_and(|(sha, _)| merging.iter().any(|m| m == sha))
        })
}

/// One linked file, as `yonk conflicts` prints it.
fn link_line(l: &Link) -> String {
    let how = if l.kept_conflict {
        "kept git's conflict"
    } else {
        "merged cleanly"
    };
    format!(
        "linked: {} ({how}) uses `{}`; review it with this file",
        l.path, l.entity
    )
}

/// Add `display` to every entry of a packet's JSON whose `name`, `entity` or
/// `symbol` is shown in another form than the key ([`shown_name`]), as `yonk
/// show --json` does. Only for printing: the packet file holds the keys alone.
fn add_display(v: &mut Value, path: &str) {
    for (list, key) in [
        ("entities", "name"),
        ("conflicts", "entity"),
        ("callers", "name"),
        ("findings", "symbol"),
    ] {
        for entry in v
            .get_mut(list)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let shown = match entry[key].as_str().map(|name| shown_name(path, name)) {
                Some(Cow::Owned(shown)) => Some(shown),
                _ => None,
            };
            if let Some(shown) = shown {
                entry["display"] = shown.into();
            }
            if list == "conflicts" {
                add_display(entry, path);
            }
        }
    }
}

/// The `linked` field of a packet in `yonk conflicts --json`.
fn links_json(links: &[&Link]) -> Value {
    Value::Array(
        links
            .iter()
            .map(|l| {
                json!({
                    "path": l.path,
                    "entity": l.entity,
                    "merged": if l.kept_conflict { "conflict" } else { "clean" },
                })
            })
            .collect(),
    )
}

/// One rival pair of the test file `path`, as `yonk conflicts` prints it.
fn rival_line(path: &str, pair: &RivalTests) -> String {
    format!("rival tests: {}", pair.message(path))
}

/// The `rival_tests` field of a packet in `yonk conflicts --json`.
fn rivals_json(rivals: &[(&str, &RivalTests)]) -> Value {
    Value::Array(
        rivals
            .iter()
            .map(|(path, r)| {
                json!({
                    "path": path,
                    "block": r.block,
                    "ours": r.ours,
                    "theirs": r.theirs,
                    "entity": r.entity,
                })
            })
            .collect(),
    )
}

/// One packet in full, for `yonk conflicts <path>`: the file, both sides'
/// intent, the conflicted entities, then each conflict block's sides.
fn show(
    out: &mut String,
    p: &Packet,
    packet_file: &str,
    linked: &[&Link],
    rivals: &[(&str, &RivalTests)],
) {
    use std::fmt::Write as _;
    let or_none = |s: &Option<String>| s.clone().unwrap_or_else(|| "(unknown)".into());
    let _ = writeln!(out, "{}  (packet {packet_file})", p.path);
    let _ = writeln!(out, "intent");
    let _ = writeln!(out, "  ours:   {}", or_none(&p.intent.ours));
    let _ = writeln!(out, "  theirs: {}", or_none(&p.intent.theirs));
    if p.entities.is_empty() {
        let _ = writeln!(out, "entities: none (merged line by line)");
    } else {
        let _ = writeln!(out, "entities");
        for e in &p.entities {
            let _ = writeln!(
                out,
                "  {} {}  ours: {}, theirs: {}",
                e.kind,
                shown_name(&p.path, &e.name),
                e.ours,
                e.theirs
            );
        }
    }
    if !linked.is_empty() {
        let _ = writeln!(
            out,
            "linked files (their new code uses an entity that conflicts here)"
        );
        for l in linked {
            let how = if l.kept_conflict {
                "kept git's conflict"
            } else {
                "merged cleanly"
            };
            let _ = writeln!(out, "  {} uses `{}` ({how})", l.path, l.entity);
        }
    }
    for (path, r) in rivals {
        let _ = writeln!(out, "  {}", rival_line(path, r));
    }
    let ids = crate::resolve::short_ids(&p.conflicts);
    if !ids.is_empty() {
        let _ = writeln!(
            out,
            "conflicts (yonk resolve {} c1=ours|theirs|union|@FILE|'<text>' ...)",
            p.path
        );
        for (id, name) in &ids {
            let kind = p
                .conflicts
                .iter()
                .find(|c| c.entity.as_deref() == Some(name))
                .map_or("", |c| c.kind.as_str());
            let _ = writeln!(out, "  {id} {kind} {}", shown_name(&p.path, name));
        }
    }
    let finding = |out: &mut String, f: &core_packet::PacketFinding| {
        let side = f
            .side
            .as_deref()
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        let symbol = shown_name(&p.path, &f.symbol);
        let _ = writeln!(out, "    {} {symbol}{side}: {}", f.kind, f.message);
    };
    for c in p.conflicts.iter().filter(|c| c.entity.is_some()) {
        if c.callers.is_empty() && c.findings.is_empty() {
            continue;
        }
        let _ = writeln!(
            out,
            "{} {}",
            c.kind,
            shown_name(&p.path, c.entity.as_deref().unwrap_or(""))
        );
        if !c.callers.is_empty() {
            let names: Vec<_> = c
                .callers
                .iter()
                .map(|k| shown_name(&p.path, &k.name))
                .collect();
            let _ = writeln!(out, "  called by: {}", names.join(", "));
        }
        if !c.findings.is_empty() {
            let _ = writeln!(out, "  findings");
            for f in &c.findings {
                finding(out, f);
            }
        }
    }
    if !p.findings.is_empty() {
        let _ = writeln!(out, "file findings");
        for f in &p.findings {
            finding(out, f);
        }
    }
    if p.trimmed.callers > 0 || p.trimmed.findings > 0 {
        let _ = writeln!(
            out,
            "trimmed to fit: {} caller(s), {} finding(s) left out",
            p.trimmed.callers, p.trimmed.findings
        );
    }
    for (i, h) in p.hunks.iter().enumerate() {
        let _ = writeln!(out, "block {} at line {}", i + 1, h.line);
        let mut side = |name: &str, text: &str| {
            let _ = writeln!(out, "  {name}:");
            for l in text.lines() {
                let _ = writeln!(out, "    {l}");
            }
        };
        side("ours", &h.ours);
        if let Some(b) = &h.base {
            side("base", b);
        }
        side("theirs", &h.theirs);
    }
}

/// The open packets (sorted by path) matching `wanted` (repo-relative paths
/// or directories; empty matches all), and how many packets of resolved
/// files were removed (or, with `dry_run`, would be).
fn open_packets(
    git_dir: &Path,
    top: &Path,
    wanted: &[String],
    dry_run: bool,
) -> Result<(Vec<(PathBuf, Packet)>, usize)> {
    // Read, resolved and removed with yonk-core's helpers, the ones
    // `yonk resolve` uses, so both agree on where a packet lives and when
    // its file is resolved.
    let files = core_packet::packet_files(git_dir);
    let mut open = Vec::new();
    let mut removed = 0;
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let packet = match serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| Packet::read(&v))
        {
            Some(p) if repo_rel(Path::new(&p.path)).as_deref() == Some(p.path.as_str()) => p,
            _ => {
                eprintln!(
                    "yonk conflicts: skipping unreadable packet {}",
                    display(&file)
                );
                continue;
            }
        };
        let matches = wanted.is_empty()
            || wanted.iter().any(|w| {
                w.is_empty()
                    || packet.path == *w
                    || packet
                        .path
                        .strip_prefix(w.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            });
        if !matches {
            continue;
        }
        let mut packet = packet;
        let resolved = match std::fs::read_to_string(top.join(&packet.path)) {
            Ok(t) => {
                let resolved = core_packet::is_resolved(&t, packet.marker_size);
                if !resolved && packet.hunks.is_empty() {
                    packet.hunks = hunks(&t, packet.marker_size);
                }
                resolved
            }
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        if resolved {
            if !dry_run {
                core_packet::remove_packet(git_dir, &file)
                    .with_context(|| format!("removing {}", display(&file)))?;
            }
            removed += 1;
        } else {
            open.push((file, packet));
        }
    }
    open.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    Ok((open, removed))
}

/// `path` relative to the repository root `top` when it is under it, so
/// `--json` output is the same from any directory; else the path as is
/// (a linked worktree's git dir lies outside its work tree). A relative
/// `path` is taken relative to the current directory.
fn repo_relative(path: &Path, top: &Path) -> String {
    let abs = match std::env::current_dir() {
        Ok(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_path_buf(),
    };
    let rel = abs
        .strip_prefix(top)
        .map(Path::to_path_buf)
        .ok()
        .or_else(|| {
            // `--show-toplevel` resolves symlinks; the current directory may not.
            let top = std::fs::canonicalize(top).ok()?;
            let abs = std::fs::canonicalize(&abs).ok()?;
            abs.strip_prefix(top).map(Path::to_path_buf).ok()
        });
    rel.as_deref()
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// `path` relative to the current directory when it is under it.
fn display(path: &Path) -> String {
    let rel = std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf));
    rel.as_deref()
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::provenance::EntityProvenance;

    #[test]
    fn repo_relative_strips_the_root_or_keeps_the_path() {
        let top = Path::new("/no/such/repo");
        let cases = [
            (
                "/no/such/repo/.git/yonk/conflicts/a.py.json",
                ".git/yonk/conflicts/a.py.json",
            ),
            // A linked worktree's git dir is outside the work tree: kept whole.
            (
                "/no/such/main/.git/worktrees/w/yonk/conflicts/a.py.json",
                "/no/such/main/.git/worktrees/w/yonk/conflicts/a.py.json",
            ),
        ];
        for (path, want) in cases {
            assert_eq!(repo_relative(Path::new(path), top), want, "{path}");
        }
    }

    #[test]
    fn a_run_log_counts_only_for_the_merge_in_progress() {
        let key = "aaa GITHEAD_bbb=theirs GITHEAD_aaa=HEAD pid=42";
        let m = |shas: &[&str]| shas.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(log_is_for(key, "aaa", &m(&["bbb"])));
        // Another HEAD, another merged commit, or no merge at all: stale.
        assert!(!log_is_for(key, "ccc", &m(&["bbb"])));
        assert!(!log_is_for(key, "aaa", &m(&["ccc"])));
        assert!(!log_is_for(key, "aaa", &[]));
        // A prefix of a sha is not that sha.
        assert!(!log_is_for(key, "aaa", &m(&["bb"])));
        assert!(!log_is_for("", "", &m(&[""])));
    }

    #[test]
    fn linked_files_are_listed_shown_and_in_json() {
        let clean = Link {
            path: "b_test.go".into(),
            conflict: "a.go".into(),
            entity: "Parse".into(),
            kept_conflict: false,
        };
        let kept = Link {
            path: "c_test.go".into(),
            kept_conflict: true,
            ..clean.clone()
        };
        assert_eq!(
            link_line(&clean),
            "linked: b_test.go (merged cleanly) uses `Parse`; review it with this file"
        );
        assert!(link_line(&kept).contains("(kept git's conflict)"));
        assert_eq!(
            links_json(&[&clean, &kept]),
            json!([
                { "path": "b_test.go", "entity": "Parse", "merged": "clean" },
                { "path": "c_test.go", "entity": "Parse", "merged": "conflict" },
            ])
        );
        assert_eq!(links_json(&[]), json!([]));
        let p = build(
            "a.go",
            "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
            &Trace::default(),
            7,
            Intent::default(),
            core_of("x\n"),
        );
        let mut out = String::new();
        show(&mut out, &p, "pkt", &[&clean], &[]);
        assert!(
            out.contains("linked files (their new code uses an entity that conflicts here)\n  b_test.go uses `Parse` (merged cleanly)\n"),
            "{out}"
        );
        let mut none = String::new();
        show(&mut none, &p, "pkt", &[], &[]);
        assert!(!none.contains("linked"), "{none}");
    }

    #[test]
    fn rival_tests_are_listed_shown_and_in_json() {
        let pair = RivalTests {
            block: "clear".into(),
            ours: "keeps\t\"é\"".into(),
            theirs: "drops \\d".into(),
            conflict: "lib/a.js".into(),
            entity: "res.clear".into(),
        };
        let rivals = [("test/a.js", &pair)];
        let line = rival_line("test/a.js", &pair);
        assert_eq!(line, format!("rival tests: {}", pair.message("test/a.js")));
        assert_eq!(
            rivals_json(&rivals),
            json!([{
                "path": "test/a.js",
                "block": "clear",
                "ours": "keeps\t\"é\"",
                "theirs": "drops \\d",
                "entity": "res.clear",
            }])
        );
        assert_eq!(rivals_json(&[]), json!([]));
        let p = build(
            "lib/a.js",
            "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
            &Trace::default(),
            7,
            Intent::default(),
            core_of("x\n"),
        );
        let mut out = String::new();
        show(&mut out, &p, "pkt", &[], &rivals);
        assert!(out.contains(&format!("\n  {line}\n")), "{out}");
        let mut none = String::new();
        show(&mut none, &p, "pkt", &[], &[]);
        assert!(!none.contains("rival"), "{none}");
    }

    #[test]
    fn core_entries_get_each_sides_change() {
        for (base, side, want) in [
            (None, None, "absent"),
            (None, Some("x"), "added"),
            (Some("x"), None, "deleted"),
            (Some("x"), Some("x"), "unchanged"),
            (Some("x"), Some("y"), "modified"),
        ] {
            assert_eq!(change(base, side), want, "{base:?} {side:?}");
        }
        // A core packet of another version, or with no marker size, is refused.
        let core = |version: u32, marker_size: usize| {
            json!({
                "version": version, "path": "a.py", "language": null,
                "marker_size": marker_size,
                "intent": { "ours": null, "theirs": null }, "conflicts": [],
            })
        };
        assert!(Packet::read(&core(1, 7)).is_some());
        assert_eq!(Packet::read(&core(2, 7)), None);
        assert_eq!(Packet::read(&core(1, 0)), None);
    }

    #[test]
    fn theirs_is_the_other_githead() {
        let vars = |v: &[&str]| {
            v.iter()
                .map(|k| (k.to_string(), "x".to_string()))
                .collect::<Vec<_>>()
                .into_iter()
        };
        assert_eq!(
            theirs_from_env(vars(&["GITHEAD_aaa", "GITHEAD_bbb", "PATH"]), "aaa").as_deref(),
            Some("bbb")
        );
        assert_eq!(theirs_from_env(vars(&["GITHEAD_aaa"]), "aaa"), None);
        assert_eq!(theirs_from_env(vars(&["GITHEAD_zz;rm"]), ""), None);
        assert_eq!(theirs_from_env(vars(&["HOME"]), ""), None);
    }

    #[test]
    fn repo_rel_refuses_paths_that_escape() {
        for (input, want) in [
            ("src/app.py", Some("src/app.py")),
            ("./src/app.py", Some("src/app.py")),
            ("../x.py", None),
            ("src/../../x.py", None),
            ("/etc/passwd", None),
            ("", None),
            (".", None),
        ] {
            assert_eq!(repo_rel(Path::new(input)).as_deref(), want, "{input:?}");
        }
    }

    #[test]
    fn filter_paths_are_repo_relative() {
        assert_eq!(filter_path("", ".").as_deref(), Some(""));
        assert_eq!(filter_path("src", ".").as_deref(), Some("src"));
        assert_eq!(filter_path("src/", "a.py").as_deref(), Some("src/a.py"));
        assert_eq!(filter_path("src", "../b.py").as_deref(), Some("b.py"));
        assert_eq!(filter_path("", "../b.py"), None);
        assert_eq!(filter_path("", "/etc"), None);
    }

    #[test]
    fn markers_need_the_exact_length() {
        for (line, size, want) in [
            ("<<<<<<< ours", 7, Some(b'<')),
            ("<<<<<<<", 7, Some(b'<')),
            ("<<<<<<<< x", 7, None),
            ("<<<<<<<x", 7, None),
            ("=======", 7, Some(b'=')),
            ("======= x", 7, None),
            ("||||||| base\r", 7, Some(b'|')),
            (">>>>>>>>>> theirs", 10, Some(b'>')),
            (">>>>>>> theirs", 10, None),
            ("", 7, None),
            ("x", 7, None),
        ] {
            assert_eq!(marker(line, size), want, "{line:?} {size}");
        }
    }

    #[test]
    fn hunks_merge_and_diff3() {
        let merge = "a\n<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\nb\n";
        assert_eq!(
            hunks(merge, 7),
            vec![Hunk {
                line: 2,
                ours: "x\n".into(),
                base: None,
                theirs: "y\n".into(),
            }]
        );
        let diff3 =
            "<<<<<<< o\nx\n||||||| b\na\n=======\n>>>>>>> t\nz\n<<<<<<< o\n=======\nq\n>>>>>>> t";
        assert_eq!(
            hunks(diff3, 7),
            vec![
                Hunk {
                    line: 1,
                    ours: "x\n".into(),
                    base: Some("a\n".into()),
                    theirs: String::new(),
                },
                Hunk {
                    line: 8,
                    ours: String::new(),
                    base: None,
                    theirs: "q\n".into(),
                },
            ]
        );
        // An unterminated block is not a hunk.
        assert!(hunks("<<<<<<< o\nx\n=======\n", 7).is_empty());
        assert!(core_packet::is_resolved("a\n=======\nb\n", 7));
        assert!(!core_packet::is_resolved(merge, 7));
    }

    /// The merge caps its markers at `MAX_MARKER_SIZE`; the packet used to
    /// look for the size asked for and hold no block.
    #[test]
    fn a_marker_size_over_the_cap_keeps_the_blocks() {
        let opts = yonk_core::line::MergeOptions {
            marker_size: 5000,
            ..Default::default()
        };
        let merged = yonk_core::line::merge_lines_with_options(
            "a\n",
            "b\n",
            "c\n",
            &Default::default(),
            &opts,
        );
        let want = vec![Hunk {
            line: 1,
            ours: "b\n".into(),
            base: None,
            theirs: "c\n".into(),
        }];
        let p = build(
            "x.py",
            &merged.text,
            &Trace::default(),
            5000,
            Intent::default(),
            core_of(""),
        );
        assert_eq!(p.marker_size, 1024);
        assert_eq!(p.hunks, want);
        // An older packet may still record the size asked for.
        assert_eq!(hunks(&merged.text, 5000), want);
    }

    /// The two counters come from a file, so their sum may overflow.
    #[test]
    fn show_takes_any_trimmed_counts() {
        let mut p = rich(0, 0);
        p.trimmed = core_packet::Trimmed {
            callers: usize::MAX,
            findings: 1,
        };
        let mut out = String::new();
        show(&mut out, &p, "pkt", &[], &[]);
        let want = format!(
            "trimmed to fit: {} caller(s), 1 finding(s) left out\n",
            usize::MAX
        );
        assert!(out.contains(&want), "{out}");
    }

    #[test]
    fn build_keeps_only_conflicted_entities() {
        let ent = |name: &str, decision| EntityProvenance {
            kind: "function".into(),
            name: name.into(),
            decision,
            ours: "modified".into(),
            theirs: "deleted".into(),
        };
        let trace = Trace {
            entities: vec![ent("a", Decision::Ours), ent("b", Decision::Conflict)],
        };
        let merged = "<<<<<<< o\nx\n=======\ny\n>>>>>>> t\n";
        let intent = Intent {
            ours: Some("feat: a".into()),
            theirs: None,
        };
        let p = build("x.py", merged, &trace, 0, intent, core_of(merged));
        assert_eq!(p.marker_size, 7);
        assert_eq!(p.version, 2);
        assert_eq!(p.entities.len(), 1);
        assert_eq!(p.entities[0].name, "b");
        assert_eq!(p.hunks.len(), 1);
        // The file format reads back as written; other shapes are refused.
        assert_eq!(Packet::read(&p.to_json()), Some(p.clone()));
        let mut v = p.to_json();
        v["version"] = json!(3);
        assert_eq!(Packet::from_json(&v), None);
        // Version 2 needs yonk-core's `conflicts`.
        let mut v = p.to_json();
        v.as_object_mut().unwrap().remove("conflicts");
        assert_eq!(Packet::read(&v), None);
        assert_eq!(Packet::from_json(&json!({})), None);
        assert_eq!(Packet::from_json(&json!([1])), None);
    }

    /// yonk-core's packet of a merge of `x.py` whose merged text is `merged`.
    fn core_of(merged: &str) -> core_packet::Packet {
        let input = core_packet::PacketInput {
            path: "x.py",
            base: "",
            ours: "",
            theirs: "",
            merged,
            marker_size: 7,
        };
        core_packet::build(&input, core_packet::Intent::default())
    }

    /// A version 2 packet whose entity `total` has `callers` callers and
    /// `findings` findings.
    fn rich(callers: usize, findings: usize) -> Packet {
        let text = |n: usize| format!("def f{n}(xs):\n    return total(xs) + {n}\n");
        Packet {
            version: PACKET_VERSION,
            path: "src/app.py".into(),
            marker_size: 7,
            intent: Intent::default(),
            entities: vec![PacketEntity {
                kind: "function".into(),
                name: "total".into(),
                ours: "modified".into(),
                theirs: "modified".into(),
            }],
            hunks: vec![Hunk {
                line: 1,
                ours: "    return sum(xs) + 2\n".into(),
                base: None,
                theirs: "    return sum(xs) + 1\n".into(),
            }],
            language: Some("python".into()),
            conflicts: vec![core_packet::EntityConflict {
                entity: Some("total".into()),
                kind: "function".into(),
                lines: vec![1],
                base: Some("def total(xs):\n    return sum(xs)\n".into()),
                ours: Some("def total(xs):\n    return sum(xs) + 2\n".into()),
                theirs: Some("def total(xs):\n    return sum(xs) + 1\n".into()),
                callers: (0..callers)
                    .map(|n| core_packet::Caller {
                        name: format!("f{n}"),
                        kind: "function".into(),
                        text: text(n),
                    })
                    .collect(),
                findings: (0..findings)
                    .map(|n| core_packet::PacketFinding {
                        kind: "signature-change".into(),
                        symbol: "total".into(),
                        side: Some("ours".into()),
                        message: format!("finding {n} about total"),
                    })
                    .collect(),
            }],
            findings: vec![],
            trimmed: core_packet::Trimmed::default(),
        }
    }

    /// Bead yonk-onhw: `yonk why` counts a packet only while its file
    /// still has conflict markers, as `yonk conflicts` would show it.
    #[test]
    fn has_packet_needs_markers_in_the_work_tree() {
        let dir = std::env::temp_dir().join(format!("yonk-has-packet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (git_dir, top) = (dir.join(".git"), dir.clone());
        let p = rich(0, 0);
        let packet = core_packet::packet_file(&git_dir, &p.path).unwrap();
        let file = top.join(&p.path);
        std::fs::create_dir_all(packet.parent().unwrap()).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let markers = "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n";
        // No packet yet.
        std::fs::write(&file, markers).unwrap();
        assert!(!has_packet(&git_dir, &top, "src/app.py"));
        write_packet(&packet, &p).unwrap();
        // (work tree text, packet open)
        for (text, open) in [
            (Some(markers), true),
            // Only the closing marker left: still unresolved.
            (Some("a\n>>>>>>> theirs\n"), true),
            // Markers removed (resolved by hand, not yet staged): stale.
            (Some("a\nb\n"), false),
            // Markers of another length are not this packet's markers.
            (Some("<<<<<<<< ours\na\n>>>>>>>> theirs\n"), false),
            // File deleted: stale.
            (None, false),
        ] {
            match text {
                Some(t) => std::fs::write(&file, t).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            assert_eq!(has_packet(&git_dir, &top, "src/app.py"), open, "{text:?}");
            assert!(packet.is_file(), "read-only: the packet stays");
        }
        // Not valid UTF-8: `yonk conflicts` keeps such a packet open.
        std::fs::write(&file, b"\xff<<<<<<< ours\n").unwrap();
        assert!(has_packet(&git_dir, &top, "src/app.py"));
        // A packet that does not read, or names another path, does not count.
        std::fs::write(&file, markers).unwrap();
        std::fs::write(&packet, "{not json").unwrap();
        assert!(!has_packet(&git_dir, &top, "src/app.py"));
        let other = Packet {
            path: "src/other.py".into(),
            ..p
        };
        write_packet(&packet, &other).unwrap();
        assert!(!has_packet(&git_dir, &top, "src/app.py"));
        // Paths that escape never count.
        assert!(!has_packet(&git_dir, &top, "../app.py"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_2_round_trips_and_version_1_still_reads() {
        let p = rich(2, 1);
        let v = p.to_json();
        assert_eq!(v["version"], 2);
        assert_eq!(v["conflicts"][0]["callers"][1]["name"], "f1");
        assert_eq!(v["conflicts"][0]["findings"][0]["side"], "ours");
        assert_eq!(v["trimmed"], json!({ "callers": 0, "findings": 0 }));
        assert_eq!(Packet::read(&v), Some(p.clone()));
        // A version 1 file (entities and hunks only) reads with no
        // callers or findings.
        let mut v1 = v.clone();
        let obj = v1.as_object_mut().unwrap();
        for k in ["language", "conflicts", "findings", "trimmed"] {
            obj.remove(k);
        }
        obj.insert("version".into(), json!(1));
        let old = Packet::read(&v1).expect("version 1 still reads");
        assert!(old.conflicts.is_empty() && old.language.is_none());
        assert_eq!(old.entities, p.entities);
        assert_eq!(old.hunks, p.hunks);
    }

    #[test]
    fn the_file_is_the_core_packet_plus_entities_and_hunks() {
        let mut p = rich(2, 1);
        p.intent = Intent {
            ours: Some("speed up total".into()),
            theirs: None,
        };
        p.findings = vec![core_packet::PacketFinding {
            kind: "broken-reference".into(),
            symbol: "gone".into(),
            side: None,
            message: "file-level".into(),
        }];
        p.trimmed = core_packet::Trimmed {
            callers: 3,
            findings: 1,
        };
        let file: Value = serde_json::from_str(&p.to_text()).unwrap();
        // yonk-core reads the file as its own packet, every part intact.
        let core: core_packet::Packet = serde_json::from_value(file.clone()).unwrap();
        assert_eq!(
            core,
            core_packet::Packet {
                version: PACKET_VERSION,
                ..p.core()
            }
        );
        // Every key of the core packet's JSON is in the file, unchanged
        // (bar the version); the file adds only `entities` and `hunks`.
        let core_json = serde_json::to_value(p.core()).unwrap();
        let core_obj = core_json.as_object().unwrap();
        for (k, v) in core_obj {
            if k != "version" {
                assert_eq!(&file[k], v, "{k}");
            }
        }
        let extra: Vec<&str> = file
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .filter(|k| !core_obj.contains_key(*k))
            .collect();
        assert_eq!(extra, ["entities", "hunks"]);
        assert_eq!(file["version"], 2);
        assert_eq!(Packet::read(&file), Some(p));
    }

    #[test]
    fn version_2_needs_its_core_part() {
        let v = rich(1, 1).to_json();
        for (key, bad) in [
            ("conflicts", None),
            ("intent", None),
            ("path", None),
            ("marker_size", Some(json!(0))),
            ("conflicts", Some(json!([{ "entity": "total" }]))),
            ("entities", None),
            ("hunks", None),
        ] {
            let mut broken = v.clone();
            let obj = broken.as_object_mut().unwrap();
            match &bad {
                Some(b) => obj.insert(key.into(), b.clone()),
                None => obj.remove(key),
            };
            assert_eq!(Packet::read(&broken), None, "{key}: {bad:?}");
        }
        // Optional core parts default, as yonk-core reads them.
        let mut lean = v.clone();
        let obj = lean.as_object_mut().unwrap();
        for k in ["findings", "trimmed", "language"] {
            obj.remove(k);
        }
        let p = Packet::read(&lean).expect("reads without the optional parts");
        assert!(p.findings.is_empty() && p.language.is_none());
        assert_eq!(p.trimmed, core_packet::Trimmed::default());
    }

    #[test]
    fn trim_drops_callers_before_findings_and_fits_the_budget() {
        let full = rich(6, 3);
        let size = |p: &Packet| p.to_text().len();
        // Under budget: nothing changes.
        let mut p = full.clone();
        p.trim(size(&full));
        assert_eq!(p, full);
        // A budget that only callers need to make: every finding stays.
        let without_callers = rich(0, 3);
        let mut p = full.clone();
        p.trim(size(&without_callers) + 40);
        assert!(size(&p) <= size(&without_callers) + 40, "{}", size(&p));
        assert!(p.trimmed.callers > 0);
        assert_eq!(p.trimmed.findings, 0);
        assert_eq!(p.conflicts[0].findings.len(), 3);
        // The callers left are the first ones, in order.
        let left: Vec<&str> = p.conflicts[0]
            .callers
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(left, ["f0", "f1", "f2", "f3", "f4", "f5"][..left.len()]);
        // A budget too small for anything: callers and findings all go, the
        // texts, entities and blocks stay, and the JSON still reads back.
        let mut p = full.clone();
        p.trim(0);
        assert_eq!(p.trimmed.callers, 6);
        assert_eq!(p.trimmed.findings, 3);
        assert!(p.conflicts[0].callers.is_empty() && p.conflicts[0].findings.is_empty());
        assert_eq!(p.conflicts[0].ours, full.conflicts[0].ours);
        assert_eq!(p.hunks, full.hunks);
        let back: Value = serde_json::from_str(&p.to_text()).expect("valid JSON");
        assert_eq!(Packet::read(&back), Some(p));
    }
}

/// Property tests: a packet holds every conflict block of the merged file,
/// at the right line and with the right text, through JSON, trimming and
/// damage.
#[cfg(test)]
mod packet_property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use yonk_core::provenance::EntityProvenance;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
        if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
            panic!("{e}");
        }
    }

    /// How many cases reached each shape, so no property passes vacuously.
    #[derive(Default)]
    struct Seen(RefCell<BTreeMap<String, usize>>);

    impl Seen {
        fn hit(&self, what: impl Into<String>, reached: bool) {
            *self.0.borrow_mut().entry(what.into()).or_default() += usize::from(reached);
        }

        fn at_least(&self, min: usize, what: &[&str]) {
            let seen = self.0.borrow();
            for w in what {
                let n = seen.get(*w).copied().unwrap_or(0);
                assert!(n >= min, "{w}: {n} of at least {min}; all: {seen:?}");
            }
        }
    }

    // -----------------------------------------------------------------------
    // The generator: a merged file and the blocks it was written from.

    const STYLES: [&str; 3] = ["merge", "diff3", "zdiff3"];
    /// Where a line stands, as an index into [`EXACT`].
    const PLACES: [&str; 4] = ["outside", "ours", "base", "theirs"];
    /// The markers that are plain text at each place when they have the
    /// exact size. The other positions are ambiguous in git's format too (a
    /// `=======` in OURS ends OURS for any reader), so they are not made.
    const EXACT: [&str; 4] = ["|=>", "<>", "<|>", "<|="];
    const PLAIN: [&str; 8] = [
        "",
        "    return total(xs) + 1",
        "}",
        "// naïve 日本語 🦀",
        "\ttab\t",
        "a < b || c >= d",
        "# =======",
        "  ",
    ];

    #[derive(Debug, Clone)]
    enum Line {
        Plain(&'static str),
        /// Looks like a marker but is none: the character and the shape.
        Near(char, usize),
        /// A marker of the exact size, where it is plain text.
        Exact(Index, bool),
    }

    impl Line {
        fn render(&self, place: usize, size: usize) -> String {
            let run = |c: char, n: usize| c.to_string().repeat(n);
            match *self {
                Line::Plain(s) => s.to_owned(),
                Line::Near(c, shape) => match shape {
                    0 => run(c, size - 1),
                    1 => run(c, size + 1),
                    2 => run(c, size + 3),
                    3 => run(c, size) + "x",
                    4 => format!(" {}", run(c, size)),
                    5 => run('=', size) + " x",
                    6 => run(c, size - 1) + " ours",
                    _ => run(c, size + 1) + " ours",
                },
                Line::Exact(pick, label) => {
                    let allowed = EXACT[place].as_bytes();
                    let c = char::from(allowed[pick.index(allowed.len())]);
                    let label = if label && c != '=' { " label" } else { "" };
                    run(c, size) + label
                }
            }
        }
    }

    fn lines() -> impl Strategy<Value = Vec<Line>> {
        let line = prop_oneof![
            4 => select(&PLAIN[..]).prop_map(Line::Plain),
            2 => (select(vec!['<', '|', '=', '>']), 0usize..8).prop_map(|(c, s)| Line::Near(c, s)),
            1 => any::<(Index, bool)>().prop_map(|(i, l)| Line::Exact(i, l)),
        ];
        prop::collection::vec(line, 0..4)
    }

    #[derive(Debug, Clone)]
    struct Model {
        text: String,
        size: usize,
        hunks: Vec<Hunk>,
        /// The line of each block's closing marker.
        closes: Vec<usize>,
        style: usize,
        crlf: bool,
        /// An exact-size marker stands as text at each of [`PLACES`].
        exact: [bool; 4],
        near: bool,
    }

    impl Model {
        /// Append `body` as one line; returns the line as written.
        fn push(&mut self, body: &str) -> String {
            let line = format!("{body}{}", if self.crlf { "\r\n" } else { "\n" });
            self.text += &line;
            line
        }

        fn push_all(&mut self, lines: &[Line], place: usize) -> String {
            let mut out = String::new();
            for l in lines {
                self.exact[place] |= matches!(l, Line::Exact(..));
                self.near |= matches!(l, Line::Near(..));
                out += &self.push(&l.render(place, self.size));
            }
            out
        }

        /// How many lines are written (each ends in `\n` until the end).
        fn count(&self) -> usize {
            self.text.matches('\n').count()
        }

        fn note(&self, seen: &Seen) {
            seen.hit(STYLES[self.style], !self.hunks.is_empty());
            seen.hit(format!("size {}", self.size), !self.hunks.is_empty());
            seen.hit("crlf", self.crlf && !self.hunks.is_empty());
            seen.hit(
                "no final newline",
                !self.hunks.is_empty() && !self.text.ends_with('\n'),
            );
            seen.hit("2+ blocks", self.hunks.len() > 1);
            let empty = |h: &Hunk| h.ours.is_empty() || h.theirs.is_empty();
            seen.hit("empty side", self.hunks.iter().any(empty));
            seen.hit("near-marker", self.near);
            for (place, exact) in PLACES.iter().zip(self.exact) {
                seen.hit(*place, exact);
            }
        }
    }

    /// Text after an opening, base or closing marker.
    fn labels() -> impl Strategy<Value = [&'static str; 3]> {
        select(vec![
            ["", "", ""],
            [" ours", " base", " theirs"],
            [
                " ours (yonk: total, .git/yonk/conflicts/a.py.json)",
                " 1a2b3c4 (base)",
                " topic/x = y",
            ],
        ])
    }

    /// A merged file with `min_blocks..5` conflict blocks. The expected
    /// blocks are collected while the text is written, never read back.
    fn model(min_blocks: usize) -> impl Strategy<Value = Model> {
        let block = (lines(), lines(), lines(), lines(), labels());
        (
            (7usize..=20, 0..STYLES.len()),
            (prop::bool::weighted(0.3), prop::bool::weighted(0.3)),
            prop::collection::vec(block, min_blocks..5),
            lines(),
        )
            .prop_map(|((size, style), (crlf, no_eol), blocks, tail)| {
                let mut m = Model {
                    text: String::new(),
                    size,
                    hunks: Vec::new(),
                    closes: Vec::new(),
                    style,
                    crlf,
                    exact: [false; 4],
                    near: false,
                };
                let run = |c: &str| c.repeat(size);
                for (before, ours, base, theirs, [l_ours, l_base, l_theirs]) in &blocks {
                    m.push_all(before, 0);
                    // zdiff3 moves what both sides share out of the block.
                    if STYLES[style] == "zdiff3" {
                        m.push("shared head");
                    }
                    m.push(&(run("<") + l_ours));
                    let line = m.count();
                    let ours = m.push_all(ours, 1);
                    let base = (STYLES[style] != "merge").then(|| {
                        m.push(&(run("|") + l_base));
                        m.push_all(base, 2)
                    });
                    m.push(&run("="));
                    let theirs = m.push_all(theirs, 3);
                    m.push(&(run(">") + l_theirs));
                    m.closes.push(m.count());
                    m.hunks.push(Hunk {
                        line,
                        ours,
                        base,
                        theirs,
                    });
                    if STYLES[style] == "zdiff3" {
                        m.push("shared tail");
                    }
                }
                m.push_all(&tail, 0);
                if no_eol {
                    let eol = if crlf { "\r\n" } else { "\n" };
                    let len = m.text.strip_suffix(eol).map_or(0, str::len);
                    m.text.truncate(len);
                }
                m
            })
    }

    /// Marker-like and random lines in any order, at any marker size.
    fn garbage() -> impl Strategy<Value = (String, usize)> {
        let size = prop_oneof![
            1 => select(vec![0, 1, usize::MAX]),
            3 => 7usize..=20,
        ];
        size.prop_flat_map(|size| {
            let len = marker_len(size);
            let marker = (
                select(vec!["<", "|", "=", ">"]),
                select(vec!["", " x", "x", "\r", " x\r", "\r\r"]),
            )
                .prop_map(move |(c, end)| c.repeat(len) + end);
            let line = prop_oneof![4 => marker, 1 => any::<String>()];
            (
                prop::collection::vec(line, 0..24).prop_map(|l| l.join("\n")),
                Just(size),
            )
        })
    }

    /// `at` moved back to a character boundary of `s`.
    fn floor(s: &str, mut at: usize) -> usize {
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    #[test]
    fn hunks_match_the_model() {
        let seen = Seen::default();
        check(
            (model(0), any::<Index>(), garbage()),
            |(m, cut, (junk, junk_size))| {
                prop_assert_eq!(&hunks(&m.text, m.size), &m.hunks);
                m.note(&seen);

                // yonk-core reads the same blocks.
                let input = core_packet::PacketInput {
                    path: "a.txt",
                    base: "\n",
                    ours: "\n",
                    theirs: "\n",
                    merged: &m.text,
                    marker_size: m.size,
                };
                let core = core_packet::build(&input, core_packet::Intent::default());
                prop_assert_eq!(core.conflicts.len(), m.hunks.len());
                for (c, h) in core.conflicts.iter().zip(&m.hunks) {
                    prop_assert_eq!(&c.lines, &[h.line]);
                    prop_assert_eq!(c.ours.as_ref(), Some(&h.ours));
                    prop_assert_eq!(&c.base, &h.base);
                    prop_assert_eq!(c.theirs.as_ref(), Some(&h.theirs));
                }

                // Cut after any whole line: the blocks closed by then.
                let closed = |k: usize| m.closes.iter().filter(|&&c| c <= k).count();
                let mut end = 0;
                for (k, line) in m.text.split_inclusive('\n').enumerate() {
                    prop_assert_eq!(&hunks(&m.text[..end], m.size)[..], &m.hunks[..closed(k)]);
                    end += line.len();
                }

                // Cut anywhere: at least those. The cut line itself may have
                // become a marker (a longer run cut to the exact size), so
                // one more block is possible.
                let part = &m.text[..floor(&m.text, cut.index(m.text.len() + 1))];
                let sure = &m.hunks[..closed(part.matches('\n').count())];
                let got = hunks(part, m.size);
                prop_assert!(got.starts_with(sure), "{part:?}: {got:?}");
                seen.hit("cut inside a block", got.len() < m.hunks.len());

                let got = hunks(&junk, junk_size);
                seen.hit("block in garbage", !got.is_empty());
                let all: Vec<&str> = junk.split_inclusive('\n').collect();
                let mut last = 0;
                for h in &got {
                    prop_assert!(h.line > last && h.line < all.len(), "{h:?}");
                    prop_assert!(all[h.line..].concat().starts_with(&h.ours), "{h:?}");
                    last = h.line;
                }
                Ok(())
            },
        );
        seen.at_least(10, &STYLES);
        seen.at_least(10, &PLACES);
        seen.at_least(
            10,
            &[
                "crlf",
                "no final newline",
                "2+ blocks",
                "empty side",
                "near-marker",
                "cut inside a block",
                "block in garbage",
            ],
        );
        for size in 7..=20 {
            seen.at_least(1, &[&format!("size {size}")]);
        }
    }

    // -----------------------------------------------------------------------
    // Packets built from a model.

    fn string() -> impl Strategy<Value = String> {
        let odd = [
            "",
            "total",
            "say \"hi\"",
            "C:\\dir\\",
            "nul\0byte",
            "a\r\nb\r\n",
            "naïve 日本語 🦀",
            "<<<<<<< ours\n",
        ];
        prop_oneof![
            3 => select(odd.map(str::to_owned).to_vec()),
            1 => any::<String>(),
        ]
    }

    fn maybe() -> impl Strategy<Value = Option<String>> {
        prop::option::of(string())
    }

    fn findings() -> impl Strategy<Value = Vec<core_packet::PacketFinding>> {
        let finding =
            (string(), string(), maybe(), string()).prop_map(|(kind, symbol, side, message)| {
                core_packet::PacketFinding {
                    kind,
                    symbol,
                    side,
                    message,
                }
            });
        prop::collection::vec(finding, 0..3)
    }

    fn conflict() -> impl Strategy<Value = core_packet::EntityConflict> {
        let caller = (string(), string(), string())
            .prop_map(|(name, kind, text)| core_packet::Caller { name, kind, text });
        (
            (maybe(), string()),
            prop::collection::vec(1usize..99, 0..3),
            (maybe(), maybe(), maybe()),
            prop::collection::vec(caller, 0..4),
            findings(),
        )
            .prop_map(
                |((entity, kind), lines, (base, ours, theirs), callers, findings)| {
                    core_packet::EntityConflict {
                        entity,
                        kind,
                        lines,
                        base,
                        ours,
                        theirs,
                        callers,
                        findings,
                    }
                },
            )
    }

    fn trace() -> impl Strategy<Value = Trace> {
        let decision = select(vec![Decision::Ours, Decision::Theirs, Decision::Conflict]);
        let entity = (string(), string(), decision, string(), string()).prop_map(
            |(kind, name, decision, ours, theirs)| EntityProvenance {
                kind,
                name,
                decision,
                ours,
                theirs,
            },
        );
        prop::collection::vec(entity, 0..4).prop_map(|entities| Trace { entities })
    }

    /// The packet of `a.txt` [`build`] makes from a model, with it.
    fn packet(min_blocks: usize) -> impl Strategy<Value = (Model, Packet)> {
        (
            model(min_blocks),
            trace(),
            (maybe(), maybe()),
            (
                maybe(),
                prop::collection::vec(conflict(), 0..4),
                findings(),
                (0usize..12, 0usize..12),
            ),
        )
            .prop_map(
                |(m, trace, (ours, theirs), (language, conflicts, findings, trimmed))| {
                    let core = core_packet::Packet {
                        version: core_packet::VERSION,
                        path: "a.txt".into(),
                        language,
                        marker_size: m.size,
                        intent: core_packet::Intent::default(),
                        conflicts,
                        findings,
                        trimmed: core_packet::Trimmed {
                            callers: trimmed.0,
                            findings: trimmed.1,
                        },
                    };
                    let intent = Intent { ours, theirs };
                    let p = build("a.txt", &m.text, &trace, m.size, intent, core);
                    (m, p)
                },
            )
    }

    fn parse(text: &str) -> Option<Packet> {
        Packet::read(&serde_json::from_str(text).ok()?)
    }

    #[test]
    fn packets_round_trip() {
        let seen = Seen::default();
        check(packet(0), |(m, p)| {
            prop_assert_eq!(&p.hunks, &m.hunks);
            prop_assert_eq!(parse(&p.to_text()), Some(p.clone()));

            // yonk-core's own format: the same but for the blocks, which
            // `open_packets` reads from the file, and its own entities.
            let entities: Vec<PacketEntity> = p
                .conflicts
                .iter()
                .filter_map(|c| {
                    Some(PacketEntity {
                        kind: c.kind.clone(),
                        name: c.entity.clone()?,
                        ours: change(c.base.as_deref(), c.ours.as_deref()).into(),
                        theirs: change(c.base.as_deref(), c.theirs.as_deref()).into(),
                    })
                })
                .collect();
            seen.hit("core entities", !entities.is_empty());
            let want = Packet {
                entities,
                hunks: Vec::new(),
                ..p.clone()
            };
            prop_assert_eq!(parse(&core_packet::to_json(&p.core())), Some(want));

            // Version 1 had none of yonk-core's parts.
            let mut v1 = p.to_json();
            if let Some(obj) = v1.as_object_mut() {
                for k in ["language", "conflicts", "findings", "trimmed"] {
                    obj.remove(k);
                }
                obj.insert("version".into(), json!(1));
            }
            let want = Packet {
                language: None,
                conflicts: Vec::new(),
                findings: Vec::new(),
                trimmed: core_packet::Trimmed::default(),
                ..p.clone()
            };
            prop_assert_eq!(Packet::read(&v1), Some(want));

            seen.hit("blocks", !p.hunks.is_empty());
            seen.hit("entities", !p.entities.is_empty());
            seen.hit("findings", !p.findings.is_empty());
            Ok(())
        });
        seen.at_least(10, &["blocks", "entities", "core entities", "findings"]);
    }

    /// Write `text` to `path`, making its directories.
    fn put(path: &Path, text: impl AsRef<[u8]>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn both_formats_open_alike() {
        let dir = TempDir::new("packet-formats");
        let (top, git_dir) = (dir.path(), dir.join(".git"));
        let file = core_packet::packet_file(&git_dir, "a.txt").unwrap();
        let seen = Seen::default();
        check(packet(1), |(m, p)| {
            put(&top.join("a.txt"), &m.text);
            for text in [p.to_text(), core_packet::to_json(&p.core())] {
                put(&file, text);
                let (open, removed) = open_packets(&git_dir, top, &[], true)
                    .map_err(|e| TestCaseError::fail(e.to_string()))?;
                prop_assert_eq!((open.len(), removed), (1, 0));
                prop_assert_eq!(&open[0].0, &file);
                prop_assert_eq!(&open[0].1.hunks, &m.hunks);
                prop_assert_eq!(&open[0].1.core(), &p.core());
                prop_assert!(has_packet(&git_dir, top, "a.txt"));
            }
            m.note(&seen);
            Ok(())
        });
        seen.at_least(10, &STYLES);
        seen.at_least(10, &["crlf", "no final newline", "2+ blocks"]);
    }

    /// What `show` prints for `p`.
    fn shown(p: &Packet) -> String {
        let mut out = String::new();
        show(&mut out, p, "pkt", &[], &[]);
        out
    }

    fn callers(p: &Packet) -> usize {
        p.conflicts.iter().map(|c| c.callers.len()).sum()
    }

    fn all_findings(p: &Packet) -> usize {
        p.findings.len() + p.conflicts.iter().map(|c| c.findings.len()).sum::<usize>()
    }

    #[test]
    fn trim_reports_what_it_drops() {
        // Anywhere up to the full size, or just around it (`full - 25 + n`).
        let budget = prop_oneof![
            3 => any::<Index>().prop_map(Ok),
            1 => (0usize..75).prop_map(Err),
        ];
        let seen = Seen::default();
        check((packet(0), budget), |((_, full), budget)| {
            let size = full.to_text().len();
            let max = match budget {
                Ok(i) => i.index(size + 1),
                Err(n) => (size + n).saturating_sub(25),
            };
            let mut p = full.clone();
            p.trim(max);

            // Put back what may be dropped: nothing else changed, and what
            // is left are the first ones.
            prop_assert_eq!(p.conflicts.len(), full.conflicts.len());
            let mut restored = p.clone();
            restored.trimmed = full.trimmed;
            prop_assert!(full.findings.starts_with(&p.findings));
            restored.findings.clone_from(&full.findings);
            for (r, f) in restored.conflicts.iter_mut().zip(&full.conflicts) {
                prop_assert!(f.callers.starts_with(&r.callers));
                prop_assert!(f.findings.starts_with(&r.findings));
                r.callers.clone_from(&f.callers);
                r.findings.clone_from(&f.findings);
            }
            prop_assert_eq!(&restored, &full);

            let no_callers = callers(&full) - callers(&p);
            let no_findings = all_findings(&full) - all_findings(&p);
            prop_assert_eq!(p.trimmed.callers, full.trimmed.callers + no_callers);
            prop_assert_eq!(p.trimmed.findings, full.trimmed.findings + no_findings);
            prop_assert!(no_findings == 0 || callers(&p) == 0);
            prop_assert!(p.to_text().len() <= max || callers(&p) + all_findings(&p) == 0);
            if size <= max {
                prop_assert_eq!(&p, &full);
            }

            // The reader is told, and sees every block.
            let out = shown(&p);
            let blocks: Vec<&str> = out.lines().filter(|l| l.starts_with("block ")).collect();
            let want: Vec<String> = (p.hunks.iter().enumerate())
                .map(|(i, h)| format!("block {} at line {}", i + 1, h.line))
                .collect();
            prop_assert_eq!(blocks, want);
            let note = format!(
                "trimmed to fit: {} caller(s), {} finding(s) left out",
                p.trimmed.callers, p.trimmed.findings
            );
            let trimmed = p.trimmed != core_packet::Trimmed::default();
            prop_assert_eq!(out.lines().any(|l| l == note), trimmed, "{}", out);

            seen.hit("dropped callers", no_callers > 0);
            seen.hit("dropped findings", no_findings > 0);
            seen.hit("kept some callers", no_callers > 0 && callers(&p) > 0);
            seen.hit("dropped nothing", no_callers + no_findings == 0);
            Ok(())
        });
        seen.at_least(
            10,
            &[
                "dropped callers",
                "dropped findings",
                "kept some callers",
                "dropped nothing",
            ],
        );
    }

    // -----------------------------------------------------------------------
    // Damage.

    #[derive(Debug, Clone)]
    enum Damage {
        Truncate(Index),
        Delete(Index, usize),
        Replace(Index, char),
        /// Remove a node of the JSON tree, or put another value there.
        Node(Index, Option<Value>),
        /// A byte that is not UTF-8.
        Byte(Index),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        let at = any::<Index>;
        let values = [
            json!(null),
            json!(-1),
            json!(u64::MAX),
            json!(""),
            json!([]),
            json!({}),
        ];
        prop_oneof![
            1 => at().prop_map(Damage::Truncate),
            1 => (at(), 1usize..40).prop_map(|(i, n)| Damage::Delete(i, n)),
            2 => (at(), any::<char>()).prop_map(|(i, c)| Damage::Replace(i, c)),
            4 => (at(), prop::option::weighted(0.8, select(values.to_vec())))
                .prop_map(|(i, v)| Damage::Node(i, v)),
            1 => at().prop_map(Damage::Byte),
        ]
    }

    /// The JSON pointers of every node below `v`.
    fn nodes(v: &Value, at: &str, out: &mut Vec<String>) {
        let children: Vec<(String, &Value)> = match v {
            Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v)).collect(),
            Value::Array(a) => (a.iter().enumerate())
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
            _ => return,
        };
        for (key, child) in children {
            let path = format!("{at}/{key}");
            nodes(child, &path, out);
            out.push(path);
        }
    }

    impl Damage {
        fn apply(&self, p: &Packet) -> Vec<u8> {
            let mut text = p.to_text();
            let at = |i: &Index| floor(&text, i.index(text.len()));
            match self {
                Damage::Truncate(i) => text.truncate(at(i)),
                Damage::Delete(i, n) => {
                    let start = at(i);
                    let end = floor(&text, (start + n).min(text.len()));
                    text.replace_range(start..end, "");
                }
                Damage::Replace(i, c) => {
                    let start = at(i);
                    let old = text[start..].chars().next().map_or(0, char::len_utf8);
                    text.replace_range(start..start + old, &c.to_string());
                }
                Damage::Node(i, new) => {
                    let mut v = p.to_json();
                    let mut paths = Vec::new();
                    nodes(&v, "", &mut paths);
                    let path = i.get(&paths);
                    let (parent, key) = path.rsplit_once('/').unwrap();
                    match (new, v.pointer_mut(parent).unwrap()) {
                        (Some(new), _) => *v.pointer_mut(path).unwrap() = new.clone(),
                        (None, Value::Object(o)) => {
                            o.remove(key);
                        }
                        (None, Value::Array(a)) => {
                            a.remove(key.parse().unwrap());
                        }
                        (None, other) => panic!("{path}: no children in {other}"),
                    }
                    text = v.to_string();
                }
                Damage::Byte(i) => {
                    let start = at(i);
                    let mut bytes = text.into_bytes();
                    bytes.insert(start, 0xff);
                    return bytes;
                }
            }
            text.into_bytes()
        }
    }

    #[test]
    fn damaged_json_never_panics() {
        let dir = TempDir::new("packet-damage");
        let (top, git_dir) = (dir.path(), dir.join(".git"));
        let file = |path: &str| core_packet::packet_file(&git_dir, path).unwrap();
        // A damaged packet of `a.txt` beside the good one of `good.txt`.
        let still_lists = |bad: &[u8], good: &Packet| -> Result<(), TestCaseError> {
            put(&file("a.txt"), bad);
            put(&file("good.txt"), good.to_text());
            let (open, _) = open_packets(&git_dir, top, &[], true)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let found = open.iter().find(|(f, _)| *f == file("good.txt"));
            prop_assert_eq!(found.map(|(_, p)| p), Some(good));
            has_packet(&git_dir, top, "a.txt");
            Ok(())
        };
        let seen = Seen::default();
        check((packet(1), damage()), |((m, p), damage)| {
            let good = Packet {
                path: "good.txt".into(),
                ..p.clone()
            };
            put(&top.join("a.txt"), &m.text);
            put(&top.join("good.txt"), &m.text);
            let bad = damage.apply(&p);
            still_lists(&bad, &good)?;

            let value = serde_json::from_slice::<Value>(&bad).ok();
            let read = value.as_ref().and_then(Packet::read);
            seen.hit("unparseable", value.is_none());
            seen.hit("refused", value.is_some() && read.is_none());
            seen.hit("readable", read.is_some());
            if let Some(mut q) = read {
                prop_assert_eq!(parse(&q.to_text()), Some(q.clone()));
                shown(&q);
                hunks(&m.text, q.marker_size);
                q.trim(0);
                shown(&q);
            }
            Ok(())
        });
        seen.at_least(10, &["unparseable", "refused", "readable"]);

        // Nested too deep for any reader.
        let good = Packet {
            path: "good.txt".into(),
            ..parse(&std::fs::read_to_string(file("good.txt")).unwrap()).unwrap()
        };
        let deep = "[".repeat(10_000);
        assert_eq!(parse(&deep), None);
        still_lists(deep.as_bytes(), &good).unwrap();
    }
}
