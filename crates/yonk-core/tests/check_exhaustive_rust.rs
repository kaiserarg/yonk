//! A Rust enum one side gives a new variant, and a `match` the other side
//! writes for the old ones (bead yonk-a53eu).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// variant and on the side that adds the match.
struct File {
    path: &'static str,
    base: String,
    variant: String,
    matching: String,
}

/// The case of the bead.
const BASE: &str = "enum E {
    A,
    B,
}

fn pad1() {
    one();
    two();
}
";
const NEW_MATCH: &str = "
fn h(e: E) -> u8 {
    match e {
        E::A => 1,
        E::B => 2,
    }
}
";

/// `x.rs`: `base` (with a line `    B,`), plus a variant `C`, or plus `added`
/// at the end.
fn file(base: &str, added: &str) -> File {
    grown(base, "    B,\n", "    B,\n    C,\n", added)
}

/// [`file`], with `old` replaced by `new` on the variant's side.
fn grown(base: &str, old: &str, new: &str, added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path: "x.rs",
        base: base.to_string(),
        variant: base.replacen(old, new, 1),
        matching: format!("{base}{added}"),
    }
}

/// A new match with these arms, on `e`.
fn arms(arms: &str) -> String {
    format!("\nfn h(e: E) -> u8 {{\n    match e {{\n        {arms}\n    }}\n}}\n")
}

/// The bead's enum, and a new match with these arms.
fn with_arms(text: &str) -> Vec<File> {
    vec![file(BASE, &arms(text))]
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.variant, &f.matching);
    assert_eq!(text, merge(&f.matching, &f.variant), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.variant, &f.matching),
        MergeSide::Theirs => (&f.matching, &f.variant),
    }
}

