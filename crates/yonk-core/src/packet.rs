//! Conflict packets (bead yonk-dff.24, first slice of yonk-dff.3): one JSON file per conflicted file that
//! hands an agent exactly the functions it must fix, instead of a file full
//! of markers. The packet holds one entry per conflicted entity.
//!
//! After a conflicted merge, [`build`] turns the three versions and the
//! merged text into a [`Packet`]: per conflicted entity its base, ours and
//! theirs text, both sides' commit subjects (the [`Intent`]), the entities
//! in the file that call it, and the semantic-check findings about it. The
//! CLI writes it to `.git/yonk/conflicts/<path>.json` ([`packet_file`]),
//! names the entity and the packet in each conflict's opening marker
//! ([`annotate_markers`]), and `yonk conflicts` lists the open packets and
//! removes the ones whose file no longer holds conflict markers
//! ([`is_resolved`]).
//!
//! # How conflicts are tied to entities
//!
//! The merge itself is not consulted: packets are built from its inputs and
//! its output, so the merge path stays untouched and costs nothing extra
//! when it is clean. Each conflict block of the merged text is matched to
//! the entity whose ours or theirs text contains that side of the block (or
//! is contained in it, for a block that holds a whole unit), preferring
//! entities that hold both sides of it, then
//! entities that still hold a copy of the block after the ones already tied
//! to them (so equal or overlapping blocks in two functions get one name
//! each), then entities both sides
//! changed, then the first one at or after the previous block's entity. A
//! block that matches no entity (a top-level statement, or a file in a
//! language with no entity parser) becomes an entry with no entity that
//! carries the block's own lines. A side made only of punctuation (`}`,
//! `});`), or shorter than `MIN_OVERLAP_CHARS`, does not tie a block by
//! itself: it counts as empty. So every conflict block is in
//! the packet, attributed or not.
//!
//! # Size
//!
//! Packets are meant to fit in an agent's context: [`trim`] drops the
//! fewest callers (last ones first), then findings, so the JSON fits
//! `max_bytes`. The base, ours and theirs texts are never cut: without them
//! there is nothing to fix. [`Trimmed`] records what was dropped.
//!
//! # Versions that do not parse
//!
//! A version that does not parse (a merge that fell back to the line merge
//! for a `ParseError`) has no entities, but the others may (bead
//! yonk-lyo6). Blocks are then tied to the entities of the versions that
//! parse, by their side of the block, as above; the unparsed version's text
//! of such an entry is that side of its blocks, not the whole entity, and
//! the packet has no findings (the checks need every version parsed). Only
//! when no version parses does every block become an entry without an
//! entity.
//!
//! Nothing here panics on user input: unparseable versions just yield
//! fewer entities, or entries without entities.

use crate::checks::{self, Finding};
use crate::matching::{match_entities_with, EntityChange, MatchOptions, Sources};
use crate::parse::parse_entities;
use crate::{Entity, EntityKind, Language};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Packet format version, bumped on incompatible changes.
pub const VERSION: u32 = 1;

/// Default size budget of a packet, in bytes of JSON (about 8k tokens).
pub const DEFAULT_MAX_BYTES: usize = 32 * 1024;

/// Directory under the git dir that holds the packets.
pub const DIR: &str = "yonk/conflicts";

/// Everything an agent needs to resolve one conflicted file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packet {
    pub version: u32,
    /// Repository-relative path of the conflicted file.
    pub path: String,
    /// Entity parser used (`"python"`), or `None` for a line-level file.
    pub language: Option<String>,
    /// Conflict-marker length in the file, to tell when it is resolved.
    pub marker_size: usize,
    /// What each side was trying to do.
    pub intent: Intent,
    /// One entry per conflicted entity, in file order.
    pub conflicts: Vec<EntityConflict>,
    /// Findings not tied to any conflicted entity.
    #[serde(default)]
    pub findings: Vec<PacketFinding>,
    /// What [`trim`] dropped to fit the size budget.
    #[serde(default)]
    pub trimmed: Trimmed,
}

/// Both sides' commit subjects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub ours: Option<String>,
    pub theirs: Option<String>,
}

/// One conflicted entity (or, with `entity: None`, conflicting lines that
/// belong to no entity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityConflict {
    /// Entity name (`add`, `Class.method`); `None` for loose lines.
    pub entity: Option<String>,
    /// `function`, `class`, `method`, `type`, `constant`, `import`,
    /// `statement`, or
    /// `lines` for loose lines.
    pub kind: String,
    /// 1-based lines of the merged file where this entry's conflict blocks
    /// open (their `<<<<<<<` markers).
    pub lines: Vec<usize>,
    /// The entity in base, ours and theirs (`None`: absent on that side).
    /// For loose lines, and for a version that does not parse: the
    /// blocks' own sides (base only in diff3 style).
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    /// Entities in the file that use this entity's name.
    #[serde(default)]
    pub callers: Vec<Caller>,
    /// Semantic-check findings about this entity.
    #[serde(default)]
    pub findings: Vec<PacketFinding>,
}

/// An entity that calls (uses the name of) a conflicted entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    pub name: String,
    pub kind: String,
    /// Its text in ours (theirs, if only theirs' text uses the name).
    pub text: String,
}

/// A [`Finding`], in a form that round-trips through JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketFinding {
    pub kind: String,
    pub symbol: String,
    pub side: Option<String>,
    pub message: String,
}

impl From<&Finding> for PacketFinding {
    fn from(f: &Finding) -> Self {
        let side = f.side.map(|s| {
            match s {
                checks::MergeSide::Ours => "ours",
                checks::MergeSide::Theirs => "theirs",
            }
            .to_owned()
        });
        Self {
            kind: f.kind.label().to_owned(),
            symbol: f.symbol.clone(),
            side,
            message: f.message.clone(),
        }
    }
}

/// How many callers and findings [`trim`] dropped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trimmed {
    pub callers: usize,
    pub findings: usize,
}

/// The inputs of [`build`].
#[derive(Debug, Clone, Copy)]
pub struct PacketInput<'a> {
    /// Repository-relative path; picks the language.
    pub path: &'a str,
    pub base: &'a str,
    pub ours: &'a str,
    pub theirs: &'a str,
    /// The merge result, with its conflict markers.
    pub merged: &'a str,
    /// Marker length used in `merged` (0 means the default 7).
    pub marker_size: usize,
}

/// Build the packet for a conflicted merge. `merged` without conflict
/// blocks gives a packet with no entries.
pub fn build(input: &PacketInput, intent: Intent) -> Packet {
    let size = marker_len(input.marker_size);
    let mut blocks = conflict_blocks(input.merged, size);
    for b in &mut blocks {
        drop_added_eol(&mut b.ours, input.ours);
        drop_added_eol(&mut b.theirs, input.theirs);
        if let Some(base) = &mut b.base {
            drop_added_eol(base, input.base);
        }
    }
    let lang = Language::from_path(Path::new(input.path));
    let parsed = lang.and_then(|lang| Parsed::new(lang, input));
    let mut conflicts = Vec::new();
    let mut findings = Vec::new();
    match &parsed {
        Some(p) => p.attribute(&blocks, &mut conflicts),
        None => conflicts.extend(blocks.iter().map(loose)),
    }
    if let (Some(lang), Some(p)) = (lang, &parsed) {
        p.add_callers(&mut conflicts);
        // The checks parse every version, so with one unparsed they have
        // nothing to say: skip their cost.
        if p.parsed.iter().all(|&ok| ok) {
            let all = file_findings(lang, input, &blocks);
            attach_findings(all, &mut conflicts, &mut findings);
        }
    }
    Packet {
        version: VERSION,
        path: input.path.to_owned(),
        language: parsed.as_ref().and(lang).map(|l| l.name().to_owned()),
        marker_size: size,
        intent,
        conflicts,
        findings,
        trimmed: Trimmed::default(),
    }
}

