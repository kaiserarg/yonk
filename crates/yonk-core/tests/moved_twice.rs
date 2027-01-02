//! A statement or member that both sides move, each to another place, never
//! merges clean with a copy in both places.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// A file name, the text before and after the lines, and what each line has
/// around its name.
type Place = (&'static str, &'static str, &'static str, [&'static str; 2]);

const PLACES: &[Place] = &[
    ("a.py", "", "", ["assert ", " == 1"]),
    ("a.py", "", "", ["", "()"]),
    ("a.py", "def f():\n", "", ["    assert ", " == 1"]),
    ("a.py", "def f():\n", "", ["    ", "()"]),
    ("a.py", "class A:\n    def m(self):\n", "", ["        ", "()"]),
    ("a.py", "class A:\n", "", ["    assert ", " == 1"]),
    ("a.js", "", "", ["", "();"]),
    ("a.js", "function f() {\n", "}\n", ["  ", "();"]),
    ("a.ts", "class A {\n  m() {\n", "  }\n}\n", ["    ", "();"]),
    ("a.ts", "it(\"works\", () => {\n", "});\n", ["  ", "();"]),
    ("a.tsx", "export function F() {\n  useEffect(() => {\n", "  }, []);\n}\n", ["    ", "();"]),
    ("a.go", "package a\n\nfunc f() {\n", "}\n", ["\t", "()"]),
    ("a.rs", "fn f() {\n", "}\n", ["    ", "();"]),
    ("A.java", "class A {\n  void m() {\n", "  }\n}\n", ["    ", "();"]),
];

/// The file in which each word of `names` is a line.
fn file((_, before, after, [left, right]): &Place, names: &str) -> String {
    let lines: String = names
        .split(' ')
        .map(|name| format!("{left}{name}{right}\n"))
        .collect();
    format!("{before}{lines}{after}")
}

fn merge(path: &str, [base, ours, theirs]: [&str; 3]) -> MergeOutcome {
    merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()).expect("merge")
}

/// Calls `check` with the merge of the three versions in every place, with the
/// sides in both orders.
fn each(versions: [&str; 3], check: impl Fn(&Place, MergeOutcome)) {
    for place in PLACES {
        let [b, o, t] = versions.map(|names| file(place, names));
        check(place, merge(place.0, [&b, &o, &t]));
        check(place, merge(place.0, [&b, &t, &o]));
    }
}

/// Both side orders of a merge that must not be clean.
fn conflicts(path: &str, [base, ours, theirs]: [&str; 3]) {
    for sides in [[base, ours, theirs], [base, theirs, ours]] {
        let got = merge(path, sides);
        let text = got.text();
        assert!(matches!(got, MergeOutcome::Conflict { .. }), "{path}:\n{text}");
    }
}

#[test]
fn a_statement_both_sides_moved_to_different_places_conflicts() {
    for versions in [
        ["k run walk last", "run k walk last", "run walk k last"],
        ["run walk last k", "run k walk last", "k run walk last"],
        // Other edits of each side change nothing.
        ["k run walk last", "run k walk last one", "two run walk k last"],
    ] {
        each(versions, |place, got| {
            let text = got.text();
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{place:?}: {versions:?} merged\n{text}"
            );
        });
    }
}

#[test]
fn a_repeated_statement_of_which_each_side_moved_another_copy_conflicts() {
    for versions in [
        [
            "k run begin k k last stop",
            "k run begin k last stop k",
            "k k run begin k last stop",
        ],
        // One side deleted the copy that the other moved.
        ["k run k walk last", "run k walk last", "run k walk k last"],
    ] {
        each(versions, |place, got| {
            let text = got.text();
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{place:?}: {versions:?} merged\n{text}"
            );
        });
    }
}

#[test]
fn a_statement_each_side_moved_into_another_block_conflicts() {
    conflicts(
        "a.py",
        [
            "def f():\n    stop()\n    if a:\n        b()\n    mid()\n    if c:\n        d()\n",
            "def f():\n    if a:\n        stop()\n        b()\n    mid()\n    if c:\n        d()\n",
            "def f():\n    if a:\n        b()\n    mid()\n    if c:\n        d()\n        stop()\n",
        ],
    );
    conflicts(
        "a.js",
        [
            "function f() {\n  stop();\n  if (a) {\n    b();\n  }\n  mid();\n  if (c) {\n    d();\n  }\n}\n",
            "function f() {\n  if (a) {\n    stop();\n    b();\n  }\n  mid();\n  if (c) {\n    d();\n  }\n}\n",
            "function f() {\n  if (a) {\n    b();\n  }\n  mid();\n  if (c) {\n    d();\n    stop();\n  }\n}\n",
        ],
    );
}

#[test]
fn a_member_both_sides_moved_past_others_conflicts() {
    for (path, k, others) in [
        ("A.java", "static { k(); }", ["int a;", "int b;", "int c;"]),
        ("a.js", "static { k(); }", ["a = 1;", "b = 2;", "c = 3;"]),
    ] {
        let [a, b, c] = others;
        let class = |lines: [&str; 4]| format!("class A {{\n  {}\n}}\n", lines.join("\n  "));
        let versions = [[k, a, b, c], [a, k, b, c], [a, b, k, c]].map(class);
        conflicts(path, versions.each_ref().map(String::as_str));
    }
}

#[test]
fn moves_and_copies_that_do_not_clash_merge_clean() {
    for (versions, want) in [
        // The same move on both sides, and a move on one side only.
        (["k run walk last", "run walk k last", "run walk k last"], "run walk k last"),
        (["k run walk last", "run walk k last", "k run walk last new"], "run walk k last new"),
        // Each side added a call of its own of what was there.
        (["k a b c d", "k a k b c d", "k a b c d k"], "k a k b c d k"),
        // Each side deleted another copy, and one added one.
        (["k a k b c k d", "a k b c k d", "k a k b c d"], "a k b c d"),
        (["k a b k c d e", "a b k c d e", "k a b k c d k e"], "a b k c d k e"),
    ] {
        each(versions, |place, got| {
            let want = MergeOutcome::Clean(file(place, want));
            assert_eq!(got, want, "{place:?}: {versions:?}");
        });
    }
}

#[test]
fn a_return_that_ends_a_new_block_of_each_side_merges_clean() {
    let file = |top: &str, end: &str| {
        format!("def f():\n{top}    one()\n    two()\n    three()\n{end}    last()\n")
    };
    let block = |name: &str| format!("    if {name}:\n        return None\n");
    let base = file(&block("old"), "");
    let ours = file("", "").replace("    two()\n", &format!("    two()\n{}", block("a")));
    let theirs = file("", &block("b"));
    let want = ours.replace("    last()\n", &format!("{}    last()\n", block("b")));
    for sides in [[&*base, &ours, &theirs], [&base, &theirs, &ours]] {
        assert_eq!(merge("a.py", sides), MergeOutcome::Clean(want.clone()));
    }
}
