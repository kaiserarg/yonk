//! A trait one side removes from the derives of a Rust struct, and a use of it
//! the other side adds as `let q = p;` with a later read of `p` (`Copy`), or as
//! `get`, `insert` or `contains_key` on a `HashMap<P, _>` (`Hash`), bead
//! yonk-1lp83.415.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that removes the
/// derive, on the side that adds the use, and merged.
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

const COPY_P: &str = "#[derive(Clone, Copy)]\npub struct P(pub u32);\n";
const HASH_P: &str = "#[derive(PartialEq, Eq, Hash)]\npub struct P(pub u32);\n";
const OLD: &str = "pub fn z() -> u32 {\n    1\n}\n";

/// `src/a.rs` as `base` loses `t`.
fn losing(base: &str, t: &str) -> File {
    let cut = format!(", {t}");
    assert!(base.contains(&cut), "{t} is not in {base}");
    file("src/a.rs", base, &base.replacen(&cut, "", 1), base)
}

/// `src/b.rs` gains `items`.
fn adding(items: &str) -> File {
    let using = format!("{OLD}\n{items}");
    file("src/b.rs", OLD, OLD, &using)
}

/// A function of `src/b.rs`.
fn func(parameters: &str, body: &str) -> String {
    format!("pub fn g({parameters}) -> u32 {{\n    {body}\n}}\n")
}

/// The bead's `Copy` case, with another function.
fn copy(parameters: &str, body: &str) -> Vec<File> {
    let items = format!("use crate::a::P;\n\n{}", func(parameters, body));
    vec![losing(COPY_P, "Copy"), adding(&items)]
}

const IMPORT: &str = "use crate::a::P;\nuse std::collections::HashMap;\n";

/// The bead's `Hash` case, with other imports and another function.
fn hash_with(imports: &str, parameters: &str, body: &str) -> Vec<File> {
    let items = format!("{imports}\n{}", func(parameters, body));
    vec![losing(HASH_P, "Hash"), adding(&items)]
}

fn hash(parameters: &str, body: &str) -> Vec<File> {
    hash_with(IMPORT, parameters, body)
}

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
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some("src/b.rs".into()),
            kind: FindingKind::BrokenReference,
            symbol: "P".into(),
            side: Some(side),
            message: format!("{s} removed `{t}` from the derives of `P`, but {o} added {what}"),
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

const MOVED: &str = "a read of a value of type `P` after `let` moved it";

fn called(method: &str) -> String {
    format!("a call of `{method}` on a `HashMap` with keys of type `P`")
}

#[test]
fn the_cases_of_the_bead() {
    let items = func("p: crate::a::P", "let q = p;\n    q.0 + p.0");
    let files = [losing(COPY_P, "Copy"), adding(&items)];
    assert_found("copy_drop", &files, "Copy", MOVED);
    let items = "pub fn g(m: &std::collections::HashMap<crate::a::P, u32>) -> Option<&u32> {
    m.get(&crate::a::P(1))
}
";
    let files = [losing(HASH_P, "Hash"), adding(items)];
    assert_found("map_key", &files, "Hash", &called("get"));
}

#[test]
fn every_clear_read_after_a_move_is_reported() {
    for (parameters, body) in [
        ("p: P", "let q = p;\n    p.0 + q.0"),
        ("mut p: P", "let mut q = p;\n    q.0 += p.0;\n    q.0"),
        ("p: P", "let q: P = p;\n    q.0 + p.0"),
        ("", "let p: P = P(1);\n    let q = p;\n    q.0 + p.0"),
        ("p: P", "let q = p;\n    let n = p.0;\n    q.0 + n"),
        ("p: P", "let _q = p;\n    let r = p;\n    r.0"),
        ("p: P", "let q = p;\n    take(&p) + q.0"),
        ("p: P", "let q = p;\n    take(p) + q.0"),
        (
            "p: P",
            "let q = p;\n    if q.0 > 0 {\n        p.0\n    } else {\n        0\n    }",
        ),
        ("p: P", "let q = p;\n    return q.0 + p.0;"),
        ("p: P", "let q = p;\n    q.0 + (p.0 as u32)"),
        (
            "p: P",
            "let q = p;\n    let mut n = q.0;\n    n = p.0;\n    n",
        ),
        ("p: P", "let q = p;\n    p.0"),
        ("p: P", "let q = p;\n    let r = p;\n    q.0 + r.0"),
        (
            "c: bool, p: P",
            "if c {\n        let q = p;\n        return q.0 + p.0;\n    }\n    0",
        ),
    ] {
        assert_found(body, &copy(parameters, body), "Copy", MOVED);
    }
}

