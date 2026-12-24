//! A Rust trait one side gives a new required item, and an `impl` the other
//! side writes for the old ones (bead yonk-2234y).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// trait and on the side that adds the impl.
struct File {
    path: &'static str,
    base: String,
    grown: String,
    implementing: String,
}

/// The case of the bead.
const BASE: &str = "trait I {
    fn a(&self);
}

fn pad() {
    one();
    two();
}
";
const NEW_IMPL: &str = "
struct T;

impl I for T {
    fn a(&self) {}
}
";
const BEAD_MERGED: &str = "trait I {
    fn a(&self);
    fn b(&self);
}

fn pad() {
    one();
    two();
}

struct T;

impl I for T {
    fn a(&self) {}
}
";

/// `x.rs`: `base`, with `old` replaced by `new` on the trait's side, and with
/// `added` at the end on the other.
fn file(base: &str, old: &str, new: &str, added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path: "x.rs",
        base: base.to_string(),
        grown: base.replacen(old, new, 1),
        implementing: format!("{base}{added}"),
    }
}

/// `base` (with a line `    fn a(&self);`), plus `item` in the trait, or plus
/// `added` at the end.
fn with(base: &str, item: &str, added: &str) -> File {
    let a = "    fn a(&self);\n";
    file(base, a, &format!("{a}{item}\n"), added)
}

/// The bead's trait with a new `item`, and the bead's impl.
fn item(item: &str) -> Vec<File> {
    vec![with(BASE, item, NEW_IMPL)]
}

/// The bead's trait with a new `fn b`, and `added`.
fn added(added: &str) -> Vec<File> {
    vec![with(BASE, "    fn b(&self);", added)]
}

/// The bead's impl with `old` replaced.
fn edited(old: &str, new: &str) -> Vec<File> {
    assert!(NEW_IMPL.contains(old), "{old:?}");
    added(&NEW_IMPL.replacen(old, new, 1))
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.grown, &f.implementing);
    assert_eq!(text, merge(&f.implementing, &f.grown), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.grown, &f.implementing),
        MergeSide::Theirs => (&f.implementing, &f.grown),
    }
}

/// Every finding, of any kind, when `side` changes the trait.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = sides(f, side);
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

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

/// Check git's merged text in both side orders: exactly the findings on `I`
/// in `paths`.
fn assert_found(name: &str, files: &[File], paths: &[&str]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.grown, &f.implementing, m] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in SIDES {
        let got: Vec<_> = findings(files, &merged, side)
            .into_iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .map(|f| (f.path.expect("a path"), f.symbol, f.side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (p.to_string(), "I".to_string(), Some(side)))
            .collect();
        assert_eq!(got, want, "{name} ({side:?} changed the trait)");
    }
}

fn one_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &["x.rs"]);
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = added(NEW_IMPL);
    assert_eq!(merged("bead", &files[0]), BEAD_MERGED);
    for (side, message) in [
        (
            MergeSide::Ours,
            "`I` requires `b` since ours, but `impl I for T` from theirs doesn't define it",
        ),
        (
            MergeSide::Theirs,
            "`I` requires `b` since theirs, but `impl I for T` from ours doesn't define it",
        ),
    ] {
        let mut want = Finding {
            path: Some("x.rs".into()),
            kind: FindingKind::MissingField,
            symbol: "I".into(),
            side: Some(side),
            message: message.into(),
        };
        let found = findings(&files, &[BEAD_MERGED.into()], side);
        assert_eq!(found, std::slice::from_ref(&want));

        // One file without a path, as the merge driver checks it.
        want.path = None;
        let (ours, theirs) = sides(&files[0], side);
        let found = check(rust(), &files[0].base, ours, theirs, BEAD_MERGED);
        assert_eq!(found, [want]);
    }
}

#[test]
fn a_new_impl_without_the_new_item_is_reported() {
    let generic = BASE.replace("trait I", "trait I<X>");
    one_finding(vec![
        ("type", item("    type A;")),
        ("const", item("    const N: u8;")),
        ("type with bounds", item("    type A: Clone + 'static;")),
        ("generic fn", item("    fn b<X>(x: X) where X: Clone;")),
        (
            "documented",
            item("    /// B.\n    #[must_use]\n    fn b(&self) -> u8;"),
        ),
        ("raw identifier", item("    fn r#type(&self);")),
        (
            "default body removed",
            vec![file(
                &BASE.replace("(&self);\n", "(&self);\n    fn b(&self) {}\n"),
                "fn b(&self) {}",
                "fn b(&self);",
                NEW_IMPL,
            )],
        ),
        ("two items", item("    fn b(&self);\n    type A;")),
        (
            "generic trait",
            vec![with(
                &generic,
                "    fn b(&self);",
                &NEW_IMPL.replace("I for", "I<u8> for"),
            )],
        ),
        (
            "generic impl",
            edited("impl I for T", "impl<X: Clone> I for Vec<X>"),
        ),
        (
            "async_trait",
            edited("impl I", "#[async_trait::async_trait]\nimpl I"),
        ),
        (
            "comment before the impl",
            edited("impl I", "// Why.\nimpl I"),
        ),
        (
            "another kind of the same name",
            edited("}\n}", "}\n    const b: u8 = 1;\n}"),
        ),
        ("self path", edited("impl I", "impl self::I")),
        (
            "in a function",
            added(&format!("\nfn f() {{{NEW_IMPL}}}\n")),
        ),
        (
            "use super::* in a test module",
            added(&format!(
                "\n#[cfg(test)]\nmod m {{\n    use super::*;\n{NEW_IMPL}}}\n"
            )),
        ),
        (
            "use super::I",
            added(&format!("\nmod m {{\n    use super::I;\n{NEW_IMPL}}}\n")),
        ),
        (
            "a glob in another function",
            added(&format!("{NEW_IMPL}\nfn f() {{\n    use E::*;\n}}\n")),
        ),
    ]);
}

