//! A Java annotation that one side gives an element without a default, and a
//! use without the element that the other side adds (bead yonk-1lp83.107).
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
const A: &str = "package p;\n\npublic @interface A {\n  String name();\n}\n";
const EMPTY: &str = "package p;\n\nclass U {\n}\n";
const USE: &str = "package p;\n\n@A(name = \"x\")\nclass U {\n}\n";

/// An `A` that requires nothing.
const NONE: &str = "package p;\n\npublic @interface A {\n}\n";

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

/// `A`, with a new required `max`.
fn widened(a: &str) -> File {
    edits("p/A.java", a, "A {\n", "A {\n  int max();\n")
}

/// `A`, and a new `U` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        widened(A),
        new("p/U.java", &format!("package p;\n\n{text}\n")),
    ]
}

/// `A`, and a new `U` with `member` as line 4.
fn member(member: &str) -> Vec<File> {
    user(&format!("class U {{\n    {member}\n}}"))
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

const U: Option<&str> = Some("p/U.java");
const NEW_MAX: &str = "added the element `max` without a default to `@A`";

fn at(line: usize) -> String {
    format!("a use of `@A` without it at line {line}")
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported() {
    let files = [
        edits("p/A.java", A, "name();\n", "name();\n  int max();\n"),
        uses("p/U.java", EMPTY, USE),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours added the element `max` without a default to `@A`, but theirs added a use of `@A` without it at line 3",
        ),
        (
            MergeSide::Theirs,
            "theirs added the element `max` without a default to `@A`, but ours added a use of `@A` without it at line 3",
        ),
    ] {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::MissingField,
            symbol: "A".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn a_dropped_default_is_reported() {
    let a = replaced(A, "name();\n", "name();\n  int max() default 0;\n");
    let dropped = edits("p/A.java", &a, " default 0", "");
    let want = "dropped the default of the element `max` of `@A`";
    assert_found(
        "dropped",
        &[dropped.clone(), new("p/U.java", USE)],
        &[(U, want, &at(3))],
    );
    // The changing side set `max` in the use there was.
    let both = File {
        path: "p/U.java",
        base: "package p;\n\n@A(name = \"x\")\nclass U {\n}\n\nclass V {\n}\n".into(),
        changes: "package p;\n\n@A(name = \"x\", max = 1)\nclass U {\n}\n\nclass V {\n}\n".into(),
        uses: "package p;\n\n@A(name = \"x\")\nclass U {\n}\n\n@A(name = \"y\")\nclass V {\n}\n".into(),
    };
    assert_found("fixed its own", &[dropped, both], &[(U, want, &at(7))]);
}

#[test]
fn every_form_of_a_use_is_read() {
    let value = replaced(A, "name", "value");
    let array = replaced(A, "String name", "String[] value");
    for (name, a, u) in [
        ("marker", NONE, "@A"),
        ("no elements", NONE, "@A()"),
        ("comment", NONE, "@A(/* max = 1 */)"),
        ("value", &*value, "@A(\"x\")"),
        ("named value", &value, "@A(value = \"x\")"),
        ("array", &array, "@A({\"x\", \"y\"})"),
    ] {
        let u = format!("package p;\n\n{u}\nclass U {{\n}}\n");
        assert_found(name, &[widened(a), new("p/U.java", &u)], &[(U, NEW_MAX, &at(3))]);
    }
}

#[test]
fn every_place_for_an_annotation_is_read() {
    for (name, files, line) in [
        ("method", member("@A(name = \"x\") void f() {}"), 4),
        ("field", member("@A(name = \"x\") int i;"), 4),
        ("parameter", member("void f(@A(name = \"x\") int i) {}"), 4),
        ("local", member("void f() { @A(name = \"x\") int i; }"), 4),
        ("after other letters", member("String é = \"é\"; @A(name = \"é\") int i;"), 4),
        ("enum constant", user("enum U {\n    @A(name = \"x\") ONE\n}"), 4),
        ("component", user("record U(@A(name = \"x\") int i) {\n}"), 3),
        ("in another annotation", user("@B(@A(name = \"x\"))\nclass U {\n}"), 3),
        (
            "on a type with an unseen superclass",
            user("@A(name = \"x\")\nclass U extends Unseen {\n}"),
            3,
        ),
        (
            "a superclass the merge shows",
            {
                let mut files = user("class U extends M {\n    @A(name = \"x\") int i;\n}");
                files.push(same("p/M.java", "package p;\n\nclass M {\n}\n"));
                files
            },
            4,
        ),
        (
            "beside an import with .*",
            user("import q.*;\n\n@A(name = \"x\")\nclass U {\n}"),
            5,
        ),
    ] {
        assert_found(name, &files, &[(U, NEW_MAX, &at(line))]);
    }
}

#[test]
fn a_use_elsewhere_is_reported() {
    let abroad = replaced(USE, "package p;", "package q;\n\nimport p.A;");
    assert_found(
        "another package",
        &[widened(A), new("q/U.java", &abroad)],
        &[(Some("q/U.java"), NEW_MAX, &at(5))],
    );
    let main = File {
        path: "src/main/java/p/A.java",
        ..widened(A)
    };
    assert_found(
        "test tree",
        &[main, new("src/test/java/p/U.java", USE)],
        &[(Some("src/test/java/p/U.java"), NEW_MAX, &at(3))],
    );
    let two = "@A(name = \"x\") int i;\n    int j;\n    @A(name = \"y\") int k;";
    assert_found(
        "two lines of one file",
        &member(two),
        &[(U, NEW_MAX, "uses of `@A` without it at lines 4, 6")],
    );
    let v = replaced(USE, "class U", "class V");
    assert_found(
        "two files",
        &[widened(A), new("p/U.java", USE), new("p/V.java", &v)],
        &[(U, NEW_MAX, &at(3)), (Some("p/V.java"), NEW_MAX, &at(3))],
    );
}

#[test]
fn each_new_element_is_reported() {
    let a = edits("p/A.java", A, "A {\n", "A {\n  int max();\n  int min();\n");
    let new_min = replaced(NEW_MAX, "max", "min");
    assert_found(
        "two elements",
        &[a, new("p/U.java", USE)],
        &[(U, NEW_MAX, &at(3)), (U, &new_min, &at(3))],
    );
}

/// Another check may report the old name too.
#[test]
fn a_renamed_element_is_reported() {
    let files = [
        edits("p/A.java", A, "name", "title"),
        new("p/U.java", USE),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("renamed", f)).collect();
    for (side, ..) in SIDES {
        let changed = replaced(NEW_MAX, "max", "title");
        let want = finding((U, &changed, &at(3)), side);
        let got = findings(&files, &merged, side);
        assert!(got.contains(&want), "{got:?}");
    }
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class Q {\n    @interface A {\n    }\n\n    int a;\n\n    int b;\n}\n";
    let f = File {
        uses: replaced(one, "int b;", "@A int b;"),
        ..edits("X.java", one, "A {\n", "A {\n        int max();\n")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, NEW_MAX, &at(8)), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

/// Annotations nested this deep overflow the stack of a check that recurses.
#[test]
fn a_deeply_nested_annotation_does_not_overflow() {
    const DEPTH: usize = 5_000;
    let deep = format!("{}@A{} int i;", "@B(".repeat(DEPTH), ")".repeat(DEPTH));
    let files = [
        widened(NONE),
        new("p/U.java", &format!("package p;\n\nclass U {{\n    {deep}\n}}\n")),
    ];
    assert_found("deep", &files, &[(U, NEW_MAX, &at(4))]);
}

#[test]
fn a_name_that_may_mean_another_annotation_is_not_reported() {
    let import = |import: &str| user(&format!("{import}\n\n@A(name = \"x\")\nclass U {{\n}}"));
    let with = |mut files: Vec<File>, f: File| {
        files.push(f);
        files
    };
    let abroad = |import: &str| {
        let u = replaced(USE, "package p;", &format!("package q;\n{import}"));
        new("q/U.java", &u)
    };
    let hidden = replaced(A, "public ", "");
    no_finding(vec![
        ("import", import("import q.A;")),
        ("static import", import("import static q.Q.A;")),
        (
            "declared twice",
            with(user(USE.trim_start_matches("package p;")), same("q/A.java", &replaced(A, "package p", "package q"))),
        ),
        (
            "nested A",
            user("class U {\n    @A(name = \"x\") int i;\n\n    @interface A {\n        String name();\n    }\n}"),
        ),
        ("type parameter", user("class U<A> {\n    @A(name = \"x\") int i;\n}")),
        (
            "member under an unseen superclass",
            user("class U extends Unseen {\n    @A(name = \"x\") int i;\n}"),
        ),
        (
            "member of an anonymous class",
            member("Object o = new Unseen() {\n        @A(name = \"x\") int i;\n    };"),
        ),
        ("qualified", member("@q.A(name = \"x\") int i;")),
        ("another package", vec![widened(A), abroad("")]),
        (
            "another package with only .*",
            vec![widened(A), abroad("\nimport p.*;\n")],
        ),
        (
            "package-private in another package",
            vec![widened(&hidden), abroad("\nimport p.A;\n")],
        ),
        (
            "another source tree",
            vec![
                File { path: "a/src/p/A.java", ..widened(A) },
                new("b/src/p/U.java", USE),
            ],
        ),
    ]);
}

#[test]
fn an_element_that_is_not_newly_required_is_not_reported() {
    let u = || new("p/U.java", USE);
    let a = widened(A);
    no_finding(vec![
        (
            "a default",
            vec![edits("p/A.java", A, "A {\n", "A {\n  int max() default 0;\n"), u()],
        ),
        (
            "a default, beside a class with a method like it",
            vec![
                edits(
                    "p/A.java",
                    A,
                    "A {\n",
                    "A {\n  int max() default 0;\n  interface I { int max(); }\n",
                ),
                u(),
            ],
        ),
        (
            "both sides added it",
            vec![File { uses: a.changes.clone(), ..a.clone() }, u()],
        ),
        ("the use sets it", user("@A(name = \"x\", max = 1)\nclass U {\n}")),
        ("only a comment", user("// @A(name = \"x\")\nclass U {\n}")),
    ]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let v = replaced(USE, "class U", "class V");
    let added = |path, text: &str| File {
        changes: text.into(),
        ..same(path, "")
    };
    no_finding(vec![
        (
            "change and use on the same side",
            vec![widened(A), added("p/U.java", USE)],
        ),
        (
            "the use is in base",
            vec![
                widened(A),
                uses("p/U.java", USE, &format!("{USE}// @A\n")),
            ],
        ),
        (
            "the changing side left a use",
            vec![widened(A), same("p/V.java", &v), new("p/U.java", USE)],
        ),
        (
            "the changing side added one",
            vec![widened(A), added("p/V.java", &v), new("p/U.java", USE)],
        ),
        ("the use lacks another element", user("@A\nclass U {\n}")),
        (
            "the use sets an unknown element",
            user("@A(name = \"x\", other = 1)\nclass U {\n}"),
        ),
    ]);
}

#[test]
fn a_list_that_can_not_be_read_is_not_reported() {
    let twice = replaced(A, "name();\n", "name();\n  String name();\n");
    no_finding(vec![
        (
            "an element set twice",
            user("@A(name = \"x\", name = \"y\")\nclass U {\n}"),
        ),
        (
            "an element declared twice",
            vec![widened(&twice), new("p/U.java", USE)],
        ),
    ]);
    // These don't parse, so they can't go through `assert_found`.
    for list in ["name = ", "name = \"x\",, ", "\"x\", name = \"y\"", "name \"x\""] {
        let u = replaced(USE, "name = \"x\"", list);
        let files = [widened(A), new("p/U.java", &u)];
        let merged: Vec<String> = files.iter().map(|f| merged(list, f)).collect();
        for (side, ..) in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{list}");
        }
    }
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "package p;\n\nclass X {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = [
        widened(A),
        new("p/U.java", USE),
        same("p/X.java", opaque),
    ];
    let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
        assert_eq!(findings(&files, &clean, side), []);
    }
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = [widened(A), new("p/U.java", USE)];
    let fixed = replaced(USE, "\"x\"", "\"x\", max = 1");
    let defaulted = replaced(&files[0].changes, "max()", "max() default 0");
    for (side, ..) in SIDES {
        for texts in [
            [A.to_string(), USE.into()],
            [files[0].changes.clone(), fixed.clone()],
            [defaulted.clone(), USE.into()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
