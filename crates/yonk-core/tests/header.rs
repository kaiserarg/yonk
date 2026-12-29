//! The file header (code or comments before the first entity) is a merge
//! unit of its own (beads yonk-x05, yonk-bkg): deleting, adding or editing
//! the first entity never drags the header along, and header edits still
//! merge or conflict like any other unit.

use std::path::Path;
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (MergeOutcome, MergeStrategy) {
    let r = merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors");
    (r.outcome, r.strategy)
}

fn clean(path: &str, base: &str, ours: &str, theirs: &str) -> String {
    match merge(path, base, ours, theirs) {
        (MergeOutcome::Clean(text), MergeStrategy::Entity) => text,
        other => panic!("expected a clean entity merge, got {other:?}"),
    }
}

fn conflicts(path: &str, base: &str, ours: &str, theirs: &str) {
    let (outcome, _) = merge(path, base, ours, theirs);
    assert!(
        matches!(outcome, MergeOutcome::Conflict { .. }),
        "expected a conflict, got {outcome:?}"
    );
}

const GO: &str = "package gen\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n";
const TS: &str = "// header\n\nfunction a() {\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
const PY: &str = "\"\"\"Module.\"\"\"\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n";

#[test]
fn deleting_the_first_two_entities_on_either_side_merges_clean() {
    let cases = [
        (
            "x.go",
            GO,
            "package gen\n\nfunc a() int {\n\treturn 1\n}\n",
            "package gen\n\nfunc b() int {\n\treturn 2\n}\n",
            "package gen\n",
        ),
        (
            "x.ts",
            TS,
            "// header\n\nfunction a() {\n  return 1;\n}\n",
            "// header\n\nfunction b() {\n  return 2;\n}\n",
            "// header\n",
        ),
        (
            "x.py",
            PY,
            "\"\"\"Module.\"\"\"\n\n\ndef a():\n    return 1\n",
            "\"\"\"Module.\"\"\"\n\n\ndef b():\n    return 2\n",
            "\"\"\"Module.\"\"\"\n",
        ),
    ];
    for (path, base, ours, theirs, header) in cases {
        let out = clean(path, base, ours, theirs);
        assert!(out.starts_with(header), "{path}: {out:?}");
        assert!(
            !out.contains("return 1") && !out.contains("return 2"),
            "{path}: {out:?}"
        );
    }
}

#[test]
fn deleting_the_first_entity_while_the_other_side_changes_the_next_merges_clean() {
    let ours = "package gen\n\nfunc b() int {\n\treturn 2\n}\n";
    let theirs = "package gen\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 20\n}\n";
    let out = clean("x.go", GO, ours, theirs);
    assert_eq!(out, "package gen\n\nfunc b() int {\n\treturn 20\n}\n");
}

#[test]
fn deleting_the_first_entity_while_the_other_side_changes_it_conflicts() {
    let ours = "package gen\n\nfunc b() int {\n\treturn 2\n}\n";
    let theirs = "package gen\n\nfunc a() int {\n\treturn 10\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    conflicts("x.go", GO, ours, theirs);
}

#[test]
fn header_edit_and_first_entity_deletion_merge_clean() {
    let ours =
        "// header, edited\n\nfunction a() {\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
    let theirs = "// header\n\nfunction b() {\n  return 2;\n}\n";
    let out = clean("x.ts", TS, ours, theirs);
    assert_eq!(out, "// header, edited\n\nfunction b() {\n  return 2;\n}\n");
}

#[test]
fn different_edits_to_the_same_header_line_conflict() {
    let ours = TS.replacen("// header", "// ours", 1);
    let theirs = TS
        .replacen("// header", "// theirs", 1)
        .replacen("return 2", "return 3", 1);
    conflicts("x.ts", TS, &ours, &theirs);
}

#[test]
fn additions_before_the_first_entity_on_both_sides_keep_one_header() {
    let ours = "package gen\n\nfunc o() int {\n\treturn 7\n}\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    let theirs = "package gen\n\nfunc t() int {\n\treturn 8\n}\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    let out = clean("x.go", GO, ours, theirs);
    assert_eq!(out.matches("package gen").count(), 1, "{out}");
    assert!(out.starts_with("package gen\n"), "{out}");
    assert!(
        out.contains("return 7") && out.contains("return 8"),
        "{out}"
    );
}
