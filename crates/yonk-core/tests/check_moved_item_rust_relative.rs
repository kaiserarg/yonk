//! A Rust item one side moves to another module, and a use of its old place that
//! the other side adds as `super::a::P`, in a standard macro's arguments or
//! through `use crate::a::*` (bead yonk-1lp83.177). `check_moved_item_rust.rs`
//! has the `use` form and `check_moved_item_rust_paths.rs` `crate::a::P`.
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

const SUPER: &str = "pub fn z() {\n    let _p = super::a::P::new();\n}\n";
const MACRO: &str = "pub fn z() {\n    let _p = vec![crate::a::P::new()];\n}\n";
const GLOB: &str = "use crate::a::*;\n\npub fn z() {\n    let _p = P::new();\n    keep();\n}\n";
/// The three forms, and what a finding says was added.
const FORMS: [(&str, &str); 3] = [
    (SUPER, "`crate::a::P`"),
    (MACRO, "`crate::a::P`"),
    (GLOB, THROUGH),
];
const THROUGH: &str = "`P` through `use crate::a::*`";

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

/// `item` moves, and `text` is in a new file.
fn uses(item: &str, text: &str) -> Vec<File> {
    [moves(item, LEFT), vec![new("src/b.rs", text)]].concat()
}

/// A function with `line` in it.
fn body(line: &str) -> String {
    format!("pub fn z() {{\n    {line}\n}}\n")
}

/// A glob import of the home, and `rest`.
fn glob(rest: &str) -> String {
    format!("use crate::a::*;\n\n{rest}")
}

