//! The same Go test function added by both sides in two `_test.go` files of
//! one package (bead yonk-ybum4).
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

/// A test file of `package` that declares `func <decl> { t.Log(<n>) }`.
fn go(package: &str, decl: &str, n: u8) -> String {
    format!("package {package}\n\nimport \"testing\"\n\nfunc {decl} {{ t.Log({n}) }}\n")
}

/// `TestLoad` in `package a`.
fn load(n: u8) -> String {
    go("a", "TestLoad(t *testing.T)", n)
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
/// `package`, in `a/x_test.go` and `a/y_test.go`.
fn found(name: &str, files: &[File], symbol: &str, package: &str) {
    parses(name, files);
    let want = vec![Finding {
        path: Some("a/y_test.go".to_string()),
        kind: FindingKind::DuplicateDefinition,
        symbol: symbol.to_string(),
        side: None,
        message: format!(
            "both sides added `{symbol}` to package `{package}`, in `x_test.go` and `y_test.go`"
        ),
    }];
    assert_eq!(findings(files), [want.clone(), want], "{name}");
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    assert_eq!(findings(files), [vec![], vec![]], "{name}");
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [
        same("a/a.go", "package a\n\nfunc A() {}\n"),
        one("a/x_test.go", &load(1)),
        other("a/y_test.go", &load(2)),
    ];
    found("bead", &files, "TestLoad", "a");
    // `yonk check` exits 2 for every kind but `BothEdited`.
    let [all, _] = findings(&files);
    assert_eq!(
        all[0].message,
        "both sides added `TestLoad` to package `a`, in `x_test.go` and `y_test.go`"
    );
}

#[test]
fn every_way_to_add_the_function_is_reported() {
    let old = |name: &str| go("a", &format!("{name}(t *testing.T)"), 0);
    let add = |text: &str| format!("{text}\nfunc TestLoad(t *testing.T) {{ t.Log(1) }}\n");
    let (x, y) = (old("TestX"), old("TestY"));
    found(
        "appended to files of base",
        &[
            file("a/x_test.go", &x, &add(&x), &x),
            file("a/y_test.go", &y, &y, &add(&y)),
        ],
        "TestLoad",
        "a",
    );
    for (package, name, params) in [
        ("a_test", "TestLoad", "t *testing.T"),
        ("a", "BenchmarkLoad", "t *testing.B"),
        ("a", "FuzzLoad", "t *testing.F"),
        ("a", "ExampleLoad", ""),
    ] {
        let decl = format!("{name}({params})");
        let files = [
            one("a/x_test.go", &go(package, &decl, 1)),
            other("a/y_test.go", &go(package, &decl, 2)),
        ];
        found(name, &files, name, package);
    }
    let external = go("a_test", "TestLoad(t *testing.T)", 3);
    let files = [
        one("a/x_test.go", &load(1)),
        one("a/ext_test.go", &external),
        other("a/y_test.go", &load(2)),
    ];
    found("one side also in `a_test`", &files, "TestLoad", "a");
}

#[test]
fn the_same_text_on_both_sides_is_still_declared_twice() {
    let files = [one("a/x_test.go", &load(1)), other("a/y_test.go", &load(1))];
    found("same text", &files, "TestLoad", "a");
}

#[test]
fn files_that_may_not_build_together_are_quiet() {
    let with = |head: &str| format!("{head}{}", load(1));
    for (name, path, text) in [
        ("a_test", "a/x_test.go", go("a_test", "TestLoad(t *testing.T)", 1)),
        ("go:build", "a/x_test.go", with("//go:build linux\n\n")),
        ("+build", "a/x_test.go", with("// +build linux\n\n")),
        ("+build, no space", "a/x_test.go", with("//+build linux\n\n")),
        ("tag after a BOM", "a/x_test.go", with("\u{feff}//go:build linux\n\n")),
        ("GOOS", "a/x_linux_test.go", load(1)),
        ("GOOS and GOARCH", "a/x_windows_amd64_test.go", load(1)),
        ("GOOS before a dot", "a/x_linux.pb_test.go", load(1)),
        ("ignored file", "a/_x_test.go", load(1)),
        ("another directory", "b/x_test.go", load(1)),
    ] {
        quiet(name, &[one(path, &text), other("a/y_test.go", &load(2))]);
    }
    let files = [
        one("a/testdata/x_test.go", &load(1)),
        other("a/testdata/y_test.go", &load(2)),
    ];
    quiet("testdata", &files);
}

#[test]
fn a_platform_word_alone_does_not_constrain_a_file() {
    // Go only reads what follows an underscore.
    let files = [
        one("a/linux_test.go", &load(1)),
        other("a/y_test.go", &load(2)),
    ];
    for all in findings(&files) {
        assert_eq!(all.len(), 1, "{all:?}");
    }
}

#[test]
fn names_with_their_own_rules_are_quiet() {
    for decl in [
        "TestMain(t *testing.M)",
        "init()",
        "_()",
        "(s *TestSuite) TestLoad(t *testing.T)",
    ] {
        let files = [
            one("a/x_test.go", &go("a", decl, 1)),
            other("a/y_test.go", &go("a", decl, 2)),
        ];
        parses(decl, &files);
        quiet(decl, &files);
    }
}

#[test]
fn a_duplicate_the_merge_did_not_make_is_quiet() {
    let both = [one("a/x_test.go", &load(1)), one("a/y_test.go", &load(2))];
    quiet("one side added both", &both);
    let base = [same("a/x_test.go", &load(1)), same("a/y_test.go", &load(2))];
    quiet("in base", &base);
    let third = [
        one("a/x_test.go", &load(1)),
        one("a/z_test.go", &load(3)),
        other("a/y_test.go", &load(2)),
    ];
    quiet("one side already had it twice", &third);
    let plain = [
        one("a/x_test.go", &load(1)),
        one("a/z.go", "package a\n\nfunc TestLoad() {}\n"),
        other("a/y_test.go", &load(2)),
    ];
    quiet("one side already had it in a non-test file", &plain);
}

#[test]
fn a_copy_the_merged_text_lost_is_quiet() {
    for (name, merged) in [
        ("dropped", "package a\n".to_string()),
        ("renamed", go("a", "TestLoad2(t *testing.T)", 2)),
    ] {
        let mut y = other("a/y_test.go", &load(2));
        y.text[3] = merged;
        let all = findings(&[one("a/x_test.go", &load(1)), y]);
        let any = all.iter().flatten().any(|f| f.kind == FindingKind::DuplicateDefinition);
        assert!(!any, "{name}: {all:?}");
    }
}

#[test]
fn a_file_that_cannot_be_read_is_quiet() {
    let broken = format!("{}\nfunc (\n", load(2));
    assert!(parse_entities(Language::Go, &broken).is_err());
    let files = [one("a/x_test.go", &load(1)), other("a/y_test.go", &broken)];
    quiet("one of the two", &files);
    let files = [
        one("a/x_test.go", &load(1)),
        other("a/y_test.go", &load(2)),
        same("a/z_test.go", &broken),
    ];
    quiet("a third file with the name", &files);
}
