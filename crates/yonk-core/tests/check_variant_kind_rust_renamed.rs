//! A Rust enum variant imported under another name (`use E::A as X`) and used in
//! its old form after the other side gave it data or took it away (bead
//! yonk-1lp83.314). Every case runs in both side orders.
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

/// A file with `body` in a function, on line 4.
fn user(body: &str) -> String {
    format!("use crate::a::E;\n\npub fn b(e: E) {{\n    {body}\n}}\n")
}

/// `user` with a renamed import, a match on it, and `item` above the function.
fn beside(item: &str) -> String {
    let user = user("use E::A as X; match e { X => {} _ => {} }");
    format!("{item}\n{user}")
}

/// Reported, with the first use of `X` on `line`.
fn assert_holds(b: &str, line: usize) {
    let want = format!(
        "{{S}} made `E::A` hold a value, but {{O}} added a plain `E::A` (imported as `X`, line {line})"
    );
    assert_reported(b, &enum_and_use(UNIT, TUPLE, b), "src/b.rs", &want);
}

fn assert_left_alone(b: &str) {
    assert_quiet(b, &enum_and_use(UNIT, TUPLE, b));
}

#[test]
fn the_beads_case_is_reported() {
    let lib = "pub mod a;\npub mod u;\n";
    let (unit, tuple) = ("pub enum E { A, B }\n", "pub enum E { A(u8), B }\n");
    let u = "pub fn z() {}\n";
    let used = "use crate::a::E::A as X;\npub fn z() {}\npub fn g() -> crate::a::E { X }\n";
    let files = [
        ("src/lib.rs", lib, lib, lib),
        ("src/a.rs", unit, tuple, unit),
        ("src/u.rs", u, u, used),
    ];
    let want = "{S} made `E::A` hold a value, but {O} added a plain `E::A` (imported as `X`, line 3)";
    assert_reported("rs-variant-alias", &files, "src/u.rs", want);
}

#[test]
fn every_import_that_renames_the_variant_counts() {
    for import in [
        "use E::A as X;",
        "use E::{B, A as X};",
        "use crate::{a::{E::{A as X}}};",
        "use E::A as r#X;",
        "use E::r#A as X;",
        "use E::A /* as Y */ as X;",
        "#[allow(unused_imports)] use E::A as X;",
    ] {
        assert_holds(&user(&format!("{import} let x = X;")), 4);
    }
    assert_holds(&user("let x = X;\n    use E::A as X;"), 4);
    let f = "pub fn b() -> crate::a::E {\n    X\n}\n";
    assert_holds(&format!("use crate::a::E::A as X;\n{f}"), 3);
    // The name wins over the glob.
    assert_holds(&format!("use crate::a::E::A as X;\nuse crate::other::*;\n{f}"), 4);
    assert_holds(&format!("use crate::a::E as F;\nuse F::A as X;\n{f}"), 4);
    assert_holds(&format!("{f}use crate::a::E::A as X;\n"), 2);
    assert_holds(&format!("mod m {{\n    use crate::a::E::A as X;\n    {f}}}\n"), 4);
}

#[test]
fn an_enum_and_its_use_in_one_file_are_reported() {
    let with = |e: &str, tail: &str| format!("{e}\nfn f() {{}}\n{tail}");
    let new = "\nfn g() -> E {\n    use E::A as X;\n    X\n}\n";
    let (base, s, o) = (with(UNIT, ""), with(TUPLE, ""), with(UNIT, new));
    let files = [("src/a.rs", base.as_str(), s.as_str(), o.as_str())];
    let want = "{S} made `E::A` hold a value, but {O} added a plain `E::A` (imported as `X`, line 10)";
    assert_reported("one file", &files, "src/a.rs", want);
}

/// The other side's own text has the use on another line.
#[test]
fn the_line_is_the_merged_files() {
    let base = "// Top.\n\npub fn y() {}\n\npub fn z() {}\n";
    let s = "// Top.\n// More.\n\npub fn y() {}\n\npub fn z() {}\n";
    let o = format!("{base}pub fn g() -> crate::a::E {{\n    use crate::a::E::A as X;\n    X\n}}\n");
    let files = [("src/a.rs", UNIT, TUPLE, UNIT), ("src/b.rs", base, s, &o)];
    let want = "{S} made `E::A` hold a value, but {O} added a plain `E::A` (imported as `X`, line 9)";
    assert_reported("a line above", &files, "src/b.rs", want);
}

#[test]
fn every_place_of_a_value_or_pattern_counts() {
    for body in [
        "match e { X => {} _ => {} }",
        "match e { B | X => {} }",
        "match e { r#X => {} _ => {} }",
        "if let X = e {}",
        "let x = X;",
        "let x = Some(X);",
        "if e == X {}",
        "return X;",
        // With its enum as well, or twice, still one finding.
        "let x = E::A; let y = X;",
        "let x = X;\n    let y = X;",
    ] {
        assert_holds(&user(&format!("use E::A as X; {body}")), 4);
    }
}

