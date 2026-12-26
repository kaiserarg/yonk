//! A write one side adds to a Java local or parameter, and a lambda, anonymous
//! class or local class the other side adds that uses it in the same method, so
//! that it is no longer effectively final (bead yonk-1lp83.334).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `K.java` in base, on the side that adds the write and on the side that adds
/// the use.
struct File {
    base: String,
    writes: String,
    uses: String,
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const LAMBDA: &str = "go(() -> g(n));";
const HEAD: &str = "static void f(int a)";

/// A file whose class has the method `head { .. }` and these other `members`.
/// The method starts with `decl`; `old` and `new` are a line of base and what a
/// side makes of it, first the writing one.
fn method(members: &str, head: &str, decl: &str, write: [&str; 2], uses: [&str; 2]) -> File {
    let text = |write: &str, uses: &str| {
        format!(
            "{members}
    static void go(Runnable r) {{ r.run(); }}
    static void g(Object o) {{ }}

    {head} {{
        {decl}
        g(1);
        {write}
        g(2);

        g(3);
        {uses}
        g(4);
    }}
}}
"
        )
    };
    File {
        base: text(write[0], uses[0]),
        writes: text(write[1], uses[0]),
        uses: text(write[0], uses[1]),
    }
}

/// `f(int a)`, which starts with `decl`, with a new `write` and new `uses`.
fn body(decl: &str, write: &str, uses: &str) -> File {
    method("class K {", HEAD, decl, ["", write], ["", uses])
}

/// The same with `int n = a;`.
fn local(write: &str, uses: &str) -> File {
    body("int n = a;", write, uses)
}

fn java() -> Language {
    Language::from_path(Path::new("K.java")).unwrap()
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: conflicts\n{}", m.text);
        m.text
    };
    let text = merge(&f.writes, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.writes), "{name}");
    text
}

/// Every finding, of any kind, when `writer` adds the write, but for the hint
/// that both sides edited the method, which each case gives.
fn findings(name: &str, f: &File, writer: MergeSide) -> Vec<Finding> {
    let merged = merged(name, f);
    for src in [&f.base, &f.writes, &f.uses, &merged] {
        let parsed = parse_entities(java(), src);
        assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
    }
    let (ours, theirs) = match writer {
        MergeSide::Ours => (&f.writes, &f.uses),
        MergeSide::Theirs => (&f.uses, &f.writes),
    };
    let mut found = check_merge(&[FileVersions {
        path: "K.java",
        base: &f.base,
        ours,
        theirs,
        merged: &merged,
    }]);
    // The merge driver checks one file.
    let mut alone = check(java(), &f.base, ours, theirs, &merged);
    for found in [&mut found, &mut alone] {
        found.retain(|f| f.kind != FindingKind::BothEdited);
    }
    assert_eq!(alone.len(), found.len(), "{name}: {alone:?}");
    found
}

/// The finding for `n` in `method`: what `writer` added, and the lambda or class
/// the other side uses it in.
fn finding(writer: MergeSide, method: &str, write: &str, scope: &str) -> Finding {
    let (w, u) = match writer {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("K.java".into()),
        kind: FindingKind::MissingField,
        symbol: "n".into(),
        side: Some(writer),
        message: format!("{w} added `{write}` in `{method}`, but {u} uses `n` in {scope}, and Java wants it effectively final there"),
    }
}

/// Each case gives exactly one finding in both side orders: the method, the
/// write, and the lambda or class as the message names it.
fn found(cases: Vec<(&str, File, &str, &str, &str)>) {
    for (name, file, method, write, scope) in cases {
        for side in SIDES {
            let want = finding(side, method, write, scope);
            assert_eq!(findings(name, &file, side), [want], "{name} ({side:?})");
        }
    }
}

fn no_finding(cases: Vec<(&str, File)>) {
    for (name, file) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &file, side), [], "{name} ({side:?})");
        }
    }
}

const PLAIN: &str = "a lambda (`() -> g(n)`)";

