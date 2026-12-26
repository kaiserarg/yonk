//! A Rust method or associated function whose parameter one side gives another
//! type, and a call that passes a value of the old type the other side adds
//! (bead yonk-1lp83.351).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// parameter's type, on the side that adds the call, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changing: String,
    calling: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, changing: &str, calling: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, calling);
    assert_eq!(merged, merge(calling, changing), "{path}");
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        calling: calling.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file the calling side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const LIB: &str = "src/a.rs";
const USER: &str = "src/b.rs";


/// `src/a.rs`: an `impl K` with `f`, which has the parameters `list`, between
/// `before` and `after`.
fn lib(before: &str, list: &str, after: &str) -> String {
    format!("{before}\nimpl K {{\n    pub fn f({list}) -> u32 {{\n        todo()\n    }}\n}}\n{after}")
}

/// `src/a.rs`, where one side makes the `u32` in `list` a `&str`.
fn changed_in(before: &str, list: &str, after: &str) -> File {
    let old = lib(before, list, after);
    let new = lib(before, &list.replacen("u32", "&str", 1), after);
    file(LIB, &old, &new, &old)
}

/// `K::f` with a changed parameter after `this` (`&self`), and `text` in a new
/// file.
fn case(this: &str, text: &str) -> Vec<File> {
    case_in("pub struct K;", this, "", text)
}

fn case_in(before: &str, this: &str, after: &str, text: &str) -> Vec<File> {
    let list = match this {
        "" => "n: u32".to_string(),
        _ => format!("{this}, n: u32"),
    };
    vec![changed_in(before, &list, after), new(USER, text)]
}

const CALL: &str = "pub fn g(k: &crate::a::K) -> u32 {\n    k.f(1)\n}\n";
const BY_VALUE: &str = "pub fn g(k: crate::a::K) -> u32 {\n    k.f(1)\n}\n";
const BY_PATH: &str = "pub fn g() -> u32 {\n    crate::a::K::f(1)\n}\n";

/// `more` beside each form of call: of a `&self` method on a `&K` and on a `K`,
/// and of an associated function.
fn each_form(more: impl Fn(&str, &str) -> Vec<File>) -> Vec<Vec<File>> {
    [("&self", CALL), ("&self", BY_VALUE), ("", BY_PATH)]
        .map(|(this, text)| more(this, text))
        .into()
}

/// Each form is silent with what `more` makes of it, and found without.
fn silent_forms(name: &str, more: impl Fn(&str, &str) -> Vec<File>) {
    for files in each_form(case) {
        assert_found("control", &files, USER, "K::f", 1);
    }
    no_finding(each_form(more).into_iter().map(|f| (name, f)).collect());
}

/// The bead's cases, as written there.
#[test]
fn the_new_call_is_reported_once() {
    let z = "pub fn z() -> u32 {\n    0\n}\n";
    for (name, label, base, changing, added) in [
        (
            "rs-param-method",
            "K::f",
            "pub struct K;\n\nimpl K {\n    pub fn f(&self, n: u32) -> u32 {\n        n\n    }\n}\n",
            "pub struct K;\n\nimpl K {\n    pub fn f(&self, n: &str) -> u32 {\n        n.len() as u32\n    }\n}\n",
            "\npub fn g(k: &crate::a::K) -> u32 {\n    k.f(1)\n}\n",
        ),
        (
            "rs-param-assoc",
            "K::new",
            "pub struct K(pub u32);\n\nimpl K {\n    pub fn new(n: u32) -> K {\n        K(n)\n    }\n}\n",
            "pub struct K(pub u32);\n\nimpl K {\n    pub fn new(n: &str) -> K {\n        K(n.len() as u32)\n    }\n}\n",
            "\npub fn g() -> u32 {\n    crate::a::K::new(1).0\n}\n",
        ),
    ] {
        let files = [
            same("src/lib.rs", "pub mod a;\npub mod b;\n"),
            file(LIB, base, changing, base),
            file(USER, z, z, &format!("{z}{added}")),
        ];
        assert_found(name, &files, USER, label, 1);
        let found = findings(&files, MergeSide::Theirs);
        assert_eq!(
            found[0].message,
            format!(
                "theirs changed the type of parameter 1 of `{label}` from `u32` to `&str`, but \
                 ours added a call that passes a `u32`"
            )
        );
        // `yonk check` exits 2 on every other kind.
        assert_ne!(found[0].kind, FindingKind::BothEdited, "{name}");
    }
}

