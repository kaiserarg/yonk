//! A Go function whose number of results one side changed, and a call that
//! the other side assigns to the old number of variables (bead yonk-39vek).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One side replaces `old` (the `{R}` of the texts) by `new`; the other puts
/// `call` in the place of `{C}`, which is empty before.
#[derive(Clone, Copy)]
struct Case<'a> {
    name: &'a str,
    /// Path and text; the last file has the call.
    files: &'a [(&'a str, &'a str)],
    symbol: &'a str,
    old: &'a str,
    new: &'a str,
    call: &'a str,
}

/// The case of the bead.
const LOCAL: Case = Case {
    name: "",
    files: &[(
        "x.go",
        "package p\n\nfunc k() {R}\n\nfunc pad() {\n\tone()\n\ttwo()\n}\n{C}",
    )],
    symbol: "k",
    old: "int { return 1 }",
    new: "(int, error) { return 1, nil }",
    call: "\nfunc h() {\n\tx := k()\n\tuse(x)\n}\n",
};

const UTIL: (&str, &str) = ("util/util.go", "package util\n\nfunc K() {R}\n");

/// A call through an import of a package in the merge.
const IMPORTED: Case = Case {
    files: &[
        UTIL,
        (
            "cmd/main.go",
            "package main\n\nimport \"example.com/m/util\"\n\nfunc pad() { util.Other() }\n{C}",
        ),
    ],
    symbol: "K",
    call: "\nfunc h() {\n\tx := util.K()\n\tuse(x)\n}\n",
    ..LOCAL
};

/// A file: its path, and its text in base, with the results changed, with
/// the call added, and with both.
type Versions<'a> = (&'a str, [String; 4]);

fn versions<'a>(case: &Case<'a>) -> Vec<Versions<'a>> {
    case.files
        .iter()
        .map(|&(path, text)| {
            let fill = |results: &str, call: &str| {
                let src = text.replace("{R}", results).replace("{C}", call);
                assert_parses(case.name, path, &src);
                src
            };
            let texts = [
                fill(case.old, ""),
                fill(case.new, ""),
                fill(case.old, case.call),
                fill(case.new, case.call),
            ];
            (path, texts)
        })
        .collect()
}

fn assert_parses(name: &str, path: &str, src: &str) {
    let lang = Language::from_path(Path::new(path)).expect("a known language");
    let parsed = parse_entities(lang, src);
    assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
}

/// The arity findings, as (path, symbol, side, message), when `side` changed
/// the results.
fn check(case: &Case, side: MergeSide) -> Vec<(String, String, MergeSide, String)> {
    let files = versions(case);
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, results, call, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (results, call),
                MergeSide::Theirs => (call, results),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::ArityMismatch)
        .map(|f| {
            let side = f.side.expect("the changing side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

fn one_finding(cases: &[Case]) {
    for case in cases {
        let (path, _) = case.files.last().expect("a file");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found: Vec<_> = check(case, side)
                .into_iter()
                .map(|(path, symbol, side, _)| (path, symbol, side))
                .collect();
            assert_eq!(
                found,
                [(path.to_string(), case.symbol.to_string(), side)],
                "{} ({side:?} changed the results)",
                case.name
            );
        }
    }
}

/// No finding, and both sides really change something.
fn no_finding(cases: &[Case]) {
    for case in cases {
        let files = versions(case);
        assert!(
            files.iter().any(|(_, t)| t[0] != t[2]) && files.iter().any(|(_, t)| t[0] != t[1]),
            "{}: a side changes nothing",
            case.name
        );
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                check(case, side),
                [],
                "{} ({side:?} changed the results)",
                case.name
            );
        }
    }
}

#[test]
fn the_message_counts_results() {
    for (side, changer, caller) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let message = format!(
            "{changer} changed `k` to return 2 results, but {caller} added 1 assignment for \
             1 result that the merge kept"
        );
        assert_eq!(
            check(&LOCAL, side),
            [("x.go".to_string(), "k".to_string(), side, message)]
        );
    }
}

