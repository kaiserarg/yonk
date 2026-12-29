//! A Rust enum one side gives a new variant, and a `match` the other side
//! writes for the old ones with bare names (`use E::*`) or in `Some(..)`,
//! `Ok(..)` or `Err(..)` (bead yonk-1lp83.146). `check_exhaustive_rust.rs` has
//! the plain `E::A` form.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// variant and on the side that adds the match.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    variant: String,
    matching: String,
}

const LIB: &str = "mod a;
mod b;

pub fn all() {
    a::keep();
    b::keep();
}
";
const ENUM: &str = "pub enum E {
    A,
    B,
}

pub fn keep() {}
";
const USER: &str = "use crate::a::E;

pub fn f(_e: &E) {}

pub fn keep() {}
";

fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        variant: text.into(),
        matching: text.into(),
    }
}

/// The bead's three files: one side adds `C` to `enum_file` (with a line
/// `    B,`), the other adds `added` to `user` before its last function.
fn files(enum_file: &str, user: &str, added: &str) -> Vec<File> {
    let grown = enum_file.replacen("    B,\n", "    B,\n    C,\n", 1);
    assert_ne!(grown, enum_file);
    let matching = user.replacen("pub fn keep", &format!("{added}\npub fn keep"), 1);
    assert_ne!(matching, user);
    vec![
        same("src/lib.rs", LIB),
        File {
            variant: grown,
            ..same("src/a.rs", enum_file)
        },
        File {
            matching,
            ..same("src/b.rs", user)
        },
    ]
}

/// A new match on `e` with these arms, after `head` in its function.
fn matching(head: &str, arms: &[&str]) -> String {
    let arms: String = arms.iter().map(|a| format!("        {a}\n")).collect();
    format!("pub fn g(e: T) -> i32 {{\n    {head}\n    match e {{\n{arms}    }}\n}}\n")
}

/// The bead's files with a new match with these arms.
fn wrapped(arms: &[&str]) -> Vec<File> {
    files(ENUM, USER, &matching("t();", arms))
}

const BARE: &[&str] = &["A => 1,", "B => 2,"];

/// A new match with bare names, after `head` in its function.
fn bare(head: &str) -> Vec<File> {
    files(ENUM, USER, &matching(head, BARE))
}

/// [`BARE`] in a file that starts with `head`.
fn bare_after(head: &str) -> Vec<File> {
    files(ENUM, &format!("{head}{USER}"), &matching("t();", BARE))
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

/// The findings of any kind, as (path, kind, side, message), when `side` adds
/// the variant.
fn findings(
    files: &[File],
    merged: &[String],
    side: MergeSide,
) -> Vec<(String, FindingKind, Option<MergeSide>, String)> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.variant, &f.matching),
                MergeSide::Theirs => (&f.matching, &f.variant),
            };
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
        .map(|f| (f.path.unwrap_or_default(), f.kind, f.side, f.message))
        .collect()
}

/// Check git's merged text in both side orders: one finding on `E` in
/// `src/b.rs`, or none.
fn assert_found(name: &str, files: &[File], found: bool) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.variant, &f.matching, m] {
            let parsed = parse_entities(Language::from_path(Path::new(f.path)).unwrap(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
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
        // `yonk check` exits 2 on every kind but `BothEdited`.
        let want = (
            "src/b.rs".to_string(),
            FindingKind::MissingField,
            Some(side),
            message.to_string(),
        );
        let want: Vec<_> = found.then_some(want).into_iter().collect();
        let mut got = findings(files, &merged, side);
        got.retain(|(_, kind, ..)| found || *kind == FindingKind::MissingField);
        assert_eq!(got, want, "{name} ({side:?} added the variant)");
    }
}

fn one_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, true);
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, false);
    }
}

const GLOB_CASE: &str = "pub fn g(e: &E) -> i32 {
    use E::*;
    match e {
        A => 1,
        B => 2,
    }
}
";
const OPTION_CASE: &str = "pub fn g(e: Option<&E>) -> i32 {
    match e {
        Some(E::A) => 1,
        Some(E::B) => 2,
        None => 3,
    }
}
";

#[test]
fn the_beads_cases_are_reported_once() {
    one_finding(vec![
        ("exhaustive-glob", files(ENUM, USER, GLOB_CASE)),
        ("exhaustive-option", files(ENUM, USER, OPTION_CASE)),
    ]);
}