#[test]
fn every_receiver_that_finds_the_method_first_is_reported() {
    for (this, text) in [
        ("self", "fn g(k: crate::a::K) { k.f(1); }\n"),
        ("mut self", "fn g(k: crate::a::K) { k.f(1); }\n"),
        ("&self", "fn g(k: crate::a::K) { k.f(1); }\n"),
        ("&self", "fn g(mut k: crate::a::K) { k.f(1); }\n"),
        ("&'a self", "fn g(k: &'a crate::a::K) { k.f(1); }\n"),
        ("&mut self", "fn g(k: &mut crate::a::K) { k.f(1); }\n"),
        ("&self", "use crate::a::K;\nfn g(k: &K) { k.f(1); }\n"),
        ("&self", "use crate::a::K as J;\nfn g(k: &J) { k.f(1); }\n"),
        ("&self", "use crate::a;\nfn g(k: &a::K) { k.f(1); }\n"),
        ("&self", "fn g(k: &super::a::K) { k.f(1); }\n"),
        ("&self", "impl X { fn g(&self, k: &crate::a::K) { k.r#f(1); } }\n"),
        ("&self", "fn g(k: &crate::a::K) { h(|| k.f(1)); }\n"),
    ] {
        assert_found(&format!("{this}: {text}"), &case(this, text), USER, "K::f", 1);
    }
}

#[test]
fn every_path_to_the_associated_function_is_reported() {
    for text in [
        "use crate::a::K;\nfn g() { K::f(1); }\n",
        "use crate::a::K as J;\nfn g() { J::f(1); }\n",
        "use crate::a;\nfn g() { a::K::f(1); }\n",
        "fn g() { super::a::K::f(1); }\n",
    ] {
        assert_found(text, &case("", text), USER, "K::f", 1);
    }
}

#[test]
fn every_plain_type_and_parameter_is_followed() {
    for before in [
        "pub enum K { A }",
        "pub union K { a: u8 }",
        "#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Hash)]\npub struct K;",
    ] {
        for files in each_form(|this, text| case_in(before, this, "", text)) {
            assert_found(before, &files, USER, "K::f", 1);
        }
    }
    let second = |list: &str, text: &str| {
        let old = lib("pub struct K;", list, "");
        let new_text = lib("pub struct K;", &list.replace("n: u32", "n: &str"), "");
        vec![file(LIB, &old, &new_text, &old), new(USER, text)]
    };
    let files = second("&self, a: u32, n: u32", "fn g(k: &crate::a::K) { k.f(1, 1); }\n");
    assert_found("second", &files, USER, "K::f", 2);
    let files = second("a: u32, n: u32", "fn g() { crate::a::K::f(1, 1); }\n");
    assert_found("second", &files, USER, "K::f", 2);
}

#[test]
fn a_call_in_the_same_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    for (list, more) in [
        ("&self, n: u32", "\nfn b(k: &K) { k.f(1); }\n"),
        ("n: u32", "\nfn b() { K::f(1); }\n"),
        ("n: u32", "\nfn b() { self::K::f(1); }\n"),
    ] {
        let old = lib("pub struct K;", list, pad);
        let changing = lib("pub struct K;", &list.replace("u32", "&str"), pad);
        let f = file(LIB, &old, &changing, &format!("{old}{more}"));
        assert_found(more, std::slice::from_ref(&f), LIB, "K::f", 1);
        for side in SIDES {
            let (ours, theirs) = versions(&f, side);
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [finding(None, side, "K::f", 1)], "{more} ({side:?})");
        }
    }
}

// The bead's "Do not flag" items.