/// The findings, as (path, symbol, side, message), when `side` adds the
/// variant.
fn findings(
    files: &[File],
    merged: &[String],
    side: MergeSide,
) -> Vec<(String, String, MergeSide, String)> {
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
        .into_iter()
        .filter(|f| f.kind == FindingKind::MissingField)
        .map(|f| {
            let side = f.side.expect("a side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

/// Check git's merged text in both side orders: exactly the findings on `E`
/// in `paths`.
fn assert_found(name: &str, files: &[File], paths: &[&str]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.variant, &f.matching, m] {
            let parsed = parse_entities(Language::from_path(Path::new(f.path)).unwrap(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let got: Vec<_> = findings(files, &merged, side)
            .into_iter()
            .map(|(path, symbol, side, _)| (path, symbol, side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (p.to_string(), "E".to_string(), side))
            .collect();
        assert_eq!(got, want, "{name} ({side:?} added the variant)");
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

const BEAD_MERGED: &str = "enum E {
    A,
    B,
    C,
}

fn pad1() {
    one();
    two();
}

fn h(e: E) -> u8 {
    match e {
        E::A => 1,
        E::B => 2,
    }
}
";

#[test]
fn the_beads_case_is_reported_once() {
    let f = file(BASE, NEW_MATCH);
    assert_eq!(merged("bead", &f), BEAD_MERGED);
    for (side, message) in [
        (
            MergeSide::Ours,
            "`E` gained variant `C` in ours, but 1 match from theirs doesn't cover it",
        ),
        (
            MergeSide::Theirs,
            "`E` gained variant `C` in theirs, but 1 match from ours doesn't cover it",
        ),
    ] {
        let want = ("x.rs".into(), "E".into(), side, message.into());
        let files = std::slice::from_ref(&f);
        assert_eq!(findings(files, &[BEAD_MERGED.into()], side), [want]);

        // One file without a path, as the merge driver checks it.
        let (ours, theirs) = sides(&f, side);
        let lang = Language::from_path(Path::new("x.rs")).unwrap();
        let found = check(lang, &f.base, ours, theirs, BEAD_MERGED);
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .map(|f| (f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        assert_eq!(found, [(None, "E", Some(side))]);
    }
}

#[test]
fn a_new_match_without_the_new_variant_is_reported() {
    one_finding(vec![
        (
            "Self in the enum's impl",
            vec![file(
                BASE,
                "\nimpl E {\n    fn h(&self) -> u8 {\n        match self {\n            Self::A => 1,\n            Self::B => 2,\n        }\n    }\n}\n",
            )],
        ),
        ("or-pattern", with_arms("E::A | E::B => 1,")),
        ("parentheses", with_arms("(E::A | E::B) => 1,")),
        ("references", with_arms("&E::A => 1,\n        &E::B => 2,")),
        ("captured", with_arms("x @ (E::A | E::B) => f(x),")),
        ("comments", with_arms("// a\n        E::A => 1, // b\n        E::B /* c */ => 2,")),
        (
            "tuple and struct variants",
            vec![grown(
                "enum E {\n    A(u8),\n    B { x: u8 },\n}\n\nfn pad1() {\n    one();\n    two();\n}\n",
                "    B { x: u8 },\n",
                "    B { x: u8 },\n    C(u8),\n",
                &arms("E::A(_) => 1,\n        E::B { .. } => 2,"),
            )],
        ),
        (
            "guarded catch-alls",
            with_arms("_ if t() => 0,\n        x if f(x) => 0,\n        E::A => 1,\n        E::B => 2,"),
        ),
        ("two matches", vec![file(BASE, &format!("{NEW_MATCH}{}", NEW_MATCH.replace("fn h", "fn g")))]),
        (
            "use super::* in a child module",
            vec![file(BASE, &format!("\nmod t {{\n    use super::*;\n{NEW_MATCH}}}\n"))],
        ),
        (
            "use super::E in a child module",
            vec![file(BASE, &format!("\nmod t {{\n    use super::E;\n{NEW_MATCH}}}\n"))],
        ),
    ]);
}

/// The enum in `src/m.rs`, and the match in `src/n.rs`, after `head`.
fn two_files(head: &str, added: &str) -> Vec<File> {
    let mut m = file(&format!("pub {BASE}"), "");
    m.path = "src/m.rs";
    let base = format!("{head}\nfn pad2() {{\n    one();\n}}\n");
    let n = File {
        path: "src/n.rs",
        variant: base.clone(),
        matching: format!("{base}{added}"),
        base,
    };
    vec![m, n]
}

#[test]
fn a_match_in_another_file_is_reported_there() {
    let written = NEW_MATCH.replace("E::", "crate::m::E::");
    for (name, head, added) in [
        ("use crate", "use crate::m::E;\n", NEW_MATCH),
        ("use super", "use super::m::{self, E};\n", NEW_MATCH),
        (
            "use as",
            "use crate::m::E as F;\n",
            &NEW_MATCH.replace("E::", "F::"),
        ),
        ("written path", "", &written),
        ("glob", "use crate::m::*;\n", NEW_MATCH),
        // rustc rejects `E` if both globs bind it.
        ("two globs", "use crate::m::*;\nuse other::*;\n", NEW_MATCH),
    ] {
        assert_found(name, &two_files(head, added), &["src/n.rs"]);
    }
}

/// A file the merge does not change.
fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        variant: text.into(),
        matching: text.into(),
    }
}

/// [`two_files`], and unchanged files.
fn with_files(head: &str, added: &str, rest: &[(&'static str, &str)]) -> Vec<File> {
    let mut files = two_files(head, added);
    files.extend(rest.iter().map(|(path, text)| same(path, text)));
    files
}

/// [`NEW_MATCH`] in a child module that starts with `head`.
fn in_mod(head: &str) -> String {
    format!("\nmod t {{\n    {head}\n{NEW_MATCH}}}\n")
}

/// The enum in an inline module.
const IN_MOD_A: &str = "mod a {
    pub enum E {
        A,
        B,
    }
}

fn pad1() {
    one();
    two();
}
";

#[test]
fn a_match_through_a_re_export_is_reported() {
    let lib = "src/lib.rs";
    let api = "src/api.rs";
    let written = NEW_MATCH.replace("E::", "crate::E::");
    let alias = NEW_MATCH.replace("E::", "F::");
    let by_name = "mod m;\nmod n;\npub use m::E;\n";
    let inline = "mod m;\nmod n;\npub mod api {\n    pub use crate::m::E;\n}\n";
    let chain: String = (0..20)
        .map(|i| format!("mod c{i} {{\n    pub use super::c{}::E;\n}}\n", i + 1))
        .collect();
    let chain = format!("mod m;\nmod n;\n{chain}mod c20 {{\n    pub use crate::m::E;\n}}\n");
    type Case<'a> = (&'a str, &'a str, &'a str, &'a [(&'static str, &'a str)]);
    let cases: &[Case] = &[
        ("by name", "use crate::E;\n", NEW_MATCH, &[(lib, by_name)]),
        ("written path", "", &written, &[(lib, by_name)]),
        (
            "pub(crate)",
            "use crate::E;\n",
            NEW_MATCH,
            &[(lib, "mod m;\nmod n;\npub(crate) use m::E;\n")],
        ),
        (
            "renamed",
            "use crate::F;\n",
            &alias,
            &[(lib, "mod m;\nmod n;\npub use m::E as F;\n")],
        ),
        (
            "two steps",
            "use crate::E;\n",
            NEW_MATCH,
            &[
                (lib, "mod api;\nmod m;\nmod n;\npub use api::E;\n"),
                (api, "pub use crate::m::E;\n"),
            ],
        ),
        (
            "in an inline module",
            "use crate::api::E;\n",
            NEW_MATCH,
            &[(lib, inline)],
        ),
        (
            "a glob of globs",
            "use crate::*;\n",
            NEW_MATCH,
            &[(lib, "mod m;\nmod n;\npub use m::*;\n")],
        ),
        (
            "by name from a glob",
            "use crate::E;\n",
            NEW_MATCH,
            &[(lib, "mod m;\nmod n;\npub use m::*;\n")],
        ),
        (
            "super::* of an importing parent",
            "use crate::m::E;\n",
            &in_mod("use super::*;"),
            &[],
        ),
        (
            "a raw name",
            "use crate::E;\n",
            NEW_MATCH,
            &[(lib, "mod m;\nmod n;\npub use m::r#E;\n")],
        ),
        (
            "imported at the top and in the match's module",
            "use crate::m::E;\n",
            &in_mod("use crate::m::E;"),
            &[],
        ),
        ("20 steps", "use crate::c0::E;\n", NEW_MATCH, &[(lib, &chain)]),
        (
            "a cycle of globs with the enum",
            "use crate::a::E;\n",
            NEW_MATCH,
            &[
                ("src/a.rs", "pub use crate::b::*;\n"),
                ("src/b.rs", "pub use crate::a::*;\npub use crate::m::*;\n"),
            ],
        ),
    ];
    for (name, head, added, rest) in cases {
        assert_found(name, &with_files(head, added, rest), &["src/n.rs"]);
    }

    // The module that defines the enum is itself in the cycle.
    let mut files = with_files(
        "use crate::a::E;\n",
        NEW_MATCH,
        &[("src/a.rs", "pub use crate::m::*;\n")],
    );
    let m = &mut files[0];
    for text in [&mut m.base, &mut m.variant, &mut m.matching] {
        text.insert_str(0, "pub use crate::a::*;\n\n");
    }
    assert_found("a cycle through the enum's module", &files, &["src/n.rs"]);

    // A crate root of its own: only its inline modules are known.
    let mut x = grown(
        IN_MOD_A,
        "        B,\n",
        "        B,\n        C,\n",
        &in_mod("use super::a::*;"),
    );
    x.path = "tests/x.rs";
    assert_found("a glob between inline modules", &[x], &["tests/x.rs"]);
}

/// Macro calls and `#[cfg]` don't hide an enum of the parent module.
#[test]
fn a_match_under_use_super_is_reported_despite_macros_and_cfg() {
    let tests = format!(
        "{BASE}\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    proptest! {{ fn p() {{}} }}\n\n    fn pad2() {{}}\n}}\n"
    );
    let mut in_tests = file(&tests, "");
    let added = format!("    fn pad2() {{}}\n{NEW_MATCH}");
    in_tests.matching = tests.replace("    fn pad2() {}\n", &added);
    assert_ne!(in_tests.matching, tests);

    let twice = |head: &str| {
        format!(
            "\n#[cfg(unix)]{}\n#[cfg(windows)]\nmod t {{\n    fn other() {{}}\n}}\n",
            in_mod(head)
        )
    };
    let child = |head: &str| vec![file(BASE, &in_mod(head))];
    one_finding(vec![
        ("m! { .. }", child("use super::*;\n    proptest! { fn p() {} }")),
        ("m!(..);", child("use super::*;\n    thread_local!(static X: u8 = 0);")),
        ("existing test module with a macro", vec![in_tests]),
        ("`#[cfg]` glob", child("#[cfg(feature = \"x\")]\n    use super::*;")),
        ("module written twice", vec![file(BASE, &twice("use super::*;"))]),
        (
            "module written twice, by name",
            vec![file(BASE, &twice("use super::E;"))],
        ),
    ]);
    assert_found(
        "module written twice, enum in another file",
        &two_files("", &twice("use crate::m::E;")),
        &["src/n.rs"],
    );
    no_finding(vec![
        (
            "an explicit import shadows the glob",
            child("use super::*;\n    use other::E;"),
        ),
        (
            "module written twice, glob of another file",
            two_files("", &twice("use crate::m::*;")),
        ),
    ]);
}

#[test]
fn an_unclear_re_export_is_not_reported() {
    let lib = "src/lib.rs";
    let glob = "use crate::m::*;\n";
    let by_name = "mod m;\nmod n;\npub use m::E;\n";
    let private = |head: &str| {
        let mut files = two_files(head, NEW_MATCH);
        let m = &mut files[0];
        for text in [&mut m.base, &mut m.variant, &mut m.matching] {
            *text = text.replacen("pub enum", "enum", 1);
        }
        files
    };
    let from_lib = |text: &str| with_files("use crate::E;\n", NEW_MATCH, &[(lib, text)]);
    let after_glob = |head: &str| two_files(&format!("{glob}{head}"), NEW_MATCH);
    let long: String = (0..200)
        .map(|i| format!("mod c{i} {{\n    pub use super::c{}::E;\n}}\n", i + 1))
        .collect();
    let long = format!("mod m;\nmod n;\n{long}mod c200 {{\n    pub use crate::m::E;\n}}\n");
    // Base has a match without B, which only the glob leads to the enum.
    let old = arms("E::A => 1,").replace("fn h", "fn old");
    let broken = two_files(&format!("{glob}{old}"), NEW_MATCH);
    no_finding(vec![
        ("glob of a private enum", private(glob)),
        (
            "glob through a private use",
            with_files("use crate::k::*;\n", NEW_MATCH, &[("src/k.rs", "use crate::m::E;\n")]),
        ),
        (
            "glob through a private glob",
            with_files("use crate::k::*;\n", NEW_MATCH, &[("src/k.rs", "use crate::m::*;\n")]),
        ),
        ("glob and a local struct", after_glob("struct E;\n")),
        ("glob and an explicit import", after_glob("use other::E;\n")),
        ("glob and a macro call", after_glob("define!();\n")),
        (
            "glob and a macro call in an inline module",
            two_files("", &in_mod("use crate::m::*;\n    define! {}")),
        ),
        (
            "`#[cfg]` glob",
            two_files(&format!("#[cfg(unix)]\n{glob}"), NEW_MATCH),
        ),
        (
            "`#[cfg]` re-export",
            from_lib("mod m;\nmod n;\n#[cfg(unix)]\npub use m::E;\n"),
        ),
        (
            "`#[cfg]` re-export by a written path",
            with_files(
                "",
                &NEW_MATCH.replace("E::", "crate::E::"),
                &[(lib, "mod m;\nmod n;\n#[cfg(unix)]\npub use m::E;\n")],
            ),
        ),
        (
            "two re-exports of one name",
            from_lib("mod m;\nmod n;\npub use m::E;\npub use other::E;\n"),
        ),
        (
            "two inline modules of one name",
            with_files(
                "use crate::api::E;\n",
                NEW_MATCH,
                &[(
                    lib,
                    "mod n;\n#[cfg(unix)]\nmod api {\n    pub use crate::m::E;\n}\n#[cfg(windows)]\nmod api {\n    pub use other::*;\n}\n",
                )],
            ),
        ),
        (
            "an alias and another enum in a function",
            with_files(
                "use crate::F;\n\nfn g() {\n    enum F {\n        A,\n        B,\n    }\n}\n",
                &NEW_MATCH.replace("E::", "F::"),
                &[(lib, "mod m;\nmod n;\npub use m::E as F;\n")],
            ),
        ),
        (
            "re-export outside the merge",
            two_files("use crate::E;\n", NEW_MATCH),
        ),
        (
            "lib.rs and main.rs",
            with_files(
                "use crate::E;\n",
                NEW_MATCH,
                &[(lib, by_name), ("src/main.rs", "mod m;\nmod n;\n")],
            ),
        ),
        // `lib.rs`, outside the merge, may be the root that has `mod n`.
        (
            "main.rs without the match's module",
            with_files(
                "use crate::E;\n",
                NEW_MATCH,
                &[("src/main.rs", "mod m;\npub use m::E;\n")],
            ),
        ),
        (
            "`#[path]`",
            from_lib(&format!("#[path = \"q.rs\"]\nmod q;\n{by_name}")),
        ),
        (
            "`_` arm through a glob",
            two_files(glob, &arms("E::A => 1,\n        _ => 2,")),
        ),
        (
            "a cycle of globs without the enum",
            with_files(
                "use crate::a::*;\n",
                NEW_MATCH,
                &[
                    ("src/a.rs", "pub use crate::b::*;\n"),
                    ("src/b.rs", "pub use crate::a::*;\n"),
                ],
            ),
        ),
        (
            "a cycle by name",
            with_files(
                "use crate::a::E;\n",
                NEW_MATCH,
                &[
                    ("src/a.rs", "pub use crate::b::E;\n"),
                    ("src/b.rs", "pub use crate::a::E;\n"),
                ],
            ),
        ),
        (
            "200 steps",
            with_files("use crate::c0::E;\n", NEW_MATCH, &[(lib, &long)]),
        ),
        ("broken in base through a glob", broken),
    ]);
}

#[test]
fn an_enum_of_another_path_is_not_reported() {
    let in_fn = NEW_MATCH.replace("    match", "    use other::*;\n    match");
    no_finding(vec![
        ("other crate", two_files("use other::E;\n", NEW_MATCH)),
        ("other module", two_files("use crate::k::E;\n", NEW_MATCH)),
        ("no import", two_files("", NEW_MATCH)),
        (
            "moved by #[path]",
            two_files("#[path = \"q.rs\"]\nmod q;\nuse crate::m::E;\n", NEW_MATCH),
        ),
        ("glob in the function", vec![file(BASE, &in_fn)]),
        (
            "type parameter",
            vec![file(BASE, &format!("\nfn g<E>(e: E) {{}}\n{NEW_MATCH}"))],
        ),
        (
            "defined in two files",
            vec![
                file(BASE, NEW_MATCH),
                File {
                    path: "y.rs",
                    base: BASE.into(),
                    variant: BASE.into(),
                    matching: BASE.into(),
                },
            ],
        ),
    ]);
}

#[test]
fn a_match_that_is_complete_or_unclear_is_not_reported() {
    let two = |a: &str, b: &str| with_arms(&format!("{a}\n        {b}"));
    no_finding(vec![
        ("`_` arm", two("E::A => 1,", "_ => 2,")),
        (
            "all old variants and `_`",
            with_arms("E::A => 1,\n        E::B => 2,\n        _ => 3,"),
        ),
        (
            "binding arm",
            with_arms("E::A => 1,\n        E::B => 2,\n        x => f(x),"),
        ),
        (
            "captured `_`",
            with_arms("E::A => 1,\n        E::B => 2,\n        x @ _ => f(x),"),
        ),
        ("`_` in an or-pattern", two("E::A => 1,", "E::B | _ => 2,")),
        (
            "`#[cfg]` arm",
            with_arms("E::A => 1,\n        E::B => 2,\n        #[cfg(unix)]\n        E::D => 3,"),
        ),
        (
            "macro arm",
            with_arms("E::A => 1,\n        E::B => 2,\n        rest!() => 3,"),
        ),
        ("tuple", two("(E::A, _) => 1,", "(E::B, _) => 2,")),
        ("one-element tuple", two("(E::A,) => 1,", "(E::B,) => 2,")),
        ("no arms", with_arms("")),
        (
            "bare names after use E::*",
            vec![file(
                BASE,
                &arms("A => 1,\n        B => 2,").replace("    match", "    use E::*;\n    match"),
            )],
        ),
        (
            "if let",
            vec![file(
                BASE,
                "\nfn h(e: E) -> u8 {\n    if let E::A = e {\n        return 1;\n    }\n    2\n}\n",
            )],
        ),
        (
            "another enum with the same variants",
            vec![file(
                &format!("{BASE}\nenum F {{\n    A,\n    B,\n}}\n"),
                &NEW_MATCH.replace("E::", "F::").replace("e: E", "e: F"),
            )],
        ),
        (
            "the new match misses an old variant too",
            with_arms("E::A => 1,"),
        ),
        (
            "an old variant only under a guard",
            two("E::A => 1,", "E::B if t() => 2,"),
        ),
    ]);
}

#[test]
fn an_unclear_new_variant_is_not_reported() {
    let add = |c: &str| {
        let new = format!("    B,\n{c}");
        vec![grown(BASE, "    B,\n", &new, NEW_MATCH)]
    };
    no_finding(vec![
        ("`#[cfg]` variant", add("    #[cfg(unix)]\n    C,\n")),
        ("uninhabited", add("    C(Infallible),\n")),
        ("never type", add("    C(!),\n")),
        (
            "an empty enum",
            vec![grown(
                &format!("enum Nope {{}}\n\n{BASE}"),
                "    B,\n",
                "    B,\n    C(Nope),\n",
                NEW_MATCH,
            )],
        ),
        (
            "`#[cfg]` enum",
            vec![file(&format!("#[cfg(unix)]\n{BASE}"), NEW_MATCH)],
        ),
    ]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    // Base has a match without B, and so does the merge.
    let old = format!("{BASE}{}", arms("E::A => 1,").replace("fn h", "fn old"));
    // Base already has C and a match without it; a side adds a second one,
    // and the other side a variant D.
    let broken = format!(
        "{}{}",
        BASE.replace("    B,\n", "    B,\n    C,\n"),
        NEW_MATCH
    );
    let again = NEW_MATCH.replace("fn h", "fn h2");
    no_finding(vec![
        (
            "a match in base misses a variant",
            vec![file(&old, "\nfn pad2() {}\n")],
        ),
        (
            "a match in base misses a variant, and a new one",
            vec![file(&old, NEW_MATCH)],
        ),
        (
            "the same problem in base",
            vec![grown(&broken, "    C,\n", "    C,\n    D,\n", &again)],
        ),
        // The variant's own side left its match behind.
        (
            "broken on the variant's side",
            vec![file(&format!("{BASE}{NEW_MATCH}"), &again)],
        ),
        // The new match lists the variant already.
        (
            "both sides know the variant",
            vec![File {
                matching: format!(
                    "{}{}",
                    BASE.replace("    B,\n", "    B,\n    C,\n"),
                    arms("E::A => 1,\n        E::B => 2,\n        E::C => 3,")
                ),
                ..file(BASE, "")
            }],
        ),
    ]);
}

#[test]
fn a_resolved_merge_that_covers_the_variant_is_not_reported() {
    let f = [file(BASE, NEW_MATCH)];
    let fixed = BEAD_MERGED.replace("E::B => 2,\n", "E::B => 2,\n        E::C => 3,\n");
    assert_ne!(fixed, BEAD_MERGED);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&f, std::slice::from_ref(&fixed), side), []);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    let f = [file(BASE, NEW_MATCH)];
    let broken = format!("{BEAD_MERGED}\nfn broken( {{\n");
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    assert!(parse_entities(rust, &broken).is_err());
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&f, std::slice::from_ref(&broken), side), []);
    }
}

/// Each side adds a variant, and a match that covers only its own.
#[test]
fn variants_from_both_sides_are_one_finding() {
    let base = "enum E {\n    A,\n    /// Middle.\n    B,\n}\n\nfn pad1() {\n    one();\n    two();\n}\n\nfn pad2() {\n    three();\n    four();\n}\n";
    let new = |v: &str, f: &str| {
        arms(&format!(
            "E::A => 1,\n        E::B => 2,\n        E::{v} => 3,"
        ))
        .replace("fn h", f)
    };
    let ours = base
        .replace("    A,\n", "    C,\n    A,\n")
        .replace("\nfn pad2", &format!("{}\nfn pad2", new("C", "fn c")));
    let theirs = format!(
        "{}{}",
        base.replace("    B,\n", "    B,\n    D,\n"),
        new("D", "fn d")
    );
    let m = merge_lines(base, &ours, &theirs, &Labels::default());
    assert!(m.is_clean(), "{}", m.text);
    let found = check_merge(&[FileVersions {
        path: "x.rs",
        base,
        ours: &ours,
        theirs: &theirs,
        merged: &m.text,
    }]);
    let found: Vec<_> = found
        .iter()
        .filter(|f| f.kind == FindingKind::MissingField)
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(
        found,
        [
            "`E` gained variant `C` in ours, but 1 match from theirs doesn't cover it; \
          `E` gained variant `D` in theirs, but 1 match from ours doesn't cover it"
        ]
    );
}

#[test]
fn raw_identifiers_are_the_same_names() {
    let raw_enum = BASE.replace("enum E", "enum r#E");
    let raw_variant = BASE.replace("    A,", "    r#A,");
    one_finding(vec![
        ("raw enum", vec![file(&raw_enum, NEW_MATCH)]),
        ("raw variant", vec![file(&raw_variant, NEW_MATCH)]),
        (
            "raw variant in an arm",
            with_arms("E::r#A => 1,\n        E::B => 2,"),
        ),
        (
            "raw enum in an arm",
            with_arms("r#E::A => 1,\n        E::B => 2,"),
        ),
    ]);
}

#[test]
fn a_path_that_may_lead_to_another_item_is_not_reported() {
    no_finding(vec![
        // `x.rs` may not be the crate's root.
        (
            "crate path outside src",
            vec![file(BASE, &NEW_MATCH.replace("E::", "crate::E::"))],
        ),
        (
            "a trait of that name",
            vec![file(
                BASE,
                &format!("\nmod m {{\n    trait E {{}}\n}}\n{NEW_MATCH}"),
            )],
        ),
    ]);
}

/// How many findings the check has on `f` alone, without a path, as the merge
/// driver checks it.
fn found_without_path(name: &str, f: &File, side: MergeSide) -> usize {
    let (ours, theirs) = sides(f, side);
    let lang = Language::from_path(Path::new("x.rs")).unwrap();
    check(lang, &f.base, ours, theirs, &merged(name, f))
        .iter()
        .filter(|f| f.kind == FindingKind::MissingField)
        .count()
}

/// Elsewhere the file may be any module of its crate, so `crate::E` may be
/// another enum.
#[test]
fn a_crate_path_is_followed_only_from_a_file_under_src() {
    let cases = [
        (
            "written path",
            file(BASE, &NEW_MATCH.replace("E::", "crate::E::")),
        ),
        ("use in a child module", file(BASE, &in_mod("use crate::E;"))),
        (
            "glob in a child module",
            file(BASE, &in_mod("use crate::*;")),
        ),
        (
            "inline module",
            grown(
                IN_MOD_A,
                "        B,\n",
                "        B,\n        C,\n",
                &NEW_MATCH.replace("E::", "crate::a::E::"),
            ),
        ),
    ];
    for (name, mut f) in cases {
        for path in [
            "x.rs",
            "./x.rs",
            "tests/common/x.rs",
            "benches/x.rs",
            "src/bin/x/y.rs",
        ] {
            f.path = path;
            assert_found(&format!("{name} in {path}"), std::slice::from_ref(&f), &[]);
        }
        // The same files where `crate` is known to be the file itself.
        for path in ["src/lib.rs", "src/main.rs", "crates/k/src/lib.rs"] {
            f.path = path;
            assert_found(
                &format!("{name} in {path}"),
                std::slice::from_ref(&f),
                &[path],
            );
        }
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let count = found_without_path(name, &f, side);
            assert_eq!(count, 0, "{name} without a path ({side:?})");
        }
    }

    // A relative path stays in the file, wherever that is.
    for (name, f) in [
        ("self", file(BASE, &NEW_MATCH.replace("E::", "self::E::"))),
        ("super", file(BASE, &in_mod("use super::E;"))),
    ] {
        assert_found(name, std::slice::from_ref(&f), &["x.rs"]);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let count = found_without_path(name, &f, side);
            assert_eq!(count, 1, "{name} without a path ({side:?})");
        }
    }
}

/// A second file that can't be parsed may define the enum again.
#[test]
fn an_unparsable_file_with_the_enum_ends_the_check() {
    let y = |name: &str| File {
        path: "y.rs",
        base: "fn y() {}\n".into(),
        variant: "fn y() {}\n".into(),
        matching: format!("enum {name} {{}}\nfn broken( {{\n"),
    };
    for (name, count) in [("r#E", 0), ("E", 0), ("Other", 1)] {
        let files = [file(BASE, NEW_MATCH), y(name)];
        let broken = files[1].matching.clone();
        let rust = Language::from_path(Path::new("y.rs")).unwrap();
        assert!(parse_entities(rust, &broken).is_err());
        let merged = [BEAD_MERGED.to_string(), broken];
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(&files, &merged, side);
            assert_eq!(found.len(), count, "{name}: {found:?}");
        }
    }
}
