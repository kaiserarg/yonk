//! A Go method one side gives a pointer receiver, and a value the other side
//! passes to a function whose parameter is an interface with that method (bead
//! yonk-1lp83.206). `check_receiver_go.rs` has the assignments and the returns.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// receiver and on the side that adds the argument.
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

/// A new file of the side that adds the argument: `package a` and `body`.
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

/// Exactly one finding on `C.Do` and the `value` passed to `func`, in both
/// side orders.
fn found(name: &str, files: &[File], path: &str, func: &str, value: &str) {
    let added = format!("passed `{value}` to `{func}` as `I`");
    found_one(name, files, path, "Do", &added);
}

/// The declaration of `Use`, and the call of it.
const USE: &str = "func Use(i I) {}";
const CALL: &str = "func U() {\n\tUse(C{})\n}";

/// `a/use.go`, which declares `Use` in every version.
fn declared() -> File {
    same("a/use.go", USE)
}

#[test]
fn the_beads_case_is_reported_once() {
    let go_mod = "module m\n\ngo 1.21\n";
    let a = "package m\n\ntype I interface{ Run() }\n\ntype C struct{}\n\n\
             func (C) Run() {}\n\nfunc Use(i I) {}\n";
    let b = "package m\n";
    let files = [
        file("go.mod", go_mod, go_mod, go_mod),
        file("a.go", a, &a.replace("(C)", "(*C)"), a),
        file("b.go", b, b, "package m\n\nfunc U() {\n\tUse(C{})\n}\n"),
    ];
    let name = "go-ptr-iface-arg";
    found_one(name, &files, "b.go", "Run", "passed `C{}` to `Use` as `I`");
    let all = findings(&files, &merged_all(name, &files), MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours gave `C.Run` a pointer receiver, so `C{}` no longer implements `I`, \
         but theirs passed `C{}` to `Use` as `I`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_way_to_write_the_argument_is_reported() {
    let long = format!("C{{n: 1{}}}", " + 1".repeat(20));
    let long_call = format!("func U() {{ Use({long}) }}");
    for (decl, call, value) in [
        (USE, "func U() { Use((C{})) }", "C{}"),
        (USE, "func U() { Use(C{n: 1}) }", "C{n: 1}"),
        (USE, "func U() {\n\tUse(C{\n\t\tn: 1,\n\t})\n}", "C{...}"),
        (USE, "func U() {\n\tUse(\n\t\tC{},\n\t)\n}", "C{}"),
        (USE, &long_call, "C{...}"),
        (USE, "func U() { go Use(C{}) }", "C{}"),
        (USE, "func U() { defer Use(C{}) }", "C{}"),
        (USE, "func U() { func() { Use(C{}) }() }", "C{}"),
        ("func Use(i I) int { return 0 }", "var N = Use(C{})", "C{}"),
        ("func Use(n int, i I) {}", "func U() { Use(1, C{}) }", "C{}"),
        ("func Use(a, b I) {}", "func U() { Use(nil, C{}) }", "C{}"),
        ("func Use(I) {}", CALL, "C{}"),
        ("func Use(int, I) {}", "func U() { Use(1, C{}) }", "C{}"),
        // Two in one file are one finding.
        (USE, "func U() {\n\tUse(C{n: 1})\n\tUse(C{})\n}", "C{n: 1}"),
        // A name is hidden only in its scope.
        (USE, "func f(Use int) {}\n\nfunc U() { Use(C{}) }", "C{}"),
        (USE, "func U() {\n\tUse(C{})\n\tUse := 1\n\t_ = Use\n}", "C{}"),
    ] {
        let files = [receiver(), same("a/use.go", decl), new("a/b.go", call)];
        found(&format!("{decl}\n{call}"), &files, "a/b.go", "Use", value);
    }
}

#[test]
fn the_function_may_be_in_any_changed_file() {
    let both = new("a/b.go", &format!("{USE}\n\n{CALL}"));
    found("a new function", &[receiver(), both], "a/b.go", "Use", "C{}");
    let files = [receiver(), new("a/use.go", USE), new("a/b.go", CALL)];
    found("two new files", &files, "a/b.go", "Use", "C{}");
    let base = format!("{VALUE}\n{USE}\n{PAD}");
    let one = file(
        "a/a.go",
        &base,
        &format!("{POINTER}\n{USE}\n{PAD}"),
        &format!("{base}\n{CALL}\n"),
    );
    found("one file", &[one], "a/a.go", "Use", "C{}");
    let any = format!("package a\n\nfunc Use(i any) {{}}\n\n{CALL}\n");
    let param = file("a/b.go", &any, &any, &any.replace("any", "I"));
    found("a parameter", &[receiver(), param], "a/b.go", "Use", "C{}");
}

#[test]
fn a_var_is_named_first() {
    let var = new("a/b.go", &format!("{CALL}\n\nvar X I = C{{}}"));
    let added = "added `var X I = C{}`";
    found_one("var", &[receiver(), declared(), var], "a/b.go", "Do", added);
    // Both sides fixed the call of base, which must not hide the new `var`.
    let base = format!("package a\n\n{CALL}\n{PAD}");
    let fixed = base.replace("C{}", "&C{}");
    let user = format!("{fixed}\nvar X I = C{{}}\n");
    let files = [receiver(), declared(), file("a/b.go", &base, &fixed, &user)];
    found_one("a fixed call", &files, "a/b.go", "Do", added);
}

#[test]
fn a_pointer_is_quiet() {
    for call in [
        "func U() { Use(&C{}) }",
        "func U() { Use((&C{})) }",
        "func U() { Use(new(C)) }",
        "func U() {\n\tc := &C{}\n\tUse(c)\n}",
    ] {
        quiet(call, &[receiver(), declared(), new("a/b.go", call)]);
    }
}

#[test]
fn a_parameter_that_is_not_exactly_the_interface_is_quiet() {
    for decl in [
        "func Use(i any) {}",
        "func Use(i interface{}) {}",
        "func Use(i interface{ Do() }) {}",
        "func Use(i C) {}",
        "func Use(i *I) {}",
        "func Use(i []I) {}",
        "func Use(i ...I) {}",
        "func Use(i func(I)) {}",
        "import \"x/other\"\n\nfunc Use(i other.I) {}",
        "type J interface{}\n\nfunc Use(i J) {}",
        "type J interface{ Len() int }\n\nfunc (c C) Len() int { return 0 }\n\nfunc Use(i J) {}",
        "type J = I\n\nfunc Use(i J) {}",
    ] {
        quiet(decl, &[receiver(), same("a/use.go", decl), new("a/b.go", CALL)]);
    }
    let second = same("a/use.go", "func Use(i I, x any) {}");
    let call = new("a/b.go", "func U() { Use(nil, C{}) }");
    quiet("another parameter", &[receiver(), second, call]);
}

#[test]
fn a_shadowed_function_name_is_quiet() {
    for call in [
        "func U(Use func(any)) { Use(C{}) }",
        "func U() (Use func(any)) {\n\tUse(C{})\n\treturn\n}",
        "func U() {\n\tUse := func(any) {}\n\tUse(C{})\n}",
        "func U() {\n\tvar Use func(any)\n\tUse(C{})\n}",
        "func U() {\n\tUse := func(any) {}\n\tfunc() { Use(C{}) }()\n}",
        "func U(all []func(any)) {\n\tfor _, Use := range all {\n\t\tUse(C{})\n\t}\n}",
        "func U() {\n\ttype Use C\n\t_ = Use(C{})\n}",
        "func U[Use any]() { _ = Use(C{}) }",
    ] {
        quiet(call, &[receiver(), declared(), new("a/b.go", call)]);
    }
}

#[test]
fn an_unclear_call_is_quiet() {
    for call in [
        "type T struct{}\n\nfunc (T) Use(i any) {}\n\nfunc U(x T) { x.Use(C{}) }",
        "import \"x/other\"\n\nfunc U() { other.Use(C{}) }",
        "import \"x/other\"\n\nfunc U() { Use(other.C{}) }",
        "func U() {\n\ttype I any\n\tUse(C{})\n}",
        "func U() {\n\ttype C struct{ I }\n\tUse(C{})\n}",
        "func U() { Use(C{}, 1) }",
        "func U() { Use([]I{}...) }",
        "// Use(C{})\nvar s = \"Use(C{})\"",
    ] {
        quiet(call, &[receiver(), declared(), new("a/b.go", call)]);
    }
    let generic = same("a/use.go", "func Use[T I](i T) {}");
    quiet("generic", &[receiver(), generic.clone(), new("a/b.go", CALL)]);
    let explicit = new("a/b.go", "func U() { Use[C](C{}) }");
    quiet("type arguments", &[receiver(), generic, explicit]);
    let twice = [receiver(), declared(), same("a/c.go", USE), new("a/b.go", CALL)];
    quiet("declared twice", &twice);
    quiet("not declared", &[receiver(), new("a/b.go", CALL)]);
}

#[test]
fn files_outside_the_build_or_package_are_quiet() {
    let tagged = |body: &str| format!("//go:build linux\n\npackage a\n\n{body}\n");
    let call = file("a/b.go", "", "", &tagged(CALL));
    quiet("the call's file", &[receiver(), declared(), call]);
    let text = tagged(USE);
    let decl = file("a/use.go", &text, &text, &text);
    quiet("the function's file", &[receiver(), decl, new("a/b.go", CALL)]);
    let named = same("a/use_linux.go", USE);
    quiet("platform name", &[receiver(), named, new("a/b.go", CALL)]);
    let other = file("a/b_test.go", "", "", &format!("package a_test\n\n{CALL}\n"));
    quiet("another package", &[receiver(), declared(), other]);
    quiet("another directory", &[receiver(), declared(), new("b/b.go", CALL)]);
}

#[test]
fn a_type_that_embeds_another_is_quiet() {
    for embedded in ["B", "*B"] {
        let c = receiver_with(
            "type C struct{ n int }",
            &format!("type B struct{{}}\n\ntype C struct {{\n\tn int\n\t{embedded}\n}}"),
        );
        quiet(embedded, &[c, declared(), new("a/b.go", CALL)]);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = format!("package a\n\n{CALL}\n");
    let own = file("a/b.go", "", &used, "");
    quiet("one side did both", &[receiver(), declared(), own]);
    let left = same("a/c.go", "func Old() { Use(C{}) }");
    let files = [receiver(), declared(), left, new("a/b.go", CALL)];
    quiet("the changing side is broken", &files);
    let left = same("a/c.go", "func Old() { Use(C{}) }");
    let var = new("a/b.go", "var X I = C{}");
    quiet("broken by a call", &[receiver(), declared(), left, var]);
    let before = file("a/a.go", POINTER, POINTER, POINTER);
    quiet("a pointer in base", &[before, declared(), new("a/b.go", CALL)]);
    // The call is in base, and the changing side fixed it.
    let base = format!("{used}{PAD}");
    let fixed = file(
        "a/b.go",
        &base,
        &base.replace("C{}", "&C{}"),
        &format!("{base}\nfunc more() {{}}\n"),
    );
    quiet("nothing added", &[receiver(), declared(), fixed]);
    let text = format!("package a\n\n{USE}\n");
    let any = file("a/use.go", &text, &text.replace("i I", "i any"), &text);
    quiet("a wider parameter", &[receiver(), any, new("a/b.go", CALL)]);
}
