//! `let x: u32 = crate::a::f()` and `k.f() + 1` that one side adds after the
//! other made the Rust function or method return a `Result` or `Option` (bead
//! yonk-1lp83.311).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// return type, on the side that adds the call, and merged.
#[derive(Clone)]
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
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(changing, calling);
    assert_eq!(merged, merge(calling, changing), "{path}");
    File {
        path,
        base: base.into(),
        changing: changing.into(),
        calling: calling.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn versions(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.changing, &f.calling),
        MergeSide::Theirs => (&f.calling, &f.changing),
    }
}

/// Every finding, of any kind, when `side` changes the return type.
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

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.changing, &f.calling, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

const LIB: &str = "src/a.rs";
const USER: &str = "src/u.rs";
const MODULES: &str = "pub mod a;\npub mod u;\n";
const RESULT: &str = "Result<u32, ()>";
const OPTION: &str = "Option<u32>";

/// `src/u.rs`, where the calling side adds `text` below `z`.
fn user(text: &str) -> File {
    let base = "pub fn z() {}\n";
    file(USER, base, base, &format!("{base}{text}\n"))
}

/// `f` with the return type `returns`; none if that is empty.
fn function(returns: &str) -> String {
    let arrow = if returns.is_empty() { "" } else { " -> " };
    format!("pub fn f(){arrow}{returns} {{ todo() }}\n")
}

/// `src/a.rs`, where `f` returned `old` and one side makes it return `new`.
fn changed(old: &str, new: &str) -> File {
    file(LIB, &function(old), &function(new), &function(old))
}

/// `f` made to return a `Result`, and `text` added to `src/u.rs`.
fn wrapped(text: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODULES), changed("u32", RESULT), user(text)]
}

/// `K` with the method `f(this)`, which returns `returns`.
fn method(this: &str, returns: &str) -> String {
    format!("pub struct K;\nimpl K {{ pub fn f({this}) -> {returns} {{ todo() }} }}\n")
}

/// `src/a.rs`, where one side makes the text `u32` of `text` an `Option<u32>`.
fn lib(text: &str) -> File {
    file(LIB, text, &text.replace("u32", OPTION), text)
}

/// `K::f(this)` made to return an `Option`, and `text` added to `src/u.rs`.
fn on_method(this: &str, text: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODULES), lib(&method(this, "u32")), user(text)]
}

