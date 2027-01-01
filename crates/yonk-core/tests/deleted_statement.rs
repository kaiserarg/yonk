//! A top-level statement that one side deletes and the other moves never
//! merges clean with the moved copy in it: the delete would be lost.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// The file in `path`'s language made of `blocks`, `gap` blank lines apart:
/// digits are calls, `L` is a call over several lines, `I` an `if` block,
/// `E` that block with other code in it, `K` is a constant, and `f g` are
/// functions.
fn file(path: &str, blocks: &str, gap: usize) -> String {
    let py = path.ends_with(".py");
    let out: Vec<String> = blocks
        .split_whitespace()
        .map(|id| match (id, py) {
            ("L", false) => "setup({\n  port: 80,\n  host: \"a\",\n});".into(),
            ("L", true) => "setup(\n    port=80,\n    host=\"a\",\n)".into(),
            ("I", false) => "if (debug) {\n  trace(1);\n}".into(),
            ("I", true) => "if debug:\n    trace(1)".into(),
            ("K", false) => "const limit = 5;".into(),
            ("K", true) => "limit = 5".into(),
            ("E", false) => "if (debug) {\n  trace(2);\n}".into(),
            ("E", true) => "if debug:\n    trace(2)".into(),
            ("f" | "g", false) => format!("function {id}() {{\n  return \"{id}\";\n}}"),
            ("f" | "g", true) => format!("def {id}():\n    return \"{id}\""),
            (_, false) => format!("call{id}();"),
            (_, true) => format!("call{id}()"),
        })
        .collect();
    format!("{}\n", out.join(&"\n".repeat(gap + 1)))
}

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> MergeOutcome {
    merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()).expect("merge")
}

/// Calls `check` with the three versions, in both languages, with one and two
/// blank lines between the blocks, and with the sides swapped.
fn each(blocks: [&str; 3], check: impl Fn(&str, usize, MergeOutcome)) {
    for path in ["x.ts", "x.js", "x.py"] {
        for gap in [0, 1, 2] {
            let [b, o, t] = blocks.map(|v| file(path, v, gap));
            check(path, gap, merge(path, [&b, &o, &t]));
            check(path, gap, merge(path, [&b, &t, &o]));
        }
    }
}

#[test]
fn a_moved_statement_the_other_side_deleted_conflicts() {
    for blocks in [
        ["1 2", "2", "2 1"],
        ["1 2 3", "2 3", "2 3 1"],
        ["1 2 3", "1 2", "3 1 2"],
        ["f 1 2", "f 2", "f 2 1"],
        ["1 f", "f", "f 1"],
        ["f 1 g 2", "f g 2", "f g 2 1"],
        ["L 1 2", "1 2", "1 2 L"],
        ["I f 1", "f 1", "f 1 I"],
        ["1 2 K 3 4 I", "1 2 3 4 I", "1 2 3 4 K I"],
        // Edited, not deleted: the edit must not be lost either.
        ["I f 1", "E f 1", "f 1 I"],
    ] {
        each(blocks, |path, gap, got| {
            // The edit may also be made in the moved copy.
            let edited = matches!(&got, MergeOutcome::Clean(text)
                if blocks[1].contains('E') && *text == file(path, "f 1 E", gap));
            assert!(
                edited || matches!(got, MergeOutcome::Conflict { .. }),
                "{path}, {gap} blank lines: {blocks:?} merged {:?}",
                got.text()
            );
        });
    }
}

#[test]
fn a_deleted_statement_that_nobody_moved_stays_deleted() {
    for (blocks, want) in [
        (["1 f 2", "f 2", "1 f 2 3"], "f 2 3"),
        (["f 1 g 2 3", "f g 2 3", "f 1 g 2 3 4"], "f g 2 3 4"),
        // The same move or delete on both sides is no clash.
        (["1 2 3", "2 3", "2 3"], "2 3"),
        (["1 2 3", "2 3 1", "2 3 1"], "2 3 1"),
        // Only moved.
        (["1 2 3 f", "2 3 1 f", "1 2 3 f"], "2 3 1 f"),
    ] {
        each(blocks, |path, gap, got| {
            let want = MergeOutcome::Clean(file(path, want, gap));
            assert_eq!(got, want, "{path}, {gap} blank lines: {blocks:?}");
        });
    }
}

#[test]
fn a_statement_with_a_copy_left_is_not_taken_for_a_deleted_one() {
    // Ours deletes one of two equal calls: the other one may stay.
    each(["1 f 1 g", "f 1 g", "1 f 1 g 2"], |path, gap, got| {
        let want = MergeOutcome::Clean(file(path, "f 1 g 2", gap));
        assert_eq!(got, want, "{path}, {gap} blank lines");
    });
}

#[test]
fn a_statement_that_was_only_laid_out_anew_is_not_deleted() {
    let base = "setup({ a: 1, b: 2 });\n\nfunction f() {\n  return 1;\n}\n\ncall1();\n";
    let ours = base.replace("setup({ a: 1, b: 2 });", "setup({\n  a: 1, b: 2\n});");
    let theirs = base.replace("return 1", "return 2");
    let want = ours.replace("return 1", "return 2");
    for sides in [[base, &ours, &theirs], [base, &theirs, &ours]] {
        assert_eq!(merge("x.ts", sides), MergeOutcome::Clean(want.clone()));
    }
}
