//! A Go function whose last parameter one side turns from `[]T` into `...T`,
//! and a call the other side adds that passes a slice literal without `...`
//! (bead yonk-1lp83.301).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// function and on the side that adds the call.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changer: String,
    user: String,
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];
const GO_MOD: &str = "module ex.com/m\n\ngo 1.22\n";
const B: &str = "package b\n\nvar B = 0\n";
const INTS: (usize, &str, &str) = (1, "[]int", "...int");

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// A file that neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn go_mod() -> File {
    same("go.mod", GO_MOD)
}

/// `a/a.go` with `decls`, where one side makes the parameters of `Sum` `new`
/// instead of `old`.
fn sum(decls: &str, old: &str, new: &str) -> File {
    let text = |params: &str| format!("package a\n\n{decls}\n\nfunc Sum({params}) {{}}\n");
    file("a/a.go", &text(old), &text(new), &text(old))
}

fn ints() -> File {
    sum("", "xs []int", "xs ...int")
}

/// A file of package `b` with `call` on line 6.
fn using(call: &str) -> String {
    format!("package b\n\nimport \"ex.com/m/a\"\n\nfunc G() {{\n\t{call}\n}}\n")
}

/// `b/b.go`, to which one side adds `call`.
fn calls(call: &str) -> File {
    file("b/b.go", B, B, &using(call))
}

/// Git's merged texts, the same in both side orders, after checking that every
/// version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged = |f: &File| {
        let merge = |ours: &str, theirs: &str| {
            let m = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            m.text
        };
        let text = merge(&f.changer, &f.user);
        assert_eq!(text, merge(&f.user, &f.changer), "{name}");
        if let Some(lang) = Language::from_path(Path::new(f.path)) {
            for src in [&f.base, &f.changer, &f.user, &text] {
                let parsed = parse_entities(lang, src);
                assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
            }
        }
        text
    };
    files.iter().map(merged).collect()
}

/// The versions of `files` when `side` changes the function.
fn versions<'f>(files: &'f [File], merged: &'f [String], side: MergeSide) -> Vec<FileVersions<'f>> {
    let version = |(f, merged): (&'f File, &'f String)| {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&f.changer, &f.user),
            MergeSide::Theirs => (&f.user, &f.changer),
        };
        FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        }
    };
    files.iter().zip(merged).map(version).collect()
}

/// The finding on `Sum`: its parameter `index` was `old` and is `new`, and the
/// call is on `line` of `path`.
fn finding(
    (path, line): (&str, usize),
    (index, old, new): (usize, &str, &str),
    call: &str,
    side: MergeSide,
) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch,
        symbol: "Sum".to_string(),
        side: Some(side),
        message: format!(
            "{changer} changed parameter {index} of `Sum` from `{old}` to `{new}`, but {user} \
             added the call `{call}` (line {line})"
        ),
    }
}

/// Exactly one finding, of any kind, in both side orders.
fn found(files: &[File], at: (&str, usize), change: (usize, &str, &str), call: &str) {
    let merged = merged_all(call, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [finding(at, change, call, side)], "{call} ({side:?})");
    }
}

/// No finding of any kind in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [], "{name} ({side:?})");
    }
}

/// The repository's unchanged files.
struct Repo(&'static [(&'static str, &'static str)]);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        let read = |p| text(p).map(|(_, text)| text.to_string());
        paths.iter().map(read).collect()
    }
}

/// The bead's case, word for word, without its `go.mod`.
fn bead_case() -> Vec<File> {
    let old = "package a\n\nfunc Sum(xs []int) int { return len(xs) }\n";
    let new = "package a\n\nfunc Sum(xs ...int) int { return len(xs) }\n";
    let user =
        "package b\n\nimport \"ex.com/m/a\"\n\nfunc F() int { return a.Sum([]int{1, 2}) }\n";
    vec![file("a/a.go", old, new, old), file("b/b.go", B, B, user)]
}

