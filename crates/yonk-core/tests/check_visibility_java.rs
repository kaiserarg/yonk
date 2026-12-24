//! A Java member one side makes private or package-private, and a use from
//! outside that the other side adds (bead yonk-036fs).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
    public void run() {
    }
}
";
const PUBLIC: &str = "public void run()";
const PRIVATE: &str = "private void run()";
const B: &str = "package p;

public class B {
    void b(K k) {
        k.run();
    }
}
";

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

/// The bead's `K.java`, with these lines in the class too.
fn k_with(members: &str) -> File {
    let text = K.replacen("    public", &format!("{members}    public"), 1);
    narrowed("p/K.java", &text, PUBLIC, PRIVATE)
}

fn k() -> File {
    k_with("")
}

/// A new class `p.B` with these members.
fn b(members: &str) -> File {
    new("p/B.java", &format!("package p;\n\npublic class B {{\n{members}\n}}\n"))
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

const MESSAGE: &str = "theirs made `K.run` private, but ours added a call of it in `B`";

/// The bead's `K` and this other file: the bead's finding.
fn assert_bead(name: &str, files: &[File]) {
    assert_found(name, files, &[("p/B.java", "run", MESSAGE)]);
}

#[test]
fn the_beads_case_is_reported_once() {
    assert_bead("new file", &[k(), new("p/B.java", B)]);
    let base = B.replace("        k.run();\n", "");
    assert_bead("edited file", &[k(), file("p/B.java", &base, &base, B)]);
    assert_bead("other file first", &[new("p/B.java", B), k()]);
}

#[test]
fn every_receiver_with_a_written_type_is_followed() {
    for (name, members) in [
        ("field", "    K k;\n    void b() { k.run(); }"),
        ("this.field", "    K k;\n    void b() { this.k.run(); }"),
        ("local", "    void b() { K k = null; k.run(); }"),
        ("loop", "    void b(K[] ks) { for (K k : ks) { k.run(); } }"),
        ("for", "    void b() { for (K k = null; ; ) { k.run(); } }"),
        ("lambda", "    Object b() { return (java.util.function.Consumer<K>) (K k) -> k.run(); }"),
        ("switch", "    void b(int i) { switch (i) { case 1: K k = null; case 2: k = null; k.run(); } }"),
        ("local hides field", "    String k;\n    void b(K k) { k.run(); }"),
        ("comment", "    void b(K k) { k.run(/* none */); }"),
    ] {
        assert_bead(name, &[k(), b(members)]);
    }
    let two = b("    void a(K k) { k.run(); }\n    void b(K k) { k.run(); }\n    static class C { void c(K k) { k.run(); } }");
    let message = "theirs made `K.run` private, but ours added a call of it in `B`, `B.C`";
    assert_found("two types", &[k(), two], &[("p/B.java", "run", message)]);
}

#[test]
fn a_static_call_is_reported() {
    let text = K.replace("public void", "public static void");
    let k = narrowed("p/K.java", &text, "public static", "private static");
    assert_bead("K.run()", &[k, b("    void b() { K.run(); }")]);
}

/// Java reads `K` in `K.run()` as a field before it reads it as a class.
#[test]
fn a_static_import_that_may_bind_a_field_of_that_name_is_quiet() {
    let text = K.replace("public void", "public static void");
    let statics = narrowed("p/K.java", &text, "public static", "private static");
    let importing = |import: &str, text: &str| {
        let head = format!("package p;\n\nimport static {import};");
        new("p/B.java", &text.replace("package p;", &head))
    };
    let call = B.replace("b(K k)", "b()").replace("k.run", "K.run");
    no_finding(vec![
        ("glob", vec![statics.clone(), importing("q.C.*", &call)]),
        ("single", vec![statics.clone(), importing("q.C.K", &call)]),
    ]);
    assert_bead("another name", &[statics, importing("q.C.X", &call)]);
    // A variable of the file hides any imported field.
    assert_bead("variable", &[k(), importing("q.C.*", B)]);
}

#[test]
fn package_private_is_reported_from_another_package() {
    let k = narrowed("p/K.java", K, PUBLIC, "void run()");
    let message = "theirs made `K.run` package-private, but ours added a call of it in `B`";
    let b = B.replace("package p;", "package q;\n\nimport p.K;");
    assert_found("import", &[k, new("q/B.java", &b)], &[("q/B.java", "run", message)]);
}

#[test]
fn fields_and_constructors_are_reported() {
    let text = "package p;\n\npublic class K {\n    public int a, f = 1;\n\n    public K(int a) {\n    }\n}\n";
    assert_found(
        "field",
        &[
            narrowed("p/K.java", text, "public int a", "private int a"),
            b("    int b(K k) { return k.f; }"),
        ],
        &[(
            "p/B.java",
            "f",
            "theirs made `K.f` private, but ours added a use of it in `B`",
        )],
    );
    assert_found(
        "constructor",
        &[
            narrowed("p/K.java", text, "public K(", "private K("),
            b("    Object b() { return new K(1); }"),
        ],
        &[(
            "p/B.java",
            "K",
            "theirs made the constructor of `K` private, but ours added a `new K(..)` in `B`",
        )],
    );
}

/// `name` is a method every enum has, but not every class.
#[test]
fn a_class_may_have_a_method_named_like_one_of_enums() {
    let k = K.replace("run", "name");
    let k = narrowed("p/K.java", &k, "public void", "private void");
    let message = MESSAGE.replace("run", "name");
    assert_found(
        "name",
        &[k, b("    void b(K k) { k.name(); }")],
        &[("p/B.java", "name", &message)],
    );
}

/// As the merge driver checks one file.
#[test]
fn two_top_level_classes_in_one_file() {
    let base = "class K {\n    void run() {\n    }\n}\n\nclass P {\n    int p;\n}\n\nclass B {\n    void a() {\n    }\n}\n";
    let f = file(
        "K.java",
        base,
        &base.replace("    void run", "    private void run"),
        &base.replace("    void a() {\n", "    void a(K k) {\n        k.run();\n"),
    );
    let text = merged("one file", &f);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs) = sides(&f, side);
        let want = Finding {
            path: None,
            kind: FindingKind::BrokenReference,
            symbol: "run".into(),
            side: Some(side),
            message: from_side(MESSAGE, side),
        };
        assert_eq!(check(java(), base, ours, theirs, &text), [want], "{side:?}");
    }
}

