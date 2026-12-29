//! A Rust type whose generic parameters one side changes, and a use in the
//! arguments of a standard macro (`println!("{}", size_of::<S<i32>>())`) that
//! the other side adds (bead yonk-1lp83.182).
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
    let files = [
        same("src/lib.rs", "pub mod a;\npub mod c;\n"),
        changed(ONE, TWO),
        file(
            "src/c.rs",
            "pub fn c() {}\n",
            "pub fn c() {}\n",
            "use crate::a::S;\n\npub fn c() -> usize {\n    println!(\"{}\", std::mem::size_of::<S<i32>>());\n    0\n}\n",
        ),
    ];
    assert_found("bead", &files, "src/c.rs", SECOND, "S<i32>");
}

#[test]
fn a_use_in_a_value_macro_is_reported() {
    for (code, added) in [
        ("assert!(size_of::<S<i32>>() > 0);", "S<i32>"),
        ("assert_eq!(1, size_of::<S<i32>>());", "S<i32>"),
        ("let v = vec![S::<i32>::new()];", "S::<i32>"),
        ("let v = vec![0, <S<i32>>::new()];", "S<i32>"),
        ("dbg!(<S<i32>>::new());", "S<i32>"),
        ("dbg!(<S<i32> as Default>::default());", "S<i32>"),
        ("dbg!(size_of::<Vec<S<i32>>>());", "S<i32>"),
        ("dbg!(size_of::<Vec<Vec<S<i32>>>>());", "S<i32>"),
        ("dbg!(size_of::<(u8, S<i32>)>());", "S<i32>"),
        ("dbg!(size_of::<[S<i32>; 2]>());", "S<i32>"),
        ("dbg!(size_of::<S<i32,>>());", "S<i32,>"),
        ("dbg!(size_of::<S<(u8, u8)>>());", "S<(u8, u8)>"),
        ("dbg!(size_of::<S<S<i32>>>());", "S<S<i32>>"),
        ("dbg!(size_of::<&'static S<i32>>());", "S<i32>"),
        ("dbg!(size_of::<crate::a::S<i32>>());", "crate::a::S<i32>"),
        (
            "println!(\"{}\", format!(\"{}\", size_of::<S<i32>>()));",
            "S<i32>",
        ),
        ("std::println!(\"{}\", size_of::<S<i32>>());", "S<i32>"),
        ("assert!(!(size_of::<S<i32>>() == 0));", "S<i32>"),
        ("assert!(x < y, \"{}\", size_of::<S<i32>>());", "S<i32>"),
        ("assert!({ let s = S::<i32>::new(); s.ok() });", "S::<i32>"),
        ("println!(\"é {}\", size_of::<S<i32>>());", "S<i32>"),
        ("println!(\"{}\", size_of::<S<é>>());", "S<é>"),
    ] {
        assert_found(code, &runs(code), "src/b.rs", SECOND, added);
    }
}

#[test]
fn imports_are_followed() {
    for (text, added) in [
        (
            "use crate::a;\n\nfn b() {\n    dbg!(size_of::<a::S<i32>>());\n}\n",
            "a::S<i32>",
        ),
        (
            "use crate::a::S as T;\n\nfn b() {\n    dbg!(size_of::<T<i32>>());\n}\n",
            "T<i32>",
        ),
        (
            "use crate::a::S;\nuse std::assert_eq;\n\nfn b() {\n    assert_eq!(1, size_of::<S<i32>>());\n}\n",
            "S<i32>",
        ),
    ] {
        assert_found(text, &used(text), "src/b.rs", SECOND, added);
    }
}

