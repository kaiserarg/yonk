//! A Rust enum one side gives a new variant, and a `match` the other side
//! writes for the old ones (bead yonk-a53eu).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// variant and on the side that adds the match.
struct File {
    path: &'static str,
    base: String,
    variant: String,
    matching: String,
}

/// The case of the bead.
const BASE: &str = "enum E {
    A,
    B,
}

fn pad1() {
    one();
    two();
}
";
const NEW_MATCH: &str = "
fn h(e: E) -> u8 {
    match e {
        E::A => 1,
        E::B => 2,
    }
}
";

/// `x.rs`: `base` (with a line `    B,`), plus a variant `C`, or plus `added`
/// at the end.
fn file(base: &str, added: &str) -> File {
    grown(base, "    B,\n", "    B,\n    C,\n", added)
}

/// [`file`], with `old` replaced by `new` on the variant's side.
fn grown(base: &str, old: &str, new: &str, added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path: "x.rs",
        base: base.to_string(),
        variant: base.replacen(old, new, 1),
        matching: format!("{base}{added}"),
    }
}

/// A new match with these arms, on `e`.
fn arms(arms: &str) -> String {
    format!("\nfn h(e: E) -> u8 {{\n    match e {{\n        {arms}\n    }}\n}}\n")
}

/// The bead's enum, and a new match with these arms.
fn with_arms(text: &str) -> Vec<File> {
    vec![file(BASE, &arms(text))]
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.variant, &f.matching);
    assert_eq!(text, merge(&f.matching, &f.variant), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.variant, &f.matching),
        MergeSide::Theirs => (&f.matching, &f.variant),
    }
}

