//! A Go interface one side gives a new method, and a type the other side adds
//! with an assertion that it implements the old one (bead yonk-pz83d), or a use as
//! an interface of another package (bead yonk-1lp83.88).
use std::path::Path;
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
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

/// The case of the bead.
const BASE: &str = "package p

type I interface {
	A()
}

func pad() {
	one()
	two()
}
";
const TYPE: &str = "
type T struct{}

func (T) A() {}
";
const ASSERT: &str = "
var _ I = T{}
";
const BEAD_MERGED: &str = "package p

type I interface {
	A()
	B()
}

func pad() {
	one()
	two()
}

type T struct{}

func (T) A() {}

var _ I = T{}
";
/// Another file of the package.
const OTHER: &str = "package p

func pad2() {
	one()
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

/// `x.go`: `base`, plus the method `B` in `I`, or plus `added` at the end.
fn file(base: &str, added: &str) -> File {
    edited("x.go", base, ("\tA()\n", "\tA()\n\tB()\n"), added)
}

/// A file only the type's side changes.
fn typed(path: &'static str, base: &str, added: &str) -> File {
    edited(path, base, ("", ""), added)
}

/// A file only the interface's side changes.
fn grown(path: &'static str, base: &str, added: &str) -> File {
    let f = typed(path, base, added);
    File {
        grown: f.typed,
        typed: f.grown,
        ..f
    }
}

fn at(path: &'static str, f: File) -> File {
    File { path, ..f }
}

/// The bead's case, with the type and assertion replaced.
fn bead(added: &str) -> Vec<File> {
    vec![file(BASE, added)]
}

fn full() -> String {
    format!("{TYPE}{ASSERT}")
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.grown, &f.typed);
    assert_eq!(text, merge(&f.typed, &f.grown), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.grown, &f.typed),
        MergeSide::Theirs => (&f.typed, &f.grown),
    }
}

/// Every finding, of any kind, when `side` adds the method.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, side);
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

/// Git's merged texts, after checking that every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.grown, &f.typed, m] {
            let lang = Language::from_path(Path::new(f.path)).unwrap();
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Exactly one finding in both side orders: on `T`, in `path`, that `I`
/// gained `methods`.
fn assert_found(name: &str, files: &[File], path: &str, methods: &str, lacks: &str) {
    let merged = merged_all(name, files);
    for (side, grower, author) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "T".to_string(),
            side: Some(side),
            message: format!(
                "`I` gained {methods} in {grower}, but `T` from {author} is asserted to \
                 implement it and lacks {lacks}"
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name}");
    }
}

fn found(cases: Vec<(&str, Vec<File>, &str)>) {
    for (name, files, path) in cases {
        assert_found(name, &files, path, "method `B`", "it");
    }
}

fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        let merged = merged_all(name, &files);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = bead(&full());
    assert_eq!(merged("bead", &files[0]), BEAD_MERGED);
    found(vec![("bead", files, "x.go")]);
}

#[test]
fn every_form_of_assertion_is_reported() {
    let with = |assert: &str| bead(&format!("{TYPE}\n{assert}\n"));
    found(vec![
        ("pointer to a literal", with("var _ I = &T{}"), "x.go"),
        ("nil pointer", with("var _ I = (*T)(nil)"), "x.go"),
        (
            "grouped",
            with("var (\n\tn = 1\n\t// T is an I.\n\t_ I = T{} // really\n)"),
            "x.go",
        ),
        (
            "two assertions of one pair",
            with("var _ I = T{}\nvar _ I = &T{}"),
            "x.go",
        ),
    ]);
}

#[test]
fn a_type_with_readable_methods_is_reported() {
    let with = |ty: &str| bead(&full().replace("type T struct{}", ty));
    found(vec![
        ("fields", with("type T struct {\n\tb, c int\n}"), "x.go"),
        ("grouped", with("type (\n\tN int\n\tT struct{}\n)"), "x.go"),
        ("slice", with("type T []int"), "x.go"),
        ("map", with("type T map[string]int"), "x.go"),
        (
            "another type has the method",
            with("type U struct{}\n\nfunc (U) B() {}\n\ntype T struct{}"),
            "x.go",
        ),
    ]);
}

