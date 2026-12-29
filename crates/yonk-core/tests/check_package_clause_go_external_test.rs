//! A new external test (`package a_test`) after the other side renamed the
//! package `a` (bead yonk-1lp83.173). Files in the package itself are in
//! `check_package_clause_go.rs`.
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

const F: &str = "package a\n\nfunc F() int {\n\treturn 1\n}\n";
const APPLE_F: &str = "package apple\n\nfunc F() int {\n\treturn 1\n}\n";
/// The bead's new external test.
const F_TEST: &str =
    "package a_test\n\nimport (\n\t\"testing\"\n)\n\nfunc TestF(t *testing.T) {}\n";

/// A Go file in `package`.
fn go(package: &str) -> String {
    format!("package {package}\n\nfunc helper() {{}}\n")
}

/// The bead's rename, and `extra` files.
fn with(extra: Vec<File>) -> Vec<File> {
    [vec![mover("a/f.go", F, APPLE_F)], extra].concat()
}

/// The bead's rename and new external test, and `extra` files.
fn case(extra: Vec<File>) -> Vec<File> {
    with([vec![new("a/f_test.go", F_TEST)], extra].concat())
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

/// The findings are one for each of `added`, a path and its clause's name, in
/// both side orders; `place` was renamed from `old` to `new`.
fn assert_found(
    case: &str,
    files: &[File],
    (place, old, new): (&str, &str, &str),
    added: &[(&str, &str)],
) {
    assert_parses(case, files);
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want: Vec<Finding> = added
            .iter()
            .map(|(path, clause)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: old.into(),
                side: Some(side),
                message: format!(
                    "{r} renamed the package in {place} to `{new}`, but {a} added `{path}` with \
                     `package {clause}`"
                ),
            })
            .collect();
        assert_eq!(findings(files, side), want, "{case} ({side:?})");
    }
}

const APPLE: (&str, &str, &str) = ("`a/`", "a", "apple");

fn assert_parses(case: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.renamed, &f.adding, &f.merged] {
            let parsed = parse_entities(Language::Go, src);
            assert!(parsed.is_ok(), "{case}: {}: {parsed:?}\n{src}", f.path);
        }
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
fn a_new_external_test_under_the_old_name_is_reported() {
    let files = case(vec![]);
    assert_parses("the bead's case", &files);
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours renamed the package in `a/` to `apple`, but theirs added `a/f_test.go` with \
             `package a_test`",
        ),
        (
            MergeSide::Theirs,
            "theirs renamed the package in `a/` to `apple`, but ours added `a/f_test.go` with \
             `package a_test`",
        ),
    ] {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].message, message);
        // `yonk check` exits 2 for every other kind.
        assert_ne!(found[0].kind, FindingKind::BothEdited);
    }
}

#[test]
fn other_shapes_are_reported() {
    let f_test = ("a/f_test.go", "a_test");
    assert_found(
        "two new tests",
        &case(vec![new("a/g_test.go", &go("a_test"))]),
        APPLE,
        &[f_test, ("a/g_test.go", "a_test")],
    );
    assert_found(
        "the root directory",
        &[
            mover("f.go", &go("main"), &go("tool")),
            new("f_test.go", &go("main_test")),
        ],
        ("the root directory", "main", "tool"),
        &[("f_test.go", "main_test")],
    );
    let ignored = "//go:build ignore\n\npackage main\n\nfunc main() {}\n";
    for (name, beside) in [
        (
            "a renamed external test",
            mover("a/x_test.go", &go("a_test"), &go("apple_test")),
        ),
        (
            "an external test the renaming side deletes",
            mover("a/x_test.go", &go("a_test"), ""),
        ),
        (
            "an in-package test the renaming side makes external",
            mover("a/x_test.go", &go("a"), &go("apple_test")),
        ),
        ("an ignored script", new("a/gen.go", ignored)),
    ] {
        assert_found(name, &case(vec![beside]), APPLE, &[f_test]);
    }
}

#[test]
fn a_file_the_merge_keeps_in_the_old_package_silences_it() {
    // The file in the package is reported, as without the test.
    assert_found(
        "a new file in the old package",
        &case(vec![new("a/b.go", &go("a"))]),
        APPLE,
        &[("a/b.go", "a")],
    );
    let tagged = format!("//go:build linux\n\n{}", go("a"));
    no_finding(vec![
        ("tagged, new", case(vec![new("a/b.go", &tagged)])),
        ("tagged, kept", case(vec![mover("a/b.go", &tagged, &tagged)])),
        (
            "by platform",
            case(vec![mover("a/b_linux.go", &go("a"), &go("a"))]),
        ),
    ]);
}

