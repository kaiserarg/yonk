//! Both sides delete a definition, one of them only some of its lines: what it
//! left is in the definition above from then on. The other side deleted those
//! lines, so they don't come back in a clean merge.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

const PY: &str = "import math\n\n\ndef add(a, b):\n    return a + b\n\n\n\
                  def negate(a):\n    b = -a\n    return b\n\n\n\
                  def half(a):\n    return a / 2\n";
const PY_CLASS: &str = "class Ops:\n    def add(self, a, b):\n        return a + b\n\n\
                        \x20   def negate(self, a):\n        return -a\n\n\
                        \x20   def half(self, a):\n        return a / 2\n";

/// `text` without `cut`, which must stand in it once.
fn without(text: &str, cut: &str) -> String {
    replaced(text, cut, "")
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?}");
    text.replace(from, to)
}

/// The merge in both side orders.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [MergeOutcome; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()).unwrap()
    })
}

#[test]
fn what_one_side_left_of_a_deleted_definition_conflicts() {
    // Base, what one side deletes and what the other side deletes of that.
    let last = "import math\n\n\ndef add(a, b):\n    return a + b\n\n\ndef negate(a):\n    return -a\n";
    let cases = [
        // The last definition of the file, then one between two others.
        (last, "\ndef negate(a):\n    return -a\n", "def negate(a):\n"),
        (PY, "def negate(a):\n    b = -a\n    return b\n\n\n", "def negate(a):\n"),
        (PY, "def negate(a):\n    b = -a\n    return b\n\n\n", "def negate(a):\n    b = -a\n"),
        // A method.
        (
            PY_CLASS,
            "    def negate(self, a):\n        return -a\n\n",
            "    def negate(self, a):\n",
        ),
    ];
    for (base, all, part) in cases {
        for got in merge("ops.py", base, &without(base, all), &without(base, part)) {
            let MergeOutcome::Conflict { merged, conflicts } = got else {
                panic!("{part:?} of {all:?}: {got:?}");
            };
            // Only the lines in question are in it.
            assert_eq!(conflicts, 1, "{merged}");
            let before = merged.split("<<<<<<<").next().unwrap();
            assert!(before.contains("return a + b\n"), "{merged}");
        }
    }
}

/// What stays can be a declaration that stands alone at top level, or a
/// decorator that is over the next definition from then on.
#[test]
fn a_leftover_that_reads_as_code_of_its_own_conflicts() {
    let rust = "fn start() -> i32 {\n    1\n}\n\nfn stop() {\n    const X: i32 = 1;\n}\n\n\
                fn wait() -> i32 {\n    2\n}\n";
    let go = "package ops\n\nfunc start() int {\n\treturn 1\n}\n\nfunc stop() {\n\tvar x = 1\n}\n\n\
              func wait() int {\n\treturn 2\n}\n";
    let py = "import ops\n\n\n@one\ndef f(): return 1\n\n\n@two\ndef g(): return 2\n";
    // The file, all of the definition, and what the other side leaves of it.
    let cases = [
        (
            "ops.rs",
            rust,
            "fn stop() {\n    const X: i32 = 1;\n}\n\n",
            "    const X: i32 = 1;\n\n",
        ),
        (
            "ops.go",
            go,
            "func stop() {\n\tvar x = 1\n}\n\n",
            "\tvar x = 1\n\n",
        ),
        ("ops.py", py, "@one\ndef f(): return 1\n\n\n", "@one\n"),
    ];
    for (path, base, all, left) in cases {
        for got in merge(path, base, &without(base, all), &replaced(base, all, left)) {
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{path}: {got:?}"
            );
        }
    }
}

/// The side that left lines behind may have changed the definition above too,
/// or the other side may have.
#[test]
fn it_conflicts_beside_another_edit() {
    let all = "def negate(a):\n    b = -a\n    return b\n\n\n";
    let whole = without(PY, all);
    let part = without(PY, "def negate(a):\n");
    let edit = |text: &str| replaced(text, "    return a + b\n", "    return b + a\n");
    for (a, b) in [(edit(&whole), part.clone()), (whole, edit(&part))] {
        for got in merge("ops.py", PY, &a, &b) {
            assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
        }
    }
}

/// Both sides deleted all of it: a new line like one of its lines is no
/// leftover, in a new definition or in one that was there.
#[test]
fn a_new_line_like_a_deleted_one_merges_clean() {
    let all = "def negate(a):\n    b = -a\n    return b\n";
    let gone = without(PY, &format!("{all}\n\n"));
    let added = replaced(PY, all, "def twice(a):\n    b = a * 2\n    return b\n");
    let far = replaced(&gone, "    return a / 2\n", "    b = a / 2\n    return b\n");
    // At the start of the definition above, where the line diff pairs the two.
    let above = replaced(&gone, "    return a + b\n", "    b = -a\n    return a + b\n");
    let cases = [
        (&added, "    b = a * 2\n"),
        (&far, "    b = a / 2\n"),
        (&above, "    b = -a\n    return a + b\n"),
    ];
    for (side, line) in cases {
        for got in merge("ops.py", PY, &gone, side) {
            let MergeOutcome::Clean(text) = got else {
                panic!("{got:?}");
            };
            assert!(text.contains(line), "{text}");
            assert!(!text.contains("negate"), "{text}");
        }
    }
}

/// Both sides left the doc comment, which is over the next definition from
/// then on, in the same words on both sides.
#[test]
fn what_both_sides_left_merges_clean() {
    let head = "package ops\n\nfunc One() int {\n\treturn 1\n}\n\n";
    let doc = "// Endpoint returns the URI.\n";
    let endpoint = "func Endpoint() string {\n\treturn URL + \"/\"\n}\n\n";
    let address = "func Address() string {\n\treturn host\n}\n\n";
    let next = "func Setup() {\n\tstart()\n}\n";
    let base = format!("{head}{doc}{endpoint}{next}");
    let gone = format!("{head}{doc}{next}");
    let added = format!("{head}{address}{doc}{next}");
    for got in merge("ops.go", &base, &gone, &added) {
        assert_eq!(got, MergeOutcome::Clean(added.clone()));
    }
}