#[test]
fn a_package_of_several_files_is_read_as_one() {
    let iface = || at("d/i.go", file(BASE, ""));
    found(vec![
        (
            "interface and type apart",
            vec![iface(), typed("d/t.go", OTHER, &full())],
            "d/t.go",
        ),
        (
            "a new file",
            vec![
                iface(),
                typed("d/t.go", "", &format!("package p\n{}", full())),
            ],
            "d/t.go",
        ),
        (
            "methods in a third file",
            vec![
                iface(),
                typed("d/m.go", OTHER, "\nfunc (t *T) A() {}\n"),
                typed("d/t.go", OTHER, "\ntype T struct{}\n\nvar _ I = &T{}\n"),
            ],
            "d/t.go",
        ),
    ]);
}

#[test]
fn every_missing_method_is_named() {
    let two = edited(
        "x.go",
        BASE,
        ("\tA()\n", "\tA()\n\tC()\n\tB() error\n"),
        &full(),
    );
    assert_found("two", &[two], "x.go", "methods `B`, `C`", "them");
    // T happens to have one of the two.
    let one = edited(
        "x.go",
        BASE,
        ("\tA()\n", "\tA()\n\tC()\n\tB()\n"),
        &format!("{}\nfunc (T) C() {{}}\n", full()),
    );
    assert_found("one of two", &[one], "x.go", "method `B`", "it");
}

#[test]
fn a_type_that_may_have_the_method_is_not_reported() {
    let with = |ty: &str| bead(&full().replace("type T struct{}", ty));
    not_found(vec![
        ("no assertion", bead(TYPE)),
        (
            "assertion of another form",
            bead(&format!("{TYPE}\nvar _ I = *new(T)\nvar v I = T{{}}\n")),
        ),
        (
            "promoted method",
            with("type E struct{}\n\nfunc (E) B() {}\n\ntype T struct {\n\tE\n}"),
        ),
        ("embedded type of a package", with("type T struct {\n\tpkg.X\n}")),
        ("another named type", with("type T U")),
        (
            "method in another merged file",
            vec![
                file(BASE, &full()),
                typed("y.go", OTHER, "\nfunc (T) B() {}\n"),
            ],
        ),
        (
            "pointer method in another merged file",
            vec![
                file(BASE, &full()),
                typed("y.go", OTHER, "\nfunc (t *T) B() {}\n"),
            ],
        ),
        (
            "method through an alias",
            bead(&format!("{}\ntype U = T\n\nfunc (U) B() {{}}\n", full())),
        ),
        (
            "generic type",
            bead("\ntype T[P any] struct{}\n\nfunc (T[P]) A() {}\n\nvar _ I = T[int]{}\n"),
        ),
        (
            "local type and interface",
            bead("\nfunc f() {\n\ttype I interface{ A() }\n\ttype T struct{ I }\n\tvar _ I = T{}\n}\n"),
        ),
    ]);
}

#[test]
fn an_interface_not_shown_in_full_is_not_reported() {
    let embeds = BASE.replace("\tA()\n", "\tio.Reader\n\tA()\n");
    let generic = BASE.replace("type I interface", "type I[P any] interface");
    not_found(vec![
        ("embeds an interface", vec![file(&embeds, &full())]),
        ("generic", vec![file(&generic, &full())]),
    ]);
}

