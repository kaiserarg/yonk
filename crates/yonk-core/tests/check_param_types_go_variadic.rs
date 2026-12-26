//! A Go function whose last parameter one side turns from `[]T` into `...T`,
//! and a call the other side adds that passes a slice literal without `...`
//! (bead yonk-1lp83.301).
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

/// The finding on `symbol` in `path`: its parameter `index` was `[]element`.
fn finding(
    path: &str,
    symbol: &str,
    (index, element): (usize, &str),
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
            "{changer} changed parameter {index} of `{symbol}` from `[]{element}` to \
             `...{element}`, but {user} added the call `{call}` at line {line}"
        ),
    }
}

/// Exactly one finding, of any kind, in both side orders.
fn found(files: &[File], path: &str, change: (usize, &str), call: (&str, usize)) {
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

/// `F(xs []element)`, which becomes `F(xs ...element)`.
fn spread(decls: &str, element: &str) -> File {
    retyped(decls, &format!("xs []{element}"), &format!("xs ...{element}"))
}

fn ints() -> File {
    spread("", "int")
}

/// The line of the call in the file of [`calls`].
const LINE: usize = 6;

/// `a/b.go`, to which one side adds `func g() { .. }`.
fn in_package(func: &str) -> File {
    let base = "package a\n\nfunc g() {}\n";
    file("a/b.go", base, base, &format!("package a\n\n{func}\n"))
}

/// The bead's case, word for word.
fn bead_case() -> Vec<File> {
    let slice = "package a\n\nfunc Sum(xs []int) int { return len(xs) }\n";
    let variadic = "package a\n\nfunc Sum(xs ...int) int { return len(xs) }\n";
    let base = "package b\n\nvar B = 0\n";
    let user =
        "package b\n\nimport \"ex.com/m/a\"\n\nfunc F() int { return a.Sum([]int{1, 2}) }\n";
    vec![
        same("go.mod", "module ex.com/m\n\ngo 1.22\n"),
        file("a/a.go", slice, variadic, slice),
        file("b/b.go", base, base, user),
    ]
}

#[test]
fn the_beads_case_is_reported_once() {
    let mut files = bead_case();
    let call = "a.Sum([]int{1, 2})";
    let merged = merged_all("bead", &files);
    for side in SIDES {
        let all = check_merge(&versions(&files, &merged, side));
        assert_eq!(all, [finding("b/b.go", "Sum", (1, "int"), (call, 5), side)]);
    }
    let all = check_merge(&versions(&files, &merged, MergeSide::Ours));
    assert_eq!(
        all[0].message,
        "ours changed parameter 1 of `Sum` from `[]int` to `...int`, but theirs added the call \
         `a.Sum([]int{1, 2})` at line 5"
    );
    // The line is that of the call, not of the first mention.
    let b = &mut files[2];
    b.user = b.user.replace("func F()", "// F calls Sum.\nfunc F()");
    let merged = merged_all("mention", &files);
    for side in SIDES {
        let all = check_merge(&versions(&files, &merged, side));
        assert_eq!(all, [finding("b/b.go", "Sum", (1, "int"), (call, 6), side)]);
    }
}

#[test]
fn every_clear_element_is_reported() {
    for (decls, element, call) in [
        ("", "int", "a.F([]int{})"),
        ("", "string", "a.F([]string{\"x\"})"),
        ("", "*int", "a.F([]*int{nil})"),
        ("type T struct{}", "T", "a.F([]a.T{{}})"),
        ("type T struct{}", "*T", "a.F([]*a.T{})"),
        ("type T map[string]int", "T", "a.F([]a.T{})"),
        ("type T int", "T", "a.F([]a.T{1})"),
        ("", "int", "a.F(([]int{1}))"),
    ] {
        let files = [go_mod(), spread(decls, element), calls(call)];
        found(&files, "b/b.go", (1, element), (call, LINE));
    }
}

#[test]
fn every_way_to_write_the_function_is_reported() {
    for (old, new, index, call) in [
        ("[]int", "...int", 1, "a.F([]int{1})"),
        ("xs []int", "ys ...int", 1, "a.F([]int{1})"),
        ("xs []int", "\n\txs ...int,\n", 1, "a.F([]int{1})"),
        ("n int, xs []int", "n int, xs ...int", 2, "a.F(1, []int{1})"),
        ("a, b []int", "a []int, b ...int", 2, "a.F(nil, []int{1})"),
    ] {
        let files = [retyped("", old, new), calls(call)];
        found(&files, "b/b.go", (index, "int"), (call, LINE));
    }
}

#[test]
fn every_way_to_write_the_call_is_reported() {
    let b = calls_through("x \"t/a\"", "x.F([]int{1})");
    found(&[ints(), b], "b/b.go", (1, "int"), ("x.F([]int{1})", LINE));
    // A valid call comes first.
    let b = calls("a.F([]int{1}...)\n\ta.F([]int{1})");
    found(&[ints(), b], "b/b.go", (1, "int"), ("a.F([]int{1})", LINE + 1));
    // The start of a call of several lines.
    let b = calls("a.F([]int{\n\t\t1,\n\t})");
    found(&[ints(), b], "b/b.go", (1, "int"), ("a.F(...)", LINE));
    // In the package itself.
    let b = in_package("func g() {\n\tF([]int{1})\n}");
    found(&[ints(), b], "a/b.go", (1, "int"), ("F([]int{1})", 4));
    let b = in_package("func g() {\n\tF([]*T{})\n}");
    let a = spread("type T struct{}", "*T");
    found(&[a, b], "a/b.go", (1, "*T"), ("F([]*T{})", 4));
}

#[test]
fn a_spread_slice_is_quiet() {
    quiet("spread", &[ints(), calls("a.F([]int{1, 2}...)")]);
    let b = in_package("func g() {\n\tF([]int{1}...)\n}");
    quiet("spread in the package", &[ints(), b]);
}

#[test]
fn an_empty_interface_is_quiet() {
    for element in ["any", "interface{}"] {
        let call = format!("a.F([]{element}{{1}})");
        quiet(element, &[spread("", element), calls(&call)]);
        // From another type.
        let a = retyped("", "xs []int", &format!("xs ...{element}"));
        quiet(element, &[a, calls("a.F([]int{1})")]);
    }
}

#[test]
fn a_type_parameter_is_quiet() {
    let generic = |params: &str| format!("package a\n\nfunc F[E any]({params}) {{}}\n");
    let (old, new) = (generic("xs []E"), generic("xs ...E"));
    let a = file("a/a.go", &old, &new, &old);
    quiet("a type parameter", &[a, calls("a.F([]int{1})")]);
    let old = "package a\n\nfunc F(xs []int) {}\n";
    let a = file("a/a.go", old, &new, old);
    quiet("a new type parameter", &[a, calls("a.F([]int{1})")]);
}

#[test]
fn a_variable_is_quiet() {
    quiet("a variable", &[ints(), calls("xs := []int{1}\n\ta.F(xs)")]);
}

#[test]
fn a_call_result_is_quiet() {
    for call in ["a.F(append([]int{1}, 2))", "a.F(func() []int { return nil }())"] {
        quiet(call, &[ints(), calls(call)]);
    }
}

#[test]
fn an_element_that_may_take_the_slice_is_quiet() {
    for (decls, element, call) in [
        // `T` is a slice of itself, so it takes the literal.
        ("type T []T", "T", "a.F([]a.T{})"),
        ("type T U\n\ntype U []T", "T", "a.F([]a.T{})"),
        ("", "error", "a.F([]error{})"),
        ("type I interface{}", "I", "a.F([]a.I{1})"),
        ("type T = any", "T", "a.F([]a.T{1})"),
        // Not shown in the merge.
        ("", "T", "a.F([]a.T{})"),
        ("import \"t/c\"", "c.T", "a.F([]c.T{})"),
        ("", "[]int", "a.F([][]int{})"),
    ] {
        quiet(call, &[spread(decls, element), calls(call)]);
    }
    let a = retyped("", "xs []int", "xs ...[]int");
    quiet("a slice of slices", &[a, calls("a.F([]int{1})")]);
}

#[test]
fn another_change_or_literal_is_quiet() {
    for (old, new, call) in [
        ("xs []int", "xs ...string", "a.F([]int{1})"),
        ("xs ...int", "xs []int", "a.F(1)"),
        ("xs ...int", "xs ...string", "a.F(1)"),
        ("xs [2]int", "xs ...int", "a.F([2]int{})"),
        ("xs [2]int", "xs ...int", "a.F([...]int{1, 2})"),
        ("xs [][]int", "xs ...[]int", "a.F([][]int{})"),
        ("xs []byte", "xs ...byte", "a.F([]byte(\"x\"))"),
        ("xs []byte", "xs ...byte", "a.F([]uint8{1})"),
        ("xs []int", "xs ...int", "a.F(nil)"),
    ] {
        quiet(&format!("{old} to {new}: {call}"), &[retyped("", old, new), calls(call)]);
    }
}

#[test]
fn a_shadowed_type_is_quiet() {
    let import = |decl: &str| {
        let user = format!(
            "package b\n\nimport \"t/a\"\n\n{decl}\n\nfunc Z() int {{\n\ta.F([]int{{}})\n\treturn 0\n}}\n"
        );
        file("b/b.go", Z, Z, &user)
    };
    quiet("the caller's int", &[ints(), import("type int string")]);
    quiet("a local int", &[ints(), calls("type int string\n\ta.F([]int{})")]);
    // Both packages compile on the side that adds the call only with Go's `int`.
    let own = spread("type int struct{}", "int");
    quiet("the package's int", &[own, calls("a.F([]int{})")]);
    let t = || spread("type T struct{}", "T");
    for func in [
        "func g() {\n\ttype T struct{}\n\tF([]T{})\n}",
        "func g[T any]() {\n\tF([]T{})\n}",
    ] {
        quiet(func, &[t(), in_package(func)]);
    }
}

#[test]
fn an_unclear_function_is_quiet() {
    let tag = |text: &str| format!("//go:build linux\n\n{text}");
    let a = ints();
    let a = file("a/a.go", &tag(&a.base), &tag(&a.changer), &tag(&a.user));
    quiet("a build constraint", &[a, calls("a.F([]int{1})")]);
    let method = |ty: &str| format!("package a\n\ntype T struct{{}}\n\nfunc (T) F(xs {ty}) {{}}\n");
    let a = file("a/a.go", &method("[]int"), &method("...int"), &method("[]int"));
    quiet("a method", &[a, calls("a.T{}.F([]int{1})")]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = calls("a.F([]int{1})").user;
    quiet("one side did both", &[ints(), file("b/b.go", Z, &used, Z)]);
    quiet("the call is in base", &[ints(), same("b/b.go", &used)]);
    let left = same("c/c.go", &used.replace("package b", "package c"));
    quiet("the changing side has a call", &[ints(), calls("a.F([]int{1})"), left]);
    quiet("the wrong type before", &[ints(), calls("a.F([]string{})")]);
    quiet("variadic in base", &[same("a/a.go", &ints().changer), calls("a.F([]int{1})")]);
    let mut both = ints();
    both.user = both.changer.clone();
    quiet("both changed it", &[both, calls("a.F([]int{1})")]);
}
