//! A method one side adds to a Java interface, and a class the other side
//! writes for the old one (bead yonk-8fh8f).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the class.
struct File {
    path: &'static str,
    base: String,
    method: String,
    class: String,
}

/// The case of the bead.
const BASE: &str = "interface I {
    void a();
}

class P {
    void one() {}
}
";
const NEW_CLASS: &str = "
class T implements I {
    public void a() {}
}
";
const BEAD_MERGED: &str = "interface I {
    void a();
    void b();
}

class P {
    void one() {}
}

class T implements I {
    public void a() {}
}
";
const A: &str = "    void a();\n";

/// `X.java`: `base`, plus the line `method` after `void a();`, or plus `added`
/// at the end.
fn grown(base: &str, method: &str, added: &str) -> File {
    assert!(base.contains(A), "no method a in\n{base}");
    File {
        path: "X.java",
        base: base.to_string(),
        method: base.replacen(A, &format!("{A}    {method}\n"), 1),
        class: format!("{base}{added}"),
    }
}

fn file(base: &str, added: &str) -> File {
    grown(base, "void b();", added)
}

/// The bead's interface and method, and this class.
fn class(added: &str) -> Vec<File> {
    vec![file(BASE, added)]
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        method: text.into(),
        class: text.into(),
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
    let text = merge(&f.method, &f.class);
    assert_eq!(text, merge(&f.class, &f.method), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.method, &f.class),
        MergeSide::Theirs => (&f.class, &f.method),
    }
}

/// The findings when `side` adds the method.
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
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind == FindingKind::MissingField);
    found
}

/// Check git's merged text in both side orders: exactly the findings on `I` in
/// `paths`. Returns the messages when ours adds the method.
fn assert_found(name: &str, files: &[File], paths: &[&str]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.method, &f.class, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    let [ours, _] = [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let found = findings(files, &merged, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        let want: Vec<_> = paths.iter().map(|p| (Some(*p), "I", Some(side))).collect();
        assert_eq!(got, want, "{name} ({side:?} added the method)");
        found
    });
    ours.into_iter().map(|f| f.message).collect()
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let f = file(BASE, NEW_CLASS);
    assert_eq!(merged("bead", &f), BEAD_MERGED);
    for (side, message) in [
        (
            MergeSide::Ours,
            "`I` gained method `b` in ours, but class `T` from theirs doesn't implement it",
        ),
        (
            MergeSide::Theirs,
            "`I` gained method `b` in theirs, but class `T` from ours doesn't implement it",
        ),
    ] {
        let mut want = Finding {
            path: Some("X.java".into()),
            kind: FindingKind::MissingField,
            symbol: "I".into(),
            side: Some(side),
            message: message.into(),
        };
        let files = std::slice::from_ref(&f);
        assert_eq!(findings(files, &[BEAD_MERGED.into()], side), [want.clone()]);

        // One file without a path, as the merge driver checks it.
        let (ours, theirs) = sides(&f, side);
        want.path = None;
        assert_eq!(check(java(), &f.base, ours, theirs, BEAD_MERGED), [want]);
    }
}

