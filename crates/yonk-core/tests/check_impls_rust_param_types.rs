//! A Rust trait method with a parameter whose type one side changes, and an
//! `impl` the other side writes for the old one (bead yonk-1lp83.237).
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

/// A trait after `head` and an impl with `fn a(&self, x: _)`, whose type goes
/// from `old` to `new` in the trait.
fn taking(head: &str, old: &str, new: &str) -> Vec<File> {
    let sig = |ty: &str| format!("fn a(&self, x: {ty})");
    case(
        head,
        &format!("{};", sig(old)),
        &format!("{};", sig(new)),
        &format!("{} {{}}", sig(old)),
    )
}

/// The files of the bead's case, in `src` (elsewhere the module doesn't know
/// where `crate::` leads), with `in_trait` at the end of the trait's file
/// and `in_impl` at the end of the impl's, in every version.
fn bead(old: &str, new: &str, in_trait: &str, in_impl: &str) -> Vec<File> {
    let a = |ty: &str| {
        format!("pub trait T {{\n    fn load(&self, n: {ty}) -> bool;\n}}\n{in_trait}")
    };
    let b = |added: &str| format!("pub fn z() {{}}\n{added}{in_impl}");
    let imp = format!(
        "\npub struct S;\n\nimpl crate::a::T for S {{\n    fn load(&self, n: {old}) -> bool {{\n        \
         n > 0\n    }}\n}}\n"
    );
    let lib = "pub mod a;\npub mod b;\n";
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
            implementing: b(&imp),
        },
    ]
}

const BEAD: &str = "`T::load` takes `u64` as parameter 1 since ours, but `impl crate::a::T for S` \
                    from theirs takes `u32` (line 6)";

#[test]
fn the_beads_case_is_reported_once() {
    let files = bead("u32", "u64", "", "");
    assert_messages("rust-impl-param-type", &files, "src/b.rs", "T", &[BEAD]);
}

#[test]
fn another_type_is_reported() {
    for (old, new) in [
        ("i32", "u8"),
        ("&str", "String"),
        ("&u8", "&mut u8"),
        ("Option<i32>", "Option<u8>"),
        ("()", "u8"),
        ("Vec<&str>", "Vec<String>"),
        ("Box<dyn Foo>", "Vec<u8>"),
    ] {
        reported(
            &format!("{old} to {new}"),
            &taking("", old, new),
            &format!("takes `{new}` as parameter 1"),
            &format!("takes `{old}` (line 13)"),
        );
    }
}

#[test]
fn the_first_type_that_differs_is_reported_whatever_the_method() {
    for (name, old, new, imp, what, found) in [
        (
            "second parameter",
            "fn a(&self, x: u8, y: u32);",
            "fn a(&self, x: u8, y: u64);",
            "fn a(&self, x: u8, y: u32) {}",
            "takes `u64` as parameter 2",
            "takes `u32`",
        ),
        (
            "two parameters",
            "fn a(&self, x: u8, y: u32);",
            "fn a(&self, x: u16, y: u64);",
            "fn a(&self, x: u8, y: u32) {}",
            "takes `u16` as parameter 1",
            "takes `u8`",
        ),
        (
            "mut",
            "fn a(&self, n: u32);",
            "fn a(&self, n: u64);",
            "fn a(&self, mut n: u32) {}",
            "takes `u64` as parameter 1",
            "takes `u32`",
        ),
        (
            "another name",
            "fn a(&self, n: u32);",
            "fn a(&self, n: u64);",
            "fn a(&self, _: u32) {}",
            "takes `u64` as parameter 1",
            "takes `u32`",
        ),
        (
            "no self",
            "fn a(n: u32);",
            "fn a(n: u64);",
            "fn a(n: u32) {}",
            "takes `u64` as parameter 1",
            "takes `u32`",
        ),
        (
            "typed self",
            "fn a(self: Box<Self>, n: u32);",
            "fn a(self: Box<Self>, n: u64);",
            "fn a(self: Box<Self>, n: u32) {}",
            "takes `u64` as parameter 1",
            "takes `u32`",
        ),
        (
            "async fn",
            "async fn a(&self, n: u32) -> u8;",
            "async fn a(&self, n: u64) -> u8;",
            "async fn a(&self, n: u32) -> u8 { 1 }",
            "takes `u64` as parameter 1",
            "takes `u32`",
        ),
        (
            "default overridden",
            "fn a(&self, n: u32) {}",
            "fn a(&self, n: u64) {}",
            "fn a(&self, n: u32) { one() }",
            "takes `u64` as parameter 1",
            "takes `u32`",
        ),
        (
            "return type too",
            "fn a(&self, n: u32) -> u8;",
            "fn a(&self, n: u64) -> u16;",
            "fn a(&self, n: u32) -> u8 { 1 }",
            "returns `u16`",
            "returns `u8`",
        ),
    ] {
        let found = format!("{found} (line 13)");
        reported(name, &case("", old, new, imp), what, &found);
    }
}

