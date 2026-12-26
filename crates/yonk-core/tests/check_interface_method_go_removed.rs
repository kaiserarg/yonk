//! A method that one side removes from a Go interface, and a call of it on a
//! value of that type that the other side adds (bead yonk-1lp83.359).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that removes the
/// method and on the side that adds the call.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removed: String,
    added: String,
}

const H: &str = "package b

type I interface {
	Run()
	Stop()
}

type D struct{}

func (D) Stop() {}
";
const B: &str = "package b

func Z() int { return 0 }
";
const GET: &str = "
func Get() I { return nil }
";
const CALL: &str = "
func S(i I) { i.Stop() }
";
const GET_CALL: &str = "
func S() { Get().Stop() }
";
const MAIN: &str = "package main

import \"m/b\"

func main() { b.Z() }
";

fn file(path: &'static str, base: &str, removed: &str, added: &str) -> File {
    File {
        path,
        base: base.to_string(),
        removed: removed.to_string(),
        added: added.to_string(),
    }
}

/// A file that no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `text` without the interface's method.
fn gone(text: &str) -> String {
    let out = text.replacen("\tStop()\n", "", 1);
    assert_ne!(out, text);
    out
}

/// `b/h.go` with `tail`, where one side removes `Stop` from `I`.
fn h(tail: &str) -> File {
    let base = format!("{H}{tail}");
    file("b/h.go", &base, &gone(&base), &base)
}

/// `b/b.go`, to which one side appends `tail`.
fn b(tail: &str) -> File {
    file("b/b.go", B, B, &format!("{B}{tail}"))
}

fn at(path: &'static str, f: File) -> File {
    File { path, ..f }
}

/// The file with every version changed by `edit`.
fn each(f: File, edit: impl Fn(&str) -> String) -> File {
    File {
        path: f.path,
        base: edit(&f.base),
        removed: edit(&f.removed),
        added: edit(&f.added),
    }
}

/// The file behind a build tag.
fn tagged(f: File) -> File {
    each(f, |text| format!("//go:build linux\n\n{text}"))
}

/// Git's merged texts, the same in both side orders, after checking that
/// every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let lang = Language::from_path(Path::new("b.go")).unwrap();
    files
        .iter()
        .map(|f| {
            let merge = |ours: &str, theirs: &str| {
                let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                m.text
            };
            let text = merge(&f.removed, &f.added);
            assert_eq!(text, merge(&f.added, &f.removed), "{name}");
            for src in [&f.base, &f.removed, &f.added, &text] {
                if f.path.ends_with(".go") {
                    let parsed = parse_entities(lang, src);
                    assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
                }
            }
            text
        })
        .collect()
}

/// Every finding, of any kind, when `side` removes the method.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.removed, &f.added),
                MergeSide::Theirs => (&f.added, &f.removed),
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

