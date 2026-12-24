//! A Go interface one side gives a new method, and a type the other side adds
//! with an assertion that it implements the old one (bead yonk-pz83d).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
