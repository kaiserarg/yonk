//! `same_entity_both_sides` leftovers, classified (docs/bench/SAME_ENTITY.md),
//! as fixtures that record Yonk's outcome today.
//!
//! Every `tests/fixtures/same-entity/<case>/` holds `base`, `ours` and
//! `theirs` (one extension) reduced from a real benchmark merge, and a
//! `README` whose first line names the source merge commit and whose
//! `class:`, `today:` and `target:` lines say which class of the table the
//! case stands for, what Yonk does now (`clean` or `conflict`), and what it
//! should do once the class's follow-up bead lands. A case whose target is
//! `clean` has `target.<ext>`, the merge a person would write.
//!
//! The tests assert today's outcome, so a follow-up that fixes a class flips
//! its fixture on purpose: it sets `today: clean`, deletes the
//! `expect_conflict` marker (the core corpus in
//! `crates/yonk-core/tests/fixtures.rs` reads these cases too and treats a
//! clean merge of a marked case as a false clean merge) and renames
//! `target.<ext>` to `expected.<ext>`. A case whose target is `conflict` is a
//! guard: a real conflict that no statement-level merge may ever take
//! cleanly.

#[path = "../src/test_support.rs"]
mod test_support;

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::YonkSnapshot;

use std::path::PathBuf;
use std::process::Command;

/// Classes of docs/bench/SAME_ENTITY.md, in its order.
const CLASSES: [&str; 6] = [
    "true_conflict",
    "disjoint_statements",
    "compatible_same_statement",
    "formatting_whitespace",
    "delete_vs_edit",
    "other",
];

/// The classes the analysis found safely mergeable: each needs a fixture
/// whose target is a clean merge.
const MERGEABLE: [&str; 3] = [
    "disjoint_statements",
    "compatible_same_statement",
    "formatting_whitespace",
];

/// Rows the classification table must have.
const SAMPLE_ROWS: usize = 40;

fn root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn fixtures_dir() -> PathBuf {
    root().join("tests/fixtures/same-entity")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Clean,
    Conflict,
}

fn outcome(s: Option<&str>, name: &str, key: &str) -> Outcome {
    match s {
        Some("clean") => Outcome::Clean,
        Some("conflict") => Outcome::Conflict,
        other => panic!("{name}: README needs `{key}: clean|conflict`, got {other:?}"),
    }
}

struct Fixture {
    name: String,
    dir: PathBuf,
    ext: String,
    class: String,
    today: Outcome,
    target: Outcome,
}

impl Fixture {
    fn file(&self, stem: &str) -> PathBuf {
        self.dir.join(format!("{stem}.{}", self.ext))
    }
}

fn field<'a>(readme: &'a str, key: &str) -> Option<&'a str> {
    readme
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .map(str::trim)
}

