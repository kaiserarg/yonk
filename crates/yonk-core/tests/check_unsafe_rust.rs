//! A Rust function one side makes `unsafe`, and a call of it outside an
//! `unsafe` block the other side adds (bead yonk-anieo).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

/// A file the calling side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const LIB: &str = "src/a.rs";
const USER: &str = "src/b.rs";
const SAFE: &str = "pub fn load() -> i32 {\n    1\n}\n";
const UNSAFE: &str = "pub unsafe fn load() -> i32 {\n    1\n}\n";
const IMPORT: &str = "use crate::a::load;\n\n";

/// The bead's `src/a.rs`.
fn made_unsafe() -> File {
    file(LIB, SAFE, UNSAFE, SAFE)
}

/// The function made `unsafe`, and `text` in a new file.
fn called(text: &str) -> Vec<File> {
    vec![made_unsafe(), new(USER, text)]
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

/// Every finding, of any kind, when `side` makes the function `unsafe`.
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
        kind: FindingKind::BrokenReference,
        symbol: "load".into(),
        side: Some(side),
        message: format!(
            "{s} made `load` unsafe, but {o} added a call outside an `unsafe` block"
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

#[test]
fn the_new_call_is_reported_once() {
    let files = imported("pub fn b() -> i32 {\n    load() + 1\n}\n");
    assert_found("bead", &files, USER);
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs made `load` unsafe, but ours added a call outside an `unsafe` block"
    );
}

#[test]
fn every_way_to_name_the_function_is_reported() {
    for (name, text) in [
        ("crate path", "fn b() { crate::a::load(); }\n"),
        ("super path", "fn b() { super::a::load(); }\n"),
        ("raw identifier", "fn b() { crate::a::r#load(); }\n"),
        ("import in a list", "use crate::{a::{load}};\nfn b() { load(); }\n"),
        ("import in a module", "mod t {\n    use crate::a::load;\n    fn b() { load(); }\n}\n"),
    ] {
        assert_found(name, &called(text), USER);
    }
}

#[test]
fn every_place_outside_unsafe_is_reported() {
    for (name, text) in [
        ("method", "struct S;\nimpl S {\n    fn b(&self) { load(); }\n}\n"),
        ("closure", "fn b() { let f = || load(); f(); }\n"),
        ("static", "static B: i32 = load();\n"),
        ("argument", "fn b() { c(load()); }\nfn c(_: i32) {}\n"),
        ("match guard", "fn b() { match 1 { x if x == load() => {} _ => {} } }\n"),
        ("two calls", "fn b() { load(); load(); }\n"),
        ("next to an unsafe block", "fn b() { unsafe { load() }; load(); }\n"),
        ("function in an unsafe block", "fn b() { unsafe { fn c() { load(); } c() } }\n"),
        ("function in an unsafe fn", "unsafe fn b() { fn c() { load(); } c() }\n"),
        ("const in an unsafe block", "fn b() { unsafe { const C: i32 = load(); } }\n"),
        ("variable of that name elsewhere", "fn b() { load(); }\nfn c() { let load = 1; }\n"),
    ] {
        assert_found(name, &imported(text), USER);
    }
}

#[test]
fn every_kind_of_function_is_reported() {
    let user = || new(USER, "use crate::a::load;\n\nfn b() { load(); }\n");
    for (name, base, made) in [
        ("extern", "pub extern \"C\" fn load() {}\n", "pub unsafe extern \"C\" fn load() {}\n"),
        ("const", "pub const fn load() {}\n", "pub const unsafe fn load() {}\n"),
        ("async", "pub async fn load() {}\n", "pub async unsafe fn load() {}\n"),
        (
            "harmless attributes",
            "/// Loads.\n#[inline]\n// Yes.\n#[must_use]\npub fn load() -> i32 { 1 }\n",
            "/// Loads.\n#[inline]\n// Yes.\n#[must_use]\npub unsafe fn load() -> i32 { 1 }\n",
        ),
        (
            "a method of that name beside it",
            "pub fn load() {}\nimpl S { fn load() {} }\n",
            "pub unsafe fn load() {}\nimpl S { fn load() {} }\n",
        ),
    ] {
        assert_found(name, &[file(LIB, base, made, base), user()], USER);
    }

    let generic = file(
        LIB,
        "pub fn load<T>() {}\n",
        "pub unsafe fn load<T>() {}\n",
        "pub fn load<T>() {}\n",
    );
    let user = new(USER, "use crate::a::load;\n\nfn b() { load::<u8>(); }\n");
    assert_found("type arguments", &[generic, user], USER);
}

#[test]
fn a_call_in_the_same_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let with = |f: &str, more: &str| format!("{f}{pad}{more}");
    for (name, more) in [
        ("beside it", "\nfn b() { load(); }\n"),
        ("self path", "\nfn b() { self::load(); }\n"),
        ("super glob", "\nmod tests {\n    use super::*;\n\n    fn b() { load(); }\n}\n"),
        ("super import", "\nmod tests {\n    use super::load;\n\n    fn b() { load(); }\n}\n"),
    ] {
        let f = file(LIB, &with(SAFE, ""), &with(UNSAFE, ""), &with(SAFE, more));
        assert_found(name, std::slice::from_ref(&f), LIB);
        for side in SIDES {
            let (ours, theirs) = versions(&f, side);
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [finding(None, side)], "{name} ({side:?})");
        }
    }
}

