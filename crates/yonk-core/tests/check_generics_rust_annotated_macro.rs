//! A Rust type whose generic parameters one side changes, and a use after the
//! `:` of a `let` or a closure parameter in the arguments of a standard macro
//! (`vec![{ let s: S<i32> = f(); s }]`) that the other side adds (bead
//! yonk-1lp83.262).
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

const ONE: &str = "pub struct S<T>(pub T);\n";
const TWO: &str = "pub struct S<T, U>(pub T, pub U);\n";
const SECOND: &str = "gave `S` a second type parameter";

/// The bead's type, and `text` in a new `src/b.rs`.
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
            symbol: "S".into(),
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

/// A function in `src/b.rs` that runs `body`, with `S` imported.
fn body(body: &str) -> String {
    format!("use crate::a::S;\n\npub fn b() {{\n    {body}\n}}\n")
}

/// The bead's type, and a new `src/b.rs` that runs `code`.
fn runs(code: &str) -> Vec<File> {
    used(&body(code))
}

/// No finding for any of the `bodies`.
fn silent(bodies: &[&str]) {
    no_finding(bodies.iter().map(|b| (*b, runs(b))).collect());
}

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_case_is_reported_once() {
    const Z: &str = "pub fn z() -> u32 {\n    0\n}\n";
    let f = "pub fn f() -> usize {\n    let v: Vec<u32> = vec![{ let s: crate::a::S<u32> = crate::a::S(1); s.0 }];\n    v.len()\n}\n";
    let files = [
        same("src/main.rs", "mod a;\nmod b;\nfn main() {\n    b::z();\n}\n"),
        changed(ONE, TWO),
        file("src/b.rs", Z, Z, &format!("{Z}{f}")),
    ];
    assert_found("bead", &files, "src/b.rs", SECOND, "crate::a::S<u32>");
}

#[test]
fn an_annotated_type_is_reported() {
    for code in [
        "vec![{ let s: S<i32> = f(); s }];",
        "vec![{ let mut s: S<i32> = f(); s }];",
        "vec![{ let _: S<i32> = f(); 1 }];",
        "vec![{ let s: S<i32>; s = f(); s }];",
        "vec![{ let s: &S<i32> = f(); s }];",
        "vec![{ let s: Vec<S<i32>> = f(); s }];",
        "vec![{ let s: (S<i32>, u8) = f(); s }];",
        "vec![{ let s: [S<i32>; 2] = f(); s }];",
        "vec![{ let (a, b): (S<i32>, u8) = f(); a }];",
        "vec![{ let a: u8 = 1; let s: S<i32> = f(); s }];",
        "dbg!(g(|s: S<i32>| 1));",
        "dbg!(g(|mut s: S<i32>| 1));",
        "dbg!(g(|_: S<i32>| 1));",
        "dbg!(g(|(a, b): (S<i32>, u8)| 1));",
        "dbg!(g(|a: u8, s: S<i32>| 1));",
        "println!(\"{}\", { let s: S<i32> = f(); s.0 });",
        "assert!({ let s: S<i32> = f(); s.ok() });",
    ] {
        assert_found(code, &runs(code), "src/b.rs", SECOND, "S<i32>");
    }
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn a_field_or_a_binding_is_not_reported() {
    silent(&[
        // One argument each: a type here would fit the old parameters only.
        "dbg!(P { a: S < b && c > d });",
        "dbg!(P { a: S::<i32>(1) });",
        "dbg!(P { a: x | y, b: S < b && c > d });",
        "dbg!(match p { P { a: S } if b < c && d > e => 1, _ => 0 });",
        "dbg!(match p { P { a: S } | P { b: S } if S < c && d > e => 1, _ => 0 });",
        "dbg!({ let P { a: S } = p; S < b && c > d });",
        "dbg!(g(|P { a: S }| S < b && c > d));",
    ]);
}

#[test]
fn a_value_after_the_type_is_not_reported() {
    silent(&[
        "dbg!({ let x: u8 = S < b && c > d; x });",
        "dbg!({ let x: u8; S < b && c > d });",
        "dbg!(g(|x: u8| S < b && c > d));",
        "dbg!({ let x: [u8; S < b && c > d] = f(); x });",
    ]);
}

#[test]
fn a_macro_that_is_not_the_standard_one_is_not_reported() {
    let rule = "macro_rules! vec {\n    ($($t:tt)*) => {};\n}\n";
    let code = body("vec![{ let s: S<i32> = f(); s }];");
    no_finding(vec![
        ("here", used(&format!("{rule}{code}"))),
        (
            "another file",
            [used(&code), vec![same("src/lib.rs", rule)]].concat(),
        ),
        ("imported", used(&format!("use x::vec;\n{code}"))),
    ]);
    silent(&[
        "x::vec![{ let s: S<i32> = f(); s }];",
        "other!({ let s: S<i32> = f(); s });",
        "vec![other!({ let s: S<i32> = f(); s })];",
    ]);
}

#[test]
fn a_parameter_with_a_default_is_not_reported() {
    let default = changed(ONE, "pub struct S<T, U = u8>(pub T, pub U);\n");
    let b = new("src/b.rs", &body("vec![{ let s: S<i32> = f(); s }];"));
    no_finding(vec![("default", vec![default, b])]);
}

#[test]
fn an_unclear_or_malformed_use_is_not_reported() {
    silent(&[
        "vec![{ let s: S<i32>=f(); s }];",
        "vec![{ let s: S<i32> }];",
        "vec![g(|s: S<i32>)];",
        "vec![:];",
        "vec![x: <];",
        "vec![let: S<i32>;];",
        "vec![|: S<i32>|];",
        "vec![mut s: S<i32>;];",
        "vec![{ let s: S<i32, u8> = f(); s }];",
        "vec![{ struct S<T>(T); let s: S<i32> = f(); s }];",
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let annotated = body("vec![{ let s: S<i32> = f(); s }];");
    let plain = body("let s: S<i32> = f();");
    no_finding(vec![
        (
            "all on one side",
            vec![changed(ONE, TWO), file("src/b.rs", "", &annotated, "")],
        ),
        ("only the type", vec![changed(ONE, TWO)]),
        (
            "only the use",
            vec![same("src/a.rs", ONE), new("src/b.rs", &annotated)],
        ),
        (
            "used in base",
            vec![changed(ONE, TWO), same("src/b.rs", &annotated)],
        ),
        (
            "the changing side is broken",
            [
                used(&annotated),
                vec![file("src/c.rs", "", &annotated, "")],
            ]
            .concat(),
        ),
        (
            "moved from code",
            vec![
                changed(ONE, TWO),
                file("src/b.rs", &plain, &plain, &annotated),
            ],
        ),
    ]);
}
