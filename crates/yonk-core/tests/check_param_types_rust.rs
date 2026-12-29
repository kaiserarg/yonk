//! A Rust function whose parameter one side gives another type, and a call that
//! passes a value of the old type the other side adds (bead yonk-1lp83.253).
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

/// `src/a.rs`: `f` with the parameters `list`, between `before` and `after`.
fn lib(before: &str, list: &str, after: &str) -> String {
    format!("{before}\npub fn f({list}) -> u32 {{\n    todo()\n}}\n{after}")
}

/// `src/a.rs`, where one side changes the parameters of `f`.
fn changed_in(before: &str, old: &str, new: &str, after: &str) -> File {
    let text = |list| lib(before, list, after);
    file(LIB, &text(old), &text(new), &text(old))
}

/// The one parameter of `f` made a `new`, and a new file that calls it.
fn call(before: &str, old: &str, new_type: &str, arg: &str) -> Vec<File> {
    let (old, new_type) = (format!("n: {old}"), format!("n: {new_type}"));
    vec![changed_in(before, &old, &new_type, ""), user(arg)]
}

/// A new file that calls `f` with `args`.
fn user(args: &str) -> File {
    new(USER, &format!("pub fn b() -> u32 {{\n    crate::a::f({args})\n}}\n"))
}

