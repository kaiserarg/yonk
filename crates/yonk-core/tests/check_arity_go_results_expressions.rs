//! A Go function whose number of results one side changed, and a call that the
//! other side uses as an operand, which is one value (bead yonk-1lp83.184).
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
    /// Text that the changing side has in the place of `{O}`, as the merge
    /// does; base and the other side have none.
    own: &'a str,
}

const ONE: &str = "int { return 1 }";
const TWO: &str = "(int, error) { return 1, nil }";
const GO_MOD: (&str, &str) = ("go.mod", "module m\n\ngo 1.21\n");

/// The bead's texts to the letter.
const BEAD: Case = Case {
    name: "the bead's",
    files: &[
        GO_MOD,
        ("a.go", "package m\n\nfunc Load() {R}\n"),
        ("b.go", "package m\n{O}{C}"),
    ],
    symbol: "Load",
    old: ONE,
    new: TWO,
    call: "\nfunc U() int {\n\treturn Load() + 1\n}\n",
    own: "",
};

/// A function that takes an argument, so that `Load(1)` may be a conversion.
const ARG: Case = Case {
    files: &[
        ("a.go", "package m\n\nfunc Load(n int) {R}\n"),
        ("b.go", "package m\n{O}{C}"),
    ],
    ..BEAD
};

const PKG: (&str, &str) = ("pkg/p.go", "package pkg\n\nfunc Load() {R}\n");

/// A call through an import of a package in the merge.
const IMPORTED: Case = Case {
    files: &[
        GO_MOD,
        PKG,
        ("u/u.go", "package u\n\nimport \"m/pkg\"\n\nvar _ pkg.T\n{O}{C}"),
    ],
    call: "func U() int { return pkg.Load() + 1 }\n",
    ..BEAD
};

/// A method; other types have a `Get` with other results.
const METHOD: Case = Case {
    files: &[(
        "p.go",
        "package p\n\ntype K struct{}\ntype L struct{}\ntype I interface{ Get() int }\n\n\
         func (k K) Get() {R}\nfunc (l L) Get() int { return 1 }\n{O}{C}",
    )],
    symbol: "Get",
    call: "func U(k K) int { return k.Get() + 1 }\n",
    ..BEAD
};

/// A file: its path, and its text in base, with the results changed, with
/// the call added, and with both.
type Versions<'a> = (&'a str, [String; 4]);

fn versions<'a>(case: &Case<'a>) -> Vec<Versions<'a>> {
    case.files
        .iter()
        .map(|&(path, text)| {
            let fill = |results: &str, own: &str, call: &str| {
                let src = text
                    .replace("{R}", results)
                    .replace("{O}", own)
                    .replace("{C}", call);
                if let Some(lang) = Language::from_path(Path::new(path)) {
                    let parsed = parse_entities(lang, &src);
                    assert!(parsed.is_ok(), "{}: {path}: {parsed:?}\n{src}", case.name);
                }
                src
            };
            let texts = [
                fill(case.old, "", ""),
                fill(case.new, case.own, ""),
                fill(case.old, "", case.call),
                fill(case.new, case.own, case.call),
            ];
            (path, texts)
        })
        .collect()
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

/// One finding, in the last file, that counts one operand.
fn one_finding(cases: &[Case]) {
    for case in cases {
        let (path, _) = case.files.last().expect("a file");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = check(case, side);
            let [(in_path, symbol, by, message)] = found.as_slice() else {
                panic!("{} ({side:?} changed the results): {found:?}", case.name);
            };
            assert_eq!(
                (in_path.as_str(), symbol.as_str(), *by),
                (*path, case.symbol, side),
                "{}",
                case.name
            );
            let added = "added 1 call used as an operand for 1 result";
            assert!(message.contains(added), "{}: {message}", case.name);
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
fn the_case_of_the_bead_is_reported() {
    for (side, changer, caller) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let message = format!(
            "{changer} changed `Load` to return 2 results, but {caller} added 1 call used as an \
             operand for 1 result that the merge kept"
        );
        assert_eq!(
            check(&BEAD, side),
            [("b.go".to_string(), "Load".to_string(), side, message)]
        );
    }
}

/// One finding per file, whatever the uses; a method's names the lines.
#[test]
fn the_message_counts_the_uses() {
    for (case, call, added) in [
        (BEAD, "func U() int { return Load() + Load() }\n", "2 calls used as an operand for 1 result that the merge kept"),
        (BEAD, "func U() int {\n\tx := Load()\n\treturn Load() + x\n}\n", "2 uses for 1 result that the merge kept"),
        (BEAD, "func U() int {\n\tx := Load()\n\treturn x\n}\n", "1 assignment for 1 result that the merge kept"),
        (METHOD, "func U(k K) int {\n\tx := k.Get()\n\treturn k.Get() + x\n}\n", "2 uses for 1 result that the merge kept (lines 10, 11)"),
    ] {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = check(&Case { call, ..case }, side);
            let [(.., message)] = found.as_slice() else {
                panic!("{call}: {found:?}");
            };
            assert!(message.ends_with(&format!(" added {added}")), "{message}");
        }
    }
}

