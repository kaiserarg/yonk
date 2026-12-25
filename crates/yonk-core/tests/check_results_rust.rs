//! A Rust function one side makes return a `Result` or `Option` (or no longer
//! return one), and a call that uses the old result the other side adds (bead
//! yonk-1lp83.215).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

/// A file the calling side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const LIB: &str = "src/a.rs";
const USER: &str = "src/b.rs";
const RESULT: &str = "Result<i32, String>";

/// `load` with the return type `returns`; none if that is empty.
fn load(returns: &str) -> String {
    let arrow = if returns.is_empty() { "" } else { " -> " };
    format!("pub fn load(){arrow}{returns} {{\n    todo()\n}}\n")
}

/// `src/a.rs`, where one side changes the return type of `load`.
fn changed(old: &str, new: &str) -> File {
    file(LIB, &load(old), &load(new), &load(old))
}

/// `load` made to return a `Result`, and `text` in a new file.
fn wrapped(text: &str) -> Vec<File> {
    vec![changed("i32", RESULT), new(USER, text)]
}

/// The other way around.
fn unwrapped(text: &str) -> Vec<File> {
    vec![changed(RESULT, "i32"), new(USER, text)]
}

/// An import of `load`, and `body` in a new function.
fn used(body: &str) -> String {
    format!("use crate::a::load;\n\nfn b() {{\n    {body}\n}}\n")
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

/// The finding for `load`, which returned `old` and now returns `new`.
fn finding(path: Option<&str>, side: MergeSide, old: &str, new: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let or_unit = |t| if str::is_empty(t) { "()" } else { t };
    let (old, new) = (or_unit(old), or_unit(new));
    let usage = match new.contains('<') {
        true => format!("uses its result as `{old}`"),
        false => "uses `?`, `.unwrap()` or `.expect(..)` on its result".to_string(),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: "load".into(),
        side: Some(side),
        message: format!("{s} made `load` return `{new}`, but {o} added a call that {usage}"),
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
fn assert_found(name: &str, files: &[File], path: &str, old: &str, new: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(Some(path), side, old, new);
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_wrapped(name: &str, text: &str) {
    assert_found(name, &wrapped(text), USER, "i32", RESULT);
}

fn assert_unwrapped(name: &str, text: &str) {
    assert_found(name, &unwrapped(text), USER, RESULT, "i32");
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

const MANIFEST: &str = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const MODULES: &str = "pub mod a;\npub mod b;\n";

/// The bead's cases, as written there.
#[test]
fn the_new_call_is_reported_once() {
    let plain = "pub fn load() -> i32 { 1 }\n";
    let result = "pub fn load() -> Result<i32, String> { Ok(1) }\n";
    for (name, base, changing, call, old, returns, usage) in [
        (
            "rs-result-return",
            plain,
            result,
            "pub fn u() -> i32 { crate::a::load() + 1 }\n",
            "i32",
            RESULT,
            "theirs made `load` return `Result<i32, String>`, but ours added a call that uses its \
             result as `i32`",
        ),
        (
            "rs-result-dropped",
            result,
            plain,
            "pub fn u() -> Result<i32, String> { let x = crate::a::load()?; Ok(x) }\n",
            RESULT,
            "i32",
            "theirs made `load` return `i32`, but ours added a call that uses `?`, `.unwrap()` or \
             `.expect(..)` on its result",
        ),
    ] {
        let files = [
            same("Cargo.toml", MANIFEST),
            same("src/lib.rs", MODULES),
            file(LIB, base, changing, base),
            new(USER, call),
        ];
        assert_found(name, &files, USER, old, returns);
        let found = findings(&files, MergeSide::Theirs);
        assert_eq!(found[0].message, usage, "{name}");
        // `yonk check` exits 2 on every other kind.
        assert_ne!(found[0].kind, FindingKind::BothEdited, "{name}");
    }
}

#[test]
fn every_plain_use_is_reported() {
    for body in [
        "load() + 1;",
        "load() - 1;",
        "load() * 2;",
        "load() / 2;",
        "load() % 2;",
        "load() << 2;",
        "load() >> 2;",
        "load() & 2;",
        "load() | 2;",
        "load() ^ 2;",
        "1 + load();",
        "2 << load();",
        "load() == 1;",
        "1 != load();",
        "load() < 1;",
        "1 >= load();",
        "load() + -1;",
        "load() + (1);",
        "load() + &1;",
        "load() + 1.5;",
        "load() == \"x\";",
        "load() == r\"x\";",
        "load() == 'x';",
        "load() == true;",
        "load() && x;",
        "x || load();",
        "-load();",
        "!load();",
        "load() as i64;",
        "((load())) + 1;",
        "let x = load() + 1;",
        "if load() > 1 {}",
        "c(load() + 1);",
        "let c = || load() + 1;",
        "match x { _ => load() + 1 };",
        "load() + 1; let _ = load();",
    ] {
        assert_wrapped(body, &used(body));
    }
}

#[test]
fn a_plain_functions_result_is_reported() {
    for (name, item) in [
        ("last", "fn b() -> i32 { load() }"),
        ("after others", "fn b() -> i32 { c(); (load()) /* x */ }"),
        ("return", "fn b() -> i32 { return load(); }"),
        ("early return", "fn b(x: bool) -> i32 { if x { return load(); } 1 }"),
        ("async fn", "async fn b() -> i32 { load() }"),
        ("method", "impl S { fn b(&self) -> i32 { load() } }"),
        ("test", "#[test]\nfn b() -> i32 { load() }"),
        ("tests", "#[cfg(test)]\nmod t { fn b() -> i32 { crate::a::load() } }"),
        ("inline", "#[inline]\nfn b() -> i32 { load() }"),
    ] {
        assert_wrapped(name, &format!("use crate::a::load;\n{item}\n"));
    }
    for (old, returns) in [("", ""), ("()", " -> ()"), ("String", " -> String")] {
        let text = format!("fn b(){returns} {{ crate::a::load() }}\n");
        let files = [changed(old, RESULT), new(USER, &text)];
        assert_found(old, &files, USER, old, RESULT);
    }
}

#[test]
fn every_use_as_a_result_is_reported() {
    for body in [
        "load()?;",
        "let x = load()?;",
        "(load())?;",
        "c(load()?);",
        "load().unwrap();",
        "(load()).unwrap() + 1;",
        "load().expect(\"x\");",
        "load().expect(\"x\",);",
    ] {
        assert_unwrapped(body, &used(body));
    }
}

#[test]
fn every_known_type_is_followed() {
    for plain in ["", "()", "bool", "u8", "f64", "char", "usize", "String"] {
        for other in [
            "Option<i32>",
            "Result<(), Box<dyn Error>>",
            "Result<Vec<u8>, my::Error>",
            "std::result::Result<i32, String>",
            "core::option::Option<i32>",
        ] {
            let name = format!("{plain} and {other}");
            let files = [changed(plain, other), new(USER, &used("load() == 1;"))];
            assert_found(&name, &files, USER, plain, other);
            let files = [changed(other, plain), new(USER, &used("load()?;"))];
            assert_found(&name, &files, USER, other, plain);
        }
    }
    // A long type is written on one line.
    let long = "Result<\n    i32,\n    String,\n>";
    let files = [changed("i32", long), new(USER, &used("load() + 1;"))];
    assert_found("long", &files, USER, "i32", "Result< i32, String, >");
}

#[test]
fn every_way_to_name_the_function_is_reported() {
    for (name, text) in [
        ("crate path", "fn b() { crate::a::load() + 1; }\n"),
        ("super path", "fn b() { super::a::load() + 1; }\n"),
        ("raw identifier", "fn b() { crate::a::r#load() + 1; }\n"),
        ("import", "use crate::a::load;\nfn b() { load() + 1; }\n"),
        ("import in a list", "use crate::{a::{load}};\nfn b() { load() + 1; }\n"),
        ("module import", "use crate::a;\nfn b() { a::load() + 1; }\n"),
        ("module import as", "use crate::a as x;\nfn b() { x::load() + 1; }\n"),
        ("type arguments", "fn b() { crate::a::load::<u8>() + 1; }\n"),
    ] {
        assert_wrapped(name, text);
    }
}

#[test]
fn a_call_in_the_same_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let with = |returns: &str, more: &str| format!("{}{pad}{more}", load(returns));
    for (name, more) in [
        ("beside it", "\nfn b() { load() + 1; }\n"),
        ("self path", "\nfn b() { self::load() + 1; }\n"),
        ("super glob", "\nmod tests {\n    use super::*;\n\n    fn b() { load() + 1; }\n}\n"),
    ] {
        let f = file(LIB, &with("i32", ""), &with(RESULT, ""), &with("i32", more));
        assert_found(name, std::slice::from_ref(&f), LIB, "i32", RESULT);
        for side in SIDES {
            let (ours, theirs) = versions(&f, side);
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [finding(None, side, "i32", RESULT)], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_new_call_beside_a_migrated_one_is_reported() {
    let first = |call: &str| {
        format!("use crate::a::load;\n\nfn b() {{\n    {call} + 1;\n}}\n\nfn pad() {{}}\n")
    };
    let base = first("load()");
    let second = format!("{base}\nfn c() {{\n    load() + 1;\n}}\n");
    let user = file(USER, &base, &first("load().unwrap()"), &second);
    assert_found("second call", &[changed("i32", RESULT), user], USER, "i32", RESULT);
}

#[test]
fn a_type_that_may_be_another_is_left_out() {
    // Both ways, with `before` above the function.
    let both = |before: &str, a: &str, b: &str| {
        let text = |returns| format!("{before}\n{}", load(returns));
        let one = |old, returns| file(LIB, &text(old), &text(returns), &text(old));
        [
            vec![one(a, b), new(USER, &used("load() + 1;"))],
            vec![one(b, a), new(USER, &used("load()?; load().unwrap();"))],
        ]
    };
    for (name, before, plain, other) in [
        ("alias", "type R = Result<i32, String>;", "i32", "R"),
        ("alias of a number", "type N = i32;", "N", RESULT),
        ("io::Result", "use std::io;", "i32", "io::Result<i32>"),
        ("Result<T>", "use std::io::Result;", "i32", "Result<i32>"),
        ("own Result", "struct Result<A, B>(A, B);", "i32", RESULT),
        ("imported Result", "use my::Result;", "i32", RESULT),
        ("imported as Result", "use my::R as Result;", "i32", RESULT),
        ("own Option", "enum Option<T> { A(T) }", "i32", "Option<i32>"),
        ("own String", "struct String;", "String", "Option<i32>"),
        ("own i32", "struct i32;", "i32", RESULT),
        ("glob import", "use my::prelude::*;", "i32", RESULT),
        ("type parameter", "impl<Result> S<Result> {}", "i32", RESULT),
        ("own module core", "mod core {}", "i32", "core::option::Option<i32>"),
        ("own type", "", "Foo", RESULT),
        ("path", "", "my::Foo", RESULT),
        ("impl", "", "impl Trait", RESULT),
        ("reference", "", "&'static str", "Option<i32>"),
        ("vector", "", "Vec<u8>", RESULT),
        ("tuple", "", "(i32, i32)", RESULT),
        ("never", "", "!", RESULT),
        ("wrapped before", "", "Option<i32>", RESULT),
        ("number", "", "i32", "u8"),
    ] {
        for files in both(before, plain, other) {
            no_finding(vec![(name, files)]);
        }
    }
}

#[test]
fn a_use_that_may_fit_is_left_out() {
    for body in [
        "load();",
        "let x = load();",
        "let x: i32 = load();",
        "match load() { _ => {} }",
        "if let Ok(x) = load() {}",
        "f(load());",
        "s.f(load());",
        "S { f: load() };",
        "(load(), 1);",
        "println!(\"{}\", load() + 1);",
        "load() == other();",
        "load() == Ok(1);",
        "load() + x;",
        "x + load();",
        "x += load();",
        "&load();",
        "*load();",
        "load()?;",
        "load().unwrap() + 1;",
        "load().unwrap_or(1);",
        "let f = load;",
    ] {
        no_finding(vec![(body, wrapped(&used(body)))]);
    }
    for body in [
        "load();",
        "load() + 1;",
        "match load() { Ok(_) => {} _ => {} }",
        "if let Ok(x) = load() {}",
        "f(load());",
        "load().ok();",
        "load().unwrap;",
        "load().unwrap(1);",
        "load().expect();",
        "f(load()).unwrap();",
        "f(load())?;",
        "println!(\"{}\", load().unwrap());",
    ] {
        no_finding(vec![(body, unwrapped(&used(body)))]);
    }
}

#[test]
fn a_result_of_something_else_is_left_out() {
    let tail = |item: &str| wrapped(&format!("use crate::a::load;\n{item}\n"));
    no_finding(vec![
        ("Result", tail("fn b() -> Result<i32, String> { load() }")),
        ("alias", tail("fn b() -> R { load() }")),
        ("generic", tail("fn b<T>() -> T { load() }")),
        ("own String", tail("struct String;\nfn b() -> String { load() }")),
        ("glob", tail("use my::*;\nfn b() -> i32 { load() }")),
        ("closure", tail("fn b() -> i32 { let f = || load(); 1 }")),
        ("closure block", tail("fn b() -> i32 { c(|| { load() }); 1 }")),
        ("return in a closure", tail("fn b() -> i32 { c(|| { return load(); }); 1 }")),
        ("async block", tail("fn b() -> i32 { c(async { load() }); 1 }")),
        ("return in async", tail("fn b() -> i32 { c(async { return load(); }); 1 }")),
        ("block", tail("fn b() -> i32 { let x = { load() }; 1 }")),
        ("not last", tail("fn b() -> i32 { load(); 1 }")),
    ]);
}

#[test]
fn another_function_of_that_name_is_left_out() {
    let cases = [
        ("method", "use crate::a::load;\nfn b(s: S) { s.load() + 1; }\n"),
        ("associated", "fn b<T: L>() { T::load() + 1; }\n"),
        ("own function", "fn load() {}\nfn b() { load() + 1; }\n"),
        ("other module", "mod c { pub fn load() {} }\nfn b() { c::load() + 1; }\n"),
        ("other import", "use crate::c::load;\nfn b() { load() + 1; }\n"),
        ("other crate", "use other::a::load;\nfn b() { load() + 1; }\n"),
        ("other crate's path", "fn b() { other::a::load() + 1; }\n"),
        ("root path", "fn b() { ::a::load() + 1; }\n"),
        ("no import", "fn b() { load() + 1; }\n"),
        ("glob import", "use crate::a::*;\nfn b() { load() + 1; }\n"),
        ("cfg import", "#[cfg(unix)]\nuse crate::a::load;\nfn b() { load() + 1; }\n"),
        ("variable", "use crate::a::load;\nfn b() { let load = || 1; load() + 1; }\n"),
        ("parameter", "use crate::a::load;\nfn b(load: fn() -> i32) { load() + 1; }\n"),
        ("closure parameter", "use crate::a::load;\nfn b() { c(|load| load() + 1); }\n"),
        ("nested function", "use crate::a::load;\nfn b() { fn load() {} load() + 1; }\n"),
        ("import in a function", "fn b() { use crate::c::load; load() + 1; }\n"),
        ("glob in a function", "use crate::a::load;\nfn b() { use crate::c::*; load() + 1; }\n"),
    ];
    no_finding(cases.map(|(name, text)| (name, wrapped(text))).into());
    let outside = "fn b() { crate::a::load() + 1; }\n";
    no_finding(vec![
        ("test crate", vec![changed("i32", RESULT), new("tests/x.rs", outside)]),
        ("own crate", vec![changed("i32", RESULT), new("other/src/b.rs", outside)]),
    ]);
}

#[test]
fn an_unclear_function_is_left_out() {
    let user = || new(USER, &used("load() + 1;"));
    let lib = |before: &str, after: &str| {
        let text = |returns| format!("{before}{}{after}", load(returns));
        file(LIB, &text("i32"), &text(RESULT), &text("i32"))
    };
    let made = |before: &str, after: &str| vec![lib(before, after), user()];
    let is_async = |base: &str, changing: &str| vec![file(LIB, base, changing, base), user()];
    let with = |f: File| vec![changed("i32", RESULT), user(), f];
    no_finding(vec![
        (
            "cfg pair",
            made("#[cfg(unix)]\n", "\n#[cfg(windows)]\npub fn load() -> i32 {\n    2\n}\n"),
        ),
        ("two definitions", made("", "\npub fn load() -> i32 {\n    2\n}\n")),
        ("cfg", made("#[cfg(unix)]\n", "")),
        ("cfg of the file", made("#![cfg(unix)]\n", "")),
        ("unknown attribute", made("#[wrap::it]\n", "")),
        ("#[path]", with(same("src/lib.rs", "#[path = \"x.rs\"]\nmod a;\n"))),
        (
            "path in cfg_attr",
            with(same("src/lib.rs", "#[cfg_attr(unix, path = \"x.rs\")]\nmod a;\n")),
        ),
        ("a/mod.rs", with(same("src/a/mod.rs", "pub fn x() {}\n"))),
        ("inline module", with(same("src/lib.rs", "mod a { pub fn x() {} }\n"))),
        (
            "async",
            is_async("pub async fn load() -> i32 { 1 }\n", "pub async fn load() -> Option<i32> { x }\n"),
        ),
        (
            "a method",
            is_async(
                "pub fn load() -> i32 { 1 }\nimpl S {\n    fn load() -> i32 { 1 }\n}\n",
                "pub fn load() -> i32 { 1 }\nimpl S {\n    fn load() -> Option<i32> { x }\n}\n",
            ),
        ),
    ]);
}

#[test]
fn an_unclear_call_is_left_out() {
    let call = |before: &str| format!("{before}\nfn b() {{ crate::a::load() + 1; }}\n");
    for before in [
        "#[cfg(unix)]",
        "#[cfg(all(test, unix))]",
        "#[cfg_attr(unix, x)]",
        "#[wrap::it]",
        "#![cfg(unix)]",
    ] {
        no_finding(vec![(before, wrapped(&call(before)))]);
    }
    for body in [
        "#[cfg(unix)]\n    load() + 1;",
        "#[cfg(unix)]\n    let x = load() + 1;",
        "match x { #[cfg(unix)] 1 => load() + 1, _ => 1 };",
    ] {
        no_finding(vec![(body, wrapped(&used(body)))]);
    }
    assert_wrapped("known attributes", &call("/// B.\n#[allow(x)]\n#[test]"));
}

#[test]
fn a_trait_with_unwrap_is_respected() {
    let own = "pub trait T { fn unwrap(self) -> Self; }\n";
    let with = |body: &str| {
        let mut files = unwrapped(&used(body));
        files.push(same("src/t.rs", own));
        files
    };
    no_finding(vec![
        ("unwrap", with("load().unwrap();")),
        ("expect", with("load().expect(\"x\");")),
    ]);
    assert_found("?", &with("load()?;"), USER, RESULT, "i32");
}

#[test]
fn a_file_that_does_not_parse_is_left_out() {
    let broken = "pub fn load() {}\nfn (\n";
    assert!(!parse_entities(rust(), broken).is_ok_and(|p| !p.is_empty()));
    let mut files = wrapped(&used("load() + 1;"));
    files.push(same("src/x.rs", broken));
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (old, returns, body) in [
        ("i32", RESULT, "load() + 1;"),
        (RESULT, "i32", "load()?;"),
    ] {
        let call = &used(body);
        let more = &format!("{call}\nfn c() {{\n    {body}\n}}\n");
        let made = || changed(old, returns);
        let mut kept = made();
        kept.merged.clone_from(&kept.base);
        let gone = File {
            merged: String::new(),
            ..new(USER, call)
        };
        let both = file(LIB, &load(old), &load(returns), &load(returns));
        let other = file(LIB, &load(old), &load(old), &load(returns));
        no_finding(vec![
            ("one side does both", vec![made(), file(USER, "", call, "")]),
            ("the other side does both", vec![other, new(USER, call)]),
            ("old call left alone", vec![made(), same(USER, call)]),
            ("old call left, one more", vec![made(), file(USER, call, call, more)]),
            ("broken elsewhere", vec![made(), new(USER, call), same("src/c.rs", call)]),
            ("both sides changed it", vec![both, new(USER, call)]),
            ("broken in base", vec![same(LIB, &load(returns)), new(USER, call)]),
            ("merged keeps the old type", vec![kept, new(USER, call)]),
            ("no call in the merged text", vec![made(), gone]),
        ]);
    }
}
