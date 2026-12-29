//! A Rust struct whose field one side changes from a number type to an
//! `Option` of it, and arithmetic `s.n + 1` that the other side adds (bead
//! yonk-1lp83.305).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// field, on the side that adds the use, and merged.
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

/// `src/a.rs`, which the changing side turns from `old` into `new`.
fn changed(old: &str, new: &str) -> File {
    file("src/a.rs", old, new, old)
}

/// `src/u.rs`, to which the using side gives `text`.
fn using(text: &str) -> File {
    file("src/u.rs", EMPTY, EMPTY, text)
}

const OLD: &str = "pub struct S { pub n: u32 }\n";
const NEW: &str = "pub struct S { pub n: Option<u32> }\n";
const EMPTY: &str = "pub fn z() {}\n";
const USE: &str = "pub fn z(s: &crate::a::S) -> u32 { s.n + 1 }\n";

/// The bead's struct, and `body` in a function with an `s: &S`.
fn body(body: &str) -> Vec<File> {
    let text = format!("pub fn z(s: &crate::a::S, x: u32) {{ {body}; }}\n");
    vec![changed(OLD, NEW), using(&text)]
}

/// The bead's use, with `src/a.rs` around the struct changed by `edit`.
fn with_struct(edit: impl Fn(&str) -> String) -> Vec<File> {
    vec![changed(&edit(OLD), &edit(NEW)), using(USE)]
}

/// The bead's use, after the field went from the type `old` to `new`.
fn with_types(old: &str, new: &str) -> Vec<File> {
    let text = |ty: &str| format!("pub struct S {{ pub n: {ty} }}\n");
    vec![changed(&text(old), &text(new)), using(USE)]
}

