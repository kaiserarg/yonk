//! A trait one side removes from the derives of a Rust struct, and a use of it
//! the other side adds (bead yonk-aacn6).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that removes the
/// derive, on the side that adds the use, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    using: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, removing: &str, using: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(removing, using);
    assert_eq!(merged, merge(using, removing), "{path}");
    File {
        path,
        base: base.into(),
        removing: removing.into(),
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

const STRUCT: &str = "#[derive(Clone, Default)]
pub struct P {
    pub x: i32,
}
";
const USE: &str = "use crate::a::P;

pub fn b() -> P {
    P::default()
}
";
const CALL: &str = "`P::default()`";
const REST: &str = "`..Default::default()` in a `P` literal";

/// `src/a.rs`: `base`, with `old` replaced by `new` on the removing side.
fn edited(base: &str, old: &str, new: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    file("src/a.rs", base, &base.replacen(old, new, 1), base)
}

/// The bead's struct, which loses `Default`.
fn dropped() -> File {
    edited(STRUCT, ", Default", "")
}

/// The bead's struct, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![dropped(), new("src/b.rs", text)]
}

/// `src/a.rs` with the bead's struct and `rest` in every version, and `src/b.rs`
/// with the bead's use.
fn beside(rest: &str) -> Vec<File> {
    let a = edited(&format!("{STRUCT}\n{rest}"), ", Default", "");
    vec![a, new("src/b.rs", USE)]
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.removing, &f.using),
        MergeSide::Theirs => (&f.using, &f.removing),
    }
}

/// Every finding, of any kind, when `side` removes the derive.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = sides(f, side);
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

fn finding(path: Option<&str>, side: MergeSide, t: &str, what: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        // `yonk check` exits 2 on any kind but `BothEdited`.
        kind: FindingKind::BrokenReference,
        symbol: "P".into(),
        side: Some(side),
        message: format!("{s} removed `{t}` from the derives of `P`, but {o} added {what}"),
    }
}

fn rust() -> Language {
    Language::from_path(Path::new("x.rs")).unwrap()
}