#[test]
fn a_generic_trait_is_not_reported() {
    for (name, params, new, args) in [
        ("to its parameter", "<X>", "X", "<u32>"),
        ("another type", "<X>", "u64", "<u32>"),
        ("a lifetime", "<'a>", "u64", "<'static>"),
    ] {
        let old = "fn a(&self, x: u32);";
        let base = trait_of("", old).replace("trait I", &format!("trait I{params}"));
        let imp = impl_of("fn a(&self, x: u32) {}").replace("impl I", &format!("impl I{args}"));
        let new = format!("fn a(&self, x: {new});");
        none(name, &[file(&base, old, &new, &imp)]);
    }
}

#[test]
fn a_type_that_may_be_the_same_is_not_reported() {
    for (name, head, old, new) in [
        ("associated type", "", "u32", "Self::Out"),
        ("Self", "", "u32", "Self"),
        ("impl Trait", "", "u32", "impl Into<u32>"),
        ("impl Trait in an argument", "", "Vec<u32>", "Vec<impl Copy>"),
        ("lifetimes", "", "&'a str", "&'b str"),
        ("a longer lifetime", "", "&str", "&'static str"),
        ("alias", "type Id = u32;\n", "u32", "Id"),
        ("alias named String", "type String = u32;\n", "u32", "String"),
        ("renamed import", "use m::Foo as String;\n", "u32", "String"),
        ("import", "use m::String;\n", "u32", "String"),
        ("glob", "use m::*;\n", "u32", "String"),
        ("slice", "", "&str", "&[u8]"),
        ("tuple", "", "u8", "(u8, u8)"),
        ("path", "", "Foo", "m::Foo"),
        ("allocator", "", "Vec<u8>", "Vec<u8, Global>"),
    ] {
        none(name, &taking(head, old, new));
    }
}

/// Rust lets an impl take more than its trait asks for.
#[test]
fn a_more_general_impl_is_not_reported() {
    for (name, old, new, imp) in [
        (
            "any lifetime",
            "fn a(&self, x: &'static str);",
            "fn a(&self, x: &str);",
            "fn a(&self, x: &'static str) {}",
        ),
        (
            "any lifetime in the impl",
            "fn a(&self, x: &str);",
            "fn a(&self, x: &'static str);",
            "fn a(&self, x: &str) {}",
        ),
        (
            "impl Trait in the impl",
            "fn a(&self, x: impl Into<u32>);",
            "fn a(&self, x: u32);",
            "fn a(&self, x: impl Into<u32>) {}",
        ),
        (
            "a parameter of the method",
            "fn a<X>(&self, x: X);",
            "fn a(&self, x: u32);",
            "fn a<X>(&self, x: X) {}",
        ),
    ] {
        none(name, &case("", old, new, imp));
    }
}

