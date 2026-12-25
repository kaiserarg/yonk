//! A Java annotation that one side gives an element without a default, and a
//! use by its full name (`@p.A`) without the element that the other side adds
//! (bead yonk-1lp83.249).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the annotation
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    uses: String,
}

/// The files of the bead's case.
const A: &str = "package p;\n\npublic @interface A {\n  String x() default \"\";\n}\n";
const A_CHANGED: &str =
    "package p;\n\npublic @interface A {\n  String x() default \"\";\n\n  int y();\n}\n";
const U_BASE: &str = "package r;\n\npublic class U {\n}\n";
const U_USES: &str =
    "package r;\n\npublic class U {\n  @p.A(x = \"1\")\n  void f() {\n  }\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that changes the annotation changes.
fn edits(path: &'static str, base: &str, from: &str, to: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: replaced(base, from, to),
        uses: base.into(),
    }
}

/// A file the side that adds the use changes from `base` to `text`.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: base.into(),
        uses: text.into(),
    }
}

/// A file that side adds.
fn new(path: &'static str, text: &str) -> File {
    uses(path, "", text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    uses(path, text, text)
}

/// A file only the side that changes the annotation adds.
fn added_there(path: &'static str, text: &str) -> File {
    File {
        changes: text.into(),
        ..same(path, "")
    }
}

/// `a`, a version of `A`, with a new required `y`.
fn widened(a: &str) -> File {
    edits("p/A.java", a, "default \"\";\n", "default \"\";\n\n  int y();\n")
}

/// The changed `A`, and a new `r/U.java` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        widened(A),
        new("r/U.java", &format!("package r;\n\n{text}\n")),
    ]
}

/// The bead's case, and one more file.
fn with(file: File) -> Vec<File> {
    vec![widened(A), uses("r/U.java", U_BASE, U_USES), file]
}

fn java() -> Language {
    Language::from_path(Path::new("X.java")).unwrap()
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.changes, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.changes), "{name}");
    text
}

/// The texts of ours and theirs when `side` changes the annotation.
fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.changes, &f.uses),
        MergeSide::Theirs => (&f.uses, &f.changes),
    }
}

/// Every finding, of any kind, when `side` changes the annotation.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, side);
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// What one finding says: its path, how the annotation changed, and what the
/// other side added.
type Want<'a> = (Option<&'a str>, &'a str, &'a str);

fn finding((path, changed, added): Want, side: MergeSide) -> Finding {
    let (_, c, a) = SIDES[usize::from(side == MergeSide::Theirs)];
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::MissingField,
        symbol: "A".into(),
        side: Some(side),
        message: format!("{c} {changed}, but {a} added {added}"),
    }
}

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.uses, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, ..) in SIDES {
        let want: Vec<Finding> = want.iter().map(|w| finding(*w, side)).collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the annotation)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const U: Option<&str> = Some("r/U.java");
const NEW_Y: &str = "added the element `y` without a default to `@A`";