#[test]
fn every_change_of_kind_is_reported() {
    let plain = ["let x = X;", "match e { X => {} _ => {} }"];
    let tuple = ["let x = X(1);", "match e { X(n) => {} _ => {} }"];
    let structs = ["let x = X { x: 1 };", "match e { X { x } => {} _ => {} }"];
    for (old, new, change, form, uses) in [
        (UNIT, TUPLE, "made `E::A` hold a value", "a plain `E::A`", plain),
        (UNIT, STRUCT, "gave `E::A` named fields", "a plain `E::A`", plain),
        (TUPLE, UNIT, "took the data away from `E::A`", "an `E::A(..)`", tuple),
        (TUPLE, STRUCT, "gave `E::A` named fields", "an `E::A(..)`", tuple),
        (STRUCT, UNIT, "took the data away from `E::A`", "an `E::A { .. }`", structs),
        (STRUCT, TUPLE, "made `E::A` hold a value", "an `E::A { .. }`", structs),
    ] {
        let want = format!("{{S}} {change}, but {{O}} added {form} (imported as `X`, line 4)");
        for body in uses {
            let b = user(&format!("use E::A as X; {body}"));
            assert_reported(body, &enum_and_use(old, new, &b), "src/b.rs", &want);
        }
    }
}

#[test]
fn a_name_that_may_be_meant_as_a_function_is_left_alone() {
    for body in ["let x = Some(1).map(X);", "take(X);", "take(&X);"] {
        assert_left_alone(&user(&format!("use E::A as X; {body}")));
    }
}

#[test]
fn a_name_something_else_may_bind_is_left_alone() {
    // The controls: without a binding of `X` it is reported.
    assert_holds(&beside("fn other() {}"), 5);
    assert_holds(&beside("const A: u32 = 1;"), 5);
    for item in [
        "const X: u32 = 1;",
        "static X: u32 = 1;",
        "fn X() {}",
        "struct X;",
        "enum X {}",
        "type X = u32;",
        "trait X {}",
        "mod X {}",
        "fn f(X: u32) {}",
        "fn f<const X: usize>() {}",
        "fn f() { let X = 1; }",
        "fn f() { let mut X = 1; }",
        "fn f() { for X in x {} }",
        "fn f() { g(|X| 1); }",
        "fn f() { match x { ref X => {} } }",
        "fn f() { match x { X @ 1 => {} _ => {} } }",
        "macro_rules! m { () => { const X: u32 = 1; } }",
        "consts!(X);",
        "consts! { X }",
    ] {
        assert_left_alone(&beside(item));
    }
    for body in [
        "use E::A as X; consts!(X); let x = X;",
        "use E::A as X; use other::X; let x = X;",
        "use E::A as X; use other::b as X; let x = X;",
        "use E::A as X; { use other::*; let x = X; }",
    ] {
        assert_left_alone(&user(body));
    }
}

#[test]
fn a_use_that_fits_the_new_form_is_left_alone() {
    for body in [
        "let x = X(1);",
        "match e { X(_) => {} _ => {} }",
        "match e { X(..) => {} _ => {} }",
    ] {
        assert_left_alone(&user(&format!("use E::A as X; {body}")));
    }
}

#[test]
fn an_unclear_import_or_use_is_left_alone() {
    for import in [
        "#[cfg(unix)] use E::A as X;",
        "use crate::other::E::A as X;",
        "use other_crate::E::A as X;",
        "use E::B as X;",
        "use E::A as _;",
        "{ use E::A as X; }",
    ] {
        assert_left_alone(&user(&format!("{import} let x = X;")));
    }
    let outside = format!("mod m {{\n    use crate::a::E::A as X;\n}}\n{}", user("let x = X;"));
    assert_left_alone(&outside);
}

#[test]
fn what_the_merge_did_not_break_is_left_alone() {
    let old = user("use E::A as X; match e { X => {} _ => {} }");
    let new = user("use E::A as X; match e { X(_) => {} _ => {} }");
    let edited = format!("{old}\npub fn c() {{}}\n");
    let e = ("src/a.rs", UNIT, TUPLE, UNIT);
    assert_quiet("one side did both", &[e, ("src/b.rs", "", &old, "")]);
    assert_quiet("stale in base", &[e, ("src/b.rs", &old, &old, &edited)]);
    assert_quiet(
        "one side was broken before",
        &[e, ("src/b.rs", "", "", &old), ("src/c.rs", &old, &old, &old)],
    );
    assert_quiet("one side fixed it", &[e, ("src/b.rs", &old, &new, &old)]);
    assert_quiet(
        "both sides changed it",
        &[("src/a.rs", UNIT, TUPLE, TUPLE), ("src/b.rs", "", "", &old)],
    );
}
