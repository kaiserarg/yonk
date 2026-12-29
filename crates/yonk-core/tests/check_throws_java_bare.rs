//! A checked exception one side adds to a Java method or constructor, and a
//! bare call or a `new K(..)` the other side adds that neither catches nor
//! declares it (bead yonk-1lp83.138).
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

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];
const IO: &str = "throws java.io.IOException";

/// The bead's `java-throws-bare`.
const BARE: &str = "package p;

public class K {
    void run() {
    }

    void a() {
        int x = 1;
    }

    void b() {
        int y = 2;
    }
}
";

/// The bead's `java-throws-ctor`.
const K: &str = "package p;\n\npublic class K {\n    public K() {\n    }\n}\n";
const U: &str = "package p;\n\npublic class U {\n}\n";
const NEW: &str =
    "package p;\n\npublic class U {\n    Object g() {\n        return new K();\n    }\n}\n";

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

/// `base`, where `run()` gets the exception and `int y = 2;` becomes `after`.
fn bare_in(base: &str, after: &str) -> Vec<File> {
    vec![File {
        path: "p/K.java",
        base: base.into(),
        throws: replaced(base, "run() {", &format!("run() {IO} {{")),
        calls: replaced(base, "int y = 2;", after),
    }]
}

/// [`BARE`], where `b` gets the statement `text`.
fn bare(text: &str) -> Vec<File> {
    bare_in(BARE, &format!("int y = 2;\n        {text}"))
}

/// [`BARE`] with `member` as a new last member.
fn member(text: &str) -> Vec<File> {
    let after = format!("int y = 2;\n    }}\n\n{text}\n\n    void z() {{");
    bare_in(BARE, &after)
}

/// The constructor of `k` gets the exception; `p/U.java` gets the text `u`.
fn new_in(k: &str, u: &str) -> Vec<File> {
    let head = "K(";
    let at = k.find(head).unwrap_or_else(|| panic!("no {head:?} in\n{k}"));
    let (before, rest) = k.split_at(at);
    let throws = format!("{before}{}", replaced(rest, ") {", &format!(") {IO} {{")));
    vec![edits("p/K.java", k, &throws), calls("p/U.java", U, u)]
}

/// [`NEW`] with this statement in `g`.
fn body(text: &str) -> String {
    replaced(NEW, "return new K();", text)
}

/// [`K`] has the exception, and `g` this statement.
fn new(text: &str) -> Vec<File> {
    new_in(K, &body(text))
}

/// [`K`] has the exception, and `U` these members.
fn new_member(text: &str) -> Vec<File> {
    new_in(K, &format!("package p;\n\npublic class U {{\n{text}\n}}\n"))
}

