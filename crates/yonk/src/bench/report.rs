//! Output of `yonk bench`: the human report (headline, table of the merges
//! git or Yonk conflicted on, how often Yonk's clean result differs from the
//! human resolution, files both merged cleanly but differently), the
//! `--json` document, and the `merge 12/300` progress line.
//!
//! Rendering functions are pure (they return a `String`), so tests can
//! snapshot them; only [`Progress`] writes, and only to stderr when stderr is
//! a terminal, so stdout stays clean for pipes and `--json`.

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::Path;

use anyhow::Result;
use serde_json::{json, Value};
use yonk_core::line;
use yonk_core::merge::merge_files_traced;
use yonk_core::structured::{self, bump::BumpPolicy, with_bump_policy};
use yonk_core::{Language, MergeOptions, MergeOutcome};

use super::kinds;
use super::replay::{self, BenchSummary, MergeRecord, MergeView, ReplayOptions, Run};

/// Version of the `--json` document. Bumped only on a breaking change
/// (a field removed, renamed or retyped); new fields may be added without one.
pub const JSON_VERSION: u64 = 1;

/// Files listed per row of the table before it says `+N more`.
const MAX_FILES_IN_ROW: usize = 3;

/// The percentage of `part` in `total`, rounded *down* to a tenth, so the
/// report never overstates what Yonk removed. `None` when `total` is 0.
pub fn percent_tenths(part: usize, total: usize) -> Option<u64> {
    if total == 0 {
        return None;
    }
    // u128 so that `part * 1000` can't overflow.
    Some((part as u128 * 1000 / total as u128) as u64)
}

/// `333` tenths -> `"33.3"`, `500` -> `"50"`.
fn fmt_tenths(t: u64) -> String {
    if t % 10 == 0 {
        format!("{}", t / 10)
    } else {
        format!("{}.{}", t / 10, t % 10)
    }
}

/// The first line of the report:
/// `Yonk would have removed X of Y merge conflicts (Z%).`
pub fn headline(s: &BenchSummary) -> String {
    match percent_tenths(s.conflicts_removed, s.git_conflicts) {
        Some(t) => format!(
            "Yonk would have removed {} of {} merge conflicts ({}%).",
            s.conflicts_removed,
            s.git_conflicts,
            fmt_tenths(t)
        ),
        None => format!(
            "Yonk would have removed 0 of 0 merge conflicts ({} merges replayed, none conflicted with git).",
            s.merges
        ),
    }
}

/// The full human report: headline, totals, a table of every merge git
/// conflicted on, and the count of clean Yonk results that differ from the
/// committed (human) resolution. Ends with a newline.
pub fn render_text(summary: &BenchSummary, records: &[MergeRecord]) -> String {
    let s = summary;
    let mut out = String::new();
    out.push_str(&headline(s));
    out.push('\n');
    out.push_str(&format!(
        "{} merges replayed: {} conflicted with git, {} with Yonk",
        s.merges, s.git_conflicted_merges, s.yonk_conflicted_merges
    ));
    out.push_str(&format!("; {} conflicts added", s.conflicts_added));
    if s.clean_merges_refused > 0 {
        out.push_str(&format!(
            " ({} of them clean merges refused: no check finds git's clean result broken)",
            s.clean_merges_refused
        ));
    }
    if s.caught_breaks > 0 {
        out.push_str(&format!(
            "; {} caught breaks (git's clean result has a broken reference)",
            s.caught_breaks
        ));
    }
    if s.validation_rejected > 0 {
        out.push_str(&format!(
            "; {} file merges rejected by validation",
            s.validation_rejected
        ));
    }
    if s.skipped > 0 {
        out.push_str(&format!("; {} skipped (errors)", s.skipped));
    }
    out.push_str(".\n");

    let rows: Vec<[String; 7]> = records
        .iter()
        .filter(|r| !r.git_conflicted_files.is_empty() || !r.yonk_conflicted_files.is_empty())
        .map(|r| {
            [
                short(&r.commit).to_owned(),
                r.git_conflicted_files.len().to_string(),
                r.yonk_conflicted_files.len().to_string(),
                r.conflicts_removed().to_string(),
                r.conflicts_added().to_string(),
                match r.yonk_matches_human {
                    Some(true) => "same",
                    Some(false) => "differs",
                    None => "-",
                }
                .to_owned(),
                files_cell(&conflicted_files(r)),
            ]
        })
        .collect();
    if !rows.is_empty() {
        out.push('\n');
        out.push_str(&table(
            [
                "COMMIT", "GIT", "YONK", "REMOVED", "ADDED", "VS HUMAN", "FILES",
            ],
            &rows,
        ));
    }

    out.push_str(&kinds_table(records));

    let compared = s.matches_human + s.differs_from_human;
    if compared > 0 {
        out.push('\n');
        out.push_str(&format!(
            "{} of {} clean Yonk results differ from the human resolution.\n",
            s.differs_from_human, compared
        ));
    }

    let removed_compared = s.removed_match_human + s.removed_differ_human;
    if removed_compared > 0 {
        out.push('\n');
        out.push_str(&format!(
            "{} of {} conflicts Yonk removed match the human resolution, file by file",
            s.removed_match_human, removed_compared
        ));
        if s.removed_differ_human == 0 {
            out.push_str(".\n");
        } else {
            out.push_str("; these differ:\n");
            for r in records {
                for (path, _) in r.removed_vs_human.iter().filter(|(_, same)| !same) {
                    out.push_str(&format!("  {}  {path}\n", short(&r.commit)));
                }
            }
        }
    }

    if s.clean_diffs > 0 {
        out.push('\n');
        out.push_str(&format!(
            "{} files merged cleanly by both git and Yonk, but differently (git matches the human resolution on {}, Yonk on {}):\n",
            s.clean_diffs, s.clean_diffs_git_matches_human, s.clean_diffs_yonk_matches_human
        ));
        for r in records {
            for d in &r.clean_diffs {
                let human = match (d.git_matches_human, d.yonk_matches_human) {
                    (true, true) => "both match the human resolution",
                    (true, false) => "git's matches the human resolution",
                    (false, true) => "Yonk's matches the human resolution",
                    (false, false) => "neither matches the human resolution",
                };
                out.push_str(&format!("  {}  {}: {human}\n", short(&r.commit), d.path));
            }
        }
    }
    out
}

