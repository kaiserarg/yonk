//! The same Go helper function added by both sides in two `_test.go` files of
//! one package (bead yonk-1lp83.149). `check_dups_test_go.rs` has the cases
//! for test functions.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on one side, on the other side
/// and in the merge.
#[derive(Clone)]
struct File {
    path: &'static str,
    text: [String; 4],
}

/// A file with Git's merged text, the same in both side orders.
fn file(path: &'static str, base: &str, one: &str, other: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{path} conflicts\n{}", m.text);
        m.text
    };
    let merged = merge(one, other);
    assert_eq!(merged, merge(other, one), "{path}");
    File {
        path,
        text: [base, one, other, &merged].map(str::to_string),
    }
}

/// A new file of one side.
fn one(path: &'static str, text: &str) -> File {
    file(path, "", text, "")
}

/// A new file of the other side.
fn other(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

/// A file that neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `package a` that declares `decl`.
fn go(decl: &str) -> String {
    format!("package a\n\n{decl}\n")
}

/// `func setup` in `package a`.
fn setup(n: u8) -> String {
    go(&format!("func setup() int {{ return {n} }}"))
}

/// Every version of every file parses.
fn parses(name: &str, files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for src in &f.text {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Every finding, of any kind, in both side orders.
fn findings(files: &[File]) -> [Vec<Finding>; 2] {
    [(1, 2), (2, 1)].map(|(ours, theirs)| {
        let versions: Vec<FileVersions> = files
            .iter()
            .map(|f| FileVersions {
                path: f.path,
                base: &f.text[0],
                ours: &f.text[ours],
                theirs: &f.text[theirs],
                merged: &f.text[3],
            })
            .collect();
        check_merge(&versions)
    })
}

/// Exactly one finding, the same in both side orders: `symbol` is twice in
/// `package`, in `x_test.go` and `y_test.go` of the directory of `path`.
fn found(name: &str, files: &[File], path: &str, symbol: &str, package: &str) {
    parses(name, files);
    let want = vec![Finding {
        path: Some(path.to_string()),
        // `yonk check` exits 2 for every kind but `BothEdited`.
        kind: FindingKind::DuplicateDefinition,
        symbol: symbol.to_string(),
        side: None,
        message: format!(
            "both sides added `{symbol}` to package `{package}`, in `x_test.go` and `y_test.go`"
        ),
    }];
    assert_eq!(findings(files), [want.clone(), want], "{name}");
}

/// `setup` is reported in `a/x_test.go` and `a/y_test.go`.
fn found_setup(name: &str, files: &[File]) {
    found(name, files, "a/y_test.go", "setup", "a");
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    assert_eq!(findings(files), [vec![], vec![]], "{name}");
}

/// Each side adds `setup`, in `a/x_test.go` and in `a/y_test.go`.
fn pair() -> [File; 2] {
    [
        one("a/x_test.go", &setup(1)),
        other("a/y_test.go", &setup(2)),
    ]
}

/// `pair` and a third file.
fn with(third: File) -> Vec<File> {
    let mut files = pair().to_vec();
    files.push(third);
    files
}

#[test]
fn the_beads_case_is_reported_once() {
    let x = "package a\n\nimport \"testing\"\n\nfunc TestX(t *testing.T) {}\n";
    let y = "package a\n\nimport \"testing\"\n\nfunc TestY(t *testing.T) {}\n";
    let add = |text: &str| format!("{text}\nfunc setup() int {{ return 1 }}\n");
    // `go.mod` is no language of the check: `yonk check` leaves it out.
    let files = [
        same("a.go", "package a\n"),
        file("x_test.go", x, &add(x), x),
        file("y_test.go", y, y, &add(y)),
    ];
    found("bead", &files, "y_test.go", "setup", "a");
}

#[test]
fn every_way_to_add_the_helper_is_reported() {
    found_setup("new files", &pair());
    for (name, symbol, x, y) in [
        ("same text", "setup", "func setup() {}", "func setup() {}"),
        (
            "signatures",
            "setup",
            "func setup(n int) {}",
            "func setup() string { return \"\" }",
        ),
        (
            "generic",
            "must",
            "func must[T any](v T) T { return v }",
            "func must[T any](v T, _ error) T { return v }",
        ),
        (
            "exported",
            "Setup",
            "func Setup() {}",
            "func Setup() { println() }",
        ),
    ] {
        let files = [one("a/x_test.go", &go(x)), other("a/y_test.go", &go(y))];
        found(name, &files, "a/y_test.go", symbol, "a");
    }
    let external = |n| setup(n).replace("package a", "package a_test");
    let files = [
        one("a/x_test.go", &external(1)),
        other("a/y_test.go", &external(2)),
    ];
    found("a_test", &files, "a/y_test.go", "setup", "a_test");
}

#[test]
fn a_third_file_that_only_uses_the_name_hides_nothing() {
    for (name, decl) in [
        ("call", "func run() { setup() }"),
        ("local", "func run() int { setup := 1; return setup }"),
        (
            "local var",
            "func run() int { var setup int; return setup }",
        ),
        ("method", "type s struct{}\n\nfunc (s) setup() {}"),
        ("value", "var run = setup"),
        ("field", "type s struct{ setup int }"),
    ] {
        found_setup(name, &with(one("a/z_test.go", &go(decl))));
    }
}

#[test]
fn names_with_their_own_rules_are_quiet() {
    for decl in [
        "type s struct{}\n\nfunc (s *s) setup() {}",
        "func init() {}",
        "func _() {}",
        "func TestMain(m *testing.M) {}",
    ] {
        // Only the function is on both sides, not the type.
        let y = decl.replace("type s", "type t").replace("(s *s)", "(t *t)");
        let files = [one("a/x_test.go", &go(decl)), other("a/y_test.go", &go(&y))];
        parses(decl, &files);
        quiet(decl, &files);
    }
}

#[test]
fn files_that_may_not_build_together_are_quiet() {
    let head = |head: &str| format!("{head}{}", setup(1));
    for (name, path, text) in [
        (
            "a_test",
            "a/x_test.go",
            setup(1).replace("package a", "package a_test"),
        ),
        ("another directory", "b/x_test.go", setup(1)),
        ("go:build", "a/x_test.go", head("//go:build linux\n\n")),
        ("+build", "a/x_test.go", head("// +build linux\n\n")),
        ("GOOS", "a/x_linux_test.go", setup(1)),
        ("ignored file", "a/_x_test.go", setup(1)),
    ] {
        quiet(name, &[one(path, &text), other("a/y_test.go", &setup(2))]);
    }
    let files = [
        one("a/testdata/x_test.go", &setup(1)),
        other("a/testdata/y_test.go", &setup(2)),
    ];
    quiet("testdata", &files);
}

#[test]
fn one_sides_helper_is_quiet() {
    let x = one("a/x_test.go", &setup(1));
    let y = |decl: &str| other("a/y_test.go", &go(decl));
    for (name, files) in [
        ("one side only", vec![x.clone()]),
        ("another helper", vec![x.clone(), y("func teardown() {}")]),
        (
            "a method",
            vec![x.clone(), y("type t struct{}\n\nfunc (t) setup() {}")],
        ),
    ] {
        parses(name, &files);
        quiet(name, &files);
    }
}

#[test]
fn a_duplicate_the_merge_did_not_make_is_quiet() {
    let both = [one("a/x_test.go", &setup(1)), one("a/y_test.go", &setup(2))];
    quiet("one side added both", &both);
    let base = [
        same("a/x_test.go", &setup(1)),
        same("a/y_test.go", &setup(2)),
    ];
    quiet("in base", &base);
    // Each side edits one of the two copies.
    let edited = [
        file("a/x_test.go", &setup(0), &setup(1), &setup(0)),
        file("a/y_test.go", &setup(0), &setup(0), &setup(2)),
    ];
    quiet("in base, edited", &edited);
    quiet("base has a third", &with(same("a/z_test.go", &setup(3))));
    quiet("base has a non-test one", &with(same("a/z.go", &setup(3))));
    quiet("a third file", &with(one("a/z_test.go", &setup(3))));
    quiet("a non-test file", &with(one("a/z.go", &setup(3))));
    for decl in [
        "var a, setup int",
        "var (\n\ta int\n\tb, setup int\n)",
        "const (\n\ta = iota\n\tsetup\n)",
        "type (\n\ta int\n\tsetup int\n)",
        "type setup = int",
    ] {
        let third = with(one("a/z_test.go", &go(decl)));
        parses(decl, &third);
        quiet(decl, &third);
        let own = [
            one("a/x_test.go", &format!("{}\n{decl}\n", setup(1))),
            other("a/y_test.go", &setup(2)),
        ];
        parses(decl, &own);
        let all = findings(&own);
        let any = all
            .iter()
            .flatten()
            .any(|f| f.message.contains("to package"));
        assert!(!any, "own file: {decl}: {all:?}");
    }
}

#[test]
fn a_copy_the_merged_text_lost_is_quiet() {
    for (name, merged) in [
        ("dropped", "package a\n".to_string()),
        ("renamed", setup(2).replace("setup", "setup2")),
    ] {
        let [x, mut y] = pair();
        y.text[3] = merged;
        let all = findings(&[x, y]);
        let any = all
            .iter()
            .flatten()
            .any(|f| f.kind == FindingKind::DuplicateDefinition);
        assert!(!any, "{name}: {all:?}");
    }
}

#[test]
fn a_file_that_cannot_be_read_is_quiet() {
    let broken = format!("{}\nfunc (\n", setup(3));
    assert!(parse_entities(Language::Go, &broken).is_err());
    quiet("a third file", &with(same("a/z_test.go", &broken)));
}

#[test]
fn a_helper_that_both_sides_moved_is_reported() {
    let empty = "package a\n";
    let moved = |one: &str, other: &str| File {
        path: "a/z_test.go",
        text: [&setup(0), one, other, empty].map(str::to_string),
    };
    found_setup("each to its own file", &with(moved(empty, empty)));
    let files = [one("a/x_test.go", &setup(0)), moved(empty, &setup(0))];
    parses("one side", &files);
    quiet("one side", &files);
}
