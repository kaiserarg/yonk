//! A Go type one side turns into an interface, and a literal `K{}` or a call
//! through a `*K` that the other side adds (bead yonk-1lp83.148).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the type
/// an interface and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    converted: String,
    added: String,
}

const K: &str = "package a

type K struct{}

func (k *K) Run() {}
";
const INTERFACE: &str = "package a

type K interface{ Run() }

type kk struct{}

func (kk) Run() {}
";
const U: &str = "package a

func F() {}
";
const LITERAL: &str = "
func G() {
	_ = K{}
}
";
const CALL: &str = "
func G(k *K) {
	k.Run()
}
";

fn file(path: &'static str, base: &str, converted: &str, added: &str) -> File {
    File {
        path,
        base: base.to_string(),
        converted: converted.to_string(),
        added: added.to_string(),
    }
}

/// `k.go`, where one side makes `K` an interface.
fn k() -> File {
    file("k.go", K, INTERFACE, K)
}

/// `k.go`, where `K` is a `ty` without methods.
fn k_of(ty: &str) -> File {
    let base = format!("package a\n\ntype K {ty}\n");
    file("k.go", &base, INTERFACE, &base)
}

/// `u.go`, to which one side appends `tail`.
fn u(tail: &str) -> File {
    file("u.go", U, U, &format!("{U}{tail}"))
}

fn at(path: &'static str, f: File) -> File {
    File { path, ..f }
}

/// The file with `line` above its package clause.
fn head(line: &str, f: File) -> File {
    let add = |text: String| format!("{line}\n\n{text}");
    File {
        path: f.path,
        base: add(f.base),
        converted: add(f.converted),
        added: add(f.added),
    }
}

/// Git's merged texts, the same in both side orders, after checking that
/// every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let lang = Language::from_path(Path::new("u.go")).unwrap();
    files
        .iter()
        .map(|f| {
            let merge = |ours: &str, theirs: &str| {
                let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                m.text
            };
            let text = merge(&f.converted, &f.added);
            assert_eq!(text, merge(&f.added, &f.converted), "{name}");
            for src in [&f.base, &f.converted, &f.added, &text] {
                let parsed = parse_entities(lang, src);
                assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
            }
            text
        })
        .collect()
}

/// Every finding, of any kind, when `side` makes the type an interface.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.converted, &f.added),
                MergeSide::Theirs => (&f.added, &f.converted),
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

/// The end of the message on the shown literal.
fn literal(shown: &str) -> (&'static str, String) {
    let what = format!("the literal `{shown}`; an interface type has no literals");
    ("K", what)
}

/// The end of the message on the shown call of `Run`.
fn call(shown: &str) -> (&'static str, String) {
    let what = format!("the call `{shown}` on a `*K`; a pointer to an interface has no methods");
    ("K.Run", what)
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, (symbol, what): (&str, String)) {
    let merged = merged_all(name, files);
    for (side, converter, adder) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{converter} made `K` an interface, but {adder} added {what}"),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        let merged = merged_all(name, &files);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn the_two_smallest_cases_are_reported_once() {
    for (files, symbol, want) in [
        (
            [k_of("struct{}"), u(LITERAL)],
            "K",
            "ours made `K` an interface, but theirs added the literal `K{}`; \
             an interface type has no literals",
        ),
        (
            [k(), u(CALL)],
            "K.Run",
            "ours made `K` an interface, but theirs added the call `k.Run()` on a `*K`; \
             a pointer to an interface has no methods",
        ),
    ] {
        let merged = merged_all(symbol, &files);
        let [found] = &findings(&files, &merged, MergeSide::Ours)[..] else {
            panic!("{symbol}: not one finding");
        };
        assert_eq!((found.symbol.as_str(), found.message.as_str()), (symbol, want));
    }
    assert_found("literal", &[k_of("struct{}"), u(LITERAL)], "u.go", literal("K{}"));
    assert_found("call", &[k(), u(CALL)], "u.go", call("k.Run()"));
}

