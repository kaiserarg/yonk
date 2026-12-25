//! A Rust type whose generic parameters one side changes, and a use with the
//! old number of arguments that the other side adds (bead yonk-88v3n).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// type, on the side that adds the use, and merged.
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

const ONE: &str = "pub struct S<T>(pub T);\n";
const TWO: &str = "pub struct S<T, U>(pub T, pub U);\n";
const USE: &str = "use crate::a::S;

pub fn b(s: S<i32>) -> i32 {
    s.0
}
";
const SECOND: &str = "gave `S` a second type parameter";

/// The bead's type, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![changed(ONE, TWO), new("src/b.rs", text)]
}

/// [`used`], after an import of `S`.
fn imported(text: &str) -> Vec<File> {
    used(&format!("use crate::a::S;\n\n{text}"))
}

/// Every finding, of any kind, when `side` changes the type.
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
    for f in files {
        for src in [&f.base, &f.changing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, change: &str, added: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            // `yonk check` exits 2 on any kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: "S".into(),
            side: Some(side),
            message: format!("{s} {change}, but {o} added `{added}`"),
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

// ---------------------------------------------------------------- Found

#[test]
fn the_beads_case_is_reported_once() {
    let files = used(USE);
    assert_found("bead", &files, "src/b.rs", SECOND, "S<i32>");
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs gave `S` a second type parameter, but ours added `S<i32>`"
    );
}

#[test]
fn every_way_to_write_the_type_is_reported() {
    for (name, text, added) in [
        ("full path", "fn b(s: crate::a::S<i32>) {}\n", "crate::a::S<i32>"),
        ("super", "fn b(s: super::a::S<i32>) {}\n", "super::a::S<i32>"),
        ("alias", "use crate::a::S as T;\n\nfn b(s: T<i32>) {}\n", "T<i32>"),
        (
            "module",
            "mod tests {\n    use crate::a::S;\n\n    fn b(s: S<i32>) {}\n}\n",
            "S<i32>",
        ),
    ] {
        assert_found(name, &used(text), "src/b.rs", SECOND, added);
    }
    for (name, text, added) in [
        ("return type", "fn b() -> S<i32> {\n    todo!()\n}\n", "S<i32>"),
        ("field", "pub struct W {\n    s: S<i32>,\n}\n", "S<i32>"),
        ("argument", "fn b(s: Vec<&S<i32>>) {}\n", "S<i32>"),
        ("impl", "impl S<i32> {\n    fn b() {}\n}\n", "S<i32>"),
        ("turbofish", "fn b() {\n    S::<i32>::new();\n}\n", "S::<i32>::new"),
        ("placeholder", "fn b() {\n    let s: S<_> = c();\n}\n", "S<_>"),
        ("two uses", "fn b(s: S<i32>) {}\n\nfn c(s: S<u8>) {}\n", "S<i32>"),
        ("lines", "fn b(\n    s: S<\n        i32,\n    >,\n) {}\n", "S< i32, >"),
    ] {
        let added = added.trim_end_matches("::new");
        assert_found(name, &imported(text), "src/b.rs", SECOND, added);
    }
}

#[test]
fn every_change_of_the_parameters_is_reported() {
    let generic = "gave `S` a second generic parameter";
    for (name, old, new_type, arg, change) in [
        (
            "enum",
            "pub enum S<T> {\n    A(T),\n}\n",
            "pub enum S<T, U> {\n    A(T, U),\n}\n",
            "i32",
            SECOND,
        ),
        (
            "constant",
            ONE,
            "pub struct S<T, const N: usize>(pub [T; N]);\n",
            "i32",
            generic,
        ),
        (
            "lifetime",
            "pub struct S<'a>(pub &'a u8);\n",
            "pub struct S<'a, 'b>(pub &'a u8, pub &'b u8);\n",
            "'a",
            generic,
        ),
        (
            "removed",
            TWO,
            ONE,
            "i32, u8",
            "changed `S` from 2 type parameters to 1",
        ),
        (
            "none left",
            ONE,
            "pub struct S(pub i32);\n",
            "i32",
            "changed `S` from 1 type parameter to 0",
        ),
        (
            "default removed",
            "pub struct S<T, U = u8>(pub T, pub U);\n",
            TWO,
            "i32",
            "changed the type parameters of `S`",
        ),
    ] {
        let text = format!("use crate::a::S;\n\nfn b<'a>(s: S<{arg}>) {{}}\n");
        let files = [changed(old, new_type), new("src/b.rs", &text)];
        assert_found(name, &files, "src/b.rs", change, &format!("S<{arg}>"));
    }
}

#[test]
fn a_use_in_the_types_own_file_is_reported() {
    let rest = "\nfn pad() {\n    one();\n    two();\n}\n";
    let base = format!("{ONE}{rest}");
    let using = format!("{base}\nfn b(s: S<i32>) {{}}\n");
    let a = file("src/a.rs", &base, &format!("{TWO}{rest}"), &using);
    assert_found("own file", &[a], "src/a.rs", SECOND, "S<i32>");
}

// ---------------------------------------------------------------- Do not flag

#[test]
fn a_parameter_with_a_default_is_not_reported() {
    let default = changed(ONE, "pub struct S<T, U = u8>(pub T, pub U);\n");
    let constant = changed(ONE, "pub struct S<T, const N: usize = 1>(pub [T; N]);\n");
    no_finding(vec![
        ("type", vec![default, new("src/b.rs", USE)]),
        ("constant", vec![constant, new("src/b.rs", USE)]),
    ]);
}

#[test]
fn an_elided_lifetime_is_not_reported() {
    let a = changed(ONE, "pub struct S<'a, T>(pub &'a T);\n");
    no_finding(vec![("elided", vec![a, new("src/b.rs", USE)])]);
}

#[test]
fn a_type_alias_is_not_reported() {
    let inner = "pub struct I<T, U>(pub T, pub U);\n";
    let alias = changed(
        &format!("{inner}{ONE}"),
        &format!("{inner}pub type S<T> = I<T, u8>;\n"),
    );
    let through = "pub type A<T> = crate::a::S<T, u8>;\n\nfn b(a: A<i32>) {}\n";
    no_finding(vec![
        ("became an alias", vec![alias, new("src/b.rs", USE)]),
        (
            "through an alias",
            vec![
                changed(ONE, TWO),
                file(
                    "src/c.rs",
                    "",
                    "pub type A<T> = crate::a::S<T, u8>;\n",
                    "",
                ),
                new("src/b.rs", "use crate::c::A;\n\nfn b(a: A<i32>) {}\n"),
            ],
        ),
        ("own alias", used(through)),
    ]);
}

#[test]
fn inferred_arguments_are_not_reported() {
    let borrowed = changed(
        "pub struct S<'a, T>(pub &'a T);\n",
        "pub struct S<'a, T, U>(pub &'a T, pub U);\n",
    );
    let lifetime = "use crate::a::S;\n\nfn b<'a>() {\n    S::<'a>::new();\n}\n";
    no_finding(vec![
        ("none written", imported("fn b() {\n    S::new();\n}\n")),
        (
            "only the lifetime",
            vec![borrowed, new("src/b.rs", lifetime)],
        ),
    ]);
}

#[test]
fn another_type_of_that_name_is_not_reported() {
    no_finding(vec![
        ("other crate", used("use other::S;\n\nfn b(s: S<i32>) {}\n")),
        ("other path", used("fn b(s: other::a::S<i32>) {}\n")),
        ("other module", used("fn b(s: crate::c::S<i32>) {}\n")),
        ("no import", used("fn b(s: S<i32>) {}\n")),
        ("glob", used("use crate::a::*;\n\nfn b(s: S<i32>) {}\n")),
        ("own struct", used("struct S<T>(T);\n\nfn b(s: S<i32>) {}\n")),
        (
            "local struct",
            imported("fn b() {\n    struct S<T>(T);\n    let s: S<i32> = c();\n}\n"),
        ),
        (
            "local enum with the alias's name",
            used("use crate::a::S as T;\n\nfn b() {\n    enum T<X> {\n        A(X),\n    }\n    let s: T<i32> = c();\n}\n"),
        ),
        ("type parameter", imported("fn b<S>(s: S) {}\n")),
        (
            "associated type",
            imported("trait B {\n    type S<X>;\n    fn b(s: Self::S<i32>);\n}\n"),
        ),
        (
            "another workspace crate",
            vec![
                file("x/src/a.rs", ONE, TWO, ONE),
                new("y/src/b.rs", USE),
            ],
        ),
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let on_changing = |text: &str| file("src/c.rs", "", text, "");
    let fixed = USE.replace("S<i32>", "S<i32, u8>");
    let rest = "\nfn pad() {\n    one();\n    two();\n}\n";
    let grown = format!("{USE}{rest}");
    no_finding(vec![
        (
            "all on one side",
            vec![changed(ONE, TWO), file("src/b.rs", "", USE, "")],
        ),
        ("only the type", vec![changed(ONE, TWO)]),
        ("only the use", vec![same("src/a.rs", ONE), new("src/b.rs", USE)]),
        (
            "the changing side is broken",
            [used(USE), vec![on_changing(USE)]].concat(),
        ),
        (
            "used in base",
            vec![changed(ONE, TWO), same("src/b.rs", USE)],
        ),
        (
            "used in base, another edit",
            vec![
                changed(ONE, TWO),
                file("src/b.rs", &grown, &grown, &grown.replace("two", "three")),
            ],
        ),
        ("fits the new type", used(&fixed)),
        ("never fitted", imported("fn b(s: S<i32, u8, u8>) {}\n")),
        (
            "both sides changed it",
            vec![file("src/a.rs", ONE, TWO, TWO), new("src/b.rs", USE)],
        ),
    ]);
}

#[test]
fn a_use_the_changing_side_fixed_is_no_old_use() {
    let fixed = USE.replace("S<i32>", "S<i32, u8>");
    let files = [used(USE), vec![file("src/c.rs", USE, &fixed, USE)]].concat();
    assert_found("fixed", &files, "src/b.rs", SECOND, "S<i32>");
}

// ---------------------------------------------------------------- Unclear

#[test]
fn an_unclear_type_is_not_reported() {
    let under = |line: &str| {
        let a = changed(&format!("{line}\n{ONE}"), &format!("{line}\n{TWO}"));
        vec![a, new("src/b.rs", USE)]
    };
    let root = |text: &str| [used(USE), vec![same("src/lib.rs", text)]].concat();
    let twice = format!("mod old {{\n    pub struct S<T>(pub T);\n}}\n{ONE}");
    no_finding(vec![
        ("cfg", under("#[cfg(unix)]")),
        ("unknown macro", under("#[rewrite]")),
        (
            "two definitions",
            vec![
                changed(&twice, &twice.replace(ONE, TWO)),
                new("src/b.rs", USE),
            ],
        ),
        ("another file's", root("pub struct S<T>(T);\n")),
        ("#[path]", root("#[path = \"z.rs\"]\nmod a;\nmod b;\n")),
        (
            "cfg on a parameter",
            vec![
                changed(ONE, "pub struct S<T, #[cfg(unix)] U>(pub T, pub U);\n"),
                new("src/b.rs", USE),
            ],
        ),
    ]);
    assert_found("derive", &under("#[derive(Clone)]"), "src/b.rs", SECOND, "S<i32>");
}

#[test]
fn a_file_that_cannot_be_read_hides_only_what_it_may_change() {
    let with = |text: &str| [used(USE), vec![same("src/c.rs", text)]].concat();
    for text in [
        "pub struct S<T>(T); fn (\n",
        "use crate::a::S; fn b(s: S<i32>) {} fn (\n",
        "#[path = \"z.rs\"] mod a; fn (\n",
    ] {
        for side in SIDES {
            assert_eq!(findings(&with(text), side), [], "{text} ({side:?})");
        }
    }
    for side in SIDES {
        assert_eq!(findings(&with("fn (\n"), side).len(), 1, "{side:?}");
    }
}