/// The names count in the file they are written in.
#[test]
fn names_bound_again_in_either_file_are_not_reported() {
    for bind in ["\npub type String = u32;\n", "\nuse m::Foo as String;\n"] {
        let in_trait = bead("u32", "String", bind, "");
        assert_messages("trait's file", &in_trait, "src/b.rs", "T", &[]);
        let in_impl = bead("String", "u32", "", bind);
        assert_messages("impl's file", &in_impl, "src/b.rs", "T", &[]);

        // Bound in the file that doesn't write the name.
        let message = |new: &str, old: &str| {
            BEAD.replace("`u64`", &format!("`{new}`"))
                .replace("`u32`", &format!("`{old}`"))
        };
        let elsewhere = bead("u32", "String", "", bind);
        let want = message("String", "u32");
        assert_messages("new type", &elsewhere, "src/b.rs", "T", &[&want]);
    }
}

#[test]
fn an_unclear_method_is_not_reported() {
    let (old, new) = ("fn a(&self, x: u32);", "fn a(&self, x: u64);");
    let imp = "fn a(&self, x: u32) {}";
    let cfg = |item: &str| format!("#[cfg(unix)]\n    {item}");
    for (name, old, new, imp) in [
        ("#[cfg] in the trait", &*cfg(old), &*cfg(new), imp),
        ("#[cfg] in the impl", old, new, &*cfg(imp)),
        (
            "a parameter named like a type",
            "fn a<String>(&self, x: u32);",
            "fn a<String>(&self, x: String);",
            "fn a<String>(&self, x: u32) {}",
        ),
        ("no name", "fn a(&u32);", "fn a(&u64);", "fn a(&u32) {}"),
        ("no name, generic", "fn a(Vec<u32>);", "fn a(Vec<u64>);", "fn a(x: Vec<u32>) {}"),
        ("only the name", old, "fn a(&self, y: u32);", imp),
        // Never fit the trait, whoever changed it.
        ("another type", old, new, "fn a(&self, x: u16) {}"),
    ] {
        none(name, &case("", old, new, imp));
    }
}

#[test]
fn a_mismatch_the_merge_did_not_cause_is_not_reported() {
    let (old, new) = ("fn a(&self, x: u8);", "fn a(&self, x: u16);");
    let imp = "fn a(&self, x: u8) {}";
    let base = trait_of("", old);
    let added = impl_of(imp);
    let f = |base: &str, changed: &str, implementing: &str| File {
        path: "x.rs",
        base: base.to_string(),
        changed: changed.to_string(),
        implementing: implementing.to_string(),
    };
    let trait_changed = base.replacen(old, new, 1);
    let same_side = format!("{trait_changed}{added}");
    none("one side did both", &[f(&base, &same_side, &base)]);
    none("both sides changed the trait", &[f(&base, &trait_changed, &same_side)]);
    let more = format!("{same_side}\nfn n() {{}}\n");
    none("in base", &[f(&same_side, &same_side, &more)]);

    // An older impl that never fit, and a new one.
    let bad = impl_of("fn a(&self, x: u32) {}").replace('T', "Old");
    none("another bad impl in base", &[file(&format!("{base}{bad}"), old, new, &added)]);
    // An impl of base that the trait's side forgot.
    let with_old = format!("{base}{}", added.replace('T', "Old"));
    none("broken on the trait's side", &[file(&with_old, old, new, &added)]);

    // Whoever resolved the merge fixed the impl.
    let files = [file(&base, old, new, &added)];
    let text = merged("resolved", &files[0]);
    let fixed = text.replace(imp, "fn a(&self, x: u16) {}");
    assert_ne!(fixed, text);
    for side in SIDES {
        assert_eq!(findings(&files, std::slice::from_ref(&fixed), side), []);
    }
}

#[test]
fn a_type_nested_very_deep_does_not_panic() {
    let deep = format!("{}u8", "& ".repeat(500));
    for (old, new) in [(deep.as_str(), "u8"), ("u8", deep.as_str())] {
        let files = taking("", old, new);
        let merged = [merged("deep", &files[0])];
        for side in SIDES {
            assert_eq!(findings(&files, &merged, side).len(), 1);
        }
    }
    let one_more = format!("& {deep}");
    none("both deep", &taking("", &deep, &one_more));
}
