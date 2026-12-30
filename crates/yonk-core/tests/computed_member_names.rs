//! TypeScript types with a property named by a dotted string (`'a.b'`,
//! `"a.b"`, `['a.b']`) split into their members when every other member is a
//! plainly named property (bead yonk-cw5k9.85).

use std::path::Path;
use yonk_core::merge::merge_files;
use yonk_core::parse::parse_entities;
use yonk_core::{Language, MergeOptions, MergeOutcome};

/// A type with `add` after its first member (`first`) and before its closing
/// brace (`last`).
fn toggles(first: &str, last: &str) -> String {
    let mut out = String::from("export interface Toggles {\n  alpha?: boolean;\n");
    out += &lines(first);
    for name in ["bravo", "charlie", "delta", "echo"] {
        out += &format!("  {name}?: boolean;\n");
    }
    out += &lines(last);
    out + "}\n"
}

fn lines(members: &str) -> String {
    members.lines().map(|m| format!("  {m}\n")).collect()
}

/// The merge of `ours` and `theirs` in both side orders.
fn both_orders(base: &str, ours: &str, theirs: &str) -> [MergeOutcome; 2] {
    [(ours, theirs), (theirs, ours)]
        .map(|(o, t)| merge_files(Path::new("a.ts"), base, o, t, &MergeOptions::default()).unwrap())
}

fn assert_conflict(base: &str, ours: &str, theirs: &str) {
    for r in both_orders(base, ours, theirs) {
        assert!(
            matches!(r, MergeOutcome::Conflict { .. }),
            "base:\n{base}ours:\n{ours}theirs:\n{theirs}got: {r:?}"
        );
    }
}

/// Every line of each side is in the clean result, once.
fn assert_keeps_both(base: &str, ours: &str, theirs: &str) {
    for r in both_orders(base, ours, theirs) {
        let MergeOutcome::Clean(text) = &r else {
            panic!("ours:\n{ours}theirs:\n{theirs}got: {r:?}");
        };
        for line in ours.lines().chain(theirs.lines()) {
            assert_eq!(
                text.lines().filter(|l| *l == line).count(),
                1,
                "{line:?} in:\n{text}"
            );
        }
        assert_eq!(
            text.lines().count(),
            ours.lines().count() + theirs.lines().count() - base.lines().count(),
            "{text}"
        );
    }
}

/// `one` against `other`, added at the same place and apart.
fn assert_adds_conflict(one: &str, other: &str) {
    let base = toggles("", "");
    assert_conflict(&base, &toggles("", one), &toggles("", other));
    assert_conflict(&base, &toggles("", one), &toggles(other, ""));
    assert_conflict(&base, &toggles(one, ""), &toggles("", other));
}

#[test]
fn a_dotted_name_and_a_plain_one_added_at_one_place_merge() {
    let base = toggles("", "");
    for dotted in [
        "['ui.panelV2']?: boolean;",
        "'ui.panelV2'?: boolean;",
        "\"ui.panelV2\"?: boolean;",
        "/** The new panel. */\n['ui.panelV2']?: boolean;",
        "['ui-kit.$panel_v2']?: boolean;",
    ] {
        let ours = toggles("", dotted);
        for other in [
            "recorder?: boolean;",
            "'side-bar'?: boolean;",
            "'ui.other'?: string;",
        ] {
            assert_keeps_both(&base, &ours, &toggles("", other));
            assert_keeps_both(&base, &ours, &toggles(other, ""));
        }
    }
    // A type that has one already, and an object type.
    let base = toggles("", "'ui.old'?: boolean;");
    let ours = toggles("", "'ui.old'?: boolean;\n'ui.new'?: boolean;");
    let theirs = toggles("", "'ui.old'?: boolean;\nrecorder?: boolean;");
    assert_keeps_both(&base, &ours, &theirs);
    let alias = |text: String| text.replace("interface Toggles {", "type Toggles = {");
    assert_keeps_both(&alias(base), &alias(ours), &alias(theirs));
}

#[test]
fn a_dotted_name_alone_in_its_type_leaves_it_whole() {
    let src = "interface T {\n  'a.b'?: boolean;\n}\n";
    let names = parse_entities(Language::TypeScript, src).unwrap();
    assert!(names.iter().all(|e| e.name != "T.a%2Eb"), "{names:?}");
    let alone = |members: &str| format!("interface T {{\n{members}}}\n");
    let base = alone("  'a.b'?: boolean;\n");
    let ours = alone("  'a.b'?: boolean;\n  'c.d'?: boolean;\n");
    let theirs = alone("  'a.b'?: boolean;\n  [KEY]?: boolean;\n");
    assert_conflict(&base, &ours, &theirs);
}

