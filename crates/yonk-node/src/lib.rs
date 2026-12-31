//! Node.js bindings for `yonk-core`, so JS harnesses and Git hosts can merge
//! in-process instead of spawning the `yonk` binary.
//!
//! This module is the plain-Rust layer: [`merge`] and [`parse_entities`]
//! take and return owned values and report every problem as a
//! [`BindingError`] value, never a panic. The `napi` feature adds the thin
//! `#[napi]` glue in `node.rs` that exposes them to JavaScript as
//! `merge({ base, ours, theirs, path })` and `parseEntities(text, path)`.
//!
//! Merges run exactly like `yonk merge --conflict-style <style>`: entity
//! merge first, the whole-file line merge as the fallback. A panic inside
//! the entity merge also falls back to the line merge (fallback is sacred),
//! so a JS caller never sees a crash and never gets a false clean merge.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use yonk_core::line::{self, ConflictStyle};
use yonk_core::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::parse::parse_entities as core_parse_entities;
use yonk_core::stats::strategy_name;
use yonk_core::{EntityKind, Language, MergeOptions, MergeOutcome};

#[cfg(feature = "napi")]
mod node;

/// The line diff `git merge` (and so `yonk merge`, the merge driver) runs:
/// histogram. Using the same keeps results identical to the CLI.
const GIT_MERGE_DIFF: line::DiffAlgorithm = line::DiffAlgorithm::Histogram;

/// The merge level `yonk merge` runs (`git merge`'s `XDL_MERGE_ZEALOUS`).
const GIT_MERGE_LEVEL: line::MergeLevel = line::MergeLevel::Zealous;

/// One merge request: the three versions of a file and its repo path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeInput {
    pub base: String,
    pub ours: String,
    pub theirs: String,
    /// Path of the file in the repo, used for language detection (git's %P).
    pub path: String,
    /// Conflict-marker length; `None` or 0 means git's default of 7.
    pub marker_size: Option<u32>,
    /// `merge` (default), `diff3` or `zdiff3`.
    pub conflict_style: Option<String>,
}

/// The merged text plus what the merge did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeResult {
    /// Merged file contents, with conflict markers if any remain.
    pub text: String,
    /// Conflict blocks left in `text` (0 when clean).
    pub conflicts: u32,
    pub report: Report,
}

/// The JS-facing [`MergeReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Stable strategy name, as in `.git/yonk/stats.jsonl`: `trivial`,
    /// `entity`, `git-identical` or `line:<reason>`.
    pub strategy: String,
    /// The fallback reason for line merges (`unsupported-language`, ...).
    pub fallback_reason: Option<String>,
    /// Entity counts for entity-level merges; `None` otherwise.
    pub entities: Option<EntityCounts>,
    /// Conflicts git's own line merge leaves, when the merge already knows.
    pub line_conflicts: Option<u32>,
}

/// See [`yonk_core::merge::EntityCounts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityCounts {
    pub total: u32,
    pub ours: u32,
    pub theirs: u32,
    pub both: u32,
    pub conflicted: u32,
}

/// One top-level entity of a parsed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityInfo {
    /// `function`, `class`, `method`, `type`, `constant`, `import` or
    /// `interstitial`.
    pub kind: String,
    /// Identity used to match the entity across versions.
    pub name: String,
    /// Byte range in the UTF-8 source.
    pub start: u32,
    pub end: u32,
    /// 1-based line range (inclusive).
    pub start_line: u32,
    pub end_line: u32,
}

/// An error the bindings return as a value (a JS `Error` with this `code`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingError {
    /// Stable machine-readable code, e.g. `YONK_UNSUPPORTED_LANGUAGE`.
    pub code: &'static str,
    pub message: String,
}

impl BindingError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for BindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for BindingError {}

/// Error codes.
pub mod codes {
    pub const INVALID_CONFLICT_STYLE: &str = "YONK_INVALID_CONFLICT_STYLE";
    pub const INVALID_MARKER_SIZE: &str = "YONK_INVALID_MARKER_SIZE";
    pub const EMPTY_PATH: &str = "YONK_EMPTY_PATH";
    pub const UNSUPPORTED_LANGUAGE: &str = "YONK_UNSUPPORTED_LANGUAGE";
    pub const PARSE_ERROR: &str = "YONK_PARSE_ERROR";
    pub const TOO_LARGE: &str = "YONK_TOO_LARGE";
    pub const INTERNAL: &str = "YONK_INTERNAL";
}

/// Merge three versions of a file, like `yonk merge`.
pub fn merge(input: &MergeInput) -> Result<MergeResult, BindingError> {
    let style = match input.conflict_style.as_deref() {
        None => ConflictStyle::Merge,
        Some(s) => parse_style(s).ok_or_else(|| {
            BindingError::new(
                codes::INVALID_CONFLICT_STYLE,
                format!("unknown conflict style {s:?} (expected merge, diff3 or zdiff3)"),
            )
        })?,
    };
    let marker_size = input.marker_size.unwrap_or(0) as usize;
    if marker_size > line::MAX_MARKER_SIZE {
        return Err(BindingError::new(
            codes::INVALID_MARKER_SIZE,
            format!(
                "marker size {marker_size} is over the maximum of {}",
                line::MAX_MARKER_SIZE
            ),
        ));
    }
    let opts = MergeOptions {
        line: line::MergeOptions {
            style,
            marker_size,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        },
        ..MergeOptions::default()
    };
    let report = merge_report(input, &opts);
    to_result(report)
}

