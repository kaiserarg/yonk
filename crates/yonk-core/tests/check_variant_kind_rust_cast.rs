//! `E::A as u32` in Rust after the other side gave a variant of `E` data: git
//! merges it clean, Rust rejects it (bead yonk-1lp83.406). Every case runs in
//! both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// variant and on the other side.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const UNIT: &str = "pub enum E {\n    A,\n    B,\n}\n";
const DATA: &str = "pub enum E {\n    A,\n    B(u8),\n}\n";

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
fn assert_reported(what: &str, files: &[File], path: &str, symbol: &str, want: &str) {
    assert_parses(what, files);
    for (side, found) in found(what, files) {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        assert_eq!(found[0].path.as_deref(), Some(path), "{what}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(found[0].symbol, symbol, "{what}");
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

const LIB: &str = "pub mod a;\npub mod b;\n";
const Z: &str = "pub const Z: u32 = 1;\n";
const CAST: &str = "{S} made `E::B` hold a value, but {O} added a cast of `E::A`: \
                    an enum with data can't be cast to a number";

/// The enum goes from `UNIT` to `new`; the other side changes `src/b.rs` to `b`.
fn enum_and_use<'a>(new: &'a str, b: &'a str) -> [File<'a>; 3] {
    [
        ("src/lib.rs", LIB, LIB, LIB),
        ("src/a.rs", UNIT, new, UNIT),
        ("src/b.rs", Z, Z, b),
    ]
}

/// `src/b.rs` with `body` in a function.
fn user(body: &str) -> String {
    format!("use crate::a::E;\n\n{Z}\npub fn f(e: E) {{\n    {body}\n}}\n")
}

fn assert_cast(b: &str) {
    assert_reported(b, &enum_and_use(DATA, b), "src/b.rs", "E::A", CAST);
}

fn assert_no_cast(b: &str) {
    assert_quiet(b, &enum_and_use(DATA, b));
}

#[test]
fn the_beads_case_is_reported() {
    assert_cast(&format!(
        "{Z}\npub fn f() -> u32 {{\n    crate::a::E::A as u32\n}}\n"
    ));
}

#[test]
fn other_ways_to_write_the_cast_are_reported() {
    for body in [
        "let x = E::A as usize;",
        "let x = (E::A) as u8;",
        "let x = ((E::A)) as i128;",
        "let x = E::A as u8 as u32;",
        "let x = 1 + E::A as u32;",
        "take(E::A as u32);",
        // Twice is still one finding.
        "let x = [E::A as u32, E::A as u32];",
        "println!(\"{}\", E::A as u32);",
        "assert_eq!(E::A as u32, 0);",
        "assert_eq!(0, E::A as u32);",
        "assert!(x == E::A as u32);",
        "let x = vec![g(E::A as u8)];",
    ] {
        assert_cast(&user(body));
    }
    assert_cast(&format!(
        "use crate::a::E as F;\n{Z}\npub const Y: u32 = F::A as u32;\n"
    ));
}

#[test]
fn named_fields_are_reported() {
    let new = UNIT.replace("B,", "B { x: u8 },");
    let want = CAST.replace("made `E::B` hold a value", "gave `E::B` named fields");
    let b = user("let x = E::A as u32;");
    assert_reported("struct", &enum_and_use(&new, &b), "src/b.rs", "E::A", &want);
}

#[test]
fn a_cast_of_self_next_to_the_enum_is_reported() {
    let with = |e: &str, tail: &str| format!("{e}\nfn g() {{}}\n{tail}");
    let new = "\nimpl E {\n    pub fn n() -> u32 {\n        Self::A as u32\n    }\n}\n";
    let (base, s, o) = (with(UNIT, ""), with(DATA, ""), with(UNIT, new));
    let files = [("src/a.rs", &*base, &*s, &*o)];
    assert_reported("Self", &files, "src/a.rs", "E::A", CAST);
}

#[test]
fn a_cast_of_a_variant_the_other_side_added_is_reported() {
    let base = "pub enum E {\n    A,\n    X,\n    Y,\n    B,\n}\n";
    let s = base.replace("B,", "B(u8),");
    let o = base.replace("    A,", "    C,\n    A,");
    let b = user("let x = E::C as u32;");
    let files = [("src/a.rs", base, &*s, &*o), ("src/b.rs", Z, Z, &*b)];
    let want = CAST.replace("`E::A`", "`E::C`");
    assert_reported("new variant", &files, "src/b.rs", "E::C", &want);
}

/// A merge other than git's may bring back a cast that one side removed.
#[test]
fn a_cast_the_merge_brought_back_is_no_new_one() {
    let old = user("let x = E::A as u32;");
    let edited = format!("{old}\npub fn c() {{}}\n");
    let version = |path, base, ours, theirs, merged| FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    };
    let found = check_merge(&[
        version("src/a.rs", UNIT, DATA, UNIT, DATA),
        version("src/b.rs", &old, Z, &edited, &edited),
    ]);
    let want = CAST.replace("{S}", "ours").replace("{O} added", "theirs kept");
    let found: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(found, [want]);
}

#[test]
fn a_value_whose_type_is_not_surely_the_enum_is_left_alone() {
    for body in [
        "let x = e as u32;",
        "let x = E::A.n() as u32;",
        "let x = E::pick() as u32;",
        "let x = g(E::A) as u32;",
        "let x = E::A as Id;",
        "let x: u32 = E::A as _;",
        "let x = E::A as E;",
        "let x = &E::A as *const E;",
        "assert_eq!(E::A.n() as u32, 0);",
        "assert_eq!(E::A as Id, 0);",
        "assert_eq!(&E::A as u32, 0);",
        // No cast at all.
        "let x = E::A;",
    ] {
        assert_no_cast(&user(body));
    }
}

#[test]
fn a_constant_or_function_like_a_variant_is_left_alone() {
    let with = |e: &str| {
        format!("{e}\nimpl E {{\n    pub const Z: u32 = 1;\n    pub fn g() {{}}\n}}\n")
    };
    let (old, new) = (with(UNIT), with(DATA));
    for body in ["let x = E::Z as u32;", "let x = E::g as usize;"] {
        let b = user(body);
        let files = [("src/a.rs", &*old, &*new, &*old), ("src/b.rs", Z, Z, &*b)];
        assert_quiet(body, &files);
    }
    // The same name on another type.
    for item in ["pub const A: u8 = 1;", "pub fn A() {}"] {
        assert_no_cast(&format!(
            "{Z}\npub struct F;\nimpl F {{\n    {item}\n}}\npub fn f() {{\n    let x = F::A as usize;\n}}\n"
        ));
    }
}

#[test]
fn a_path_to_another_enum_is_left_alone() {
    let b = user("let x = crate::other::E::A as u32;");
    assert_no_cast(&b);
    let [lib, a, u] = enum_and_use(DATA, &b);
    assert_quiet("in the merge", &[lib, a, u, ("src/other.rs", "", "", UNIT)]);
    for above in ["use crate::other::E;", "enum E {\n    A,\n}"] {
        assert_no_cast(&format!(
            "{above}\n{Z}\npub fn f() -> u32 {{\n    E::A as u32\n}}\n"
        ));
    }
}

#[test]
fn an_uncertain_glob_import_is_left_alone() {
    for (import, cast) in [
        ("use crate::a::*;", "E::A as u32"),
        ("use crate::a::E::*;", "A as u32"),
        ("use crate::a::E::A;", "A as u32"),
    ] {
        assert_no_cast(&format!(
            "{import}\n{Z}\npub fn f() -> u32 {{\n    {cast}\n}}\n"
        ));
    }
}

#[test]
fn a_macro_that_is_not_read_is_left_alone() {
    assert_no_cast(&user("dbg!(E::A as u32);"));
    assert_no_cast(&format!(
        "use crate::a::E;\n{Z}\nmacro_rules! m {{\n    () => {{ E::A as u32 }};\n}}\n"
    ));
    let own = "macro_rules! println {\n    ($($t:tt)*) => {};\n}\n";
    let b = user("println!(\"{}\", E::A as u32);");
    assert_no_cast(&format!("{own}{b}"));
    let [lib, a, u] = enum_and_use(DATA, &b);
    assert_quiet("another file", &[lib, a, u, ("src/m.rs", own, own, own)]);
}

#[test]
fn a_cast_of_the_variant_that_got_the_data_is_one_finding() {
    let want = "{S} made `E::A` hold a value, but {O} added a plain `E::A`";
    let b = user("let x = E::A as u32;");
    for new in [
        UNIT.replace("A,", "A(u8),"),
        UNIT.replace("A,", "A(u8),").replace("B,", "B(u8),"),
    ] {
        assert_reported(&new, &enum_and_use(&new, &b), "src/b.rs", "E::A", want);
    }
}

#[test]
fn what_was_already_broken_is_left_alone() {
    let b = user("let x = E::A as u32;");
    let edited = format!("{b}\npub fn c() {{}}\n");
    let [lib, a, u] = enum_and_use(DATA, &b);
    assert_quiet("the same cast", &[lib, a, u, ("src/c.rs", &b, &b, &b)]);
    assert_quiet("stale in base", &[lib, a, ("src/b.rs", &b, &b, &edited)]);
    // A cast of another variant shows the same.
    let base = UNIT.replace("    B,", "    B,\n    C,");
    let new = base.replace("B,", "B(u8),");
    let c = user("let x = E::C as u32;");
    let a = ("src/a.rs", &*base, &*new, &*base);
    assert_quiet("another cast", &[lib, a, u, ("src/c.rs", &c, &c, &c)]);
    // The enum had data before.
    let base = "pub enum E {\n    A,\n    B,\n    C(u8),\n}\n";
    let new = base.replace("B,", "B(u8),");
    assert_quiet("data in base", &[lib, ("src/a.rs", base, &new, base), u]);
}

#[test]
fn code_on_one_side_only_is_left_alone() {
    let b = user("let x = E::A as u32;");
    let [lib, a, _] = enum_and_use(DATA, &b);
    assert_quiet("one side did both", &[lib, a, ("src/b.rs", Z, &b, Z)]);
    assert_quiet("not touched", &[lib, a, ("src/b.rs", &b, &b, &b)]);
    let same = [lib, ("src/a.rs", UNIT, UNIT, UNIT), ("src/b.rs", Z, Z, &b)];
    assert_quiet("no data", &same);
}

#[test]
fn a_change_that_may_leave_the_cast_alone_is_left_alone() {
    let b = user("let x = E::A as u32;");
    for body in [
        "B(),",
        "B {},",
        "B(/* u8 */),",
        "B(#[cfg(x)] u8),",
        "B { #[cfg(x)] x: u8 },",
        "#[cfg(x)]\n    B(u8),",
    ] {
        let new = UNIT.replace("B,", body);
        assert_quiet(body, &enum_and_use(&new, &b));
    }
    let [old, new] = [UNIT, DATA].map(|e| format!("#[my_attribute]\n{e}"));
    let files = [("src/a.rs", &*old, &*new, &*old), ("src/b.rs", Z, Z, &*b)];
    assert_quiet("attribute", &files);
    let files = [("src/a.rs", UNIT, DATA, DATA), ("src/b.rs", Z, Z, &*b)];
    assert_quiet("both sides", &files);
}

/// Known to be missed: see the module's header.
#[test]
fn a_new_variant_with_data_is_missed() {
    let new = UNIT.replace("    B,", "    B,\n    N(u8),");
    let b = user("let x = E::A as u32;");
    assert_quiet("new variant", &enum_and_use(&new, &b));
}

#[test]
fn a_deeply_nested_cast_does_not_overflow_the_stack() {
    let (open, close) = ("(".repeat(2_000), ")".repeat(2_000));
    assert_cast(&user(&format!("let x = {open}E::A{close} as u32;")));
}
