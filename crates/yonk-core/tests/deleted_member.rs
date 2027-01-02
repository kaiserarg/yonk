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

/// `block` with `members`, `gap` blank lines apart. `N` is a new member, `E`
/// and `F` are `D` and `K`, edited, and a `|` begins a second block like it,
/// with another name.
fn file(block: Block, members: &str, gap: usize) -> String {
    let [_, open, close, d, s, k] = block;
    let blocks = members.split('|').enumerate().map(|(i, members)| {
        let lines: Vec<String> = members
            .split_whitespace()
            .map(|id| match id {
                "D" => format!("    {d}\n"),
                "E" => format!("    {}\n", edited(d)),
                "S" => format!("    {s}\n"),
                "K" => format!("    {k}\n"),
                "F" => format!("    {}\n", k.replace('3', "5")),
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

/// `member` with the same name and other content.
fn edited(member: &str) -> String {
    let edits = [
        ("1", "12"),
        ("class E", "class E extends F"),
        ("{}", "{ stop(); }"),
        ("pass", "stop()"),
        ("stop()", "stop(2)"),
        ("struct E", "struct E(u8)"),
        ("void m()", "void m(int x)"),
        ("X,", "X = 7,"),
        ("u8", "u16"),
        ("int", "string"),
        ("a()", "a(x int)"),
    ];
    let (from, to) = edits
        .into_iter()
        .find(|(from, _)| member.contains(from))
        .expect("an edit");
    member.replace(from, to)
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
fn a_member_one_side_deletes_and_the_other_moves_and_edits_conflicts() {
    for versions in [
        ["D S K", "S K", "S E K"],
        ["D S K", "S K", "S K E"],
        ["S D K", "S K", "E S K"],
        ["D K", "K", "K E"],
        ["D K S", "K S", "K E S"],
    ] {
        each(versions, |block, _, [base, ours, theirs], got| {
            // A call has no name that tells it from another one.
            if block[3].starts_with("stop()") {
                return;
            }
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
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
        (["D S K", "S E K", "S E K"], "S E K"),
        (["D S K", "S D K", "S D K"], "S D K"),
        (["D S K", "S D K", "D S K"], "S D K"),
        // The other side edits another member.
        (["D S K", "S K", "D S F"], "S F"),
        (["D S K | N", "S K | N D", "D S F | N"], "S F | N D"),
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

/// A file, what begins a block in it, a member with the value 1, and the same
/// member as one side respells its name.
const RESPELLED: [(&str, &str, &str, &str); 26] = [
    ("a.ts", "interface A {", "[KEY]: 1;", "[ KEY ]: 1;"),
    ("a.ts", "interface A {", "[KEY]: 1;", "[KEY /* c */]: 1;"),
    ("a.ts", "interface A {", "a: 1;", "'a': 1;"),
    ("a.ts", "interface A {", "'a': 1;", "\"a\": 1;"),
    ("a.ts", "interface A {", "a: 1;", "['a']: 1;"),
    ("a.ts", "interface A {", "a: 1;", "\\u0061: 1;"),
    ("a.ts", "interface A {", "16: 1;", "0x10: 1;"),
    ("a.ts", "interface A {", "[B.c]: 1;", "[B['c']]: 1;"),
    ("a.ts", "interface A {", "[KEY]: { a: 1 };", "[ KEY ]: { a: 1 };"),
    ("a.ts", "interface A {", "b: { a: 1 };", "'b': { a: 1 };"),
    ("a.ts", "interface A {", "b: { 'a': 1 };", "b: { a: 1 };"),
    ("a.ts", "enum A {", "'a' = 1,", "a = 1,"),
    ("a.ts", "class A {", "[KEY] = 1;", "[ KEY ] = 1;"),
    ("a.ts", "class A {", "static a = 1;", "static 'a' = 1;"),
    ("a.js", "class A {", "[KEY] = 1;", "[ KEY ] = 1;"),
    ("a.js", "class A {", "a() { return 1; }", "'a'() { return 1; }"),
    ("a.js", "class A {", "get a() { return 1; }", "get ['a']() { return 1; }"),
    ("a.js", "class A {", "#a = 1;", "#\\u0061 = 1;"),
    ("a.js", "if (x) {", "b['a'] = 1;", "b.a = 1;"),
    ("a.js", "if (x) {", "b['a-b'] = 1;", "b[ \"a-b\" ] = 1;"),
    ("a.py", "if x:", "b['a'] = 1", "b[\"a\"] = 1"),
    ("a.py", "if x:", "b.a = 1", "b . a = 1"),
    ("a.py", "if x:", "b[16] = 1", "b[0x10] = 1"),
    ("a.py", "if x:", "b['a'] = 1", "b['\\x61'] = 1"),
    ("a.rs", "struct A {", "a: [u8; 1],", "r#a: [u8; 1],"),
    ("a.cs", "class A {", "int a = 1;", "int @a = 1;"),
];

/// The respellings that are more than spacing, on the line of the value: an
/// edit of that line by the other side may conflict with them.
const ONE_LINE: &[&str] = &[
    "'a': 1;",
    "\"a\": 1;",
    "['a']: 1;",
    "\\u0061: 1;",
    "0x10: 1;",
    "[B['c']]: 1;",
    "b: { a: 1 };",
    "a = 1,",
    "static 'a' = 1;",
    "#\\u0061 = 1;",
    "b.a = 1;",
    "b[ \"a-b\" ] = 1;",
    "b . a = 1",
    "r#a: [u8; 1],",
    "int @a = 1;",
];

/// A block that `open` begins, with `member` and others around it.
fn around(path: &str, open: &str, members: [&str; 2]) -> String {
    let others = match path {
        "a.py" => ["y = 0", "go()", "z = 0"],
        "a.rs" => ["y: u8,", "// note", "z: u8,"],
        "a.cs" => ["int y;", "static A() { go(); }", "int z;"],
        _ if open.starts_with("class") => ["y = 0;", "static { go(); }", "z = 0;"],
        _ if open.starts_with("if") => ["y = 0;", "go();", "z = 0;"],
        _ if open.starts_with("enum") => ["y = 0,", "// note", "z = 0,"],
        _ => ["y: 0;", "// note", "z: 0;"],
    };
    let close = if path == "a.py" { "" } else { "}\n" };
    let [y, s, z] = others;
    let lines = [y, members[0], s, members[1], z];
    let lines = lines.iter().filter(|l| !l.is_empty());
    let lines: String = lines.map(|l| format!("    {l}\n")).collect();
    format!("{open}\n{lines}{close}")
}

#[test]
fn a_member_one_side_only_respells_is_not_deleted() {
    for (path, open, member, respelled) in RESPELLED {
        let file = |first: &str, last: &str| around(path, open, [first, last]);
        let base = file(member, "");
        let ours = file(respelled, "");
        let two = |member: &str| {
            let (before, after) = member.rsplit_once('1').expect("a value");
            format!("{before}2{after}")
        };
        // The other side edits another member, or this one in place: there the
        // line merge takes both edits, drops one of the spacing, or conflicts.
        let theirs = base.replace("z", "w");
        let want = MergeOutcome::Clean(ours.replace("z", "w"));
        for sides in [[&*base, &ours, &theirs], [&*base, &theirs, &ours]] {
            assert_eq!(merge(path, sides), want, "{path} {respelled}");
        }
        let edited = file(&two(member), "");
        let both = [&edited, &file(&two(respelled), "")].map(|f| MergeOutcome::Clean(f.clone()));
        let one_line = ONE_LINE.contains(&respelled);
        for sides in [[&*base, &ours, &edited], [&*base, &edited, &ours]] {
            let got = merge(path, sides);
            assert!(
                both.contains(&got) || one_line && matches!(got, MergeOutcome::Conflict { .. }),
                "{path} {respelled} {got:?}"
            );
        }
        // Deleted by the other side, and moved, edited and respelled here. What
        // these two stand for isn't read, so the rule leaves them out.
        if respelled.contains("0x10] =") || respelled.contains("\\x61") {
            continue;
        }
        let moved = file("", &two(respelled));
        let deleted = file("", "");
        for sides in [[&*base, &deleted, &moved], [&*base, &moved, &deleted]] {
            let got = merge(path, sides);
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{path} {respelled} {got:?}"
            );
        }
    }
}

#[test]
fn two_members_that_only_look_alike_are_two() {
    for (path, one, other) in [
        ("a.ts", "static a = 1;", "a = 1;"),
        ("a.js", "static a = 1;", "a = 1;"),
        ("a.js", "#a = 1;", "a = 1;"),
        ("a.js", "#a = 1;", "'#a' = 1;"),
        ("a.js", "get a() { return 1; }", "set a(x) { go(1); }"),
    ] {
        for (gone, kept) in [(one, other), (other, one)] {
            let file = |first: &str, last: &str| {
                let first = format!("{kept}\n    b = 0;\n    {first}");
                around(path, "class A {", [first.trim_end(), last])
            };
            let base = file(gone, "");
            let deleted = file("", "");
            let moved = file("", &gone.replace('1', "2"));
            for sides in [[&*base, &deleted, &moved], [&*base, &moved, &deleted]] {
                let got = merge(path, sides);
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{path} {gone} {got:?}"
                );
            }
            // An edit of the one that stays isn't of the deleted one.
            let theirs = base.replacen(kept, &kept.replace('1', "2"), 1);
            let want = deleted.replacen(kept, &kept.replace('1', "2"), 1);
            for sides in [[&*base, &deleted, &theirs], [&*base, &theirs, &deleted]] {
                let want = MergeOutcome::Clean(want.clone());
                assert_eq!(merge(path, sides), want, "{path} {gone}");
            }
        }
    }
}

#[test]
fn a_block_on_one_line_that_one_side_only_respaces_keeps_the_edit() {
    for (path, base, respaced) in [
        ("a.js", "if (x) { a = 1; }\n", "if ( x ) { a = 1; }\n"),
        (
            "a.ts",
            "interface A { [K]: { a: 1 } }\n",
            "interface A { [ K ]: { a: 1 } }\n",
        ),
    ] {
        let edited = base.replace('1', "2");
        for sides in [[base, respaced, &edited], [base, &edited, respaced]] {
            let want = MergeOutcome::Clean(edited.clone());
            assert_eq!(merge(path, sides), want, "{path}");
        }
    }
}
