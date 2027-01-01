//! Code that one side adds between two copies of one statement stays between
//! them, or the merge conflicts. Git's line merge puts it below both when the
//! other side deletes what stands above them and adds a statement that starts
//! like them: that reads as well as the deleted code replaced by a copy.
use std::path::Path;
use yonk_core::{line::DiffAlgorithm, merge::MergeOptions, merge_files, MergeOutcome};

/// The merge in both side orders, with either diff: the clean text, or `None`
/// for a conflict.
fn merges(path: &str, [base, a, b]: [&str; 3]) -> Vec<Option<String>> {
    let mut out = Vec::new();
    for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        let mut opts = MergeOptions::default();
        opts.line.diff_algorithm = diff_algorithm;
        for (ours, theirs) in [(a, b), (b, a)] {
            let merged = merge_files(Path::new(path), base, ours, theirs, &opts).unwrap();
            out.push(match merged {
                MergeOutcome::Clean(text) => Some(text),
                MergeOutcome::Conflict { .. } => None,
            });
        }
    }
    out
}

#[test]
fn code_added_between_two_copies_stays_between_them() {
    let python = (
        "a.py",
        "\n\n",
        "class E1: pass\n",
        "if ready:\n    init()\n",
        "if ready:\n    other()\n",
        "def f4():\n    return None\n",
        [
            "class P102:\n    def run(self):\n        pass\n\n\nclass E101: pass\n",
            "def g():\n    return 1\n",
            "class E101: pass\n",
        ],
    );
    let ts = (
        "a.ts",
        "\n",
        "class E1 {}\n",
        "if (ready) {\n  init();\n}\n",
        "if (ready) {\n  other();\n}\n",
        "function f4() {\n  return null;\n}\n",
        [
            "class P102 {\n  run() {}\n}\n\nclass E101 {}\n",
            "function g() {\n  return 1;\n}\n",
            "class E101 {}\n",
        ],
    );
    for (path, blank, class, copy, like, last, added) in [python, ts] {
        let file = |parts: &[&str]| parts.join(blank);
        let base = file(&[class, copy, copy, last]);
        let theirs = file(&[copy, copy, like, last]);
        for new in added {
            let ours = file(&[class, copy, new, copy, last]);
            for got in merges(path, [&base, &ours, &theirs]).into_iter().flatten() {
                let at = got.find(new).unwrap();
                let copies: Vec<usize> = got.match_indices(copy).map(|(i, _)| i).collect();
                assert!(copies[0] < at && at < copies[1], "{path}\n{got}");
            }
        }
    }
}

/// Copies say nothing about places when a side moved one of them: a merge that
/// is right stays clean.
#[test]
fn a_moved_copy_makes_no_conflict() {
    let copy = "if ready:\n    init()\n";
    let [a, b, c] = ["a", "b", "c"].map(|n| format!("def {n}():\n    return \"{n}\"\n"));
    let new = "def new():\n    return 1\n";
    let file = |parts: &[&str]| parts.join("\n\n");
    let base = file(&[&a, copy, &b, copy, &c]);
    let ours = file(&[&a, copy, &b, new, copy, &c]);
    let theirs = file(&[&a, &b, copy, &c, copy]);
    let want = file(&[&a, &b, new, copy, &c, copy]);
    for got in merges("a.py", [&base, &ours, &theirs]) {
        assert_eq!(got.as_deref(), Some(want.as_str()));
    }
}
