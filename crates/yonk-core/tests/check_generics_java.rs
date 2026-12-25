//! A Java class, interface or record that one side gives another type
//! parameter, and a use with the old number of type arguments that the other
//! side adds (bead yonk-1lp83.101).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the type
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    uses: String,
}

/// The files of the bead's case.
const K: &str = "package p;\n\nclass K<T> {\n}\n";
const EMPTY: &str = "package p;\n\nclass U {\n}\n";
const USE: &str = "package p;\n\nclass U {\n    K<String> k;\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that changes the type changes.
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

/// `K<T>` becomes `K<T, V>`.
fn widened(k: &str) -> File {
    edits("p/K.java", k, "K<T>", "K<T, V>")
}

/// `K`, and a new `U` with `member` as line 4.
fn member(member: &str) -> Vec<File> {
    let u = replaced(USE, "K<String> k;", member);
    vec![widened(K), new("p/U.java", &u)]
}

/// `K`, and a new `U` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        widened(K),
        new("p/U.java", &format!("package p;\n\n{text}\n")),
    ]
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

/// The texts of ours and theirs when `side` changes the type.
fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.changes, &f.uses),
        MergeSide::Theirs => (&f.uses, &f.changes),
    }
}

/// Every finding, of any kind, when `side` changes the type.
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

/// What one finding says: its path, how the type changed, and what the other
/// side added.
type Want<'a> = (Option<&'a str>, &'a str, &'a str);