#[test]
fn a_second_call_beside_a_wrapped_one_is_reported() {
    let first = |call: &str| format!("{IMPORT}fn b() {{\n    {call};\n}}\n\nfn pad() {{}}\n");
    let base = first("load()");
    let wrapped = first("unsafe { load() }");
    let second = format!("{base}\nfn c() {{\n    load();\n}}\n");
    let user = file(USER, &base, &wrapped, &second);
    assert_found("second call", &[made_unsafe(), user], USER);
}

#[test]
fn a_call_where_unsafe_is_allowed_is_left_out() {
    no_finding(vec![
        ("unsafe block", imported("fn b() -> i32 { unsafe { load() + 1 } }\n")),
        ("closure in it", imported("fn b() { unsafe { (|| load())(); } }\n")),
        ("block in a static", imported("static B: i32 = unsafe { load() };\n")),
        ("unsafe fn", imported("unsafe fn b() -> i32 { load() }\n")),
        ("closure in an unsafe fn", imported("unsafe fn b() { (|| load())(); }\n")),
        ("unsafe method", imported("struct S;\nimpl S {\n    unsafe fn b() { load(); }\n}\n")),
    ]);
}

#[test]
fn the_function_as_a_value_is_left_out() {
    no_finding(vec![
        ("variable", imported("fn b() { let f = load; }\n")),
        ("argument", imported("fn b() { c(load); }\n")),
        ("only imported", called("pub use crate::a::load;\n")),
    ]);
}

#[test]
fn another_function_of_that_name_is_left_out() {
    no_finding(vec![
        ("method", imported("fn b(s: S) { s.load(); }\n")),
        ("associated", called("fn b<T: L>() { T::load(); }\n")),
        ("Self", called("struct S;\nimpl S {\n    fn load() {}\n    fn b() { Self::load(); }\n}\n")),
        ("own function", called("fn load() {}\nfn b() { load(); }\n")),
        ("other module", called("mod c { pub fn load() {} }\nfn b() { c::load(); }\n")),
        ("other import", called("use crate::c::load;\nfn b() { load(); }\n")),
        ("other crate", called("use other::a::load;\nfn b() { load(); }\n")),
        ("no import", called("fn b() { load(); }\n")),
        ("variable", imported("fn b() { let load = || 1; load(); }\n")),
        ("parameter", imported("fn b(load: fn() -> i32) { load(); }\n")),
        ("closure parameter", imported("fn b() { c(|load| load()); }\n")),
        ("field pattern", imported("fn b(s: S) { let S { load } = s; load(); }\n")),
        ("match arm", imported("fn b(s: Option<fn()>) { if let Some(load) = s { load(); } }\n")),
        ("nested function", imported("fn b() { fn load() {} load(); }\n")),
        ("import in a function", imported("fn b() { use crate::c::load; load(); }\n")),
        ("glob in a function", imported("fn b() { use crate::c::*; load(); }\n")),
        (
            "file outside the crate",
            vec![made_unsafe(), new("tests/x.rs", "fn b() { crate::a::load(); }\n")],
        ),
        (
            "crate of its own",
            vec![made_unsafe(), new("other/src/b.rs", "fn b() { crate::a::load(); }\n")],
        ),
    ]);
}

