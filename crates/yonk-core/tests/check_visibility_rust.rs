//! A Rust function or struct field one side makes private, and a use of it the
//! other side adds from outside its module (bead yonk-kx4u9).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
    for f in files {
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

const LOAD: &str = "pub fn load() -> i32 {\n    1\n}\n\npub fn k() -> i32 {\n    load()\n}\n";
const P: &str = "pub struct P {\n    pub x: i32,\n}\n";
const USE_LOAD: &str = "use crate::a::load;\n\npub fn b() -> i32 {\n    load() + 1\n}\n";
const USE_X: &str = "use crate::a::P;\n\npub fn b(p: &P) -> i32 {\n    p.x\n}\n";

/// `src/a.rs`, where `from` in `base` becomes `to`.
fn a(base: &str, from: &str, to: &str) -> File {
    assert!(base.contains(from), "{base}");
    file("src/a.rs", base, &base.replacen(from, to, 1), base)
}

/// `src/a.rs` with `load` made private.
fn private_fn() -> File {
    a(LOAD, "pub fn load", "fn load")
}

/// `src/a.rs` with `P.x` made private.
fn private_field() -> File {
    a(P, "pub x", "x")
}

/// `load` made private, and `text` in a new `src/b.rs`.
fn fn_used(text: &str) -> Vec<File> {
    vec![private_fn(), new("src/b.rs", text)]
}

/// `P.x` made private, and `text` in a new `src/b.rs`.
fn field_used(text: &str) -> Vec<File> {
    vec![private_field(), new("src/b.rs", text)]
}

fn finding(path: Option<&str>, side: MergeSide, symbol: &str, what: &str, used: &str) -> Finding {
    let (s, o) = names(side);
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: symbol.into(),
        side: Some(side),
        message: format!("{s} made {what}, but {o} added a use of `{used}`"),
    }
}

/// Exactly one finding, for `load`, in both side orders.
fn assert_fn(name: &str, files: &[File], path: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let what = "`load` private to `a`";
        let want = finding(Some(path), side, "load", what, "crate::a::load");
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

/// Exactly one finding, for `P.x`, in both side orders.
fn assert_field(name: &str, files: &[File], path: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let what = "field `x` of `P` private to `a`";
        let want = finding(Some(path), side, "x", what, "crate::a::P.x");
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

#[test]
fn a_function_made_private_is_reported_once() {
    let files = fn_used(USE_LOAD);
    assert_fn("bead", &files, "src/b.rs");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs made `load` private to `a`, but ours added a use of `crate::a::load`"
    );
    // `b.rs` was there before.
    let old = "pub fn b() -> i32 {\n    2\n}\n";
    let files = [private_fn(), file("src/b.rs", old, old, USE_LOAD)];
    assert_fn("changed file", &files, "src/b.rs");
}

#[test]
fn a_field_made_private_is_reported_once() {
    let files = field_used(USE_X);
    assert_field("bead", &files, "src/b.rs");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs made field `x` of `P` private to `a`, but ours added a use of `crate::a::P.x`"
    );
}

#[test]
fn every_way_to_use_the_function_is_reported() {
    for text in [
        "use crate::a::{load as l};\n",
        "use crate::{a::{k, load}};\n",
        "use super::a::load;\n",
        "pub use crate::a::load;\n",
        "use crate::a::r#load;\n",
        "fn h() { crate::a::load(); }\n",
        "fn h() { super::a::load(); }\n",
        "const F: fn() -> i32 = crate::a::load;\n",
        "use crate::a;\nfn h() { a::load(); }\n",
        "use crate::a as q;\nfn h() { q::load(); }\n",
        "fn h() {\n    use crate::a::load;\n    load();\n}\n",
        "#[cfg(test)]\nmod tests {\n    use crate::a::load;\n}\n",
    ] {
        assert_fn(text, &fn_used(text), "src/b.rs");
    }
    let root = "mod a;\n\nfn m() {}\n";
    let user = file("src/lib.rs", root, root, &format!("{root}\nfn h() {{ a::load(); }}\n"));
    assert_fn("declared child", &[private_fn(), user], "src/lib.rs");
    let limited = LOAD.replacen("pub", "pub(crate)", 1);
    let files = [a(&limited, "pub(crate) fn", "fn"), new("src/b.rs", USE_LOAD)];
    assert_fn("from pub(crate)", &files, "src/b.rs");
}

