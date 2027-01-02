//! Two sides that make one old variant of a Rust enum count from another
//! place: the merge has the value of one side only, so it conflicts.

use std::path::Path;
use yonk_core::line::ConflictStyle;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const NOTE: [&str; 3] = ["// One.", "// Two.", "// Three."];

fn of(head: &[&'static str], tail: &[&'static str]) -> Vec<&'static str> {
    [head, &NOTE, tail].concat()
}

/// An enum of `variants`, one a line, and a function after it.
fn body(variants: &[&str]) -> String {
    let variants: String = variants.iter().map(|m| format!("    {m}\n")).collect();
    format!("#[repr(u8)]\npub enum A {{\n{variants}}}\n\nfn after() -> u8 {{\n    1\n}}\n")
}

fn merge_as(style: ConflictStyle, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = style;
    merge_files(Path::new("a.rs"), base, ours, theirs, &opts).unwrap()
}

/// Both side orders merge clean, to `want`.
fn assert_clean(base: &str, one: &str, other: &str, want: &str) {
    for (ours, theirs) in [(one, other), (other, one)] {
        match merge_as(ConflictStyle::Merge, base, ours, theirs) {
            MergeOutcome::Clean(text) => assert_eq!(text, want),
            MergeOutcome::Conflict { merged, .. } => panic!("conflict:\n{merged}"),
        }
    }
}

/// The text with one side taken in each conflict (`<`: ours, `=`: theirs).
fn take(merged: &str, side: char) -> String {
    let mut at = ' ';
    let mut out = String::new();
    for line in merged.split_inclusive('\n') {
        match line.chars().next() {
            Some(c @ ('<' | '|' | '=')) if line.starts_with(&c.to_string().repeat(7)) => at = c,
            Some('>') if line.starts_with(">>>>>>>") => at = ' ',
            _ if at == ' ' || at == side => out.push_str(line),
            _ => {}
        }
    }
    out
}

/// Both side orders conflict, in every style, and each side can be taken whole.
fn assert_conflict(base: &str, one: &str, other: &str) -> String {
    let mut last = String::new();
    for style in [
        ConflictStyle::Diff3,
        ConflictStyle::Zdiff3,
        ConflictStyle::Merge,
    ] {
        for (ours, theirs) in [(other, one), (one, other)] {
            let MergeOutcome::Conflict { merged, .. } = merge_as(style, base, ours, theirs) else {
                panic!("clean:\nbase:\n{base}ours:\n{ours}theirs:\n{theirs}");
            };
            assert_eq!(take(&merged, '<'), ours, "{merged}");
            assert_eq!(take(&merged, '='), theirs, "{merged}");
            last = merged;
        }
    }
    last
}

#[test]
fn two_new_starts_for_an_old_variant_conflict() {
    for (base, one, other) in [
        // The later start is that of `other`, next to `B` or further back.
        (
            of(&["A = 1,"], &["B,"]),
            of(&["A = 1,", "N = 5,"], &["B,"]),
            of(&["A = 1,"], &["W = 50,", "B,"]),
        ),
        (
            of(&["A = 1,"], &["C,", "B,"]),
            of(&["A = 1,", "N = 5,"], &["C,", "B,"]),
            of(&["A = 1,"], &["C,", "W = 50,", "B,"]),
        ),
        // The count began at the top.
        (
            of(&["A,"], &["B,"]),
            of(&["N = 5,", "A,"], &["B,"]),
            of(&["A,"], &["W = 50,", "B,"]),
        ),
        // Old variants get the values.
        (
            of(&["A = 1,", "C,"], &["D,", "B,"]),
            of(&["A = 1,", "C = 5,"], &["D,", "B,"]),
            of(&["A = 1,", "C,"], &["D = 50,", "B,"]),
        ),
        // One value, but not as far from `B`.
        (
            of(&["A = 1,"], &["C,", "B,"]),
            of(&["A = 1,", "N = 5,"], &["C,", "B,"]),
            of(&["A = 1,"], &["C,", "W = 5,", "B,"]),
        ),
        // `B` holds data, has an attribute, and has no comma.
        (
            of(&["A = 1,"], &["#[x]", "B(u8)"]),
            of(&["A = 1,", "N = 5,"], &["#[x]", "B(u8)"]),
            of(&["A = 1,"], &["W = 50,", "#[x]", "B(u8)"]),
        ),
    ] {
        let [base, one, other] = [base, one, other].map(|v| body(&v));
        let merged = assert_conflict(&base, &one, &other);
        // All of it between the braces.
        let at = |s: &str| merged.find(s).unwrap();
        assert!(at("enum A {") < at("<<<<<<<") && at(">>>>>>>") < at("\n}"), "{merged}");
    }
}

