//! A Rust type whose generic parameters one side changes, and a use through an
//! imported module (`use crate::a; a::S<i32>`) that the other side adds (bead
//! yonk-1lp83.121).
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

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_case_is_reported_once() {
    let files = [
        same("src/lib.rs", "pub mod a;\npub mod b;\n"),
        changed(
            "pub struct S<T> {\n    pub t: T,\n}\n",
            "pub struct S<T, U> {\n    pub t: T,\n    pub u: U,\n}\n",
        ),
        file(
            "src/b.rs",
            "pub fn z() {}\n",
            "pub fn z() {}\n",
            "use crate::a;\n\npub fn z(s: a::S<i32>) -> i32 {\n    s.t\n}\n",
        ),
    ];
    assert_found("bead", &files, "src/b.rs", SECOND, "a::S<i32>");
    for (side, want) in [
        (
            MergeSide::Ours,
            "ours gave `S` a second type parameter, but theirs added `a::S<i32>`",
        ),
        (
            MergeSide::Theirs,
            "theirs gave `S` a second type parameter, but ours added `a::S<i32>`",
        ),
    ] {
        assert_eq!(findings(&files, side)[0].message, want);
    }
}

#[test]
fn every_plain_import_of_the_module_is_followed() {
    let b = "fn b(s: a::S<i32>) {}\n";
    for (name, text, added) in [
        ("super", format!("use super::a;\n\n{b}"), "a::S<i32>"),
        ("list", format!("use crate::{{a, c}};\n\n{b}"), "a::S<i32>"),
        ("self", format!("use crate::a::{{self}};\n\n{b}"), "a::S<i32>"),
        ("raw", format!("use crate::r#a;\n\n{b}"), "a::S<i32>"),
        (
            "harmless attribute",
            format!("#[allow(unused_imports)]\nuse crate::a;\n\n{b}"),
            "a::S<i32>",
        ),
        (
            "alias",
            "use crate::a as m;\n\nfn b(s: m::S<i32>) {}\n".into(),
            "m::S<i32>",
        ),
        (
            "inline module",
            format!("mod tests {{\n    use crate::a;\n\n    {b}}}\n"),
            "a::S<i32>",
        ),
        (
            "turbofish",
            "use crate::a;\n\nfn b() {\n    a::S::<i32>::new();\n}\n".into(),
            "a::S::<i32>",
        ),
        (
            "a glob next to it",
            format!("use crate::a;\nuse other::*;\n\n{b}"),
            "a::S<i32>",
        ),
    ] {
        assert_found(name, &used(&text), "src/b.rs", SECOND, added);
    }
}

#[test]
fn a_nested_module_is_followed() {
    let files = [
        file("src/x/y.rs", ONE, TWO, ONE),
        new("src/b.rs", "use crate::x::y;\n\nfn b(s: y::S<i32>) {}\n"),
    ];
    assert_found("nested", &files, "src/b.rs", SECOND, "y::S<i32>");
}

#[test]
fn an_import_in_another_module_does_not_hide_a_declared_one() {
    let base = "mod a;\n\nmod tests {\n    use super::a;\n}\n";
    let using = format!("{base}\nfn b(s: a::S<i32>) {{}}\n");
    let files = [changed(ONE, TWO), file("src/lib.rs", base, base, &using)];
    assert_found("declared", &files, "src/lib.rs", SECOND, "a::S<i32>");
}

// ---------------------------------------------------------------- Do not flag

const USE: &str = "use crate::a;\n\npub fn b(s: a::S<i32>) {}\n";

#[test]
fn a_parameter_with_a_default_is_not_reported() {
    let default = changed(ONE, "pub struct S<T, U = u8>(pub T, pub U);\n");
    let constant = changed(ONE, "pub struct S<T, const N: usize = 1>(pub [T; N]);\n");
    no_finding(vec![
        ("type", vec![default, new("src/b.rs", USE)]),
        ("constant", vec![constant, new("src/b.rs", USE)]),
    ]);
}

#[test]
fn a_module_name_bound_twice_is_not_reported() {
    let local = "fn b() {\n    use other::a;\n    let s: a::S<i32> = c();\n}\n";
    let root = "mod a;\n";
    no_finding(vec![
        ("in a function", used(&format!("use crate::a;\n\n{local}"))),
        (
            "in a function, declared",
            vec![
                changed(ONE, TWO),
                file("src/lib.rs", root, root, &format!("{root}\n{local}")),
            ],
        ),
        (
            "in two modules",
            used(&format!("{USE}\nmod tests {{\n    use crate::a;\n}}\n")),
        ),
        (
            "by cfg",
            used(&format!(
                "#[cfg(unix)]\nuse crate::a;\n#[cfg(not(unix))]\nuse other::a;\n\n{}",
                "fn b(s: a::S<i32>) {}\n"
            )),
        ),
        ("extern crate", used(&format!("extern crate z as a;\n{USE}"))),
        (
            "local module",
            used("use crate::a;\n\nfn b() {\n    mod a {}\n    let s: a::S<i32> = c();\n}\n"),
        ),
        (
            "type parameter",
            used("use crate::a;\n\nfn b<a>(s: a::S<i32>) {}\n"),
        ),
    ]);
}