#[test]
fn a_type_without_the_new_method_is_reported_once() {
    let with = |more: &str, added: &str| vec![file(&format!("{BASE}{more}"), added)];
    let generic = BASE.replace("interface I", "interface I<V>");
    for (name, files, message) in [
        (
            "record",
            class("\nrecord R(int x) implements I {\n    public void a() {}\n}\n"),
            "record `R` from theirs doesn't implement it",
        ),
        (
            "enum",
            class("\nenum E implements I {\n    X, Y;\n    public void a() {}\n}\n"),
            "enum `E` from theirs doesn't implement it",
        ),
        (
            "anonymous class",
            class("\nclass Q {\n    I i = new I() {\n        public void a() {}\n    };\n}\n"),
            "an anonymous class doesn't implement it",
        ),
        (
            "local class",
            class("\nclass Q {\n    void q() {\n        class T implements I {\n            public void a() {}\n        }\n    }\n}\n"),
            "class `T` from theirs",
        ),
        (
            "two classes",
            class(&format!("{NEW_CLASS}{}", NEW_CLASS.replace("class T", "class U"))),
            "class `T` from theirs, class `U` from theirs don't implement it",
        ),
        (
            "generic interface",
            vec![file(&generic, &NEW_CLASS.replace("implements I", "implements I<String>"))],
            "class `T`",
        ),
        (
            "comments",
            class("\nclass T implements /* x */ I /* y */ {\n    // b\n    public void a() {}\n}\n"),
            "class `T`",
        ),
        (
            "through another interface",
            with("\ninterface J extends I {\n    void j();\n}\n", "\nclass T implements J {\n    public void a() {}\n    public void j() {}\n}\n"),
            "class `T`",
        ),
        (
            "superclass without the method",
            with("\nclass S {\n    public void a() {}\n}\n", "\nclass T extends S implements I {}\n"),
            "class `T`",
        ),
        (
            "through an abstract superclass",
            with("\nabstract class S implements I {}\n", "\nclass T extends S {\n    public void a() {}\n}\n"),
            "class `T`",
        ),
        (
            "other parameter count",
            class("\nclass T implements I {\n    public void a() {}\n    public void b(int x) {}\n}\n"),
            "class `T`",
        ),
        (
            "overload of an old method",
            vec![grown(BASE, "void a(int x, String... y);", NEW_CLASS)],
            "gained method `a` in ours",
        ),
        (
            "two methods",
            vec![grown(BASE, "void c();\n    void b();", NEW_CLASS)],
            "gained methods `b`, `c` in ours, but class `T` from theirs doesn't implement every one of them",
        ),
        (
            "annotation on the interface and the methods",
            vec![file(
                &format!("@Foo\n{BASE}"),
                &NEW_CLASS.replace("    public", "    @Override\n    public"),
            )],
            "class `T`",
        ),
    ] {
        let messages = assert_found(name, &files, &["X.java"]);
        assert!(messages[0].contains(message), "{name}: {messages:?}");
    }
}

/// The interface in `X.java` of package `p`, and the class in `T.java`, which
/// starts with `head`.
fn two_files(head: &str, added: &str) -> Vec<File> {
    let base = format!("{head}\nclass Q {{\n    int q;\n}}\n");
    vec![
        file(&format!("package p;\n\npublic {BASE}"), ""),
        File {
            path: "T.java",
            method: base.clone(),
            class: format!("{base}{added}"),
            base,
        },
    ]
}

#[test]
fn a_class_in_another_file_is_reported_there() {
    for (name, head) in [
        ("same package", "package p;\n"),
        ("import", "package q;\n\nimport p.I;\n"),
        ("package beats glob", "package p;\n\nimport q.*;\n"),
    ] {
        assert_found(name, &two_files(head, NEW_CLASS), &["T.java"]);
    }
    // A new file.
    let mut files = two_files("package p;\n", NEW_CLASS);
    files[1].base.clear();
    files[1].method.clear();
    assert_found("new file", &files, &["T.java"]);
}

/// `two_files` at these paths.
fn in_trees(interface: &'static str, class: &'static str, head: &str) -> Vec<File> {
    let mut files = two_files(head, NEW_CLASS);
    files[0].path = interface;
    files[1].path = class;
    files
}

const IN_P: &str = "package p;\n";
const IN_Q: &str = "package q;\n\nimport p.I;\n";

#[test]
fn a_class_in_the_same_source_tree_is_reported() {
    for (interface, class, head) in [
        ("a/src/p/X.java", "a/src/p/T.java", IN_P),
        ("a/src/p/X.java", "a/src/q/T.java", IN_Q),
        (
            "a/src/p/X.java",
            "a/src/p/q/T.java",
            "package p.q;\n\nimport p.I;\n",
        ),
        ("p/X.java", "q/T.java", IN_Q),
        // No directories for the package.
        ("a/X.java", "a/T.java", IN_P),
        // Tests see the main tree of their module.
        ("src/main/java/p/X.java", "src/test/java/p/T.java", IN_P),
        (
            "m/src/main/java/p/X.java",
            "m/src/integrationTest/java/p/T.java",
            IN_P,
        ),
    ] {
        assert_found(class, &in_trees(interface, class, head), &[class]);
    }
}

