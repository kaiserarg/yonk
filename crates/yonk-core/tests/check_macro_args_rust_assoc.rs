//! A call by path of an associated function with the old number of arguments, in
//! the arguments of a standard Rust macro: `format!("{}", crate::a::K::f(1))`
//! (bead yonk-1lp83.352).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// definition, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changing: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, changing: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, using);
    assert_eq!(merged, merge(using, changing), "{path}");
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        using: using.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const A: &str = "src/a.rs";
const B: &str = "src/b.rs";
const MODS: &str = "pub mod a;\npub mod b;\n";
const K: &str = "pub struct K;\nimpl K {\n    pub fn f(n: u32) -> u32 { n }\n}\n";
const K2: &str = "pub struct K;\nimpl K {\n    pub fn f(n: u32, m: u32) -> u32 { n + m }\n}\n";
const CALL: &str = "pub fn u() { println!(\"{}\", crate::a::K::f(1)); }\n";
const MESSAGE: &str = "{S} changed `K::f` to take 2 arguments, but {O} added 1 call with 1 \
                       argument in a macro's arguments";

/// A crate where one side turns `src/a.rs` from `old` to `new` and the other
/// adds `user`.
fn krate(old: &str, new: &str, user: &str) -> Vec<File> {
    vec![
        same("src/lib.rs", MODS),
        file(A, old, new, old),
        file(B, "", "", &format!("{}\n", user.trim_end())),
    ]
}

/// `text` with one and with two parameters where it says `ARGS`.
fn both(text: &str) -> [String; 2] {
    ["n: u32", "n: u32, m: u32"].map(|args| text.replace("ARGS", args))
}