#[test]
fn a_type_with_methods_outside_the_merge_is_not_reported() {
    // A file the merge did not change may define B on a type base has.
    let base = format!("{BASE}{TYPE}");
    let moved = File {
        path: "a.go",
        base: format!("{OTHER}{TYPE}"),
        grown: format!("{OTHER}{TYPE}"),
        typed: OTHER.to_string(),
    };
    not_found(vec![
        ("type in base", vec![file(&base, ASSERT)]),
        (
            "type in base, in another file",
            vec![
                file(BASE, ASSERT),
                typed("y.go", &format!("{OTHER}{TYPE}"), "\nfunc g() {}\n"),
            ],
        ),
        ("moved type", vec![moved, file(BASE, &full())]),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let grown = BASE.replace("\tA()\n", "\tA()\n\tB()\n");
    let broken = format!("{grown}{}", full());
    not_found(vec![
        (
            "in base",
            vec![edited(
                "x.go",
                &broken,
                ("\tone()\n", "\tthree()\n"),
                "\nfunc g() {}\n",
            )],
        ),
        (
            "in base, and the interface grows again",
            vec![edited(
                "x.go",
                &broken,
                ("\tB()\n", "\tB()\n\tC()\n"),
                "\nfunc g() {}\n",
            )],
        ),
        (
            "on the type's side",
            bead("\ntype T struct{}\n\nvar _ I = T{}\n"),
        ),
    ]);
}

#[test]
fn another_package_is_not_mixed_in() {
    let external = OTHER.replace("package p", "package p_test");
    not_found(vec![
        (
            "another directory",
            vec![
                at("d/x.go", file(BASE, "")),
                typed("e/x.go", OTHER, &full()),
            ],
        ),
        (
            "the external test package",
            vec![file(BASE, ""), typed("x_test.go", &external, &full())],
        ),
    ]);
}

#[test]
fn build_constraints_and_generators_are_not_reported() {
    let head = |line: &str| vec![file(&format!("{line}\n\n{BASE}"), &full())];
    not_found(vec![
        ("go:build", head("//go:build linux")),
        ("+build", head("// +build linux")),
        ("GOOS", vec![at("x_linux.go", file(BASE, &full()))]),
        (
            "GOARCH test",
            vec![at("x_amd64_test.go", file(BASE, &full()))],
        ),
        ("ignored", vec![at("_x.go", file(BASE, &full()))]),
        (
            "go:generate in another file",
            vec![
                file(BASE, &full()),
                grown("y.go", OTHER, "\n//go:generate stringer -type=T\n"),
            ],
        ),
    ]);
    found(vec![(
        "a name that only looks like a constraint",
        vec![at("linux.go", file(BASE, &full()))],
        "linux.go",
    )]);
}

#[test]
fn a_file_without_a_path_is_not_reported() {
    let f = file(BASE, &full());
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs) = sides(&f, side);
        let found = check(Language::Go, &f.base, ours, theirs, BEAD_MERGED);
        assert_eq!(found, [], "{side:?}");
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let break_it = |text: &mut String| {
        text.push_str("\nfunc (((\n");
        assert!(parse_entities(Language::Go, text).is_err());
    };
    let files = [file(BASE, &full()), typed("y.go", OTHER, "\nfunc g() {}\n")];
    for broken in [0, 1] {
        let mut merged = merged_all("broken", &files);
        break_it(&mut merged[broken]);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "file {broken}");
        }
    }
}

#[test]
fn an_unreadable_file_that_may_have_the_method_is_not_reported() {
    let template = |text: &str| File {
        path: "t.go.tmpl",
        base: String::new(),
        grown: String::new(),
        typed: text.to_string(),
    };
    for (text, count) in [
        ("func ({{.R}} T) B() {}\n", 0),
        ("package p\n", 0),
        ("package other\n", 1),
    ] {
        let files = [file(BASE, &full()), template(text)];
        let merged: Vec<String> = files.iter().map(|f| merged(text, f)).collect();
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side).len(), count, "{text}");
        }
    }
}

// ------------------------------------------ An interface of another package

const GO_MOD: &str = "module ex.com/m\n\ngo 1.22\n";
/// `a/a.go`, before it gains `B`.
const IFACE: &str = "package a

type I interface {
	A()
}
";
/// What `u/u.go` gains, up to the use.
const FOREIGN: &str = "
import \"ex.com/m/a\"

type C struct{}

func (C) A() {}
";
const VAR: &str = "\nvar _ a.I = C{}\n";
const RETURN: &str = "\nfunc F() a.I { return C{} }\n";

/// A file that no side changes.
fn unchanged(path: &'static str, text: &str) -> File {
    typed(path, text, "")
}

/// `iface`, which gains the method `B`.
fn grows(path: &'static str, iface: &str) -> File {
    edited(path, iface, ("\tA()\n", "\tA()\n\tB()\n"), "")
}

/// `u/u.go`, which gains `added`.
fn user(added: &str) -> File {
    typed("u/u.go", "package u\n", added)
}

/// The bead's files: `added` in `u/u.go` while `a.I` gains `B`.
fn foreign(added: &str) -> Vec<File> {
    vec![grows("a/a.go", IFACE), user(added)]
}

/// The bead's files with `FOREIGN` and `uses`.
fn using(uses: &str) -> Vec<File> {
    foreign(&format!("{FOREIGN}{uses}"))
}

fn is_go_mod(f: &File) -> bool {
    f.path.ends_with("go.mod")
}

