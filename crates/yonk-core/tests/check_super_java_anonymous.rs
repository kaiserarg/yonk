//! A Java class whose constructors one side changes, and an anonymous subclass
//! of it, `new K(..) { }`, that the other side adds with the old arguments (bead
//! yonk-1lp83.309). `check_super_java.rs` has the subclasses with a name.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// constructors and on the side that adds `new K(..) { }`.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    extends: String,
}

fn file(path: &'static str, base: &str, changes: &str, extends: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: changes.into(),
        extends: extends.into(),
    }
}

/// A file only the side that changes the constructors changes.
fn changes(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, text, base)
}

/// A file only the side that adds `new K(..) { }` changes.
fn extends(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, base, text)
}

/// A file that side adds.
fn new(path: &'static str, text: &str) -> File {
    extends(path, "", text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// The bead's case.
const K0: &str = "class K { K() { } }\n";
const K1: &str = "class K { K(int n) { } }\n";
const K2: &str = "class K { K(int n, int m) { } }\n";
const U: &str = "class U {\n}\n";
const U_NEW: &str = "class U {\n    K k() { return new K() { }; }\n}\n";
/// The same with one argument.
const U_NEW_1: &str = "class U {\n    K k() { return new K(1) { }; }\n}\n";

fn k0() -> File {
    changes("K.java", K0, K1)
}

fn u() -> File {
    extends("U.java", U, U_NEW)
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.changes, &f.extends);
    assert_eq!(text, merge(&f.extends, &f.changes), "{name}");
    text
}

/// Every finding, of any kind, when `side` changes the constructors.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changes, &f.extends),
                MergeSide::Theirs => (&f.extends, &f.changes),
            };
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

