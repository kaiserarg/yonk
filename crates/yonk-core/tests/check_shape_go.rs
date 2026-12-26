//! A Go function one side turns into a method, or a method into a function,
//! and a call written for the old form that the other side adds, in the same
//! package (bead yonk-phwxj) or in another one (bead yonk-1lp83.77).
use std::path::Path;
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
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
    findings_in(files, merged, side, None)
}

/// [`findings`], in a repository that has more files.
fn findings_in(
    files: &[File],
    merged: &[String],
    side: MergeSide,
    repo: Option<&Repo>,
) -> Vec<Finding> {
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// What one side did to `Load`.
const MADE_METHOD: &str = "made `Load` a method of `C`";
const MADE_FUNC: &str = "made the method `C.Load` a function";

/// Exactly these findings, a path and a call each, in both side orders.
/// `yonk check` exits 2 for every kind but `BothEdited`.
fn found(name: &str, files: &[File], did: &str, calls: &[(&str, &str)]) {
    found_in(None, name, files, did, calls);
}

/// [`found`], in a repository that has more files.
fn found_in(
    repo: Option<&Repo>,
    name: &str,
    files: &[File],
    did: &str,
    calls: &[(&str, &str)],
) {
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
        let got = findings_in(files, &merged, side, repo);
        assert_eq!(got, want, "{name} ({side:?})");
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

// ------------------------------------------------ Calls from other packages

const GO_MOD: &str = "module ex.com/m\n\ngo 1.22\n";
const OTHER_CALL: &str = "var B = a.Load(a.C{})";

/// A file that neither side changes.
fn unchanged(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file that only the side that adds the call has.
fn added(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

fn go_mod() -> File {
    unchanged("go.mod", GO_MOD)
}

/// A file where one side turns `Load` into a method, after `head`.
fn converted(path: &'static str, head: &str) -> File {
    let text = |decl: &str| format!("{head}\n\ntype C struct{{}}\n\n{decl}\n");
    let func = text("func Load(c C) int { return 1 }");
    let method = text("func (c C) Load() int { return 1 }");
    file(path, &func, &method, &func)
}

fn a_go() -> File {
    converted("a/a.go", "package a")
}

/// A `package b` that imports `spec` and has `body`.
fn importer(spec: &str, body: &str) -> String {
    format!("package b\n\nimport {spec}\n\n{body}\n")
}

/// `b/b.go`, which gains an import of `ex.com/m/a` and `body`.
fn b_go(body: &str) -> File {
    let text = importer("\"ex.com/m/a\"", body);
    file("b/b.go", "package b\n", "package b\n", &text)
}

/// A conversion and a call from another package, and one more file.
fn call_and(extra: File) -> Vec<File> {
    vec![go_mod(), a_go(), b_go(OTHER_CALL), extra]
}

/// The bead's files, without `go.mod`.
fn go_shape_other_pkg() -> [File; 2] {
    let func = "package a\n\ntype C struct{}\n\nfunc Load(c C) int { return 1 }\n";
    let method = "package a\n\ntype C struct{}\n\nfunc (c C) Load() int { return 1 }\n";
    let before = "package b\n\nvar B = 0\n";
    let after = "package b\n\nimport \"ex.com/m/a\"\n\nvar B = a.Load(a.C{})\n";
    [
        file("a/a.go", func, method, func),
        file("b/b.go", before, before, after),
    ]
}

/// The files of the repository that the merge did not change.
struct Repo(&'static [(&'static str, &'static str)]);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        let paths = self.0.iter().map(|(path, _)| path.to_string());
        Some(
            paths
                .filter(|p| p.rsplit_once('/').map_or("", |(d, _)| d) == dir)
                .collect(),
        )
    }
}

#[test]
fn a_call_from_another_package_is_reported() {
    let [a, b] = go_shape_other_pkg();
    let want = [("b/b.go", "a.Load(a.C{})")];
    found("go-shape-other-pkg", &[go_mod(), a, b], MADE_METHOD, &want);
    for body in [
        "func use() int { return a.Load(a.C{}) }",
        "func use() {\n\ta := a.Load(a.C{})\n\t_ = a\n}",
        "func use() {\n\t{\n\t\ta := 1\n\t\t_ = a\n\t}\n\ta.Load(a.C{})\n}",
    ] {
        found(body, &[go_mod(), a_go(), b_go(body)], MADE_METHOD, &want);
    }
    let alias = importer("x \"ex.com/m/a\"", "var B = x.Load(x.C{})");
    let files = [go_mod(), a_go(), added("b/b.go", &alias)];
    found("alias", &files, MADE_METHOD, &[("b/b.go", "x.Load(x.C{})")]);
    let named = [
        go_mod(),
        converted("a/a.go", "package other"),
        b_go("var B = other.Load(other.C{})"),
    ];
    let call = [("b/b.go", "other.Load(other.C{})")];
    found("package name", &named, MADE_METHOD, &call);
    let test = "package a_test\n\nimport \"ex.com/m/a\"\n\nvar B = a.Load(a.C{})\n";
    let files = [go_mod(), a_go(), added("a/x_test.go", test)];
    let call = [("a/x_test.go", "a.Load(a.C{})")];
    found("external test", &files, MADE_METHOD, &call);
    let nested = [
        go_mod(),
        unchanged("sub/go.mod", "module ex.com/sub\n"),
        converted("sub/a/a.go", "package a"),
        added("sub/b/b.go", &importer("\"ex.com/sub/a\"", OTHER_CALL)),
    ];
    let call = [("sub/b/b.go", "a.Load(a.C{})")];
    found("nested module", &nested, MADE_METHOD, &call);
    let root = [
        go_mod(),
        converted("a.go", "package a"),
        added("b/b.go", &importer("\"ex.com/m\"", OTHER_CALL)),
    ];
    found("package at the root", &root, MADE_METHOD, &want);
}

/// `yonk check` reads an unchanged `go.mod` from the repository.
#[test]
fn a_go_mod_that_only_the_repository_has_is_enough() {
    let files = go_shape_other_pkg();
    let repo = Repo(&[("go.mod", GO_MOD)]);
    let want = [("b/b.go", "a.Load(a.C{})")];
    found_in(Some(&repo), "repository", &files, MADE_METHOD, &want);
    quiet("no go.mod", &files);
}

/// The limit in the module docs: the check is not given the files that only the
/// repository has. Each of these declares `Load` twice in some build of base,
/// which fails there already, or only has a build constraint.
/// The orchestrator settled this in the bead's notes (Dec 25, 2026): the case of
/// an unchanged file that also declares `Load` is dropped, and documented.
#[test]
fn a_file_that_only_the_repository_has_does_not_hide_a_call() {
    let files = go_shape_other_pkg();
    let want = [("b/b.go", "a.Load(a.C{})")];
    for repo in [
        Repo(&[
            ("go.mod", GO_MOD),
            ("a/c.go", "package a\n\nfunc Load(c C) int { return 2 }\n"),
        ]),
        Repo(&[
            ("go.mod", GO_MOD),
            (
                "a/c.go",
                "//go:build linux\n\npackage a\n\nfunc Load(c C) int { return 2 }\n",
            ),
        ]),
        Repo(&[
            ("go.mod", GO_MOD),
            ("a/c.go", "//go:build linux\n\npackage a\n"),
        ]),
    ] {
        found_in(Some(&repo), repo.0[1].1, &files, MADE_METHOD, &want);
    }
}

/// The file `a/c.go` is one of the merge's files here, also where no side
/// changed it. See the test above for one that is not.
#[test]
fn a_name_the_imported_package_still_declares_is_quiet() {
    for body in [
        "func Load(c C) int { return 2 }",
        "var Load = func(c C) int { return 2 }",
        "type Load C",
    ] {
        let text = format!("package a\n\n{body}\n");
        quiet(body, &call_and(file("a/c.go", "", &text, "")));
        quiet(body, &call_and(added("a/c.go", &text)));
        quiet(body, &call_and(unchanged("a/c.go", &text)));
    }
}

#[test]
fn a_shadowed_package_name_is_quiet() {
    for body in [
        "func use(a T) { a.Load(1) }",
        "func (a T) use() { a.Load(1) }",
        "func use() {\n\ta := T{}\n\ta.Load(1)\n}",
        "func use() {\n\tvar a T\n\ta.Load(1)\n}",
        "func use(all []T) {\n\tfor _, a := range all {\n\t\ta.Load(1)\n\t}\n}",
        "func use(x any) {\n\tswitch a := x.(type) {\n\tcase T:\n\t\ta.Load(1)\n\t}\n}",
        "func use() { _ = func(a T) { a.Load(1) } }",
        "func use[a interface{ Load(int) }](x a) { a.Load(x, 1) }",
        "func use() {\n\ttype a struct{}\n\ta.Load(a{})\n}",
        "func use() {\n\tconst a = 1\n\ta.Load(1)\n}",
        "func use() {\n\tif a := (T{}); true {\n\t\ta.Load(1)\n\t}\n}",
        "func use(ch chan T) {\n\tselect {\n\tcase a := <-ch:\n\t\ta.Load(1)\n\t}\n}",
    ] {
        let body = format!("type T struct{{}}\n\nvar c a.C\n\n{body}");
        quiet(&body, &[go_mod(), a_go(), b_go(&body)]);
    }
}

#[test]
fn build_constraints_keep_other_packages_quiet() {
    let user = || b_go(OTHER_CALL);
    for head in ["//go:build linux\n\npackage a", "package a\n\nimport \"C\""] {
        quiet(head, &[go_mod(), converted("a/a.go", head), user()]);
    }
    for path in ["a/a_linux.go", "a/a_test.go"] {
        quiet(path, &[go_mod(), converted(path, "package a"), user()]);
    }
    let main = converted("a/a.go", "package main");
    let call = b_go("var B = main.Load(main.C{})");
    quiet("main", &[go_mod(), main, call]);
    let tagged = unchanged("a/c.go", "//go:build linux\n\npackage a\n");
    quiet("tagged neighbour", &call_and(tagged));
    let text = format!("//go:build linux\n\n{}", user().user);
    quiet("tagged call", &[go_mod(), a_go(), added("b/b.go", &text)]);
    for path in ["b/b_linux.go", "b/testdata/b.go", "vendor/b/b.go"] {
        quiet(path, &[go_mod(), a_go(), added(path, &user().user)]);
    }
}

#[test]
fn an_import_that_may_lead_elsewhere_is_quiet() {
    for spec in ["\"other.com/x/a\"", ". \"ex.com/m/a\"", "_ \"ex.com/m/a\""] {
        let text = importer(spec, OTHER_CALL);
        quiet(spec, &[go_mod(), a_go(), added("b/b.go", &text)]);
    }
    let own = unchanged("b/go.mod", "module ex.com/b\n");
    quiet("importer in another module", &call_and(own));
    let owner = unchanged("z/go.mod", "module ex.com/m/a\n");
    quiet("another module with the path", &call_and(owner));
    let renamed = file("go.mod", GO_MOD, "module ex.com/n\n\ngo 1.22\n", GO_MOD);
    quiet("module renamed", &[renamed, a_go(), b_go(OTHER_CALL)]);
}

#[test]
fn a_break_of_another_package_the_merge_did_not_make_is_quiet() {
    let user = b_go(OTHER_CALL);
    let one_side = file("b/b.go", &user.base, &user.user, &user.base);
    quiet("one side did both", &[go_mod(), a_go(), one_side]);
    let both = a_go();
    let both = File {
        user: both.shape.clone(),
        ..both
    };
    quiet("both converted", &[go_mod(), both, user.clone()]);
    let left = unchanged("d/d.go", &user.user);
    quiet("already broken", &call_and(left));
    // Base has the call, which the converting side left or removed.
    let more = format!("{}\nfunc more() {{}}\n", user.user);
    let in_base = file("b/b.go", &user.user, &user.user, &more);
    quiet("in base", &[go_mod(), a_go(), in_base]);
    let removed = file("b/b.go", &user.user, "package b\n", &user.user);
    quiet("removed", &[go_mod(), a_go(), removed]);
}

#[test]
fn an_importer_that_cannot_be_read_hides_only_the_other_packages() {
    let far = added("d/d.go", &importer("\"ex.com/m/a\"", OTHER_CALL));
    let near = new("a/b.go", "func use(c C) int { return Load(c) }");
    let files = [go_mod(), a_go(), b_go(OTHER_CALL), near, far];
    let readable = merged_all("unparsable importer", &files);
    let mut broken = readable.clone();
    broken[4].push_str("func (\n");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let paths = |merged: &[String]| -> Vec<String> {
            let all = findings(&files, merged, side);
            all.into_iter().filter_map(|f| f.path).collect()
        };
        assert_eq!(paths(&readable), ["a/b.go", "b/b.go", "d/d.go"], "{side:?}");
        assert_eq!(paths(&broken), ["a/b.go"], "{side:?}");
    }
}
