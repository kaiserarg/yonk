//! A Java method one side makes private or package-private, and a method
//! reference to it that the other side adds (bead yonk-1lp83.139).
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

/// The case of the bead.
const K: &str = "package p;

public class K {
    public static void run() {
    }
}
";
const PUBLIC: &str = "public static void run()";
const PRIVATE: &str = "private static void run()";
const U: &str = "package p;

public class U {
}
";
const MESSAGE: &str =
    "theirs made `K.run` private, but ours added a method reference to it in `U`";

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

/// `text`, a version of `K.java`, whose static `run()` one side makes private.
fn k_from(text: &str) -> File {
    narrowed("p/K.java", text, PUBLIC, PRIVATE)
}

fn k() -> File {
    k_from(K)
}

/// The bead's `K.java`, with these lines in the class too.
fn k_with(members: &str) -> File {
    k_from(&K.replacen("    public", &format!("{members}    public"), 1))
}

/// `K.java` with an instance method.
fn instance() -> File {
    let text = K.replace("static ", "");
    narrowed("p/K.java", &text, "public void", "private void")
}

/// The bead's class `p.U`, to which the other side adds these members.
fn u(members: &str) -> File {
    file("p/U.java", U, U, &U.replace("}\n", &format!("{members}\n}}\n")))
}

/// The bead's reference.
fn reference() -> File {
    u("    Runnable r = K::run;")
}

