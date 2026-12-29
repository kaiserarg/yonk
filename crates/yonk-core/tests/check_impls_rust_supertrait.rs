//! A supertrait that one side adds to a Rust trait, and an `impl` the other side
//! writes for a new type that lacks it (bead yonk-1lp83.322).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that adds the
/// supertrait and on the side that adds the impl.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changed: String,
    implementing: String,
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.changed, &f.implementing);
    assert_eq!(text, merge(&f.implementing, &f.changed), "{name}");
    text
}

/// Every finding, of any kind, when `side` adds the supertrait.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.changed, &f.implementing),
                MergeSide::Theirs => (&f.implementing, &f.changed),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

/// Check git's merged text in both side orders: exactly the findings on `T` in
/// `path` with these messages, written for a supertrait that ours added.
fn assert_messages(name: &str, files: &[File], path: &str, messages: &[&str]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changed, &f.implementing, m] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in SIDES {
        let want: Vec<Finding> = messages
            .iter()
            .map(|m| Finding {
                path: Some(path.into()),
                kind: FindingKind::MissingField,
                symbol: "T".into(),
                side: Some(side),
                message: match side {
                    MergeSide::Ours => m.to_string(),
                    MergeSide::Theirs => m
                        .replace("since ours", "since theirs")
                        .replace("from theirs", "from ours"),
                },
            })
            .collect();
        assert_eq!(
            findings(files, &merged, side),
            want,
            "{name} ({side:?} added the supertrait)"
        );
    }
}

fn none(name: &str, files: &[File]) {
    assert_messages(name, files, "src/u.rs", &[]);
}

/// A file that `changed` and `implementing` leave as it is.
fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        changed: text.into(),
        implementing: text.into(),
    }
}

const MAIN: &str = "mod a;\nmod u;\nfn main() {}\n";
const U: &str = "pub fn z() {}\n";
const IMPL: &str = "impl crate::a::T for S {\n    fn n(&self) -> u32 {\n        1\n    }\n}\n";
const S: &str = "pub struct S;\n";

/// `src/a.rs`: the trait, with `bounds` (`: Debug`), after `head`.
fn trait_file(head: &str, bounds: &str) -> String {
    format!("{head}pub trait T{bounds} {{\n    fn n(&self) -> u32;\n}}\n")
}

/// `T` after `head` going from bounds `old` to `new`, and `added` at the end of
/// `src/u.rs`.
fn case(head: &str, old: &str, new: &str, added: &str) -> Vec<File> {
    vec![
        same("src/main.rs", MAIN),
        File {
            path: "src/a.rs",
            base: trait_file(head, old),
            changed: trait_file(head, new),
            implementing: trait_file(head, old),
        },
        File {
            path: "src/u.rs",
            base: U.into(),
            changed: U.into(),
            implementing: format!("{U}\n{added}"),
        },
    ]
}

/// The first case with `item` in place of `struct S;` and its impl.
fn debug_case(item: &str) -> Vec<File> {
    case("", "", ": std::fmt::Debug", item)
}

/// The local supertrait's case, with `more` beside it in `src/a.rs`.
fn local_case(more: &str, added: &str) -> Vec<File> {
    case(&format!("pub trait B {{}}\n{more}\n"), "", ": B", added)
}

/// `S` and its impl.
fn s() -> String {
    format!("{S}\n{IMPL}")
}

fn message(supers: &str, header: &str) -> String {
    let (what, them) = if supers.contains(',') {
        ("supertraits", "them")
    } else {
        ("a supertrait", "it")
    };
    format!(
        "`T` requires {supers} as {what} since ours, but `{header}` from theirs is for a \
         type that doesn't implement {them}"
    )
}

/// One finding on the impl for `S`, which lacks `supers`.
fn reported(name: &str, files: &[File], supers: &str) {
    let message = message(supers, "impl crate::a::T for S");
    assert_messages(name, files, "src/u.rs", &[&message]);
}

#[test]
fn the_beads_cases_are_reported_once() {
    reported("rs-supertrait", &debug_case(&s()), "`Debug`");

    let e = "pub enum E {\n    A,\n}\n\n".to_string() + &IMPL.replace("for S", "for E");
    assert_messages(
        "rs-super-debug-enum",
        &case("", "", ": Clone", &e),
        "src/u.rs",
        &[&message("`Clone`", "impl crate::a::T for E")],
    );

    let imported = format!("use crate::a::T;\n\n{S}\n{}", IMPL.replace("crate::a::", ""));
    assert_messages(
        "rs-super-local",
        &case("pub trait B {}\n\n", "", ": B", &imported),
        "src/u.rs",
        &[&message("`B`", "impl T for S")],
    );
}

