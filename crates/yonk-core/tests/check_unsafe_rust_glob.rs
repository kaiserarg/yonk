//! A call that reaches a Rust function through a glob import (`use
//! crate::a::*; load()`) after the other side made it `unsafe` (bead
//! yonk-1lp83.312).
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
const BASE_USER: &str = "pub fn z() {}\n";
const FREE: &str = "pub fn load() {}\n";
const USER: &str = "use crate::a::*;\npub fn z() {}\npub fn g() { load() }\n";
const G: &str = "use crate::a::*;\n";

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
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.marking, &f.calling, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders. It gives `line`, or
/// none for a call that needs no glob import.
fn found_in(name: &str, files: &[File], path: &str, line: Option<usize>) {
    assert_parses(name, files);
    let line = line.map_or(String::new(), |n| format!(" (line {n})"));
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
                "{s} made `load` unsafe, but {o} added a call outside an `unsafe` block{line}"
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

/// Nothing is found for any `user` of [`FREE`].
fn silent(users: &[(&str, &str)]) {
    for (name, user) in users {
        nothing_found(name, &krate(lib(FREE), &format!("{user}\n")));
    }
}

#[test]
fn the_beads_case_is_reported() {
    let files = krate(lib(FREE), USER);
    found_in("bead", &files, U, Some(3));
    let [finding] = &findings(&files, MergeSide::Ours)[..] else {
        panic!("one finding");
    };
    assert_eq!(
        finding.message,
        "ours made `load` unsafe, but theirs added a call outside an `unsafe` block (line 3)"
    );
}

#[test]
fn every_form_of_the_glob_and_the_call_is_reported() {
    for (name, user, line) in [
        ("list", "use crate::{a::*};\nfn g() { load() }\n", 2),
        ("super", "use super::a::*;\nfn g() { load() }\n", 2),
        ("glob below", "fn g() { load() }\nuse crate::a::*;\n", 1),
        ("harmless attribute", "#[allow(unused)]\nuse crate::a::*;\nfn g() { load() }\n", 3),
        ("method", "use crate::a::*;\nstruct J;\nimpl J {\n    fn g(&self) { load() }\n}\n", 4),
        ("closure", "use crate::a::*;\nfn g() { let f = || load(); f() }\n", 2),
        ("macro", "use crate::a::*;\nfn g() {\n    println!(\n        \"{:?}\",\n        load()\n    )\n}\n", 5),
        ("raw name", "use crate::a::*;\nfn g() { r#load() }\n", 2),
        ("inline module", "mod t {\n    use crate::a::*;\n    fn g() { load() }\n}\n", 3),
        ("later line", "use crate::a::*;\n\n// It loads.\nfn g() {\n    let x = 1;\n    load()\n}\n", 6),
        ("first of two", "use crate::a::*;\nfn g() {\n    load();\n    load()\n}\n", 3),
        ("other names", "use crate::a::*;\nuse crate::c::save;\nfn g(loader: i32) { load() }\n", 3),
        ("item macro in another module", "use crate::a::*;\nfn g() { load() }\nmod t { mk!(); }\n", 2),
        ("another macro", "use crate::a::*;\nfn g() { mk!(x); load() }\n", 2),
    ] {
        found_in(name, &krate(lib(FREE), user), U, Some(line));
    }
    let open = lib("pub(crate) fn load() {}\n");
    found_in("pub(crate)", &krate(open, USER), U, Some(3));
}

#[test]
fn a_glob_in_the_crate_root_is_reported() {
    for glob in ["use self::a::*;", "use a::*;", "use crate::a::*;"] {
        let root = "src/lib.rs";
        let user = format!("pub mod a;\n{glob}\npub fn g() {{ load() }}\n");
        let files = [lib(FREE), file(root, "pub mod a;\n", "pub mod a;\n", &user)];
        found_in(glob, &files, root, Some(3));
    }
}

#[test]
fn a_call_by_path_beside_the_glob_has_no_line() {
    let user = "use crate::a::*;\nfn g() { crate::a::load() }\n";
    found_in("path", &krate(lib(FREE), user), U, None);
    let user = "use crate::a::*;\nfn g() { crate::a::load(); load() }\n";
    found_in("both", &krate(lib(FREE), user), U, None);
}

#[test]
fn a_name_with_another_meaning_is_left_out() {
    let globs = [
        ("second glob", "use crate::c::*;\nfn g() { load() }"),
        ("second glob in the list", "use crate::{c::*, d::*};\nfn g() { load() }"),
        ("glob in the function", "fn g() { use crate::c::*; load() }"),
        ("glob in another function", "fn g() { load() }\nfn h() { use crate::c::*; }"),
        ("super glob", "fn g() { load() }\nmod t { use super::*; }"),
        ("glob of an enum", "enum E { A }\nuse E::*;\nfn g() { load() }"),
        ("function", "fn load() {}\nfn g() { load() }"),
        ("function in a module", "fn g() { load() }\nmod t { fn load() {} }"),
        ("static", "static load: fn() = f;\nfn g() { load() }"),
        ("nested function", "fn g() { fn load() {} load() }"),
        ("foreign function", "extern \"C\" { fn load(); }\nfn g() { load() }"),
        ("module", "mod load {}\nfn g() { load() }"),
        ("tuple struct", "struct load();\nfn g() { load(); }"),
        ("parameter", "fn g(load: fn()) { load() }"),
        ("let", "fn g() { let load = f; load() }"),
        ("let in another function", "fn g() { load() }\nfn h() { let load = 1; }"),
        ("closure parameter", "fn g() { h(|load| load()) }"),
        ("const parameter", "fn g<const load: usize>() { load() }"),
        ("import", "use crate::c::load;\nfn g() { load() }"),
        ("import in the function", "fn g() { use crate::c::load; load() }"),
        ("import as it", "use crate::c::x as load;\nfn g() { load() }"),
    ];
    for (name, user) in globs {
        silent(&[(name, &format!("{G}{user}"))]);
    }
}

#[test]
fn a_call_where_unsafe_is_allowed_is_left_out() {
    for edition in ["2021", "2024"] {
        let manifest = format!("[package]\nname = \"x\"\nedition = \"{edition}\"\n");
        for call in [
            "fn g() { unsafe { load() } }",
            "unsafe fn g() { load() }",
            "unsafe fn g() { println!(\"{:?}\", load()) }",
        ] {
            let mut files = krate(lib(FREE), &format!("{G}{call}\n"));
            files.push(same("Cargo.toml", &manifest));
            nothing_found(&format!("{edition}: {call}"), &files);
        }
    }
}

#[test]
fn a_module_that_may_not_declare_it_is_left_out() {
    for reexport in ["pub use crate::b::load;\n", "pub use crate::b::*;\n"] {
        let files = [
            same("src/lib.rs", "pub mod a;\npub mod b;\npub mod u;\n"),
            same(LIB, reexport),
            file("src/b.rs", FREE, &made(FREE), FREE),
            file(U, BASE_USER, BASE_USER, USER),
        ];
        nothing_found(reexport, &files);
    }
    for (name, base) in [
        ("private", "fn load() {}\n"),
        ("pub(super)", "pub(super) fn load() {}\n"),
        ("cfg", "#[cfg(unix)]\npub fn load() {}\n"),
        (
            "twice",
            "#[cfg(unix)]\npub fn load() {}\n\nfn pad() {}\n\n#[cfg(not(unix))]\npub fn load() {}\n",
        ),
        ("method", "pub struct K;\nimpl K {\n    pub fn load() {}\n}\n"),
        ("in a module", "pub mod t {\n    pub fn load() {}\n}\n"),
    ] {
        nothing_found(name, &krate(lib(base), USER));
    }
    // Not `pub` in every version.
    let base = "fn load() {}\n";
    let opened = file(LIB, base, &format!("pub {}", made(base)), base);
    nothing_found("made pub too", &krate(opened, USER));
    silent(&[
        ("another module", "use crate::c::*;\nfn g() { load() }"),
        ("another crate's a", "use other::a::*;\nfn g() { load() }"),
        ("a crate a", "use ::a::*;\nfn g() { load() }"),
        ("a list of crates", "use ::{a::*};\nfn g() { load() }"),
        ("undeclared a", "use a::*;\nfn g() { load() }"),
        ("no path", "use *;\nfn g() { load() }"),
    ]);
}

#[test]
fn an_unclear_use_is_left_out() {
    silent(&[
        ("cfg", "#[cfg(unix)]\nuse crate::a::*;\nfn g() { load() }"),
        ("cfg on the module", "#[cfg(test)]\nmod t {\n    use crate::a::*;\n    fn g() { load() }\n}"),
        ("glob above", "use crate::a::*;\nmod t { fn g() { load() } }"),
        ("glob below", "mod t { use crate::a::*; }\nfn g() { load() }"),
        ("only in the function", "fn g() { use crate::a::*; load() }"),
        ("item macro", "use crate::a::*;\nmk!();\nfn g() { load() }"),
        ("item macro with braces", "use crate::a::*;\nmk! {}\nfn g() { load() }"),
        ("macro with the name", "use crate::a::*;\nfn g() { mk!(load); load() }"),
        (
            "macro that defines it",
            "use crate::a::*;\nmacro_rules! mk { () => { fn load() {} } }\nfn g() { mk!(); load() }",
        ),
        ("a value", "use crate::a::*;\nfn g() { let f = load; }"),
        ("a method", "use crate::a::*;\nfn g(k: &J) { k.load() }"),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let made = made(FREE);
    let two = format!("{G}use crate::c::*;\n{BASE_USER}pub fn g() {{ load() }}\n");
    for (name, files) in [
        ("call in base", vec![lib(FREE), same(U, USER)]),
        (
            "marking side has one",
            vec![lib(FREE), file(U, BASE_USER, BASE_USER, USER), same("src/v.rs", USER)],
        ),
        ("one side does both", vec![lib(FREE), file(U, BASE_USER, USER, BASE_USER)]),
        (
            "the other does both",
            vec![file(LIB, FREE, FREE, &made), file(U, BASE_USER, BASE_USER, USER)],
        ),
        (
            "both sides mark it",
            vec![file(LIB, FREE, &made, &made), file(U, BASE_USER, BASE_USER, USER)],
        ),
        ("a second glob dropped", vec![lib(FREE), file(U, &two, &two, USER)]),
    ] {
        let mut files = files;
        files.push(same("src/lib.rs", MODS));
        nothing_found(name, &files);
    }
}
