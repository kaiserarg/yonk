//! A Go type one side turns into an interface, and a method the other side
//! adds to the type as it was (bead yonk-1lp83.26).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the type
/// an interface and on the side that adds the method.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    converted: String,
    added: String,
}

/// The smallest form of grafana's `Store` (961211b21 and 40a9f7162).
const BASE: &str = "package p

type Store struct{ db int }

func (s *Store) Get() int { return s.db }

func pad() {
	one()
	two()
}
";
const CONVERTED: &str = "package p

type Store interface {
	Get() int
}

type StoreImpl struct{ db int }

func (s *StoreImpl) Get() int { return s.db }

func pad() {
	one()
	two()
}
";
const METHOD: &str = "
func (s *Store) GetFolders() int { return 0 }
";
/// Another file of the package.
const OTHER: &str = "package p

func pad2() {
	one()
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

/// `x.go` where one side converts `Store` and the other appends `tail`.
fn store(tail: &str) -> File {
    file("x.go", BASE, CONVERTED, &format!("{BASE}{tail}"))
}

/// A file to which only the method's side appends `tail`.
fn adds(path: &'static str, base: &str, tail: &str) -> File {
    file(path, base, base, &format!("{base}{tail}"))
}

/// A file to which only the converting side appends `tail`.
fn converts(path: &'static str, base: &str, tail: &str) -> File {
    file(path, base, &format!("{base}{tail}"), base)
}

fn at(path: &'static str, f: File) -> File {
    File { path, ..f }
}

/// The file with `old` replaced by `new` in every version that has it.
fn replaced(f: File, old: &str, new: &str) -> File {
    assert!(f.base.contains(old), "{old:?} is not in\n{}", f.base);
    File {
        path: f.path,
        base: f.base.replace(old, new),
        converted: f.converted.replace(old, new),
        added: f.added.replace(old, new),
    }
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.converted, &f.added);
    assert_eq!(text, merge(&f.added, &f.converted), "{name}");
    text
}

/// Git's merged texts, after checking that every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.converted, &f.added, m] {
            let lang = Language::from_path(Path::new(f.path)).unwrap();
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.converted, &f.added),
        MergeSide::Theirs => (&f.added, &f.converted),
    }
}

/// Every finding, of any kind, when `side` makes the type an interface.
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

/// The finding on `Store.<method>`, shown as `shown`.
fn finding(path: &str, method: &str, shown: &str, side: MergeSide) -> Finding {
    let (converter, adder) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: format!("Store.{method}"),
        side: Some(side),
        message: format!(
            "{converter} made `Store` an interface, but {adder} added the method `{shown}`; \
             Go allows no methods on an interface type"
        ),
    }
}

/// Exactly these findings, `(method, shown)`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, methods: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want: Vec<Finding> = methods
            .iter()
            .map(|(method, shown)| finding(path, method, shown, side))
            .collect();
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