/// The packet as JSON, as written to disk.
pub fn to_json(packet: &Packet) -> String {
    let mut s = serde_json::to_string_pretty(packet).unwrap_or_default();
    s.push('\n');
    s
}

/// Drop callers (last ones first), then findings (last ones first), until
/// [`to_json`] of the packet fits `max_bytes`. Entity texts are never cut,
/// so a packet whose texts alone exceed the budget stays over it.
///
/// Drops as few entries as possible: the result is the same as dropping
/// one entry at a time and re-measuring after each, but the number of drops
/// is found by binary search, so a packet with `n` callers and findings is
/// serialized `O(log n)` times instead of `n` times.
pub fn trim(packet: &mut Packet, max_bytes: usize) {
    trim_measured(packet, max_bytes, |p| to_json(p).len());
}

/// [`trim`] with the size function given, so tests can count the calls.
///
/// The search relies on `measure` shrinking as more entries are dropped.
/// For [`to_json`] it does: each dropped caller or finding removes at least
/// its braces and field names, far more than the one byte a `trimmed`
/// counter can grow by.
fn trim_measured(packet: &mut Packet, max_bytes: usize, mut measure: impl FnMut(&Packet) -> usize) {
    if measure(packet) <= max_bytes {
        return;
    }
    let total = droppable(packet);
    // Invariant: dropping `lo` entries does not fit; dropping `hi` fits, or
    // `hi` is everything there is to drop. Each probe measures the real
    // pretty JSON: an estimate from compact JSON undercounts it.
    let (mut lo, mut hi) = (0, total);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        let mut probe = packet.clone();
        drop_entries(&mut probe, mid);
        if measure(&probe) <= max_bytes {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    drop_entries(packet, hi);
}

/// How many callers and findings [`trim`] could drop.
fn droppable(p: &Packet) -> usize {
    p.findings.len()
        + p.conflicts
            .iter()
            .map(|c| c.callers.len() + c.findings.len())
            .sum::<usize>()
}

/// Drop the first `n` entries of [`trim`]'s order: callers of the last
/// conflict first (last caller first), then file-level findings (last
/// first), then each conflict's findings from the last conflict back.
fn drop_entries(p: &mut Packet, mut n: usize) {
    for c in p.conflicts.iter_mut().rev() {
        n -= drop_tail(&mut c.callers, n, &mut p.trimmed.callers);
    }
    n -= drop_tail(&mut p.findings, n, &mut p.trimmed.findings);
    for c in p.conflicts.iter_mut().rev() {
        n -= drop_tail(&mut c.findings, n, &mut p.trimmed.findings);
    }
}

/// Remove up to `n` items from the end of `v`, add the count to `counter`
/// and return it.
fn drop_tail<T>(v: &mut Vec<T>, n: usize, counter: &mut usize) -> usize {
    let k = n.min(v.len());
    v.truncate(v.len() - k);
    *counter = counter.saturating_add(k);
    k
}

/// Name each conflict's entity and the packet in its opening marker:
/// `<<<<<<< ours` becomes `<<<<<<< ours (yonk: add, .git/yonk/conflicts/a.py.json)`.
/// Only marker lines change, never the code between them.
pub fn annotate_markers(merged: &str, packet: &Packet, packet_path: &str) -> String {
    annotate(merged, packet, packet_path, false)
}

/// [`annotate_markers`] for the blocks tied to an entity only: a block in
/// loose top-level lines (no entity) keeps exactly the marker `git merge`
/// writes. Reads `packet` in place, so the merge driver annotates the
/// packet it then writes without copying it.
pub fn annotate_entity_markers(merged: &str, packet: &Packet, packet_path: &str) -> String {
    annotate(merged, packet, packet_path, true)
}

/// The markers of `packet`'s conflicts named, all of them or, with
/// `named_only`, those tied to an entity.
fn annotate(merged: &str, packet: &Packet, packet_path: &str, named_only: bool) -> String {
    let mut names: Vec<(usize, Option<&str>)> = packet
        .conflicts
        .iter()
        .filter(|c| !named_only || c.entity.is_some())
        .flat_map(|c| c.lines.iter().map(move |&l| (l, c.entity.as_deref())))
        .collect();
    names.sort_unstable_by_key(|&(l, _)| l);
    let size = marker_len(packet.marker_size);
    let mut out = String::with_capacity(merged.len() + names.len() * 64);
    let mut next = names.iter().peekable();
    for (i, line) in merged.split_inclusive('\n').enumerate() {
        let lineno = i + 1;
        if next.peek().is_some_and(|&&(l, _)| l == lineno) && is_marker(line, '<', size) {
            let name = next.next().and_then(|&(_, n)| n);
            let (body, eol) = split_eol(line);
            out.push_str(body);
            out.push_str(" (yonk: ");
            if let Some(name) = name {
                out.push_str(name);
                out.push_str(", ");
            }
            out.push_str(packet_path);
            out.push(')');
            out.push_str(eol);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Whether `text` no longer holds conflict markers of length `marker_size`
/// (an opening or a closing marker): the file is resolved and its packet
/// can go.
pub fn is_resolved(text: &str, marker_size: usize) -> bool {
    let size = marker_len(marker_size);
    !text
        .split_inclusive('\n')
        .any(|l| is_marker(l, '<', size) || is_marker(l, '>', size))
}

/// Where the packet of repo path `path` lives under `git_dir`:
/// `<git_dir>/yonk/conflicts/<path>.json`. `None` for a path that is
/// absolute, empty or climbs out with `..`.
pub fn packet_file(git_dir: &Path, path: &str) -> Option<PathBuf> {
    let rel = Path::new(path);
    let mut out = git_dir.join(DIR);
    let mut any = false;
    for c in rel.components() {
        match c {
            Component::Normal(s) => {
                out.push(s);
                any = true;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    if !any {
        return None;
    }
    let mut name = out.file_name()?.to_os_string();
    name.push(".json");
    out.set_file_name(name);
    Some(out)
}

/// Every packet file under `git_dir`, sorted by path. Missing directory:
/// none.
pub fn packet_files(git_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![git_dir.join(DIR)];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "json") => out.push(p),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// Remove `file` and the directories under `<git_dir>/yonk/conflicts` it
/// leaves empty.
pub fn remove_packet(git_dir: &Path, file: &Path) -> std::io::Result<()> {
    std::fs::remove_file(file)?;
    let root = git_dir.join(DIR);
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(&root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(())
}

/// Marker length as the line merge writes it.
fn marker_len(size: usize) -> usize {
    match size {
        0 => crate::line::DEFAULT_MARKER_SIZE,
        n => n.min(crate::line::MAX_MARKER_SIZE),
    }
}

/// `line` without its line ending, and the ending.
fn split_eol(line: &str) -> (&str, &str) {
    let body = line.trim_end_matches(['\n', '\r']);
    (body, &line[body.len()..])
}

/// Whether `line` is a conflict marker of `ch` repeated exactly `size`
/// times, then the end of the line or a space and a label.
fn is_marker(line: &str, ch: char, size: usize) -> bool {
    let (body, _) = split_eol(line);
    let b = body.as_bytes();
    b.len() >= size
        && b[..size].iter().all(|&c| c == ch as u8)
        && (b.len() == size || (ch != '=' && b[size] == b' '))
}

/// One conflict block of the merged text.
#[derive(Debug, Clone, Default)]
struct Block {
    /// 1-based line of its opening marker.
    line: usize,
    ours: String,
    base: Option<String>,
    theirs: String,
}

/// The conflict blocks of `merged`, in order. An unterminated block is
/// dropped.
fn conflict_blocks(merged: &str, size: usize) -> Vec<Block> {
    enum State {
        Out,
        Ours,
        Base,
        Theirs,
    }
    let mut out = Vec::new();
    let mut state = State::Out;
    let mut cur = Block::default();
    for (i, line) in merged.split_inclusive('\n').enumerate() {
        state = match state {
            State::Out if is_marker(line, '<', size) => {
                cur = Block {
                    line: i + 1,
                    ..Block::default()
                };
                State::Ours
            }
            State::Out => State::Out,
            State::Ours | State::Base if is_marker(line, '=', size) => State::Theirs,
            State::Ours if is_marker(line, '|', size) => {
                cur.base = Some(String::new());
                State::Base
            }
            State::Ours => {
                cur.ours.push_str(line);
                State::Ours
            }
            State::Base => {
                if let Some(b) = &mut cur.base {
                    b.push_str(line);
                }
                State::Base
            }
            State::Theirs if is_marker(line, '>', size) => {
                out.push(std::mem::take(&mut cur));
                State::Out
            }
            State::Theirs => {
                cur.theirs.push_str(line);
                State::Theirs
            }
        };
    }
    out
}

/// Remove the line ending the merge added to a block's side whose `version`
/// ends without one (so that the next marker starts its own line): the
/// packet holds each side's exact code.
fn drop_added_eol(text: &mut String, version: &str) {
    if text.is_empty() || version.ends_with('\n') || version.contains(text.as_str()) {
        return;
    }
    let exact = ["\n", "\r\n"]
        .into_iter()
        .filter_map(|eol| text.strip_suffix(eol))
        .find(|t| version.contains(t))
        .map(str::len);
    if let Some(len) = exact {
        text.truncate(len);
    }
}

/// The merged text with every block replaced by one side.
fn resolve_side(merged: &str, size: usize, theirs: bool) -> String {
    let mut out = String::with_capacity(merged.len());
    // 0: outside, 1: ours, 2: base, 3: theirs.
    let mut state = 0;
    for line in merged.split_inclusive('\n') {
        state = match state {
            0 if is_marker(line, '<', size) => 1,
            1 | 2 if is_marker(line, '=', size) => 3,
            1 if is_marker(line, '|', size) => 2,
            3 if is_marker(line, '>', size) => 0,
            s => {
                if s == 0 || (s == 1 && !theirs) || (s == 3 && theirs) {
                    out.push_str(line);
                }
                s
            }
        };
    }
    out
}

/// A block that belongs to no entity.
fn loose(b: &Block) -> EntityConflict {
    EntityConflict {
        entity: None,
        kind: "lines".to_owned(),
        lines: vec![b.line],
        base: b.base.clone(),
        ours: Some(b.ours.clone()),
        theirs: Some(b.theirs.clone()),
        callers: Vec::new(),
        findings: Vec::new(),
    }
}

fn kind_name(k: EntityKind) -> &'static str {
    match k {
        EntityKind::Function => "function",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "constant",
        EntityKind::Import => "import",
        EntityKind::Statement => "statement",
        EntityKind::Interstitial => "lines",
    }
}

/// The three versions, parsed into entities and matched. A version that
/// does not parse has no entities (bead yonk-lyo6).
struct Parsed<'a> {
    src: [&'a str; 3],
    /// Whether each version (base, ours, theirs) parsed.
    parsed: [bool; 3],
    entities: [Vec<Entity>; 3],
    changes: Vec<EntityChange>,
}

impl<'a> Parsed<'a> {
    /// `None` when no version parses (or one is too big to check).
    fn new(lang: Language, input: &PacketInput<'a>) -> Option<Self> {
        let src = [input.base, input.ours, input.theirs];
        if src.iter().any(|s| s.len() > checks::MAX_FILE_BYTES) {
            return None;
        }
        let parse = |s: &str| parse_entities(lang, s).ok();
        let [b, o, t] = [parse(src[0]), parse(src[1]), parse(src[2])];
        let parsed = [b.is_some(), o.is_some(), t.is_some()];
        if !parsed.iter().any(|&ok| ok) {
            return None;
        }
        let entities = [
            b.unwrap_or_default(),
            o.unwrap_or_default(),
            t.unwrap_or_default(),
        ];
        let changes = match_entities_with(
            &entities[0],
            &entities[1],
            &entities[2],
            Sources {
                base: src[0],
                ours: src[1],
                theirs: src[2],
            },
            &MatchOptions::for_language(lang),
        )
        .into_iter()
        .filter(|c| c.kind != EntityKind::Interstitial)
        .collect();
        Some(Self {
            src,
            parsed,
            entities,
            changes,
        })
    }

    /// Text of entity `idx` in version `v` (0 base, 1 ours, 2 theirs).
    fn text(&self, v: usize, idx: Option<usize>) -> Option<&'a str> {
        let e = self.entities[v].get(idx?)?;
        self.src[v].get(e.span.clone())
    }

    fn texts(&self, c: &EntityChange) -> [Option<&'a str>; 3] {
        [
            self.text(0, c.base),
            self.text(1, c.ours.index),
            self.text(2, c.theirs.index),
        ]
    }

    /// Tie each block to an entity (see the module docs) and group them.
    fn attribute(&self, blocks: &[Block], out: &mut Vec<EntityConflict>) {
        // Per change: the entry index in `out`, once it has one.
        let mut entry: Vec<Option<usize>> = vec![None; self.changes.len()];
        // Per change: where the blocks already tied to it end, in its
        // trimmed ours and theirs text.
        let mut taken = vec![[0; 2]; self.changes.len()];
        let mut last = 0;
        for b in blocks {
            let Some(ci) = self.entity_for(b, last, &taken) else {
                out.push(loose(b));
                continue;
            };
            last = ci;
            let [_, ours, theirs] = self.texts(&self.changes[ci]);
            for (end, (text, side)) in taken[ci]
                .iter_mut()
                .zip([(ours, &b.ours), (theirs, &b.theirs)])
            {
                *end = place(text, side, *end).unwrap_or(*end);
            }
            match entry[ci] {
                Some(e) => {
                    out[e].lines.push(b.line);
                    self.add_unparsed_sides(b, &mut out[e]);
                }
                None => {
                    let c = &self.changes[ci];
                    let [base, ours, theirs] = self.texts(c);
                    entry[ci] = Some(out.len());
                    let mut e = EntityConflict {
                        entity: Some(c.name.clone()),
                        kind: kind_name(c.kind).to_owned(),
                        lines: vec![b.line],
                        base: base.map(str::to_owned),
                        ours: ours.map(str::to_owned),
                        theirs: theirs.map(str::to_owned),
                        callers: Vec::new(),
                        findings: Vec::new(),
                    };
                    self.add_unparsed_sides(b, &mut e);
                    out.push(e);
                }
            }
        }
    }

    /// For each version that does not parse, append block `b`'s side of
    /// it to the entry's text of that version: it has no entity text, and
    /// `None` would claim the entity is absent there. Base is the block's
    /// only in diff3 style.
    fn add_unparsed_sides(&self, b: &Block, e: &mut EntityConflict) {
        let sides = [b.base.as_deref(), Some(b.ours.as_str()), Some(&b.theirs)];
        let texts = [&mut e.base, &mut e.ours, &mut e.theirs];
        for ((text, side), ok) in texts.into_iter().zip(sides).zip(self.parsed) {
            if let (false, Some(side)) = (ok, side) {
                text.get_or_insert_with(String::new).push_str(side);
            }
        }
    }

    /// The change block `b` belongs to: one that holds both its sides
    /// before one that holds a single side, then one that still has room for
    /// it, then one both sides changed, then at or after `last`, then
    /// earliest.
    ///
    /// An entity has room for a block while each side of the block that it
    /// holds also occurs after the blocks already tied to it (`taken`: where
    /// they end). An entity's blocks come in the order of its text, so equal
    /// or overlapping blocks in two entities go one to each, instead of both
    /// to the first.
    fn entity_for(&self, b: &Block, last: usize, taken: &[[usize; 2]]) -> Option<usize> {
        self.changes
            .iter()
            .enumerate()
            .filter(|(_, c)| c.ours.change.is_changed() || c.theirs.change.is_changed())
            .filter_map(|(i, c)| {
                let [_, o, t] = self.texts(c);
                let (in_ours, in_theirs) = (overlaps(o, &b.ours), overlaps(t, &b.theirs));
                if !in_ours && !in_theirs {
                    return None;
                }
                let [ours_end, theirs_end] = taken[i];
                let full = (in_ours && place(o, &b.ours, ours_end).is_none())
                    || (in_theirs && place(t, &b.theirs, theirs_end).is_none());
                // A side it does not hold is evidence against it.
                let missing = usize::from(!in_ours) + usize::from(!in_theirs);
                let both = c.ours.change.is_changed() && c.theirs.change.is_changed();
                Some((missing, full, !both, i < last, i))
            })
            .min()
            .map(|(.., i)| i)
    }

    /// Fill each entity entry's callers: the other named entities whose ours
    /// text, or else theirs text, uses the entity's name.
    fn add_callers(&self, conflicts: &mut [EntityConflict]) {
        for c in conflicts.iter_mut() {
            let Some(name) = c.entity.as_deref() else {
                continue;
            };
            let Some(ident) = simple_name(name) else {
                continue;
            };
            for ch in &self.changes {
                if ch.name == name || matches!(ch.kind, EntityKind::Import) {
                    continue;
                }
                // Ours first; theirs when only theirs still uses the name
                // (ours renamed it, or lacks the entity).
                let text = [self.text(1, ch.ours.index), self.text(2, ch.theirs.index)]
                    .into_iter()
                    .flatten()
                    .find(|t| uses(t, ident));
                if let Some(text) = text {
                    c.callers.push(Caller {
                        name: ch.name.clone(),
                        kind: kind_name(ch.kind).to_owned(),
                        text: text.to_owned(),
                    });
                }
            }
        }
    }
}

/// The fewest non-whitespace characters an overlap needs to tie a block to
/// an entity. Kept small: sides like `a = 10` must still attribute.
const MIN_OVERLAP_CHARS: usize = 3;

/// Whether trimmed `s` is enough text to tie a block by: at least one
/// identifier character and `MIN_OVERLAP_CHARS` non-whitespace characters.
fn substantive(s: &str) -> bool {
    s.chars().any(is_ident_char)
        && s.chars().filter(|c| !c.is_whitespace()).count() >= MIN_OVERLAP_CHARS
}

/// Whether one side of a block and that side of an entity overlap: one
/// holds the other, ignoring surrounding blank space, and the shared text
/// is `substantive`. An empty side never overlaps.
fn overlaps(entity: Option<&str>, side: &str) -> bool {
    let (Some(e), s) = (entity.map(str::trim), side.trim()) else {
        return false;
    };
    if e.is_empty() || s.is_empty() {
        return false;
    }
    let inner = if e.contains(s) {
        s
    } else if s.contains(e) {
        e
    } else {
        return false;
    };
    substantive(inner)
}

/// Where a block's `side` ends in the entity's trimmed text, at its first
/// copy at or after byte `from`. A side that holds the whole entity takes
/// all of it, so only from its start. `None` when it has no such place, or
/// they don't overlap.
fn place(entity: Option<&str>, side: &str, from: usize) -> Option<usize> {
    if !overlaps(entity, side) {
        return None;
    }
    let (e, s) = (entity?.trim(), side.trim());
    if e.contains(s) {
        return Some(from + e.get(from..)?.find(s)? + s.len());
    }
    (from == 0).then_some(e.len())
}

/// The identifier an entity name binds: `Class.method` -> `method`,
/// `f#2` -> `f`, `Class.get x` -> `x`.
fn simple_name(name: &str) -> Option<&str> {
    let name = match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    };
    let last = name.rsplit('.').next().unwrap_or(name);
    let last = last
        .strip_prefix("get ")
        .or_else(|| last.strip_prefix("set "))
        .unwrap_or(last);
    let ok = !last.is_empty() && last.chars().all(is_ident_char);
    ok.then_some(last)
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether `text` holds `ident` as a whole identifier.
fn uses(text: &str, ident: &str) -> bool {
    text.match_indices(ident).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + ident.len()..].chars().next();
        !before.is_some_and(is_ident_char) && !after.is_some_and(is_ident_char)
    })
}

/// Semantic-check findings for the file, with the merged text resolved to
/// ours and to theirs in turn (the checks skip text with markers).
fn file_findings(lang: Language, input: &PacketInput, blocks: &[Block]) -> Vec<Finding> {
    if blocks.is_empty() {
        return Vec::new();
    }
    let size = marker_len(input.marker_size);
    let mut all = Vec::new();
    for theirs in [false, true] {
        let merged = resolve_side(input.merged, size, theirs);
        all.extend(checks::check(
            lang,
            input.base,
            input.ours,
            input.theirs,
            &merged,
        ));
    }
    all.sort();
    all.dedup();
    all
}

/// Give each finding to the entities it is about; the rest stay file-level.
fn attach_findings(
    all: Vec<Finding>,
    conflicts: &mut [EntityConflict],
    file_level: &mut Vec<PacketFinding>,
) {
    for f in &all {
        let mut attached = false;
        for c in conflicts.iter_mut() {
            let Some(name) = c.entity.as_deref() else {
                continue;
            };
            let about = f.symbol == name
                || simple_name(name) == Some(f.symbol.as_str())
                || (f.kind == checks::FindingKind::BrokenReference
                    && [&c.base, &c.ours, &c.theirs]
                        .iter()
                        .any(|t| t.as_deref().is_some_and(|t| uses(t, &f.symbol))));
            if about {
                c.findings.push(f.into());
                attached = true;
            }
        }
        if !attached {
            file_level.push(f.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{self, ConflictStyle};
    use crate::merge::merge_files_report;
    use crate::MergeOptions;

    /// Merge with the given style and marker size, then build the packet.
    fn packet_for(
        path: &str,
        b: &str,
        o: &str,
        t: &str,
        style: ConflictStyle,
        size: usize,
    ) -> (String, Packet) {
        let opts = MergeOptions {
            line: line::MergeOptions {
                style,
                marker_size: size,
                ..line::MergeOptions::default()
            },
            ..MergeOptions::default()
        };
        let r = merge_files_report(Path::new(path), b, o, t, &opts).unwrap();
        let merged = r.outcome.text().to_owned();
        assert!(r.outcome.conflicts() > 0, "{merged}");
        let input = PacketInput {
            path,
            base: b,
            ours: o,
            theirs: t,
            merged: &merged,
            marker_size: size,
        };
        let p = build(&input, Intent::default());
        (merged, p)
    }

    const PY_BASE: &str = "def f(x):\n    a = 1\n    b = 2\n    c = 3\n    e = 5\n    k = 6\n    l = 7\n    d = 4\n    return a\n\n\ndef g():\n    return f(1)\n\n\ndef h():\n    return f(2) + g()\n";

    fn py_sides() -> (String, String) {
        let o = PY_BASE
            .replace("a = 1", "a = 10")
            .replace("d = 4", "d = 40");
        let t = PY_BASE
            .replace("a = 1", "a = 11")
            .replace("d = 4", "d = 41");
        (o, t)
    }

    #[test]
    fn blocks_of_one_entity_share_an_entry() {
        let (o, t) = py_sides();
        let (_, p) = packet_for("m.py", PY_BASE, &o, &t, ConflictStyle::Merge, 0);
        assert_eq!(p.conflicts.len(), 1, "{p:#?}");
        let c = &p.conflicts[0];
        assert_eq!(c.entity.as_deref(), Some("f"));
        assert_eq!(c.lines.len(), 2);
        let callers: Vec<_> = c.callers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(callers, ["g", "h"]);
    }

    #[test]
    fn identical_blocks_in_two_entities_get_their_own_names() {
        let b = "def f(x):\n    a = 1\n    return x\n\n\ndef g(x):\n    a = 1\n    return x\n\n\ndef h(x):\n    a = 1\n    return x\n";
        let o = b.replace("return x\n", "return x + 1\n");
        let t = b.replace("return x\n", "return x + 2\n");
        let (merged, p) = packet_for("d.py", b, &o, &t, ConflictStyle::Merge, 0);
        let names: Vec<_> = p.conflicts.iter().map(|c| c.entity.as_deref()).collect();
        assert_eq!(names, [Some("f"), Some("g"), Some("h")], "{merged}");
        let lines: Vec<_> = p.conflicts.iter().map(|c| c.lines.len()).collect();
        assert_eq!(lines, [1, 1, 1]);
        let a = annotate_markers(&merged, &p, "P.json");
        let tags: Vec<_> = a.lines().filter(|l| l.starts_with("<<<<<<<")).collect();
        assert_eq!(
            tags,
            [
                "<<<<<<< ours (yonk: f, P.json)",
                "<<<<<<< ours (yonk: g, P.json)",
                "<<<<<<< ours (yonk: h, P.json)",
            ]
        );
    }

    #[test]
    fn identical_blocks_within_one_entity_stay_together() {
        // f holds the changed line twice and g once. Apart, f's two copies
        // are two blocks of f; close together they are one block of f. g's
        // block is g's either way.
        let gap = |n: usize| {
            let mid: String = (0..n).map(|k| format!("    q{k} = {k}\n")).collect();
            format!(
                "def f(x):\n    y = 0\n    a = 1\n{mid}    a = 1\n    return y\n\n\ndef g(x):\n    a = 1\n    return x\n"
            )
        };
        for (n, f_blocks) in [(6, 2), (3, 1)] {
            let b = gap(n);
            let o = b.replace("a = 1", "a = 10");
            let t = b.replace("a = 1", "a = 11");
            let (merged, p) = packet_for("e.py", &b, &o, &t, ConflictStyle::Merge, 0);
            let got: Vec<_> = p
                .conflicts
                .iter()
                .map(|c| (c.entity.as_deref(), c.lines.len()))
                .collect();
            assert_eq!(got, [(Some("f"), f_blocks), (Some("g"), 1)], "{merged}");
        }
    }

    /// Bead yonk-u9e3g: theirs' side of `g`'s block is also in `f`, but
    /// ours' side is only in `g`.
    #[test]
    fn a_block_goes_to_the_entity_that_holds_both_its_sides() {
        let b = "def f(x):\n    a = 1\n    b = 1\n    return x\n\n\ndef g(x):\n    a = 1\n    b = 1\n    return x\n";
        let o = b
            .replace("b = 1", "b = 10")
            .replace("def g(x):\n    a = 1", "def g(x):\n    a = 10");
        let t = b.replace("b = 1", "b = 11");
        for style in [ConflictStyle::Merge, ConflictStyle::Diff3] {
            let (merged, p) = packet_for("both.py", b, &o, &t, style, 0);
            let names: Vec<_> = p.conflicts.iter().map(|c| c.entity.as_deref()).collect();
            assert_eq!(names, [Some("f"), Some("g")], "{style:?}\n{merged}");
        }
    }

    /// Bead yonk-u9e3g: only one version ends in a newline, so the last
    /// function's block also holds its last lines and is no copy of the
    /// block already tied to `f`.
    #[test]
    fn overlapping_blocks_in_two_entities_get_their_own_names() {
        let body = |vals: [u8; 3]| {
            let [a, b, c] = vals;
            format!("    a = {a}\n    b = {b}\n    c = {c}\n    return h()\n")
        };
        let file =
            |f: [u8; 3], g: [u8; 3]| format!("def f():\n{}\n\ndef g():\n{}", body(f), body(g));
        // [base, ours, theirs] of `f`, then of `g`.
        let same = [[1, 1, 1], [1, 1, 2], [1, 1, 3]];
        let cases = [
            // `g`'s block: `c`, `return`, or the same as `f`'s.
            ("longer", same, same),
            // `f`'s block: `b`, `c`. `g`'s: `c`, `return`.
            ("partial", [[1, 1, 1], [1, 2, 2], [1, 3, 3]], same),
        ];
        for (what, f, g) in cases {
            for style in [ConflictStyle::Merge, ConflictStyle::Diff3] {
                for newlines in 0..8 {
                    let [b, o, t] = [0, 1, 2].map(|v| {
                        let mut s = file(f[v], g[v]);
                        if newlines & (1 << v) == 0 {
                            s.pop();
                        }
                        s
                    });
                    let (merged, p) = packet_for("n.py", &b, &o, &t, style, 0);
                    let got: Vec<_> = p
                        .conflicts
                        .iter()
                        .map(|c| (c.entity.as_deref(), c.lines.len()))
                        .collect();
                    let want = [(Some("f"), 1), (Some("g"), 1)];
                    assert_eq!(got, want, "{what} {style:?} {newlines}\n{merged}");
                }
            }
        }
    }

    #[test]
    fn place_finds_the_next_copy_of_a_side() {
        for (entity, side, from, want) in [
            (Some("a\nxyz\nb\nxyz\n"), "xyz\n", 0, Some(5)),
            (Some("a\nxyz\nb\nxyz\n"), "xyz\n", 5, Some(11)),
            (Some("a\nxyz\nb\nxyz\n"), "xyz\n", 11, None),
            // Overlaps what is taken.
            (Some("a\nxyz\nend\n"), "xyz\nend\n", 5, None),
            // The side holds the whole entity.
            (Some("xyz"), "  xyz\ny\n", 0, Some(3)),
            (Some("xyz"), "  xyz\ny\n", 3, None),
            (Some("a\n}\n"), "}\n", 0, None),
            (Some("f()\n}\n"), "  })\n", 0, None),
            (Some("x"), "x = 1\n", 0, None),
            (Some("a = 10\n"), "a = 10\n", 0, Some(6)),
            (Some("a\n"), "x\n", 0, None),
            (None, "x\n", 0, None),
            (Some("a\n"), "\n", 0, None),
        ] {
            assert_eq!(
                place(entity, side, from),
                want,
                "{entity:?} {side:?} {from}"
            );
        }
    }

    #[test]
    fn substantive_needs_an_identifier_and_min_chars() {
        for (s, want) in [
            ("}", false),
            ("});", false),
            (")", false),
            ("]", false),
            ("x", false),
            ("ab", false),
            ("a = 1", true),
            ("return", true),
            ("foo()", true),
        ] {
            assert_eq!(substantive(s), want, "{s:?}");
        }
    }

    const TS_BASE: &str = "function f() {\n  x = 1;\n}\n\nfunction g() {\n  y = 2;\n}\n";
    const TS_OURS: &str = "function f() {\n  x = 10;\n}\n\nfunction g() {\n  y = 2;\n}\n";
    const TS_THEIRS: &str = "function f() {\n  x = 11;\n}\n\nfunction g() {\n  y = 22;\n}\n";

    fn ts_attribute(b: Block) -> Vec<EntityConflict> {
        let input = PacketInput {
            path: "a.ts",
            base: TS_BASE,
            ours: TS_OURS,
            theirs: TS_THEIRS,
            merged: "",
            marker_size: 7,
        };
        let parsed = Parsed::new(Language::TypeScript, &input).expect("parses");
        let mut out = Vec::new();
        parsed.attribute(&[b], &mut out);
        out
    }

    #[test]
    fn tiny_side_does_not_tie_a_block_to_the_wrong_entity() {
        let out = ts_attribute(Block {
            line: 1,
            ours: "}\n".into(),
            base: None,
            theirs: "  y = 22;\n}\n".into(),
        });
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].entity.as_deref(), Some("g"));
    }

    #[test]
    fn two_weak_sides_become_loose_lines() {
        let out = ts_attribute(Block {
            line: 3,
            ours: "}\n".into(),
            base: None,
            theirs: "});\n".into(),
        });
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].entity, None);
        assert_eq!(out[0].kind, "lines");
        assert_eq!(out[0].lines, vec![3]);
        assert_eq!(out[0].ours.as_deref(), Some("}\n"));
    }

    /// The opening-marker tags of `merged` annotated with `p`.
    fn tags(merged: &str, p: &Packet) -> Vec<String> {
        annotate_markers(merged, p, "P.json")
            .lines()
            .filter(|l| l.starts_with("<<<<<<<"))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn deletion_conflict_with_empty_ours_is_tied_by_theirs() {
        // Ours deletes a line that theirs changes, so each block's ours side
        // is empty and only theirs can name the entity. One case per
        // layout: the line in one function, identical lines in three
        // functions (one block each, not all three on `f`), and in both
        // conflict styles.
        let one = "def f(x):\n    y = 0\n    a = 1\n    return y\n\n\ndef g(x):\n    return x\n";
        let three = "def f(x):\n    a = 1\n    return x\n\n\ndef g(x):\n    a = 1\n    return x\n\n\ndef h(x):\n    a = 1\n    return x\n";
        for style in [ConflictStyle::Merge, ConflictStyle::Diff3] {
            for (b, want) in [(one, &["f"][..]), (three, &["f", "g", "h"][..])] {
                let o = b.replace("    a = 1\n", "");
                let t = b.replace("a = 1", "a = 11");
                let (merged, p) = packet_for("del.py", b, &o, &t, style, 0);
                let blocks = conflict_blocks(&merged, marker_len(0));
                assert!(blocks.iter().all(|x| x.ours.is_empty()), "{merged}");
                let got: Vec<_> = p
                    .conflicts
                    .iter()
                    .map(|c| (c.entity.as_deref(), c.lines.len()))
                    .collect();
                let expect: Vec<_> = want.iter().map(|n| (Some(*n), 1)).collect();
                assert_eq!(got, expect, "{style:?}\n{merged}");
                // The entries carry the entity's own texts: ours without
                // the line, theirs with the change.
                for c in &p.conflicts {
                    let ours = c.ours.as_deref().unwrap_or_default();
                    let theirs = c.theirs.as_deref().unwrap_or_default();
                    assert!(!ours.contains("a = 1"), "{ours}");
                    assert!(theirs.contains("a = 11"), "{theirs}");
                }
                let expect: Vec<_> = want
                    .iter()
                    .map(|n| format!("<<<<<<< ours (yonk: {n}, P.json)"))
                    .collect();
                assert_eq!(tags(&merged, &p), expect, "{style:?}\n{merged}");
            }
        }
    }

    #[test]
    fn deleted_function_against_an_edit_is_tied_to_that_function() {
        // Ours deletes g outright while theirs edits it: the block's ours
        // side is empty (or g is gone from ours entirely), yet the packet
        // still names g and keeps theirs' text of it, not f's or h's.
        let b = "def f(x):\n    return x\n\n\ndef g(x):\n    a = 1\n    return x\n\n\ndef h(x):\n    return x\n";
        let o = b.replace("def g(x):\n    a = 1\n    return x\n\n\n", "");
        let t = b.replace("a = 1", "a = 11");
        for style in [ConflictStyle::Merge, ConflictStyle::Diff3] {
            let (merged, p) = packet_for("gone.py", b, &o, &t, style, 0);
            let blocks = conflict_blocks(&merged, marker_len(0));
            assert!(blocks.iter().all(|x| x.ours.trim().is_empty()), "{merged}");
            let names: Vec<_> = p.conflicts.iter().map(|c| c.entity.as_deref()).collect();
            assert_eq!(names, [Some("g")], "{style:?}\n{merged}\n{p:#?}");
            let c = &p.conflicts[0];
            assert!(c.theirs.as_deref().unwrap_or_default().contains("a = 11"));
            assert!(!c.ours.as_deref().unwrap_or_default().contains("a = 1"));
            assert_eq!(tags(&merged, &p).len(), 1, "{merged}");
        }
    }

    /// Bead yonk-lyo6: a version that does not parse (the merge fell back
    /// to the line merge for a `ParseError`) no longer leaves every block
    /// unnamed: blocks are tied to the entities of the versions that parse.
    /// The unparsed version's text is its side of the blocks, not `None`.
    #[test]
    fn blocks_are_named_from_the_versions_that_parse() {
        use crate::merge::{FallbackReason, MergeStrategy};
        let cases = [
            ("merge", ConflictStyle::Merge),
            ("diff3", ConflictStyle::Diff3),
        ];
        for (name, style) in cases {
            // Ours breaks the syntax in `f` and changes `g`; theirs changes
            // both in place.
            let o = PY_BASE
                .replace("b = 2", "b = (20")
                .replace("return f(1)", "return f(10)");
            let t = PY_BASE
                .replace("b = 2", "b = 21")
                .replace("return f(1)", "return f(11)");
            let opts = MergeOptions {
                line: line::MergeOptions {
                    style,
                    ..line::MergeOptions::default()
                },
                ..MergeOptions::default()
            };
            let r = merge_files_report(Path::new("m.py"), PY_BASE, &o, &t, &opts).unwrap();
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::ParseError),
                "{name}"
            );
            let (merged, p) = packet_for("m.py", PY_BASE, &o, &t, style, 0);
            assert_eq!(merged, r.outcome.text(), "{name}");
            assert_eq!(p.language.as_deref(), Some("python"), "{name}");
            let names: Vec<_> = p.conflicts.iter().map(|c| c.entity.as_deref()).collect();
            assert_eq!(names, [Some("f"), Some("g")], "{name}: {p:#?}");
            let f = &p.conflicts[0];
            assert_eq!(f.kind, "function", "{name}");
            // Base and theirs parse: their whole entity. Ours: its side of
            // the block.
            assert!(
                f.base
                    .as_deref()
                    .is_some_and(|b| b.starts_with("def f(x):")),
                "{name}"
            );
            assert!(
                f.theirs.as_deref().is_some_and(|t| t.contains("b = 21")),
                "{name}"
            );
            assert_eq!(f.ours.as_deref(), Some("    b = (20\n"), "{name}");
            // `g` calls `f`, in the version that parses.
            let callers: Vec<_> = f.callers.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(callers, ["g", "h"], "{name}");
            // The checks need every version: no findings.
            assert!(p.findings.is_empty(), "{name}");
            assert!(p.conflicts.iter().all(|c| c.findings.is_empty()), "{name}");
            // Each marker is named; nothing else changes.
            assert_eq!(
                tags(&merged, &p),
                [
                    "<<<<<<< ours (yonk: f, P.json)",
                    "<<<<<<< ours (yonk: g, P.json)"
                ],
                "{name}"
            );
            let annotated = annotate_entity_markers(&merged, &p, "P.json");
            for theirs in [false, true] {
                assert_eq!(
                    resolve_side(&annotated, 7, theirs),
                    resolve_side(&merged, 7, theirs),
                    "{name}"
                );
            }
        }
    }

    /// Bead yonk-lyo6: with an unparsed base, ours and theirs still name
    /// the block; in diff3 style the base text is the block's base side.
    #[test]
    fn an_unparsed_base_takes_its_side_of_the_block() {
        let b = PY_BASE.replace("b = 2", "b = (2");
        let o = PY_BASE.replace("b = 2", "b = 20");
        let t = PY_BASE.replace("b = 2", "b = 21");
        let (_, p) = packet_for("m.py", &b, &o, &t, ConflictStyle::Diff3, 0);
        assert_eq!(p.conflicts.len(), 1, "{p:#?}");
        let c = &p.conflicts[0];
        assert_eq!(c.entity.as_deref(), Some("f"));
        assert_eq!(c.base.as_deref(), Some("    b = (2\n"));
        assert!(c
            .ours
            .as_deref()
            .is_some_and(|o| o.starts_with("def f(x):")));
        assert!(c
            .theirs
            .as_deref()
            .is_some_and(|t| t.starts_with("def f(x):")));
    }

    /// Bead yonk-lyo6: when no version parses, every block stays loose,
    /// as before.
    #[test]
    fn no_version_parses_gives_loose_lines() {
        let b = PY_BASE.replace("b = 2", "b = (2");
        let o = b.replace("a = 1", "a = 10");
        let t = b.replace("a = 1", "a = 11");
        let (_, p) = packet_for("m.py", &b, &o, &t, ConflictStyle::Merge, 0);
        assert_eq!(p.language, None);
        assert_eq!(p.conflicts.len(), 1, "{p:#?}");
        let c = &p.conflicts[0];
        assert_eq!((c.entity.as_deref(), c.kind.as_str()), (None, "lines"));
        assert_eq!(c.ours.as_deref(), Some("    a = 10\n"));
    }

    /// Bead yonk-u9e3g: the merge ends a side that has no final newline
    /// with one, so the marker starts its own line. The packet's texts are
    /// the versions' own, without it.
    #[test]
    fn a_side_without_a_final_newline_keeps_its_exact_text() {
        let py = |v: &str| format!("def f(x):\n    a = 1\n    return {v}");
        // (path, [base, ours, theirs], [base, ours, theirs] of the entry)
        let cases: [(&str, [String; 3], [String; 3]); 5] = [
            (
                "none.txt",
                ["a\nb", "a\né", "a\ny"].map(str::to_owned),
                ["b", "é", "y"].map(str::to_owned),
            ),
            (
                "crlf.txt",
                ["a\r\nb", "a\r\né", "a\r\ny"].map(str::to_owned),
                ["b", "é", "y"].map(str::to_owned),
            ),
            (
                "theirs-ends-in-newline.txt",
                ["a\nb", "a\nx", "a\ny\n"].map(str::to_owned),
                ["b", "x", "y\n"].map(str::to_owned),
            ),
            (
                "all-end-in-newlines.txt",
                ["a\nb\n", "a\nx\n", "a\ny\n"].map(str::to_owned),
                ["b\n", "x\n", "y\n"].map(str::to_owned),
            ),
            // Only ours fails to parse: its text is its side of the block.
            (
                "ours-unparsed.py",
                [py("x"), py("(x"), py("x + 2")],
                [py("x"), "    return (x".to_owned(), py("x + 2")],
            ),
        ];
        for (path, [b, o, t], want) in cases {
            let (merged, p) = packet_for(path, &b, &o, &t, ConflictStyle::Diff3, 0);
            assert_eq!(p.conflicts.len(), 1, "{path}: {merged}\n{p:#?}");
            let c = p.conflicts[0].clone();
            assert_eq!(c.entity.is_some(), path.ends_with(".py"), "{path}");
            assert_eq!([c.base, c.ours, c.theirs], want.map(Some), "{path}");
        }
    }

    #[test]
    fn unsupported_language_gets_loose_lines_with_base_in_diff3() {
        let (_, p) = packet_for(
            "notes.txt",
            "a\nb\nc\n",
            "a\nx\nc\n",
            "a\ny\nc\n",
            ConflictStyle::Diff3,
            10,
        );
        assert_eq!(p.language, None);
        assert_eq!(p.marker_size, 10);
        let c = &p.conflicts[0];
        assert_eq!((c.entity.as_deref(), c.kind.as_str()), (None, "lines"));
        assert_eq!(c.lines, [2]);
        assert_eq!(c.base.as_deref(), Some("b\n"));
        assert_eq!(c.ours.as_deref(), Some("x\n"));
        assert_eq!(c.theirs.as_deref(), Some("y\n"));
    }

    #[test]
    fn entity_annotation_leaves_loose_blocks_as_git_wrote_them() {
        let b = "def f(x):\n    a = 1\n    return x\n\n\ndef g(x):\n    a = 1\n    return x\n\n\ndef h(x):\n    a = 1\n    return x\n";
        let o = b.replace("return x\n", "return x + 1\n");
        let t = b.replace("return x\n", "return x + 2\n");
        let (merged, mut p) = packet_for("d.py", b, &o, &t, ConflictStyle::Merge, 0);
        // Make g's block a loose one (no entity), as top-level lines are.
        p.conflicts[1].entity = None;
        let before = p.clone();
        let tags = |a: &str| -> Vec<String> {
            a.lines()
                .filter(|l| l.starts_with("<<<<<<<"))
                .map(str::to_owned)
                .collect()
        };
        let named = annotate_entity_markers(&merged, &p, "P.json");
        assert_eq!(
            tags(&named),
            [
                "<<<<<<< ours (yonk: f, P.json)",
                "<<<<<<< ours",
                "<<<<<<< ours (yonk: h, P.json)",
            ]
        );
        // The packet is only read: it still holds every block for the writer.
        assert_eq!(p, before);
        // `annotate_markers` still tags the loose block with the packet.
        let all = annotate_markers(&merged, &p, "P.json");
        assert_eq!(tags(&all)[1], "<<<<<<< ours (yonk: P.json)");
        // With every block named, both agree.
        p.conflicts[1].entity = Some("g".into());
        assert_eq!(
            annotate_entity_markers(&merged, &p, "P.json"),
            annotate_markers(&merged, &p, "P.json")
        );
        // With none named, the text is unchanged.
        for c in &mut p.conflicts {
            c.entity = None;
        }
        assert_eq!(annotate_entity_markers(&merged, &p, "P.json"), merged);
    }

    #[test]
    fn crlf_markers_are_found_and_annotated() {
        let (b, o, t) = (
            "def f():\r\n    return 1\r\n",
            "def f():\r\n    return 2\r\n",
            "def f():\r\n    return 3\r\n",
        );
        let (merged, p) = packet_for("c.py", b, o, t, ConflictStyle::Merge, 0);
        assert_eq!(p.conflicts[0].entity.as_deref(), Some("f"));
        let a = annotate_markers(&merged, &p, "P.json");
        assert!(a.contains("<<<<<<< ours (yonk: f, P.json)\r\n"), "{a:?}");
    }

    #[test]
    fn annotation_changes_only_opening_markers() {
        let (o, t) = py_sides();
        let (merged, p) = packet_for("m.py", PY_BASE, &o, &t, ConflictStyle::Merge, 0);
        let a = annotate_markers(&merged, &p, ".git/yonk/conflicts/m.py.json");
        let (ml, al): (Vec<_>, Vec<_>) = (merged.lines().collect(), a.lines().collect());
        assert_eq!(ml.len(), al.len());
        let mut changed = 0;
        for (m, a) in ml.iter().zip(&al) {
            if m != a {
                changed += 1;
                assert_eq!(*m, "<<<<<<< ours");
                assert_eq!(*a, "<<<<<<< ours (yonk: f, .git/yonk/conflicts/m.py.json)");
            }
        }
        assert_eq!(changed, 2);
        // Still a conflicted file, with the same blocks.
        assert!(!is_resolved(&a, 0));
        assert_eq!(conflict_blocks(&a, 7).len(), 2);
    }

    #[test]
    fn resolved_means_no_markers_of_the_packets_size() {
        for (text, size, resolved) in [
            ("a\nb\n", 0, true),
            ("<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n", 0, false),
            ("<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n", 10, true),
            ("<<<<<<<<<< ours\nx\n", 10, false),
            ("x\n>>>>>>>\n", 7, false),
            ("<<<<<<<< not a marker of 7\n", 7, true),
            ("a <<<<<<< b\n", 7, true),
        ] {
            assert_eq!(is_resolved(text, size), resolved, "{text:?} {size}");
        }
    }

    #[test]
    fn trim_drops_callers_first_then_findings() {
        let (o, t) = py_sides();
        let (_, full) = packet_for("m.py", PY_BASE, &o, &t, ConflictStyle::Merge, 0);
        assert_eq!(full.conflicts[0].callers.len(), 2);
        assert!(!full.conflicts[0].findings.is_empty());
        let size = to_json(&full).len();

        let mut p = full.clone();
        trim(&mut p, size);
        assert_eq!(p, full, "fits: nothing dropped");

        let mut p = full.clone();
        trim(&mut p, size - 1);
        assert_eq!(p.conflicts[0].callers.len(), 1);
        assert_eq!(
            p.conflicts[0].callers[0].name, "g",
            "last caller goes first"
        );
        assert_eq!(
            p.trimmed,
            Trimmed {
                callers: 1,
                findings: 0
            }
        );
        assert!(to_json(&p).len() < size);

        let mut p = full.clone();
        trim(&mut p, 0);
        assert!(p.conflicts[0].callers.is_empty());
        assert!(p.conflicts[0].findings.is_empty());
        assert_eq!(p.trimmed.callers, 2);
        // The texts to fix are never cut.
        assert_eq!(p.conflicts[0].ours, full.conflicts[0].ours);
    }

    /// The old trim: drop one entry, re-measure, repeat.
    fn trim_one_at_a_time(p: &mut Packet, max_bytes: usize) {
        while to_json(p).len() > max_bytes {
            if let Some(c) = p.conflicts.iter_mut().rev().find(|c| !c.callers.is_empty()) {
                c.callers.pop();
                p.trimmed.callers += 1;
            } else if p.findings.pop().is_some()
                || p.conflicts
                    .iter_mut()
                    .rev()
                    .find_map(|c| c.findings.pop())
                    .is_some()
            {
                p.trimmed.findings += 1;
            } else {
                return;
            }
        }
    }

    fn caller(i: usize) -> Caller {
        Caller {
            name: format!("c{i}"),
            kind: "function".into(),
            text: format!("def c{i}():\n    return f({i})\n"),
        }
    }

    fn finding(i: usize) -> PacketFinding {
        PacketFinding {
            kind: "signature_change".into(),
            symbol: format!("s{i}"),
            side: (i % 2 == 0).then(|| "ours".into()),
            message: format!("finding {i}"),
        }
    }

    /// Conflicts with `callers[i]` callers and `findings[i]` findings each,
    /// plus `file` file-level findings.
    fn synthetic(callers: &[usize], findings: &[usize], file: usize) -> Packet {
        let mut n = 0;
        let mut next = || {
            n += 1;
            n
        };
        let conflicts = callers
            .iter()
            .zip(findings)
            .enumerate()
            .map(|(i, (&nc, &nf))| EntityConflict {
                entity: Some(format!("e{i}")),
                kind: "function".into(),
                lines: vec![i + 1],
                base: Some(format!("def e{i}(): pass\n")),
                ours: Some(format!("def e{i}(): return 1\n")),
                theirs: None,
                callers: (0..nc).map(|_| caller(next())).collect(),
                findings: (0..nf).map(|_| finding(next())).collect(),
            })
            .collect();
        Packet {
            version: VERSION,
            path: "s.py".into(),
            language: Some("python".into()),
            marker_size: 7,
            intent: Intent::default(),
            conflicts,
            findings: (0..file).map(|_| finding(next())).collect(),
            trimmed: Trimmed::default(),
        }
    }

    #[test]
    fn batched_trim_matches_dropping_one_at_a_time() {
        let cases: &[(&[usize], &[usize], usize)] = &[
            (&[2, 0, 3], &[1, 2, 0], 2),
            (&[0, 0], &[0, 3], 0),
            (&[4], &[0], 0),
            (&[0], &[0], 3),
            (&[], &[], 0),
            (&[1, 1, 1, 1], &[1, 0, 1, 0], 1),
        ];
        for &(callers, findings, file) in cases {
            let full = synthetic(callers, findings, file);
            // Every size the one-at-a-time trim passes through, and one byte
            // either side of it: the budgets where the answer changes.
            let mut sizes = vec![0, usize::MAX];
            let mut step = full.clone();
            loop {
                let len = to_json(&step).len();
                sizes.extend([len - 1, len, len + 1]);
                let dropped = step.trimmed.callers + step.trimmed.findings;
                trim_one_at_a_time(&mut step, len - 1);
                if step.trimmed.callers + step.trimmed.findings == dropped {
                    break;
                }
            }
            for budget in sizes {
                let mut want = full.clone();
                trim_one_at_a_time(&mut want, budget);
                let mut got = full.clone();
                trim(&mut got, budget);
                assert_eq!(got, want, "{callers:?} {findings:?} {file} budget {budget}");
            }
        }
    }

    #[test]
    fn trimming_again_adds_to_the_counts() {
        let full = synthetic(&[3, 2], &[2, 1], 1);
        let size = to_json(&full).len();
        let mut want = full.clone();
        trim_one_at_a_time(&mut want, size - 1);
        trim_one_at_a_time(&mut want, size / 2);
        let mut got = full.clone();
        trim(&mut got, size - 1);
        trim(&mut got, size / 2);
        assert_eq!(got, want);
        assert!(got.trimmed.callers > 1);
    }

    #[test]
    fn trim_measures_a_logarithmic_number_of_times() {
        let full = synthetic(&[2000, 0, 2000], &[500, 0, 0], 500);
        let total = droppable(&full);
        assert_eq!(total, 5000);
        let size = to_json(&full).len();
        for budget in [0, size / 3, size - 1] {
            let mut calls = 0;
            let mut got = full.clone();
            trim_measured(&mut got, budget, |p| {
                calls += 1;
                to_json(p).len()
            });
            // One check of the full packet, then a binary search over 5000.
            assert!(calls <= 2 + 13, "budget {budget}: {calls} measurements");
            let dropped = got.trimmed.callers + got.trimmed.findings;
            assert!(to_json(&got).len() <= budget || dropped == total);
            if dropped > 0 && dropped < total {
                // The fewest drops: one entry fewer would not fit.
                let mut one_less = full.clone();
                drop_entries(&mut one_less, dropped - 1);
                assert!(to_json(&one_less).len() > budget);
            }
        }
    }

    #[test]
    fn packet_file_stays_under_the_git_dir() {
        let g = Path::new("/r/.git");
        assert_eq!(
            packet_file(g, "src/a.py"),
            Some(PathBuf::from("/r/.git/yonk/conflicts/src/a.py.json"))
        );
        assert_eq!(
            packet_file(g, "./a.py"),
            Some(PathBuf::from("/r/.git/yonk/conflicts/a.py.json"))
        );
        for bad in ["", ".", "../a.py", "src/../../a.py", "/etc/passwd"] {
            assert_eq!(packet_file(g, bad), None, "{bad}");
        }
    }

    #[test]
    fn packet_files_are_listed_and_removed_with_empty_dirs() {
        let tmp = crate::test_support::TempDir::new("packet");
        let git = tmp.join(".git");
        assert!(packet_files(&git).is_empty(), "missing dir: none");
        let a = packet_file(&git, "src/deep/a.py").unwrap();
        let b = packet_file(&git, "b.ts").unwrap();
        for f in [&a, &b] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "{}").unwrap();
        }
        std::fs::write(git.join(DIR).join("notes.txt"), "x").unwrap();
        assert_eq!(packet_files(&git), [b.clone(), a.clone()]);
        remove_packet(&git, &a).unwrap();
        assert!(!git.join(DIR).join("src").exists(), "empty dirs go");
        assert!(git.join(DIR).exists(), "the root stays");
        assert_eq!(packet_files(&git), [b]);
    }

    #[test]
    fn packets_round_trip_through_json() {
        let (o, t) = py_sides();
        let (_, p) = packet_for("m.py", PY_BASE, &o, &t, ConflictStyle::Merge, 0);
        let back: Packet = serde_json::from_str(&to_json(&p)).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn no_blocks_no_entries() {
        let input = PacketInput {
            path: "a.py",
            base: "x = 1\n",
            ours: "x = 2\n",
            theirs: "x = 3\n",
            merged: "x = 2\n",
            marker_size: 0,
        };
        assert!(build(&input, Intent::default()).conflicts.is_empty());
    }

    #[test]
    fn identifier_uses_need_word_boundaries() {
        for (text, ident, want) in [
            ("f(1)", "f", true),
            ("ff(1)", "f", false),
            ("x.f()", "f", true),
            ("f_x", "f", false),
            ("$f", "f", false),
            ("", "f", false),
        ] {
            assert_eq!(uses(text, ident), want, "{text}");
        }
        assert_eq!(simple_name("C.m#2"), Some("m"));
        assert_eq!(simple_name("C.get x"), Some("x"));
        assert_eq!(simple_name("$end:C"), None);
    }
}
