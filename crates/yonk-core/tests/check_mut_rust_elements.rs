//! A Rust local that holds an array literal or a `vec![..]` loses its `mut` on
//! one side while the other adds a write to one of its elements: git merges it
//! clean and the result doesn't compile (bead yonk-1lp83.263). Every case runs
//! in both side orders. Writes to a field are in `check_mut_rust_fields.rs`.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

fn rust() -> Language {
    Language::from_path("x.rs".as_ref()).expect("rust is built in")
}

/// One version of `text`: `[mut ]` is `mut ` unless `drops`, and a line that
/// starts with `+` is only there if `adds`.
fn version(text: &str, drops: bool, adds: bool) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let line = match line.strip_prefix('+') {
            Some(_) if !adds => continue,
            Some(line) => line,
            None => line,
        };
        out.push_str(&line.replace("[mut ]", if drops { "" } else { "mut " }));
        out.push('\n');
    }
    out
}

/// `[base, ours, theirs, merged]`, merged as git does it, with the side that
/// drops the `mut`: first ours, then theirs.
fn merges(base: &str, drops: &str, adds: &str) -> [([String; 4], MergeSide); 2] {
    [
        (drops, adds, MergeSide::Ours),
        (adds, drops, MergeSide::Theirs),
    ]
    .map(|(o, t, side)| {
        let merged = merge_lines(base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        let all = [base.to_string(), o.to_string(), t.to_string(), merged.text];
        for text in &all {
            let parsed = parse_entities(rust(), text);
            assert!(parsed.is_ok(), "{parsed:?}\n{text}");
        }
        assert!(all[3] != all[1] && all[3] != all[2], "no merge: {}", all[3]);
        (all, side)
    })
}

fn versions(text: &str) -> [([String; 4], MergeSide); 2] {
    let [base, drops, adds] =
        [(false, false), (true, false), (false, true)].map(|(d, a)| version(text, d, a));
    merges(&base, &drops, &adds)
}

/// The findings, without the hint that both sides edited the function.
fn run([base, ours, theirs, merged]: &[String; 4]) -> Vec<Finding> {
    let mut found = check(rust(), base, ours, theirs, merged);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

fn message(side: MergeSide, name: &str, write: &str) -> String {
    let (drops, adds) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    format!("{drops} dropped `mut` from `{name}`, but {adds} added `{write}`.")
}

fn assert_one(text: &str, write: &str) {
    for (all, side) in versions(text) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!(found[0].symbol, "p");
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, message(side, "p", write));
    }
}

fn assert_quiet(merges: [([String; 4], MergeSide); 2]) {
    for (all, _) in merges {
        let found = run(&all);
        assert!(found.is_empty(), "{found:?}\n{}", all[3]);
    }
}

fn assert_none(text: &str) {
    assert_quiet(versions(text));
}

/// A function with `let [mut ]p{decl};` and `add` as the added line.
fn body(decl: &str, add: &str) -> String {
    format!("fn f(n: i32, r: &mut [i32], mut q: [i32; 2]) -> i32 {{\n    let [mut ]p{decl};\n    one(n);\n    two();\n    three();\n+    {add}\n    p[1]\n}}\n")
}

const ARRAY: &str = " = [1, 2]";

const BASE: &str = "pub fn f() -> u32 {
    #[allow(unused_mut)]
    let mut p = [1, 2];
    let q = 4;
    let r = 5;
    let s = q + r;
    p[1] + s
}
";

const DROPS: &str = "pub fn f() -> u32 {
    let p = [1, 2];
    let q = 4;
    let r = 5;
    let s = q + r;
    p[1] + s
}
";

const ADDS: &str = "pub fn f() -> u32 {
    #[allow(unused_mut)]
    let mut p = [1, 2];
    let q = 4;
    let r = 5;
    let s = q + r;
    p[0] = 7;
    p[1] + s
}
";

