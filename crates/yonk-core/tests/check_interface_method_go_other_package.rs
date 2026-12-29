//! A Go type one side turns into an interface, and a literal `a.K{}` or a call
//! `k.Run()` on a `*a.K` that the other side adds in another package (bead
//! yonk-1lp83.261).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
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

const GO_MOD: &str = "module ex.com/m\n\ngo 1.22\n";
const A: &str = "package a

type K struct{}

func (k *K) Run() int { return 1 }
";
const INTERFACE: &str = "package a

type K interface {
	Run() int
}

type k2 struct{}

func (k *k2) Run() int { return 1 }
";
const B: &str = "package b

func Z() int { return 0 }
";
const IMPORT: &str = "import \"ex.com/m/a\"";
const LITERAL: &str = "var X = a.K{}";
const CALL: &str = "func Y(k *a.K) int { return k.Run() }";

fn file(path: &'static str, base: &str, converted: &str, added: &str) -> File {
    File {
        path,
        base: base.to_string(),
        converted: converted.to_string(),
        added: added.to_string(),
    }
}

/// A file that no side changes.
fn unchanged(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `a/a.go`, where one side makes `K` an interface.
fn a() -> File {
    file("a/a.go", A, INTERFACE, A)
}

/// `b/b.go` after a side added the import and the use.
fn user(import: &str, uses: &str) -> String {
    format!("package b\n\n{import}\n\nfunc Z() int {{ return 0 }}\n\n{uses}\n")
}

/// `b/b.go`, to which the other side adds the import and the use.
fn b(import: &str, uses: &str) -> File {
    file("b/b.go", B, B, &user(import, uses))
}

/// The bead's files with this import and use.
fn with(import: &str, uses: &str) -> Vec<File> {
    vec![unchanged("go.mod", GO_MOD), a(), b(import, uses)]
}

/// The bead's files with this use.
fn using(uses: &str) -> Vec<File> {
    with(IMPORT, uses)
}

/// The bead's files with the literal, and one more.
fn and(more: File) -> Vec<File> {
    let mut files = using(LITERAL);
    files.push(more);
    files
}

/// The text with `from` replaced, which must be there.
fn swap(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from}: {text}");
    text.replace(from, to)
}

/// The file with every version changed by `edit`.
fn each(f: File, edit: impl Fn(&str) -> String) -> File {
    File {
        path: f.path,
        base: edit(&f.base),
        converted: edit(&f.converted),
        added: edit(&f.added),
    }
}

fn at(path: &'static str, f: File) -> File {
    File { path, ..f }
}

/// Git's merged texts, the same in both side orders, after checking that
/// every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merge = |f: &File, ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let mut merged = Vec::new();
    for f in files {
        let text = merge(f, &f.converted, &f.added);
        assert_eq!(text, merge(f, &f.added, &f.converted), "{name}");
        for src in [&f.base, &f.converted, &f.added, &text] {
            let Some(lang) = Language::from_path(Path::new(f.path)) else {
                continue; // go.mod
            };
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
        merged.push(text);
    }
    merged
}

/// The repository's unchanged files.
struct Repo(Vec<(&'static str, &'static str)>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Every finding, of any kind, when `side` makes the type an interface.
fn findings(name: &str, files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let merged = merged_all(name, files);
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The finding in `b/b.go`: the symbol, and the end of the message.
fn finding(symbol: &str, what: &str, side: MergeSide) -> Finding {
    let (converter, adder) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("b/b.go".to_string()),
        kind: FindingKind::MissingField,
        symbol: symbol.to_string(),
        side: Some(side),
        message: format!("{converter} made `K` an interface, but {adder} added {what}"),
    }
}

fn literal(shown: &str) -> (&'static str, String) {
    let what = format!("the literal `{shown}`; an interface type has no literals");
    ("K", what)
}

fn call(ty: &str) -> (&'static str, String) {
    let what =
        format!("the call `k.Run()` on a `*{ty}`; a pointer to an interface has no methods");
    ("K.Run", what)
}

/// Exactly one finding in both side orders.
fn found(cases: Vec<(&str, Vec<File>, (&str, String))>) {
    for (name, files, (symbol, what)) in cases {
        for side in SIDES {
            let got = findings(name, &files, side, None);
            assert_eq!(got, [finding(symbol, &what, side)], "{name} ({side:?})");
        }
    }
}

fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            let got = findings(name, &files, side, None);
            assert_eq!(got, [], "{name} ({side:?})");
        }
    }
}

#[test]
fn the_smallest_cases_are_reported_once() {
    found(vec![
        ("go-iface-literal-pkg", using(LITERAL), literal("a.K{}")),
        ("go-iface-call-pkg", using(CALL), call("a.K")),
    ]);
}

