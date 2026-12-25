//! A Rust tuple struct's constructor (`K(1)`, `K(x)`) or an enum's function
//! (`k.n()`, `K::make()`) one side makes private, and a use of it the other side
//! adds from outside its module (bead yonk-1lp83.242). The rest of the check is
//! in `check_visibility_rust.rs` and `check_visibility_rust_fields_and_ctors.rs`.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that narrows the
/// item, on the side that adds the use, and merged.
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

/// Every finding, of any kind, when `side` makes the item private.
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

const MAIN: &str = "mod a;\nmod b;\nfn main() {\n    b::z();\n}\n";
const B: &str = "pub fn z() -> u32 {\n    0\n}\n";
const TUPLE: &str = "pub struct K(pub u32);\n";
const BUILD: &str = "pub fn f() -> crate::a::K {\n    crate::a::K(1)\n}\n";
const ENUM: &str =
    "pub enum K {\n    A,\n}\nimpl K {\n    pub fn n(&self) -> u32 {\n        1\n    }\n}\n";
const CALL: &str = "pub fn f(k: &crate::a::K) -> u32 {\n    k.n()\n}\n";
const MAKE: &str =
    "pub enum K {\n    A,\n}\nimpl K {\n    pub fn make() -> K {\n        K::A\n    }\n}\n";
const MADE: &str = "pub fn f() -> crate::a::K {\n    crate::a::K::make()\n}\n";

/// `src/a.rs`, where the first `from` in `base` becomes `to`.
fn a(base: &str, from: &str, to: &str) -> File {
    assert!(base.contains(from), "{base}");
    file("src/a.rs", base, &base.replacen(from, to, 1), base)
}

/// `src/b.rs`, where one side adds `item`.
fn adds(item: &str) -> File {
    file("src/b.rs", B, B, &format!("{B}{item}"))
}

/// The first `pub u32` in `base` made private, and `K(1)` in `src/b.rs`.
fn tuple_of(base: &str) -> Vec<File> {
    vec![a(base, "pub u32", "u32"), adds(BUILD)]
}

/// The constructor of `K` made private, and `text` in a new `src/b.rs`.
fn tuple_used(text: &str) -> Vec<File> {
    vec![a(TUPLE, "pub u32", "u32"), new("src/b.rs", text)]
}

/// The method `n` in `base` made private, and a call of it in `src/b.rs`.
fn enum_of(base: &str) -> Vec<File> {
    vec![a(base, "pub fn n", "fn n"), adds(CALL)]
}

/// `K::make` in `base` made private, and a call of it in `src/b.rs`.
fn make_of(base: &str) -> Vec<File> {
    vec![a(base, "pub fn make", "fn make"), adds(MADE)]
}