#[test]
fn a_use_that_still_reaches_the_member_is_quiet() {
    let inside = |members: &str| {
        let base = K.replace("    }\n}", "    }\n\n    int p;\n\n    int q;\n}");
        let mut f = narrowed("p/K.java", &base, PUBLIC, PRIVATE);
        f.usage = base.replace("    int q;\n", &format!("    int q;\n{members}\n"));
        vec![f]
    };
    let package = narrowed("p/K.java", K, PUBLIC, "void run()");
    let protected = narrowed("p/K.java", K, PUBLIC, "protected void run()");
    let sub = "package q;\n\nimport p.K;\n\npublic class B extends K {\n    void b(B k) {\n        k.run();\n        run();\n    }\n}\n";
    no_finding(vec![
        ("same class", inside("    void b(K k) { k.run(); }")),
        ("nested class", inside("    static class N { void b(K k) { k.run(); } }")),
        ("same package", vec![package, new("p/B.java", B)]),
        ("subclass", vec![protected.clone(), new("q/B.java", sub)]),
        ("protected, same package", vec![protected, new("p/B.java", B)]),
        (
            "overload",
            vec![k_with("    public void run(int a) {\n    }\n\n"), b("    void b(K k) { k.run(1); }")],
        ),
        (
            "varargs overload",
            vec![k_with("    public void run(int... a) {\n    }\n\n"), b("    void b(K k) { k.run(); }")],
        ),
        (
            "field of that name",
            vec![k_with("    public int run;\n\n"), b("    int b(K k) { return k.run; }")],
        ),
        ("var", vec![k(), b("    void b(K a) { var k = a; k.run(); }")]),
        (
            "inferred lambda parameter",
            vec![k(), b("    java.util.function.Consumer<K> b = k -> k.run();")],
        ),
        (
            "result of a call",
            vec![k(), b("    K make() { return null; }\n    void b() { make().run(); }")],
        ),
    ]);
}

#[test]
fn an_overload_of_the_same_count_is_quiet_only_while_visible() {
    let int = "    VIS void run(int a) {\n    }\n\n";
    let text = K
        .replace("run()", "run(String a)")
        .replace("    public", &format!("{int}    public"));
    let files = |vis: &str| {
        let k = narrowed(
            "p/K.java",
            &text.replace("VIS", vis),
            "public void run(String",
            "private void run(String",
        );
        [k, b("    void b(K k) { k.run(\"a\"); }")]
    };
    assert_found("visible", &files("protected"), &[]);
    assert_bead("private", &files("private"));
}