#[test]
fn an_old_external_test_on_the_renaming_side_silences_it() {
    let old = go("a_test");
    let edited = old.replace("helper", "other");
    let tagged = format!("//go:build linux\n\n{old}");
    no_finding(vec![
        ("unchanged", case(vec![mover("a/x_test.go", &old, &old)])),
        ("edited", case(vec![mover("a/x_test.go", &old, &edited)])),
        ("added", case(vec![mover("a/x_test.go", "", &old)])),
        ("tagged", case(vec![mover("a/x_test.go", &tagged, &tagged)])),
    ]);
}

#[test]
fn a_test_some_builds_leave_out_or_in_the_new_package_is_not_reported() {
    let tagged = format!("//go:build integration\n\n{F_TEST}");
    no_finding(vec![
        ("tagged", with(vec![new("a/f_test.go", &tagged)])),
        ("by platform", with(vec![new("a/f_windows_test.go", F_TEST)])),
        ("by underscore", with(vec![new("a/_f_test.go", F_TEST)])),
        (
            "the new name",
            with(vec![new("a/f_test.go", &go("apple_test"))]),
        ),
        (
            "testdata",
            vec![
                mover("x/testdata/f.go", F, APPLE_F),
                new("x/testdata/f_test.go", F_TEST),
            ],
        ),
        (
            "vendor",
            vec![
                mover("vendor/a/f.go", F, APPLE_F),
                new("vendor/a/f_test.go", F_TEST),
            ],
        ),
    ]);
}

#[test]
fn one_side_only_or_broken_before_is_not_reported() {
    no_finding(vec![
        ("only the rename", with(vec![])),
        ("only the new test", vec![new("a/f_test.go", F_TEST)]),
        (
            "both on one side",
            with(vec![mover("a/f_test.go", "", F_TEST)]),
        ),
        (
            "the rename forgot a file",
            case(vec![mover("a/c.go", &go("a"), "package a\n\nfunc C() {}\n")]),
        ),
        (
            "the adding side had another external package",
            case(vec![new("a/g_test.go", &go("other_test"))]),
        ),
    ]);
}

#[test]
fn doubt_is_not_reported() {
    let mut fixed = new("a/f_test.go", F_TEST);
    fixed.merged = F_TEST.replace("a_test", "apple_test");
    let mut undone = mover("a/f.go", F, APPLE_F);
    undone.merged = F.into();
    no_finding(vec![
        (
            "renamed to the external name",
            vec![
                mover("a/f.go", F, &F.replace("package a", "package a_test")),
                new("a/f_test.go", F_TEST),
            ],
        ),
        ("the merge fixed it", with(vec![fixed])),
        (
            "the merge undid the rename",
            vec![undone, new("a/f_test.go", F_TEST)],
        ),
        (
            "an in-package test made external",
            with(vec![file("a/f_test.go", &go("a"), &go("a"), &go("a_test"))]),
        ),
    ]);
}

#[test]
fn a_file_that_cannot_be_read_silences_it() {
    let mut conflict = mover("a/x_test.go", &go("a_test"), &go("apple_test"));
    conflict.merged =
        "<<<<<<< ours\npackage apple_test\n=======\npackage pear_test\n>>>>>>> theirs\n".into();
    // Over the size limit, so it is not analyzed: only its text is known.
    let huge = format!(
        "package a_test\n\n// {}\n",
        "x".repeat(yonk_core::checks::MAX_FILE_BYTES)
    );
    let cases = [
        (
            "a syntax error in the new test",
            with(vec![new("a/f_test.go", "package a_test\n\nfunc C( {\n")]),
        ),
        ("conflict markers", case(vec![conflict])),
        (
            "not analyzed",
            case(vec![file("a/x_test.go", &huge, &huge, &huge)]),
        ),
        (
            "a script without a clause",
            case(vec![new("a/_x.go", "func C() {}\n")]),
        ),
    ];
    for (case, files) in cases {
        for side in SIDES {
            let clause: Vec<Finding> = findings(&files, side)
                .into_iter()
                .filter(|f| f.message.contains("renamed the package"))
                .collect();
            assert_eq!(clause, [], "{case} ({side:?})");
        }
    }
}
