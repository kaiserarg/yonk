//! A Go interface one side gives a new method, and a type the other side adds
//! with a function that returns it as that interface, all in one package (bead
//! yonk-1lp83.150).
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

const GO_MOD: &str = "module m\n\ngo 1.22\n";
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
const RETURN: &str = "
func G() I {
	return C{}
}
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

/// The bead's Go files: `added` in `u.go` while `I` gains `Stop`.
fn with(added: &str) -> Vec<File> {
    vec![grows("i.go", IFACE), typed("u.go", USER, added)]
}

/// The bead's Go files, with `TYPE` and `uses`.
fn using(uses: &str) -> Vec<File> {
    with(&format!("{TYPE}{uses}"))
}

/// The bead's Go files, with `iface` as `i.go`.
fn on(iface: &str) -> Vec<File> {
    let user = format!("{TYPE}{RETURN}");
    vec![grows("i.go", iface), typed("u.go", USER, &user)]
}

/// The interface, the type and the return in a file each, which start with
/// `heads`.
fn split(paths: [&'static str; 3], heads: [&str; 3]) -> Vec<File> {
    let user = |head| format!("{head}{USER}");
    let other = format!("{}package a\n", heads[1]);
    vec![
        grows(paths[0], &format!("{}{IFACE}", heads[0])),
        typed(paths[1], &other, TYPE),
        typed(paths[2], &user(heads[2]), RETURN),
    ]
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

/// Exactly one finding in both side orders: `C`, used in the file at the line,
/// lacks `Stop`.
fn found(cases: Vec<(&str, Vec<File>, &str, usize)>) {
    for (name, files, path, line) in cases {
        let message = format!(
            "`I` gained method `Stop` in {{grower}}, but `C` from {{author}} is used as it \
             (line {line}) and lacks it"
        );
        assert_found(name, &files, path, &message);
    }
}

fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}

// ---------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let mut files = using(RETURN);
    files.push(typed("go.mod", GO_MOD, ""));
    let message = "`I` gained method `Stop` in {grower}, but `C` from {author} is used as it \
                   (line 10) and lacks it";
    assert_found("bead", &files, "u.go", message);
}

#[test]
fn every_form_of_return_is_reported() {
    let on_pointer = TYPE.replace("(C)", "(c *C)");
    found(vec![
        ("no go.mod", using(RETURN), "u.go", 10),
        (
            "pointer to a literal",
            using("\nfunc G() I {\n\treturn &C{}\n}\n"),
            "u.go",
            10,
        ),
        (
            "nil pointer",
            using("\nfunc G() I {\n\treturn (*C)(nil)\n}\n"),
            "u.go",
            10,
        ),
        (
            "pointer receiver",
            with(&format!("{on_pointer}\nfunc G() I {{ return &C{{}} }}\n")),
            "u.go",
            9,
        ),
        (
            "returned by a method",
            using("\ntype S struct{}\n\nfunc (s *S) G() I { return C{} }\n"),
            "u.go",
            11,
        ),
        (
            "two returns",
            using("\nfunc G(ok bool) I {\n\tif ok {\n\t\treturn &C{}\n\t}\n\treturn C{}\n}\n"),
            "u.go",
            11,
        ),
        (
            "two functions",
            using(&format!("{RETURN}{}", RETURN.replace("G()", "H()"))),
            "u.go",
            10,
        ),
    ]);
}

#[test]
fn every_way_to_declare_the_interface_is_reported() {
    let everything = "package a

type I interface {
	Run()
}

func F() {
	println(1)
}
";
    let one_line = "package a\n\ntype I interface{ Run() }\n";
    let user = format!("{TYPE}{RETURN}");
    found(vec![
        (
            "one line",
            vec![
                edited("i.go", one_line, ("Run()", "Run(); Stop()"), ""),
                typed("u.go", USER, &user),
            ],
            "u.go",
            10,
        ),
        (
            "grouped",
            on("package a\n\ntype (\n\tN int\n\n\tI interface {\n\t\tRun()\n\t}\n)\n"),
            "u.go",
            10,
        ),
        (
            "everything in one file",
            vec![edited(
                "x.go",
                everything,
                ("\tRun()\n", "\tRun()\n\tStop()\n"),
                &user,
            )],
            "x.go",
            17,
        ),
        (
            "a file each, one of them new",
            {
                let mut files = split(["d/i.go", "d/c.go", "d/u.go"], [""; 3]);
                files[1].base.clear();
                files[1].grown.clear();
                files
            },
            "d/u.go",
            6,
        ),
        (
            "test files",
            split(["i.go", "c_test.go", "u_test.go"], [""; 3]),
            "u_test.go",
            6,
        ),
    ]);
}

