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
