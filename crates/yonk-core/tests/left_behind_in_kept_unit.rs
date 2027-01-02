//! One side deletes a definition and leaves the loose code after it, which
//! then ends the unit before the deleted one. What the other side adds above
//! the definition must stay above that code.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// Blocks two blank lines apart.
fn file(blocks: &[&str]) -> String {
    blocks.join("\n\n\n") + "\n"
}

/// Merge both ways: the blocks of the right result, or `None` for a conflict.
fn both(why: &str, path: &str, versions: [&[&str]; 3], want: Option<&[&str]>) {
    let [b, x, y] = versions.map(file);
    let want = want.map(file);
    assert_eq!(merge(path, [&b, &x, &y]), want, "{why}");
    assert_eq!(merge(path, [&b, &y, &x]), want, "{why} (swapped)");
}

const P: &str = "def p():\n    w()";
const F3: &str = "def f3():\n    q3()";
const D: &str = "class D:\n    def m(self):\n        mm()";
const K: &str = "K201 = 201";
const K5: &str = "K5 = 5";

#[test]
fn an_added_constant_stays_above_the_code_below_a_deleted_function() {
    both(
        "in place of another constant",
        "a.py",
        [
            &["call1()", "call2()", F3, "call4()", K5],
            &["call1()", "call2()", "call4()", K5],
            &["call1()", "call2()", K, F3, "call4()"],
        ],
        Some(&["call1()", "call2()", K, "call4()"]),
    );
    both(
        "no other constant",
        "a.py",
        [
            &["call1()", "call2()", F3, "call4()", K5],
            &["call1()", "call2()", "call4()", K5],
            &["call1()", "call2()", K, F3, "call4()", K5],
        ],
        Some(&["call1()", "call2()", K, "call4()", K5]),
    );
    both(
        "the file's only definition",
        "a.py",
        [
            &["call1()", F3, "call4()"],
            &["call1()", "call4()"],
            &["call1()", K, F3, "call4()"],
        ],
        Some(&["call1()", K, "call4()"]),
    );
}

#[test]
fn an_added_statement_stays_above_it_too() {
    both(
        "a block",
        "a.py",
        [
            &["call1()", P, D, "call4()", K5],
            &["call1()", P, "call4()", K5],
            &["call1()", P, "if flag:\n    run()", D, "call4()", K5],
        ],
        Some(&["call1()", P, "if flag:\n    run()", "call4()", K5]),
    );
}

#[test]
fn after_a_definition() {
    for added in [
        K,
        "def g():\n    z()",
        "class G:\n    def n(self):\n        nn()",
    ] {
        for deleted in [F3, D] {
            both(
                added,
                "a.py",
                [
                    &["call1()", P, deleted, "call4()", K5],
                    &["call1()", P, "call4()", K5],
                    &["call1()", P, added, deleted, "call4()", K5],
                ],
                Some(&["call1()", P, added, "call4()", K5]),
            );
        }
    }
}

#[test]
fn typescript() {
    let p = "function p() {\n  w();\n}";
    let g = "function g() {\n  z();\n}";
    let class = "class D {\n  m() {\n    mm();\n  }\n\n  n() {\n    nn();\n  }\n}";
    let k = "const K = 1;";
    for (before, added, deleted) in [(p, g, class), (p, class, g), (class, g, p), (p, k, g)] {
        both(
            added,
            "a.ts",
            [
                &["a();", before, deleted, "b(K);"],
                &["a();", before, "b(K);"],
                &["a();", before, added, deleted, "b(K);"],
            ],
            Some(&["a();", before, added, "b(K);"]),
        );
    }
}

#[test]
fn two_deleted_definitions() {
    let base: &[&str] = &["call1()", P, F3, "call4()", D, "call5()", K5];
    let deleted: &[&str] = &["call1()", P, "call4()", "call5()", K5];
    both(
        "above both",
        "a.py",
        [
            base,
            deleted,
            &["call1()", P, K, F3, "call4()", D, "call5()", K5],
        ],
        Some(&["call1()", P, K, "call4()", "call5()", K5]),
    );
    both(
        "between them",
        "a.py",
        [
            base,
            deleted,
            &["call1()", P, F3, "call4()", K, D, "call5()", K5],
        ],
        Some(&["call1()", P, "call4()", K, "call5()", K5]),
    );
}

#[test]
fn code_that_is_already_in_place() {
    both(
        "added below it",
        "a.py",
        [
            &["call1()", P, F3, "call4()", K5],
            &["call1()", P, "call4()", K5],
            &["call1()", P, F3, "call4()", K, K5],
        ],
        Some(&["call1()", P, "call4()", K, K5]),
    );
    both(
        "the code went with the function",
        "a.py",
        [
            &["call1()", P, F3, "call4()", K5],
            &["call1()", P, K5],
            &["call1()", P, K, F3, "call4()", K5],
        ],
        Some(&["call1()", P, K, K5]),
    );
}

/// What the side left is not what base had there, so the merge can't tell
/// where it belongs.
#[test]
fn changed_code_conflicts() {
    both(
        "edited by the side that deletes",
        "a.py",
        [
            &["call1()", P, F3, "call4()", K5],
            &["call1()", P, "call4(1)", K5],
            &["call1()", P, K, F3, "call4()", K5],
        ],
        None,
    );
    both(
        "edited by the side that adds",
        "a.py",
        [
            &["call1()", P, F3, "call4()", K5],
            &["call1()", P, "call4()", K5],
            &["call1()", P, K, F3, "call4(1)", K5],
        ],
        None,
    );
}

/// The side without a definition left nothing from below the deleted one: the
/// other side's leftover `q3()` must not come back.
#[test]
fn a_header_alone_with_nothing_left_behind() {
    let base = "call1()\ncall2()\ndef f3():\n    q3()\n    r3()\n";
    let other = "call1()\ndef g():\n    z()\n    y()\n    q3()\n";
    let deleted = "call1()\ncall2()\n";
    assert_eq!(merge("a.py", [base, deleted, other]), None);
    assert_eq!(merge("a.py", [base, other, deleted]), None);
}

/// Each side's own additions keep their order, and where they can't both, the
/// merge conflicts.
#[test]
fn both_sides_add() {
    let base = file(&["call1()", P, F3, "call4()", K5]);
    let x = file(&["call1()", P, "call4()", "M = 1", K5]);
    let y = file(&["call1()", P, K, F3, "call4()", K5]);
    let want = file(&["call1()", P, K, "call4()", "M = 1", K5]);
    assert_eq!(merge("a.py", [&base, &x, &y]).as_ref(), Some(&want));
    assert_eq!(merge("a.py", [&base, &y, &x]), Some(want));
}

#[test]
fn crlf() {
    let blocks: [&[&str]; 4] = [
        &["call1()", F3, "call4()", K5],
        &["call1()", "call4()", K5],
        &["call1()", K, F3, "call4()", K5],
        &["call1()", K, "call4()", K5],
    ];
    let [b, x, y, want] = blocks.map(|v| file(v).replace('\n', "\r\n"));
    assert_eq!(merge("a.py", [&b, &x, &y]).as_ref(), Some(&want));
    assert_eq!(merge("a.py", [&b, &y, &x]), Some(want));
}
