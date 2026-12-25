//! A Rust enum one side gives a new variant, and a `match` the other side
//! writes for the old ones with names from `use E::{A, B}`, in nested wrappers
//! (`Ok(Some(E::A))`) or in a tuple (`(E::A, _)`) (bead yonk-1lp83.273).
//! `check_exhaustive_rust_nested.rs` has globs and single wrappers.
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

/// Three files: one side adds `C` to `enum_file` (with a line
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

/// Those files, and a new match with these arms.
fn wrapped(arms: &[&str]) -> Vec<File> {
    files(ENUM, USER, &matching("t();", arms))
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

/// The old variants by bare name, in `Some(..)`.
const SOME: &[&str] = &["Some(A) => 1,", "Some(B) => 2,", "None => 3,"];
const PLAIN: &[&str] = &["A => 1,", "B => 2,"];
const TUPLE: &[&str] = &["(E::A, _) => 1,", "(E::B, _) => 2,"];

/// A new match with these arms, after `head` in its function.
fn after(head: &str, arms: &[&str]) -> Vec<File> {
    files(ENUM, USER, &matching(head, arms))
}

/// The same, with `import` at the top of the match's file.
fn importing(import: &str, head: &str, arms: &[&str]) -> Vec<File> {
    let user = format!("{import}\n{USER}");
    files(ENUM, &user, &matching(head, arms))
}

/// `arms`, and `last` after them.
fn and<'a>(arms: &[&'a str], last: &'a str) -> Vec<&'a str> {
    [arms, &[last]].concat()
}

const USE_CASE: &str = "use crate::a::E::{A, B};
pub fn f(e: Option<crate::a::E>) -> u32 {
    match e {
        Some(A) => 1,
        Some(B) => 2,
        None => 3,
    }
}
";
const NESTED_CASE: &str = "use crate::a::E;
pub fn f(e: Result<Option<E>, ()>) -> u32 {
    match e {
        Ok(Some(E::A)) => 1,
        Ok(Some(E::B)) => 2,
        Ok(None) => 3,
        Err(_) => 4,
    }
}
";
const TUPLE_CASE: &str = "use crate::a::E;
pub fn f(e: E, n: bool) -> u32 {
    match (e, n) {
        (E::A, _) => 1,
        (E::B, _) => 2,
    }
}
";

