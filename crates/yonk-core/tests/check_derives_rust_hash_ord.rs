//! `Hash` or `Ord` that one side removes from the derives of a Rust struct, and
//! an `s.insert(P(1))` into a `HashSet` or a `v.sort()` of a `Vec<P>` that the
//! other side adds (bead yonk-1lp83.293).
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

const STRUCT: &str = "#[derive(Clone, PartialEq, Eq, PartialOrd, Hash, Ord)]
pub struct P(pub u32);
";
const INSERT: &str = "an `insert` of a value of type `P` into a `HashSet`";
const SORT: &str = "a `sort()` of values of type `P`";
const INSERT_USE: &str = "pub fn g() -> usize {
    let mut s = std::collections::HashSet::new();
    s.insert(crate::a::P(1));
    s.len()
}
";
const SORT_USE: &str = "use crate::a::P;
pub fn g(mut v: Vec<P>) -> usize {
    v.sort();
    v.len()
}
";
/// Each new use, the trait it needs, and its description.
const USES: [(&str, &str, &str); 2] = [(INSERT_USE, "Hash", INSERT), (SORT_USE, "Ord", SORT)];

/// `text` without `, t` in its first derive.
fn dropping(text: &str, t: &str) -> String {
    let t = format!(", {t}");
    assert!(text.contains(&t), "{t} is not in\n{text}");
    text.replacen(&t, "", 1)
}

/// `src/a.rs`: `base`, whose first derive loses `t`.
fn drops(base: &str, t: &str) -> File {
    file("src/a.rs", base, &dropping(base, t), base)
}

/// [`STRUCT`], which loses `t`, and `text` in a new `src/b.rs`.
fn with(text: &str, t: &str) -> Vec<File> {
    vec![drops(STRUCT, t), new("src/b.rs", text)]
}

/// A function with `parameters` and `body`, after `top` and an import of `P`.
fn body(top: &str, parameters: &str, body: &str, t: &str) -> Vec<File> {
    let text = format!("use crate::a::P;\n{top}\nfn u({parameters}) {{\n    {body}\n}}\n");
    with(&text, t)
}

const IMPORT: &str = "use std::collections::HashSet;\n";

/// Every finding, of any kind, when `side` removes the derive.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.removing, &f.using),
                MergeSide::Theirs => (&f.using, &f.removing),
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

fn finding(side: MergeSide, t: &str, what: &str) -> Finding {
    let (s, o) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some("src/b.rs".into()),
        // `yonk check` exits 2 on any kind but `BothEdited`.
        kind: FindingKind::BrokenReference,
        symbol: "P".into(),
        side: Some(side),
        message: format!("{s} removed `{t}` from the derives of `P`, but {o} added {what}"),
    }
}

