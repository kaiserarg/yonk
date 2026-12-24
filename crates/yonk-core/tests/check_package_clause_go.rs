//! A new Go file whose `package` clause is the directory's old name after the
//! other side renamed the package (bead yonk-tehq5).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that renames the
/// package, on the side that adds a file, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    renamed: String,
    adding: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, renamed: &str, adding: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(renamed, adding);
    assert_eq!(merged, merge(adding, renamed), "{path}");
    File {
        path,
        base: base.into(),
        renamed: renamed.into(),
        adding: adding.into(),
        merged,
    }
}

/// A file only the renaming side changes.
fn mover(path: &'static str, base: &str, renamed: &str) -> File {
    file(path, base, renamed, base)
}

/// A file the other side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const A: &str = "package a\n\nfunc A() {}\n";
const Z: &str = "package a\n\nfunc Z() {}\n";
const APPLE_A: &str = "package apple\n\nfunc A() {}\n";
const APPLE_Z: &str = "package apple\n\nfunc Z() {}\n";
const B: &str = "package a\n\nfunc B() {}\n";

/// The bead's rename, without a new file.
fn rename() -> Vec<File> {
    vec![mover("a/a.go", A, APPLE_A), mover("a/z.go", Z, APPLE_Z)]
}

/// The bead's rename, and `extra` files.
fn with(extra: Vec<File>) -> Vec<File> {
    [rename(), extra].concat()
}

/// Every finding, of any kind, when `side` renames the package.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.renamed, &f.adding),
                MergeSide::Theirs => (&f.adding, &f.renamed),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect();
    check_merge(&versions)
}

/// The finding for `path`, added with `package <old>` to `place`.
fn finding(side: MergeSide, place: &str, path: &str, old: &str, new: &str) -> Finding {
    let (r, a) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.into()),
        kind: FindingKind::BrokenReference,
        symbol: old.into(),
        side: Some(side),
        message: format!(
            "{r} renamed the package in {place} to `{new}`, but {a} added `{path}` with \
             `package {old}`"
        ),
    }
}