#[test]
fn a_glob_or_a_re_export_is_not_reported() {
    let b = "fn b(s: a::S<i32>) {}\n";
    no_finding(vec![
        ("glob", used(&format!("use crate::*;\n\n{b}"))),
        (
            "glob in the function",
            used("use crate::a;\n\nfn b() {\n    use other::*;\n    let s: a::S<i32> = c();\n}\n"),
        ),
        (
            "through a re-export",
            [
                used(&format!("use crate::c::a;\n\n{b}")),
                vec![same("src/c.rs", "pub use crate::a;\n")],
            ]
            .concat(),
        ),
        ("is a re-export", used(&format!("pub use crate::a;\n\n{b}"))),
    ]);
}

#[test]
fn an_unclear_or_other_module_is_not_reported() {
    let b = "fn b(s: a::S<i32>) {}\n";
    no_finding(vec![
        ("other crate", used(&format!("use other::a;\n\n{b}"))),
        (
            "imported in another module",
            used(&format!("mod tests {{\n    use crate::a;\n}}\n\n{b}")),
        ),
        (
            "imported in the outer module",
            used(&format!("use crate::a;\n\nmod tests {{\n    {b}}}\n")),
        ),
        (
            "imported in a function",
            used("fn b() {\n    use crate::a;\n    let s: a::S<i32> = c();\n}\n"),
        ),
        ("cfg", used(&format!("#[cfg(unix)]\nuse crate::a;\n\n{b}"))),
        (
            "an import of an import",
            used("use crate::a;\nuse a as m;\n\nfn b(s: m::S<i32>) {}\n"),
        ),
        ("through self", used("use crate::a;\n\nfn b(s: self::a::S<i32>) {}\n")),
        ("the type itself", used(&format!("use crate::a::S as a;\n\n{b}"))),
        ("fits the new type", used(&USE.replace("i32", "i32, u8"))),
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let twice = format!("use other::a;\n{USE}");
    let through = USE.replace("crate::a", "crate::c::a");
    no_finding(vec![
        (
            "all on one side",
            vec![changed(ONE, TWO), file("src/b.rs", "", USE, "")],
        ),
        ("only the use", vec![same("src/a.rs", ONE), new("src/b.rs", USE)]),
        (
            "used in base",
            vec![changed(ONE, TWO), same("src/b.rs", USE)],
        ),
        (
            "the changing side is broken",
            [used(USE), vec![file("src/c.rs", "", USE, "")]].concat(),
        ),
        (
            "the using side only made it clear",
            vec![changed(ONE, TWO), file("src/b.rs", &twice, &twice, USE)],
        ),
        (
            "the using side only dropped a re-export",
            vec![
                changed(ONE, TWO),
                same("src/c.rs", "pub use crate::a;\n"),
                file("src/b.rs", &through, &through, USE),
            ],
        ),
    ]);
}

#[test]
fn another_crates_type_does_not_hide_a_finding() {
    let other = USE.replace("crate::a", "other::a");
    let files = [used(USE), vec![same("src/c.rs", &other)]].concat();
    assert_found("other crate", &files, "src/b.rs", SECOND, "a::S<i32>");
}

/// `src/c.rs`, which the changing side also edits, uses another `S`, that of
/// `mod a` in `src/o.rs`. No side changes `src/o.rs`, so the check never sees it
/// and can't tell the two types apart.
#[test]
fn an_unclear_use_on_the_changing_side_does_not_hide_a_finding() {
    let c = "use crate::o::a;\n\npub fn y(_s: a::S<i32>) {}\n";
    let edited = format!("{c}\npub fn unrelated() {{}}\n");
    for (name, b, added) in [
        (
            "full path",
            "pub fn z(s: crate::a::S<i32>) {}\n",
            "crate::a::S<i32>",
        ),
        ("imported module", USE, "a::S<i32>"),
    ] {
        let files = [used(b), vec![file("src/c.rs", c, &edited, c)]].concat();
        assert_found(name, &files, "src/b.rs", SECOND, added);
    }
}
