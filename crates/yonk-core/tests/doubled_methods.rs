//! One method that both sides added to a Java or C# type at different places:
//! no compiler takes two methods of one signature.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const PATHS: [&str; 2] = ["A.java", "A.cs"];

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram), and with both line endings.
fn each_way(path: &str, [base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    let crlf = [base, ours, theirs].map(|t| t.replace('\n', "\r\n"));
    let [cb, co, ct] = crlf.each_ref().map(String::as_str);
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [base, ours, theirs]) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
            ("CRLF", [cb, co, ct]),
            ("CRLF, swapped", [cb, ct, co]),
        ] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got =
                merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors");
            check(&format!("{path}, {order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(path: &str, texts: [&str; 3], want: &str) {
    each_way(path, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text.replace("\r\n", "\n"), want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(path: &str, texts: [&str; 3], holds: &[&str]) {
    each_way(path, texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{how} merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{how}");
            for part in holds {
                assert!(merged.contains(part), "{how}: no {part}\n{merged}");
            }
        }
    });
}

/// A class with an `F(int a)` and a constructor, and what stands above the
/// first and below the last.
fn class(first: &str, last: &str) -> String {
    let [first, last] = [first, last].map(|m| match m {
        "" => String::new(),
        _ => format!("    {m} {{\n        Log(a);\n    }}\n\n"),
    });
    format!(
        "class C {{\n{first}    void F(int a) {{\n        Run(a);\n    }}\n\n    C() {{\n        Start();\n    }}\n\n{last}    int z;\n}}\n"
    )
}

const LISTS: [(&str, &str, &str); 3] = [
    ("void F(String a)", "void F(String a)", "void F(long a)"),
    ("void F(String a)", "public int F(String b)", "void G(String a)"),
    ("C(String a)", "public C(String b)", "public C(long b)"),
];

#[test]
fn a_method_of_both_sides_conflicts() {
    for path in PATHS {
        for (first, last, other) in LISTS {
            let (base, ours) = (class("", ""), class(first, ""));
            assert_conflict(path, [&base, &ours, &class("", last)], &[first, last]);
            // Another one merges.
            let want = class(first, other);
            assert_clean(path, [&base, &ours, &class("", other)], &want);
        }
    }
}

/// With a renamed type the merge goes to lines.
#[test]
fn also_in_a_renamed_type() {
    let renamed = |text: String| text.replace("class C", "class D").replace(" C(", " D(");
    for path in PATHS {
        for (first, last, _) in &LISTS[..2] {
            let (base, ours) = (class("", ""), renamed(class(first, "")));
            assert_conflict(path, [&base, &ours, &class("", last)], &[]);
        }
    }
}

/// An interface's methods have no code.
#[test]
fn in_an_interface() {
    let text = |first: &str, last: &str| {
        format!("interface I {{\n{first}    void F(int a);\n\n    void G();\n\n    void H();\n{last}}}\n")
    };
    for path in PATHS {
        let (one, two) = ("    void F(String a);\n\n", "\n    int F(String b);\n");
        let base = text("", "");
        assert_conflict(path, [&base, &text(one, ""), &text("", two)], &[]);
        let other = "\n    int F(long b);\n";
        assert_clean(
            path,
            [&base, &text(one, ""), &text("", other)],
            &text(one, other),
        );
    }
}

/// A method moved by one side and edited by the other is still one method.
#[test]
fn an_overload_edited_beside_a_new_one_merges() {
    for path in PATHS {
        let base = class("", "");
        let ours = class("void F(String a)", "");
        let edit = |text: &str| text.replace("Run(a)", "Run(a + 1)");
        assert_clean(path, [&base, &ours, &edit(&base)], &edit(&ours));
    }
}
