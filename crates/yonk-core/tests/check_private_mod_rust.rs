//! A Rust module one side makes private, and a use of a path through it the
//! other side adds from outside its parent module (bead yonk-1lp83.27).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that narrows the
/// module, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrowed: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, narrowed: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(narrowed, using);
    assert_eq!(merged, merge(using, narrowed), "{path}");
    File {
        path,
        base: base.into(),
        narrowed: narrowed.into(),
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

const PARENT: &str = "src/routes/openai/chat_completions.rs";
const USER: &str = "src/routes/tokenize/types.rs";
const DECL: &str = "pub mod convert;\npub mod types;\n\npub fn pad() {}\n";

/// The parent module's file: `decl` in it becomes `narrow`.
fn parent(decl: &str, narrow: &str) -> File {
    let base = DECL.replace("pub mod convert;", decl);
    file(PARENT, &base, &base.replacen(decl, narrow, 1), &base)
}

fn private() -> File {
    parent("pub mod convert;", "mod convert;")
}

/// The module made private, and `text` in a new file.
fn used(text: &str) -> Vec<File> {
    vec![private(), new(USER, text)]
}

const USE: &str = "use crate::routes::openai::chat_completions::convert::{f, g};\n";

/// Every finding, of any kind, when `side` narrows the module.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.narrowed, &f.using),
                MergeSide::Theirs => (&f.using, &f.narrowed),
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

fn names(side: MergeSide) -> (&'static str, &'static str) {
    match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    }
}

fn finding(path: Option<&str>, side: MergeSide, what: &str, used: &str, from: &str) -> Finding {
    let (s, o) = names(side);
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "convert".into(),
        side: Some(side),
        message: format!("{s} {what}, but {o} added a use of `{used}` from {from}"),
    }
}

fn made_private(path: Option<&str>, side: MergeSide, used: &str) -> Finding {
    let what = "made `mod convert` private";
    finding(path, side, what, used, "outside its parent module")
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.narrowed, &f.using, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, used: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = made_private(Some(path), side, used);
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
fn the_vllm_pair_is_reported_once() {
    let files = used(USE);
    assert_found("pair", &files, USER, "chat_completions::convert");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs made `mod convert` private, but ours added a use of \
         `chat_completions::convert` from outside its parent module"
    );

    // As in vllm: the module above re-exports a function named like the parent.
    let above = "pub mod chat_completions;\npub use chat_completions::chat_completions;\n";
    let mut files = files;
    files.push(same("src/routes/openai/mod.rs", above));
    assert_found("with mod.rs", &files, USER, "chat_completions::convert");
}

#[test]
fn every_way_to_write_the_path_is_reported() {
    let path = "crate::routes::openai::chat_completions::convert";
    for (name, text) in [
        ("call", format!("fn h() {{ {path}::f(); }}\n")),
        ("type", format!("fn h(_: {path}::T) {{}}\n")),
        ("type arguments", format!("fn h() {{ {path}::T::<u8>::new(); }}\n")),
        ("in type arguments", format!("fn h(_: Vec<{path}::T>) {{}}\n")),
        ("the module itself", format!("use {path};\n")),
        ("alias", format!("use {path} as c;\n")),
        ("self", format!("use {path}::{{self}};\n")),
        ("glob", format!("use {path}::*;\n")),
        ("re-export", format!("pub use {path}::f;\n")),
        (
            "nested list",
            "use crate::routes::{openai::{chat_completions::{convert::f, pad}}};\n".into(),
        ),
        (
            "super",
            "use super::super::openai::chat_completions::convert::f;\n".into(),
        ),
        (
            "super in an inline module",
            "mod tests {\n    use super::super::super::openai::chat_completions::convert::f;\n}\n"
                .into(),
        ),
        ("in a function", format!("fn h() {{\n    use {path}::f;\n}}\n")),
        ("raw identifier", format!("use {}::f;\n", path.replace("::convert", "::r#convert"))),
    ] {
        assert_found(name, &used(&text), USER, "chat_completions::convert");
    }
}

#[test]
fn a_path_through_a_declared_child_is_reported() {
    let routes = "pub mod openai;\npub mod tokenize;\n\nfn a() {}\n";
    for (name, added) in [
        ("import", "\nuse openai::chat_completions::convert::f;\n"),
        ("self", "\nuse self::openai::chat_completions::convert::f;\n"),
        ("call", "\nfn h() { openai::chat_completions::convert::f(); }\n"),
    ] {
        let user = file("src/routes.rs", routes, routes, &format!("{routes}{added}"));
        let files = [private(), user];
        assert_found(name, &files, "src/routes.rs", "chat_completions::convert");
    }
}