fn at(line: usize) -> String {
    format!("a use of `@A` without it at line {line}")
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_case_of_the_bead_is_reported() {
    let files = [
        File {
            path: "p/A.java",
            base: A.into(),
            changes: A_CHANGED.into(),
            uses: A.into(),
        },
        uses("r/U.java", U_BASE, U_USES),
    ];
    assert_found("java-annot-qualified", &files, &[(U, NEW_Y, &at(4))]);
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours added the element `y` without a default to `@A`, but theirs added a use of `@A` without it at line 4",
        ),
        (
            MergeSide::Theirs,
            "theirs added the element `y` without a default to `@A`, but ours added a use of `@A` without it at line 4",
        ),
    ] {
        let want = Finding {
            path: Some("r/U.java".into()),
            kind: FindingKind::MissingField,
            symbol: "A".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn other_uses_by_full_name_are_reported() {
    let deep = File {
        path: "a/b/A.java",
        ..widened(&replaced(A, "package p", "package a.b"))
    };
    let hidden = widened(&replaced(A, "public ", ""));
    let inside = "package p;\n\n@p.A(x = \"1\")\nclass U {\n}\n";
    for (name, files, want) in [
        (
            "a package of two parts",
            vec![deep, new("r/U.java", &replaced(U_USES, "@p.A", "@a.b.A"))],
            (U, at(4)),
        ),
        ("a marker", user("@p.A\nclass U {\n}"), (U, at(3))),
        (
            "in its own package",
            vec![hidden, new("p/U.java", inside)],
            (Some("p/U.java"), at(3)),
        ),
        (
            "beside an import of java.util.*",
            user("import java.util.*;\n\n@p.A(x = \"1\")\nclass U {\n}"),
            (U, at(5)),
        ),
        (
            "beside an import of the annotation",
            user("import p.A;\n\n@p.A(x = \"1\")\nclass U {\n}"),
            (U, at(5)),
        ),
        (
            "in the default package",
            vec![widened(A), new("U.java", "@p.A(x = \"1\")\nclass U {\n}\n")],
            (Some("U.java"), at(1)),
        ),
        (
            "on a type with an unseen superclass",
            user("@p.A(x = \"1\")\nclass U extends Unseen {\n}"),
            (U, at(3)),
        ),
        (
            "beside another package's annotation on the changing side",
            with(added_there("r/V.java", "package r;\n\n@q.A(x = \"1\")\nclass V {\n}\n")),
            (U, at(4)),
        ),
    ] {
        assert_found(name, &files, &[(want.0, NEW_Y, &want.1)]);
    }
}

#[test]
fn a_dropped_default_is_reported() {
    let a = replaced(A, "\"\";\n", "\"\";\n  int y() default 0;\n");
    let files = [
        edits("p/A.java", &a, " default 0", ""),
        uses("r/U.java", U_BASE, U_USES),
    ];
    let want = "dropped the default of the element `y` of `@A`";
    assert_found("dropped", &files, &[(U, want, &at(4))]);
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "package p;\n\n@interface A {\n}\n\nclass U {\n    int a;\n\n    int b;\n}\n";
    let f = File {
        uses: replaced(one, "int b;", "@p.A int b;"),
        ..edits("X.java", one, "A {\n", "A {\n    int y();\n")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, NEW_Y, &at(10)), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

/// `@q.A` is no use of `p.A`, so it does not make the changing side unclear.
#[test]
fn another_full_name_on_the_changing_side_does_not_hide_a_short_use() {
    let files = [
        widened(A),
        added_there("p/V.java", "package p;\n\n@q.A(x = \"1\")\nclass V {\n}\n"),
        new("p/U.java", "package p;\n\n@A(x = \"1\")\nclass U {\n}\n"),
    ];
    assert_found("@q.A", &files, &[(Some("p/U.java"), NEW_Y, &at(3))]);
}

#[test]
fn a_package_name_that_may_be_a_type_is_not_reported() {
    let p = "package r;\n\nclass p {\n}\n";
    let import = |import: &str| user(&format!("{import}\n\n@p.A(x = \"1\")\nclass U {{\n}}"));
    let deep = File {
        path: "a/b/A.java",
        ..widened(&replaced(A, "package p", "package a.b"))
    };
    no_finding(vec![
        ("a type p", with(same("r/p.java", p))),
        ("a type p of the changing side", with(added_there("r/p.java", p))),
        ("a type p of the using side", with(new("r/p.java", p))),
        (
            "a nested type p",
            user("class U {\n  @p.A(x = \"1\") int i;\n\n  class p {\n  }\n}"),
        ),
        ("a type parameter p", user("class U<p> {\n  @p.A(x = \"1\") int i;\n}")),
        ("an import of p", import("import q.p;")),
        ("a static import of p", import("import static q.Q.p;")),
        ("an import with .*", import("import q.*;")),
        ("a static import with .*", import("import static q.Q.*;")),
        (
            "an unseen superclass",
            user("class U extends Unseen {\n  @p.A(x = \"1\") int i;\n}"),
        ),
        (
            "a type b, for a.b",
            vec![
                deep,
                new("r/U.java", &replaced(U_USES, "@p.A", "@a.b.A")),
                same("r/b.java", "package r;\n\nclass b {\n}\n"),
            ],
        ),
    ]);
}

#[test]
fn a_name_that_may_mean_another_annotation_is_not_reported() {
    let nested = "package p;\n\npublic class Outer {\n  public @interface A {\n    String x() default \"\";\n  }\n}\n";
    let outer = |import: &str, name: &str| {
        let u = format!("package r;\n{import}\n@{name}(x = \"1\")\nclass U {{\n}}\n");
        let outer = File {
            path: "p/Outer.java",
            ..widened(nested)
        };
        vec![outer, new("r/U.java", &u)]
    };
    no_finding(vec![
        (
            "declared twice",
            with(same("q/A.java", &replaced(A, "package p", "package q"))),
        ),
        (
            "the new element has a default",
            vec![
                edits("p/A.java", A, "\"\";\n", "\"\";\n\n  int y() default 0;\n"),
                new("r/U.java", U_USES),
            ],
        ),
        (
            "package-private",
            vec![
                widened(&replaced(A, "public ", "")),
                new("r/U.java", U_USES),
            ],
        ),
        (
            "another source tree",
            vec![
                File {
                    path: "a/src/p/A.java",
                    ..widened(A)
                },
                new("b/src/r/U.java", U_USES),
            ],
        ),
        ("nested", outer("\nimport p.Outer;\n", "Outer.A")),
        ("nested, by its full name", outer("", "p.Outer.A")),
        ("another package", user("@q.A(x = \"1\")\nclass U {\n}")),
        ("a longer package", user("@q.p.A(x = \"1\")\nclass U {\n}")),
    ]);
}

#[test]
fn one_side_only_or_already_broken_is_not_reported() {
    let v = |at: &str| format!("package r;\n\n{at}(x = \"1\")\nclass V {{\n}}\n");
    no_finding(vec![
        (
            "change and use on the same side",
            vec![widened(A), added_there("r/U.java", U_USES)],
        ),
        ("only the use", vec![same("p/A.java", A), new("r/U.java", U_USES)]),
        (
            "the use is in base",
            vec![
                widened(A),
                uses("r/U.java", U_USES, &format!("{U_USES}// @p.A\n")),
            ],
        ),
        (
            "the changing side has a use",
            with(added_there("r/V.java", &v("@p.A"))),
        ),
        (
            "the changing side has a use with spaces",
            with(added_there("r/V.java", &v("@p . A"))),
        ),
        ("a use left from base", with(same("r/V.java", &v("@p.A")))),
        (
            "the use sets the element",
            user("@p.A(x = \"1\", y = 1)\nclass U {\n}"),
        ),
        (
            "the use sets an unknown element",
            user("@p.A(z = 1)\nclass U {\n}"),
        ),
        ("only a comment", user("// @p.A(x = \"1\")\nclass U {\n}")),
    ]);
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = [widened(A), uses("r/U.java", U_BASE, U_USES)];
    let fixed = replaced(U_USES, "\"1\"", "\"1\", y = 1");
    let defaulted = replaced(A_CHANGED, "y()", "y() default 0");
    for (side, ..) in SIDES {
        for texts in [
            [A.to_string(), U_USES.into()],
            [A_CHANGED.into(), fixed.clone()],
            [A_CHANGED.into(), U_BASE.into()],
            [defaulted.clone(), U_USES.into()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}

/// A type `p` in a file that can't be read hides the package.
#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "class p {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = with(same("r/p.java", opaque));
    let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
        assert_eq!(findings(&files, &clean, side), []);
    }
}