#[test]
fn every_clear_call_on_a_map_is_reported() {
    for (parameters, body, method) in [
        (
            "m: HashMap<P, u32>",
            "m.get(&P(1)).copied().unwrap_or(0)",
            "get",
        ),
        (
            "m: &mut HashMap<P, u32>",
            "m.insert(P(1), 2);\n    0",
            "insert",
        ),
        (
            "mut m: HashMap<P, u32>",
            "m.insert(P(1), 2);\n    0",
            "insert",
        ),
        (
            "m: &HashMap<P, u32>",
            "u32::from(m.contains_key(&P(1)))",
            "contains_key",
        ),
        (
            "",
            "let m: HashMap<P, u32> = HashMap::new();\n    u32::from(m.contains_key(&P(1)))",
            "contains_key",
        ),
        (
            "m: &HashMap<P, u32>, k: P",
            "m.get(&k).copied().unwrap_or(0)",
            "get",
        ),
        (
            "m: &std::collections::hash_map::HashMap<P, u32>",
            "m.get(&P(1)).copied().unwrap_or(0)",
            "get",
        ),
    ] {
        assert_found(body, &hash(parameters, body), "Hash", &called(method));
    }
}

#[test]
fn a_hand_written_impl_is_not_flagged() {
    let with = |base: &str, t: &str, imp: &str| {
        let after = base.replacen(&format!(", {t}"), "", 1) + imp;
        file("src/a.rs", base, &after, base)
    };
    let copy_impl = "\nimpl Copy for P {}\n";
    let hash_impl = "\nimpl std::hash::Hash for P {\n    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {\n        self.0.hash(h)\n    }\n}\n";
    let moved = copy("p: P", "let q = p;\n    q.0 + p.0").pop().unwrap();
    let got = hash("m: &HashMap<P, u32>", "m.get(&P(1)).copied().unwrap_or(0)")
        .pop()
        .unwrap();
    no_finding(vec![
        ("impl Copy", vec![with(COPY_P, "Copy", copy_impl), moved]),
        ("impl Hash", vec![with(HASH_P, "Hash", hash_impl), got]),
    ]);
}

#[test]
fn a_value_assigned_again_is_not_flagged() {
    let cases = [
        "let q = p;\n    p = P(2);\n    q.0 + p.0",
        "let q = p;\n    let p = P(2);\n    q.0 + p.0",
        "let q = p;\n    (p, _) = (P(2), 0);\n    q.0 + p.0",
        "let q = p;\n    if q.0 > 0 {\n        p = P(2);\n    }\n    p = P(3);\n    p.0",
    ];
    no_finding(cases.map(|b| (b, copy("mut p: P", b))).into());
}

#[test]
fn a_move_and_a_read_in_different_branches_are_not_flagged() {
    let cases = [
        "if c {\n        let q = p;\n        q.0\n    } else {\n        p.0\n    }",
        "match c {\n        true => {\n            let q = p;\n            q.0\n        }\n        false => p.0,\n    }",
        "if c {\n        let q = p;\n        return q.0;\n    }\n    p.0",
        "let f = || {\n        let q = p;\n        q.0\n    };\n    f()",
    ];
    no_finding(cases.map(|b| (b, copy("c: bool, p: P", b))).into());
}

#[test]
fn what_is_no_move_or_no_read_is_not_flagged() {
    let cases = [
        "let q = p.0;\n    q + p.0",
        "let _ = p;\n    p.0",
        "let ref q = p;\n    q.0 + p.0",
        "let q = &p;\n    q.0 + p.0",
        "let q = p;\n    let _ = p.0;\n    q.0",
        "let q = p;\n    _ = p.0;\n    q.0",
        "let q = p;\n    let _ = p;\n    q.0",
        "let q = p;\n    match p.0 {\n        _ => q.0,\n    }",
        "let n = p.0;\n    let q = p;\n    q.0 + n",
        "#[cfg(unix)]\n    let q = p;\n    p.0",
        "let q = p;\n    #[cfg(unix)]\n    let n = p.0;\n    0",
    ];
    no_finding(cases.map(|b| (b, copy("p: P", b))).into());
}

#[test]
fn a_reference_is_not_flagged() {
    no_finding(vec![
        ("&P", copy("p: &P", "let q = p;\n    q.0 + p.0")),
        ("&mut P", copy("p: &mut P", "let q = p;\n    q.0")),
        (
            "local",
            copy("o: &P", "let p: &P = o;\n    let q = p;\n    q.0 + p.0"),
        ),
    ]);
}

#[test]
fn a_key_not_written_as_p_is_not_flagged() {
    let get = "m.get(&P(1)).copied().unwrap_or(0)";
    no_finding(vec![
        ("&P key", hash("m: &HashMap<&P, u32>", "m.len() as u32")),
        (
            "another key",
            hash("m: &HashMap<u32, P>", "m.get(&1).map_or(0, |p| p.0)"),
        ),
        ("an alias", hash("m: &Keys", get)),
        (
            "inferred",
            hash(
                "",
                "let m = HashMap::from([(P(1), 1)]);\n    u32::from(m.contains_key(&P(1)))",
            ),
        ),
        ("a hasher", hash("m: &HashMap<P, u32, S>", get)),
        (
            "a field",
            hash("h: &H", "h.m.get(&P(1)).copied().unwrap_or(0)"),
        ),
        (
            "another method",
            hash("m: &HashMap<P, u32>", "m.len() as u32"),
        ),
        (
            "insert through &",
            hash("m: &HashMap<P, u32>", "m.insert(P(1), 2);\n    0"),
        ),
        (
            "bound again",
            hash(
                "m: &HashMap<P, u32>",
                "let m = other(m);\n    m.get(&P(1)).copied().unwrap_or(0)",
            ),
        ),
    ]);
}

