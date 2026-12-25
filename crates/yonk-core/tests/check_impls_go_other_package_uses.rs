//! A Go interface one side gives a new method, and a type the other side adds
//! in another package with a use as that interface: a variable with a name, one
//! of several results, an argument of a method, and any use through an import
//! with an alias (bead yonk-1lp83.259). `check_impls_go.rs` has the blank
//! variable and the only result.
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the type.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    grown: String,
    typed: String,
}

const GO_MOD: &str = "module ex.com/m

go 1.22
";
/// `a/a.go`, before `I` gains `Stop`.
const A: &str = "package a

type I interface {
	Run() int
}

type S struct{}

func (s S) Use(i I) int { return i.Run() }

func Use2(n int, is ...I) int { return n }
";
/// `b/b.go`, before it gains the import, the type and the use.
const B: &str = "package b

func Z() int { return 0 }
";
const IMPORT: &str = "import \"ex.com/m/a\"";
const TYPE: &str = "type C struct{}

func (c C) Run() int { return 1 }
";
const STOP: &str = "\nfunc (c C) Stop() int { return 1 }\n";

/// The bead's cases: the import and the use, which is on line 11.
const VAR: &str = "var X a.I = C{}";
const RESULTS: &str = "func New() (a.I, error) { return C{}, nil }";
const ARGUMENT: &str = "func Y(s a.S) int { return s.Use(C{}) }";
const ALIASED: (&str, &str) = ("import q \"ex.com/m/a\"", "var _ q.I = C{}");

/// The bead's cases.
const FORMS: [(&str, &str); 4] = [
    (IMPORT, VAR),
    (IMPORT, RESULTS),
    (IMPORT, ARGUMENT),
    ALIASED,
];

/// A file that no side changes.
fn unchanged(path: &'static str, text: &str) -> File {
    typed(path, text, text)
}

/// A file only the type's side changes.
fn typed(path: &'static str, base: &str, typed: &str) -> File {
    File {
        path,
        base: base.to_string(),
        grown: base.to_string(),
        typed: typed.to_string(),
    }
}

/// `text`, whose interface gains `Stop`.
fn grow(text: &str) -> String {
    assert!(text.contains("\tRun() int\n"), "{text}");
    text.replacen("\tRun() int\n", "\tRun() int\n\tStop() int\n", 1)
}

/// A file whose interface gains `Stop` on one side.
fn grows(path: &'static str, text: &str) -> File {
    File {
        grown: grow(text),
        ..unchanged(path, text)
    }
}

/// `b/b.go` on the type's side.
fn user(import: &str, ty: &str, uses: &str) -> String {
    format!("package b\n\n{import}\n\nfunc Z() int {{ return 0 }}\n\n{ty}\n{uses}\n")
}

/// The bead's files: `a.I` in `a` gains `Stop` while `b/b.go` becomes `b`.
fn merge_of(a: &str, b: &str) -> Vec<File> {
    vec![
        unchanged("go.mod", GO_MOD),
        grows("a/a.go", a),
        typed("b/b.go", B, b),
    ]
}

/// The bead's files with another use.
fn using(uses: &str) -> Vec<File> {
    merge_of(A, &user(IMPORT, TYPE, uses))
}

