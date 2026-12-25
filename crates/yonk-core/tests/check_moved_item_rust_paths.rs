//! A Rust item one side moves to another module, and a path in code
//! (`crate::a::P::new()`) that leads to its old place, which the other side
//! adds (bead yonk-1lp83.122). `check_moved_item_rust.rs` has the `use` form.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that moves the item,
/// on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    moved: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, moved: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(moved, using);
    assert_eq!(merged, merge(using, moved), "{path}");
    File {
        path,
        base: base.into(),
        moved: moved.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file only the moving side changes.
fn mover(path: &'static str, base: &str, moved: &str) -> File {
    file(path, base, moved, base)
}

/// A file the using side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const ITEM: &str = "pub struct P;

impl P {
    pub fn new() -> P {
        P
    }
}
";
const LEFT: &str = "pub fn keep() {}\n";
const C: &str = "pub fn c() {}\n";
const PATH: &str = "pub fn z() {\n    let _p = crate::a::P::new();\n}\n";

/// `item` moves from `src/a.rs`, which keeps `left`, to `src/c.rs`.
fn moves(item: &str, left: &str) -> Vec<File> {
    vec![
        mover("src/a.rs", &format!("{item}\n{LEFT}"), left),
        mover("src/c.rs", C, &format!("{item}\n{C}")),
    ]
}

/// The bead's move, and `extra` files.
fn with(extra: Vec<File>) -> Vec<File> {
    [moves(ITEM, LEFT), extra].concat()
}

/// The bead's move, and `text` in a new file.
fn used(text: &str) -> Vec<File> {
    with(vec![new("src/b.rs", text)])
}

/// The bead's move, the path in `src/b.rs`, and `lib` as the crate's root.
fn rooted(lib: &str) -> Vec<File> {
    with(vec![new("src/b.rs", PATH), same("src/lib.rs", lib)])
}

/// Every finding, of any kind, when `side` moves the item.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.moved, &f.using),
                MergeSide::Theirs => (&f.using, &f.moved),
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

/// What is reported when `side` moved `name` and the other side added `added`.
fn finding(path: &str, side: MergeSide, name: &str, added: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.into()),
        kind: FindingKind::BrokenReference,
        symbol: name.into(),
        side: Some(side),
        message: format!("{s} moved `{name}` out of `crate::a`, but {o} added `{added}`"),
    }
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(case: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.moved, &f.using, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{case}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(case: &str, files: &[File], path: &str, name: &str, added: &str) {
    assert_parses(case, files);
    for side in SIDES {
        let want = finding(path, side, name, added);
        assert_eq!(findings(files, side), [want], "{case} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (case, files) in cases {
        assert_parses(case, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{case} ({side:?})");
        }
    }
}

// ---------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let files = [
        same("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\n"),
        mover("src/a.rs", &format!("{ITEM}\n{LEFT}"), LEFT),
        file("src/b.rs", "pub fn z() {}\n", "pub fn z() {}\n", PATH),
        mover("src/c.rs", C, &format!("{ITEM}\n{C}")),
    ];
    assert_found("bead", &files, "src/b.rs", "P", "crate::a::P");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs moved `P` out of `crate::a`, but ours added `crate::a::P`"
    );
}

