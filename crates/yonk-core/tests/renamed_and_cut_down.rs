//! One side deletes a function, the other renames it and deletes most of its
//! body. Too little is left for the matcher to see a rename, so the merge read
//! a delete on both sides plus a new function and kept that, cleanly. Git
//! conflicts, and so must Yonk.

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

/// `first`, `middle` and `last`, one after another.
fn file([first, last]: [&str; 2], middle: &str) -> String {
    format!("{first}{middle}{last}")
}

/// Path, the neighbours, the function in base, and what the renaming side
/// left of it.
type Case = (&'static str, [&'static str; 2], &'static str, &'static str);

const PY: [&str; 2] = [
    "def first():\n    return 1\n\n\n",
    "def last():\n    return 2\n",
];

const TOTAL_PY: &str = "def total(items):\n    s = 0\n    for i in items:\n        s += i\n    n = len(items)\n    print(s, n)\n    return s\n\n\n";

const CASES: &[Case] = &[
    (
        "one_line_left.py",
        PY,
        TOTAL_PY,
        "def totalTheirs(items):\n    s = 0\n\n\n",
    ),
    (
        "two_lines_left_and_one_new.py",
        PY,
        TOTAL_PY,
        "def totalTheirs(items):\n    s = 0\n    n = len(items)\n    return n\n\n\n",
    ),
    (
        "method.py",
        [
            "class Cart:\n    def first(self):\n        return 1\n\n",
            "    def last(self):\n        return 2\n",
        ],
        "    def total(self, items):\n        s = 0\n        for i in items:\n            s += i\n        n = len(items)\n        print(s, n)\n        return s\n\n",
        "    def totalTheirs(self, items):\n        n = len(items)\n\n",
    ),
    (
        "total.ts",
        [
            "export function first() {\n  return 1;\n}\n\n",
            "export function last() {\n  return 2;\n}\n",
        ],
        "export function total(items: number[]) {\n  let s = 0;\n  for (const i of items) {\n    s += i;\n  }\n  const n = items.length;\n  console.log(s, n);\n  return s;\n}\n\n",
        "export function totalTheirs(items: number[]) {\n  let s = 0;\n}\n\n",
    ),
    (
        "total.go",
        [
            "package p\n\nfunc first() int {\n\treturn 1\n}\n\n",
            "func last() int {\n\treturn 2\n}\n",
        ],
        "func total(items []int) int {\n\ts := 0\n\tfor _, i := range items {\n\t\ts += i\n\t}\n\tn := len(items)\n\tprintln(s, n)\n\treturn s\n}\n\n",
        "func totalTheirs(items []int) int {\n\ts := 0\n\treturn s\n}\n\n",
    ),
    (
        "total.rs",
        [
            "fn first() -> i32 {\n    1\n}\n\n",
            "fn last() -> i32 {\n    2\n}\n",
        ],
        "fn total(items: &[i32]) -> i32 {\n    let mut s = 0;\n    for i in items {\n        s += i;\n    }\n    let n = items.len();\n    println!(\"{s} {n}\");\n    s\n}\n\n",
        "fn total_theirs(items: &[i32]) -> i32 {\n    let n = items.len();\n}\n\n",
    ),
];

#[test]
fn a_deleted_function_the_other_side_renamed_and_cut_down_conflicts() {
    for &(path, around, total, left) in CASES {
        let base = file(around, total);
        let deleted = file(around, "");
        let renamed = file(around, left);
        for (o, t) in [(&deleted, &renamed), (&renamed, &deleted)] {
            let MergeOutcome::Conflict { merged, .. } = merge(path, &base, o, t) else {
                panic!("{path}: a clean merge kept the renamed function");
            };
            let (before, rest) = merged.split_once("<<<<<<<").unwrap();
            let (inside, after) = rest.rsplit_once(">>>>>>>").unwrap();
            assert!(before.contains("first"), "{path}:\n{merged}");
            assert!(inside.contains("heirs("), "{path}:\n{merged}");
            assert!(after.contains("last"), "{path}:\n{merged}");
        }
    }
}

/// Both sides delete `total`, and one writes a new function in its place.
#[test]
fn a_new_function_where_both_sides_deleted_one_stays_clean() {
    for new in [
        // Its own body under a header of the same shape.
        "def report(items):\n    for i in items:\n        show(i)\n\n\n",
        // One of its two lines is also in `total`.
        "def report(items):\n    n = len(items)\n    return f\"{n} items\"\n\n\n",
        // Another header, one line that `total` has too.
        "def report(rows, title):\n    s = 0\n\n\n",
        // Only a line that other functions have too.
        "def report(items):\n    return 1\n\n\n",
    ] {
        let base = file(PY, TOTAL_PY);
        let deleted = file(PY, "");
        let added = file(PY, new);
        for (o, t) in [(&deleted, &added), (&added, &deleted)] {
            let got = merge("report.py", &base, o, t);
            assert_eq!(got, MergeOutcome::Clean(added.clone()));
        }
    }
}

/// Both sides rename `total`, each to its own name, and at least one cuts it
/// down. The cut-down one must not pass for a side that kept the function and
/// so cancel the conflict.
#[test]
fn two_renames_with_one_cut_down_conflict() {
    let cut = "def totalTheirs(items):\n    n = len(items)\n\n\n";
    for (case, other) in [
        (
            "most of the body kept",
            "def grand(items):\n    s = 0\n    for i in items:\n        s += i\n    emit(s)\n\n\n",
        ),
        (
            "most of the body kept, two new lines",
            "def grand(items):\n    s = 0\n    for i in items:\n        s += i\n    audit(items)\n    record(s)\n    return s\n\n\n",
        ),
        (
            "both cut down, other lines left",
            "def grand(items):\n    s = 0\n\n\n",
        ),
        (
            "both cut down, the same line left",
            "def grand(items):\n    n = len(items)\n\n\n",
        ),
    ] {
        let base = file(PY, TOTAL_PY);
        let ours = file(PY, other);
        let theirs = file(PY, cut);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let MergeOutcome::Conflict { merged, .. } = merge("total.py", &base, o, t) else {
                panic!("{case}: a clean merge kept both renamed functions");
            };
            let (before, rest) = merged.split_once("<<<<<<<").unwrap();
            let (inside, after) = rest.rsplit_once(">>>>>>>").unwrap();
            for name in ["grand(", "totalTheirs("] {
                assert!(inside.contains(name), "{case}:\n{merged}");
                assert!(!before.contains(name), "{case}:\n{merged}");
                assert!(!after.contains(name), "{case}:\n{merged}");
            }
        }
    }
}

/// Both sides put the very same cut-down function in place of `total`.
#[test]
fn the_same_cut_down_function_on_both_sides_stays_clean() {
    let base = file(PY, TOTAL_PY);
    let side = file(PY, "def count(items):\n    n = len(items)\n\n\n");
    // `last` differs, so that the sides are not the same file.
    let edited = side.replace("return 2", "return 3");
    for (o, t) in [(&side, &side), (&side, &edited), (&edited, &side)] {
        let want = if o == t { &side } else { &edited };
        let got = merge("count.py", &base, o, t);
        assert_eq!(got, MergeOutcome::Clean(want.clone()));
    }
}
