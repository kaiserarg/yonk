//! A Rust function or method one side makes `async`, and a call of it through
//! an imported module or on a typed receiver that the other side adds without
//! `.await` (bead yonk-1lp83.119).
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
const USER: &str = "src/b.rs";
const MODS: &str = "pub mod a;\npub mod b;\n";
const BASE_USER: &str = "pub fn z() {}\n";
const SYNC: &str = "pub fn load() -> i32 {\n    1\n}\n";
const METHOD: &str = "pub struct K;

impl K {
    pub fn load(&self) -> i32 {
        1
    }
}
";
const PATH_CALL: &str = "use crate::a;

pub fn z() -> i32 {
    a::load() + 1
}
";
const METHOD_CALL: &str = "use crate::a::K;

pub fn z(k: &K) -> i32 {
    let n: i32 = k.load();
    n
}
";

fn versions(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.marking, &f.calling),
        MergeSide::Theirs => (&f.calling, &f.marking),
    }
}

/// Every finding, of any kind, when `side` makes the function `async`.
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

fn finding(path: &str, label: &str, side: MergeSide) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch,
        symbol: "load".into(),
        side: Some(side),
        message: format!(
            "{s} made `{label}` async, but {o} added a call that uses its result without `.await`"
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

/// `src/a.rs`, where one side makes the last `fn load` of `base` `async`.
fn lib(base: &str) -> File {
    let at = base.rfind("fn load").unwrap();
    let made = format!("{}async {}", &base[..at], &base[at..]);
    file(LIB, base, &made, base)
}

/// [`METHOD`] with `from` replaced by `to`, and its method made `async`.
fn own(from: &str, to: &str) -> File {
    assert!(METHOD.contains(from), "{from}");
    lib(&METHOD.replace(from, to))
}

/// The bead's crate with `lib` as `src/a.rs`, where the other side writes
/// `user` in `src/b.rs`.
fn krate(lib: File, user: &str) -> Vec<File> {
    vec![same("src/lib.rs", MODS), lib, file(USER, BASE_USER, BASE_USER, user)]
}

/// A user of `K` whose function has the parameters `params` and `body`.
fn with_k(params: &str, body: &str) -> String {
    format!("use crate::a::K;\n\nfn z({params}) {{\n    {body}\n}}\n")
}

/// Exactly one finding, in `path`, that names `label`, in both side orders.
fn assert_labelled(name: &str, files: &[File], path: &str, label: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(path, label, side);
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn nothing_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(files, side), [], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_call_through_an_imported_module_is_reported() {
    let files = krate(lib(SYNC), PATH_CALL);
    assert_labelled("bead", &files, USER, "load");
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours made `load` async, but theirs added a call that uses its result without `.await`"
    );
}

#[test]
fn the_beads_method_call_is_reported() {
    let files = krate(lib(METHOD), METHOD_CALL);
    assert_labelled("bead", &files, USER, "K::load");
    let found = findings(&files, MergeSide::Theirs);
    assert_eq!(
        found[0].message,
        "theirs made `K::load` async, but ours added a call that uses its result without `.await`"
    );
    assert_eq!(found[0].symbol, "load");
}

#[test]
fn every_import_of_the_module_is_reported() {
    for (name, user) in [
        ("list", "use crate::{a};\nfn z() { a::load() + 1; }\n"),
        ("self in a list", "use crate::a::{self};\nfn z() { a::load() + 1; }\n"),
        ("alias", "use crate::a as b;\nfn z() { b::load() + 1; }\n"),
        ("super", "use super::a;\nfn z() { a::load() + 1; }\n"),
        ("in a module", "mod t {\n    use crate::a;\n    fn z() { a::load() + 1; }\n}\n"),
        ("harmless attribute", "#[allow(unused)]\nuse crate::a;\nfn z() { a::load() + 1; }\n"),
        (
            "the name again in another module",
            "use crate::a;\nfn z() { a::load() + 1; }\nmod t {\n    use crate::c as a;\n}\n",
        ),
    ] {
        assert_labelled(name, &krate(lib(SYNC), user), USER, "load");
    }
    let deep = File { path: "src/m/a.rs", ..lib(SYNC) };
    let user = "use crate::m;\nfn z() { m::a::load() + 1; }\n";
    assert_labelled("module above it", &krate(deep, user), USER, "load");
}

#[test]
fn every_receiver_of_the_methods_own_type_is_reported() {
    let of = |receiver: &str| own("&self", receiver);
    for (name, lib, user) in [
        ("&", of("&self"), with_k("k: &K", "k.load() + 1;")),
        ("&mut", of("&mut self"), with_k("k: &mut K", "k.load() + 1;")),
        ("value", of("self"), with_k("k: K", "k.load() + 1;")),
        ("mut value", of("mut self"), with_k("mut k: K", "k.load() + 1;")),
        ("typed let", of("&self"), with_k("", "let k: &K = make();\n    k.load() + 1;")),
        ("typed let mut", of("self"), with_k("", "let mut k: K = make();\n    k.load() + 1;")),
        ("let around it", of("&self"), with_k("", "let k: &K = make();\n    if x() { k.load() + 1; }")),
        ("closure", of("&self"), with_k("k: &K", "let f = || k.load() + 1;")),
        ("raw name", of("&self"), with_k("r#k: &K", "k.r#load() + 1;")),
        ("written path", of("&self"), "fn z(k: &crate::a::K) { k.load() + 1; }\n".into()),
        ("path by an import", of("&self"), "use crate::a;\nfn z(k: &a::K) { k.load() + 1; }\n".into()),
        ("alias", of("&self"), "use crate::a::K as J;\nfn z(k: &J) { k.load() + 1; }\n".into()),
        (
            "in a method",
            of("&self"),
            "use crate::a::K;\nstruct S;\nimpl S { fn z(&self, k: &K) { k.load() + 1; } }\n".into(),
        ),
        (
            "k elsewhere",
            of("&self"),
            with_k("k: &K", "k.load() + 1;") + "fn y() { let k = 1; }\n",
        ),
    ] {
        assert_labelled(name, &krate(lib, &user), USER, "K::load");
    }
}

#[test]
fn a_method_call_in_the_same_file_is_reported() {
    let base = format!("{METHOD}\nfn pad() {{}}\n\nfn end() {{}}\n");
    let made = base.replace("fn load", "async fn load");
    let calling = format!("{base}\nfn z(k: &K) -> i32 {{\n    k.load() + 1\n}}\n");
    assert_labelled("same file", &[file(LIB, &base, &made, &calling)], LIB, "K::load");
}

#[test]
fn every_misuse_is_reported() {
    for used in ["@ + 1;", "@?;", "@.unwrap();", "@;", "let n: i32 = @;", "let n: bool = (@);"] {
        let method = with_k("k: &K", &used.replace('@', "k.load()"));
        assert_labelled(used, &krate(lib(METHOD), &method), USER, "K::load");
        let path = format!("use crate::a;\nfn z() {{ {} }}\n", used.replace('@', "a::load()"));
        assert_labelled(used, &krate(lib(SYNC), &path), USER, "load");
        let bare = format!("use crate::a::load;\nfn z() {{ {} }}\n", used.replace('@', "load()"));
        assert_labelled(used, &krate(lib(SYNC), &bare), USER, "load");
    }
}

#[test]
fn an_unclear_path_is_left_out() {
    for (name, user) in [
        ("two imports", "use crate::a;\nuse crate::c as a;\nfn z() { a::load() + 1; }\n"),
        ("import and module", "use crate::a;\nmod a { }\nfn z() { a::load() + 1; }\n"),
        ("cfg", "#[cfg(unix)]\nuse crate::a;\nfn z() { a::load() + 1; }\n"),
        ("import in the function", "use crate::a;\nfn z() { use crate::c as a; a::load() + 1; }\n"),
        ("glob in the function", "use crate::a;\nfn z() { use crate::c::*; a::load() + 1; }\n"),
        (
            "module in the function",
            "use crate::a;\nfn z() { mod a { pub fn load() {} } a::load() + 1; }\n",
        ),
        ("other crate", "use other::a;\nfn z() { a::load() + 1; }\n"),
        ("root of other crates", "use ::{a};\nfn z() { a::load() + 1; }\n"),
        ("module not in the merge", "use crate::c as a;\nfn z() { a::load() + 1; }\n"),
        ("import of another scope", "use crate::a;\nmod t { fn z() { a::load() + 1; } }\n"),
        ("type of the module", "use crate::a;\nfn z() { a::K::load() + 1; }\n"),
        ("no import", "fn z() { a::load() + 1; }\n"),
    ] {
        nothing_found(name, &krate(lib(SYNC), user));
    }
}

#[test]
fn a_module_that_is_not_one_file_is_left_out() {
    for (kind, base, call, label) in
        [("path", SYNC, PATH_CALL, "load"), ("method", METHOD, METHOD_CALL, "K::load")]
    {
        let with = |other: File| {
            let mut files = krate(lib(base), call);
            files.retain(|f| f.path != other.path);
            files.push(other);
            files
        };
        nothing_found(&format!("{kind}: a/mod.rs"), &with(same("src/a/mod.rs", "fn x() {}\n")));
        for inline in ["mod a { }\nmod b;\n", "pub mod r#a\n{\n}\nmod b;\n"] {
            nothing_found(&format!("{kind}: {inline}"), &with(same("src/lib.rs", inline)));
        }
        // A file that can't be parsed, whose text is all there is to go by.
        let broken = with(same("src/lib.rs", "mod a { }\nfn (\n"));
        for side in SIDES {
            assert_eq!(findings(&broken, side), [], "{kind}: broken ({side:?})");
        }
        for (name, other) in [
            ("another inline module", same("src/lib.rs", "mod ab { }\nmod a;\nmod b;\n")),
            ("another a/mod.rs", same("src/c/a/mod.rs", "fn x() {}\n")),
            ("a child of a", same("src/a/c.rs", "fn x() {}\n")),
            ("a/mod.rs is gone", File { merged: String::new(), ..same("src/a/mod.rs", "fn x() {}\n") }),
        ] {
            assert_labelled(&format!("{kind}: {name}"), &with(other), USER, label);
        }
    }
}

#[test]
fn an_unclear_method_is_left_out() {
    let deref = "impl std::ops::Deref for K { type Target = i32; }\n";
    for (name, lib) in [
        ("trait", own("pub struct K;", "trait L { fn load(&self) {} }\npub struct K;")),
        ("only the trait's method", own("impl K", "impl L for K")),
        ("Deref", own("pub struct K;", &format!("{deref}pub struct K;"))),
        ("cfg on the method", own("    pub fn", "    #[cfg(unix)]\n    pub fn")),
        ("made sync again", own("    pub fn", "    #[tokio::main]\n    pub fn")),
        ("cfg on the impl", own("impl", "#[cfg(unix)]\nimpl")),
        ("cfg on the type", own("pub struct", "#[cfg(unix)]\npub struct")),
        ("type alias", own("pub struct K;", "pub type K = J;")),
        ("type from elsewhere", own("pub struct K;", "use crate::c::K;")),
        ("impl for one type argument", own("pub struct K;", "pub struct K<T = i32>(T);")),
        ("self: T", own("&self", "self: &Self")),
        ("no self", own("&self", "")),
    ] {
        nothing_found(name, &krate(lib, METHOD_CALL));
    }
    let generic = lib("pub struct K<T>(T);\nimpl<T> K<T> { pub fn load(&self) -> i32 { 1 } }\n");
    nothing_found("generic type", &krate(generic, &with_k("k: &K<i32>", "k.load() + 1;")));

    let two = format!("{METHOD}\nimpl L for K {{ fn load(&self) -> i32 {{ 2 }} }}\n");
    let made = two.replacen("fn load", "async fn load", 1);
    nothing_found("the trait's method too", &krate(file(LIB, &two, &made, &two), METHOD_CALL));

    for (name, text) in [
        ("trait in another file", "trait L {\n    fn load(&self);\n}\n"),
        ("trait's impl in another file", "impl L for crate::a::K { fn load(&self) {} }\n"),
        ("Deref in another file", "impl Deref for crate::a::K { type Target = i32; }\n"),
    ] {
        let mut files = krate(lib(METHOD), METHOD_CALL);
        files.push(same("src/t.rs", text));
        nothing_found(name, &files);
    }
}

#[test]
fn an_unclear_receiver_is_left_out() {
    for (name, params, body) in [
        ("untyped let", "", "let k = make(); k.load() + 1;"),
        ("let over it", "k: &K", "let k = make(); k.load() + 1;"),
        ("typed let over it", "k: J", "let k: &K = make(); k.load() + 1;"),
        ("match over it", "k: &K", "match make() { Some(k) => { k.load() + 1; } _ => {} }"),
        ("closure over it", "k: &K", "make(|k| k.load() + 1);"),
        ("typed closure parameter", "", "make(|k: &K| k.load() + 1);"),
        ("used in a macro", "k: &K", "bind!(k); k.load() + 1;"),
        ("let in a sibling block", "", "{ let k: &K = make(); } k.load() + 1;"),
        ("let after the call", "", "k.load() + 1; let k: &K = make();"),
        ("let around the call", "", "let k: &K = { k.load() + 1; make() };"),
        ("let in a nested function", "", "fn y() { let k: &K = make(); } k.load() + 1;"),
        ("let with a pattern", "", "let (k, _): (&K, i32) = make(); k.load() + 1;"),
        ("let with a Box", "", "let k: Box<K> = make(); k.load() + 1;"),
        ("Box", "k: Box<K>", "k.load() + 1;"),
        ("two references", "k: &&K", "k.load() + 1;"),
        ("dyn", "k: &dyn L", "k.load() + 1;"),
        ("impl", "k: &impl L", "k.load() + 1;"),
        ("value for &self", "k: K", "k.load() + 1;"),
        ("&mut for &self", "k: &mut K", "k.load() + 1;"),
        ("field", "k: &K", "k.x.load() + 1;"),
        ("local type", "", "struct K; fn y(k: &K) { k.load() + 1; }"),
    ] {
        nothing_found(name, &krate(lib(METHOD), &with_k(params, body)));
    }
    for (name, user) in [
        ("type parameter", "use crate::a::K;\nfn z<K: L>(k: &K) { k.load() + 1; }\n"),
        ("type of another module", "use crate::c::K;\nfn z(k: &K) { k.load() + 1; }\n"),
        ("type of its own", "struct K;\nfn z(k: &K) { k.load() + 1; }\n"),
        ("no import", "fn z(k: &K) { k.load() + 1; }\n"),
    ] {
        nothing_found(name, &krate(lib(METHOD), user));
    }
}

#[test]
fn a_legal_future_is_left_out() {
    for used in [
        "@",
        "return @;",
        "spawn(@);",
        "let f = @; f.await;",
        "@.await;",
        "let n: i32 = @.await;",
        "let n: Job = @;",
        "let n: my::Job = @;",
        "let n: Pin<Box<dyn Future<Output = i32>>> = @;",
        "let n: i32 = { @; 1 }.max(spawn(@));",
    ] {
        // The last one drops a call, which only counts for a known result.
        let unknown = used.contains("@; 1");
        let returns = |base: &str| match unknown {
            true => lib(&base.replace("i32", "Job")),
            false => lib(base),
        };
        let method = with_k("k: &K", &used.replace('@', "k.load()"));
        nothing_found(used, &krate(returns(METHOD), &method));
        let path = format!("use crate::a;\nfn z() {{ {} }}\n", used.replace('@', "a::load()"));
        nothing_found(used, &krate(returns(SYNC), &path));
    }
    let returned = "use crate::a::K;\nfn z(k: &K) -> impl Future<Output = i32> + '_ { k.load() }\n";
    nothing_found("method as impl Future", &krate(lib(METHOD), returned));
    let returned = "use crate::a;\nfn z() -> impl Future<Output = i32> { a::load() }\n";
    nothing_found("path as impl Future", &krate(lib(SYNC), returned));
}

#[test]
fn a_function_that_returned_a_future_is_left_out() {
    for returns in ["impl Future<Output = i32>", "BoxFuture<'static, i32>"] {
        for used in ["@;", "@ + 1;", "let n: i32 = @;"] {
            let method = with_k("k: &K", &used.replace('@', "k.load()"));
            nothing_found(returns, &krate(own("i32", returns), &method));
            let path = format!("use crate::a;\nfn z() {{ {} }}\n", used.replace('@', "a::load()"));
            nothing_found(returns, &krate(lib(&SYNC.replace("i32", returns)), &path));
        }
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    for (kind, sync, call) in [("method", METHOD, METHOD_CALL), ("path", SYNC, PATH_CALL)] {
        let made = lib(sync).marking;
        for (name, files) in [
            ("one side does both", vec![lib(sync), file(USER, BASE_USER, call, BASE_USER)]),
            (
                "the other does both",
                vec![file(LIB, sync, sync, &made), file(USER, BASE_USER, BASE_USER, call)],
            ),
            ("call in base", vec![lib(sync), same(USER, call)]),
            ("the marking side has one", vec![lib(sync), new(USER, call), same("src/c.rs", call)]),
            ("both sides mark it", vec![file(LIB, sync, &made, &made), new(USER, call)]),
            ("async in base", vec![same(LIB, &made), new(USER, call)]),
        ] {
            let files = [vec![same("src/lib.rs", MODS)], files].concat();
            nothing_found(&format!("{kind}: {name}"), &files);
        }
    }
}
