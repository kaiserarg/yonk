//! Three more ways to call a Rust function that one side makes `unsafe` (bead
//! yonk-1lp83.166): `K::load(k)`, `k.load()` after `let k = K;`, and `l()`
//! after `use crate::a::load as l;`.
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
const PATH_CALL: &str = "use crate::a::K;\n\npub fn u(k: &K) -> i32 {\n    K::load(k)\n}\n";
const LET_CALL: &str = "use crate::a::K;\n\npub fn u() -> i32 {\n    let k = K;\n    k.load()\n}\n";
const ALIAS_CALL: &str = "use crate::a::load as l;\n\npub fn u() -> i32 {\n    l()\n}\n";

/// The three cases of the bead: `src/a.rs`, the call, and the finding's label.
const CASES: [(&str, &str, &str); 3] = [
    (METHOD, PATH_CALL, "K::load"),
    (METHOD, LET_CALL, "K::load"),
    (FREE, ALIAS_CALL, "load"),
];

/// `base` with its last `fn load` made `unsafe`.
fn made(base: &str) -> String {
    let at = base.rfind("fn load").unwrap();
    format!("{}unsafe {}", &base[..at], &base[at..])
}

/// `src/a.rs`, where one side makes the last `fn load` of `base` `unsafe`.
fn lib(base: &str) -> File {
    file(LIB, base, &made(base), base)
}

/// [`METHOD`] with another receiver or type.
fn method(from: &str, to: &str) -> File {
    assert!(METHOD.contains(from), "{from}");
    lib(&METHOD.replace(from, to))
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

/// Nothing is found for any `user` beside `import`.
fn silent(lib: &File, import: &str, users: &[(&str, &str)]) {
    for (name, user) in users {
        nothing_found(name, &krate(lib.clone(), &format!("{import}{user}\n")));
    }
}

const K: &str = "use crate::a::K;\n";
const L: &str = "use crate::a::load as l;\n";

#[test]
fn the_beads_cases_are_reported() {
    for (base, call, label) in CASES {
        found_in(call, &krate(lib(base), call), U, label);
    }
}

#[test]
fn every_path_to_the_method_is_reported() {
    for (name, user) in [
        ("crate path", "fn u(k: &crate::a::K) { crate::a::K::load(k); }\n"),
        ("path by an import", "use crate::a;\nfn u(k: &a::K) { a::K::load(k); }\n"),
        ("alias", "use crate::a::K as J;\nfn u(k: &J) { J::load(k); }\n"),
        ("borrowed", "use crate::a::K;\nfn u(k: K) { K::load(&k); }\n"),
        ("static", "use crate::a::K;\nstatic S: i32 = K::load(&K);\n"),
    ] {
        found_in(name, &krate(lib(METHOD), user), U, "K::load");
    }
}

#[test]
fn a_call_in_the_defining_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    for (name, base, more, label) in [
        ("path", METHOD, "fn u(k: &K) { K::load(k); }", "K::load"),
        ("let", METHOD, "fn u() { let k = K; k.load(); }", "K::load"),
        ("alias", FREE, "mod t { use super::load as l; fn u() { l(); } }", "load"),
    ] {
        let with = |f: &str, more: &str| format!("{f}{pad}{more}");
        let f = file(LIB, &with(base, ""), &with(&made(base), ""), &with(base, &format!("\n{more}\n")));
        found_in(name, &[f], LIB, label);
    }
}

#[test]
fn every_let_that_is_surely_the_type_is_reported() {
    let unit = || lib(METHOD);
    let of = |receiver: &str| method("&self", receiver);
    for (name, lib, body) in [
        ("empty literal", unit(), "let k = K {}; k.load();"),
        ("literal", method("K;", "K { pub x: i32 }"), "let k = K { x: 1 }; k.load();"),
        ("written type", unit(), "let k: K = make(); k.load();"),
        ("written type, no value", unit(), "let k: K; k = make(); k.load();"),
        ("written type, enum", method("struct K;", "enum K { A }"), "let k: K = make(); k.load();"),
        ("path", unit(), "let k = crate::a::K; k.load();"),
        ("mut for &self", unit(), "let mut k = K; k.load();"),
        ("&mut self", of("&mut self"), "let mut k = K; k.load();"),
        ("self", of("self"), "let k = K; k.load();"),
        ("raw name", unit(), "let r#k = K; k.load();"),
        ("closure", unit(), "let k = K; let f = || k.load(); f();"),
        ("inner block", unit(), "let k = K; if x() { k.load(); }"),
        ("comment above", unit(), "// K.\n    let k = K; k.load();"),
        ("statements between", unit(), "let k = K; x(); let y = 1; k.load();"),
    ] {
        let user = format!("{K}fn u() {{\n    {body}\n}}\n");
        found_in(name, &krate(lib, &user), U, "K::load");
    }
    let user = "use crate::a;\nfn u() { let k = a::K; k.load(); }\n";
    found_in("path by an import", &krate(unit(), user), U, "K::load");
}

