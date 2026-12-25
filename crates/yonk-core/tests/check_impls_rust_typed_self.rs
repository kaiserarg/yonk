//! A Rust trait method that one side turns into `self: Box<Self>`, or back, and
//! an `impl` the other side writes for the old form (bead yonk-1lp83.292).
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

/// `new` in place of `old` in every version of `f`.
fn replace(f: &mut File, old: &str, new: &str) {
    for s in [&mut f.base, &mut f.changed, &mut f.implementing] {
        *s = s.replace(old, new);
    }
}

/// The bead's files, with the trait's method going from `old` to `new`, and the
/// impl's taking `imp`.
fn bead(old: &str, new: &str, imp: &str) -> Vec<File> {
    let main = "mod a;\nmod b;\nfn main() {\n    b::z();\n}\n";
    let a = |this: &str| format!("pub trait T {{\n    fn f({this}) -> u32;\n}}\n");
    let b = "pub fn z() -> u32 {\n    0\n}\n";
    let added = format!(
        "pub struct S;\nimpl crate::a::T for S {{\n    fn f({imp}) -> u32 {{\n        1\n    }}\n}}\n"
    );
    vec![
        File {
            path: "src/main.rs",
            base: main.into(),
            changed: main.into(),
            implementing: main.into(),
        },
        File {
            path: "src/a.rs",
            base: a(old),
            changed: a(new),
            implementing: a(old),
        },
        File {
            path: "src/b.rs",
            base: b.into(),
            changed: b.into(),
            implementing: format!("{b}{added}"),
        },
    ]
}

/// `I::a` going from taking `old` to taking `new`, and an impl taking `imp`.
fn taking(head: &str, old: &str, new: &str, imp: &str) -> Vec<File> {
    case(
        head,
        &format!("fn a({old});"),
        &format!("fn a({new});"),
        &format!("fn a({imp}) {{}}"),
    )
}

const BOXED: &str = "self: Box<Self>";

const BEAD_MESSAGE: &str = "`T::f` takes `self: Box<Self>` since ours, but \
    `impl crate::a::T for S` from theirs defines it with `&self` (line 6)";

const BACK_MESSAGE: &str = "`T::f` takes `&self` since ours, but \
    `impl crate::a::T for S` from theirs defines it with `self: Box<Self>` (line 6)";

#[test]
fn the_beads_case_is_reported_once() {
    let files = bead("&self", BOXED, "&self");
    assert_messages("boxself", &files, "src/b.rs", "T", &[BEAD_MESSAGE]);
    let files = bead(BOXED, "&self", BOXED);
    assert_messages("back", &files, "src/b.rs", "T", &[BACK_MESSAGE]);
}

#[test]
fn a_boxed_self_against_another_form_is_reported() {
    for (old, new, imp, wanted, found) in [
        ("&self", BOXED, "&self", BOXED, "&self"),
        ("&mut self", BOXED, "&mut self", BOXED, "&mut self"),
        ("self", BOXED, "self", BOXED, "self"),
        (BOXED, "&self", BOXED, "&self", BOXED),
        (BOXED, "&mut self", BOXED, "&mut self", BOXED),
        (BOXED, "self", BOXED, "self", BOXED),
        (BOXED, "&self", "mut self: Box<Self>", "&self", BOXED),
        ("&self", "self: Box< Self >", "&self", BOXED, "&self"),
    ] {
        reported(
            &format!("{old} to {new}, impl {imp}"),
            &taking("", old, new, imp),
            &format!("takes `{wanted}`"),
            &format!("defines it with `{found}` (line 13)"),
        );
    }
    reported(
        "default overridden",
        &case(
            "",
            "fn a(&self) {}",
            "fn a(self: Box<Self>) {}",
            "fn a(&self) { one() }",
        ),
        "takes `self: Box<Self>`",
        "defines it with `&self` (line 13)",
    );
}

#[test]
fn another_spelling_or_an_unclear_self_is_not_reported() {
    for (old, new, imp) in [
        ("&self", "self: &Self", "&self"),
        ("self: &Self", "&self", "self: &Self"),
        ("&mut self", "self: &mut Self", "&mut self"),
        ("self", "self: Self", "self"),
        ("self: Self", "self", "self: Self"),
        (BOXED, "self: Box< Self >", BOXED),
        // Wrong, but not known to be.
        ("&self", BOXED, "self: &Self"),
        ("&self", "self: Rc<Self>", "&self"),
        ("&self", "self: Arc<Self>", "&self"),
        ("&self", "self: Pin<&mut Self>", "&self"),
        ("&self", "self: std::boxed::Box<Self>", "&self"),
        ("&self", "self: Box<Self, A>", "&self"),
        ("&self", "self: Box<Rc<Self>>", "&self"),
        // Never fit the trait, whoever changed it.
        ("&self", BOXED, "self"),
    ] {
        let name = format!("{old} to {new}, impl {imp}");
        none(&name, &taking("", old, new, imp));
    }
}

