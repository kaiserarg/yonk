//! `for range Load()` in Go after the other side made `Load` return a second
//! value, in the same package or through an import (bead yonk-1lp83.416).
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that changes the
/// results and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    results: String,
    user: String,
}

fn file(path: &'static str, base: &str, results: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        results: results.to_string(),
        user: user.to_string(),
    }
}

fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn go_mod() -> File {
    same("go.mod", "module m\n\ngo 1.21\n")
}

const ONE: &str = "package a\n\nfunc Load() []int { return nil }\n";
const TWO: &str = "package a\n\nfunc Load() ([]int, error) { return nil, nil }\n";
const B: &str = "package b\n\nvar Z = 1\n";

/// `a/a.go`, where one side replaces `ONE` with `TWO`.
fn load() -> File {
    file("a/a.go", ONE, TWO, ONE)
}

fn user(import: &str, body: &str) -> String {
    format!("package b\n\n{import}\n\nvar Z = 1\n\n{body}\n")
}

/// `b/b.go`, to which the other side adds a function.
fn adds(import: &str, body: &str) -> File {
    file("b/b.go", B, B, &user(import, body))
}

const IMPORT: &str = "import \"m/a\"";
const RANGE: &str = "func G() {\n\tfor range a.Load() {\n\t\tZ++\n\t}\n}";

/// The findings in one side order.
fn findings(files: &[File], side: MergeSide, repo: Option<&dyn RepoFiles>) -> Vec<Finding> {
    let merged: Vec<String> = files
        .iter()
        .map(|f| {
            let m = merge_lines(&f.base, &f.results, &f.user, &Labels::default());
            assert!(m.is_clean(), "{} conflicts\n{}", f.path, m.text);
            m.text
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.results, &f.user),
                MergeSide::Theirs => (&f.user, &f.results),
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

fn want(side: MergeSide, path: &str, added: &str, line: usize) -> Finding {
    let (x, y) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: "Load".to_string(),
        side: Some(side),
        message: format!(
            "{x} changed `Load` to return 2 results, but {y} added `{added}` on line {line}, \
             which takes one value"
        ),
    }
}

#[track_caller]
fn found(files: &[File], path: &str, added: &str, line: usize) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(
            findings(files, side, None),
            [want(side, path, added, line)],
            "{side:?}"
        );
    }
}

#[track_caller]
fn quiet(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(files, side, None);
        let ours = |f: &Finding| f.message.contains("` to return ");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

#[test]
fn a_range_in_another_package_is_reported() {
    let files = [go_mod(), load(), adds(IMPORT, RANGE)];
    found(&files, "b/b.go", "range a.Load()", 8);
}

#[test]
fn an_alias_and_a_key_variable_are_followed() {
    let body = "func G() {\n\tfor i := range (x.Load()) {\n\t\tZ += i\n\t}\n}";
    let files = [go_mod(), load(), adds("import x \"m/a\"", body)];
    found(&files, "b/b.go", "i := range (x.Load())", 8);
}

#[test]
fn a_range_in_the_same_package_is_reported() {
    let base = "package a\n\nvar Z = 1\n";
    let body = "package a\n\nvar Z = 1\n\nfunc G() {\n\tfor range Load() {\n\t\tZ++\n\t}\n}\n";
    let files = [go_mod(), load(), file("a/b.go", base, base, body)];
    found(&files, "a/b.go", "range Load()", 6);
}

struct Repo(&'static str);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| (p == "go.mod").then(|| self.0.to_string());
        paths.iter().map(text).collect()
    }
    fn in_merged_tree(&self, _: &[String]) -> Option<Vec<String>> {
        None
    }
}

#[test]
fn an_unchanged_go_mod_is_read_from_the_repository() {
    let files = [load(), adds(IMPORT, RANGE)];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(&files, side, Some(&Repo("module m\n")));
        assert_eq!(all, [want(side, "b/b.go", "range a.Load()", 8)]);
        assert_eq!(findings(&files, side, Some(&Repo("module n\n"))), []);
    }
}

