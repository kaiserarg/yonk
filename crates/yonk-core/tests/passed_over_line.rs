//! One side adds a definition below a line of loose code. The other side
//! deletes the definition after that line and adds one of its own above the
//! line: the line never ends up on the wrong side of the first addition.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

/// The clean text of the merge in both side orders, or `None` for a conflict.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

const TS_CLASS: fn(u32) -> String =
    |n| format!("class C{n} {{\n  m{n}() {{\n    x{n}();\n  }}\n}}\n");
const TS_FUNCTION: fn(u32) -> String = |n| format!("function f{n}() {{\n  return {n};\n}}\n");
const PY_CLASS: fn(u32) -> String =
    |n| format!("class C{n}:\n    def m{n}(self):\n        x{n}()\n");
const PY_FUNCTION: fn(u32) -> String = |n| format!("def f{n}():\n    return {n}\n");

type Definition = fn(u32) -> String;
const KINDS: &[(&str, &str, [Definition; 2])] = &[
    ("a.ts", ";", [TS_CLASS, TS_FUNCTION]),
    ("a.js", ";", [TS_CLASS, TS_FUNCTION]),
    ("a.py", "", [PY_CLASS, PY_FUNCTION]),
];

#[test]
fn an_addition_keeps_its_side_of_a_line() {
    for &(path, end, kinds) in KINDS {
        let [c0, c1] = [0, 1].map(|n| format!("c{n}(){end}\n"));
        for old in kinds.map(|k| k(2)) {
            for new in kinds.map(|k| k(133)) {
                for other in kinds.map(|k| k(213)) {
                    let file = |p: &[&str]| p.join("\n");
                    let base = file(&[&c0, &c1, &old]);
                    let ours = file(&[&c0, &c1, &new, &old]);
                    let theirs = file(&[&c0, &other, &c1]);
                    for got in merge(path, &base, &ours, &theirs).into_iter().flatten() {
                        let at = |s: &str| got.find(s).unwrap_or_else(|| panic!("no {s}:\n{got}"));
                        let order = [&c0, &other, &c1, &new].map(|s| at(s));
                        assert!(order.is_sorted(), "{path}\n{got}");
                    }
                }
            }
        }
    }
}

/// A side that moves the line itself decides where it goes.
#[test]
fn a_moved_line_is_no_doubt() {
    let (keep, old, new) = (TS_FUNCTION(1), TS_FUNCTION(2), TS_FUNCTION(3));
    let file = |p: &[&str]| p.join("\n");
    let base = file(&["c0();\n", &keep, &old]);
    let ours = file(&["c0();\n", &new, &keep, &old]);
    let theirs = file(&[&keep, "c0();\n"]);
    for got in merge("a.ts", &base, &ours, &theirs).into_iter().flatten() {
        assert!(got.find("f1()") < got.find("c0();"), "{got}");
        assert_eq!(got.matches("c0();").count(), 1, "{got}");
    }
}
