//! A Rust method one side changes from `&self` to `&mut self`, and a call of it
//! on a local without `mut` the other side adds: git merges it clean and the
//! result doesn't compile (bead yonk-1lp83.357). Every case runs in both side
//! orders. Writes to a local are in the other `check_mut_rust*.rs` files.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// method, on the side that adds the call, and merged.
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
        assert!(m.is_clean(), "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, calling);
    assert_eq!(merged, merge(calling, changing), "{path}");
    for text in [base, changing, calling, &merged] {
        let parsed = parse_entities(rust(), text);
        assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
    }
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        calling: calling.into(),
        merged,
    }
}

fn rust() -> Language {
    Language::from_path("x.rs".as_ref()).expect("rust is built in")
}

const LIB: &str = "src/a.rs";
const USER: &str = "src/b.rs";
const Z: &str = "pub fn z() {}\n";
/// The bead's `src/a.rs`.
const A: &str = "pub struct K { pub n: u32 }
impl K {
    pub fn inc(&self) -> u32 { self.n }
}
";
const CALL: &str = "pub fn f() -> u32 { let k = crate::a::K { n: 1 }; k.inc() }\n";

/// `text` with the method changed as in the bead.
fn mutable(text: &str) -> String {
    let new = text.replace(
        "inc(&self) -> u32 { self.n }",
        "inc(&mut self) -> u32 { self.n += 1; self.n }",
    );
    assert_ne!(new, text, "no method to change");
    new
}

/// `src/a.rs` with the text `a`, whose method one side changes.
fn changed(a: &str) -> File {
    file(LIB, a, &mutable(a), a)
}

/// The bead's change, and `text` added to `src/b.rs` by the other side.
fn called(text: &str) -> Vec<File> {
    called_in(A, text)
}

/// Like [`called`], with the text `a` for `src/a.rs`.
fn called_in(a: &str, text: &str) -> Vec<File> {
    vec![changed(a), file(USER, Z, Z, &format!("{Z}{text}"))]
}

/// Every finding, of any kind, when `side` changes the method.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changing, &f.calling),
                MergeSide::Theirs => (&f.calling, &f.changing),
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

fn finding(path: Option<&str>, side: MergeSide, call: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "inc".into(),
        side: Some(side),
        message: format!(
            "{s} changed `K::inc` from `&self` to `&mut self`, but {o} added `{call}` on a `k` \
             without `mut`."
        ),
    }
}

fn assert_found(name: &str, files: &[File], call: &str) {
    for side in SIDES {
        let want = finding(Some(USER), side, call);
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

#[test]
fn a_call_on_a_local_without_mut_is_reported() {
    // The bead's case, also with its unchanged `src/lib.rs`.
    assert_found("the bead's case", &called(CALL), "k.inc()");
    let mut files = called(CALL);
    let lib = "pub mod a;\npub mod b;\n";
    files.push(file("src/lib.rs", lib, lib, lib));
    assert_found("with src/lib.rs", &files, "k.inc()");

    for (name, text) in [
        (
            "an import",
            "use crate::a::K;\npub fn f() -> u32 { let k = K { n: 1 }; k.inc() }\n",
        ),
        (
            "an alias",
            "use crate::a::K as L;\npub fn f() -> u32 { let k = L { n: 1 }; k.inc() }\n",
        ),
        (
            "a module",
            "pub fn f() -> u32 { let k = super::a::K { n: 1 }; k.inc() }\n",
        ),
        (
            "a closure",
            "pub fn f() -> u32 { let k = crate::a::K { n: 1 }; let g = || k.inc(); g() }\n",
        ),
        (
            "an inner block",
            "pub fn f(b: bool) { let k = crate::a::K { n: 1 }; if b { k\n    .inc(); } }\n",
        ),
        (
            "a harmless attribute",
            "#[inline]\npub fn f() -> u32 { let k = crate::a::K { n: 1 }; k.inc() }\n",
        ),
    ] {
        let call = if text.contains("\n    .inc") {
            "k .inc()"
        } else {
            "k.inc()"
        };
        assert_found(name, &called(text), call);
    }

    for (name, a) in [
        ("a derive", format!("#[derive(Debug, Clone)]\n{A}")),
        (
            "a trait whose method has another name",
            format!("{A}pub trait T {{ fn t(&self); }}\nimpl T for K {{ fn t(&self) {{}} }}\n"),
        ),
        (
            "an impl of a known trait",
            format!("{A}impl Default for K {{ fn default() -> K {{ K {{ n: 0 }} }} }}\n"),
        ),
    ] {
        assert_found(name, &called_in(&a, CALL), "k.inc()");
    }
}

#[test]
fn both_changes_in_one_file_are_reported() {
    let gap = "\npub fn a() {}\n\npub fn b() {}\n\n";
    let base = format!("{A}{gap}");
    let changing = mutable(&base);
    let calling = format!("{base}pub fn f() -> u32 {{ let k = K {{ n: 1 }}; k.inc() }}\n");
    let f = file(LIB, &base, &changing, &calling);
    for side in SIDES {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&f.changing, &f.calling),
            MergeSide::Theirs => (&f.calling, &f.changing),
        };
        let found = check(rust(), &f.base, ours, theirs, &f.merged);
        assert_eq!(found, [finding(None, side, "k.inc()")], "{side:?}");
    }
}

