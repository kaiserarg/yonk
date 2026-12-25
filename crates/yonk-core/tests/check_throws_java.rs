//! A checked exception one side adds to a Java method, and a call the other
//! side adds that neither catches nor declares it (bead yonk-mnoxy).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// exception and on the side that adds the call.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    throws: String,
    calls: String,
}

/// The files of the bead's case.
const K: &str = "package p;\n\npublic class K {\n    public void run() {\n    }\n}\n";
const B: &str = "package p;\n\npublic class B {\n    void b(K k) {\n        k.run();\n    }\n}\n";
const IO: &str = "java.io.IOException";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that adds the exception changes.
fn edits(path: &'static str, base: &str, throws: &str) -> File {
    File {
        path,
        base: base.into(),
        throws: throws.into(),
        calls: base.into(),
    }
}

/// A file only the side that adds the call changes.
fn calls(path: &'static str, base: &str, calls: &str) -> File {
    File {
        path,
        base: base.into(),
        throws: base.into(),
        calls: calls.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    edits(path, text, text)
}

/// `K` with `throws` on its method.
fn throwing(throws: &str) -> String {
    replaced(K, "run()", &format!("run() throws {throws}"))
}

/// `K.run` gets `throws`, and `p/B.java` is new with the text `b`.
fn case(throws: &str, b: &str) -> Vec<File> {
    with(throws, b, vec![])
}

fn with(throws: &str, b: &str, more: Vec<File>) -> Vec<File> {
    let mut files = vec![
        edits("p/K.java", K, &throwing(throws)),
        calls("p/B.java", "", b),
    ];
    files.extend(more);
    files
}

/// `B` with this body of `b(K k)`.
fn body(text: &str) -> String {
    replaced(B, "k.run();", text)
}

/// `B` with these members instead of `b`.
fn members(text: &str) -> String {
    format!("package p;\n\npublic class B {{\n{text}\n}}\n")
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
    let text = merge(&f.throws, &f.calls);
    assert_eq!(text, merge(&f.calls, &f.throws), "{name}");
    text
}

fn sides(f: &File, thrower: MergeSide) -> (&str, &str) {
    match thrower {
        MergeSide::Ours => (&f.throws, &f.calls),
        MergeSide::Theirs => (&f.calls, &f.throws),
    }
}

/// Every finding, of any kind, when `thrower` adds the exception.
fn findings(files: &[File], merged: &[String], thrower: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, thrower);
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

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

fn finding(path: Option<&str>, thrower: MergeSide, exceptions: &str) -> Finding {
    let (t, c) = match thrower {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let it = if exceptions.contains(',') {
        "any of them"
    } else {
        "it"
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "run".into(),
        side: Some(thrower),
        message: format!(
            "{t} made `K.run` throw {exceptions}, but {c} added a call that neither catches nor \
             declares {it}"
        ),
    }
}

/// Check git's merged text in both side orders: exactly one finding for each
/// path and its exceptions.
fn assert_found(name: &str, files: &[File], want: &[(&str, &str)]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.throws, &f.calls, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, exceptions)| finding(Some(path), side, exceptions))
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} added the exception)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported_once() {
    let files = case(IO, B);
    let merged = [throwing(IO), B.to_string()];
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours made `K.run` throw `IOException`, but theirs added a call that neither catches nor declares it",
        ),
        (
            MergeSide::Theirs,
            "theirs made `K.run` throw `IOException`, but ours added a call that neither catches nor declares it",
        ),
    ] {
        let want = Finding {
            path: Some("p/B.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "run".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn a_call_that_ignores_the_exception_is_reported_once() {
    let io = |b: String| case(IO, &b);
    let project = "package p;\n\npublic class MyException extends java.io.IOException {\n}\n";
    let field = |call: &str| {
        members(&format!(
            "    private final K k = new K();\n\n    void b() {{\n        {call};\n    }}"
        ))
    };
    for (name, files) in [
        ("parameter", io(B.into())),
        ("field", io(field("k.run()"))),
        ("this.k", io(field("this.k.run()"))),
        (
            "field declared after the call",
            io(members(
                "    void b() {\n        k.run();\n    }\n\n    K k = new K();",
            )),
        ),
        ("local", io(body("K x = k;\n        x.run();"))),
        (
            "for",
            io(replaced(&body("for (K k : ks) k.run();"), "K k)", "K[] ks)")),
        ),
        (
            "constructor",
            io(members("    B(K k) {\n        k.run();\n    }")),
        ),
        (
            "nested class",
            io(members(
                "    static class C {\n        void c(K k) {\n            k.run();\n        }\n    }",
            )),
        ),
        (
            "in a catch",
            io(body(
                "try {\n            k.hashCode();\n        } catch (RuntimeException e) {\n            k.run();\n        }",
            )),
        ),
        (
            "in a catch beside one that would catch it",
            io(body(
                "try {\n            k.hashCode();\n        } catch (IllegalStateException e) {\n            k.run();\n        } catch (Exception e) {\n        }",
            )),
        ),
        (
            "in a finally",
            io(body(
                "try {\n            k.hashCode();\n        } catch (Exception e) {\n        } finally {\n            k.run();\n        }",
            )),
        ),
        (
            "catch of RuntimeException",
            io(body(
                "try {\n            k.run();\n        } catch (RuntimeException e) {\n        }",
            )),
        ),
        (
            "throws of an unchecked exception",
            io(replaced(B, "(K k)", "(K k) throws IllegalStateException")),
        ),
        (
            "allowed annotation and supertype",
            io(replaced(
                &replaced(B, "class B", "class B implements java.io.Serializable"),
                "    void b",
                "    @Deprecated\n    void b",
            )),
        ),
        (
            "two calls",
            io(replaced(B, "    }\n", "    }\n\n    void c(K k) {\n        k.run();\n    }\n")),
        ),
    ] {
        assert_found(name, &files, &[("p/B.java", "`IOException`")]);
    }
    let with_import = |import: &str, name: &str| {
        let base = replaced(
            K,
            "package p;\n",
            &format!("package p;\n\nimport {import};\n"),
        );
        let throws = replaced(&base, "run()", &format!("run() throws {name}"));
        vec![edits("p/K.java", &base, &throws), calls("p/B.java", "", B)]
    };
    let interface = "package p;\n\npublic interface K {\n    void run();\n}\n";
    let subclass = body(
        "try {\n            k.run();\n        } catch (java.io.FileNotFoundException e) {\n        }",
    );
    for (name, files, exceptions) in [
        (
            "import",
            with_import("java.io.IOException", "IOException"),
            "`IOException`",
        ),
        (
            "glob import",
            with_import("java.sql.*", "SQLException"),
            "`SQLException`",
        ),
        (
            "java.lang",
            case("InterruptedException", B),
            "`InterruptedException`",
        ),
        (
            "project exception",
            with("MyException", B, vec![same("p/MyException.java", project)]),
            "`MyException`",
        ),
        (
            "new project exception",
            with(
                "MyException",
                B,
                vec![edits("p/MyException.java", "", project)],
            ),
            "`MyException`",
        ),
        ("catch of a subclass", case(IO, &subclass), "`IOException`"),
        (
            "two exceptions",
            case("java.sql.SQLException, java.io.IOException", B),
            "`IOException`, `SQLException`",
        ),
        (
            "one of two caught",
            case(
                "java.sql.SQLException, java.io.IOException",
                &subclass.replace("FileNotFound", "IO"),
            ),
            "`SQLException`",
        ),
        (
            "widened",
            vec![
                edits("p/K.java", &throwing(IO), &throwing("Exception")),
                calls(
                    "p/B.java",
                    "",
                    &replaced(B, "(K k)", "(K k) throws java.io.IOException"),
                ),
            ],
            "`Exception`",
        ),
        (
            "interface",
            vec![
                edits(
                    "p/K.java",
                    interface,
                    &replaced(interface, "run()", "run() throws java.io.IOException"),
                ),
                calls("p/B.java", "", B),
            ],
            "`IOException`",
        ),
        (
            "generic class with an argument",
            {
                let k = replaced(&replaced(K, "class K", "class K<T>"), "run()", "run(T x)");
                let throws = replaced(&k, "run(T x)", "run(T x) throws java.io.IOException");
                let b = replaced(&replaced(B, "K k", "K<String> k"), "run()", "run(\"a\")");
                vec![edits("p/K.java", &k, &throws), calls("p/B.java", "", &b)]
            },
            "`IOException`",
        ),
        (
            "a call added to an old method",
            vec![
                edits("p/K.java", K, &throwing(IO)),
                calls(
                    "p/B.java",
                    &body("k.hashCode();"),
                    &body("k.hashCode();\n        k.run();"),
                ),
            ],
            "`IOException`",
        ),
    ] {
        assert_found(name, &files, &[("p/B.java", exceptions)]);
    }
    let imports = replaced(B, "package p;", "package q;\n\nimport p.K;");
    assert_found(
        "another package",
        &[
            edits("p/K.java", K, &throwing(IO)),
            calls("q/B.java", "", &imports),
        ],
        &[("q/B.java", "`IOException`")],
    );
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class K {\n    void run() {\n    }\n}\n\nclass P {\n}\n";
    let f = File {
        path: "X.java",
        base: one.into(),
        throws: replaced(one, "run()", "run() throws java.io.IOException"),
        calls: format!("{one}\nclass B {{\n    void b(K k) {{\n        k.run();\n    }}\n}}\n"),
    };
    let text = merged("one file", &f);
    for side in SIDES {
        let (ours, theirs) = sides(&f, side);
        assert_eq!(
            check(java(), &f.base, ours, theirs, &text),
            [finding(None, side, "`IOException`")]
        );
    }
}

#[test]
fn an_unchecked_or_unknown_exception_is_not_reported() {
    let class = |parent: &str| {
        let text = format!("package p;\n\npublic class MyException extends {parent} {{\n}}\n");
        with("MyException", B, vec![same("p/MyException.java", &text)])
    };
    let parameter = {
        let k = replaced(K, "class K", "class K<E extends Exception>");
        let throws = replaced(&k, "run()", "run() throws E");
        let b = replaced(B, "K k", "K<Exception> k");
        vec![edits("p/K.java", &k, &throws), calls("p/B.java", "", &b)]
    };
    no_finding(vec![
        ("RuntimeException", case("RuntimeException", B)),
        ("Error", case("Error", B)),
        ("known subclass", case("IllegalArgumentException", B)),
        ("known deep subclass", case("NumberFormatException", B)),
        ("known Error", case("java.lang.OutOfMemoryError", B)),
        ("qualified", case("java.io.UncheckedIOException", B)),
        ("project class", class("IllegalStateException")),
        ("project Error", class("Error")),
        ("unknown", case("SomeException", B)),
        ("unknown qualified", case("org.x.IOException", B)),
        ("JDK name without its import", case("IOException", B)),
        (
            "project class with an unknown parent",
            class("SomeException"),
        ),
        ("cycle", class("MyException")),
        ("type parameter", parameter),
    ]);
    let other = replaced(
        K,
        "package p;\n",
        "package p;\n\nimport org.x.IOException;\n",
    );
    let throws = replaced(&other, "run()", "run() throws IOException");
    no_finding(vec![(
        "JDK name of another package",
        vec![edits("p/K.java", &other, &throws), calls("p/B.java", "", B)],
    )]);
}

#[test]
fn a_handled_call_is_not_reported() {
    let caught = |types: &str| {
        case(
            IO,
            &body(&format!(
                "try {{\n            k.run();\n        }} catch ({types} e) {{\n        }}"
            )),
        )
    };
    let declared = |types: &str| case(IO, &replaced(B, "(K k)", &format!("(K k) throws {types}")));
    no_finding(vec![
        ("catch", caught(IO)),
        ("catch of Exception", caught("Exception")),
        ("catch of Throwable", caught("final Throwable")),
        ("multi-catch", caught("IllegalStateException | java.io.IOException")),
        ("throws", declared(IO)),
        ("throws Exception", declared("Exception")),
        ("throws Throwable", declared("IllegalStateException, Throwable")),
        (
            "outer catch",
            case(
                IO,
                &body("try {\n            try {\n                k.run();\n            } finally {\n                k.hashCode();\n            }\n        } catch (Exception e) {\n        }"),
            ),
        ),
        (
            "resource",
            case(
                IO,
                &body("try (java.io.StringReader r = new java.io.StringReader(\"\" + k.run())) {\n        } catch (Exception e) {\n        }"),
            ),
        ),
        (
            "catch of a project parent",
            with(
                "MyException",
                &body("try {\n            k.run();\n        } catch (Parent e) {\n        }"),
                vec![
                    same("p/Parent.java", "package p;\n\npublic class Parent extends Exception {\n}\n"),
                    same("p/MyException.java", "package p;\n\npublic class MyException extends Parent {\n}\n"),
                ],
            ),
        ),
        (
            "narrowed",
            vec![
                edits("p/K.java", &throwing("Exception"), &throwing(IO)),
                calls("p/B.java", "", &replaced(B, "(K k)", "(K k) throws Exception")),
            ],
        ),
    ]);
}

#[test]
fn an_overload_is_not_reported() {
    let int = "    public void run(int x) {\n    }\n";
    let two = replaced(
        K,
        "    public void run()",
        &format!("{int}\n    public void run()"),
    );
    let spaced = replaced(K, "    }\n", "    }\n\n    int a;\n    int b;\n");
    let param = |k: &str| {
        let k = replaced(k, "run()", "run(String x)");
        let throws = replaced(
            &k,
            "run(String x)",
            "run(String x) throws java.io.IOException",
        );
        let b = replaced(B, "run()", "run(null)");
        vec![edits("p/K.java", &k, &throws), calls("p/B.java", "", &b)]
    };
    let object = |k: &str| replaced(k, "run()", "equals(K x)");
    let varargs = |k: &str| replaced(k, "run()", "run(int... x)");
    no_finding(vec![
        (
            "overload",
            vec![
                edits(
                    "p/K.java",
                    &two,
                    &replaced(&two, "run()", "run() throws java.io.IOException"),
                ),
                calls("p/B.java", "", B),
            ],
        ),
        (
            "overload the other side adds",
            vec![
                File {
                    calls: replaced(&spaced, "    int b;\n", &format!("    int b;\n\n{int}")),
                    ..edits(
                        "p/K.java",
                        &spaced,
                        &replaced(&spaced, "run()", "run() throws java.io.IOException"),
                    )
                },
                calls("p/B.java", "", B),
            ],
        ),
        (
            "inherited overload",
            param(&replaced(K, "class K", "class K extends Base")),
        ),
        (
            "Lombok's overload",
            param(&replaced(
                K,
                "class K {\n",
                "class K {\n    @lombok.experimental.Delegate\n    Base base;\n\n",
            )),
        ),
        (
            "Object's overload",
            vec![
                edits(
                    "p/K.java",
                    &object(K),
                    &object(K).replace("K x)", "K x) throws java.io.IOException"),
                ),
                calls("p/B.java", "", &replaced(B, "run()", "equals(\"\")")),
            ],
        ),
        (
            "varargs",
            vec![
                edits(
                    "p/K.java",
                    &varargs(K),
                    &varargs(K).replace("x)", "x) throws java.io.IOException"),
                ),
                calls("p/B.java", "", &replaced(B, "run()", "run(1)")),
            ],
        ),
        (
            "other argument count",
            case(IO, &replaced(B, "run()", "run(1)")),
        ),
    ]);
}

#[test]
fn an_unclear_receiver_is_not_reported() {
    let io = |b: String| case(IO, &b);
    no_finding(vec![
        ("var", io(body("var x = k;\n        x.run();"))),
        ("array", io(body("K x[] = {k};\n        x.run();"))),
        ("untyped lambda parameter", io(body("use(x -> x.run());"))),
        ("typed lambda parameter", io(body("use((K x) -> x.run());"))),
        ("other object", io(body("k().run();"))),
        ("super", io(body("super.run();"))),
        ("bare", io(body("run();"))),
        ("no declaration", io(body("x.run();"))),
        ("inherited field", io(replaced(&body("x.run();"), "class B", "class B extends K"))),
        (
            "bound twice",
            io(members(
                "    K k;\n\n    void b(Object o) {\n        if (o instanceof L k) {\n            k.run();\n        }\n    }",
            )),
        ),
        (
            "local of another block",
            io(members(
                "    K k;\n\n    void b() {\n        {\n            L k = null;\n        }\n        k.run();\n    }",
            )),
        ),
        (
            "used before the local",
            io(members(
                "    L k;\n\n    void b() {\n        k.run();\n        K k = null;\n    }",
            )),
        ),
        ("another type", io(replaced(B, "K k", "L k"))),
        ("type parameter", io(replaced(B, "void b", "<K> void b"))),
        ("qualified type", io(replaced(B, "K k", "q.K k"))),
        (
            "import of another K",
            io(replaced(B, "package p;", "package p;\n\nimport q.K;")),
        ),
        ("another package without an import", io(replaced(B, "package p;", "package q;"))),
        (
            "two types of the name",
            io(format!("{}\nclass C {{\n    static class K {{\n    }}\n}}\n", B)),
        ),
        (
            "caller with a supertype not seen",
            io(replaced(B, "class B", "class B extends Base")),
        ),
        (
            "caller with an interface not seen, of a class around it",
            io("package p;\n\npublic class B implements Base {\n    static class C {\n        void c(K k) {\n            k.run();\n        }\n    }\n}\n".into()),
        ),
    ]);
    no_finding(vec![(
        "another source tree",
        vec![
            edits("a/p/K.java", K, &throwing(IO)),
            calls("b/p/B.java", "", B),
        ],
    )]);
}

#[test]
fn a_call_that_may_be_handled_is_not_reported() {
    let io = |b: String| case(IO, &b);
    let around = |tail: &str| {
        io(body(&format!(
            "try {{\n            k.run();\n        }} {tail}"
        )))
    };
    no_finding(vec![
        ("lambda", io(body("use(() -> k.run());"))),
        ("lambda block", io(body("use(() -> {\n            k.run();\n        });"))),
        (
            "anonymous class",
            io(body("use(new Object() {\n            void c() {\n                k.run();\n            }\n        });")),
        ),
        (
            "field of an anonymous class",
            io(body("use(new Object() {\n            Object o = k.run();\n        });")),
        ),
        (
            "local class",
            io(body("class C {\n            void c() {\n                k.run();\n            }\n        }")),
        ),
        (
            "initializers",
            io(members(
                "    static K k = new K();\n    Object o = k.run();\n\n    {\n        k.run();\n    }\n\n    static {\n        k.run();\n    }",
            )),
        ),
        (
            "compact constructor",
            io("package p;\n\npublic record B(K k) {\n    public B {\n        k.run();\n    }\n}\n".into()),
        ),
        (
            "SneakyThrows",
            io(replaced(B, "    void b", "    @lombok.SneakyThrows\n    void b")),
        ),
        ("return in finally", around("finally {\n            return;\n        }")),
        (
            "loop in finally",
            around("finally {\n            while (true) {\n            }\n        }"),
        ),
        ("unknown caught type", around("catch (SomeException e) {\n        }")),
        (
            "unknown declared type",
            io(replaced(B, "(K k)", "(K k) throws SomeException")),
        ),
    ]);
}

/// A file that doesn't parse may declare any of the types.
#[test]
fn a_type_in_a_file_that_does_not_parse_is_not_reported() {
    for (text, found) in [
        ("class K {", false),
        ("class B {", true),
        ("package p; class IOException {", true),
    ] {
        let mut files = case(IO, B);
        files.push(same("p/Broken.java", text));
        let merged: Vec<String> = files.iter().map(|f| merged(text, f)).collect();
        for side in SIDES {
            let got = findings(&files, &merged, side);
            assert_eq!(got.len(), usize::from(found), "{text}: {got:?}");
        }
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let throws = throwing(IO);
    let old_call = File {
        path: "p/B.java",
        base: B.into(),
        throws: B.into(),
        calls: replaced(B, "package p;\n", "package p;\n\n// Edited.\n"),
    };
    let own_call =
        "package p;\n\npublic class C {\n    void c(K k) {\n        k.run();\n    }\n}\n";
    let both = |text: &str| File {
        throws: text.into(),
        ..calls("p/B.java", "", text)
    };
    no_finding(vec![
        ("exception alone", vec![edits("p/K.java", K, &throws)]),
        (
            "call alone",
            vec![same("p/K.java", K), calls("p/B.java", "", B)],
        ),
        (
            "both on one side",
            vec![edits("p/K.java", K, &throws), edits("p/B.java", "", B)],
        ),
        (
            "both on one side, with an edit on the other",
            vec![
                edits("p/K.java", K, &throws),
                edits("p/B.java", "", B),
                calls("p/C.java", "", "package p;\n\nclass C {\n    // run\n}\n"),
            ],
        ),
        (
            "both sides added the exception",
            vec![
                File {
                    calls: throws.clone(),
                    ..edits("p/K.java", K, &throws)
                },
                calls("p/B.java", "", B),
            ],
        ),
        (
            "both sides added the call",
            vec![edits("p/K.java", K, &throws), both(B)],
        ),
        ("old call", vec![edits("p/K.java", K, &throws), old_call]),
        (
            "the thrower has such a call",
            with(IO, B, vec![edits("p/C.java", "", own_call)]),
        ),
        (
            "thrown in base",
            vec![
                edits(
                    "p/K.java",
                    &throws,
                    &throwing("java.io.IOException, IllegalStateException"),
                ),
                calls("p/B.java", "", B),
            ],
        ),
        (
            "the call ignored an old exception",
            vec![
                edits(
                    "p/K.java",
                    &throws,
                    &throwing("java.io.IOException, java.sql.SQLException"),
                ),
                calls("p/B.java", "", B),
            ],
        ),
        (
            "removed exception",
            vec![edits("p/K.java", &throws, K), calls("p/B.java", "", B)],
        ),
    ]);
}

/// The merged text a person resolved, not git's.
#[test]
fn a_resolved_merge_is_not_reported() {
    let files = case(IO, B);
    let handled = replaced(B, "(K k)", "(K k) throws java.io.IOException");
    for merged in [[throwing(IO), handled], [K.to_string(), B.to_string()]] {
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side), [], "{merged:?}");
        }
    }
}

