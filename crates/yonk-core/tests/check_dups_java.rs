//! A local variable both sides add to one method of a Java class, on
//! different lines: git merges it clean and the result doesn't compile (bead
//! yonk-1lp83.175). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

fn java() -> Language {
    Language::from_name("java").unwrap()
}

/// Members of a class `K` with the marks `{1}` and `{2}`. Each side replaces
/// one mark: the pair has its text in base and on that side.
struct Case {
    name: &'static str,
    members: &'static str,
    one: (&'static str, &'static str),
    two: (&'static str, &'static str),
}

/// What the members of a [`Case`] may use.
const HELPERS: &str = "
    static void a() {}
    static void b() {}
    static java.io.StringReader open() { return null; }
    static int use(java.util.function.IntUnaryOperator f) { return 0; }
    static int use2(java.util.function.IntBinaryOperator f) { return 0; }
";

/// The two declarations most cases add.
const ONE: (&str, &str) = ("", "int h = 1;");
const TWO: (&str, &str) = ("", "int h = 2;");

fn fill(members: &str, one: &str, two: &str) -> String {
    let members = members.replace("{1}", one).replace("{2}", two);
    format!("class K {{\n{members}\n{HELPERS}}}\n")
}

/// Everything found but the note that both sides edited one method.
fn findings(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect()
}

/// Merge `ours` and `theirs` as git does it, in both side orders, and look at
/// the names reported. `valid` is whether every version has to parse.
fn assert_merge(name: &str, [base, ours, theirs]: [&str; 3], valid: bool, want: &[&str]) {
    for (ours, theirs) in [(ours, theirs), (theirs, ours)] {
        let merged = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{name}: {}", merged.text);
        let merged = merged.text;
        let parses = [base, ours, theirs, &merged]
            .iter()
            .all(|text| parse_entities(java(), text).is_ok());
        assert_eq!(parses, valid, "{name}\n{merged}");
        let found = findings(check(java(), base, ours, theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{name}: {found:?}\n{merged}");
        assert!(
            found
                .iter()
                .all(|f| f.kind == FindingKind::DuplicateDefinition),
            "{name}: {found:?}"
        );
    }
}

fn assert_cases(cases: &[Case], want: &[&str]) {
    for case in cases {
        let base = fill(case.members, case.one.0, case.two.0);
        let ours = fill(case.members, case.one.1, case.two.0);
        let theirs = fill(case.members, case.one.0, case.two.1);
        assert_merge(case.name, [&base, &ours, &theirs], true, want);
    }
}

#[test]
fn a_local_both_sides_add_to_one_block_is_reported() {
    let base = "public class K {
    int f(int q) {
        int a = 1;
        int b = 2;
        int c = 3;
        int d = 4;
        return a + b + c + d;
    }
}
";
    let one = "public class K {
    int f(int q) {
        int a = 1;
        int h = 1;
        int b = 2 + h;
        int c = 3;
        int d = 4;
        return a + b + c + d;
    }
}
";
    let two = "public class K {
    int f(int q) {
        int a = 1;
        int b = 2;
        int c = 3;
        int h = 2;
        int d = 4 + h;
        return a + b + c + d;
    }
}
";
    for (ours, theirs) in [(one, two), (two, one)] {
        let merged = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        let found = findings(check_merge(&[FileVersions {
            path: "K.java",
            base,
            ours,
            theirs,
            merged: &merged.text,
        }]));
        let [f] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(f.path.as_deref(), Some("K.java"));
        assert_eq!(f.kind, FindingKind::DuplicateDefinition);
        assert_eq!(f.symbol, "h");
        assert_eq!(f.side, None);
        assert_eq!(
            f.message,
            "line 7 of the merged file declares `h`, but the `h` of line 4 is still in scope: together the two sides' changes declare it twice, which doesn't compile"
        );
    }
}

