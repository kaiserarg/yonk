//! A Go method one side gives a pointer receiver, and a value the other side
//! assigns to an interface with that method (bead yonk-qk4uv), or returns as
//! one (bead yonk-1lp83.78).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// receiver and on the side that adds the assignment.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changer: String,
    user: String,
}

const VALUE: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                     func (c C) Do() {}\n";
const POINTER: &str = "package a\n\ntype I interface{ Do() }\n\ntype C struct{ n int }\n\n\
                       func (c *C) Do() { c.n++ }\n";
/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// `a/a.go`, where one side gives `C.Do` a pointer receiver.
fn receiver() -> File {
    file("a/a.go", VALUE, POINTER, VALUE)
}

/// `a/a.go` with `from` replaced by `to` in every version.
fn receiver_with(from: &str, to: &str) -> File {
    let edit = |text: &str| {
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    };
    file("a/a.go", &edit(VALUE), &edit(POINTER), &edit(VALUE))
}

/// A new file of the side that adds the assignment: `package a` and `body`.
fn new(path: &'static str, body: &str) -> File {
    file(path, "", "", &format!("package a\n\n{body}\n"))
}

/// A file of `package a` that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    let text = format!("package a\n\n{body}\n");
    file(path, &text, &text, &text)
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

/// Every finding, of any kind, when `side` changes the receiver.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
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
        })
        .collect();
    check_merge(&versions)
}

/// The finding on `C.<method>` and `I` in `path`, where `added` says what the
/// other side did.
fn finding(path: &str, method: &str, added: &str, side: MergeSide) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: format!("C.{method}"),
        side: Some(side),
        message: format!(
            "{changer} gave `C.{method}` a pointer receiver, so `C{{}}` no longer implements `I`, \
             but {user} {added}"
        ),
    }
}

/// Exactly one finding on `C.Do` and the assignment `added`, in both side
/// orders.
fn found(name: &str, files: &[File], path: &str, added: &str) {
    found_one(name, files, path, "Do", &format!("added `{added}`"));
}

/// Exactly one finding on `C.Do` and the `value` that `func` returns, in both
/// side orders.
fn found_return(name: &str, files: &[File], path: &str, func: &str, value: &str) {
    let added = format!("made `{func}` return `{value}` as `I`");
    found_one(name, files, path, "Do", &added);
}