/// The findings of [`check_merge`], without the hint that both sides edited
/// the function. The files are `src/a.rs` and those in `others`, which are the
/// same in every version.
fn run_files([base, ours, theirs, merged]: &[String; 4], others: &[(&str, &str)]) -> Vec<Finding> {
    let mut files = vec![FileVersions {
        path: "src/a.rs",
        base,
        ours,
        theirs,
        merged,
    }];
    files.extend(others.iter().map(|&(path, text)| FileVersions {
        path,
        base: text,
        ours: text,
        theirs: text,
        merged: text,
    }));
    let mut found = check_merge(&files);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

#[test]
fn the_beads_case_through_both_entry_points() {
    for (all, side) in merges(BASE, DROPS, ADDS) {
        let want = message(side, "p", "p[0] = 7");
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!(found[0].message, want);
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        let main = "mod a;\nfn main() {\n    a::f();\n}\n";
        let found = run_files(&all, &[("src/main.rs", main)]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!(found[0].path.as_deref(), Some("src/a.rs"));
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, want);
    }
}

#[test]
fn each_kind_of_literal_is_reported() {
    for decl in [
        ARRAY,
        " = [0; 4]",
        " = vec![1, 2]",
        " = vec![0; 4]",
        " = std::vec![1]",
        " = alloc::vec![1]",
        ": [i32; 2] = [1, 2]",
        ": Vec<i32> = vec![1]",
    ] {
        assert_one(&body(decl, "p[0] = 7;"), "p[0] = 7");
    }
}

#[test]
fn each_kind_of_element_write_is_reported() {
    for (add, write) in [
        ("p[0] = 7;", "p[0] = 7"),
        ("p[0] += 1;", "p[0] += 1"),
        ("g(&mut p[0]);", "&mut p[0]"),
        ("g(&mut p[..]);", "&mut p[..]"),
        ("if n > 1 { p[0] = 7; }", "p[0] = 7"),
        ("let mut f = || p[0] = 7;", "p[0] = 7"),
    ] {
        assert_one(&body(ARRAY, add), write);
    }
}

#[test]
fn any_other_value_is_not_reported() {
    for decl in [
        " = g()",
        " = r",
        " = &mut [1, 2]",
        " = &mut vec![1]",
        " = ([1, 2])",
        " = { [1, 2] }",
        " = [1, 2].make()",
        " = make![1, 2]",
        " = bump::vec![1, 2]",
    ] {
        for add in ["p[0] = 7;", "g(&mut p[0]);"] {
            assert_none(&body(decl, add));
        }
    }
    assert_none("fn f([mut ]p: [i32; 2]) -> i32 {\n    one();\n    two();\n    three();\n+    p[0] = 7;\n    p[1]\n}\n");
    assert_none("fn f() -> i32 {\n    let ([mut ]p, b) = ([1, 2], 3);\n    one();\n    two();\n    three();\n+    p[0] = 7;\n    p[1]\n}\n");
}

#[test]
fn a_reference_annotation_is_not_reported() {
    for decl in [": &mut [i32] = [1, 2]", ": &mut Vec<i32> = vec![1]"] {
        assert_none(&body(decl, "p[0] = 7;"));
    }
}

/// It may return a `&mut [T]`.
#[test]
fn a_vec_macro_of_the_project_is_not_reported() {
    let text = body(" = vec![1, 2]", "p[0] = 7;");
    let own = "macro_rules! vec {\n    ($($x:tt)*) => { g() };\n}\n";
    assert_none(&format!("{own}{text}"));
    assert_none(&format!("use a::vec;\n{text}"));
    for (all, _) in versions(&text) {
        let found = run_files(&all, &[("src/m.rs", "pub fn m() {}\n")]);
        assert_eq!(found.len(), 1, "{found:?}");
        let found = run_files(&all, &[("src/m.rs", own)]);
        assert!(found.is_empty(), "{found:?}");
    }
    // An array literal has nothing to do with it.
    assert_one(
        &format!("{own}{}", body(ARRAY, "p[0] = 7;")),
        "p[0] = 7",
    );
}

#[test]
fn a_shadowed_name_or_a_macro_is_not_reported() {
    for add in [
        "let p = &mut q; p[0] = 7;",
        "for p in g() { p[0] = 7; }",
        "if let Some(p) = g() { p[0] = 7; }",
        "g(|p| p[0] = 7);",
        "bind!(p); p[0] = 7;",
        "m!(p[0] = 7);",
    ] {
        assert_none(&body(ARRAY, add));
    }
}

#[test]
fn an_unclear_write_is_not_reported() {
    for add in [
        "p[0][1] = 7;",
        "p[0].x = 7;",
        "*p[0] = 7;",
        "p.x = 7;",
        "g(&p[0]);",
        "q[p[0]] = 7;",
        "p.push(1);",
    ] {
        assert_none(&body(ARRAY, add));
    }
    // An element of a struct, or a field of a `vec!`, may be behind a `Deref`.
    assert_none(&body(" = P { x: 1 }", "p[0] = 7;"));
    assert_none(&body(" = vec![1, 2]", "p.x = 7;"));
}

/// Only the value that is merged has to be a literal.
#[test]
fn a_literal_that_replaces_a_call_is_reported() {
    let text = body(" = g()", "p[0] = 7;");
    let base = version(&text, false, false);
    let adds = version(&text, false, true);
    let drops = version(&text, true, false);
    let literal = drops.replace("= g()", "= [1, 2]");
    for (all, side) in merges(&base, &literal, &adds) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].message, message(side, "p", "p[0] = 7"));
    }
    // The other way around the merged value is the call.
    let [base, adds] = [&base, &adds].map(|v| v.replace("= g()", "= [1, 2]"));
    assert_quiet(merges(&base, &drops, &adds));
}