/// Conflicts per file kind (`bench/kinds.rs`), one row per kind git or
/// Yonk conflicted on, preceded by a blank line; empty when there were no
/// conflicts at all.
fn kinds_table(records: &[MergeRecord]) -> String {
    let counts = kinds::by_kind(records);
    let rows: Vec<[String; 5]> = kinds::Kind::ALL
        .iter()
        .zip(&counts)
        .filter(|(_, c)| c.git_conflicts > 0 || c.added > 0)
        .map(|(kind, c)| {
            [
                kind.label().to_owned(),
                c.git_conflicts.to_string(),
                c.removed.to_string(),
                c.added.to_string(),
                percent_tenths(c.removed, c.git_conflicts)
                    .map_or_else(|| "-".to_owned(), |t| format!("{}%", fmt_tenths(t))),
            ]
        })
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    format!(
        "\n{}",
        table(["KIND", "GIT", "REMOVED", "ADDED", "REMOVED %"], &rows)
    )
}

/// Files git or Yonk left conflicted, git's first, each once. Files only
/// Yonk conflicted on are marked `(yonk)` (conflicts Yonk added),
/// `(refused clean)` (conflicts added that are clean merges the driver
/// refused on structure alone) or `(caught break)`.
fn conflicted_files(r: &MergeRecord) -> Vec<String> {
    let mut files = r.git_conflicted_files.clone();
    files.extend(
        r.yonk_conflicted_files
            .iter()
            .filter(|f| !r.git_conflicted_files.contains(f))
            .map(|f| {
                if r.caught_break_files.contains(f) {
                    format!("{f} (caught break)")
                } else if r.refused_clean_files.contains(f) {
                    format!("{f} (refused clean)")
                } else {
                    format!("{f} (yonk)")
                }
            }),
    );
    files
}

/// Left-aligned text columns, right-aligned number columns (1..=4), two
/// spaces apart; the last column is not padded, so lines have no trailing
/// whitespace.
fn table<const N: usize>(header: [&str; N], rows: &[[String; N]]) -> String {
    let mut width = header.map(str::len);
    for row in rows {
        for (w, cell) in width.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let numeric = |i: usize| (1..=4).contains(&i);
    let line = |cells: [&str; N]| {
        let mut l = String::new();
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                l.push_str("  ");
            }
            if i + 1 == N {
                l.push_str(cell);
            } else if numeric(i) {
                l.push_str(&format!("{cell:>w$}", w = width[i]));
            } else {
                l.push_str(&format!("{cell:<w$}", w = width[i]));
            }
        }
        l.push('\n');
        l
    };
    let mut out = line(header);
    for row in rows {
        out.push_str(&line(std::array::from_fn(|i| row[i].as_str())));
    }
    out
}

