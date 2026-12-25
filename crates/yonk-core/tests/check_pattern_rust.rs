//! A Rust struct or variant that one side gives a field, and a pattern without
//! that field or `..` that the other side adds (bead yonk-1lp83.105).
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

const LIB: &str = "pub mod a;\npub mod b;\n";
const EMPTY: &str = "pub fn z() {}\n";
const ONE: &str = "pub struct P {\n    pub x: i32,\n}\n";
const TWO: &str = "pub struct P {\n    pub x: i32,\n    pub y: i32,\n}\n";
const ENUM: &str = "pub enum E {\n    A { x: i32 },\n    B,\n}\n";
const ENUM_TWO: &str = "pub enum E {\n    A { x: i32, y: i32 },\n    B,\n}\n";
const LET: &str = "use crate::a::P;

pub fn z(p: P) -> i32 {
    let P { x } = p;
    x
}
";
const MATCH: &str = "use crate::a::E;

pub fn z(e: E) -> i32 {
    match e {
        E::A { x } => x,
        E::B => 0,
    }
}
";
const TO_P: &str = "added field `y` to `P`";
const TO_A: &str = "added field `y` to `E::A`";

/// The bead's struct, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![changed(ONE, TWO), new("src/b.rs", text)]
}

/// [`used`], after an import of `P`.
fn imported(text: &str) -> Vec<File> {
    used(&format!("use crate::a::P;\n\n{text}"))
}

/// The bead's enum, and `text` in a new `src/b.rs`.
fn matched(text: &str) -> Vec<File> {
    vec![changed(ENUM, ENUM_TWO), new("src/b.rs", text)]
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

#[test]
fn the_beads_cases_are_reported_once() {
    let case = |old, new, text| {
        vec![
            same("src/lib.rs", LIB),
            changed(old, new),
            file("src/b.rs", EMPTY, EMPTY, text),
        ]
    };
    let files = case(ONE, TWO, LET);
    assert_found("struct", &files, "src/b.rs", TO_P, "P { x }");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs added field `y` to `P`, but ours added the pattern `P { x }` without it or `..`"
    );
    let files = case(ENUM, ENUM_TWO, MATCH);
    assert_found("variant", &files, "src/b.rs", TO_A, "E::A { x }");
}

#[test]
fn every_path_to_the_type_is_reported() {
    for (name, text, pattern) in [
        (
            "full path",
            "fn b(p: X) {\n    let crate::a::P { x } = p;\n}\n",
            "crate::a::P { x }",
        ),
        (
            "super",
            "fn b(p: X) {\n    let super::a::P { x } = p;\n}\n",
            "super::a::P { x }",
        ),
        (
            "as",
            "use crate::a::P as Q;\n\nfn b(p: Q) {\n    let Q { x } = p;\n}\n",
            "Q { x }",
        ),
        (
            "module",
            "mod tests {\n    use crate::a::P;\n\n    fn b(p: P) {\n        let P { x } = p;\n    }\n}\n",
            "P { x }",
        ),
        (
            "Self",
            "use crate::a::P;\n\nimpl P {\n    fn b(self) {\n        let Self { x } = self;\n    }\n}\n",
            "Self { x }",
        ),
    ] {
        assert_found(name, &used(text), "src/b.rs", TO_P, pattern);
    }
    for (name, text, pattern) in [
        (
            "full path",
            "fn b(e: X) {\n    if let crate::a::E::A { x } = e {}\n}\n",
            "crate::a::E::A { x }",
        ),
        (
            "Self",
            "use crate::a::E;\n\nimpl E {\n    fn b(self) {\n        if let Self::A { x } = self {}\n    }\n}\n",
            "Self::A { x }",
        ),
        (
            "let else",
            "use crate::a::E;\n\nfn b(e: E) {\n    let E::A { x } = e else { return };\n}\n",
            "E::A { x }",
        ),
        (
            "a glob of variants elsewhere",
            "use crate::a::E;\n\nfn b(e: E) {\n    if let E::A { x } = e {}\n}\n\nfn c() {\n    use crate::c::F::*;\n}\n",
            "E::A { x }",
        ),
    ] {
        assert_found(name, &matched(text), "src/b.rs", TO_A, pattern);
    }
}