#[test]
fn every_clear_spelling_is_reported() {
    for (head, old, new, supers) in [
        ("use std::fmt::Debug;\n", "", ": Debug", "`Debug`"),
        ("use std::fmt;\n", "", ": fmt::Debug", "`Debug`"),
        ("use std::fmt::{self, Display};\n", "", ": fmt::Debug", "`Debug`"),
        ("use std::{fmt::Debug, rc::Rc};\n", "", ": Debug", "`Debug`"),
        ("", "", ": ::core::hash::Hash", "`Hash`"),
        ("", "", ": Default", "`Default`"),
        ("", "", ": PartialEq", "`PartialEq`"),
        ("", "", ": Copy + Clone", "`Copy`, `Clone`"),
        ("", "", ": std::fmt::Debug + Clone", "`Debug`, `Clone`"),
        ("", ": Send", ": Send + Clone", "`Clone`"),
        ("", ": 'static", ": 'static + Clone", "`Clone`"),
        // What can't be judged says nothing about the rest.
        ("", "", ": Clone + Send + Into<u32>", "`Clone`"),
    ] {
        let name = format!("{head}{old} to {new}");
        reported(&name, &case(head, old, new, &s()), supers);
    }
    reported("own module", &local_case("", &s()), "`B`");
}

#[test]
fn every_type_without_the_supertrait_is_reported() {
    for item in [
        "pub union S {\n    a: u32,\n}\n",
        "#[derive(Clone, Default)]\n#[repr(C)]\n/// Doc.\npub struct S(u32);\n",
        "#[derive(serde::Serialize)]\n#[serde(transparent)]\npub struct S(u32);\n",
        "pub struct S;\n\nimpl S {\n    fn m() {\n        println!(\"S {}\", 1);\n    }\n}\n",
        "pub struct S;\n\nimpl Drop for S {\n    fn drop(&mut self) {}\n}\n",
        "pub struct S;\n\nimpl Clone for S {\n    fn clone(&self) -> S {\n        S\n    }\n}\n",
        // Of another type.
        "pub struct S;\n#[derive(Debug)]\npub struct Other;\n",
    ] {
        reported(item, &debug_case(&format!("{item}\n{IMPL}")), "`Debug`");
    }
}

#[test]
fn an_old_supertrait_that_the_type_has_changes_nothing() {
    let files = |derive: &str| {
        let added = format!("{derive}{}", s());
        case("", ": std::fmt::Debug", ": std::fmt::Debug + Clone", &added)
    };
    reported("derived", &files("#[derive(Debug)]\n"), "`Clone`");
    none("broken on its own side", &files(""));
}

#[test]
fn a_trait_and_type_in_one_file_or_module_are_reported() {
    for (open, close) in [("", ""), ("mod m {\n", "}\n")] {
        let text = |bounds: &str, added: &str| {
            format!("{open}{}\nfn pad() {{\n    one();\n}}\n{added}{close}", trait_file("", bounds))
        };
        let added = format!("\n{S}\n{}", IMPL.replace("crate::a::", ""));
        let file = File {
            path: "src/u.rs",
            base: text("", ""),
            changed: text(": Clone", ""),
            implementing: text("", &added),
        };
        let want = message("`Clone`", "impl T for S");
        assert_messages("together", &[file], "src/u.rs", &[&want]);
    }
}

