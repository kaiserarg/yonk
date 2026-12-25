//! A Rust local that holds a struct literal loses its `mut` on one side while
//! the other adds a write to one of its fields: git merges it clean and the
//! result doesn't compile (bead yonk-1lp83.124). Every case runs in both side
//! orders. Writes to the local itself are in `check_mut_rust.rs`.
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

/// A function whose local `p` has `value`, with `add` as the added line.
fn body(value: &str, add: &str) -> String {
    format!("fn f(n: i32, r: &mut P, mut q: P) -> i32 {{\n    let [mut ]p = {value};\n    one(n);\n    two();\n    three();\n+    {add}\n    p.x\n}}\n")
}

const LITERAL: &str = "P { x: 1 }";

const BASE: &str = "pub struct P {
    pub x: i32,
}

pub fn z() -> i32 {
    let mut p = P { x: 1 };
    p.x = 2;
    let a = 1;
    let b = 2;
    let c = 3;
    p.x + a + b + c
}
";

const DROPS: &str = "pub struct P {
    pub x: i32,
}

pub fn z() -> i32 {
    let p = P { x: 2 };
    let a = 1;
    let b = 2;
    let c = 3;
    p.x + a + b + c
}
";

const ADDS: &str = "pub struct P {
    pub x: i32,
}

pub fn z() -> i32 {
    let mut p = P { x: 1 };
    p.x = 2;
    let a = 1;
    let b = 2;
    let c = 3;
    p.x = 5;
    p.x + a + b + c
}
";

#[test]
fn the_beads_case_through_both_entry_points() {
    for (all, side) in merges(BASE, DROPS, ADDS) {
        let want = message(side, "p", "p.x = 5");
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!(found[0].message, want);
        let [base, ours, theirs, merged] = &all;
        let mut found = check_merge(&[FileVersions {
            path: "src/lib.rs",
            base,
            ours,
            theirs,
            merged,
        }]);
        // Any other kind makes `yonk check` exit 2.
        found.retain(|f| f.kind != FindingKind::BothEdited);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("src/lib.rs"));
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, want);
    }
}

#[test]
fn each_kind_of_field_write_is_reported() {
    let cases = [
        ("p.x = 5;", "p.x = 5"),
        ("p.x += 1;", "p.x += 1"),
        ("p.x\n+        = 5;", "p.x = 5"),
        ("g(&mut p.x);", "&mut p.x"),
        ("if n > 1 { p.x = 5; }", "p.x = 5"),
        ("let mut f = || p.x = 5;", "p.x = 5"),
        ("p.x = 5; p = q;", "p.x = 5"),
        ("p = q; p.x = 5;", "p = q"),
    ];
    for (add, write) in cases {
        assert_one(&body(LITERAL, add), write);
    }
}

#[test]
fn each_kind_of_struct_literal_is_reported() {
    for value in [
        "m::P::<i32> { x: 1 }",
        "P { ..q }",
        "P {\n        x: 1,\n    }",
    ] {
        assert_one(&body(value, "p.x = 5;"), "p.x = 5");
    }
    assert_one(&body("P { 0: 1 }", "p.0 = 5;"), "p.0 = 5");
    let method = body("Self { x: 1 }", "p.x = 5;");
    assert_one(&format!("impl P {{\n{method}}}\n"), "p.x = 5");
}

/// Only the value that is merged has to be a literal.
#[test]
fn a_literal_that_replaces_a_call_is_reported() {
    let text = body("P::new()", "p.x = 5;");
    let base = version(&text, false, false);
    let drops = version(&text, true, false).replace("P::new()", "P { x: 2 }");
    let adds = version(&text, false, true);
    for (all, side) in merges(&base, &drops, &adds) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].message, message(side, "p", "p.x = 5"));
    }
    // The other way around the merged value is the call.
    let drops = version(&text, true, false);
    let [base, adds] = [&base, &adds].map(|v| v.replace("P::new()", LITERAL));
    assert_quiet(merges(&base, &drops, &adds));
}

#[test]
fn a_value_that_is_not_a_struct_literal_is_not_reported() {
    for value in [
        "P::new()",
        "r",
        "&mut q",
        "&mut P { x: 1 }",
        "P { x: 1 }.make()",
        "(P { x: 1 })",
        "{ P { x: 1 } }",
        "make!(P { x: 1 })",
    ] {
        for add in ["p.x = 5;", "g(&mut p.x);"] {
            assert_none(&body(value, add));
        }
    }
    assert_none("fn f([mut ]p: P) -> i32 {\n    one();\n    two();\n    three();\n+    p.x = 5;\n    p.x\n}\n");
}

#[test]
fn a_shadowed_name_is_not_reported() {
    for add in [
        "let p = &mut q; p.x = 5;",
        "let (p, _) = g(); p.x = 5;",
        "if let Some(p) = g() { p.x = 5; }",
        "for p in g() { p.x = 5; }",
        "match g() { Some(p) => p.x = 5, _ => {} }",
        "g(|p: &mut P| p.x = 5);",
        "g(|p| p.x = 5);",
        "bind!(p); p.x = 5;",
    ] {
        assert_none(&body(LITERAL, add));
    }
}

#[test]
fn an_unclear_write_is_not_reported() {
    // Compiles without the `mut`: `p.a` is a `&mut`.
    assert_none(&body("P { a: &mut q }", "p.a.b = 5;"));
    for add in [
        "*p.x = 5;",
        "p[0] = 5;",
        "p.x[0] = 5;",
        "p.x.push(1);",
        "m!(p.x = 5);",
        "g(&p.x);",
        "q.p = 5;",
        "q.x = p.x;",
    ] {
        assert_none(&body(LITERAL, add));
    }
}

#[test]
fn a_write_outside_the_scope_is_not_reported() {
    assert_none("fn f() {\n+    p.x = 5;\n    one();\n    two();\n    three();\n    let [mut ]p = P { x: 1 };\n    g(p);\n}\n");
    assert_none("fn f() {\n    {\n        let [mut ]p = P { x: 1 };\n        g(p);\n    }\n    one();\n    two();\n+    p.x = 5;\n    three();\n}\n");
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text = body(LITERAL, "p.x = 5;").replace("    p.x\n", "    four();\n    five();\n    p.x\n");
    let base = version(&text, false, false);
    let other = base.replace("    p.x\n", "    p.x + 1\n");
    // The write alone, then the write and the dropped `mut` together.
    for drops in [false, true] {
        assert_quiet(merges(&base, &version(&text, drops, true), &other));
    }
}

#[test]
fn code_broken_before_the_merge_is_not_reported() {
    // In base.
    let text = body(LITERAL, "p.x = 5;");
    let base = version(&text, true, false);
    let adds = version(&text, true, true);
    let other = base.replace("x: 1", "x: 2");
    assert_quiet(merges(&base, &other, &adds));
    // In the side that drops the `mut`, which left a write behind.
    assert_none(&body("P { x: 1 };\n    p.x = 2", "p.x = 5;"));
}

/// A field write through a `&mut` needs no `mut`, so it doesn't mean that the
/// side was broken already.
#[test]
fn a_field_write_through_a_reference_hides_nothing() {
    let text = "fn f(a: &mut P, b: &mut P) {\n    let [mut ]p: &mut P = &mut *a;\n    p.x = 1;\n    one();\n    two();\n    three();\n+    p = b;\n    four();\n}\n";
    assert_one(text, "p = b");
}
