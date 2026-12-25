//! A Rust enum with one variant that one side gives a second, and a `let` or
//! parameter the other side writes with the pattern `E::A(x)`, which Rust
//! allows only while `A` is the one variant (`E0005`, bead yonk-1lp83.203).
//! `check_exhaustive_rust.rs` has the `match` form.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// variant and on the side that adds the pattern.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    variant: String,
    using: String,
}

const LIB: &str = "pub mod a;\npub mod b;\n";
const ENUM: &str = "pub enum E { A(i32) }\n";
const GROWN: &str = "pub enum E { A(i32), B }\n";
const USE: &str = "use crate::a::E;\n";
const LET: &str = "pub fn u(e: E) -> i32 { let E::A(x) = e; x }\n";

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
                let message = format!("`E` gained variant `B` in {added}, but {uses} cover it");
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

const ONE_LET: &str = "1 `let` pattern from {} doesn't";
const ONE_PARAM: &str = "1 parameter pattern from {} doesn't";

fn found(name: &str, files: &[File], uses: &str) {
    assert_found(name, files, Some(("src/b.rs", uses)));
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, None);
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let added = "pub fn u(e: crate::a::E) -> i32 { let crate::a::E::A(x) = e; x }\n";
    let case = files(ENUM, GROWN, "", added);
    found("rs-non-exhaustive-let", &case, ONE_LET);
}

#[test]
fn every_readable_pattern_is_reported() {
    for (name, added, uses) in [
        ("a let", LET, ONE_LET),
        (
            "a function parameter",
            "pub fn u(E::A(x): E) -> i32 { x }\n",
            ONE_PARAM,
        ),
        (
            "a method parameter",
            "pub struct S;\nimpl S { pub fn u(&self, E::A(x): E) -> i32 { x } }\n",
            ONE_PARAM,
        ),
        (
            "a closure parameter",
            "pub fn u(e: E) -> i32 { let f = |E::A(x): E| x; f(e) }\n",
            ONE_PARAM,
        ),
        (
            "a reference",
            "pub fn u(e: &E) -> i32 { let &E::A(ref x) = e; *x }\n",
            ONE_LET,
        ),
        (
            "a binding",
            "pub fn u(e: E) -> E { let y @ E::A(_) = e; y }\n",
            ONE_LET,
        ),
        (
            "mut, and parentheses",
            "pub fn u(e: E) -> i32 { let (E::A(mut x)) = e; x += 1; x }\n",
            ONE_LET,
        ),
        (
            "the rest",
            "pub fn u(e: E) { let E::A(..) = e; }\n",
            ONE_LET,
        ),
        (
            "two lets",
            "pub fn u(e: E, f: E) -> i32 { let E::A(x) = e; let E::A(y) = f; x + y }\n",
            "2 `let` patterns from {} don't",
        ),
        (
            "two parameters",
            "pub fn u(E::A(x): E, E::A(y): E) -> i32 { x + y }\n",
            "2 parameter patterns from {} don't",
        ),
        (
            "a let and a match",
            "pub fn u(e: E, f: E) -> i32 { let E::A(x) = e; match f { E::A(y) => x + y } }\n",
            "1 match and 1 `let` pattern from {} don't",
        ),
        (
            "bare after a glob",
            "pub fn u(e: E) -> i32 { use crate::a::E::*; let A(x) = e; x }\n",
            ONE_LET,
        ),
    ] {
        found(name, &using(added), uses);
    }
    for (name, base, grown, added) in [
        (
            "a struct variant",
            "pub enum E { A { x: i32, y: i32 } }\n",
            "pub enum E { A { x: i32, y: i32 }, B }\n",
            "pub fn u(e: E) -> i32 { let E::A { x, .. } = e; x }\n",
        ),
        (
            "renamed fields",
            "pub enum E { A { x: i32, y: i32 } }\n",
            "pub enum E { A { x: i32, y: i32 }, B }\n",
            "pub fn u(e: E) -> i32 { let E::A { x: z, y: _ } = e; z }\n",
        ),
        (
            "a unit variant",
            "pub enum E { A }\n",
            "pub enum E { A, B }\n",
            "pub fn u(e: E) { let E::A = e; }\n",
        ),
    ] {
        found(name, &files(base, grown, USE, added), ONE_LET);
    }
}

#[test]
fn self_in_an_impl_is_reported() {
    let text = |variants: &str, body: &str| {
        format!(
            "pub enum E {{\n    A(i32),\n{variants}}}\n\npub fn keep() {{}}\n\n\
             impl E {{\n    pub fn one(&self) {{}}\n{body}}}\n"
        )
    };
    let base = text("", "");
    let using = text(
        "",
        "    pub fn u(self) -> i32 { let Self::A(x) = self; x }\n",
    );
    let case = [
        file("src/lib.rs", LIB, LIB, LIB),
        file("src/a.rs", &base, &text("    B,\n", ""), &using),
    ];
    assert_found("Self", &case, Some(("src/a.rs", ONE_LET)));
}

