//! A call of a Rust function that one side makes `unsafe`, in the arguments of a
//! standard macro: `println!("{}", crate::a::load())` (bead yonk-1lp83.193).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that makes the
/// function `unsafe`, on the side that adds the call, and merged.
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

const LIB: &str = "src/a.rs";
const U: &str = "src/u.rs";
const MODS: &str = "pub mod a;\npub mod u;\n";
const BASE_USER: &str = "pub fn u() -> i32 {\n    0\n}\n";
const FREE: &str = "pub fn load() -> i32 {\n    1\n}\n";
const METHOD: &str = "pub struct K;

impl K {
    pub fn load(&self) -> i32 {
        1
    }
}
";
/// `base` with its last `fn load` made `unsafe`.
fn made(base: &str) -> String {
    let at = base.rfind("fn load").unwrap();
    format!("{}unsafe {}", &base[..at], &base[at..])
}

/// `src/a.rs`, where one side makes the last `fn load` of `base` `unsafe`.
fn lib(base: &str) -> File {
    file(LIB, base, &made(base), base)
}

/// A crate with `lib` as `src/a.rs`, where the other side writes `user`.
fn krate(lib: File, user: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODS), lib, file(U, BASE_USER, BASE_USER, user)]
}

/// Every finding, of any kind, when `side` makes the function `unsafe`.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.marking, &f.calling),
                MergeSide::Theirs => (&f.calling, &f.marking),
            };
            FileVersions { path: f.path, base: &f.base, ours, theirs, merged: &f.merged }
        })
        .collect();
    check_merge(&versions)
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files {
        for src in [&f.base, &f.marking, &f.calling, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, that names `label`, in both side orders.
fn found_in(name: &str, files: &[File], path: &str, label: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: "load".into(),
            side: Some(side),
            message: format!(
                "{s} made `{label}` unsafe, but {o} added a call outside an `unsafe` block"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn nothing_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

/// `src/a.rs` of the bead, with the call in `user`.
fn free(user: &str) -> Vec<File> {
    krate(lib(FREE), user)
}

/// Each user has one finding for the free function.
fn all_found(users: &[(&str, &str)]) {
    for (name, user) in users {
        found_in(name, &free(&format!("{user}\n")), U, "load");
    }
}

/// Nothing is found for any user.
fn silent(users: &[(&str, &str)]) {
    for (name, user) in users {
        nothing_found(name, &free(&format!("{user}\n")));
    }
}

const CALL: &str = "pub fn u() { println!(\"{}\", crate::a::load()); }\n";

#[test]
fn the_beads_case_is_reported() {
    let manifest = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let safe = "pub fn load() -> i32 { 1 }\n";
    let made = "/// # Safety\n/// x\npub unsafe fn load() -> i32 { 1 }\n";
    let files = [
        same("Cargo.toml", manifest),
        same("src/lib.rs", "pub mod a;\npub mod b;\n"),
        file(LIB, safe, made, safe),
        file("src/b.rs", "", "", CALL),
    ];
    for side in SIDES {
        assert_eq!(findings(&files, side).len(), 1, "{side:?}");
    }
    // The manifest is no Rust: `found_in` parses every file.
    found_in("rs-unsafe-macro", &files[1..], "src/b.rs", "load");
}

#[test]
fn every_standard_macro_is_looked_into() {
    for call in [
        "assert!(load() == 1)",
        "assert_eq!(load(), 1)",
        "assert_ne!(1, load(), \"no\")",
        "dbg!(load())",
        "debug_assert!(load() == 1)",
        "debug_assert_eq!(1, load())",
        "debug_assert_ne!(load(), 1)",
        "eprint!(\"{}\", load())",
        "eprintln!(\"{}\", load())",
        "format!(\"{}\", load())",
        "format_args!(\"{}\", load())",
        "panic!(\"{}\", load())",
        "print!(\"{}\", load())",
        "println!(\"{x}\", x = load())",
        "todo!(\"{}\", load())",
        "unimplemented!(\"{}\", load())",
        "unreachable!(\"{}\", load())",
        "vec![load(); 3]",
        "write!(w, \"{}\", load())",
        "writeln!(w, \"{}\", load())",
        "std::println!(\"{}\", load())",
        "core::assert!(load() == 1)",
        "println! { \"{}\", load() }",
        "println![\"{}\", load()]",
    ] {
        let user = format!("use crate::a::load;\nfn u(w: &mut String) {{\n    let _ = {call};\n}}\n");
        found_in(call, &free(&user), U, "load");
    }
}

#[test]
fn every_clear_call_in_the_arguments_is_reported() {
    all_found(&[
        ("imported", "use crate::a::load;\nfn u() { println!(\"{}\", load()); }"),
        ("module path", "use crate::a;\nfn u() { println!(\"{}\", a::load()); }"),
        ("super", "fn u() { println!(\"{}\", super::a::load()); }"),
        ("alias", "use crate::a::load as l;\nfn u() { println!(\"{}\", l()); }"),
        ("raw name", "fn u() { println!(\"{}\", crate::a::r#load()); }"),
        ("comment in the path", "fn u() { println!(\"{}\", crate::a:: /* a */ load()); }"),
        ("nested", "fn u() { println!(\"{}\", format!(\"{}\", crate::a::load())); }"),
        ("nested by a path", "fn u() { println!(\"{}\", std::format!(\"{}\", crate::a::load())); }"),
        ("not", "use crate::a::load;\nfn u() { assert!(!(load() == 2)); }"),
        ("not equal", "use crate::a::load;\nfn u(x: i32) { assert!(x != (load())); }"),
        ("closure", "use crate::a::load;\nfn u() { println!(\"{}\", (|| load())()); }"),
        ("argument", "use crate::a::load;\nfn u() { println!(\"{}\", i32::abs(load())); }"),
        ("last", "use crate::a::load;\nfn u() -> Vec<i32> { vec![1, load()] }"),
        ("static", "static S: &[i32] = &[dbg!(crate::a::load())];"),
        ("std import", "use std::println;\nfn u() { println!(\"{}\", crate::a::load()); }"),
        (
            "beside an unsafe block",
            "fn u() { println!(\"{} {}\", unsafe { crate::a::load() }, crate::a::load()); }",
        ),
        (
            "a path beside a variable",
            "fn u() { println!(\"{:?}\", { let load = crate::a::load(); load }); }",
        ),
        (
            "function in an unsafe one",
            "unsafe fn u() { fn v() { println!(\"{}\", crate::a::load()); } }",
        ),
    ]);
    let user = "use crate::a::K;\nfn u(k: K) { println!(\"{}\", K::load(&k)); }\n";
    found_in("method by path", &krate(lib(METHOD), user), U, "K::load");
}

#[test]
fn a_call_in_the_defining_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let base = format!("{FREE}{pad}");
    let calling = format!("{base}\nfn u() {{\n    println!(\"{{}}\", load());\n}}\n");
    let f = file(LIB, &base, &made(&base), &calling);
    found_in("same file", &[f], LIB, "load");
}

#[test]
fn any_other_macro_is_left_out() {
    silent(&[
        ("unknown", "fn u() { foo!(crate::a::load()); }"),
        ("matches", "fn u() { matches!(crate::a::load(), 1); }"),
        ("stringify", "fn u() { stringify!(crate::a::load()); }"),
        ("log", "fn u() { log::info!(\"{}\", crate::a::load()); }"),
        ("another crate's", "fn u() { other::println!(\"{}\", crate::a::load()); }"),
        ("a module of std", "fn u() { std::x::println!(\"{}\", crate::a::load()); }"),
        ("other in standard", "fn u() { assert!(matches!(crate::a::load(), 1)); }"),
        ("other path in standard", "fn u() { println!(\"{}\", x::format!(\"{}\", crate::a::load())); }"),
        ("standard in other", "fn u() { foo! { println!(\"{}\", crate::a::load()) } }"),
        ("a macro's body", "macro_rules! m { () => { println!(\"{}\", crate::a::load()) } }"),
        (
            "bound by another macro",
            "use crate::a::load;\nfn u() { println!(\"{}\", { bind!(load); load() }); }",
        ),
        (
            "imported",
            "use pretty_assertions::assert_eq;\nfn u() { assert_eq!(crate::a::load(), 1); }",
        ),
        (
            "outer one imported",
            "use x::println;\nfn u() { println!(\"{}\", format!(\"{}\", crate::a::load())); }",
        ),
        (
            "defined here",
            "macro_rules! println { ($($t:tt)*) => {} }\nfn u() { println!(\"{}\", crate::a::load()); }",
        ),
    ]);
    let mut files = free(CALL);
    files.push(same("src/m.rs", "macro_rules! println {\n    ($($t:tt)*) => {};\n}\n"));
    nothing_found("defined in another file", &files);
    // One that defines another macro changes nothing.
    let mut files = free(CALL);
    files.push(same("src/m.rs", "macro_rules! println2 {\n    ($($t:tt)*) => {};\n}\n"));
    found_in("another name", &files, U, "load");
}

#[test]
fn a_macro_where_unsafe_is_allowed_is_left_out() {
    let users = [
        ("block", "pub fn u() { unsafe { println!(\"{}\", crate::a::load()); } }\n"),
        ("function", "pub unsafe fn u() { println!(\"{}\", crate::a::load()); }\n"),
        ("block in the arguments", "pub fn u() { println!(\"{}\", unsafe { crate::a::load() }); }\n"),
        (
            "macro in a block in the arguments",
            "pub fn u() { println!(\"{}\", unsafe { format!(\"{}\", crate::a::load()) }); }\n",
        ),
    ];
    for edition in ["2021", "2024"] {
        let manifest = format!("[package]\nname = \"m\"\nedition = \"{edition}\"\n");
        for (name, user) in users {
            let mut files = free(user);
            assert_parses(name, &files);
            files.push(same("Cargo.toml", &manifest));
            for side in SIDES {
                assert_eq!(findings(&files, side), [], "{name}, {edition} ({side:?})");
            }
        }
    }
}

#[test]
fn text_and_comments_are_left_out() {
    silent(&[
        ("string", "fn u() { println!(\"crate::a::load()\"); }"),
        ("argument", "fn u() { println!(\"{}\", \"crate::a::load()\"); }"),
        ("raw string", "fn u() { println!(\"{}\", r#\"crate::a::load()\"#); }"),
        ("block comment", "fn u() { println!(\"{}\", /* crate::a::load() */ 1); }"),
        ("line comment", "fn u() {\n    println!(\n        \"x\" // crate::a::load()\n    );\n}"),
    ]);
}

#[test]
fn anything_unclear_in_the_arguments_is_left_out() {
    silent(&[
        ("leading ::", "fn u() { println!(\"{}\", ::a::load()); }"),
        ("qualified path", "fn u() { println!(\"{}\", <T as X>::load()); }"),
        ("type arguments", "fn u() { println!(\"{}\", crate::a::load::<T>()); }"),
        ("another module's", "fn u() { println!(\"{}\", crate::c::load()); }"),
        ("no import", "fn u() { println!(\"{}\", load()); }"),
        ("local import", "fn u() { use crate::c::load; println!(\"{}\", load()); }"),
    ]);
    // With the function in scope, so that only the arguments tell.
    for (name, body) in [
        ("method", "println!(\"{}\", k.load());"),
        ("method of a field", "println!(\"{}\", k.0.load());"),
        ("method of an inner field", "println!(\"{}\", k.0.1.load());"),
        ("value", "println!(\"{:p}\", load as fn() -> i32);"),
        ("macro of that name", "println!(\"{}\", load!());"),
        ("index", "println!(\"{}\", load[0]);"),
        ("closure parameter", "println!(\"{}\", (|load: fn() -> i32| load())(f));"),
        ("let", "println!(\"{}\", { let load = f; load() });"),
        ("match", "println!(\"{}\", match g { Some(load) => load(), None => 0 });"),
        ("let in an outer macro", "println!(\"{}\", { let load = f; format!(\"{}\", load()) });"),
        ("outer let", "let load = f; println!(\"{}\", load());"),
        ("outer closure", "g(|load: fn() -> i32| println!(\"{}\", load()));"),
        ("function", "println!(\"{}\", { fn load() -> i32 { 1 } load() });"),
        ("import", "println!(\"{}\", { use crate::c::load; load() });"),
        ("attribute", "println!(\"{}\", { #[cfg(unix)] load(); 1 });"),
        ("macro_rules", "println!(\"{}\", { macro_rules! m { () => { load() } } 1 });"),
        ("nothing", "println!();"),
    ] {
        let user = format!("use crate::a::load;\nfn u() {{\n    {body}\n}}\n");
        nothing_found(name, &free(&user));
    }
    let user = "use crate::a::load;\nfn u(load: fn() -> i32) { println!(\"{}\", load()); }\n";
    nothing_found("parameter", &free(user));
    let user = "use crate::a::load as l;\nfn u() { println!(\"{}\", { let l = f; l() }); }\n";
    nothing_found("alias bound again", &free(user));
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let made = made(FREE);
    for (name, files) in [
        ("one side does both", vec![lib(FREE), file(U, BASE_USER, CALL, BASE_USER)]),
        (
            "the other does both",
            vec![file(LIB, FREE, FREE, &made), file(U, BASE_USER, BASE_USER, CALL)],
        ),
        ("call in base", vec![lib(FREE), same(U, CALL)]),
        (
            "marking side has one",
            vec![lib(FREE), file(U, BASE_USER, BASE_USER, CALL), same("src/v.rs", CALL)],
        ),
        ("both sides mark it", vec![file(LIB, FREE, &made, &made), file(U, "", "", CALL)]),
        ("unsafe in base", vec![same(LIB, &made), file(U, "", "", CALL)]),
        ("nobody marks it", vec![same(LIB, FREE), file(U, "", "", CALL)]),
    ] {
        nothing_found(name, &files);
    }
}
