//! A member of a class, namespace, module or `if` block that one side deletes
//! and the other moves never merges clean with the moved copy in it: the
//! delete would be lost.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// A kind of block: a path, the lines before and after its members, a member
/// `D`, code `S` without a name or a comment, and a member `K`.
type Block = [&'static str; 6];

const BLOCKS: [Block; 33] = [
    [
        "a.java",
        "class A {",
        "}",
        "static class E {}",
        "static { go(); }",
        "int k = 3;",
    ],
    [
        "a.java",
        "class A {",
        "}",
        "void m() {}",
        "static { go(); }",
        "int k = 3;",
    ],
    [
        "a.java",
        "class A {",
        "}",
        "int m = 1;",
        "static { go(); }",
        "int k = 3;",
    ],
    [
        "a.java",
        "enum A { X;",
        "}",
        "void m() {}",
        "static { go(); }",
        "int k = 3;",
    ],
    [
        "a.ts",
        "class A {",
        "}",
        "m() {}",
        "static { go(); }",
        "k = 3;",
    ],
    [
        "a.js",
        "class A {",
        "}",
        "m() {}",
        "static { go(); }",
        "k = 3;",
    ],
    [
        "a.ts",
        "export const A = class {",
        "};",
        "m() {}",
        "static { go(); }",
        "k = 3;",
    ],
    [
        "a.ts",
        "namespace A {",
        "}",
        "class E {}",
        "go();",
        "const k = 3;",
    ],
    [
        "a.ts",
        "export namespace A {",
        "}",
        "stop();",
        "go();",
        "const k = 3;",
    ],
    ["a.ts", "if (x) {", "}", "stop();", "go();", "const k = 3;"],
    ["a.py", "class A:", "", "def m(self): pass", "go()", "k = 3"],
    ["a.py", "if x:", "", "def m(): pass", "go()", "k = 3"],
    [
        "a.py",
        "if x:\n    y = 1\nelse:",
        "",
        "stop()",
        "go()",
        "k = 3",
    ],
    [
        "a.rs",
        "mod a {",
        "}",
        "struct E;",
        "go!();",
        "const K: u8 = 3;",
    ],
    [
        "a.rs",
        "impl A {",
        "}",
        "fn m() {}",
        "go!();",
        "const K: u8 = 3;",
    ],
    // Types whose members are told apart by a comment only.
    ["a.ts", "interface A {", "}", "a: 1;", "// note", "k: 3;"],
    ["a.ts", "enum A {", "}", "X = 1,", "// note", "K = 3,"],
    ["a.ts", "type A = {", "};", "a: 1;", "// note", "k: 3;"],
    [
        "a.ts",
        "type A = { z: 1 } | {",
        "} | { z: 2 };",
        "a: 1;",
        "// note",
        "k: 3;",
    ],
    [
        "a.ts",
        "type A = Readonly<{",
        "}>;",
        "a: 1;",
        "// note",
        "k: 3;",
    ],
    [
        "a.ts",
        "interface A {\n  x: {",
        "  }[];\n}",
        "a: 1;",
        "// note",
        "k: 3;",
    ],
    [
        "a.go",
        "type A struct {",
        "}",
        "a int",
        "// note",
        "k [3]int",
    ],
    [
        "a.go",
        "type A struct { x map[string]*struct {",
        "} }",
        "a int",
        "// note",
        "k [3]int",
    ],
    [
        "a.go",
        "type A interface {",
        "}",
        "a()",
        "// note",
        "k() [3]int",
    ],
    ["a.go", "const (", ")", "a = 1", "// note", "k = 3"],
    ["a.go", "var (", ")", "a = 1", "// note", "k = 3"],
    ["a.go", "type (", ")", "a int", "// note", "k [3]int"],
    ["a.rs", "enum A {", "}", "X,", "// note", "K = 3,"],
    [
        "a.rs",
        "enum A { V {",
        "} }",
        "x: u8,",
        "// note",
        "k: [u8; 3],",
    ],
    [
        "a.rs",
        "struct A {",
        "}",
        "x: u8,",
        "// note",
        "k: [u8; 3],",
    ],
    ["a.rs", "union A {", "}", "x: u8,", "// note", "k: [u8; 3],"],
    ["a.cs", "enum A {", "}", "X = 1,", "// note", "K = 3,"],
    [
        "a.cs",
        "interface A {",
        "}",
        "void m();",
        "// note",
        "int k(int x = 3);",
    ],
];

/// `block` with `members`, `gap` blank lines apart. `N` is a new member, and a
/// `|` begins a second block like it, with another name.
fn file(block: Block, members: &str, gap: usize) -> String {
    let [_, open, close, d, s, k] = block;
    let blocks = members.split('|').enumerate().map(|(i, members)| {
        let lines: Vec<String> = members
            .split_whitespace()
            .map(|id| match id {
                "D" => format!("    {d}\n"),
                "S" => format!("    {s}\n"),
                "K" => format!("    {k}\n"),
                "N" => format!("    {}\n", k.replace('3', "4").replace(['k', 'K'], "N")),
                _ => unreachable!("{id}"),
            })
            .collect();
        let open = if i == 0 { open.into() } else { renamed(open) };
        let close = if close.is_empty() {
            "".into()
        } else {
            format!("{close}\n")
        };
        format!("{open}\n{}{close}", lines.join(&"\n".repeat(gap)))
    });
    blocks.collect::<Vec<_>>().join("\n")
}

fn renamed(open: &str) -> String {
    let words = open.split(' ').map(|w| match w.trim_end_matches(':') {
        "A" | "a" => w.replace(['A', 'a'], "B"),
        _ => w.replace("(x)", "(z)").replace("x:", "z:"),
    });
    words.collect::<Vec<_>>().join(" ")
}

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge")
}