#[test]
fn each_impl_is_a_finding() {
    let two = format!("{NEW_IMPL}{}", NEW_IMPL.replace('T', "U"));
    assert_found("two impls", &added(&two), &["x.rs", "x.rs"]);
}

#[test]
fn all_missing_items_are_in_the_message() {
    let files = item("    type A;\n    fn b(&self);");
    let found = findings(&files, &[merged("two", &files[0])], MergeSide::Ours);
    let messages: Vec<_> = found.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        ["`I` requires `b`, `A` since ours, but `impl I for T` from theirs doesn't define them"]
    );
}

/// The trait in `src/a.rs`, and the impl in `src/b.rs`, after `head`.
fn two_files(head: &str, added: &str) -> Vec<File> {
    let mut a = with(&format!("pub {BASE}"), "    fn b(&self);", "");
    a.path = "src/a.rs";
    let mut b = file(
        &format!("{head}\nfn pad2() {{\n    one();\n}}\n"),
        "",
        "",
        added,
    );
    b.path = "src/b.rs";
    vec![a, b]
}

#[test]
fn an_impl_in_another_file_is_reported_there() {
    let written = NEW_IMPL.replace("impl I", "impl crate::a::I");
    let renamed = NEW_IMPL.replace("impl I", "impl J");
    for (name, head, added) in [
        ("use crate", "use crate::a::I;\n", NEW_IMPL),
        ("use super", "use super::a::{self, I};\n", NEW_IMPL),
        ("use as", "use crate::a::I as J;\n", &renamed),
        ("written path", "", &written),
    ] {
        assert_found(name, &two_files(head, added), &["src/b.rs"]);
    }
}

#[test]
fn a_trait_of_another_path_is_not_reported() {
    let in_fn = format!("\nfn f() {{\n    use other::*;\n{NEW_IMPL}}}\n");
    let own = format!("\nmod m {{\n    trait I {{\n        fn a(&self);\n    }}\n{NEW_IMPL}}}\n");
    no_finding(vec![
        ("other crate", two_files("use other::I;\n", NEW_IMPL)),
        (
            "other crate, by alias",
            two_files("use other::J as I;\n", NEW_IMPL),
        ),
        ("other module", two_files("use crate::k::I;\n", NEW_IMPL)),
        ("no import", two_files("", NEW_IMPL)),
        ("glob", two_files("use crate::a::*;\n", NEW_IMPL)),
        (
            "moved by #[path]",
            two_files("#[path = \"q.rs\"]\nmod q;\nuse crate::a::I;\n", NEW_IMPL),
        ),
        (
            "other crate, in a module of the trait's file",
            added(&format!("\nmod m {{\n    use other::I;\n{NEW_IMPL}}}\n")),
        ),
        (
            "written path to another crate",
            edited("impl I", "impl other::I"),
        ),
        // `x.rs` may not be the crate's root.
        ("crate path outside src", edited("impl I", "impl crate::I")),
        (
            "module without an import",
            added(&format!("\nmod m {{\n{NEW_IMPL}}}\n")),
        ),
        ("glob in the function", added(&in_fn)),
        ("two traits of that name", added(&own)),
    ]);
}

#[test]
fn an_impl_that_is_complete_or_unclear_is_not_reported() {
    no_finding(vec![
        ("defines it", edited("}\n}", "}\n    fn b(&self) {}\n}")),
        (
            "defines it, raw",
            edited("}\n}", "}\n    fn r#b(&self) {}\n}"),
        ),
        (
            "defines it under #[cfg]",
            edited("}\n}", "}\n    #[cfg(unix)]\n    fn b(&self) {}\n}"),
        ),
        ("macro call", edited("}\n}", "}\n    rest!();\n}")),
        ("#[cfg] impl", edited("impl I", "#[cfg(unix)]\nimpl I")),
        ("unknown attribute", edited("impl I", "#[fill]\nimpl I")),
        (
            "unknown attribute above a comment",
            edited("impl I", "#[fill]\n// Why.\nimpl I"),
        ),
        (
            "unknown attribute on the module",
            added(&format!(
                "\n#[fill]\nmod m {{\n    use super::*;\n{NEW_IMPL}}}\n"
            )),
        ),
        ("negative impl", added("\nstruct T;\n\nimpl !I for T {}\n")),
        ("inherent impl", edited("impl I for T", "impl T")),
        ("specialization", edited("fn a", "default fn a")),
    ]);
}

