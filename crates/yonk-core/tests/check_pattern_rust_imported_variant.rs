//! A Rust variant that one side gives a field, and a pattern without that field
//! or `..` that the other side adds, with the variant imported by name
//! (`use E::A`) or in a `matches!` (bead yonk-1lp83.243).
//! `check_pattern_rust.rs` has the other patterns.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that adds the field,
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

const ENUM: &str = "pub enum E {\n    A { x: i32 },\n    B,\n}\n";
const ENUM_TWO: &str = "pub enum E {\n    A { x: i32, y: i32 },\n    B,\n}\n";
const TO_A: &str = "added field `y` to `E::A`";
const USE: &str = "use crate::a::E::A;\n";
const LET: &str = "fn b(e: X) {\n    if let A { x } = e {}\n}\n";

/// The enum gains a field, and the other side adds `src/b.rs` with `text`.
fn matched(text: &str) -> Vec<File> {
    vec![changed(ENUM, ENUM_TWO), new("src/b.rs", text)]
}

/// [`matched`], with `matches!(args)` in a function after an import of `E`.
fn in_matches(args: &str) -> Vec<File> {
    matched(&call(&format!("matches!({args})")))
}

fn call(expression: &str) -> String {
    format!("use crate::a::E;\n\nfn b(e: X) -> bool {{\n    {expression}\n}}\n")
}

/// Both forms of the pattern: the name of the case, its `src/b.rs`, and the
/// pattern in it.
fn both_forms() -> [(&'static str, String, &'static str); 2] {
    [
        ("import", format!("{USE}\n{LET}"), "A { x }"),
        ("matches!", call("matches!(e, E::A { x: 1 })"), "E::A { x: 1 }"),
    ]
}

/// Every finding, of any kind, when `side` adds the field.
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

