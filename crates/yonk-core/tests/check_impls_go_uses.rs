//! A Go interface one side gives a new method, or whose method it changes, and
//! a type the other side adds with a use as that interface: an argument, a
//! value in a literal, or an assertion (bead yonk-1lp83.187). All in one
//! package; `check_impls_go_same_package.rs` has the returns.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const GO_MOD: &str = "module m\n\ngo 1.21\n";
const IFACE: &str = "package a

type I interface {
	Run()
}
";
const USER: &str = "package a

func F() {}
";
const TYPE: &str = "
type C struct{}

func (C) Run() {}
";
/// A file whose base has `old`: one side replaces it with `new`, the other
/// adds `added` at the end.
fn edited(path: &'static str, base: &str, (old, new): (&str, &str), added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path,
        base: base.to_string(),
        grown: base.replacen(old, new, 1),
        typed: format!("{base}{added}"),
    }
}

/// A file only the type's side changes.
fn typed(path: &'static str, base: &str, added: &str) -> File {
    edited(path, base, ("", ""), added)
}

/// A file only the interface's side changes, by adding `added` at the end.
fn grown(path: &'static str, base: &str, added: &str) -> File {
    let f = typed(path, base, added);
    File {
        grown: f.typed,
        typed: f.grown,
        ..f
    }
}

/// A file whose interface gains the method `Stop`.
fn grows(path: &'static str, iface: &str) -> File {
    edited(path, iface, ("\tRun()\n", "\tRun()\n\tStop()\n"), "")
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
            let parsed = match Language::from_path(Path::new(f.path)) {
                Some(lang) => parse_entities(lang, src),
                None => continue, // go.mod
            };
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
        merged.push(text);
    }
    merged
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Every finding, of any kind, when `side` adds the method.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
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
    check_merge(&versions)
}

/// The finding on `C` in `path`, with `{grower}` and `{author}` in `message`
/// replaced.
fn finding(path: &str, message: &str, side: MergeSide) -> Finding {
    let (grower, author) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: "C".to_string(),
        side: Some(side),
        message: message
            .replace("{grower}", grower)
            .replace("{author}", author),
    }
}

fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    for side in SIDES {
        let want = finding(path, message, side);
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}


/// `I` gains `Stop` while the other side adds `added` to `u.go`.
fn with(added: &str) -> Vec<File> {
    vec![grows("i.go", IFACE), typed("u.go", USER, added)]
}

/// [`with`], after `TYPE`: `uses` starts at line 9 of `u.go`.
fn using(uses: &str) -> Vec<File> {
    with(&format!("{TYPE}{uses}"))
}

/// `I`'s method `Run<old>` becomes `Run<new>`, while the other side adds `C`
/// with `Run<own>` and `uses`. Both files may use the types of `t.go`.
fn resigned([old, new, own]: [&str; 3], uses: &str) -> Vec<File> {
    let iface = IFACE.replace("Run()", &format!("Run{old}"));
    let (old, new) = (format!("Run{old}"), format!("Run{new}"));
    let ty = TYPE.replace("Run() {}", &format!("Run{own} {{ panic(0) }}"));
    vec![
        edited("i.go", &iface, (&old, &new), ""),
        typed("u.go", USER, &format!("{ty}{uses}")),
        typed("t.go", "package a\n\ntype MyInt = int\n\ntype T struct{}\n", ""),
    ]
}

const ASSERT: &str = "\nvar _ I = C{}\n";
const CALL: &str = "\nfunc Use(i I) {}\n\nfunc U() { Use(C{}) }\n";

const LACKS: &str = "`I` gained method `Stop` in {grower}, but `C` from {author} is used as it \
                     (line {line}) and lacks it";
const IS_OLD: &str = "`I` changed the signature of `Run` in {grower}, but `C` from {author} is \
                      used as it (line {line}) and has the old one";
const ASSERTED_OLD: &str = "`I` changed the signature of `Run` in {grower}, but `C` from {author} \
                            is asserted to implement it and has the old one";

/// Exactly one finding in both side orders: `message`, at the line of `u.go`.
fn found(message: &str, cases: Vec<(&str, Vec<File>, usize)>) {
    for (name, files, line) in cases {
        let message = message.replace("{line}", &line.to_string());
        assert_found(name, &files, "u.go", &message);
    }
}

// ---------------------------------------------------------------- Reported

