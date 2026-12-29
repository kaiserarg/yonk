//! A Rust function one side drops `const` from, and a call of it where Rust
//! needs a constant that the other side adds (bead yonk-1lp83.331).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that drops `const`,
/// on the side that adds the call, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    dropping: String,
    calling: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, dropping: &str, calling: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(dropping, calling);
    assert_eq!(merged, merge(calling, dropping), "{path}");
    File {
        path,
        base: base.into(),
        dropping: dropping.into(),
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
const MAIN: &str = "mod a;\nmod u;\nfn main() {}\n";
const CONST: &str = "pub const fn f() -> usize {\n    1\n}\n";
const PLAIN: &str = "pub fn f() -> usize {\n    1\n}\n";
const USE: &str = "pub const N: usize = crate::a::f();\n";

fn dropped() -> File {
    file(LIB, CONST, PLAIN, CONST)
}

/// `const` dropped, and `text` in a new file.
fn called(text: &str) -> Vec<File> {
    vec![dropped(), new(USER, text)]
}

/// [`USE`] in a new file, and `before` and `after` around the function.
fn defined(before: &str, after: &str) -> Vec<File> {
    let around = |f: &str| format!("{before}{f}{after}");
    let (was, is) = (around(CONST), around(PLAIN));
    vec![file(LIB, &was, &is, &was), new(USER, USE)]
}

/// The files the merge did not change.
struct Repo(Vec<(&'static str, &'static str)>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |path: &String| {
            let mut all = self.0.iter();
            all.find(|(p, _)| p == path).map(|(_, t)| t.to_string())
        };
        paths.iter().map(text).collect()
    }
}

/// Every finding, of any kind, when `side` drops `const`.
fn findings(files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.dropping, &f.calling),
                MergeSide::Theirs => (&f.calling, &f.dropping),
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.dropping, &f.calling, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found_in(name: &str, files: &[File], path: &str, place: &str, line: usize) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::BrokenReference,
            symbol: "f".into(),
            side: Some(side),
            message: format!(
                "{s} removed `const` from the function `f`, but {o} added a call of it in \
                 {place}, which needs a constant (line {line})"
            ),
        };
        assert_eq!(findings(files, side, None), [want], "{name} ({side:?})");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_parses(name, &files);
        for side in SIDES {
            assert_eq!(findings(&files, side, None), [], "{name} ({side:?})");
        }
    }
}

const MANIFEST: &str = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

/// A case of the bead: every file of it.
fn bead(base: &str, dropping: &str, added: &str) -> Vec<File> {
    let z = "pub fn z() {}\n";
    vec![
        same("Cargo.toml", MANIFEST),
        same("src/main.rs", MAIN),
        file(LIB, base, dropping, base),
        file(USER, z, z, &format!("{z}\n{added}")),
    ]
}

#[test]
fn rs_const_fn() {
    let files = bead(
        "pub const fn f() -> u32 {\n    1\n}\n",
        "pub fn f() -> u32 {\n    std::process::id()\n}\n",
        "pub const N: u32 = crate::a::f();\n",
    );
    assert_found_in("bead", &files, USER, "a `const`", 3);
    assert_eq!(
        findings(&files, MergeSide::Theirs, None)[0].message,
        "theirs removed `const` from the function `f`, but ours added a call of it in a \
         `const`, which needs a constant (line 3)"
    );
}

#[test]
fn rs_const_fn_array() {
    let files = bead(
        "pub const fn f() -> usize {\n    1\n}\n",
        "pub fn f() -> usize {\n    2\n}\n",
        "pub static BUF: [u8; crate::a::f()] = [0; crate::a::f()];\n",
    );
    assert_found_in("bead", &files, USER, "an array length", 3);
}