#[test]
fn a_trait_with_that_method_is_left_out() {
    for text in [
        "pub trait Tr { fn f(self, n: u32) -> u32; }\n",
        "pub trait Tr { fn f(&self, n: u32) -> u32 { n } }\n",
        "impl Tr for J { fn f(&self, n: u32) -> u32 { n } }\n",
        "m! { trait Tr { fn f(self, n: u32) -> u32; } }\n",
    ] {
        silent_forms("same file", |this, call| case_in("pub struct K;", this, text, call));
        for more in [text.to_string(), format!("#![cfg(unix)]\n{text}")] {
            silent_forms(&more, |this, call| {
                let mut files = case(this, call);
                files.push(same("src/c.rs", &more));
                files
            });
        }
    }
}

#[test]
fn a_generic_parameter_is_left_out() {
    let made = |this: &str, head: &str, ty: &str, call: &str| {
        let text = |head: &str, ty: &str| {
            let this = if this.is_empty() { String::new() } else { format!("{this}, ") };
            format!("pub struct K;\nimpl K {{\n    pub fn f{head}({this}n: {ty}) {{}}\n}}\n")
        };
        let old = text("", "u32");
        vec![file(LIB, &old, &text(head, ty), &old), new(USER, call)]
    };
    for (head, ty) in [("<T>", "T"), ("<T: Into<u64>>", "Option<T>"), ("<T>", "&T")] {
        silent_forms(ty, |this, call| made(this, head, ty, call));
    }
}

#[test]
fn an_impl_trait_parameter_is_left_out() {
    for ty in ["impl Into<u64>", "&impl Tr", "&dyn Tr"] {
        silent_forms(ty, |this, call| {
            let this = if this.is_empty() { String::new() } else { format!("{this}, ") };
            let old = lib("pub struct K;", &format!("{this}n: u32"), "");
            let changing = lib("pub struct K;", &format!("{this}n: {ty}"), "");
            vec![file(LIB, &old, &changing, &old), new(USER, call)]
        });
    }
}

#[test]
fn a_type_with_a_deref_is_left_out() {
    let deref = "impl std::ops::Deref for K { type Target = J; fn deref(&self) -> &J { &J } }\n";
    silent_forms("same file", |this, call| case_in("pub struct K;", this, deref, call));
    silent_forms("other file", |this, call| {
        let mut files = case(this, call);
        files.push(same("src/c.rs", &format!("use crate::a::K;\n{deref}")));
        files
    });
    silent_forms("derived", |this, call| {
        case_in("#[derive(Deref)]\npub struct K(J);", this, "", call)
    });
}

#[test]
fn two_impls_under_different_cfgs_are_left_out() {
    silent_forms("on the block", |this, call| {
        let this = if this.is_empty() { String::new() } else { format!("{this}, ") };
        let other = format!("#[cfg(windows)]\nimpl K {{\n    pub fn f({this}n: u32) {{}}\n}}\n");
        let list = format!("{this}n: u32");
        let lib = changed_in("pub struct K;\n#[cfg(unix)]", &list, &other);
        vec![lib, new(USER, call)]
    });
    silent_forms("on one block", |this, call| {
        let this = if this.is_empty() { String::new() } else { format!("{this}, ") };
        let other = format!("#[cfg(windows)]\nimpl K {{\n    pub fn f({this}n: u32) {{}}\n}}\n");
        let list = format!("{this}n: u32");
        vec![changed_in("pub struct K;", &list, &other), new(USER, call)]
    });
    silent_forms("on the function", |this, call| {
        let this = if this.is_empty() { String::new() } else { format!("{this}, ") };
        let text = |ty: &str| {
            format!(
                "pub struct K;\nimpl K {{\n    #[cfg(unix)]\n    pub fn f({this}n: {ty}) {{}}\n\n    \
                 #[cfg(windows)]\n    pub fn f({this}n: u32) {{}}\n}}\n"
            )
        };
        vec![file(LIB, &text("u32"), &text("&str"), &text("u32")), new(USER, call)]
    });
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    silent_forms("one side does both", |this, call| {
        let mut files = case(this, call);
        files[1] = file(USER, "", call, "");
        files
    });
    silent_forms("the other side does both", |this, call| {
        let mut files = case(this, call);
        let f = &files[0];
        files[0] = file(LIB, &f.base, &f.base, &f.changing);
        files
    });
    silent_forms("old call left alone", |this, call| {
        let mut files = case(this, call);
        files[1] = same(USER, call);
        files
    });
    silent_forms("already broken elsewhere", |this, call| {
        let mut files = case(this, call);
        files.push(same("src/c.rs", call));
        files
    });
    silent_forms("broken in base", |this, call| {
        let mut files = case(this, call);
        files[0] = same(LIB, &files[0].changing);
        files
    });
    silent_forms("both sides changed it", |this, call| {
        let mut files = case(this, call);
        let f = &files[0];
        files[0] = file(LIB, &f.base, &f.changing, &f.changing);
        files
    });
}

