//! A Rust enum variant used without its enum (`use E::*; A`) in its old form
//! after the other side gave it data or took it away (bead yonk-1lp83.145).
//! Every case runs in both side orders.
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

/// A file with `body` in a function.
fn user(body: &str) -> String {
    format!("use crate::a::E;\n\npub fn b(e: E) {{\n    {body}\n}}\n")
}

/// `user` with `item` above the function, which has a glob import and a match.
fn beside(item: &str) -> String {
    format!("{item}\n{}", user("use E::*; match e { A => {} _ => {} }"))
}

const HOLDS: &str = "{S} made `E::A` hold a value, but {O} added a plain `E::A`";

fn assert_holds(b: &str) {
    assert_reported(b, &enum_and_use(UNIT, TUPLE, b), "src/b.rs", HOLDS);
}

fn assert_left_alone(b: &str) {
    assert_quiet(b, &enum_and_use(UNIT, TUPLE, b));
}

#[test]
fn the_beads_case_is_reported() {
    let lib = "mod a;\nmod b;\n\npub fn all() {\n    a::keep();\n    b::keep();\n}\n";
    let a = "pub enum E {\n    A,\n    B,\n}\n\npub fn keep() {}\n";
    let new = "pub enum E {\n    A(u32),\n    B,\n}\n\npub fn keep() {}\n";
    let b = "use crate::a::E;\n\npub fn f(_e: &E) {}\n\npub fn keep() {}\n";
    let used = "use crate::a::E;\n\npub fn f(_e: &E) {}\n\npub fn g(e: &E) -> i32 {\n    use E::*;\n    match e {\n        A => 1,\n        _ => 2,\n    }\n}\n\npub fn keep() {}\n";
    let files = [
        ("src/lib.rs", lib, lib, lib),
        ("src/a.rs", a, new, a),
        ("src/b.rs", b, b, used),
    ];
    assert_reported("variant-glob", &files, "src/b.rs", HOLDS);
}

#[test]
fn every_import_that_binds_the_variant_counts() {
    for import in [
        "use E::*;",
        "use E::A;",
        "use E::{B, A};",
        "use crate::a::E::*;",
        "use crate::a::E::{self, *};",
        "use crate::{a::{E::{A, B}}};",
        "#[allow(unused_imports)]\n    use E::*;",
    ] {
        assert_holds(&user(&format!("{import} match e {{ A => {{}} _ => {{}} }}")));
    }
    let f = "pub fn b(e: crate::a::E) {\n    match e { A => {} _ => {} }\n}\n";
    for import in [
        "use crate::a::E::*;",
        "use crate::a::E::A;",
        "use crate::a::E;\nuse E::*;",
        // The name wins over the glob.
        "use crate::a::E::A;\nuse crate::other::*;",
    ] {
        assert_holds(&format!("{import}\n\n{f}"));
    }
    // By name, an expression counts too.
    assert_holds("use crate::a::E::{self, A};\n\npub fn b() -> E {\n    A\n}\n");
    // In an inline module of its own.
    assert_holds(&format!("mod m {{\n    use crate::a::E::*;\n    {f}}}\n"));
}

#[test]
fn the_innermost_glob_wins() {
    let f = "pub fn b(e: crate::a::E) {\n    use crate::a::E::*;\n    match e { A => {} _ => {} }\n}\n";
    assert_holds(&format!("use crate::other::*;\n\n{f}"));
    let hidden = "use crate::other::*; match e { A => {} _ => {} }";
    assert_left_alone(&user(&format!("use E::*; {{ {hidden} }}")));
    assert_left_alone(&user(&format!("use E::A; {{ {hidden} }}")));
}

#[test]
fn every_place_of_a_value_or_pattern_counts() {
    for body in [
        "match e { B | A => {} }",
        "match e { r#A => {} _ => {} }",
        "match Some(e) { Some(A) => {} _ => {} }",
        "match &e { &A => {} _ => {} }",
        "match e { x @ A => {} _ => {} }",
        "match (e, 1) { (A, _) => {} _ => {} }",
        "match [e] { [A] => {} _ => {} }",
        "match s { S { e: A } => {} _ => {} }",
        "if let A = e {}",
        "let x = A;",
        "let x = [A, A];",
        "let x = (A, 1);",
        "let x = S { e: A };",
        "let x = Some(A);",
        "let x = Some(&A);",
        "let x = match 1 { _ => A };",
        "let x; x = A;",
        "const X: E = A;",
        "if e == A {}",
        "return A;",
        "{ A }",
        // With its enum as well, still one finding.
        "let x = A; let y = E::A;",
    ] {
        assert_holds(&user(&format!("use E::*; {body}")));
    }
}