#[test]
fn each_using_file_is_reported() {
    let files = [private(), new(USER, USE), new("src/other.rs", USE)];
    for side in SIDES {
        let want = ["src/other.rs", USER]
            .map(|p| made_private(Some(p), side, "chat_completions::convert"));
        assert_eq!(findings(&files, side), want, "{side:?}");
    }
}

const INLINE: &str = "mod a {
    pub mod convert {
        pub fn f() {}
    }
}

fn pad() {
    one();
    two();
}
";

/// One file with inline modules, and `added` at its end.
fn inline(narrow: &str, added: &str) -> File {
    let narrowed = INLINE.replace("pub mod convert", narrow);
    file("src/lib.rs", INLINE, &narrowed, &format!("{INLINE}{added}"))
}

#[test]
fn one_file_with_inline_modules_is_reported() {
    for added in ["\nfn h() { a::convert::f(); }\n", "\nuse self::a::convert::f;\n"] {
        let f = inline("mod convert", added);
        assert_found(added, std::slice::from_ref(&f), "src/lib.rs", "a::convert");
        // One file without a path, as the merge driver checks it.
        for (side, ours, theirs) in [
            (MergeSide::Ours, &f.narrowed, &f.using),
            (MergeSide::Theirs, &f.using, &f.narrowed),
        ] {
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            assert_eq!(found, [made_private(None, side, "a::convert")]);
        }
    }
}

#[test]
fn a_module_limited_to_its_grandparent_is_reported_beyond_it() {
    let limited = parent("pub mod convert;", "pub(super) mod convert;");
    for side in SIDES {
        let what = "limited `mod convert` to `pub(super)`";
        let used = "chat_completions::convert";
        let want = finding(Some(USER), side, what, used, "outside its reach");
        assert_eq!(findings(&[limited.clone(), new(USER, USE)], side), [want]);
    }
    let private = parent("pub(crate) mod convert;", "pub(self) mod convert;");
    let files = [private, new(USER, USE)];
    assert_found("pub(self)", &files, USER, "chat_completions::convert");
}

#[test]
fn a_use_inside_the_parent_module_is_fine() {
    let narrowed = DECL.replace("pub mod convert", "mod convert");
    let in_parent = |added: &str| {
        let using = format!("{DECL}{added}");
        vec![file(PARENT, DECL, &narrowed, &using)]
    };
    let child = "src/routes/openai/chat_completions/types.rs";
    let grandchild = "src/routes/openai/chat_completions/types/deep.rs";
    no_finding(vec![
        ("import", in_parent("\nuse convert::f;\n")),
        ("full path", in_parent(&format!("\n{USE}"))),
        ("call", in_parent("\nfn h() { self::convert::f(); }\n")),
        (
            "inline tests",
            in_parent("\n#[cfg(test)]\nmod tests {\n    use super::convert::f;\n}\n"),
        ),
        ("child", vec![private(), new(child, USE)]),
        ("child, super", vec![private(), new(child, "use super::convert::f;\n")]),
        ("below a child", vec![private(), new(grandchild, USE)]),
        (
            "the module itself",
            vec![private(), new("src/routes/openai/chat_completions/convert.rs", USE)],
        ),
    ]);
}

#[test]
fn a_use_the_new_visibility_allows_is_fine() {
    let to = |narrow| parent("pub mod convert;", narrow);
    let sibling = "src/routes/openai/completions.rs";
    no_finding(vec![
        ("pub(crate)", vec![to("pub(crate) mod convert;"), new(USER, USE)]),
        ("crate root", vec![inline("pub(super) mod convert", "\nuse a::convert::f;\n")]),
        ("pub(super)", vec![to("pub(super) mod convert;"), new(sibling, USE)]),
        (
            "pub(super), from the module above",
            vec![
                to("pub(super) mod convert;"),
                new("src/routes/openai/mod.rs", "mod chat_completions;\nuse chat_completions::convert::f;\n"),
            ],
        ),
    ]);
}

#[test]
fn a_name_passed_on_by_the_parent_is_fine() {
    let base = format!("{DECL}\npub use convert::f;\n");
    let narrowed = base.replace("pub mod convert", "mod convert");
    let parent = file(PARENT, &base, &narrowed, &base);
    let path = "crate::routes::openai::chat_completions";
    no_finding(vec![
        ("import", vec![parent.clone(), new(USER, &format!("use {path}::f;\n"))]),
        ("call", vec![parent, new(USER, &format!("fn h() {{ {path}::f(); }}\n"))]),
    ]);
}