fn assert_reported(name: &str, files: &[File]) {
    assert_found(name, files, &[("p/U.java", "run", MESSAGE)]);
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

#[test]
fn the_beads_case_is_reported_once() {
    assert_reported("bead", &[k(), reference()]);
    assert_reported("other file first", &[reference(), k()]);
}

#[test]
fn every_receiver_with_a_written_type_is_followed() {
    for (name, members) in [
        ("parameter", "    Runnable u(K k) { return k::run; }"),
        ("field", "    K k;\n    Runnable u() { return k::run; }"),
        ("this.field", "    K k;\n    Runnable u() { return this.k::run; }"),
        ("local", "    void u() { K k = null; Runnable r = k::run; }"),
        ("type", "    java.util.function.Consumer<K> c = K::run;"),
        ("generic", "    Runnable u(K<String> k) { return k::run; }"),
        ("comments", "    Runnable u(K k) { return k /* a */ :: /* b */ run /* c */; }"),
    ] {
        assert_reported(name, &[instance(), u(members)]);
    }
    for (name, members) in [
        ("argument", "    void g(Runnable r) {}\n    void u() { g(K::run); }"),
        ("cast", "    Object o = (Runnable) K::run;"),
        ("type arguments", "    Runnable r = K::<String>run;"),
        ("two references", "    Runnable r = K::run;\n    Runnable s = K::run;"),
    ] {
        assert_reported(name, &[k(), u(members)]);
    }
}

#[test]
fn package_private_is_reported_from_another_package() {
    let k = narrowed("p/K.java", K, PUBLIC, "static void run()");
    let text = "package q;\n\nimport p.K;\n\npublic class U {\n    Runnable r = K::run;\n}\n";
    let message = MESSAGE.replace("private", "package-private");
    assert_found("import", &[k, new("q/U.java", text)], &[("q/U.java", "run", &message)]);
}

/// The parameters of the reference are unknown, so each overload counts.
#[test]
fn only_overloads_out_of_reach_leave_the_finding() {
    let int = "    private static void run(int a) {\n    }\n\n";
    assert_reported("private overload", &[k_with(int), reference()]);
    let text = K.replacen("    public", &format!("{}    public", int.replace("private", "public")), 1);
    let private = text.replace("public static", "private static");
    assert_reported("both narrowed", &[file("p/K.java", &text, &private, &text), reference()]);
    let one = K.replace("run()", "run(int a)");
    let one = narrowed("p/K.java", &one, "public static", "private static");
    let consumer = u("    java.util.function.IntConsumer c = K::run;");
    assert_reported("with a parameter", &[one, consumer]);
}

#[test]
fn a_call_and_a_reference_are_one_finding() {
    let message = MESSAGE.replace("a method reference to it", "a use of it");
    let both = "    Runnable r = K::run;\n    void u() { K.run(); }";
    assert_found("one type", &[k(), u(both)], &[("p/U.java", "run", &message)]);
    let nested = "    Runnable r = K::run;\n    static class N { void n() { K.run(); } }";
    let message = message.replace("`U`", "`U`, `U.N`");
    assert_found("two types", &[k(), u(nested)], &[("p/U.java", "run", &message)]);
    let message = MESSAGE.replace("a method reference to it", "a call of it");
    let call = u("    void u() { K.run(); }");
    assert_found("call only", &[k(), call], &[("p/U.java", "run", &message)]);
}

#[test]
fn an_overload_the_use_can_still_see_is_quiet() {
    let record_text = "package p;\n\npublic record K(int run) {\n    public static void run(int a) {\n    }\n}\n";
    let varargs = record_text.replace("int run)", "int... run)");
    let record = |text: &str| {
        let k = narrowed("p/K.java", text, "public static", "private static");
        vec![k, u("    java.util.function.Function<K, Object> f = K::run;")]
    };
    let anchored = K.replace("    }\n}", "    }\n\n    int p;\n\n    int q;\n}");
    let mut added = k_from(&anchored);
    added.usage = anchored.replace("    int q;\n", "    int q;\n\n    public static void run(int a) {\n    }\n");
    no_finding(vec![
        ("public", vec![k_with("    public static void run(int a) {\n    }\n\n"), reference()]),
        ("same package", vec![k_with("    static void run(int a) {\n    }\n\n"), reference()]),
        ("added by the using side", vec![added, reference()]),
        ("record accessor", record(record_text)),
        ("varargs record accessor", record(&varargs)),
        (
            "Lombok",
            vec![k_with("    @lombok.experimental.Tolerate\n    public void tolerated() {\n    }\n\n"), reference()],
        ),
        (
            "same package, package-private",
            vec![narrowed("p/K.java", K, PUBLIC, "static void run()"), reference()],
        ),
    ]);
}

/// A component of another name has no accessor `run()`.
#[test]
fn a_record_without_such_a_component_is_reported() {
    let text = "package p;\n\npublic record K(int a) {\n    public static void run() {\n    }\n}\n";
    assert_reported("record", &[k_from(text), reference()]);
}

#[test]
fn a_use_inside_the_same_top_level_class_is_quiet() {
    let inside = |members: &str| {
        let base = K.replace("    }\n}", "    }\n\n    int p;\n\n    int q;\n}");
        let mut f = k_from(&base);
        f.usage = base.replace("    int q;\n", &format!("    int q;\n{members}\n"));
        vec![f]
    };
    no_finding(vec![
        ("same class", inside("    Runnable r = K::run;")),
        ("nested class", inside("    static class N { Runnable r = K::run; }")),
    ]);
}

#[test]
fn supertypes_the_merge_does_not_show_are_quiet() {
    let k = |head: &str| k_from(&K.replace("class K", head));
    let sub = "package p;\n\npublic class U extends Unseen {\n    Runnable r = K::run;\n}\n";
    no_finding(vec![
        ("superclass", vec![k("class K extends A"), reference()]),
        ("interface", vec![k("class K implements A"), reference()]),
        ("of the user", vec![k("class K"), new("p/U.java", sub)]),
    ]);
}

#[test]
fn what_cannot_be_read_with_certainty_is_quiet() {
    let other = K.replace("package p;", "package q;");
    let glob = "package p;\n\nimport static q.C.*;\n\npublic class U {\n    Runnable r = K::run;\n}\n";
    let constructor = K.replace("static void run", "K");
    let constructor = narrowed("p/K.java", &constructor, "public K()", "private K()");
    let quiet = |name, members: &str| (name, vec![instance(), u(members)]);
    no_finding(vec![
        quiet("var", "    void u(K a) { var k = a; Runnable r = k::run; }"),
        quiet(
            "inferred lambda parameter",
            "    java.util.function.Function<K, Runnable> f = k -> k::run;",
        ),
        quiet("array", "    Runnable u(K[] k) { return k::run; }"),
        quiet("array type", "    Object o = (Runnable) K[]::run;"),
        quiet("type parameter", "    <K extends Other> void u() { Runnable r = K::run; }"),
        quiet("variable of another type", "    Other K;\n    Runnable r = K::run;"),
        quiet("super", "    Runnable u() { return super::run; }"),
        quiet("this", "    Runnable u() { return this::run; }"),
        quiet("qualified type", "    Runnable r = p.K::run;"),
        quiet("generic type", "    Runnable r = K<String>::run;"),
        quiet("call", "    K a() { return null; }\n    Runnable r = a()::run;"),
        quiet("new", "    Runnable r = new K()::run;"),
        quiet("another method", "    Runnable r = K::other;"),
        ("two types K", vec![k(), same("q/K.java", &other), reference()]),
        ("static glob import", vec![k(), new("p/U.java", glob)]),
        ("constructor", vec![constructor, u("    java.util.function.Supplier<K> s = K::new;")]),
        (
            "field of that name",
            vec![narrowed("p/K.java", &K.replace("static void run() {\n    }", "int run;"), "public int", "private int"), reference()],
        ),
    ]);
}

/// The merge breaks nothing: one side did both, or it was broken before.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let p = |text: &str| file("p/P.java", "class P {}\n", "class P {}\n", text);
    let used = reference().usage;
    let private = K.replace(PUBLIC, PRIVATE);
    let both = file("p/U.java", U, &used, U);
    no_finding(vec![
        ("both on one side", vec![k(), both.clone(), p("class P { int a; }\n")]),
        ("one side only", vec![k(), both]),
        ("only narrowed", vec![k(), same("p/U.java", U), p("class P { int a; }\n")]),
        ("only used", vec![same("p/K.java", K), reference()]),
        ("private before", vec![same("p/K.java", &private), reference()]),
        ("both narrow", vec![file("p/K.java", K, &private, &private), reference()]),
        (
            "the use was there before",
            vec![k(), same("p/U.java", &used), p("class P { int a; }\n")],
        ),
        (
            "the narrowing side already has a broken use",
            vec![
                k(),
                file("p/A.java", "", &used.replace("class U", "class A"), ""),
                reference(),
            ],
        ),
    ]);
}