/// Exactly one finding, in `path` on the call `shown`, in both side orders.
/// `yonk check` exits 2 on every kind of finding but `BothEdited`.
fn assert_found(name: &str, files: &[File], path: &str, shown: &str) {
    let merged = merged_all(name, files);
    for (side, remover, adder) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "I.Stop".to_string(),
            side: Some(side),
            message: format!(
                "{remover} removed the method `Stop` from the interface `I`, \
                 but {adder} added the call `{shown}` on a value of that type"
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        let merged = merged_all(name, &files);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn the_two_smallest_cases_are_reported_once() {
    let go_mod = || same("go.mod", "module m\n\ngo 1.22\n");
    let main = || same("main.go", MAIN);
    let files = [go_mod(), h(""), b(CALL), main()];
    assert_found("go-iface-method-gone", &files, "b/b.go", "i.Stop()");
    let files = [go_mod(), h(GET), b(GET_CALL), main()];
    assert_found("go-iface-method-call", &files, "b/b.go", "Get().Stop()");
}

#[test]
fn every_readable_call_on_a_variable_is_reported() {
    for (name, tail) in [
        ("local variable", "\nfunc S() {\n\tvar i I\n\ti.Stop()\n}\n"),
        (
            "with a value",
            "\nfunc S() {\n\tvar i I = nil\n\ti.Stop()\n}\n",
        ),
        ("package variable", "\nvar i I\n\nfunc S() { i.Stop() }\n"),
        ("declared below", "\nfunc S() { i.Stop() }\n\nvar i I\n"),
        ("two names", "\nfunc S(j, i I) { i.Stop() }\n"),
        (
            "named result",
            "\nfunc S() (i I) {\n\ti.Stop()\n\treturn\n}\n",
        ),
        ("closure", "\nvar S = func(i I) { i.Stop() }\n"),
        ("deferred", "\nfunc S(i I) {\n\tdefer i.Stop()\n}\n"),
        (
            "two calls",
            "\nfunc S(i I) {\n\ti.Stop()\n\ti.Stop()\n}\n",
        ),
        (
            "after an inner variable",
            "\nfunc S(i I) {\n\t{\n\t\ti := D{}\n\t\ti.Stop()\n\t}\n\ti.Stop()\n}\n",
        ),
        (
            "before a type switch",
            "\nfunc S(i I) {\n\ti.Stop()\n\tswitch i := i.(type) {\n\tcase interface{ Stop() }:\n\t\ti.Stop()\n\t}\n}\n",
        ),
    ] {
        assert_found(name, &[h(""), b(tail)], "b/b.go", "i.Stop()");
    }
}

#[test]
fn every_readable_call_on_a_result_is_reported() {
    let named = "\nfunc Get() (i I) { return nil }\n";
    let in_parens = "\nfunc Get() (I) { return nil }\n";
    for (name, get) in [("named", named), ("parentheses", in_parens)] {
        assert_found(name, &[h(get), b(GET_CALL)], "b/b.go", "Get().Stop()");
    }
    let get = "\nfunc Get(n ...int) I { return nil }\n";
    let call = "\nfunc S() { Get(1).Stop() }\n";
    assert_found("argument", &[h(get), b(call)], "b/b.go", "Get(1).Stop()");
    let call = "\nfunc S() {\n\tGet(\n\t\t1,\n\t).Stop()\n}\n";
    let shown = "Get(...).Stop(...)";
    assert_found("lines", &[h(get), b(call)], "b/b.go", shown);
    let new = format!("{GET}{GET_CALL}");
    assert_found("new function", &[h(""), b(&new)], "b/b.go", "Get().Stop()");
}

#[test]
fn every_way_to_remove_the_method_is_reported() {
    let base = H.replace("{\n\tRun()\n\tStop()\n}", "interface{ Run(); Stop() }");
    let base = base.replace("interface interface", "interface");
    let removed = base.replace("Run(); Stop()", "Run()");
    let one_line = file("b/h.go", &base, &removed, &base);
    assert_found("one line", &[one_line, b(CALL)], "b/b.go", "i.Stop()");

    let renamed = H.replacen("\tStop()\n", "\tHalt()\n", 1);
    let renamed = file("b/h.go", H, &renamed, H);
    assert_found("renamed", &[renamed, b(CALL)], "b/b.go", "i.Stop()");

    let group = "package b\n\ntype (\n\tN int\n\n\t// I has Stop().\n\tI interface {\n\t\tRun()\n\t\tStop()\n\t}\n)\n\n\
                 type D struct{}\n\nfunc (D) Stop() {}\n";
    let removed = group.replace("\t\tStop()\n", "");
    let group = file("b/h.go", group, &removed, group);
    assert_found("group", &[group, b(CALL)], "b/b.go", "i.Stop()");

    let rest = "package b\n\ntype D struct{}\n\nfunc (D) Stop() {}\n";
    let moved = [
        file("b/h.go", H, rest, H),
        file("b/i.go", "", "package b\n\ntype I interface {\n\tRun()\n}\n", ""),
        b(CALL),
    ];
    assert_found("moved", &moved, "b/b.go", "i.Stop()");
}

#[test]
fn every_layout_of_the_package_is_read() {
    let new = file("b/n.go", "", "", &format!("package b\n{CALL}"));
    assert_found("new file", &[h(""), new], "b/n.go", "i.Stop()");

    let root = [at("h.go", h("")), at("b.go", b(CALL))];
    assert_found("root directory", &root, "b.go", "i.Stop()");

    let pad = "\nfunc pad() {\n\tprintln()\n}\n";
    let base = format!("{H}{pad}");
    let one = file("b/h.go", &base, &gone(&base), &format!("{base}{CALL}"));
    assert_found("one file", &[one], "b/h.go", "i.Stop()");

    let test = [h(""), at("b/b_test.go", b(CALL))];
    assert_found("test file", &test, "b/b_test.go", "i.Stop()");
    let tests = [at("b/h_test.go", h("")), at("b/b_test.go", b(CALL))];
    assert_found("test interface", &tests, "b/b_test.go", "i.Stop()");
}

#[test]
fn an_interface_that_embeds_another_is_not_reported() {
    let embeds = |text: &str| text.replacen("\tRun()\n", "\tRun()\n\tJ\n", 1);
    let j = "\ntype J interface {\n\tStop()\n}\n";
    let k = "\ntype J interface {\n\tHalt()\n}\n";
    not_found(vec![
        ("with the method", vec![each(h(j), embeds), b(CALL)]),
        ("without it", vec![each(h(k), embeds), b(CALL)]),
        (
            "replaced by an embedded one",
            vec![
                file(
                    "b/h.go",
                    &format!("{H}{j}"),
                    &format!("{H}{j}").replacen("\tStop()\n", "\tJ\n", 1),
                    &format!("{H}{j}"),
                ),
                b(CALL),
            ],
        ),
    ]);
}

#[test]
fn a_variable_that_is_bound_again_is_not_reported() {
    let s = "\ntype T interface{ Stop() }\n";
    let body = |body: &str| vec![h(""), b(&format!("{s}\nfunc S(i I) {{\n{body}}}\n"))];
    not_found(vec![
        (
            "type switch",
            body("\tswitch i := i.(type) {\n\tcase T:\n\t\ti.Stop()\n\t}\n"),
        ),
        (
            "type switch on another value",
            vec![
                h(""),
                b("\nfunc S(i I, v any) {\n\tswitch i := v.(type) {\n\tcase D:\n\t\ti.Stop()\n\t}\n}\n"),
            ],
        ),
        (
            "assertion",
            body("\tif i, ok := i.(T); ok {\n\t\ti.Stop()\n\t}\n"),
        ),
        (
            "assertion in a block",
            body("\t{\n\t\ti := i.(T)\n\t\ti.Stop()\n\t}\n"),
        ),
        ("assertion in place", body("\ti.(T).Stop()\n")),
        ("inner variable", body("\t{\n\t\tvar i D\n\t\ti.Stop()\n\t}\n")),
        ("inner parameter", body("\t_ = func(i D) { i.Stop() }\n")),
        (
            "loop variable",
            body("\tfor _, i := range []D{} {\n\t\ti.Stop()\n\t}\n"),
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let used = format!("{B}{CALL}");
    let own = |text: &str| file("b/v.go", "", &format!("package b\n{text}"), "");
    let without = gone(H);
    not_found(vec![
        (
            "the side without the method has a call",
            vec![h(""), own("\nfunc V(i I) { i.Stop() }\n"), b(CALL)],
        ),
        (
            "that call may have another meaning",
            vec![h(""), own("\nfunc V[I T](i I) { i.Stop() }\n\ntype T interface{ Stop() }\n"), b(CALL)],
        ),
        (
            "base lacks the method",
            vec![file("b/h.go", &without, &without, &without), b(CALL)],
        ),
        (
            "both sides remove it",
            vec![file("b/h.go", H, &without, &without), b(CALL)],
        ),
        (
            "all on the side that removes it",
            vec![file("b/h.go", H, &without, H), file("b/b.go", B, &used, B)],
        ),
        (
            "all on the other side",
            vec![file("b/h.go", H, H, &without), b(CALL)],
        ),
        (
            "the call is in base",
            vec![h(""), file("b/b.go", &used, &used, &format!("{used}\nfunc W() {{}}\n"))],
        ),
        ("no removal", vec![same("b/h.go", H), b(CALL)]),
        ("another method", vec![h(""), b("\nfunc S(i I) { i.Run() }\n")]),
    ]);
}

#[test]
fn a_declaration_for_some_builds_is_not_reported() {
    let get = |f: File| vec![h(""), f, b(GET_CALL)];
    let get_file = || same("b/g.go", &format!("package b\n{GET}"));
    not_found(vec![
        ("tagged interface", vec![tagged(h("")), b(CALL)]),
        ("interface by its file name", vec![at("b/h_linux.go", h("")), b(CALL)]),
        ("tagged call", vec![h(""), tagged(b(CALL))]),
        ("call by its file name", vec![h(""), at("b/b_linux.go", b(CALL))]),
        ("tagged function", get(tagged(get_file()))),
        ("function by its file name", get(at("b/g_linux.go", get_file()))),
        (
            "a function for each build",
            vec![
                h(""),
                tagged(get_file()),
                same("b/g_other.go", "//go:build !linux\n\npackage b\n\nfunc Get() D { return D{} }\n"),
                b(GET_CALL),
            ],
        ),
        (
            "interface declared twice",
            vec![
                h(""),
                same("b/i.go", "//go:build ignore\n\npackage b\n\ntype I interface {\n\tStop()\n}\n"),
                b(CALL),
            ],
        ),
        ("a directory that is not built", vec![at("b/testdata/h.go", h("")), at("b/testdata/b.go", b(CALL))]),
    ]);
}

#[test]
fn a_name_with_another_meaning_is_not_reported() {
    let t = "\ntype T interface{ Stop() }\n";
    let with = |tail: &str| vec![h(GET), b(&format!("{t}{tail}"))];
    not_found(vec![
        ("type parameter", with("\nfunc S[I T](i I) { i.Stop() }\n")),
        (
            "type parameter of a receiver",
            with("\ntype Box[X T] struct{}\n\nfunc (Box[I]) S(i I) { i.Stop() }\n"),
        ),
        (
            "local type",
            with("\nfunc S() {\n\ttype I = D\n\tvar i I\n\ti.Stop()\n}\n"),
        ),
        (
            "local function",
            with("\nfunc S() {\n\tGet := func() D { return D{} }\n\tGet().Stop()\n}\n"),
        ),
        (
            "function parameter",
            with("\nfunc S(Get func() D) { Get().Stop() }\n"),
        ),
        (
            "method of another value",
            with("\ntype F struct{}\n\nfunc (F) Get() D { return D{} }\n\nfunc S(f F) { f.Get().Stop() }\n"),
        ),
    ]);
}

#[test]
fn a_type_that_is_not_exactly_the_interface_is_not_reported() {
    let result = |get: &str, call: &str| vec![h(get), b(call)];
    let base = format!("{H}{GET}");
    let to_d = gone(&base).replace("Get() I { return nil }", "Get() D { return D{} }");
    not_found(vec![
        ("another type", vec![h(""), b("\nfunc S(i D) { i.Stop() }\n")]),
        ("variadic", vec![h(""), b("\nfunc S(i ...I) { _ = i }\n\nfunc R(d D) { d.Stop() }\n")]),
        ("pointer", vec![h(""), b("\nfunc S(i *I) { _ = i }\n\nfunc R(d D) { d.Stop() }\n")]),
        ("result of another type", result("\nfunc Get() D { return D{} }\n", GET_CALL)),
        (
            "generic function",
            result("\nfunc Get[I D](n ...I) (i I) { return }\n", "\nfunc S() { D(Get[D]()).Stop() }\n"),
        ),
        (
            "the function returns another type now",
            vec![file("b/h.go", &base, &to_d, &base), b(GET_CALL)],
        ),
        (
            "external test package",
            vec![
                h(""),
                at(
                    "b/b_test.go",
                    each(b("\ntype I interface{ Stop() }\n\nfunc S(i I) { i.Stop() }\n"), |text| {
                        text.replace("package b", "package b_test")
                    }),
                ),
            ],
        ),
        (
            "another directory",
            vec![
                h(""),
                at("c/b.go", b("\ntype I interface{ Stop() }\n\nfunc S(i I) { i.Stop() }\n")),
            ],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let files = [h(""), b(CALL), same("b/x.go", "package b\n")];
    for broken in 0..files.len() {
        let mut merged = merged_all("broken", &files);
        merged[broken].push_str("\nfunc (((\n");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "file {broken}");
        }
    }
}

#[test]
fn a_method_that_nothing_else_has_is_reported_once() {
    let only = |f: File| each(f, |text| text.replace("func (D) Stop() {}\n", ""));
    let files = [only(h("")), b(CALL)];
    let merged = merged_all("only", &files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, &merged, side);
        let seen: Vec<_> = found.iter().map(|f| (f.kind, f.symbol.as_str())).collect();
        assert_eq!(seen, [(FindingKind::BrokenReference, "Stop")], "{side:?}");
    }
}
