//! Yonk's merge engine for the browser playground (`site/playground/`).
//!
//! [`merge`] is the whole API: three versions of one file in, the merged text,
//! its conflict count, the path the merge took and the semantic check
//! findings out. It merges exactly like `yonk merge` with its defaults (git's
//! `merge` conflict style, 7-character markers): the entity merge, with the
//! whole-file line merge as the fallback. The playground must never show a
//! clean merge the CLI would not produce.
//!
//! On `wasm32` the same function is exported to JavaScript as `merge`, taking
//! and returning plain strings (the result is JSON), so the page needs no
//! bindings beyond what `wasm-bindgen` generates. Build it with
//! `site/playground/build.sh`.

use serde::{Deserialize, Serialize};
use std::path::Path;
use yonk_core::checks::{self, Finding};
use yonk_core::line::{self, ConflictStyle};
use yonk_core::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::{Language, MergeError, MergeOptions, MergeOutcome};

/// The line diff `git merge` (and so `yonk merge`, which replaces it) runs:
/// histogram, as in the CLI's `merge_cmd::GIT_MERGE_DIFF`.
const GIT_MERGE_DIFF: line::DiffAlgorithm = line::DiffAlgorithm::Histogram;

/// The merge level `git merge` runs (zealous), as in the CLI's
/// `merge_cmd::GIT_MERGE_LEVEL`: it decides how neighbouring conflicts group.
const GIT_MERGE_LEVEL: line::MergeLevel = line::MergeLevel::Zealous;

/// What the playground sends: one file's three versions.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MergeInput {
    /// File name; its extension picks the language (`a.ts`, `a.py`, `a.go`).
    pub path: String,
    pub base: String,
    pub ours: String,
    pub theirs: String,
    /// `merge` (default), `diff3` or `zdiff3`.
    pub style: Option<String>,
}

/// What the playground shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergeResult {
    /// The merged text, with conflict markers if any.
    pub merged: String,
    /// Conflict blocks left (0 means a clean merge).
    pub conflicts: usize,
    /// Conflict blocks git's own line-by-line merge leaves on the same input,
    /// for the "git: N conflicts, Yonk: clean" comparison.
    pub git_conflicts: usize,
    /// How the merge went: `trivial`, `entity`, `git-identical`, or
    /// `line (<reason>)` for the whole-file line fallback.
    pub strategy: String,
    /// The language the path's extension selects, if any.
    pub language: Option<String>,
    /// Semantic check findings on the merged result.
    pub findings: Vec<Finding>,
    /// Real breaks (not both-edited hints) in git's clean line merge of the
    /// same input, when Yonk refused that clean result and kept a conflict
    /// instead: what git would have merged silently. Empty otherwise.
    pub git_breaks: Vec<Finding>,
}