const STATIC_K: &str =
    "package p;\n\npublic class K {\n    public static void run() {\n    }\n}\n";
const EMPTY_U: &str = "package p;\n\npublic class U {\n}\n";

/// `U` with a method that runs `text`.
fn u(text: &str) -> String {
    replaced(
        EMPTY_U,
        "{\n",
        &format!("{{\n    void g() {{\n        {text}\n    }}\n"),
    )
}

/// `k` with the exception on its `run()`.
fn run_throws(k: &str, exception: &str) -> File {
    let throws = replaced(k, "run()", &format!("run() throws {exception}"));
    edits("p/K.java", k, &throws)
}

/// The `run` of `k` gets the exception, and `p/U.java` is new with the text `u`.
fn new_u(k: &str, u: &str) -> Vec<File> {
    vec![run_throws(k, IO), calls("p/U.java", "", u)]
}

/// The two forms: `K` in base, and the call.
const FORMS: [(&str, &str); 2] = [(STATIC_K, "K.run()"), (K, "new K().run()")];

#[test]
fn static_and_new_calls_are_reported_once() {
    for (k, call) in FORMS {
        let files = [
            run_throws(k, IO),
            calls("p/U.java", EMPTY_U, &u(&format!("{call};"))),
        ];
        assert_found(call, &files, &[("p/U.java", "`IOException`")]);
    }
    let generic = replaced(K, "class K", "class K<T>");
    let interface = "package p;\n\npublic interface K {\n    static void run() {\n    }\n}\n";
    let nested = |call: &str| {
        let class = format!("{{\n    static class C {{\n        void c() {{\n            {call};\n        }}\n    }}\n");
        replaced(EMPTY_U, "{\n", &class)
    };
    let beside = replaced(&u("new K().run();"), "g()", "g(L K)");
    for (name, files) in [
        ("diamond", new_u(&generic, &u("new K<>().run();"))),
        ("type argument", new_u(&generic, &u("new K<String>().run();"))),
        ("static method of an interface", new_u(interface, &u("K.run();"))),
        ("static, nested class", new_u(STATIC_K, &nested("K.run()"))),
        ("new, nested class", new_u(K, &nested("new K().run()"))),
        ("new beside a variable K", new_u(K, &beside)),
        ("a variable K of type K", new_u(K, &replaced(&u("K.run();"), "g()", "g(K K)"))),
        (
            "a field K of type K",
            new_u(K, &replaced(&u("K.run();"), "{\n", "{\n    K K;\n\n")),
        ),
        (
            "static method on a new object",
            new_u(STATIC_K, &u("new K().run();")),
        ),
    ] {
        assert_found(name, &files, &[("p/U.java", "`IOException`")]);
    }
    for (k, call) in FORMS {
        let text = replaced(
            &u(&format!("{call};")),
            "package p;",
            "package q;\n\nimport p.K;",
        );
        assert_found(
            call,
            &[run_throws(k, IO), calls("q/U.java", "", &text)],
            &[("q/U.java", "`IOException`")],
        );
    }
}

