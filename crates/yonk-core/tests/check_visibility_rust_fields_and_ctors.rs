//! A Rust tuple field (`k.0`) or associated function (`K::make()`) one side
//! makes private, and a use of it the other side adds from outside its module
//! (bead yonk-1lp83.144). The rest of the check is in `check_visibility_rust.rs`.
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

const LIB: &str = "mod a;\nmod b;\n\npub fn all() {\n    a::keep();\n    b::keep();\n}\n";
const FIELD: &str = "pub struct K(pub i32);\n\npub fn keep() {}\n";
const MAKE: &str = "pub struct K;\n\nimpl K {\n    pub fn make() -> K {\n        K\n    }\n}\n\npub fn keep() {}\n";
const B: &str = "use crate::a::K;\n\npub fn f(_k: &K) {}\n\npub fn keep() {}\n";
const READ: &str = "pub fn g(k: &K) -> i32 {\n    k.0\n}\n";
const CALL: &str = "pub fn g() -> K {\n    K::make()\n}\n";

/// `src/a.rs`, where `from` in `base` becomes `to`.
fn a(base: &str, from: &str, to: &str) -> File {
    assert!(base.contains(from), "{base}");
    file("src/a.rs", base, &base.replacen(from, to, 1), base)
}

/// `src/a.rs` with `K.0` made private.
fn private_field() -> File {
    a(FIELD, "(pub i32", "(i32")
}

/// `src/a.rs` with `K::make` made private.
fn private_make() -> File {
    a(MAKE, "pub fn make", "fn make")
}

/// `src/b.rs` of the bead, where one side adds `item`.
fn adds(item: &str) -> File {
    let using = B.replace("pub fn keep", &format!("{item}\npub fn keep"));
    file("src/b.rs", B, B, &using)
}

/// `K.0` made private, and `text` in a new `src/b.rs`.
fn field_used(text: &str) -> Vec<File> {
    vec![private_field(), new("src/b.rs", text)]
}

/// `K::make` made private, and `text` in a new `src/b.rs`.
fn make_used(text: &str) -> Vec<File> {
    vec![private_make(), new("src/b.rs", text)]
}

/// `K.0` made private in `base`, and a plain read of it in `src/b.rs`.
fn field_of(base: &str) -> Vec<File> {
    vec![a(base, "pub i32", "i32"), adds(READ)]
}