#[test]
fn every_readable_literal_is_reported() {
    for (name, k, tail, shown) in [
        ("pointer", k(), "\nvar p = &K{}\n", "K{}"),
        ("field", k_of("struct{ n int }"), "\nvar p = K{1}\n", "K{1}"),
        ("map", k_of("map[string]int"), LITERAL, "K{}"),
        ("slice", k_of("[]int"), "\nvar p = K{1}\n", "K{1}"),
        ("array", k_of("[2]int"), "\nvar p = K{1}\n", "K{1}"),
        (
            "several lines",
            k_of("[]int"),
            "\nvar p = K{\n\t1,\n}\n",
            "K{...}",
        ),
        (
            "long",
            k_of("[]int"),
            "\nvar p = K{1000000, 2000000, 3000000, 4000000, 5000000}\n",
            "K{...}",
        ),
        ("raw string", k_of("[]string"), "\nvar p = K{`x`}\n", "K{...}"),
    ] {
        assert_found(name, &[k, u(tail)], "u.go", literal(shown));
    }
}

#[test]
fn every_readable_call_is_reported() {
    for (name, tail) in [
        ("local variable", "\nfunc G() {\n\tvar k *K\n\tk.Run()\n}\n"),
        ("package variable", "\nvar k *K\n\nfunc G() { k.Run() }\n"),
        ("declared below", "\nfunc G() { k.Run() }\n\nvar k *K\n"),
        (
            "variable group",
            "\nvar (\n\tn int\n\tk *K\n)\n\nfunc G() { k.Run() }\n",
        ),
        ("named result", "\nfunc G() (k *K) {\n\tk.Run()\n\treturn\n}\n"),
        ("deferred", "\nfunc G(k *K) {\n\tdefer k.Run()\n}\n"),
        ("two names", "\nfunc G(j, k *K) {\n\tk.Run()\n}\n"),
        ("closure", "\nvar G = func(k *K) { k.Run() }\n"),
        (
            "after an inner variable",
            "\nfunc G(k *K) {\n\t{\n\t\tk := 1\n\t\t_ = k\n\t}\n\tk.Run()\n}\n",
        ),
    ] {
        assert_found(name, &[k(), u(tail)], "u.go", call("k.Run()"));
    }
    let with_args = |f: File| File {
        base: f.base.replace("Run()", "Run(n ...int)"),
        converted: f.converted.replace("Run()", "Run(n ...int)"),
        added: f.added.replace("Run()", "Run(n ...int)"),
        path: f.path,
    };
    let long = "\nfunc G(k *K) {\n\tk.Run(\n\t\t1,\n\t)\n}\n";
    assert_found("lines", &[with_args(k()), u(long)], "u.go", call("k.Run(...)"));
}

#[test]
fn every_layout_of_the_package_is_read() {
    let new = |tail: &str| file("n.go", "", "", &format!("package a\n{tail}"));
    assert_found("new file", &[k(), new(LITERAL)], "n.go", literal("K{}"));
    let in_dir = [at("d/k.go", k()), at("d/u.go", u(CALL))];
    assert_found("directory", &in_dir, "d/u.go", call("k.Run()"));

    let grouped = |ty: &str| {
        format!("package a\n\ntype (\n\tN int\n\n\t// K interface, one day.\n\tK {ty}\n)\n")
    };
    let base = grouped("struct{}");
    let group = file("k.go", &base, &grouped("interface{ Run() }"), &base);
    assert_found("group", &[group, u(LITERAL)], "u.go", literal("K{}"));

    let one = format!("{K}\nfunc pad() {{\n\tprintln()\n}}\n");
    let converted = format!("{INTERFACE}\nfunc pad() {{\n\tprintln()\n}}\n");
    let one = file("k.go", &one, &converted, &format!("{one}{CALL}"));
    assert_found("one file", &[one], "k.go", call("k.Run()"));

    let gone = "package a\n\ntype kk struct{}\n\nfunc (kk) Run() {}\n";
    let moved = [
        file("k.go", K, gone, K),
        file("i.go", "", "package a\n\ntype K interface{ Run() }\n", ""),
        u(LITERAL),
    ];
    assert_found("interface in a new file", &moved, "u.go", literal("K{}"));
}

