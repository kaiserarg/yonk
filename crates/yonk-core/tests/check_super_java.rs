//! A Java class whose constructors one side changes, and a subclass the other
//! side adds that calls the old one, by `super(..)` or by writing none (bead
//! yonk-1lp83.220).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// constructors and on the side that adds the subclass.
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

/// A file only the side that adds the subclass changes.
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
const A: &str = "class A {\n    A(int n) {}\n}\n";
const A2: &str = "class A {\n    A(int n, int m) {}\n}\n";
const B: &str = "class B {}\n";
const S: &str = "class B {\n    static class S extends A {\n        S() { super(1); }\n    }\n}\n";
/// Subclasses with an implicit `super()`.
const NO_CONSTRUCTOR: &str = "class S extends A {\n}\n";
const EMPTY: &str = "class S extends A {\n    S() {}\n}\n";
/// Base classes with a constructor without parameters.
const A0: &str = "class A {\n    A() {}\n}\n";
const A1: &str = A;

fn a() -> File {
    changes("A.java", A, A2)
}

fn a0() -> File {
    changes("A.java", A0, A1)
}

fn bead() -> Vec<File> {
    vec![a(), extends("B.java", B, S)]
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
                symbol: "A".into(),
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

const TAKES_2: &str = "changed the constructors of `A` to take 2 arguments";
const LEFT: &str = "left `A` without a constructor that takes no arguments";
const IMPLICIT_1: &str = "an implicit `super()` in the subclass `S` (line 1)";
const IMPLICIT_2: &str = "an implicit `super()` in the subclass `S` (line 2)";
const IMPLICIT_3: &str = "an implicit `super()` in the subclass `S` (line 3)";

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let files = bead();
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for ((side, ..), message) in SIDES.into_iter().zip([
        "ours changed the constructors of `A` to take 2 arguments, but theirs added `super(..)` with 1 argument in the subclass `B.S` (line 3)",
        "theirs changed the constructors of `A` to take 2 arguments, but ours added `super(..)` with 1 argument in the subclass `B.S` (line 3)",
    ]) {
        let want = Finding {
            path: Some("B.java".into()),
            kind: FindingKind::ArityMismatch,
            symbol: "A".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn an_explicit_call_is_reported() {
    let two = "class S extends A {\n    S() { super(1, 2); }\n}\n";
    let one = replaced(two, "1, 2", "1");
    let both = "class A {\n    A(int n) {}\n\n    // Two.\n    A(int n, int m) {}\n}\n";
    let commented = replaced(S, "super(1)", "super(/* n */ 1)");
    let outer = "class S extends A {\n    S(O o) { o.super(1); }\n}\n";
    let several = "class S extends A {\n    S() { super(1); }\n    S(int n) { super(n); }\n}\nclass T extends A {\n    T() { super(1); }\n}\n";
    let widths = "class S extends A {\n    S() { super(1); }\n    S(int n) { super(n, 2); }\n}\n";
    let three = "class A {\n    A(int n, int m, int o) {}\n}\n";
    for (name, files, want) in [
        (
            "parameter removed",
            vec![changes("A.java", A2, A), new("S.java", two)],
            (
                "S.java",
                "changed the constructors of `A` to take 1 argument",
                "`super(..)` with 2 arguments in the subclass `S` (line 2)",
            ),
        ),
        (
            "argument removed",
            vec![
                changes("A.java", both, &replaced(both, "    A(int n) {}\n", "")),
                extends("S.java", two, &one),
            ],
            (
                "S.java",
                TAKES_2,
                "`super(..)` with 1 argument in the subclass `S` (line 2)",
            ),
        ),
        (
            "comment",
            vec![a(), extends("B.java", B, &commented)],
            (
                "B.java",
                TAKES_2,
                "`super(..)` with 1 argument in the subclass `B.S` (line 3)",
            ),
        ),
        (
            "outer object",
            vec![a(), new("S.java", outer)],
            (
                "S.java",
                TAKES_2,
                "`super(..)` with 1 argument in the subclass `S` (line 2)",
            ),
        ),
        (
            "several",
            vec![a(), new("S.java", several)],
            (
                "S.java",
                TAKES_2,
                "`super(..)` with 1 argument in the subclasses `S` (lines 2, 3), `T` (line 6)",
            ),
        ),
        (
            "several counts",
            vec![changes("A.java", both, three), new("S.java", widths)],
            (
                "S.java",
                "changed the constructors of `A` to take 3 arguments",
                "`super(..)` with 1 or 2 arguments in the subclass `S` (lines 2, 3)",
            ),
        ),
        (
            "varargs",
            vec![
                changes("A.java", A, &replaced(A, "int n", "int n, int m, int... o")),
                new("S.java", &one),
            ],
            (
                "S.java",
                "changed the constructors of `A` to take at least 2 arguments",
                "`super(..)` with 1 argument in the subclass `S` (line 2)",
            ),
        ),
        (
            "another constructor",
            vec![
                changes(
                    "A.java",
                    A,
                    &replaced(A2, "}\n}", "}\n    A(int n, int m, int o, int p) {}\n}"),
                ),
                new("S.java", &one),
            ],
            (
                "S.java",
                "changed the constructors of `A` to take 2 or 4 arguments",
                "`super(..)` with 1 argument in the subclass `S` (line 2)",
            ),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

#[test]
fn an_implicit_call_is_reported() {
    let p = |text: &str| format!("package p;\n{text}");
    let public = "package p;\npublic class A {\n    public A() {}\n}\n";
    let public1 = replaced(public, "A()", "A(int n)");
    let imported = "package q;\nimport p.A;\nclass S extends A {\n}\n";
    let bare = "class A {\n    int n;\n}\n";
    let written = "class A {\n    int n;\n    A(int n) {}\n}\n";
    // Far enough apart that git merges both changes.
    let one_file = |a: &str, s: &str| format!("{a}\nclass M {{\n    int m;\n}}\n{s}");
    let nested = "class O {\n    static class A {\n        A() {}\n    }\n\n    int o;\n\n    // S\n}\n";
    let nested1 = replaced(nested, "A()", "A(int n)");
    let nested_s = replaced(nested, "    // S\n", "    // S\n    static class S extends A {}\n");
    let private = replaced(nested, "A()", "private A()");
    let private1 = replaced(&private, "A()", "A(int n)");
    let private_s = replaced(&nested_s, "A()", "private A()");
    let in_method = "class T {\n    void t() {\n        class S extends A {}\n    }\n}\n";
    for (name, files, want) in [
        ("no constructor", vec![a0(), new("S.java", NO_CONSTRUCTOR)], ("S.java", LEFT, IMPLICIT_1)),
        ("empty constructor", vec![a0(), new("S.java", EMPTY)], ("S.java", LEFT, IMPLICIT_2)),
        (
            "constructor with a body",
            vec![a0(), new("S.java", "class S extends A {\n    S() { int n = 1; }\n}\n")],
            ("S.java", LEFT, IMPLICIT_2),
        ),
        (
            "implicit constructor replaced",
            vec![changes("A.java", bare, written), new("S.java", NO_CONSTRUCTOR)],
            ("S.java", LEFT, IMPLICIT_1),
        ),
        (
            "extends added to an old class",
            vec![a0(), extends("S.java", "class S {\n}\n", NO_CONSTRUCTOR)],
            ("S.java", LEFT, IMPLICIT_1),
        ),
        (
            "same file",
            vec![file("A.java", &one_file(A0, ""), &one_file(A1, ""), &one_file(A0, NO_CONSTRUCTOR))],
            ("A.java", LEFT, "an implicit `super()` in the subclass `S` (line 8)"),
        ),
        (
            "nested classes",
            vec![file("O.java", nested, &nested1, &nested_s)],
            ("O.java", LEFT, "an implicit `super()` in the subclass `O.S` (line 9)"),
        ),
        (
            "private constructor in the same top-level class",
            vec![file("O.java", &private, &private1, &private_s)],
            ("O.java", LEFT, "an implicit `super()` in the subclass `O.S` (line 9)"),
        ),
        (
            "same package",
            vec![changes("p/A.java", &p(A0), &p(A1)), new("p/S.java", &p(NO_CONSTRUCTOR))],
            ("p/S.java", LEFT, IMPLICIT_2),
        ),
        (
            "import",
            vec![changes("p/A.java", public, &public1), new("q/S.java", imported)],
            ("q/S.java", LEFT, IMPLICIT_3),
        ),
        (
            "test of the module",
            vec![
                changes("src/main/java/p/A.java", &p(A0), &p(A1)),
                new("src/test/java/p/S.java", &p(NO_CONSTRUCTOR)),
            ],
            ("src/test/java/p/S.java", LEFT, IMPLICIT_2),
        ),
        (
            "unseen interface",
            vec![a0(), new("S.java", "class S extends A implements Runnable {\n}\n")],
            ("S.java", LEFT, IMPLICIT_1),
        ),
        (
            "local class",
            vec![a0(), new("T.java", in_method)],
            ("T.java", LEFT, "an implicit `super()` in the subclass `T.S` (line 3)"),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

#[test]
fn each_kind_of_call_has_its_own_finding() {
    let both = "class A {\n    A() {}\n    A(int n) {}\n}\n";
    let calls = "class S extends A {\n    S() {}\n    S(int n) { super(n); }\n}\n";
    let files = [changes("A.java", both, A2), new("S.java", calls)];
    let explicit = "`super(..)` with 1 argument in the subclass `S` (line 3)";
    for (side, x, y) in SIDES {
        let merged: Vec<String> = files.iter().map(|f| merged("both", f)).collect();
        let got: Vec<String> = findings(&files, &merged, side)
            .into_iter()
            .map(|f| f.message)
            .collect();
        let mut want = [
            format!("{x} {TAKES_2}, but {y} added {explicit}"),
            format!("{x} {LEFT}, but {y} added {IMPLICIT_2}"),
        ];
        want.sort();
        assert_eq!(got, want);
    }
}

/// `arity.rs` reports those, in its own words.
#[test]
fn an_explicit_call_that_arity_reports_is_not_repeated() {
    let s = "class S extends A {\n    S() { super(1); }\n}\n";
    let p = |text: &str| format!("package p;\n{text}");
    let gap = "\nclass M {\n    int m;\n}\n";
    for (name, files) in [
        (
            "same file",
            vec![file(
                "A.java",
                &format!("{A}{gap}"),
                &format!("{A2}{gap}"),
                &format!("{A}{gap}{s}"),
            )],
        ),
        (
            "same package",
            vec![changes("p/A.java", &p(A), &p(A2)), new("p/S.java", &p(s))],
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
fn a_call_that_still_fits_is_not_reported() {
    let with = |list: &str| format!("class A {{\n    {list}\n}}\n");
    let inner = |list: &str| {
        format!("class O {{\n    class A {{\n        A({list}) {{}}\n    }}\n\n    int o;\n\n    // S\n}}\n")
    };
    let inner_s = replaced(&inner(""), "// S\n", "// S\n    class S extends A {}\n");
    let this = "class S extends A {\n    S() { this(1); }\n    S(int n) { super(n, 2); }\n}\n";
    let s = "class S extends A {\n    S() { super(1); }\n}\n";
    no_finding(vec![
        (
            "another constructor takes it",
            vec![
                changes("A.java", A, &with("A(int n, int m) {}\n    A(String s) {}")),
                new("S.java", s),
            ],
        ),
        (
            "varargs",
            vec![
                changes("A.java", A, &with("A(int n, int... m) {}")),
                new("S.java", s),
            ],
        ),
        (
            "varargs, implicit",
            vec![
                changes("A.java", A0, &with("A(int... n) {}")),
                new("S.java", EMPTY),
            ],
        ),
        (
            "an overload without parameters",
            vec![
                changes("A.java", A0, &with("A() {}\n    A(int n) {}")),
                new("S.java", NO_CONSTRUCTOR),
            ],
        ),
        (
            "this(..)",
            vec![
                changes(
                    "A.java",
                    &with("A() {}\n    A(int n, int m) {}"),
                    &with("A(int n, int m) {}"),
                ),
                new("S.java", this),
            ],
        ),
        (
            "only a type changed",
            vec![changes("A.java", A, &with("A(long n) {}")), new("S.java", s)],
        ),
        (
            "receiver parameter",
            vec![file("O.java", &inner(""), &inner("O O.this"), &inner_s)],
        ),
        (
            "only implements the name",
            vec![a0(), new("S.java", "class S extends Z implements A {\n}\n")],
        ),
        (
            "no subclass",
            vec![a0(), new("S.java", "class S<T extends A> {\n}\n")],
        ),
    ]);
}

#[test]
fn an_uncertain_base_class_is_not_reported() {
    let p = |text: &str| format!("package p;\n{text}");
    let pa = || changes("p/A.java", &p(A0), &p(A1));
    let qualified = replaced(NO_CONSTRUCTOR, "extends A", "extends p.A");
    let elsewhere = "package p;\nimport q.A;\nclass S extends A {\n}\n";
    let any = "package q;\nimport p.*;\nclass S extends A {\n}\n";
    let unnamed_import = "import q.A;\nclass S extends A {\n}\n";
    let param = "class S<A> {\n    class T extends A {}\n}\n";
    let unseen = "class B extends Far {\n    static class S extends A {}\n}\n";
    let anonymous =
        "class B {\n    Object o = new Far() {\n        class S extends A {}\n    };\n}\n";
    let own = "class B {\n    static class A {}\n    static class S extends A {}\n}\n";
    let twice = |a: &str| format!("{a}\nclass M {{\n    static class A {{}}\n}}\n");
    let hidden = |a: &str| format!("class O {{\n    static {a}}}\n");
    no_finding(vec![
        (
            "not in the merge",
            vec![
                changes("Z.java", "class Z {}\n", "class Z { Z(int n) {} }\n"),
                new("S.java", NO_CONSTRUCTOR),
            ],
        ),
        (
            "declared twice",
            vec![changes("A.java", &twice(A0), &twice(A1)), new("S.java", NO_CONSTRUCTOR)],
        ),
        (
            "declared in another file too",
            vec![pa(), same("q/A.java", "package q;\nclass A {}\n"), new("p/S.java", &p(NO_CONSTRUCTOR))],
        ),
        ("the subclass's own nested class", vec![a0(), new("B.java", own)]),
        ("nested, out of scope", vec![changes("O.java", &hidden(A0), &hidden(A1)), new("S.java", NO_CONSTRUCTOR)]),
        ("qualified", vec![pa(), new("p/S.java", &p(&qualified))]),
        ("imported from elsewhere", vec![pa(), new("p/S.java", elsewhere)]),
        ("imported from elsewhere, no package", vec![a0(), new("S.java", unnamed_import)]),
        ("imported with .*", vec![pa(), new("q/S.java", any)]),
        ("another package", vec![pa(), new("q/S.java", &replaced(&p(NO_CONSTRUCTOR), "p;", "q;"))]),
        ("package and none", vec![a0(), new("p/S.java", &p(NO_CONSTRUCTOR))]),
        ("type parameter", vec![a0(), new("S.java", param)]),
        (
            "another source root",
            vec![
                changes("x/src/main/java/p/A.java", &p(A0), &p(A1)),
                new("y/src/main/java/p/S.java", &p(NO_CONSTRUCTOR)),
            ],
        ),
        ("another directory, no package", vec![changes("x/A.java", A0, A1), new("y/S.java", NO_CONSTRUCTOR)]),
        ("outer class with an unseen supertype", vec![a0(), new("B.java", unseen)]),
        ("in an anonymous class of an unseen type", vec![a0(), new("B.java", anonymous)]),
    ]);
}

#[test]
fn a_java_file_that_cannot_be_parsed_stops_the_check() {
    for (name, text) in [
        ("with a package", "package z;\nclass Z { void ( }\n"),
        ("the default package", "class A { void ( }\n"),
    ] {
        let files = [a0(), new("S.java", NO_CONSTRUCTOR), same("Z.java", text)];
        let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        for (side, ..) in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{name}");
        }
    }
}

#[test]
fn a_statement_before_super_is_not_misread() {
    let s = "class S extends A {\n    S() { int n = 1; super(n, 2); }\n}\n";
    let files = [a0(), new("S.java", s)];
    let merged: Vec<String> = files.iter().map(|f| merged("late", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files, &merged, side), []);
    }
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
        "NoArgsConstructor(force = true)",
    ] {
        let on = |text: &str| format!("@{annotation}\n{text}");
        no_finding(vec![
            (
                annotation,
                vec![changes("A.java", &on(A0), &on(A1)), new("S.java", NO_CONSTRUCTOR)],
            ),
            (
                annotation,
                vec![changes("A.java", A0, &on(A1)), new("S.java", NO_CONSTRUCTOR)],
            ),
            (annotation, vec![a0(), new("S.java", &on(NO_CONSTRUCTOR))]),
        ]);
    }
    let other = format!("@Deprecated\n{NO_CONSTRUCTOR}");
    assert_found(
        "another annotation",
        &[a0(), new("S.java", &other)],
        &[("S.java", LEFT, IMPLICIT_1)],
    );
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let private = "class A {\n    private A() {}\n}\n";
    let private1 = replaced(private, "A()", "A(int n)");
    let protected = "package p;\npublic class A {\n    A() {}\n}\n";
    let protected1 = replaced(protected, "A()", "A(int n)");
    let imported = "package q;\nimport p.A;\nclass S extends A {\n}\n";
    let t = replaced(NO_CONSTRUCTOR, "S", "T");
    no_finding(vec![
        (
            "both on the side that changes the constructors",
            vec![
                a0(),
                changes("S.java", "", NO_CONSTRUCTOR),
                new("Z.java", "class Z {}\n"),
            ],
        ),
        (
            "both on the other side",
            vec![
                extends("A.java", A0, A1),
                new("S.java", NO_CONSTRUCTOR),
                changes("Z.java", "", "class Z {}\n"),
            ],
        ),
        (
            "that side has a broken subclass",
            vec![a0(), same("T.java", &t), new("S.java", NO_CONSTRUCTOR)],
        ),
        (
            "broken in base",
            vec![
                a(),
                extends("S.java", NO_CONSTRUCTOR, &format!("{NO_CONSTRUCTOR}// S\n")),
            ],
        ),
        (
            "broken on the side that adds it",
            vec![a(), new("S.java", NO_CONSTRUCTOR)],
        ),
        (
            "private in another file",
            vec![changes("A.java", private, &private1), new("S.java", NO_CONSTRUCTOR)],
        ),
        (
            "package-private in another package",
            vec![changes("p/A.java", protected, &protected1), new("q/S.java", imported)],
        ),
        (
            "both sides changed the constructors",
            vec![file("A.java", A0, A1, A1), new("S.java", NO_CONSTRUCTOR)],
        ),
        (
            "the subclass was there and is updated",
            vec![
                a0(),
                changes("S.java", EMPTY, &replaced(EMPTY, "{}", "{ super(1); }")),
                new("Z.java", "class Z {\n}\n"),
            ],
        ),
    ]);
}

#[test]
fn a_merge_that_kept_the_old_constructor_or_dropped_the_call_is_not_reported() {
    let files = bead();
    for (name, merged) in [("constructor", [A, S]), ("call", [A2, B])] {
        let merged = merged.map(String::from);
        for (side, ..) in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{name}");
        }
    }
}

#[test]
fn a_change_of_anything_else_is_not_reported() {
    let body = replaced(A0, "{}", "{ int n = 1; }");
    let method = replaced(A0, "{}\n", "{}\n    void run(int n) {}\n");
    no_finding(vec![
        ("body", vec![changes("A.java", A0, &body), new("S.java", EMPTY)]),
        ("method", vec![changes("A.java", A0, &method), new("S.java", EMPTY)]),
        (
            "a new A(..)",
            vec![
                changes("A.java", A0, &replaced(A0, "{}\n", "{}\n    A a = new A();\n")),
                new("S.java", EMPTY),
            ],
        ),
    ]);
}
