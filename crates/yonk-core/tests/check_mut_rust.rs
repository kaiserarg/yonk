//! A Rust local loses its `mut` on one side while the other adds a write to it
//! in the same function: git merges it clean and the result doesn't compile
//! (bead yonk-4db30). Every case runs in both side orders.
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
        assert_eq!(found[0].symbol, "total");
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, message(side, "total", write));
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

/// A function that starts with `first`, then has the local, with `add` as the
/// added line.
fn body(first: &str, add: &str) -> String {
    format!("fn f(n: i32) -> i32 {{\n    {first}\n    let [mut ]total = n * 2;\n    one(n);\n    two();\n    three();\n+    {add}\n    total\n}}\n")
}

const BEAD: &str = r#"pub fn f(n: i32) -> i32 {
    let [mut ]total = n * 2;
    if n > 3 {
        println!("{}", n);
    }

    for i in 0..n {
        println!("{}", i);
    }
+    total += 1;
    total
}
"#;

/// The bead has a blank line where the other side adds the write.
fn bead() -> [([String; 4], MergeSide); 2] {
    let base = version(BEAD, false, false).replace("    total\n", "\n    total\n");
    let drops = base.replace("mut ", "");
    let adds = version(BEAD, false, true);
    assert!(base.contains("    }\n\n    total\n}"), "{base}");
    merges(&base, &drops, &adds)
}

#[test]
fn the_beads_case_through_both_entry_points() {
    for (all, side) in bead() {
        let want = message(side, "total", "total += 1");
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].message, want);
        let [base, ours, theirs, merged] = &all;
        let mut found = check_merge(&[FileVersions {
            path: "src/a.rs",
            base,
            ours,
            theirs,
            merged,
        }]);
        // Any other kind makes `yonk check` exit 2.
        found.retain(|f| f.kind != FindingKind::BothEdited);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("src/a.rs"));
        assert_eq!(found[0].side, Some(side));
        assert_eq!(found[0].message, want);
    }
}

#[test]
fn each_kind_of_write_is_reported() {
    let cases = [
        ("total += 1;", "total += 1"),
        ("total = 1;", "total = 1"),
        ("total\n+        <<= 1;", "total <<= 1"),
        ("g(&mut total);", "&mut total"),
        ("g(&raw mut total);", "&raw mut total"),
        ("(0..n).for_each(|i| total += i);", "total += i"),
        ("if n > 1 { total -= 1; }", "total -= 1"),
        ("total += 1; total += 2;", "total += 1"),
        ("total += 1; println!(\"{}\", total);", "total += 1"),
    ];
    for (add, write) in cases {
        assert_one(&body("", add), write);
    }
}

#[test]
fn a_parameter_and_a_method_are_reported() {
    let rest = "    one();\n    two();\n    three();\n+    total += 1;\n    total\n}\n";
    assert_one(
        &format!("fn f([mut ]total: i32) -> i32 {{\n{rest}"),
        "total += 1",
    );
    assert_one(
        &format!("struct S;\nimpl S {{\nfn f(&self, n: i32) -> i32 {{\n    let [mut ]total = n;\n{rest}}}\n"),
        "total += 1",
    );
    assert_one(
        &format!("mod m {{\nfn f(n: i32) -> i32 {{\n    let [mut ]total: i32 = n;\n{rest}}}\n"),
        "total += 1",
    );
}

/// A binding that is a `&mut T` itself still needs a `mut` to be replaced.
#[test]
fn a_mut_in_the_type_or_the_value_is_not_the_locals() {
    let text = "fn f(a: &mut i32, b: &mut i32) {\n    let [mut ]total: &mut i32 = &mut *a;\n    one();\n    two();\n    three();\n+    total = b;\n    four();\n}\n";
    assert_one(text, "total = b");
}

#[test]
fn a_write_that_base_had_too_is_told_apart() {
    let base = "fn f(n: i32) -> i32 {\n    let mut total = n;\n    total += 1;\n    one();\n    two();\n    three();\n    total\n}\n";
    let drops = base
        .replace("mut ", "")
        .replace("= n;\n    total += 1;", "= n + 1;");
    let adds = base.replace("three();\n", "three();\n    total += 1;\n");
    for (all, side) in merges(base, &drops, &adds) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{found:?}\n{}", all[3]);
        assert_eq!(found[0].message, message(side, "total", "total += 1"));
    }
}

#[test]
fn an_inner_let_is_not_reported() {
    assert_none(&body("", "{ let mut total = 1; total += 1; g(total); }"));
    assert_none(&body("", "let mut total = total; total += 1;"));
}