fn files_cell(files: &[String]) -> String {
    let mut cell = files
        .iter()
        .take(MAX_FILES_IN_ROW)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > MAX_FILES_IN_ROW {
        cell.push_str(&format!(" +{} more", files.len() - MAX_FILES_IN_ROW));
    }
    cell
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// The `--json` document, printed as one pretty-printed JSON object on
/// stdout. Keys appear in the order listed here. Fields (version 1):
///
/// - `version` (int): [`JSON_VERSION`].
/// - `summary` (object), totals over the run:
///   - `merges`: merges replayed successfully;
///   - `skipped`: merges that could not be replayed (errors);
///   - `git_conflicted_merges` / `yonk_conflicted_merges`: merges with at
///     least one conflicted file under plain git / under Yonk;
///   - `git_conflicts` / `yonk_conflicts`: conflicted files, summed;
///   - `conflicts_removed`: files git conflicted on that Yonk merged cleanly;
///   - `conflicts_added`: files Yonk conflicted on that git merged cleanly,
///     minus the caught breaks;
///   - `caught_breaks`: files Yonk conflicted on that git merged cleanly
///     where git's clean result has a broken reference (`yonk check`'s
///     semantic check) or a break the merge driver counts
///     (`MergeReport::breaks`, which includes a literal key both sides
///     added differently, bead yonk-k4fz): a break Yonk caught, not a
///     false conflict. A conflict the driver keeps on structure alone
///     (`MergeReport::refused_clean`) stays in `conflicts_added`;
///   - `clean_merges_refused`: of `conflicts_added`, those refused clean
///     merges (bead yonk-bokd): the driver kept the conflict on structure
///     alone (an edit or move against a delete, say) and no check finds
///     git's clean result broken;
///   - `conflicts_removed_percent` (number or `null`): `conflicts_removed`
///     as a percentage of `git_conflicts`, rounded down to one decimal;
///     `null` when git had no conflicts;
///   - `matches_human` / `differs_from_human`: merges whose clean Yonk
///     result equals / differs from the committed human resolution;
///   - `validation_rejected`: file merges whose clean entity result
///     validation rejected;
///   - `removed_match_human` / `removed_differ_human`: conflicts (files)
///     Yonk removed whose result equals / differs from the human
///     resolution, counted per file even when other files still conflict;
///   - `clean_diffs`: files both git and Yonk merged cleanly but to
///     different contents; `clean_diffs_git_matches_human` /
///     `clean_diffs_yonk_matches_human`: of those, files where git's / Yonk's
///     result equals the human resolution;
///   - `by_kind` (object): per file kind (`code`, `lockfile`, `changelog`,
///     `config`, `docs`, `generated`, `other`, always all seven, in that order; see
///     `bench/kinds.rs`), `{git_conflicts, removed, added}`, counted like
///     `git_conflicts`, `conflicts_removed` and `conflicts_added` (caught
///     breaks are not `added`).
///   - `by_file` (object): the same seven kinds, each an array of
///     `{file, git_conflicts, removed, added}`, one entry per file name
///     (`package.json`, `go.mod`; every GitHub Actions workflow counts as
///     `.github/workflows/*`, see `kinds::file_group`), most git conflicts
///     first; each kind's entries sum to its `by_kind` counts (bead yonk-clig).
///   - `removed_by_bump` (int, added by [`BumpRemovals::add_to_json`]): of
///     `conflicts_removed`, the files removed only because the bump rule
///     took the higher version of something bumped on both sides; each
///     `by_kind` entry gets its own `removed_by_bump` too (bead yonk-slg.53).
///   - With `--driver`, the Yonk-engine verdicts (`clean_merges_refused`,
///     `refused_clean_files` and every `removed_by_bump*` field) are absent:
///     they are Yonk's reasons, not the external driver's (bead yonk-s88m).
/// - `merges` (array), one entry per replayed merge, newest first:
///   - `commit` (string): full hash of the merge commit;
///   - `git_conflicted_files` / `yonk_conflicted_files` (string arrays,
///     sorted): files left conflicted by plain git / by Yonk;
///   - `conflicts_removed` / `conflicts_added` / `caught_breaks` (int);
///   - `caught_break_files` (string array, sorted): the caught breaks;
///   - `clean_merges_refused` (int) and `refused_clean_files` (string
///     array, sorted): the conflicts added that are refused clean merges;
///   - `yonk_matches_human` (bool or `null`): `null` when there was nothing
///     to compare (git merged cleanly, or Yonk still conflicted);
///   - `validation_rejected` (int);
///   - `removed_vs_human` (array, sorted by path): each conflict Yonk
///     removed, as `{path, matches_human}`;
///   - `clean_diffs` (array, sorted by path): files both merged cleanly but
///     differently, each `{path, git_matches_human, yonk_matches_human}`.
///   - `removed_by_bump` (int) and `removed_by_bump_files` (string array,
///     sorted): see `summary.removed_by_bump`.
pub fn json_document(summary: &BenchSummary, records: &[MergeRecord]) -> Value {
    let s = summary;
    let percent = percent_tenths(s.conflicts_removed, s.git_conflicts).map(|t| t as f64 / 10.0);
    json!({
        "version": JSON_VERSION,
        "summary": {
            "merges": s.merges,
            "skipped": s.skipped,
            "git_conflicted_merges": s.git_conflicted_merges,
            "yonk_conflicted_merges": s.yonk_conflicted_merges,
            "git_conflicts": s.git_conflicts,
            "yonk_conflicts": s.yonk_conflicts,
            "conflicts_removed": s.conflicts_removed,
            "conflicts_removed_percent": percent,
            "conflicts_added": s.conflicts_added,
            "caught_breaks": s.caught_breaks,
            "clean_merges_refused": s.clean_merges_refused,
            "clean_diffs": s.clean_diffs,
            "clean_diffs_git_matches_human": s.clean_diffs_git_matches_human,
            "clean_diffs_yonk_matches_human": s.clean_diffs_yonk_matches_human,
            "matches_human": s.matches_human,
            "differs_from_human": s.differs_from_human,
            "validation_rejected": s.validation_rejected,
            "removed_match_human": s.removed_match_human,
            "removed_differ_human": s.removed_differ_human,
            "by_kind": kinds::to_json(&kinds::by_kind(records)),
            "by_file": kinds::by_file_to_json(&kinds::by_file(records)),
        },
        "merges": records.iter().map(|r| json!({
            "commit": r.commit,
            "git_conflicted_files": r.git_conflicted_files,
            "yonk_conflicted_files": r.yonk_conflicted_files,
            "conflicts_removed": r.conflicts_removed(),
            "conflicts_added": r.conflicts_added(),
            "caught_breaks": r.caught_breaks(),
            "caught_break_files": r.caught_break_files,
            "clean_merges_refused": r.clean_merges_refused(),
            "refused_clean_files": r.refused_clean_files,
            "yonk_matches_human": r.yonk_matches_human,
            "validation_rejected": r.validation_rejected,
            "removed_vs_human": r.removed_vs_human.iter().map(|(path, same)| json!({
                "path": path,
                "matches_human": same,
            })).collect::<Vec<_>>(),
            "clean_diffs": r.clean_diffs.iter().map(|d| json!({
                "path": d.path,
                "git_matches_human": d.git_matches_human,
                "yonk_matches_human": d.yonk_matches_human,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// [`json_document`] as text, with a trailing newline. The CLI adds the
/// hunk counts to the document first, so only the tests call this.
#[allow(dead_code)]
pub fn render_json(summary: &BenchSummary, records: &[MergeRecord]) -> Result<String> {
    let mut text = serde_json::to_string_pretty(&json_document(summary, records))?;
    text.push('\n');
    Ok(text)
}

/// The progress text for merge `done` of `total`: `merge 12/300`.
pub fn progress_line(done: usize, total: usize) -> String {
    format!("merge {done}/{total}")
}

/// `merge 12/300` progress, redrawn in place on stderr. Does nothing unless
/// enabled, which [`Progress::stderr`] does only when stderr is a terminal.
pub struct Progress {
    total: usize,
    enabled: bool,
    drawn: bool,
}

impl Progress {
    /// Progress on stderr, enabled only if stderr is a TTY.
    pub fn stderr(total: usize) -> Progress {
        Progress::new(total, std::io::stderr().is_terminal())
    }

    pub fn new(total: usize, enabled: bool) -> Progress {
        Progress {
            total,
            enabled: enabled && total > 0,
            drawn: false,
        }
    }

    /// Show that merge `done` (1-based) is being replayed.
    pub fn tick(&mut self, done: usize) {
        if self.enabled {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K{}", progress_line(done, self.total));
            let _ = err.flush();
            self.drawn = true;
        }
    }

    /// Erase the progress line, before other stderr output or at the end.
    pub fn clear(&mut self) {
        if self.drawn {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K");
            let _ = err.flush();
            self.drawn = false;
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.clear();
    }
}

/// [`replay::replay`] with a progress line on stderr (TTY only). Errors on
/// single merges go to `on_error` with the progress line cleared first.
/// Each merge's [`replay::MergeView`]s go to `inspect` (see
/// [`replay::replay_merge_inspect`]).
pub fn replay_with_progress(
    opts: &ReplayOptions,
    mut on_error: impl FnMut(&str, &anyhow::Error),
    inspect: &mut dyn FnMut(&replay::MergeView<'_>),
) -> Result<(Vec<MergeRecord>, BenchSummary)> {
    let merges = replay::list_merges(opts)?;
    let scratch = replay::Scratch::new()?;
    let mut progress = Progress::stderr(merges.len());
    let mut records = Vec::with_capacity(merges.len());
    let mut skipped = 0;
    for (i, m) in merges.iter().enumerate() {
        progress.tick(i + 1);
        match replay::replay_merge_inspect(&opts.repo, &scratch, &opts.yonk_bin, m, i, inspect) {
            Ok(r) => records.push(r),
            Err(e) => {
                skipped += 1;
                progress.clear();
                on_error(&m.commit, &e);
            }
        }
    }
    progress.clear();
    let summary = BenchSummary::from_records(&records, skipped);
    Ok((records, summary))
}

/// Conflicts Yonk removed only because of the version-bump rule
/// (`merge.yonk.bumps=higher`, the default; bead yonk-slg.53), so the
/// headline can say how many of its removed conflicts came from taking the
/// higher version rather than from merging structure.
///
/// Collected through [`BumpRemovals::inspect`] on the Yonk run of each
/// merge. A conflict Yonk removed (a file git conflicted on and the Yonk run
/// merged cleanly) counts for structured files and supported code files
/// when merging the file's base, ours
/// and theirs again in-process, the way the merge driver does, is clean
/// with at least one resolved bump under [`BumpPolicy::Higher`] but not
/// clean under [`BumpPolicy::Conflict`]. Criss-cross merges with two bases
/// use a reconstructed virtual base. Paths that conflicted while building
/// it and merges with three or more bases are excluded.
#[derive(Debug, Default)]
pub struct BumpRemovals {
    /// Merge commit -> files removed only by a bump resolution, sorted.
    by_merge: HashMap<String, Vec<String>>,
}

impl BumpRemovals {
    /// Re-merge the conflicts this Yonk run removed from structured files and code,
    /// with the bump rule off, and keep those that conflict then. Rebuilding a
    /// virtual base with `git merge-tree` may write scratch objects but
    /// leaves refs and the worktree untouched. Skip unreadable files.
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        if view.run != Run::Yonk {
            return;
        }
        let mut base = None;
        let mut files = Vec::new();
        for path in view.git_conflicted {
            if view.conflicted.binary_search(path).is_ok()
                || (structured::format_for(Path::new(path)).is_none()
                    && Language::from_path(Path::new(path)).is_none())
            {
                continue;
            }
            let base_rev = base.get_or_insert_with(|| merge_base_tree(view));
            let Some(base_rev) = base_rev.as_ref() else {
                break;
            };
            if matches!(base_rev, BaseRev::Virtual { conflicted, .. } if conflicted.contains(path))
            {
                continue;
            }
            if let Some([b, o, t]) = versions(view, base_rev, path) {
                if clean_only_by_bump(Path::new(path), &b, &o, &t) {
                    files.push(path.clone());
                }
            }
        }
        if !files.is_empty() {
            files.sort();
            self.by_merge.insert(view.merge.commit.clone(), files);
        }
    }

    /// The files of `commit` removed only by a bump resolution.
    pub fn files(&self, commit: &str) -> &[String] {
        self.by_merge.get(commit).map_or(&[], Vec::as_slice)
    }

    /// The total over `records`, and per [`kinds::Kind`] in
    /// [`kinds::Kind::ALL`] order.
    pub fn totals(&self, records: &[MergeRecord]) -> (usize, [usize; kinds::Kind::COUNT]) {
        let mut per_kind = [0usize; kinds::Kind::COUNT];
        let mut total = 0;
        for r in records {
            for f in self.files(&r.commit) {
                total += 1;
                let kind = kinds::classify_in(f, r);
                if let Some(i) = kinds::Kind::ALL.iter().position(|k| *k == kind) {
                    per_kind[i] += 1;
                }
            }
        }
        (total, per_kind)
    }

    /// Add `summary.removed_by_bump`, `removed_by_bump` to every
    /// `summary.by_kind` entry, and `removed_by_bump` /
    /// `removed_by_bump_files` (sorted) to every merge of `doc`, matched by
    /// commit. All 0 or empty on a repo without bump resolutions.
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord]) {
        let (total, per_kind) = self.totals(records);
        if let Some(summary) = doc.get_mut("summary").and_then(Value::as_object_mut) {
            summary.insert("removed_by_bump".into(), json!(total));
            if let Some(by_kind) = summary.get_mut("by_kind").and_then(Value::as_object_mut) {
                for (kind, n) in kinds::Kind::ALL.iter().zip(per_kind) {
                    if let Some(k) = by_kind.get_mut(kind.label()).and_then(Value::as_object_mut) {
                        k.insert("removed_by_bump".into(), json!(n));
                    }
                }
            }
        }
        if let Some(merges) = doc.get_mut("merges").and_then(Value::as_array_mut) {
            for m in merges {
                let Some(obj) = m.as_object_mut() else {
                    continue;
                };
                let files = obj
                    .get("commit")
                    .and_then(Value::as_str)
                    .map_or(&[][..], |c| self.files(c));
                obj.insert("removed_by_bump".into(), json!(files.len()));
                obj.insert("removed_by_bump_files".into(), json!(files));
            }
        }
    }

    /// One line for the human report, preceded by a blank line, when the
    /// bump rule removed any conflict; empty otherwise.
    pub fn render_text(&self, records: &[MergeRecord]) -> String {
        let (total, _) = self.totals(records);
        if total == 0 {
            return String::new();
        }
        let removed: usize = records.iter().map(MergeRecord::conflicts_removed).sum();
        format!(
            "\n{total} of the {removed} conflicts Yonk removed were removed only by the version-bump rule (merge.yonk.bumps=higher: take the higher version for eligible bumps in structured files and code).\n"
        )
    }
}

enum BaseRev {
    Empty,
    Commit(String),
    Virtual {
        tree: String,
        conflicted: Vec<String>,
        bases: [String; 2],
    },
}

fn merge_base_tree(view: &MergeView<'_>) -> Option<BaseRev> {
    let out = view
        .git()
        .args([
            "merge-base",
            "--all",
            &view.merge.parent1,
            &view.merge.parent2,
        ])
        .output()
        .ok()?;
    match out.status.code()? {
        1 if out.stdout.is_empty() => return Some(BaseRev::Empty),
        0 => (),
        _ => return None,
    }
    let text = std::str::from_utf8(&out.stdout).ok()?;
    let mut bases = text.split_whitespace();
    let first = bases.next()?;
    let Some(second) = bases.next() else {
        return Some(BaseRev::Commit(first.to_owned()));
    };
    // More bases would require intermediate virtual commits.
    if bases.next().is_some() {
        return None;
    }
    let merged = view
        .run_attr_git()
        .args(["merge-tree", "--write-tree", "--name-only", first, second])
        .output()
        .ok()?;
    let (tree, conflicted) = parse_merge_tree(
        merged.status.code(),
        std::str::from_utf8(&merged.stdout).ok()?,
    )?;
    Some(BaseRev::Virtual {
        tree,
        conflicted,
        bases: [first.to_owned(), second.to_owned()],
    })
}

fn parse_merge_tree(code: Option<i32>, stdout: &str) -> Option<(String, Vec<String>)> {
    let mut lines = stdout.lines();
    let tree = lines.next()?.trim();
    if tree.is_empty() || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut paths = Vec::new();
    match code? {
        0 => (),
        1 => {
            paths.extend(lines.take_while(|line| !line.is_empty()).map(str::to_owned));
            paths.sort();
            paths.dedup();
        }
        _ => return None,
    }
    Some((tree.to_owned(), paths))
}

/// Base, ours and theirs of `path` as UTF-8 text (the driver reads text).
fn versions(view: &MergeView<'_>, base: &BaseRev, path: &str) -> Option<[String; 3]> {
    let blob = |rev: &str| -> Option<String> {
        let spec = format!("{rev}:{path}");
        let bytes = view
            .git_stdout(&["cat-file", "blob", &spec], "reading a file")
            .ok()?;
        String::from_utf8(bytes).ok()
    };
    let b = match base {
        BaseRev::Empty => String::new(),
        BaseRev::Commit(commit) => blob(commit).unwrap_or_default(),
        BaseRev::Virtual { tree, bases, .. } => match blob(tree) {
            Some(text) => text,
            None => {
                // Only infer both-added if the path was absent throughout.
                // A failed read or an inner rename/delete is ambiguous.
                for rev in [tree, &bases[0], &bases[1]] {
                    let entries = view
                        .git_stdout(
                            &["--literal-pathspecs", "ls-tree", rev, "--", path],
                            "checking for a base path",
                        )
                        .ok()?;
                    if !entries.is_empty() {
                        return None;
                    }
                }
                String::new()
            }
        },
    };
    Some([b, blob(&view.merge.parent1)?, blob(&view.merge.parent2)?])
}

/// Whether the merge driver's file merge of `path` is clean only because it
/// took the higher version of something bumped on both sides: clean with at
/// least one resolved bump under [`BumpPolicy::Higher`], not clean (or an
/// error, which the driver turns into a line merge) under
/// [`BumpPolicy::Conflict`].
pub fn clean_only_by_bump(path: &Path, base: &str, ours: &str, theirs: &str) -> bool {
    let opts = MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            level: line::MergeLevel::Zealous,
            ..Default::default()
        },
        ..MergeOptions::default()
    };
    let clean = |policy| {
        let (report, bumps) = with_bump_policy(policy, || {
            merge_files_traced(path, base, ours, theirs, &opts, None)
        });
        let clean = matches!(report, Ok(r) if matches!(r.outcome, MergeOutcome::Clean(_)));
        (clean, bumps)
    };
    let (clean_higher, bumps) = clean(BumpPolicy::Higher);
    if !clean_higher || bumps.is_empty() {
        return false;
    }
    !clean(BumpPolicy::Conflict).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_merge_tree_cases() {
        assert_eq!(
            parse_merge_tree(Some(0), "abc123\n"),
            Some(("abc123".into(), vec![]))
        );
        assert_eq!(
            parse_merge_tree(Some(1), "abc123\na\nb\na\n\nmessage\n"),
            Some(("abc123".into(), vec!["a".into(), "b".into()]))
        );
        for (code, stdout) in [(2, "abc123"), (0, ""), (1, "invalid")] {
            assert!(parse_merge_tree(Some(code), stdout).is_none());
        }
    }

    /// Only a clean merge that needs a bump resolution counts.
    #[test]
    fn clean_only_by_bump_cases() {
        let pj = |express: &str, extra: &str| {
            format!("{{\n  \"name\": \"app\",\n  \"dependencies\": {{\n{extra}    \"express\": \"{express}\"\n  }}\n}}\n")
        };
        let path = Path::new("package.json");
        let base = pj("^4.17.1", "");
        // Both sides bump express: clean only by taking the higher.
        assert!(clean_only_by_bump(
            path,
            &base,
            &pj("^4.18.2", ""),
            &pj("^4.21.0", "")
        ));
        // Different keys on each side: clean without any bump.
        let ours = pj("^4.17.1", "    \"chalk\": \"^5.0.0\",\n");
        let theirs = pj("^4.18.2", "");
        assert!(!clean_only_by_bump(path, &base, &ours, &theirs));
        // A caret against a tilde: the bump rule does not settle it.
        assert!(!clean_only_by_bump(
            path,
            &base,
            &pj("^4.18.2", ""),
            &pj("~4.21.0", "")
        ));
        // An ordinary assignment is not a version bump.
        let py = Path::new("m.py");
        assert!(!clean_only_by_bump(py, "x = 1\n", "x = 2\n", "x = 3\n"));
    }

    #[test]
    fn bump_removals_render_nothing_when_empty() {
        let (records, _) = fixture();
        let b = BumpRemovals::default();
        assert_eq!(b.render_text(&records), "");
        assert_eq!(b.totals(&records), (0, [0; kinds::Kind::COUNT]));
        let mut doc = json_document(&BenchSummary::from_records(&records, 0), &records);
        b.add_to_json(&mut doc, &records);
        assert_eq!(doc["summary"]["removed_by_bump"], 0);
        assert_eq!(doc["summary"]["by_kind"]["config"]["removed_by_bump"], 0);
        assert_eq!(doc["merges"][0]["removed_by_bump_files"], json!([]));
    }
    use crate::bench::replay::CleanDiff;

    fn rec(commit: &str, git: &[&str], yonk: &[&str], human: Option<bool>) -> MergeRecord {
        MergeRecord {
            commit: commit.into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: git.iter().map(|s| s.to_string()).collect(),
            yonk_conflicted_files: yonk.iter().map(|s| s.to_string()).collect(),
            yonk_matches_human: human,
            validation_rejected: 0,
            // Each removed file matches unless the whole merge differs.
            removed_vs_human: git
                .iter()
                .filter(|f| !yonk.contains(f))
                .map(|f| (f.to_string(), human != Some(false)))
                .collect(),
            caught_break_files: Vec::new(),
            refused_clean_files: Vec::new(),
        }
    }

    /// A fixed run: one clean merge, a false conflict Yonk removes and
    /// matches, a real conflict, a removal that differs from the human, and
    /// a merge with many files where Yonk removes some, plus a merge git
    /// merged cleanly where Yonk added a conflict and another file both
    /// merged cleanly but differently.
    fn fixture() -> (Vec<MergeRecord>, BenchSummary) {
        let mut clean = rec("1111111111111111111111111111111111111111", &[], &[], None);
        clean.clean_diffs = vec![CleanDiff {
            path: "lib.go".into(),
            git_matches_human: true,
            yonk_matches_human: false,
        }];
        let mut partial = rec(
            "5555555555555555555555555555555555555555",
            &["a.py", "b.py", "c.py", "d.py", "e.py"],
            &["e.py"],
            None,
        );
        // Yonk still conflicts on e.py, but b.py, which it removed, differs.
        partial.removed_vs_human[1].1 = false;
        let records = vec![
            clean,
            rec(
                "2222222222222222222222222222222222222222",
                &["src/m.py"],
                &[],
                Some(true),
            ),
            rec(
                "3333333333333333333333333333333333333333",
                &["r.go"],
                &["r.go"],
                None,
            ),
            rec(
                "4444444444444444444444444444444444444444",
                &["app.ts"],
                &[],
                Some(false),
            ),
            partial,
            rec(
                "6666666666666666666666666666666666666666",
                &[],
                &["x.ts"],
                None,
            ),
        ];
        let summary = BenchSummary::from_records(&records, 1);
        (records, summary)
    }

    #[test]
    fn text_report_snapshot() {
        let (records, summary) = fixture();
        let expected = "\
Yonk would have removed 6 of 8 merge conflicts (75%).
6 merges replayed: 4 conflicted with git, 3 with Yonk; 1 conflicts added; 1 skipped (errors).

COMMIT        GIT  YONK  REMOVED  ADDED  VS HUMAN  FILES
222222222222    1     0        1      0  same      src/m.py
333333333333    1     1        0      0  -         r.go
444444444444    1     0        1      0  differs   app.ts
555555555555    5     1        4      0  -         a.py, b.py, c.py +2 more
666666666666    0     1        0      1  -         x.ts (yonk)

KIND  GIT  REMOVED  ADDED  REMOVED %
code    8        6      1  75%

1 of 2 clean Yonk results differ from the human resolution.

4 of 6 conflicts Yonk removed match the human resolution, file by file; these differ:
  444444444444  app.ts
  555555555555  b.py

1 files merged cleanly by both git and Yonk, but differently (git matches the human resolution on 1, Yonk on 0):
  111111111111  lib.go: git's matches the human resolution
";
        assert_eq!(render_text(&summary, &records), expected);
    }

    #[test]
    fn text_report_without_conflicts() {
        let records = vec![rec("abc", &[], &[], None)];
        let summary = BenchSummary::from_records(&records, 0);
        assert_eq!(
            render_text(&summary, &records),
            "Yonk would have removed 0 of 0 merge conflicts (1 merges replayed, none conflicted with git).\n\
             1 merges replayed: 0 conflicted with git, 0 with Yonk; 0 conflicts added.\n"
        );
        let empty = BenchSummary::default();
        assert!(render_text(&empty, &[]).starts_with("Yonk would have removed 0 of 0"));
    }

    #[test]
    fn json_snapshot() {
        let (records, summary) = fixture();
        let expected = r#"{
  "version": 1,
  "summary": {
    "merges": 6,
    "skipped": 1,
    "git_conflicted_merges": 4,
    "yonk_conflicted_merges": 3,
    "git_conflicts": 8,
    "yonk_conflicts": 3,
    "conflicts_removed": 6,
    "conflicts_removed_percent": 75.0,
    "conflicts_added": 1,
    "caught_breaks": 0,
    "clean_merges_refused": 0,
    "clean_diffs": 1,
    "clean_diffs_git_matches_human": 1,
    "clean_diffs_yonk_matches_human": 0,
    "matches_human": 1,
    "differs_from_human": 1,
    "validation_rejected": 0,
    "removed_match_human": 4,
    "removed_differ_human": 2,
    "by_kind": {
      "code": {
        "git_conflicts": 8,
        "removed": 6,
        "added": 1
      },
      "lockfile": {
        "git_conflicts": 0,
        "removed": 0,
        "added": 0
      },
      "changelog": {
        "git_conflicts": 0,
        "removed": 0,
        "added": 0
      },
      "config": {
        "git_conflicts": 0,
        "removed": 0,
        "added": 0
      },
      "docs": {
        "git_conflicts": 0,
        "removed": 0,
        "added": 0
      },
      "generated": {
        "git_conflicts": 0,
        "removed": 0,
        "added": 0
      },
      "other": {
        "git_conflicts": 0,
        "removed": 0,
        "added": 0
      }
    },
    "by_file": {
      "code": [
        {
          "file": "a.py",
          "git_conflicts": 1,
          "removed": 1,
          "added": 0
        },
        {
          "file": "app.ts",
          "git_conflicts": 1,
          "removed": 1,
          "added": 0
        },
        {
          "file": "b.py",
          "git_conflicts": 1,
          "removed": 1,
          "added": 0
        },
        {
          "file": "c.py",
          "git_conflicts": 1,
          "removed": 1,
          "added": 0
        },
        {
          "file": "d.py",
          "git_conflicts": 1,
          "removed": 1,
          "added": 0
        },
        {
          "file": "e.py",
          "git_conflicts": 1,
          "removed": 0,
          "added": 0
        },
        {
          "file": "m.py",
          "git_conflicts": 1,
          "removed": 1,
          "added": 0
        },
        {
          "file": "r.go",
          "git_conflicts": 1,
          "removed": 0,
          "added": 0
        },
        {
          "file": "x.ts",
          "git_conflicts": 0,
          "removed": 0,
          "added": 1
        }
      ],
      "lockfile": [],
      "changelog": [],
      "config": [],
      "docs": [],
      "generated": [],
      "other": []
    }
  },
  "merges": [
    {
      "commit": "1111111111111111111111111111111111111111",
      "git_conflicted_files": [],
      "yonk_conflicted_files": [],
      "conflicts_removed": 0,
      "conflicts_added": 0,
      "caught_breaks": 0,
      "caught_break_files": [],
      "clean_merges_refused": 0,
      "refused_clean_files": [],
      "yonk_matches_human": null,
      "validation_rejected": 0,
      "removed_vs_human": [],
      "clean_diffs": [
        {
          "path": "lib.go",
          "git_matches_human": true,
          "yonk_matches_human": false
        }
      ]
    },
    {
      "commit": "2222222222222222222222222222222222222222",
      "git_conflicted_files": [
        "src/m.py"
      ],
      "yonk_conflicted_files": [],
      "conflicts_removed": 1,
      "conflicts_added": 0,
      "caught_breaks": 0,
      "caught_break_files": [],
      "clean_merges_refused": 0,
      "refused_clean_files": [],
      "yonk_matches_human": true,
      "validation_rejected": 0,
      "removed_vs_human": [
        {
          "path": "src/m.py",
          "matches_human": true
        }
      ],
      "clean_diffs": []
    },
    {
      "commit": "3333333333333333333333333333333333333333",
      "git_conflicted_files": [
        "r.go"
      ],
      "yonk_conflicted_files": [
        "r.go"
      ],
      "conflicts_removed": 0,
      "conflicts_added": 0,
      "caught_breaks": 0,
      "caught_break_files": [],
      "clean_merges_refused": 0,
      "refused_clean_files": [],
      "yonk_matches_human": null,
      "validation_rejected": 0,
      "removed_vs_human": [],
      "clean_diffs": []
    },
    {
      "commit": "4444444444444444444444444444444444444444",
      "git_conflicted_files": [
        "app.ts"
      ],
      "yonk_conflicted_files": [],
      "conflicts_removed": 1,
      "conflicts_added": 0,
      "caught_breaks": 0,
      "caught_break_files": [],
      "clean_merges_refused": 0,
      "refused_clean_files": [],
      "yonk_matches_human": false,
      "validation_rejected": 0,
      "removed_vs_human": [
        {
          "path": "app.ts",
          "matches_human": false
        }
      ],
      "clean_diffs": []
    },
    {
      "commit": "5555555555555555555555555555555555555555",
      "git_conflicted_files": [
        "a.py",
        "b.py",
        "c.py",
        "d.py",
        "e.py"
      ],
      "yonk_conflicted_files": [
        "e.py"
      ],
      "conflicts_removed": 4,
      "conflicts_added": 0,
      "caught_breaks": 0,
      "caught_break_files": [],
      "clean_merges_refused": 0,
      "refused_clean_files": [],
      "yonk_matches_human": null,
      "validation_rejected": 0,
      "removed_vs_human": [
        {
          "path": "a.py",
          "matches_human": true
        },
        {
          "path": "b.py",
          "matches_human": false
        },
        {
          "path": "c.py",
          "matches_human": true
        },
        {
          "path": "d.py",
          "matches_human": true
        }
      ],
      "clean_diffs": []
    },
    {
      "commit": "6666666666666666666666666666666666666666",
      "git_conflicted_files": [],
      "yonk_conflicted_files": [
        "x.ts"
      ],
      "conflicts_removed": 0,
      "conflicts_added": 1,
      "caught_breaks": 0,
      "caught_break_files": [],
      "clean_merges_refused": 0,
      "refused_clean_files": [],
      "yonk_matches_human": null,
      "validation_rejected": 0,
      "removed_vs_human": [],
      "clean_diffs": []
    }
  ]
}
"#;
        assert_eq!(render_json(&summary, &records).unwrap(), expected);
    }

    #[test]
    fn json_parses_and_has_totals() {
        let (records, summary) = fixture();
        let text = render_json(&summary, &records).unwrap();
        let v: Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(v["version"], JSON_VERSION);
        assert_eq!(v["summary"]["merges"], 6);
        assert_eq!(v["summary"]["git_conflicts"], 8);
        assert_eq!(v["summary"]["conflicts_removed"], 6);
        assert_eq!(v["summary"]["conflicts_added"], 1);
        assert_eq!(v["summary"]["clean_diffs"], 1);
        assert_eq!(v["merges"].as_array().unwrap().len(), 6);

        // No conflicts: the percentage is null, not NaN or a division by zero.
        let empty = render_json(&BenchSummary::default(), &[]).unwrap();
        let v: Value = serde_json::from_str(&empty).unwrap();
        assert!(v["summary"]["conflicts_removed_percent"].is_null());
    }

    /// Conflicts in a lockfile, a changelog, config, docs and code, some
    /// removed, one added.
    fn mixed_kinds() -> (Vec<MergeRecord>, BenchSummary) {
        let records = vec![
            rec(
                "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1",
                &["CHANGELOG.md", "package-lock.json", "src/a.ts"],
                &["src/a.ts"],
                None,
            ),
            rec(
                "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2",
                &["config.yaml", "go.sum", "web/yarn.lock"],
                &["go.sum"],
                None,
            ),
            rec(
                "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3",
                &["README.md", "main.go"],
                &["README.md", "package.json"],
                None,
            ),
        ];
        let summary = BenchSummary::from_records(&records, 0);
        (records, summary)
    }

    #[test]
    fn json_has_counts_by_kind() {
        let (records, summary) = mixed_kinds();
        let v: Value = serde_json::from_str(&render_json(&summary, &records).unwrap()).unwrap();
        let by_kind = v["summary"]["by_kind"].as_object().expect("by_kind object");
        let keys: Vec<&str> = by_kind.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "code",
                "lockfile",
                "changelog",
                "config",
                "docs",
                "generated",
                "other"
            ]
        );
        // (kind, git_conflicts, removed, added)
        let expected = [
            ("code", 2, 1, 0),
            ("lockfile", 3, 2, 0),
            ("changelog", 1, 1, 0),
            ("config", 1, 1, 1),
            ("docs", 1, 0, 0),
            ("generated", 0, 0, 0),
            ("other", 0, 0, 0),
        ];
        for (kind, git, removed, added) in expected {
            let k = &by_kind[kind];
            assert_eq!(k["git_conflicts"], git, "{kind}");
            assert_eq!(k["removed"], removed, "{kind}");
            assert_eq!(k["added"], added, "{kind}");
        }
        // The kinds add up to the totals.
        let sum =
            |field: &str| -> u64 { by_kind.values().map(|k| k[field].as_u64().unwrap()).sum() };
        assert_eq!(sum("git_conflicts"), summary.git_conflicts as u64);
        assert_eq!(sum("removed"), summary.conflicts_removed as u64);
        assert_eq!(sum("added"), summary.conflicts_added as u64);

        // No records: every kind is present, at zero.
        let v = json_document(&BenchSummary::default(), &[]);
        assert_eq!(v["summary"]["by_kind"]["lockfile"]["git_conflicts"], 0);
        assert_eq!(v["summary"]["by_kind"].as_object().unwrap().len(), 7);
    }

    #[test]
    fn text_has_table_by_kind() {
        let (records, _) = mixed_kinds();
        assert_eq!(
            kinds_table(&records),
            "
KIND       GIT  REMOVED  ADDED  REMOVED %
code         2        1      0  50%
lockfile     3        2      0  66.6%
changelog    1        1      0  100%
config       1        1      1  100%
docs         1        0      0  0%
"
        );
        assert_eq!(kinds_table(&[]), "");
        // A kind with only added conflicts has no percentage.
        let added_only = [rec("d4", &[], &["notes.bin"], None)];
        assert_eq!(
            kinds_table(&added_only),
            "\nKIND   GIT  REMOVED  ADDED  REMOVED %\nother    0        0      1  -\n"
        );
    }

    /// A file Yonk conflicted on whose clean git result has a broken
    /// reference is a caught break: in the text, the `--json` summary and
    /// merge entry, and not in `conflicts_added` or `by_kind.added`.
    #[test]
    fn caught_breaks_are_reported_apart_from_added() {
        let mut r = rec(
            "7777777777777777777777777777777777777777",
            &[],
            &["lib/request.js", "x.ts"],
            None,
        );
        r.caught_break_files = vec!["lib/request.js".into()];
        let records = vec![r];
        let summary = BenchSummary::from_records(&records, 0);
        assert_eq!((summary.conflicts_added, summary.caught_breaks), (1, 1));
        let text = render_text(&summary, &records);
        assert!(
            text.contains(
                "; 1 conflicts added; 1 caught breaks (git's clean result has a broken reference).\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("777777777777    0     2        0      1  -         lib/request.js (caught break), x.ts (yonk)\n"),
            "{text}"
        );
        let v = json_document(&summary, &records);
        assert_eq!(v["summary"]["conflicts_added"], 1);
        assert_eq!(v["summary"]["caught_breaks"], 1);
        assert_eq!(v["summary"]["by_kind"]["code"]["added"], 1);
        assert_eq!(v["merges"][0]["conflicts_added"], 1);
        assert_eq!(v["merges"][0]["caught_breaks"], 1);
        assert_eq!(
            v["merges"][0]["caught_break_files"],
            json!(["lib/request.js"])
        );
    }

    /// Of the conflicts added, those the driver refused as a clean merge on
    /// structure alone are counted apart (bead yonk-bokd): in the text, the
    /// table, and the `--json` summary and merge entry. They stay added.
    #[test]
    fn refused_clean_merges_are_counted_among_added() {
        let mut r = rec(
            "8888888888888888888888888888888888888888",
            &["g.py"],
            &["g.py", "lib/request.js", "m.py", "x.ts"],
            None,
        );
        r.caught_break_files = vec!["lib/request.js".into()];
        r.refused_clean_files = vec!["m.py".into()];
        let records = vec![r];
        let summary = BenchSummary::from_records(&records, 0);
        assert_eq!(
            (
                summary.conflicts_added,
                summary.caught_breaks,
                summary.clean_merges_refused
            ),
            (2, 1, 1)
        );
        let text = render_text(&summary, &records);
        assert!(
            text.contains(
                "; 2 conflicts added (1 of them clean merges refused: no check finds git's clean result broken); 1 caught breaks"
            ),
            "{text}"
        );
        assert!(
            text.contains("g.py, lib/request.js (caught break), m.py (refused clean) +1 more\n"),
            "{text}"
        );
        let v = json_document(&summary, &records);
        assert_eq!(v["summary"]["conflicts_added"], 2);
        assert_eq!(v["summary"]["clean_merges_refused"], 1);
        assert_eq!(v["merges"][0]["clean_merges_refused"], 1);
        assert_eq!(v["merges"][0]["refused_clean_files"], json!(["m.py"]));
        assert!(summary
            .one_line()
            .contains("; 1 of the conflicts added are clean merges refused"));

        // None refused: the text says nothing about it.
        let plain = vec![rec("9999", &[], &["x.ts"], None)];
        let s = BenchSummary::from_records(&plain, 0);
        assert_eq!(s.clean_merges_refused, 0);
        assert!(!render_text(&s, &plain).contains("refused"));
    }

    #[test]
    fn percentages_round_down() {
        let cases = [
            (0, 0, None, None),
            (0, 3, Some(0), Some("0")),
            (1, 3, Some(333), Some("33.3")),
            (2, 3, Some(666), Some("66.6")),
            (999, 1000, Some(999), Some("99.9")),
            (1999, 2000, Some(999), Some("99.9")),
            (5, 5, Some(1000), Some("100")),
        ];
        for (part, total, tenths, text) in cases {
            let got = percent_tenths(part, total);
            assert_eq!(got, tenths, "{part}/{total}");
            assert_eq!(got.map(fmt_tenths).as_deref(), text, "{part}/{total}");
        }
        assert_eq!(
            percent_tenths(usize::MAX, usize::MAX),
            Some(1000),
            "no overflow"
        );
    }

    #[test]
    fn progress_text_and_disabled_progress() {
        assert_eq!(progress_line(12, 300), "merge 12/300");
        // Disabled progress (not a TTY) writes nothing and never draws.
        let mut p = Progress::new(3, false);
        p.tick(1);
        assert!(!p.drawn);
        let mut p = Progress::new(0, true);
        p.tick(1);
        assert!(!p.drawn);
    }
}
