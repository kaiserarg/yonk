//! `if let Some(x) = crate::a::f()`, `while let`, `let .. else`, `match` and
//! `k.f().unwrap()` that one side adds after the other made the Rust function or
//! method return a plain value or another wrapper (bead yonk-1lp83.391).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// return type, on the side that adds the call, and merged.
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

fn versions(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.changing, &f.calling),
        MergeSide::Theirs => (&f.calling, &f.changing),
    }
}

/// Every finding, of any kind, when `side` changes the return type.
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

const LIB: &str = "src/a.rs";
const USER: &str = "src/b.rs";
const MANIFEST: &str = "[package]\nname=\"z\"\nversion=\"0.1.0\"\nedition=\"2021\"\n";
const MODULES: &str = "pub mod a;\npub mod b;\n";
const OPTION: &str = "Option<u32>";
const RESULT: &str = "Result<u32, String>";
const SOME: &str = "matches its result with `Some(..)` or `None`";
const OK: &str = "matches its result with `Ok(..)` or `Err(..)`";
const UNWRAP: &str = "uses `?`, `.unwrap()` or `.expect(..)` on its result";

/// `src/b.rs`, where the calling side adds `text` from line 3 on.
fn user(text: &str) -> File {
    let base = "pub fn z() {}\n";
    file(USER, base, base, &format!("{base}\n{text}\n"))
}

fn function(returns: &str) -> String {
    format!("pub fn load() -> {returns} {{ todo() }}\n")
}

/// `load` made to return `new` instead of `old`, and `text` added to its user.
fn on_function(old: &str, new: &str, text: &str) -> Vec<File> {
    let (old, new) = (function(old), function(new));
    vec![same("src/lib.rs", MODULES), file(LIB, &old, &new, &old), user(text)]
}

/// `load` made to return a `u32` instead of an `Option`.
fn unwrapped(text: &str) -> Vec<File> {
    on_function(OPTION, "u32", text)
}

/// `K` with the method `load(this)`.
fn method(this: &str, returns: &str) -> String {
    format!("pub struct K;\nimpl K {{ pub fn load({this}) -> {returns} {{ todo() }} }}\n")
}

/// `src/a.rs`, where one side makes the `Option<u32>` in `text` a `u32`.
fn lib(text: &str) -> File {
    file(LIB, text, &text.replace(OPTION, "u32"), text)
}

fn on_method(text: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODULES), lib(&method("&self", OPTION)), user(text)]
}