#[test]
fn a_handled_static_or_new_call_is_not_reported() {
    for (k, call) in FORMS {
        let plain = u(&format!("{call};"));
        let caught = |ty: &str| {
            let text = format!("try {{\n            {call};\n        }} catch ({ty} e) {{\n        }}");
            new_u(k, &u(&text))
        };
        let overload = replaced(k, "    public", "    public static void run(int x) {\n    }\n\n    public");
        no_finding(vec![
            ("catch", caught(IO)),
            ("catch of Exception", caught("Exception")),
            (
                "throws",
                new_u(k, &replaced(&plain, "g()", "g() throws java.io.IOException")),
            ),
            ("lambda", new_u(k, &u(&format!("use(() -> {call});")))),
            (
                "unchecked exception",
                vec![
                    run_throws(k, "IllegalStateException"),
                    calls("p/U.java", "", &plain),
                ],
            ),
            ("overload", new_u(&overload, &plain)),
        ]);
    }
}

/// Each `@` is the name of a variable: `K` hides the class, `J` does not.
#[test]
fn a_variable_named_like_the_class_is_not_reported() {
    let plain = u("K.run();");
    let base = |text: &str| same("p/Base.java", &format!("package p;\n\npublic {text}\n"));
    let extends = |how: &str| replaced(&plain, "class U", &format!("class U {how} Base"));
    let class = "class Base {\n    L @;\n}";
    let constant = "interface Base {\n    L @ = null;\n}";
    let member = "    void g() {\n        K.run();\n    }\n";
    let nested = |head: &str| {
        format!("package p;\n\npublic class U {head}{{\n    L @;\n\n    class C {{\n{member}    }}\n}}\n")
    };
    for (name, text, more) in [
        ("parameter", replaced(&plain, "g()", "g(L @)"), None),
        ("local", u("L @ = null;\n        K.run();"), None),
        ("field", replaced(&plain, "{\n", "{\n    L @;\n\n"), None),
        ("field of a class around it", nested(""), None),
        ("inherited field", extends("extends"), Some(class)),
        ("inherited constant", extends("implements"), Some(constant)),
        (
            "constant",
            format!("package p;\n\npublic interface U {{\n    L @ = null;\n\n    default{}}}\n", &member[3..]),
            None,
        ),
        (
            "enum constant",
            format!("package p;\n\npublic enum U {{\n    A, @;\n\n{member}}}\n"),
            None,
        ),
        (
            "record component",
            format!("package p;\n\npublic record U(L @) {{\n{member}}}\n"),
            None,
        ),
        (
            "last record component",
            format!("package p;\n\npublic record U(int a, L... @) {{\n{member}}}\n"),
            None,
        ),
    ] {
        for (variable, want) in [("J", &[("p/U.java", "`IOException`")][..]), ("K", &[])] {
            let mut files = new_u(STATIC_K, &text.replace('@', variable));
            files.extend(more.map(|m| base(&m.replace('@', variable))));
            assert_found(&format!("{name} {variable}"), &files, want);
        }
    }
    // With `K` in the same file, only the static import is in doubt.
    for (import, want) in [
        ("q.X.J", &[("p/U.java", "`IOException`")][..]),
        ("q.X.K", &[]),
        ("q.X.*", &[]),
    ] {
        let k = replaced(STATIC_K, "public class", "class");
        let k = replaced(&k, "package p;", &format!("package p;\n\nimport static {import};"));
        let base = format!("{k}\nclass P {{\n}}\n");
        let file = File {
            path: "p/U.java",
            throws: replaced(&base, "run()", "run() throws java.io.IOException"),
            calls: format!("{base}\nclass U {{\n{member}}}\n"),
            base,
        };
        assert_found(import, &[file], want);
    }
    no_finding(vec![("this.K", new_u(STATIC_K, &u("this.K.run();")))]);
}

