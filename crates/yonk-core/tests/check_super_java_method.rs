//! A method of a Java class to which one side adds a parameter, and a
//! `super.run(..)` the other side adds in a subclass that passes the old number
//! of arguments (bead yonk-1lp83.361).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// method and on the side that adds the `super.run(..)`.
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

/// A file only the side that changes the method changes.
fn changes(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, text, base)
}

/// A file only the side that adds the call changes.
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
const K: &str = "package p;\n\npublic class K {\n    void run(int n) {}\n}\n";
const K2: &str = "package p;\n\npublic class K {\n    void run(int n, int m) {}\n}\n";
const U: &str = "package p;\n\nclass U {}\n";
const CALL: &str = "package p;\n\nclass U extends K { void go() { super.run(1); } }\n";

fn k() -> File {
    changes("p/K.java", K, K2)
}

fn u() -> File {
    extends("p/U.java", U, CALL)
}

/// `K` with `from` replaced on both sides, so that only `run` differs.
fn k_with(from: &str, to: &str) -> File {
    changes("p/K.java", &replaced(K, from, to), &replaced(K2, from, to))
}

/// `K` with another member.
fn k_and(member: &str) -> File {
    k_with("K {\n", &format!("K {{\n    {member}\n\n"))
}

fn p(text: &str) -> String {
    format!("package p;\n{text}")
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

/// Every finding, of any kind, when `side` changes the method.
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
                symbol: "run".into(),
                side: Some(side),
                message: format!("{x} {did}, but {y} added {added}"),
            })
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the method)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}


