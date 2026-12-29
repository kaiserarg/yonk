//! A Rust struct whose field one side renames or removes, and a use `mk().n` of
//! that field, on a call of a function that returns the struct, that the other
//! side adds (bead yonk-1lp83.353).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that loses the field,
/// on the side that adds the use, and merged.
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

/// A file the using side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

/// `src/a.rs`, which the changing side turns from `old` into `new`.
fn changed(old: &str, new: &str) -> File {
    file("src/a.rs", old, new, old)
}

const OLD: &str = "pub struct S { pub n: u32, pub k: u32 }\n";
const NEW: &str = "pub struct S { pub k: u32 }\n";
const MK: &str = "pub fn mk() -> S { todo!() }\n";
const USE: &str = "pub fn f() -> u32 { crate::a::mk().n }\n";

/// `src/a.rs` with `rest` after the struct, and `text` in a new `src/b.rs`.
fn case(rest: &str, text: &str) -> Vec<File> {
    let a = |s: &str| format!("{s}{rest}");
    vec![changed(&a(OLD), &a(NEW)), new("src/b.rs", text)]
}

/// The bead's function, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    case(MK, text)
}

/// The bead's use of a function that is written as `mk`.
fn made_by(mk: &str) -> Vec<File> {
    case(mk, USE)
}

/// [`used`], and a file that no side changes.
fn beside(path: &'static str, text: &str) -> Vec<File> {
    [used(USE), vec![same(path, text)]].concat()
}

fn versions(files: &[File], side: MergeSide) -> Vec<FileVersions<'_>> {
    files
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
        .collect()
}

/// Every finding, of any kind, when `side` loses the field.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    check_merge(&versions(files, side))
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files {
        for src in [&f.base, &f.changing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

fn names(side: MergeSide) -> (&'static str, &'static str) {
    match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    }
}

/// Exactly one finding, with this message after the sides' names, in both side
/// orders.
fn assert_finding(name: &str, files: &[File], path: &str, did: &str, added: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = names(side);
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: "n".into(),
            side: Some(side),
            message: format!("{s} {did}, but {o} added {added}"),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_found(name: &str, files: &[File], path: &str, used: &str) {
    let did = "renamed or removed the field `n` of `S`";
    assert_finding(name, files, path, did, &format!("a use of it, `{used}`"));
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

/// The files the merge did not change; `None` for one that can't be read.
struct Repo<'a> {
    files: &'a [(&'a str, Option<&'a str>)],
    listed: bool,
}

impl RepoFiles for Repo<'_> {
    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        assert_eq!(dir, "src");
        self.listed
            .then(|| self.files.iter().map(|(path, _)| path.to_string()).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p)?.1;
        paths.iter().map(|p| text(p).map(str::to_string)).collect()
    }
}

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_case_is_reported_once() {
    let old = "pub struct S { pub n: u32 }\npub fn mk() -> S { S { n: 1 } }\n";
    for (name, new_text) in [
        ("renamed", "pub struct S { pub m: u32 }\npub fn mk() -> S { S { m: 1 } }\n"),
        ("removed", "pub struct S { }\npub fn mk() -> S { S { } }\n"),
    ] {
        let z = "pub fn z() {}\n";
        let files = [
            same("src/lib.rs", "pub mod a;\npub mod b;\n"),
            changed(old, new_text),
            file("src/b.rs", z, z, &format!("{z}{USE}")),
        ];
        assert_found(name, &files, "src/b.rs", "crate::a::mk().n");
    }
}

#[test]
fn every_clear_call_is_reported() {
    for (name, text, call) in [
        ("import", "use crate::a::mk;\nfn f() -> u32 { mk().n }", "mk().n"),
        ("super", "fn f() -> u32 { super::a::mk().n }", "super::a::mk().n"),
        ("arguments", "use crate::a::mk;\nfn f() -> u32 { mk(1, 2).n }", "mk(..).n"),
        ("a comment", "use crate::a::mk;\nfn f() -> u32 { mk(/* no */).n }", "mk().n"),
        ("a constant", "const N: u32 = crate::a::mk().n;", "crate::a::mk().n"),
        ("a method of the field", "fn f() { crate::a::mk().n.pow(2); }", "crate::a::mk().n"),
        ("inline module", "mod t {\n    use crate::a::mk;\n    fn f() { mk().n; }\n}", "mk().n"),
        ("another local", "use crate::a::mk;\nfn f(x: u32) { let y = x; mk().n; }", "mk().n"),
        ("in a test", "#[cfg(test)]\nfn f() { crate::a::mk().n; }", "crate::a::mk().n"),
    ] {
        assert_found(name, &used(text), "src/b.rs", call);
    }
    // The function and the struct in the file of the use.
    let tail = "\npub fn a() {}\n\npub fn b() {}\n\npub fn c() {}\n";
    let old = format!("{OLD}{MK}{tail}");
    let using = format!("{old}\npub fn f() -> u32 {{ mk().n }}\n");
    let files = [file("src/a.rs", &old, &format!("{NEW}{MK}{tail}"), &using)];
    assert_found("same file", &files, "src/a.rs", "mk().n");
}

