//! Top-level code that all versions have stays in the order that the side
//! which moved some of it gave it, also when the other side changes the
//! definitions around that code.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// One block such as `if1` or `class2`.
fn block(path: &str, name: &str) -> String {
    let (kind, n) = name.split_at(name.find(|c: char| c.is_ascii_digit()).expect("number"));
    match (kind, path.ends_with(".py")) {
        ("if", false) => format!("if (x{n}) {{\n  y{n}();\n}} else {{\n  z{n}();\n}}"),
        ("fn", false) => format!("function f{n}() {{\n  q{n}();\n}}"),
        ("const", false) => format!("const k{n} = {n};"),
        ("import", false) => format!("import {{ a{n} }} from './m{n}';"),
        ("class", false) => format!("class C{n} {{\n  m{n}() {{\n    return {n};\n  }}\n}}"),
        ("empty", false) => format!("class E{n} {{\n}}"),
        ("if", true) => format!("if x{n}:\n    y{n}()\nelse:\n    z{n}()"),
        ("fn", true) => format!("def f{n}():\n    q{n}()"),
        ("const", true) => format!("K{n} = {n}"),
        ("import", true) => format!("import m{n}"),
        ("class", true) => format!("class C{n}:\n    def m{n}(self):\n        return {n}"),
        ("empty", true) => format!("class E{n}:\n    pass"),
        _ => panic!("no such block: {name}"),
    }
}

fn file(path: &str, blocks: &str, gap: &str) -> String {
    let blocks: Vec<_> = blocks.split(' ').map(|b| block(path, b)).collect();
    blocks.join(gap) + "\n"
}

/// The blocks of `all` that `text` holds, in its order.
fn order<'a>(path: &str, text: &str, all: &'a str) -> Vec<&'a str> {
    let mut found: Vec<_> = all
        .split(' ')
        .filter_map(|b| {
            let head = block(path, b).lines().next()?.to_owned();
            Some((text.lines().position(|l| l == head)?, b))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, b)| b).collect()
}

/// (gap, base, the side that moves code, the other side, the blocks that all
/// three keep in the order that they must have)
const MOVES: &[(&str, [&str; 3], &str)] = &[
    // The ticket: if4 landed between if2 and class3.
    (
        "\n\n\n",
        [
            "const1 if2 class3 if4",
            "if4 const1 if2 class3",
            "class201 if2 class3 if4",
        ],
        "if4 if2 class3",
    ),
    (
        "\n\n\n",
        [
            "if1 const2 const3 class4",
            "class100 const2 class4 if1 empty101",
            "if1 empty200 const2",
        ],
        "const2 if1",
    ),
    (
        "\n",
        [
            "if1 empty2 empty3 empty5 fn6",
            "if1 empty3 empty5 empty2 fn6",
            "if101 empty2 empty3 fn6 empty100",
        ],
        "empty3 empty2 fn6",
    ),
];

#[test]
fn moved_code_never_lands_where_no_side_has_it() {
    for (gap, [base, x, y], want) in MOVES {
        for path in ["a.ts", "a.py"] {
            for sides in [[base, x, y], [base, y, x]] {
                let [b, o, t] = sides.map(|v| file(path, v, gap));
                if let Some(text) = merge(path, [&b, &o, &t]) {
                    let got = order(path, &text, want);
                    let want: Vec<_> = want.split(' ').collect();
                    assert_eq!(got, want, "{path}: {sides:?}\n{text}");
                }
            }
        }
    }
}

#[test]
fn a_move_beside_other_changes_still_merges() {
    for ([base, x, y], want) in [
        // Only theirs adds, away from the moved function.
        (
            ["fn1 fn2 fn3", "fn2 fn3 fn1", "fn1 fn2 fn101 fn3"],
            "fn2 fn101 fn3 fn1",
        ),
        // Both sides make the same move.
        (
            ["fn1 fn2 fn3", "fn2 fn1 fn3", "fn2 fn1 fn3 fn201"],
            "fn2 fn1 fn3 fn201",
        ),
        // Imports have no order: each side adds one.
        (
            [
                "import1 import2 fn1 fn2",
                "import2 import1 fn1 fn2 fn101",
                "import1 import2 fn201 fn1 fn2",
            ],
            "fn201 fn1 fn2 fn101",
        ),
    ] {
        for path in ["a.ts", "a.py"] {
            for sides in [[base, x, y], [base, y, x]] {
                let [b, o, t] = sides.map(|v| file(path, v, "\n\n"));
                let text =
                    merge(path, [&b, &o, &t]).unwrap_or_else(|| panic!("{path}: {sides:?}"));
                let want: Vec<_> = want.split(' ').collect();
                let got = order(path, &text, &want.join(" ")).join(" ");
                assert_eq!(got, want.join(" "), "{path}: {sides:?}\n{text}");
            }
        }
    }
}

