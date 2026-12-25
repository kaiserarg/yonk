//! A trait one side removes from the derives of a Rust enum, and a use of it the
//! other side adds (bead yonk-1lp83.120).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const ENUM: &str = "#[derive(Clone, Debug)]
pub enum E {
    A,
    B,
}
";
const USE: &str = "use crate::a::E;

pub fn z(e: &E) -> E {
    e.clone()
}
";
const CALL: &str = "a call of `.clone()` on a value of type `E`";

/// `src/a.rs`: `base`, with `old` replaced by `new` on the removing side.
fn edited(base: &str, old: &str, new: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    file("src/a.rs", base, &base.replacen(old, new, 1), base)
}

/// The bead's enum, which loses `Clone`.
fn dropped() -> File {
    edited(ENUM, "Clone, ", "")
}

/// The bead's enum, and `text` in a new `src/b.rs`.
fn used(text: &str) -> Vec<File> {
    vec![dropped(), new("src/b.rs", text)]
}

/// [`used`] with `item` after an import of `E`.
fn importing(item: &str) -> Vec<File> {
    used(&format!("use crate::a::E;\n\n{item}"))
}

/// `src/a.rs` with the bead's enum and `rest` in every version, and the bead's
/// use.
fn beside(rest: &str) -> Vec<File> {
    let a = edited(&format!("{ENUM}\n{rest}"), "Clone, ", "");
    vec![a, new("src/b.rs", USE)]
}

