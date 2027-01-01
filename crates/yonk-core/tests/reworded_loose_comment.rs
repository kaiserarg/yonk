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

/// (path, code before, the comment, it reworded, the added definition, where
/// the reworded comment stands: below an attribute, at `{}`).
const BELOW_ATTRIBUTES: [(&str, &str, &str, &str, &str); 9] = [
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "#[test]\n{}fn f() {\n    g();\n}\n",
    ),
    // Between two attributes, and below one of several lines.
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "#[test]\n{}#[ignore]\nfn f() {\n    g();\n}\n",
    ),
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "#[cfg(any(\n    unix,\n    windows\n))]\n{}fn f() {\n    g();\n}\n",
    ),
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "/* note */\n",
        "/* note 2 */\n",
        "#[derive(Debug)]\n\n{}struct F {\n    a: i32,\n}\n",
    ),
    (
        "a.py",
        "z = 1\n",
        "# note\n",
        "# note 2\n",
        "@d(\n    1,\n)\n{}def f():\n    g()\n",
    ),
    (
        "a.ts",
        "const z = 1;\n",
        "// note\n",
        "// note 2\n",
        "@D({ a: 1 })\n{}class F {\n  m() {\n    g();\n  }\n}\n",
    ),
    (
        "A.java",
        "class H {\n  int a;\n}\n\n",
        "// note\n",
        "// note 2\n",
        "@Deprecated\n{}class F {\n  int m() {\n    return 1;\n  }\n}\n",
    ),
    (
        "A.cs",
        "class H {\n  int a;\n}\n\n",
        "// note\n",
        "// note 2\n",
        "[Serializable]\n{}class F {\n  int M() {\n    return 1;\n  }\n}\n",
    ),
    // The attribute has a comment of its own on top.
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "// doc\n#[test]\n{}fn f() {\n    g();\n}\n",
    ),
];

#[test]
fn a_comment_reworded_below_an_attribute_conflicts_too() {
    for (path, before, note, reworded, def) in BELOW_ATTRIBUTES {
        let base = format!("{before}{note}");
        let theirs = format!("{before}{}", def.replace("{}", reworded));
        let got = merge(path, [&base, before, &theirs]);
        assert_eq!(got, [None, None], "{path} {theirs:?}");
    }
}

/// As in [`BELOW_ATTRIBUTES`], with the comment inside the attribute.
const INSIDE_ATTRIBUTES: [(&str, &str, &str, &str, &str); 9] = [
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "#[cfg(\n    {}    test\n)]\nfn f() {\n    g();\n}\n",
    ),
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "/* note */\n",
        "/* note 2 */\n",
        "#[cfg(\n    {}    test\n)]\nfn f() {\n    g();\n}\n",
    ),
    // The definition starts on the attribute's last line.
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "#[cfg(\n    {}    test\n)] fn f() {\n    g();\n}\n",
    ),
    // In the second attribute of a line.
    (
        "a.rs",
        "const Z: i32 = 1;\n",
        "// note\n",
        "// note 2\n",
        "#[test] #[cfg(\n    {}    test\n)]\nfn f() {\n    g();\n}\n",
    ),
    (
        "a.py",
        "z = 1\n",
        "# note\n",
        "# note 2\n",
        "@d(\n    {}    1,\n)\ndef f():\n    g()\n",
    ),
    (
        "a.ts",
        "const z = 1;\n",
        "// note\n",
        "// note 2\n",
        "@D({\n  {}  a: 1,\n})\nclass F {\n  m() {\n    g();\n  }\n}\n",
    ),
    (
        "a.ts",
        "const z = 1;\n",
        "// note\n",
        "// note 2\n",
        "@D<A, B>(\n  {}  1,\n)\nclass F {\n  m() {\n    g();\n  }\n}\n",
    ),
    (
        "A.java",
        "class H {\n  int a;\n}\n\n",
        "// note\n",
        "// note 2\n",
        "@SuppressWarnings({\n  {}  \"a\"\n})\nclass F {\n  int m() {\n    return 1;\n  }\n}\n",
    ),
    (
        "A.cs",
        "class H {\n  int a;\n}\n\n",
        "// note\n",
        "// note 2\n",
        "[Obsolete(\n  {}  \"a\"\n)]\nclass F {\n  int M() {\n    return 1;\n  }\n}\n",
    ),
];

#[test]
fn a_comment_reworded_inside_an_attribute_conflicts_too() {
    for (path, before, note, reworded, def) in INSIDE_ATTRIBUTES {
        let base = format!("{before}{note}");
        let theirs = format!("{before}{}", def.replace("{}", reworded));
        let got = merge(path, [&base, before, &theirs]);
        assert_eq!(got, [None, None], "{path} {theirs:?}");
    }
}

/// A line of a string in the attribute only looks like a comment.
#[test]
fn a_string_inside_an_attribute_stays_clean() {
    let want = "z = 1\n@d(\"\"\"\n# doc\n\"\"\")\ndef f():\n    g()\n";
    for got in merge("a.py", ["z = 1\n# note\n", "z = 1\n", want]) {
        assert_eq!(got.as_deref(), Some(want));
    }
}

/// The comment stood below an attribute of a definition both sides keep.
#[test]
fn a_comment_deleted_below_an_attribute_conflicts_too() {
    let h = "fn h() {\n    k();\n}\n";
    let base = format!("#[test]\n// note\n{h}");
    let ours = format!("#[test]\n{h}");
    let theirs = format!("#[test]\n// note 2\nfn f() {{\n    g();\n}}\n\n#[test]\n{h}");
    assert_eq!(merge("a.rs", [&base, &ours, &theirs]), [None, None]);
}

/// A comment in the body of the added definition is not above it, also when
/// the attribute is on the definition's own line.
#[test]
fn a_comment_in_the_body_below_an_attribute_stays_clean() {
    let z = "const Z: i32 = 1;\n";
    for def in [
        "#[test]\nfn f() {\n    // doc\n    g();\n}\n",
        "#[test] fn f() {\n    // doc\n    g();\n}\n",
        "#[test] fn f()\n{\n    // doc\n    g();\n}\n",
        "#[cfg(\n    test\n)] fn f() {\n    // doc\n    g();\n}\n",
        "#[test] fn f(\n    // doc\n    a: i32,\n) {\n    g();\n}\n",
    ] {
        let want = format!("{z}{def}");
        for got in merge("a.rs", [&format!("{z}// note\n"), z, &want]) {
            assert_eq!(got.as_ref(), Some(&want));
        }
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