fn and(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

/// Exactly one finding, on `line` of `src/b.rs`, in both side orders.
fn assert_found(name: &str, files: &[File], line: usize, label: &str, new: &str, usage: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        // `yonk check` exits 2 on every kind but `BothEdited`.
        let want = Finding {
            path: Some(USER.into()),
            kind: FindingKind::ArityMismatch,
            symbol: "load".into(),
            side: Some(side),
            message: format!(
                "{s} made `{label}` return `{new}`, but {o} added a call that {usage} (line {line})"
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

/// The bead's cases, as written there.
#[test]
fn the_beads_cases_are_reported() {
    let some = "pub fn load() -> Option<u32> { Some(1) }\n";
    let none = "pub fn load() -> Option<u32> { None }\n";
    let plain = "pub fn load() -> u32 { 1 }\n";
    let k = |f: &str| format!("pub struct K;\nimpl K {{\n    {f}\n}}\n");
    let k_option = k("pub fn load(&self) -> Option<u32> { Some(1) }");
    let k_plain = k("pub fn load(&self) -> u32 { 1 }");
    for (name, base, side, call, label, new, usage) in [
        (
            "if-let-some",
            some,
            plain,
            "pub fn u() { if let Some(x) = crate::a::load() { println!(\"{}\", x); } }",
            "load",
            "u32",
            SOME,
        ),
        (
            "while-let",
            none,
            plain,
            "pub fn u() { while let Some(x) = crate::a::load() { println!(\"{}\", x); } }",
            "load",
            "u32",
            SOME,
        ),
        (
            "let-else",
            none,
            plain,
            "pub fn u() { let Some(x) = crate::a::load() else { return }; println!(\"{}\", x); }",
            "load",
            "u32",
            SOME,
        ),
        (
            "match-option-to-result",
            some,
            "pub fn load() -> Result<u32, String> { Ok(1) }\n",
            "pub fn u() -> u32 { match crate::a::load() { Some(x) => x, None => 0 } }",
            "load",
            RESULT,
            SOME,
        ),
        (
            "unwrap-method",
            &k_option,
            &k_plain,
            "pub fn u(k: &crate::a::K) -> u32 { k.load().unwrap() }",
            "K::load",
            "u32",
            UNWRAP,
        ),
    ] {
        let files = [
            same("Cargo.toml", MANIFEST),
            same("src/lib.rs", MODULES),
            file(LIB, base, side, base),
            user(call),
        ];
        assert_found(name, &files, 3, label, new, usage);
    }
}

#[test]
fn every_direct_match_is_reported() {
    for body in [
        "if let Some(x) = crate::a::load() {}",
        "if let None = crate::a::load() {}",
        "if let Some(1) | None = crate::a::load() {}",
        "if let Some(x) = (crate::a::load()) {}",
        "if let Some(x) = crate::a::load() && x > 1 {}",
        "if y && let Some(x) = crate::a::load() {}",
        "while let Some(_) = crate::a::load() {}",
        "let Some(x) = crate::a::load() else { return };",
        "match crate::a::load() { Some(_) => {} _ => {} }",
        "match crate::a::load() { y => {} None => {} }",
        "match crate::a::load() { Some(1) | None => {} _ => {} }",
        "match crate::a::load() { | Some(1) => {} _ => {} }",
        "match crate::a::load() { /* x */ Some(x) if x > 1 => {} _ => {} }",
        "match (crate::a::load()) { None => {} _ => {} }",
        "match crate::a::load() { #[cfg(unix)] Some(1) => {} None => {} _ => {} }",
    ] {
        let text = format!("fn u() {{ {body} }}");
        for new in ["u32", "()", RESULT, "std::result::Result<u32, String>"] {
            let files = on_function(OPTION, new, &text);
            assert_found(body, &files, 3, "load", new, SOME);
        }
    }
    for body in [
        "if let Ok(x) = crate::a::load() {}",
        "if let Err(x) = crate::a::load() {}",
        "while let Ok(x) = crate::a::load() {}",
        "let Ok(x) = crate::a::load() else { return };",
        "match crate::a::load() { Ok(_) => {} _ => {} }",
        "match crate::a::load() { Ok(_) => {} Err(_) => {} }",
    ] {
        let text = format!("fn u() {{ {body} }}");
        for new in ["u32", OPTION] {
            let files = on_function(RESULT, new, &text);
            assert_found(body, &files, 3, "load", new, OK);
        }
    }
    let files = unwrapped("use crate::a::load;\nfn u() {\n    if let Some(x) = load() {}\n}");
    assert_found("bare call", &files, 5, "load", "u32", SOME);
}

#[test]
fn a_method_that_lost_its_wrapper_is_reported() {
    for (body, usage) in [
        ("k.load().unwrap();", UNWRAP),
        ("k.load().expect(\"x\");", UNWRAP),
        ("k.load()?;", UNWRAP),
        ("if let Some(x) = k.load() {}", SOME),
        ("match k.load() { Some(_) => {} None => {} }", SOME),
    ] {
        let files = on_method(&format!("fn u(k: &crate::a::K) {{ {body} }}"));
        assert_found(body, &files, 3, "K::load", "u32", usage);
    }
    let old = method("&self", OPTION);
    let files = [
        file(LIB, &old, &method("&self", RESULT), &old),
        user("fn u(k: &crate::a::K) { if let Some(x) = k.load() {} }"),
    ];
    assert_found("to a Result", &files, 3, "K::load", RESULT, SOME);
}

#[test]
fn a_new_match_beside_a_migrated_one_is_reported() {
    let first = |body: &str| format!("fn b() {{\n    {body}\n}}\n\nfn pad() {{}}\n");
    let base = first("if let Some(x) = crate::a::load() {}");
    let second = format!("{base}\nfn c() {{\n    if let Some(x) = crate::a::load() {{}}\n}}\n");
    let old = function(OPTION);
    for (new, migrated) in [
        ("u32", "let x = crate::a::load();"),
        (RESULT, "if let Ok(x) = crate::a::load() {}"),
    ] {
        let files = [
            file(LIB, &old, &function(new), &old),
            file(USER, &base, &first(migrated), &second),
        ];
        // The first in the merged text is the new one.
        assert_found(new, &files, 8, "load", new, SOME);
    }
}

#[test]
fn a_constructor_that_may_be_another_is_left_out() {
    let call = "fn u() { if let Some(x) = crate::a::load() {} }";
    let none = "fn u() { match crate::a::load() { None => {} _ => {} } }";
    let mut cases = Vec::new();
    for before in [
        "use crate::m::Some;",
        "use crate::m::None;",
        "use crate::m::{x as Some};",
        "use crate::m::*;",
        "fn v() { use crate::m::Some; }",
        "fn v() { use crate::m::*; }",
        "struct Some(u32);",
        "const None: u32 = 0;",
        "fn v() { const None: u32 = 0; }",
        "enum E { Some(u32), None }\nuse E::*;",
    ] {
        for call in [call, none] {
            cases.push((before, unwrapped(&format!("{before}\n{call}"))));
        }
    }
    for text in [
        "fn u() { use crate::m::Some; if let Some(x) = crate::a::load() {} }",
        "fn u() { use crate::m::*; if let Some(x) = crate::a::load() {} }",
    ] {
        cases.push((text, unwrapped(text)));
    }
    for before in ["use crate::m::Ok;", "use crate::m::Err;", "struct Err(u32);"] {
        let text = format!("{before}\nfn u() {{ if let Ok(x) = crate::a::load() {{}} }}");
        cases.push((before, on_function(RESULT, "u32", &text)));
    }
    no_finding(cases);
    // The other type's names don't matter.
    let files = unwrapped(&format!("use crate::m::Ok;\n{call}"));
    assert_found("Ok", &files, 4, "load", "u32", SOME);
}

#[test]
fn an_unclear_type_is_left_out() {
    let call = "fn u() { if let Some(x) = crate::a::load() {} }";
    let mut cases = Vec::new();
    for new in ["R", "io::Result<u32>", "Result<u32>", "impl T", "Option<u8>", "Vec<u8>"] {
        cases.push((new, on_function(OPTION, new, call)));
    }
    for old in ["R", "impl T", "my::Option<u32>"] {
        cases.push((old, on_function(old, "u32", call)));
    }
    let generic = |returns: &str| format!("pub fn load<T>() -> {returns} {{ todo() }}\n");
    let old = generic(OPTION);
    cases.push(("generic", vec![file(LIB, &old, &generic("T"), &old), user(call)]));
    for before in ["type u32 = Option<u8>;", "use crate::m::Option;", "use crate::m::*;"] {
        let old = format!("{before}\n{}", function(OPTION));
        cases.push((before, vec![lib(&old), user(call)]));
    }
    no_finding(cases);
}

#[test]
fn an_unclear_method_is_left_out() {
    let mut cases = Vec::new();
    for body in ["k.load().unwrap();", "if let Some(x) = k.load() {}"] {
        let call = &format!("fn u(k: &crate::a::K) {{ {body} }}");
        let with = |more: &str| and(on_method(call), same("src/t.rs", more));
        let of = |text: &str| vec![lib(text), user(call)];
        let plain = method("&self", OPTION);
        cases.extend([
            ("a trait has it", with("pub trait T { fn load(&self) -> Option<u32>; }\n")),
            (
                "a trait's impl has it",
                with("impl crate::T for u8 { fn load(&self) -> Option<u8> { None } }\n"),
            ),
            (
                "Deref",
                with("impl std::ops::Deref for crate::a::K { type Target = L; }\n"),
            ),
            ("private", of(&plain.replace("pub fn", "fn"))),
            ("pub(crate)", of(&plain.replace("pub fn", "pub(crate) fn"))),
            (
                "trait impl only",
                of("pub struct K;\nimpl T for K { fn load(&self) -> Option<u32> { None } }\n"),
            ),
            (
                "untyped let",
                on_method(&format!("fn u() {{ let k = crate::a::K; {body} }}")),
            ),
            ("closure parameter", on_method(&format!("fn u() {{ h(|k| {{ {body} }}); }}"))),
            (
                "typed closure parameter",
                on_method(&format!("fn u() {{ h(|k: &crate::a::K| {{ {body} }}); }}")),
            ),
            (
                "value for &self",
                on_method(&format!("fn u(k: crate::a::K) {{ {body} }}")),
            ),
        ]);
    }
    let own = "pub trait U { fn unwrap(self) -> Self; }\n";
    let call = "fn u(k: &crate::a::K) { k.load().unwrap(); }";
    cases.push(("a trait's unwrap", and(on_method(call), same("src/t.rs", own))));
    // A known miss: the pattern binds the receiver's name again.
    let again = "fn u(k: &crate::a::K) { if let Some(k) = k.load() {} }";
    cases.push(("bound again", on_method(again)));
    no_finding(cases);
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let on_function = "fn u() { if let Some(x) = crate::a::load() {} }\n";
    let on_method = "fn u(k: &crate::a::K) { k.load().unwrap(); }\n";
    for (text, call) in [
        (function(OPTION), on_function),
        (method("&self", OPTION), on_method),
    ] {
        let twice = format!("{call}{}", call.replace("fn u", "fn v"));
        let changing = text.replace(OPTION, "u32");
        let with = |f: File| vec![lib(&text), f];
        no_finding(vec![
            ("the changing side adds it", with(file(USER, "", call, ""))),
            ("in base, left alone", with(same(USER, call))),
            ("in base, one more", with(file(USER, call, call, &twice))),
            ("both sides add it", with(file(USER, "", call, call))),
            ("broken elsewhere", and(with(user(call)), same("src/c.rs", call))),
            (
                "the calling side does both",
                vec![file(LIB, &text, &text, &changing), user(call)],
            ),
            (
                "both sides change the type",
                vec![file(LIB, &text, &changing, &changing), user(call)],
            ),
        ]);
    }
    // These never fit the old type.
    let some = "fn u() { if let Some(x) = crate::a::load() {} }";
    let ok = "fn u() { if let Ok(x) = crate::a::load() {} }";
    no_finding(vec![
        ("Ok on an Option", self::on_function(OPTION, "u32", ok)),
        ("Ok on an Option, now a Result", self::on_function(OPTION, RESULT, ok)),
        ("Some on a Result", self::on_function(RESULT, "u32", some)),
        ("Some on a number", self::on_function("u32", OPTION, some)),
        ("Some on a number, now a Result", self::on_function("u32", RESULT, some)),
    ]);
}

#[test]
fn a_pattern_that_may_fit_is_left_out() {
    let mut cases = Vec::new();
    for body in [
        "match crate::a::load() { _ => {} }",
        "match crate::a::load() { x => {} }",
        "match crate::a::load() { x if x == None => {} _ => {} }",
        "match crate::a::load() { #[cfg(unix)] Some(_) => {} _ => {} }",
        "match crate::a::load() { Some(_) => {} Ok(_) => {} _ => {} }",
        "match crate::a::load().ok() { Some(_) => {} None => {} }",
        "match f(crate::a::load()) { Some(_) => {} None => {} }",
        "match x { Some(_) => { crate::a::load(); } None => {} }",
        "if let Some(x) = f(crate::a::load()) {}",
        "if let Some(x) = y { crate::a::load(); }",
        "if let x = crate::a::load() {}",
        "let Some(x) = y else { crate::a::load(); return };",
        "matches!(crate::a::load(), Some(_));",
        // Known misses.
        "match &crate::a::load() { Some(_) => {} None => {} }",
        "if let Option::Some(x) = crate::a::load() {}",
        "if let y @ Some(_) = crate::a::load() {}",
        "let Some(x): Option<u32> = crate::a::load() else { return };",
    ] {
        cases.push((body, unwrapped(&format!("fn u() {{ {body} }}"))));
    }
    let ok = "fn u() { let Ok(x) = crate::a::load(); }";
    cases.push(("no else", on_function(RESULT, "u32", ok)));
    let call = "#[cfg(unix)]\nfn u() { if let Some(x) = crate::a::load() {} }";
    cases.push(("cfg", unwrapped(call)));
    for body in ["crate::a::load()?;", "crate::a::load().unwrap();"] {
        cases.push((body, on_function(OPTION, RESULT, &format!("fn u() {{ {body} }}"))));
    }
    no_finding(cases);
}
