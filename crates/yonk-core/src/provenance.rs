//! Merge provenance: which side won in each entity of a merge, so reviewer
//! agents, people and the audit log can see what yonk merged and why.
//!
//! The flow, all best effort (provenance never changes or fails a merge):
//!
//! 1. The merge driver merges a file with
//!    [`crate::merge::merge_files_traced`], which fills a [`Trace`] with one
//!    [`EntityProvenance`] per entity either side touched.
//! 2. The driver turns it into a [`FileProvenance`] ([`file_provenance`]),
//!    stamps it with the commit `HEAD` pointed at during the merge (read from
//!    the git dir, no `git` spawned; see [`read_head`]) and the commit being
//!    merged, and appends it to `<git-dir>/yonk/provenance-pending.jsonl`
//!    ([`append_pending`]).
//!    It does so only when the repo opted in ([`enabled_marker`] exists), so
//!    repos without the hooks never grow a pending file. The git dir is the
//!    worktree's own, as each worktree can have a merge in progress.
//! 3. The `post-merge` and `post-commit` hooks run `yonk explain --record`.
//!    When `HEAD` is now a merge commit, the pending records stamped with its
//!    parents become a [`Note`] ([`Note::from_pending`]), written as a
//!    git note under [`NOTES_REF`]. The pending file is then cleared. `HEAD`'s
//!    reflog tells the records of a run that was undone (`git merge --abort`)
//!    before a merge with the same parents; where git logs no undo, the commit
//!    does ([`Note::without_undone`]).
//! 4. `yonk explain <commit> [--json]` reads the note back ([`render`]).

use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::matching::{Change, EntityChange, Side, Sources};
use crate::merge::{MergeReport, MergeStrategy};
use crate::{Entity, EntityKind, Language};

/// The git notes ref provenance is written under (`git notes --ref=yonk`).
pub const NOTES_REF: &str = "refs/notes/yonk";

/// Set to `0`, `false`, `off` or `no` to stop recording provenance.
pub const ENV_DISABLE: &str = "YONK_PROVENANCE";

/// Version of the note format.
pub const NOTE_VERSION: u32 = 1;

/// A pending file past this size is dropped rather than appended to: the
/// hooks were removed, or something keeps merging without committing.
const PENDING_CAP: u64 = 4 * 1024 * 1024;

/// What the merge did with one entity, or with a whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    /// Only ours changed it: ours' version was kept.
    Ours,
    /// Only theirs changed it: theirs' version was kept.
    Theirs,
    /// Both sides changed it, identically or in lines a merge inside the
    /// entity could combine; or, for a file, entities came from both sides.
    Combined,
    /// The whole file went through git's line merge (a fallback), and it
    /// was clean.
    LinePreferred,
    /// Left with a conflict block.
    Conflict,
}

impl Decision {
    /// Human wording, as `yonk explain` prints it.
    pub fn label(self) -> &'static str {
        match self {
            Decision::Ours => "kept ours",
            Decision::Theirs => "kept theirs",
            Decision::Combined => "combined",
            Decision::LinePreferred => "line-preferred",
            Decision::Conflict => "conflict",
        }
    }
}

/// One entity either side touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityProvenance {
    /// `function`, `class`, `method`, `type`, `constant` or `import`; or
    /// the language's finer label for a container (`interface` or `enum`
    /// for a TypeScript type keyed as a class, see
    /// [`Language::container_label`]). Display only.
    pub kind: String,
    /// The entity's name (ours' name when it was renamed).
    pub name: String,
    pub decision: Decision,
    /// How ours changed it relative to base ([`change_name`]).
    pub ours: String,
    /// How theirs changed it relative to base.
    pub theirs: String,
}

/// Per-entity provenance of one merge, filled by
/// [`crate::merge::merge_files_traced`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trace {
    pub entities: Vec<EntityProvenance>,
}