// Doubt.

#[test]
fn an_unclear_receiver_is_left_out() {
    for text in [
        "fn g(k: &crate::a::K) { let k = h(); k.f(1); }\n",
        "fn g(k: &crate::a::K) { h(|k| k.f(1)); }\n",
        "fn g(k: &crate::a::K) { match h() { k => k.f(1) }; }\n",
        "fn g(k: &crate::a::K) { if let Some(k) = h() { k.f(1); } }\n",
        "fn g(k: &crate::a::K) { for k in h() { k.f(1); } }\n",
        "fn g(k: &crate::a::K) { let S { k } = h(); k.f(1); }\n",
        "fn g(k: &crate::a::K) { m!(k); k.f(1); }\n",
        "fn g() { let k: &crate::a::K = h(); k.f(1); }\n",
        "fn g(k: &crate::a::K) { fn h() { k.f(1); } }\n",
        "fn g(k: &crate::a::K) { k.k.f(1); }\n",
        "fn g(k: &&crate::a::K) { k.f(1); }\n",
        "fn g(k: &mut crate::a::K) { k.f(1); }\n",
        "fn g(k: Box<crate::a::K>) { k.f(1); }\n",
        "fn g(k: &impl Tr) { k.f(1); }\n",
        "fn g(k: &crate::a::K) { k.f(\"x\"); }\n",
        "fn g(k: &crate::a::K) { k.f(1, 2); }\n",
        "fn g(k: &crate::a::K) { m!(k.f(1)); }\n",
        "#[cfg(unix)]\nfn g(k: &crate::a::K) { k.f(1); }\n",
        // By its path, a method takes the receiver too.
        "fn g() { crate::a::K::f(1); }\n",
        "fn g(k: &crate::a::K) { crate::a::K::f(k, 1); }\n",
    ] {
        no_finding(vec![(text, case("&self", text))]);
    }
    no_finding(vec![
        ("&K for self", case("self", CALL)),
        ("K for &mut self", case("&mut self", "fn g(mut k: crate::a::K) { k.f(1); }\n")),
        ("&K for &mut self", case("&mut self", CALL)),
        ("a method call", case("", CALL)),
    ]);
}

#[test]
fn another_type_of_that_name_is_left_out() {
    for head in [
        "",
        "struct K;\n",
        "use crate::c::K;\n",
        "use other::K;\n",
        "use crate::a::*;\n",
        "#[cfg(unix)]\nuse crate::a::K;\n",
    ] {
        let method = format!("{head}fn g(k: &K) {{ k.f(1); }}\n");
        let path = format!("{head}fn g() {{ K::f(1); }}\n");
        no_finding(vec![(&method, case("&self", &method)), (&path, case("", &path))]);
    }
    for (this, text) in [
        ("&self", "use crate::a::K;\nfn g<K: Tr>(k: &K) { k.f(1); }\n"),
        ("", "use crate::a::K;\nfn g<K: Tr>() { K::f(1); }\n"),
        ("", "use crate::a::K;\nfn g() { struct K; K::f(1); }\n"),
        ("", "use crate::a::K;\nfn g() { use crate::c::*; K::f(1); }\n"),
        ("&self", "fn g(k: &crate::c::K) { k.f(1); }\n"),
        ("", "fn g() { crate::c::K::f(1); }\n"),
        ("", "fn g() { ::a::K::f(1); }\n"),
        ("", "fn g() { <crate::a::K>::f(1); }\n"),
        ("", "impl K { fn g() { Self::f(1); } }\n"),
        ("", "use crate::a::f;\nfn g() { f(1); }\n"),
    ] {
        no_finding(vec![(text, case(this, text))]);
    }
}

