//! A top-level statement that one side deletes and the other moves never
//! merges clean with the moved copy in it: the delete would be lost. Nor does
//! a constant that the other side renamed, whatever statement it added or
//! removed next to it.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// The file in `path`'s language made of `blocks`, `gap` blank lines apart:
/// digits are calls, `L` is a call over several lines, `I` an `if` block,
/// `E` that block with other code in it, `K` is a constant, `J` and `H` are `K`
/// renamed, `N` is another constant, `D` is a constant over several lines and
/// `B` is `D` renamed, `f g` are functions and `C` is an empty class.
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
            ("J", false) => "const most = 5;".into(),
            ("J", true) => "most = 5".into(),
            ("H", false) => "const top = 5;".into(),
            ("H", true) => "top = 5".into(),
            ("N", false) => "const size = 7;".into(),
            ("N", true) => "size = 7".into(),
            ("D" | "B", _) => {
                let (word, end) = if py { ("", "") } else { ("const ", ";") };
                let name = if id == "D" { "ports" } else { "doors" };
                format!("{word}{name} = [\n    80,\n    443,\n]{end}")
            }
            ("C", false) => "class Empty {\n}".into(),
            ("C", true) => "class Empty:\n    pass".into(),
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

/// What is left of a conflicted `text` with ours' or theirs' side of each
/// conflict, without the blank lines.
fn pick(text: &str, ours: bool) -> Vec<&str> {
    let mut out = Vec::new();
    let mut part = ' ';
    for line in text.lines() {
        match line.get(..7) {
            Some("<<<<<<<") => part = 'o',
            Some("|||||||") => part = 'b',
            Some("=======") => part = 't',
            Some(">>>>>>>") => part = ' ',
            _ if line.trim().is_empty() => {}
            _ if part == ' ' || part == if ours { 'o' } else { 't' } => out.push(line),
            _ => {}
        }
    }
    out
}

#[test]
fn a_renamed_constant_the_other_side_deleted_conflicts() {
    for blocks in [
        // The renaming side adds a statement or removes one.
        ["C K", "C", "C J 3"],
        ["f K", "f", "f J 3"],
        ["f K g", "f g", "f J 3 g"],
        ["K g", "g", "J 3 g"],
        ["1 K g", "1 g", "1 J 3 g"],
        ["f K N g", "f N g", "f J 3 N g"],
        ["f K 3 g", "f g", "f J g"],
        ["f D g", "f g", "f B 3 4 5 g"],
        // Both sides renamed it.
        ["f K g", "f H g", "f J 3 g"],
    ] {
        each(blocks, |path, gap, got| {
            let MergeOutcome::Conflict { merged, .. } = &got else {
                panic!(
                    "{path}, {gap} blank lines: {blocks:?} merged {:?}",
                    got.text()
                );
            };
            // Not compared: a conflict below an empty class can hold the
            // class's `}` again, also without a rename, and one of two new
            // names can stand outside the markers.
            if blocks[0].contains('C') || blocks[1].contains('H') {
                return;
            }
            // Each side of the conflict is that side's file.
            let mut picks = [true, false].map(|ours| pick(merged, ours));
            let [_, o, t] = blocks.map(|v| file(path, v, 0));
            let mut want = [&o, &t].map(|v| v.lines().collect::<Vec<_>>());
            picks.sort();
            want.sort();
            assert_eq!(picks, want, "{path}, {gap} blank lines: {blocks:?}");
        });
    }
}

#[test]
fn a_conflict_that_has_the_renamed_constant_in_it_stays_as_it_is() {
    // Forced, the conflict would hold the call `1`, which is below it too.
    let blocks = ["K 1", "1 2", "J 3 1 4"];
    each(blocks, |path, gap, got| {
        assert!(matches!(got, MergeOutcome::Conflict { .. }));
        let mut picks = [true, false].map(|ours| pick(got.text(), ours));
        let [_, o, t] = blocks.map(|v| file(path, v, 0));
        let mut want = [&o, &t].map(|v| v.lines().collect::<Vec<_>>());
        picks.sort();
        want.sort();
        assert_eq!(picks, want, "{path}, {gap} blank lines:\n{}", got.text());
    });
}

#[test]
fn another_constant_in_the_place_of_a_deleted_one_stays() {
    for (blocks, want) in [
        // Another name and another value: nothing says that it is the old one.
        (["f K g", "f g", "f N 3 g"], "f N 3 g"),
        // Both sides renamed it alike.
        (["f K g", "f J g", "f J 3 g"], "f J 3 g"),
        // Renamed only.
        (["f K g 1", "f K g 1 2", "f J 3 g 1"], "f J 3 g 1 2"),
    ] {
        each(blocks, |path, gap, got| {
            let want = MergeOutcome::Clean(file(path, want, gap));
            assert_eq!(got, want, "{path}, {gap} blank lines: {blocks:?}");
        });
    }
}

#[test]
fn the_conflict_on_a_renamed_constant_is_git_s_where_its_own_is_broken() {
    for [base, renamed, deleted] in [
        // Merged unit by unit, the deleted class leaves its closer behind.
        [
            "const a = 1;\n\n\nclass E {\n}\n\n\nconst k = 2;\n",
            "const j = 2;\n",
            "const a = 1;\n\n\nclass E {\n}\n",
        ],
        // The closer of the class above the constant is in its unit.
        [
            "class A {\n}\n\ncall1();\n\nconst k = 2;\n",
            "call1();\n\nclass B {\n}\n\nconst j = 2;\n",
            "class A {\n}\n\ncall1();\n",
        ],
    ] {
        for (ours, theirs) in [(renamed, deleted), (deleted, renamed)] {
            let got = merge("x.ts", [base, ours, theirs]);
            assert!(matches!(got, MergeOutcome::Conflict { .. }));
            for side in [true, false] {
                let text = pick(got.text(), side).join("\n");
                let (open, close) = (text.matches('{').count(), text.matches('}').count());
                assert_eq!(open, close, "{}", got.text());
                let has = |s: &str| text.contains(s);
                let renames = (side && ours == renamed) || (!side && theirs == renamed);
                assert_eq!(has("const j"), renames, "{}", got.text());
            }
        }
    }
}