#[test]
fn a_deferred_first_assignment_is_not_reported() {
    assert_none("fn f(n: i32) -> i32 {\n    let [mut ]total;\n    one(n);\n    two();\n    three();\n+    total = 1;\n    four();\n}\n");
}

#[test]
fn a_change_through_a_reference_is_not_reported() {
    let text = |add: &str| {
        format!("fn f(r: &mut T) {{\n    let [mut ]total = r;\n    one();\n    two();\n    three();\n+    {add}\n    four();\n}}\n")
    };
    for add in [
        "*total += 1;",
        "*total = g();",
        "g(&mut *total);",
        "total.x = 1;",
        "total.x += 1;",
        "total[0] = 1;",
        "g(&mut total.x);",
        "g(&mut total[0]);",
        "g(&total);",
    ] {
        assert_none(&text(add));
    }
}

#[test]
fn a_method_call_is_not_reported() {
    assert_none(&body("", "total.push(1);"));
}

#[test]
fn a_write_in_a_macro_is_not_reported() {
    for add in [
        "m!(total += 1);",
        "println!(\"{}\", { total += 1; total });",
        "let a = m!(&mut total);",
    ] {
        assert_none(&body("", add));
    }
}

#[test]
fn a_name_something_else_binds_is_not_reported() {
    for add in [
        "bind!(mut total); total += 1;",
        "let bind!(mut total) = g(); total += 1;",
        "g(|mut total| { total += 1; total });",
        "g(|mut total: i32| { total += 1; total });",
        "for mut total in g() { total += 1; }",
        "if let Some(mut total) = g() { total += 1; }",
        "match g() { Some(mut total) => total += 1, _ => {} }",
        "let (mut total, a) = g(); total += a;",
        "let T { mut total } = g(); total += 1;",
        "fn g(mut total: i32) { total += 1; }",
        "fn g() { let mut total = 1; total += 1; }",
        "unsafe { static mut total: i32 = 0; total += 1; }",
        "unsafe { use a::total; total += 1; }",
    ] {
        assert_none(&body("", add));
    }
}

#[test]
fn a_write_outside_the_scope_is_not_reported() {
    // Before the `let`, or after its block, it is some other variable.
    assert_none("fn f(n: i32) {\n+    total += 1;\n    one();\n    two();\n    three();\n    let [mut ]total = n;\n    g(total);\n}\n");
    assert_none("fn f(n: i32) {\n    {\n        let [mut ]total = n;\n        g(total);\n    }\n    one();\n    two();\n+    total += 1;\n    three();\n}\n");
}

#[test]
fn cfg_twins_are_not_reported() {
    let twin = body("", "total += 1;");
    let other = "fn f(n: i32) -> i32 {\n    n\n}\n";
    assert_none(&format!("#[cfg(unix)]\n{twin}#[cfg(windows)]\n{other}"));
}

#[test]
fn two_functions_are_told_apart() {
    let drop = "fn f() {\n    let [mut ]total = 1;\n    one(total);\n}\n";
    let add = "fn g() {\n    let mut total = 1;\n    one(total);\n+    total += 1;\n}\n";
    assert_none(&format!("{drop}{add}"));
}

#[test]
fn a_drop_without_a_new_write_is_not_reported() {
    assert_none(&body("", "four();"));
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text = body("zero();", "total += 1;");
    let base = version(&text, false, false);
    let both = version(&text, true, true);
    let other = base.replace("zero()", "zero(0)");
    let base = base.replace("zero();\n", "zero();\n    a();\n    b();\n");
    let both = both.replace("zero();\n", "zero();\n    a();\n    b();\n");
    let other = other.replace("zero(0);\n", "zero(0);\n    a();\n    b();\n");
    assert_quiet(merges(&base, &both, &other));
}

#[test]
fn code_broken_before_the_merge_is_not_reported() {
    // In base.
    let text = body("", "total += 1;");
    let base = version(&text, true, false);
    let adds = version(&text, true, true);
    let other = base.replace("n * 2", "n * 3");
    assert_quiet(merges(&base, &other, &adds));
    // In the side that drops the `mut`, which left a write behind.
    assert_none("fn f(n: i32) -> i32 {\n    let [mut ]total = n;\n    total += 2;\n    one();\n    two();\n    three();\n+    total += 1;\n    total\n}\n");
}

#[test]
fn both_sides_dropping_the_mut_is_not_reported() {
    let text = body("", "total += 1;");
    let base = version(&text, false, false);
    let drops = version(&text, true, false).replace("fn f(", "pub fn f(");
    let adds = version(&text, true, true);
    assert_quiet(merges(&base, &drops, &adds));
}