/// The other tree may have its own `p.I`, which the merge doesn't show.
#[test]
fn a_class_in_another_source_tree_is_not_reported() {
    for (interface, class, head) in [
        ("a/src/p/X.java", "b/src/p/T.java", IN_P),
        ("a/src/p/X.java", "b/src/q/T.java", IN_Q),
        ("guava/src/p/X.java", "android/guava/src/p/T.java", IN_P),
        ("m/src/test/java/p/X.java", "m/src/main/java/p/T.java", IN_P),
        ("a/src/main/java/p/X.java", "b/src/test/java/p/T.java", IN_P),
        (
            "m/src/main/java/p/X.java",
            "m/src/main/java9/p/T.java",
            IN_P,
        ),
        // `ap` is not the directory of package `p` in `a`.
        ("ap/X.java", "a/p/T.java", IN_P),
    ] {
        assert_found(class, &in_trees(interface, class, head), &[]);
    }

    // The superclass that `T` sees may have the method.
    let extends = NEW_CLASS.replace("class T", "class T extends S");
    let superclass = |path| {
        let mut files = two_files(IN_P, &extends);
        files[0].path = "a/src/p/X.java";
        files[1].path = "a/src/p/T.java";
        files.push(same(path, "package p;\n\nclass S {}\n"));
        files
    };
    assert_found(
        "superclass in the tree",
        &superclass("a/src/p/S.java"),
        &["a/src/p/T.java"],
    );
    assert_found("superclass elsewhere", &superclass("b/src/p/S.java"), &[]);
}

/// `U` implements the `I` of its own tree, so it says nothing about this one.
#[test]
fn a_class_in_another_source_tree_does_not_hide_a_finding() {
    let mut files = in_trees("a/src/p/X.java", "a/src/p/T.java", IN_P);
    let other = NEW_CLASS.replace("class T", "class U");
    files.push(same("b/src/p/U.java", &format!("{IN_P}{other}")));
    assert_found("other tree", &files, &["a/src/p/T.java"]);
}

#[test]
fn an_interface_of_another_package_is_not_reported() {
    no_finding(vec![
        ("other package", two_files("package q;\n", NEW_CLASS)),
        ("no package", two_files("", NEW_CLASS)),
        ("glob", two_files("package q;\n\nimport p.*;\n", NEW_CLASS)),
        (
            "import of another I",
            two_files("package p;\n\nimport other.I;\n", NEW_CLASS),
        ),
        (
            "static import of another I",
            two_files("package p;\n\nimport static other.O.I;\n", NEW_CLASS),
        ),
        (
            "written path",
            class(&NEW_CLASS.replace("implements I", "implements other.I")),
        ),
        (
            "declared twice",
            vec![
                file(BASE, NEW_CLASS),
                same("Y.java", "package y;\n\ninterface I {}\n"),
            ],
        ),
        (
            "type around it with an unseen superclass",
            class("\nclass Q extends Unseen {\n    class T implements I {\n        public void a() {}\n    }\n}\n"),
        ),
        (
            "member of the type of an object",
            class("\nclass Q {\n    Object o = p.new I() {\n        public void a() {}\n    };\n}\n"),
        ),
    ]);
}

#[test]
fn a_method_with_a_body_is_not_required() {
    no_finding(
        [
            "default void b() {}",
            "static void b() {}",
            "private void b() {}",
        ]
        .map(|m| (m, vec![grown(BASE, m, NEW_CLASS)]))
        .into(),
    );
}

