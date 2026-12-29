//! A Rust enum variant used in its old form in the arguments of a standard
//! macro like `vec!` after the other side gave it data or took it away (bead
//! yonk-1lp83.235). Every case runs in both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// variant and on the other side.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const UNIT: &str = "pub enum E {\n    A,\n    B,\n}\n";
const TUPLE: &str = "pub enum E {\n    A(u32),\n    B,\n}\n";
const STRUCT: &str = "pub enum E {\n    A { x: u32 },\n    B,\n}\n";

fn parses(text: &str) -> bool {
    let rust = Language::from_name("rust").expect("Rust is supported");
    parse_entities(rust, text).is_ok()
}

/// The findings of the merge as git does it, once with the side that changes
/// the variant as ours and once as theirs. `BothEdited` is only a review hint;
/// any other kind makes `yonk check` exit 2.
fn found(what: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let merged: Vec<String> = files
            .iter()
            .map(|&(_, base, s, o)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (s, o),
                    MergeSide::Theirs => (o, s),
                };
                let merged = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merged.is_clean(), "{what}: {}", merged.text);
                merged.text
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&merged)
            .map(|(&(path, base, s, o), merged)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (s, o),
                    MergeSide::Theirs => (o, s),
                };
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            })
            .collect();
        let mut found = check_merge(&versions);
        found.retain(|f| f.kind != FindingKind::BothEdited);
        (side, found)
    })
}

fn assert_parses(what: &str, files: &[File]) {
    for (_, base, s, o) in files {
        for text in [base, s, o] {
            assert!(parses(text), "{what}: {text}");
        }
    }
}

/// `{S}` and `{O}` in `want` stand for the names of the two sides.
fn assert_reported(what: &str, files: &[File], path: &str, want: &str) {
    assert_parses(what, files);
    for (side, found) in found(what, files) {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        assert_eq!(found[0].path.as_deref(), Some(path), "{what}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(found[0].symbol, "E::A", "{what}");
        assert_eq!(found[0].side, Some(side), "{what}");
        let want = want.replace("{S}", s).replace("{O}", o);
        assert_eq!(found[0].message, want, "{what}");
    }
}

fn assert_quiet(what: &str, files: &[File]) {
    assert_parses(what, files);
    for (_, found) in found(what, files) {
        assert!(found.is_empty(), "{what}: {found:?}");
    }
}

/// `src/a.rs` goes from `old` to `new`; the other side adds `src/b.rs`.
fn enum_and_use<'a>(old: &'a str, new: &'a str, b: &'a str) -> [File<'a>; 2] {
    [("src/a.rs", old, new, old), ("src/b.rs", "", "", b)]
}

/// A file with `expr` as a statement in a function.
fn user(expr: &str) -> String {
    format!("use crate::a::E;\n\npub fn b(e: E, v: Vec<E>) {{\n    {expr};\n}}\n")
}

const HOLDS: &str = "{S} made `E::A` hold a value, but {O} added a plain `E::A`";

/// Each of `exprs` is silent after `E::A` went from `old` to `new`.
fn assert_all_quiet(old: &str, new: &str, exprs: &[&str]) {
    for expr in exprs {
        assert_quiet(expr, &enum_and_use(old, new, &user(expr)));
    }
}

#[test]
fn the_beads_case_is_reported() {
    let lib = "pub mod a;\npub mod b;\n";
    let new = "pub enum E {\n    A(u8),\n    B,\n}\n";
    let b = "pub fn z() {}\n";
    let used =
        "pub fn z() {}\n\npub fn f() -> Vec<crate::a::E> {\n    vec![crate::a::E::A]\n}\n";
    let files = [
        ("src/lib.rs", lib, lib, lib),
        ("src/a.rs", UNIT, new, UNIT),
        ("src/b.rs", b, b, used),
    ];
    assert_reported("rust-variant-vec", &files, "src/b.rs", HOLDS);
}

