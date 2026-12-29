//! A Go function whose signature one side changes, and a call the other side
//! adds that passes the function as a value (bead yonk-1lp83.217).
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

/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n\nfunc one() {}\n\nfunc two() {}\n";

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// A file of `package a` with this body in base, on the side that changes the
/// function and on the side that adds the call.
fn versions(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    let text = |body: &str| format!("package a\n\n{body}\n");
    file(path, &text(base), &text(changer), &text(user))
}

/// `a/a.go`, where one side changes the function `from` to `to`.
fn changed(from: &str, to: &str) -> File {
    versions("a/a.go", from, to, from)
}

/// `a/a.go`, where one side gives `H` a second parameter.
fn wider() -> File {
    changed(ONE, TWO)
}

/// `a/b.go` with `decl` in every version, and `call` on the side that adds it.
fn uses(decl: &str, call: &str) -> File {
    versions("a/b.go", decl, decl, &format!("{decl}\n\n{call}"))
}

/// A file of `package a` that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    versions(path, body, body, body)
}

const ONE: &str = "func H(a int) int { return a }";
const TWO: &str = "func H(a, b int) int { return a + b }";
/// The declaration of `Use`, and the call of it.
const USE: &str = "func Use(f func(int) int) {}";
const CALL: &str = "func U() {\n\tUse(H)\n}";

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

/// Every finding, of any kind, when `side` changes the function.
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