#[test]
fn an_item_that_is_not_required_is_not_reported() {
    let traits = |old: &str, new: &str| {
        vec![with(
            &BASE.replacen(old, new, 1),
            "    fn b(&self);",
            NEW_IMPL,
        )]
    };
    no_finding(vec![
        ("fn with a body", item("    fn b(&self) {}")),
        ("const with a value", item("    const N: u8 = 1;")),
        ("type with a default", item("    type A = u8;")),
        ("#[cfg] item", item("    #[cfg(unix)]\n    fn b(&self);")),
        (
            "where Self: Sized",
            item("    fn b(&self) where Self: Sized;"),
        ),
        (
            "macro call in the trait",
            item("    fn b(&self);\n    rest!();"),
        ),
        ("#[cfg] trait", traits("trait I", "#[cfg(unix)]\ntrait I")),
        (
            "unknown attribute on the trait",
            traits("trait I", "#[automock]\ntrait I"),
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    // Base has an impl without `c`, and so does the merge.
    let broken = format!(
        "{}{}",
        BASE.replace("(&self);\n", "(&self);\n    fn c(&self);\n"),
        NEW_IMPL.replace('T', "Old")
    );
    let old = format!("{BASE}{}", NEW_IMPL.replace('T', "Old"));
    let both = "    fn a(&self);\n    fn b(&self);\n";
    no_finding(vec![
        ("in base", vec![with(&broken, "", "\nfn pad2() {}\n")]),
        (
            "in base, and a new one",
            vec![with(&broken, "    fn b(&self);", NEW_IMPL)],
        ),
        // The trait's own side left its impl behind.
        (
            "on the trait's side",
            vec![with(&old, "    fn b(&self);", NEW_IMPL)],
        ),
        // The impl's side has the item too, and lacks it.
        (
            "on the impl's side",
            vec![File {
                implementing: format!("{}{NEW_IMPL}", BASE.replace("    fn a(&self);\n", both)),
                ..with(BASE, "    fn b(&self);", "")
            }],
        ),
    ]);
}

#[test]
fn a_resolved_merge_that_defines_the_item_is_not_reported() {
    let files = added(NEW_IMPL);
    let fixed = BEAD_MERGED.replace("fn a(&self) {}\n", "fn a(&self) {}\n    fn b(&self) {}\n");
    assert_ne!(fixed, BEAD_MERGED);
    for side in SIDES {
        assert_eq!(findings(&files, std::slice::from_ref(&fixed), side), []);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let files = added(NEW_IMPL);
    let broken = format!("{BEAD_MERGED}\nfn broken( {{\n");
    assert!(parse_entities(rust(), &broken).is_err());
    for side in SIDES {
        assert_eq!(findings(&files, std::slice::from_ref(&broken), side), []);
    }
}

/// The finding rejects no merge git has clean: git's result stands.
#[test]
fn the_merge_stays_clean() {
    for (name, files) in [
        ("bead", added(NEW_IMPL)),
        ("default body", item("    fn b(&self) {}")),
    ] {
        let want = merged(name, &files[0]);
        for side in SIDES {
            let (ours, theirs) = sides(&files[0], side);
            let opts = MergeOptions::default();
            let got = merge_files(Path::new("x.rs"), &files[0].base, ours, theirs, &opts);
            match got.unwrap() {
                MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({side:?})"),
                other => panic!("{name} ({side:?}): {other:?}"),
            }
        }
    }
}

#[test]
fn an_impl_whose_trait_may_be_hidden_is_not_reported() {
    no_finding(vec![
        // Unlike for an enum, a glob of variants counts too.
        (
            "variant glob in the function",
            added(&format!("\nfn f() {{\n    use E::*;\n{NEW_IMPL}}}\n")),
        ),
        (
            "an enum of that name",
            added(&format!("\nmod m {{\n    enum I {{}}\n}}\n{NEW_IMPL}")),
        ),
    ]);
}

/// A second file that can't be parsed may define the trait again.
#[test]
fn an_unparsable_file_with_the_trait_ends_the_check() {
    let y = |name: &str| File {
        path: "y.rs",
        base: "fn y() {}\n".into(),
        grown: "fn y() {}\n".into(),
        implementing: format!("trait {name} {{}}\nfn broken( {{\n"),
    };
    for (name, count) in [("r#I", 0), ("I", 0), ("Other", 1)] {
        let mut files = added(NEW_IMPL);
        files.push(y(name));
        let broken = files[1].implementing.clone();
        assert!(parse_entities(rust(), &broken).is_err());
        let merged = [BEAD_MERGED.to_string(), broken];
        for side in SIDES {
            let mut found = findings(&files, &merged, side);
            found.retain(|f| f.kind == FindingKind::MissingField);
            assert_eq!(found.len(), count, "{name}: {found:?}");
        }
    }
}
