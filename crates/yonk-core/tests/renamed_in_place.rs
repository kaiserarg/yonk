//! One side deletes a function, the other renames it and keeps none of its own
//! lines, or keeps them all and adds more. Neither looks enough like the old
//! function for the matcher, so the merge read a delete on both sides plus a
//! new function and kept that, cleanly. Git conflicts, and so must Yonk: the
//! function stands where the old one stood, and its name or its body says that
//! it is the old one.

use std::path::Path;

use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
}

/// `first` also holds the line `s = 0`.
const FIRST: &str = "def first(rows):\n    s = 0\n    return rows\n\n\n";
const TOTAL: &str = "def total(items):\n    s = 0\n    for i in items:\n        s += i\n    n = len(items)\n    print(s, n)\n    return s\n\n\n";
const LAST: &str = "def last():\n    return 2\n";

/// Both side orders conflict, with `renamed` inside the markers.
fn conflicts(path: &str, base: &str, deleted: &str, changed: &str, renamed: &str) {
    for (o, t) in [(deleted, changed), (changed, deleted)] {
        let MergeOutcome::Conflict { merged, .. } = merge(path, base, o, t) else {
            panic!("{path}: a clean merge kept the renamed function:\n{changed}");
        };
        let (before, rest) = merged.split_once("<<<<<<<").unwrap();
        let (inside, after) = rest.rsplit_once(">>>>>>>").unwrap();
        assert!(inside.contains(renamed), "{path}:\n{merged}");
        assert!(!before.contains(renamed), "{path}:\n{merged}");
        assert!(!after.contains(renamed), "{path}:\n{merged}");
    }
}

fn clean(path: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        let got = merge(path, base, o, t);
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()));
    }
}

#[test]
fn a_python_function_renamed_with_little_left_conflicts_with_its_delete() {
    for left in [
        "def totalTheirs(items):\n    s = 0\n\n\n",
        "def totalTheirs(items):\n    s = 0\n    return 0\n\n\n",
        "def totalTheirs(items):\n    pass\n\n\n",
        "def totalTheirs(rows):\n    s = 0\n\n\n",
        "def grand_total(rows, tax):\n    raise NotImplementedError\n\n\n",
        "def _total(items):\n    pass\n\n\n",
    ] {
        let name = left.split(['(', ' ']).nth(1).unwrap();
        // With both neighbours, as the first function and as the last one.
        for (before, after) in [(FIRST, LAST), ("", LAST), (FIRST, "")] {
            let [base, changed] = [TOTAL, left].map(|f| format!("{before}{f}{after}"));
            let deleted = format!("{before}{after}");
            conflicts("total.py", &base, &deleted, &changed, name);
        }
    }
}

#[test]
fn other_languages_conflict_too() {
    for (path, [first, total, left, last], name) in [
        (
            "cart.py",
            [
                "class Cart:\n    def first(self):\n        return 1\n\n",
                "    def total(self, items):\n        s = 0\n        for i in items:\n            s += i\n        return s\n\n",
                "    def total_theirs(self, items):\n        pass\n\n",
                "    def last(self):\n        return 2\n",
            ],
            "total_theirs",
        ),
        (
            "total.ts",
            [
                "export function first() {\n  return 1;\n}\n\n",
                "export function total(items: number[]) {\n  let s = 0;\n  for (const i of items) {\n    s += i;\n  }\n  return s;\n}\n\n",
                "export function totalTheirs(items: number[]) {\n  return 0;\n}\n\n",
                "export function last() {\n  return 2;\n}\n",
            ],
            "totalTheirs",
        ),
        (
            "total.go",
            [
                "package p\n\nfunc first() int {\n\treturn 1\n}\n\n",
                "func total(items []int) int {\n\ts := 0\n\tfor _, i := range items {\n\t\ts += i\n\t}\n\treturn s\n}\n\n",
                "func Total(items []int) int {\n\treturn 0\n}\n\n",
                "func last() int {\n\treturn 2\n}\n",
            ],
            "Total(",
        ),
    ] {
        let base = [first, total, last].concat();
        let changed = [first, left, last].concat();
        conflicts(path, &base, &[first, last].concat(), &changed, name);
    }
}

/// The whole body is kept, under any name, and grew.
#[test]
fn a_renamed_function_that_grew_conflicts_with_its_delete() {
    let first = "fn g() -> i32 {\n    3\n}\n\n";
    let three = "#[test]\nfn g_three() {\n    assert_eq!(g(), 3);\n}\n";
    let last = "\n#[test]\nfn last() {\n    assert!(g() > 0);\n}\n";
    for name in ["gO_three", "checks_it"] {
        let grown = format!("#[test]\nfn {name}() {{\n    fn helper() -> i32 {{\n        1\n    }}\n    assert_eq!(g(), 3);\n}}\n");
        for after in [last, ""] {
            let [base, changed] = [three, grown.as_str()].map(|f| format!("{first}{f}{after}"));
            let deleted = format!("{first}{after}");
            conflicts("gamma.rs", &base, &deleted, &changed, name);
        }
    }
}

/// Each side renames it to its own name and leaves little of it.
#[test]
fn two_such_renames_conflict() {
    let side = |f: &str| format!("{FIRST}{f}{LAST}");
    let ours = side("def totalOurs(items):\n    pass\n\n\n");
    let theirs = side("def totalTheirs(rows):\n    s = 0\n\n\n");
    conflicts("total.py", &side(TOTAL), &ours, &theirs, "totalTheirs");
}

/// A function with the old name in its own, but not where the old one was.
#[test]
fn a_new_function_elsewhere_stays_clean() {
    let new = "\n\ndef total_tax(items):\n    return 0\n";
    let deleted = format!("{FIRST}{LAST}");
    let added = format!("{FIRST}{LAST}{new}");
    let base = format!("{FIRST}{TOTAL}{LAST}");
    clean("total.py", &base, &deleted, &added, &added);
}

/// Both sides delete `total`; one puts another function there. They share
/// only a part of the name, or a line that other functions have.
#[test]
fn an_unrelated_function_in_its_place_stays_clean() {
    for new in [
        "def totally(rows):\n    return 7\n\n\n",
        "def subtotals(rows):\n    return 7\n\n\n",
        "def report(items):\n    s = 0\n\n\n",
    ] {
        let side = |f: &str| format!("{FIRST}{f}{LAST}");
        let added = side(new);
        clean("total.py", &side(TOTAL), &side(""), &added, &added);
    }
}

/// Both sides put the same function there.
#[test]
fn the_same_rename_on_both_sides_stays_clean() {
    let side = |f: &str| format!("{FIRST}{f}{LAST}");
    let same = side("def totalTheirs(items):\n    pass\n\n\n");
    let edited = same.replace("return 2", "return 3");
    clean("total.py", &side(TOTAL), &same, &edited, &edited);
}
