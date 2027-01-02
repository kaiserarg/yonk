//! A statement that one side adds below a definition doesn't come out above
//! it when the other side moves the code around the two.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// A file of blocks such as `f i z C`, with two blank lines between.
fn file(blocks: &str, python: bool) -> String {
    let block = |b: &str| match (b, python) {
        ("f", true) => "def f1():\n    return None".to_owned(),
        ("g", true) => "def g1():\n    return 1".to_owned(),
        ("i", true) => "if ready:\n    init()".to_owned(),
        ("i2", true) => "if ready:\n    init()\n    more()".to_owned(),
        ("j", true) => "if other:\n    start()".to_owned(),
        ("i3", true) => "if ready and other:\n    init()".to_owned(),
        ("z", true) => "if ready:\n    z6()".to_owned(),
        ("f", false) => "function f1() {\n  return null;\n}".to_owned(),
        ("g", false) => "function g1() {\n  return 1;\n}".to_owned(),
        ("i", false) => "if (ready) {\n  init();\n}".to_owned(),
        ("i2", false) => "if (ready) {\n  init();\n  more();\n}".to_owned(),
        ("j", false) => "if (other) {\n  start();\n}".to_owned(),
        ("i3", false) => "if (ready && other) {\n  init();\n}".to_owned(),
        ("z", false) => "if (ready) {\n  z6();\n}".to_owned(),
        (c, true) => format!("class {c}:\n    def m{c}(self):\n        return '{c}'"),
        (c, false) => format!("class {c} {{\n  m{c}() {{\n    return '{c}';\n  }}\n}}"),
    };
    blocks.split(' ').map(block).collect::<Vec<_>>().join("\n\n\n") + "\n"
}

fn merge(blocks: [&str; 3], python: bool) -> Option<String> {
    let path = if python { "a.py" } else { "a.ts" };
    let [b, o, t] = blocks.map(|v| file(v, python));
    match merge_files(Path::new(path), &b, &o, &t, &MergeOptions::default()).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

#[test]
fn a_statement_added_below_a_function_never_ends_up_above_it() {
    // Base, the side that adds `z` below `f`, and the one that moves code.
    let cases = [
        ["f i i C D", "f z i i D", "i f i C D"],
        ["f i i C D", "f z i i C D", "i f i C D"],
        ["f i j C D", "f z i j D", "i f j C D"],
        ["f i C D", "f z i C D", "i f C D"],
        ["f j C D", "f j z C D", "j f C D"],
    ];
    for [base, adds, moves] in cases {
        for python in [true, false] {
            for sides in [[base, adds, moves], [base, moves, adds]] {
                let Some(text) = merge(sides, python) else {
                    continue;
                };
                let at = |what| text.find(what).expect(what);
                assert!(at("z6()") > at("f1()"), "{sides:?}:\n{text}");
            }
        }
    }
}

#[test]
fn a_statement_that_keeps_its_place_still_merges() {
    let cases = [
        // No definition moved past it.
        (["f i C D", "f z i C D", "f i D C"], "f z i D C"),
        (["f i i C D", "f z i i C D", "f i i D"], "f z i i D"),
        // The function went below the code on both sides of the statement.
        (["f C D E", "f C z D E", "C D f E"], "C z D f E"),
        // Two functions change places: it stays below both.
        (["f g C D", "f z g C D", "g f C D"], "g f z C D"),
    ];
    for ([base, adds, moves], want) in cases {
        for python in [true, false] {
            for sides in [[base, adds, moves], [base, moves, adds]] {
                assert_eq!(merge(sides, python), Some(file(want, python)), "{sides:?}");
            }
        }
    }
}

#[test]
fn an_edit_goes_up_with_the_statement_that_the_other_side_moved() {
    for edited in ["i2", "i3"] {
        let adds = format!("f {edited} C D");
        let want = file(&format!("{edited} f C D"), true);
        for sides in [["f i C D", &adds, "i f C D"], ["f i C D", "i f C D", &adds]] {
            assert_eq!(merge(sides, true).as_ref(), Some(&want), "{sides:?}");
        }
    }
}
