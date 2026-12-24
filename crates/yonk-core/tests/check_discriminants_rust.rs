//! Two variants of a Rust enum that got the same number, one from each side:
//! git merges it clean and Rust rejects it, E0081 (bead yonk-lv7kv).
//! Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// The bead's enum: `{1}` and `{2}` are where the two sides add a line.
const ENUM: &str = "pub enum E {
    A = 1,
{1}

    M = 50,
    N = 51,
    O = 52,

    Z = 99,
{2}
}
";

fn rust() -> Language {
    Language::from_name("rust").expect("Rust is supported")
}

/// `text` with `{1}` and `{2}` replaced; an empty one goes with its line.
fn fill(text: &str, one: &str, two: &str) -> String {
    let line = |s: &str| match s {
        "" => String::new(),
        s => format!("{s}\n"),
    };
    text.replace("{1}\n", &line(one))
        .replace("{2}\n", &line(two))
}

/// Every finding but the review hint that both sides edited the enum. Any
/// other kind makes `yonk check` exit 2.
fn breaks(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect()
}

/// The findings when one side writes `one` at `{1}` and the other `two` at
/// `{2}`, merged as git does it, in both side orders.
fn found(what: &str, text: &str, one: &str, two: &str) -> [Vec<Finding>; 2] {
    let base = fill(text, "", "");
    let (x, y) = (fill(text, one, ""), fill(text, "", two));
    [(&x, &y), (&y, &x)].map(|(ours, theirs)| {
        let merged = merge_lines(&base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{what}: {}", merged.text);
        assert_eq!(merged.text, fill(text, one, two), "{what}");
        for text in [&base, ours, theirs, &merged.text] {
            let parsed = parse_entities(rust(), text);
            assert!(parsed.is_ok(), "{what}: {parsed:?}\n{text}");
        }
        breaks(check_merge(&[FileVersions {
            path: "src/a.rs",
            base: &base,
            ours,
            theirs,
            merged: &merged.text,
        }]))
    })
}

fn assert_message(what: &str, text: &str, one: &str, two: &str, want: &str) {
    for found in found(what, text, one, two) {
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        assert_eq!(found[0].path.as_deref(), Some("src/a.rs"), "{what}");
        assert_eq!(found[0].kind, FindingKind::DuplicateDefinition, "{what}");
        assert_eq!(found[0].symbol, "E", "{what}");
        assert_eq!(found[0].side, None, "{what}");
        assert_eq!(found[0].message, want, "{what}");
    }
}

fn assert_quiet(what: &str, text: &str, one: &str, two: &str) {
    for found in found(what, text, one, two) {
        assert!(found.is_empty(), "{what}: {found:?}");
    }
}

fn both(n: &str, x: &str, y: &str) -> String {
    format!(
        "both sides gave a variant of `E` the number {n} (`{x}` and `{y}`); rustc rejects that (E0081)"
    )
}

#[test]
fn a_number_from_each_side_is_reported() {
    for (one, two, n) in [
        ("    B = 2,", "    Q = 2,", "2"),
        ("    B,", "    Q = 2,", "2"),
        ("    B = 100,", "    Q,", "100"),
        ("    B = 0x2,", "    Q = 2,", "2"),
        ("    B = 0b10,", "    Q = 2,", "2"),
        ("    B = 2u8,", "    Q = 2,", "2"),
        ("    B = 1_0,", "    Q = 10,", "10"),
        ("    B = -1,", "    Q = -1,", "-1"),
        ("    B = 0x1f32,", "    Q = 7986,", "7986"),
        ("    #[serde(other)]\n    B = 2,", "    Q = 2,", "2"),
        ("    B(u8) = 2,", "    Q { x: u8 } = 2,", "2"),
    ] {
        assert_message(one, ENUM, one, two, &both(n, "B", "Q"));
    }
}

#[test]
fn the_enum_may_have_known_attributes_or_sit_in_a_module() {
    for text in [
        format!("/// Doc.\n#[derive(Clone)]\n// Note.\n#[repr(u8)]\n{ENUM}"),
        format!("#[allow(dead_code)]\nmod m {{\n{ENUM}}}\n"),
    ] {
        let want = both("2", "B", "Q");
        assert_message(&text, &text, "    B = 2,", "    Q = 2,", &want);
    }
}

#[test]
fn a_counted_number_that_one_side_moved_is_reported() {
    let text = "enum E {\n    A = 1,\n{1}\n    M,\n    N,\n    O,\n    Z = 99,\n{2}\n}\n";
    let want = both("5", "O", "Q");
    assert_message("shift", text, "    X,", "    Q = 5,", &want);
}

#[test]
fn a_counted_number_that_only_the_merge_moved_is_reported() {
    let text = "enum E {\n    A = 1,\n{1}\n    B,\n    M,\n    N,\n{2}\n    Z = 6,\n}\n";
    let want =
        "the merged enum `E` gives `Y` and `Z` the same number, 6; rustc rejects that (E0081)";
    assert_message("merge only", text, "    X,", "    Y,", want);
}

#[test]
fn each_number_is_reported_once() {
    for found in found("two", ENUM, "    B = 2,\n    C = 3,", "    P = 3,\n    Q = 2,") {
        let got: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(got, [both("2", "B", "Q"), both("3", "C", "P")]);
    }
}

#[test]
fn a_value_that_is_no_plain_integer_is_left_alone() {
    for value in ["TWO", "(2)", "1 + 1", "b'\\x02'", "2 as isize", "!2", "2f32"] {
        let one = format!("    B = {value},");
        assert_quiet(value, ENUM, &one, "    Q = 2,");
        assert_quiet(value, ENUM, &one, &format!("    Q = {value},"));
        // Counted from it: may be 3 or not.
        let one = format!("    B = {value},\n    C,");
        assert_quiet(value, ENUM, &one, "    Q = 3,");
    }
}

#[test]
fn a_number_an_input_leaves_unclear_is_left_alone() {
    // `M` is 5 in the merge, and may have been before.
    let text = "enum E {\n    A = X,\n{1}\n    M,\n    N,\n    O,\n    Z = 99,\n{2}\n}\n";
    assert_quiet("unclear before", text, "    B = 4,", "    Q = 5,");
}

#[test]
fn a_clash_from_before_the_merge_is_left_alone() {
    let text = ENUM.replace("N = 51", "N = 50");
    assert_quiet("in base", &text, "    B = 2,", "    Q = 2,");
    assert_quiet("in base, other numbers", &text, "    B = 2,", "    Q = 3,");
    let one = "    B = 2,\n    C = 2,";
    assert_quiet("on one side", ENUM, one, "    Q = 3,");
    assert_quiet("on one side, same number", ENUM, one, "    Q = 2,");
}

#[test]
fn one_side_alone_gives_no_finding() {
    assert_quiet("clash on one side", ENUM, "    B = 2,\n    C = 2,", "");
    assert_quiet("one new number", ENUM, "    B = 2,", "");
    assert_quiet("no number", ENUM, "", "    Q = 2,");
}

#[test]
fn different_numbers_or_enums_give_no_finding() {
    assert_quiet("different numbers", ENUM, "    B = 2,", "    Q = 3,");
    let two = "enum E {\n    A = 1,\n{1}\n}\n\nenum F {\n    A = 1,\n{2}\n}\n";
    assert_quiet("two enums", two, "    B = 2,", "    Q = 2,");
    let mods = "mod a {\n    enum E {\n        A = 1,\n{1}\n    }\n}\n\nmod b {\n    enum E {\n        A = 1,\n{2}\n    }\n}\n";
    assert_quiet("two modules", mods, "        B = 2,", "        Q = 2,");
}

#[test]
fn code_that_may_be_compiled_out_or_rewritten_is_left_alone() {
    for cfg in ["#[cfg(unix)]", "#[cfg_attr(unix, x)]"] {
        let one = format!("    {cfg}\n    B = 2,");
        assert_quiet(cfg, ENUM, &one, "    Q = 2,");
        // Counted after it.
        let one = format!("    {cfg}\n    B = 2,\n    C,");
        assert_quiet(cfg, ENUM, &one, "    Q = 3,");
    }
    for text in [
        format!("#[cfg(unix)]\n{ENUM}"),
        format!("#[open_enum]\n{ENUM}"),
        format!("#[cxx::bridge]\nmod m {{\n{ENUM}}}\n"),
        format!("#[cfg(unix)]\n{ENUM}\n#[cfg(windows)]\nenum E {{\n    A = 1,\n}}\n"),
        format!("bitflags! {{\n{ENUM}}}\n"),
    ] {
        assert_quiet(&text, &text, "    B = 2,", "    Q = 2,");
    }
}

#[test]
fn odd_input_does_not_panic() {
    let max = "    B = 170141183460469231731687303715884105727,\n    C,";
    assert_quiet("i128::MAX", ENUM, max, "    Q = 2,");
    let big = "999999999999999999999999999999999999999999";
    let (one, two) = (format!("    B = {big},"), format!("    Q = {big},"));
    assert_quiet("too big", ENUM, &one, &two);
    let open = |body: &str| format!("enum E {{\n    A = 1,\n{body}");
    let found = check(
        rust(),
        &open(""),
        &open("    B = 2,\n"),
        &open("    Q = 2,\n"),
        &open("    B = 2,\n    Q = 2,\n"),
    );
    assert!(breaks(found).is_empty());
}
