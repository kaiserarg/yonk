//! A Rust function one side makes `async`, and a call that uses its result
//! without `.await` the other side adds (bead yonk-h84ip).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that makes the
/// function `async`, on the side that adds the call, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    marking: String,
    calling: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, marking: &str, calling: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(marking, calling);
    assert_eq!(merged, merge(calling, marking), "{path}");
    File {
        path,
        base: base.into(),
        marking: marking.into(),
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
const SYNC: &str = "pub fn load() -> i32 {\n    1\n}\n";
const ASYNC: &str = "pub async fn load() -> i32 {\n    1\n}\n";
const IMPORT: &str = "use crate::a::load;\n\n";

/// The bead's `src/a.rs`.
fn made_async() -> File {
    file(LIB, SYNC, ASYNC, SYNC)
}

/// The function made `async`, and `text` in a new file.
fn called(text: &str) -> Vec<File> {
    vec![made_async(), new(USER, text)]
}

/// Like [`called`], with the bead's import above `text`.
fn imported(text: &str) -> Vec<File> {
    called(&format!("{IMPORT}{text}"))
}

fn versions(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.marking, &f.calling),
        MergeSide::Theirs => (&f.calling, &f.marking),
    }
}

/// Every finding, of any kind, when `side` makes the function `async`.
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

fn finding(path: Option<&str>, side: MergeSide) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::ArityMismatch,
        symbol: "load".into(),
        side: Some(side),
        message: format!(
            "{s} made `load` async, but {o} added a call that uses its result without `.await`"
        ),
    }
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.marking, &f.calling, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(Some(path), side);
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

/// The bead's import, and `body` in a new function.
fn used(body: &str) -> Vec<File> {
    imported(&format!("fn b() {{\n    {body}\n}}\n"))
}

/// `load` with return type `returns`, made `async`.
fn returning(returns: &str) -> File {
    let base = format!("pub fn load(){returns} {{\n    todo()\n}}\n");
    file(LIB, &base, &format!("pub async {}", &base[4..]), &base)
}

#[test]
fn the_new_call_is_reported_once() {
    let files = imported("pub fn b() -> i32 {\n    load() + 1\n}\n");
    assert_found("bead", &files, USER);
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs made `load` async, but ours added a call that uses its result without `.await`"
    );
}

#[test]
fn every_use_a_future_does_not_allow_is_reported() {
    for body in [
        "load() + 1",
        "load() - 1",
        "load() * 2",
        "load() / 2",
        "load() % 2",
        "load() << 2",
        "load() & 2",
        "1 + load()",
        "2 - load()",
        "2 * load()",
        "2 / load()",
        "2 % load()",
        "load() == 1",
        "1 != load()",
        "load() < 1",
        "1 >= load()",
        "load() && x",
        "x || load()",
        "-load()",
        "!load()",
        "load()?;",
        "let x = load()?;",
        "c(load().x);",
        "load().0",
        "(load().f)()",
        "load().unwrap()",
        "load().len()",
        "load().parse::<i32>()",
        "load();",
        "(load());",
        "(load()) + 1",
        "((load()))?;",
        "let x = load() + 1;",
        "if load() > 1 {}",
        "|| load() + 1",
        "async { load() + 1 }",
        "load() + 1; load().await",
    ] {
        assert_found(body, &used(body), USER);
    }
}

#[test]
fn every_way_to_name_the_function_is_reported() {
    for (name, text) in [
        ("crate path", "fn b() -> i32 { crate::a::load() + 1 }\n"),
        ("super path", "fn b() -> i32 { super::a::load() + 1 }\n"),
        ("raw identifier", "fn b() -> i32 { crate::a::r#load() + 1 }\n"),
        ("import in a list", "use crate::{a::{load}};\nfn b() -> i32 { load() + 1 }\n"),
        ("import in a module", "mod t {\n    use crate::a::load;\n    fn b() -> i32 { load() + 1 }\n}\n"),
        ("method", "use crate::a::load;\nimpl S {\n    fn b(&self) -> i32 { load() + 1 }\n}\n"),
    ] {
        assert_found(name, &called(text), USER);
    }
}

#[test]
fn every_kind_of_function_is_reported() {
    let user = || new(USER, "use crate::a::load;\n\nfn b() { load(); }\n");
    for (name, base, made) in [
        ("unsafe", "pub unsafe fn load() {}\n", "pub async unsafe fn load() {}\n"),
        ("extern", "pub extern \"C\" fn load() {}\n", "pub async extern \"C\" fn load() {}\n"),
        (
            "harmless attributes",
            "/// Loads.\n#[inline]\n// Yes.\n#[tracing::instrument(skip_all)]\npub fn load() -> i32 { 1 }\n",
            "/// Loads.\n#[inline]\n// Yes.\n#[tracing::instrument(skip_all)]\npub async fn load() -> i32 { 1 }\n",
        ),
        (
            "a method of that name beside it",
            "pub fn load() {}\nimpl S { fn load() {} }\n",
            "pub async fn load() {}\nimpl S { fn load() {} }\n",
        ),
    ] {
        assert_found(name, &[file(LIB, base, made, base), user()], USER);
    }

    let generic = file(
        LIB,
        "pub fn load<T>() -> i32 { 1 }\n",
        "pub async fn load<T>() -> i32 { 1 }\n",
        "pub fn load<T>() -> i32 { 1 }\n",
    );
    let user = new(USER, "use crate::a::load;\n\nfn b() -> i32 { load::<u8>() + 1 }\n");
    assert_found("type arguments", &[generic, user], USER);
}