/// (base, the side that moves code, the side that renames `old2` to `new2`,
/// the blocks in the order that they must have), blocks separated by `/`.
const RENAMES: &[(&str, &str, &str, &str)] = &[
    // The ticket: new2 stood below the if, and the move was gone.
    (
        "if (x1) {\n  y1();\n}/const old2 = make2();",
        "const old2 = make2();/function f200() {\n  return 200;\n}/if (x1) {\n  y1();\n}",
        "if (x1) {\n  y1();\n}/const new2 = make2();/call100();",
        "const new2 = make2();/if (x1) {",
    ),
    (
        "if (x1) {\n  y1();\n}/const old2 = make2();",
        "const old2 = make2();/class C200 {\n  m() {}\n}/if (x1) {\n  y1();\n}",
        "if (x1) {\n  y1();\n}/const new2 = make2();/call100();",
        "const new2 = make2();/if (x1) {",
    ),
    // The code that the definition stands after is what moved.
    (
        "function d1() {\n  q1();\n}/class C2 {\n  m2() {}\n}/const old2 = make2();",
        "class C2 {\n  m2() {}\n}/function d1() {\n  q1();\n}/const old2 = make2();/class C200 {\n  m() {}\n}",
        "call101();/function d1() {\n  q1();\n}/class C2 {\n  m2() {}\n}/const new2 = make2();/call100();",
        "class C2 {/function d1() {/const new2 = make2();",
    ),
    // new2 stood between the two functions.
    (
        "function f1() {\n  q1();\n}/function g3() {\n  q3();\n}/const old2 = make2();",
        "function g3() {\n  q3();\n}/function f1() {\n  q1();\n}/const old2 = make2();",
        "function f1() {\n  q1();\n}/function g3() {\n  q3();\n}/const new2 = make2();/call100();",
        "function g3() {/function f1() {/const new2 = make2();",
    ),
    // A function, renamed and edited.
    (
        "call1();/function old2() {\n  q2();\n  return 2;\n}",
        "function old2() {\n  q2();\n  return 2;\n}/function c200() {\n  q200();\n}/call1();",
        "call1();/function new2() {\n  q2();\n  return 3;\n}/const b100 = make100();",
        "function new2() {/call1();",
    ),
];

#[test]
fn a_definition_one_side_renames_keeps_the_other_sides_move() {
    for (base, moves, renames, want) in RENAMES {
        for sides in [[base, moves, renames], [base, renames, moves]] {
            let [b, o, t] = sides.map(|v| v.replace('/', "\n\n") + "\n");
            let Some(text) = merge("a.ts", [&b, &o, &t]) else {
                continue;
            };
            let at = |line: &str| text.lines().position(|l| l == line);
            let places: Vec<_> = want.split('/').map(at).collect();
            let in_order = places.windows(2).all(|w| w[0] < w[1]);
            assert!(in_order && places[0].is_some(), "{sides:?}\n{text}");
        }
    }
}

#[test]
fn a_renamed_definition_beside_other_changes_still_merges() {
    let code = |blocks: &str| blocks.replace('/', "\n\n") + "\n";
    let c = "const old2 = make2();";
    let f = "function f1() {\n  q1();\n}";
    let g = "function g3() {\n  q3();\n}";
    let new = "const new2 = make2();/call100();";
    for (base, moves, renames, want) in [
        // The other side moves nothing.
        (
            format!("{f}/{c}/{g}"),
            format!("import {{ a }} from 'a';/{f}/{c}/{g}"),
            format!("{f}/{new}/{g}"),
            format!("import {{ a }} from 'a';/{f}/{new}/{g}"),
        ),
        // The renamed constant stands where the other side moved it.
        (
            format!("{f}/{c}/{g}"),
            format!("{c}/{f}/{g}"),
            format!("{f}/const new2 = make2();/{g}/call100();"),
            format!("const new2 = make2();/{f}/{g}/call100();"),
        ),
    ] {
        for [o, t] in [[&moves, &renames], [&renames, &moves]] {
            let text = merge("a.ts", [&code(&base), &code(o), &code(t)]);
            assert_eq!(text, Some(code(&want)), "{o}\n{t}");
        }
    }
}
