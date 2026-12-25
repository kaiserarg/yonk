//! A checked exception one side drops from a Java method, and a `catch` of it
//! or an override with `throws` that the other side adds (bead
//! yonk-1lp83.198).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that drops the
/// exception and on the side that adds code that needs it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    drops: String,
    adds: String,
}

/// What a finding says of the exception.
struct Want {
    path: &'static str,
    symbol: &'static str,
    /// The method, as the message names it.
    what: &'static str,
    /// The `throws` entries dropped.
    dropped: &'static str,
    /// What the other side added.
    added: String,
}

const K: &str =
    "package p;\n\npublic class K {\n    public void run() throws java.io.IOException {\n    }\n}\n";
const IO: &str = "java.io.IOException";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that drops the exception changes.
fn drops(path: &'static str, base: &str, drops: &str) -> File {
    File {
        path,
        base: base.into(),
        drops: drops.into(),
        adds: base.into(),
    }
}

/// A file only the other side changes.
fn adds(path: &'static str, base: &str, adds: &str) -> File {
    File {
        path,
        base: base.into(),
        drops: base.into(),
        adds: adds.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    drops(path, text, text)
}

/// `K` with this `throws` on its method.
fn throwing(throws: &str) -> String {
    replaced(K, IO, throws)
}

/// `text` without its `throws java.io.IOException`.
fn without(text: &str) -> String {
    replaced(text, " throws java.io.IOException", "")
}

/// `K.java` loses its `throws`, and `p/B.java` is new with the text `b`.
fn case(k: &str, b: &str) -> Vec<File> {
    vec![drops("p/K.java", k, &without(k)), adds("p/B.java", "", b)]
}

fn with(mut files: Vec<File>, more: Vec<File>) -> Vec<File> {
    files.extend(more);
    files
}

/// A class with a method that has this body.
fn body(text: &str) -> String {
    format!("package p;\n\npublic class B {{\n    void b(K k) {{\n        {text}\n    }}\n}}\n")
}

/// A `try` with this body and one `catch`.
fn trying(text: &str, caught: &str) -> String {
    body(&format!(
        "try {{\n            {text}\n        }} catch ({caught} e) {{\n        }}"
    ))
}

/// A subclass of `K` whose override throws `throws`.
fn sub(throws: &str) -> String {
    format!(
        "package p;\n\npublic class B extends K {{\n    @Override\n    public void run() throws {throws} {{\n    }}\n}}\n"
    )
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
    let text = merge(&f.drops, &f.adds);
    assert_eq!(text, merge(&f.adds, &f.drops), "{name}");
    text
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Every finding, of any kind, when `dropper` drops the exception.
fn findings(files: &[File], merged: &[String], dropper: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match dropper {
                MergeSide::Ours => (&f.drops, &f.adds),
                MergeSide::Theirs => (&f.adds, &f.drops),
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

/// A `catch` of these exceptions, as the message says it.
fn a_catch(of: &str) -> String {
    let it = if of.contains(',') {
        "any of them"
    } else {
        "it"
    };
    format!("a `catch` of {of} around a call of it, and nothing else in the `try` throws {it}")
}

fn an_override(throws: &str) -> String {
    format!("an `@Override` of it that throws {throws}")
}

/// A finding in `p/B.java` for `K.run`.
fn want(dropped: &'static str, added: String) -> Want {
    Want {
        path: "p/B.java",
        symbol: "run",
        what: "`K.run`",
        dropped,
        added,
    }
}

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.drops, &f.adds, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in SIDES {
        let (d, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want: Vec<Finding> = want
            .iter()
            .map(|w| Finding {
                path: Some(w.path.into()),
                kind: FindingKind::BrokenReference,
                symbol: w.symbol.into(),
                side: Some(side),
                message: format!(
                    "{d} dropped {} from the `throws` of {}, but {a} added {}",
                    w.dropped, w.what, w.added
                ),
            })
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} dropped the exception)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// The bead's cases, word for word. `yonk check` exits 2 on every kind but
/// `BothEdited`.
#[test]
fn the_beads_cases_are_reported_once() {
    let a = "class A {\n    static void run() throws java.io.IOException {}\n}\n";
    let b = "class B {\n    void u() {\n        try { A.run(); } catch (java.io.IOException e) { }\n    }\n}\n";
    let files = [
        drops("A.java", a, "class A {\n    static void run() {}\n}\n"),
        adds("B.java", "class B {}\n", b),
    ];
    let texts: Vec<String> = files.iter().map(|f| merged("catch", f)).collect();
    let [ours, theirs] = SIDES.map(|side| findings(&files, &texts, side));
    assert_eq!(ours.len(), 1);
    assert_eq!(ours[0].kind, FindingKind::BrokenReference);
    assert_eq!(ours[0].path.as_deref(), Some("B.java"));
    assert_eq!(
        ours[0].message,
        "ours dropped `IOException` from the `throws` of `A.run`, but theirs added a `catch` of `IOException` around a call of it, and nothing else in the `try` throws it"
    );
    assert_eq!(theirs.len(), 1);
    assert_eq!(
        theirs[0].message,
        "theirs dropped `IOException` from the `throws` of `A.run`, but ours added a `catch` of `IOException` around a call of it, and nothing else in the `try` throws it"
    );

    let a = "class A {\n    void run() throws Exception {}\n}\n";
    let b = "class B {\n    static class S extends A {\n        @Override void run() throws Exception {}\n    }\n}\n";
    let files = [
        drops("A.java", a, "class A {\n    void run() {}\n}\n"),
        adds("B.java", "class B {}\n", b),
    ];
    let texts: Vec<String> = files.iter().map(|f| merged("override", f)).collect();
    let [ours, theirs] = SIDES.map(|side| findings(&files, &texts, side));
    assert_eq!(ours.len(), 1);
    assert_eq!(ours[0].kind, FindingKind::BrokenReference);
    assert_eq!(ours[0].path.as_deref(), Some("B.java"));
    assert_eq!(
        ours[0].message,
        "ours dropped `Exception` from the `throws` of `A.run`, but theirs added an `@Override` of it that throws `Exception`"
    );
    assert_eq!(theirs.len(), 1);
    assert_eq!(
        theirs[0].message,
        "theirs dropped `Exception` from the `throws` of `A.run`, but ours added an `@Override` of it that throws `Exception`"
    );
}

#[test]
fn an_unthrown_catch_is_reported_once() {
    let io = || vec![want("`IOException`", a_catch("`IOException`"))];
    let imported = replaced(
        &trying("k.run();", "IOException"),
        "package p;\n",
        "package p;\n\nimport java.io.IOException;\n",
    );
    let fixed = replaced(K, "public void", "public static void");
    let field = replaced(
        &trying("this.k.run();", IO),
        "    void b(K k)",
        "    K k = new K();\n\n    void b()",
    );
    for (name, files) in [
        ("instance call", case(K, &trying("k.run();", IO))),
        ("static call", case(&fixed, &trying("K.run();", IO))),
        ("field", case(K, &field)),
        ("imported", case(K, &imported)),
        ("two calls", case(K, &trying("k.run();\n            k.run();", IO))),
        ("final", case(K, &trying("k.run();", "final java.io.IOException"))),
        (
            "union",
            case(K, &trying("k.run();", "IllegalStateException | java.io.IOException")),
        ),
        (
            "beside a catch of Exception",
            case(
                K,
                &body("try {\n            k.run();\n        } catch (java.io.IOException e) {\n        } catch (Exception e) {\n        }"),
            ),
        ),
        (
            "with a finally, and calls outside the body",
            case(
                K,
                &body("k.hashCode();\n        try {\n            k.run();\n        } catch (java.io.IOException e) {\n            k.hashCode();\n        } finally {\n            k.hashCode();\n        }"),
            ),
        ),
        (
            "the try around an old call",
            vec![
                drops("p/K.java", K, &without(K)),
                adds(
                    "p/B.java",
                    &replaced(&body("k.run();"), "(K k)", "(K k) throws java.io.IOException"),
                    &replaced(&trying("k.run();", IO), "(K k)", "(K k) throws java.io.IOException"),
                ),
            ],
        ),
    ] {
        assert_found(name, &files, &io());
    }

    // The constructor.
    let made = replaced(K, "public void run()", "public K()");
    let constructor = Want {
        symbol: "K",
        what: "the constructor of `K`",
        ..want("`IOException`", a_catch("`IOException`"))
    };
    assert_found(
        "constructor",
        &case(&made, &trying("new K();", IO)),
        &[constructor],
    );

    let from = |throws: &str, left: &str, b: &str| {
        let k = throwing(throws);
        let new = if left.is_empty() {
            replaced(&k, &format!(" throws {throws}"), "")
        } else {
            throwing(left)
        };
        vec![drops("p/K.java", &k, &new), adds("p/B.java", "", b)]
    };
    let sql = "java.sql.SQLException";
    let two = "java.io.IOException, java.sql.SQLException";
    for (name, files, want) in [
        (
            "a subclass of what was dropped",
            from(
                "Exception",
                "",
                &replaced(&trying("k.run();", IO), "(K k)", "(K k) throws Exception"),
            ),
            want("`Exception`", a_catch("`IOException`")),
        ),
        (
            "a parent of what was dropped",
            from("java.io.FileNotFoundException", "", &trying("k.run();", IO)),
            want("`FileNotFoundException`", a_catch("`IOException`")),
        ),
        (
            "one of two dropped",
            from(two, sql, &trying("k.run();", &format!("{IO} | {sql}"))),
            want("`IOException`", a_catch("`IOException`")),
        ),
        (
            "both dropped",
            from(two, "", &trying("k.run();", &format!("{IO} | {sql}"))),
            want(
                "`IOException`, `SQLException`",
                a_catch("`IOException`, `SQLException`"),
            ),
        ),
        (
            "an unchecked one is left",
            from(IO, "IllegalStateException", &trying("k.run();", IO)),
            want("`IOException`", a_catch("`IOException`")),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

/// One exception for another: the call ignores the new one, and the `catch`
/// needs the old one. Both are errors.
#[test]
fn a_replaced_exception_is_reported_for_both() {
    let files = [
        drops("p/K.java", K, &throwing("java.sql.SQLException")),
        adds("p/B.java", "", &trying("k.run();", IO)),
    ];
    let texts: Vec<String> = files.iter().map(|f| merged("replaced", f)).collect();
    for side in SIDES {
        let got = findings(&files, &texts, side);
        let messages: Vec<&str> = got.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(
            messages[0].contains("dropped `IOException`"),
            "{messages:?}"
        );
        assert!(
            messages[1].contains("made `K.run` throw `SQLException`"),
            "{messages:?}"
        );
    }
}

#[test]
fn an_override_that_throws_is_reported_once() {
    let io = || vec![want("`IOException`", an_override("`IOException`"))];
    let interface =
        "package p;\n\npublic interface K {\n    void run() throws java.io.IOException;\n}\n";
    let middle = "package p;\n\npublic class M extends K {\n}\n";
    let nested = "package p;\n\npublic class B {\n    static class S extends K {\n        @Override\n        public void run() throws java.io.IOException {\n        }\n    }\n}\n";
    for (name, files) in [
        ("subclass", case(K, &sub(IO))),
        ("nested", case(K, nested)),
        (
            "interface",
            case(interface, &replaced(&sub(IO), "extends", "implements")),
        ),
        (
            "indirect subclass",
            with(
                case(K, &replaced(&sub(IO), "extends K", "extends M")),
                vec![same("p/M.java", middle)],
            ),
        ),
        (
            "Serializable and Cloneable",
            case(
                K,
                &replaced(
                    &sub(IO),
                    "extends K",
                    "extends K implements java.io.Serializable, Cloneable",
                ),
            ),
        ),
        (
            "an interface without the method",
            with(
                case(
                    K,
                    &replaced(&sub(IO), "extends K", "extends K implements I"),
                ),
                vec![same(
                    "p/I.java",
                    "package p;\n\npublic interface I {\n    void go();\n}\n",
                )],
            )
            .into_iter()
            .map(|mut f| {
                // It has to implement `go`.
                f.adds = f.adds.replace(
                    "    @Override\n",
                    "    public void go() {\n    }\n\n    @Override\n",
                );
                f
            })
            .collect(),
        ),
    ] {
        assert_found(name, &files, &io());
    }
    let wide = throwing("Exception");
    for (name, throws, needed) in [
        ("Exception", "Exception", "`Exception`"),
        ("a subclass of what was dropped", IO, "`IOException`"),
    ] {
        let files = [
            drops("p/K.java", &wide, &replaced(&wide, " throws Exception", "")),
            adds("p/B.java", "", &sub(throws)),
        ];
        assert_found(name, &files, &[want("`Exception`", an_override(needed))]);
    }
    let files = [
        drops("p/K.java", &wide, K),
        adds("p/B.java", "", &sub("Exception")),
    ];
    assert_found(
        "narrowed below the override",
        &files,
        &[want("`Exception`", an_override("`Exception`"))],
    );
}

#[test]
fn a_catch_java_allows_is_not_reported() {
    let k = "k.run();";
    let left = |throws: &str, b: &str| {
        vec![
            drops("p/K.java", K, &throwing(throws)),
            adds("p/B.java", "", b),
        ]
    };
    let mine = |parent: &str| {
        let text = format!("package p;\n\npublic class Mine extends {parent} {{\n}}\n");
        with(
            case(K, &trying(k, "Mine")),
            vec![same("p/Mine.java", &text)],
        )
    };
    let two = throwing("java.io.IOException, SomeException");
    no_finding(vec![
        ("Exception", case(K, &trying(k, "Exception"))),
        ("Throwable", case(K, &trying(k, "Throwable"))),
        ("unchecked", case(K, &trying(k, "IllegalStateException"))),
        ("Error", case(K, &trying(k, "java.lang.OutOfMemoryError"))),
        ("unchecked of the project", mine("RuntimeException")),
        ("unknown", case(K, &trying(k, "SomeException"))),
        ("unknown parent", mine("SomeException")),
        (
            "narrowed to a subclass",
            left("java.io.FileNotFoundException", &trying(k, IO)),
        ),
        (
            "written in another way",
            vec![
                drops(
                    "p/K.java",
                    &replaced(K, "package p;\n", "package p;\n\nimport java.io.*;\n"),
                    &replaced(
                        &throwing("IOException"),
                        "package p;\n",
                        "package p;\n\nimport java.io.*;\n",
                    ),
                ),
                adds("p/B.java", "", &trying(k, IO)),
            ],
        ),
        (
            "an unknown exception is left",
            vec![
                drops("p/K.java", &two, &throwing("SomeException")),
                adds(
                    "p/B.java",
                    "",
                    &replaced(&trying(k, IO), "(K k)", "(K k) throws Exception"),
                ),
            ],
        ),
    ]);
    // Only the call, which now throws more, may be reported.
    let files = left(
        "Exception",
        &replaced(&trying(k, IO), "(K k)", "(K k) throws Exception"),
    );
    assert_found("replaced by a parent", &files, &[]);
}

/// Something else in the `try` may throw it.
#[test]
fn a_try_with_anything_else_is_not_reported() {
    for (name, text) in [
        ("another call", "k.run();\n            other();"),
        ("another call before", "other();\n            k.run();"),
        ("a new", "k.run();\n            new Other();"),
        ("a new receiver", "new K().run();"),
        ("a throw", "k.run();\n            throw e0;"),
        ("a call in an argument", "k.run(other());"),
        ("a call around it", "other(k.run());"),
        (
            "a nested try",
            "k.run();\n            try {\n                int i = 0;\n            } finally {\n            }",
        ),
        (
            "in a nested try",
            "try {\n                k.run();\n            } finally {\n            }",
        ),
        (
            "a nested try with a resource",
            "k.run();\n            try (r) {\n            }",
        ),
        ("a lambda", "k.run();\n            Runnable r = () -> {\n            };"),
        ("in a lambda", "Runnable r = () -> k.run();"),
        ("a method reference", "k.run();\n            Runnable r = this::other;"),
        (
            "a local class",
            "k.run();\n            class C {\n            }",
        ),
    ] {
        let k = if name == "a call in an argument" {
            replaced(K, "run()", "run(int i)")
        } else {
            K.to_string()
        };
        assert_found(name, &case(&k, &trying(text, IO)), &[]);
    }
    no_finding(vec![
        (
            "a resource",
            case(
                K,
                &body("try (AutoCloseable c = null) {\n            k.run();\n        } catch (java.io.IOException e) {\n        }"),
            ),
        ),
        (
            "a call in the catch",
            case(
                K,
                &body("try {\n            other();\n        } catch (java.io.IOException e) {\n            k.run();\n        }"),
            ),
        ),
        (
            "an overload",
            case(
                &replaced(K, "    }\n", "    }\n\n    public void run(int i) {\n    }\n"),
                &trying("k.run();", IO),
            ),
        ),
        (
            "another receiver",
            case(K, &replaced(&trying("k.run();", IO), "K k", "L k")),
        ),
    ]);
}

/// Files without a package see each other in one directory only.
#[test]
fn the_unnamed_package_is_one_directory() {
    let bare = |text: &str| replaced(text, "package p;\n\n", "");
    for (form, text, added) in [
        ("catch", trying("k.run();", IO), a_catch("`IOException`")),
        ("override", sub(IO), an_override("`IOException`")),
    ] {
        let k = bare(K);
        let files = |b: &str| vec![drops("p/K.java", &k, &without(&k)), adds("p/B.java", "", b)];
        let found = [want("`IOException`", added)];
        assert_found(form, &files(&bare(&text)), &found);
        let imported = format!("import q.K;\n\n{}", bare(&text));
        let mut elsewhere = files(&bare(&text));
        elsewhere[1].path = "q/B.java";
        no_finding(vec![
            ("a package and none", files(&text)),
            ("an import of another K", files(&imported)),
            ("another directory", elsewhere),
        ]);
    }
}

#[test]
fn an_unclear_override_is_not_reported() {
    let declares = "package p;\n\npublic interface I {\n    void run() throws Exception;\n}\n";
    let head = |to: &str| replaced(&sub(IO), "extends K", to);
    let overload = replaced(
        K,
        "    }\n",
        "    }\n\n    public void run(int i) {\n    }\n",
    );
    let annotation = "package p;\n\npublic @interface Override {\n}\n";
    let wide = throwing("Exception");
    let fixed = replaced(K, "public void", "public static void");
    no_finding(vec![
        (
            "two types declare it",
            with(
                case(K, &head("extends K implements I")),
                vec![same("p/I.java", declares)],
            ),
        ),
        (
            "two types declare the name",
            with(
                case(K, &head("extends K implements I")),
                vec![same("p/I.java", &replaced(declares, "run()", "run(int i)"))],
            ),
        ),
        (
            "a supertype not shown",
            case(K, &head("extends K implements Unknown")),
        ),
        ("Runnable", case(K, &head("extends K implements Runnable"))),
        (
            "a supertype of the target not shown",
            case(&replaced(K, "class K", "class K extends Unknown"), &sub(IO)),
        ),
        (
            "no @Override",
            case(K, &replaced(&sub(IO), "    @Override\n", "")),
        ),
        (
            "another annotation called Override",
            with(case(K, &sub(IO)), vec![same("p/Override.java", annotation)]),
        ),
        (
            "still covered",
            vec![
                drops("p/K.java", &wide, K),
                adds("p/B.java", "", &sub("java.io.FileNotFoundException")),
            ],
        ),
        ("unchecked", case(K, &sub("IllegalStateException"))),
        ("unknown", case(K, &sub("SomeException"))),
        ("no throws", case(K, &without(&sub(IO)))),
        ("an overload in the target", case(&overload, &sub(IO))),
        ("static", case(&fixed, &sub(IO))),
        (
            "clone",
            case(
                &replaced(K, "void run()", "Object clone()"),
                &replaced(&sub(IO), "void run()", "Object clone()"),
            ),
        ),
        (
            "an anonymous class",
            case(
                K,
                &body("Object o = new K() {\n            @Override\n            public void run() throws java.io.IOException {\n            }\n        };"),
            ),
        ),
        ("not a subclass", case(K, &head(""))),
    ]);
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let less = without(K);
    for (form, text) in [("catch", trying("k.run();", IO)), ("override", sub(IO))] {
        let edited = replaced(&text, "package p;\n", "package p;\n\n// Edited.\n");
        let own = replaced(&text, "class B", "class C");
        let unrelated = "package p;\n\nclass D {\n    // run, catch, throws\n}\n";
        for (name, files) in [
            ("the drop alone", vec![drops("p/K.java", K, &less)]),
            (
                "the other alone",
                vec![same("p/K.java", K), adds("p/B.java", "", &text)],
            ),
            (
                "both on one side",
                vec![
                    drops("p/K.java", K, &less),
                    drops("p/B.java", "", &text),
                    adds("p/D.java", "", unrelated),
                ],
            ),
            (
                "both sides dropped it",
                vec![
                    File {
                        adds: less.clone(),
                        ..drops("p/K.java", K, &less)
                    },
                    adds("p/B.java", "", &text),
                ],
            ),
            (
                "in base",
                vec![
                    drops("p/K.java", K, &less),
                    adds("p/B.java", &text, &edited),
                ],
            ),
            (
                "the dropper has its own",
                vec![
                    drops("p/K.java", K, &less),
                    adds("p/B.java", "", &text),
                    drops("p/C.java", "", &own),
                ],
            ),
            (
                "never thrown",
                vec![
                    drops(
                        "p/K.java",
                        &less,
                        &replaced(&less, "{\n    }", "{\n        ;\n    }"),
                    ),
                    adds("p/B.java", "", &text),
                ],
            ),
        ] {
            assert_found(&format!("{form}: {name}"), &files, &[]);
        }
        // A merge someone resolved, which keeps the `throws`.
        let files = case(K, &text);
        for side in SIDES {
            let got = findings(&files, &[K.to_string(), text.clone()], side);
            assert_eq!(got, [], "{form}: resolved");
        }
    }
}
