//! One side deletes the first import of a block and the other side the next
//! one: neither may come back. An import block has no signature line, so
//! `merge/header.rs` took the first import that each version still has for one.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// The merge in both side orders, with the default diff and the merge driver's:
/// `None` for a conflict.
fn each_way(path: &str, [base, x, y]: [&str; 3]) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, o, t) in [("as is", x, y), ("swapped", y, x)] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new(path), base, o, t, &opts).expect("merge never errors");
            let text = match got {
                MergeOutcome::Clean(text) => Some(text),
                MergeOutcome::Conflict { .. } => None,
            };
            out.push((format!("{path} {base:?} ({order}, {diff:?})"), text));
        }
    }
    out
}

#[test]
fn a_deleted_import_does_not_come_back() {
    // `A` and `B` are the imports that one side each deletes, `K` stays.
    let shapes = [
        ["A\n\nB\n\nX\n", "A\n\n\nX\n", "\nB\n\nX\n"],
        ["A\n\nB\n\nX\n", "A\n\n\n\nX\n", "\nB\n\nX\n"],
        ["A\n\nB\n\nX\n", "A\n\nX\n", "B\n\nX\n"],
        ["A\nB\n\nX\n", "A\n\nX\n", "B\n\nX\n"],
        ["A\n\nB\nK\n\nX\n", "A\n\nK\n\nX\n", "\nB\nK\n\nX\n"],
        // The comment between them goes with the second.
        ["A\nC\nB\n\nK\n\nX\n", "A\n\nK\n\nX\n", "C\nB\n\nK\n\nX\n"],
        // One side also spaces out the rest.
        ["A\nB\n\nK\nC\nX\n", "A\n\nK\nC\nX\n", "B\n\nK\n\nC\nX\n"],
    ];
    let languages = [
        ("x.py", "", "import a", "from b import b", "import k", "# note", "x = 1"),
        (
            "x.ts",
            "",
            "import a from './a';",
            "import { b } from './b';",
            "import k from './k';",
            "// note",
            "const x = 1;",
        ),
        (
            "x.go",
            "package p\n\n",
            "import \"x/a\"",
            "import \"x/b\"",
            "import \"x/k\"",
            "// note",
            "var x = 1",
        ),
    ];
    for (path, head, a, b, k, c, x) in languages {
        for shape in shapes {
            let texts = shape.map(|s| {
                let fill = |l: &str| match l {
                    "A" => a.to_owned(),
                    "B" => b.to_owned(),
                    "K" => k.to_owned(),
                    "C" => c.to_owned(),
                    "X" => x.to_owned(),
                    _ => l.to_owned(),
                };
                let lines: Vec<String> = s.split('\n').map(fill).collect();
                format!("{head}{}", lines.join("\n"))
            });
            for (how, got) in each_way(path, texts.each_ref().map(String::as_str)) {
                let Some(got) = got else { continue };
                assert!(!got.contains(a) && !got.contains(b), "{how}:\n{got}");
                assert!(got.contains(x), "{how}:\n{got}");
            }
        }
    }
}

/// Edits of different imports next to each other still merge.
#[test]
fn edits_of_two_imports_still_merge() {
    for (path, texts, want) in [
        (
            "x.py",
            [
                "from ma import a\nfrom mb import b\n\nx = 1\n",
                "from ma import a\n\nx = 1\n",
                "from mb import b as q\n\nx = 1\n",
            ],
            "from mb import b as q\n\nx = 1\n",
        ),
        (
            "x.ts",
            [
                "import { a } from './a';\nimport { b } from './b';\n\nconst x = 1;\n",
                "import { a } from './new/a';\nimport { b } from './b';\n\nconst x = 1;\n",
                "import { a } from './a';\n\nimport { b } from './b';\n\nconst x = 1;\n",
            ],
            "import { a } from './new/a';\n\nimport { b } from './b';\n\nconst x = 1;\n",
        ),
    ] {
        for (how, got) in each_way(path, texts) {
            assert_eq!(got.as_deref(), Some(want), "{how}");
        }
    }
}