#[test]
fn an_unclear_static_or_new_call_is_not_reported() {
    let abstract_k = replaced(K, "class K", "abstract class K");
    let interface = "package p;\n\npublic interface K {\n    void run();\n}\n";
    no_finding(vec![
        ("instance method on the type", new_u(K, &u("K.run();"))),
        ("anonymous class", new_u(K, &u("new K() {\n        }.run();"))),
        ("inner class", new_u(K, &u("o.new K().run();"))),
        ("abstract class", new_u(&abstract_k, &u("new K().run();"))),
        ("interface", new_u(interface, &u("new K().run();"))),
        ("array", new_u(K, &u("new K[0].run();"))),
        ("qualified type", new_u(STATIC_K, &u("q.K.run();"))),
        ("qualified new", new_u(K, &u("new q.K().run();"))),
    ]);
    for (k, call) in FORMS {
        let plain = u(&format!("{call};"));
        no_finding(vec![
            ("type parameter", new_u(k, &replaced(&plain, "void g", "<K> void g"))),
            (
                "import of another K",
                new_u(k, &replaced(&plain, "package p;", "package p;\n\nimport q.K;")),
            ),
            (
                "another package without an import",
                new_u(k, &replaced(&plain, "package p;", "package q;")),
            ),
            (
                "caller with a supertype not seen",
                new_u(k, &replaced(&plain, "class U", "class U extends Base")),
            ),
        ]);
    }
}

