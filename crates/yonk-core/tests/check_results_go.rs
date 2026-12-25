//! A Go function whose results one side changes, and a use written for the old
//! results that the other side adds: `return Load()`, `g(Load())` or
//! `Get() == nil` (bead yonk-1lp83.216).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// results and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    results: String,
    user: String,
}

const GO_MOD: &str = "module m\n\ngo 1.21\n";
const ONE: &str = "func Load() int { return 1 }";
const TWO: &str = "func Load() (int, error) { return 1, nil }";
const NONE: &str = "func Load() {}";
const TYPE: &str = "type K struct{ N int }\n\n";
/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";

fn file(path: &'static str, base: &str, results: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        results: results.to_string(),
        user: user.to_string(),
    }
}

fn go(body: &str) -> String {
    format!("package m\n\n{body}\n")
}

/// `a.go`, where one side replaces `old` with `new`.
fn change(old: &str, new: &str) -> File {
    file("a.go", &go(old), &go(new), &go(old))
}

/// `b.go`, empty but for its package, to which the other side adds `body`.
fn adds(body: &str) -> File {
    file("b.go", "package m\n", "package m\n", &go(body))
}

/// A file that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    let text = go(body);
    file(path, &text, &text, &text)
}

/// `func Get()` that returned `*K` and now returns `new`, after `types`.
fn pointer_to(types: &str, new: &str) -> File {
    change(
        &format!("{types}func Get() *K {{ return nil }}"),
        &format!("{types}func Get() {new} {{ panic(0) }}"),
    )
}

/// Git's merged texts, the same in both side orders. Every version parses,
/// unless `broken`.
fn merged_all(name: &str, files: &[File], broken: bool) -> Vec<String> {
    let merged: Vec<String> = files
        .iter()
        .map(|f| {
            let merge = |ours: &str, theirs: &str| {
                let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                m.text
            };
            let text = merge(&f.results, &f.user);
            assert_eq!(text, merge(&f.user, &f.results), "{name}");
            text
        })
        .collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)).filter(|_| !broken) else {
            continue;
        };
        for src in [&f.base, &f.results, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Every finding, of any kind, when `side` changes the results.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.results, &f.user),
                MergeSide::Theirs => (&f.user, &f.results),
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

