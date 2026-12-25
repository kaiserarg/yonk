//! A Rust module one side makes private, and a use the other side adds of a
//! path through it that starts with an imported name: `use crate::a;` and
//! `a::convert::f()` (bead yonk-1lp83.123).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const A: &str = "pub mod convert {\n    pub fn f() {}\n    pub struct T;\n}\n";
const B: &str = "pub fn z() {}\n";
const USER: &str = "src/b.rs";
const CALL: &str = "use crate::a;\n\npub fn z() {\n    a::convert::f();\n}\n";

/// `src/a.rs`, where `pub mod convert` becomes `narrow`.
fn narrowed_to(narrow: &str) -> File {
    file("src/a.rs", A, &A.replace("pub mod convert", narrow), A)
}

fn lib() -> File {
    same("src/lib.rs", "pub mod a;\npub mod b;\n")
}

/// The module made private, and `src/b.rs` changed from `base` to `using`.
fn changed(base: &str, using: &str) -> Vec<File> {
    vec![lib(), narrowed_to("mod convert"), file(USER, base, base, using)]
}

/// The module made private, and `using` as the new text of `src/b.rs`.
fn used(using: &str) -> Vec<File> {
    changed(B, using)
}

/// The module made private, and [`CALL`] in a new file at `path`.
fn used_in(path: &'static str) -> Vec<File> {
    vec![lib(), narrowed_to("mod convert"), new(path, CALL)]
}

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

/// Exactly one finding, in `src/b.rs`, in both side orders.
fn assert_found(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(USER.into()),
            kind: FindingKind::BrokenReference,
            symbol: "convert".into(),
            side: Some(side),
            message: format!(
                "{s} made `mod convert` private, but {o} added a use of `a::convert` \
                 from outside its parent module"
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

#[test]
fn a_call_through_an_imported_module_is_reported() {
    assert_found("rust-private-mod-path", &used(CALL));
}

#[test]
fn every_way_to_import_the_parent_is_reported() {
    let call = "pub fn z() {\n    a::convert::f();\n}\n";
    for (name, text) in [
        ("alias", "use crate::a as x;\npub fn z() { x::convert::f(); }\n".to_string()),
        ("list", format!("use crate::{{a}};\n{call}")),
        ("self", format!("use crate::a::{{self}};\n{call}")),
        ("super", format!("use super::a;\n{call}")),
        ("raw identifier", format!("use crate::r#a;\n{call}")),
        ("module above", "use crate as c;\npub fn z() { c::a::convert::f(); }\n".into()),
        ("type", "use crate::a;\npub fn z(_: a::convert::T) {}\n".into()),
        ("import", "use crate::a;\nuse a::convert::f;\npub fn z() { f(); }\n".into()),
        ("inline module", format!("mod t {{\nuse crate::a;\n{call}}}\n")),
        ("function named like it", format!("use crate::a;\nfn a() {{}}\n{call}")),
        ("next to a glob", format!("use crate::other::*;\nuse crate::a;\n{call}")),
    ] {
        assert_found(name, &used(&text));
    }
}

#[test]
fn a_new_call_through_an_old_import_is_reported() {
    let base = "use crate::a;\n\npub fn z() {\n    a::pad();\n}\n";
    let using = base.replace("a::pad()", "a::convert::f()");
    assert_found("import in base", &changed(base, &using));
}

#[test]
fn an_import_changed_to_the_module_is_reported() {
    let base = CALL.replace("crate::a", "other::a");
    assert_found("import changed", &changed(&base, CALL));
}

#[test]
fn a_use_inside_the_parent_module_is_fine() {
    let using = format!("{A}\n{CALL}");
    let in_a = file("src/a.rs", A, &A.replace("pub mod", "mod"), &using);
    no_finding(vec![
        ("parent", vec![lib(), in_a]),
        ("child", used_in("src/a/child.rs")),
    ]);
}

#[test]
fn a_module_the_crate_still_sees_is_fine() {
    let user = || file(USER, B, B, CALL);
    no_finding(vec![
        ("pub(crate)", vec![lib(), narrowed_to("pub(crate) mod convert"), user()]),
        ("pub(super)", vec![lib(), narrowed_to("pub(super) mod convert"), user()]),
    ]);
}

#[test]
fn a_name_bound_more_than_once_is_left_out() {
    let with = |item: &str| used(&format!("{CALL}\n{item}\n"));
    no_finding(vec![
        ("import", with("mod t {\n    use crate::other as a;\n}")),
        ("module", with("mod t {\n    mod a {}\n}")),
        ("struct", with("mod t {\n    struct a;\n}")),
        ("in a function", with("fn y() {\n    use crate::other::a;\n}")),
        ("extern crate", with("mod t {\n    extern crate other as a;\n}")),
        ("under cfg", with("#[cfg(unix)]\nuse crate::other as a;")),
    ]);
}

#[test]
fn a_path_that_leads_elsewhere_or_is_unclear_is_left_out() {
    let import = |import: &str| used(&CALL.replace("use crate::a;", import));
    no_finding(vec![
        ("other crate", import("use other::a;")),
        ("extern path", import("use ::other::a;")),
        ("extern list", import("use ::{other::a};")),
        ("extern crate", import("extern crate other as a;")),
        ("other module", import("use crate::other::a;")),
        ("itself", import("use a::a;")),
        ("import of an import", import("use crate as c;\nuse c::a;")),
        ("above the root", import("use super::super::a;")),
        ("no import", import("")),
        ("glob", import("use crate::*;")),
        (
            "glob in the function",
            used(&CALL.replace("    a::", "    use crate::other::*;\n    a::")),
        ),
        (
            "import of the module above",
            used("use crate::a;\nmod t {\n    fn z() { a::convert::f(); }\n}\n"),
        ),
        ("integration test", used_in("tests/x.rs")),
        ("binary", used_in("src/bin/x.rs")),
        ("other crate's file", used_in("other/src/x.rs")),
    ]);
}

#[test]
fn a_change_on_one_side_only_is_fine() {
    let private = A.replace("pub mod", "mod");
    no_finding(vec![
        ("only narrowed", vec![lib(), narrowed_to("mod convert"), same(USER, B)]),
        ("only used", vec![lib(), same("src/a.rs", A), file(USER, B, B, CALL)]),
        ("private in base", vec![lib(), same("src/a.rs", &private), file(USER, B, B, CALL)]),
    ]);
}

#[test]
fn a_break_the_merge_did_not_make_is_left_out() {
    let local = "pub fn z() {\n    use crate::a;\n    a::convert::f();\n}\n";
    let twice = format!("{CALL}\nmod t {{\n    use crate::a;\n}}\n");
    let own = file("src/c.rs", "", CALL, "");
    let mut narrowing_side_uses = used(CALL);
    narrowing_side_uses.push(own);
    no_finding(vec![
        ("use in base", changed(CALL, &format!("{CALL}\nfn y() {{}}\n"))),
        ("narrowing side is broken", narrowing_side_uses),
        ("import moved out of the function", changed(local, CALL)),
        ("second import removed", changed(&twice, CALL)),
        ("glob made an import", changed(&CALL.replace("crate::a", "crate::*"), CALL)),
        (
            "import of an import made direct",
            changed(&CALL.replace("use crate::a;", "use crate as c;\nuse c::a;"), CALL),
        ),
        (
            "`self::` removed",
            changed(&CALL.replace("    a::", "    self::a::"), CALL),
        ),
    ]);
}
