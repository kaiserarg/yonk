//! Python bindings for `yonk-core`, so Python agent harnesses (OpenHands,
//! SWE-agent, ...) can merge in-process instead of spawning the `yonk` CLI.
//!
//! Built with maturin as the PyPI package `yonk-core`, imported as `yonk`:
//!
//! ```python
//! import yonk
//! r = yonk.merge(base, ours, theirs, "src/app.py")
//! r.text, r.conflicts, r.clean, r.strategy
//! [(e.kind, e.name) for e in yonk.parse_entities(source, "src/app.py")]
//! ```
//!
//! The logic lives in plain Rust ([`merge`], [`parse_entities`]) so it is
//! tested by `cargo test` without Python; the `python` feature (on only in
//! maturin builds) adds the thin pyo3 layer in [`py`].

use std::fmt;
use std::path::Path;

use yonk_core::line;
use yonk_core::merge::{merge_files_report, FallbackReason, MergeStrategy};
use yonk_core::stats::strategy_name;
use yonk_core::{EntityKind, Language, MergeOptions, MergeOutcome};

#[cfg(feature = "python")]
mod py;

/// Input the bindings reject; Python sees it as `ValueError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    /// The path is empty, so there is nothing to detect the language from.
    EmptyPath,
    /// `parse_entities` was given a path with no entity parser.
    UnsupportedLanguage(String),
    /// `parse_entities` was given source with a syntax error.
    Parse(String),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPath => f.write_str("path must not be empty"),
            Self::UnsupportedLanguage(p) => {
                write!(f, "no entity parser for {p:?} (supported: ")?;
                let names: Vec<_> = Language::all().map(Language::name).collect();
                write!(f, "{})", names.join(", "))
            }
            Self::Parse(e) => write!(f, "cannot split source into entities: {e}"),
        }
    }
}

impl std::error::Error for InputError {}

/// The result of [`merge`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// The merged text, with conflict markers if `conflicts > 0`.
    pub text: String,
    /// Conflict blocks left in `text`; 0 means a clean merge.
    pub conflicts: usize,
    /// How the merge was done: `trivial`, `entity`, `git-identical` or
    /// `line:<reason>`.
    pub strategy: &'static str,
}

/// Three-way merge of one file, exactly as the `yonk merge` driver does with
/// default settings (merge conflict style, 7-character markers): entity by
/// entity where the language is supported, the whole-file line merge
/// otherwise. Never fails on content; only an empty `path` is rejected.
pub fn merge(base: &str, ours: &str, theirs: &str, path: &str) -> Result<Merged, InputError> {
    if path.is_empty() {
        return Err(InputError::EmptyPath);
    }
    let opts = MergeOptions::default();
    let (outcome, strategy) = match merge_files_report(Path::new(path), base, ours, theirs, &opts) {
        Ok(report) => (report.outcome, report.strategy),
        // Fallback is sacred: any entity-level failure goes to the line merge.
        Err(_) => {
            let m =
                line::merge_lines_with_options(base, ours, theirs, &Default::default(), &opts.line);
            let outcome = if m.conflicts == 0 {
                MergeOutcome::Clean(m.text)
            } else {
                MergeOutcome::Conflict {
                    merged: m.text,
                    conflicts: m.conflicts,
                }
            };
            (outcome, MergeStrategy::Line(FallbackReason::ParseError))
        }
    };
    let (text, conflicts) = match outcome {
        MergeOutcome::Clean(text) => (text, 0),
        // Never report a conflicted text as clean.
        MergeOutcome::Conflict { merged, conflicts } => (merged, conflicts.max(1)),
    };
    Ok(Merged {
        text,
        conflicts,
        strategy: strategy_name(strategy),
    })
}

/// A named top-level entity of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    /// `function`, `class`, `method`, `type`, `constant`, `import` or
    /// `statement` (a keyed top-level call such as `describe('router')`).
    pub kind: &'static str,
    /// The identity Yonk matches the entity by across versions.
    pub name: String,
    /// Byte offsets of the entity in the UTF-8 source.
    pub start: usize,
    pub end: usize,
    /// The entity's source text.
    pub text: String,
}

