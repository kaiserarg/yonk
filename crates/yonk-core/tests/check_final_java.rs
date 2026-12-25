//! A Java local, parameter or field one side makes `final` while the other
//! adds an assignment to it: git merges it clean and the result does not
//! compile (bead yonk-dou28). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `make` and `add` are the edits of the two sides: text of `base` and what
/// replaces it.
#[derive(Clone, Copy, Debug)]
struct Case<'a> {
    base: &'a str,
    make: (&'a str, &'a str),
    add: (&'a str, &'a str),
}

/// The bead's own case.
const BEAD: Case = Case {
    base: "package p;

public class K {
    int f(int n) {
        int t = n;
        if (n > 3) {
            n--;
        }

        for (int i = 0; i < 3; i++) {
            n++;
        }

        return t + n;
    }
}
",
    make: ("int t = n;", "final int t = n;"),
    add: ("        }\n\n        return", "        }\n        t += 1;\n        return"),
};

/// A local, with room for other code at `here();`.
const LOCAL: Case = Case {
    base: "class K {
    void f(Object o, int[] xs) {
        int t = g();
        one();
        two();
        here();
        three();
    }
}
",
    make: ("int t = g();", "final int t = g();"),
    add: ("here();", "t = 2;"),
};

/// A field, with room in a constructor, initializers, methods and the class.
const FIELD: Case = Case {
    base: "class K {
    private int t = 0;

    K() {
        inConstructor();
    }

    {
        inInitializer();
    }

    static {
        inStatic();
    }

    void f(Object o, K other) {
        here();
    }

    int inClass;
}
",
    make: ("private int t = 0;", "private final int t = 0;"),
    add: ("here();", "t = 1;"),
};

/// One side order of a case: its texts, and the side that makes the `final`.
struct Versions {
    base: String,
    ours: String,
    theirs: String,
    merged: String,
    maker: MergeSide,
}

fn java() -> Language {
    Language::from_name("java").unwrap()
}

impl Versions {
    fn found(&self) -> Vec<Finding> {
        breaks(check(
            java(),
            &self.base,
            &self.ours,
            &self.theirs,
            &self.merged,
        ))
    }
}

fn edit(base: &str, (from, to): (&str, &str)) -> String {
    assert_eq!(base.matches(from).count(), 1, "{from}\n{base}");
    base.replace(from, to)
}

/// `made` and `added` merged as git does it, in both side orders.
fn merge(base: &str, made: &str, added: &str) -> [Versions; 2] {
    [
        (made, added, MergeSide::Ours),
        (added, made, MergeSide::Theirs),
    ]
    .map(|(ours, theirs, maker)| {
        let merged = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        Versions {
            base: base.to_string(),
            ours: ours.to_string(),
            theirs: theirs.to_string(),
            merged: merged.text,
            maker,
        }
    })
}

fn versions(case: &Case) -> [Versions; 2] {
    let all = merge(
        case.base,
        &edit(case.base, case.make),
        &edit(case.base, case.add),
    );
    for v in &all {
        for text in [&v.base, &v.ours, &v.theirs, &v.merged] {
            // A syntax error would silence the check, and so prove nothing.
            let parsed = parse_entities(java(), text);
            assert!(parsed.is_ok(), "{parsed:?}\n{text}");
        }
    }
    all
}

/// Both sides may edit one method, so that review note is expected.
fn breaks(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect()
}

/// One finding, about `t` and quoting `write`.
fn assert_found(case: &Case, write: &str) {
    for v in versions(case) {
        let (by, other) = match v.maker {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: None,
            kind: FindingKind::MissingField,
            symbol: "t".to_string(),
            side: Some(v.maker),
            message: format!("{by} made `t` final, but {other} added `{write}`"),
        };
        assert_eq!(v.found(), [want], "{}", v.merged);
    }
}

fn assert_silent(case: &Case) {
    for v in versions(case) {
        assert_eq!(v.found(), [], "{}", v.merged);
    }
}

/// [`LOCAL`] with `code` added.
fn local(code: &str) -> Case<'_> {
    Case {
        add: ("here();", code),
        ..LOCAL
    }
}

