//! A Rust trait method whose `self` reference or return type one side changes,
//! and an `impl` the other side writes for the old one (bead yonk-1lp83.147).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// trait and on the side that adds the impl.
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

/// Every finding, of any kind, when `side` changes the trait.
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

/// Check git's merged text in both side orders: exactly the findings on `symbol`
/// in `path` with these messages, written for a trait that ours changed.
fn assert_messages(name: &str, files: &[File], path: &str, symbol: &str, messages: &[&str]) {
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
                symbol: symbol.into(),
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
            "{name} ({side:?} changed the trait)"
        );
    }
}

/// A trait `I` with `item` after `head`.
fn trait_of(head: &str, item: &str) -> String {
    format!("{head}trait I {{\n    {item}\n}}\n\nfn pad() {{\n    one();\n    two();\n}}\n")
}

/// An impl of `I` with the method `item`.
fn impl_of(item: &str) -> String {
    format!("\nstruct T;\n\nimpl I for T {{\n    {item}\n}}\n")
}

/// `x.rs`: `base` with `old` replaced by `new` on one side, and with `added` at
/// the end on the other.
fn file(base: &str, old: &str, new: &str, added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path: "x.rs",
        base: base.to_string(),
        changed: base.replacen(old, new, 1),
        implementing: format!("{base}{added}"),
    }
}

/// A trait after `head` whose method goes from `old` to `new`, and an impl
/// with `imp`.
fn case(head: &str, old: &str, new: &str, imp: &str) -> Vec<File> {
    vec![file(&trait_of(head, old), old, new, &impl_of(imp))]
}

/// One finding: `I::a` `what` changed, and the impl has `found`.
fn reported(name: &str, files: &[File], what: &str, found: &str) {
    let message = format!("`I::a` {what} since ours, but `impl I for T` from theirs {found}");
    assert_messages(name, files, "x.rs", "I", &[&message]);
}

fn none(name: &str, files: &[File]) {
    assert_messages(name, files, "x.rs", "I", &[]);
}

