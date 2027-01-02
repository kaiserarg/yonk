//! A Go constant without an expression that both sides give another one to
//! repeat: a comment keeps the two changes apart for git, and the constant
//! would get a value of neither side, or lose one side's.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

/// Lines that keep the changes above and below them apart.
const GAP: &str = "// one|// two|// three";

/// The constants `specs`, separated by `|`, with [`GAP`] for `~`.
fn specs(specs: &str, indent: &str) -> String {
    let specs = specs.replace('~', GAP);
    specs.split('|').map(|s| format!("{indent}{s}\n")).collect()
}

/// A file with `block` at top level.
fn top(block: &str) -> String {
    let block = specs(block, "\t");
    format!("package p\n\nconst (\n{block})\n\nfunc f() int {{\n\treturn b\n}}\n")
}

/// A file with `block` in a function.
fn local(block: &str) -> String {
    let block = specs(block, "\t\t");
    format!("package p\n\nfunc f() int {{\n\tconst (\n{block}\t)\n\treturn b\n}}\n")
}

fn merge([base, ours, theirs]: [&str; 3]) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files(Path::new("a.go"), base, ours, theirs, &opts).expect("merge never errors")
}

/// The merges of both side orders, at top level and in a function.
fn merges(base: &str, one: &str, other: &str) -> Vec<MergeOutcome> {
    let mut out = Vec::new();
    for file in [top, local] {
        let [base, one, other] = [base, one, other].map(file);
        out.push(merge([&base, &one, &other]));
        out.push(merge([&base, &other, &one]));
    }
    out
}

#[test]
fn another_expression_to_repeat_on_each_side_conflicts() {
    for (base, one, other) in [
        // The values of b: 2 in base, 7 and 52 on the sides, 53 in the merge.
        (
            "a = iota + 1|~|b",
            "a = iota + 1|n = iota + 5|~|b",
            "a = iota + 1|~|w = iota + 50|b",
        ),
        // Without iota the merge only loses one side's value.
        ("a = 1|~|b", "a = 1|n = 5|~|b", "a = 1|~|w = 50|b"),
        // One side changes the old expression.
        ("a = iota|~|b", "a = iota + 1|~|b", "a = iota|~|w = 50|b"),
        // Its type.
        ("a T = 1|~|b", "a U = 1|~|b", "a T = 1|~|w T = 2|b"),
        // Another constant without an expression stands between.
        (
            "a = iota|~|m|~|b",
            "a = iota + 1|~|m|~|b",
            "a = iota|~|m|~|w = 50|b",
        ),
        // Several names in one line: b repeats the second expression.
        (
            "_, a = 1, 2|~|_, b",
            "_, a = 1, 3|~|_, b",
            "_, a = 1, 2|~|_, w = 1, 4|_, b",
        ),
        // One side gives the constant an expression of its own.
        ("a = 1|~|b", "a = 2|~|b", "a = 1|~|b = 3"),
        // Strings that differ in their spaces.
        (
            "a = \"x\"|~|b",
            "a = \"x y\"|~|b",
            "a = \"x\"|~|w = \"x  y\"|b",
        ),
    ] {
        for merged in merges(base, one, other) {
            let MergeOutcome::Conflict { merged, .. } = merged else {
                panic!("clean: {base} / {one} / {other}\n{}", merged.text());
            };
            // Only the block conflicts.
            assert!(merged.starts_with("package p\n"), "{merged}");
        }
    }
}

/// The blocks are units of other names, or one side's is split into its
/// constants, and the merge has no unit to conflict in.
#[test]
fn blocks_that_do_not_pair_conflict_too() {
    for (base, one, other) in [
        (
            "a = 1|~|b",
            "n = 0|a = 2|~|b",
            "a = 1|~|w = 50|b",
        ),
        (
            "a = 1|~|c = 7|~|b",
            "a = 1|~|c = 8|~|b",
            "a = 1|~|c = 7|~|b = 9",
        ),
    ] {
        for merged in merges(base, one, other) {
            let conflict = matches!(merged, MergeOutcome::Conflict { .. });
            assert!(conflict, "{base} / {one} / {other}\n{}", merged.text());
        }
    }
}

#[test]
fn what_is_no_rival_stays_clean() {
    for (base, one, other, want) in [
        // Only one side changes what b repeats.
        (
            "a = iota|~|b|~|c = 1",
            "a = iota + 1|~|b|~|c = 1",
            "a = iota|~|b|~|c = 2",
            "a = iota + 1|~|b|~|c = 2",
        ),
        // Both add to an iota list: what each constant repeats stays.
        (
            "a = iota|~|b|~|c",
            "a = iota|n|~|b|~|c",
            "a = iota|~|b|w|~|c",
            "a = iota|n|~|b|w|~|c",
        ),
        // Both make b repeat the same.
        (
            "a = 1|~|b|~|c = 3",
            "a = 2|~|b|~|c = 3",
            "a = 2|~|b|~|c = 4",
            "a = 2|~|b|~|c = 4",
        ),
        // The layout and the comments of an expression don't count.
        (
            "a = 1 + 2|~|b",
            "a = 1+2 // new|~|b",
            "a = 1 + 2|~|w = 3|b",
            "a = 1+2 // new|~|w = 3|b",
        ),
        // Another name of the same line.
        (
            "x, a = 1, 2|~|_, b",
            "x, a = 3, 2|~|_, b",
            "x, a = 1, 2|~|_, w = 1, 4|_, b",
            "x, a = 3, 2|~|_, w = 1, 4|_, b",
        ),
    ] {
        for (i, merged) in merges(base, one, other).into_iter().enumerate() {
            let want = [top, local][i / 2](want);
            let MergeOutcome::Clean(text) = merged else {
                panic!("conflict: {base} / {one} / {other}\n{}", merged.text());
            };
            assert_eq!(text, want);
        }
    }
}

/// Constants of two functions are not one, though they share a name.
#[test]
fn a_name_in_two_functions_is_two_constants() {
    let file = |x: &str, y: &str| {
        let f = |name, c| local(c).replace("package p\n\n", "").replace("f()", name);
        format!("package p\n\n{}\n{}", f("f()", x), f("g()", y))
    };
    let base = file("a = 1|~|b", "a = 1|~|b");
    let ours = file("a = 2|~|b", "a = 1|~|b");
    let theirs = file("a = 1|~|b", "a = 1|~|w = 3|b");
    for sides in [[&*base, &*ours, &*theirs], [&*base, &*theirs, &*ours]] {
        let want = file("a = 2|~|b", "a = 1|~|w = 3|b");
        assert!(matches!(merge(sides), MergeOutcome::Clean(text) if text == want));
    }
}
