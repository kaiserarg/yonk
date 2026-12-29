//! A Rust trait whose generic parameters one side changes, and an `impl`, a
//! bound or another path with the old number of arguments that the other side
//! adds (bead yonk-1lp83.354).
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

const ONE: &str = "pub trait T<A> {}\n";
const TWO: &str = "pub trait T<A, B> {}\n";
const IMPL: &str = "pub struct S;\nimpl crate::a::T<u32> for S {}\n";
const BOUND: &str = "pub fn g<X: crate::a::T<u32>>(_x: X) {}\n";
const PATH: &str = "crate::a::T<u32>";
const SECOND: &str = "gave `T` a second type parameter";

/// The trait with one more parameter, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![changed(ONE, TWO), new("src/b.rs", text)]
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

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, change: &str, added: &str) {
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
            symbol: "T".into(),
            side: Some(side),
            message: format!("{s} {change}, but {o} added `{added}`"),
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

/// The bead's crate, whose `src/b.rs` gets `added`.
fn bead(added: &str) -> Vec<File> {
    const Z: &str = "pub fn z() {}\n";
    vec![
        file("src/b.rs", Z, Z, &format!("{Z}{added}")),
        same("src/lib.rs", "pub mod a;\npub mod b;\n"),
        changed(
            "pub trait T<A> { fn f(&self, a: A) {} }\n",
            "pub trait T<A, B> { fn f(&self, a: A, b: B) {} }\n",
        ),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    for (name, added) in [("rust-trait-generic", IMPL), ("rust-bound-generic", BOUND)] {
        let files = bead(added);
        assert_found(name, &files, "src/b.rs", SECOND, PATH);
        assert_eq!(
            findings(&files, MergeSide::Theirs)[0].message,
            "theirs gave `T` a second type parameter, but ours added `crate::a::T<u32>`"
        );
    }
}

#[test]
fn every_way_to_write_the_trait_is_reported() {
    for (name, text, added) in [
        ("import", "use crate::a::T;\n\nimpl T<u32> for S {}\n", "T<u32>"),
        ("module", "use crate::a;\n\nimpl a::T<u32> for S {}\n", "a::T<u32>"),
        ("alias", "use crate::a::T as U;\n\nimpl U<u32> for S {}\n", "U<u32>"),
        ("super", "impl super::a::T<u32> for S {}\n", "super::a::T<u32>"),
        ("where", "fn g<X>(x: X)\nwhere\n    X: crate::a::T<u32>,\n{\n}\n", PATH),
        ("second bound", "fn g<X: Clone + crate::a::T<u32>>(x: X) {}\n", PATH),
        ("impl argument", "fn g(x: impl crate::a::T<u32>) {}\n", PATH),
        ("dyn", "fn g(x: &dyn crate::a::T<u32>) {}\n", PATH),
        ("supertrait", "trait V: crate::a::T<u32> {}\n", PATH),
        ("qualified", "fn g() {\n    <S as crate::a::T<u32>>::f();\n}\n", PATH),
    ] {
        assert_found(name, &used(text), "src/b.rs", SECOND, added);
    }
}

#[test]
fn a_use_in_the_traits_own_file_is_reported() {
    let rest = "\nfn pad() {\n    one();\n    two();\n}\n";
    let base = format!("{ONE}{rest}");
    let using = format!("{base}\nimpl T<u32> for u8 {{}}\n");
    let a = file("src/a.rs", &base, &format!("{TWO}{rest}"), &using);
    assert_found("own file", &[a], "src/a.rs", SECOND, "T<u32>");
}

#[test]
fn every_change_of_the_parameters_is_reported() {
    let default = "pub trait T<A, B = u8> {}\n";
    for (name, old, new_trait, args, change) in [
        ("default removed", default, TWO, "u32", "changed the type parameters of `T`"),
        ("removed", TWO, ONE, "u32, u8", "changed `T` from 2 type parameters to 1"),
        (
            "constant",
            ONE,
            "pub trait T<A, const N: usize> {}\n",
            "u32",
            "gave `T` a second generic parameter",
        ),
    ] {
        let added = format!("crate::a::T<{args}>");
        for text in [IMPL, BOUND].map(|t| t.replace(PATH, &added)) {
            let files = [changed(old, new_trait), new("src/b.rs", &text)];
            assert_found(name, &files, "src/b.rs", change, &added);
        }
    }
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn a_parameter_with_a_default_is_not_reported() {
    let files = |text| {
        let a = changed(ONE, "pub trait T<A, B = u32> {}\n");
        vec![a, new("src/b.rs", text)]
    };
    no_finding(vec![("impl", files(IMPL)), ("bound", files(BOUND))]);
}

#[test]
fn an_associated_type_is_no_parameter() {
    let bound = |args: &str| new("src/b.rs", &BOUND.replace("u32", args));
    no_finding(vec![
        (
            // Counted as an argument, it would no longer fit.
            "only the associated type",
            vec![
                changed(
                    "pub trait T<A = u8> { type Out; }\n",
                    "pub trait T { type Out; }\n",
                ),
                bound("Out = u32"),
            ],
        ),
        (
            "next to an argument",
            vec![
                changed(
                    "pub trait T<A> { type Out; }\n",
                    "pub trait T<A, B = u8> { type Out; }\n",
                ),
                bound("u32, Out = u8"),
            ],
        ),
    ]);
}

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let never = IMPL.replace("u32", "u32, u8, u8");
    no_finding(vec![
        (
            "the changing side is broken",
            [used(IMPL), vec![file("src/c.rs", "", BOUND, "")]].concat(),
        ),
        ("used in base", vec![changed(ONE, TWO), same("src/b.rs", IMPL)]),
        ("never fitted", used(&never)),
        ("fits the new trait", used(&IMPL.replace("u32", "u32, u8"))),
        (
            "all on one side",
            vec![changed(ONE, TWO), file("src/b.rs", "", IMPL, "")],
        ),
        ("only the trait", vec![changed(ONE, TWO)]),
        ("only the use", vec![same("src/a.rs", ONE), new("src/b.rs", IMPL)]),
    ]);
}

// ---------------------------------------------------------------- Unclear

#[test]
fn an_unclear_trait_is_not_reported() {
    let under = |line: &str| {
        let a = changed(&format!("{line}\n{ONE}"), &format!("{line}\n{TWO}"));
        vec![a, new("src/b.rs", IMPL)]
    };
    let twice = format!("mod old {{\n    pub trait T<A> {{}}\n}}\n{ONE}");
    let associated = "impl Iterator for Q {\n    type T = u32;\n}\n";
    no_finding(vec![
        ("cfg", under("#[cfg(unix)]")),
        ("unknown attribute", under("#[async_trait]")),
        (
            "two definitions",
            vec![changed(&twice, &twice.replace(ONE, TWO)), new("src/b.rs", IMPL)],
        ),
        (
            "an associated type of that name",
            [used(IMPL), vec![same("src/c.rs", associated)]].concat(),
        ),
        (
            "a struct that became a trait",
            vec![changed("pub struct T<A>(A);\n", TWO), new("src/b.rs", IMPL)],
        ),
    ]);
    assert_found("doc", &under("#[doc(hidden)]"), "src/b.rs", SECOND, PATH);
}

#[test]
fn another_trait_of_that_name_is_not_reported() {
    no_finding(vec![
        ("glob", used("use crate::a::*;\n\nimpl T<u32> for S {}\n")),
        ("other crate", used("use other::T;\n\nimpl T<u32> for S {}\n")),
        ("other module", used("impl crate::c::T<u32> for S {}\n")),
        ("no import", used("impl T<u32> for S {}\n")),
        (
            "type parameter",
            used("use crate::a::T;\n\nimpl T<u32> for S {}\n\nfn g<T>(t: T) {}\n"),
        ),
    ]);
}

#[test]
fn a_first_lifetime_of_a_trait_is_not_reported() {
    // A bare struct in a field would lack the lifetime.
    let files = |field: &str| {
        let text = format!("pub struct Q {{\n    pub t: {field},\n}}\n");
        let a = changed("pub trait T {}\n", "pub trait T<'a> {}\n");
        vec![a, new("src/b.rs", &text)]
    };
    no_finding(vec![
        ("dyn", files("Box<dyn crate::a::T>")),
        ("bare", files("crate::a::T")),
    ]);
}