/// The bead's files with `ARGUMENT` and another package `a`.
fn calling(a: &str) -> Vec<File> {
    merge_of(a, &user(IMPORT, TYPE, ARGUMENT))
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
        let text = merge(f, &f.grown, &f.typed);
        assert_eq!(text, merge(f, &f.typed, &f.grown), "{name}");
        for src in [&f.base, &f.grown, &f.typed, &text] {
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

/// Every finding, of any kind, when `side` adds the method.
fn findings(name: &str, files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let merged = merged_all(name, files);
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.grown, &f.typed),
                MergeSide::Theirs => (&f.typed, &f.grown),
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

/// The finding that `C`, used as `iface` in `b/b.go` at `line`, lacks `Stop`.
fn lacks_stop(iface: &str, line: usize, side: MergeSide) -> Finding {
    let (grower, author) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("b/b.go".to_string()),
        kind: FindingKind::MissingField,
        symbol: "C".to_string(),
        side: Some(side),
        message: format!(
            "`{iface}` gained method `Stop` in {grower}, but `C` from {author} is used as it \
             (line {line}) and lacks it"
        ),
    }
}

/// Exactly one finding in both side orders.
fn found(cases: Vec<(&str, Vec<File>, usize)>) {
    for (name, files, line) in cases {
        for side in SIDES {
            let got = findings(name, &files, side, None);
            assert_eq!(got, [lacks_stop("a.I", line, side)], "{name} ({side:?})");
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

// ---------------------------------------------------------------- Reported

#[test]
fn the_beads_cases_are_reported_once() {
    let cases = [
        ("go-impl-named-var", FORMS[0], "a.I"),
        ("go-impl-multi-return", FORMS[1], "a.I"),
        ("go-impl-method-arg", FORMS[2], "a.I"),
        ("go-impl-alias-import", FORMS[3], "q.I"),
    ];
    for (name, (import, uses), iface) in cases {
        let files = merge_of(A, &user(import, TYPE, uses));
        let root = ("go.mod", GO_MOD);
        for side in SIDES {
            let want = [lacks_stop(iface, 11, side)];
            assert_eq!(findings(name, &files, side, None), want, "{name}");
            // `go.mod` is not in the merge, as in the CLI.
            let changed = &files[1..];
            let in_repo = |repo| findings(name, changed, side, Some(&Repo(repo)));
            assert_eq!(in_repo(vec![root]), want, "{name}");
            let nested = ("a/go.mod", "module ex.com/m/a\n");
            assert_eq!(in_repo(vec![root, nested]), [], "{name}");
            assert_eq!(in_repo(vec![]), [], "{name}");
        }
    }
}

#[test]
fn other_ways_to_write_them_are_reported() {
    found(vec![
        ("a variable, &C{}", using("var X a.I = &C{}"), 11),
        ("a variable, nil", using("var X a.I = (*C)(nil)"), 11),
        (
            "grouped variables",
            using("var (\n\tn     = 1\n\tX a.I = C{}\n)"),
            13,
        ),
        (
            "the second result",
            using("func New() (int, a.I) { return 1, &C{} }"),
            11,
        ),
        (
            "named results",
            using("func New() (i a.I, err error) {\n\treturn C{}, nil\n}"),
            12,
        ),
        (
            "two names of one type",
            using("func New() (i, j a.I) { return nil, C{} }"),
            11,
        ),
        (
            "a result in parentheses",
            using("func New() (i a.I) { return C{} }"),
            11,
        ),
        (
            "results of a method",
            using("type T struct{}\n\nfunc (T) New() (a.I, error) { return C{}, nil }"),
            13,
        ),
        (
            "a pointer parameter",
            using("func Y(s *a.S) int { return s.Use(&C{}) }"),
            11,
        ),
        (
            "a call in a method and a closure",
            using("func (c C) Y(n int, s a.S) {\n\tgo func() { s.Use(C{}) }()\n}"),
            12,
        ),
        (
            "several uses",
            using(&format!("{RESULTS}\n\n{ARGUMENT}\n\n{VAR}")),
            11,
        ),
        (
            "one use after another that is not certain",
            using("func Y(s a.S, C int) int { return s.Use(D{}) }\n\nvar X a.I = C{}\n\ntype D struct{}"),
            13,
        ),
    ]);
}

#[test]
fn an_argument_is_reported_without_a_var_or_a_return() {
    let a = "package a\n\ntype I interface {\n\tRun() int\n}\n\ntype S struct{}\n\n\
             func (s *S) Use(n int, i I, rest ...int) {}\n";
    let b = format!("package b\n\n{IMPORT}\n\ntype C struct{{}}\n\n");
    let b = format!("{b}func (c C) Run() int {{ panic(1) }}\n\nfunc Y(s *a.S) {{ s.Use(1, C{{}}, 2, 3) }}\n");
    let files = vec![
        unchanged("go.mod", GO_MOD),
        grows("a/a.go", a),
        typed("b/b.go", "package b\n", &b),
    ];
    assert!(files
        .iter()
        .all(|f| !f.typed.contains("var") && !f.typed.contains("return")));
    found(vec![("a call", files, 9)]);
}

#[test]
fn every_form_is_reported_through_an_alias() {
    let import = ALIASED.0;
    for uses in [VAR, RESULTS, ARGUMENT, "func F() a.I { return C{} }"] {
        let uses = uses.replace("a.", "q.");
        let files = merge_of(A, &user(import, TYPE, &uses));
        for side in SIDES {
            let got = findings(&uses, &files, side, None);
            assert_eq!(got, [lacks_stop("q.I", 11, side)], "{uses}");
        }
    }
    // The alias may be the name of the package, or the directory's may differ.
    let same = user("import a \"ex.com/m/a\"", TYPE, VAR);
    let renamed = A.replace("package a", "package z");
    found(vec![
        ("the package's own name", merge_of(A, &same), 11),
        ("a package with another name", merge_of(&renamed, &same), 11),
        (
            "tests beside the interface",
            [
                merge_of(A, &same),
                vec![unchanged("a/a_test.go", "package a_test\n")],
            ]
            .concat(),
            11,
        ),
    ]);
}

#[test]
fn the_method_may_be_in_another_file() {
    let (head, method) = A.split_once("type S struct{}\n").unwrap();
    let split = |path| {
        let method = format!("package a\n\ntype S struct{{}}\n{method}");
        [calling(head), vec![unchanged(path, &method)]].concat()
    };
    found(vec![("another file", split("a/s.go"), 11)]);
    not_found(vec![
        ("a test file", split("a/s_test.go")),
        ("a file for Linux", split("a/s_linux.go")),
    ]);
}

// ------------------------------------------------------------------ Silent

#[test]
fn a_type_that_has_the_method_is_not_reported() {
    let mut cases = Vec::new();
    for (import, uses) in FORMS {
        let with = |ty: &str| merge_of(A, &user(import, ty, uses));
        let embeds = format!(
            "type E struct{{}}\n\nfunc (E) Stop() int {{ return 1 }}\n\n{}",
            TYPE.replace("C struct{}", "C struct{ E }")
        );
        let elsewhere = format!("package b\n{STOP}");
        cases.extend([
            ("itself", with(&format!("{TYPE}{STOP}"))),
            ("through an embedded field", with(&embeds)),
            (
                "in another file",
                [
                    with(TYPE),
                    vec![typed("b/c.go", "package b\n", &elsewhere)],
                ]
                .concat(),
            ),
        ]);
    }
    not_found(cases);
}

#[test]
fn a_receiver_that_is_not_certain_is_not_reported() {
    let body = |params: &str, body: &str| using(&format!("func Y({params}) {{\n{body}\n}}"));
    not_found(vec![
        (
            "declared again by :=",
            body("s a.S, t T", "\tif s := t; true {\n\t\ts.Use(C{})\n\t}"),
        ),
        (
            "declared again by var",
            body("s a.S, t T", "\t{\n\t\tvar s = t\n\t\ts.Use(C{})\n\t}"),
        ),
        (
            "a closure's parameter",
            body("s a.S", "\t_ = func(s T) { s.Use(C{}) }"),
        ),
        (
            "a range variable",
            body("s a.S, ts []T", "\tfor _, s := range ts {\n\t\ts.Use(C{})\n\t}"),
        ),
        (
            "a type switch",
            body("s a.S, x any", "\tswitch s := x.(type) {\n\tcase T:\n\t\ts.Use(C{})\n\t}"),
        ),
        (
            "a received value",
            body("s a.S, x chan T", "\tselect {\n\tcase s := <-x:\n\t\ts.Use(C{})\n\t}"),
        ),
        (
            "a local type C",
            body("s a.S", "\ttype C struct{ a.I }\n\ts.Use(C{})"),
        ),
        ("a parameter C", body("s a.S, C *func(any) a.I", "\ts.Use((*C)(nil))")),
        ("a local variable", body("", "\tvar s a.S\n\ts.Use(C{})")),
        ("a package-level variable", using("var s a.S\n\nfunc Y() { s.Use(C{}) }")),
        ("the result of a call", using("func G() a.S { return a.S{} }\n\nfunc Y() { G().Use(C{}) }")),
        ("a field", using("type T struct{ s a.S }\n\nfunc Y(t T) { t.s.Use(C{}) }")),
        ("a slice", body("s []a.S", "\ts[0].Use(C{})")),
        ("a pointer to a pointer", body("s **a.S", "\t(*s).Use(C{})")),
        ("variadic", body("s ...a.S", "\ts[0].Use(C{})")),
        ("a type of this package", using("type T struct{}\n\nfunc (T) Use(any) {}\n\nfunc Y(s T) { s.Use(C{}) }")),
        ("a generic function", using("func Y[P any](s a.S) { s.Use(C{}) }")),
        (
            "a method of a generic type",
            using("type G[P any] struct{}\n\nfunc (G[C]) Y(s a.S) { s.Use(C{}) }"),
        ),
        ("another value", body("s a.S, c C", "\ts.Use(c)")),
        ("a method value", body("s a.S", "\tf := s.Use\n\tf(C{})")),
    ]);
}

#[test]
fn a_method_that_is_not_certain_is_not_reported() {
    let a = |from: &str, to: &str| {
        assert!(A.contains(from), "{from}");
        A.replace(from, to)
    };
    let method = "func (s S) Use(i I) int { return i.Run() }";
    let with = |from, to| calling(&a(from, to));
    let call = |a: &str, call: &str| {
        let uses = format!("func Y(s a.S) int {{ return {call} }}");
        merge_of(a, &user(IMPORT, TYPE, &uses))
    };
    let variadic = a("Use(i I)", "Use(n int, is ...I)");
    not_found(vec![
        ("embeds a type", with("S struct{}", "S struct{ E }")),
        ("an interface", with("S struct{}", "S interface{ Use(i I) int }")),
        ("an alias", with("type S struct{}", "type T struct{}\n\ntype S = T")),
        ("a named type", with("type S struct{}", "type T struct{}\n\ntype S T")),
        ("generic", with("S struct{}", "S[P any] struct{}")),
        ("the type is not in the merge", with("type S struct{}\n\n", "")),
        ("the method is not in the merge", with(method, "")),
        (
            "declared twice",
            with(method, &format!("{method}\n\nfunc (s *S) Use(i I) int {{ return 1 }}")),
        ),
        (
            "a method of T whose receiver is named S",
            with(method, "type T struct{}\n\nfunc (S T) Use(i I) int { return i.Run() }"),
        ),
        ("a parameter of another type", with("Use(i I)", "Use(i any)")),
        ("a slice of it", with("Use(i I)", "Use(i []I)")),
        (
            "an interface of a third package",
            with("package a\n", "package a\n\nimport \"ex.com/m/c\"\n")
                .into_iter()
                .map(|f| File {
                    base: f.base.replace("(i I)", "(i c.I)"),
                    grown: f.grown.replace("(i I)", "(i c.I)"),
                    typed: f.typed.replace("(i I)", "(i c.I)"),
                    ..f
                })
                .collect(),
        ),
        ("too many arguments", call(A, "s.Use(C{}, 1)")),
        ("too few arguments", with("Use(i I)", "Use(i I, n int)")),
        ("for ...I", call(&variadic, "s.Use(1, C{})")),
        ("one of several for ...I", call(&variadic, "s.Use(1, C{}, C{})")),
        ("too few before ...", {
            let a = a("Use(i I)", "Use(i I, n int, is ...I)");
            call(&a, "s.Use(C{})")
        }),
        ("a function with ...I", call(A, "a.Use2(1, C{})")),
        ("type arguments", call(A, "s.Use[int](C{})")),
        (
            "not exported",
            merge_of(
                &a("Use(", "use("),
                &user(IMPORT, TYPE, &ARGUMENT.replace("Use(", "use(")),
            ),
        ),
    ]);
}

#[test]
fn an_import_that_is_not_certain_is_not_reported() {
    let mut cases = Vec::new();
    for (_, uses) in FORMS {
        let uses = uses.replace("q.", "a.");
        let with = |import: &str, uses: &str| merge_of(A, &user(import, TYPE, uses));
        cases.extend([
            ("dot", with("import . \"ex.com/m/a\"", &uses.replace("a.", ""))),
            ("blank", with("import _ \"ex.com/m/a\"", &uses)),
            ("another module", with("import a \"other.com/m/a\"", &uses)),
            ("an unknown path", with("import a \"ex.com/m/z\"", &uses)),
            (
                "an alias of another package",
                with("import (\n\ta \"ex.com/m/z\"\n\tq \"ex.com/m/a\"\n)", &uses),
            ),
            (
                "one alias twice",
                with("import (\n\ta \"ex.com/m/z\"\n\ta \"ex.com/m/a\"\n)", &uses),
            ),
            (
                "another name",
                with("import q \"ex.com/m/a\"", &uses),
            ),
        ]);
    }
    for (import, uses) in FORMS {
        let files = || merge_of(A, &user(import, TYPE, uses));
        cases.extend([
            ("no go.mod", files().split_off(1)),
            (
                "the interface's own module",
                [files(), vec![unchanged("a/go.mod", "module ex.com/m/a\n")]].concat(),
            ),
            (
                "the type's own module",
                [files(), vec![unchanged("b/go.mod", "module ex.com/m/b\n")]].concat(),
            ),
            (
                "two packages in the directory",
                [files(), vec![unchanged("a/z.go", "package z\n")]].concat(),
            ),
        ]);
    }
    not_found(cases);
}

#[test]
fn files_that_some_builds_leave_out_are_not_reported() {
    let tag = |text: &str| format!("//go:build linux\n\n{text}");
    let tagged = |f: &File| File {
        path: f.path,
        base: tag(&f.base),
        grown: tag(&f.grown),
        typed: tag(&f.typed),
    };
    let mut cases = Vec::new();
    for (import, uses) in FORMS {
        let files = merge_of(A, &user(import, TYPE, uses));
        for i in [1, 2] {
            let mut with_tag = files.clone();
            with_tag[i] = tagged(&files[i]);
            let mut with_name = files.clone();
            with_name[i].path = ["", "a/a_linux.go", "b/b_linux.go"][i];
            cases.extend([("go:build", with_tag), ("a name", with_name)]);
        }
        let ty = format!("package b\n\n{TYPE}");
        let split = |path| {
            let mut files = merge_of(A, &user(import, "", uses));
            files.push(typed(path, "package b\n", &ty));
            files
        };
        let mut in_c = split("b/c.go");
        for side in SIDES {
            assert_eq!(findings("split", &in_c, side, None).len(), 1, "{uses}");
        }
        in_c[3] = tagged(&in_c[3]);
        cases.extend([
            ("the type's file", in_c),
            ("the type's file by name", split("b/c_linux.go")),
        ]);
    }
    // `S`, its method and `I` in a file each.
    let parts = |tag_at: usize| {
        let (iface, rest) = A.split_once("type S struct{}\n").unwrap();
        let method = format!("package a\n{rest}");
        let mut files = calling(iface);
        files.push(unchanged("a/s.go", "package a\n\ntype S struct{}\n"));
        files.push(unchanged("a/use.go", &method));
        if let Some(f) = files.get_mut(tag_at) {
            *f = tagged(f);
        }
        files
    };
    found(vec![("no tag", parts(usize::MAX), 11)]);
    cases.extend([
        ("the file of S", parts(3)),
        ("the file of the method", parts(4)),
    ]);
    not_found(cases);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let mut cases = Vec::new();
    for (import, uses) in FORMS {
        let b = user(import, TYPE, uses);
        let files = merge_of(A, &b);
        let mut one_side = files.clone();
        one_side[2] = File {
            grown: b.clone(),
            ..unchanged("b/b.go", B)
        };
        let mut in_base = files.clone();
        in_base[1] = unchanged("a/a.go", &grow(A));
        let old = format!("{B}\n{TYPE}");
        let mut old_type = files.clone();
        old_type[2] = typed("b/b.go", &old, &b);
        let no_run = user(import, "type C struct{}\n", uses);
        let on_pointer = user(import, &TYPE.replace("c C", "c *C"), uses);
        cases.extend([
            ("one side makes both changes", one_side),
            ("Stop is in base", in_base),
            ("C is in base", old_type),
            ("C lacks Run", merge_of(A, &no_run)),
            ("only *C has Run", merge_of(A, &on_pointer)),
        ]);
    }
    not_found(cases);
}

#[test]
fn a_variable_or_a_result_of_another_form_is_not_reported() {
    let same_package = |uses: &str| {
        let added = format!("{A}\n{TYPE}\n{uses}\n");
        vec![
            unchanged("go.mod", GO_MOD),
            File {
                typed: added,
                ..grows("a/a.go", A)
            },
        ]
    };
    not_found(vec![
        ("two names", using("var X, Y a.I = C{}, C{}")),
        ("no type", using("var X = C{}")),
        ("a local variable", using("func F() {\n\tvar x a.I = C{}\n\t_ = x\n}")),
        ("a slice", using("var X []a.I = nil\n\nvar Y any = C{}")),
        (
            "the results of a call",
            using("func G() (C, error) { return C{}, nil }\n\nfunc F() (a.I, error) { return G() }"),
        ),
        (
            "a bare return",
            using("func F() (i a.I, err error) {\n\t_ = C{}\n\treturn\n}"),
        ),
        (
            "for another result",
            using("func F() (a.I, any) { return nil, C{} }"),
        ),
        (
            "a closure's results",
            using("func F() (a.I, error) {\n\t_ = func() (any, error) { return C{}, nil }\n\treturn nil, nil\n}"),
        ),
        (
            "a local type",
            using("func F() (a.I, error) {\n\ttype C struct{ a.I }\n\treturn C{}, nil\n}"),
        ),
        (
            "a type parameter",
            using("func F[C any]() (a.I, error) { return C{}, nil }"),
        ),
        ("in the interface's package, a variable", same_package("var X I = C{}")),
        (
            "in the interface's package, several results",
            same_package("func New() (I, error) { return C{}, nil }"),
        ),
        (
            "in the interface's package, a method",
            same_package("func Y(s S) int { return s.Use(C{}) }"),
        ),
    ]);
}