#[test]
fn the_beads_case_is_reported_once() {
    let text = |write: &str, uses: &str| {
        format!(
            r#"class K {{
    static void go(Runnable r) {{ r.run(); }}

    static int f(int a) {{
        int n = a;
{write}
        System.out.println("start");

        System.out.println("middle");
{uses}
        System.out.println("end");
        return n;
    }}
}}
"#
        )
    };
    let (write, uses) = (
        "        n += 1;\n",
        "        go(() -> System.out.println(n));\n",
    );
    let file = File {
        base: text("", ""),
        writes: text(write, ""),
        uses: text("", uses),
    };
    for (side, message) in [
        (MergeSide::Ours, "ours added `n += 1` in `K.f`, but theirs uses `n` in a lambda (`() -> System.out.println(n)`), and Java wants it effectively final there"),
        (MergeSide::Theirs, "theirs added `n += 1` in `K.f`, but ours uses `n` in a lambda (`() -> System.out.println(n)`), and Java wants it effectively final there"),
    ] {
        let want = Finding {
            path: Some("K.java".into()),
            kind: FindingKind::MissingField,
            symbol: "n".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(message, &file, side), [want]);
    }
}

#[test]
fn every_write_is_reported() {
    let f = "K.f";
    found(vec![
        ("n++", local("n++;", LAMBDA), f, "n++", PLAIN),
        ("--n", local("--n;", LAMBDA), f, "--n", PLAIN),
        ("n = 2", local("n = 2;", LAMBDA), f, "n = 2", PLAIN),
        ("in a call", local("g(n = 2);", LAMBDA), f, "n = 2", PLAIN),
        ("in parentheses", local("(n)++;", LAMBDA), f, "(n)++", PLAIN),
        ("in a branch", local("if (a > 1) { n = 2; }", LAMBDA), f, "n = 2", PLAIN),
        ("two, by the first", local("n = 2; n = 3;", LAMBDA), f, "n = 2", PLAIN),
        (
            "a long one",
            local("n = 1000000000 + 1000000000 + 1000000000 + 1000000000 + 1000000000;", LAMBDA),
            f,
            "n = 1000000000 + 1000000000 + 1000000000 + 1000000000 + 1000...",
            PLAIN,
        ),
        ("declared without a value", body("int n; n = a;", "n += 1;", LAMBDA), f, "n += 1", PLAIN),
        ("assigned twice", body("int n; n = a;", "n = 2;", LAMBDA), f, "n = 2", PLAIN),
    ]);
}

#[test]
fn every_variable_is_reported() {
    let of = |head: &str, uses: &str| method("class K {", head, "", ["", "n++;"], ["", uses]);
    found(vec![
        ("a parameter", of("static void f(int n)", LAMBDA), "K.f", "n++", PLAIN),
        ("a constructor's", of("K(int n)", LAMBDA), "K.K", "n++", PLAIN),
        (
            "a varargs parameter",
            method("class K {", "static void f(int... n)", "", ["", "n = null;"], ["", LAMBDA]),
            "K.f",
            "n = null",
            PLAIN,
        ),
        (
            "a for-each variable",
            method(
                "class K {",
                "static void f(int[] a)",
                "for (int n : a) {",
                ["", "n++;"],
                ["}", &format!("{LAMBDA}\n}}")],
            ),
            "K.f",
            "n++",
            PLAIN,
        ),
        (
            "a local of a case",
            method(
                "class K {",
                HEAD,
                "switch (a) { case 1: int n = a;",
                ["", "n++;"],
                ["}", &format!("{LAMBDA}\n}}")],
            ),
            "K.f",
            "n++",
            PLAIN,
        ),
    ]);
}

