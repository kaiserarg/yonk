//! Interfaces embedded in Go interfaces (bead yonk-6kfza): `a.Reader` and
//! `b.Reader` are two members, while the same two lines in a struct are two
//! fields named `Reader`.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

const METHODS: [&str; 4] = ["B() int", "C() int", "D() int", "E() int"];
const FIELDS: [&str; 4] = ["B int", "C int", "D int", "E int"];

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let options = MergeOptions::default();
    merge_files(Path::new("x.go"), base, ours, theirs, &options).expect("merge never errors")
}

/// A file declaring `S`, a `kind` with one member per line.
fn alone(kind: &str, members: &[&str]) -> String {
    let body: String = members.iter().map(|m| format!("\t{m}\n")).collect();
    format!("package p\n\ntype S {kind} {{\n{body}}}\n")
}

/// The same inside `type ( ... )`.
fn grouped(kind: &str, members: &[&str]) -> String {
    let body: String = members.iter().map(|m| format!("\t\t{m}\n")).collect();
    format!("package p\n\ntype (\n\tS {kind} {{\n{body}\t}}\n)\n")
}

const LAYOUTS: [fn(&str, &[&str]) -> String; 2] = [alone, grouped];

/// `members` with `first` before them and `last` after them.
fn around<'a>(first: &[&'a str], members: &[&'a str], last: &[&'a str]) -> Vec<&'a str> {
    [first, members, last].concat()
}

/// Merges clean to exactly `want`, in both layouts and side orders.
fn clean(kind: &str, base: &[&str], ours: &[&str], theirs: &[&str], want: &[&str]) {
    for file in LAYOUTS {
        let [b, o, t, w] = [base, ours, theirs, want].map(|m| file(kind, m));
        for (o, t) in [(&o, &t), (&t, &o)] {
            match merge(&b, o, t) {
                MergeOutcome::Clean(text) => assert_eq!(text, w, "ours:\n{o}\ntheirs:\n{t}"),
                other => panic!("not clean: {other:?}\nours:\n{o}\ntheirs:\n{t}"),
            }
        }
    }
}

/// Conflicts in both layouts and side orders.
fn conflicts(kind: &str, base: &[&str], ours: &[&str], theirs: &[&str]) {
    for file in LAYOUTS {
        let [b, o, t] = [base, ours, theirs].map(|m| file(kind, m));
        for (o, t) in [(&o, &t), (&t, &o)] {
            if let MergeOutcome::Clean(text) = merge(&b, o, t) {
                panic!("false clean merge:\n{text}\nours:\n{o}\ntheirs:\n{t}");
            }
        }
    }
}

#[test]
fn embeds_of_one_name_from_two_packages_merge() {
    for [a, b] in [
        ["a.Reader", "b.Reader"],
        ["a.Set[int]", "b.Set[int]"],
        ["Reader", "b.Reader"],
        ["a.Reader // reads", "b.Reader // reads too"],
    ] {
        clean(
            "interface",
            &METHODS,
            &around(&[a], &METHODS, &[]),
            &around(&[], &METHODS, &[b]),
            &around(&[a], &METHODS, &[b]),
        );
    }
}

#[test]
fn an_embed_both_sides_add_is_kept_once() {
    for embed in ["a.Reader", "a.Set[int]"] {
        let first = around(&[embed], &METHODS, &[]);
        clean("interface", &METHODS, &first, &first, &first);
    }
}

#[test]
fn an_embed_both_sides_add_in_different_places_is_never_doubled() {
    let first = around(&["a.Reader"], &METHODS, &[]);
    let last = around(&[], &METHODS, &["a.Reader"]);
    for file in LAYOUTS {
        let [b, f, l] = [&METHODS[..], &first, &last].map(|m| file("interface", m));
        for (o, t) in [(&f, &l), (&l, &f)] {
            match merge(&b, o, t) {
                MergeOutcome::Clean(text) => {
                    assert_eq!(text.matches("a.Reader").count(), 1, "{text}");
                    assert!(METHODS.iter().all(|m| text.contains(m)), "{text}");
                }
                other => panic!("not clean: {other:?}"),
            }
        }
    }
}