#[test]
fn an_unclear_function_is_left_out() {
    let user = || new(USER, "use crate::a::load;\n\nfn b() { load(); }\n");
    let lib = |before: &str, after: &str| {
        let base = format!("{before}{SAFE}{after}");
        file(LIB, &base, &format!("{before}{UNSAFE}{after}"), &base)
    };
    let in_module = |text: &str| format!("#[cfg(unix)]\npub mod m {{\n{text}}}\n");
    no_finding(vec![
        (
            "cfg pair",
            vec![lib("#[cfg(unix)]\n", "\n#[cfg(windows)]\npub fn load() -> i32 {\n    2\n}\n"), user()],
        ),
        ("cfg", vec![lib("#[cfg(unix)]\n", ""), user()]),
        ("unknown attribute", vec![lib("#[wrap::it]\n", ""), user()]),
        (
            "cfg on the module",
            vec![
                file(LIB, &in_module(SAFE), &in_module(UNSAFE), &in_module(SAFE)),
                new(USER, "fn b() { crate::a::m::load(); }\n"),
            ],
        ),
        (
            "#[path]",
            vec![made_unsafe(), user(), same("src/lib.rs", "#[path = \"x.rs\"]\nmod a;\n")],
        ),
        (
            "path in cfg_attr",
            vec![
                made_unsafe(),
                user(),
                same("src/lib.rs", "#[cfg_attr(unix, path = \"x.rs\")]\nmod a;\n"),
            ],
        ),
        (
            "a method made unsafe",
            vec![
                file(
                    LIB,
                    "pub fn load() {}\nimpl S {\n    fn load() {}\n}\n",
                    "pub fn load() {}\nimpl S {\n    unsafe fn load() {}\n}\n",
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
    let mut files = imported("fn b() { load(); }\n");
    files.push(same("src/x.rs", broken));
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let call = "use crate::a::load;\n\nfn b() { load(); }\n";
    let more = format!("{call}\nfn c() {{ load(); }}\n");
    let kept = {
        let mut f = made_unsafe();
        f.merged.clone_from(&f.base);
        f
    };
    no_finding(vec![
        (
            "one side does both",
            vec![made_unsafe(), file(USER, "", call, "")],
        ),
        ("one side does both, the other way", vec![file(LIB, SAFE, SAFE, UNSAFE), new(USER, call)]),
        ("old call left alone", vec![made_unsafe(), same(USER, call)]),
        ("old call left, one more", vec![made_unsafe(), file(USER, call, call, &more)]),
        (
            "broken in another file",
            vec![made_unsafe(), new(USER, call), same("src/c.rs", call)],
        ),
        ("both sides", vec![file(LIB, SAFE, UNSAFE, UNSAFE), new(USER, call)]),
        ("unsafe in base", vec![same(LIB, UNSAFE), new(USER, call)]),
        ("made safe", vec![file(LIB, UNSAFE, SAFE, UNSAFE), new(USER, call)]),
        ("merged keeps it safe", vec![kept, new(USER, call)]),
        (
            "no call in the merged text",
            vec![made_unsafe(), File { merged: String::new(), ..new(USER, call) }],
        ),
    ]);
}

// ---------------------------------------------------------------- Methods, and paths through an imported module

const CARGO: &str = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const MODS: &str = "pub mod a;\npub mod u;\n";
const BASE_USER: &str = "pub const U: i32 = 0;\n";
const U: &str = "src/u.rs";
const METHOD: &str = "pub struct K;
impl K {
    pub fn load(&self) -> i32 {
        1
    }
}
";
const METHOD_CALL: &str = "use crate::a::K;\npub fn u(k: &K) -> i32 {\n    k.load()\n}\n";
const PATH_CALL: &str = "use crate::a;\npub fn u() -> i32 {\n    a::load()\n}\n";

/// `src/a.rs`, where one side makes the last `fn load` of `base` `unsafe`.
fn lib(base: &str) -> File {
    let at = base.rfind("fn load").unwrap();
    let made = format!("{}unsafe {}", &base[..at], &base[at..]);
    file(LIB, base, &made, base)
}

/// A crate with `lib` as `src/a.rs`, where the other side writes `user`.
fn krate(lib: File, user: &str) -> Vec<File> {
    vec![
        same("Cargo.toml", CARGO),
        same("src/lib.rs", MODS),
        lib,
        file(U, BASE_USER, BASE_USER, user),
    ]
}

/// One finding, in `path`, that names `label`, in both side orders.
fn assert_labelled(name: &str, files: &[File], path: &str, label: &str) {
    let rust: Vec<File> = files.iter().filter(|f| f.path.ends_with(".rs")).cloned().collect();
    assert_parses(name, &rust);
    for side in SIDES {
        let mut want = finding(Some(path), side);
        want.message = want.message.replace("`load`", &format!("`{label}`"));
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn no_finding_in_crates(cases: Vec<(&str, File, &str)>) {
    for (name, lib, user) in cases {
        nothing_found(name, &krate(lib, user));
    }
}

fn nothing_found(name: &str, files: &[File]) {
    let rust: Vec<File> = files.iter().filter(|f| f.path.ends_with(".rs")).cloned().collect();
    assert_parses(name, &rust);
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

#[test]
fn a_new_call_of_a_method_is_reported() {
    let files = krate(lib(METHOD), METHOD_CALL);
    assert_labelled("bead", &files, U, "K::load");
    let found = findings(&files, MergeSide::Ours);
    assert_eq!(
        found[0].message,
        "ours made `K::load` unsafe, but theirs added a call outside an `unsafe` block"
    );
    assert_eq!(found[0].symbol, "load");
}

#[test]
fn a_new_call_through_an_imported_module_is_reported() {
    let files = krate(lib(SAFE), PATH_CALL);
    assert_labelled("bead", &files, U, "load");
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours made `load` unsafe, but theirs added a call outside an `unsafe` block"
    );
}

#[test]
fn every_import_of_the_module_is_reported() {
    for (name, user) in [
        ("list", "use crate::{a};\nfn u() { a::load(); }\n"),
        ("self in a list", "use crate::a::{self};\nfn u() { a::load(); }\n"),
        ("alias", "use crate::a as b;\nfn u() { b::load(); }\n"),
        ("super", "use super::a;\nfn u() { a::load(); }\n"),
        ("in a module", "mod t {\n    use crate::a;\n    fn u() { a::load(); }\n}\n"),
        ("harmless attribute", "#[allow(unused)]\nuse crate::a;\nfn u() { a::load(); }\n"),
    ] {
        assert_labelled(name, &krate(lib(SAFE), user), U, "load");
    }
    let deep = File { path: "src/m/a.rs", ..lib(SAFE) };
    let user = "use crate::m;\nfn u() { m::a::load(); }\n";
    assert_labelled("module above it", &krate(deep, user), U, "load");
}

#[test]
fn every_receiver_of_the_methods_own_type_is_reported() {
    let of = |receiver: &str| lib(&METHOD.replace("&self", receiver));
    for (name, lib, user) in [
        ("&mut", of("&mut self"), "use crate::a::K;\nfn u(k: &mut K) { k.load(); }\n"),
        ("value", of("self"), "use crate::a::K;\nfn u(k: K) { k.load(); }\n"),
        ("mut value", of("mut self"), "use crate::a::K;\nfn u(mut k: K) { k.load(); }\n"),
        ("lifetimes", of("&'a self"), "use crate::a::K;\nfn u<'b>(k: &'b K) { k.load(); }\n"),
        ("written path", of("&self"), "fn u(k: &crate::a::K) { k.load(); }\n"),
        ("path by an import", of("&self"), "use crate::a;\nfn u(k: &a::K) { k.load(); }\n"),
        ("alias", of("&self"), "use crate::a::K as J;\nfn u(k: &J) { k.load(); }\n"),
        ("raw name", of("&self"), "use crate::a::K;\nfn u(r#k: &K) { k.r#load(); }\n"),
        ("closure", of("&self"), "use crate::a::K;\nfn u(k: &K) { let f = || k.load(); f(); }\n"),
        ("in a method", of("&self"), "use crate::a::K;\nstruct S;\nimpl S { fn u(&self, k: &K) { k.load(); } }\n"),
        ("k elsewhere", of("&self"), "use crate::a::K;\nfn u(k: &K) { k.load(); }\nfn v() { let k = 1; }\n"),
    ] {
        assert_labelled(name, &krate(lib, user), U, "K::load");
    }
}

#[test]
fn every_plain_type_is_reported() {
    let ty = |t: &str| lib(&METHOD.replace("pub struct K;", t));
    for (name, lib) in [
        ("derive", ty("/// K.\n#[derive(Clone)]\n#[repr(C)]\npub struct K;")),
        ("enum", ty("pub enum K { A }")),
        ("harmless attribute", ty("pub struct K;\n#[allow(dead_code)]")),
        ("same name on another type", ty("pub struct J;\nimpl J { fn load(&self) {} }\npub struct K;")),
    ] {
        let mut files = krate(lib, METHOD_CALL);
        files.push(same("src/d.rs", "impl std::ops::Deref for D { type Target = E; }\n"));
        assert_labelled(name, &files, U, "K::load");
    }
}

#[test]
fn a_method_call_in_the_same_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let base = format!("{METHOD}{pad}");
    let made = base.replace("fn load", "unsafe fn load");
    let calling = format!("{base}\nfn u(k: &K) -> i32 {{\n    k.load()\n}}\n");
    assert_labelled("same file", &[file(LIB, &base, &made, &calling)], LIB, "K::load");
}

#[test]
fn a_method_or_module_call_where_unsafe_is_allowed_is_left_out() {
    no_finding_in_crates(vec![
        ("method, block", lib(METHOD), "use crate::a::K;\nfn u(k: &K) { unsafe { k.load() }; }\n"),
        ("method, fn", lib(METHOD), "use crate::a::K;\nunsafe fn u(k: &K) { k.load(); }\n"),
        ("path, block", lib(SAFE), "use crate::a;\nfn u() { unsafe { a::load() }; }\n"),
        ("path, fn", lib(SAFE), "use crate::a;\nunsafe fn u() { a::load(); }\n"),
    ]);
}

#[test]
fn an_unclear_receiver_is_left_out() {
    for (name, user) in [
        ("untyped let", "fn u() { let k = make(); k.load(); }"),
        ("let over it", "fn u(k: &K) { let k = make(); k.load(); }"),
        ("match over it", "fn u(k: &K) { match make() { Some(k) => { k.load(); } _ => {} } }"),
        ("field pattern over it", "fn u(k: &K) { let S { k } = make(); k.load(); }"),
        ("closure over it", "fn u(k: &K) { make(|k| k.load()); }"),
        ("used in a macro", "fn u(k: &K) { bind!(k); k.load(); }"),
        ("Box", "fn u(k: Box<K>) { k.load(); }"),
        ("two references", "fn u(k: &&K) { k.load(); }"),
        ("dyn", "fn u(k: &dyn L) { k.load(); }"),
        ("impl", "fn u(k: &impl L) { k.load(); }"),
        ("type parameter", "fn u<K: L>(k: &K) { k.load(); }"),
        ("value for &self", "fn u(k: K) { k.load(); }"),
        ("&mut for &self", "fn u(k: &mut K) { k.load(); }"),
        ("field", "fn u(k: &K) { k.x.load(); }"),
        ("local type", "fn u() { struct K; fn v(k: &K) { k.load(); } }"),
        ("local glob", "fn u() { use crate::c::*; fn v(k: &K) { k.load(); } }"),
        ("not called", "fn u(k: &K) { k.load; }"),
    ] {
        nothing_found(name, &krate(lib(METHOD), &format!("use crate::a::K;\n{user}\n")));
    }
    no_finding_in_crates(vec![
        ("type of another module", lib(METHOD), "use crate::c::K;\nfn u(k: &K) { k.load(); }\n"),
        ("type of its own", lib(METHOD), "struct K;\nfn u(k: &K) { k.load(); }\n"),
        ("no import", lib(METHOD), "fn u(k: &K) { k.load(); }\n"),
        (
            "cfg on the import",
            lib(METHOD),
            "#[cfg(unix)]\nuse crate::a::K;\nfn u(k: &K) { k.load(); }\n",
        ),
        (
            "a free function of that name",
            lib(&format!("impl K {{ fn load(&self) {{}} }}\npub struct K;\n{SAFE}")),
            METHOD_CALL,
        ),
    ]);
}

#[test]
fn an_unclear_method_is_left_out() {
    let with = |before: &str, after: &str| {
        let base = format!("{before}{METHOD}{after}");
        let made = base.replace("pub fn load", "pub unsafe fn load");
        file(LIB, &base, &made, &base)
    };
    let own = |from: &str, to: &str| lib(&METHOD.replace(from, to));
    no_finding_in_crates(vec![
        (
            "Deref",
            with("", "impl std::ops::Deref for K { type Target = i32; }\n"),
            METHOD_CALL,
        ),
        ("derived Deref", with("#[derive(Deref)]\n", ""), METHOD_CALL),
        ("trait", with("trait L { fn load(&self) {} }\n", ""), METHOD_CALL),
        (
            "only the trait's method",
            lib("pub struct K;\nimpl L for K { fn load(&self) {} }\n"),
            METHOD_CALL,
        ),
        ("cfg on the method", own("    pub fn", "    #[cfg(unix)]\n    pub fn"), METHOD_CALL),
        ("cfg on the impl", own("impl", "#[cfg(unix)]\nimpl"), METHOD_CALL),
        ("cfg on the type", with("#[cfg(unix)]\n", ""), METHOD_CALL),
        ("unknown attribute on the type", with("#[wrap::it]\n", ""), METHOD_CALL),
        (
            "generic type",
            lib("pub struct K<T>(T);\nimpl<T> K<T> { pub fn load(&self) {} }\n"),
            "use crate::a::K;\nfn u(k: &K<i32>) { k.load(); }\n",
        ),
        (
            "impl for one type argument",
            lib("pub struct K<T = i32>(T);\nimpl K { pub fn load(&self) {} }\n"),
            METHOD_CALL,
        ),
        ("type alias", own("pub struct K;", "pub type K = J;"), METHOD_CALL),
        ("two types", with("#[cfg(unix)]\npub struct K;\n#[cfg(windows)]\n", ""), METHOD_CALL),
        ("type from elsewhere", own("pub struct K;", "use crate::c::K;"), METHOD_CALL),
        ("self: T", own("&self", "self: &Self"), METHOD_CALL),
        ("no self", own("&self", ""), METHOD_CALL),
    ]);

    let mut files = krate(lib(METHOD), METHOD_CALL);
    files.push(same("src/t.rs", "trait L {\n    fn load(&self);\n}\n"));
    nothing_found("trait in another file", &files);
    files.pop();
    files.push(same("src/t.rs", "impl Deref for crate::a::K { type Target = i32; }\n"));
    nothing_found("Deref in another file", &files);
}

#[test]
fn an_unclear_module_path_is_left_out() {
    for (name, user) in [
        ("other crate", "use other::a;\nfn u() { a::load(); }\n"),
        ("root of other crates", "use ::{a};\nfn u() { a::load(); }\n"),
        ("other module", "use crate::c as a;\nfn u() { a::load(); }\n"),
        ("two imports", "use crate::a;\nuse crate::c as a;\nfn u() { a::load(); }\n"),
        ("cfg", "#[cfg(unix)]\nuse crate::a;\nfn u() { a::load(); }\n"),
        ("import in the function", "use crate::a;\nfn u() { use crate::c as a; a::load(); }\n"),
        ("glob in the function", "use crate::a;\nfn u() { use crate::c::*; a::load(); }\n"),
        ("module in the function", "use crate::a;\nfn u() { mod a { pub fn load() {} } a::load(); }\n"),
        ("import of another scope", "use crate::a;\nmod t { fn u() { a::load(); } }\n"),
        ("type of the module", "use crate::a;\nfn u() { a::K::load(); }\n"),
    ] {
        nothing_found(name, &krate(lib(SAFE), user));
    }
}

#[test]
fn a_method_or_module_call_the_merge_did_not_break_is_left_out() {
    for (name, safe, call) in [("method", METHOD, METHOD_CALL), ("path", SAFE, PATH_CALL)] {
        let made = lib(safe).marking;
        let rest = || vec![same("src/lib.rs", MODS)];
        for (case, files) in [
            ("one side does both", vec![lib(safe), file(U, BASE_USER, call, BASE_USER)]),
            ("the other does both", vec![file(LIB, safe, safe, &made), file(U, BASE_USER, BASE_USER, call)]),
            ("call in base", vec![lib(safe), same(U, call)]),
            ("marking side has one", vec![lib(safe), new(USER, call), same(U, call)]),
            ("both sides mark it", vec![file(LIB, safe, &made, &made), new(U, call)]),
            ("unsafe in base", vec![same(LIB, &made), new(U, call)]),
        ] {
            nothing_found(&format!("{name}: {case}"), &[rest(), files].concat());
        }
    }
}
