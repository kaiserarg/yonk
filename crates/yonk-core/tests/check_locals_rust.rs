//! A Rust local one side renames while the other adds a use of the old name in
//! the same function: git merges it clean and the result doesn't compile (bead
//! yonk-gi6jy). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

fn rust() -> Language {
    Language::from_path("x.rs".as_ref()).expect("rust is built in")
}

/// One merge. In `text`, `<old|new>` is `old` in base and `new` in the side
/// that renames; a line starting with `+` is only in the side that adds.
struct Case {
    name: &'static str,
    text: &'static str,
}

const fn case(name: &'static str, text: &'static str) -> Case {
    Case { name, text }
}

fn version(text: &str, renamed: bool, added: bool) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let line = match line.strip_prefix('+') {
            Some(_) if !added => continue,
            Some(line) => line,
            None => line,
        };
        let mut rest = line;
        while let Some((head, tail)) = rest.split_once('<') {
            let choice = tail
                .split_once('>')
                .and_then(|(c, after)| Some((c.split_once('|')?, after)));
            let Some(((old, new), after)) = choice else {
                break;
            };
            out.push_str(head);
            out.push_str(if renamed { new } else { old });
            rest = after;
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

/// `[base, ours, theirs, merged]`, merged as git does it, with the side that
/// renames: first ours, then theirs.
fn merges(name: &str, base: &str, renames: &str, adds: &str) -> [([String; 4], MergeSide); 2] {
    [
        (renames, adds, MergeSide::Ours),
        (adds, renames, MergeSide::Theirs),
    ]
    .map(|(o, t, side)| {
        let merged = merge_lines(base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{name}: {}", merged.text);
        let all = [base.to_string(), o.to_string(), t.to_string(), merged.text];
        for text in &all {
            let parsed = parse_entities(rust(), text);
            assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
        }
        assert!(all[3] != all[1] && all[3] != all[2], "{name}: no merge");
        (all, side)
    })
}

fn versions(case: &Case) -> [([String; 4], MergeSide); 2] {
    let [base, renames, adds] = [(false, false), (true, false), (false, true)]
        .map(|(renamed, added)| version(case.text, renamed, added));
    merges(case.name, &base, &renames, &adds)
}

fn broken(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .collect()
}

fn run([base, ours, theirs, merged]: &[String; 4]) -> Vec<Finding> {
    broken(check(rust(), base, ours, theirs, merged))
}

fn assert_one(case: &Case, symbol: &str) {
    for (all, side) in versions(case) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{}: {found:?}\n{}", case.name, all[3]);
        assert_eq!(found[0].symbol, symbol, "{}", case.name);
        assert_eq!(found[0].side, Some(side), "{}", case.name);
    }
}

fn assert_none(case: &Case) {
    for (all, _) in versions(case) {
        let found = run(&all);
        assert!(found.is_empty(), "{}: {found:?}\n{}", case.name, all[3]);
    }
}

const BEAD: Case = case(
    "the bead's case",
    "fn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    four(x);\n}\n",
);

#[test]
fn the_beads_case_through_both_entry_points() {
    let base = "fn f() {\n    let x = g();\n    one(x);\n    two();\n    three();\n}\n";
    assert_eq!(version(BEAD.text, false, false), base);
    assert_one(&BEAD, "x");
    for ([base, ours, theirs, merged], side) in versions(&BEAD) {
        let found = check_merge(&[FileVersions {
            path: "x.rs",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]);
        let found = broken(found);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.rs"));
        assert_eq!(found[0].symbol, "x");
        assert_eq!(found[0].side, Some(side));
        assert!(found[0].message.contains("function `f`"), "{found:?}");
        assert!(found[0].message.contains("1 use of it"), "{found:?}");
    }
}

#[test]
fn a_use_of_a_renamed_local_is_reported_once() {
    let cases = [
        case("parameter", "fn f(<x|y>: u8) {\n    one(<x|y>);\n    two();\n    three();\n+    four(x);\n}\n"),
        case("closure parameter", "fn f() {\n    g(|<x|y>| {\n        one(<x|y>);\n        two();\n        three();\n+        four(x);\n    });\n}\n"),
        case("typed closure parameter", "fn f() {\n    g(|<x|y>: u8| {\n        one(<x|y>);\n        two();\n        three();\n+        four(x);\n    });\n}\n"),
        case("match", "fn f() {\n    match g() {\n        Some(<x|y>) => {\n            one(<x|y>);\n            two();\n            three();\n+            four(x);\n        }\n        None => {}\n    }\n}\n"),
        case("if let", "fn f() {\n    if let Some(<x|y>) = g() {\n        one(<x|y>);\n        two();\n        three();\n+        four(x);\n    }\n}\n"),
        case("while let", "fn f() {\n    while let Some(<x|y>) = g() {\n        one(<x|y>);\n        two();\n        three();\n+        four(x);\n    }\n}\n"),
        case("for", "fn f() {\n    for (i, <x|y>) in g() {\n        one(i, <x|y>);\n        two();\n        three();\n+        four(x);\n    }\n}\n"),
        case("struct pattern", "fn f() {\n    let T { <x|x: y>, .. } = g();\n    one(<x|y>);\n    two();\n    three();\n+    four(x);\n}\n"),
        case("shorthand field", "fn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    four(T { x });\n}\n"),
        case("macro argument", "fn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    println!(\"{} {}\", s.x, x);\n}\n"),
        case("nested macro argument", "fn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    assert!(!(a && x), \"{}\", format!(\"{}\", 1));\n}\n"),
        case("method", "struct S;\nimpl S {\n    fn x(&self) {}\n    fn f(&self) {\n        let <x|y> = g();\n        one(<x|y>);\n        two();\n        three();\n+        four(x);\n    }\n}\n"),
        case("use in a closure", "fn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    h(|z| z + x);\n}\n"),
        case("inline mod", "mod tests {\n    use super::*;\n    fn f() {\n        let <x|y> = g();\n        one(<x|y>);\n        two();\n        three();\n+        four(x);\n    }\n}\n"),
        case("a binding elsewhere", "fn e(x: u8) {\n    one(x);\n}\nfn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    if let Some(x) = h() {} else { four(x) }\n}\n"),
        case("own initializer", "fn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    let x = x + 1;\n}\n"),
    ];
    for case in &cases {
        assert_one(case, "x");
    }
    let labels = [
        case("label", "fn f() {\n    <'a|'b>: loop {\n        one();\n        two();\n        three();\n+        break 'a;\n    }\n}\n"),
        case("block label", "fn f() {\n    <'a|'b>: {\n        one();\n        two();\n        three();\n+        for _ in g() { break 'a; }\n    }\n}\n"),
    ];
    for case in &labels {
        assert_one(case, "'a");
    }
}

#[test]
fn each_function_and_name_has_its_own_finding() {
    let text = "fn f(<x|y>: u8, <a|b>: u8) {\n    one(<x|y>, <a|b>);\n    two();\n    three();\n+    four(x, a, x);\n}\nfn h(<x|y>: u8) {\n    one(<x|y>);\n    two();\n    three();\n+    four(x);\n}\n";
    for (all, _) in versions(&case("three breaks", text)) {
        let found = run(&all);
        let symbols: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(symbols, ["a", "x", "x"], "{found:?}");
        assert!(found[1].message.contains("2 uses"), "{found:?}");
    }
}

/// The bead's case with `items` before the function, `first` at the start of
/// its body and `add` as the added line.
fn control(items: &str, first: &str, add: &str) -> String {
    format!("{items}\nfn f() {{\n    {first}\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    {add}\n}}\n")
}

#[test]
fn a_name_something_else_binds_is_not_reported() {
    let cases = [
        // (items, first statement, added line)
        ("const x: u8 = 1;", "", "four(x);"),
        ("static x: u8 = 1;", "", "four(x);"),
        ("fn x() {}", "", "x();"),
        ("struct x;", "", "four(x);"),
        ("use a::x;", "", "four(x);"),
        ("use a::{b, c as x};", "", "four(x);"),
        ("use a::*;", "", "four(x);"),
        ("use super::*;", "", "four(x);"),
        ("extern \"C\" { static x: u8; }", "", "four(x);"),
        ("include!(\"x.in\");", "", "four(x);"),
        ("statics! { x: u8 = 1; }", "", "four(x);"),
        (
            "macro_rules! m { () => { static x: u8 = 1; } }\nm!();",
            "",
            "four(x);",
        ),
        ("", "const x: u8 = 1;", "four(x);"),
        ("", "static x: u8 = 1;", "four(x);"),
        ("", "use a::x;", "four(x);"),
        ("", "use a::*;", "four(x);"),
        // No use of the local.
        ("", "", "four(s.x, s.x());"),
        ("", "", "four(T { x: 1 });"),
        ("", "", "four(x::<u8>(), x::y, a::x);"),
        ("", "", "'x: loop { break 'x; }"),
        ("", "", "four(\"x\"); // x"),
        // A macro that binds the name, or may.
        ("", "", "bind!(x); four(x);"),
        ("", "", "let bind!(x) = h(); four(x);"),
        ("", "", "select! { x = h() => four(x) }"),
        ("", "", "m!(a.x, x: 1);"),
        ("", "", "assert!(matches!(h(), Some(x) if x > 1));"),
        ("", "", "assert!(h().all(|x| x > 1));"),
        ("", "", "println!(\"{x} {}\", a.x, x = 1);"),
        ("", "", "println!(\"{}\", T { x: 1 });"),
        // The name of a logging field.
        ("", "", "info!(x = 1);"),
        ("", "", "info!(x.y = 1);"),
        ("", "", "info!(a.x = 1);"),
        ("", "", "info!({ x = 1 }, \"m\");"),
        // No plain use in a logging macro.
        ("", "", "info!(\"{}\", s.x);"),
        ("", "", "log::info!(x:?; \"m\");"),
        ("", "", "info!(\"{}\", x(1));"),
        // A logging macro whose arguments bind the name, or may.
        ("", "", "info!(a = h().all(|x| x > 1));"),
        ("", "", "info!(a = { let x = 1; x });"),
        ("", "", "info!(a = matches!(h(), Some(x) if x > 1));"),
        // Not known to be a logging macro.
        ("", "", "span!(x);"),
        ("", "", "event!(x);"),
        (
            "macro_rules! info { ($i:ident) => { let $i = 1; } }",
            "",
            "info!(x); four(x);",
        ),
        // Its own binding.
        ("", "", "let x = 1; four(x);"),
        ("", "", "h(|x| four(x));"),
        ("", "", "if let Some(x) = h() && x > 1 { four(x); }"),
        ("", "", "match h() { Some(x) if x > 1 => four(x), _ => {} }"),
        ("", "", "for x in h() { four(x); }"),
        ("", "", "let Some(x) = h() else { return }; four(x);"),
        ("", "", "fn i(x: u8) { four(x); }"),
        ("", "", "fn i<const x: u8>() { four(x); }"),
        // No inline format argument.
        ("", "", r#"four("{x}");"#),
        ("", "", r#"println!("{{x}}");"#),
        ("", "", r#"println!("{:x}", 1);"#),
        ("", "", r#"println!("{0:x?}", 1);"#),
        ("", "", r#"println!("{:x<5}", 1);"#),
        ("", "", r#"println!("{:x>5}", 1);"#),
        ("", "", r#"println!("{xs}");"#),
        ("", "", r#"println!("\u{7b}{x}}");"#),
        ("", "", r#"println!("\x7b{x}}");"#),
        // Not the string the macro formats.
        ("", "", r#"println!("{}", "{x}");"#),
        ("", "", r#"println!("{}", ("{x}"));"#),
        ("", "", r#"println!(b"{x}");"#),
        ("", "", r#"println!(concat!("{x}"));"#),
        ("", "", r#"vec!["{x}"];"#),
        ("", "", r#"dbg!("{x}");"#),
        ("", "", r#"write!("{x}", "m");"#),
        ("", "", r#"assert_eq!(a, "{x}");"#),
        ("", "", r#"assert_eq!(f::<A, B>(), "{x}");"#),
        ("", "", r#"info!(a = "{x}", "m");"#),
        ("", "", r#"info!(target: "{x}", "m");"#),
        ("", "", r#"info!("{x}" = 1, "m");"#),
        ("", "", r#"info!("{}", "{x}");"#),
        ("", "", r#"info_span!("{x}");"#),
        // One that is bound, or may be.
        ("", "", r#"println!("{x}", x = 1);"#),
        ("", "", r#"println!("{x} {}", 1, x = 1,);"#),
        ("", "", r#"info!("{x}", x = 1);"#),
        ("", "", r#"other!("{x}");"#),
        ("", "", r#"let s = other!("{x}");"#),
        ("", "", r#"let x = 1; println!("{x}");"#),
        ("", "", r#"println!("{}", h().map(|x| format!("{x}")));"#),
        ("const x: u8 = 1;", "", r#"println!("{x}");"#),
        ("use a::*;", "", r#"println!("{x}");"#),
        (
            "macro_rules! println { ($a:expr) => {}; }",
            "",
            r#"println!("{x}");"#,
        ),
        (
            "macro_rules! format { ($a:expr) => { 1 }; }",
            "",
            r#"println!("{}", format!("{x}"));"#,
        ),
        // A shadowing binding the rename left.
        ("", "let x = 0;", "four(x);"),
    ];
    // The template itself is a break: only the binding makes it a control.
    let text = control("", "", "four(x);");
    let texts = [(false, false), (true, false), (false, true)].map(|(r, a)| version(&text, r, a));
    for (all, _) in merges("template", &texts[0], &texts[1], &texts[2]) {
        assert_eq!(run(&all).len(), 1, "{}", all[3]);
    }
    for (items, first, add) in cases {
        let text = control(items, first, add);
        let [base, renames, adds] = [(false, false), (true, false), (false, true)]
            .map(|(renamed, added)| version(&text, renamed, added));
        for (all, _) in merges(add, &base, &renames, &adds) {
            let found = run(&all);
            assert!(found.is_empty(), "{found:?}\n{}", all[3]);
        }
    }
}

#[test]
fn a_use_in_a_logging_macro_is_reported() {
    let adds = [
        // Shorthand fields.
        "info!(x);",
        "info!(?x, \"m\");",
        "warn!(%x);",
        "debug!(x.id);",
        // Field values.
        "info!(a = x);",
        "error!(a.b = ?x, \"m\");",
        "info!(target: \"t\", a = %x.id, \"m\");",
        "info!({ a = x }, \"m\");",
        "info!(x = x);",
        "info!(a = x == 1);",
        // Format arguments.
        "trace!(\"m {}\", x);",
        "tracing::info!(\"{}\", format!(\"{}\", x));",
        // `log`.
        "log::info!(a = x; \"m\");",
        "log::info!(x; \"m\");",
        "log::log!(log::Level::Info, \"{}\", x);",
        // Spans and events.
        "let s = info_span!(\"s\", x);",
        "event!(Level::INFO, x);",
        "tracing::span!(tracing::Level::INFO, \"s\", a = x);",
        // A logging macro doesn't bind its fields.
        "info!(x = 1); four(x);",
    ];
    for add in adds {
        assert_added(add, "1 use of it");
    }
}

/// The bead's case with `add` as the added line has one finding, for `x`, that
/// says `uses`.
fn assert_added(add: &str, uses: &str) {
    let text = BEAD.text.replace("four(x);", add);
    let [base, renames, adds] =
        [(false, false), (true, false), (false, true)].map(|(r, a)| version(&text, r, a));
    for (all, side) in merges(add, &base, &renames, &adds) {
        let found = run(&all);
        assert_eq!(found.len(), 1, "{add}: {found:?}\n{}", all[3]);
        assert_eq!(found[0].symbol, "x", "{add}");
        assert_eq!(found[0].side, Some(side), "{add}");
        assert!(found[0].message.contains(uses), "{found:?}");
    }
}

#[test]
fn an_inline_format_argument_is_reported() {
    let adds = [
        r#"println!("{x}");"#,
        r#"println!("{x:?}");"#,
        r#"println!("{x:>5}");"#,
        r#"println!("{:x$}", 1);"#,
        r#"println!("{:.x$}", 1.0);"#,
        r#"println!("{{{x}}}");"#,
        r#"println!("\n\u{2713}\x1b[1m é {x}");"#,
        r##"println!(r#"{x}"#);"##,
        r#"println!("{x} {b}", b = 1);"#,
        r#"std::println!("{x}");"#,
        // Every position of a format string.
        r#"write!(w, "{x}");"#,
        r#"assert!(a < b, "{x}");"#,
        r#"assert_eq!(a, b, "{x}");"#,
        r#"panic!("{x}");"#,
        r#"println!("{}", format!("{x}"));"#,
        r#"let x = format!("{x}");"#,
        // Logging macros.
        r#"info!("{x}");"#,
        r#"info!(a = 1, "{x}");"#,
        r#"info!(target: "t", "{x}");"#,
        r#"log::info!(a = 1; "{x}");"#,
        r#"event!(Level::INFO, "{x}");"#,
    ];
    for add in adds {
        assert_added(add, "1 use of it");
    }
    assert_added(r#"println!("{x} {x}");"#, "2 uses of it");
}

#[test]
fn an_inline_format_argument_in_another_version() {
    // The side that renames left one behind, so that side is broken already.
    assert_none(&case(
        "left behind",
        "fn f() {\n    let <x|y> = g();\n    println!(\"{x}\");\n    two();\n    three();\n+    four(x);\n}\n",
    ));
    // One with an argument of its own is no use of a local, nor is the name of
    // that argument.
    let named = [
        r#"println!("{x}", x = 1);"#,
        r#"println!("{}", format!("{x}", x = 1));"#,
        r#"info!("{x}", x = 1);"#,
    ];
    for named in named {
        let text = control(&format!("fn e() {{ {named} }}"), "", "four(x);");
        let [base, renames, adds] =
            [(false, false), (true, false), (false, true)].map(|(r, a)| version(&text, r, a));
        for (all, _) in merges(named, &base, &renames, &adds) {
            assert_eq!(run(&all).len(), 1, "{}", all[3]);
        }
    }
    // An assignment is a use, so the name was unbound before the merge.
    for assigns in ["dbg!(a, x = 1);", r#"println!("{:?}", (a, x = 1));"#] {
        let text = control(&format!("fn e() {{ {assigns} }}"), "", "four(x);");
        let [base, renames, adds] =
            [(false, false), (true, false), (false, true)].map(|(r, a)| version(&text, r, a));
        for (all, _) in merges(assigns, &base, &renames, &adds) {
            assert!(run(&all).is_empty(), "{}", all[3]);
        }
    }
}

#[test]
fn a_field_name_in_another_version_does_not_hide_a_break() {
    let cases = [
        case("the side that renames", "fn f() {\n    let <x|y> = g();\n    info!(<x|x = y>);\n    two();\n    three();\n+    four(x);\n}\n"),
        case("every version", "fn e() {\n    info!(x = 1);\n}\nfn f() {\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    four(x);\n}\n"),
    ];
    for case in &cases {
        assert_one(case, "x");
    }
}

#[test]
fn a_prelude_function_is_not_reported() {
    assert_none(&case(
        "drop",
        "fn f() {\n    let <drop|y> = g();\n    one(<drop|y>);\n    two();\n    three();\n+    drop(z);\n}\n",
    ));
}

#[test]
fn both_sides_dropping_the_name_is_not_reported() {
    let base =
        "fn f() {\n    let x = g();\n    one();\n    two();\n    let x = h();\n    three();\n}\n";
    let renames = base.replace("let x = g()", "let y = g()");
    let adds = base
        .replace("let x = h()", "let z = h()")
        .replace("three();\n", "three();\n    four(x);\n");
    for (all, _) in merges("both drop one", base, &renames, &adds) {
        assert!(run(&all).is_empty(), "{}", all[3]);
    }
}

#[test]
fn a_name_already_unbound_is_not_reported() {
    // In base, so in all versions.
    assert_none(&case(
        "base",
        "fn f() {\n    zero(x);\n    let <x|y> = g();\n    one(<x|y>);\n    two();\n    three();\n+    four(x);\n}\n",
    ));
    // Only in the side that renames, which left a use behind.
    assert_none(&case(
        "one side",
        "fn f() {\n    let <x|y> = g();\n    one(x);\n    two();\n    three();\n+    four(x);\n}\n",
    ));
    // Only in the side that adds, before the binding.
    assert_none(&case(
        "the other side",
        "fn f() {\n+    zero(x);\n    one();\n    two();\n    let <x|y> = g();\n    three(<x|y>);\n}\n",
    ));
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for ([base, ours, theirs, merged], _) in versions(&BEAD) {
        let cut = merged.trim_end().trim_end_matches('}').to_string();
        assert!(run(&[base, ours, theirs, cut]).is_empty());
    }
}