/// The findings, as (path, symbol, side, message), when `side` adds the
/// variant.
fn findings(
    files: &[File],
    merged: &[String],
    side: MergeSide,
) -> Vec<(String, String, MergeSide, String)> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, side);
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::MissingField)
        .map(|f| {
            let side = f.side.expect("a side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

/// Check git's merged text in both side orders: exactly the findings on `E`
/// in `paths`.
fn assert_found(name: &str, files: &[File], paths: &[&str]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.variant, &f.matching, m] {
            let parsed = parse_entities(Language::from_path(Path::new(f.path)).unwrap(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let got: Vec<_> = findings(files, &merged, side)
            .into_iter()
            .map(|(path, symbol, side, _)| (path, symbol, side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (p.to_string(), "E".to_string(), side))
            .collect();
        assert_eq!(got, want, "{name} ({side:?} added the variant)");
    }
}

fn one_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &["x.rs"]);
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const BEAD_MERGED: &str = "enum E {
    A,
    B,
    C,
}

fn pad1() {
    one();
    two();
}

fn h(e: E) -> u8 {
    match e {
        E::A => 1,
        E::B => 2,
    }
}
";

#[test]
fn the_beads_case_is_reported_once() {
    let f = file(BASE, NEW_MATCH);
    assert_eq!(merged("bead", &f), BEAD_MERGED);
    for (side, message) in [
        (
            MergeSide::Ours,
            "`E` gained variant `C` in ours, but 1 match from theirs doesn't cover it",
        ),
        (
            MergeSide::Theirs,
            "`E` gained variant `C` in theirs, but 1 match from ours doesn't cover it",
        ),
    ] {
        let want = ("x.rs".into(), "E".into(), side, message.into());
        let files = std::slice::from_ref(&f);
        assert_eq!(findings(files, &[BEAD_MERGED.into()], side), [want]);

        // One file without a path, as the merge driver checks it.
        let (ours, theirs) = sides(&f, side);
        let lang = Language::from_path(Path::new("x.rs")).unwrap();
        let found = check(lang, &f.base, ours, theirs, BEAD_MERGED);
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .map(|f| (f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        assert_eq!(found, [(None, "E", Some(side))]);
    }
}

#[test]
fn a_new_match_without_the_new_variant_is_reported() {
    one_finding(vec![
        (
            "Self in the enum's impl",
            vec![file(
                BASE,
                "\nimpl E {\n    fn h(&self) -> u8 {\n        match self {\n            Self::A => 1,\n            Self::B => 2,\n        }\n    }\n}\n",
            )],
        ),
        ("or-pattern", with_arms("E::A | E::B => 1,")),
        ("parentheses", with_arms("(E::A | E::B) => 1,")),
        ("references", with_arms("&E::A => 1,\n        &E::B => 2,")),
        ("captured", with_arms("x @ (E::A | E::B) => f(x),")),
        ("comments", with_arms("// a\n        E::A => 1, // b\n        E::B /* c */ => 2,")),
        (
            "tuple and struct variants",
            vec![grown(
                "enum E {\n    A(u8),\n    B { x: u8 },\n}\n\nfn pad1() {\n    one();\n    two();\n}\n",
                "    B { x: u8 },\n",
                "    B { x: u8 },\n    C(u8),\n",
                &arms("E::A(_) => 1,\n        E::B { .. } => 2,"),
            )],
        ),
        (
            "guarded catch-alls",
            with_arms("_ if t() => 0,\n        x if f(x) => 0,\n        E::A => 1,\n        E::B => 2,"),
        ),
        ("two matches", vec![file(BASE, &format!("{NEW_MATCH}{}", NEW_MATCH.replace("fn h", "fn g")))]),
        (
            "use super::* in a child module",
            vec![file(BASE, &format!("\nmod t {{\n    use super::*;\n{NEW_MATCH}}}\n"))],
        ),
        (
            "use super::E in a child module",
            vec![file(BASE, &format!("\nmod t {{\n    use super::E;\n{NEW_MATCH}}}\n"))],
        ),
    ]);
}

/// The enum in `src/m.rs`, and the match in `src/n.rs`, after `head`.
fn two_files(head: &str, added: &str) -> Vec<File> {
    let mut m = file(&format!("pub {BASE}"), "");
    m.path = "src/m.rs";
    let base = format!("{head}\nfn pad2() {{\n    one();\n}}\n");
    let n = File {
        path: "src/n.rs",
        variant: base.clone(),
        matching: format!("{base}{added}"),
        base,
    };
    vec![m, n]
}

#[test]
fn a_match_in_another_file_is_reported_there() {
    let written = NEW_MATCH.replace("E::", "crate::m::E::");
    for (name, head, added) in [
        ("use crate", "use crate::m::E;\n", NEW_MATCH),
        ("use super", "use super::m::{self, E};\n", NEW_MATCH),
        (
            "use as",
            "use crate::m::E as F;\n",
            &NEW_MATCH.replace("E::", "F::"),
        ),
        ("written path", "", &written),
    ] {
        assert_found(name, &two_files(head, added), &["src/n.rs"]);
    }
}

#[test]
fn an_enum_of_another_path_is_not_reported() {
    let in_fn = NEW_MATCH.replace("    match", "    use other::*;\n    match");
    no_finding(vec![
        ("other crate", two_files("use other::E;\n", NEW_MATCH)),
        ("other module", two_files("use crate::k::E;\n", NEW_MATCH)),
        ("no import", two_files("", NEW_MATCH)),
        ("glob", two_files("use crate::m::*;\n", NEW_MATCH)),
        (
            "moved by #[path]",
            two_files("#[path = \"q.rs\"]\nmod q;\nuse crate::m::E;\n", NEW_MATCH),
        ),
        ("glob in the function", vec![file(BASE, &in_fn)]),
        (
            "type parameter",
            vec![file(BASE, &format!("\nfn g<E>(e: E) {{}}\n{NEW_MATCH}"))],
        ),
        (
            "defined in two files",
            vec![
                file(BASE, NEW_MATCH),
                File {
                    path: "y.rs",
                    base: BASE.into(),
                    variant: BASE.into(),
                    matching: BASE.into(),
                },
            ],
        ),
    ]);
}

#[test]
fn a_match_that_is_complete_or_unclear_is_not_reported() {
    let two = |a: &str, b: &str| with_arms(&format!("{a}\n        {b}"));
    no_finding(vec![
        ("`_` arm", two("E::A => 1,", "_ => 2,")),
        (
            "all old variants and `_`",
            with_arms("E::A => 1,\n        E::B => 2,\n        _ => 3,"),
        ),
        (
            "binding arm",
            with_arms("E::A => 1,\n        E::B => 2,\n        x => f(x),"),
        ),
        (
            "captured `_`",
            with_arms("E::A => 1,\n        E::B => 2,\n        x @ _ => f(x),"),
        ),
        ("`_` in an or-pattern", two("E::A => 1,", "E::B | _ => 2,")),
        (
            "`#[cfg]` arm",
            with_arms("E::A => 1,\n        E::B => 2,\n        #[cfg(unix)]\n        E::D => 3,"),
        ),
        (
            "macro arm",
            with_arms("E::A => 1,\n        E::B => 2,\n        rest!() => 3,"),
        ),
        ("tuple", two("(E::A, _) => 1,", "(E::B, _) => 2,")),
        ("one-element tuple", two("(E::A,) => 1,", "(E::B,) => 2,")),
        ("no arms", with_arms("")),
        (
            "bare names after use E::*",
            vec![file(
                BASE,
                &arms("A => 1,\n        B => 2,").replace("    match", "    use E::*;\n    match"),
            )],
        ),
        (
            "if let",
            vec![file(
                BASE,
                "\nfn h(e: E) -> u8 {\n    if let E::A = e {\n        return 1;\n    }\n    2\n}\n",
            )],
        ),
        (
            "another enum with the same variants",
            vec![file(
                &format!("{BASE}\nenum F {{\n    A,\n    B,\n}}\n"),
                &NEW_MATCH.replace("E::", "F::").replace("e: E", "e: F"),
            )],
        ),
        (
            "the new match misses an old variant too",
            with_arms("E::A => 1,"),
        ),
        (
            "an old variant only under a guard",
            two("E::A => 1,", "E::B if t() => 2,"),
        ),
    ]);
}

#[test]
fn an_unclear_new_variant_is_not_reported() {
    let add = |c: &str| {
        let new = format!("    B,\n{c}");
        vec![grown(BASE, "    B,\n", &new, NEW_MATCH)]
    };
    no_finding(vec![
        ("`#[cfg]` variant", add("    #[cfg(unix)]\n    C,\n")),
        ("uninhabited", add("    C(Infallible),\n")),
        ("never type", add("    C(!),\n")),
        (
            "an empty enum",
            vec![grown(
                &format!("enum Nope {{}}\n\n{BASE}"),
                "    B,\n",
                "    B,\n    C(Nope),\n",
                NEW_MATCH,
            )],
        ),
        (
            "`#[cfg]` enum",
            vec![file(&format!("#[cfg(unix)]\n{BASE}"), NEW_MATCH)],
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    // Base has a match without B, and so does the merge.
    let old = format!("{BASE}{}", arms("E::A => 1,").replace("fn h", "fn old"));
    // Base already has C and a match without it; a side adds a second one,
    // and the other side a variant D.
    let broken = format!(
        "{}{}",
        BASE.replace("    B,\n", "    B,\n    C,\n"),
        NEW_MATCH
    );
    let again = NEW_MATCH.replace("fn h", "fn h2");
    no_finding(vec![
        (
            "a match in base misses a variant",
            vec![file(&old, "\nfn pad2() {}\n")],
        ),
        (
            "a match in base misses a variant, and a new one",
            vec![file(&old, NEW_MATCH)],
        ),
        (
            "the same problem in base",
            vec![grown(&broken, "    C,\n", "    C,\n    D,\n", &again)],
        ),
        // The variant's own side left its match behind.
        (
            "broken on the variant's side",
            vec![file(&format!("{BASE}{NEW_MATCH}"), &again)],
        ),
        // The new match lists the variant already.
        (
            "both sides know the variant",
            vec![File {
                matching: format!(
                    "{}{}",
                    BASE.replace("    B,\n", "    B,\n    C,\n"),
                    arms("E::A => 1,\n        E::B => 2,\n        E::C => 3,")
                ),
                ..file(BASE, "")
            }],
        ),
    ]);
}

#[test]
fn a_resolved_merge_that_covers_the_variant_is_not_reported() {
    let f = [file(BASE, NEW_MATCH)];
    let fixed = BEAD_MERGED.replace("E::B => 2,\n", "E::B => 2,\n        E::C => 3,\n");
    assert_ne!(fixed, BEAD_MERGED);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&f, std::slice::from_ref(&fixed), side), []);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let f = [file(BASE, NEW_MATCH)];
    let broken = format!("{BEAD_MERGED}\nfn broken( {{\n");
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    assert!(parse_entities(rust, &broken).is_err());
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&f, std::slice::from_ref(&broken), side), []);
    }
}

/// Each side adds a variant, and a match that covers only its own.
#[test]
fn variants_from_both_sides_are_one_finding() {
    let base = "enum E {\n    A,\n    /// Middle.\n    B,\n}\n\nfn pad1() {\n    one();\n    two();\n}\n\nfn pad2() {\n    three();\n    four();\n}\n";
    let new = |v: &str, f: &str| {
        arms(&format!(
            "E::A => 1,\n        E::B => 2,\n        E::{v} => 3,"
        ))
        .replace("fn h", f)
    };
    let ours = base
        .replace("    A,\n", "    C,\n    A,\n")
        .replace("\nfn pad2", &format!("{}\nfn pad2", new("C", "fn c")));
    let theirs = format!(
        "{}{}",
        base.replace("    B,\n", "    B,\n    D,\n"),
        new("D", "fn d")
    );
    let m = merge_lines(base, &ours, &theirs, &Labels::default());
    assert!(m.is_clean(), "{}", m.text);
    let found = check_merge(&[FileVersions {
        path: "x.rs",
        base,
        ours: &ours,
        theirs: &theirs,
        merged: &m.text,
    }]);
    let found: Vec<_> = found
        .iter()
        .filter(|f| f.kind == FindingKind::MissingField)
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(
        found,
        [
            "`E` gained variant `C` in ours, but 1 match from theirs doesn't cover it; \
          `E` gained variant `D` in theirs, but 1 match from ours doesn't cover it"
        ]
    );
}

#[test]
fn raw_identifiers_are_the_same_names() {
    let raw_enum = BASE.replace("enum E", "enum r#E");
    let raw_variant = BASE.replace("    A,", "    r#A,");
    one_finding(vec![
        ("raw enum", vec![file(&raw_enum, NEW_MATCH)]),
        ("raw variant", vec![file(&raw_variant, NEW_MATCH)]),
        (
            "raw variant in an arm",
            with_arms("E::r#A => 1,\n        E::B => 2,"),
        ),
        (
            "raw enum in an arm",
            with_arms("r#E::A => 1,\n        E::B => 2,"),
        ),
    ]);
}

#[test]
fn a_path_that_may_lead_to_another_item_is_not_reported() {
    no_finding(vec![
        // `x.rs` may not be the crate's root.
        (
            "crate path outside src",
            vec![file(BASE, &NEW_MATCH.replace("E::", "crate::E::"))],
        ),
        (
            "a trait of that name",
            vec![file(
                BASE,
                &format!("\nmod m {{\n    trait E {{}}\n}}\n{NEW_MATCH}"),
            )],
        ),
    ]);
}

/// A second file that can't be parsed may define the enum again.
#[test]
fn an_unparsable_file_with_the_enum_ends_the_check() {
    let y = |name: &str| File {
        path: "y.rs",
        base: "fn y() {}\n".into(),
        variant: "fn y() {}\n".into(),
        matching: format!("enum {name} {{}}\nfn broken( {{\n"),
    };
    for (name, count) in [("r#E", 0), ("E", 0), ("Other", 1)] {
        let files = [file(BASE, NEW_MATCH), y(name)];
        let broken = files[1].matching.clone();
        let rust = Language::from_path(Path::new("y.rs")).unwrap();
        assert!(parse_entities(rust, &broken).is_err());
        let merged = [BEAD_MERGED.to_string(), broken];
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(&files, &merged, side);
            assert_eq!(found.len(), count, "{name}: {found:?}");
        }
    }
}
