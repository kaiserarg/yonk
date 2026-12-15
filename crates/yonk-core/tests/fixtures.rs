//! Fixture corpus: `tests/fixtures/<case>/{base,ours,theirs,expected}.<ext>`.
//! A group directory with no `base.<ext>` of its own (`decorators/`) holds
//! one case per subdirectory, named `<group>/<case>`.
//!
//! Every case is merged with [`merge_files_report`]. A case with an
//! `expect_conflict` marker file must come back as a conflict with markers
//! (never a clean merge); every other case must merge cleanly and match
//! `expected.<ext>` byte for byte.
//!
//! Every case is also run through the semantic checks
//! ([`yonk_core::checks::check`]), end to end: a clean case is checked on its
//! merged text, a conflict case on `resolved.<ext>` when it has one (the
//! clean resolution a person or a naive tool would write, such as the false
//! clean merge Yonk used to produce). The set of real breaks found (every
//! finding except `both-edited`, a review hint) must equal the case's
//! `expect_findings` file, one `<kind> <symbol>` per line
//! (`broken-reference t`); without that file, no break may be found.
//!
//! The corpus must also keep at least
//! [`MIN_CASES`] cases per MVP language, and at least
//! [`MIN_RESOLVED`] per language where a plain line merge (what git does)
//! conflicts and Yonk merges cleanly.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use yonk_core::checks::{check, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{Language, MergeOptions, MergeOutcome};

const MIN_CASES: usize = 8;
const MIN_RESOLVED: usize = 3;

fn corpus_dir() -> PathBuf {
    test_support::manifest_dir().join("../../tests/fixtures")
}

/// One case directory, read from disk.
struct Case {
    name: String,
    ext: String,
    base: String,
    ours: String,
    theirs: String,
    expected: Option<String>,
    expect_conflict: bool,
    /// A clean resolution of a conflict case, to run the checks on.
    resolved: Option<String>,
    /// Breaks the checks must report, as `<kind> <symbol>` lines.
    expect_findings: Option<String>,
}

fn read(dir: &Path, file: &str) -> Option<String> {
    let p = dir.join(file);
    p.exists()
        .then(|| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
}

fn has_base(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("base.")
    })
}

fn load_cases() -> Vec<Case> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(corpus_dir())
        .expect("tests/fixtures exists")
        .map(|e| e.unwrap().path())
        // `verify_*` dirs are whole repos for the test map, not merge cases;
        // `bench_regress_*` dirs have their own test (crates/yonk/tests/bench_regressions.rs);
        // `bumps/` cases need their real file name (package.json, uv.lock, ...),
        // so the structured drivers' own tests read them.
        .filter(|p| {
            p.is_dir()
                && !p.file_name().is_some_and(|n| {
                    let n = n.to_string_lossy();
                    n.starts_with("verify_") || n.starts_with("bench_regress_") || n == "bumps"
                })
        })
        // A group dir (no `base.*` of its own, such as `decorators/`) holds
        // one case per subdirectory.
        .flat_map(|p| {
            if has_base(&p) {
                return vec![p];
            }
            std::fs::read_dir(&p)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|s| s.is_dir())
                .collect()
        })
        .collect();
    dirs.sort();
    dirs.iter()
        .map(|dir| {
            let name = dir
                .strip_prefix(corpus_dir())
                .unwrap_or(dir)
                .to_string_lossy()
                .into_owned();
            let ext = std::fs::read_dir(dir)
                .unwrap()
                .filter_map(|e| {
                    let f = e.unwrap().file_name().to_string_lossy().into_owned();
                    f.strip_prefix("base.").map(str::to_owned)
                })
                .next()
                .unwrap_or_else(|| panic!("{name}: no base.<ext> file"));
            let get = |stem: &str| read(dir, &format!("{stem}.{ext}"));
            Case {
                base: get("base").unwrap_or_else(|| panic!("{name}: no base")),
                ours: get("ours").unwrap_or_else(|| panic!("{name}: no ours")),
                theirs: get("theirs").unwrap_or_else(|| panic!("{name}: no theirs")),
                expected: get("expected"),
                resolved: get("resolved"),
                expect_findings: read(dir, "expect_findings"),
                expect_conflict: dir.join("expect_conflict").exists(),
                name,
                ext,
            }
        })
        .collect()
}