#[test]
fn what_cannot_be_read_with_certainty_is_quiet() {
    let other = "package q;\n\npublic class K {\n    public void run() {\n    }\n}\n";
    let import = |line: &str| B.replace("package p;", &format!("package r;\n\n{line}"));
    let sub = |head: &str| narrowed("p/K.java", &K.replace("class K", head), PUBLIC, PRIVATE);
    let lombok = "package p;\n\n@lombok.AllArgsConstructor\npublic class K {\n    int f;\n\n    public K() {\n    }\n}\n";
    let fields = "package p;\n\n@FieldDefaults(level = AccessLevel.PUBLIC)\npublic class K {\n    public int f;\n}\n";
    let read = "package q;\n\nimport p.K;\n\npublic class B {\n    int b(K k) { return k.f; }\n}\n";
    no_finding(vec![
        (
            "local hides field",
            vec![k(), b("    K k;\n    void b(Other k) { k.run(); }")],
        ),
        (
            "anonymous class",
            vec![k(), b("    void b(K k) { new Other() { void c() { k.run(); } }; }")],
        ),
        (
            "pattern variable",
            vec![k(), b("    K k;\n    void b(Object o) { if (o instanceof Other k) { k.run(); } }")],
        ),
        (
            "catch parameter",
            vec![k(), b("    K k;\n    void b() { try { } catch (Other k) { k.run(); } }")],
        ),
        (
            "array",
            vec![k(), b("    void b(K... k) { k.run(); }\n    void c(K k[]) { k.run(); }")],
        ),
        ("type parameter", vec![k(), b("    <K extends Other> void b(K k) { k.run(); }")]),
        ("qualified type", vec![k(), b("    void b(q.K k) { k.run(); }")]),
        (
            "import of another K",
            vec![k(), new("r/B.java", &import("import q.K;"))],
        ),
        ("glob import", vec![k(), new("r/B.java", &import("import p.*;"))]),
        (
            "two types K",
            vec![k(), same("q/K.java", other), new("p/B.java", B)],
        ),
        (
            "nested K",
            vec![k(), b("    class K { void run() {} }\n    void b(K k) { k.run(); }")],
        ),
        ("superclass", vec![sub("class K extends A"), new("p/B.java", B)]),
        ("interface", vec![sub("class K implements A"), new("p/B.java", B)]),
        (
            "another source tree",
            vec![
                File { path: "a/src/main/java/p/K.java", ..k() },
                new("b/src/main/java/p/B.java", B),
            ],
        ),
        (
            "Lombok constructor",
            vec![
                narrowed("p/K.java", lombok, "public K(", "private K("),
                b("    Object b() { return new K(); }"),
            ],
        ),
        (
            "Lombok field",
            vec![narrowed("p/K.java", fields, "public int", "int"), new("q/B.java", read)],
        ),
        (
            "method of Object",
            vec![
                narrowed("p/K.java", &K.replace("run", "wait"), "public void", "private void"),
                b("    void b(K k) { k.wait(); }"),
            ],
        ),
    ]);
}

/// An unreadable file may declare another `K` or already hold a broken use.
#[test]
fn a_syntax_error_in_another_java_file_is_quiet() {
    let with = |text: &str| {
        let files = [k(), new("p/B.java", B), same("p/A.java", text)];
        let merged: Vec<String> = files.iter().map(|f| merged("other file", f)).collect();
        [MergeSide::Ours, MergeSide::Theirs].map(|side| findings(&files, &merged, side).len())
    };
    assert_eq!(with("package p;\n\nclass A {\n}\n"), [1, 1], "readable");
    assert_eq!(with("package p;\n\nclass A {\n    void (\n"), [0, 0], "broken");
}

#[test]
fn a_test_of_the_same_module_is_reported() {
    let main = File { path: "src/main/java/p/K.java", ..k() };
    let test = "src/test/java/p/B.java";
    assert_found("test tree", &[main, new(test, B)], &[(test, "run", MESSAGE)]);
}

/// The merge breaks nothing: one side did both, or it was broken before.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let p = |text: &str| file("p/P.java", "class P {}\n", "class P {}\n", text);
    let used = file("p/B.java", "", B, "");
    let private = K.replace(PUBLIC, PRIVATE);
    let hidden = K.replace("public class", "class");
    let importing = B.replace("package p;", "package q;\n\nimport p.K;");
    no_finding(vec![
        ("both on one side", vec![k(), used.clone(), p("class P { int a; }\n")]),
        ("one side only", vec![k(), used]),
        ("only narrowed", vec![k(), same("p/A.java", "package p;\nclass A {}\n")]),
        ("only used", vec![same("p/K.java", K), new("p/B.java", B)]),
        ("both narrow", vec![file("p/K.java", K, &private, &private), new("p/B.java", B)]),
        ("private before", vec![same("p/K.java", &private), new("p/B.java", B)]),
        (
            "the narrowing side already has a broken use",
            vec![
                k(),
                file("p/A.java", "", &B.replace("class B", "class A"), ""),
                new("p/B.java", B),
            ],
        ),
        (
            "the use was there before",
            vec![k(), same("p/B.java", B), p("class P { int a; }\n")],
        ),
        (
            "the class was out of reach already",
            vec![
                narrowed("p/K.java", &hidden, PUBLIC, PRIVATE),
                new("q/B.java", &importing),
            ],
        ),
    ]);
}