#[test]
fn a_go_mod_that_only_the_repository_has_is_enough() {
    let repo = Repo(vec![("go.mod", GO_MOD)]);
    for (uses, (symbol, what)) in [(LITERAL, literal("a.K{}")), (CALL, call("a.K"))] {
        let files = [a(), b(IMPORT, uses)];
        for side in SIDES {
            let got = findings(uses, &files, side, Some(&repo));
            assert_eq!(got, [finding(symbol, &what, side)], "{uses} ({side:?})");
        }
    }
}

#[test]
fn other_forms_are_reported() {
    let body = |lines: &str| format!("func Y() {{\n{lines}}}");
    let renamed = |text: &str| swap(text, "package a", "package z");
    let named_z = |uses: &str| {
        vec![
            unchanged("go.mod", GO_MOD),
            each(a(), renamed),
            b(IMPORT, uses),
        ]
    };
    // In `k2` too, or another check reports the field as removed.
    let field = |text: &str| text.replace("struct{}", "struct{ N int }");
    let with_field = |uses: &str| {
        vec![unchanged("go.mod", GO_MOD), each(a(), field), b(IMPORT, uses)]
    };
    let alias = "import q \"ex.com/m/a\"";
    let long = "a.K{N: 1000000000 + 2000000000 + 3000000000}";
    found(vec![
        ("pointer", using("var X = &a.K{}"), literal("a.K{}")),
        ("exported field", with_field("var X = a.K{N: 1}"), literal("a.K{N: 1}")),
        ("long", with_field(&format!("var X = {long}")), literal("a.K{...}")),
        (
            "variable",
            using(&body("\tvar k *a.K\n\tk.Run()\n")),
            call("a.K"),
        ),
        (
            "new",
            using(&body("\tk := new(a.K)\n\tk.Run()\n")),
            call("a.K"),
        ),
        ("alias literal", with(alias, "var X = q.K{}"), literal("q.K{}")),
        (
            "alias call",
            with(alias, "func Y(k *q.K) int { return k.Run() }"),
            call("q.K"),
        ),
        ("package name literal", named_z("var X = z.K{}"), literal("z.K{}")),
        (
            "package name call",
            named_z("func Y(k *z.K) int { return k.Run() }"),
            call("z.K"),
        ),
        (
            "a parameter with the import's name",
            using("func Y(a int, k *a.K) int { return a + k.Run() }"),
            call("a.K"),
        ),
        (
            "a type K of the importer",
            using("type K struct{}\n\nvar X = a.K{}"),
            literal("a.K{}"),
        ),
    ]);
}

#[test]
fn an_uncertain_import_is_not_reported() {
    let module = |text: &str| unchanged("go.mod", text);
    let two = "import (\n\t\"ex.com/m/a\"\n\tq \"ex.com/m/a\"\n)";
    let same_name = "import (\n\t\"ex.com/m/a\"\n\ta \"ex.com/m/other\"\n)";
    let moved = swap(GO_MOD, "ex.com/m", "ex.com/n");
    not_found(vec![
        ("dot", with("import . \"ex.com/m/a\"", "var X = K{}")),
        ("blank", with("import _ \"ex.com/m/a\"", LITERAL)),
        ("other path", with("import a \"ex.com/m/other\"", LITERAL)),
        (
            "other path, and the path in a comment",
            with("// Not ex.com/m/a.\nimport a \"ex.com/m/other\"", LITERAL),
        ),
        ("imported twice", with(two, "var X = a.K{}\n\nvar W = q.K{}")),
        ("two imports of one name", with(same_name, LITERAL)),
        ("no go.mod", vec![a(), b(IMPORT, LITERAL)]),
        (
            "another module",
            vec![module(&moved), a(), b(IMPORT, LITERAL)],
        ),
        (
            "one side renames the module",
            vec![
                file("go.mod", GO_MOD, &moved, GO_MOD),
                a(),
                b(IMPORT, LITERAL),
            ],
        ),
        (
            "importer in a nested module",
            and(unchanged("b/go.mod", "module ex.com/b\n\ngo 1.22\n")),
        ),
    ]);
}

#[test]
fn another_meaning_of_a_name_is_not_reported() {
    let run = "type T struct{}\n\nfunc (T) Run() int { return 1 }\n\n\
               type H struct{ K T }\n\nfunc pick() *a.K { return nil }\n\n\
               func two() (*a.K, error) { return nil, nil }";
    let cases = [
        ("a local a", "func Y() int {\n\ta := H{}\n\treturn a.K.Run()\n}"),
        ("a parameter a", "func Y(a H) int { return a.K.Run() }"),
        (
            "a type parameter a",
            "func Y[a any](k *a.K) int { return k.Run() }",
        ),
        (
            "assigned",
            "func Y(k *a.K) int {\n\tk = pick()\n\treturn k.Run()\n}",
        ),
        (
            "assigned later",
            "func Y(k *a.K) {\n\tk.Run()\n\tk = nil\n}",
        ),
        (
            "new, then assigned",
            "func Y() int {\n\tk := new(a.K)\n\tk = pick()\n\treturn k.Run()\n}",
        ),
        (
            "declared again",
            "func Y(k *a.K) int {\n\tk, err := two()\n\t_ = err\n\treturn k.Run()\n}",
        ),
        (
            "call on an inner variable",
            "func Y(k *a.K) int {\n\t_ = k\n\t{\n\t\tk := T{}\n\t\treturn k.Run()\n\t}\n}",
        ),
        (
            "call after an inner variable",
            "func Y(k *a.K) int {\n\t{\n\t\tk := T{}\n\t\t_ = k\n\t}\n\treturn k.Run()\n}",
        ),
        ("k is no pointer", "func Y(k a.K) int { return k.Run() }"),
    ];
    for (name, uses) in cases {
        not_found(vec![(name, using(&format!("{run}\n\n{uses}")))]);
    }
}