impl Trace {
    /// Replace the trace with the decisions for `changes`; `conflicted` are
    /// the indices into `changes` of the entities left with a conflict block.
    /// `units` (base, ours, theirs) and `src` are what `changes` index into;
    /// they pick each entity's display label ([`entity_label`]) and tell a
    /// changed entity from a shifted one ([`effective_change`]).
    pub(crate) fn record(
        &mut self,
        lang: Language,
        changes: &[EntityChange],
        units: [&[Entity]; 3],
        src: Sources,
        conflicted: &[usize],
    ) {
        self.entities.clear();
        for (i, c) in changes.iter().enumerate() {
            if c.kind == EntityKind::Interstitial {
                continue;
            }
            let conflict = conflicted.contains(&i);
            // A conflicted entity keeps the matcher's changes, so that none
            // is ever left out.
            let (ours, theirs) = if conflict {
                (&c.ours.change, &c.theirs.change)
            } else {
                (
                    effective_change(
                        changes,
                        c,
                        |c| &c.ours,
                        [units[0], units[1]],
                        [src.base, src.ours],
                    ),
                    effective_change(
                        changes,
                        c,
                        |c| &c.theirs,
                        [units[0], units[2]],
                        [src.base, src.theirs],
                    ),
                )
            };
            let decision = match (ours.is_changed(), theirs.is_changed()) {
                _ if conflict || deleted_and_edited(ours, theirs) => Decision::Conflict,
                (true, true) => Decision::Combined,
                (true, false) => Decision::Ours,
                (false, true) => Decision::Theirs,
                (false, false) => continue,
            };
            self.entities.push(EntityProvenance {
                kind: entity_label(lang, c, units, src).to_owned(),
                name: c.name.clone(),
                decision,
                ours: change_name(ours).to_owned(),
                theirs: change_name(theirs).to_owned(),
            });
        }
    }
}

/// Whether one side deleted an entity whose code the other changed. The merge
/// never combines those, but several next to each other share one conflict
/// block, which is reported against only one of them.
fn deleted_and_edited(ours: &Change, theirs: &Change) -> bool {
    let edited = |c: &Change| matches!(c, Change::Modified | Change::Renamed { .. });
    (*ours == Change::Deleted && edited(theirs)) || (edited(ours) && *theirs == Change::Deleted)
}

/// Whether two versions of a unit hold the same code: only the blank lines
/// before it, or the file's final newline after it, may differ. The rule by
/// which `merge.rs` lets a delete win over the other side's version.
fn same_code(a: &str, b: &str) -> bool {
    fn code(unit: &str) -> &str {
        let blank: usize = unit
            .split_inclusive('\n')
            .take_while(|line| line.ends_with('\n') && line.trim().is_empty())
            .map(str::len)
            .sum();
        unit.get(blank..).unwrap_or(unit)
    }
    let final_newline_only = |long: &str, short: &str| {
        !short.ends_with('\n')
            && long
                .strip_prefix(short)
                .is_some_and(|rest| matches!(rest, "\n" | "\r\n"))
    };
    let (a, b) = (code(a), code(b));
    a == b || final_newline_only(a, b) || final_newline_only(b, a)
}

/// How one side (picked by `side`) really changed entity `c`. A merge unit
/// includes the blank lines before it, so when a neighbour is added, deleted
/// or moved, a unit can count as modified though its code is the same. Then
/// it is moved if its order relative to another entity changed, and unchanged
/// otherwise. `units` and `src` are base's and that side's.
fn effective_change<'a>(
    changes: &[EntityChange],
    c: &'a EntityChange,
    side: fn(&EntityChange) -> &Side,
    [base, new]: [&[Entity]; 2],
    [base_src, new_src]: [&str; 2],
) -> &'a Change {
    let Side { index, change } = side(c);
    let (Change::Modified, Some(b), Some(n)) = (change, c.base, *index) else {
        return change;
    };
    match (unit_text(base, b, base_src), unit_text(new, n, new_src)) {
        (Some(old), Some(new)) if same_code(old, new) => (),
        _ => return change,
    }
    let moved = changes
        .iter()
        .filter(|other| other.kind != EntityKind::Interstitial)
        .filter_map(|other| Some((other.base?, side(other).index?)))
        .any(|(other_b, other_n)| (other_b < b) != (other_n < n));
    if moved {
        &Change::Moved
    } else {
        &Change::Unchanged
    }
}

/// The text of unit `i`, if its span fits `src`.
fn unit_text<'a>(units: &[Entity], i: usize, src: &'a str) -> Option<&'a str> {
    src.get(units.get(i)?.span.clone())
}

/// The label a note gives entity `c`: the language's container label
/// (`interface`, `enum`) read from its newest text (ours, else theirs, else
/// base), or [`kind_name`] of its kind.
fn entity_label(
    lang: Language,
    c: &EntityChange,
    [b, o, t]: [&[Entity]; 3],
    src: Sources,
) -> &'static str {
    let text = |units, i: Option<usize>, src| i.and_then(|i| unit_text(units, i, src));
    text(o, c.ours.index, src.ours)
        .or_else(|| text(t, c.theirs.index, src.theirs))
        .or_else(|| text(b, c.base, src.base))
        .and_then(|text| lang.container_label(c.kind, text))
        .unwrap_or_else(|| kind_name(c.kind))
}

/// Stable name of an entity kind in a note.
pub fn kind_name(k: EntityKind) -> &'static str {
    match k {
        EntityKind::Function => "function",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "constant",
        EntityKind::Import => "import",
        EntityKind::Statement => "statement",
        EntityKind::Interstitial => "code",
    }
}