#[test]
fn every_form_of_path_is_reported() {
    const GENERIC: &str = "pub struct P<T>(T);\n";
    const FIELDS: &str = "pub struct P {\n    pub x: u8,\n}\n";
    const ENUM: &str = "pub enum P {\n    V,\n}\n";
    const FUNCTION: &str = "pub fn f() {}\n";
    for (item, name, text) in [
        (ITEM, "P", "fn z() {\n    crate::a::P::new();\n}\n"),
        (ITEM, "P", "fn z() {\n    let _ = crate::a::P;\n}\n"),
        (ITEM, "P", "fn z(_: crate::a::P) {}\n"),
        (ITEM, "P", "fn z(_: &crate::a::P) {}\n"),
        (ITEM, "P", "fn z() -> crate::a::P {\n    todo()\n}\n"),
        (ITEM, "P", "fn z(_: Vec<crate::a::P>) {}\n"),
        (ITEM, "P", "struct S {\n    p: crate::a::P,\n}\n"),
        (ITEM, "P", "trait T {}\n\nimpl T for crate::a::P {}\n"),
        (ITEM, "P", "fn z() {\n    <crate::a::P>::new();\n}\n"),
        (ITEM, "P", "mod m {\n    fn z(_: crate::a::P) {}\n}\n"),
        (ITEM, "P", "#[cfg(test)]\nmod tests {\n    fn z(_: crate::a::P) {}\n}\n"),
        (ITEM, "P", "fn z() {\n    m!(1);\n    crate::a::P::new();\n}\n"),
        (GENERIC, "P", "fn z() {\n    crate::a::P::<u8>::new();\n}\n"),
        (GENERIC, "P", "fn z(_: crate::a::P<u8>) {}\n"),
        (FIELDS, "P", "fn z() {\n    let _ = crate::a::P { x: 1 };\n}\n"),
        (FIELDS, "P", "fn z(q: Q) {\n    let crate::a::P { x: _ } = q;\n}\n"),
        (
            ENUM,
            "P",
            "fn z(q: Q) {\n    match q {\n        crate::a::P::V => {}\n    }\n}\n",
        ),
        (FUNCTION, "f", "fn z() {\n    crate::a::f();\n}\n"),
    ] {
        let files = [moves(item, LEFT), vec![new("src/b.rs", text)]].concat();
        let added = format!("crate::a::{name}");
        assert_found(text, &files, "src/b.rs", name, &added);
    }
}

#[test]
fn a_file_is_reported_once() {
    let twice = "fn y(_: crate::a::P) {}\n\nfn z(_: crate::a::P) {}\n";
    assert_found("twice", &used(twice), "src/b.rs", "P", "crate::a::P");
    let both = format!("use crate::a::P;\n\npub fn y(_: P) {{}}\n\n{PATH}");
    assert_found("both", &used(&both), "src/b.rs", "P", "use crate::a::P");
}

#[test]
fn a_path_next_to_a_use_the_move_fixed_is_reported() {
    let base = "use crate::a::P;\n\npub fn y(_: P) {}\n\npub fn x() {}\n";
    let fixed = base.replace("crate::a", "crate::c");
    let user = file("src/b.rs", base, &fixed, &format!("{base}\n{PATH}"));
    assert_found("fixed", &with(vec![user]), "src/b.rs", "P", "crate::a::P");
}

#[test]
fn a_private_use_left_in_the_home_helps_no_other_module() {
    let mut files = moves(ITEM, &format!("use crate::c::P;\n\n{LEFT}"));
    files.push(new("src/b.rs", PATH));
    assert_found("private use", &files, "src/b.rs", "P", "crate::a::P");
}

#[test]
fn a_file_only_tests_have_is_reported() {
    let files = rooted("mod a;\n#[cfg(test)]\nmod b;\nmod c;\n");
    assert_found("cfg(test)", &files, "src/b.rs", "P", "crate::a::P");
}

// ---------------------------------------------------------------- Silent

#[test]
fn a_name_the_home_still_has_is_fine() {
    let left = |rest: &str, user| {
        let mut files = moves(ITEM, &format!("{rest}\n\n{LEFT}"));
        files.push(new(user, PATH));
        files
    };
    no_finding(vec![
        ("pub use", left("pub use crate::c::P;", "src/b.rs")),
        ("glob", left("pub use crate::c::*;", "src/b.rs")),
        ("macro", left("define!(P);", "src/b.rs")),
        ("private use, below it", left("use crate::c::P;", "src/a/child.rs")),
    ]);
}

#[test]
fn a_path_in_a_macro_or_an_attribute_is_left_out() {
    let body = |line: &str| used(&format!("pub fn z() {{\n    {line}\n}}\n"));
    no_finding(vec![
        ("vec!", body("let _p = vec![crate::a::P::new()];")),
        ("argument", body("m!(crate::a::P);")),
        ("name of a macro", body("crate::a::P!();")),
        ("macro item", used("m! {\n    fn z(_: crate::a::P) {}\n}\n")),
        (
            "macro definition",
            used("macro_rules! m {\n    () => {\n        crate::a::P::new()\n    };\n}\n"),
        ),
        ("attribute", used("#[with(crate::a::P)]\npub fn z() {}\n")),
        ("attribute path", used("#[crate::a::P]\npub fn z() {}\n")),
        ("visibility", used("pub(in crate::a::P) fn z() {}\n")),
    ]);
}