#[test]
fn fixture_corpus() {
    let cases = load_cases();
    let mut per_lang: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut failures = Vec::new();
    for c in &cases {
        let path = PathBuf::from(format!("{}.{}", c.name, c.ext));
        let lang = Language::from_path(&path)
            .map(|l| format!("{l:?}").to_ascii_lowercase())
            .unwrap_or_else(|| "other".into());
        let report =
            merge_files_report(&path, &c.base, &c.ours, &c.theirs, &MergeOptions::default())
                .unwrap_or_else(|e| panic!("{}: merge error {e}", c.name));
        let line_clean = merge_lines(&c.base, &c.ours, &c.theirs, &Labels::default()).is_clean();
        let entry = per_lang.entry(lang).or_default();
        entry.0 += 1;

        let checked = match &report.outcome {
            MergeOutcome::Clean(merged) => Some(merged.as_str()),
            MergeOutcome::Conflict { .. } => c.resolved.as_deref(),
        };
        if let Err(e) = check_findings(c, &path, checked) {
            failures.push(e);
        }

        match (&report.outcome, c.expect_conflict) {
            (MergeOutcome::Conflict { merged, conflicts }, true) => {
                if *conflicts == 0 || !merged.contains("<<<<<<<") || !merged.contains(">>>>>>>") {
                    failures.push(format!("{}: conflict without markers: {merged:?}", c.name));
                }
                if let Some(exp) = &c.expected {
                    if merged != exp {
                        failures.push(format!("{}: conflict text differs:\n{merged}", c.name));
                    }
                }
            }
            (MergeOutcome::Clean(merged), false) => {
                let exp = c
                    .expected
                    .as_ref()
                    .unwrap_or_else(|| panic!("{}: clean case needs expected.{}", c.name, c.ext));
                if merged != exp {
                    failures.push(format!(
                        "{}: merged text differs from expected ({:?})\n--- got\n{merged}\n--- expected\n{exp}",
                        c.name, report.strategy
                    ));
                }
                if !line_clean {
                    entry.1 += 1;
                }
            }
            (MergeOutcome::Clean(merged), true) => failures.push(format!(
                "{}: FALSE CLEAN MERGE ({:?}), expected a conflict:\n{merged}",
                c.name, report.strategy
            )),
            (MergeOutcome::Conflict { merged, .. }, false) => failures.push(format!(
                "{}: unexpected conflict ({:?}):\n{merged}",
                c.name, report.strategy
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));

    for lang in ["typescript", "javascript", "python", "go", "rust"] {
        let (n, resolved) = per_lang.get(lang).copied().unwrap_or_default();
        assert!(
            n >= MIN_CASES,
            "{lang}: {n} cases, want at least {MIN_CASES}"
        );
        assert!(
            resolved >= MIN_RESOLVED,
            "{lang}: {resolved} cases where git conflicts and yonk is clean, want at least {MIN_RESOLVED}"
        );
    }
}

/// Run the semantic checks on `checked` (the clean merge or the case's
/// resolution) and compare the breaks found with `expect_findings`.
fn check_findings(c: &Case, path: &Path, checked: Option<&str>) -> Result<(), String> {
    let want: Vec<String> = c
        .expect_findings
        .as_deref()
        .unwrap_or("")
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    let Some(merged) = checked else {
        // A conflict with no resolution: markers in the text, nothing to check.
        if c.expect_findings.is_none() {
            return Ok(());
        }
        return Err(format!(
            "{}: expect_findings, but the merge conflicts and there is no resolved.{}",
            c.name, c.ext
        ));
    };
    if c.resolved.is_some() && !c.expect_conflict {
        return Err(format!(
            "{}: resolved.{} is only checked for a conflict case",
            c.name, c.ext
        ));
    }
    let Some(lang) = Language::from_path(path) else {
        if want.is_empty() {
            return Ok(());
        }
        return Err(format!(
            "{}: expect_findings in an unchecked language",
            c.name
        ));
    };
    let mut got: Vec<String> = check(lang, &c.base, &c.ours, &c.theirs, merged)
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .map(|f| format!("{} {}", f.kind.label(), f.symbol))
        .collect();
    got.sort();
    got.dedup();
    let mut want = want;
    want.sort();
    want.dedup();
    if got == want {
        Ok(())
    } else {
        Err(format!(
            "{}: semantic checks found {got:?}, expected {want:?}",
            c.name
        ))
    }
}

/// CRLF cases must keep CRLF line endings in the merged output.
#[test]
fn crlf_cases_keep_crlf() {
    let crlf: Vec<_> = load_cases()
        .into_iter()
        .filter(|c| c.name.ends_with("_crlf"))
        .collect();
    assert!(crlf.len() >= 4, "want a CRLF case per language");
    for c in crlf {
        assert!(c.base.contains("\r\n"), "{}: base is not CRLF", c.name);
        let path = PathBuf::from(format!("x.{}", c.ext));
        let out = merge_files_report(&path, &c.base, &c.ours, &c.theirs, &MergeOptions::default())
            .unwrap()
            .outcome;
        let text = out.text();
        let bare_lf = text
            .match_indices('\n')
            .filter(|(i, _)| !text[..*i].ends_with('\r'))
            .count();
        assert_eq!(
            bare_lf, 0,
            "{}: merged output has bare LF line endings",
            c.name
        );
    }
}

/// Express 62e12fe / 302a615 (bead yonk-slg.40): ours deletes an anonymous
/// top-level `[...].forEach(...)` statement, theirs edits it and adds a line
/// above it. Never a clean merge that keeps the deleted statement: a
/// conflict, or git's own result where git's line merge is clean.
#[test]
fn deleted_anonymous_statement_versus_an_edit_conflicts() {
    let dir = corpus_dir().join("bench_regress_express_62e12fe_removed_middleware");
    let get = |f: &str| read(&dir, f).unwrap_or_else(|| panic!("no {f}"));
    let (base, ours, theirs) = (get("base.js"), get("ours.js"), get("theirs.js"));
    let git = merge_lines(&base, &ours, &theirs, &Labels::default());
    assert!(!git.is_clean(), "git's line merge conflicts here");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let report = merge_files_report(
            Path::new("lib/express.js"),
            &base,
            o,
            t,
            &MergeOptions::default(),
        )
        .unwrap();
        match &report.outcome {
            MergeOutcome::Conflict { merged, .. } => {
                assert!(merged.contains("<<<<<<<"), "{merged}");
            }
            MergeOutcome::Clean(text) => {
                panic!("false clean merge ({:?}):\n{text}", report.strategy)
            }
        }
    }
}
