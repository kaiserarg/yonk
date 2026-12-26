//! A Java class one side turns into an interface, and an `extends K` or
//! `new K()` that the other side adds; or an interface that becomes a class,
//! and an `implements K` (bead yonk-1lp83.93).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the kind
/// of `K` and on the side that adds the use.
struct File {
    path: &'static str,
    base: String,
    turns: String,
    uses: String,
}

const CLASS: &str = "package p;\n\nclass K {\n}\n";
const INTERFACE: &str = "package p;\n\ninterface K {\n}\n";
const U: &str = "package p;\n\nclass U {\n}\n";
const EXTENDS: &str = "package p;\n\nclass U extends K {\n}\n";
const IMPLEMENTS: &str = "package p;\n\nclass U implements K {\n}\n";
const NEW: &str = "package p;\n\nclass U {\n    Object f() { return new K(); }\n}\n";

fn file(path: &'static str, base: &str, turns: &str, uses: &str) -> File {
    File {
        path,
        base: base.into(),
        turns: turns.into(),
        uses: uses.into(),
    }
}

/// `p/K.java`, which only the side that changes the kind edits.
fn k(base: &str, turns: &str) -> File {
    file("p/K.java", base, turns, base)
}

/// `p/K.java`, a class that becomes an interface.
fn to_interface() -> File {
    k(CLASS, INTERFACE)
}

/// `p/K.java`, an interface that becomes a class.
fn to_class() -> File {
    k(INTERFACE, CLASS)
}

/// A file only the side that adds the use changes; new if `base` is empty.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, base, text)
}

/// `p/U.java`, which that side changes from an empty class.
fn u(text: &str) -> File {
    uses("p/U.java", U, text)
}