/// `u32` made `&str`, and `text` in a new file.
fn to_str(text: &str) -> Vec<File> {
    vec![changed_in("", "n: u32", "n: &str", ""), new(USER, text)]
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

/// The finding for parameter `i` of `f`, which was an `old` and now is a `new`.
fn finding(path: Option<&str>, side: MergeSide, i: usize, old: &str, new: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: "f".into(),
        side: Some(side),
        message: format!(
            "{s} changed the type of parameter {i} of `f` from `{old}` to `{new}`, but {o} added \
             a call that passes a `{old}`"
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
fn assert_found(name: &str, files: &[File], path: &str, i: usize, old: &str, new: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(Some(path), side, i, old, new);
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

/// No finding for `f(arg)` with `before` above `f`, for `(before, old, new, arg)`.
fn silent(cases: &[(&str, &str, &str, &str)]) {
    for &(before, old, new, arg) in cases {
        let name = format!("{before} {old} -> {new}: {arg}");
        no_finding(vec![(&name, call(before, old, new, arg))]);
    }
}

/// The bead's cases, as written there.
#[test]
fn the_new_call_is_reported_once() {
    let main = "mod a;\nmod b;\nfn main() {\n    b::z();\n}\n";
    let z = "pub fn z() -> u32 {\n    0\n}\n";
    let number = "pub fn f(n: u32) -> u32 {\n    n\n}\n";
    for (name, base, changing, arg, old, new) in [
        (
            "rust-param-type",
            number,
            "pub fn f(n: &str) -> u32 {\n    n.len() as u32\n}\n",
            "1",
            "u32",
            "&str",
        ),
        (
            "rust-param-ref",
            "pub struct T;\npub fn f(_t: T) -> u32 {\n    1\n}\n",
            "pub struct T;\npub fn f(_t: &T) -> u32 {\n    1\n}\n",
            "crate::a::T",
            "T",
            "&T",
        ),
        (
            "rust-param-option",
            number,
            "pub fn f(n: Option<u32>) -> u32 {\n    n.unwrap_or(0)\n}\n",
            "1",
            "u32",
            "Option<u32>",
        ),
    ] {
        let calling = format!("{z}pub fn f() -> u32 {{\n    crate::a::f({arg})\n}}\n");
        let files = [
            same("src/main.rs", main),
            file(LIB, base, changing, base),
            file(USER, z, z, &calling),
        ];
        assert_found(name, &files, USER, 1, old, new);
        let found = findings(&files, MergeSide::Theirs);
        assert_eq!(
            found[0].message,
            format!(
                "theirs changed the type of parameter 1 of `f` from `{old}` to `{new}`, but ours \
                 added a call that passes a `{old}`"
            )
        );
        // `yonk check` exits 2 on every other kind.
        assert_ne!(found[0].kind, FindingKind::BothEdited, "{name}");
    }
}

#[test]
fn every_literal_that_no_longer_fits_is_reported() {
    let unit = "pub struct T;";
    let braced = "#[derive(Debug, Default)]\n#[repr(C)]\npub struct T { x: u8 }";
    for (before, old, new, arg) in [
        ("", "u32", "&str", "1"),
        ("", "u32", "&'static str", "1"),
        ("", "u32", "String", "1"),
        ("", "u32", "Option<u32>", "1"),
        ("", "u32", "Result<u32, String>", "1"),
        ("", "u32", "Vec<u32>", "1"),
        ("", "u32", "Box<u32>", "1"),
        ("", "u32", "&u32", "1"),
        ("", "u32", "&mut u32", "1"),
        ("", "u32", "&[u32]", "1"),
        ("", "u32", "bool", "1"),
        ("", "u32", "char", "1"),
        ("", "u32", "f64", "1"),
        ("", "u32", "&str", "(1)"),
        ("", "u32", "&str", "/* x */ 1,"),
        ("", "u32", "&str", "0xff_u32"),
        ("", "i32", "&str", "-1"),
        ("", "u8", "u64", "1u8"),
        ("", "i8", "f32", "-1i8"),
        ("", "f64", "u32", "1.5"),
        ("", "f64", "&str", "-1e5"),
        ("", "f32", "f64", "1f32"),
        ("", "f32", "f64", "1.0f32"),
        ("", "&str", "String", "\"x\""),
        ("", "&str", "String", "r#\"x\"#"),
        ("", "&str", "&String", "\"x\""),
        ("", "&str", "Option<&str>", "\"x\""),
        ("", "&str", "&u32", "\"x\""),
        ("", "&str", "u32", "\"x\""),
        ("", "char", "&str", "'x'"),
        ("", "char", "String", "'x'"),
        ("", "bool", "Option<bool>", "true"),
        ("", "bool", "u32", "false"),
        (unit, "T", "&T", "crate::a::T"),
        (unit, "T", "&mut T", "crate::a::T {}"),
        (unit, "T", "Option<T>", "(crate::a::T)"),
        (unit, "T", "u32", "crate::a::T"),
        (unit, "u32", "T", "1"),
        (braced, "T", "&T", "crate::a::T { x: 1 }"),
        (braced, "T", "Box<T>", "crate::a::T { ..x }"),
        ("pub struct T;\npub struct U;", "T", "U", "crate::a::T"),
    ] {
        let name = format!("{old} -> {new}: {arg}");
        assert_found(&name, &call(before, old, new, arg), USER, 1, old, new);
    }
    // A long type is written on one line.
    let files = call("", "u32", "Option<\n    u32,\n>", "1");
    assert_found("long", &files, USER, 1, "u32", "Option< u32, >");
}

#[test]
fn every_parameter_is_compared() {
    let one = |old, new, args| vec![changed_in("", old, new, ""), user(args)];
    let files = one("a: u32, b: u32", "a: u32, b: &str", "x, 1");
    assert_found("second", &files, USER, 2, "u32", "&str");
    let files = one("a: u32, b: bool", "a: &str, b: String", "1, true");
    assert_found("both", &files, USER, 1, "u32", "&str");
    let files = one("a: u32, b: bool", "a: &str, b: String", "x, true");
    assert_found("the wrong one is named", &files, USER, 2, "bool", "String");
    let files = one("a: u32, b: &str", "b: &str, a: u32", "1, \"x\"");
    assert_found("swapped", &files, USER, 1, "u32", "&str");
    let files = one("a: u32", "a: &str", "1) + crate::a::f(2");
    assert_found("two calls", &files, USER, 1, "u32", "&str");
}

#[test]
fn every_function_is_followed() {
    for (name, start) in [
        ("async", "pub async fn"),
        ("const", "const fn"),
        ("attributes", "/// F.\n#[inline]\n#[must_use]\npub fn"),
        ("generic", "pub fn"),
    ] {
        let generics = if name == "generic" { "<K>" } else { "" };
        let text = |ty| format!("{start} f{generics}(n: {ty}) {{}}\n");
        let files = [file(LIB, &text("u32"), &text("&str"), &text("u32")), user("1")];
        assert_found(name, &files, USER, 1, "u32", "&str");
    }
}

#[test]
fn every_way_to_name_the_function_is_reported() {
    for (name, text) in [
        ("super path", "fn b() { super::a::f(1); }\n"),
        ("raw identifier", "fn b() { crate::a::r#f(1); }\n"),
        ("import", "use crate::a::f;\nfn b() { f(1); }\n"),
        ("import in a list", "use crate::{a::{f}};\nfn b() { f(1); }\n"),
        ("module import", "use crate::a;\nfn b() { a::f(1); }\n"),
        ("module import as", "use crate::a as x;\nfn b() { x::f(1); }\n"),
        ("type arguments", "fn b() { crate::a::f::<u8>(1); }\n"),
        ("test", "#[cfg(test)]\nmod t {\n    #[test]\n    fn b() { crate::a::f(1); }\n}\n"),
        ("argument", "fn b() { c(crate::a::f(1)); }\n"),
    ] {
        assert_found(name, &to_str(text), USER, 1, "u32", "&str");
    }
}

/// `T` made `&T`, and `text` in a new file.
fn to_ref(text: &str) -> Vec<File> {
    vec![changed_in("pub struct T;", "t: T", "t: &T", ""), new(USER, text)]
}

#[test]
fn every_way_to_name_the_struct_is_reported() {
    for (name, text) in [
        ("import", "use crate::a::{f, T};\nfn b() { f(T); }\n"),
        ("import, braces", "use crate::a::{f, T};\nfn b() { f(T {}); }\n"),
        ("module import", "use crate::a;\nfn b() { a::f(a::T); }\n"),
        ("super path", "fn b() { crate::a::f(super::a::T); }\n"),
    ] {
        assert_found(name, &to_ref(text), USER, 1, "T", "&T");
    }
}

#[test]
fn a_call_in_the_same_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    for (name, before, old, new, more) in [
        ("beside it", "", "u32", "&str", "\nfn b() { f(1); }\n"),
        ("self path", "", "u32", "&str", "\nfn b() { self::f(1); }\n"),
        (
            "super glob",
            "",
            "u32",
            "&str",
            "\nmod tests {\n    use super::*;\n\n    fn b() { f(1); }\n}\n",
        ),
        ("struct", "struct T;", "T", "&T", "\nfn b() { f(T); }\n"),
        ("struct literal", "struct T { x: u8 }", "T", "&T", "\nfn b() { f(T { x: 1 }); }\n"),
        ("struct path", "struct T;", "T", "&T", "\nfn b() { f(self::T); }\n"),
    ] {
        let with = |ty: &str, more: &str| lib(before, &format!("n: {ty}"), &format!("{pad}{more}"));
        let f = file(LIB, &with(old, ""), &with(new, ""), &with(old, more));
        assert_found(name, std::slice::from_ref(&f), LIB, 1, old, new);
        for side in SIDES {
            let (ours, theirs) = versions(&f, side);
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [finding(None, side, 1, old, new)], "{name} ({side:?})");
        }
    }
}

// The bead's "Do not flag" items.

#[test]
fn a_generic_parameter_is_left_out() {
    for ty in ["K", "&K", "Option<K>", "Vec<Option<K>>"] {
        let text = |ty| format!("pub fn f<K>(n: {ty}) {{}}\n");
        let lib = file(LIB, &text("u32"), &text(ty), &text("u32"));
        no_finding(vec![(ty, vec![lib, user("1")])]);
    }
    let was = "pub fn f(n: u32) {}\n";
    let lib = file(LIB, was, "pub fn f<K: Into<u64>>(n: K) {}\n", was);
    no_finding(vec![("made generic", vec![lib, user("1")])]);
}

#[test]
fn an_impl_trait_parameter_is_left_out() {
    silent(&[
        ("", "u32", "impl Into<u64>", "1"),
        ("", "&str", "impl AsRef<str>", "\"x\""),
        ("", "u32", "&impl Tr", "1"),
        ("", "u32", "Option<impl Tr>", "1"),
        ("", "impl Into<u64>", "&str", "1"),
    ]);
}

#[test]
fn a_dyn_trait_parameter_is_left_out() {
    silent(&[
        ("", "u32", "&dyn Tr", "1"),
        ("", "&str", "&dyn Tr", "\"x\""),
        ("", "u32", "Box<dyn Tr>", "1"),
        ("", "&dyn Tr", "u32", "1"),
    ]);
}

#[test]
fn a_type_alias_is_left_out() {
    silent(&[
        ("type N = u64;", "u32", "N", "1"),
        ("type N = u32;", "N", "&str", "1"),
        ("type S = str;", "&str", "&S", "\"x\""),
        ("", "&str", "&my::S", "\"x\""),
        ("", "u32", "my::N", "1"),
        ("", "u32", "N", "1"),
        ("use my::N;", "u32", "N", "1"),
        ("", "u32", "my::Option<u32>", "1"),
        ("type V<T> = T;", "u32", "V<u32>", "1"),
        ("enum E { A }", "u32", "E", "1"),
    ]);
}

#[test]
fn a_number_that_fits_another_type_is_left_out() {
    silent(&[
        ("", "u32", "u64", "1"),
        ("", "u32", "i8", "1"),
        ("", "f32", "f64", "1.0"),
        ("", "u32", "u64", "0x1f32"),
        ("", "u8", "u8", "1"),
        ("", "u32", "u8", "1000"),
        ("", "i32", "u32", "-1"),
        ("", "u64", "u32", "1u32"), // Broken before.
    ]);
}

#[test]
fn a_reference_is_left_out() {
    silent(&[
        ("", "&String", "&str", "&x"),
        ("", "&u32", "&str", "&1"),
        ("", "&str", "u32", "&\"x\""),
        ("pub struct T;", "&T", "T", "&crate::a::T"),
        ("pub struct T;", "&T", "&str", "&crate::a::T"),
    ]);
}

#[test]
fn an_argument_without_a_written_type_is_left_out() {
    for arg in [
        "x",
        "X",
        "x.y",
        "x()",
        "x::y()",
        "1.into()",
        "1 + 1",
        "!1",
        "{ 1 }",
        "if x { 1 } else { 2 }",
        "x!(1)",
        "|| 1",
        "1 as _",
        "[1]",
        "(1, 2)",
        "Default::default()",
        "None",
        "Some(1)",
        "b'x'",
        "crate::c::T",
        "crate::c::T {}",
    ] {
        silent(&[("", "u32", "&str", arg), ("struct T;", "T", "&T", arg)]);
    }
    silent(&[
        ("", "&str", "String", "b\"x\""),
        ("", "&str", "String", "c\"x\""),
        ("", "&str", "String", "br\"x\""),
        ("", "char", "String", "b'x'"),
        ("pub struct T(u8);", "T", "&T", "crate::a::T(1)"),
        ("pub struct T(u8);", "T", "&T", "crate::a::T"),
    ]);
}

// Doubt.

#[test]
fn a_type_that_may_be_another_is_left_out() {
    silent(&[
        ("enum Option<T> { A(T) }", "u32", "Option<u32>", "1"),
        ("use my::Option;", "u32", "Option<u32>", "1"),
        ("use my::O as Option;", "u32", "Option<u32>", "1"),
        ("type String = u64;", "u32", "String", "1"),
        ("use my::String;", "&str", "&String", "\"x\""),
        ("use my::*;", "u32", "Option<u32>", "1"),
        ("use my::*;", "u32", "&str", "1"),
        ("struct u32;", "u32", "&str", "1"),
        ("struct str;", "&str", "u32", "\"x\""),
        ("#[cfg(unix)]\npub struct T;", "T", "&T", "crate::a::T"),
        ("#[wrap::it]\npub struct T;", "T", "&T", "crate::a::T"),
        ("#[derive::it]\npub struct T;", "T", "&T", "crate::a::T"),
        ("pub struct T;\nmod x { pub struct T; }", "T", "&T", "crate::a::T"),
        ("mod x { pub struct T; }", "T", "&T", "crate::a::x::T"),
        ("use x::T;", "T", "&T", "crate::a::T"),
        ("pub enum T { A }", "T", "&T", "crate::a::T"),
    ]);
}

#[test]
fn another_struct_of_that_name_is_left_out() {
    for (name, text) in [
        ("own", "use crate::a::f;\nstruct T;\nfn b() { f(T); }\n"),
        ("local", "use crate::a::{f, T};\nfn b() { struct T; f(T); }\n"),
        ("not imported", "use crate::a::f;\nfn b() { f(T); }\n"),
        ("other import", "use crate::a::f;\nuse crate::c::T;\nfn b() { f(T); }\n"),
        ("constant", "use crate::a::{f, T};\nfn b() { const T: u8 = 1; f(T); }\n"),
        ("variable", "use crate::a::{f, T};\nfn b() { let T = c(); f(T); }\n"),
        ("variant", "use crate::a::f;\nfn b() { f(E::T); }\n"),
        ("glob", "use crate::a::{f, T};\nfn b() { use c::*; f(T); }\n"),
        ("cfg import", "use crate::a::f;\n#[cfg(unix)]\nuse crate::a::T;\nfn b() { f(T); }\n"),
        ("other crate", "fn b() { crate::a::f(::a::T); }\n"),
    ] {
        no_finding(vec![(name, to_ref(text))]);
    }
}

#[test]
fn another_function_of_that_name_is_left_out() {
    let cases = [
        ("method", "use crate::a::f;\nfn b(s: S) { s.f(1); }\n"),
        ("associated", "fn b<T: L>() { T::f(1); }\n"),
        ("own function", "fn f(n: u32) {}\nfn b() { f(1); }\n"),
        ("other module", "mod c { pub fn f(n: u32) {} }\nfn b() { c::f(1); }\n"),
        ("other import", "use crate::c::f;\nfn b() { f(1); }\n"),
        ("other crate", "use other::a::f;\nfn b() { f(1); }\n"),
        ("root path", "fn b() { ::a::f(1); }\n"),
        ("no import", "fn b() { f(1); }\n"),
        ("glob import", "use crate::a::*;\nfn b() { f(1); }\n"),
        ("variable", "use crate::a::f;\nfn b() { let f = |x| x; f(1); }\n"),
        ("parameter", "use crate::a::f;\nfn b(f: fn(u32)) { f(1); }\n"),
        ("closure parameter", "use crate::a::f;\nfn b() { c(|f| f(1)); }\n"),
        ("nested function", "use crate::a::f;\nfn b() { fn f(n: u32) {} f(1); }\n"),
        ("import in a function", "fn b() { use crate::c::f; f(1); }\n"),
        ("glob in a function", "use crate::a::f;\nfn b() { use crate::c::*; f(1); }\n"),
        ("macro", "fn b() { c!(crate::a::f(1)); }\n"),
    ];
    no_finding(cases.map(|(name, text)| (name, to_str(text))).into());
    let outside = "fn b() { crate::a::f(1); }\n";
    let changed = || changed_in("", "n: u32", "n: &str", "");
    no_finding(vec![
        ("test crate", vec![changed(), new("tests/x.rs", outside)]),
        ("own crate", vec![changed(), new("other/src/b.rs", outside)]),
    ]);
}

#[test]
fn an_unclear_function_is_left_out() {
    let made = |before, after| vec![changed_in(before, "n: u32", "n: &str", after), user("1")];
    let with = |f: File| {
        let mut files = made("", "");
        files.push(f);
        files
    };
    let list = |old, new, args| vec![changed_in("", old, new, ""), user(args)];
    let pair = "\n#[cfg(windows)]\npub fn f(n: u32) -> u32 {\n    2\n}\n";
    let method = |ty| format!("pub fn f(n: u32) {{}}\nimpl S {{\n    fn f(n: {ty}) {{}}\n}}\n");
    no_finding(vec![
        ("cfg", made("#[cfg(unix)]", "")),
        ("cfg pair", made("#[cfg(unix)]", pair)),
        ("cfg of the file", made("#![cfg(unix)]", "")),
        ("unknown attribute", made("#[wrap::it]", "")),
        ("two definitions", made("", "\npub fn f(n: u32) -> u32 {\n    2\n}\n")),
        ("#[path]", with(same("src/lib.rs", "#[path = \"x.rs\"]\nmod a;\n"))),
        (
            "path in cfg_attr",
            with(same("src/lib.rs", "#[cfg_attr(unix, path = \"x.rs\")]\nmod a;\n")),
        ),
        ("a/mod.rs", with(same("src/a/mod.rs", "pub fn x() {}\n"))),
        ("inline module", with(same("src/lib.rs", "mod a { pub fn x() {} }\n"))),
        ("cfg parameter", list("#[cfg(unix)] n: u32", "#[cfg(unix)] n: &str", "1")),
        (
            "a method",
            vec![file(LIB, &method("u32"), &method("&str"), &method("u32")), user("1")],
        ),
    ]);
    // Their number changed: that is another check's.
    let files = list("n: u32", "n: &str, m: u32", "1");
    for side in SIDES {
        let found = findings(&files, side);
        assert!(
            found.iter().all(|f| !f.message.contains("the type of parameter")),
            "{found:?}"
        );
    }
}

#[test]
fn an_unclear_call_is_left_out() {
    for text in [
        "#[cfg(unix)]\nfn b() { crate::a::f(1); }\n",
        "#[cfg_attr(unix, x)]\nfn b() { crate::a::f(1); }\n",
        "#[wrap::it]\nfn b() { crate::a::f(1); }\n",
        "#![cfg(unix)]\nfn b() { crate::a::f(1); }\n",
        "fn b() {\n    #[cfg(unix)]\n    crate::a::f(1);\n}\n",
        "fn b() { match x { #[cfg(unix)] 1 => crate::a::f(1), _ => 1 }; }\n",
        "fn b() { crate::a::f(#[cfg(unix)] 1); }\n",
    ] {
        no_finding(vec![(text, to_str(text))]);
    }
}

#[test]
fn a_file_that_does_not_parse_is_left_out() {
    // It may define another `f`.
    let broken = "pub fn f() {}\nfn (\n";
    assert!(!parse_entities(rust(), broken).is_ok_and(|p| !p.is_empty()));
    let mut files = call("", "u32", "&str", "1");
    files.push(same("src/x.rs", broken));
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let before = "pub struct T;";
    for (old, new_type, arg) in [
        ("u32", "&str", "1"),
        ("T", "&T", "crate::a::T"),
        ("u32", "Option<u32>", "1"),
    ] {
        let (old, new_type) = (&format!("n: {old}"), &format!("n: {new_type}"));
        let made = || changed_in(before, old, new_type, "");
        let text = |list| lib(before, list, "");
        let one = format!("fn b() {{\n    crate::a::f({arg});\n}}\n");
        let one = one.as_str();
        let more = &format!("{one}\nfn c() {{\n    crate::a::f({arg});\n}}\n");
        let mut kept = made();
        kept.merged.clone_from(&kept.base);
        let gone = File {
            merged: String::new(),
            ..new(USER, one)
        };
        let both = file(LIB, &text(old), &text(new_type), &text(new_type));
        let other = file(LIB, &text(old), &text(old), &text(new_type));
        no_finding(vec![
            ("one side does both", vec![made(), file(USER, "", one, "")]),
            ("the other side does both", vec![other, new(USER, one)]),
            ("old call left alone", vec![made(), same(USER, one)]),
            ("old call left, one more", vec![made(), file(USER, one, one, more)]),
            ("broken elsewhere", vec![made(), new(USER, one), same("src/c.rs", one)]),
            ("both sides changed it", vec![both, new(USER, one)]),
            ("broken in base", vec![same(LIB, &text(new_type)), new(USER, one)]),
            ("merged keeps the old type", vec![kept, new(USER, one)]),
            ("no call in the merged text", vec![made(), gone]),
        ]);
    }
}

#[test]
fn a_new_call_beside_a_migrated_one_is_reported() {
    let first = |arg: &str| {
        format!("use crate::a::f;\n\nfn b() {{\n    f({arg});\n}}\n\nfn pad() {{}}\n")
    };
    let base = first("1");
    let second = format!("{base}\nfn c() {{\n    f(1);\n}}\n");
    let files = [
        changed_in("", "n: u32", "n: &str", ""),
        file(USER, &base, &first("\"x\""), &second),
    ];
    assert_found("second call", &files, USER, 1, "u32", "&str");
}
