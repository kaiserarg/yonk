//! A Go field one side turns into a method, or a variable into a function,
//! and a use written for the old form that the other side adds (bead
//! yonk-uqtrz).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that converts the
/// field or variable and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

const FIELD: &str = "type C struct{ Timeout int }";
const METHOD: &str = "type C struct{ t int }\n\nfunc (c C) Timeout() int { return c.t }";
const VAR: &str = "var Root = \"x\"";
const FUNC: &str = "func Root() string { return \"x\" }";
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

/// `a/a.go`, where one side replaces `old` with `new`.
fn change(old: &str, new: &str) -> File {
    let old = format!("package a\n\n{old}\n");
    file("a/a.go", &old, &format!("package a\n\n{new}\n"), &old)
}

fn to_method() -> File {
    change(FIELD, METHOD)
}

fn to_func() -> File {
    change(VAR, FUNC)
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

/// Exactly these findings, a path and a use each, in both side orders.
/// `did` is the kind and name of what was converted. `yonk check` exits 2 for
/// every kind but `BothEdited`.
fn found(name: &str, files: &[File], did: (&str, &str), uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    let (old, symbol) = did;
    let new = if old == "field" { "method" } else { "function" };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (shape, user) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want: Vec<Finding> = uses
            .iter()
            .map(|(path, text)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::ArityMismatch,
                symbol: symbol.to_string(),
                side: Some(side),
                message: format!(
                    "{shape} made the {old} `{symbol}` a {new}, \
                     but {user} reads it without a call: `{text}`"
                ),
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
        let ours = |f: &Finding| f.message.contains("reads it without a call");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

const TIMEOUT: (&str, &str) = ("field", "Timeout");
const ROOT: (&str, &str) = ("variable", "Root");

/// Both conversions, with a use that each breaks.
fn both() -> [(File, (&'static str, &'static str), &'static str); 2] {
    [
        (to_method(), TIMEOUT, "c.Timeout + 1"),
        (to_func(), ROOT, "Root + \"/b\""),
    ]
}

fn using(text: &str) -> String {
    format!("func use(c C) {{ _ = {text} }}")
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_cases_are_reported_once() {
    let user = new("a/b.go", "func use(c C) int { return c.Timeout + 1 }");
    let files = [to_method(), user];
    found("field", &files, TIMEOUT, &[("a/b.go", "c.Timeout + 1")]);
    let all = findings(&files, &merged_all("field", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs made the field `Timeout` a method, but ours reads it without a call: \
         `c.Timeout + 1`"
    );
    let user = new("a/b.go", "func use() string { return Root + \"/b\" }");
    let files = [to_func(), user];
    found("variable", &files, ROOT, &[("a/b.go", "Root + \"/b\"")]);
    let all = findings(&files, &merged_all("variable", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs made the variable `Root` a function, but ours reads it without a call: \
         `Root + \"/b\"`"
    );
}

#[test]
fn every_way_to_write_the_declaration_is_reported() {
    let method = "func (c *C) Timeout() int { return c.t }";
    for (before, after) in [
        ("type C struct {\n\tN       int\n\tTimeout int\n}", "type C struct {\n\tN int\n\tt int\n}"),
        ("type C struct {\n\tX, Timeout int\n}", "type C struct {\n\tX, t int\n}"),
        ("type C struct{ X, Timeout int }", "type C struct{ X, t int }"),
        ("type C struct {\n\tD\n\tTimeout int\n}", "type C struct {\n\tD\n\tt int\n}"),
        (
            "type (\n\tE int\n\tC struct {\n\t\tTimeout int\n\t}\n)",
            "type (\n\tE int\n\tC struct {\n\t\tt int\n\t}\n)",
        ),
    ] {
        let files = [
            change(before, &format!("{after}\n\n{method}")),
            new("a/b.go", &using("c.Timeout + 1")),
        ];
        found(before, &files, TIMEOUT, &[("a/b.go", "c.Timeout + 1")]);
    }
    for (before, after) in [
        ("var Root string", FUNC.to_string()),
        (
            "var (\n\tOther = 1\n\tRoot  = \"x\"\n)",
            format!("var (\n\tOther = 1\n)\n\n{FUNC}"),
        ),
    ] {
        let files = [change(before, &after), new("a/b.go", &using("Root + \"/b\""))];
        found(before, &files, ROOT, &[("a/b.go", "Root + \"/b\"")]);
    }
}

#[test]
fn every_operator_no_function_allows_is_reported() {
    for (shape, did, name) in [(to_method(), TIMEOUT, "c.Timeout"), (to_func(), ROOT, "Root")] {
        for text in [
            "X - 1", "1 + X", "X * 2", "X / 2", "X % 2", "X & 2", "X | 2", "X ^ 2", "X &^ 2",
            "X << 2", "1 >> X", "X < 2", "X <= 2", "X > 2", "X >= 2", "X == 2", "2 != X",
            "(X) + 1", "((X)) == 1", "X[0]", "(X)[0]", "X[1:]", "X[:1]",
        ] {
            let text = text.replace('X', name);
            let files = [shape.clone(), new("a/b.go", &using(&text))];
            found(&text, &files, did, &[("a/b.go", &text)]);
        }
    }
}

#[test]
fn every_variable_with_a_written_type_is_reported() {
    for body in [
        "func use(c *C) { _ = c.Timeout + 1 }",
        "func use(a, c C) { _ = c.Timeout + 1 }",
        "func (c *C) Use() { _ = c.Timeout + 1 }",
        "func use() (c C) {\n\t_ = c.Timeout + 1\n\treturn\n}",
        "func use() {\n\tvar c C\n\t_ = c.Timeout + 1\n}",
        "func use() {\n\tc := C{}\n\t_ = c.Timeout + 1\n}",
        "func use() {\n\tc := &C{}\n\t_ = c.Timeout + 1\n}",
        "func use() {\n\tc := new(C)\n\t_ = c.Timeout + 1\n}",
        "func use(c C) { go func() { _ = c.Timeout + 1 }() }",
        "func use(c C) { _ = c.Timeout +\n\t1 }",
        "func use(c C) { f(c.Timeout + 1) }",
        "func use(c C, m []int) { _ = m[c.Timeout + 1] }",
    ] {
        let files = [to_method(), new("a/b.go", body)];
        found(body, &files, TIMEOUT, &[("a/b.go", "c.Timeout + 1")]);
    }
}

#[test]
fn uses_are_found_in_any_file_of_the_package() {
    for (shape, did, text) in both() {
        let body = using(text);
        let one = File {
            base: format!("{}{PAD}", shape.base),
            shape: format!("{}{PAD}", shape.shape),
            user: format!("{}{PAD}\n{body}\n", shape.user),
            ..shape.clone()
        };
        found("one file", std::slice::from_ref(&one), did, &[("a/a.go", text)]);
        let at_root = File { path: "a.go", ..one };
        found("no directory", &[at_root], did, &[("a.go", text)]);
        let test = [shape.clone(), new("a/a_test.go", &body)];
        found("test file", &test, did, &[("a/a_test.go", text)]);
        let other = body.replace("use", "use2");
        let two = [shape.clone(), new("a/b.go", &body), new("a/c.go", &other)];
        found("two files", &two, did, &[("a/b.go", text), ("a/c.go", text)]);
        let twice = [shape.clone(), new("a/b.go", &format!("{body}\n\n{other}"))];
        found("two uses", &twice, did, &[("a/b.go", text)]);
        // The converting side fixed the old use; the other adds one more.
        let base = format!("package a\n\n{}\n{PAD}", body.replace("use", "old"));
        let called = text.replace(" + ", "() + ");
        let beside = file(
            "a/b.go",
            &base,
            &base.replace(text, &called),
            &format!("{base}\n{body}\n"),
        );
        found("beside a fixed one", &[shape, beside], did, &[("a/b.go", text)]);
    }
}

// ----------------------------------------------------------------- Quiet

#[test]
fn a_value_passed_on_purpose_is_quiet() {
    for (shape, name) in [(to_method(), "c.Timeout"), (to_func(), "Root")] {
        for body in [
            "func use(c C) { f(X) }",
            "func use(c C) {\n\tx := X\n\t_ = x\n}",
            "func use(c C) any { return X }",
            "func use(c C) { _ = X == nil }",
            "func use(c C) { _ = nil != (X) }",
            "func use(c C) { _ = m[X] }",
            "func use(c C) { _ = []any{X} }",
            "func use(c C) { _ = X() + 1 }",
            "func use(c C) { _ = X()[0] }",
            "func use(c C) { _ = f(X) + 1 }",
            "// X + 1\nvar use = \"X + 1\"",
        ] {
            let body = body.replace('X', name);
            quiet(&body, &[shape.clone(), new("a/b.go", &body)]);
        }
    }
}

#[test]
fn another_type_or_an_unknown_one_is_quiet() {
    let d = "type D struct {\n\tTimeout int\n\tc       C\n}\n\nfunc get() D { return D{} }";
    let control = new("a/b.go", &using("c.Timeout + 1"));
    let files = [to_method(), same("a/d.go", d), control];
    found("control", &files, TIMEOUT, &[("a/b.go", "c.Timeout + 1")]);
    for body in [
        "func use(d D) { _ = d.Timeout + 1 }",
        "func use() { _ = get().Timeout + 1 }",
        "func use(x D) { _ = x.c.Timeout + 1 }",
        "func use() {\n\tc := get()\n\t_ = c.Timeout + 1\n}",
        "func use(c C) {\n\t{\n\t\tc := get()\n\t\t_ = c.Timeout + 1\n\t}\n}",
        "func use(c C) { _ = func(c D) int { return c.Timeout + 1 } }",
        "func use(c C) {\n\tfor _, c := range []D{} {\n\t\t_ = c.Timeout + 1\n\t}\n}",
        "func use(c other.C) { _ = c.Timeout + 1 }",
        "import c \"x/c\"\n\nfunc use() { _ = c.Timeout + 1 }",
        "func use() {\n\ttype C struct{ Timeout int }\n\tvar c C\n\t_ = c.Timeout + 1\n}",
        "func use[C D](c C) { _ = c.Timeout + 1 }",
        "type Box[T any] struct{ v T }\n\nfunc (b *Box[C]) Use(c C) { _ = c.Timeout + 1 }",
    ] {
        not_ours(body, &[to_method(), same("a/d.go", d), new("a/b.go", body)]);
    }
}

#[test]
fn something_else_named_like_the_variable_is_quiet() {
    for body in [
        "func use(Root string) { _ = Root + \"/b\" }",
        "func use() {\n\tRoot := \"y\"\n\t_ = Root + \"/b\"\n}",
        "func use() {\n\tvar Root = \"y\"\n\t_ = Root + \"/b\"\n}",
        "func use() {\n\tconst Root = \"y\"\n\t_ = Root + \"/b\"\n}",
        "func use(all []string) {\n\tfor _, Root := range all {\n\t\t_ = Root + \"/b\"\n\t}\n}",
        "func use[Root any](x Root) { _ = Root + 1 }",
        "type Box[T any] struct{ v T }\n\nfunc (b *Box[Root]) Use() { _ = Root + 1 }",
        "import Root \"x/root\"\n\nfunc use() { _ = Root.X + 1 }",
        "import . \"x/root\"\n\nfunc use() { _ = Root + \"/b\" }",
        "import \"x/root\"\n\nfunc use() { _ = root.Root + \"/b\" }",
        "func use(d D) { _ = d.Root + \"/b\" }",
    ] {
        not_ours(body, &[to_func(), new("a/b.go", body)]);
    }
}

#[test]
fn another_package_is_quiet() {
    for (shape, _, text) in both() {
        for (path, package) in [("a/b_test.go", "a_test"), ("b/b.go", "a"), ("b/b.go", "b")] {
            let body = format!(
                "type C struct{{ Timeout int }}\n\nvar Root = \"y\"\n\n{}",
                using(text)
            );
            let f = file(path, "", "", &format!("package {package}\n\n{body}\n"));
            not_ours(package, &[shape.clone(), f]);
        }
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    for (shape, _, text) in both() {
        let body = using(text);
        let user = || new("a/b.go", &body);
        let text_of_user = user().user;
        let one_side = file("a/b.go", "", &text_of_user, "");
        quiet("one side did both", &[shape.clone(), one_side]);
        let both = File {
            user: shape.shape.clone(),
            ..shape.clone()
        };
        quiet("both converted", &[both, user()]);
        let left = same("a/c.go", &body.replace("use", "left"));
        quiet("already broken", &[shape.clone(), left, user()]);
        let base = format!("{text_of_user}{PAD}");
        let fixed = base.replace(text, &text.replace(" + ", "() + "));
        let edited = format!("{base}\nfunc more() {{}}\n");
        let edited = file("a/b.go", &base, &fixed, &edited);
        quiet("no use added", &[shape, edited]);
    }
}

#[test]
fn an_unclear_declaration_is_quiet() {
    let method = "func (c C) Timeout() int { return 1 }";
    for (name, before, after) in [
        (
            "generic type",
            "type C[T any] struct{ Timeout int }",
            "type C[T any] struct{}\n\nfunc (c C[T]) Timeout() int { return 1 }".to_string(),
        ),
        ("field kept", FIELD, format!("{FIELD}\n\n{method}")),
        ("no field", "type C struct{} // Timeout", format!("type C struct{{}}\n\n{method}")),
        ("no struct", FIELD, format!("type C int\n\n{method}")),
        ("alias", "type C = struct{ Timeout int }", format!("type C = D\n\n{method}")),
        ("now an interface", FIELD, "type C interface{ Timeout() int }".to_string()),
    ] {
        let user = new("a/b.go", &using("c.Timeout + 1"));
        not_ours(name, &[change(before, &after), user]);
    }
    for (name, before, after) in [
        ("generic function", VAR, "func Root[T any]() T { panic(1) }"),
        ("constant", "const Root = \"x\"", FUNC),
        ("still a variable", VAR, "var Root = func() string { return \"x\" }"),
    ] {
        let user = new("a/b.go", &using("Root + \"/b\""));
        not_ours(name, &[change(before, after), user]);
    }
    // Another spec of an unsplit group declares the name again.
    let again = new("a/c.go", "var A, Root = 1, \"y\"");
    not_ours("declared again", &[to_func(), again, new("a/b.go", &using("Root + \"/b\""))]);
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
    for (shape, _, text) in both() {
        let body = using(text);
        let user = new("a/b.go", &body);
        quiet("tagged definition", &[tagged(&shape), user.clone()]);
        quiet("tagged use", &[shape.clone(), tagged(&user)]);
        let linux = File {
            path: "a/a_linux.go",
            ..shape.clone()
        };
        quiet("definition for one system", &[linux, user.clone()]);
        let linux = new("a/b_linux.go", &body);
        quiet("use for one system", &[shape.clone(), linux]);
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
