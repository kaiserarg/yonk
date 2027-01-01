//! An enum that a member keeps whole in one version (a name with a dot, no
//! initializer, two members on a line) is whole in all three, so nothing that
//! a side adds to it lands outside its braces.

use std::path::Path;
use yonk_core::line::ConflictStyle;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// An enum of `members`, one a line, under `head`, and a function after it.
fn body(head: &str, members: &[&str]) -> String {
    let members: String = members.iter().map(|m| format!("  {m}\n")).collect();
    format!("{head}\n{members}}}\n\nfunction after() {{\n  return 1;\n}}\n")
}

fn merge_as(style: ConflictStyle, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = style;
    merge_files(Path::new("a.ts"), base, ours, theirs, &opts).unwrap()
}

/// Both side orders merge clean, to `want`.
fn assert_clean(head: &str, base: &[&str], one: &[&str], other: &[&str], want: &[&str]) {
    let [base, one, other, want] = [base, one, other, want].map(|m| body(head, m));
    for (ours, theirs) in [(&one, &other), (&other, &one)] {
        match merge_as(ConflictStyle::Merge, &base, ours, theirs) {
            MergeOutcome::Clean(text) => assert_eq!(text, want),
            MergeOutcome::Conflict { merged, .. } => panic!("conflict:\n{merged}"),
        }
    }
}

/// Both side orders conflict, in every style, with all markers between the
/// braces of the enum.
fn assert_conflict_inside(head: &str, base: &[&str], one: &[&str], other: &[&str]) {
    let [base, one, other] = [base, one, other].map(|m| body(head, m));
    for style in [
        ConflictStyle::Merge,
        ConflictStyle::Diff3,
        ConflictStyle::Zdiff3,
    ] {
        for (ours, theirs) in [(&one, &other), (&other, &one)] {
            let MergeOutcome::Conflict { merged, .. } = merge_as(style, &base, ours, theirs) else {
                panic!("clean:\nbase:\n{base}ours:\n{ours}theirs:\n{theirs}");
            };
            let lines: Vec<&str> = merged.lines().collect();
            let first = lines.iter().position(|l| l.starts_with("<<<<<<<")).unwrap();
            let last = (lines.iter().rposition(|l| l.starts_with(">>>>>>>"))).unwrap();
            assert_eq!(lines.iter().filter(|l| **l == head).count(), 1, "{merged}");
            let open = lines.iter().position(|l| *l == head).unwrap();
            let close = open + lines[open..].iter().position(|l| *l == "}").unwrap();
            assert!(open < first && last < close, "{merged}");
        }
    }
}

const HEADS: [&str; 4] = [
    "enum A {",
    "export enum A {",
    "export const enum A {",
    "declare enum A {",
];

#[test]
fn adds_at_two_places_merge_clean() {
    for head in HEADS {
        for new in [
            "'x.y' = 3,",
            "['x.y'] = 3,",
            "'x/y' = 3,",
            "'x#y' = 3,",
            "x,",
            "x = 3, y = 5,",
        ] {
            let base = ["a = 1,", "b = 2,"];
            let other = ["a = 1,", "b = 2,", "c = 4,"];
            assert_clean(
                head,
                &base,
                &[new, "a = 1,", "b = 2,"],
                &other,
                &[new, "a = 1,", "b = 2,", "c = 4,"],
            );
        }
    }
}

#[test]
fn an_enum_that_a_side_makes_splittable_merges_clean() {
    // Base is whole: ours removes the name that keeps it so.
    assert_clean(
        HEADS[0],
        &["'x.y' = 3,", "a = 1,", "b = 2,"],
        &["a = 1,", "b = 2,"],
        &["'x.y' = 3,", "a = 1,", "b = 2,", "c = 4,"],
        &["a = 1,", "b = 2,", "c = 4,"],
    );
}

#[test]
fn adds_at_one_place_conflict_between_the_braces() {
    for head in HEADS {
        for new in ["'x.y' = 3,", "x,", "x = 3, y = 5,"] {
            let base = ["a = 1,", "b = 2,"];
            let other = ["a = 1,", "b = 2,", "c = 4,"];
            assert_conflict_inside(head, &base, &["a = 1,", "b = 2,", new], &other);
        }
    }
}

