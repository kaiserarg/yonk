//! A Go function that one side makes return several results, and a use that
//! takes exactly one value that the other side adds: `Load()[0]`, `Load()[1:]`,
//! `Load().N` or `x += Load()` (bead yonk-1lp83.310).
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

const ONE: &str = "func Load() []int { return nil }";
const TWO: &str = "func Load() ([]int, error) { return nil, nil }";
const NONE: &str = "func Load() {}";
const INDEX: &str = "func F() int { return Load()[0] }";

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

/// Git's merged texts, the same in both side orders. Every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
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
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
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
    let merged = merged_all(name, files);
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

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// No finding of this check, for merges that another check may report.
fn not_ours(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(files, &merged, side);
        let ours = |f: &Finding| f.message.contains("` to return ");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

/// `Load` that returned `ty`, after `types`, and now also returns an error.
fn also_error(types: &str, ty: &str) -> File {
    change(
        &format!("{types}func Load() {ty} {{ panic(0) }}"),
        &format!("{types}func Load() ({ty}, error) {{ panic(0) }}"),
    )
}

/// The use `text` on `line`, as the message has it.
fn single(text: &str, line: usize) -> String {
    format!("`{text}` on line {line}, which takes one value")
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let old = "package m\n\nfunc Load() []int { return nil }\n";
    let new = "package m\n\nfunc Load() ([]int, error) { return nil, nil }\n";
    let user = "package m\n\nfunc F() int { return Load()[0] }\n";
    let files = [
        file("a.go", old, new, old),
        file("u.go", "package m\n", "package m\n", user),
    ];
    let merged = merged_all("go-results-index", &files);
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed `Load` to return 2 results, but theirs added `Load()[0]` on line 3, which takes one value",
        ),
        (
            MergeSide::Theirs,
            "theirs changed `Load` to return 2 results, but ours added `Load()[0]` on line 3, which takes one value",
        ),
    ] {
        let want = Finding {
            path: Some("u.go".to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "Load".to_string(),
            side: Some(side),
            message: message.to_string(),
        };
        assert_eq!(findings(&files, &merged, side), [want], "{side:?}");
    }
}

#[test]
fn a_use_as_one_value_is_reported() {
    let t = "type T struct{ N int }\n\nfunc (t T) M() int { return 1 }\n\n";
    for (name, types, ty, body, text, line) in [
        ("a slice", "", "[]int", "func F() []int { return Load()[1:] }", "Load()[1:]", 3),
        ("in parentheses", "", "[]int", "func F() int { return (Load())[0] }", "(Load())[0]", 3),
        ("a field", t, "T", "func F() int { return Load().N }", "Load().N", 3),
        ("a method", t, "T", "func F() int { return Load().M() }", "Load().M", 3),
        ("+=", "", "int", "func F(x int) {\n\tx += Load()\n}", "x += Load()", 4),
        ("+= in parentheses", "", "int", "func F(x int) {\n\tx += (Load())\n}", "x += (Load())", 4),
        ("<<=", "", "int", "func F(x int) {\n\tx <<= Load()\n}", "x <<= Load()", 4),
        ("an operand", "", "[]int", "func F() int { return Load()[0] + 1 }", "Load()[0]", 3),
        ("assigned", "", "[]int", "func F() {\n\tx := Load()[0]\n\tg(x)\n}", "Load()[0]", 4),
        (
            "further down, after é",
            "",
            "[]int",
            "// é\nfunc F() int {\n\tg()\n\n\treturn Load()[0]\n}",
            "Load()[0]",
            7,
        ),
        (
            "over two lines",
            "",
            "[]int",
            "func F(x int) {\n\tx +=\n\t\tLoad()[0]\n}",
            "Load()[0]",
            5,
        ),
        (
            "the first of two",
            "",
            "[]int",
            "func F() int { return Load()[0] }\n\nfunc G() int { return Load()[1] }",
            "Load()[0]",
            3,
        ),
    ] {
        let files = [also_error(types, ty), adds(body)];
        found_in("b.go", name, &files, "Load", "2 results", &single(text, line));
    }
}

#[test]
fn the_line_is_the_one_in_the_merge() {
    let pad = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";
    let text = |load: &str| format!("{}{pad}", go(load));
    let user = format!("{}\n{INDEX}\n", text(ONE));
    let results = text(&format!("// Load is new.\n{TWO}"));
    let files = [file("a.go", &text(ONE), &results, &user)];
    // On line 10 of the side that added it.
    found_in("a.go", "one file", &files, "Load", "2 results", &single("Load()[0]", 11));
}

