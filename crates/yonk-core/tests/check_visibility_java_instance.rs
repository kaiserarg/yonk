//! A Java method one side makes private or package-private, and a call of it
//! on `new K()` that the other side adds (bead yonk-1lp83.344).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that narrows the
/// member and on the side that uses it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrow: String,
    usage: String,
}

/// The bead's `K.java`.
const K: &str = "class K {
    int run() {
        return 1;
    }
}
";
const RUN: &str = "    int run()";
const PRIVATE: &str = "    private int run()";

/// The bead's `B.java`.
const B: &str = "class B {
    int z() {
        return 0;
    }
}
";
const CALL: &str = "new K().run()";
const MESSAGE: &str = "theirs made `K.run` private, but ours added a call of it in `B`";

fn file(path: &'static str, base: &str, narrow: &str, usage: &str) -> File {
    File {
        path,
        base: base.into(),
        narrow: narrow.into(),
        usage: usage.into(),
    }
}

/// `text`, with `from` replaced by `to` on the narrowing side.
fn narrowed(path: &'static str, text: &str, from: &str, to: &str) -> File {
    assert_eq!(text.matches(from).count(), 1, "{from} in\n{text}");
    file(path, text, &text.replacen(from, to, 1), text)
}

/// A file only the other side has.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// This version of `K.java`, whose `run()` one side makes private.
fn k_from(text: &str) -> File {
    narrowed("K.java", text, RUN, PRIVATE)
}

fn k() -> File {
    k_from(K)
}

/// The bead's `K.java`, with these lines in the class too.
fn k_with(members: &str) -> File {
    k_from(&K.replacen(RUN, &format!("{members}\n{RUN}"), 1))
}

/// The bead's `B.java`, to which the other side adds these members.
fn b(members: &str) -> File {
    file("B.java", B, B, &with(B, members))
}

/// `class`, with these members at its end.
fn with(class: &str, members: &str) -> String {
    let body = class.strip_suffix("}\n").unwrap();
    format!("{body}\n{members}\n}}\n")
}

/// The bead's `B.java`, to which the other side adds `int g()` with this result.
fn returns(value: &str) -> File {
    b(&g(value))
}

fn g(value: &str) -> String {
    format!("    int g() {{\n        return {value};\n    }}")
}

/// `f` at `path`, with `head` in front of each version it has.
fn headed(f: File, path: &'static str, head: &str) -> File {
    let add = |text: String| match text.is_empty() {
        true => text,
        false => format!("{head}\n{text}"),
    };
    File {
        path,
        base: add(f.base),
        narrow: add(f.narrow),
        usage: add(f.usage),
    }
}

fn java() -> Language {
    Language::from_path(Path::new("X.java")).unwrap()
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.narrow, &f.usage);
    assert_eq!(text, merge(&f.usage, &f.narrow), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.narrow, &f.usage),
        MergeSide::Theirs => (&f.usage, &f.narrow),
    }
}

/// All findings when `side` narrows the member.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, side);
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