/// A finding: its path, what one side did, what the other added.
type Want<'a> = (&'a str, &'a str, &'a str);

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    let java = Language::from_path(Path::new("X.java")).unwrap();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.extends, m] {
            let parsed = parse_entities(java, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, x, y) in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, did, added)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::ArityMismatch,
                symbol: "K".into(),
                side: Some(side),
                message: format!("{x} {did}, but {y} added {added}"),
            })
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the constructors)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const TAKES_1: &str = "changed the constructors of `K` to take 1 argument";
const TAKES_2: &str = "changed the constructors of `K` to take 2 arguments";
const NEW_0: &str = "`new K(..) {}` with 0 arguments in `U` (line 2)";

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let files = [k0(), u()];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for ((side, ..), message) in SIDES.into_iter().zip([
        "ours changed the constructors of `K` to take 1 argument, but theirs added `new K(..) {}` with 0 arguments in `U` (line 2)",
        "theirs changed the constructors of `K` to take 1 argument, but ours added `new K(..) {}` with 0 arguments in `U` (line 2)",
    ]) {
        let want = Finding {
            path: Some("U.java".into()),
            kind: FindingKind::ArityMismatch,
            symbol: "K".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn an_anonymous_subclass_is_reported() {
    let in_u = |text: &str| format!("class U {{\n    {text}\n}}\n");
    let commented = in_u("K k() { return new K(/* none */ 1 /* n */) { }; }");
    let generic = |list: &str| format!("class K<T> {{ K({list}) {{ }} }}\n");
    let nested = in_u("static class V {\n        K k = new K() { };\n    }");
    let own = in_u("K k = new K() {\n        class K { }\n    };");
    for (name, files, want) in [
        (
            "implicit constructor replaced",
            vec![changes("K.java", "class K { }\n", K1), u()],
            (TAKES_1, NEW_0),
        ),
        (
            "one argument",
            vec![changes("K.java", K1, K2), new("U.java", U_NEW_1)],
            (TAKES_2, "`new K(..) {}` with 1 argument in `U` (line 2)"),
        ),
        (
            "comments between the arguments",
            vec![changes("K.java", K1, K2), new("U.java", &commented)],
            (TAKES_2, "`new K(..) {}` with 1 argument in `U` (line 2)"),
        ),
        (
            "abstract class",
            vec![
                changes("K.java", &format!("abstract {K0}"), &format!("abstract {K1}")),
                u(),
            ],
            (TAKES_1, NEW_0),
        ),
        (
            "generic class",
            vec![
                changes("K.java", &generic(""), &generic("int n")),
                new("U.java", &in_u("Object k = new K<>() { };")),
            ],
            (TAKES_1, NEW_0),
        ),
        (
            "field",
            vec![k0(), new("U.java", &in_u("K k = new K() { };"))],
            (TAKES_1, NEW_0),
        ),
        (
            "lambda",
            vec![k0(), new("U.java", &in_u("Far f = () -> new K() { };"))],
            (TAKES_1, NEW_0),
        ),
        (
            "nested class",
            vec![k0(), new("U.java", &nested)],
            (TAKES_1, "`new K(..) {}` with 0 arguments in `U.V` (line 3)"),
        ),
        (
            "two uses",
            vec![k0(), new("U.java", &in_u("K k = new K() { };\n    K l = new K() { };"))],
            (TAKES_1, "`new K(..) {}` with 0 arguments in `U` (lines 2, 3)"),
        ),
        (
            "in another anonymous class",
            vec![k0(), new("U.java", &in_u("Object o = new U() { K k = new K() { }; };"))],
            (TAKES_1, NEW_0),
        ),
    ] {
        assert_found(name, &files, &[("U.java", want.0, want.1)]);
    }
    // The body's own `K` is not in scope at `new K`, but two types have the name.
    assert_found("a K in the body", &[k0(), new("U.java", &own)], &[]);
}

#[test]
fn each_kind_of_call_has_its_own_finding() {
    let calls = "class U extends K {\n    U() { super(1); }\n    K k() { return new K(1) { }; }\n}\n";
    assert_found(
        "both",
        &[changes("K.java", K1, K2), new("U.java", calls)],
        &[
            ("U.java", TAKES_2, "`new K(..) {}` with 1 argument in `U` (line 3)"),
            ("U.java", TAKES_2, "`super(..)` with 1 argument in the subclass `U` (line 2)"),
        ],
    );
}

/// `arity.rs` reports those, in its own words.
#[test]
fn a_use_that_arity_reports_is_not_repeated() {
    let p = |text: &str| format!("package p;\n{text}");
    let gap = "\nclass M {\n    int m;\n}\n";
    for (name, files) in [
        (
            "same file",
            vec![file(
                "K.java",
                &format!("{K0}{gap}"),
                &format!("{K1}{gap}"),
                &format!("{K0}{gap}{U_NEW}"),
            )],
        ),
        (
            "same package",
            vec![changes("p/K.java", &p(K0), &p(K1)), new("p/U.java", &p(U_NEW))],
        ),
    ] {
        let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        for (side, ..) in SIDES {
            let got = findings(&files, &merged, side);
            assert_eq!(got.len(), 1, "{name}: {got:?}");
            assert_eq!(got[0].kind, FindingKind::ArityMismatch, "{name}");
            assert!(got[0].message.contains("that the merge kept"), "{got:?}");
        }
    }
}

#[test]
fn a_use_that_still_fits_is_not_reported() {
    let with = |list: &str| format!("class K {{ {list} }}\n");
    let interface = "interface K { }\n";
    no_finding(vec![
        (
            "a constructor it fits is kept",
            vec![changes("K.java", K0, &with("K() { } K(int n) { }")), u()],
        ),
        (
            "varargs",
            vec![changes("K.java", K0, &with("K(int... n) { }")), u()],
        ),
        (
            "interface, a method",
            vec![
                changes("K.java", interface, "interface K { default void k(int n) { } }\n"),
                u(),
            ],
        ),
        (
            "interface, a constant",
            vec![changes("K.java", interface, "interface K { int N = 1; }\n"), u()],
        ),
    ]);
}

#[test]
fn a_constructor_that_lombok_may_generate_is_not_reported() {
    for annotation in [
        "Data",
        "Value",
        "Builder",
        "SuperBuilder",
        "AllArgsConstructor",
        "RequiredArgsConstructor",
        "NoArgsConstructor",
        "StandardException",
        "lombok.NoArgsConstructor",
    ] {
        let on = |text: &str| format!("@{annotation}\n{text}");
        no_finding(vec![
            (annotation, vec![changes("K.java", &on(K0), &on(K1)), u()]),
            (annotation, vec![changes("K.java", K0, &on(K1)), u()]),
        ]);
    }
    assert_found(
        "another annotation",
        &[changes("K.java", K0, &format!("@Deprecated\n{K1}")), u()],
        &[("U.java", TAKES_1, NEW_0)],
    );
}

#[test]
fn an_uncertain_class_is_not_reported() {
    let twice = |k: &str| format!("{k}\nclass M {{\n    static class K {{ }}\n}}\n");
    let with = |from: &str, to: &str| new("U.java", &replaced(U_NEW, from, to));
    no_finding(vec![
        (
            "declared twice",
            vec![changes("K.java", &twice(K0), &twice(K1)), u()],
        ),
        (
            "imported from elsewhere",
            vec![k0(), new("U.java", &format!("import q.K;\n{U_NEW}"))],
        ),
        ("type parameter", vec![k0(), with("class U", "class U<K>")]),
        ("unseen supertype", vec![k0(), with("class U", "class U extends Far")]),
        (
            "in an anonymous class of an unseen type",
            vec![k0(), with("K k() { return new K() { }; }", "Far f = new Far() { K k = new K() { }; };")],
        ),
        ("qualified", vec![k0(), with("new K()", "new p.K()")]),
        ("outer object", vec![k0(), with("return new K()", "return o.new K()")]),
        (
            "another directory",
            vec![changes("x/K.java", K0, K1), new("y/U.java", U_NEW)],
        ),
    ]);
}

#[test]
fn a_java_file_that_cannot_be_parsed_stops_the_check() {
    let files = [k0(), u(), same("z/K.java", "class K { void ( }\n")];
    let merged: Vec<String> = files.iter().map(|f| merged("opaque", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files, &merged, side), []);
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let t = replaced(U_NEW, "class U", "class T");
    let private = |k: &str| replaced(k, "{ K(", "{ private K(");
    no_finding(vec![
        (
            "the side that changes K has an old use",
            vec![k0(), same("T.java", &t), u()],
        ),
        (
            "never fit",
            vec![k0(), new("U.java", &replaced(U_NEW, "new K()", "new K(1, 2)"))],
        ),
        (
            "private in another file",
            vec![changes("K.java", &private(K0), &private(K1)), u()],
        ),
        (
            "both sides changed the constructors",
            vec![file("K.java", K0, K1, K1), u()],
        ),
    ]);
}

#[test]
fn a_merge_that_kept_the_old_constructor_or_dropped_the_use_is_not_reported() {
    let files = [k0(), u()];
    for (name, merged) in [("constructor", [K0, U_NEW]), ("use", [K1, U])] {
        let merged = merged.map(String::from);
        for (side, ..) in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{name}");
        }
    }
}
