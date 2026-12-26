//! A Go field one side changes to another basic type, after which the other
//! side uses it on the result of a call (`Get().N + 1`) or sets a `var` with a
//! written type from it (`var n int = t.N`) (bead yonk-1lp83.349).
use std::cell::Cell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// field and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tprintln(1)\n\tprintln(2)\n}\n";

fn file(path: &'static str, base: &str, shape: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        shape: shape.to_string(),
        user: user.to_string(),
    }
}

/// `a/a.go`, where one side replaces `old` with `new`.
fn change(old: &str, new: &str) -> File {
    let old = format!("package a\n\n{old}\n");
    file("a/a.go", &old, &format!("package a\n\n{new}\n"), &old)
}

/// The struct `T` with a field `N` of the type `ty`.
fn with(ty: &str) -> String {
    format!("type T struct {{\n\tN {ty}\n}}")
}

/// The field `N` of `T` changes from the type `old` to `new`.
fn retyped(old: &str, new: &str) -> File {
    change(&with(old), &with(new))
}

/// A new file of the side that adds the use: `package a` and `body`.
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

/// Every finding, of any kind, when `side` changes the field.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    check_merge(&versions(files, merged, side))
}

/// The files' versions, when `side` changes the field.
fn versions<'f>(files: &'f [File], merged: &'f [String], side: MergeSide) -> Vec<FileVersions<'f>> {
    files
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
        .collect()
}

/// The findings on these uses, a path and a text each, of a field `N` of `T`
/// that `side` changed from the first type to the second.
fn expected(side: MergeSide, (old, new): (&str, &str), uses: &[(&str, &str)]) -> Vec<Finding> {
    let (shape, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    uses.iter()
        .map(|(path, text)| Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch,
            symbol: "N".to_string(),
            side: Some(side),
            message: format!(
                "{shape} changed the field `N` of `T` from `{old}` to `{new}`, \
                 but {user} adds `{text}`"
            ),
        })
        .collect()
}