/// Exactly one finding on `C.<method>`, in both side orders.
fn found_one(name: &str, files: &[File], path: &str, method: &str, added: &str) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want = [finding(path, method, added, side)];
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// No finding of this check. Another check may report the merge.
fn not_ours(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(files, &merged, side);
        let any = all.iter().any(|f| f.message.contains("pointer receiver"));
        assert!(!any, "{name} ({side:?}): {all:?}");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [receiver(), new("a/b.go", "var X I = C{}")];
    found("bead", &files, "a/b.go", "var X I = C{}");
    let all = findings(&files, &merged_all("bead", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs gave `C.Do` a pointer receiver, so `C{}` no longer implements `I`, \
         but ours added `var X I = C{}`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_way_to_write_the_assignment_is_reported() {
    let long = format!("var X I = C{{n: 1{}}}", " + 1".repeat(20));
    for (body, added) in [
        ("var _ I = C{n: 1}", "var _ I = C{n: 1}"),
        ("var X I = (C{})", "var X I = C{}"),
        ("var (\n\ta int\n\tX I = C{}\n)", "var X I = C{}"),
        ("func f() {\n\tvar x I = C{}\n\tx.Do()\n}", "var x I = C{}"),
        ("var p, X I = nil, C{}", "var X I = C{}"),
        ("var X I = C{\n\tn: 1,\n}", "var X I = C{...}"),
        (&long, "var X I = C{...}"),
        // Two in one file are one finding.
        ("var X I = C{}\n\nvar Y I = C{n: 2}", "var X I = C{}"),
    ] {
        found(body, &[receiver(), new("a/b.go", body)], "a/b.go", added);
    }
}

#[test]
fn the_declarations_may_be_in_any_changed_file() {
    let added = "var X I = C{}";
    let one = file(
        "a/a.go",
        &format!("{VALUE}{PAD}"),
        &format!("{POINTER}{PAD}"),
        &format!("{VALUE}{PAD}\n{added}\n"),
    );
    found("one file", std::slice::from_ref(&one), "a/a.go", added);
    let root = File { path: "a.go", ..one };
    found("no directory", &[root], "a.go", added);
    let c = receiver_with("type I interface{ Do() }\n\n", "");
    let iface = new("a/b.go", "type I interface{ Do() }\n\nvar X I = C{}");
    found("a new interface", &[c, iface], "a/b.go", added);
    let old = "package a\n\nvar P I = &C{}\n";
    let more = file("a/b.go", old, old, &format!("{old}\n{added}\n"));
    found("an existing file", &[receiver(), more], "a/b.go", added);
    let two = [receiver(), new("a/b.go", added), new("a/c.go", "var Y I = C{}")];
    found("two files", &two, "a/b.go", added);
    let embeds = receiver_with("I interface{ Do() }", "I interface {\n\tany\n\tDo()\n}");
    found("an embedded interface", &[embeds, new("a/b.go", added)], "a/b.go", added);
}

#[test]
fn two_changed_methods_are_one_finding() {
    let text = |r: &str| {
        format!(
            "package a\n\ntype I interface {{\n\tDo()\n\tEnd()\n}}\n\ntype C struct{{ n int }}\n\n\
             func (c {r}) End() {{}}\n\nfunc (c {r}) Do() {{}}\n"
        )
    };
    let files = [
        file("a/a.go", &text("C"), &text("*C"), &text("C")),
        new("a/b.go", "var X I = C{}"),
    ];
    found("two methods", &files, "a/b.go", "var X I = C{}");
}

#[test]
fn uses_that_still_work_are_quiet() {
    for body in [
        "var X I = &C{}",
        "var X I = (*C)(nil)",
        "var X I = new(C)",
        "var c = &C{}\n\nvar X I = c",
        "func f() {\n\tvar c C\n\tc.Do()\n}",
        "func f() {\n\tvar c = C{}\n\tc.Do()\n}",
        "var X C = C{}",
        "var X any = C{}",
        "type J interface{ Other() }\n\ntype D struct{ C }\n\nfunc (D) Other() {}\n\n\
         var X J = D{}",
    ] {
        quiet(body, &[receiver(), new("a/b.go", body)]);
    }
}

#[test]
fn an_interface_without_the_method_is_quiet() {
    let with_other = receiver_with("type C struct", "type J interface{}\n\ntype C struct");
    quiet("empty", &[with_other, new("a/b.go", "var X J = C{}")]);
    let other = receiver_with(
        "type C struct",
        "type J interface{ Len() int }\n\nfunc (c C) Len() int { return 0 }\n\ntype C struct",
    );
    quiet("another method", &[other, new("a/b.go", "var X J = C{}")]);
}

#[test]
fn an_embedded_type_that_supplies_the_method_is_quiet() {
    let text = |r: &str| {
        format!(
            "package a\n\ntype I interface{{ Do() }}\n\ntype B struct{{ n int }}\n\n\
             func (b {r}) Do() {{}}\n\ntype C struct{{ *B }}\n"
        )
    };
    let b = file("a/a.go", &text("B"), &text("*B"), &text("B"));
    quiet("embedded pointer", &[b, new("a/b.go", "var X I = C{}")]);
    let with = |c: &str| {
        format!(
            "package a\n\ntype I interface{{ Do() }}\n\ntype B struct{{}}\n\n\
             func (b B) Do() {{}}\n\n{c}\n"
        )
    };
    let own = with("type C struct{ B }\n\nfunc (c C) Do() {}");
    let removed = file("a/a.go", &own, &with("type C struct{ B }"), &own);
    not_ours("own method removed", &[removed, new("a/b.go", "var X I = C{}")]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = "package a\n\nvar X I = C{}\n";
    quiet("one side did both", &[receiver(), file("a/b.go", "", used, "")]);
    let left = same("a/c.go", "var Y I = C{}");
    quiet(
        "the changing side is broken",
        &[receiver(), left, new("a/b.go", "var X I = C{}")],
    );
    let before = file("a/a.go", POINTER, POINTER, POINTER);
    quiet("a pointer in base", &[before, new("a/b.go", "var X I = C{}")]);
    let both = file("a/a.go", VALUE, POINTER, POINTER);
    not_ours("both sides", &[both, new("a/b.go", "var X I = C{}")]);
    let two = receiver_with(
        "I interface{ Do() }",
        "I interface {\n\tDo()\n\tEnd()\n}\n\nfunc (c *C) End() {}",
    );
    quiet(
        "another method has a pointer receiver",
        &[two, new("a/b.go", "var X I = C{}")],
    );
    let missing = receiver_with("I interface{ Do() }", "I interface {\n\tDo()\n\tEnd()\n}");
    quiet(
        "another method is missing",
        &[missing, new("a/b.go", "var X I = C{}")],
    );
    // The assignment is in base, and the changing side fixed it.
    let base = format!("package a\n\nvar X I = C{{}}\n{PAD}");
    let fixed = file(
        "a/b.go",
        &base,
        &base.replace("C{}", "&C{}"),
        &format!("{base}\nfunc more() {{}}\n"),
    );
    quiet("nothing added", &[receiver(), fixed]);
}

#[test]
fn a_name_that_may_be_something_else_is_quiet() {
    for body in [
        "func f() {\n\ttype I any\n\tvar x I = C{}\n\t_ = x\n}",
        "func f() {\n\ttype C struct{ I }\n\tvar x I = C{}\n\t_ = x\n}",
        "func f[I any]() {\n\tvar x I = C{}\n\t_ = x\n}",
        "type Box[T any] struct{ v T }\n\nfunc (b *Box[I]) f() {\n\tvar x I = C{}\n\t_ = x\n}",
        "import \"x/other\"\n\nvar X other.I = C{}",
        "import \"x/other\"\n\nvar X I = other.C{}",
        "// var X I = C{}\nvar s = \"var X I = C{}\"",
    ] {
        quiet(body, &[receiver(), new("a/b.go", body)]);
    }
}

#[test]
fn a_type_that_cannot_be_read_with_certainty_is_quiet() {
    let add = || new("a/b.go", "var X I = C{}");
    for (name, from, to) in [
        ("alias", "type C struct{ n int }", "type C = struct{ n int }"),
        ("named after a type", "type C struct{ n int }", "type C other"),
        ("alias of I", "type I interface{ Do() }", "type I = interface{ Do() }"),
        ("I named after a type", "type I interface{ Do() }", "type I J"),
    ] {
        quiet(name, &[receiver_with(from, to), add()]);
    }
    let generic = |text: &str| {
        text.replace("C struct{ n int }", "C[T any] struct{ n int }")
            .replace("c C)", "c C[T])")
            .replace("*C)", "*C[T])")
    };
    let base = generic(VALUE);
    let c = file("a/a.go", &base, &generic(POINTER), &base);
    quiet("generic", &[c, new("a/b.go", "var X I = C[int]{}")]);
    quiet(
        "C declared twice",
        &[receiver(), same("a/c.go", "type C struct{}"), add()],
    );
    quiet(
        "I declared twice",
        &[receiver(), same("a/c.go", "type I interface{}"), add()],
    );
    quiet(
        "method declared twice",
        &[receiver(), same("a/c.go", "func (c C) Do() {}"), add()],
    );
}

#[test]
fn files_outside_the_build_or_package_are_quiet() {
    let user = "var X I = C{}";
    let tagged = file("a/b.go", "", "", &format!("//go:build linux\n\npackage a\n\n{user}\n"));
    quiet("build tag", &[receiver(), tagged]);
    quiet("platform name", &[receiver(), new("a/b_linux.go", user)]);
    let linux = File {
        path: "a/a_linux.go",
        ..receiver()
    };
    quiet("the type's file", &[linux, new("a/b.go", user)]);
    quiet("another directory", &[receiver(), new("b/b.go", user)]);
    let test = file("a/b_test.go", "", "", &format!("package a_test\n\n{user}\n"));
    quiet("another package", &[receiver(), test]);
    let vendored = File {
        path: "vendor/a/a.go",
        ..receiver()
    };
    quiet("vendor", &[vendored, new("vendor/a/b.go", user)]);
}

#[test]
fn a_file_that_does_not_parse_is_quiet() {
    let broken = "package a\n\nfunc {{{\n";
    let (a, b) = (receiver(), new("a/b.go", "var X I = C{}"));
    let files = [a, b, file("a/c.go", broken, broken, broken)];
    let merged: Vec<String> = files.iter().map(|f| merged("broken", f)).collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}

#[test]
fn a_file_without_a_path_is_quiet() {
    let base = format!("{VALUE}{PAD}");
    let changer = format!("{POINTER}{PAD}");
    let user = format!("{base}\nvar X I = C{{}}\n");
    let merged = format!("{changer}\nvar X I = C{{}}\n");
    assert_eq!(check(Language::Go, &base, &changer, &user, &merged), []);
    assert_eq!(check(Language::Go, &base, &user, &changer, &merged), []);
}

const RETURN: &str = "func New() I {\n\treturn C{}\n}";

#[test]
fn the_return_beads_case_is_reported_once() {
    let go_mod = "module ex.com/m\n\ngo 1.22\n";
    let a = "package m\n\ntype I interface{ M() }\n\ntype C struct{}\n\nfunc (c C) M() {}\n";
    let u = "package m\n\nvar U = 0\n";
    let files = [
        file("go.mod", go_mod, go_mod, go_mod),
        file("a.go", a, &a.replace("(c C)", "(c *C)"), a),
        file("u.go", u, u, "package m\n\nfunc New() I {\n\treturn C{}\n}\n"),
    ];
    let added = "made `New` return `C{}` as `I`";
    found_one("go-receiver-return", &files, "u.go", "M", added);
    let merged = merged_all("go-receiver-return", &files);
    let all = findings(&files, &merged, MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours gave `C.M` a pointer receiver, so `C{}` no longer implements `I`, \
         but theirs made `New` return `C{}` as `I`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_way_to_write_the_return_is_reported() {
    for (body, func, value) in [
        ("func New() I { return (C{}) }", "New", "C{}"),
        ("func New() I { return C{n: 1} }", "New", "C{n: 1}"),
        ("func New() I {\n\treturn C{\n\t\tn: 1,\n\t}\n}", "New", "C{...}"),
        ("func New() (I) { return C{} }", "New", "C{}"),
        ("func New() (x I) { return C{} }", "New", "C{}"),
        (
            "func New(b bool) I {\n\tif b {\n\t\treturn C{}\n\t}\n\treturn nil\n}",
            "New",
            "C{}",
        ),
        ("type F struct{}\n\nfunc (f F) New() I { return C{} }", "New", "C{}"),
        // Two for one interface are one finding.
        (
            "func New(b bool) I {\n\tif b {\n\t\treturn C{n: 1}\n\t}\n\treturn C{}\n}",
            "New",
            "C{n: 1}",
        ),
        (
            "func New() I { return C{} }\n\nvar X I = C{}",
            "New",
            "C{}",
        ),
    ] {
        found_return(body, &[receiver(), new("a/b.go", body)], "a/b.go", func, value);
    }
    let both = new("a/b.go", &format!("var X I = C{{}}\n\n{RETURN}"));
    found("a var first", &[receiver(), both], "a/b.go", "var X I = C{}");
}

#[test]
fn a_result_changed_to_the_interface_is_reported() {
    let base = "package a\n\nfunc New() C { return C{} }\n";
    let result = file("a/b.go", base, base, &base.replace("() C", "() I"));
    found_return("result", &[receiver(), result], "a/b.go", "New", "C{}");
}

#[test]
fn returns_that_still_work_or_are_unclear_are_quiet() {
    for body in [
        "func New() I { return &C{} }",
        "func New() (I, error) { return C{}, nil }",
        "func New() (a, b I) { return C{}, C{} }",
        "func f() I {\n\tg := func() I { return C{} }\n\treturn g()\n}",
        "var f = func() I { return C{} }",
        "func New() any { return C{} }",
        "func New() C { return C{} }",
        "import \"x/other\"\n\nfunc New() other.I { return C{} }",
        "import \"x/other\"\n\nfunc New() I { return other.C{} }",
        "func New() I {\n\ttype I any\n\treturn C{}\n}",
        "func New[I any]() I { return C{} }",
    ] {
        quiet(body, &[receiver(), new("a/b.go", body)]);
    }
    let alias = receiver_with("type C struct{ n int }", "type C = struct{ n int }");
    quiet("alias", &[alias, new("a/b.go", RETURN)]);
    let twice = same("a/c.go", "type I interface{}");
    quiet("I declared twice", &[receiver(), twice, new("a/b.go", RETURN)]);
    let tagged = format!("//go:build linux\n\npackage a\n\n{RETURN}\n");
    quiet("build tag", &[receiver(), file("a/b.go", "", "", &tagged)]);
}

#[test]
fn a_return_as_an_interface_without_the_method_is_quiet() {
    let other = receiver_with(
        "type C struct",
        "type J interface{ Len() int }\n\nfunc (c C) Len() int { return 0 }\n\ntype C struct",
    );
    let body = "func New() J { return C{} }";
    quiet("another method", &[other, new("a/b.go", body)]);
}

#[test]
fn a_return_of_a_type_that_embeds_another_is_quiet() {
    for embedded in ["B", "*B"] {
        let c = receiver_with(
            "type C struct{ n int }",
            &format!("type B struct{{}}\n\ntype C struct {{\n\tn int\n\t{embedded}\n}}"),
        );
        quiet(embedded, &[c.clone(), new("a/b.go", RETURN)]);
        // The embedded type is the only reason: a `var` is still reported.
        let var = "var X I = C{}";
        let both = new("a/b.go", &format!("{RETURN}\n\n{var}"));
        found(embedded, &[c, both], "a/b.go", var);
    }
}

#[test]
fn a_return_the_merge_did_not_break_is_quiet() {
    let used = format!("package a\n\n{RETURN}\n");
    quiet("one side did both", &[receiver(), file("a/b.go", "", &used, "")]);
    let left = same("a/c.go", "func Old() I { return C{} }");
    quiet(
        "the changing side is broken",
        &[receiver(), left, new("a/b.go", RETURN)],
    );
    let before = file("a/a.go", POINTER, POINTER, POINTER);
    quiet("a pointer in base", &[before, new("a/b.go", RETURN)]);
    // The return is in base, and the changing side fixed it.
    let base = format!("{used}{PAD}");
    let fixed = file(
        "a/b.go",
        &base,
        &base.replace("C{}", "&C{}"),
        &format!("{base}\nfunc more() {{}}\n"),
    );
    quiet("nothing added", &[receiver(), fixed]);
}
