//! A Rust tuple or array whose length one side changes, and a `let` of the old
//! length that the other side adds (bead yonk-1lp83.355).
//! `check_pattern_rust.rs` has the patterns with named fields.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the length,
/// on the side that adds the pattern, and merged.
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

const LIB: &str = "pub mod a;\npub mod b;\n";
const EMPTY: &str = "pub fn z() {}\n";
const TWO: &str = "pub fn t() -> (u32, u32) { (1, 2) }\n";
const THREE: &str = "pub fn t() -> (u32, u32, u32) { (1, 2, 3) }\n";
const V2: &str = "pub const V: [u32; 2] = [1, 2];\n";
const V3: &str = "pub const V: [u32; 3] = [1, 2, 3];\n";
const LET: &str = "pub fn f() -> u32 { let (a, b) = crate::a::t(); a + b }\n";
const LET_V: &str = "pub fn f() -> u32 { let [a, b] = crate::a::V; a + b }\n";
const TO_3: &str = "made `t` return a tuple of 3 instead of 2";
const V_TO_3: &str = "made `V` an array of 3 instead of 2";

/// `t` returns one more, and `text` is in a new `src/b.rs`.
fn tuple(text: &str) -> Vec<File> {
    vec![changed(TWO, THREE), new("src/b.rs", text)]
}

/// `V` gets one more, and `text` is in a new `src/b.rs`.
fn array(text: &str) -> Vec<File> {
    vec![changed(V2, V3), new("src/b.rs", text)]
}

/// A file with a definition, to which the using side adds `text`.
fn own(old: &str, new: &str, text: &str) -> Vec<File> {
    let pad = "\nfn pad() {\n    one();\n    two();\n}\n";
    let base = format!("{old}{pad}");
    let using = format!("{base}\n{text}");
    vec![file("src/a.rs", &base, &format!("{new}{pad}"), &using)]
}

/// Every finding, of any kind, when `side` changes the length.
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

fn names(side: MergeSide) -> (&'static str, &'static str) {
    match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    }
}

