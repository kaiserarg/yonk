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

/// A name with an escape is the name it stands for.
#[test]
fn one_name_with_an_escape_conflicts() {
    for (one, other) in [
        (r"'\x6b'(): 7;", "k(): 8;"),
        (r"'\x6b'(): 7;", "'k'(): 8;"),
        (r"'\x6b'(): 7;", "['k'](): 8;"),
        (r"'\x6b'(): 7;", r"\u006b(): 8;"),
        (r"'\x6b'(): 7;", r#""\x6b"(): 8;"#),
        (r"\u006b(): 7;", "k(): 8;"),
        (r"\u{6b}(): 7;", "k(): 8;"),
        (r"'a\x2db'(): 7;", "'a-b'(): 8;"),
        (r"'a\x2eb'(): 7;", "'a.b'(): 8;"),
        (r"'\x31'(): 7;", "0x1(): 8;"),
        (r"'a\\b'(): 7;", r"['a\\b'](): 8;"),
        (r"'\x6b'(a: string): 7;", "k(a: number): 8;"),
    ] {
        for open in TYPES {
            for (one, other) in [(one, other), (other, one)] {
                let out = added(open, one, other, false);
                assert!(out.conflicts() > 0, "{open}: {one} {other}\n{}", out.text());
                // The conflict holds both lines, and nothing is lost.
                for part in [FIRST, LAST, one, other] {
                    assert!(out.text().contains(part), "{open}: {part}\n{}", out.text());
                }
            }
        }
    }
}

/// At two places git is clean, and both stay, as they are written.
#[test]
fn an_escaped_overload_elsewhere_merges_clean() {
    let (one, other) = (r"'\x6b'(a: string): 7;", "k(a: number): 8;");
    let out = added("interface A", one, other, true);
    assert_eq!(out.conflicts(), 0, "{}", out.text());
    assert_eq!(out.text(), file("interface A", &[FIRST, one, LAST, other]));
}

/// Where git is clean, the two spellings change nothing: what else both sides
/// add twice still conflicts, and is not written twice.
#[test]
fn an_escaped_overload_elsewhere_hides_no_conflict() {
    let base = file("interface A", &[FIRST]);
    for (shared, conflicts) in [("k(a: 2): 2;", true), ("k(a: 1): 2;", false)] {
        let ours = file("interface A", &["k(a: 1): 2;", r"'\x6b'(): 2;", FIRST]);
        let theirs = file("interface A", &[FIRST, shared, r"\u006b(): 2;"]);
        let out = merge("a.ts", &base, &ours, &theirs);
        assert_eq!(out.conflicts() > 0, conflicts, "{}", out.text());
        if !conflicts {
            assert_eq!(out.text().matches(shared).count(), 1, "{}", out.text());
        }
    }
}

/// Other code around the two: it merges, and only the two conflict.
#[test]
fn the_rest_of_the_file_merges() {
    let g = |v: u8| format!("function g() {{\n  return {v};\n}}\n");
    let t = |m: &[&str]| file("interface A", &[&[FIRST, LAST], m].concat());
    let base = t(&[]) + &g(1);
    let ours = t(&[r"'\x6b'(): 7;"]) + &g(1);
    let theirs = t(&["k(): 8;"]) + &g(2);
    let out = merge("a.ts", &base, &ours, &theirs);
    assert_eq!(out.conflicts(), 1, "{}", out.text());
    assert!(out.text().ends_with(&g(2)), "{}", out.text());
}

/// A last member that one side deletes doesn't hide that the two meet.
#[test]
fn beside_a_deleted_member_it_conflicts() {
    let base = file("interface A", &[FIRST, LAST]);
    let ours = file("interface A", &[FIRST, r"'\x6b'(): 7;"]);
    let theirs = file("interface A", &[FIRST, LAST, "k(): 8;"]);
    let out = merge("a.ts", &base, &ours, &theirs);
    assert!(out.conflicts() > 0, "{}", out.text());
}

/// One side moves and edits a member, and the other adds an overload of it at
/// the same place, with an escape in one of the two names: a conflict, as when
/// both are spelled alike.
#[test]
fn an_escaped_overload_beside_a_moved_member_conflicts() {
    for (name, other) in [
        ("k", "k"),
        ("k", r"\u006b"),
        ("k", r"'\x6b'"),
        ("'k'", r"\u{6b}"),
        (r"\u006b", "k"),
        (r"'\x6b'", r"\u006b"),
        ("'a-b'", r"'a\x2db'"),
    ] {
        for open in TYPES {
            let [was, is, first, last, add] = [
                &format!("{name}(q: 1): 0;"),
                &format!("{name}(a: 1): 2;"),
                FIRST,
                LAST,
                &format!("{other}(a: 2): 1;"),
            ]
            .map(|m| in_type(open, m));
            let base = file(open, &[&was, &first, &last]);
            let moved = file(open, &[&first, &last, &is]);
            let only_moved = file(open, &[&first, &last, &was]);
            let added = file(open, &[&was, &first, &last, &add]);
            for mover in [moved, only_moved] {
                for (ours, theirs) in [(&mover, &added), (&added, &mover)] {
                    let out = merge("a.ts", &base, ours, theirs);
                    assert!(out.conflicts() > 0, "{open}: {name} {other}\n{}", out.text());
                    assert!(out.text().contains(&add), "{}", out.text());
                }
            }
        }
    }
}

/// The same where the member is edited or deleted in its place, right before
/// the new overload.
#[test]
fn an_escaped_overload_beside_an_edited_member_conflicts() {
    let t = |m: &[&str]| file("interface A", &[&[FIRST], m].concat());
    for other in ["k", r"\u006b", r"'\x6b'"] {
        let add = format!("{other}(a: 2): 1;");
        let added = t(&["k(q: 1): 0;", &add]);
        for changed in [t(&["k(a: 1): 2;"]), t(&[])] {
            for (ours, theirs) in [(&changed, &added), (&added, &changed)] {
                let out = merge("a.ts", &t(&["k(q: 1): 0;"]), ours, theirs);
                assert!(out.conflicts() > 0, "{other}\n{}", out.text());
            }
        }
    }
}

/// What git merges, and another member at the same place, stay clean.
#[test]
fn an_escaped_overload_apart_from_a_moved_member_merges_clean() {
    let (was, is) = ("k(q: 1): 0;", "k(a: 1): 2;");
    let base = file("interface A", &[was, FIRST, "mid(): void;", LAST]);
    let ours = file("interface A", &[FIRST, "mid(): void;", LAST, is]);
    let add = r"\u006b(a: 2): 1;";
    let theirs = file("interface A", &[was, FIRST, add, "mid(): void;", LAST]);
    let out = merge("a.ts", &base, &ours, &theirs);
    assert_eq!(out.conflicts(), 0, "{}", out.text());
    assert_eq!(
        out.text(),
        file("interface A", &[FIRST, add, "mid(): void;", LAST, is])
    );
    let theirs = file("interface A", &[was, FIRST, "mid(): void;", LAST, r"\u006a(): 1;"]);
    let out = merge("a.ts", &base, &ours, &theirs);
    assert_eq!(out.conflicts(), 0, "{}", out.text());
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
        (r"'\x6b'(): 7;", "j(): 8;"),
        (r"'\x6b'(): 7;", "[k](): 8;"),
        (r"'\x5bk]'(): 7;", "[k](): 8;"),
        (r"get '\x6b'(): 7;", "set k(v: 7);"),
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
