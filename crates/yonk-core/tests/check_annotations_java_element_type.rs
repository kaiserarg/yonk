//! A Java annotation element that one side gives another type, and a use with a
//! literal of the old type that the other side adds (bead yonk-1lp83.364).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
        symbol: "K".into(),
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

/// The files of the bead's case.
const K: &str = "package p;\n\n@interface K { int x(); }\n";
const EMPTY: &str = "package p;\n\nclass U {}\n";
const USE: &str = "package p;\n\n@K(x = 1)\nclass U {}\n";

const U: Option<&str> = Some("p/U.java");
const TO_STRING: &str = "changed the type of the element `x` of `@K` from `int` to `String`";

fn at(line: usize) -> String {
    format!("a use of `@K` with a value of the old type at line {line}")
}

/// `K`, whose element is `old` in base and `new` on the changing side.
fn retyped(old: &str, new: &str) -> File {
    let k = replaced(K, "int x()", old);
    edits("p/K.java", &k, old, new)
}

/// `K` with an `x` that turns from `int` to `String`.
fn to_string() -> File {
    retyped("int x()", "String x()")
}

/// `U`, which gets `annotation` in line 3.
fn used(annotation: &str) -> File {
    uses("p/U.java", EMPTY, &replaced(USE, "@K(x = 1)", annotation))
}

