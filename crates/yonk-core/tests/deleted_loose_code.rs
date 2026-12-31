//! Top-level code one side deletes or edits, beside a definition the other
//! side adds. Loose code is folded into the definition before it, so the added
//! definition can take it along as if it were new.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

const C1: &str = "class C1 {\n  m1() {\n    n1();\n  }\n}";
const C100: &str = "class C100 {\n  m100() {\n    n100();\n  }\n}";
const C200: &str = "class C200 {\n  m200() {\n    n200();\n  }\n}";
const F0: &str = "function f0() {\n  g0();\n}";
const F100: &str = "function f100() {\n  g100();\n}";
const F200: &str = "function f200() {\n  g200();\n}";
const P0: &str = "def f0():\n    g0()";
const P100: &str = "def f100():\n    g100()";
const P200: &str = "def f200():\n    g200()";
const Q100: &str = "class C100:\n    def m100(self):\n        n100()";

/// What each chunk list of a case holds: base, one side, the other side.
type Versions = [&'static [&'static str]; 3];

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, versions: Versions) -> [Option<String>; 2] {
    let [base, a, b] = versions.map(|chunks| match chunks {
        [] => String::new(),
        _ => chunks.join("\n\n") + "\n",
    });
    [[&a, &b], [&b, &a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), &base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

fn count(text: &str, line: &str) -> usize {
    text.lines().filter(|l| l.trim() == line).count()
}

/// One side only deletes the line: it is gone, or the merge conflicts.
#[test]
fn a_deleted_line_does_not_come_back() {
    let cases: &[(&str, &str, Versions)] = &[
        (
            "a.ts",
            "y0();",
            [&["y0();", C1], &[C100, "y0();", C1], &[C1]],
        ),
        (
            "a.ts",
            "y0();",
            [&["y0();", F0], &[F100, "y0();", F0], &[F0]],
        ),
        // The last statement of the file.
        (
            "a.ts",
            "y0();",
            [&[F0, "y0();"], &[F0], &[F0, F100, "y0();"]],
        ),
        ("a.py", "y0()", [&[P0, "y0()"], &[P0], &[P0, P100, "y0()"]]),
        ("a.py", "y0()", [&["y0()", P0], &[Q100, "y0()", P0], &[P0]]),
        // A definition added on each side.
        (
            "a.ts",
            "y0();",
            [&[F0, "y0();"], &[F0, F100, "y0();"], &[F0, F200]],
        ),
        // A comment that ends up above the added definition.
        (
            "a.ts",
            "// note",
            [
                &[F0, "// note"],
                &[F0, "// note\nclass C100 {\n  a() {}\n}"],
                &[F0],
            ],
        ),
    ];
    for &(path, line, versions) in cases {
        for (i, got) in merge(path, versions).into_iter().enumerate() {
            let Some(got) = got else { continue };
            assert_eq!(count(&got, line), 0, "{versions:?}, order {i}\n{got}");
        }
    }
}

/// Both sides changed the line, each in its own way: a conflict, never both
/// versions or the edit the other side didn't see.
#[test]
fn a_line_both_sides_changed_conflicts() {
    let cases: &[(&str, Versions)] = &[
        (
            "a.ts",
            [&["y0();"], &[C100, "y0(100);"], &[C200, "y0(200);"]],
        ),
        ("a.ts", [&["y0();"], &[C100, "y0(100);"], &[C200]]),
        (
            "a.ts",
            [
                &[F0, "y0();"],
                &[F0, F100, "y0(100);"],
                &[F0, F200, "y0(200);"],
            ],
        ),
        (
            "a.py",
            [
                &[P0, "y0()"],
                &[P0, P100, "y0(100)"],
                &[P0, P200, "y0(200)"],
            ],
        ),
    ];
    for &(path, versions) in cases {
        for (i, got) in merge(path, versions).into_iter().enumerate() {
            assert_eq!(got, None, "{versions:?}, order {i}");
        }
    }
}

/// The statement stays once, outside the class added before it, when the
/// other side changes the code after it.
#[test]
fn a_statement_does_not_land_in_the_added_class() {
    let versions: Versions = [
        &["y0();", "const w1 = 1;"],
        &[C100, "y0();", "const w1 = 1;"],
        &["y0();", "// note 200"],
    ];
    for (i, got) in merge("a.ts", versions).into_iter().enumerate() {
        let Some(got) = got else { continue };
        assert_eq!(count(&got, "y0();"), 1, "order {i}\n{got}");
        assert!(got.contains(C100), "order {i}\n{got}");
    }
}

/// What must stay clean: definitions added around a line nobody touched, a
/// line both sides delete, and one the other side deletes far away.
#[test]
fn unrelated_changes_stay_clean() {
    let cases: &[(Versions, &[&str])] = &[
        (
            [&["y0();", C1], &[C100, "y0();", C1], &["y0();", C1, C200]],
            &[C100, "y0();", C1, C200],
        ),
        ([&[F0, "y0();"], &[F0, F100], &[F0]], &[F0, F100]),
        ([&["y0();"], &[C100], &[C200]], &[C100, C200]),
        (
            [
                &["y0();", F0, C1, "y1();"],
                &[F0, C1, "y1();"],
                &["y0();", F0, F100, C1, "y1();"],
            ],
            &[F0, F100, C1, "y1();"],
        ),
    ];
    for &(versions, want) in cases {
        for (i, got) in merge("a.ts", versions).into_iter().enumerate() {
            let what = format!("{versions:?}, order {i}");
            let got = got.unwrap_or_else(|| panic!("{what}: conflict"));
            let mut want: Vec<&str> = want.iter().flat_map(|c| c.lines()).collect();
            let mut lines: Vec<&str> = got.lines().filter(|l| !l.is_empty()).collect();
            want.sort_unstable();
            lines.sort_unstable();
            assert_eq!(lines, want, "{what}\n{got}");
        }
    }
}
