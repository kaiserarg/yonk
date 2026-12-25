//! A Rust function one side makes `async`, and a call of it that the other side
//! adds in `vec![..]`, `println!`, `format!` or `assert_eq!` without `.await`
//! (bead yonk-1lp83.194).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
const MODS: &str = "pub mod a;\npub mod b;\n";
const BASE_USER: &str = "pub fn z() {}\n";
const SYNC: &str = "pub fn load() -> i32 {\n    1\n}\n";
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

fn finding(path: &str, side: MergeSide) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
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

/// `src/a.rs`, where one side makes the last `fn load` of `base` `async`.
fn lib(base: &str) -> File {
    let at = base.rfind("fn load").unwrap();
    let made = format!("{}async {}", &base[..at], &base[at..]);
    file(LIB, base, &made, base)
}

/// The bead's crate with `lib` as `src/a.rs`, where the other side writes
/// `user` in `src/b.rs`.
fn krate(lib: File, user: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODS), lib, file(USER, BASE_USER, BASE_USER, user)]
}

/// A user of `load` that imports it and has the `items`.
fn imported(items: &str) -> String {
    format!("use crate::a::load;\n\n{items}\n")
}

/// A user of `load` whose function has the `body` and no result.
fn body(body: &str) -> String {
    imported(&format!("async fn z() {{\n    {body}\n}}"))
}

/// Exactly one finding, in `src/b.rs`, in both side orders.
fn assert_reported(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [finding(USER, side)], "{name} ({side:?})");
    }
}

fn nothing_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

fn silent(user: &str) {
    nothing_found(user, &krate(lib(SYNC), user));
}

const VEC_CALL: &str = "pub fn u() -> Vec<i32> { vec![crate::a::load()] }\n";
const PRINT_CALL: &str = "pub fn u() { println!(\"{}\", crate::a::load()); }\n";

#[test]
fn the_beads_case_is_reported() {
    let files = [
        same("src/lib.rs", MODS),
        lib("pub fn load() -> i32 { 1 }\n"),
        new(USER, VEC_CALL),
    ];
    assert_reported("bead", &files);
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours made `load` async, but theirs added a call that uses its result without `.await`"
    );
}

#[test]
fn an_element_of_a_vec_with_a_written_type_is_reported() {
    for items in [
        "fn z() -> Vec<i32> { vec![1, load()] }",
        "fn z() -> Vec<i32> { vec![load(), 1,] }",
        "fn z() -> Vec<i32> { vec![load(); 2] }",
        "fn z() -> Vec<i32> { vec![/* one */ load() /* two */] }",
        "fn z() -> Vec<i32> { vec!(load()) }",
        "fn z() -> Vec<i32> { std::vec![load()] }",
        "fn z() -> Vec<i32> { (vec![load()]) }",
        "fn z() -> Vec<i32> { let x = 1; vec![load()] /* end */ }",
        "fn z() -> Vec<i32> { return vec![load()]; }",
        "fn z(x: bool) -> Vec<i32> { if x { return vec![load()]; } Vec::new() }",
        "async fn z() -> Vec<i32> { vec![load()] }",
        "fn z() -> std::vec::Vec<i32> { vec![load()] }",
        "fn z() { let v: Vec<i32> = vec![load()]; }",
        "struct S;\nimpl S { fn z(&self) -> Vec<i32> { vec![load()] } }",
        "mod t { use super::*; fn z() -> Vec<i32> { vec![crate::a::load()] } }",
    ] {
        assert_reported(items, &krate(lib(SYNC), &imported(items)));
    }
    for of in ["String", "Option<i32>", "Result<i32, E>", "Vec<u8>", "()"] {
        let user = imported(&format!("fn z() -> Vec<{of}> {{ vec![load()] }}"));
        assert_reported(of, &krate(lib(&SYNC.replace("i32", of)), &user));
    }
}

