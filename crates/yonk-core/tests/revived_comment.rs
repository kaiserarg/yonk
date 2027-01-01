//! A stand-alone comment that one side deleted doesn't come back outside a
//! conflict (`merge/revived_comment.rs`).

use std::path::Path;
use yonk_core::line::ConflictStyle;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, [base, ours, theirs]: [&str; 3], style: ConflictStyle) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = style;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge")
}

/// `text` with ours and with theirs taken in every conflict, and the lines
/// outside them.
fn picks(text: &str) -> [String; 3] {
    let mut out = [String::new(), String::new(), String::new()];
    let mut side = None;
    for line in text.split_inclusive('\n') {
        match line.get(..7) {
            Some("<<<<<<<") => side = Some(0),
            Some("|||||||") => side = Some(3),
            Some("=======") => side = Some(1),
            Some(">>>>>>>") => side = None,
            _ => match side {
                Some(3) => {}
                Some(i) => out[i].push_str(line),
                None => out.iter_mut().for_each(|o| o.push_str(line)),
            },
        }
    }
    out
}

const BASE: &str = "function f10() {\n  return 10;\n}\n\n// note 11\n";
const OURS: &str = "function f10() {\n  return 10;\n}\n\n";
const THEIRS: &str = "// note 11\n\nfunction f81() {\n  return 81;\n}\n\n";

#[test]
fn a_comment_one_side_deleted_is_in_a_conflict() {
    let more = [OURS, "const w62 = 62;\n\n"].concat();
    let py = |s: &str| s.replace("//", "#").replace("function f", "def f");
    let py = |s: &str| {
        py(s)
            .replace("() {", "():")
            .replace("}\n", "")
            .replace("  return", "    return")
            .replace(';', "")
    };
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let long = |s: &str| s.replace("// note 11\n", "/*\n * note 11\n *\n * more\n */\n");
    let own = |texts: [&str; 3]| texts.map(str::to_owned);
    let cases = [
        ("as reported", "a.ts", own([BASE, OURS, THEIRS])),
        ("another conflict", "a.ts", own([BASE, &more, THEIRS])),
        ("python", "a.py", [BASE, OURS, THEIRS].map(py)),
        ("crlf", "a.ts", [BASE, OURS, THEIRS].map(crlf)),
        ("a block comment", "a.js", [BASE, OURS, THEIRS].map(long)),
        (
            "no final newline",
            "a.ts",
            own([BASE.trim_end(), OURS, THEIRS.trim_end()]),
        ),
        (
            "alone only where it is kept",
            "a.ts",
            own([
                "function f10() {\n  return 10;\n}\n// note 11\n",
                "class C81 {\n  m81() {\n    return 81;\n  }\n}\n",
                "function f10() {\n  return 10;\n}\n\n// note 11\n",
            ]),
        ),
        (
            "a file that doesn't parse",
            "a.ts",
            [BASE, OURS, THEIRS].map(|s| s.replace("() {", "( {")),
        ),
    ];
    for (why, path, [base, ours, theirs]) in &cases {
        for style in [
            ConflictStyle::Merge,
            ConflictStyle::Diff3,
            ConflictStyle::Zdiff3,
        ] {
            for swap in [false, true] {
                let why = format!("{why}, {style:?}, swapped: {swap}");
                let (x, y) = if swap { (theirs, ours) } else { (ours, theirs) };
                let MergeOutcome::Conflict { merged, conflicts } =
                    merge(path, [base, x, y], style)
                else {
                    panic!("{why}: clean");
                };
                let starts = merged.lines().filter(|l| l.starts_with("<<<<<<<")).count();
                assert_eq!(starts, conflicts, "{why}:\n{merged}");
                let [mut deleter, mut keeper, outside] = picks(&merged);
                if swap {
                    std::mem::swap(&mut deleter, &mut keeper);
                }
                let count = |s: &str| s.matches("note 11").count();
                let got = [&outside, &deleter, &keeper].map(|s| count(s));
                assert_eq!(got, [0, 0, 1], "{why}:\n{merged}");
                assert_eq!(merged.matches("return 81").count(), 1, "{why}:\n{merged}");
            }
        }
    }
}

#[test]
fn the_conflict_is_only_around_the_comment() {
    let got = merge("a.ts", [BASE, OURS, THEIRS], ConflictStyle::Merge);
    let want = "<<<<<<< ours\n=======\n// note 11\n\n>>>>>>> theirs\nfunction f81() {\n  return 81;\n}\n\n";
    assert_eq!(got.text(), want);
}

#[test]
fn a_comment_that_is_gone_or_kept_by_both_stays_clean() {
    let f = |n: u32| format!("function f{n}() {{\n  return {n};\n}}\n\n");
    let base = [&f(1), "// note\n\n", &f(2)].concat();
    let cases = [
        (
            "the deletion is merged",
            [&f(1), &f(2)].map(String::as_str).concat(),
            [&f(1), "// note\n\n", &f(2), &f(3)].concat(),
            0,
        ),
        (
            "ours only moves it",
            [&f(1), &f(2), "// note\n"].concat(),
            [&f(1).replace("return 1", "return 7"), "// note\n\n", &f(2)].concat(),
            1,
        ),
        (
            "both keep it",
            [&f(0), &base].map(String::as_str).concat(),
            [&base, &f(3)].map(String::as_str).concat(),
            1,
        ),
    ];
    for (why, ours, theirs, notes) in &cases {
        let got = merge("a.ts", [&base, ours, theirs], ConflictStyle::Merge);
        let MergeOutcome::Clean(text) = got else {
            panic!("{why}: {got:?}");
        };
        assert_eq!(text.matches("// note").count(), *notes, "{why}:\n{text}");
    }
}