/// The files of a case of the bead, whose other side adds `added` to `b.rs`.
fn bead(added: &str) -> Vec<File> {
    let base = "pub fn z() -> u32 {\n    0\n}\n";
    let old = "pub enum E {\n    A,\n    B,\n}\n";
    vec![
        same("src/main.rs", "mod a;\nmod b;\nfn main() {\n    b::z();\n}\n"),
        File {
            variant: "pub enum E {\n    A,\n    B,\n    C,\n}\n".into(),
            ..same("src/a.rs", old)
        },
        File {
            matching: format!("{base}{added}"),
            ..same("src/b.rs", base)
        },
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    one_finding(vec![
        ("rust-match-use-variants", bead(USE_CASE)),
        ("rust-match-nested", bead(NESTED_CASE)),
        ("rust-match-tuple", bead(TUPLE_CASE)),
    ]);
}

#[test]
fn names_from_a_use_are_reported() {
    let within = "use crate::a::E::{A, B};";
    let ok = [
        "Ok(Some(A)) => 1,",
        "Ok(Some(B)) => 2,",
        "Ok(None) => 3,",
        "Err(_) => 4,",
    ];
    one_finding(vec![
        ("in the function", after(within, SOME)),
        ("without a wrapper", after(within, PLAIN)),
        ("at the top of the file", importing(within, "t();", SOME)),
        ("two imports", after("use E::A;\n    use E::B;", SOME)),
        ("two levels", importing("use crate::a::E::A;", "use E::B;", SOME)),
        ("with the enum", after("use crate::a::E::{self, A, B};", SOME)),
        ("a name and a path", after("use E::A;", &["Some(A | E::B) => 1,", "None => 3,"])),
        ("a name beside a glob", after("use E::A;\n    use E::*;", PLAIN)),
        ("nearer than a glob", importing("use other::*;", within, SOME)),
        ("in nested wrappers", after(within, &ok)),
        ("in a tuple", after(within, &["(A, _) => 1,", "(B, _) => 2,"])),
        ("a raw name", after(within, &["Some(r#A | B) => 1,", "None => 3,"])),
    ]);
}

#[test]
fn nested_wrappers_are_reported() {
    one_finding(vec![
        (
            "Some in Some",
            wrapped(&[
                "Some(Some(E::A)) => 1,",
                "Some(Some(E::B)) => 2,",
                "Some(None) => 3,",
                "None => 4,",
            ]),
        ),
        (
            "or-patterns at each depth",
            wrapped(&["Some(Some(E::A | E::B) | None) | None => 1,"]),
        ),
        (
            "Err in Some",
            wrapped(&["Some(Err(E::A | E::B)) => 1,", "Some(Ok(_)) => 2,", "None => 3,"]),
        ),
        (
            "three deep",
            wrapped(&[
                "Some(Ok(Some(&E::A | &E::B))) => 1,",
                "Some(Ok(None)) => 2,",
                "Some(Err(_)) => 3,",
                "None => 4,",
            ]),
        ),
        (
            "a closed wrapper beside it",
            wrapped(&["Ok(Some(_)) => 1,", "Ok(None) => 2,", "Err(E::A | E::B) => 3,"]),
        ),
        (
            "guarded catch-alls",
            wrapped(&[
                "Ok(_) if t() => 0,",
                "Ok(Some(x)) if f(x) => 0,",
                "Ok(Some(E::A | E::B)) => 1,",
                "Ok(None) => 2,",
                "Err(_) => 3,",
            ]),
        ),
    ]);
}

#[test]
fn tuples_are_reported() {
    one_finding(vec![
        ("second place", wrapped(&["(_, E::A) => 1,", "(_, E::B) => 2,"])),
        ("three places", wrapped(&["(_, E::A, _) => 1,", "(_, E::B, _) => 2,"])),
        ("or-pattern in it", wrapped(&["(E::A | E::B, _) => 1,"])),
        ("or-pattern of tuples", wrapped(&["(E::A, _) | (E::B, _) => 1,"])),
        ("references", wrapped(&["&(E::A, _) => 1,", "(&E::B, _) => 2,"])),
        ("a comma at the end", wrapped(&["(E::A, _,) => 1,", "((E::B), _) => 2,"])),
        ("guarded `(_, _)`", wrapped(&and(TUPLE, "(_, _) if t() => 0,"))),
        ("guarded `(x, _)`", wrapped(&and(TUPLE, "(x, _) if f(x) => 0,"))),
        ("guarded `_`", wrapped(&and(TUPLE, "_ if t() => 0,"))),
    ]);
}

#[test]
fn a_catch_all_is_not_reported() {
    let names = |last| after("use E::{A, B};", &and(SOME, last));
    let nested = |last| {
        wrapped(&[
            "Ok(Some(E::A)) => 1,",
            "Ok(Some(E::B)) => 2,",
            "Ok(None) => 3,",
            "Err(_) => 4,",
            last,
        ])
    };
    let tuple = |last| wrapped(&and(TUPLE, last));
    no_finding(vec![
        ("names, `_`", names("_ => 4,")),
        ("names, binding", names("x => f(x),")),
        ("names, Some(_)", names("Some(_) => 4,")),
        ("names, Some(x)", names("Some(x) => f(x),")),
        (
            "plain names, binding",
            after("use E::{A, B};", &and(PLAIN, "x => f(x),")),
        ),
        ("nested, `_`", nested("_ => 5,")),
        ("nested, binding", nested("x => f(x),")),
        ("nested, Ok(_)", nested("Ok(_) => 5,")),
        ("nested, Ok(x)", nested("Ok(x) => f(x),")),
        ("nested, Ok(Some(_))", nested("Ok(Some(_)) => 5,")),
        ("nested, Ok(Some(x))", nested("Ok(Some(x)) => f(x),")),
        ("nested, Ok(Some(E::A | _))", nested("Ok(Some(E::A | _)) => 5,")),
        ("tuple, `_`", tuple("_ => 3,")),
        ("tuple, binding", tuple("x => f(x),")),
        ("tuple, (_, _)", tuple("(_, _) => 3,")),
        ("tuple, (x, _)", tuple("(x, _) => f(x),")),
        ("tuple, (_, x)", tuple("(_, x) => f(x),")),
        ("tuple, (x, y)", tuple("(x, y) => f(x),")),
        ("tuple, (..)", tuple("(..) => 3,")),
    ]);
}

#[test]
fn a_variant_only_under_a_guard_is_not_reported() {
    no_finding(vec![
        (
            "names",
            after(
                "use E::{A, B};",
                &["Some(A) => 1,", "Some(B) if t() => 2,", "None => 3,"],
            ),
        ),
        (
            "nested",
            wrapped(&[
                "Ok(Some(E::A)) => 1,",
                "Ok(Some(E::B)) if t() => 2,",
                "Ok(None) => 3,",
                "Err(_) => 4,",
            ]),
        ),
        ("tuple", wrapped(&["(E::A, _) => 1,", "(E::B, _) if t() => 2,"])),
    ]);
}

#[test]
fn a_tuple_with_another_pattern_is_not_reported() {
    no_finding(vec![
        (
            "a literal",
            wrapped(&["(E::A, true) => 1,", "(E::A, false) => 2,", "(E::B, _) => 3,"]),
        ),
        ("a binding", wrapped(&["(E::A, n) => f(n),", "(E::B, _) => 2,"])),
        ("`..`", wrapped(&["(E::A, ..) => 1,", "(E::B, ..) => 2,"])),
        ("`..` in one arm", wrapped(&["(E::A, _) => 1,", "(E::B, ..) => 2,"])),
        ("two enums", wrapped(&["(E::A, E::A) => 1,", "(E::B, _) => 2,"])),
        ("two places", wrapped(&["(E::A, _) => 1,", "(_, E::B) => 2,"])),
        ("two lengths", wrapped(&["(E::A, _) => 1,", "(E::B, _, _) => 2,"])),
        ("a tuple in it", wrapped(&["((E::A, _), _) => 1,", "((E::B, _), _) => 2,"])),
        ("a guarded literal", wrapped(&and(TUPLE, "(E::A, true) if t() => 0,"))),
        ("one element", wrapped(&["(E::A,) => 1,", "(E::B,) => 2,"])),
        (
            "a wrapper in it",
            wrapped(&["(Some(E::A), _) => 1,", "(Some(E::B), _) => 2,", "(None, _) => 3,"]),
        ),
        (
            "in a wrapper",
            wrapped(&["Some((E::A, _)) => 1,", "Some((E::B, _)) => 2,", "None => 3,"]),
        ),
    ]);
}

#[test]
fn a_name_that_may_be_something_else_is_not_reported() {
    let names = "use E::{A, B};";
    let outer = |inner| importing("use crate::a::E::{A, B};", inner, SOME);
    let two = format!("{ENUM}\npub enum F {{\n    A,\n    B,\n}}\n");
    no_finding(vec![
        ("no import", after("t();", SOME)),
        ("one name without an import", after("use E::A;", SOME)),
        ("a constant", importing("const A: u8 = 1;", names, SOME)),
        ("a struct", importing("struct A;", names, SOME)),
        ("a second import", importing("use other::A;", names, SOME)),
        ("a second import beside it", after("use E::{A, B};\n    use other::A;", SOME)),
        ("another enum", after("use other::{A, B};", SOME)),
        (
            "an enum with the same variants",
            files(&two, USER, &matching("use crate::a::F::{A, B};", SOME)),
        ),
        (
            "names of two enums",
            files(&two, USER, &matching("use E::A;\n    use crate::a::F::B;", SOME)),
        ),
        ("renamed", after("use E::{B as A, A as B};", SOME)),
        ("one renamed", after("use E::{A, A as B};", SOME)),
        ("`#[cfg]` import", after("#[cfg(unix)]\n    use E::{A, B};", SOME)),
        ("a nearer glob of an enum", outer("use other::F::*;")),
        ("a nearer glob of a module", outer("use other::*;")),
        ("a nearer macro call", outer("define!();")),
        ("a wrapper after a glob", after("use E::*;", SOME)),
        ("a name and a glob in a wrapper", after("use E::A;\n    use E::*;", SOME)),
    ]);
}

#[test]
fn a_non_exhaustive_enum_of_another_crate_is_not_reported() {
    let enum_file = format!("#[non_exhaustive]\n{ENUM}");
    let user = "use krate::a::E;\n\npub fn keep() {}\n";
    for (name, head, arms) in [
        ("names", "use krate::a::E::{A, B};", SOME),
        ("tuple", "t();", TUPLE),
        (
            "nested",
            "t();",
            &["Some(Some(E::A | E::B)) => 1,", "Some(None) | None => 2,"],
        ),
    ] {
        let mut files = files(&enum_file, user, &matching(head, arms));
        files[2].path = "tests/it.rs";
        assert_found(name, &files, false);
    }
}

#[test]
fn a_match_that_was_already_broken_is_not_reported() {
    no_finding(vec![
        (
            "no Ok(None)",
            wrapped(&["Ok(Some(E::A | E::B)) => 1,", "Err(_) => 2,"]),
        ),
        (
            "Ok(None) under a guard",
            wrapped(&["Ok(Some(E::A | E::B)) => 1,", "Ok(None) if t() => 2,", "Err(_) => 3,"]),
        ),
        ("no Err", wrapped(&["Ok(Some(E::A | E::B)) => 1,", "Ok(None) => 2,"])),
        (
            "no outer None",
            wrapped(&["Some(Some(E::A | E::B)) => 1,", "Some(None) => 2,"]),
        ),
        (
            "only Ok(None)",
            wrapped(&["Ok(None) => 1,", "Err(E::A | E::B) => 2,"]),
        ),
        ("a variant is missing", wrapped(&["(E::A, _) => 1,"])),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    for (form, case, arm) in [
        ("names", USE_CASE, "        Some(crate::a::E::C) => 5,\n"),
        ("nested", NESTED_CASE, "        Ok(Some(E::C)) => 5,\n"),
        ("tuple", TUPLE_CASE, "        (E::C, _) => 5,\n"),
    ] {
        // The match without its `use`, which the file has once.
        let (import, case) = case.split_once('\n').unwrap();
        let user = format!("{import}\n\npub fn keep() {{}}\n");
        let both = files(ENUM, &user, case);
        assert_found(form, &both, true);
        let case_of = |what: &str| format!("{form}: {what}");

        let mut no_variant = both.clone();
        no_variant[1] = same("src/a.rs", ENUM);
        assert_found(&case_of("no variant added"), &no_variant, false);

        let mut one_side = both.clone();
        one_side[2].variant = std::mem::replace(&mut one_side[2].matching, user.clone());
        assert_found(&case_of("variant and match on one side"), &one_side, false);

        // Base has `C` and the match without it; one side adds `D`, the other
        // the same match again.
        let broken = user.replacen("pub fn keep", &format!("{case}\npub fn keep"), 1);
        let has_c = ENUM.replace("    A,\n", "    A,\n    C,\n");
        let again = case.replace("fn f", "fn f2");
        let mut in_base = files(&has_c, &broken, &again);
        in_base[1].variant = has_c.replace("    B,\n", "    B,\n    D,\n");
        assert_found(&case_of("the same gap in base"), &in_base, false);

        // Base has the match, so the variant's side left it behind.
        let own = files(ENUM, &broken, &again);
        assert_found(&case_of("the gap on the variant's side"), &own, false);

        let mut texts: Vec<String> = both.iter().map(|f| merged(form, f)).collect();
        let covering = case.replacen("=> 2,\n", &format!("=> 2,\n{arm}"), 1);
        assert_ne!(covering, case);
        texts[2] = texts[2].replace(case, &covering);
        assert!(texts[2].contains(&covering));
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(findings(&both, &texts, side), [], "{form}: resolved");
        }
    }
}

/// `Some(` around `inner`, `depth` times, with a `None` arm for each.
fn deep(depth: usize, inner: &str) -> Vec<File> {
    let wrap = |n: usize, p: &str| format!("{}{p}{} => 1,", "Some(".repeat(n), ")".repeat(n));
    let mut arms = vec![wrap(depth, inner)];
    arms.extend((0..depth).map(|n| wrap(n, "None")));
    let arms: Vec<&str> = arms.iter().map(String::as_str).collect();
    wrapped(&arms)
}

#[test]
fn deep_nesting_is_left_out_without_a_panic() {
    assert_found("8 deep", &deep(8, "E::A | E::B"), true);
    assert_found("9 deep", &deep(9, "E::A | E::B"), false);
    assert_found("200 deep", &deep(200, "E::A | E::B"), false);
}

#[test]
fn a_let_with_a_name_from_a_use_is_reported() {
    let one = "pub enum E {\n    B,\n}\n\npub fn keep() {}\n";
    let added = "pub fn g(e: E) {\n    use E::B;\n    let B = e;\n}\n";
    let files = files(one, USER, added);
    let texts: Vec<String> = files.iter().map(|f| merged("let", f)).collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, &texts, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].3.contains("1 `let` pattern from"), "{found:?}");
    }
}
