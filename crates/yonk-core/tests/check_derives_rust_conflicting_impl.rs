//! A standard trait that one side adds to the derives of a Rust struct or enum,
//! and an `impl` of it that the other side writes by hand: `E0119` (bead
//! yonk-1lp83.323).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that adds the derive,
/// on the side that adds the impl, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    deriving: String,
    implementing: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, deriving: &str, implementing: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(deriving, implementing);
    assert_eq!(merged, merge(implementing, deriving), "{path}");
    File {
        path,
        base: base.into(),
        deriving: deriving.into(),
        implementing: implementing.into(),
        merged,
    }
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file the implementing side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const MAIN: &str = "mod a;\nmod u;\nfn main() {}\n";
const P: &str = "pub struct P {\n    pub n: u32,\n}\n";
const Z: &str = "pub fn z() {}\n";
const DEFAULT: &str = "
impl Default for crate::a::P {
    fn default() -> Self {
        crate::a::P { n: 1 }
    }
}
";
const CLONE: &str = "
use crate::a::P;

impl Clone for P {
    fn clone(&self) -> P {
        P { n: self.n }
    }
}
";
const EQ: &str = "
use crate::a::P;

impl PartialEq for P {
    fn eq(&self, o: &P) -> bool {
        self.n == o.n
    }
}
";
const DEBUG: &str = "
impl std::fmt::Debug for crate::a::P {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(\"P\")
    }
}
";

/// `src/a.rs`: `base`, whose `pub struct P` or `pub enum P` gains a derive.
fn derives(base: &str, t: &str) -> File {
    let at = ["pub struct P", "pub enum P"]
        .iter()
        .find_map(|item| base.find(item))
        .unwrap();
    let (above, item) = base.split_at(at);
    let deriving = format!("{above}#[derive({t})]\n{item}");
    file("src/a.rs", base, &deriving, base)
}

/// `src/u.rs`: [`Z`], and `text` that the implementing side adds.
fn adds(text: &str) -> File {
    file("src/u.rs", Z, Z, &format!("{Z}{text}"))
}

/// `src/main.rs`, a `P` that gains `t`, and an addition to `src/u.rs`.
fn case(t: &str, text: &str) -> Vec<File> {
    with(MAIN, P, t, text)
}

fn with(main: &str, a: &str, t: &str, text: &str) -> Vec<File> {
    vec![same("src/main.rs", main), derives(a, t), adds(text)]
}

