//! A type parameter's constraint that one side narrows in Go, and a use with a
//! type argument that only the old one allows, added by the other side (bead
//! yonk-1lp83.327).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that narrows the
/// constraint and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrowed: String,
    user: String,
}

const SUM: &str = "package a\n\ntype Num interface{ ~int | ~string }\n\n\
                   func Sum[T Num](x T) T { return x }\n";
const SET: &str = "package a\n\ntype Set[T any] struct{ V T }\n";
const MAIN: &str = "package main\n\nfunc main() {}\n";

fn file(path: &'static str, base: &str, narrowed: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        narrowed: narrowed.to_string(),
        user: user.to_string(),
    }
}

/// A file that neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file that one side changes by replacing `old` by `new`.
fn edit(path: &'static str, base: &str, old: &str, new: &str) -> File {
    let narrowed = base.replace(old, new);
    assert_ne!(base, narrowed);
    file(path, base, &narrowed, base)
}

fn go_mod() -> File {
    same("go.mod", "module m\n\ngo 1.21\n")
}

/// `a/a.go`, where one side narrows the interface of `Sum`.
fn sum() -> File {
    edit("a/a.go", SUM, "~int | ~string", "~int")
}

/// `a/a.go`, where one side narrows the constraint of `Set`.
fn set() -> File {
    edit("a/a.go", SET, "T any", "T comparable")
}

/// `u.go`, which the other side fills with `body` after an import of `m/a`.
fn user(body: &str) -> File {
    let text = format!("package main\n\nimport \"m/a\"\n\n{body}\n");
    let text = match body.contains("func main()") {
        true => text,
        false => format!("{text}\nfunc main() {{}}\n"),
    };
    file("u.go", MAIN, MAIN, &text)
}

/// A new file of `package a` with `body`.
fn new(path: &'static str, body: &str) -> File {
    file(path, "", "", &format!("package a\n\n{body}\n"))
}

/// Git's merged texts, the same in both side orders, after checking that every
/// version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merge = |f: &File, ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let merged = files.iter().map(|f| {
        let text = merge(f, &f.narrowed, &f.user);
        assert_eq!(text, merge(f, &f.user, &f.narrowed), "{name}");
        if let Some(lang) = Language::from_path(Path::new(f.path)) {
            for src in [&f.base, &f.narrowed, &f.user, &text] {
                let parsed = parse_entities(lang, src);
                assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
            }
        }
        text
    });
    merged.collect()
}

/// Every finding, of any kind, when `side` narrows the constraint.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.narrowed, &f.user),
                MergeSide::Theirs => (&f.user, &f.narrowed),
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
    check_merge(&versions)
}