#[test]
fn a_load_that_may_be_another_function_is_not_judged() {
    for (name, import, body) in [
        (
            "a local",
            IMPORT,
            "func G(a T) {\n\tfor range a.Load() {\n\t}\n}",
        ),
        (
            "a local variable",
            IMPORT,
            "func G() {\n\ta := T{}\n\tfor range a.Load() {\n\t}\n}",
        ),
        (
            "a method",
            IMPORT,
            "func G(t T) {\n\tfor range t.Load() {\n\t}\n}",
        ),
        (
            "a method of a member",
            IMPORT,
            "func G() {\n\tfor range a.K.Load() {\n\t}\n}",
        ),
        ("an unknown package", "import \"x/a\"", RANGE),
        ("a dot import", "import . \"m/a\"", RANGE),
    ] {
        quiet(name, &[go_mod(), load(), adds(import, body)]);
    }
    quiet("no go.mod", &[load(), adds(IMPORT, RANGE)]);
    let nested = same("b/go.mod", "module n\n");
    quiet(
        "another module",
        &[go_mod(), nested, load(), adds(IMPORT, RANGE)],
    );
    // A parameter in the same package.
    let base = "package a\n\nvar Z = 1\n";
    let body =
        "package a\n\nvar Z = 1\n\nfunc G(Load func() []int) {\n\tfor range Load() {\n\t}\n}\n";
    quiet(
        "a parameter",
        &[go_mod(), load(), file("a/b.go", base, base, body)],
    );
}

#[test]
fn a_generic_or_twice_declared_load_is_not_judged() {
    let generic = file(
        "a/a.go",
        "package a\n\nfunc Load[T any]() []T { return nil }\n",
        "package a\n\nfunc Load[T any]() ([]T, error) { return nil, nil }\n",
        "package a\n\nfunc Load[T any]() []T { return nil }\n",
    );
    quiet("generic", &[go_mod(), generic, adds(IMPORT, RANGE)]);
    let tagged = |text: &str| format!("//go:build x\n\n{text}");
    let one = file("a/a.go", &tagged(ONE), &tagged(TWO), &tagged(ONE));
    let other = same("a/c.go", &format!("//go:build !x\n\n{ONE}"));
    quiet("build tags", &[go_mod(), one, other, adds(IMPORT, RANGE)]);
}

#[test]
fn one_result_of_another_type_is_not_judged() {
    let changed = "package a\n\nfunc Load() []string { return nil }\n";
    let load = file("a/a.go", ONE, changed, ONE);
    quiet("another type", &[go_mod(), load, adds(IMPORT, RANGE)]);
}

#[test]
fn a_use_broken_before_or_on_one_side_is_not_judged() {
    // Base never compiled.
    let used = user(IMPORT, RANGE);
    let load_two = file("a/a.go", TWO, &TWO.replace("[]int", "[]string"), TWO);
    let kept = file("b/b.go", B, B, &used);
    quiet("two before", &[go_mod(), load_two, kept]);
    // The side that changed the results still has a use of its own.
    let own = user(IMPORT, "func H() {\n\tfor range a.Load() {\n\t}\n}");
    let both = file("c/c.go", B, &own, B);
    quiet(
        "broken on its side",
        &[go_mod(), load(), both, adds(IMPORT, RANGE)],
    );
    // Both the change and the use are on one side.
    let one_side = file("b/b.go", B, &used, B);
    let other = file("d/d.go", "package d\n", "package d\n", "package d\n\nvar D = 1\n");
    quiet("one side only", &[go_mod(), load(), one_side, other]);
}

#[test]
fn an_unclear_merge_is_not_judged() {
    let main = |text: &str| text.replace("package a", "package main");
    let load_main = file("a/a.go", &main(ONE), &main(TWO), &main(ONE));
    quiet("package main", &[go_mod(), load_main, adds(IMPORT, RANGE)]);
    let tagged = File {
        path: "b/b_linux.go",
        ..adds(IMPORT, RANGE)
    };
    quiet("a use some builds leave out", &[go_mod(), load(), tagged]);
}