#[test]
fn a_write_outside_the_scope_is_not_reported() {
    assert_none("fn f() {\n+    p[0] = 7;\n    one();\n    two();\n    three();\n    let [mut ]p = [1, 2];\n    g(p);\n}\n");
    assert_none("fn f() {\n    {\n        let [mut ]p = [1, 2];\n        g(p);\n    }\n    one();\n    two();\n+    p[0] = 7;\n    three();\n}\n");
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text =
        body(ARRAY, "p[0] = 7;").replace("    p[1]\n", "    four();\n    five();\n    p[1]\n");
    let base = version(&text, false, false);
    let other = base.replace("    p[1]\n", "    p[1] + 1\n");
    // The write alone, the dropped `mut` alone, then both together.
    for (drops, adds) in [(false, true), (true, false), (true, true)] {
        assert_quiet(merges(&base, &version(&text, drops, adds), &other));
    }
}

#[test]
fn code_broken_before_the_merge_is_not_reported() {
    // In base.
    let text = body(ARRAY, "p[0] = 7;");
    let base = version(&text, true, false);
    let adds = version(&text, true, true);
    let other = base.replace("[1, 2]", "[1, 3]");
    assert_quiet(merges(&base, &other, &adds));
    // In the side that drops the `mut`, which left a write behind.
    assert_none(&body(" = [1, 2];\n    p[1] = 2", "p[0] = 7;"));
    // In the side that adds the write, which dropped the `mut` as well.
    let base = version(&text, false, false);
    let drops = version(&text, true, false).replace("one(n)", "one(1)");
    let adds = version(&text, true, true);
    let merged = adds.replace("one(n)", "one(1)");
    for (ours, theirs) in [(&drops, &adds), (&adds, &drops)] {
        let all = [&base, ours, theirs, &merged].map(String::clone);
        let found = run(&all);
        assert!(found.is_empty(), "{found:?}");
    }
}

/// The side that adds the write is broken already.
#[test]
fn both_sides_dropping_the_mut_is_not_reported() {
    let text = body(ARRAY, "p[0] = 7;");
    let base = version(&text, false, false);
    let drops = version(&text, true, false).replace("two()", "two(2)");
    let adds = version(&text, true, true);
    assert_quiet(merges(&base, &drops, &adds));
}

/// Base has the same write once, which the side without the `mut` removed.
#[test]
fn a_second_write_like_one_in_base_is_reported() {
    let text = body(" = [1, 2];\n    p[0] = 7", "p[0] = 7;");
    let base = version(&text, false, false);
    let adds = version(&text, false, true);
    let drops = version(&text, true, false).replace("    p[0] = 7;\n", "");
    for (all, side) in merges(&base, &drops, &adds) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].message, message(side, "p", "p[0] = 7"));
    }
}
