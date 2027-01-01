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
            // A constant under its first and its second name.
            ("old", false) => format!("const old{n} = make{n}();"),
            ("new", false) => format!("const new{n} = make{n}();"),
            ("old", true) => format!("OLD{n} = make{n}()"),
            ("new", true) => format!("NEW{n} = make{n}()"),
            ("if", true) => format!("if x{n}:\n    y{n}()\nelse:\n    z{n}()"),
            ("fn", true) => format!("def f{n}():\n    q{n}()"),
            ("const", true) => format!("K{n} = {n}"),
            ("class", false) => format!("class C{n} {{\n  m{n}() {{\n    return {n};\n  }}\n}}"),
            ("class", true) => format!("class C{n}:\n    def m{n}(self):\n        return {n}"),
            ("empty", false) => format!("class E{n} {{}}"),
            ("empty", true) => format!("class E{n}:\n    pass"),
            ("call", true) => format!("call{n}()"),
            _ => panic!("no such block: {b}"),
        }
    };
    let blocks: Vec<_> = blocks.split(' ').map(block).collect();
    blocks.join("\n\n") + "\n"
}

/// Whether `text` has the blocks of `side` that it holds in `side`'s order. A
/// constant counts under either of its names: the other side may have renamed it.
fn in_order(path: &str, text: &str, side: &str) -> bool {
    let place = |block: &str| {
        let block = file(path, block);
        text.lines().position(|l| Some(l) == block.lines().next())
    };
    let places: Vec<_> = side
        .split(' ')
        .filter_map(|b| place(b).or_else(|| place(&b.replace("old", "new"))))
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

/// Merge base and the two sides, given as blocks, both ways: a clean result
/// has each side's order.
fn never_out_of_order(path: &str, [base, x, y]: [&str; 3]) {
    for sides in [[base, x, y], [base, y, x]] {
        let [b, o, t] = sides.map(|v| file(path, v));
        if let Some(text) = merge(path, [&b, &o, &t]) {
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
        // Both rename the constant.
        ["old1", "new1 call2", "call3 new1"],
        // Found by random merges.
        ["old1", "new1 if100", "call200 new1 fn201"],
        ["if1 old2", "if1 const100 old2", "fn200 if1 new2 call201"],
    ] {
        for path in ["a.ts", "a.py"] {
            never_out_of_order(path, blocks);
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

#[test]
fn an_addition_stays_on_its_side_of_a_constant_the_other_side_renames() {
    // The ticket.
    clean(["old1", "new1 call2", "call3 old1"], "call3 new1 call2");
    clean(["old1", "call2 new1", "old1 call3"], "call2 new1 call3");
    clean(
        ["fn1 old1", "fn1 new1 call2", "fn1 call3 old1"],
        "fn1 call3 new1 call2",
    );
}

#[test]
fn a_renamed_constant_beside_additions_on_one_side_of_it_is_clean() {
    clean(
        [
            "old1 call2 call3",
            "new1 call2 call3 call4",
            "old1 call5 call2 call3",
        ],
        "new1 call5 call2 call3 call4",
    );
}

#[test]
fn a_class_added_last_stays_below_code_in_the_unit_of_an_added_class() {
    // The ticket: if2 is in the unit of fn1 in base, and of class201 in the
    // version that adds it. Both classes have members.
    clean(
        ["fn1 if2 if3", "fn1 if2 if3 class101", "fn1 class201 if2"],
        "fn1 class201 if2 class101",
    );
    clean(
        [
            "fn1 if2 if3",
            "fn1 if2 if3 class101 class102",
            "fn1 class201 class202 if2",
        ],
        "fn1 class201 class202 if2 class101 class102",
    );
    // No order of whole units is right: theirs adds on both sides of if2.
    let [b, o, t] = [
        "fn1 if2 if3",
        "fn1 class201 if2",
        "fn1 class101 if2 if3 class102",
    ]
    .map(|v| file("a.ts", v));
    if let Some(text) = merge("a.ts", [&b, &o, &t]) {
        assert!(in_order("a.ts", &text, "fn1 class201 if2"), "{text}");
        assert!(in_order("a.ts", &text, "fn1 class101 if2 class102"), "{text}");
    }
}

#[test]
fn one_sides_additions_keep_their_place_beside_what_the_other_deletes() {
    for blocks in [
        // The ticket: the constant came out above call1.
        ["call1 class2", "call1 const100 class2", "call1"],
        // And below the code that it stands above.
        ["if1 fn2 call3", "if1 const100 fn2 call3", "call3"],
        ["fn1 fn2 call3", "fn1 const100 fn2 call3", "fn1 call3"],
        ["fn1 class2 call3", "fn1 empty100 class2 call3", "fn1 call3"],
    ] {
        for path in ["a.ts", "a.py"] {
            never_out_of_order(path, blocks);
        }
    }
}

#[test]
fn one_sides_additions_stay_clean_away_from_what_the_other_deletes() {
    clean(
        [
            "call1 class2 fn3 call4",
            "call1 class2 fn3 const100 call4 fn101",
            "call1 fn3 call4",
        ],
        "call1 fn3 const100 call4 fn101",
    );
}

/// Merge base and the two sides, as blocks, both ways: clean, as `want`, in
/// TypeScript and Python (see [`functions`]).
fn becomes([base, x, y, want]: [&str; 4]) {
    for path in ["a.ts", "a.py"] {
        let [b, x, y, want] = [base, x, y, want].map(|v| functions(path, v));
        for sides in [[&b, &x, &y], [&b, &y, &x]] {
            let text = merge(path, sides.map(|v| v.as_str()));
            assert_eq!(text.as_ref(), Some(&want), "{path}: {sides:?}");
        }
    }
}

/// A file of blocks such as `f1 f2=g2 f3(a) const4`: a function may have
/// another name than its number says (after `=`) and a parameter.
fn functions(path: &str, blocks: &str) -> String {
    let blocks = blocks.split(' ').map(|b| {
        let Some(rest) = b.strip_prefix('f').filter(|r| !r.starts_with('n')) else {
            return file(path, b);
        };
        let (rest, params) = rest.split_once('(').unwrap_or((rest, ")"));
        let named = format!("f{rest}");
        let (n, name) = rest.split_once('=').unwrap_or((rest, &named));
        if path.ends_with(".py") {
            format!("def {name}({params}:\n    a = q{n}()\n    b = r{n}()\n    return a + b\n")
        } else {
            format!("function {name}({params} {{\n  const a = q{n}();\n  const b = r{n}();\n  return a + b;\n}}\n")
        }
    });
    blocks.collect::<Vec<_>>().join("\n")
}

#[test]
fn a_renamed_or_edited_definition_goes_where_the_other_side_moved_it() {
    for changed in ["f2=g2", "f2(a)"] {
        for [base, x, y, want] in [
            ["f1 f2", "f1 F", "f2 f1", "F f1"],
            ["f1 f2", "F f1", "f2 f1", "F f1"],
            ["f1 f2 f3", "f1 F f3", "f2 f1 f3", "F f1 f3"],
            ["f1 f2 f3", "f1 F f3", "f1 f3 f2", "f1 f3 F"],
            // With an unrelated addition on one side, and on each.
            ["f1 f2 f3", "f1 F f3 const100", "f2 f1 f3", "F f1 f3 const100"],
            [
                "f1 f2 f3 f4 f5",
                "f1 F f3 f4 f100 f5",
                "f2 f1 f3 f200 f4 f5",
                "F f1 f3 f200 f4 f100 f5",
            ],
            // Each changed definition is the other's neighbour.
            ["f1 f2", "f1 F", "f2 f1(b)", "F f1(b)"],
        ] {
            becomes([base, x, y, want].map(|v| v.replace('F', changed)).each_ref().map(String::as_str));
        }
    }
}

#[test]
fn an_addition_beside_a_renamed_definition_is_still_checked() {
    // The other side moved the code that the additions stand beside: call100
    // came out below if101, which the same side added after it.
    for x in [
        "f1=g1 call100 f2 if101",
        "f1(a) call100 f2 if101",
        "f1 call100 f2=g2 if101",
        "f1 call100 f2(a) if101",
    ] {
        for path in ["a.ts", "a.py"] {
            let [b, x, y] = ["f1 f2", x, "f2 f1"].map(|v| functions(path, v));
            for sides in [[&b, &x, &y], [&b, &y, &x]] {
                if let Some(text) = merge(path, sides.map(|v| v.as_str())) {
                    let ordered = in_order(path, &text, "call100 if101");
                    assert!(ordered, "{path}: {sides:?}\n{text}");
                }
            }
        }
    }
}

#[test]
fn an_addition_above_a_renamed_function_is_never_below_it() {
    for [base, x, y] in [
        ["f3", "f3=g3 if101", "f201 f3 f200"],
        ["f3", "f3=g3 if101", "call201 f3 f200"],
        [
            "const1 if2 f3",
            "const1 call100 if2 f3=g3 if101",
            "const1 if2 f201 f3 f200",
        ],
    ] {
        for path in ["a.ts", "a.py"] {
            let [b, x, y] = [base, x, y].map(|v| functions(path, v));
            for sides in [[&b, &x, &y], [&b, &y, &x]] {
                if let Some(text) = merge(path, sides.map(|v| v.as_str())) {
                    let at = |head: &str| text.lines().position(|l| l.contains(head));
                    let above = at("f201(").or_else(|| at("call201(")).expect("added");
                    let renamed = at("g3(").expect("renamed");
                    assert!(above < renamed, "{path}: {sides:?}\n{text}");
                }
            }
        }
    }
}

#[test]
fn a_renamed_constant_that_moved_past_moved_code_is_no_measure() {
    becomes([
        "if1 call2 old3",
        "call100 call2 new3 if1",
        "if1 call2 const200 old3",
        "call100 call2 new3 if1 const200",
    ]);
}