/// `files` for each of the three forms, named after `case`.
fn each_form(case: &str, files: impl Fn(&str) -> Vec<File>) {
    for (text, _) in FORMS {
        no_finding(vec![(&format!("{case}: {text}"), files(text))]);
    }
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

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(case: &str, files: &[File]) {
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.moved, &f.using, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{case}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders: `side` moved `name`
/// and the other side added `added`.
fn assert_found(case: &str, files: &[File], path: &str, name: &str, added: &str) {
    assert_parses(case, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: name.into(),
            side: Some(side),
            message: format!("{s} moved `{name}` out of `crate::a`, but {o} added {added}"),
        };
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

/// The bead's files: `P` moves from `a` to `b`, and `src/c.rs` becomes `using`.
fn bead(using: &str) -> Vec<File> {
    const MANIFEST: &str = "[package]
name = \"m\"
version = \"0.1.0\"
edition = \"2021\"
";
    let b = "pub fn b() {}\n";
    vec![
        same("Cargo.toml", MANIFEST),
        same("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\n"),
        mover("src/a.rs", &format!("{ITEM}\n{LEFT}"), LEFT),
        mover("src/b.rs", b, &format!("{b}\n{ITEM}")),
        file("src/c.rs", C, C, using),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    for (using, added) in [
        ("pub fn c() {\n    let _ = super::a::P::new();\n}\n", "`crate::a::P`"),
        ("pub fn c() {\n    let _ = vec![crate::a::P::new()];\n}\n", "`crate::a::P`"),
        ("use crate::a::*;\n\npub fn c() {\n    let _ = P::new();\n    keep();\n}\n", THROUGH),
    ] {
        assert_found(using, &bead(using), "src/c.rs", "P", added);
    }
}

#[test]
fn every_relative_path_is_reported() {
    let inner = |path: &str| format!("mod m {{\n    fn z(_: {path}) {{}}\n}}\n");
    for text in [
        "pub fn z(_: super::a::P) {}\n".to_string(),
        "pub fn z(_: Vec<super::a::P>) {}\n".into(),
        "struct S {\n    p: super::a::P,\n}\n".into(),
        body("self::super::a::P::new();"),
        inner("super::super::a::P"),
        inner("self::super::super::a::P"),
        inner("crate::a::P"),
        "#[cfg(test)]\nmod tests {\n    fn z(_: super::super::a::P) {}\n}\n".into(),
    ] {
        assert_found(&text, &used(&text), "src/b.rs", "P", "`crate::a::P`");
    }

    // In the home itself, and below it.
    let base = format!("{ITEM}\n{LEFT}");
    let using = format!("{base}\npub fn z(_: self::P) {{}}\n");
    let files = [
        file("src/a.rs", &base, LEFT, &using),
        mover("src/c.rs", C, &format!("{ITEM}\n{C}")),
    ];
    assert_found("self::P", &files, "src/a.rs", "P", "`crate::a::P`");
    let files = with(vec![new("src/a/child.rs", "pub fn z(_: super::P) {}\n")]);
    assert_found("child", &files, "src/a/child.rs", "P", "`crate::a::P`");
}

#[test]
fn every_value_macro_is_reported() {
    for line in [
        "assert_eq!(crate::a::P::new(), q);",
        "println!(\"{}\", super::a::P::new());",
        "let _p = std::vec![crate::a::P::new()];",
        "let _p = vec![Some(vec![crate::a::P::new()])];",
        "let _p = vec![<crate::a::P>::new()];",
        "let _p = vec![super::a::P; 2];",
        "assert!(!(crate::a::P::new().ok()));",
        "assert!(a != b && crate::a::P::new().ok());",
        "let _p = format!(\"{:#?}\", { crate::a::P });",
    ] {
        let text = body(line);
        assert_found(line, &used(&text), "src/b.rs", "P", "`crate::a::P`");
    }
}

#[test]
fn every_kind_of_name_through_a_glob_is_reported() {
    const FIELDS: &str = "pub struct P {\n    pub x: u8,\n}\n";
    const TUPLE: &str = "pub struct P(pub u8);\n";
    const ENUM: &str = "pub enum P {\n    V,\n}\n";
    const TRAIT: &str = "pub trait P {}\n";
    const FUNCTION: &str = "pub fn f() {}\n";
    const CONST: &str = "pub const P: u8 = 1;\n";
    for (item, name, rest) in [
        (ITEM, "P", "pub fn z(_: P) {}\n".to_string()),
        (ITEM, "P", "pub fn z(_: Vec<P>) {}\n".into()),
        (ITEM, "P", "impl Q for P {}\n".into()),
        (ITEM, "P", body("let _p = P;")),
        (ITEM, "P", body("q(P);")),
        (ITEM, "P", body("q(&P);")),
        (ITEM, "P", body("return P;")),
        (ITEM, "P", body("P")),
        (ITEM, "P", body("let _p = [(P, 1)];")),
        (ITEM, "P", body("let _s = S { p: P };")),
        (FIELDS, "P", body("let _p = P { x: 1 };")),
        (FIELDS, "P", body("let P { x: _ } = q;")),
        (TUPLE, "P", body("let P(_x) = q;")),
        (ENUM, "P", body("let _p = P::V;")),
        (TRAIT, "P", "impl P for u8 {}\n".into()),
        (TRAIT, "P", "pub fn z<T: P>(_: T) {}\n".into()),
        (CONST, "P", body("let _p = P + 1;")),
        (FUNCTION, "f", body("f();")),
        (FUNCTION, "f", body("q(f);")),
        (ITEM, "P", format!("#[cfg(test)]\nmod t {{}}\n\n{}", body("P::new();"))),
        (ITEM, "P", body("println!(\"{}\", 1);\n    P::new();")),
    ] {
        let added = format!("`{name}` through `use crate::a::*`");
        assert_found(&rest, &uses(item, &glob(&rest)), "src/b.rs", name, &added);
    }
    for text in [
        "use super::a::*;\n\npub fn z(_: P) {}\n",
        "use crate::a::{keep, *};\n\npub fn z(_: P) {}\n",
        "mod m {\n    use crate::a::*;\n\n    fn z(_: P) {}\n}\n",
    ] {
        assert_found(text, &used(text), "src/b.rs", "P", THROUGH);
    }
}

#[test]
fn a_name_new_to_an_old_glob_is_reported() {
    let base = glob("pub fn y() {\n    keep();\n}\n");
    let user = file("src/b.rs", &base, &base, &format!("{base}\npub fn z(_: P) {{}}\n"));
    assert_found("old glob", &with(vec![user]), "src/b.rs", "P", THROUGH);
}

#[test]
fn a_test_in_the_home_that_uses_the_item_is_reported() {
    let tests = "\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    fn t() {\n        keep();\n    }\n";
    let base = format!("{ITEM}\n{LEFT}{tests}}}\n");
    let moved = format!("{LEFT}{tests}}}\n");
    let using = format!("{ITEM}\n{LEFT}{tests}\n    #[test]\n    fn u() {{\n        P::new();\n    }}\n}}\n");
    let files = [
        file("src/a.rs", &base, &moved, &using),
        mover("src/c.rs", C, &format!("{ITEM}\n{C}")),
    ];
    assert_found("tests", &files, "src/a.rs", "P", THROUGH);
}

#[test]
fn a_file_is_reported_once() {
    let text = glob("pub fn y(_: P) {}\n\npub fn z(_: super::a::P) {}\n");
    assert_found("both", &used(&text), "src/b.rs", "P", "`crate::a::P`");
    let text = glob("pub fn y(_: P) {}\n\npub fn z(_: P) {}\n");
    assert_found("twice", &used(&text), "src/b.rs", "P", THROUGH);
}

// ---------------------------------------------------------------- Silent

#[test]
fn a_name_the_home_still_has_is_fine() {
    for (case, rest) in [
        ("pub use", "pub use crate::c::P;"),
        ("glob", "pub use crate::c::*;"),
        ("macro", "define!(P);"),
    ] {
        each_form(case, |text| {
            let left = moves(ITEM, &format!("{rest}\n\n{LEFT}"));
            [left, vec![new("src/b.rs", text)]].concat()
        });
    }
    // Only those below the home see a private `use`.
    let below = |text: &str| {
        let left = moves(ITEM, &format!("use crate::c::P;\n\n{LEFT}"));
        [left, vec![new("src/a/child.rs", text)]].concat()
    };
    no_finding(vec![
        ("super", below("pub fn z(_: super::P) {}\n")),
        ("macro", below(MACRO)),
        ("glob", below("use super::*;\n\npub fn z(_: P) {}\n")),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_fine() {
    each_form("one side", |t| with(vec![mover("src/b.rs", "", t)]));
    each_form("in base", |t| {
        with(vec![file("src/b.rs", t, t, &format!("{t}\npub fn y() {{}}\n"))])
    });
    each_form("already broken", |t| {
        with(vec![new("src/b.rs", t), mover("src/y.rs", "", t)])
    });
    each_form("no move", |t| {
        vec![new("src/b.rs", t), same("src/a.rs", &format!("{ITEM}\n{LEFT}"))]
    });
    each_form("no use in the merge", |t| {
        let mut files = used(t);
        files[2].merged = "pub fn z() {}\n".into();
        files
    });
}

#[test]
fn a_use_under_cfg_is_left_out() {
    each_form("file", |t| used(&format!("#![cfg(unix)]\n{t}")));
    each_form("declaration", |t| {
        let lib = "mod a;\n#[cfg(unix)]\nmod b;\nmod c;\n";
        with(vec![new("src/b.rs", t), same("src/lib.rs", lib)])
    });
    each_form("function", |t| used(&t.replace("pub fn", "#[cfg(unix)]\npub fn")));
    no_finding(vec![(
        "glob",
        used("#[cfg(unix)]\nuse crate::a::*;\n\npub fn z(_: P) {}\n"),
    )]);
}

#[test]
fn a_relative_path_that_may_lead_elsewhere_is_fine() {
    no_finding(vec![
        ("mod in a function", used(&body("mod m {\n        fn y(_: super::super::a::P) {}\n    }"))),
        ("mod in a function, macro", used(&body("mod m {\n        fn y() {\n            vec![super::a::P];\n        }\n    }"))),
        ("mod in a function, glob", used(&body("mod m {\n        use crate::a::*;\n\n        fn y(_: P) {}\n    }"))),
        ("another module", used("mod m {\n    fn z(_: super::a::P) {}\n}\n")),
        ("its own module", used("pub fn z(_: self::a::P) {}\n")),
        ("the new place", used("pub fn z(_: super::c::P) {}\n")),
        ("above the root", with(vec![new("src/lib.rs", "fn z(_: super::a::P) {}\n")])),
        ("another crate's file", with(vec![new("tests/b.rs", "mod m {\n    fn z(_: super::a::P) {}\n}\n")])),
        ("attribute", used("#[with(super::a::P)]\npub fn z() {}\n")),
        ("visibility", used("pub(in super::a::P) fn z() {}\n")),
        ("macro item", used("m! {\n    fn z(_: super::a::P) {}\n}\n")),
    ]);
}

#[test]
fn the_arguments_of_another_macro_are_left_out() {
    let line = |l: &str| used(&body(l));
    let vec_in = |path, text: &str| with(vec![new("src/b.rs", MACRO), same(path, text)]);
    let own = "macro_rules! vec {\n    ($($t:tt)*) => {};\n}\n";
    no_finding(vec![
        ("m!", line("m!(crate::a::P::new());")),
        ("m! in vec!", line("vec![m!(crate::a::P::new())];")),
        ("path to a macro in vec!", line("vec![x::vec![crate::a::P::new()]];")),
        ("matches!", line("matches!(q, crate::a::P);")),
        ("matches! in assert!", line("assert!(matches!(q, crate::a::P));")),
        ("defmt::println!", line("defmt::println!(\"{}\", crate::a::P::new());")),
        ("macro_rules! elsewhere", vec_in("src/m.rs", own)),
        ("macro_rules! here", used(&format!("{own}\n{MACRO}"))),
        ("macro_rules! of a nested one", with(vec![
            new("src/b.rs", &body("dbg!(vec![crate::a::P::new()]);")),
            same("src/m.rs", own),
        ])),
        ("imported", used(&format!("use x::vec;\n\n{MACRO}"))),
        ("imported below", used(&format!("{MACRO}\nuse x::my_vec as vec;\n"))),
        ("cfg in it", line("vec![#[cfg(unix)] crate::a::P::new()];")),
        ("mod in it", line("vec![{ mod m { fn f() { super::a::P; } } 1 }];")),
        ("macro_rules! in it", line("vec![{ macro_rules! m { () => { crate::a::P } } 1 }];")),
        ("name of a macro", line("vec![crate::a::P!()];")),
        ("other parent", line("vec![crate::z::a::P::new()];")),
        ("extern path", line("vec![x::super::a::P, ::a::P];")),
        ("string", line("vec![\"crate::a::P\"];")),
        ("cfg around it", line("#[cfg(unix)]\n    dbg!(crate::a::P::new());")),
    ]);
}

#[test]
fn a_name_something_else_may_bring_is_left_out() {
    let z = |rest: &str| used(&glob(&format!("{rest}\n\npub fn z(_: P) {{}}\n")));
    let item = |item: &str, rest: &str| uses(item, &glob(rest));
    let function = "pub fn f() {}\n";
    let result = "pub struct Result;\n";
    no_finding(vec![
        ("second glob", z("use crate::x::*;")),
        ("glob in a list", used("use crate::{a::*, x::*};\n\npub fn z(_: P) {}\n")),
        ("glob in a function", z("fn y() {\n    use crate::x::*;\n}")),
        ("only a glob in a function", used(&body("use crate::a::*;\n    P::new();"))),
        ("own item", z("pub struct P;")),
        ("item in a function", z("fn y() {\n    struct P;\n}")),
        ("own module", z("mod P {}")),
        ("use", z("use crate::b::P;")),
        ("use as", z("use crate::x::Q as P;")),
        ("use in a function", z("fn y() {\n    use crate::x::P;\n}")),
        ("extern crate", z("extern crate x as P;")),
        ("type parameter", used(&glob("pub fn z<P>(_: P) {}\n"))),
        ("const parameter", z("pub fn y<const P: u8>() {}")),
        ("associated type", z("trait T {\n    type P;\n}")),
        ("macro item", z("m!();")),
        ("macro that mentions it", z("fn y() {\n    m!(P);\n}")),
        ("macro_rules!", z("macro_rules! m {\n    () => {\n        struct P;\n    };\n}")),
        ("macro_rules! elsewhere", with(vec![
            new("src/b.rs", GLOB),
            same("src/m.rs", "macro_rules! m {\n    () => {\n        struct P;\n    };\n}\n"),
        ])),
        ("attribute", z("#[makes_p]\npub fn y() {}")),
        ("prelude", item(result, "pub fn z(_: Result) {}\n")),
        ("lowercase type", item("pub struct p;\n", "pub fn z() {\n    p::new();\n}\n")),
        ("local", item(function, &body("let f = q();\n    f();"))),
        ("parameter", item(function, "pub fn z(f: fn()) {\n    f();\n}\n")),
        ("closure's", item(function, &body("q(|f| { f() });"))),
        ("in a macro", used(&glob(&body("vec![P::new()];")))),
        ("field", used(&glob(&body("q.P;")))),
        ("later segment", used(&glob("pub fn z(_: x::P) {}\n"))),
        ("no glob here", used("mod m {\n    use crate::a::*;\n}\n\npub fn z(_: P) {}\n")),
        ("glob of another module", used("use crate::x::*;\n\npub fn z(_: P) {}\n")),
        ("glob of the item", item("pub enum P {\n    V,\n}\n", "pub fn z() {\n    q(V);\n}\n")),
    ]);
}

#[test]
fn a_name_that_may_bind_a_variable_is_left_out() {
    let arm = |arm: &str| {
        let text = format!("pub fn z(q: u8) {{\n    match q {{\n        {arm}\n    }}\n}}\n");
        uses("pub const P: u8 = 1;\n", &glob(&text))
    };
    no_finding(vec![
        ("pattern", arm("P => {}")),
        ("pattern and value", arm("P => drop(P),")),
        ("in a tuple", arm("(P, _) => drop(P),")),
        ("guard", arm("P if P > 1 => {}")),
        ("a type is no value", uses("pub trait P {}\n", &glob(&body("q(P);")))),
        ("a value is no type", uses("pub const P: u8 = 1;\n", &glob("pub fn z(_: P) {}\n"))),
    ]);
}

#[test]
fn a_file_the_moving_side_fixed_is_fine() {
    let base = glob(&format!("pub fn y(_: P) {{}}\n\n{C}"));
    let using = format!("{base}\npub fn z(_: P) {{}}\n");
    let fixed = |line: &str| {
        let moved = base.replace("use crate::a::*;\n", line);
        with(vec![file("src/b.rs", &base, &moved, &using)])
    };
    no_finding(vec![
        ("second glob", fixed("use crate::a::*;\nuse crate::c::*;\n")),
        ("use", fixed("use crate::a::*;\nuse crate::c::P;\n")),
        ("other glob", fixed("use crate::c::*;\n")),
    ]);
}
