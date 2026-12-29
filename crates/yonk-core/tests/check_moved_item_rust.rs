//! A Rust item one side moves to another module, and a `use` of it at its old
//! path that the other side adds (bead yonk-o3888).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const USE: &str = "use crate::a::P;\n\npub fn b(_: P) {}\n";
const HOME: &str = "pub struct P;\n\npub fn q() {}\n";
const LEFT: &str = "pub fn q() {}\n";

/// `src/a.rs`, which loses `P`: `rest` is what else it has then.
fn home(rest: &str) -> File {
    mover("src/a.rs", HOME, rest)
}

/// `src/c.rs`, which gains `item`.
fn gains(item: &str) -> File {
    let base = "pub fn c() {}\n";
    mover("src/c.rs", base, &format!("{base}\n{item}\n"))
}

/// The bead's move, and `text` in a new file.
fn used(text: &str) -> Vec<File> {
    vec![home(LEFT), gains("pub struct P;"), new("src/b.rs", text)]
}

/// The bead's case, with `extra` files.
fn with(extra: Vec<File>) -> Vec<File> {
    [used(USE), extra].concat()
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

fn finding(path: Option<&str>, side: MergeSide, home: &str, name: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: name.into(),
        side: Some(side),
        message: format!("{s} moved `{name}` out of `{home}`, but {o} added `use {home}::{name}`"),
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
fn assert_found(case: &str, files: &[File], path: &str, home: &str, name: &str) {
    assert_parses(case, files);
    for side in SIDES {
        let want = finding(Some(path), side, home, name);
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
    let files = [home(LEFT), gains("pub struct P;"), new("src/b.rs", USE)];
    assert_found("bead", &files, "src/b.rs", "crate::a", "P");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs moved `P` out of `crate::a`, but ours added `use crate::a::P`"
    );
}

#[test]
fn every_kind_of_item_is_reported() {
    for item in [
        "pub struct P { pub x: u8 }",
        "pub struct P {\n    pub x: u8,\n}",
        "pub enum P { A, B }",
        "pub union P { a: u8, b: i8 }",
        "pub type P = u8;",
        "pub trait P { fn f(&self); }",
        "pub fn P() {}",
        "pub const P: u8 = 1;",
        "pub static P: u8 = 1;",
    ] {
        let base = format!("{item}\n\n{LEFT}");
        let files = [
            mover("src/a.rs", &base, LEFT),
            gains(item),
            new("src/b.rs", "pub use crate::a::P;\n"),
        ];
        assert_found(item, &files, "src/b.rs", "crate::a", "P");
    }
}

#[test]
fn every_way_to_write_the_use_is_reported() {
    for text in [
        "use crate::a::{q, P};\n",
        "use crate::{a::{P}};\n",
        "use crate::a::P as R;\n",
        "use crate::a::P::V;\n",
        "use crate::a::P::*;\n",
        "use crate::a::P::{self};\n",
        "use super::a::P;\n",
        "use self::super::a::P;\n",
        "pub(crate) use crate::a::P;\n",
        "fn f() {\n    use crate::a::P;\n}\n",
        "mod m {\n    use super::super::a::P;\n}\n",
        "#[cfg(test)]\nmod tests {\n    use crate::a::P;\n}\n",
        "#[cfg(test)]\nuse crate::a::P;\n",
    ] {
        assert_found(text, &used(text), "src/b.rs", "crate::a", "P");
    }
}

#[test]
fn a_private_use_left_in_the_home_helps_no_other_module() {
    let mut files = used(USE);
    files[0] = home("use crate::c::P;\n\npub fn q() {}\n");
    assert_found("private use", &files, "src/b.rs", "crate::a", "P");
}

#[test]
fn an_attribute_that_adds_no_item_changes_nothing() {
    let mut files = used(USE);
    files[0] = home("pub fn q() {}\n\n#[derive(Clone, Debug)]\npub struct R;\n\n#[test]\nfn t() {}\n");
    assert_found("built in", &files, "src/b.rs", "crate::a", "P");
}

#[test]
fn a_use_below_the_home_is_reported() {
    let child = |path| vec![home(LEFT), gains("pub struct P;"), new(path, "use super::P;\n")];
    let path = "src/a/child.rs";
    assert_found("child", &child(path), path, "crate::a", "P");

    // The root of the crate, in its own file.
    let base = "pub struct P;\n\npub fn q() {}\n\npub fn r() {}\n";
    let using = format!("{base}\nmod tests {{\n    use super::P;\n}}\n");
    let root = file("src/lib.rs", base, "pub fn q() {}\n\npub fn r() {}\n", &using);
    let files = [root, gains("pub struct P;")];
    assert_found("root", &files, "src/lib.rs", "crate", "P");
}

#[test]
fn each_using_file_is_reported() {
    let files = with(vec![new("src/d.rs", "use crate::a::P;\nuse crate::a::P as R;\n")]);
    for side in SIDES {
        let want = ["src/b.rs", "src/d.rs"].map(|p| finding(Some(p), side, "crate::a", "P"));
        assert_eq!(findings(&files, side), want, "{side:?}");
    }
}

const INLINE: &str = "mod a {
    pub struct P;

    pub fn q() {}
}

mod c {
    pub fn c() {}
}

fn pad() {
    one();
    two();
}
";

/// One file whose inline module `a` loses `P` to `c`, and `added` at its end.
fn inline(path: &'static str, added: &str) -> File {
    let moved = INLINE
        .replace("    pub struct P;\n\n", "")
        .replace("fn c() {}\n", "fn c() {}\n\n    pub struct P;\n");
    file(path, INLINE, &moved, &format!("{INLINE}{added}"))
}

#[test]
fn a_move_between_inline_modules_is_reported() {
    let f = inline("src/lib.rs", "\nuse self::a::P;\n");
    assert_found("lib.rs", &[f], "src/lib.rs", "crate::a", "P");

    // One file without a path, as the merge driver checks it.
    let f = inline("", "\nuse self::a::P;\n");
    for (side, ours, theirs) in [
        (MergeSide::Ours, &f.moved, &f.using),
        (MergeSide::Theirs, &f.using, &f.moved),
    ] {
        let found = check(rust(), &f.base, ours, theirs, &f.merged);
        assert_eq!(found, [finding(None, side, "a", "P")], "{side:?}");
    }
}

// ---------------------------------------------------------------- Silent

#[test]
fn a_name_the_home_may_still_have_is_fine() {
    let left = |rest: &str| {
        let mut files = used(USE);
        files[0] = home(rest);
        files
    };
    no_finding(vec![
        ("pub use", left("pub use crate::c::P;\n\npub fn q() {}\n")),
        ("pub(crate) use", left("pub(crate) use crate::c::P;\n\npub fn q() {}\n")),
        ("pub use as", left("pub use crate::c::R as P;\n\npub fn q() {}\n")),
        ("glob", left("pub use crate::c::*;\n\npub fn q() {}\n")),
        ("macro", left("define!(P);\n\npub fn q() {}\n")),
        ("macro with a body", left("define! { P }\n\npub fn q() {}\n")),
        ("attribute", left("#[makes_p]\npub fn q() {}\n")),
        ("derive", left("#[derive(Builder)]\npub struct R;\n\npub fn q() {}\n")),
        ("module", left("pub mod P;\n\npub fn q() {}\n")),
        ("function", left("pub fn P() {}\n\npub fn q() {}\n")),
        ("extern crate", left("pub extern crate c as P;\n\npub fn q() {}\n")),
        ("extern block", left("extern \"C\" {\n    pub fn P();\n}\n\npub fn q() {}\n")),
    ]);
}

#[test]
fn an_item_under_cfg_is_left_out() {
    let cfg_home = mover("src/a.rs", &format!("#[cfg(unix)]\n{HOME}"), LEFT);
    let file_cfg = mover(
        "src/a.rs",
        &format!("#![cfg(unix)]\n\n{HOME}"),
        &format!("#![cfg(unix)]\n\n{LEFT}"),
    );
    let use_ = || new("src/b.rs", USE);
    no_finding(vec![
        ("old item", vec![cfg_home, gains("pub struct P;"), use_()]),
        ("old file", vec![file_cfg, gains("pub struct P;"), use_()]),
        ("new item", vec![home(LEFT), gains("#[cfg(unix)]\npub struct P;"), use_()]),
        (
            "new module",
            vec![home(LEFT), gains("#[cfg(unix)]\nmod m {\n    pub struct P;\n}"), use_()],
        ),
        ("declaration", with(vec![same("src/lib.rs", "#[cfg(unix)]\nmod a;\nmod b;\nmod c;\n")])),
        ("use", used("#[cfg(unix)]\nuse crate::a::P;\n")),
        ("module of the use", used("#[cfg(unix)]\nmod m {\n    use crate::a::P;\n}\n")),
        ("file of the use", used("#![cfg(unix)]\nuse crate::a::P;\n")),
    ]);
}

#[test]
fn a_module_the_merge_does_not_show_in_full_is_left_out() {
    let gone = mover("src/a.rs", HOME, "");
    let to_dir = vec![
        mover("src/a.rs", HOME, ""),
        mover("src/a/mod.rs", "", HOME),
        new("src/b.rs", USE),
    ];
    let to_file = vec![
        mover("src/lib.rs", "mod a {\n    pub struct P;\n}\n", "mod a;\n"),
        mover("src/a.rs", "", "pub struct P;\n"),
        new("src/b.rs", USE),
    ];
    no_finding(vec![
        ("a.rs to a/mod.rs", to_dir),
        ("inline to a file", to_file),
        ("deleted", vec![gone, gains("pub struct P;"), new("src/b.rs", USE)]),
        ("two files", with(vec![same("src/a/mod.rs", "fn x() {}\n")])),
        ("inline elsewhere", with(vec![same("src/lib.rs", "mod a {}\nmod b;\nmod c;\n")])),
        ("alias", with(vec![same("src/lib.rs", "pub use v2::a;\nmod b;\nmod c;\n")])),
        ("#[path]", with(vec![same("src/lib.rs", "#[path = \"x.rs\"]\nmod a;\n")])),
        (
            "cfg_attr path",
            with(vec![same("src/lib.rs", "#[cfg_attr(unix, path = \"x.rs\")]\nmod a;\n")]),
        ),
        ("include!", with(vec![same("src/lib.rs", "include!(\"x.rs\");\n")])),
    ]);
}

#[test]
fn a_function_named_like_the_home_is_no_alias() {
    let lib = "mod a;\nmod b;\nmod c;\n\npub use a::a;\n";
    let files = with(vec![same("src/lib.rs", lib)]);
    assert_found("function", &files, "src/b.rs", "crate::a", "P");
}

#[test]
fn a_file_that_does_not_parse_is_left_out() {
    let broken = "pub use v2::a;\nfn (\n";
    assert!(!parse_entities(rust(), broken).is_ok_and(|p| !p.is_empty()));
    let files = with(vec![same("src/x.rs", broken)]);
    let text = with(vec![same("x.unknown", "P\n")]);
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
        assert_eq!(findings(&text, side), [], "{side:?}");
    }
}