#[test]
fn a_type_that_has_or_may_have_the_supertrait_is_not_reported() {
    let debug = "impl std::fmt::Debug for S {}\n";
    for item in [
        "#[derive(Debug)]\npub struct S;\n".to_string(),
        "#[derive(Clone, std::fmt::Debug)]\npub struct S;\n".into(),
        "#[derive(derive_more::Debug)]\npub struct S;\n".into(),
        "#[cfg_attr(test, derive(Debug))]\npub struct S;\n".into(),
        "#[derive(Derivative)]\n#[derivative(Debug)]\npub struct S;\n".into(),
        "#[derive(Educe)]\npub struct S;\n".into(),
        "#[model]\npub struct S;\n".into(),
        format!("{S}\n{debug}"),
        format!("{S}\nuse std::fmt::Debug as D;\nimpl D for S {{}}\n"),
        format!("{S}\nuse crate::x::Dbg;\nimpl Dbg for S {{}}\n"),
        format!("{S}\ntype Alias = S;\nimpl std::fmt::Debug for Alias {{}}\n"),
        format!("{S}\nfn f() {{\n    {debug}}}\n"),
        format!("{S}\nimpl std::fmt::Debug for <X as Y>::Z {{}}\n"),
        format!("{S}\n#[cfg(unix)]\n{debug}"),
        format!("{S}\n#[pymethods]\nimpl S {{}}\n"),
        format!("{S}\nimpl_debug!(S);\n"),
        format!("{S}\nmacro_rules! m {{\n    () => {{ impl std::fmt::Debug for S {{}} }};\n}}\nm!();\n"),
        format!("{S}\nfn f() {{\n    impl_debug!(S);\n}}\n"),
        format!("{S}\n#[debug_for(S)]\nfn f() {{}}\n"),
        format!("{S}\ninclude!(\"s.rs\");\n"),
    ] {
        none(&item, &debug_case(&format!("{item}\n{IMPL}")));
    }
    // In another file.
    for text in [
        "use crate::u::S;\nimpl std::fmt::Debug for S {}\n",
        "use crate::u::S as Q;\nimpl std::fmt::Debug for Q {}\n",
    ] {
        let mut files = debug_case(&s());
        files.push(File {
            path: "src/w.rs",
            base: String::new(),
            changed: String::new(),
            implementing: text.into(),
        });
        none(text, &files);
    }
}

#[test]
fn a_local_supertrait_that_may_be_implemented_is_not_reported() {
    for more in [
        "impl<X> B for X {}\n",
        "impl<X: Copy> B for X {}\n",
        "impl<X> B for Vec<X> {}\n",
        "blanket!(B);\n",
        "macro_rules! b {\n    ($t:ty) => { impl B for $t {} };\n}\n",
        "impl B for ty!() {}\n",
    ] {
        none(more, &local_case(more, &s()));
    }
    for more in ["impl crate::a::B for S {}\n", "crate::b!(S);\n"] {
        none(more, &local_case("", &format!("{}\n{more}", s())));
    }
}

#[test]
fn a_supertrait_that_is_not_known_is_not_reported() {
    for (head, bounds) in [
        // Not declared in the merge, or unclear which one it is.
        ("use other::B;\n", ": B"),
        ("", ": other::B"),
        ("", ": std::fmt::Display"),
        ("pub trait B<X> {}\n", ": B<u32>"),
        ("pub trait B<X = u32> {}\n", ": B"),
        ("pub trait B {}\nmod m {\n    pub trait B {}\n}\n", ": B"),
        ("#[blanket]\npub trait B {}\n", ": B"),
        ("#[cfg(unix)]\npub trait B {}\n", ": B"),
        ("#[cfg(unix)]\nmod m {\n    pub trait B {}\n}\n", ": m::B"),
        // Auto traits, `Sized` and lifetimes.
        ("", ": Send"),
        ("", ": Sync"),
        ("", ": Send + Sync + 'static"),
        ("", ": Sized"),
        ("", ": std::marker::Unpin"),
        // With arguments.
        ("", ": PartialEq<u32>"),
        ("", ": for<'a> Into<&'a u32>"),
        // Another trait of that name.
        ("use other::Debug;\n", ": Debug"),
        ("use other::Thing as Debug;\n", ": Debug"),
        ("use other::Clone;\n", ": Clone"),
        ("use other::*;\n", ": Clone"),
        ("use other::fmt;\n", ": fmt::Debug"),
        ("use std::fmt::Display;\n", ": fmt::Debug"),
        ("mod fmt {}\n", ": fmt::Debug"),
        ("mod std {}\n", ": std::fmt::Debug"),
        ("", ": ::fmt::Debug"),
    ] {
        let name = format!("{head}{bounds}");
        none(&name, &case(head, "", bounds, &s()));
    }
}

#[test]
fn an_old_supertrait_that_may_imply_the_new_one_is_not_reported() {
    for (head, old, new) in [
        ("", ": Copy", ": Copy + Clone"),
        ("", ": Eq", ": Eq + PartialEq"),
        ("", ": other::B", ": other::B + Clone"),
        ("use other::Debug;\n", ": Debug", ": Debug + Clone"),
        ("", " where Self: Clone", ": Clone where Self: Clone"),
        ("", ": Clone", ": std::clone::Clone"),
    ] {
        let name = format!("{head}{old} to {new}");
        none(&name, &case(head, old, new, &s()));
    }
}

