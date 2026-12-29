//! A pattern variable (`o instanceof T h`) one side adds to a Java method
//! where the other side's local or parameter `h` is in scope: git merges it
//! clean and the result doesn't compile (bead yonk-1lp83.289). Every case runs
//! in both side orders.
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
    static int use(java.util.function.IntUnaryOperator f) { return 0; }
    static int[] some(boolean q) { return null; }
";

/// The local and the pattern most cases add.
const LOCAL: (&str, &str) = ("", "int h = 1;");
const PATTERN: (&str, &str) = ("", "if (o instanceof String h) {}");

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
fn a_pattern_variable_named_like_the_other_sides_local_is_reported() {
    let base = "package p;

class Main {
    static int z(Object o) {
        int a = 1;
        a += 1;
        a += 2;
        a += 3;
        a += 4;
        return a;
    }
}
";
    let local = "package p;

class Main {
    static int z(Object o) {
        String h = \"x\";
        int a = h.length();
        a += 1;
        a += 2;
        a += 3;
        a += 4;
        return a;
    }
}
";
    let pattern = "package p;

class Main {
    static int z(Object o) {
        int a = 1;
        a += 1;
        a += 2;
        a += 3;
        a += 4;
        if (o instanceof Integer h) {
            a += h;
        }
        return a;
    }
}
";
    for (ours, theirs) in [(local, pattern), (pattern, local)] {
        let merged = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        let found = findings(check_merge(&[FileVersions {
            path: "p/Main.java",
            base,
            ours,
            theirs,
            merged: &merged.text,
        }]));
        let [f] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(f.path.as_deref(), Some("p/Main.java"));
        // The kind that makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::DuplicateDefinition);
        assert_eq!(f.symbol, "h");
        assert_eq!(f.side, None);
        assert_eq!(
            f.message,
            "line 11 of the merged file declares `h`, but the `h` of line 5 is still in scope: together the two sides' changes declare it twice, which doesn't compile"
        );
    }
}

/// The merged file has the pattern where the other `h` is in scope.
const CLASHES: [Case; 11] = [
Case {
name: "plain",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "used in the condition",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: LOCAL,
two: ("", "if (o instanceof String h && h.isEmpty()) {}"),
},
Case {
name: "conditional expression",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: LOCAL,
two: ("", "boolean t = o instanceof String h ? true : false;"),
},
Case {
name: "negated",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: LOCAL,
two: ("", "if (!(o instanceof String h)) return;"),
},
Case {
name: "final pattern variable",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: LOCAL,
two: ("", "if (o instanceof final String h) {}"),
},
Case {
name: "final local",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: ("", "final String h = null;"),
two: PATTERN,
},
Case {
name: "type with arguments",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: LOCAL,
two: ("", "if (o instanceof java.util.List<?> h) {}"),
},
Case {
name: "method parameter",
members: "void f(Object o, int {1}) {\na();\nb();\n{2}\n}",
one: ("q", "h"),
two: PATTERN,
},
Case {
name: "nested block",
members: "void f(Object o) {\n{1}\na();\nif (true) {\nb();\n{2}\n}\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "lambda body",
members: "void f(Object o) {\n{1}\na();\nuse(q -> {\nb();\n{2}\nreturn 1;\n});\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "for each and a pattern in its body",
members: "void f(Object o, int[] q) {\nfor (int {1} : q) {\na();\nb();\n{2}\n}\n}",
one: ("g", "h"),
two: PATTERN,
},
];

#[test]
fn a_pattern_variable_whose_name_is_in_scope_is_reported_once() {
    assert_cases(&CLASHES, &["h"]);
}

/// Both sides add an `h` and the merged file compiles.
const FINE: [Case; 8] = [
Case {
name: "block of the local ends first",
members: "void f(Object o) {\nif (true) {\n{1}\na();\n}\nb();\n{2}\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "local after the pattern",
members: "void f(Object o) {\n{1}\na();\nb();\n{2}\n}",
one: PATTERN,
two: LOCAL,
},
Case {
name: "two lambdas",
members: "void f(Object o) {\nuse(q -> {\n{1}\na();\nreturn 1;\n});\nuse(q -> {\nb();\n{2}\nreturn 2;\n});\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "local class",
members: "void f(Object o) {\n{1}\na();\nclass L {\nvoid g() {\nb();\n{2}\n}\n}\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "anonymous class",
members: "void f(Object o) {\n{1}\na();\nnew Object() {\nvoid g() {\nb();\n{2}\n}\n};\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "field",
members: "{1}\nvoid f(Object o) {\na();\nb();\n{2}\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "two methods",
members: "void f(Object o) {\n{1}\na();\n}\nvoid g(Object o) {\nb();\n{2}\n}",
one: LOCAL,
two: PATTERN,
},
Case {
name: "for each and a pattern in its expression",
members: "void f(Object o) {\nfor (int {1}\n: some(\ntrue\n&&\n{2}\n)) {}\n}",
one: ("g", "h"),
two: ("true", "o instanceof String h"),
},
];

#[test]
fn a_pattern_variable_whose_name_is_not_in_scope_is_not_reported() {
    assert_cases(&FINE, &[]);
}

#[test]
fn a_local_and_a_pattern_of_one_side_alone_are_not_reported() {
    let text = |one: &str, two: &str| fill(CLASHES[0].members, one, two);
    let base = text("", "");
    let both = text(LOCAL.1, PATTERN.1);
    assert_merge("other side unchanged", [&base, &both, &base], true, &[]);
    let unrelated = base.replace("static void b() {}", "static void b() { a(); }");
    assert_ne!(unrelated, base);
    assert_merge("unrelated edit", [&base, &both, &unrelated], true, &[]);
}

#[test]
fn a_clash_a_version_already_has_is_not_reported() {
    let cases = [
        Case {
            name: "base",
            members: "void g(Object o) {\nint h = 1;\nif (o instanceof String h) {}\n}\nvoid f(Object o) {\n{1}\na();\nb();\n{2}\n}",
            one: LOCAL,
            two: PATTERN,
        },
        Case {
            name: "one side",
            members: CLASHES[0].members,
            one: ("", "int h = 1;\nif (o instanceof Integer h) {}"),
            two: PATTERN,
        },
    ];
    assert_cases(&cases, &[]);
}
