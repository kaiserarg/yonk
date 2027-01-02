//! Each side deletes another statement of a Python block and only its comments
//! are left: Python refuses that block, though tree-sitter reports no error for
//! it. The merge's own text must not come out clean with it. Both sides add an
//! import too, where git's line merge conflicts.
use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

/// What stands before a block, and the block's indentation.
const BLOCKS: [(&str, usize); 13] = [
    ("def f():\n", 4),
    ("class A:\n", 4),
    ("if x:\n", 4),
    ("class A:\n    def f(self):\n", 8),
    ("def f():\n    if x:\n", 8),
    ("def f():\n    if x:\n        go()\n    elif y:\n", 8),
    ("def f():\n    if x:\n        go()\n    else:\n", 8),
    ("def f():\n    for i in y:\n", 8),
    ("def f():\n    while x:\n", 8),
    ("def f():\n    with x:\n", 8),
    (
        "def f():\n    try:\n        go()\n    except E:\n",
        8,
    ),
    (
        "def f():\n    try:\n        go()\n    finally:\n",
        8,
    ),
    ("def f():\n    def g():\n", 8),
];

/// A file with `import` and a block after `head` that holds `first`, comments
/// and `last`, each statement only when it isn't empty.
fn file((head, indent): (&str, usize), import: &str, first: &str, last: &str) -> String {
    let body: String = [first, "# one", "# two", last]
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| format!("{:indent$}{line}\n", ""))
        .collect();
    format!("import os\n{import}\n\n{head}{body}\n\nend = 1\n")
}

/// Calls `check` with every block's merge, in both side orders, with both line
/// diffs: `last` is what theirs leaves of the block's last statement.
fn each(last: &str, check: impl Fn(&str, MergeOutcome)) {
    for block in BLOCKS {
        let base = file(block, "", "a = 1", "b = 2");
        let ours = file(block, "import re\n", "", "b = 2");
        let theirs = file(block, "import sys\n", "a = 1", last);
        for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
            for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = alg;
                let got = merge_files(Path::new("a.py"), &base, ours, theirs, &opts).unwrap();
                check(block.0, got);
            }
        }
    }
}

#[test]
fn a_block_left_with_only_comments_is_a_conflict() {
    each("", |head, got| {
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{head}{}",
            got.text()
        );
    });
}

#[test]
fn a_block_that_keeps_a_statement_still_merges_clean() {
    each("b = 3", |head, got| {
        // The fields of a class are members of their own, which conflict here.
        let class = head == "class A:\n" && matches!(got, MergeOutcome::Conflict { .. });
        assert!(
            class || matches!(&got, MergeOutcome::Clean(text)
                if text.contains("b = 3") && !text.contains("a = 1")),
            "{head}{}",
            got.text()
        );
    });
}