#[test]
fn a_path_or_module_under_cfg_is_left_out() {
    let body = |lines: &str| used(&format!("pub fn z(q: u8) {{\n{lines}\n}}\n"));
    let below = |b: &str, lib: &str| {
        with(vec![
            same("src/lib.rs", lib),
            same("src/b.rs", b),
            new("src/b/child.rs", PATH),
        ])
    };
    no_finding(vec![
        ("home", rooted("#[cfg(unix)]\nmod a;\nmod b;\nmod c;\n")),
        ("file", rooted("mod a;\n#[cfg(unix)]\nmod b;\nmod c;\n")),
        ("parent", below("mod child;\n", "mod a;\n#[cfg(unix)]\nmod b;\nmod c;\n")),
        ("inside the parent", below("#![cfg(unix)]\nmod child;\n", "mod a;\nmod b;\nmod c;\n")),
        ("#[path]", rooted("#[path = \"x.rs\"]\nmod a;\nmod b;\nmod c;\n")),
        ("whole file", used(&format!("#![cfg(unix)]\n{PATH}"))),
        ("function", used(&format!("#[cfg(unix)]\n{PATH}"))),
        ("statement", body("    #[cfg(unix)]\n    let _p = crate::a::P::new();")),
        ("block", body("    #[cfg(unix)]\n    {\n        crate::a::P::new();\n    }")),
        (
            "match arm",
            body("    match q {\n        #[cfg(unix)]\n        1 => drop(crate::a::P::new()),\n        _ => {}\n    }"),
        ),
        (
            "field initializer",
            body("    let _s = S {\n        #[cfg(unix)]\n        p: crate::a::P::new(),\n    };"),
        ),
        ("tuple field", used("pub struct S(#[cfg(unix)] pub crate::a::P);\n")),
        ("field", used("pub struct S {\n    #[cfg(unix)]\n    pub p: crate::a::P,\n}\n")),
        ("parameter", used("pub fn z(#[cfg(unix)] _p: crate::a::P) {}\n")),
    ]);
}

#[test]
fn a_path_that_leads_elsewhere_is_fine() {
    let user = |path| with(vec![new(path, PATH)]);
    no_finding(vec![
        ("new place", used("pub fn z(_: crate::c::P) {}\n")),
        ("other parent", used("pub fn z(_: crate::z::a::P) {}\n")),
        ("other name", used("pub struct P;\n\npub fn z() {\n    crate::a::keep();\n}\n")),
        ("other crate", used("pub fn z(_: a::P) {}\n")),
        ("extern path", used("pub fn z(_: ::a::P) {}\n")),
        ("comment", used("// crate::a::P::new()\npub fn z() {}\n")),
        ("string", used("pub const Z: &str = \"crate::a::P\";\n")),
        ("integration test", user("tests/b.rs")),
        ("file of another crate", user("other/src/b.rs")),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_fine() {
    let more = format!("{PATH}\npub fn y() {{}}\n");
    let cfg = format!("#[cfg(unix)]\n{PATH}");
    let mut kept = used(PATH);
    kept[0].merged = kept[0].base.clone();
    let mut dropped = used(PATH);
    dropped[2].merged = "pub fn z() {}\n".into();
    let beside = |text: &str| with(vec![new("src/b.rs", PATH), mover("src/y.rs", "", text)]);
    no_finding(vec![
        ("one side", with(vec![mover("src/b.rs", "", PATH)])),
        ("path in base", with(vec![file("src/b.rs", PATH, PATH, &more)])),
        ("the moving side has one", beside(PATH)),
        ("the moving side has one under cfg", beside(&cfg)),
        ("the moving side has a use", beside("use crate::a::P;\n")),
        ("the merge keeps the item", kept),
        ("the merge has no path", dropped),
        ("no move", vec![new("src/b.rs", PATH), same("src/a.rs", ITEM)]),
    ]);
}
