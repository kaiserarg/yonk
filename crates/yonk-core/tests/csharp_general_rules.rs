//! What the merge rules that are not written for one language do with C#: each
//! case is one that a rule would take, or takes, with the result it may give.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merges in both side orders and with both diffs: `Some` if every one is
/// clean with the same text, `None` if every one conflicts.
fn merged(name: &str, [base, ours, theirs]: [&str; 3]) -> Option<String> {
    let mut all = Vec::new();
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for [ours, theirs] in [[ours, theirs], [theirs, ours]] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("A.cs"), base, ours, theirs, &opts);
            all.push(match got.expect("merge never errors") {
                MergeOutcome::Clean(text) => Some(text),
                MergeOutcome::Conflict { .. } => None,
            });
        }
    }
    assert!(all.iter().all(|a| *a == all[0]), "{name}: {all:#?}");
    all.swap_remove(0)
}

/// A method with `lines` between two others.
fn method(lines: &str) -> String {
    format!(
        "class A\n{{\n    void F()\n    {{\n        Zero();\n{lines}        Last();\n    }}\n}}\n"
    )
}

/// `same_edit`: one side holds the other's edit and more. The lines around the
/// shared one change what it means.
#[test]
fn a_larger_edit_around_the_same_line_conflicts() {
    for (around, after) in [
        ("var s = @\"", "\";"),
        ("var s = $@\"", "\";"),
        ("foreach (var x in xs)", ""),
        ("lock (this)", ""),
        ("using (Open())", ""),
        ("#if X", "#endif"),
    ] {
        let base = method("        A();\n");
        let small = method("        B();\n");
        let large = method(&format!(
            "        {around}\n        B();\n        {after}\n"
        ));
        assert_eq!(merged(around, [&base, &small, &large]), None, "{around}");
    }
    let arms = |arms: &str| {
        format!("class A\n{{\n    int F(int x) => x switch\n    {{\n{arms}        _ => 0,\n    }};\n}}\n")
    };
    let [base, small, large] = [
        "        1 => 1,\n",
        "        1 => 2,\n",
        "        1 when y => 3,\n        1 => 2,\n",
    ]
    .map(arms);
    assert_eq!(merged("arm", [&base, &small, &large]), None);
}

/// `reindent`: one side puts a method into a class, the other adds or edits a
/// string whose indentation is part of its text.
#[test]
fn a_verbatim_string_is_never_reindented() {
    let file = |pad: &str, outer: [&str; 2], lines: &str| {
        let body = format!(
            "    void F() {{\n        One();\n{lines}        Two();\n        Three();\n    }}\n"
        );
        let body: String = body
            .split_inclusive('\n')
            .map(|l| format!("{pad}{l}"))
            .collect();
        format!("class A\n{{\n{}{body}{}}}\n", outer[0], outer[1])
    };
    let inner = ["    class In\n    {\n", "    }\n"];
    for open in ["@\"", "$@\"", "@$\""] {
        let string = |line: &str| format!("        var s = {open}\n        {line}\n        b\";\n");
        for (was, now) in [
            (String::new(), string("a")),
            (string("a"), string("a2")),
            (string("a"), string("a\n        c")),
        ] {
            let base = file("", ["", ""], &was);
            let theirs = file("", ["", ""], &now);
            for outer in [["", ""], inner] {
                let ours = file("    ", outer, &was);
                if let Some(text) = merged(open, [&base, &ours, &theirs]) {
                    assert!(text.contains(&now), "{now}{text}");
                }
            }
        }
    }
}

