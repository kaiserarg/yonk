//! A Java record component one side renames or removes, and a call of its
//! accessor that the other side adds (bead yonk-1lp83.102).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that removes the
/// component and on the side that uses it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removal: String,
    usage: String,
}

const K_PATH: &str = "src/main/java/p/K.java";
const U_PATH: &str = "src/main/java/p/U.java";

/// The case of the bead.
const K: &str = "package p;

record K(int a) {}
";
const U: &str = "package p;

class U {
}
";
const CALL: &str = "    int f(K k) { return k.a(); }";

fn file(path: &'static str, base: &str, removal: &str, usage: &str) -> File {
    File {
        path,
        base: base.into(),
        removal: removal.into(),
        usage: usage.into(),
    }
}

/// `text`, with `from` replaced by `to` on the removing side.
fn renamed(path: &'static str, text: &str, from: &str, to: &str) -> File {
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

/// The bead's `K.java`.
fn k() -> File {
    renamed(K_PATH, K, "int a", "int b")
}

/// A `K.java` with this text after `package p;`, whose `int a` is renamed.
fn record(text: &str) -> File {
    let text = format!("package p;\n\n{text}\n");
    renamed(K_PATH, &text, "K(int a", "K(int b")
}

/// The bead's `U.java`, where the other side adds these members.
fn u(members: &str) -> File {
    let usage = U.replacen("{\n", &format!("{{\n{members}\n"), 1);
    file(U_PATH, U, U, &usage)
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
    let text = merge(&f.removal, &f.usage);
    assert_eq!(text, merge(&f.usage, &f.removal), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.removal, &f.usage),
        MergeSide::Theirs => (&f.usage, &f.removal),
    }
}

