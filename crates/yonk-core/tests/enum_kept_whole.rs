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

/// It counts on through older members without a value, back to the one with a
/// value.
#[test]
fn a_shifted_value_further_back_conflicts() {
    let list = |parts: &[&[&'static str]]| parts.concat();
    let (n1, n2) = (
        ["// One.", "// Two.", "// Three."],
        ["// Four.", "// Five."],
    );
    let end = ["z = 90,"];
    // `a` to `c` (`head` and `mid`), and what follows the comments after each.
    let of = |head: &[&'static str], mid: &[&'static str], tail: &[&'static str]| {
        list(&[head, &n1, mid, &n2, tail, &end])
    };
    let base = of(&["a = 1,"], &["b,", "c,"], &[]);
    let one = of(&["a = 1,"], &["b,", "c,"], &["x,"]);
    for other in [
        of(&["a = 50,"], &["b,", "c,"], &[]),
        of(&["a,"], &["b,", "c,"], &[]),
        of(&[], &["b,", "c,"], &[]),
        of(&["a = 1,"], &["b = 50,", "c,"], &[]),
        of(&["a = 1,", "w = 50,"], &["b,", "c,"], &[]),
    ] {
        assert_conflict_inside(HEADS[0], &base, &one, &other);
    }
    // Two new ones, and a first member that had no value.
    let two = of(&["a = 1,"], &["b,", "c,"], &["x,", "y,"]);
    let moved = of(&["a = 50,"], &["b,", "c,"], &[]);
    assert_conflict_inside(HEADS[0], &base, &two, &moved);
    assert_conflict_inside(
        HEADS[0],
        &of(&["a,"], &["b,"], &[]),
        &of(&["a,"], &["b,"], &["x,"]),
        &of(&["a = 50,"], &["b,"], &[]),
    );
    // `one` drops a member, and `other` adds one with a value beside it.
    assert_conflict_inside(
        HEADS[0],
        &list(&[&["a = 1,", "m,"], &n1, &["b,"], &n2, &end]),
        &list(&[&["a = 1,"], &n1, &["b,"], &n2, &["x,"], &end]),
        &list(&[&["a = 1,", "m,"], &n1, &["w = 50,", "b,"], &n2, &end]),
    );
    // `one` drops the member that stood between the two.
    assert_conflict_inside(
        HEADS[0],
        &list(&[&n1, &["a = 1,"], &n2, &["b,"], &n1, &end]),
        &list(&[&n1, &n2, &["b,", "x,"], &n1, &end]),
        &list(&[&["w = 50,"], &n1, &["a = 1,"], &n2, &["b,"], &n1, &end]),
    );
    assert_conflict_inside(
        HEADS[0],
        &list(&[&["a,"], &n1, &n2, &["b,"], &end]),
        &list(&[&n1, &n2, &["x,", "b,"], &end]),
        &list(&[&["a,"], &n1, &["w = 50,"], &n2, &["b,"], &end]),
    );
}

/// What a new member does not count from may change.
#[test]
fn a_value_that_does_not_count_merges_clean() {
    let of = |a: &'static str, mid: &[&'static str], x: &[&'static str]| {
        let (n1, n2) = (["// One.", "// Two."], ["// Three.", "// Four."]);
        [&[a], &n1[..], mid, &n2, x, &["z = 90,"]].concat()
    };
    for (was, mid) in [
        // A value between the two: an old one, one that `one` gives an old
        // member, and a new one.
        (["b = 5,", "c,"].as_slice(), ["b = 5,", "c,"].as_slice()),
        (&["b,", "c,"], &["b = 5,", "c,"]),
        (&["b,", "c,"], &["n = 5,", "b,", "c,"]),
    ] {
        let (base, other) = (of("a = 1,", was, &[]), of("a = 50,", was, &[]));
        let one = of("a = 1,", mid, &["x,"]);
        let want = of("a = 50,", mid, &["x,"]);
        assert_clean(HEADS[0], &base, &one, &other, &want);
    }
    // Both sides change the value alike.
    let (base, other) = (of("a = 1,", &["b,"], &[]), of("a = 50,", &["b,"], &[]));
    let one = of("a = 50,", &["b,"], &["x,"]);
    assert_clean(HEADS[0], &base, &one, &other, &one);
    // No value changes: a member more in the middle of a plain list.
    let base = of("a,", &["b,", "c,"], &[]);
    let one = of("a,", &["b,", "c,"], &["x,"]);
    let other = of("a,", &["w,", "b,", "c,"], &[]);
    let want = of("a,", &["w,", "b,", "c,"], &["x,"]);
    assert_clean(HEADS[0], &base, &one, &other, &want);
}

/// A new member can count from a new one with a value, and what the other side
/// adds can land between the two.
#[test]
fn a_value_added_after_a_new_start_conflicts() {
    let (n1, n2) = (
        ["// One.", "// Two.", "// Three."],
        ["// Four.", "// Five.", "// Six."],
    );
    let of = |start: &[&'static str], mid: &[&'static str], x: &[&'static str]| {
        [start, &n1, mid, &n2, x, &["z = 90,"]].concat()
    };
    let (w, x) = (["w = 50,"].as_slice(), ["x,"].as_slice());
    let a = ["a = 1,"].as_slice();
    let n = ["a = 1,", "n = 5,"].as_slice();
    for (base, one, other) in [
        (of(a, &[], &[]), of(n, &[], x), of(a, w, &[])),
        // Two that count from it, side by side or apart.
        (of(a, &[], &[]), of(n, &[], &["x,", "y,"]), of(a, w, &[])),
        (
            of(a, &[], &[]),
            of(&["a = 1,", "n = 5,", "y,"], &[], x),
            of(a, w, &[]),
        ),
        // Nothing stands before the new start.
        (of(&[], &[], &[]), of(&["n = 5,"], &[], x), of(&[], w, &[])),
        // `one` drops the value of an old member.
        (
            [a, &n1, &["x = 3,", "z = 90,"]].concat(),
            [n, &n1, &["x,", "z = 90,"]].concat(),
            [a, &n1[..1], w, &n1[1..], &["x = 3,", "z = 90,"]].concat(),
        ),
        // `other` deletes the member before the start, or the one after `x`.
        (of(a, &[], &[]), of(n, &[], x), of(&[], w, &[])),
        (
            [of(a, &[], &[]), n1.to_vec(), vec!["q = 99,"]].concat(),
            [of(n, &[], x), n1.to_vec(), vec!["q = 99,"]].concat(),
            [a, &n1, w, &n2, &n1, &["q = 99,"]].concat(),
        ),
        // Both add the start.
        (of(a, &[], &[]), of(n, &[], x), of(n, w, &[])),
    ] {
        assert_conflict_inside(HEADS[0], &base, &one, &other);
    }
}

#[test]
fn a_new_start_that_nothing_cuts_off_merges_clean() {
    let (n1, n2) = (
        ["// One.", "// Two.", "// Three."],
        ["// Four.", "// Five.", "// Six."],
    );
    let of = |start: &[&'static str], mid: &[&'static str], x: &[&'static str]| {
        [start, &n1, mid, &n2, x, &["z = 90,"]].concat()
    };
    let (w, x) = (["w = 50,"].as_slice(), ["x,"].as_slice());
    let a = ["a = 1,"].as_slice();
    let n = ["a = 1,", "n = 5,"].as_slice();
    let both = ["a = 1,", "n = 5,", "x,"].as_slice();
    for (base, one, other, want) in [
        // The two are added in one piece.
        (
            of(a, &[], &[]),
            of(both, &[], &[]),
            of(a, w, &[]),
            of(both, w, &[]),
        ),
        // The value before the start does not count, nor does a member gone.
        (
            of(a, &[], &[]),
            of(a, &["n = 5,"], x),
            of(&["a = 7,"], &[], &[]),
            of(&["a = 7,"], &["n = 5,"], x),
        ),
        (
            of(&["k = 0,", "// K.", "a = 1,"], &[], &[]),
            of(&["k = 0,", "// K.", "a = 1,", "n = 5,"], &[], x),
            of(&["// K.", "a = 1,"], &[], &[]),
            of(&["// K.", "a = 1,", "n = 5,"], &[], x),
        ),
        // Both add the start.
        (
            of(a, &[], &[]),
            of(n, &[], x),
            of(n, &[], &[]),
            of(n, &[], x),
        ),
    ] {
        assert_clean(HEADS[0], &base, &one, &other, &want);
    }
}

/// Both sides make an old member without a value count from another place: the
/// merge has the value of one side, and the other's is gone.
#[test]
fn two_new_starts_for_an_old_member_conflict() {
    let note = ["// One.", "// Two.", "// Three."];
    let of = |head: &[&'static str], tail: &[&'static str]| [head, &note, tail].concat();
    for (base, one, other) in [
        // The later start is that of `other`, next to `b` or further back.
        (
            of(&["a = 1,"], &["b,"]),
            of(&["a = 1,", "n = 5,"], &["b,"]),
            of(&["a = 1,"], &["w = 50,", "b,"]),
        ),
        (
            of(&["a = 1,"], &["c,", "b,"]),
            of(&["a = 1,", "n = 5,"], &["c,", "b,"]),
            of(&["a = 1,"], &["c,", "w = 50,", "b,"]),
        ),
        // The count began at the top.
        (
            of(&["a,"], &["b,"]),
            of(&["n = 5,", "a,"], &["b,"]),
            of(&["a,"], &["w = 50,", "b,"]),
        ),
        // Old members get the values.
        (
            of(&["a = 1,", "c,"], &["d,", "b,"]),
            of(&["a = 1,", "c = 5,"], &["d,", "b,"]),
            of(&["a = 1,", "c,"], &["d = 50,", "b,"]),
        ),
        // One value, but not as far from `b`.
        (
            of(&["a = 1,"], &["c,", "b,"]),
            of(&["a = 1,", "n = 5,"], &["c,", "b,"]),
            of(&["a = 1,"], &["c,", "w = 5,", "b,"]),
        ),
        // Both sides take the value of `b` away.
        (
            of(&["a = 1,"], &["// Four.", "b = 2,"]),
            of(&["a = 1,", "n = 5,"], &["// Four.", "b,"]),
            of(&["a = 1,", "w = 50,"], &["// Four.", "b,"]),
        ),
    ] {
        assert_conflict_inside(HEADS[0], &base, &one, &other);
    }
}

/// Two declarations of one enum: each counts on its own.
#[test]
fn two_new_starts_in_one_of_two_declarations_conflict() {
    let plain = "enum A {\n  z = 1,\n  b,\n}\n";
    let text = |head: &str, tail: &str| {
        let note = "  // One.\n  // Two.\n  // Three.\n";
        let changed = format!("enum A {{\n  a = 1,\n{head}{note}{tail}  b,\n}}\n");
        [format!("{plain}{changed}"), format!("{changed}{plain}")]
    };
    let (base, one) = (text("", ""), text("  n = 5,\n", ""));
    let other = text("", "  w = 50,\n");
    for i in 0..2 {
        for (o, t) in [(&one, &other), (&other, &one)] {
            let r = merge_as(ConflictStyle::Merge, &base[i], &o[i], &t[i]);
            assert!(matches!(r, MergeOutcome::Conflict { .. }), "{r:?}");
        }
    }
}

/// No rival values: one side leaves the value alone, or both give the same.
#[test]
fn starts_that_agree_merge_clean() {
    let note = ["// One.", "// Two.", "// Three."];
    let of = |head: &[&'static str], tail: &[&'static str]| [head, &note, tail].concat();
    for (base, one, other, want) in [
        // The member that it counted from changes: the new start cuts `b` off.
        (
            of(&["a = 1,"], &["b,"]),
            of(&["a = 50,"], &["b,"]),
            of(&["a = 1,"], &["w = 70,", "b,"]),
            of(&["a = 50,"], &["w = 70,", "b,"]),
        ),
        // A new name for the member that it counts from.
        (
            of(&["a = 1,"], &["b,"]),
            of(&["z = 1,"], &["b,"]),
            of(&["a = 1,"], &["w = 50,", "b,"]),
            of(&["z = 1,"], &["w = 50,", "b,"]),
        ),
        // The top of the enum, written out.
        (
            of(&["a,"], &["b,"]),
            of(&["a = 0,"], &["b,"]),
            of(&["a,"], &["w = 50,", "b,"]),
            of(&["a = 0,"], &["w = 50,", "b,"]),
        ),
        // Two names, one value.
        (
            of(&["a = 1,"], &["b,"]),
            of(&["a = 1,", "n = 5,"], &["b,"]),
            of(&["a = 1,"], &["w = 5,", "b,"]),
            of(&["a = 1,", "n = 5,"], &["w = 5,", "b,"]),
        ),
        // `b` has a value of its own in between.
        (
            of(&["a = 1,"], &["b = 3,", "c,"]),
            of(&["a = 1,", "n = 5,"], &["b = 3,", "c,"]),
            of(&["a = 1,"], &["b = 3,", "w = 50,", "c,"]),
            of(&["a = 1,", "n = 5,"], &["b = 3,", "w = 50,", "c,"]),
        ),
    ] {
        assert_clean(HEADS[0], &base, &one, &other, &want);
    }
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

/// Comments that keep git's line merge from seeing a conflict.
const NOTES: &str = "// One.\n// Two.\n// Three.\n";

/// An enum `name` whose member `x` counts from `a`, if `x` is in it.
fn counted(name: &str, a: u32, x: &str) -> String {
    format!("enum {name} {{\na = {a},\n{NOTES}{x}z = 90,\n}}\n")
}

/// Both side orders conflict.
fn assert_conflict(what: &str, base: &str, one: &str, other: &str) {
    for (ours, theirs) in [(one, other), (other, one)] {
        let r = merge_as(ConflictStyle::Merge, base, ours, theirs);
        assert!(matches!(r, MergeOutcome::Conflict { .. }), "{what}: {r:?}");
    }
}

/// An enum that is part of a larger unit follows the rule of one at the top.
#[test]
fn a_shifted_value_in_another_unit_conflicts() {
    for (head, tail) in [
        ("namespace M {\nexport ", "}\n"),
        ("export namespace M.N {\nnamespace K {\n", "}\n}\n"),
        // The namespace has the name of its enum.
        ("namespace A {\nexport ", "}\n"),
        ("declare module 'm' {\nexport ", "}\n"),
        ("function f() {\n", "return A;\n}\n"),
        ("export default function () {\n", "return A;\n}\n"),
        ("const f = () => {\n", "return A;\n};\n"),
        ("class C {\nm() {\n", "return A;\n}\n}\n"),
        ("export const o = {\nm() {\n", "return A;\n},\n};\n"),
        ("describe('s', () => {\n", "it('a', () => {});\n});\n"),
        ("describe('s', () => {\nit('a', () => {\n", "});\n});\n"),
    ] {
        let of = |a, x| format!("{head}{}{tail}", counted("A", a, x));
        assert_conflict(head, &of(1, ""), &of(50, ""), &of(1, "x,\n"));
    }
}

/// The two versions of an enum are found when a side renames it or what is
/// around it, or when there are more of that name.
#[test]
fn a_shifted_value_in_a_renamed_scope_conflicts() {
    let f = |name: &str, a, x| format!("function {name}() {{\n{}}}\n", counted("A", a, x));
    let ns = |parts: &[String]| format!("namespace M {{\n{}}}\n", parts.concat());
    let x = "x,\n";
    for (what, base, one, other) in [
        ("function", f("f", 1, ""), f("g", 50, ""), f("f", 1, x)),
        (
            "function in a namespace",
            ns(&[f("f", 1, "")]),
            ns(&[f("g", 50, "")]),
            ns(&[f("f", 1, x)]),
        ),
        (
            "one of two functions",
            ns(&[f("f", 1, ""), f("g", 1, "")]),
            ns(&[f("f", 1, ""), f("h", 50, "")]),
            ns(&[f("f", 1, ""), f("g", 1, x)]),
        ),
        (
            "enum",
            ns(&[counted("A", 1, "")]),
            ns(&[counted("B", 50, "")]),
            ns(&[counted("A", 1, x)]),
        ),
        (
            "the second of two",
            ns(&[f("f", 1, ""), f("g", 1, "")]),
            ns(&[f("f", 1, ""), f("g", 50, "")]),
            ns(&[f("f", 1, ""), f("g", 1, x)]),
        ),
        (
            "a new one before it",
            ns(&[f("g", 1, "")]),
            ns(&[f("f", 3, ""), f("g", 50, "")]),
            ns(&[f("g", 1, x)]),
        ),
    ] {
        assert_conflict(what, &base, &one, &other);
    }
}

#[test]
fn another_change_in_the_unit_of_an_enum_merges_clean() {
    let f = |name: &str, a, x| format!("function {name}() {{\n{}}}\n", counted("A", a, x));
    let two = |one: &str, two: &str| format!("namespace M {{\n{one}{two}}}\n");
    let x = "x,\n";
    for (base, one, other, want) in [
        // The value is that of another enum with the same name.
        (
            two(&f("f", 1, ""), &f("g", 1, "")),
            two(&f("f", 50, ""), &f("g", 1, "")),
            two(&f("f", 1, ""), &f("g", 1, x)),
            two(&f("f", 50, ""), &f("g", 1, x)),
        ),
        // No enum's.
        (
            two("let p = 1;\n\n\n", &counted("A", 1, "")),
            two("let p = 2;\n\n\n", &counted("A", 1, "")),
            two("let p = 1;\n\n\n", &counted("A", 1, x)),
            two("let p = 2;\n\n\n", &counted("A", 1, x)),
        ),
    ] {
        for (ours, theirs) in [(&one, &other), (&other, &one)] {
            let r = merge_as(ConflictStyle::Merge, &base, ours, theirs);
            assert!(matches!(&r, MergeOutcome::Clean(t) if *t == want), "{r:?}");
        }
    }
}