fn load() -> Vec<Fixture> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(fixtures_dir()).expect("tests/fixtures/same-entity exists") {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let ext = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let f = e.unwrap().file_name().to_string_lossy().into_owned();
                f.strip_prefix("base.").map(str::to_owned)
            })
            .next()
            .unwrap_or_else(|| panic!("{name}: no base.<ext> file"));
        let readme = std::fs::read_to_string(dir.join("README"))
            .unwrap_or_else(|e| panic!("{name}: README: {e}"));
        let first = readme.lines().next().unwrap_or("");
        assert!(
            first.contains(" merge ") && first.contains("/commit/"),
            "{name}: README's first line must name the source merge commit, got {first:?}"
        );
        let class = field(&readme, "class")
            .unwrap_or_else(|| panic!("{name}: README needs `class:`"))
            .to_owned();
        assert!(
            CLASSES.contains(&class.as_str()),
            "{name}: unknown class {class:?}, want one of {CLASSES:?}"
        );
        out.push(Fixture {
            today: outcome(field(&readme, "today"), &name, "today"),
            target: outcome(field(&readme, "target"), &name, "target"),
            name,
            dir,
            ext,
            class,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Number of conflicts `git merge-file` (git's line merge) leaves.
fn git_conflicts(f: &Fixture) -> i32 {
    let out = Command::new("git")
        .arg("merge-file")
        .arg("-p")
        .arg(f.file("ours"))
        .arg(f.file("base"))
        .arg(f.file("theirs"))
        .output()
        .expect("git is installed");
    match out.status.code() {
        Some(n) if (0..=127).contains(&n) => n,
        _ => panic!(
            "{}: git merge-file failed: {}",
            f.name,
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// Run `yonk merge` on the fixture; returns (clean, merged text). The parse
/// wall-clock cap is off so the outcome never depends on machine load.
fn yonk_merge(f: &Fixture) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!(
        "yonk-same-entity-{}-{}",
        f.name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let output = dir.join(format!("merged.{}", f.ext));
    // A private snapshot: cargo relinking its binary mid-run can't reach it.
    let yonk = YonkSnapshot::new(&dir.join("bin"));
    let out = yonk
        .command()
        .env("YONK_STATS", "0")
        .env("YONK_PARSE_CLOCK", "0")
        .arg("merge")
        .arg("--conflict-style")
        .arg("merge")
        .arg("--output")
        .arg(&output)
        .arg(f.file("base"))
        .arg(f.file("ours"))
        .arg(f.file("theirs"))
        .arg(format!("file.{}", f.ext))
        .output()
        .expect("run yonk merge");
    let merged = std::fs::read_to_string(&output)
        .unwrap_or_else(|e| panic!("{}: no merge output: {e}", f.name));
    let _ = std::fs::remove_dir_all(&dir);
    match out.status.code() {
        Some(0) => (true, merged),
        Some(1) => (false, merged),
        _ => panic!(
            "{}: yonk merge crashed: {}",
            f.name,
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

fn has_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
}

/// The person's merge for a clean target: `target.<ext>` until the
/// follow-up renames it to `expected.<ext>`.
fn target_text(f: &Fixture) -> Option<String> {
    ["target", "expected"]
        .iter()
        .find_map(|stem| std::fs::read_to_string(f.file(stem)).ok())
}

#[test]
fn same_entity_fixtures_are_well_formed() {
    let fixtures = load();
    assert!(
        !fixtures.is_empty(),
        "no fixtures under tests/fixtures/same-entity"
    );
    for f in &fixtures {
        for stem in ["ours", "theirs"] {
            assert!(f.file(stem).is_file(), "{}: no {stem}.{}", f.name, f.ext);
        }
        // Every case is a conflict for git's line merge: that is what makes it
        // a leftover worth fixing (or guarding).
        assert!(
            git_conflicts(f) > 0,
            "{}: git merge-file is clean, not a same-entity leftover",
            f.name
        );
        // The core corpus reads these dirs too: its `expect_conflict` marker
        // must agree with `today:`.
        assert_eq!(
            f.dir.join("expect_conflict").is_file(),
            f.today == Outcome::Conflict,
            "{}: `expect_conflict` marker must exist exactly when `today: conflict`",
            f.name
        );
        match f.target {
            Outcome::Clean => {
                let text = target_text(f)
                    .unwrap_or_else(|| panic!("{}: target: clean needs target.{}", f.name, f.ext));
                assert!(!has_markers(&text), "{}: target has markers", f.name);
                assert!(
                    MERGEABLE.contains(&f.class.as_str()),
                    "{}: class {} is not one the analysis found mergeable",
                    f.name,
                    f.class
                );
            }
            Outcome::Conflict => {
                assert!(
                    target_text(f).is_none(),
                    "{}: a guard (target: conflict) has no clean target",
                    f.name
                );
                assert_eq!(
                    f.today,
                    Outcome::Conflict,
                    "{}: a guard must conflict today",
                    f.name
                );
            }
        }
    }
}

/// Each fixture's outcome today: a follow-up that changes it must update the
/// fixture, and a guard can never merge cleanly.
#[test]
fn same_entity_fixtures_match_todays_outcome() {
    let mut failures = Vec::new();
    for f in &load() {
        let (clean, merged) = yonk_merge(f);
        match (f.today, clean) {
            (Outcome::Conflict, false) => {
                if !has_markers(&merged) {
                    failures.push(format!("{}: conflict without markers", f.name));
                }
            }
            (Outcome::Conflict, true) if f.target == Outcome::Conflict => failures.push(format!(
                "{}: FALSE CLEAN MERGE of a guard ({}), it must conflict:\n{merged}",
                f.name, f.class
            )),
            (Outcome::Conflict, true) => failures.push(format!(
                "{}: now merges cleanly: if it matches target.{}, set `today: clean`, delete \
                 `expect_conflict` and rename target.{} to expected.{}",
                f.name, f.ext, f.ext, f.ext
            )),
            (Outcome::Clean, false) => {
                failures.push(format!("{}: `today: clean`, but Yonk conflicts", f.name))
            }
            (Outcome::Clean, true) => {
                let want = target_text(f).unwrap_or_default();
                if merged != want {
                    failures.push(format!(
                        "{}: clean, but not the target merge:\n--- got\n{merged}\n--- want\n{want}",
                        f.name
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn every_mergeable_class_has_a_fixture_and_guards_exist() {
    let fixtures = load();
    for class in MERGEABLE {
        assert!(
            fixtures
                .iter()
                .any(|f| f.class == class && f.target == Outcome::Clean),
            "no fixture with `class: {class}` and `target: clean`"
        );
    }
    for class in ["true_conflict", "delete_vs_edit"] {
        assert!(
            fixtures
                .iter()
                .any(|f| f.class == class && f.target == Outcome::Conflict),
            "no guard fixture with `class: {class}` and `target: conflict`"
        );
    }
}

/// The classified sample rows of the doc's table: `| # | repo | commit |
/// path | class | note |`.
fn doc_rows(doc: &str) -> Vec<Vec<String>> {
    doc.lines()
        .filter(|l| l.starts_with('|'))
        .map(|l| {
            l.trim()
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().to_owned())
                .collect::<Vec<_>>()
        })
        .filter(|cells| cells.len() == 6 && cells[0].parse::<usize>().is_ok())
        .collect()
}

#[test]
fn same_entity_doc_lists_40_classified_rows() {
    let path = root().join("docs/bench/SAME_ENTITY.md");
    let doc = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let rows = doc_rows(&doc);
    assert_eq!(rows.len(), SAMPLE_ROWS, "classified rows in SAME_ENTITY.md");
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(
            row[0],
            (i + 1).to_string(),
            "rows are numbered 1..{SAMPLE_ROWS}"
        );
        let commit = row[2].trim_matches('`');
        let sha = commit
            .split(['[', ']'])
            .find(|s| !s.is_empty())
            .unwrap_or("");
        assert!(
            sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()),
            "row {}: commit {commit:?} is not a short sha",
            row[0]
        );
        assert!(!row[3].is_empty(), "row {}: no path", row[0]);
        let class = row[4].trim_matches('`');
        assert!(
            CLASSES.contains(&class),
            "row {}: class {class:?} not one of {CLASSES:?}",
            row[0]
        );
    }
    // Every fixture is linked from the doc, so a reader finds the cases.
    for f in load() {
        let link = format!("tests/fixtures/same-entity/{}", f.name);
        assert!(doc.contains(&link), "SAME_ENTITY.md does not link {link}");
    }
}

#[test]
fn doc_rows_parser_skips_header_and_other_tables() {
    let doc = "| # | repo | commit | path | class | note |\n|---|---|---|---|---|---|\n\
               | 1 | a/b | `abc1234` | x.js | `other` | n |\n\
               | Class | Rows |\n| `other` | 1 |\n";
    let rows = doc_rows(doc);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][3], "x.js");
}
