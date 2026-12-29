//! A Rust item one side moves to another module, and a use of its old place that
//! the other side adds through a glob in a macro's arguments (`vec![P::new()]`)
//! or as a path from a declared child module (`mod a; .. a::P::new()`) (bead
//! yonk-1lp83.264). `check_moved_item_rust_relative.rs` has the other forms.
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

const THROUGH: &str = "`P` through `use crate::a::*`";
const PATH: &str = "`crate::a::P`";
const USE: &str = "`use crate::a::P`";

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

/// `item` moves, and `rest` is added to a root that declares the modules.
fn root_of(item: &str, rest: &str) -> Vec<File> {
    let mods = "mod a;\nmod c;\n";
    let root = file("src/lib.rs", mods, mods, &format!("{mods}\n{rest}"));
    [moves(item, LEFT), vec![root]].concat()
}

/// The bead's move, and `rest` added to the root.
fn root(rest: &str) -> Vec<File> {
    root_of(ITEM, rest)
}

/// The bead's move, and a new root `text`.
fn whole(text: &str) -> Vec<File> {
    with(vec![new("src/lib.rs", text)])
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

const MAIN: &str = "mod a;\nmod b;\nmod c;\nfn main() {\n    b::z();\n}\n";
const B: &str = "pub fn z() -> u32 {\n    0\n}\n";

/// The bead's files, with what the other side makes of `main.rs` and `b.rs`.
fn bead(main: &str, b: &str) -> Vec<File> {
    let q = "pub struct Q;\n";
    let item = ITEM.replace("P;\n\n", "P;\n");
    vec![
        file("src/main.rs", MAIN, MAIN, main),
        mover("src/a.rs", &item, "pub struct R;\n"),
        file("src/b.rs", B, B, b),
        mover("src/c.rs", q, &format!("{q}{item}")),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    let b = format!("{B}use crate::a::*;\npub fn f() -> usize {{\n    vec![P::new()].len()\n}}\n");
    assert_found("rust-moved-vec", &bead(MAIN, &b), "src/b.rs", "P", THROUGH);
    let main = format!("{MAIN}\npub fn g() -> a::P {{\n    a::P::new()\n}}\n");
    assert_found("rust-moved-child", &bead(&main, B), "src/main.rs", "P", PATH);
}

#[test]
fn a_name_through_a_glob_in_a_value_macro_is_reported() {
    for line in [
        "vec![P];",
        "vec![P; 2];",
        "vec![1, &P];",
        "vec![P {}];",
        "vec![Some(P)];",
        "println!(\"{}\", P::new());",
        "println!(\"{x}\", x = P);",
        "std::vec![P::new()];",
        "vec![Some(vec![P::new()])];",
        "vec![1 + P::new()];",
        "vec![q(|x| P::new())];",
    ] {
        let text = glob(&body(line));
        assert_found(line, &used(&text), "src/b.rs", "P", THROUGH);
    }
    let files = uses("pub fn f() {}\n", &glob(&body("vec![f()];")));
    assert_found("f()", &files, "src/b.rs", "f", "`f` through `use crate::a::*`");
}

#[test]
fn a_path_from_a_child_module_is_reported() {
    for (rest, added) in [
        ("pub fn z(_: a::P) {}\n".to_string(), PATH),
        ("pub fn z(_: Vec<a::P>) {}\n".into(), PATH),
        (body("vec![a::P::new()];"), PATH),
        (body("vec![q(|x| a::P::new())];"), PATH),
        ("use a::P;\n".into(), USE),
        ("use a::{keep, P as X};\n".into(), USE),
        ("pub use a::P;\n".into(), USE),
        ("use a::*;\n\npub fn z(_: P) {}\n".into(), THROUGH),
        (format!("use a::*;\n\n{}", body("vec![P::new()];")), THROUGH),
        (body("use a::P;"), USE),
        // Something else in the file named like the module, but no type.
        (body("let a = 1;\n    a::P::new();"), PATH),
        (body("m!(x);\n    a::P::new();"), PATH),
    ] {
        assert_found(&rest, &root(&rest), "src/lib.rs", "P", added);
    }
    let files = root_of("pub fn f() {}\n", &body("a::f();"));
    assert_found("a::f()", &files, "src/lib.rs", "f", "`crate::a::f`");
    for text in ["use a::P;\n\nmod a;\nmod c;\n", "use a::*;\n\npub fn z(_: P) {}\n\nmod a;\n"] {
        let added = if text.contains('*') { THROUGH } else { USE };
        assert_found(text, &whole(text), "src/lib.rs", "P", added);
    }
}

/// `P` moves from `src/x/a.rs`, and `rest` is added to `src/x/mod.rs`, with the
/// root `lib`.
fn deeper(rest: &str, lib: &str) -> Vec<File> {
    let x = "mod a;\n";
    vec![
        same("src/lib.rs", lib),
        file("src/x/mod.rs", x, x, &format!("{x}\n{rest}")),
        mover("src/x/a.rs", &format!("{ITEM}\n{LEFT}"), LEFT),
        mover("src/c.rs", C, &format!("{ITEM}\n{C}")),
    ]
}

#[test]
fn a_child_of_a_module_below_the_root_is_reported() {
    for (rest, lib, added) in [
        ("use a::P;\n", "mod c;\nmod x;\n", "`use crate::x::a::P`"),
        ("use a::*;\n\npub fn z(_: P) {}\n", "mod c;\nmod x;\n", "`P` through `use crate::x::a::*`"),
        // A path in code never starts at the root.
        ("pub fn z(_: a::P) {}\n", "mod a {}\nmod c;\nmod x;\n", "`crate::x::a::P`"),
    ] {
        let files = deeper(rest, lib);
        assert_parses(rest, &files);
        for side in SIDES {
            let found = findings(&files, side);
            assert_eq!(found.len(), 1, "{rest} ({side:?}): {found:?}");
            assert_eq!(found[0].path.as_deref(), Some("src/x/mod.rs"), "{rest}");
            assert!(found[0].message.contains("out of `crate::x::a`"), "{}", found[0].message);
            assert!(found[0].message.ends_with(added), "{}", found[0].message);
        }
    }
}

// ---------------------------------------------------------------- Silent

/// The two forms, each in the file that has it.
fn each_form(case: &str, files: impl Fn(&'static str, &str, &str) -> Vec<File>) {
    let mods = "mod a;\nmod c;\n";
    for (path, base, rest) in [
        ("src/b.rs", C, glob(&body("vec![P::new()];"))),
        ("src/lib.rs", mods, body("a::P::new();")),
        ("src/lib.rs", mods, "use a::P;\n".into()),
    ] {
        let using = format!("{base}\n{rest}");
        no_finding(vec![(&format!("{case}: {rest}"), files(path, base, &using))]);
    }
}

#[test]
fn a_name_the_home_still_has_is_fine() {
    for rest in ["pub use crate::c::P;", "pub use crate::c::*;"] {
        each_form(rest, |path, base, using| {
            let left = moves(ITEM, &format!("{rest}\n\n{LEFT}"));
            [left, vec![file(path, base, base, using)]].concat()
        });
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_fine() {
    each_form("moving side only", |path, base, using| {
        with(vec![file(path, base, using, base)])
    });
    each_form("in base", |path, _, using| {
        let more = format!("{using}\npub fn y() {{}}\n");
        with(vec![file(path, using, using, &more)])
    });
    each_form("already broken", |path, base, using| {
        let broken = "mod a;\n\npub fn y() {\n    a::P::new();\n}\n";
        with(vec![
            file(path, base, base, using),
            mover("src/main.rs", "mod a;\n", broken),
        ])
    });
    each_form("already broken in a macro", |path, base, using| {
        let broken = glob("pub fn y() {\n    vec![P::new()];\n}\n");
        with(vec![file(path, base, base, using), mover("src/y.rs", "", &broken)])
    });
    each_form("no move", |path, base, using| {
        vec![
            file(path, base, base, using),
            same("src/a.rs", &format!("{ITEM}\n{LEFT}")),
        ]
    });
}

#[test]
fn a_name_in_a_macro_that_something_else_may_bring_is_fine() {
    let line = |l: &str| used(&glob(&body(l)));
    let z = |rest: &str| used(&glob(&format!("{rest}\n\n{}", body("vec![P::new()];"))));
    let f = |text: &str| uses("pub fn f() {}\n", &glob(text));
    let own = "macro_rules! vec {\n    ($($t:tt)*) => {};\n}";
    no_finding(vec![
        ("second glob", z("use crate::x::*;")),
        ("use", z("use crate::x::P;")),
        ("own item", z("struct P;")),
        ("macro item", z("m!();")),
        ("macro that mentions it", line("m!(P);\n    vec![P::new()];")),
        ("another macro", line("m![P::new()];")),
        ("another macro in it", line("vec![m!(P), P::new()];")),
        ("macro_rules!", z(own)),
        ("macro_rules! elsewhere", with(vec![
            new("src/b.rs", &glob(&body("vec![P::new()];"))),
            same("src/m.rs", &format!("{own}\n")),
        ])),
        ("imported macro", z("use x::vec;")),
        ("item in it", line("vec![{ struct P; P::new() }];")),
        ("use in it", line("vec![{ use x::P; P::new() }];")),
        ("cfg in it", line("vec![#[cfg(unix)] P::new()];")),
        ("cfg around it", line("#[cfg(unix)]\n    dbg!(P::new());")),
        ("closure", line("vec![q(|P| P)];")),
        ("match", line("vec![match q { P => (P) }];")),
        ("local", f(&body("let f = q();\n    vec![f()];"))),
        ("parameter", f("pub fn z(f: fn()) {\n    write!(f, \"\");\n}\n")),
        ("closure's local", f(&body("vec![q(|f| f())];"))),
        ("later segment", line("vec![x::P::new()];")),
        ("extern path", line("vec![::P::new()];")),
        ("field", line("vec![q.P];")),
        ("field name", line("vec![S { P: 1 }];")),
        ("argument name", line("println!(\"{P}\", P = 1);")),
        ("lifetime", line("vec![q::<'P>()];")),
        ("macro name", line("vec![P!()];")),
        ("string", line("vec![\"P\"];")),
        ("no glob", used(&body("vec![P::new()];"))),
    ]);
}

#[test]
fn a_path_that_may_not_start_at_the_child_module_is_fine() {
    let call = body("a::P::new();");
    let both = |rest: &str| root(&format!("{rest}\n{call}"));
    let inside = |line: &str| root(&body(&format!("{line}\n    a::P::new();")));
    no_finding(vec![
        ("no mod, code", used(&call)),
        ("no mod, use", used("use a::P;\n")),
        ("no mod, glob", used("use a::*;\n\npub fn z(_: P) {}\n")),
        ("no mod, macro", used(&body("vec![a::P::new()];"))),
        ("mod in another file of the module", with(vec![
            same("src/main.rs", "mod a;\n"),
            new("src/lib.rs", &call),
        ])),
        ("mod of another module", root("mod m {\n    fn z(_: a::P) {}\n}\n")),
        ("import", inside("use x::a;")),
        ("import as", inside("use x::y as a;")),
        ("extern crate", inside("extern crate a;")),
        ("mod in a function", inside("mod a {}")),
        ("glob in a function", inside("use x::*;")),
        ("type in a function", inside("struct a;")),
        ("type parameter", root("pub fn z<a>(_: a::P) {}\n")),
        ("macro that mentions it", inside("m!(a);")),
        ("macro_rules!", both("macro_rules! m {\n    () => {\n        use x::a;\n    };\n}\n")),
        ("use in a macro", root(&body("vec![{ use x::a; a::P::new() }];"))),
        ("macro in a macro", root(&body("vec![{ m!(a); a::P::new() }];"))),
        ("cfg", whole(&format!("#[cfg(unix)]\nmod a;\nmod c;\n\n{call}"))),
        ("path", whole(&format!("#[path = \"x.rs\"]\nmod a;\nmod c;\n\n{call}"))),
        ("cfg on the use", root("#[cfg(unix)]\nuse a::P;\n")),
        ("extern path", root("pub fn z(_: ::a::P) {}\n")),
        ("longer path", root("pub fn z(_: x::a::P) {}\n")),
        ("the new place", root("pub fn z(_: c::P) {}\n")),
        ("another macro", root(&body("m!(a::P::new());"))),
        ("edition 2015, use", deeper("use a::P;\n", "mod a {}\nmod c;\nmod x;\n")),
        ("edition 2015, glob", deeper(
            "use a::*;\n\npub fn z(_: P) {}\n",
            "mod a {}\nmod c;\nmod x;\n",
        )),
    ]);
}