/// Exactly these findings in both side orders. `yonk check` exits 2 for every
/// kind but `BothEdited`.
fn found(name: &str, files: &[File], types: (&str, &str), uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let want = expected(side, types, uses);
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// No finding of this check. For merges that another check may report.
fn not_ours(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = findings(files, &merged, side);
        let ours = |f: &Finding| f.message.contains("changed the field");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

/// The repository's unchanged files, and how often they were asked for a
/// `go.mod`.
struct Repo(Vec<(&'static str, &'static str)>, Cell<usize>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        if paths.iter().any(|p| p.ends_with("go.mod")) {
            self.1.set(self.1.get() + 1);
        }
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// These findings, in both side orders, with files that only the repository has.
fn found_in(name: &str, repo: &[(&'static str, &'static str)], files: &[File], uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let repo = Repo(repo.to_vec(), Cell::new(0));
        let all = check_merge_in(&versions(files, &merged, side), &repo);
        assert_eq!(all, expected(side, TO_TEXT, uses), "{name} ({side:?})");
        // One for the checks together, and one for this check at most.
        assert!(repo.1.get() <= 2, "{name}: {} reads", repo.1.get());
    }
}

const TO_TEXT: (&str, &str) = ("int", "string");
const MOD: &str = "module m\n\ngo 1.22\n";
const GET: &str = "func Get() T { return T{} }";

fn to_text() -> File {
    retyped("int", "string")
}

/// A file with its text, which neither side changes.
fn kept(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `func use(t T)` with one statement.
fn using(statement: &str) -> String {
    format!("func use(t T) {{ {statement} }}")
}

/// The changed struct, an unchanged `a/get.go` with `getter`, and a new
/// `a/b.go` with `body`.
fn calling(getter: &str, body: &str) -> [File; 3] {
    [to_text(), same("a/get.go", getter), new("a/b.go", body)]
}

// ------------------------------------------------------------- The bead's

const MAIN: &str = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
const Z: &str = "package b\n\nfunc Z() int { return 0 }\n";

/// go-field-result, word for word.
fn result_case() -> Vec<File> {
    let shape = "package b\n\ntype T struct{ N int }\n\nfunc Get() T { return T{} }\n";
    let user = "package b\n\nfunc Z() int { return Get().N + 1 }\n";
    vec![
        file("b/h.go", shape, &shape.replace("int", "string"), shape),
        file("b/b.go", Z, Z, user),
    ]
}

/// go-field-param-assign, word for word.
fn declared_case() -> Vec<File> {
    let shape = "package b\n\ntype T struct{ N int }\n";
    let user = format!("{Z}\nfunc G(t T) int {{\n\tvar n int = t.N\n\treturn n\n}}\n");
    vec![
        file("b/h.go", shape, &shape.replace("int", "string"), shape),
        file("b/b.go", Z, Z, &user),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    for (name, changed, text) in [
        ("go-field-result", result_case(), "Get().N + 1"),
        ("go-field-param-assign", declared_case(), "var n int = t.N"),
    ] {
        let uses = [("b/b.go", text)];
        let all = [&changed[..], &[kept("main.go", MAIN), kept("go.mod", MOD)]].concat();
        found(name, &all, TO_TEXT, &uses);
        // As `yonk check` runs it: the merge changed neither of these.
        found_in(name, &[("go.mod", MOD), ("main.go", MAIN)], &changed, &uses);
        let message = &findings(&all, &merged_all(name, &all), MergeSide::Ours)[0].message;
        let want = format!(
            "ours changed the field `N` of `T` from `int` to `string`, but theirs adds `{text}`"
        );
        assert_eq!(*message, want);
    }
}

// -------------------------------------------------------------- Reported

#[test]
fn a_field_of_a_calls_result_is_reported() {
    for (getter, text) in [
        (GET, "Get().N + 1"),
        (GET, "1 + Get().N"),
        (GET, "(Get().N) == (1)"),
        ("func Get(x int) T { return T{} }", "Get(1).N == 1"),
        ("func Get(\n\tx int,\n) T {\n\treturn T{}\n}", "Get(1).N == 1"),
        ("func Get() (T) { return T{} }", "Get().N + 1"),
        ("func Get() (t T) { return }", "Get().N + 1"),
        ("func Get() T { return T{} }\n\nfunc (t T) Get() {}", "Get().N + 1"),
    ] {
        let files = calling(getter, &format!("func use() {{ _ = {text} }}"));
        found(getter, &files, TO_TEXT, &[("a/b.go", text)]);
    }
    let own = new("a/b.go", &format!("{GET}\n\nfunc use() {{ _ = Get().N + 1 }}"));
    found("its own", &[to_text(), own], TO_TEXT, &[("a/b.go", "Get().N + 1")]);
    // The name is bound, but not where it is called.
    let elsewhere = "func use() { _ = Get().N + 1 }\n\nfunc f(Get int) {}";
    found("bound elsewhere", &calling(GET, elsewhere), TO_TEXT, &[("a/b.go", "Get().N + 1")]);
    let package_level = calling(GET, "var n int = Get().N");
    found("both", &package_level, TO_TEXT, &[("a/b.go", "var n int = Get().N")]);
}

#[test]
fn a_var_with_a_written_type_is_reported() {
    for (body, text) in [
        ("func use(t T) { var n int = t.N; _ = n }", "var n int = t.N"),
        ("func use(t *T) { var n int = t.N; _ = n }", "var n int = t.N"),
        ("func (t T) Use() { var n int = t.N; _ = n }", "var n int = t.N"),
        ("func use() {\n\tt := T{}\n\tvar n int = t.N\n\t_ = n\n}", "var n int = t.N"),
        ("func use(t T) { var n int = (t.N); _ = n }", "var n int = (t.N)"),
        ("func use(t T) { var t int = t.N; _ = t }", "var t int = t.N"),
        (
            "func use(t T) {\n\tvar (\n\t\ta int\n\t\tn   int = t.N\n\t)\n\t_, _ = a, n\n}",
            "var n int = t.N",
        ),
    ] {
        found(body, &[to_text(), new("a/b.go", body)], TO_TEXT, &[("a/b.go", text)]);
    }
}

#[test]
fn every_change_of_class_is_reported() {
    for (old, new_type, literal) in [
        ("int", "bool", "1"),
        ("string", "int", "\"x\""),
        ("bool", "string", "true"),
    ] {
        let declared = format!("var n {old} = t.N");
        let body = using(&format!("{declared}; _ = n"));
        let files = [retyped(old, new_type), new("a/b.go", &body)];
        found(&declared, &files, (old, new_type), &[("a/b.go", &declared)]);
        let called = format!("Get().N == {literal}");
        let body = format!("func use() {{ _ = {called} }}");
        let files = [retyped(old, new_type), same("a/get.go", GET), new("a/b.go", &body)];
        found(&called, &files, (old, new_type), &[("a/b.go", &called)]);
    }
}

// ----------------------------------------------------------------- Quiet

#[test]
fn a_change_between_number_types_is_quiet() {
    for ty in ["int64", "float64"] {
        let call = new("a/b.go", "func use() { _ = Get().N + 1 }");
        quiet(ty, &[retyped("int", ty), same("a/get.go", GET), call]);
        let declared = new("a/b.go", &using("var n int = t.N; _ = n"));
        not_ours(ty, &[retyped("int", ty), declared]);
    }
}

#[test]
fn a_function_with_another_result_is_quiet() {
    for (getter, call) in [
        ("func Get() (T, error) { return T{}, nil }", "Get().N + 1"),
        ("func Get() (a, b T) { return }", "Get().N + 1"),
        ("func Get[X any]() T { return T{} }", "Get[int]().N + 1"),
        ("func Get[X any](x X) T { return T{} }", "Get(1).N + 1"),
        ("func Get[T any]() T { panic(0) }", "Get[D]().N + 1"),
        ("func Get() *T { return &T{} }", "Get().N + 1"),
        ("func Get() []T { return nil }", "Get()[0].N + 1"),
        ("func Get() func() T { return nil }", "Get()().N + 1"),
        ("func Get() (x.T) { return x.T{} }", "Get().N + 1"),
        ("func Get(t T) D { return D{} }", "Get(T{}).N + 1"),
        ("func (d D) Get() T { return T{} }", "D{}.Get().N + 1"),
        ("func (d D) Get() T { return T{} }", "Get().N + 1"),
        ("var Get func() T", "Get().N + 1"),
    ] {
        let getter = format!("type D struct{{ N int }}\n\n{getter}");
        let body = format!("func use() {{ _ = {call} }}");
        not_ours(&format!("{getter}: {call}"), &calling(&getter, &body));
    }
}

#[test]
fn a_name_that_may_be_another_function_is_quiet() {
    for body in [
        "func use(Get func() D) { _ = Get().N + 1 }",
        "func use() {\n\tGet := func() D { return D{} }\n\t_ = Get().N + 1\n}",
        "func use() {\n\tvar Get func() D\n\t_ = Get().N + 1\n}",
        "func use() { _ = func(Get func() D) { _ = Get().N + 1 } }",
        "func use(b D) { _ = b.Get().N + 1 }",
    ] {
        let getter = format!("type D struct{{ N int }}\n\n{GET}");
        not_ours(body, &calling(&getter, body));
    }
    let user = || new("a/b.go", "func use() { _ = Get().N + 1 }");
    let one = same("a/get.go", GET);
    not_ours("twice", &[to_text(), one, same("a/more.go", GET), user()]);
    let twice = format!("{GET}\n\n{GET}");
    not_ours("twice in one file", &[to_text(), same("a/get.go", &twice), user()]);
    for path in ["a/get_linux.go", "a/get_test.go"] {
        not_ours(path, &[to_text(), same(path, GET), user()]);
    }
    // The side that changes the field makes `Get` return another struct.
    let d = "package a\n\ntype D struct{ N int }\n\nfunc Get() T { return T{} }\n";
    let other = file("a/get.go", d, &d.replace("T { return T", "D { return D"), d);
    not_ours("now another struct", &[to_text(), other, user()]);
}

#[test]
fn any_other_declaration_or_assignment_is_quiet() {
    for body in [
        "func use(t T) { n := t.N; _ = n }",
        "func use(t T) { var n int64 = t.N; _ = n }",
        "type ID int\n\nfunc use(t T) { var n ID = t.N; _ = n }",
        "func use(t T) { var n = t.N; _ = n }",
        "func use(t T) { var a, b int = t.N, 1; _, _ = a, b }",
        "func use(t T) { var n string = t.N; _ = n }",
        "func use(t T) { var n any = t.N; _ = n }",
        "func use(t T) { var n int = -t.N; _ = n }",
        "func use(t T) { var n int = t.M; _ = n }",
        "func use(t T) {\n\ttype int string\n\tvar n int = t.N\n\t_ = n\n}",
        "func use[int any](t T) { var n int = t.N; _ = n }",
        "func use() {\n\ttype T struct{ N int }\n\tvar t T\n\tvar n int = t.N\n\t_ = n\n}",
        "func use[T D](t T) { var n int = t.N; _ = n }",
        "type D struct{ N int }\n\nfunc use(t D) { var n int = t.N; _ = n }",
        "func use(t other.T) { var n int = t.N; _ = n }",
        "func use() { Get().N = 1 }",
        "func use() { n := Get().N; _ = n }",
    ] {
        not_ours(body, &calling(GET, body));
    }
}

#[test]
fn both_uses_in_another_package_are_quiet() {
    for body in [
        "func F() { _ = a.Get().N + 1 }",
        "func F(t a.T) { var n int = t.N; _ = n }",
    ] {
        let text = format!("package b\n\nimport \"m/a\"\n\n{body}\n");
        let user = file("b/b.go", "", "", &text);
        not_ours(body, &[kept("go.mod", MOD), to_text(), same("a/get.go", GET), user]);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    for statement in ["_ = Get().N + 1", "var n int = t.N; _ = n"] {
        let body = using(statement);
        let get = || same("a/get.go", GET);
        let user = || new("a/b.go", &body);
        let one_side = file("a/b.go", "", &user().user, "");
        quiet("one side only", &[to_text(), get(), one_side]);
        let nothing = file("a/a.go", &to_text().base, &to_text().base, &to_text().base);
        quiet("no change", &[nothing, get(), user()]);
        let both = File { user: to_text().shape, ..to_text() };
        quiet("both changed it", &[both, get(), user()]);
        let left = same("a/c.go", &body.replace("use", "left"));
        quiet("already broken", &[to_text(), get(), left, user()]);
        // The changing side fixed the use, and the other added none.
        let base = format!("{}{PAD}", user().user);
        let fixed = base.replace("t.N", "len(t.N)").replace("+ 1", "+ \"1\"");
        let edited = format!("{base}\nfunc more() {{}}\n");
        quiet("in base", &[to_text(), get(), file("a/b.go", &base, &fixed, &edited)]);
    }
}
