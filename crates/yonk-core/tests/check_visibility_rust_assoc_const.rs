//! A Rust associated constant (`K::N`) one side makes private, and a use of it
//! the other side adds from outside its module (bead yonk-1lp83.315). The rest of
//! the check is in `check_visibility_rust.rs` and its neighbours.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that narrows the
/// constant, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrowed: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, narrowed: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(narrowed, using);
    assert_eq!(merged, merge(using, narrowed), "{path}");
    File {
        path,
        base: base.into(),
        narrowed: narrowed.into(),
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

/// Every finding, of any kind, when `side` makes the constant private.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.narrowed, &f.using),
                MergeSide::Theirs => (&f.using, &f.narrowed),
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

fn names(side: MergeSide) -> (&'static str, &'static str) {
    match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    }
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.narrowed, &f.using, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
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

/// `src/a.rs` of the bead's case.
const A: &str =
    "pub struct K;\nimpl K { pub const N: u32 = 1; }\npub fn y() -> u32 { K::N }\n";
const U: &str = "pub fn z() {}\n";
const USE: &str = "pub fn g() -> u32 { crate::a::K::N }\n";
const ENUM: &str = "pub enum K { A, B }\nimpl K { pub const N: u32 = 1; }\n";

/// `src/a.rs`, where the first `from` in `base` becomes `to`.
fn a(base: &str, from: &str, to: &str) -> File {
    assert!(base.contains(from), "{base}");
    file("src/a.rs", base, &base.replacen(from, to, 1), base)
}

/// `src/a.rs` with this text, where one side makes the first constant private.
fn private(base: &str) -> File {
    a(base, "pub const N", "const N")
}

/// `src/u.rs`, where one side adds the bead's use.
fn adds() -> File {
    file("src/u.rs", U, U, &format!("{U}{USE}"))
}

/// The first constant of `base` made private, and the bead's use of it.
fn of(base: &str) -> Vec<File> {
    vec![private(base), adds()]
}

/// The bead's constant made private, and `text` in a new `src/u.rs`.
fn used(text: &str) -> Vec<File> {
    vec![private(A), new("src/u.rs", text)]
}

/// Exactly one finding, for the use in `line` of `src/u.rs`, in both side orders.
fn assert_one(name: &str, files: &[File], line: usize) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = names(side);
        let want = Finding {
            path: Some("src/u.rs".into()),
            kind: FindingKind::BrokenReference,
            symbol: "N".into(),
            side: Some(side),
            message: format!(
                "{s} made associated constant `N` of `K` private to `a`, but {o} added a use of \
                 `crate::a::K::N` (line {line})"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [
        same("src/lib.rs", "pub mod a;\npub mod u;\n"),
        private(A),
        adds(),
    ];
    assert_one("rs-visibility", &files, 2);
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours made associated constant `N` of `K` private to `a`, but theirs added a use of \
         `crate::a::K::N` (line 2)"
    );
}

#[test]
fn every_plain_use_is_reported_with_its_line() {
    for (text, line) in [
        ("use crate::a::K;\nfn h() -> u32 { K::N }\n", 2),
        ("use crate::a::K as Q;\nfn h() -> u32 { Q::N }\n", 2),
        ("use crate::a;\nfn h() -> u32 { a::K::N }\n", 2),
        ("fn h() -> u32 { super::a::K::N }\n", 1),
        ("fn h(x: u32) {\n    match x {\n        crate::a::K::N => {}\n        _ => {}\n    }\n}\n", 3),
        ("fn h(x: [u8; crate::a::K::N]) {}\n", 1),
        ("const M: u32 = crate::a::K::N;\n", 1),
        ("use crate::a::K;\n\nfn g() {}\n\nfn h() {\n    one(\n        K::N,\n    );\n}\n", 7),
        // The first of two.
        ("fn g() {}\nfn h() -> u32 {\n    crate::a::K::N\n        + crate::a::K::N\n}\n", 3),
    ] {
        assert_one(text, &used(text), line);
    }
}

#[test]
fn every_plain_declaration_is_reported() {
    let limited = A.replace("pub const", "pub(crate) const");
    assert_one("from pub(crate)", &[a(&limited, "pub(crate) const", "const"), adds()], 2);
    let raw = A.replace("const N", "const r#N");
    assert_one("raw name", &[a(&raw, "pub const", "const"), adds()], 2);
    for base in [
        ENUM.to_string(),
        A.replace("pub struct", "pub(crate) struct"),
        A.replace("pub struct", "#[derive(Debug, Clone)]\npub struct"),
        A.replace("pub const N", "/// One.\n    #[allow(dead_code)]\n    pub const N"),
        // Constants of the same name elsewhere are others.
        format!("{A}pub struct Z;\nimpl Z {{ pub const N: u32 = 1; }}\n"),
        format!("{A}pub const N: u32 = 1;\n"),
        // A well-known trait has none.
        format!("{A}impl Default for K {{ fn default() -> K {{ K }} }}\n"),
    ] {
        assert_one(&base, &of(&base), 2);
    }
}

#[test]
fn a_use_that_can_still_see_it_is_fine() {
    let within = |added: &str| {
        let base = format!("{A}\npub fn keep() {{}}\n");
        let using = format!("{base}\n{added}\n");
        let narrowed = base.replace("pub const", "const");
        vec![file("src/a.rs", &base, &narrowed, &using)]
    };
    let limited = |to: &str| a(A, "pub const", &format!("{to} const"));
    no_finding(vec![
        ("same module", within("fn h() -> u32 { K::N }")),
        ("same module, full path", within("fn h() -> u32 { crate::a::K::N }")),
        ("inline child", within("mod t {\n    use super::K;\n    fn h() -> u32 { K::N }\n}")),
        ("child file", vec![private(A), new("src/a/c.rs", USE)]),
        ("pub(crate)", vec![limited("pub(crate)"), adds()]),
        ("pub(super), sibling", vec![limited("pub(super)"), adds()]),
        (
            "pub(super), parent",
            vec![limited("pub(super)"), file("src/lib.rs", "mod a;\n", "mod a;\n", &format!("mod a;\n{USE}"))],
        ),
    ]);
}

#[test]
fn a_traits_constant_is_left_out() {
    let has = "pub trait Has { const N: u32; }\n";
    let implemented = "impl Has for K { const N: u32 = 1; }\n";
    let other = "pub struct Z;\nimpl Z { pub const N: u32 = 1; }\n";
    let importing = |import: &str| used(&format!("use crate::a::K;\nuse {import};\nfn h() -> u32 {{ K::N }}\n"));
    let with = |text: &str| {
        let mut files = of(A);
        files.push(same("src/c.rs", text));
        files
    };
    no_finding(vec![
        // Only `Z` has one of its own, and that is what is made private.
        ("only the trait's", of(&format!("pub struct K;\n{has}{implemented}{other}"))),
        ("its own and the trait's", of(&format!("{A}{has}{implemented}"))),
        ("a trait elsewhere", with(has)),
        ("a trait elsewhere, with a value", with("pub trait Has { const N: u32 = 1; }\n")),
        ("unknown trait", of(&format!("{A}impl other::Has for K {{}}\n"))),
        ("unknown trait for all", with("impl<T> other::Has for T {}\n")),
        ("unknown import", importing("other::Has")),
        ("glob import", importing("other::*")),
    ]);
}

#[test]
fn an_unclear_constant_is_left_out() {
    let second = "impl K { pub const N: u32 = 1; }\n";
    let other = "pub struct Z;\nimpl Z { pub const N: u32 = 1; }\n";
    let mut cases = vec![
        ("cfg on the constant", of(&A.replace("pub const", "#[cfg(unix)] pub const"))),
        ("cfg on the impl", of(&A.replace("impl K", "#[cfg(unix)]\nimpl K"))),
        ("cfg on the type", of(&format!("#[cfg(unix)]\n{A}"))),
        ("unknown attribute", of(&A.replace("impl K", "#[ext]\nimpl K"))),
        ("unknown derive", of(&format!("#[derive(Other)]\n{A}"))),
        ("generic", of("pub struct K<T>(T);\nimpl<T> K<T> { pub const N: u32 = 1; }\n")),
        ("generic impl", of("pub struct K<T>(T);\nimpl K<u8> { pub const N: u32 = 1; }\n")),
        ("variant", of(&ENUM.replace("B }", "N }"))),
        ("two impls", of(&format!("{A}{second}"))),
        ("an impl elsewhere", {
            let mut files = of(A);
            files.push(same("src/c.rs", &format!("use crate::a::K;\n{second}")));
            files
        }),
        // A known miss: the text still has its `pub`.
        ("to pub(self)", vec![a(A, "pub const", "pub(self) const"), adds()]),
        ("type elsewhere", of("use crate::c::K;\nimpl K { pub const N: u32 = 1; }\n")),
        ("of another type", of(&format!("{other}{A}"))),
        ("of the module", of(&format!("pub const N: u32 = 1;\n{A}"))),
        // The type is made private, and only `Z::N` is.
        (
            "type made private",
            vec![
                file(
                    "src/a.rs",
                    &format!("{A}{other}"),
                    &format!("{}{}", A.replace("pub struct", "struct"), other.replace("pub const", "const")),
                    &format!("{A}{other}"),
                ),
                adds(),
            ],
        ),
        (
            "a function made a constant",
            vec![
                a(
                    "pub struct K;\nimpl K { pub fn N() {} pub const M: u32 = 1; }\n",
                    "pub fn N() {}",
                    "const N: u32 = 1;",
                ),
                adds(),
            ],
        ),
    ];
    for text in [
        "use crate::a::K;\nfn h() -> u32 { struct K; K::N }\n",
        "use crate::c::K;\nfn h() -> u32 { K::N }\n",
        "fn h() -> u32 { crate::c::K::N }\n",
        "use crate::a::K;\nfn h() -> u32 { K::M }\n",
        // Known misses.
        "use crate::a::K;\nfn h() -> u32 { <K>::N }\n",
        "use crate::a::K;\nfn h() { assert_eq!(K::N, 1); }\n",
        "use crate::a::*;\nfn h() -> u32 { K::N }\n",
    ] {
        cases.push((text, used(text)));
    }
    no_finding(cases);
}

#[test]
fn a_declaration_in_an_unparsable_file_is_left_out() {
    for text in ["impl K {\nfn (\n", "const N: \nfn (\n"] {
        assert!(!parse_entities(rust(), text).is_ok_and(|p| !p.is_empty()));
        let mut files = of(A);
        files.push(same("src/c.rs", text));
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{text} ({side:?})");
        }
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let (narrowed, user) = (private(A), adds());
    let using = &user.using;
    let mut kept = narrowed.clone();
    kept.merged.clone_from(&kept.base);
    let more = format!("{using}pub fn h() -> u32 {{ crate::a::K::N }}\n");
    no_finding(vec![
        ("only made private", vec![narrowed.clone(), same("src/u.rs", U)]),
        ("only used", vec![same("src/a.rs", A), user.clone()]),
        ("both on one side", vec![narrowed.clone(), file("src/u.rs", U, using, U)]),
        ("use in base", vec![narrowed.clone(), same("src/u.rs", using)]),
        ("use in base, one more", vec![narrowed.clone(), file("src/u.rs", using, using, &more)]),
        ("narrowing side is broken", vec![narrowed, user.clone(), file("src/c.rs", "", USE, "")]),
        ("private in base", vec![same("src/a.rs", &A.replace("pub const", "const")), user.clone()]),
        ("type private in base", of(&A.replace("pub struct", "struct"))),
        ("merged keeps pub", vec![kept, user]),
    ]);
}

#[test]
fn damaged_files_never_panic() {
    let texts: [fn(&mut File) -> &mut String; 4] = [
        |f| &mut f.base,
        |f| &mut f.narrowed,
        |f| &mut f.using,
        |f| &mut f.merged,
    ];
    let files = of(A);
    for i in 0..files.len() {
        for text in texts {
            let len = text(&mut files[i].clone()).len();
            for cut in 0..len {
                let mut damaged = files.clone();
                text(&mut damaged[i]).truncate(cut);
                for side in SIDES {
                    findings(&damaged, side);
                }
            }
        }
    }
}