/// [`FIELD`] with `code` added in place of `at`.
fn field<'a>(at: &'a str, code: &'a str) -> Case<'a> {
    Case {
        add: (at, code),
        ..FIELD
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    assert_found(&BEAD, "t += 1");
}

/// `yonk check` exits 2 on any finding that is not `BothEdited`.
#[test]
fn check_merge_names_the_file() {
    for v in versions(&BEAD) {
        let found = breaks(check_merge(&[FileVersions {
            path: "p/K.java",
            base: &v.base,
            ours: &v.ours,
            theirs: &v.theirs,
            merged: &v.merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("p/K.java"));
        assert_eq!(found[0].kind, FindingKind::MissingField);
    }
}

#[test]
fn every_form_of_write_is_seen() {
    for (code, write) in [
        ("t = 2;", "t = 2"),
        ("t <<= 2;", "t <<= 2"),
        ("t++;", "t++"),
        ("--t;", "--t"),
        ("(t)++;", "(t)++"),
        ("xs[t++] = 1;", "t++"),
        ("if (o == null) {\n            t = 2;\n        }", "t = 2"),
        ("t =\n            1 +\n            2;", "t = 1 + 2"),
        // Two writes, one finding.
        ("t = 1;\n        t = 2;", "t = 1"),
    ] {
        assert_found(&local(code), write);
    }
}

#[test]
fn every_form_of_local_is_seen() {
    let method = |head: &str, body: &str| {
        format!("class K {{\n    void f({head}) {{\n        {body}\n    }}\n}}\n")
    };
    let rest = "one();\n        two();\n        here();\n        three();";
    let list = |head: &str| {
        format!("{head} {{\n            one();\n            two();\n            here();\n            three();\n        }}")
    };
    for (base, from, to) in [
        (method("int t", rest), "int t", "final int t"),
        (
            method("int[] xs", &list("for (int t : xs)")),
            "int t",
            "final int t",
        ),
        (
            method("", &list("for (int t = 0; ; )")),
            "int t",
            "final int t",
        ),
        (
            method("", &format!("int a = 1, t = 2;\n        {rest}")),
            "int a",
            "final int a",
        ),
        (
            method("", &format!("var t = 2;\n        {rest}")),
            "var t",
            "@A final var t",
        ),
        (
            method("", &format!("{};", list("g((int t) ->").replace("three();\n        }", "three();\n        })"))),
            "int t",
            "final int t",
        ),
    ] {
        let case = Case {
            base: &base,
            make: (from, to),
            add: ("here();", "t = 1;"),
        };
        assert_found(&case, "t = 1");
    }
}

#[test]
fn a_field_written_in_a_method_is_seen() {
    for (code, write) in [
        ("t = 1;", "t = 1"),
        ("this.t = 1;", "this.t = 1"),
        ("this.t++;", "this.t++"),
        ("g(() -> t = 1);", "t = 1"),
        // The local hides the field from `t`, not from `this.t`.
        ("int t = 1;\n        this.t = t;", "this.t = t"),
    ] {
        assert_found(&field("here();", code), write);
    }
}

/// It is no blank `final`, so what a constructor may set does not matter.
#[test]
fn a_constructors_parameter_is_seen() {
    let case = Case {
        base: "class K {
    K(int t) {
        one();
        two();
        here();
        three();
    }
}
",
        make: ("int t", "final int t"),
        add: ("here();", "t = 1;"),
    };
    assert_found(&case, "t = 1");
}

#[test]
fn a_local_of_a_switch_group_is_seen() {
    let case = Case {
        base: "class K {
    void f(int n) {
        switch (n) {
            case 1:
                int t = 1;
                one();
                two();
                here();
        }
    }
}
",
        make: ("int t = 1;", "final int t = 1;"),
        add: ("here();", "t = 2;"),
    };
    assert_found(&case, "t = 2");
}

/// A setter added to a field that only the constructor set.
#[test]
fn a_blank_field_with_a_new_setter_is_seen() {
    let case = Case {
        base: "class K {
    private int t;

    K(int t) {
        this.t = t;
    }

    int inClass;
}
",
        make: ("private int t;", "private final int t;"),
        add: (
            "int inClass;",
            "void setT(int t) {\n        this.t = t;\n    }",
        ),
    };
    // The constructor has the same text: it is counted against base.
    assert_found(&case, "this.t = t");
}

#[test]
fn an_enums_field_is_seen() {
    let case = Case {
        base: "enum K {
    A, B;

    private int t = 0;

    void f() {
        here();
    }
}
",
        ..FIELD
    };
    assert_found(&case, "t = 1");
}

#[test]
fn a_write_in_a_constructor_or_initializer_is_silent() {
    for at in ["inConstructor();", "inInitializer();", "inStatic();"] {
        for code in ["t = 1;", "g(() -> t = 1);"] {
            assert_silent(&field(at, code));
        }
    }
    let blank = FIELD.base.replace("int t = 0;", "int t;");
    assert_silent(&Case {
        base: &blank,
        make: ("private int t;", "private final int t;"),
        add: ("inConstructor();", "this.t = 1;"),
    });
}

#[test]
fn an_inner_variable_of_the_name_is_silent() {
    for code in [
        "int t = 1;\n        t = 2;",
        "for (int t = 0; t < 3; t++) {\n            one();\n        }",
        "for (int t : g()) {\n            t = 2;\n        }",
        "g(t -> t = 2);",
        "g((t, u) -> t = 2);",
        "g((int t) -> t = 2);",
        "g((int... t) -> t = null);",
        "if (o instanceof Integer t) {\n            t = 2;\n        }",
        "if (o instanceof P(int t)) {\n            t = 2;\n        }",
        "switch (o) {\n            case Integer t -> t = 2;\n            default -> one();\n        }",
        "try {\n            one();\n        } catch (E t) {\n            t = null;\n        }",
        "try (R t = g()) {\n            t = null;\n        }",
        "val t = 1;\n        t = 2;",
    ] {
        assert_silent(&field("here();", code));
    }
    for code in [
        "void h(int t) {\n        t = 2;\n    }",
        "void h(int... t) {\n        t = null;\n    }",
    ] {
        assert_silent(&field("int inClass;", code));
    }
}