/// The merged file declares `h` while another `h` is in scope.
const CLASHES: [Case; 17] = [
    Case {
        name: "parameter and local",
        members: "void f(int {1}) {\na();\nb();\n{2}\n}",
        one: ("q", "h"),
        two: TWO,
    },
    Case {
        name: "varargs parameter and local",
        members: "void f(int... {1}) {\na();\nb();\n{2}\n}",
        one: ("q", "h"),
        two: TWO,
    },
    Case {
        name: "constructor",
        members: "K(int {1}) {\na();\nb();\n{2}\n}",
        one: ("q", "h"),
        two: TWO,
    },
    Case {
        name: "static initializer",
        members: "static {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "later inner block",
        members: "void f() {\n{1}\na();\nif (true) {\nb();\n{2}\n}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "for",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "for (int h = 0; h < 3; h++) {}"),
    },
    Case {
        name: "for each",
        members: "void f(int[] q) {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "for (int h : q) {}"),
    },
    Case {
        name: "for each and a local of its body",
        members: "void f(int[] q) {\nfor (int {1} : q) {\na();\nb();\n{2}\n}\n}",
        one: ("g", "h"),
        two: TWO,
    },
    Case {
        name: "catch",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "try { a(); } catch (RuntimeException h) {}"),
    },
    Case {
        name: "resource",
        members: "void f() throws Exception {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "try (var h = open()) {}"),
    },
    Case {
        name: "lambda parameter",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "use(h -> 1);"),
    },
    Case {
        name: "lambda parameters without types",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "use2((g, h) -> 1);"),
    },
    Case {
        name: "lambda parameter with a type",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "use((int h) -> 1);"),
    },
    Case {
        name: "local of a lambda's body",
        members: "void f() {\n{1}\na();\nuse(q -> {\nb();\n{2}\nreturn 1;\n});\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "two groups of one switch",
        members: "void f(int q) {\nswitch (q) {\ncase 1:\n{1}\na();\nbreak;\ncase 2:\nb();\n{2}\n}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "second declarator",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "int x = 1, h = 2;"),
    },
    Case {
        name: "the same line in another method of base",
        members: "void g() {\nint h = 1;\n}\nvoid f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ONE,
    },
];

#[test]
fn a_name_declared_while_it_is_in_scope_is_reported_once() {
    assert_cases(&CLASHES, &["h"]);
}

/// Both sides add an `h` and the merged file compiles.
const FINE: [Case; 16] = [
    Case {
        name: "sibling blocks",
        members: "void f() {\nif (true) {\n{1}\na();\n}\nif (true) {\nb();\n{2}\n}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "two for headers",
        members: "void f(int[] q) {\n{1}\na();\nb();\n{2}\n}",
        one: ("", "for (int h = 0; h < 3; h++) {}"),
        two: ("", "for (int h : q) {}"),
    },
    Case {
        name: "two lambdas",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ("", "use(h -> 1);"),
        two: ("", "use(h -> 2);"),
    },
    Case {
        name: "anonymous class",
        members: "void f() {\n{1}\na();\nnew Object() {\nvoid g() {\nb();\n{2}\n}\n};\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "local class",
        members: "void f() {\n{1}\na();\nclass L {\nvoid g(int {2}) {\nb();\n}\n}\n}",
        one: ONE,
        two: ("q", "h"),
    },
    Case {
        name: "local record",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ONE,
        two: ("", "record R(int h) {}"),
    },
    Case {
        name: "field and local",
        members: "{1}\nvoid f() {\na();\nb();\n{2}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "field of an anonymous class",
        members: "void f() {\n{1}\na();\nnew Object() {\nvoid g() {}\n{2}\n};\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "inner block before the outer local",
        members: "void f() {\nif (true) {\n{1}\na();\n}\nb();\n{2}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "two arrow cases",
        members: "void f(int q) {\nswitch (q) {\ncase 1 -> {\n{1}\na();\n}\ncase 2 -> {\nb();\n{2}\n}\n}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "resource and a local of its catch",
        members: "void f() {\ntry (var {1} = open()) {\na();\n} catch (Exception e) {\nb();\n{2}\n}\n}",
        one: ("r", "h"),
        two: TWO,
    },
    Case {
        name: "two methods",
        members: "void f() {\n{1}\na();\n}\nvoid g() {\nb();\n{2}\n}",
        one: ONE,
        two: TWO,
    },
    Case {
        name: "pattern variable out of scope",
        members: "void f(Object q) {\n{1}\na();\nb();\n{2}\n}",
        one: ("", "if (q instanceof String h) {}"),
        two: TWO,
    },
    Case {
        name: "for each and a lambda in its expression",
        members: "void f() {\nfor (int {1}\n: new int[] {\n1,\n2,\n{2}\n}) {}\n}",
        one: ("g", "h"),
        two: ("", "use(h -> 1)"),
    },
    Case {
        name: "yield",
        members: "int h;\nint f(int q) {\nreturn switch (q) {\ncase 1:\n{1}\na();\nyield 1;\ndefault:\nb();\n{2}\nyield 2;\n};\n}",
        one: ("", "if (q > 2) {\nyield h;\n}"),
        two: TWO,
    },
    Case {
        name: "uses and a declaration",
        members: "int h;\nvoid f(int q) {\n{1}\na();\nb();\n{2}\n}",
        one: ("", "h = 1;\nq = h;"),
        two: TWO,
    },
];