#[test]
fn every_place_that_needs_a_constant_is_reported() {
    const C: &str = "a `const`";
    const LEN: &str = "an array length";
    for (name, place, line, text) in [
        ("static", "a `static`", 1, "static N: usize = crate::a::f();\n"),
        ("array type", LEN, 1, "fn g(_: [u8; crate::a::f()]) {}\n"),
        ("array value", LEN, 1, "fn g() { let _ = [0; crate::a::f()]; }\n"),
        ("length in a closure", LEN, 1, "fn g() { let _ = || [0; crate::a::f()]; }\n"),
        ("discriminant", "an enum discriminant", 3, "#[repr(usize)]\nenum E {\n    A = crate::a::f(),\n}\n"),
        ("const block", "a `const` block", 1, "fn g() -> usize { const { crate::a::f() } }\n"),
        ("const in a function", C, 2, "fn g() {\n    const N: usize = crate::a::f();\n}\n"),
        ("associated const", C, 3, "struct S;\nimpl S {\n    const N: usize = crate::a::f();\n}\n"),
        ("default in a trait", C, 1, "trait T { const N: usize = crate::a::f(); }\n"),
        ("deep in the value", C, 1, "const N: usize = { let n = 1 + crate::a::f(); n };\n"),
        ("harmless attributes", C, 3, "/// N.\n#[allow(dead_code)]\nconst N: usize = crate::a::f();\n"),
        ("super path", C, 1, "const N: usize = super::a::f();\n"),
        ("raw identifier", C, 1, "const N: usize = crate::a::r#f();\n"),
        ("imported function", C, 2, "use crate::a::f;\nconst N: usize = f();\n"),
        ("imported module", C, 2, "use crate::a;\nconst N: usize = a::f();\n"),
        ("inline module", C, 3, "mod t {\n    use crate::a::f;\n    const N: usize = f();\n}\n"),
        ("path beside a glob", C, 2, "use std::fmt::*;\nconst N: usize = crate::a::f();\n"),
        ("two calls", C, 1, "const N: usize = crate::a::f();\nconst M: usize = crate::a::f();\n"),
        ("next to a plain call", C, 2, "fn g() { crate::a::f(); }\nconst N: usize = crate::a::f();\n"),
        ("variable elsewhere", C, 2, "use crate::a::f;\nconst N: usize = f();\nfn g() { let f = 1; }\n"),
    ] {
        assert_found_in(name, &called(text), USER, place, line);
    }
}

#[test]
fn every_kind_of_function_is_reported() {
    for (name, was, is) in [
        ("unsafe", "pub const unsafe fn f() {}\n", "pub unsafe fn f() {}\n"),
        ("extern", "pub const extern \"C\" fn f() {}\n", "pub extern \"C\" fn f() {}\n"),
        ("generic", "pub const fn f<T>() {}\n", "pub fn f<T>() {}\n"),
        ("attributes", "#[inline]\npub const fn f() {}\n", "#[inline]\npub fn f() {}\n"),
        (
            "a method of that name beside it",
            "pub const fn f() {}\nimpl S { fn f() {} }\n",
            "pub fn f() {}\nimpl S { fn f() {} }\n",
        ),
    ] {
        let call = match name {
            "unsafe" => "const N: () = unsafe { crate::a::f() };\n",
            "generic" => "const N: () = crate::a::f::<u8>();\n",
            _ => "const N: () = crate::a::f();\n",
        };
        let files = [file(LIB, was, is, was), new(USER, call)];
        assert_found_in(name, &files, USER, "a `const`", 1);
    }
}

#[test]
fn a_call_in_the_functions_own_file_is_reported() {
    let gap = "\npub fn a() {}\n\npub fn b() {}\n\n";
    let with = |f: &str, n: &str| format!("{f}{gap}{n}");
    let files = [file(
        LIB,
        &with(CONST, ""),
        &with(PLAIN, ""),
        &with(CONST, "const N: usize = f();\n"),
    )];
    assert_found_in("same file", &files, LIB, "a `const`", 9);
}

