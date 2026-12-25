//! A Rust struct whose field one side renames or removes, and a use `k.n` of
//! that field that the other side adds (bead yonk-1lp83.213).
//!
//! The silent cases use a struct on one line: with a line for each field,
//! check 1 (`broken_references`) reports a field by its name alone.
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

const LIB: &str = "pub mod a;\npub mod b;\n";
const OLD: &str = "pub struct K { pub n: i32, pub m: i32 }\n";
const NEW: &str = "pub struct K { pub m: i32 }\n";
const RENAMED: &str = "pub struct K { pub renamed: i32, pub m: i32 }\n";
const EMPTY: &str = "use crate::a::K;\npub fn z(_k: &K) {}\n";
const USE: &str = "use crate::a::K;\npub fn z(_k: &K) {}\npub fn u(k: &K) -> i32 { k.n + 1 }\n";

/// The bead's struct, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![changed(OLD, NEW), new("src/b.rs", text)]
}

/// [`used`], after an import of `K`.
fn imported(text: &str) -> Vec<File> {
    used(&format!("use crate::a::K;\n\n{text}"))
}

/// The bead's use, with `src/a.rs` around the struct changed by `edit`.
fn with_struct(edit: impl Fn(&str) -> String) -> Vec<File> {
    vec![changed(&edit(OLD), &edit(NEW)), new("src/b.rs", USE)]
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

/// Exactly one finding, for `n` of `K` in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, used: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = names(side);
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: "n".into(),
            side: Some(side),
            message: format!(
                "{s} renamed or removed the field `n` of `K`, but {o} added a use of it, `{used}`"
            ),
        };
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