/// Every finding, of any kind, when `side` changes the field.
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
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.changing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, for the field `n` of `S` that was a `ty`, and its use
/// `used` in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], ty: &str, (path, line, used): (&str, usize, &str)) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: "n".into(),
            side: Some(side),
            message: format!(
                "{s} changed the field `n` of `S` from `{ty}` to `Option<{ty}>`, but {o} added \
                 arithmetic with a number on it, `{used}` (line {line})"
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
fn the_beads_case_is_reported_once() {
    let files = [
        same(
            "Cargo.toml",
            "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        same("src/lib.rs", "pub mod a;\npub mod u;\n"),
        changed(OLD, NEW),
        using(USE),
    ];
    assert_found("bead", &files, "u32", ("src/u.rs", 1, "s.n"));
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs changed the field `n` of `S` from `u32` to `Option<u32>`, but ours added \
         arithmetic with a number on it, `s.n` (line 1)"
    );
}

#[test]
fn arithmetic_with_a_literal_is_reported() {
    for text in [
        "s.n + 1", "s.n - 1", "s.n * 2", "s.n / 2", "s.n % 2", "1 + s.n", "s.n + 1u32",
        "s.n /* old */ + 1", "f(s.n + 1)", "let y = s.n + 1 + x", "s.n + 1 == x",
    ] {
        assert_found(text, &body(text), "u32", ("src/u.rs", 1, "s.n"));
    }
    let method = "use crate::a::S;\n\nimpl S {\n    fn z(&self) -> u32 {\n        self.n * 2\n    }\n}\n";
    let files = [changed(OLD, NEW), using(method)];
    assert_found("a method", &files, "u32", ("src/u.rs", 5, "self.n"));
}

#[test]
fn every_number_type_is_reported() {
    for ty in [
        "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
        "f32", "f64",
    ] {
        let files = with_types(ty, &format!("Option<{ty}>"));
        assert_found(ty, &files, ty, ("src/u.rs", 1, "s.n"));
    }
    let float = "pub fn z(s: &crate::a::S) -> f64 { s.n * 0.5 }\n";
    let files = [with_types("f64", "Option<f64>").remove(0), using(float)];
    assert_found("a float", &files, "f64", ("src/u.rs", 1, "s.n"));
}

#[test]
fn every_layout_is_reported() {
    let lines = |ty: &str| format!("pub struct S {{\n    pub m: u8,\n    pub n: {ty},\n}}\n");
    let at = ("src/u.rs", 1, "s.n");
    let files = [changed(&lines("u32"), &lines("Option<u32>")), using(USE)];
    assert_found("a line each", &files, "u32", at);
    let files = [changed(OLD, &lines("Option<u32>")), using(USE)];
    assert_found("to a line each", &files, "u32", at);
    // The same file: the line is that of the merged text.
    let tail = "\npub fn a() {}\n\npub fn b() {}\n\npub fn c() {}\n";
    let old = format!("{OLD}{tail}");
    let new = format!("{}{tail}", lines("Option<u32>"));
    let used = format!("{old}\npub fn z(s: &S) -> u32 {{\n    s.n + 1\n}}\n");
    let files = [file("src/a.rs", &old, &new, &used)];
    assert_found("same file", &files, "u32", ("src/a.rs", 13, "s.n"));
}

// ---------------------------------------------------------------- Silent

#[test]
fn any_other_use_is_left_alone() {
    let uses = [
        "s.n == x", "s.n == 1", "s.n == Some(1)", "s.n < 1", "match s.n { _ => {} }",
        "s.n.map(|v| v + 1)", "s.n.unwrap() + 1", "s.n()", "s.n() + 1", "f(s.n)", "s.n + x",
        "s.m + 1",
    ];
    no_finding(uses.into_iter().map(|text| (text, body(text))).collect());
    let writes = ["s.n = Some(1)", "s.n = 1", "s.n += 1"];
    let write = |text: &str| {
        let text = format!("pub fn z(s: &mut crate::a::S) {{ {text}; }}\n");
        vec![changed(OLD, NEW), using(&text)]
    };
    no_finding(writes.into_iter().map(|text| (text, write(text))).collect());
}

#[test]
fn another_option_is_left_alone() {
    let before = |text: &'static str| (text, with_struct(|s| format!("{text}\n{s}")));
    no_finding(vec![
        before("pub struct Option<T>(T);"),
        before("pub enum Option<T> { A(T) }"),
        before("pub type Option<T> = crate::o::X<T>;"),
        before("use crate::o::Option;"),
        before("use crate::o::{Option, P};"),
        before("use crate::o::X as Option;"),
        before("use crate::o::*;"),
        before("extern crate o as Option;"),
        before("define!(Option);"),
        before("macro_rules! o { () => { pub struct Option<T>(T); } }"),
        before("type u32 = crate::o::X;"),
    ]);
    // The changing side brings its own.
    for text in ["use crate::o::Option;", "pub struct Option<T>(T);"] {
        let files = vec![changed(OLD, &format!("{text}\n{NEW}")), using(USE)];
        no_finding(vec![(text, files)]);
    }
    // A glob import in another module binds nothing here.
    let files = with_struct(|s| format!("mod t {{\n    use crate::o::*;\n}}\n{s}"));
    assert_found("a glob elsewhere", &files, "u32", ("src/u.rs", 1, "s.n"));
}

#[test]
fn an_unclear_struct_is_left_alone() {
    let deref = "impl std::ops::Deref for S {\n    type Target = J;\n    fn deref(&self) -> &J { todo!() }\n}\n";
    let more = |f: File| [with_struct(str::to_string), vec![f]].concat();
    let field = |attribute: &str, rest: &str| {
        with_struct(|s| s.replace("pub n", &format!("{attribute}{rest} pub n")))
    };
    no_finding(vec![
        ("cfg on the field", field("#[cfg(unix)]", "")),
        ("cfg on another field", field("#[cfg(unix)]", " pub m: u8,")),
        ("cfg on the struct", with_struct(|s| format!("#[cfg(unix)]\n{s}"))),
        ("an unknown attribute", with_struct(|s| format!("#[remake]\n{s}"))),
        ("an item macro", with_struct(|s| format!("{s}remake!(S);\n"))),
        ("Deref", with_struct(|s| format!("{s}{deref}"))),
        ("declared twice", more(same("src/c.rs", "pub struct S { pub n: u32 }\n"))),
    ]);
}

#[test]
fn another_type_change_is_left_alone() {
    no_finding(vec![
        ("another number", with_types("u32", "u64")),
        ("an Option of another number", with_types("u32", "Option<u64>")),
        ("from an Option", with_types("Option<u32>", "u32")),
        ("no number", with_types("String", "Option<String>")),
        ("two layers", with_types("u32", "Option<Option<u32>>")),
        ("a path", with_types("u32", "crate::o::Option<u32>")),
        ("another wrapper", with_types("u32", "Wrapping<u32>")),
    ]);
}

#[test]
fn a_break_that_is_not_the_merges_is_left_alone() {
    let struct_ = || changed(OLD, NEW);
    no_finding(vec![
        ("on the changing side", vec![struct_(), file("src/u.rs", EMPTY, USE, EMPTY)]),
        ("in base", vec![struct_(), same("src/u.rs", USE)]),
        ("broken on the using side", vec![same("src/a.rs", NEW), using(USE)]),
        ("both sides", vec![file("src/a.rs", OLD, NEW, NEW), using(USE)]),
        (
            "the changing side has one elsewhere",
            vec![struct_(), using(USE), file("src/c.rs", "", USE, "")],
        ),
    ]);
}