#[test]
fn a_changed_lifetime_is_reported() {
    let files = [
        changed(
            "pub struct S<'a>(pub &'a u8);\n",
            "pub struct S<'a, 'b>(pub &'a u8, pub &'b u8);\n",
        ),
        new(
            "src/b.rs",
            "use crate::a::S;\n\nfn b<'a>() {\n    dbg!(size_of::<S<'a>>());\n}\n",
        ),
    ];
    let change = "gave `S` a second generic parameter";
    assert_found("lifetime", &files, "src/b.rs", change, "S<'a>");
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn another_macro_is_not_reported() {
    silent(&[
        "other!(size_of::<S<i32>>());",
        "x::println!(\"{}\", size_of::<S<i32>>());",
        "println!(\"{}\", other!(size_of::<S<i32>>()));",
        "println!(\"{}\", other!(S<i32>));",
        "println!(\"{}\", x::format!(\"{}\", size_of::<S<i32>>()));",
        "matches!(x, S::<i32>::X);",
        "other!(println!(\"{}\", size_of::<S<i32>>()));",
    ]);
}

#[test]
fn a_macro_rules_body_is_not_reported() {
    let rule = "macro_rules! m {\n    () => {\n        println!(\"{}\", size_of::<S<i32>>())\n    };\n}\n";
    no_finding(vec![("body", used(&format!("use crate::a::S;\n\n{rule}")))]);
    silent(&["println!(\"{}\", { macro_rules! m { () => { S::<i32>::new() } } 1 });"]);
}

#[test]
fn a_redefined_standard_macro_is_not_reported() {
    let rule = "macro_rules! println {\n    ($($t:tt)*) => {};\n}\n";
    let print = body("println!(\"{}\", size_of::<S<i32>>());");
    let equal = body("assert_eq!(1, size_of::<S<i32>>());");
    let nested = body("dbg!(println!(\"{}\", size_of::<S<i32>>()));");
    no_finding(vec![
        ("here", used(&format!("{rule}{print}"))),
        ("nested", used(&format!("{rule}{nested}"))),
        (
            "another file",
            [used(&print), vec![same("src/lib.rs", rule)]].concat(),
        ),
        ("imported", used(&format!("use x::assert_eq;\n{equal}"))),
        ("imported as", used(&format!("use x::y as assert_eq;\n{equal}"))),
    ]);
}

#[test]
fn a_comparison_is_not_reported() {
    silent(&[
        "assert!(a < b, c > d);",
        "assert!(S < b, c > d);",
        "assert!(f(S < b, c > d));",
        "assert!(S < b, c >> d);",
        "assert!(x::<u8>(S < b, c > ::d));",
        "dbg!(size_of::<[u8; { S < 3 }]>());",
        "dbg!(size_of::<[u8; f(S < 3, 4 > 2)]>());",
    ]);
}

#[test]
fn a_parameter_with_a_default_is_not_reported() {
    let default = changed(ONE, "pub struct S<T, U = u8>(pub T, pub U);\n");
    let b = new("src/b.rs", &body("dbg!(size_of::<S<i32>>());"));
    no_finding(vec![("default", vec![default, b])]);
}

#[test]
fn a_type_without_arguments_is_not_reported() {
    silent(&["dbg!(S::new());", "dbg!(S(1));", "dbg!(size_of::<S>());"]);
}

#[test]
fn text_is_not_reported() {
    silent(&[
        "println!(\"S<i32> size_of::<S<i32>>()\");",
        "println!(r#\"size_of::<S<i32>>()\"#);",
        "println!(\"{}\", size_of::<u8>() /* size_of::<S<i32>>() */);",
    ]);
}

#[test]
fn an_unclear_use_is_not_reported() {
    silent(&[
        "dbg!(S::<i32>(1));",
        "dbg!(x.S::<i32>());",
        "dbg!(<X>::S::<i32>::new());",
        "dbg!(::a::S::<i32>::new());",
        "dbg!({ struct S<T>(T); size_of::<S<i32>>() });",
        "dbg!({ use x::S; size_of::<S<i32>>() });",
        "dbg!({ #[cfg(x)] let y = size_of::<S<i32>>(); 1 });",
        "dbg!(size_of::<S<Item = i32>>());",
        "dbg!(size_of::<S<i32, u8>>());",
        "dbg!(size_of::<S<_, _>>());",
    ]);
}

#[test]
fn malformed_tokens_are_not_reported() {
    silent(&[
        "println!(S::<i32);",
        "println!(>> S >);",
        "println!(S::<<i32>>::x);",
        "println!(S::<i32>>::x);",
        "println!(size_of::<S<i32>>=());",
        "println!(size_of::<S<,>>());",
        "println!(< >);",
        "println!(<);",
        "println!(::<>::);",
        "println!();",
        "println!(é::<é>::é, S < é);",
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let print = body("println!(\"{}\", size_of::<S<i32>>());");
    let plain = body("size_of::<S<i32>>();");
    let other = body("other!(\"{}\", size_of::<S<i32>>());");
    no_finding(vec![
        (
            "all on one side",
            vec![changed(ONE, TWO), file("src/b.rs", "", &print, "")],
        ),
        ("only the type", vec![changed(ONE, TWO)]),
        (
            "only the use",
            vec![same("src/a.rs", ONE), new("src/b.rs", &print)],
        ),
        (
            "used in base",
            vec![changed(ONE, TWO), same("src/b.rs", &print)],
        ),
        (
            "the changing side is broken",
            [used(&print), vec![file("src/c.rs", "", &print, "")]].concat(),
        ),
        (
            "moved from code",
            vec![changed(ONE, TWO), file("src/b.rs", &plain, &plain, &print)],
        ),
        (
            "moved from another macro",
            vec![changed(ONE, TWO), file("src/b.rs", &other, &other, &print)],
        ),
    ]);
}