/// Exactly one finding on `H`, in both side orders: its signature `was` what
/// the added `call` takes, and `is` another one in the merge.
fn found(name: &str, files: &[File], path: &str, call: &str, was: &str, is: &str) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (changer, user) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "H".to_string(),
            side: Some(side),
            message: format!(
                "{changer} changed `H` from `{was}` to `{is}`, but {user} added `{call}`, \
                 which takes a `{was}`"
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// [`found`] for `H` with a second parameter and an added `Use(H)`.
fn found_wider(name: &str, files: &[File], path: &str, call: &str) {
    let (was, is) = ("func(int) int", "func(int, int) int");
    found(name, files, path, call, was, is);
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// [`quiet`] when one side changes `H` from `from` to `to`, and the other adds
/// `Use(H)`, where `Use` is declared by `decl`.
fn quiet_change(from: &str, to: &str, decl: &str) {
    let name = format!("{from}\n{to}\n{decl}");
    quiet(&name, &[changed(from, to), uses(decl, CALL)]);
}

#[test]
fn the_beads_case_is_reported_once() {
    let go_mod = "module m\n\ngo 1.21\n";
    let a = "package m\n\nfunc H(a int) int { return a }\n";
    let b = "package m\n\nfunc Use(f func(int) int) {}\n";
    let files = [
        file("go.mod", go_mod, go_mod, go_mod),
        file("a.go", a, "package m\n\nfunc H(a, b int) int { return a + b }\n", a),
        file("b.go", b, b, &format!("{b}\nfunc U() {{\n\tUse(H)\n}}\n")),
    ];
    found_wider("go-func-value", &files, "b.go", "Use(H)");
    let all = findings(&files, &merged_all("", &files), MergeSide::Ours);
    assert_eq!(
        all[0].message,
        "ours changed `H` from `func(int) int` to `func(int, int) int`, but theirs added \
         `Use(H)`, which takes a `func(int) int`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_clear_change_of_the_signature_is_reported() {
    for (from, to, was, is) in [
        ("func H(a int) {}", "func H(a string) {}", "func(int)", "func(string)"),
        ("func H(a int) {}", "func H() {}", "func(int)", "func()"),
        ("func H(a int) {}", "func H(a int) error { return nil }", "func(int)", "func(int) error"),
        (
            "func H(a int) error { return nil }",
            "func H(a int) (int, error) { return a, nil }",
            "func(int) error",
            "func(int) (int, error)",
        ),
        ("func H(a int) {}", "func H(a ...int) {}", "func(int)", "func(...int)"),
        ("func H(a int) {}", "func H(a int, b ...int) {}", "func(int)", "func(int, ...int)"),
        ("func H(a int) {}", "func H(a []int) {}", "func(int)", "func([]int)"),
        ("func H(a []int) {}", "func H(a *int) {}", "func([]int)", "func(*int)"),
        ("func H(a []int) {}", "func H(a []string) {}", "func([]int)", "func([]string)"),
        ("func H(a any) {}", "func H(a error) {}", "func(any)", "func(error)"),
        ("func H(a T) {}", "func H(a *T) {}", "func(T)", "func(*T)"),
        ("func H(a T) {}", "func H(a int) {}", "func(T)", "func(int)"),
        (
            "func H(a map[string]int) {}",
            "func H(a map[string]int, b int) {}",
            "func(map[string]int)",
            "func(map[string]int, int)",
        ),
        (
            "func H(a map[string]int) {}",
            "func H(a *map[string]int) {}",
            "func(map[string]int)",
            "func(*map[string]int)",
        ),
    ] {
        let decl = format!("type T struct{{}}\n\nfunc Use(f {was}) {{}}");
        let files = [changed(from, to), uses(&decl, CALL)];
        found(&format!("{from}\n{to}"), &files, "a/b.go", "Use(H)", was, is);
    }
}

#[test]
fn every_way_to_write_the_call_is_reported() {
    let long = format!("Use(H, 1{})", " + 1".repeat(20));
    let long_call = format!("func U() {{ {long} }}");
    for (decl, call, shown) in [
        (USE, "func U() { Use((H)) }", "Use((H))"),
        (USE, "func U() { go Use(H) }", "Use(H)"),
        (USE, "func U() { func() { Use(H) }() }", "Use(H)"),
        ("func Use(f func(int) int) int { return 0 }", "var N = Use(H)", "Use(H)"),
        ("func Use(func(a int) (r int)) {}", CALL, "Use(H)"),
        ("func Use(n int, f func(int) int) {}", "func U() { Use(1, H) }", "Use(1, H)"),
        ("func Use(f, g func(int) int) {}", "func U() { Use(nil, H) }", "Use(nil, H)"),
        (
            "func Use(n int, f func(int) int) {}",
            "func U() {\n\tUse(\n\t\t1,\n\t\tH,\n\t)\n}",
            "Use(..., H)",
        ),
        ("func Use(f func(int) int, n int) {}", &long_call, "Use(H, ...)"),
        // Two in one file are one finding.
        (USE, "func U() {\n\tUse(H)\n\tUse(H)\n}", "Use(H)"),
        // A name is hidden only in its scope.
        (USE, "func f(H, Use int) {}\n\nfunc U() { Use(H) }", "Use(H)"),
        (USE, "func U() {\n\tUse(H)\n\tH := 1\n\t_ = H\n}", "Use(H)"),
    ] {
        let files = [wider(), uses(decl, call)];
        found_wider(&format!("{decl}\n{call}"), &files, "a/b.go", shown);
    }
}

#[test]
fn a_long_signature_is_not_shown() {
    let params = "map[string]map[string]int, ".repeat(3);
    let from = format!("func H({params}int) {{}}");
    let to = format!("func H({params}string) {{}}");
    let decl = format!("func Use(f func({params}int)) {{}}");
    let files = [changed(&from, &to), uses(&decl, CALL)];
    let all = findings(&files, &merged_all("long", &files), MergeSide::Ours);
    let messages: Vec<&str> = all.iter().map(|f| f.message.as_str()).collect();
    let want = "ours changed the signature of `H`, but theirs added `Use(H)`, which takes a \
                function with the old one";
    assert_eq!(messages, [want]);
}

#[test]
fn the_functions_may_be_in_any_changed_file() {
    let edited = format!("{USE}\n{PAD}");
    let decl = versions("a/use.go", &edited, &edited.replace("one()\n", "one() // 1\n"), &edited);
    let call = versions("a/b.go", "", "", CALL);
    found_wider("Use apart", &[wider(), decl, call], "a/b.go", "Use(H)");
    let new = versions("a/b.go", "", "", &format!("{USE}\n\n{CALL}"));
    found_wider("a new Use", &[wider(), new], "a/b.go", "Use(H)");
    let base = format!("{ONE}\n{PAD}\n{USE}");
    let one = versions(
        "a/a.go",
        &base,
        &base.replace(ONE, TWO),
        &format!("{base}\n\n{CALL}"),
    );
    found_wider("one file", &[one], "a/a.go", "Use(H)");
}

// "Do not flag"

#[test]
fn a_parameter_without_a_written_out_function_type_is_quiet() {
    for decl in [
        "import \"net/http\"\n\nfunc Use(f http.HandlerFunc) {}",
        "type F func(int) int\n\nfunc Use(f F) {}",
        "func Use[T any](f T) {}",
        "func Use[T any](f func(T) T) {}",
        "func Use(f any) {}",
        "func Use(f interface{}) {}",
        "func Use(f ...func(int) int) {}",
    ] {
        quiet_change(ONE, TWO, decl);
    }
}

#[test]
fn other_parameter_names_are_quiet() {
    for (from, to, decl) in [
        ("func H(a int) {}", "func H(b int) {}", "func Use(f func(int)) {}"),
        ("func H(a int) {}", "func H(int) {}", "func Use(f func(x int)) {}"),
        ("func H(a, b int) {}", "func H(a int, b int) {}", "func Use(f func(int, int)) {}"),
        (
            "func H() int { return 1 }",
            "func H() (n int) { return 1 }",
            "func Use(f func() int) {}",
        ),
        ("func H(a int) {}", "func H(a (int)) {}", "func Use(f func(int)) {}"),
    ] {
        quiet_change(from, to, decl);
    }
}

#[test]
fn a_shadowed_name_is_quiet() {
    for call in [
        "func U() {\n\tH := func(a int) int { return a }\n\tUse(H)\n}",
        "func U() {\n\tvar H func(int) int\n\tUse(H)\n}",
        "func U(H func(int) int) { Use(H) }",
        "func U() (H func(int) int) {\n\tUse(H)\n\treturn\n}",
        "func U() {\n\t_ = func(H func(int) int) { Use(H) }\n}",
        "func U(all []func(int) int) {\n\tfor _, H := range all {\n\t\tUse(H)\n\t}\n}",
        "func U(Use func(any)) { Use(H) }",
        "func U() {\n\tUse := func(any) {}\n\tUse(H)\n}",
        "func U() {\n\ttype Use any\n\t_ = Use(H)\n}",
        "func U[Use any]() { _ = Use(H) }",
        "type B[T any] struct{}\n\nfunc (b B[Use]) M() { _ = Use(H) }",
    ] {
        quiet(call, &[wider(), uses(USE, call)]);
    }
}

#[test]
fn an_unclear_call_is_quiet() {
    for call in [
        "type S struct{}\n\nfunc (S) Use(f any) {}\n\nfunc U(s S) { s.Use(H) }",
        "type S struct{}\n\nfunc (S) H(a int) int { return a }\n\nfunc U(s S) { Use(s.H) }",
        "import \"x/other\"\n\nfunc U() { other.Use(H) }",
        "func U() { Use(H, 1) }",
        "func U() { Use([]func(int) int{}...) }",
        "// Use(H)\nvar s = \"Use(H)\"",
    ] {
        quiet(call, &[wider(), versions("a/b.go", "", "", call), same("a/use.go", USE)]);
    }
    let call = versions("a/b.go", "", "", CALL);
    quiet("not declared", &[wider(), call.clone()]);
    let twice = [wider(), same("a/use.go", USE), same("a/c.go", USE), call];
    quiet("declared twice", &twice);
}

// Doubt

#[test]
fn types_that_may_be_the_same_are_quiet() {
    for (from, to, decl) in [
        ("func H(a byte) {}", "func H(a uint8) {}", "func Use(f func(byte)) {}"),
        ("func H(a rune) {}", "func H(a int32) {}", "func Use(f func(rune)) {}"),
        ("func H(a int) {}", "func H(a N) {}", "type N = int\n\nfunc Use(f func(int)) {}"),
        ("func H(a []int) {}", "func H(a L) {}", "type L = []int\n\nfunc Use(f func([]int)) {}"),
        ("func H(a []int) {}", "func H(a []N) {}", "type N = int\n\nfunc Use(f func([]int)) {}"),
        // `N` may be an alias in a file that the merge did not change.
        ("func H(a int) {}", "func H(a N) {}", "func Use(f func(int)) {}"),
        ("func H(a any) {}", "func H(a interface{}) {}", "func Use(f func(any)) {}"),
        ("func H(a [2]int) {}", "func H(a [1 + 1]int) {}", "func Use(f func([2]int)) {}"),
        // Go's names can mean something else.
        ("func H(a int) {}", "func H(a string) {}", "type string = int\n\nfunc Use(f func(int)) {}"),
    ] {
        quiet_change(from, to, decl);
    }
    let from = "import \"m/pkg\"\n\nvar _ pkg.T\n\nfunc H(a int) {}";
    let to = from.replace("a int", "a pkg.T");
    quiet_change(from, &to, "func Use(f func(int)) {}");
    let (from, to) = (from.replace("a int", "a pkg.T"), from);
    let decl = "import \"m/pkg\"\n\nfunc Use(f func(pkg.T)) {}";
    quiet_change(&from, to, decl);
}

#[test]
fn a_function_made_generic_is_quiet() {
    quiet_change(ONE, "func H[T any](a T) T { return a }", USE);
}

#[test]
fn deep_types_are_quiet() {
    let deep = |inner: &str| format!("func H(a {}{inner}) {{}}", "[]".repeat(50));
    let decl = format!("func Use(f func({}int)) {{}}", "[]".repeat(50));
    quiet_change(&deep("int"), &deep("string"), &decl);
}

#[test]
fn files_outside_the_build_or_package_are_quiet() {
    let tag = |f: File| {
        let tagged = |text: &str| format!("//go:build linux\n\n{text}");
        file(f.path, &tagged(&f.base), &tagged(&f.changer), &tagged(&f.user))
    };
    let call = || versions("a/b.go", "", "", CALL);
    let decl = || same("a/use.go", USE);
    found_wider("no tag", &[wider(), decl(), call()], "a/b.go", "Use(H)");
    quiet("H's file", &[tag(wider()), decl(), call()]);
    quiet("Use's file", &[wider(), tag(decl()), call()]);
    quiet("the call's file", &[wider(), decl(), tag(call())]);
    let named = versions("a/x_linux.go", ONE, TWO, ONE);
    quiet("platform name", &[named, decl(), call()]);
    let test = "package a_test\n\nfunc U() { Use(H) }\n";
    quiet("another package", &[wider(), decl(), file("a/b_test.go", "", "", test)]);
    let other = versions("b/b.go", "", "", CALL);
    quiet("another directory", &[wider(), decl(), other]);
    let vendored = |f: File, path| File { path, ..f };
    let files = [vendored(wider(), "vendor/a/a.go"), vendored(uses(USE, CALL), "vendor/a/b.go")];
    quiet("vendored", &files);
}

#[test]
fn a_file_that_does_not_parse_is_quiet() {
    let files = [wider(), uses(USE, CALL), same("a/c.go", "func (")];
    // `merged_all` wants files that parse.
    let merged: Vec<String> = files.iter().map(|f| merged("broken", f)).collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}

// Not caused by the merge

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let both = |f: File| File {
        changer: f.user.clone(),
        user: f.base.clone(),
        ..f
    };
    quiet("one side did both", &[wider(), both(uses(USE, CALL))]);
    let old = same("a/c.go", "func Old() { Use(H) }");
    quiet("the changing side is broken", &[wider(), uses(USE, CALL), old]);
    // `H` never had the type that `Use` takes.
    quiet_change(ONE, TWO, "func Use(f func(string) int) {}");
    let base = same("a/a.go", TWO);
    quiet("broken in base", &[base, uses(USE, CALL)]);
    let same_change = versions("a/a.go", ONE, TWO, TWO);
    quiet("both changed H", &[same_change, uses(USE, CALL)]);
}

#[test]
fn a_parameter_changed_with_the_function_is_quiet() {
    let fixed = USE.replace("func(int) int", "func(int, int) int");
    let decl = versions("a/use.go", USE, &fixed, USE);
    let call = versions("a/b.go", "", "", CALL);
    quiet("updated", &[wider(), decl, call]);
}

#[test]
fn a_call_that_was_there_before_is_quiet() {
    // The changing side fixed the call of base; the other one added nothing.
    let base = format!("{USE}\n\n{CALL}\n{PAD}");
    let fixed = base.replace("Use(H)", "Use(nil)");
    let user = format!("{base}\nfunc more() {{}}");
    quiet("nothing added", &[wider(), versions("a/b.go", &base, &fixed, &user)]);
}
