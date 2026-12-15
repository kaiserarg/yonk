//! Scenario matrix: the merge scenarios rival tools advertise, each in
//! TypeScript, Python and Go, under
//! `tests/fixtures/matrix_<lang>_<scenario>/{base,ours,theirs}.<ext>` plus
//! either `expected.<ext>` (Yonk must merge cleanly to exactly that) or an
//! `expect_conflict` marker (Yonk must conflict; the marker holds a note on
//! why). The marker name is the one `fixtures.rs` already uses, since that
//! test runs over every fixture directory, these included. A conflict
//! fixture whose right answer is a clean merge Yonk can't produce yet keeps
//! that answer in `wanted.<ext>` (ignored by both tests): once Yonk merges it,
//! `scenario_matrix_no_false_clean` fails and the fixture is promoted by
//! renaming `wanted` to `expected` and deleting the marker.
//!
//! `tests/fixtures/matrix_RESULTS.md` is the table `docs/COMPARISON.md`
//! quotes. It is checked here; regenerate it with
//! `YONK_BLESS_MATRIX=1 cargo test -p yonk-core --test scenario_matrix`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

/// The scenarios, in table order, with the label shown in the results table.
const SCENARIOS: &[(&str, &str)] = &[
    ("rename_vs_edit", "Rename vs body edit"),
    ("move_vs_edit", "Move vs body edit"),
    ("both_add_methods", "Both sides add methods to one class"),
    (
        "decorator_vs_edit",
        "Decorator / annotation added vs body edit",
    ),
    ("signature_vs_edit", "Signature change vs body edit"),
    ("delete_vs_unchanged", "Delete vs unchanged"),
    ("reorder_vs_edit", "Reorder vs edit"),
    (
        "both_add_identical",
        "Both add the same function identically",
    ),
    (
        "both_add_end",
        "Both add different functions at end of file",
    ),
];

/// Languages: (directory tag, file extension, column label).
const LANGS: &[(&str, &str, &str)] = &[
    ("ts", "ts", "TypeScript"),
    ("py", "py", "Python"),
    ("go", "go", "Go"),
];

const MIN_FIXTURES: usize = 27;

fn fixtures_dir() -> PathBuf {
    test_support::manifest_dir().join("../../tests/fixtures")
}

struct Fixture {
    lang: &'static str,
    scenario: &'static str,
    ext: &'static str,
    base: String,
    ours: String,
    theirs: String,
    expected: Option<String>,
    /// `Some(note)` when the fixture must conflict.
    conflict_note: Option<String>,
}

impl Fixture {
    fn name(&self) -> String {
        format!("matrix_{}_{}", self.lang, self.scenario)
    }
}

fn read(dir: &Path, file: &str) -> Option<String> {
    let p = dir.join(file);
    p.exists()
        .then(|| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
}

/// Loads every `matrix_*` directory. Panics on a directory that doesn't
/// name a known language and scenario, so a typo can't hide a fixture.
fn load() -> Vec<Fixture> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .expect("tests/fixtures exists")
        .map(|e| e.expect("readable dir entry").path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("matrix_"))
        })
        .collect();
    dirs.sort();
    dirs.iter()
        .map(|dir| {
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            let rest = &name["matrix_".len()..];
            let &(lang, ext, _) = LANGS
                .iter()
                .find(|(tag, _, _)| rest.starts_with(&format!("{tag}_")))
                .unwrap_or_else(|| panic!("{name}: unknown language tag"));
            let scenario_name = &rest[lang.len() + 1..];
            let &(scenario, _) = SCENARIOS
                .iter()
                .find(|(s, _)| *s == scenario_name)
                .unwrap_or_else(|| panic!("{name}: unknown scenario {scenario_name:?}"));
            let get = |stem: &str| read(dir, &format!("{stem}.{ext}"));
            let conflict_note = read(dir, "expect_conflict");
            let expected = get("expected");
            match (&conflict_note, &expected) {
                (Some(note), _) => assert!(
                    !note.trim().is_empty(),
                    "{name}: expect_conflict must say why Yonk conflicts"
                ),
                (None, None) => panic!("{name}: needs expected.{ext} or expect_conflict"),
                (None, Some(_)) => {}
            }
            Fixture {
                lang,
                scenario,
                ext,
                base: get("base").unwrap_or_else(|| panic!("{name}: no base.{ext}")),
                ours: get("ours").unwrap_or_else(|| panic!("{name}: no ours.{ext}")),
                theirs: get("theirs").unwrap_or_else(|| panic!("{name}: no theirs.{ext}")),
                expected,
                conflict_note,
            }
        })
        .collect()
}

