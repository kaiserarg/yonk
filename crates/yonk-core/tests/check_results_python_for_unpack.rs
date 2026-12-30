//! Bead yonk-1lp83.413: one side changes the length of the tuples in the list
//! that a Python function returns, the other adds a `for` over the call that
//! unpacks the old number of names.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

const TWO: &str = "def rows():\n    return [(1, 2)]\n";
const THREE: &str = "def rows():\n    return [(1, 2, 3)]\n";
const B: &str = "z = 1\n";
const LOOP: &str = "from a import rows\n\nz = 1\n\n\nfor x, y in rows():\n    print(x, y)\n";

/// A file that only one side changes, so the merge is that side's text.
type File<'a> = (&'a str, &'a str, &'a str);

/// The findings of each side order: `first` changes `a`, the other adds to `b`.
fn run(a: (&str, &str), b: (&str, &str)) -> [Vec<Finding>; 2] {
    run_files(&[("a.py", a.0, a.1)], &[("b.py", b.0, b.1)])
}

fn run_files(changing: &[File], calling: &[File]) -> [Vec<Finding>; 2] {
    [true, false].map(|changing_is_ours| {
        let mut files = Vec::new();
        for (list, is_ours) in [(changing, changing_is_ours), (calling, !changing_is_ours)] {
            for &(path, base, after) in list {
                let (ours, theirs) = if is_ours {
                    (after, base)
                } else {
                    (base, after)
                };
                files.push(FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged: after,
                });
            }
        }
        check_merge(&files)
    })
}

/// Exactly one finding in `b.py` for `rows`, in both side orders.
fn assert_one(a: (&str, &str), b: (&str, &str)) {
    for (found, side) in run(a, b)
        .into_iter()
        .zip([MergeSide::Ours, MergeSide::Theirs])
    {
        assert_eq!(found.len(), 1, "{a:?} {b:?}: {found:?}");
        assert_eq!(found[0].path.as_deref(), Some("b.py"));
        assert_eq!(found[0].kind, FindingKind::ArityMismatch);
        assert_eq!(found[0].symbol, "rows");
        assert_eq!(found[0].side, Some(side));
    }
}

fn assert_none(a: (&str, &str), b: (&str, &str)) {
    for found in run(a, b) {
        assert_eq!(found, [], "{a:?} {b:?}");
    }
}

/// `b.py` with a loop over `call`, whose target is `target`.
fn looping(target: &str, call: &str) -> String {
    format!("from a import rows\n\nz = 1\n\n\nfor {target} in {call}:\n    print(1)\n")
}

fn rows(body: &str) -> String {
    format!("def rows():\n    {body}\n")
}

#[test]
fn for_unpack() {
    assert_one((TWO, THREE), (B, LOOP));
    let found = run((TWO, THREE), (B, LOOP));
    assert_eq!(
        found[0][0].message,
        "ours made `rows` return tuples of 3 values, but theirs added `for x, y in rows()`"
    );
}

#[test]
fn other_literals_and_forms_of_the_loop() {
    for (before, after) in [
        ("return ((1, 2), (3, 4))", "return ((1, 2, 3), (3, 4, 5))"),
        ("return (1, 2), (3, 4)", "return (1, 2, 3), (3, 4, 5)"),
        ("return [\n        (1, 2),  # a\n    ]", "return [\n        (1,\n         2, 3),\n    ]"),
        (
            "if z:\n        return [(1, 2)]\n    return [(3, 4), (5, 6)]",
            "if z:\n        return [(1, 2, 3)]\n    return [(3, 4, 5), (5, 6, 7)]",
        ),
    ] {
        assert_one((&rows(before), &rows(after)), (B, LOOP));
    }
    for (target, call) in [("(x, y)", "rows()"), ("[x, y]", "(rows())")] {
        assert_one((TWO, THREE), (B, &looping(target, call)));
    }
    assert_one(
        (TWO, THREE),
        (B, "import a\n\nz = 1\n\n\nfor x, y in a.rows():\n    pass\n"),
    );
}

#[test]
fn a_starred_target() {
    for target in ["x, *y", "*x, y", "(x, *y)"] {
        assert_none((TWO, THREE), (B, &looping(target, "rows()")));
    }
}

#[test]
fn returns_of_different_shapes() {
    for other in ["return [(1,)]", "return []", "return None", "return d", "return"] {
        let body = |items: &str| rows(&format!("if z:\n        {other}\n    return {items}"));
        assert_none((&body("[(1, 2)]"), &body("[(1, 2, 3)]")), (B, LOOP));
    }
}

#[test]
fn a_decorator() {
    let decorated = |text: &str| format!("@wrap\n{text}");
    assert_none((&decorated(TWO), &decorated(THREE)), (B, LOOP));
    assert_none((TWO, &decorated(THREE)), (B, LOOP));
}

#[test]
fn a_generator() {
    let body = |items: &str| rows(&format!("yield 1\n    return {items}"));
    assert_none((&body("[(1, 2)]"), &body("[(1, 2, 3)]")), (B, LOOP));
}

#[test]
fn an_async_function() {
    let body = |text: &str| format!("async {text}");
    assert_none((&body(TWO), &body(THREE)), (B, LOOP));
}

#[test]
fn an_empty_list_or_mixed_items() {
    for items in [
        "[]",
        "()",
        "[(1, 2, 3), (1, 2)]",
        "[(1, 2, 3), d]",
        "[[1, 2, 3]]",
        "[(1, 2, *d)]",
        "[(1, 2, 3), *d]",
        "[(i, i, i) for i in d]",
        "[(1, 2, 3)] + d",
        "list(((1, 2, 3),))",
    ] {
        let after = rows(&format!("return {items}"));
        assert_none((TWO, &after), (B, LOOP));
        assert_none((&after, TWO), (B, &looping("x, y, z", "rows()")));
    }
}

#[test]
fn a_use_already_broken_on_one_side() {
    // The loop never fitted.
    assert_none((TWO, THREE), (B, &looping("a, b, c, d", "rows()")));
    // It was there before the merge.
    assert_none((TWO, THREE), (LOOP, &format!("{LOOP}z = 2\n")));
}

#[test]
fn the_same_code_on_one_side_only() {
    for found in run_files(&[("a.py", TWO, THREE), ("b.py", B, LOOP)], &[]) {
        assert_eq!(found, []);
    }
}

#[test]
fn unclear_uses() {
    for b in [
        "from a import rows\n\ntry:\n    for x, y in rows():\n        pass\nexcept ValueError:\n    pass\n",
        "from other import rows\n\nfor x, y in rows():\n    pass\n",
        "from a import rows\n\nrows = g\nfor x, y in rows():\n    pass\n",
        "from a import rows\n\nfor x, y in rows(), d:\n    pass\n",
        "from a import rows\n\nfor x, y in sorted(rows()):\n    pass\n",
        "from a import rows\n\nfor x in rows():\n    pass\n",
    ] {
        assert_none((TWO, THREE), (B, b));
    }
}