/// `to_string`, and a new `U` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        to_string(),
        new("p/U.java", &format!("package p;\n\n{text}\n")),
    ]
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported() {
    let files = [
        File {
            path: "p/K.java",
            base: "package p;\n\n@interface K { int x(); }\n".into(),
            changes: "package p;\n\n@interface K { String x(); }\n".into(),
            uses: "package p;\n\n@interface K { int x(); }\n".into(),
        },
        uses("p/U.java", EMPTY, USE),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed the type of the element `x` of `@K` from `int` to `String`, but theirs added a use of `@K` with a value of the old type at line 3",
        ),
        (
            MergeSide::Theirs,
            "theirs changed the type of the element `x` of `@K` from `int` to `String`, but ours added a use of `@K` with a value of the old type at line 3",
        ),
    ] {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::MissingField,
            symbol: "K".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn a_literal_only_the_old_type_takes_is_reported() {
    for (old, new, value) in [
        ("int", "String", "1"),
        ("int", "String", "-1"),
        ("int", "String", "(1)"),
        ("int", "String", "0x1F"),
        ("int", "String", "'a'"),
        ("int", "java.lang.String", "1"),
        ("int", "boolean", "1"),
        ("long", "int", "1L"),
        ("long", "String", "1"),
        ("boolean", "String", "true"),
        ("boolean", "int", "(false)"),
        ("String", "int", "\"a\""),
        ("java.lang.String", "long", "\"a\""),
    ] {
        let name = format!("{old} to {new}: {value}");
        let short = |ty: &str| ty.trim_start_matches("java.lang.").to_string();
        let changed = format!(
            "changed the type of the element `x` of `@K` from `{}` to `{}`",
            short(old),
            short(new)
        );
        let k = retyped(&format!("{old} x()"), &format!("{new} x()"));
        let files = [k, used(&format!("@K(x = {value})"))];
        assert_found(&name, &files, &[(U, &changed, &at(3))]);
    }
}

#[test]
fn every_form_of_a_use_is_read() {
    let value = replaced(TO_STRING, "`x`", "`value`");
    let of_value = || retyped("int value()", "String value()");
    let defaults = || retyped("int x() default 0", "String x() default \"\"");
    let two = retyped("int x(); int y()", "String x(); int y()");
    let nested = "package p;\n\nclass O {\n    @interface K { int x(); }\n}\n";
    for (name, k, u, want) in [
        ("lone value", of_value(), "@K(1)", &*value),
        ("named value", of_value(), "@K(value = 1)", &value),
        ("defaults", defaults(), "@K(x = 1)", TO_STRING),
        ("two elements", two, "@K(y = 1, x = 1)", TO_STRING),
        ("full name", to_string(), "@p.K(x = 1)", TO_STRING),
        (
            "nested",
            edits("p/O.java", nested, "int x()", "String x()"),
            "@O.K(x = 1)",
            TO_STRING,
        ),
    ] {
        assert_found(name, &[k, used(u)], &[(U, want, &at(3))]);
    }
}

#[test]
fn two_uses_in_one_file_are_one_finding() {
    assert_found(
        "two uses",
        &user("class U {\n    @K(x = 1) int i;\n    int j;\n    @K(x = 2) int k;\n}"),
        &[(
            U,
            TO_STRING,
            "uses of `@K` with values of the old type at lines 4, 6",
        )],
    );
}

#[test]
fn a_use_the_changing_side_fixed_does_not_hide_a_new_one() {
    let base = "package p;\n\n@K(x = 1)\nclass U {\n}\n\nclass V {\n}\n";
    let both = File {
        path: "p/U.java",
        base: base.into(),
        changes: replaced(base, "x = 1", "x = \"a\""),
        uses: replaced(base, "class V", "@K(x = 2)\nclass V"),
    };
    assert_found("fixed", &[to_string(), both], &[(U, TO_STRING, &at(7))]);
}

#[test]
fn a_type_that_still_takes_the_value_is_not_reported() {
    let case = |old: &str, new: &str, u: &str| vec![retyped(old, new), used(u)];
    no_finding(vec![
        ("int to long", case("int x()", "long x()", "@K(x = 1)")),
        ("long to int", case("long x()", "int x()", "@K(x = 1)")),
        ("to an array", case("int x()", "int[] x()", "@K(x = 1)")),
        ("from an array", case("int[] x()", "int x()", "@K(x = 1)")),
        ("array to String", case("int[] x()", "String x()", "@K(x = 1)")),
        ("String to array", case("String x()", "int[] x()", "@K(x = \"a\")")),
        ("dimensions", case("int x()", "int x()[]", "@K(x = 1)")),
        (
            "String with dimensions",
            case("int x()", "String x()[]", "@K(x = 1)"),
        ),
        (
            "a use of another element",
            case("int x() default 0; int y()", "String x() default \"\"; int y()", "@K(y = 1)"),
        ),
        (
            "a use that already fits",
            case("long x()", "int x()", "@K(x = 'a')"),
        ),
    ]);
}

#[test]
fn a_constant_or_an_expression_is_not_reported() {
    let u = "package p;\n\nclass U {\n    static final int C = 1;\n}\n";
    let with = |value: &str| {
        let text = replaced(u, "class U", &format!("@K(x = {value})\nclass U"));
        vec![to_string(), uses("p/U.java", u, &text)]
    };
    no_finding(vec![
        ("constant", with("C")),
        ("qualified constant", with("U.C")),
        ("sum", with("1 + 2")),
        ("cast", with("(int) 1")),
        ("complement", with("~1")),
        ("conditional", with("true ? 1 : 2")),
    ]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let v = replaced(USE, "class U", "class V");
    let added = |path, text: &str| File {
        changes: text.into(),
        ..same(path, "")
    };
    let mixed = retyped("int x(); String y()", "String x(); String y()");
    no_finding(vec![
        (
            "change and use on the same side",
            vec![to_string(), added("p/U.java", USE)],
        ),
        (
            "the use is in base",
            vec![
                to_string(),
                uses("p/U.java", USE, &format!("{USE}// @K\n")),
            ],
        ),
        (
            "the changing side left a use",
            vec![to_string(), same("p/V.java", &v), new("p/U.java", USE)],
        ),
        (
            "the changing side added one",
            vec![to_string(), added("p/V.java", &v), new("p/U.java", USE)],
        ),
        ("already a string", vec![to_string(), used("@K(x = \"a\")")]),
        ("null", vec![to_string(), used("@K(x = null)")]),
        ("a double", vec![to_string(), used("@K(x = 1.0)")]),
        ("a long", vec![to_string(), used("@K(x = 1L)")]),
        (
            "an unknown element",
            vec![to_string(), used("@K(x = 1, other = 1)")],
        ),
        (
            "another element is missing",
            vec![mixed.clone(), used("@K(x = 1)")],
        ),
        (
            "another element is wrong",
            vec![mixed, used("@K(x = 1, y = 1)")],
        ),
    ]);
}

#[test]
fn an_unclear_name_is_not_reported() {
    let with = |mut files: Vec<File>, f: File| {
        files.push(f);
        files
    };
    no_finding(vec![
        ("import", user("import q.K;\n\n@K(x = 1)\nclass U {}")),
        (
            "declared twice",
            with(
                user("@K(x = 1)\nclass U {}"),
                same("q/K.java", &replaced(K, "package p", "package q")),
            ),
        ),
        (
            "member under an unseen superclass",
            user("class U extends Unseen {\n    @K(x = 1) int i;\n}"),
        ),
    ]);
}

#[test]
fn a_type_both_sides_changed_is_not_reported() {
    let k = to_string();
    let both = File {
        uses: k.changes.clone(),
        ..k
    };
    no_finding(vec![("both", vec![both, used("@K(x = 1)")])]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "package p;\n\nclass X {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = [to_string(), new("p/U.java", USE), same("p/X.java", opaque)];
    let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
        assert_eq!(findings(&files, &clean, side), []);
    }
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = [to_string(), new("p/U.java", USE)];
    let fixed = replaced(USE, "x = 1", "x = \"1\"");
    for (side, ..) in SIDES {
        for texts in [
            [K.to_string(), USE.into()],
            [files[0].changes.clone(), fixed.clone()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
