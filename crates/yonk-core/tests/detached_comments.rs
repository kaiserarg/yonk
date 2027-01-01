//! One side puts code between a definition and the comment right above it, so
//! the comment is no longer the definition's. What the other side did to that
//! comment must not be lost: it may not come back, and may not be doubled.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

/// (path, definition before, the comment's line, definition below it, code
/// one side adds between the two, code the other side adds there).
const FILES: [(&str, &str, &str, &str, &str, &str); 7] = [
    (
        "a.ts",
        "export function f0() {\n  return 0;\n}\n\n",
        "// note 1\n",
        "export function f1() {\n  return 1;\n}\n",
        "class C100 {\n  m() {\n    return 100;\n  }\n}\n\n",
        "const w = 1;\n\n",
    ),
    (
        "a.ts",
        "export function f0() {\n  return 0;\n}\n\n",
        "/**\n * note 1\n */\n",
        "export function f1() {\n  return 1;\n}\n",
        "class C100 {\n  m() {\n    return 100;\n  }\n}\n\n",
        "const w = 1;\n\n",
    ),
    (
        "a.py",
        "def f0():\n    return 0\n\n\n",
        "# note 1\n",
        "class C2:\n    def m(self):\n        return 2\n",
        "if x:\n    z()\n",
        "y()\n",
    ),
    (
        "a.go",
        "package p\n\nfunc F0() int {\n\treturn 0\n}\n\n",
        "// note 1\n",
        "func F1() int {\n\treturn 1\n}\n",
        "type C struct {\n\ta int\n}\n\n",
        "var w = 1\n\n",
    ),
    (
        "a.rs",
        "fn f0() -> i32 {\n    0\n}\n\n",
        "// note 1\n",
        "fn f1() -> i32 {\n    1\n}\n",
        "struct C {\n    a: i32,\n}\n\n",
        "const W: i32 = 1;\n\n",
    ),
    (
        "A.java",
        "class F0 {\n  int m() {\n    return 0;\n  }\n}\n\n",
        "// note 1\n",
        "class F1 {\n  int m() {\n    return 1;\n  }\n}\n",
        "class C {\n  int m() {\n    return 2;\n  }\n}\n\n",
        "interface W {\n  int w();\n}\n\n",
    ),
    (
        "A.cs",
        "class F0 {\n  int m() {\n    return 0;\n  }\n}\n\n",
        "// note 1\n",
        "class F1 {\n  int m() {\n    return 1;\n  }\n}\n",
        "class C {\n  int m() {\n    return 2;\n  }\n}\n\n",
        "interface W {\n  int w();\n}\n\n",
    ),
];

/// Conflict, or a clean text with the note `want` times.
fn assert_notes(what: &str, got: [Option<String>; 2], want: usize) {
    for (order, text) in got.into_iter().enumerate() {
        if let Some(text) = text {
            let notes = text.matches("note 1").count();
            assert_eq!(notes, want, "{what}, order {order}\n{text}");
        }
    }
}

#[test]
fn a_comment_the_other_side_deleted_or_reworded_stays_away() {
    for (path, before, note, def, added, other) in FILES {
        let base = format!("{before}{note}{def}");
        for gap in ["", "\n"] {
            let ours = format!("{before}{note}{gap}{added}{def}");
            let reworded = note.replace("note 1", "remark");
            for (what, theirs) in [
                ("deleted", format!("{before}{def}")),
                ("replaced", format!("{before}{other}{def}")),
                ("reworded", format!("{before}{reworded}{def}")),
                ("replaced, reworded", format!("{before}{other}{reworded}{def}")),
            ] {
                let got = merge(path, &base, &ours, &theirs);
                assert_notes(&format!("{path} {what} {gap:?}"), got, 0);
            }
        }
    }
}

/// The same for a comment between an attribute and its definition.
#[test]
fn a_comment_below_an_attribute_stays_away_too() {
    let f0 = "fn f0() {\n    a();\n}\n\n";
    let f1 = "fn f1() {\n    b();\n}\n";
    let base = format!("{f0}#[test]\n// note 1\n{f1}");
    let ours = format!("{f0}#[test]\n// note 1\nfn f2() {{\n    c();\n}}\n\n#[test]\n{f1}");
    for (what, note) in [("deleted", ""), ("reworded", "// remark\n")] {
        let theirs = format!("{f0}#[test]\n{note}{f1}");
        assert_notes(what, merge("a.rs", &base, &ours, &theirs), 0);
    }
}

#[test]
fn a_comment_both_sides_cut_off_is_there_once() {
    for (path, before, note, def, added, other) in FILES {
        let base = format!("{before}{note}{def}");
        for [x, y] in [["", ""], ["\n", ""], ["", "\n"], ["\n", "\n"]] {
            let ours = format!("{before}{note}{x}{added}{def}");
            let theirs = format!("{before}{note}{y}{other}{def}");
            let got = merge(path, &base, &ours, &theirs);
            assert_notes(&format!("{path} {x:?} {y:?}"), got, 1);
        }
    }
}