/// Exactly one finding, in both side orders: in `path`, about `symbol`, that
/// one side `did` this to it and the other `added` that. `yonk check` exits 2
/// for every kind but `BothEdited`.
fn found_in(path: &str, name: &str, files: &[File], symbol: &str, did: &str, added: &str) {
    let merged = merged_all(name, files, false);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{x} changed `{symbol}` to return {did}, but {y} added {added}"),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// [`found_in`] `b.go`.
fn found(name: &str, files: &[File], symbol: &str, did: &str, added: &str) {
    found_in("b.go", name, files, symbol, did, added);
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files, false);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// No finding of this check, for merges that another check may report.
fn not_ours(name: &str, files: &[File], broken: bool) {
    let merged = merged_all(name, files, broken);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(files, &merged, side);
        let ours = |f: &Finding| f.message.contains("` to return ");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

const IS_NIL: &str = "func U() bool {\n\treturn Get() == nil\n}";
const NO_POINTER: &str = "`K` instead of `*K`";

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_cases_are_reported_once() {
    let go_mod = file("go.mod", GO_MOD, GO_MOD, GO_MOD);
    let use_ = adds("func U() (int, error) {\n\treturn Load()\n}");
    found(
        "go-return-fewer",
        &[go_mod.clone(), change(TWO, ONE), use_],
        "Load",
        "1 result",
        "`return Load()` in a function with 2 results",
    );
    let use_ = adds("func U() int {\n\treturn Load()\n}");
    found(
        "go-no-result",
        &[go_mod.clone(), change(ONE, NONE), use_],
        "Load",
        "nothing",
        "`return Load()`, which uses its result",
    );
    let get = change(
        &format!("{TYPE}func Get() *K {{ return nil }}"),
        &format!("{TYPE}func Get() K {{ return K{{}} }}"),
    );
    found(
        "go-ptr-nil",
        &[go_mod, get, adds(IS_NIL)],
        "Get",
        NO_POINTER,
        "`Get() == nil`",
    );
}

#[test]
fn a_return_of_another_number_of_results_is_reported() {
    let (two, in_one) = ("2 results", "`return Load()` in a function with 1 result");
    for (name, body) in [
        ("one result", "func U() int { return Load() }"),
        ("a named result", "func U() (n int) { return Load() }"),
        ("a method", "type T int\n\nfunc (t T) U() int { return Load() }"),
        ("a literal", "var u = func() int { return Load() }"),
        (
            "a literal in a function that fits",
            "func U() (int, error) {\n\tf := func() int { return Load() }\n\treturn f(), nil\n}",
        ),
        (
            "after a literal",
            "func U() int {\n\tf := func() (int, error) { return 1, nil }\n\tg(f)\n\treturn Load()\n}",
        ),
        (
            "after an inner scope with the name",
            "func U() int {\n\t{\n\t\tLoad := 1\n\t\tg(Load)\n\t}\n\treturn Load()\n}",
        ),
        ("two uses", "func U() int { return Load() }\n\nfunc V() int { return Load() }"),
    ] {
        found(name, &[change(ONE, TWO), adds(body)], "Load", two, in_one);
    }
    found(
        "in parentheses",
        &[change(ONE, TWO), adds("func U() int { return (Load()) }")],
        "Load",
        two,
        "`return (Load())` in a function with 1 result",
    );
    let named = "func Load() (a, b int) { return 1, 2 }";
    found(
        "named results",
        &[change(named, ONE), adds("func U() (a, b int) { return Load() }")],
        "Load",
        "1 result",
        "`return Load()` in a function with 2 results",
    );
}

#[test]
fn a_value_of_a_function_that_returns_nothing_is_reported() {
    for (name, body) in [
        ("an argument", "func U() { g(Load()) }"),
        ("one of two arguments", "func U() { g(1, (Load())) }"),
        ("a deferred argument", "func U() { defer g(Load()) }"),
        ("one of two returned", "func U() (int, error) { return Load(), nil }"),
        ("one of two assigned", "func U() { a, b := Load(), 1; g(a, b) }"),
        ("an element", "var xs = []int{Load()}"),
        ("a keyed element", "var xs = map[string]int{\"a\": Load()}"),
        ("a range", "func U() { for range Load() { g() } }"),
    ] {
        let files = [change(ONE, NONE), adds(body)];
        found(name, &files, "Load", "nothing", "`Load()` used as a value");
    }
    for (name, old, body) in [
        ("a condition", "func Load() bool { return true }", "func U() { if Load() { g() } }"),
        ("a member", "func Load() T { return T{} }", "func U() { g(1, Load().N) }"),
    ] {
        let files = [change(old, NONE), adds(body)];
        found(name, &files, "Load", "nothing", "`Load()` used as a value");
    }
}

#[test]
fn a_comparison_with_nil_is_reported() {
    let get = || pointer_to(TYPE, "K");
    for (name, body, text) in [
        ("not equal", "func U() bool { return Get() != nil }", "`Get() != nil`"),
        ("nil first", "func U() bool { return nil != Get() }", "`nil != Get()`"),
        ("a condition", "func U() { if Get() == nil { g() } }", "`Get() == nil`"),
        ("in parentheses", "func U() bool { return (Get()) == (nil) }", "`(Get()) == (nil)`"),
    ] {
        found(name, &[get(), adds(body)], "Get", NO_POINTER, text);
    }
    let text = "`Get() == nil`";
    let basic = pointer_to(TYPE, "int");
    found("a basic type", &[basic, adds(IS_NIL)], "Get", "`int` instead of `*K`", text);
    let named = pointer_to("type K int\n\n", "K");
    found("a named basic type", &[named, adds(IS_NIL)], "Get", NO_POINTER, text);
    let named = pointer_to(TYPE, "(k K)");
    found("a named result", &[named, adds(IS_NIL)], "Get", NO_POINTER, text);
    let elsewhere = file(
        "k.go",
        &go("type K struct{}"),
        &go("type K struct{ N int }"),
        &go("type K struct{}"),
    );
    let files = [pointer_to("", "K"), adds(IS_NIL), elsewhere];
    found("a type in another file", &files, "Get", NO_POINTER, text);
}

#[test]
fn uses_are_found_in_any_file_of_the_package() {
    let both = |text: &str| format!("{}{PAD}", go(text));
    let body = "func U() int { return Load() }";
    let one = file("a.go", &both(ONE), &both(TWO), &format!("{}\n{body}\n", both(ONE)));
    let added = "`return Load()` in a function with 1 result";
    found_in("a.go", "one file", &[one], "Load", "2 results", added);
    let test = File { path: "a_test.go", ..adds(body) };
    let files = [change(ONE, TWO), test];
    found_in("a_test.go", "a test", &files, "Load", "2 results", added);
    let more = go("func V() int { return Load() }");
    let old = file("c.go", &go("func V() int { return 1 }"), &go("func V() int { return 1 }"), &more);
    let files = [change(ONE, TWO), old];
    found_in("c.go", "an edited body", &files, "Load", "2 results", added);
}

// ---------------------------------------------------------- Do not flag

#[test]
fn a_type_declared_outside_the_merge_is_not_judged() {
    quiet("K is elsewhere", &[pointer_to("", "K"), adds(IS_NIL)]);
    let pkg = change(
        "import \"x/p\"\n\nfunc Get() *p.K { return nil }",
        "import \"x/p\"\n\nfunc Get() p.K { return p.K{} }",
    );
    quiet("a type of a package", &[pkg, adds(IS_NIL)]);
}

#[test]
fn a_shadowed_name_is_not_judged() {
    for (name, body) in [
        ("a parameter", "func U(Load func() int) int { return Load() }"),
        ("a local", "func U() int {\n\tLoad := func() int { return 1 }\n\treturn Load()\n}"),
        ("a local variable", "func U() int {\n\tvar Load func() int\n\treturn Load()\n}"),
        ("an import", "import Load \"x/load\"\n\nvar _ Load.T\n\nfunc U() int { return Load() }"),
        ("a dot import", "import . \"x/load\"\n\nfunc U() int { return Load() }"),
        ("a type parameter", "func U[Load any]() int { return Load() }"),
    ] {
        not_ours(name, &[change(ONE, TWO), adds(body)], false);
    }
    let nil = "func U(nil *K) bool { return Get() == nil }";
    not_ours("nil", &[pointer_to(TYPE, "K"), adds(nil)], false);
}

#[test]
fn a_return_in_a_literal_is_judged_by_the_literal() {
    // Each side compiles alone, and so does the merge: the changing side made
    // the literal's results fit.
    let wrap = |results: &str| {
        go(&format!("func U() int {{\n\tf := func() {results} {{\n\t\tpad()\n\t\tpad()\n\t\tpanic(0)\n\t}}\n\tg(f)\n\treturn 1\n}}"))
    };
    let user = wrap("int").replace("panic(0)", "return Load()");
    let b = file("b.go", &wrap("int"), &wrap("(int, error)"), &user);
    not_ours("fits the new results", &[change(ONE, TWO), b], false);
    // The same without the literal's change is reported.
    let b = file("b.go", &wrap("int"), &wrap("int"), &user);
    let added = "`return Load()` in a function with 1 result";
    found("fits the old ones", &[change(ONE, TWO), b], "Load", "2 results", added);
}

#[test]
fn a_type_that_may_be_nil_is_not_judged() {
    for (name, types, new) in [
        ("an alias", "type K = struct{ N int }\n\n", "K"),
        ("an interface", "type K interface{ N() }\n\n", "K"),
        ("a map", "type K map[string]int\n\n", "K"),
        ("a slice", TYPE, "[]K"),
        ("a function", TYPE, "func()"),
        ("a channel", TYPE, "chan K"),
        ("error", TYPE, "error"),
        ("any", TYPE, "any"),
        ("a type of an unknown one", "type K L\n\n", "K"),
        ("a declared int", "type K struct{}\n\ntype int []K\n\n", "int"),
        ("a grouped int", "type (\n\tK struct{}\n\tint []K\n)\n\n", "int"),
    ] {
        quiet(name, &[pointer_to(types, new), adds(IS_NIL)]);
    }
    let generic = change(
        "type K[T any] struct{}\n\nfunc Get() *K[int] { return nil }",
        "type K[T any] struct{}\n\nfunc Get() K[int] { return K[int]{} }",
    );
    quiet("a generic type", &[generic, adds(IS_NIL)]);
    let still = change(
        "func Get() *int { return nil }",
        "func Get() *string { return nil }",
    );
    quiet("still a pointer", &[still, adds(IS_NIL)]);
}

#[test]
fn doubt_about_the_package_is_silence() {
    let body = "func U() int { return Load() }";
    let generic = change(
        "func Load[T any]() int { return 1 }",
        "func Load[T any]() (int, error) { return 1, nil }",
    );
    not_ours("a generic function", &[generic, adds(body)], false);
    let tagged = |f: File| {
        let tag = |s: String| format!("//go:build linux\n\n{s}");
        File { path: f.path, base: tag(f.base), results: tag(f.results), user: tag(f.user) }
    };
    not_ours("a build tag at the function", &[tagged(change(ONE, TWO)), adds(body)], false);
    not_ours("a build tag at the use", &[change(ONE, TWO), tagged(adds(body))], false);
    let linux = File { path: "x_linux.go", ..change(ONE, TWO) };
    not_ours("a platform's function", &[linux, adds(body)], false);
    let linux = File { path: "x_linux.go", ..adds(body) };
    not_ours("a platform's use", &[change(ONE, TWO), linux], false);
    let other = File { path: "b/b.go", ..adds(body) };
    not_ours("another directory", &[change(ONE, TWO), other], false);
    let other = file("b_test.go", "", "", &format!("package m_test\n\n{body}\n"));
    not_ours("another package", &[change(ONE, TWO), other], false);
    let vendored = |path, f: File| File { path, ..f };
    let files = [
        vendored("vendor/m/a.go", change(ONE, TWO)),
        vendored("vendor/m/b.go", adds(body)),
    ];
    not_ours("vendored", &files, false);
    let twice = same("c.go", "var Load = 1");
    not_ours("declared again", &[change(ONE, TWO), adds(body), twice], false);
    let bad = same("c.go", "func (");
    not_ours("a syntax error", &[change(ONE, TWO), adds(body), bad], true);
}

// ----------------------------------------------------------- Not broken

#[test]
fn a_call_that_uses_no_result_is_valid() {
    for body in [
        "func U() { Load() }",
        "func U() { go Load() }",
        "func U() { defer Load() }",
        "func U() int { Load(); return 1 }",
        "var f = Load",
    ] {
        quiet(body, &[change(ONE, NONE), adds(body)]);
    }
    let spread = adds("func U() { g(Load()) }");
    quiet("passed on", &[change(ONE, TWO), spread]);
    let types = adds("func U() string { return Load() }");
    let string = change("func Load() string { return \"\" }", ONE);
    quiet("another type only", &[string, types]);
}

#[test]
fn a_use_on_the_changing_side_only_is_no_finding() {
    let use_ = go("func U() (int, error) { return Load() }");
    let own = file("b.go", "package m\n", &use_, "package m\n");
    let other = file("c.go", "package m\n", "package m\n", &go("// Load is old.\nfunc V() {}"));
    quiet("its own use", &[change(ONE, TWO), own, other.clone()]);
    let broken = go("func U() int { return Load() }");
    let own = file("b.go", "package m\n", &broken, "package m\n");
    quiet("its own broken use", &[change(ONE, TWO), own, other]);
    let both = file("b.go", "package m\n", &broken, &broken);
    quiet("added by both", &[change(ONE, TWO), both]);
}

#[test]
fn a_merge_that_was_already_broken_is_no_finding() {
    let more = || file("c.go", "package m\n", "package m\n", &go("func V() int { return Load() }"));
    let old = same("b.go", "func U() int { return Load() }");
    quiet("a use in base", &[change(ONE, TWO), old.clone()]);
    quiet("a use left in base, and a new one", &[change(ONE, TWO), old, more()]);
    let nil = same("b.go", IS_NIL);
    let new = File { path: "c.go", ..adds("func V() bool { return Get() == nil }") };
    quiet("a comparison left in base", &[pointer_to(TYPE, "K"), nil, new]);
    let three = "func Load() (int, int, error) { return 1, 2, nil }";
    let never = adds("func U() int { return Load() }");
    quiet("a return that never compiled", &[change(TWO, three), never]);
    let never = adds("func U() (int, error) { return Load(), nil }");
    quiet("a value that never compiled", &[change(TWO, NONE), never]);
    let never = adds("func U() { return Load() }");
    quiet("a return in a function without results", &[change(ONE, NONE), never]);
}

#[test]
fn a_changed_function_around_the_use_is_judged_as_merged() {
    let u = |results: &str, last: &str| {
        go(&format!("func U() {results} {{\n\tpad()\n\tpad()\n\t{last}\n}}"))
    };
    let b = file("b.go", &u("int", "panic(0)"), &u("(int, error)", "panic(0)"), &u("int", "return Load()"));
    not_ours("both changed", &[change(ONE, TWO), b], false);
}

#[test]
fn an_assignment_is_left_to_the_arity_check() {
    let body = "func U() {\n\tx, err := Load()\n\tg(x, err)\n}\n\n\
                func V() (int, error) { return Load() }";
    for (name, body) in [
        ("alone", "func U() {\n\tx, err := Load()\n\tg(x, err)\n}"),
        ("beside a return", body),
    ] {
        let files = [change(TWO, ONE), adds(body)];
        let merged = merged_all(name, &files, false);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let all = findings(&files, &merged, side);
            let kinds: Vec<_> = all.iter().map(|f| f.kind).collect();
            assert_eq!(kinds, [FindingKind::ArityMismatch], "{name}: {all:?}");
        }
    }
}