/// The files of the bead's cases, with the trait's method going from `old` to
/// `new`.
fn bead(old: &str, new: &str) -> Vec<File> {
    let lib = "mod a;\nmod b;\n\npub fn all() {\n    a::keep();\n    b::keep();\n}\n";
    let a = |sig: &str| format!("pub trait T {{\n    {sig};\n}}\n\npub fn keep() {{}}\n");
    let b = |added: &str| {
        format!("use crate::a::T;\n\npub fn f<X: T>(_x: X) {{}}\n\n{added}pub fn keep() {{}}\n")
    };
    let imp =
        "pub struct P;\n\nimpl T for P {\n    fn run(&self) -> i32 {\n        1\n    }\n}\n\n";
    vec![
        File {
            path: "src/lib.rs",
            base: lib.into(),
            changed: lib.into(),
            implementing: lib.into(),
        },
        File {
            path: "src/a.rs",
            base: a(old),
            changed: a(new),
            implementing: a(old),
        },
        File {
            path: "src/b.rs",
            base: b(""),
            changed: b(""),
            implementing: b(imp),
        },
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    let old = "fn run(&self) -> i32";
    assert_messages(
        "impl-mutself",
        &bead(old, "fn run(&mut self) -> i32"),
        "src/b.rs",
        "T",
        &[
            "`T::run` takes `&mut self` since ours, but `impl T for P` from theirs \
           defines it with `&self` (line 8)",
        ],
    );
    assert_messages(
        "impl-return",
        &bead(old, "fn run(&self) -> String"),
        "src/b.rs",
        "T",
        &["`T::run` returns `String` since ours, but `impl T for P` from theirs \
           returns `i32` (line 8)"],
    );
}

#[test]
fn another_receiver_is_reported() {
    for (old, new, imp) in [
        ("&mut self", "&self", "&mut self"),
        ("self", "&self", "self"),
        ("self", "&self", "mut self"),
        ("&self", "self", "&self"),
        ("&'a self", "&'a mut self", "&'b self"),
    ] {
        let sig = |s: &str| {
            let generics = if s.contains("'b") {
                "<'b>"
            } else if s.contains("'a") {
                "<'a>"
            } else {
                ""
            };
            format!("fn a{generics}({s})")
        };
        let files = case(
            "",
            &format!("{};", sig(old)),
            &format!("{};", sig(new)),
            &format!("{} {{}}", sig(imp)),
        );
        let shown = |s: &str| {
            s.replace("mut self", if s.starts_with('&') { "mut self" } else { "self" })
                .replace("'a ", "")
                .replace("'b ", "")
        };
        reported(
            &format!("{old} to {new}"),
            &files,
            &format!("takes `{}`", shown(new)),
            &format!("defines it with `{}` (line 13)", shown(imp)),
        );
    }
}

/// Files whose `I::a` goes from returning `old` to `new`; an empty type is none.
fn returning(head: &str, old: &str, new: &str) -> Vec<File> {
    let sig = |ty: &str| {
        let arrow = if ty.is_empty() { "" } else { " -> " };
        format!("fn a(&self){arrow}{ty}")
    };
    case(
        head,
        &format!("{};", sig(old)),
        &format!("{};", sig(new)),
        &format!("{} {{ todo!() }}", sig(old)),
    )
}

#[test]
fn another_return_type_is_reported() {
    for (old, new) in [
        ("", "u8"),
        ("()", "u8"),
        ("u8", "()"),
        ("Option<i32>", "Option<u8>"),
        ("Option<Foo>", "Result<Foo, Bar>"),
        ("Result<u8, Foo>", "Result<u16, Bar>"),
        ("&str", "String"),
        ("&u8", "&mut u8"),
        ("Vec<&str>", "Vec<String>"),
        ("Box<dyn Foo>", "Vec<u8>"),
    ] {
        let shown = if old.is_empty() { "()" } else { old };
        reported(
            &format!("{old:?} to {new:?}"),
            &returning("", old, new),
            &format!("returns `{new}`"),
            &format!("returns `{shown}` (line 13)"),
        );
    }
    reported(
        "a type on two lines",
        &returning("", "u8", "Result<\n        u8,\n        u16>"),
        "returns `Result< u8, u16>`",
        "returns `u8` (line 15)",
    );
}

#[test]
fn a_method_with_a_default_or_two_changes_is_reported_once() {
    reported(
        "default overridden",
        &case(
            "",
            "fn a(&self) -> u8 { 1 }",
            "fn a(&self) -> u16 { 1 }",
            "fn a(&self) -> u8 { 2 }",
        ),
        "returns `u16`",
        "returns `u8` (line 13)",
    );
    reported(
        "receiver and return type",
        &case(
            "",
            "fn a(&self) -> u8;",
            "fn a(&mut self) -> u16;",
            "fn a(&self) -> u8 { 2 }",
        ),
        "takes `&mut self`",
        "defines it with `&self` (line 13)",
    );
    reported(
        "typed self on both sides",
        &case(
            "",
            "fn a(self: Box<Self>) -> u8;",
            "fn a(self: Box<Self>) -> u16;",
            "fn a(self: Box<Self>) -> u8 { 2 }",
        ),
        "returns `u16`",
        "returns `u8` (line 13)",
    );
}

#[test]
fn a_return_type_that_may_be_the_same_is_not_reported() {
    for (head, old, new) in [
        ("type Out = i32;\n", "i32", "Out"),
        ("", "i32", "Self"),
        ("", "i32", "Self::Out"),
        ("", "i32", "io::Result<i32>"),
        ("use other::Foo;\n", "i32", "Foo"),
        ("", "Foo", "m::Foo"),
        ("", "Vec<i32>", "impl Iterator<Item = i32>"),
        ("", "Vec<i32>", "Vec<impl Copy>"),
        ("", "Box<dyn Foo>", "Box<dyn Bar>"),
        ("", "Vec<u8>", "Vec<u8, Global>"),
        ("", "&str", "&'static str"),
        ("", "", "()"),
        ("", "u8", "!"),
        ("", "u8", "(u8, u8)"),
        ("", "&str", "&[u8]"),
        // The names of the prelude, bound to something else.
        ("type String = i32;\n", "i32", "String"),
        ("type Result<T, E> = Option<T>;\n", "Option<u8>", "Result<u8, u8>"),
        ("use m::Foo as String;\n", "i32", "String"),
        ("use m::{String, Foo};\n", "i32", "String"),
        ("use m::*;\n", "i32", "String"),
        ("use super::*;\n", "i32", "String"),
        ("use m::*;\n", "i32", "Vec<u8>"),
    ] {
        none(&format!("{head}{old} to {new}"), &returning(head, old, new));
    }
    // A glob hides no primitive type.
    reported(
        "glob and primitives",
        &returning("use m::*;\n", "i32", "u8"),
        "returns `u8`",
        "returns `i32` (line 14)",
    );
}

/// The names count in the file they are written in.
#[test]
fn names_bound_again_in_either_file_are_not_reported() {
    let new = "fn run(&self) -> String";
    for (name, file, found) in [("trait", 1, false), ("impl", 2, true)] {
        let mut files = bead("fn run(&self) -> i32", new);
        let f = &mut files[file];
        for s in [&mut f.base, &mut f.changed, &mut f.implementing] {
            s.push_str("\npub type String = i32;\n");
        }
        // `i32` in the impl's file still means `i32`.
        let message = "`T::run` returns `String` since ours, but `impl T for P` from theirs \
                       returns `i32` (line 8)";
        let want: &[&str] = if found { &[message] } else { &[] };
        assert_messages(name, &files, "src/b.rs", "T", want);
    }
    let swapped = |s: &String| s.replace("i32", "String");
    let mut files = bead("fn run(&self) -> i32", "fn run(&self) -> u8");
    for f in &mut files {
        f.base = swapped(&f.base);
        f.changed = swapped(&f.changed);
        f.implementing = swapped(&f.implementing);
    }
    let f = &mut files[2];
    for s in [&mut f.base, &mut f.changed, &mut f.implementing] {
        s.push_str("\npub type String = u8;\n");
    }
    assert_messages("impl's old type", &files, "src/b.rs", "T", &[]);
}

#[test]
fn an_inline_module_sees_its_own_file_through_super() {
    let imp = "\nmod m {\n    use super::*;\n\n    struct T;\n\n    impl I for T {\n        \
               fn a(&self) -> u8 { 1 }\n    }\n}\n";
    let base = trait_of("", "fn a(&self) -> u8;");
    reported(
        "use super::*",
        &[file(&base, "-> u8", "-> String", imp)],
        "returns `String`",
        "returns `u8` (line 16)",
    );
}

#[test]
fn a_generic_trait_or_impl_is_not_reported() {
    let generic = |old: &str, new: &str, imp: &str, head: &str| {
        let base = trait_of("", old).replace("trait I", "trait I<X>");
        vec![file(&base, old, new, &impl_of(imp).replace("impl I", head))]
    };
    none(
        "returns X",
        &generic(
            "fn a(&self) -> i32;",
            "fn a(&self) -> X;",
            "fn a(&self) -> i32 { 1 }",
            "impl I<i32>",
        ),
    );
    none(
        "returns Option<X>",
        &generic(
            "fn a(&self) -> Option<i32>;",
            "fn a(&self) -> Option<X>;",
            "fn a(&self) -> Option<i32> { None }",
            "impl I<i32>",
        ),
    );
    none(
        "impl returns X",
        &generic(
            "fn a(&self) -> X;",
            "fn a(&self) -> i32;",
            "fn a(&self) -> X { todo!() }",
            "impl<X> I<X>",
        ),
    );
    none(
        "a parameter named like a type",
        &case(
            "",
            "fn a<String>(&self) -> i32;",
            "fn a<String>(&self) -> String;",
            "fn a<String>(&self) -> i32 { 1 }",
        ),
    );
}

#[test]
fn an_unclear_method_is_not_reported() {
    for (name, old, new, imp) in [
        ("typed self", "fn a(&self);", "fn a(self: &mut Self);", "fn a(&self) {}"),
        ("typed self in the impl", "fn a(&self);", "fn a(&mut self);", "fn a(self: &Self) {}"),
        (
            "async fn",
            "async fn a(&self) -> u8;",
            "async fn a(&self) -> u16;",
            "async fn a(&self) -> u8 { 1 }",
        ),
        (
            "made async",
            "fn a(&self) -> u8;",
            "async fn a(&self) -> u8;",
            "fn a(&self) -> u8 { 1 }",
        ),
        (
            "#[cfg] in the trait",
            "#[cfg(unix)]\n    fn a(&self);",
            "#[cfg(unix)]\n    fn a(&mut self);",
            "fn a(&self) {}",
        ),
        (
            "#[cfg] in the impl",
            "fn a(&self);",
            "fn a(&mut self);",
            "#[cfg(unix)]\n    fn a(&self) {}",
        ),
        (
            "where Self: Sized",
            "fn a(&self) -> u8 where Self: Sized;",
            "fn a(&self) -> u16 where Self: Sized;",
            "fn a(&self) -> u8 { 1 }",
        ),
        ("lifetime only", "fn a(&self);", "fn a(&'static self);", "fn a(&self) {}"),
        // Never fit the trait, whoever changed it.
        ("another type", "fn a(&self) -> u8;", "fn a(&self) -> u16;", "fn a(&self) -> u32 { 1 }"),
        ("another self", "fn a(&self);", "fn a(&mut self);", "fn a(self) {}"),
    ] {
        none(name, &case("", old, new, imp));
    }
}

#[test]
fn a_mismatch_the_merge_did_not_cause_is_not_reported() {
    for (old, new, imp) in [
        ("fn a(&self);", "fn a(&mut self);", "fn a(&self) {}"),
        ("fn a(&self) -> u8;", "fn a(&self) -> u16;", "fn a(&self) -> u8 { 1 }"),
    ] {
        let base = trait_of("", old);
        let added = impl_of(imp);
        let f = |base: &str, changed: String, implementing: String| File {
            path: "x.rs",
            base: base.to_string(),
            changed,
            implementing,
        };
        let trait_changed = base.replacen(old, new, 1);
        let same_side = format!("{trait_changed}{added}");
        none("one side did both", &[f(&base, same_side.clone(), base.clone())]);
        none("both sides changed the trait", &[f(&base, trait_changed.clone(), same_side.clone())]);
        none("in base", &[f(&same_side, same_side.clone(), format!("{same_side}\nfn n() {{}}\n"))]);

        // An older impl that never fit, and a new one.
        let bad = impl_of(&imp.replace("&self", "self").replace("u8", "u32")).replace('T', "Old");
        none("another bad impl in base", &[file(&format!("{base}{bad}"), old, new, &added)]);
        // An impl of base that the trait's side forgot.
        let with_old = format!("{base}{}", added.replace('T', "Old"));
        none("broken on the trait's side", &[file(&with_old, old, new, &added)]);

        // Whoever resolved the merge fixed the impl.
        let files = [file(&base, old, new, &added)];
        let text = merged("resolved", &files[0]);
        let method = new.trim_end_matches(';');
        let fixed = text.replace(imp, &format!("{method} {{ todo!() }}"));
        assert_ne!(fixed, text);
        for side in SIDES {
            assert_eq!(findings(&files, std::slice::from_ref(&fixed), side), []);
        }
    }
}

#[test]
fn a_type_nested_very_deep_does_not_panic() {
    let deep = format!("{}u8", "& ".repeat(500));
    for (old, new) in [(deep.as_str(), "u8"), ("u8", deep.as_str())] {
        let files = returning("", old, new);
        let merged = [merged("deep", &files[0])];
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side).len(), 1);
        }
    }
    let one_more = format!("& {deep}");
    none("both deep", &returning("", &deep, &one_more));
}