fn assert_parses(case: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.renamed, &f.adding, &f.merged] {
            let parsed = parse_entities(Language::Go, src);
            assert!(parsed.is_ok(), "{case}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// One finding for each of `paths`, all in `a/`, in both side orders.
fn assert_found(case: &str, files: &[File], paths: &[&str]) {
    assert_parses(case, files);
    for side in SIDES {
        let want: Vec<Finding> = paths
            .iter()
            .map(|p| finding(side, "`a/`", p, "a", "apple"))
            .collect();
        assert_eq!(findings(files, side), want, "{case} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (case, files) in cases {
        assert_parses(case, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{case} ({side:?})");
        }
    }
}

#[test]
fn a_new_file_with_the_old_package_name_is_reported() {
    let files = with(vec![new("a/b.go", B)]);
    assert_found("the bead's case", &files, &["a/b.go"]);
    let found = findings(&files, MergeSide::Theirs);
    assert_eq!(
        found[0].message,
        "theirs renamed the package in `a/` to `apple`, but ours added `a/b.go` with `package a`"
    );
    // `yonk check` exits 2 for every other kind.
    assert_ne!(found[0].kind, FindingKind::BothEdited);
}

#[test]
fn other_shapes_are_reported() {
    let two = vec![
        new("a/b.go", B),
        new("a/c.go", "package a\n\nfunc C() {}\n"),
    ];
    assert_found("two new files", &with(two), &["a/b.go", "a/c.go"]);
    assert_found(
        "a test in the package",
        &with(vec![new("a/b_test.go", "package a\n\nfunc helper() {}\n")]),
        &["a/b_test.go"],
    );
    for (case, text) in [
        ("license", "// Copyright.\n\n// Package a is.\npackage a\n\nfunc B() {}\n"),
        ("block comment", "/*\npackage x\n*/\npackage a // b\n\nfunc B() {}\n"),
        ("crlf", "// c\r\npackage a\r\n\r\nfunc B() {}\r\n"),
    ] {
        assert_found(case, &with(vec![new("a/b.go", text)]), &["a/b.go"]);
    }
    // Files that are not in the package change nothing.
    let ignored = "//go:build ignore\n\npackage main\n\nfunc main() {}\n";
    let beside = vec![
        new("a/b.go", B),
        new("a/gen.go", ignored),
        mover(
            "a/x_test.go",
            "package a_test\n\nfunc x() {}\n",
            "package apple_test\n\nfunc x() {}\n",
        ),
    ];
    assert_found("others beside it", &with(beside), &["a/b.go"]);
}

#[test]
fn the_root_directory_and_package_main_are_reported() {
    let main = "package main\n\nfunc run() {}\n";
    let files = [
        mover("a.go", main, "package tool\n\nfunc run() {}\n"),
        new("b.go", "package main\n\nfunc b() {}\n"),
    ];
    assert_parses("root", &files);
    for side in SIDES {
        let want = finding(side, "the root directory", "b.go", "main", "tool");
        assert_eq!(findings(&files, side), [want], "{side:?}");
    }
}

#[test]
fn external_test_packages_are_not_reported() {
    let test = |package: &str| format!("package {package}\n\nfunc helper() {{}}\n");
    let beside = |renamed: &str| mover("a/a_test.go", &test("a_test"), &test(renamed));
    no_finding(vec![
        ("beside, renamed", with(vec![beside("apple_test")])),
        ("beside, kept", with(vec![beside("a_test")])),
        (
            "added with the new name",
            with(vec![new("a/b_test.go", &test("apple_test"))]),
        ),
        (
            "added with the old name",
            with(vec![new("a/b_test.go", &test("a_test"))]),
        ),
        (
            "only the external test is renamed",
            vec![beside("apple_test"), new("a/b.go", B)],
        ),
    ]);
}

#[test]
fn ignored_main_files_are_not_reported() {
    for tag in ["//go:build ignore", "// +build ignore"] {
        let ignored = format!("{tag}\n\npackage main\n\nfunc gen() {{}}\n");
        let plain = "package main\n\nfunc gen() {}\n";
        let old = format!("{tag}\n\npackage a\n\nfunc gen() {{}}\n");
        no_finding(vec![
            ("added", with(vec![new("a/gen.go", &ignored)])),
            ("added, old name", with(vec![new("a/gen.go", &old)])),
            (
                "added where main was renamed",
                vec![
                    mover("a/a.go", plain, "package apple\n\nfunc gen() {}\n"),
                    new("a/gen.go", &ignored),
                ],
            ),
            (
                "the renaming side makes a file a script",
                vec![
                    mover("a/gen.go", "package a\n\nfunc gen() {}\n", &ignored),
                    new("a/b.go", B),
                ],
            ),
        ]);
    }
}

#[test]
fn a_directory_with_two_names_before_is_not_reported() {
    let other = "package other\n\nfunc O() {}\n";
    no_finding(vec![
        (
            "both renamed",
            with(vec![
                mover("a/o.go", other, "package apple\n\nfunc O() {}\n"),
                new("a/b.go", B),
            ]),
        ),
        (
            "one stays",
            with(vec![
                mover("a/o.go", other, "package other\n\nfunc O2() {}\n"),
                new("a/b.go", B),
            ]),
        ),
    ]);
}

#[test]
fn one_side_only_or_broken_before_is_not_reported() {
    no_finding(vec![
        ("only the rename", rename()),
        ("only the new file", vec![new("a/b.go", B)]),
        (
            "both on one side",
            with(vec![file("a/b.go", "", B, "")]),
        ),
        (
            "the rename forgot a file",
            with(vec![
                mover("a/c.go", "package a\n\nfunc C() {}\n", "package a\n\nfunc C2() {}\n"),
                new("a/b.go", B),
            ]),
        ),
        (
            "the adding side had two names",
            with(vec![
                new("a/b.go", B),
                new("a/c.go", "package c\n\nfunc C() {}\n"),
            ]),
        ),
    ]);
}

#[test]
fn a_merge_that_is_fine_is_not_reported() {
    let mut fixed = new("a/b.go", B);
    fixed.merged = B.replace("package a", "package apple");
    let undone: Vec<File> = rename()
        .into_iter()
        .map(|f| File {
            merged: f.base.clone(),
            ..f
        })
        .collect();
    no_finding(vec![
        ("the merge fixed it", with(vec![fixed])),
        ("the merge undid the rename", [undone, vec![new("a/b.go", B)]].concat()),
        (
            "both sides rename",
            vec![
                file("a/a.go", A, APPLE_A, APPLE_A),
                file("a/z.go", Z, APPLE_Z, APPLE_Z),
                new("a/b.go", "package apple\n\nfunc B() {}\n"),
            ],
        ),
        ("another directory", with(vec![new("a/sub/b.go", B)])),
        (
            "every file moved away",
            vec![
                mover("a/a.go", A, ""),
                file("apple/a.go", "", APPLE_A, ""),
                new("a/b.go", B),
            ],
        ),
    ]);
}

#[test]
fn files_some_builds_leave_out_are_not_reported() {
    let moved = |path| mover(path, A, APPLE_A);
    no_finding(vec![
        ("by platform", with(vec![new("a/b_windows.go", B)])),
        ("by platform, test", with(vec![new("a/b_arm64_test.go", B)])),
        ("by underscore", with(vec![new("a/_b.go", B)])),
        (
            "documentation",
            with(vec![new("a/doc.go", "package documentation\n")]),
        ),
        (
            "testdata",
            vec![moved("x/testdata/a.go"), new("x/testdata/b.go", B)],
        ),
        ("vendor", vec![moved("vendor/a/a.go"), new("vendor/a/b.go", B)]),
    ]);
}

#[test]
fn a_file_that_cannot_be_read_silences_its_directory() {
    let mut conflict = mover("a/z.go", Z, APPLE_Z);
    conflict.merged =
        "<<<<<<< ours\npackage apple\n=======\npackage pear\n>>>>>>> theirs\n\nfunc Z() {}\n".into();
    let syntax = "package a\n\nfunc C( {\n";
    // Over the size limit, so it is not analyzed: only its text is known.
    let huge = format!("package a\n\n// {}\n", "x".repeat(yonk_core::checks::MAX_FILE_BYTES));
    let cases = [
        ("conflict markers", conflict),
        ("syntax error", new("a/c.go", syntax)),
        ("not analyzed", file("a/c.go", &huge, &huge, &huge)),
    ];
    for (case, odd) in cases {
        let files = [mover("a/a.go", A, APPLE_A), new("a/b.go", B), odd];
        for side in SIDES {
            let clause: Vec<Finding> = findings(&files, side)
                .into_iter()
                .filter(|f| f.message.contains("renamed the package"))
                .collect();
            assert_eq!(clause, [], "{case} ({side:?})");
        }
    }
}
