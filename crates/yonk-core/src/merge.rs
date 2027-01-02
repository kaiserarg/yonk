//! Entity-level 3-way merge. Owned by `swarm/seed/040-entity-merge.md`.
//!
//! [`merge_files`] merges a file function by function:
//!
//! 1. Detect the language from the path ([`Language::from_path`]).
//! 2. Parse base, ours and theirs into entities ([`parse_entities`](crate::parse::parse_entities)) and fold
//!    the interstitials into named units: blank lines and closing braces go
//!    to the entity after them, unkeyed statements and loose comments to the
//!    entity before them, or to a unit of their own right after a class's
//!    last member (see `units`). A stand-alone section comment between two
//!    top-level definitions (`// ---- fixtures`, blank lines around it) is
//!    a unit of its own, keyed by its text, while all three versions keep
//!    it in place (see `comments`). Top-level statements with a stable key
//!    (`exports.version = ...`, `describe('x', ...)`) are units of their own
//!    ([`EntityKind::Statement`]).
//! 3. Match the units across the three versions ([`match_entities_with`],
//!    with the language pack's [`MatchOptions`]).
//! 4. Merge unit by unit: one side changed it, take that side; both changed it
//!    identically, take it; both changed it differently, run a line-level
//!    3-way merge inside the unit only (an import block is first tried as a
//!    set of statements, see [`crate::imports`]; a top-level object or dict
//!    literal whose line merge conflicts merges key by key instead, see
//!    `object_keys`; a list both sides only appended to keeps both sides'
//!    items, see `list_append`). Added on both sides with different text,
//!    or deleted on one side and changed on the other, is a conflict.
//! 5. Assemble the file in ours' layout, or in theirs' layout when only
//!    theirs moved units (so a move made by one side is kept, whichever side
//!    made it; when both sides moved units, ours' layout wins). Where both
//!    sides added units after the same anchor, ours' additions come first,
//!    then theirs'.
//!
//! Fallback is sacred: an unsupported language, a file over
//! [`MergeOptions::max_file_bytes`], a parse error in any version, duplicate
//! names that moved, a class member that would land outside its class, or a
//! clean entity merge that validation rejects ([`crate::validate`]: the result
//! no longer parses, carries a top-level line twice or loses one, defines a
//! name more often than either side, or uses a name one side removed) all go
//! to the whole-file line merge.
//! [`MergeReport::strategy`] says which path was taken.
//!
//! Whether a merge is clean doesn't depend on which side is ours: a merge
//! that can't place its units in one side's layout asks the same merge with
//! the sides swapped, which decides if it can (`either_way`).
//!
//! Yonk never adds a conflict git would not have: when the entity merge
//! leaves conflicts but git's whole-file line merge is clean, git's result is
//! returned (reported as [`FallbackReason::EntityConflict`]). "Git" is
//! `git merge-file` (the line merge with [`MergeOptions::line`]) or `git
//! merge` (merge-ort, which always diffs with histogram): either one's clean
//! result counts. The entity conflict stands only where git's clean result
//! is a false clean merge the entity merge caught: a semantic check
//! ([`crate::checks`]) flags a dangling reference or a clashing definition
//! in it, one side deleted a definition whose own code the other edited,
//! both sides edited one definition and its line merge alone conflicts,
//! the sides edited different parts of a version,
//! one side moved a definition into a block that the other deleted, or
//! git's text doesn't parse though all three versions do.
//! It also stands where stand-alone comments look alike and only `git
//! merge-file` is clean: Myers can pair such comments wrongly, so there
//! `git merge`'s result alone counts (`agreed_clean`).
//! Likewise, a parse error or an ambiguous match falls back to `git
//! merge`'s histogram result when `git merge-file`'s conflicts and it is
//! clean, unless a semantic check flags a break in it.
//! The other line fallbacks keep the result of the caller's own diff
//! algorithm (yonk-q3r5): an unsupported language or an oversized file
//! cannot be checked for breaks, and a histogram-only clean result can hide
//! a delete-versus-edit that no check sees
//! (`ts_wrapped_delete_vs_move_edit`); a result that validation rejected
//! ([`FallbackReason::InvalidResult`]) or a delete against a swapped unit
//! (`passed`) already signals that the entity merge saw a hazard. Where all
//! three versions parse, a clean line merge that doesn't is a conflict,
//! whatever path took it (`refuse_unparsed`). Callers
//! that replace `git merge` (the merge driver, the Node binding) diff with
//! histogram, so for them every fallback already is `git merge`'s result.
//!
//! Git's clean text wins: when the entity merge is clean, git's line merge
//! (either one, as above) is clean too and the texts differ, git's text is the
//! result ([`MergeReport::git_text_taken`]). So where git merges cleanly the
//! answer is git's text or a conflict, never a third text: a unit put in
//! another place than git's was three wrong clean merges on December 30, 2026.
//! Git's text is not taken where a check finds it broken: the tests above, a
//! definition out of its scope, a definition, statement or import that both
//! sides added and git has twice, a side's edit in another definition than it
//! was made to (`misplaced_edit`), a change on the
//! wrong side of a look-alike comment, a name that lost its binding, or a text
//! that doesn't parse. Then the entity merge's text stands if the same checks
//! find nothing in it, else the whole file conflicts. One difference stays by
//! the owner's decision: the entity merge drops blank lines that git leaves
//! where a side deleted a definition (`git_text::only_tidier`).
//!
//! Where git conflicts there is no such text to compare with, so the lines of
//! a clean result are counted (`lines_kept`), and git's conflict is the answer
//! if a deleted line is back or a line is doubled or lost
//! ([`FallbackReason::LinesNotKept`]).
//!
//! A broken local, loop or `catch` variable (`checks::locals_ecma`) forces no
//! conflict by itself. But top-level code is folded into the definition before
//! it, so if one side deletes that definition and both edit the code, the
//! entity merge already conflicts, and the finding keeps that conflict: git's
//! clean text is known to be broken (bead yonk-u4red).
//!
//! When no unit was added, deleted, moved or renamed on either side, the
//! whole-file line merge is clean and no definition both sides changed was
//! caught by `entity_caught`, that line merge is returned as is, so the
//! output is byte-identical to `git merge-file`; this path is reported as
//! [`MergeStrategy::GitIdentical`] so `bench` can count it apart from real
//! entity merges.

use crate::line::{self, Labels};
use crate::matching::{
    match_entities_unless, match_entities_with, Change, EntityChange, MatchOptions, Side, Sources,
};
#[cfg(test)]
use crate::parse::parse_entities;
use crate::parse::{parse_for_merge_many, parse_with_tree, ParseError, Parsed, BLOCK_SEP};
use crate::parse::{split_member, KeepWhole, ParseThreads};
use crate::structured::{bump, with_bump_policy};
#[cfg(test)]
use crate::validate::blocks_kept;
use crate::validate::loose_lines_conserved;
use crate::validate::{self, loose_lines, Inputs, LooseLine};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub use crate::validate::Rejection;

/// Options for a single file merge.
#[derive(Debug, Clone)]
pub struct MergeOptions {
    /// Files larger than this use line-level fallback.
    pub max_file_bytes: usize,
    /// Conflict style and marker size for every conflict this merge writes,
    /// whether from the whole-file line merge, a line merge inside a unit,
    /// or a conflict between whole units (git's `merge.conflictStyle` and
    /// `%L`).
    pub line: line::MergeOptions,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            max_file_bytes: 1024 * 1024,
            line: line::MergeOptions::default(),
        }
    }
}

/// Result of merging one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Merged cleanly; contains the merged file contents.
    Clean(String),
    /// Real conflicts remain; contents include conflict markers.
    Conflict { merged: String, conflicts: usize },
}

impl MergeOutcome {
    /// The merged text, with conflict markers if any.
    pub fn text(&self) -> &str {
        match self {
            MergeOutcome::Clean(s) => s,
            MergeOutcome::Conflict { merged, .. } => merged,
        }
    }

    /// Number of conflict blocks (0 when clean).
    pub fn conflicts(&self) -> usize {
        match self {
            MergeOutcome::Clean(_) => 0,
            MergeOutcome::Conflict { conflicts, .. } => *conflicts,
        }
    }
}

/// Which path a merge took, so `bench` can count them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MergeStrategy {
    /// One side unchanged, or both sides identical: no merge needed.
    Trivial,
    /// Merged entity by entity.
    Entity,
    /// Parsed into entities, found no structural change (no entity added,
    /// deleted, moved or renamed), git's line merge was clean, and no
    /// definition both sides changed was caught by `entity_caught`, so git's
    /// output was returned byte for byte. Or the entity merge was clean with
    /// another text than git's, and git's was taken
    /// ([`MergeReport::git_text_taken`]); a structured merge too.
    GitIdentical,
    /// Whole-file line-level merge, for the given reason.
    Line(FallbackReason),
}

/// Why a merge fell back to the whole-file line merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FallbackReason {
    /// The path's language has no entity parser.
    UnsupportedLanguage,
    /// A version exceeds [`MergeOptions::max_file_bytes`].
    TooLarge,
    /// A version failed to parse into entities (a syntax error, or no tree).
    ParseError,
    /// A version's parse ran over its work or time budget and was cancelled
    /// ([`ParseError::Cancelled`]): the
    /// file may well be valid, just too slow to parse here (often a big file
    /// on a loaded machine), so it is reported apart from a parse error.
    ParseCancelled,
    /// The entity merge was clean but validation rejected its result
    /// (see [`crate::validate`]); the [`Rejection`] says why.
    InvalidResult(Rejection),
    /// Entity identity is ambiguous: duplicate names (`#n` keys) changed
    /// structurally, a class member would land outside its class, one side
    /// moved code into another unit (wrapped a function in a block) or moved
    /// a unit that the other side deleted, and git's line merge conflicts
    /// there, or one side deleted a unit the other swapped with a neighbour,
    /// or units sharing a line (`x = 1; y = 2`) cannot safely be joined, or a
    /// clean merge put a change on the wrong side of a look-alike comment.
    Ambiguous,
    /// The entity merge left conflicts, but git's whole-file line merge
    /// (`git merge-file`'s, or the histogram one `git merge` runs) was clean
    /// and not a false clean merge the entity merge caught (see the module
    /// docs), so git's result was used: Yonk never conflicts where git
    /// would not. Benchmarks count this as "line-preferred".
    EntityConflict,
    /// The file merged cleanly, but added code uses an entity in conflict
    /// in another file. The driver kept Git’s line conflict in `cross_file_links`.
    CrossFileConflict,
    /// The entity merge was clean where git conflicts, but a line that a side
    /// deleted was back, or a line was there too often or not at all
    /// (`lines_kept`), so git's conflict was used.
    LinesNotKept,
}

/// A merge result plus the path that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeReport {
    pub outcome: MergeOutcome,
    pub strategy: MergeStrategy,
    /// Import blocks merged as a set of statements
    /// ([`crate::imports::merge_imports`]) instead of line by line; only
    /// nonzero for [`MergeStrategy::Entity`].
    pub import_sets: usize,
    /// Entity counts, for merges that went entity by entity
    /// ([`MergeStrategy::Entity`] and [`MergeStrategy::GitIdentical`]);
    /// `None` for trivial merges and line fallbacks.
    pub entities: Option<EntityCounts>,
    /// Conflict blocks git's whole-file line merge leaves on the same inputs,
    /// when the merge already knows it without extra work: trivial and
    /// git-identical merges (0), line fallbacks (their own count), entity
    /// merges and structured merges (which are compared with git's, but for the
    /// formats that keep their own rule). `None`
    /// means finding out takes one more line merge, which callers that need
    /// it (stats) run themselves.
    pub line_conflicts: Option<usize>,
    /// Semantic breaks caught: findings (a dangling reference or a clashing
    /// definition, not a both-edited review hint) in git's clean line merge
    /// of these inputs, which Yonk therefore refused and kept as a conflict,
    /// or, where Yonk keeps git's clean result (a name one side deleted as a
    /// definition and the other still uses: never worse than git), flagged
    /// on it. A top-level literal both sides added one key to with
    /// different entries (git's clean result holds the key twice, see
    /// `literal_clashes`) counts too: a clashing definition. 0 for every
    /// other merge. Recorded in `stats.jsonl` as `breaks`.
    pub breaks: usize,
    /// Git's line merge of these inputs is clean, but Yonk kept a conflict
    /// although no semantic check found a break ([`Self::breaks`] is 0):
    /// the false clean merges git makes that the entity merge catches by
    /// structure alone (an edit to a definition the other side deleted or
    /// moved, a keyed statement both sides added differently, overlapping
    /// edits git's whole-file merge lined up differently), or a clean Myers
    /// merge between look-alike comments where histogram, as `git merge`
    /// runs it, conflicts, or a clean merge that puts a change on the wrong
    /// side of a look-alike comment, or one that doesn't parse though all
    /// three versions do. Not counted as
    /// breaks, since nothing shows git's result is wrong, only that it hides
    /// a conflict. Recorded in `stats.jsonl` as `refused_clean`.
    pub refused_clean: bool,
    /// A config file (JSON config, TOML) whose key-level merge found a key
    /// both sides changed differently, while git's line merge of the file
    /// was clean: Yonk keeps git's result (never worse than git) and says so
    /// as a warning. Holds the clashing key (a dotted path such as
    /// `compilerOptions.target`), or an empty string when the format cannot
    /// name it. `None` for every other merge.
    pub config_clash: Option<String>,
    /// For a TOML file whose clean git line merge defines a key twice (a
    /// break Yonk kept as a conflict, `breaks == 1`): the dotted key. `None`
    /// for every other merge. See [`Self::config_break_finding`].
    pub config_break: Option<String>,
    /// Yonk's own merge was clean, and so was git's with another text: git's
    /// text is the result (see "Git's clean text wins" in the module docs).
    /// The strategy is then [`MergeStrategy::GitIdentical`]. Recorded in
    /// `stats.jsonl` as `git_text_taken`.
    pub git_text_taken: bool,
}

impl MergeReport {
    /// The break [`Self::config_break`] names as a finding, for the CLI and
    /// wasm to print alike. `None` unless the merge is still a conflict.
    pub fn config_break_finding(&self) -> Option<crate::checks::Finding> {
        let key = self.config_break.as_deref()?;
        if self.outcome.conflicts() == 0 {
            return None;
        }
        let what = if key.is_empty() {
            "a TOML key".to_owned()
        } else {
            format!("TOML key `{key}`")
        };
        Some(crate::checks::Finding {
            path: None,
            kind: crate::checks::FindingKind::DuplicateDefinition,
            symbol: key.to_owned(),
            side: None,
            message: format!("git's line merge defines {what} twice (not valid TOML)"),
        })
    }
}

/// How many entities an entity-level merge saw and how each was touched.
/// Interstitial units (blank lines, loose comments, unkeyed top-level
/// statements) are not counted. Cheap: counted from the match the merge builds anyway.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct EntityCounts {
    /// Named entities across the three versions (each matched entity once).
    #[serde(default)]
    pub total: usize,
    /// Changed (modified, added, deleted, moved or renamed) by ours only.
    #[serde(default)]
    pub ours: usize,
    /// Changed by theirs only.
    #[serde(default)]
    pub theirs: usize,
    /// Changed by both sides: identically, merged inside the entity, or
    /// left conflicted.
    #[serde(default)]
    pub both: usize,
    /// Entities left with a conflict block.
    #[serde(default)]
    pub conflicted: usize,
}

impl EntityCounts {
    /// Count a match; `conflicted` starts at 0.
    fn from_changes(changes: &[EntityChange]) -> Self {
        let mut n = Self::default();
        for c in changes
            .iter()
            .filter(|c| c.kind != EntityKind::Interstitial)
        {
            n.total += 1;
            match (c.ours.change.is_changed(), c.theirs.change.is_changed()) {
                (true, true) => n.both += 1,
                (true, false) => n.ours += 1,
                (false, true) => n.theirs += 1,
                (false, false) => {}
            }
        }
        n
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MergeError {
    /// Kept for API compatibility; [`merge_files`] no longer returns it.
    #[error("entity-level merge is not implemented yet (see swarm backlog)")]
    NotImplemented,
}

/// Merge three versions of a file. See the module docs for the algorithm.
pub fn merge_files(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Result<MergeOutcome, MergeError> {
    merge_files_report(path, base, ours, theirs, opts).map(|r| r.outcome)
}

/// [`merge_files`], also reporting which [`MergeStrategy`] was used.
pub fn merge_files_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Result<MergeReport, MergeError> {
    merge_files_traced(path, base, ours, theirs, opts, None)
}

/// [`merge_files_report`], also recording which side won in each entity
/// into `trace` (see [`crate::provenance`]). The trace is filled only when
/// the merge went entity by entity; it stays empty otherwise.
pub fn merge_files_traced(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
    trace: Option<&mut crate::provenance::Trace>,
) -> Result<MergeReport, MergeError> {
    if ours == theirs || theirs == base {
        return Ok(report(
            MergeOutcome::Clean(ours.to_owned()),
            MergeStrategy::Trivial,
        ));
    }
    if ours == base {
        return Ok(report(
            MergeOutcome::Clean(theirs.to_owned()),
            MergeStrategy::Trivial,
        ));
    }
    // Git's line merge of the file runs once, whoever asks for it.
    let _runs = git_text::Scope::new(base, ours, theirs);
    let fallback = |reason| Ok(line_report(base, ours, theirs, &opts.line, reason));
    if let Some(r) = crate::structured::merge_report(path, base, ours, theirs, opts) {
        return Ok(r);
    }

    let Some(lang) = Language::from_path(path) else {
        return fallback(FallbackReason::UnsupportedLanguage);
    };
    // A merge that took the higher version can be refused further on: only
    // the bumps the result holds are the caller's to report.
    let (r, bumps) = with_bump_policy(bump::policy(), || {
        merge_code(path, lang, base, ours, theirs, opts, trace)
    });
    let r = r?;
    for b in version::standing(bumps, &r.outcome, opts.line.marker_size) {
        bump::record(&b.key, &b.ours, &b.theirs, b.taken);
    }
    Ok(r)
}

/// [`merge_files_traced`] for a file in `lang`.
fn merge_code(
    path: &Path,
    lang: Language,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
    trace: Option<&mut crate::provenance::Trace>,
) -> Result<MergeReport, MergeError> {
    let src = Sources { base, ours, theirs };
    if [base, ours, theirs]
        .iter()
        .any(|s| s.len() > opts.max_file_bytes)
    {
        let r = line_report(base, ours, theirs, &opts.line, FallbackReason::TooLarge);
        let r = refuse_misplaced(lang, src, &opts.line, r, trace);
        return Ok(refuse_revived_comment(lang, src, &opts.line, r));
    }
    // Parsing is most of a merge's cost: the three versions parse at once,
    // once each: the entities as the plain parse has them, the tree (both
    // for the semantic checks, which then parse only the merged text, bead
    // yonk-3kdk), and the entities with repeated statements kept as units
    // (see `groups`).
    let parsed = parse_for_merge_many(lang, [base, ours, theirs]);
    let [Ok((pb, gb)), Ok((po, go)), Ok((pt, gt))] = parsed else {
        // Git's whole-file line merge: `git merge-file`'s, or `git merge`'s
        // when only that one is clean.
        let reason = parse_failure_reason(&parsed);
        let r = git_line_report(lang, base, ours, theirs, &opts.line, reason);
        let r = refuse_misplaced(lang, src, &opts.line, r, trace);
        return Ok(refuse_revived_comment(lang, src, &opts.line, r));
    };
    let parses = [&pb, &po, &pt];
    // A type splits into its members only if they allow it in all three
    // versions; else all are parsed again, here, with such types whole.
    if !KeepWhole::active() {
        let whole = types_kept_whole(lang, parses, src);
        if !whole.is_empty() {
            let _whole = KeepWhole::new(whole);
            return crate::parse::with_parse_threads(ParseThreads::Serial, || {
                merge_files_traced(path, base, ours, theirs, opts, trace)
            });
        }
    }
    let grouped = [gb, go, gt];
    let Some(shown) = hidden_members_csharp::shown(lang, src, parses) else {
        return merge_parsed(lang, src, parses, grouped, opts, trace, &mut || true);
    };
    let policy = bump::policy();
    let clean = || shown_merge_clean(path, lang, &shown, opts, policy);
    // Most merges that conflict do so in git's line merge too, and never ask.
    if !line_merge(base, ours, theirs, &opts.line).is_clean() {
        let mut shown_clean = || clean();
        return merge_parsed(lang, src, parses, grouped, opts, trace, &mut shown_clean);
    }
    // The merge of the shown members takes as long as this one, and a clean
    // merge needs both: they run side by side.
    let size = shown.iter().map(String::len).sum();
    crate::parse::beside(size, clean, |clean| {
        let mut shown_clean = || clean().unwrap_or(false);
        merge_parsed(lang, src, parses, grouped, opts, trace, &mut shown_clean)
    })
}

/// [`merge_code`] from the parses of the three versions. `shown_clean` tells
/// whether the members of C# types that an `#if` hides merge clean too.
fn merge_parsed(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    grouped: [Vec<Entity>; 3],
    opts: &MergeOptions,
    mut trace: Option<&mut crate::provenance::Trace>,
    shown_clean: &mut dyn FnMut() -> bool,
) -> Result<MergeReport, MergeError> {
    let Sources { base, ours, theirs } = src;
    let traced = trace.as_deref_mut();
    let r = either_way::merge(lang, src, parses, grouped, opts, traced)?;
    let r = whole_file_rules(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_by_changes(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let mut r = refuse_hidden(src, &opts.line, r, trace.as_deref_mut(), shown_clean);
    // A version with an error the grammar let pass (a Python `def` without a
    // body) has units that don't hold what they seem to, so a clean result
    // can have code where neither side put it: the line merge decides, as for
    // any syntax error. A conflict stays: the line merge could clear one that
    // is right, such as an edit in a class whose `class` line is gone.
    if matches!(r.outcome, MergeOutcome::Clean(_)) && crate::parse::missed_error(lang, parses) {
        if let Some(trace) = trace.as_deref_mut() {
            *trace = Default::default();
        }
        let reason = FallbackReason::ParseError;
        r = git_line_report(lang, base, ours, theirs, &opts.line, reason);
    } else {
        r = refuse_unparsed(lang, src, &opts.line, r, trace.as_deref_mut());
    }
    let r = refuse_strayed(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_misplaced(lang, src, &opts.line, r, trace.as_deref_mut());
    let r = refuse_between_copies(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_rival_constants(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_lost_using(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_rewrapped_enum(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_rival_starts(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_renamed_member(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    let r = refuse_captured_import(lang, src, parses, &opts.line, r, trace.as_deref_mut());
    // First, as its conflict is smaller than git's. Git's text needs it too.
    let r = refuse_revived_comment(lang, src, &opts.line, r);
    let r = refuse_line_counts(lang, src, parses, &opts.line, r, trace);
    Ok(match r.strategy {
        MergeStrategy::Line(FallbackReason::LinesNotKept) => {
            refuse_revived_comment(lang, src, &opts.line, r)
        }
        _ => r,
    })
}

/// [`crate::parse::types_kept_whole`] of three TypeScript versions.
fn types_kept_whole(lang: Language, parses: [&Parsed; 3], src: Sources) -> HashSet<String> {
    if !matches!(lang, Language::TypeScript | Language::Tsx) {
        return HashSet::new();
    }
    let entities = parses.map(|p| p.entities.as_slice());
    crate::parse::types_kept_whole(roots(parses, src), entities)
}

/// The tree and the text of each version.
fn roots<'a>(parses: [&'a Parsed; 3], src: Sources<'a>) -> [(tree_sitter::Node<'a>, &'a str); 3] {
    let [b, o, t] = parses.map(|p| p.tree.root_node());
    [(b, src.base), (o, src.ours), (t, src.theirs)]
}

/// The whole TypeScript types that both sides changed and must conflict in
/// ([`crate::parse::rival_types`]).
fn rival_whole_types(
    lang: Language,
    changes: &[EntityChange],
    parses: [&Parsed; 3],
    src: Sources,
) -> Vec<usize> {
    let both = |c: &EntityChange| {
        c.kind == EntityKind::Type
            && c.ours.change == Change::Modified
            && c.theirs.change == Change::Modified
    };
    if !matches!(lang, Language::TypeScript | Language::Tsx) || !changes.iter().any(both) {
        return Vec::new();
    }
    let rivals = crate::parse::rival_types(roots(parses, src));
    let named = |c: &EntityChange| {
        let name = family(&c.name);
        rivals.contains(name.rsplit_once('/').map_or(name, |(_, last)| last))
    };
    (changes.iter().enumerate())
        .filter(|(_, c)| both(c) && named(c))
        .map(|(i, _)| i)
        .collect()
}

/// Why parsing the three versions failed: [`FallbackReason::ParseCancelled`]
/// when any parse was cancelled (its outcome is unknown, so a syntax error
/// elsewhere does not make it a parse error), else
/// [`FallbackReason::ParseError`]. A version skipped because another one
/// failed first ([`ParseError::Skipped`], bead yonk-hnf5) adds nothing: the
/// other version's error decides.
fn parse_failure_reason<T>(results: &[Result<T, ParseError>]) -> FallbackReason {
    if results
        .iter()
        .any(|r| matches!(r, Err(ParseError::Cancelled(_))))
    {
        FallbackReason::ParseCancelled
    } else {
        FallbackReason::ParseError
    }
}

/// The entity merge, with the closer of an empty class that one side added as
/// a unit of its own, so the other side's code can't land between its braces.
/// The loose code around such a class then pairs with less, and one side's
/// delete or edit of it can pass for code the other side added. So when that
/// result is in doubt ([`split_end::Doubt`]), the merge without those units
/// runs too, and the less doubtful one stands. A side that also renamed or
/// deleted a class gets those units only when the result is clean but
/// doubtful without them, or was refused for code in the wrong place, and is
/// clean without a doubt with them: its added class can be the renamed one.
/// The same goes for reading that class as a deleted and an added one
/// ([`split_end::Empties::Unpaired`]): what the other side added after the
/// old class otherwise goes along to the new one's place. And for the closer
/// of an added class with members on such a side
/// ([`split_end::Empties::WithMembers`]), which otherwise ends up after a class
/// the other side adds there, with a blank line before it. When none of them
/// is free of doubt and the clean one has code in an order that no side asked
/// for ([`split_end::misordered`]), the merge conflicts.
fn merge_with_empty_ends(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    grouped: Option<[Vec<Entity>; 3]>,
    opts: &MergeOptions,
    trace: Option<&mut crate::provenance::Trace>,
) -> Result<MergeReport, MergeError> {
    use split_end::{Doubt, Empties};
    let Sources { base, ours, theirs } = src;
    let [pb, po, pt] = parses.map(|p| p.entities.as_slice());
    let calls = Default::default();
    let splits = |empties| split_end::splits_more([(pb, base), (po, ours), (pt, theirs)], empties);
    // Every class that `Added` or `BesideRenamed` splits, these two split too,
    // but neither covers the other: `WithMembers` alone splits added classes
    // with members, `Unpaired` alone an empty one after a class of base. A
    // class on one line (`class E {}`) has no closer to split, but it can
    // still be taken for a deleted one, renamed and moved.
    if !splits(Empties::WithMembers)
        && !splits(Empties::Unpaired)
        && !split_end::replaces_class([pb, po, pt])
    {
        return entity_merge(
            lang,
            src,
            parses,
            grouped,
            calls,
            Empties::None,
            opts,
            trace,
        );
    }
    let doubt = |r: &MergeReport| match &r.outcome {
        MergeOutcome::Clean(text) => split_end::doubt(lang, src, [pb, po, pt], text),
        MergeOutcome::Conflict { .. } => match r.strategy {
            MergeStrategy::Line(FallbackReason::InvalidResult(Rejection::MisplacedCode)) => {
                Doubt::Refused
            }
            _ => Doubt::Conflict,
        },
    };
    let run = |empties| {
        let mut own = trace.is_some().then(crate::provenance::Trace::default);
        let (grouped, calls) = (grouped.clone(), Default::default());
        entity_merge(
            lang,
            src,
            parses,
            grouped,
            calls,
            empties,
            opts,
            own.as_mut(),
        )
        .map(|r| (doubt(&r), r, own))
    };
    let first = if splits(Empties::Added) {
        Empties::Added
    } else {
        Empties::None
    };
    let mut best = run(first)?;
    let doubtful = best.0 > Doubt::Conflict;
    if first == Empties::Added && best.0 != Doubt::None {
        let without = run(Empties::None)?;
        if without.0 < best.0 {
            best = without;
        }
    }
    // Also when a conflict only stands in for a doubtful result. Either gives
    // way only to a merge without any doubt: nothing out of order, and each
    // blank line in its place.
    if doubtful && best.0 != Doubt::None {
        let mut conflict = None;
        for empties in [
            Empties::BesideRenamed,
            Empties::WithMembers,
            Empties::Unpaired,
        ] {
            let other = run(empties)?;
            if other.0 == Doubt::None {
                best = other;
                break;
            }
            if other.0 == Doubt::Conflict {
                conflict.get_or_insert(other);
            }
        }
        // Nothing explains code in another order than a side wrote it in when
        // neither side moved any: never clean. Last, so that no reading can
        // undo this conflict.
        let wrong = match &best.1.outcome {
            MergeOutcome::Clean(text) => split_end::misordered(src, text),
            MergeOutcome::Conflict { .. } => false,
        };
        if wrong {
            best = conflict.unwrap_or_else(|| {
                let r = refused(src, &opts.line, best.1, None);
                (Doubt::Conflict, r, best.2.map(|_| Default::default()))
            });
        }
    }
    if let (Some(trace), Some(own)) = (trace, best.2) {
        *trace = own;
    }
    Ok(best.1)
}

/// The entity merge of a supported file, from its parses. With `grouped`
/// (each version's entities with repeated top-level statements kept, see
/// `groups`), those statements are units of their own, paired by order
/// where that is safe; when keeping them would make the merge fall back,
/// or come out clean but doubtful, it runs again without them, from the
/// plain parse's entities: exactly the merge without groups. That run gets
/// the `calls` the first one found in the groups (empty in the first).
/// `empties` keeps the closer of an empty class one side added as a unit
/// of its own (see [`merge_with_empty_ends`]).
#[allow(clippy::too_many_arguments)]
fn entity_merge(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    grouped: Option<[Vec<Entity>; 3]>,
    mut calls: [Vec<groups::Call>; 3],
    empties: split_end::Empties,
    opts: &MergeOptions,
    mut trace: Option<&mut crate::provenance::Trace>,
) -> Result<MergeReport, MergeError> {
    let Sources { base, ours, theirs } = src;
    let fallback = |reason| Ok(line_report(base, ours, theirs, &opts.line, reason));
    let git_fallback = |reason| {
        Ok(git_line_report(
            lang, base, ours, theirs, &opts.line, reason,
        ))
    };
    let [pb, po, pt] = parses;
    // A container in another form in one input (a test suite split into
    // its cases in one version, one statement in another): the units
    // can't pair, so the line merge decides. So it does for code both
    // sides added at one place that likely clashes (rival test cases)
    // that the merge can't conflict unit by unit (bead yonk-ysd4). Its
    // result is checked like every other fallback's (bead yonk-bg5d).
    let form = lang.form_changed(&[&pb.entities, &po.entities, &pt.entities]);
    let versions = [&pb.entities[..], &po.entities, &pt.entities];
    let rivals = lang
        .rival_adds(&versions)
        .or_else(|| rivals_beside_shared_suites(lang, versions, ours, theirs));
    let early = form || rivals.is_none();
    let grouped = grouped.filter(|_| !early);
    // The merge folds copies of the entities into units.
    let (mut b, mut o, mut t) = (
        pb.entities.clone(),
        po.entities.clone(),
        pt.entities.clone(),
    );
    // Such a suite is one statement in every version for the checks, or
    // its members would look deleted.
    let collapsed = if form {
        suites_in_two_forms([&b, &o, &t])
    } else {
        HashSet::new()
    };
    for (v, text) in [(&mut b, base), (&mut o, ours), (&mut t, theirs)] {
        collapse_suites(v, text, &collapsed);
    }
    unkey_emptied_blocks([&mut b, &mut o, &mut t]);
    // Lines between units, as the plain parse has them (grouped statements
    // included): what a clean result must conserve.
    let loose = (
        loose_lines(&b, base),
        loose_lines(&o, ours),
        loose_lines(&t, theirs),
    );
    // Without groups every one of their calls is folded, not just the
    // unstable groups'.
    let refold = grouped.is_none();
    // Repeated statements are units of their own, paired by order, only in
    // the groups where that is safe (see `groups`).
    if let Some([mut rb, mut ro, mut rt]) = grouped {
        unkey_emptied_blocks([&mut rb, &mut ro, &mut rt]);
        let unstable: HashSet<String> = groups::unstable([(&rb, base), (&ro, ours), (&rt, theirs)])
            .into_iter()
            .map(str::to_owned)
            .collect();
        calls = groups::calls([&rb, &ro, &rt], &unstable);
        let pick = |e: &Entity| unstable.contains(family(&e.name));
        (b, o, t) = (
            groups::fold(rb, pick),
            groups::fold(ro, pick),
            groups::fold(rt, pick),
        );
    }
    // Whether any group is kept: a retry without them can then do better.
    let kept = [&b, &o, &t].iter().any(|v| v.iter().any(groups::grouped));
    macro_rules! retry {
        () => {
            entity_merge(lang, src, parses, None, calls, empties, opts, trace)
        };
    }
    // Each version's named entities, before folding: the code itself,
    // without the statements folded into its unit (see `entity_caught`).
    let cores = [&b, &o, &t].map(|v| {
        v.iter()
            .filter(|e| e.kind != EntityKind::Interstitial)
            .map(|e| e.span.clone())
            .collect::<Vec<_>>()
    });
    // A `.ts` file that parsed only as TSX may hold JSX (see `whitespace`).
    let ts: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
    let plain_ts = lang == Language::TypeScript && parses.iter().all(|p| *p.tree.language() == ts);
    // Go methods sit at top level; TS/JS and Python methods nest in a class.
    let nested = lang.nests_members();
    // Section comments are units of their own only while that is safe for
    // all three versions (see `comments`).
    let openers = comments::openers(lang);
    let ends = split_end::split_ends([(&b, base), (&o, ours), (&t, theirs)], empties);
    let shared_closers =
        [(&b, base), (&o, ours), (&t, theirs)].map(|(v, s)| split_end::shared_closers(v, s));
    let member_closer_moved =
        split_end::member_closer_moved([(&b, base), (&o, ours), (&t, theirs)]);
    let emptied = emptied_openers([&b, &o, &t], [base, ours, theirs]);
    let (mut b, mut o, mut t) = (
        units_with_ends(b, base, nested, openers, &emptied, &ends),
        units_with_ends(o, ours, nested, openers, &emptied, &ends),
        units_with_ends(t, theirs, nested, openers, &emptied, &ends),
    );
    let stable = openers.is_none() || comments::stable(&b, &o, &t);
    // Nor is folding them always safe: where both sides changed the code
    // around a comment, the line merge decides (bead yonk-sf1ln). Acted on
    // below, once its result can be checked.
    let contested = openers.is_some_and(|openers| {
        let core_ends = cores.each_ref().map(|v| v.last().map(|r| r.end));
        let units: [&[Entity]; 3] = [&b, &o, &t];
        comments::unsafe_to_fold(units, [base, ours, theirs], core_ends, openers, stable)
    });
    if !stable {
        for v in [&mut b, &mut o, &mut t] {
            comments::join(v);
        }
    }
    let unplaced = only_code::as_header(parses, src, &b, &loose.0, [&mut o, &mut t]);
    let joined =
        shared_line::join([&mut b, &mut o, &mut t], [base, ours, theirs]).unwrap_or_default();
    left_behind::name_header((&b, base, &cores[0]), (&mut o, ours), (&mut t, theirs));
    let match_opts = MatchOptions::for_language(lang);
    let unpair = empties == split_end::Empties::Unpaired;
    let changes = go_interface_methods::replaced_embeds_once(
        lang,
        match_entities_unless(&b, &o, &t, src, &match_opts, unpair),
        [(&o, ours), (&t, theirs)],
    );
    // Whether `text` holds the code outside every definition as a 3-way
    // merge would. Class closers are left out: they move with a rename.
    let loose_kept = |text: &str| {
        let Ok(mut result) = crate::parse::parse_entities(lang, text) else {
            return false;
        };
        collapse_suites(&mut result, text, &collapsed);
        let emptied = emptied_blocks(&[&pb.entities, &po.entities, &pt.entities, &result]);
        unkey(&mut result, &emptied);
        let [b, o, t, out] = [&loose.0, &loose.1, &loose.2, &loose_lines(&result, text)].map(|m| {
            m.iter()
                .filter(|((owner, _), _)| owner.is_empty())
                .map(|((_, line), n)| (*line, *n))
                .collect::<HashMap<_, _>>()
        });
        loose_lines_conserved(&b, &o, &t, &out)
    };
    // Whether `text` holds every definition, by kind and scoped name, as
    // often as a 3-way merge would.
    let placed = |text: &str, renamed: &HashMap<&str, &str>| {
        let Ok(result) = crate::parse::parse_entities(lang, text) else {
            return false;
        };
        definitions_placed(
            [&pb.entities, &po.entities, &pt.entities].map(|v| v.as_slice()),
            &result,
            renamed,
        )
    };
    // Whether a clean result has a key, case or method both sides added twice
    // in one object literal, `switch` or Go interface, wherever that is (see
    // `doubled_entry`).
    let doubles = |text: &str| doubled_entry(lang, [base, ours, theirs], text);
    // Whether a conflicted result has a member twice in a Go type that a side
    // renamed, outside the markers (see `go_renamed_members`).
    let renamed_doubles = |text: &str| {
        let size = opts.line.marker_size;
        go_renamed_members::doubled(lang, [base, ours, theirs], [&b, &o, &t], text, size)
    };
    // Whether a definition both sides changed gets such a key or case when
    // merged by itself. Git's line merge of the file can hide that: it may put
    // one of the entries in similar code that a side added elsewhere.
    let units_hold = |changes: &[EntityChange], wrong: &UnitCheck| {
        changes.iter().any(|c| {
            if !c.ours.change.is_changed() || !c.theirs.change.is_changed() {
                return false;
            }
            fn text<'a>(units: &[Entity], from: &'a str, i: Option<usize>) -> Option<&'a str> {
                from.get(units.get(i?)?.span.clone())
            }
            let (Some(b), Some(o), Some(t)) = (
                text(&b, base, c.base),
                text(&o, ours, c.ours.index),
                text(&t, theirs, c.theirs.index),
            ) else {
                return false;
            };
            let m = line_merge(b, o, t, &opts.line);
            m.is_clean() && wrong(lang, c.kind, [b, o, t], &m.text)
        })
    };
    let unit_doubles = |changes: &[EntityChange]| units_hold(changes, &doubled_key);
    // `doubles` of a clean merge of the file, or `unit_doubles`. A unit is not
    // searched again for names that the whole file was searched for.
    let doubles_anywhere = |text: &str, changes: &[EntityChange]| {
        if lang.name() != "csharp" {
            return doubles(text) || unit_doubles(changes);
        }
        let found = doubled_csharp::look(lang, &doubled_csharp::ALL, [base, ours, theirs], text);
        found == doubled_csharp::Found::Twice
            || git_text::imports_clash(lang, [base, ours, theirs], text)
            || array_fields::misplaced(lang, [base, ours, theirs], text)
            || units_hold(changes, &|lang, kind, texts, merged| {
                let known = found == doubled_csharp::Found::Nothing
                    && doubled_csharp::is_part(lang, merged, text);
                match known {
                    true => doubled_key_past_names(lang, kind, texts, merged),
                    false => doubled_key(lang, kind, texts, merged),
                }
            })
    };
    // Whether git put a side's edit in another definition than that side did.
    let misplaced_edit = |changes: &[EntityChange], text: &str| {
        misplaced_edit::misplaced_edit(lang, src, parses, changes, [&b, &o, &t], text)
    };
    // Git can attach an addition or an edit to the preceding container, or
    // leave a conflict that replaces its header without replacing its body.
    let check_parents = |r: MergeReport, changes: &[EntityChange], mixed: bool| {
        let unsafe_result = match &r.outcome {
            MergeOutcome::Clean(text) => {
                mixed
                    || entity_caught(
                        lang,
                        changes,
                        [&b, &o, &t],
                        parses,
                        src,
                        &cores,
                        &opts.line,
                        &loose_kept,
                        &placed,
                        text,
                    )
            }
            // A conflict elsewhere in the file can leave a doubled key
            // or case outside the markers.
            MergeOutcome::Conflict { merged, .. } => {
                unit_doubles(changes)
                    || renamed_doubles(merged)
                    || safe_parent_conflict(
                        lang,
                        src,
                        [&b, &o, &t],
                        changes,
                        merged,
                        opts.line.marker_size,
                    )
                    .is_none()
            }
        };
        if !unsafe_result {
            return r;
        }
        // A refused conflict is redone around the units both sides changed,
        // so one side's edits elsewhere stay out of it. A refused clean
        // result conflicts as a whole: what git got wrong may be anywhere.
        let localize = |whole_units| {
            let units = [&b[..], &o[..], &t[..]];
            localized::localized(lang, src, parses, units, changes, &opts.line, whole_units).filter(
                |m| {
                    let size = opts.line.marker_size;
                    // A misplaced list item conflicts in the localized result.
                    !units_hold(changes, &repeated_key)
                        && !renamed_doubles(&m.text)
                        && safe_parent_conflict(lang, src, units, changes, &m.text, size).is_some()
                },
            )
        };
        let whole = match r.outcome {
            // Contested comments: a header merged alone by lines can bring a
            // deleted comment back outside the markers.
            MergeOutcome::Conflict { .. } if !contested => {
                localize(false).or_else(|| localize(true))
            }
            _ => None,
        }
        .unwrap_or_else(|| whole_file_conflict(base, ours, theirs, &opts.line));
        MergeReport {
            refused_clean: r.outcome.conflicts() == 0 || r.refused_clean,
            outcome: MergeOutcome::Conflict {
                merged: whole.text,
                conflicts: whole.conflicts,
            },
            ..r
        }
    };
    // Whether `git merge-file` or `git merge` is clean, for the rare rule
    // that asks.
    let line_clean = std::cell::OnceCell::new();
    let line_clean = || {
        *line_clean.get_or_init(|| {
            let lm = line_merge(base, ours, theirs, &opts.line);
            git_clean(lm, base, ours, theirs, &opts.line).is_some()
        })
    };
    // The units git must not merge clean: versions both sides bumped in part,
    // Go maps both sides added one key to under two names, and members of a
    // container the other side replaced. And Go constants both sides give
    // another expression to repeat.
    let mixed_units = |changes: &[EntityChange]| {
        let units: [&[Entity]; 3] = [&b, &o, &t];
        let mut mixed = mixed_version(changes, units, src, &cores);
        mixed.extend(go_map_keys::clashing(
            lang, changes, units, src, parses, &opts.line,
        ));
        if nested {
            mixed.extend(replaced_members(changes, units, src, &line_clean));
        }
        mixed.extend(rival_whole_types(lang, changes, parses, src));
        mixed.extend(go_const_repeats::units(lang, changes, units, src, parses));
        mixed.extend(nested_enums::rivals(lang, changes, units, parses, src));
        mixed
    };
    // Whether a clean line merge of the file defines what both sides added
    // once more than either does.
    let redefines = |text: &str| {
        let versions = [&pb.entities[..], &po.entities, &pt.entities];
        doubled_definitions::doubled(lang, [base, ours, theirs], versions, text)
    };
    let checked = |r: Result<MergeReport, MergeError>, changes: &[EntityChange]| {
        r.map(|r| {
            let r = unbound_fallback(lang, src, parses, [&b, &o, &t], changes, &opts.line, r);
            let mixed = match &r.outcome {
                MergeOutcome::Clean(text) => {
                    !mixed_units(changes).is_empty()
                        || doubles_anywhere(text, changes)
                        || matches!(r.strategy, MergeStrategy::Line(_)) && redefines(text)
                }
                MergeOutcome::Conflict { .. } => false,
            };
            check_parents(r, changes, mixed)
        })
    };
    let Some(rivals) = rivals.filter(|_| !early) else {
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    };
    if nested && possible_member_move(&changes, &b) {
        let lm = line_merge(base, ours, theirs, &opts.line);
        if !lm.is_clean() {
            let whole = whole_file_conflict(base, ours, theirs, &opts.line);
            return Ok(MergeReport {
                line_conflicts: Some(lm.conflicts),
                ..report(
                    MergeOutcome::Conflict {
                        merged: whole.text,
                        conflicts: whole.conflicts,
                    },
                    MergeStrategy::Line(FallbackReason::Ambiguous),
                )
            });
        }
    }
    if rename_hinges_on_folded_code(&changes, [&b, &o, &t], &cores, src, &match_opts) {
        return checked(fallback(FallbackReason::Ambiguous), &changes);
    }
    if contested {
        let r = contested_line_report(lang, src, &opts.line, FallbackReason::Ambiguous);
        return checked(Ok(r), &changes);
    }
    // Nor can the units place a definition one side added next to code that the
    // other side rewrote while it deleted every definition around it.
    if unplaced {
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    }
    // The units can't show that a side's new definition took over a decorator
    // that the other side deleted, or gave to its own new definition: git's
    // line merge decides.
    if decorators::taken_over_twice_or_deleted(lang, &changes, [&b, &o, &t], src) {
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    }
    // A folded call belongs to the unit next to it, which a side can change:
    // the units then can't say what the other side did to it, and folding
    // more can't help (bead yonk-l0ic9). Acted on once the units are merged.
    let folded = calls
        .each_ref()
        .map(|v| v.iter().filter(|c| refold || c.folded).collect::<Vec<_>>());
    // Nor can the units say where the statements of an unwrapped definition
    // belong: they fold into a neighbour or the container's closer, and what
    // the other side adds or moves there lands on the wrong side of them.
    let rehosted = groups::rehosted_run_changed([&b, &o, &t], [base, ours, theirs], folded)
        || unwrapped(
            &changes,
            [(&b, base), (&o, ours)],
            |c| c.ours.index,
            [&loose.0, &loose.1],
        )
        || unwrapped(
            &changes,
            [(&b, base), (&t, theirs)],
            |c| c.theirs.index,
            [&loose.0, &loose.2],
        );
    // The matcher lays the units out in ours' order. If only theirs
    // reordered units, match the other way round so the output follows
    // theirs' layout and theirs' move is kept.
    // A container's closer that moved past a definition (which left or
    // entered the container) is a reorder too: in the other side's layout the
    // definition would stay where it was, and the code before the closer
    // would end up after it.
    let theirs_closer_moved = closer_moved(&changes, |c| c.theirs.index);
    let ours_reordered =
        reordered(&changes, |c| c.ours.index) || closer_moved(&changes, |c| c.ours.index);
    let theirs_reordered = reordered(&changes, |c| c.theirs.index) || theirs_closer_moved;
    let layout = match (ours_reordered, theirs_reordered) {
        (false, false) => Layout::Unmoved,
        (_, false) => Layout::Ours { other_moved: false },
        (true, true) => Layout::Ours { other_moved: true },
        (false, true) => Layout::Theirs,
    };
    // One side's layout can't show a definition that the other side moved into
    // another class: when both sides moved units, git's line merge decides. It
    // can keep the definition in both classes, or open a class twice: refused.
    if nested && ours_reordered && theirs_reordered {
        if let Some(moves) = moved_scope::moves(&changes, [&b, &o, &t]) {
            let r = git_fallback(FallbackReason::Ambiguous)?;
            let wrong = match &r.outcome {
                MergeOutcome::Clean(text) => {
                    moves.rival
                        || !crate::parse::parse_entities(lang, text).is_ok_and(|merged| {
                            let versions = [&pb.entities[..], &po.entities, &pt.entities];
                            definitions_placed(versions, &merged, &moves.renamed)
                        })
                }
                MergeOutcome::Conflict { .. } => false,
            };
            return if wrong {
                Ok(refused(src, &opts.line, r, None))
            } else {
                checked(Ok(r), &changes)
            };
        }
    }
    // Ours' layout can't show where theirs closed the container.
    if theirs_closer_moved && layout != Layout::Theirs {
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    }
    // A unit still starting mid-line after joining (two members on one line,
    // `x = 1; y = 2`, or a comment `units` could not hand back) can't be
    // emitted on a line of its own without splitting that line, which
    // breaks Python's indentation: the line merge decides (bead yonk-l7ev).
    // So it does when a container's closer shares its last member's line
    // (`}}`) in only some versions: it is in that member's unit there and in
    // another one elsewhere, so code added after the container could land
    // inside it (bead yonk-6epq).
    if [(&b, base), (&o, ours), (&t, theirs)]
        .into_iter()
        .any(|(v, s)| starts_mid_line(v, s))
        || member_closer_moved
        || split_end::closer_line_changed(&changes, [&b, &o, &t], &shared_closers)
    {
        return if kept {
            retry!()
        } else {
            checked(git_fallback(FallbackReason::Ambiguous), &changes)
        };
    }
    // `#n` keys are numbered by position: a reorder may pair the wrong
    // definitions, and so may a duplicate that was added, deleted or moved.
    // Fold the statement groups back and try again before falling back.
    if layout != Layout::Unmoved && [&b, &o, &t].iter().any(|v| has_duplicates(v)) {
        return if kept {
            retry!()
        } else {
            checked(git_fallback(FallbackReason::Ambiguous), &changes)
        };
    }
    // Nor can the units say what a side's new `\u006b` is to the `k` that the
    // other side edited or moved: git's line merge decides if it conflicts.
    if crate::parse::beside_changed(
        lang,
        &changes,
        [&b, &o, &t],
        [ours_reordered, theirs_reordered],
    ) && !line_merge(base, ours, theirs, &opts.line).is_clean()
    {
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    }
    let mut changes = if layout == Layout::Theirs {
        let swapped = Sources {
            base,
            ours: theirs,
            theirs: ours,
        };
        swap_sides(
            go_interface_methods::replaced_embeds_once(
                lang,
                match_entities_unless(&b, &t, &o, swapped, &match_opts, unpair),
                [(&t, theirs), (&o, ours)],
            ),
            &b,
            &o,
            &t,
            nested,
        )
    } else {
        changes
    };
    if duplicates_moved(&changes, &b, &o, &t) {
        return if kept {
            retry!()
        } else {
            checked(git_fallback(FallbackReason::Ambiguous), &changes)
        };
    }
    // An enum's variants or a match's arms moved: their order may mean
    // something (discriminants, `derive(Ord)`, `--help` order), so git's
    // line merge decides.
    if nested
        && layout != Layout::Unmoved
        && ordered_members_moved(&changes, &b, lang.orders_deep_members())
    {
        return checked(fallback(FallbackReason::Ambiguous), &changes);
    }
    // One member in two spellings is a conflict only where git has one.
    let rivals = if crate::parse::only_spellings(&rivals)
        && line_merge(base, ours, theirs, &opts.line).is_clean()
    {
        Default::default()
    } else {
        rivals
    };
    let Some(rival_units) = rival_units(&rivals, &mut changes, &b, &o, &t, src) else {
        // A rival unit the merge can't find: the line merge decides.
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    };
    let mixed = mixed_units(&changes);
    let mut counts = EntityCounts::from_changes(&changes);
    // Git's line-merge conflicts, when we run that merge anyway (for stats).
    let mut line_conflicts = None;
    // That line merge (with `opts.line`), kept so it runs at most once.
    let mut git = None;
    // No unit added, deleted, moved or renamed: when git's line merge is
    // clean, return it byte for byte. A reorder shows up in the layout, not
    // in the per-unit changes, so it counts as structural too.
    if !structural(&changes) && layout == Layout::Unmoved && rival_units.is_empty() {
        let lm = line_merge(base, ours, theirs, &opts.line);
        // Unless it drops a binding the merged code still uses (an import
        // one side removed, the other side's new use far from it): then
        // the entity merge below decides (see `unbound`).
        let unbound = |text: &str| {
            let names = unbound::unresolved(lang, &changes, [&b, &o, &t], src, parses, text);
            let lost = unbound::lost(lang, [&b, &o, &t], src, parses, &names, false);
            unbound::units(
                lang,
                &changes,
                [&b, &o, &t],
                parses,
                src,
                &names,
                &lost,
                text,
            )
        };
        // Both sides changed one definition's code: git may have applied one
        // side's edit to a near-copy of code the other side moved out of it
        // (bead yonk-okhc1). Only then is git's text checked further, except
        // for a name doubled across two units (see `doubled_name`).
        let both_changed = changes
            .iter()
            .any(|c| c.ours.change == Change::Modified && c.theirs.change == Change::Modified);
        if lm.is_clean()
            && mixed.is_empty()
            && !(validate::may_lose_names(lang, src, parses, &changes)
                && !unbound(&lm.text).is_empty())
            && literal_clashes(lang, &changes, [&b, &o, &t], src) == 0
            && !(if both_changed {
                doubles_anywhere(&lm.text, &changes)
                    || entity_caught(
                        lang,
                        &changes,
                        [&b, &o, &t],
                        parses,
                        src,
                        &cores,
                        &opts.line,
                        &loose_kept,
                        &placed,
                        &lm.text,
                    )
            } else {
                doubled_name(lang, [base, ours, theirs], &lm.text)
            })
            && !misplaced_edit(&changes, &lm.text)
        {
            if let Some(tr) = trace.as_deref_mut() {
                tr.record(lang, &changes, [&b, &o, &t], src, &[]);
            }
            return Ok(MergeReport {
                outcome: MergeOutcome::Clean(lm.text),
                strategy: MergeStrategy::GitIdentical,
                entities: Some(counts),
                import_sets: 0,
                line_conflicts: Some(0),
                breaks: 0,
                refused_clean: false,
                config_clash: None,
                config_break: None,
                git_text_taken: false,
            });
        }
        line_conflicts = Some(lm.conflicts);
        git = Some(lm);
    }
    // Keyed calls and constants one side renamed and the other deleted.
    let (renamed_constants, edited): (HashSet<usize>, HashSet<usize>) = renamed_statement::edited(
        &changes,
        [&b, &o, &t],
        src,
        &cores,
        match_opts.rename_threshold,
    )
    .into_iter()
    .partition(|i| {
        changes
            .get(*i)
            .is_some_and(|c| c.kind == EntityKind::Constant)
    });
    // Code a side left behind in another unit when it deleted the one between.
    let left = left_behind::find(
        &changes,
        (&b, base, &cores[0], |c| c.base),
        (&o, ours, &cores[1], |c| c.ours.index),
        (&t, theirs, &cores[2], |c| c.theirs.index),
        layout == Layout::Unmoved,
    );
    let merge = |force: &HashSet<usize>, order: Option<Vec<usize>>| {
        merge_units(
            &changes, &b, &o, &t, src, nested, layout, lang, plain_ts, &opts.line, force, &joined,
            &edited, &left, order,
        )
    };
    // A version split over constants, one part bumped by each side: those
    // parts conflict (see `version_parts`).
    let mut split_version = version_parts::split(&changes);
    // Folded comments can make a singly edited part appear edited by both.
    split_version.extend(&mixed);
    let Some(mut merged) = merge(&split_version, None) else {
        // Spans didn't index the sources: never trust a partial result.
        return checked(git_fallback(FallbackReason::ParseError), &changes);
    };
    // In a version with an error the grammar let pass, units don't hold what
    // they seem to, so they can't show that code moved. The caller gives a
    // clean result of such a version to git's line merge.
    merged.twice = merged.twice && !crate::parse::missed_error(lang, parses);
    // A run of folded calls, or the statements of an unwrapped definition,
    // changed units: a clean result may have lost or misplaced the other
    // side's change to it, so the line merge decides. It also does when it
    // conflicts itself, as it shows that change too; where it is clean, the
    // units' conflict is handled like any other below.
    if rehosted {
        let lm = git
            .take()
            .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        if merged.conflicts == 0 || !lm.is_clean() {
            return checked(git_fallback(FallbackReason::Ambiguous), &changes);
        }
        git = Some(lm);
    }
    let renamed_lines = renamed_lines::find(&changes, [&b, &o, &t], src, &cores);
    // Never trust a clean entity merge unchecked.
    let validated = |m: &Merged| {
        let trusted = m.conflicts == 0 && !m.misplaced && !m.twice && !m.passed && !m.relocated;
        trusted.then(|| {
            let check = |loose| {
                let inputs = Inputs {
                    lang,
                    src,
                    loose,
                    base: &b,
                    ours: &o,
                    theirs: &t,
                    changes: &changes,
                    parsed: parses,
                };
                let members = m.deep.then_some(m.members.as_slice());
                // Not wrong for sure, but git's line merge knows better.
                if left.doubt || validate::loose_line_rewritten(inputs.loose) {
                    return Err(Rejection::MisplacedCode);
                }
                let result =
                    validate::validate(&inputs, &m.text, &m.nested, &m.top_level, members)?;
                let units: [&[Entity]; 3] = [&b, &o, &t];
                if detached_comments::miscounted(lang, &changes, units, src, &m.text)
                    || detached_comments::reworded_above_added(
                        lang,
                        &changes,
                        &pb.entities,
                        units,
                        src,
                    )
                    || kept_order::broken(src, parses, &renamed_lines, &m.text)
                    || only_code::reordered(parses, src, &result, &m.text)
                    || passed_over::swapped(parses, src, &result, &m.text)
                    || changed_places::changed_places(src, parses, &changes, units, &cores, &m.text)
                    || repeated_places::misplaced(lang, src, parses, &m.text)
                {
                    return Err(Rejection::MisplacedCode);
                }
                Ok(result)
            };
            let loose = [&loose.0, &loose.1, &loose.2];
            let first = check(loose);
            if !matches!(first, Err(Rejection::MisplacedCode)) {
                return first;
            }
            // A loose line both sides changed is no doubt where a rule chose
            // between them: look again with those lines as the rule read them.
            let units: [&[Entity]; 3] = [&b, &o, &t];
            let settled = settled_units(&changes, units, src, &opts.line, lang, plain_ts);
            match settled_loose(loose, &settled) {
                Some(loose) => check(loose.each_ref()),
                None => first,
            }
        })
    };
    let mut valid = validated(&merged);
    // The layout of `merged`, if it is not the first one.
    let mut chosen: Option<Vec<usize>> = None;
    // Both sides added members at the end of one block, ours' last one a
    // nested block: its closer is in the block's own closer unit, so theirs'
    // members landed inside it. With theirs' first they don't. Or ours' added
    // class holds loose code that theirs' added class comes after: then ours'
    // go first (see `ours_first`). Only a result that passes every check
    // replaces the first one (bead yonk-jjwp).
    let wrong_scope = match &valid {
        Some(Err(why)) => matches!(why, Rejection::MisplacedCode | Rejection::ParseError),
        Some(Ok(_)) => false,
        None => merged.misplaced && merged.conflicts == 0 && !merged.passed && !merged.relocated,
    };
    if wrong_scope && layout == Layout::Unmoved && rival_units.is_empty() && !rehosted {
        // The matcher's own layout has theirs' additions first.
        let theirs_first = || Some((0..changes.len()).collect());
        let ours_first = || ours_first::order(&changes, nested);
        let layouts: [&dyn Fn() -> Option<Vec<usize>>; 2] = [&theirs_first, &ours_first];
        for order in layouts.into_iter().filter_map(|layout| layout()) {
            let Some(other) = merge(&split_version, Some(order.clone())) else {
                continue;
            };
            let other_valid = validated(&other);
            if matches!(other_valid, Some(Ok(_)))
                && !(kept && breaks_parsed(lang, src, parses, &other.text) > 0)
            {
                merged = other;
                valid = other_valid;
                chosen = Some(order);
                break;
            }
        }
    }
    // A constant one side renamed and the other deleted conflicts. Only now:
    // a conflict is not validated, so a clean merge that fails the checks goes
    // to the line merge below, as it does without such a constant.
    if !renamed_constants.is_empty() && (merged.conflicts > 0 || matches!(valid, Some(Ok(_)))) {
        let size = opts.line.marker_size;
        // The constants that `text` keeps whichever side is taken.
        let kept_in = |text: &str| {
            let mut kept = renamed_constants.clone();
            if let Some(picks) = line_picks(text, size) {
                kept.retain(|i| {
                    changes.get(*i).map_or(true, |c| {
                        renamed_statement::in_both(c, [&o, &t], [ours, theirs], &cores, &picks)
                    })
                });
            }
            kept
        };
        // A conflict that has the constant in it already is the better one.
        let force = if merged.conflicts == 0 {
            renamed_constants.clone()
        } else {
            kept_in(&merged.text)
        };
        split_version.extend(&force);
        let forced = (!force.is_empty())
            .then(|| merge(&split_version, chosen))
            .flatten();
        if let Some(forced) = forced {
            let picks = line_picks(&forced.text, size);
            let broken = if merged.conflicts == 0 {
                // The closer of a class can be in the constant's unit: the
                // other side of the conflict would leave that class open.
                !picks.is_some_and(|picks| {
                    let mut picks = picks.iter();
                    picks.all(|p| crate::parse::parse_entities(lang, p).is_ok())
                })
            } else {
                // The wider conflict can take in a line that is also below it.
                match (picks, line_picks(&merged.text, size)) {
                    (Some(new), Some(old)) => {
                        renamed_statement::repeats_line(&new, [ours, theirs, &old[0], &old[1]])
                    }
                    _ => false,
                }
            };
            if broken {
                let git = checked(git_fallback(FallbackReason::Ambiguous), &changes)?;
                // A lost delete is worse than a conflict that is hard to read.
                if kept_in(git.outcome.text()).is_empty() {
                    return Ok(git);
                }
            }
            valid = validated(&forced);
            merged = forced;
        }
    }
    // With rival units, only a merge that is clean and valid without
    // forcing them is trusted outside them (checked below): on any other
    // path the line merge decides, as before bead yonk-ysd4.
    let rivals_fall_back = || checked(git_fallback(FallbackReason::Ambiguous), &changes);
    if !rival_units.is_empty()
        && (merged.conflicts > 0
            || merged.misplaced
            || merged.twice
            || merged.passed
            || merged.relocated)
    {
        return rivals_fall_back();
    }
    if merged.misplaced {
        return checked(git_fallback(FallbackReason::Ambiguous), &changes);
    }
    // Nor is text with code twice: the line merge decides. Only where it is
    // clean and the units conflict is that conflict handled like any other
    // below, as git may have missed what they show.
    if merged.twice {
        let lm = git
            .take()
            .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        if merged.conflicts == 0 || !lm.is_clean() {
            return checked(git_fallback(FallbackReason::Ambiguous), &changes);
        }
        git = Some(lm);
    }
    // The matcher's guess that theirs renamed a container placed its new
    // members: only a valid clean result, where git has none, rests on that.
    if merged.settled {
        let lm = git
            .take()
            .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        if lm.is_clean() || !matches!(valid, Some(Ok(_))) {
            return checked(git_fallback(FallbackReason::Ambiguous), &changes);
        }
        git = Some(lm);
    }
    if merged.passed {
        // A delete against a unit swapped with one other: git merge-file's
        // line merge decides, as before (no histogram preference here).
        return checked(fallback(FallbackReason::Ambiguous), &changes);
    }
    // A move against a delete conflicts on the whole carrying unit. Git's
    // line merge usually pins it down to the moved lines: prefer it when it
    // conflicts too. When it is clean (the code moved far from where the
    // other side deleted it), it is a false clean merge: keep the entity
    // merge's conflict.
    if merged.relocated {
        let lm = git
            .take()
            .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        if !lm.is_clean() && !renamed_doubles(&lm.text) {
            return Ok(report(
                line_outcome(lm),
                MergeStrategy::Line(FallbackReason::Ambiguous),
            ));
        }
        line_conflicts = Some(lm.conflicts);
    }
    counts.conflicted = merged.conflicted;
    // What a check finds broken in a clean text, git's or Yonk's, and whether
    // the entities show that it hides a conflict (see `entity_caught`).
    let git_breaks = |text: &str| {
        breaks_parsed(lang, src, parses, text) + literal_clashes(lang, &changes, [&b, &o, &t], src)
    };
    let git_caught = |text: &str| {
        !mixed.is_empty()
            || delete_against_move(&changes, &b, src, text)
            || doubles_anywhere(text, &changes)
            || strayed_definition::strayed(lang, src, parses, text)
            || repeated_places::misplaced(lang, src, parses, text)
            || misplaced_edit(&changes, text)
            || entity_caught(
                lang,
                &changes,
                [&b, &o, &t],
                parses,
                src,
                &cores,
                &opts.line,
                &loose_kept,
                &placed,
                text,
            )
    };

    if merged.conflicts == 0 {
        // On any doubt, git's line merge (conflicted if it conflicts) is the
        // answer.
        let Some(valid) = valid else {
            return checked(git_fallback(FallbackReason::Ambiguous), &changes);
        };
        // With groups kept, any doubt (a rejected result, or a statement
        // merged on its own that calls a definition the other side deleted,
        // which folded into a neighbour conflicted with that delete) means
        // merging as before.
        if kept && (valid.is_err() || breaks_parsed(lang, src, parses, &merged.text) > 0) {
            return retry!();
        }
        // A spec that changed its flat container (a Go `const (` group):
        // the merge can't tell whether it still means the same thing.
        if let Ok(result) = &valid {
            let versions = [&pb.entities, &po.entities, &pt.entities, result];
            if lang.container_changed(&versions.map(|v| v.as_slice()))
                || lang.carried_wrongly([
                    (&pb.entities, base),
                    (&po.entities, ours),
                    (&pt.entities, theirs),
                    (result, &merged.text),
                ])
            {
                if kept {
                    return retry!();
                }
                // Not `checked`: its other checks could conflict where this
                // path never did.
                let r = line_report(base, ours, theirs, &opts.line, FallbackReason::Ambiguous);
                // Both sides can add one method to an interface, or one field
                // to a struct one side renamed (or see `doubled_name`).
                let doubled = match &r.outcome {
                    MergeOutcome::Clean(text) => {
                        go_interface_methods::doubled(lang, [base, ours, theirs], text)
                            || go_struct_fields::doubled(lang, [base, ours, theirs], text)
                            || doubled_name(lang, [base, ours, theirs], text)
                            || (lang.name() == "csharp" && doubles(text))
                            || redefines(text)
                            || !copies_left(&changes, [&b, &o, &t], src, &cores, &opts.line)
                                .is_empty()
                    }
                    MergeOutcome::Conflict { merged, .. } => renamed_doubles(merged),
                };
                return Ok(if doubled {
                    check_parents(r, &changes, true)
                } else {
                    r
                });
            }
        }
        if !rival_units.is_empty() {
            // Never a conflict git's line merge would not have: then its
            // result stands, as before bead yonk-ysd4.
            let lm = git
                .take()
                .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
            if lm.is_clean() {
                return rivals_fall_back();
            }
            line_conflicts = Some(lm.conflicts);
            return match (&valid, merge(&rival_units, None)) {
                // The same merge with the rival units in conflict, and
                // nothing else changed: never clean.
                (Ok(_), Some(forced)) if forced.conflicts > 0 => {
                    if let Some(tr) = trace.as_deref_mut() {
                        tr.record(lang, &changes, [&b, &o, &t], src, &forced.conflicted_at);
                    }
                    counts.conflicted = forced.conflicted;
                    Ok(MergeReport {
                        outcome: MergeOutcome::Conflict {
                            merged: forced.text,
                            conflicts: forced.conflicts,
                        },
                        strategy: MergeStrategy::Entity,
                        entities: Some(counts),
                        line_conflicts,
                        import_sets: forced.import_sets,
                        breaks: 0,
                        refused_clean: false,
                        config_clash: None,
                        config_break: None,
                        git_text_taken: false,
                    })
                }
                _ => rivals_fall_back(),
            };
        }
        // Rust `mod` lines both sides added to one sorted run, in order.
        let sorted = valid.as_ref().ok().and_then(|result| {
            let versions = [
                (base, &pb.entities[..]),
                (ours, &po.entities),
                (theirs, &pt.entities),
            ];
            sorted_mods::sort(lang, versions, &merged.text, result)
        });
        if let Err(why) = valid {
            let lm = git
                .take()
                .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
            // Git's line merge is clean but drops a binding the merged code
            // still uses: the units that removed it conflict instead.
            // Each such binding is a semantic break caught (a dangling
            // reference in git's clean result), counted for stats. A lost
            // binding no unit is forced for (see `unbound::units`) leaves
            // git's clean result standing, flagged: still counted.
            let (force, dangling) = match lm.is_clean()
                && validate::may_lose_names(lang, src, parses, &changes)
            {
                true => {
                    let units = [&b[..], &o[..], &t[..]];
                    let names = unbound::unresolved(lang, &changes, units, src, parses, &lm.text);
                    let imports = unbound::lost(lang, units, src, parses, &names, false);
                    (
                        unbound::units(
                            lang, &changes, units, parses, src, &names, &imports, &lm.text,
                        ),
                        unbound::lost(lang, units, src, parses, &names, true).len(),
                    )
                }
                false => (HashSet::new(), 0),
            };
            if force.is_empty() {
                let doubled = lm.is_clean() && doubles_anywhere(&lm.text, &changes);
                return Ok(check_parents(
                    MergeReport {
                        breaks: dangling,
                        ..report(
                            line_outcome(lm),
                            MergeStrategy::Line(FallbackReason::InvalidResult(why)),
                        )
                    },
                    &changes,
                    doubled,
                ));
            }
            let forced = match merge(&force, None).filter(|m| m.conflicts > 0) {
                Some(m) => {
                    if let Some(tr) = trace.as_deref_mut() {
                        tr.record(lang, &changes, [&b, &o, &t], src, &m.conflicted_at);
                    }
                    m
                }
                // The whole file conflicts: no per-entity provenance.
                None => whole_file_conflict(base, ours, theirs, &opts.line),
            };
            counts.conflicted = forced.conflicted;
            return Ok(MergeReport {
                outcome: MergeOutcome::Conflict {
                    merged: forced.text,
                    conflicts: forced.conflicts,
                },
                strategy: MergeStrategy::Entity,
                entities: Some(counts),
                line_conflicts: Some(0),
                import_sets: forced.import_sets,
                breaks: dangling,
                refused_clean: false,
                config_clash: None,
                config_break: None,
                git_text_taken: false,
            });
        }
        // A unit that shares a line with others, or parses in no wrap, was not
        // checked for doubled entries by itself: check the whole file.
        let both_changed = changes
            .iter()
            .any(|c| c.ours.change.is_changed() && c.theirs.change.is_changed());
        let doubled = if both_changed {
            doubles(&merged.text)
        } else {
            doubled_name(lang, [base, ours, theirs], &merged.text)
        };
        if doubled {
            let lm = git
                .take()
                .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
            line_conflicts = Some(lm.conflicts);
            let whole = whole_file_conflict(base, ours, theirs, &opts.line);
            counts.conflicted = whole.conflicted;
            return Ok(MergeReport {
                outcome: MergeOutcome::Conflict {
                    merged: whole.text,
                    conflicts: whole.conflicts,
                },
                strategy: MergeStrategy::Entity,
                entities: Some(counts),
                line_conflicts,
                import_sets: 0,
                breaks: 0,
                refused_clean: lm.is_clean(),
                config_clash: None,
                config_break: None,
                git_text_taken: false,
            });
        }
        // The merge of a definition can be clean by itself while a side moved
        // code out of it and left a copy of a line the other side edits.
        let copied = if both_changed {
            copies_left(&changes, [&b, &o, &t], src, &cores, &opts.line)
        } else {
            HashSet::new()
        };
        if !copied.is_empty() {
            let lm = git
                .take()
                .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
            let forced = merge(&(&split_version | &copied), None).filter(|m| {
                m.conflicts > 0 && !m.misplaced && !m.passed && !renamed_doubles(&m.text)
            });
            let forced = match forced {
                Some(m) => {
                    if let Some(tr) = trace.as_deref_mut() {
                        tr.record(lang, &changes, [&b, &o, &t], src, &m.conflicted_at);
                    }
                    m
                }
                // The whole file conflicts: no per-entity provenance.
                None => whole_file_conflict(base, ours, theirs, &opts.line),
            };
            counts.conflicted = forced.conflicted;
            return Ok(MergeReport {
                outcome: MergeOutcome::Conflict {
                    merged: forced.text,
                    conflicts: forced.conflicts,
                },
                strategy: MergeStrategy::Entity,
                entities: Some(counts),
                line_conflicts: Some(lm.conflicts),
                import_sets: forced.import_sets,
                breaks: 0,
                refused_clean: lm.is_clean(),
                config_clash: None,
                config_break: None,
                git_text_taken: false,
            });
        }
        let text = sorted.unwrap_or(merged.text);
        // Git's clean text wins over another clean text (see the module docs).
        let lm = git
            .take()
            .unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        line_conflicts = Some(lm.conflicts);
        let units = [&b[..], &o[..], &t[..]];
        let git = agreed_clean(lm, src, openers, &opts.line)
            .filter(|git| *git != text && !is_histogram_text(src, &opts.line, &text))
            .filter(|git| !git_text::only_tidier(&changes, units, src, git, &text));
        let mut taken = false;
        let text = match git {
            None => text,
            Some(git) => {
                // What the text alone shows, whoever merged it.
                let broken = |text: &str| {
                    !placed(text, &renamed_containers(&changes, units))
                        || doubles(text)
                        || openers.is_some_and(|openers| {
                            comments::misplaced([base, ours, theirs], text, openers)
                        })
                        || redefines(text)
                        || git_text::imported_twice(lang, [base, ours, theirs], text)
                        || (validate::may_lose_names(lang, src, parses, &changes)
                            && !unbound::unresolved(lang, &changes, units, src, parses, text)
                                .is_empty())
                };
                // `git_caught` compares git's text with the entities, which
                // Yonk's own text was made from.
                match git_breaks(&git) {
                    0 if !broken(&git)
                        && !git_caught(&git)
                        && !git_text::added_twice(
                            &changes,
                            units,
                            &po.entities,
                            src,
                            &git,
                            &text,
                        ) =>
                    {
                        taken = true;
                        git
                    }
                    breaks if breaks_parsed(lang, src, parses, &text) > 0 || broken(&text) => {
                        let whole = whole_file_conflict(base, ours, theirs, &opts.line);
                        counts.conflicted = whole.conflicted;
                        return Ok(MergeReport {
                            outcome: MergeOutcome::Conflict {
                                merged: whole.text,
                                conflicts: whole.conflicts,
                            },
                            strategy: MergeStrategy::Entity,
                            entities: Some(counts),
                            line_conflicts,
                            import_sets: 0,
                            breaks,
                            refused_clean: breaks == 0,
                            config_clash: None,
                            config_break: None,
                            git_text_taken: false,
                        });
                    }
                    _ => text,
                }
            }
        };
        if let Some(tr) = trace.as_deref_mut() {
            tr.record(lang, &changes, [&b, &o, &t], src, &merged.conflicted_at);
        }
        return Ok(MergeReport {
            outcome: MergeOutcome::Clean(text),
            strategy: match taken {
                true => MergeStrategy::GitIdentical,
                false => MergeStrategy::Entity,
            },
            entities: Some(counts),
            line_conflicts,
            import_sets: if taken { 0 } else { merged.import_sets },
            breaks: 0,
            refused_clean: false,
            config_clash: None,
            config_break: None,
            git_text_taken: taken,
        });
    }
    // Never add a conflict git would not have: when git's line merge is
    // clean, return it, unless it is one of the false clean merges git makes
    // and the entity merge caught: a semantic check flags a real break in
    // it, one side deleted a definition whose code the other edited, one
    // side moved a definition the other deleted (the conflict above), or
    // both edited one definition and its line merge alone conflicts (git's
    // whole-file merge only lined the edits up differently).
    //
    // For stats (bead yonk-k4fz): semantic findings and clashing literal
    // keys are breaks caught; a conflict kept on structure alone (an
    // `entity_caught` case, or a move against a delete, relocated or
    // rescoped, where git is clean) is a clean merge refused.
    let mut caught = 0;
    let mut refused = merged.relocated && line_conflicts == Some(0);
    if !merged.relocated && !merged.rescoped {
        let lm = git.unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        line_conflicts = Some(lm.conflicts);
        let myers_clean = lm.is_clean();
        if let Some(text) = agreed_clean(lm, src, openers, &opts.line) {
            caught = git_breaks(&text);
            if caught == 0 {
                if !git_caught(&text) {
                    let r = report(
                        MergeOutcome::Clean(text),
                        MergeStrategy::Line(FallbackReason::EntityConflict),
                    );
                    // A syntax error that a version had already is no news.
                    if parses_whole(lang, r.outcome.text())
                        || crate::parse::missed_error(lang, parses)
                    {
                        return Ok(r);
                    }
                    // The units aren't what the sides changed: their conflict
                    // is only worth showing if either side of it is valid.
                    let picks = line_picks(&merged.text, opts.line.marker_size);
                    if !picks.is_some_and(|p| p.iter().all(|text| parses_whole(lang, text))) {
                        return Ok(self::refused(src, &opts.line, r, trace));
                    }
                }
                refused = true;
            }
        } else {
            // Clean in the caller's diff only, between look-alike comments.
            refused = myers_clean;
        }
    } else if merged.rescoped {
        // The conflict stands whatever git does; ask git only to tell a
        // refused clean merge from a conflict git has too. Stats would run
        // this line merge anyway when `line_conflicts` is unknown.
        let lm = git.unwrap_or_else(|| line_merge(base, ours, theirs, &opts.line));
        line_conflicts = Some(lm.conflicts);
        if let Some(text) = git_clean(lm, base, ours, theirs, &opts.line) {
            refused = true;
            // A key doubled in git's result is a break caught, counted as above.
            if doubles(&text) {
                caught = breaks_parsed(lang, src, parses, &text)
                    + literal_clashes(lang, &changes, [&b, &o, &t], src);
            }
        }
    }
    // A Go type one side renamed, with a member both sides added: the units
    // have two keys, so both are in the result, outside its conflicts.
    let mut whole_file = false;
    if renamed_doubles(&merged.text) {
        merged = go_renamed_members::forced(&changes, [&b, &o, &t], src)
            .into_iter()
            .filter_map(|set| merge(&(&split_version | &set), None))
            .find(|m| m.conflicts > 0 && !m.misplaced && !renamed_doubles(&m.text))
            .unwrap_or_else(|| {
                whole_file = true;
                whole_file_conflict(base, ours, theirs, &opts.line)
            });
        counts.conflicted = merged.conflicted;
    }
    // A comment one side cut off from its definition, and what the other side
    // did to it, wrong outside the markers: the units that took it over
    // conflict too. If that doesn't settle it, git's line merge may.
    let units: [&[Entity]; 3] = [&b, &o, &t];
    let size = opts.line.marker_size;
    let detached =
        |text: &str| detached_comments::miscounted_conflict(lang, &changes, units, src, text, size);
    if let Some(holders) = detached(&merged.text).filter(|_| !whole_file) {
        let forced = (!holders.is_empty())
            .then(|| merge(&(&split_version | &holders), None))
            .flatten()
            .filter(|m| {
                m.conflicts > 0
                    && !m.misplaced
                    && !m.passed
                    && !renamed_doubles(&m.text)
                    && detached(&m.text).is_none()
            });
        merged = match forced {
            Some(m) => m,
            None => {
                let r = checked(git_fallback(FallbackReason::Ambiguous), &changes)?;
                if matches!(&r.outcome, MergeOutcome::Conflict { merged, .. } if detached(merged).is_none())
                {
                    return Ok(r);
                }
                whole_file = true;
                whole_file_conflict(base, ours, theirs, &opts.line)
            }
        };
        counts.conflicted = merged.conflicted;
    }
    // The whole file conflicts: no per-entity provenance.
    if let Some(tr) = trace.filter(|_| !whole_file) {
        tr.record(lang, &changes, [&b, &o, &t], src, &merged.conflicted_at);
    }
    Ok(MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: merged.text,
            conflicts: merged.conflicts,
        },
        strategy: MergeStrategy::Entity,
        entities: Some(counts),
        line_conflicts,
        import_sets: merged.import_sets,
        breaks: caught,
        refused_clean: refused && caught == 0,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    })
}

/// Git's clean result for these inputs, if git merges them cleanly: the
/// line merge `lm` (run with `opts`, so `git merge-file` by default), or else
/// the histogram line merge `git merge` (merge-ort) runs, which lines up some
/// edits Myers turns into conflicts (flask 3a9d54f, Chart.js 148c66f).
fn git_clean(
    lm: line::LineMerge,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
) -> Option<String> {
    if lm.is_clean() {
        return Some(lm.text);
    }
    if opts.diff_algorithm == line::DiffAlgorithm::Histogram {
        return None;
    }
    let histogram = line::MergeOptions {
        diff_algorithm: line::DiffAlgorithm::Histogram,
        ..*opts
    };
    let h = line_merge(base, ours, theirs, &histogram);
    h.is_clean().then_some(h.text)
}

/// Whether `text` is what the histogram merge `git merge` runs gives, for a
/// caller whose own line diff is another one.
fn is_histogram_text(src: Sources, opts: &line::MergeOptions, text: &str) -> bool {
    if opts.diff_algorithm == line::DiffAlgorithm::Histogram {
        return false;
    }
    let histogram = line::MergeOptions {
        diff_algorithm: line::DiffAlgorithm::Histogram,
        ..*opts
    };
    let h = line_merge(src.base, src.ours, src.theirs, &histogram);
    h.is_clean() && h.text == text
}

/// [`git_clean`] after an entity conflict, except where stand-alone comments
/// look alike ([`comments::look_alike`]): Myers can pair them wrongly and
/// cleanly put a change on the wrong side of one, so a clean `lm` is replaced
/// by the histogram merge `git merge` runs, or refused if that conflicts.
fn agreed_clean(
    lm: line::LineMerge,
    src: Sources,
    openers: Option<&[&str]>,
    opts: &line::MergeOptions,
) -> Option<String> {
    let Sources { base, ours, theirs } = src;
    if lm.is_clean()
        && opts.diff_algorithm != line::DiffAlgorithm::Histogram
        && openers.is_some_and(|o| comments::look_alike([base, ours, theirs], o))
    {
        let histogram = line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            ..*opts
        };
        let h = line_merge(base, ours, theirs, &histogram);
        return h.is_clean().then_some(h.text);
    }
    git_clean(lm, base, ours, theirs, opts)
}

/// Ignore changes to comments and statements folded into a version unit.
/// Shared lines may contain several cores. Missing evidence counts as an edit.
fn mixed_version(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    cores: &[Vec<std::ops::Range<usize>>; 3],
) -> HashSet<usize> {
    let sources = [src.base, src.ours, src.theirs];
    let code = |side: usize, index: Option<usize>| -> Option<Vec<&str>> {
        let unit = units.get(side)?.get(index?)?;
        let ranges = cores.get(side)?;
        let start = ranges.partition_point(|r| r.start < unit.span.start);
        let mut parts = Vec::new();
        for r in ranges
            .get(start..)?
            .iter()
            .take_while(|r| r.start < unit.span.end)
        {
            if r.end > unit.span.end {
                continue;
            }
            let text = sources.get(side)?.get(r.clone())?;
            parts.push(
                if parts.is_empty() {
                    from_header(text, short_name(&unit.name))
                } else {
                    text
                }
                .trim(),
            );
        }
        (!parts.is_empty()).then_some(parts)
    };
    version_parts::split_where(changes, |c, ours| {
        let side = if ours {
            code(1, c.ours.index)
        } else {
            code(2, c.theirs.index)
        };
        code(0, c.base)
            .zip(side)
            .map_or(true, |(base, changed)| base != changed)
    })
}

/// Whether the entity merge caught a conflict that git's clean line merge
/// hides, on a definition's own code (the named entity from its header on,
/// not the statements folded into its unit):
///
/// - one side deleted a definition whose code the other side edited; git
///   can come out clean by grafting the edit onto a neighbour or dropping
///   it. A rename (the same header under a new name, with the body kept) is
///   not a delete.
/// - both sides edited one definition and git's line merge of that
///   definition alone conflicts; the whole-file merge only lined the edits
///   up differently.
/// - one side added a member to a container (a class, a test suite) the
///   other side deleted; git can come out clean by grafting the member onto
///   the container before it (`deleted_parent::members_added_to_deleted`).
///   The same goes for a member the keeping side changed.
/// - one side moved code out of a definition but left a copy of a line that
///   the other side edits ([`copies_left`]).
///
/// When a changed definition sat in a deleted container, git also must not
/// have changed any other definition (`expected` below) or, per
/// `loose_kept`, the code outside every definition.
///
/// An edit only to the folded statements (a top-level `describe(...)` after
/// a function the other side replaced) leaves the code intact: git's clean
/// result is trusted there. So the definitions' cores are compared, not their
/// units ([`own_code_kept`]); looking for base's text in the new unit is not
/// enough, as a Python body has no closer and still holds it after an append.
///
/// The unit of an empty class or `impl` ends before its closer, so no core
/// fits in it, and code folded before the container counts as an edit of it.
/// A result caught that way is trusted after all if nothing is wrong with the
/// container's header read as its core (`clip` in [`caught_reading`]) and the
/// result holds every definition in its scope (`placed`): git may match the
/// bare closers of two containers, and graft a member onto the wrong one.
#[allow(clippy::too_many_arguments)]
fn entity_caught(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parses: [&Parsed; 3],
    src: Sources,
    cores: &[Vec<std::ops::Range<usize>>; 3],
    opts: &line::MergeOptions,
    loose_kept: &dyn Fn(&str) -> bool,
    placed: &dyn Fn(&str, &HashMap<&str, &str>) -> bool,
    merged: &str,
) -> bool {
    if !copies_left(changes, units, src, cores, opts).is_empty() {
        return true;
    }
    let caught = |clip| {
        caught_reading(
            lang, changes, units, parses, src, cores, opts, loose_kept, clip, merged,
        )
    };
    if !caught(false) {
        return false;
    }
    let trusted = !caught(true) && placed(merged, &renamed_containers(changes, units));
    #[cfg(test)]
    if trusted {
        TRUSTED_EMPTY.set(true);
    }
    !trusted
}

#[cfg(test)]
thread_local! {
    /// Whether [`entity_caught`] trusted a result for its `clip` reading.
    static TRUSTED_EMPTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// The module [`stand_in`] answers for and the name it looks for.
    static STAND_IN: std::cell::Cell<Option<(&'static str, &'static str)>> =
        const { std::cell::Cell::new(None) };

    /// The rule [`offered`] answers for and the text it gives.
    static RULE: std::cell::Cell<Option<(&'static str, &'static str)>> =
        const { std::cell::Cell::new(None) };
}

/// What the rule `module` answered: `result`, unless a test chose that module
/// and gave the text it is to return.
#[cfg_attr(not(test), allow(unused_variables))]
fn offered(module: &str, result: Option<String>) -> Option<String> {
    #[cfg(test)]
    if let Some((_, text)) = RULE.get().filter(|(m, _)| *m == module) {
        return Some(text.to_owned());
    }
    result
}

/// Stands in for the check of `module`, one that [`doubled_name`] asks: yes
/// when a test chose that module and `merged` holds its name more than once.
#[cfg(test)]
fn stand_in(module: &str, merged: &str) -> bool {
    STAND_IN
        .get()
        .is_some_and(|(m, name)| m == module && merged.matches(name).count() > 1)
}

/// Merges `[base, ours, theirs]` without and then with the [`stand_in`] for
/// `module`, looking for `name`.
#[cfg(test)]
fn with_stand_in(
    module: &'static str,
    name: &'static str,
    path: &str,
    [b, o, t]: [&str; 3],
) -> [MergeReport; 2] {
    [None, Some((module, name))].map(|set| {
        STAND_IN.set(set);
        let r = merge_files_report(Path::new(path), b, o, t, &MergeOptions::default());
        STAND_IN.set(None);
        r.unwrap()
    })
}

/// Asserts that the merge is clean with `name` in it twice, and that it asks
/// `module` about that: with the [`stand_in`], it conflicts.
#[cfg(test)]
fn assert_asked(module: &'static str, name: &'static str, path: &str, texts: [&str; 3]) {
    let [off, on] = with_stand_in(module, name, path, texts);
    assert!(
        matches!(&off.outcome, MergeOutcome::Clean(m) if m.matches(name).count() == 2),
        "{off:?}"
    );
    assert!(
        matches!(on.outcome, MergeOutcome::Conflict { .. }),
        "{on:?}"
    );
}

/// The containers a side renamed: their new name to their name in base. The
/// matcher also pairs a deleted container with an unrelated new one, so a
/// rename has to keep every member, of which there must be some (an empty
/// container has nothing to tell it by), and to replace the old name with one
/// base doesn't have.
fn renamed_containers<'a>(
    changes: &[EntityChange],
    units: [&'a [Entity]; 3],
) -> HashMap<&'a str, &'a str> {
    fn members<'e>(units: &'e [Entity], of: &str) -> HashSet<&'e str> {
        units
            .iter()
            .filter(|e| e.kind != EntityKind::Interstitial)
            .filter_map(|e| split_member(family(&e.name)))
            .filter(|(scope, _)| *scope == of)
            .map(|(_, member)| member)
            .collect()
    }
    let class = |units: &'a [Entity], i: Option<usize>| {
        let e = units.get(i?)?;
        (e.kind == EntityKind::Class).then(|| family(&e.name))
    };
    let has = |units: &[Entity], name: &str| units.iter().any(|e| family(&e.name) == name);
    let mut renamed = HashMap::new();
    for c in changes {
        let Some(was) = class(units[0], c.base) else {
            continue;
        };
        for (side, i) in [(units[1], c.ours.index), (units[2], c.theirs.index)] {
            let Some(now) = class(side, i).filter(|now| *now != was) else {
                continue;
            };
            let kept = members(units[0], was);
            if !kept.is_empty()
                && kept.is_subset(&members(side, now))
                && !has(side, was)
                && !has(units[0], now)
            {
                renamed.insert(now, was);
            }
        }
    }
    renamed
}

/// The members one side added that can't merge clean because a side renamed
/// or replaced their container (the matcher pairs both alike):
/// - an edited copy of a member the other side deleted, in a new container, or
///   any member when the other side deleted the container it was renamed from;
/// - a member added to a container the other side replaced: nothing of base's
///   is left in the new one, so the member has no place there.
///
/// A container shares member names with unrelated ones (every mocha suite may
/// have an `it('works')`), so a name alone doesn't make a lost container the
/// origin of a new one where `git merge-file` or `git merge` is clean
/// (`git_clean`): there one of the members must be a possible copy
/// ([`may_be_copy`]). Where both conflict, the name is enough: a short member
/// with every line edited shares none with its original, and a clean result
/// would drop the deletion.
fn replaced_members(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    git_clean: &dyn Fn() -> bool,
) -> Vec<usize> {
    let at = |c: &EntityChange, side: usize| match side {
        0 => c.base,
        1 => c.ours.index,
        _ => c.theirs.index,
    };
    let entity = |c: &EntityChange, side: usize| units[side].get(at(c, side)?);
    let has = |side: usize, name: &str| units[side].iter().any(|e| family(&e.name) == name);
    // A member's container and its own name there.
    let member = |e: &Entity| -> Option<(String, String)> {
        let (scope, name) = split_member(family(&e.name))?;
        (e.kind == EntityKind::Method).then(|| (scope.to_owned(), name.to_owned()))
    };
    // The side that renamed the container; base's, that side's and the other
    // side's name for it; whether it was replaced; and the other containers
    // of base that side no longer has and the renamed one may hold copies of
    // members of (what it really was, if the matcher paired it wrong). One
    // copy is enough: the container's rewritten members then count too. So
    // does any member of the same name when both git merges conflict.
    let mut renamed = Vec::new();
    for c in changes.iter().filter(|c| is_container(c.kind)) {
        let [Some(b), Some(o), Some(t)] = [0, 1, 2].map(|side| entity(c, side)) else {
            continue;
        };
        for (side, now, other) in [(1, o, t), (2, t, o)] {
            let [was, now, other] = [b, now, other].map(|e| family(&e.name));
            if was == now || has(side, was) || has(0, now) {
                continue;
            }
            // Only a header, so fields can't show it is the same container.
            let bare = src.base.get(b.span.clone()).is_some_and(|text| {
                let code = |l: &&str| {
                    !l.is_empty() && !l.starts_with(['}', '/', '*']) && !l.starts_with("#[")
                };
                text.lines().map(str::trim).filter(code).count() <= 1
            });
            // A member still there, in this or another new container (the
            // one it was really renamed to, if the matcher paired it wrong).
            let kept = || {
                changes.iter().any(|d| {
                    let of_was = entity(d, 0).and_then(member);
                    of_was.is_some_and(|(scope, name)| {
                        scope == was
                            && (at(d, side).is_some()
                                || units[side]
                                    .iter()
                                    .filter_map(member)
                                    .any(|(scope, n)| n == name && !has(0, &scope)))
                    })
                })
            };
            let text = [src.base, src.ours, src.theirs][side];
            let copied = |old: &Entity, name: &str| {
                let new = format!("{now}.{name}");
                units[side]
                    .iter()
                    .filter(|e| family(&e.name) == new)
                    .any(|e| may_be_copy((old, src.base), (e, text)) || !git_clean())
            };
            let mut sources: Vec<String> = units[0]
                .iter()
                .filter_map(|e| Some((e, member(e)?)))
                .filter(|(e, (scope, name))| scope != was && !has(side, scope) && copied(e, name))
                .map(|(_, (scope, _))| scope)
                .collect();
            sources.dedup();
            renamed.push((side, was, now, other, bare && !kept(), sources));
        }
    }
    if renamed.is_empty() {
        return Vec::new();
    }
    let blocked = |c: &EntityChange| {
        let side = match (c.base, c.ours.index, c.theirs.index) {
            (None, Some(_), None) => 1,
            (None, None, Some(_)) => 2,
            _ => return false,
        };
        let Some((scope, name)) = entity(c, side).and_then(member) else {
            return false;
        };
        renamed
            .iter()
            .any(|(by, was, now, other, replaced, sources)| {
                if *by == side {
                    let lost = |was: &str, other: &str| {
                        has(0, &format!("{was}.{name}"))
                            && !has(3 - side, &format!("{other}.{name}"))
                    };
                    (lost(was, other) && !has(0, &scope))
                        || (scope == *now
                            && sources
                                .iter()
                                .any(|from| !has(3 - side, from) || lost(from, from)))
                } else {
                    *replaced && scope == *other
                }
            })
    };
    (0..changes.len())
        .filter(|&i| blocked(&changes[i]))
        .collect()
}

/// Whether the member `now` may be an edited copy of the member `was` of the
/// same name (each with the text its span indexes): their bodies share a line
/// of code. When in doubt it may: an edit of a body of one line leaves nothing
/// to compare.
fn may_be_copy(was: (&Entity, &str), now: (&Entity, &str)) -> bool {
    fn body<'a>((e, text): (&Entity, &'a str)) -> Option<Vec<&'a str>> {
        let name = short_name(&e.name);
        let code = from_header(text.get(e.span.clone())?, name);
        // The header line is the same for any member of that name.
        let header = code.lines().next().is_some_and(|l| mentions(l, name));
        let lines = code.lines().skip(usize::from(header));
        Some(lines.filter_map(code_line).collect())
    }
    let (Some(was), Some(now)) = (body(was), body(now)) else {
        return true;
    };
    was.len() < 2 || now.len() < 2 || was.iter().any(|l| now.contains(l))
}

/// A side's units, text, cores and index in a change.
type SideUnits<'a> = (
    &'a [Entity],
    &'a str,
    &'a [std::ops::Range<usize>],
    fn(&EntityChange) -> Option<usize>,
);

/// The unit at `i` and its text.
fn text_of<'a>(side: SideUnits<'a>, i: usize) -> Option<(&'a Entity, &'a str)> {
    let e = side.0.get(i)?;
    Some((e, side.1.get(e.span.clone())?))
}

/// The definition's own code in `unit`: from its header to its end, or
/// with `clip` to the unit's when that comes first.
fn code_in<'a>(side: SideUnits<'a>, unit: &Entity, clip: bool) -> Option<&'a str> {
    let first = side.2.partition_point(|r| r.start < unit.span.start);
    let r = side.2[first..]
        .iter()
        .take_while(|r| r.start < unit.span.end)
        .find(|r| clip || r.end <= unit.span.end)?;
    let code = side.1.get(r.start..r.end.min(unit.span.end))?;
    Some(from_header(code, short_name(&unit.name)))
}

/// The definitions both sides changed where one side moved code out and left a
/// copy of a line the other side edits (see [`moved::copy_left_alone`]), as
/// indices into `changes`. The edit reaches only one of the two, however clean
/// the definition merges by itself.
///
/// Not asked about definitions that share one scoped name (Go's `init`): they
/// are paired by position, so which of them is the old one is a guess.
///
/// Costs a comparison of the cores unless both sides changed one definition.
/// Only then are the other units gathered, once for each side.
fn copies_left(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    cores: &[Vec<std::ops::Range<usize>>; 3],
    opts: &line::MergeOptions,
) -> HashSet<usize> {
    let base: SideUnits = (units[0], src.base, &cores[0], |c| c.base);
    let ours: SideUnits = (units[1], src.ours, &cores[1], |c| c.ours.index);
    let theirs: SideUnits = (units[2], src.theirs, &cores[2], |c| c.theirs.index);
    // The unit of a change on one side and its definition's own code.
    fn own<'a>(side: SideUnits<'a>, c: &EntityChange) -> Option<(&'a Entity, &'a str)> {
        let (unit, text) = text_of(side, (side.3)(c)?)?;
        Some((unit, code_in(side, unit, false).unwrap_or(text)))
    }
    // The units a side added or changed: the change, the side's name, base's
    // text (empty for a new unit) and the side's.
    fn gather<'a>(
        changes: &[EntityChange],
        base: SideUnits<'a>,
        side: SideUnits<'a>,
    ) -> Vec<(usize, &'a str, &'a str, &'a str)> {
        let changed = changes.iter().enumerate().filter_map(|(i, c)| {
            let (unit, now) = text_of(side, (side.3)(c)?)?;
            let was = c.base.and_then(|b| text_of(base, b)).map_or("", |(_, t)| t);
            (was != now).then_some((i, family(&unit.name), was, now))
        });
        changed.collect()
    }
    let by_side = [std::cell::OnceCell::new(), std::cell::OnceCell::new()];
    let left = |i: usize, c: &EntityChange| {
        let (b, core) = own(base, c)?;
        let (o, t) = (own(ours, c)?, own(theirs, c)?);
        if b.kind == EntityKind::Interstitial || o.1 == core || t.1 == core || o.1 == t.1 {
            return None;
        }
        let sides = [(o, t, ours, &by_side[0]), (t, o, theirs, &by_side[1])];
        let found = sides.into_iter().any(|(mover, other, side, cell)| {
            let others: Vec<(&str, &str)> = cell
                .get_or_init(|| gather(changes, base, side))
                .iter()
                .filter(|(at, name, ..)| *at != i && *name != family(&mover.0.name))
                .map(|(.., was, now)| (*was, *now))
                .collect();
            let renamed = short_name(&mover.0.name) != short_name(&b.name);
            let alg = opts.diff_algorithm;
            moved::copy_left_alone(core, mover.1, other.1, renamed, &others, alg)
        });
        found.then_some(i)
    };
    let all = changes.iter().enumerate();
    all.filter_map(|(i, c)| left(i, c)).collect()
}

/// [`entity_caught`] for one reading of an empty container's unit: with
/// `clip`, its core is cut at the unit's end; without, it has no core.
#[allow(clippy::too_many_arguments)]
fn caught_reading(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parses: [&Parsed; 3],
    src: Sources,
    cores: &[Vec<std::ops::Range<usize>>; 3],
    opts: &line::MergeOptions,
    loose_kept: &dyn Fn(&str) -> bool,
    clip: bool,
    merged: &str,
) -> bool {
    let core_of = |side, unit: &Entity| code_in(side, unit, clip);
    let base: SideUnits = (units[0], src.base, &cores[0], |c| c.base);
    let ours: SideUnits = (units[1], src.ours, &cores[1], |c| c.ours.index);
    let theirs: SideUnits = (units[2], src.theirs, &cores[2], |c| c.theirs.index);
    let same = |e: &Entity, unit: &Entity| family(&e.name) == family(&unit.name);
    // Or only its container has a new name (`A.f`, now `B.f`).
    let renamed = renamed_containers(changes, units);
    let follows = |e: &Entity, unit: &Entity| {
        renamed.iter().any(|(now, was)| {
            let member = family(&e.name).strip_prefix(now);
            member.is_some_and(|m| m.starts_with('.'))
                && member == family(&unit.name).strip_prefix(was)
        })
    };
    // The types that only one version splits into members, asked about when a
    // member of one looks deleted.
    let texts = [src.base, src.ours, src.theirs];
    // The unit of a nested type that is split is its header: no core ends in it.
    let code = |side, i: Option<usize>| {
        let (unit, text) = text_of(side, i?)?;
        Some(code_in(side, unit, false).unwrap_or(text.trim()))
    };
    let codes: [&dyn Fn(&EntityChange) -> _; 3] = [
        &|c| code(base, c.base),
        &|c| code(ours, c.ours.index),
        &|c| code(theirs, c.theirs.index),
    ];
    let whole_types = std::cell::OnceCell::new();
    let find_whole = || whole_type_csharp::find(lang, changes, units, parses, texts, codes, merged);
    // A member added to a container the other side deleted.
    let added = deleted_parent::members_added_to_deleted(changes, units);
    if !added.is_empty() {
        // Unless the container is still there, whole, and has the member.
        let holds =
            |whole| whole_type_csharp::hold(&added, whole, units, parses, texts, codes, merged);
        if !holds(whole_types.get_or_init(find_whole)) {
            return true;
        }
    }
    // A member changed in a container the other side deleted. The matcher
    // may pair it with a look-alike the deleter added elsewhere (a rename,
    // below), while git puts the edit in a neighbour.
    let gone = |c: &EntityChange| [c.ours.index.is_none(), c.theirs.index.is_none()];
    let lost = [0, 1].map(|side| {
        changes
            .iter()
            .filter(|c| gone(c)[side])
            .filter_map(|c| c.base.and_then(|i| units[0].get(i)))
            .filter(|e| e.kind != EntityKind::Interstitial)
            .map(|e| e.name.as_str())
            .collect::<HashSet<_>>()
    });
    let edited_in_lost = changes.iter().any(|c| {
        let Some((unit, was)) = c.base.and_then(|i| text_of(base, i)) else {
            return false;
        };
        let was = core_of(base, unit).unwrap_or(was);
        [
            (c.ours.index, ours, &lost[1]),
            (c.theirs.index, theirs, &lost[0]),
        ]
        .into_iter()
        .any(|(i, side, lost)| {
            let mut outer = unit.name.as_str();
            let inside = std::iter::from_fn(|| {
                outer = split_member(outer)?.0;
                Some(outer)
            })
            .any(|o| lost.contains(o));
            inside
                && i.and_then(|i| text_of(side, i))
                    .is_some_and(|(e, now)| core_of(side, e).unwrap_or(now).trim() != was.trim())
        })
    });
    // That alone is no graft (git carries an edit along with a member moved
    // or a suite renamed): git also has to have changed a definition both
    // sides kept (its code merged from the two sides', whoever edited it),
    // or the loose code between definitions.
    if edited_in_lost {
        let mut expected: HashMap<String, usize> = HashMap::new();
        for c in changes {
            let found = c.base.and_then(|i| text_of(base, i)).zip(
                c.ours
                    .index
                    .and_then(|i| text_of(ours, i))
                    .zip(c.theirs.index.and_then(|i| text_of(theirs, i))),
            );
            let Some(((unit, was), ((oe, ot), (te, tt)))) = found else {
                continue;
            };
            if unit.kind == EntityKind::Interstitial {
                continue;
            }
            // An empty container's header says too little here.
            let cores =
                [(base, unit), (ours, oe), (theirs, te)].map(|(side, e)| code_in(side, e, false));
            let [b, o, t] = [(cores[0], was), (cores[1], ot), (cores[2], tt)]
                .map(|(core, whole)| core.unwrap_or(whole).trim());
            let want = if o == b && t == b {
                b.to_owned()
            } else if cores.contains(&None) {
                // No telling the definition's own code from what is folded
                // around it.
                continue;
            } else if o == b {
                t.to_owned()
            } else if t == b || o == t {
                o.to_owned()
            } else {
                let lm = line_merge(b, o, t, opts);
                if !lm.is_clean() {
                    continue;
                }
                lm.text.trim().to_owned()
            };
            *expected.entry(want).or_default() += 1;
        }
        if expected
            .into_iter()
            .any(|(code, n)| merged.matches(&code).count() < n)
            || !loose_kept(merged)
        {
            return true;
        }
    }
    changes.iter().any(|c| {
        let Some((unit, was)) = c.base.and_then(|i| text_of(base, i)) else {
            // Both sides added the same keyed statement (`exports.x = ...`,
            // `describe('x', ...)`) with different code: git keeps both, so
            // one silently overrides or shadows the other. The checks don't
            // flag it (a statement defines no symbol), so catch it here,
            // as they catch a function added twice.
            let o = c.ours.index.and_then(|i| text_of(ours, i));
            let t = c.theirs.index.and_then(|i| text_of(theirs, i));
            return matches!(
                (o, t),
                (Some((oe, ot)), Some((te, tt)))
                    if oe.kind == EntityKind::Statement
                        && te.kind == EntityKind::Statement
                        && ot.trim() != tt.trim()
            );
        };
        if unit.kind == EntityKind::Interstitial {
            return false;
        }
        let name = short_name(&unit.name);
        // No core found: treat the whole unit as code.
        let core = core_of(base, unit).unwrap_or(was);
        let (o, t) = (
            c.ours.index.and_then(|i| text_of(ours, i)),
            c.theirs.index.and_then(|i| text_of(theirs, i)),
        );
        // Both kept it under its name (or its container's new one): do their
        // edits to the code overlap?
        if let (Some((oe, ot)), Some((te, tt))) = (o, t) {
            if [oe, te].iter().all(|e| same(e, unit) || follows(e, unit)) {
                let oc = core_of(ours, oe).unwrap_or(ot);
                let tc = core_of(theirs, te).unwrap_or(tt);
                // Unless one side only moved the code elsewhere and git's
                // merge took the other's edit along (see `moved`).
                return oc != core
                    && tc != core
                    && oc != tc
                    && ((!line_merge(core, oc, tc, opts).is_clean()
                        && !moved::moved_edit(core, oc, tc, src.base, src.ours, src.theirs, merged)
                        && !moved::moved_edit(core, tc, oc, src.base, src.theirs, src.ours, merged))
                        // Or git put two insertions at one place in some order.
                        || slid_insert::clashes(lang, unit.kind, [core, oc, tc], opts));
            }
        }
        let (header, body) = core.split_once('\n').unwrap_or((core, ""));
        let header = code_line(header).unwrap_or("");
        [(o, ours, theirs), (t, theirs, ours)]
            .into_iter()
            .any(|(kept, keeper, other)| {
                // One side kept the definition under its name and changed its
                // code...
                let Some((kept, now)) = kept else {
                    return false;
                };
                let kept_code = core_of(keeper, kept);
                let unchanged = match (core_of(base, unit), kept_code) {
                    (Some(was), Some(is)) => own_code_kept(was, is),
                    // No telling the code from what is folded around it.
                    _ => now.contains(core),
                };
                if !same(kept, unit) || unchanged {
                    return false;
                }
                let kept_core = kept_code.unwrap_or(now);
                // A keyed statement whose body the other side kept in the file
                // (`req.__defineGetter__('x', function(){...})` rewritten as
                // `defineGetter(req, 'x', function x(){...})`): its key changed,
                // not its code, and git's line merge lines the edit up with it.
                // The other side must have added the body's lines to one unit
                // (a new one, or the one it folded the rewrite into): lines it
                // added here and there, or that every function has (`return
                // x;`), are no rewrite.
                if unit.kind == EntityKind::Statement
                    && changes.iter().any(|a| {
                        let Some((_, now)) = (other.3)(a).and_then(|i| text_of(other, i)) else {
                            return false;
                        };
                        // The unit paired with this one (under a new key) had
                        // none of it before: base's copy is this unit's.
                        let was = a
                            .base
                            .filter(|_| !std::ptr::eq(a, c))
                            .and_then(|i| text_of(base, i))
                            .map_or("", |(_, t)| t);
                        body_kept(body, was, now)
                    })
                {
                    return false;
                }
                // ...unless the other side still has the definition as it was, in
                // a container that stands whole there (a C# type that gained
                // an `#if` around a member), and git's merge edited it there.
                if moved::edited_in_place(core, kept_core, src.base, other.1, merged)
                    && whole_types
                        .get_or_init(find_whole)
                        .types
                        .iter()
                        .any(|(side, e)| {
                            std::ptr::eq(texts[*side], other.1) && encloses(&e.name, &unit.name)
                        })
                {
                    return false;
                }
                // ...or the other side already wrote that same change
                // itself (it split or rewrote the definition and carried the
                // edit along): nothing of the change is lost.
                if absorbed(core, kept_core, other.1, src.base) {
                    return false;
                }
                // ...and the other dropped it (or the matcher paired it with
                // other code), unless the unit paired with it or one the other
                // side added holds the body under the same header with a new
                // name: a rename, which the matcher may not pair when the
                // statements folded into the unit changed too.
                let mut copies = Vec::new();
                for (a, (e, t)) in changes
                    .iter()
                    .filter(|a| a.base.is_none() || std::ptr::eq(*a, c))
                    .filter_map(|a| Some((a, text_of(other, (other.3)(a)?)?)))
                {
                    let to = short_name(&e.name);
                    // Whole words only: `def` holds an `f`.
                    let want = replace_word(header, name);
                    if !name.is_empty()
                        && !to.is_empty()
                        && t.lines()
                            .filter_map(code_line)
                            .any(|l| replace_word(l, to) == want)
                    {
                        if t.contains(body) {
                            return false;
                        }
                        copies.push((a, e));
                    }
                }
                // Or the other side moved the code elsewhere (into a method,
                // say) and git's merge took this side's edit along (see
                // `moved`). A renamed, edited copy is not a move: whether it
                // is a rename is the matcher's call (its rename threshold),
                // unless the edit is plainly in it (see `renamed_edit`).
                if let [(a, e)] = copies[..] {
                    let (Some(copy), Some(edited)) = (core_of(other, e), kept_code) else {
                        return true;
                    };
                    let d = renamed_edit::Renamed {
                        kind: unit.kind,
                        base: core,
                        copy,
                        edited,
                        names: [name, short_name(&e.name)],
                    };
                    let others = changes.iter().filter(|x| !std::ptr::eq(*x, c));
                    let others = others.filter_map(|x| Some(text_of(base, x.base?)?.1));
                    let units: Vec<(&str, &str)> = changes
                        .iter()
                        .filter(|x| !std::ptr::eq(*x, a))
                        .filter_map(|x| {
                            let now = text_of(other, (other.3)(x)?)?.1;
                            let was = x.base.and_then(|b| text_of(base, b)).map_or("", |u| u.1);
                            (was != now).then_some((was, now))
                        })
                        .collect();
                    return !renamed_edit::landed(lang, &d, others, &units, opts, merged);
                }
                !copies.is_empty()
                    || !moved::moved_edit(core, "", kept_core, src.base, other.1, keeper.1, merged)
            })
    })
}

/// Whether `name` is a member of the container `outer`, at any depth.
fn encloses(outer: &str, name: &str) -> bool {
    let mut name = name;
    std::iter::from_fn(|| {
        name = split_member(name)?.0;
        Some(name)
    })
    .any(|o| o == outer)
}

/// Whether `merged` holds each function, class, method and type of the three
/// versions (`[base, ours, theirs]`), by kind and scoped name, as often as a
/// 3-way merge of the counts would. Of repeated names (two `impl K`) the sides
/// may have dropped the same copies or different ones. `renamed` maps a
/// container's new name to its name in base: a member the other side added
/// follows the rename.
fn definitions_placed(
    versions: [&[Entity]; 3],
    merged: &[Entity],
    renamed: &HashMap<&str, &str>,
) -> bool {
    // The scope and the name in it, by the scope's name in base.
    let key = |name: &str| {
        let name = family(name);
        let name = renamed.get(name).copied().unwrap_or(name);
        let (scope, member) = split_member(name).unwrap_or(("", name));
        let scope = renamed.get(scope).copied().unwrap_or(scope);
        (scope.to_owned(), member.to_owned())
    };
    let mut counts: HashMap<(EntityKind, (String, String)), [usize; 4]> = HashMap::new();
    for (i, v) in versions.into_iter().chain([merged]).enumerate() {
        for e in v {
            if matches!(
                e.kind,
                EntityKind::Function | EntityKind::Class | EntityKind::Method | EntityKind::Type
            ) {
                counts.entry((e.kind, key(&e.name))).or_default()[i] += 1;
            }
        }
    }
    counts.into_values().all(|[b, o, t, out]| {
        let both = (o + t).saturating_sub(b);
        if o == b {
            out == t
        } else if t == b {
            out == o
        } else if o == t && o < b {
            (both..=o).contains(&out)
        } else if o == t {
            out == o
        } else {
            out == both
        }
    })
}

/// Whether `deleter` (the side that dropped a definition) already carries
/// the change the other side made to it, `core` becoming `edited`: every
/// hunk of that change inserts code lines, and each hunk's code lines
/// together with the code line just before and just after it in `edited`
/// (its context; at least one must exist), in order and adjacent, occur
/// more often in `deleter` than in `base`. So the deleting side wrote that
/// same change, in that same place, itself (prometheus e752e733e12b: ours
/// split `commitSamples` into `commitFloats` and others, carrying theirs'
/// `newlyStale` edit). The context matters: an edited line alone may match
/// an unrelated edit the deleting side made elsewhere (fuzz: ours deletes
/// `f0` and turns `f1`'s `return c;` into `return c * 2;`, theirs makes the
/// same edit to `f0`), which would drop the change. A hunk that only deletes
/// lines, or whose code is already as common in `base`, is not proof
/// either: the change may be lost.
fn absorbed(core: &str, edited: &str, deleter: &str, base: &str) -> bool {
    fn code(text: &str) -> Vec<&str> {
        text.lines().filter_map(code_line).collect()
    }
    fn count(hay: &[&str], run: &[&str]) -> usize {
        if run.is_empty() || run.len() > hay.len() {
            return 0;
        }
        hay.windows(run.len()).filter(|w| *w == run).count()
    }
    let hunks = line::inserted_hunks(core, edited);
    if hunks.is_empty() {
        return false;
    }
    let lines: Vec<&str> = edited.split_inclusive('\n').collect();
    let (deleter, base) = (code(deleter), code(base));
    hunks.iter().all(|h| {
        let inner: Vec<&str> = lines
            .get(h.clone())
            .unwrap_or_default()
            .iter()
            .filter_map(|l| code_line(l))
            .collect();
        let before = lines
            .get(..h.start)
            .unwrap_or_default()
            .iter()
            .rev()
            .find_map(|l| code_line(l));
        let after = lines
            .get(h.end..)
            .unwrap_or_default()
            .iter()
            .find_map(|l| code_line(l));
        if inner.is_empty() || (before.is_none() && after.is_none()) {
            return false;
        }
        let run: Vec<&str> = before.into_iter().chain(inner).chain(after).collect();
        count(&deleter, &run) > count(&base, &run)
    })
}

/// Whether a unit that held `before` and now holds `after` gained `body`'s
/// code lines (at least two of them): at least 60% of them, each as many
/// more times as `body` holds it, so a copy the unit already had doesn't
/// count.
fn body_kept(body: &str, before: &str, after: &str) -> bool {
    let lines: Vec<&str> = body.lines().filter_map(code_line).collect();
    if lines.len() < 2 {
        return false;
    }
    let count = |src: &str, l: &str| src.lines().filter(|s| s.trim() == l).count();
    let kept = lines
        .iter()
        .filter(|l| count(after, l) >= count(before, l) + count(body, l))
        .count();
    kept * 5 >= lines.len() * 3
}

/// `code` from its first line naming `name` (the definition's header), so
/// leading doc comments and decorators don't count; all of it when no line
/// does.
fn from_header<'a>(code: &'a str, name: &str) -> &'a str {
    if name.is_empty() {
        return code;
    }
    let mut at = 0;
    for line in code.split_inclusive('\n') {
        if mentions(line, name) {
            return &code[at..];
        }
        at += line.len();
    }
    code
}

/// Whether a definition's own code (its core, see [`from_header`]) is the same
/// in `is` as in `was`. Whole lines above it don't count: a new comment that
/// names the definition makes the core start earlier.
fn own_code_kept(was: &str, is: &str) -> bool {
    is.trim_end()
        .strip_suffix(was.trim_end())
        .is_some_and(|above| {
            above
                .rsplit('\n')
                .next()
                .is_some_and(|l| l.trim().is_empty())
        })
}

/// Whether the semantic checks flag a real break (a dangling reference or a
/// clashing definition) in `merged`. Both-edited findings are review hints,
/// not breaks: git's clean result stands.
fn breaks(lang: Language, base: &str, ours: &str, theirs: &str, merged: &str) -> bool {
    use crate::checks::{check, FindingKind};
    check(lang, base, ours, theirs, merged)
        .iter()
        .any(|f| f.kind != FindingKind::BothEdited)
}

/// How many real breaks [`breaks`] would flag in `merged` (0 means none),
/// with base, ours and theirs already parsed: only `merged` is parsed (bead
/// yonk-3kdk). The count is recorded in `stats.jsonl` as `breaks`.
fn breaks_parsed(lang: Language, src: Sources, parsed: [&Parsed; 3], merged: &str) -> usize {
    use crate::checks::{check_parsed, FindingKind};
    let [b, o, t] = parsed;
    check_parsed(
        lang,
        [src.base, src.ours, src.theirs, merged],
        [Some(b), Some(o), Some(t), None],
    )
    .iter()
    .filter(|f| f.kind != FindingKind::BothEdited)
    .count()
}

/// A member missing on both sides may have moved into the adjacent
/// container on the deleting side. Treat a line conflict as evidence of
/// move against delete, independent of which side drives insertion order.
fn possible_member_move(changes: &[EntityChange], base: &[Entity]) -> bool {
    let missing = |c: &&EntityChange| {
        c.kind == EntityKind::Method
            && c.base.is_some()
            && c.ours.index.is_none()
            && c.theirs.index.is_none()
    };
    if !changes
        .iter()
        .any(|c| c.kind == EntityKind::Method && c.base.is_none())
    {
        return false;
    }
    for member in changes.iter().filter(missing) {
        let owner = scope(member, true);
        let Some(head) = changes.iter().find(|c| {
            c.base.is_some()
                && c.name == owner
                && c.ours.index.is_some() != c.theirs.index.is_some()
        }) else {
            continue;
        };
        let Some(i) = head.base else { continue };
        let sibling = |e: &&Entity| {
            (is_container(e.kind) || e.kind == EntityKind::Method)
                && unit_scope(&e.name, e.kind, true) == scope(head, true)
        };
        let prev = base.get(..i).and_then(|s| s.iter().rev().find(sibling));
        let next = base.get(i + 1..).and_then(|s| s.iter().find(sibling));
        if changes.iter().any(|c| {
            c.kind == EntityKind::Method
                && c.base.is_none()
                && (if head.ours.index.is_none() {
                    c.ours.index
                } else {
                    c.theirs.index
                })
                .is_some()
                && [prev, next]
                    .into_iter()
                    .flatten()
                    .any(|e| e.name == scope(c, true))
        }) {
            return true;
        }
    }
    false
}

/// Read both resolutions, rejecting unexpected markers even inside a block.
fn line_picks(text: &str, size: usize) -> Option<[String; 2]> {
    let width = if size == 0 {
        line::DEFAULT_MARKER_SIZE
    } else {
        size.min(line::MAX_MARKER_SIZE)
    };
    let mut picks = [String::new(), String::new()];
    let mut state = 0;
    for row in text.split_inclusive('\n') {
        let marker = row.as_bytes().get(..width).and_then(|prefix| {
            let first = *prefix.first()?;
            prefix.iter().all(|&b| b == first).then_some(first)
        });
        match (state, marker) {
            (0, Some(b'<')) => state = 1,
            (1, Some(b'|')) => state = 2,
            (1 | 2, Some(b'=')) => state = 3,
            (3, Some(b'>')) => state = 0,
            (_, Some(b'<' | b'|' | b'=' | b'>')) => return None,
            _ => {
                if state == 0 || state == 1 {
                    picks[0].push_str(row);
                }
                if state == 0 || state == 3 {
                    picks[1].push_str(row);
                }
            }
        }
    }
    (state == 0).then_some(picks)
}

/// A line conflict can isolate just the header of a deleted class. Check
/// both resolutions before offering that block to the user.
fn safe_parent_conflict(
    lang: Language,
    src: Sources,
    units: [&[Entity]; 3],
    changes: &[EntityChange],
    text: &str,
    size: usize,
) -> Option<()> {
    let [base, ours, theirs] = units;
    let mut required = Vec::new();
    for (side, kept, source) in [(0, ours, src.ours), (1, theirs, src.theirs)] {
        let index = |c: &EntityChange| {
            if side == 0 {
                c.ours.index
            } else {
                c.theirs.index
            }
        };
        let changed = |c: &EntityChange| -> Option<bool> {
            let Some(i) = index(c) else {
                return Some(false);
            };
            let Some(j) = c.base else { return Some(true) };
            let old = base.get(j)?;
            let new = kept.get(i)?;
            Some(
                old.name != new.name
                    || !same_code(
                        source.get(new.span.clone())?,
                        src.base.get(old.span.clone())?,
                    ),
            )
        };
        for c in changes {
            if c.ours.index.is_some() == c.theirs.index.is_some()
                || !(is_container(c.kind) || c.kind == EntityKind::Method)
            {
                continue;
            }
            let (Some(j), Some(i)) = (c.base, index(c)) else {
                continue;
            };
            let old = base.get(j)?;
            let new = kept.get(i)?;
            let member = |e: &Entity, name: &str| {
                e.kind == EntityKind::Method && within(unit_scope(&e.name, e.kind, true), name)
            };
            if !base.iter().any(|e| member(e, &old.name)) {
                continue;
            }
            let mut touched = changed(c)?;
            for m in changes {
                if m.kind != EntityKind::Method || index(m).is_none() {
                    continue;
                }
                let belongs = match m.base {
                    Some(b) => member(base.get(b)?, &old.name),
                    None => member(kept.get(index(m)?)?, &new.name),
                };
                if belongs && changed(m)? {
                    touched = true;
                    break;
                }
            }
            if !touched {
                continue;
            }
            let mut end = new.span.end;
            for e in kept.get(i + 1..)? {
                if member(e, &new.name)
                    || e.name
                        .strip_prefix(CLASS_END)
                        .is_some_and(|n| within(n, &new.name))
                {
                    end = e.span.end;
                } else if e.kind != EntityKind::Interstitial {
                    break;
                }
            }
            required.push((
                side,
                from_header(source.get(new.span.start..end)?, &new.name).trim(),
            ));
        }
    }
    if required.is_empty() {
        return Some(());
    }
    let picks = line_picks(text, size)?;
    for (side, body) in required {
        if !picks.get(side)?.contains(body) {
            return None;
        }
    }
    for (ours_side, pick, source, entities) in [
        (true, &picks[0], src.ours, ours),
        (false, &picks[1], src.theirs, theirs),
    ] {
        crate::parse::parse_entities(lang, pick).ok()?;
        for c in changes {
            let (this, other) = if ours_side {
                (&c.ours, &c.theirs)
            } else {
                (&c.theirs, &c.ours)
            };
            let Some(i) = this.index else { continue };
            if c.base.is_some() && this.change == Change::Unchanged {
                continue;
            }
            if other.index.is_some() && other.change != Change::Unchanged {
                continue;
            }
            let e = entities.get(i)?;
            if !pick.contains(from_header(source.get(e.span.clone())?, &e.name).trim()) {
                return None;
            }
        }
    }
    Some(())
}

/// A trivial merge or a line fallback: no entity counts.
fn report(outcome: MergeOutcome, strategy: MergeStrategy) -> MergeReport {
    let line_conflicts = match strategy {
        // One side unchanged or both identical: git's line merge is clean.
        MergeStrategy::Trivial => Some(0),
        // The line fallback *is* git's line merge.
        MergeStrategy::Line(_) => Some(outcome.conflicts()),
        MergeStrategy::Entity | MergeStrategy::GitIdentical => None,
    };
    MergeReport {
        outcome,
        strategy,
        entities: None,
        import_sets: 0,
        line_conflicts,
        breaks: 0,
        refused_clean: false,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    }
}

/// Whole-file line merge, reported as a fallback for `reason`.
fn line_report(
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
    reason: FallbackReason,
) -> MergeReport {
    let m = line_merge(base, ours, theirs, opts);
    report(line_outcome(m), MergeStrategy::Line(reason))
}

/// Whole-file line merge for a parse error or an ambiguous match, reported
/// as a fallback for `reason`. Like [`line_report`], except that when that
/// merge conflicts (with Myers, as `git merge-file` runs it) but the
/// histogram merge `git merge` runs is clean, the histogram result is
/// returned: Yonk never conflicts where `git merge` would not. That result
/// is refused, and the conflict kept, when a semantic check flags a break
/// in it (a dangling reference or a clashing definition), as for
/// [`FallbackReason::EntityConflict`]. A version that does not parse
/// yields no findings, so a parse error takes `git merge`'s result as is.
///
/// Not used for a move against a delete (`relocated`): there a clean line
/// merge, whichever diff it uses, is a false clean merge.
fn git_line_report(
    lang: Language,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
    reason: FallbackReason,
) -> MergeReport {
    let lm = line_merge(base, ours, theirs, opts);
    if !lm.is_clean() && opts.diff_algorithm != line::DiffAlgorithm::Histogram {
        let histogram = line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            ..*opts
        };
        let h = line_merge(base, ours, theirs, &histogram);
        if h.is_clean() && !breaks(lang, base, ours, theirs, &h.text) {
            return report(MergeOutcome::Clean(h.text), MergeStrategy::Line(reason));
        }
    }
    report(line_outcome(lm), MergeStrategy::Line(reason))
}

/// [`git_line_report`] for a file whose section comments both sides changed
/// around ([`comments::unsafe_to_fold`]). Myers can pair a comment with a
/// look-alike and cleanly put an addition on its wrong side, so a clean
/// result only stands when the histogram diff, which `git merge` runs, gives
/// the same text; else the histogram merge decides.
fn contested_line_report(
    lang: Language,
    src: Sources,
    opts: &line::MergeOptions,
    reason: FallbackReason,
) -> MergeReport {
    let Sources { base, ours, theirs } = src;
    let r = git_line_report(lang, base, ours, theirs, opts, reason);
    if opts.diff_algorithm == line::DiffAlgorithm::Histogram
        || !matches!(r.outcome, MergeOutcome::Clean(_))
    {
        return r;
    }
    let histogram = line::MergeOptions {
        diff_algorithm: line::DiffAlgorithm::Histogram,
        ..*opts
    };
    line_report(base, ours, theirs, &histogram, reason)
}

/// A line-merge fallback taken after parsing (an ambiguous match, a
/// misplaced member, a delete against a swap), checked like the entity
/// path's clean results (bead yonk-enh0): when its merge is clean but drops
/// a binding the merged code still uses (an import one side removed with its
/// uses while the other side added a use far from it, or a definition one
/// side deleted while the other added a call, see `unbound::units`), the
/// whole file conflicts instead. The units are not trusted to localize the
/// conflict here: the match that made this a fallback is the doubtful part.
/// A lost binding no unit is blamed for leaves the clean result standing,
/// counted in [`MergeReport::breaks`]. A parse error before this point has
/// no parses to check, and keeps git's result.
fn unbound_fallback(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    units: [&[Entity]; 3],
    changes: &[EntityChange],
    opts: &line::MergeOptions,
    r: MergeReport,
) -> MergeReport {
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    if !validate::may_lose_names(lang, src, parses, changes) {
        return r;
    }
    let names = unbound::unresolved(lang, changes, units, src, parses, text);
    if names.is_empty() {
        return r;
    }
    let imports = unbound::lost(lang, units, src, parses, &names, false);
    let force = unbound::units(lang, changes, units, parses, src, &names, &imports, text);
    let dangling = unbound::lost(lang, units, src, parses, &names, true).len();
    if force.is_empty() {
        return MergeReport {
            breaks: dangling,
            ..r
        };
    }
    let whole = whole_file_conflict(src.base, src.ours, src.theirs, opts);
    MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: whole.text,
            conflicts: whole.conflicts,
        },
        // Git's line merge was clean: the conflict is Yonk's.
        line_conflicts: Some(0),
        breaks: dangling,
        ..r
    }
}

/// `r`, or the clean merge of a rule that looks at the whole file, before it
/// is split into units. Asked only when everything else left a conflict, and
/// not about one that Yonk keeps on purpose (git merges it cleanly, or a check
/// found a break). A result that fails a check leaves `r` as it was.
fn whole_file_rules(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let deliberate = r.breaks > 0 || r.refused_clean || r.line_conflicts == Some(0);
    if matches!(r.outcome, MergeOutcome::Clean(_)) || deliberate {
        return r;
    }
    let texts = [src.base, src.ours, src.theirs];
    // Whether the text is the `moved` rule's, which made the edit in the code
    // that moved and checks for copies itself (`Values::stays`).
    let mut followed = false;
    let Some(text) = offered("line_endings", line_endings::merge(texts, opts, lang))
        .or_else(|| {
            // Not for C#, whose verbatim strings and `foreach` and `lock`
            // headers it doesn't know: the larger side's lines around the
            // shared ones can change what those mean.
            let known = lang.name() != "csharp";
            let text = known.then(|| same_edit::merge(texts, opts, lang));
            offered("same_edit", text.flatten())
        })
        .or_else(|| {
            let text = offered("moved", moved::merge(lang, src, parses, opts));
            followed = text.is_some();
            text
        })
        .or_else(|| {
            let left = r.outcome.text();
            let text = both_added_statements::merge(texts, parses, opts, lang, left);
            offered("both_added_statements", text)
        })
        .or_else(|| offered("renamed_beside", renamed_beside::merge(texts, opts, lang)))
    else {
        return r;
    };
    // First of the checks: the others find nothing in a text that doesn't parse.
    let Ok(result) = parse_with_tree(lang, &text) else {
        return r;
    };
    if crate::parse::error_added(lang, parses, &result) {
        return r;
    }
    let result = result.entities;
    let units = parses.map(|p| p.entities.as_slice());
    let [b, o, t] = units;
    let changes = match_entities_with(b, o, t, src, &MatchOptions::for_language(lang));
    let copied = || {
        let cores = units.map(|v| {
            let named = v.iter().filter(|e| e.kind != EntityKind::Interstitial);
            named.map(|e| e.span.clone()).collect::<Vec<_>>()
        });
        !copies_left(&changes, units, src, &cores, opts).is_empty()
    };
    let refused = !definitions_placed(units, &result, &HashMap::new())
        || doubled_entry(lang, texts, &text)
        || breaks_parsed(lang, src, parses, &text) > 0
        || !unbound::unresolved(lang, &changes, units, src, parses, &text).is_empty()
        || comments::openers(lang)
            .is_some_and(|openers| comments::misplaced(texts, &text, openers))
        || (!followed && copied())
        || !rival_whole_types(lang, &changes, parses, src).is_empty()
        || !nested_enums::rivals(lang, &changes, units, parses, src).is_empty();
    if refused {
        return r;
    }
    // A caller with another line diff can get here where `git merge` is clean:
    // then git's text or the conflict, no third text.
    let lm = line_merge(src.base, src.ours, src.theirs, opts);
    if git_clean(lm, src.base, src.ours, src.theirs, opts).is_some_and(|git| git != text) {
        return r;
    }
    if let Some(trace) = trace {
        trace.entities.clear();
    }
    MergeReport {
        outcome: MergeOutcome::Clean(text),
        strategy: MergeStrategy::Entity,
        entities: Some(EntityCounts::from_changes(&changes)),
        import_sets: 0,
        ..r
    }
}

/// Whether the merged `text` of three versions that all parse does so too,
/// also by the rules its grammar doesn't check ([`crate::parse::missed_error`]).
fn parses_whole(lang: Language, text: &str) -> bool {
    parse_with_tree(lang, text).is_ok_and(|p| !crate::parse::missed_error(lang, [&p; 3]))
}

/// `r`, or a whole-file conflict when git's clean line merge of three versions
/// that parse doesn't: one side unwrapped a block and the other moved its
/// closer, and each took out or put in a line of its own. Only for versions
/// without a syntax error, or the error may be theirs.
///
/// Not asked about the entity merge's own text, which [`validate`] parsed, nor
/// about git's in place of an entity conflict, parsed before it was taken.
fn refuse_unparsed(
    lang: Language,
    src: Sources,
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    let parsed = matches!(
        r.strategy,
        MergeStrategy::Trivial
            | MergeStrategy::Entity
            | MergeStrategy::Line(FallbackReason::EntityConflict)
    );
    if parsed || parses_whole(lang, text) {
        return r;
    }
    refused(src, opts, r, trace)
}

/// `r`, or a whole-file conflict when its clean text has a change on the
/// wrong side of a look-alike comment ([`comments::misplaced`], bead
/// yonk-nrtxs). Every path that can give a clean text ends here, git's line
/// merge included: it makes the same mistake, so its agreement proves
/// nothing.
fn refuse_misplaced(
    lang: Language,
    src: Sources,
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let Sources { base, ours, theirs } = src;
    let (MergeOutcome::Clean(text), Some(openers)) = (&r.outcome, comments::openers(lang)) else {
        return r;
    };
    if !comments::misplaced([base, ours, theirs], text, openers) {
        return r;
    }
    refused(src, opts, r, trace)
}

/// `r`, or a whole-file conflict when its clean text has a definition that one
/// side added in another class than that side ([`strayed_definition`]). Every
/// path that parsed the versions ends here, git's line merge included.
fn refuse_strayed(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    match &r.outcome {
        MergeOutcome::Clean(text) if strayed_definition::strayed(lang, src, parses, text) => {
            refused(src, opts, r, trace)
        }
        _ => r,
    }
}

/// `r`, or a whole-file conflict when its clean text has one side's new code on
/// the wrong side of a statement that the file repeats ([`repeated_places`]).
/// Every path that parsed the versions ends here, for the reason
/// [`refuse_misplaced`] gives.
fn refuse_between_copies(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    match &r.outcome {
        MergeOutcome::Clean(text) if repeated_places::misplaced(lang, src, parses, text) => {
            refused(src, opts, r, trace)
        }
        _ => r,
    }
}

/// `r`, or a whole-file conflict when it is clean and both sides give a Go
/// constant another expression to repeat ([`go_const_repeats`]). Mostly the
/// block is one unit, which conflicts alone: this is for the other paths.
fn refuse_rival_constants(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let clean = matches!(r.outcome, MergeOutcome::Clean(_));
    if clean && go_const_repeats::at_top_level(lang, src, parses) {
        return refused(src, opts, r, trace);
    }
    r
}

/// `r`, with a conflict around each stand-alone comment that one side deleted
/// and its text has all the same ([`revived_comment`]). Every path ends here,
/// for the reason [`refuse_misplaced`] gives, and a text that conflicts
/// elsewhere too: the comment is back outside its markers.
fn refuse_revived_comment(
    lang: Language,
    src: Sources,
    opts: &line::MergeOptions,
    r: MergeReport,
) -> MergeReport {
    let Some(openers) = comments::openers(lang) else {
        return r;
    };
    let Some((merged, found)) = revived_comment::check(src, r.outcome.text(), openers, opts) else {
        return r;
    };
    let clean = matches!(r.outcome, MergeOutcome::Clean(_));
    let line_conflicts = r
        .line_conflicts
        .unwrap_or_else(|| line_merge(src.base, src.ours, src.theirs, opts).conflicts);
    MergeReport {
        outcome: MergeOutcome::Conflict {
            merged,
            conflicts: r.outcome.conflicts() + found,
        },
        // Not git's text any more.
        strategy: match r.strategy {
            MergeStrategy::GitIdentical => MergeStrategy::Entity,
            strategy => strategy,
        },
        line_conflicts: Some(line_conflicts),
        refused_clean: r.refused_clean || clean && line_conflicts == 0 && r.breaks == 0,
        ..r
    }
}

/// `r`, or its clean text with a conflict where a C# `using` was that one
/// side removed and code of the other side may need
/// ([`lost_using_csharp`]). Every path that parsed the versions ends here:
/// git's line merge drops the `using` too.
fn refuse_lost_using(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    let Sources { base, ours, theirs } = src;
    let (merged, conflicts) =
        match lost_using_csharp::check(lang, [base, ours, theirs], parses, text, opts) {
            None => return r,
            Some(lost_using_csharp::Lost::Unplaced) => return refused(src, opts, r, trace),
            Some(lost_using_csharp::Lost::Conflict(merged, conflicts)) => (merged, conflicts),
        };
    if let Some(trace) = trace {
        for e in trace.entities.iter_mut().filter(|e| e.kind == "import") {
            e.decision = crate::provenance::Decision::Conflict;
        }
    }
    with_conflicts(src, opts, r, merged, conflicts)
}

/// `r`, or its clean text with a conflict for each Rust enum in which both
/// sides make one variant count from another place ([`enum_starts_rust`]).
/// Every path that parsed the versions ends here: git merges it clean too.
fn refuse_rival_starts(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    let texts = [src.base, src.ours, src.theirs];
    let found = match enum_starts_rust::check(lang, texts, parses, text, opts) {
        None => return r,
        Some(enum_starts_rust::Rival::Unplaced) => return refused(src, opts, r, trace),
        Some(enum_starts_rust::Rival::Conflict(found)) => found,
    };
    if let Some(trace) = trace {
        for e in trace.entities.iter_mut().filter(|e| found.holds(&e.name)) {
            e.decision = crate::provenance::Decision::Conflict;
        }
    }
    with_conflicts(src, opts, r, found.text, found.conflicts)
}

/// The clean result `r` with `merged` for its text, which has `conflicts` of
/// Yonk's own.
fn with_conflicts(
    src: Sources,
    opts: &line::MergeOptions,
    r: MergeReport,
    merged: String,
    conflicts: usize,
) -> MergeReport {
    let line_conflicts = r
        .line_conflicts
        .unwrap_or_else(|| line_merge(src.base, src.ours, src.theirs, opts).conflicts);
    MergeReport {
        outcome: MergeOutcome::Conflict { merged, conflicts },
        // Not git's text any more.
        strategy: match r.strategy {
            MergeStrategy::GitIdentical => MergeStrategy::Entity,
            strategy => strategy,
        },
        entities: r.entities.map(|n| EntityCounts {
            conflicted: n.conflicted + conflicts,
            ..n
        }),
        line_conflicts: Some(line_conflicts),
        refused_clean: line_conflicts == 0 && r.breaks == 0,
        ..r
    }
}

/// `r`, or a whole-file conflict when it is clean and both sides changed one
/// TypeScript enum in ways that must conflict ([`rewrapped_enums`]). Every path
/// that parsed the versions ends here: git merges it clean too.
fn refuse_rewrapped_enum(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    if matches!(r.outcome, MergeOutcome::Clean(_)) && rewrapped_enums::rivals(lang, parses, src) {
        return refused(src, opts, r, trace);
    }
    r
}

/// `r`, or git's line merge where that conflicts and the clean text of `r` has
/// a line more or less often than the versions allow ([`lines_kept`]).
fn refuse_line_counts(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let Sources { base, ours, theirs } = src;
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    let lm = line_merge(base, ours, theirs, opts);
    let entities = parses.map(|p| p.entities.as_slice());
    if git_clean(lm, base, ours, theirs, opts).is_some()
        || lines_kept::kept(lang, [base, ours, theirs], entities, text)
    {
        return r;
    }
    if let Some(trace) = trace {
        trace.entities.clear();
    }
    line_report(base, ours, theirs, opts, FallbackReason::LinesNotKept)
}

/// `r`, or its clean text with a conflict where one side's code uses a member
/// under the name that the other side changed wherever the file has it, and
/// git conflicts too ([`renamed_member`]).
fn refuse_renamed_member(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    let Sources { base, ours, theirs } = src;
    let texts = [base, ours, theirs];
    let mut line_conflicts = 0;
    // What taking either side in git's conflicts gives; `None` when git is
    // clean, whose text is then as good as this one.
    let git = || {
        let lm = line_merge(base, ours, theirs, opts);
        line_conflicts = lm.conflicts;
        let picks = line_picks(&lm.text, opts.marker_size).unwrap_or_default();
        git_clean(lm, base, ours, theirs, opts)
            .is_none()
            .then_some(picks)
    };
    let Some(found) = renamed_member::check(lang, texts, parses, text, opts, git) else {
        return r;
    };
    if let Some(trace) = trace {
        let hit = |name: &String| found.entities.contains(name);
        for e in trace.entities.iter_mut().filter(|e| hit(&e.name)) {
            e.decision = crate::provenance::Decision::Conflict;
        }
    }
    MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: found.text,
            conflicts: found.conflicts,
        },
        entities: r.entities.map(|n| EntityCounts {
            conflicted: n.conflicted + found.conflicts,
            ..n
        }),
        line_conflicts: Some(line_conflicts),
        ..r
    }
}

/// `r`, or its clean text with a conflict around an import that one side
/// added of a name which the other side's new code reads as a builtin or a
/// global, where git conflicts too ([`crate::imports::captured`]).
fn refuse_captured_import(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    use crate::imports::captured::{conflicts, Captured};
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    if r.line_conflicts == Some(0) {
        return r;
    }
    let Sources { base, ours, theirs } = src;
    let Some(found) = conflicts(lang, [base, ours, theirs], parses, text, opts) else {
        return r;
    };
    let lm = line_merge(base, ours, theirs, opts);
    let line_conflicts = lm.conflicts;
    if git_clean(lm, base, ours, theirs, opts).is_some() {
        return r;
    }
    let (merged, conflicts) = match found {
        Captured::Unplaced => return refused(src, opts, r, trace),
        Captured::Conflict(merged, conflicts) => (merged, conflicts),
    };
    if let Some(trace) = trace {
        for e in trace.entities.iter_mut().filter(|e| e.kind == "import") {
            e.decision = crate::provenance::Decision::Conflict;
        }
    }
    MergeReport {
        outcome: MergeOutcome::Conflict { merged, conflicts },
        entities: r.entities.map(|n| EntityCounts {
            conflicted: n.conflicted + conflicts,
            ..n
        }),
        line_conflicts: Some(line_conflicts),
        ..r
    }
}

/// Whether one side deleted a definition that the other moved, so `merged`,
/// a clean text, can't be right. In a swap the matcher can call either of the
/// two the moved one, so it is enough that the other side moved anything and
/// `merged` still has the deleted definition.
fn delete_against_move(
    changes: &[EntityChange],
    base: &[Entity],
    src: Sources,
    merged: &str,
) -> bool {
    let passed = |c: &EntityChange, side: fn(&EntityChange) -> &Side| {
        side(c).change == Change::Moved && moved_copies::moved(changes, base, src.base, c, side)
    };
    let moved = |side| changes.iter().any(|c| passed(c, side));
    let (ours_moved, theirs_moved) = (moved(|c| &c.ours), moved(|c| &c.theirs));
    changes.iter().any(|c| {
        if matches!(
            c.kind,
            EntityKind::Interstitial | EntityKind::Statement | EntityKind::Import
        ) {
            return false;
        }
        let (keeper, reordered, deleter): (fn(&EntityChange) -> &Side, _, _) =
            match (&c.ours.change, &c.theirs.change) {
                (Change::Deleted, _) => (|c| &c.theirs, theirs_moved, src.ours),
                (_, Change::Deleted) => (|c| &c.ours, ours_moved, src.theirs),
                _ => return false,
            };
        let kept = || {
            let text = c.base.and_then(|i| src.base.get(base.get(i)?.span.clone()));
            text.map(str::trim)
                .is_some_and(|t| merged.matches(t).count() > deleter.matches(t).count())
        };
        passed(c, keeper) || (keeper(c).change == Change::Unchanged && reordered && kept())
    })
}

/// `r`, or a whole-file conflict when it is clean and one side deleted a
/// definition that the other moved ([`delete_against_move`]): git's text can
/// keep the moved copy, losing the delete without a word (bead yonk-fae20).
/// The line merge, git's or a fallback's, can't be trusted here either. Nor can
/// any path when the sides renamed two definitions to one name
/// ([`doubled_definitions::renamed_together`]), which needs the same matching.
/// A statement outside every definition has no entity to match:
/// [`deleted_statement`] looks for it, and [`added_below`] for one that came
/// out above a definition it was written below.
fn refuse_by_changes(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let MergeOutcome::Clean(text) = &r.outcome else {
        return r;
    };
    if deleted_statement::came_back(lang, src, parses, text) {
        return refused(src, opts, r, trace);
    }
    let [b, o, t] = parses.map(|p| p.entities.as_slice());
    if misplaced_edit::misplaced_edit(lang, src, parses, &[], [b, o, t], text) {
        return refused(src, opts, r, trace);
    }
    if added_below::came_above(lang, src, parses, text) {
        return refused(src, opts, r, trace);
    }
    // Most merges delete and rename nothing: skip matching when both sides kept every name.
    fn names(v: &[Entity]) -> HashSet<&str> {
        v.iter().map(|e| e.name.as_str()).collect()
    }
    let (ours, theirs) = (names(o), names(t));
    if b.iter()
        .all(|e| ours.contains(e.name.as_str()) && theirs.contains(e.name.as_str()))
    {
        return r;
    }
    let changes = match_entities_with(b, o, t, src, &MatchOptions::for_language(lang));
    if !delete_against_move(&changes, b, src, text)
        && !doubled_definitions::renamed_together(lang, src, parses, &changes, text)
    {
        return r;
    }
    refused(src, opts, r, trace)
}

/// `r`, or a whole-file conflict when it is clean, a C# type stayed whole for
/// an `#if` between its members, and the merge of the same versions split into
/// members conflicts ([`hidden_members_csharp`]).
fn refuse_hidden(
    src: Sources,
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
    shown_clean: &mut dyn FnMut() -> bool,
) -> MergeReport {
    if !matches!(r.outcome, MergeOutcome::Clean(_)) || shown_clean() {
        return r;
    }
    refused(src, opts, r, trace)
}

/// Whether the merge of `texts`, the versions that [`hidden_members_csharp::shown`]
/// gives, is clean.
fn shown_merge_clean(
    path: &Path,
    lang: Language,
    [base, ours, theirs]: &[String; 3],
    opts: &MergeOptions,
    policy: bump::BumpPolicy,
) -> bool {
    let _runs = git_text::Scope::new(base, ours, theirs);
    // The bumps are the caller's to report.
    let (shown, _) = with_bump_policy(policy, || {
        merge_code(path, lang, base, ours, theirs, opts, None)
    });
    shown.is_ok_and(|s| matches!(s.outcome, MergeOutcome::Clean(_)))
}

/// The clean result `r` turned into a whole-file conflict. A fallback that
/// never matched entities keeps its reason.
fn refused(
    src: Sources,
    opts: &line::MergeOptions,
    r: MergeReport,
    trace: Option<&mut crate::provenance::Trace>,
) -> MergeReport {
    let Sources { base, ours, theirs } = src;
    if let Some(trace) = trace {
        trace.entities.clear();
    }
    let strategy = match r.strategy {
        MergeStrategy::Line(
            reason @ (FallbackReason::ParseError
            | FallbackReason::ParseCancelled
            | FallbackReason::TooLarge),
        ) => MergeStrategy::Line(reason),
        _ => MergeStrategy::Line(FallbackReason::Ambiguous),
    };
    // Left unknown, stats would take this conflict's count for git's.
    let line_conflicts = r
        .line_conflicts
        .unwrap_or_else(|| line_merge(base, ours, theirs, opts).conflicts);
    let whole = whole_file_conflict(base, ours, theirs, opts);
    MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: whole.text,
            conflicts: whole.conflicts,
        },
        strategy,
        entities: None,
        import_sets: 0,
        line_conflicts: Some(line_conflicts),
        refused_clean: line_conflicts == 0 && r.breaks == 0,
        ..r
    }
}

/// The whole file as one conflict block: ours against theirs.
fn whole_file_conflict(base: &str, ours: &str, theirs: &str, opts: &line::MergeOptions) -> Merged {
    let mut out = Merged::empty(ours.len() + theirs.len() + 64, "\n");
    conflict(&mut out, opts, base, ours, theirs);
    out
}

/// A line merge as a [`MergeOutcome`].
fn line_outcome(m: line::LineMerge) -> MergeOutcome {
    if m.is_clean() {
        MergeOutcome::Clean(m.text)
    } else {
        MergeOutcome::Conflict {
            merged: m.text,
            conflicts: m.conflicts,
        }
    }
}

/// How many top-level literals both sides changed had one key added on
/// both sides with different values or in different places
/// ([`object_keys::clashes`]): git's clean line merge then holds the key
/// twice, a false clean merge (a silent override in JS and Python, an
/// error in TypeScript). So does a list with an item one side moved and the
/// other removed or moved elsewhere ([`list_append::clashes`]): git's clean
/// line merge then revives or doubles the item. 0 means none. Each one
/// counts as a break caught ([`MergeReport::breaks`]).
fn literal_clashes(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
) -> usize {
    changes
        .iter()
        .filter(|c| c.kind == EntityKind::Constant)
        .filter(|c| {
            let (Some(Some(b)), Some(Some(o)), Some(Some(t))) = (
                slice(src.base, units[0], c.base),
                slice(src.ours, units[1], c.ours.index),
                slice(src.theirs, units[2], c.theirs.index),
            ) else {
                return false;
            };
            o != b
                && t != b
                && o != t
                && (object_keys::clashes(lang, b, o, t) || list_append::clashes(lang, b, o, t))
        })
        .count()
}

/// Line-level merge with the default labels and the given style and size.
fn line_merge(base: &str, ours: &str, theirs: &str, opts: &line::MergeOptions) -> line::LineMerge {
    git_text::whole_lines(base, ours, theirs, opts)
}

/// Name of the unit holding everything after the last named entity.
const TRAILER: &str = "$";

/// Name of the unit holding the file header: the code before the first
/// named entity, up to its last non-blank line; see [`units_with_ends`].
const HEADER: &str = "^";

/// Name prefix of the unit holding the code right after a class's last
/// member (`$end:C` for class `C`); see [`units_with_ends`].
const CLASS_END: &str = "$end:";

/// Name prefix of the unit holding a top-level block's opener (`if FLAG:`
/// and the block's own code before its first definition) after another
/// unit, when one version emptied the block: `^open:if FLAG`. See
/// [`emptied_openers`] and [`units_with_ends`].
const BLOCK_OPEN: &str = "^open:";

/// Single-version test fixtures have no changes to class followers.
#[cfg(test)]
fn units(
    entities: Vec<Entity>,
    src: &str,
    nested: bool,
    comments: Option<&[&str]>,
    emptied: &HashSet<String>,
) -> Vec<Entity> {
    units_with_ends(entities, src, nested, comments, emptied, &HashSet::new())
}

/// Fold the interstitials into named units, so the units still tile the
/// file. Blank lines and lone closers (`}`, `);`) go to the named entity
/// after them, except closers that end the previous unit's last line (the
/// `;` of `function f() {...};`), which stay with it. An interstitial with
/// code or comments goes to the named entity before it, up to its last
/// non-blank line (a top-level statement stays with what precedes it, so an
/// entity inserted after it on both sides can't carry it twice); its
/// trailing blank lines go forward. When it
/// follows the last member of a class (TS/JS, Python), it becomes a unit of
/// its own named [`CLASS_END`] + class, so members added at the end of the
/// class on both sides land inside it, before that code. Content before
/// the first named entity is the [`HEADER`] unit up to its last non-blank
/// line (blank lines go forward); whatever follows the last named
/// entity's unit becomes one interstitial unit named [`TRAILER`].
///
/// With `comments` (the language's comment openers), a stand-alone comment
/// block between two top-level definitions becomes one unit per paragraph,
/// named [`comments::COMMENT`] + its text, instead of folding into the unit
/// before it; [`comments::join`] undoes that when it is not safe.
///
/// A block in `emptied` ([`emptied_openers`]) that follows another unit has
/// its opener as a unit of its own, named [`BLOCK_OPEN`] + its label, in
/// every version: where it holds definitions, rather than folded into the
/// first one; where it holds none, rather than folded into the unit before
/// it (its closer goes forward, as after a block's last definition). A
/// definition the other side adds then lands inside the block (bead
/// yonk-omos).
fn units_with_ends(
    entities: Vec<Entity>,
    src: &str,
    nested: bool,
    comments: Option<&[&str]>,
    emptied: &HashSet<String>,
    split_ends: &HashSet<String>,
) -> Vec<Entity> {
    let bytes = src.as_bytes();
    let mut out: Vec<Entity> = Vec::with_capacity(entities.len() / 2 + 1);
    let mut gap: Option<usize> = None;
    let mut ends: HashMap<String, usize> = HashMap::new();
    let mut entities = entities.into_iter().peekable();
    // The closer of a member-less class, split off its header: handled as
    // the interstitial after the class's last member would be.
    let mut closer: Option<Entity> = None;
    // Index in `out` of the last named unit that is not a member: the
    // container of the members after it.
    let mut container: Option<usize> = None;
    loop {
        let split_closer = closer.is_some();
        let Some(mut e) = closer.take().or_else(|| entities.next()) else {
            break;
        };
        if e.kind != EntityKind::Interstitial {
            let start = gap.take().unwrap_or(e.span.start);
            let mut end = e.span.end;
            // A class with no members spans its closer too. Split it off
            // as it is when the class has members, so a member the other
            // side adds lands inside the class.
            if nested && e.kind == EntityKind::Class {
                if let Some(at) = empty_class_closer(&bytes[e.span.clone()]) {
                    end = e.span.start + at;
                    let next = entities.next_if(|n| n.kind == EntityKind::Interstitial);
                    closer = Some(Entity {
                        kind: EntityKind::Interstitial,
                        name: String::new(),
                        span: end..next.map_or(e.span.end, |n| n.span.end),
                    });
                }
            }
            if e.kind != EntityKind::Method {
                container = Some(out.len());
            }
            out.push(Entity {
                span: start..end,
                ..e
            });
            continue;
        }
        // A comment that ends the previous unit's last line (`end: int  #
        // index`, where the parser ends the member before the comment)
        // stays on that line, with that unit: split off as the start of a
        // unit of its own (the class's closer, a section comment), the merge
        // put it on a line of its own (bead yonk-2py3).
        if gap.is_none() {
            if let Some(prev) = out.last_mut() {
                if let Some(n) = trailing_comment(bytes, prev.span.end, e.span.clone()) {
                    prev.span.end = e.span.start + n;
                    e.span.start += n;
                    if e.span.is_empty() {
                        continue;
                    }
                }
            }
        }
        let text = &bytes[e.span.clone()];
        if !emptied.is_empty() && !out.is_empty() {
            let (prev, next) = (out.last().and_then(block_of), entities.peek());
            if let Some((label, end)) = block_opener(&src[e.span.clone()], prev, next, emptied) {
                let end = e.span.start + end;
                let name = format!("{BLOCK_OPEN}{label}");
                let seen = ends.entry(name.clone()).or_insert(0);
                *seen += 1;
                let name = match *seen {
                    1 => name,
                    n => format!("{name}#{n}"),
                };
                out.push(Entity {
                    kind: EntityKind::Interstitial,
                    name,
                    span: gap.take().unwrap_or(e.span.start)..end,
                });
                if end < e.span.end {
                    gap = Some(end);
                }
                continue;
            }
        }
        let closers_only = text
            .iter()
            .all(|b| b.is_ascii_whitespace() || b"{}()[];,".contains(b));
        // The closers after the last of a run of ordered members (a Rust
        // enum's variants, a match's arms, in a method too): their own
        // unit, like the code after a class's last member, so a unit added
        // after the container on both sides doesn't carry them twice.
        let member_end = nested
            && closers_only
            && !text.iter().all(u8::is_ascii_whitespace)
            && out
                .last()
                .is_some_and(|prev| prev.kind == EntityKind::Method);
        let ordered_end = member_end
            && out.last().is_some_and(|prev| {
                let Some((owner, _)) = split_member(family(&prev.name)) else {
                    return false;
                };
                let holder = container.and_then(|at| out.get(at));
                holder.is_some_and(|h| h.kind != EntityKind::Class || family(&h.name) != owner)
                    && !entities.peek().is_some_and(|n| {
                        n.kind == EntityKind::Method
                            && split_member(family(&n.name)).map(|(o, _)| o) == Some(owner)
                    })
            });
        let split_end = member_end
            && !split_ends.is_empty()
            && out.last().is_some_and(|prev| {
                let Some((root, _)) = family(&prev.name).split_once('.') else {
                    return false;
                };
                split_ends.contains(root)
                    && entities
                        .peek()
                        .is_some_and(|next| !next.name.starts_with(&format!("{root}.")))
            });
        // The closer after a nested type's header with no members after
        // it (an empty nested Java class, whose header stops before its
        // closer): handled like the closer after its last member.
        let open_header = nested
            && closers_only
            && out.last().is_some_and(|prev| {
                prev.kind == EntityKind::Method
                    && bytes[prev.span.clone()]
                        .iter()
                        .rposition(|b| !b.is_ascii_whitespace())
                        .is_some_and(|i| bytes[prev.span.start + i] == b'{')
            });
        // The closer split off the header of a class only one side added.
        let added_end = split_closer
            && closers_only
            && out
                .last()
                .is_some_and(|prev| split_ends.contains(family(&prev.name)));
        match out.last_mut() {
            Some(prev)
                if (!(closers_only || block_closer(text, prev))
                    || ordered_end
                    || added_end
                    || split_end
                    || open_header)
                    && gap.is_none()
                    && !opens_block(prev, entities.peek()) =>
            {
                // End of the last line holding non-whitespace.
                let last = text.iter().rposition(|b| !b.is_ascii_whitespace());
                let end = match last {
                    Some(i) => text[i..]
                        .iter()
                        .position(|&b| b == b'\n')
                        .map_or(e.span.end, |n| e.span.start + i + n + 1),
                    None => e.span.start,
                };
                // Code after a class's last member (its closer and a
                // top-level statement): its own unit, so members added at
                // the end of the class on both sides go before it and it is
                // never carried by two of them.
                let class = match prev.kind {
                    _ if !nested => None,
                    // The closer of an empty nested type.
                    EntityKind::Method if open_header => Some(family(&prev.name)),
                    EntityKind::Method => split_member(family(&prev.name)).map(|(c, _)| c),
                    // The closer split off a member-less class.
                    EntityKind::Class if split_closer => Some(family(&prev.name)),
                    _ => None,
                }
                .filter(|&c| {
                    !entities.peek().is_some_and(|n| {
                        n.kind == EntityKind::Method
                            && split_member(family(&n.name)).map(|(nc, _)| nc) == Some(c)
                    })
                });
                let section = comments.and_then(|openers| {
                    let next = entities.peek();
                    let member = |x: Option<&Entity>| {
                        nested && x.is_some_and(|x| x.kind == EntityKind::Method)
                    };
                    let between = next.is_some_and(|n| n.kind != EntityKind::Interstitial)
                        && !member(Some(prev))
                        && !member(next)
                        && class.is_none();
                    comments::paragraphs(
                        src.get(e.span.start..end).filter(|_| between)?,
                        e.span.start == 0 || bytes[e.span.start - 1] == b'\n',
                        src.get(end..e.span.end)?,
                        openers,
                    )
                });
                if let Some(paras) = section {
                    let mut from = e.span.start;
                    for to in paras.into_iter().map(|n| e.span.start + n) {
                        out.push(Entity {
                            kind: EntityKind::Interstitial,
                            name: comments::key(src.get(from..to).unwrap_or_default()),
                            span: from..to,
                        });
                        from = to;
                    }
                } else if let Some(class) = class {
                    let name = format!("{CLASS_END}{class}");
                    let seen = ends.entry(name.clone()).or_insert(0);
                    *seen += 1;
                    // A repeated class name gets a `#n` key, so the
                    // duplicate-name guards apply to it.
                    let name = match *seen {
                        1 => name,
                        n => format!("{name}#{n}"),
                    };
                    let outer = src.get(e.span.start..end).and_then(|gap| {
                        split_end::outer_closer(class, split_ends, entities.peek(), gap)
                    });
                    let cut = outer.map_or(end, |(_, offset)| e.span.start + offset);
                    let outer_name = outer.map(|(root, _)| format!("{CLASS_END}{root}"));
                    out.push(Entity {
                        kind: EntityKind::Interstitial,
                        name,
                        span: e.span.start..cut,
                    });
                    if let Some(name) = outer_name {
                        out.push(Entity {
                            kind: EntityKind::Interstitial,
                            name,
                            span: cut..end,
                        });
                    }
                } else {
                    prev.span.end = end;
                }
                if end < e.span.end {
                    gap = Some(end);
                }
            }
            // The file header (comments, a package clause, top-level code
            // before the first named entity): its own unit, up to its last
            // non-blank line, so entities added before the first one on
            // both sides don't each carry it.
            None if gap.is_none()
                && entities
                    .peek()
                    .is_some_and(|n| n.kind != EntityKind::Interstitial) =>
            {
                match text.iter().rposition(|b| !b.is_ascii_whitespace()) {
                    Some(i) => {
                        let end = text[i..]
                            .iter()
                            .position(|&b| b == b'\n')
                            .map_or(e.span.end, |n| e.span.start + i + n + 1);
                        out.push(Entity {
                            kind: EntityKind::Interstitial,
                            name: HEADER.to_owned(),
                            span: e.span.start..end,
                        });
                        if end < e.span.end {
                            gap = Some(end);
                        }
                    }
                    None => gap = Some(e.span.start),
                }
            }
            Some(prev) if gap.is_none() => {
                // Closers only. The rest of the previous unit's last line
                // (the `;` of `function f() {...};`) stays with it, so the
                // `}` and `;` are never pulled apart onto two lines; the
                // lines after it go forward.
                let start = e.span.start;
                let line = text
                    .iter()
                    .position(|&b| b == b'\n')
                    .map_or(text.len(), |n| n + 1);
                let mid_line = start > 0 && bytes[start - 1] != b'\n';
                let end = if mid_line && !text[..line].iter().all(u8::is_ascii_whitespace) {
                    prev.span.end = start + line;
                    start + line
                } else {
                    start
                };
                if end < e.span.end {
                    gap = Some(end);
                }
            }
            _ => {
                gap.get_or_insert(e.span.start);
            }
        }
    }
    if let Some(start) = gap {
        // No named entity at all, as when a side deleted every function of
        // an `if X` block: the code is the header, as it is when the block
        // holds a function, and the block's closer (or the trailing blank
        // lines) the trailer, so a function the other side adds lands
        // inside the block.
        if out.is_empty() {
            let text = bytes.get(start..).unwrap_or_default();
            // A braced block that keeps code besides its definitions
            // (`if (FLAG) {\n  const flag = 0;\n}`) splits before its
            // closer too, as the header ends before the first definition
            // where it holds some (bead yonk-pe7u).
            let braced = || {
                let (_, at) = block_opener(src.get(start..)?, None, None, emptied)?;
                text.get(at..)?.contains(&b'}').then_some(at)
            };
            let split = empty_class_closer(text).or_else(braced).or_else(|| {
                let i = text.iter().rposition(|b| !b.is_ascii_whitespace())?;
                let n = text[i..].iter().position(|&b| b == b'\n')?;
                Some(i + n + 1).filter(|&at| at < text.len())
            });
            if let Some(at) = split {
                out.push(Entity {
                    kind: EntityKind::Interstitial,
                    name: HEADER.to_owned(),
                    span: start..start + at,
                });
                out.push(Entity {
                    kind: EntityKind::Interstitial,
                    name: TRAILER.to_owned(),
                    span: start + at..src.len(),
                });
                return out;
            }
        }
        // A class's closers at the end of the file (`}`, or `})` after a
        // test suite's last case, bead yonk-slg.63): the class's own
        // [`CLASS_END`] unit, as before code after it, and the blank lines
        // after them the trailer. Two sides deleting the class, one of
        // them the blank line after it too, then merge as for a class in
        // mid-file instead of conflicting over the trailer.
        let text = bytes.get(start..).unwrap_or_default();
        let class = match out.last() {
            Some(prev) if nested && prev.kind == EntityKind::Method => {
                split_member(family(&prev.name)).map(|(c, _)| c.to_owned())
            }
            _ => None,
        };
        let closers = text
            .iter()
            .rposition(|b| !b.is_ascii_whitespace())
            .filter(|_| {
                text.iter()
                    .all(|b| b.is_ascii_whitespace() || b"{}()[];,".contains(b))
            });
        let split = closers.and_then(|i| {
            let at = text
                .get(i..)?
                .iter()
                .position(|&b| b == b'\n')
                .map_or(text.len(), |n| i + n + 1);
            let selected = class.as_deref().is_some_and(|c| {
                split_ends.contains(c.split_once('.').map_or(c, |(root, _)| root))
            });
            (at < text.len() || selected).then_some(at)
        });
        if let (Some(class), Some(at)) = (class, split) {
            let name = format!("{CLASS_END}{class}");
            let seen = ends.entry(name.clone()).or_insert(0);
            *seen += 1;
            let name = match *seen {
                1 => name,
                n => format!("{name}#{n}"),
            };
            out.push(Entity {
                kind: EntityKind::Interstitial,
                name,
                span: start..start + at,
            });
            if at < text.len() {
                out.push(Entity {
                    kind: EntityKind::Interstitial,
                    name: TRAILER.to_owned(),
                    span: start + at..src.len(),
                });
            }
            return out;
        }
        out.push(Entity {
            kind: EntityKind::Interstitial,
            name: TRAILER.to_owned(),
            span: start..src.len(),
        });
    }
    out
}

/// The names of the suites that are split into cases ([`EntityKind::Class`])
/// in one of `versions` and one statement in another.
fn suites_in_two_forms(versions: [&[Entity]; 3]) -> HashSet<String> {
    let all = || versions.iter().flat_map(|v| v.iter());
    let statements: HashSet<&str> = all()
        .filter(|e| e.kind == EntityKind::Statement)
        .map(|e| e.name.as_str())
        .collect();
    all()
        .filter(|e| e.kind == EntityKind::Class && statements.contains(e.name.as_str()))
        .map(|e| e.name.clone())
        .collect()
}

/// Turn each split suite named in `names` back into one statement: its
/// header, its members and its closer (the first line of closers, as far
/// indented as the header, in what follows the last member; all of that when
/// there is no such line).
fn collapse_suites(v: &mut Vec<Entity>, src: &str, names: &HashSet<String>) {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let mut i = 0;
    while i < v.len() {
        let suite = &v[i];
        if suite.kind != EntityKind::Class || !names.contains(&suite.name) {
            i += 1;
            continue;
        }
        let prefix = format!("{}.", suite.name);
        let start = suite.span.start;
        let mut end = suite.span.end;
        let mut next = i + 1;
        let member = v[i + 1..].iter().rposition(|e| e.name.starts_with(&prefix));
        if let Some(last) = member.map(|at| i + 1 + at) {
            (end, next) = (v[last].span.end, last + 1);
            let header = src
                .get(..start)
                .map_or(0, |s| s.rfind('\n').map_or(0, |n| n + 1));
            let depth = src.get(header..).map_or(0, indent);
            if let Some(after) = v.get_mut(next) {
                if after.kind == EntityKind::Interstitial {
                    let text = src.get(after.span.clone()).unwrap_or("");
                    let mut at = 0;
                    let closer = text.split_inclusive('\n').find_map(|line| {
                        let from = at;
                        at += line.len();
                        let code = line.trim();
                        (!code.is_empty()
                            && indent(line) == depth
                            && code.bytes().all(|b| b"})];,".contains(&b)))
                        .then(|| from + line.trim_end().len())
                    });
                    end = after.span.start + closer.unwrap_or(text.len());
                    after.span.start = end;
                    if src.get(after.span.clone()).map_or(true, str::is_empty) {
                        next += 1;
                    }
                }
            }
        }
        v[i].kind = EntityKind::Statement;
        v[i].span = start..end;
        v.drain(i + 1..next);
        i += 1;
    }
}

/// [`Language::rival_adds`] again, without the suites both sides added
/// byte for byte the same (bead yonk-vy5v6, grafana #139233): each case of
/// such a suite shares its title's words with its own copy, so the suite
/// counted as its own rival and the whole file fell back.
///
/// Only an answer of "no rivals" is returned, as two empty lists. `None`,
/// so the line merge still decides, when no suite is shared, when the sides
/// order the shared ones differently, when any of them differs at all
/// (then even the identical ones stay in doubt), or when what is left still
/// has rivals.
fn rivals_beside_shared_suites(
    lang: Language,
    [base, ours, theirs]: [&[Entity]; 3],
    ours_src: &str,
    theirs_src: &str,
) -> Option<[Vec<String>; 2]> {
    fn suites(v: &[Entity]) -> impl Iterator<Item = &str> {
        v.iter()
            .filter(|e| e.kind == EntityKind::Class)
            .map(|e| e.name.as_str())
    }
    let old: HashSet<&str> = base.iter().map(|e| e.name.as_str()).collect();
    let in_ours: HashSet<&str> = suites(ours).filter(|n| !old.contains(n)).collect();
    let shared: HashSet<String> = suites(theirs)
        .filter(|n| in_ours.contains(n))
        .map(str::to_owned)
        .collect();
    if shared.is_empty() {
        return None;
    }
    // Each side without its shared suites, and those suites' whole text
    // (a split suite's own span is only its header). The collapsed span runs
    // up to the next unit, so blank lines at its end say where the suite
    // stands, not what it holds; code there still counts as a difference.
    let split = |side: &[Entity], src: &str| {
        let mut rest = side.to_vec();
        collapse_suites(&mut rest, src, &shared);
        let mut texts = Vec::with_capacity(shared.len());
        rest.retain(|e| {
            let cut = shared.contains(&e.name);
            if cut {
                texts.push(src.get(e.span.clone()).map(|s| s.trim_end().to_owned()));
            }
            !cut
        });
        (rest, texts)
    };
    let (o, o_texts) = split(ours, ours_src);
    let (t, t_texts) = split(theirs, theirs_src);
    if o_texts != t_texts || o_texts.iter().any(Option::is_none) {
        return None;
    }
    lang.rival_adds(&[base, &o, &t])
        .filter(|rivals| rivals.iter().all(Vec::is_empty))
}

/// A block left with no definitions in one version (`if FLAG:` after a
/// side deleted its functions) that holds some in another. Python keys
/// such a block as a statement (`if FLAG`, so `if __name__ ==
/// "__main__":` is an entity of its own), which then matches no unit of
/// the versions where the block holds functions: the merge conflicted.
/// Here it turns back into plain code in every version, as it is when it
/// holds functions (its header lines are interstitials then) and as an
/// emptied TS block is: `units` makes it the header and a function the
/// other side adds lands inside it. Validation still guards the result.
fn unkey_emptied_blocks(versions: [&mut Vec<Entity>; 3]) {
    let keys = emptied_blocks(&[&versions[0][..], &versions[1][..], &versions[2][..]]);
    if !keys.is_empty() {
        for v in versions {
            unkey(v, &keys);
        }
    }
}

/// A top-level statement (no block in its name): the key of a block with
/// no definitions (Python's `if FLAG`).
fn block_statement(e: &Entity) -> bool {
    e.kind == EntityKind::Statement && !e.name.contains(BLOCK_SEP)
}

/// The names of the blocks that are a statement in one of `versions` and
/// hold definitions in another (see `unkey_emptied_blocks`).
pub(crate) fn emptied_blocks(versions: &[&[Entity]]) -> HashSet<String> {
    let all = || versions.iter().flat_map(|v| v.iter());
    if !all().any(block_statement) {
        return HashSet::new();
    }
    let blocks: HashSet<&str> = all().filter_map(block_of).collect();
    all()
        .filter(|e| block_statement(e) && blocks.contains(e.name.as_str()))
        .map(|e| e.name.clone())
        .collect()
}

/// Turn the statements named in `keys` back into plain code.
pub(crate) fn unkey(v: &mut [Entity], keys: &HashSet<String>) {
    for e in v.iter_mut() {
        if block_statement(e) && keys.contains(&e.name) {
            e.kind = EntityKind::Interstitial;
            e.name.clear();
        }
    }
}

/// The top-level block (`if X`) a definition nested in one belongs to
/// (`if X/f`, `if X/C.m`), or `None` at top level.
pub(crate) fn block_of(e: &Entity) -> Option<&str> {
    let name = family(&e.name);
    // Functions, classes and (TS: `declare global/Window`) types nest in
    // blocks; a quoted type name is an ambient module (`declare module
    // "a/b"`), always top-level.
    let nests = match e.kind {
        EntityKind::Function | EntityKind::Class | EntityKind::Method => true,
        EntityKind::Type => !name.starts_with(['"', '\'', '`']),
        _ => false,
    };
    nests
        .then(|| name.rsplit_once(BLOCK_SEP).map(|(block, _)| block))
        .flatten()
}

/// Whether interstitial `text` after unit `prev` only closes `prev`'s
/// block: `prev` is nested in a block and every non-blank line of `text`
/// starts with a closing bracket and opens nothing, as the closer of a
/// TS/JS module wrapper does (`}).call(this);`, `}(jQuery);`). A line that
/// starts with a closing bracket never starts a statement, so it goes
/// forward as a bare `}` does, and a definition both sides add at the end
/// of the block lands inside it.
fn block_closer(text: &[u8], prev: &Entity) -> bool {
    block_of(prev).is_some()
        && text.iter().any(|b| !b.is_ascii_whitespace())
        && text.split(|&b| b == b'\n').all(|line| {
            let line = line.trim_ascii_start();
            line.is_empty() || (b"})]".contains(&line[0]) && !line.contains(&b'{'))
        })
}

/// Whether the code between `prev` and `next` opens `next`'s block (`if
/// X:`, `} else {`): it then goes with `next`, so wrapping a function in a
/// block, or deleting the block, changes one unit and not two.
fn opens_block(prev: &Entity, next: Option<&Entity>) -> bool {
    next.and_then(block_of)
        .is_some_and(|b| block_of(prev) != Some(b))
}

/// The top-level blocks (`if FLAG`, by label) whose opener goes with
/// different units across `versions` when folded the usual way (into the
/// block's first definition): the block holds definitions in some version
/// and none in another that still has it, or its first definition differs
/// between versions (a side added one before it, or deleted it). Exactly
/// one line opens such a block in each version that has it (`if FLAG:`,
/// `if (FLAG) {`; see [`opener_line`]). Their openers become units of
/// their own (see [`units_with_ends`]), so every version folds them the same way
/// (bead yonk-omos). Nested blocks (`try/except E`) are left out.
fn emptied_openers(versions: [&[Entity]; 3], texts: [&str; 3]) -> HashSet<String> {
    let mut out = HashSet::new();
    let labels: HashSet<&str> = versions
        .iter()
        .flat_map(|v| v.iter().filter_map(block_of))
        .filter(|b| !b.contains(BLOCK_SEP))
        .collect();
    'label: for label in labels {
        let mut firsts = Vec::new();
        let mut emptied = false;
        for v in 0..3 {
            let first = versions[v].iter().find(|e| block_of(e) == Some(label));
            let openers = texts[v].lines().filter(|l| opener_line(l, label)).count();
            match first {
                Some(e) if openers == 1 => firsts.push(e.name.as_str()),
                Some(_) => continue 'label,
                None => emptied |= openers == 1,
            }
        }
        if emptied || firsts.windows(2).any(|w| w[0] != w[1]) {
            out.insert(label.to_owned());
        }
    }
    out
}

/// Whether `line` opens the block labelled `label`: its words are the
/// label's, then at most a `:` or `{` (`if FLAG:`, `if (FLAG) {`).
fn opener_line(line: &str, label: &str) -> bool {
    let mut words = line.split_whitespace();
    for want in label.split(' ') {
        match words.next() {
            Some(w) if w == want => {}
            Some(w) if words.clone().next().is_none() => {
                // The last word may carry the `:` or `{`.
                return w.strip_suffix([':', '{']).is_some_and(|w| w == want)
                    && label.ends_with(want);
            }
            _ => return false,
        }
    }
    match (words.next(), words.next()) {
        (None, _) => true,
        (Some(w), None) => w == ":" || w == "{",
        _ => false,
    }
}

/// Where the opener unit of an `emptied` block ends in interstitial `text`
/// (offset from its start), and the block's label: when `next` (the unit
/// after `text`) is the block's first definition (`prev`, the block of the
/// unit before, is another), at `text`'s last
/// non-blank line; when the block holds no definition here (`next` is not
/// in it), `text` must end with the block (only deeper-indented lines after
/// its opener, then for a braced block its closer lines), and the opener
/// unit ends before the closer, which goes forward.
fn block_opener<'e>(
    text: &str,
    prev: Option<&str>,
    next: Option<&'e Entity>,
    emptied: &'e HashSet<String>,
) -> Option<(&'e str, usize)> {
    let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
    if let Some(label) = next.and_then(block_of).filter(|b| emptied.contains(*b)) {
        let label = emptied.get(label)?;
        if prev == Some(label.as_str()) || !text.lines().any(|l| opener_line(l, label)) {
            return None;
        }
        let last = text.rfind(|c: char| !c.is_whitespace())?;
        return Some((label, line_end(last)));
    }
    // Lines with their start offsets.
    let mut lines = Vec::new();
    let mut at = 0;
    for l in text.split_inclusive('\n') {
        lines.push((at, l));
        at += l.len();
    }
    let indent = |l: &str| l.len() - l.trim_start().len();
    let blank = |l: &str| l.trim().is_empty();
    let (i, label) = lines.iter().enumerate().find_map(|(i, (_, l))| {
        emptied
            .iter()
            .find(|b| opener_line(l, b))
            .map(|b| (i, b.as_str()))
    })?;
    let depth = indent(lines[i].1);
    let rest = &lines[i + 1..];
    // The closer lines at the end (`}`, braced blocks only).
    let closer =
        |l: &str| !blank(l) && indent(l) == depth && l.trim().chars().all(|c| "})];,".contains(c));
    let body_end = rest
        .iter()
        .rposition(|(_, l)| !blank(l))
        .map_or(0, |n| n + 1);
    let braced = lines[i].1.trim_end().ends_with('{');
    let close_from = if braced {
        let n = rest[..body_end]
            .iter()
            .rposition(|(_, l)| !closer(l))
            .map_or(0, |n| n + 1);
        if n == body_end || !rest[n..body_end].iter().all(|(_, l)| closer(l) || blank(l)) {
            return None;
        }
        n
    } else {
        body_end
    };
    if !rest[..close_from]
        .iter()
        .all(|(_, l)| blank(l) || indent(l) > depth)
    {
        return None;
    }
    // The opener unit runs to the last non-blank line before the closer.
    let last = rest[..close_from]
        .iter()
        .rposition(|(_, l)| !blank(l))
        .map_or(i, |n| i + 1 + n);
    let (start, l) = lines[last];
    Some((label, start + l.len()))
}

/// Where the closer of a class header that spans a whole member-less class
/// (`class C {\n}\n`) starts: the offset of the trailing lines made only of
/// closers (at least one `}`), when the line before them ends with `{`.
fn empty_class_closer(text: &[u8]) -> Option<usize> {
    let closer = |line: &[u8]| {
        line.iter()
            .all(|b| b.is_ascii_whitespace() || b"})];,".contains(b))
    };
    let mut at = text.len();
    let mut braces = false;
    loop {
        // Start of the line ending at `at` (its newline excluded).
        let body_end = if text[..at].ends_with(b"\n") {
            at - 1
        } else {
            at
        };
        let start = text[..body_end]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        let line = &text[start..at];
        if !closer(line) {
            let opens = line.trim_ascii_end().ends_with(b"{");
            return (opens && braces && at < text.len()).then_some(at);
        }
        braces |= line.contains(&b'}');
        if start == 0 {
            return None;
        }
        at = start;
    }
}

/// Whether either side added, deleted, moved or renamed a unit.
fn structural(changes: &[EntityChange]) -> bool {
    changes.iter().any(|c| {
        [&c.ours.change, &c.theirs.change]
            .iter()
            .any(|ch| !matches!(ch, Change::Unchanged | Change::Modified))
    })
}

/// Whose layout the output follows, and how leading blank lines are merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Neither side reordered units: ours' layout, units merged whole.
    Unmoved,
    /// Ours' layout. `other_moved`: theirs reordered units too.
    Ours { other_moved: bool },
    /// Theirs' layout: only theirs reordered units.
    Theirs,
}

/// Whether a side put two units that it shares with base in a different
/// order than base has them. `side` gives the unit's index on that side.
fn reordered(changes: &[EntityChange], side: fn(&EntityChange) -> Option<usize>) -> bool {
    let mut pairs: Vec<(usize, usize)> = changes
        .iter()
        .filter(|c| c.kind != EntityKind::Interstitial)
        .filter_map(|c| Some((side(c)?, c.base?)))
        .collect();
    pairs.sort_unstable();
    pairs.windows(2).any(|w| w[0].1 > w[1].1)
}

/// Whether a side has a container's closer ([`CLASS_END`]) on the other side
/// of a definition than base has it: the definition moved out of the container
/// or into it, with no other definition passed, so [`reordered`] can't tell.
fn closer_moved(changes: &[EntityChange], side: fn(&EntityChange) -> Option<usize>) -> bool {
    let mut pairs: Vec<(usize, usize, bool)> = changes
        .iter()
        .filter_map(|c| {
            let closer = c.name.starts_with(CLASS_END);
            (closer || c.kind != EntityKind::Interstitial).then_some((side(c)?, c.base?, closer))
        })
        .collect();
    pairs.sort_unstable();
    // The last base position seen so far, of any unit and of a closer.
    let (mut any, mut closers) = (0, 0);
    pairs.into_iter().any(|(_, base, closer)| {
        let moved = base < if closer { any } else { closers };
        any = any.max(base);
        if closer {
            closers = closers.max(base);
        }
        moved
    })
}

/// Whether a side deleted a definition's header and kept its statements (it
/// removed the `it('..', function () {` line): at least a third of the lines
/// of a unit it lacks (it may have edited the rest) are code outside every
/// definition there, or in the unit of the container that held it, more often
/// than in base. `versions` and `loose` hold the units, text and
/// [`loose_lines`] of base and that side.
fn unwrapped(
    changes: &[EntityChange],
    versions: [(&[Entity], &str); 2],
    side: fn(&EntityChange) -> Option<usize>,
    loose: [&HashMap<validate::LooseLine, i64>; 2],
) -> bool {
    fn code(text: &str) -> impl Iterator<Item = &str> {
        text.lines()
            .map(str::trim)
            .filter(|l| l.contains(|ch: char| ch.is_alphanumeric()))
    }
    let unit_at = |version: usize, i: usize| {
        let (units, src) = versions[version];
        let e: &Entity = units.get(i)?;
        Some((e, src.get(e.span.clone())?))
    };
    changes.iter().any(|c| {
        if c.kind == EntityKind::Interstitial || side(c).is_some() {
            return false;
        }
        let Some((unit, text)) = c.base.and_then(|i| unit_at(0, i)) else {
            return false;
        };
        // A container left without members holds the statements itself.
        let scope = unit_scope(&unit.name, unit.kind, true);
        let held = versions[0]
            .0
            .iter()
            .position(|e| !scope.is_empty() && family(&e.name) == scope)
            .and_then(|at| {
                let c = changes.iter().find(|c| c.base == Some(at))?;
                Some([unit_at(0, at)?.1, unit_at(1, side(c)?)?.1])
            });
        let count = |version: usize, line: &str| {
            let key = (String::new(), line);
            let outside = loose[version].get(&key).copied().unwrap_or(0);
            let inside = held.map_or(0, |h| code(h[version]).filter(|l| *l == line).count());
            outside + inside as i64
        };
        let freed = code(text).filter(|l| count(1, l) > count(0, l)).count();
        freed > 0 && freed * 3 >= code(text).count()
    })
}

/// Whether entities of `kind` may hold members (`Method` units named
/// `Owner.member` right after them): classes, and in Rust also an enum or
/// struct (its variants or fields) and a function (its dispatch match's
/// arms). Only classes hold members in the other nesting packs.
fn is_container(kind: EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Class | EntityKind::Type | EntityKind::Function
    )
}

/// Whether a side moved two members of a container other than a class (an
/// enum's variants, a struct's fields, a match's arms) past each other.
/// Members of a class may move: their order means nothing. With `deep`
/// false, so may members of a class's member (Java's nested classes).
fn ordered_members_moved(changes: &[EntityChange], base: &[Entity], deep: bool) -> bool {
    let mut ordered: HashSet<usize> = HashSet::new();
    let mut container: Option<(EntityKind, &str)> = None;
    for (i, e) in base.iter().enumerate() {
        match e.kind {
            EntityKind::Interstitial => {}
            EntityKind::Method => {
                // A member of a member (an arm of a method's match) is
                // ordered whatever holds the method.
                let owner = split_member(family(&e.name)).map(|(o, _)| o);
                let in_member =
                    |name: &str| owner.and_then(|o| split_member(o)).map(|(p, _)| p) == Some(name);
                if container.is_some_and(|(k, name)| {
                    k != EntityKind::Class || (owner != Some(name) && (deep || !in_member(name)))
                }) {
                    ordered.insert(i);
                }
            }
            kind => container = Some((kind, family(&e.name))),
        }
    }
    if ordered.is_empty() {
        return false;
    }
    let moved = |side: fn(&EntityChange) -> Option<usize>| {
        let mut pairs: Vec<(usize, usize)> = changes
            .iter()
            .filter_map(|c| Some((side(c)?, c.base.filter(|b| ordered.contains(b))?)))
            .collect();
        pairs.sort_unstable();
        pairs.windows(2).any(|w| w[0].1 > w[1].1)
    };
    moved(|c| c.ours.index) || moved(|c| c.theirs.index)
}

/// Whether a member holds members of its own (`C.f.E::A` right after
/// `C.f`): a Rust method split into its dispatch match's arms.
fn has_deep_members(units: &[Entity]) -> bool {
    let mut last_member: Option<&str> = None;
    for e in units {
        match e.kind {
            EntityKind::Interstitial => {}
            EntityKind::Method => {
                let name = family(&e.name);
                let owner = split_member(name).map(|(o, _)| o);
                if owner.is_some() && owner == last_member {
                    return true;
                }
                last_member = Some(name);
            }
            _ => last_member = None,
        }
    }
    false
}

/// Whether any unit carries a `#n` duplicate key.
fn has_duplicates(units: &[Entity]) -> bool {
    units.iter().any(|e| family(&e.name).len() != e.name.len())
}

/// Split a unit into its leading blank lines and the rest. Blank lines go to
/// the unit after them, so a moved unit's leading blank lines change with its
/// neighbours even though its code doesn't.
fn split_blank_prefix(unit: &str) -> (&str, &str) {
    let mut at = 0;
    for line in unit.split_inclusive('\n') {
        if !line.ends_with('\n') || !line.trim().is_empty() {
            break;
        }
        at += line.len();
    }
    unit.split_at(at)
}

/// One side changed only the blank lines in front of a unit (a unit was
/// added or removed right before it), the other changed its code: the
/// changed blank lines and the changed code, which a line merge of the whole
/// unit may see as one clash when the code change is on its first line
/// (bead yonk-9ke3). `None` unless the blank lines merge too: kept by one
/// side or changed alike by both.
fn blank_lines_only<'a>(b: &str, o: &'a str, t: &'a str) -> Option<(&'a str, &'a str)> {
    let (bp, bb) = split_blank_prefix(b);
    let (op, ob) = split_blank_prefix(o);
    let (tp, tb) = split_blank_prefix(t);
    let code = if ob == bb {
        tb
    } else if tb == bb {
        ob
    } else {
        return None;
    };
    let prefix = if op == bp {
        tp
    } else if tp == bp || tp == op {
        op
    } else {
        return None;
    };
    Some((prefix, code))
}

/// The scope whose members a unit's leading blank lines separate it from:
/// its container for a member, `""` at the top level.
fn unit_scope(name: &str, kind: EntityKind, nested: bool) -> &str {
    if !nested || kind != EntityKind::Method {
        return "";
    }
    split_member(family(name)).map_or("", |(cls, _)| cls)
}

/// Whether a unit comes first in its scope when `prev` (name and kind) is
/// the unit before it: nothing, the file header or its own container.
fn opens_scope(
    prev: Option<(&str, EntityKind)>,
    name: &str,
    kind: EntityKind,
    nested: bool,
) -> bool {
    match prev {
        None => true,
        Some((p, _)) if p == HEADER => true,
        Some((p, pk)) => {
            let s = unit_scope(name, kind, nested);
            pk != EntityKind::Interstitial && !s.is_empty() && family(p) == s
        }
    }
}

/// Whether a unit's leading blank lines separate it from a sibling: a named
/// unit, not the header, trailer, a class's tail or a comment unit.
fn separated(name: &str, kind: EntityKind) -> bool {
    kind != EntityKind::Interstitial
        && name != HEADER
        && name != TRAILER
        && !name.starts_with(CLASS_END)
        && !name.starts_with(BLOCK_OPEN)
        && !name.starts_with(comments::COMMENT)
}

/// One version's view of unit `i`: its leading blank lines and whether it
/// comes first in its scope there.
fn blank_view<'a>(
    src: &'a str,
    units: &[Entity],
    i: usize,
    nested: bool,
) -> Option<(&'a str, bool)> {
    let e = units.get(i)?;
    let text = src.get(e.span.clone())?;
    let prev = i
        .checked_sub(1)
        .and_then(|j| units.get(j))
        .map(|p| (p.name.as_str(), p.kind));
    Some((
        split_blank_prefix(text).0,
        opens_scope(prev, &e.name, e.kind, nested),
    ))
}

/// The leading blank lines a unit should have where the merge put it, when
/// the ones it was emitted with belong to another position: a unit that
/// came first in its scope on the side it was taken from (no blank line
/// before it) and now follows a sibling, or the reverse (both sides deleted
/// what came before it). `None` keeps what was emitted.
///
/// The separator comes from a version where the unit has the same position
/// (first or not) as in the result, else from the most common one of its
/// scope's units in that position in any version, else in the file. A
/// unit glued to a sibling with no separator to copy gets one blank line. Only blank lines between units change, so the code
/// the merge chose is untouched.
fn blank_prefix_for<'a>(
    c: &EntityChange,
    emitted: &str,
    first: bool,
    versions: [(&'a str, &[Entity], Option<usize>); 3],
    nested: bool,
) -> Option<&'a str> {
    let views: Vec<(&str, bool)> = versions
        .iter()
        .filter_map(|&(src, units, i)| blank_view(src, units, i?, nested))
        .collect();
    let mismatched = views.iter().any(|&(p, f)| p == emitted && f != first);
    let matched = views.iter().any(|&(p, f)| p == emitted && f == first);
    if !mismatched || matched {
        return None;
    }
    if let Some(&(p, _)) = views.iter().find(|&&(_, f)| f == first) {
        return Some(p);
    }
    let scope = unit_scope(&c.name, c.kind, nested);
    // The most common separator of units in that position: in the unit's
    // scope, else anywhere in the file.
    let common = |same_scope: bool| -> Option<&'a str> {
        let mut counts: Vec<(&'a str, usize)> = Vec::new();
        for (src, units, _) in versions {
            for (i, e) in units.iter().enumerate() {
                if !separated(&e.name, e.kind)
                    || (same_scope && unit_scope(&e.name, e.kind, nested) != scope)
                {
                    continue;
                }
                match blank_view(src, units, i, nested) {
                    Some((p, f)) if f == first => match counts.iter_mut().find(|(q, _)| *q == p) {
                        Some((_, n)) => *n += 1,
                        None => counts.push((p, 1)),
                    },
                    _ => {}
                }
            }
        }
        // A tie goes to the one seen first.
        let mut best: Option<(&'a str, usize)> = None;
        for (p, n) in counts {
            if best.map_or(true, |(_, m)| n > m) {
                best = Some((p, n));
            }
        }
        best.map(|(p, _)| p)
    };
    match common(true).or_else(|| common(false)) {
        Some(p) => Some(p).filter(|&p| p != emitted),
        // Glued to a sibling with no separator anywhere to copy: one blank
        // line, as most code has between definitions.
        None if !first && emitted.is_empty() => Some("\n"),
        None => None,
    }
}

/// Turn changes matched as (base, theirs, ours) back into (base, ours,
/// theirs): swap the sides and name each unit as the matcher would (ours'
/// name if ours has it, else theirs', else base's). The order is kept, so it
/// follows theirs' layout, with ours-only units after their nearest anchor.
///
/// A member that theirs moved to another container is laid out there, so it is
/// named as a member of that one: under ours' name, a member of the container
/// it left, it would look misplaced, and the merge would fall back where the
/// same merge with the sides swapped is clean.
fn swap_sides(
    changes: Vec<EntityChange>,
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    nested: bool,
) -> Vec<EntityChange> {
    let mut changes: Vec<EntityChange> = changes
        .into_iter()
        .map(|c| {
            let (o, t) = (c.theirs, c.ours);
            let named = o
                .index
                .and_then(|i| ours.get(i))
                .or_else(|| t.index.and_then(|i| theirs.get(i)))
                .or_else(|| c.base.and_then(|i| base.get(i)));
            let (kind, name) = match named {
                Some(e) => (e.kind, e.name.clone()),
                None => (c.kind, c.name),
            };
            EntityChange {
                kind,
                name,
                base: c.base,
                ours: o,
                theirs: t,
            }
        })
        .collect();
    for (i, name) in moved_to(&changes, theirs, nested) {
        changes[i].name = name;
    }
    changes
}

/// The members, by index into `changes`, that both sides have and theirs keeps
/// in another container than their name says, each with its name in that
/// container. A container is the one a member is in under either side's name,
/// so a member of a container that ours renamed has not moved.
fn moved_to(changes: &[EntityChange], theirs: &[Entity], nested: bool) -> Vec<(usize, String)> {
    let moved = |c: &EntityChange| {
        c.kind == EntityKind::Method
            && c.ours.index.is_some()
            && matches!(c.theirs.change, Change::Renamed { .. })
    };
    if !nested || !changes.iter().any(moved) {
        return Vec::new();
    }
    let theirs_of = |c: &EntityChange| c.theirs.index.and_then(|i| theirs.get(i));
    // Each container's name on theirs, and what the merge calls it.
    let mut names: HashMap<&str, String> = changes
        .iter()
        .filter(|c| is_container(c.kind) || c.kind == EntityKind::Method)
        .filter_map(|c| Some((family(&theirs_of(c)?.name), family(&c.name).to_owned())))
        .collect();
    // In theirs' order, so a container that moved itself comes before its members.
    let mut order: Vec<(usize, &Entity)> = changes
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind == EntityKind::Method && c.ours.index.is_some())
        .filter_map(|(i, c)| Some((i, theirs_of(c)?)))
        .collect();
    order.sort_unstable_by_key(|(i, _)| changes[*i].theirs.index);
    let mut out = Vec::new();
    for (i, e) in order {
        let Some(now) = names.get(unit_scope(&e.name, e.kind, nested)) else {
            continue;
        };
        let was = family(&changes[i].name);
        if let Some((_, member)) = was.rsplit_once('.').filter(|(scope, _)| scope != now) {
            let name = format!("{now}.{member}");
            names.insert(family(&e.name), name.clone());
            out.push((i, name));
        }
    }
    out
}

/// The merged text and its number of conflict blocks.
struct Merged {
    text: String,
    /// The line end [`push`] adds between units (see [`separator`]).
    eol: &'static str,
    conflicts: usize,
    /// Named (non-interstitial) units that got a conflict block.
    conflicted: usize,
    /// Their indices into the changes, for [`crate::provenance`].
    conflicted_at: Vec<usize>,
    /// A class member was emitted outside its class.
    misplaced: bool,
    /// Code that both sides moved, to different units, is in both of them, or
    /// a line that one side deleted is back (see [`stranded`]).
    twice: bool,
    /// A container only theirs renamed took theirs' name for its members
    /// (see `renamed_open` in [`merge_units`]).
    settled: bool,
    /// Import blocks merged as a set (see [`crate::imports`]).
    import_sets: usize,
    /// A unit carrying code that one side moved and the other deleted got a
    /// conflict block (see [`relocated`]).
    relocated: bool,
    /// One side deleted a definition that the other kept in another scope
    /// (moved into or out of a block) and changed: that conflict
    /// stands even where git's line merge is clean, which keeps the moved
    /// code the delete meant to remove. So does the conflict of a unit whose
    /// line merge holds one definition, or one key of an object literal
    /// or case of a `switch`, twice (see [`refuse_doubled`]).
    rescoped: bool,
    /// One side deleted a unit that the other side kept but swapped with
    /// one other unit: the line merge decides.
    passed: bool,
    /// Per emitted unit nested in a top-level block, its block-scoped
    /// names on ours and theirs (see [`blocks_kept`]).
    nested: Vec<[Option<String>; 2]>,
    /// When some version has members of members (a Rust method split into
    /// its match's arms), per emitted member its names on ours and theirs:
    /// the result must hold exactly these members, so one that landed in
    /// the wrong scope (a method inside a method's body) is caught.
    members: Vec<[Option<String>; 2]>,
    /// Per emitted top-level function, class or type, its names on ours and
    /// theirs (see [`validate::validate`]).
    top_level: Vec<[Option<String>; 2]>,
    /// Whether `members` was kept (some version has members of members).
    deep: bool,
}

impl Merged {
    /// Nothing merged yet, with room for `capacity` bytes of text.
    fn empty(capacity: usize, eol: &'static str) -> Self {
        Self {
            text: String::with_capacity(capacity),
            eol,
            conflicts: 0,
            conflicted: 0,
            conflicted_at: Vec::new(),
            misplaced: false,
            twice: false,
            settled: false,
            import_sets: 0,
            relocated: false,
            rescoped: false,
            passed: false,
            nested: Vec::new(),
            members: Vec::new(),
            top_level: Vec::new(),
            deep: false,
        }
    }
}

/// Merge an import unit changed (or added) on both sides as a set of
/// statements. `false` when it is not an import unit or the set merge is not
/// safe: the caller then does the line merge or conflict it would anyway.
fn import_set(
    out: &mut Merged,
    c: &EntityChange,
    lang: Language,
    b: &str,
    o: &str,
    t: &str,
    src: Sources,
) -> bool {
    if c.kind != EntityKind::Import {
        return false;
    }
    match crate::imports::merge_imports(lang, b, o, t, [src.base, src.ours, src.theirs]) {
        Some(text) => {
            push(out, &text);
            out.import_sets += 1;
            true
        }
        None => false,
    }
}

/// `name` without the `#n` suffix the parser adds to duplicate keys.
pub(crate) fn family(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

/// The class a unit belongs to (`C` for method `C.m`, `A.B` for `A.B.m`),
/// or "" at top level.
fn scope(c: &EntityChange, nested: bool) -> &str {
    if !nested || c.kind != EntityKind::Method {
        return "";
    }
    split_member(family(&c.name)).map_or("", |(cls, _)| cls)
}

/// Whether an entity with a duplicated name (`#n` key in any version) was
/// added, deleted, moved or renamed. Duplicate keys are numbered by position,
/// so after such a change the matcher may pair the wrong definitions.
fn duplicates_moved(
    changes: &[EntityChange],
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
) -> bool {
    let dup: HashSet<&str> = [base, ours, theirs]
        .iter()
        .flat_map(|v| v.iter())
        .filter(|e| family(&e.name).len() != e.name.len())
        .map(|e| family(&e.name))
        .collect();
    if dup.is_empty() {
        return false;
    }
    changes.iter().any(|c| {
        let names = [
            c.base.and_then(|i| base.get(i)),
            c.ours.index.and_then(|i| ours.get(i)),
            c.theirs.index.and_then(|i| theirs.get(i)),
        ];
        names
            .iter()
            .flatten()
            .any(|e| dup.contains(family(&e.name)))
            && structural(std::slice::from_ref(c))
    })
}

/// Whether a rename pairing rests on the statements folded into a unit
/// rather than on the definition itself. Units carry the loose statements
/// after their definition (a file's trailing `describe(...)` calls), and
/// those shift to another unit when the definition holding them is
/// deleted: a renamed definition that now holds them can then look like a
/// rename of the deleted one, and the definition it really renames like
/// one that side deleted (a false delete-versus-edit conflict). So match
/// again with each unit cut to its own code (the `cores` it holds); if a
/// rename on either side pairs with a different partner there, identity
/// is ambiguous. Only runs when the first match found a rename.
fn rename_hinges_on_folded_code(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    cores: &[Vec<std::ops::Range<usize>>; 3],
    src: Sources,
    opts: &MatchOptions,
) -> bool {
    let renamed = |c: &Change| matches!(c, Change::Renamed { .. });
    if !changes
        .iter()
        .any(|c| renamed(&c.ours.change) || renamed(&c.theirs.change))
    {
        return false;
    }
    let cut = |units: &[Entity], cores: &[std::ops::Range<usize>]| -> Vec<Entity> {
        units
            .iter()
            .map(|u| {
                let first = cores.partition_point(|r| r.start < u.span.start);
                let end = (u.kind != EntityKind::Interstitial)
                    .then(|| {
                        cores[first..]
                            .iter()
                            .take_while(|r| r.end <= u.span.end)
                            .map(|r| r.end)
                            .last()
                    })
                    .flatten();
                Entity {
                    kind: u.kind,
                    name: u.name.clone(),
                    span: u.span.start..end.unwrap_or(u.span.end),
                }
            })
            .collect()
    };
    let [b, o, t] = units;
    let (cb, co, ct) = (cut(b, &cores[0]), cut(o, &cores[1]), cut(t, &cores[2]));
    let cut_changes = match_entities_with(&cb, &co, &ct, src, opts);
    type Index = fn(&EntityChange) -> Option<usize>;
    type Of = fn(&EntityChange) -> &Change;
    // Per side, base index -> side index in the cut match, and back.
    let pairs = |side: Index| {
        let pairs = cut_changes.iter().filter_map(|c| Some((c.base?, side(c)?)));
        let by_base: HashMap<usize, usize> = pairs.clone().collect();
        let by_side: HashMap<usize, usize> = pairs.map(|(b, s)| (s, b)).collect();
        (by_base, by_side)
    };
    let sides: [(Index, Of); 2] = [
        (|c| c.ours.index, |c| &c.ours.change),
        (|c| c.theirs.index, |c| &c.theirs.change),
    ];
    sides.iter().any(|&(index, change)| {
        let (by_base, by_side) = pairs(index);
        changes.iter().any(|c| {
            let (Some(bi), Some(si)) = (c.base, index(c)) else {
                return false;
            };
            // Paired elsewhere when cut: the fold made this rename.
            renamed(change(c))
                && (by_base.get(&bi).is_some_and(|&s| s != si)
                    || by_side.get(&si).is_some_and(|&b| b != bi))
        })
    })
}

/// The changes that carry a rival unit ([`Language::rival_adds`]: ours'
/// names, theirs' names), for [`merge_units`] to conflict. `None` when a
/// rival name is no unit of its side, so the merge can't pin it down.
fn rival_units(
    rivals: &[Vec<String>; 2],
    changes: &mut [EntityChange],
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    src: Sources,
) -> Option<HashSet<usize>> {
    let mut out = HashSet::new();
    for (mine, names, units, source) in [
        (true, &rivals[0], ours, src.ours),
        (false, &rivals[1], theirs, src.theirs),
    ] {
        if names.is_empty() {
            continue;
        }
        // A suite added last can absorb its enclosing suite's closer.
        // Resolving against that addition would drop the enclosing closer.
        let keys: HashSet<_> = units.iter().map(|e| e.name.as_str()).collect();
        if base
            .iter()
            .any(|e| e.name.starts_with(CLASS_END) && !keys.contains(e.name.as_str()))
        {
            return None;
        }
        let mut needed: HashSet<_> = names.iter().cloned().collect();
        for name in names {
            if units.iter().any(|e| {
                e.name
                    .strip_prefix(name)
                    .is_some_and(|r| r.starts_with('.'))
            }) {
                needed.insert(format!("{CLASS_END}{name}"));
            }
        }
        for (i, c) in changes.iter().enumerate() {
            let index = if mine { c.ours.index } else { c.theirs.index };
            let Some(e) = index.and_then(|x| units.get(x)) else {
                continue;
            };
            if needed.remove(&e.name) {
                // A single unit may close multiple levels.
                if e.name.starts_with(CLASS_END)
                    && source
                        .get(e.span.clone())?
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .count()
                        != 1
                {
                    return None;
                }
                out.insert(i);
            }
        }
        if !needed.is_empty() {
            return None;
        }
    }
    if out.is_empty() {
        return Some(out);
    }
    // insertion_order can move our methods ahead of their additions
    // while leaving our interstitial closer behind. Keep each side's
    // suite intact for both merges. Only reorder contiguous one-sided
    // rival adds, so the forced indices and each side's order stay valid.
    let mut start = 0;
    for i in 0..=changes.len() {
        if out.contains(&i)
            && changes.get(i).is_some_and(|c| {
                c.base.is_none() && (c.ours.index.is_some() != c.theirs.index.is_some())
            })
        {
            continue;
        }
        let run = changes.get_mut(start..i)?;
        if run.iter().any(|c| c.name.starts_with(CLASS_END)) {
            run.sort_by_key(|c| c.ours.index.is_none());
        }
        start = i + 1;
    }
    Some(out)
}

/// Merge every matched unit and assemble the file. Returns `None` if a span
/// does not index its source.
#[allow(clippy::too_many_arguments)]
fn merge_units(
    changes: &[EntityChange],
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    src: Sources,
    nested: bool,
    layout: Layout,
    lang: Language,
    plain_ts: bool,
    opts: &line::MergeOptions,
    force: &HashSet<usize>,
    joined: &HashSet<usize>,
    edited: &HashSet<usize>,
    left: &left_behind::LeftBehind,
    order: Option<Vec<usize>>,
) -> Option<Merged> {
    let mut out = Merged {
        text: String::with_capacity(src.ours.len().max(src.theirs.len()) + 64),
        eol: separator(src),
        conflicts: 0,
        conflicted: 0,
        conflicted_at: Vec::new(),
        misplaced: false,
        twice: false,
        settled: false,
        import_sets: 0,
        relocated: false,
        rescoped: false,
        passed: false,
        nested: Vec::new(),
        members: Vec::new(),
        top_level: Vec::new(),
        deep: false,
    };
    // Classes deleted by one side: the other side's new members conflict.
    // Nested class headers are `Method` units, so deleted members count too
    // (a member's scope only ever names a class).
    let deleted = |side: fn(&EntityChange) -> Option<usize>| -> HashSet<&str> {
        changes
            .iter()
            // A member may hold members too (a Rust method's arms).
            .filter(|c| {
                (is_container(c.kind) || c.kind == EntityKind::Method)
                    && c.base.is_some()
                    && side(c).is_none()
            })
            .filter_map(|c| base.get(c.base?).map(|e| e.name.as_str()))
            .collect()
    };
    let (ours_deleted, theirs_deleted) = (deleted(|c| c.ours.index), deleted(|c| c.theirs.index));
    // Keys emitted by more than one unit: a one-sided addition with such a
    // key (say ours renamed `f` to `h` and theirs added `h`) conflicts.
    let mut key_count: HashMap<(EntityKind, &str), usize> = HashMap::new();
    for c in changes {
        let o = c.ours.index.and_then(|i| ours.get(i)).map(Entity::key);
        let t = c.theirs.index.and_then(|i| theirs.get(i)).map(Entity::key);
        for k in o.iter().chain(t.iter().filter(|&&k| Some(k) != o)) {
            *key_count.entry(*k).or_insert(0) += 1;
        }
    }
    let clash =
        |e: &Entity| e.kind != EntityKind::Interstitial && key_count.get(&e.key()) > Some(&1);
    // Units that carry a unit both sides lost, on the side that moved it
    // (wrapped it in a block, re-indented it): the other side deleted it.
    let (ours_carriers, theirs_carriers) = relocated(changes, base, ours, theirs, src);
    // Units that carry code both sides cut from a unit they kept, on the
    // side that moved it: the other side deleted it.
    let (mut ours_stranded, mut theirs_stranded, found) =
        stranded(changes, [base, ours, theirs], src);
    out.twice = found.twice;
    // So do units that hold what one side left of a definition the other
    // side deleted in full.
    let holders = left_lines::holders(changes, [base, ours, theirs], src, opts.diff_algorithm);
    ours_stranded.extend(holders.0);
    theirs_stranded.extend(holders.1);
    // Containers one side deleted and the other changed: one block each
    // (see `deleted_parent`).
    let (parents, parent_of) = deleted_parent::groups(changes, [base, ours, theirs], src, nested);
    // Per group, how many of its changes are still to come; the group
    // whose changes are being skipped. Another unit among them means the
    // block would not sit where the versions have it: no entity merge.
    let mut parents_left: Vec<usize> = vec![0; parents.len()];
    for &g in parent_of.values() {
        parents_left[g] += 1;
    }
    let mut parent_open: Option<usize> = None;
    // Whether the last top-level class emitted still waits for its closer,
    // which leads a later unit (see `split_end::open_containers`). A side
    // that deleted the unit after the class has the closer in another one.
    let [ours_open, theirs_open] = [(ours, src.ours), (theirs, src.theirs)].map(|(v, s)| {
        if nested {
            split_end::open_containers(v, s)
        } else {
            HashSet::new()
        }
    });
    let mut awaiting = false;
    // How many units a side moved this unit past (or past it): its
    // relative order to each of them differs from base's.
    let flips = |c: &EntityChange, ours_side: bool| -> usize {
        let at = |d: &EntityChange| {
            if ours_side {
                d.ours.index
            } else {
                d.theirs.index
            }
        };
        let (Some(b), Some(x)) = (c.base, at(c)) else {
            return 0;
        };
        changes
            .iter()
            .filter(|d| matches!((d.base, at(d)), (Some(db), Some(dx)) if (db < b) != (dx < x)))
            .count()
    };
    // The scopes whose members may come next, innermost last: the class
    // (or other container) of the last named unit, and, for a Rust method
    // split into its match's arms, that method (`C.f` for arm `C.f.E::A`).
    // A container only theirs renamed is open under ours' name until a member
    // one side added settles which name's additions belong in it: never both,
    // as the matcher may have paired two unrelated containers.
    let mut open: Vec<&str> = Vec::new();
    // That container's names (ours', theirs') while it is unsettled.
    let mut renamed_open: Option<(&str, &str)> = None;
    // The top-level units the merge deleted so far, by name.
    let mut deleted: Vec<&str> = Vec::new();
    // The last member emitted: a member scoped to it opens it.
    let mut last_member: Option<&str> = None;
    // With members of members (three levels), every emitted member is
    // checked against the result's (see `Merged::members`).
    let deep = nested && [base, ours, theirs].iter().any(|v| has_deep_members(v));
    out.deep = deep;
    // The last unit that wrote text: whether the next one opens its scope.
    let mut after_parent = false;
    let mut prev_out: Option<(&str, EntityKind)> = None;
    // The last forced one-sided add's block (see `join_forced_add`).
    let mut forced_add: Option<ForcedAdd> = None;
    let returned = returned::holders(changes, (base, src.base), (ours, src.ours));
    // Code of one deleted unit that ours has both in a unit it kept and in one
    // it added: which of them is base's code isn't clear.
    out.misplaced |= returned.values().any(|h| left.placed.contains_key(h));
    let order = order.unwrap_or_else(|| insertion_order(changes, nested, &left.placed, &returned));
    for &i in &order {
        let c = &changes[i];
        if let Some(&g) = parent_of.get(&i) {
            if parent_open.is_some_and(|open| open != g) {
                return None;
            }
            if parent_open.is_none() {
                let (b, o, t) = parents[g].texts(src)?;
                conflict(&mut out, opts, b, o, t);
                out.conflicted += 1;
                out.conflicted_at.push(parents[g].head);
            }
            awaiting = false;
            parents_left[g] -= 1;
            parent_open = (parents_left[g] > 0).then_some(g);
            after_parent = parent_open.is_none();
            continue;
        }
        if parent_open.is_some() {
            return None;
        }
        if let Some(code) = left.placed.get(&i) {
            // Top-level code: it closes every scope, and a class that still
            // waits for its closer can't have it here.
            out.misplaced |= awaiting;
            push(&mut out, code);
            open.clear();
            last_member = None;
            after_parent = false;
            prev_out = Some(("", EntityKind::Interstitial));
            continue;
        }
        let b = slice(src.base, base, c.base)?;
        let mut o = slice(src.ours, ours, c.ours.index)?;
        let mut t = slice(src.theirs, theirs, c.theirs.index)?;
        match left.cut.get(&i) {
            Some(&(true, text)) => o = Some(text),
            Some(&(false, text)) => t = Some(text),
            None => {}
        }
        // The conflict can include the next container's header. Only a
        // shared, unchanged boundary can tell us where both picks resume.
        let resume = std::mem::take(&mut after_parent) && b.is_some() && b == o && b == t;
        if resume && nested {
            let enclosing = match c.kind {
                EntityKind::Method => Some(scope(c, nested)),
                EntityKind::Interstitial => c.name.strip_prefix(CLASS_END).map(family),
                _ => None,
            };
            if let Some(mut name) = enclosing {
                open.clear();
                renamed_open = None;
                // Dots in labels need not delimit scopes. Only restore
                // ancestors backed by actual headers in the base.
                for header in base.get(..c.base?)?.iter().rev() {
                    if family(&header.name) != name {
                        continue;
                    }
                    open.push(name);
                    if is_container(header.kind) {
                        break;
                    }
                    name = unit_scope(&header.name, header.kind, nested);
                }
                if open.last() != Some(&name) {
                    out.misplaced = true;
                }
                open.reverse();
                last_member = None;
            }
        }
        let ours_add = c.ours.index.and_then(|i| ours.get(i));
        let theirs_add = c.theirs.index.and_then(|i| theirs.get(i));
        let base_unit = c.base.and_then(|i| base.get(i));
        let unit_names = [base_unit, ours_add, theirs_add]
            .map(|e| e.map_or(short_name(&c.name), |e| short_name(&e.name)));
        let rescoped = |kept: Option<&Entity>| match (base_unit, kept) {
            (Some(b), Some(k)) => {
                b.kind != EntityKind::Interstitial
                    && family(&b.name) != family(&k.name)
                    && short_name(&b.name) == short_name(&k.name)
            }
            _ => false,
        };
        // The member's class, or any class enclosing it, is gone.
        let member_of_deleted = |gone: &HashSet<&str>| {
            let mut s = scope(c, nested);
            nested
                && c.kind == EntityKind::Method
                && loop {
                    if gone.contains(s) {
                        break true;
                    }
                    match split_member(s) {
                        Some((outer, _)) => s = outer,
                        None => break false,
                    }
                }
        };
        let mut before = out.conflicts;
        let mut len_before = out.text.len();
        // Set when the indentation-aware merge took one side's block.
        let mut reindented: Option<usize> = None;
        let carries = c.ours.index.is_some_and(|i| ours_carriers.contains(&i))
            || c.theirs.index.is_some_and(|i| theirs_carriers.contains(&i));
        let strands = edited.contains(&i)
            || c.ours.index.is_some_and(|i| ours_stranded.contains(&i))
            || c.theirs.index.is_some_and(|i| theirs_stranded.contains(&i));
        match (b, o, t) {
            // Removed a binding the other side's code still uses (see
            // `unbound`).
            // A unit one side added, forced next to another such unit
            // (rival test cases both sides added at one place): one block
            // holds both sides' adds, as git shows them.
            (None, Some(x), None) | (None, None, Some(x)) if force.contains(&i) => {
                let joined = join_forced_add(&mut out, opts, &mut forced_add, x, o.is_some());
                before -= joined.conflicts;
                len_before = joined.start;
            }
            _ if force.contains(&i) => conflict(
                &mut out,
                opts,
                b.unwrap_or(""),
                o.unwrap_or(""),
                t.unwrap_or(""),
            ),
            // Moved by one side, deleted by the other.
            _ if carries => {
                out.relocated = true;
                conflict(
                    &mut out,
                    opts,
                    b.unwrap_or(""),
                    o.unwrap_or(""),
                    t.unwrap_or(""),
                )
            }
            // Holds code one side cut from a unit and the other deleted
            // (see `stranded` and `left_lines`), or is a call one side renamed and the
            // other deleted (see `renamed_statement`): git's clean line merge may still decide.
            _ if strands => conflict(
                &mut out,
                opts,
                b.unwrap_or(""),
                o.unwrap_or(""),
                t.unwrap_or(""),
            ),
            (None, Some(o), None) if member_of_deleted(&theirs_deleted) => {
                conflict(&mut out, opts, "", o, "")
            }
            (None, None, Some(t)) if member_of_deleted(&ours_deleted) => {
                conflict(&mut out, opts, "", "", t)
            }
            (None, Some(o), None) if ours_add.is_some_and(clash) => {
                conflict(&mut out, opts, "", o, "")
            }
            (None, None, Some(t)) if theirs_add.is_some_and(clash) => {
                conflict(&mut out, opts, "", "", t)
            }
            // Both sides made the same change, even if it is only a blank
            // line. A member that one side adds next to it is a separate
            // unit, so it is kept the same way git keeps an insertion that
            // nothing touches. Bead yonk-6b33 (prometheus `f6beddd492fd`
            // `promql/parser/ast.go`, in tests/fixtures/bench-wins) checked
            // this: git's conflict there comes only from where a leftover
            // blank line sits.
            (_, Some(o), Some(t)) if o == t => push(&mut out, o),
            // One side unwrapped the definition from its block, the other added
            // a statement after it there: git's clean result makes that dead
            // code in the definition (see `reindent::strands_statement`).
            (Some(b), Some(o), Some(t))
                if lang == Language::Python
                    && reindent::strands_statement([b, o, t], unit_names) =>
            {
                out.rescoped = true;
                conflict(&mut out, opts, b, o, t);
            }
            // A shared line contains multiple definitions. The single-unit
            // heuristics in unit_merge could silently combine competing edits.
            (Some(b), Some(o), Some(t)) if c.base.is_some_and(|i| joined.contains(&i)) => {
                let m = (line_merge(b, o, t, opts), None);
                let (m, _) = refuse_doubled(&mut out, [b, o, t], m, c.kind, opts, lang);
                out.conflicts += m.conflicts;
                push(&mut out, &m.text);
            }
            (Some(b), Some(o), Some(t)) if layout != Layout::Unmoved => {
                // Merge the code, and take the leading blank lines from the
                // layout side, which placed the unit, unless only the other
                // side changed them and that side moved nothing.
                let (bp, bb) = split_blank_prefix(b);
                let (op, ob) = split_blank_prefix(o);
                let (tp, tb) = split_blank_prefix(t);
                let prefix = match layout {
                    Layout::Theirs if tp == bp => op,
                    Layout::Theirs => tp,
                    Layout::Ours { other_moved: false } if op == bp => tp,
                    _ => op,
                };
                push(&mut out, prefix);
                if ob == tb || tb == bb {
                    out.text.push_str(ob);
                } else if ob == bb {
                    out.text.push_str(tb);
                } else if import_set(&mut out, c, lang, bb, ob, tb, src) {
                } else {
                    let (m, side) =
                        unit_merge([bb, ob, tb], unit_names, c.kind, opts, lang, plain_ts, src);
                    let (m, side) =
                        refuse_doubled(&mut out, [bb, ob, tb], (m, side), c.kind, opts, lang);
                    reindented = side;
                    out.conflicts += m.conflicts;
                    out.text.push_str(&m.text);
                }
            }
            (Some(b), Some(o), Some(t)) => {
                if o == b {
                    push(&mut out, t);
                } else if t == b {
                    push(&mut out, o);
                } else if let Some((prefix, code)) = blank_lines_only(b, o, t) {
                    push(&mut out, prefix);
                    out.text.push_str(code);
                } else if import_set(&mut out, c, lang, b, o, t, src) {
                } else {
                    let (m, side) =
                        unit_merge([b, o, t], unit_names, c.kind, opts, lang, plain_ts, src);
                    let (m, side) =
                        refuse_doubled(&mut out, [b, o, t], (m, side), c.kind, opts, lang);
                    reindented = side;
                    out.conflicts += m.conflicts;
                    push(&mut out, &m.text);
                }
            }
            // Added on both sides with different text.
            (None, Some(o), Some(t)) => {
                if !import_set(&mut out, c, lang, "", o, t, src) {
                    conflict(&mut out, opts, "", o, t)
                }
            }
            // The blank lines a side left at the end of the file when it
            // deleted base's last unit (that unit's leading blank lines)
            // are no trailer when the merge keeps a definition: it brings
            // its own, so keeping them doubles a separator (bead
            // yonk-n2qt).
            (None, Some(x), None) | (None, None, Some(x))
                if c.name == TRAILER
                    && x.trim().is_empty()
                    && changes.iter().any(|d| {
                        let ours_side = c.ours.index.is_some();
                        let kept = if ours_side {
                            d.ours.index
                        } else {
                            d.theirs.index
                        };
                        d.base.is_some() && d.base == base.len().checked_sub(1) && kept.is_none()
                    })
                    && changes.iter().any(|d| {
                        d.kind != EntityKind::Interstitial
                            && (d.ours.index.is_some() || d.theirs.index.is_some())
                    }) => {}
            (None, Some(x), None) | (None, None, Some(x)) => push(&mut out, x),
            // Deleted by theirs: fine if ours left its code alone. Its
            // leading blank lines don't count: they change with its
            // neighbours (a unit added, deleted or moved before it). Kept in another scope (moved
            // into or out of a block), it is a move against a delete: git's
            // clean result is no answer (`Merged::rescoped`).
            (Some(b), Some(o), None) if !same_code(o, b) => {
                out.rescoped |= rescoped(ours_add);
                conflict(&mut out, opts, b, o, "")
            }
            // Deleted by ours: fine if theirs left it alone.
            (Some(b), None, Some(t)) if !same_code(t, b) => {
                out.rescoped |= rescoped(theirs_add);
                conflict(&mut out, opts, b, "", t)
            }
            // Moved by one side past two or more units (or they all moved
            // past it, which is no likelier), deleted by the other: git
            // keeps the moved copy (with whatever it needs that the delete
            // took along, such as an import), and the move may have been
            // made for a reason the delete undoes.
            (Some(b), Some(o), None) if flips(c, true) > 1 => {
                out.relocated = true;
                conflict(&mut out, opts, b, o, "")
            }
            (Some(b), None, Some(t)) if flips(c, false) > 1 => {
                out.relocated = true;
                conflict(&mut out, opts, b, "", t)
            }
            // It swapped places with one unit: either may have moved, so
            // leave it to git's line merge.
            (Some(_), Some(_), None) if flips(c, true) == 1 => out.passed = true,
            (Some(_), None, Some(_)) if flips(c, false) == 1 => out.passed = true,
            _ => {}
        }
        if out.conflicts > before && c.kind != EntityKind::Interstitial {
            out.conflicted += 1;
            out.conflicted_at.push(i);
        }
        // Leading blank lines that belong to the unit's old position (see
        // `blank_prefix_for`).
        if !resume
            && out.conflicts == before
            && out.text.len() > len_before
            && separated(&c.name, c.kind)
            && (len_before == 0 || out.text[..len_before].ends_with('\n'))
        {
            let piece = &out.text[len_before..];
            let (emitted, rest) = split_blank_prefix(piece);
            let closer = rest.trim_start().starts_with(['}', ')', ']']);
            if !closer {
                // Theirs' first member of a container only theirs renamed.
                let opens_renamed = renamed_open.is_some_and(|(old, new)| {
                    unit_scope(&c.name, c.kind, nested) == new
                        && prev_out.is_some_and(|(p, kind)| {
                            kind != EntityKind::Interstitial && family(p) == old
                        })
                });
                let first = opens_renamed || opens_scope(prev_out, &c.name, c.kind, nested);
                let versions = [
                    (src.ours, ours, c.ours.index),
                    (src.theirs, theirs, c.theirs.index),
                    (src.base, base, c.base),
                ];
                if let Some(want) = blank_prefix_for(c, emitted, first, versions, nested) {
                    let end = len_before + emitted.len();
                    out.text.replace_range(len_before..end, want);
                }
            }
        }
        if out.text.len() > len_before {
            prev_out = Some((c.name.as_str(), c.kind));
        }
        if out.text.len() > len_before {
            let scoped = |e: Option<&Entity>| {
                e.filter(|e| block_of(e).is_some())
                    .map(|e| family(&e.name).to_owned())
            };
            // A re-indented unit is in the block of the side it took.
            let names = match reindented {
                Some(1) => [scoped(ours_add), None],
                Some(_) => [None, scoped(theirs_add)],
                None => [scoped(ours_add), scoped(theirs_add)],
            };
            if names.iter().any(Option::is_some) {
                out.nested.push(names);
            } else if nested
                && out.conflicts == before
                && matches!(
                    c.kind,
                    EntityKind::Function | EntityKind::Class | EntityKind::Type
                )
            {
                let name = |e: Option<&Entity>| e.map(|e| family(&e.name).to_owned());
                let [was, o, t] = [base_unit, ours_add, theirs_add].map(name);
                // Renamed apart by both sides: the merged name may be neither.
                let apart = was.is_some() && o != was && t != was && o != t;
                if !(apart && o.is_some() && t.is_some()) {
                    out.top_level.push([o, t]);
                }
            }
            if out.conflicts > before {
                awaiting = false;
            } else if c.kind != EntityKind::Method {
                let top_level = c.kind != EntityKind::Interstitial;
                // Top-level code that is no definition is misplaced there
                // too: `if (x) {...}` in a class parses as a method.
                let loose = c.name == HEADER
                    || c.name.starts_with(comments::COMMENT)
                    || c.name.starts_with(BLOCK_OPEN);
                let wrote = &out.text[len_before..];
                if awaiting
                    && (top_level || (loose && !wrote.trim().is_empty()))
                    && !split_end::leads_with_closer(wrote)
                {
                    out.misplaced = true;
                }
                let open = |at: Option<usize>, set: &HashSet<usize>| at.map(|i| set.contains(&i));
                let mut sides = [
                    open(c.ours.index, &ours_open),
                    open(c.theirs.index, &theirs_open),
                ]
                .into_iter()
                .flatten();
                awaiting = top_level && sides.all(|open| open);
            }
        }
        let emitted = o.is_some() || t.is_some();
        let wrote = out.text.len() > len_before;
        // A class or other top-level unit the merge deleted wrote nothing,
        // nor did that class's deleted members: they neither open, close nor
        // leave a scope. Any other deleted member still counts: its class's
        // header was written, and if that conflicted, the member has no
        // place here.
        let gone = nested
            && match c.kind {
                EntityKind::Interstitial => false,
                EntityKind::Method => !wrote && deleted.iter().any(|d| within(scope(c, nested), d)),
                _ => {
                    let name = family(&c.name);
                    deleted.retain(|&d| d != name);
                    if !wrote {
                        deleted.push(name);
                    }
                    !wrote
                }
            };
        if nested && emitted && !gone && out.conflicts == before {
            match c.kind {
                // The class closed: a member after this is outside it.
                EntityKind::Interstitial if c.name.starts_with(CLASS_END) && wrote => {
                    // The scope closed, and every scope inside it. Its
                    // parent stays open only if the scope was a member.
                    let closed = family(&c.name[CLASS_END.len()..]);
                    match open.iter().rposition(|&s| s == closed) {
                        Some(at) => open.truncate(at),
                        None => open.clear(),
                    }
                    last_member = None;
                }
                EntityKind::Interstitial => {}
                kind if is_container(kind) => {
                    open.clear();
                    open.push(family(&c.name));
                    let theirs_only = matches!(c.theirs.change, Change::Renamed { .. })
                        && c.ours.index.is_some()
                        && !matches!(c.ours.change, Change::Renamed { .. });
                    renamed_open = theirs_add
                        .filter(|_| theirs_only)
                        .map(|e| (family(&c.name), family(&e.name)));
                    last_member = None;
                }
                EntityKind::Method => {
                    let s = scope(c, nested);
                    if let Some((old, new)) = renamed_open.filter(|&(old, _)| open == [old]) {
                        match (b, o, t) {
                            (None, None, Some(_)) if s == new => {
                                open[0] = new;
                                out.settled = true;
                                renamed_open = None;
                            }
                            (None, Some(_), None) if s == old => renamed_open = None,
                            _ => {}
                        }
                    }
                    if last_member == Some(s) {
                        // The first member of a member (an arm of `C.f`).
                        open.push(s);
                    } else {
                        // A member of an enclosing scope: the inner ones
                        // closed (their closers lead this unit).
                        while open.len() > 1 && open.last() != Some(&s) {
                            open.pop();
                        }
                    }
                    if open.last() != Some(&s) {
                        out.misplaced = true;
                    }
                    last_member = Some(family(&c.name));
                }
                _ => {
                    open.clear();
                    last_member = None;
                }
            }
        }
        if deep && wrote && c.kind == EntityKind::Method {
            let name = |e: Option<&Entity>| e.map(|e| family(&e.name).to_owned());
            let names = match reindented {
                Some(1) => [name(ours_add), None],
                Some(_) => [None, name(theirs_add)],
                None => [name(ours_add), name(theirs_add)],
            };
            out.members.push(names);
        }
    }
    // One line may match by chance (a value that another function had), which
    // is no reason to give up the units' own conflicts for git's. So it counts
    // in a clean result, or if a copy of it is in a unit without a conflict.
    let conflicted = |at: &usize| out.conflicted_at.contains(at);
    out.twice |= found.line_back && out.conflicts == 0 || !found.line_twice.iter().all(conflicted);
    Some(out)
}

/// A forced conflict block of units one side added (see
/// [`join_forced_add`]): where it starts and ends in the merged text, its
/// conflict count, and each side's added text.
struct ForcedAdd {
    start: usize,
    end: usize,
    conflicts: usize,
    ours: String,
    theirs: String,
}

/// Write `text`, a unit one side (`ours_side`) added that must conflict,
/// as a conflict against nothing. When the last thing written is such a
/// block (`last`), rewrite that block with `text` joined to its side, so
/// rival adds both sides made at one place read as one block, ours
/// against theirs, instead of one block per unit. Lossless: taking one
/// side in every block gives back that side's units in order. Returns the
/// block replaced (its start, and conflicts to discount), or one at the
/// current end with no conflicts.
fn join_forced_add(
    out: &mut Merged,
    opts: &line::MergeOptions,
    last: &mut Option<ForcedAdd>,
    text: &str,
    ours_side: bool,
) -> ForcedAdd {
    let mut block = match last.take() {
        Some(b) if b.end == out.text.len() => {
            out.text.truncate(b.start);
            out.conflicts -= b.conflicts;
            b
        }
        _ => ForcedAdd {
            start: out.text.len(),
            end: 0,
            conflicts: 0,
            ours: String::new(),
            theirs: String::new(),
        },
    };
    let replaced = ForcedAdd {
        start: block.start,
        end: block.end,
        conflicts: block.conflicts,
        ours: String::new(),
        theirs: String::new(),
    };
    if ours_side {
        block.ours.push_str(text);
    } else {
        block.theirs.push_str(text);
    }
    let c0 = out.conflicts;
    conflict(out, opts, "", &block.ours, &block.theirs);
    block.end = out.text.len();
    block.conflicts = out.conflicts - c0;
    *last = Some(block);
    replaced
}

/// The line merge of one unit both sides changed. A top-level literal
/// (`kind` [`EntityKind::Constant`]) whose line merge conflicts, or holds
/// one key twice, merges entry by entry when that conflicts less (object
/// and dict keys, see `object_keys`), or keeps both sides' new items when
/// both sides only appended to a list (see `list_append`). When the line
/// merge conflicts because one side re-indented the unit (wrapped it in a
/// block or unwrapped it), the indentation-aware merge (`reindent`) may
/// still merge it cleanly; it then also returns the side (1 ours, 2 theirs)
/// whose block it is in. When it conflicts because one side changed the
/// definition's header line and the other the code right after it, the
/// header-aware merge (`header`) may merge the two apart. When the sides edited
/// different statements on adjacent lines, the statement-level merge
/// (`statements`) may take both. A clean result that revives, doubles or
/// loses an item of a top-level list (see `list_append::misplaced`) becomes
/// one conflict over the whole unit, whichever merge made it. So does one
/// that puts two different insertions at one place in a guessed order (see
/// `slid_insert`), narrowed to the lines that differ. [`refuse_doubled`]
/// checks the result further.
fn unit_merge(
    texts: [&str; 3],
    names: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
    src: Sources,
) -> (line::LineMerge, Option<usize>) {
    let files = [src.base, src.ours, src.theirs];
    let (mut m, mut side) = unit_merge_unchecked(texts, names, kind, opts, lang, plain_ts, files);
    // `import_set` refuses a result that binds a name in a side's new code to
    // something else, or that drops one it came to use; no merge made here or by
    // a rule may bring it back (`header` takes the first import for a
    // signature). Git's own clean merge stands, so that is asked first:
    // `rebinds` may have to parse the files.
    let refused = |text: &str, respelled: bool| {
        kind == EntityKind::Import && crate::imports::rebinds(lang, texts, text, files, respelled)
    };
    if kind == EntityKind::Import && m.is_clean() {
        let [b, o, t] = texts;
        let lines = line_merge(b, o, t, opts);
        if !lines.is_clean() && refused(&m.text, false) {
            (m, side) = (lines, None);
        }
    }
    if !m.is_clean() {
        let text = unit_rules(texts, kind, opts, lang, plain_ts, src).filter(|text| {
            !refused(text, false)
                || import_edits::respelled(lang, texts, files, text) && !refused(text, true)
        });
        if let Some(text) = text {
            (m, side) = (line::LineMerge { text, conflicts: 0 }, None);
        }
    }
    if kind == EntityKind::Constant && m.is_clean() && list_append::misplaced(lang, texts, &m.text)
    {
        let [b, o, t] = texts;
        let text = object_keys::whole_conflict(b, o, t, opts);
        return (line::LineMerge { text, conflicts: 1 }, None);
    }
    if m.is_clean() && slid_insert::clashes(lang, kind, texts, opts) {
        let [b, o, t] = texts;
        let m = narrow::narrow(opts, b, o, t).unwrap_or_else(|| line::LineMerge {
            text: object_keys::whole_conflict(b, o, t, opts),
            conflicts: 1,
        });
        return (m, None);
    }
    (m, side)
}

/// The rules for one shape of conflict each, asked about a unit that every
/// other merge left in conflict. [`unit_merge`] and its callers check a clean
/// result like any other. A top-level literal that merges clean line by line
/// conflicts on purpose (it holds a key twice), so it is not asked about.
fn unit_rules(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
    src: Sources,
) -> Option<String> {
    let [b, o, t] = texts;
    if kind == EntityKind::Constant && line_merge(b, o, t, opts).is_clean() {
        return None;
    }
    let files = [src.base, src.ours, src.theirs];
    offered(
        "realigned_literal",
        realigned_literal::merge(texts, kind, opts, lang, files),
    )
    .or_else(|| {
        offered(
            "import_edits",
            import_edits::merge(texts, kind, opts, lang, files),
        )
    })
    .or_else(|| offered("reflowed", reflowed::merge(texts, kind, opts, lang, files)))
    .or_else(|| {
        offered(
            "beside_statement",
            beside_statement::merge(texts, kind, opts, lang),
        )
    })
    .or_else(|| {
        offered(
            "list_removals",
            list_removals::merge(texts, kind, opts, lang),
        )
    })
    .or_else(|| {
        offered(
            "insert_before_reworded",
            comments::insert_before_reworded(texts, kind, opts, lang),
        )
    })
    .or_else(|| {
        offered(
            "keyed_list_items",
            keyed_list_items::merge(texts, kind, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "trailing_comment",
            trailing_comment::merge(texts, kind, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "keyword_args_python",
            keyword_args_python::merge(texts, kind, opts, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "name_list_items",
            name_list_items::merge(texts, kind, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "moved_in_body",
            moved_in_body::merge(texts, kind, opts, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "object_keys",
            object_keys::named_additions(texts, kind, opts, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "go_list_items",
            go_list_items::merge(texts, kind, lang, files),
        )
    })
    .or_else(|| offered("go_wire_set", go_wire_set::merge(texts, kind, lang, files)))
    .or_else(|| {
        offered(
            "union_members",
            union_members::merge(texts, kind, lang, files),
        )
    })
    .or_else(|| {
        offered(
            "same_statement_reindented",
            same_statement_reindented(texts, kind, opts, lang, plain_ts, files),
        )
    })
}

/// [`same_statement::merge`] again after [`whitespace::undo_touching`] (bead
/// yonk-cw5k9.59): one side also re-indented an unchanged line beside the
/// statement both sides edited, so the conflict is two lines in base. The
/// versions handed on have the same tokens as the real ones, so every check of
/// `same_statement` still holds; a re-spaced line that touches the other
/// side's edit gets base's layout back. TypeScript and JavaScript only.
///
/// Indentation can be the only trace of a statement that moved into or out of
/// a body, with braces or without (`if (c)`, `c &&`). So a side that is undone
/// must have base's [`same_shape`]: it changed words and moved nothing.
///
/// A `describe(..)` suite that is merged as one unit is a [`EntityKind::Class`].
fn same_statement_reindented(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
    files: [&str; 3],
) -> Option<String> {
    let ecma = matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    );
    let code = matches!(
        kind,
        EntityKind::Function | EntityKind::Method | EntityKind::Statement | EntityKind::Class
    );
    if !ecma || !code {
        return None;
    }
    let [b, o, t] = texts;
    let [new_o, new_t] = whitespace::undo_touching(texts, opts, lang, plain_ts)?;
    let merged = same_statement::merge([b, &new_o, &new_t], opts, lang, files)?;
    // Last, since it parses: few units get this far.
    let moved = |side: &str, new: &str| side != new && !same_shape(b, side, lang);
    if moved(o, &new_o) || moved(t, &new_t) {
        return None;
    }
    Some(merged)
}

/// Whether two versions of a TypeScript or JavaScript unit have the same
/// syntax tree but for the text of its leaves; comments don't count. `false`
/// when one doesn't parse.
fn same_shape(a: &str, b: &str, lang: Language) -> bool {
    let shape = |text: &str| {
        let tree = parse_with_tree(lang, text).ok()?.tree;
        let mut out = Vec::new();
        let mut cursor = tree.walk();
        let mut depth = 0usize;
        loop {
            let node = cursor.node();
            if !node.is_extra() {
                out.push((depth, node.kind()));
            }
            if cursor.goto_first_child() {
                depth += 1;
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return Some(out);
                }
                depth -= 1;
            }
        }
    };
    // What a unit needs around it to parse: nothing (an `it(..)` too), the
    // class of a method, or the end of a suite or class cut off before its
    // first member.
    let wraps = [
        ("", ""),
        ("class _ {\n", "\n}\n"),
        ("", "\n});\n"),
        ("", "\n}\n"),
    ];
    wraps
        .iter()
        .find_map(|(before, after)| {
            let [a, b] = [a, b].map(|text| shape(&[before, text, after].concat()));
            Some(a? == b?)
        })
        .unwrap_or(false)
}

/// The units both sides changed where a rule of [`unit_merge`] chose between
/// two versions of a line: `[base, ours, theirs]` as they are, and as that rule
/// read them ([`as_read`]).
fn settled_units<'a>(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources<'a>,
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
) -> Vec<[(&'a str, Cow<'a, str>); 3]> {
    let text = |units: &[Entity], from: &'a str, i: Option<usize>| {
        let text = from.get(units.get(i?)?.span.clone())?;
        Some(split_blank_prefix(text).1)
    };
    let changed = changes
        .iter()
        .filter(|c| c.ours.change.is_changed() && c.theirs.change.is_changed());
    changed
        .filter_map(|c| {
            let b = text(units[0], src.base, c.base)?;
            let o = text(units[1], src.ours, c.ours.index)?;
            let t = text(units[2], src.theirs, c.theirs.index)?;
            let [rb, ro, rt] = as_read([b, o, t], c.kind, opts, lang, plain_ts)?;
            Some([(b, rb), (o, ro), (t, rt)])
        })
        .collect()
}

/// `texts` of a unit as the rule that settled it read them, if one did. A
/// version bumped on both sides (see `version`) reads as the one that is taken,
/// in all three. What a side only laid out anew (see `whitespace`) reads as
/// base has it, or as the other side does when both made one change. Lines that
/// both sides rewrote in place to the same ones read as rewritten in base too.
///
/// Nothing else reads differently: code that a side moved out of the unit, into
/// a definition it added, is still gone from it.
fn as_read<'a>(
    texts: [&'a str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
) -> Option<[Cow<'a, str>; 3]> {
    if let Some(taken) = version::taken(texts, kind, lang) {
        return Some([taken; 3].map(Cow::Borrowed));
    }
    let [b, o, t] = texts;
    if o == t && rewritten_in_place(b, o) {
        return Some([o; 3].map(Cow::Borrowed));
    }
    // That a difference in whitespace is only layout is the rule's to say.
    let same = |x: &str, y: &str| {
        let code = |text: &str| text.split_whitespace().collect::<String>();
        code(x) == code(y)
    };
    let merged = whitespace::merge(texts, opts, lang, plain_ts)?;
    let read = if merged == o && same(o, t) {
        [b, o, o]
    } else if merged == t && same(o, t) {
        [b, t, t]
    } else if merged == o && same(b, t) {
        [b, o, b]
    } else if merged == t && same(b, o) {
        [b, b, t]
    } else {
        let [o, t] = whitespace::undo_touching(texts, opts, lang, plain_ts)?;
        return Some([Cow::Borrowed(b), Cow::Owned(o), Cow::Owned(t)]);
    };
    Some(read.map(Cow::Borrowed))
}

/// Whether all that `now` changes in the unit `was` is lines between two that
/// it kept, each run of them replaced by new lines. Then no line of it went
/// into a definition that a side added: that would take along every line from
/// there to the end of the unit, and leave nothing in its place.
fn rewritten_in_place(was: &str, now: &str) -> bool {
    let has_code = |lines: &[&str]| lines.concat().contains(char::is_alphanumeric);
    let (b, n): (Vec<&str>, Vec<&str>) = (was.lines().collect(), now.lines().collect());
    let hunks = line::diff_ranges(was, now, line::DiffAlgorithm::Myers);
    let (Some(first), Some(last)) = (hunks.first(), hunks.last()) else {
        return false;
    };
    has_code(&b[..first.0.start])
        && has_code(&b[last.0.end..])
        && hunks
            .iter()
            .all(|(old, new)| has_code(&b[old.clone()]) && has_code(&n[new.clone()]))
}

/// The loose lines of base, ours and theirs with each of the `settled` units
/// (see [`settled_units`]) as it was read, or `None` when that changes nothing.
fn settled_loose<'a>(
    loose: [&HashMap<LooseLine<'a>, i64>; 3],
    settled: &'a [[(&'a str, Cow<'a, str>); 3]],
) -> Option<[HashMap<LooseLine<'a>, i64>; 3]> {
    let mut out = loose.map(Clone::clone);
    let mut any = false;
    for unit in settled {
        let mut next = out.clone();
        let all_loose = next
            .iter_mut()
            .zip(unit)
            .all(|(loose, (old, new))| validate::replace_loose(loose, old, new));
        if all_loose {
            out = next;
            any = true;
        }
    }
    any.then_some(out)
}

/// A clean [`unit_merge`] result that holds a definition both sides added
/// twice (a function in a nested Rust `mod`, which is one unit), a key or
/// case both added twice in one object literal or `switch` (see
/// [`doubled_entry`]), or an import both moved (`git_text::imports_clash`), becomes a conflict, one that stands where git's line
/// merge is clean: git doubles it too, or puts one side's copy in similar code
/// elsewhere.
fn refuse_doubled(
    out: &mut Merged,
    [b, o, t]: [&str; 3],
    (m, side): (line::LineMerge, Option<usize>),
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
) -> (line::LineMerge, Option<usize>) {
    if !m.is_clean()
        || !(split_end::doubled(lang, [o, t], &m.text)
            || doubled_key(lang, kind, [b, o, t], &m.text)
            || (kind == EntityKind::Import && git_text::imports_clash(lang, [b, o, t], &m.text)))
    {
        return (m, side);
    }
    out.rescoped = true;
    let m = narrow::narrow(opts, b, o, t).unwrap_or_else(|| line::LineMerge {
        text: object_keys::whole_conflict(b, o, t, opts),
        conflicts: 1,
    });
    (m, None)
}

/// Whether the clean merge `merged` of `texts` has a key twice in one object
/// literal (`local_literal`), a case twice in one `switch` (`local_cases`),
/// a method twice in one Go interface (`go_interface_methods`), a field twice
/// in one Go struct (`go_struct_fields`) or a name twice in another list
/// ([`doubled_name`]) where no input does, or has an item of a named list
/// back, twice or lost (`array_fields`).
fn doubled_entry(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    repeated_entry(lang, texts, merged) || array_fields::misplaced(lang, texts, merged)
}

/// [`doubled_entry`] without the items of lists.
fn repeated_entry(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    if lang.name() == "csharp" {
        return doubled_csharp::doubled(lang, &doubled_csharp::ALL, texts, merged)
            || git_text::imports_clash(lang, texts, merged);
    }
    local_literal::doubled(lang, texts, merged)
        || local_cases::doubled(lang, texts, merged)
        || go_interface_methods::doubled(lang, texts, merged)
        || go_struct_fields::doubled(lang, texts, merged)
        || doubled_name(lang, texts, merged)
}

/// Whether the clean merge `merged` of `texts` declares a name twice in one
/// list (the members of a type, the bindings of a pattern, a declaration
/// group), or imports it twice, where no input does. Unlike the rest of [`doubled_entry`], also
/// asked of a whole file in which no unit changed on both sides: a type's
/// first and last members can belong to different units.
fn doubled_name(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    if lang.name() == "csharp" {
        return doubled_csharp::doubled(lang, &doubled_csharp::NAMES, texts, merged)
            || git_text::imports_clash(lang, texts, merged);
    }
    doubled_members_rust::doubled(lang, texts, merged)
        || doubled_members_ecma::doubled(lang, texts, merged)
        || doubled_bindings_ecma::doubled(lang, texts, merged)
        || doubled_members_java::doubled(lang, texts, merged)
        || doubled_methods::doubled(lang, texts, merged)
        || doubled_members_python::doubled(lang, texts, merged)
        || doubled_decls_go::doubled(lang, texts, merged)
        || git_text::imports_clash(lang, texts, merged)
}

/// [`doubled_entry`] for one unit of `kind`. Imports hold no literals and no
/// `switch`: save the parse.
fn doubled_key(lang: Language, kind: EntityKind, texts: [&str; 3], merged: &str) -> bool {
    repeated_key(lang, kind, texts, merged)
        || (kind != EntityKind::Import && array_fields::misplaced(lang, texts, merged))
}

/// [`doubled_key`] without the items of lists.
fn repeated_key(lang: Language, kind: EntityKind, texts: [&str; 3], merged: &str) -> bool {
    kind != EntityKind::Import
        && (repeated_entry(lang, texts, merged)
            || keyed_list_items::doubled(lang, kind, texts, merged))
}

/// [`doubled_key`] of a C# unit in which no list repeats a name
/// ([`doubled_csharp::is_part`]).
fn doubled_key_past_names(
    lang: Language,
    kind: EntityKind,
    texts: [&str; 3],
    merged: &str,
) -> bool {
    kind != EntityKind::Import
        && (git_text::imports_clash(lang, texts, merged)
            || keyed_list_items::doubled(lang, kind, texts, merged)
            || array_fields::misplaced(lang, texts, merged))
}

/// Whether the clean merge of one unit is wrong, such as [`doubled_key`].
type UnitCheck<'a> = dyn Fn(Language, EntityKind, [&str; 3], &str) -> bool + 'a;

/// [`unit_merge`] before its result is checked for misplaced list items and
/// slid insertions.
fn unit_merge_unchecked(
    texts: [&str; 3],
    names: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
    files: [&str; 3],
) -> (line::LineMerge, Option<usize>) {
    let [b, o, t] = texts;
    let m = line_merge(b, o, t, opts);
    // A clean line merge of a literal both sides added one key to, with
    // different values or in different places, holds that key twice.
    let constant = kind == EntityKind::Constant;
    let clash = constant && m.is_clean() && object_keys::clashes(lang, b, o, t);
    if m.is_clean() && !clash {
        return (m, None);
    }
    // A version constant bumped differently on both sides (`version`).
    if let Some(text) = version::merge(texts, kind, lang) {
        return (line::LineMerge { text, conflicts: 0 }, None);
    }
    if constant {
        match object_keys::merge(lang, b, o, t, opts) {
            Some((text, conflicts)) if clash || conflicts <= m.conflicts => {
                return (line::LineMerge { text, conflicts }, None);
            }
            _ if clash => {
                let text = object_keys::whole_conflict(b, o, t, opts);
                return (line::LineMerge { text, conflicts: 1 }, None);
            }
            Some(_) => {}
            // Both sides only appended to a list literal (`list_append`).
            None => {
                if let Some(text) = list_append::merge(lang, b, o, t) {
                    return (line::LineMerge { text, conflicts: 0 }, None);
                }
            }
        }
    }
    if let Some(text) = decorators::merge(texts, opts, lang) {
        return (line::LineMerge { text, conflicts: 0 }, None);
    }
    // Not for C#: it would re-indent the text in a verbatim string (`@"..."`).
    let reindented = (lang.name() != "csharp")
        .then(|| reindent::merge(texts, names, opts, lang))
        .flatten();
    match reindented {
        Some((text, side)) => (line::LineMerge { text, conflicts: 0 }, Some(side)),
        None => match header::merge(texts, names, lang, kind, opts) {
            Some(text) => (line::LineMerge { text, conflicts: 0 }, None),
            // One side's change at the conflict is whitespace only (JS, TS
            // and Go; in Python only blank lines inside a region the other
            // side rewrote): see `whitespace`. Else both sides edited
            // one statement in different tokens (`same_statement`); not for a
            // top-level literal (`object_keys` and `list_append` own those)
            // nor a type: a struct field or interface method both sides
            // changed two ways (params and result) is a conflict; nor an
            // import: `import_set` already refused it name by name, and only
            // it sees new code that uses a rebound name.
            None => match whitespace::merge(texts, opts, lang, plain_ts).or_else(|| {
                (!constant && !matches!(kind, EntityKind::Type | EntityKind::Import))
                    .then(|| same_statement::merge(texts, opts, lang, files))
                    .flatten()
            }) {
                Some(text) => (line::LineMerge { text, conflicts: 0 }, None),
                // Adjacent edits to different statements (`statements`), only
                // in code bodies: functions, methods and keyed statements.
                None => match matches!(
                    kind,
                    EntityKind::Function | EntityKind::Method | EntityKind::Statement
                )
                .then(|| {
                    statements::merge(texts, lang, opts).or_else(|| {
                        // The same after undoing whitespace-only changes
                        // that touch the other side, inside mixed hunks
                        // too (`whitespace::undo_touching`, bead yonk-8pj0).
                        let [o, t] = whitespace::undo_touching(texts, opts, lang, plain_ts)?;
                        statements::merge([b, &o, &t], lang, opts)
                    })
                })
                .flatten()
                {
                    Some(text) => (line::LineMerge { text, conflicts: 0 }, None),
                    None => (m, None),
                },
            },
        },
    }
}

/// Units, by index on each side (ours, theirs), that carry the code of a
/// base unit the matcher saw both sides lose. A side that wrapped a function
/// in a block (`if not TYPE_CHECKING:`) or moved it into another unit didn't
/// delete it, it moved it; if the other side really deleted it, taking both
/// "deletions" plus the moved code silently keeps code the other side meant
/// to remove, along with whatever it removed with it (an import), so the
/// carrier must conflict. When both sides carry it in one unit, both kept it:
/// no conflict here, unless one of them kept only a cut-down rename, or a
/// rename that only its place and its name or body show
/// ([`renamed_in_place`]). When each carries it in a new unit of its own (one
/// function renamed two ways), the merge would hold it twice: both conflict.
fn relocated(
    changes: &[EntityChange],
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    src: Sources,
) -> (HashSet<usize>, HashSet<usize>) {
    let mut carriers = (HashSet::new(), HashSet::new());
    let lost: Vec<(usize, &str, &str)> = changes
        .iter()
        .filter(|c| c.ours.index.is_none() && c.theirs.index.is_none())
        .filter_map(|c| {
            let at = c.base?;
            let e = base.get(at)?;
            // Only definitions get wrapped or moved into a block; loose
            // statements (the file's trailer) just shift between units.
            (e.kind != EntityKind::Interstitial)
                .then(|| Some((at, src.base.get(e.span.clone())?, short_name(&e.name))))?
        })
        .collect();
    if lost.is_empty() {
        return carriers;
    }
    let ours_changed = changed_units(changes, base, src.base, ours, src.ours, |c| c.ours.index);
    let theirs_changed = changed_units(changes, base, src.base, theirs, src.theirs, |c| {
        c.theirs.index
    });
    // Only an added unit can be the lost one renamed: a unit the side kept
    // under its own name (with new leading blank lines, say) is not. It
    // must also hold one of the lost unit's own lines, one no other base
    // unit has: lines every function shares (`return x;`, the header's
    // shape) say nothing about where code went, and a new function made of
    // them is not the lost one renamed (bead yonk-h7fy).
    let mut base_lines: HashMap<&str, usize> = HashMap::new();
    for e in base {
        for l in src.base.get(e.span.clone()).unwrap_or("").lines() {
            if let Some(l) = code_line(l) {
                *base_lines.entry(l).or_insert(0) += 1;
            }
        }
    }
    let ours_kept = Kept::new(changes, (base.len(), ours.len()), |c| c.ours.index);
    let theirs_kept = Kept::new(changes, (base.len(), theirs.len()), |c| c.theirs.index);
    // The carriers on one side: those that hold most of the unit, then those
    // that are only a cut-down rename of it, or a rename in its place.
    type Side<'a> = [(usize, &'a str, &'a str, bool)];
    type Units<'a> = (&'a [Entity], &'a Kept);
    let carrying = |side: &Side,
                    (units, kept): Units,
                    (at, unit, name): (usize, &str, &str)|
     -> (Vec<usize>, Vec<usize>) {
        let own = own_lines(unit, name, &base_lines);
        let (mut most, mut cut) = (Vec::new(), Vec::new());
        for &(i, t, n, added) in side {
            let has_own = || t.lines().filter_map(code_line).any(|l| own.contains(&l));
            if carries(t, unit, name) || (added && resembles(t, n, unit, name) && has_own()) {
                most.push(i);
            } else if added
                && (cut_down(t, n, unit, name) && has_own()
                    || kept.in_place(i, at)
                        && renamed_in_place((&base[at], unit), (&units[i], t), has_own))
            {
                cut.push(i);
            }
        }
        (most, cut)
    };
    let is_added = |side: &Side, i: usize| side.iter().any(|&(at, _, _, added)| added && at == i);
    for unit in lost {
        let (o, mut o_cut) = carrying(&ours_changed, (ours, &ours_kept), unit);
        let (t, mut t_cut) = carrying(&theirs_changed, (theirs, &theirs_kept), unit);
        if !o.is_empty() && !t.is_empty() {
            let paired = changes.iter().any(|c| {
                c.ours.index.is_some_and(|i| o.contains(&i))
                    && c.theirs.index.is_some_and(|i| t.contains(&i))
            });
            let new_o = o.iter().filter(|&&i| is_added(&ours_changed, i));
            let new_t = t.iter().filter(|&&i| is_added(&theirs_changed, i));
            let (new_o, new_t): (Vec<_>, Vec<_>) = (new_o.collect(), new_t.collect());
            if !paired && !new_o.is_empty() && !new_t.is_empty() {
                carriers.0.extend(new_o);
                carriers.1.extend(new_t);
            }
            continue;
        }
        // Such a rename only ever adds a conflict: it is too weak a sign
        // that its side kept the unit to cancel the other side's carrier.
        // One function that both sides added is no rename against a delete.
        for c in changes {
            if let (Some(i), Some(j)) = (c.ours.index, c.theirs.index) {
                if o_cut.contains(&i) && t_cut.contains(&j) {
                    o_cut.retain(|&x| x != i);
                    t_cut.retain(|&x| x != j);
                }
            }
        }
        carriers.0.extend(o.into_iter().chain(o_cut));
        carriers.1.extend(t.into_iter().chain(t_cut));
    }
    carriers
}

/// By code line, the changes whose unit on one side has the line more often
/// than in base, and how many times more.
type Gains<'a> = HashMap<&'a str, Vec<(usize, usize)>>;

/// Why the units of a merge may not be trusted (see [`stranded`]).
#[derive(Default)]
struct Doubt {
    /// Taking every unit writes moved lines twice (see [`written_twice`]).
    twice: bool,
    /// Taking every unit may bring back one line that a side deleted.
    line_back: bool,
    /// As `twice`, but for one line: the changes whose units gained it.
    line_twice: HashSet<usize>,
}

/// Units, by index on each side (ours, theirs), that carry code both sides
/// cut out of a base unit they both kept: one side moved it into another
/// unit, the other deleted it. The usual case is a loose statement folded
/// into the unit before it (an anonymous `[...].forEach(...)` after
/// `exports.a = ...`): a unit added in front of it on one side carries it
/// from then on, so the kept unit reads as the same edit on both sides and
/// the carrier as a plain addition, and the merge would silently bring back
/// code the other side deleted (bead yonk-slg.40). The carrier must
/// conflict; git's line merge still wins where it is clean.
///
/// The cut lines are the code lines of the base unit that both sides' copies
/// hold fewer times than base. A side carries them when its other changed
/// units together gained (over their base copies) at least 60% of them, and
/// at least two: the same test as [`body_kept`]. When both sides carry them,
/// both moved them: no conflict here. But if they moved them to different
/// units (each added its own `def` in the middle of one function, which took
/// over the lines below it), taking every unit writes the lines twice, with
/// those that one side deleted: the units can't be trusted then (see
/// [`Doubt`] and [`written_twice`]). So it is for a base unit that
/// neither side kept, such as a field below the new `def` in a class.
fn stranded<'a>(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources<'a>,
) -> (HashSet<usize>, HashSet<usize>, Doubt) {
    let mut carriers = (HashSet::new(), HashSet::new(), Doubt::default());
    let text = |v: usize, i: Option<usize>| -> Option<&'a str> {
        let s = [src.base, src.ours, src.theirs][v];
        s.get(units[v].get(i?)?.span.clone())
    };
    // How often each code line occurs in `src`.
    let counts = |src: &'a str| -> HashMap<&'a str, usize> {
        let mut m = HashMap::new();
        for l in src.lines().filter_map(code_line) {
            *m.entry(l).or_insert(0) += 1;
        }
        m
    };
    let get = |m: &HashMap<&str, usize>, l: &str| m.get(l).copied().unwrap_or(0);
    // The code lines the units of the side `v` hold more often than in base.
    let gained = |v: usize, side: fn(&EntityChange) -> Option<usize>| {
        let mut gains: Gains<'a> = HashMap::new();
        for (at, a) in changes.iter().enumerate() {
            let Some(now) = text(v, side(a)) else {
                continue;
            };
            let was = text(0, a.base).unwrap_or("");
            if now == was {
                continue;
            }
            let was = counts(was);
            for (l, n) in counts(now) {
                let more = n.saturating_sub(get(&was, l));
                if more > 0 {
                    gains.entry(l).or_default().push((at, more));
                }
            }
        }
        gains
    };
    // Counted once for all base units, when the first needs it.
    let mut gains: Option<[Gains; 2]> = None;
    for (this, c) in changes.iter().enumerate() {
        let Some(b) = text(0, c.base) else { continue };
        // A unit both sides lost: one side's carriers are `relocated`'s.
        let (o, t, lost) = match (text(1, c.ours.index), text(2, c.theirs.index)) {
            (Some(o), Some(t)) => (o, t, false),
            (None, None) => ("", "", true),
            _ => continue,
        };
        if b == o || b == t {
            continue;
        }
        // Each cut line with the number of copies both sides lost.
        let (oc, tc) = (counts(o), counts(t));
        let cut: HashMap<&str, usize> = counts(b)
            .into_iter()
            .filter_map(|(l, n)| {
                let lost = n.saturating_sub(get(&oc, l).max(get(&tc, l)));
                (lost > 0).then_some((l, lost))
            })
            .collect();
        let total: usize = cut.values().sum();
        if total == 0 {
            continue;
        }
        // The other changed units of a side that gained cut lines, if
        // together they gained enough of them: each by its change, with the
        // cut lines it gained.
        let carrying = |gains: &Gains<'a>| {
            let mut by: HashMap<usize, HashMap<&str, usize>> = HashMap::new();
            let mut kept = 0;
            for (&l, &n) in &cut {
                let mut gained = 0;
                for &(at, more) in gains.get(l).into_iter().flatten() {
                    if at != this {
                        gained += more;
                        by.entry(at).or_default().insert(l, more);
                    }
                }
                kept += n.min(gained);
            }
            (kept * 5 >= total * 3).then_some(by)
        };
        let [in_ours, in_theirs] = gains
            .get_or_insert_with(|| [gained(1, |a| a.ours.index), gained(2, |a| a.theirs.index)]);
        let units = |by: HashMap<usize, _>, side: fn(&EntityChange) -> Option<usize>| {
            by.into_keys().filter_map(move |at| side(&changes[at]))
        };
        match (carrying(in_ours), carrying(in_theirs)) {
            // One line is little to go by, so no conflict of its own. But git
            // decides on a clean result if only this unit had the line: the
            // other side deleted it.
            (Some(_), None) | (None, Some(_)) if total < 2 => {
                carriers.2.line_back |= cut.keys().all(|l| own_line(l, b, src.base));
            }
            (Some(_), None) | (None, Some(_)) if lost => {}
            (Some(o), None) => carriers.0.extend(units(o, |a| a.ours.index)),
            (None, Some(t)) => carriers.1.extend(units(t, |a| a.theirs.index)),
            (Some(o), Some(t)) if written_twice(&cut, &o, &t, b, src.base) => {
                if total < 2 {
                    carriers
                        .2
                        .line_twice
                        .extend(o.into_keys().chain(t.into_keys()));
                } else {
                    carriers.2.twice = true;
                }
            }
            (Some(_), Some(_)) => {}
            (None, None) => {}
        }
    }
    carriers
}

/// Whether no code of `base` outside its unit `unit` has the code line `l`.
fn own_line(l: &str, unit: &str, base: &str) -> bool {
    let copies = |text: &str| {
        text.lines()
            .filter_map(code_line)
            .filter(|x| *x == l)
            .count()
    };
    copies(base) == copies(unit)
}

/// Whether taking every unit writes most of the lines both sides `cut` out of
/// the base unit `unit` more often than one of the sides has them: a line both
/// moved, but to different units, or one that only one side kept. `ours` and
/// `theirs` hold, by change, the cut lines that change's unit gained. A unit
/// both sides moved the lines to is merged by itself, so it counts once. One of
/// the lines must be the unit's own: those that other base units hold too
/// (`return err`) may be in new code of either side.
fn written_twice(
    cut: &HashMap<&str, usize>,
    ours: &HashMap<usize, HashMap<&str, usize>>,
    theirs: &HashMap<usize, HashMap<&str, usize>>,
    unit: &str,
    base: &str,
) -> bool {
    let gain = |by: &HashMap<usize, HashMap<&str, usize>>, at: usize, l: &str| {
        by.get(&at).and_then(|m| m.get(l)).copied().unwrap_or(0)
    };
    let units: HashSet<usize> = ours.keys().chain(theirs.keys()).copied().collect();
    let mut extra = 0;
    let mut own = false;
    for (&l, &n) in cut {
        let (mut in_ours, mut in_theirs, mut merged) = (0, 0, 0);
        for &at in &units {
            let (o, t) = (gain(ours, at, l), gain(theirs, at, l));
            in_ours += o;
            in_theirs += t;
            merged += o.max(t);
        }
        let more = n.min(merged - in_ours.min(in_theirs));
        extra += more;
        own |= more > 0 && own_line(l, unit, base);
    }
    own && extra * 5 >= cut.values().sum::<usize>() * 3
}

/// The code lines of `unit` after the line defining `name` that no other
/// base unit holds: `base_lines` counts each code line over all base units.
fn own_lines<'a>(unit: &'a str, name: &str, base_lines: &HashMap<&str, usize>) -> Vec<&'a str> {
    let code: Vec<&str> = unit.lines().filter_map(code_line).collect();
    let start = code
        .iter()
        .position(|l| defines(l, name))
        .map_or(0, |i| i + 1);
    let body = &code[start.min(code.len())..];
    body.iter()
        .copied()
        .filter(|l| {
            let here = code.iter().filter(|x| *x == l).count();
            base_lines.get(l).copied().unwrap_or(0) <= here
        })
        .collect()
}

/// A side's units whose text differs from base, by index on that side,
/// with their text, short name and whether base lacks them (added): only
/// those can carry code that moved.
fn changed_units<'a>(
    changes: &[EntityChange],
    base: &[Entity],
    base_src: &str,
    units: &'a [Entity],
    text: &'a str,
    side: fn(&EntityChange) -> Option<usize>,
) -> Vec<(usize, &'a str, &'a str, bool)> {
    changes
        .iter()
        .filter_map(|c| {
            let i = side(c)?;
            let u = units.get(i)?;
            let t = text.get(u.span.clone())?;
            let b = c
                .base
                .and_then(|bi| base_src.get(base.get(bi)?.span.clone()));
            (b != Some(t)).then_some((i, t, short_name(&u.name), c.base.is_none()))
        })
        .collect()
}

/// Whether `line` defines `name`: holds it as a whole word right before
/// `(` (a function or method header) or `=` (a closure bound to it).
fn defines(line: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    line.match_indices(name).any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + name.len()..].trim_start();
        !before.is_some_and(word)
            && (after.starts_with('(') || (after.starts_with('=') && !after.starts_with("==")))
    })
}

/// A trimmed line that holds code: not blank, not only brackets and
/// punctuation.
fn code_line(s: &str) -> Option<&str> {
    let l = s.trim();
    (!l.is_empty() && !l.bytes().all(|b| b"{}()[];,".contains(&b))).then_some(l)
}

/// The last identifier in an entity name (`C.m` gives `m`, `f#2` gives
/// `f`): what its definition's header names.
fn short_name(name: &str) -> &str {
    family(name)
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .find(|s| !s.is_empty())
        .unwrap_or("")
}

/// Whether `line` holds `name` as a whole identifier.
fn mentions(line: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    line.match_indices(name).any(|(i, _)| {
        !line[..i].chars().next_back().is_some_and(ident)
            && !line[i + name.len()..].chars().next().is_some_and(ident)
    })
}

/// Whether `text` holds at least 60% of `unit`'s code lines (trimmed, so
/// re-indenting doesn't hide them; lines of only brackets and punctuation
/// don't count), and its first code line (the definition's header), up to a
/// dropped or added prefix such as `export ` (a function moved into a block
/// can't be exported), or any line defining the same `name` (a method that
/// became a function, a function that became a closure or a method). Code
/// lines before the one defining `name` (a block's opener) don't count.
fn carries(text: &str, unit: &str, name: &str) -> bool {
    let mut have: HashMap<&str, usize> = HashMap::new();
    for l in text.lines().filter_map(code_line) {
        *have.entry(l).or_insert(0) += 1;
    }
    // The header is the line defining `name`: a block's opener (`if X {`)
    // folded in front of it is not the function's code.
    let all: Vec<&str> = unit.lines().filter_map(code_line).collect();
    let start = all.iter().position(|l| defines(l, name)).unwrap_or(0);
    let mut lines = all.into_iter().skip(start);
    let Some(header) = lines.next() else {
        return false;
    };
    let same_header = |l: &str| {
        let (short, long) = if l.len() < header.len() {
            (l, header)
        } else {
            (header, l)
        };
        (long.ends_with(short) && short.len() * 2 >= long.len())
            || (defines(header, name) && defines(l, name))
    };
    if !have.keys().any(|l| same_header(l)) {
        return false;
    }
    let (mut total, mut found) = (1usize, 0usize);
    for l in lines {
        total += 1;
        if let Some(n) = have.get_mut(l).filter(|n| **n > 0) {
            *n -= 1;
            found += 1;
        }
    }
    // A line of the body can look like the header (`return x.get(path)` in
    // `get`), so the header counts only if a line the body didn't use is one.
    // Never pick one of them by the map's order: that differs from run to run.
    if have.iter().any(|(l, n)| *n > 0 && same_header(l)) {
        found += 1;
    }
    found * 5 >= total * 3
}

/// `line` with every whole-word `name` replaced by a NUL placeholder.
fn replace_word(line: &str, name: &str) -> String {
    if name.is_empty() {
        return line.to_owned();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    for (i, _) in line.match_indices(name) {
        let end = i + name.len();
        if i < last
            || line[..i].chars().next_back().is_some_and(word)
            || line[end..].chars().next().is_some_and(word)
        {
            continue;
        }
        out.push_str(&line[last..i]);
        out.push('\0');
        last = end;
    }
    out.push_str(&line[last..]);
    out
}

/// Whether `text`, a unit named `text_name`, is `unit` (named `name`)
/// renamed and edited: with each name replaced by a placeholder, the code
/// lines are at least 60% alike (`2 * LCS / (a + b)`), and so are the body
/// lines after the header on their own, and `unit` has at least three code
/// lines, so a short body that many functions share does not count. The
/// matcher pairs renames from 80% up.
///
/// The header alone is no evidence of a rename: with the name replaced, it
/// is the signature's shape, which many functions share. Counted in, it lets
/// a new one-statement function that ends like the lost one (`return x`)
/// pass for it renamed (2 of 3 lines), so a deletion on both sides next to
/// an unrelated addition conflicted (bead yonk-tg5t).
fn resembles(text: &str, text_name: &str, unit: &str, name: &str) -> bool {
    let Some(a) = nameless_code(unit, name).filter(|a| a.len() >= 3) else {
        return false;
    };
    let Some(b) = nameless_code(text, text_name) else {
        return false;
    };
    let (short, long) = (a.len().min(b.len()), a.len().max(b.len()));
    // 2 * LCS <= 2 * short: too different in length to reach 60%.
    if short * 10 < (short + long) * 3 {
        return false;
    }
    // At least 60% alike: `2 * LCS >= 0.6 * (a + b)`.
    let alike = |a: &[String], b: &[String]| common_lines(a, b) * 20 >= (a.len() + b.len()) * 6;
    // Both start with their header (see `nameless_code`).
    alike(&a, &b) && alike(&a[1..], b.get(1..).unwrap_or(&[]))
}

/// Whether `text`, a unit named `text_name`, is what is left of `unit` (named
/// `name`) after a rename that also deleted most of its body, which is too
/// little for [`resembles`]: the same header but for the name, and more than
/// half of its body lines are the unit's, in the same order.
fn cut_down(text: &str, text_name: &str, unit: &str, name: &str) -> bool {
    let (Some(a), Some(b)) = (nameless_code(unit, name), nameless_code(text, text_name)) else {
        return false;
    };
    a.len() >= 3
        && b.len() < a.len()
        && a[0] == b[0]
        && common_lines(&a[1..], &b[1..]) * 2 > b.len() - 1
}

/// Which base units a side kept: for each of its units, the base unit it is
/// matched with, and for each base unit, whether the side has it.
struct Kept {
    from: Vec<Option<usize>>,
    base: Vec<bool>,
}

impl Kept {
    fn new(
        changes: &[EntityChange],
        (base, side): (usize, usize),
        index: fn(&EntityChange) -> Option<usize>,
    ) -> Kept {
        let mut kept = Kept {
            from: vec![None; side],
            base: vec![false; base],
        };
        for c in changes {
            if let (Some(i), Some(b)) = (index(c), c.base) {
                kept.from[i] = Some(b);
                kept.base[b] = true;
            }
        }
        kept
    }

    /// Whether the side's added unit `i` stands where base unit `at`, which
    /// the side lacks, stood: the side kept no unit between `at` and the kept
    /// unit before `i`, or between `at` and the one after `i`. Without one,
    /// the file's start or end counts.
    fn in_place(&self, i: usize, at: usize) -> bool {
        let gone = |from: usize, to: usize| {
            from <= to && self.base.get(from..to).is_some_and(|b| !b.contains(&true))
        };
        let before = self.from[..i].iter().rev().find_map(|&b| b);
        let after = self.from[i + 1..].iter().find_map(|&b| b);
        gone(before.map_or(0, |b| b + 1), at) || gone(at + 1, after.unwrap_or(self.base.len()))
    }
}

/// Whether `new`, an added unit that stands where the lost unit `old` stood,
/// is `old` renamed, although little else says so (each with its text): one
/// name is the other with words added (`total`, `totalTheirs`), whatever is
/// left of the code, or all of the old body is still there in order, with a
/// line of its own (`has_own`), in a body that grew. Both must be definitions
/// of one kind, in one scope.
///
/// Only for a unit in the same place, where git's line merge sees the other
/// side's delete against this change and conflicts. Elsewhere, a new function
/// named after a deleted one is just new.
fn renamed_in_place(
    old: (&Entity, &str),
    new: (&Entity, &str),
    has_own: impl Fn() -> bool,
) -> bool {
    let ((a, a_text), (b, b_text)) = (old, new);
    let (a_name, b_name) = (short_name(&a.name), short_name(&b.name));
    let scope = |name| family(name).rsplit_once('.').map(|(outer, _)| outer);
    if a.kind != b.kind || scope(&a.name) != scope(&b.name) {
        return false;
    }
    let code = |text, name| {
        nameless_code(text, name).or_else(|| renamed_type::nameless_code(a.kind, text, name))
    };
    let (Some(a), Some(b)) = (code(a_text, a_name), code(b_text, b_name)) else {
        return false;
    };
    extends_name(a_name, b_name)
        || extends_name(b_name, a_name)
        || (a.len() > 1 && common_lines(&a[1..], &b[1..]) == a.len() - 1 && has_own())
}

/// Whether `long` holds all words of the identifier `short`, in order, in any
/// case: `total` and `totalTheirs`, `g_three` and `gO_three`, not `totally`.
fn extends_name(short: &str, long: &str) -> bool {
    let (short, long) = (name_words(short), name_words(long));
    let mut rest = long.iter();
    !short.is_empty() && short.iter().all(|w| rest.any(|l| l == w))
}

/// The words of an identifier in lower case: `get_userID2` is `get`, `user`,
/// `id`, `2`.
fn name_words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut last = '_';
    for c in name.chars() {
        let starts = !last.is_alphanumeric()
            || (c.is_uppercase() && !last.is_uppercase())
            || c.is_numeric() != last.is_numeric();
        if c.is_alphanumeric() {
            if starts {
                words.push(String::new());
            }
            if let Some(w) = words.last_mut() {
                w.extend(c.to_lowercase());
            }
        }
        last = c;
    }
    words
}

/// The code lines of `src`, a unit named `name`, with the name replaced by a
/// placeholder, from the line defining the name on: statements folded in
/// front of a definition are not its code, and a side that deleted the
/// definition keeps them. `None` for a unit with no line defining its name (a
/// run of loose statements), which is not a definition renamed.
fn nameless_code(src: &str, name: &str) -> Option<Vec<String>> {
    let code: Vec<&str> = src.lines().filter_map(code_line).collect();
    let start = code.iter().position(|l| defines(l, name))?;
    let code = code[start..].iter();
    Some(code.map(|l| replace_word(l, name)).collect())
}

/// How many lines `a` and `b` share in order: their longest common
/// subsequence, by dynamic programming over one row.
fn common_lines(a: &[String], b: &[String]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diag = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { diag + 1 } else { up.max(row[j]) };
            diag = up;
        }
    }
    row[b.len()]
}

/// Whether a unit kept base's text, apart from its leading blank lines.
/// Blank lines go to the unit after them, so a unit added, deleted or moved
/// just before this one changes them although this unit's code is the same.
/// Nor does adding or dropping the file's final newline change the code: a
/// delete wins over an edit that did only that (bead yonk-yb2d, express
/// db4448dda88f `examples/big-view/index.js`). Any other edit, even to
/// whitespace, still counts.
fn same_code(side: &str, base: &str) -> bool {
    if side == base {
        return true;
    }
    let (s, b) = (split_blank_prefix(side).1, split_blank_prefix(base).1);
    s == b || final_newline_only(s, b) || final_newline_only(b, s)
}

/// Whether `long` is `short` plus one final line ending (`\n` or `\r\n`),
/// where `short` has none: only the file's final newline differs.
fn final_newline_only(long: &str, short: &str) -> bool {
    !short.ends_with('\n')
        && long
            .strip_suffix('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .is_some_and(|l| l == short)
}

/// The text of unit `idx` in `src`; `Some(None)` if the version lacks it,
/// `None` if the span is out of range.
fn slice<'a>(src: &'a str, units: &[Entity], idx: Option<usize>) -> Option<Option<&'a str>> {
    match idx {
        None => Some(None),
        Some(i) => src.get(units.get(i)?.span.clone()).map(Some),
    }
}

/// Order to emit `changes` in: the matcher's layout, except that a run
/// of units ours lacks (theirs' additions) moves past the ours-only
/// additions right after it, so at a shared anchor ours' additions come
/// first and theirs' second. A unit never moves past one of another scope.
/// A deleted unit whose loose code is written in its place (`placed`, see
/// [`left_behind`]) keeps that place, as a unit ours has. Code of base in a unit
/// only ours has (`returned`, see [`returned::holders`]) is no addition: it goes
/// right after the deleted unit that held it.
fn insertion_order(
    changes: &[EntityChange],
    nested: bool,
    placed: &HashMap<usize, &str>,
    returned: &HashMap<usize, usize>,
) -> Vec<usize> {
    let ours_only = |c: &EntityChange| c.base.is_none() && c.theirs.index.is_none();
    let mut order = Vec::with_capacity(changes.len());
    let mut pending: Vec<usize> = Vec::new();
    for (i, c) in changes.iter().enumerate() {
        let held = returned
            .get(&i)
            .and_then(|h| pending.iter().position(|p| p == h))
            .map(|at| at + 1)
            // Never between a container and its members.
            .filter(|&at| {
                !pending
                    .get(at)
                    .is_some_and(|&p| changes[p].kind == EntityKind::Method)
            });
        if c.ours.index.is_none() && !placed.contains_key(&i) {
            pending.push(i);
        } else if let Some(at) = held {
            order.extend(pending.drain(..at));
            order.push(i);
        } else if ours_only(c)
            && (pending
                .iter()
                .all(|&p| within(scope(c, nested), scope(&changes[p], nested)))
                || continues(changes, i, order.last().copied(), &pending, nested))
        {
            // Only within one scope, or one nested in it (an arm of a
            // method, before a method theirs added after that one, which
            // closes it): never carry a member out of its class.
            order.push(i);
        } else {
            order.append(&mut pending);
            order.push(i);
        }
    }
    order.append(&mut pending);
    order
}

/// Whether ours-only member `c` continues the scope that `last` (the unit
/// emitted before the `pending` units ours lacks) is in or opens, so it goes
/// before them: theirs added a definition after the class (`interface Env`
/// after `Window` in a `declare global` block), whose unit carries the
/// class's closer, while ours added a member at the class's end. Also past a
/// definition ours deleted (the next class), but not past loose code from
/// base, which can be the class's own closer.
fn continues(
    changes: &[EntityChange],
    c: usize,
    last: Option<usize>,
    pending: &[usize],
    nested: bool,
) -> bool {
    let (c, Some(last)) = (&changes[c], last.map(|l| &changes[l])) else {
        return false;
    };
    let s = scope(c, nested);
    !s.is_empty()
        && pending
            .iter()
            .map(|&p| &changes[p])
            .all(|p| p.base.is_none() || p.kind != EntityKind::Interstitial)
        && ((is_container(last.kind) && family(&last.name) == s) || within(scope(last, nested), s))
}

/// Whether scope `inner` is `outer` or nested in it (`C.f` in `C`). The
/// top level ("") holds no other scope here: a class member never moves
/// before a top-level unit.
fn within(inner: &str, outer: &str) -> bool {
    inner == outer
        || (!outer.is_empty()
            && inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.starts_with('.')))
}

/// The length of `span`'s first line (its newline included) when `span`
/// starts right after the unit ending at `prev_end`, in the middle of that
/// unit's last line, and the rest of the line is comments and blanks only
/// (`  # index`, `  // note`, `  /* note */`, `  /* a */ // b`): a trailing
/// comment of that line. `None` otherwise, a block comment that runs on past
/// the line too.
fn trailing_comment(bytes: &[u8], prev_end: usize, span: std::ops::Range<usize>) -> Option<usize> {
    if span.start != prev_end || span.start == 0 || bytes.get(span.start - 1) == Some(&b'\n') {
        return None;
    }
    let text = bytes.get(span)?;
    let len = text
        .iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |n| n + 1);
    let mut line = text[..len].trim_ascii();
    // One-line block comments, then (or else) a line comment: `/* a */ // b`.
    let mut comments = 0;
    while let Some(rest) = line.strip_prefix(b"/*") {
        let at = rest.windows(2).position(|w| w == b"*/")?;
        line = rest[at + 2..].trim_ascii();
        comments += 1;
    }
    let comment = (comments > 0 && line.is_empty())
        || line.starts_with(b"//")
        || (line.starts_with(b"#") && !line.starts_with(b"#[") && !line.starts_with(b"#!"));
    comment.then_some(len)
}

/// Whether a unit of `units` (which tile `src`) starts in the middle of a
/// line: [`push`] would put it on a line of its own, splitting that line.
fn starts_mid_line(units: &[Entity], src: &str) -> bool {
    let bytes = src.as_bytes();
    units.iter().any(|u| {
        !u.span.is_empty() && u.span.start > 0 && bytes.get(u.span.start - 1) != Some(&b'\n')
    })
}

/// Append `piece`, keeping units on separate lines.
fn push(out: &mut Merged, piece: &str) {
    let text = &mut out.text;
    if !piece.is_empty() && !text.is_empty() && !text.ends_with('\n') {
        // A text cut inside a CRLF needs only its other half.
        text.push_str(if text.ends_with('\r') { "\n" } else { out.eol });
    }
    text.push_str(piece);
}

/// The line end [`push`] adds after a unit without one: CRLF when every line
/// end in the three versions is CRLF, else LF.
fn separator(src: Sources) -> &'static str {
    let mut eol = "\n";
    for line in [src.base, src.ours, src.theirs]
        .into_iter()
        .flat_map(|text| text.split_inclusive('\n'))
    {
        if line.ends_with("\r\n") {
            eol = "\r\n";
        } else if line.ends_with('\n') {
            return "\n";
        }
    }
    eol
}

/// Append a conflict block between two units, in `opts`' style and marker
/// size, narrowed to the lines that differ when the sides share some (see
/// [`narrow`]); else between the whole units. Either way, taking one side
/// in every block gives that side's whole unit back.
fn conflict(out: &mut Merged, opts: &line::MergeOptions, base: &str, ours: &str, theirs: &str) {
    match narrow::narrow(opts, base, ours, theirs) {
        Some(m) => {
            push(out, &m.text);
            out.conflicts += m.conflicts;
        }
        None => {
            whole_conflict(&mut out.text, opts, base, ours, theirs);
            out.conflicts += 1;
        }
    }
}

/// Append one conflict block between whole texts, in `opts`' style and
/// marker size. The `|||||||` section (diff3 and zdiff3) holds the base
/// text, empty when the unit is new.
pub(crate) fn whole_conflict(
    text: &mut String,
    opts: &line::MergeOptions,
    base: &str,
    ours: &str,
    theirs: &str,
) {
    let labels = Labels::default();
    // As `line`'s renderer: 0 means the default, huge sizes are capped.
    let size = match opts.marker_size {
        0 => line::DEFAULT_MARKER_SIZE,
        n => n.min(line::MAX_MARKER_SIZE),
    };
    let marker = |text: &mut String, ch: char, label: &str| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        (0..size).for_each(|_| text.push(ch));
        if !label.is_empty() {
            text.push(' ');
            text.push_str(label);
        }
        text.push('\n');
    };
    marker(text, '<', &labels.ours);
    text.push_str(ours);
    if opts.style != line::ConflictStyle::Merge {
        marker(text, '|', &labels.base);
        text.push_str(base);
    }
    marker(text, '=', "");
    text.push_str(theirs);
    marker(text, '>', &labels.theirs);
}

mod header;

mod added_below;
mod array_fields;
mod beside_statement; // bead yonk-cw5k9.2
mod both_added_statements; // bead yonk-bmcju
mod changed_places;
mod comments;
pub(crate) use comments::COMMENT;
mod decorators;
mod deleted_parent; // bead yonk-89pk
mod deleted_statement;
mod detached_comments;
mod doubled_bindings_ecma; // bead yonk-t1d6n
mod doubled_csharp;
mod doubled_decls_go; // bead yonk-t1d6n
mod doubled_definitions; // bead yonk-cw5k9
pub(crate) mod doubled_members_csharp;
mod doubled_members_ecma; // bead yonk-t1d6n
pub(crate) use doubled_members_ecma::known_member_name;
mod doubled_members_java; // bead yonk-t1d6n
mod doubled_members_python; // bead yonk-t1d6n
mod doubled_members_rust; // bead yonk-t1d6n
mod doubled_methods;
mod either_way;
mod enum_starts_rust;
pub(crate) mod git_text;
mod go_const_repeats;
mod go_interface_methods; // bead yonk-iwa9h
mod go_list_items; // bead yonk-cw5k9.66
mod go_map_keys; // bead yonk-ww9aa
mod go_renamed_members; // bead yonk-9wcb3
mod go_struct_fields; // bead yonk-jdlih
mod go_wire_set; // bead yonk-cw5k9.66
mod groups;
mod hidden_members_csharp;
mod import_edits; // bead yonk-cw5k9.2
mod kept_order;
mod keyed_list_items; // bead yonk-cw5k9.39
mod keyword_args_python; // bead yonk-cw5k9.42
mod left_behind;
mod left_lines;
mod line_endings; // bead yonk-cw5k9.2
pub(crate) mod lines_kept;
mod list_append; // bead yonk-slg.24
mod list_removals; // bead yonk-cw5k9.2
mod local_cases; // bead yonk-dmeoz
mod local_cases_csharp;
mod local_cases_go; // bead yonk-dmeoz
mod local_cases_java; // bead yonk-dmeoz
mod local_cases_python; // bead yonk-dmeoz
mod local_cases_rust; // bead yonk-dmeoz
mod local_literal; // bead yonk-a1pyn
mod localized; // bead yonk-pbxqb
mod lost_using_csharp;
mod misplaced_edit;
mod moved;
mod moved_copies;
mod moved_in_body; // bead yonk-cw5k9.45
mod moved_scope;
mod name_list_items; // bead yonk-cw5k9.41
mod narrow; // bead yonk-h5zr
mod nested_enums;
mod object_keys; // bead yonk-slg.23
mod only_code;
mod ours_first;
mod outdated_argument;
mod passed_over;
mod realigned_literal; // bead yonk-cw5k9.2
mod reflowed; // bead yonk-cw5k9.2
mod reindent;
mod renamed_beside; // bead yonk-cw5k9.43
mod renamed_edit;
mod renamed_lines;
pub(crate) mod renamed_member;
mod renamed_override;
mod renamed_statement;
mod renamed_type;
mod repeated_places;
mod returned;
mod revived_comment;
mod rewrapped_enums;
mod same_edit; // bead yonk-cw5k9.2
mod same_statement; // bead yonk-ba6r
mod shared_line;
mod slid_insert; // bead yonk-hcqwp
mod sorted_mods; // bead yonk-u9f45
mod split_end;
mod statements; // bead yonk-he0h
mod strayed_definition;
mod trailing_comment; // bead yonk-cw5k9.37
pub(crate) mod unbound;
mod union_members; // bead yonk-cw5k9.66
mod version; // bead yonk-slg.64
pub(crate) mod version_parts; // bead yonk-d95h
mod whitespace; // bead yonk-4h9e
mod whole_type_csharp;

#[cfg(test)]
mod delete_vs_change;
#[cfg(test)]
mod delete_vs_change_tests;
#[cfg(test)]
mod final_newline_tests; // bead yonk-yb2d

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neighbor_suite_rename() {
        let a = suite(0, &it("m0", 0));
        let b = suite(1, &it("m0", 10));
        neighbor_case(
            "f.ts",
            [
                &format!("{a}{b}"),
                &suite(1, &(it("m0", 10) + "\n" + &it("new200", 200))),
                &format!("{}{b}", a.replace("C0", "Renamed")),
            ],
            false,
        );
    }

    #[test]
    fn neighbor_duplicate_fallback() {
        // Adding a second z forces the ambiguous-name fallback even though
        // the two classes themselves are unambiguous.
        let a = "class A {\n  a() {\n    return 0;\n  }\n}\n\n";
        let c = "class C {\n  f() {\n    return 1;\n  }\n}\n\n";
        let z = "function z() {}\n";
        let base = format!("{a}{c}{z}");
        let d = a.replace("return 0", "return 10") + z;
        let k = base.replace(
            "return 1;\n  }",
            "return 1;\n  }\n\n  g() {\n    return 2;\n  }",
        ) + z;
        for (o, t) in [(&d, &k), (&k, &d)] {
            let raw = line_only(&base, o, t);
            assert!(
                raw.is_clean() && raw.text.contains("g()") && !raw.text.contains("class C"),
                "{raw:?}"
            );
            let r = run("f.ts", &base, o, t);
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::Ambiguous),
                "{r:?}"
            );
            assert!(
                r.refused_clean && r.line_conflicts == Some(0) && r.outcome.conflicts() > 0,
                "{r:?}"
            );
        }
    }

    #[test]
    fn neighbor_edited_member_duplicate_fallback() {
        // The deleted class's method changes rather than gains a member, and
        // a second `z` forces the ambiguous-name fallback.
        let class = |n: u8| {
            format!("class C{n} {{\n  m0() {{\n    const v0 = 0;\n    return x;\n  }}\n}}\n\n")
        };
        let (c0, c1) = (class(0), class(1));
        let tail = "function last() {}\n\nfunction z() {}\n";
        let base = format!("{c0}{c1}{tail}");
        let new = "return x;\n  }\n\n  new200() {\n    return 2;\n  }\n}";
        let deleter = format!("{}{tail}", c1.replace("return x;\n  }\n}", new));
        let inserted = c0.replace("    return", "    const v102 = 102;\n    return");
        let replaced = c0.replace("const v0 = 0;", "const v102 = 102;");
        for edited in [inserted, replaced] {
            let keeper = format!("{edited}{c1}{tail}");
            let z = "\nfunction z() {}\n";
            // Either side may be the one adding the duplicate.
            for (d, k) in [
                (deleter.clone(), format!("{keeper}{z}")),
                (format!("{deleter}{z}"), keeper.clone()),
            ] {
                for (o, t) in [(&d, &k), (&k, &d)] {
                    let r = run("f.ts", &base, o, t);
                    assert_eq!(
                        r.strategy,
                        MergeStrategy::Line(FallbackReason::Ambiguous),
                        "{r:?}"
                    );
                    assert!(r.outcome.conflicts() > 0, "{r:?}");
                }
            }
        }
    }

    #[test]
    fn neighbor_edited_member_identical_addition() {
        // The deleter's new member has the deleted one's body, so it looks
        // moved there, but git puts the keeper's edit in the neighbour.
        for suite in [true, false] {
            let member = |n: &str| {
                let head = if suite {
                    format!("it('{n}', function () {{")
                } else {
                    format!("{n}() {{")
                };
                let end = if suite { "});" } else { "}" };
                format!("  {head}\n    const v0 = 0;\n    return x;\n  {end}\n")
            };
            let wrap = |n: u8, body: String| {
                if suite {
                    format!("describe('C{n}', function () {{\n{body}}});\n\n")
                } else {
                    format!("class C{n} {{\n{body}}}\n\n")
                }
            };
            let (c0, c1) = (wrap(0, member("m0")), wrap(1, member("m0")));
            let tail = "function last() {}\n";
            let base = format!("{c0}{c1}{tail}");
            let d = format!("{}{tail}", wrap(1, member("m0") + &member("new200")));
            let edited = c0.replace("    return", "    const v102 = 102;\n    return");
            let k = format!("{edited}{c1}{tail}");
            for (o, t) in [(&d, &k), (&k, &d)] {
                let r = run("f.ts", &base, o, t);
                assert!(r.outcome.conflicts() > 0, "{r:?}");
            }
        }
    }

    /// The statements of a test body, one per line, at `pad`.
    fn lines(pad: &str, body: &[&str]) -> String {
        body.iter().map(|l| format!("{pad}{l}\n")).collect()
    }
    const BODY: [&str; 2] = ["const v0 = 0;", "return x;"];
    const EDITED: [&str; 3] = ["const v0 = 0;", "const v102 = 102;", "return x;"];
    fn case(name: &str, body: &[&str]) -> String {
        format!(
            "  it('{name}', function () {{\n{}  }});\n",
            lines("    ", body)
        )
    }
    fn method(name: &str, body: &[&str]) -> String {
        format!("  {name}() {{\n{}  }}\n", lines("    ", body))
    }
    fn class_of(n: u8, members: &str) -> String {
        format!("class C{n} {{\n{members}}}\n\n")
    }

    /// Git's line merge takes `graft` into a clean result; ours must not,
    /// in either side order.
    fn assert_no_graft(
        path: &str,
        base: &str,
        deleter: &str,
        keeper: &str,
        graft: &str,
    ) -> [MergeReport; 2] {
        [(deleter, keeper), (keeper, deleter)].map(|(o, t)| {
            let raw = line_only(base, o, t);
            assert!(raw.is_clean() && raw.text.contains(graft), "{raw:?}");
            let r = run(path, base, o, t);
            assert!(r.outcome.conflicts() > 0, "{r:?}");
            r
        })
    }

    const LAST: &str = "function last() {}\n";

    /// Suites `a` and `b`; the deleter drops `b` and edits `a`.
    fn form_base() -> (String, String) {
        let a = |v: &str| {
            format!("describe('a', function () {{\n  it('x', function () {{\n    {v}();\n  }});\n}});\n\n")
        };
        let b = "describe('b', function () {\n  it('p', function () {\n    foo();\n  });\n});\n\n";
        (format!("{}{b}", a("a0")), a("a1"))
    }
    const Y: &str = "  it('y', function () {\n    bar();\n  });\n";
    fn add_y(base: &str, times: usize) -> String {
        base.replace(
            "    foo();\n  });\n",
            &format!("    foo();\n  }});\n{}", format!("\n{Y}").repeat(times)),
        )
    }
    fn z(extra: &str) -> String {
        format!(
            "describe('z', function () {{\n  it('q', function () {{\n    q();\n  }});\n{extra}}});\n\n"
        )
    }
    const EXPIRES: &str = "\n  it('expires', function () {\n    e();\n  });\n";
    const EXTRA: &str = "function extra() {\n  return 1;\n}\n\n";

    fn assert_refused_line(reports: [MergeReport; 2]) {
        for r in reports {
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::Ambiguous),
                "{r:?}"
            );
            assert!(r.refused_clean, "{r:?}");
        }
    }

    #[test]
    fn early_fallback_form_change_in_the_deleted_suite() {
        let (suites, deleted) = form_base();
        assert_refused_line(assert_no_graft(
            "f.spec.ts",
            &format!("{suites}{LAST}"),
            &format!("{deleted}{LAST}"),
            &format!("{}{LAST}", add_y(&suites, 2)),
            "it('y'",
        ));
    }

    #[test]
    fn early_fallback_form_change_elsewhere() {
        let (suites, deleted) = form_base();
        let again = "\n  it('q', function () {\n    r();\n  });\n";
        assert_refused_line(assert_no_graft(
            "f.spec.ts",
            &format!("{suites}{}{LAST}", z("")),
            &format!("{deleted}{}{LAST}", z("")),
            &format!("{}{}{LAST}", add_y(&suites, 1), z(again)),
            "it('y'",
        ));
    }

    #[test]
    fn early_fallback_unresolvable_rivals() {
        let (suites, deleted) = form_base();
        assert_refused_line(assert_no_graft(
            "f.spec.ts",
            &format!("{suites}{}{LAST}", z("")),
            &format!("{deleted}{}{LAST}", z(EXPIRES)),
            &format!("{}{}{EXTRA}{LAST}", add_y(&suites, 1), z(EXPIRES)),
            "it('y'",
        ));
    }

    // Suites both sides added, for the tests of bead yonk-vy5v6.
    const SHARED_BASE: &str = "import { make } from './make';\n\ndescribe('make', () => {\n  test('starts empty', () => {\n    expect(make().size).toBe(0);\n  });\n\n  test('grows on push', () => {\n    expect(make('a').size).toBe(1);\n  });\n});\n";
    const SHARED_X: &str = "\ndescribe('Draining', () => {\n  test('returns pending items', () => {\n    expect(make('a').drain()).toBe('a');\n  });\n\n  const helper = 1;\n\n  test('leaves nothing behind', () => {\n    expect(make(helper).left).toBe(0);\n  });\n});\n";
    const SHARED_Y: &str = "\ndescribe('Priorities', () => {\n  test('serves urgent first', () => {\n    expect(make('b').shift()).toBe('b');\n  });\n\n  test('keeps insertion order', () => {\n    expect(make('c').shift()).toBe('c');\n  });\n});\n";
    const SHARED_Z: &str = "\ndescribe('Capacity', () => {\n  test('rejects over the limit', () => {\n    expect(make('d').push('e')).toBe(false);\n  });\n\n  test('accepts after shifting', () => {\n    expect(make('f').push('g')).toBe(true);\n  });\n});\n";

    #[test]
    fn shared_suites_are_not_their_own_rivals() {
        let two = format!("{SHARED_BASE}{SHARED_X}{SHARED_Y}");
        for three in [
            format!("{two}{SHARED_Z}"),
            format!("{SHARED_BASE}{SHARED_X}{SHARED_Z}{SHARED_Y}"),
            format!("{SHARED_BASE}{SHARED_Z}{SHARED_X}{SHARED_Y}"),
        ] {
            for crlf in [false, true] {
                let eol = |s: &str| match crlf {
                    true => s.replace('\n', "\r\n"),
                    false => s.to_owned(),
                };
                let (base, two, three) = (eol(SHARED_BASE), eol(&two), eol(&three));
                for (ours, theirs) in [(&two, &three), (&three, &two)] {
                    let r = run("f.test.ts", &base, ours, theirs);
                    assert_eq!(r.strategy, MergeStrategy::Entity);
                    let MergeOutcome::Clean(merged) = r.outcome else {
                        panic!("expected a clean merge")
                    };
                    assert_eq!(merged, three);
                    for title in ["make", "Draining", "Priorities", "Capacity"] {
                        let header = format!("describe('{title}'");
                        assert_eq!(merged.matches(&header).count(), 1, "{merged}");
                    }
                    if crlf {
                        assert!(!merged.replace("\r\n", "").contains('\n'));
                    }
                }
            }
        }
    }

    #[test]
    fn shared_suites_that_differ_still_conflict() {
        let edit = |s: &str, from: &str, to: &str| {
            assert!(s.contains(from), "{from}");
            s.replace(from, to)
        };
        let two = format!("{SHARED_BASE}{SHARED_X}{SHARED_Y}");
        let three = format!("{two}{SHARED_Z}");
        let other_z = "\ndescribe('Capacity', () => {\n  test('drops the oldest over the limit', () => {\n    expect(make('h').shift()).toBe('i');\n  });\n\n  test('reports its size', () => {\n    expect(make('j').max).toBe(3);\n  });\n});\n";
        let rival = |title: &str, body: &str| {
            let case = format!("\n  test('{title}', () => {{\n    {body}\n  }});\n}});\n");
            let base = SHARED_BASE.strip_suffix("});\n").unwrap();
            format!("{base}{case}{SHARED_X}")
        };
        for (what, a, b) in [
            (
                "a test body differs",
                edit(&two, "toBe('a')", "toBe('z')"),
                three.clone(),
            ),
            (
                "a line between the tests differs",
                edit(&two, "helper = 1", "helper = 2"),
                three.clone(),
            ),
            (
                "third suites of one title",
                three.clone(),
                format!("{two}{other_z}"),
            ),
            (
                "opposite orders",
                two.clone(),
                format!("{SHARED_BASE}{SHARED_Y}{SHARED_X}"),
            ),
            (
                "rival cases in the base suite",
                rival(
                    "should set maxAge when passed",
                    "expect(make('k').age).toBe(1);",
                ),
                rival("should ignore maxAge", "expect(make('k').age).toBe(0);"),
            ),
        ] {
            for (ours, theirs) in [(&a, &b), (&b, &a)] {
                let r = run("f.test.ts", SHARED_BASE, ours, theirs);
                assert!(
                    matches!(r.outcome, MergeOutcome::Conflict { .. }),
                    "{what}: {:?}",
                    r.outcome
                );
            }
        }
    }

    #[test]
    fn graft_into_an_edited_definition() {
        let c = |n, body: &[&str]| class_of(n, &method("m0", body));
        let tail = LAST;
        let base = format!("{}{}{tail}", c(0, &BODY), c(1, &BODY));
        let keeper = format!("{}{}{tail}", c(0, &EDITED), c(1, &BODY));
        for edited in [
            ["const v0 = 0;", "return x;", "// t"],
            ["const w = 1;", "const v0 = 0;", "return x;"],
        ] {
            let members = method("m0", &edited) + "\n" + &method("new200", &BODY);
            let deleter = format!("{}{tail}", class_of(1, &members));
            assert_no_graft("f.ts", &base, &deleter, &keeper, "v102");
        }
    }

    // Loose code before the first member belongs to the header's own code,
    // which `entity_caught` already expects intact.
    #[test]
    fn graft_into_a_class_header() {
        let tail = LAST;
        let c0 = |body: &[&str]| {
            format!(
                "describe('C0', function () {{\n{}}});\n\n",
                case("m0", body)
            )
        };
        let hook = "  beforeEach(function () {\n    const v0 = 0;\n    return x;\n  });\n";
        let p = "  it('p', function () {\n    p();\n  });\n";
        let c1 = |extra: &str| format!("describe('C1', function () {{\n{hook}{extra}\n{p}}});\n\n");
        assert_no_graft(
            "f.spec.ts",
            &format!("{}{}{tail}", c0(&BODY), c1("")),
            &format!("{}{tail}", c1(&format!("\n{}", case("new200", &BODY)))),
            &format!("{}{}{tail}", c0(&EDITED), c1("")),
            "v102",
        );
    }

    #[test]
    fn graft_into_a_python_class_header() {
        let body = ["v0 = 0", "v1 = 1", "return x"];
        let edited = ["v0 = 0", "v102 = 102", "v1 = 1", "return x"];
        let def = |name: &str, body: &[&str]| {
            format!("    def {name}(self):\n{}", lines("        ", body))
        };
        let c0 = |b: &[&str]| format!("class C0:\n{}\n\n", def("m0", b));
        let block = "    if FLAG:\n        v0 = 0\n        v1 = 1\n        return x\n";
        let c1 = |extra: &str| format!("class C1:\n{block}{extra}\n{}\n\n", def("p", &["pass"]));
        let tail = "def last(): pass\n";
        assert_no_graft(
            "f.py",
            &format!("{}{}{tail}", c0(&body), c1("")),
            &format!("{}{tail}", c1(&format!("\n{}", def("new200", &body)))),
            &format!("{}{}{tail}", c0(&edited), c1("")),
            "v102",
        );
    }

    #[test]
    fn graft_into_loose_code_after_a_member() {
        let m0 = case("m0", &BODY);
        let c0 = |body: &[&str]| {
            format!(
                "describe('C0', function () {{\n{}}});\n\n",
                case("m0", body)
            )
        };
        let hook = "  beforeEach(function () {\n    const v0 = 0;\n    return x;\n  });\n";
        let c1 =
            |extra: &str| format!("describe('C1', function () {{\n{m0}{extra}\n{hook}}});\n\n");
        assert_no_graft(
            "f.spec.ts",
            &format!("{}{}{LAST}", c1(""), c0(&BODY)),
            &format!("{}{LAST}", c1(&format!("\n{}", case("new200", &BODY)))),
            &format!("{}{}{LAST}", c1(""), c0(&EDITED)),
            "v102",
        );
    }

    #[test]
    fn graft_into_loose_python_code_after_a_member() {
        let body = ["v0 = 0", "v1 = 1", "return x"];
        let edited = ["v0 = 0", "v102 = 102", "v1 = 1", "return x"];
        let def = |name: &str, body: &[&str]| {
            format!("    def {name}(self):\n{}", lines("        ", body))
        };
        let block = "    if FLAG:\n        v0 = 0\n        v1 = 1\n        return x\n";
        let c1 = |extra: &str| format!("class C1:\n{}{extra}\n{block}\n\n", def("p", &["pass"]));
        let c0 = |b: &[&str]| format!("class C0:\n{}\n\n", def("m0", b));
        let tail = "def last(): pass\n";
        assert_no_graft(
            "f.py",
            &format!("{}{}{tail}", c1(""), c0(&body)),
            &format!("{}{tail}", c1(&format!("\n{}", def("new200", &body)))),
            &format!("{}{}{tail}", c1(""), c0(&edited)),
            "v102",
        );
    }

    /// Correct merges next to the fallbacks above stay clean.
    #[test]
    fn early_fallbacks_and_graft_checks_keep_good_merges_clean() {
        let a = |v: &str, w: &str| {
            format!("describe('a', function () {{\n  it('x', function () {{\n    {v}();\n  }});\n\n  it('m', function () {{\n    m();\n  }});\n\n  it('n', function () {{\n    {w}();\n  }});\n}});\n\n")
        };
        let dup = "\n  it('q', function () {\n    r();\n  });\n";
        let q = z("");
        let nested = |v: &str, extra: &str, w: &str| {
            format!("describe('o', function () {{\n  describe('i', function () {{\n    it('q', function () {{\n      {w}();\n    }});\n{extra}  }});\n\n  it('x', function () {{\n    {v}();\n  }});\n}});\n\n{LAST}")
        };
        let cases = [
            // A case added twice in one suite, another suite edited.
            (
                format!("{}{q}{LAST}", a("a0", "n0")),
                format!("{}{}{LAST}", a("a0", "n0"), z(dup)),
                format!("{}{q}{LAST}", a("a1", "n0")),
            ),
            // ... and in the suite the other side edits.
            (
                format!("{}{LAST}", a("a0", "n0")),
                format!(
                    "{}{LAST}",
                    a("a0", "n0").replace(
                        "    n0();\n  });\n",
                        "    n0();\n  });\n\n  it('n', function () {\n    r();\n  });\n"
                    )
                ),
                format!("{}{LAST}", a("a1", "n0")),
            ),
            // A suite that changes form, edited by the other side elsewhere
            // or in the same suite.
            (
                format!("{}{q}{LAST}", a("a0", "n0")),
                format!("{}{}{LAST}", a("a0", "n0"), z(dup)),
                format!("{}{}{LAST}", a("a0", "n0"), q.replace("q();", "q1();")),
            ),
            // ... with a hook after its last case.
            (
                format!("{}{q}{LAST}", a("a0", "n0")),
                format!(
                    "{}{}{LAST}",
                    a("a0", "n0"),
                    z(&format!("{dup}\n  after(done);\n"))
                ),
                format!("{}{q}{LAST}", a("a1", "n0")),
            ),
            // ... nested in another suite.
            (
                nested("a0", "", "q"),
                nested(
                    "a0",
                    "\n    it('q', function () {\n      r();\n    });\n",
                    "q",
                ),
                nested("a1", "", "q"),
            ),
            // A renamed suite with an edited member.
            (
                format!("{}{q}{LAST}", a("a0", "n0")),
                format!("{}{q}{LAST}", a("a0", "n0").replace("'a'", "'b'")),
                format!("{}{q}{LAST}", a("a1", "n0")),
            ),
            // Rivals that don't resolve, no suite deleted.
            (
                format!("{}{q}{LAST}", a("a0", "n0")),
                format!("{}{}{LAST}", a("a0", "n0"), z(EXPIRES)),
                format!("{}{}{EXTRA}{LAST}", a("a1", "n0"), z(EXPIRES)),
            ),
        ];
        for (base, one, two) in &cases {
            for (o, t) in [(one, two), (two, one)] {
                let r = run("f.spec.ts", base, o, t);
                assert_eq!(r.outcome.conflicts(), 0, "{base}\n{o}\n{t}\n{r:?}");
            }
        }
    }

    fn neighbor_case(path: &str, files: [&str; 3], entity: bool) {
        let py = path == "f.py";
        let [b, d, k] = files.map(|s| {
            if py {
                format!("def first(): pass\n\n\n{s}def last(): pass\n")
            } else {
                format!("function first() {{}}\n\n{s}function last() {{}}\n")
            }
        });
        for (o, t) in [(&d, &k), (&k, &d)] {
            let r = run(path, &b, o, t);
            assert!(r.outcome.conflicts() > 0, "{r:?}");
            if entity {
                assert_eq!(r.strategy, MergeStrategy::Entity, "{r:?}");
            }
            let picks = line_picks(r.outcome.text(), 0).unwrap();
            for (side, want) in picks.into_iter().zip([o, t]) {
                if want == &d && d.contains("v200 =") {
                    assert!(side.contains("v200 ="));
                }
                assert!(
                    parse_entities(
                        if py {
                            Language::Python
                        } else {
                            Language::TypeScript
                        },
                        &side
                    )
                    .is_ok(),
                    "{side}"
                );
                for token in [
                    "stop(v999)",
                    "new100",
                    "v0 =",
                    "v10 =",
                    "extends Base",
                    "Renamed",
                ] {
                    assert_eq!(
                        side.contains(token),
                        want.contains(token),
                        "{token}: {side}"
                    );
                }
            }
        }
    }
    fn suite(n: u8, body: &str) -> String {
        format!("describe('C{n}', function () {{\n{body}}});\n\n")
    }
    fn it(name: &str, v: u16) -> String {
        format!("  it('{name}', function () {{\n    const v{v} = {v};\n    return x;\n  }});\n")
    }
    fn inner(v: u8) -> String {
        format!("  describe('m0', function () {{\n    it('inner', function () {{\n      const v{v} = {v};\n      return x;\n    }});\n  }});\n")
    }
    #[test]
    fn neighbor_middle_suite() {
        let a = suite(0, &it("m0", 0));
        let b = inner(10);
        let c = suite(2, &it("m0", 20));
        for extra in ["  stop(v999);\n".into(), format!("\n{}", it("new100", 100))] {
            neighbor_case(
                "f.ts",
                [
                    format!("{a}{}{c}", suite(1, &b)),
                    a.replace("    return", "    const v201 = 201;\n    return") + &c,
                    format!("{a}{}{c}", suite(1, &format!("{b}{extra}"))),
                ]
                .each_ref()
                .map(String::as_str),
                true,
            );
        }
    }
    #[test]
    fn neighbor_first_suite() {
        let a = inner(0) + "\n" + &it("m1", 1);
        let b = suite(1, &inner(10));
        neighbor_case(
            "f.ts",
            [
                &(suite(0, &a) + &b),
                &suite(1, &(inner(10) + "\n" + &it("new200", 200))),
                &(suite(0, &(a + "  stop(v999);\n")) + &b),
            ],
            true,
        );
    }
    fn class(n: u8, v: u8, extra: &str) -> String {
        format!(
            "class C{n} {{\n  m0() {{\n    const v{v} = {v};\n    return x;\n  }}\n{extra}}}\n\n"
        )
    }
    const NEW: &str = "\n  new200() {\n    const v200 = 200;\n    return x;\n  }\n";
    #[test]
    fn neighbor_header() {
        let b = class(0, 0, "") + &class(1, 10, "");
        neighbor_case(
            "f.ts",
            [&b, &class(1, 10, NEW), &b.replace("C0", "C0 extends Base")],
            true,
        );
    }
    #[test]
    fn neighbor_rename() {
        let b = class(0, 0, "") + &class(1, 10, "");
        neighbor_case(
            "f.ts",
            [&b, &class(0, 0, NEW), &b.replace("C1", "Renamed")],
            false,
        );
    }
    #[test]
    fn neighbor_possible_move() {
        for path in ["f.ts", "f.py", "f.spec.ts"] {
            let render = |n, ms: &[(&str, u16)]| {
                let body = ms
                    .iter()
                    .map(|&(name, v)| match path {
                        "f.py" => {
                            format!("    def {name}(self):\n        v{v} = {v}\n        return x\n")
                        }
                        "f.ts" => {
                            format!("  {name}() {{\n    const v{v} = {v};\n    return x;\n  }}\n")
                        }
                        _ => it(name, v),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                match path {
                    "f.py" => format!("class C{n}:\n{body}\n\n"),
                    "f.ts" => format!("class C{n} {{\n{body}}}\n\n"),
                    _ => suite(n, &body),
                }
            };
            let a = render(0, &[("m0", 0)]);
            neighbor_case(
                path,
                [
                    &(a.clone() + &render(1, &[("m10", 10), ("m11", 11)])),
                    &render(0, &[("m0", 0), ("new200", 200)]),
                    &(a + &render(1, &[("m11", 11)])),
                ],
                false,
            );
        }
    }
    fn m(base: &str, ours: &str, theirs: &str) -> Result<MergeOutcome, MergeError> {
        merge_files(
            Path::new("f.py"),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
    }

    fn run(path: &str, base: &str, ours: &str, theirs: &str) -> MergeReport {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("merge_files_report never errors")
    }

    fn line_only(base: &str, ours: &str, theirs: &str) -> line::LineMerge {
        line::merge_lines(base, ours, theirs, &Labels::default())
    }

    const VERSION: &str = "MAJOR_VERSION = 1\nMINOR_VERSION = 0\nPATCH_VERSION = 0\n";

    fn assert_version_conflict(base: &str, ours: &str, theirs: &str, strategy: MergeStrategy) {
        assert!(line_only(base, ours, theirs).is_clean());
        let r = run("f.py", base, ours, theirs);
        assert_eq!(r.strategy, strategy);
        assert!(r.refused_clean);
        assert_eq!(r.line_conflicts, Some(0));
        let MergeOutcome::Conflict { merged, .. } = r.outcome else {
            panic!("expected version conflict")
        };
        let mut inside = false;
        for line in merged.lines() {
            if line.starts_with("<<<<<<<") {
                inside = true;
            }
            if line.starts_with(">>>>>>>") {
                inside = false;
            }
            if matches!(line, "MAJOR_VERSION = 2" | "PATCH_VERSION = 1") {
                assert!(inside, "{merged}");
            }
        }
        assert!(merged.contains("MAJOR_VERSION = 2") && merged.contains("PATCH_VERSION = 1"));
    }

    #[test]
    fn separated_version_parts() {
        let major = VERSION.replace("= 1", "= 2");
        let patch = VERSION.replace("PATCH_VERSION = 0", "PATCH_VERSION = 1");
        for (o, t) in [(&major, &patch), (&patch, &major)] {
            assert_version_conflict(VERSION, o, t, MergeStrategy::Entity);
        }
        assert_version_conflict(
            VERSION,
            &format!("def extra(): pass\n\n{major}"),
            &patch,
            MergeStrategy::Entity,
        );
        assert_version_conflict(
            &format!("{VERSION}\n\n# old\n"),
            &format!("{major}\n\n# new\n"),
            &format!("{patch}\n\n# old\n"),
            MergeStrategy::Entity,
        );
    }

    #[test]
    fn separated_version_fallback() {
        let dup = "def dup(): pass\ndef dup(): pass\n";
        let moved = "def moved(): pass\n";
        let base = format!("{VERSION}\n{dup}{moved}");
        let ours = format!("{}\n{moved}{dup}", VERSION.replace("= 1", "= 2"));
        let theirs = base.replace("PATCH_VERSION = 0", "PATCH_VERSION = 1");
        assert_version_conflict(
            &base,
            &ours,
            &theirs,
            MergeStrategy::Line(FallbackReason::Ambiguous),
        );
    }

    #[test]
    fn separated_version_clean_cases() {
        let major = VERSION.replace("= 1", "= 2");
        let both = major.replace("PATCH_VERSION = 0", "PATCH_VERSION = 1");
        let commented = VERSION.replace("MINOR", "\n\n# old\n\nMINOR");
        let patch = commented.replace("PATCH_VERSION = 0", "PATCH_VERSION = 1");
        for (base, ours, theirs, want) in [
            (VERSION, major.as_str(), major.as_str(), major.as_str()),
            (VERSION, &both, &major, &both),
            (
                &format!("{VERSION}\n# old\n"),
                &format!("{}\n# old\n", major.replace("= 0", "= 3")),
                &format!("{VERSION}\n# note\n"),
                &format!("{}\n# note\n", major.replace("= 0", "= 3")),
            ),
            (
                "Patch = 0\n\nTimeout = 3\n",
                "Patch = 1\n\nTimeout = 3\n",
                "Patch = 0\n\nTimeout = 4\n",
                "Patch = 1\n\nTimeout = 4\n",
            ),
            (
                &commented,
                &commented.replace("old", "new"),
                &patch,
                &patch.replace("old", "new"),
            ),
        ] {
            assert!(line_only(base, ours, theirs).is_clean());
            assert_eq!(
                run("f.py", base, ours, theirs).outcome,
                MergeOutcome::Clean(want.into())
            );
        }
    }

    /// Bead yonk-9ke3: one side inserts a unit right before another and
    /// changes its blank lines, the other edits that unit's first line. Both
    /// directions merge cleanly to the inserting side's layout and the
    /// editing side's code; a clash in the code still conflicts.
    #[test]
    fn blank_lines_before_an_edited_unit_merge_apart() {
        let dir = crate::test_support::manifest_dir().join("../../tests/fixtures");
        let read = |case: &str, file: &str| {
            std::fs::read_to_string(dir.join(case).join(file)).expect("fixture")
        };
        for (case, ext) in [
            ("js_insert_before_edited_function_blank_lines", "js"),
            ("py_insert_before_edited_function_blank_lines", "py"),
            ("go_insert_before_edited_function_blank_lines", "go"),
            ("js_insert_before_function_both_edit", "js"),
        ] {
            let [base, ours, theirs] =
                ["base", "ours", "theirs"].map(|v| read(case, &format!("{v}.{ext}")));
            let expected = std::fs::read_to_string(dir.join(case).join(format!("expected.{ext}")));
            let path = format!("f.{ext}");
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let r = run(&path, &base, o, t);
                match &expected {
                    Ok(exp) => {
                        assert_eq!(r.outcome, MergeOutcome::Clean(exp.clone()), "{case}");
                        assert_eq!(r.strategy, MergeStrategy::Entity, "{case}");
                    }
                    Err(_) => assert!(r.outcome.conflicts() > 0, "{case}: {r:?}"),
                }
            }
        }
        let cases = [
            // (base, ours, theirs, expected)
            ("\nf(1)\n", "\nf(2)\n", "f(1)\n", Some(("", "f(2)\n"))),
            (
                "\nf(1)\n",
                "\n\nf(1)\n",
                "\nf(2)\n",
                Some(("\n\n", "f(2)\n")),
            ),
            ("\nf(1)\n", "f(2)\n", "f(1)\n", Some(("", "f(2)\n"))),
            // Both changed the code, or the blank lines differently.
            ("\nf(1)\n", "\nf(2)\n", "f(3)\n", None),
            ("\nf(1)\n", "\n\nf(2)\n", "f(1)\n", None),
        ];
        for (b, o, t, want) in cases {
            assert_eq!(blank_lines_only(b, o, t), want, "{b:?} {o:?} {t:?}");
        }
    }

    #[test]
    fn one_side_unchanged_takes_other() {
        assert_eq!(m("a", "a", "b").unwrap(), MergeOutcome::Clean("b".into()));
        assert_eq!(m("a", "b", "a").unwrap(), MergeOutcome::Clean("b".into()));
        assert_eq!(run("f.py", "a", "a", "b").strategy, MergeStrategy::Trivial);
    }

    #[test]
    fn identical_changes_merge() {
        assert_eq!(m("a", "b", "b").unwrap(), MergeOutcome::Clean("b".into()));
    }

    #[test]
    fn divergent_changes_use_line_merge() {
        assert_eq!(
            m("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n").unwrap(),
            MergeOutcome::Clean("A\nb\nC\n".into())
        );
        assert_eq!(
            m("a\n", "b\n", "c\n").unwrap(),
            MergeOutcome::Conflict {
                merged: "<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs\n".into(),
                conflicts: 1
            }
        );
    }

    /// The canonical false conflict: both sides add a different function at
    /// the same spot. Git conflicts; Yonk takes ours' addition, then theirs'.
    struct AddCase {
        path: &'static str,
        base: &'static str,
        ours: &'static str,
        theirs: &'static str,
        want: &'static str,
    }

    const ADD_CASES: &[AddCase] = &[
        AddCase {
            path: "a.ts",
            base: "export function f(): number {\n  return 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n",
            ours: "export function f(): number {\n  return 1;\n}\n\nexport function a(): number {\n  return 10;\n}\n\nexport function g(): number {\n  return 2;\n}\n",
            theirs: "export function f(): number {\n  return 1;\n}\n\nexport function b(): number {\n  return 20;\n}\n\nexport function g(): number {\n  return 2;\n}\n",
            want: "export function f(): number {\n  return 1;\n}\n\nexport function a(): number {\n  return 10;\n}\n\nexport function b(): number {\n  return 20;\n}\n\nexport function g(): number {\n  return 2;\n}\n",
        },
        AddCase {
            path: "a.py",
            base: "import os\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 2\n",
            ours: "import os\n\n\ndef f():\n    return 1\n\n\ndef a():\n    return 10\n\n\ndef g():\n    return 2\n",
            theirs: "import os\n\n\ndef f():\n    return 1\n\n\ndef b():\n    return 20\n\n\ndef g():\n    return 2\n",
            want: "import os\n\n\ndef f():\n    return 1\n\n\ndef a():\n    return 10\n\n\ndef b():\n    return 20\n\n\ndef g():\n    return 2\n",
        },
        AddCase {
            path: "a.go",
            base: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\treturn 2\n}\n",
            ours: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc A() int {\n\treturn 10\n}\n\nfunc G() int {\n\treturn 2\n}\n",
            theirs: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc B() int {\n\treturn 20\n}\n\nfunc G() int {\n\treturn 2\n}\n",
            want: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc A() int {\n\treturn 10\n}\n\nfunc B() int {\n\treturn 20\n}\n\nfunc G() int {\n\treturn 2\n}\n",
        },
        // Both append at the end of the file.
        AddCase {
            path: "a.py",
            base: "def f():\n    return 1\n",
            ours: "def f():\n    return 1\n\n\ndef a():\n    return 10\n",
            theirs: "def f():\n    return 1\n\n\ndef b():\n    return 20\n",
            want: "def f():\n    return 1\n\n\ndef a():\n    return 10\n\n\ndef b():\n    return 20\n",
        },
        // Two new methods in the same class.
        AddCase {
            path: "a.ts",
            base: "class C {\n  x = 1;\n\n  f() {\n    return 1;\n  }\n}\n",
            ours: "class C {\n  x = 1;\n\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n}\n",
            theirs: "class C {\n  x = 1;\n\n  f() {\n    return 1;\n  }\n\n  b() {\n    return 20;\n  }\n}\n",
            want: "class C {\n  x = 1;\n\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n\n  b() {\n    return 20;\n  }\n}\n",
        },
    ];

    #[test]
    fn canonical_false_conflict_merges_cleanly() {
        for c in ADD_CASES {
            assert!(
                !line_only(c.base, c.ours, c.theirs).is_clean(),
                "{}: git would not conflict",
                c.path
            );
            let r = run(c.path, c.base, c.ours, c.theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{}", c.path);
            assert_eq!(r.outcome, MergeOutcome::Clean(c.want.into()), "{}", c.path);
        }
    }

    const PY_BASE: &str = "\
def f(x):
    a = x + 1
    b = a * 2
    c = b - 3
    d = c / 4
    return d


def g(y):
    return y
";

    #[test]
    fn same_function_non_overlapping_lines_merge_cleanly() {
        let ours = PY_BASE.replace("a = x + 1", "a = x + 100");
        let theirs = PY_BASE.replace("d = c / 4", "d = c / 400");
        let r = run("f.py", PY_BASE, &ours, &theirs);
        let want = PY_BASE
            .replace("a = x + 1", "a = x + 100")
            .replace("d = c / 4", "d = c / 400");
        assert_eq!(r.outcome, MergeOutcome::Clean(want));
        // Nothing structural changed and git's merge is clean: git's answer.
        assert_eq!(r.strategy, MergeStrategy::GitIdentical);
    }

    #[test]
    fn same_function_overlapping_lines_conflict_in_that_function() {
        // Both sides change line `b`; theirs also adds a function, so the
        // merge is structural and not just git's answer.
        let ours = PY_BASE.replace("b = a * 2", "b = a * 20");
        let theirs = PY_BASE.replace("b = a * 2", "b = a * 30") + "\n\ndef h():\n    return 3\n";
        let r = run("f.py", PY_BASE, &ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        let MergeOutcome::Conflict { merged, conflicts } = r.outcome else {
            panic!("expected a conflict: {:?}", r.outcome);
        };
        assert_eq!(conflicts, 1);
        let want = PY_BASE.replace(
            "    b = a * 2\n",
            "<<<<<<< ours\n    b = a * 20\n=======\n    b = a * 30\n>>>>>>> theirs\n",
        ) + "\n\ndef h():\n    return 3\n";
        assert_eq!(merged, want);
        // The conflict sits inside f: g and h are outside the markers.
        let end = merged.find(">>>>>>>").unwrap();
        assert!(merged.find("def g").unwrap() > end);
        assert!(merged[..merged.find("<<<<<<<").unwrap()].contains("def f"));
    }

    #[test]
    fn edits_to_adjacent_functions_merge_cleanly() {
        // Git conflicts because the hunks touch; the functions are distinct.
        let base = "def f():\n    return 1\ndef g(x):\n    return 2\n";
        let ours = "def f():\n    return 10\ndef g(x):\n    return 2\n";
        let theirs = "def f():\n    return 1\ndef g(y):\n    return 2\n";
        assert!(!line_only(base, ours, theirs).is_clean());
        let r = run("f.py", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("def f():\n    return 10\ndef g(y):\n    return 2\n".into())
        );
    }

    /// When neither side added, deleted, moved or renamed an entity, the
    /// output matches git byte for byte (`line::merge_lines` is git's
    /// algorithm; also checked against `git merge-file` when git exists).
    #[test]
    fn non_structural_merges_match_git() {
        let cases: &[(&str, String, String)] = &[
            (
                "f.py",
                PY_BASE.replace("a = x + 1", "a = x + 9"),
                PY_BASE.replace("return y", "return -y"),
            ),
            (
                "f.py",
                PY_BASE.replace("a = x + 1", "a = x + 9"),
                PY_BASE.replace("d = c / 4", "d = c // 4"),
            ),
            (
                "f.py",
                PY_BASE.replace("def g(y):", "# comment\ndef g(y):"),
                PY_BASE.replace("return d", "return d  # done"),
            ),
            (
                "f.go",
                "package p\n\nfunc F() int {\n\treturn 7\n}\n".into(),
                "package p\n\n// F returns.\nfunc F() int {\n\treturn 1\n}\n".into(),
            ),
        ];
        for (path, ours, theirs) in cases {
            let base = if path.ends_with(".go") {
                "package p\n\nfunc F() int {\n\treturn 1\n}\n"
            } else {
                PY_BASE
            };
            let r = run(path, base, ours, theirs);
            let lm = line_only(base, ours, theirs);
            assert!(lm.is_clean(), "{path}: {ours}");
            assert_eq!(r.outcome, MergeOutcome::Clean(lm.text.clone()), "{path}");
            assert_eq!(r.strategy, MergeStrategy::GitIdentical, "{path}");
            if let Some(git) = git_merge_file(base, ours, theirs) {
                assert_eq!(r.outcome.text(), git, "{path}: differs from git");
            }
        }
    }

    /// The git-identical shortcut is reported only when it was taken: a
    /// non-structural merge that conflicts in git goes through the entity
    /// merge, and so does any structural change, clean or not.
    #[test]
    fn git_identical_strategy_only_for_the_shortcut() {
        let cases: &[(&str, &str, String, String, MergeStrategy)] = &[
            // Non-structural, git clean: shortcut, in each MVP language.
            (
                "f.py",
                PY_BASE,
                PY_BASE.replace("a = x + 1", "a = x + 9"),
                PY_BASE.replace("return y", "return -y"),
                MergeStrategy::GitIdentical,
            ),
            (
                "f.ts",
                "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 2;\n}\n",
                "function f() {\n  return 10;\n}\n\nfunction g() {\n  return 2;\n}\n".into(),
                "function f() {\n  return 1;\n}\n\nfunction g() {\n  return 20;\n}\n".into(),
                MergeStrategy::GitIdentical,
            ),
            (
                "f.go",
                "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\treturn 2\n}\n",
                "package p\n\nfunc F() int {\n\treturn 10\n}\n\nfunc G() int {\n\treturn 2\n}\n"
                    .into(),
                "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\treturn 20\n}\n"
                    .into(),
                MergeStrategy::GitIdentical,
            ),
            // Non-structural but git conflicts: the entity merge runs.
            (
                "f.py",
                PY_BASE,
                PY_BASE.replace("b = a * 2", "b = a * 20"),
                PY_BASE.replace("b = a * 2", "b = a * 30"),
                MergeStrategy::Entity,
            ),
            // Structural (both sides add a function): the entity merge runs.
            (
                "f.py",
                PY_BASE,
                format!("{PY_BASE}\n\ndef h():\n    return 3\n"),
                format!("{PY_BASE}\n\ndef k():\n    return 4\n"),
                MergeStrategy::Entity,
            ),
        ];
        for (path, base, ours, theirs, want) in cases {
            let r = run(path, base, ours, theirs);
            assert_eq!(r.strategy, *want, "{path}: {ours}");
            if *want == MergeStrategy::GitIdentical {
                let lm = line_only(base, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{path}");
            }
        }
    }

    /// `git merge-file -p` output, or `None` if git can't be run.
    fn git_merge_file(base: &str, ours: &str, theirs: &str) -> Option<String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yonk-merge-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).ok()?;
        for (name, text) in [("b", base), ("o", ours), ("t", theirs)] {
            std::fs::write(dir.join(name), text).ok()?;
        }
        let out = std::process::Command::new("git")
            .current_dir(&dir)
            .args([
                "merge-file",
                "-p",
                "-L",
                "ours",
                "-L",
                "base",
                "-L",
                "theirs",
            ])
            .args(["o", "b", "t"])
            .output();
        std::fs::remove_dir_all(&dir).ok();
        String::from_utf8(out.ok()?.stdout).ok()
    }

    #[test]
    fn added_on_both_sides_with_different_bodies_conflicts() {
        let base = "def f():\n    return 1\n";
        let ours = "def f():\n    return 1\n\n\ndef a():\n    return 10\n";
        let theirs = "def f():\n    return 1\n\n\ndef a():\n    return 20\n";
        let r = run("f.py", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Conflict {
                // Narrowed to the line that differs, as git shows it.
                merged: "def f():\n    return 1\n\n\ndef a():\n<<<<<<< ours\n    return 10\n=======\n    return 20\n>>>>>>> theirs\n".into(),
                conflicts: 1,
            }
        );
        // Identical additions merge to one copy.
        let r = run("f.py", base, ours, ours);
        assert_eq!(r.outcome, MergeOutcome::Clean(ours.into()));
    }

    #[test]
    fn same_name_added_at_different_spots_conflicts() {
        // Git merges this cleanly into a duplicate definition.
        let base = "def f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let ours =
            "def a():\n    return 10\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let theirs =
            "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef a():\n    return 20\n";
        assert!(line_only(base, ours, theirs).is_clean());
        let r = run("f.py", base, ours, theirs);
        assert_eq!(r.outcome.conflicts(), 1, "{}", r.outcome.text());
    }

    /// `absorbed`: the deleting side carries the other side's edit only when
    /// it wrote each inserted hunk's code itself (more often than base has
    /// it). Prometheus e752e733e12b, minimised.
    #[test]
    fn absorbed_needs_every_inserted_hunk_written_by_the_deleter() {
        let core = "func f() {\n\ta := 1\n\treturn a\n}\n";
        let edited = "func f() {\n\ta := 1\n\tstale := a > 0\n\treturn a\n}\n";
        let base = format!("package p\n\n{core}");
        let carried = "package p\n\nfunc g() {\n\ta := 1\n\tstale := a > 0\n\treturn a\n}\n";
        let dropped = "package p\n\nfunc g() {\n\ta := 1\n\treturn a\n}\n";
        let two_hunks = "func f() {\n\tb := 0\n\ta := 1\n\tstale := a > 0\n\treturn a\n}\n";
        let common = "func f() {\n\ta := 1\n\treturn a\n\treturn a\n}\n";
        let deleted_line = "func f() {\n\treturn a\n}\n";
        let elsewhere = "package p\n\nfunc g() {\n\tb := 2\n\tstale := a > 0\n\treturn a\n}\n";
        let whole = "x := 1\n";
        let whole_deleter = "package p\n\nx := 1\n";
        let cases: &[(&str, &str, &str, bool)] = &[
            ("deleter wrote the edit", edited, carried, true),
            ("deleter lacks the edit", edited, dropped, false),
            ("deleter wrote one of two hunks", two_hunks, carried, false),
            ("inserted code already in base", common, carried, false),
            ("edit only deletes lines", deleted_line, carried, false),
            ("no edit at all", core, carried, false),
            // The edited line alone is in the deleter, but in another
            // function, after another line: an unrelated edit (fuzz).
            ("edit line without its context", edited, elsewhere, false),
            // The whole definition changed: no context line to anchor it.
            ("hunk without context", whole, whole_deleter, false),
        ];
        for &(label, edited, deleter, want) in cases {
            assert_eq!(absorbed(core, edited, deleter, &base), want, "{label}");
        }
    }

    /// Fuzz (delete_vs_change, CI run 49003968437), the case that got #422
    /// reverted: ours deletes an if-wrapped `f0` and edits `f1`'s last line
    /// to `return c * 2;`; theirs moves `f0` below `f1` and makes that same
    /// line edit to it. The deleting side holds the edited line, but not
    /// theirs' edit to `f0`: it must conflict, both ways round.
    #[test]
    fn delete_versus_move_and_edit_matching_an_unrelated_edit_conflicts() {
        let dir = crate::test_support::manifest_dir()
            .join("../../tests/fixtures/ts_wrapped_delete_vs_move_edit");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let (base, ours, theirs) = (read("base.ts"), read("ours.ts"), read("theirs.ts"));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let r = run("m.ts", &base, o, t);
            assert!(r.outcome.conflicts() > 0, "{}", r.outcome.text());
        }
    }

    /// Prometheus e752e733e12b: ours split `commitSamples` into
    /// `commitFloats` (and others), carrying theirs' edit to it. Git's line
    /// merge is clean (it equals ours) and so is Yonk's, both ways round.
    #[test]
    fn delete_versus_change_already_carried_by_the_deleter_merges_like_git() {
        let dir =
            crate::test_support::manifest_dir().join("../../tests/fixtures/go_split_carries_edit");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let (base, ours, theirs) = (read("base.go"), read("ours.go"), read("theirs.go"));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let r = run("head.go", &base, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(ours.clone()));
        }
    }

    #[test]
    fn delete_versus_modify_conflicts() {
        let base = "def f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let deleted = "def f():\n    return 1\n";
        let modified = "def f():\n    return 1\n\n\ndef g():\n    return 3\n";
        let r = run("f.py", base, deleted, modified);
        assert_eq!(
            r.outcome,
            MergeOutcome::Conflict {
                merged: "def f():\n    return 1\n<<<<<<< ours\n=======\n\n\ndef g():\n    return 3\n>>>>>>> theirs\n".into(),
                conflicts: 1,
            }
        );
        let r = run("f.py", base, modified, deleted);
        assert_eq!(r.outcome.conflicts(), 1);
        assert!(r
            .outcome
            .text()
            .contains("<<<<<<< ours\n\n\ndef g():\n    return 3\n=======\n>>>>>>> theirs\n"));
    }

    #[test]
    fn delete_next_to_an_addition_merges() {
        // Ours adds `h` before `g`, so `g`'s leading blank line is new in
        // ours; theirs deletes `g`. Not delete-versus-modify (bead yonk-wpj).
        let base = "function f() {\n  return 1;\n}\nfunction g() {\n  return 2;\n}\n";
        let ours = "function f() {\n  return 1;\n}\nfunction h() {\n  return 3;\n}\n\nfunction g() {\n  return 2;\n}\n";
        let theirs = "function f() {\n  return 1;\n}\n";
        let want = "function f() {\n  return 1;\n}\nfunction h() {\n  return 3;\n}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.ts", base, o, t);
            assert_eq!(r.strategy, MergeStrategy::Entity);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.into()));
        }
        // Ours deletes `f`'s neighbour `g`, theirs deletes `k` after it.
        let base = "package p\n\nfunc f() {}\nfunc g() {}\n\nfunc k() {}\n\nfunc z() {}\n";
        let ours = "package p\n\nfunc f() {}\n\nfunc k() {}\n\nfunc z() {}\n";
        let theirs = "package p\n\nfunc f() {}\nfunc g() {}\n\nfunc z() {}\n";
        let want = "package p\n\nfunc f() {}\n\nfunc z() {}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.go", base, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.into()));
        }
        // A code change on top of the blank-line change still conflicts.
        let ours = "function f() {\n  return 1;\n}\nfunction h() {\n  return 3;\n}\n\nfunction g() {\n  return 9;\n}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.ts", base_ts(), o, t);
            assert_eq!(r.outcome.conflicts(), 1, "{}", r.outcome.text());
        }
        // So does a comment added in the blank-line prefix.
        let ours = "function f() {\n  return 1;\n}\n// keep g\nfunction g() {\n  return 2;\n}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.ts", base_ts(), o, t);
            assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
        }
    }

    fn base_ts() -> &'static str {
        "function f() {\n  return 1;\n}\nfunction g() {\n  return 2;\n}\n"
    }

    #[test]
    fn delete_versus_unrelated_change_merges() {
        let base = "def f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let ours = "def f():\n    return 1\n";
        let theirs = "def f():\n    return 100\n\n\ndef g():\n    return 2\n";
        let r = run("f.py", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("def f():\n    return 100\n".into())
        );
    }

    #[test]
    fn rename_and_modify_merge() {
        let base = "function f(x) {\n  const a = x + 1;\n  const b = a * 2;\n  const c = b - 3;\n  return c;\n}\n\nfunction g() {\n  return 0;\n}\n";
        let ours = base.replace("function f(", "function h(");
        let theirs =
            base.replace("return c;", "return c + 1;") + "\nfunction k() {\n  return 9;\n}\n";
        let r = run("f.js", base, &ours, &theirs);
        let want = base
            .replace("function f(", "function h(")
            .replace("return c;", "return c + 1;")
            + "\nfunction k() {\n  return 9;\n}\n";
        assert_eq!(r.outcome, MergeOutcome::Clean(want));
    }

    /// Bead yonk-3qpz: a cancelled parse is its own fallback reason, and it
    /// wins over a syntax error in another version (the cancelled one might
    /// have parsed, so "parse error" would be a guess).
    #[test]
    fn cancelled_parse_is_its_own_fallback_reason() {
        let ok: Result<(), ParseError> = Ok(());
        let syntax = Err(ParseError::Syntax {
            lang: Language::Python,
            offset: 3,
        });
        let cancelled = Err(ParseError::Cancelled(Language::Python));
        let no_tree = Err(ParseError::NoTree(Language::Python));
        let skipped = Err(ParseError::Skipped(Language::Python));
        let table = [
            (
                [ok.clone(), ok.clone(), syntax.clone()],
                FallbackReason::ParseError,
            ),
            (
                [no_tree.clone(), ok.clone(), ok.clone()],
                FallbackReason::ParseError,
            ),
            (
                [ok.clone(), cancelled.clone(), ok.clone()],
                FallbackReason::ParseCancelled,
            ),
            (
                [syntax.clone(), ok.clone(), cancelled.clone()],
                FallbackReason::ParseCancelled,
            ),
            (
                [cancelled.clone(), cancelled.clone(), cancelled.clone()],
                FallbackReason::ParseCancelled,
            ),
            // Bead yonk-hnf5: versions skipped after another failed add
            // nothing; the failure that stopped them decides.
            (
                [syntax.clone(), skipped.clone(), skipped.clone()],
                FallbackReason::ParseError,
            ),
            (
                [ok.clone(), cancelled.clone(), skipped.clone()],
                FallbackReason::ParseCancelled,
            ),
        ];
        for (results, want) in table {
            assert_eq!(parse_failure_reason(&results), want, "{results:?}");
        }
    }

    #[test]
    fn falls_back_to_line_merge() {
        let (b, o, t) = ("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n");
        let r = run("notes.md", b, o, t);
        assert_eq!(
            r.strategy,
            MergeStrategy::Line(FallbackReason::UnsupportedLanguage)
        );
        assert_eq!(r.outcome, MergeOutcome::Clean("A\nb\nC\n".into()));

        let small = MergeOptions {
            max_file_bytes: 4,
            ..MergeOptions::default()
        };
        let r = merge_files_report(Path::new("f.py"), b, o, t, &small).unwrap();
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::TooLarge));
        assert_eq!(r.outcome, MergeOutcome::Clean("A\nb\nC\n".into()));

        // A syntax error on one side: the canonical case would merge, but
        // entity boundaries can't be trusted, so git's answer stands.
        let c = &ADD_CASES[1];
        let broken = c.theirs.replace("def b():", "def b(:");
        let r = run(c.path, c.base, c.ours, &broken);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::ParseError));
        assert_eq!(r.outcome.text(), line_only(c.base, c.ours, &broken).text);
    }

    #[test]
    fn missing_trailing_newline_keeps_units_on_their_own_lines() {
        let base = "def f():\n    return 1";
        let ours = "def f():\n    return 1\n\n\ndef a():\n    return 10";
        let theirs = "def f():\n    return 1\n\n\ndef b():\n    return 20";
        let r = run("f.py", base, ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        let text = r.outcome.text().to_owned();
        assert_eq!(r.outcome.conflicts(), 0, "{text}");
        assert!(text.contains("return 10\n"), "{text}");
        assert!(parse_entities(Language::Python, &text).is_ok(), "{text}");
    }

    #[test]
    fn new_method_stays_in_its_class() {
        // Python: ours adds a top-level function after the class, theirs a
        // method at the end of the class.
        let base = "class C:\n    def f(self):\n        return 1\n\n\ndef g():\n    return 2\n";
        let ours = "class C:\n    def f(self):\n        return 1\n\n\ndef a():\n    return 10\n\n\ndef g():\n    return 2\n";
        let theirs = "class C:\n    def f(self):\n        return 1\n\n    def b(self):\n        return 20\n\n\ndef g():\n    return 2\n";
        let r = run("f.py", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("class C:\n    def f(self):\n        return 1\n\n    def b(self):\n        return 20\n\n\ndef a():\n    return 10\n\n\ndef g():\n    return 2\n".into())
        );
        // TS: ours adds a class after C, theirs a method to C.
        let base = "class C {\n  f() {\n    return 1;\n  }\n}\n";
        let ours = "class C {\n  f() {\n    return 1;\n  }\n}\n\nclass D {\n  m() {\n    return 5;\n  }\n}\n";
        let theirs = "class C {\n  f() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n";
        let r = run("f.ts", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("class C {\n  f() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n\nclass D {\n  m() {\n    return 5;\n  }\n}\n".into())
        );
    }

    /// Both sides add a different method at the end of a class that a
    /// top-level statement follows.
    struct ClassEndCase {
        path: &'static str,
        base: &'static str,
        ours: &'static str,
        theirs: &'static str,
        want: &'static str,
    }

    const CLASS_END_CASES: &[ClassEndCase] = &[
        ClassEndCase {
            path: "c.ts",
            base: "class C {\n  f() {\n    return 1;\n  }\n}\n\nmain();\n",
            ours: "class C {\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n}\n\nmain();\n",
            theirs: "class C {\n  f() {\n    return 1;\n  }\n\n  b() {\n    return 20;\n  }\n}\n\nmain();\n",
            want: "class C {\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n\n  b() {\n    return 20;\n  }\n}\n\nmain();\n",
        },
        // A statement, then a function, after the class.
        ClassEndCase {
            path: "c.js",
            base: "class C {\n  f() {\n    return 1;\n  }\n}\n\nregister(C);\n\nfunction g() {}\n",
            ours: "class C {\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n}\n\nregister(C);\n\nfunction g() {}\n",
            theirs: "class C {\n  f() {\n    return 1;\n  }\n\n  b() {\n    return 20;\n  }\n}\n\nregister(C);\n\nfunction g() {}\n",
            want: "class C {\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n\n  b() {\n    return 20;\n  }\n}\n\nregister(C);\n\nfunction g() {}\n",
        },
        ClassEndCase {
            path: "c.py",
            base: "class C:\n    def f(self):\n        return 1\n\n\nmain()\n",
            ours: "class C:\n    def f(self):\n        return 1\n\n    def a(self):\n        return 10\n\n\nmain()\n",
            theirs: "class C:\n    def f(self):\n        return 1\n\n    def b(self):\n        return 20\n\n\nmain()\n",
            want: "class C:\n    def f(self):\n        return 1\n\n    def a(self):\n        return 10\n\n    def b(self):\n        return 20\n\n\nmain()\n",
        },
        // Python: a statement, then a function, after the class.
        ClassEndCase {
            path: "c.py",
            base: "class C:\n    def f(self):\n        return 1\n\n\nx = C()\n\n\ndef g():\n    return 2\n",
            ours: "class C:\n    def f(self):\n        return 1\n\n    def a(self):\n        return 10\n\n\nx = C()\n\n\ndef g():\n    return 2\n",
            theirs: "class C:\n    def f(self):\n        return 1\n\n    def b(self):\n        return 20\n\n\nx = C()\n\n\ndef g():\n    return 2\n",
            want: "class C:\n    def f(self):\n        return 1\n\n    def a(self):\n        return 10\n\n    def b(self):\n        return 20\n\n\nx = C()\n\n\ndef g():\n    return 2\n",
        },
    ];

    #[test]
    fn methods_added_on_both_sides_before_a_top_level_statement() {
        for c in CLASS_END_CASES {
            let r = run(c.path, c.base, c.ours, c.theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{}", c.path);
            assert_eq!(r.outcome, MergeOutcome::Clean(c.want.into()), "{}", c.path);
            let lang = Language::from_path(Path::new(c.path)).unwrap();
            let ents = parse_entities(lang, c.want).unwrap();
            let names: Vec<&str> = ents.iter().map(|e| e.name.as_str()).collect();
            for m in ["C.a", "C.b"] {
                assert!(names.contains(&m), "{m} not in class C: {names:?}");
            }
            // Mirror image: theirs' method first, still inside the class.
            let r = run(c.path, c.base, c.theirs, c.ours);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{} (mirrored)", c.path);
            let text = r.outcome.text();
            assert_eq!(r.outcome.conflicts(), 0, "{text}");
            let names: Vec<String> = parse_entities(lang, text)
                .unwrap()
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert!(names.iter().any(|n| n == "C.a") && names.iter().any(|n| n == "C.b"));
        }
    }

    #[test]
    fn class_end_unit_with_other_changes() {
        // Ours deletes the statement, both add a method: the statement goes,
        // both methods stay in the class.
        let base = "class C {\n  f() {\n    return 1;\n  }\n}\n\nmain();\n";
        let ours = "class C {\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 10;\n  }\n}\n";
        let theirs = "class C {\n  f() {\n    return 1;\n  }\n\n  b() {\n    return 20;\n  }\n}\n\nmain();\n";
        let r = run("c.ts", base, ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        let text = r.outcome.text();
        assert_eq!(r.outcome.conflicts(), 0, "{text}");
        assert!(!text.contains("main()"), "{text}");
        let names: Vec<String> = parse_entities(Language::TypeScript, text)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"C.a".into()) && names.contains(&"C.b".into()));
        // Both edit the statement differently: a conflict, never a clean
        // merge, and both methods are kept.
        let ours2 = ours.to_owned() + "\nmain(1);\n";
        let theirs2 = theirs.replace("main();", "main(2);");
        let r = run("c.ts", base, &ours2, &theirs2);
        assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
        assert!(r.outcome.text().contains("a() {") && r.outcome.text().contains("b() {"));
    }

    #[test]
    fn member_after_class_end_unit_falls_back() {
        // Ours adds a statement after class C, so C's closer and the
        // statement form ours' new class-end unit, anchored after `b`;
        // theirs moved `b` above `a`. In theirs' layout `a` would land
        // after the class: fall back rather than merge it outside.
        let base = "class C {\n  a() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n";
        let ours =
            "class C {\n  a() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n\nmain();\n";
        let theirs = "class C {\n  b() {\n    return 2;\n  }\n\n  a() {\n    return 1;\n  }\n}\n";
        let r = run("m.ts", base, ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        assert_eq!(r.outcome.text(), line_only(base, ours, theirs).text);
    }

    const SUITE: &str = "describe('res', function(){\n  it('first', f);\n})\n";
    const NESTED_SUITE: &str = "describe('res', function(){\n  describe('inner', function(){\n    it('first', f);\n  })\n})\n";

    #[test]
    fn split_end_independent_followers() {
        let fa = "\nfunction fa() {}\n";
        let fb = "\nfunction fb() {}\n";
        for (suite, tail, add_case) in [
            (SUITE, "", false),
            (NESTED_SUITE, "", false),
            (SUITE, "\n", false),
            ("class C {\n  f() {}\n}\n", "", false),
            (SUITE, "\nfunction g() {}\n", false),
            (SUITE, "", true),
            (NESTED_SUITE, "", true),
        ] {
            let base = format!("{suite}{tail}");
            let edited = if add_case {
                suite.replace("\n})", "\n  it('new', f);\n})")
            } else {
                suite.to_owned()
            };
            let a = format!("{edited}{fa}{tail}");
            let b = format!("{suite}{fb}{tail}");
            for (ours, theirs, first, second) in [(&a, &b, fa, fb), (&b, &a, fb, fa)] {
                let r = run("c.ts", &base, ours, theirs);
                let text = r.outcome.text();
                assert_eq!(r.strategy, MergeStrategy::Entity, "{base} => {text}");
                assert_eq!(r.outcome.conflicts(), 0, "{text}");
                assert_eq!(text, format!("{edited}{first}{second}{tail}"));
                let parsed = parse_entities(Language::TypeScript, text).unwrap();
                let member = match suite {
                    SUITE => "describe('res').it('first')",
                    NESTED_SUITE => "describe('res').describe('inner').it('first')",
                    _ => "C.f",
                };
                for name in [member, "fa", "fb"] {
                    assert!(parsed.iter().any(|e| e.name == name), "{name}: {parsed:?}");
                }
                if add_case {
                    assert!(parsed.iter().any(|e| e.name == "describe('res').it('new')"));
                }
            }
        }
    }

    #[test]
    fn split_end_at_eof_is_opt_in() {
        for (ends, expected) in [
            (HashSet::new(), TRAILER),
            (
                HashSet::from(["describe('res')".to_owned()]),
                "$end:describe('res')",
            ),
        ] {
            let parsed = parse_entities(Language::JavaScript, SUITE).unwrap();
            let u = units_with_ends(parsed, SUITE, true, None, &HashSet::new(), &ends);
            let last = u.last().unwrap();
            assert_eq!(last.name, expected);
            assert_eq!(SUITE.get(last.span.clone()).unwrap().trim(), "})");
        }
    }

    #[test]
    fn split_end_rival_followers_and_conditional_blocks() {
        for (a, b, rival) in [
            (
                "function fa() { return 1; }",
                "function fa() { return 2; }",
                true,
            ),
            (
                "if (flag) {\n  function fa() {}\n}",
                "if (other) {\n  function fb() {}\n}",
                false,
            ),
        ] {
            let a = format!("{SUITE}\n{a}\n");
            let b = format!("{SUITE}\n{b}\n");
            for (ours, theirs) in [(&a, &b), (&b, &a)] {
                let r = run("c.js", SUITE, ours, theirs);
                let text = r.outcome.text();
                if rival {
                    assert!(r.outcome.conflicts() > 0, "{text}");
                    for (take_ours, expected) in [(true, ours), (false, theirs)] {
                        let mut keep = true;
                        let resolved: String = text
                            .split_inclusive('\n')
                            .filter(|line| {
                                if line.starts_with("<<<<<<<") {
                                    keep = take_ours;
                                } else if line.starts_with("|||||||") {
                                    keep = false;
                                } else if line.starts_with("=======") {
                                    keep = !take_ours;
                                } else if line.starts_with(">>>>>>>") {
                                    keep = true;
                                } else {
                                    return keep;
                                }
                                false
                            })
                            .collect();
                        assert_eq!(&resolved, expected);
                    }
                } else if r.outcome.conflicts() == 0 {
                    assert_eq!(text.matches("})").count(), 1, "{text}");
                    parse_entities(Language::JavaScript, text).unwrap();
                }
            }
        }
    }

    #[test]
    fn split_end_competing_suites_and_classes() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "c.js",
                SUITE,
                "\ndescribe('a', function(){\n  it('first', f);\n})\n",
                "\ndescribe('b', function(){\n  it('second', f);\n})\n",
            ),
            (
                "c.ts",
                "class C {\n  f() {}\n}\n",
                "\nclass A {\n  a() {}\n}\n",
                "\nclass B {\n  b() {}\n}\n",
            ),
            (
                "c.rs",
                "pub struct Id(u32);\n",
                "\nimpl From<u32> for Id {\n    fn from(v: u32) -> Self {\n        Id(v)\n    }\n}\n",
                "\nimpl std::fmt::Display for Id {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        write!(f, \"#{}\", self.0)\n    }\n}\n",
            ),
        ];
        for &(path, base, add_a, add_b) in cases {
            let a = format!("{base}{add_a}");
            let b = format!("{base}{add_b}");
            for (ours, theirs, first, second) in [(&a, &b, add_a, add_b), (&b, &a, add_b, add_a)] {
                let r = run(path, base, ours, theirs);
                let text = r.outcome.text();
                assert_eq!(r.strategy, MergeStrategy::Entity, "{path}: {text}");
                assert_eq!(r.outcome.conflicts(), 0, "{path}: {text}");
                assert_eq!(text, format!("{base}{second}{first}"));
                let lang = Language::from_path(Path::new(path)).unwrap();
                parse_entities(lang, text).unwrap();
            }
        }
    }

    #[test]
    fn split_suite_between_cases_has_its_own_closer() {
        let src = "describe('res', function(){\n  it('first', f);\n  describe('with a Buffer', function(){\n    it('should send it', f);\n  })\n  it('last', f);\n})\n";
        let u = units(
            parse_entities(Language::JavaScript, src).unwrap(),
            src,
            true,
            None,
            &HashSet::new(),
        );
        let end = u
            .iter()
            .find(|e| e.name == "$end:describe('res').describe('with a Buffer')")
            .unwrap();
        assert_eq!(src.get(end.span.clone()).unwrap().trim(), "})");
    }

    #[test]
    fn class_end_unit_is_named_by_class() {
        let src = "class C {\n  f() {}\n}\n\nmain();\n\nclass C {\n  g() {}\n}\nrun();\n";
        let u = units(
            parse_entities(Language::TypeScript, src).unwrap(),
            src,
            true,
            None,
            &HashSet::new(),
        );
        let names: Vec<&str> = u.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"$end:C"), "{names:?}");
        assert!(names.contains(&"$end:C#2"), "{names:?}");
        // The units still tile the file.
        let joined: String = u.iter().map(|e| &src[e.span.clone()]).collect();
        assert_eq!(joined, src);
        // Not in Go, and not between two members of the same class.
        let py = "class C:\n    def f(self):\n        pass\n\n    x = 1\n\n    def g(self):\n        pass\n";
        let u = units(
            parse_entities(Language::Python, py).unwrap(),
            py,
            true,
            None,
            &HashSet::new(),
        );
        assert!(u.iter().all(|e| !e.name.starts_with(CLASS_END)));
    }

    #[test]
    fn empty_class_closer_splits_only_a_bare_closer() {
        let cases: &[(&str, Option<usize>)] = &[
            ("class C {\n}\n", Some(10)),
            ("class C {\n}", Some(10)),
            ("class C {\n\n};\n", Some(10)),
            ("class C extends mix(\n  A,\n) {\n}\n", Some(30)),
            // One line, a comment in the body, or no closer: kept whole.
            ("class C {}\n", None),
            ("class C {\n  // todo\n}\n", None),
            ("class C {\n", None),
            ("class C:\n    pass\n", None),
            ("}\n", None),
            ("", None),
        ];
        for &(text, want) in cases {
            assert_eq!(empty_class_closer(text.as_bytes()), want, "{text:?}");
        }
    }

    #[test]
    fn method_added_next_to_a_method_the_other_side_deleted() {
        // Theirs empties the class, ours adds a method after the deleted one:
        // the new method stays inside the class (bead yonk-74b).
        let base = "// h\n\nclass Box {\n  f() {\n    return 1;\n  }\n}\n\nrun();\n";
        let ours = "// h\n\nclass Box {\n  f() {\n    return 1;\n  }\n\n  a() {\n    return 2;\n  }\n}\n\nrun();\n";
        let theirs = "// h\n\nclass Box {\n}\n\nrun();\n";
        // `a` now opens the class: no blank line before it (bead yonk-bpqq).
        let want = "// h\n\nclass Box {\n  a() {\n    return 2;\n  }\n}\n\nrun();\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.ts", base, o, t);
            assert_eq!(r.strategy, MergeStrategy::Entity);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.into()));
        }
        // Base's class is empty: both sides add a member, ours also adds a
        // function after the class.
        let base = "class Box {\n}\n";
        let ours = "class Box {\n  a() {}\n}\n\nfunction g() {}\n";
        let theirs = "class Box {\n  b() {}\n}\n";
        let r = run("f.ts", base, ours, theirs);
        let text = r.outcome.text();
        assert_eq!(r.outcome.conflicts(), 0, "{text}");
        assert!(parse_entities(Language::TypeScript, text).is_ok(), "{text}");
        assert_eq!(text.matches('}').count(), 4, "{text}");
        assert!(text.ends_with("}\n}\n\nfunction g() {}\n"), "{text}");
        // Emptying the class while the other side edits the method still
        // conflicts.
        let edited = "// h\n\nclass Box {\n  f() {\n    return 9;\n  }\n}\n\nrun();\n";
        let base = "// h\n\nclass Box {\n  f() {\n    return 1;\n  }\n}\n\nrun();\n";
        for (o, t) in [(edited, theirs), (theirs, edited)] {
            let r = run("f.ts", base, o, t);
            assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
        }
        // The units still tile an empty class.
        let src = "class Box {\n}\n\nclass Pad {\n  x = 1;\n}\n";
        let u = units(
            parse_entities(Language::TypeScript, src).unwrap(),
            src,
            true,
            None,
            &HashSet::new(),
        );
        let joined: String = u.iter().map(|e| &src[e.span.clone()]).collect();
        assert_eq!(joined, src);
        assert_eq!(&src[u[0].span.clone()], "class Box {\n");
    }

    /// Each side deletes a different one of a class's two methods: the
    /// emptied class merges clean (bead yonk-jy6). Validation counts the
    /// closer of a member-less class as loose, as it does with members.
    #[test]
    fn each_side_deletes_one_of_two_methods() {
        let base =
            "// h\n\nclass Box {\n  f() {\n    return 1;\n  }\n\n  g() {\n    return 2;\n  }\n}\n";
        let ours = "// h\n\nclass Box {\n  f() {\n    return 1;\n  }\n}\n";
        let theirs = "// h\n\nclass Box {\n  g() {\n    return 2;\n  }\n}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.ts", base, o, t);
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean("// h\n\nclass Box {\n}\n".into())
            );
        }
        // One side edits the method the other deleted: still a conflict.
        let edited = ours.replace("return 1;", "return 9;");
        let r = run("f.ts", base, &edited, theirs);
        assert!(r.outcome.conflicts() > 0, "{}", r.outcome.text());
    }

    /// Both sides deleted `f`; a function theirs kept under its own name is
    /// not `f` renamed, however alike their code (bead yonk-jy6), while one
    /// theirs added still is (the relocation guard).
    #[test]
    fn a_kept_unit_is_not_a_lost_one_renamed() {
        let f =
            "  f(x) {\n    const a = 1;\n    const b = 2;\n    x = x + 1;\n    return x;\n  }\n";
        let g = "  g(x) {\n    x = x + 1;\n    return x;\n  }\n";
        let h = "  h(x) {\n    return x;\n  }\n";
        let class = |members: &[&str]| format!("class Box {{\n{}}}\n", members.join("\n"));
        let base = class(&[f, g, h]);
        let ours = class(&[h]);
        let theirs = class(&[g, h]);
        let r = run("f.ts", &base, &ours, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(ours.clone()));
        // Theirs adds `k`, `f` renamed with one line edited: ours deleted
        // `f`, so that conflicts.
        let k = f
            .replace("f(x)", "k(x)")
            .replace("const b = 2;", "const b = 3;");
        let theirs = class(&[&k, h]);
        let r = run("f.ts", &base, &class(&[g, h]), &theirs);
        assert!(r.outcome.conflicts() > 0, "{}", r.outcome.text());
        // Both delete `f`, theirs adds `n`, as alike but only in lines
        // other members have too (bead yonk-h7fy): a new function, clean.
        let n = "  n(x) {\n    const c = 3;\n    x = x + 1;\n    return x;\n  }\n";
        let theirs = class(&[n, g, h]);
        let r = run("f.ts", &base, &class(&[g, h]), &theirs);
        let MergeOutcome::Clean(text) = &r.outcome else {
            panic!("{r:?}");
        };
        assert_eq!(text.replace("\n\n", "\n"), theirs.replace("\n\n", "\n"));
    }

    /// One side deletes the only function of an `if (X) {` block, the other
    /// adds one there: the new function stays in the block (bead yonk-jy6).
    #[test]
    fn function_added_to_a_block_the_other_side_emptied() {
        let f = "    function f() {\n      return 1;\n    }\n";
        let a = "    function a() {\n      return 2;\n    }\n";
        let base = format!("// h\n\nif (FLAG) {{\n{f}}}\n");
        let emptied = "// h\n\nif (FLAG) {\n}\n";
        let added = format!("// h\n\nif (FLAG) {{\n{a}\n{f}}}\n");
        let want = format!("// h\n\nif (FLAG) {{\n{a}}}\n");
        for (o, t) in [(emptied, added.as_str()), (added.as_str(), emptied)] {
            let r = run("f.ts", &base, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()));
        }
        // The units of a file without named entities still tile it.
        for src in [emptied, "x = 1\n\n", "x = 1", ""] {
            let ents = parse_entities(Language::TypeScript, src).unwrap();
            let u = units(ents, src, true, None, &HashSet::new());
            let joined: String = u.iter().map(|e| &src[e.span.clone()]).collect();
            assert_eq!(joined, src);
        }
        // Emptying the block while the other side edits its function
        // still conflicts.
        let edited = base.replace("return 1;", "return 9;");
        let r = run("f.ts", &base, emptied, &edited);
        assert!(r.outcome.conflicts() > 0, "{}", r.outcome.text());
    }

    #[test]
    fn method_added_to_deleted_class_conflicts() {
        let base = "def x():\n    return 0\n\n\nclass C:\n    def f(self):\n        return 1\n\n\ndef g():\n    return 2\n";
        let ours = "def x():\n    return 0\n\n\ndef g():\n    return 2\n";
        let theirs = "def x():\n    return 0\n\n\nclass C:\n    def f(self):\n        return 1\n\n    def b(self):\n        return 20\n\n\ndef g():\n    return 2\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("f.py", base, o, t);
            assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
            assert!(r.outcome.text().contains("def b(self)"));
        }
    }

    /// Bead yonk-enh0: an ambiguous match falls back to git's line merge,
    /// which is clean here but drops an import the merged code still uses
    /// (ours removed `strings` with its only use; theirs added a new use far
    /// from the import block). Never a clean merge: the file conflicts,
    /// and the lost binding is counted. Without the import removal, the
    /// fallback is git's clean merge as before.
    #[test]
    fn ambiguous_fallback_that_drops_a_used_import_conflicts() {
        let base = "package p\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n\nfunc init() {\n\ta()\n\tb()\n\tc()\n\td()\n}\n\nfunc Up(s string) string {\n\treturn strings.ToUpper(s)\n}\n\nfunc Hi() {\n\tfmt.Println(\"hi\")\n}\n";
        // A second `init` above the first: `#n` keys shift (Ambiguous).
        let dup = "func init() {\n\ta()\n\tb()\n\tc()\n\tz()\n}\n\n";
        let ours = base
            .replace("\t\"strings\"\n", "")
            .replace("return strings.ToUpper(s)", "return s")
            .replace("func init()", &format!("{dup}func init()"));
        let theirs =
            format!("{base}\nfunc Low(s string) string {{\n\treturn strings.ToLower(s)\n}}\n");
        let git = line_only(base, &ours, &theirs);
        assert!(git.is_clean(), "git's merge is clean:\n{}", git.text);
        assert!(git.text.contains("strings.ToLower") && !git.text.contains("\"strings\""));
        let r = run("f.go", base, &ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
        assert_eq!(r.line_conflicts, Some(0));
        assert!(r.breaks >= 1);
        // Both sides' versions are in the conflict.
        assert!(r.outcome.text().contains("strings.ToLower"));
        assert!(r.outcome.text().contains("return s\n"));

        // Ours keeps the import: git's clean merge stands.
        let kept = base.replace("func init()", &format!("{dup}func init()"));
        let r = run("f.go", base, &kept, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        assert_eq!(r.outcome.text(), line_only(base, &kept, &theirs).text);
        assert_eq!(r.outcome.conflicts(), 0);
    }

    /// Bead yonk-enh0, the `passed` fallback: theirs deletes `a`, ours
    /// swapped it with `b` (the line merge path). Theirs also removed
    /// `import json` with its use in `load`; ours added `dump`, which uses
    /// it. Git's merge is clean and leaves `json` unbound: the file
    /// conflicts instead.
    #[test]
    fn passed_fallback_that_drops_a_used_import_conflicts() {
        let base = "import json\n\n\ndef first():\n    return 9\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef load(s):\n    x = 1\n    return json.loads(s)\n\n\ndef end():\n    return 0\n";
        let swapped = base.replace(
            "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
            "def b():\n    return 2\n\n\ndef a():\n    return 1\n",
        );
        let ours = format!("{swapped}\n\ndef dump(x):\n    return json.dumps(x)\n");
        let theirs = base
            .replace("import json\n\n\n", "")
            .replace("def a():\n    return 1\n\n\n", "")
            .replace("return json.loads(s)", "return s");
        let git = line_only(base, &ours, &theirs);
        assert!(
            git.is_clean() && !git.text.contains("import json"),
            "{}",
            git.text
        );
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let r = run("f.py", base, o, t);
            assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
            assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
            assert_eq!(r.line_conflicts, Some(0));
            assert!(r.breaks >= 1);
        }
        // Without the new use nothing is unbound, but git's clean merge keeps
        // the deleted `a`: still a conflict (bead yonk-fae20).
        let r = run("f.py", base, &swapped, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
        assert_eq!(r.breaks, 0);
    }

    #[test]
    fn duplicate_names_that_move_fall_back() {
        // Ours adds a second `init` above the first, so `#n` keys shift and
        // the matcher would pair theirs' edit with the wrong function. Git's
        // line merge does too: the old `init` would stay without the edit.
        let base = "package p\n\nfunc init() {\n\ta()\n\tb()\n\tc()\n\td()\n}\n";
        let ours = "package p\n\nfunc init() {\n\ta()\n\tb()\n\tc()\n\tz()\n}\n\nfunc init() {\n\ta()\n\tb()\n\tc()\n\td()\n}\n";
        let theirs = base.replace("\ta()", "\ta2()");
        let r = run("f.go", base, ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        assert!(line_only(base, ours, &theirs).is_clean());
        assert_eq!(r.outcome.conflicts(), 1, "{}", r.outcome.text());
    }

    #[test]
    fn rename_onto_a_name_the_other_side_added_conflicts() {
        let base = "def f():\n    x = 1\n    y = 2\n    return x + y\n\n\ndef g():\n    return 0\n";
        let ours = base.replace("def f():", "def h():");
        let theirs = format!("{base}\n\ndef h():\n    return 9\n");
        let r = run("f.py", base, &ours, &theirs);
        assert_eq!(r.outcome.conflicts(), 1, "{}", r.outcome.text());
    }

    #[test]
    fn fixtures_merge_additions_without_fallback() {
        let cases = [
            (
                "sample.py",
                include_str!("parse/fixtures/sample.py"),
                "\n\ndef added_ours():\n    return 1\n",
                "\n\ndef added_theirs():\n    return 2\n",
            ),
            (
                "sample.ts",
                include_str!("parse/fixtures/sample.ts"),
                "\nexport function addedOurs() {\n  return 1;\n}\n",
                "\nexport function addedTheirs() {\n  return 2;\n}\n",
            ),
            (
                "sample.js",
                include_str!("parse/fixtures/sample.js"),
                "\nfunction addedOurs() {\n  return 1;\n}\n",
                "\nfunction addedTheirs() {\n  return 2;\n}\n",
            ),
            (
                "sample.go",
                include_str!("parse/fixtures/sample.go"),
                "\nfunc AddedOurs() int {\n\treturn 1\n}\n",
                "\nfunc AddedTheirs() int {\n\treturn 2\n}\n",
            ),
        ];
        for (path, base, o, t) in cases {
            let (ours, theirs) = (format!("{base}{o}"), format!("{base}{t}"));
            let r = run(path, base, &ours, &theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean(format!("{base}{o}{t}")),
                "{path}"
            );
        }
    }

    #[test]
    fn top_level_statement_is_never_duplicated() {
        // Both sides add a function right after a top-level statement.
        let base = "function f() {}\n\nregister(f);\n\nfunction g() {}\n";
        let ours = "function f() {}\n\nregister(f);\n\nfunction a() {}\n\nfunction g() {}\n";
        let theirs = "function f() {}\n\nregister(f);\n\nfunction b() {}\n\nfunction g() {}\n";
        let r = run("f.js", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("function f() {}\n\nregister(f);\n\nfunction a() {}\n\nfunction b() {}\n\nfunction g() {}\n".into())
        );
        // Theirs inserts before the statement, ours after it.
        let theirs = "function f() {}\n\nfunction b() {}\n\nregister(f);\n\nfunction g() {}\n";
        let r = run("f.js", base, ours, theirs);
        assert_eq!(
            r.outcome.text().matches("register(f);").count(),
            1,
            "{}",
            r.outcome.text()
        );
        assert!(
            r.outcome.text().contains("function a()") && r.outcome.text().contains("function b()")
        );
    }

    #[test]
    fn file_header_is_its_own_unit() {
        // Both sides add a different function before the first one: the
        // header is emitted once, ours' addition first.
        let cases = [
            (
                "f.ts",
                "// gen\n\nfunction f() {}\n",
                "// gen\n\nfunction a() {}\n\nfunction f() {}\n",
                "// gen\n\nfunction b() {}\n\nfunction f() {}\n",
                "// gen\n\nfunction a() {}\n\nfunction b() {}\n\nfunction f() {}\n",
            ),
            (
                "f.py",
                "# gen\n\n\ndef f():\n    pass\n",
                "# gen\n\n\ndef a():\n    pass\n\n\ndef f():\n    pass\n",
                "# gen\n\n\ndef b():\n    pass\n\n\ndef f():\n    pass\n",
                "# gen\n\n\ndef a():\n    pass\n\n\ndef b():\n    pass\n\n\ndef f():\n    pass\n",
            ),
            (
                "f.go",
                "package p\n\nfunc F() {}\n",
                "package p\n\nfunc A() {}\n\nfunc F() {}\n",
                "package p\n\nfunc B() {}\n\nfunc F() {}\n",
                "package p\n\nfunc A() {}\n\nfunc B() {}\n\nfunc F() {}\n",
            ),
        ];
        for (path, base, ours, theirs, want) in cases {
            let r = run(path, base, ours, theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
            assert_eq!(r.outcome, MergeOutcome::Clean(want.into()), "{path}");
        }
        // Both sides change the header differently: still a conflict.
        let base = "// gen\n\nfunction f() {}\n";
        let ours = "// ours\n\nfunction a() {}\n\nfunction f() {}\n";
        let theirs = "// theirs\n\nfunction f() {}\n";
        assert!(run("f.ts", base, ours, theirs).outcome.conflicts() > 0);
        // One side drops the header, the other edits it: a conflict.
        let ours = "function a() {}\n\nfunction f() {}\n";
        assert!(run("f.ts", base, ours, theirs).outcome.conflicts() > 0);
    }

    #[test]
    fn loose_line_guard() {
        let m = |pairs: &[(&'static str, i64)]| pairs.iter().copied().collect::<HashMap<_, _>>();
        let one = m(&[("main()", 1)]);
        // Kept by both sides: exactly once.
        assert!(loose_lines_conserved(&one, &one, &one, &one));
        assert!(!loose_lines_conserved(
            &one,
            &one,
            &one,
            &m(&[("main()", 2)])
        ));
        assert!(!loose_lines_conserved(&one, &one, &one, &m(&[])));
        // Deleted by one side: may go.
        assert!(loose_lines_conserved(&one, &m(&[]), &one, &m(&[])));
        // Both sides add a closing brace: two more.
        let b = m(&[("}", 1)]);
        let two = m(&[("}", 2)]);
        assert!(loose_lines_conserved(&b, &two, &two, &m(&[("}", 3)])));
        assert!(!loose_lines_conserved(&b, &two, &two, &m(&[("}", 4)])));
    }

    #[test]
    fn insertion_order_puts_ours_additions_first() {
        use crate::matching::{Change, Side};
        let ec = |base: Option<usize>, o: Option<usize>, t: Option<usize>| EntityChange {
            kind: EntityKind::Function,
            name: String::new(),
            base,
            ours: Side {
                index: o,
                change: Change::Unchanged,
            },
            theirs: Side {
                index: t,
                change: Change::Unchanged,
            },
        };
        // f, theirs-added b, ours-added a, g  ->  f, a, b, g
        let changes = [
            ec(Some(0), Some(0), Some(0)),
            ec(None, None, Some(1)),
            ec(None, Some(1), None),
            ec(Some(1), Some(2), Some(2)),
        ];
        assert_eq!(
            insertion_order(&changes, true, &HashMap::new(), &HashMap::new()),
            vec![0, 2, 1, 3]
        );
        // Class K0, theirs-added K0.no, K1 ours deleted, ours-added K0.nu
        // ->  K0, nu, no, K1: also past a unit ours deleted.
        let named = |kind, name: &str, c: EntityChange| EntityChange {
            kind,
            name: name.into(),
            ..c
        };
        let (class, method) = (EntityKind::Class, EntityKind::Method);
        let changes = [
            named(class, "K0", ec(Some(0), Some(0), Some(0))),
            named(method, "K0.no", ec(None, None, Some(1))),
            named(class, "K1", ec(Some(1), None, Some(2))),
            named(method, "K0.nu", ec(None, Some(1), None)),
        ];
        assert_eq!(
            insertion_order(&changes, true, &HashMap::new(), &HashMap::new()),
            vec![0, 3, 1, 2]
        );
    }

    /// A move made only by theirs (`g` moved above `f`) while ours edits a
    /// function: the output follows theirs' layout and keeps ours' edit.
    struct MoveCase {
        path: &'static str,
        base: &'static str,
        ours: &'static str,
        theirs: &'static str,
        want: &'static str,
    }

    const THEIRS_MOVE_CASES: &[MoveCase] = &[
        MoveCase {
            path: "m.py",
            base: "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n",
            ours: "def f():\n    return 10\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n",
            theirs: "def g():\n    return 2\n\n\ndef f():\n    return 1\n\n\ndef h():\n    return 3\n",
            want: "def g():\n    return 2\n\n\ndef f():\n    return 10\n\n\ndef h():\n    return 3\n",
        },
        MoveCase {
            path: "m.ts",
            base: "export function f() {\n  return 1;\n}\n\nexport function g() {\n  return 2;\n}\n\nexport function h() {\n  return 3;\n}\n",
            ours: "export function f() {\n  return 1;\n}\n\nexport function g() {\n  return 2;\n}\n\nexport function h() {\n  return 30;\n}\n",
            theirs: "export function g() {\n  return 2;\n}\n\nexport function f() {\n  return 1;\n}\n\nexport function h() {\n  return 3;\n}\n",
            want: "export function g() {\n  return 2;\n}\n\nexport function f() {\n  return 1;\n}\n\nexport function h() {\n  return 30;\n}\n",
        },
        MoveCase {
            path: "m.go",
            base: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\treturn 2\n}\n\nfunc H() int {\n\treturn 3\n}\n",
            ours: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc G() int {\n\treturn 20\n}\n\nfunc H() int {\n\treturn 3\n}\n",
            theirs: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc H() int {\n\treturn 3\n}\n\nfunc G() int {\n\treturn 2\n}\n",
            want: "package p\n\nfunc F() int {\n\treturn 1\n}\n\nfunc H() int {\n\treturn 3\n}\n\nfunc G() int {\n\treturn 20\n}\n",
        },
        // A method moved within its class by theirs; ours edits the other.
        MoveCase {
            path: "m.ts",
            base: "class C {\n  a() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n",
            ours: "class C {\n  a() {\n    return 1;\n  }\n\n  b() {\n    return 20;\n  }\n}\n",
            theirs: "class C {\n  b() {\n    return 2;\n  }\n\n  a() {\n    return 1;\n  }\n}\n",
            want: "class C {\n  b() {\n    return 20;\n  }\n\n  a() {\n    return 1;\n  }\n}\n",
        },
    ];

    #[test]
    fn move_by_theirs_only_is_kept() {
        for c in THEIRS_MOVE_CASES {
            let r = run(c.path, c.base, c.ours, c.theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{}", c.path);
            assert_eq!(r.outcome, MergeOutcome::Clean(c.want.into()), "{}", c.path);
            // Mirror image: the same move made by ours is kept too.
            let r = run(c.path, c.base, c.theirs, c.ours);
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean(c.want.into()),
                "{} (mirrored)",
                c.path
            );
        }
    }

    #[test]
    fn move_by_theirs_with_additions_on_both_sides() {
        // Theirs moves g above f and adds b after f; ours adds a after f.
        // At the shared anchor ours' addition still comes first.
        let base = "def f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let ours =
            "def f():\n    return 1\n\n\ndef a():\n    return 10\n\n\ndef g():\n    return 2\n";
        let theirs =
            "def g():\n    return 2\n\n\ndef f():\n    return 1\n\n\ndef b():\n    return 20\n";
        let r = run("f.py", base, ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("def g():\n    return 2\n\n\ndef f():\n    return 1\n\n\ndef a():\n    return 10\n\n\ndef b():\n    return 20\n".into())
        );
    }

    #[test]
    fn move_by_theirs_that_strands_an_ours_addition_falls_back() {
        // Ours appends a function after class C, so C's closing brace sits
        // in ours' new unit, anchored after `b`; theirs moved `b` above `a`.
        // In theirs' layout that unit would land inside the class: fall
        // back to the line merge rather than risk a wrong merge.
        let base = "class C {\n  a() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n";
        let ours = "class C {\n  a() {\n    return 1;\n  }\n\n  b() {\n    return 2;\n  }\n}\n\nfunction z() {\n  return 0;\n}\n";
        let theirs = "class C {\n  b() {\n    return 2;\n  }\n\n  a() {\n    return 1;\n  }\n}\n";
        let r = run("m.ts", base, ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        assert_eq!(r.outcome.text(), line_only(base, ours, theirs).text);
    }

    #[test]
    fn reorder_with_duplicate_names_falls_back() {
        let base =
            "package p\n\nfunc init() {\n\ta()\n}\n\nfunc F() {\n}\n\nfunc init() {\n\tb()\n}\n";
        let ours = base.replace("\ta()", "\ta2()");
        let theirs =
            "package p\n\nfunc F() {\n}\n\nfunc init() {\n\ta()\n}\n\nfunc init() {\n\tb()\n}\n";
        let r = run("f.go", base, &ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
    }

    #[test]
    fn moves_on_both_sides_keep_ours_layout_and_all_code() {
        let base =
            "def f():\n    return 1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n";
        // Ours moves h to the top, theirs moves f to the bottom.
        let ours =
            "def h():\n    return 3\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let theirs =
            "def g():\n    return 2\n\n\ndef h():\n    return 3\n\n\ndef f():\n    return 1\n";
        let r = run("f.py", base, ours, theirs);
        let text = r.outcome.text();
        for name in ["def f", "def g", "def h"] {
            assert_eq!(text.matches(name).count(), 1, "{text}");
        }
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.outcome, MergeOutcome::Clean(ours.into()));
    }

    #[test]
    fn swap_sides_renames_from_ours() {
        // Theirs moves f below g; ours renames g to k. The unit is named
        // with ours' name and the result is clean, in theirs' layout.
        let base = "def f():\n    return 1\n\n\ndef g():\n    x = 1\n    y = 2\n    return x + y\n";
        let ours = base.replace("def g():", "def k():");
        let theirs =
            "def g():\n    x = 1\n    y = 2\n    return x + y\n\n\ndef f():\n    return 1\n";
        let r = run("f.py", base, &ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(theirs.replace("def g():", "def k():"))
        );
    }

    /// Base for the nested-class merge tests: `Outer.Inner` with two
    /// methods, then a sibling method of `Outer`, then top-level code.
    const NESTED: &str = "\
class Outer:
    class Inner:
        def a(self):
            return 1

        def b(self):
            return 2

    def y(self):
        return 3


main()
";

    /// Append `extra` right after `anchor` (which must occur once).
    fn after(src: &str, anchor: &str, extra: &str) -> String {
        assert_eq!(src.matches(anchor).count(), 1, "{anchor}");
        src.replacen(anchor, &format!("{anchor}{extra}"), 1)
    }

    #[test]
    fn nested_class_members_merge_as_entities() {
        let end_of_inner = "            return 2\n";
        let inner_k = "\n        def k(self):\n            return 10\n";
        let inner_j = "\n        def j(self):\n            return 20\n";
        let outer_z = "\n    def z(self):\n        return 30\n";
        let end_of_outer = "        return 3\n";
        // (ours, theirs, expected clean result)
        let cases: Vec<(String, String, String)> = vec![
            // Both sides append a different method to the end of the nested
            // class: before, `Outer.Inner` was one unit and this conflicted.
            (
                after(NESTED, end_of_inner, inner_k),
                after(NESTED, end_of_inner, inner_j),
                after(NESTED, end_of_inner, &format!("{inner_k}{inner_j}")),
            ),
            // One side edits each nested method.
            (
                NESTED.replace("return 1", "return 11"),
                NESTED.replace("return 2", "return 22"),
                NESTED
                    .replace("return 1", "return 11")
                    .replace("return 2", "return 22"),
            ),
            // Ours adds to the nested class, theirs to the outer one.
            (
                after(NESTED, end_of_inner, inner_k),
                after(NESTED, end_of_outer, outer_z),
                after(&after(NESTED, end_of_inner, inner_k), end_of_outer, outer_z),
            ),
        ];
        for (ours, theirs, want) in &cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let r = run("f.py", NESTED, o, t);
                // Edits only (no unit added or moved) may short-cut to
                // git's identical line merge.
                assert!(
                    matches!(
                        r.strategy,
                        MergeStrategy::Entity | MergeStrategy::GitIdentical
                    ),
                    "{r:?}"
                );
                let text = r.outcome.text();
                assert!((r.outcome.conflicts() == 0), "{text}");
                if o == ours {
                    assert_eq!(text, want.as_str());
                } else {
                    // Sides swapped: the same entities, each exactly once
                    // and in its own class (theirs' additions come second
                    // at a shared anchor, so the order may differ).
                    let names = |src: &str| {
                        let mut n: Vec<String> = parse_entities(Language::Python, src)
                            .unwrap()
                            .into_iter()
                            .filter(|e| e.kind != EntityKind::Interstitial)
                            .map(|e| e.name)
                            .collect();
                        n.sort();
                        n
                    };
                    assert_eq!(names(text), names(want), "{text}");
                }
            }
        }
    }

    #[test]
    fn member_added_to_deleted_nested_class_conflicts() {
        let inner_k = "\n        def k(self):\n            return 10\n";
        let theirs = after(NESTED, "            return 2\n", inner_k);
        // Ours deletes the nested class, or the class around it.
        let no_inner = "class Outer:\n    def y(self):\n        return 3\n\n\nmain()\n";
        let no_outer = "main()\n";
        for ours in [no_inner, no_outer] {
            for (o, t) in [(ours, theirs.as_str()), (theirs.as_str(), ours)] {
                let r = run("f.py", NESTED, o, t);
                assert!(r.outcome.conflicts() >= 1, "{}", r.outcome.text());
                assert!(r.outcome.text().contains("def k(self)"));
            }
        }
    }

    #[test]
    fn code_between_nested_and_outer_members_closes_the_nested_scope() {
        // A class-level statement after the nested class's last member and
        // before the next outer member closes the nested scope: it is that
        // scope's class-end unit (as for a Rust method's match arms), and
        // edits on both sides still merge around it.
        let base = NESTED.replace(
            "            return 2\n",
            "            return 2\n    print(\"inner done\")\n",
        );
        let u = units(
            parse_entities(Language::Python, &base).unwrap(),
            &base,
            true,
            comments::openers(Language::Python),
            &HashSet::new(),
        );
        let ends: Vec<&str> = u
            .iter()
            .filter(|e| e.name.starts_with(CLASS_END))
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(ends, ["$end:Outer.Inner", "$end:Outer"], "{u:?}");
        let outer_z = "\n    def z(self):\n        return 30\n";
        let ours = base.replace("return 1", "return 11");
        let theirs = after(&base, "        return 3\n", outer_z);
        let r = run("f.py", &base, &ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(after(&ours, "        return 3\n", outer_z))
        );
    }

    #[test]
    fn nested_scopes_are_checked_by_path() {
        let cases: &[(&str, &str, bool)] = &[
            ("A", "A", true),
            ("A.B", "A", true),
            ("A.B.m", "A.B", true),
            ("A.B.m", "A", true),
            ("A", "A.B", false),
            ("AB", "A", false),
            ("A.Bx", "A.B", false),
            ("A.k", "A.B", false),
            ("", "A", false),
        ];
        for &(inner, outer, want) in cases {
            assert_eq!(within(inner, outer), want, "within({inner:?}, {outer:?})");
        }
    }

    #[test]
    fn nested_member_follows_its_class_when_the_other_side_moves_it() {
        // Theirs moves `y` above the nested class; ours appends `k` to the
        // nested class. `k` must land inside `Inner`, in theirs' layout.
        let inner_k = "\n        def k(self):\n            return 10\n";
        let ours = after(NESTED, "            return 2\n", inner_k);
        let theirs = "\
class Outer:
    def y(self):
        return 3

    class Inner:
        def a(self):
            return 1

        def b(self):
            return 2


main()
";
        let want = after(theirs, "            return 2\n", inner_k);
        for (o, t) in [(ours.as_str(), theirs), (theirs, ours.as_str())] {
            let r = run("f.py", NESTED, o, t);
            assert_eq!(r.strategy, MergeStrategy::Entity);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()));
        }
    }

    #[test]
    fn nested_member_after_class_end_unit_falls_back() {
        // The nested analogue of `member_after_class_end_unit_falls_back`:
        // ours adds a statement after the classes, theirs moves `b` above
        // `a`. Never merge a nested member outside its class.
        let base = "class Outer:\n    class Inner:\n        def a(self):\n            return 1\n\n        def b(self):\n            return 2\n";
        let ours = format!("{base}\n\nmain()\n");
        let theirs = "class Outer:\n    class Inner:\n        def b(self):\n            return 2\n\n        def a(self):\n            return 1\n";
        for (o, t) in [(ours.as_str(), theirs), (theirs, ours.as_str())] {
            let r = run("f.py", base, o, t);
            assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
            assert_eq!(r.outcome.text(), line_only(base, o, t).text);
        }
    }

    #[test]
    fn conflict_style_and_marker_size_reach_every_conflict() {
        use line::ConflictStyle::{Diff3, Merge, Zdiff3};
        let opts = |style, marker_size| MergeOptions {
            line: line::MergeOptions {
                style,
                marker_size,
                ..line::MergeOptions::default()
            },
            ..MergeOptions::default()
        };
        let in_f = PY_BASE.replace("b = a * 2", "b = a * 20");
        let in_f_too = PY_BASE.replace("b = a * 2", "b = a * 30") + "\n\ndef h():\n    return 3\n";
        let gone = "def f():\n    return 1\n";
        let g_base = "def f():\n    return 1\n\n\ndef g():\n    return 2\n";
        let g_mod = "def f():\n    return 1\n\n\ndef g():\n    return 3\n";
        let added = |n| format!("def f():\n    return 1\n\n\ndef a():\n    return {n}\n");
        let (add10, add20) = (added(10), added(20));
        // (what, path, base, ours, theirs, style, size, strategy, want).
        type Case<'a> = (
            &'a str,
            &'a str,
            &'a str,
            &'a str,
            &'a str,
            line::ConflictStyle,
            usize,
            MergeStrategy,
            String,
        );
        let cases: [Case; 7] = [
            (
                "whole-file line fallback, diff3, size 10",
                "notes.txt",
                "a\n",
                "b\n",
                "c\n",
                Diff3,
                10,
                MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
                "<<<<<<<<<< ours\nb\n|||||||||| base\na\n==========\nc\n>>>>>>>>>> theirs\n"
                    .into(),
            ),
            (
                "line merge inside a unit, zdiff3",
                "f.py",
                PY_BASE,
                &in_f,
                &in_f_too,
                Zdiff3,
                7,
                MergeStrategy::Entity,
                PY_BASE.replace(
                    "    b = a * 2\n",
                    "<<<<<<< ours\n    b = a * 20\n||||||| base\n    b = a * 2\n=======\n    b = a * 30\n>>>>>>> theirs\n",
                ) + "\n\ndef h():\n    return 3\n",
            ),
            (
                "line merge inside a unit, size 3",
                "f.py",
                PY_BASE,
                &in_f,
                &in_f_too,
                Merge,
                3,
                MergeStrategy::Entity,
                PY_BASE.replace(
                    "    b = a * 2\n",
                    "<<< ours\n    b = a * 20\n===\n    b = a * 30\n>>> theirs\n",
                ) + "\n\ndef h():\n    return 3\n",
            ),
            (
                "delete vs modify, diff3 shows the base unit",
                "f.py",
                g_base,
                gone,
                g_mod,
                Diff3,
                7,
                MergeStrategy::Entity,
                "def f():\n    return 1\n<<<<<<< ours\n||||||| base\n\n\ndef g():\n    return 2\n=======\n\n\ndef g():\n    return 3\n>>>>>>> theirs\n".into(),
            ),
            (
                "modify vs delete, zdiff3, size 9",
                "f.py",
                g_base,
                g_mod,
                gone,
                Zdiff3,
                9,
                MergeStrategy::Entity,
                "def f():\n    return 1\n<<<<<<<<< ours\n\n\ndef g():\n    return 3\n||||||||| base\n\n\ndef g():\n    return 2\n=========\n>>>>>>>>> theirs\n".into(),
            ),
            (
                "added on both sides, diff3 has an empty base, shared lines out",
                "f.py",
                gone,
                &add10,
                &add20,
                Diff3,
                8,
                MergeStrategy::Entity,
                "def f():\n    return 1\n\n\ndef a():\n<<<<<<<< ours\n    return 10\n|||||||| base\n========\n    return 20\n>>>>>>>> theirs\n".into(),
            ),
            (
                "size 0 means the default",
                "f.py",
                gone,
                &add10,
                &add20,
                Merge,
                0,
                MergeStrategy::Entity,
                "def f():\n    return 1\n\n\ndef a():\n<<<<<<< ours\n    return 10\n=======\n    return 20\n>>>>>>> theirs\n".into(),
            ),
        ];
        for (what, path, base, ours, theirs, style, size, strategy, want) in cases {
            let r = merge_files_report(Path::new(path), base, ours, theirs, &opts(style, size))
                .expect("merge_files_report never errors");
            assert_eq!(r.strategy, strategy, "{what}");
            assert_eq!(r.outcome.conflicts(), 1, "{what}");
            assert_eq!(r.outcome.text(), want, "{what}");
        }
    }

    #[test]
    fn conflict_style_never_changes_a_clean_merge() {
        use line::ConflictStyle::{Diff3, Merge, Zdiff3};
        // GitIdentical, entity and line-fallback clean merges.
        let ours = PY_BASE.replace("a = x + 1", "a = x + 100");
        let theirs = PY_BASE.replace("d = c / 4", "d = c / 400");
        let add = |n| format!("{PY_BASE}\n\ndef h{n}():\n    return {n}\n");
        let cases = [
            ("f.py", PY_BASE.to_string(), ours, theirs),
            (
                "f.py",
                PY_BASE.to_string(),
                add(1),
                PY_BASE.replace("return y", "return -y"),
            ),
            (
                "n.txt",
                "a\nb\nc\n".into(),
                "A\nb\nc\n".into(),
                "a\nb\nC\n".into(),
            ),
        ];
        for (path, base, ours, theirs) in &cases {
            let want = run(path, base, ours, theirs);
            assert!(matches!(want.outcome, MergeOutcome::Clean(_)), "{path}");
            for style in [Merge, Diff3, Zdiff3] {
                let opts = MergeOptions {
                    line: line::MergeOptions {
                        style,
                        marker_size: 12,
                        ..line::MergeOptions::default()
                    },
                    ..MergeOptions::default()
                };
                let got = merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap();
                assert_eq!(got, want, "{path} {style:?}");
            }
        }
    }

    #[test]
    fn report_counts_entities_and_known_line_conflicts() {
        let counts = |total, ours, theirs, both, conflicted| {
            Some(EntityCounts {
                total,
                ours,
                theirs,
                both,
                conflicted,
            })
        };
        // f and g sit next to each other: git's hunks touch, so it conflicts
        // even though each side edited a different function.
        let py = "def f():\n    return 1\ndef g():\n    return 2\n";
        let go =
            "package main\n\nfunc a() int {\n\treturn 1\n}\n\n\n\nfunc z() int {\n\treturn 26\n}\n";
        struct Case {
            name: &'static str,
            path: &'static str,
            base: String,
            ours: String,
            theirs: String,
            strategy: MergeStrategy,
            entities: Option<EntityCounts>,
            /// Whether the report knows git's line-merge conflicts.
            line_known: bool,
        }
        let cases = [
            Case {
                name: "trivial",
                path: "f.py",
                base: py.into(),
                ours: py.into(),
                theirs: py.replace("2", "3"),
                strategy: MergeStrategy::Trivial,
                entities: None,
                line_known: true,
            },
            Case {
                name: "line fallback",
                path: "f.txt",
                base: "a\nb\n".into(),
                ours: "x\nb\n".into(),
                theirs: "y\nb\n".into(),
                strategy: MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
                entities: None,
                line_known: true,
            },
            Case {
                name: "git-identical: different functions, far apart",
                path: "f.go",
                base: go.into(),
                ours: go.replace("return 1", "return 11"),
                theirs: go.replace("return 26", "return 27"),
                strategy: MergeStrategy::GitIdentical,
                entities: counts(2, 1, 1, 0, 0),
                line_known: true,
            },
            Case {
                name: "entity: different functions, adjacent (git conflicts)",
                path: "f.py",
                base: py.into(),
                ours: py.replace("return 1", "return 11"),
                theirs: py.replace("def g():", "def g(x=0):"),
                strategy: MergeStrategy::Entity,
                entities: counts(2, 1, 1, 0, 0),
                line_known: true,
            },
            Case {
                name: "entity: both append a function (structural)",
                path: "f.go",
                base: go.into(),
                ours: format!("{go}\nfunc b() int {{\n\treturn 2\n}}\n"),
                theirs: format!("{go}\nfunc c() int {{\n\treturn 3\n}}\n"),
                strategy: MergeStrategy::Entity,
                entities: counts(4, 1, 1, 0, 0),
                // A clean entity merge is compared with git's.
                line_known: true,
            },
            Case {
                name: "entity: both edit one function differently",
                path: "f.go",
                base: go.into(),
                ours: format!(
                    "{}\nfunc b() int {{\n\treturn 2\n}}\n",
                    go.replace("return 1", "return 11")
                ),
                theirs: go.replace("return 1", "return 12"),
                strategy: MergeStrategy::Entity,
                entities: counts(3, 1, 0, 1, 1),
                // An entity conflict always checks git's line merge.
                line_known: true,
            },
        ];
        for c in cases {
            let r = run(c.path, &c.base, &c.ours, &c.theirs);
            assert_eq!(r.strategy, c.strategy, "{}", c.name);
            assert_eq!(r.entities, c.entities, "{}", c.name);
            assert_eq!(r.line_conflicts.is_some(), c.line_known, "{}", c.name);
            // When the report knows it, it is exactly what git's merge gives.
            if let Some(n) = r.line_conflicts {
                assert_eq!(
                    n,
                    line_only(&c.base, &c.ours, &c.theirs).conflicts,
                    "{}",
                    c.name
                );
            }
            if let Some(e) = r.entities {
                assert_eq!(e.conflicted > 0, r.outcome.conflicts() > 0, "{}", c.name);
            }
        }
        // The adjacent case is the one the stats call a saved merge: clean
        // for yonk, a conflict for git, known without a second merge.
        let r = run(
            "f.py",
            py,
            &py.replace("return 1", "return 11"),
            &py.replace("def g():", "def g(x=0):"),
        );
        assert!(matches!(r.outcome, MergeOutcome::Clean(_)), "{r:?}");
        assert!(r.line_conflicts.unwrap_or(0) > 0, "{r:?}");
    }

    /// Benchmark shape (express `test/res.set.js`, 82689d6): theirs rewrites
    /// the `var` statement the top-level `describe(...)` call is folded into,
    /// ours edits inside that call. Git merges it cleanly; so must Yonk. The
    /// call has no string first argument, so it has no key of its own and
    /// stays folded (with `describe('res', ...)` it is its own unit; see
    /// `keyed_top_level_statements_merge_as_their_own_units`).
    const DESCRIBE_BASE: &str = "var express = require('../')
  , request = require('supertest')
  , res = express.response;

describe(suite, function(){
  it('sets', function(){
    res.set('A', '1');
  })

  it('gets', function(){
    res.get('A');
  })
})
";

    /// A helper that theirs replaces with a different one (delete + add, not
    /// a rename), with an unkeyed top-level `describe(...)` folded into its
    /// unit.
    const HELPER_BASE: &str = "function helper() {
  return 1;
}

describe(suite, function(){
  it('a', function(){
    helper();
  })

  it('b', function(){
    other();
  })
})
";
    const HELPER_THEIRS: &str = "function assist(n) {
  const factor = compute(n);
  return factor * 2;
}

describe(suite, function(){
  it('a', function(){
    assist();
  })

  it('b', function(){
    other();
  })
})
";

    /// Express lib/request.js (cd6df76 and 4aa2801), minimised: ours
    /// rewrites `req.__defineGetter__('x', ...)` as `defineGetter(req, 'x',
    /// ...)`, which changes the statement's key, so it looks deleted.
    const GETTER_BASE: &str = "var req = exports = module.exports = {};

req.__defineGetter__('protocol', function(){
  var trust = this.app.get('trust proxy fn');
  if (!trust(this.connection.remoteAddress)) {
    return 'http';
  }
  return 'https';
});

req.__defineGetter__('secure', function(){
  return this.protocol == 'https';
});
";
    const GETTER_OURS: &str = "var req = exports = module.exports = {};

defineGetter(req, 'protocol', function protocol(){
  var trust = this.app.get('trust proxy fn');
  if (!trust(this.connection.remoteAddress)) {
    return 'http';
  }
  return 'https';
});

defineGetter(req, 'secure', function secure(){
  return this.protocol == 'https';
});

function defineGetter(obj, name, getter) {
  Object.defineProperty(obj, name, { get: getter });
}
";

    #[test]
    fn deleted_keyed_statement_versus_an_edit_still_conflicts() {
        // Ours really deletes the `protocol` getter (its body is gone from
        // the file), or keeps only another copy of its body: a delete.
        let theirs = GETTER_BASE.replace("remoteAddress)", "remoteAddress, 0)");
        let getter = &GETTER_BASE[GETTER_BASE.find("req.__defineGetter__('protocol'").unwrap()
            ..GETTER_BASE.find("req.__defineGetter__('secure'").unwrap()];
        let deleted = GETTER_BASE.replace(getter, "");
        let copied = format!("{GETTER_BASE}\n{}", getter.replace("protocol", "proto"));
        let copied_base = copied.clone();
        let copied_ours = copied.replace(getter, "");
        let copied_theirs = copied.replace(
            getter,
            &getter.replace("remoteAddress)", "remoteAddress, 0)"),
        );
        for (name, base, ours, theirs) in [
            ("deleted", GETTER_BASE, deleted.as_str(), theirs.as_str()),
            (
                "deleted, sides swapped",
                GETTER_BASE,
                theirs.as_str(),
                deleted.as_str(),
            ),
            (
                "deleted, a copy stays",
                copied_base.as_str(),
                copied_ours.as_str(),
                copied_theirs.as_str(),
            ),
        ] {
            let r = run("t.js", base, ours, theirs);
            assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
        }
    }

    #[test]
    fn body_kept_counts_each_copy() {
        let body = "  a();\n  b();\n  c();\n});\n";
        assert!(body_kept(body, "x\n", &format!("x\n{body}")));
        assert!(!body_kept(body, "", "x\n"));
        // The unit held a copy before and still holds only one: nothing
        // was added to it.
        assert!(!body_kept(body, body, body));
        // Lines every unit has, added one here and one there, are not the
        // body: the unit gained only one of the two (bead yonk-h7fy).
        let common = "  x = x + 1\n  return x;\n});\n";
        assert!(!body_kept(
            common,
            "  return x;\n",
            "  x = x + 1\n  return x;\n"
        ));
        // Fewer than two code lines: never enough to tell.
        assert!(!body_kept("  a();\n});\n", "", "  a();\n"));
    }

    #[test]
    fn entity_conflict_where_git_is_clean_returns_git_result() {
        let describe_theirs = DESCRIBE_BASE.replace(
            "var express = require('../')\n  , request = require('supertest')\n  , res = express.response;",
            "var express = require('..');\nvar request = require('supertest');",
        );
        let describe_ours = DESCRIBE_BASE.replace("res.get('A');", "res.get('a');");
        let helper_ours = HELPER_BASE.replace("other();", "other(2);");
        let getter_theirs = GETTER_BASE.replace("remoteAddress)", "remoteAddress, 0)");
        // (name, base, ours, theirs)
        let cases = [
            (
                "describe",
                DESCRIBE_BASE,
                describe_ours.as_str(),
                describe_theirs.as_str(),
            ),
            (
                "replaced helper",
                HELPER_BASE,
                helper_ours.as_str(),
                HELPER_THEIRS,
            ),
            (
                "rewritten keyed statement",
                GETTER_BASE,
                GETTER_OURS,
                getter_theirs.as_str(),
            ),
            (
                "rewritten keyed statement, sides swapped",
                GETTER_BASE,
                getter_theirs.as_str(),
                GETTER_OURS,
            ),
        ];
        // `describe(suite, ...)` is its own unit (`describe(…)#1`, bead
        // yonk-uqmq), so the entity merge itself is clean. Chained, it has
        // no key and folds into the unit before it, which conflicts. The
        // rewritten statements (`defineGetter(…)` on one side only) form a
        // group whose size changes, so it folds back as before.
        let chained = |s: &str| format!("{}}}).timeout(0)\n", &s[..s.len() - 3]);
        for (name, base, ours, theirs) in cases {
            let (base, ours, theirs) = if name.starts_with("rewritten") {
                (base.to_owned(), ours.to_owned(), theirs.to_owned())
            } else {
                let git = line_only(base, ours, theirs);
                assert!(git.is_clean(), "{name}: git must merge it cleanly");
                let r = run("t.js", base, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{name}");
                assert_eq!(r.strategy, MergeStrategy::Entity, "{name}");
                (chained(base), chained(ours), chained(theirs))
            };
            let git = line_only(&base, &ours, &theirs);
            assert!(git.is_clean(), "{name}: git must merge it cleanly");
            let r = run("t.js", &base, &ours, &theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{name}");
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::EntityConflict),
                "{name}"
            );
            assert_eq!(r.line_conflicts, Some(0), "{name}");
            assert_eq!(r.entities, None, "{name}");
        }
    }

    /// Flask b78b5a2, minimised: ours deletes `__getattr__` and the import
    /// it needs, theirs wraps it in `if not t.TYPE_CHECKING:`. The matcher
    /// sees both sides lose the function; taking theirs' wrapper kept a
    /// function that names the deleted `t` (NameError at import).
    const WRAP_BASE: &str = "import typing as t\n\nfrom .app import Flask\n\n\ndef __getattr__(name: str) -> t.Any:\n    if name == \"v\":\n        return 1\n\n    raise AttributeError(name)\n";
    const WRAP_DELETED: &str = "from .app import Flask\n";
    const WRAP_WRAPPED: &str = "import typing as t\n\nfrom .app import Flask\n\nif not t.TYPE_CHECKING:\n\n    def __getattr__(name: str) -> t.Any:\n        if name == \"v\":\n            return 1\n\n        raise AttributeError(name)\n";

    #[test]
    fn wrap_versus_delete_conflicts_like_git() {
        for (ours, theirs) in [(WRAP_DELETED, WRAP_WRAPPED), (WRAP_WRAPPED, WRAP_DELETED)] {
            let git = line_only(WRAP_BASE, ours, theirs);
            assert!(!git.is_clean());
            let r = run("m.py", WRAP_BASE, ours, theirs);
            assert_eq!(r.outcome.text(), git.text, "{r:?}");
            assert_eq!(r.outcome.conflicts(), git.conflicts);
        }
    }

    #[test]
    fn entity_conflict_stands_when_git_result_breaks_a_reference() {
        // Ours adds a call to `helper`; theirs deletes `helper`. Git's clean
        // line merge calls a function that no longer exists: keep the
        // conflict instead of returning git's silent break.
        let ours = HELPER_BASE.replace(
            "    other();\n  })\n",
            "    other();\n  })\n\n  it('c', function(){\n    helper();\n  })\n",
        );
        let git = line_only(HELPER_BASE, &ours, HELPER_THEIRS);
        assert!(git.is_clean());
        assert!(git.text.contains("helper();") && !git.text.contains("function helper"));
        let r = run("t.js", HELPER_BASE, &ours, HELPER_THEIRS);
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.line_conflicts, Some(0));
        // The break is counted, so stats can report it as caught.
        assert_eq!(r.breaks, 1, "{r:?}");
        assert!(!r.refused_clean, "{r:?}");
    }

    #[test]
    fn entity_conflict_where_git_conflicts_too_stays_an_entity_conflict() {
        // Both sides change the same line inside the folded describe(...):
        // git conflicts as well, so the entity conflict is reported.
        let ours = HELPER_BASE.replace("other();", "other(1);");
        let theirs = HELPER_THEIRS.replace("other();", "other(2);");
        let git = line_only(HELPER_BASE, &ours, &theirs);
        assert!(!git.is_clean());
        let r = run("t.js", HELPER_BASE, &ours, &theirs);
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.line_conflicts, Some(git.conflicts));
        // Git conflicts too: nothing was caught that git would have let by.
        assert_eq!(r.breaks, 0);
        assert!(!r.refused_clean);
    }

    #[test]
    fn move_far_versus_delete_is_a_refused_clean_merge() {
        // Theirs moves `h` to the end, ours deletes it: git's line merge is
        // clean and keeps the moved `h`; the entity merge conflicts
        // (`relocated`). No check finds a break: refused, not a break.
        let base = "def h(s):\n    t = s.strip()\n    return t.lower()\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n";
        let deleted = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
        let moved = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef h(s):\n    t = s.strip()\n    return t.lower()\n";
        for (o, t) in [(deleted, moved), (moved, deleted)] {
            assert!(line_only(base, o, t).is_clean());
            let r = run("m.py", base, o, t);
            assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
            assert_eq!((r.breaks, r.refused_clean), (0, true), "{r:?}");
            assert_eq!(r.line_conflicts, Some(0), "{r:?}");
        }
    }

    #[test]
    fn literal_key_clash_counts_as_a_break_caught() {
        // Both sides add `login` with different values in different places:
        // git's clean line merge holds the key twice (bead yonk-k4fz: a
        // clashing definition, so a break caught, not a refused clean).
        let base = "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n};\n";
        let ours =
            "export const routes = {\n  login: \"/a\",\n  home: \"/\",\n  about: \"/about\",\n};\n";
        let theirs =
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/b\",\n};\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let git = line_only(base, o, t);
            assert!(git.is_clean() && git.text.matches("login").count() == 2);
            let r = run("routes.ts", base, o, t);
            assert!(r.outcome.conflicts() > 0, "{r:?}");
            assert_eq!(r.breaks, 1, "{r:?}");
            assert!(!r.refused_clean, "{r:?}");
        }
        // One side only: no clash, nothing caught.
        let r = run("routes.ts", base, ours, base);
        assert_eq!((r.outcome.conflicts(), r.breaks), (0, 0));
        assert!(!r.refused_clean);
    }

    #[test]
    fn move_into_a_block_versus_delete_conflicts_where_git_is_clean() {
        // Theirs wraps `f` in an `if` and moves it past `g` and `h`; ours
        // deletes `f`. Git's line merge is clean and keeps the moved `f`.
        let base =
            "def f():\n    return t1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n";
        let deleted = "def g():\n    return 2\n\n\ndef h():\n    return 3\n";
        let moved = "def g():\n    return 2\n\n\ndef h():\n    return 3\n\n\nif FLAG:\n\n    def f():\n        return t1\n";
        for (ours, theirs) in [(deleted, moved), (moved, deleted)] {
            assert!(line_only(base, ours, theirs).is_clean());
            let r = run("m.py", base, ours, theirs);
            assert_eq!(r.outcome.conflicts(), 1, "{}", r.outcome.text());
            assert_eq!(r.strategy, MergeStrategy::Entity);
            assert!(r
                .outcome
                .text()
                .contains("    def f():\n        return t1\n"));
            // Git is clean and no check finds a break: a refused clean merge.
            assert_eq!(r.breaks, 0, "{r:?}");
            assert!(r.refused_clean, "{r:?}");
        }
    }

    #[test]
    fn typescript_wrap_versus_delete_conflicts() {
        let base = "import { x } from \"./x\";\n\nexport function f(): number {\n  const a = x();\n  return a + 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n";
        let deleted = "export function g(): number {\n  return 2;\n}\n";
        let wrapped = "import { x } from \"./x\";\n\nexport function g(): number {\n  return 2;\n}\n\nif (process.env.DEBUG) {\n  function f(): number {\n    const a = x();\n    return a + 1;\n  }\n}\n";
        for (ours, theirs) in [(deleted, wrapped), (wrapped, deleted)] {
            let r = run("m.ts", base, ours, theirs);
            assert!(r.outcome.conflicts() > 0, "{r:?}");
        }
    }

    #[test]
    fn short_typescript_wrap_that_drops_export_merges_with_an_edit() {
        // Bead yonk-47h7: a three-line exported function wrapped in a block
        // (losing `export`) against an edit of its body: matched as a
        // rename, merged by the indentation-aware unit merge.
        let base = "import { a } from \"./a\";\n\nexport function f(x: number): number {\n  return a(x) + 1;\n}\n\nexport function g(): number {\n  return 2;\n}\n";
        let wrapped = "import { a } from \"./a\";\n\nif (process.env.DEBUG) {\n  function f(x: number): number {\n    return a(x) + 1;\n  }\n}\n\nexport function g(): number {\n  return 2;\n}\n";
        let edited = base.replace("+ 1;", "+ 2;");
        let want = wrapped.replace("+ 1;", "+ 2;");
        for (ours, theirs) in [(wrapped, edited.as_str()), (edited.as_str(), wrapped)] {
            let r = run("m.ts", base, ours, theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            assert_eq!(r.strategy, MergeStrategy::Entity);
        }
        // Unwrapped (regaining `export`) against an edit inside the block.
        let edited_in_block = wrapped.replace("+ 1;", "+ 3;");
        let want = base.replace("+ 1;", "+ 3;");
        for (ours, theirs) in [
            (base, edited_in_block.as_str()),
            (edited_in_block.as_str(), base),
        ] {
            let r = run("m.ts", wrapped, ours, theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
        }
        // Never clean: the same line edited, the export changed too, the
        // function deleted, or `export` dropped without the wrap.
        let same_line = wrapped.replace("+ 1;", "+ 5;");
        let defaulted = edited.replace("export function f", "export default function f");
        let deleted = base.replace(
            "export function f(x: number): number {\n  return a(x) + 1;\n}\n\n",
            "",
        );
        let unexported = edited.replace("export function f", "function f");
        for (wrap, other) in [
            (same_line.as_str(), edited.as_str()),
            (wrapped, defaulted.as_str()),
            (wrapped, deleted.as_str()),
            (wrapped, unexported.as_str()),
        ] {
            for (ours, theirs) in [(wrap, other), (other, wrap)] {
                let r = run("m.ts", base, ours, theirs);
                assert!(r.outcome.conflicts() > 0, "{r:?}");
            }
        }
    }

    #[test]
    fn same_wrap_on_both_sides_merges() {
        let ours = format!("import os\n{WRAP_WRAPPED}");
        let r = run("m.py", WRAP_BASE, &ours, WRAP_WRAPPED);
        assert_eq!(r.outcome, MergeOutcome::Clean(ours.clone()), "{r:?}");
    }

    #[test]
    fn delete_on_both_sides_with_an_unrelated_block_merges() {
        // Both delete `f`; theirs adds a block that shares no code with it.
        let base = "import os\n\n\ndef f():\n    return os.getcwd()\n\n\ndef g():\n    return 2\n";
        let ours = "def g():\n    return 2\n";
        let theirs = "import os\n\n\ndef g():\n    return 2\n\n\nif DEBUG:\n    X = 1\n";
        let r = run("m.py", base, ours, theirs);
        assert!(matches!(r.outcome, MergeOutcome::Clean(_)), "{r:?}");
    }

    #[test]
    fn clean_merge_that_drops_a_used_import_is_rejected() {
        // Ours deletes `f` and the `import os` only it used; theirs adds a
        // block that uses `os`. Entity by entity this merges cleanly into a
        // file that uses `os` without importing it: validation must reject
        // it and return git's line merge (here a conflict) instead.
        let base = "import os\n\n\ndef f():\n    return os.getcwd()\n\n\ndef g():\n    return 2\n";
        let ours = "def g():\n    return 2\n";
        let theirs =
            "import os\n\n\ndef g():\n    return 2\n\n\nif os.name == \"nt\":\n    X = 1\n";
        let r = run("m.py", base, ours, theirs);
        assert_eq!(
            r.strategy,
            MergeStrategy::Line(FallbackReason::InvalidResult(Rejection::UnresolvedName))
        );
        let lm = line_only(base, ours, theirs);
        assert!(!lm.is_clean());
        assert_eq!(r.outcome.text(), lm.text);
        assert_eq!(r.outcome.conflicts(), lm.conflicts);
    }

    #[test]
    fn clean_merge_that_calls_a_renamed_function_conflicts() {
        // Ours renames `foo` to `bar`; theirs adds a call to `foo`. Both the
        // entity merge and git's line merge are clean, and both call a name
        // nothing defines. The entity result is not trusted, and git's is
        // not returned either (bead yonk-pxp6; it used to be, for `yonk
        // check` to flag): the renamed definition conflicts, the call stays.
        let base = "def foo():\n    return 1\n\n\ndef main():\n    return 0\n";
        let ours = "def bar():\n    return 1\n\n\ndef main():\n    return 0\n";
        let theirs = "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n";
        assert!(line_only(base, ours, theirs).is_clean());
        let r = run("m.py", base, ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome.text(),
            "<<<<<<< ours\ndef bar():\n=======\ndef foo():\n>>>>>>> theirs\n    return 1\n\
             \n\ndef main():\n    return foo()\n"
        );
        assert_eq!(r.outcome.conflicts(), 1);
    }

    #[test]
    fn rename_of_a_required_binding_vs_new_calls_is_rejected() {
        // Bead yonk-slg.13, from express c319fe260ade lib/application.js:
        // theirs renames the `setPrototyeOf` binding (its `require` and every
        // call); ours adds two calls to the old name. The entity merge alone
        // is clean, with calls to an undefined name. Validation must reject
        // it, in either direction, and return git's conflicted line merge.
        let base = include_str!("../../../tests/fixtures/js_rename_vs_new_calls/base.js");
        let ours = include_str!("../../../tests/fixtures/js_rename_vs_new_calls/ours.js");
        let theirs = include_str!("../../../tests/fixtures/js_rename_vs_new_calls/theirs.js");
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = run("lib/application.js", base, o, t);
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::InvalidResult(Rejection::UnresolvedName))
            );
            let lm = line_only(base, o, t);
            assert!(!lm.is_clean());
            assert_eq!(r.outcome.text(), lm.text);
            assert_eq!(r.outcome.conflicts(), lm.conflicts);
        }
    }

    #[test]
    fn carries_needs_the_header_and_most_lines() {
        let unit = "\n\ndef f(a):\n    x = a + 1\n    y = x * 2\n    return y\n";
        assert!(carries(
            "if C:\n    def f(a):\n        x = a + 1\n        y = x * 2\n        return y\n",
            unit,
            "f"
        ));
        // Header and 2 of 4 code lines: not enough.
        assert!(!carries(
            "def f(a):\n    x = a + 1\n    return z\n",
            unit,
            "f"
        ));
        // Body without the header (another function): no.
        assert!(!carries(
            "def k(a):\n    x = a + 1\n    y = x * 2\n    return y\n",
            unit,
            "f"
        ));
        assert!(!carries("anything\n", "\n\n}\n", ""));
        // A dropped `export ` still counts as the same header.
        let ts = "export function f(): number {\n  return g(1);\n}\n";
        assert!(carries(
            "if (C) {\n  function f(): number {\n    return g(1);\n  }\n}\n",
            ts,
            "f"
        ));
        // A header that defines the same name: a method that became a
        // function, a JS function that became a method, a Go closure.
        let method = "    def f(self, a):\n        x = a + 1\n        return x\n";
        assert!(carries(
            "def f(a):\n    x = a + 1\n    return x\n",
            method,
            "f"
        ));
        let js = "export function f(a) {\n  return g(a);\n}\n";
        assert!(carries(
            "class H {\n  f(a) {\n    return g(a);\n  }\n}\n",
            js,
            "f"
        ));
        let go = "func f(a int) int {\n\treturn g(a)\n}\n";
        assert!(carries(
            "var f = func(a int) int {\n\treturn g(a)\n}\n",
            go,
            "f"
        ));
        // A body line that calls the same name on another object looks like
        // the header too: the answer is the same whichever the map has first.
        let get = "    async def get(self, path):\n        return await self.session.get(path)\n";
        let own = "async def get(self, path):\n    return await self.session.get(path)\n";
        for _ in 0..40 {
            assert!(carries(own, get, "get"));
            assert!(!carries(
                "def fetch(self, path):\n    return await self.session.get(path)\n",
                get,
                "get"
            ));
        }
        // A call to `f` is not its header: `f(` with a body that differs.
        assert!(!carries("def k():\n    return f(1)\n", unit, "f"));
    }

    #[test]
    fn defines_finds_headers_and_bindings() {
        assert!(defines("def f(a):", "f"));
        assert_eq!(replace_word("def f(a): ff(f)", "f"), "def \0(a): ff(\0)");
        assert!(defines("var f = func(a int) int {", "f"));
        assert!(defines("func (x *Box) f(a int) int {", "f"));
        assert!(!defines("def ff(a):", "f"));
        assert!(!defines("if f == 1:", "f"));
        assert!(!defines("def g(a):", ""));
    }

    #[test]
    fn resembles_needs_most_lines_and_a_real_body() {
        let unit = "def f(a):\n    b = dep(a, 0)\n    c = b + 4\n    return c\n";
        // Renamed, one line edited: 3 of 4 lines alike.
        let renamed = "def g(a):\n    b = dep(a, 0)\n    c = b + 4\n    return c * 2\n";
        assert!(resembles(renamed, "g", unit, "f"));
        // Two lines edited: 50%.
        let other = "def g(a):\n    b = dep(a, 1)\n    c = b + 4\n    return c * 2\n";
        assert!(!resembles(other, "g", unit, "f"));
        // Too short to tell.
        assert!(!resembles(
            "def g():\n    return 1\n",
            "g",
            "def f():\n    return 1\n",
            "f"
        ));
        // Lengths too far apart.
        let long = format!("{unit}{}", "    x = 1\n".repeat(20));
        assert!(!resembles(&long, "f", unit, "f"));
        // Alike only in the header's shape and a `return` every function
        // has: 2 of 3 lines, but 1 of 2 body lines (bead yonk-tg5t).
        assert!(!resembles(
            "def g(x):\n    v2 = 2\n    return x\n",
            "g",
            "def f(x):\n    v1 = 1\n    return x\n",
            "f"
        ));
        // A renamed function whose body is unchanged still is one.
        assert!(resembles(
            "def g(x):\n    v1 = 1\n    return x\n",
            "g",
            "def f(x):\n    v1 = 1\n    return x\n",
            "f"
        ));
    }

    /// Ours swaps two `app.use(...)` calls and edits both, theirs edits the
    /// first one at the line ours edited too. Paired by order, theirs' edit
    /// went into the other call (`f4`) and the merge was clean: a false
    /// clean merge (bead yonk-tg5t, found by the property tests). The
    /// group now folds back into plain code, which conflicts.
    #[test]
    fn swapped_and_edited_repeated_calls_never_pair_by_order() {
        let call = |name: &str, body: &[&str]| {
            let mut s = format!("app.use(function {name}(x: number): number {{\n");
            for l in body {
                s.push_str(&format!("  {l}\n"));
            }
            s.push_str("  return x;\n});\n");
            s
        };
        let file = |calls: &[String]| format!("// generated\n\n{}", calls.join("\n"));
        let (inc, v4, v5) = ("x = x + 1", "const v4 = 4;", "const v5 = 5;");
        let base = file(&[call("f3", &[inc, inc, v4]), call("f4", &[v5])]);
        let ours = file(&[
            call("f4", &[inc, v5]),
            call("f3", &["const v7 = 7;", inc, inc, v4]),
        ]);
        let theirs = file(&[
            call("f3", &["const v8 = 8;", inc, inc, v4]),
            call("f4", &[v5]),
        ]);
        let r = run("gen.ts", &base, &ours, &theirs);
        assert!(r.outcome.conflicts() > 0, "{}", r.outcome.text());
    }

    /// Both sides delete the file's only function, one adds a new one with a
    /// body alike only in its `return` line: a new function, not the lost
    /// one renamed, so the merge is clean in every language (bead
    /// yonk-tg5t, found by the property tests), with theirs' blank lines
    /// before it (bead yonk-n2qt).
    #[test]
    fn only_function_deleted_on_both_sides_next_to_an_addition_merges_clean() {
        let cases = [
            (
                "f.go",
                "package gen\n\n",
                "func f0(x int) int {\n  v1 := 1\n  return x\n}\n",
                "func b0(x int) int {\n  v2 := 2\n  return x\n}\n",
            ),
            (
                "f.ts",
                "// generated\n\n",
                "function f0(x: number): number {\n  const v1 = 1;\n  return x;\n}\n",
                "function b0(x: number): number {\n  const v2 = 2;\n  return x;\n}\n",
            ),
            (
                "f.py",
                "# generated\n\n\n",
                "def f0(x):\n    v1 = 1\n    return x\n",
                "def b0(x):\n    v2 = 2\n    return x\n",
            ),
        ];
        for (path, head, f, b) in cases {
            let base = format!("{head}{f}");
            let theirs = format!("{head}{b}");
            let r = run(path, &base, head, &theirs);
            let MergeOutcome::Clean(text) = &r.outcome else {
                panic!("{path}: {r:?}");
            };
            // Theirs' layout exactly: no doubled blank lines before the
            // new function (bead yonk-n2qt).
            assert_eq!(text, &theirs, "{path}");
            let r = run(path, &base, &theirs, head);
            assert_eq!(r.outcome, MergeOutcome::Clean(theirs.clone()), "{path}");
        }
    }

    #[test]
    fn carries_finds_the_header_past_code_folded_in_front() {
        // Code before the first definition is folded into its unit; a side
        // that deleted the definition keeps that code, and must not count
        // as carrying the definition.
        let unit = "register(\"a\", [\n    \"x0\",\n    \"x1\",\n    \"x2\",\n])\n\n\ndef f():\n    y0\n    y1\n";
        let kept_prefix =
            "register(\"a\", [\n    \"x0\",\n    \"x1\",\n    \"x2\",\n])\n\n\ndef g():\n    z\n";
        assert!(!carries(kept_prefix, unit, "f"));
        let wrapped = "register(\"a\", [\n    \"x0\",\n    \"x1\",\n    \"x2\",\n])\n\nif C:\n    def f():\n        y0\n        y1\n";
        assert!(carries(wrapped, unit, "f"));
        assert!(mentions("def f():", "f") && !mentions("from foo import f_", "f"));
    }

    #[test]
    fn both_sides_delete_with_code_before_it_merges_like_git() {
        // Found by `never_worse_than_git`: both delete `u1`, whose unit
        // also holds the `register(...)` call before it; theirs edits the
        // next call. Git is clean; the relocation rule must not fire.
        let base = "register(\"u0\", [\n    \"v0x0\",\n    \"v0x1\",\n    \"v0x2\",\n])\n\n\ndef u1():\n    v1x0\n    v1x1\n    v1x2\n\n\nregister(\"u2\", [\n    \"v2x0\",\n    \"v2x1\",\n    \"v2x2\",\n])\n\n\ndef u3():\n    v3x0\n    v3x1\n    v3x2\n";
        let ours = base.replace("def u1():\n    v1x0\n    v1x1\n    v1x2\n\n\n", "");
        let theirs = ours.replace("\"v2x0\"", "\"v2x0_t0\"");
        let git = line_only(base, &ours, &theirs);
        assert!(git.is_clean());
        let r = run("m.py", base, &ours, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(theirs.clone()), "{r:?}");
    }

    #[test]
    fn both_sides_delete_before_a_folded_trailer_merges_like_git() {
        // Found by `never_worse_than_git`: both delete `u1`, whose unit
        // also carries the file's trailing `describe(...)` call; theirs edits
        // that call. Git is clean, and so must Yonk be.
        let u0 = "function u0() {\n  v0x0;\n  v0x1;\n  v0x2;\n}\n\n";
        let u1 = "function u1() {\n  v1x0;\n  v1x1;\n  v1x2;\n}\n\n";
        let d = "describe('u2', function(){\n  it('t', function(){\n    v2x0;\n    v2x1;\n    v2x2;\n  })\n})\n";
        let base = format!("{u0}{u1}{d}");
        let ours = format!("{u0}{d}");
        let theirs = ours.replace("v2x0;", "v2x0_t0;");
        let git = line_only(&base, &ours, &theirs);
        assert!(git.is_clean());
        let r = run("m.js", &base, &ours, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(theirs.clone()), "{r:?}");
    }

    #[test]
    fn rename_next_to_a_deleted_function_holding_the_trailer_merges_like_git() {
        // Found by `never_worse_than_git`: ours renames `u0` and deletes
        // `u1`, so the trailing statements (u1's unit in base) fold into
        // `u0_o`'s unit and it scored as a rename of `u1`; theirs edits
        // `u0`, which then looked deleted by ours. Git is clean, and so
        // must Yonk be. Keyed calls (`describe('u2')`) are units of their
        // own now; unkeyed ones (`app.use(m0)`) still fold.
        let f = |n: &str, x: &str| format!("function {n}() {{\n  {x}0;\n  {x}1;\n  {x}2;\n}}\n\n");
        let d = |n: &str| {
            format!(
                "describe('{n}', function(){{\n  it('t', function(){{\n    {n}x0;\n  }})\n}})\n"
            )
        };
        let unkeyed: String = (0..12).map(|i| format!("app.use(m{i});\n")).collect();
        for trailer in [format!("{}\n{}", d("u2"), d("u3")), unkeyed] {
            let base = format!("{}{}{trailer}", f("u0", "v0x"), f("u1", "v1x"));
            let ours = format!("{}{trailer}", f("u0_o", "v0x"));
            let theirs = base.replace("v0x1;", "v0x1_t;");
            let git = line_only(&base, &ours, &theirs);
            assert!(git.is_clean());
            assert!(git.text.contains("function u0_o()") && git.text.contains("v0x1_t;"));
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let r = run("m.js", &base, o, t);
                let git = line_only(&base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{trailer}: {r:?}");
            }
        }
    }

    #[test]
    fn both_delete_a_trailer_and_each_add_a_statement_merges_like_git_merge() {
        // Found by `never_worse_than_git`: both delete `u3` and the trailing
        // `describe('u4')` its unit holds, and each adds a different
        // `describe(...)`. Git merge-file conflicts there, and `git merge`
        // (histogram) is clean: Yonk must be too. (Before top-level calls
        // became units of their own, loose-line counts read the entity
        // result as a duplicated statement and fell back to Myers.)
        let d = |n: &str| {
            format!("describe('{n}', function(){{\n  it('t', function(){{\n    {n}x;\n  }})\n}})\n")
        };
        let f = |n: &str| format!("function {n}() {{\n  {n}x;\n}}\n");
        let base = [d("u0"), f("u1"), d("u2"), f("u3"), d("u4")].join("\n");
        let ours = [d("u0"), d("new_o"), f("u1"), d("u2")].join("\n");
        let theirs = [d("u0"), f("u1"), d("new_t"), d("u2")].join("\n");
        assert!(!line_only(&base, &ours, &theirs).is_clean());
        let hist = line_merge(&base, &ours, &theirs, &histogram(&Default::default()));
        assert!(hist.is_clean());
        let r = run("m.js", &base, &ours, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(hist.text), "{r:?}");
    }

    mod wrap_versus_delete {
        //! Property: one side deletes a function (and, sometimes, the import
        //! only it uses), the other wraps it in a block, re-indents it, and
        //! maybe moves it to the end of the file; unrelated functions get
        //! edited on either side. The merge is never clean.
        use super::*;
        use proptest::prelude::*;

        #[derive(Debug, Clone, Copy)]
        enum Lang {
            Py,
            Ts,
        }

        fn func(lang: Lang, i: usize, tag: &str, indent: &str) -> String {
            // A function moved into a block loses its `export`.
            let export = if indent.is_empty() { "export " } else { "" };
            match lang {
                Lang::Py => format!(
                    "{indent}def f{i}(a):\n{indent}    b = dep{i}(a, {tag})\n{indent}    c = b + {i}\n{indent}    return c\n"
                ),
                Lang::Ts => format!(
                    "{indent}{export}function f{i}(a: number): number {{\n{indent}  const b = dep{i}(a, {tag});\n{indent}  const c = b + {i};\n{indent}  return c;\n{indent}}}\n"
                ),
            }
        }

        fn import(lang: Lang, i: usize) -> String {
            match lang {
                Lang::Py => format!("from .m{i} import dep{i}\n"),
                Lang::Ts => format!("import {{ dep{i} }} from \"./m{i}\";\n"),
            }
        }

        fn wrap(lang: Lang, body: &str) -> String {
            match lang {
                Lang::Py => format!("if not TYPE_CHECKING:\n\n{body}"),
                Lang::Ts => format!("if (process.env.DEBUG) {{\n{body}}}\n"),
            }
        }

        /// `n` functions; `skip` is left out, `wrapped` goes in its place or
        /// at the end; `tags[i]` edits function `i`'s body; `imports`
        /// lists the imports kept.
        fn file(
            lang: Lang,
            n: usize,
            imports: &[usize],
            tags: &[&str],
            skip: Option<usize>,
            wrapped: Option<(usize, bool)>,
        ) -> String {
            let indent = match lang {
                Lang::Py => "    ",
                Lang::Ts => "  ",
            };
            let sep = match lang {
                Lang::Py => "\n\n",
                Lang::Ts => "\n",
            };
            let mut parts = vec![imports.iter().map(|&i| import(lang, i)).collect::<String>()];
            let block = |i: usize| wrap(lang, &func(lang, i, tags[i], indent));
            for (i, tag) in tags.iter().enumerate().take(n) {
                if skip == Some(i) {
                    if let Some((w, false)) = wrapped {
                        parts.push(block(w));
                    }
                    continue;
                }
                parts.push(func(lang, i, tag, ""));
            }
            if let Some((w, true)) = wrapped {
                parts.push(block(w));
            }
            parts.retain(|p| !p.is_empty());
            parts.join(sep)
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]
            #[test]
            fn never_clean(
                ts in any::<bool>(),
                n in 2usize..6,
                pick in 0usize..6,
                drop_import in any::<bool>(),
                to_end in any::<bool>(),
                swap in any::<bool>(),
                edit_ours in proptest::option::of(0usize..6),
                edit_theirs in proptest::option::of(0usize..6),
            ) {
                let lang = if ts { Lang::Ts } else { Lang::Py };
                let k = pick % n;
                let all: Vec<usize> = (0..n).collect();
                let base_tags = vec!["0"; n];
                let tags = |edit: Option<usize>| {
                    let mut t = base_tags.clone();
                    // Edit another function, never the one in question.
                    if let Some(e) = edit.map(|e| e % n).filter(|&e| e != k) {
                        t[e] = "7";
                    }
                    t
                };
                let base = file(lang, n, &all, &base_tags, None, None);
                let kept: Vec<usize> = all.iter().copied().filter(|&i| !drop_import || i != k).collect();
                let deleted = file(lang, n, &kept, &tags(edit_ours), Some(k), None);
                let wrapped = file(lang, n, &all, &tags(edit_theirs), Some(k), Some((k, to_end)));
                let (o, t) = if swap { (&wrapped, &deleted) } else { (&deleted, &wrapped) };
                let path = match lang { Lang::Py => "m.py", Lang::Ts => "m.ts" };
                let r = run(path, &base, o, t);
                prop_assert!(
                    r.outcome.conflicts() > 0,
                    "false clean merge ({:?})\n--- base\n{base}--- ours\n{o}--- theirs\n{t}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
            }

            #[test]
            fn identical_wraps_merge_clean(
                ts in any::<bool>(),
                n in 2usize..6,
                pick in 0usize..6,
                to_end in any::<bool>(),
            ) {
                let lang = if ts { Lang::Ts } else { Lang::Py };
                let k = pick % n;
                let all: Vec<usize> = (0..n).collect();
                let tags = vec!["0"; n];
                let base = file(lang, n, &all, &tags, None, None);
                let wrapped = file(lang, n, &all, &tags, Some(k), Some((k, to_end)));
                let mut ours_tags = tags.clone();
                let other = (k + 1) % n;
                ours_tags[other] = "7";
                let ours = file(lang, n, &all, &ours_tags, Some(k), Some((k, to_end)));
                let path = match lang { Lang::Py => "m.py", Lang::Ts => "m.ts" };
                let r = run(path, &base, &ours, &wrapped);
                prop_assert_eq!(r.outcome, MergeOutcome::Clean(ours.clone()));
            }

            /// One side wraps function `k`, the other edits other functions
            /// and maybe `k`. A clean merge is exactly the wrapped file with
            /// those edits; an in-place wrap next to edits elsewhere is clean.
            #[test]
            fn wrap_versus_edits_is_clean_only_when_right(
                ts in any::<bool>(),
                n in 2usize..6,
                pick in 0usize..6,
                to_end in any::<bool>(),
                swap in any::<bool>(),
                edits in proptest::collection::vec(0usize..6, 0..3),
            ) {
                let lang = if ts { Lang::Ts } else { Lang::Py };
                let k = pick % n;
                let all: Vec<usize> = (0..n).collect();
                let base_tags = vec!["0"; n];
                let mut tags = base_tags.clone();
                for e in &edits {
                    tags[e % n] = "7";
                }
                let base = file(lang, n, &all, &base_tags, None, None);
                let wrapped = file(lang, n, &all, &base_tags, Some(k), Some((k, to_end)));
                let edited = file(lang, n, &all, &tags, None, None);
                let want = file(lang, n, &all, &tags, Some(k), Some((k, to_end)));
                let (o, t) = if swap { (&edited, &wrapped) } else { (&wrapped, &edited) };
                let path = match lang { Lang::Py => "m.py", Lang::Ts => "m.ts" };
                let r = run(path, &base, o, t);
                let ctx = format!(
                    "({:?})\n--- base\n{base}--- ours\n{o}--- theirs\n{t}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
                if let MergeOutcome::Clean(text) = &r.outcome {
                    prop_assert_eq!(text, &want, "wrong clean merge {}", ctx);
                }
                // An in-place wrap merges clean next to edits elsewhere, and
                // in Python (where the wrap is matched as a rename) next to
                // an edit of the wrapped function itself.
                if !to_end && (tags[k] == "0" || matches!(lang, Lang::Py)) {
                    prop_assert!(r.outcome.conflicts() == 0, "false conflict {}", ctx);
                }
            }
        }
    }

    /// Definitions nested in top-level blocks: a wrap is a rename of the same
    /// function, and a unit spliced into the wrong block never merges clean.
    mod nested_blocks {
        use super::*;

        const PY_BASE: &str =
            "import os\n\n\ndef f(a):\n    x = a + 1\n    return x\n\n\ndef g():\n    return 2\n";
        const PY_WRAPPED: &str = "import os\n\n\nif not TYPE_CHECKING:\n\n    def f(a):\n        x = a + 1\n        return x\n\n\ndef g():\n    return 2\n";

        #[test]
        fn wrap_is_matched_as_a_rename_of_the_same_function() {
            let parse = |s| parse_entities(Language::Python, s).unwrap();
            let (b, w) = (parse(PY_BASE), parse(PY_WRAPPED));
            let src = Sources {
                base: PY_BASE,
                ours: PY_WRAPPED,
                theirs: PY_BASE,
            };
            let changes = crate::matching::match_entities(&b, &w, &b, src);
            let f = changes
                .iter()
                .find(|c| c.base.is_some_and(|i| b[i].name == "f"))
                .unwrap();
            assert_eq!(
                f.ours.index.map(|i| w[i].name.as_str()),
                Some("if not TYPE_CHECKING/f")
            );
            assert!(matches!(
                f.ours.change,
                crate::matching::Change::Renamed { .. }
            ));
        }

        #[test]
        fn wrap_and_an_unrelated_edit_merge_clean() {
            let edited = PY_BASE.replace("return 2", "return 22");
            let want = PY_WRAPPED.replace("return 2", "return 22");
            for (ours, theirs) in [(PY_WRAPPED, edited.as_str()), (edited.as_str(), PY_WRAPPED)] {
                let r = run("m.py", PY_BASE, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            }
        }

        #[test]
        fn wrap_versus_an_edit_of_the_wrapped_function_merges_clean() {
            // The indentation-aware unit merge re-indents the edit into the
            // block.
            let edited = PY_BASE.replace("x = a + 1", "x = a + 2");
            let want = PY_WRAPPED.replace("x = a + 1", "x = a + 2");
            for (ours, theirs) in [(PY_WRAPPED, edited.as_str()), (edited.as_str(), PY_WRAPPED)] {
                let r = run("m.py", PY_BASE, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
                assert_eq!(r.strategy, MergeStrategy::Entity, "{r:?}");
            }
        }

        #[test]
        fn unwrap_versus_an_edit_inside_the_block_merges_clean() {
            let edited = PY_WRAPPED.replace("return x", "return x * 3");
            let want = PY_BASE.replace("return x", "return x * 3");
            for (ours, theirs) in [(PY_BASE, edited.as_str()), (edited.as_str(), PY_BASE)] {
                let r = run("m.py", PY_WRAPPED, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            }
        }

        #[test]
        fn typescript_wrap_versus_an_edit_of_the_wrapped_function_merges_clean() {
            let base = "import { a } from \"./a\";\n\nexport function f(x: number): number {\n  const y = a(x);\n  const z = y + 1;\n  const w = z + y;\n  const v = w * z;\n  return z + v;\n}\n\nexport function g(): number {\n  return 2;\n}\n";
            let wrapped = "import { a } from \"./a\";\n\nif (process.env.DEBUG) {\n  function f(x: number): number {\n    const y = a(x);\n    const z = y + 1;\n    const w = z + y;\n    const v = w * z;\n    return z + v;\n  }\n}\n\nexport function g(): number {\n  return 2;\n}\n";
            let edited = base.replace("return z + v;", "return z * v;");
            let want = wrapped.replace("return z + v;", "return z * v;");
            for (ours, theirs) in [(wrapped, edited.as_str()), (edited.as_str(), wrapped)] {
                let r = run("m.ts", base, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            }
        }

        #[test]
        fn wrap_versus_an_edit_of_the_same_line_conflicts() {
            let wrapped = PY_WRAPPED.replace("x = a + 1", "x = a + 5");
            let edited = PY_BASE.replace("x = a + 1", "x = a + 2");
            for (ours, theirs) in [
                (wrapped.as_str(), edited.as_str()),
                (edited.as_str(), wrapped.as_str()),
            ] {
                let r = run("m.py", PY_BASE, ours, theirs);
                assert!(r.outcome.conflicts() > 0, "{r:?}");
            }
        }

        #[test]
        fn wrap_versus_a_statement_added_after_the_function_never_nests_it() {
            // Theirs edits `f` and adds a top-level call right after it (folded
            // into `f`'s unit). Re-indenting the merged unit would put the
            // call under the `if`: it must stay at top level, or conflict.
            let edited = PY_BASE.replace("    return x\n", "    return x - 1\n\n\nprint(f(1))\n");
            for (ours, theirs) in [(PY_WRAPPED, edited.as_str()), (edited.as_str(), PY_WRAPPED)] {
                let r = run("m.py", PY_BASE, ours, theirs);
                if let MergeOutcome::Clean(text) = &r.outcome {
                    assert!(text.contains("\nprint(f(1))\n"), "{text}");
                    assert!(text.contains("        return x - 1\n"), "{text}");
                }
            }
        }

        #[test]
        fn wrap_versus_delete_is_an_entity_conflict_with_the_header_inside() {
            // The `if` header goes with the function it opens, so the
            // conflict holds it and taking ours leaves no empty block.
            for (ours, theirs) in [(WRAP_DELETED, WRAP_WRAPPED), (WRAP_WRAPPED, WRAP_DELETED)] {
                let r = run("m.py", WRAP_BASE, ours, theirs);
                assert_eq!(r.strategy, MergeStrategy::Entity, "{r:?}");
                let text = r.outcome.text();
                let start = text.find("<<<<<<<").unwrap();
                assert!(text[start..].contains("if not t.TYPE_CHECKING:"), "{text}");
            }
        }

        #[test]
        fn edits_inside_one_block_merge_clean() {
            // Ours adds a function to the block, theirs edits another one.
            let base = "if (FLAG) {\n  function a(): number {\n    return 1;\n  }\n\n  function b(): number {\n    return 2;\n  }\n}\n";
            let ours = "if (FLAG) {\n  function a(): number {\n    return 1;\n  }\n\n  function n(): number {\n    return 9;\n  }\n\n  function b(): number {\n    return 2;\n  }\n}\n";
            let theirs = base.replace("return 2", "return 22");
            let want = ours.replace("return 2;", "return 22;");
            for (o, t) in [(ours, theirs.as_str()), (theirs.as_str(), ours)] {
                let r = run("m.ts", base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            }
        }

        /// Ours adds `d` at the end of the block; theirs adds `e` at top
        /// level right after the block. Spliced in theirs' order, `d` would
        /// follow `e` and nest in it (Python) or leave the block (TS): both
        /// parse. The block guard sends those to the line merge.
        #[test]
        fn a_definition_spliced_out_of_its_block_is_never_clean() {
            let cases = [
                (
                    "m.py",
                    "if X:\n\n    def a():\n        return 1\n\n\ndef c():\n    return 3\n",
                    "if X:\n\n    def a():\n        return 1\n\n    def d():\n        return 4\n\n\ndef c():\n    return 3\n",
                    "if X:\n\n    def a():\n        return 1\n\n\ndef e():\n    return 5\n\n\ndef c():\n    return 3\n",
                    "    def d():\n",
                ),
                (
                    "m.ts",
                    "if (X) {\n  function a() {\n    return 1;\n  }\n}\n\nfunction c() {\n  return 3;\n}\n",
                    "if (X) {\n  function a() {\n    return 1;\n  }\n\n  function d() {\n    return 4;\n  }\n}\n\nfunction c() {\n  return 3;\n}\n",
                    "if (X) {\n  function a() {\n    return 1;\n  }\n}\n\nfunction e() {\n  return 5;\n}\n\nfunction c() {\n  return 3;\n}\n",
                    "  function d() {\n",
                ),
                (
                    "m.py",
                    "for n in NS:\n\n    def a():\n        return 1\n\n\ndef c():\n    return 3\n",
                    "for n in NS:\n\n    def a():\n        return 1\n\n    def d():\n        return 4\n\n\ndef c():\n    return 3\n",
                    "for n in NS:\n\n    def a():\n        return 1\n\n\ndef e():\n    return 5\n\n\ndef c():\n    return 3\n",
                    "for n in NS/d",
                ),
                (
                    "m.ts",
                    "{\n  function a() {\n    return 1;\n  }\n}\n\nfunction c() {\n  return 3;\n}\n",
                    "{\n  function a() {\n    return 1;\n  }\n\n  function d() {\n    return 4;\n  }\n}\n\nfunction c() {\n  return 3;\n}\n",
                    "{\n  function a() {\n    return 1;\n  }\n}\n\nfunction e() {\n  return 5;\n}\n\nfunction c() {\n  return 3;\n}\n",
                    "{}/d",
                ),
                (
                    "m.ts",
                    "declare global {\n  interface a {\n    x: 1;\n  }\n}\n\ninterface c {\n  z: 3;\n}\n",
                    "declare global {\n  interface a {\n    x: 1;\n  }\n\n  interface d {\n    w: 4;\n  }\n}\n\ninterface c {\n  z: 3;\n}\n",
                    "declare global {\n  interface a {\n    x: 1;\n  }\n}\n\ninterface e {\n  v: 5;\n}\n\ninterface c {\n  z: 3;\n}\n",
                    "declare global/d",
                ),
            ];
            for (path, base, with_d, with_e, d) in cases {
                for (ours, theirs) in [(with_d, with_e), (with_e, with_d)] {
                    let r = run(path, base, ours, theirs);
                    if let MergeOutcome::Clean(text) = &r.outcome {
                        // Clean only if `d` is still in the block.
                        let lang = Language::from_path(Path::new(path)).unwrap();
                        let names: Vec<String> = parse_entities(lang, text)
                            .unwrap()
                            .into_iter()
                            .map(|e| e.name)
                            .collect();
                        let d = match d {
                            "    def d():\n" => "if X/d",
                            "  function d() {\n" => "if (X)/d",
                            d => d,
                        };
                        assert!(names.iter().any(|n| n == d), "{text}");
                        assert!(names.iter().any(|n| n == "e"), "{text}");
                    }
                }
            }
        }

        /// Loops (Python), bare blocks and `declare global` (TS) are
        /// blocks too: wrapping is a rename, and edits to different
        /// definitions inside one merge clean.
        #[test]
        fn loops_bare_blocks_and_declare_global_are_blocks() {
            // Wrapping `f` in a `for` loop is a rename: clean with an
            // unrelated edit or an edit of `f` (re-indented into the loop),
            // a conflict when both sides change the same line of `f`.
            let looped = PY_BASE.replace(
                "def f(a):\n    x = a + 1\n    return x\n",
                "for _ in range(2):\n\n    def f(a):\n        x = a + 1\n        return x\n",
            );
            assert_ne!(looped, PY_BASE);
            let w = parse_entities(Language::Python, &looped).unwrap();
            assert!(w.iter().any(|e| e.name == "for _ in range(2)/f"), "{w:?}");
            let edited = PY_BASE.replace("return 2", "return 22");
            let want = looped.replace("return 2", "return 22");
            let in_f = PY_BASE.replace("x = a + 1", "x = a + 2");
            let want_f = looped.replace("x = a + 1", "x = a + 2");
            for (ours, theirs, want) in [
                (looped.as_str(), edited.as_str(), &want),
                (edited.as_str(), looped.as_str(), &want),
                (looped.as_str(), in_f.as_str(), &want_f),
                (in_f.as_str(), looped.as_str(), &want_f),
            ] {
                let r = run("m.py", PY_BASE, ours, theirs);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            }
            let looped_edit = looped.replace("x = a + 1", "x = a + 5");
            let clash = in_f;
            for (ours, theirs) in [
                (looped_edit.as_str(), clash.as_str()),
                (clash.as_str(), looped_edit.as_str()),
            ] {
                let r = run("m.py", PY_BASE, ours, theirs);
                assert!(r.outcome.conflicts() > 0, "{r:?}");
            }

            // `declare global`: ours adds an interface, theirs edits another.
            // One-line interfaces stay whole `Type` entities (a multi-line
            // one splits into members, see `parse::ecma`).
            let base = "declare global {\n  interface Window { app: App }\n}\n\nexport {};\n";
            let ours = "declare global {\n  interface Window { app: App }\n\n  interface Env { debug: boolean }\n}\n\nexport {};\n";
            let theirs = base.replace("app: App", "app: App; store: Store");
            let want = ours.replace("app: App", "app: App; store: Store");
            for (o, t) in [(ours, theirs.as_str()), (theirs.as_str(), ours)] {
                let r = run("m.ts", base, o, t);
                assert_eq!(r.strategy, MergeStrategy::Entity, "{r:?}");
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            }
            // Both edit `Window`: a conflict.
            let other = base.replace("app: App", "app: App; bus: Bus");
            let r = run("m.ts", base, &theirs, &other);
            assert!(r.outcome.conflicts() > 0, "{r:?}");

            // A bare block: edits to two functions in it merge clean.
            let base = "{\n  function a() {\n    return 1;\n  }\n\n  function b() {\n    return 2;\n  }\n}\n";
            let ours = base.replace("return 1", "return 11");
            let theirs = base.replace("return 2", "return 22");
            let want = ours.replace("return 2", "return 22");
            let r = run("m.ts", base, &ours, &theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(want), "{r:?}");
        }

        /// A multi-line interface in a `declare global` block splits into
        /// members (`declare global/Window.app`). A definition one side adds
        /// after it, whose unit carries the interface's closer, merges at
        /// the entity level with a member the other side adds at the
        /// interface's end, in both directions (bead yonk-egdw). The same
        /// holds at top level.
        #[test]
        fn definition_added_after_split_interface_merges_by_entity() {
            let in_block =
                "declare global {\n  interface Window {\n    app: App;\n  }\n}\n\nexport {};\n";
            let top = "interface Window {\n  app: App;\n}\n\nexport {};\n";
            let cases = [
                (
                    in_block,
                    "  }\n}\n",
                    "  }\n\n  interface Env {\n    debug: boolean;\n  }\n}\n",
                    "    ",
                ),
                (
                    in_block,
                    "  }\n}\n",
                    "  }\n\n  interface Env { debug: boolean }\n}\n",
                    "    ",
                ),
                (
                    in_block,
                    "  }\n}\n",
                    "  }\n\n  class Env {\n    debug = false;\n  }\n}\n",
                    "    ",
                ),
                (
                    in_block,
                    "  }\n}\n",
                    "  }\n\n  function env(): void;\n}\n",
                    "    ",
                ),
                (
                    top,
                    "}\n\nexport",
                    "}\n\ninterface Env {\n  debug: boolean;\n}\n\nexport",
                    "  ",
                ),
                (
                    top,
                    "}\n\nexport",
                    "}\n\nclass Env {\n  debug = false;\n}\n\nexport",
                    "  ",
                ),
            ];
            for (base, at, with_add, indent) in cases {
                let added = base.replacen(at, with_add, 1);
                assert_ne!(added, base);
                let member = |src: &str, m: &str| {
                    src.replacen("app: App;", &format!("app: App;\n{indent}{m}"), 1)
                };
                let edited = member(base, "store: Store;");
                let want = member(&added, "store: Store;");
                for (o, t) in [
                    (added.as_str(), edited.as_str()),
                    (edited.as_str(), added.as_str()),
                ] {
                    let r = run("m.ts", base, o, t);
                    assert_eq!(r.strategy, MergeStrategy::Entity, "{with_add:?} {r:?}");
                    assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
                }
                // Both sides add a member with one name: still a conflict.
                let mine = member(&added, "store: Mine;");
                for (o, t) in [
                    (mine.as_str(), edited.as_str()),
                    (edited.as_str(), mine.as_str()),
                ] {
                    let r = run("m.ts", base, o, t);
                    assert!(r.outcome.conflicts() > 0, "{with_add:?} {r:?}");
                }
            }
        }

        #[test]
        fn nested_types_are_blocks_but_quoted_modules_are_not() {
            let ent = |name: &str| Entity {
                kind: EntityKind::Type,
                name: name.to_string(),
                span: 0..0,
            };
            assert_eq!(
                block_of(&ent("declare global/Window")),
                Some("declare global")
            );
            assert_eq!(block_of(&ent("'a/b'")), None);
            assert_eq!(block_of(&ent("Window")), None);
        }

        #[test]
        fn blocks_kept_compares_block_scoped_names() {
            let ent = |kind, name: &str| Entity {
                kind,
                name: name.to_string(),
                span: 0..0,
            };
            let result = vec![
                ent(EntityKind::Function, "e"),
                ent(EntityKind::Function, "if X/d"),
                ent(EntityKind::Interstitial, "a|b/c"),
            ];
            let s = |n: &str| Some(n.to_string());
            assert!(blocks_kept(&[[s("if X/d"), None]], &result));
            assert!(blocks_kept(&[[None, s("if X/d")]], &result));
            // Renamed block on one side: either name will do.
            assert!(blocks_kept(&[[s("if Y/d"), s("if X/d")]], &result));
            // `d` lost its block, or a top-level unit gained one.
            assert!(!blocks_kept(&[[s("if X/f"), None]], &result));
            assert!(!blocks_kept(
                &[[s("if X/d"), None], [s("if X/f"), None]],
                &result
            ));
            assert!(!blocks_kept(&[], &result));
            assert!(blocks_kept(&[], &result[..1]));
            // Duplicates count.
            let twice = vec![
                ent(EntityKind::Function, "if X/d"),
                ent(EntityKind::Function, "if X/d#2"),
            ];
            assert!(!blocks_kept(&[[s("if X/d"), None]], &twice));
        }

        #[test]
        fn top_level_modules_with_a_slash_are_not_blocks() {
            let e = Entity {
                kind: EntityKind::Type,
                name: "\"a/b\"".to_string(),
                span: 0..0,
            };
            assert_eq!(block_of(&e), None);
        }
    }

    /// Flask 3a9d54f / Chart.js 148c66f shape: both sides rewrite a comment
    /// identically and ours also adds a line far above it. `git merge`
    /// (merge-ort, histogram diff) merges this cleanly, `git merge-file`
    /// (Myers) conflicts. Theirs also replaces the helper the top-level
    /// `describe(...)` is folded into, so the entity merge conflicts.
    fn histogram_case() -> (String, String, String) {
        let doc_old = "/*\n    Old one.\n    Old two.\n\n    Example::\n\n        code()\n*/\n";
        let doc_new = "/*\n    New one.\n\n    .. warning::\n\n        Careful.\n\n    In order.\n\n    .. code-block:: python\n\n        code()\n*/\n";
        let base = format!("var a0 = 0;\nvar a1 = 1;\n{doc_old}{HELPER_BASE}");
        let theirs = format!("var a0 = 0;\nvar a1 = 1;\n{doc_new}{HELPER_THEIRS}");
        let ours = format!(
            "\n{}",
            base.replace(doc_old, doc_new)
                .replace("other();", "other(2);")
        );
        (base, ours, theirs)
    }

    fn histogram(opts: &line::MergeOptions) -> line::MergeOptions {
        line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            ..*opts
        }
    }

    #[test]
    fn entity_conflict_where_only_git_merge_is_clean_returns_its_result() {
        let (base, ours, theirs) = histogram_case();
        let myers = line_only(&base, &ours, &theirs);
        assert!(!myers.is_clean(), "git merge-file conflicts here");
        let git_merge = line_merge(&base, &ours, &theirs, &histogram(&Default::default()));
        assert!(git_merge.is_clean(), "git merge (histogram) is clean here");
        // Whichever diff the caller asked for, git merge's clean result wins
        // over the entity conflict.
        for diff_algorithm in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            let opts = MergeOptions {
                line: line::MergeOptions {
                    diff_algorithm,
                    ..line::MergeOptions::default()
                },
                ..MergeOptions::default()
            };
            let r = merge_files_report(Path::new("t.js"), &base, &ours, &theirs, &opts).unwrap();
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean(git_merge.text.clone()),
                "{diff_algorithm:?}"
            );
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::EntityConflict),
                "{diff_algorithm:?}"
            );
            assert_eq!(r.line_conflicts, Some(0), "{diff_algorithm:?}");
        }
    }

    #[test]
    fn histogram_clean_result_with_a_semantic_break_keeps_the_conflict() {
        // As above, but ours also adds a call to `helper`, which theirs
        // deletes: git merge's clean result calls a missing function.
        let (base, ours, theirs) = histogram_case();
        let ours = ours.replace(
            "    other(2);\n  })\n",
            "    other(2);\n  })\n\n  it('c', function(){\n    helper();\n  })\n",
        );
        let git_merge = line_merge(&base, &ours, &theirs, &histogram(&Default::default()));
        assert!(git_merge.is_clean());
        let r = run("t.js", &base, &ours, &theirs);
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        assert_eq!(r.strategy, MergeStrategy::Entity);
    }

    /// Merge with the given line diff (default style and marker size).
    fn run_with(
        path: &str,
        base: &str,
        ours: &str,
        theirs: &str,
        diff: line::DiffAlgorithm,
    ) -> MergeReport {
        let opts = MergeOptions {
            line: line::MergeOptions {
                diff_algorithm: diff,
                ..line::MergeOptions::default()
            },
            ..MergeOptions::default()
        };
        merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap()
    }

    /// Git merge-file (Myers) conflicts on these, git merge (histogram) is
    /// clean; checked here so the tests below test what they claim.
    fn assert_histogram_only_clean(base: &str, ours: &str, theirs: &str) -> line::LineMerge {
        assert!(
            !line_only(base, ours, theirs).is_clean(),
            "git merge-file conflicts here"
        );
        let h = line_merge(base, ours, theirs, &histogram(&Default::default()));
        assert!(h.is_clean(), "git merge (histogram) is clean here");
        h
    }

    #[test]
    fn parse_error_fallback_takes_git_merge_clean_result() {
        // The histogram case with a syntax error in theirs' helper.
        let (base, ours, theirs) = histogram_case();
        let theirs = theirs.replace("function assist(n) {", "function assist(n {");
        assert!(parse_entities(Language::TypeScript, &theirs).is_err());
        let git_merge = assert_histogram_only_clean(&base, &ours, &theirs);
        for diff in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            let r = run_with("t.js", &base, &ours, &theirs, diff);
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::ParseError),
                "{diff:?}"
            );
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean(git_merge.text.clone()),
                "{diff:?}"
            );
            assert_eq!(r.line_conflicts, Some(0), "{diff:?}");
            assert_eq!(r.entities, None, "{diff:?}");
        }
    }

    /// Go, with the histogram-only doc rewrite on top and a second `init`
    /// added by ours above the first (duplicate names that move: ambiguous).
    /// `extra` goes into ours' new `init`.
    fn ambiguous_histogram_case(extra: &str) -> (String, String, String) {
        let doc_old = "/*\n    Old one.\n    Old two.\n\n    Example::\n\n        code()\n*/\n";
        let doc_new = "/*\n    New one.\n\n    .. warning::\n\n        Careful.\n\n    In order.\n\n    .. code-block:: python\n\n        code()\n*/\n";
        let init = "func init() {\n\ta()\n\tb()\n\tc()\n\td()\n}\n";
        let helper = "\nfunc helper() int {\n\treturn 1\n}\n";
        let base = format!("package p\n\nvar a0 = 0\nvar a1 = 1\n{doc_old}{init}{helper}");
        let ours = format!(
            "\npackage p\n\nvar a0 = 0\nvar a1 = 1\n{doc_new}func init() {{\n\tz(){extra}\n}}\n\n{init}{helper}"
        );
        let theirs = format!("package p\n\nvar a0 = 0\nvar a1 = 1\n{doc_new}{init}");
        (base, ours, theirs)
    }

    #[test]
    fn ambiguous_fallback_takes_git_merge_clean_result() {
        let (base, ours, theirs) = ambiguous_histogram_case("");
        let git_merge = assert_histogram_only_clean(&base, &ours, &theirs);
        for diff in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            let r = run_with("f.go", &base, &ours, &theirs, diff);
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::Ambiguous),
                "{diff:?}"
            );
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean(git_merge.text.clone()),
                "{diff:?}"
            );
            assert_eq!(r.line_conflicts, Some(0), "{diff:?}");
        }
    }

    #[test]
    fn ambiguous_fallback_keeps_the_conflict_when_git_merge_breaks_a_reference() {
        // As above, but ours' new `init` calls `helper`, which theirs
        // deletes: git merge's clean result calls a missing function, so
        // git merge-file's conflict stands.
        let (base, ours, theirs) = ambiguous_histogram_case("\n\thelper()");
        let git_merge = assert_histogram_only_clean(&base, &ours, &theirs);
        assert!(breaks(Language::Go, &base, &ours, &theirs, &git_merge.text));
        let r = run_with("f.go", &base, &ours, &theirs, line::DiffAlgorithm::Myers);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        let myers = line_only(&base, &ours, &theirs);
        assert_eq!(r.outcome.text(), myers.text);
        assert_eq!(r.outcome.conflicts(), myers.conflicts);
        assert!(r.outcome.conflicts() > 0);
    }

    #[test]
    fn unparsed_fallbacks_keep_git_merge_file_result_for_myers_callers() {
        // yonk-q3r5: UnsupportedLanguage and TooLarge fallbacks do not take
        // `git merge`'s histogram result when `git merge-file` conflicts.
        // Neither can run a semantic check, and a histogram-only clean
        // result can be a false clean merge no check catches: in this
        // fixture ours deletes an if-wrapped `f0`, theirs moves and edits
        // it. Histogram merges it cleanly although one side deleted the
        // function the other edited; the semantic checks see nothing, and
        // only the entity merge knows it must conflict.
        let dir = "../../tests/fixtures/ts_wrapped_delete_vs_move_edit";
        let read = |f: &str| {
            std::fs::read_to_string(crate::test_support::manifest_dir().join(dir).join(f)).unwrap()
        };
        let (base, ours, theirs) = (read("base.ts"), read("ours.ts"), read("theirs.ts"));
        let git_merge = assert_histogram_only_clean(&base, &ours, &theirs);
        assert!(!breaks(
            Language::TypeScript,
            &base,
            &ours,
            &theirs,
            &git_merge.text
        ));
        let entity = run_with("f.ts", &base, &ours, &theirs, line::DiffAlgorithm::Myers);
        assert!(entity.outcome.conflicts() > 0, "{entity:?}");

        // The same text with no parser for its language, or over the size
        // limit: git merge-file's conflict stands for a Myers caller...
        let myers = line_only(&base, &ours, &theirs);
        let unsupported = run_with("f.txt", &base, &ours, &theirs, line::DiffAlgorithm::Myers);
        assert_eq!(
            unsupported.strategy,
            MergeStrategy::Line(FallbackReason::UnsupportedLanguage)
        );
        let small = MergeOptions {
            max_file_bytes: 16,
            ..MergeOptions::default()
        };
        let too_large =
            merge_files_report(Path::new("f.ts"), &base, &ours, &theirs, &small).unwrap();
        assert_eq!(
            too_large.strategy,
            MergeStrategy::Line(FallbackReason::TooLarge)
        );
        for r in [&unsupported, &too_large] {
            assert_eq!(r.outcome.text(), myers.text);
            assert!(r.outcome.conflicts() > 0);
        }
        // ...while a caller that merges like `git merge` (histogram, as the
        // merge driver does) gets exactly git merge's result.
        let driver = run_with(
            "f.txt",
            &base,
            &ours,
            &theirs,
            line::DiffAlgorithm::Histogram,
        );
        assert_eq!(driver.outcome, MergeOutcome::Clean(git_merge.text));
    }

    #[test]
    fn move_versus_delete_conflicts_whichever_diff_git_uses() {
        // bench-falseclean's relocation rule outranks "never worse than
        // git": when one side moved a unit the other deleted, git's clean
        // result (Myers or histogram) is not trusted.
        let base =
            "def f():\n    return t1\n\n\ndef g():\n    return 2\n\n\ndef h():\n    return 3\n";
        let deleted = "def g():\n    return 2\n\n\ndef h():\n    return 3\n";
        let moved = "def g():\n    return 2\n\n\ndef h():\n    return 3\n\n\nif FLAG:\n\n    def f():\n        return t1\n";
        for diff_algorithm in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            let line = line::MergeOptions {
                diff_algorithm,
                ..line::MergeOptions::default()
            };
            let opts = MergeOptions {
                line,
                ..MergeOptions::default()
            };
            for (ours, theirs) in [(deleted, moved), (moved, deleted)] {
                assert!(line_merge(base, ours, theirs, &line).is_clean());
                assert!(line_merge(base, ours, theirs, &histogram(&line)).is_clean());
                let r = merge_files_report(Path::new("m.py"), base, ours, theirs, &opts).unwrap();
                assert_eq!(r.outcome.conflicts(), 1, "{diff_algorithm:?}");
                assert_eq!(r.strategy, MergeStrategy::Entity);
            }
        }
    }

    #[test]
    fn git_false_clean_merges_the_entity_merge_catches_stay_conflicts() {
        // (name, base, ours, theirs): git's whole-file line merge (Myers,
        // or histogram as `git merge` runs it) is clean on each, but wrong.
        // Found by the yonk-ifd.2 property tests.
        let cases = [
            (
                // Theirs deletes `f2` (and adds a line to `f1` that `f2`
                // also has), ours adds a line to `f2`; git grafts ours' line
                // onto `f1`.
                "delete versus edit",
                "# generated\n\n\ndef f0(x):\n    v1 = 1\n    return x\n\n\ndef f1(x):\n    v2 = 2\n    return x\n\n\ndef f2(x):\n    x = x + 1\n    return x\n",
                "# generated\n\n\ndef f0(x):\n    v1 = 1\n    return x\n\n\ndef f1(x):\n    v2 = 2\n    return x\n\n\ndef f2(x):\n    x = x + 1\n    v3 = 3\n    return x\n",
                "# generated\n\n\ndef f0(x):\n    v1 = 1\n    return x\n\n\ndef f1(x):\n    v2 = 2\n    x = x + 1\n    return x\n",
            ),
            (
                // Both edit `f1`; merged alone, its edits conflict. The
                // whole-file histogram merge lines them up differently
                // (theirs' edit to `f0` shifts the alignment) and comes out
                // clean.
                "overlapping edits",
                "# generated\n\n\ndef f0(x):\n    v1 = 1\n    return x\n\n\ndef f1(x):\n    v2 = 2\n    x = x + 1\n    x = x + 1\n    x = x + 1\n    return x\n",
                "# generated\n\n\ndef f0(x):\n    v1 = 1\n    return x\n\n\ndef f1(x):\n    v2 = 2\n    v4 = 4\n    x = x + 1\n    x = x + 1\n    return x\n",
                "# generated\n\n\ndef f0(x):\n    v3 = 3\n    return x\n\n\ndef f1(x):\n    x = x + 1\n    v2 = 2\n    x = x + 1\n    x = x + 1\n    return x\n",
            ),
        ];
        for (name, base, ours, theirs) in cases {
            let git_merge = line_merge(base, ours, theirs, &histogram(&Default::default()));
            assert!(
                line_only(base, ours, theirs).is_clean() || git_merge.is_clean(),
                "{name}"
            );
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let r = run("m.py", base, o, t);
                assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
                assert_eq!(r.strategy, MergeStrategy::Entity, "{name}");
                // Caught on structure, not by a semantic check: counted as
                // a refused clean merge, not a break (bead yonk-k4fz).
                assert_eq!(r.breaks, 0, "{name}: {r:?}");
                assert!(r.refused_clean, "{name}: {r:?}");
            }
        }
    }

    #[test]
    fn python_append_to_a_moved_function_never_lands_in_a_near_copy() {
        // Found by the property test of yonk-eije: one side moves `f`'s body
        // into `d0`, the other appends to `f`, and git's line merge can put
        // the new line in `g`, a near-copy of `f`.
        let step = |ids: &[&str]| {
            ids.iter()
                .map(|l| format!("    step(\"{l}\")\n"))
                .collect::<String>()
        };
        let g = format!("def g():\n{}\n", step(&["g0", "f1", "f2", "f3"]));
        let f = format!("def f():\n{}", step(&["f0", "f1", "f2", "f3"]));
        let base = format!("def d0():\n{}\n{g}{f}\n", step(&["a0", "a1"]));
        let edited = format!(
            "def d0():\n{}\n{g}{f}{}\n",
            step(&["a0", "a1"]),
            step(&["new"])
        );
        for at in 0..=2 {
            let moved_with = |body: &[&str]| {
                let mut d0 = vec!["a0", "a1"];
                d0.splice(at..at, body.iter().copied());
                format!("def d0():\n{}\n{g}", step(&d0))
            };
            let moved = moved_with(&["f0", "f1", "f2", "f3"]);
            let want = moved_with(&["f0", "f1", "f2", "f3", "new"]);
            for (o, t) in [(&moved, &edited), (&edited, &moved)] {
                if at > 0 {
                    // Git is clean here, and wrong.
                    let git = line_only(&base, o, t);
                    assert!(git.is_clean(), "at {at}");
                    let in_g = git.text.split("def g():").nth(1).unwrap_or("");
                    assert!(in_g.contains("step(\"new\")"), "at {at}: {}", git.text);
                }
                let r = run("m.py", &base, o, t);
                if let MergeOutcome::Clean(got) = &r.outcome {
                    assert_eq!(got.trim_end(), want.trim_end(), "at {at}: {r:?}");
                }
            }
        }
    }

    #[test]
    fn python_append_follows_the_moved_body() {
        // No near-copy: git puts the appended line in the moved body, and
        // `moved::moved_edit` accepts that.
        let f = "    step(\"f0\")\n    step(\"f1\")\n    step(\"f2\")\n";
        let d0 = "def d0():\n    step(\"a0\")\n    step(\"a1\")\n";
        let base = format!("{d0}\ndef f():\n{f}");
        let edited = format!("{base}    step(\"new\")\n");
        let moved = format!("{d0}{f}");
        let want = format!("{moved}    step(\"new\")\n");
        for (o, t) in [(&moved, &edited), (&edited, &moved)] {
            let r = run("m.py", &base, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
        }
    }

    /// `d0`, `g` (when there is one) and `f`, one `step("x")` per line.
    fn stub_file(path: &str, d0: &[&str], g: Option<&[&str]>, f: &[&str]) -> String {
        let (head, open, indent, semi, end) = match path {
            "m.ts" => ("function ", "() {", "  ", ";", "}\n"),
            "m.py" => ("def ", "():", "    ", "", ""),
            _ => ("func ", "() {", "\t", "", "}\n"),
        };
        let mut s = String::from(if path == "m.go" { "package p\n\n" } else { "" });
        for (name, body) in [("d0", Some(d0)), ("g", g), ("f", Some(f))] {
            let Some(body) = body else { continue };
            s.push_str(&format!("{head}{name}{open}\n"));
            for l in body {
                s.push_str(&format!("{indent}step(\"{l}\"){semi}\n"));
            }
            s.push_str(&format!("{end}\n"));
        }
        s
    }

    /// Base, the mover's and the editor's version, and both applied: `f`'s
    /// body moves into `d0` at `at`, leaving a stub; line `i` of `f` changes.
    fn move_into_stub(path: &str, g: Option<&[&str]>, at: usize, i: usize) -> [String; 4] {
        let f = ["f0", "f1", "f2", "f3", "f4", "f5"];
        let mut new = f;
        new[i] = "new";
        let a = ["a0", "a1"];
        let d0 = |body: &[&'static str]| [&a[..at], body, &a[at..]].concat();
        [
            stub_file(path, &a, g, &f),
            stub_file(path, &d0(&f), g, &["stub"]),
            stub_file(path, &a, g, &new),
            stub_file(path, &d0(&new), g, &["stub"]),
        ]
    }

    #[test]
    fn edit_to_a_body_moved_into_another_function_never_lands_in_a_near_copy() {
        // Found by the property test of yonk-eije: the move leaves a stub,
        // so no definition is added, deleted or renamed, and git's line
        // merge can put the edit in `g`, a near-copy of `f`.
        let g = ["f0", "f1", "f2", "g0", "f4", "f5"];
        for (path, must_go_wrong) in [("m.ts", true), ("m.py", true), ("m.go", false)] {
            let mut wrong = 0;
            for (at, i) in (0..=2).flat_map(|at| (0..=5).map(move |i| (at, i))) {
                let [base, moved, edited, want] = move_into_stub(path, Some(&g), at, i);
                for (o, t) in [(&moved, &edited), (&edited, &moved)] {
                    let r = run(path, &base, o, t);
                    if let MergeOutcome::Clean(got) = &r.outcome {
                        assert_eq!(got, &want, "{path} at {at}, line {i}: {r:?}");
                    }
                    let git = line_only(&base, o, t);
                    if git.is_clean() && git.text != want {
                        wrong += 1;
                        assert!(r.outcome.conflicts() > 0, "{path} at {at}, line {i}: {r:?}");
                        assert_eq!(r.strategy, MergeStrategy::Entity);
                        assert!(r.refused_clean, "{path} at {at}, line {i}: {r:?}");
                    }
                }
            }
            assert!(wrong > 0 || !must_go_wrong, "{path}: git is never wrong");
        }
    }

    #[test]
    fn edit_follows_a_body_moved_into_another_function() {
        // No near-copy: git puts the edit in the moved body, and
        // `moved::moved_edit` accepts that.
        for path in ["m.ts", "m.py", "m.go"] {
            for (at, i) in (0..=2).flat_map(|at| (1..=4).map(move |i| (at, i))) {
                let [base, moved, edited, want] = move_into_stub(path, None, at, i);
                for (o, t) in [(&moved, &edited), (&edited, &moved)] {
                    let r = run(path, &base, o, t);
                    let shown = format!("{path} at {at}, line {i}: {r:?}");
                    assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{shown}");
                    assert_eq!(r.strategy, MergeStrategy::GitIdentical, "{shown}");
                }
            }
        }
    }

    #[test]
    fn python_edit_to_a_folded_statement_after_a_deleted_function() {
        // The `for` folds into `helper`'s unit. One side replaces `helper`,
        // the other edits only the `for`: `helper`'s own code did not
        // change, so git's clean result stands.
        let suites = "\n\nfor suite in SUITES:\n    run(suite)\n    report(1)\n";
        let base = format!("def keep():\n    return 0\n\n\ndef helper():\n    return 1\n{suites}");
        let replaced = format!(
            "def keep():\n    return 0\n\n\ndef assist(n):\n    factor = compute(n)\n    return factor * 2\n{suites}"
        );
        let edited = base.replace("report(1)", "report(2)");
        let want = replaced.replace("report(1)", "report(2)");
        for (o, t) in [(&replaced, &edited), (&edited, &replaced)] {
            let r = run("m.py", &base, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{r:?}");
            // The entity merge conflicted and `entity_caught` let git's
            // result through.
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::EntityConflict)
            );
        }
    }

    #[test]
    fn own_code_kept_compares_the_definition_alone() {
        let was = "def f():\n    a()\n    b()\n";
        for (name, is, kept) in [
            ("identical", was.to_owned(), true),
            ("trailing newline", format!("{was}\n"), true),
            ("no final newline", was.trim_end().to_owned(), true),
            ("comment above", format!("# f does X\n{was}"), true),
            ("line appended", format!("{was}    c()\n"), false),
            ("line changed", was.replace("a()", "z()"), false),
            ("made async", format!("async {was}"), false),
            ("line removed", was.replace("    b()\n", ""), false),
        ] {
            assert_eq!(own_code_kept(was, &is), kept, "{name}");
        }
    }

    #[test]
    fn rename_the_matcher_missed_versus_edit_takes_git_result() {
        // Found by `never_worse_than_git`: theirs renames `u2` (and adds a
        // function before it, so the `describe` calls folded into its unit
        // move), ours edits `u2`'s body. Git merges the edit into the
        // renamed function; so does Yonk.
        let describes = "describe('u0', function(){\n  it('t', function(){\n    v0;\n  })\n})\n\n";
        let base = format!("{describes}function u2() {{\n  v2x0;\n  v2x1;\n  v2x2;\n}}\n");
        let ours = base.replace("v2x2;", "v2x2_o;");
        let theirs = format!(
            "{describes}function added() {{\n  n;\n}}\n\nfunction u2_t() {{\n  v2x0;\n  v2x1;\n  v2x2;\n}}\n"
        );
        let git = line_only(&base, &ours, &theirs);
        assert!(git.is_clean());
        let r = run("m.js", &base, &ours, &theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{r:?}");
    }

    mod never_worse_than_git {
        //! Property: for random 3-way inputs (functions and repeated
        //! top-level statements in JS, Python and Go; each side keeps,
        //! edits, deletes, renames or adds units), if `git merge-file` is
        //! clean, Yonk is clean, and likewise for `git merge`'s histogram
        //! line merge. The exceptions are real breaks git merges silently:
        //! its clean result fails a semantic check, one side deleted a
        //! function whose code the other edited, or (histogram only) both
        //! edited one function and its edits conflict when merged alone. Uses the real `git
        //! merge-file` when git is installed, and Yonk's line merge (which
        //! matches it) as well.
        use super::*;
        use proptest::prelude::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Lang {
            Js,
            Py,
            Go,
        }

        /// One unit: a function (`func`) or a top-level statement, with its
        /// name and body lines.
        #[derive(Debug, Clone)]
        struct Unit {
            func: bool,
            name: String,
            body: Vec<String>,
        }

        fn render(lang: Lang, units: &[Unit]) -> String {
            let mut parts = Vec::new();
            if lang == Lang::Go {
                parts.push("package p\n".to_owned());
            }
            for u in units {
                let mut s = String::new();
                match (lang, u.func) {
                    (Lang::Js, true) => {
                        s += &format!("function {}() {{\n", u.name);
                        for l in &u.body {
                            s += &format!("  {l};\n");
                        }
                        s += "}\n";
                    }
                    (Lang::Js, false) => {
                        s += &format!(
                            "describe('{}', function(){{\n  it('t', function(){{\n",
                            u.name
                        );
                        for l in &u.body {
                            s += &format!("    {l};\n");
                        }
                        s += "  })\n})\n";
                    }
                    (Lang::Py, true) => {
                        s += &format!("def {}():\n", u.name);
                        for l in &u.body {
                            s += &format!("    {l}\n");
                        }
                    }
                    (Lang::Py, false) => {
                        s += &format!("register(\"{}\", [\n", u.name);
                        for l in &u.body {
                            s += &format!("    \"{l}\",\n");
                        }
                        s += "])\n";
                    }
                    (Lang::Go, true) => {
                        s += &format!("func {}() {{\n", u.name);
                        for l in &u.body {
                            s += &format!("\t_ = \"{l}\"\n");
                        }
                        s += "}\n";
                    }
                    (Lang::Go, false) => {
                        s += &format!("var {} = []string{{\n", u.name);
                        for l in &u.body {
                            s += &format!("\t\"{l}\",\n");
                        }
                        s += "}\n";
                    }
                }
                parts.push(s);
            }
            parts.join(if lang == Lang::Py { "\n\n" } else { "\n" })
        }

        /// Apply one side's ops: per unit, 0-3 keep, 4 edit a line, 5 edit
        /// the last line, 6 delete, 7 rename, 8 add a unit after it.
        fn edit(units: &[Unit], ops: &[(u8, u8)], side: &str) -> Vec<Unit> {
            let mut out = Vec::new();
            for (i, u) in units.iter().enumerate() {
                let (op, arg) = ops.get(i).copied().unwrap_or((0, 0));
                let mut u = u.clone();
                match op {
                    4 | 5 => {
                        let j = if op == 5 {
                            u.body.len() - 1
                        } else {
                            arg as usize % u.body.len()
                        };
                        u.body[j] = format!("{}_{side}{arg}", u.body[j]);
                    }
                    6 => continue,
                    7 => u.name = format!("{}_{side}", u.name),
                    _ => {}
                }
                out.push(u);
                if op == 8 {
                    out.push(Unit {
                        func: arg % 2 == 0,
                        name: format!("new_{side}{i}"),
                        body: vec![format!("n_{side}{i}"), format!("m_{side}{i}")],
                    });
                }
            }
            out
        }

        /// The real `git merge-file`'s verdict, or `None` without git.
        fn git_merge_file_clean(base: &str, ours: &str, theirs: &str) -> Option<bool> {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "yonk-never-worse-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).ok()?;
            let files = [("o", ours), ("b", base), ("t", theirs)];
            for (f, text) in files {
                std::fs::write(dir.join(f), text).ok()?;
            }
            let status = std::process::Command::new("git")
                .current_dir(&dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", dir.join("none"))
                .args(["merge-file", "-q", "-p", "o", "b", "t"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            let _ = std::fs::remove_dir_all(&dir);
            // 0: clean, 1..=127: conflicts, anything else: git failed.
            match status.ok()?.code()? {
                0 => Some(true),
                1..=127 => Some(false),
                _ => None,
            }
        }

        fn ops() -> impl Strategy<Value = Vec<(u8, u8)>> {
            proptest::collection::vec((0u8..9, any::<u8>()), 6)
        }

        #[test]
        fn js_describe_it_blocks_merge_like_git() {
            // yonk-g7fs: a random run once failed on a JS input with
            // `describe(...)`/`it(...)` blocks (seed cc 75779444..., never
            // saved). It does not reproduce on main since yonk-slg.27; an
            // exhaustive sweep of JS inputs with up to 3 units (and 3M
            // random ones with 4 to 6) found no failure. This pins the
            // family: describe-only and function-then-describe files,
            // each side doing nothing or one op (edit, edit last line,
            // delete, rename, add a function or a describe after) to one
            // unit, checked against git merge-file and `git merge`.
            let one_op = [(4, 1), (5, 0), (6, 0), (7, 0), (8, 0), (8, 1)];
            let mut sides = vec![vec![]];
            for unit in 0..3 {
                for op in one_op {
                    let mut ops = vec![(0, 0); 3];
                    ops[unit] = op;
                    sides.push(ops);
                }
            }
            for kinds in [[false, false, false], [true, false, false]] {
                for o in &sides {
                    for t in &sides {
                        let r = check(Lang::Js, &kinds, o, t);
                        assert!(r.is_ok(), "Js {kinds:?} {o:?} {t:?}: {r:?}");
                    }
                }
            }
        }

        #[test]
        fn both_delete_a_function_and_ours_deletes_a_describe_block() {
            // yonk-azan (and duplicate yonk-hxat): JS, kinds = [func, func,
            // describe, describe]; both delete `u1`, ours also deletes the
            // `describe('u3')` block. Once a whole-file conflict where git
            // was clean. Ours may also keep or edit `u0` and `u2`; theirs
            // does anything to `u0`, `u2` and `u3`. Whenever either git line
            // merge is clean and passes the semantic checks, Yonk is clean.
            let units: Vec<Unit> = [true, true, false, false]
                .iter()
                .enumerate()
                .map(|(i, &func)| Unit {
                    func,
                    name: format!("u{i}"),
                    body: (0..3).map(|j| format!("v{i}x{j}")).collect(),
                })
                .collect();
            let base = render(Lang::Js, &units);
            let language = Language::from_path(Path::new("m.js")).unwrap();
            // keep, edit a line, edit the last line, delete, rename, add a
            // function after, add a describe block after.
            let any_op = [(0, 0), (4, 1), (5, 0), (6, 0), (7, 0), (8, 0), (8, 1)];
            let mut checked = 0;
            for o0 in [(0, 0), (4, 0)] {
                for o2 in [(0, 0), (4, 2)] {
                    let ours = render(Lang::Js, &edit(&units, &[o0, (6, 0), o2, (6, 0)], "o"));
                    for t0 in any_op {
                        for t2 in any_op {
                            for t3 in any_op {
                                let theirs_ops = [t0, (6, 0), t2, t3];
                                let theirs = render(Lang::Js, &edit(&units, &theirs_ops, "t"));
                                let myers = line_only(&base, &ours, &theirs);
                                let hist = line_merge(
                                    &base,
                                    &ours,
                                    &theirs,
                                    &histogram(&Default::default()),
                                );
                                let git_clean = [&myers, &hist].iter().any(|g| {
                                    g.is_clean()
                                        && !breaks(language, &base, &ours, &theirs, &g.text)
                                });
                                if !git_clean {
                                    continue;
                                }
                                checked += 1;
                                let r = run("m.js", &base, &ours, &theirs);
                                assert_eq!(
                                    r.outcome.conflicts(),
                                    0,
                                    "ours {:?}, theirs {theirs_ops:?}\n--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}--- merged\n{}",
                                    [o0, (6, 0), o2, (6, 0)],
                                    r.outcome.text()
                                );
                            }
                        }
                    }
                }
            }
            assert!(checked >= 30, "only {checked} inputs were clean for git");

            // The plainest instance: theirs only deletes `u1`. Git's result
            // is ours; so is Yonk's.
            let ours = render(
                Lang::Js,
                &edit(&units, &[(0, 0), (6, 0), (0, 0), (6, 0)], "o"),
            );
            let theirs = render(Lang::Js, &edit(&units, &[(0, 0), (6, 0)], "t"));
            let git = line_only(&base, &ours, &theirs);
            assert_eq!(git.text, ours);
            let r = run("m.js", &base, &ours, &theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(ours), "{r:?}");
        }

        #[test]
        fn both_delete_a_python_function_and_theirs_edits_a_later_call() {
            // yonk-o8cr: the shrunk case of seed `cc c348764a...` (found
            // while building yonk-07a). Python, kinds = [func, call, func,
            // call, call]; both delete `u2`, theirs edits the first line of
            // `register("u4", ...)`. Git merge-file is clean; so is Yonk.
            // Run in every language, as `known_shapes_merge_like_git` does.
            let kinds = [true, false, true, false, false];
            let ours = [(0, 0), (0, 0), (6, 0), (0, 0), (0, 0), (0, 0)];
            let theirs = [(0, 0), (0, 0), (6, 0), (0, 0), (4, 0), (0, 0)];
            for lang in [Lang::Py, Lang::Js, Lang::Go] {
                let r = check(lang, &kinds, &ours, &theirs);
                assert!(r.is_ok(), "{lang:?}: {r:?}");
            }
            // The Python input itself: git's line merge is clean, and Yonk
            // gives git's result (both deletions, theirs' edit).
            let units: Vec<Unit> = kinds
                .iter()
                .enumerate()
                .map(|(i, &func)| Unit {
                    func,
                    name: format!("u{i}"),
                    body: (0..3).map(|j| format!("v{i}x{j}")).collect(),
                })
                .collect();
            let base = render(Lang::Py, &units);
            let o = render(Lang::Py, &edit(&units, &ours, "o"));
            let t = render(Lang::Py, &edit(&units, &theirs, "t"));
            let git = line_only(&base, &o, &t);
            assert!(git.is_clean(), "{}", git.text);
            let r = run("m.py", &base, &o, &t);
            assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{r:?}");
        }

        #[test]
        fn both_delete_u1_and_ours_adds_a_function_after_a_describe() {
            // yonk-kjk3: a random seed once failed with JS, kinds = [func,
            // func, describe, describe], ours_ops = [keep, delete, (8, 44),
            // ..], theirs_ops = [keep, delete, ..]: both delete `u1`, ours
            // adds a function after `describe('u2')`; Yonk added a conflict
            // over `git merge-file`. The report cut off the rest of the ops,
            // so this pins every op for ours' `u3` and theirs' `u2`, `u3`,
            // both ways round, in JS (the reported case: every language).
            use Lang::{Go, Js, Py};
            const K: (u8, u8) = (0, 0);
            const DEL: (u8, u8) = (6, 0);
            let kinds = [true, true, false, false];
            let any_op = [
                K,
                (4, 0),
                (4, 1),
                (4, 2),
                (5, 0),
                DEL,
                (7, 0),
                (8, 0),
                (8, 1),
            ];
            // The reported case itself, the rest of its ops kept.
            for lang in [Js, Py, Go] {
                let r = check(lang, &kinds, &[K, DEL, (8, 44)], &[K, DEL]);
                assert!(r.is_ok(), "{lang:?}: {r:?}");
            }
            let lang = Js;
            for o3 in any_op {
                let ours = [K, DEL, (8, 44), o3];
                for t2 in any_op {
                    for t3 in any_op {
                        let theirs = [K, DEL, t2, t3];
                        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                            let r = check(lang, &kinds, o, t);
                            assert!(r.is_ok(), "{lang:?} ours {o:?} theirs {t:?}: {r:?}");
                        }
                    }
                }
            }
        }

        type Case = (Lang, Vec<bool>, Vec<(u8, u8)>, Vec<(u8, u8)>);

        fn cases() -> impl Strategy<Value = Case> {
            (
                prop_oneof![Just(Lang::Js), Just(Lang::Py), Just(Lang::Go)],
                proptest::collection::vec(any::<bool>(), 2..7),
                ops(),
                ops(),
            )
        }

        /// The property for one input: `kinds` says which base units are
        /// functions, each side's ops are applied to them by `edit`.
        fn check(
            lang: Lang,
            kinds: &[bool],
            ours_ops: &[(u8, u8)],
            theirs_ops: &[(u8, u8)],
        ) -> Result<(), TestCaseError> {
            let units: Vec<Unit> = kinds
                .iter()
                .enumerate()
                .map(|(i, &func)| Unit {
                    func,
                    name: format!("u{i}"),
                    body: (0..3).map(|j| format!("v{i}x{j}")).collect(),
                })
                .collect();
            let base = render(lang, &units);
            let ours = render(lang, &edit(&units, ours_ops, "o"));
            let theirs = render(lang, &edit(&units, theirs_ops, "t"));
            let path = match lang {
                Lang::Js => "m.js",
                Lang::Py => "m.py",
                Lang::Go => "m.go",
            };
            let myers = line_only(&base, &ours, &theirs);
            let real = git_merge_file_clean(&base, &ours, &theirs);
            if let Some(real) = real {
                // Yonk's line merge is git merge-file's.
                prop_assert_eq!(real, myers.is_clean());
            }
            let r = run(path, &base, &ours, &theirs);
            // A function one side deleted and the other edited: git's
            // line merge may graft the edit onto a neighbour, a false
            // clean merge; the conflict is right.
            let op = |ops: &[(u8, u8)], i: usize| ops.get(i).map_or(0, |o| o.0);
            let delete_vs_edit = units.iter().enumerate().any(|(i, u)| {
                let (o, t) = (op(ours_ops, i), op(theirs_ops, i));
                u.func && ((o == 6 && matches!(t, 4 | 5)) || (t == 6 && matches!(o, 4 | 5)))
            });
            // Both edited one function: `git merge` (histogram) may line
            // up edits that conflict when merging that function alone.
            let both_edit = units.iter().enumerate().any(|(i, u)| {
                u.func && matches!(op(ours_ops, i), 4 | 5) && matches!(op(theirs_ops, i), 4 | 5)
            });
            let language = Language::from_path(Path::new(path)).unwrap();
            if myers.is_clean() && r.outcome.conflicts() > 0 && !delete_vs_edit {
                prop_assert!(
                    breaks(language, &base, &ours, &theirs, &myers.text),
                    "added a conflict over git merge-file ({:?})\n--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
            }
            // The same against `git merge`'s histogram line merge.
            let hist = line_merge(&base, &ours, &theirs, &histogram(&Default::default()));
            if hist.is_clean() && r.outcome.conflicts() > 0 && !delete_vs_edit && !both_edit {
                prop_assert!(
                    breaks(language, &base, &ours, &theirs, &hist.text),
                    "added a conflict over git merge ({:?})\n--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
            }
            Ok(())
        }

        /// The seeds CI runs on every change, so a PR only fails for what
        /// it broke. `PROPTEST_RNG_SEED=<n>` runs that one seed instead, and
        /// `YONK_PROPTEST_RANDOM=1` one fresh random seed (named in the
        /// failure): the non-blocking `Proptest (random seeds)` workflow
        /// does, to find new shapes.
        const SEEDS: [u64; 4] = [0x5eed_0001, 0x5eed_0002, 0x6a7e_c0de, 0x0bad_5eed];

        fn seeds() -> Vec<proptest::test_runner::RngSeed> {
            use proptest::test_runner::RngSeed;
            let base = ProptestConfig::default();
            if matches!(base.rng_seed, RngSeed::Fixed(_)) {
                vec![base.rng_seed]
            } else if std::env::var_os("YONK_PROPTEST_RANDOM").is_some() {
                // A fresh seed, printed on failure: replay it with
                // `PROPTEST_RNG_SEED=<seed>`.
                use std::hash::{BuildHasher, Hasher};
                let mut h = std::collections::hash_map::RandomState::new().build_hasher();
                h.write_u128(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_nanos()),
                );
                vec![RngSeed::Fixed(h.finish())]
            } else {
                SEEDS.iter().map(|&s| RngSeed::Fixed(s)).collect()
            }
        }

        #[test]
        fn clean_for_git_merge_file_is_clean_for_yonk() {
            use proptest::test_runner::TestRunner;
            for seed in seeds() {
                // 256 cases per seed unless PROPTEST_CASES says otherwise.
                let config = ProptestConfig {
                    rng_seed: seed,
                    // Replays merge.txt's saved cases first.
                    source_file: Some(file!()),
                    ..ProptestConfig::default()
                };
                let mut runner = TestRunner::new(config);
                if let Err(e) =
                    runner.run(&cases(), |(lang, kinds, o, t)| check(lang, &kinds, &o, &t))
                {
                    panic!("PROPTEST_RNG_SEED={seed}: {e}");
                }
            }
        }

        /// Empty containers (bead yonk-0qhx7): functions, classes or `impl`
        /// blocks without members, and containers with members, in TS, Java
        /// and Rust. The deleted, empty and bare-closer lines around them
        /// are where git's line merge and the units disagree.
        mod containers {
            use super::*;
            use std::collections::BTreeMap;

            #[derive(Debug, Clone, Copy, PartialEq)]
            enum Lang {
                Ts,
                Java,
                Rust,
            }

            impl Lang {
                fn path(self) -> &'static str {
                    match self {
                        Lang::Ts => "m.ts",
                        Lang::Java => "M.java",
                        Lang::Rust => "m.rs",
                    }
                }
            }

            /// A function or method: its name and body lines.
            type Func = (String, Vec<String>);

            /// A top-level definition: a function (in Java a class with one
            /// method), or a container with its members.
            #[derive(Debug, Clone, PartialEq)]
            struct Item {
                name: String,
                func: Option<Vec<String>>,
                members: Vec<Func>,
            }

            impl Item {
                fn func(name: String) -> Self {
                    let body = lines_of(&name);
                    Item {
                        name,
                        func: Some(body),
                        members: vec![],
                    }
                }

                fn container(name: String, members: usize) -> Self {
                    // Repeated `impl`s have distinct members.
                    let member = |j| {
                        let m = format!("{}_m{j}", name.to_lowercase());
                        (m.clone(), lines_of(&m))
                    };
                    Item {
                        members: (0..members).map(member).collect(),
                        func: None,
                        name,
                    }
                }
            }

            fn lines_of(name: &str) -> Vec<String> {
                (0..3).map(|j| format!("{name}_x{j}")).collect()
            }

            fn render(lang: Lang, items: &[Item], blank: bool) -> String {
                let func = |pad: &str, head: String, body: &[String]| {
                    let body: String = body.iter().map(|l| format!("{pad}  {l}();\n")).collect();
                    format!("{pad}{head}() {{\n{body}{pad}}}\n")
                };
                let parts: Vec<String> = items
                    .iter()
                    .map(|i| {
                        let n = &i.name;
                        match (&i.func, lang) {
                            (Some(b), Lang::Ts) => return func("", format!("function {n}"), b),
                            (Some(b), Lang::Rust) => return func("", format!("fn {n}"), b),
                            (Some(b), Lang::Java) => {
                                let m = func("  ", format!("void f{n}"), b);
                                return format!("class {n} {{\n{m}}}\n");
                            }
                            (None, _) => {}
                        }
                        let (keyword, member) = match lang {
                            Lang::Ts => ("class", ""),
                            Lang::Java => ("class", "void "),
                            Lang::Rust => ("impl", "fn "),
                        };
                        let members: String = i
                            .members
                            .iter()
                            .map(|(m, b)| func("  ", format!("{member}{m}"), b))
                            .collect();
                        format!("{keyword} {n} {{\n{members}}}\n")
                    })
                    .collect();
                parts.join(if blank { "\n" } else { "" })
            }

            /// Every definition in `text`: its scoped name and its lines
            /// without blank and closer lines, with how often it occurs.
            fn summary(lang: Lang, text: &str) -> Option<BTreeMap<(String, String), usize>> {
                let language = Language::from_path(Path::new(lang.path())).unwrap();
                let mut out = BTreeMap::new();
                for e in crate::parse::parse_entities(language, text).ok()? {
                    if e.kind == EntityKind::Interstitial {
                        continue;
                    }
                    let code: Vec<&str> = text[e.span.clone()]
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && *l != "}")
                        .collect();
                    let key = (family(&e.name).to_owned(), code.join("\n"));
                    *out.entry(key).or_default() += 1;
                }
                Some(out)
            }

            /// One side: what became of each base item (`None`: deleted),
            /// the file, and the items it added.
            struct Edited {
                kept: Vec<Option<Item>>,
                file: Vec<Item>,
                added: Vec<Item>,
            }

            /// Per item, 0-2 keep, 3 edit a line (an empty container gets a
            /// member), 4-5 delete, 6 rename, 7 add a definition after it,
            /// 8 add one before it, 9 append a member, 10 replace it with one.
            fn edit(items: &[Item], ops: &[(u8, u8)], side: &str) -> Edited {
                let mut out = Edited {
                    kept: vec![],
                    file: vec![],
                    added: vec![],
                };
                for (i, item) in items.iter().enumerate() {
                    let (op, arg) = ops.get(i).copied().unwrap_or((0, 0));
                    let mut item = item.clone();
                    let new = match arg % 3 {
                        0 => Item::func(format!("n{side}{i}")),
                        1 => Item::container(format!("N{side}{i}"), 0),
                        _ => Item::container(format!("N{side}{i}"), 1),
                    };
                    let arg = arg as usize;
                    let members = item.members.len();
                    match op {
                        3 if item.func.is_some() || members > 0 => {
                            let body = match &mut item.func {
                                Some(body) => body,
                                None => &mut item.members[arg % members].1,
                            };
                            let line = &mut body[arg / 2 % 3];
                            *line = format!("{line}_{side}");
                        }
                        3 | 9 if item.func.is_none() => {
                            let m = format!("a{side}{i}");
                            item.members.push((m.clone(), lines_of(&m)));
                        }
                        4 | 5 => {
                            out.kept.push(None);
                            continue;
                        }
                        10 => {
                            out.kept.push(None);
                            out.file.push(new.clone());
                            out.added.push(new);
                            continue;
                        }
                        6 => item.name = format!("{}_{side}", item.name),
                        8 => {
                            out.file.push(new.clone());
                            out.added.push(new.clone());
                        }
                        _ => {}
                    }
                    out.kept.push(Some(item.clone()));
                    out.file.push(item);
                    if op == 7 {
                        out.file.push(new.clone());
                        out.added.push(new);
                    }
                }
                out
            }

            fn pick<T: PartialEq + Clone>(b: &T, o: &T, t: &T) -> Option<T> {
                if o == b {
                    Some(t.clone())
                } else if t == b || o == t {
                    Some(o.clone())
                } else {
                    None
                }
            }

            fn pick_lines(b: &[String], o: &[String], t: &[String]) -> Option<Vec<String>> {
                (0..b.len()).map(|i| pick(&b[i], &o[i], &t[i])).collect()
            }

            /// Both sides' edits to one item, or `None` if they clash.
            fn merge_item(b: &Item, o: &Item, t: &Item) -> Option<Item> {
                let n = b.members.len();
                let mut members = Vec::new();
                for (i, (name, body)) in b.members.iter().enumerate() {
                    let body = pick_lines(body, &o.members[i].1, &t.members[i].1)?;
                    members.push((name.clone(), body));
                }
                members.extend(o.members[n..].iter().chain(&t.members[n..]).cloned());
                Some(Item {
                    name: pick(&b.name, &o.name, &t.name)?,
                    func: match (&b.func, &o.func, &t.func) {
                        (Some(b), Some(o), Some(t)) => Some(pick_lines(b, o, t)?),
                        _ => None,
                    },
                    members,
                })
            }

            /// The definitions both sides' edits give, in no useful order,
            /// or `None` if the edits clash (one side deleted what the other
            /// changed, or both changed one line or name).
            fn merged(base: &[Item], o: &Edited, t: &Edited) -> Option<Vec<Item>> {
                let mut out = Vec::new();
                for (b, sides) in base.iter().zip(o.kept.iter().zip(&t.kept)) {
                    match sides {
                        (Some(o), Some(t)) => out.push(merge_item(b, o, t)?),
                        (None, Some(k)) | (Some(k), None) if k != b => return None,
                        _ => {}
                    }
                }
                out.extend(o.added.iter().chain(&t.added).cloned());
                Some(out)
            }

            /// Whether the texts don't tell the edits: an empty container has
            /// only its name. So renaming one reads as deleting it and adding
            /// another, deleting `K0` and adding or renaming another container
            /// reads as renaming `K0`, and deleting one of two `impl K0` as
            /// deleting the other. That matters when the other side changed or
            /// deleted that container.
            fn ambiguous(base: &[Item], o: &Edited, t: &Edited) -> bool {
                let empty = |i: &Item| i.func.is_none() && i.members.is_empty();
                let changed = |s: &Edited, i: usize| s.kept[i].as_ref() != Some(&base[i]);
                let named = |s: &Edited, i: usize| {
                    s.kept[i].as_ref().is_some_and(|k| k.name == base[i].name)
                };
                [(o, t), (t, o)].into_iter().any(|(a, b)| {
                    let new_container = b
                        .file
                        .iter()
                        .any(|f| f.func.is_none() && base.iter().all(|i| i.name != f.name));
                    base.iter().enumerate().any(|(i, item)| {
                        let copies = || (0..base.len()).filter(|&j| base[j].name == item.name);
                        let twin_changed = copies().count() > 1 && copies().any(|j| changed(b, j));
                        empty(item)
                            && changed(a, i)
                            && (twin_changed || (!named(b, i) && new_container))
                    })
                })
            }

            /// Known gap with another cause, on main before yonk-0qhx7: a false
            /// clean merge. Only for results that don't rest on the trust in
            /// empty containers (`TRUSTED_EMPTY`), which are those main had
            /// before; it never excuses one that does. One side changed a container with members that
            /// the other deleted while adding or renaming another container,
            /// or keeping another `impl` of that name: the change can land
            /// in the other container.
            fn grafted(lang: Lang, base: &[Item], o: &Edited, t: &Edited) -> bool {
                let container = |i: &Item| i.func.is_none() || lang == Lang::Java;
                [(o, t), (t, o)].into_iter().any(|(a, b)| {
                    let new = b
                        .file
                        .iter()
                        .any(|f| container(f) && base.iter().all(|i| i.name != f.name));
                    base.iter().enumerate().any(|(i, item)| {
                        let copies = base.iter().filter(|c| c.name == item.name).count();
                        container(item)
                            && (new || copies > 1)
                            && b.kept[i].is_none()
                            && a.kept[i].as_ref().is_some_and(|k| k != item)
                    })
                })
            }

            /// Known gap, also older and excused the same way: a false clean
            /// merge without any empty container. One side appended a member
            /// to a container and deleted the item after it, and the other
            /// added a container between the two: the member can land there.
            fn appended_beside_added(lang: Lang, base: &[Item], o: &Edited, t: &Edited) -> bool {
                let container = |i: &Item| i.func.is_none() || lang == Lang::Java;
                [(o, t), (t, o)].into_iter().any(|(a, b)| {
                    (1..base.len()).any(|i| {
                        let appended = a.kept[i - 1]
                            .as_ref()
                            .is_some_and(|k| k.members.len() > base[i - 1].members.len());
                        let after = b.kept[i - 1].as_ref().and_then(|k| {
                            let at = b.file.iter().position(|f| f == k)?;
                            b.file.get(at + 1)
                        });
                        appended
                            && a.kept[i].is_none()
                            && after.is_some_and(|f| container(f) && b.added.contains(f))
                    })
                })
            }

            /// Known gap, also older: a false clean entity merge. One side
            /// renamed a container that has members, and they can land in a
            /// container added beside it.
            fn renamed_with_members(lang: Lang, base: &[Item], side: &Edited) -> bool {
                base.iter().zip(&side.kept).any(|(b, k)| {
                    (!b.members.is_empty() || (b.func.is_some() && lang == Lang::Java))
                        && k.as_ref().is_some_and(|k| k.name != b.name)
                })
            }

            /// Known gap, also older: a false conflict. One side renamed a container
            /// the other appended a member to.
            fn renamed_and_appended(base: &[Item], o: &Edited, t: &Edited) -> bool {
                [(o, t), (t, o)].into_iter().any(|(a, b)| {
                    base.iter().enumerate().any(|(i, item)| {
                        let renamed = a.kept[i].as_ref().is_some_and(|k| k.name != item.name);
                        let members = b.kept[i].as_ref().map_or(0, |k| k.members.len());
                        renamed && members > item.members.len()
                    })
                })
            }

            /// (language, blank lines between items, base items as (kind,
            /// repeat the `impl` name before it), each side's ops).
            type Case = (Lang, bool, Vec<(u8, bool)>, Vec<(u8, u8)>, Vec<(u8, u8)>);

            fn cases() -> impl Strategy<Value = Case> {
                let ops = || proptest::collection::vec((0u8..11, any::<u8>()), 5);
                (
                    prop_oneof![Just(Lang::Ts), Just(Lang::Java), Just(Lang::Rust)],
                    any::<bool>(),
                    proptest::collection::vec((0u8..4, proptest::bool::weighted(0.25)), 2..6),
                    ops(),
                    ops(),
                )
            }

            fn items(lang: Lang, kinds: &[(u8, bool)]) -> Vec<Item> {
                let mut out: Vec<Item> = Vec::new();
                for (i, &(kind, repeat)) in kinds.iter().enumerate() {
                    // 0: function, 1-2: empty container, 3: two members.
                    if kind == 0 {
                        out.push(Item::func(format!("u{i}")));
                        continue;
                    }
                    let mut item = Item::container(format!("K{i}"), if kind == 3 { 2 } else { 0 });
                    let last = out.iter().rev().find(|p| p.func.is_none());
                    if let Some(p) = last.filter(|_| repeat && lang == Lang::Rust) {
                        item.name.clone_from(&p.name);
                    }
                    out.push(item);
                }
                out
            }

            /// What one input came to: whether git was clean and right, and
            /// whether Yonk was clean.
            fn check(
                (lang, blank, kinds, o_ops, t_ops): &Case,
            ) -> Result<(bool, bool), TestCaseError> {
                let lang = *lang;
                let units = items(lang, kinds);
                let (o, t) = (edit(&units, o_ops, "o"), edit(&units, t_ops, "t"));
                if ambiguous(&units, &o, &t) {
                    return Ok((false, false));
                }
                let base = render(lang, &units, *blank);
                let ours = render(lang, &o.file, *blank);
                let theirs = render(lang, &t.file, *blank);
                let want = merged(&units, &o, &t)
                    .map(|m| summary(lang, &render(lang, &m, *blank)).unwrap());
                let both_edit = units
                    .iter()
                    .zip(o.kept.iter().zip(&t.kept))
                    .any(|(b, (o, t))| [o, t].iter().all(|s| s.as_ref().is_some_and(|s| s != b)));
                let myers = line_only(&base, &ours, &theirs);
                if let Some(real) = git_merge_file_clean(&base, &ours, &theirs) {
                    prop_assert_eq!(real, myers.is_clean());
                }
                let hist = line_merge(&base, &ours, &theirs, &histogram(&Default::default()));
                TRUSTED_EMPTY.set(false);
                let r = run(lang.path(), &base, &ours, &theirs);
                let trusted = TRUSTED_EMPTY.get();
                let files = format!(
                    "{:?}\n--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
                let clean = r.outcome.conflicts() == 0;
                let known = r.strategy == MergeStrategy::Entity
                    && [&o, &t]
                        .iter()
                        .any(|s| renamed_with_members(lang, &units, s));
                let known = known
                    || grafted(lang, &units, &o, &t)
                    || appended_beside_added(lang, &units, &o, &t);
                if clean && (trusted || !known) {
                    prop_assert!(want.is_some(), "clean although the edits clash: {files}");
                    let mut got = summary(lang, r.outcome.text());
                    // Known gap, also older: git's own clean text can bring
                    // an empty container back that one side deleted, when
                    // the other rewrote the code around it. Nothing is lost.
                    if let (true, Some(got), Some(want)) =
                        (!trusted && r.outcome.text() == myers.text, &mut got, &want)
                    {
                        for (i, item) in units.iter().enumerate() {
                            let only = Item::container(item.name.clone(), 0);
                            let gone = [&o, &t].iter().any(|s| s.kept[i].is_none());
                            if *item == only && gone {
                                let key = summary(lang, &render(lang, &[only], false)).unwrap();
                                got.retain(|k, _| want.contains_key(k) || !key.contains_key(k));
                            }
                        }
                    }
                    prop_assert_eq!(&got, &want, "wrong clean merge: {}", files);
                }
                let language = Language::from_path(Path::new(lang.path())).unwrap();
                let unparsed = matches!(
                    r.strategy,
                    MergeStrategy::Line(FallbackReason::InvalidResult(Rejection::ParseError))
                );
                let mut git_right = false;
                for (name, git, skip) in [
                    ("git merge-file", &myers, false),
                    // Known gap, also older: a merged file that doesn't parse
                    // falls back to `git merge-file`'s diff alone.
                    ("git merge", &hist, both_edit || unparsed),
                ] {
                    if skip
                        || renamed_and_appended(&units, &o, &t)
                        || !git.is_clean()
                        || want.is_none()
                        || summary(lang, &git.text) != want
                        || breaks(language, &base, &ours, &theirs, &git.text)
                    {
                        continue;
                    }
                    git_right = true;
                    prop_assert!(clean, "added a conflict over {name}: {files}");
                }
                Ok((git_right, clean))
            }

            /// The guard on git's text counts definitions per scope.
            #[test]
            fn definitions_are_counted_by_scope() {
                let rust = Language::from_path(Path::new("m.rs")).unwrap();
                let block = |k: &str, m: &str| match m {
                    "" => format!("impl {k} {{\n}}\n"),
                    m => format!("impl {k} {{\n  fn {m}() {{\n  }}\n}}\n"),
                };
                let (k0, k1) = (block("K0", ""), block("K1", ""));
                let (k0_n, k1_n) = (block("K0", "n"), block("K1", "n"));
                let base = format!("{k0}{k1}");
                let member = format!("{k0_n}{k1}");
                let twins = format!("{k0}{k0}");
                let rename = [("K9", "K0")];
                // Base, ours, theirs, git's text, renames, right or not.
                type Row<'a> = ([&'a str; 4], &'a [(&'a str, &'a str)], bool);
                let table: [Row; 9] = [
                    ([&base, &member, &k0, &k0_n], &[], true),
                    // In the wrong block, lost, doubled, or back again.
                    ([&base, &member, &k0, &k1_n], &[], false),
                    ([&base, &member, &k0, &k0], &[], false),
                    ([&base, &member, &k0, &format!("{k0_n}{k0_n}")], &[], false),
                    ([&base, &member, &k0, &member], &[], false),
                    // A member added to a renamed block follows it.
                    (
                        [&k0, &k0_n, &block("K9", ""), &block("K9", "n")],
                        &rename,
                        true,
                    ),
                    (
                        [&k0, &k0_n, &block("K9", ""), &block("K9", "n")],
                        &[],
                        false,
                    ),
                    // Each side dropped a copy: the same one, or not.
                    ([&twins, &k0, &k0, &k0], &[], true),
                    ([&twins, &k0, &k0, &k1], &[], false),
                ];
                for (i, (texts, renames, right)) in table.into_iter().enumerate() {
                    let [b, o, t, out] =
                        texts.map(|s| crate::parse::parse_entities(rust, s).unwrap());
                    let renamed = renames.iter().copied().collect();
                    let got = definitions_placed([&b, &o, &t], &out, &renamed);
                    assert_eq!(got, right, "row {i}");
                }
            }

            #[test]
            fn bead_cases_merge_like_git() {
                const KEEP: (u8, u8) = (0, 0);
                const DELETE: (u8, u8) = (4, 0);
                // Adds a function before the item.
                const ADD: (u8, u8) = (8, 0);
                const APPEND: (u8, u8) = (9, 0);
                let (empty, full) = ((1, false), (3, false));
                let cases: [Case; 4] = [
                    (
                        Lang::Ts,
                        false,
                        vec![empty, empty],
                        vec![DELETE, ADD],
                        vec![KEEP, DELETE],
                    ),
                    (
                        Lang::Rust,
                        true,
                        vec![full, (1, true), (3, true)],
                        vec![KEEP, ADD, KEEP],
                        vec![KEEP, DELETE, KEEP],
                    ),
                    (
                        Lang::Java,
                        false,
                        vec![full, empty],
                        vec![APPEND, ADD],
                        vec![ADD, DELETE],
                    ),
                    // Two empty `impl K1`: ours renames the first, and theirs
                    // deletes the functions before and between them.
                    (
                        Lang::Rust,
                        false,
                        vec![(0, false), empty, (0, false), (1, true)],
                        vec![KEEP, (6, 0), KEEP, KEEP],
                        vec![DELETE, ADD, DELETE, (7, 0)],
                    ),
                ];
                for (lang, blank, kinds, a, b) in cases {
                    for (o, t) in [(&a, &b), (&b, &a)] {
                        let case = (lang, blank, kinds.clone(), o.clone(), t.clone());
                        // Git is clean and right, and so is Yonk.
                        assert_eq!(check(&case).unwrap(), (true, true), "{case:?}");
                    }
                }
            }

            /// A container and the empty one after it replaced by another, beside
            /// a member the other side appended to the first: git grafts the
            /// member onto the new container, and no known gap excuses it.
            #[test]
            fn graft_beside_a_deleted_empty_container_conflicts() {
                let kinds = vec![(3, false), (1, false)];
                // Append a member, add a container; replace with one, delete.
                let (a, b) = (vec![(9, 0), (8, 2)], vec![(10, 2), (4, 0)]);
                for lang in [Lang::Ts, Lang::Java, Lang::Rust] {
                    for blank in [false, true] {
                        for (o, t) in [(&a, &b), (&b, &a)] {
                            let case = (lang, blank, kinds.clone(), o.clone(), t.clone());
                            assert_eq!(check(&case).unwrap(), (false, false), "{case:?}");
                        }
                    }
                }
            }

            #[test]
            fn empty_containers_merge_like_git() {
                use proptest::test_runner::TestRunner;
                for seed in seeds() {
                    let config = ProptestConfig {
                        rng_seed: seed,
                        failure_persistence: None,
                        ..ProptestConfig::default()
                    };
                    let cases_run = config.cases as usize;
                    let checked = AtomicUsize::new(0);
                    let result = TestRunner::new(config).run(&cases(), |case| {
                        let (git_right, _) = check(&case)?;
                        checked.fetch_add(usize::from(git_right), Ordering::Relaxed);
                        Ok(())
                    });
                    if let Err(e) = result {
                        panic!("PROPTEST_RNG_SEED={seed}: {e}");
                    }
                    // About a quarter of the inputs are clean for git.
                    let checked = checked.into_inner();
                    assert!(cases_run < 100 || checked > cases_run / 10, "{checked}");
                }
            }
        }

        /// Nested test suites (bead yonk-slg.63): `describe` blocks whose
        /// `it` cases and nested `describe` merge case by case. Cases are
        /// (suite path, name, body); `render_suites` lays them out under
        /// `describe('s0')` (with a nested `describe('inner')`) and
        /// `describe('s1')`.
        type Cases = Vec<(&'static str, String, Vec<String>)>;

        fn render_suites(cases: &Cases) -> String {
            let block = |path: &str, indent: &str| {
                let mut s = String::new();
                for (p, name, body) in cases.iter().filter(|c| c.0 == path) {
                    let _ = p;
                    s += &format!("\n{indent}it('{name}', function(){{\n");
                    for l in body {
                        s += &format!("{indent}  {l};\n");
                    }
                    s += &format!("{indent}}})\n");
                }
                s
            };
            format!(
                "'use strict';\n\ndescribe('s0', function(){{\n  before(setup);\n{}\n  describe('inner', function(){{{}  }})\n}})\n\ndescribe('s1', function(){{{}}})\n",
                block("s0", "  "),
                block("inner", "    "),
                block("s1", "  "),
            )
        }

        fn base_cases() -> Cases {
            let mut out = Cases::new();
            for (path, n) in [("s0", 3), ("inner", 2), ("s1", 2)] {
                for i in 0..n {
                    let name = format!("{path} c{i}");
                    let body = (0..3).map(|j| format!("{path}_c{i}_x{j}")).collect();
                    out.push((path, name, body));
                }
            }
            out
        }

        /// One side's ops on the cases: 0-3 keep, 4 edit a line, 5 edit the
        /// last line, 6 delete, 7 rename, 8 add a case after it.
        fn edit_cases(cases: &Cases, ops: &[(u8, u8)], side: &str) -> Cases {
            let mut out = Cases::new();
            for (i, c) in cases.iter().enumerate() {
                let (op, arg) = ops.get(i).copied().unwrap_or((0, 0));
                let mut c = c.clone();
                match op {
                    4 | 5 => {
                        let j = if op == 5 {
                            c.2.len() - 1
                        } else {
                            arg as usize % c.2.len()
                        };
                        c.2[j] = format!("{}_{side}{arg}", c.2[j]);
                    }
                    6 => continue,
                    7 => c.1 = format!("{} {side}", c.1),
                    _ => {}
                }
                let path = c.0;
                out.push(c);
                if op == 8 {
                    let body = vec![format!("n_{side}{i}"), format!("m_{side}{i}")];
                    out.push((path, format!("new {side}{i}"), body));
                }
            }
            out
        }

        fn check_suites(
            ours_ops: &[(u8, u8)],
            theirs_ops: &[(u8, u8)],
        ) -> Result<(), TestCaseError> {
            let cases = base_cases();
            let base = render_suites(&cases);
            let ours = render_suites(&edit_cases(&cases, ours_ops, "o"));
            let theirs = render_suites(&edit_cases(&cases, theirs_ops, "t"));
            let myers = line_only(&base, &ours, &theirs);
            if let Some(real) = git_merge_file_clean(&base, &ours, &theirs) {
                prop_assert_eq!(real, myers.is_clean());
            }
            let r = run("t.js", &base, &ours, &theirs);
            let op = |ops: &[(u8, u8)], i: usize| ops.get(i).map_or(0, |o| o.0);
            let n = cases.len();
            let delete_vs_edit = (0..n).any(|i| {
                let (o, t) = (op(ours_ops, i), op(theirs_ops, i));
                (o == 6 && matches!(t, 4 | 5)) || (t == 6 && matches!(o, 4 | 5))
            });
            let both_edit = (0..n)
                .any(|i| matches!(op(ours_ops, i), 4 | 5) && matches!(op(theirs_ops, i), 4 | 5));
            let show = || {
                format!(
                    "--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}--- merged\n{}",
                    r.outcome.text()
                )
            };
            // Never worse than either git line merge.
            let hist = line_merge(&base, &ours, &theirs, &histogram(&Default::default()));
            let language = Language::JavaScript;
            if myers.is_clean() && r.outcome.conflicts() > 0 && !delete_vs_edit {
                prop_assert!(
                    breaks(language, &base, &ours, &theirs, &myers.text),
                    "added a conflict over git merge-file ({:?})\n{}",
                    r.strategy,
                    show()
                );
            }
            if hist.is_clean() && r.outcome.conflicts() > 0 && !delete_vs_edit && !both_edit {
                prop_assert!(
                    breaks(language, &base, &ours, &theirs, &hist.text),
                    "added a conflict over git merge ({:?})\n{}",
                    r.strategy,
                    show()
                );
            }
            // Never a false clean merge: a clean result parses, holds every
            // line either side changed or added, and never takes a delete
            // over an edit.
            if let MergeOutcome::Clean(text) = &r.outcome {
                prop_assert!(
                    !delete_vs_edit,
                    "clean over a delete against an edit\n{}",
                    show()
                );
                for side in [&ours, &theirs] {
                    for line in side.lines().filter(|l| {
                        l.contains("_o")
                            || l.contains("_t")
                            || l.contains("new ")
                            || l.contains(" o'")
                            || l.contains(" t'")
                    }) {
                        prop_assert!(text.contains(line), "lost {line:?}\n{}", show());
                    }
                }
                let parsed = crate::parse::parse_entities(language, text);
                prop_assert!(parsed.is_ok(), "unparsable\n{}", show());
            }
            Ok(())
        }

        #[test]
        fn nested_describe_it_cases_merge_like_git() {
            // Each side does nothing or one op to one case, exhaustively.
            let n = base_cases().len();
            let mut sides = vec![vec![]];
            for case in 0..n {
                for op in [(4, 1), (5, 0), (6, 0), (7, 0), (8, 0)] {
                    let mut ops = vec![(0, 0); n];
                    ops[case] = op;
                    sides.push(ops);
                }
            }
            for o in &sides {
                for t in &sides {
                    let r = check_suites(o, t);
                    assert!(r.is_ok(), "{o:?} {t:?}: {r:?}");
                }
            }
        }

        #[test]
        fn nested_describe_it_cases_random() {
            use proptest::test_runner::TestRunner;
            let n = base_cases().len();
            let ops = || proptest::collection::vec((0u8..9, any::<u8>()), n);
            for seed in seeds() {
                let config = ProptestConfig {
                    rng_seed: seed,
                    cases: 64,
                    failure_persistence: None,
                    ..ProptestConfig::default()
                };
                let mut runner = TestRunner::new(config);
                if let Err(e) = runner.run(&(ops(), ops()), |(o, t)| check_suites(&o, &t)) {
                    panic!("PROPTEST_RNG_SEED={seed}: {e}");
                }
            }
        }

        /// Every shape the random runs have failed on, kept as
        /// deterministic cases: (lang, kinds, ours ops, theirs ops).
        #[test]
        fn known_shapes_merge_like_git() {
            use Lang::{Go, Js, Py};
            const K: (u8, u8) = (0, 0);
            const DEL: (u8, u8) = (6, 0);
            const EDIT: (u8, u8) = (4, 0);
            let (t, f) = (true, false);
            let table: Vec<Case> = vec![
                // Both delete a function folded with the trailing call,
                // theirs edits that call (yonk-slg.6).
                (Js, vec![t, t, f], vec![K, DEL], vec![K, DEL, EDIT]),
                (Js, vec![t, t, f], vec![K, DEL, EDIT], vec![K, DEL]),
                (
                    Py,
                    vec![t, t, f],
                    vec![K, DEL, (8, 162)],
                    vec![K, DEL, EDIT],
                ),
                // Both delete u1, ours also deletes `describe('u3')`.
                (Js, vec![t, t, f, f], vec![K, DEL, K, DEL], vec![K, DEL]),
                (Py, vec![t, t, f, f], vec![K, DEL, K, DEL], vec![K, DEL]),
                (Go, vec![t, t, f, f], vec![K, DEL, K, DEL], vec![K, DEL]),
                // Both delete a function between statements, one side
                // edits or adds next to the statement after it.
                (Js, vec![f, t, f, f, f], vec![K, DEL, (8, 44)], vec![K, DEL]),
                (
                    Js,
                    vec![f, t, t, f, f],
                    vec![K, K, DEL],
                    vec![K, K, DEL, (8, 62)],
                ),
                (Js, vec![f, t, t, f], vec![K, K, DEL, EDIT], vec![K, K, DEL]),
                (
                    Js,
                    vec![f, f, f, t, t, f],
                    vec![K, K, K, K, DEL, EDIT],
                    vec![K, K, K, K, DEL],
                ),
                (
                    Py,
                    vec![f, t, f, t, f, f],
                    vec![K, K, K, DEL, K, EDIT],
                    vec![K, K, K, DEL],
                ),
                // Ours renames u0 and deletes u1, so the trailing calls
                // fold into u0_o; theirs edits u0. u0_o must not pair with
                // u1 (whose unit held those calls) as a rename.
                (Js, vec![t, t, f, f], vec![(7, 0), DEL], vec![(4, 1)]),
                (Js, vec![t, t, f, f], vec![(4, 1)], vec![(7, 0), DEL]),
                // Both delete u3 and the trailing `describe('u4')` its unit
                // holds; each adds a different `describe(...)`. Loose-line
                // counts can't tell that from a duplicated statement.
                (
                    Js,
                    vec![f, t, f, t, f],
                    vec![(8, 49), K, K, DEL, DEL],
                    vec![K, (8, 5), K, DEL, DEL],
                ),
                // Both delete the last suite, one side renames a suite and
                // adds an unrelated one: every suite has an `it('t')`, so
                // the deleted one looked like the origin of the new one
                // (yonk-kmqh6).
                (
                    Js,
                    vec![f; 6],
                    vec![K, K, K, K, K, DEL],
                    vec![K, K, (8, 71), K, (7, 0), DEL],
                ),
                (
                    Js,
                    vec![f; 6],
                    vec![K, K, (8, 71), K, (7, 0), DEL],
                    vec![K, K, K, K, K, DEL],
                ),
                (
                    Js,
                    vec![f; 4],
                    vec![K, K, K, DEL],
                    vec![(8, 7), K, (7, 0), DEL],
                ),
                (
                    Js,
                    vec![f; 4],
                    vec![(8, 7), K, (7, 0), DEL],
                    vec![K, K, K, DEL],
                ),
                (
                    Js,
                    vec![f; 5],
                    vec![(8, 109), DEL, K, K, DEL],
                    vec![K, K, K, K, DEL],
                ),
                (
                    Js,
                    vec![f; 5],
                    vec![K, K, K, K, DEL],
                    vec![(8, 109), DEL, K, K, DEL],
                ),
                // Theirs adds a suite right before the one it renames and both
                // delete the last: `git merge-file` conflicts, `git merge` is
                // clean and right. Then two more shapes of the same runs
                // (yonk-yctu9).
                (Js, vec![f; 3], vec![K, K, DEL], vec![(8, 47), (7, 0), DEL]),
                (Js, vec![f; 3], vec![(8, 47), (7, 0), DEL], vec![K, K, DEL]),
                (
                    Js,
                    vec![f; 4],
                    vec![K, K, K, DEL],
                    vec![K, (8, 1), (7, 0), DEL],
                ),
                (
                    Js,
                    vec![f; 4],
                    vec![K, (8, 1), (7, 0), DEL],
                    vec![K, K, K, DEL],
                ),
                (
                    Js,
                    vec![f; 5],
                    vec![K, K, K, K, DEL],
                    vec![K, K, (8, 31), (7, 0), DEL],
                ),
                (
                    Js,
                    vec![f; 5],
                    vec![K, K, (8, 31), (7, 0), DEL],
                    vec![K, K, K, K, DEL],
                ),
                (
                    Js,
                    vec![f; 5],
                    vec![DEL, K, K, (8, 73), DEL],
                    vec![DEL, K, K, K, (8, 0)],
                ),
                (
                    Js,
                    vec![f; 5],
                    vec![DEL, K, K, K, (8, 0)],
                    vec![DEL, K, K, (8, 73), DEL],
                ),
                (
                    Js,
                    vec![f, f, f, t],
                    vec![K, K, DEL],
                    vec![DEL, K, DEL, (8, 1)],
                ),
                (
                    Js,
                    vec![f, f, f, t],
                    vec![DEL, K, DEL, (8, 1)],
                    vec![K, K, DEL],
                ),
            ];
            // Each shape in every language, not only the one it failed in.
            for (_, kinds, o, t) in table {
                for lang in [Js, Py, Go] {
                    let r = check(lang, &kinds, &o, &t);
                    assert!(r.is_ok(), "{lang:?} {kinds:?} {o:?} {t:?}: {r:?}");
                }
            }
        }

        /// `describe` suites `u0`, `u1`, ... of three lines each.
        fn suites(n: usize) -> Vec<Unit> {
            (0..n)
                .map(|i| Unit {
                    func: false,
                    name: format!("u{i}"),
                    body: (0..3).map(|j| format!("v{i}x{j}")).collect(),
                })
                .collect()
        }

        /// Bead yonk-yctu9: both sides delete the last suite, one also adds a
        /// suite right before the one it renames. `git merge-file` conflicts,
        /// but `git merge` gives the adding side's file, and so does Yonk.
        #[test]
        fn new_suite_before_a_renamed_one_merges_like_git_merge() {
            let units = suites(3);
            let base = render(Lang::Js, &units);
            let deleted = render(Lang::Js, &units[..2]);
            let added = render(Lang::Js, &edit(&units, &[(8, 47), (7, 0), (6, 0)], "t"));
            for (o, t) in [(&deleted, &added), (&added, &deleted)] {
                assert!(!line_only(&base, o, t).is_clean());
                let git = line_merge(&base, o, t, &histogram(&Default::default()));
                assert!(git.is_clean(), "{}", git.text);
                let r = run("m.js", &base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(added.clone()), "{r:?}");
            }
        }

        /// A deleted suite the other side renamed and rewrote shares only its
        /// `it('t')` with the original. Both git merges conflict, so the name
        /// is enough: a clean result would drop the deletion.
        #[test]
        fn deleted_suite_renamed_with_every_line_rewritten_conflicts() {
            let units = suites(3);
            let base = render(Lang::Js, &units);
            let deleted = render(Lang::Js, &units[..2]);
            let mut renamed = units.clone();
            renamed[2].name = "u2_t".into();
            renamed[2].body = (0..3).map(|j| format!("w{j}")).collect();
            let renamed = render(Lang::Js, &renamed);
            for (o, t) in [(&deleted, &renamed), (&renamed, &deleted)] {
                assert!(!line_only(&base, o, t).is_clean());
                let git = line_merge(&base, o, t, &histogram(&Default::default()));
                assert!(!git.is_clean(), "{}", git.text);
                let r = run("m.js", &base, o, t);
                assert!(r.outcome.conflicts() > 0, "{r:?}");
            }
        }

        /// Bead yonk-jpoo: the random runs of yonk-xpq.7 failed (Js, Py)
        /// with both sides deleting the same entity and one side editing a
        /// neighbour (`cc 7981dc79…`, `cc 743039ac…`, `cc c348764a…`; only
        /// those hash prefixes were recorded, so the cases can't be
        /// replayed). Sweep that whole family: every kind layout of 2 to 4
        /// units, both delete unit `d`, one side edits (any line, or the
        /// last) or adds after the unit before or after it, in every
        /// language and with the sides swapped. Passed on main once
        /// yonk-slg.27 landed (#770); kept as the regression.
        #[test]
        fn both_delete_one_unit_and_one_side_touches_a_neighbour() {
            const K: (u8, u8) = (0, 0);
            const DEL: (u8, u8) = (6, 0);
            let touches = [(4, 0), (4, 2), (5, 0), (8, 0), (8, 1)];
            let mut checked = 0;
            for n in 2..=4usize {
                for mask in 0..(1u32 << n) {
                    let kinds: Vec<bool> = (0..n).map(|i| mask & (1 << i) != 0).collect();
                    for d in 0..n {
                        let mut both = vec![K; n];
                        both[d] = DEL;
                        for j in [d.wrapping_sub(1), d + 1] {
                            if j >= n {
                                continue;
                            }
                            for touch in touches {
                                let mut one = both.clone();
                                one[j] = touch;
                                for lang in [Lang::Js, Lang::Py, Lang::Go] {
                                    for (o, t) in [(&both, &one), (&one, &both)] {
                                        let r = check(lang, &kinds, o, t);
                                        assert!(r.is_ok(), "{lang:?} {kinds:?} {o:?} {t:?}: {r:?}");
                                        checked += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            assert!(checked > 3000, "{checked}");
        }
    }

    #[test]
    fn keyed_top_level_statements_merge_as_their_own_units() {
        // Express 04ce039 shape: ours bumps `exports.version`, theirs deletes
        // the function right above it. Git conflicts on the adjacent hunks;
        // folded into the function's unit it was delete-versus-modify. As its
        // own unit it merges clean.
        let base = "function legacy() {\n  return 1;\n}\nexports.version = '1.0.0';\n\nfunction keep() {}\n";
        let ours = base.replace("'1.0.0'", "'1.1.0'");
        let theirs = "exports.version = '1.0.0';\n\nfunction keep() {}\n";
        assert!(!line_only(base, &ours, theirs).is_clean());
        let r = run("index.js", base, &ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("exports.version = '1.1.0';\n\nfunction keep() {}\n".into())
        );

        // Python: theirs deletes the function above `if __name__ == ...`,
        // ours edits the block.
        let base = "def old():\n    return 1\nif __name__ == '__main__':\n    main()\n";
        let ours = base.replace("    main()", "    main(sys.argv)");
        let theirs = "if __name__ == '__main__':\n    main()\n";
        let r = run("cli.py", base, &ours, theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("if __name__ == '__main__':\n    main(sys.argv)\n".into())
        );

        // The describe shape with a keyed `describe('res', ...)`: an entity
        // merge now, with git's result.
        let keyed = |s: &str| s.replace("describe(suite,", "describe('res',");
        let base = keyed(DESCRIBE_BASE);
        let theirs = base.replace(
            "var express = require('../')\n  , request = require('supertest')\n  , res = express.response;",
            "var express = require('..');\nvar request = require('supertest');",
        );
        let ours = base.replace("res.get('A');", "res.get('a');");
        let git = line_only(&base, &ours, &theirs);
        let r = run("t.js", &base, &ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text));

        // A helper replaced by theirs (delete + add) while ours edits the
        // keyed describe after it: clean, where the folded unit conflicted.
        let base = keyed(HELPER_BASE);
        let theirs = keyed(HELPER_THEIRS);
        let ours = base.replace("other();", "other(2);");
        let r = run("t.js", &base, &ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(theirs.replace("other();", "other(2);"))
        );
        // Ours adds a call to the deleted helper: git's line merge is clean
        // and keeps the call (the checks flag it), so the deleted helper
        // conflicts instead (bead yonk-pxp6), and the new call stays.
        let ours = base.replace(
            "    other();\n  })\n",
            "    other();\n  })\n\n  it('c', function(){\n    helper();\n  })\n",
        );
        let git = line_only(&base, &ours, &theirs);
        assert!(git.is_clean());
        assert!(breaks(
            Language::JavaScript,
            &base,
            &ours,
            &theirs,
            &git.text
        ));
        let r = run("t.js", &base, &ours, &theirs);
        let merged = r.outcome.text();
        assert_eq!(r.outcome.conflicts(), 1, "{merged}");
        let start = merged.find("<<<<<<<").unwrap();
        let end = merged.find(">>>>>>>").unwrap();
        assert!(merged[start..end].contains("function helper()"), "{merged}");
        assert!(merged[end..].contains("    helper();\n"), "{merged}");
    }

    #[test]
    fn keyed_top_level_statements_still_conflict_when_they_should() {
        let base = "function f() {}\n\nexports.version = '1.0.0';\n";
        // Both sides change the same statement differently.
        let r = run(
            "index.js",
            base,
            &base.replace("1.0.0", "1.1.0"),
            &base.replace("1.0.0", "2.0.0"),
        );
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        // One side deletes it, the other changes it.
        let r = run(
            "index.js",
            base,
            &base.replace("1.0.0", "1.1.0"),
            "function f() {}\n",
        );
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        // Both sides add the same key with different values.
        let r = run(
            "index.js",
            base,
            &format!("{base}exports.name = 'a';\n"),
            &format!("{base}exports.name = 'b';\n"),
        );
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        // Found by the property tests: both add the same key with different
        // code at different places, so git's line merge is clean but keeps
        // both. That is a false clean merge: the entity conflict stands.
        let base = "function f() {}\n\nfunction g() {}\n";
        let ours = format!("{base}\nexports.name = 'a';\n");
        let theirs = "function f() {}\n\nexports.name = 'b';\n\nfunction g() {}\n";
        assert!(line_only(base, &ours, theirs).is_clean());
        let r = run("index.js", base, &ours, theirs);
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        assert_eq!(r.strategy, MergeStrategy::Entity);
        // Both sides add the same statement: kept once.
        let add = format!("{base}app.get('/x', h);\n");
        let r = run("index.js", base, &add, &add);
        assert_eq!(r.outcome, MergeOutcome::Clean(add.clone()));
        let r = run(
            "index.js",
            base,
            &format!("{add}function a() {{}}\n"),
            &format!("{add}function b() {{}}\n"),
        );
        assert_eq!(
            r.outcome.text().matches("app.get('/x', h);").count(),
            1,
            "{r:?}"
        );
    }

    #[test]
    fn python_if_statement_that_gains_a_definition() {
        // An `if` block with no definitions is a keyed statement; once one
        // side defines a function in it, it parses as a block-scoped
        // function instead. The other side's edit to the same block must
        // still conflict, and an untouched block takes the new one.
        let base = "def f():\n    return 1\n\n\nif __name__ == \"__main__\":\n    main()\n";
        let gains = base.replace("    main()\n", "    def g():\n        pass\n\n    main()\n");
        let edits = base.replace("main()", "main(argv)");
        for (o, t) in [(&gains, &edits), (&edits, &gains)] {
            let r = run("m.py", base, o, t);
            assert!(r.outcome.conflicts() > 0, "{r:?}");
        }
        let other = base.replace("return 1", "return 2");
        let r = run("m.py", base, &gains, &other);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(gains.replace("return 1", "return 2")),
            "{r:?}"
        );
    }

    #[test]
    fn repeated_statement_keys_merge_by_order() {
        // `app.get('/a', ...)` twice: keyed `app.get('/a')#1` and `#2`, so
        // an edit to one of them merges clean against theirs' deletion of
        // `f`, the unit they used to fold into.
        let base = "function f() {\n  return 1;\n}\napp.get('/a', one);\napp.get('/a', two);\n\nfunction g() {}\n";
        let ours = base.replace("one", "uno");
        let theirs = base.replace("function f() {\n  return 1;\n}\n", "");
        assert!(!line_only(base, &ours, &theirs).is_clean());
        let r = run("app.js", base, &ours, &theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(
                "app.get('/a', uno);\napp.get('/a', two);\n\nfunction g() {}\n".into()
            ),
            "{r:?}"
        );
        assert_eq!(r.strategy, MergeStrategy::Entity);
        // With one `app.get('/a', ...)` it has a plain key and merges clean.
        let base = base.replace("app.get('/a', two);\n", "");
        let ours = base.replace("one", "uno");
        let theirs = base.replace("function f() {\n  return 1;\n}\n", "");
        let r = run("app.js", &base, &ours, &theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean("app.get('/a', uno);\n\nfunction g() {}\n".into())
        );
    }

    /// Bead yonk-omos: which lines open a block, and where an emptied
    /// block's opener unit ends (before a braced block's closer).
    #[test]
    fn block_openers() {
        for (line, label, want) in [
            ("if FLAG:", "if FLAG", true),
            ("  if  FLAG :", "if FLAG", true),
            ("if (FLAG) {", "if (FLAG)", true),
            ("if (FLAG){", "if (FLAG)", true),
            ("if FLAG and X:", "if FLAG", false),
            ("elif FLAG:", "if FLAG", false),
            ("if FLAG: x = 1", "if FLAG", false),
            ("try:", "try", true),
        ] {
            assert_eq!(opener_line(line, label), want, "{line}");
        }
        let emptied: HashSet<String> = ["if FLAG".to_owned(), "if (FLAG)".to_owned()].into();
        let cases = [
            // Python: the block's body stays in the opener unit.
            (
                "\n\nif FLAG:\n    flag = 0\n\n",
                Some("\n\nif FLAG:\n    flag = 0\n"),
            ),
            // TS: the closer goes forward.
            (
                "\n\nif (FLAG) {\n  const a = 1;\n}\n",
                Some("\n\nif (FLAG) {\n  const a = 1;\n"),
            ),
            ("\n\nif (FLAG) {\n}\n", Some("\n\nif (FLAG) {\n")),
            // Code after the block, or an `else`: not split.
            ("\nif FLAG:\n    a = 1\nmain()\n", None),
            ("\nif (FLAG) {\n} else {\n  a();\n}\n", None),
            ("\nrun()\n", None),
        ];
        for (text, want) in cases {
            let got = block_opener(text, None, None, &emptied).map(|(_, end)| &text[..end]);
            assert_eq!(got, want, "{text:?}");
        }
    }

    /// Bead yonk-uxc9: a Python block left with no functions is a keyed
    /// statement; it turns back into plain code only when another version
    /// holds functions in that same block.
    #[test]
    fn emptied_blocks_are_unkeyed_only_against_their_own_block() {
        let py = |src: &str| parse_entities(Language::Python, src).unwrap();
        let empty = py("if FLAG:\n    flag = 0\n\nif __name__ == '__main__':\n    run()\n");
        let full = py("if FLAG:\n    flag = 0\n\n    def f(x):\n        return x\n");
        let keys = emptied_blocks(&[&empty, &full]);
        assert_eq!(keys, HashSet::from(["if FLAG".to_owned()]));
        let mut v = empty.clone();
        unkey(&mut v, &keys);
        let named: Vec<&str> = v
            .iter()
            .filter(|e| e.kind != EntityKind::Interstitial)
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(named, ["if __name__ == '__main__'"]);
        // No version holds functions in the block: nothing changes.
        assert!(emptied_blocks(&[&empty, &empty]).is_empty());
    }

    /// Bead yonk-slg.69: parsing base, ours and theirs on helper threads
    /// gives the very same report as parsing them one after another, on
    /// every three-version case of the fixture corpus (`bench-wins` and the
    /// `bench_regress_*` cases are the public benchmark's), both ways round.
    #[test]
    fn parallel_parse_matches_serial_on_the_fixture_corpus() {
        use crate::parse::{with_parse_threads, ParseThreads};
        fn cases(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    cases(&p, out);
                } else if p.file_stem().is_some_and(|s| s == "base") {
                    out.push(p);
                }
            }
        }
        let root = crate::test_support::manifest_dir().join("../../tests/fixtures");
        let mut bases = Vec::new();
        cases(&root, &mut bases);
        bases.sort();
        let mut checked = 0;
        for base_path in &bases {
            let dir = base_path.parent().expect("a fixture file has a parent");
            let ext = base_path.extension().and_then(|e| e.to_str());
            let file = |v: &str| match ext {
                Some(ext) => dir.join(format!("{v}.{ext}")),
                None => dir.join(v),
            };
            let read = |v: &str| std::fs::read_to_string(file(v)).ok();
            let (Some(base), Some(ours), Some(theirs)) =
                (read("base"), read("ours"), read("theirs"))
            else {
                continue;
            };
            let path = std::fs::read_to_string(dir.join("path"))
                .ok()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| format!("f.{}", ext.unwrap_or("txt")));
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let go = |mode| {
                    crate::parse::without_parse_clock(|| {
                        with_parse_threads(mode, || run(&path, &base, o, t))
                    })
                };
                let serial = go(ParseThreads::Serial);
                assert_eq!(go(ParseThreads::Always), serial, "{}", dir.display());
                assert_eq!(go(ParseThreads::Auto), serial, "{}", dir.display());
            }
            checked += 1;
        }
        assert!(checked > 300, "only {checked} fixture cases found");
    }

    /// Bead yonk-slg.69: a large file (well above
    /// [`crate::parse::PARALLEL_MIN_BYTES`], so the default mode threads)
    /// merges to the same report serial and parallel, clean or conflicting,
    /// and a parse error in any one version falls back the same way.
    #[test]
    fn parallel_parse_matches_serial_on_large_files() {
        use crate::parse::{with_parse_threads, ParseThreads, PARALLEL_MIN_BYTES};
        let ts = |n: usize, edit: &str| -> String {
            (0..n)
                .map(|i| {
                    let body = if i == 0 {
                        edit.to_string()
                    } else {
                        format!("{i}")
                    };
                    format!(
                        "export function f{i}(x: number): number {{\n  return x + {body};\n}}\n\n"
                    )
                })
                .collect()
        };
        let base = ts(400, "0");
        assert!(base.len() > PARALLEL_MIN_BYTES);
        let mut appended = ts(400, "0");
        appended.push_str("export function g(): number {\n  return 1;\n}\n");
        let broken = format!("{base}export function (((\n");
        let cases = [
            (ts(400, "1"), appended.clone(), Some(true)),
            (ts(400, "1"), ts(400, "2"), Some(false)),
            (broken.clone(), appended.clone(), None),
            (appended, broken, None),
        ];
        for (ours, theirs, clean) in cases {
            let go = |mode| {
                crate::parse::without_parse_clock(|| {
                    with_parse_threads(mode, || run("big.ts", &base, &ours, &theirs))
                })
            };
            let serial = go(ParseThreads::Serial);
            assert_eq!(go(ParseThreads::Auto), serial);
            assert_eq!(go(ParseThreads::Always), serial);
            match clean {
                Some(true) => {
                    assert_eq!(serial.strategy, MergeStrategy::Entity);
                    assert_eq!(serial.outcome.conflicts(), 0, "{serial:?}");
                }
                Some(false) => assert!(serial.outcome.conflicts() > 0),
                None => assert_eq!(
                    serial.strategy,
                    MergeStrategy::Line(FallbackReason::ParseError)
                ),
            }
        }
    }

    /// Bead yonk-2py3: the comment that ends a unit's last line, found as
    /// the start of the interstitial after it.
    #[test]
    fn trailing_comment_ends_the_previous_units_line() {
        // (source, previous unit's end, interstitial start, want)
        let cases: &[(&str, usize, usize, Option<usize>)] = &[
            ("x: int  # c\n\n", 6, 6, Some(6)),
            ("x = 1; // c\n}\n", 6, 6, Some(6)),
            ("x = 1; /* c */\n}\n", 6, 6, Some(9)),
            ("x: int  # c", 6, 6, Some(5)),
            // Not mid-line: the interstitial starts its own line.
            ("x: int\n# c\n", 7, 7, None),
            // Not right after the previous unit.
            ("x: int  # c\n", 5, 6, None),
            // Code, not a comment, after the unit on its line.
            ("x = 1; y = 2\n", 6, 6, None),
            ("x = 1; }\n", 6, 6, None),
            // A block comment that runs on past the line.
            ("x = 1; /* c\n d */\n", 6, 6, None),
            ("x = 1; /* a */ y\n", 6, 6, None),
            // Rust attributes and shebangs are not comments.
            ("x  #[attr]\n", 1, 1, None),
            ("x  #!foo\n", 1, 1, None),
            // At the start of the file.
            ("# c\n", 0, 0, None),
        ];
        for &(src, prev_end, start, want) in cases {
            let got = trailing_comment(src.as_bytes(), prev_end, start..src.len());
            assert_eq!(got, want, "{src:?}");
        }
    }

    /// Bead yonk-2py3: a class member's trailing comment stays on its line
    /// when the unit after the class changes, and the merge still goes
    /// entity by entity (not only through validation's fallback).
    #[test]
    fn trailing_comment_of_a_class_member_stays_on_its_line() {
        for (path, base, ours, theirs, want) in [
            (
                "f.py",
                "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 1\n",
                "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n",
                "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 3\n",
                "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n\n\ndef g():\n    return 3\n",
            ),
            (
                "f.ts",
                "class A {\n  x = 1; // c\n}\n\nfunction f() {\n  return 1;\n}\n",
                "class A {\n  x = 1; // c\n}\n\nfunction f() {\n  return 2;\n}\n",
                "class A {\n  x = 1; // c\n}\n\nfunction f() {\n  return 1;\n}\n\nfunction g() {\n  return 3;\n}\n",
                "class A {\n  x = 1; // c\n}\n\nfunction f() {\n  return 2;\n}\n\nfunction g() {\n  return 3;\n}\n",
            ),
        ] {
            let r = run(path, base, ours, theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.into()), "{path}");
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
        }
    }

    #[test]
    fn edits_to_different_members_of_a_shared_line_conflict_intact() {
        let cases = [
            (
                "f.py",
                "class A:\n    x: int = 1; y = 2\n\n\ndef g():\n    return 2\n",
                "class A:\n    x: int = 1; y = 3\n\n\ndef g():\n    return 2\n",
                "class A:\n    x: int = 5; y = 2\n\n\ndef g():\n    return 2\n",
            ),
            (
                "f.ts",
                "class A {\n  x = 1; y = 2;\n}\n",
                "class A {\n  x = 1; y = 3;\n}\n",
                "class A {\n  x = 5; y = 2;\n}\n",
            ),
            (
                "f.ts",
                "function f() { return 1; } function g() { return 2; }\n",
                "function f() { return 1; } function g() { return 3; }\n",
                "function f() { return 5; } function g() { return 2; }\n",
            ),
            (
                "f.go",
                "package main\n\nfunc f() int { return 1 }; func g() int { return 2 }\n",
                "package main\n\nfunc f() int { return 1 }; func g() int { return 3 }\n",
                "package main\n\nfunc f() int { return 5 }; func g() int { return 2 }\n",
            ),
        ];
        for (path, base, ours, theirs) in cases {
            let r = run(path, base, ours, theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}: {base:?}");
            assert!(r.outcome.conflicts() > 0, "{path}: {:?}", r.outcome);
            for (take_ours, expected) in [(true, ours), (false, theirs)] {
                let mut keep = true;
                let mut resolved = String::new();
                for line in r.outcome.text().split_inclusive('\n') {
                    if line.starts_with("<<<<<<<") {
                        keep = take_ours;
                    } else if line.starts_with("|||||||") {
                        keep = false;
                    } else if line.starts_with("=======") {
                        keep = !take_ours;
                    } else if line.starts_with(">>>>>>>") {
                        keep = true;
                    } else if keep {
                        resolved.push_str(line);
                    }
                }
                assert_eq!(resolved, expected);
            }
        }
    }

    #[test]
    fn shared_line_and_neighbor_merge_cleanly() {
        for (path, base) in [
            (
                "f.py",
                "class A:\n    x: int = 1; y = 2\n    def g(self): return 4\n",
            ),
            (
                "f.ts",
                "class A {\n  x = 1; y = 2;\n  g() { return 4; }\n}\n",
            ),
        ] {
            let ours = base.replace("y = 2", "y = 3");
            let theirs = base.replace("return 4", "return 5");
            let r = run(path, base, &ours, &theirs);
            // A clean entity report has passed validate::validate.
            assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
            assert_eq!(
                r.outcome,
                MergeOutcome::Clean(ours.replace("return 4", "return 5"))
            );
        }
    }

    #[test]
    fn shared_line_and_adjacent_addition_beat_line_merge() {
        let base = "function f() {} function g() {}\n";
        let ours = "function f() {} function g() { return 1; }\n";
        let added = "function h() {}\n";
        let theirs = format!("{base}{added}");
        assert!(line_only(base, ours, &theirs).conflicts > 0);
        let r = run("f.ts", base, ours, &theirs);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.outcome, MergeOutcome::Clean(format!("{ours}{added}")));
    }

    #[test]
    fn changed_shared_line_membership_keeps_the_fallback() {
        let base = "function x() {} function y() {}\nfunction g() {}\n";
        for (ours, theirs) in [
            (
                base.replace("} function", "}\nfunction"),
                base.replace(" function y() {}", ""),
            ),
            (
                "function g() {}\n".into(),
                base.replace("g() {}", "g() { y(); }"),
            ),
            (
                base.replace("y() {}", "y() {} function z() {}"),
                base.replace("x() {}", "x() { return 1; }"),
            ),
        ] {
            let r = run("f.ts", base, &ours, &theirs);
            assert!(
                r.strategy == MergeStrategy::Line(FallbackReason::Ambiguous)
                    || r.outcome.conflicts() > 0,
                "{r:?}"
            );
        }
    }

    /// Bead yonk-l7ev: a member's line that ends in several comments (`/* a
    /// */ // b`) keeps them with the member, so the class's closer starts
    /// its own line and members both sides add at the end of the class
    /// still merge entity by entity.
    #[test]
    fn a_run_of_trailing_comments_stays_with_its_member() {
        let base = "class A {\n  x = 1; /* a */ // b\n}\n\nfunction f() {\n  return 1;\n}\n";
        let ours =
            "class A {\n  x = 1; /* a */ // b\n  z = 3;\n}\n\nfunction f() {\n  return 2;\n}\n";
        let theirs =
            "class A {\n  x = 1; /* a */ // b\n  y = 2;\n}\n\nfunction f() {\n  return 1;\n}\n";
        let want = "class A {\n  x = 1; /* a */ // b\n  z = 3;\n  y = 2;\n}\n\nfunction f() {\n  return 2;\n}\n";
        let r = run("f.ts", base, ours, theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(want.into()));
        assert_eq!(r.strategy, MergeStrategy::Entity);
        for (src, end, want) in [
            ("x = 1; /* a */ // b\n}\n", 6, Some(14)),
            ("x = 1; /* a */ /* b */\n}\n", 6, Some(17)),
            ("x = 1; /* a */ y\n}\n", 6, None),
            ("x = 1; /* a\n b */\n}\n", 6, None),
        ] {
            assert_eq!(
                trailing_comment(src.as_bytes(), end, end..src.len()),
                want,
                "{src:?}"
            );
        }
    }

    /// Bead yonk-l7ev audit: `units` never starts a unit in the middle of a
    /// line on its own, whichever branch builds it: the closers-only branch
    /// (`};`, `})` after a unit, trailing blanks), the section-comment
    /// paragraphs of `comments::paragraphs` (also after a trailing comment
    /// or a `;`), the class's closer and the header. Only two definitions
    /// sharing a line do, which the merge sends to the line merge (see
    /// `units_that_share_a_line_fall_back_to_the_line_merge`). Every
    /// fixture of the corpus is checked too.
    #[test]
    fn units_start_at_the_start_of_a_line() {
        let cases: &[(Language, &str)] = &[
            // Closers-only: the `;` ends the previous unit's line.
            (Language::TypeScript, "function f() {\n  return 1;\n};\n\nfunction g() {\n  return 2;\n}\n"),
            (Language::TypeScript, "const a = {\n  x: 1,\n};\n\nfunction g() {\n  return 2;\n}\n"),
            (Language::TypeScript, "describe('a', () => {\n  it('b', () => {\n    run();\n  });\n});\n"),
            (Language::TypeScript, "class A {\n  m() {\n    return 1;\n  }\n}\n;\n\nfunction f() {\n  return 1;\n}\n"),
            // Trailing blanks after a unit and a closer.
            (Language::TypeScript, "class A {\n  m() {\n    return 1;\n  }  \n}  \n\nfunction f() {\n  return 1;\n}\n"),
            (Language::Python, "def f():\n    return 1   \n\n\n# ---- section\n\n\ndef g():\n    return 2\n"),
            // Section comments after a unit whose line ends in a comment.
            (Language::TypeScript, "function f() {\n  return 1;\n} // end f\n\n// ---- section\n\nfunction g() {\n  return 2;\n}\n"),
            (Language::TypeScript, "function f() {\n  return 1;\n}; // end f\n\n// ---- a\n\n// ---- b\n\nfunction g() {\n  return 2;\n}\n"),
            (Language::Go, "package main\n\nfunc f() int {\n\treturn 1\n} // end f\n\n// ---- section\n\nfunc g() int {\n\treturn 2\n}\n"),
            (Language::Python, "class A:\n    def m(self):\n        return 1  # one\n\n\n# ---- section\n\n\ndef g():\n    return 2\n"),
            (Language::Python, "def f():\n    pass  # x\n# trailing section\n\n\ndef g():\n    return 2\n"),
            // The class's closer after a member's trailing comments.
            (Language::TypeScript, "class A {\n  m() {\n    return 1;\n  } // end m\n}\n\nfunction f() {\n  return 1;\n}\n"),
            (Language::TypeScript, "class A {\n  x = 1; /* a */ // b\n}\n\nfunction f() {\n  return 1;\n}\n"),
            (Language::Python, "class A:\n    x = (1)  # c\n    y = 2  # d\n\n\ndef g():\n    return 2\n"),
        ];
        let check = |lang: Language, src: &str, what: &str| {
            let Ok(ents) = parse_entities(lang, src) else {
                return;
            };
            let u = units(
                ents,
                src,
                lang.nests_members(),
                comments::openers(lang),
                &HashSet::new(),
            );
            let joined: String = u.iter().map(|e| &src[e.span.clone()]).collect();
            assert_eq!(joined, src, "{what}: units must tile the file");
            assert!(!starts_mid_line(&u, src), "{what}: {u:?}");
        };
        for &(lang, src) in cases {
            check(lang, src, src);
        }
        // Two definitions on one line: the one case that does.
        let shared = "class A:\n    x: int = 1; y = 2\n";
        let u = units(
            parse_entities(Language::Python, shared).unwrap(),
            shared,
            true,
            comments::openers(Language::Python),
            &HashSet::new(),
        );
        assert!(starts_mid_line(&u, shared), "{u:?}");
        let [mut b, mut o, mut t] = [u.clone(), u.clone(), u];
        assert!(shared_line::join([&mut b, &mut o, &mut t], [shared; 3]).is_some());
        assert!(!starts_mid_line(&b, shared));
        // The fixture corpus.
        fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(
            &crate::test_support::manifest_dir().join("../../tests/fixtures"),
            &mut files,
        );
        assert!(files.len() > 100, "fixture corpus not found");
        for path in files {
            let (Some(lang), Ok(src)) =
                (Language::from_path(&path), std::fs::read_to_string(&path))
            else {
                continue;
            };
            check(lang, &src, &path.display().to_string());
        }
    }

    /// A name each side adds to one class, in different units: no unit
    /// changed on both sides. Where ours adds a unit for it the entity merge
    /// gives the clean result; where it edits one, git's line merge does.
    #[test]
    fn doubled_name_across_units() {
        let base = "class C:\n    a = 1\n    b = 2\n    c = 3\n\n    def m(self):\n        \
                    x = 1\n        y = 2\n        return x + y\n\n    d = 4\n    e = 5\n    f = 6\n";
        let theirs = base.replace("f = 6\n", "f = twice = 6\n");
        let module = "doubled_members_python";
        for (added, strategy) in [
            ("a = 1\n    twice = 1\n", MergeStrategy::Entity),
            ("a = twice = 1\n", MergeStrategy::GitIdentical),
        ] {
            let ours = base.replace("a = 1\n", added);
            let [off, on] = with_stand_in(module, "twice", "f.py", [base, &ours, &theirs]);
            assert!(
                matches!(&off.outcome, MergeOutcome::Clean(m) if m.matches("twice").count() == 2),
                "{off:?}"
            );
            assert_eq!(off.strategy, strategy, "{off:?}");
            assert!(on.outcome.conflicts() > 0, "{on:?}");

            let renamed = ours.replace("class C:", "class Renamed:");
            let [_, on] = with_stand_in(module, "twice", "f.py", [base, &renamed, &theirs]);
            assert!(on.outcome.conflicts() > 0, "{on:?}");
        }
    }

    /// The rules for the next conflict shapes are asked but decline
    /// (bead yonk-cw5k9.2): a real conflict stays byte for byte what it was
    /// before they were there. None of these shapes is one a rule may solve.
    #[test]
    fn empty_rules_leave_conflicts_byte_for_byte() {
        // (path, base, ours, theirs, the conflict)
        let cases = [
            (
                "f.ts",
                "const a = 1;\n\nfunction f() {\n  return 1;\n}\n",
                "const a = 1;\n\nfunction f() {\n  return 2;\n}\n",
                "const a = 1;\n\nfunction f() {\n  return 3;\n}\n",
                "const a = 1;\n\nfunction f() {\n<<<<<<< ours\n  return 2;\n=======\n  return 3;\n>>>>>>> theirs\n}\n",
            ),
            (
                "i.ts",
                "import { a } from './a';\n\nexport const x = a;\n",
                "import { a } from './b';\n\nexport const x = a;\n",
                "import { a } from './c';\n\nexport const x = a;\n",
                "<<<<<<< ours\nimport { a } from './b';\n=======\nimport { a } from './c';\n>>>>>>> theirs\n\nexport const x = a;\n",
            ),
            (
                "l.py",
                "import os\n\nNAMES = [\n    \"a\",\n    \"b\",\n]\n",
                "import os\n\nNAMES = [\n    \"a\",\n    \"x\",\n]\n",
                "import os\n\nNAMES = [\n    \"a\",\n    \"y\",\n]\n",
                "import os\n\nNAMES = [\n    \"a\",\n<<<<<<< ours\n    \"x\",\n=======\n    \"y\",\n>>>>>>> theirs\n]\n",
            ),
            (
                "o.ts",
                "export const o = {\n  a: 1,\n  b: 2,\n};\n",
                "export const o = {\n  a: 1,\n  b: 3,\n};\n",
                "export const o = {\n  a: 1,\n  b: 4,\n};\n",
                "export const o = {\n  a: 1,\n<<<<<<< ours\n  b: 3,\n=======\n  b: 4,\n>>>>>>> theirs\n};\n",
            ),
            (
                "crlf.go",
                "package p\r\n\r\nfunc f() int {\r\n\treturn 1\r\n}\r\n",
                "package p\r\n\r\nfunc f() int {\r\n\treturn 2\r\n}\r\n",
                "package p\r\n\r\nfunc f() int {\r\n\treturn 3\r\n}\r\n",
                "package p\r\n\r\nfunc f() int {\r\n<<<<<<< ours\r\n\treturn 2\r\n=======\r\n\treturn 3\r\n>>>>>>> theirs\r\n}\r\n",
            ),
        ];
        for (path, base, ours, theirs, want) in cases {
            let r = run(path, base, ours, theirs);
            let want = MergeOutcome::Conflict {
                merged: want.to_owned(),
                conflicts: 1,
            };
            assert_eq!(r.outcome, want, "{path}");
        }
    }

    /// Each rule for the next conflict shapes is asked about a conflict, and
    /// what it answers is checked like every other clean result (bead
    /// yonk-cw5k9.2).
    #[test]
    fn rules_are_asked_and_their_results_checked() {
        const IMPORT: &str = "import { g } from './g';\n";
        // Where a unit starts: the blank line before `f` is part of it.
        const GOOD: [&str; 2] = [
            "\nfunction f() {\n  return g(5);\n}\n",
            "import { g } from './g';\n\nfunction f() {\n  return g(5);\n}\n",
        ];
        const TWICE: [&str; 2] = [
            "\nfunction f() {\n  return g(5);\n}\n\nfunction f() {\n  return g(5);\n}\n",
            "import { g } from './g';\n\nfunction f() {\n  return g(5);\n}\n\nfunction f() {\n  return g(5);\n}\n",
        ];
        // Ours dropped the import that this still needs.
        const UNBOUND: [&str; 2] = [
            "\nfunction f() {\n  return g(3);\n}\n",
            "\nfunction f() {\n  return g(3);\n}\n",
        ];
        let f = |value: &str| format!("\nfunction f() {{\n  return {value};\n}}\n");
        let with_import = |value: &str| format!("{IMPORT}{}", f(value));
        let (base, theirs) = (with_import("g(1)"), with_import("g(3)"));
        let (calls, drops) = (with_import("g(2)"), f("2"));
        let merge = |rule, ours: &str| {
            RULE.set(rule);
            let r = merge_files_report(
                Path::new("f.ts"),
                &base,
                ours,
                &theirs,
                &MergeOptions::default(),
            );
            RULE.set(None);
            r.unwrap()
        };
        for (module, whole) in [
            ("realigned_literal", false),
            ("import_edits", false),
            ("reflowed", false),
            ("beside_statement", false),
            ("list_removals", false),
            ("insert_before_reworded", false),
            ("keyed_list_items", false),
            ("trailing_comment", false),
            ("keyword_args_python", false),
            ("name_list_items", false),
            ("moved_in_body", false),
            ("object_keys", false),
            ("go_list_items", false),
            ("go_wire_set", false),
            ("union_members", false),
            ("line_endings", true),
            ("same_edit", true),
            ("moved", true),
            ("both_added_statements", true),
            ("renamed_beside", true),
        ] {
            let at = usize::from(whole);
            let good = merge(Some((module, GOOD[at])), &calls);
            let want = MergeOutcome::Clean(GOOD[1].to_owned());
            assert_eq!(good.outcome, want, "{module}");
            assert_eq!(good.strategy, MergeStrategy::Entity, "{module}");
            for (bad, ours) in [(TWICE[at], &calls), (UNBOUND[at], &drops)] {
                let off = merge(None, ours);
                let on = merge(Some((module, bad)), ours);
                assert!(on.outcome.conflicts() > 0, "{module}: {on:?}");
                if whole {
                    assert_eq!(on, off, "{module}");
                }
            }
        }
    }
}