/// Every finding with the `go.mod` files `mods` (path and text) in the merge.
fn foreign_findings(
    name: &str,
    files: &[File],
    mods: &[(&'static str, &str)],
    side: MergeSide,
) -> Vec<Finding> {
    assert!(!files.iter().any(is_go_mod), "{name}: pass it in `mods`");
    let mut merged = merged_all(name, files);
    let mut files = files.to_vec();
    for (path, text) in mods {
        files.push(unchanged(path, text));
        merged.push(text.to_string());
    }
    findings(&files, &merged, side)
}

/// The finding that `C`, used in `path` at `line`, lacks `B`.
fn lacks_b(path: &str, line: usize, side: MergeSide) -> Finding {
    let (grower, author) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: "C".to_string(),
        side: Some(side),
        message: format!(
            "`a.I` gained method `B` in {grower}, but `C` from {author} is used as it \
             (line {line}) and lacks it"
        ),
    }
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

fn foreign_found(cases: Vec<(&str, Vec<File>, &str, usize)>) {
    for (name, files, path, line) in cases {
        for side in SIDES {
            let got = foreign_findings(name, &files, &[("go.mod", GO_MOD)], side);
            assert_eq!(got, [lacks_b(path, line, side)], "{name}");
        }
    }
}

fn foreign_not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            let got = foreign_findings(name, &files, &[("go.mod", GO_MOD)], side);
            assert_eq!(got, [], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_foreign_interface_is_reported() {
    let grouped = FOREIGN.replace("\"ex.com/m/a\"", "(\n\t\"fmt\"\n\n\t\"ex.com/m/a\"\n)");
    foreign_found(vec![
        ("go-iface-var", using(VAR), "u/u.go", 9),
        ("go-iface-assert", using(RETURN), "u/u.go", 9),
        (
            "pointer to a literal",
            using("\nvar _ a.I = &C{}\n"),
            "u/u.go",
            9,
        ),
        (
            "nil pointer",
            using("\nvar _ a.I = (*C)(nil)\n"),
            "u/u.go",
            9,
        ),
        (
            "returned pointers",
            using("\nfunc F(ok bool) a.I {\n\tif ok {\n\t\treturn &C{}\n\t}\n\treturn (*C)(nil)\n}\n"),
            "u/u.go",
            11,
        ),
        (
            "pointer receiver",
            foreign(&format!(
                "{}\nvar _ a.I = &C{{}}\n",
                FOREIGN.replace("(C) A", "(c *C) A")
            )),
            "u/u.go",
            9,
        ),
        (
            "grouped import",
            foreign(&format!("{grouped}{VAR}")),
            "u/u.go",
            13,
        ),
        (
            "returned by a method",
            using("\ntype S struct{}\n\nfunc (s *S) F() a.I { return C{} }\n"),
            "u/u.go",
            11,
        ),
        (
            "a new package",
            vec![
                grows("a/a.go", IFACE),
                typed("u/u.go", "", &format!("package u\n{FOREIGN}{RETURN}")),
            ],
            "u/u.go",
            9,
        ),
        (
            "both forms",
            using(&format!("{RETURN}{VAR}")),
            "u/u.go",
            9,
        ),
        (
            "an external test package in the interface's directory",
            vec![
                grows("a/a.go", IFACE),
                typed("a/a_test.go", "package a_test\n", &format!("{FOREIGN}{VAR}")),
            ],
            "a/a_test.go",
            9,
        ),
    ]);
}

#[test]
fn every_missing_foreign_method_is_named() {
    let iface = edited("a/a.go", IFACE, ("\tA()\n", "\tA()\n\tD()\n\tB()\n"), "");
    let files = [iface, user(&format!("{FOREIGN}{VAR}"))];
    let got = foreign_findings("two", &files, &[("go.mod", GO_MOD)], MergeSide::Ours);
    let want = "`a.I` gained methods `B`, `D` in ours, but `C` from theirs is used as it \
                (line 9) and lacks them";
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].message, want);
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

#[test]
fn an_unchanged_go_mod_is_read_from_the_repository() {
    let root = ("go.mod", GO_MOD);
    let nested = ("a/go.mod", "module ex.com/m/a\n");
    for uses in [VAR, RETURN] {
        let files = using(uses);
        let merged = merged_all("repo", &files);
        for side in SIDES {
            let versions: Vec<FileVersions> = files
                .iter()
                .zip(&merged)
                .map(|(f, merged)| {
                    let (ours, theirs) = sides(f, side);
                    FileVersions {
                        path: f.path,
                        base: &f.base,
                        ours,
                        theirs,
                        merged,
                    }
                })
                .collect();
            let found = |repo: Repo| check_merge_in(&versions, &repo);
            assert_eq!(found(Repo(vec![root])), [lacks_b("u/u.go", 9, side)]);
            assert_eq!(found(Repo(vec![root, nested])), []);
            assert_eq!(found(Repo(vec![])), []);
        }
    }
}

#[test]
fn a_foreign_use_of_a_type_that_may_have_the_method_is_not_reported() {
    let ty = "\ntype C struct{}\n\nfunc (C) A() {}\n";
    let old = |uses: &str| {
        let base = format!("package u\n{ty}");
        File {
            path: "u/u.go",
            grown: base.clone(),
            typed: format!("package u\n\nimport \"ex.com/m/a\"\n{ty}{uses}"),
            base,
        }
    };
    let mut cases = Vec::new();
    for uses in [VAR, RETURN] {
        let embeds = FOREIGN.replace("C struct{}", "C struct {\n\tE\n}");
        let mut elsewhere = using(uses);
        elsewhere.push(typed("u/v.go", "package u\n", "\nfunc (c *C) B() {}\n"));
        cases.extend([
            ("embeds a type", foreign(&format!("{embeds}{uses}"))),
            ("in base", vec![grows("a/a.go", IFACE), old(uses)]),
            ("method in another merged file", elsewhere),
        ]);
    }
    foreign_not_found(cases);
}

#[test]
fn an_import_that_may_be_another_package_is_not_reported() {
    let import = |spec: &str, uses: &str| {
        let added = FOREIGN.replace("\"ex.com/m/a\"", spec);
        foreign(&format!("{added}{uses}"))
    };
    let mut cases = Vec::new();
    for uses in [VAR, RETURN] {
        let renamed = IFACE.replace("package a", "package b");
        let vendored = import("\"ex.com/m/vendor/a\"", uses);
        cases.extend([
            ("alias", import("a \"ex.com/m/a\"", uses)),
            (
                "alias of another package",
                import("(\n\ta \"ex.com/m/z\"\n\n\t_ \"ex.com/m/a\"\n)", uses),
            ),
            ("dot import", import(". \"ex.com/m/a\"", &uses.replace("a.I", "I"))),
            ("another module", import("\"other.com/x/a\"", uses)),
            (
                "package clause differs",
                vec![grows("a/a.go", &renamed), using(uses).remove(1)],
            ),
            (
                "package clauses disagree",
                [using(uses), vec![unchanged("a/z.go", "package z\n")]].concat(),
            ),
            (
                "vendor",
                vec![at("vendor/a/a.go", vendored[0].clone()), vendored[1].clone()],
            ),
            (
                "testdata",
                vec![
                    grows("testdata/a/a.go", IFACE),
                    import("\"ex.com/m/testdata/a\"", uses).remove(1),
                ],
            ),
        ]);
    }
    foreign_not_found(cases);
}

#[test]
fn an_unknown_or_nested_module_is_not_reported() {
    let root = ("go.mod", GO_MOD);
    for uses in [VAR, RETURN] {
        let files = using(uses);
        for (name, mods) in [
            ("no go.mod", vec![]),
            ("another module's go.mod", vec![("go.mod", "module o.com/m\n")]),
            (
                "the interface's own module",
                vec![root, ("a/go.mod", "module ex.com/m/a\n")],
            ),
            (
                "the type's own module",
                vec![root, ("u/go.mod", "module ex.com/m/u\n")],
            ),
        ] {
            for side in SIDES {
                let got = foreign_findings(name, &files, &mods, side);
                assert_eq!(got, [], "{name} ({side:?})");
            }
        }
    }
}

#[test]
fn a_module_that_one_side_renames_is_not_reported() {
    let mut files = using(VAR);
    let mut merged = merged_all("renamed", &files);
    let new = GO_MOD.replace("ex.com/m", "ex.com/n");
    files.push(File {
        path: "go.mod",
        base: new.clone(),
        grown: new,
        typed: GO_MOD.to_string(),
    });
    merged.push(GO_MOD.to_string());
    for side in SIDES {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}

#[test]
fn a_foreign_interface_not_shown_in_full_is_not_reported() {
    let with = |iface: String, uses: &str| {
        vec![
            grows("a/a.go", &iface),
            user(&format!("{FOREIGN}{uses}")),
        ]
    };
    let mut cases = Vec::new();
    for uses in [VAR, RETURN] {
        let generic = IFACE.replace("I interface", "I[P any] interface");
        let embeds = IFACE.replace("\tA()\n", "\tE\n\tA()\n");
        let private = IFACE.replace("\tA()\n", "\tA()\n\tx()\n");
        let with_x = format!("{FOREIGN}\nfunc (C) x() {{}}\n{uses}");
        cases.extend([
            ("type parameters", with(generic, uses)),
            ("embedded interface", with(embeds, uses)),
            (
                "unexported method",
                vec![grows("a/a.go", &private), user(&with_x)],
            ),
            (
                "declared in a test file",
                vec![
                    unchanged("a/a.go", "package a\n"),
                    grows("a/i_test.go", IFACE),
                    user(&format!("{FOREIGN}{uses}")),
                ],
            ),
        ]);
    }
    foreign_not_found(cases);
}

#[test]
fn a_return_that_may_be_of_something_else_is_not_reported() {
    foreign_not_found(vec![
        (
            "two results",
            using("\nfunc F() (a.I, error) { return C{}, nil }\n"),
        ),
        (
            "a closure's return",
            using("\nfunc F() a.I {\n\t_ = func() any { return C{} }\n\treturn nil\n}\n"),
        ),
        (
            "a local type",
            using("\nfunc F() a.I {\n\ttype C struct{ a.I }\n\treturn C{}\n}\n"),
        ),
        (
            "a parameter",
            using("\nfunc F(C *func(any) a.I) a.I { return (*C)(nil) }\n"),
        ),
        (
            "a local variable",
            using("\nfunc F() a.I {\n\tC := G()\n\treturn (*C)(nil)\n}\n"),
        ),
        (
            "a type parameter",
            using("\nfunc F[C any]() a.I { return C{} }\n"),
        ),
        (
            "a receiver's type parameter",
            using("\ntype S[P any] struct{}\n\nfunc (S[C]) F() a.I { return C{} }\n"),
        ),
        ("another value", using("\nfunc F(c C) a.I { return c }\n")),
    ]);
}

#[test]
fn a_foreign_use_that_was_already_broken_is_not_reported() {
    let mut cases = Vec::new();
    for uses in [VAR, RETURN] {
        let lacks_a = FOREIGN.replace("\nfunc (C) A() {}\n", "");
        let on_pointer = FOREIGN.replace("(C) A", "(c *C) A");
        let grown = IFACE.replace("\tA()\n", "\tA()\n\tB()\n");
        let broken = format!("package u\n{FOREIGN}{uses}");
        cases.extend([
            ("lacks A", foreign(&format!("{lacks_a}{uses}"))),
            ("A is on the pointer", foreign(&format!("{on_pointer}{uses}"))),
            (
                "B is in base",
                vec![
                    unchanged("a/a.go", &grown),
                    user(&format!("{FOREIGN}{uses}")),
                ],
            ),
            (
                "all in base",
                vec![
                    edited("a/a.go", &grown, ("\tB()\n", "\tB()\n\tD()\n"), ""),
                    typed("u/u.go", &broken, "\nfunc g() {}\n"),
                ],
            ),
        ]);
    }
    foreign_not_found(cases);
}

#[test]
fn constraints_and_generators_of_either_package_are_not_reported() {
    let tag = |text: &str| format!("//go:build linux\n\n{text}");
    let mut cases = Vec::new();
    for uses in [VAR, RETURN] {
        let split = |ty: &str, user: &str| {
            vec![
                grows("a/a.go", IFACE),
                typed(
                    "u/c.go",
                    &format!("{ty}package u\n"),
                    "\ntype C struct{}\n\nfunc (C) A() {}\n",
                ),
                typed(
                    "u/u.go",
                    &format!("{user}package u\n"),
                    &format!("\nimport \"ex.com/m/a\"\n{uses}"),
                ),
            ]
        };
        foreign_found(vec![("split", split("", ""), "u/u.go", 5)]);
        let line = "//go:build linux\n\n";
        let generate = "\n//go:generate mockgen\n";
        let cgo = FOREIGN.replace("import ", "import \"C\"\nimport ");
        cases.extend([
            (
                "the interface's file",
                vec![
                    grows("a/a.go", &tag(IFACE)),
                    user(&format!("{FOREIGN}{uses}")),
                ],
            ),
            ("the type's file", split(line, "")),
            ("the use's file", split("", line)),
            ("cgo", foreign(&format!("{cgo}{uses}"))),
            (
                "go:generate beside the interface",
                [using(uses), vec![grown("a/g.go", "package a\n", generate)]].concat(),
            ),
            (
                "go:generate beside the type",
                [using(uses), vec![grown("u/g.go", "package u\n", generate)]].concat(),
            ),
        ]);
    }
    foreign_not_found(cases);
}
