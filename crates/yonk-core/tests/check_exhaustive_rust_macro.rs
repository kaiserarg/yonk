//! A Rust enum that one side gives a variant, and a `match` without it that the
//! other side writes in the arguments of a standard macro (`println!`, `vec!`),
//! which the parser gives as tokens (`E0004`, bead yonk-1lp83.356).
//! `check_exhaustive_rust.rs` has the matches outside macros.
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
    using: String,
}

const LIB: &str = "pub mod a;\npub mod b;\n";
const ENUM: &str = "pub enum E { A, B }\n";
const GROWN: &str = "pub enum E { A, B, C }\n";
const USE: &str = "use crate::a::E;\n";

fn file(path: &'static str, base: &str, variant: &str, using: &str) -> File {
    File {
        path,
        base: base.into(),
        variant: variant.into(),
        using: using.into(),
    }
}

/// `a.rs` goes from `base` to `grown` on one side; the other adds `added` to
/// `b.rs`, which has `head`.
fn files(base: &str, grown: &str, head: &str, added: &str) -> Vec<File> {
    vec![
        file("src/lib.rs", LIB, LIB, LIB),
        file("src/a.rs", base, grown, base),
        file("src/b.rs", head, head, &format!("{head}{added}")),
    ]
}

/// The bead's enum, and `added` in a file that imports it.
fn using(added: &str) -> Vec<File> {
    files(ENUM, GROWN, USE, added)
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.variant, &f.using);
    assert_eq!(text, merge(&f.using, &f.variant), "{name}");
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
                MergeSide::Ours => (&f.variant, &f.using),
                MergeSide::Theirs => (&f.using, &f.variant),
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

/// Check git's merged text in both side orders: one finding on `E` in the
/// given file, on these uses ("1 match from {} doesn't"), or none.
fn assert_found(name: &str, files: &[File], want: Option<(&str, &str)>) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    assert_found_in(name, files, &merged, want);
}