#[test]
fn bare_variants_after_a_glob_are_reported() {
    let payloads = "pub enum E {\n    A(u8),\n    D { x: u8 },\n    B,\n}\n\npub fn keep() {}\n";
    let in_block = "pub fn g(e: E) -> i32 {\n    use E::*;\n    if t() {\n        return match e {\n            A => 1,\n            B => 2,\n        };\n    }\n    0\n}\n";
    one_finding(vec![
        (
            "module-level glob",
            files(
                ENUM,
                &USER.replace("::E;\n", "::E;\nuse E::*;\n"),
                &matching("t();", BARE),
            ),
        ),
        ("glob by a full path", bare("use crate::a::E::*;")),
        ("glob in a list", bare("use crate::a::{E::*};")),
        ("glob around the match's block", files(ENUM, USER, in_block)),
        (
            "`use super::*` beside the glob",
            files(
                ENUM,
                USER,
                &format!(
                    "mod t {{\n    use super::*;\n    use E::*;\n\n{}}}\n",
                    matching("t();", BARE)
                ),
            ),
        ),
        (
            "tuple and struct variants",
            files(
                payloads,
                USER,
                &matching("use E::*;", &["A(_) => 1,", "D { .. } => 2,", "B => 3,"]),
            ),
        ),
        (
            "bare and written variants",
            files(ENUM, USER, &matching("use E::*;", &["A => 1,", "E::B => 2,"])),
        ),
        (
            "or-pattern and a raw name",
            files(ENUM, USER, &matching("use E::*;", &["r#A | B => 1,"])),
        ),
        (
            "guarded catch-all",
            files(
                ENUM,
                USER,
                &matching("use E::*;", &["x if t() => 0,", "A => 1,", "B => 2,"]),
            ),
        ),
        (
            "a variant named None",
            files(
                &ENUM.replace("    A,", "    None,"),
                USER,
                &matching("use E::*;", &["None => 1,", "B => 2,"]),
            ),
        ),
    ]);
}

#[test]
fn wrapped_variants_are_reported() {
    one_finding(vec![
        ("or-pattern", wrapped(&["Some(E::A | E::B) => 1,", "None => 2,"])),
        (
            "or-pattern of wrappers",
            wrapped(&["None | Some(E::A) => 1,", "Some(E::B) => 2,"]),
        ),
        (
            "references",
            wrapped(&["Some(&E::A) => 1,", "&Some(E::B) => 2,", "None => 3,"]),
        ),
        (
            "captured, in parentheses",
            wrapped(&["Some(x @ (E::A | E::B)) => f(x),", "None => 3,"]),
        ),
        (
            "Ok",
            wrapped(&["Ok(E::A) => 1,", "Ok(E::B) => 2,", "Err(_) => 3,"]),
        ),
        (
            "Err",
            wrapped(&["Err(E::A) => 1,", "Err(E::B) => 2,", "Ok(_) => 3,"]),
        ),
        (
            "Ok and Err, one match",
            wrapped(&["Ok(E::A | E::B) => 1,", "Err(E::A | E::B) => 2,"]),
        ),
        (
            "guarded catch-alls",
            wrapped(&[
                "Some(_) if t() => 0,",
                "Some(x) if f(x) => 0,",
                "Some(E::A) => 1,",
                "Some(E::B) => 2,",
                "None => 3,",
            ]),
        ),
        (
            "written path",
            wrapped(&["Some(crate::a::E::A | E::B) => 1,", "None => 3,"]),
        ),
    ]);

    // `Ok` covers the variant and `Err` does not: the other side can't know it,
    // so only a resolved merge has this.
    let files = wrapped(&["Ok(E::A | E::B) => 1,", "Err(E::A | E::B) => 2,"]);
    let mut texts: Vec<String> = files.iter().map(|f| merged("resolved", f)).collect();
    let half = texts[2].replace("Ok(E::A | E::B)", "Ok(E::A | E::B | E::C)");
    assert_ne!(half, texts[2]);
    texts[2] = half;
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, &texts, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].3.contains("but 1 match from"), "{found:?}");
    }
}

#[test]
fn a_catch_all_is_not_reported() {
    let globbed = |last: &str| files(ENUM, USER, &matching("use E::*;", &["A => 1,", "B => 2,", last]));
    let option = |last: &str| {
        wrapped(&["Some(E::A) => 1,", "Some(E::B) => 2,", "None => 3,", last])
    };
    no_finding(vec![
        ("bare, `_`", globbed("_ => 3,")),
        ("bare, binding", globbed("x => f(x),")),
        ("bare, captured `_`", globbed("x @ _ => f(x),")),
        ("wrapped, `_`", option("_ => 4,")),
        ("wrapped, binding", option("x => f(x),")),
        ("Some(_)", option("Some(_) => 4,")),
        ("Some(x)", option("Some(x) => f(x),")),
        ("Some(ref x)", option("Some(ref x) => f(x),")),
        ("Some(..)", option("Some(..) => 4,")),
        ("Some(E::B | _)", option("Some(E::B | _) => 4,")),
        (
            "Ok(_) and Err(_)",
            wrapped(&["Ok(E::A) => 1,", "Ok(E::B) => 2,", "Ok(_) => 3,", "Err(_) => 4,"]),
        ),
    ]);
}

#[test]
fn a_variant_only_under_a_guard_is_not_reported() {
    no_finding(vec![
        (
            "bare",
            files(ENUM, USER, &matching("use E::*;", &["A => 1,", "B if t() => 2,"])),
        ),
        (
            "wrapped",
            wrapped(&["Some(E::A) => 1,", "Some(E::B) if t() => 2,", "None => 3,"]),
        ),
        (
            "None",
            wrapped(&["Some(E::A) => 1,", "Some(E::B) => 2,", "None if t() => 3,"]),
        ),
    ]);
}

