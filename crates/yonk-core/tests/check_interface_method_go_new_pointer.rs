//! A Go type one side turns into an interface, and a call `k.Run()` after
//! `k := new(K)` that the other side adds (bead yonk-1lp83.260).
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

/// The end of the message on the call `k.Run()`.
const CALL: &str =
    "the call `k.Run()` on a `*K`; a pointer to an interface has no methods";

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str) {
    let merged = merged_all(name, files);
    for (side, converter, adder) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "K.Run".to_string(),
            side: Some(side),
            message: format!("{converter} made `K` an interface, but {adder} added {CALL}"),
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

/// The body of a new function `G` in `u.go`.
fn body(lines: &str) -> File {
    u(&format!("\nfunc G() {{\n{lines}}}\n"))
}

const NEW: &str = "\tk := new(K)\n\tk.Run()\n";
/// Another type with a method `Run`, and functions that return pointers.
const MORE: &str = "\ntype kr struct{}\n\nfunc (kr) Run() {}\n\n\
    func pick() *K { return nil }\n\nfunc two() (*K, error) { return nil, nil }\n";

#[test]
fn the_smallest_case_is_reported_once() {
    let base = "package a\n\ntype K struct{}\n\nfunc (k *K) Run() int { return 1 }\n";
    let converted = "package a\n\ntype K interface {\n\tRun() int\n}\n\n\
                     type k2 struct{}\n\nfunc (k *k2) Run() int { return 1 }\n";
    let z = "package a\n\nfunc Z() int { return 0 }\n";
    let added = format!("{z}\nfunc Y() int {{\n\tk := new(K)\n\treturn k.Run()\n}}\n");
    let files = [
        file("a/a.go", base, converted, base),
        file("a/b.go", z, z, &added),
    ];
    assert_found("smallest", &files, "a/b.go");
    let merged = merged_all("smallest", &files);
    for (side, want) in [
        (
            MergeSide::Ours,
            "ours made `K` an interface, but theirs added the call `k.Run()` on a `*K`; \
             a pointer to an interface has no methods",
        ),
        (
            MergeSide::Theirs,
            "theirs made `K` an interface, but ours added the call `k.Run()` on a `*K`; \
             a pointer to an interface has no methods",
        ),
    ] {
        assert_eq!(findings(&files, &merged, side)[0].message, want);
    }
}

#[test]
fn every_readable_call_is_reported() {
    let by_value = K.replace("(k *K)", "(K)");
    let by_value = file("k.go", &by_value, INTERFACE, &by_value);
    assert_found("value receiver", &[by_value, body(NEW)], "u.go");
    for (name, lines) in [
        ("if", "\tif k := new(K); k != nil {\n\t\tk.Run()\n\t}\n"),
        ("two names", "\tk, n := new(K), 1\n\t_ = n\n\tk.Run()\n"),
        ("deferred", "\tk := new(K)\n\tdefer k.Run()\n"),
        ("closure", "\tk := new(K)\n\tfunc() { k.Run() }()\n"),
        ("another is assigned", "\tk, j := new(K), 1\n\tj = 2\n\t_ = j\n\tk.Run()\n"),
        ("separate scopes", "\t{\n\t\tk := 1\n\t\tk = 2\n\t\t_ = k\n\t}\n\tk := new(K)\n\tk.Run()\n"),
    ] {
        assert_found(name, &[k(), body(lines)], "u.go");
    }
    let twice = format!("\nfunc G() {{\n{NEW}}}\n\nfunc H() {{\n{NEW}}}\n");
    assert_found("two functions", &[k(), u(&twice)], "u.go");
}

#[test]
fn a_variable_that_is_assigned_again_or_shadowed_is_not_reported() {
    let cases = [
        ("assigned", "\tk := new(K)\n\tk = pick()\n\tk.Run()\n"),
        ("assigned later", "\tk := new(K)\n\tk.Run()\n\tk = nil\n"),
        (
            "assigned in a closure",
            "\tk := new(K)\n\tfunc() { k = nil }()\n\tk.Run()\n",
        ),
        (
            "declared again",
            "\tk := new(K)\n\tk, err := two()\n\t_ = err\n\tk.Run()\n",
        ),
        (
            "declared again later",
            "\tk := new(K)\n\tk.Run()\n\tk, err := two()\n\t_, _ = k, err\n",
        ),
        (
            "range",
            "\tk := new(K)\n\tfor k = range map[*K]int{} {\n\t}\n\tk.Run()\n",
        ),
        (
            "receive",
            "\tk := new(K)\n\tselect {\n\tcase k = <-make(chan *K):\n\t}\n\tk.Run()\n",
        ),
        (
            "call on an inner variable",
            "\tk := new(K)\n\t_ = k\n\t{\n\t\tk := kr{}\n\t\tk.Run()\n\t}\n",
        ),
        (
            "call after an inner variable",
            "\tk := new(K)\n\t{\n\t\tk := kr{}\n\t\t_ = k\n\t}\n\tk.Run()\n",
        ),
        (
            "an earlier variable of another type",
            "\tvar k interface{ Run() }\n\tk, n := new(K), 1\n\t_ = n\n\tk.Run()\n",
        ),
    ];
    for (name, lines) in cases {
        let used = u(&format!("{MORE}\nfunc G() {{\n{lines}}}\n"));
        not_found(vec![(name, vec![k(), used])]);
    }
    let parameter = "\nfunc G(k int) {\n\tif k > 0 {\n\t\tk := new(K)\n\t\tk.Run()\n\t}\n}\n";
    not_found(vec![("parameter", vec![k(), u(parameter)])]);
}

#[test]
fn a_name_with_another_meaning_is_not_reported() {
    let import = |f: File| File {
        added: f.added.replace("package a\n", "package a\n\nimport K \"x.com/k\"\n"),
        ..f
    };
    let with = |head: &str| u(&format!("\n{head}\n\nfunc G() {{\n{NEW}}}\n"));
    not_found(vec![
        (
            "local new",
            vec![k(), body(&format!("\tnew := pick\n{NEW}"))],
        ),
        ("function new", vec![k(), with("func new(n int) *K { return nil }")]),
        ("variable new", vec![k(), with("var new = pick")]),
        (
            "type parameter new",
            vec![k(), with("func H[new any]() {}")],
        ),
        (
            "type parameter K",
            vec![k(), u(&format!("\nfunc G[K any]() {{\n{NEW}}}\n"))],
        ),
        (
            "type parameter of a receiver",
            vec![
                k(),
                u(&format!(
                    "\ntype Box[T any] struct{{}}\n\nfunc (b *Box[K]) G() {{\n{NEW}}}\n"
                )),
            ],
        ),
        (
            "local type",
            vec![k(), body(&format!("\ttype K struct{{ kr }}\n{NEW}"))],
        ),
        ("import", vec![k(), import(body(NEW))]),
    ]);
}

#[test]
fn a_package_with_build_constraints_is_not_reported() {
    not_found(vec![
        (
            "tagged type",
            vec![head("//go:build linux", k()), body(NEW)],
        ),
        (
            "tagged use",
            vec![k(), head("//go:build linux", body(NEW))],
        ),
        ("type by its file name", vec![at("k_linux.go", k()), body(NEW)]),
        ("use by its file name", vec![k(), at("u_linux.go", body(NEW))]),
    ]);
}

#[test]
fn anything_unclear_is_not_reported() {
    for (name, lines) in [
        ("no call", "\tk := new(K)\n\t_ = k == nil\n"),
        ("unknown method", "\tk := new(K)\n\tk.Never()\n"),
        ("dereferenced", "\tk := new(K)\n\t(*k).Run()\n"),
        ("a call's result", "\tk := pick()\n\tk.Run()\n"),
        ("another type", "\tk := new(kr)\n\tk.Run()\n"),
        ("pointer to a pointer", "\tk := new(*K)\n\t(*k).Run()\n"),
    ] {
        let used = u(&format!("{MORE}\nfunc G() {{\n{lines}}}\n"));
        not_found(vec![(name, vec![k(), used])]);
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let used = format!("{U}\nfunc G() {{\n{NEW}}}\n");
    let own = format!("package a\n\nfunc V() {{\n{NEW}}}\n");
    let edited = format!("{used}\nfunc H() {{}}\n");
    // In base something else happens to `k` before the call; the other side
    // only removes that.
    let sure_now = |line: &str| {
        let before = used.replace("\tk.Run()", &format!("{line}\tk.Run()"));
        file("u.go", &before, &before, &used)
    };
    not_found(vec![
        (
            "all on the converting side",
            vec![k(), file("u.go", U, &used, U)],
        ),
        (
            "all on the other side",
            vec![file("k.go", K, K, INTERFACE), file("u.go", U, U, &used)],
        ),
        ("in base", vec![k(), file("u.go", &used, &used, &edited)]),
        (
            "the converting side has its own",
            vec![k(), file("v.go", "", &own, ""), body(NEW)],
        ),
        ("assigned in base", vec![k(), sure_now("\tk = nil\n")]),
        (
            "declared again in base",
            vec![k(), sure_now("\tk, err := two()\n\t_ = err\n")],
        ),
    ]);
}