#[test]
fn the_three_spellings_name_one_member() {
    for (one, other) in [
        ("['a.b']?: boolean;", "'a.b'?: string;"),
        ("['a.b']?: boolean;", "\"a.b\"?: string;"),
        ("'a.b'?: boolean;", "\"a.b\"?: string;"),
    ] {
        assert_adds_conflict(one, other);
    }
    let names: Vec<String> = parse_entities(
        Language::TypeScript,
        "interface T {\n  'a.b'?: string;\n  \"c.d\"?: string;\n  ['e.f']?: string;\n}\n",
    )
    .unwrap()
    .into_iter()
    .map(|e| e.name)
    .filter(|n| n.starts_with("T.") && !n.ends_with("|$"))
    .collect();
    assert_eq!(names, ["T.a%2Eb", "T.c%2Ed", "T.e%2Ef"]);
    assert_eq!(
        Language::TypeScript.display_name("field", "T.a%2Eb"),
        Some("T.a.b".to_string())
    );
}

#[test]
fn a_dotted_name_against_an_unclear_member_conflicts() {
    for other in [
        "[KEY]?: boolean;",
        "'a\\x2eb'?: boolean;",
        "[name: string]: boolean | undefined;",
        "run(): void;",
        "get size(): number;",
        "(value: string): void;",
        "new (value: string): Toggles;",
        "['c']?: boolean;",
        "1?: boolean;",
    ] {
        for dotted in ["['a.b']?: boolean;", "'a.b'?: boolean;"] {
            assert_adds_conflict(dotted, other);
        }
    }
}

#[test]
fn an_unclear_member_anywhere_in_the_type_leaves_it_whole() {
    for unclear in [
        "run(): void;",
        "[KEY]?: boolean;",
        "[name: string]: unknown;",
    ] {
        let src = format!("interface T {{\n  'a.b'?: boolean;\n  {unclear}\n}}\n");
        let names = parse_entities(Language::TypeScript, &src).unwrap();
        assert!(names.iter().all(|e| e.name != "T.a%2Eb"), "{unclear}");
    }
    // Both add beside one that base has.
    let base = toggles("[KEY]?: boolean;", "'a.b'?: boolean;");
    let ours = toggles("[KEY]?: boolean;", "'a.b'?: boolean;\n'c.d'?: boolean;");
    let theirs = toggles("[KEY]?: boolean;", "'a.b'?: boolean;\n'c.d'?: string;");
    assert_conflict(&base, &ours, &theirs);
}

#[test]
fn a_renamed_type_with_a_dotted_name_stays_whole() {
    let base = toggles("", "");
    let ours = toggles("", "'a.b'?: boolean;").replace("Toggles", "Switches");
    let theirs = toggles("", "[KEY]?: boolean;");
    assert_conflict(&base, &ours, &theirs);
    assert_conflict(&base, &ours, &toggles("[KEY]?: boolean;", ""));
}

#[test]
fn rival_changes_to_one_dotted_member_conflict() {
    let base = toggles("", "'a.b'?: boolean;");
    let renamed = toggles("", "'a.c'?: boolean;");
    let other = toggles("", "'a.d'?: boolean;");
    let edited = toggles("", "'a.b'?: string;");
    assert_conflict(&base, &renamed, &other);
    assert_conflict(&base, &renamed, &edited);
    // The new name written elsewhere.
    assert_conflict(&base, &toggles("'a.c'?: boolean;", ""), &other);
    assert_conflict(&base, &toggles("'a.c'?: boolean;", ""), &edited);
}

#[test]
fn a_crlf_side_changes_nothing() {
    let base = toggles("", "");
    let ours = toggles("", "'a.b'?: boolean;").replace('\n', "\r\n");
    assert_conflict(&base, &ours, &toggles("[KEY]?: boolean;", ""));
}

#[test]
fn a_type_without_a_dotted_name_splits_as_before() {
    let src = "interface T {\n  'a-b'?: string;\n  run(): void;\n  [KEY]?: string;\n}\n";
    let names: Vec<String> = parse_entities(Language::TypeScript, src)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n.starts_with("T.") && !n.ends_with("|$"))
        .collect();
    assert_eq!(names, ["T.'a-b'", "T.run", "T.[KEY]"]);
}

#[test]
fn one_plain_name_written_two_ways_in_a_dotted_type_conflicts() {
    let base = toggles("", "'a.b'?: boolean;");
    let with = |first: &str, last: &str| {
        let last = format!("'a.b'?: boolean;\n{last}");
        toggles(first, &last)
    };
    let (plain, quoted) = ("foo?: boolean;", "'foo'?: string;");
    assert_conflict(&base, &with("", plain), &with("", quoted));
    assert_conflict(&base, &with("", plain), &with(quoted, ""));
    assert_conflict(&base, &with(plain, ""), &with("", quoted));
}
