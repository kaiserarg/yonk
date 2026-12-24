//! A Go function one side turns into a method, or a method into a function,
//! and a call written for the old form that the other side adds (bead
//! yonk-phwxj).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that converts the
/// function or method and on the side that adds the call.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

const TYPE: &str = "package a\n\ntype C struct{ N int }\n";
const FUNC: &str = "func Load(c C) int { return c.N }";
const METHOD: &str = "func (c C) Load() int { return c.N }";
/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";

fn file(path: &'static str, base: &str, shape: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        shape: shape.to_string(),
        user: user.to_string(),
    }
}

/// `a/a.go` with the type `C`, where one side replaces `old` with `new`.
fn change(old: &str, new: &str) -> File {
    let old = format!("{TYPE}\n{old}\n");
    file("a/a.go", &old, &format!("{TYPE}\n{new}\n"), &old)
}

fn to_method() -> File {
    change(FUNC, METHOD)
}

fn to_func() -> File {
    change(METHOD, FUNC)
}

/// A new file of the side that adds the call: `package a` and `body`.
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
    let text = merge(&f.shape, &f.user);
    assert_eq!(text, merge(&f.user, &f.shape), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.shape, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Every finding, of any kind, when `side` makes the conversion.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.shape, &f.user),
                MergeSide::Theirs => (&f.user, &f.shape),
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

/// What one side did to `Load`.
const MADE_METHOD: &str = "made `Load` a method of `C`";
const MADE_FUNC: &str = "made the method `C.Load` a function";

/// Exactly these findings, a path and a call each, in both side orders.
/// `yonk check` exits 2 for every kind but `BothEdited`.
fn found(name: &str, files: &[File], did: &str, calls: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (shape, user) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want: Vec<Finding> = calls
            .iter()
            .map(|(path, call)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "Load".to_string(),
                side: Some(side),
                message: format!("{shape} {did}, but {user} added a call `{call}`"),
            })
            .collect();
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