/// An enum that is not at the top of the file, or is there twice.
#[test]
fn an_enum_in_any_place_conflicts() {
    let [base, one, other] = [
        of(&["A = 1,"], &["B,"]),
        of(&["A = 1,", "N = 5,"], &["B,"]),
        of(&["A = 1,"], &["W = 50,", "B,"]),
    ]
    .map(|v| body(&v));
    let plain = body(&["Z = 1,", "B,"]);
    for (head, tail) in [
        ("mod m {\n", "}\n"),
        ("fn f() {\n", "}\n"),
        ("impl T for X {\n    fn f() {\n", "    }\n}\n"),
        ("const _: () = {\n", "};\n"),
        // Two of one name, say under two `cfg`s.
        (plain.as_str(), ""),
        ("", plain.as_str()),
    ] {
        let [b, o, t] = [&base, &one, &other].map(|s| format!("{head}{s}{tail}"));
        assert_conflict(&b, &o, &t);
    }
}

/// The rest of the file merges, and an enum without lines of its own makes the
/// whole file conflict.
#[test]
fn only_the_enum_conflicts() {
    let [base, one, other] = [
        of(&["A = 1,"], &["B,"]),
        of(&["A = 1,", "N = 5,"], &["B,"]),
        of(&["A = 1,"], &["W = 50,", "B,"]),
    ]
    .map(|v| body(&v));
    let one = one.replace("    1\n", "    2\n");
    let other = format!("{other}\nfn more() {{}}\n");
    let MergeOutcome::Conflict { merged, conflicts } =
        merge_as(ConflictStyle::Merge, &base, &one, &other)
    else {
        panic!("clean");
    };
    assert_eq!(conflicts, 1, "{merged}");
    let end = merged.split(">>>>>>>").nth(1).unwrap();
    assert!(end.contains("    2\n") && end.contains("fn more()"), "{merged}");

    let [b, o, t] = [&base, &one, &other].map(|s| s.replace("]\npub", "] pub"));
    assert_conflict(&b, &o, &t);
}

/// No rival values: one side leaves the value alone, or both give the same.
#[test]
fn starts_that_agree_merge_clean() {
    for (base, one, other, want) in [
        // No start at all: two adds to a plain enum.
        (
            of(&["A,"], &["B,"]),
            of(&["A,", "N,"], &["B,"]),
            of(&["A,"], &["W,", "B,"]),
            of(&["A,", "N,"], &["W,", "B,"]),
        ),
        // One new start, and a variant more.
        (
            of(&["A = 1,"], &["B,"]),
            of(&["A = 1,", "N = 5,"], &["B,"]),
            of(&["A = 1,"], &["B,", "W,"]),
            of(&["A = 1,", "N = 5,"], &["B,", "W,"]),
        ),
        // The variant that it counted from changes: the new start cuts `B` off.
        (
            of(&["A = 1,"], &["B,"]),
            of(&["A = 50,"], &["B,"]),
            of(&["A = 1,"], &["W = 70,", "B,"]),
            of(&["A = 50,"], &["W = 70,", "B,"]),
        ),
        // The top of the enum, written out.
        (
            of(&["A,"], &["B,"]),
            of(&["A = 0,"], &["B,"]),
            of(&["A,"], &["W = 50,", "B,"]),
            of(&["A = 0,"], &["W = 50,", "B,"]),
        ),
        // `B` has a value of its own in between.
        (
            of(&["A = 1,"], &["B = 3,", "C,"]),
            of(&["A = 1,", "N = 5,"], &["B = 3,", "C,"]),
            of(&["A = 1,"], &["B = 3,", "W = 50,", "C,"]),
            of(&["A = 1,", "N = 5,"], &["B = 3,", "W = 50,", "C,"]),
        ),
    ] {
        let [base, one, other, want] = [base, one, other, want].map(|v| body(&v));
        assert_clean(&base, &one, &other, &want);
    }
}