/// Ways for a file to bind the name `Box` to something else.
const REBOUND: [&str; 5] = [
    "type Box<T> = std::rc::Rc<T>;\n",
    "struct Box<T>(T);\n",
    "use other::Box;\n",
    "use other::Thing as Box;\n",
    "use other::*;\n",
];

#[test]
fn a_box_that_the_file_binds_to_something_else_is_not_reported() {
    for head in REBOUND {
        none(head, &taking(head, "&self", BOXED, "&self"));
        none(head, &taking(head, BOXED, "&self", BOXED));
    }
    for head in ["use other::Rc;\n", "use other::Arc;\n"] {
        let new = format!("self: {}<Self>", &head[11..head.len() - 2]);
        none(head, &taking(head, "&self", &new, "&self"));
        none(head, &taking(head, &new, "&self", &new));
    }
}

/// The name counts in the file that writes it.
#[test]
fn a_box_bound_again_counts_in_its_own_file() {
    for head in REBOUND {
        for (rebinds, old, new, imp, want) in [
            (1, "&self", BOXED, "&self", false),
            (2, "&self", BOXED, "&self", true),
            (1, BOXED, "&self", BOXED, true),
            (2, BOXED, "&self", BOXED, false),
        ] {
            let mut files = bead(old, new, imp);
            let f = &mut files[rebinds];
            for s in [&mut f.base, &mut f.changed, &mut f.implementing] {
                s.insert_str(0, head);
            }
            let message = if new == BOXED { BEAD_MESSAGE } else { BACK_MESSAGE };
            let line = if rebinds == 2 { "(line 7)" } else { "(line 6)" };
            let message = message.replace("(line 6)", line);
            let want: &[&str] = if want { &[&message] } else { &[] };
            let name = format!("{head}in file {rebinds}, {old} to {new}");
            assert_messages(&name, &files, "src/b.rs", "T", want);
        }
    }
}

#[test]
fn an_attribute_or_macro_that_may_change_the_items_is_not_reported() {
    for (old, new) in [("&self", BOXED), (BOXED, "&self")] {
        let trait_method = format!("fn a({old});");
        let impl_method = format!("fn a({old}) {{}}");
        for (name, at) in [
            ("trait", "trait I {"),
            ("impl", "impl I for T {"),
            ("trait's method", trait_method.as_str()),
            ("impl's method", impl_method.as_str()),
        ] {
            for before in ["#[cfg(unix)]\n", "#[extend]\n"] {
                let base = trait_of("", &trait_method).replace(at, &format!("{before}{at}"));
                let added = impl_of(&impl_method).replace(at, &format!("{before}{at}"));
                assert!(format!("{base}{added}").contains(before));
                let f = file(&base, &trait_method, &format!("fn a({new});"), &added);
                none(&format!("{before}on the {name}, {old} to {new}"), &[f]);
            }
        }
        for (name, at) in [("trait", "trait I {"), ("impl", "impl I for T {")] {
            let mut files = taking("", old, new, old);
            replace(&mut files[0], at, &format!("{at}\n    more!();"));
            assert!(files[0].implementing.contains("more!"));
            none(&format!("macro in the {name}, {old} to {new}"), &files);
        }
    }
}

#[test]
fn a_mismatch_the_merge_did_not_cause_is_not_reported() {
    for (old, new) in [("&self", BOXED), (BOXED, "&self")] {
        let [old, new] = [old, new].map(|this| format!("fn a({this})"));
        let imp = format!("{old} {{}}");
        let base = trait_of("", &old.replace(')', ");"));
        let added = impl_of(&imp);
        let f = |base: &str, changed: String, implementing: String| File {
            path: "x.rs",
            base: base.to_string(),
            changed,
            implementing,
        };
        let trait_changed = base.replacen(&old, &new, 1);
        let same_side = format!("{trait_changed}{added}");
        none("one side did both", &[f(&base, same_side.clone(), base.clone())]);
        none("both sides changed the trait", &[f(&base, trait_changed.clone(), same_side.clone())]);
        none("in base", &[f(&same_side, same_side.clone(), format!("{same_side}\nfn n() {{}}\n"))]);

        // An older impl that never fit, and a new one.
        let bad = impl_of("fn a(self) {}").replace('T', "Old");
        none("another bad impl in base", &[file(&format!("{base}{bad}"), &old, &new, &added)]);
        // An impl of base that the trait's side forgot.
        let with_old = format!("{base}{}", added.replace('T', "Old"));
        none("broken on the trait's side", &[file(&with_old, &old, &new, &added)]);

        // Whoever resolved the merge fixed the impl.
        let files = [file(&base, &old, &new, &added)];
        let text = merged("resolved", &files[0]);
        let fixed = text.replace(&imp, &format!("{new} {{}}"));
        assert_ne!(fixed, text);
        for side in SIDES {
            assert_eq!(findings(&files, std::slice::from_ref(&fixed), side), []);
        }
    }
}
