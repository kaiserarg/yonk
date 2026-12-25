//! A name in a tuple pattern of a Rust `let` loses its `mut` on one side while
//! the other adds a write to it in the same function: git merges it clean and
//! the result doesn't compile (bead yonk-1lp83.181). Every case runs in both
//! side orders.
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
        assert_eq!(found[0].symbol, "a");
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, message(side, "a", write));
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

/// A function with `local`, three lines that both sides keep, then `add`.
fn body(local: &str, add: &str) -> String {
    format!("fn f(q: T) -> i32 {{\n    {local}\n    one();\n    two();\n    three();\n+    {add}\n    four()\n}}\n")
}

/// `body` with the simplest tuple.
fn tuple(add: &str) -> String {
    body("let ([mut ]a, b) = g();", add)
}

const BASE: &str = "pub fn f() -> i32 {
    let (mut a, b) = (1, 2);
    a += b;
    let c = 3;
    let d = 4;
    a + b + c + d
}
";

const DROPS: &str = "pub fn f() -> i32 {
    let (a, b) = (3, 2);
    let c = 3;
    let d = 4;
    a + b + c + d
}
";

const ADDS: &str = "pub fn f() -> i32 {
    let (mut a, b) = (1, 2);
    a += b;
    let c = 3;
    let d = 4;
    a += 1;
    a + b + c + d
}
";

#[test]
fn the_beads_case_through_both_entry_points() {
    for (all, side) in merges(BASE, DROPS, ADDS) {
        let want = message(side, "a", "a += 1");
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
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
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!(found[0].path.as_deref(), Some("src/lib.rs"));
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, want);
    }
}

#[test]
fn each_tuple_pattern_is_reported() {
    for local in [
        "let ([mut ]a, b) = (1, 2);",
        "let (b, [mut ]a) = (1, 2);",
        "let ([mut ]a, mut b) = (1, 2);",
        "let ((b, [mut ]a), _) = ((1, 2), 3);",
        "let ([mut ]a, ..) = (1, 2, 3);",
        "let ([mut ]a, Some(b)) = g() else { return 0 };",
        "let ([mut ]a, b): (i32, i32) = g();",
        "let ([mut ]a, ref mut b) = g();",
    ] {
        assert_one(&body(local, "a += 1;"), "a += 1");
    }
}

#[test]
fn each_kind_of_write_is_reported() {
    for (add, write) in [
        ("a = 1;", "a = 1"),
        ("a += 1;", "a += 1"),
        ("g(&mut a);", "&mut a"),
        ("(0..3).for_each(|i| a += i);", "a += i"),
    ] {
        assert_one(&tuple(add), write);
    }
}

#[test]
fn a_tuple_split_into_plain_lets_is_reported() {
    let text = body("let (mut a, b) = (1, 2);", "a += 1;");
    let base = version(&text, false, false);
    let adds = version(&text, false, true);
    let drops = base.replace("let (mut a, b) = (1, 2);", "let a = 1;\n    let b = 2;");
    for (all, side) in merges(&base, &drops, &adds) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].message, message(side, "a", "a += 1"));
    }
}

#[test]
fn other_patterns_are_not_reported() {
    for (local, add) in [
        ("let (ref [mut ]a, b) = g();", "*a += 1;"),
        ("let (ref [mut ]a, b) = g();", "a = q;"),
        ("let [[mut ]a, b] = [1, 2];", "a += 1;"),
        ("let P { [mut ]a } = g();", "a += 1;"),
        ("let (P { [mut ]a }, b) = g();", "a += 1;"),
        (
            "let (Some([mut ]a), b) = g() else { return 0 };",
            "a += 1;",
        ),
        ("let ([mut ]a @ 1, b) = g() else { return 0 };", "a += 1;"),
    ] {
        assert_none(&body(local, add));
    }
    let rest = "            one();\n            two();\n            three();\n+            a += 1;\n            g(a);\n        }\n";
    assert_none(&format!(
        "fn f(q: Option<i32>) {{\n    match q {{\n        Some([mut ]a) => {{\n{rest}        None => {{}}\n    }}\n}}\n"
    ));
    assert_none(&format!(
        "fn f(q: Option<i32>) {{\n    if let Some([mut ]a) = q {{\n{rest}}}\n"
    ));
    assert_none(&format!(
        "fn f(q: (i32, i32)) {{\n    if let ([mut ]a, 1) = q {{\n{rest}}}\n"
    ));
    assert_none("fn f(([mut ]a, b): (i32, i32)) -> i32 {\n    one();\n    two();\n    three();\n+    a += 1;\n    a\n}\n");
}

#[test]
fn a_name_bound_twice_is_not_reported() {
    for local in [
        "let ([mut ]a, a) = g();",
        "let ([mut ]a, (b, a)) = g();",
        "let ([mut ]a, Some(a)) = g();",
        "let ([mut ]a, bind!(a)) = g();",
    ] {
        assert_none(&body(local, "a += 1;"));
    }
    for add in [
        "let a = 1; g(&mut a);",
        "let (mut a, c) = g(); a += c;",
        "g(|mut a| { a += 1; a });",
        "for mut a in g() { a += 1; }",
        "bind!(a); a += 1;",
    ] {
        assert_none(&tuple(add));
    }
}

#[test]
fn an_unclear_write_is_not_reported() {
    for add in [
        "a.x = 1;",
        "a.x += 1;",
        "g(&mut a.x);",
        "*a = 1;",
        "a[0] = 1;",
        "a.push(1);",
        "m!(a += 1);",
    ] {
        assert_none(&tuple(add));
    }
    assert_none(&body("let ([mut ]a, b) = (P { x: 1 }, 2);", "a.x = 1;"));
}

#[test]
fn a_deferred_first_assignment_is_not_reported() {
    assert_none(&body("let ([mut ]a, b);", "a = 1;"));
}

#[test]
fn a_write_outside_the_scope_is_not_reported() {
    assert_none("fn f() {\n+    a += 1;\n    one();\n    two();\n    three();\n    let ([mut ]a, b) = g();\n    h(a, b);\n}\n");
    assert_none("fn f() {\n    {\n        let ([mut ]a, b) = g();\n        h(a, b);\n    }\n    one();\n    two();\n+    a += 1;\n    three();\n}\n");
}

#[test]
fn code_broken_before_the_merge_is_not_reported() {
    // In the side that drops the `mut`, which left a write behind.
    assert_none("fn f() -> i32 {\n    let ([mut ]a, b) = g();\n    a += 2;\n    one();\n    two();\n    three();\n+    a += 1;\n    a\n}\n");
    // In base.
    let text = tuple("a += 1;");
    let base = version(&text, true, false);
    let adds = version(&text, true, true);
    let other = base.replace("g()", "g(1)");
    assert_quiet(merges(&base, &other, &adds));
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text = tuple("a += 1;").replace("    let (", "    zero();\n    x();\n    y();\n    let (");
    let base = version(&text, false, false);
    let both = version(&text, true, true);
    let other = base.replace("zero()", "zero(0)");
    assert_quiet(merges(&base, &both, &other));
}

#[test]
fn both_sides_dropping_the_mut_is_not_reported() {
    let text =
        tuple("a += 1;").replace("    let (", "    zero();\n    x();\n    y();\n    let (");
    let base = version(&text, false, false);
    let drops = version(&text, true, false).replace("zero()", "zero(0)");
    let adds = version(&text, true, true);
    assert_quiet(merges(&base, &drops, &adds));
}