/// Exactly one finding, on `used` (like `a.Sum`) with `arg` in `path`, in both
/// side orders.
fn found(name: &str, files: &[File], path: &str, used: &str, arg: &str) {
    let merged = merged_all(name, files);
    let symbol = used.rsplit('.').next().unwrap();
    for (side, narrows, uses) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!(
                "{narrows} narrowed the constraint of `T` in `{symbol}`, which no longer allows \
                 `{arg}`, but {uses} added a use of `{used}` with `{arg}`"
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// `quiet`, after checking that the same files with `sure` for `unsure` are
/// reported: only that difference decides.
fn quiet_but_for(name: &str, files: &[File], unsure: &str, sure: &str) {
    quiet(name, files);
    let swap = |t: &String| t.replace(unsure, sure);
    let files: Vec<File> = files
        .iter()
        .map(|f| File {
            path: f.path,
            base: swap(&f.base),
            narrowed: swap(&f.narrowed),
            user: swap(&f.user),
        })
        .collect();
    let merged = merged_all(name, &files);
    let all = findings(&files, &merged, MergeSide::Ours);
    assert_eq!(all.len(), 1, "{name} with {sure}: {all:?}");
}

#[test]
fn the_beads_cases_are_reported_once() {
    let plain = [go_mod(), sum(), user("func main() { a.Sum(\"x\") }")];
    found("go-constraint", &plain, "u.go", "a.Sum", "string");
    let explicit = [go_mod(), sum(), user("func main() { a.Sum[string](\"x\") }")];
    found("go-constraint-explicit", &explicit, "u.go", "a.Sum", "string");
    let named = [
        go_mod(),
        set(),
        user("var s a.Set[[]string]\n\nfunc main() { _ = s }"),
    ];
    found("go-constraint-named", &named, "u.go", "a.Set", "[]string");
    for files in [plain, explicit, named] {
        let merged = merged_all("kind", &files);
        for f in findings(&files, &merged, MergeSide::Theirs) {
            // `yonk check` exits 2 on every kind but this one.
            assert_ne!(f.kind, FindingKind::BothEdited);
        }
    }
}

#[test]
fn every_incomparable_argument_is_reported() {
    for (body, arg) in [
        ("var s a.Set[map[string]int]", "map[string]int"),
        ("var s a.Set[func(int) int]", "func(int) int"),
        ("var s a.Set[[2][]string]", "[2][]string"),
        ("var s *a.Set[[]Local]\n\ntype Local int", "[]Local"),
        ("func use(s ...a.Set[[]int]) {}", "[]int"),
        ("func use() { _ = a.Set[[]int]{} }", "[]int"),
        ("func use() { _ = new(a.Set[[]int]) }", "[]int"),
        ("type Use struct{ a.Set[[]int] }", "[]int"),
        ("type Use = a.Set[[]int]", "[]int"),
        // Two uses in one file are one finding.
        ("var s, t a.Set[[]int]\n\nvar u a.Set[[]int]", "[]int"),
    ] {
        found(body, &[go_mod(), set(), user(body)], "u.go", "a.Set", arg);
    }
}

#[test]
fn every_way_to_call_a_function_is_reported() {
    for (body, arg) in [
        ("var s = a.Sum[string]", "string"),
        ("var s = a.Sum(`x`)", "string"),
        ("var s = a.Sum(\n\t\"x\", // why\n)", "string"),
    ] {
        found(body, &[go_mod(), sum(), user(body)], "u.go", "a.Sum", arg);
    }
    let any = "package a\n\nfunc Sum[T any](n int, x, y T) T { return x }\n";
    for (new, args, arg) in [
        ("T comparable", "1, []int{1}, []int{}", "[]int"),
        ("T comparable", "1, map[int]int{}, map[int]int{}", "map[int]int"),
        ("T comparable", "1, func() {}, func() {}", "func()"),
        ("T ~int | ~string", "1, true, false", "bool"),
        ("T ~int | ~string", "1, 1.5, 2.5", "float64"),
        ("T ~int | ~string", "1, 'a', 'b'", "rune"),
        ("T ~int | ~string", "1, 1i, 2i", "complex128"),
        ("T ~int | ~string", "1, []int{}, []int{}", "[]int"),
        ("T ~string", "1, 1, 2", "int"),
        ("T interface{ string }", "1, true, true", "bool"),
    ] {
        let body = format!("func use() {{ a.Sum({args}) }}");
        let files = [go_mod(), edit("a/a.go", any, "T any", new), user(&body)];
        found(&format!("{new}: {args}"), &files, "u.go", "a.Sum", arg);
    }
}

#[test]
fn the_constraint_and_the_use_are_found_where_they_are() {
    let inline = "package a\n\nfunc Sum[T ~int | ~string](x T) T { return x }\n";
    let inline = edit("a/a.go", inline, " | ~string", "");
    let x = || user("func main() { a.Sum(\"x\") }");
    found("inline", &[go_mod(), inline, x()], "u.go", "a.Sum", "string");

    let group = "package a\n\ntype (\n\tNum interface {\n\t\t~int | ~string\n\t}\n)\n\n\
                 func Sum[T Num](x T) T { return x }\n";
    let group = edit("a/a.go", group, " | ~string", "");
    found("group", &[go_mod(), group, x()], "u.go", "a.Sum", "string");

    // `Sum` is in a file that neither side changes.
    let num = "package a\n\ntype Num interface{ ~int | ~string }\n";
    let files = [
        go_mod(),
        edit("a/num.go", num, " | ~string", ""),
        same("a/a.go", "package a\n\nfunc Sum[T Num](x T) T { return x }\n"),
        x(),
    ];
    found("another file", &files, "u.go", "a.Sum", "string");

    let own = new("a/b.go", "var use = Sum(\"x\")");
    found("no go.mod", &[sum(), own], "a/b.go", "Sum", "string");
    let own = new("a/b.go", "var use Set[[]int]");
    found("own type", &[set(), own], "a/b.go", "Set", "[]int");

    let alias = file(
        "u.go",
        MAIN,
        MAIN,
        "package main\n\nimport s \"m/a\"\n\nfunc main() { s.Sum(\"x\") }\n",
    );
    found("alias", &[go_mod(), sum(), alias], "u.go", "s.Sum", "string");

    let two = "package a\n\ntype Set[K comparable, T any] struct{ V T }\n";
    let files = [
        go_mod(),
        edit("a/a.go", two, "T any", "T comparable"),
        user("var s a.Set[string, []int]"),
    ];
    found("second parameter", &files, "u.go", "a.Set", "[]int");
}

#[test]
fn an_unclear_constraint_is_quiet() {
    let run = |name: &str, old: &str, new: &str, more: &str| {
        let base = format!(
            "package a\n\n{more}type Num interface {{\n\t{old}\n}}\n\n\
             func Sum[T Num](x T) T {{ return x }}\n"
        );
        let files = [
            go_mod(),
            edit("a/a.go", &base, old, new),
            user("var s = a.Sum[string]"),
        ];
        quiet(name, &files);
    };
    run("a method", "~int | ~string", "~int\n\tLen() int", "");
    run(
        "embedded interface",
        "~int | ~string",
        "Int",
        "type Int interface{ ~int }\n\n",
    );
    run("two elements", "~int | ~string", "~int\n\t~int | ~string", "");
    run("a named type", "~int | ~string", "~int | Str", "type Str string\n\n");
    let imported = "package a\n\nimport \"x/c\"\n\nfunc Sum[T interface{ c.All }](x T) T { return x }\n";
    let imported = edit("a/a.go", imported, "interface{ c.All }", "c.Int");
    let use_it = || user("var s = a.Sum[string]");
    quiet("another package's", &[go_mod(), imported, use_it()]);
    // `Num` is in no file of the merge.
    let unseen = "package a\n\nfunc Sum[T any](x T) T { return x }\n";
    let unseen = edit("a/a.go", unseen, "T any", "T Num");
    quiet("not in the merge", &[go_mod(), unseen, use_it()]);
}

#[test]
fn an_unclear_basic_argument_is_quiet() {
    for body in [
        "type Str string\n\nvar s = a.Sum[Str]",
        "type Str = string\n\nvar s = a.Sum[Str]",
        "func use[S string](x S) { a.Sum[S](x) }",
        "func use(x string) { a.Sum(x) }",
        "var s = a.Sum(\"x\" + \"y\")",
        "import \"x/c\"\n\nvar s = a.Sum[c.Str]",
    ] {
        quiet(body, &[go_mod(), sum(), user(body)]);
    }
}

#[test]
fn an_argument_that_may_be_comparable_is_quiet() {
    for arg in [
        "any",
        "error",
        "interface{ Len() int }",
        "struct{ x []int }",
        "struct{ x Local }",
        "[2]Local",
        "[2]struct{ x int }",
        "*[]int",
        "chan []int",
        "Local",
        "string",
    ] {
        let body = format!("type Local int\n\nvar s a.Set[{arg}]");
        quiet(arg, &[go_mod(), set(), user(&body)]);
    }
    let param = "func use[S any]() { var s a.Set[S]; _ = s }";
    quiet(param, &[go_mod(), set(), user(param)]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let use_it = || user("var s = a.Sum[string]");
    let one_side = File {
        narrowed: use_it().user,
        user: MAIN.to_string(),
        ..use_it()
    };
    quiet("one side did both", &[go_mod(), sum(), one_side]);
    let left = "package c\n\nimport \"m/a\"\n\nvar C = a.Sum(\"x\")\n";
    let broken = [go_mod(), sum(), same("c/c.go", left), use_it()];
    quiet("already broken", &broken);
    let own = same("a/c.go", "package a\n\nvar C = Sum(\"x\")\n");
    quiet("already broken inside", &[go_mod(), sum(), own, use_it()]);
    let both = File {
        user: sum().narrowed,
        ..sum()
    };
    quiet("both narrowed it", &[go_mod(), both, use_it()]);
    // The use was in base, and the other side only edits around it.
    let pad = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";
    let base = format!("package b\n\nimport \"m/a\"\n\nvar B = a.Sum(\"x\")\n{pad}");
    let edited = |more: &str| {
        let user = format!("{base}\n{more}\n");
        file("b/b.go", &base, &base.replace("\"x\"", "1"), &user)
    };
    let files = [go_mod(), sum(), edited("func more() {}")];
    quiet("no use added", &files);
    let files = [go_mod(), sum(), edited("var C = a.Sum(\"y\")")];
    found("one more use", &files, "b/b.go", "a.Sum", "string");
}

#[test]
fn a_constraint_that_still_allows_the_argument_is_quiet() {
    let int = SUM.replace(" | ~string", "");
    let widened = edit("a/a.go", &int, "~int", "~int | ~uint");
    let files = [go_mod(), widened, user("var s = a.Sum[int]")];
    quiet("widened", &files);
    quiet("still allowed", &[go_mod(), sum(), user("var s = a.Sum(1)")]);
    let bytes = "package a\n\nfunc Sum[T ~uint8 | ~string](x T) T { return x }\n";
    let bytes = edit("a/a.go", bytes, " | ~string", "");
    quiet("byte", &[go_mod(), bytes, user("var s = a.Sum[byte]")]);
    let renamed = edit("a/a.go", SET, "[T any] struct{ V T }", "[E any] struct{ V E }");
    quiet("renamed", &[go_mod(), renamed, user("var s a.Set[[]int]")]);
}

#[test]
fn a_number_where_one_exact_type_is_left_is_quiet() {
    let base = "package a\n\nfunc Sum[T interface{ int | int32 | float64 }](x T) T { return x }\n";
    let narrow = || edit("a/a.go", base, "int | int32 | float64", "float64");
    for arg in ["1", "'a'"] {
        let body = format!("var s = a.Sum({arg})");
        let files = [go_mod(), narrow(), user(&body)];
        quiet_but_for(arg, &files, "interface{ float64 }", "interface{ ~float64 }");
    }
    // Written, it is no longer inferred.
    let files = [go_mod(), narrow(), user("var s = a.Sum[int](1)")];
    found("written", &files, "u.go", "a.Sum", "int");
}

#[test]
fn a_call_that_does_not_surely_decide_the_type_is_quiet() {
    for (params, call) in [
        ("x []T", "a.Sum([]string{\"x\"})"),
        ("x ...T", "a.Sum(\"x\")"),
        ("x T, f func(T)", "a.Sum(\"x\", nil)"),
        ("x, y T", "a.Sum(\"x\", v)"),
        ("x int", "a.Sum(1)"),
    ] {
        let base = format!("package a\n\nfunc Sum[T ~int | ~string]({params}) {{}}\n");
        let body = format!("var v = \"v\"\n\nfunc use() {{ {call} }}");
        let files = [
            go_mod(),
            edit("a/a.go", &base, " | ~string", ""),
            user(&body),
        ];
        quiet(params, &files);
    }
    let two = "package a\n\nfunc Sum[T ~int | ~string, U any](x T) (u U) { return }\n";
    let files = [
        go_mod(),
        edit("a/a.go", two, " | ~string", ""),
        user("var s int = a.Sum(\"x\")"),
    ];
    quiet("two type parameters", &files);
}

#[test]
fn a_shadowed_name_is_quiet() {
    for body in [
        "type T struct{ Sum func(string) }\n\nfunc use(a T) { a.Sum(\"x\") }",
        "type T struct{ Sum func(string) }\n\nfunc use(t T) {\n\ta := t\n\ta.Sum(\"x\")\n}",
        "type string int\n\nvar s = a.Sum[string]",
        "func use[string int](x string) { a.Sum[string](x) }",
        "type Box[T any] struct{}\n\nfunc (b Box[string]) Get(x string) { _ = a.Sum[string] }",
    ] {
        quiet(body, &[go_mod(), sum(), user(body)]);
    }
    let elsewhere = same("t.go", "package main\n\ntype string int\n");
    let files = [go_mod(), sum(), elsewhere, user("var s = a.Sum[string]")];
    quiet("in another file", &files);
    let local = new("a/b.go", "func use() {\n\tSum := func(x string) {}\n\tSum(\"x\")\n}");
    quiet("a local function", &[sum(), local]);
    let any = edit(
        "a/a.go",
        &format!("{SET}\ntype any interface{{ Len() int }}\n"),
        "T any",
        "T comparable",
    );
    quiet("own any", &[go_mod(), any, user("var s a.Set[[]int]")]);
}

#[test]
fn anything_uncertain_is_quiet() {
    let tagged = |f: File| File {
        base: format!("//go:build linux\n\n{}", f.base),
        narrowed: format!("//go:build linux\n\n{}", f.narrowed),
        user: format!("//go:build linux\n\n{}", f.user),
        ..f
    };
    let use_it = || user("var s = a.Sum[string]");
    quiet("tagged declaration", &[go_mod(), tagged(sum()), use_it()]);
    quiet("tagged use", &[go_mod(), sum(), tagged(use_it())]);
    let other = same("a/c_linux.go", "package a\n");
    quiet("file for one system", &[go_mod(), sum(), other, use_it()]);
    let twice = same("a/c.go", "package a\n\nfunc Sum[T any](x T) T { return x }\n");
    let merged = merged_all("twice", &[go_mod(), sum(), twice.clone(), use_it()]);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(&[go_mod(), sum(), twice.clone(), use_it()], &merged, side);
        assert!(all.iter().all(|f| !f.message.contains("narrowed")), "{all:?}");
    }
    quiet("no go.mod", &[sum(), use_it()]);
    let path = use_it().user.replace("\"m/a\"", "\"x/a\"");
    let elsewhere = File {
        user: path,
        ..use_it()
    };
    quiet("another import path", &[go_mod(), sum(), elsewhere]);
    let template = same("a/t.go.tmpl", "package a\n\ntype {{.Name}} int\n");
    quiet("template", &[go_mod(), sum(), use_it(), template]);

    let files = [go_mod(), sum(), use_it()];
    let mut merged = merged_all("unparsable", &files);
    merged[2].push_str("func (\n");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}