#[test]
fn build_constraints_and_test_files_are_not_reported() {
    let tag = |text: &str| format!("//go:build linux\n\n{text}");
    let go_mod = || unchanged("go.mod", GO_MOD);
    for uses in [LITERAL, CALL] {
        not_found(vec![
            ("tagged type", vec![go_mod(), each(a(), tag), b(IMPORT, uses)]),
            ("tagged use", vec![go_mod(), a(), each(b(IMPORT, uses), tag)]),
            (
                "use by its file name",
                vec![go_mod(), a(), at("b/b_linux.go", b(IMPORT, uses))],
            ),
            (
                "another file of a",
                vec![
                    go_mod(),
                    a(),
                    b(IMPORT, uses),
                    unchanged("a/x.go", &tag("package a\n")),
                ],
            ),
            (
                "another file of b",
                vec![
                    go_mod(),
                    a(),
                    b(IMPORT, uses),
                    unchanged("b/x.go", &tag("package b\n")),
                ],
            ),
            (
                "type of a test file",
                vec![go_mod(), at("a/a_test.go", a()), b(IMPORT, uses)],
            ),
            (
                "two packages in the directory",
                vec![
                    go_mod(),
                    a(),
                    b(IMPORT, uses),
                    unchanged("a/x.go", "package other\n"),
                ],
            ),
        ]);
    }
}

#[test]
fn a_use_that_may_never_have_compiled_is_not_reported() {
    let lower = |text: &str| text.replace("Run()", "run()");
    // In `k2` too, or another check reports the field as removed.
    let field = |text: &str| text.replace("struct{}", "struct{ n int }");
    let changed = |a: File, uses: &str| vec![unchanged("go.mod", GO_MOD), a, b(IMPORT, uses)];
    not_found(vec![
        ("positional", changed(each(a(), field), "var X = a.K{1}")),
        ("unexported field", changed(each(a(), field), "var X = a.K{n: 1}")),
        (
            "unknown method",
            using("func Y(k *a.K) { k.Never() }"),
        ),
        (
            "unexported method",
            changed(each(a(), lower), "func Y(k *a.K) { k.run() }"),
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    for uses in [LITERAL, CALL] {
        let used = user(IMPORT, uses);
        let edited = format!("{used}\nfunc W() {{}}\n");
        let own = swap(&used, "package b", "package c");
        let dot = "package c\n\nimport . \"ex.com/m/a\"\n\nvar V K\n";
        let go_mod = || unchanged("go.mod", GO_MOD);
        not_found(vec![
            (
                "all on the converting side",
                vec![go_mod(), a(), file("b/b.go", B, &used, B)],
            ),
            (
                "all on the other side",
                vec![
                    go_mod(),
                    file("a/a.go", A, A, INTERFACE),
                    file("b/b.go", B, B, &used),
                ],
            ),
            (
                "in base",
                vec![go_mod(), a(), file("b/b.go", &used, &used, &edited)],
            ),
            (
                "the converting side has its own",
                vec![go_mod(), a(), b(IMPORT, uses), file("c/c.go", "", &own, "")],
            ),
            (
                "the converting side has its own in the package",
                vec![
                    go_mod(),
                    a(),
                    b(IMPORT, uses),
                    file("a/u.go", "", "package a\n\nvar V = K{}\n", ""),
                ],
            ),
            (
                "the converting side imports with a dot",
                vec![go_mod(), a(), b(IMPORT, uses), file("c/c.go", "", dot, "")],
            ),
            (
                "no conversion",
                vec![go_mod(), unchanged("a/a.go", A), b(IMPORT, uses)],
            ),
        ]);
    }
}

#[test]
fn a_use_in_the_package_is_reported_next_to_one_in_another() {
    let own = file("a/u.go", "", "", "package a\n\nvar V = K{}\n");
    let files = and(own);
    for side in SIDES {
        let here = Finding {
            path: Some("a/u.go".to_string()),
            ..finding("K", &literal("K{}").1, side)
        };
        let there = finding("K", &literal("a.K{}").1, side);
        assert_eq!(findings("both", &files, side, None), [here, there]);
    }
}
