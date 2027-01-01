//! Top-level code that one side adds keeps its place among the code that both
//! sides keep, also where a definition the other side added takes that code
//! into its unit.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// A file of blocks such as `if1 fn2 const3`, with a blank line between.
fn file(path: &str, blocks: &str) -> String {
    let block = |b: &str| {
        let (kind, n) = b.split_at(b.find(|c: char| c.is_ascii_digit()).expect("number"));
        match (kind, path.ends_with(".py")) {
            ("if", false) => format!("if (x{n}) {{\n  y{n}();\n}} else {{\n  z{n}();\n}}"),
            ("fn", false) => format!("function f{n}() {{\n  q{n}();\n}}"),
            ("const", false) => format!("const k{n} = {n};"),
            ("call", false) => format!("call{n}();"),
            ("if", true) => format!("if x{n}:\n    y{n}()\nelse:\n    z{n}()"),
            ("fn", true) => format!("def f{n}():\n    q{n}()"),
            ("const", true) => format!("K{n} = {n}"),
            ("class", false) => format!("class C{n} {{\n  m{n}() {{\n    return {n};\n  }}\n}}"),
            ("class", true) => format!("class C{n}:\n    def m{n}(self):\n        return {n}"),
            ("call", true) => format!("call{n}()"),
            _ => panic!("no such block: {b}"),
        }
    };
    let blocks: Vec<_> = blocks.split(' ').map(block).collect();
    blocks.join("\n\n") + "\n"
}

/// Whether `text` has the blocks of `side` that it holds in `side`'s order.
fn in_order(path: &str, text: &str, side: &str) -> bool {
    let heads = side.split(' ').map(|b| {
        let block = file(path, b);
        block.lines().next().unwrap_or_default().to_owned()
    });
    let places: Vec<_> = heads
        .filter_map(|head| text.lines().position(|l| l == head))
        .collect();
    places.windows(2).all(|w| w[0] <= w[1])
}

/// Merge base, ours and theirs, given as blocks, both ways: clean, with the
/// blocks `want` and each side's order.
fn clean(blocks: [&str; 3], want: &str) {
    let [base, x, y] = blocks;
    for path in ["a.ts", "a.py"] {
        for sides in [[base, x, y], [base, y, x]] {
            let [b, o, t] = sides.map(|v| file(path, v));
            let text = merge(path, [&b, &o, &t]).unwrap_or_else(|| panic!("{path}: {sides:?}"));
            let lines = |text: &str| {
                let lines = text.lines().filter(|l| !l.is_empty());
                let mut lines: Vec<_> = lines.map(str::to_owned).collect();
                lines.sort();
                lines
            };
            assert_eq!(lines(&text), lines(&file(path, want)), "{path}: {sides:?}");
            let ordered = in_order(path, &text, x) && in_order(path, &text, y);
            assert!(ordered, "{path}: {sides:?}\n{text}");
        }
    }
}

#[test]
fn an_addition_stays_after_loose_code_that_the_other_side_added_before() {
    // The ticket: if3 is in the unit of fn2 in ours, and of fn202 in theirs.
    clean(
        [
            "if1 fn2 if3",
            "if1 const101 fn2 if3 const102",
            "if1 if201 fn2 fn202 if3",
        ],
        "if1 if201 const101 fn2 fn202 if3 const102",
    );
    clean(
        ["fn1 if2", "fn1 if2 fn101", "fn1 fn201 if2"],
        "fn1 fn201 if2 fn101",
    );
}

#[test]
fn an_addition_beside_a_deleted_block_stays_before_the_kept_code() {
    clean(
        [
            "const1 call2",
            "if101 call2",
            "if202 call201 if203 const1 call2",
        ],
        "if101 if202 call201 if203 call2",
    );
}

#[test]
fn a_merge_out_of_order_is_never_clean() {
    for blocks in [
        [
            "if1 call2 call3 call4",
            "class101 if1 call2 call3 call4 class102",
            "if1 if202 call2 call3 call4 if201 const203",
        ],
        [
            "const1 call2",
            "call2 call101",
            "call201 const1 call2 fn202",
        ],
        ["fn1 call2", "if101 call2", "const202 fn1 call2 if201"],
        [
            "call1 const2",
            "const101 call1 class102 const2",
            "call1 fn201",
        ],
        ["fn1 if2", "fn1 class101 if2 class102", "fn1 if2 class201"],
    ] {
        let [base, x, y] = blocks;
        for path in ["a.ts", "a.py"] {
            for sides in [[base, x, y], [base, y, x]] {
                let [b, o, t] = sides.map(|v| file(path, v));
                if let Some(text) = merge(path, [&b, &o, &t]) {
                    let ordered = in_order(path, &text, x) && in_order(path, &text, y);
                    assert!(ordered, "{path}: {sides:?}\n{text}");
                }
            }
        }
    }
}

#[test]
fn a_new_else_is_not_the_deleted_one() {
    // The `else` of if102 is a line of its own, and not the one of if2, which
    // stands before theirs' additions.
    clean(
        [
            "class1 if2",
            "class1 fn101 if102",
            "class1 if2 class202 call201",
        ],
        "class1 fn101 if102 class202 call201",
    );
}

#[test]
fn code_that_a_side_moved_is_no_measure() {
    for path in ["a.ts", "a.py"] {
        let [b, o, t, want] = [
            "fn1 fn2 fn3",
            "fn1 fn2 fn101 fn3",
            "fn2 fn3 fn1",
            "fn2 fn101 fn3 fn1",
        ]
        .map(|v| file(path, v));
        assert_eq!(merge(path, [&b, &o, &t]), Some(want), "{path}");
    }
}