fn assert_parses(name: &str, files: &[File]) {
    for f in files {
        for src in [&f.base, &f.removing, &f.using, &f.merged] {
            let parsed = parse_entities(rust(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `src/b.rs`, in both side orders.
fn assert_found(name: &str, files: &[File], t: &str, what: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(Some("src/b.rs"), side, t, what);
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
    assert_found("bead", &files, "Default", CALL);
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs removed `Default` from the derives of `P`, but ours added `P::default()`"
    );
}

#[test]
fn every_way_to_reach_the_struct_is_reported() {
    for (name, text) in [
        ("full path", "pub fn b() -> i32 {\n    crate::a::P::default().x\n}\n"),
        ("super", "pub fn b() -> i32 {\n    super::a::P::default().x\n}\n"),
        ("list", "use crate::{a::P};\n\nfn b() -> P {\n    P::default()\n}\n"),
        ("twice", "use crate::a::P;\n\nfn b() -> [P; 2] {\n    [P::default(), P::default()]\n}\n"),
        ("std import", "use crate::a::P;\nuse std::default::Default;\n\nfn b() -> P {\n    P::default()\n}\n"),
        (
            "tests module",
            "mod tests {\n    use crate::a::P;\n\n    fn b() -> P {\n        P::default()\n    }\n}\n",
        ),
    ] {
        assert_found(name, &used(text), "Default", CALL);
    }
}

#[test]
fn the_rest_of_a_literal_is_reported() {
    for rest in [
        "Default::default()",
        "std::default::Default::default()",
        "::core::default::Default::default()",
    ] {
        let text =
            format!("use crate::a::P;\n\npub fn b() -> P {{\n    P {{ x: 1, ..{rest} }}\n}}\n");
        assert_found(rest, &used(&text), "Default", REST);
    }
}

#[test]
fn a_derive_on_a_new_struct_is_reported() {
    let what = |t: &str| format!("`#[derive({t})]` on `W`, which has a `P` field");
    for (name, text) in [
        ("named", "#[derive(Default)]\npub struct W {\n    pub n: u8,\n    pub p: P,\n}\n"),
        ("tuple", "#[derive(Default)]\npub struct W(u8, pub P);\n"),
        ("path", "#[derive(std::default::Default)]\npub struct W(crate::a::P);\n"),
        ("doc", "/// A W.\n#[derive(Default)]\n#[allow(dead_code)]\npub struct W {\n    /// A P.\n    p: P,\n}\n"),
    ] {
        let files = used(&format!("use crate::a::P;\n\n{text}"));
        assert_found(name, &files, "Default", &what("Default"));
    }

    // Any other trait of the standard library.
    let user = "use crate::a::P;\n\n#[derive(Clone)]\npub struct W {\n    p: P,\n}\n";
    let files = [edited(STRUCT, "Clone, ", ""), new("src/b.rs", user)];
    assert_found("Clone", &files, "Clone", &what("Clone"));
}

#[test]
fn a_derive_in_its_own_attribute_is_reported() {
    let base = STRUCT.replace("Clone, Default", "Clone)]\n#[derive(Default");
    let files = [
        edited(&base, "#[derive(Default)]\n", ""),
        new("src/b.rs", USE),
    ];
    assert_found("two derives", &files, "Default", CALL);
}

/// `src/a.rs` alone: the bead's struct and a function, with `added` at the end
/// on the using side.
fn one_file(added: &str) -> File {
    let base = format!("{STRUCT}\nfn pad() {{\n    one();\n    two();\n}}\n");
    let removing = base.replacen(", Default", "", 1);
    file("src/a.rs", &base, &removing, &format!("{base}\n{added}"))
}

#[test]
fn one_file_without_a_path_is_reported() {
    let derive = "`#[derive(Default)]` on `W`, which has a `P` field";
    for (added, what) in [
        ("fn b() -> P {\n    P::default()\n}\n", CALL),
        (
            "fn b() -> P {\n    P { x: 1, ..Default::default() }\n}\n",
            REST,
        ),
        ("#[derive(Default)]\nstruct W {\n    p: P,\n}\n", derive),
        (
            "mod tests {\n    use super::*;\n\n    fn b() -> P {\n        P::default()\n    }\n}\n",
            CALL,
        ),
    ] {
        let f = one_file(added);
        assert_parses(added, std::slice::from_ref(&f));
        for side in SIDES {
            let (ours, theirs) = sides(&f, side);
            let found = check(rust(), &f.base, ours, theirs, &f.merged);
            let want = finding(None, side, "Default", what);
            assert_eq!(found, [want], "{side:?}\n{added}");
        }
    }
}

// ---------------------------------------------------------------- Not flagged

const IMPL: &str = "impl Default for P {
    fn default() -> Self {
        P { x: 1 }
    }
}
";

#[test]
fn a_hand_written_impl_anywhere_is_not_reported() {
    let own = edited(
        STRUCT,
        STRUCT,
        &format!("{}\n{IMPL}", STRUCT.replace(", Default", "")),
    );
    let elsewhere = format!("use crate::a::P;\n\n{IMPL}");
    let third = file("src/c.rs", "", &elsewhere, "");
    let full = IMPL.replace("Default for P", "std::default::Default for crate::a::P");
    no_finding(vec![
        ("in its file", vec![own, new("src/b.rs", USE)]),
        ("in the using file", used(&format!("{USE}\n{IMPL}"))),
        ("in a third file", [used(USE), vec![third]].concat()),
        (
            "full paths",
            [used(USE), vec![new("src/c.rs", &full)]].concat(),
        ),
    ]);
}

#[test]
fn another_default_function_is_not_reported() {
    let inherent = "impl P {\n    pub fn default() -> P {\n        P { x: 1 }\n    }\n}\n";
    let own = edited(
        STRUCT,
        STRUCT,
        &format!("{}\n{inherent}", STRUCT.replace(", Default", "")),
    );
    no_finding(vec![
        ("inherent", vec![own, new("src/b.rs", USE)]),
        ("inherent, in base", beside(inherent)),
        (
            "a trait's",
            beside("pub trait D {\n    fn default() -> i32 {\n        1\n    }\n}\n"),
        ),
        ("macro in an impl", beside("impl P {\n    make! {}\n}\n")),
    ]);
}

#[test]
fn derives_under_cfg_attr_are_not_reported() {
    let cfg = "#[cfg_attr(feature = \"d\", derive(Default))]\n";
    let moved = edited(
        STRUCT,
        "#[derive(Clone, Default)]\n",
        &format!("#[derive(Clone)]\n{cfg}"),
    );
    let only_cfg = STRUCT.replace(
        "#[derive(Clone, Default)]\n",
        &format!("#[derive(Clone)]\n{cfg}"),
    );
    let both = STRUCT.replace("pub struct", &format!("{cfg}pub struct"));
    let user = format!("use crate::a::P;\n\n{cfg}pub struct W {{\n    p: P,\n}}\n");
    no_finding(vec![
        ("moved there", vec![moved, new("src/b.rs", USE)]),
        (
            "removed there",
            vec![edited(&only_cfg, cfg, ""), new("src/b.rs", USE)],
        ),
        (
            "in both forms",
            vec![edited(&both, ", Default", ""), new("src/b.rs", USE)],
        ),
        ("on the new struct", used(&user)),
    ]);
}

// ---------------------------------------------------------------- Unclear

#[test]
fn a_trait_that_may_come_from_elsewhere_is_not_reported() {
    let smart = edited(STRUCT, "Default", "SmartDefault");
    let derivative = edited(STRUCT, ", Default)]", ")]\n#[derivative(Default)]");
    let debug = STRUCT.replace("Default", "Debug");
    let import = "use derive_more::Debug;\nuse crate::a::P;\n\n#[derive(Debug)]\npub struct W {\n    p: P,\n}\n";
    no_finding(vec![
        ("SmartDefault", vec![smart, new("src/b.rs", USE)]),
        ("derivative", vec![derivative, new("src/b.rs", USE)]),
        ("macro call", beside("impl_default!(P);\n")),
        (
            "macro call in a function",
            beside("fn f() {\n    impl_default!(P);\n}\n"),
        ),
        (
            "macro",
            beside("macro_rules! d {\n    () => {\n        impl Default for P {}\n    };\n}\n"),
        ),
        ("alias", beside("pub type Q = P;\n")),
        (
            "import alias",
            [used(USE), vec![same("src/c.rs", "use crate::a::P as Q;\n")]].concat(),
        ),
        ("own trait", beside("pub trait Default {}\n")),
        (
            "derive_more",
            vec![edited(&debug, ", Debug", ""), new("src/b.rs", import)],
        ),
    ]);
}

#[test]
fn a_std_macro_in_a_function_does_not_hide_the_use() {
    let files = beside("fn f(p: &P) {\n    println!(\"{}\", P::NAME);\n}\n");
    assert_found("println", &files, "Default", CALL);
}

#[test]
fn a_comment_in_the_derive_is_not_read() {
    let base = STRUCT.replace("Clone, Default", "Clone, /* why */ Default");
    let a = edited(&base, ", /* why */ Default", "");
    no_finding(vec![("comment", vec![a, new("src/b.rs", USE)])]);
}

#[test]
fn another_type_of_that_name_is_not_reported() {
    let body = "{\n    P::default()\n}\n";
    no_finding(vec![
        ("other module", used(&format!("use crate::c::P;\n\nfn b() -> P {body}"))),
        ("other crate", used(&format!("use other::P;\n\nfn b() -> P {body}"))),
        ("no import", used(&format!("fn b() -> P {body}"))),
        (
            "imported twice",
            used(&format!(
                "use crate::a::P;\n\nmod tests {{\n    use crate::a::P;\n\n    fn b() -> P {body}}}\n"
            )),
        ),
        ("glob", used(&format!("use crate::a::*;\n\nfn b() -> P {body}"))),
        (
            "type parameter",
            used(&format!("fn b<P: Default>() -> P {body}")),
        ),
        (
            "local struct",
            used("fn b() {\n    #[derive(Default)]\n    struct P;\n    P::default();\n}\n"),
        ),
        ("another file's struct", [used(USE), vec![same("src/c.rs", "pub struct P;\n")]].concat()),
    ]);
}

#[test]
fn a_field_that_may_not_need_the_trait_is_not_reported() {
    let user = |item: &str| used(&format!("use crate::a::P;\n\n{item}"));
    no_finding(vec![
        (
            "Option",
            user("#[derive(Default)]\npub struct W {\n    p: Option<P>,\n}\n"),
        ),
        (
            "Option, tuple",
            user("#[derive(Default)]\npub struct W(Option<P>);\n"),
        ),
        (
            "attribute",
            user("#[derive(Default)]\npub struct W {\n    #[skip]\n    p: P,\n}\n"),
        ),
        (
            "attribute, tuple",
            user("#[derive(Default)]\npub struct W(#[skip] P);\n"),
        ),
        (
            "struct attribute",
            user("#[derive(Default)]\n#[change]\npub struct W(P);\n"),
        ),
        (
            "cfg",
            user("#[derive(Default)]\n#[cfg(unix)]\npub struct W(P);\n"),
        ),
        (
            "another trait",
            user("#[derive(Debug)]\npub struct W {\n    p: P,\n}\n"),
        ),
        ("no derive", user("pub struct W {\n    p: P,\n}\n")),
        (
            "literal without a rest",
            user("fn b() -> P {\n    P { x: 1 }\n}\n"),
        ),
        (
            "literal of a P",
            user("fn b(p: P) -> P {\n    P { x: 1, ..p }\n}\n"),
        ),
        ("clone", user("fn b(p: P) -> P {\n    p.clone()\n}\n")),
    ]);

    // A new field in an old struct.
    let old = "use crate::a::P;\n\n#[derive(Default)]\npub struct W {\n    n: u8,\n}\n";
    let grown = old.replace("n: u8,\n", "n: u8,\n    p: P,\n");
    let b = file("src/b.rs", old, old, &grown);
    no_finding(vec![("old struct", vec![dropped(), b])]);
}

#[test]
fn files_that_cannot_be_placed_or_read_are_not_reported() {
    let root = same("src/lib.rs", "#[path = \"z.rs\"]\nmod a;\nmod b;\n");
    no_finding(vec![("#[path]", [used(USE), vec![root]].concat())]);

    let broken = same("src/c.rs", "impl Default for P { fn (\n");
    let files = [used(USE), vec![broken]].concat();
    for side in SIDES {
        assert_eq!(findings(&files, side), [], "{side:?}");
    }
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let text = STRUCT.replace(", Default", "");
    let both = file("src/a.rs", STRUCT, &text, &text);
    let without = same("src/a.rs", &text);
    let kept = same("src/a.rs", STRUCT);
    let on_removing = |text: &str| file("src/c.rs", "", text, "");
    let clones = "use crate::a::P;\n\n#[derive(Clone)]\npub enum E {\n    A(P),\n}\n";
    let holder = "use crate::a::P;\n\n#[derive(Clone)]\npub struct W {\n    p: P,\n}\n";
    let no_clone = || edited(STRUCT, "Clone, ", "");
    no_finding(vec![
        (
            "all on one side",
            vec![dropped(), file("src/b.rs", "", USE, "")],
        ),
        (
            "used there too",
            [used(USE), vec![on_removing(USE)]].concat(),
        ),
        ("used in base", vec![dropped(), same("src/b.rs", USE)]),
        (
            "used in base, another added",
            [used(USE), vec![same("src/c.rs", USE)]].concat(),
        ),
        (
            "an old enum",
            vec![
                no_clone(),
                new("src/b.rs", holder),
                same("src/c.rs", clones),
            ],
        ),
        ("both removed it", vec![both, new("src/b.rs", USE)]),
        ("never derived", vec![without, new("src/b.rs", USE)]),
        ("only the use", vec![kept, new("src/b.rs", USE)]),
        ("only the derive", vec![dropped()]),
    ]);
}

#[test]
fn a_use_the_removing_side_fixed_is_no_old_use() {
    let fixed = USE.replace("P::default()", "P { x: 0 }");
    let c = file("src/c.rs", USE, &fixed, USE);
    let files = [used(USE), vec![c]].concat();
    assert_found("fixed", &files, "Default", CALL);
}