/// The entity merge, falling back to the whole-file line merge on any
/// error or panic.
fn merge_report(input: &MergeInput, opts: &MergeOptions) -> MergeReport {
    let (b, o, t) = (&input.base[..], &input.ours[..], &input.theirs[..]);
    let path = Path::new(&input.path);
    let entity = catch_unwind(AssertUnwindSafe(|| {
        merge_files_report(path, b, o, t, opts).ok()
    }));
    if let Ok(Some(mut report)) = entity {
        if let MergeOutcome::Conflict { conflicts, .. } = &mut report.outcome {
            // Never report a conflicted text as clean.
            *conflicts = (*conflicts).max(1);
        }
        return report;
    }
    let merged = line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line);
    let conflicts = merged.conflicts;
    let outcome = if conflicts == 0 {
        MergeOutcome::Clean(merged.text)
    } else {
        MergeOutcome::Conflict {
            merged: merged.text,
            conflicts,
        }
    };
    MergeReport {
        outcome,
        strategy: MergeStrategy::Line(FallbackReason::ParseError),
        entities: None,
        import_sets: 0,
        line_conflicts: Some(conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    }
}

fn to_result(report: MergeReport) -> Result<MergeResult, BindingError> {
    let conflicts = count(report.outcome.conflicts())?;
    let fallback_reason = match report.strategy {
        MergeStrategy::Line(_) => strategy_name(report.strategy)
            .strip_prefix("line:")
            .map(str::to_owned),
        _ => None,
    };
    let entities = match report.entities {
        Some(e) => Some(EntityCounts {
            total: count(e.total)?,
            ours: count(e.ours)?,
            theirs: count(e.theirs)?,
            both: count(e.both)?,
            conflicted: count(e.conflicted)?,
        }),
        None => None,
    };
    let line_conflicts = report.line_conflicts.map(count).transpose()?;
    let strategy = strategy_name(report.strategy).to_owned();
    let text = match report.outcome {
        MergeOutcome::Clean(s) => s,
        MergeOutcome::Conflict { merged, .. } => merged,
    };
    Ok(MergeResult {
        text,
        conflicts,
        report: Report {
            strategy,
            fallback_reason,
            entities,
            line_conflicts,
        },
    })
}

/// Parse a file into its top-level entities. `path` picks the language.
pub fn parse_entities(text: &str, path: &str) -> Result<Vec<EntityInfo>, BindingError> {
    if path.is_empty() {
        return Err(BindingError::new(
            codes::EMPTY_PATH,
            "a path is needed to pick the language",
        ));
    }
    if text.len() > u32::MAX as usize {
        return Err(BindingError::new(codes::TOO_LARGE, "text is over 4 GiB"));
    }
    let lang = Language::from_path(Path::new(path)).ok_or_else(|| {
        BindingError::new(
            codes::UNSUPPORTED_LANGUAGE,
            format!("no entity parser for {path:?}"),
        )
    })?;
    let parsed = catch_unwind(|| core_parse_entities(lang, text))
        .map_err(|_| BindingError::new(codes::INTERNAL, "the parser panicked"))?
        .map_err(|e| BindingError::new(codes::PARSE_ERROR, e.to_string()))?;
    let lines = LineIndex::new(text);
    parsed
        .into_iter()
        .map(|e| {
            let (start, end) = (e.span.start, e.span.end);
            Ok(EntityInfo {
                kind: kind_name(e.kind).to_owned(),
                name: e.name,
                start: count(start)?,
                end: count(end)?,
                start_line: lines.line_of(start),
                end_line: lines.line_of(end.saturating_sub(1).max(start)),
            })
        })
        .collect()
}

fn kind_name(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Function => "function",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "constant",
        EntityKind::Import => "import",
        EntityKind::Statement => "statement",
        EntityKind::Interstitial => "interstitial",
    }
}

fn parse_style(s: &str) -> Option<ConflictStyle> {
    match s.trim().to_ascii_lowercase().as_str() {
        "merge" => Some(ConflictStyle::Merge),
        "diff3" => Some(ConflictStyle::Diff3),
        "zdiff3" => Some(ConflictStyle::Zdiff3),
        _ => None,
    }
}

fn count(n: usize) -> Result<u32, BindingError> {
    u32::try_from(n).map_err(|_| BindingError::new(codes::TOO_LARGE, "count is over 2^32"))
}

/// Byte offset to 1-based line number.
struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(text: &str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self { starts }
    }

    fn line_of(&self, offset: usize) -> u32 {
        let line = self.starts.partition_point(|&s| s <= offset);
        u32::try_from(line).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests;