#[test]
fn the_beads_case_is_reported_once() {
    let call = "a.Sum([]int{1, 2})";
    let mut with = bead_case();
    with.push(go_mod());
    found(&with, ("b/b.go", 5), INTS, call);
    // An unchanged `go.mod` is read from the repository.
    let files = bead_case();
    let merged = merged_all(call, &files);
    for side in SIDES {
        let repo = Repo(&[("go.mod", GO_MOD)]);
        let all = check_merge_in(&versions(&files, &merged, side), &repo);
        assert_eq!(all, [finding(("b/b.go", 5), INTS, call, side)]);
    }
    let repo = Repo(&[("go.mod", GO_MOD)]);
    let all = check_merge_in(&versions(&files, &merged, MergeSide::Ours), &repo);
    assert_eq!(
        all[0].message,
        "ours changed parameter 1 of `Sum` from `[]int` to `...int`, but theirs added the call \
         `a.Sum([]int{1, 2})` (line 5)"
    );
}

#[test]
fn every_clear_slice_literal_is_reported() {
    let t = "type T struct{}";
    for (decls, old, new, change, call) in [
        ("", "xs []string", "xs ...string", (1, "[]string", "...string"), "a.Sum([]string{})"),
        (t, "xs []T", "xs ...T", (1, "[]T", "...T"), "a.Sum([]a.T{{}})"),
        (t, "xs []*T", "xs ...*T", (1, "[]*T", "...*T"), "a.Sum([]*a.T{})"),
        ("type ID int", "xs []ID", "xs ...ID", (1, "[]ID", "...ID"), "a.Sum([]a.ID{1})"),
        ("", "s string, xs []int", "s string, xs ...int", (2, "[]int", "...int"), "a.Sum(\"\", []int{1})"),
        ("", "a, b []int", "a []int, b ...int", (2, "[]int", "...int"), "a.Sum(nil, []int{1})"),
        ("", "[]int", "...int", INTS, "a.Sum([]int{1})"),
        ("", "xs []int", "ys ... int,", (1, "[]int", "... int"), "a.Sum([]int{1})"),
        ("", "xs []int", "xs ...int", INTS, "a.Sum(([]int{1}))"),
        ("", "xs []int", "xs ...int", INTS, "a.Sum([](int){1})"),
    ] {
        let files = [go_mod(), sum(decls, old, new), calls(call)];
        found(&files, ("b/b.go", 6), change, call);
    }
}

#[test]
fn a_call_in_the_package_itself_is_reported() {
    let g = "package a\n\nfunc g() {}\n";
    let t = sum("type T struct{}", "xs []T", "xs ...T");
    for (a, call, change) in [
        (ints(), "Sum([]int{1})", INTS),
        (t, "Sum([]T{{}})", (1, "[]T", "...T")),
    ] {
        let user = format!("package a\n\nfunc g() {{\n\t{call}\n}}\n");
        found(&[a, file("a/b.go", g, g, &user)], ("a/b.go", 4), change, call);
    }
}

#[test]
fn the_line_is_that_of_the_merged_file() {
    let old = "package b\n\nimport \"ex.com/m/a\"\n\nvar _ = a.Sum\n\nfunc I() {}\n";
    let b = file(
        "b/b.go",
        old,
        &old.replace("package b\n", "// Package b.\npackage b\n"),
        &old.replace("I() {}", "I() {\n\ta.Sum([]int{1})\n}"),
    );
    found(&[go_mod(), ints(), b], ("b/b.go", 9), INTS, "a.Sum([]int{1})");
}

#[test]
fn valid_calls_of_the_changing_side_hide_nothing() {
    let changer = using("a.Sum(1)\n\ta.Sum(1, 2)\n\ta.Sum([]int{1}...)");
    let c = file("c/c.go", "", &changer.replace("package b", "package c"), "");
    let files = [go_mod(), ints(), calls("a.Sum([]int{1})"), c];
    found(&files, ("b/b.go", 6), INTS, "a.Sum([]int{1})");
}

#[test]
fn a_valid_or_unknown_argument_is_quiet() {
    for call in [
        "a.Sum([]int{1, 2}...)",
        "xs := []int{1}\n\ta.Sum(xs)",
        "a.Sum(xs())",
        "a.Sum(nil)",
        "a.Sum([]int(nil))",
        "a.Sum([...]int{1}[:])",
        "a.Sum([]int{1}[:])",
    ] {
        quiet(call, &[go_mod(), ints(), calls(call)]);
    }
}