#[test]
fn what_may_fail_to_match_is_silent() {
    no_finding(vec![
        (
            "let else",
            using("pub fn u(e: E) -> i32 { let E::A(x) = e else { return 0 }; x }\n"),
        ),
        (
            "if let",
            using("pub fn u(e: E) -> i32 { if let E::A(x) = e { x } else { 0 } }\n"),
        ),
        (
            "while let",
            using("pub fn u(e: &E) { while let E::A(_) = e { return; } }\n"),
        ),
    ]);
}

#[test]
fn an_enum_that_had_more_variants_is_silent() {
    let base = "pub enum E { A(i32), Z(i32) }\n";
    let grown = "pub enum E { A(i32), Z(i32), B }\n";
    no_finding(vec![
        (
            "an or-pattern on both",
            files(
                base,
                grown,
                USE,
                "pub fn u(e: E) -> i32 { let (E::A(x) | E::Z(x)) = e; x }\n",
            ),
        ),
        ("one of two", files(base, grown, USE, LET)),
    ]);
    // `A` is also the one variant of another enum that grew.
    let both = |e: &str, f: &str| format!("pub enum E {{ A(i32), Z{e} }}\npub enum F {{ A{f} }}\n");
    let case = files(&both("", ""), &both(", B", ", G"), USE, LET);
    no_finding(vec![("another enum with one variant", case)]);
}

#[test]
fn unclear_variants_and_patterns_are_silent() {
    let grown = |variant: &str| files(ENUM, &format!("pub enum E {{ A(i32), {variant} }}\n"), USE, LET);
    no_finding(vec![
        ("a variant under cfg", grown("#[cfg(unix)] B")),
        (
            "an uninhabited variant",
            grown("B(std::convert::Infallible)"),
        ),
        (
            "a let under cfg",
            using("pub fn u(e: E) { #[cfg(unix)] let E::A(_x) = e; }\n"),
        ),
        (
            "a parameter under cfg",
            using("pub fn u(#[cfg(unix)] E::A(_x): E) {}\n"),
        ),
        (
            "another enum",
            using("pub enum F { A(i32) }\npub fn u(e: F) -> i32 { let F::A(x) = e; x }\n"),
        ),
        (
            "a tuple struct",
            using("pub struct A(i32);\npub fn u(e: A) -> i32 { let A(x) = e; x }\n"),
        ),
        (
            "a tuple struct beside a glob",
            using("pub struct A(i32);\npub fn u(e: A) -> i32 { use crate::a::E::*; let A(x) = e; x }\n"),
        ),
        (
            "a literal",
            using("pub fn u(e: E) { let E::A(0) = e; }\n"),
        ),
        (
            "a constant",
            using("pub fn u(e: E) { let E::A(MAX) = e; }\nconst MAX: i32 = 1;\n"),
        ),
        (
            "a range",
            using("pub fn u(e: E) { let E::A(0..=9) = e; }\n"),
        ),
        (
            "a tuple",
            using("pub fn u(t: (E, i32)) -> i32 { let (E::A(x), _) = t; x }\n"),
        ),
        (
            "a wrapper",
            using("pub fn u(t: Option<E>) { let Some(E::A(_x)) = t; }\n"),
        ),
    ]);
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let head = format!("{USE}\npub fn keep() {{}}\n");
    let with_let = format!("{USE}{LET}\npub fn keep() {{}}\n");
    let with_other = format!("{head}\npub fn other() {{}}\n");
    let of = |a: [&str; 3], b: [&str; 3]| {
        vec![
            file("src/lib.rs", LIB, LIB, LIB),
            file("src/a.rs", a[0], a[1], a[2]),
            file("src/b.rs", b[0], b[1], b[2]),
        ]
    };
    no_finding(vec![
        (
            "one side did both",
            of([ENUM, GROWN, ENUM], [&head, &with_let, &with_other]),
        ),
        (
            "broken in base",
            of(
                [GROWN, "pub enum E { A(i32), B, C }\n", GROWN],
                [&with_let, &with_let, &with_let],
            ),
        ),
        (
            "the let is in base",
            of([ENUM, GROWN, ENUM], [&with_let, &with_let, &with_let]),
        ),
        (
            "only the variant",
            of([ENUM, GROWN, ENUM], [&head, &head, &with_other]),
        ),
        (
            "only the let",
            of([ENUM, ENUM, ENUM], [&head, &head, &with_let]),
        ),
    ]);
}

#[test]
fn a_resolved_merge_is_silent() {
    let case = using(LET);
    let mut merged: Vec<String> = case.iter().map(|f| merged("resolved", f)).collect();
    merged[2] =
        format!("{USE}pub fn u(e: E) -> i32 {{ match e {{ E::A(x) => x, E::B => 0 }} }}\n");
    assert_found_in("resolved", &case, &merged, None);
}
