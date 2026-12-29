//! A nested Java annotation that one side gives an element without a default,
//! and a use through the type around it (`@O.A`) without the element that the
//! other side adds (bead yonk-1lp83.290).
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
const O: &str = "package p;

class O {
    @interface A {
        String name();
    }
}
";
const O_CHANGED: &str = "package p;

class O {
    @interface A {
        String name();
        int max();
    }
}
";
const MAIN_BASE: &str = "package p;

class Main {
    static int z() {
        return 0;
    }
}
";
const MAIN_USES: &str = "package p;

class Main {
    @O.A(name = \"x\")
    static int z() {
        return 0;
    }
}
";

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

/// `o`, a version of `O`, with a new required `max`.
fn widened(o: &str) -> File {
    edits("p/O.java", o, "name();\n", "name();\n        int max();\n")
}

/// The changed `O`, and a new `p/Main.java` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        widened(O),
        new("p/Main.java", &format!("package p;\n\n{text}\n")),
    ]
}

/// The bead's files.
fn bead() -> Vec<File> {
    vec![widened(O), uses("p/Main.java", MAIN_BASE, MAIN_USES)]
}

/// The bead's case, and one more file.
fn with(file: File) -> Vec<File> {
    let mut files = bead();
    files.push(file);
    files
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

const MAIN: Option<&str> = Some("p/Main.java");
const NEW_MAX: &str = "added the element `max` without a default to `@A`";

fn at(line: usize) -> String {
    format!("a use of `@A` without it at line {line}")
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_case_of_the_bead_is_reported() {
    let files = [
        File {
            path: "p/O.java",
            base: O.into(),
            changes: O_CHANGED.into(),
            uses: O.into(),
        },
        uses("p/Main.java", MAIN_BASE, MAIN_USES),
    ];
    assert_found("java-annotation-nested", &files, &[(MAIN, NEW_MAX, &at(4))]);
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours added the element `max` without a default to `@A`, but theirs added a use of `@A` without it at line 4",
        ),
        (
            MergeSide::Theirs,
            "theirs added the element `max` without a default to `@A`, but ours added a use of `@A` without it at line 4",
        ),
    ] {
        let want = Finding {
            path: Some("p/Main.java".into()),
            kind: FindingKind::MissingField,
            symbol: "A".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn other_uses_through_the_outer_type_are_reported() {
    let empty = "package p;\n\nclass O {\n    @interface A {\n    }\n}\n";
    let marker = vec![
        edits("p/O.java", empty, "A {\n", "A {\n        int max();\n"),
        new("p/Main.java", "package p;\n\n@O.A\nclass Main {\n}\n"),
    ];
    let interface = vec![
        widened(&replaced(O, "class O", "interface O")),
        uses("p/Main.java", MAIN_BASE, MAIN_USES),
    ];
    for (name, files, line) in [
        ("a marker", marker, 3),
        ("in an interface", interface, 4),
        (
            "on a class with an unseen superclass",
            user("@O.A(name = \"x\")\nclass Main extends Unseen {\n}"),
            3,
        ),
        (
            "beside an import of the outer type",
            user("import p.O;\n\n@O.A(name = \"x\")\nclass Main {\n}"),
            5,
        ),
    ] {
        assert_found(name, &files, &[(MAIN, NEW_MAX, &at(line))]);
    }
}

#[test]
fn a_dropped_default_is_reported() {
    let o = replaced(O_CHANGED, "max()", "max() default 0");
    let files = [
        edits("p/O.java", &o, " default 0", ""),
        uses("p/Main.java", MAIN_BASE, MAIN_USES),
    ];
    let want = "dropped the default of the element `max` of `@A`";
    assert_found("dropped", &files, &[(MAIN, want, &at(4))]);
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = format!("{O}\nclass Main {{\n    int a;\n\n    int b;\n}}\n");
    let f = File {
        uses: replaced(&one, "int b;", "@O.A(name = \"x\") int b;"),
        ..widened(&one)
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, NEW_MAX, &at(13)), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

#[test]
fn an_outer_name_that_may_mean_something_else_is_not_reported() {
    let package = "package O;\n\nclass B {\n}\n";
    let second = "package q;\n\nclass O {\n}\n";
    let imported = "import q.O;\n\n@O.A(name = \"x\")\nclass Main {\n}";
    let mut both = user(imported);
    both.push(same("q/O.java", "package q;\n\npublic class O {\n}\n"));
    no_finding(vec![
        ("a package O", with(same("O/B.java", package))),
        (
            "a package q.O",
            with(same("q/O/B.java", &replaced(package, "O;", "q.O;"))),
        ),
        ("a package O of the using side", with(new("O/B.java", package))),
        (
            "a type parameter of the class",
            user("class Main<O> {\n    @O.A(name = \"x\") int i;\n}"),
        ),
        (
            "a type parameter of a method",
            user("class Main {\n    @O.A(name = \"x\") <O> void f() {\n    }\n}"),
        ),
        ("an import of an unseen O", user(imported)),
        ("an import of another O", both),
        ("a second O", with(same("q/O.java", second))),
        (
            "a second O of the changing side",
            with(added_there("q/O.java", second)),
        ),
        ("a second O of the using side", with(new("q/O.java", second))),
        (
            "a second O, nested",
            user("class Main {\n    @O.A(name = \"x\") int i;\n\n    class O {\n    }\n}"),
        ),
        (
            "an O that may be inherited",
            user("class Main extends Unseen {\n    @O.A(name = \"x\") int i;\n}"),
        ),
    ]);
}

#[test]
fn an_unclear_annotation_is_not_reported() {
    let main = || uses("p/Main.java", MAIN_BASE, MAIN_USES);
    let public = O
        .replace("class O", "public class O")
        .replace("@interface", "public @interface");
    let from_r = "package r;\n\nimport p.O;\n\n@O.A(name = \"x\")\nclass Main {\n}\n";
    no_finding(vec![
        (
            "the new element has a default",
            vec![
                edits(
                    "p/O.java",
                    O,
                    "name();\n",
                    "name();\n        int max() default 0;\n",
                ),
                main(),
            ],
        ),
        (
            "private",
            vec![
                widened(&replaced(O, "@interface", "private @interface")),
                main(),
            ],
        ),
        (
            "from another package",
            vec![widened(&public), new("r/Main.java", from_r)],
        ),
        (
            "by its full name",
            user("@p.O.A(name = \"x\")\nclass Main {\n}"),
        ),
        (
            "A declared twice",
            with(same("p/Q.java", "package p;\n\nclass Q {\n    @interface A {\n    }\n}\n")),
        ),
        (
            "A not directly in O",
            user("class Main {\n    @Main.A(name = \"x\") int i;\n}"),
        ),
    ]);
}

#[test]
fn one_side_only_or_already_broken_is_not_reported() {
    let v = |name: &str| format!("package p;\n\n@{name}(name = \"x\")\nclass V {{\n}}\n");
    let mut inherited = with(added_there("p/V.java", &v("P.A")));
    inherited.push(same("p/P.java", "package p;\n\nclass P extends O {\n}\n"));
    no_finding(vec![
        (
            "change and use on the same side",
            vec![widened(O), added_there("p/Main.java", MAIN_USES)],
        ),
        (
            "only the use",
            vec![
                same("p/O.java", O),
                uses("p/Main.java", MAIN_BASE, MAIN_USES),
            ],
        ),
        (
            "only the change",
            vec![widened(O), same("p/Main.java", MAIN_BASE)],
        ),
        (
            "the use is in base",
            vec![
                widened(O),
                uses("p/Main.java", MAIN_USES, &format!("{MAIN_USES}// @O.A\n")),
            ],
        ),
        (
            "the changing side has a use",
            with(added_there("p/V.java", &v("O.A"))),
        ),
        ("the changing side has a use of an inherited A", inherited),
        (
            "the use lacks an old element",
            user("@O.A\nclass Main {\n}"),
        ),
        (
            "the use sets an unknown element",
            user("@O.A(name = \"x\", min = 1)\nclass Main {\n}"),
        ),
        (
            "the use sets the element",
            user("@O.A(name = \"x\", max = 1)\nclass Main {\n}"),
        ),
        (
            "only a comment",
            user("// @O.A(name = \"x\")\nclass Main {\n}"),
        ),
    ]);
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = bead();
    let fixed = replaced(MAIN_USES, "\"x\"", "\"x\", max = 1");
    let defaulted = replaced(O_CHANGED, "max()", "max() default 0");
    for (side, ..) in SIDES {
        for texts in [
            [O.to_string(), MAIN_USES.into()],
            [O_CHANGED.into(), fixed.clone()],
            [O_CHANGED.into(), MAIN_BASE.into()],
            [defaulted.clone(), MAIN_USES.into()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}

/// A second `O` in a file that can't be read.
#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "class O {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = with(same("p/X.java", opaque));
    let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
        assert_eq!(findings(&files, &clean, side), []);
    }
}