#[test]
fn an_unclear_owner_is_left_out() {
    for before in [
        "pub struct K<T>(T);",
        "pub type K = J;",
        "use crate::c::K;",
        "#[cfg(unix)]\npub struct K;",
        "#[wrap::it]\npub struct K;",
        "pub struct K;\n#[wrap::it]",
        "pub struct K;\n#[cfg(unix)]\npub struct K;",
        "pub enum K { f(u32) }",
    ] {
        silent_forms(before, |this, call| case_in(before, this, "", call));
    }
    silent_forms("generic impl", |this, call| {
        let mut files = case(this, call);
        let generic = |s: &str| s.replace("impl K {", "impl<T> K<T> {");
        let f = &files[0];
        files[0] = file(LIB, &generic(&f.base), &generic(&f.changing), &generic(&f.calling));
        files
    });
    for this in ["self: &Self", "self: Box<Self>"] {
        no_finding(vec![(this, case(this, CALL)), (this, case(this, BY_PATH))]);
    }
}

#[test]
fn a_changed_self_is_left_out() {
    let made = |old: &str, new_list: &str, call: &str| {
        let text = |list| lib("pub struct K;", list, "");
        vec![file(LIB, &text(old), &text(new_list), &text(old)), new(USER, call)]
    };
    no_finding(vec![
        ("&self to self", made("&self, n: u32", "self, n: &str", BY_VALUE)),
        ("&self to &mut self", made("&self, n: u32", "&mut self, n: &str", CALL)),
        ("only self", made("&self, n: u32", "&mut self, n: u32", CALL)),
    ]);
}

/// Rust tries a trait's by-value method on a `K` before the type's `&self` one.
#[test]
fn a_value_whose_type_may_have_a_trait_is_left_out() {
    for (before, after) in [
        ("#[derive(PartialEq, Eq, PartialOrd, Ord)]\npub struct K;", ""),
        ("#[derive(Parser)]\npub struct K;", ""),
        ("pub struct K;", "impl Iterator for K { type Item = u8; }\n"),
        ("pub struct K;", "impl Iterator for self::r#K { type Item = u8; }\n"),
        ("pub struct K;", "type J = K;\nimpl Iterator for J { type Item = u8; }\n"),
        ("pub struct K;", "use self::K as J;\nimpl Iterator for J { type Item = u8; }\n"),
        ("pub struct K;", "iterate!(u8, K);\n"),
    ] {
        let name = format!("{before} {after}");
        no_finding(vec![(&name, case_in(before, "&self", after, BY_VALUE))]);
        // A `&K` finds the type's own method first.
        assert_found(&name, &case_in(before, "&self", after, CALL), USER, "K::f", 1);
    }
    let mut files = case("&self", BY_VALUE);
    files.push(same("src/c.rs", "impl Iterator for crate::a::K { type Item = u8; }\n"));
    no_finding(vec![("other file", files)]);
}

fn versions(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.changing, &f.calling),
        MergeSide::Theirs => (&f.calling, &f.changing),
    }
}

/// Every finding, of any kind, when `side` changes the type.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = versions(f, side);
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

/// The finding for parameter `i` of `label` (`K::f`), which was a `u32` and now
/// is a `&str`.
fn finding(path: Option<&str>, side: MergeSide, label: &str, i: usize) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: label.trim_start_matches("K::").into(),
        side: Some(side),
        message: format!(
            "{s} changed the type of parameter {i} of `{label}` from `u32` to `&str`, but {o} \
             added a call that passes a `u32`"
        ),
    }
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.changing, &f.calling, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, label: &str, i: usize) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(Some(path), side, label, i);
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