/// Every finding, of any kind, when `side` changes the definition.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changing, &f.using),
                MergeSide::Theirs => (&f.using, &f.changing),
            };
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

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.changing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding in both side orders. `{S}` and `{O}` in `message` stand
/// for the side that changes the definition and the other one.
fn found(name: &str, files: &[File], path: &str, kind: FindingKind, symbol: &str, message: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind,
            symbol: symbol.into(),
            side: Some(side),
            message: message.replace("{S}", s).replace("{O}", o),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn call_found(name: &str, files: &[File], path: &str) {
    found(name, files, path, FindingKind::ArityMismatch, "K::f", MESSAGE);
}

fn nothing_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

fn silent(users: &[(&str, &str)]) {
    for (name, user) in users {
        nothing_found(name, &krate(K, K2, user));
    }
}

fn silent_definitions(definitions: &[(&str, &str)]) {
    for (name, text) in definitions {
        let [old, new] = both(text);
        nothing_found(name, &krate(&old, &new, CALL));
    }
}

#[test]
fn the_beads_case_is_reported() {
    let manifest = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let old = "pub struct K;\n\nimpl K {\n    pub fn f(n: u32) -> u32 {\n        n\n    }\n}\n";
    let new = "pub struct K;\n\nimpl K {\n    pub fn f(n: u32, m: u32) -> u32 {\n        n + m\n    }\n}\n";
    let z = "pub fn z() -> u32 {\n    0\n}\n";
    let user =
        format!("{z}\npub fn g() -> String {{\n    format!(\"{{}}\", crate::a::K::f(1))\n}}\n");
    let files = [
        same("Cargo.toml", manifest),
        same("src/lib.rs", MODS),
        file(A, old, new, old),
        file(B, z, z, &user),
    ];
    call_found("rs-macro-assoc", &files, B);
}

#[test]
fn every_clear_path_is_reported() {
    for (name, user) in [
        ("imported", "use crate::a::K;\nfn u() { println!(\"{}\", K::f(1)); }"),
        ("alias", "use crate::a::K as J;\nfn u() { println!(\"{}\", J::f(1)); }"),
        ("super", "fn u() { println!(\"{}\", super::a::K::f(1)); }"),
        ("raw names", "fn u() { println!(\"{}\", crate::a::r#K::r#f(1)); }"),
        ("nested macro", "fn u() { println!(\"{}\", format!(\"{}\", crate::a::K::f(1))); }"),
        ("in a method", "struct X;\nimpl X { fn u(&self) { assert!(crate::a::K::f(1) == 1); } }"),
    ] {
        call_found(name, &krate(K, K2, user), B);
    }
}

#[test]
fn every_clear_definition_is_reported() {
    for (name, text) in [
        ("enum", "pub enum K { X }\nimpl K { pub fn f(ARGS) {} }\n"),
        ("union", "pub union K { x: u32 }\nimpl K { pub fn f(ARGS) {} }\n"),
        ("generic", "pub struct K<T>(T);\nimpl<T> K<T> { pub fn f(ARGS) {} }\n"),
        ("derived", "#[derive(Debug, Clone)]\npub struct K;\nimpl K { pub fn f(ARGS) {} }\n"),
        ("attribute", "pub struct K;\nimpl K { #[inline] #[must_use] pub fn f(ARGS) {} }\n"),
        ("another impl", "pub struct K;\nimpl K { pub fn f(ARGS) {} }\nimpl K { fn g() {} }\n"),
        ("method of a trait", "pub struct K;\nimpl K { pub fn f(ARGS) {} }\ntrait T { fn g(); }\n"),
    ] {
        let [old, new] = both(text);
        call_found(name, &krate(&old, &new, CALL), B);
    }
    let [old, new] = both(
        "pub struct K;\nimpl K { pub fn f(ARGS) {} }\n\npub struct J;\n\nimpl J { pub fn f(n: u32) {} }\n",
    );
    let user = "fn u() { println!(\"{} {}\", crate::a::K::f(1), crate::a::J::f(1)); }";
    call_found("two types, one changed", &krate(&old, &new, user), B);
}

#[test]
fn a_call_in_the_defining_file_is_reported() {
    let pad = "\nfn pad() {}\n\nfn end() {}\n";
    let base = format!("{K}{pad}");
    let using = format!("{base}\nfn u() {{\n    println!(\"{{}}\", K::f(1));\n}}\n");
    call_found("bare", &[file(A, &base, &format!("{K2}{pad}"), &using)], A);
}

#[test]
fn a_removed_parameter_is_reported_with_the_number_of_calls() {
    let new = "pub struct K;\nimpl K {\n    pub fn f() -> u32 { 1 }\n}\n";
    found(
        "removed",
        &krate(K2, new, "fn u() { println!(\"{} {}\", crate::a::K::f(1, 2), crate::a::K::f(3, 4)); }"),
        B,
        FindingKind::ArityMismatch,
        "K::f",
        "{S} changed `K::f` to take 0 arguments, but {O} added 2 calls with 2 arguments in a \
         macro's arguments",
    );
}

#[test]
fn a_plain_and_a_macro_call_give_one_finding() {
    let user = "fn u() { crate::a::K::f(1); println!(\"{}\", crate::a::K::f(1)); }";
    for side in SIDES {
        let found = findings(&krate(K, K2, user), side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::ArityMismatch);
    }
}

#[test]
fn a_free_function_of_that_name_has_its_own_finding() {
    let [old, new] = both("pub fn f(ARGS) {}\npub struct K;\nimpl K { pub fn f(ARGS) {} }\n");
    let user = "fn u() { println!(\"{} {}\", crate::a::f(1), crate::a::K::f(1)); }";
    for side in SIDES {
        let found = findings(&krate(&old, &new, user), side);
        let symbols: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(symbols, ["K::f", "f"], "{found:?}");
    }
}

#[test]
fn a_name_defined_twice_or_by_a_trait_is_left_out() {
    silent_definitions(&[
        (
            "cfg twins of the impl",
            "pub struct K;\n#[cfg(unix)]\nimpl K { pub fn f(ARGS) {} }\n#[cfg(windows)]\nimpl K { pub fn f(n: u32) {} }\n",
        ),
        (
            "cfg twins of the function",
            "pub struct K;\nimpl K {\n#[cfg(unix)]\npub fn f(ARGS) {}\n#[cfg(windows)]\npub fn f(n: u32) {}\n}\n",
        ),
        (
            "cfg twins of the type",
            "#[cfg(unix)]\npub struct K;\n#[cfg(windows)]\npub struct K(u32);\nimpl K { pub fn f(ARGS) {} }\n",
        ),
        ("cfg on the impl", "pub struct K;\n#[cfg(unix)]\nimpl K { pub fn f(ARGS) {} }\n"),
        ("cfg on the function", "pub struct K;\nimpl K { #[cfg(unix)] pub fn f(ARGS) {} }\n"),
        ("cfg on the type", "#[cfg(unix)]\npub struct K;\nimpl K { pub fn f(ARGS) {} }\n"),
        ("attribute macro", "pub struct K;\n#[wrap]\nimpl K { pub fn f(ARGS) {} }\n"),
        (
            "two specialized impls",
            "pub struct K<T>(T);\nimpl K<u8> { pub fn f(ARGS) {} }\nimpl K<u16> { pub fn f(n: u32) {} }\n",
        ),
        (
            "a trait",
            "pub struct K;\nimpl K { pub fn f(ARGS) {} }\npub trait T { fn f(n: u32); }\n",
        ),
        (
            "a trait's impl",
            "pub struct K;\nimpl K { pub fn f(ARGS) {} }\nimpl crate::t::T for K { fn f(n: u32) {} }\n",
        ),
        ("only a trait's impl", "pub struct K;\nimpl crate::t::T for K { fn f(ARGS) {} }\n"),
        (
            "a macro's tokens",
            "pub struct K;\nimpl K { pub fn f(ARGS) {} }\nmacro_rules! m { () => { fn f(n: u32) {} } }\n",
        ),
        (
            "a type in a macro's tokens",
            "pub struct K;\nimpl K { pub fn f(ARGS) {} }\nmake! { pub struct K; }\n",
        ),
    ]);
    for (name, text) in [
        ("an impl in another file", "impl crate::a::K { #[cfg(x)] pub fn f(n: u32) {} }\n"),
        ("a trait in another file", "pub trait T { fn f(n: u32); }\n"),
    ] {
        let mut files = krate(K, K2, CALL);
        files.push(same("src/c.rs", text));
        nothing_found(name, &files);
    }
}

#[test]
fn a_macro_that_may_not_be_the_standard_one_is_left_out() {
    let own = "macro_rules! format {\n    ($($t:tt)*) => {};\n}\n";
    let call = "fn u() { format!(\"{}\", crate::a::K::f(1)); }";
    silent(&[
        ("defined", &format!("{own}{call}")),
        ("imported", &format!("use x::format;\n{call}")),
        ("unknown", "fn u() { foo!(crate::a::K::f(1)); }"),
        ("standard in unknown", "fn u() { foo! { format!(\"{}\", crate::a::K::f(1)) } }"),
    ]);
    let mut files = krate(K, K2, call);
    files.push(same("src/m.rs", own));
    nothing_found("defined in another file", &files);
}

#[test]
fn methods_are_left_out() {
    silent(&[
        ("value", "use crate::a::K;\nfn u(k: K) { println!(\"{}\", k.f(1)); }"),
        ("unit value", "fn u() { println!(\"{}\", crate::a::K.f(1)); }"),
    ]);
    let [old, new] = both("pub struct K;\nimpl K { pub fn f(&self, ARGS) {} }\n");
    for (name, user) in [
        ("self, on a value", "fn u(k: crate::a::K) { println!(\"{}\", k.f(1)); }"),
        ("self, by path", "fn u(k: crate::a::K) { println!(\"{}\", crate::a::K::f(&k, 1)); }"),
    ] {
        nothing_found(name, &krate(&old, &new, user));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (name, files) in [
        ("use in base", vec![file(A, K, K2, K), same(B, CALL)]),
        (
            "the changing side has an old one",
            vec![file(A, K, K2, K), file(B, "", "", CALL), same("src/c.rs", CALL)],
        ),
        ("one side does both", vec![file(A, K, K2, K), file(B, "", CALL, "")]),
        ("both sides change it", vec![file(A, K, K2, K2), file(B, "", "", CALL)]),
        ("nobody changes it", vec![same(A, K), file(B, "", "", CALL)]),
    ] {
        nothing_found(name, &files);
    }
    silent(&[
        ("new count", "fn u() { println!(\"{}\", crate::a::K::f(1, 2)); }"),
        ("wrong count", "fn u() { println!(\"{}\", crate::a::K::f(1, 2, 3)); }"),
        (
            "wrong count beside an old one",
            "fn u() { println!(\"{} {}\", crate::a::K::f(1), crate::a::K::f(1, 2, 3)); }",
        ),
    ]);
}

#[test]
fn anything_unclear_is_left_out() {
    silent(&[
        ("own type", "struct K;\nfn u() { println!(\"{}\", K::f(1)); }"),
        ("local type", "use crate::a::K;\nfn u() { struct K; println!(\"{}\", K::f(1)); }"),
        ("type parameter", "use crate::a::K;\nfn u<K: T>() { println!(\"{}\", K::f(1)); }"),
        ("type alias", "type K = X;\nfn u() { println!(\"{}\", K::f(1)); }"),
        ("no import", "fn u() { println!(\"{}\", K::f(1)); }"),
        ("imported from elsewhere", "use x::K;\nfn u() { println!(\"{}\", K::f(1)); }"),
        ("unknown module", "fn u() { println!(\"{}\", crate::c::K::f(1)); }"),
        ("another type", "fn u() { println!(\"{}\", crate::a::J::f(1)); }"),
        ("Self", "struct X;\nimpl X { fn u() { println!(\"{}\", Self::f(1)); } }"),
        ("qualified", "use crate::a::K;\nfn u() { println!(\"{}\", <K>::f(1)); }"),
        ("type arguments", "fn u() { println!(\"{}\", crate::a::K::<u8>::f(1)); }"),
        ("no call", "fn u() { println!(\"{}\", g(crate::a::K::f)); }"),
        ("closure", "fn u() { println!(\"{}\", crate::a::K::f(|a, b| a)); }"),
        ("generics", "fn u() { println!(\"{}\", crate::a::K::f(g::<A, B>())); }"),
        ("string", "fn u() { println!(\"crate::a::K::f(1)\"); }"),
    ]);
    let mut files = krate(K, K2, CALL);
    files[0] = same("src/lib.rs", "#[path = \"x.rs\"]\npub mod a;\npub mod b;\n");
    nothing_found("moved module", &files);
    silent_definitions(&[
        ("impl in another module", "pub struct K;\nmod x { use super::K; impl K { pub fn f(ARGS) {} } }\n"),
        ("impl in a function", "pub struct K;\nfn x() { impl K { pub fn f(ARGS) {} } }\n"),
        ("cfg on a parameter", "pub struct K;\nimpl K { pub fn f(#[cfg(x)] a: u8, ARGS) {} }\n"),
    ]);
}
