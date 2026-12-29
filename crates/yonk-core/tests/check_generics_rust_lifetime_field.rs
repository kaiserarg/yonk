//! A Rust type that one side gives its first lifetime parameter, and a field of
//! the bare type (`s: crate::a::S`) that the other side adds (bead
//! yonk-1lp83.304).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// type, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changing: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, changing: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, using);
    assert_eq!(merged, merge(using, changing), "{path}");
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file the using side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

/// `src/a.rs`, which the changing side turns from `old` into `new`.
fn changed(old: &str, new: &str) -> File {
    file("src/a.rs", old, new, old)
}

const PLAIN: &str = "pub struct S { pub n: String }\n";
const LIFETIME: &str = "pub struct S<'a> { pub n: &'a str }\n";
const GAVE: &str = "gave `S` a lifetime parameter";

/// The bead's type, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![changed(PLAIN, LIFETIME), new("src/b.rs", text)]
}

/// No finding for each `text`.
fn none_used(texts: &[&str]) {
    no_finding(texts.iter().map(|t| (*t, used(t))).collect());
}

/// Every finding, of any kind, when `side` changes the type.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changing, &f.using),
                MergeSide::Theirs => (&f.using, &f.changing),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect();
    check_merge(&versions)
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files {
        for src in [&f.base, &f.changing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, for `added` on `line` of `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, line: usize, change: &str, added: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: "S".into(),
            side: Some(side),
            message: format!(
                "{s} {change}, but {o} added `{added}` without a lifetime in a field (line {line})"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_case_is_reported() {
    let lib = same("src/lib.rs", "pub mod a;\npub mod u;\n");
    let files = [
        lib.clone(),
        changed(PLAIN, LIFETIME),
        file(
            "src/u.rs",
            "pub fn z() {}\n",
            "pub fn z() {}\n",
            "pub struct Q { pub s: crate::a::S }\n",
        ),
    ];
    assert_found("bead", &files, "src/u.rs", 1, GAVE, "crate::a::S");
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours gave `S` a lifetime parameter, but theirs added `crate::a::S` \
         without a lifetime in a field (line 1)"
    );

    // The line is the merged file's, not the one of the side that added it.
    let base = "pub fn a() {}\n\npub fn b() {}\n\npub fn z() {}\n";
    let files = [
        lib,
        changed(PLAIN, LIFETIME),
        file(
            "src/u.rs",
            base,
            &format!("//! One.\n//! Two.\n\n{base}"),
            &format!("{base}\npub struct Q {{\n    pub n: u8,\n    pub s: crate::a::S,\n}}\n"),
        ),
    ];
    assert_found("further down", &files, "src/u.rs", 12, GAVE, "crate::a::S");
}

#[test]
fn every_kind_of_field_is_read() {
    for text in [
        "pub struct Q(crate::a::S);\n",
        "pub struct Q(pub crate::a::S);\n",
        "pub struct Q(u8, #[serde(skip)] pub(crate) crate::a::S);\n",
        "pub struct Q(#[cfg(unix)] u8, pub crate::a::S);\n",
        "pub enum Q { A, B(crate::a::S) }\n",
        "pub enum Q { A, B { s: crate::a::S } }\n",
        "pub union Q { s: crate::a::S }\n",
        "#[derive(Debug)] pub struct Q { #[serde(skip)] s: crate::a::S }\n",
        "pub fn f() { struct Q { s: crate::a::S } }\n",
        "pub mod m { pub struct Q { s: crate::a::S } }\n",
    ] {
        assert_found(text, &used(text), "src/b.rs", 1, GAVE, "crate::a::S");
    }
}

#[test]
fn a_type_inside_a_fields_type_is_found() {
    for ty in [
        "Vec<S>",
        "Option<Box<S>>",
        "std::collections::HashMap<u8, S>",
        "&'static S",
        "*const S",
        "[S; 2]",
        "&'static [S]",
        "(u8, S)",
    ] {
        let text = format!("use crate::a::S;\n\npub struct Q {{\n    s: {ty},\n}}\n");
        assert_found(ty, &used(&text), "src/b.rs", 4, GAVE, "S");
    }
}

#[test]
fn every_clear_path_is_followed() {
    for (import, path) in [
        ("use crate::a::S;", "S"),
        ("use crate::a::S as T;", "T"),
        ("use crate::a::{S};", "S"),
        ("use crate::a;", "a::S"),
        ("", "super::a::S"),
        ("", "crate :: a :: S"),
    ] {
        let text = format!("{import}\npub struct Q {{ s: {path} }}\n");
        assert_found(path, &used(&text), "src/b.rs", 2, GAVE, path);
    }
    let same_file = file(
        "src/a.rs",
        "pub struct S { pub n: String }\n\npub fn a() {}\n\npub fn b() {}\n",
        "pub struct S<'a> { pub n: &'a str }\n\npub fn a() {}\n\npub fn b() {}\n",
        "pub struct S { pub n: String }\n\npub fn a() {}\n\npub fn b() {}\n\npub struct Q(S);\n",
    );
    assert_found("same file", &[same_file], "src/a.rs", 7, GAVE, "S");
}

#[test]
fn every_type_that_got_a_lifetime_counts() {
    let field = new("src/b.rs", "pub struct Q { s: crate::a::S }\n");
    let two = "changed `S` from 0 generic parameters to 2";
    for (old, now, change) in [
        (
            "pub enum S { A(String) }\n",
            "pub enum S<'a> { A(&'a str) }\n",
            GAVE,
        ),
        (
            PLAIN,
            "pub struct S<'a, 'b> { pub n: &'a str, pub m: &'b str }\n",
            two,
        ),
        (
            PLAIN,
            "pub struct S<'a, T> { pub n: &'a str, pub t: T }\n",
            two,
        ),
        (
            "pub struct S<T = u8> { pub t: T }\n",
            "pub struct S<'a, T = u8> { pub t: &'a T }\n",
            GAVE,
        ),
    ] {
        let files = [changed(old, now), field.clone()];
        assert_found(now, &files, "src/b.rs", 1, change, "crate::a::S");
    }
}

// ---------------------------------------------------------------- Not a break

#[test]
fn a_bare_name_outside_a_fields_own_type_is_not_reported() {
    none_used(&[
        "pub fn z(s: crate::a::S) {}\n",
        "pub fn z(s: &crate::a::S, v: Vec<crate::a::S>) {}\n",
        "pub fn z(n: &str) -> crate::a::S { todo!() }\n",
        "pub fn z() { let s: crate::a::S = todo!(); }\n",
        // Broken too (`E0726`), but not a field: a known miss.
        "use crate::a::S;\n\nimpl S {}\n",
        "use crate::a::S;\n\npub fn z() { let _ = S { n: Default::default() }; }\n",
        "pub struct Q { f: fn(crate::a::S) }\n",
        "pub struct Q { f: Box<dyn Fn(crate::a::S)> }\n",
        "use crate::a::S;\n\npub struct Q { f: [u8; size_of::<S>()] }\n",
    ]);
}

#[test]
fn a_written_lifetime_is_fine() {
    // The using side's `S` takes no lifetime yet, but only the merge counts.
    none_used(&[
        "pub struct Q { s: crate::a::S<'static> }\n",
        "pub struct Q<'a>(Vec<crate::a::S<'a>>);\n",
        "pub fn z(s: crate::a::S<'_>) {}\n",
    ]);
}

#[test]
fn a_name_that_may_mean_another_type_is_not_reported() {
    none_used(&[
        "use other::S;\n\npub struct Q { s: S }\n",
        "use crate::a::*;\n\npub struct Q { s: S }\n",
        "pub struct Q { s: S }\n",
        "pub struct Q<S> { s: S }\n",
        "pub trait T { type S; }\n\npub struct Q<X: T> { s: X::S }\n",
        "pub struct Q { s: other::a::S }\n",
    ]);
    let field = new("src/b.rs", "pub struct Q { s: crate::a::S }\n");
    let second = same("src/c.rs", "pub struct S;\n");
    let alias = same("src/c.rs", "pub type S = u8;\n");
    // The merge's files must hold the second type for the check to see it.
    no_finding(vec![
        (
            "a second type",
            vec![changed(PLAIN, LIFETIME), field.clone(), second],
        ),
        ("an alias", vec![changed(PLAIN, LIFETIME), field, alias]),
    ]);
}

#[test]
fn what_may_not_be_there_is_not_reported() {
    none_used(&[
        "#[cfg(unix)]\npub struct Q { s: crate::a::S }\n",
        "#[rewrite]\npub struct Q { s: crate::a::S }\n",
        "pub struct Q { #[cfg(unix)] s: crate::a::S }\n",
        "pub struct Q { #[cfg(unix)] pub s: crate::a::S }\n",
        "pub struct Q(#[cfg(unix)] crate::a::S);\n",
        "pub struct Q(#[cfg(unix)] pub crate::a::S);\n",
        "pub struct Q(#[cfg(unix)] pub /* why */ crate::a::S);\n",
        "pub enum Q { A, #[cfg(unix)] B(crate::a::S) }\n",
        "pub enum Q { A, #[cfg(unix)] B { s: crate::a::S } }\n",
        "#[cfg(unix)]\npub mod m { pub struct Q { s: crate::a::S } }\n",
    ]);
    let field = new("src/b.rs", "pub struct Q { s: crate::a::S }\n");
    let gated = |s: &str| format!("#[cfg(unix)]\n{s}");
    no_finding(vec![
        (
            "a type under cfg",
            vec![changed(&gated(PLAIN), &gated(LIFETIME)), field.clone()],
        ),
        (
            "a moved module",
            vec![
                changed(PLAIN, LIFETIME),
                field,
                same("src/lib.rs", "#[path = \"x.rs\"]\npub mod a;\npub mod b;\n"),
            ],
        ),
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let text = "pub struct Q { s: crate::a::S }\n";
    let field = new("src/b.rs", text);
    let both = file("src/a.rs", PLAIN, LIFETIME, LIFETIME);
    no_finding(vec![
        (
            "already broken by an old field",
            [used(text), vec![same("src/c.rs", text)]].concat(),
        ),
        (
            "already broken by a field the changing side added",
            [used(text), vec![file("src/c.rs", "", text, "")]].concat(),
        ),
        (
            "all on one side",
            vec![changed(PLAIN, LIFETIME), file("src/b.rs", "", text, "")],
        ),
        ("both sides changed it", vec![both, field.clone()]),
        ("only the use", vec![same("src/a.rs", PLAIN), field.clone()]),
        (
            "a type parameter",
            vec![changed(PLAIN, "pub struct S<T> { pub n: T }\n"), field],
        ),
    ]);
}

#[test]
fn an_old_field_the_changing_side_fixed_hides_nothing() {
    let old = "pub struct P { s: crate::a::S }\n";
    let fixed = "pub struct P { s: crate::a::S<'static> }\n";
    let files = [
        used("pub struct Q { s: crate::a::S }\n"),
        vec![file("src/c.rs", old, fixed, old)],
    ]
    .concat();
    assert_found("fixed", &files, "src/b.rs", 1, GAVE, "crate::a::S");
}

#[test]
fn an_unclear_field_on_the_changing_side_hides_nothing() {
    let gated = "pub struct P { #[cfg(any())] s: crate::a::S }\n";
    let files = [
        used("pub struct Q { s: crate::a::S }\n"),
        vec![same("src/c.rs", gated)],
    ]
    .concat();
    assert_found("gated", &files, "src/b.rs", 1, GAVE, "crate::a::S");
}