#[test]
fn a_use_that_leads_elsewhere_is_fine() {
    let private = |text: &str| {
        vec![
            home("use crate::c::P;\n\npub fn q() {}\n"),
            gains("pub struct P;"),
            new("src/a/child.rs", text),
        ]
    };
    let root = |user| {
        vec![
            mover("src/lib.rs", HOME, LEFT),
            gains("pub struct P;"),
            new(user, "use crate::P;\n"),
        ]
    };
    no_finding(vec![
        ("below a home with a private use", private("use super::P;\n")),
        ("full path below it", private("use crate::a::P;\n")),
        ("new place", used("use crate::c::P;\n")),
        ("other name", used("use crate::a::q;\n\npub struct P;\n")),
        ("other parent", used("use crate::z::a::P;\n")),
        ("other crate", used("use a::P;\n")),
        ("extern path", used("use ::a::P;\n")),
        ("comment", used("// use crate::a::P;\nuse crate::a::q;\n")),
        (
            "file of another crate",
            vec![home(LEFT), gains("pub struct P;"), new("other/src/b.rs", USE)],
        ),
        (
            "integration test",
            vec![home(LEFT), gains("pub struct P;"), new("tests/b.rs", USE)],
        ),
        ("lib.rs from another file", root("src/b.rs")),
        ("lib.rs from main.rs", root("src/main.rs")),
    ]);
}

#[test]
fn an_item_that_did_not_move_is_fine() {
    let two = |added: &str| vec![home(LEFT), gains(added), new("src/b.rs", USE)];
    no_finding(vec![
        ("another kind", two("pub fn P() {}")),
        ("twice at the new place", two("pub struct P;\n\npub fn P() {}")),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_fine() {
    let one_side = vec![
        home(LEFT),
        gains("pub struct P;"),
        mover("src/b.rs", "", USE),
    ];
    let more = format!("{USE}\nfn h() {{}}\n");
    let mut kept = used(USE);
    kept[0].merged = kept[0].base.clone();
    let mut dropped = used(USE);
    dropped[2].merged = "pub fn b() {}\n".into();
    no_finding(vec![
        ("one side", one_side),
        (
            "use in base",
            vec![home(LEFT), gains("pub struct P;"), file("src/b.rs", USE, USE, &more)],
        ),
        ("the moving side has one", with(vec![mover("src/y.rs", "", "use crate::a::P;\n")])),
        ("the merge keeps the item", kept),
        ("the merge has no use", dropped),
    ]);
}