/// The named top-level entities of `text`, in source order, with the
/// language detected from `path`. The text between entities (comments,
/// blank lines, statements) is left out. Errors on an unsupported language
/// or a syntax error, where entity boundaries can't be trusted.
pub fn parse_entities(text: &str, path: &str) -> Result<Vec<Entity>, InputError> {
    if path.is_empty() {
        return Err(InputError::EmptyPath);
    }
    let lang = Language::from_path(Path::new(path))
        .ok_or_else(|| InputError::UnsupportedLanguage(path.to_owned()))?;
    let entities = yonk_core::parse::parse_entities(lang, text)
        .map_err(|e| InputError::Parse(e.to_string()))?;
    Ok(entities
        .into_iter()
        .filter_map(|e| {
            let kind = kind_name(e.kind)?;
            let text = text.get(e.span.clone())?.to_owned();
            Some(Entity {
                kind,
                name: e.name,
                start: e.span.start,
                end: e.span.end,
                text,
            })
        })
        .collect())
}

fn kind_name(k: EntityKind) -> Option<&'static str> {
    Some(match k {
        EntityKind::Function => "function",
        EntityKind::Class => "class",
        EntityKind::Method => "method",
        EntityKind::Type => "type",
        EntityKind::Constant => "constant",
        EntityKind::Import => "import",
        EntityKind::Statement => "statement",
        EntityKind::Interstitial => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    const OURS: &str = "def a():\n    return 10\n\n\ndef b():\n    return 2\n";
    const THEIRS: &str = "def a():\n    return 1\n\n\ndef b():\n    return 20\n";

    #[test]
    fn merges_different_functions_cleanly() {
        let m = merge(BASE, OURS, THEIRS, "app.py").unwrap();
        assert_eq!(m.conflicts, 0);
        assert_eq!(
            m.text,
            "def a():\n    return 10\n\n\ndef b():\n    return 20\n"
        );
    }

    #[test]
    fn conflict_is_reported() {
        let theirs = "def a():\n    return 99\n\n\ndef b():\n    return 2\n";
        let m = merge(BASE, OURS, theirs, "app.py").unwrap();
        assert!(m.conflicts >= 1);
        assert!(m.text.contains("<<<<<<<"));
    }

    #[test]
    fn unsupported_language_falls_back_to_line_merge() {
        let m = merge("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n", "notes.txt").unwrap();
        assert_eq!((m.text.as_str(), m.conflicts), ("A\nb\nC\n", 0));
        assert_eq!(m.strategy, "line:unsupported-language");
    }

    #[test]
    fn bad_input_is_an_error() {
        let table: &[(&str, &str)] = &[
            ("def f():\n    pass\n", ""),
            ("def f():\n    pass\n", "notes.txt"),
            ("def f(:\n", "app.py"),
        ];
        for (text, path) in table {
            assert!(parse_entities(text, path).is_err(), "{path:?}");
        }
        assert_eq!(merge("", "", "", ""), Err(InputError::EmptyPath));
    }

    #[test]
    fn keyed_statement_is_a_statement_entity() {
        let kinds = |src: &str| -> Vec<_> {
            parse_entities(src, "router.test.ts")
                .unwrap()
                .into_iter()
                .map(|e| e.kind)
                .collect()
        };
        assert_eq!(kinds("describe('router', () => {});\n"), ["statement"]);
        // A suite with cases splits into them (bead yonk-slg.63).
        let src = "describe('router', () => {\n  it('works', () => {});\n});\n";
        assert_eq!(kinds(src), ["class", "method"]);
    }

    #[test]
    fn parses_named_entities() {
        let src = "import os\n\nX = 1\n\n\nclass C:\n    def m(self):\n        pass\n\n\ndef f():\n    pass\n";
        let got: Vec<_> = parse_entities(src, "m.py")
            .unwrap()
            .into_iter()
            .map(|e| (e.kind, e.name, src[e.start..e.end] == e.text))
            .collect();
        assert!(got.iter().all(|g| g.2));
        let names: Vec<_> = got.iter().map(|g| (g.0, g.1.as_str())).collect();
        assert!(names.contains(&("class", "C")), "{names:?}");
        assert!(names.contains(&("function", "f")), "{names:?}");
    }
}