#[test]
fn one_member_changed_by_both_sides_conflicts() {
    let base = ["a = 1,", "b = 2,", "c = 3,", "d = 4,"];
    for (one, other) in [
        // One name added at two places, in one spelling or two.
        (
            ["'x.y' = 9,", "a = 1,", "b = 2,", "c = 3,", "d = 4,"].as_slice(),
            ["a = 1,", "b = 2,", "c = 3,", "d = 4,", "\"x.y\" = 9,"].as_slice(),
        ),
        (
            &["x,", "a = 1,", "b = 2,", "c = 3,", "d = 4,"],
            &["a = 1,", "b = 2,", "c = 3,", "d = 4,", "x = 9,"],
        ),
        (
            &["'x',", "a = 1,", "b = 2,", "c = 3,", "d = 4,"],
            &["a = 1,", "b = 2,", "c = 3,", "d = 4,", "x = 9,"],
        ),
        // Moved by one, edited by the other.
        (
            &["d = 4,", "a = 1,", "'x.y' = 9,", "b = 2,", "c = 3,"],
            &["a = 1,", "b = 2,", "c = 3,", "d = 7,"],
        ),
    ] {
        let [b, o, t] = [&base, one, other].map(|m| body(HEADS[0], m));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let r = merge_as(ConflictStyle::Merge, &b, o, t);
            assert!(matches!(r, MergeOutcome::Conflict { .. }), "{r:?}");
        }
    }
}

/// A member without a value counts from the one before it, also when a
/// comment stands between them and git's line merge sees no conflict.
#[test]
fn a_shifted_value_conflicts() {
    let note = ["// One.", "// Two.", "// Three."];
    let list = |parts: &[&[&'static str]]| parts.concat();
    let base = list(&[&["a = 1,", "b = 2,"], &note, &["z = 90,"]]);
    let one = list(&[&["a = 1,", "b = 2,"], &note, &["x,", "z = 90,"]]);
    for other in [
        list(&[&["a = 1,", "b = 50,"], &note, &["z = 90,"]]),
        list(&[&["a = 1,", "b = 2,", "c = 70,"], &note, &["z = 90,"]]),
        list(&[&["a = 1,"], &note, &["z = 90,"]]),
    ] {
        assert_conflict_inside(HEADS[0], &base, &one, &other);
    }
    // Two new ones in a row count from the same member.
    let two = list(&[&["a = 1,", "b = 2,"], &note, &["x,", "y,", "z = 90,"]]);
    let moved = list(&[&["a = 1,", "b = 50,"], &note, &["z = 90,"]]);
    assert_conflict_inside(HEADS[0], &base, &two, &moved);
    // Nothing that `x` counts from changes: clean.
    let other = list(&[&["a = 9,", "b = 2,"], &note, &["z = 90,"]]);
    let want = list(&[&["a = 9,", "b = 2,"], &note, &["x,", "z = 90,"]]);
    assert_clean(HEADS[0], &base, &one, &other, &want);
    // A first member counts from 0, unless another comes before it.
    let base = list(&[&note, &["a = 1,", "b = 2,"]]);
    let one = list(&[&note, &["x,", "a = 1,", "b = 2,"]]);
    let other = list(&[&["w = 7,"], &note, &["a = 1,", "b = 2,"]]);
    assert_conflict_inside(HEADS[0], &base, &one, &other);
}

#[test]
fn an_empty_enum_conflicts_between_the_braces() {
    assert_conflict_inside(HEADS[0], &[], &["a = 1,"], &["b = 2,"]);
    assert_conflict_inside(
        HEADS[0],
        &["// None yet."],
        &["// None yet.", "a = 1,"],
        &["// None yet.", "b = 2,"],
    );
}

#[test]
fn an_enum_in_a_namespace_merges_clean() {
    let text = |members: &str| format!("namespace N {{\n  export enum A {{\n{members}  }}\n}}\n");
    let base = text("    a = 1,\n    b = 2,\n");
    let ours = text("    'x.y' = 3,\n    a = 1,\n    b = 2,\n");
    let theirs = text("    a = 1,\n    b = 2,\n    c = 4,\n");
    let want = text("    'x.y' = 3,\n    a = 1,\n    b = 2,\n    c = 4,\n");
    let r = merge_as(ConflictStyle::Merge, &base, &ours, &theirs);
    assert!(matches!(&r, MergeOutcome::Clean(t) if *t == want), "{r:?}");
}