#[test]
fn one_side_replaces_an_embed() {
    let base = around(&["a.Reader"], &METHODS, &[]);
    clean(
        "interface",
        &base,
        &around(&["b.Reader"], &METHODS, &[]),
        &around(&["a.Reader"], &METHODS, &["F() int"]),
        &around(&["b.Reader"], &METHODS, &["F() int"]),
    );
}

#[test]
fn embedded_struct_fields_of_one_name_conflict() {
    for [a, b] in [
        ["a.Reader", "b.Reader"],
        ["*a.Reader", "*b.Reader"],
        ["*a.Reader", "b.Reader"],
        ["a.Set[int]", "b.Set[int]"],
    ] {
        let ours = around(&[a], &FIELDS, &[]);
        conflicts("struct", &FIELDS, &ours, &around(&[], &FIELDS, &[b]));
        conflicts("struct", &FIELDS, &ours, &around(&[b], &FIELDS, &[]));
    }
}

#[test]
fn different_additions_of_one_member_conflict() {
    for [a, b] in [["M() int", "M() string"], ["a.Set[int]", "a.Set[string]"]] {
        conflicts(
            "interface",
            &METHODS,
            &around(&[], &METHODS, &[a]),
            &around(&[], &METHODS, &[b]),
        );
    }
}

/// By key these are one deletion both sides made and unrelated additions.
#[test]
fn an_embed_replaced_differently_on_both_sides_conflicts() {
    for [was, ours, theirs] in [
        ["a.Reader", "b.Reader", "c.Reader"],
        ["a.Reader", "b.Writer", "c.Writer"],
        ["Reader", "a.Reader", "b.Reader"],
        ["a.Set[int]", "b.Set[int]", "c.Set[int]"],
    ] {
        for at_end in [false, true] {
            let with = |m| match at_end {
                false => around(&[m], &METHODS, &[]),
                true => around(&[], &METHODS, &[m]),
            };
            conflicts("interface", &with(was), &with(ours), &with(theirs));
        }
    }
}

#[test]
fn an_embed_replaced_on_one_side_and_deleted_on_the_other_conflicts() {
    let base = around(&["a.Reader"], &METHODS, &[]);
    let ours = around(&["b.Reader"], &METHODS, &[]);
    conflicts("interface", &base, &ours, &METHODS);
    // The type's only member.
    conflicts("interface", &["a.Reader"], &["b.Reader"], &[]);
}

/// Shapes that keep the type whole or change its kind: a clean result has
/// every line of either side once.
#[test]
fn odd_embeds_never_lose_or_double_a_line() {
    for odd in ["a . Reader", "~int | ~string", "a.Reader | b.Reader"] {
        let ours = around(&[odd], &METHODS, &[]);
        let theirs = around(&[], &METHODS, &["b.Writer"]);
        let want = around(&[odd], &METHODS, &["b.Writer"]);
        for file in LAYOUTS {
            let [b, o, t, w] =
                [&METHODS[..], &ours, &theirs, &want].map(|m| file("interface", m));
            for (o, t) in [(&o, &t), (&t, &o)] {
                if let MergeOutcome::Clean(text) = merge(&b, o, t) {
                    assert_eq!(text, w);
                }
            }
        }
    }
}

#[test]
fn a_struct_turned_into_an_interface_never_loses_an_embed() {
    for file in LAYOUTS {
        let base = file("struct", &["io.Reader", "io.Closer"]);
        let ours = file("interface", &["io.Reader", "io.Closer"]);
        let theirs = file("struct", &["io.Reader", "io.Closer", "io.Writer"]);
        let want = file("interface", &["io.Reader", "io.Closer", "io.Writer"]);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            if let MergeOutcome::Clean(text) = merge(&base, o, t) {
                assert_eq!(text, want);
            }
        }
    }
}
