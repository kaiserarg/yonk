//! One side deletes a comment between definitions, the other rewords it and
//! adds a definition right below it. The reworded comment is then part of the
//! added definition, but the merge must still see that both changed it.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

const F: &str = "function f() {\n  g();\n}\n";
const H: &str = "function h() {\n  k();\n}\n";

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, [base, a, b]: [&str; 3]) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

/// (path, code before, the comment, it reworded, the definition added below).
const FILES: [(&str, &str, &str, &str, &str); 11] = [
    ("a.ts", "const z = 1;\n", "// note\n", "// note 2\n", F),
    ("a.ts", "const z = 1;\n\n", "// note\n", "// note 2\n", F),
    (
        "a.ts",
        "const z = 1;\n",
        "/* note */\n",
        "/* note 2 */\n",
        F,
    ),
    (
        "a.ts",
        "const z = 1;\n",
        "/**\n * note\n */\n",
        "/**\n * note 2\n */\n",
        F,
    ),
    // Only the second line is reworded.
    ("a.ts", "const z = 1;\n", "// a\n// b\n", "// a\n// c\n", F),
    // After a definition, not a statement.
    (
        "a.ts",
        "function h() {\n  k();\n}\n\n",
        "// note\n",
        "// note 2\n",
        F,
    ),
    (
        "a.py",
        "z = 1\n",
        "# note\n",
        "# note 2\n",
        "@d\ndef f():\n    g()\n",
    ),
    (
        "a.go",
        "package p\n\nvar z = 1\n\n",
        "// note\n",
        "// note 2\n",
        "type T struct {\n\ta int\n}\n",
    ),
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "fn f() {\n    g();\n}\n",
    ),
    (
        "A.java",
        "class H {\n  int a;\n}\n\n",
        "// note\n",
        "// note 2\n",
        "class F {\n  int m() {\n    return 1;\n  }\n}\n",
    ),
    (
        "A.cs",
        "class H {\n  int a;\n}\n\n",
        "// note\n",
        "// note 2\n",
        "class F {\n  int M() {\n    return 1;\n  }\n}\n",
    ),
];

#[test]
fn a_comment_one_side_deleted_does_not_come_back_reworded() {
    for (path, before, note, reworded, def) in FILES {
        let base = format!("{before}{note}");
        let theirs = format!("{before}{reworded}{def}");
        let got = merge(path, [&base, before, &theirs]);
        assert_eq!(got, [None, None], "{path} {base:?}");
    }
}

#[test]
fn a_comment_both_sides_reworded_conflicts() {
    let z = "const z = 1;\n";
    let base = format!("{z}// note\n");
    let theirs = format!("{z}// note 2\n{F}");
    // The other side adds a definition below its own version, or only code.
    for ours in [format!("{z}// note 3\n{H}"), format!("{z}{H}")] {
        assert_eq!(merge("a.ts", [&base, &ours, &theirs]), [None, None]);
    }
}

#[test]
fn a_comment_in_a_class_conflicts_too() {
    let base = "class A {\n  a() {\n    x();\n  }\n  // note\n}\n";
    let ours = "class A {\n  a() {\n    x();\n  }\n}\n";
    let theirs = "class A {\n  a() {\n    x();\n  }\n  // note 2\n  b() {\n    y();\n  }\n}\n";
    assert_eq!(merge("a.ts", [base, ours, theirs]), [None, None]);
}

/// The comment stood above a definition or statement that both sides keep.
#[test]
fn a_comment_above_kept_code_conflicts_too() {
    for below in ["const z = 1;\n", H] {
        let base = format!("// note\n{below}");
        let theirs = format!("// note 2\n{F}{below}");
        assert_eq!(merge("a.ts", [&base, below, &theirs]), [None, None]);
    }
}

/// What says nothing about the deleted comment stays clean.
#[test]
fn other_additions_stay_clean() {
    let z = "const z = 1;\n";
    let cases = [
        // The added definition has no comment.
        (
            [format!("{z}// note\n"), z.into(), format!("{z}{F}")],
            format!("{z}{F}"),
        ),
        // It has one, but is far from the deleted comment.
        (
            [
                format!("// note\n{z}{H}"),
                format!("{z}{H}"),
                format!("{z}{H}\n// doc\n{F}"),
            ],
            format!("{z}{H}\n// doc\n{F}"),
        ),
        // It replaces a definition that both sides deleted, comment and all.
        (
            [
                format!("{z}// note\n{H}"),
                z.into(),
                format!("{z}// doc\n{F}"),
            ],
            format!("{z}// doc\n{F}"),
        ),
        // It took the place of code, not of a comment.
        (
            [format!("{z}y0();\n"), z.into(), format!("{z}// doc\n{F}")],
            format!("{z}// doc\n{F}"),
        ),
        // The other side left the comment alone.
        (
            [
                format!("{H}\n{z}// note\n"),
                format!("{}\n{z}// note\n", H.replace("k()", "k2()")),
                format!("{H}\n{z}// note 2\n{F}"),
            ],
            format!("{}\n{z}// note 2\n{F}", H.replace("k()", "k2()")),
        ),
    ];
    for ([base, ours, theirs], want) in cases {
        for got in merge("a.ts", [&base, &ours, &theirs]) {
            assert_eq!(got.as_ref(), Some(&want), "{base:?}");
        }
    }
}