#[rustfmt::skip]
#[test]
fn an_operand_is_reported() {
    let boolean = Case { old: "bool { return true }", new: "(bool, error) { return true, nil }", ..BEAD };
    let pointer = Case { old: "*int { return nil }", new: "(*int, error) { return nil, nil }", ..BEAD };
    let channel = Case { old: "chan int { return nil }", new: "(chan int, error) { return nil, nil }", ..BEAD };
    let error = Case { old: "error { return nil }", ..BEAD };
    one_finding(&[
        Case { name: "on the right", call: "func U() int { return 1 + Load() }\n", ..BEAD },
        Case { name: "in parentheses", call: "func U() int { return ((Load() /* c */)) + 1 }\n", ..BEAD },
        Case { name: "nested", call: "func U() int { return 2 * (3 - Load()) }\n", ..BEAD },
        Case { name: "-Load()", call: "func U() int { return -Load() }\n", ..BEAD },
        Case { name: "!Load()", call: "func U() bool { return !Load() }\n", ..boolean },
        Case { name: "a && Load()", call: "func U(a bool) bool { return a && Load() }\n", ..boolean },
        Case { name: "*Load()", call: "func U() int { return *Load() }\n", ..pointer },
        Case { name: "<-Load()", call: "func U() int { return <-Load() }\n", ..channel },
        Case { name: "v, ok := <-Load()", call: "func U() { v, ok := <-Load(); use(v, ok) }\n", ..channel },
        Case { name: "in a condition", call: "func U() { if Load() != nil { use() } }\n", ..error },
        Case { name: "in an argument", call: "func U() { g(Load() + 1) }\n", ..BEAD },
        Case { name: "in an assigned value", call: "func U() { x := Load() + 1; use(x) }\n", ..BEAD },
        Case { name: "at package level", call: "var x = Load() + 1\n", ..BEAD },
        Case { name: "only result removed", new: "{}", ..BEAD },
        Case { name: "with an argument", call: "func U() int { return Load(1) + 1 }\n", ..ARG },
        Case { name: "before a local of its name", call: "func U() { x := Load() + 1; Load := 2; use(x, Load) }\n", ..BEAD },
        Case { name: "before a local type of its name", call: "func U() { x := Load(1) + 1; type Load int; use(x) }\n", ..ARG },
        Case { name: "beside a function with a local type of its name", call: "func T() { type Load int }\nfunc U() int { return Load(1) + 1 }\n", ..ARG },
        Case { name: "through an import", ..IMPORTED },
        Case { name: "a method", ..METHOD },
        Case { name: "a method, in parentheses", call: "func U(k *K) int { return -(k.Get()) }\n", ..METHOD },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_that_may_take_every_result_is_not_judged() {
    no_finding(&[
        Case { name: "returned", call: "func U() int { return Load() }\n", ..BEAD },
        Case { name: "passed on", call: "func U() { g(Load()) }\n", ..BEAD },
        Case { name: "passed on in an operand", call: "func U() int { return g(Load()) + 1 }\n", ..BEAD },
        Case { name: "a method, returned", call: "func U(k K) int { return k.Get() }\n", ..METHOD },
        Case { name: "a method, passed on", call: "func U(k K) { g(k.Get()) }\n", ..METHOD },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_statement_is_not_judged() {
    no_finding(&[
        Case { name: "statement", call: "func U() { Load() }\n", ..BEAD },
        Case { name: "go", call: "func U() { go Load() }\n", ..BEAD },
        Case { name: "defer", call: "func U() { defer Load() }\n", ..BEAD },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_shadowed_name_is_not_judged() {
    no_finding(&[
        Case { name: "a parameter", call: "func U(Load func() int) int { return Load() + 1 }\n", ..BEAD },
        Case { name: "an earlier local", call: "func U() int { Load := func() int { return 1 }; return Load() + 1 }\n", ..BEAD },
        Case { name: "a local type", call: "func U() int { type Load int; return int(Load(1) + 1) }\n", ..ARG },
        Case { name: "a local alias", call: "func U() int { type Load = int; return Load(1) + 1 }\n", ..ARG },
        Case { name: "a type parameter", call: "func U[Load ~int]() int { return int(Load(1) + 1) }\n", ..ARG },
        Case { name: "one of two type parameters", call: "func U[T any, Load ~int]() int { return int(Load(1) + 1) }\n", ..ARG },
        Case { name: "a parameter named like the package", call: "func U(pkg T) int { return pkg.Load() + 1 }\n", ..IMPORTED },
        Case { name: "a local named like the package", call: "func U() int { pkg := T{}; return pkg.Load() + 1 }\n", ..IMPORTED },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_function_of_another_package_is_not_judged() {
    no_finding(&[
        Case { name: "an import from outside the merge", files: &[GO_MOD, PKG, ("u/u.go", "package u\n\nimport \"ex.com/other/pkg\"\n\nvar _ pkg.T\n{C}")], ..IMPORTED },
        Case { name: "a dot import from outside the merge", files: &[GO_MOD, PKG, ("u/u.go", "package u\n\nimport . \"ex.com/other/pkg\"\n\nvar _ T\n{C}")], call: "func U() int { return Load() + 1 }\n", ..IMPORTED },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_method_of_an_uncertain_receiver_is_not_judged() {
    no_finding(&[
        Case { name: "another type", call: "func U(k L) int { return k.Get() + 1 }\n", ..METHOD },
        Case { name: "an interface", call: "func U(k I) int { return k.Get() + 1 }\n", ..METHOD },
        Case { name: "a call result", call: "func U() int { return mk().Get() + 1 }\n", ..METHOD },
        Case { name: "bound twice", call: "func U(k K) int { { k := mk(); use(k.Get() + 1) }; return 1 }\n", ..METHOD },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_use_that_breaks_nothing_new_is_no_finding() {
    let in_base = ("b.go", "package m\n\nfunc V() int { return Load() + 1 }\n{C}");
    no_finding(&[
        Case { name: "on the changing side only", own: "func V() int { return Load() + 1 }\n", call: "func U() {}\n", ..BEAD },
        Case { name: "on both sides", own: "func V() int { return Load() + 1 }\n", ..BEAD },
        Case { name: "broken by the changing side", files: &[BEAD.files[0], BEAD.files[1], in_base], call: "func U() {}\n", ..BEAD },
        Case { name: "broken in base", old: TWO, new: "(int, error, bool) { return 1, nil, true }", files: &[BEAD.files[0], BEAD.files[1], in_base], call: "func U() {}\n", ..BEAD },
        Case { name: "broken by the calling side", old: TWO, new: ONE, ..BEAD },
        Case { name: "result type changed", new: "int64 { return 1 }", ..BEAD },
        Case { name: "result named", new: "(n int) { return 1 }", ..BEAD },
    ]);
}

/// The merge resolved to the old signature: the call is right.
#[test]
fn a_merge_that_kept_the_old_results_is_no_finding() {
    let load = |results: &str| format!("package m\n\nfunc Load() {results}\n");
    let (one, two) = (load(ONE), load(TWO));
    let base = "package m\n";
    let call = format!("{base}{}", BEAD.call);
    for (merged, findings) in [(&one, 0), (&two, 1)] {
        let files = [
            FileVersions {
                path: "a.go",
                base: &one,
                ours: &two,
                theirs: &one,
                merged,
            },
            FileVersions {
                path: "b.go",
                base,
                ours: base,
                theirs: &call,
                merged: &call,
            },
        ];
        let found = check_merge(&files);
        let arity = found
            .iter()
            .filter(|f| f.kind == FindingKind::ArityMismatch);
        assert_eq!(arity.count(), findings, "{found:?}");
    }
}