#[test]
fn every_lambda_or_class_is_reported() {
    let import = "import java.util.function.Supplier;\nclass K {";
    let supplier = "Supplier<Integer> s = new Supplier<>() { public Integer get() { return n; } };";
    let case = |uses: &str| local("n += 1;", uses);
    let all = vec![
        ("a block", case("go(() -> {\n g(n); });"), "a lambda (`() -> { g(n); }`)"),
        (
            "the outer of two lambdas",
            case("go(() -> go(() -> g(n)));"),
            "a lambda (`() -> go(() -> g(n))`)",
        ),
        (
            "a method reference in a lambda",
            method(
                "class K {",
                "static void f(String a)",
                "String n = a;",
                ["", "n += 1;"],
                ["", "go(() -> g(((java.util.function.Supplier<String>) n::trim).get()));"],
            ),
            "a lambda (`() -> g(((java.util.function.Supplier<String>) n::trim).get(...`)",
        ),
        (
            "a Runnable",
            case("go(new Runnable() { public void run() { g(n); } });"),
            "an anonymous class (`new Runnable() { public void run() { g(n); } }`)",
        ),
        (
            "a Supplier",
            method(import, HEAD, "int n = a;", ["", "n += 1;"], ["", supplier]),
            "an anonymous class (`new Supplier<>() { public Integer get() { return n; } }`)",
        ),
        (
            "a local class",
            case("class L { int m() { return n; } }"),
            "a local class (`class L { int m() { return n; } }`)",
        ),
        (
            "a use added to an old lambda",
            method(
                "class K {",
                HEAD,
                "int n = a;",
                ["", "n += 1;"],
                ["go(() -> {\n        g(5);\n        });", "go(() -> {\n        g(5);\n        g(n);\n        });"],
            ),
            "a lambda (`() -> { g(5); g(n); }`)",
        ),
        (
            "old code put in a lambda",
            method(
                "class K {",
                HEAD,
                "int n = a;",
                ["", "n += 1;"],
                ["g(n);", "go(() -> {\n        g(n);\n        });"],
            ),
            "a lambda (`() -> { g(n); }`)",
        ),
    ];
    let all = all.into_iter();
    found(all.map(|(name, file, scope)| (name, file, "K.f", "n += 1", scope)).collect());
}

#[test]
fn a_local_written_once_before_the_lambda_is_still_effectively_final() {
    no_finding(vec![
        ("one write", body("int n;", "n = a;", "g(5);")),
        (
            "one write moved",
            method("class K {", HEAD, "int n;", ["n = a;", "n = a + 1;"], ["", LAMBDA]),
        ),
        (
            "if and else",
            method(
                "class K {",
                HEAD,
                "int n;",
                ["n = a;", "if (a > 1) { n = 1; } else { n = 2; }"],
                ["", LAMBDA],
            ),
        ),
    ]);
}

#[test]
fn another_variable_of_the_name_is_not_reported() {
    let field = |write: &str, uses: &str| {
        method("class K {\n    static int n;", HEAD, "", ["", write], ["", uses])
    };
    let own = "class L { int n = 1; int m() { return n; } }";
    no_finding(vec![
        ("a field", field("n += 1;", LAMBDA)),
        (
            "this.n is written",
            method("class K {\n    int n;", "void f(int a)", "int n = a;", ["", "this.n += 1;"], ["", LAMBDA]),
        ),
        (
            "this.n is used",
            method("class K {\n    int n;", "void f(int a)", "int n = a;", ["", "n += 1;"], ["", "go(() -> g(this.n));"]),
        ),
        (
            "k.n is used",
            method("class K {\n    int n;", "void f(K k)", "int n = 1;", ["", "n += 1;"], ["", "go(() -> g(k.n));"]),
        ),
        (
            "k.n is written",
            method("class K {\n    int n;", "void f(K k)", "int n = 1;", ["", "k.n += 1;"], ["", LAMBDA]),
        ),
        ("a class's own field", local("n += 1;", own)),
        ("a class's own parameter", local("n += 1;", "class L { int m(int n) { return n; } }")),
        ("a lambda's own local", field("n += 1;", "go(() -> { int n = 1; g(n); });")),
        (
            "a lambda's own parameter",
            field("n += 1;", "java.util.function.IntUnaryOperator o = n -> n + 1;"),
        ),
        ("a method n()", local("n += 1;", "class L { int n() { return 1; } int m() { return n(); } }")),
    ]);
}