fn plus(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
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
fn findings(name: &str, files: &[File], thrower: MergeSide) -> Vec<Finding> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.throws, &f.calls, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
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

/// The finding for a bare `run()`, or for a `new K(..)`.
fn finding(path: Option<&str>, thrower: MergeSide, symbol: &str) -> Finding {
    let (t, c) = match thrower {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let (what, call) = match symbol {
        "K" => ("the constructor of `K`", "`new K(..)`"),
        _ => ("`K.run`", "call"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: symbol.into(),
        side: Some(thrower),
        message: format!(
            "{t} made {what} throw `IOException`, but {c} added a {call} that neither catches \
             nor declares it"
        ),
    }
}

/// Each case gives exactly one finding in both side orders.
fn found(path: &str, symbol: &str, cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            let want = [finding(Some(path), side, symbol)];
            assert_eq!(findings(name, &files, side), want, "{name} ({side:?})");
        }
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_cases_are_reported_once() {
    let ctor = new_in(K, NEW);
    for (files, path, symbol, side, message) in [
        (bare("run();"), "p/K.java", "run", MergeSide::Ours, "ours made `K.run` throw `IOException`, but theirs added a call that neither catches nor declares it"),
        (bare("run();"), "p/K.java", "run", MergeSide::Theirs, "theirs made `K.run` throw `IOException`, but ours added a call that neither catches nor declares it"),
        (ctor.clone(), "p/U.java", "K", MergeSide::Ours, "ours made the constructor of `K` throw `IOException`, but theirs added a `new K(..)` that neither catches nor declares it"),
        (ctor, "p/U.java", "K", MergeSide::Theirs, "theirs made the constructor of `K` throw `IOException`, but ours added a `new K(..)` that neither catches nor declares it"),
    ] {
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(symbol, &files, side), [want]);
    }
}

#[test]
fn a_bare_call_is_reported_once() {
    let fixed = replaced(BARE, "void run", "static void run");
    let fixed_caller = replaced(&fixed, "void b", "static void b");
    let interface = "package p;\n\npublic interface K {\n    void run();\n\n    void a();\n\n    default void b() {\n        int y = 2;\n    }\n}\n";
    let extends = replaced(BARE, "class K", "class K extends Base");
    let base = "package p;\n\npublic class Base {\n    void other() {\n    }\n}\n";
    let argument = |text: &str| text.replace("run()", "run(int i)");
    found(
        "p/K.java",
        "run",
        vec![
            ("static, from a static method", bare_in(&fixed_caller, "run();")),
            ("static, from an instance method", bare_in(&fixed, "run();")),
            (
                "static, in the arguments of this(..)",
                bare_in(
                    &replaced(&replaced(&fixed, "void run", "int run"), "run() {", "run() {\n        return 1;"),
                    "int y = 2;\n    }\n\n    K(int i) {\n    }\n\n    K() {\n        this(run());",
                ),
            ),
            ("constructor", member("    K() {\n        run();\n    }")),
            (
                "default method",
                vec![File {
                    path: "p/K.java",
                    base: interface.into(),
                    throws: replaced(interface, "run();", &format!("run() {IO};")),
                    calls: replaced(interface, "int y = 2;", "run();"),
                }],
            ),
            (
                "a supertype the merge shows",
                plus(bare_in(&extends, "run();"), same("p/Base.java", base)),
            ),
            (
                "one argument",
                vec![File {
                    path: "p/K.java",
                    base: argument(BARE),
                    throws: argument(BARE).replace("(int i) {", &format!("(int i) {IO} {{")),
                    calls: replaced(&argument(BARE), "int y = 2;", "run(2);"),
                }],
            ),
            (
                "catch of RuntimeException",
                bare("try {\n            run();\n        } catch (RuntimeException e) {\n        }"),
            ),
            ("two calls", bare("run();\n        run();")),
        ],
    );
}

#[test]
fn a_new_object_is_reported_once() {
    let argument = replaced(K, "K()", "K(int i)");
    let generic = replaced(K, "class K", "class K<T>");
    let unseen = replaced(K, "class K", "class K extends Base");
    let imported = replaced(NEW, "package p;", "package q;\n\nimport p.K;");
    let harmless = replaced(K, "public class", "@Deprecated\npublic class");
    let same_file = "package p;\n\npublic class K {\n    private K() {\n    }\n\n    void a() {\n        int x = 1;\n    }\n\n    static Object b() {\n        return null;\n    }\n}\n";
    found(
        "p/U.java",
        "K",
        vec![
            ("one argument", new_in(&argument, &body("return new K(1);"))),
            ("diamond", new_in(&generic, &body("return new K<>();"))),
            ("method called on it", new("return new K().foo();")),
            ("argument of a call", new("return use(new K());")),
            (
                "catch of RuntimeException",
                new("try {\n            return new K();\n        } catch (RuntimeException e) {\n            return null;\n        }"),
            ),
            ("superclass not shown", new_in(&unseen, NEW)),
            ("another annotation", new_in(&harmless, NEW)),
            (
                "nested class",
                new_member("    static class C {\n        Object c() {\n            return new K();\n        }\n    }"),
            ),
        ],
    );
    let mut files = new_in(K, NEW);
    files.truncate(1);
    files.push(calls("q/U.java", "", &imported));
    found("q/U.java", "K", vec![("import", files)]);
    found(
        "p/K.java",
        "K",
        vec![(
            "private, in its own file",
            vec![File {
                path: "p/K.java",
                base: same_file.into(),
                throws: replaced(same_file, "K() {", &format!("K() {IO} {{")),
                calls: replaced(same_file, "return null;", "return new K();"),
            }],
        )],
    );
}

#[test]
fn several_exceptions_of_a_constructor_are_one_finding() {
    let throws = replaced(
        K,
        "K() {",
        "K() throws java.io.IOException, java.sql.SQLException {",
    );
    let files = [edits("p/K.java", K, &throws), calls("p/U.java", U, NEW)];
    let got = findings("two exceptions", &files, MergeSide::Ours);
    let messages: Vec<&str> = got.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(messages, ["ours made the constructor of `K` throw `IOException`, `SQLException`, but theirs added a `new K(..)` that neither catches nor declares any of them"]);
}

#[test]
fn one_file_without_a_path_is_reported() {
    let new = "class K {\n    K() {\n    }\n\n    void a() {\n    }\n\n    Object b() {\n        return null;\n    }\n}\n";
    let new = File {
        path: "K.java",
        base: new.into(),
        throws: replaced(new, "K() {", &format!("K() {IO} {{")),
        calls: replaced(new, "null", "new K()"),
    };
    let bare = bare("run();").remove(0);
    for (symbol, f) in [("run", bare), ("K", new)] {
        let text = merged(symbol, &f);
        for side in SIDES {
            let (ours, theirs) = sides(&f, side);
            assert_eq!(
                check(java(), &f.base, ours, theirs, &text),
                [finding(None, side, symbol)]
            );
        }
    }
}

/// Places where the exception may be handled elsewhere, or is.
#[test]
fn a_call_that_is_or_may_be_handled_is_not_reported() {
    for (call, statement, members) in [
        ("run()", bare as fn(&str) -> Vec<File>, member as fn(&str) -> Vec<File>),
        ("new K()", new, new_member),
    ] {
        no_finding(vec![
            ("lambda", statement(&format!("use(() -> {call});\n        return;"))),
            (
                "lambda block",
                statement(&format!("use(() -> {{\n            {call};\n        }});")),
            ),
            ("field", members(&format!("    Object o = {call};"))),
            ("initializer", members(&format!("    {{\n        {call};\n    }}"))),
            (
                "static initializer",
                members(&format!("    static {{\n        {call};\n    }}")),
            ),
            (
                "anonymous class",
                statement(&format!(
                    "use(new Object() {{\n            void c() {{\n                {call};\n            }}\n        }});"
                )),
            ),
            (
                "local class",
                statement(&format!(
                    "class C {{\n            void c() {{\n                {call};\n            }}\n        }}"
                )),
            ),
            (
                "caught",
                statement(&format!(
                    "try {{\n            {call};\n        }} catch (java.io.IOException e) {{\n        }}"
                )),
            ),
            (
                "declared",
                members(&format!("    void c() {IO} {{\n        {call};\n    }}")),
            ),
            (
                "SneakyThrows",
                members(&format!(
                    "    @lombok.SneakyThrows\n    void c() {{\n        {call};\n    }}"
                )),
            ),
        ]);
    }
}

/// The side that adds the exception also declares it on the caller.
#[test]
fn a_caller_the_other_side_makes_throw_is_not_reported() {
    let mut in_k = bare("run();");
    in_k[0].throws = replaced(&in_k[0].throws, "b() {", &format!("b() {IO} {{"));
    let u = "package p;\n\npublic class U {\n    Object g() {\n        int x = 1;\n\n        return null;\n    }\n}\n";
    let mut in_u = new(";");
    in_u[1] = File {
        path: "p/U.java",
        base: u.into(),
        throws: replaced(u, "g() {", &format!("g() {IO} {{")),
        calls: replaced(u, "null", "new K()"),
    };
    for (name, files) in [("bare", in_k), ("new", in_u)] {
        for side in SIDES {
            // Both sides edit the caller, which is a note of its own.
            let mut got = findings(name, &files, side);
            got.retain(|f| f.kind != FindingKind::BothEdited);
            assert_eq!(got, [], "{name} ({side:?})");
        }
    }
}

#[test]
fn an_unchecked_exception_is_not_reported() {
    let unchecked = |mut files: Vec<File>| {
        files[0].throws = replaced(&files[0].throws, IO, "throws IllegalStateException");
        files
    };
    no_finding(vec![
        ("bare", unchecked(bare("run();"))),
        ("new", unchecked(new_in(K, NEW))),
    ]);
}

#[test]
fn an_overload_is_not_reported() {
    let run = replaced(BARE, "    void a", "    void run(int i) {\n    }\n\n    void a");
    let varargs = |text: &str| text.replace("run()", "run(int... i)");
    let ctor = replaced(K, "    }\n", "    }\n\n    public K(int i) {\n    }\n");
    let spaced = replaced(K, "    }\n", "    }\n\n    int a;\n    int b;\n");
    let mut added = new_in(&spaced, NEW);
    added[0].calls = replaced(&spaced, "int b;\n", "int b;\n\n    public K(int i) {\n    }\n");
    let k_varargs = replaced(K, "K()", "K(int... i)");
    no_finding(vec![
        ("bare", bare_in(&run, "run();")),
        (
            "bare, added by the other side",
            bare("run();\n    }\n\n    void run(int i) {"),
        ),
        (
            "bare, varargs",
            vec![File {
                path: "p/K.java",
                base: varargs(BARE),
                throws: varargs(BARE).replace("i) {", &format!("i) {IO} {{")),
                calls: replaced(&varargs(BARE), "int y = 2;", "run(1);"),
            }],
        ),
        ("new", new_in(&ctor, NEW)),
        ("new, added by the other side", added),
        ("new, varargs", new_in(&k_varargs, &body("return new K(1);"))),
    ]);
}

#[test]
fn a_bare_call_that_may_mean_another_method_is_not_reported() {
    let extends = replaced(BARE, "class K", "class K extends Base");
    let implements = replaced(BARE, "class K", "class K implements Base");
    let mut elsewhere = bare("run();");
    elsewhere[0].calls = elsewhere[0].base.clone();
    let other = "package p;\n\npublic class U {\n    void g() {\n        run();\n    }\n}\n";
    no_finding(vec![
        ("superclass not shown", bare_in(&extends, "run();")),
        ("interface not shown", bare_in(&implements, "run();")),
        (
            "nested class",
            member("    class C {\n        void c() {\n            run();\n        }\n    }"),
        ),
        ("another class", plus(elsewhere, calls("p/U.java", U, other))),
        // An error before the merge.
        (
            "an instance method from a static one",
            bare_in(&replaced(BARE, "void b", "static void b"), "run();"),
        ),
        (
            "an instance method in the arguments of this(..)",
            member("    K(Object o) {\n    }\n\n    K() {\n        this(run());\n    }"),
        ),
        ("other argument count", bare("run(1);")),
    ]);
}

#[test]
fn a_new_object_that_may_mean_another_constructor_is_not_reported() {
    for annotation in [
        "@Data",
        "@Value",
        "@Builder",
        "@SuperBuilder",
        "@AllArgsConstructor",
        "@RequiredArgsConstructor",
        "@NoArgsConstructor",
        "@StandardException",
        "@lombok.Data",
        "@AllArgsConstructor(access = AccessLevel.PRIVATE)",
    ] {
        let k = replaced(K, "public class", &format!("{annotation}\npublic class"));
        no_finding(vec![(annotation, new_in(&k, NEW))]);
    }
    let abstract_k = replaced(K, "class K", "abstract class K");
    let private = replaced(K, "public K()", "private K()");
    // `void K()` is a method, and the constructor is the default one.
    let method = "package p;\n\npublic class K {\n    public void K() {\n    }\n}\n";
    let method = vec![
        edits(
            "p/K.java",
            method,
            &replaced(method, "K() {", &format!("K() {IO} {{")),
        ),
        calls("p/U.java", U, NEW),
    ];
    no_finding(vec![
        ("abstract", new_in(&abstract_k, NEW)),
        ("class body", new("return new K() {\n        };")),
        ("inner class", new("return o.new K();")),
        ("qualified", new("return new q.K();")),
        ("array", new("return new K[0];")),
        ("other argument count", new("return new K(1);")),
        (
            "import of another K",
            new_in(K, &replaced(NEW, "package p;", "package p;\n\nimport q.K;")),
        ),
        (
            "type parameter",
            new_in(K, &replaced(NEW, "Object g", "<K> Object g")),
        ),
        ("private, from another file", new_in(&private, NEW)),
        ("method named like the class", method),
    ]);
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    // The side of the exception, the side of the call and the base get the
    // texts these pick from (base, exception, call, both).
    type Pick = fn(&[String; 4]) -> [&String; 3];
    let shapes: [(&str, Pick); 5] = [
        ("exception alone", |t| [&t[0], &t[1], &t[0]]),
        ("call alone", |t| [&t[0], &t[0], &t[2]]),
        ("both on one side", |t| [&t[0], &t[3], &t[0]]),
        ("call in base", |t| [&t[2], &t[3], &t[2]]),
        ("thrown in base", |t| [&t[1], &t[1], &t[3]]),
    ];
    let texts = |f: &File| {
        let both = merged("texts", f);
        [f.base.clone(), f.throws.clone(), f.calls.clone(), both]
    };
    let unrelated = "package p;\n\npublic class Z {\n    int z;\n}\n";
    for (what, files) in [("bare", bare("run();")), ("new", new_in(K, NEW))] {
        for (name, pick) in shapes {
            let mut changed: Vec<File> = files
                .iter()
                .map(|f| {
                    let texts = texts(f);
                    let [base, throws, calls] = pick(&texts).map(String::clone);
                    File {
                        path: f.path,
                        base,
                        throws,
                        calls,
                    }
                })
                .collect();
            // Neither side is without a change.
            changed.push(edits("p/Y.java", "", &unrelated.replace('Z', "Y")));
            changed.push(calls("p/Z.java", "", unrelated));
            no_finding(vec![(&format!("{what}: {name}"), changed)]);
        }
    }
    // The side that adds the exception already has a call that ignores it.
    let mut in_k = bare("run();");
    in_k[0].throws = replaced(&in_k[0].throws, "int x = 1;", "run();");
    let old = NEW.replace('U', "V");
    let in_u = plus(new_in(K, NEW), same("p/V.java", &old));
    no_finding(vec![("bare: thrower", in_k), ("new: thrower", in_u)]);
}