#[test]
fn a_local_that_needs_no_mut_or_is_unclear_is_silent() {
    for (name, body) in [
        ("mut", "let mut k = K { n: 1 }; k.inc();"),
        ("a reference", "let k = &mut K { n: 1 }; k.inc();"),
        (
            "a typed reference",
            "let k: &mut K = &mut K { n: 1 }; k.inc();",
        ),
        ("a call", "let k = make(); k.inc();"),
        ("shadowed", "let k = K { n: 1 }; let mut k = k; k.inc();"),
        (
            "shadowed by a raw name",
            "let k = K { n: 1 }; let mut r#k = k; k.inc();",
        ),
        (
            "a macro may shadow it",
            "let k = K { n: 1 }; rebind!(k); k.inc();",
        ),
        ("out of scope", "{ let k = K { n: 1 }; } k.inc();"),
        ("before the let", "k.inc(); let k = K { n: 1 };"),
        ("a field of it", "let k = W { k: K { n: 1 } }; k.k.inc();"),
        ("another type", "let k = W { n: 1 }; k.inc();"),
        ("another method", "let k = K { n: 1 }; k.dec(); inc();"),
        ("a field that is called", "let k = K { n: 1 }; (k.inc)();"),
        (
            "cfg on the call",
            "let k = K { n: 1 }; #[cfg(unix)] k.inc();",
        ),
        (
            "cfg on the let",
            "#[cfg(unix)] let k = K { n: 1 }; k.inc();",
        ),
        (
            "cfg on an arm",
            "let k = K { n: 1 }; match 1 { #[cfg(unix)] 1 => { k.inc(); } _ => {} }",
        ),
        (
            "cfg in the body",
            "#![cfg(unix)] let k = K { n: 1 }; k.inc();",
        ),
        (
            "a local type",
            "struct K { n: u32 } let k = K { n: 1 }; k.inc();",
        ),
        (
            "a local import",
            "use crate::c::K; let k = K { n: 1 }; k.inc();",
        ),
        (
            "a local glob",
            "use crate::c::*; let k = K { n: 1 }; k.inc();",
        ),
        (
            "a macro may define the type",
            "types!(); let k = K { n: 1 }; k.inc();",
        ),
    ] {
        let text = format!("use crate::a::K;\npub fn f() {{ {body} }}\n");
        assert_silent(name, &called(&text));
    }
    for (name, text) in [
        (
            "a parameter",
            "pub fn f(k: &mut crate::a::K) -> u32 { k.inc() }\n",
        ),
        (
            "another K",
            "pub struct K { n: u32 }\npub fn f() { let k = K { n: 1 }; k.inc(); }\n",
        ),
        (
            "an unknown K",
            "use crate::c::K;\npub fn f() { let k = K { n: 1 }; k.inc(); }\n",
        ),
        (
            "a type parameter",
            "use crate::a::K;\npub fn f<K>() { let k = K { n: 1 }; k.inc(); }\n",
        ),
        (
            "cfg on the function",
            "#[cfg(unix)]\npub fn f() { let k = crate::a::K { n: 1 }; k.inc(); }\n",
        ),
        (
            "cfg on the import",
            "#[cfg(unix)]\nuse crate::a::K;\npub fn f() { let k = K { n: 1 }; k.inc(); }\n",
        ),
        (
            "an unknown attribute",
            "#[rewrite]\npub fn f() { let k = crate::a::K { n: 1 }; k.inc(); }\n",
        ),
        (
            "a macro's arguments",
            "pub fn f() { let k = crate::a::K { n: 1 }; println!(\"{}\", k.inc()); }\n",
        ),
    ] {
        assert_silent(name, &called(text));
    }
}