#[test]
fn code_broken_before_the_merge_is_not_reported() {
    let decl = "int n = a;";
    no_finding(vec![
        ("written twice in base", body("int n = a; n = 1; n = 2;", "n += 1;", LAMBDA)),
        ("the using side writes", local("n += 1;", "go(() -> g(n)); n = 5;")),
        ("the writing side uses", local("n += 1; go(() -> g(n + 1));", LAMBDA)),
        (
            "a use in base",
            method(
                "class K {",
                HEAD,
                &format!("{decl} {LAMBDA}"),
                ["", "n += 1;"],
                ["", "go(() -> g(n + 1));"],
            ),
        ),
        ("one side only", local("n += 1; go(() -> g(n));", "g(5);")),
        ("a write in the lambda", local("n += 1;", "go(() -> { n++; });")),
    ]);
    let both = method("class K {", HEAD, decl, ["", "n += 1;"], ["", LAMBDA]);
    let broken = merged("both", &both);
    no_finding(vec![(
        "the same code on both sides",
        File {
            base: both.base,
            writes: broken.clone(),
            uses: broken,
        },
    )]);
}

#[test]
fn any_doubt_is_not_reported() {
    let base = "class Base { int n; }\nclass K {";
    let of = |members: &str, uses: &str| {
        method(members, HEAD, "int n = a;", ["", "n += 1;"], ["", uses])
    };
    let run = "public void run() { g(n); }";
    let anonymous = format!("go(new Runnable() {{ {run} }});");
    no_finding(vec![
        ("an anonymous class with a field n", of(base, "new Base() { void m() { g(n); } };")),
        ("a local class with a field n", of(base, "class L extends Base { void m() { g(n); } }")),
        (
            "a local class with an interface",
            of("class K {", &format!("class L implements Runnable {{ {run} }}")),
        ),
        (
            "another Runnable of the file",
            of(
                "abstract class Runnable { int n; void run() { } }\nclass K {",
                "g(new Runnable() { public void run() { g(n); } });",
            ),
        ),
        ("an imported Runnable", of("import p.Runnable;\nclass K {", &anonymous)),
        (
            "a Supplier of the package",
            of("class K {", "g(new Supplier<Integer>() { public Integer get() { return n; } });"),
        ),
        ("a final local", body("final int n = a;", "n += 1;", LAMBDA)),
        ("Lombok's val", body("val n = a;", "n += 1;", LAMBDA)),
        (
            "two of the name",
            body("{ int n = a; g(n); }\nint n = a;", "n += 1;", LAMBDA),
        ),
        (
            "a local of a case without a value",
            method(
                "class K {",
                HEAD,
                "switch (a) { case 1: int n; n = 1;",
                ["", "n = 2;"],
                ["}", &format!("{LAMBDA}\n}}")],
            ),
        ),
    ]);
}

#[test]
fn a_use_that_captures_nothing_is_not_reported() {
    let field = "class K {\n    static int n;";
    no_finding(vec![
        ("outside the lambda", local("n += 1;", "g(n); go(() -> g(1));")),
        ("an argument of new", local("n += 1;", "g(new Object[] { n }); g(new Thread(\"\" + n) { });")),
        (
            "a method reference",
            method(
                "class K {",
                "static void f(String a)",
                "String n = a;",
                ["", "n += \"x\";"],
                ["", "java.util.function.Supplier<String> s = n::trim; go(() -> g(1));"],
            ),
        ),
        (
            "a use outside the block of the local",
            method(field, HEAD, "{ int n = a;", ["}", "n += 1; }"], ["", LAMBDA]),
        ),
        (
            "a write outside the block of the local",
            method(field, HEAD, "n = 1;", ["", "n += 1;"], ["{ int n = a; g(n); }", "{ int n = a; go(() -> g(n)); }"]),
        ),
    ]);
}

#[test]
fn another_method_is_not_reported() {
    let text = |write: &str, uses: &str| {
        format!(
            "class K {{
    static void go(Runnable r) {{ r.run(); }}
    static void f(int n) {{
        go(null);
        {write}
    }}

    static void g(int n) {{
        go(null);
        {uses}
    }}
}}
"
        )
    };
    let uses = "go(() -> System.out.println(n));";
    no_finding(vec![(
        "two methods",
        File {
            base: text("", ""),
            writes: text("n += 1;", ""),
            uses: text("", uses),
        },
    )]);
}