fn merge(f: &Fixture) -> MergeOutcome {
    let path = PathBuf::from(format!("src/{}.{}", f.name(), f.ext));
    merge_files_report(&path, &f.base, &f.ours, &f.theirs, &MergeOptions::default())
        .unwrap_or_else(|e| panic!("{}: merge error {e}", f.name()))
        .outcome
}

/// One table cell: Yonk's result, and git's (a plain line merge) for contrast.
fn cell(f: &Fixture) -> String {
    let yonk = match (merge(f), &f.expected) {
        (MergeOutcome::Clean(m), Some(exp)) if &m == exp => "clean",
        (MergeOutcome::Clean(_), _) => "WRONG",
        (MergeOutcome::Conflict { .. }, _) => "conflict",
    };
    let git = if merge_lines(&f.base, &f.ours, &f.theirs, &Labels::default()).is_clean() {
        "clean"
    } else {
        "conflict"
    };
    format!("{yonk} (git: {git})")
}

fn results_table(fixtures: &[Fixture]) -> String {
    let mut out = String::from(
        "# Scenario matrix results\n\n\
         Generated by `crates/yonk-core/tests/scenario_matrix.rs` from the\n\
         `tests/fixtures/matrix_*` fixtures; do not edit by hand. Regenerate with\n\
         `YONK_BLESS_MATRIX=1 cargo test -p yonk-core --test scenario_matrix`.\n\n\
         Each cell is Yonk's result, then git's plain line merge on the same\n\
         inputs. \"clean\" means a clean merge equal to the fixture's expected\n\
         output; \"conflict\" means conflict markers were written (the safe\n\
         answer when a scenario is not merged yet: see the fixture's\n\
         `expect_conflict` note).\n\n",
    );
    out.push_str("| Scenario |");
    for (_, _, label) in LANGS {
        out.push_str(&format!(" {label} |"));
    }
    out.push_str("\n|---|");
    for _ in LANGS {
        out.push_str("---|");
    }
    out.push('\n');
    let (mut clean, mut total) = (0, 0);
    for (scenario, label) in SCENARIOS {
        out.push_str(&format!("| {label} |"));
        for (lang, _, _) in LANGS {
            let c = fixtures
                .iter()
                .find(|f| f.lang == *lang && f.scenario == *scenario)
                .map(cell)
                .unwrap_or_else(|| "missing".into());
            total += 1;
            if c.starts_with("clean") {
                clean += 1;
            }
            out.push_str(&format!(" {c} |"));
        }
        out.push('\n');
    }
    out.push_str(&format!("\nYonk merges {clean} of {total} cleanly.\n"));
    let notes: Vec<_> = fixtures
        .iter()
        .filter_map(|f| f.conflict_note.as_ref().map(|n| (f.name(), n.trim())))
        .collect();
    if !notes.is_empty() {
        out.push_str("\n## Expected conflicts\n\n");
        for (name, note) in notes {
            out.push_str(&format!("- `{name}`: {note}\n"));
        }
    }
    out
}