#[test]
fn a_file_is_reported_once() {
    let both = "\nfunc G(k *K) {\n\tk.Run()\n\t_ = K{}\n\tk.Run()\n}\n";
    assert_found("call first", &[k(), u(both)], "u.go", call("k.Run()"));
    let both = "\nfunc G(k *K) {\n\t_ = K{}\n\tk.Run()\n}\n";
    assert_found("literal first", &[k(), u(both)], "u.go", literal("K{}"));
}

#[test]
fn an_added_method_is_reported_without_its_uses() {
    let tail = "\nfunc (k *K) Stop() {}\n\nfunc G(k *K) {\n\tk.Stop()\n\t_ = K{}\n}\n";
    let files = [k(), u(tail)];
    let merged = merged_all("method", &files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, &merged, side);
        let symbols: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(symbols, ["K.Stop"], "{side:?}");
        assert!(found[0].message.contains("added the method `(*K).Stop`"));
    }
}

#[test]
fn a_call_on_an_interface_value_is_not_reported() {
    not_found(vec![
        ("value", vec![k(), u(&CALL.replace("*K", "K"))]),
        (
            "dereferenced",
            vec![k(), u(&CALL.replace("k.Run()", "(*k).Run()"))],
        ),
        (
            "local variable",
            vec![k(), u("\nfunc G(j K) {\n\tvar k K = j\n\tk.Run()\n}\n")],
        ),
    ]);
}

#[test]
fn a_name_with_another_meaning_is_not_reported() {
    not_found(vec![
        (
            "local type",
            vec![k(), u("\nfunc G() {\n\ttype K struct{}\n\t_ = K{}\n}\n")],
        ),
        (
            "type parameter of a function",
            vec![k(), u("\nfunc G[K []int]() {\n\t_ = K{}\n}\n")],
        ),
        (
            "type parameter of a receiver",
            vec![
                k(),
                u("\ntype Box[T []int] struct{}\n\nfunc (b *Box[K]) G() {\n\t_ = K{}\n}\n"),
            ],
        ),
        (
            "inner variable of another type",
            vec![
                k(),
                u("\nfunc G(k *K) {\n\t_ = func(k kr) { k.Run() }\n}\n\n\
                   type kr struct{}\n\nfunc (kr) Run() {}\n"),
            ],
        ),
        (
            "inner variable of unknown type",
            vec![
                k(),
                u("\nfunc G(k *K) {\n\t{\n\t\tk := kr{}\n\t\tk.Run()\n\t}\n}\n\n\
                   type kr struct{}\n\nfunc (kr) Run() {}\n"),
            ],
        ),
        (
            "variadic",
            vec![k(), u("\nfunc G(k ...*K) {\n\t_ = len(k)\n}\n")],
        ),
        (
            "slice and map literals",
            vec![k(), u("\nvar s = []K{}\n\nvar m = map[string]*K{}\n")],
        ),
    ]);
}

#[test]
fn a_type_behind_a_build_tag_is_not_reported() {
    let other = "package a\n\ntype K struct{}\n";
    let other = || file("k2.go", other, other, other);
    not_found(vec![
        ("tagged type", vec![head("//go:build linux", k()), u(LITERAL)]),
        ("type by its file name", vec![at("k_linux.go", k()), u(CALL)]),
        ("tagged use", vec![k(), head("//go:build linux", u(LITERAL))]),
        ("use by its file name", vec![k(), at("u_linux.go", u(CALL))]),
        (
            "one declaration for each build",
            vec![
                head("//go:build linux", k()),
                head("//go:build !linux", other()),
                u(LITERAL),
            ],
        ),
        (
            "a second, tagged declaration",
            vec![k(), head("//go:build ignore", other()), u(LITERAL)],
        ),
    ]);
}