fn finding((path, changed, added): Want, side: MergeSide) -> Finding {
    let (_, c, a) = SIDES[usize::from(side == MergeSide::Theirs)];
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "K".into(),
        side: Some(side),
        message: format!("{c} changed {changed}, but {a} added {added}"),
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
        assert_eq!(got, want, "{name} ({side:?} changed the type)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const U: Option<&str> = Some("p/U.java");
const TO_TWO: &str = "`K` from 1 type parameter to 2";

fn at(line: usize) -> String {
    format!("a use with 1 type argument at line {line}")
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported() {
    let files = [
        edits("src/main/java/p/K.java", K, "K<T>", "K<T, V>"),
        uses("src/main/java/p/U.java", EMPTY, USE),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed `K` from 1 type parameter to 2, but theirs added a use with 1 type argument at line 4",
        ),
        (
            MergeSide::Theirs,
            "theirs changed `K` from 1 type parameter to 2, but ours added a use with 1 type argument at line 4",
        ),
    ] {
        let want = Finding {
            path: Some("src/main/java/p/U.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "K".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn every_place_for_a_type_is_read() {
    for (name, files, line) in [
        ("extends", user("class U extends K<String> {\n}"), 3),
        (
            "extends, beside an unseen interface",
            user("class U extends K<String> implements Runnable {\n}"),
            3,
        ),
        ("bound", user("class U<X extends K<String>> {\n}"), 3),
        ("component", user("record U(K<String> k) {\n}"), 3),
        ("new", member("Object o = new K<String>();"), 4),
        (
            "anonymous class",
            member("Object o = new K<String>() {\n    };"),
            4,
        ),
        ("argument", member("List<K<String>> k;"), 4),
        ("nested argument", member("K<Map<String, Integer>> k;"), 4),
        ("wildcard", member("K<? extends Number> k;"), 4),
        ("comment", member("K<String /* , a */> k;"), 4),
        ("parameter", member("void f(K<String> k) {}"), 4),
        ("after other letters", member("String é = \"é\"; K<String> k;"), 4),
        ("argument of a member", member("Object o = q.new I<K<String>>();"), 4),
        (
            "a supertype the merge shows",
            {
                let mut files = user("class U extends M {\n    K<String> k;\n}");
                files.push(same("p/M.java", "package p;\n\nclass M {\n}\n"));
                files
            },
            4,
        ),
    ] {
        assert_found(name, &files, &[(U, TO_TWO, &at(line))]);
    }
}

#[test]
fn every_kind_of_generic_type_is_followed() {
    let interface = replaced(K, "class", "interface");
    let record = replaced(K, "class K<T>", "record K<T>(T t)");
    let two = replaced(K, "<T>", "<T, V>");
    let bounded = replaced(K, "<T>", "<T extends Comparable<T>>");
    let use_two = replaced(USE, "<String>", "<String, String>");
    for (name, k, u, want) in [
        ("interface", widened(&interface), USE, (U, TO_TWO, &*at(4))),
        ("record", widened(&record), USE, (U, TO_TWO, &at(4))),
        (
            "bounded",
            edits("p/K.java", &bounded, "<T>>", "<T>, V>"),
            USE,
            (U, TO_TWO, &at(4)),
        ),
        (
            "two to three",
            edits("p/K.java", &two, "V>", "V, W>"),
            &use_two,
            (
                U,
                "`K` from 2 type parameters to 3",
                "a use with 2 type arguments at line 4",
            ),
        ),
    ] {
        assert_found(name, &[k, new("p/U.java", u)], &[want]);
    }
}

#[test]
fn a_use_elsewhere_is_reported() {
    let public = replaced(K, "class", "public class");
    let abroad = replaced(USE, "package p;", "package q;\n\nimport p.K;");
    assert_found(
        "another package",
        &[widened(&public), new("q/U.java", &abroad)],
        &[(Some("q/U.java"), TO_TWO, &at(6))],
    );
    assert_found(
        "test tree",
        &[
            edits("src/main/java/p/K.java", K, "K<T>", "K<T, V>"),
            new("src/test/java/p/U.java", USE),
        ],
        &[(Some("src/test/java/p/U.java"), TO_TWO, &at(4))],
    );
    let two = "K<String> k;\n    int i;\n    K<K<String>> l;";
    assert_found(
        "two lines of one file",
        &member(two),
        &[(U, TO_TWO, "uses with 1 type argument at lines 4, 6")],
    );
    let mut files = member("K<String> k;");
    files.push(new("p/V.java", &replaced(USE, "class U", "class V")));
    assert_found(
        "two files",
        &files,
        &[(U, TO_TWO, &at(4)), (Some("p/V.java"), TO_TWO, &at(4))],
    );
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class Q {\n    static class K<T> {\n    }\n\n    int a;\n\n    int b;\n}\n";
    let f = File {
        uses: replaced(one, "int b;", "K<String> b;"),
        ..edits("X.java", one, "K<T>", "K<T, V>")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, "`Q.K` from 1 type parameter to 2", &at(7)), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

/// A type nested this deep overflows the stack of a check that recurses.
#[test]
fn a_deeply_nested_type_does_not_overflow() {
    const DEPTH: usize = 20_000;
    let deep = format!("{}String{} k;", "K<".repeat(DEPTH), ">".repeat(DEPTH));
    assert_found("deep", &member(&deep), &[(U, TO_TWO, &at(4))]);
}

#[test]
fn the_raw_type_and_the_diamond_are_not_reported() {
    no_finding(vec![
        ("raw", member("K k;")),
        ("raw new", member("Object o = new K();")),
        ("raw argument", member("List<K> k;")),
        ("raw superclass", user("class U extends K {\n}")),
        ("diamond", member("K k = new K<>();")),
        ("diamond of a var", member("void f() { var k = new K<>(); }")),
    ]);
}

#[test]
fn a_name_that_may_mean_another_type_is_not_reported() {
    let other = "package q;\n\npublic class K<T> {\n}\n";
    let import = |import: &str| {
        let u = replaced(USE, "package p;", &format!("package p;\n\n{import}"));
        vec![widened(K), new("p/U.java", &u)]
    };
    let with = |mut files: Vec<File>, f: File| {
        files.push(f);
        files
    };
    no_finding(vec![
        ("import", import("import q.K;")),
        ("static import", import("import static q.Q.K;")),
        (
            "second K in the merge",
            with(import("import q.K;"), same("q/K.java", other)),
        ),
        (
            "nested K",
            user("class U {\n    K<String> k;\n\n    static class K<T> {\n    }\n}"),
        ),
        ("type parameter", user("class U<K> {\n    K<String> k;\n}")),
        (
            "unseen superclass",
            user("class U extends Unseen {\n    K<String> k;\n}"),
        ),
        (
            "unseen superclass further out",
            user("class Q extends Unseen {\n    class U extends K<String> {\n    }\n}"),
        ),
        (
            "unseen superclass of an anonymous class",
            member("Object o = new Unseen() {\n        K<String> k;\n    };"),
        ),
        (
            "component of a record with an unseen interface",
            user("record U(K<String> k) implements Unseen {\n}"),
        ),
        (
            "member of the type of an object",
            member("Object o = q.new K<String>();"),
        ),
        ("qualified", member("q.K<String> k;")),
        (
            "another package without an import",
            vec![
                widened(&replaced(K, "class", "public class")),
                new("q/U.java", &replaced(USE, "package p", "package q")),
            ],
        ),
        (
            "another source tree",
            vec![
                edits("a/src/p/K.java", K, "K<T>", "K<T, V>"),
                new("b/src/p/U.java", USE),
            ],
        ),
    ]);
}

#[test]
fn a_type_that_did_not_gain_a_parameter_is_not_reported() {
    let u = || new("p/U.java", USE);
    let k = widened(K);
    let plain = replaced(K, "<T>", "");
    no_finding(vec![
        (
            "a bound",
            vec![edits("p/K.java", K, "<T>", "<T extends Object>"), u()],
        ),
        (
            "another name",
            vec![edits("p/K.java", K, "<T>", "<X>"), u()],
        ),
        (
            "both sides added it",
            vec![
                File {
                    uses: k.changes.clone(),
                    ..k.clone()
                },
                u(),
            ],
        ),
        (
            "not generic before",
            vec![edits("p/K.java", &plain, "K", "K<T>"), u()],
        ),
        ("new number of arguments", member("K<String, String> k;")),
        ("only a comment", member("// K<String> k;")),
    ]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let empty = same("p/P.java", "package p;\n\nclass P {\n}\n");
    let left = replaced(USE, "class U", "class V");
    let abroad = replaced(USE, "package p;", "package q;\n\nimport p.K;");
    no_finding(vec![
        (
            "the changing side left a use",
            vec![widened(K), same("p/V.java", &left), new("p/U.java", USE)],
        ),
        (
            "the changing side added one",
            vec![
                widened(K),
                File {
                    changes: left.clone(),
                    ..same("p/V.java", "")
                },
                new("p/U.java", USE),
            ],
        ),
        (
            "the use is in base",
            vec![
                widened(K),
                same("p/U.java", USE),
                File {
                    uses: format!("{}// K\n", empty.base),
                    ..empty
                },
            ],
        ),
        ("a number that never fit", member("K<A, B, C> k;")),
        (
            "package-private in another package",
            vec![widened(K), new("q/U.java", &abroad)],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "package p;\n\nclass X {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = [
        widened(K),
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
    let files = [widened(K), new("p/U.java", USE)];
    let fixed = replaced(USE, "<String>", "<String, String>");
    for (side, ..) in SIDES {
        for texts in [
            [K.to_string(), USE.into()],
            [files[0].changes.clone(), fixed.clone()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