#[test]
fn a_dropped_call_is_reported_when_the_result_was_no_future() {
    for returns in [
        "",
        " -> ()",
        " -> bool",
        " -> String",
        " -> Result<Job, Error>",
        " -> std::io::Result<()>",
        " -> Option<Job>",
        " -> Vec<Job>",
    ] {
        let mut files = used("load();");
        files[0] = returning(returns);
        assert_found(returns, &files, USER);
    }
    for returns in [" -> Job", " -> Job<i32>", " -> my::Job", " -> !", " -> (Job, Job)", " -> &'static str"] {
        let mut files = used("load();");
        files[0] = returning(returns);
        no_finding(vec![(returns, files)]);
        // Its value was used, so it was no future.
        let mut files = used("load().x");
        files[0] = returning(returns);
        assert_found(returns, &files, USER);
    }
}

#[test]
fn a_function_that_may_have_returned_a_future_is_left_out() {
    for returns in [
        " -> impl Future<Output = i32>",
        " -> impl Job",
        " -> BoxFuture<'static, i32>",
        " -> Pin<Box<dyn Job>>",
        " -> Result<BoxFuture<'static, i32>, Error>",
    ] {
        for body in ["load();", "load().len()"] {
            let mut files = used(body);
            files[0] = returning(returns);
            no_finding(vec![(returns, files)]);
        }
    }
    // Only part of a word.
    let mut files = used("load().x");
    files[0] = returning(" -> Simple");
    assert_found("Simple", &files, USER);
}