/// Exactly one finding, in `path`, in both side orders. `change` starts with
/// the symbol in backticks.
fn assert_found(name: &str, files: &[File], path: &str, change: &str, pattern: &str) {
    assert_parses(name, files);
    let symbol = change.split('`').nth(1).unwrap();
    for side in SIDES {
        let (s, o) = names(side);
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::ArityMismatch,
            symbol: symbol.into(),
            side: Some(side),
            message: format!("{s} {change}, but {o} added the pattern `{pattern}`"),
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
fn the_beads_cases_are_reported_once() {
    let case = |old, new, text: &str| {
        let using = format!("{EMPTY}{text}");
        vec![
            same("src/lib.rs", LIB),
            changed(old, new),
            file("src/b.rs", EMPTY, EMPTY, &using),
        ]
    };
    let files = case(TWO, THREE, LET);
    assert_found("tuple", &files, "src/b.rs", TO_3, "(a, b)");
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours made `t` return a tuple of 3 instead of 2, but theirs added the pattern `(a, b)`"
    );
    let files = case(V2, V3, LET_V);
    assert_found("array", &files, "src/b.rs", V_TO_3, "[a, b]");
}

#[test]
fn every_kind_of_change_is_reported() {
    let statics = [V2, V3].map(|v| v.replace("const", "static"));
    let files = [changed(&statics[0], &statics[1]), new("src/b.rs", LET_V)];
    assert_found("static", &files, "src/b.rs", V_TO_3, "[a, b]");

    let files = [
        changed(THREE, TWO),
        new("src/b.rs", &LET.replace("(a, b)", "(a, b, c)")),
    ];
    let change = "made `t` return a tuple of 2 instead of 3";
    assert_found("shrinks", &files, "src/b.rs", change, "(a, b, c)");

    let files = [
        changed(
            "pub fn t() -> (Map<A, B>, u8) { x() }\n",
            "pub fn t() -> (Map<A, B>, u8, u8) { x() }\n",
        ),
        new("src/b.rs", LET),
    ];
    assert_found("a comma in an element", &files, "src/b.rs", TO_3, "(a, b)");

    let files = [
        changed(&format!("#[inline]\n{TWO}"), &format!("#[inline]\n{THREE}")),
        new("src/b.rs", LET),
    ];
    assert_found("inline", &files, "src/b.rs", TO_3, "(a, b)");

    let files = [changed(V2, &V2.replace("; 2]", "; 1_0usize]")), new("src/b.rs", LET_V)];
    let change = "made `V` an array of 10 instead of 2";
    assert_found("suffix", &files, "src/b.rs", change, "[a, b]");
}

#[test]
fn every_pattern_of_a_fixed_length_is_reported() {
    for pattern in ["(a, _)", "(_, _)", "(a, b,)", "(mut a, (b, c))"] {
        let files = tuple(&LET.replace("(a, b)", pattern));
        assert_found(pattern, &files, "src/b.rs", TO_3, pattern);
    }
    for pattern in ["[a, _]", "[a, b,]"] {
        let files = array(&LET_V.replace("[a, b]", pattern));
        assert_found(pattern, &files, "src/b.rs", V_TO_3, pattern);
    }
    let files = tuple(&LET.replace("(a, b)", "(\n    a, // one\n    b\n)"));
    assert_found("lines", &files, "src/b.rs", TO_3, "( a, // one b )");
}

#[test]
fn every_path_is_reported() {
    let body = |value: &str| format!("fn f() {{\n    let (a, b) = {value};\n}}\n");
    for (name, head, value) in [
        ("super", "", "super::a::t()"),
        ("turbofish", "", "crate::a::t::<u8>()"),
        ("import", "use crate::a::t;\n", "t()"),
        ("as", "use crate::a::t as u;\n", "u()"),
        ("module", "use crate::a;\n", "a::t()"),
        ("module as", "use crate::a as c;\n", "c::t()"),
        ("self", "use crate::a::{self};\n", "a::t()"),
        ("test", "use crate::a::t;\n#[test]\n", "t()"),
        ("a method of that name", "use crate::a::t;\nimpl K { fn t() {} }\n", "t()"),
        ("a macro that defines nothing", "use crate::a::t;\nfn g() { log!(1); }\n", "t()"),
    ] {
        let files = tuple(&format!("{head}{}", body(value)));
        assert_found(name, &files, "src/b.rs", TO_3, "(a, b)");
    }
    let files = array("use crate::a::V as W;\nfn f() { let [a, b] = W; }\n");
    assert_found("array as", &files, "src/b.rs", V_TO_3, "[a, b]");

    let files = own(TWO, THREE, &body("t()"));
    assert_found("same file", &files, "src/a.rs", TO_3, "(a, b)");
    let tests = format!("#[cfg(test)]\nmod tests {{\n    use super::t;\n    {}}}\n", body("t()"));
    let files = own(TWO, THREE, &tests);
    assert_found("tests", &files, "src/a.rs", TO_3, "(a, b)");

    let root = "mod a;\n";
    let files = [
        changed(TWO, THREE),
        file("src/lib.rs", root, root, &format!("{root}{}", body("a::t()"))),
    ];
    assert_found("declared module", &files, "src/lib.rs", TO_3, "(a, b)");
}

#[test]
fn one_finding_for_each_file() {
    let twice = format!("{LET}{}", LET.replace("fn f", "fn g"));
    assert_found("twice", &tuple(&twice), "src/b.rs", TO_3, "(a, b)");
    // One that the changing side fixed is no old one.
    let fixed = LET.replace("(a, b)", "(a, b, _)");
    let files = [tuple(LET), vec![file("src/c.rs", LET, &fixed, LET)]].concat();
    assert_found("fixed", &files, "src/b.rs", TO_3, "(a, b)");
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn a_pattern_with_a_rest_is_not_reported() {
    let t = |pattern: &str| tuple(&LET.replace("(a, b)", pattern));
    let v = |pattern: &str| array(&LET_V.replace("[a, b]", pattern));
    no_finding(vec![
        ("tuple", t("(a, ..)")),
        ("tuple, first", t("(.., b)")),
        ("array", v("[a, ..]")),
        ("bound", v("[a, rest @ ..]")),
        ("a macro", v("[a, rest!()]")),
    ]);
}

#[test]
fn an_unclear_length_is_not_reported() {
    let v = |old: &str, new_len: &str| {
        let text = |len: &str| V2.replace("; 2]", &format!("; {len}]"));
        vec![changed(&text(old), &text(new_len)), new("src/b.rs", LET_V)]
    };
    let t = |old: &str, new_type: &str| {
        let text = |ty: &str| TWO.replace("(u32, u32)", ty);
        vec![changed(&text(old), &text(new_type)), new("src/b.rs", LET)]
    };
    no_finding(vec![
        ("a constant", v("2", "N")),
        ("a constant before", v("N", "3")),
        ("an expression", v("2", "1 + 2")),
        ("an expression before", v("1 + 1", "3")),
        ("an alias", t("(u32, u32)", "Three")),
        ("an alias before", t("Two", "(u32, u32, u32)")),
        ("parentheses", t("(u32, u32)", "(u32)")),
        ("a reference", t("(u32, u32)", "&'static (u32, u32, u32)")),
        ("only the element type", t("(u32, u32)", "(u32, u64)")),
        ("only the array's element type", {
            vec![changed(V2, &V2.replace("u32", "u8")), new("src/b.rs", LET_V)]
        }),
    ]);
}

#[test]
fn another_kind_of_pattern_is_not_reported() {
    let t = |body: &str| tuple(&format!("fn f() {{\n    {body}\n}}\n"));
    let v = |body: &str| array(&format!("fn f() {{\n    {body}\n}}\n"));
    no_finding(vec![
        ("let else", v("let [a, b] = crate::a::V else { return };")),
        ("let else, tuple", t("let (a, b) = crate::a::t() else { return };")),
        ("if let", v("if let [a, b] = crate::a::V {}")),
        ("match", v("match crate::a::V { [a, b] => {} _ => {} }")),
        ("a type", t("let (a, b): (u32, u32) = crate::a::t();")),
        ("parentheses", t("let (a) = crate::a::t();")),
        ("nested", t("let ((a, b), c) = (crate::a::t(), 1);")),
        ("of its result", t("let (a, b) = crate::a::t().c();")),
        ("of what it returns", t("let (a, b) = crate::a::t()();")),
        ("in a macro", t("m!(let (a, b) = crate::a::t(););")),
        ("the wrong kind", v("let (a, b) = crate::a::V();")),
    ]);
}

#[test]
fn a_definition_that_may_differ_is_not_reported() {
    let under = |line: &str| {
        let a = changed(&format!("{line}{TWO}"), &format!("{line}{THREE}"));
        vec![a, new("src/b.rs", LET)]
    };
    let module = |f: &str| format!("#[cfg(unix)]\npub mod m {{\n{f}}}\n");
    no_finding(vec![
        ("cfg", under("#[cfg(unix)]\n")),
        ("a macro", under("#[rewrite]\n")),
        ("cfg of the file", under("#![cfg(unix)]\n")),
        ("cfg of the module", {
            let text = LET.replace("a::t", "a::m::t");
            vec![changed(&module(TWO), &module(THREE)), new("src/b.rs", &text)]
        }),
        ("async fn", {
            let [old, new_text] = [TWO, THREE].map(|t| t.replace("pub fn", "pub async fn"));
            vec![changed(&old, &new_text), new("src/b.rs", LET)]
        }),
        ("defined twice", under("mod old { pub fn t() -> (u8, u8) { (1, 2) } }\n")),
        ("defined in another file", [tuple(LET), vec![same("src/c.rs", TWO)]].concat()),
    ]);
}

#[test]
fn a_use_that_may_not_be_built_is_not_reported() {
    no_finding(vec![
        ("function", tuple(&format!("#[cfg(unix)]\n{LET}"))),
        ("a macro", tuple(&format!("#[rewrite]\n{LET}"))),
        ("file", tuple(&format!("#![cfg(unix)]\n{LET}"))),
        ("the let", tuple(&LET.replace("let", "#[cfg(unix)] let"))),
        ("module", tuple(&format!("#[cfg(unix)]\nmod m {{\n{LET}}}\n"))),
        ("body", tuple(&LET.replace("{ let", "{ #![cfg(unix)] let"))),
        ("arm", {
            tuple("fn f() { match 1 { #[cfg(unix)] 1 => { let (a, b) = crate::a::t(); } _ => {} } }\n")
        }),
        ("import", {
            tuple("#[cfg(unix)]\nuse crate::a::t;\nfn f() { let (a, b) = t(); }\n")
        }),
        ("two imports", {
            tuple("#[cfg(unix)]\nuse crate::a::t;\n#[cfg(windows)]\nuse crate::c::t;\nfn f() { let (a, b) = t(); }\n")
        }),
    ]);
}

#[test]
fn another_item_of_that_name_is_not_reported() {
    let bare = |body: &str| {
        own(TWO, THREE, &format!("fn f(x: X) {{\n    {body}\n    let (a, b) = t();\n}}\n"))
    };
    let module = |body: &str| {
        tuple(&format!(
            "use crate::a;\nfn f() {{\n    {body}\n    let (a, b) = a::t();\n}}\n"
        ))
    };
    assert_found("bare", &bare(""), "src/a.rs", TO_3, "(a, b)");
    assert_found("module", &module(""), "src/b.rs", TO_3, "(a, b)");
    no_finding(vec![
        ("closure", bare("let t = || (1, 2);")),
        ("a matched one", bare("if let Some(t) = x {}")),
        ("parameter", own(TWO, THREE, "fn f(t: fn() -> (u8, u8)) { let (a, b) = t(); }\n")),
        ("closure's parameter", own(TWO, THREE, "fn f() { g(|t| { let (a, b) = t(); }); }\n")),
        ("nested function", bare("fn t() -> (u8, u8) { (1, 2) }")),
        ("local glob", bare("use crate::c::*;")),
        ("local import", bare("use crate::c::t;")),
        ("macro", bare("make!();")),
        ("local tuple struct", bare("struct t(u8);")),
        ("module: local glob", module("use crate::c::*;")),
        ("module: local import", module("use crate::c as a;")),
        ("module: local module", module("mod a { pub use crate::c::t; }")),
        ("module: macro", module("make!();")),
        ("no import", tuple("fn f() { let (a, b) = t(); }\n")),
        ("a glob", tuple("use crate::a::*;\nfn f() { let (a, b) = t(); }\n")),
        ("super glob", own(TWO, THREE, "mod m {\n    use super::*;\n    fn f() { let (a, b) = t(); }\n}\n")),
        ("another path", tuple(&LET.replace("crate::a", "crate::c"))),
        ("another crate", tuple("use other::a;\nfn f() { let (a, b) = a::t(); }\n")),
        ("another crate, list", own(
            &format!("mod c {{\n{TWO}}}\n"),
            &format!("mod c {{\n{THREE}}}\n"),
            "use ::{c::t};\nfn f() { let (a, b) = t(); }\n",
        )),
        ("a method", tuple("use crate::a::K;\nfn f(k: K) { let (a, b) = k.t(); }\n")),
        ("an associated function", tuple("use crate::a::K;\nfn f() { let (a, b) = K::t(); }\n")),
        ("another workspace crate", vec![file("x/src/a.rs", TWO, THREE, TWO), new("y/src/b.rs", LET)]),
        ("const parameter", {
            array("use crate::a::V;\nfn f<const V: usize>() { let [a, b] = V; }\n")
        }),
    ]);
}

#[test]
fn a_moved_module_or_an_unreadable_file_is_not_reported() {
    let path = "#[path = \"z.rs\"]\nmod a;\nmod b;\n";
    no_finding(vec![("path", [tuple(LET), vec![same("src/lib.rs", path)]].concat())]);
    for side in SIDES {
        let with = |text: &str| [tuple(LET), vec![same("src/c.rs", text)]].concat();
        assert_eq!(findings(&with("fn t() fn (\n"), side), [], "{side:?}");
        assert_eq!(findings(&with("fn (\n"), side).len(), 1, "{side:?}");
    }
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let on_changing = |path, text: &str| file(path, "", text, "");
    let with = |f: File| [tuple(LET), vec![f]].concat();
    no_finding(vec![
        ("the changing side is broken", with(on_changing("src/c.rs", LET))),
        ("in base", vec![changed(TWO, THREE), same("src/b.rs", LET)]),
        ("in base, another edit", {
            let using = format!("{LET}{EMPTY}");
            vec![changed(TWO, THREE), file("src/b.rs", LET, LET, &using)]
        }),
        ("all on one side", vec![changed(TWO, THREE), on_changing("src/b.rs", LET)]),
        ("all on one side, array", vec![changed(V2, V3), on_changing("src/b.rs", LET_V)]),
        ("only the length", vec![changed(TWO, THREE)]),
        ("only the pattern", vec![same("src/a.rs", TWO), new("src/b.rs", LET)]),
        ("both sides made the change", {
            vec![file("src/a.rs", TWO, THREE, THREE), new("src/b.rs", LET)]
        }),
        ("never fitted", tuple(&LET.replace("(a, b)", "(a, b, c, d)"))),
        ("fits the new length", tuple(&LET.replace("(a, b)", "(a, b, c)"))),
    ]);
}