/// Exactly one finding, of `label` on `line` of `path`, in both side orders.
fn assert_found(name: &str, files: &[File], at: (&str, usize), label: &str, old: &str, new: &str) {
    assert_parses(name, files);
    let (path, line) = at;
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::ArityMismatch,
            symbol: "f".into(),
            side: Some(side),
            message: format!(
                "{s} made `{label}` return `{new}`, but {o} added a call that uses its result as \
                 `{old}` (line {line})"
            ),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_method(name: &str, this: &str, text: &str, line: usize) {
    let files = on_method(this, text);
    assert_found(name, &files, (USER, line), "K::f", "u32", OPTION);
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

/// The bead's cases, as written there.
#[test]
fn the_beads_cases_are_reported() {
    let base = "pub fn f() -> u32 { 1 }\n";
    let files = [
        same("src/lib.rs", MODULES),
        file(LIB, base, "pub fn f() -> Result<u32, ()> { Ok(1) }\n", base),
        user("pub fn g() -> u32 { let x: u32 = crate::a::f(); x }"),
    ];
    assert_found("rs-readwrite", &files, (USER, 2), "f", "u32", RESULT);

    let base = "pub struct K;\nimpl K { pub fn f(&self) -> u32 { 1 } }\n";
    let side = "pub struct K;\nimpl K { pub fn f(&self) -> Option<u32> { Some(1) } }\n";
    let files = [
        same("src/lib.rs", MODULES),
        file(LIB, base, side, base),
        user("pub fn g(k: &crate::a::K) -> u32 { k.f() + 1 }"),
    ];
    assert_found("rs-results-method", &files, (USER, 2), "K::f", "u32", OPTION);
}

#[test]
fn a_let_with_the_old_type_is_reported() {
    for (name, text, line) in [
        ("module import", "use crate::a;\nfn g() { let x: u32 = a::f(); }", 3),
        ("super path", "fn g() { let x: u32 = super::a::f(); }", 2),
        ("parentheses", "fn g() { let x: u32 = (crate::a::f()); }", 2),
        ("mut", "fn g() { let mut x: u32 = crate::a::f(); }", 2),
        ("on a later line", "fn g() {\n    let x: u32 =\n        crate::a::f();\n}", 4),
        ("first of two", "fn g() {\n    let x: u32 = crate::a::f();\n    crate::a::f() + 1;\n}", 3),
    ] {
        assert_found(name, &wrapped(text), (USER, line), "f", "u32", RESULT);
    }
    for old in ["u32", "bool", "char", "f64", "String", "()", ""] {
        let ty = if old.is_empty() { "()" } else { old };
        let text = format!("fn g() {{ let x: {ty} = crate::a::f(); }}");
        for new in [RESULT, OPTION, "std::result::Result<u32, String>"] {
            let name = format!("{old} to {new}");
            let files = [changed(old, new), user(&text)];
            assert_found(&name, &files, (USER, 2), "f", ty, new);
        }
    }
}

#[test]
fn a_method_on_a_typed_receiver_is_reported() {
    for (name, this, text, line) in [
        ("imported type", "&self", "use crate::a::K;\nfn g(k: &K) { k.f() + 1; }", 3),
        ("imported module", "&self", "use crate::a;\nfn g(k: &a::K) { k.f() + 1; }", 3),
        ("imported as", "&self", "use crate::a::K as L;\nfn g(k: &L) { k.f() + 1; }", 3),
        ("&mut self", "&mut self", "fn g(k: &mut crate::a::K) { k.f() + 1; }", 2),
        ("self", "self", "fn g(k: crate::a::K) { k.f() + 1; }", 2),
        ("lifetime", "&self", "fn g<'a>(k: &'a crate::a::K) { k.f() + 1; }", 2),
        (
            "typed let",
            "&self",
            "fn g() {\n    let k: &crate::a::K = h();\n    k.f() + 1;\n}",
            4,
        ),
        ("let of the result", "&self", "fn g(k: &crate::a::K) { let x: u32 = k.f(); }", 2),
        ("last expression", "&self", "fn g(k: &crate::a::K) -> u32 { k.f() }", 2),
        ("return", "&self", "fn g(k: &crate::a::K) -> u32 { return k.f(); }", 2),
        ("literal first", "&self", "fn g(k: &crate::a::K) { 1 + k.f(); }", 2),
        ("negated", "&self", "fn g(k: &crate::a::K) { -k.f(); }", 2),
        ("in a closure", "&self", "fn g(k: &crate::a::K) { h(|| k.f() + 1); }", 2),
    ] {
        assert_method(name, this, text, line);
    }
}

#[test]
fn a_method_used_in_its_own_file_is_reported() {
    let text = |returns, more: &str| {
        format!("{}\nfn pad() {{}}\n\nfn end() {{}}\n{more}", method("&self", returns))
    };
    let base = text("u32", "");
    let calling = text("u32", "\nfn g(k: &K) { k.f() + 1; }\n");
    let f = file(LIB, &base, &text(OPTION, ""), &calling);
    assert_found("same file", &[f], (LIB, 8), "K::f", "u32", OPTION);
}

#[test]
fn a_harmless_attribute_on_the_type_is_fine() {
    let text = method("&self", "u32").replace("pub struct", "#[derive(Debug, Clone)]\npub struct");
    let files = [lib(&text), user("fn g(k: &crate::a::K) { k.f() + 1; }")];
    assert_found("derive", &files, (USER, 2), "K::f", "u32", OPTION);
}

#[test]
fn a_let_that_may_fit_is_left_out() {
    no_finding(vec![
        ("no type", wrapped("fn g() { let x = crate::a::f(); }")),
        ("inferred", wrapped("fn g() { let x: _ = crate::a::f(); }")),
        ("the new type", wrapped("fn g() { let x: Result<u32, ()> = crate::a::f(); }")),
        (
            "alias of the new type",
            wrapped("type R = Result<u32, ()>;\nfn g() { let x: R = crate::a::f(); }"),
        ),
        (
            "alias of the old type",
            wrapped("type N = u32;\nfn g() { let x: N = crate::a::f(); }"),
        ),
        (
            "own u32",
            wrapped("type u32 = Result<u8, ()>;\nfn g() { let x: u32 = crate::a::f(); }"),
        ),
        (
            "imported u32",
            wrapped("use crate::t::u32;\nfn g() { let x: u32 = crate::a::f(); }"),
        ),
        (
            "glob import",
            wrapped("use crate::t::*;\nfn g() { let x: u32 = crate::a::f(); }"),
        ),
        ("cfg", wrapped("#[cfg(unix)]\nfn g() { let x: u32 = crate::a::f(); }")),
        ("cfg on the let", wrapped("fn g() {\n    #[cfg(unix)]\n    let x: u32 = crate::a::f();\n}")),
        ("used first", wrapped("fn g() { let x: u32 = crate::a::f().unwrap_or(1); }")),
        ("in a block", wrapped("fn g() { let x: u32 = { h(crate::a::f()) }; }")),
        // Known misses.
        ("bare", wrapped("use crate::a::f;\nfn g() { let x: u32 = f(); }")),
        ("another plain type", wrapped("fn g() { let x: u64 = crate::a::f(); }")),
    ]);
}

#[test]
fn an_unclear_receiver_is_left_out() {
    let by_ref = |text: &str| on_method("&self", text);
    no_finding(vec![
        ("untyped let", by_ref("fn g() { let k = crate::a::K; k.f() + 1; }")),
        ("closure parameter", by_ref("fn g() { h(|k: &crate::a::K| k.f() + 1); }")),
        ("untyped closure parameter", by_ref("fn g() { h(|k| k.f() + 1); }")),
        ("bound twice", by_ref("fn g(k: &crate::a::K) { let k = h(k); k.f() + 1; }")),
        ("used in a macro", by_ref("fn g(k: &crate::a::K) { m!(k); k.f() + 1; }")),
        ("type parameter", by_ref("use crate::a::K;\nfn g<K: T>(k: &K) { k.f() + 1; }")),
        ("own K", by_ref("struct K;\nfn g(k: &K) { k.f() + 1; }")),
        ("another module's K", by_ref("fn g(k: &crate::b::K) { k.f() + 1; }")),
        ("not imported", by_ref("fn g(k: &K) { k.f() + 1; }")),
        ("glob import", by_ref("use crate::a::*;\nfn g(k: &K) { k.f() + 1; }")),
        ("import in a function", by_ref("fn g() { use crate::a::K; let k: &K = h(); k.f() + 1; }")),
        ("a trait object", by_ref("fn g(k: &dyn T) { k.f() + 1; }")),
        ("a field", by_ref("fn g(s: &S) { s.k.f() + 1; }")),
        ("K::f(k)", by_ref("fn g(k: &crate::a::K) { crate::a::K::f(k) + 1; }")),
        ("value for &self", by_ref("fn g(k: crate::a::K) { k.f() + 1; }")),
        ("&mut for &self", by_ref("fn g(k: &mut crate::a::K) { k.f() + 1; }")),
        ("two references", by_ref("fn g(k: &&crate::a::K) { k.f() + 1; }")),
        ("& for self", on_method("self", "fn g(k: &crate::a::K) { k.f() + 1; }")),
        ("cfg", by_ref("#[cfg(unix)]\nfn g(k: &crate::a::K) { k.f() + 1; }")),
        ("in a macro", by_ref("fn g(k: &crate::a::K) { println!(\"{}\", k.f() + 1); }")),
    ]);
}

#[test]
fn an_unclear_method_is_left_out() {
    let call = "fn g(k: &crate::a::K) { k.f() + 1; }";
    let of = |text: &str| vec![lib(text), user(call)];
    let plain = method("&self", "u32");
    let with = |more: &str| {
        let mut files = on_method("&self", call);
        files.push(same("src/t.rs", more));
        files
    };
    let changes = |base: &str, side: &str| vec![file(LIB, base, side, base), user(call)];
    no_finding(vec![
        (
            "generic type",
            of("pub struct K<T>(T);\nimpl<T> K<T> { pub fn f(&self) -> u32 { 1 } }\n"),
        ),
        (
            "impl of one instance",
            of("pub struct K<T>(T);\nimpl K<u8> { pub fn f(&self) -> u32 { 1 } }\n"),
        ),
        ("type alias", of(&plain.replace("struct K;", "type K = L;"))),
        ("cfg on the impl", of(&plain.replace("impl", "#[cfg(unix)]\nimpl"))),
        ("cfg on the type", of(&plain.replace("pub struct", "#[cfg(unix)]\npub struct"))),
        ("macro on the type", of(&plain.replace("pub struct", "#[wrap::it]\npub struct"))),
        ("async fn", of(&plain.replace("pub fn", "pub async fn"))),
        ("typed self", of(&method("self: &Self", "u32"))),
        ("no self", of(&method("k: &K", "u32"))),
        (
            "trait impl only",
            of("pub struct K;\nimpl T for K { fn f(&self) -> u32 { 1 } }\n"),
        ),
        ("a trait has it", with("pub trait T { fn f(&self) -> u32; }\n")),
        (
            "a trait in a file under cfg has it",
            with("#![cfg(unix)]\npub trait T { fn f(&self) -> u32; }\n"),
        ),
        ("a trait's impl has it", with("impl crate::T for u8 { fn f(&self) -> u32 { 1 } }\n")),
        (
            "Deref",
            with("impl std::ops::Deref for crate::a::K { type Target = L; }\n"),
        ),
        (
            "two impls",
            of(&format!("{plain}#[cfg(unix)]\nimpl K {{ pub fn f(&self) -> u32 {{ 2 }} }}\n")),
        ),
        ("self changed too", changes(&plain, &method("self", OPTION))),
        ("own type", changes(&method("&self", "M"), &method("&self", OPTION))),
        (
            "an alias of the new type",
            changes(&plain, &method("&self", "R")),
        ),
    ]);
    // A method that no longer returns an `Option` is not followed.
    let wrapped = method("&self", OPTION);
    let files = vec![
        file(LIB, &wrapped, &plain, &wrapped),
        user("fn g(k: &crate::a::K) { k.f().unwrap(); }"),
    ];
    no_finding(vec![("unwrapped", files)]);
}

/// Rust skips a method the caller can't see and takes a trait's. The trait's
/// file did not change, so it is not part of the merge.
#[test]
fn a_method_that_may_be_hidden_from_the_call_is_left_out() {
    let text = |vis: &str, returns: &str| {
        format!(
            "pub struct K;\nimpl K {{ {vis} fn f(&self) -> {returns} {{ todo() }} \
             pub fn h(&self) {{ let _ = self.f(); }} }}\n"
        )
    };
    let calls = [
        "pub fn g(k: &crate::a::K) -> u32 { use crate::t::T; k.f() + 1 }",
        "use crate::t::T;\npub fn g(k: &crate::a::K) { let x: u32 = k.f(); }",
    ];
    for call in calls {
        for vis in ["", "pub(self)", "pub(super)", "pub(crate)", "pub(in crate::a)"] {
            no_finding(vec![(vis, vec![lib(&text(vis, "u32")), user(call)])]);
        }
        // It must be `pub` in every version, not only in some.
        for (old, new) in [("", "pub"), ("pub", "")] {
            let base = text(old, "u32");
            let f = file(LIB, &base, &text(new, OPTION), &base);
            no_finding(vec![("visibility changed too", vec![f, user(call)])]);
        }
    }
    // The same call of a `pub` method is reported.
    let files = [lib(&text("pub", "u32")), user(calls[0])];
    assert_found("pub", &files, (USER, 2), "K::f", "u32", OPTION);
}

/// `M` may be added to an `Option` too.
#[test]
fn an_operator_of_the_projects_own_type_is_left_out() {
    let own = "pub struct M;\n\
               impl std::ops::Add<u32> for M { type Output = M; }\n\
               impl std::ops::Add<Option<u32>> for M { type Output = M; }\n\
               impl std::ops::Add<M> for u32 { type Output = M; }\n\
               impl std::ops::Add<M> for Option<u32> { type Output = M; }\n\
               impl std::ops::Add<M> for Result<u32, ()> { type Output = M; }\n";
    let mut cases = Vec::new();
    for body in ["m + k.f();", "k.f() + m;", "k.f() == m;"] {
        let text = format!("use crate::m::M;\nfn g(k: &crate::a::K, m: M) {{ {body} }}");
        let mut files = on_method("&self", &text);
        files.push(same("src/m.rs", own));
        cases.push((body, files));
    }
    for body in ["m + crate::a::f();", "crate::a::f() + m;"] {
        let mut files = wrapped(&format!("use crate::m::M;\nfn g(m: M) {{ {body} }}"));
        files.push(same("src/m.rs", own));
        cases.push((body, files));
    }
    no_finding(cases);
}

#[test]
fn a_use_that_was_already_broken_is_left_out() {
    let on_a_let = "fn g() { let x: u32 = crate::a::f(); }\n";
    let on_a_method = "fn g(k: &crate::a::K) { k.f() + 1; }\n";
    for (made, call) in [
        (changed("u32", RESULT), on_a_let),
        (lib(&method("&self", "u32")), on_a_method),
    ] {
        let twice = format!("{call}{}", call.replace("fn g", "fn h"));
        let with = |f: File| vec![made.clone(), f];
        let elsewhere = vec![made.clone(), user(call), same("src/c.rs", call)];
        no_finding(vec![
            ("the changing side adds it", with(file(USER, "", call, ""))),
            ("in base, left alone", with(same(USER, call))),
            ("in base, one more", with(file(USER, call, call, &twice))),
            ("broken elsewhere", elsewhere),
        ]);
    }
    // The changing side has a `let` that is not reported itself.
    for other in [
        "use crate::a::f;\nfn h() { let x: u32 = f(); }\n",
        "fn h() { let x: u64 = crate::a::f(); }\n",
    ] {
        let mut files = wrapped(on_a_let);
        files.push(same("src/c.rs", other));
        no_finding(vec![(other, files)]);
    }
    no_finding(vec![(
        "never the old type",
        wrapped("fn g() { let x: u64 = crate::a::f(); }"),
    )]);
}