/// All findings when `side` removes the component.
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
/// a path, a symbol and the message when theirs removes the component.
fn assert_found(name: &str, files: &[File], want: &[(&str, &str, &str)]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.removal, &f.usage, m] {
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

/// `message`, written for theirs, when `side` removes the component.
fn from_side(message: &str, side: MergeSide) -> String {
    match side {
        MergeSide::Theirs => message.to_string(),
        MergeSide::Ours => message
            .replace("theirs renamed", "OURS renamed")
            .replace("ours added", "theirs added")
            .replace("OURS", "ours"),
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// The bead's message, with the places of the calls.
fn message(places: &str) -> String {
    format!("theirs renamed or removed the component `a` of the record `K`, but ours added a call of `a()` in {places}")
}

/// One finding, in `U.java`.
fn assert_u(name: &str, files: &[File], places: &str) {
    assert_found(name, files, &[(U_PATH, "a", &message(places))]);
}

#[test]
fn the_beads_case_is_reported_in_both_side_orders() {
    assert_u("renamed", &[k(), u(CALL)], "`U` (line 4)");
    assert_u("other file first", &[u(CALL), k()], "`U` (line 4)");
    let removed = renamed(K_PATH, K, "int a", "");
    assert_u("removed", &[removed, u(CALL)], "`U` (line 4)");
    let two = K.replace("int a", "int a, String c");
    let removed = renamed(K_PATH, &two, "int a, ", "");
    assert_u("one of two removed", &[removed, u(CALL)], "`U` (line 4)");
    let varargs = K.replace("int a", "int... a");
    let varargs = renamed(K_PATH, &varargs, "int... a", "int... b");
    let call = CALL.replace("int f", "int[] f");
    assert_u("varargs", &[varargs, u(&call)], "`U` (line 4)");
}

#[test]
fn every_receiver_with_a_written_type_is_followed() {
    for (name, members) in [
        ("local", "    int f() { K k = null; return k.a(); }"),
        ("field", "    K k; int f() { return k.a(); }"),
        ("this.field", "    K k; int f() { return this.k.a(); }"),
        ("loop", "    void f(K[] ks) { for (K k : ks) { k.a(); } }"),
        ("for", "    void f() { for (K k = null; ; ) { k.a(); } }"),
        ("typed lambda", "    Object f() { return (java.util.function.Consumer<K>) (K k) -> k.a(); }"),
        ("local hides field", "    String k; int f(K k) { return k.a(); }"),
        ("comment", "    int f(K k) { return k.a(/* none */); }"),
    ] {
        assert_u(name, &[k(), u(members)], "`U` (line 4)");
    }
}

#[test]
fn every_added_call_is_named() {
    let two = format!("{CALL}\n\n    int g(K k) {{ return k.a(); }}");
    assert_u("two", &[k(), u(&two)], "`U` (lines 4, 6)");
    let nested = format!("{CALL}\n    static class C {{\n    {CALL}\n    }}");
    assert_u("nested", &[k(), u(&nested)], "`U` (line 4), `U.C` (line 6)");
}

#[test]
fn every_plain_record_is_followed() {
    let generic = renamed(
        K_PATH,
        "package p;\n\nrecord K<T>(int a, T t) {}\n",
        "int a",
        "int b",
    );
    let call = CALL.replace("K k", "K<String> k");
    assert_u("generic", &[generic, u(&call)], "`U` (line 4)");
    let comparable = record("record K(int a) implements Comparable<K> {\n    public int compareTo(K o) { return 0; }\n}");
    assert_u("Comparable", &[comparable, u(CALL)], "`U` (line 4)");
    let serializable =
        record("import java.io.Serializable;\n\nrecord K(int a) implements Serializable {}");
    assert_u("Serializable", &[serializable, u(CALL)], "`U` (line 4)");
    let methods = record("record K(int a) {\n    int c() { return 1; }\n}");
    assert_u("another method", &[methods, u(CALL)], "`U` (line 4)");
}

#[test]
fn a_call_from_another_package_or_the_tests_is_reported() {
    let public = renamed(K_PATH, &K.replace("record", "public record"), "int a", "int b");
    let path = "src/main/java/q/U.java";
    let importing = format!("package q;\n\nimport p.K;\n\nclass U {{\n{CALL}\n}}\n");
    let want = message("`U` (line 6)");
    assert_found("import", &[public, new(path, &importing)], &[(path, "a", &want)]);
    let path = "src/test/java/p/U.java";
    let test = File { path, ..u(CALL) };
    let want = message("`U` (line 4)");
    assert_found("test tree", &[k(), test], &[(path, "a", &want)]);
}

/// As the merge driver checks one file.
#[test]
fn a_record_and_its_user_in_one_file() {
    let base = "record K(int a) {}\n\nclass P {\n    int p;\n}\n\nclass U {\n}\n";
    let f = file(
        "K.java",
        base,
        &base.replace("int a", "int b"),
        &base.replace("class U {\n", &format!("class U {{\n{CALL}\n")),
    );
    let text = merged("one file", &f);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs) = sides(&f, side);
        let want = Finding {
            path: None,
            kind: FindingKind::BrokenReference,
            symbol: "a".into(),
            side: Some(side),
            message: from_side(&message("`U` (line 8)"), side),
        };
        assert_eq!(check(java(), base, ours, theirs, &text), [want], "{side:?}");
    }
}

#[test]
fn a_record_that_still_has_the_method_is_quiet() {
    let method = "    public int a() { return 1; }\n";
    let base = "package p;\n\nrecord K(int a) {\n    int x() { return 1; }\n\n    int y() { return 1; }\n}\n";
    let with = |text: &str| text.replacen("    int y", &format!("{method}\n    int y"), 1);
    let gone = base.replace("int a", "int b");
    let interface = "interface I {\n    default int a() { return 1; }\n}";
    let shown = same("src/main/java/p/I.java", &format!("package p;\n\n{interface}\n"));
    let implementing = record("record K(int a) implements I {}");
    no_finding(vec![
        ("declared", vec![file(K_PATH, &with(base), &with(&gone), &with(base)), u(CALL)]),
        ("added by the removing side", vec![file(K_PATH, base, &with(&gone), base), u(CALL)]),
        ("added by the other side", vec![file(K_PATH, base, &gone, &with(base)), u(CALL)]),
        (
            "varargs",
            vec![record("record K(int a) {\n    int a(int... x) { return 1; }\n}"), u(CALL)],
        ),
        ("interface shown", vec![implementing.clone(), shown, u(CALL)]),
        ("interface not shown", vec![implementing, u(CALL)]),
        (
            "interface added with the rename",
            vec![renamed(K_PATH, K, "(int a)", "(int b) implements I"), u(CALL)],
        ),
        (
            "another Comparable, imported",
            vec![record("import q.Comparable;\n\nrecord K(int a) implements Comparable {}"), u(CALL)],
        ),
        (
            "another Comparable, in the package",
            vec![
                record("record K(int a) implements Comparable {}"),
                same(
                    "src/main/java/p/Comparable.java",
                    "package p;\n\ninterface Comparable {\n    default int a() { return 1; }\n}\n",
                ),
                u(CALL),
            ],
        ),
        (
            "Serializable that is not java.io's",
            vec![record("record K(int a) implements Serializable {}"), u(CALL)],
        ),
        (
            "Lombok's @Delegate",
            vec![record("record K(int a, @lombok.experimental.Delegate Other o) {}"), u(CALL)],
        ),
        (
            "Lombok's @ExtensionMethod",
            vec![
                k(),
                new(U_PATH, &format!("package p;\n\n@ExtensionMethod(X.class)\nclass U {{\n{CALL}\n}}\n")),
            ],
        ),
    ]);
}

#[test]
fn a_receiver_that_is_not_certain_to_be_the_record_is_quiet() {
    let user = |text: &str| new(U_PATH, &format!("package p;\n\n{text}\n"));
    let class = |head: &str| user(&format!("{head} {{\n{CALL}\n}}"));
    let other = "package q;\n\npublic record K(int a) {}\n";
    no_finding(vec![
        ("var", vec![k(), u("    int f(K o) { var k = o; return k.a(); }")]),
        ("array", vec![k(), u("    int f(K[] k) { return k.a(); }\n    int g(K k[]) { return k.a(); }")]),
        ("varargs", vec![k(), u("    int f(K... k) { return k.a(); }")]),
        (
            "another type",
            vec![k(), u("    int f(Other k) { return k.a(); }\n    record Other(int a) {}")],
        ),
        ("local hides field", vec![k(), u("    K k;\n    int f(Other k) { return k.a(); }")]),
        (
            "inferred lambda parameter",
            vec![k(), u("    K k;\n    java.util.function.Consumer<Other> f = k -> k.a();")],
        ),
        (
            "pattern variable",
            vec![k(), u("    K k;\n    void f(Object o) { if (o instanceof Other k) { k.a(); } }")],
        ),
        (
            "catch parameter",
            vec![k(), u("    K k;\n    void f() { try { } catch (Other k) { k.a(); } }")],
        ),
        ("no variable", vec![k(), u("    int f() { return k.a(); }")]),
        ("type name", vec![k(), u("    int f() { return K.a(); }")]),
        ("type parameter", vec![k(), u("    <K extends Other> int f(K k) { return k.a(); }")]),
        ("qualified type", vec![k(), u("    int f(q.K k) { return k.a(); }")]),
        (
            "nested K",
            vec![k(), u("    record K(int a) {}\n    int f(K k) { return k.a(); }")],
        ),
        ("imported from elsewhere", vec![k(), user(&format!("import q.K;\n\nclass U {{\n{CALL}\n}}"))]),
        ("declared twice", vec![k(), same("src/main/java/q/K.java", other), u(CALL)]),
        ("unseen superclass", vec![k(), class("class U extends A")]),
        ("unseen interface", vec![k(), class("class U implements A")]),
        (
            "anonymous class",
            vec![k(), u("    Object f(K k) { return new A() { int g() { return k.a(); } }; }")],
        ),
        (
            "another source tree",
            vec![
                File { path: "x/src/main/java/p/K.java", ..k() },
                File { path: "y/src/main/java/p/U.java", ..u(CALL) },
            ],
        ),
    ]);
}

#[test]
fn a_supertype_the_merge_shows_is_read() {
    let text = format!("package p;\n\nclass U extends A {{\n{CALL}\n}}\n\nclass A {{}}\n");
    assert_u("shown", &[k(), new(U_PATH, &text)], "`U` (line 4)");
}

/// The merge breaks nothing: it was broken before, or the accessor is there.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let used = U.replacen("{\n", &format!("{{\n{CALL}\n"), 1);
    let two = "package p;\n\nrecord K(int a, int b) {}\n";
    let p = |text: &str| file("src/main/java/p/P.java", "class P {}\n", "class P {}\n", text);
    let changed = || p("class P { int a; }\n");
    let gone = K.replace("int a", "int b");
    no_finding(vec![
        (
            "the removing side already has such a call",
            vec![
                k(),
                file("src/main/java/p/V.java", "", &used.replace("class U", "class V"), ""),
                u(CALL),
            ],
        ),
        ("the call was there before", vec![k(), same(U_PATH, &used), changed()]),
        ("both on one side", vec![k(), file(U_PATH, U, &used, U), changed()]),
        ("reordered", vec![renamed(K_PATH, two, "int a, int b", "int b, int a"), u(CALL)]),
        ("type changed", vec![renamed(K_PATH, K, "int a", "long a"), u(CALL)]),
        ("both rename", vec![file(K_PATH, K, &gone, &gone), u(CALL)]),
        ("gone before", vec![file(K_PATH, &gone, &gone.replace("int b", "int c"), &gone), u(CALL)]),
        ("arguments", vec![k(), u("    int f(K k) { return k.a(1); }")]),
        ("another component", vec![renamed(K_PATH, two, "int a, ", ""), u("    int f(K k) { return k.b(); }")]),
        ("field", vec![k(), u("    int f(K k) { return k.a; }")]),
        (
            "parameter of a class's constructor",
            vec![renamed(K_PATH, "package p;\n\nclass K {\n    K(int a) {\n    }\n}\n", "int a", "int b"), u(CALL)],
        ),
    ]);
}

/// An unreadable file may declare another `K` or already hold a broken call.
#[test]
fn a_syntax_error_in_another_java_file_is_quiet() {
    let with = |text: &str| {
        let files = [k(), u(CALL), same("src/main/java/p/A.java", text)];
        let merged: Vec<String> = files.iter().map(|f| merged("other file", f)).collect();
        [MergeSide::Ours, MergeSide::Theirs].map(|side| findings(&files, &merged, side).len())
    };
    assert_eq!(with("package p;\n\nclass A {\n}\n"), [1, 1], "readable");
    assert_eq!(with("package p;\n\nclass A {\n    void (\n"), [0, 0], "broken");
}