fn assert_found_in(name: &str, files: &[File], merged: &[String], want: Option<(&str, &str)>) {
    for (f, m) in files.iter().zip(merged) {
        for src in [&f.base, &f.variant, &f.using, m] {
            let parsed = parse_entities(Language::from_path(Path::new(f.path)).unwrap(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, added, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        // `yonk check` exits 2 on every kind but `BothEdited`.
        let want: Vec<_> = want
            .iter()
            .map(|(path, uses)| {
                let uses = uses.replace("{}", other);
                let message = format!("`E` gained variant `C` in {added}, but {uses} cover it");
                (
                    path.to_string(),
                    FindingKind::MissingField,
                    Some(side),
                    message,
                )
            })
            .collect();
        let mut got = findings(files, merged, side);
        got.retain(|(_, kind, ..)| !want.is_empty() || *kind == FindingKind::MissingField);
        assert_eq!(got, want, "{name} ({side:?} added the variant)");
    }
}

const ONE: &str = "1 match from {} doesn't";
const ARMS: &str = "{ E::A => 1, E::B => 2 }";

fn found(name: &str, files: &[File]) {
    assert_found(name, files, Some(("src/b.rs", ONE)));
}

fn silent(name: &str, files: &[File]) {
    assert_found(name, files, None);
}

/// A function with `body`, in which `ARMS` stands for the arms of both variants.
fn body(body: &str) -> String {
    format!("pub fn u(e: E) {{ {} }}\n", body.replace("ARMS", ARMS))
}

#[test]
fn the_beads_case_is_reported_once() {
    let added = "pub fn f(e: crate::a::E) { println!(\"{}\", match e { crate::a::E::A => 1, crate::a::E::B => 2 }); }\n";
    let case = files(ENUM, GROWN, "pub fn z() {}\n", added);
    found("rust-macro-match", &case);
}

#[test]
fn every_readable_match_is_reported() {
    for text in [
        "let _s = format!(\"{}\", match e ARMS);",
        "assert!(match e { E::A => true, E::B => false });",
        "assert_eq!(1, match e ARMS, \"text\");",
        "let _v = vec![match e ARMS];",
        "let _v = vec![match e ARMS; 2];",
        "let _v = vec![0, match e ARMS, 3];",
        "std::println!(\"{}\", match e ARMS);",
        "println!(\"{x}\", x = match e ARMS);",
        "println! { \"{}\", match e ARMS }",
        "println!(\"{}\", format!(\"{}\", match e ARMS));",
        "println!(\"{}\", { let y = match e ARMS; y + 1 });",
        "println!(\"{}\", 1 + (match &e { &E::A => 1, &E::B => 2 }));",
        "println!(\"{}\", match 1 { 1 => match e ARMS, _ => 0 });",
        "println!(\"{}\", match (match e ARMS) { 1 => 1, _ => 0 });",
        "println!(\"{}\", match match e ARMS { 1 => 1, _ => 0 });",
        "println!(\"{}\", match Some(e) { Some(E::A) => 1, Some(E::B) => 2, None => 3 });",
        "println!(\"{}\", match e { E::A | E::B => 1 });",
        "println!(\"é {} ü\", /* ö */ match e /* ä */ ARMS);",
        // Another macro as a value changes no name.
        "println!(\"{} {}\", my!(1), match e ARMS);",
        "println!(\"{}\", match e { E::A => my!(1), E::B => m::my!(2) });",
        "println!(\"{}\", match my!(e) ARMS);",
    ] {
        found(text, &using(&body(text)));
    }
    let bare = body("use crate::a::E::{A, B}; let _s = format!(\"{}\", match e { A => 1, B => 2 });");
    found("bare names", &using(&bare));
    let bare = body("use crate::a::E::*; let _s = format!(\"{}\", match e { A => 1, B => 2 });");
    found("bare names after a glob", &using(&bare));
    let std = format!("use std::println;\n{}", body("println!(\"{}\", match e ARMS);"));
    found("the standard macro, imported", &using(&std));
}

#[test]
fn two_matches_are_counted() {
    let text = body("println!(\"{} {}\", match e ARMS, match e ARMS);");
    let want = Some(("src/b.rs", "2 matches from {} don't"));
    assert_found("two", &using(&text), want);
    let text = body("println!(\"{}\", match e { E::A => match e ARMS, E::B => 2 });");
    assert_found("one in the other", &using(&text), want);
}

#[test]
fn self_in_an_impl_is_reported() {
    let text = |variants: &str, body: &str| {
        format!(
            "pub enum E {{\n    A,\n    B,\n{variants}}}\n\npub fn keep() {{}}\n\n\
             impl E {{\n    pub fn one(&self) {{}}\n{body}}}\n"
        )
    };
    let base = text("", "");
    let using = text(
        "",
        "    pub fn u(&self, w: &mut String) {\n        let _ = write!(w, \"{}\", match self { Self::A => 1, Self::B => 2 });\n    }\n",
    );
    let case = [
        file("src/lib.rs", LIB, LIB, LIB),
        file("src/a.rs", &base, &text("    C,\n", ""), &using),
    ];
    assert_found("Self", &case, Some(("src/a.rs", ONE)));
}

const PRINT: &str = "println!(\"{}\", match e ARMS);";

#[test]
fn a_macro_the_merge_defines_or_imports_is_silent() {
    let rules = "macro_rules! println { ($($t:tt)*) => {} }\n";
    let print = body(PRINT);
    silent("in the file", &using(&format!("{rules}{print}")));
    let mut other = using(&print);
    other.push(file("src/m.rs", rules, rules, rules));
    silent("in another file", &other);
    let mut gone = using(&print);
    gone.push(file("src/m.rs", rules, rules, ""));
    silent("no longer in the merge", &gone);
    for import in [
        "use crate::m::println;",
        "use other::println;",
        "use other::{x, log as println};",
        "use std::eprintln as println;",
    ] {
        silent(import, &using(&format!("{import}\n{print}")));
        silent(import, &using(&body(&format!("{import} {PRINT}"))));
    }
    // One of another name changes nothing.
    let my = "macro_rules! my { () => {} }\nuse other::log;\n";
    found("another name", &using(&format!("{my}{print}")));
}

#[test]
fn other_macros_are_silent() {
    for text in [
        "my!(match e ARMS);",
        "let _ = matches!(match e ARMS, 1);",
        "log::info!(\"{}\", match e ARMS);",
        "log::println!(\"{}\", match e ARMS);",
        "println!(\"{}\", my!(match e ARMS));",
        "println!(\"{}\", my! { match e ARMS });",
        "println!(\"{}\", default!(match e ARMS));",
        "println!(\"{}\", log::format!(\"{}\", match e ARMS));",
    ] {
        silent(text, &using(&body(text)));
    }
    let rules = "macro_rules! my { ($e:expr) => { println!(\"{}\", match $e { E::A => 1, E::B => 2 }) } }\n";
    silent("a macro_rules! body", &using(rules));
}

#[test]
fn unclear_matches_are_silent() {
    for text in [
        "println!(\"{}\", match e { E::A => 1, _ => 2 });",
        "println!(\"{}\", match e { E::A => 1, x => 2 });",
        "println!(\"{}\", match e { E::A => 1, E::B => 2, _ => 3 });",
        "println!(\"{}\", match e { E::A => 1, E::B => 2, #[cfg(unix)] E::C => 3 });",
        "println!(\"{}\", { use crate::f::E; match e ARMS });",
        "println!(\"{}\", { enum E { A, B } match E::A ARMS });",
        "println!(\"{}\", { my!(); match e ARMS });",
        "println!(\"{}\", { let x = 1; m::my! { x } match e ARMS });",
        "println!(\"{}\", { extern crate x as E; match e ARMS });",
        "println!(\"{}\", match e { E::A if x => 1, E::B => 2 });",
        "println!(\"match e ARMS\");",
        "println!(\"{}\", 1 /* match e ARMS */);",
    ] {
        silent(text, &using(&body(text)));
    }
    let other = "pub enum F { A, B }\npub fn u(e: F) { println!(\"{}\", match e { F::A => 1, F::B => 2 }); }\n";
    silent("another enum", &using(other));
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let head = format!("{USE}\npub fn keep() {{}}\n");
    let with = format!("{USE}{}\npub fn keep() {{}}\n", body(PRINT));
    let with_other = format!("{head}\npub fn other() {{}}\n");
    let of = |a: [&str; 3], b: [&str; 3]| {
        vec![
            file("src/lib.rs", LIB, LIB, LIB),
            file("src/a.rs", a[0], a[1], a[2]),
            file("src/b.rs", b[0], b[1], b[2]),
        ]
    };
    for (name, case) in [
        (
            "one side did both",
            of([ENUM, GROWN, ENUM], [&head, &with, &with_other]),
        ),
        (
            "both added the match",
            of([ENUM, GROWN, ENUM], [&head, &with, &with]),
        ),
        (
            "broken in base",
            of(
                [GROWN, "pub enum E { A, B, C, D }\n", GROWN],
                [&with, &with, &with],
            ),
        ),
        (
            "the match is in base",
            of([ENUM, GROWN, ENUM], [&with, &with, &with]),
        ),
        (
            "only the variant",
            of([ENUM, GROWN, ENUM], [&head, &head, &with_other]),
        ),
        (
            "only the match",
            of([ENUM, ENUM, ENUM], [&head, &head, &with]),
        ),
    ] {
        silent(name, &case);
    }
    // The other side covers the new variant in the merged text.
    let case = using(&body(PRINT));
    let mut merged: Vec<String> = case.iter().map(|f| merged("resolved", f)).collect();
    merged[2] = merged[2].replace("E::B => 2", "E::B => 2, E::C => 3");
    assert_found_in("resolved", &case, &merged, None);
}

#[test]
fn broken_and_deep_arguments_are_silent() {
    for text in [
        "println!(match);",
        "println!(match e);",
        "println!(match {});",
        "println!(match ARMS);",
        "println!(match { e } ARMS);",
        "println!(match e { E::A => , E::B });",
        "println!(match match match E::A {} {});",
        "println!(! {} match ! () :: ! []);",
    ] {
        silent(text, &using(&body(text)));
    }
    // The inner matches past the limit aren't parsed; the outer ones cover all.
    let deep = |n: usize| {
        let open = "match e { E::A => 1, E::C => 3, E::B => ".repeat(n);
        body(&format!("println!(\"{{}}\", {open}match e ARMS{});", "}".repeat(n)))
    };
    found("eight around", &using(&deep(8)));
    silent("forty around", &using(&deep(40)));
}