#[test]
fn another_convert_is_fine() {
    let with = |item: &str| {
        let base = format!("{DECL}\n{item}\n");
        let narrowed = base.replace("pub mod convert", "mod convert");
        file(PARENT, &base, &narrowed, &base)
    };
    let import = "use crate::routes::openai::chat_completions::convert;\n";
    let call = "fn h() { crate::routes::openai::chat_completions::convert(); }\n";
    no_finding(vec![
        ("other parent", used("use crate::routes::openai::completions::convert::f;\n")),
        ("same name of the parent", used("use crate::chat_completions::convert::f;\n")),
        ("extern crate", used("use chat_completions::convert::f;\n")),
        ("extern path", used("use ::chat_completions::convert::f;\n")),
        ("own child", used("mod convert;\nuse convert::f;\n")),
        ("other crate", vec![private(), new("other/src/x.rs", USE)]),
        ("integration test", vec![private(), new("tests/x.rs", USE)]),
        ("binary", vec![private(), new("src/bin/x.rs", USE)]),
        ("function", vec![with("pub fn convert() {}"), new(USER, import)]),
        ("called function", vec![with("pub fn convert() {}"), new(USER, call)]),
        ("imported function", vec![with("pub use convert::convert;"), new(USER, import)]),
        ("glob", vec![with("pub use convert::*;"), new(USER, import)]),
        ("macro call", vec![with("define!();"), new(USER, import)]),
        (
            "local module",
            vec![inline(
                "mod convert",
                "\nfn h() {\n    mod a {\n        pub mod convert {}\n    }\n    use a::convert::f;\n}\n",
            )],
        ),
    ]);
}

#[test]
fn an_unclear_declaration_is_left_out() {
    let base = "#[cfg(unix)]\npub mod convert;\n#[cfg(windows)]\npub mod convert;\n";
    let twice = file(PARENT, base, &base.replacen("pub mod", "mod", 1), base);
    let inline_cfg = INLINE.replace("mod a", "#[cfg(unix)]\nmod a");
    let in_cfg = file(
        "src/lib.rs",
        &inline_cfg,
        &inline_cfg.replace("pub mod", "mod"),
        &format!("{inline_cfg}\nuse a::convert::f;\n"),
    );
    let user = || new(USER, USE);
    no_finding(vec![
        (
            "cfg",
            vec![parent("#[cfg(unix)]\npub mod convert;", "#[cfg(unix)]\nmod convert;"), user()],
        ),
        ("cfg above", vec![in_cfg]),
        ("declared twice", vec![twice, user()]),
        (
            "pub(in ..)",
            vec![parent("pub mod convert;", "pub(in crate::routes) mod convert;"), user()],
        ),
        (
            "#[path]",
            vec![private(), user(), same("src/lib.rs", "#[path = \"x.rs\"]\nmod routes;\n")],
        ),
        (
            "two files",
            vec![private(), user(), same("src/routes/openai/chat_completions/mod.rs", "fn a() {}\n")],
        ),
        (
            "parent imported from elsewhere",
            vec![private(), user(), same("src/routes/openai/mod.rs", "pub use crate::v2::chat_completions;\n")],
        ),
        (
            "parent inline elsewhere",
            vec![private(), user(), same("src/routes/openai/mod.rs", "pub mod chat_completions {}\n")],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_left_out() {
    let broken = "pub mod convert;\nfn (\n";
    assert!(!parse_entities(rust(), broken).is_ok_and(|p| !p.is_empty()));
    let files = [private(), new(USER, USE), same("src/x.rs", broken)];
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let user = |base: &str, narrowed: &str, using: &str| file(USER, base, narrowed, using);
    let more = format!("{USE}\nfn h() {{}}\n");
    let kept = {
        let mut f = private();
        f.merged.clone_from(&f.base);
        f
    };
    no_finding(vec![
        ("use in base", vec![private(), user(USE, USE, &more)]),
        ("narrowing side is broken", vec![private(), new(USER, USE), file("src/y.rs", "", USE, "")]),
        ("private in base", vec![same(PARENT, "mod convert;\nmod types;\n"), new(USER, USE)]),
        ("merged keeps pub", vec![kept, new(USER, USE)]),
        ("no use in the merged text", vec![private(), File { merged: String::new(), ..new(USER, USE) }]),
        ("made public", vec![parent("mod convert;", "pub mod convert;"), new(USER, USE)]),
    ]);
}