#[test]
fn every_plain_use_of_the_field_is_reported() {
    let import = "use crate::a::P;\n";
    for text in [
        "fn h(p: &mut P) { p.x = 1; }\n",
        "fn h(mut p: P) { p.x += 1; }\n",
        "fn h() { let p: P = make(); p.x; }\n",
        "fn h(p: &P) { let f = || p.x; }\n",
        "fn h(p: &crate::a::P) -> i32 { p.x }\n",
        "struct S;\nimpl S { fn h(&self, p: &P) -> i32 { p.x } }\n",
        "fn h() -> P { P { x: 1 } }\n",
        "fn h(x: i32) -> P { P { x } }\n",
        "fn h(p: &P) { let P { x, .. } = p; }\n",
        "fn h(p: &P) { let P { x: y } = p; }\n",
    ] {
        let text = format!("{import}{text}");
        assert_field(&text, &field_used(&text), "src/b.rs");
    }
    for text in [
        "use crate::a::P as Q;\nfn h(p: &Q) -> i32 { p.x }\n",
        "use crate::a;\nfn h(p: &a::P) -> i32 { p.x }\n",
    ] {
        assert_field(text, &field_used(text), "src/b.rs");
    }
    let base = "pub struct P<T> {\n    pub x: T,\n}\n";
    let user = format!("{import}fn h(p: &P<u8>) -> u8 {{ p.x }}\n");
    let files = [a(base, "pub x", "x"), new("src/b.rs", &user)];
    assert_field("type arguments", &files, "src/b.rs");
}

#[test]
fn each_using_file_is_reported() {
    let files = [private_fn(), new("src/b.rs", USE_LOAD), new("src/c.rs", USE_LOAD)];
    for side in SIDES {
        let want = ["src/b.rs", "src/c.rs"].map(|p| {
            finding(Some(p), side, "load", "`load` private to `a`", "crate::a::load")
        });
        assert_eq!(findings(&files, side), want, "{side:?}");
    }
}

#[test]
fn an_inline_module_is_reported_without_a_path() {
    let base = "mod a {\n    pub fn load() {}\n    pub struct P { pub x: i32 }\n}\n\nfn m() {}\n";
    for (from, to, added, symbol, what, used) in [
        ("pub fn", "fn", "fn h() { a::load(); }", "load", "`load` private to `a`", "a::load"),
        (
            "pub x",
            "x",
            "use a::P;\nfn h(p: P) { p.x; }",
            "x",
            "field `x` of `P` private to `a`",
            "a::P.x",
        ),
    ] {
        let narrowed = base.replace(from, to);
        let f = file("src/lib.rs", base, &narrowed, &format!("{base}\n{added}\n"));
        for (side, ours, theirs) in [
            (MergeSide::Ours, &f.narrowed, &f.using),
            (MergeSide::Theirs, &f.using, &f.narrowed),
        ] {
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [finding(None, side, symbol, what, used)]);
            let used = format!("crate::{used}");
            let found = findings(std::slice::from_ref(&f), side);
            assert_eq!(found, [finding(Some("src/lib.rs"), side, symbol, what, &used)]);
        }
    }
}

#[test]
fn a_use_in_the_same_module_or_its_children_is_fine() {
    let within = |base: &str, from: &str, to: &str, added: &str| {
        let using = format!("{base}\n{added}\n");
        vec![file("src/a.rs", base, &base.replacen(from, to, 1), &using)]
    };
    let in_fn_file = |added| within(LOAD, "pub fn load", "fn load", added);
    let in_field_file = |added| within(P, "pub x", "x", added);
    no_finding(vec![
        ("call", in_fn_file("fn h() { load(); }")),
        ("full path", in_fn_file("fn h() { crate::a::load(); }")),
        ("field", in_field_file("fn h(p: &P) -> i32 { p.x }")),
        ("field, full path", in_field_file("fn h(p: &crate::a::P) -> i32 { p.x }")),
        (
            "inline tests",
            in_fn_file("#[cfg(test)]\nmod tests {\n    use super::load;\n    use crate::a::load as l;\n}"),
        ),
        (
            "inline tests, field",
            in_field_file("mod tests {\n    use super::P;\n    fn h(p: &P) -> i32 { p.x }\n}"),
        ),
        ("child file", vec![private_fn(), new("src/a/c.rs", USE_LOAD)]),
        ("child file, field", vec![private_field(), new("src/a/c.rs", USE_X)]),
        ("grandchild file", vec![private_fn(), new("src/a/c/d.rs", USE_LOAD)]),
    ]);
}