/// No finding of this check. For merges that another check may report.
fn not_ours(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(files, &merged, side);
        let ours = |f: &Finding| f.message.contains("added a call `");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_cases_are_reported_once() {
    let call = new("a/b.go", "func use(c C) int { return Load(c) }");
    let files = [to_method(), call];
    found("to method", &files, MADE_METHOD, &[("a/b.go", "Load(c)")]);
    let all = findings(&files, &merged_all("bead", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs made `Load` a method of `C`, but ours added a call `Load(c)`"
    );
    let call = new("a/b.go", "func use(c C) int { return c.Load() }");
    let files = [to_func(), call];
    found("to function", &files, MADE_FUNC, &[("a/b.go", "c.Load()")]);
    let all = findings(&files, &merged_all("bead", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs made the method `C.Load` a function, but ours added a call `c.Load()`"
    );
}

#[test]
fn pointers_and_more_parameters_are_reported() {
    let func = "func Load(n int, c *C) int { return c.N + n }";
    let method = "func (c *C) Load(n int) int { return c.N + n }";
    let call = new("a/b.go", "func use(c *C) int { return Load(1, c) }");
    let files = [change(func, method), call];
    found("to method", &files, MADE_METHOD, &[("a/b.go", "Load(1, c)")]);
    let call = new("a/b.go", "func use(c *C) int { return c.Load(1) }");
    let files = [change(method, func), call];
    found("to function", &files, MADE_FUNC, &[("a/b.go", "c.Load(1)")]);
}

#[test]
fn calls_are_found_in_any_file_of_the_package() {
    for (shape, did, call) in [
        (to_method(), MADE_METHOD, "Load(c)"),
        (to_func(), MADE_FUNC, "c.Load()"),
    ] {
        let body = format!("func use(c C) int {{ return {call} }}");
        let old = "package a\n\nfunc old() {}\n";
        let existing = file("a/b.go", old, old, &format!("{old}\n{body}\n"));
        found("existing", &[shape.clone(), existing], did, &[("a/b.go", call)]);
        let one = File {
            base: format!("{}{PAD}", shape.base),
            shape: format!("{}{PAD}", shape.shape),
            user: format!("{}{PAD}\n{body}\n", shape.user),
            ..shape
        };
        found("one file", std::slice::from_ref(&one), did, &[("a/a.go", call)]);
        let at_root = File { path: "a.go", ..one };
        found("no directory", &[at_root], did, &[("a.go", call)]);
        let test = [shape.clone(), new("a/a_test.go", &body)];
        found("test file", &test, did, &[("a/a_test.go", call)]);
        let other = format!("func use2(c C) int {{ return {call} }}");
        let two = [shape.clone(), new("a/b.go", &body), new("a/c.go", &other)];
        found("two files", &two, did, &[("a/b.go", call), ("a/c.go", call)]);
        let twice = [shape.clone(), new("a/b.go", &format!("{body}\n\n{other}"))];
        found("two calls", &twice, did, &[("a/b.go", call)]);
        let lines = body.replace("()", "(\n\t)").replace("(c) }", "(\n\t\tc,\n\t) }");
        let spread = [shape, new("a/b.go", &lines)];
        let text = if call == "Load(c)" { "Load( c, )" } else { "c.Load( )" };
        found("several lines", &spread, did, &[("a/b.go", text)]);
    }
}

#[test]
fn every_variable_with_a_written_type_is_reported() {
    for body in [
        "func use(c *C) { c.Load() }",
        "func use(a, c C) { c.Load() }",
        "func (c C) Use() { c.Load() }",
        "func (c *C) Use() { c.Load() }",
        "func use() (c C) {\n\tc.Load()\n\treturn\n}",
        "func use() {\n\tvar c C\n\tc.Load()\n}",
        "func use() {\n\tvar c = 1\n\t_ = c\n\t{\n\t\tvar c *C\n\t\tc.Load()\n\t}\n}",
        "func use() {\n\tvar (\n\t\ta int\n\t\tc C\n\t)\n\t_ = a\n\tc.Load()\n}",
        "func use() {\n\tc := C{N: 1}\n\tc.Load()\n}",
        "func use() {\n\tc := &C{}\n\tc.Load()\n}",
        "func use() {\n\tc := new(C)\n\tc.Load()\n}",
        "func use() {\n\tif c := (&C{}); c != nil {\n\t}\n\tc := C{}\n\tc.Load()\n}",
        "func use() { _ = func(c C) int { return c.Load() } }",
        "func use(c C) { go func() { c.Load() }() }",
    ] {
        let files = [to_func(), new("a/b.go", body)];
        found(body, &files, MADE_FUNC, &[("a/b.go", "c.Load()")]);
    }
    for ty in ["map[string]int", "[]int", "[4]int", "func()", "chan int"] {
        let text = |decl: &str| format!("package a\n\ntype C {ty}\n\n{decl}\n");
        let (method, func) = (
            text("func (c C) Load() int { return 1 }"),
            text("func Load(c C) int { return 1 }"),
        );
        let files = [
            file("a/a.go", &method, &func, &method),
            new("a/b.go", "func use(c C) { c.Load() }"),
        ];
        found(ty, &files, MADE_FUNC, &[("a/b.go", "c.Load()")]);
    }
}

#[test]
fn a_new_call_beside_converted_ones_is_reported() {
    for (shape, did, old, new) in [
        (to_method(), MADE_METHOD, "Load(c)", "c.Load()"),
        (to_func(), MADE_FUNC, "c.Load()", "Load(c)"),
    ] {
        let base = format!("package a\n\nfunc old(c C) int {{ return {old} }}\n{PAD}");
        let calls = file(
            "a/b.go",
            &base,
            &base.replace(old, new),
            &format!("{base}\nfunc use(c C) int {{ return {old} }}\n"),
        );
        found(old, &[shape, calls], did, &[("a/b.go", old)]);
    }
}

// ----------------------------------------------------- Quiet: to method

#[test]
fn a_name_the_package_still_declares_is_quiet() {
    let call = || new("a/b.go", "func use(c C) { Load(c) }");
    for body in [
        "func Load(c C) int { return 2 }",
        "var Load = func(c C) int { return 2 }",
        "var (\n\tOther = 1\n\tLoad  = func(c C) int { return 2 }\n)",
        "type Load C",
        "type (\n\tOther int\n\tLoad  C\n)",
    ] {
        let added = File {
            shape: format!("package a\n\n{body}\n"),
            ..file("a/c.go", "", "", "")
        };
        not_ours(body, &[to_method(), added, call()]);
        not_ours(body, &[to_method(), call(), new("a/c.go", body)]);
    }
    let both = change(FUNC, &format!("{FUNC}\n\n{METHOD}"));
    quiet("function kept", &[both, call()]);
}

#[test]
fn something_else_named_like_the_function_is_quiet() {
    for body in [
        "func use(c C, Load func(C) int) { Load(c) }",
        "func use(c C) {\n\tLoad := func(C) int { return 1 }\n\tLoad(c)\n}",
        "func use(c C) {\n\tvar Load func(C) int\n\tLoad(c)\n}",
        "func use(c C) { _ = func(Load func(C) int) { Load(c) } }",
        "func use(c C, all []func(C)) {\n\tfor _, Load := range all {\n\t\tLoad(c)\n\t}\n}",
        "func use(c C) {\n\ttype Load C\n\t_ = Load(c)\n}",
        "func use[Load ~int](n int) { _ = Load(n) }",
        "import Load \"x/load\"\n\nfunc use(c C) { Load.Do(c) }",
        "import . \"x/load\"\n\nfunc use(c C) { Load(c) }",
        "import \"x/load\"\n\nfunc use(c C) { load.Load(c) }",
        "func use(c C) { c.Load() }",
        "// Load(c) is a call.\nvar use = \"Load(c)\"",
        "func use(c C) { LoadAll(c) }",
    ] {
        not_ours(body, &[to_method(), new("a/b.go", body)]);
    }
}

#[test]
fn another_type_or_package_is_quiet() {
    let call = || new("a/b.go", "func use(c C) { Load(c) }");
    let other = change(FUNC, "type D int\n\nfunc (d D) Load() int { return 1 }");
    not_ours("method of a type it doesn't take", &[other, call()]);
    let func = "type D int\n\nfunc Load(c C, d D) int { return c.N }";
    let two = change(
        func,
        "type D int\n\nfunc (c C) Load() int { return 1 }\n\nfunc (d D) Load() int { return 1 }",
    );
    not_ours("two types", &[two, new("a/b.go", "func use(c C) { Load(c, 1) }")]);
    let generic = change("func Load[C any](c C) int { return 1 }", METHOD);
    not_ours("type parameter", &[generic, call()]);
    for (path, package) in [("a/b_test.go", "a_test"), ("b/b.go", "a"), ("b/b.go", "b")] {
        let body = "type C int\n\nfunc use(c C) { Load(c) }";
        let f = file(path, "", "", &format!("package {package}\n\n{body}\n"));
        not_ours(package, &[to_method(), f]);
    }
}

#[test]
fn a_function_named_like_a_builtin_is_quiet() {
    let files = [
        change(
            "func max(c C) int { return c.N }",
            "func (c C) max() int { return c.N }",
        ),
        new("a/b.go", "func use(c C) { max(c) }"),
    ];
    not_ours("max", &files);
}

// --------------------------------------------------- Quiet: to function

#[test]
fn a_method_of_another_or_unknown_type_is_quiet() {
    let d = "type D struct{ c C }\n\nfunc (d D) Load() int { return 1 }\n\n\
             func get() D { return D{} }";
    let control = new("a/b.go", "func use(c C) { c.Load() }");
    let files = [to_func(), same("a/d.go", d), control];
    found("control", &files, MADE_FUNC, &[("a/b.go", "c.Load()")]);
    for body in [
        "func use(d D) { d.Load() }",
        "func use() { get().Load() }",
        "func use(x D) { x.c.Load() }",
        "func use() {\n\tc := get()\n\tc.Load()\n}",
        "func use() {\n\tc, d := C{}, D{}\n\t_ = d\n\tc.Load()\n}",
        "var c C\n\nfunc use() { c.Load() }",
        "func use(c C) {\n\t{\n\t\tc := D{}\n\t\tc.Load()\n\t}\n}",
        "func use(c C) { _ = func(c D) int { return c.Load() } }",
        "func use(c C) {\n\tfor _, c := range []D{} {\n\t\tc.Load()\n\t}\n}",
        "func use(c C, x any) {\n\tswitch c := x.(type) {\n\tcase D:\n\t\tc.Load()\n\t}\n}",
        "func use(c ...C) { c.Load() }",
        "func use(c []C) { c[0].Load() }",
        "func use(c **C) { c.Load() }",
        "func use(c other.C) { c.Load() }",
        "import c \"x/c\"\n\nfunc use() { c.Load() }",
        "func use(c C) {\n\ttype C = D\n\tvar x C\n\tx.Load()\n}",
        "func use[C interface{ Load() int }](c C) { c.Load() }",
        "type Box[T any] struct{ v T }\n\nfunc (b *Box[C]) Use(c C) { c.Load() }",
        "// c.Load() is a call.\nfunc use(c C) { c.LoadAll() }",
    ] {
        not_ours(body, &[to_func(), same("a/d.go", d), new("a/b.go", body)]);
    }
}

#[test]
fn a_type_that_may_have_another_member_is_quiet() {
    let call = || new("a/b.go", "func use(c C) { c.Load() }");
    let control = |ty: &str| {
        let text = |decl: &str| format!("package a\n\n{ty}\n\n{decl}\n");
        let base = text("func (c C) Load() int { return 1 }");
        let shape = text("func Load(c C) int { return 1 }");
        [file("a/a.go", &base, &shape, &base), call()]
    };
    let files = control("type C struct{ d D }");
    found("control", &files, MADE_FUNC, &[("a/b.go", "c.Load()")]);
    for (name, before, after) in [
        ("embedded", "type C struct{ D }", "type C struct{ D }"),
        ("embedded pointer", "type C struct{ *D }", "type C struct{ *D }"),
        ("embedded later", "type C struct{}", "type C struct{ other.D }"),
        ("field", "type C struct{}", "type C struct{ Load func() int }"),
        ("alias", "type C = D", "type C = D"),
        ("other type", "type C D", "type C D"),
        ("generic", "type C[T any] struct{}", "type C[T any] struct{}"),
        ("undeclared", "", ""),
        ("declared twice", "type C int\n\ntype C int", "type C int"),
    ] {
        let text = |ty: &str, decl: &str| format!("package a\n\n{ty}\n\n{decl}\n");
        let base = text(before, "func (c C) Load() int { return 1 }");
        let shape = text(after, "func Load(c C) int { return 1 }");
        not_ours(name, &[file("a/a.go", &base, &shape, &base), call()]);
    }
    let again = File {
        shape: "package a\n\nfunc (c *C) Load() int { return 2 }\n".to_string(),
        ..file("a/c.go", "", "", "")
    };
    not_ours("method moved", &[to_func(), again, call()]);
}

// ------------------------------------------------------- Quiet: either way

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    for (shape, old, new_call) in [
        (to_method(), "Load(c)", "c.Load()"),
        (to_func(), "c.Load()", "Load(c)"),
    ] {
        let body = |call: &str| format!("func use(c C) int {{ return {call} }}");
        let call = || new("a/b.go", &body(old));
        let text = call().user;
        let one_side = file("a/b.go", "", &text, "");
        quiet("one side did both", &[shape.clone(), one_side]);
        let both = File {
            user: shape.shape.clone(),
            ..shape.clone()
        };
        quiet("both converted", &[both, call()]);
        let left = same("a/c.go", &format!("func left(c C) int {{ return {old} }}"));
        quiet("already broken", &[shape.clone(), left, call()]);
        let base = format!("{text}{PAD}");
        let edited = file(
            "a/b.go",
            &base,
            &base.replace(old, new_call),
            &format!("{base}\nfunc more() {{}}\n"),
        );
        quiet("no call added", &[shape.clone(), edited]);
        let fixed = new("a/b.go", &body(new_call));
        not_ours("a call of the new form", &[shape, fixed]);
    }
}

#[test]
fn anything_uncertain_is_quiet() {
    let tagged = |f: &File| {
        let tag = |s: &String| match s.is_empty() {
            true => String::new(),
            false => format!("//go:build linux\n\n{s}"),
        };
        File {
            path: f.path,
            base: tag(&f.base),
            shape: tag(&f.shape),
            user: tag(&f.user),
        }
    };
    for (shape, call) in [(to_method(), "Load(c)"), (to_func(), "c.Load()")] {
        let body = format!("func use(c C) int {{ return {call} }}");
        let user = new("a/b.go", &body);
        quiet("tagged definition", &[tagged(&shape), user.clone()]);
        quiet("tagged call", &[shape.clone(), tagged(&user)]);
        let linux = File {
            path: "a/a_linux.go",
            ..shape.clone()
        };
        quiet("definition for one system", &[linux, user.clone()]);
        let linux = new("a/b_linux.go", &body);
        quiet("call for one system", &[shape.clone(), linux]);
        for path in ["a/testdata/a.go", "vendor/a/a.go", "_a/a.go", ".a/a.go"] {
            let f = File {
                path,
                base: format!("{}{PAD}", shape.base),
                shape: format!("{}{PAD}", shape.shape),
                user: format!("{}{PAD}\n{body}\n", shape.user),
            };
            quiet(path, std::slice::from_ref(&f));
            let merged = merged(path, &f);
            let alone = check(Language::Go, &f.base, &f.shape, &f.user, &merged);
            assert_eq!(alone, [], "no path");
        }
        let template = file(
            "a/t.go.tmpl",
            "package a\n",
            "package a\n",
            "package a\n\nfunc {{.Name}}() {}\n",
        );
        quiet("template", &[shape.clone(), user.clone(), template]);
        let files = [shape, user];
        let mut merged = merged_all("unparsable", &files);
        merged[1].push_str("func (\n");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&files, &merged, side), [], "{side:?}");
        }
    }
}
