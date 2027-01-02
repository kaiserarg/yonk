//! An enum that one side wraps in a namespace, or takes out of one, without
//! touching its lines conflicts like one that stays where it is
//! (`merge/rewrapped_enums.rs`).

use std::path::Path;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Comments that keep git's line merge from seeing a conflict.
const NOTES: &str = "// One.\n// Two.\n// Three.\n";
const AFTER: &str = "\nexport function after() {\n  return 1;\n}\n";
/// A member without a value, which counts from `a`.
const X: &str = "x,\n";

/// An enum `name` that starts at `a`, with `more` before its last member.
fn counted(name: &str, a: u32, more: &str) -> String {
    format!("enum {name} {{\na = {a},\n{NOTES}{more}z = 90,\n}}\n")
}

fn wrap(head: &str, inner: &str) -> String {
    format!("{head} {{\n{inner}}}\n")
}

/// Both side orders, in a `.ts` and a `.tsx` file, with a function after the
/// enums.
fn merges(base: &str, one: &str, other: &str) -> Vec<MergeOutcome> {
    let [base, one, other] = [base, one, other].map(|v| format!("{v}{AFTER}"));
    let mut out = Vec::new();
    for path in ["a.ts", "a.tsx"] {
        for (ours, theirs) in [(&one, &other), (&other, &one)] {
            let opts = MergeOptions::default();
            out.push(merge_files(Path::new(path), &base, ours, theirs, &opts).unwrap());
        }
    }
    out
}

fn assert_conflict(what: &str, base: &str, one: &str, other: &str) {
    for r in merges(base, one, other) {
        assert!(matches!(r, MergeOutcome::Conflict { .. }), "{what}: {r:?}");
    }
}

fn assert_clean(what: &str, base: &str, one: &str, other: &str, want: &str) {
    let want = format!("{want}{AFTER}");
    for r in merges(base, one, other) {
        assert!(
            matches!(&r, MergeOutcome::Clean(t) if *t == want),
            "{what}: {r:?}"
        );
    }
}

const SCOPES: [&str; 5] = [
    "namespace M",
    "export namespace M.N",
    "declare module 'm'",
    "declare global",
    "function g()",
];

#[test]
fn a_shifted_value_in_a_wrapped_enum_conflicts() {
    for scope in SCOPES {
        // The enum at the top of the file, and in a function.
        for around in [None, Some("function f()")] {
            let of = |a, more| {
                let text = counted("A", a, more);
                around.map_or(text.clone(), |f| wrap(f, &text))
            };
            let what = format!("{scope}, {around:?}");
            // The side that wraps it changes the value, or adds the member.
            let base = of(1, "");
            assert_conflict(&what, &base, &wrap(scope, &of(50, "")), &of(1, X));
            assert_conflict(&what, &base, &wrap(scope, &of(1, X)), &of(50, ""));
            // A side takes the scope away.
            let base = wrap(scope, &of(1, ""));
            assert_conflict(&what, &base, &of(50, ""), &wrap(scope, &of(1, X)));
            assert_conflict(&what, &base, &of(1, X), &wrap(scope, &of(50, "")));
        }
    }
}

/// An old member without a value that both sides make count from another place.
#[test]
fn two_new_starts_in_a_wrapped_enum_conflict() {
    let of = |one: &str, two: &str| format!("enum A {{\na = 1,\n{one}{NOTES}{two}b,\n}}\n");
    let (base, one, other) = (of("", ""), of("n = 5,\n", ""), of("", "w = 50,\n"));
    assert_conflict("wrapped", &base, &wrap("namespace M", &one), &other);
    assert_conflict("wrapped", &base, &one, &wrap("namespace M", &other));
}

/// The versions of an enum are found when there are more of its name, or when
/// it was renamed.
#[test]
fn a_wrapped_enum_is_found_among_others() {
    let other = "enum A {\nq = 7,\n}\n";
    let base = counted("A", 1, "");
    let (fifty, added) = (counted("A", 50, ""), counted("A", 1, X));
    let m = |inner: &str| wrap("namespace M", inner);
    assert_conflict(
        "a new one takes its place",
        &base,
        &format!("{}{other}", m(&fifty)),
        &added,
    );
    let f = |inner: &str| wrap("function f()", inner);
    assert_conflict(
        "another one before it",
        &format!("{}{base}", f(other)),
        &format!("{}{}", f(other), m(&fifty)),
        &format!("{}{added}", f(other)),
    );
    assert_conflict("renamed", &base, &m(&counted("B", 50, "")), &added);
}

#[test]
fn other_changes_beside_a_wrapped_enum_merge_clean() {
    let m = |inner: &str| wrap("namespace M", inner);
    let base = counted("A", 1, "");
    let added = counted("A", 1, X);
    assert_clean("only wrapped", &base, &m(&base), &added, &m(&added));

    // `x` has a value of its own. `v` has none, and counts from the top.
    let of = |a, more| counted("A", a, more).replace("a =", "v,\na =");
    assert_clean(
        "valued",
        &of(1, ""),
        &m(&of(50, "")),
        &of(1, "x = 7,\n"),
        &m(&of(50, "x = 7,\n")),
    );

    // The value is that of another enum with the same name.
    let two = |a, more| {
        let g = wrap("function g()", &counted("A", 1, more));
        format!("{}{g}", wrap("function f()", &counted("A", a, "")))
    };
    assert_clean(
        "another enum",
        &two(1, ""),
        &m(&two(50, "")),
        &two(1, X),
        &m(&two(50, X)),
    );
}

/// A value on lines of its own that a side only indents is no change of it.
#[test]
fn an_indented_value_is_no_change() {
    let of = |pad: &str, more: &str| {
        let text = format!(
            "enum A {{\n  a =\n    10,\n{more}  // One.\n  // Two.\n  // Three.\n  b = 71,\n  // Four.\n  c,\n}}\n"
        );
        let lines = text.lines().map(|l| format!("{pad}{l}\n"));
        lines.collect::<String>()
    };
    let m = |inner: &str| wrap("declare global", inner);
    assert_clean(
        "indented",
        &of("", ""),
        &m(&of("  ", "")),
        &of("", "  x,\n"),
        &m(&of("  ", "  x,\n")),
    );
}

/// The same in an enum that was in a scope before, and that a side puts in one
/// more. Only the value's line is indented: git conflicts if all are.
#[test]
fn an_indented_value_in_a_scope_is_no_change() {
    let of = |pad: &str, more: &str| {
        format!("enum A {{\na =\n{pad}10,\n{NOTES}{more}b = 71,\nc,\n}}\n")
    };
    let m = |inner: &str| wrap("namespace M", inner);
    let n = |inner: &str| m(&wrap("namespace N", inner));
    assert_clean(
        "indented",
        &m(&of("", "")),
        &n(&of("  ", "")),
        &m(&of("", X)),
        &n(&of("  ", X)),
    );
}

/// Whitespace in a string is part of the value, so more of it is a change.
#[test]
fn an_indented_string_is_a_change() {
    for (open, close) in [("`p", "`"), ("'p\\", "'")] {
        let of = |pad: &str, more: &str| {
            format!("enum A {{\na = {open}\n{pad}q{close}.length,\n{NOTES}{more}z = 90,\n}}\n")
        };
        let m = |inner: &str| wrap("namespace M", inner);
        let (base, longer, added) = (of("", ""), of("  ", ""), of("", X));
        assert_conflict("wrapped", &base, &m(&longer), &added);
        assert_conflict("in a scope", &m(&base), &m(&longer), &m(&added));
    }
}