/// Rules for shapes that C# has too, which don't know its syntax: they leave
/// git's conflict.
#[test]
fn what_no_rule_reads_stays_a_conflict() {
    let class = |members: &str| format!("class A\n{{\n{members}}}\n");
    let list = |items: &str| {
        class(&format!(
            "    static readonly int[] L =\n    {{\n        1,\n{items}    }};\n"
        ))
    };
    for (rule, texts) in [
        // Both sides changed one statement, in other tokens.
        (
            "same_statement",
            ["G(a, b);", "G(x, b);", "G(a, y);"].map(|s| method(&format!("        {s}\n"))),
        ),
        (
            "same_statement, expression body",
            ["a + b", "x + b", "a + y"].map(|e| class(&format!("    int F() => {e};\n"))),
        ),
        (
            "same_statement, verbatim string",
            ["@\"a\\\" + b", "@\"c\\\" + b", "@\"a\\\" + d"]
                .map(|e| class(&format!("    string F() => {e};\n"))),
        ),
        (
            "whitespace, in a verbatim string",
            ["  a", "    a", "  a x"].map(|l| method(&format!("        s = @\"\n{l}\n\";\n"))),
        ),
        (
            "whitespace",
            ["G( 1 );", "G(1);", "G( 2 );"].map(|s| method(&format!("        {s}\n"))),
        ),
        (
            "statements",
            ["A();\n        B", "A2();\n        B", "A();\n        B2"]
                .map(|s| method(&format!("        {s}();\n"))),
        ),
        (
            "reflowed",
            ["=> a;", "\n        => a;", "=> b;"].map(|e| class(&format!("    int F() {e}\n"))),
        ),
        (
            "decorators",
            ["", "    [X]\n", "    [Y]\n"].map(|a| class(&format!("{a}    int F() => 1;\n"))),
        ),
        (
            "list_append",
            ["", "        2,\n", "        3,\n"].map(list),
        ),
        (
            "object_keys",
            ["1", "2", "3"]
                .map(|v| class(&format!("    static D M = new() {{ [\"a\"] = {v} }};\n"))),
        ),
        (
            "trailing_comment",
            ["A(); // one", "A(); // two", "A2(); // one"]
                .map(|s| method(&format!("        {s}\n"))),
        ),
        (
            "version",
            ["1.0.0", "1.0.1", "1.1.0"]
                .map(|v| class(&format!("    const string Version = \"{v}\";\n"))),
        ),
        (
            "both_added_statements",
            ["", "        X();\n", "        Y();\n"].map(method),
        ),
        (
            "import_edits",
            ["", "using X;\n", "using Y;\n"]
                .map(|u| format!("using System;\n{u}{}", class("    int F() => 1;\n"))),
        ),
        (
            "shared_line",
            [
                "=> 1; int G() => 2;",
                "=> 3; int G() => 2;",
                "=> 1; int G() => 4;",
            ]
            .map(|m| format!("class A {{ int F() {m} }}\n")),
        ),
        (
            "deleted_parent",
            [
                "class B\n{\n    string F() => @\"}\";\n}\n",
                "",
                "class B\n{\n    string F() => @\"} \";\n}\n",
            ]
            .map(|b| format!("{}{b}", class("    int F() => 1;\n"))),
        ),
    ] {
        let texts = texts.each_ref().map(String::as_str);
        assert_eq!(merged(rule, texts), None, "{rule}");
    }
}

/// Rules that do work on C#, with the shapes of its members and strings.
#[test]
fn what_a_rule_merges_is_right() {
    let base =
        "class A\n{\n    string F() => @\"\n  a\\\";\n    int G() => 1;\n    int H() => 2;\n}\n";
    let edited = base.replace("  a\\", "  b\\");
    let want = edited.replace("H() => 2", "H() => 3");
    // `line_endings`: one side converted the file.
    let converted = base.replace("H() => 2", "H() => 3").replace('\n', "\r\n");
    assert_eq!(
        merged("line_endings", [base, &converted, &edited]),
        Some(want.replace('\n', "\r\n"))
    );
    // `moved`: a side moved the member that the other edits.
    let f = "    string F() => @\"\n  a\\\";\n";
    let moved = base
        .replace(f, "")
        .replace("=> 2;\n", &format!("=> 2;\n{f}"));
    assert_eq!(
        merged("moved", [base, &moved, &edited]),
        Some(moved.replace("  a\\", "  b\\"))
    );
}