#[test]
fn a_type_that_has_or_may_have_the_method_is_not_reported() {
    let with = |more: &str, added: &str| vec![file(&format!("{BASE}{more}"), added)];
    let has_b = "    public void a() {}\n    public void b() {}\n";
    no_finding(vec![
        (
            "it has the method",
            class(&format!("\nclass T implements I {{\n{has_b}}}\n")),
        ),
        (
            "abstract class",
            class(&NEW_CLASS.replace("class T", "abstract class T")),
        ),
        ("interface", class("\ninterface J extends I {}\n")),
        (
            "superclass with the method",
            with(
                &format!("\nclass S {{\n{has_b}}}\n"),
                "\nclass T extends S implements I {}\n",
            ),
        ),
        (
            "superclass outside the merge",
            class("\nclass T extends S implements I {\n    public void a() {}\n}\n"),
        ),
        (
            "interface outside the merge",
            class(&NEW_CLASS.replace("implements I", "implements I, K")),
        ),
        ("@Data", class(&NEW_CLASS.replace("class T", "@Data\nclass T"))),
        (
            "@Foo(1)",
            class(&NEW_CLASS.replace("class T", "@Foo(1)\nclass T")),
        ),
        (
            "annotated superclass",
            with("\n@Data\nclass S {}\n", "\nclass T extends S implements I {\n    public void a() {}\n}\n"),
        ),
        (
            "annotated field",
            class("\nclass T implements I {\n    @Delegate\n    private final I i = null;\n    public void a() {}\n}\n"),
        ),
        (
            "record component",
            class("\nrecord R(int b) implements I {\n    public void a() {}\n}\n"),
        ),
        (
            "varargs record component",
            class("\nrecord R(int... b) implements I {\n    public void a() {}\n}\n"),
        ),
        (
            "enum with constant bodies",
            class("\nenum E implements I {\n    X {\n        public void b() {}\n    };\n    public void a() {}\n}\n"),
        ),
        (
            "default method of another interface",
            with(
                "\ninterface J extends I {\n    default void b() {}\n}\n",
                &NEW_CLASS.replace("implements I", "implements J"),
            ),
        ),
        (
            "method of Object",
            vec![grown(BASE, "String toString();", NEW_CLASS)],
        ),
        (
            "method of every enum",
            vec![grown(
                BASE,
                "String name();",
                "\nenum E implements I {\n    X;\n    public void a() {}\n}\n",
            )],
        ),
        (
            "cyclic supertypes",
            with(
                "\ninterface J extends K {}\n\ninterface K extends J {}\n",
                &NEW_CLASS.replace("implements I", "implements J"),
            ),
        ),
        ("lambda", class("\nclass Q {\n    I i = () -> {};\n}\n")),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let broken = BASE.replacen(A, &format!("{A}    void b();\n"), 1);
    let old = format!("{BASE}{}", NEW_CLASS.replace("class T", "class Old"));
    let marked = |text: &str| text.replace("implements I", "implements I, Serializable");
    no_finding(vec![
        (
            "the same problem in base",
            vec![grown(
                &format!("{broken}{NEW_CLASS}"),
                "// More.",
                &NEW_CLASS.replace("class T", "class U"),
            )],
        ),
        (
            "the method's own side left a class behind",
            vec![file(&old, NEW_CLASS)],
        ),
        (
            "the same through Serializable",
            vec![file(
                &format!("import java.io.Serializable;\n\n{}", marked(&old)),
                &marked(NEW_CLASS),
            )],
        ),
        (
            "the class's side has the problem too",
            vec![File {
                class: format!("{broken}{NEW_CLASS}"),
                ..file(BASE, "")
            }],
        ),
    ]);
}

#[test]
fn a_resolved_merge_that_has_the_method_is_not_reported() {
    let f = [file(BASE, NEW_CLASS)];
    let fixed = BEAD_MERGED.replace(
        "    public void a() {}\n",
        "    public void a() {}\n    public void b() {}\n",
    );
    assert_ne!(fixed, BEAD_MERGED);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&f, std::slice::from_ref(&fixed), side), []);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let f = [file(BASE, NEW_CLASS)];
    let broken = format!("{BEAD_MERGED}\nclass Broken {{ void (\n");
    assert!(parse_entities(java(), &broken).is_err());
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&f, std::slice::from_ref(&broken), side), []);
    }
}

/// A file that can't be read may declare the interface too.
#[test]
fn an_interface_an_unreadable_file_may_declare_is_not_reported() {
    let files = [
        file(BASE, NEW_CLASS),
        same("Y.java", "interface I {\n    void (\n"),
    ];
    assert!(parse_entities(java(), &files[1].base).is_err());
    let merged = [BEAD_MERGED.to_string(), files[1].base.clone()];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), []);
    }
}

/// The class was there before: the other side made it implement the interface.
#[test]
fn an_old_class_that_starts_to_implement_the_interface_is_reported() {
    let mut f = file(BASE, "");
    f.class = BASE.replace(
        "class P {\n    void one() {}\n",
        "class P implements I {\n    void one() {}\n    public void a() {}\n",
    );
    let messages = assert_found("old class", &[f], &["X.java"]);
    assert_eq!(
        messages,
        ["`I` gained method `b` in ours, but class `P` doesn't implement it"]
    );
}

/// `NEW_CLASS` that implements `list`.
fn implements(list: &str) -> String {
    NEW_CLASS.replace("implements I", &format!("implements {list}"))
}