const TAKES_2: &str = "changed `run` of `K` to take 2 arguments";
const IN_U: &str = "`super.run(..)` with 1 argument in `U` (line 3)";

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let files = [k(), u()];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for ((side, ..), message) in SIDES.into_iter().zip([
        "ours changed `run` of `K` to take 2 arguments, but theirs added `super.run(..)` with 1 argument in `U` (line 3)",
        "theirs changed `run` of `K` to take 2 arguments, but ours added `super.run(..)` with 1 argument in `U` (line 3)",
    ]) {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::ArityMismatch,
            symbol: "run".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn a_super_call_is_reported() {
    let bare = |text: &str| replaced(text, "package p;\n\n", "");
    let gap = "\nclass M {\n    int m;\n}\n";
    let sub = "\nclass U extends K {\n    void go() { super.run(1); }\n}\n";
    let two = replaced(CALL, "run(1)", "run(1, 2)");
    let anonymous = p("class U {\n    Object o = new K() { void go() { super.run(1); } };\n}\n");
    let lambda = p("class U extends K {\n    Runnable r = () -> super.run(1);\n}\n");
    let own = p("class U extends K {\n    void run(int n) { super.run(n); }\n}\n");
    let several = p("class U extends K {\n    void a() { super.run(1); }\n    void b() { super.run(2); }\n}\n");
    let old_call = replaced(CALL, "super.run(1);", "");
    for (name, files, want) in [
        (
            "parameter removed",
            vec![changes("p/K.java", K2, K), extends("p/U.java", U, &two)],
            (
                "p/U.java",
                "changed `run` of `K` to take 1 argument",
                "`super.run(..)` with 2 arguments in `U` (line 3)",
            ),
        ),
        (
            "same file",
            vec![file(
                "p/K.java",
                &format!("{K}{gap}"),
                &format!("{K2}{gap}"),
                &format!("{K}{gap}{sub}"),
            )],
            (
                "p/K.java",
                TAKES_2,
                "`super.run(..)` with 1 argument in `U` (line 12)",
            ),
        ),
        (
            "default package",
            vec![
                changes("K.java", &bare(K), &bare(K2)),
                extends("U.java", &bare(U), &bare(CALL)),
            ],
            (
                "U.java",
                TAKES_2,
                "`super.run(..)` with 1 argument in `U` (line 1)",
            ),
        ),
        (
            "anonymous subclass",
            vec![k(), extends("p/U.java", U, &anonymous)],
            ("p/U.java", TAKES_2, IN_U),
        ),
        (
            "lambda",
            vec![k(), extends("p/U.java", U, &lambda)],
            ("p/U.java", TAKES_2, IN_U),
        ),
        (
            "override that calls it",
            vec![k(), extends("p/U.java", U, &own)],
            ("p/U.java", TAKES_2, IN_U),
        ),
        (
            "several calls",
            vec![k(), extends("p/U.java", U, &several)],
            (
                "p/U.java",
                TAKES_2,
                "`super.run(..)` with 1 argument in `U` (lines 3, 4)",
            ),
        ),
        (
            "call added to an old subclass",
            vec![k(), extends("p/U.java", &old_call, CALL)],
            ("p/U.java", TAKES_2, IN_U),
        ),
        (
            "shown supertype without the method",
            vec![
                k_with("K {", "K extends L {"),
                same("p/L.java", &p("class L { void other(int n) {} }\n")),
                u(),
            ],
            ("p/U.java", TAKES_2, IN_U),
        ),
        (
            "unseen interface of the subclass",
            vec![
                k(),
                extends(
                    "p/U.java",
                    U,
                    &replaced(CALL, "extends K", "extends K implements Far"),
                ),
            ],
            ("p/U.java", TAKES_2, IN_U),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

#[test]
fn an_overload_is_not_reported() {
    let class = k_with("K {", "K extends L {");
    let interface = k_with("K {", "K implements L {");
    no_finding(vec![
        ("in the class", vec![k_and("void run(String s) {}"), u()]),
        (
            "added with the parameter",
            vec![
                changes(
                    "p/K.java",
                    K,
                    &replaced(K2, "K {\n", "K {\n    void run(long n) {}\n"),
                ),
                u(),
            ],
        ),
        (
            "in its superclass",
            vec![
                class.clone(),
                same("p/L.java", &p("class L { void run(long n) {} }\n")),
                u(),
            ],
        ),
        (
            "further up",
            vec![
                class,
                same("p/L.java", &p("class L extends N {}\n")),
                same("p/N.java", &p("class N { void run(long n) {} }\n")),
                u(),
            ],
        ),
        (
            "in its interface",
            vec![
                interface,
                same(
                    "p/L.java",
                    &p("interface L { default void run(long n) {} }\n"),
                ),
                u(),
            ],
        ),
    ]);
}

#[test]
fn a_varargs_method_is_not_reported() {
    let varargs = replaced(K, "int n", "int n, int m, int... o");
    let before = replaced(K, "int n", "int... n");
    no_finding(vec![
        ("before", vec![changes("p/K.java", &before, K2), u()]),
        ("after", vec![changes("p/K.java", K, &varargs), u()]),
    ]);
}

#[test]
fn a_supertype_the_merge_does_not_show_is_not_reported() {
    no_finding(vec![
        ("superclass", vec![k_with("K {", "K extends Far {"), u()]),
        (
            "interface",
            vec![k_with("K {", "K implements Runnable {"), u()],
        ),
        (
            "further up",
            vec![
                k_with("K {", "K extends L {"),
                same("p/L.java", &p("class L extends Far {}\n")),
                u(),
            ],
        ),
        (
            "cycle",
            vec![
                k_with("K {", "K extends L {"),
                same("p/L.java", &p("class L extends K implements Far {}\n")),
                u(),
            ],
        ),
    ]);
}

#[test]
fn an_unclear_method_or_class_is_not_reported() {
    let wait = |text: &str| replaced(text, "run(", "wait(");
    let twice = "class K {}\n";
    let elsewhere = replaced(CALL, "\n\n", "\nimport q.K;\n");
    let nested = p("class U extends K { class V { void go() { super.run(1); } } }\n");
    let outer = p("class U extends K { class V { void go() { U.super.run(1); } } }\n");
    let between = p("class U extends M { void go() { super.run(1); } }\n");
    no_finding(vec![
        (
            "@Delegate",
            vec![k_and("@lombok.experimental.Delegate Far far;"), u()],
        ),
        (
            "@Setter in a supertype",
            vec![
                k_with("K {", "K extends L {"),
                same("p/L.java", &p("class L { @Setter int run; }\n")),
                u(),
            ],
        ),
        (
            "@Data",
            vec![k_with("public class", "@Data public class"), u()],
        ),
        ("static", vec![k_with("void run", "static void run"), u()]),
        (
            "abstract",
            vec![
                changes(
                    "p/K.java",
                    &p("abstract class K {\n    abstract void run(int n);\n}\n"),
                    &p("abstract class K {\n    abstract void run(int n, int m);\n}\n"),
                ),
                u(),
            ],
        ),
        (
            "method of Object",
            vec![
                changes("p/K.java", &wait(K), &wait(K2)),
                extends("p/U.java", U, &wait(CALL)),
            ],
        ),
        (
            "class declared twice",
            vec![
                k(),
                same("q/K.java", &format!("package q;\n{twice}")),
                u(),
            ],
        ),
        (
            "imported from elsewhere",
            vec![k(), extends("p/U.java", U, &elsewhere)],
        ),
        (
            "super of a nested class",
            vec![k(), extends("p/U.java", U, &nested)],
        ),
        (
            "U.super, a known miss",
            vec![k(), extends("p/U.java", U, &outer)],
        ),
        (
            "class in between, a known miss",
            vec![
                k(),
                same("p/M.java", &p("class M extends K {}\n")),
                extends("p/U.java", U, &between),
            ],
        ),
    ]);
}

#[test]
fn a_java_file_that_cannot_be_parsed_stops_the_check() {
    let files = [k(), u(), same("Z.java", "package z;\nclass Z { void ( }\n")];
    let merged: Vec<String> = files.iter().map(|f| merged("broken", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files, &merged, side), []);
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let two = replaced(CALL, "run(1)", "run(1, 2)");
    let z = "package p;\nclass Z {}\n";
    let old = p("class V extends K { void go() { super.run(1); } }\n");
    let misfit = p("class V extends K { void go() { super.run(); } }\n");
    no_finding(vec![
        (
            "both on the side that changes the method",
            vec![
                k(),
                changes("p/U.java", U, CALL),
                new("p/Z.java", z),
            ],
        ),
        (
            "both on the other side",
            vec![
                extends("p/K.java", K, K2),
                u(),
                changes("p/Z.java", "", z),
            ],
        ),
        (
            "broken in base",
            vec![k(), same("p/V.java", &misfit), u()],
        ),
        (
            "broken on the side that adds it",
            vec![
                k(),
                extends("p/U.java", U, &replaced(CALL, "run(1)", "run()")),
            ],
        ),
        (
            "right for the new method only",
            vec![k(), extends("p/U.java", U, &two)],
        ),
        (
            "private in another file",
            vec![k_with("void run", "private void run"), u()],
        ),
        (
            "an old call left broken",
            vec![k(), same("p/V.java", &old), u()],
        ),
        (
            "both sides changed the method",
            vec![file("p/K.java", K, K2, K2), u()],
        ),
    ]);
}

#[test]
fn a_change_the_call_survives_is_not_reported() {
    no_finding(vec![
        (
            "only a type changed",
            vec![
                changes("p/K.java", K, &replaced(K, "int n", "long n")),
                u(),
            ],
        ),
        (
            "only a body changed",
            vec![changes("p/K.java", K, &replaced(K, "{}", "{ n++; }")), u()],
        ),
        (
            "another method changed",
            vec![
                changes(
                    "p/K.java",
                    &replaced(K, "K {\n", "K {\n    void other() {}\n"),
                    &replaced(K, "K {\n", "K {\n    void other(int n) {}\n"),
                ),
                u(),
            ],
        ),
    ]);
}

#[test]
fn a_merge_that_kept_the_old_method_or_dropped_the_call_is_not_reported() {
    for (name, merged) in [("method", [K, CALL]), ("call", [K2, U])] {
        let merged = merged.map(String::from);
        for (side, ..) in SIDES {
            assert_eq!(findings(&[k(), u()], &merged, side), [], "{name}");
        }
    }
}

#[test]
fn a_constructor_and_a_method_have_their_own_findings() {
    let base = "class K {\n    K(int n) {}\n    void run(int n) {}\n}\n";
    let changed = "class K {\n    K(int n, int m) {}\n    void run(int n, int m) {}\n}\n";
    let sub = "class U extends K {\n    U() { super(1); }\n    void go() { super.run(1); }\n}\n";
    let files = [changes("K.java", base, changed), new("U.java", sub)];
    let merged: Vec<String> = files.iter().map(|f| merged("both", f)).collect();
    for (side, x, y) in SIDES {
        let mut got: Vec<(String, String)> = findings(&files, &merged, side)
            .into_iter()
            .map(|f| (f.symbol, f.message))
            .collect();
        got.sort();
        let want = [
            ("K", format!("{x} changed the constructors of `K` to take 2 arguments, but {y} added `super(..)` with 1 argument in the subclass `U` (line 2)")),
            ("run", format!("{x} {TAKES_2}, but {y} added `super.run(..)` with 1 argument in `U` (line 3)")),
        ]
        .map(|(symbol, message)| (symbol.to_string(), message));
        assert_eq!(got, want);
    }
}