#[test]
fn every_kind_of_pattern_is_reported() {
    for (name, text, pattern) in [
        ("value", "fn b(p: P) {\n    if let P { x: 0 } = p {}\n}\n", "P { x: 0 }"),
        ("ref", "fn b(p: P) {\n    let P { ref x } = p;\n}\n", "P { ref x }"),
        ("raw", "fn b(p: P) {\n    let P { r#x } = p;\n}\n", "P { r#x }"),
        ("parameter", "fn b(P { x }: P) {}\n", "P { x }"),
        ("closure", "fn b() {\n    c(|P { x }| x);\n}\n", "P { x }"),
        (
            "nested",
            "fn b(p: Option<P>) {\n    if let Some(P { x }) = p {}\n}\n",
            "P { x }",
        ),
        (
            "two, over lines",
            "fn b(p: P) {\n    let P {\n        x,\n    } = p;\n}\n\nfn c(P { x }: P) {}\n",
            "P { x, }",
        ),
    ] {
        assert_found(name, &imported(text), "src/b.rs", TO_P, pattern);
    }
}

#[test]
fn a_pattern_in_the_types_own_file_is_reported() {
    let rest = "\nfn pad() {\n    one();\n    two();\n}\n";
    let base = format!("{ONE}{rest}");
    let using = format!("{base}\nfn b(P {{ x }}: P) {{}}\n");
    let a = file("src/a.rs", &base, &format!("{TWO}{rest}"), &using);
    assert_found("own file", &[a], "src/a.rs", TO_P, "P { x }");
}

#[test]
fn every_added_field_is_named() {
    let three = TWO.replace("}", "    pub z: i32,\n}");
    let files = [changed(ONE, &three), new("src/b.rs", LET)];
    let change = "added fields `y`, `z` to `P`";
    assert_found("two fields", &files, "src/b.rs", change, "P { x }");

    let files = [
        changed("pub struct P {}\n", "pub struct P {\n    pub y: i32,\n}\n"),
        new("src/b.rs", "use crate::a::P;\n\nfn b(P {}: P) {}\n"),
    ];
    assert_found("no field before", &files, "src/b.rs", TO_P, "P {}");
}

#[test]
fn each_side_may_add_a_field() {
    let fields = |list: &[&str]| {
        let lines: String = list.iter().map(|f| format!("    pub {f}: i32,\n")).collect();
        format!("pub struct P {{\n{lines}}}\n")
    };
    let base = fields(&["m", "n", "o"]);
    let left = fields(&["a", "m", "n", "o"]);
    let right = fields(&["m", "n", "o", "z"]);
    let text = |list: &str| format!("use crate::a::P;\n\nfn b(P {{ {list} }}: P) {{}}\n");
    let files = [
        file("src/a.rs", &base, &left, &right),
        file("src/b.rs", "", &text("a, m, n, o"), ""),
        new("src/c.rs", &text("m, n, o, z")),
    ];
    assert_parses("both", &files);
    for side in SIDES {
        let (s, o) = names(side);
        let mut found: Vec<_> = findings(&files, side)
            .into_iter()
            .map(|f| (f.path.unwrap(), f.side.unwrap(), f.message))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let message = |s: &str, field: &str, o: &str, list: &str| {
            format!("{s} added field `{field}` to `P`, but {o} added the pattern `P {{ {list} }}` without it or `..`")
        };
        let other = SIDES[usize::from(side == SIDES[0])];
        let want = [
            ("src/b.rs".to_string(), other, message(o, "z", s, "a, m, n, o")),
            ("src/c.rs".to_string(), side, message(s, "a", o, "m, n, o, z")),
        ];
        assert_eq!(found, want, "{side:?}");
    }
}