/// Merges `versions` in every kind of block, with and without blank lines, in
/// both side orders.
fn each(versions: [&str; 3], check: impl Fn(Block, usize, [&str; 3], MergeOutcome)) {
    for block in BLOCKS {
        for gap in [0, 1] {
            let [b, o, t] = versions.map(|v| file(block, v, gap));
            for sides in [[&*b, &o, &t], [&*b, &t, &o]] {
                check(block, gap, sides, merge(block[0], sides));
            }
        }
    }
}

#[test]
fn a_moved_member_the_other_side_deleted_stays_deleted_or_conflicts() {
    for versions in [
        ["D S K", "S K", "S D K"],
        ["S D K", "S K", "D S K"],
        ["D S K", "S K", "S K D"],
        ["D S", "S", "S D"],
        // Into another block.
        ["D S K | N", "S K | N", "S K | N D"],
    ] {
        each(versions, |block, gap, [base, ours, theirs], got| {
            let without = MergeOutcome::Clean(file(block, versions[1], gap));
            assert!(
                got == without || matches!(got, MergeOutcome::Conflict { .. }),
                "{base}\n--- ours\n{ours}\n--- theirs\n{theirs}\n--- merged\n{}",
                got.text()
            );
        });
    }
}

#[test]
fn a_member_deleted_or_moved_by_one_side_merges_clean() {
    for (versions, want) in [
        (["D S K", "S K", "D S K N"], "S K N"),
        // The same delete or move on both sides, or only a move.
        (["D S K", "S K", "S K"], "S K"),
        (["D S K", "S D K", "S D K"], "S D K"),
        (["D S K", "S D K", "D S K"], "S D K"),
        // Into another block, which is no delete in the whole file.
        (["D S K | N", "S K | N D", "D S K | N"], "S K | N D"),
    ] {
        each(versions, |block, gap, [base, ours, theirs], got| {
            assert_eq!(
                got,
                MergeOutcome::Clean(file(block, want, gap)),
                "{base}\n--- ours\n{ours}\n--- theirs\n{theirs}"
            );
        });
    }
}

#[test]
fn a_member_deleted_in_a_block_that_has_a_copy_elsewhere_conflicts() {
    // The copy in the second block is no reason to keep the first one's.
    each(
        ["D S K | D", "S K | D", "S D K | D"],
        |block, _, [base, ..], got| {
            // Go's `const (` has no name: both blocks count as one.
            let nameless = renamed(block[1]) == block[1];
            assert!(
                nameless || matches!(got, MergeOutcome::Conflict { .. }),
                "{base}\n--- merged\n{}",
                got.text()
            );
        },
    );
}

#[test]
fn a_member_edited_on_one_side_and_moved_on_the_other_keeps_the_edit() {
    let base = "class A {\n    void m() {}\n    static { go(); }\n    int k = 3;\n}\n";
    let ours = base.replace("m() {}", "m() { stop(); }");
    let theirs = "class A {\n    static { go(); }\n    void m() {}\n    int k = 3;\n}\n";
    for sides in [[base, &ours, theirs], [base, theirs, &ours]] {
        let got = merge("a.java", sides);
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }) || !got.text().contains("m() {}"),
            "{}",
            got.text()
        );
    }
}

#[test]
fn an_else_if_chain_of_any_length_is_no_crash() {
    let chain: String = (0..3000)
        .map(|i| format!("if (x{i}) {{\n  go({i});\n}} else "))
        .collect();
    let base = format!("{chain}{{\n  stop();\n}}\n\nlast();\n");
    let ours = base.replace("  go(7);\n", "");
    let theirs = base.replace("last()", "end()");
    let got = merge("a.js", [&base, &ours, &theirs]);
    if let MergeOutcome::Clean(text) = got {
        assert_eq!(text, ours.replace("last()", "end()"));
    }
}
