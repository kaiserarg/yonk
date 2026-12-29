//! Go `case` literals are compared by value: both sides add one value to a
//! `switch`, spelled differently, git merges it clean and the result doesn't
//! compile (bead yonk-1lp83.125). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
struct Case {
    name: String,
    text: &'static str,
    ours: String,
    theirs: String,
}

const INT: &str = "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 1:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";
const STRING: &str = "package p\n\nfunc f(x string) int {\n\tswitch x {\n\tcase \"1\":\n\t\treturn 1\n{1}\n\tcase \"2\":\n\t\treturn 2\n\tcase \"3\":\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";
const ANY: &str = "package p\n\nfunc f(x any) int {\n\tswitch x {\n\tcase 1:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";

/// Ours adds `case ours` and theirs `case theirs` to the switch in `text`.
fn case(text: &'static str, ours: &str, theirs: &str) -> Case {
    Case {
        name: format!("{ours} / {theirs}"),
        text,
        ours: format!("\tcase {ours}:\n\t\treturn 5"),
        theirs: format!("\tcase {theirs}:\n\t\treturn 6"),
    }
}

fn fill(text: &str, one: &str, two: &str) -> String {
    let line = |s: &str| match s {
        "" => String::new(),
        s => format!("{s}\n"),
    };
    text.replace("{1}\n", &line(one))
        .replace("{2}\n", &line(two))
}

/// `[base, ours, theirs, merged]`, merged as git does it, in both side orders.
fn versions(case: &Case) -> [[String; 4]; 2] {
    let base = fill(case.text, "", "");
    let ours = fill(case.text, &case.ours, "");
    let theirs = fill(case.text, "", &case.theirs);
    [(&ours, &theirs), (&theirs, &ours)].map(|(o, t)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(Language::Go, text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", case.name);
        }
        all
    })
}

fn duplicates(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::DuplicateDefinition)
        .collect()
}

fn assert_none(case: &Case) {
    for [base, ours, theirs, merged] in versions(case) {
        let found = duplicates(check(Language::Go, &base, &ours, &theirs, &merged));
        assert!(found.is_empty(), "{}: {found:?}\n{merged}", case.name);
    }
}