/// The bead's use, and an unchanged `src/c.rs`.
fn with_third(text: &str) -> Vec<File> {
    [used(USE), vec![same("src/c.rs", text)]].concat()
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

fn finding(side: MergeSide, symbol: &str, t: &str, what: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("src/b.rs".into()),
        // `yonk check` exits 2 on any kind but `BothEdited`.
        kind: FindingKind::BrokenReference,
        symbol: symbol.into(),
        side: Some(side),
        message: format!("{s} removed `{t}` from the derives of `{symbol}`, but {o} added {what}"),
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
fn assert_found(name: &str, files: &[File], symbol: &str, t: &str, what: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(side, symbol, t, what);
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
    let files = [
        same("src/lib.rs", "pub mod a;\npub mod b;\n"),
        dropped(),
        file("src/b.rs", "pub fn z() {}\n", "pub fn z() {}\n", USE),
    ];
    assert_found("bead", &files, "E", "Clone", CALL);
    assert_eq!(
        findings(&files, MergeSide::Ours)[0].message,
        "ours removed `Clone` from the derives of `E`, but theirs added \
         a call of `.clone()` on a value of type `E`"
    );
}

#[test]
fn every_clear_clone_is_reported() {
    for (name, item) in [
        ("by value", "fn z(e: E) -> E {\n    e.clone()\n}\n"),
        ("mutable", "fn z(e: &mut E) -> E {\n    e.clone()\n}\n"),
        ("lifetime", "fn z<'a>(e: &'a E) -> E {\n    e.clone()\n}\n"),
        ("let", "fn z(e: &E) {\n    let r: E = e.clone();\n    drop(r);\n}\n"),
        ("raw", "fn z(r#e: &E) -> E {\n    e.clone()\n}\n"),
        (
            "method",
            "struct S;\n\nimpl S {\n    fn z(&self, e: &E) -> E {\n        e.clone()\n    }\n}\n",
        ),
        (
            "used before",
            "fn z(e: &E) -> E {\n    println!(\"{:?}\", e);\n    see(e, &e, e.x, *e);\n    e.clone()\n}\n",
        ),
        (
            "another name bound",
            "fn z(e: &E) -> E {\n    let f = 1;\n    e.clone()\n}\n",
        ),
    ] {
        assert_found(name, &importing(item), "E", "Clone", CALL);
    }
    let full = "pub fn z(e: &crate::a::E) -> crate::a::E {\n    e.clone()\n}\n";
    assert_found("full paths", &used(full), "E", "Clone", CALL);
}

#[test]
fn a_clone_of_a_struct_is_reported() {
    let a = edited(
        "#[derive(Clone, Debug)]\npub struct P {\n    pub x: i32,\n}\n",
        "Clone, ",
        "",
    );
    let files = [a, new("src/b.rs", &USE.replace('E', "P"))];
    assert_found("struct", &files, "P", "Clone", &CALL.replace('E', "P"));
}

#[test]
fn the_other_uses_of_an_enum_are_reported() {
    let base = "#[derive(Debug, Default)]\npub enum E {\n    #[default]\n    A,\n    B,\n}\n";
    let gone = "#[derive(Debug)]\npub enum E {\n    A,\n    B,\n}\n";
    let user = "use crate::a::E;\n\npub fn z() -> E {\n    E::default()\n}\n";
    let files = [edited(base, base, gone), new("src/b.rs", user)];
    assert_found("default", &files, "E", "Default", "`E::default()`");

    let files = importing("#[derive(Clone)]\npub struct W {\n    e: E,\n}\n");
    let what = "`#[derive(Clone)]` on `W`, which has a `E` field";
    assert_found("derive", &files, "E", "Clone", what);
}

// ---------------------------------------------------------------- Not flagged

#[test]
fn a_hand_written_impl_anywhere_is_not_reported() {
    let imp = "impl Clone for E {\n    fn clone(&self) -> Self {\n        E::A\n    }\n}\n";
    let own = format!("{}\n{imp}", ENUM.replace("Clone, ", ""));
    let elsewhere = format!("use crate::a::E;\n\n{imp}");
    let removing = file("src/c.rs", "", &elsewhere, "");
    no_finding(vec![
        (
            "in its file",
            vec![edited(ENUM, ENUM, &own), new("src/b.rs", USE)],
        ),
        ("in the using file", used(&format!("{USE}\n{imp}"))),
        ("in a third file", with_third(&elsewhere)),
        ("added there", [used(USE), vec![removing]].concat()),
    ]);
}

#[test]
fn another_clone_function_is_not_reported() {
    no_finding(vec![
        (
            "inherent",
            beside("impl E {\n    pub fn clone(&self) -> E {\n        E::A\n    }\n}\n"),
        ),
        (
            "a trait's",
            beside("pub trait D {\n    fn clone(&self) -> E;\n}\n"),
        ),
        ("macro in an impl", beside("impl E {\n    make! {}\n}\n")),
        ("macro call", beside("impl_clone!(E);\n")),
        ("alias", beside("pub type F = E;\n")),
    ]);
}

#[test]
fn a_receiver_without_a_written_type_is_not_reported() {
    no_finding(vec![
        (
            "local",
            importing("fn z() -> E {\n    let e = make();\n    e.clone()\n}\n"),
        ),
        (
            "closure parameter",
            importing("fn z() {\n    f(|e| {\n        let r: E = e.clone();\n    });\n}\n"),
        ),
        (
            "field",
            importing("fn z(s: &S) -> E {\n    s.e.clone()\n}\n"),
        ),
    ]);
}

#[test]
fn an_enum_under_cfg_is_not_reported() {
    let cfg = |base: String| vec![edited(&base, "Clone, ", ""), new("src/b.rs", USE)];
    let module = |cfg: &str| {
        let inner = format!("mod m {{\n{ENUM}}}\n");
        let a = edited(&format!("{cfg}pub {inner}"), "Clone, ", "");
        vec![a, new("src/b.rs", &USE.replace("a::E", "a::m::E"))]
    };
    // The same module without the attribute is followed.
    assert_found("plain module", &module(""), "E", "Clone", CALL);
    let inner = module("");
    let within = |t: &str| t.replace("mod m {\n", "mod m {\n#![cfg(unix)]\n");
    let inner_attribute = vec![
        file(
            "src/a.rs",
            &within(&inner[0].base),
            &within(&inner[0].removing),
            &within(&inner[0].using),
        ),
        inner[1].clone(),
    ];
    let moved = "#[cfg_attr(unix, derive(Clone))]\n#[derive(Debug)]";
    no_finding(vec![
        ("above", cfg(format!("#[cfg(unix)]\n{ENUM}"))),
        ("spaced", cfg(format!("#[ cfg (unix)]\n{ENUM}"))),
        (
            "below the derive",
            cfg(ENUM.replace("pub enum", "#[cfg(unix)]\npub enum")),
        ),
        ("file", cfg(format!("#![cfg(unix)]\n\n{ENUM}"))),
        ("module", module("#[cfg(unix)]\n")),
        ("in the module", inner_attribute),
        (
            "cfg_attr",
            vec![
                edited(ENUM, "#[derive(Clone, Debug)]", moved),
                new("src/b.rs", USE),
            ],
        ),
        (
            "cfg_attr in base",
            cfg(ENUM.replace(
                "pub enum",
                "#[cfg_attr(unix, derive(Clone))]\npub enum",
            )),
        ),
    ]);
}

#[test]
fn a_clone_of_the_reference_is_not_reported() {
    no_finding(vec![
        (
            "let without a type",
            importing("fn z(e: &E) {\n    let r = e.clone();\n}\n"),
        ),
        ("statement", importing("fn z(e: &E) {\n    e.clone();\n}\n")),
        (
            "returned reference",
            importing("fn z(e: &E) -> &E {\n    e.clone()\n}\n"),
        ),
        (
            "let of a reference",
            importing("fn z(e: &E) {\n    let r: &E = e.clone();\n}\n"),
        ),
        (
            "statement in a function that returns one",
            importing("fn z(e: &E) -> E {\n    e.clone();\n    E::A\n}\n"),
        ),
    ]);
}

// ---------------------------------------------------------------- Unclear

#[test]
fn a_parameter_bound_again_is_not_reported() {
    let body = |b: &str| importing(&format!("fn z(e: &E) -> E {{\n{b}}}\n"));
    no_finding(vec![
        ("let", body("    let e = make();\n    e.clone()\n")),
        (
            "match",
            body("    match f() {\n        e => {\n            let r: E = e.clone();\n            r\n        }\n    }\n"),
        ),
        (
            "for",
            body("    for e in f() {\n        let r: E = e.clone();\n    }\n    E::A\n"),
        ),
        (
            "closure",
            body("    f(|e| {\n        let r: E = e.clone();\n    });\n    E::A\n"),
        ),
        (
            "field pattern",
            body("    let S { e } = f();\n    e.clone()\n"),
        ),
        (
            "tuple pattern",
            body("    let (e, _) = f();\n    e.clone()\n"),
        ),
        ("macro", body("    bind!(e);\n    e.clone()\n")),
    ]);
}

#[test]
fn another_type_is_not_reported() {
    let z = "fn z(e: &E) -> E {\n    e.clone()\n}\n";
    no_finding(vec![
        (
            "type parameter",
            used("fn z<E: Clone>(e: &E) -> E {\n    e.clone()\n}\n"),
        ),
        (
            "type parameter of an impl",
            used(&format!("struct S<E>(E);\n\nimpl<E: Clone> S<E> {{\n{z}}}\n")),
        ),
        ("other crate", used(&format!("use other::E;\n\n{z}"))),
        ("no import", used(z)),
        ("two enums", with_third("pub enum E {\n    X,\n}\n")),
        (
            "Option",
            importing("fn z(e: Option<E>) -> Option<E> {\n    e.clone()\n}\n"),
        ),
        (
            "two references",
            importing("fn z(e: &&E) -> E {\n    e.clone()\n}\n"),
        ),
        (
            "another result",
            importing("fn z(e: &E) -> F {\n    e.clone()\n}\n"),
        ),
        (
            "parameter under cfg",
            importing(
                "fn z(#[cfg(unix)] e: &E, #[cfg(not(unix))] e: &F) -> E {\n    e.clone()\n}\n",
            ),
        ),
        (
            "with an argument",
            importing("fn z(e: &E) -> E {\n    e.clone(1)\n}\n"),
        ),
    ]);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let text = ENUM.replace("Clone, ", "");
    let both = file("src/a.rs", ENUM, &text, &text);
    let on_removing = |path, text: &str| file(path, "", text, "");
    no_finding(vec![
        (
            "all on one side",
            vec![dropped(), on_removing("src/b.rs", USE)],
        ),
        (
            "used there too",
            [used(USE), vec![on_removing("src/c.rs", USE)]].concat(),
        ),
        (
            "used there too, as a path",
            [
                used(USE),
                vec![on_removing(
                    "src/c.rs",
                    "use crate::a::E;\n\nfn y(e: &E) -> E {\n    E::clone(e)\n}\n",
                )],
            ]
            .concat(),
        ),
        ("used in base", vec![dropped(), same("src/b.rs", USE)]),
        ("used in base, another added", with_third(USE)),
        ("both removed it", vec![both, new("src/b.rs", USE)]),
        (
            "never derived",
            vec![same("src/a.rs", &text), new("src/b.rs", USE)],
        ),
        (
            "only the use",
            vec![same("src/a.rs", ENUM), new("src/b.rs", USE)],
        ),
        ("only the derive", vec![dropped()]),
    ]);
}
