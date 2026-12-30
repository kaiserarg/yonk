//! A definition one side deletes and the other moves never merges clean, even
//! where git's line merge keeps the moved copy (bead yonk-fae20).

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// The file in `path`'s language made of `blocks`: `a b c t` are functions,
/// `o p` are constants, `X` is a section comment.
fn file(path: &str, blocks: &str) -> String {
    let ext = path.rsplit('.').next().unwrap();
    let mut out: Vec<String> = blocks
        .split_whitespace()
        .map(|id| match (id, ext) {
            ("X", "py") => "# ---- helpers".into(),
            ("X", _) => "// ---- helpers".into(),
            ("o" | "p", "py") => format!("{id} = \"{id}\""),
            ("o" | "p", _) => format!("const {id} = \"{id}\""),
            (_, "ts") => format!("function {id}() {{\n  return \"{id}\";\n}}"),
            (_, "go") => format!("func {id}() string {{\n\treturn \"{id}\"\n}}"),
            (_, _) => format!("def {id}():\n    return \"{id}\""),
        })
        .collect();
    if ext == "go" {
        out.insert(0, "package x".into());
    }
    format!("{}\n", out.join("\n\n"))
}

fn assert_conflicts(base: &str, ours: &str, theirs: &str) {
    for path in ["x.ts", "x.go", "x.py"] {
        let [b, o, t] = [base, ours, theirs].map(|v| file(path, v));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let got =
                merge_files(Path::new(path), &b, o, t, &MergeOptions::default()).expect("merge");
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{path}: {base:?} {ours:?} {theirs:?} merged {:?}",
                got.text()
            );
        }
    }
}

#[test]
fn moved_up_against_deleted_conflicts() {
    assert_conflicts("X a b c", "b X a c", "X a c");
}

#[test]
fn moved_up_with_additions_against_deleted_conflicts() {
    assert_conflicts("X a b c", "b o X p a c", "X a c");
}

#[test]
fn moved_to_the_end_against_deleted_conflicts() {
    assert_conflicts("a b c", "b c", "b c a");
}

#[test]
fn swapped_against_either_deleted_conflicts() {
    assert_conflicts("X a b c", "X b a c", "X a c");
    assert_conflicts("X a b c", "X b a c", "X b c");
}

#[test]
fn delete_against_an_unmoved_definition_stays_clean() {
    for path in ["x.ts", "x.go", "x.py"] {
        let [b, o, t] = ["X a b c", "X a b c t", "X a c"].map(|v| file(path, v));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let got =
                merge_files(Path::new(path), &b, o, t, &MergeOptions::default()).expect("merge");
            assert_eq!(got, MergeOutcome::Clean(file(path, "X a c t")), "{path}");
        }
    }
}