#[test]
fn a_pattern_the_changing_side_fixed_is_no_old_pattern() {
    let fixed = LET.replace("{ x }", "{ x, y }");
    let files = [used(LET), vec![file("src/c.rs", LET, &fixed, LET)]].concat();
    assert_found("fixed", &files, "src/b.rs", TO_P, "P { x }");
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn a_pattern_with_a_rest_is_not_reported() {
    no_finding(vec![
        ("struct", used(&LET.replace("{ x }", "{ x, .. }"))),
        ("variant", matched(&MATCH.replace("{ x }", "{ x, .. }"))),
        ("only the rest", matched(&MATCH.replace("{ x } => x", "{ .. } => 1"))),
    ]);
}

#[test]
fn a_type_defined_twice_is_not_reported() {
    let twice = format!("pub mod old {{\n    pub struct P {{\n        pub x: i32,\n    }}\n}}\n\n{ONE}");
    let variants = |second: &str| {
        format!("pub enum E {{\n    #[cfg(unix)]\n    A {{ x: i32 }},\n    B,\n    #[cfg(windows)]\n    {second},\n}}\n")
    };
    let plain = |second: &str| format!("pub enum E {{\n    A {{ x: i32 }},\n    B,\n    {second},\n}}\n");
    no_finding(vec![
        (
            "in one file",
            vec![changed(&twice, &twice.replace(ONE, TWO)), new("src/b.rs", LET)],
        ),
        (
            "in another file",
            [used(LET), vec![same("src/c.rs", ONE)]].concat(),
        ),
        (
            "a variant under cfg",
            vec![
                changed(&variants("A { x: i32 }"), &variants("A { x: i32, y: i32 }")),
                new("src/b.rs", MATCH),
            ],
        ),
        (
            "a variant",
            vec![
                changed(&plain("A { x: i32 }"), &plain("A { x: i32, y: i32 }")),
                new("src/b.rs", MATCH),
            ],
        ),
    ]);
}

#[test]
fn a_type_under_cfg_is_not_reported() {
    let under = |line: &str| {
        let a = changed(&format!("{line}\n{ONE}"), &format!("{line}\n{TWO}"));
        vec![a, new("src/b.rs", LET)]
    };
    let module = |line: &str, inner: &str, ty: &str| format!("{line}pub mod m {{\n{inner}{ty}}}\n");
    let in_module = |line: &str, inner: &str| {
        vec![
            changed(&module(line, inner, ONE), &module(line, inner, TWO)),
            new("src/b.rs", &LET.replace("a::P", "a::m::P")),
        ]
    };
    let cfg_y = TWO.replace("    pub y", "    #[cfg(unix)]\n    pub y");
    let cfg_attr = TWO.replace("    pub y", "    #[cfg_attr(unix, cfg(a))]\n    pub y");
    let variant = |text: &str| text.replace("    A", "    #[cfg(unix)]\n    A");
    no_finding(vec![
        ("the type", under("#[cfg(unix)]")),
        ("an unknown macro", under("#[rewrite]")),
        ("the file", under("#![cfg(unix)]")),
        ("the module", in_module("#[cfg(unix)]\n", "")),
        ("inside the module", in_module("", "#![cfg(unix)]\n")),
        ("the field", vec![changed(ONE, &cfg_y), new("src/b.rs", LET)]),
        ("cfg_attr", vec![changed(ONE, &cfg_attr), new("src/b.rs", LET)]),
        (
            "the variant",
            vec![
                changed(&variant(ENUM), &variant(ENUM_TWO)),
                new("src/b.rs", MATCH),
            ],
        ),
        (
            "a variant's field",
            vec![
                changed(ENUM, &ENUM_TWO.replace("y: i32", "#[cfg(unix)] y: i32")),
                new("src/b.rs", MATCH),
            ],
        ),
    ]);
    // The same places, without the `cfg`.
    let derive = under("#[derive(Clone)]");
    assert_found("derive", &derive, "src/b.rs", TO_P, "P { x }");
    let plain = in_module("", "#![allow(dead_code)]\n");
    assert_found("module", &plain, "src/b.rs", TO_P, "P { x }");
}

#[test]
fn a_type_reached_indirectly_is_not_reported() {
    let from = |path: &str| LET.replace("crate::a::P", path);
    let with = |c: &str, text: &str| [used(text), vec![same("src/c.rs", c)]].concat();
    no_finding(vec![
        (
            "own alias",
            used("type Q = crate::a::P;\n\nfn b(p: Q) {\n    let Q { x } = p;\n}\n"),
        ),
        (
            "an alias",
            with(
                "pub type Q = crate::a::P;\n",
                "use crate::c::Q;\n\nfn b(Q { x }: Q) {}\n",
            ),
        ),
        ("a glob", used(&from("crate::a::*"))),
        ("a re-export", with("pub use crate::a::P;\n", &from("crate::c::P"))),
        (
            "a re-exported glob",
            with("pub use crate::a::*;\n", &from("crate::c::P")),
        ),
    ]);
}

/// A type and a pattern in one file, the pattern in a module of its own.
fn in_child(old: &str, new: &str, child: &str) -> Vec<File> {
    let using = format!("{old}\npub mod t {{\n{child}}}\n");
    vec![file("src/a.rs", old, new, &using)]
}

const MAKE: &str = "    macro_rules! mk { ($n:ident) => { pub struct $n { pub x: i32 } } }\n";
const MAKE_ENUM: &str = "    macro_rules! mk { ($n:ident) => { pub enum $n { A { x: i32 } } } }\n";

#[test]
fn a_type_reached_through_super_glob_is_not_reported() {
    let b = "    pub fn b(P { x }: P) {}\n";
    let own = "    impl P {\n        fn b(self) {\n            let Self { x } = self;\n        }\n    }\n";
    let e = "    pub fn b(e: E) {\n        if let E::A { x } = e {}\n    }\n";
    let p = |head: &str, body: &str| in_child(ONE, TWO, &format!("{head}{body}"));
    let v = |head: &str| in_child(ENUM, ENUM_TWO, &format!("{head}{e}"));
    let glob = "    use super::*;\n";
    no_finding(vec![
        ("struct", p(glob, b)),
        ("struct in a list", p("    use super::{*};\n", b)),
        ("struct by Self", p(glob, own)),
        ("struct, macro", p(&format!("{glob}{MAKE}    mk!(P);\n"), b)),
        ("enum", v(glob)),
        ("enum, macro", v(&format!("{glob}{MAKE_ENUM}    mk!(E);\n"))),
    ]);
    // A plain import shadows the glob, whatever a macro next to it defines.
    for (name, head) in [
        ("import", "    use super::P;\n".to_string()),
        ("import and glob", format!("{glob}    use super::P;\n")),
        ("import and macro", format!("    use super::P;\n{MAKE}    mk!(Q);\n")),
    ] {
        assert_found(name, &p(&head, b), "src/a.rs", TO_P, "P { x }");
    }
}

#[test]
fn a_name_a_local_macro_may_define_is_not_reported() {
    let p = |body: &str| imported(&format!("{MAKE}\nfn b(p: X) {{\n{body}}}\n"));
    let pattern = "    let P { x } = p;\n";
    no_finding(vec![
        ("before", p(&format!("    mk!(P);\n{pattern}"))),
        ("after", p(&format!("{pattern}    mk!(P);\n"))),
        ("braces", p(&format!("    mk! {{ P }}\n{pattern}"))),
        ("no name in the call", p(&format!("    make_types!();\n{pattern}"))),
        ("outer block", p(&format!("    mk!(P);\n    if c() {{\n    {pattern}    }}\n"))),
        (
            "enum",
            matched(&format!(
                "use crate::a::E;\n\n{MAKE_ENUM}\nfn b(e: X) {{\n    mk!(E);\n    if let E::A {{ x }} = e {{}}\n}}\n"
            )),
        ),
        (
            "around an impl",
            p("    mk!(P);\n    impl P {\n        fn c(self) {\n            let Self { x } = self;\n        }\n    }\n"),
        ),
    ]);
    for (name, body, shown) in [
        ("println!", format!("{pattern}    println!(\"{{x}}\");\n"), "P { x }"),
        ("a macro's value", format!("    let q = mk!(P);\n{pattern}"), "P { x }"),
        ("another block", format!("    {{\n        mk!(P);\n    }}\n{pattern}"), "P { x }"),
        (
            "a full path",
            "    mk!(P);\n    let crate::a::P { x } = p;\n".to_string(),
            "crate::a::P { x }",
        ),
    ] {
        assert_found(name, &p(&body), "src/b.rs", TO_P, shown);
    }
    let own = imported("impl P {\n    fn b(self) {\n        log!(1);\n        let Self { x } = self;\n    }\n}\n");
    assert_found("Self", &own, "src/b.rs", TO_P, "Self { x }");
}

#[test]
fn a_pattern_in_a_macro_is_reported_only_in_matches() {
    let files = matched("use crate::a::E;\n\nfn b(e: E) -> bool {\n    matches!(e, E::A { x })\n}\n");
    assert_found("matches!", &files, "src/b.rs", TO_A, "E::A { x }");
    no_finding(vec![(
        "macro_rules!",
        matched("use crate::a::E;\n\nmacro_rules! m {\n    ($e:expr) => {\n        if let E::A { x } = $e {}\n    };\n}\n"),
    )]);
}

#[test]
fn another_type_of_that_name_is_not_reported() {
    let union = |t: &str| t.replace("struct", "union");
    let body = "fn b(p: P) {\n    let P { x } = p;\n}\n";
    no_finding(vec![
        (
            "a union",
            vec![changed(&union(ONE), &union(TWO)), new("src/b.rs", LET)],
        ),
        ("another crate's", used(&LET.replace("crate::a", "other"))),
        ("another path", used(&LET.replace("crate::a", "crate::c"))),
        ("no import", used(body)),
        ("own struct", used(&format!("struct P {{\n    x: i32,\n}}\n\n{body}"))),
        (
            "local struct",
            imported("fn b() {\n    struct P {\n        x: i32,\n    }\n    let P { x } = c();\n}\n"),
        ),
        (
            "local variant",
            imported("fn b(f: F) {\n    use crate::c::F::*;\n    if let P { x } = f {}\n}\n"),
        ),
        (
            "local variant by name",
            imported("fn b(f: F) {\n    use crate::c::F::P;\n    if let P { x } = f {}\n}\n"),
        ),
        (
            "local enum with the alias's name",
            matched("use crate::a::E as F;\n\nfn b() {\n    enum F {\n        A { x: i32 },\n    }\n    if let F::A { x } = c() {}\n}\n"),
        ),
        (
            "another variant",
            matched("use crate::a::E;\nuse crate::c::F;\n\nfn b(f: F) {\n    if let F::A { x } = f {}\n}\n"),
        ),
        (
            "another workspace crate",
            vec![file("x/src/a.rs", ONE, TWO, ONE), new("y/src/b.rs", LET)],
        ),
    ]);
}

#[test]
fn a_local_import_of_a_module_is_not_followed() {
    let lib = |ty: &str| format!("pub mod a {{\n{ty}}}\n");
    let using = |import: &str| {
        format!(
            "{}\nfn b() {{\n{import}    let a::P {{ x }} = c();\n}}\n",
            lib(ONE)
        )
    };
    let files = |import: &str| [file("src/lib.rs", &lib(ONE), &lib(TWO), &using(import))];
    assert_found("no import", &files(""), "src/lib.rs", TO_P, "a::P { x }");
    no_finding(vec![
        ("by name", files("    use other::a;\n").to_vec()),
        ("by a glob", files("    use other::*;\n").to_vec()),
    ]);
}

#[test]
fn a_moved_module_is_not_reported() {
    let root = |text: &str| [used(LET), vec![same("src/lib.rs", text)]].concat();
    no_finding(vec![
        ("path", root("#[path = \"z.rs\"]\nmod a;\nmod b;\n")),
        (
            "path in a cfg_attr",
            root("#[cfg_attr(unix, path = \"z.rs\")]\nmod a;\nmod b;\n"),
        ),
    ]);
}

#[test]
fn a_file_that_cannot_be_read_hides_only_what_it_mentions() {
    let with = |text: &str| [used(LET), vec![same("src/c.rs", text)]].concat();
    for side in SIDES {
        for text in ["pub struct P { x: i32 } fn (\n", "#[path = \"z.rs\"] mod a; fn (\n"] {
            assert_eq!(findings(&with(text), side), [], "{text} ({side:?})");
        }
        assert_eq!(findings(&with("fn (\n"), side).len(), 1, "{side:?}");
    }
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let on_changing = |path, text: &str| file(path, "", text, "");
    let rest = "\nfn pad() {\n    one();\n    two();\n}\n";
    let grown = format!("{LET}{rest}");
    no_finding(vec![
        (
            "all on one side",
            vec![changed(ONE, TWO), on_changing("src/b.rs", LET)],
        ),
        ("only the field", vec![changed(ONE, TWO)]),
        (
            "only the pattern",
            vec![same("src/a.rs", ONE), new("src/b.rs", LET)],
        ),
        (
            "in base",
            vec![changed(ONE, TWO), same("src/b.rs", LET)],
        ),
        (
            "in base, another edit",
            vec![
                changed(ONE, TWO),
                file("src/b.rs", &grown, &grown, &grown.replace("two", "three")),
            ],
        ),
        (
            "the changing side is broken",
            [used(LET), vec![on_changing("src/c.rs", LET)]].concat(),
        ),
        ("never fitted", used(&LET.replace("{ x }", "{ w }"))),
        ("already lists it", used(&LET.replace("{ x }", "{ x, y }"))),
        (
            "both sides added it",
            vec![file("src/a.rs", ONE, TWO, TWO), new("src/b.rs", LET)],
        ),
    ]);
}