#[test]
fn names_that_are_not_exported_are_reported() {
    let iface = "package a\n\ntype i interface {\n\trun()\n}\n";
    let user = "\ntype C struct{}\n\nfunc (C) run() {}\n\nfunc g() i { return C{} }\n";
    let files = [
        edited("i.go", iface, ("\trun()\n", "\trun()\n\tstop()\n"), ""),
        typed("u.go", USER, user),
    ];
    let message = "`i` gained method `stop` in {grower}, but `C` from {author} is used as it \
                   (line 9) and lacks it";
    assert_found("unexported", &files, "u.go", message);
}

#[test]
fn every_missing_method_is_named() {
    let mut files = using(RETURN);
    files[0] = edited(
        "i.go",
        IFACE,
        ("\tRun()\n", "\tRun()\n\tStop()\n\tPause()\n"),
        "",
    );
    let message = "`I` gained methods `Pause`, `Stop` in {grower}, but `C` from {author} is used \
                   as it (line 10) and lacks them";
    assert_found("two", &files, "u.go", message);
}

#[test]
fn a_type_that_is_asserted_too_gives_only_that_finding() {
    let files = using(&format!("\nvar _ I = C{{}}\n{RETURN}"));
    let message = "`I` gained method `Stop` in {grower}, but `C` from {author} is asserted to \
                   implement it and lacks it";
    assert_found("asserted", &files, "u.go", message);
}

// ------------------------------------------------------------ Not reported

#[test]
fn a_type_in_base_is_not_reported() {
    let base = format!("{USER}{TYPE}");
    not_found(vec![
        (
            "same file",
            vec![grows("i.go", IFACE), typed("u.go", &base, RETURN)],
        ),
        (
            "another file",
            vec![
                grows("i.go", IFACE),
                typed(
                    "c.go",
                    &format!("package a\n{TYPE}"),
                    "\ntype D struct{}\n",
                ),
                typed("u.go", USER, RETURN),
            ],
        ),
    ]);
}

#[test]
fn a_type_that_may_have_the_method_is_not_reported() {
    let embeds = TYPE.replace("struct{}", "struct {\n\tE\n}");
    let elsewhere = |method: &str| {
        let mut files = using(RETURN);
        files.push(typed("m.go", "package a\n", method));
        files
    };
    not_found(vec![
        (
            "embedded struct",
            with(&format!(
                "{embeds}\ntype E struct{{}}\n\nfunc (E) Stop() {{}}\n{RETURN}"
            )),
        ),
        (
            "embedded interface",
            with(&format!("{}{RETURN}", embeds.replace("\tE\n", "\tI\n"))),
        ),
        (
            "method in another merged file",
            elsewhere("\nfunc (C) Stop() {}\n"),
        ),
        (
            "pointer method in another merged file",
            elsewhere("\nfunc (c *C) Stop() {}\n"),
        ),
        (
            "method through an alias",
            using(&format!("{RETURN}\ntype D = C\n\nfunc (D) Stop() {{}}\n")),
        ),
        (
            "the type is an alias",
            with(&format!(
                "\ntype D struct{{}}\n\nfunc (D) Run() {{}}\n\ntype C = D\n{RETURN}"
            )),
        ),
    ]);
}

#[test]
fn an_interface_not_shown_in_full_is_not_reported() {
    let embeds = IFACE.replace("\tRun()\n", "\tE\n\tRun()\n");
    let alias = IFACE.replace("type I interface", "type I = interface");
    let embeds = format!("{embeds}\ntype E interface {{\n\tRun()\n}}\n");
    not_found(vec![
        ("embeds an interface", on(&embeds)),
        ("alias", on(&alias)),
    ]);
}

#[test]
fn type_parameters_are_not_reported() {
    let iface = IFACE.replace("type I interface", "type I[P any] interface");
    let returns = |head: &str, value: &str| format!("\n{head} {{\n\treturn {value}\n}}\n");
    let mut generic = with(&format!(
        "{TYPE}{}",
        returns("func G() I[int]", "C{}")
    ));
    generic[0] = grows("i.go", &iface);
    not_found(vec![
        ("generic interface", generic),
        (
            "generic type",
            with(&format!(
                "\ntype C[P any] struct{{}}\n\nfunc (C[P]) Run() {{}}\n{}",
                returns("func G() I", "C[int]{}")
            )),
        ),
        (
            "generic function",
            using(&returns("func G[P any]() I", "C{}")),
        ),
        (
            "type parameter with the type's name",
            using(&returns("func G[C I]() I", "(*C)(nil)")),
        ),
        (
            "method of a generic type",
            using(&format!(
                "\ntype S[P any] struct{{}}\n{}",
                returns("func (S[C]) G() I", "C{}")
            )),
        ),
    ]);
}