#[test]
fn scenario_matrix() {
    let fixtures = load();
    assert!(
        fixtures.len() >= MIN_FIXTURES,
        "{} matrix fixtures, want at least {MIN_FIXTURES}",
        fixtures.len()
    );
    for (scenario, _) in SCENARIOS {
        for (lang, _, _) in LANGS {
            assert!(
                fixtures
                    .iter()
                    .any(|f| f.lang == *lang && f.scenario == *scenario),
                "missing fixture matrix_{lang}_{scenario}"
            );
        }
    }

    let mut failures = Vec::new();
    for f in &fixtures {
        match (merge(f), &f.conflict_note) {
            (MergeOutcome::Clean(merged), None) => {
                let exp = f.expected.as_ref().expect("checked in load");
                if &merged != exp {
                    failures.push(format!(
                        "{}: merged text differs\n--- got\n{merged}\n--- expected\n{exp}",
                        f.name()
                    ));
                }
            }
            (MergeOutcome::Conflict { merged, conflicts }, Some(_)) => {
                if conflicts == 0 || !merged.contains("<<<<<<<") || !merged.contains(">>>>>>>") {
                    failures.push(format!("{}: conflict without markers", f.name()));
                }
            }
            (MergeOutcome::Clean(merged), Some(_)) => failures.push(format!(
                "{}: FALSE CLEAN MERGE, expected a conflict:\n{merged}",
                f.name()
            )),
            (MergeOutcome::Conflict { merged, .. }, None) => {
                failures.push(format!("{}: unexpected conflict:\n{merged}", f.name()))
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));

    let table = results_table(&fixtures);
    let results = fixtures_dir().join("matrix_RESULTS.md");
    if std::env::var_os("YONK_BLESS_MATRIX").is_some() {
        std::fs::write(&results, &table).expect("write matrix_RESULTS.md");
    }
    let on_disk = std::fs::read_to_string(&results).unwrap_or_default();
    assert_eq!(
        on_disk, table,
        "tests/fixtures/matrix_RESULTS.md is stale; regenerate it with YONK_BLESS_MATRIX=1"
    );
}

/// No fixture that must conflict may ever come back clean: that would be a
/// false clean merge, the worst bug Yonk can have.
#[test]
fn scenario_matrix_no_false_clean() {
    let fixtures = load();
    let mut checked = 0;
    for f in fixtures.iter().filter(|f| f.conflict_note.is_some()) {
        checked += 1;
        if let MergeOutcome::Clean(merged) = merge(f) {
            panic!(
                "{}: FALSE CLEAN MERGE, expected a conflict:\n{merged}",
                f.name()
            );
        }
    }
    // A fixture with an expected output must not merge clean to anything
    // else either: a clean merge is exactly right or a failure.
    for f in fixtures.iter().filter(|f| f.conflict_note.is_none()) {
        if let MergeOutcome::Clean(merged) = merge(f) {
            assert_eq!(
                Some(&merged),
                f.expected.as_ref(),
                "{}: clean merge differs from expected",
                f.name()
            );
        }
    }
    eprintln!("{checked} expect_conflict fixtures checked");
}

/// Go struct fields and interface methods merge as members (bead
/// yonk-slg.25): both sides adding fields at the end (ours then theirs), a
/// field renamed while the other side adds one, tag edits on different
/// fields, and both sides adding interface methods all merge cleanly where
/// git conflicts; both sides changing one field's tag still conflicts.
#[test]
fn go_struct_fields_merge_clean() {
    let dir = fixtures_dir();
    let get = |case: &str, file: &str| {
        read(&dir.join(case), file).unwrap_or_else(|| panic!("{case}/{file} missing"))
    };
    for case in [
        "go_struct_both_add_fields",
        "go_struct_rename_field_vs_add_field",
        "go_struct_tags",
        "go_interface_both_add_methods",
        "go_grouped_struct_both_add_fields",
    ] {
        let (base, ours, theirs) = (
            get(case, "base.go"),
            get(case, "ours.go"),
            get(case, "theirs.go"),
        );
        assert!(
            !merge_lines(&base, &ours, &theirs, &Labels::default()).is_clean(),
            "{case}: git merges this cleanly already"
        );
        let r = merge_files_report(
            Path::new("src/config.go"),
            &base,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(get(case, "expected.go")),
            "{case}"
        );
    }
    let case = "go_struct_same_field_conflict";
    let r = merge_files_report(
        Path::new("src/config.go"),
        &get(case, "base.go"),
        &get(case, "ours.go"),
        &get(case, "theirs.go"),
        &MergeOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{case}: {e}"));
    assert!(
        matches!(r.outcome, MergeOutcome::Conflict { conflicts, .. } if conflicts > 0),
        "{case}: FALSE CLEAN MERGE: {r:?}"
    );
}

/// TypeScript interface members, object type literal members and enum
/// members merge as members (bead yonk-slg.26): both sides adding fields to
/// one interface or `type X = { ... }`, or members with explicit values to
/// one enum, merge cleanly where git conflicts; both sides adding members
/// to an enum with implicit values still conflicts (the values would
/// shift).
#[test]
fn ts_interface_members_merge_clean() {
    let dir = fixtures_dir();
    let get = |case: &str, file: &str| {
        read(&dir.join(case), file).unwrap_or_else(|| panic!("{case}/{file} missing"))
    };
    let run = |case: &str| {
        let (base, ours, theirs) = (
            get(case, "base.ts"),
            get(case, "ours.ts"),
            get(case, "theirs.ts"),
        );
        assert!(
            !merge_lines(&base, &ours, &theirs, &Labels::default()).is_clean(),
            "{case}: git merges this cleanly already"
        );
        merge_files_report(
            Path::new("src/types.ts"),
            &base,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{case}: {e}"))
    };
    for case in [
        "ts_interface_both_add_fields",
        "ts_type_literal_both_add_fields",
        "ts_enum_both_add_explicit",
    ] {
        let r = run(case);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(get(case, "expected.ts")),
            "{case}"
        );
    }
    let case = "ts_enum_both_add_implicit_conflict";
    let r = run(case);
    assert!(
        matches!(r.outcome, MergeOutcome::Conflict { conflicts, .. } if conflicts > 0),
        "{case}: FALSE CLEAN MERGE: {r:?}"
    );
}