#[test]
fn a_pointer_that_is_only_passed_on_or_compared_is_not_reported() {
    not_found(vec![
        (
            "passed on",
            vec![k(), u("\nfunc H(k *K) {}\n\nfunc G(k *K) {\n\tH(k)\n}\n")],
        ),
        (
            "compared",
            vec![k(), u("\nfunc G(k *K) bool {\n\treturn k == nil\n}\n")],
        ),
        ("new", vec![k(), u("\nvar p = new(K)\n")]),
    ]);
}

#[test]
fn a_type_that_is_not_certain_is_not_reported() {
    let other_package = |f: File| File {
        base: f.base.replace("package a", "package a_test"),
        converted: f.converted.replace("package a", "package a_test"),
        added: f.added.replace("package a", "package a_test"),
        ..f
    };
    let own = "package b\n\ntype K struct{}\n";
    let own = file("e/u.go", own, own, &format!("{own}{LITERAL}"));
    let alias = "package a\n\ntype N struct{}\n\ntype K = N\n";
    let to_alias = "package a\n\ntype N struct{}\n\ntype K = interface{}\n";
    let generic = "package a\n\ntype K[T any] struct{}\n";
    let to_generic = "package a\n\ntype K[T any] interface{}\n";
    not_found(vec![
        ("directory", vec![at("d/k.go", k()), own]),
        (
            "external test package",
            vec![k(), at("u_test.go", other_package(u(LITERAL)))],
        ),
        (
            "alias",
            vec![file("k.go", alias, INTERFACE, alias), u(LITERAL)],
        ),
        (
            "to an alias",
            vec![file("k.go", K, to_alias, K), u(LITERAL)],
        ),
        (
            "generic",
            vec![
                file("k.go", generic, to_generic, generic),
                u("\nvar p = K[int]{}\n"),
            ],
        ),
        ("function type", vec![k_of("func()"), u(LITERAL)]),
        ("channel type", vec![k_of("chan int"), u(LITERAL)]),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let used = format!("{U}{LITERAL}");
    let edited = format!("{U}\nfunc H() {{}}\n");
    let second = |text: &str| file("v.go", "", text, "");
    let v = "package a\n\nfunc V() { _ = K{} }\n";
    let never = "\nfunc G(k *K) {\n\tk.Never()\n}\n";
    not_found(vec![
        (
            "the converting side has a use",
            vec![k(), second(v), u(LITERAL)],
        ),
        (
            "the converting side may give the name another meaning",
            vec![
                k(),
                second("package a\n\nfunc V[K any]() {}\n"),
                u(LITERAL),
            ],
        ),
        (
            "both sides convert it",
            vec![file("k.go", K, INTERFACE, INTERFACE), u(LITERAL)],
        ),
        (
            "an interface in base",
            vec![
                file(
                    "k.go",
                    INTERFACE,
                    &INTERFACE.replace("Run()", "Go()"),
                    INTERFACE,
                ),
                u(LITERAL),
            ],
        ),
        (
            "the use is in base",
            vec![
                k(),
                file("u.go", &used, &used, &format!("{used}\nfunc H() {{}}\n")),
            ],
        ),
        (
            "all on the converting side",
            vec![k(), file("u.go", U, &used, U)],
        ),
        (
            "all on the other side",
            vec![file("k.go", K, K, INTERFACE), u(LITERAL)],
        ),
        ("no conversion", vec![file("k.go", K, K, K), u(CALL)]),
        ("no use", vec![k(), file("u.go", U, U, &edited)]),
        ("a method the type never had", vec![k(), u(never)]),
    ]);
}

#[test]
fn a_merged_text_without_the_use_is_not_reported() {
    let files = [k(), u(LITERAL)];
    let merged = [INTERFACE.to_string(), U.to_string()];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, &merged, side);
        assert!(found.iter().all(|f| f.symbol != "K"), "{found:?}");
    }
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let files = [k(), u(LITERAL)];
    for broken in [0, 1] {
        let mut merged = merged_all("broken", &files);
        merged[broken].push_str("\nfunc (((\n");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "file {broken}");
        }
    }
}