/// Stable name of a side's change in a note.
pub fn change_name(c: &Change) -> &'static str {
    match c {
        Change::Unchanged => "unchanged",
        Change::Modified => "modified",
        Change::Added => "added",
        Change::Deleted => "deleted",
        Change::Moved => "moved",
        Change::Renamed { .. } => "renamed",
        Change::Absent => "absent",
    }
}

/// One merged file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileProvenance {
    /// Path in the repo (git's `%P`).
    pub path: String,
    /// Merge path taken ([`crate::stats::strategy_name`]).
    pub strategy: String,
    /// What happened to the file as a whole.
    pub decision: Decision,
    /// Conflict blocks left in the file.
    #[serde(default)]
    pub conflicts: usize,
    /// Entities either side touched, in match order. Empty for
    /// trivial merges and line fallbacks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<EntityProvenance>,
    /// The commit `HEAD` pointed at during the merge (pending records only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// The commits being merged into `head` (pending records only). Empty in
    /// a record of a yonk that did not write them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub theirs: Vec<String>,
    /// The merge came to ours' version of the file (pending records only).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept_ours: bool,
    /// How many bytes `HEAD`'s reflog had during the merge (pending records
    /// only). `None` when git keeps no such file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_log: Option<u64>,
}

/// Build the provenance of one finished merge. `ours_unchanged` says whether
/// ours equals base (a trivial merge then took theirs).
pub fn file_provenance(
    path: &str,
    report: &MergeReport,
    trace: Trace,
    ours_unchanged: bool,
) -> FileProvenance {
    let conflicts = report.outcome.conflicts();
    // A line fallback has no entities; any other path keeps its trace only
    // if it went entity by entity.
    let entities = match report.strategy {
        MergeStrategy::Entity | MergeStrategy::GitIdentical => trace.entities,
        MergeStrategy::Trivial | MergeStrategy::Line(_) => Vec::new(),
    };
    let decision = if conflicts > 0 {
        Decision::Conflict
    } else {
        match report.strategy {
            MergeStrategy::Line(_) => Decision::LinePreferred,
            MergeStrategy::Trivial if ours_unchanged => Decision::Theirs,
            MergeStrategy::Trivial => Decision::Ours,
            MergeStrategy::Entity | MergeStrategy::GitIdentical => {
                let mut ds = entities.iter().map(|e| e.decision);
                match ds.next() {
                    Some(first) if ds.all(|d| d == first) => first,
                    _ => Decision::Combined,
                }
            }
        }
    };
    FileProvenance {
        path: path.to_owned(),
        strategy: crate::stats::strategy_name(report.strategy).to_owned(),
        decision,
        conflicts,
        entities,
        head: None,
        theirs: Vec::new(),
        kept_ours: false,
        head_log: None,
    }
}

/// The provenance of one merge commit, as stored in its git note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub version: u32,
    /// Files yonk merged, sorted by path.
    pub files: Vec<FileProvenance>,
}

impl Note {
    /// The note for a merge commit whose first parent is `first_parent` and
    /// whose other parents are `merged`, from the pending file's text. Keeps
    /// records stamped with those parents (or unstamped ones), the last record
    /// for each path wins (a merge redone after an abort), and malformed lines
    /// are skipped. `None` when no record applies. `head_log` is `HEAD`'s
    /// reflog, empty if there is none: it tells which records are of a run
    /// that was undone.
    pub fn from_pending(
        text: &str,
        first_parent: &str,
        merged: &[&str],
        head_log: &[u8],
    ) -> Option<Note> {
        let mut files: BTreeMap<String, FileProvenance> = BTreeMap::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(mut f) = serde_json::from_str::<FileProvenance>(line) else {
                continue;
            };
            if f.head.as_deref().is_some_and(|h| h != first_parent) {
                continue;
            }
            // An aborted merge of another commit into the same one, also where
            // the reflog has no entry for the abort.
            if f.theirs.iter().any(|t| !merged.contains(&t.as_str())) {
                continue;
            }
            // An undone run, also one of the same commits.
            if f.head_log.is_some_and(|len| undone(head_log, len)) {
                continue;
            }
            f.head = None;
            f.theirs.clear();
            f.head_log = None;
            files.insert(f.path.clone(), f);
        }
        (!files.is_empty()).then(|| Note {
            version: NOTE_VERSION,
            files: files.into_values().collect(),
        })
    }

    /// The note without the files whose merge was undone before the commit
    /// (`git merge --abort`, `git checkout -f`), as when `git merge -s ours`
    /// then merges the same branch and runs no driver. Git doesn't
    /// always log the undo (`undone`), so the commit has to show it: it has ours' version of the file
    /// (`same_as_ours`), though the merge came to another one and nobody
    /// resolved a conflict there (`resolved`). A file that someone put back to
    /// ours by hand after a clean merge looks the same and is left out too.
    /// `None` when no file is left.
    pub fn without_undone(
        mut self,
        same_as_ours: impl Fn(&str) -> bool,
        resolved: &HashSet<String>,
    ) -> Option<Note> {
        self.files
            .retain(|f| f.kept_ours || resolved.contains(&f.path) || !same_as_ours(&f.path));
        for f in &mut self.files {
            f.kept_ours = false;
        }
        (!self.files.is_empty()).then_some(self)
    }

    /// Parse a note's text.
    pub fn parse(text: &str) -> serde_json::Result<Note> {
        serde_json::from_str(text)
    }

    /// The note's text: pretty JSON, so `git notes show` stays readable.
    pub fn to_json(&self) -> String {
        // Plain structs of strings and numbers: serialization cannot fail.
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }
}