#[test]
fn a_call_that_needs_no_constant_is_not_reported() {
    let both = "const fn g() -> usize { crate::a::f() }\n";
    no_finding(vec![
        ("function", called("fn g() -> usize { crate::a::f() }\n")),
        (
            "const fn that lost `const` too",
            vec![
                dropped(),
                file(USER, "const fn g() -> usize { 1 }\n", "fn g() -> usize { 1 }\n", "const fn g() -> usize { 1 }\n"),
                new("src/w.rs", "fn w() -> usize { crate::a::f() + crate::u::g() }\n"),
            ],
        ),
        ("const fn, a known miss", called(both)),
        (
            "lazy static",
            called("use std::sync::LazyLock;\nstatic N: LazyLock<usize> = LazyLock::new(|| crate::a::f());\n"),
        ),
        ("closure in a const", called("const N: fn() -> usize = || crate::a::f();\n")),
        ("async block", called("fn g() { const { async { crate::a::f() }; } }\n")),
        ("function in a const", called("const N: () = { fn g() { crate::a::f(); } };\n")),
        ("array element", called("fn g() { let _ = [crate::a::f(); 2]; }\n")),
        ("the function as a value", called("const N: fn() -> usize = crate::a::f;\n")),
        ("macro, a known miss", called("const _: () = assert!(crate::a::f() > 0);\n")),
    ]);
}

#[test]
fn a_const_fn_that_lost_const_itself_is_not_reported() {
    // `g` lost `const` with `f`, and the other side made it call `f`.
    let base = "pub const fn g() -> usize {\n    let a = 1;\n    let b = 2;\n    a + b\n}\n";
    let calling = base.replace("a + b", "a + b + crate::a::f()");
    let dropping = base.replace("const fn", "fn");
    let files = [dropped(), file(USER, base, &dropping, &calling)];
    assert_parses("lost const", &files);
    for side in SIDES {
        // Both sides edited `g`, which is a finding of its own.
        let found = findings(&files, side, None);
        let kinds: Vec<FindingKind> = found.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FindingKind::BothEdited], "{side:?}: {found:?}");
    }
}

#[test]
fn an_unclear_function_is_not_reported() {
    let twice = "#[cfg(not(unix))]\npub fn f() -> usize { 2 }\n";
    let by_macro = |c: &str| {
        format!("macro_rules! m {{ () => {{ pub {c}fn f() -> usize {{ 1 }} }} }}\nm!();\n")
    };
    let mut path = called(USE);
    path.push(same("src/main.rs", "#[path = \"a.rs\"]\nmod b;\nmod a;\nmod u;\n"));
    no_finding(vec![
        ("cfg pair", defined("#[cfg(unix)]\n", twice)),
        ("one cfg", defined("#[cfg(unix)]\n", "")),
        ("cfg in the file", defined("#![cfg(unix)]\n", "")),
        ("cfg on a module around it", {
            let mut files = defined("#[cfg(unix)]\npub mod t {\n", "}\n");
            files[1] = new(USER, "const N: usize = crate::a::t::f();\n");
            files
        }),
        ("unknown attribute", defined("#[memoize]\n", "")),
        ("declared twice", defined("", "pub fn f() -> usize { 2 }\n")),
        (
            "made by a macro",
            vec![
                file(LIB, &by_macro("const "), &by_macro(""), &by_macro("const ")),
                new(USER, USE),
            ],
        ),
        ("path attribute", path),
    ]);
}

#[test]
fn a_module_behind_a_cfg_is_not_reported() {
    let mains = [
        "#[cfg(unix)]\nmod a;\nmod u;\nfn main() {}\n",
        "mod a;\n#[cfg(unix)] // Only there; not here.\nmod u;\nfn main() {}\n",
        "mod u;\ncfg_if::cfg_if! {\n    if #[cfg(unix)] {\n        mod a;\n    }\n}\n",
    ];
    for main in mains {
        let mut files = called(USE);
        for side in SIDES {
            let repo = Repo(vec![("src/main.rs", main)]);
            assert_eq!(findings(&files, side, Some(&repo)), [], "{main}");
            let repo = Repo(vec![("src/main.rs", MAIN)]);
            assert_eq!(findings(&files, side, Some(&repo)).len(), 1, "{main}");
        }
        files.push(same("src/main.rs", main));
        no_finding(vec![(main, files)]);
    }
}