/// Every finding, of any kind, when `side` adds the derive.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.deriving, &f.implementing),
                MergeSide::Theirs => (&f.implementing, &f.deriving),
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
    for f in files.iter().filter(|f| f.path.ends_with(".rs")) {
        for src in [&f.base, &f.deriving, &f.implementing, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `path`, in both side orders.
fn assert_found(name: &str, files: &[File], path: &str, t: &str) {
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
            symbol: "P".into(),
            side: Some(side),
            message: format!(
                "{s} added `{t}` to the derives of `P`, but {o} added `impl {t} for P`"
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
fn the_cases_of_the_bead() {
    let toml = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    for (name, t, text) in [
        ("rs-derive-impl", "Default", DEFAULT),
        ("rs-derive-clone", "Clone", CLONE),
        ("rs-derive-partialeq", "PartialEq", EQ),
    ] {
        let mut files = case(t, text);
        files.push(same("Cargo.toml", toml));
        assert_found(name, &files, "src/u.rs", t);
    }
}

#[test]
fn other_ways_to_write_the_impl() {
    let fmt = DEBUG.replace("std::fmt::", "fmt::");
    let fmt = format!("\nuse std::fmt;\n{fmt}");
    let imported = DEBUG.replace("impl std::fmt::Debug", "impl Debug");
    let imported = format!("\nuse std::fmt::Debug;\n{imported}");
    let inline = format!("\nmod m {{\n{CLONE}}}\n");
    for (name, t, text) in [
        ("full path", "Debug", DEBUG.to_string()),
        ("module", "Debug", fmt),
        ("import", "Debug", imported),
        ("argument", "PartialEq", EQ.replace("PartialEq", "PartialEq<P>")),
        ("Self", "PartialEq", EQ.replace("PartialEq", "PartialEq<Self>")),
        ("inline module", "Clone", inline),
        ("lint", "Clone", CLONE.replace("impl", "#[allow(clippy::all)]\nimpl")),
        ("two derives", "Debug, Clone", CLONE.to_string()),
        ("full derive", "std::clone::Clone", CLONE.to_string()),
    ] {
        let want = t.rsplit([':', ' ']).next().unwrap();
        assert_found(name, &case(t, &text), "src/u.rs", want);
    }
}

#[test]
fn other_places() {
    let implementing = format!("{P}{}", CLONE.replace("use crate::a::P;\n", ""));
    let deriving = format!("#[derive(Clone)]\n{P}");
    let one = [file("src/a.rs", P, &deriving, &implementing)];
    assert_found("same file", &one, "src/a.rs", "Clone");

    let e = "pub enum P {\n    A,\n}\n";
    let imp = DEFAULT.replace("P { n: 1 }", "P::A");
    assert_found("enum", &with(MAIN, e, "Default", &imp), "src/u.rs", "Default");

    let files = [same("src/main.rs", MAIN), derives(P, "Clone"), new("src/u.rs", CLONE)];
    assert_found("new file", &files, "src/u.rs", "Clone");

    let other = "impl PartialEq<u32> for P {\n    fn eq(&self, o: &u32) -> bool {\n        self.n == *o\n    }\n}\n";
    let files = with(MAIN, &format!("{P}\n{other}"), "PartialEq", EQ);
    assert_found("another argument in base", &files, "src/u.rs", "PartialEq");
}

#[test]
fn an_impl_for_another_type_or_argument() {
    let other = "\nuse crate::a::P;\n\npub struct Other;\n\nimpl PartialEq<Other> for P {\n    fn eq(&self, _: &Other) -> bool {\n        true\n    }\n}\n";
    let of_ref = EQ.replace("PartialEq for P", "PartialEq<P> for &P");
    let own_p = "\npub mod q {\n    pub struct Q;\n}\nuse q::Q as P;\n\nimpl Clone for P {\n    fn clone(&self) -> P {\n        Q\n    }\n}\n";
    let generic = "pub struct P<T> {\n    pub n: T,\n}\n";
    let concrete = CLONE.replace("for P", "for P<u32>").replace("-> P", "-> P<u32>");
    let any = concrete
        .replace("impl", "impl<T: Copy>")
        .replace("<u32>", "<T>");
    no_finding(vec![
        ("PartialEq<Other>", case("PartialEq", other)),
        ("&P", case("PartialEq", &of_ref)),
        ("&P without argument", case("PartialEq", &EQ.replace("for P", "for &P"))),
        ("another P", case("Clone", own_p)),
        ("a path to elsewhere", case("Clone", &CLONE.replace("crate::a", "other::a"))),
        ("P<u32>", with(MAIN, generic, "Clone", &concrete)),
        ("P<T>", with(MAIN, generic, "Clone", &any)),
        ("another trait", case("Debug", CLONE)),
        ("negative", case("Clone", "\nimpl !Clone for crate::a::P {}\n")),
    ]);
}

#[test]
fn a_cfg_may_take_one_out() {
    let gated_impl = CLONE.replace("impl", "#[cfg(test)]\nimpl");
    let in_module = format!("\n#[cfg(test)]\nmod t {{\n{CLONE}}}\n");
    let on_struct = format!("#[cfg(unix)]\n{P}");
    let on_module = format!("#[cfg(unix)]\npub mod m {{\n{P}}}\n");
    let of_m = CLONE.replace("crate::a::P", "crate::a::m::P");
    let whole = format!("#![cfg(unix)]\n{P}");
    let gate = |m: &str| MAIN.replace(m, &format!("#[cfg(unix)]\n{m}"));
    let attr = format!("#[cfg_attr(unix, derive(Clone))]\n{P}");
    let cfg_attr = vec![same("src/main.rs", MAIN), file("src/a.rs", P, &attr, P), adds(CLONE)];
    let file_cfg = vec![
        same("src/main.rs", MAIN),
        derives(P, "Clone"),
        new("src/u.rs", &format!("#![cfg(unix)]\n{CLONE}")),
    ];
    no_finding(vec![
        ("impl", case("Clone", &gated_impl)),
        ("module of the impl", case("Clone", &in_module)),
        ("struct", with(MAIN, &on_struct, "Clone", CLONE)),
        ("module of the struct", with(MAIN, &on_module, "Clone", &of_m)),
        ("file of the struct", with(MAIN, &whole, "Clone", CLONE)),
        ("file of the impl", file_cfg),
        ("mod a;", with(&gate("mod a;"), P, "Clone", CLONE)),
        ("mod u;", with(&gate("mod u;"), P, "Clone", CLONE)),
        ("cfg_attr", cfg_attr),
    ]);
    // The same struct in a module without a `cfg` is reported.
    let files = with(MAIN, &on_module.replace("#[cfg(unix)]\n", ""), "Clone", &of_m);
    assert_found("no cfg", &files, "src/u.rs", "Clone");
}

#[test]
fn a_name_that_may_mean_another_trait() {
    let a = |top: &str| format!("{top}\n{P}");
    let as_debug = DEBUG.replace("impl std::fmt::Debug", "impl Debug");
    let as_debug = format!("\nuse std::fmt::Display as Debug;\n{as_debug}");
    let own_fmt = DEBUG.replace("impl std::fmt::Debug", "impl fmt::Debug");
    let own_mod = format!("\nmod fmt {{}}\n{own_fmt}");
    let hidden = format!("\nuse std::fmt;\n\nmod m {{\n    mod fmt {{}}\n{own_fmt}}}\n");
    let foreign_fmt = format!("\nuse x::fmt;\n{own_fmt}");
    let mut opaque = case("Clone", CLONE);
    opaque.push(same("src/x.rs.in", "impl Clone for P {}\n"));
    no_finding(vec![
        ("derive_more", with(MAIN, &a("use derive_more::Default;"), "Default", DEFAULT)),
        ("derive_more in a list", case("Clone", &format!("\nuse x::{{Y, Clone}};\n{CLONE}"))),
        ("own trait", case("Default", &format!("\ntrait Default {{}}\n{DEFAULT}"))),
        ("Display as Debug", case("Debug", &as_debug)),
        ("glob at the struct", with(MAIN, &a("use x::*;"), "Default", DEFAULT)),
        ("glob at the impl", case("Default", &format!("\nuse x::*;\n{DEFAULT}"))),
        (
            "macro_use",
            with(&format!("#[macro_use]\nextern crate x;\n{MAIN}"), P, "Default", DEFAULT),
        ),
        ("path of another crate", case("Clone", &CLONE.replace("impl ", "impl x::y::"))),
        ("module of the file", case("Debug", &own_mod)),
        ("module below an import", case("Debug", &hidden)),
        ("module of another crate", case("Debug", &foreign_fmt)),
        ("a file we can't parse", opaque),
    ]);
}

#[test]
fn an_impl_that_may_not_apply() {
    let conditional = CLONE.replace("for P {", "for P\nwhere\n    u32: Copy,\n{");
    let in_function = format!("\nfn f() {{\n{CLONE}}}\n");
    let by_path = format!("\nfn f() {{\n{DEFAULT}}}\n");
    let changed = CLONE.replace("impl", "#[x::skip]\nimpl");
    let in_macro = format!("\nx::m! {{\n{CLONE}}}\n");
    let attr = format!("#[x::y]\n#[derive(Clone)]\n{P}");
    no_finding(vec![
        ("where", case("Clone", &conditional)),
        ("function", case("Clone", &in_function)),
        ("function, full path", case("Default", &by_path)),
        ("attribute", case("Clone", &changed)),
        ("macro", case("Clone", &in_macro)),
        (
            "new attribute",
            vec![same("src/main.rs", MAIN), file("src/a.rs", P, &attr, P), adds(CLONE)],
        ),
    ]);
}

#[test]
fn broken_before_or_on_one_side_only() {
    let derived = format!("#[derive(Clone)]\n{P}");
    let implemented = format!("{Z}{CLONE}");
    let main = || same("src/main.rs", MAIN);
    let twice = format!("{CLONE}\nimpl Clone for crate::a::P {{\n    fn clone(&self) -> Self {{\n        Self {{ n: 1 }}\n    }}\n}}\n");
    let p_twice = format!("{P}\npub mod m {{\n{P}}}\n");
    no_finding(vec![
        (
            "both on the deriving side, and the impl on the other",
            vec![
                main(),
                derives(P, "Clone"),
                file("src/u.rs", Z, &implemented, &implemented),
            ],
        ),
        (
            "both on one side, the other unchanged",
            vec![
                main(),
                derives(P, "Clone"),
                file("src/u.rs", Z, &implemented, Z),
            ],
        ),
        (
            "both on the implementing side",
            vec![main(), file("src/a.rs", P, P, &derived), adds(CLONE)],
        ),
        (
            "the derive on both sides",
            vec![main(), file("src/a.rs", P, &derived, &derived), adds(CLONE)],
        ),
        (
            "an impl of base",
            vec![
                main(),
                derives(P, "Clone"),
                file("src/u.rs", &implemented, &implemented, &format!("{implemented}\nfn y() {{}}\n")),
            ],
        ),
        ("two impls", case("Clone", &twice)),
        ("P is defined twice", with(MAIN, &p_twice, "Clone", CLONE)),
        ("only a derive", vec![main(), derives(P, "Clone"), same("src/u.rs", Z)]),
        ("only an impl", vec![main(), same("src/a.rs", P), adds(CLONE)]),
    ]);
}
