//! A Rust enum variant used in its old form after the other side gave it data
//! or took it away: git merges it clean, Rust rejects it (bead yonk-wr6ag).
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

const HOLDS: &str = "{S} made `E::A` hold a value, but {O} added a plain `E::A`";

#[test]
fn the_beads_case_is_reported() {
    let b = "use crate::a::E;\n\npub fn b() -> E {\n    E::A\n}\n";
    assert_reported("bead", &enum_and_use(UNIT, TUPLE, b), "src/b.rs", HOLDS);
}

#[test]
fn every_change_of_kind_is_reported() {
    let unit = ["let x: E = E::A;", "match e { E::A => {} _ => {} }"];
    let tuple = [
        "let x: E = E::A(1);",
        "match e { E::A(n) => {} _ => {} }",
        "if let E::A(1) = e {}",
        "take(E::A(1));",
    ];
    let structs = [
        "let x: E = E::A { x: 1 };",
        "let x = 1; let y = E::A { x };",
        "match e { E::A { x } => {} _ => {} }",
        "match e { E::A { x: n } => {} _ => {} }",
    ];
    for (old, new, change, form, uses) in [
        (UNIT, TUPLE, "made `E::A` hold a value", "a plain `E::A`", &unit[..]),
        (UNIT, STRUCT, "gave `E::A` named fields", "a plain `E::A`", &unit),
        (TUPLE, UNIT, "took the data away from `E::A`", "an `E::A(..)`", &tuple),
        (TUPLE, STRUCT, "gave `E::A` named fields", "an `E::A(..)`", &tuple),
        (STRUCT, UNIT, "took the data away from `E::A`", "an `E::A { .. }`", &structs),
        (STRUCT, TUPLE, "made `E::A` hold a value", "an `E::A { .. }`", &structs),
    ] {
        let want = format!("{{S}} {change}, but {{O}} added {form}");
        for body in uses {
            let b = user(body);
            assert_reported(body, &enum_and_use(old, new, &b), "src/b.rs", &want);
        }
    }
}

#[test]
fn other_ways_to_write_the_use_are_reported() {
    for b in [
        user("let x = Some(E::A);"),
        user("let x: Result<E, ()> = Ok(E::A);"),
        user("if e == E::A {}"),
        user("match e { E::B | E::A => {} }"),
        // Twice is still one finding.
        user("let x = [E::A, E::A];"),
        "pub fn b() -> crate::a::E {\n    crate::a::E::A\n}\n".into(),
        "use crate::a::E as F;\n\npub fn b() -> F {\n    F::A\n}\n".into(),
        "use crate::a::E;\n\nimpl Default for E {\n    fn default() -> Self {\n        Self::A\n    }\n}\n".into(),
    ] {
        assert_reported(&b, &enum_and_use(UNIT, TUPLE, &b), "src/b.rs", HOLDS);
    }
    // No function here: a struct variant is no value at all.
    let b = user("take(E::A);");
    let want = "{S} gave `E::A` named fields, but {O} added a plain `E::A`";
    assert_reported("argument", &enum_and_use(UNIT, STRUCT, &b), "src/b.rs", want);
}

#[test]
fn an_enum_and_its_use_in_one_file_are_reported() {
    let with = |e: &str, tail: &str| format!("#[derive(Clone)]\n{e}\nfn f() {{}}\n{tail}");
    let new = "\nimpl E {\n    fn new() -> Self {\n        Self::A\n    }\n}\n";
    let (base, s, o) = (with(UNIT, ""), with(TUPLE, ""), with(UNIT, new));
    let files = [("src/a.rs", base.as_str(), s.as_str(), o.as_str())];
    assert_reported("one file", &files, "src/a.rs", HOLDS);
}

#[test]
fn a_variant_passed_as_a_function_is_left_alone() {
    let b = user("let x = Some(1).map(E::A);");
    assert_quiet("was a unit", &enum_and_use(UNIT, TUPLE, &b));
    assert_quiet("was a tuple", &enum_and_use(TUPLE, UNIT, &b));
    for body in ["take(&E::A);", "take((E::A));"] {
        assert_quiet(body, &enum_and_use(UNIT, TUPLE, &user(body)));
    }
}

#[test]
fn another_enum_of_the_same_name_is_left_alone() {
    let b = "use crate::other::E;\n\npub fn b() -> E {\n    E::A\n}\n";
    assert_quiet("not in the merge", &enum_and_use(UNIT, TUPLE, b));
    let [e, u] = enum_and_use(UNIT, TUPLE, b);
    assert_quiet("in the merge", &[e, u, ("src/other.rs", "", "", UNIT)]);
    let b = "use other_crate::E;\n\npub fn b() -> E {\n    E::A\n}\n";
    assert_quiet("another crate", &enum_and_use(UNIT, TUPLE, b));
    let b = "enum E {\n    A,\n}\n\nfn b() -> E {\n    E::A\n}\n";
    assert_quiet("its own", &enum_and_use(UNIT, TUPLE, b));
}