/// A signature that was wrong before the merge says nothing about the items an
/// impl lacks or the parameters it takes.
#[test]
fn an_old_mismatch_does_not_hide_an_older_kind_of_finding() {
    let old = "fn a(&self);\n    fn c(&self) -> u8;";
    let bad = "fn a(&self) {}\n    fn c(&self) -> u16 { 1 }";
    let good = "fn a(&self) {}\n    fn c(&self) -> u8 { 1 }";
    let old_impl = impl_of(&format!("{bad}\n    fn b(&self) {{}}")).replace('T', "Old");
    // `b` is no item of the trait in base; its impl there is wrong anyway.
    let base = format!("{}{old_impl}", trait_of("", old));
    let missing = file(
        &base,
        "fn a(&self);",
        "fn a(&self);\n    fn b(&self);",
        &impl_of(good),
    );
    assert_messages(
        "missing item",
        &[missing],
        "x.rs",
        "I",
        &["`I` requires `b` since ours, but `impl I for T` from theirs doesn't define it"],
    );

    // The trait's side updates the old impl's parameters, not its return type.
    let base = format!("{}{}", trait_of("", old), impl_of(bad).replace('T', "Old"));
    let count = File {
        path: "x.rs",
        changed: base.replace("fn a(&self)", "fn a(&self, x: i32)"),
        implementing: format!("{base}{}", impl_of(good)),
        base,
    };
    assert_messages(
        "parameter count",
        &[count],
        "x.rs",
        "I",
        &[
            "`I::a` takes `self` and 1 parameter since ours, but `impl I for T` from theirs \
           defines it with `self` and 0 parameters (line 21)",
        ],
    );
}

/// Each method of an impl is judged on its own.
#[test]
fn a_signature_is_reported_next_to_other_faults() {
    let files = case(
        "",
        "fn a(&self);\n    fn c(&self) -> u8;",
        "fn a(&self, x: i32);\n    fn c(&mut self) -> u8;",
        "fn a(&self) {}\n    fn c(&self) -> u8 { 1 }",
    );
    assert_messages(
        "count and receiver",
        &files,
        "x.rs",
        "I",
        &[
            "`I::a` takes `self` and 1 parameter since ours, but `impl I for T` from theirs \
             defines it with `self` and 0 parameters (line 14)",
            "`I::c` takes `&mut self` since ours, but `impl I for T` from theirs \
             defines it with `&self` (line 15)",
        ],
    );
}
