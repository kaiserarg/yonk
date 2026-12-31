//! One member that both sides add to one type, spelled in two ways. `k`,
//! `'k'`, `"k"` and `['k']` are one name, so two method signatures are one
//! method with two types, as when both sides write `k`: a conflict, not two
//! overloads that nobody wrote.

use std::path::Path;
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

const FIRST: &str = "first(): void;";
const LAST: &str = "last(): void;";

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors")
    .outcome
}

/// `members`, one a line, in the type that `open` starts.
fn file(open: &str, members: &[&str]) -> String {
    let lines: String = members.iter().map(|m| format!("  {m}\n")).collect();
    format!("{open} {{\n{lines}}}\n")
}

const TYPES: [&str; 3] = [
    "interface A",
    "export type A =",
    "abstract class A",
];

/// `member` in the type `open`: in a class it has to be abstract.
fn in_type(open: &str, member: &str) -> String {
    let prefix = if open.contains("class") { "abstract " } else { "" };
    format!("{prefix}{member}")
}

/// Merges `one` and `other`, each added by a side where `at` says: both after
/// the last member, or ours after the first and theirs after the last.
fn added(open: &str, one: &str, other: &str, apart: bool) -> MergeOutcome {
    let [first, last, one, other] = [FIRST, LAST, one, other].map(|m| in_type(open, m));
    let base = file(open, &[&first, &last]);
    let ours = if apart {
        file(open, &[&first, &one, &last])
    } else {
        file(open, &[&first, &last, &one])
    };
    let theirs = file(open, &[&first, &last, &other]);
    merge("a.ts", &base, &ours, &theirs)
}

#[test]
fn one_name_in_two_spellings_conflicts() {
    for (one, other) in [
        ("k(): 7;", "k(): 8;"),
        ("k(): 7;", "'k'(): 8;"),
        ("k(): 7;", "\"k\"(): 8;"),
        ("k(): 7;", "['k'](): 8;"),
        ("'k'(): 7;", "\"k\"(): 8;"),
        ("['k'](): 7;", "[\"k\"](): 8;"),
        ("[1](): 7;", "1(): 8;"),
        ("'1'(): 7;", "1(): 8;"),
        ("0x1(): 7;", "1(): 8;"),
        ("'a-b'(): 7;", "[\"a-b\"](): 8;"),
        ("'a.b'(): 7;", "['a.b'](): 8;"),
        ("k(a: string): 7;", "'k'(a: number): 8;"),
        // Also with what doesn't count in brackets.
        ("k(): 7;", "[ 'k' ](): 8;"),
        ("'k'(): 7;", "[`k`](): 8;"),
        ("['k'](): 7;", r"['\x6b'](): 8;"),
        ("1(): 7;", "[ 0x1 /* one */ ](): 8;"),
        ("[k](): 7;", "[ k ](): 8;"),
        ("[k](): 7;", "[k as any](): 8;"),
        ("['constructor'](): 7;", "[ \"constructor\" ](): 8;"),
    ] {
        for open in TYPES {
            for (one, other) in [(one, other), (other, one)] {
                let out = added(open, one, other, false);
                assert!(out.conflicts() > 0, "{open}: {one} {other}\n{}", out.text());
            }
        }
    }
}

/// Far apart, two spellings are merged as one spelling is.
#[test]
fn one_name_added_at_two_places_conflicts() {
    for (one, other) in [
        ("k(): 7;", "k(): 8;"),
        ("k(): 7;", "'k'(): 8;"),
        ("['k'](): 7;", "k(): 8;"),
        ("[1](): 7;", "1(): 8;"),
    ] {
        for open in TYPES {
            let out = added(open, one, other, true);
            assert!(out.conflicts() > 0, "{open}: {one} {other}\n{}", out.text());
        }
    }
}

/// Names that only look alike are two members.
#[test]
fn two_names_merge_clean() {
    for (one, other) in [
        ("k(): 7;", "'j'(): 8;"),
        ("k(): 7;", "[k](): 8;"),
        ("'()'(): 7;", "(): 8;"),
        ("'new()'(): 7;", "new (): 8;"),
        ("'get k'(): 7;", "get k(): 8;"),
        ("'[k]'(): 7;", "[k](): 8;"),
        ("'01'(): 7;", "1(): 8;"),
        ("'k '(): 7;", "k(): 8;"),
        ("'k'(): 7;", "[ k ](): 8;"),
    ] {
        for (one, other) in [(one, other), (other, one)] {
            let out = added("interface A", one, other, false);
            let want = |a: &str, b: &str| file("interface A", &[FIRST, LAST, a, b]);
            assert_eq!(out.conflicts(), 0, "{one} {other}\n{}", out.text());
            assert!(
                [want(one, other), want(other, one)].iter().any(|w| w == out.text()),
                "{one} {other}\n{}",
                out.text()
            );
        }
    }
}

/// One side writes the names in another way, the other edits a member: the
/// member is still known as the same one.
#[test]
fn a_new_spelling_is_no_new_member() {
    let base = file("interface A", &["'k'(", "  a: 1,", "  b: 2,", "): 7;", LAST]);
    let ours = base.replace("'k'", "k");
    let theirs = base.replace("b: 2", "b: 3");
    let out = merge("a.ts", &base, &ours, &theirs);
    assert_eq!(out.conflicts(), 0, "{}", out.text());
    assert_eq!(out.text(), ours.replace("b: 2", "b: 3"));
}

/// Overloads that a side already has in two spellings stay.
#[test]
fn overloads_in_two_spellings_stay() {
    let base = file("interface A", &["k(a: 1): 1;", "'k'(a: 2): 2;", LAST]);
    let ours = base.replace("a: 1", "a: 10");
    let theirs = base.replace(LAST, "last(): void;\n  more(): void;");
    let out = merge("a.ts", &base, &ours, &theirs);
    assert_eq!(out.conflicts(), 0, "{}", out.text());
    assert_eq!(out.text(), theirs.replace("a: 1", "a: 10"));
}
