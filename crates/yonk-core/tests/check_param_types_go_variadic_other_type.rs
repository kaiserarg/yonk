//! A Go function whose last parameter one side turns from `[]T` into `...U`,
//! with `U` surely another type, and a call the other side adds that passes a
//! slice literal (bead yonk-fv303).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
const GO_MOD: &str = "module t\n\ngo 1.21\n";
const Z: &str = "package b\n\nfunc Z() int { return 0 }\n";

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

/// `a/a.go` with `decls`, where one side makes the parameters of `F` `new`
/// instead of `old`.
fn retyped_in(path: &'static str, decls: &str, old: &str, new: &str) -> File {
    let text = |params: &str| format!("package a\n\n{decls}\n\nfunc F({params}) {{}}\n");
    file(path, &text(old), &text(new), &text(old))
}

fn retyped(decls: &str, old: &str, new: &str) -> File {
    retyped_in("a/a.go", decls, old, new)
}

/// `b/b.go`, to which one side adds `call` of the package `t/a`.
fn calls(call: &str) -> File {
    calls_through("\"t/a\"", call)
}

fn calls_through(import: &str, call: &str) -> File {
    let user = format!("package b\n\nimport {import}\n\nfunc Z() int {{\n\t{call}\n\treturn 0\n}}\n");
    file("b/b.go", Z, Z, &user)
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.changer, &f.user);
    assert_eq!(text, merge(&f.user, &f.changer), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.changer, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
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

/// The finding on `symbol` in `path`: its parameter `index` was `old`.
fn finding(
    path: &str,
    symbol: &str,
    (index, old, new): (usize, &str, &str),
    (call, line): (&str, usize),
    side: MergeSide,
) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch,
        symbol: symbol.to_string(),
        side: Some(side),
        message: format!(
            "{changer} changed parameter {index} of `{symbol}` from `{old}` to `{new}`, \
             but {user} added the call `{call}` at line {line}"
        ),
    }
}

/// Exactly one finding, of any kind, in both side orders.
fn found(files: &[File], path: &str, change: (usize, &str, &str), call: (&str, usize)) {
    let name = call.0;
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [finding(path, "F", change, call, side)], "{name} ({side:?})");
    }
}

/// No finding in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [], "{name} ({side:?})");
    }
}

/// `F(xs []int)`, which becomes `F(xs ...string)`.
fn strings() -> File {
    retyped("", "xs []int", "xs ...string")
}

/// No finding for `call` after `old` became `new`.
fn quiet_change(decls: &str, old: &str, new: &str, call: &str) {
    let name = format!("{decls}: {old} to {new}: {call}");
    let a = retyped(decls, &format!("xs {old}"), &format!("xs {new}"));
    quiet(&name, &[go_mod(), a, calls(call)]);
}

/// The line of the call in the file of [`calls`].
const LINE: usize = 6;

/// `a/b.go`, to which one side adds `func g() { .. }`.
fn in_package(func: &str) -> File {
    let base = "package a\n\nfunc g() {}\n";
    file("a/b.go", base, base, &format!("package a\n\n{func}\n"))
}

#[test]
fn the_beads_case_is_reported_once() {
    let slice = "package a\n\nfunc Sum(xs []int) int { return len(xs) }\n";
    let variadic = "package a\n\nfunc Sum(xs ...string) int { return len(xs) }\n";
    let base = "package b\n\nvar B = 0\n";
    let user =
        "package b\n\nimport \"ex.com/m/a\"\n\nfunc F() int { return a.Sum([]int{1, 2}) }\n";
    let files = [
        same("go.mod", "module ex.com/m\n\ngo 1.22\n"),
        file("a/a.go", slice, variadic, slice),
        file("b/b.go", base, base, user),
    ];
    let merged = merged_all("bead", &files);
    for side in SIDES {
        let all = check_merge(&versions(&files, &merged, side));
        let change = (1, "[]int", "...string");
        assert_eq!(all, [finding("b/b.go", "Sum", change, ("a.Sum([]int{1, 2})", 5), side)]);
    }
    let all = check_merge(&versions(&files, &merged, MergeSide::Ours));
    assert_eq!(
        all[0].message,
        "ours changed parameter 1 of `Sum` from `[]int` to `...string`, but theirs added the \
         call `a.Sum([]int{1, 2})` at line 5"
    );
}