#[test]
fn a_static_or_new_break_the_merge_did_not_cause_is_not_reported() {
    for (k, call) in FORMS {
        let plain = u(&format!("{call};"));
        let own = replaced(&plain, "class U", "class C");
        let thrown = run_throws(k, IO).throws;
        let edited = replaced(&plain, "package p;\n", "package p;\n\n// Edited.\n");
        no_finding(vec![
            (
                "exception alone",
                vec![run_throws(k, IO), same("p/U.java", EMPTY_U)],
            ),
            (
                "call alone",
                vec![same("p/K.java", k), calls("p/U.java", EMPTY_U, &plain)],
            ),
            (
                "both on one side",
                vec![
                    run_throws(k, IO),
                    edits("p/U.java", EMPTY_U, &plain),
                    calls("p/D.java", "", "package p;\n\nclass D {\n    // run\n}\n"),
                ],
            ),
            (
                "old call",
                vec![run_throws(k, IO), calls("p/U.java", &plain, &edited)],
            ),
            (
                "the thrower has such a call",
                vec![
                    run_throws(k, IO),
                    calls("p/U.java", EMPTY_U, &plain),
                    edits("p/C.java", "", &own),
                ],
            ),
            (
                "thrown in base",
                vec![
                    edits(
                        "p/K.java",
                        &thrown,
                        &replaced(&thrown, IO, "java.io.IOException, IllegalStateException"),
                    ),
                    calls("p/U.java", EMPTY_U, &plain),
                ],
            ),
        ]);
    }
}