#[test]
fn a_call_in_the_same_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let with = |f: &str, more: &str| format!("{f}{pad}{more}");
    for (name, more) in [
        ("beside it", "\nfn b() -> i32 { load() + 1 }\n"),
        ("self path", "\nfn b() -> i32 { self::load() + 1 }\n"),
        ("super glob", "\nmod tests {\n    use super::*;\n\n    fn b() -> i32 { load() + 1 }\n}\n"),
    ] {
        let f = file(LIB, &with(SYNC, ""), &with(ASYNC, ""), &with(SYNC, more));
        assert_found(name, std::slice::from_ref(&f), LIB);
        for side in SIDES {
            let (ours, theirs) = versions(&f, side);
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [finding(None, side)], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_new_call_beside_a_migrated_one_is_reported() {
    let first = |f: &str, call: &str| {
        format!("{IMPORT}{f} b() -> i32 {{\n    {call} + 1\n}}\n\nfn pad() {{}}\n")
    };
    let base = first("fn", "load()");
    let migrated = first("async fn", "load().await");
    let second = format!("{base}\nfn c() -> i32 {{\n    load() + 1\n}}\n");
    let user = file(USER, &base, &migrated, &second);
    assert_found("second call", &[made_async(), user], USER);
}

#[test]
fn a_future_used_as_one_is_left_out() {
    for body in [
        "load().await;",
        "load().await + 1",
        "load().await?;",
        "(load()).await;",
        "let f = load();",
        "let _ = load();",
        "f = load();",
        "c(load());",
        "s.c(load());",
        "tokio::spawn(load());",
        "tokio::join!(load(), load());",
        "return load();",
        "return load()",
        "load()",
        "{ load() }",
        "|| load()",
        "async { load() }",
        "match x { _ => load() }",
        "S { f: load() }",
        "(load(), 1)",
        "[load()]",
        "vec![load()]",
        "assert_eq!(load(), 1);",
        "load().boxed()",
        "load().map(f)",
        "load().then(f)",
        "load().unwrap_or_else(f)",
        "load().into()",
        "load().unknown()",
        "load().unknown::<i32>()",
        "&load()",
        "&mut load()",
        "*load()",
        "x | load()",
        "x << load()",
        "x += load();",
    ] {
        no_finding(vec![(body, used(body))]);
    }
}

#[test]
fn the_function_as_a_value_is_left_out() {
    no_finding(vec![
        ("variable", used("let f = load;")),
        ("argument", used("c(load);")),
        ("only imported", called("pub use crate::a::load;\n")),
    ]);
}

#[test]
fn another_function_of_that_name_is_left_out() {
    no_finding(vec![
        ("method", imported("fn b(s: S) { s.load() + 1; }\n")),
        ("associated", called("fn b<T: L>() { T::load() + 1; }\n")),
        ("Self", called("struct S;\nimpl S {\n    fn load() {}\n    fn b() { Self::load() + 1; }\n}\n")),
        ("own function", called("fn load() {}\nfn b() { load() + 1; }\n")),
        ("other module", called("mod c { pub fn load() {} }\nfn b() { c::load() + 1; }\n")),
        ("other import", called("use crate::c::load;\nfn b() { load() + 1; }\n")),
        ("other crate", called("use other::a::load;\nfn b() { load() + 1; }\n")),
        ("no import", called("fn b() { load() + 1; }\n")),
        ("variable", imported("fn b() { let load = || 1; load() + 1; }\n")),
        ("parameter", imported("fn b(load: fn() -> i32) { load() + 1; }\n")),
        ("closure parameter", imported("fn b() { c(|load| load() + 1); }\n")),
        ("field pattern", imported("fn b(s: S) { let S { load } = s; load() + 1; }\n")),
        ("match arm", imported("fn b(s: Option<fn()>) { if let Some(load) = s { load() + 1; } }\n")),
        ("nested function", imported("fn b() { fn load() {} load() + 1; }\n")),
        ("import in a function", imported("fn b() { use crate::c::load; load() + 1; }\n")),
        ("glob in a function", imported("fn b() { use crate::c::*; load() + 1; }\n")),
        (
            "file outside the crate",
            vec![made_async(), new("tests/x.rs", "fn b() { crate::a::load() + 1; }\n")],
        ),
        (
            "crate of its own",
            vec![made_async(), new("other/src/b.rs", "fn b() { crate::a::load() + 1; }\n")],
        ),
    ]);
}

#[test]
fn an_unclear_function_is_left_out() {
    let user = || new(USER, "use crate::a::load;\n\nfn b() { load() + 1; }\n");
    let lib = |before: &str, after: &str| {
        let base = format!("{before}{SYNC}{after}");
        file(LIB, &base, &format!("{before}{ASYNC}{after}"), &base)
    };
    let in_module = |text: &str| format!("#[cfg(unix)]\npub mod m {{\n{text}}}\n");
    no_finding(vec![
        (
            "cfg pair",
            vec![lib("#[cfg(unix)]\n", "\n#[cfg(windows)]\npub fn load() -> i32 {\n    2\n}\n"), user()],
        ),
        ("cfg", vec![lib("#[cfg(unix)]\n", ""), user()]),
        ("unknown attribute", vec![lib("#[wrap::it]\n", ""), user()]),
        ("made sync again", vec![lib("#[tokio::main]\n", ""), user()]),
        ("a test", vec![lib("#[tokio::test]\n", ""), user()]),
        (
            "cfg on the module",
            vec![
                file(LIB, &in_module(SYNC), &in_module(ASYNC), &in_module(SYNC)),
                new(USER, "fn b() { crate::a::m::load() + 1; }\n"),
            ],
        ),
        (
            "#[path]",
            vec![made_async(), user(), same("src/lib.rs", "#[path = \"x.rs\"]\nmod a;\n")],
        ),
        (
            "path in cfg_attr",
            vec![
                made_async(),
                user(),
                same("src/lib.rs", "#[cfg_attr(unix, path = \"x.rs\")]\nmod a;\n"),
            ],
        ),
        (
            "a method made async",
            vec![
                file(
                    LIB,
                    "pub fn load() {}\nimpl S {\n    fn load() {}\n}\n",
                    "pub fn load() {}\nimpl S {\n    async fn load() {}\n}\n",
                    "pub fn load() {}\nimpl S {\n    fn load() {}\n}\n",
                ),
                user(),
            ],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_left_out() {
    let broken = "pub fn load() {}\nfn (\n";
    assert!(!parse_entities(rust(), broken).is_ok_and(|p| !p.is_empty()));
    let mut files = imported("fn b() { load() + 1; }\n");
    files.push(same("src/x.rs", broken));
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let call = "use crate::a::load;\n\nfn b() { load() + 1; }\n";
    let more = format!("{call}\nfn c() {{ load() + 1; }}\n");
    let kept = {
        let mut f = made_async();
        f.merged.clone_from(&f.base);
        f
    };
    no_finding(vec![
        (
            "one side does both",
            vec![made_async(), file(USER, "", call, "")],
        ),
        ("one side does both, the other way", vec![file(LIB, SYNC, SYNC, ASYNC), new(USER, call)]),
        ("old call left alone", vec![made_async(), same(USER, call)]),
        ("old call left, one more", vec![made_async(), file(USER, call, call, &more)]),
        (
            "broken in another file",
            vec![made_async(), new(USER, call), same("src/c.rs", call)],
        ),
        ("both sides", vec![file(LIB, SYNC, ASYNC, ASYNC), new(USER, call)]),
        ("async in base", vec![same(LIB, ASYNC), new(USER, call)]),
        ("made sync", vec![file(LIB, ASYNC, SYNC, ASYNC), new(USER, call)]),
        ("merged keeps it sync", vec![kept, new(USER, call)]),
        (
            "no call in the merged text",
            vec![made_async(), File { merged: String::new(), ..new(USER, call) }],
        ),
    ]);
}