#[test]
fn every_change_of_kind_is_reported() {
    for (old, new, body, want) in [
        (UNIT, STRUCT, "match e { A => {} _ => {} }", "gave `E::A` named fields, but {O} added a plain `E::A`"),
        (UNIT, STRUCT, "take(A);", "gave `E::A` named fields, but {O} added a plain `E::A`"),
        (TUPLE, UNIT, "let x = A(1);", "took the data away from `E::A`, but {O} added an `E::A(..)`"),
        (TUPLE, UNIT, "match e { A(n) => {} _ => {} }", "took the data away from `E::A`, but {O} added an `E::A(..)`"),
        (TUPLE, STRUCT, "take(A(1));", "gave `E::A` named fields, but {O} added an `E::A(..)`"),
        (STRUCT, TUPLE, "let x = A { x: 1 };", "made `E::A` hold a value, but {O} added an `E::A { .. }`"),
        (STRUCT, UNIT, "match e { A { x } => {} _ => {} }", "took the data away from `E::A`, but {O} added an `E::A { .. }`"),
    ] {
        let b = user(&format!("use E::*; {body}"));
        let want = format!("{{S}} {want}");
        assert_reported(body, &enum_and_use(old, new, &b), "src/b.rs", &want);
    }
}

#[test]
fn a_name_something_else_may_bind_is_left_alone() {
    // The control: without the item it is reported.
    assert_holds(&beside("fn other() {}"));
    for item in [
        "const A: u32 = 1;",
        "static A: u32 = 1;",
        "fn A() {}",
        "struct A;",
        "enum A {}",
        "type A = u32;",
        "trait A {}",
        "mod A {}",
        "fn f(A: u32) {}",
        "fn f<const A: usize>() {}",
        "fn f() { let A = 1; }",
        "fn f() { let mut A = 1; }",
        "fn f() { for A in x {} }",
        "fn f() { g(|A| 1); }",
        "fn f() { match x { ref A => {} } }",
        "fn f() { match x { A @ 1 => {} _ => {} } }",
        "macro_rules! m { () => { const A: u32 = 1; } }",
        "consts!(A);",
        "consts! { A }",
        "use other::A;\nuse other::b as A;",
    ] {
        assert_left_alone(&beside(item));
    }
    for body in [
        "use E::*; use other::A; match e { A => {} _ => {} }",
        "use E::*; #[cfg(unix)] use other::A; match e { A => {} _ => {} }",
        "use E::*; let A = 1; take(&[A]);",
    ] {
        assert_left_alone(&user(body));
    }
}

#[test]
fn a_name_a_macro_in_the_same_block_may_bind_is_left_alone() {
    for body in [
        "use E::*; consts!(A); match 1 { A => {} _ => {} }",
        "use E::*; consts! { A } match 1 { A => {} _ => {} }",
        "use E::*; consts![r#A]; match 1 { A => {} _ => {} }",
        "use E::*; m::consts!(u32, A = 1); match 1 { A => {} _ => {} }",
        "use E::*; #[allow(dead_code)] consts!(A); match 1 { A => {} _ => {} }",
        "use E::*; consts!(A); let x = A;",
        "use E::*; consts! { A } let x = A;",
        "use E::A; consts!(A); let x = A;",
        // An item is seen before it, and in the blocks and functions inside.
        "use E::*; let x = A; consts!(A);",
        "use E::*; match 1 { A => {} _ => {} } consts! { A }",
        "use E::*; consts!(A); if y { let x = A; }",
        "use E::*; consts!(A); fn g() { let x = A; }",
        "use E::*; unsafe { consts!(A); let x = A; }",
    ] {
        assert_left_alone(&user(body));
        assert_left_alone(&format!("use crate::a::E::*;\n{}", user(body)));
    }
    // With the glob import only at module level.
    let b = user("consts!(A); match 1 { A => {} _ => {} }");
    assert_left_alone(&format!("use crate::a::E::*;\n{b}"));
    // What the macro makes is not seen outside its block, and one inside an
    // expression makes nothing that is seen beside it.
    for body in [
        "use E::*; { consts!(A); } match e { A => {} _ => {} }",
        "use E::*; let y = value!(A); match e { A => {} _ => {} }",
        "use E::*; consts!(B); match e { A => {} _ => {} }",
    ] {
        assert_holds(&user(body));
    }
    let other = "fn c() {\n    consts!(A);\n}\n";
    assert_holds(&beside(other));
}