#[test]
fn an_element_that_may_take_a_slice_is_quiet() {
    for (decls, ty, call) in [
        ("", "any", "a.Sum([]any{1})"),
        ("", "interface{}", "a.Sum([]interface{}{1})"),
        ("", "error", "a.Sum([]error{})"),
        ("type I interface{}", "I", "a.Sum([]a.I{})"),
        ("type T []T", "T", "a.Sum([]a.T{})"),
        ("type T []U\n\ntype U T", "U", "a.Sum([]a.U{})"),
        ("type ID = int", "ID", "a.Sum([]a.ID{1})"),
        // Not shown in the merge.
        ("", "X", "a.Sum([]a.X{})"),
        ("", "[]int", "a.Sum([][]int{})"),
    ] {
        let a = sum(decls, &format!("xs []{ty}"), &format!("xs ...{ty}"));
        quiet(call, &[go_mod(), a, calls(call)]);
    }
    for new in ["any", "interface{}", "string"] {
        let a = sum("", "xs []int", &format!("xs ...{new}"));
        quiet(new, &[go_mod(), a, calls("a.Sum([]int{1})")]);
    }
    let generic = |params: &str| format!("package a\n\nfunc Sum[E any]({params}) {{}}\n");
    let (old, new) = (generic("xs []E"), generic("xs ...E"));
    let call = || calls("a.Sum([]int{1})");
    quiet("generic", &[go_mod(), file("a/a.go", &old, &new, &old), call()]);
    let old = ints().base;
    quiet("newly generic", &[go_mod(), file("a/a.go", &old, &new, &old), call()]);
}

#[test]
fn another_change_of_the_parameter_is_quiet() {
    let t = "type T struct{}";
    for (decls, old, new, call) in [
        ("", "string", "...string", "a.Sum(\"x\")"),
        (t, "T", "...T", "a.Sum(a.T{})"),
        (t, "*T", "...*T", "a.Sum(&a.T{})"),
        ("", "...int", "...string", "a.Sum(1)"),
        ("", "...int", "[]int", "a.Sum([]int{1}...)"),
    ] {
        let a = sum(decls, &format!("x {old}"), &format!("x {new}"));
        quiet(&format!("{old} to {new}"), &[go_mod(), a, calls(call)]);
    }
}

#[test]
fn a_shadowed_name_is_quiet() {
    let g = "package a\n\nfunc g() {}\n";
    let t = sum("type T struct{}", "xs []T", "xs ...T");
    for body in ["type T []T\n\tSum([]T{})", "Sum := func([]T) {}\n\tSum([]T{})"] {
        let user = format!("package a\n\nfunc g() {{\n\t{body}\n}}\n");
        quiet(body, &[t.clone(), file("a/b.go", g, g, &user)]);
    }
    for body in [
        "_ = a.Sum\n\ta := struct{ Sum func([]int) }{func([]int) {}}\n\ta.Sum([]int{1})",
        "type int = any\n\ta.Sum([]int{1})",
    ] {
        quiet(body, &[go_mod(), ints(), calls(body)]);
    }
    // The function's package has an `int` of its own.
    let own = same("a/int.go", "package a\n\ntype int string\n");
    quiet("own int", &[go_mod(), ints(), own, calls("a.Sum([]int{1})")]);
    let user = using("a.Sum([]int{1})") + "\ntype int string\n";
    quiet("the caller's int", &[go_mod(), ints(), file("b/b.go", B, B, &user)]);
}

#[test]
fn a_use_that_was_already_broken_is_quiet() {
    let used = using("a.Sum([]int{1})");
    let other = used.replace("package b", "package c");
    // The changing side left a call as it was, or added one.
    for base in [other.as_str(), ""] {
        let c = file("c/c.go", base, &other, base);
        quiet("the changing side", &[go_mod(), ints(), calls("a.Sum([]int{1})"), c]);
    }
    quiet("one side did both", &[go_mod(), ints(), file("b/b.go", B, &used, B)]);
    quiet("in base", &[go_mod(), ints(), same("b/b.go", &used)]);
    let wrong = calls("a.Sum([]string{\"x\"})");
    quiet("never fitted", &[go_mod(), ints(), wrong]);
}