/// `HEAD`'s reflog in a git dir (per worktree).
pub fn head_log_path(git_dir: &Path) -> PathBuf {
    git_dir.join("logs").join("HEAD")
}

/// Whether the merge that ran when `HEAD`'s reflog had `len` bytes was undone
/// before the newest commit. The commit that concludes a merge is the next
/// entry. `git merge --abort`, `git reset` and `git stash` end the merge and,
/// on a branch, add an entry of their own. On a detached `HEAD` they add none,
/// nor does `git checkout -f`: then, and when git wrote no log or dropped old
/// entries since, the answer is `false`.
fn undone(head_log: &[u8], len: u64) -> bool {
    let Some(since) = usize::try_from(len).ok().and_then(|n| head_log.get(n..)) else {
        return false;
    };
    let before = &head_log[..head_log.len() - since.len()];
    let whole = before.last().map_or(true, |&b| b == b'\n');
    whole && since.iter().filter(|&&b| b == b'\n').count() > 1
}

/// Whether `HEAD`'s reflog says that `commit`, its newest entry, was made by
/// `git merge -s ours`, which merges no file and so runs no driver.
pub fn kept_ours_whole(head_log: &[u8], commit: &str) -> bool {
    let log = head_log.strip_suffix(b"\n").unwrap_or(head_log);
    let last = log.rsplit(|&b| b == b'\n').next().unwrap_or_default();
    // `<old id> <new id> <who and when>\t<message>`
    last.split(|&b| b == b' ').nth(1) == Some(commit.as_bytes())
        && last.ends_with(b": Merge made by the 'ours' strategy.")
}

/// Human-readable form of a note, as `yonk explain` prints it.
pub fn render(note: &Note) -> String {
    let mut out = String::new();
    for f in &note.files {
        let conflicts = match f.conflicts {
            0 => String::new(),
            1 => ", 1 conflict".to_owned(),
            n => format!(", {n} conflicts"),
        };
        out.push_str(&format!(
            "{}: {} ({}{conflicts})\n",
            f.path,
            f.decision.label(),
            f.strategy
        ));
        for e in &f.entities {
            out.push_str(&format!(
                "  {:<15} {} {}  (ours: {}, theirs: {})\n",
                e.decision.label(),
                e.kind,
                e.name,
                e.ours,
                e.theirs
            ));
        }
    }
    out
}

/// Whether recording is enabled, given the value of [`ENV_DISABLE`].
pub fn enabled(env_value: Option<&str>) -> bool {
    crate::stats::enabled(env_value)
}

/// The pending file in a worktree's own git dir ([`find_git_dir`]), not the
/// common one: a commit in one worktree clears only its own records.
pub fn pending_path(git_dir: &Path) -> PathBuf {
    git_dir.join("yonk").join("provenance-pending.jsonl")
}

/// The opt-in marker: the driver records provenance only when it exists.
/// `yonk explain --install-hooks` creates it.
pub fn enabled_marker(git_common_dir: &Path) -> PathBuf {
    git_common_dir.join("yonk").join("provenance-enabled")
}

/// Append one record to the pending file, creating its directory if needed.
/// A file past the size cap is started over.
pub fn append_pending(path: &Path, rec: &FileProvenance) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > PENDING_CAP) {
        std::fs::remove_file(path)?;
    }
    let mut line = serde_json::to_string(rec).map_err(io::Error::other)?;
    line.push('\n');
    // One write call per record so concurrent drivers don't interleave lines.
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// The git dir (per worktree, where `HEAD` lives) for a work tree at or
/// above `start`: `$GIT_DIR` if set, else the nearest `.git` directory, or
/// the directory a `.git` file's `gitdir:` line names.
pub fn find_git_dir(start: &Path, git_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(d) = git_dir.filter(|d| d.is_dir()) {
        return Some(absolute(start, d));
    }
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?;
            let gitdir = absolute(dir, Path::new(gitdir.trim()));
            return gitdir.is_dir().then_some(gitdir);
        }
    }
    None
}

