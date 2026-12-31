//! One name, case or key that both sides added to one C# list at different
//! places: C# compiles none of these, or throws, or silently drops one.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram), and with both line endings.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    let crlf = [base, ours, theirs].map(|t| t.replace('\n', "\r\n"));
    let [cb, co, ct] = crlf.each_ref().map(String::as_str);
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [base, ours, theirs]) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
            ("CRLF", [cb, co, ct]),
            ("CRLF, swapped", [cb, ct, co]),
        ] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("A.cs"), base, ours, theirs, &opts)
                .expect("merge never errors");
            check(&format!("{order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => {
            assert_eq!(text.replace("\r\n", "\n"), want, "{name} ({how})");
        }
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3]) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { conflicts, .. } => assert!(conflicts > 0, "{name} ({how})"),
    });
}

/// A list: the text around it (`$`), what stands in it already, what one side
/// adds first, what the other adds last, and what it could add without harm.
struct Shape {
    name: &'static str,
    shell: &'static str,
    old: [&'static str; 4],
    first: &'static str,
    last: &'static str,
    other: &'static str,
}

const FIELDS: [&str; 4] = ["int b;", "int c;", "int d;", "int e;"];
const PARTS: [&str; 4] = ["int B,", "int C,", "int D,", "int E,"];
const COLON: [&str; 4] = [
    "case \"b\": return 1;",
    "case \"c\": return 2;",
    "case \"d\": return 3;",
    "case \"e\": return 4;",
];
const ARMS: [&str; 4] = ["\"b\" => 1,", "\"c\" => 2,", "\"d\" => 3,", "\"e\" => 4,"];
const SET: [&str; 4] = ["B = 1,", "C = 2,", "D = 3,", "E = 4,"];
const INDEXED: [&str; 4] = [
    "[\"b\"] = 1,",
    "[\"c\"] = 2,",
    "[\"d\"] = 3,",
    "[\"e\"] = 4,",
];
const ROWS: [&str; 4] = [
    "{ \"b\", 1 },",
    "{ \"c\", 2 },",
    "{ \"d\", 3 },",
    "{ \"e\", 4 },",
];

const LABELS: &str = "class A\n{\n    int F(object x)\n    {\n        switch (x)\n        {\n$        }\n        return 0;\n    }\n}\n";
const VALUE: &str =
    "class A\n{\n    int F(object x) => x switch\n    {\n$        _ => 0,\n    };\n}\n";
const IN_METHOD: &str = "class A\n{\n    void F()\n    {\n        var m = new Dictionary<string, int>\n        {\n$        };\n        G(m);\n    }\n}\n";
const IN_FIELD: &str =
    "class A\n{\n    static readonly Dictionary<string, int> M = new()\n    {\n$    };\n}\n";
const IN_PROPERTY: &str = "class A\n{\n    public Options O => new Options\n    {\n$    };\n}\n";

const fn shape(
    name: &'static str,
    shell: &'static str,
    old: [&'static str; 4],
    [first, last, other]: [&'static str; 3],
) -> Shape {
    Shape {
        name,
        shell,
        old,
        first,
        last,
        other,
    }
}

const SHAPES: &[Shape] = &[
    // Lists of names.
    shape("enum", "enum K\n{\n$}\n", SET, ["N = 5,", "N = 9,", "M = 9,"]),
    shape(
        "nested enum",
        "namespace P\n{\n    class A\n    {\n        enum K\n        {\n$        }\n    }\n}\n",
        SET,
        ["N = 5,", "[X] N,", "[X] M,"],
    ),
    shape("record", "public record R(\n$    int Z);\n", PARTS, ["int N,", "string N,", "string M,"]),
    shape(
        "record struct",
        "public record struct R(\n$    int Z)\n{\n    int Y => 1;\n}\n",
        PARTS,
        ["int N,", "[property: X] int N = 1,", "[property: X] int M = 1,"],
    ),
    shape("primary constructor", "class S(\n$    int z)\n{\n}\n", PARTS, ["int n,", "string n,", "string m,"]),
    shape(
        "attribute of a type",
        "[A(\n$    Z = 1)]\nclass S\n{\n}\n",
        SET,
        ["N = 1,", "N = @\"9\",", "M = @\"9\","],
    ),
    shape(
        "attribute of a property",
        "class S\n{\n    [A(\n$        Z = 1)]\n    public int P { get; set; }\n}\n",
        SET,
        ["N = 1,", "N = 9,", "M = 9,"],
    ),
    shape(
        "class in a method",
        "class A\n{\n    void F()\n    {\n        var x = new[] { 1 };\n    }\n    class S\n    {\n        class T\n        {\n$        }\n    }\n}\n",
        FIELDS,
        ["int n;", "string n { get; set; }", "string m { get; set; }"],
    ),
    // Labels and arms.
    shape("label", LABELS, COLON, ["case \"n\": return 5;", "case \"n\": return 6;", "case \"m\": return 6;"]),
    shape("verbatim label", LABELS, COLON, ["case \"a\\\\n\": return 5;", "case @\"a\\n\": return 6;", "case @\"a\\m\": return 6;"]),
    shape("default", LABELS, COLON, ["default: return 5;", "default: return 6;", "case \"m\": return 6;"]),
    shape("typed label", LABELS, COLON, ["case Foo f: return f.X;", "case Foo g: return g.Y;", "case Bar g: return g.Y;"]),
    shape(
        "guarded label",
        LABELS,
        COLON,
        ["case Foo f when f.Big: return 5;", "case Foo g when g.Big: return 6;", "case Foo g when g.Small: return 6;"],
    ),
    shape("arm", VALUE, ARMS, ["1 => 5,", "0x1 => 6,", "0x2 => 6,"]),
    shape("arm of a constant", VALUE, ARMS, ["K.N => 5,", "K.N => 6,", "K.M => 6,"]),
    shape("arm of two", VALUE, ARMS, ["1 or 2 => 5,", "2 => 6,", "3 => 6,"]),
    shape("arm of a pattern", VALUE, ARMS, ["{ N: 1 } => 5,", "{ N: 1 } a => 6,", "{ N: 2 } a => 6,"]),
    shape("arm of a list", VALUE, ARMS, ["[1, ..] => 5,", "[ 1, .. ] => 6,", "[2, ..] => 6,"]),
    // Initializers.
    shape("indexer in a method", IN_METHOD, INDEXED, ["[\"n\"] = 5,", "[\"n\"] = 6,", "[\"m\"] = 6,"]),
    shape("indexer in a field", IN_FIELD, INDEXED, ["[\"n\"] = 5,", "[@\"n\"] = 6,", "[@\"m\"] = 6,"]),
    shape("indexer with a constant", IN_FIELD, INDEXED, ["[K.N] = 5,", "[K.N] = 6,", "[K.M] = 6,"]),
    shape("rows in a method", IN_METHOD, ROWS, ["{ \"n\", 5 },", "{ \"n\", 6 },", "{ \"m\", 6 },"]),
    shape("rows in a field", IN_FIELD, ROWS, ["{ \"n\", 5 },", "{ @\"n\", 6 },", "{ @\"m\", 6 },"]),
    shape("object", IN_PROPERTY, SET, ["N = 5,", "N = 6,", "M = 6,"]),
    shape(
        "nested object",
        "class A\n{\n    void F()\n    {\n        var a = new B { In = {\n$        } };\n    }\n}\n",
        SET,
        ["N = 5,", "N = $\"{x[\"a\"]}\",", "M = $\"{x[\"a\"]}\","],
    ),
    shape(
        "with",
        "class A\n{\n    R F(R r) => r with\n    {\n$    };\n}\n",
        SET,
        ["N = 5,", "N = 6,", "M = 6,"],
    ),
    shape(
        "anonymous object",
        "class A\n{\n    object F(R r) => new\n    {\n$    };\n}\n",
        SET,
        ["N = 5,", "r.N,", "r.M,"],
    ),
    // Top-level statements.
    shape(
        "top-level code",
        "using System;\nvar m = new Dictionary<string, int>\n{\n$};\nConsole.WriteLine(m);\n",
        INDEXED,
        ["[\"n\"] = 5,", "[\"n\"] = 6,", "[\"m\"] = 6,"],
    ),
];

impl Shape {
    fn fill(&self, first: &str, last: &str) -> String {
        let lines: String = [&[first], self.old.as_slice(), &[last]]
            .concat()
            .iter()
            .filter(|line| !line.is_empty())
            .map(|line| format!("            {line}\n"))
            .collect();
        self.shell.replacen('$', &lines, 1)
    }
}

#[test]
fn an_entry_of_both_sides_conflicts() {
    for s in SHAPES {
        let (base, ours) = (s.fill("", ""), s.fill(s.first, ""));
        assert_conflict(s.name, [&base, &ours, &s.fill("", s.last)]);
        // Another entry merges, so the shape is one that git merges clean.
        let theirs = s.fill("", s.other);
        assert_clean(s.name, [&base, &ours, &theirs], &s.fill(s.first, s.other));
    }
}

/// A new directive or `using` or another form of namespace, with which the
/// merge goes to lines.
#[test]
fn also_when_the_file_is_merged_by_lines() {
    let changes = [
        ["", "", "#nullable enable\n", ""],
        ["", "", "using X;\n", ""],
        ["namespace P;\n", "", "namespace P\n{\n", "}\n"],
        ["#region R\n", "#endregion\n", "", ""],
    ];
    for s in SHAPES.iter().filter(|s| !s.shell.starts_with("using")) {
        for [head, tail, new_head, new_tail] in changes {
            if s.shell.starts_with("namespace") && head.starts_with("namespace") {
                continue;
            }
            let base = format!("using System;\n{head}\n{}{tail}", s.fill("", ""));
            let ours = format!(
                "using System;\n{new_head}\n{}{new_tail}",
                s.fill(s.first, "")
            );
            let theirs = format!("using System;\n{head}\n{}{tail}", s.fill("", s.last));
            let name = format!("{} {new_head:?}", s.name);
            assert_conflict(&name, [&base, &ours, &theirs]);
        }
    }
}

const MEMBERS: &str = "class S\n{\n$}\n";

/// Members are units of their own until a side renames the type.
#[test]
fn members_of_a_renamed_type() {
    for (first, last, conflicts) in [
        ("int n;", "string n;", true),
        ("int a, n;", "string n { get; set; }", true),
        ("int n => b;", "int @n;", true),
        ("event E n;", "event E n { add { } remove { } }", true),
        ("const int n = 1;", "static int n = 2;", true),
        ("int I.n => 1;", "int I.n { get; set; }", true),
        ("int I.n => 1;", "int n { get; set; }", false),
        ("void n(int a) { }", "void n(string a) { }", false),
        ("S(int a) { }", "S(string a) { }", false),
        ("int this[int a] => 1;", "int this[string a] => 2;", false),
        (
            "public static S operator +(S a, S b) => a;",
            "public static S operator +(S a, int b) => a;",
            false,
        ),
        (
            "partial int n { get; }",
            "partial int n { get => 1; }",
            false,
        ),
        ("partial int n { get; }", "partial int n { get; }", true),
        (
            "partial class N { int x; }",
            "partial class N { int y; }",
            false,
        ),
    ] {
        let s = shape("", MEMBERS, FIELDS, [first, last, ""]);
        let ours = s.fill(first, "").replace("class S", "class Renamed");
        let texts = [&s.fill("", ""), &ours, &s.fill("", last)];
        let name = format!("{first} and {last}");
        let texts = texts.map(String::as_str);
        if conflicts {
            assert_conflict(&name, texts);
        } else {
            // Not every pair merges: the doubled name is no reason here.
            let both = s.fill(first, last).replace("class S", "class Renamed");
            each_way(texts, |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    assert_eq!(text.replace("\r\n", "\n"), both, "{name} ({how})");
                }
            });
        }
    }
}

/// `#if` branches that are never compiled together.
#[test]
fn entries_under_different_conditions() {
    for (first, last, conflicts) in [
        ("#if A\nN = 1,\n#endif", "#if !A\nN = 2,\n#endif", false),
        ("#if A\nN = 1,\n#endif", "#if A\nN = 2,\n#endif", true),
        ("#if A\nN = 1,\n#endif", "N = 2,", true),
        ("#if A\nN = 1,\n#else\nN = 3,\n#endif", "M = 2,", false),
        ("#if A\nX = 1,\n#else\nN = 3,\n#endif", "N = 2,", true),
    ] {
        for shell in ["enum K\n{\n$}\n", IN_PROPERTY] {
            let s = shape("", shell, SET, [first, last, ""]);
            let texts = [&s.fill("", ""), &s.fill(first, ""), &s.fill("", last)];
            let texts = texts.map(String::as_str);
            let name = format!("{first} and {last} in {shell}");
            if conflicts {
                assert_conflict(&name, texts);
            } else {
                assert_clean(&name, texts, &s.fill(first, last));
            }
        }
    }
}

/// An entry that both sides add to the second branch of one `#if`.
#[test]
fn a_hidden_branch_is_read_too() {
    let enumeration = "enum K\n{\n#if A\n    Z,\n#else\n$#endif\n}\n";
    let s = shape("", enumeration, SET, ["N,", "N = 9,", "M,"]);
    let (base, ours) = (s.fill("", ""), s.fill("N,", ""));
    assert_conflict("else", [&base, &ours, &s.fill("", "N = 9,")]);
    let want = s.fill("N,", "M,");
    assert_clean("else", [&base, &ours, &s.fill("", "M,")], &want);
}

/// Rows of an array or of test data are no keys.
#[test]
fn rows_without_a_key() {
    for open in [
        "object[,] M = {",
        "object[,] M = new object[,] {",
        "TheoryData<string, int> M = new() {",
        "object M = new Xunit.TheoryData<string, int> {",
    ] {
        let shell = format!("class A\n{{\n    {open}\n$    }};\n}}\n");
        let s = shape("", "$", ROWS, ["", "", ""]);
        let text = |first: &str, last: &str| shell.replace('$', &s.fill(first, last));
        let (one, two) = ("{ \"n\", 5 },", "{ \"n\", 6 },");
        assert_clean(
            open,
            [&text("", ""), &text(one, ""), &text("", two)],
            &text(one, two),
        );
    }
}