/// A bead's case: `a.go` changes on one side, `b.go` on the other.
fn bead_case(old: &str, new: &str, user: &str) -> Vec<File> {
    let iface = format!("package m\n\ntype I interface {{\n{old}}}\n");
    vec![
        typed("go.mod", GO_MOD, ""),
        edited("a.go", &iface, (old, new), ""),
        typed("b.go", "package m\n", user),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    let (run, stop) = ("\tRun()\n", "\tRun()\n\tStop()\n");
    let embedded_iface = bead_case(
        run,
        stop,
        "
type C struct{}

func (C) Run() {}

func Use(i I) {}

func U() {
	Use(C{})
}
",
    );
    let map = bead_case(
        run,
        stop,
        "
type C struct{}

func (C) Run() {}

var X = map[string]I{\"c\": C{}}
",
    );
    let method_sig = bead_case(
        "\tRun(a int)\n",
        "\tRun(a, b int)\n",
        "
type C struct{}

func (C) Run(a int) {}

var _ I = C{}
",
    );
    let at = |line| LACKS.replace("{line}", line);
    assert_found("go-embedded-iface", &embedded_iface, "b.go", &at("10"));
    assert_found("go-iface-map", &map, "b.go", &at("7"));
    assert_found("go-iface-method-sig", &method_sig, "b.go", ASSERTED_OLD);
}

#[test]
fn an_argument_is_reported() {
    let on_pointer = TYPE.replace("(C)", "(c *C)");
    let call = |params: &str, args: &str| {
        using(&format!("\nfunc Use({params}) {{}}\n\nfunc U() {{ Use({args}) }}\n"))
    };
    let mut elsewhere = using("\nfunc U() { Use(C{}) }\n");
    elsewhere.push(typed("w.go", "package a\n\nfunc Use(i I) {}\n", ""));
    let mut cases = vec![
        ("literal", call("i I", "C{}"), 11),
        ("no parameter name", call("I", "C{}"), 11),
        ("pointer", call("i I", "&C{}"), 11),
        ("nil pointer", call("i I", "(*C)(nil)"), 11),
        ("second argument", call("n int, i I", "1, C{}"), 11),
        ("one declaration", call("a, b I", "nil, C{}"), 11),
        ("before `...`", call("i I, n ...int", "C{}, 1, 2"), 11),
        ("no value for `...`", call("i I, n ...int", "C{}"), 11),
        ("function in another file", elsewhere, 9),
        (
            "pointer receiver",
            with(&format!("{on_pointer}{}", CALL.replace("C{}", "&C{}"))),
            11,
        ),
        (
            "in a closure",
            using("\nfunc Use(i I) {}\n\nvar F2 = func() {\n\tfunc() { Use(C{}) }()\n}\n"),
            12,
        ),
        (
            "in a method",
            using("\nfunc Use(i I) {}\n\ntype S int\n\nfunc (s S) U() { Use(C{}) }\n"),
            13,
        ),
    ];
    for file in &mut cases[0].1 {
        // Nothing needs the word `return`.
        assert!(!file.typed.contains("return"));
    }
    found(LACKS, cases);
}

#[test]
fn a_value_in_a_literal_is_reported() {
    let var = |value: &str| using(&format!("\nvar X = {value}\n"));
    let fields = |fields: &str, value: &str| {
        using(&format!("\ntype S struct {{ {fields} }}\n\nvar X = {value}\n"))
    };
    found(
        LACKS,
        vec![
            ("map", var("map[string]I{\"c\": C{}}"), 9),
            ("slice", var("[]I{C{}}"), 9),
            ("slice with an index", var("[]I{2: &C{}}"), 9),
            ("array", var("[2]I{nil, C{}}"), 9),
            ("array of any length", var("[...]I{C{}}"), 9),
            ("nested", var("[]any{[]I{C{}}}"), 9),
            ("in a function", using("\nfunc U() {\n\t_ = []I{\n\t\tC{},\n\t}\n}\n"), 11),
            ("field", fields("n int; f I", "S{f: C{}}"), 11),
            ("one of two fields", fields("e, f I", "&S{f: &C{}}"), 11),
            ("position", fields("n int; f I", "S{1, C{}}"), 11),
        ],
    );
}

#[test]
fn a_changed_signature_is_reported() {
    let cases = [
        ("one more parameter", ["(a int)", "(a, b int)", "(a int)"]),
        ("other names", ["(a int)", "(a, b int)", "(x int)"]),
        ("no parameter left", ["(a MyInt)", "()", "(a MyInt)"]),
        ("another type", ["(a int)", "(a string)", "(a int)"]),
        ("a new result", ["()", "() error", "()"]),
        ("another result", ["() int", "() (n string)", "() int"]),
        ("two results", ["() int", "() (int, error)", "() int"]),
        ("variadic", ["(a []int)", "(a ...int)", "(a []int)"]),
        ("pointer", ["(t T)", "(t *T)", "(t T)"]),
        ("no pointer", ["(t *T)", "(t T)", "(t *T)"]),
        ("slice", ["(t T)", "(t []T)", "(t T)"]),
        ("map", ["(t map[string]T)", "(t map[int]T)", "(t map[string]T)"]),
        ("basic and built", ["(t int)", "(t []int)", "(t int)"]),
        ("two names of a type", ["(b byte)", "(b int)", "(b uint8)"]),
        ("parentheses", ["(b (int))", "(b string)", "(b int)"]),
        (
            "next to an unclear type",
            ["(f func())", "(f func(), n int)", "(f func())"],
        ),
    ];
    let of = |uses: &str, line| {
        let case = |(name, sigs)| (name, resigned(sigs, uses), line);
        cases.map(case).to_vec()
    };
    found(ASSERTED_OLD, of(ASSERT, 9));
    found(IS_OLD, of(CALL, 11));
    let run = ["(a int)", "(a, b int)", "(a int)"];
    found(
        IS_OLD,
        vec![
            ("return", resigned(run, "\nfunc G() I { return C{} }\n"), 9),
            ("map", resigned(run, "\nvar X = map[int]I{1: C{}}\n"), 9),
        ],
    );
}

#[test]
fn an_interface_of_another_package_is_reported_for_its_new_signature() {
    let files = |old: &str, new: &str, own: &str| {
        let iface = format!("package a\n\ntype T = int\n\ntype I interface {{\n\tRun{old}\n}}\n");
        let user = format!(
            "\ntype C struct{{}}\n\nfunc (C) Run{own} {{}}\n\nvar _ a.I = C{{}}\n"
        );
        vec![
            typed("go.mod", GO_MOD, ""),
            edited("a/i.go", &iface, (&format!("Run{old}"), &format!("Run{new}")), ""),
            typed("b/u.go", "package b\n\nimport \"m/a\"\n\ntype T = int\n", &user),
        ]
    };
    let message = "`a.I` changed the signature of `Run` in {grower}, but `C` from {author} is \
                   used as it (line 11) and has the old one";
    let sigs = files("(n int)", "(n, m int)", "(n int)");
    assert_found("foreign", &sigs, "b/u.go", message);
    // `T` is not the same type in both.
    not_found(vec![("a name", files("(n T)", "(n T, m int)", "(n T)"))]);
}

#[test]
fn every_change_is_named() {
    let iface = "package a\n\ntype I interface {\n\tRun(a int)\n\tWalk()\n}\n";
    let ty = "\ntype C struct{}\n\nfunc (C) Run(a int) {}\nfunc (C) Walk() {}\n";
    let files = |new: &str| {
        vec![
            edited("i.go", iface, ("\tRun(a int)\n\tWalk()\n", new), ""),
            typed("u.go", USER, &format!("{ty}{CALL}")),
        ]
    };
    let both = "`I` gained method `Stop` and changed the signature of `Run` in {grower}, but `C` \
                from {author} is used as it (line 12) and lacks `Stop` and has the old signature \
                of `Run`";
    let two = "`I` changed the signatures of `Run`, `Walk` in {grower}, but `C` from {author} is \
               used as it (line 12) and has the old ones";
    assert_found("both", &files("\tRun()\n\tStop()\n\tWalk()\n"), "u.go", both);
    assert_found("two", &files("\tRun()\n\tWalk() int\n"), "u.go", two);
}

#[test]
fn many_uses_give_one_finding() {
    let uses = format!("{CALL}\nvar X = []I{{C{{}}}}\n\nfunc G() I {{ return C{{}} }}\n");
    found(LACKS, vec![("first use", using(&uses), 11)]);
    let message = "`I` gained method `Stop` in {grower}, but `C` from {author} is asserted to \
                   implement it and lacks it";
    let files = using(&format!("{CALL}{ASSERT}"));
    assert_found("asserted too", &files, "u.go", message);
}

// ------------------------------------------------------------ Not reported

#[test]
fn a_type_that_embeds_something_is_not_reported() {
    let embeds = TYPE.replace("struct{}", "struct{ E }");
    let e = "\ntype E struct{}\n\nfunc (E) Stop() {}\n";
    not_found(vec![
        ("argument", with(&format!("{embeds}{e}{CALL}"))),
        ("literal", with(&format!("{embeds}{e}\nvar X = []I{{C{{}}}}\n"))),
    ]);
    let mut files = resigned(["(a int)", "(a, b int)", "(a int)"], ASSERT);
    files[1].typed = files[1].typed.replace("C struct{}", "C struct{ T }");
    not_found(vec![("signature", files)]);
}

#[test]
fn a_type_that_is_not_exactly_the_interface_is_not_reported() {
    let param = |params: &str, args: &str| {
        using(&format!(
            "\ntype J interface{{ Run() }}\n\nfunc Use({params}) {{}}\n\nfunc U() {{ Use({args}) }}\n"
        ))
    };
    let var = |value: &str| {
        using(&format!(
            "\ntype J interface{{ Run() }}\n\ntype S struct {{ f any; J; g *I }}\n\nvar X = {value}\n"
        ))
    };
    not_found(vec![
        ("any", param("i any", "C{}")),
        ("another interface", param("i J", "C{}")),
        ("the type", param("c C", "C{}")),
        ("pointer", param("i *I, c any", "nil, C{}")),
        ("variadic", param("i ...I", "C{}")),
        ("the other parameter", param("i I, c any", "nil, C{}")),
        ("map of any", var("map[string]any{\"c\": C{}}")),
        ("map key", var("map[I]any{C{}: 1}")),
        ("another map", var("map[string]J{\"c\": C{}}")),
        ("slice of the type", var("[]C{C{}}")),
        ("slice of slices", var("[][]any{{C{}}}")),
        ("field of any", var("S{f: C{}}")),
        ("embedded field", var("S{J: C{}}")),
        ("positions", var("S{C{}, C{}, nil}")),
    ]);
}

#[test]
fn a_signature_that_may_be_equal_is_not_reported() {
    let cases = [
        ("renamed", ["(a int)", "(b int)", "(a int)"]),
        ("name added", ["(int)", "(a int)", "(x int)"]),
        ("grouped", ["(a int, b int)", "(a, b int)", "(a int, b int)"]),
        ("named result", ["() int", "() (n int)", "() int"]),
        ("any", ["(a any)", "(a interface{})", "(a any)"]),
        ("byte", ["(a []byte)", "(a []uint8)", "(a []byte)"]),
        ("rune", ["(a int32)", "(a rune)", "(a int32)"]),
        ("alias", ["(a int)", "(a MyInt)", "(a int)"]),
        ("two names", ["(a T)", "(a MyInt)", "(a T)"]),
        ("functions", ["(f func(int))", "(f func(a int))", "(f func(int))"]),
        // Written for the new signature, or for neither.
        ("new already", ["(a int)", "(a, b int)", "(a, b int)"]),
        ("neither", ["(a int)", "(a, b int)", "()"]),
    ];
    for uses in [ASSERT, CALL] {
        not_found(cases.map(|(name, sigs)| (name, resigned(sigs, uses))).to_vec());
    }
}

#[test]
fn a_predeclared_name_with_another_meaning_is_not_reported() {
    let mut files = resigned(["(a int)", "(a string)", "(a int)"], ASSERT);
    files.push(typed("s.go", "package a\n\ntype string = int\n", ""));
    not_found(vec![("string", files)]);
}

#[test]
fn a_name_that_may_be_something_else_is_not_reported() {
    let user = |code: &str| {
        using(&format!(
            "\nfunc Use(i I) {{}}\n\ntype S struct{{ f I }}\n{code}"
        ))
    };
    let local = "\n\ttype C struct{ I }\n";
    not_found(vec![
        ("type", user(&format!("\nfunc U() {{{local}\tUse(C{{}})\n}}\n"))),
        (
            "type, in a literal",
            user(&format!("\nfunc U() {{{local}\t_ = []I{{C{{}}}}\n}}\n")),
        ),
        ("interface", user("\nfunc U() {\n\ttype I any\n\t_ = []I{C{}}\n}\n")),
        ("parameter", user("\nfunc U(Use func(any)) { Use(C{}) }\n")),
        ("variable", user("\nfunc U() {\n\tUse := func(any) {}\n\tUse(C{})\n}\n")),
        (
            "variadic parameter",
            user("\nfunc U(Use ...any) { Use[0].(func(any))(C{}) }\n"),
        ),
        (
            "type switch",
            user("\nfunc U(v any) {\n\tswitch Use := v.(type) {\n\tcase func(any):\n\t\tUse(C{})\n\t}\n}\n"),
        ),
        (
            "received",
            user("\nfunc U(c chan func(any)) {\n\tselect {\n\tcase Use := <-c:\n\t\tUse(C{})\n\t}\n}\n"),
        ),
        (
            "struct",
            user("\nfunc U() {\n\ttype S struct{ f any }\n\t_ = S{f: C{}}\n\t_ = S{C{}}\n}\n"),
        ),
        ("method", using("\ntype S int\n\nfunc (S) Use(i any) {}\n\nfunc U(s S) { s.Use(C{}) }\n")),
    ]);
}

#[test]
fn generic_code_is_not_reported() {
    let in_generic = |head: &str| {
        using(&format!(
            "\nfunc Use(i I) {{}}\n\ntype S[P any] struct{{}}\n\n{head} {{ Use(C{{}}) }}\n"
        ))
    };
    not_found(vec![
        (
            "called function",
            using("\nfunc Use[P any](i I, p P) {}\n\nfunc U() {\n\tUse(C{}, 1)\n\tUse[int](C{}, 1)\n}\n"),
        ),
        ("function", in_generic("func U[P any]()")),
        ("method", in_generic("func (s S[P]) U()")),
        (
            "struct",
            using("\ntype S[P any] struct{ f I }\n\nvar X = S[int]{f: C{}}\n"),
        ),
    ]);
}

#[test]
fn a_file_that_some_builds_leave_out_is_not_reported() {
    let split = |heads: [&str; 3], path: &'static str| {
        let user = format!("package a\n{TYPE}\nfunc U() {{ Use(C{{}}) }}\n");
        vec![
            grows("i.go", &format!("{}{IFACE}", heads[0])),
            typed("u.go", "", &format!("{}{user}", heads[1])),
            typed(path, &format!("{}package a\n\nfunc Use(i I) {{}}\n", heads[2]), ""),
        ]
    };
    let tag = "//go:build linux\n\n";
    let on = |i: usize| {
        let mut heads = [""; 3];
        heads[i] = tag;
        split(heads, "w.go")
    };
    found(LACKS, vec![("no tag", split([""; 3], "w.go"), 7)]);
    let mut generated = using(CALL);
    generated.push(grown("g.go", "package a\n", "\n//go:generate mockgen\n"));
    not_found(vec![
        ("interface", on(0)),
        ("type and use", on(1)),
        ("function", on(2)),
        ("name of the function's file", split([""; 3], "w_windows.go")),
        ("function in a test file", split([""; 3], "w_test.go")),
        ("go:generate", generated),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let user = format!("{TYPE}{CALL}");
    let on_pointer = TYPE.replace("(C)", "(c *C)");
    let run = ["(a int)", "(a, b int)", "(a int)"];
    let one_side = |mut files: Vec<File>| {
        let f = &mut files[1];
        std::mem::swap(&mut f.grown, &mut f.typed);
        files.push(typed("o.go", "package a\n", "\ntype D struct{}\n"));
        files
    };
    let mut pointer_sig = resigned(run, ASSERT);
    pointer_sig[1].typed = pointer_sig[1].typed.replace("func (C)", "func (*C)");
    let old = |added: &str| {
        let base = format!("{USER}{TYPE}");
        vec![grows("i.go", IFACE), typed("u.go", &base, added)]
    };
    let grown_iface = IFACE.replace("\tRun()\n", "\tRun()\n\tStop()\n");
    not_found(vec![
        ("one side, argument", one_side(using(CALL))),
        ("one side, signature", one_side(resigned(run, ASSERT))),
        ("type in base", old(CALL)),
        (
            "all in base",
            vec![
                edited("i.go", &grown_iface, ("\tStop()\n", "\tStop()\n\tX()\n"), ""),
                typed("u.go", &format!("{USER}{user}"), "\ntype D struct{}\n"),
            ],
        ),
        (
            "`Stop` in base",
            vec![
                grown("i.go", &grown_iface, "\ntype N int\n"),
                typed("u.go", USER, &user),
            ],
        ),
        ("`Run` on the pointer", with(&format!("{on_pointer}{CALL}"))),
        ("`Run` on the pointer, asserted", pointer_sig),
        ("wrong argument count", using("\nfunc Use(i I) {}\n\nfunc U() { Use(C{}, 1) }\n")),
        (
            "too few values",
            using("\ntype S struct{ f, g I }\n\nvar X = S{C{}}\n"),
        ),
    ]);
}