fn absolute(base: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

/// The commit `HEAD` points at, read from the files without spawning git:
/// a detached `HEAD` holds the id; otherwise the ref it names is read from
/// the per-worktree git dir, then the common dir, then `packed-refs`.
/// `None` when it can't be resolved (an unborn branch, an unknown format).
pub fn read_head(git_dir: &Path, git_common_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(name) = head.strip_prefix("ref:").map(str::trim) else {
        return is_oid(head).then(|| head.to_owned());
    };
    // Refs are plain relative paths; refuse anything that could escape.
    if !name.starts_with("refs/") || name.split('/').any(|p| p.is_empty() || p == "..") {
        return None;
    }
    for dir in [git_dir, git_common_dir] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            let id = text.trim();
            return is_oid(id).then(|| id.to_owned());
        }
    }
    let packed = std::fs::read_to_string(git_common_dir.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        let (id, r) = l.split_once(' ')?;
        (r.trim() == name && is_oid(id)).then(|| id.to_owned())
    })
}

/// A full SHA-1 or SHA-256 object id in hex.
fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{merge_files_traced, MergeOptions};

    fn traced(path: &str, base: &str, ours: &str, theirs: &str) -> FileProvenance {
        let mut trace = Trace::default();
        let r = merge_files_traced(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
            Some(&mut trace),
        )
        .expect("merge never errors");
        file_provenance(path, &r, trace, ours == base)
    }

    fn decisions(f: &FileProvenance) -> Vec<(&str, Decision)> {
        let mut v: Vec<_> = f
            .entities
            .iter()
            .map(|e| (e.name.as_str(), e.decision))
            .collect();
        v.sort_by_key(|&(name, _)| name);
        v
    }

    const BASE: &str =
        "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n";

    /// A TypeScript interface or enum is recorded under its keyword, the
    /// way `yonk outline` labels it; other entities keep their kind's name.
    #[test]
    fn ts_interfaces_and_enums_get_their_label() {
        let base = "export interface Shape {\n  w: number;\n}\n\nfunction f() {\n  return 1;\n}\n";
        let ours = base.replace("w: number;", "w: number;\n  h: number;");
        let theirs = format!(
            "{}\nenum Color {{\n  Red = 1,\n}}\n",
            base.replace("return 1", "return 2")
        );
        let f = traced("a.ts", base, &ours, &theirs);
        let mut kinds: Vec<_> = f
            .entities
            .iter()
            .map(|e| (e.name.as_str(), e.kind.as_str()))
            .collect();
        kinds.sort();
        assert!(kinds.contains(&("Color", "enum")), "{kinds:?}");
        assert!(kinds.contains(&("f", "function")), "{kinds:?}");
        assert!(kinds.contains(&("Shape.h", "method")), "{kinds:?}");
        // A whole (unsplit) interface changed on one side.
        let base = "interface Tag { id: string }\n\nfunction f() {\n  return 1;\n}\n";
        let ours = base.replace("id: string", "id: number");
        let theirs = base.replace("return 1", "return 2");
        let f = traced("a.ts", base, &ours, &theirs);
        let mut kinds: Vec<_> = f
            .entities
            .iter()
            .map(|e| (e.name.as_str(), e.kind.as_str()))
            .collect();
        kinds.sort();
        assert_eq!(kinds, [("Tag", "interface"), ("f", "function")]);
        assert!(render(&Note {
            version: NOTE_VERSION,
            files: vec![f],
        })
        .contains(" interface Tag "));
    }

    #[test]
    fn decisions_table() {
        use Decision::*;
        struct Case {
            name: &'static str,
            path: &'static str,
            base: &'static str,
            ours: String,
            theirs: String,
            file: Decision,
            entities: Vec<(&'static str, Decision)>,
        }
        let cases = [
            Case {
                name: "each side changes one function (git-identical)",
                path: "m.py",
                base: BASE,
                ours: BASE.replace("return 1", "return 10"),
                theirs: BASE.replace("return 3", "return 30"),
                file: Combined,
                entities: vec![("f", Ours), ("h", Theirs)],
            },
            Case {
                name: "both append a function (entity merge)",
                path: "m.py",
                base: BASE,
                ours: format!("{BASE}\n\ndef a():\n    return 4\n"),
                theirs: format!("{BASE}\n\ndef b():\n    return 5\n"),
                file: Combined,
                entities: vec![("a", Ours), ("b", Theirs)],
            },
            Case {
                name: "both change one function differently",
                path: "m.py",
                base: BASE,
                ours: format!(
                    "{}\n\ndef a():\n    pass\n",
                    BASE.replace("return 2", "return 20")
                ),
                theirs: BASE.replace("return 2", "return 21"),
                file: Conflict,
                entities: vec![("a", Ours), ("g", Conflict)],
            },
            Case {
                name: "both make the same change, theirs adds one",
                path: "m.py",
                base: BASE,
                ours: BASE.replace("return 2", "return 20"),
                theirs: format!(
                    "{}\n\ndef b():\n    pass\n",
                    BASE.replace("return 2", "return 20")
                ),
                file: Combined,
                entities: vec![("b", Theirs), ("g", Combined)],
            },
            Case {
                name: "only theirs changed: trivial",
                path: "m.py",
                base: BASE,
                ours: BASE.to_owned(),
                theirs: BASE.replace("return 2", "return 20"),
                file: Theirs,
                entities: vec![],
            },
            Case {
                name: "only ours changed: trivial",
                path: "m.py",
                base: BASE,
                ours: BASE.replace("return 2", "return 20"),
                theirs: BASE.to_owned(),
                file: Ours,
                entities: vec![],
            },
            Case {
                name: "unsupported language: line merge",
                path: "notes.txt",
                base: "a\nb\nc\n",
                ours: "A\nb\nc\n".to_owned(),
                theirs: "a\nb\nC\n".to_owned(),
                file: LinePreferred,
                entities: vec![],
            },
            Case {
                name: "unsupported language, conflicting",
                path: "notes.txt",
                base: "a\n",
                ours: "b\n".to_owned(),
                theirs: "c\n".to_owned(),
                file: Conflict,
                entities: vec![],
            },
        ];
        for c in cases {
            let f = traced(c.path, c.base, &c.ours, &c.theirs);
            assert_eq!(f.decision, c.file, "{}: {f:?}", c.name);
            assert_eq!(decisions(&f), c.entities, "{}: {f:?}", c.name);
            assert_eq!(f.conflicts > 0, c.file == Conflict, "{}", c.name);
        }
    }

    /// Without a file header, adding or deleting the first function changes
    /// the blank lines before the next one, which are part of its merge unit
    /// but not a change to it (shrunk from `tests/property_provenance.rs`).
    #[test]
    fn blank_lines_before_an_entity_are_no_change_to_it() {
        use Decision::*;
        let add = format!("def a():\n    return 4\n\n\n{BASE}");
        let delete = BASE.replace("def f():\n    return 1\n\n\n", "");
        let edit_g = BASE.replace("return 2", "return 20");
        let edit_h = BASE.replace("return 3", "return 30");
        for (side, other, on_side, on_other) in [
            // `f` is untouched.
            (&add, &edit_h, "a", "h"),
            // `g` is untouched.
            (&delete, &edit_h, "f", "h"),
            // Only the other side edited `g`.
            (&delete, &edit_g, "f", "g"),
        ] {
            for (ours, theirs, want) in [
                (side, other, [(on_side, Ours), (on_other, Theirs)]),
                (other, side, [(on_side, Theirs), (on_other, Ours)]),
            ] {
                let f = traced("m.py", BASE, ours, theirs);
                assert_eq!(decisions(&f), want, "{ours}\n---\n{theirs}\n{f:?}");
            }
        }
    }

    /// Deletes against edits next to each other share one conflict block, and
    /// each entity in it is a conflict (shrunk from
    /// `tests/property_provenance.rs`).
    #[test]
    fn neighbours_deleted_against_edits_all_conflict() {
        let edited = BASE
            .replace("return 1", "return 10")
            .replace("return 2", "return 20");
        let deleted = "def h():\n    return 3\n";
        for (ours, theirs) in [(deleted, edited.as_str()), (edited.as_str(), deleted)] {
            let f = traced("m.py", BASE, ours, theirs);
            assert_eq!(
                decisions(&f),
                [("f", Decision::Conflict), ("g", Decision::Conflict)],
                "{f:?}"
            );
        }
    }

    /// A delete wins cleanly over a version that only lost the file's final
    /// newline, so that is no conflict.
    #[test]
    fn a_delete_wins_over_a_dropped_final_newline() {
        let deleted = BASE.replace("\n\n\ndef h():\n    return 3", "");
        let edited = BASE.replace("return 1", "return 10");
        let edited = edited.trim_end();
        for (ours, theirs, del, edit) in [
            (deleted.as_str(), edited, Decision::Ours, Decision::Theirs),
            (edited, deleted.as_str(), Decision::Theirs, Decision::Ours),
        ] {
            let f = traced("m.py", BASE, ours, theirs);
            assert_eq!(f.conflicts, 0, "{f:?}");
            assert_eq!(decisions(&f), [("f", edit), ("h", del)], "{f:?}");
        }
    }

    /// A reorder changes the blank lines of the first function too, and is
    /// still recorded as a move.
    #[test]
    fn a_reorder_without_a_header_is_still_a_move() {
        let moved =
            "def g():\n    return 2\n\n\ndef f():\n    return 1\n\n\ndef h():\n    return 3\n";
        let edited = BASE.replace("return 3", "return 30");
        for (ours, theirs) in [(moved, edited.as_str()), (edited.as_str(), moved)] {
            let f = traced("m.py", BASE, ours, theirs);
            let (mover, editor) = if ours == moved {
                (Decision::Ours, Decision::Theirs)
            } else {
                (Decision::Theirs, Decision::Ours)
            };
            assert_eq!(
                decisions(&f),
                [("f", mover), ("g", mover), ("h", editor)],
                "{f:?}"
            );
            for e in f.entities.iter().filter(|e| e.name != "h") {
                let change = if ours == moved { &e.ours } else { &e.theirs };
                assert_eq!(change, "moved", "{f:?}");
            }
        }
    }

    #[test]
    fn untraced_merge_matches_traced() {
        let ours = format!("{BASE}\n\ndef a():\n    return 4\n");
        let theirs = format!("{BASE}\n\ndef b():\n    return 5\n");
        let opts = MergeOptions::default();
        let p = Path::new("m.py");
        let plain = crate::merge::merge_files_report(p, BASE, &ours, &theirs, &opts).unwrap();
        let mut t = Trace::default();
        let traced = merge_files_traced(p, BASE, &ours, &theirs, &opts, Some(&mut t)).unwrap();
        assert_eq!(plain, traced);
    }

    #[test]
    fn note_from_pending_filters_dedupes_and_skips_junk() {
        let rec = |path: &str, head: Option<&str>, theirs: &[&str], d: Decision| {
            let mut f = FileProvenance {
                path: path.to_owned(),
                strategy: "entity".to_owned(),
                decision: d,
                conflicts: 0,
                entities: vec![],
                head: head.map(str::to_owned),
                theirs: theirs.iter().map(|&t| t.to_owned()).collect(),
                kept_ours: false,
                head_log: None,
            };
            if d == Decision::Conflict {
                f.conflicts = 1;
            }
            serde_json::to_string(&f).unwrap()
        };
        let p = "a".repeat(40);
        let other = "b".repeat(40);
        let t = "d".repeat(40);
        let text = [
            rec("z.py", Some(&p), &[&t], Decision::Conflict),
            rec("old.py", Some(&other), &[&t], Decision::Ours),
            "not json".to_owned(),
            rec("a.go", None, &[], Decision::Theirs),
            rec("z.py", Some(&p), &[&t], Decision::Combined),
            // Aborted merges of another commit into the same one.
            rec("z.py", Some(&p), &[&other], Decision::Ours),
            rec("aborted.py", Some(&p), &[&other], Decision::Ours),
            rec("octopus.py", Some(&p), &[&t, &other], Decision::Ours),
        ]
        .join("\n");
        let note = Note::from_pending(&text, &p, &[&t], b"").expect("records apply");
        let got: Vec<_> = note
            .files
            .iter()
            .map(|f| {
                let bare = f.head.is_none() && f.theirs.is_empty();
                (f.path.as_str(), f.decision, bare)
            })
            .collect();
        assert_eq!(
            got,
            [
                ("a.go", Decision::Theirs, true),
                ("z.py", Decision::Combined, true)
            ]
        );
        assert_eq!(Note::parse(&note.to_json()).unwrap(), note);
        assert!(Note::from_pending(&text, &"c".repeat(40), &[&t], b"").is_some()); // a.go is unstamped
        assert!(Note::from_pending("", &p, &[&t], b"").is_none());
    }

    #[test]
    fn a_reflog_tells_an_undone_run() {
        let old = "a b me\tcommit: x\n";
        let reset = "b b me\treset: moving to HEAD\n";
        let commit = "b c me\tcommit (merge): y\n";
        let len = old.len() as u64;
        for (log, want) in [
            (format!("{old}{commit}"), false),
            (format!("{old}{reset}{commit}"), true),
            (format!("{old}{reset}{reset}{commit}"), true),
            // No entry for the commit, no log, or old entries dropped since.
            (old.to_owned(), false),
            (String::new(), false),
            (commit[..5].to_owned(), false),
            (format!("x{old}{reset}{commit}"), false),
        ] {
            assert_eq!(undone(log.as_bytes(), len), want, "{log:?}");
        }
        assert!(!undone(old.as_bytes(), u64::MAX));
    }

    #[test]
    fn a_reflog_tells_a_merge_that_kept_ours() {
        let ours = "a b me <m@e> 1 +0000\tmerge t: Merge made by the 'ours' strategy.\n";
        let ort = ours.replace("'ours'", "'ort'");
        for (log, commit, want) in [
            (ours.to_owned(), "b", true),
            (format!("{ort}{ours}"), "b", true),
            (format!("{ours}{ort}"), "b", false),
            (ours.to_owned(), "c", false),
            (String::new(), "b", false),
        ] {
            assert_eq!(kept_ours_whole(log.as_bytes(), commit), want, "{log:?}");
        }
    }

    #[test]
    fn render_lists_files_and_entities() {
        let f = traced(
            "m.py",
            BASE,
            &BASE.replace("return 1", "return 10"),
            &BASE.replace("return 3", "return 30"),
        );
        let note = Note {
            version: NOTE_VERSION,
            files: vec![f],
        };
        let out = render(&note);
        assert!(out.starts_with("m.py: combined (git-identical)\n"), "{out}");
        assert!(out.contains("kept ours       function f"), "{out}");
        assert!(out.contains("kept theirs     function h"), "{out}");
    }

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_head_from_files() {
        let root = std::env::temp_dir().join(format!("yonk-prov-head-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tmp = TempDir(root.clone());
        let git = tmp.0.join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).unwrap();
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let write = |p: &str, s: &str| std::fs::write(git.join(p), s).unwrap();

        assert_eq!(find_git_dir(&root.join("sub"), None), Some(git.clone()));
        write("HEAD", "ref: refs/heads/main\n");
        assert_eq!(read_head(&git, &git), None, "unborn branch");
        write(
            "packed-refs",
            &format!("# pack-refs\n{b} refs/heads/main\n"),
        );
        assert_eq!(read_head(&git, &git), Some(b.clone()), "packed");
        write("refs/heads/main", &format!("{a}\n"));
        assert_eq!(read_head(&git, &git), Some(a.clone()), "loose wins");
        write("HEAD", &format!("{b}\n"));
        assert_eq!(read_head(&git, &git), Some(b), "detached");
        write("HEAD", "ref: refs/../../etc/passwd\n");
        assert_eq!(read_head(&git, &git), None, "escaping ref");
        write("HEAD", "garbage\n");
        assert_eq!(read_head(&git, &git), None);
    }

    #[test]
    fn a_note_leaves_out_what_was_undone() {
        // (path, kept ours, resolved, same as ours in the commit, in the note)
        let cases = [
            ("merged.py", false, false, false, true),
            ("undone.py", false, false, true, false),
            ("kept.py", true, false, true, true),
            ("resolved.py", false, true, true, true),
        ];
        let note = |cases: &[(&str, bool, bool, bool, bool)]| Note {
            version: NOTE_VERSION,
            files: cases
                .iter()
                .map(|c| FileProvenance {
                    kept_ours: c.1,
                    ..traced(c.0, "", "a = 1\n", "b = 1\n")
                })
                .collect(),
        };
        let run = |cases: &[(&str, bool, bool, bool, bool)]| {
            let resolved = cases.iter().filter(|c| c.2).map(|c| c.0.to_owned());
            note(cases).without_undone(
                |path| cases.iter().any(|c| c.0 == path && c.3),
                &resolved.collect(),
            )
        };
        let got = run(&cases).expect("files are left");
        assert!(got.files.iter().all(|f| !f.kept_ours));
        let got: Vec<&str> = got.files.iter().map(|f| f.path.as_str()).collect();
        let want: Vec<&str> = cases.iter().filter(|c| c.4).map(|c| c.0).collect();
        assert_eq!(got, want);
        assert!(run(&cases[1..2]).is_none());
    }

    #[test]
    fn pending_file_appends_and_caps() {
        let root = std::env::temp_dir().join(format!("yonk-prov-pend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tmp = TempDir(root);
        let path = pending_path(&tmp.0);
        let f = FileProvenance {
            path: "a.py".to_owned(),
            strategy: "entity".to_owned(),
            decision: Decision::Ours,
            conflicts: 0,
            entities: vec![],
            head: None,
            theirs: Vec::new(),
            kept_ours: false,
            head_log: None,
        };
        append_pending(&path, &f).unwrap();
        append_pending(&path, &f).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        std::fs::write(&path, vec![b'x'; PENDING_CAP as usize + 1]).unwrap();
        append_pending(&path, &f).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
        assert!(enabled(None));
        assert!(!enabled(Some("off")));
    }
}