#[test]
fn a_name_declared_in_separate_scopes_is_not_reported() {
    assert_cases(&FINE, &[]);
}

/// Java before 22 refuses these, but not for a name declared twice.
#[test]
fn unnamed_variables_are_not_reported() {
    let case = Case {
        name: "unnamed",
        members: "void f() {\n{1}\na();\nb();\n{2}\n}",
        one: ("", "int _ = 1;"),
        two: ("", "int _ = 2;"),
    };
    assert_cases(&[case], &[]);
}

#[test]
fn a_name_a_version_already_repeats_is_not_reported() {
    let cases = [
        Case {
            name: "base",
            members: "void g() {\nint h = 1;\nint h = 2;\n}\nvoid f() {\n{1}\na();\nb();\n{2}\n}",
            one: ONE,
            two: TWO,
        },
        Case {
            name: "one side",
            members: "void f() {\n{1}\na();\nb();\n{2}\n}",
            one: ("", "int h = 1;\nint h = 3;"),
            two: TWO,
        },
    ];
    assert_cases(&cases, &[]);
}

#[test]
fn declarations_of_one_side_alone_are_not_reported() {
    let text = |one: &str, two: &str| fill("void f() {\n{1}\na();\nb();\n{2}\n}", one, two);
    let base = text("", "");
    let both = text("int h = 1;", "int h = 2;");
    assert_merge("other side unchanged", [&base, &both, &base], true, &[]);
    let unrelated = base.replace("static void b() {}", "static void b() { a(); }");
    assert_ne!(unrelated, base);
    assert_merge("unrelated edit", [&base, &both, &unrelated], true, &[]);
    let one = text("int h = 1;", "");
    assert_merge("one declaration", [&base, &one, &unrelated], true, &[]);
}

#[test]
fn a_file_with_a_syntax_error_is_not_reported() {
    let text = |one: &str, two: &str| {
        fill(
            "void g() {\nint = ;\n}\nvoid f() {\n{1}\na();\nb();\n{2}\n}",
            one,
            two,
        )
    };
    let versions = [
        text("", ""),
        text("int h = 1;", ""),
        text("", "int h = 2;"),
    ];
    assert_merge("all", versions.each_ref().map(|v| v.as_str()), false, &[]);
    // Only base has the error: both sides fixed it.
    let [_, ours, theirs] = versions.each_ref().map(|v| v.replace("int = ;", "a();"));
    assert_merge("base", [&versions[0], &ours, &theirs], false, &[]);
}