#[test]
fn a_plain_variant_in_a_standard_macro_is_reported() {
    for expr in [
        "vec![E::A]",
        "vec!(E::A)",
        "vec! { E::A }",
        "println!(\"{:?}\", E::A)",
        "println!(\"{x:?}\", x = E::A)",
        "let s = format!(\"{:?}\", &E::A)",
        "assert!(e == E::A)",
        "assert!(E::A != e, \"no {}\", 1)",
        "assert_eq!(e, E::A)",
        "std::vec![E::A]",
        "::std::vec![E::A]",
        "alloc::vec![E::A]",
        "core::assert_eq!(e, E::A)",
        "vec![E::B, E::A,]",
        "vec![/* one */ r#E::r#A]",
        "vec![Some(E::A)]",
        "vec![Some(&E::A)]",
        "vec![f(Some(E::A))]",
        "vec![(1, E::A)]",
        "vec![[E::A], [E::B]]",
        "assert_eq!(v, vec![E::A])",
        "assert_eq!(v, f(vec![E::A]))",
        "assert!(v.iter().any(|x| *x == E::A))",
        "assert!(f(E::A == e))",
        "println!(\"{}\", E::A as u8)",
        "println!(\"{}\", f(E::A.name()))",
        // Only the list with the `;` is left out.
        "vec![(E::A, [0; 3])]",
        // Twice is still one finding.
        "vec![E::A, E::A]",
    ] {
        assert_reported(expr, &enum_and_use(UNIT, TUPLE, &user(expr)), "src/b.rs", HOLDS);
    }
    let own = "use crate::a::E;\n\nimpl E {\n    fn all() -> Vec<Self> {\n        vec![Self::A]\n    }\n}\n";
    assert_reported("Self", &enum_and_use(UNIT, TUPLE, own), "src/b.rs", HOLDS);
}

#[test]
fn every_change_of_kind_is_reported() {
    let unit = &["vec![E::A]", "assert!(e == E::A)"][..];
    let tuple = &["vec![E::A(1)]", "vec![f(E::A(1))]", "vec![E::A(1).name()]"][..];
    let structs = &["vec![E::A { x: 1 }]", "vec![E::A { x }]", "vec![f(E::A { x: 1 })]"][..];
    for (old, new, change, form, exprs) in [
        (UNIT, STRUCT, "gave `E::A` named fields", "a plain `E::A`", unit),
        // A struct variant is no function.
        (UNIT, STRUCT, "gave `E::A` named fields", "a plain `E::A`", &["vec![f(E::A)]"]),
        (TUPLE, UNIT, "took the data away from `E::A`", "an `E::A(..)`", tuple),
        (TUPLE, STRUCT, "gave `E::A` named fields", "an `E::A(..)`", tuple),
        (STRUCT, UNIT, "took the data away from `E::A`", "an `E::A { .. }`", structs),
        (STRUCT, TUPLE, "made `E::A` hold a value", "an `E::A { .. }`", structs),
    ] {
        let want = format!("{{S}} {change}, but {{O}} added {form}");
        for expr in exprs {
            assert_reported(expr, &enum_and_use(old, new, &user(expr)), "src/b.rs", &want);
        }
    }
}

#[test]
fn any_other_macro_is_left_alone() {
    let exprs = [
        "my!(E::A)",
        "dbg!(E::A)",
        "other::vec![E::A]",
        "crate::vec![E::A]",
        "vec![my!(E::A)]",
        "vec![other::vec![E::A]]",
        "my!(vec![E::A])",
        "assert!(matches!(e, E::A))",
    ];
    assert_all_quiet(UNIT, TUPLE, &exprs);
    assert_all_quiet(UNIT, STRUCT, &exprs);
}

