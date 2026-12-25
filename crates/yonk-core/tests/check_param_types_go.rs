//! A Go function one side gives a parameter of another type, and a call the
//! other side adds that is written for the old one (bead yonk-1lp83.254).
use std::cell::Cell;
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

fn int_to_string() -> File {
    retyped("", "n int", "n string")
}

fn value_to_pointer() -> File {
    retyped("type T struct{}", "t T", "t *T")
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

/// The finding on `F` in `path`: its parameter `index` was `old` and is `new`.
fn finding(path: &str, change: (usize, &str, &str), call: &str, side: MergeSide) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let (index, old, new) = change;
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch,
        symbol: "F".to_string(),
        side: Some(side),
        message: format!(
            "{changer} changed parameter {index} of `F` from `{old}` to `{new}`, but {user} \
             added the call `{call}`"
        ),
    }
}

/// Exactly one finding, of any kind, in both side orders.
fn found(name: &str, files: &[File], path: &str, change: (usize, &str, &str), call: &str) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [finding(path, change, call, side)], "{name} ({side:?})");
    }
}

/// No finding of this check in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [], "{name} ({side:?})");
    }
}

/// The repository's unchanged files, and how often they were read.
struct Repo(Vec<(&'static str, &'static str)>, Cell<usize>);

impl Repo {
    fn of(files: &[(&'static str, &'static str)]) -> Self {
        Repo(files.to_vec(), Cell::new(0))
    }
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.1.set(self.1.get() + 1);
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

const STRING: (usize, &str, &str) = (1, "int", "string");
const POINTER: (usize, &str, &str) = (1, "T", "*T");

/// The files, the changed parameter with its old and new type, and the call.
type Case = (Vec<File>, (usize, &'static str, &'static str), &'static str);

/// The bead's two cases, word for word.
fn bead_cases() -> [Case; 2] {
    let user = |call: &str| {
        format!("package b\n\nimport \"t/a\"\n\nfunc Z() int {{\n\t{call}\n\treturn 0\n}}\n")
    };
    let int = "package a\n\nfunc F(n int) int { return n }\n";
    let string = "package a\n\nfunc F(n string) string { return n }\n";
    let value = "package a\n\ntype T struct{}\n\nfunc F(t T) {}\n";
    let pointer = "package a\n\ntype T struct{}\n\nfunc F(t *T) {}\n";
    [
        (
            vec![
                file("a/a.go", int, string, int),
                file("b/b.go", Z, Z, &user("a.F(1)")),
            ],
            STRING,
            "a.F(1)",
        ),
        (
            vec![
                file("a/a.go", value, pointer, value),
                file("b/b.go", Z, Z, &user("a.F(a.T{})")),
            ],
            POINTER,
            "a.F(a.T{})",
        ),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    for (files, change, call) in bead_cases() {
        found("without go.mod", &files, "b/b.go", change, call);
        let mut with = files.clone();
        with.push(go_mod());
        found("with go.mod", &with, "b/b.go", change, call);
        // An unchanged `go.mod` is read from the repository.
        let merged = merged_all(call, &files);
        for side in SIDES {
            let versions = versions(&files, &merged, side);
            let check = |repo: &[_]| check_merge_in(&versions, &Repo::of(repo));
            let want = [finding("b/b.go", change, call, side)];
            assert_eq!(check(&[("go.mod", GO_MOD)]), want);
            assert_eq!(check(&[]), want);
            assert_eq!(check(&[("go.mod", "module u\n")]), []);
            assert_eq!(check(&[("go.mod", "go 1.21\n")]), []);
            let nested = [("go.mod", GO_MOD), ("a/go.mod", "module t/a\n")];
            assert_eq!(check(&nested), []);
        }
    }
    let (files, ..) = &bead_cases()[0];
    let merged = merged_all("message", files);
    let all = check_merge(&versions(files, &merged, MergeSide::Ours));
    assert_eq!(
        all[0].message,
        "ours changed parameter 1 of `F` from `int` to `string`, but theirs added the call `a.F(1)`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_clear_pair_of_types_is_reported() {
    for (decls, old, new, call) in [
        ("", "string", "int", "a.F(\"x\")"),
        ("", "string", "[]byte", "a.F(`x`)"),
        ("", "bool", "string", "a.F(true)"),
        ("", "float64", "int", "a.F(1.5)"),
        ("", "int", "uint", "a.F(-1)"),
        ("", "int", "uint8", "a.F(300)"),
        ("", "rune", "string", "a.F('x')"),
        ("", "int", "*int", "a.F((1))"),
        ("", "int", "func() int", "a.F(1)"),
        ("type ID string", "int", "ID", "a.F(1)"),
        ("type ID int\n\ntype Name string", "ID", "Name", "a.F(1)"),
        ("type T struct{}", "*T", "T", "a.F(&a.T{})"),
        ("type T struct{ N int }", "T", "string", "a.F(a.T{N: 1})"),
        ("type T struct{}\n\ntype U struct{}", "T", "U", "a.F(a.T{})"),
        ("type T struct{}\n\ntype U struct{}", "*T", "*U", "a.F(&a.T{})"),
        ("type T []int", "T", "*T", "a.F(a.T{1})"),
        // The package's own `string`.
        ("type string struct{}", "int", "string", "a.F(1)"),
    ] {
        let name = format!("{decls}: {old} to {new}");
        let a = retyped(decls, &format!("x {old}"), &format!("x {new}"));
        found(&name, &[a, calls(call)], "b/b.go", (1, old, new), call);
    }
}

#[test]
fn every_way_to_write_the_function_is_reported() {
    for (old, new, change, call) in [
        ("int", "string", STRING, "a.F(1)"),
        ("a, b int", "a, b string", STRING, "a.F(1, 2)"),
        ("a, b int", "a int, b string", (2, "int", "string"), "a.F(1, 2)"),
        ("s string, n int", "n int, s string", (1, "string", "int"), "a.F(\"\", 1)"),
        ("n int", "m string", STRING, "a.F(1)"),
        ("n int", "\n\tn string,\n", STRING, "a.F(1)"),
        ("f func(int) int, n int", "f func(int) int, n string", (2, "int", "string"), "a.F(nil, 1)"),
    ] {
        found(old, &[retyped("", old, new), calls(call)], "b/b.go", change, call);
    }
}

#[test]
fn every_way_to_write_the_call_is_reported() {
    let long = format!("a.F(\"{}\")", "x".repeat(60));
    for (import, call, shown) in [
        ("x \"t/a\"", "x.F(\"\")", "x.F(\"\")"),
        ("`t/a`", "a.F(\"\")", "a.F(\"\")"),
        ("(\n\t\"fmt\"\n\n\t\"t/a\"\n)", "a.F(\"\")\n\tfmt.Println()", "a.F(\"\")"),
        ("\"t/a\"", "a.F(\n\t\t\"\",\n\t)", "a.F(...)"),
        ("\"t/a\"", &long, "a.F(...)"),
        // Two are one finding.
        ("\"t/a\"", "a.F(\"1\")\n\ta.F(\"2\")", "a.F(\"1\")"),
        // Hidden elsewhere only.
        ("\"t/a\"", "{\n\t\ta := 1\n\t\t_ = a\n\t}\n\ta.F(\"\")", "a.F(\"\")"),
    ] {
        let files = [go_mod(), retyped("", "s string", "s int"), calls_through(import, call)];
        found(call, &files, "b/b.go", (1, "string", "int"), shown);
    }
}

#[test]
fn a_type_of_several_lines_is_shown_on_one() {
    let a = retyped("", "x int", "x struct {\n\tN int\n}");
    let change = (1, "int", "struct { N int }");
    found("struct", &[a, calls("a.F(1)")], "b/b.go", change, "a.F(1)");
}

#[test]
fn a_call_in_the_package_itself_is_reported() {
    let g = "package a\n\nfunc g() {}\n";
    for (a, call, change) in [
        (int_to_string(), "F(1)", STRING),
        (value_to_pointer(), "F(T{})", POINTER),
    ] {
        let user = format!("package a\n\nfunc g() {{\n\t{call}\n}}\n");
        let b = file("a/b.go", g, g, &user);
        found(call, &[a.clone(), b], "a/b.go", change, call);
        // In the function's own file.
        let mut one = a;
        let rest = "\nfunc x() {}\n\nfunc y() {}\n\nfunc g() {}\n";
        one.base += rest;
        one.changer += rest;
        one.user += &rest.replace("g() {}", &format!("g() {{\n\t{call}\n}}"));
        found(call, &[one], "a/a.go", change, call);
    }
    let lower = |f: File| File {
        base: f.base.replace("F(", "f("),
        changer: f.changer.replace("F(", "f("),
        user: f.user.replace("F(", "f("),
        ..f
    };
    let files = [lower(int_to_string()), file("a/b.go", g, g, "package a\n\nfunc g() {\n\tf(1)\n}\n")];
    let merged = merged_all("not exported", &files);
    let all = check_merge(&versions(&files, &merged, MergeSide::Ours));
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].symbol, "f");
    // A test of the package from outside.
    let base = "package a_test\n";
    let user = "package a_test\n\nimport \"t/a\"\n\nfunc g() {\n\ta.F(1)\n}\n";
    let test = file("a/a_test.go", base, base, user);
    let files = [go_mod(), int_to_string(), test];
    found("a_test", &files, "a/a_test.go", STRING, "a.F(1)");
}

#[test]
fn an_edited_argument_and_each_file_are_reported() {
    let text = |arg: &str| {
        format!("package b\n\nimport \"t/a\"\n\nvar n int\n\nfunc Z() {{\n\ta.F({arg})\n}}\n")
    };
    let b = file("b/b.go", &text("n"), &text("n"), &text("1"));
    found("edited", &[int_to_string(), b], "b/b.go", STRING, "a.F(1)");
    let c = calls("a.F(2)");
    let c = File {
        path: "c/c.go",
        ..c
    };
    let files = [int_to_string(), calls("a.F(1)"), c];
    let merged = merged_all("two files", &files);
    for side in SIDES {
        let want = [
            finding("b/b.go", STRING, "a.F(1)", side),
            finding("c/c.go", STRING, "a.F(2)", side),
        ];
        assert_eq!(check_merge(&versions(&files, &merged, side)), want);
    }
}

#[test]
fn a_parameter_of_an_unclear_type_is_quiet() {
    for (decls, old, new, call) in [
        ("", "int", "any", "a.F(1)"),
        ("", "int", "interface{}", "a.F(1)"),
        ("", "int", "error", "a.F(1)"),
        ("type I interface{ M() }", "int", "I", "a.F(1)"),
        ("type I interface{}\n\ntype T struct{}", "T", "I", "a.F(a.T{})"),
        ("type I interface{}\n\ntype T struct{}", "*T", "I", "a.F(&a.T{})"),
        // Not shown in the merge.
        ("", "int", "ID", "a.F(1)"),
        ("type T struct{}", "T", "U", "a.F(a.T{})"),
        ("", "*T", "T", "a.F(&a.T{})"),
        ("import \"t/b\"", "int", "b.T", "a.F(1)"),
        ("type ID = string", "int", "ID", "a.F(1)"),
        ("type U ID", "int", "U", "a.F(1)"),
        ("type G[E any] struct{}", "int", "G[int]", "a.F(1)"),
        // `T{}` fits these.
        ("type T []int", "T", "[]int", "a.F(a.T{})"),
        ("type T struct{}\n\ntype P *T", "*T", "P", "a.F(&a.T{})"),
    ] {
        let name = format!("{decls}: {old} to {new}");
        let a = retyped(decls, &format!("x {old}"), &format!("x {new}"));
        quiet(&name, &[a, calls(call)]);
    }
    let generic = |params: &str| format!("package a\n\nfunc F[E any]({params}) {{}}\n");
    let (old, new) = (generic("n int, e E"), generic("n E, e E"));
    let a = file("a/a.go", &old, &new, &old);
    quiet("a type parameter", &[a, calls("a.F(1, 1)")]);
    let (old, new) = ("package a\n\nfunc F(n int) {}\n", generic("n E"));
    let a = file("a/a.go", old, &new, old);
    quiet("a new type parameter", &[a, calls("a.F(1)")]);
}

#[test]
fn a_number_that_may_fit_is_quiet() {
    for (decls, old, new, call) in [
        ("", "int", "float64", "a.F(1)"),
        ("", "int", "int64", "a.F(1)"),
        ("", "int", "uint8", "a.F(255)"),
        ("", "int", "complex128", "a.F(-1)"),
        ("type ID int", "int", "ID", "a.F(1)"),
        ("", "float64", "int", "a.F(1.0)"),
        ("", "float64", "int", "a.F(1e3)"),
        ("", "rune", "byte", "a.F('x')"),
        // Only with 64 bits.
        ("", "int64", "int", "a.F(1 << 40)"),
        ("", "int64", "int", "a.F(4294967296)"),
        ("type Name string", "string", "Name", "a.F(\"\")"),
    ] {
        let name = format!("{decls}: {old} to {new}");
        let a = retyped(decls, &format!("x {old}"), &format!("x {new}"));
        quiet(&name, &[a, calls(call)]);
    }
}

#[test]
fn an_unclear_argument_is_quiet() {
    for call in [
        "n := 1\n\ta.F(n)",
        "const n = 1\n\ta.F(n)",
        "a.F(int(1))",
        "a.F(1 + 1)",
        "a.F(len(\"\"))",
    ] {
        quiet(call, &[int_to_string(), calls(call)]);
    }
    let a = || retyped("", "x []int", "x string");
    for call in ["a.F(nil)", "a.F([]int{})"] {
        quiet(call, &[a(), calls(call)]);
    }
    let own = "type T struct{}\n\t_ = T{}\n\ta.F(a.T{})";
    let files = [value_to_pointer(), calls(own)];
    found("the import's T", &files, "b/b.go", POINTER, "a.F(a.T{})");
}

#[test]
fn a_build_constraint_is_quiet() {
    let tag = |f: File| {
        let tag = |text: &str| format!("//go:build linux\n\n{text}");
        file(f.path, &tag(&f.base), &tag(&f.changer), &tag(&f.user))
    };
    let call = || calls("a.F(1)");
    quiet("the function", &[tag(int_to_string()), call()]);
    quiet("the caller", &[int_to_string(), tag(call())]);
    let linux = retyped_in("a/a_linux.go", "", "n int", "n string");
    quiet("the function's name", &[linux, call()]);
    let linux = File {
        path: "b/b_linux.go",
        ..call()
    };
    quiet("the caller's name", &[int_to_string(), linux]);
    // The new type is declared for one platform.
    let id = same("a/id_linux.go", "package a\n\ntype ID string\n");
    quiet("the type", &[retyped("", "n int", "n ID"), id, call()]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = calls("a.F(1)").user;
    let one_side = [int_to_string(), file("b/b.go", Z, &used, Z)];
    quiet("one side did both", &one_side);
    let changed = int_to_string().changer;
    let before = [same("a/a.go", &changed), calls("a.F(1)")];
    quiet("a string in base", &before);
    quiet("the call is in base", &[int_to_string(), same("b/b.go", &used)]);
    let left = same("c/c.go", &used.replace("package b", "package c"));
    quiet("the changing side has a call", &[int_to_string(), calls("a.F(1)"), left]);
    // It never compiled.
    quiet("the wrong type before", &[int_to_string(), calls("a.F(true)")]);
    quiet("the wrong count", &[int_to_string(), calls("a.F(1, 2)")]);
    // Moved, not added.
    let two = "package b\n\nimport \"t/a\"\n\nfunc Y() {}\n\nfunc Z() {\n\ta.F(1)\n}\n";
    let moved = "package b\n\nimport \"t/a\"\n\nfunc Z() {\n\ta.F(1)\n}\n\nfunc Y() {}\n";
    quiet("moved", &[int_to_string(), file("b/b.go", two, two, moved)]);
}

#[test]
fn a_call_that_still_works_is_quiet() {
    // The side that adds the call made the same change.
    let mut both = int_to_string();
    both.user = both.changer.clone();
    quiet("both changed it", &[both, calls("a.F(\"\")")]);
    let a = retyped("type T struct{}", "x int, t T", "x int, t *T");
    let call = calls("var t a.T\n\ta.F(1, t)");
    quiet("a literal for another parameter", &[a, call]);
}

#[test]
fn a_shadowed_name_is_quiet() {
    // `a` is the import before, and a local at the call.
    for call in [
        "a := struct{ F func(int) }{func(int) {}}\n\ta.F(1)",
        "func(a struct{ F func(int) }) { a.F(1) }(struct{ F func(int) }{})",
    ] {
        quiet(call, &[int_to_string(), calls(&format!("_ = a.F\n\t{call}"))]);
    }
    let g = "package a\n\nfunc g() {}\n";
    for (a, body) in [
        (int_to_string(), "func g(F func(int)) {\n\tF(1)\n}"),
        (int_to_string(), "func g() {\n\tF := func(int) {}\n\tF(1)\n}"),
        (value_to_pointer(), "func g() {\n\ttype T struct{}\n\tF(T{})\n}"),
        (value_to_pointer(), "func g[T struct{}]() {\n\tF(T{})\n}"),
        (int_to_string(), "type Box[E ~int] struct{}\n\nfunc (b Box[F]) g() {\n\tF(1)\n}"),
    ] {
        let b = file("a/b.go", g, g, &format!("package a\n\n{body}\n"));
        quiet(body, &[a, b]);
    }
}

#[test]
fn an_import_that_may_be_another_package_is_quiet() {
    for path in ["t/x/a", "u/a", "t/a/v2", "a"] {
        let b = calls_through(&format!("a \"{path}\""), "a.F(1)");
        quiet(path, &[go_mod(), int_to_string(), b]);
    }
    let quiet_import = |name: &str, import: &str| {
        quiet(name, &[int_to_string(), calls_through(import, "a.F(1)")]);
    };
    quiet_import("no go.mod, a host", "\"example.com/a\"");
    quiet_import("no go.mod, the standard library", "a \"text/a\"");
    let other = same("t/a/a.go", "package a\n");
    quiet("no go.mod, two directories", &[int_to_string(), other, calls("a.F(1)")]);
    let nested = same("a/go.mod", "module t/a\n");
    quiet("a nested module", &[go_mod(), nested, int_to_string(), calls("a.F(1)")]);
    let vendored = retyped_in("vendor/t/a/a.go", "", "n int", "n string");
    quiet("vendor", &[go_mod(), vendored, calls("a.F(1)")]);
    let main = |f: File| {
        let main = |text: &str| text.replace("package a", "package main");
        file(f.path, &main(&f.base), &main(&f.changer), &main(&f.user))
    };
    let b = calls_through("a \"t/a\"", "a.F(1)");
    quiet("package main", &[go_mod(), main(int_to_string()), b]);
    let test = retyped_in("a/x_test.go", "", "n int", "n string");
    quiet("a test file", &[go_mod(), test, calls("a.F(1)")]);
    // `F` is a name of this package.
    let dot = calls_through(". \"t/a\"", "F(1)");
    quiet("a dot import", &[go_mod(), int_to_string(), dot]);
}

#[test]
fn an_unclear_function_is_quiet() {
    let mut twice = vec![int_to_string(), calls("a.F(1)")];
    twice.push(same("a/c.go", "package a\n\nfunc F(n int) {}\n"));
    let merged = merged_all("twice", &twice);
    for side in SIDES {
        let all = check_merge(&versions(&twice, &merged, side));
        assert!(all.iter().all(|f| f.kind != FindingKind::ArityMismatch), "{all:?}");
    }
    quiet("variadic", &[retyped("", "n ...int", "n ...string"), calls("a.F(1)")]);
    let method = |ty: &str| format!("package a\n\ntype T struct{{}}\n\nfunc (t T) F(n {ty}) {{}}\n");
    let a = file("a/a.go", &method("int"), &method("string"), &method("int"));
    quiet("a method", &[a, calls("a.T{}.F(1)")]);
    // Its number of parameters is for the arity check.
    let files = [retyped("", "n int", "n string, m int"), calls("a.F(1)")];
    let merged = merged_all("count", &files);
    let all = check_merge(&versions(&files, &merged, MergeSide::Ours));
    assert!(all.iter().all(|f| !f.message.contains("changed parameter")), "{all:?}");
}

#[test]
fn a_file_that_cannot_be_read_is_quiet() {
    for (path, broken) in [
        ("a/x.go", "package a\n\nfunc {{{\n"),
        ("c/x.go", "package c\n\nfunc g() { a.F(1) {{{\n"),
    ] {
        let files = [int_to_string(), calls("a.F(1)"), same(path, broken)];
        let merged: Vec<String> = files.iter().map(|f| merged(path, f)).collect();
        for side in SIDES {
            let all = check_merge(&versions(&files, &merged, side));
            assert_eq!(all, [], "{path} ({side:?})");
        }
    }
}

#[test]
fn the_repository_is_read_once_and_only_for_an_import() {
    let reads = |files: &[File]| {
        let merged = merged_all("reads", files);
        let repo = Repo::of(&[("go.mod", GO_MOD)]);
        check_merge_in(&versions(files, &merged, MergeSide::Ours), &repo);
        repo.1.get()
    };
    // One read is for the checks that share `go.mod`.
    let other = reads(&[int_to_string(), calls("a.F(\"\")")]);
    let c = File {
        path: "c/c.go",
        ..calls("a.F(2)")
    };
    assert_eq!(reads(&[int_to_string(), calls("a.F(1)"), c]), other + 1);
}
