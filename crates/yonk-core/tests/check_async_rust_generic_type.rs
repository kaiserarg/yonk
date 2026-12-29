//! A method of a generic type `K<T>` that one side makes `async`, and a call of
//! it on a receiver written `K<..>` that the other side adds without `.await`
//! (bead yonk-1lp83.313).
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
const USER: &str = "src/u.rs";
const MODS: &str = "pub mod a;\npub mod u;\n";
const BASE_USER: &str = "pub fn z() {}\n";
const GENERIC: &str = "pub struct K<T>(pub T);
impl<T> K<T> { pub fn load(&self) -> u32 { 1 } }
";
const CALL: &str = "pub fn z() {}
pub fn g(k: &crate::a::K<u8>) -> u32 { k.load() + 1 }
";

/// Every finding, of any kind, when `side` makes the method `async`.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.marking, &f.calling),
                MergeSide::Theirs => (&f.calling, &f.marking),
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
    for f in files {
        for src in [&f.base, &f.marking, &f.calling, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path` at `place`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, place: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch,
            symbol: "load".into(),
            side: Some(side),
            message: format!(
                "{s} made `K::load` async, but {o} added a call that uses its result \
                 without `.await` ({place})"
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

/// `text` with its first `fn load` made `async`.
fn made(text: &str) -> String {
    assert!(text.contains("fn load"), "{text}");
    text.replacen("fn load", "async fn load", 1)
}

/// `src/a.rs`, where one side makes the first `fn load` of `base` `async`.
fn lib(base: &str) -> File {
    file(LIB, base, &made(base), base)
}

/// [`GENERIC`] with `from` replaced by `to`, and its method made `async`.
fn own(from: &str, to: &str) -> File {
    assert!(GENERIC.contains(from), "{from}");
    lib(&GENERIC.replace(from, to))
}

/// The bead's crate with `lib` as `src/a.rs`, where the other side writes
/// `user` in `src/u.rs`.
fn krate(lib: File, user: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODS), lib, file(USER, BASE_USER, BASE_USER, user)]
}

/// A user of `K` with the parameters `params`, and `body` on line 3.
fn with_k(params: &str, body: &str) -> String {
    format!("use crate::a::K;\nfn y({params}) {{\n    {body}\n}}\n")
}

#[test]
fn the_beads_case_is_reported() {
    let files = krate(lib(GENERIC), CALL);
    assert_found("bead", &files, USER, "line 2");
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours made `K::load` async, but theirs added a call that uses its result without \
         `.await` (line 2)"
    );
}

#[test]
fn every_receiver_of_a_generic_type_is_reported() {
    let of = |receiver: &str| own("&self", receiver);
    let add = "k.load() + 1;";
    for (name, lib, user) in [
        ("&", of("&self"), with_k("k: &K<u8>", add)),
        ("&mut", of("&mut self"), with_k("k: &mut K<u8>", add)),
        ("value", of("self"), with_k("k: K<u8>", add)),
        ("typed let", of("&self"), with_k("", "let k: &K<u8> = make(); k.load() + 1;")),
        ("nested argument", of("&self"), with_k("k: &K<Vec<K<u8>>>", add)),
        ("path by an import", of("&self"), with_k("k: &a::K<u8>", add).replace("a::K;", "a;")),
        ("alias", of("&self"), with_k("k: &J<u8>", add).replace("K;", "K as J;")),
        ("generic caller", of("&self"), with_k("k: &K<T>", add).replace("fn y", "fn y<T>")),
    ] {
        assert_found(name, &krate(lib, &user), USER, "line 3");
    }
}

#[test]
fn every_general_impl_is_reported() {
    for (name, base, receiver) in [
        (
            "two parameters, swapped",
            "pub struct K<A, B>(A, B);\nimpl<A, B> K<B, A> { pub fn load(&self) -> u32 { 1 } }\n",
            "&K<u8, u16>",
        ),
        (
            "default",
            "pub struct K<T = u8>(T);\nimpl<T> K<T> { pub fn load(&self) -> u32 { 1 } }\n",
            "&K<u8>",
        ),
        (
            "default left out by the caller",
            "pub struct K<A, B = u8>(A, B);\nimpl<A, B> K<A, B> { pub fn load(&self) -> u32 { 1 } }\n",
            "&K<u8>",
        ),
        (
            "enum",
            "pub enum K<T> { A(T) }\nimpl<T> K<T> { pub fn load(&self) -> u32 { 1 } }\n",
            "&K<u8>",
        ),
        (
            "another method in an impl for some arguments",
            "pub struct K<T>(T);\nimpl<T> K<T> { pub fn load(&self) -> u32 { 1 } }\nimpl K<u8> { fn x(&self) {} }\n",
            "&K<u8>",
        ),
    ] {
        let user = with_k(&format!("k: {receiver}"), "k.load() + 1;");
        assert_found(name, &krate(lib(base), &user), USER, "line 3");
    }
}

#[test]
fn every_misuse_is_reported_with_its_lines() {
    for (body, place) in [
        ("k.load()?;", "line 3"),
        ("k.load().unwrap();", "line 3"),
        ("let n: u32 = k.load();", "line 3"),
        ("k.load();", "line 3"),
        ("k.load() + k.load();", "line 3"),
        ("k\n        .load() + 1;", "line 4"),
        ("k.load() + 1;\n    x();\n    k.load() + 2;", "lines 3, 5"),
    ] {
        assert_found(body, &krate(lib(GENERIC), &with_k("k: &K<u8>", body)), USER, place);
    }
}

#[test]
fn a_call_in_the_same_file_is_reported() {
    let base = format!("{GENERIC}\nfn pad() {{}}\n\nfn end() {{}}\n");
    let calling = format!("{base}\nfn y(k: &K<u8>) -> u32 {{\n    k.load() + 1\n}}\n");
    let files = [file(LIB, &base, &made(&base), &calling)];
    assert_found("same file", &files, LIB, "line 9");
}

#[test]
fn impls_for_different_arguments_are_left_out() {
    let one = "pub struct K<T>(pub T);\n\nimpl K<u8> {\n    pub fn load(&self) -> u32 { 1 }\n}\n";
    let two = format!("{one}\nimpl K<u16> {{\n    pub fn load(&self) -> u32 {{ 2 }}\n}}\n");
    for (name, base) in [("one", one), ("two", two.as_str())] {
        for argument in ["u8", "u16"] {
            let user = with_k(&format!("k: &K<{argument}>"), "k.load() + 1;");
            nothing_found(&format!("{name}: {argument}"), &krate(lib(base), &user));
        }
    }
    let both = two.replace("pub fn", "pub async fn");
    let user = with_k("k: &K<u16>", "k.load() + 1;");
    nothing_found("both made async", &krate(file(LIB, &two, &both, &two), &user));
}

#[test]
fn a_legal_future_is_left_out() {
    for body in [
        "let f = k.load(); f.await;",
        "k.load().await;",
        "let n: u32 = k.load().await;",
        "spawn(k.load());",
        "return k.load();",
        "k.load()",
        "let n: Job = k.load();",
    ] {
        nothing_found(body, &krate(lib(GENERIC), &with_k("k: &K<u8>", body)));
    }
    let returned = "fn y(k: &crate::a::K<u8>) -> impl Future<Output = u32> + '_ { k.load() }\n";
    nothing_found("returned", &krate(lib(GENERIC), returned));
    for returns in ["impl Future<Output = u32>", "BoxFuture<'static, u32>"] {
        nothing_found(returns, &krate(own("u32", returns), CALL));
    }
    // `T` may be a future, so dropping the result may have been a mistake before.
    nothing_found("drops a T", &krate(own("u32", "T"), &with_k("k: &K<u8>", "k.load();")));
}

#[test]
fn a_method_that_may_be_a_traits_or_a_derefs_is_left_out() {
    for (name, text) in [
        ("trait's impl", "impl<T> L for crate::a::K<T> { fn load(&self) -> u32 { 2 } }\n"),
        ("trait", "trait L { fn load(&self) -> u32; }\n"),
        ("Deref", "impl<T> std::ops::Deref for crate::a::K<T> { type Target = T; }\n"),
    ] {
        let here = format!("{GENERIC}{text}");
        nothing_found(&format!("{name}, same file"), &krate(lib(&here), CALL));
        let mut files = krate(lib(GENERIC), CALL);
        files.push(same("src/t.rs", text));
        nothing_found(&format!("{name}, another file"), &files);
    }
    let only = own("impl<T> K<T>", "impl<T> L for K<T>");
    nothing_found("only the trait's method", &krate(only, CALL));
}

#[test]
fn an_unclear_impl_or_type_is_left_out() {
    let of = |ty: &str, block: &str| {
        lib(&format!("{ty}\n{block} {{ pub fn load(&self) -> u32 {{ 1 }} }}\n"))
    };
    let ty = "pub struct K<T>(pub T);";
    for (name, lib) in [
        ("bound on the impl", of(ty, "impl<T: Copy> K<T>")),
        ("where on the impl", of(ty, "impl<T> K<T> where T: Copy")),
        ("impl for a part", of(ty, "impl<T> K<Vec<T>>")),
        ("cfg on the impl", of(ty, "#[cfg(unix)]\nimpl<T> K<T>")),
        ("cfg on the type", of("#[cfg(unix)]\npub struct K<T>(pub T);", "impl<T> K<T>")),
        ("bound on the type", of("pub struct K<T: ?Sized>(pub Box<T>);", "impl<T> K<T>")),
        ("where on the type", of("pub struct K<T>(Box<T>) where T: ?Sized;", "impl<T> K<T>")),
        ("argument left out", of("pub struct K<T, U = u8>(T, U);", "impl<T> K<T>")),
        ("one parameter twice", of("pub struct K<T, U>(T, U);", "impl<T> K<T, T>")),
        ("lifetime", of("pub struct K<'a, T>(&'a T);", "impl<'a, T> K<'a, T>")),
        ("const", of("pub struct K<T, const N: usize>([T; N]);", "impl<T, const N: usize> K<T, N>")),
        ("type alias", of("pub type K<T> = J<T>;", "impl<T> K<T>")),
        ("type from elsewhere", of("use crate::c::K;", "impl<T> K<T>")),
        ("two types", of("pub struct K<T>(T);\npub struct K<T>(T, T);", "impl<T> K<T>")),
    ] {
        nothing_found(name, &krate(lib, CALL));
    }
    nothing_found("self: T", &krate(own("&self", "self: &Self"), CALL));
}

#[test]
fn an_unclear_receiver_is_left_out() {
    for (name, params, body) in [
        ("Box", "k: Box<K<u8>>", "k.load() + 1;"),
        ("two references", "k: &&K<u8>", "k.load() + 1;"),
        ("value for &self", "k: K<u8>", "k.load() + 1;"),
        ("&mut for &self", "k: &mut K<u8>", "k.load() + 1;"),
        ("let over it", "k: &K<u8>", "let k = make(); k.load() + 1;"),
        ("local type", "", "struct K<T>(T); fn x(k: &K<u8>) { k.load() + 1; }"),
    ] {
        nothing_found(name, &krate(lib(GENERIC), &with_k(params, body)));
    }
    let default = own("K<T>(", "K<T = u8>(");
    nothing_found("no arguments", &krate(default, &with_k("k: &K", "k.load() + 1;")));
    let other = "use crate::c::K;\nfn y(k: &K<u8>) { k.load() + 1; }\n";
    nothing_found("type of another module", &krate(lib(GENERIC), other));
    let plain = "pub struct K;\nimpl K { pub fn load(&self) -> u32 { 1 } }\n";
    nothing_found("arguments of a plain type", &krate(lib(plain), CALL));
}

#[test]
fn a_type_whose_parameters_change_is_left_out() {
    let marking = made(GENERIC).replace("K<T>", "K<T, U>").replace("impl<T>", "impl<T, U>");
    let files = krate(file(LIB, GENERIC, &marking, GENERIC), CALL);
    assert_parses("parameter added", &files);
    for side in SIDES {
        // Another check reports `K<u8>` itself, which now lacks an argument.
        let kinds: Vec<_> = findings(&files, side).into_iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FindingKind::BrokenReference], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let made = made(GENERIC);
    for (name, files) in [
        ("one side does both", vec![lib(GENERIC), file(USER, BASE_USER, CALL, BASE_USER)]),
        (
            "the other does both",
            vec![file(LIB, GENERIC, GENERIC, &made), file(USER, BASE_USER, BASE_USER, CALL)],
        ),
        ("call in base", vec![lib(GENERIC), same(USER, CALL)]),
        ("the marking side has one", vec![lib(GENERIC), new(USER, CALL), same("src/c.rs", CALL)]),
        ("both sides mark it", vec![file(LIB, GENERIC, &made, &made), new(USER, CALL)]),
        ("async in base", vec![same(LIB, &made), new(USER, CALL)]),
    ] {
        nothing_found(name, &[vec![same("src/lib.rs", MODS)], files].concat());
    }
}