/// The bead's interface under `imports`, and this class.
fn importing(imports: &str, added: &str) -> Vec<File> {
    vec![file(&format!("{imports}\n\n{BASE}"), added)]
}

const SERIALIZABLE: &str = "import java.io.Serializable;";

#[test]
fn a_jdk_interface_without_methods_is_seen_through() {
    let t = "class `T`";
    for (name, files, message) in [
        (
            "import",
            importing(SERIALIZABLE, &implements("I, Serializable")),
            t,
        ),
        (
            "glob import",
            importing("import java.io.*;", &implements("I, Serializable")),
            t,
        ),
        (
            "other order",
            importing(SERIALIZABLE, &implements("Serializable, I")),
            t,
        ),
        (
            "written path of Serializable",
            class(&implements("I, java.io.Serializable")),
            t,
        ),
        (
            "written path of Cloneable",
            class(&implements("I, java.lang.Cloneable")),
            t,
        ),
        ("Cloneable", class(&implements("I, Cloneable")), t),
        (
            "both",
            importing(SERIALIZABLE, &implements("I, Serializable, Cloneable")),
            t,
        ),
        (
            "the interface extends it",
            vec![file(
                &format!(
                    "{SERIALIZABLE}\n\n{}",
                    BASE.replace("interface I", "interface I extends Serializable")
                ),
                NEW_CLASS,
            )],
            t,
        ),
        (
            "a superclass implements it",
            vec![file(
                &format!("{SERIALIZABLE}\n\n{BASE}\nclass S implements Serializable {{}}\n"),
                &NEW_CLASS.replace("class T", "class T extends S"),
            )],
            t,
        ),
        (
            "record",
            importing(
                SERIALIZABLE,
                "\nrecord R(int x) implements I, Serializable {\n    public void a() {}\n}\n",
            ),
            "record `R`",
        ),
        (
            "enum",
            importing(
                SERIALIZABLE,
                "\nenum E implements I, Serializable {\n    X, Y;\n    public void a() {}\n}\n",
            ),
            "enum `E`",
        ),
        (
            "type around it",
            class(&format!("\nclass Q implements Cloneable {{{NEW_CLASS}}}\n")),
            t,
        ),
    ] {
        let messages = assert_found(name, &files, &["X.java"]);
        assert!(messages[0].contains(message), "{name}: {messages:?}");
    }
    assert_found(
        "another file",
        &two_files(
            "package p;\n\nimport java.io.Serializable;\n",
            &implements("I, Serializable"),
        ),
        &["T.java"],
    );
}

#[test]
fn a_name_that_may_not_be_the_jdk_interface_is_not_reported() {
    let serializable = implements("I, Serializable");
    let cloneable = implements("I, Cloneable");
    no_finding(vec![
        ("no import", class(&serializable)),
        (
            "glob import of another package",
            importing("import other.*;", &serializable),
        ),
        (
            "import of another Serializable",
            importing("import other.Serializable;", &serializable),
        ),
        (
            "import of another Cloneable",
            importing("import other.Cloneable;", &cloneable),
        ),
        (
            "import beats glob",
            importing(
                "import other.Serializable;\nimport java.io.*;",
                &serializable,
            ),
        ),
        (
            "written path of another Serializable",
            class(&implements("I, other.Serializable")),
        ),
        (
            "superclass",
            class(&NEW_CLASS.replace("class T", "class T extends Cloneable")),
        ),
        (
            "superclass of the type around it",
            class(&format!("\nclass Q extends Cloneable {{{NEW_CLASS}}}\n")),
        ),
        (
            "declared in the merge",
            vec![file(
                &format!(
                    "{BASE}\ninterface Cloneable extends I {{\n    default void b() {{}}\n}}\n"
                ),
                &cloneable,
            )],
        ),
        (
            "type parameter",
            vec![file(
                &format!("{BASE}\nclass G<Cloneable> {{}}\n"),
                &cloneable,
            )],
        ),
        (
            "another interface is unseen",
            importing(SERIALIZABLE, &implements("I, Serializable, K")),
        ),
        (
            "it has the method",
            importing(
                SERIALIZABLE,
                &serializable.replace("a() {}\n", "a() {}\n    public void b() {}\n"),
            ),
        ),
    ]);
}