/// Check git's merged text in both side orders: exactly these findings, each
/// a path, a symbol and the message when theirs narrows the member.
fn assert_found(name: &str, files: &[File], want: &[(&str, &str, &str)]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.narrow, &f.usage, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, symbol, message)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(side),
                message: from_side(message, side),
            })
            .collect();
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// `message`, written for theirs, when `side` narrows the member.
fn from_side(message: &str, side: MergeSide) -> String {
    match side {
        MergeSide::Theirs => message.to_string(),
        MergeSide::Ours => message
            .replace("theirs made", "OURS made")
            .replace("ours added", "theirs added")
            .replace("OURS", "ours"),
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// `K` and this other file: the bead's finding.
fn assert_bead(name: &str, files: &[File]) {
    assert_found(name, files, &[("B.java", "run", MESSAGE)]);
}

#[test]
fn the_beads_case_is_reported_once() {
    assert_bead("bead", &[k(), returns(CALL)]);
    assert_bead("other file first", &[returns(CALL), k()]);
    assert_bead("new file", &[k(), new("B.java", &with(B, &g(CALL)))]);
}

#[test]
fn a_call_on_a_new_object_is_reported() {
    assert_found(
        "package",
        &[
            headed(k(), "p/K.java", "package p;\n"),
            headed(returns(CALL), "p/B.java", "package p;\n"),
        ],
        &[("p/B.java", "run", MESSAGE)],
    );
    let generic = k_from(&K.replace("class K", "class K<T>"));
    assert_bead("diamond", &[generic, returns("new K<>().run()")]);
    let constructor = k_with("    K(int a) {\n    }\n");
    assert_bead("argument", &[constructor, returns("new K(1).run()")]);
    let overload = k_with("    private int run(long a) {\n        return 2;\n    }\n");
    assert_bead("private overload", &[overload, returns(CALL)]);
    // A variable is no type.
    let local = b("    int g() {\n        String K = null;\n        return new K().run();\n    }");
    assert_bead("a local variable K", &[k(), local]);
}

#[test]
fn package_private_is_reported_from_another_package() {
    let text = K.replace("class K", "public class K").replace(RUN, "    public int run()");
    let k = narrowed("p/K.java", &format!("package p;\n\n{text}"), "    public int run()", RUN);
    let b = headed(returns(CALL), "q/B.java", "package q;\n\nimport p.K;\n");
    let message = MESSAGE.replace("private", "package-private");
    assert_found("import", &[k, b], &[("q/B.java", "run", &message)]);
}

/// Files without a package share one, whatever the use.
#[test]
fn other_uses_without_a_package_are_reported() {
    assert_bead("variable", &[k(), b("    int g(K k) {\n        return k.run();\n    }")]);
    let text = K.replace(RUN, "    static int run()");
    let statics = narrowed("K.java", &text, "    static", "    private static");
    assert_bead("static", &[statics, returns("K.run()")]);
}

#[test]
fn a_use_inside_the_class_is_quiet() {
    // The other side adds `members` to the class at the end of `K.java`.
    let inside = |members: &str| {
        let base = with(K, "    int p;\n\n    int q;");
        let mut f = k_from(&base);
        f.usage = base.replace("    int q;\n", &format!("    int q;\n\n{members}\n"));
        f
    };
    let nested = "class O {\n    static class K {\n        int run() {\n            return 1;\n        }\n    }\n\n    int p;\n\n    int q;\n}\n";
    let mut outer = narrowed("O.java", nested, "        int run()", "        private int run()");
    outer.usage = nested.replace("    int q;\n", &format!("    int q;\n\n{}\n", g(CALL)));
    no_finding(vec![
        ("same class", vec![inside(&g(CALL))]),
        (
            "nested type",
            vec![inside(&format!("    static class N {{\n{}\n    }}", g(CALL)))],
        ),
        ("outer class of a nested K", vec![outer]),
    ]);
}

#[test]
fn an_overload_that_is_visible_and_fits_is_quiet() {
    let text = K.replace(RUN, "    int run(String a)");
    let same_count = "    int run(int a) {\n        return 2;\n    }\n\n    int run(String a)";
    let same_count = narrowed(
        "K.java",
        &text.replace("    int run(String a)", same_count),
        "    int run(String a)",
        "    private int run(String a)",
    );
    let varargs = k_with("    int run(int... a) {\n        return 2;\n    }\n");
    no_finding(vec![
        ("same count", vec![same_count, returns("new K().run(1)")]),
        ("varargs", vec![varargs, returns(CALL)]),
    ]);
}

#[test]
fn an_anonymous_subclass_is_quiet() {
    let visible = "new K() { public int run() { return 2; } }.run()";
    no_finding(vec![
        ("empty", vec![k(), returns("new K() { }.run()")]),
        ("its own run", vec![k(), returns(visible)]),
    ]);
}

/// The merge breaks nothing: one side did both, or it was broken before.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let used = with(B, &g(CALL));
    let private = K.replace(RUN, PRIVATE);
    let p = file("P.java", "class P {}\n", "class P {}\n", "class P { int a; }\n");
    let broken = file("A.java", "", &used.replace("class B", "class A"), "");
    no_finding(vec![
        (
            "the narrowing side already has a broken use",
            vec![k(), broken, returns(CALL)],
        ),
        ("the use was in base", vec![k(), same("B.java", &used), p.clone()]),
        ("private in base", vec![same("K.java", &private), returns(CALL)]),
        ("both on one side", vec![k(), file("B.java", B, &used, B), p]),
    ]);
}

#[test]
fn what_cannot_be_read_with_certainty_is_quiet() {
    let at = |f: File, path| File { path, ..f };
    let sub = "class B extends Unseen {\n}\n";
    let packaged = |f: File, path| headed(f, path, "package p;\n");
    no_finding(vec![
        (
            "supertype of K",
            vec![k_from(&K.replace("class K", "class K extends A")), returns(CALL)],
        ),
        (
            "supertype of B",
            vec![k(), file("B.java", sub, sub, &with(sub, &g(CALL)))],
        ),
        ("two types K", vec![k(), same("x/K.java", K), returns(CALL)]),
        (
            "type parameter",
            vec![k(), b(&g(CALL).replace("int g", "<K> int g"))],
        ),
        (
            "import of another K",
            vec![k(), headed(returns(CALL), "B.java", "import q.K;\n")],
        ),
        ("two trees", vec![at(k(), "x/K.java"), at(returns(CALL), "y/B.java")]),
        ("only K has a package", vec![packaged(k(), "K.java"), returns(CALL)]),
        ("only B has a package", vec![k(), packaged(returns(CALL), "B.java")]),
    ]);
}

/// The forms the module docs list as missed.
#[test]
fn forms_that_are_not_followed_are_quiet() {
    let field = K.replace(RUN, "    int f;\n\n    int run()");
    let field = narrowed("K.java", &field, "    int f", "    private int f");
    let nested = "class O {\n    class K {\n        int run() {\n            return 1;\n        }\n    }\n}\n";
    let nested = narrowed("O.java", nested, "        int run()", "        private int run()");
    no_finding(vec![
        ("field", vec![field, returns("new K().f")]),
        (
            "method reference",
            vec![k(), b("    java.util.function.IntSupplier s = new K()::run;")],
        ),
        ("parentheses", vec![k(), returns("(new K()).run()")]),
        (
            "qualified type",
            vec![
                headed(k(), "p/K.java", "package p;\n"),
                headed(returns("new p.K().run()"), "p/B.java", "package p;\n"),
            ],
        ),
        ("inner class", vec![nested, returns("new O().new K().run()")]),
    ]);
}

/// A file without a `package` can't be told to be Java when it can't be read,
/// so any that mentions `K` counts.
#[test]
fn a_syntax_error_in_a_file_without_a_package_is_quiet() {
    let with = |text: &str| {
        let files = [k(), returns(CALL), same("A.java", text)];
        let merged: Vec<String> = files.iter().map(|f| merged("other file", f)).collect();
        [MergeSide::Ours, MergeSide::Theirs].map(|side| findings(&files, &merged, side).len())
    };
    assert_eq!(with("class A {\n    K k;\n}\n"), [1, 1], "readable");
    assert_eq!(with("class A {\n    K k;\n    void (\n"), [0, 0], "broken");
}