#[test]
fn a_bare_name_that_may_be_something_else_is_not_reported() {
    let other_enum = format!("{ENUM}\npub enum F {{\n    A,\n    B,\n}}\n");
    let outer = |inner: &str| {
        files(
            ENUM,
            &USER.replace("::E;\n", "::E;\nuse E::*;\n"),
            &matching(inner, BARE),
        )
    };
    no_finding(vec![
        ("no glob", bare("t();")),
        ("a glob of a module", bare("use crate::a::*;")),
        ("a glob of an unknown enum", bare("use other::E::*;")),
        ("a constant", bare_after("const A: u8 = 1;\n")),
        ("a constant beside the glob", bare("use E::*;\n    const A: E = E::B;")),
        ("a struct", bare("use E::*;\n    struct A;")),
        ("an import", bare("use E::*;\n    use other::A;")),
        ("a renamed import", bare("use E::*;\n    use other::x as A;")),
        ("an inner glob of another enum", outer("use other::F::*;")),
        ("an inner glob of a module", outer("use other::*;")),
        (
            "another enum with the same variants",
            files(&other_enum, USER, &matching("use crate::a::F::*;", BARE)),
        ),
        (
            "an uppercase binding",
            files(
                ENUM,
                USER,
                &matching("use E::*;", &["A => 1,", "B => 2,", "Other => 3,"]),
            ),
        ),
        ("`#[cfg]` glob", bare("#[cfg(unix)]\n    use E::*;")),
        ("a macro call beside the glob", bare("use E::*;\n    define!();")),
        ("a macro call nearer the match", outer("define! {}")),
    ]);
}

#[test]
fn an_unclear_wrapper_is_not_reported() {
    no_finding(vec![
        (
            "bare names in a wrapper",
            files(
                ENUM,
                USER,
                &matching("use E::*;", &["Some(A) => 1,", "Some(B) => 2,", "None => 3,"]),
            ),
        ),
        (
            "tuple around it",
            wrapped(&["(Some(E::A), _) => 1,", "(Some(E::B), _) => 2,", "(None, _) => 3,"]),
        ),
        (
            "tuple in it",
            wrapped(&["Some((E::A, _)) => 1,", "Some((E::B, _)) => 2,", "None => 3,"]),
        ),
        (
            "two values",
            wrapped(&["Some(E::A, _) => 1,", "Some(E::B, _) => 2,", "None => 3,"]),
        ),
        (
            "nested wrappers",
            wrapped(&["Some(Some(E::A)) => 1,", "Some(Some(E::B)) => 2,", "None => 3,"]),
        ),
        ("no None arm", wrapped(&["Some(E::A) => 1,", "Some(E::B) => 2,"])),
        ("no Err arm", wrapped(&["Ok(E::A) => 1,", "Ok(E::B) => 2,"])),
        ("no Ok arm", wrapped(&["Err(E::A) => 1,", "Err(E::B) => 2,"])),
        (
            "`#[cfg]` arm",
            wrapped(&[
                "Some(E::A) => 1,",
                "Some(E::B) => 2,",
                "#[cfg(unix)]\n        Some(E::D) => 3,",
                "None => 4,",
            ]),
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    for (form, case, covering) in [
        ("glob", GLOB_CASE, GLOB_CASE.replace("2,\n", "2,\n        C => 4,\n")),
        (
            "option",
            OPTION_CASE,
            OPTION_CASE.replace("2,\n", "2,\n        Some(E::C) => 4,\n"),
        ),
    ] {
        let both = files(ENUM, USER, case);
        let case_of = |what: &str| format!("{form}: {what}");

        let mut no_variant = both.clone();
        no_variant[1] = same("src/a.rs", ENUM);
        assert_found(&case_of("no variant added"), &no_variant, false);

        let mut one_side = both.clone();
        one_side[2].variant = std::mem::replace(&mut one_side[2].matching, USER.into());
        assert_found(&case_of("variant and match on one side"), &one_side, false);

        // Base has `C` and the match without it; one side adds `D`, the other
        // the same match again.
        let broken = USER.replacen("pub fn keep", &format!("{case}\npub fn keep"), 1);
        let has_c = ENUM.replace("    A,\n", "    A,\n    C,\n");
        let again = case.replace("fn g", "fn g2");
        let mut in_base = files(&has_c, &broken, &again);
        in_base[1].variant = has_c.replace("    B,\n", "    B,\n    D,\n");
        assert_found(&case_of("the same gap in base"), &in_base, false);

        // Base has the match, so the variant's side left it behind.
        let own = files(ENUM, &broken, &again);
        assert_found(&case_of("the gap on the variant's side"), &own, false);

        let mut texts: Vec<String> = both.iter().map(|f| merged(form, f)).collect();
        assert_ne!(covering, case);
        texts[2] = texts[2].replace(case, &covering);
        assert!(texts[2].contains(&covering));
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&both, &texts, side), [], "{form}: resolved");
        }
    }
}