/// Merge one file the way `yonk merge` does, then run the semantic checks.
pub fn merge(input: &MergeInput) -> MergeResult {
    let style = match input.style.as_deref().map(str::trim) {
        Some("diff3") => ConflictStyle::Diff3,
        Some("zdiff3") => ConflictStyle::Zdiff3,
        _ => ConflictStyle::Merge,
    };
    let opts = MergeOptions {
        line: line::MergeOptions {
            style,
            marker_size: 0,
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
        },
        ..MergeOptions::default()
    };
    let path = Path::new(&input.path);
    let report = merge_one(path, &input.base, &input.ours, &input.theirs, &opts);
    let lang = Language::from_path(path);
    let merged = report.outcome.text().to_owned();
    let findings = match lang {
        Some(lang) => checks::check(lang, &input.base, &input.ours, &input.theirs, &merged),
        None => Vec::new(),
    };
    let git_merge = || {
        let opts = line::MergeOptions {
            diff_algorithm: GIT_MERGE_DIFF,
            level: GIT_MERGE_LEVEL,
            ..Default::default()
        };
        line::merge_lines_with_options(
            &input.base,
            &input.ours,
            &input.theirs,
            &Default::default(),
            &opts,
        )
    };
    let git_conflicts = report
        .line_conflicts
        .unwrap_or_else(|| git_merge().conflicts);
    // Only when the merge counted a break and still conflicts: a plain merge
    // runs no extra line merge or check.
    let mut git_breaks: Vec<checks::Finding> = report.config_break_finding().into_iter().collect();
    git_breaks.extend(match lang {
        Some(lang) if report.breaks > 0 && report.outcome.conflicts() > 0 => {
            let git = git_merge();
            match git.conflicts {
                0 => checks::check(lang, &input.base, &input.ours, &input.theirs, &git.text)
                    .into_iter()
                    .filter(|f| f.kind != checks::FindingKind::BothEdited)
                    .collect(),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    });
    MergeResult {
        conflicts: report.outcome.conflicts(),
        git_conflicts,
        strategy: strategy_label(report.strategy),
        language: lang.map(|l| l.name().to_owned()),
        findings,
        git_breaks,
        merged,
    }
}

/// [`merge`] over JSON, for JavaScript: a [`MergeInput`] object in, a
/// [`MergeResult`] object out. Bad JSON yields `{"error": "..."}`, never a
/// panic.
pub fn merge_json(input: &str) -> String {
    let result = serde_json::from_str::<MergeInput>(input)
        .map_err(|e| e.to_string())
        .and_then(|i| serde_json::to_string(&merge(&i)).map_err(|e| e.to_string()));
    match result {
        Ok(json) => json,
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

/// Entity merge with the whole-file line merge as the fallback: the same
/// steps as the CLI's `merge_cmd::merge_one`.
fn merge_one(path: &Path, b: &str, o: &str, t: &str, opts: &MergeOptions) -> MergeReport {
    match merge_files_report(path, b, o, t, opts) {
        Ok(mut report) => {
            if let MergeOutcome::Conflict { conflicts, .. } = &mut report.outcome {
                // Never report a conflicted text as clean.
                *conflicts = (*conflicts).max(1);
            }
            report
        }
        // Fallback is sacred: any entity-level failure goes to the line merge.
        Err(MergeError::NotImplemented) => {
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
    }
}

fn strategy_label(s: MergeStrategy) -> String {
    match s {
        MergeStrategy::Trivial => "trivial".into(),
        MergeStrategy::Entity => "entity".into(),
        MergeStrategy::GitIdentical => "git-identical".into(),
        MergeStrategy::Line(reason) => {
            let reason = match reason {
                FallbackReason::UnsupportedLanguage => "unsupported language",
                FallbackReason::TooLarge => "file too large",
                FallbackReason::ParseError => "parse error",
                FallbackReason::ParseCancelled => "parse cancelled (over budget)",
                FallbackReason::InvalidResult(_) => "merged result did not parse",
                FallbackReason::Ambiguous => "ambiguous entities",
                FallbackReason::EntityConflict => "git's line merge was clean",
                FallbackReason::CrossFileConflict => {
                    "new code uses an entity in conflict in another file"
                }
                FallbackReason::LinesNotKept => "a line was lost, back or doubled",
            };
            format!("line ({reason})")
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod bindings {
    use wasm_bindgen::prelude::wasm_bindgen;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = console, js_name = error)]
        fn console_error(msg: &str);
    }

    /// Runs when the module loads: a panic (a bug; inputs never panic by
    /// design) is reported on the console with its message, instead of only
    /// a bare `RuntimeError: unreachable`.
    #[wasm_bindgen(start)]
    pub fn start() {
        std::panic::set_hook(Box::new(|info| {
            console_error(&format!("yonk-wasm: {info}"))
        }));
    }

    /// JavaScript entry point: `merge(jsonInput) -> jsonResult`.
    #[wasm_bindgen(js_name = merge)]
    pub fn merge(input: &str) -> String {
        super::merge_json(input)
    }

    /// The yonk-wasm version, for the page footer.
    #[wasm_bindgen(js_name = version)]
    pub fn version() -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

#[cfg(test)]
mod tests;