#[test]
fn an_argument_that_is_shown_or_compared_is_reported() {
    for used in [
        r#"println!("{}", load());"#,
        r#"println!("{} {}", 1, load(),);"#,
        r#"println!("{}", crate::a::load());"#,
        r#"let s = format!("{:?}", load());"#,
        "assert_eq!(load(), 1);",
        "assert_eq!(1, load());",
        r#"assert_eq!(1, 1, "{}", load());"#,
        r#"std::println!("{}", load());"#,
        r#"::std::println!("{}", load());"#,
        "core::assert_eq!(load(), 1);",
    ] {
        assert_reported(used, &krate(lib(SYNC), &body(used)));
    }
    let user = "use crate::a;\nfn z() -> String { format!(\"{:?}\", a::load()) }\n";
    assert_reported("imported module", &krate(lib(SYNC), user));
    // A result type we don't know was still shown.
    let job = lib(&SYNC.replace("i32", "Job"));
    assert_reported("Job", &krate(job, &body(r#"println!("{}", load());"#)));
}

#[test]
fn futures_collected_on_purpose_are_left_out() {
    for used in [
        "join_all(vec![load()]).await;",
        "let r: Vec<i32> = join_all(vec![load()]).await;",
        "let f = FuturesUnordered::from_iter(vec![load()]);",
        "let v = vec![load()]; join_all(v).await;",
        "let v: Vec<_> = vec![load()]; join_all(v).await;",
        "let v: Vec<Job> = vec![load()];",
        "let v: Vec<BoxFuture<'static, i32>> = vec![load()];",
        "let v: Vec<Pin<Box<dyn Future<Output = i32>>>> = vec![load()];",
        "let v: Vec<i32, A> = vec![load()];",
        "let v: Vec = vec![load()];",
        "let v: Bag<i32> = vec![load()];",
        "vec![load()];",
        "for f in vec![load()] { f.await; }",
    ] {
        silent(&body(used));
    }
    for items in [
        "fn z() -> Vec<impl Future<Output = i32>> { vec![load()] }",
        "fn z() -> Vec<i32> { let f = || vec![load()]; Vec::new() }",
        "fn z() -> Vec<i32> { let f = || { vec![load()] }; Vec::new() }",
        "fn z() -> Vec<i32> { let f = || { return vec![load()]; }; Vec::new() }",
        "fn z() -> Vec<i32> { let f = async { vec![load()] }; Vec::new() }",
        "fn z() -> Vec<i32> { let f = async { return vec![load()]; }; Vec::new() }",
        "fn z() -> Vec<i32> { vec![load()]; Vec::new() }",
        "fn z() -> Vec<i32> { run(vec![load()]) }",
        "fn z() -> Vec<i32> { vec![load()].into_iter().map(run).collect() }",
    ] {
        silent(&imported(items));
    }
}

#[test]
fn other_macros_are_left_out() {
    for used in [
        "assert_ne!(load(), 1);",
        r#"print!("{}", load());"#,
        "dbg!(load());",
        "tokio::join!(load(), load());",
        "let v: Vec<i32> = my::vec![load()];",
        r#"my::println!("{}", load());"#,
        r#"info!("{}", load());"#,
        r#"my!(println!("{}", load()));"#,
    ] {
        silent(&body(used));
    }
}

#[test]
fn an_argument_that_is_not_just_the_call_is_left_out() {
    for argument in [
        "load().await",
        "(load().await)",
        "k.load()",
        "f(load())",
        "|| load()",
        "x = load()",
        "&load()",
        "load().map(f)",
        "load",
        "load![]",
        "S { f: load() }",
        "T::load()",
        "<T as L>::load()",
        "other(\"load()\")",
    ] {
        for used in [
            format!("let v: Vec<i32> = vec![{argument}];"),
            format!("println!(\"{{}}\", {argument});"),
            format!("let s = format!(\"{{}}\", {argument});"),
            format!("assert_eq!({argument}, 1);"),
        ] {
            silent(&body(&used));
        }
    }
    for used in ["println!();", "println!(load());", "assert_eq!(1, 1, load());", "assert_eq!();"] {
        silent(&body(used));
    }
}

#[test]
fn a_macro_that_may_be_another_one_is_left_out() {
    let calls = [
        ("vec", "let v: Vec<i32> = vec![load()];"),
        ("println", r#"println!("{}", load());"#),
        ("format", r#"let s = format!("{}", load());"#),
        ("assert_eq", "assert_eq!(load(), 1);"),
    ];
    for (m, used) in calls {
        let user = body(used);
        for before in [
            format!("use my::{m};\n"),
            format!("use my::{{x, y as {m}}};\n"),
            "use my::*;\n".to_string(),
            // The parent is another file, whose imports are not looked at.
            "use super::*;\n".to_string(),
            format!("macro_rules! {m} {{ () => {{}} }}\n"),
        ] {
            silent(&format!("{before}{user}"));
        }
        silent(&body(&format!("use my::*; {used}")));
        let nested = format!("use my::{m};\nmod t {{\n    use super::*;\n{user}}}\n");
        silent(&nested);
        for root in [
            format!("macro_rules! {m} {{ () => {{}} }}\n{MODS}"),
            format!("macro_rules!\n    {m} {{ () => {{}} }}\n{MODS}"),
            format!("#[macro_use]\nextern crate my;\n{MODS}"),
        ] {
            let mut files = krate(lib(SYNC), &user);
            files[0] = same("src/lib.rs", &root);
            nothing_found(&root, &files);
            // A file that can't be parsed, whose text is all there is to go by.
            files[0] = same("src/lib.rs", &format!("{root}fn (\n"));
            for side in SIDES {
                assert_eq!(findings(&files, side), [], "broken: {root} ({side:?})");
            }
        }
        let mut files = krate(lib(SYNC), &user);
        files[0] = same("src/lib.rs", &format!("macro_rules! my_{m} {{ () => {{}} }}\n{MODS}"));
        assert_reported("a macro of another name", &files);
    }
}

#[test]
fn another_function_of_that_name_is_left_out() {
    for used in [
        "let load = || 1; let v: Vec<i32> = vec![load()];",
        r#"let load = || 1; println!("{}", load());"#,
        "fn load() -> i32 { 1 } assert_eq!(load(), 1);",
    ] {
        silent(&body(used));
    }
    silent("fn z() { println!(\"{}\", load()); }\n");
    silent("use crate::c::load;\nfn z() { println!(\"{}\", load()); }\n");
}

#[test]
fn a_function_that_returned_a_future_is_left_out() {
    let future = || lib(&SYNC.replace("i32", "BoxFuture<'static, i32>"));
    for user in [VEC_CALL, PRINT_CALL] {
        nothing_found(user, &krate(future(), user));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for call in [VEC_CALL, PRINT_CALL] {
        assert_reported(call, &[same("src/lib.rs", MODS), lib(SYNC), new(USER, call)]);
        let made = lib(SYNC).marking;
        for (name, files) in [
            ("one side does both", vec![lib(SYNC), file(USER, BASE_USER, call, BASE_USER)]),
            (
                "the other does both",
                vec![file(LIB, SYNC, SYNC, &made), file(USER, BASE_USER, BASE_USER, call)],
            ),
            ("call in base", vec![lib(SYNC), same(USER, call)]),
            ("the marking side has one", vec![lib(SYNC), new(USER, call), same("src/c.rs", call)]),
            ("both sides mark it", vec![file(LIB, SYNC, &made, &made), new(USER, call)]),
            ("async in base", vec![same(LIB, &made), new(USER, call)]),
        ] {
            let files = [vec![same("src/lib.rs", MODS)], files].concat();
            nothing_found(&format!("{call}: {name}"), &files);
        }
    }
}