#[test]
fn a_use_of_a_function_that_returns_nothing_is_a_value() {
    for (old, body) in [
        (ONE, INDEX),
        (ONE, "func F() []int { return Load()[1:] }"),
        ("func Load() int { return 1 }", "func F(x int) { x += Load() }"),
    ] {
        let files = [change(old, NONE), adds(body)];
        found_in("b.go", body, &files, "Load", "nothing", "`Load()` used as a value");
    }
}

#[test]
fn an_operand_is_left_to_the_arity_check() {
    let files = [also_error("", "int"), adds("func F() int { return Load() + 1 }")];
    let merged = merged_all("operand", &files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(&files, &merged, side);
        let kinds: Vec<_> = all.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FindingKind::ArityMismatch], "{side:?}: {all:?}");
    }
}

// ---------------------------------------------------------- Do not flag

#[test]
fn a_use_that_takes_several_results_is_valid() {
    let spread = adds("func F() { f(Load()) }");
    quiet("passed on", &[change(ONE, TWO), spread]);
    // Valid only in the merge, but its results fit.
    let fits = adds("func F() ([]int, error) { return Load() }");
    quiet("returned", &[change(ONE, TWO), fits]);
    let own = go("func F() {\n\txs, _ := Load()\n\tf(xs[0])\n}");
    let own = file("b.go", "package m\n", &own, "package m\n");
    let other = file("c.go", "package m\n", "package m\n", &go("// Load is old.\nfunc V() {}"));
    quiet("assigned by the changing side", &[change(ONE, TWO), own, other]);
}

#[test]
fn a_shadowed_name_is_not_judged() {
    for (name, body) in [
        ("a parameter", "func F(Load func() []int) int { return Load()[0] }"),
        ("a parameter, +=", "func F(x int, Load func() int) { x += Load() }"),
        ("a local", "func F() int {\n\tLoad := func() []int { return nil }\n\treturn Load()[0]\n}"),
        ("a local variable", "func F() int {\n\tvar Load func() []int\n\treturn Load()[0]\n}"),
        ("an import", "import Load \"x/load\"\n\nvar _ Load.T\n\nfunc F() int { return Load()[0] }"),
        ("a dot import", "import . \"x/load\"\n\nfunc F() int { return Load()[0] }"),
    ] {
        not_ours(name, &[change(ONE, TWO), adds(body)]);
    }
}

#[test]
fn doubt_about_the_package_is_silence() {
    let tagged = |f: File| {
        let tag = |s: String| format!("//go:build linux\n\n{s}");
        File { path: f.path, base: tag(f.base), results: tag(f.results), user: tag(f.user) }
    };
    not_ours("a build tag at the function", &[tagged(change(ONE, TWO)), adds(INDEX)]);
    not_ours("a build tag at the use", &[change(ONE, TWO), tagged(adds(INDEX))]);
    let again = go("var Load = 1");
    let twice = file("c.go", &again, &again, &again);
    not_ours("declared again", &[change(ONE, TWO), adds(INDEX), twice]);
    let generic = change(
        "func Load[T any]() []int { return nil }",
        "func Load[T any]() ([]int, error) { return nil, nil }",
    );
    not_ours("a generic function", &[generic, adds(INDEX)]);
    let other = File { path: "b/b.go", ..adds(INDEX) };
    not_ours("another directory", &[change(ONE, TWO), other]);
    let other = file("b_test.go", "", "", &format!("package m_test\n\n{INDEX}\n"));
    not_ours("another package", &[change(ONE, TWO), other]);
}

// ----------------------------------------------------------- Not broken

#[test]
fn a_use_that_was_already_broken_is_no_finding() {
    let used = go(INDEX);
    let more = || file("c.go", "package m\n", "package m\n", &go("func G() int { return Load()[1] }"));
    let old = file("b.go", &used, &used, &used);
    quiet("in base", &[change(ONE, TWO), old.clone()]);
    quiet("in base, and a new one", &[change(ONE, TWO), old, more()]);
    let own = file("b.go", "package m\n", &used, "package m\n");
    quiet("on the changing side", &[change(ONE, TWO), own, more()]);
    let both = file("b.go", "package m\n", &used, &used);
    quiet("added by both", &[change(ONE, TWO), both]);
    let three = "func Load() ([]int, int, error) { return nil, 1, nil }";
    quiet("never compiled", &[change(TWO, three), adds(INDEX)]);
}