/// A type inherits the member types of its supertypes, and those hide a type
/// of the same name in the package.
#[test]
fn a_supertype_that_may_have_a_member_of_that_name_is_quiet() {
    let class = |head: &str, members: &str| {
        let text = format!("package p;\n\n{head} {{\n{members}\n}}\n");
        new("p/B.java", &text)
    };
    let call = "    void b(K k) { k.run(); }";
    let a = |text: &str| same("p/A.java", &format!("package p;\n\n{text}\n"));
    let statics = narrowed(
        "p/K.java",
        &K.replace("public void", "public static void"),
        "public static",
        "private static",
    );
    let constructor = narrowed(
        "p/K.java",
        &K.replace("void run", "K"),
        "public K()",
        "private K()",
    );
    no_finding(vec![
        // `A` is unchanged, so the merge doesn't show its `static class K`.
        ("superclass", vec![k(), class("public class B extends A", call)]),
        (
            "the merge shows A.K",
            vec![
                k(),
                class("public class B extends A", call),
                a("class A {\n    static class K { void run() {} }\n}"),
            ],
        ),
        ("interface", vec![k(), class("class B implements A", call)]),
        ("generic", vec![k(), class("class B extends A<String>", call)]),
        ("qualified", vec![k(), class("class B extends q.A", call)]),
        ("extended interface", vec![k(), class("interface B extends A", "    default void b(K k) { k.run(); }")]),
        ("record", vec![k(), class("record B(K k) implements A", "    void b() { k.run(); }")]),
        ("enum", vec![k(), class("enum B implements A", "    X;\n    void b(K k) { k.run(); }")]),
        (
            "around the use's type",
            vec![k(), class("class B extends A", "    static class C { void c(K k) { k.run(); } }")],
        ),
        (
            "anonymous class",
            vec![k(), b("    Object b() { return new A() { void c(K k) { k.run(); } }; }")],
        ),
        (
            "supertype of a supertype",
            vec![k(), class("class B extends A", call), a("class A extends Unseen {}")],
        ),
        (
            "around a supertype",
            vec![
                k(),
                class("class B extends Unseen", "    static class A {}\n    static class C extends A { void c(K k) { k.run(); } }"),
            ],
        ),
        ("static call", vec![statics.clone(), class("class B extends A", "    void b() { K.run(); }")]),
        (
            "a field hides the class",
            vec![
                statics,
                class("class B extends A", "    void b() { K.run(); }"),
                a("class A {\n    Other K;\n}"),
            ],
        ),
        (
            "constructor",
            vec![constructor, class("class B extends A", "    Object b() { return new K(); }")],
        ),
    ]);
}

#[test]
fn a_use_below_supertypes_the_merge_shows_is_reported() {
    let class = |text: &str| new("p/B.java", &format!("package p;\n\n{text}\n"));
    let b = "class B extends A<String> implements I {\n    void b(K k) { k.run(); }\n}";
    let shown = same(
        "p/A.java",
        "package p;\n\nclass A<T> implements I {\n    int a;\n}\n\ninterface I {}\n",
    );
    assert_bead("supertypes", &[k(), class(b), shown]);
    // Only the types around the use matter.
    let b = "class B {\n    static class C extends Unseen {}\n    void b(K k) { k.run(); }\n}";
    assert_bead("another type's supertype", &[k(), class(b)]);
}

#[test]
fn a_type_of_the_same_file_is_quiet_below_an_unseen_supertype() {
    let one_file = |head: &str| {
        let base = format!(
            "package p;\n\nclass K {{\n    void run() {{\n    }}\n}}\n\nclass P {{\n    int p;\n}}\n\n{head} {{\n    void a() {{\n    }}\n}}\n"
        );
        file(
            "p/B.java",
            &base,
            &base.replace("    void run", "    private void run"),
            &base.replace("    void a() {\n", "    void a(K k) {\n        k.run();\n"),
        )
    };
    assert_bead("no supertype", &[one_file("class B")]);
    assert_found("supertype", &[one_file("class B extends A")], &[]);
}