#[test]
fn a_macro_of_its_own_with_a_standard_name_is_left_alone() {
    let plain = user("vec![E::A]");
    let own = "macro_rules! vec {\n    ($p:path) => { $p(1) };\n}\n";
    for above in [own, "use other::vec;\n", "use other::{vec, y};\n"] {
        let b = format!("{above}{plain}");
        assert_quiet(above, &enum_and_use(UNIT, TUPLE, &b));
        // Also inside another macro.
        let b = format!("{above}{}", user("assert_eq!(v, vec![E::A])"));
        assert_quiet(above, &enum_and_use(UNIT, TUPLE, &b));
    }
    let [e, u] = enum_and_use(UNIT, TUPLE, &plain);
    assert_quiet("another file", &[e, u, ("src/macros.rs", own, own, own)]);
    // One that can't be parsed.
    let open = format!("{own}fn f( {{\n");
    let files = [e, u, ("src/macros.rs", &*open, &*open, &*open)];
    for (_, found) in found("open", &files) {
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn a_macro_of_its_own_hides_only_its_own_name() {
    let above = "use pretty_assertions::assert_eq;\n";
    let b = format!("{above}{}", user("vec![E::A]"));
    assert_reported(above, &enum_and_use(UNIT, TUPLE, &b), "src/b.rs", HOLDS);
    let b = format!("{above}{}", user("assert!(matches!(e, E::B)); matches!(e, E::A)"));
    assert_reported(above, &enum_and_use(UNIT, TUPLE, &b), "src/b.rs", HOLDS);
    let b = format!("{above}{}", user("assert_eq!(e, E::A)"));
    assert_quiet(above, &enum_and_use(UNIT, TUPLE, &b));
}

#[test]
fn a_variant_that_may_be_a_function_is_left_alone() {
    let exprs = [
        "vec![x.map(E::A)]",
        "vec![f(E::A)]",
        "vec![f(1, &E::A)]",
        "vec![f((E::A))]",
        "vec![f::<u8>(E::A)]",
        "vec![x.Some(E::A)]",
        "vec![my::Ok(E::A)]",
        "assert_eq!(x.map(E::A), y)",
    ];
    assert_all_quiet(UNIT, TUPLE, &exprs);
    assert_all_quiet(TUPLE, UNIT, &exprs);
}

#[test]
fn unclear_arguments_are_left_alone() {
    let exprs = [
        "vec![E::A; 3]",
        "vec![[E::A; 3]]",
        "vec![(E::A, 1); 3]",
        "vec![{ E::A }]",
        "vec![S { e: E::A }]",
        "vec![match e { E::A => 1, _ => 2 }]",
        "vec![|| E::A]",
        "vec![|E::A| 1]",
        "vec![#[cfg(x)] E::A]",
        "vec![(#[cfg(x)] 1, 2), E::A]",
        "vec![<E as T>::A]",
        "vec![::x::E::A]",
        "vec![E::<u8>::A]",
        "vec![E::A::<u8>]",
        "vec![E::A..E::B]",
        "vec![E::B..=E::A]",
        "vec![x.E::A]",
        "vec![E::A[0]]",
        "vec![\"E::A\"]",
        "vec![A]",
        "vec![E::B]",
        "vec![]",
        "println!()",
    ];
    assert_all_quiet(UNIT, TUPLE, &exprs);
    assert_all_quiet(UNIT, STRUCT, &exprs);
    assert_all_quiet(TUPLE, UNIT, &["vec![E::A(..)]", "vec![E::A]"]);
    assert_all_quiet(STRUCT, UNIT, &["vec![E::A {}]", "vec![E::A { 0: 1 }]", "vec![E::A { ..e }]"]);
}

#[test]
fn another_enum_of_the_same_name_is_left_alone() {
    let f = "pub fn b() -> Vec<E> {\n    vec![E::A]\n}\n";
    let b = format!("use crate::other::E;\n\n{f}");
    let [e, u] = enum_and_use(UNIT, TUPLE, &b);
    assert_quiet("not in the merge", &[e, u]);
    assert_quiet("in the merge", &[e, u, ("src/other.rs", "", "", UNIT)]);
    for above in [
        "use other_crate::E;\n",
        "enum E {\n    A,\n}\n",
        // Nothing says which `E`.
        "use crate::a::*;\n",
    ] {
        let b = format!("{above}\n{f}");
        assert_quiet(above, &enum_and_use(UNIT, TUPLE, &b));
    }
}

#[test]
fn what_the_merge_did_not_break_is_left_alone() {
    let old = user("vec![E::A]");
    let new = user("vec![E::A(1)]");
    let edited = format!("{old}\npub fn c() {{}}\n");
    let e = ("src/a.rs", UNIT, TUPLE, UNIT);
    assert_quiet("one side did both", &[e, ("src/b.rs", "", &old, "")]);
    assert_quiet("stale in base", &[e, ("src/b.rs", &old, &old, &edited)]);
    assert_quiet(
        "one side was broken before",
        &[e, ("src/b.rs", &old, &old, &old), ("src/c.rs", "", "", &old)],
    );
    assert_quiet("one side fixed it", &[e, ("src/b.rs", &old, &new, &old)]);
    assert_quiet(
        "both sides changed it",
        &[("src/a.rs", UNIT, TUPLE, TUPLE), ("src/b.rs", "", "", &old)],
    );
    assert_quiet("the new form", &enum_and_use(UNIT, TUPLE, &new));
}

#[test]
fn deeply_nested_arguments_do_not_overflow_the_stack() {
    let (open, close) = ("(".repeat(20_000), ")".repeat(20_000));
    let b = user(&format!("vec![{open}E::A{close}]"));
    assert_reported("deep", &enum_and_use(UNIT, TUPLE, &b), "src/b.rs", HOLDS);
}