#[rustfmt::skip]
#[test]
fn a_call_for_the_old_results_is_reported() {
    let two = "(int, error) { return 1, nil }";
    let one = "int { return 1 }";
    one_finding(&[
        Case { name: "result added", ..LOCAL },
        Case { name: "result removed", old: two, new: one, call: "func h() { x, err := k(); use(x, err) }\n", ..LOCAL },
        Case { name: "only result removed", new: "{}", ..LOCAL },
        Case { name: "x = k()", call: "func h(x int) { x = k() }\n", ..LOCAL },
        Case { name: "x, y = k()", old: two, new: one, call: "func h(x int, y error) { x, y = k() }\n", ..LOCAL },
        Case { name: "a field", call: "func h(t *T) { t.x = k() }\n", ..LOCAL },
        Case { name: "_ = k()", call: "func h() { _ = k() }\n", ..LOCAL },
        Case { name: "x, _ := k()", old: two, new: one, call: "func h() { x, _ := k(); use(x) }\n", ..LOCAL },
        Case { name: "var x = k()", call: "func h() { var x = k(); use(x) }\n", ..LOCAL },
        Case { name: "var x int = k()", call: "func h() { var x int = k(); use(x) }\n", ..LOCAL },
        Case { name: "var x, err = k()", old: two, new: one, call: "func h() { var x, err = k(); use(x, err) }\n", ..LOCAL },
        Case { name: "package-level var", call: "var x = k()\n", ..LOCAL },
        Case { name: "var group", call: "var (\n\tz = 1\n\tx = k()\n)\n", ..LOCAL },
        Case { name: "in an if", call: "func h() { if x := k(); x > 0 {} }\n", ..LOCAL },
        Case { name: "named results", old: "(a int) { return 1 }", new: "(a, b int) { return 1, 2 }", ..LOCAL },
        Case { name: "a function result", old: "func() (int, error) { return nil }", ..LOCAL },
        Case { name: "comments are no variables", call: "func h() { x /* a */ := /* b */ k() // c\n use(x) }\n", ..LOCAL },
        Case { name: "k := k()", call: "func h() { k := k(); use(k) }\n", ..LOCAL },
        Case { name: "before a local of its name", call: "func h() { x := k(); k := 2; use(x, k) }\n", ..LOCAL },
        Case { name: "a call as its argument", files: &[("x.go", "package p\n\nfunc k(n int) {R}\n{C}")], call: "func h() { x := k(g()); use(x) }\n", ..LOCAL },
        Case { name: "spread arguments", files: &[("x.go", "package p\n\nfunc k(n ...int) {R}\n{C}")], call: "func h(xs []int) { x := k(xs...); use(x) }\n", ..LOCAL },
        Case { name: "beside a call statement", files: &[("x.go", "package p\n\nfunc k() {R}\n\nfunc pad() { k() }\n{C}")], ..LOCAL },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_through_an_import_is_reported() {
    one_finding(&[
        Case { name: "import", ..IMPORTED },
        Case { name: "result removed", old: "(int, error) { return 1, nil }", new: "int { return 1 }", call: "func h() { x, err := util.K(); use(x, err) }\n", ..IMPORTED },
        Case { name: "alias", files: &[UTIL, ("cmd/main.go", "package main\n\nimport u \"example.com/m/util\"\n\nfunc pad() { u.Other() }\n{C}")], call: "func h() { x := u.K(); use(x) }\n", ..IMPORTED },
        Case { name: "a local named like the function", call: "func h(K int) { x := util.K(); use(x) }\n", ..IMPORTED },
        Case { name: "util := util.K()", call: "func h() { util := util.K(); use(util) }\n", ..IMPORTED },
    ]);
}

#[rustfmt::skip]
#[test]
fn other_uses_are_not_judged() {
    no_finding(&[
        Case { name: "call statement", call: "func h() { k() }\n", ..LOCAL },
        Case { name: "go and defer", call: "func h() { go k(); defer k() }\n", ..LOCAL },
        Case { name: "passed on, statement", call: "func h() { g(k()) }\n", ..LOCAL },
        Case { name: "passed on, assigned", call: "func h() { x := g(k()); use(x) }\n", ..LOCAL },
        Case { name: "returned", call: "func h() int { return k() }\n", ..LOCAL },
        Case { name: "x += k()", call: "func h(x int) { x += k() }\n", ..LOCAL },
        Case { name: "one of two values", call: "func h() { a, b := k(), 1; use(a, b) }\n", ..LOCAL },
        Case { name: "an operand", call: "func h() { x := k() + 1; use(x) }\n", ..LOCAL },
        Case { name: "a selector", call: "func h() { x := k().f; use(x) }\n", ..LOCAL },
        Case { name: "ranged over", call: "func h() { for x := range k() { use(x) } }\n", ..LOCAL },
        Case { name: "a function literal", call: "func h() { x := func() int { return 1 }(); use(x) }\n", ..LOCAL },
        Case { name: "no value", call: "func h() { var x int; use(x) }\n", ..LOCAL },
        Case { name: "fits the new results", call: "func h() { x, err := k(); use(x, err) }\n", ..LOCAL },
        Case { name: "result named", new: "(n int) { return 1 }", ..LOCAL },
        Case { name: "result type changed", new: "string { return \"\" }", ..LOCAL },
        Case { name: "a method", files: &[("x.go", "package p\n\nfunc (t T) k() {R}\n{C}")], call: "func h(t T) { x := t.k(); use(x) }\n", ..LOCAL },
    ]);
}

#[rustfmt::skip]
#[test]
fn hidden_and_foreign_names_are_not_judged() {
    no_finding(&[
        Case { name: "a parameter", call: "func h(k func() int) { x := k(); use(x) }\n", ..LOCAL },
        Case { name: "an earlier local", call: "func h() { k := func() int { return 1 }; x := k(); use(x) }\n", ..LOCAL },
        Case { name: "a parameter named like the package", call: "func h(util T) { x := util.K(); use(x) }\n", ..IMPORTED },
        Case { name: "a local named like the package", call: "func h() { util := T{}; x := util.K(); use(x) }\n", ..IMPORTED },
        Case { name: "a package outside the merge", files: &[UTIL, ("cmd/main.go", "package main\n\nimport \"example.com/other/lib\"\n\nfunc pad() { lib.Other() }\n{C}")], call: "func h() { x := lib.K(); use(x) }\n", ..IMPORTED },
    ]);
}

/// The parameter check reads the same names: a local that hides the package
/// hides its functions there too.
#[rustfmt::skip]
#[test]
fn a_hidden_package_hides_its_parameters() {
    let files = &[
        ("util/util.go", "package util\n\nfunc K({R}) {}\n"),
        IMPORTED.files[1],
    ];
    let case = Case { files, old: "a int", new: "a, b int", ..IMPORTED };
    one_finding(&[Case { name: "the package", call: "func h() { util.K(1) }\n", ..case }]);
    no_finding(&[Case { name: "a parameter", call: "func h(util T) { util.K(1) }\n", ..case }]);
}

/// `package util` of the directory `a/util`, which one side changes.
const A_UTIL: (&str, &str) = ("a/util/util.go", "package util\n\nfunc K() {R}\n");
/// Another `package util` with a `K` of its own, which no side changes.
const B_UTIL: (&str, &str) = (
    "b/util/util.go",
    "package util\n\nfunc K() int { return 1 }\n",
);

/// Two directories may hold packages of one name, and one directory a package
/// and its external tests: a function is that of its directory and package
/// name (bead yonk-3n6u9).
#[rustfmt::skip]
#[test]
fn a_function_of_the_same_directory_and_package_is_reported() {
    let import_a = ("cmd/main.go", "package main\n\nimport \"example.com/m/a/util\"\n\nfunc pad() { util.Other() }\n{C}");
    one_finding(&[
        Case { name: "another main package has its own", files: &[("cmd/b/main.go", "package main\n\nfunc k() int { return 1 }\n"), ("cmd/a/main.go", "package main\n\nfunc k() {R}\n\nfunc pad() {}\n{C}")], ..LOCAL },
        Case { name: "another imported package has its own", files: &[A_UTIL, B_UTIL, import_a], ..IMPORTED },
        Case { name: "two files of a directory", files: &[("p/a.go", "package p\n\nfunc k() {R}\n"), ("p/b.go", "package p\n\nfunc pad() {}\n{C}")], ..LOCAL },
        Case { name: "two files of the root", files: &[("a.go", "package p\n\nfunc k() {R}\n"), ("b.go", "package p\n\nfunc pad() {}\n{C}")], ..LOCAL },
        Case { name: "the external tests have their own", files: &[("util/util_test.go", "package util_test\n\nfunc K() int { return 1 }\n"), ("util/util.go", "package util\n\nfunc K() {R}\n\nfunc pad() {}\n{C}")], call: "\nfunc h() {\n\tx := K()\n\tuse(x)\n}\n", ..IMPORTED },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_function_of_another_directory_or_package_is_not_judged() {
    let import_b = ("cmd/main.go", "package main\n\nimport \"example.com/m/b/util\"\n\nfunc pad() { util.Other() }\n{C}");
    no_finding(&[
        Case { name: "another main package", files: &[("cmd/a/main.go", "package main\n\nfunc k() {R}\n"), ("cmd/b/main.go", "package main\n\nfunc pad() {}\n{C}")], ..LOCAL },
        Case { name: "another imported package", files: &[A_UTIL, B_UTIL, import_b], ..IMPORTED },
        Case { name: "another imported package, its function outside the merge", files: &[A_UTIL, ("b/util/util.go", "package util\n\nfunc Other() {}\n"), import_b], ..IMPORTED },
        Case { name: "the external tests", files: &[("util/util.go", "package util\n\nfunc K() {R}\n"), ("util/util_test.go", "package util_test\n\nfunc pad() {}\n{C}")], call: "\nfunc h() {\n\tx := K()\n\tuse(x)\n}\n", ..IMPORTED },
    ]);
}

/// The parameter check keys functions the same way.
#[rustfmt::skip]
#[test]
fn parameters_are_those_of_the_directory() {
    let case = Case { old: "a int", new: "a, b int", call: "func h() { k(1) }\n", ..LOCAL };
    one_finding(&[Case { name: "another main package has its own", files: &[("cmd/b/main.go", "package main\n\nfunc k(a int) {}\n"), ("cmd/a/main.go", "package main\n\nfunc k({R}) {}\n\nfunc pad() {}\n{C}")], ..case }]);
    no_finding(&[Case { name: "another main package", files: &[("cmd/a/main.go", "package main\n\nfunc k({R}) {}\n"), ("cmd/b/main.go", "package main\n\nfunc pad() {}\n{C}")], ..case }]);
}