/// `K::make` made private in `base`, and a plain call of it in `src/b.rs`.
fn make_of(base: &str) -> Vec<File> {
    vec![a(base, "pub fn make", "fn make"), adds(CALL)]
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

fn assert_field(name: &str, files: &[File]) {
    assert_one(name, files, "0", "field `0` of `K`", "K.0");
}

fn assert_make(name: &str, files: &[File]) {
    let what = "associated function `make` of `K`";
    assert_one(name, files, "make", what, "K::make");
}

#[test]
fn the_beads_cases_are_reported_once() {
    let lib = || same("src/lib.rs", LIB);
    let field = [lib(), private_field(), adds(READ)];
    assert_field("private-tuple-field", &field);
    assert_eq!(
        findings(&field, MergeSide::Ours)[0].message,
        "ours made field `0` of `K` private to `a`, but theirs added a use of `crate::a::K.0`"
    );
    let make = [lib(), private_make(), adds(CALL)];
    assert_make("private-assoc-fn", &make);
    assert_eq!(
        findings(&make, MergeSide::Theirs)[0].message,
        "theirs made associated function `make` of `K` private to `a`, but ours added a use of \
         `crate::a::K::make`"
    );
}

#[test]
fn every_plain_use_of_the_tuple_field_is_reported() {
    for text in [
        "use crate::a::K;\nfn h(k: &mut K) { k.0 = 1; }\n",
        "use crate::a::K;\nfn h(mut k: K) { k.0 += 1; }\n",
        "use crate::a::K;\nfn h() { let k: K = one(); k.0; }\n",
        "use crate::a::K;\nfn h(k: &K) { k.0.1; }\n",
        "use crate::a::K;\nfn h(k: &K) { k.0.x(); }\n",
        "use crate::a::K;\nfn h(k: &K) { k.0(1); }\n",
        "use crate::a::K;\nfn h() -> K { K { 0: 1 } }\n",
        "use crate::a::K as Q;\nfn h(k: &Q) { k.0; }\n",
        "use crate::a;\nfn h(k: &a::K) { k.0; }\n",
        "fn h(k: &crate::a::K) { k.0; }\n",
        // No trait has fields.
        "use crate::a::K;\nuse other::Has;\nfn h(k: &K) { k.0; }\n",
    ] {
        assert_field(text, &field_used(text));
    }
    for base in [
        "pub struct K(pub i32, pub u8);\n",
        "pub struct K<T>(pub i32, T) where T: Copy;\n",
        "#[derive(Clone)]\npub struct K(\n    /// One, (two).\n    #[serde(default)]\n    pub i32,\n);\n",
        "pub struct K(pub i32);\npub struct Z(pub i32);\nenum E { K(i32) }\n",
    ] {
        assert_field(base, &field_of(base));
    }
    let limited = FIELD.replace("(pub i32", "(pub(crate) i32");
    let files = [a(&limited, "pub(crate) i32", "i32"), adds(READ)];
    assert_field("from pub(crate)", &files);
    let two = "pub struct K(u8, pub i32);\n";
    let files = [a(two, "pub i32", "i32"), adds("pub fn g(k: &K) { k.1; }\n")];
    assert_one("second", &files, "1", "field `1` of `K`", "K.1");
}

#[test]
fn every_path_to_the_associated_function_is_reported() {
    for text in [
        "fn h() { crate::a::K::make(); }\n",
        "fn h() { super::a::K::make(); }\n",
        "use crate::a;\nfn h() { a::K::make(); }\n",
        "use crate::a::K as Q;\nfn h() { Q::make(); }\n",
        "use crate::a::K;\nfn h() { one().map(K::make); }\n",
        "use crate::a::K;\nfn h() { K::make::<u8>(); }\n",
        "use crate::a::K;\nstatic S: fn() -> K = K::make;\n",
        "use crate::a::K;\nstruct S;\nimpl S { fn h(&self) { K::make(); } }\n",
    ] {
        assert_make(text, &make_used(text));
    }
    for (name, base) in [
        ("parameters", MAKE.replace("make()", "make(n: i32, k: &K)")),
        ("harmless attributes", MAKE.replace("    pub", "    /// Makes.\n    #[must_use]\n    pub")),
        ("known derive", format!("#[derive(Debug, Clone)]\n{MAKE}")),
        ("second impl without it", format!("{MAKE}impl K {{ pub fn go() {{}} }}\n")),
        ("other struct's", format!("{MAKE}pub struct Z;\nimpl Z {{ pub fn make() {{}} }}\n")),
        ("free function too", format!("{MAKE}fn make() {{}}\n")),
    ] {
        assert_make(name, &make_of(&base));
    }
    let other = same("src/c.rs", "pub struct Z;\nimpl Z { pub fn make() {} }\n");
    assert_make("other file's struct", &[private_make(), adds(CALL), other]);
    let limited = MAKE.replace("pub fn make", "pub(crate) fn make");
    let files = [a(&limited, "pub(crate) fn", "fn"), adds(CALL)];
    assert_make("from pub(crate)", &files);
}

#[test]
fn a_use_that_can_still_see_it_is_fine() {
    let within = |base: &str, from: &str, to: &str, added: &str| {
        let using = format!("{base}\n{added}\n");
        vec![file("src/a.rs", base, &base.replacen(from, to, 1), &using)]
    };
    let field = |added| within(FIELD, "(pub i32", "(i32", added);
    let make = |added| within(MAKE, "pub fn make", "fn make", added);
    let (read, call) = (format!("use crate::a::K;\n{READ}"), format!("use crate::a::K;\n{CALL}"));
    no_finding(vec![
        ("field, same module", field(READ)),
        ("field, full path", field("fn h(k: &crate::a::K) -> i32 { k.0 }")),
        ("field, inline child", field("mod t {\n    use super::K;\n    fn h(k: &K) { k.0; }\n}")),
        ("field, child file", vec![private_field(), new("src/a/c.rs", &read)]),
        ("make, same module", make(CALL)),
        ("make, full path", make("fn h() { crate::a::K::make(); }")),
        ("make, inline child", make("mod t {\n    use super::K;\n    fn h() { K::make(); }\n}")),
        ("make, child file", vec![private_make(), new("src/a/c.rs", &call)]),
        ("field, pub(crate)", vec![a(FIELD, "(pub i32", "(pub(crate) i32"), adds(READ)]),
        ("field, pub(super)", vec![a(FIELD, "(pub i32", "(pub(super) i32"), adds(READ)]),
        ("make, pub(crate)", vec![a(MAKE, "pub fn make", "pub(crate) fn make"), adds(CALL)]),
        ("make, pub(super)", vec![a(MAKE, "pub fn make", "pub(super) fn make"), adds(CALL)]),
    ]);
}

#[test]
fn a_struct_with_a_deref_is_left_out() {
    let deref = "impl std::ops::Deref for K {\n    type Target = Q;\n    fn deref(&self) -> &Q { &Q }\n}\n";
    let other = || same("src/c.rs", deref);
    no_finding(vec![
        ("field, same file", field_of(&format!("{FIELD}{deref}"))),
        ("field, other file", vec![private_field(), adds(READ), other()]),
        ("make, same file", make_of(&format!("{MAKE}{deref}"))),
        ("make, other file", vec![private_make(), adds(CALL), other()]),
    ]);
}

#[test]
fn a_function_a_trait_or_second_impl_may_offer_is_left_out() {
    let has = "pub trait Has { fn make() -> K; }\nimpl Has for K { fn make() -> K { K } }\n";
    let elsewhere = |text: &str| vec![private_make(), adds(CALL), same("src/c.rs", text)];
    let importing = |import: &str| make_used(&format!("{import}use crate::a::K;\n{CALL}"));
    let named = |name: &str| {
        let base = MAKE.replace("make", name);
        let user = adds(&CALL.replace("make", name));
        vec![a(&base, &format!("pub fn {name}"), &format!("fn {name}")), user]
    };
    let mut cases = vec![
        ("trait, same file", make_of(&format!("{MAKE}{has}"))),
        ("trait, other file", elsewhere(has)),
        ("trait alone", elsewhere("pub trait Has { fn make() {} }\n")),
        ("unknown trait", make_of(&format!("{MAKE}impl other::Has for K {{}}\n"))),
        ("unseen import", importing("use crate::c::Has;\n")),
        ("glob import", importing("use crate::c::*;\n")),
        ("unknown derive", make_of(&format!("#[derive(Other)]\n{MAKE}"))),
        ("macro call", elsewhere("implement!(K);\n")),
        (
            "second impl",
            elsewhere("use crate::a::K;\n#[cfg(unix)]\nimpl K { pub fn make() {} }\n"),
        ),
        (
            "second impl, cfg on the function",
            elsewhere("use crate::a::K;\nimpl K {\n    #[cfg(unix)]\n    pub fn make() {}\n}\n"),
        ),
        (
            "second impl, plain",
            elsewhere("use crate::a::K;\nimpl K { pub fn make() {} }\n"),
        ),
        (
            "second impl, alias",
            elsewhere("use crate::a::K as Q;\nimpl Q { pub fn make() {} }\n"),
        ),
        ("twins", make_of(&format!("{MAKE}impl K {{ pub fn make() {{}} }}\n"))),
    ];
    for name in ["default", "from", "try_from", "from_iter", "hash_slice", "clone"] {
        cases.push((name, named(name)));
    }
    no_finding(cases);
}

#[test]
fn an_unclear_declaration_is_left_out() {
    no_finding(vec![
        ("cfg on the field", field_of("pub struct K(#[cfg(unix)] pub i32);\n")),
        ("cfg on an earlier field", vec![
            a("pub struct K(#[cfg(unix)] u8, pub i32);\n", "pub i32", "i32"),
            adds("pub fn g(k: &K) { k.1; }\n"),
        ]),
        ("cfg on a later field", field_of("pub struct K(pub i32, #[cfg_attr(a, b)] u8);\n")),
        ("cfg on the struct", field_of(&format!("#[cfg(unix)]\n{FIELD}"))),
        (
            "cfg twins",
            field_of("#[cfg(unix)]\npub struct K(pub i32);\n#[cfg(windows)]\npub struct K(pub i32);\n"),
        ),
        ("visibility macro", field_of("pub struct K(#[make(pub)] pub i32);\n")),
        ("enum variant", field_of("pub enum K { A(i32) }\npub struct Z(pub i32);\n")),
        ("cfg on the function", make_of(&MAKE.replace("    pub", "    #[cfg(unix)]\n    pub"))),
        ("unknown attribute", make_of(&MAKE.replace("    pub", "    #[wrap]\n    pub"))),
        ("typed self", make_of(&MAKE.replace("make()", "make(self: Rc<Self>)"))),
        ("typed mut self", make_of(&MAKE.replace("make()", "make(mut self: Box<Self>)"))),
        ("enum", make_of(&MAKE.replace("struct K;", "enum K { A }"))),
        (
            "generic struct",
            make_of("pub struct K<T>(T);\nimpl<T> K<T> {\n    pub fn make() {}\n}\n"),
        ),
        ("impl in another module", make_of("use crate::c::K;\nimpl K {\n    pub fn make() {}\n}\n")),
    ]);
}

#[test]
fn a_use_of_something_else_is_left_out() {
    let mut cases = Vec::new();
    for text in [
        "use crate::a::K;\nfn h() { let k = one(); k.0; }\n",
        "use crate::a::K;\nfn h() { all().map(|k| k.0); }\n",
        "use crate::a::K;\nfn h(k: &K) { let k = other(k); k.0; }\n",
        "use crate::a::K;\nfn h(k: Box<K>) { k.0; }\n",
        "use crate::a::K;\nfn h(k: &(K, u8)) { k.0; }\n",
        "use crate::a::K;\nfn h<K: Has>(k: K) { k.0; }\n",
        "use crate::a::K;\nfn h(k: &K) { k.1; }\n",
        "use crate::a::K;\nfn h(k: &Z) { k.0; }\n",
        "use crate::c::K;\nfn h(k: &K) { k.0; }\n",
        "struct K(i32);\nfn h(k: &K) { k.0; }\n",
    ] {
        cases.push((text, field_used(text)));
    }
    for text in [
        "use crate::a::K;\nfn h(k: &K) { k.make(); }\n",
        "use crate::a::K;\nfn h(k: &K) { k.make; }\n",
        "use crate::a::K;\nfn h() { K::other(); }\n",
        "use crate::a::K;\nfn h() { <K as Has>::make(); }\n",
        "use crate::a::K;\nfn h() { <K>::make(); }\n",
        "use crate::a::K;\nfn h<K: Has>() { K::make(); }\n",
        "use crate::a::K;\nfn h() { struct K; K::make(); }\n",
        "use crate::c::K;\nfn h() { K::make(); }\n",
        "struct K;\nfn h() { K::make(); }\n",
        "fn h() { crate::a::make(); }\n",
        "fn h() { crate::a::K::Z::make(); }\n",
    ] {
        cases.push((text, make_used(text)));
    }
    // A method named by its path is a known miss.
    cases.push((
        "method by its path",
        vec![
            a(&MAKE.replace("make()", "make(&self)"), "pub fn make", "fn make"),
            adds("pub fn g(k: &K) { K::make(k); }\n"),
        ],
    ));
    no_finding(cases);
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (private, base, from, to, item) in [
        (private_field(), FIELD, "(pub i32", "(i32", READ),
        (private_make(), MAKE, "pub fn make", "fn make", CALL),
    ] {
        let user = adds(item);
        let mut kept = private.clone();
        kept.merged.clone_from(&kept.base);
        let used = &user.using;
        let more = format!("{used}\n{}", item.replace("fn g", "fn h"));
        no_finding(vec![
            ("only made private", vec![private.clone(), same("src/b.rs", B)]),
            ("only used", vec![same("src/a.rs", base), user.clone()]),
            ("both on one side", vec![private.clone(), file("src/b.rs", B, used, B)]),
            ("use in base", vec![private.clone(), file("src/b.rs", used, used, &more)]),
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
    let texts: [fn(&mut File) -> &mut String; 4] =
        [|f| &mut f.base, |f| &mut f.narrowed, |f| &mut f.using, |f| &mut f.merged];
    for files in [[private_field(), adds(READ)], [private_make(), adds(CALL)]] {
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
