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
//! conflict can break it; review both together.
//!
//! Writing a packet must never change a merge: the driver calls
//! [`after_merge`] only after the result is written, every failure is a
//! note on stderr, and nothing here touches the merged text or exit code.
//! Clean merges spawn no git; they only check whether a stale packet exists.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::checks::crossfile_conflicts::{Link, RunLog};
use yonk_core::packet as core_packet;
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
/// git's default conflict marker length.
const DEFAULT_MARKER_SIZE: usize = 7;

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
    let marker_size = if marker_size == 0 {
        DEFAULT_MARKER_SIZE
    } else {
        marker_size
    };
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

/// The conflict blocks of a merged text.
fn hunks(merged: &str, size: usize) -> Vec<Hunk> {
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
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("packet_file".into(), json!(repo_relative(file, &top)));
                    let ids: serde_json::Map<String, Value> =
                        crate::resolve::short_ids(&p.conflicts)
                            .into_iter()
                            .map(|(id, name)| (id, json!(name)))
                            .collect();
                    obj.insert("ids".into(), Value::Object(ids));
                    obj.insert("linked".into(), links_json(&linked(p)));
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
            show(&mut out, p, &display(file), &linked(p));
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
                    e.kind, e.name, e.ours, e.theirs
                );
            }
            for l in linked(p) {
                println!("  {}", link_line(l));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The cross-file record of the merge in progress (`<git-dir>/yonk/merge-run`,
/// written by `yonk merge`), or `None` when there is none or it belongs to
/// another merge: its key must name the current `HEAD` and a commit in
/// `MERGE_HEAD` (only `git merge` sets the `GITHEAD_` variables the record
/// is keyed on). Any read error is `None`: links are a hint, never a failure.
fn current_run_log(git_dir: &Path) -> Option<RunLog> {
    let text = std::fs::read_to_string(git_dir.join("yonk").join("merge-run")).ok()?;
    let log = RunLog::parse(&text)?;
    let head = git(&["rev-parse", "HEAD"])?;
    let merging: Vec<String> = std::fs::read_to_string(git_dir.join("MERGE_HEAD"))
        .ok()?
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .collect();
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

/// One packet in full, for `yonk conflicts <path>`: the file, both sides'
/// intent, the conflicted entities, then each conflict block's sides.
fn show(out: &mut String, p: &Packet, packet_file: &str, linked: &[&Link]) {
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
                e.kind, e.name, e.ours, e.theirs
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
            let _ = writeln!(out, "  {id} {kind} {name}");
        }
    }
    let finding = |out: &mut String, f: &core_packet::PacketFinding| {
        let side = f
            .side
            .as_deref()
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        let _ = writeln!(out, "    {} {}{side}: {}", f.kind, f.symbol, f.message);
    };
    for c in p.conflicts.iter().filter(|c| c.entity.is_some()) {
        if c.callers.is_empty() && c.findings.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{} {}", c.kind, c.entity.as_deref().unwrap_or(""));
        if !c.callers.is_empty() {
            let names: Vec<&str> = c.callers.iter().map(|k| k.name.as_str()).collect();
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
    if p.trimmed.callers + p.trimmed.findings > 0 {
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
        show(&mut out, &p, "pkt", &[&clean]);
        assert!(
            out.contains("linked files (their new code uses an entity that conflicts here)\n  b_test.go uses `Parse` (merged cleanly)\n"),
            "{out}"
        );
        let mut none = String::new();
        show(&mut none, &p, "pkt", &[]);
        assert!(!none.contains("linked"), "{none}");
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