#[test]
fn a_use_the_new_visibility_allows_is_fine() {
    no_finding(vec![
        (
            "pub(crate) fn",
            vec![a(LOAD, "pub fn load", "pub(crate) fn load"), new("src/b.rs", USE_LOAD)],
        ),
        ("pub(crate) field", vec![a(P, "pub x", "pub(crate) x"), new("src/b.rs", USE_X)]),
        (
            "pub(super) fn",
            vec![a(LOAD, "pub fn load", "pub(super) fn load"), new("src/b.rs", USE_LOAD)],
        ),
        ("pub(super) field", vec![a(P, "pub x", "pub(super) x"), new("src/b.rs", USE_X)]),
    ]);
}

#[test]
fn an_item_passed_on_is_fine() {
    let lib = "mod a;\nmod b;\npub use a::load;\n";
    let user = "use crate::load;\npub fn b() -> i32 { load() }\n";
    // Only `a::i::load` becomes private; `crate::a::load` is `j`'s.
    let inner = "mod i {\n    pub fn load() -> i32 { 1 }\n    pub fn go() -> i32 { load() }\n}\nmod j {\n    pub fn load() -> i32 { 2 }\n}\npub use j::load;\n";
    no_finding(vec![
        ("lib.rs", vec![private_fn(), same("src/lib.rs", lib), new("src/b.rs", user)]),
        ("its module", vec![a(inner, "pub fn load", "fn load"), new("src/b.rs", USE_LOAD)]),
        (
            "a public wrapper",
            fn_used("use crate::a::k;\npub fn b() -> i32 { k() }\n"),
        ),
    ]);
}

#[test]
fn another_item_of_that_name_is_fine() {
    let with = |item: &str| a(&format!("{LOAD}\n{item}\n"), "pub fn load", "fn load");
    let user = || new("src/b.rs", USE_LOAD);
    no_finding(vec![
        (
            "struct of another module",
            vec![
                private_field(),
                same("src/c.rs", P),
                new("src/b.rs", &USE_X.replace("crate::a", "crate::c")),
            ],
        ),
        (
            "local struct",
            field_used("struct P { x: i32 }\nfn h(p: &P) -> i32 { p.x }\nfn g() -> P { P { x: 1 } }\n"),
        ),
        (
            "struct in a function",
            field_used("use crate::a::P;\nfn h() { struct P { x: i32 } let p: P = P { x: 1 }; p.x; }\n"),
        ),
        ("other field", field_used("use crate::a::P;\nfn h(p: &P) { p.y; }\n")),
        ("other module", fn_used("use crate::c::load;\n")),
        ("deeper module", fn_used("use crate::c::a::load;\n")),
        ("extern crate", fn_used("use a::load;\n")),
        ("extern path", fn_used("use ::a::load;\n")),
        ("own child", fn_used("mod a;\nuse a::load;\n")),
        ("method", vec![a(
            "pub struct S;\nimpl S {\n    pub fn load() {}\n}\n",
            "pub fn",
            "fn",
        ), user()]),
        ("module", vec![with("pub mod load {}"), user()]),
        ("macro", vec![with("macro_rules! load { () => {} }\npub(crate) use load;"), user()]),
        ("glob", vec![with("pub use other::*;"), user()]),
        ("passed on", vec![with("pub use other::Load as load;"), user()]),
        ("macro call", vec![with("define!(load);"), user()]),
    ]);
}

#[test]
fn a_local_of_unclear_type_is_left_out() {
    let import = "use crate::a::P;\n";
    no_finding(
        [
            "fn h(p: &P) { p.x(); }\n",
            "fn h(p: &P) { p.x::<u8>(); }\n",
            "fn h(p: &P) { let p = other(p); p.x; }\n",
            "fn h(p: &P) { for p in all() { p.x; } }\n",
            "fn h(p: &P) { all().map(|p| p.x); }\n",
            "fn h(p: &P) { if let Some(p) = one() { p.x; } }\n",
            "fn h(p: &P) { match one() { Some(p) => p.x, _ => 0 }; }\n",
            "fn h(p: &P) { let bind!(q) = one(); p.x; }\n",
            "fn h() { { let p: P = one(); } p.x; }\n",
            "fn h() { p.x; let p: P = one(); }\n",
            "fn h() { let p: P = one(p.x); }\n",
            "fn h<P: Has>(p: P) { p.x; }\n",
            "fn h(p: Box<P>) { p.x; }\n",
            "fn h() { let p = one(); p.x; }\n",
            "fn h(q: &Q) { q.p.x; }\n",
            "fn h(p: &Q) { p.x; }\n",
            "fn h(P { .. }: P) {}\n",
        ]
        .map(|text| (text, field_used(&format!("{import}{text}"))))
        .into(),
    );
}