fn found(cases: Vec<(&str, Vec<File>, &str)>) {
    for (name, files, path) in cases {
        let method = ("GetFolders", "(*Store).GetFolders");
        assert_found(name, &files, path, &[method]);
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
fn grafanas_store_is_reported_once() {
    let files = [store(METHOD)];
    assert_eq!(
        merged("grafana", &files[0]),
        format!("{CONVERTED}{METHOD}")
    );
    let merged = merged_all("grafana", &files);
    let [found] = &findings(&files, &merged, MergeSide::Ours)[..] else {
        panic!("not one finding");
    };
    assert_eq!(
        found.message,
        "ours made `Store` an interface, but theirs added the method `(*Store).GetFolders`; \
         Go allows no methods on an interface type"
    );
    assert_found(
        "grafana",
        &files,
        "x.go",
        &[("GetFolders", "(*Store).GetFolders")],
    );
}

#[test]
fn a_package_of_several_files_is_read_as_one() {
    let moved = CONVERTED.replace("type Store interface {\n\tGet() int\n}\n\n", "");
    found(vec![
        (
            "method in another file",
            vec![at("d/x.go", store("")), adds("d/y.go", OTHER, METHOD)],
            "d/y.go",
        ),
        (
            "method in a new file",
            vec![
                at("d/x.go", store("")),
                adds("d/y.go", "", &format!("package p\n{METHOD}")),
            ],
            "d/y.go",
        ),
        (
            "interface in a new file",
            vec![
                file("x.go", BASE, &moved, &format!("{BASE}{METHOD}")),
                converts(
                    "i.go",
                    "",
                    "package p\n\ntype Store interface {\n\tGet() int\n}\n",
                ),
            ],
            "x.go",
        ),
    ]);
}

#[test]
fn every_readable_form_is_reported() {
    let embeds = CONVERTED.replace("\tGet() int\n", "\tio.Closer\n\tGet() int\n");
    let concrete = |ty: &str| {
        let base = BASE
            .replace("struct{ db int }", ty)
            .replace("return s.db", "return 0");
        let converted = CONVERTED.replace("return s.db", "return 0");
        vec![file("x.go", &base, &converted, &format!("{base}{METHOD}"))]
    };
    let grouped = |ty: &str| format!("type (\n\tN int\n\n\tStore {ty}\n)");
    let base = BASE.replace("type Store struct{ db int }", &grouped("struct{ db int }"));
    let converted = CONVERTED.replace(
        "type Store interface {\n\tGet() int\n}",
        &grouped("interface{ Get() int }"),
    );
    found(vec![
        (
            "embedded interface",
            vec![file("x.go", BASE, &embeds, &format!("{BASE}{METHOD}"))],
            "x.go",
        ),
        (
            "grouped",
            vec![file("x.go", &base, &converted, &format!("{base}{METHOD}"))],
            "x.go",
        ),
        (
            "parenthesized receiver",
            vec![store(&METHOD.replace("*Store", "*(Store)"))],
            "x.go",
        ),
        (
            "receiver without a name",
            vec![store(&METHOD.replace("s *Store", "*Store"))],
            "x.go",
        ),
        ("map", concrete("map[string]int"), "x.go"),
        ("slice", concrete("[]int"), "x.go"),
        ("array", concrete("[2]int"), "x.go"),
        ("function", concrete("func() int"), "x.go"),
        ("channel", concrete("chan int"), "x.go"),
    ]);
    assert_found(
        "value receiver",
        &[store(&METHOD.replace("*Store", "Store"))],
        "x.go",
        &[("GetFolders", "Store.GetFolders")],
    );
}

#[test]
fn every_added_method_is_reported() {
    let two = format!("{METHOD}\nfunc (s *Store) Count() int {{ return 0 }}\n");
    assert_found(
        "two",
        &[store(&two)],
        "x.go",
        &[
            ("Count", "(*Store).Count"),
            ("GetFolders", "(*Store).GetFolders"),
        ],
    );
}

#[test]
fn a_type_of_another_package_is_not_reported() {
    let own = "\ntype Store struct{}\n";
    let external = OTHER.replace("package p", "package p_test");
    not_found(vec![
        (
            "another directory",
            vec![
                at("d/x.go", store("")),
                adds("e/x.go", &format!("{OTHER}{own}"), METHOD),
            ],
        ),
        (
            "another directory, type not in the merge",
            vec![at("d/x.go", store("")), adds("e/x.go", OTHER, METHOD)],
        ),
        (
            "the external test package, type not in the merge",
            vec![store(""), adds("x_test.go", &external, METHOD)],
        ),
        (
            "the external test package",
            vec![
                store(""),
                adds("x_test.go", &format!("{external}{own}"), METHOD),
            ],
        ),
    ]);
}

#[test]
fn a_type_behind_a_build_tag_is_not_reported() {
    let head = |line: &str, f: File| replaced(f, "package p\n", &format!("{line}\n\npackage p\n"));
    let own = format!("{OTHER}\ntype Store struct{{}}\n");
    not_found(vec![
        (
            "one declaration for each build",
            vec![
                head("//go:build linux", store("")),
                head("//go:build !linux", adds("y.go", &own, METHOD)),
            ],
        ),
        ("go:build", vec![head("//go:build linux", store(METHOD))]),
        ("+build", vec![head("// +build linux", store(METHOD))]),
        ("GOOS", vec![at("store_linux.go", store(METHOD))]),
        ("GOARCH test", vec![at("store_amd64_test.go", store(METHOD))]),
        ("ignored", vec![at("_store.go", store(METHOD))]),
        (
            "only the method's file",
            vec![
                store(""),
                head("//go:build linux", adds("y.go", OTHER, METHOD)),
            ],
        ),
        (
            "only the method's file, by its name",
            vec![store(""), adds("y_windows.go", OTHER, METHOD)],
        ),
    ]);
    found(vec![(
        "a name that only looks like a constraint",
        vec![at("linux.go", store(METHOD))],
        "linux.go",
    )]);
}

#[test]
fn a_method_on_the_new_struct_is_not_reported() {
    let on_impl = METHOD.replace("*Store", "*StoreImpl");
    let imp = "\ntype StoreImpl struct{ db int }\n";
    let base = format!("{BASE}{imp}");
    let converted = CONVERTED.replace("type StoreImpl struct{ db int }\n\n", "");
    not_found(vec![
        (
            "by the converting side",
            vec![file("x.go", BASE, &format!("{CONVERTED}{on_impl}"), BASE)],
        ),
        (
            "by the other side",
            vec![file(
                "x.go",
                &base,
                &format!("{converted}{imp}"),
                &format!("{base}{on_impl}"),
            )],
        ),
    ]);
}

#[test]
fn a_type_that_is_not_certain_is_not_reported() {
    let decl = "type Store struct{ db int }";
    let other = "type Other struct{ db int }\n\n";
    let generic = |text: &str| {
        text.replace("type Store ", "type Store[T any] ")
            .replace("*Store)", "*Store[T])")
    };
    not_found(vec![
        (
            "alias",
            vec![replaced(
                store(METHOD),
                decl,
                &format!("{other}type Store = Other"),
            )],
        ),
        (
            "alias of an interface",
            vec![File {
                converted: CONVERTED.replace("Store interface", "Store = interface"),
                ..store(METHOD)
            }],
        ),
        (
            "another named type",
            vec![replaced(
                store(METHOD),
                decl,
                &format!("{other}type Store Other"),
            )],
        ),
        (
            "generic",
            vec![file(
                "x.go",
                &generic(BASE),
                &generic(CONVERTED),
                &generic(&format!("{BASE}{METHOD}")),
            )],
        ),
        (
            "local type",
            vec![adds(
                "x.go",
                BASE,
                "\nfunc f() {\n\ttype Store interface{ Get() int }\n}\n",
            )],
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let both = format!("{CONVERTED}{METHOD}");
    let base = format!("{BASE}{METHOD}");
    let kept = CONVERTED.replace(
        "func pad()",
        "func (s *Store) Old() int { return 0 }\n\nfunc pad()",
    );
    not_found(vec![
        (
            "an interface in base",
            vec![file(
                "x.go",
                CONVERTED,
                &CONVERTED.replace("one()", "three()"),
                &both,
            )],
        ),
        (
            "both sides convert it",
            vec![file("x.go", BASE, CONVERTED, &both)],
        ),
        (
            "the method is in base",
            vec![file(
                "x.go",
                &base,
                &both,
                &base.replace("one()", "three()"),
            )],
        ),
        (
            "the method is in base, and only moves",
            vec![
                file("x.go", &base, CONVERTED, BASE),
                adds("y.go", OTHER, METHOD),
            ],
        ),
        (
            "the converting side has a method on it",
            vec![file("x.go", BASE, &kept, &format!("{BASE}{METHOD}"))],
        ),
    ]);
}

#[test]
fn a_merge_without_the_method_is_not_reported() {
    let files = [store(METHOD)];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, &[CONVERTED.to_string()], side);
        let ours = |f: &&Finding| f.message.contains("an interface type");
        assert_eq!(found.iter().find(ours), None, "{side:?}");
    }
}

#[test]
fn a_file_without_a_path_is_not_reported() {
    let f = store(METHOD);
    let merged = merged("no path", &f);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs) = sides(&f, side);
        let found = check(Language::Go, &f.base, ours, theirs, &merged);
        assert_eq!(found, [], "{side:?}");
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let files = [store(METHOD), adds("y.go", OTHER, "\nfunc g() {}\n")];
    for broken in [0, 1] {
        let mut merged = merged_all("broken", &files);
        merged[broken].push_str("\nfunc (((\n");
        assert!(parse_entities(Language::Go, &merged[broken]).is_err());
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "file {broken}");
        }
    }
}

#[test]
fn an_unreadable_file_of_the_package_is_not_reported() {
    for (text, count) in [("package p\n", 0), ("package other\n", 1)] {
        let files = [store(METHOD), file("t.go.tmpl", "", "", text)];
        let merged: Vec<String> = files.iter().map(|f| merged(text, f)).collect();
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side).len(), count, "{text}");
        }
    }
}