#[test]
fn build_constraints_are_not_reported() {
    let plain = ["i.go", "c.go", "u.go"];
    let on_linux = ["i_linux.go", "c_linux.go", "u_linux.go"];
    found(vec![("no constraint", split(plain, [""; 3]), "u.go", 6)]);
    for i in 0..3 {
        for line in ["//go:build linux\n\n", "// +build linux\n\n"] {
            let mut heads = [""; 3];
            heads[i] = line;
            not_found(vec![(plain[i], split(plain, heads))]);
        }
        let mut paths = plain;
        paths[i] = on_linux[i];
        not_found(vec![(on_linux[i], split(paths, [""; 3]))]);

        let mut files = split(plain, [""; 3]);
        let f = &mut files[i];
        for text in [&mut f.base, &mut f.grown, &mut f.typed] {
            *text = text.replacen("package a\n", "package a\n\nimport \"C\"\n", 1);
        }
        not_found(vec![("cgo", files)]);
    }
}

#[test]
fn generated_and_ignored_code_is_not_reported() {
    let mut generated = using(RETURN);
    generated.push(grown("g.go", "package a\n", "\n//go:generate mockgen\n"));
    let mut cases = vec![("go:generate", generated)];
    for paths in [
        ["testdata/i.go", "testdata/c.go", "testdata/u.go"],
        ["vendor/x/i.go", "vendor/x/c.go", "vendor/x/u.go"],
        ["_x/i.go", "_x/c.go", "_x/u.go"],
    ] {
        cases.push((paths[0], split(paths, [""; 3])));
    }
    not_found(cases);
}

#[test]
fn a_return_that_may_be_of_something_else_is_not_reported() {
    not_found(vec![
        (
            "a closure's return",
            using("\nfunc G() I {\n\t_ = func() any { return C{} }\n\treturn nil\n}\n"),
        ),
        (
            "a closure that returns the interface",
            using("\nfunc G() I {\n\treturn func() I { return C{} }()\n}\n"),
        ),
        (
            "a local type",
            using("\nfunc G() I {\n\ttype C struct{ I }\n\treturn C{}\n}\n"),
        ),
        (
            "a parameter",
            using("\nfunc G(C *func(any) I) I { return (*C)(nil) }\n"),
        ),
        (
            "two results",
            using("\nfunc G() (I, error) { return C{}, nil }\n"),
        ),
        ("a result in parentheses", using("\nfunc G() (I) { return C{} }\n")),
        ("a result with a name", using("\nfunc G() (i I) { return C{} }\n")),
        ("a variable", using("\nfunc G(c C) I { return c }\n")),
        ("another result", using("\nfunc G() any { return C{} }\n")),
        ("no use", using("\nfunc G() int { return 1 }\n")),
    ]);
}

#[test]
fn another_package_is_not_mixed_in() {
    let external = USER.replace("package a", "package a_test");
    let own = "\ntype I interface{ Run() }\n";
    let user = format!("{own}{TYPE}{RETURN}");
    not_found(vec![
        (
            "another directory",
            vec![grows("d/i.go", IFACE), typed("e/u.go", USER, &user)],
        ),
        (
            "the external test package",
            vec![
                grows("i.go", IFACE),
                typed("u.go", USER, "\ntype D struct{}\n"),
                typed("u_test.go", &external, &user),
            ],
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let grown_iface = IFACE.replace("\tRun()\n", "\tRun()\n\tStop()\n");
    let user = format!("{TYPE}{RETURN}");
    let pad = "\nfunc H() int { return 1 }\n\ntype D struct{}\n";
    let lacks_run = TYPE.replace("\nfunc (C) Run() {}\n", "");
    let on_pointer = TYPE.replace("(C)", "(c *C)");
    not_found(vec![
        (
            "both changes on one side",
            vec![
                grows("i.go", IFACE),
                grown("u.go", USER, &user),
                typed("o.go", "package a\n", pad),
            ],
        ),
        (
            "`Run` is missing on the type's side",
            with(&format!("{lacks_run}{RETURN}")),
        ),
        (
            "`Run` is on the pointer",
            with(&format!("{on_pointer}{RETURN}")),
        ),
        (
            "`Stop` is in base",
            vec![
                grown("i.go", &grown_iface, "\ntype N int\n"),
                typed("u.go", USER, &user),
            ],
        ),
        (
            "all in base, and the interface grows again",
            vec![
                edited("i.go", &grown_iface, ("\tStop()\n", "\tStop()\n\tX()\n"), ""),
                typed("u.go", &format!("{USER}{user}"), pad),
            ],
        ),
        (
            "used by a file that can't see the type",
            split(["i.go", "c_test.go", "u.go"], [""; 3]),
        ),
    ]);
}