#[test]
fn every_other_type_is_reported() {
    for (decls, old, new, call) in [
        ("type ID int", "[]int", "...ID", "a.F([]int{1})"),
        ("type S struct{}", "[]int", "...S", "a.F([]int{1})"),
        ("type S struct{}", "[]int", "...*S", "a.F([]int{1})"),
        ("", "[]int", "...*int", "a.F([]int{1})"),
        ("", "[]*int", "...int", "a.F([]*int{nil})"),
        ("", "[]int", "...map[string]int", "a.F([]int{1})"),
        ("", "[]int", "...func()", "a.F([]int{1})"),
        ("", "[]byte", "...rune", "a.F([]byte{1})"),
        ("type T struct{}", "[]T", "...int", "a.F([]a.T{})"),
        ("type T struct{}", "[]*T", "...T", "a.F([]*a.T{})"),
    ] {
        let a = retyped(decls, &format!("xs {old}"), &format!("xs {new}"));
        found(&[go_mod(), a, calls(call)], "b/b.go", (1, old, new), (call, LINE));
    }
}

#[test]
fn another_place_is_reported() {
    let change = (2, "[]int", "...string");
    let call = "a.F(1, []int{1})";
    let a = retyped("", "n int, xs []int", "n int, xs ...string");
    found(&[a, calls(call)], "b/b.go", change, (call, LINE));
    let b = in_package("func g() {\n\tF([]int{1})\n}");
    let change = (1, "[]int", "...string");
    found(&[strings(), b], "a/b.go", change, ("F([]int{1})", 4));
}

#[test]
fn a_type_that_may_be_an_interface_is_quiet() {
    for (decls, new) in [
        ("", "...any"),
        ("", "...error"),
        ("", "...interface{}"),
        ("type I interface{}", "...I"),
        ("type I interface{ M() }", "...I"),
        // Not shown in the merge.
        ("", "...T"),
        ("", "...*T"),
        ("import \"t/c\"", "...c.T"),
        ("import \"t/c\"", "...*c.T"),
        ("type A = string", "...A"),
    ] {
        quiet_change(decls, "[]int", new, "a.F([]int{1})");
    }
}

#[test]
fn a_function_that_became_generic_is_quiet() {
    let old = "package a\n\nfunc F(xs []int) {}\n";
    let new = "package a\n\nfunc F[E any](xs ...E) {}\n";
    let a = file("a/a.go", old, new, old);
    quiet("generic", &[go_mod(), a, calls("a.F([]int{1})")]);
}

#[test]
fn a_slice_type_is_quiet() {
    for (decls, new) in [
        ("", "...[]int"),
        ("type T []int", "...T"),
        ("type T U\n\ntype U []int", "...T"),
        ("type string []int", "...string"),
    ] {
        quiet_change(decls, "[]int", new, "a.F([]int{1})");
    }
}

#[test]
fn another_name_of_the_element_is_quiet() {
    for (old, new, call) in [
        ("[]byte", "...uint8", "a.F([]byte{1})"),
        ("[]uint8", "...byte", "a.F([]uint8{1})"),
        ("[]rune", "...int32", "a.F([]rune{1})"),
        ("[]int32", "...rune", "a.F([]int32{1})"),
        ("[]*byte", "...*uint8", "a.F([]*byte{nil})"),
    ] {
        quiet_change("", old, new, call);
    }
}

#[test]
fn another_call_is_quiet() {
    for call in [
        // Broken too, but not looked at here.
        "a.F([]int{1}...)",
        "a.F(nil)",
        "xs := []int{1}\n\ta.F(xs)",
        // Wrong before the merge.
        "a.F(\"x\")",
        "a.F([]string{})",
        // Not Go's `int`.
        "type int string\n\ta.F([]int{})",
    ] {
        quiet_change("", "[]int", "...string", call);
    }
    let user = "package b\n\nimport \"t/a\"\n\ntype int string\n\nfunc Y() { a.F([]int{}) }\n";
    let b = file("b/b.go", "package b\n", "package b\n", user);
    quiet("the caller's int", &[go_mod(), strings(), b]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let add = || calls("a.F([]int{1})");
    let used = add().user;
    quiet("one side did both", &[go_mod(), strings(), file("b/b.go", Z, &used, Z)]);
    quiet("the call is in base", &[go_mod(), strings(), same("b/b.go", &used)]);
    for call in ["a.F([]int{1})", "a.F([]string{\"x\"})"] {
        let left = calls(call).user.replace("package b", "package c");
        let left = same("c/c.go", &left);
        quiet("the changing side has a call", &[go_mod(), strings(), add(), left]);
    }
    let mut both = strings();
    both.user = both.changer.clone();
    quiet("both changed it", &[go_mod(), both, add()]);
}
