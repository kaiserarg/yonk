//! A Go field one side changes to another basic type, and an operator between
//! it and a literal of the old type that the other side adds (bead
//! yonk-1lp83.218).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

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

/// Exactly these findings, a path and a use each, in both side orders, for a
/// field `N` of `T` that changed from the first type to the second. `yonk
/// check` exits 2 for every kind but `BothEdited`.
fn found(name: &str, files: &[File], (old, new): (&str, &str), uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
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
                symbol: "N".to_string(),
                side: Some(side),
                message: format!(
                    "{shape} changed the field `N` of `T` from `{old}` to `{new}`, \
                     but {user} adds `{text}`"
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
        let ours = |f: &Finding| f.message.contains("changed the field");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

const TO_TEXT: (&str, &str) = ("int", "string");
const USE: (&str, &str) = ("a/b.go", "t.N + 1");

fn to_text() -> File {
    retyped("int", "string")
}

fn using(text: &str) -> String {
    format!("func use(t T) {{ _ = {text} }}")
}

/// The added file with one use.
fn user() -> File {
    new("a/b.go", &using("t.N + 1"))
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let module = "module m\n\ngo 1.21\n";
    let base = "package m\n\ntype T struct {\n\tN int\n}\n";
    let files = [
        file("go.mod", module, module, module),
        file("a.go", base, &base.replace("int", "string"), base),
        file(
            "b.go",
            "package m\n",
            "package m\n",
            "package m\n\nfunc U(t T) int {\n\treturn t.N + 1\n}\n",
        ),
    ];
    found("bead", &files, TO_TEXT, &[("b.go", "t.N + 1")]);
    let all = findings(&files, &merged_all("bead", &files), MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours changed the field `N` of `T` from `int` to `string`, but theirs adds `t.N + 1`"
    );
}

#[test]
fn every_change_of_class_is_reported() {
    for (old, new_type, text) in [
        ("int", "string", "t.N + 1"),
        ("int", "bool", "t.N == 1"),
        ("string", "int", "t.N + \"x\""),
        ("string", "bool", "t.N == `x`"),
        ("bool", "int", "t.N && true"),
        ("bool", "string", "t.N == false"),
        ("float64", "string", "t.N * 1.5"),
        ("complex128", "string", "t.N * 2i"),
        ("rune", "string", "t.N == 'x'"),
        ("uint8", "bool", "t.N & 1"),
    ] {
        let files = [retyped(old, new_type), new("a/b.go", &using(text))];
        found(text, &files, (old, new_type), &[("a/b.go", text)]);
    }
}

#[test]
fn every_operator_is_reported() {
    for text in [
        "t.N + 1", "t.N - 1", "t.N * 2", "t.N / 2", "t.N % 2", "t.N & 2", "t.N | 2", "t.N ^ 2",
        "t.N &^ 2", "t.N << 2", "1 >> t.N", "t.N == 1", "t.N != 1", "t.N < 1", "t.N <= 1",
        "t.N > 1", "1 >= t.N", "1 + t.N", "(t.N) + 1", "((t.N)) == (1)", "t.N + 0x1F",
    ] {
        let files = [to_text(), new("a/b.go", &using(text))];
        found(text, &files, TO_TEXT, &[("a/b.go", text)]);
    }
}

#[test]
fn every_way_to_write_the_declaration_is_reported() {
    for before in [
        "type T struct {\n\tA, N int\n}",
        "type T struct {\n\tN, A int\n}",
        "type T struct{ N int }",
        "type T struct{ A bool; N int }",
        "type T struct {\n\t// N counts; it is int\n\tN int // N int\n}",
        "type T struct {\n\tN int `json:\"n int\"`\n}",
        "type T struct {\n\tE\n\tN  int\n}\n\ntype E struct{}",
        "type (\n\tE bool\n\tT struct {\n\t\tN int\n\t}\n)",
    ] {
        // Only the type itself, the last ` int` before a tag or comment.
        let after = match before {
            b if b.contains("counts") => b.replace("\tN int //", "\tN string //"),
            b if b.contains("json") => b.replace("N int", "N string"),
            b => b.replace(" int", " string"),
        };
        let files = [change(before, &after), user()];
        found(before, &files, TO_TEXT, &[USE]);
    }
}

#[test]
fn every_variable_with_a_written_type_is_reported() {
    for body in [
        "func use(t *T) { _ = t.N + 1 }",
        "func use(s, t T) { _ = t.N + 1 }",
        "func (t T) Use() { _ = t.N + 1 }",
        "func (t *T) Use() { _ = t.N + 1 }",
        "func use() (t T) {\n\t_ = t.N + 1\n\treturn\n}",
        "func use() {\n\tvar t T\n\t_ = t.N + 1\n}",
        "func use() {\n\tt := T{}\n\t_ = t.N + 1\n}",
        "func use() {\n\tt := &T{}\n\t_ = t.N + 1\n}",
        "func use() {\n\tt := new(T)\n\t_ = t.N + 1\n}",
        "func use(t T) { go func() { _ = t.N + 1 }() }",
        "func use(t string) { _ = func(t T) int { return t.N + 1 } }",
        "func use(t T) { _ = t.N +\n\t1 }",
        "func use(t T, m []int) { _ = m[t.N + 1] }",
    ] {
        found(body, &[to_text(), new("a/b.go", body)], TO_TEXT, &[USE]);
    }
}

#[test]
fn uses_are_found_in_any_file_of_the_package() {
    let shape = to_text();
    let body = using("t.N + 1");
    let one = File {
        base: format!("{}{PAD}", shape.base),
        shape: format!("{}{PAD}", shape.shape),
        user: format!("{}{PAD}\n{body}\n", shape.user),
        ..shape.clone()
    };
    found("one file", &[one], TO_TEXT, &[("a/a.go", "t.N + 1")]);
    let test = [shape.clone(), new("a/a_test.go", &body)];
    found("test file", &test, TO_TEXT, &[("a/a_test.go", "t.N + 1")]);
    let other = body.replace("use", "use2");
    let two = [shape.clone(), user(), new("a/c.go", &other)];
    found("two files", &two, TO_TEXT, &[USE, ("a/c.go", "t.N + 1")]);
    let twice = [shape.clone(), new("a/b.go", &format!("{body}\n\n{other}"))];
    found("two uses", &twice, TO_TEXT, &[USE]);
    // The changing side fixed the old use; the other adds one more.
    let base = format!("package a\n\n{}\n{PAD}", body.replace("use", "old"));
    let fixed = base.replace("t.N + 1", "t.N + \"1\"");
    let beside = file("a/b.go", &base, &fixed, &format!("{base}\n{body}\n"));
    found("beside a fixed one", &[shape, beside], TO_TEXT, &[USE]);
}

#[test]
fn a_named_type_counts_when_its_declaration_is_in_the_merge() {
    for (types, reported) in [
        ("type ID string", true),
        ("type ID = string", true),
        ("type ID Key\n\ntype Key string", true),
        ("type (\n\tID string\n\tKey int\n)", true),
        ("type ID int", false),
        ("type ID Key", false),
        ("type ID struct{}", false),
        ("type ID []string", false),
        ("type ID[X any] string", false),
        ("type Key string", false),
    ] {
        let files = [retyped("int", "ID"), same("a/id.go", types), user()];
        if reported {
            found(types, &files, ("int", "ID"), &[USE]);
        } else {
            not_ours(types, &files);
        }
    }
    let files = [
        retyped("ID", "string"),
        same("a/id.go", "type ID int"),
        user(),
    ];
    found("from a named type", &files, ("ID", "string"), &[USE]);
    // Types that lead to each other, which Go refuses.
    let cycle = same("a/id.go", "type ID Key\n\ntype Key ID");
    not_ours("cycle", &[retyped("int", "ID"), cycle, user()]);
    let linux = same("a/id_linux.go", "type ID string");
    not_ours("one system", &[retyped("int", "ID"), linux, user()]);
}

// ----------------------------------------------------------------- Quiet

#[test]
fn a_change_between_number_types_is_quiet() {
    for new_type in ["int64", "float64", "uint8", "rune"] {
        quiet(new_type, &[retyped("int", new_type), user()]);
    }
}

#[test]
fn a_named_type_that_is_not_in_the_merge_is_quiet() {
    quiet("to", &[retyped("int", "ID"), user()]);
    quiet("from", &[retyped("ID", "string"), user()]);
    quiet("qualified", &[retyped("int", "x.ID"), user()]);
}

#[test]
fn anything_but_a_literal_is_quiet() {
    for body in [
        "func use(t T, x int) { _ = t.N + x }",
        "const one = 1\n\nfunc use(t T) { _ = t.N + one }",
        "func use(t T) { _ = t.N + one() }\n\nfunc one() int { return 1 }",
        "func use(t T) { _ = t.N + int(1) }",
        "func use(t, u T) { _ = t.N + u.N }",
        "func use(t T) { _ = t.N + -1 }",
        "func use(t T) { t.N = 1 }",
        "func use(t T) { t.N += 1 }",
        "func use(t T) { _ = -t.N }",
        "func use(t T) { println(t.N, 1) }",
        "// t.N + 1\nvar use = \"t.N + 1\"",
        // A literal of the new class.
        "func use(t T) { _ = t.N + \"x\" }",
    ] {
        not_ours(body, &[to_text(), new("a/b.go", body)]);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let shape = to_text();
    let text = user().user;
    let one_side = file("a/b.go", "", &text, "");
    quiet("one side did both", &[shape.clone(), one_side]);
    let nothing = file("a/a.go", &shape.base, &shape.base, &shape.base);
    quiet("no change", &[nothing, user()]);
    let both = File {
        user: shape.shape.clone(),
        ..shape.clone()
    };
    quiet("both changed", &[both, user()]);
    let left = same("a/c.go", &using("t.N + 1").replace("use", "left"));
    quiet("already broken", &[shape.clone(), left, user()]);
    let base = format!("{text}{PAD}");
    let fixed = base.replace("t.N + 1", "t.N + \"1\"");
    let edited = format!("{base}\nfunc more() {{}}\n");
    let edited = file("a/b.go", &base, &fixed, &edited);
    quiet("no use added", &[shape, edited]);
}

#[test]
fn another_type_or_an_unknown_one_is_quiet() {
    let d = "type D struct {\n\tN int\n\tt T\n}\n\nfunc get() D { return D{} }\n\nvar global T";
    let control = [to_text(), same("a/d.go", d), user()];
    found("control", &control, TO_TEXT, &[USE]);
    for body in [
        "func use(d D) { _ = d.N + 1 }",
        "func use() { _ = get().N + 1 }",
        "func use(d D) { _ = d.t.N + 1 }",
        "func use() { _ = global.N + 1 }",
        "func use(t T) {\n\t{\n\t\tt := get()\n\t\t_ = t.N + 1\n\t}\n}",
        "func use(t T) { _ = func(t D) int { return t.N + 1 } }",
        "func use(t T) {\n\tfor _, t := range []D{} {\n\t\t_ = t.N + 1\n\t}\n}",
        "func use(t T) {\n\tif t := get(); true {\n\t\t_ = t.N + 1\n\t}\n}",
        "func use(t T, v any) {\n\tswitch t := v.(type) {\n\tcase D:\n\t\t_ = t.N + 1\n\t}\n}",
        "func use(t other.T) { _ = t.N + 1 }",
        "func use(t []T) { _ = t[0].N + 1 }",
        "import t \"x/t\"\n\nfunc use() { _ = t.N + 1 }",
        "import T \"x/t\"\n\nfunc use(t T) { _ = t.N + 1 }",
        "func use() {\n\ttype T struct{ N int }\n\tvar t T\n\t_ = t.N + 1\n}",
        "func use[T D](t T) { _ = t.N + 1 }",
        "type Box[X any] struct{ v X }\n\nfunc (b *Box[T]) Use(t T) { _ = t.N + 1 }",
    ] {
        not_ours(body, &[to_text(), same("a/d.go", d), new("a/b.go", body)]);
    }
}

#[test]
fn another_package_is_quiet() {
    for (path, package) in [("a/b_test.go", "a_test"), ("b/b.go", "a"), ("b/b.go", "b")] {
        let text = format!("package {package}\n\n{}\n\n{}\n", with("int"), using("t.N + 1"));
        not_ours(package, &[to_text(), file(path, "", "", &text)]);
    }
}

#[test]
fn an_unclear_declaration_is_quiet() {
    for (name, before, after) in [
        ("generic", "type T[X any] struct{ N int }", "type T[X any] struct{ N string }"),
        ("alias", "type T = struct{ N int }", "type T = struct{ N string }"),
        ("pointer", "type T struct{ N int }", "type T struct{ N *string }"),
        ("inner struct", "type T struct{ I struct{ N int } }", "type T struct{ I struct{ N string } }"),
        ("now embedded", "type T struct{ N int }", "type T struct{ N }\n\ntype N string"),
        ("deleted", "type T struct{ N int }", "type T struct{ M string }"),
    ] {
        not_ours(name, &[change(before, after), user()]);
    }
    let again = same("a/c.go", &with("int"));
    not_ours("declared twice", &[to_text(), again, user()]);
    let hidden = same("a/c.go", "type string int");
    not_ours("a basic name", &[to_text(), hidden, user()]);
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
    let shape = to_text();
    let body = using("t.N + 1");
    quiet("tagged struct", &[tagged(&shape), user()]);
    quiet("tagged use", &[shape.clone(), tagged(&user())]);
    let linux = File {
        path: "a/a_linux.go",
        ..shape.clone()
    };
    quiet("struct for one system", &[linux, user()]);
    quiet("use for one system", &[shape.clone(), new("a/b_linux.go", &body)]);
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
    quiet("template", &[shape.clone(), user(), template]);
    let files = [shape, user()];
    let mut merged = merged_all("unparsable", &files);
    merged[1].push_str("func (\n");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}