#[test]
fn a_method_or_type_that_is_unclear_is_silent() {
    let twin = "#[cfg(windows)]\nimpl K {\n    pub fn inc(&self) -> u32 { 0 }\n}\n";
    let on_trait = "pub trait T { fn inc(&self) -> u32; }\n";
    let trait_impl = "impl T for K { fn inc(&self) -> u32 { 0 } }\n";
    for (name, a) in [
        ("two methods", format!("{A}{twin}")),
        (
            "two methods, by path",
            format!("{A}{}", twin.replace("impl K", "impl crate::a::K")),
        ),
        ("a trait's method", format!("{A}{on_trait}{trait_impl}")),
        ("a trait that is only declared", format!("{A}{on_trait}")),
        (
            "a trait's impl",
            format!("{A}use crate::t::T;\n{trait_impl}"),
        ),
        (
            "an impl of an unknown trait",
            format!("{A}impl crate::t::T for K {{}}\n"),
        ),
        ("cfg on the struct", format!("#[cfg(unix)]\n{A}")),
        (
            "cfg_attr on the struct",
            format!("#[cfg_attr(unix, derive(Debug))]\n{A}"),
        ),
        (
            "cfg on the impl",
            A.replace("impl K", "#[cfg(unix)]\nimpl K"),
        ),
        (
            "cfg on the method",
            A.replace("    pub fn", "    #[cfg(unix)]\n    pub fn"),
        ),
        ("cfg on the file", format!("#![cfg(unix)]\n{A}")),
        (
            "an unknown attribute on the impl",
            A.replace("impl K", "#[rewrite]\nimpl K"),
        ),
        (
            "two types",
            format!("{A}#[cfg(windows)]\npub struct K {{ pub n: u32 }}\n"),
        ),
        (
            "a generic type",
            A.replace("struct K", "struct K<const N: u8 = 1>"),
        ),
        (
            "an enum",
            A.replace("struct K { pub n: u32 }", "enum K { N }"),
        ),
        (
            "a macro that names the method",
            format!("{A}counter!(inc);\n"),
        ),
        ("a macro that names the type", format!("{A}counter!(K);\n")),
        (
            "a macro's body",
            format!("{A}macro_rules! m {{ () => {{ fn inc(&self) {{}} }} }}\n"),
        ),
        ("a moved module", format!("{A}#[path = \"x.rs\"]\nmod x;\n")),
        ("an include", format!("{A}include!(\"x.rs\");\n")),
    ] {
        assert_silent(name, &called_in(&a, CALL));
    }

    let module = format!("#[cfg(unix)]\npub mod m {{\n{A}}}\n");
    assert_silent(
        "cfg on the module",
        &called_in(&module, &CALL.replace("a::K", "a::m::K")),
    );
    let module = module.replace("#[cfg(unix)]\n", "");
    let files = called_in(&module, &CALL.replace("a::K", "a::m::K"));
    assert_found("a module", &files, "k.inc()");

    // `Clone` takes `&self`, so its method is tried first.
    let a = format!("#[derive(Clone)]\n{A}").replace("inc", "clone");
    let changing = a.replace("&self", "&mut self");
    let calling = format!("{Z}{}", CALL.replace("inc", "clone"));
    let files = [file(LIB, &a, &changing, &a), file(USER, Z, Z, &calling)];
    assert_silent("a derived method", &files);

    // A trait in another file.
    let mut files = called(CALL);
    let t = format!("{on_trait}impl<X> T for X {{ fn inc(&self) -> u32 {{ 0 }} }}\n");
    files.push(file("src/t.rs", &t, &t, &t));
    assert_silent("a trait in another file", &files);
}

#[test]
fn only_a_break_that_the_merge_made_is_reported() {
    let with_call = format!("{Z}{CALL}");
    let fixed = with_call.replace("let k", "let mut k");
    let a = mutable(A);

    let on_side = |text: &str| file(USER, Z, text, Z);
    assert_silent(
        "one side made both changes",
        &[changed(A), on_side(&with_call)],
    );

    let other = "src/c.rs";
    let files = [
        changed(A),
        file(USER, Z, Z, &with_call),
        file(other, Z, &with_call, Z),
    ];
    assert_silent("the changing side was broken", &files);
    let files = [changed(A), file(USER, &with_call, &with_call, &with_call)];
    assert_silent("an old call", &files);
    let files = [changed(A), file(USER, &with_call, &fixed, &with_call)];
    assert_silent("the changing side fixed the call", &files);
    let files = [changed(A), file(USER, Z, Z, &fixed)];
    assert_silent("the new call is right", &files);

    let files = [file(LIB, &a, &a, &a), file(USER, Z, Z, &with_call)];
    assert_silent("it took `&mut self` before", &files);
    let files = [file(LIB, A, &a, &a), file(USER, Z, Z, &with_call)];
    assert_silent("both sides changed it", &files);
    let files = [file(LIB, &a, A, &a), file(USER, Z, Z, &with_call)];
    assert_silent("it takes `&self` now", &files);

    // The old call was fixed with the change, the new one is broken.
    let (old, tail) = (CALL.replace("fn f", "fn old"), "\npub fn a() {}\n\n");
    let base = format!("{old}{tail}");
    let files = [
        changed(A),
        file(
            USER,
            &base,
            &base.replace("let k", "let mut k"),
            &format!("{base}{CALL}"),
        ),
    ];
    assert_found("a new call beside a fixed one", &files, "k.inc()");
}
