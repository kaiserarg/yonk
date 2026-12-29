//! A Go method whose number of results one side changed, and a call that the
//! other side assigns to the old number of variables (bead yonk-1lp83.85).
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
    old: &'a str,
    new: &'a str,
    call: &'a str,
    /// Text that the changing side has in the place of `{O}`, as the merge
    /// does; base and the other side have none.
    own: &'a str,
}

const ONE: &str = "int { return 1 }";
const TWO: &str = "(int, error) { return 1, nil }";
const GO_MOD: (&str, &str) = ("go.mod", "module ex.com/m\n\ngo 1.22\n");
const A: (&str, &str) = (
    "a/a.go",
    "package a\n\ntype K struct{}\n\nfunc (k K) Get() {R}\n",
);
const U: (&str, &str) = (
    "u/u.go",
    "package u\n\nimport \"ex.com/m/a\"\n\nvar _ a.K\n{O}{C}",
);

/// The type `K` in the package `a`, used in the package `u`.
const CASE: Case = Case {
    name: "the bead's",
    files: &[GO_MOD, A, U],
    old: ONE,
    new: TWO,
    call: "\nfunc F(k a.K) int {\n\tx := k.Get()\n\treturn x\n}\n",
    own: "",
};

/// The same in one package.
const LOCAL: Case = Case {
    files: &[(
        "p.go",
        "package p\n\ntype K struct{}\n\nfunc (k K) Get() {R}\n{O}{C}",
    )],
    call: "func F(k K) { x := k.Get(); use(x) }\n",
    ..CASE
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

/// One finding, in the last file, that names the line of the last `.Get()`.
fn one_finding(cases: &[Case]) {
    for case in cases {
        let files = versions(case);
        let (path, [.., merged]) = files.last().expect("a file");
        let at = merged.rfind(".Get()").expect("a call");
        let line = format!("(line {})", merged[..at].matches('\n').count() + 1);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = check(case, side);
            let [(in_path, symbol, by, message)] = found.as_slice() else {
                panic!("{} ({side:?} changed the results): {found:?}", case.name);
            };
            assert_eq!(
                (in_path.as_str(), symbol.as_str(), *by),
                (*path, "Get", side),
                "{}",
                case.name
            );
            assert!(message.ends_with(&line), "{}: {message}", case.name);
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
fn the_message_names_the_side_and_the_lines() {
    let twice = "\nfunc F(k a.K) int {\n\tx := k.Get()\n\ty := k.Get()\n\treturn x + y\n}\n";
    for (side, changer, caller) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        for (call, added, lines) in [
            (CASE.call, "1 assignment", "(line 8)"),
            (twice, "2 assignments", "(lines 8, 9)"),
        ] {
            let message = format!(
                "{changer} changed `Get` to return 2 results, but {caller} added {added} for \
                 1 result that the merge kept {lines}"
            );
            assert_eq!(
                check(&Case { call, ..CASE }, side),
                [("u/u.go".to_string(), "Get".to_string(), side, message)]
            );
        }
    }
}

/// The bead's texts to the letter: the other side adds the import too.
#[test]
fn the_case_of_the_bead_is_reported() {
    let files = &[GO_MOD, A, ("u/u.go", "package u\n{C}")];
    let call = "\nimport \"ex.com/m/a\"\n\nfunc F(k a.K) int {\n\tx := k.Get()\n\treturn x\n}\n";
    one_finding(&[Case {
        files,
        call,
        ..CASE
    }]);
}

#[rustfmt::skip]
#[test]
fn a_call_for_the_old_results_is_reported() {
    let ptr = ("a/a.go", "package a\n\ntype K struct{}\n\nfunc (k *K) Get() {R}\n");
    let with_l = ("a/a.go", "package a\n\ntype K struct{}\ntype L struct{}\n\nfunc (k K) Get() {R}\nfunc (l L) Get() (a, b, c int) { return }\n");
    let alias = ("u/u.go", "package u\n\nimport z \"ex.com/m/a\"\n\nvar _ z.K\n{C}");
    one_finding(&[
        Case { name: "result removed", old: TWO, new: ONE, call: "func F(k a.K) { x, err := k.Get(); use(x, err) }\n", ..CASE },
        Case { name: "only result removed", new: "{}", ..CASE },
        Case { name: "pointer parameter", call: "func F(k *a.K) { x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "pointer receiver", files: &[GO_MOD, ptr, U], ..CASE },
        Case { name: "var k a.K", call: "func F() { var k a.K; x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "var k = a.K{}", call: "func F() { var k = a.K{}; x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "k := a.K{}", call: "func F() { k := a.K{}; x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "k := &a.K{}", call: "func F() { k := &a.K{}; x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "x = k.Get()", call: "func F(k a.K, x int) { x = k.Get() }\n", ..CASE },
        Case { name: "var x = k.Get()", call: "func F(k a.K) { var x = k.Get(); use(x) }\n", ..CASE },
        Case { name: "function literal", call: "func F() { g(func(k a.K) { x := k.Get(); use(x) }) }\n", ..CASE },
        Case { name: "import alias", files: &[GO_MOD, A, alias], call: "func F(k z.K) { x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "another type has its own", files: &[GO_MOD, with_l, U], ..CASE },
        Case { name: "no go.mod", files: &[A, U], ..CASE },
        Case { name: "same package", ..LOCAL },
        Case { name: "the receiver", call: "func (k *K) F() { x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "another variable in a type's method", call: "func (l L) F(k K) { x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "a.K in a generic function", call: "func F[K any](k a.K) { x := k.Get(); use(x) }\n", ..CASE },
    ]);
}

/// Several types of the merge have a `Get`, with different result counts.
#[rustfmt::skip]
#[test]
fn a_receiver_of_another_or_unknown_type_is_not_judged() {
    let types = ("a/a.go", "package a\n\ntype K struct{}\ntype L struct{}\ntype I interface{ Get() int }\ntype S struct{ k L }\n\nfunc (k K) Get() {R}\nfunc (l L) Get() int { return 1 }\n");
    let case = Case { files: &[GO_MOD, types, U], ..CASE };
    no_finding(&[
        Case { name: "another type", call: "func F(k a.L) { x := k.Get(); use(x) }\n", ..case },
        Case { name: "an interface", call: "func F(k a.I) { x := k.Get(); use(x) }\n", ..case },
        Case { name: "a call result", call: "func F() { k := mk(); x := k.Get(); use(x) }\n", ..case },
        Case { name: "a field", call: "func F(s a.S) { x := s.k.Get(); use(x) }\n", ..case },
        Case { name: "a chained call", call: "func F() { x := mk().Get(); use(x) }\n", ..case },
        Case { name: "a package-level variable", call: "var k a.L\n\nfunc F() { x := k.Get(); use(x) }\n", ..case },
        Case { name: "at package level", call: "var k a.L\nvar x = k.Get()\n", ..case },
        Case { name: "a slice", call: "func F(k ...a.K) { x := k.Get(); use(x) }\n", ..case },
        Case { name: "a slice literal", call: "func F() { k := []a.K{}; x := k.Get(); use(x) }\n", ..case },
        Case { name: "ranged over", call: "func F(ks []a.L) { for _, k := range ks { x := k.Get(); use(x) } }\n", ..case },
        Case { name: "a type switch", call: "func F(v any) { switch k := v.(type) { case a.L: x := k.Get(); use(x) } }\n", ..case },
        Case { name: "one of two values", call: "func F() { k, l := a.L{}, a.K{}; x := k.Get(); use(x, l) }\n", ..case },
    ]);
}

#[rustfmt::skip]
#[test]
fn other_uses_are_not_judged() {
    no_finding(&[
        Case { name: "returned", call: "func F(k a.K) int { return k.Get() }\n", ..CASE },
        Case { name: "passed on, statement", call: "func F(k a.K) { use(k.Get()) }\n", ..CASE },
        Case { name: "passed on, assigned", call: "func F(k a.K) { x := g(k.Get()); use(x) }\n", ..CASE },
        Case { name: "call statement", call: "func F(k a.K) { k.Get() }\n", ..CASE },
        Case { name: "fits the new results", call: "func F(k a.K) { x, err := k.Get(); use(x, err) }\n", ..CASE },
        Case { name: "result type changed", new: "string { return \"\" }", ..CASE },
    ]);
}

#[rustfmt::skip]
#[test]
fn doubt_about_the_type_is_no_finding() {
    let alias = ("p.go", "package p\n\ntype L struct{}\ntype K = L\n\nfunc (k K) Get() {R}\n{C}");
    let generic = ("p.go", "package p\n\ntype K[T any] struct{}\n\nfunc (k K[T]) Get() {R}\n{C}");
    let twice = ("p.go", "package p\n\ntype K struct{}\n\nfunc (k K) Get() {R}\n{C}");
    let undeclared = ("p.go", "package p\n\nfunc (k K) Get() {R}\n{C}");
    let foreign = ("u/u.go", "package u\n\nimport \"ex.com/other/a\"\n\nvar _ a.K\n{C}");
    no_finding(&[
        Case { name: "bound again in a block", call: "func F(k K) { { k := mk(); x := k.Get(); use(x) } }\n", ..LOCAL },
        Case { name: "bound again in a function literal", call: "func F(k K) { g(func(k L) { x := k.Get(); use(x) }) }\n", ..LOCAL },
        Case { name: "out of the variable's scope", call: "func F() { { k := K{}; use(k) }; x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "a type parameter", call: "func F[K any](k K) { x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "a receiver's type parameter", call: "func (g G[K]) F(k K) { x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "a local type", call: "func F() { type K struct{ L }; var k K; x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "an alias", files: &[alias], ..LOCAL },
        Case { name: "a generic type", files: &[generic], call: "func F(k K[int]) { x := k.Get(); use(x) }\n", ..LOCAL },
        Case { name: "declared twice", files: &[("q.go", "package p\n\ntype K struct{}\n"), twice], ..LOCAL },
        Case { name: "declared outside the merge", files: &[undeclared], ..LOCAL },
        Case { name: "two methods", files: &[("q.go", "package p\n\nfunc (k K) Get() (a, b, c int) { return }\n"), twice], ..LOCAL },
        Case { name: "a package outside the merge", files: &[GO_MOD, A, foreign], ..CASE },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_use_already_broken_on_one_side_is_no_finding() {
    let broken = ("u/u.go", "package u\n\nimport \"ex.com/m/a\"\n\nfunc G(k a.K) { x, err := k.Get(); use(x, err) }\n{C}");
    no_finding(&[
        Case { name: "on the changing side", own: "func G(k a.K) { x := k.Get(); use(x) }\n", ..CASE },
        Case { name: "in base", files: &[GO_MOD, A, broken], ..CASE },
    ]);
}
