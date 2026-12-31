//! A local variable both sides add to one method of a C# class, on different
//! lines: the merge is clean and the result doesn't compile. Every case is
//! merged by yonk, in both side orders.
use std::path::Path;
use yonk_core::checks::{check, Finding, FindingKind};
use yonk_core::merge::merge_files;
use yonk_core::{parse::parse_entities, Language, MergeOptions, MergeOutcome};

fn csharp() -> Language {
    Language::from_name("csharp").unwrap()
}

/// The clean merge, which has to parse, as all of its inputs.
fn merge([base, ours, theirs]: [&str; 3]) -> String {
    let opts = MergeOptions::default();
    let merged = match merge_files(Path::new("K.cs"), base, ours, theirs, &opts).unwrap() {
        MergeOutcome::Clean(merged) => merged,
        MergeOutcome::Conflict { merged, .. } => panic!("conflict:\n{merged}"),
    };
    for text in [base, ours, theirs, &merged] {
        assert!(parse_entities(csharp(), text).is_ok(), "{text}");
    }
    merged
}

/// Everything found but the note that both sides edited one method.
fn findings([base, ours, theirs]: [&str; 3], merged: &str) -> Vec<Finding> {
    let mut found = check(csharp(), base, ours, theirs, merged);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// Members of a class with the marks `{1}` and `{2}`: one side fills in the
/// first, the other side the second. Base has `was` at the first.
struct Case {
    name: &'static str,
    members: &'static str,
    was: &'static str,
    one: &'static str,
    two: &'static str,
}

const fn case(
    name: &'static str,
    members: &'static str,
    [one, two]: [&'static str; 2],
) -> Case {
    Case {
        name,
        members,
        was: "",
        one,
        two,
    }
}

/// One side renames the parameter or variable `q` at the first mark to `n`.
const fn renamed(name: &'static str, members: &'static str, two: &'static str) -> Case {
    Case {
        name,
        members,
        was: "q",
        one: "n",
        two,
    }
}

const ONE: &str = "int n = 1;";
const TWO: &str = "int n = 2;";
/// Room for a statement at the start and at the end of a method.
const BODY: &str = "void F(object o)\n{\n{1}\nA();\nB();\nC();\n{2}\n}";

fn assert_cases(cases: &[Case], want: &[&str]) {
    for case in cases {
        let fill = |one: &str, two: &str| {
            let members = case.members.replace("{1}", one).replace("{2}", two);
            format!("class K\n{{\n{members}\n}}\n")
        };
        let base = fill(case.was, "");
        let (ours, theirs) = (fill(case.one, ""), fill(case.was, case.two));
        for texts in [[&base, &ours, &theirs], [&base, &theirs, &ours]] {
            let texts = texts.map(String::as_str);
            let merged = merge(texts);
            assert_eq!(merged, fill(case.one, case.two), "{}", case.name);
            let found = findings(texts, &merged);
            let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
            assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
            assert!(
                found
                    .iter()
                    .all(|f| f.kind == FindingKind::DuplicateDefinition),
                "{}: {found:?}",
                case.name
            );
        }
    }
}

#[test]
fn a_local_both_sides_add_to_one_method_is_reported() {
    let base = "class K\n{\n    void F()\n    {\n        A();\n        B();\n        C();\n    }\n}\n";
    let ours = base.replace("        A();", "        int n = 1;\n        A();");
    let theirs = base.replace("C();\n", "C();\n        int n = 2;\n");
    let texts = [base, &ours, &theirs];
    let merged = merge(texts);
    let found = findings(texts, &merged);
    let [f] = found.as_slice() else {
        panic!("{found:?}\n{merged}");
    };
    assert_eq!(f.kind, FindingKind::DuplicateDefinition);
    assert_eq!(f.symbol, "n");
    assert_eq!(
        f.message,
        "lines 5 and 9 of the merged file both declare `n`, and one is in the scope of the other: together the two sides' changes declare it twice, which doesn't compile"
    );
}

/// The same for Java, which `dups_java` reports.
#[test]
fn a_java_local_both_sides_add_to_one_method_is_reported() {
    let base = "class K {\n    void f() {\n        a();\n        b();\n        c();\n    }\n}\n";
    let ours = base.replace("        a();", "        int n = 1;\n        a();");
    let theirs = base.replace("c();\n", "c();\n        int n = 2;\n");
    let opts = MergeOptions::default();
    let merged = merge_files(Path::new("K.java"), base, &ours, &theirs, &opts).unwrap();
    let MergeOutcome::Clean(merged) = merged else {
        return; // A conflict is as good.
    };
    let java = Language::from_name("java").unwrap();
    let found = check(java, base, &ours, &theirs, &merged);
    assert!(
        found
            .iter()
            .any(|f| f.kind == FindingKind::DuplicateDefinition && f.symbol == "n"),
        "{found:?}\n{merged}"
    );
}

#[test]
fn a_name_declared_in_the_scope_of_another_is_reported_once() {
    assert_cases(
        &[
            case("other types", BODY, ["var n = 1;", "const string n = \"\";"]),
            case("verbatim name", BODY, [ONE, "int @n = 2;"]),
            case("second declarator", BODY, [ONE, "int m = 1, n = 2;"]),
            case("using declaration", BODY, [ONE, "using var n = D();"]),
            case("out variable", BODY, [ONE, "E(out var n);"]),
            case("two out variables", BODY, ["E(out var n);", "E(out int n);"]),
            case("deconstruction", BODY, [ONE, "var (m, n) = D();"]),
            case("typed deconstruction", BODY, [ONE, "(int m, int n) = D();"]),
            case("inner block", BODY, [ONE, "if (A())\n{\nint n = 2;\n}"]),
            // The scope of a local starts before its declaration.
            case("inner block first", BODY, ["if (A())\n{\nint n = 2;\n}", ONE]),
            case("for", BODY, [ONE, "for (int n = 0; n < 3; n++) { }"]),
            case("foreach", BODY, [ONE, "foreach (var n in D()) { }"]),
            case("foreach pair", BODY, [ONE, "foreach (var (m, n) in D()) { }"]),
            case("using", BODY, [ONE, "using (var n = D()) { }"]),
            case("fixed", BODY, [ONE, "fixed (int* n = D()) { }"]),
            case("catch", BODY, [ONE, "try { A(); } catch (Exception n) { }"]),
            case("pattern", BODY, [ONE, "if (o is int n) { }"]),
            // The variable of an `if` belongs to the block around it.
            case("two ifs", BODY, ["if (o is int n) { }", "if (o is string n) { }"]),
            case("property pattern", BODY, [ONE, "if (o is K { P: var n }) { }"]),
            case("named pattern", BODY, [ONE, "if (o is { } n) { }"]),
            case("case", BODY, [ONE, "switch (o)\n{\ncase int n:\nbreak;\n}"]),
            case("arm", BODY, [ONE, "A(o switch { int n => n, _ => 0 });"]),
            case(
                "sections of one switch",
                "void F(int q)\n{\nswitch (q)\n{\ncase 1:\n{1}\nA();\nbreak;\ncase 2:\nB();\n{2}\nbreak;\n}\n}",
                [ONE, TWO],
            ),
            case(
                "case and a block of its section",
                "void F(object o)\n{\nswitch (o)\n{\n{1}\nA();\nif (B())\n{\nC();\n{2}\n}\nbreak;\ndefault:\nbreak;\n}\n}",
                ["case int n:", TWO],
            )
            .with_was("case int:"),
            case(
                "body of a lambda",
                "void F()\n{\nG(() =>\n{\n{1}\nA();\nB();\n{2}\n});\n}",
                [ONE, TWO],
            ),
            case(
                "accessor",
                "int P\n{\nget\n{\n{1}\nA();\nB();\n{2}\nreturn 1;\n}\n}",
                [ONE, TWO],
            ),
            case(
                "same condition",
                "void F()\n{\n#if X\n{1}\nA();\nB();\n{2}\n#endif\n}",
                [ONE, TWO],
            ),
            case(
                "one under a condition",
                "void F()\n{\n{1}\nA();\n#if X\nB();\n{2}\n#endif\n}",
                [ONE, TWO],
            ),
            renamed("parameter", "void F(int {1})\n{\nA();\nB();\n{2}\n}", TWO),
            renamed("params", "void F(params int[] {1})\n{\nA();\nB();\n{2}\n}", TWO),
            renamed("constructor", "K(int {1})\n{\nA();\nB();\n{2}\n}", TWO),
            renamed("indexer", "int this[int {1}]\n{\nget\n{\nA();\nB();\n{2}\nreturn 1;\n}\n}", TWO),
            renamed("lambda", "void F()\n{\nG({1} =>\n{\nA();\nB();\n{2}\n});\n}", TWO),
            renamed("local function", "void F()\n{\nvoid G(int {1})\n{\nA();\nB();\n{2}\n}\n}", TWO),
        ],
        &["n"],
    );
}

impl Case {
    const fn with_was(mut self, was: &'static str) -> Self {
        self.was = was;
        self
    }
}

#[test]
fn a_name_that_may_be_declared_twice_is_not_reported() {
    assert_cases(
        &[
            case("other names", BODY, [ONE, "int m = 2;"]),
            case("discards", BODY, ["E(out var _);", "E(out var _);"]),
            case("sibling blocks", BODY, ["{\nint n = 1;\n}", "{\nint n = 2;\n}"]),
            case(
                "two loops",
                BODY,
                ["for (int n = 0; n < 3; n++) { }", "foreach (int n in D()) { }"],
            ),
            case(
                "two while conditions",
                BODY,
                ["while (E(out var n)) { }", "while (E(out var n)) { }"],
            ),
            case(
                "statements without a block",
                BODY,
                ["if (A()) E(out var n);", "if (B()) E(out var n);"],
            ),
            case(
                "two switches",
                BODY,
                [
                    "switch (o)\n{\ncase int n:\nbreak;\n}",
                    "switch (o)\n{\ncase int n:\nbreak;\n}",
                ],
            ),
            case(
                "two cases",
                "void F(object o)\n{\nswitch (o)\n{\n{1}\nbreak;\ncase null:\nA();\nB();\nbreak;\n{2}\ndefault:\nbreak;\n}\n}",
                ["case int n:\nC();\nbreak;\ncase true:", "case string n:\nD();\nbreak;"],
            )
            .with_was("case true:"),
            case(
                "two arms",
                "int F(object o) => o switch\n{\n{1}\nnull => 1,\ntrue => 2,\nfalse => 3,\n{2}\n_ => 0,\n};",
                ["int n => n,", "string n => 4,"],
            ),
            case("lambda parameter", BODY, [ONE, "G(n => 1);"]),
            case("lambda parameters", BODY, [ONE, "G((int m, int n) => 1);"]),
            case("lambda local", BODY, [ONE, "G(() => { int n = 2; });"]),
            case("anonymous method", BODY, [ONE, "G(delegate (int n) { });"]),
            case("local function", BODY, [ONE, "void H(int n) { }"]),
            case(
                "two methods",
                "void F()\n{\n{1}\nA();\n}\n\nvoid G()\n{\nB();\n{2}\n}",
                [ONE, TWO],
            ),
            case(
                "two accessors",
                "int P\n{\nget\n{\n{1}\nreturn 1;\n}\nset\n{\nB();\n{2}\n}\n}",
                [ONE, TWO],
            ),
            case("field and local", "{1}\n\nvoid F()\n{\nA();\n{2}\n}", [ONE, TWO]),
            case(
                "field values",
                "{1}\nint b;\nint c;\nint d;\n{2}",
                ["int x = E(out var n);", "int y = E(out var n);"],
            ),
            case(
                "delegates",
                "{1}\nint b;\nint c;\nint d;\n{2}",
                ["delegate void X(int n);", "delegate void Y(int n);"],
            ),
            case(
                "other conditions",
                "void F()\n{\n#if X\n{1}\nA();\n#endif\nB();\n#if Y\nC();\n{2}\n#endif\n}",
                [ONE, TWO],
            ),
        ],
        &[],
    );
}

/// Primary constructor parameters are fields to a method.
#[test]
fn a_primary_constructor_parameter_may_be_shadowed() {
    let base = "class K(int q)\n{\n    void F()\n    {\n        A();\n        B();\n    }\n}\n";
    let ours = base.replace("int q", "int n");
    let theirs = base.replace("B();\n", "B();\n        int n = 2;\n");
    let texts = [base, &ours, &theirs];
    let merged = merge(texts);
    assert_eq!(findings(texts, &merged), [], "{merged}");
}

/// Statements outside any type are one block.
#[test]
fn top_level_statements_are_one_block() {
    let base = "A();\nB();\nC();\nD();\n\nclass K\n{\n    void F() { int n = 0; }\n}\n";
    let ours = format!("int n = 1;\n{base}");
    let theirs = base.replace("D();\n", "D();\nint n = 2;\n");
    let texts = [base, &ours, &theirs];
    // Git's merge: yonk's may be a conflict.
    let merged = format!("int n = 1;\n{theirs}");
    let found = findings(texts, &merged);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].symbol, "n");
}

/// What a side already had is not the merge's.
#[test]
fn a_clash_that_a_side_had_is_not_reported() {
    let base = "class K\n{\n    void F()\n    {\n        A();\n        B();\n        C();\n    }\n}\n";
    let ours = base.replace("        A();", "        int n = 1;\n        int n = 3;\n        A();");
    let theirs = base.replace("C();\n", "C();\n        int m = 2;\n");
    let texts = [base, &ours, &theirs];
    assert_eq!(findings(texts, &merge(texts)), []);
}

/// Deep nesting is walked, not recursed into.
#[test]
fn deep_nesting_does_not_overflow() {
    let deep = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let file = |one: &str, two: &str| {
        format!(
            "class K\n{{\n    void F()\n    {{\n{one}        A();\n        B();\n        var x = {};\n{two}    }}\n}}\n",
            deep(400)
        )
    };
    let (one, two) = ("        int n = 1;\n", "        int n = 2;\n");
    let texts = [file("", ""), file(one, ""), file("", two)];
    let texts = texts.each_ref().map(String::as_str);
    assert_eq!(findings(texts, &file(one, two)).len(), 1);
}