/// [`no_finding`] for texts of a new `src/b.rs` after an import of `K`.
fn silent_uses(cases: &[(&'static str, &str)]) {
    no_finding(cases.iter().map(|(name, text)| (*name, imported(text))).collect());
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
    let files = [
        same("Cargo.toml", "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        same("src/lib.rs", LIB),
        changed(OLD, NEW),
        file("src/b.rs", EMPTY, EMPTY, USE),
    ];
    // The manifest has no Rust to parse.
    assert_found("removed", &files[1..], "src/b.rs", "k.n");
    for side in SIDES {
        assert_eq!(findings(&files, side).len(), 1, "{side:?}");
    }
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs renamed or removed the field `n` of `K`, but ours added a use of it, `k.n`"
    );
    let files = [changed(OLD, RENAMED), file("src/b.rs", EMPTY, EMPTY, USE)];
    assert_found("renamed", &files, "src/b.rs", "k.n");
}

#[test]
fn every_clear_value_is_reported() {
    for (name, text, used) in [
        ("by value", "fn u(k: K) -> i32 { k.n }", "k.n"),
        ("by &mut", "fn u(k: &mut K) { k.n = 1; }", "k.n"),
        ("with a lifetime", "fn u<'a>(k: &'a K) -> &'a i32 { &k.n }", "k.n"),
        ("mut", "fn u(mut k: K) { k.n += 1; }", "k.n"),
        ("let", "fn u(x: X) { let k: K = x.into(); f(k.n); }", "k.n"),
        ("let by reference", "fn u(x: X) { let k: &K = x.get(); f(k.n); }", "k.n"),
        ("closure", "fn u(k: &K) { f(|| k.n); }", "k.n"),
        ("another local", "fn u(k: &K, j: i32) { let i = j; f(i, k.n); }", "k.n"),
        ("a harmless macro", "fn u(k: &K) { println!(\"{}\", k.m); f(k.n); }", "k.n"),
        ("a function in the field", "fn u(k: &K) { (k.n)(); }", "k.n"),
        ("a method of the field", "fn u(k: &K) { k.n.abs(); }", "k.n"),
        ("raw", "fn u(k: &K) { k.r#n; }", "k.n"),
        ("in a test", "#[cfg(test)]\nfn u(k: &K) { k.n; }", "k.n"),
        ("the same name elsewhere", "fn u(k: &K) { k.n; }\nfn v(k: X) { let k = 1; }", "k.n"),
        ("inherent impl", "impl K {\n    fn u(&self) -> i32 { self.n }\n}", "self.n"),
        ("trait impl", "impl T for K {\n    fn u(self) { f(|| self.n); }\n}", "self.n"),
        ("impl for a reference", "impl T for &K {\n    fn u(self) { self.n; }\n}", "self.n"),
    ] {
        assert_found(name, &imported(text), "src/b.rs", used);
    }
}

#[test]
fn every_clear_path_is_reported() {
    for (name, text) in [
        ("full path", "fn u(k: &crate::a::K) { k.n; }"),
        ("super", "fn u(k: &super::a::K) { k.n; }"),
        ("as", "use crate::a::K as Q;\nfn u(k: &Q) { k.n; }"),
        ("a list", "use crate::a::{J, K};\nfn u(k: &K) { k.n; }"),
        ("inline module", "mod t {\n    use crate::a::K;\n    fn u(k: &K) { k.n; }\n}"),
    ] {
        assert_found(name, &used(text), "src/b.rs", "k.n");
    }
    // The struct in an inline module, and in the file of the use.
    let module = |s: &str| format!("pub mod i {{\n    {s}}}\n");
    let text = "fn u(k: &crate::a::i::K) { k.n; }";
    let files = [changed(&module(OLD), &module(NEW)), new("src/b.rs", text)];
    assert_found("struct in a module", &files, "src/b.rs", "k.n");
    let tail = "\npub fn a() {}\n\npub fn b() {}\n\npub fn c() {}\n";
    let old = format!("{OLD}{tail}");
    let using = format!("{old}\npub fn u(k: &K) -> i32 {{ k.n }}\n");
    let files = [file("src/a.rs", &old, &format!("{NEW}{tail}"), &using)];
    assert_found("same file", &files, "src/a.rs", "k.n");
}

#[test]
fn a_struct_with_a_line_for_each_field_is_reported_once() {
    let old = "pub struct K {\n    pub n: i32,\n    pub m: i32,\n}\n";
    let new_text = "pub struct K {\n    pub m: i32,\n}\n";
    // Check 1 reports a name that nothing else has.
    let files = [changed(old, new_text), new("src/b.rs", USE)];
    for side in SIDES {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("n", Some(side)));
    }
    let other = "\npub struct J {\n    pub n: i32,\n    pub o: i32,\n}\n";
    let files = [
        changed(&format!("{old}{other}"), &format!("{new_text}{other}")),
        new("src/b.rs", USE),
    ];
    assert_found("another struct has it", &files, "src/b.rs", "k.n");
}

// ---------------------------------------------------------------- Silent

#[test]
fn a_method_call_is_no_use() {
    let method = |s: &str| format!("{s}\nimpl K {{\n    pub fn n(&self) -> i32 {{ self.m }}\n}}\n");
    let call = |text: &str| {
        vec![
            changed(&method(OLD), &method(NEW)),
            new("src/b.rs", &format!("use crate::a::K;\n{text}")),
        ]
    };
    no_finding(vec![
        ("method", call("fn u(k: &K) { k.n(); }")),
        ("generic method", call("fn u(k: &K) { k.n::<u8>(); }")),
    ]);
}

#[test]
fn a_type_with_deref_is_left_alone() {
    let deref = "impl std::ops::Deref for K {\n    type Target = J;\n    fn deref(&self) -> &J { todo!() }\n}\n";
    let elsewhere = format!("use crate::a::K;\n{deref}");
    let with = |f: File| [with_struct(str::to_string), vec![f]].concat();
    no_finding(vec![
        ("same file", with_struct(|s| format!("{s}\n{deref}"))),
        ("another file", with(same("src/c.rs", &elsewhere))),
        ("derived", with_struct(|s| format!("#[derive(Deref)]\n{s}"))),
        ("an item macro", with(same("src/c.rs", "use crate::a::K;\nforward!(K);\n"))),
        ("an item macro in a module", with(same("src/c.rs", "mod x {\n    forward! { K }\n}\n"))),
        ("a macro in a function", with(same("src/c.rs", "const _: () = {\n    forward!(K);\n};\n"))),
        ("a macro's body", with(same("src/c.rs", "macro_rules! e { () => { forward!(K); } }\n"))),
        (
            "a macro on another name",
            with(same("src/c.rs", "use crate::a::K as Q;\nforward!(Q);\n")),
        ),
    ]);

    let files = with_struct(str::to_string);
    let check = |repo: &[(&str, Option<&str>)], listed| {
        let repo = Repo { files: repo, listed };
        SIDES.map(|side| check_merge_in(&versions(&files, side), &repo).len())
    };
    for (name, text, want) in [
        ("nothing", LIB, 1),
        ("Deref of K", elsewhere.as_str(), 0),
        ("Deref of J", "impl Deref for J {}\n", 1),
        ("a moved module", "#[path = \"x.rs\"]\nmod a;\n", 0),
        ("an item macro", "use a::K;\nforward!(K);\n", 0),
        ("an item macro in a module", "mod x {\n    forward! { K }\n}\n", 0),
        ("a macro in a constant", "const _: () = {\n    forward!(a::K);\n};\n", 0),
        ("a macro's body", "macro_rules! e { () => { forward!(a::K); } }\ne!();\n", 0),
        ("a macro on an import's name", "use a::K as Q;\nforward!(Q);\n", 0),
        ("a macro on an alias", "type Q = a::K;\nforward!(Q);\n", 0),
        ("a macro in a broken file", "use a::K;\nforward!(K;\n", 0),
        ("a macro on another type", "use a::K;\nforward!(J);\nfn f(_: K) {}\n", 1),
        ("a macro in an expression", "fn f(k: a::K) { println!(\"K\"); let v = vec![K]; }\n", 1),
    ] {
        assert_eq!(check(&[("src/lib.rs", Some(text))], true), [want; 2], "{name}");
    }
    // The macro is in one unchanged file, and the call in another.
    let rules = "macro_rules! forward { ($t:ident) => { impl std::ops::Deref for $t { \
                 type Target = crate::J; fn deref(&self) -> &crate::J { &self.j } } } }\n";
    let lib = "#[macro_use]\nmod mac;\npub mod a;\npub mod b;\npub struct J { pub n: i32 }\n\
               use a::K;\nforward!(K);\n";
    let repo = [("src/mac.rs", Some(rules)), ("src/lib.rs", Some(lib))];
    assert_eq!(check(&repo, true), [0; 2], "a macro from another file");
    assert_eq!(check(&repo[..1], true), [1; 2], "a macro without a call");
    assert_eq!(check(&[], true), [1; 2], "no other file");
    assert_eq!(check(&[("src/x.txt", None)], true), [1; 2], "not Rust");
    assert_eq!(check(&[("src/lib.rs", None)], true), [0; 2], "unreadable");
    assert_eq!(check(&[], false), [0; 2], "not listed");
}

#[test]
fn a_generic_parameter_is_another_type() {
    no_finding(vec![
        ("of the function", used("fn u<K: T>(k: &K) { k.n; }")),
        ("next to an import", imported("fn u<K: T>(k: &K) { k.n; }")),
        ("of the impl", used("impl<K> T for K {\n    fn u(&self) { self.n; }\n}")),
    ]);
}

#[test]
fn a_field_or_struct_under_cfg_is_left_alone() {
    let cfg = "#[cfg(unix)]";
    no_finding(vec![
        ("the field", with_struct(|s| s.replace("pub n", "#[cfg(unix)] pub n"))),
        ("another field", with_struct(|s| s.replace("pub m", "#[cfg(unix)] pub m"))),
        ("the struct", with_struct(|s| format!("{cfg}\n{s}"))),
        ("the file", with_struct(|s| format!("#![cfg(unix)]\n{s}"))),
        ("an unknown attribute", with_struct(|s| format!("#[remake]\n{s}"))),
        (
            "the module",
            vec![
                changed(
                    &format!("{cfg}\npub mod i {{\n    {OLD}}}\n"),
                    &format!("{cfg}\npub mod i {{\n    {NEW}}}\n"),
                ),
                new("src/b.rs", "fn u(k: &crate::a::i::K) { k.n; }"),
            ],
        ),
    ]);
}

#[test]
fn a_struct_declared_twice_is_left_alone() {
    let twin = |text: &str| [with_struct(str::to_string), vec![same("src/c.rs", text)]].concat();
    no_finding(vec![
        ("another file", twin("pub struct K { pub n: i32 }\n")),
        ("an enum", twin("pub enum K { A }\n")),
        ("in a function", twin("fn f() {\n    struct K { n: i32 }\n}\n")),
        ("under cfg", with_struct(|s| format!("#[cfg(unix)]\n{s}#[cfg(windows)]\n{OLD}"))),
    ]);
}

#[test]
fn a_shadowed_name_is_left_alone() {
    silent_uses(&[
        ("let", "fn u(k: &K) { let k = f(); k.n; }"),
        ("typed let", "fn u(k: &K) { let k: J = f(); k.n; }"),
        ("a pattern", "fn u(k: &K) { let (k, _) = f(); k.n; }"),
        ("closure", "fn u(k: &K) { f(|k| k.n); }"),
        ("typed closure", "fn u(k: &K) { f(|k: J| k.n); }"),
        ("match", "fn u(k: &K) { match f() { Some(k) => k.n, _ => 0 }; }"),
        ("binding", "fn u(k: &K) { match f() { k @ 1 => k.n, _ => 0 }; }"),
        ("field pattern", "fn u(k: &K) { match f() { J { k } => k.n }; }"),
        ("if let", "fn u(k: &K) { if let Some(k) = f() { k.n; } }"),
        ("while let", "fn u(k: &K) { while let Some(k) = f() { k.n; } }"),
        ("for", "fn u(k: &K) { for k in f() { k.n; } }"),
        ("const", "fn u(k: &K) { const k: J = J { n: 1 }; k.n; }"),
        ("macro", "fn u(k: &K) { bind!(k); k.n; }"),
        ("macro pattern", "fn u(k: &K) { let any!() = f(); k.n; }"),
        ("inner function", "fn u(k: &K) { fn v(k: &J) { k.n; } }"),
        ("a let that ended", "fn u() { { let k: K = f(); } k.n; }"),
        ("a later let", "fn u() { k.n; let k: K = f(); }"),
    ]);
}

#[test]
fn an_unclear_type_is_left_alone() {
    silent_uses(&[
        ("Box", "fn u(k: Box<K>) { k.n; }"),
        ("two references", "fn u(k: &&K) { k.n; }"),
        ("impl", "fn u(k: impl K) { k.n; }"),
        ("inferred", "fn u() { let k = K::new(); k.n; }"),
        ("typed self", "impl K {\n    fn u(self: Rc<Self>) { self.n; }\n}"),
        ("a trait", "trait T {\n    fn u(&self) { self.n; }\n}"),
        ("a chain", "fn u(k: &J) { k.k.n; }"),
        ("a local import", "fn u() { use crate::c::K; let k: K = f(); k.n; }"),
        ("a local glob", "fn u() { use crate::c::*; let k: K = f(); k.n; }"),
        ("a local macro", "fn u() { define!(); let k: K = f(); k.n; }"),
        ("another struct", "fn u(k: &J, j: &K) { k.n; }"),
    ]);
    no_finding(vec![
        ("a glob", used("use crate::a::*;\nfn u(k: &K) { k.n; }")),
        ("another crate", used("use other::K;\nfn u(k: &K) { k.n; }")),
        ("another module", used("use crate::c::K;\nfn u(k: &K) { k.n; }")),
        ("not imported", used("fn u(k: &K) { k.n; }")),
        (
            "#[path]",
            [with_struct(str::to_string), vec![same("src/lib.rs", "#[path = \"c.rs\"]\nmod a;\n")]].concat(),
        ),
        (
            "include!",
            [with_struct(str::to_string), vec![same("src/lib.rs", "include!(\"c.rs\");\n")]].concat(),
        ),
        ("a tuple struct", with_struct(|s| s.replace("pub struct K { pub m: i32 }", "pub struct K(i32);"))),
    ]);
}

#[test]
fn a_use_under_cfg_is_left_alone() {
    silent_uses(&[
        ("function", "#[cfg(unix)]\nfn u(k: &K) { k.n; }"),
        ("cfg_attr", "#[cfg_attr(unix, x)]\nfn u(k: &K) { k.n; }"),
        ("module", "#[cfg(unix)]\nmod t {\n    use crate::a::K;\n    fn u(k: &K) { k.n; }\n}"),
        ("inner", "mod t {\n    #![cfg(unix)]\n    use crate::a::K;\n    fn u(k: &K) { k.n; }\n}"),
        ("statement", "fn u(k: &K) { #[cfg(unix)] f(k.n); }"),
        ("match arm", "fn u(k: &K) { match f() { #[cfg(unix)] 1 => k.n, _ => 0 }; }"),
        ("literal", "fn u(k: &K) { J { #[cfg(unix)] a: k.n }; }"),
        ("parameter", "fn u(#[cfg(unix)] k: &K) { k.n; }"),
        ("cfg(all(test, ..))", "#[cfg(all(test, unix))]\nfn u(k: &K) { k.n; }"),
    ]);
}

#[test]
fn a_break_that_is_not_the_merges_is_left_alone() {
    let on_changing = |path, text: &str| file(path, "", text, "");
    no_finding(vec![
        ("one side", vec![changed(OLD, NEW), on_changing("src/b.rs", USE)]),
        ("in base", vec![changed(OLD, NEW), same("src/b.rs", USE)]),
        ("broken before", vec![same("src/a.rs", NEW), new("src/b.rs", USE)]),
        (
            "the changing side has a use left",
            [with_struct(str::to_string), vec![on_changing("src/c.rs", USE)]].concat(),
        ),
        ("both sides", vec![file("src/a.rs", OLD, NEW, NEW), new("src/b.rs", USE)]),
        ("a type", vec![changed(OLD, &OLD.replace("n: i32", "n: u8")), new("src/b.rs", USE)]),
        ("an added field", vec![changed(NEW, OLD), new("src/b.rs", USE)]),
    ]);
}