#[test]
fn every_clear_function_is_reported() {
    for (name, mk) in [
        ("full path", "pub fn mk() -> crate::a::S { todo!() }\n"),
        ("inline", "#[inline]\npub fn mk() -> S { todo!() }\n"),
        ("must_use", "/// Doc.\n#[must_use]\npub fn mk() -> S { todo!() }\n"),
        ("unsafe", "pub unsafe fn mk() -> S { todo!() }\n"),
        ("const", "pub const fn mk() -> S { todo!() }\n"),
        ("a method", "pub fn mk() -> S { todo!() }\nimpl J { fn mk(&self) -> J { todo!() } }\n"),
        ("generic", "pub fn mk<T>(t: T) -> S { todo!() }\n"),
    ] {
        assert_found(name, &made_by(mk), "src/b.rs", "crate::a::mk().n");
    }
    // A function in another file than the struct, which imports it.
    let files = [
        changed(OLD, NEW),
        same("src/c.rs", "use crate::a::S;\npub fn mk() -> S { todo!() }\n"),
        new("src/b.rs", "fn f() -> u32 { crate::c::mk().n }"),
    ];
    assert_found("another file", &files, "src/b.rs", "crate::c::mk().n");
}

#[test]
fn a_file_with_both_kinds_of_use_is_reported_once_for_the_first() {
    let call = "fn f() -> u32 { crate::a::mk().n }\n";
    let local = "fn g(s: &crate::a::S) -> u32 { s.n }\n";
    let files = used(&format!("{call}{local}"));
    assert_found("the call first", &files, "src/b.rs", "crate::a::mk().n");
    let files = used(&format!("{local}{call}"));
    assert_found("the local first", &files, "src/b.rs", "s.n");
}

#[test]
fn arithmetic_on_a_wrapped_field_is_reported() {
    let wrapped = |text: &str| {
        let old = format!("{OLD}{MK}");
        let new_text = old.replace("n: u32", "n: Option<u32>");
        vec![changed(&old, &new_text), new("src/b.rs", text)]
    };
    assert_finding(
        "arithmetic",
        &wrapped("pub fn f() -> u32 { crate::a::mk().n + 1 }\n"),
        "src/b.rs",
        "changed the field `n` of `S` from `u32` to `Option<u32>`",
        "arithmetic with a number on it, `crate::a::mk().n` (line 1)",
    );
    no_finding(vec![("no arithmetic", wrapped("pub fn f() { g(crate::a::mk().n); }\n"))]);
}

// ---------------------------------------------------------------- Silent

#[test]
fn any_other_return_type_is_left_alone() {
    no_finding(vec![
        ("a reference", made_by("pub fn mk() -> &'static S { todo!() }\n")),
        ("a reference to a parameter", made_by("pub fn mk<T>(t: &T) -> &T { t }\n")),
        ("a parameter", made_by("pub fn mk<T>(t: T) -> T { t }\n")),
        ("a parameter with its name", made_by("pub fn mk<S>(s: S) -> S { s }\n")),
        ("impl", made_by("pub fn mk() -> impl Tr { todo!() }\n")),
        ("an alias", made_by("pub type Q = S;\npub fn mk() -> Q { todo!() }\n")),
        ("Box", made_by("pub fn mk() -> Box<S> { todo!() }\n")),
        ("Option", made_by("pub fn mk() -> Option<S> { todo!() }\n")),
        ("nothing", made_by("pub fn mk() { }\n")),
        ("async", made_by("pub async fn mk() -> S { todo!() }\n")),
        ("another struct", made_by("pub struct J { pub n: u32 }\npub fn mk() -> J { todo!() }\n")),
        ("a struct of another module", made_by("pub fn mk() -> crate::c::S { todo!() }\n")),
    ]);
}

#[test]
fn a_type_with_deref_is_left_alone() {
    let deref = "impl std::ops::Deref for S { type Target = J; fn deref(&self) -> &J { todo!() } }\n";
    let elsewhere = format!("use crate::a::S;\n{deref}");
    let derived = |s: &str| format!("#[derive(Deref)]\n{s}{MK}");
    no_finding(vec![
        ("same file", made_by(&format!("{MK}{deref}"))),
        ("another file", beside("src/c.rs", &elsewhere)),
        ("derived", vec![changed(&derived(OLD), &derived(NEW)), new("src/b.rs", USE)]),
        ("an item macro", beside("src/c.rs", "use crate::a::S;\nforward!(S);\n")),
    ]);
    let files = used(USE);
    for (name, text, want) in [
        ("nothing", "pub mod a;\npub mod b;\n", 1),
        ("Deref", elsewhere.as_str(), 0),
        ("an item macro", "use a::S;\nforward!(S);\n", 0),
    ] {
        let repo = Repo { files: &[("src/lib.rs", Some(text))], listed: true };
        for side in SIDES {
            let found = check_merge_in(&versions(&files, side), &repo);
            assert_eq!(found.len(), want, "{name} ({side:?}): {found:?}");
        }
    }
    let unlisted = Repo { files: &[], listed: false };
    assert_eq!(check_merge_in(&versions(&files, SIDES[0]), &unlisted), []);
}