#[test]
fn the_beads_example_is_reported_with_both_spellings() {
    let base = "package m\n\nfunc F(n int) int {\n\tswitch n {\n\tcase 1:\n\t\treturn 1\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n\t}\n\treturn 0\n}\n";
    let one = "package m\n\nfunc F(n int) int {\n\tswitch n {\n\tcase 9:\n\t\treturn 9\n\tcase 1:\n\t\treturn 1\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n\t}\n\treturn 0\n}\n";
    let other = "package m\n\nfunc F(n int) int {\n\tswitch n {\n\tcase 1:\n\t\treturn 1\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n\tcase 0x9:\n\t\treturn 16\n\t}\n\treturn 0\n}\n";
    for (ours, theirs) in [(one, other), (other, one)] {
        let merged = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        let found = duplicates(check_merge(&[FileVersions {
            path: "a.go",
            base,
            ours,
            theirs,
            merged: &merged.text,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::DuplicateDefinition);
        assert_eq!(found[0].path.as_deref(), Some("a.go"));
        assert_eq!(found[0].symbol, "9");
        assert_eq!(
            found[0].message,
            "the merged file has one value 2 times in one switch, as the cases `9` and `0x9`, which doesn't compile"
        );
    }
}

#[test]
fn equal_values_spelled_differently_are_reported_once() {
    let ints = [
        ("10", "1_0"),
        ("8", "010"),
        ("8", "0o10"),
        ("5", "0b101"),
        ("0xAB", "0Xab"),
        ("-9", "-0x9"),
        ("9", "+9"),
        ("0", "-0"),
        ("'a'", r"'\x61'"),
        ("'a'", r"'\u0061'"),
        (r"'\n'", r"'\012'"),
        (r"'\''", r"'\x27'"),
        ("'ÿ'", r"'\xff'"),
    ];
    let strings = [
        ("\"k\"", "`k`"),
        ("\"A\"", r#""\x41""#),
        ("\"é\"", r#""\xc3\xa9""#),
        ("\"é\"", r#""\u00e9""#),
        (r#""\"\\""#, r#"`"\`"#),
        (r#""a\tb""#, r#""a\011b""#),
    ];
    let all = (ints.iter().map(|p| (INT, p)))
        .chain(ints.iter().map(|p| (ANY, p)))
        .chain(strings.iter().map(|p| (STRING, p)));
    for (text, &(one, two)) in all {
        // The first spelling in the merged text is the symbol.
        for [base, ours, theirs, merged] in &versions(&case(text, one, two)) {
            let found = duplicates(check(Language::Go, base, ours, theirs, merged));
            assert_eq!(found.len(), 1, "{one} / {two}: {found:?}\n{merged}");
            assert_eq!(found[0].symbol, one);
            let both = format!("`{one}` and `{two}`");
            assert!(found[0].message.contains(&both), "{found:?}");
        }
    }
}

#[test]
fn a_value_inside_a_list_is_reported() {
    for [base, ours, theirs, merged] in versions(&case(INT, "7, 9", "0x9")) {
        let found = duplicates(check(Language::Go, &base, &ours, &theirs, &merged));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("`9` and `0x9`"), "{found:?}");
    }
}

#[test]
fn values_of_different_types_are_not_reported() {
    let asserted = "package p\n\nfunc f(x any) int {\n\tswitch x.(any) {\n\tcase 1:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";
    for text in [ANY, asserted] {
        for (one, two) in [("9", "9.0"), ("'a'", "97"), ("\"9\"", "9"), ("'9'", "\"9\"")] {
            assert_none(&case(text, one, two));
        }
    }
}

#[test]
fn different_values_are_not_reported() {
    assert_none(&case(INT, "10", "010"));
    assert_none(&case(INT, "9", "-9"));
    for (one, two) in [
        (r#""\xff""#, r#""\u00ff""#),
        (r"`\n`", r#""\n""#),
        (r#""\x414""#, "\"A\""),
    ] {
        assert_none(&case(STRING, one, two));
    }
}

#[test]
fn literals_that_cannot_be_read_exactly_are_not_reported() {
    for (one, two) in [
        ("18446744073709551616", "0x10000000000000000"),
        ("-9223372036854775809", "-0x8000000000000001"),
        (
            "340282366920938463463374607431768211456",
            "0x100000000000000000000000000000000",
        ),
        (r"'\ud800'", r"'\U0000d800'"),
    ] {
        assert_none(&case(INT, one, two));
    }
    for (one, two) in [(r#""\q""#, "\"q\""), (r#""\400""#, r#""\u0100""#)] {
        assert_none(&case(STRING, one, two));
    }
}

#[test]
fn a_pair_the_merge_did_not_make_is_not_reported() {
    let in_base = "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 9:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\treturn 2\n\tcase 0x9:\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";
    assert_none(&case(in_base, "7", "8"));
    // One side adds both.
    assert_none(&case(INT, "9, 0x9", "8"));
    // Only one side adds the value.
    assert_none(&case(INT, "0x9", "8"));
    let one_side = Case {
        theirs: String::new(),
        ..case(INT, "9, 0x9", "")
    };
    assert_none(&one_side);
}

#[test]
fn equal_values_in_other_places_are_not_reported() {
    let two = "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 1:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\treturn 2\n\t}\n\tswitch x {\n\tcase 3:\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";
    let nested = "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 1:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\tswitch x {\n\t\tcase 3:\n\t\t\treturn 3\n{2}\n\t\tdefault:\n\t\t\treturn 4\n\t\t}\n\t}\n\treturn 0\n}\n";
    let tagless = "package p\n\nfunc f(x int) int {\n\tswitch {\n\tcase 1:\n\t\treturn 1\n{1}\n\tcase 2:\n\t\treturn 2\n\tcase 3:\n\t\treturn 3\n{2}\n\tdefault:\n\t\treturn 4\n\t}\n}\n";
    for text in [two, nested, tagless] {
        assert_none(&case(text, "9", "0x9"));
    }
}