#[test]
fn every_import_that_renames_the_function_is_reported() {
    for (name, user) in [
        ("list", "use crate::{a::{load as l}};\nfn u() { l(); }\n"),
        ("inline module", "mod t {\n    use crate::a::load as l;\n    fn u() { l(); }\n}\n"),
        ("raw name", "use crate::a::load as r#l;\nfn u() { r#l(); }\n"),
        ("import below", "fn u() { l(); }\nuse crate::a::load as l;\n"),
        ("harmless attribute", "#[allow(unused)]\nuse crate::a::load as l;\nfn u() { l(); }\n"),
    ] {
        found_in(name, &krate(lib(FREE), user), U, "load");
    }
}

#[test]
fn a_call_where_unsafe_is_allowed_is_left_out() {
    for (base, call, _) in CASES {
        let last = call.lines().rev().nth(1).unwrap();
        let block = call.replace(last, &format!("    unsafe {{ {} }}", last.trim()));
        nothing_found(&block, &krate(lib(base), &block));
        let function = call.replace("pub fn", "pub unsafe fn");
        nothing_found(&function, &krate(lib(base), &function));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (base, call, _) in CASES {
        let made = made(base);
        for (case, files) in [
            ("one side does both", vec![lib(base), file(U, BASE_USER, call, BASE_USER)]),
            (
                "the other does both",
                vec![file(LIB, base, base, &made), file(U, BASE_USER, BASE_USER, call)],
            ),
            ("call in base", vec![lib(base), same(U, call)]),
            (
                "marking side has one",
                vec![lib(base), file(U, BASE_USER, BASE_USER, call), same("src/v.rs", call)],
            ),
            ("both sides mark it", vec![file(LIB, base, &made, &made), file(U, "", "", call)]),
            ("unsafe in base", vec![same(LIB, &made), file(U, "", "", call)]),
            ("nobody marks it", vec![same(LIB, base), file(U, "", "", call)]),
        ] {
            nothing_found(&format!("{case}: {call}"), &files);
        }
    }
}

#[test]
fn a_trait_or_deref_leaves_the_method_out() {
    let calls = [PATH_CALL, LET_CALL];
    for call in calls {
        for (name, more) in [
            ("trait", "pub trait T {\n    fn load(&self);\n}\n"),
            ("trait impl", "impl T for K {\n    fn load(&self) {}\n}\n"),
            ("Deref", "impl std::ops::Deref for K {\n    type Target = i32;\n}\n"),
            ("variant", "pub enum E {\n    load(i32),\n}\n"),
        ] {
            let same_file = lib(&format!("{more}{METHOD}"));
            nothing_found(name, &krate(same_file, call));
            let mut files = krate(lib(METHOD), call);
            files.push(same("src/t.rs", &format!("use crate::a::K;\n{more}")));
            nothing_found(name, &files);
        }
    }
}

#[test]
fn a_path_that_may_lead_elsewhere_is_left_out() {
    silent(
        &lib(METHOD),
        K,
        &[
            ("type parameter", "fn u<K: T>(k: &K) { K::load(k); }"),
            ("local struct", "fn u(k: &J) { struct K; K::load(k); }"),
            ("import in the function", "fn u(k: &J) { use crate::c::K; K::load(k); }"),
            ("glob in the function", "fn u(k: &J) { use crate::c::*; K::load(k); }"),
            ("a value", "fn u() { let f = K::load; }"),
            ("a longer path", "fn u() { K::x::load(); }"),
            ("another method", "fn u(k: &K) { K::save(k); }"),
        ],
    );
    silent(
        &lib(METHOD),
        "",
        &[
            ("another module's", "use crate::c::K;\nfn u(k: &K) { K::load(k); }"),
            ("its own", "struct K;\nfn u(k: &K) { K::load(k); }"),
            ("no import", "fn u(k: &J) { K::load(k); }"),
            ("cfg", "#[cfg(unix)]\nuse crate::a::K;\nfn u(k: &K) { K::load(k); }"),
            ("the module", "use crate::a;\nfn u() { a::load(); }"),
        ],
    );
    let free = "pub mod K {\n    pub fn load() {}\n}\npub struct J;\nimpl J {\n    pub fn load(&self) {}\n}\n";
    silent(&lib(free), "", &[("a module K", "fn u() { crate::a::K::load(); }")]);
    let no_self = method("&self", "");
    silent(&no_self, K, &[("no self", "fn u() { K::load(); }")]);
}

#[test]
fn a_let_that_may_be_something_else_is_left_out() {
    silent(
        &lib(METHOD),
        K,
        &[
            ("bound again", "fn u() { let k = K; let k = make(); k.load(); }"),
            ("match", "fn u() { let k = K; match make() { Some(k) => { k.load(); } _ => {} } }"),
            ("closure", "fn u() { let k = K; make(|k| k.load()); }"),
            ("macro", "fn u() { let k = K; bind!(k); k.load(); }"),
            ("a parameter too", "fn u(k: &J) { k.load(); let k = K; }"),
            ("const in the function", "fn u() { let k = K; { const k: J = J; k.load(); } }"),
            ("static in the function", "fn u() { let k = K; { static k: J = J; k.load(); } }"),
            ("sibling block", "fn u() { { let k = K; } k.load(); }"),
            ("after the call", "fn u() { k.load(); let k = K; }"),
            ("its own value", "fn u() { let k: K = k.load(); }"),
            ("outer function", "fn u() { let k = K; fn v() { k.load(); } }"),
            ("cfg", "fn u() {\n    #[cfg(unix)]\n    // Yes.\n    let k = K;\n    k.load();\n}"),
            ("local const", "fn u() { const K: J = J; let k = K; k.load(); }"),
            ("const parameter", "fn u<const K: usize>() { let k = K; k.load(); }"),
            ("local function", "fn u() { fn K() {} let k = K; k.load(); }"),
            ("another type", "fn u() { let k: J = K.into(); k.load(); }"),
            ("inferred type", "fn u() { let k: _ = K; k.load(); }"),
            ("reference type", "fn u() { let k: &K = make(); k.load(); }"),
            ("reference", "fn u() { let k = &K; k.load(); }"),
            ("call", "fn u() { let k = K::new(); k.load(); }"),
            ("ref pattern", "fn u() { let ref k = K; k.load(); }"),
            ("tuple pattern", "fn u() { let (k, j) = (K, K); k.load(); }"),
            ("type parameter", "fn u<K: T>() { let k: K = make(); k.load(); }"),
            ("local type", "fn u() { struct K; let k = K; k.load(); }"),
        ],
    );
    silent(
        &method("&self", "&mut self"),
        K,
        &[("not mut", "fn u() { let k = K; k.load(); }")],
    );
    let tuple = method("K;", "K(i32);");
    silent(
        &tuple,
        K,
        &[
            ("constructor", "fn u() { let k = K; k.load(); }"),
            ("constructor's result", "fn u() { let k = K(1); k.load(); }"),
        ],
    );
    let beside = lib(&format!("pub struct J;\npub const K: J = J;\n{}", METHOD.replace("K;", "K {}")));
    silent(&beside, K, &[("const beside the type", "fn u() { let k = K; k.load(); }")]);
    // Only one version has a unit struct.
    let braced = METHOD.replace("K;", "K {}");
    let changed = file(LIB, &braced, &made(METHOD), &braced);
    silent(&changed, K, &[("made a unit struct", "fn u() { let k = K; k.load(); }")]);
}

#[test]
fn an_alias_that_may_be_something_else_is_left_out() {
    silent(
        &lib(FREE),
        L,
        &[
            ("function", "fn u() { l(); }\nmod t { fn l() {} }"),
            ("nested function", "fn u() { fn l() {} l(); }"),
            ("static", "static l: fn() = f;\nfn u() { l(); }"),
            ("const parameter", "fn u<const l: usize>() { l(); }"),
            ("parameter", "fn u(l: fn()) { l(); }"),
            ("let in another function", "fn u() { l(); }\nfn v() { let l = 1; }"),
            ("second import", "use crate::c::x as l;\nfn u() { l(); }"),
            ("import in the function", "fn u() { use crate::c::x as l; l(); }"),
            ("glob in the function", "fn u() { use crate::c::*; l(); }"),
            ("never called", "fn u() { let f = l; }"),
            ("another scope", "mod t { fn u() { l(); } }"),
            ("method", "fn u(l: &J) { l.l(); }"),
            ("path", "fn u() { c::l(); }"),
        ],
    );
    silent(
        &lib(FREE),
        "",
        &[
            ("cfg", "#[cfg(unix)]\nuse crate::a::load as l;\nfn u() { l(); }"),
            ("another module's", "use crate::c::load as l;\nfn u() { l(); }"),
            ("another crate's", "use other::a::load as l;\nfn u() { l(); }"),
            ("only in the function", "fn u() { use crate::a::load as l; l(); }"),
            ("another function as it", "use crate::a::save as load;\nfn u() { load(); }"),
            ("a cast", "fn u() { let x = load as usize; usize(); }"),
        ],
    );
    // The type's alias is no function.
    silent(&lib(METHOD), "", &[("type", "use crate::a::K as load;\nfn u() { load(); }")]);
}