#[test]
fn a_blank_final_local_is_silent() {
    let base = LOCAL.base.replace("int t = g();", "int t;");
    let branches =
        "if (o == null) {\n            t = 1;\n        } else {\n            t = 2;\n        }";
    for code in ["t = 2;", branches] {
        assert_silent(&Case {
            base: &base,
            make: ("int t;", "final int t;"),
            add: ("here();", code),
        });
    }
}

/// These pass the text gate, so the tree has to decide.
#[test]
fn a_write_in_a_comment_or_string_is_silent() {
    for code in ["// t = 1;", "/* t = 1; */", "one(\"t = 1\");"] {
        assert_silent(&local(code));
        assert_silent(&field("here();", code));
    }
}

/// The field of another object of the same class, also without a path.
#[test]
fn a_field_written_through_a_parameter_is_seen() {
    for v in versions(&field("here();", "other.t = 1;")) {
        let (by, other) = match v.maker {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: None,
            kind: FindingKind::MissingField,
            symbol: "t".to_string(),
            side: Some(v.maker),
            message: format!("{by} made `K.t` final, but {other} added `other.t = 1`"),
        };
        assert_eq!(v.found(), [want], "{}", v.merged);
    }
}

#[test]
fn a_change_of_what_it_refers_to_is_silent() {
    for code in [
        "t.x = 1;",
        "t.x++;",
        "t[0] = 1;",
        "K.this.t = 1;",
        "this.t.x = 1;",
        "one(t == 1);",
    ] {
        assert_silent(&field("here();", code));
    }
    for code in ["t.x = 1;", "t[0] = 1;", "this.t = 1;"] {
        assert_silent(&local(code));
    }
}

/// The class may inherit a field `t`, which would hide the outer one.
#[test]
fn a_write_in_a_nested_class_is_silent() {
    let anonymous =
        "new B() {\n            void h() {\n                t = 1;\n            }\n        };";
    assert_silent(&field("here();", anonymous));
    assert_silent(&local(anonymous));
    assert_silent(&field(
        "int inClass;",
        "class N extends B {\n        void h() {\n            t = 1;\n        }\n    }",
    ));
}

/// Never compiled, also without the `final`.
#[test]
fn a_write_in_a_lambda_to_a_local_around_it_is_silent() {
    assert_silent(&local("g(() -> t = 1);"));
}

#[test]
fn a_local_of_the_name_in_another_method_is_silent() {
    let case = Case {
        base: "class K {
    void f() {
        int t = 1;
        one(t);
    }

    void h() {
        int t = 2;
        here();
        one(t);
    }
}
",
        make: ("int t = 1;", "final int t = 1;"),
        add: ("here();", "t = 3;"),
    };
    assert_silent(&case);
}

#[test]
fn a_record_component_is_silent() {
    let case = Case {
        base: "record K(int t) {
    K {
        here();
    }

    void f() {
        int t = 1;
        one(t);
    }
}
",
        make: ("int t = 1;", "final int t = 1;"),
        add: ("here();", "t = 3;"),
    };
    assert_silent(&case);
}

/// It is final without the word, so base allowed no write either.
#[test]
fn an_interface_constant_is_silent() {
    let case = Case {
        base: "interface K {
    int t = 0;

    default void f() {
        here();
    }
}
",
        make: ("int t = 0;", "final int t = 0;"),
        add: ("here();", "t = 1;"),
    };
    assert_silent(&case);
}

#[test]
fn a_syntax_error_is_silent() {
    let broken = LOCAL.base.replace("one();", "one(;");
    let made = edit(&broken, LOCAL.make);
    let added = edit(&broken, LOCAL.add);
    for v in merge(&broken, &made, &added) {
        assert_eq!(v.found(), [], "{}", v.merged);
    }
}

/// One side makes both changes: that is its own bug, not the merge's.
#[test]
fn both_changes_on_one_side_are_silent() {
    for case in [LOCAL, FIELD, BEAD] {
        let both = edit(&edit(case.base, case.make), case.add);
        let unrelated = format!("{}\nclass Z {{\n    int z = 1;\n}}\n", case.base);
        for other in [case.base, &unrelated] {
            for v in merge(case.base, &both, other) {
                assert_eq!(v.found(), [], "{}", v.merged);
            }
        }
    }
}

#[test]
fn a_break_before_the_merge_is_silent() {
    // Base already writes a `final` of the name.
    let base = "class K {
    void f() {
        final int t = 1;
        t = 2;
    }

    void h() {
        int t = g();
        one();
        two();
        here();
    }
}
";
    assert_silent(&Case { base, ..LOCAL });
    // The side that adds the write made it `final` itself, too.
    for case in [LOCAL, FIELD] {
        let made = edit(case.base, case.make);
        let added = edit(&made, case.add);
        let made = format!("{made}\nclass Z {{\n    int z = 1;\n}}\n");
        for v in merge(case.base, &made, &added) {
            assert_eq!(v.found(), [], "{}", v.merged);
        }
    }
}
