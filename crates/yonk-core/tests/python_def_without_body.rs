//! A Python side with a `def` or `class` that has no body is no valid Python,
//! though tree-sitter reports no error for it: the line merge decides, so no
//! code moves to where neither side put it. A conflict stays a conflict.
use std::path::Path;
use yonk_core::{merge::merge_files_report, merge::MergeOptions, merge_files, MergeOutcome};

const BASE: &str = "import json\n\n\ndef first():\n    return 9\n\n\ndef b():\n    return 2\n\n\n\
def a():\n    return 1\n\n\ndef load(s):\n    return json.loads(s)\n\n\n\
def end():\n    return 0\n\n\ndef dump(x):\n    return json.dumps(x)\n";
const A: &str = "def a():\n    return 1\n\n\n";
const LOAD: &str = "def load(s):\n    return json.loads(s)\n\n\n";

/// Replace `from`, which must stand in `text` once.
fn edit(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?}");
    text.replace(from, to)
}

/// The clean merge of `a` and `b`, in both side orders.
fn merge(a: &str, b: &str) -> [String; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new("x.py"), BASE, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => text,
            other => panic!("{other:?}"),
        }
    })
}

#[test]
fn a_def_line_put_under_another_def_line_stays_there() {
    let moved = |text: &str| edit(text, &format!("{A}{LOAD}"), &format!("{LOAD}{A}"));
    // `def first():` goes right under `def end():`, which loses its body.
    let broken = |text: &str| {
        let text = edit(text, "def first():\n", "");
        edit(&text, "def end():\n", "def end():\ndef first():\n")
    };
    // What `git merge-file` gives: each side's change where that side made it.
    let want = broken(&moved(BASE));
    for got in merge(&moved(BASE), &broken(BASE)) {
        assert_eq!(got, want);
    }
}

/// One side removed the `class` line above a method, the other doubled that
/// method's `def` line. Git merges it cleanly, though the doubled method has
/// no class to land in: it stays a conflict.
#[test]
fn an_edit_in_a_class_whose_line_is_gone_stays_a_conflict() {
    let base = "class Counter:\n    def __init__(self):\n        self.n = 0\n\n\
                \x20   def increment(self):\n        self.n += 1\n\n\
                \x20   def get(self):\n        return self.n\n";
    let no_class = edit(base, "class Counter:\n", "");
    let get = "    def get(self):\n";
    let doubled = edit(base, get, &get.repeat(2));
    for [ours, theirs] in [[&doubled, &no_class], [&no_class, &doubled]] {
        let opts = MergeOptions::default();
        let got = merge_files_report(Path::new("x.py"), base, ours, theirs, &opts).unwrap();
        assert!(matches!(got.outcome, MergeOutcome::Conflict { .. }), "{got:?}");
    }
}

/// Ours deletes an `if` line but not what follows its block, so the grammar
/// ends the method at the deeper line and gives the next one to the class.
/// The line theirs deleted there must not come back.
#[test]
fn a_line_after_a_deleted_if_stays_deleted() {
    let base = "class Cache:\n    def put(self, key, value):\n        if not key:\n            \
                raise ValueError('e')\n        self.data[key] = value\n";
    let ours = base.replace("        if not key:\n", "");
    let theirs = base
        .replace("Cache", "CacheTheirs")
        .replace("        self.data[key] = value\n", "");
    let want = "class CacheTheirs:\n    def put(self, key, value):\n            \
                raise ValueError('e')\n";
    for (a, b) in [(&ours, &theirs), (&theirs, &ours)] {
        let got = merge_files(Path::new("c.py"), base, a, b, &MergeOptions::default()).unwrap();
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()));
    }
}

/// One side deletes a `class` line, which leaves its body indented at the top
/// of the file, and the other adds a function above: the same answer whichever
/// side is ours, and a method the other side deletes doesn't come back.
#[test]
fn a_body_without_its_class_line_merges_the_same_both_ways() {
    let base = "class Block:\n    end: int  # comment\n\n    def size(self):\n        \
                return self.end\n\n    def last(self):\n        return 1\n\n\ndef f():\n    return 2\n";
    let no_class = base.replace("class Block:\n", "");
    let size = "    def size(self):\n        return self.end\n\n";
    let sides = [
        format!("def added():\n    return 1\n\n{base}"),
        base.replace(size, ""),
    ];
    for side in &sides {
        let [one, other] = [(side, &no_class), (&no_class, side)].map(|(a, b)| {
            merge_files(Path::new("b.py"), base, a, b, &MergeOptions::default()).unwrap()
        });
        let clean = |m: &MergeOutcome| matches!(m, MergeOutcome::Clean(_));
        assert_eq!(clean(&one), clean(&other), "{one:?}\n{other:?}");
        for got in [one, other] {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.contains(size), side.contains(size), "{text}");
            }
        }
    }
}