/// Exactly one finding, in `path`, in both side orders. `change` ends with the
/// symbol in backticks.
fn assert_found(name: &str, files: &[File], path: &str, change: &str, pattern: &str) {
    assert_parses(name, files);
    let symbol = change.rsplit('`').nth(1).unwrap();
    let them = if change.contains("fields") { "them" } else { "it" };
    for side in SIDES {
        let (s, o) = names(side);
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::MissingField,
            symbol: symbol.into(),
            side: Some(side),
            message: format!(
                "{s} {change}, but {o} added the pattern `{pattern}` without {them} or `..`"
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

const MAIN: &str = "mod a;
mod b;
fn main() {
    b::z();
}
";
const A: &str = "#[derive(Debug)]
pub enum E {
    A { x: u32 },
    B,
}
";
const B: &str = "pub fn z() -> u32 {
    0
}
";
const BY_NAME: &str = "use crate::a::E::A;
pub fn f(e: &crate::a::E) -> u32 {
    if let A { x } = e {
        return *x;
    }
    0
}
";
const IN_MATCHES: &str = "pub fn f(e: &crate::a::E) -> bool {
    matches!(e, crate::a::E::A { x: 1 })
}
";

#[test]
fn the_beads_cases_are_reported_once() {
    for (name, added, pattern) in [
        ("use variant", BY_NAME, "A { x }"),
        ("matches!", IN_MATCHES, "crate::a::E::A { x: 1 }"),
    ] {
        let files = [
            same("src/main.rs", MAIN),
            changed(A, &A.replace("x: u32", "x: u32, y: u32")),
            file("src/b.rs", B, B, &format!("{B}{added}")),
        ];
        assert_found(name, &files, "src/b.rs", TO_A, pattern);
        assert_eq!(
            findings(&files, MergeSide::Theirs)[0].message,
            format!("theirs added field `y` to `E::A`, but ours added the pattern `{pattern}` without it or `..`")
        );
    }
}

#[test]
fn a_variant_imported_by_name_is_reported() {
    for (name, text, pattern) in [
        ("plain", format!("{USE}\n{LET}"), "A { x }"),
        ("after its enum", format!("use crate::a::E;\nuse E::A;\n\n{LET}"), "A { x }"),
        ("list", format!("use crate::a::{{E::{{self, A, B}}, z}};\n\n{LET}"), "A { x }"),
        ("super", format!("use super::a::E::A;\n\n{LET}"), "A { x }"),
        (
            "as",
            format!("use crate::a::E::A as C;\n\n{}", LET.replace("A {", "C {")),
            "C { x }",
        ),
        ("harmless attribute", format!("#[allow(unused_imports)]\n{USE}\n{LET}"), "A { x }"),
        (
            "match",
            format!("{USE}\nfn b(e: X) {{\n    match e {{\n        A {{ x }} => x,\n        _ => 0,\n    }}\n}}\n"),
            "A { x }",
        ),
        (
            "let else",
            format!("{USE}\nfn b(e: X) {{\n    let A {{ x: 1 }} = e else {{ return }};\n}}\n"),
            "A { x: 1 }",
        ),
        ("inline module", format!("#[cfg(test)]\nmod t {{\n{USE}\n{LET}}}\n"), "A { x }"),
        (
            "matches!",
            format!("{USE}\nfn b(e: X) -> bool {{\n    matches!(e, A {{ x }})\n}}\n"),
            "A { x }",
        ),
        (
            "an unrelated local import",
            format!("{USE}\nfn c() {{\n    use crate::c::D;\n}}\n\n{LET}"),
            "A { x }",
        ),
        (
            "a macro in another block",
            format!("{USE}\nfn c() {{\n    mk!(A);\n}}\n\n{LET}"),
            "A { x }",
        ),
    ] {
        assert_found(name, &matched(&text), "src/b.rs", TO_A, pattern);
    }
}

#[test]
fn a_pattern_in_matches_is_reported() {
    for (name, args, pattern) in [
        ("plain", "e, E::A { x }", "E::A { x }"),
        ("value", "e, E::A { x: 1 | 2 }", "E::A { x: 1 | 2 }"),
        ("or", "e, E::B | E::A { x: 1 }", "E::A { x: 1 }"),
        ("or, first", "e, E::A { x: 1 } | E::B", "E::A { x: 1 }"),
        ("nested", "e, Some(E::A { x: 1 })", "E::A { x: 1 }"),
        ("in a tuple", "e, (_, E::A { x: 1 }, _)", "E::A { x: 1 }"),
        ("in a field", "e, Q { e: E::A { x: 1 }, .. }", "E::A { x: 1 }"),
        ("reference", "e, &E::A { x: 1 }", "E::A { x: 1 }"),
        ("captured", "e, v @ E::A { x: 1 }", "E::A { x: 1 }"),
        ("guard", "e, E::A { x } if f(x, 1)", "E::A { x }"),
        ("trailing comma", "e, E::A { x: 1 },", "E::A { x: 1 }"),
        ("comma in the braces", "e, E::A { x, }", "E::A { x, }"),
        ("ref", "e, E::A { ref x }", "E::A { ref x }"),
        ("ref mut", "e, E::A { ref mut x }", "E::A { ref mut x }"),
        ("raw", "e, E::A { r#x }", "E::A { r#x }"),
        ("full path", "e, crate::a::E::A { x }", "crate::a::E::A { x }"),
        ("a call as the value", "f(a, b), E::A { x }", "E::A { x }"),
    ] {
        assert_found(name, &in_matches(args), "src/b.rs", TO_A, pattern);
    }
    for path in ["std::matches", "core::matches", "::std::matches"] {
        let files = matched(&call(&format!("{path}!(e, E::A {{ x }})")));
        assert_found(path, &files, "src/b.rs", TO_A, "E::A { x }");
        // As a statement it defines nothing.
        let files = matched(&call(&format!("{path}!(e, E::A {{ x }});\n    true")));
        assert_found(path, &files, "src/b.rs", TO_A, "E::A { x }");
    }
    let own = "use crate::a::E;\n\nimpl E {\n    fn b(&self) -> bool {\n        matches!(self, Self::A { x: 1 })\n    }\n}\n";
    assert_found("Self", &matched(own), "src/b.rs", TO_A, "Self::A { x: 1 }");
}

#[test]
fn a_struct_in_matches_is_reported() {
    let old = "pub struct P {\n    pub x: i32,\n}\n";
    let grown = old.replace("}", "    pub y: i32,\n}");
    let text = "use crate::a::P;\n\nfn b(p: P) -> bool {\n    matches!(p, P { x: 1 })\n}\n";
    let files = [changed(old, &grown), new("src/b.rs", text)];
    assert_found("struct", &files, "src/b.rs", "added field `y` to `P`", "P { x: 1 }");
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn a_pattern_with_a_rest_is_not_reported() {
    no_finding(vec![
        ("import", matched(&format!("{USE}\n{LET}").replace("{ x }", "{ x, .. }"))),
        ("import, only the rest", matched(&format!("{USE}\n{LET}").replace("{ x }", "{ .. }"))),
        ("matches!", in_matches("e, E::A { x, .. }")),
        ("matches!, value", in_matches("e, E::A { x: 1, .. }")),
        ("matches!, only the rest", in_matches("e, E::A { .. }")),
        ("matches!, nested", in_matches("e, Some(E::A { x: 1, .. })")),
    ]);
}

#[test]
fn a_matches_macro_of_its_own_is_not_read() {
    let text = call("matches!(e, E::A { x })");
    let own = "macro_rules! matches {\n    ($($t:tt)*) => { true };\n}\n";
    let with = |path, other: &str| [matched(&text), vec![same(path, other)]].concat();
    no_finding(vec![
        ("same file", matched(&format!("{own}\n{text}"))),
        ("another file", with("src/lib.rs", own)),
        ("imported", matched(&format!("use other::matches;\n{text}"))),
        ("imported in a list", matched(&format!("use other::{{y, matches}};\n{text}"))),
        ("imported as", matched(&format!("use other::y as matches;\n{text}"))),
        ("another path", matched(&text.replace("matches!", "other::matches!"))),
        ("another name", matched(&text.replace("matches!", "my_matches!"))),
    ]);
    let broken = [matched(&text), vec![same("src/c.rs", &format!("{own}fn (\n"))]].concat();
    let unrelated = [matched(&text), vec![same("src/c.rs", "fn (\n")]].concat();
    for side in SIDES {
        assert_eq!(findings(&broken, side), [], "unreadable file ({side:?})");
        assert_eq!(findings(&unrelated, side).len(), 1, "{side:?}");
    }
}

#[test]
fn a_name_that_may_be_something_else_is_not_reported() {
    let top = |item: &str| matched(&format!("{USE}{item}\n{LET}"));
    let within = |statement: &str| {
        matched(&format!("{USE}\nfn b(e: X) {{\n    {statement}\n    if let A {{ x }} = e {{}}\n}}\n"))
    };
    no_finding(vec![
        ("struct", top("mod m {\n    struct A {\n        x: i32,\n    }\n}\n")),
        ("fn", top("fn A() {}\n")),
        ("const", top("mod m {\n    const A: i32 = 1;\n}\n")),
        ("module", top("mod m {\n    mod A {}\n}\n")),
        ("macro_rules!", top("macro_rules! A {\n    () => {};\n}\n")),
        ("type parameter", top("fn c<A>(a: A) {}\n")),
        ("associated type", top("trait T {\n    type A;\n}\n")),
        ("extern crate", top("mod m {\n    extern crate z as A;\n}\n")),
        ("a second use", top("use crate::c::F::A;\n")),
        ("a second use elsewhere", top("mod m {\n    use crate::c::F::A;\n}\n")),
        ("use in another module", matched(&format!("mod m {{\n    {USE}}}\n\n{LET}"))),
        ("use around the module", matched(&format!("{USE}\nmod m {{\n{LET}}}\n"))),
        ("use seen by super::*", matched(&format!("{USE}\nmod m {{\nuse super::*;\n\n{LET}}}\n"))),
        ("cfg", matched(&format!("#[cfg(unix)]\n{USE}\n{LET}"))),
        ("an unknown attribute", matched(&format!("#[rewrite]\n{USE}\n{LET}"))),
        ("local struct", within("struct A {\n        x: i32,\n    }")),
        ("local use", within("use crate::c::F::A;")),
        ("local glob", within("use crate::c::F::*;")),
        ("local macro", within("mk!(A);")),
        (
            "only a local use",
            matched("fn b(e: X) {\n    use crate::a::E::A;\n    if let A { x } = e {}\n}\n"),
        ),
        ("glob", matched(&format!("use crate::a::E::*;\n\n{LET}"))),
        ("another crate's", matched(&format!("use other::E::A;\n\n{LET}"))),
        ("another enum's", matched(&format!("use crate::c::E::A;\n\n{LET}"))),
        (
            "another enum of the file",
            matched(&format!("use crate::a::E as F;\nuse F::A;\n\nmod m {{\n    enum F {{\n        C,\n    }}\n}}\n\n{LET}")),
        ),
        ("another variant", matched(&format!("use crate::a::E::B as A;\n\n{LET}"))),
        ("no use", matched(&format!("use crate::a::E;\n\n{LET}"))),
    ]);
}

#[test]
fn an_unclear_matches_is_not_reported() {
    let whole = |expression: &str| matched(&call(expression));
    no_finding(vec![
        ("in the value", in_matches("E::A { x }, E::B")),
        ("in the guard", in_matches("e, v if f(E::A { x })")),
        ("in the guard's match", in_matches("e, v if match v { E::A { x } => true }")),
        ("a comma in the value", in_matches("f::<A, B>(e), E::A { x }")),
        ("generic arguments", in_matches("e, E::<u8>::A { x }")),
        ("inside another macro", whole("assert!(matches!(e, E::A { x }));\n    true")),
        ("a macro in the pattern", in_matches("e, E::A { x } | m!(1)")),
        ("a const block", in_matches("e, (E::A { x }, const { 1 })")),
        ("nothing", whole("matches!(E::A);\n    matches!()")),
        ("only a value", in_matches("e")),
        ("a numbered field", in_matches("e, E::A { 0: x }")),
        ("a tuple", in_matches("e, E::A(x)")),
        ("another crate's", in_matches("e, ::a::E::A { x }")),
        ("another variant", in_matches("e, E::C { x }")),
        (
            "macro_rules!",
            matched("use crate::a::E;\n\nmacro_rules! m {\n    ($e:expr) => {\n        matches!($e, E::A { x })\n    };\n}\n"),
        ),
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    for (name, text, pattern) in both_forms() {
        let enum_changed = || changed(ENUM, ENUM_TWO);
        let on_changing = |path| file(path, "", &text, "");
        let listed = text.replace("{ x", "{ y: 2, x");
        for (what, files) in [
            ("all on one side", vec![enum_changed(), on_changing("src/b.rs")]),
            ("only the pattern", vec![same("src/a.rs", ENUM), new("src/b.rs", &text)]),
            ("in base", vec![enum_changed(), same("src/b.rs", &text)]),
            (
                "the changing side is broken",
                [matched(&text), vec![on_changing("src/c.rs")]].concat(),
            ),
            ("already listed", matched(&listed)),
            ("never fitted", matched(&text.replace("{ x", "{ w"))),
            (
                "both sides added it",
                vec![file("src/a.rs", ENUM, ENUM_TWO, ENUM_TWO), new("src/b.rs", &text)],
            ),
        ] {
            no_finding(vec![(&format!("{name}: {what}"), files)]);
        }
        assert_found(name, &matched(&text), "src/b.rs", TO_A, pattern);
    }
}