#[test]
fn what_the_other_side_does_elsewhere_still_merges() {
    for (path, before, note, def, added, _) in FILES {
        // The note is there a second time, or the other side adds it again.
        let last = def.replace('1', "7").replace("C2", "C7");
        for twice in [false, true] {
            let end = |keep: bool| format!("\n\n{}{last}", if keep { note } else { "" });
            let base = format!("{before}{note}{def}{}", end(twice));
            let ours = format!("{before}{note}\n{added}{def}{}", end(twice));
            let theirs = format!("{before}{note}{def}{}", end(!twice));
            let want = format!("{before}{note}\n{added}{def}{}", end(!twice));
            for got in merge(path, &base, &ours, &theirs) {
                assert_eq!(got.as_ref(), Some(&want), "{path} {twice}");
            }
        }
    }
}

#[test]
fn a_comment_deleted_above_two_definitions_stays_away() {
    for (path, before, note, def, added, _) in FILES {
        // The same note above both definitions; only the second is cut off.
        let (head, first) = match before.strip_prefix("package p\n\n") {
            Some(first) => ("package p\n\n", first),
            None => ("", before),
        };
        let base = format!("{head}{note}{first}{note}{def}");
        let ours = format!("{head}{first}{def}");
        for gap in ["", "\n"] {
            let theirs = format!("{head}{note}{first}{note}{gap}{added}{def}");
            let got = merge(path, &base, &ours, &theirs);
            assert_notes(&format!("{path} {gap:?}"), got, 0);
        }
    }
}

/// How often "note 1" can be in the file once every conflict of `text` is
/// settled by picking a side: the fewest and the most.
fn notes_left(text: &str) -> [usize; 2] {
    let (mut outside, mut low, mut high) = (0, 0, 0);
    let mut picks = [0; 2];
    let mut side = None;
    for line in text.lines() {
        match line.get(..7) {
            Some("<<<<<<<") => (side, picks) = (Some(0), [0; 2]),
            Some("|||||||") => side = Some(2),
            Some("=======") => side = Some(1),
            Some(">>>>>>>") => {
                side = None;
                low += picks[0].min(picks[1]);
                high += picks[0].max(picks[1]);
            }
            _ if !line.contains("note 1") => {}
            _ => match side {
                None => outside += 1,
                Some(pick) => picks.iter_mut().skip(pick).take(1).for_each(|n| *n += 1),
            },
        }
    }
    [outside + low, outside + high]
}

/// A function that both sides change, so that the file conflicts.
fn rival(path: &str, n: usize) -> String {
    match path.rsplit('.').next().unwrap() {
        "ts" => format!("export function g() {{\n  return {n};\n}}\n"),
        "py" => format!("def g():\n    return {n}\n"),
        "go" => format!("func G() int {{\n\treturn {n}\n}}\n"),
        "rs" => format!("fn g() -> i32 {{\n    {n}\n}}\n"),
        _ => format!("class G {{\n  int m() {{\n    return {n};\n  }}\n}}\n"),
    }
}

/// A conflict elsewhere in the file leaves the comment right, or in a
/// conflict of its own.
#[test]
fn a_conflict_elsewhere_hides_no_comment() {
    let mut wrong = Vec::new();
    for (path, before, note, def, added, other) in FILES {
        let reworded = note.replace("note 1", "remark");
        for first in [false, true] {
            let file = |n: usize, rest: String| {
                let (head, body) = match rest.strip_prefix("package p\n\n") {
                    Some(body) => ("package p\n\n", body.to_owned()),
                    None => ("", rest),
                };
                let g = rival(path, n);
                match first {
                    true => format!("{head}{g}\n\n{body}"),
                    false => format!("{head}{body}\n\n{g}"),
                }
            };
            let base = file(901, format!("{before}{note}{def}"));
            for gap in ["", "\n"] {
                let ours = file(902, format!("{before}{note}{gap}{added}{def}"));
                for (what, theirs, want) in [
                    ("deleted", format!("{before}{def}"), 0),
                    ("replaced", format!("{before}{other}{def}"), 0),
                    ("reworded", format!("{before}{reworded}{def}"), 0),
                    ("replaced, reworded", format!("{before}{other}{reworded}{def}"), 0),
                    ("cut off", format!("{before}{note}{other}{def}"), 1),
                    ("cut off, gap", format!("{before}{note}\n{other}{def}"), 1),
                    ("kept", format!("{before}{note}{def}"), 1),
                ] {
                    let theirs = file(903, theirs);
                    for (a, b) in [(&ours, &theirs), (&theirs, &ours)] {
                        let opts = MergeOptions::default();
                        let out = merge_files(Path::new(path), &base, a, b, &opts).unwrap();
                        let MergeOutcome::Conflict { merged, .. } = out else {
                            panic!("{path} {what} {gap:?}: clean");
                        };
                        let [low, high] = notes_left(&merged);
                        if !(low..=high).contains(&want) {
                            let order = a == &theirs;
                            wrong.push(format!(
                                "{path} {what} {gap:?} first {first} swapped {order}: {low} to {high}, not {want}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