#[test]
fn two_globs_that_offer_the_name_are_left_alone() {
    let f = "pub enum F {\n    A,\n    C,\n}\n";
    for b in [
        "use crate::a::E;\nuse crate::c::F;\n\npub fn b(e: E) {\n    use E::*;\n    use F::*;\n    match e { A => {} _ => {} }\n}\n",
        "use crate::a::E::*;\nuse crate::c::F::*;\n\npub fn b(e: crate::a::E) {\n    match e { A => {} _ => {} }\n}\n",
    ] {
        let [e, u] = enum_and_use(UNIT, TUPLE, b);
        assert_quiet(b, &[e, u, ("src/c.rs", f, f, f)]);
    }
}

#[test]
fn a_new_binding_is_left_alone() {
    let importing = "pub fn c(e: E) {\n    use E::*;\n    if let B = e {}\n}\n";
    for b in [
        user("match e { A => {} }"),
        format!("{}{importing}", user("match 1 { A => {} }")),
        // The import is in a block beside it, or in another module.
        user("{ use E::*; } match e { A => {} }"),
        format!("{}mod m {{\n    use crate::a::E::*;\n}}\n", user("match e { A => {} }")),
        format!("use crate::a::E::*;\nmod m {{\n    {}}}\n", user("match e { A => {} }")),
    ] {
        assert_left_alone(&b);
    }
}

#[test]
fn an_unclear_import_or_use_is_left_alone() {
    for import in [
        "#[cfg(unix)] use E::*;",
        "#[cfg(unix)] use E::A;",
        "use crate::other::E::*;",
        "use other_crate::E::*;",
        "use E::B as A;",
        "use A;",
    ] {
        assert_left_alone(&user(&format!("{import} match e {{ A => {{}} _ => {{}} }}")));
    }
    for body in [
        "let x = Some(1).map(A);",
        "take(&A);",
        "match e { x if A => {} _ => {} }",
        "assert!(matches!(e, A));",
        "matches!(e, A);",
        "s.A;",
        "let x: A = 1;",
        "let x = S { A: 1 };",
        "'A: loop {}",
        "A::f();",
        "let x = B;",
    ] {
        assert_left_alone(&user(&format!("use E::*; {body}")));
    }
    for new in [UNIT, STRUCT] {
        let b = user("use E::*; match e { A(..) => {} _ => {} }");
        assert_quiet("A(..)", &enum_and_use(TUPLE, new, &b));
    }
    for new in [UNIT, TUPLE] {
        let b = user("use E::*; match e { A { .. } => {} _ => {} }");
        assert_quiet("A { .. }", &enum_and_use(STRUCT, new, &b));
    }
}

#[test]
fn what_the_merge_did_not_break_is_left_alone() {
    let old = user("use E::*; match e { A => {} _ => {} }");
    let new = user("use E::*; match e { A(_) => {} _ => {} }");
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
    assert_left_alone(&new);
}

#[test]
fn an_enum_and_its_use_in_one_file_are_reported() {
    for import in ["use E::*;", "use self::E::*;", "use E::A;"] {
        let with = |e: &str, tail: &str| format!("{e}\nfn f() {{}}\n{tail}");
        let new = format!("\nfn g(e: E) {{\n    {import}\n    match e {{ A => {{}} _ => {{}} }}\n}}\n");
        let (base, s, o) = (with(UNIT, ""), with(TUPLE, ""), with(UNIT, &new));
        let files = [("src/a.rs", base.as_str(), s.as_str(), o.as_str())];
        assert_reported(import, &files, "src/a.rs", HOLDS);
    }
}