/// `p/U.java`, which that side adds.
fn new_u(text: &str) -> File {
    uses("p/U.java", "", text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    uses(path, text, text)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

fn public(text: &str) -> String {
    replaced(text, "\n\n", "\n\npublic ")
}

/// `text` in the package `q`, with `p.K` imported.
fn in_q(text: &str) -> String {
    replaced(text, "package p;", "package q;\n\nimport p.K;")
}

/// What a finding says: its path, what one side made and what the other added.
type Want<'a> = (&'a str, &'a str, &'a str);

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let java = Language::from_path(Path::new("X.java")).unwrap();
    for (side, r, a) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let sides = |f: &'_ File| match side {
            MergeSide::Ours => (f.turns.clone(), f.uses.clone()),
            MergeSide::Theirs => (f.uses.clone(), f.turns.clone()),
        };
        let texts: Vec<(String, String, String)> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = sides(f);
                let m = merge_lines(&f.base, &ours, &theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                for src in [&f.base, &ours, &theirs, &m.text] {
                    let parsed = parse_entities(java, src);
                    assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
                }
                (ours, theirs, m.text)
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&texts)
            .map(|(f, (ours, theirs, merged))| FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, made, added)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "K".into(),
                side: Some(side),
                message: format!("{r} made {made}, but {a} added {added}"),
            })
            .collect();
        assert_eq!(check_merge(&versions), want, "{name} ({side:?} turned K)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const TO_INTERFACE: &str = "`K` an interface";
const TO_CLASS: &str = "`K` a class";

#[test]
fn the_beads_cases_are_reported() {
    let at = "src/main/java/p/U.java";
    for (name, text, added) in [
        ("java-class-to-iface", EXTENDS, "`extends K` in `U` (line 3)"),
        ("java-class-to-iface-new", NEW, "`new K()` in `U` (line 4)"),
    ] {
        let files = [
            file("src/main/java/p/K.java", CLASS, INTERFACE, CLASS),
            uses(at, U, text),
        ];
        assert_found(name, &files, &[(at, TO_INTERFACE, added)]);
    }
}

#[test]
fn an_implements_of_a_new_class_is_reported() {
    let at_3 = "`implements K` in `U` (line 3)";
    for (name, text, added) in [
        ("class", IMPLEMENTS, at_3),
        ("enum", "package p;\n\nenum U implements K {\n    A\n}\n", at_3),
        ("record", "package p;\n\nrecord U(int a) implements K {\n}\n", at_3),
        (
            "second on its own line",
            "package p;\n\nclass U\n    implements Runnable,\n    K {\n    public void run() {\n    }\n}\n",
            "`implements K` in `U` (line 5)",
        ),
    ] {
        assert_found(name, &[to_class(), new_u(text)], &[("p/U.java", TO_CLASS, added)]);
    }
}

#[test]
fn other_uses_of_a_new_interface_are_reported() {
    let extends = "`extends K` in `U` (line 3)";
    let abstract_class = replaced(CLASS, "class", "abstract class");
    let nested = "package p;\n\nclass Q {\n    static class K {\n    }\n\n    int a;\n    int b;\n    int c;\n\n    static class U {\n    }\n}\n";
    for (name, files, want) in [
        (
            "annotation above",
            vec![
                to_interface(),
                u(&replaced(EXTENDS, "class", "@Deprecated\nclass")),
            ],
            ("p/U.java", TO_INTERFACE, "`extends K` in `U` (line 4)"),
        ),
        (
            "imported",
            vec![
                k(&public(CLASS), &public(INTERFACE)),
                uses("q/U.java", "", &in_q(EXTENDS)),
            ],
            ("q/U.java", TO_INTERFACE, "`extends K` in `U` (line 5)"),
        ),
        (
            "abstract interface",
            vec![
                k(CLASS, &replaced(INTERFACE, "interface", "abstract interface")),
                u(NEW),
            ],
            ("p/U.java", TO_INTERFACE, "`new K()` in `U` (line 4)"),
        ),
        (
            "abstract class before",
            vec![k(&abstract_class, INTERFACE), u(EXTENDS)],
            ("p/U.java", TO_INTERFACE, extends),
        ),
        (
            "final class before",
            vec![k(&replaced(CLASS, "class", "final class"), INTERFACE), u(NEW)],
            ("p/U.java", TO_INTERFACE, "`new K()` in `U` (line 4)"),
        ),
        (
            "both forms, two lines",
            vec![
                to_interface(),
                u("package p;\n\nclass U extends K {\n    K a = new K();\n    K b = new K();\n}\n"),
            ],
            (
                "p/U.java",
                TO_INTERFACE,
                "`extends K` in `U` (line 3), `new K()` in `U` (lines 4, 5)",
            ),
        ),
        (
            "nested",
            vec![file(
                "p/Q.java",
                nested,
                &replaced(nested, "static class K", "interface K"),
                &replaced(nested, "class U", "class U extends K"),
            )],
            (
                "p/Q.java",
                "`Q.K` an interface",
                "`extends K` in `Q.U` (line 11)",
            ),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

#[test]
fn valid_uses_are_not_reported() {
    let interface_j = "package p;\n\ninterface J extends K {\n}\n";
    no_finding(vec![
        (
            "a body",
            vec![to_interface(), u(&replaced(NEW, "new K()", "new K() { }"))],
        ),
        (
            "interface extends the new interface",
            vec![to_interface(), uses("p/J.java", "", interface_j)],
        ),
        (
            "interface extends the new class",
            vec![to_class(), uses("p/J.java", "", interface_j)],
        ),
        ("only a type", vec![
            to_interface(),
            u("package p;\n\nclass U {\n    K k;\n}\n"),
        ]),
    ]);
}

#[test]
fn a_name_that_may_mean_another_type_is_not_reported() {
    let imports = |text: &str| replaced(text, "package p;", "package p;\n\nimport x.K;");
    no_finding(vec![
        ("imported extends", vec![to_interface(), new_u(&imports(EXTENDS))]),
        ("imported new", vec![to_interface(), new_u(&imports(NEW))]),
        ("imported implements", vec![to_class(), new_u(&imports(IMPLEMENTS))]),
        (
            "type parameter",
            vec![
                to_interface(),
                u("package p;\n\nclass U {\n    <K> void g() {}\n    Object f() { return new K(); }\n}\n"),
            ],
        ),
        (
            "declared twice",
            vec![to_interface(), same("q/K.java", "package q;\n\nclass K {\n}\n"), u(EXTENDS)],
        ),
        (
            "unseen supertype",
            vec![to_interface(), u(&replaced(NEW, "class U", "class U extends x.Base"))],
        ),
        (
            "unseen supertype around",
            vec![
                to_interface(),
                u("package p;\n\nclass U extends Base {\n    static class V extends K {\n    }\n}\n"),
            ],
        ),
        (
            "unseen supertype around implements",
            vec![
                to_class(),
                u("package p;\n\nclass U extends Base {\n    static class V implements K {\n    }\n}\n"),
            ],
        ),
    ]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let other = "package p;\n\nclass V {\n}\n";
    let both = |text: &str, old: &str| {
        // The side that changes the kind has the same use in another file.
        file("p/V.java", old, &replaced(text, "class U", "class V"), old)
    };
    no_finding(vec![
        (
            "new of an abstract class",
            vec![k(&replaced(CLASS, "class", "abstract class"), INTERFACE), u(NEW)],
        ),
        (
            "extends of a final class",
            vec![k(&replaced(CLASS, "class", "final class"), INTERFACE), u(EXTENDS)],
        ),
        (
            "extends on the other side too",
            vec![to_interface(), u(EXTENDS), both(EXTENDS, other)],
        ),
        (
            "new on the other side too",
            vec![to_interface(), u(NEW), both(NEW, other)],
        ),
        (
            "implements on the other side too",
            vec![to_class(), u(IMPLEMENTS), both(IMPLEMENTS, other)],
        ),
        (
            "extends from another package",
            vec![to_interface(), uses("q/U.java", "", &in_q(EXTENDS))],
        ),
        (
            "new from another package",
            vec![to_interface(), uses("q/U.java", "", &in_q(NEW))],
        ),
        (
            "implements from another package",
            vec![to_class(), uses("q/U.java", "", &in_q(IMPLEMENTS))],
        ),
        (
            "in base",
            vec![to_interface(), uses("p/U.java", EXTENDS, &replaced(EXTENDS, "{\n", "{\n    int a;\n"))],
        ),
    ]);
}

#[test]
fn other_changes_are_not_reported() {
    let commented = |text: &str, word: &str| format!("{text}// Not an {word} K here.\n");
    no_finding(vec![
        (
            "both sides",
            vec![file("p/K.java", CLASS, INTERFACE, INTERFACE), u(EXTENDS)],
        ),
        (
            "a comment",
            vec![k(CLASS, &commented(CLASS, "interface")), u(EXTENDS)],
        ),
        (
            "annotation type",
            vec![k(CLASS, &replaced(INTERFACE, "interface", "@interface")), u(EXTENDS)],
        ),
        (
            "record",
            vec![k(INTERFACE, "package p;\n\nrecord K() {\n}\n"), u(IMPLEMENTS)],
        ),
        (
            "the fitting form",
            vec![to_interface(), u(IMPLEMENTS)],
        ),
        ("extends of a new class", vec![to_class(), u(EXTENDS)]),
    ]);
}