/// `new` in place of `old` in every version of the file.
fn replace(f: &mut File, old: &str, new: &str) {
    assert!(f.implementing.contains(old));
    for s in [&mut f.base, &mut f.changed, &mut f.implementing] {
        *s = s.replace(old, new);
    }
}

/// `head` before every version of the file.
fn prepend(f: &mut File, head: &str) {
    for s in [&mut f.base, &mut f.changed, &mut f.implementing] {
        s.insert_str(0, head);
    }
}

#[test]
fn code_under_a_cfg_or_an_unknown_attribute_is_not_reported() {
    for attr in ["#[cfg(unix)]", "#[extend]"] {
        let mut files = debug_case(&s());
        replace(&mut files[1], "pub trait T", &format!("{attr}\npub trait T"));
        none(&format!("{attr} on T"), &files);
        for at in ["pub struct S", "impl crate"] {
            let mut files = debug_case(&s());
            replace(&mut files[2], at, &format!("{attr}\n{at}"));
            none(&format!("{attr} on {at}"), &files);
        }
        let module = format!("{attr}\nmod m {{\n{}}}\n", s());
        none(&format!("{attr} on a module"), &debug_case(&module));
    }
    let plain = format!("mod m {{\n{}}}\n", s());
    reported("a module", &debug_case(&plain), "`Debug`");
    for (file, module) in [(1, "mod a;"), (2, "mod u;")] {
        let mut files = debug_case(&s());
        replace(&mut files[0], module, &format!("#[cfg(unix)]\n{module}"));
        none(&format!("cfg on {module}"), &files);
        let mut files = debug_case(&s());
        prepend(&mut files[file], "#![cfg(unix)]\n");
        none(&format!("cfg in the file of {module}"), &files);
    }
}

#[test]
fn a_type_that_is_not_surely_new_is_not_reported() {
    // Not in the merge.
    none("imported", &debug_case(&format!("use crate::w::S;\n\n{IMPL}")));
    none("a path", &debug_case(&IMPL.replace("for S", "for crate::w::S")));
    // Its impls may be in a file that no side changed.
    let mut files = debug_case(IMPL);
    prepend(&mut files[2], S);
    none("in base", &files);
    // Generic, or twice.
    let generic = "pub struct S<X>(X);\n".to_string() + &IMPL.replace("for S", "for S<u32>");
    none("generic", &debug_case(&generic));
    let twice = format!("{}\nmod m {{\n    pub struct S;\n}}\n", s());
    none("twice", &debug_case(&twice));
    // Another module's.
    let inner = format!("mod m {{\n    pub struct S;\n}}\nuse m::S;\n\n{IMPL}");
    none("in another module", &debug_case(&inner));
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let clean = debug_case(&s());
    let swap = |f: &File, changed: &str, implementing: &str| File {
        changed: changed.into(),
        implementing: implementing.into(),
        ..f.clone()
    };
    let (a, u) = (&clean[1], &clean[2]);

    let one_side = [
        clean[0].clone(),
        swap(a, &a.changed, &a.base),
        swap(u, &u.implementing, &u.base),
    ];
    none("one side did both", &one_side);
    let both = [
        clean[0].clone(),
        swap(a, &a.changed, &a.changed),
        u.clone(),
    ];
    none("both sides added the supertrait", &both);

    // An impl of base that the supertrait's side forgot.
    let old = "pub struct Old;\nimpl T for Old {\n    fn n(&self) -> u32 {\n        2\n    }\n}\n";
    none("the changing side was broken", &case(old, "", ": Clone", &s()));
    let fine = format!("#[derive(Clone)]\n{old}");
    reported("it was not", &case(&fine, "", ": Clone", &s()), "`Clone`");

    // Whoever resolved the merge fixed the type.
    let mut texts: Vec<String> = clean.iter().map(|f| merged("resolved", f)).collect();
    texts[2] = texts[2].replace(S, &format!("#[derive(Debug)]\n{S}"));
    for side in SIDES {
        assert_eq!(findings(&clean, &texts, side), []);
    }
}

#[test]
fn a_file_that_does_not_parse_may_hold_the_impl() {
    for (text, supers) in [
        ("impl Debug for S {", None),
        ("fn broken( {", Some("`Debug`")),
    ] {
        let mut files = debug_case(&s());
        files.push(same("src/s.rs.tmpl", text));
        let merged: Vec<String> = files.iter().map(|f| merged("opaque", f)).collect();
        for side in SIDES {
            let found = findings(&files, &merged, side);
            assert_eq!(found.len(), usize::from(supers.is_some()), "{text}: {found:?}");
        }
    }
}