#[test]
fn a_struct_with_a_deref_is_left_out() {
    let deref = "impl std::ops::Deref for P {\n    type Target = Q;\n    fn deref(&self) -> &Q { &self.q }\n}\n";
    no_finding(vec![
        ("same file", vec![a(&format!("{P}\n{deref}"), "pub x", "x"), new("src/b.rs", USE_X)]),
        (
            "other file",
            vec![private_field(), new("src/b.rs", USE_X), same("src/c.rs", deref)],
        ),
    ]);
}

#[test]
fn an_unclear_declaration_is_left_out() {
    let twins = "#[cfg(unix)]\npub fn load() {}\n#[cfg(windows)]\npub fn load() {}\n";
    let one = "#[cfg(unix)]\npub fn load() {}\n";
    let made = LOAD.replacen("pub fn", "#[visibility::make(pub)]\npub fn", 1);
    let user = || new("src/b.rs", USE_LOAD);
    let with = |path, text: &str| vec![private_fn(), user(), same(path, text)];
    no_finding(vec![
        ("cfg twins", vec![a(twins, "pub fn", "fn"), user()]),
        ("cfg", vec![a(one, "pub fn", "fn"), user()]),
        ("visibility macro", vec![a(&made, "pub fn", "fn"), user()]),
        (
            "cfg on the struct",
            vec![a(&format!("#[cfg(unix)]\n{P}"), "pub x", "x"), new("src/b.rs", USE_X)],
        ),
        (
            "cfg on the field",
            vec![a(&P.replace("pub x", "#[cfg(unix)]\n    pub x"), "pub x", "x"), new("src/b.rs", USE_X)],
        ),
        (
            "cfg on the import",
            field_used("#[cfg(unix)]\nuse crate::a::P;\nfn h(p: &P) { p.x; }\n"),
        ),
        ("#[path]", with("src/lib.rs", "#[path = \"x.rs\"]\nmod a;\n")),
        ("include!", with("src/c.rs", "include!(\"x.rs\");\n")),
        ("two files", with("src/a/mod.rs", "fn z() {}\n")),
        ("parent imported", with("src/lib.rs", "pub use crate::v2 as a;\n")),
        ("parent inline elsewhere", with("src/lib.rs", "pub mod a {}\n")),
    ]);
}

#[test]
fn another_crate_is_left_out() {
    no_finding(
        ["tests/x.rs", "src/bin/x.rs", "other/src/b.rs"]
            .map(|path| (path, vec![private_fn(), new(path, USE_LOAD)]))
            .into(),
    );
}

#[test]
fn a_file_that_does_not_parse_is_left_out() {
    for (name, text) in [("may bind its module", "pub use v2::a;\nfn (\n"), ("may hold it", "fn load( {\nfn (\n")] {
        assert!(!parse_entities(rust(), text).is_ok_and(|p| !p.is_empty()));
        let files = [private_fn(), new("src/b.rs", USE_LOAD), same("src/c.rs", text)];
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let more = format!("{USE_LOAD}\nfn h() {{ crate::a::load(); }}\n");
    let kept = {
        let mut f = private_fn();
        f.merged.clone_from(&f.base);
        f
    };
    let one_side = |f: &File, text: &str| file(f.path, &f.base, text, &f.base);
    let (narrow, user) = (private_fn(), new("src/b.rs", USE_LOAD));
    no_finding(vec![
        ("only made private", vec![narrow.clone()]),
        ("only used", vec![same("src/a.rs", LOAD), user.clone()]),
        ("both on one side", vec![narrow.clone(), one_side(&user, USE_LOAD)]),
        (
            "use in base",
            vec![narrow.clone(), file("src/b.rs", USE_LOAD, USE_LOAD, &more)],
        ),
        (
            "narrowing side is broken",
            vec![narrow.clone(), user.clone(), file("src/c.rs", "", USE_LOAD, "")],
        ),
        (
            "private in base",
            vec![same("src/a.rs", &LOAD.replacen("pub fn", "fn", 1)), user.clone()],
        ),
        ("merged keeps pub", vec![kept, user.clone()]),
        (
            "no use in the merged text",
            vec![narrow, File { merged: String::new(), ..user }],
        ),
    ]);
}

#[test]
fn damaged_files_never_panic() {
    let texts: [fn(&mut File) -> &mut String; 4] =
        [|f| &mut f.base, |f| &mut f.narrowed, |f| &mut f.using, |f| &mut f.merged];
    for files in [fn_used(USE_LOAD), field_used(USE_X)] {
        for i in 0..files.len() {
            for text in texts {
                let len = text(&mut files[i].clone()).len();
                for cut in (0..len).step_by(7) {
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