#[test]
fn a_hash_map_that_may_be_another_type_is_not_flagged() {
    let body = "m.get(&P(1)).copied().unwrap_or(0)";
    let with = |imports: &str| hash_with(imports, "m: &HashMap<P, u32>", body);
    no_finding(vec![
        (
            "another crate",
            with("use crate::a::P;\nuse hashbrown::HashMap;\n"),
        ),
        (
            "its own",
            with("use crate::a::P;\nuse crate::map::HashMap;\n"),
        ),
        (
            "renamed",
            with("use crate::a::P;\nuse std::collections::BTreeMap as HashMap;\n"),
        ),
        (
            "a glob",
            with("use crate::a::P;\nuse crate::prelude::*;\nuse std::collections::HashMap;\n"),
        ),
        ("not imported", with("use crate::a::P;\n")),
        (
            "defined",
            with("use crate::a::P;\ntype HashMap<K, V> = Vec<(K, V)>;\n"),
        ),
    ]);
}

#[test]
fn a_trait_method_of_the_same_name_is_not_flagged() {
    let mut files = hash("m: &HashMap<P, u32>", "m.get(&P(1)).copied().unwrap_or(0)");
    let user = files.pop().unwrap();
    let t = "pub trait T {\n    fn get(&self) {}\n}\n";
    files.push(user);
    files.push(file("src/t.rs", t, t, t));
    no_finding(vec![("a trait's get", files)]);
}

#[test]
fn a_generic_p_is_not_flagged() {
    let generic =
        |t: &str| format!("#[derive(PartialEq, Eq, {t})]\npub struct P<T = u32>(pub T);\n");
    let user = |items: &str| adding(&format!("{IMPORT}\n{items}"));
    no_finding(vec![
        (
            "moved",
            vec![
                losing(&generic("Clone, Copy"), "Copy"),
                user(&func("p: P", "let q = p;\n    q.0 + p.0")),
            ],
        ),
        (
            "a key",
            vec![
                losing(&generic("Hash"), "Hash"),
                user(&func(
                    "m: &HashMap<P, u32>",
                    "m.len() as u32 + u32::from(m.contains_key(&P(1)))",
                )),
            ],
        ),
    ]);
}

/// The side that removes the derive has the use too.
#[test]
fn a_use_already_broken_on_one_side_is_not_flagged() {
    let body = |t: &str| {
        let (user, base) = match t {
            "Copy" => (func("p: P", "let q = p;\n    q.0 + p.0"), COPY_P),
            _ => (
                func("m: &HashMap<P, u32>", "u32::from(m.contains_key(&P(1)))"),
                HASH_P,
            ),
        };
        let old = format!("{IMPORT}\n{OLD}");
        let broken = format!("{old}\n{}", user.replace("fn g", "fn h"));
        let new = format!("{IMPORT}\n{}\n{OLD}", user);
        vec![losing(base, t), file("src/b.rs", &old, &broken, &new)]
    };
    no_finding(vec![("Copy", body("Copy")), ("Hash", body("Hash"))]);
}

/// Each side alone does not compile: nothing for the merge to report.
#[test]
fn the_derive_and_the_use_on_one_side_are_not_flagged() {
    let both = |base: &str, t: &str, items: &str| {
        let after = base.replacen(&format!(", {t}"), "", 1);
        let using = format!("{OLD}\n{items}");
        vec![
            file("src/a.rs", base, &after, base),
            file("src/b.rs", OLD, &using, OLD),
        ]
    };
    let moved = format!(
        "use crate::a::P;\n\n{}",
        func("p: P", "let q = p;\n    q.0 + p.0")
    );
    let got = format!(
        "{IMPORT}\n{}",
        func("m: &HashMap<P, u32>", "u32::from(m.contains_key(&P(1)))")
    );
    no_finding(vec![
        ("Copy", both(COPY_P, "Copy", &moved)),
        ("Hash", both(HASH_P, "Hash", &got)),
    ]);
}

#[test]
fn what_is_unclear_is_not_flagged() {
    let cases = [
        "let q = p;\n    if q.0 > 0 {\n        panic!();\n    }\n    p.0",
        "let q = p;\n    match p {\n        _ => q.0,\n    }",
        "let q = p;\n    println!(\"{}\", p.0);\n    q.0",
        "let q = p;\n    p.0 = 1;\n    q.0",
    ];
    no_finding(cases.map(|b| (b, copy("mut p: P", b))).into());
}