/// Exactly one finding, in `src/b.rs`, in both side orders.
fn assert_one(name: &str, files: &[File], symbol: &str, what: &str, used: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = names(side);
        let want = Finding {
            path: Some("src/b.rs".into()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.into(),
            side: Some(side),
            message: format!(
                "{s} made {what} private to `a`, but {o} added a use of `crate::a::{used}`"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_tuple(name: &str, files: &[File]) {
    assert_one(name, files, "K", "constructor of `K`", "K(..)");
}

fn assert_method(name: &str, files: &[File]) {
    assert_one(name, files, "n", "method `n` of `K`", "K::n");
}

fn assert_make(name: &str, files: &[File]) {
    let what = "associated function `make` of `K`";
    assert_one(name, files, "make", what, "K::make");
}

#[test]
fn the_beads_cases_are_reported_once() {
    let narrowed = "pub struct K(u32);\nimpl K {\n    pub fn new() -> K {\n        K(1)\n    }\n    \
                    pub fn n(&self) -> u32 {\n        self.0\n    }\n}\n";
    let tuple = [
        same("src/main.rs", MAIN),
        file("src/a.rs", TUPLE, narrowed, TUPLE),
        adds(BUILD),
    ];
    assert_tuple("rust-tuple-private", &tuple);
    assert_eq!(
        findings(&tuple, MergeSide::Ours)[0].message,
        "ours made constructor of `K` private to `a`, but theirs added a use of `crate::a::K(..)`"
    );
    let method = [
        same("src/main.rs", MAIN),
        a(ENUM, "pub fn n", "fn n"),
        adds(CALL),
    ];
    assert_method("rust-enum-assoc-private", &method);
    assert_eq!(
        findings(&method, MergeSide::Theirs)[0].message,
        "theirs made method `n` of `K` private to `a`, but ours added a use of `crate::a::K::n`"
    );
}

#[test]
fn every_plain_use_of_the_constructor_is_reported() {
    for text in [
        "fn h() { crate::a::K(1); }\n",
        "fn h() { super::a::K(1); }\n",
        "use crate::a::K;\nfn h() { K(1); }\n",
        "use crate::a::K as Q;\nfn h() { Q(1); }\n",
        "use crate::a;\nfn h() { a::K(1); }\n",
        "use crate::a::K;\nfn h() { one(K(1)); }\n",
        "use crate::a::K;\nstatic S: K = K(1);\n",
        "use crate::a::K;\nfn h(k: K) { let K(x) = k; }\n",
        "use crate::a::K;\nfn h(k: K) { match k { K(x) => x, }; }\n",
        "use crate::a::K;\nfn h(K(x): K) {}\n",
        "fn h(k: crate::a::K) { if let crate::a::K(1) = k {} }\n",
        // These can't be what a longer path leads to, or are named otherwise.
        "use crate::c::*;\nfn h() { crate::a::K(1); }\n",
        "fn K() {}\nfn h() { crate::a::K(1); }\n",
        "use crate::a::K;\nstruct Z;\nimpl Z { fn K() {} }\nfn h() { K(1); }\n",
        "use crate::a::K;\nfn h(z: u32) { K(z); }\n",
    ] {
        assert_tuple(text, &tuple_used(text));
    }
    let generic = "pub struct K<T>(pub u32, pub T);\n";
    for used in ["crate::a::K::<u8>(1, 2)", "crate::a::K(1, 2)"] {
        let files = [a(generic, "pub u32", "u32"), adds(&format!("fn h() {{ {used}; }}\n"))];
        assert_tuple(used, &files);
    }
    let files = [
        a(generic, "pub u32", "u32"),
        new("src/b.rs", "use crate::a::K;\nfn h() { K::<u8>(1, 2); }\n"),
    ];
    assert_tuple("bare, with type arguments", &files);
}

#[test]
fn every_way_to_narrow_the_constructor_is_reported() {
    let deref = "impl std::ops::Deref for K { type Target = u32; fn deref(&self) -> &u32 { &self.0 } }\n";
    for base in [
        "pub struct K(pub u32, pub u8);\n",
        "pub struct K(pub u8, pub u32);\n",
        "#[derive(Clone)]\npub struct K(\n    /// One, (two).\n    #[serde(default)]\n    pub u32,\n);\n",
        "pub struct K(pub u32);\npub struct Z(u32);\n",
        &format!("{TUPLE}{deref}"),
    ] {
        assert_tuple(base, &tuple_of(base));
    }
    let limited = "pub struct K(pub(crate) u32);\n";
    let files = [a(limited, "pub(crate) u32", "u32"), adds(BUILD)];
    assert_tuple("from pub(crate)", &files);
    let two = "pub struct K(pub u32, pub u8);\n";
    let files = [a(two, "(pub u32, pub u8)", "(u32, u8)"), adds(BUILD)];
    assert_tuple("both fields", &files);
}

#[test]
fn every_plain_use_of_an_enums_function_is_reported() {
    for text in [
        "use crate::a::K;\nfn h(k: &K) { k.n(); }\n",
        "use crate::a::K as Q;\nfn h(k: Q) { k.n(); }\n",
        "use crate::a::K;\nfn h() { let k: K = K::A; k.n(); }\n",
    ] {
        assert_method(text, &[a(ENUM, "pub fn n", "fn n"), new("src/b.rs", text)]);
    }
    for text in [
        "use crate::a::K;\nfn h() { K::make(); }\n",
        "use crate::a::K as Q;\nfn h() { Q::make(); }\n",
        "use crate::a::K;\nfn h() { one().map(K::make); }\n",
    ] {
        assert_make(text, &[a(MAKE, "pub fn make", "fn make"), new("src/b.rs", text)]);
    }
    let derived = format!("#[derive(Debug, Clone)]\n{ENUM}");
    assert_method("known derive", &enum_of(&derived));
    // The two rows that the older test files had as silent.
    let one_line = |base: &str| base.replace("{\n    A,\n}", "{ A }");
    assert_method("one line", &enum_of(&one_line(ENUM)));
    assert_make("one line", &make_of(&one_line(MAKE)));
}

#[test]
fn a_use_that_can_still_see_it_is_fine() {
    let within = |base: &str, from: &str, to: &str, added: &str| {
        let using = format!("{base}\n{added}\n");
        vec![file("src/a.rs", base, &base.replacen(from, to, 1), &using)]
    };
    let apart = format!("{TUPLE}\npub fn keep() {{}}\n");
    let tuple = |added| within(&apart, "pub u32", "u32", added);
    let method = |added| within(ENUM, "pub fn n", "fn n", added);
    let make = |added| within(MAKE, "pub fn make", "fn make", added);
    let child = |narrowed, text| vec![narrowed, new("src/a/c.rs", text)];
    no_finding(vec![
        ("tuple, same module", tuple("fn h() { K(1); }")),
        ("tuple, full path", tuple("fn h() { crate::a::K(1); }")),
        ("tuple, pattern", tuple("fn h(K(x): K) {}")),
        ("tuple, inline child", tuple("mod t {\n    use super::K;\n    fn h() { K(1); }\n}")),
        ("tuple, child file", child(a(TUPLE, "pub u32", "u32"), BUILD)),
        ("method, same module", method("fn h(k: &K) { k.n(); }")),
        ("method, inline child", method("mod t {\n    use super::K;\n    fn h(k: &K) { k.n(); }\n}")),
        ("method, child file", child(a(ENUM, "pub fn n", "fn n"), CALL)),
        ("make, same module", make("fn h() { K::make(); }")),
        ("make, inline child", make("mod t {\n    use super::K;\n    fn h() { K::make(); }\n}")),
        ("make, child file", child(a(MAKE, "pub fn make", "fn make"), MADE)),
        ("tuple, pub(crate)", vec![a(TUPLE, "pub u32", "pub(crate) u32"), adds(BUILD)]),
        ("tuple, pub(super)", vec![a(TUPLE, "pub u32", "pub(super) u32"), adds(BUILD)]),
        ("method, pub(crate)", vec![a(ENUM, "pub fn", "pub(crate) fn"), adds(CALL)]),
        ("method, pub(super)", vec![a(ENUM, "pub fn", "pub(super) fn"), adds(CALL)]),
        ("make, pub(crate)", vec![a(MAKE, "pub fn", "pub(crate) fn"), adds(MADE)]),
        ("make, pub(super)", vec![a(MAKE, "pub fn", "pub(super) fn"), adds(MADE)]),
    ]);
}

#[test]
fn an_unclear_constructor_is_left_out() {
    let mut cases = vec![
        ("cfg on the field", tuple_of("pub struct K(#[cfg(unix)] pub u32);\n")),
        ("cfg on another field", tuple_of("pub struct K(pub u32, #[cfg(unix)] pub u8);\n")),
        ("cfg on the struct", tuple_of(&format!("#[cfg(unix)]\n{TUPLE}"))),
        ("cfg twins", tuple_of(&format!("#[cfg(unix)]\n{TUPLE}#[cfg(windows)]\n{TUPLE}"))),
        ("another field is private", tuple_of("pub struct K(pub u32, u8);\n")),
    ];
    let long = format!("pub struct K(pub u32, {}u8);\n", "pub u8, ".repeat(11));
    cases.push(("the thirteenth is private", tuple_of(&long)));
    // The same with a `pub` there is followed.
    assert_tuple("thirteen", &tuple_of(&long.replace(" u8);", " pub u8);")));
    for text in [
        "use crate::a::K;\nfn h() { fn K(x: u32) {} K(1); }\n",
        "use crate::a::K;\nfn h() { struct K(u32); K(1); }\n",
        "use crate::a::K;\nfn h() { const K: fn(u32) = one; K(1); }\n",
        "use crate::a::K;\nfn h() { #[cfg(unix)] fn K(x: u32) {} K(1); }\n",
        "use crate::a::K;\nfn h() { let K = one; K(1); }\n",
        "use crate::a::K;\nfn h() { all(|K| K(1)); }\n",
        "use crate::a::K;\nfn h(K: fn(u32)) { K(1); }\n",
        "use crate::a::K;\nuse crate::c::*;\nfn h() { K(1); }\n",
        "use crate::a::K;\nfn h() { use crate::c::*; K(1); }\n",
        "use crate::a::*;\nfn h() { K(1); }\n",
        "use crate::c::K;\nfn h() { K(1); }\n",
        "struct K(u32);\nfn h() { K(1); }\n",
        "fn h() { crate::c::K(1); }\n",
        "use crate::a::K;\nfn h() { K::other(1); }\n",
        // Known misses.
        "use crate::a::K;\nfn h() { one().map(K); }\n",
        "use crate::a::K;\nfn h() { vec![K(1)]; }\n",
    ] {
        cases.push((text, tuple_used(text)));
    }
    let some = "pub struct Some(pub u32);\n";
    cases.push((
        "the prelude's",
        vec![
            a(some, "pub u32", "u32"),
            new("src/b.rs", "use crate::a::Some;\nfn h() { Some(1); }\n"),
        ],
    ));
    no_finding(cases);
}

#[test]
fn an_unclear_function_of_an_enum_is_left_out() {
    let has = "pub trait Has { fn n(&self) {} }\nimpl Has for crate::a::K {}\n";
    let makes = "pub trait Has { fn make() {} }\nimpl Has for crate::a::K {}\n";
    let deref = "impl std::ops::Deref for K { type Target = Q; fn deref(&self) -> &Q { &Q } }\n";
    let generic = |base: &str| base.replace("enum K", "enum K<T>").replace("impl K", "impl<T> K<T>");
    let importing = |text: &str| {
        let text = format!("use crate::a::K;\nuse other::Has;\n{text}");
        new("src/b.rs", &text)
    };
    let with = |mut files: Vec<File>, text| {
        files.push(same("src/c.rs", text));
        files
    };
    no_finding(vec![
        ("trait, method", with(enum_of(ENUM), has)),
        ("trait, make", with(make_of(MAKE), makes)),
        ("unknown derive, method", enum_of(&format!("#[derive(Other)]\n{ENUM}"))),
        ("unknown derive, make", make_of(&format!("#[derive(Other)]\n{MAKE}"))),
        ("unknown trait, method", enum_of(&format!("{ENUM}impl other::Has for K {{}}\n"))),
        ("unknown trait, make", make_of(&format!("{MAKE}impl other::Has for K {{}}\n"))),
        (
            "unseen import, method",
            vec![a(ENUM, "pub fn n", "fn n"), importing("fn h(k: &K) { k.n(); }\n")],
        ),
        (
            "unseen import, make",
            vec![a(MAKE, "pub fn make", "fn make"), importing("fn h() { K::make(); }\n")],
        ),
        ("generic, method", enum_of(&generic(ENUM))),
        ("generic, make", make_of(&generic(MAKE))),
        ("variant, method", enum_of(&ENUM.replace("A,", "A, n(u8),"))),
        ("variant, make", make_of(&MAKE.replace("A,", "A, make(),"))),
        ("deref, method", enum_of(&format!("{ENUM}{deref}"))),
        ("deref, make", make_of(&format!("{MAKE}{deref}"))),
        ("cfg on the enum", enum_of(&format!("#[cfg(unix)]\n{ENUM}"))),
        ("cfg on the method", enum_of(&ENUM.replace("    pub", "    #[cfg(unix)]\n    pub"))),
    ]);
}

#[test]
fn a_declaration_in_an_unparsable_file_is_left_out() {
    for (narrowed, item, text) in [
        (a(TUPLE, "pub u32", "u32"), BUILD, "struct K( {\nfn (\n"),
        (a(ENUM, "pub fn n", "fn n"), CALL, "enum K {\nfn (\n"),
    ] {
        assert!(!parse_entities(rust(), text).is_ok_and(|p| !p.is_empty()));
        let files = [narrowed, adds(item), same("src/c.rs", text)];
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{text} ({side:?})");
        }
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (base, from, to, item) in [
        (TUPLE, "pub u32", "u32", BUILD),
        (ENUM, "pub fn n", "fn n", CALL),
        (MAKE, "pub fn make", "fn make", MADE),
    ] {
        let (private, user) = (a(base, from, to), adds(item));
        let mut kept = private.clone();
        kept.merged.clone_from(&kept.base);
        let used = &user.using;
        let more = format!("{used}\n{}", item.replace("fn f", "fn h"));
        no_finding(vec![
            ("only made private", vec![private.clone(), same("src/b.rs", B)]),
            ("only used", vec![same("src/a.rs", base), user.clone()]),
            ("both on one side", vec![private.clone(), file("src/b.rs", B, used, B)]),
            ("use in base", vec![private.clone(), same("src/b.rs", used)]),
            ("use in base, one more", vec![private.clone(), file("src/b.rs", used, used, &more)]),
            (
                "narrowing side is broken",
                vec![private, user.clone(), file("src/c.rs", "", used, "")],
            ),
            ("private in base", vec![same("src/a.rs", &base.replace(from, to)), user.clone()]),
            ("merged keeps pub", vec![kept, user]),
        ]);
    }
}

#[test]
fn damaged_files_never_panic() {
    let texts: [fn(&mut File) -> &mut String; 4] = [
        |f| &mut f.base,
        |f| &mut f.narrowed,
        |f| &mut f.using,
        |f| &mut f.merged,
    ];
    for files in [
        [a(TUPLE, "pub u32", "u32"), adds(BUILD)],
        [a(ENUM, "pub fn n", "fn n"), adds(CALL)],
    ] {
        for i in 0..files.len() {
            for text in texts {
                let len = text(&mut files[i].clone()).len();
                for cut in (0..len).step_by(5) {
                    let mut damaged = files.clone();
                    text(&mut damaged[i]).truncate(cut);
                    for side in SIDES {
                        findings(&damaged, side);
                    }
                }
            }
        }
    }
}
