//! A statement that stands several times keeps its copies: when each side
//! moves another copy to the same place, git's line merge takes both out and
//! puts one back. That is a conflict, never a clean merge with a copy less.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// Places for statements: a file name, and the text before and after them.
const PLACES: &[(&str, &str, &str)] = &[
    ("a.js", "", ""),
    ("a.js", "function f() {\n", "}\n"),
    ("a.js", "if (ready) {\n", "}\n"),
    ("a.ts", "class A {\n  m(): void {\n", "  }\n}\n"),
    ("a.ts", "it(\"works\", () => {\n", "});\n"),
    ("a.go", "package a\n\nfunc f() {\n", "}\n"),
    (
        "a.go",
        "package a\n\nfunc f(n int) {\n\tswitch n {\n\tcase 1:\n",
        "\t}\n}\n",
    ),
    ("a.rs", "fn f() {\n", "}\n"),
    ("a.rs", "impl A {\n    fn m(&self) {\n", "    }\n}\n"),
    ("a.py", "", ""),
    ("a.py", "def f():\n", ""),
    ("a.py", "if __name__ == \"__main__\":\n", ""),
    ("A.java", "class A {\n  void m() {\n", "  }\n}\n"),
    ("A.cs", "class A {\n  void M() {\n", "  }\n}\n"),
];

/// A file with a call for each letter of `calls`.
fn file((path, before, after): (&str, &str, &str), calls: &str) -> String {
    let end = match path.rsplit('.').next() {
        Some("py" | "go") => "",
        _ => ";",
    };
    let pad = if before.is_empty() { "" } else { "        " };
    let calls: String = calls.chars().map(|c| format!("{pad}{c}(){end}\n")).collect();
    format!("{before}{calls}{after}")
}

/// Merges the calls in every place and in both side orders, and compares with
/// the calls in `want`; `None` is a conflict.
fn check([base, a, b]: [&str; 3], want: Option<&str>) {
    for &place in PLACES {
        for (ours, theirs) in [(a, b), (b, a)] {
            let [base, ours, theirs] = [base, ours, theirs].map(|calls| file(place, calls));
            let opts = MergeOptions::default();
            let got = merge_files(Path::new(place.0), &base, &ours, &theirs, &opts).unwrap();
            let got = match got {
                MergeOutcome::Clean(text) => Some(text),
                MergeOutcome::Conflict { .. } => None,
            };
            assert_eq!(got, want.map(|calls| file(place, calls)), "{place:?}\n{ours}\n{theirs}");
        }
    }
}

#[test]
fn a_copy_lost_when_each_side_moves_another_one_conflicts() {
    check(["babcb", "abcbb", "bacbb"], None);
    // One side also deletes the last of four: three have to stay.
    check(["babcbdeb", "abcbbdeb", "bacbbde"], None);
}

/// Past a comment or an empty line, a copy moves without passing a statement.
#[test]
fn a_copy_lost_when_one_side_moves_it_past_no_statement_conflicts() {
    for &place in PLACES {
        let note = if place.0.ends_with("py") { "# note" } else { "// note" };
        for gap in [note, ""] {
            let pad = if place.1.is_empty() { "" } else { "        " };
            // `n` stands for the comment or the empty line.
            let gap = if gap.is_empty() { "\n".to_owned() } else { format!("{pad}{gap}\n") };
            let [base, a, b] = ["dbnacb", "dnbacb", "dbnbac"]
                .map(|calls| file(place, calls).replace(&file((place.0, "", ""), "n").replace("n()", &format!("{pad}n()")), &gap));
            for (ours, theirs) in [(&a, &b), (&b, &a)] {
                let opts = MergeOptions::default();
                let got = merge_files(Path::new(place.0), &base, ours, theirs, &opts).unwrap();
                let got = match got {
                    MergeOutcome::Clean(text) => text.matches("b()").count(),
                    MergeOutcome::Conflict { .. } => 2,
                };
                assert_eq!(got, 2, "{place:?}\n{base}\n{ours}\n{theirs}");
            }
        }
    }
}

#[test]
fn copies_that_the_sides_took_out_stay_out() {
    // Each side deletes another copy.
    check(["babcb", "abcb", "bacb"], Some("acb"));
    // Both move the same copy to the same place.
    check(["babcb", "abcbb", "abcbb"], Some("abcbb"));
    // One side moves a copy, the other deletes another one.
    check(["babcdeb", "abcbdeb", "babcde"], Some("abcbde"));
}

#[test]
fn a_moved_copy_beside_an_added_one_merges() {
    check(["babcdeb", "abcbdeb", "babcdebb"], Some("abcbdebb"));
}

/// Each side deletes another block with the line in it, and both write it in a
/// third one: it is there once, as often as anybody meant.
#[test]
fn a_line_from_two_deleted_blocks_written_in_a_third_merges() {
    let file = |blocks: [&str; 3]| {
        let mut out = "function f() {\n".to_owned();
        for (i, body) in blocks.iter().enumerate() {
            if !body.is_empty() {
                out += &format!("  if (c{i}) {{\n    keep{i}();\n{body}  }}\n\n");
            }
            out += &format!("  step{i}();\n  more{i}();\n  last{i}();\n\n");
        }
        out + "}\n"
    };
    let (b, k) = ("    b();\n", "    k();\n");
    let third = format!("{k}{b}");
    let [base, ours, theirs, want] = [
        file([b, b, k]),
        file(["", b, &third]),
        file([b, "", &third]),
        file(["", "", &third]),
    ];
    let opts = MergeOptions::default();
    let got = merge_files(Path::new("a.js"), &base, &ours, &theirs, &opts).unwrap();
    assert_eq!(got, MergeOutcome::Clean(want));
}

/// Without indents, the line merge of `yonk merge` takes the inner `if (y) {` of
/// one version for the outer one of another. It loses copies of `b();` and `c();`
/// in the inner block, which theirs left alone.
#[test]
fn a_copy_lost_in_a_block_that_one_side_left_alone_conflicts() {
    let [base, ours, theirs] = [
        "\nd();\nif (y) {\nd();\n\nif (y) {\nd();\nb();\nc();\nb();\nc();\n}\n}\nc();\n",
        "\nd();\nif (y) {\nd();\n\nif (y) {\nb();\nc();\nd();\nb();\nc();\n}\n}\nc();\nd();\n",
        "\n\nif (y) {\nd();\nd();\nif (y) {\nd();\nb();\nc();\nb();\nc();\n}\n}\nd();\nc();\n",
    ]
    .map(|calls| format!("function f() {{\n{calls}}}\n"));
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = DiffAlgorithm::Histogram;
    for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
        let got = merge_files(Path::new("a.js"), &base, ours, theirs, &opts).unwrap();
        assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
    }
}