fn assert_parses(name: &str, files: &[File]) {
    let rust = Language::from_path(Path::new("x.rs")).unwrap();
    for f in files {
        for src in [&f.base, &f.removing, &f.using, &f.merged] {
            let parsed = parse_entities(rust, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

/// Exactly one finding, in `src/b.rs`, in both side orders.
fn assert_found(name: &str, files: &[File], t: &str, what: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let want = finding(side, t, what);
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
fn the_beads_cases_are_reported_once() {
    let main = "mod a;\nmod b;\nfn main() {\n    b::z();\n}\n";
    let z = "pub fn z() -> u32 {\n    0\n}\n";
    for (derives, gone, user, t, what) in [
        (
            "Clone, Hash, PartialEq, Eq",
            "Clone, PartialEq, Eq",
            INSERT_USE,
            "Hash",
            INSERT,
        ),
        (
            "PartialEq, Eq, PartialOrd, Ord",
            "PartialEq, Eq",
            SORT_USE,
            "Ord",
            SORT,
        ),
    ] {
        let [base, gone] =
            [derives, gone].map(|d| format!("#[derive({d})]\npub struct P(pub u32);\n"));
        let files = [
            same("src/main.rs", main),
            file("src/a.rs", &base, &gone, &base),
            file("src/b.rs", z, z, &format!("{z}{user}")),
        ];
        assert_found(user, &files, t, what);
    }
}

#[test]
fn every_clear_insert_is_reported() {
    for (top, parameters, text) in [
        (IMPORT, "", "let mut s = HashSet::new();\n    s.insert(P(1));"),
        (
            "use std::collections::{HashMap, HashSet};",
            "",
            "let mut s = HashSet::with_capacity(4);\n    s.insert(P(1));",
        ),
        (IMPORT, "", "let mut s = HashSet::new();\n    s.insert(P { 0: 1 });"),
        (IMPORT, "s: &mut HashSet<P>", "s.insert(make());"),
        (IMPORT, "mut s: HashSet<P>, p: P", "s.insert(p);"),
        (IMPORT, "", "let mut s: HashSet<P> = make();\n    s.insert(P(1));"),
        ("", "s: &mut std::collections::HashSet<P>", "s.insert(P(1));"),
        ("", "", "let mut s = ::std::collections::hash_set::HashSet::new();\n    s.insert(P(1));"),
        (IMPORT, "c: bool", "let mut s = HashSet::new();\n    if c {\n        s.insert(P(1));\n    }"),
        // The full path is that of `std` whatever the file imports.
        ("use hashbrown::HashSet;", "", "let mut s = std::collections::HashSet::new();\n    s.insert(P(1));"),
    ] {
        assert_found(text, &body(top, parameters, text, "Hash"), "Hash", INSERT);
    }
}

#[test]
fn every_clear_sort_is_reported() {
    for (parameters, text) in [
        ("", "let mut v: Vec<P> = make();\n    v.sort();"),
        ("v: &mut Vec<P>", "v.sort();"),
        ("v: &mut [P]", "v.sort();"),
        ("mut v: [P; 3]", "v.sort();"),
        ("mut v: Vec<crate::a::P>", "v.sort();"),
        ("mut v: Vec<P>", "f(|| {\n        v.sort();\n    });"),
    ] {
        assert_found(text, &body("", parameters, text, "Ord"), "Ord", SORT);
    }
    let two = "mut v: Vec<P>, mut w: Vec<P>";
    let files = body("", two, "v.sort();\n    w.sort();", "Ord");
    assert_found("two of them", &files, "Ord", SORT);
}

// ---------------------------------------------------------------- Not flagged

#[test]
fn a_hand_written_impl_is_not_reported() {
    let imps = [
        "impl std::hash::Hash for P {\n    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {\n        self.0.hash(h);\n    }\n}\n",
        "impl Ord for P {\n    fn cmp(&self, o: &P) -> std::cmp::Ordering {\n        self.0.cmp(&o.0)\n    }\n}\n",
    ];
    for ((user, t, _), imp) in USES.into_iter().zip(imps) {
        let own = format!("{}\n{imp}", dropping(STRUCT, t));
        let third = format!("use crate::a::P;\n\n{imp}");
        no_finding(vec![
            (
                "beside it",
                vec![
                    file("src/a.rs", STRUCT, &own, STRUCT),
                    new("src/b.rs", user),
                ],
            ),
            (
                "in another file",
                [with(user, t), vec![file("src/c.rs", "", &third, "")]].concat(),
            ),
        ]);
    }
}

#[test]
fn a_method_of_a_trait_is_not_reported() {
    for ((user, t, what), method) in USES.into_iter().zip(["insert", "sort"]) {
        let third = |text: &str| [with(user, t), vec![same("src/c.rs", text)]].concat();
        no_finding(vec![
            (
                "trait",
                third(&format!("pub trait X {{\n    fn {method}(&mut self);\n}}\n")),
            ),
            (
                "impl of a trait",
                third(&format!(
                    "impl<T> x::X for Vec<T> {{\n    fn {method}(&mut self) {{}}\n}}\n"
                )),
            ),
            ("macro in a trait", third("pub trait X {\n    methods!();\n}\n")),
        ]);
        let inherent = format!("struct M;\nimpl M {{\n    fn {method}(&mut self) {{}}\n}}\n");
        assert_found("inherent", &third(&inherent), t, what);
        // It does not hide a derive that needs the trait.
        let holder = format!("#[derive({t})]\npub struct H {{\n    p: crate::a::P,\n}}\n");
        let other = format!("pub trait X {{\n    fn {method}(&mut self);\n}}\n");
        let files = [with(&holder, t), vec![same("src/c.rs", &other)]].concat();
        let derive = format!("`#[derive({t})]` on `H`, which has a `P` field");
        assert_found("derive", &files, t, &derive);
    }
}

#[test]
fn a_function_named_like_the_struct_is_not_reported() {
    let text = "pub struct P {\n    pub n: u32,\n}\n\n#[allow(non_snake_case)]\npub fn P(n: u32) -> u32 {\n    n\n}\n";
    let base = format!("#[derive(PartialEq, Eq, Hash)]\n{text}");
    no_finding(vec![(
        "function",
        vec![drops(&base, "Hash"), new("src/b.rs", INSERT_USE)],
    )]);
}

#[test]
fn a_variable_of_an_unclear_type_is_not_reported() {
    let new_set = "let mut s = HashSet::new();";
    let hash = |parameters: &str, text: &str| body(IMPORT, parameters, text, "Hash");
    let ord = |parameters: &str, text: &str| body("", parameters, text, "Ord");
    no_finding(vec![
        ("inferred v", ord("", "let mut v = make();\n    v.sort();")),
        ("inferred s", hash("", "let mut s = make();\n    s.insert(P(1));")),
        ("Vec<Q>", ord("mut v: Vec<Q>", "v.sort();")),
        ("Vec<_>", ord("", "let mut v: Vec<_> = make();\n    v.sort();")),
        ("&Vec<P>", ord("v: &Vec<P>", "v.sort();")),
        ("Vec with two arguments", ord("mut v: Vec<P, A>", "v.sort();")),
        ("HashSet<Q>", hash("mut s: HashSet<Q>", "s.insert(P(1));")),
        ("another hasher", hash("mut s: HashSet<P, S>", "s.insert(P(1));")),
        ("another value", hash("", &format!("{new_set}\n    s.insert(Q(1));"))),
        ("inferred value", hash("p: P", &format!("{new_set}\n    s.insert(p);"))),
        ("function of P", hash("", &format!("{new_set}\n    s.insert(P::key(1));"))),
        ("field of P", hash("", &format!("{new_set}\n    s.insert(P(1).0);"))),
        ("a field", ord("h: &mut H", "h.v.sort();")),
        ("rebound v", ord("mut v: Vec<P>", "let mut v = make(v);\n    v.sort();")),
        (
            "rebound s",
            hash("", &format!("{new_set}\n    let mut s = make(s);\n    s.insert(P(1));")),
        ),
        (
            "assigned",
            hash("", &format!("{new_set}\n    s = make();\n    s.insert(P(1));")),
        ),
        ("closure parameter", ord("mut v: Vec<P>", "f(|v| v.sort());")),
        (
            "bound in a pattern",
            ord("mut v: Vec<P>", "if let Some(v) = make() {\n        v.sort();\n    }"),
        ),
        ("sort under cfg", ord("mut v: Vec<P>", "#[cfg(unix)]\n    v.sort();")),
        (
            "insert under cfg",
            hash("", &format!("{new_set}\n    #[cfg(unix)]\n    s.insert(P(1));")),
        ),
        (
            "let under cfg",
            hash("", &format!("#[cfg(unix)]\n    {new_set}\n    s.insert(P(1));")),
        ),
        (
            "type parameter",
            with("fn u<P: Ord>(mut v: Vec<P>) {\n    v.sort();\n}\n", "Ord"),
        ),
        (
            "another crate",
            with("use other::P;\n\nfn u(mut v: Vec<P>) {\n    v.sort();\n}\n", "Ord"),
        ),
    ]);
    let generic = "#[derive(PartialEq, Eq, PartialOrd, Hash, Ord)]\npub struct P<T = u32>(pub T);\n";
    for (user, t, _) in USES {
        no_finding(vec![(user, vec![drops(generic, t), new("src/b.rs", user)])]);
    }
}

#[test]
fn another_method_or_collection_is_not_reported() {
    let ord = |text: &str| body("", "mut v: Vec<P>", text, "Ord");
    let hash = |text: &str| body("use std::collections::*;", "", text, "Hash");
    no_finding(vec![
        ("sort_by", ord("v.sort_by(|a, b| a.0.cmp(&b.0));")),
        ("sort_by_key", ord("v.sort_by_key(|p| p.0);")),
        ("sort with an argument", ord("v.sort(1);")),
        ("no method", ord("sort(v);")),
        ("BTreeSet", hash("let mut s = BTreeSet::new();\n    s.insert(P(1));")),
        ("HashMap", hash("let mut s = HashMap::new();\n    s.insert(P(1), 1);")),
        ("typed BTreeSet", hash("let mut s: BTreeSet<P> = make();\n    s.insert(P(1));")),
        ("Vec", hash("let mut s = Vec::new();\n    s.insert(P(1));")),
        ("another function", hash("let mut s = HashSet::from(x);\n    s.insert(P(1));")),
    ]);
}

#[test]
fn a_set_or_vec_of_another_type_is_not_reported() {
    let text = "let mut s = HashSet::new();\n    s.insert(P(1));";
    let typed = "let mut s: HashSet<P> = make();\n    s.insert(P(1));";
    for top in [
        "",
        "use hashbrown::HashSet;",
        "use hashbrown::{HashMap, HashSet};",
        "use x::Y as HashSet;",
        "use std::collections::BTreeSet as HashSet;",
        "struct HashSet;",
        "type HashSet<T> = Vec<T>;",
        "use std::collections::HashSet;\nuse x::*;",
        "use std::collections::HashSet;\nmod m {\n    use hashbrown::HashSet;\n}",
    ] {
        no_finding(vec![
            (top, body(top, "", text, "Hash")),
            (top, body(top, "", typed, "Hash")),
        ]);
    }
    for top in [
        "struct Vec<T>(T);",
        "use heapless::Vec;",
        "use x::Y as Vec;",
        "type Vec<T> = Q<T>;",
        "use x::*;",
        "extern crate x as Vec;",
    ] {
        no_finding(vec![(top, body(top, "mut v: Vec<P>", "v.sort();", "Ord"))]);
    }
    let of_std = body("use std::vec::Vec;", "mut v: Vec<P>", "v.sort();", "Ord");
    assert_found("Vec of std", &of_std, "Ord", SORT);
}

// ---------------------------------------------------------------- Not the merge

#[test]
fn a_use_the_merge_did_not_break_is_not_reported() {
    for (user, t, _) in USES {
        let gone = dropping(STRUCT, t);
        let both = file("src/a.rs", STRUCT, &gone, &gone);
        let on_removing = |path| file(path, "", user, "");
        // Broken on the removing side, but too unclear there to be reported.
        let unclear = format!("{user}\nuse other::*;\n");
        no_finding(vec![
            (
                "all on one side",
                vec![drops(STRUCT, t), on_removing("src/b.rs")],
            ),
            (
                "used there too",
                [with(user, t), vec![on_removing("src/c.rs")]].concat(),
            ),
            (
                "used there too, unclear",
                [with(user, t), vec![same("src/c.rs", &unclear)]].concat(),
            ),
            (
                "used in base",
                vec![drops(STRUCT, t), same("src/b.rs", user)],
            ),
            (
                "used in base, another added",
                [with(user, t), vec![same("src/c.rs", user)]].concat(),
            ),
            ("both removed it", vec![both, new("src/b.rs", user)]),
            (
                "never derived",
                vec![same("src/a.rs", &gone), new("src/b.rs", user)],
            ),
            (
                "only the use",
                vec![same("src/a.rs", STRUCT), new("src/b.rs", user)],
            ),
            ("only the derive", vec![drops(STRUCT, t)]),
        ]);
    }
}