#[test]
fn a_glob_import_of_the_variants_is_left_alone() {
    let b = "use crate::a::E;\nuse crate::a::E::*;\n\npub fn b() -> E {\n    A\n}\n";
    assert_quiet("glob", &enum_and_use(UNIT, TUPLE, b));
}

#[test]
fn forms_that_fit_several_kinds_are_left_alone() {
    let rest = user("match e { E::A(..) => {} _ => {} }");
    assert_quiet("E::A(..)", &enum_and_use(TUPLE, UNIT, &rest));
    assert_quiet("E::A(..)", &enum_and_use(TUPLE, STRUCT, &rest));
    for body in [
        "match e { E::A { x, .. } => {} _ => {} }",
        "match e { E::A { .. } => {} _ => {} }",
        "match e { E::A {} => {} _ => {} }",
        "let x = E::A {};",
        "let x = E::A { 0: 1 };",
    ] {
        let b = user(body);
        assert_quiet(body, &enum_and_use(STRUCT, TUPLE, &b));
        assert_quiet(body, &enum_and_use(STRUCT, UNIT, &b));
    }
}

#[test]
fn an_enum_that_may_be_compiled_out_or_rewritten_is_left_alone() {
    let b = user("let x: E = E::A;");
    for above in ["#[cfg(unix)]", "#[enum_dispatch]", "#[derive(Clone)]\n#[x::y]"] {
        let [old, new] = [UNIT, TUPLE].map(|e| format!("{above}\n{e}"));
        assert_quiet(above, &enum_and_use(&old, &new, &b));
    }
    for above in ["#[cfg(unix)]", "#[cfg_attr(unix, x)]"] {
        let [old, new] =
            [UNIT, TUPLE].map(|e| e.replace("    A", &format!("    {above}\n    A")));
        assert_quiet(above, &enum_and_use(&old, &new, &b));
    }
}

#[test]
fn what_cannot_be_read_is_left_alone() {
    let b = user("assert!(matches!(e, E::A));");
    assert_quiet("macro", &enum_and_use(UNIT, TUPLE, &b));
    // Does not parse.
    let b = "use crate::a::E;\n\npub fn b() -> E {\n    E::A\n";
    for (_, found) in found("open", &enum_and_use(UNIT, TUPLE, b)) {
        assert!(found.is_empty(), "{found:?}");
    }
    let open = |e: &str| format!("{e}\nfn f( {{\n");
    let (old, new) = (open(UNIT), open(TUPLE));
    let b = user("let x: E = E::A;");
    for (_, found) in found("open enum", &enum_and_use(&old, &new, &b)) {
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn what_the_merge_did_not_break_is_left_alone() {
    let old = user("let x: E = E::A;");
    let new = user("let x: E = E::A(1);");
    let edited = format!("{old}\npub fn c() {{}}\n");
    let e = ("src/a.rs", UNIT, TUPLE, UNIT);
    let c = user("let y: E = E::A;");

    let one_side = [("src/a.rs", UNIT, TUPLE, UNIT), ("src/b.rs", "", &*old, "")];
    assert_quiet("one side did both", &one_side);
    assert_quiet("stale in base", &[e, ("src/b.rs", &old, &old, &edited)]);
    assert_quiet(
        "one side was broken before",
        &[e, ("src/b.rs", &old, &old, &old), ("src/c.rs", "", "", &c)],
    );
    assert_quiet("one side fixed it", &[e, ("src/b.rs", &old, &new, &old)]);
    assert_quiet(
        "both sides changed it",
        &[("src/a.rs", UNIT, TUPLE, TUPLE), ("src/b.rs", "", "", &old)],
    );
    assert_quiet("the new form", &enum_and_use(UNIT, TUPLE, &new));
    assert_quiet("another variant", &enum_and_use(UNIT, TUPLE, &user("let x = E::B;")));
    let grown = UNIT.replace("    B,", "    B,\n    C(u32),");
    assert_quiet("only a new variant", &enum_and_use(UNIT, &grown, &old));
}

/// A merge other than git's may bring back an old use that one side fixed.
#[test]
fn an_old_use_the_merge_brought_back_is_no_new_one() {
    let old = user("let x: E = E::A;");
    let new = user("let x: E = E::A(1);");
    let edited = format!("{old}\npub fn c() {{}}\n");
    let found = check_merge(&[
        FileVersions {
            path: "src/a.rs",
            base: UNIT,
            ours: TUPLE,
            theirs: UNIT,
            merged: TUPLE,
        },
        FileVersions {
            path: "src/b.rs",
            base: &old,
            ours: &new,
            theirs: &edited,
            merged: &edited,
        },
    ]);
    let found: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
    let want = "ours made `E::A` hold a value, but theirs kept a plain `E::A`";
    assert_eq!(found, [want]);
}