#[test]
fn an_unclear_call_is_not_reported() {
    no_finding(
        [
            ("cfg", "#[cfg(unix)]\nconst N: usize = crate::a::f();\n"),
            ("cfg in the file", "#![cfg(unix)]\nconst N: usize = crate::a::f();\n"),
            ("cfg on its module", "#[cfg(test)]\nmod t {\n    const N: usize = crate::a::f();\n}\n"),
            ("cfg on a match arm", "const N: usize = match 1 { #[cfg(unix)] 1 => crate::a::f(), _ => 0 };\n"),
        ]
        .map(|(name, text)| (name, called(text)))
        .into(),
    );
}

#[test]
fn a_path_that_may_mean_another_function_is_not_reported() {
    let mut cases: Vec<(&str, Vec<File>)> = [
        ("glob import", "use crate::a::*;\nconst N: usize = f();\n"),
        ("glob beside the import", "use crate::a::f;\nuse std::fmt::*;\nconst N: usize = f();\n"),
        ("super glob", "use crate::a::f;\nmod t {\n    use super::*;\n    const N: usize = f();\n}\n"),
        ("variable", "use crate::a::f;\nfn g() {\n    let f = || 1;\n    let _ = const { f() };\n}\n"),
        ("parameter", "use crate::a::f;\nfn g(f: fn() -> usize) {\n    let _ = const { f() };\n}\n"),
        ("another crate", "const N: usize = other::a::f();\n"),
        ("another crate's import", "use other::a::f;\nconst N: usize = f();\n"),
        ("import under a cfg", "#[cfg(unix)]\nuse crate::a::f;\nconst N: usize = f();\n"),
        ("import in a function", "fn g() {\n    use crate::a::f;\n    const N: usize = f();\n}\n"),
        ("no import", "const N: usize = f();\n"),
        ("own function", "const fn f() -> usize { 1 }\nconst N: usize = f();\n"),
        ("function in the function", "use crate::a::f;\nfn g() {\n    const fn f() -> usize { 1 }\n    const N: usize = f();\n}\n"),
        ("associated function", "struct S;\nimpl S { const fn f() -> usize { 1 } }\nconst N: usize = S::f();\n"),
    ]
    .map(|(name, text)| (name, called(text)))
    .into();
    let mut other = called("const N: usize = crate::b::f();\n");
    other.push(same("src/b.rs", CONST));
    cases.push(("another module", other));
    no_finding(cases);
}

#[test]
fn a_use_with_another_history_is_not_reported() {
    let more = format!("{USE}\npub fn z() {{}}\n\n{}", USE.replace('N', "M"));
    no_finding(vec![
        (
            "the dropping side has one",
            vec![dropped(), file(USER, "", USE, ""), new("src/w.rs", USE)],
        ),
        (
            "both on one side",
            vec![file(LIB, CONST, PLAIN, CONST), file(USER, "", USE, "")],
        ),
        (
            "both dropped it",
            vec![file(LIB, CONST, PLAIN, PLAIN), new(USER, USE)],
        ),
        (
            "already in base",
            vec![dropped(), file(USER, USE, USE, &more)],
        ),
        ("no use", vec![dropped()]),
        (
            "const kept",
            vec![file(LIB, CONST, &CONST.replace('1', "2"), CONST), new(USER, USE)],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_guessed_at() {
    let broken = "fn w( {\n";
    let mut defines_it = called(USE);
    defines_it.push(new("src/w.rs", &format!("fn f() {{}}\n{broken}")));
    for (name, files) in [
        ("may define it too", defines_it),
        ("the function's file", defined("", broken)),
        ("the call's file", called(&format!("{USE}{broken}"))),
    ] {
        for side in SIDES {
            let found = findings(&files, side, None);
            let mut kinds = found.iter().map(|f| f.kind);
            let reported = kinds.any(|k| k == FindingKind::BrokenReference);
            assert!(!reported, "{name} ({side:?}): {found:?}");
        }
    }
}