#[test]
fn a_break_that_is_not_the_merges_is_left_alone() {
    let a = |s: &str| format!("{s}{MK}");
    let (old, new_text) = (a(OLD), a(NEW));
    let on_changing = |path| file(path, "", USE, "");
    no_finding(vec![
        ("one side", vec![changed(&old, &new_text), on_changing("src/b.rs")]),
        ("in base", vec![changed(&old, &new_text), same("src/b.rs", USE)]),
        ("both sides", vec![file("src/a.rs", &old, &new_text, &new_text), new("src/b.rs", USE)]),
        ("broken before", vec![same("src/a.rs", &new_text), new("src/b.rs", USE)]),
        ("the changing side has a use left", [used(USE), vec![on_changing("src/c.rs")]].concat()),
        ("an added field", vec![changed(&new_text, &old), new("src/b.rs", USE)]),
    ]);
}

#[test]
fn the_function_is_looked_up_in_each_version() {
    let j = "pub struct J { pub n: u32 }\n";
    let to_j = "pub fn mk() -> J { todo!() }\n";
    let old = format!("{OLD}{j}{MK}");
    // The changing side also makes `mk` return a struct that has the field.
    let files = vec![changed(&old, &format!("{NEW}{j}{to_j}")), new("src/b.rs", USE)];
    no_finding(vec![("another type in the merge", files)]);
}

#[test]
fn a_name_that_something_else_may_bind_is_left_alone() {
    let cases = [
        ("parameter", "fn f(mk: fn() -> J) { mk().n; }"),
        ("let", "fn f() { let mk = g(); mk().n; }"),
        ("a pattern", "fn f() { let (mk, _) = g(); mk().n; }"),
        ("closure", "fn f() { let mk = || J { n: 1 }; mk().n; }"),
        ("closure parameter", "fn f() { g(|mk| mk().n); }"),
        ("match", "fn f() { match g() { Some(mk) => mk().n, _ => 0 }; }"),
        ("inner function", "fn f() { fn mk() -> J { todo!() } mk().n; }"),
        ("inner constant", "fn f() { const mk: fn() -> J = g; mk().n; }"),
        ("extern", "extern \"C\" { fn mk() -> J; }\nfn f() { mk().n; }"),
        ("local import", "fn f() { use crate::c::mk; mk().n; }"),
        ("local glob", "fn f() { use crate::c::*; mk().n; }"),
        ("local macro", "fn f() { define!(); mk().n; }"),
        ("macro", "fn f() { let x = bind!(mk); mk().n; }"),
    ];
    let mut files: Vec<_> = cases
        .iter()
        .map(|(name, text)| (*name, used(&format!("use crate::a::mk;\n{text}"))))
        .collect();
    files.extend([
        ("a glob", used("use crate::a::*;\nfn f() { mk().n; }")),
        ("not imported", used("fn f() { mk().n; }")),
        ("another module", used("fn f() { crate::c::mk().n; }")),
        ("another crate", used("fn f() { other::mk().n; }")),
        ("a local import of the module", used("fn f() { use crate::c as a; a::mk().n; }")),
    ]);
    no_finding(files);
}

#[test]
fn an_unclear_function_is_left_alone() {
    let twice = format!("#[cfg(unix)]\n{MK}#[cfg(windows)]\n{MK}");
    no_finding(vec![
        ("cfg", made_by(&format!("#[cfg(unix)]\n{MK}"))),
        ("unknown attribute", made_by(&format!("#[remake]\n{MK}"))),
        ("defined twice", made_by(&twice)),
        ("defined in another file", beside("src/c.rs", "pub fn mk() -> u32 { 1 }\n")),
        ("in a function", made_by("pub fn o() { fn mk() -> S { todo!() } }\n")),
        ("a method", made_by("impl S { pub fn mk() -> S { todo!() } }\n")),
        ("in a macro", made_by("make! { pub fn mk() -> S { todo!() } }\n")),
    ]);
}

#[test]
fn any_other_use_is_left_alone() {
    let import = "use crate::a::{mk, S};\n";
    let method = "pub fn mk() -> S { todo!() }\nimpl S { pub fn n(&self) -> u32 { self.k } }\n";
    no_finding(vec![
        ("a method call", case(method, "fn f() { crate::a::mk().n(); }")),
        ("an associated function", used(&format!("{import}fn f() {{ S::mk().n; }}"))),
        ("a method's result", used(&format!("{import}fn f(x: J) {{ x.mk().n; }}"))),
        ("type arguments", used(&format!("{import}fn f() {{ mk::<u8>().n; }}"))),
        ("another field", used(&format!("{import}fn f(n: u32) {{ mk().k; }}"))),
        ("cfg on the function", used(&format!("#[cfg(unix)]\n{USE}"))),
        ("cfg on a statement", used("fn f() { #[cfg(unix)] g(crate::a::mk().n); }")),
        ("cfg on the file", used(&format!("#![cfg(unix)]\n{USE}"))),
    ]);
}
