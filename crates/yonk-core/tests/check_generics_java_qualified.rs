//! A Java class that gets another number of type parameters on one side, and a
//! use by its full name (`p.K<String>`) with the old number of type arguments
//! that the other side adds (bead yonk-1lp83.291). `check_generics_java.rs` and
//! `check_generics_java_removed.rs` have the uses by simple name.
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

const K: &str = "package p;\n\nclass K<T> {\n}\n";
const USE: &str = "package p;\n\nclass U {\n    p.K<String> k;\n}\n";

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

/// A file only the side that changes the type adds.
fn added_there(path: &'static str, text: &str) -> File {
    File {
        changes: text.into(),
        ..same(path, "")
    }
}

/// `K<T>` becomes `K<T, V>`.
fn widened(path: &'static str, k: &str) -> File {
    edits(path, k, "K<T>", "K<T, V>")
}

/// `K`, and a new `U` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        widened("p/K.java", K),
        new("p/U.java", &format!("package p;\n\n{text}\n")),
    ]
}

/// `K`, and a new `U` with `member` as line 4.
fn member(member: &str) -> Vec<File> {
    user(&format!("class U {{\n    {member}\n}}"))
}

/// `K`, a `U` that uses it, and one more file.
fn with(file: File) -> Vec<File> {
    vec![widened("p/K.java", K), new("p/U.java", USE), file]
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
fn the_case_of_the_bead_is_reported() {
    let main = "package p;\n\nclass Main {\n    static int z() {\n        return 0;\n    }\n}\n";
    let used = "package p;\n\nclass Main {\n    static int z() {\n        Object o = new p.K<String>();\n        return 0;\n    }\n}\n";
    let k = "package p;\n\nclass K<T> {\n    T v;\n}\n";
    let files = [
        File {
            path: "p/K.java",
            base: k.into(),
            changes: "package p;\n\nclass K<T, U> {\n    T v;\n    U w;\n}\n".into(),
            uses: k.into(),
        },
        uses("p/Main.java", main, used),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed `K` from 1 type parameter to 2, but theirs added a use with 1 type argument at line 5",
        ),
        (
            MergeSide::Theirs,
            "theirs changed `K` from 1 type parameter to 2, but ours added a use with 1 type argument at line 5",
        ),
    ] {
        let want = Finding {
            path: Some("p/Main.java".into()),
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
        ("field", member("p.K<String> k;"), 4),
        ("parameter", member("void f(p.K<String> k) {}"), 4),
        ("extends", user("class U extends p.K<String> {\n}"), 3),
        ("argument", member("List<p.K<String>> k;"), 4),
        ("annotated", member("p.@A K<String> k;"), 4),
        ("spaces around the dot", member("p . K<String> k;"), 4),
        (
            "beside an import of another K",
            user("import q.K;\n\nclass U {\n    p.K<String> k;\n}"),
            6,
        ),
    ] {
        assert_found(name, &files, &[(U, TO_TWO, &at(line))]);
    }
}

#[test]
fn other_packages_are_reported() {
    let public = replaced(K, "class", "public class");
    let deep = replaced(K, "package p", "package a.b");
    let deep_use = replaced(&replaced(USE, "package p", "package a.b"), "p.K<", "a.b.K<");
    let abroad = replaced(USE, "package p", "package q");
    let bare = replaced(USE, "package p;\n\n", "");
    for (name, files, path, line) in [
        (
            "a package of two parts",
            vec![widened("a/b/K.java", &deep), new("a/b/U.java", &deep_use)],
            "a/b/U.java",
            4,
        ),
        (
            "a public type from another package",
            vec![widened("p/K.java", &public), new("q/U.java", &abroad)],
            "q/U.java",
            4,
        ),
        (
            "a public type from the default package",
            vec![widened("p/K.java", &public), new("U.java", &bare)],
            "U.java",
            2,
        ),
    ] {
        assert_found(name, &files, &[(Some(path), TO_TWO, &at(line))]);
    }
}

#[test]
fn a_removed_type_parameter_is_reported() {
    let files = [edits("p/K.java", K, "K<T>", "K"), new("p/U.java", USE)];
    let want = (U, "`K` from 1 type parameter to 0", &*at(4));
    assert_found("removed", &files, &[want]);
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "package p;\n\nclass K<T> {\n}\n\nclass U {\n    int a;\n\n    int b;\n}\n";
    let f = File {
        uses: replaced(one, "int b;", "p.K<String> b;"),
        ..widened("X.java", one)
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, TO_TWO, &at(9)), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

/// `q.K<String>` is no use of `p.K`, so it does not make the changing side
/// unclear.
#[test]
fn another_full_name_on_the_changing_side_does_not_hide_a_use() {
    let v = added_there("p/V.java", &replaced(USE, "p.K<", "q.K<"));
    for text in [USE, &replaced(USE, "p.K<", "K<")] {
        let files = [widened("p/K.java", K), v.clone(), new("p/U.java", text)];
        assert_found("q.K", &files, &[(U, TO_TWO, &at(4))]);
    }
}

#[test]
fn a_package_name_that_may_be_a_type_is_not_reported() {
    let p = "package p;\n\nclass p {\n}\n";
    let import = |import: &str| user(&format!("{import}\n\nclass U {{\n    p.K<String> k;\n}}"));
    let deep = |text: &str| replaced(text, "package p", "package a.b");
    let upper = |text: &str| replaced(text, "package p", "package P");
    no_finding(vec![
        ("a type p", with(same("p/p.java", p))),
        ("a type p of the changing side", with(added_there("p/p.java", p))),
        ("a type p of the using side", with(new("p/p.java", p))),
        (
            "a type p in the same file",
            user("class U {\n    p.K<String> k;\n}\n\nclass p {\n}"),
        ),
        (
            "a nested type p",
            user("class U {\n    p.K<String> k;\n\n    class p {\n    }\n}"),
        ),
        ("a type parameter p", user("class U<p> {\n    p.K<String> k;\n}")),
        ("an import of p", import("import q.p;")),
        ("a static import of p", import("import static q.Q.p;")),
        ("an import with .*", import("import q.*;")),
        ("a static import with .*", import("import static q.Q.*;")),
        (
            "an unseen superclass",
            user("class U extends Unseen {\n    p.K<String> k;\n}"),
        ),
        (
            "a type b, for a.b",
            vec![
                widened("a/b/K.java", &deep(K)),
                new("a/b/U.java", &replaced(&deep(USE), "p.K<", "a.b.K<")),
                same("a/b/b.java", "package a.b;\n\nclass b {\n}\n"),
            ],
        ),
        (
            "a package named like a type",
            vec![
                widened("P/K.java", &upper(K)),
                new("P/U.java", &replaced(&upper(USE), "p.K<", "P.K<")),
            ],
        ),
    ]);
}

#[test]
fn a_package_name_that_is_also_a_variable_is_not_reported() {
    // `$` is the variable: `p` hides the package, `z` does not.
    for (name, text) in [
        ("field", "int $;"),
        ("local", "void f() { int $ = 0; }"),
        ("parameter", "void f(int $) {}"),
        ("lambda", "F f = $ -> 0;"),
        ("lambda with two", "F f = ($, r) -> 0;"),
        ("typed lambda", "F f = (int $) -> 0;"),
        ("catch", "void f() { try { g(); } catch (E $) { } }"),
        ("for", "void f(int[] a) { for (int $ : a) { } }"),
        ("resource", "void f() { try (R $ = g()) { } }"),
        ("instanceof", "boolean f(Object o) { return o instanceof R $; }"),
        (
            "switch pattern",
            "int f(Object o) { return switch (o) { case R $ -> 1; default -> 0; }; }",
        ),
        (
            "record pattern",
            "boolean f(Object o) { return o instanceof R(int $); }",
        ),
    ] {
        let named = |var: &str| {
            let text = text.replace('$', var);
            member(&format!("p.K<String> k;\n    {text}"))
        };
        no_finding(vec![(name, named("p"))]);
        assert_found(name, &named("z"), &[(U, TO_TWO, &at(4))]);
    }
}

#[test]
fn the_raw_type_and_the_diamond_are_not_reported() {
    for (name, text) in [
        ("raw", "p.K k;"),
        ("raw new", "Object o = new p.K();"),
        ("diamond", "p.K k = new p.K<>();"),
    ] {
        no_finding(vec![(name, member(text))]);
    }
}

#[test]
fn a_name_that_means_another_type_is_not_reported() {
    let public = replaced(K, "class", "public class");
    let abroad = replaced(USE, "package p", "package q");
    let elsewhere = replaced(&public, "package p", "package q");
    let nested = "package p;\n\nclass Outer {\n    static class K<T> {\n    }\n}\n";
    let outer = |name: &str| {
        let u = replaced(USE, "p.K<", &format!("{name}<"));
        vec![widened("p/Outer.java", nested), new("p/U.java", &u)]
    };
    let mut both = member("q.K<String> k;");
    both.push(same("q/K.java", &elsewhere));
    no_finding(vec![
        ("another package, not shown", member("q.K<String> k;")),
        ("another package", both),
        ("a longer package", member("q.p.K<String> k;")),
        ("nested", outer("Outer.K")),
        ("nested, by its full name", outer("p.Outer.K")),
        ("in a generic type", member("Outer<String>.K<String> k;")),
        (
            "package-private",
            vec![widened("p/K.java", K), new("q/U.java", &abroad)],
        ),
        (
            "another source tree",
            vec![
                widened("a/src/p/K.java", &public),
                new("b/src/q/U.java", &abroad),
            ],
        ),
    ]);
}

/// `Outer<X>.K<Y>` is not read, but does not silence the rest of the file.
#[test]
fn a_member_of_a_generic_type_does_not_hide_a_use() {
    let files = member("p.K<String> k;\n    Outer<String>.K<String> l;");
    assert_found("beside", &files, &[(U, TO_TWO, &at(4))]);
}

#[test]
fn one_side_only_or_already_broken_is_not_reported() {
    let v = replaced(USE, "class U", "class V");
    let k = widened("p/K.java", K);
    no_finding(vec![
        (
            "change and use on the same side",
            vec![k.clone(), added_there("p/U.java", USE)],
        ),
        ("only the use", vec![same("p/K.java", K), new("p/U.java", USE)]),
        (
            "the use is in base",
            vec![k.clone(), uses("p/U.java", USE, &format!("{USE}// p.K\n"))],
        ),
        ("the changing side has a use", with(added_there("p/V.java", &v))),
        ("a use left from base", with(same("p/V.java", &v))),
        (
            "both sides changed K",
            vec![
                File {
                    uses: k.changes.clone(),
                    ..k.clone()
                },
                new("p/U.java", USE),
            ],
        ),
        ("the new number of arguments", member("p.K<String, String> k;")),
        ("only a comment", member("// p.K<String> k;")),
    ]);
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = [widened("p/K.java", K), new("p/U.java", USE)];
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

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    // Without a `package` only `class p` shows that it may matter.
    for opaque in [
        "package p;\n\nclass X {\n    void (\n",
        "class p {\n    void (\n",
    ] {
        assert!(parse_entities(java(), opaque).is_err());
        let files = with(same("p/X.java", opaque));
        let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
        for (side, ..) in SIDES {
            assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
            assert_eq!(findings(&files, &clean, side), []);
        }
    }
}
