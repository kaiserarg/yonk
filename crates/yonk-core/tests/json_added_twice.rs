//! Bead yonk-b5aq3: both sides add one key to a JSON object in different
//! places. Git's line merge is clean and holds the key twice, so a parser
//! drops one side's value: that is a conflict. Repeats that base or one side
//! wrote, and clashes that leave the key once, merge as before.
//!
//! The ignored tests are the conflicts themselves: they pass once
//! `merge_report` asks `jsonc::introduced_repeat` before it keeps a clean
//! line merge.

use std::path::Path;

use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

fn report(base: &str, ours: &str, theirs: &str) -> MergeReport {
    merge_files_report(
        Path::new("a.json"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merges")
}

fn git_is_clean(base: &str, ours: &str, theirs: &str) -> bool {
    merge_lines(base, ours, theirs, &Labels::default()).is_clean()
}

/// Git merges the versions clean; Yonk conflicts on `key`, in both side
/// orders, and keeps both sides' text.
fn assert_refused(name: &str, [b, o, t]: [&str; 3], key: &str) {
    for (o, t) in [(o, t), (t, o)] {
        assert!(git_is_clean(b, o, t), "{name}: git conflicts");
        let r = report(b, o, t);
        let text = r.outcome.text();
        assert!(r.outcome.conflicts() > 0, "{name}: {text}");
        assert!(text.contains(o) && text.contains(t), "{name}: {text}");
        let first = text.lines().next().unwrap();
        assert!(
            first.ends_with(&format!(
                "(yonk: git's line merge holds JSON key `{key}` twice)"
            )),
            "{name}: {first}"
        );
        assert!(r.refused_clean, "{name}");
        assert_eq!((r.breaks, r.line_conflicts), (0, Some(0)), "{name}");
        assert_eq!((r.config_clash, r.config_break), (None, None), "{name}");
    }
}

/// Clean as git merges it, in both side orders, with `clash` as the note.
fn assert_as_git(name: &str, [b, o, t]: [&str; 3], clash: Option<&str>) {
    for (o, t) in [(o, t), (t, o)] {
        let git = merge_lines(b, o, t, &Labels::default());
        assert!(git.is_clean(), "{name}: git conflicts");
        let r = report(b, o, t);
        assert_eq!(r.outcome, MergeOutcome::Clean(git.text), "{name}");
        assert_eq!(r.config_clash.as_deref(), clash, "{name}");
        assert!(!r.refused_clean, "{name}");
    }
}

/// A document of `members`, one per line; with `comment`, JSONC.
fn doc(comment: bool, members: &[&str]) -> String {
    let c = if comment { "  // c\n" } else { "" };
    format!("{{\n{c}  {}\n}}\n", members.join(",\n  "))
}

/// [`doc`] with the members inside the object `x`.
fn nested(comment: bool, members: &[&str]) -> String {
    let c = if comment { "    // c\n" } else { "" };
    format!(
        "{{\n  \"x\": {{\n{c}    {}\n  }}\n}}\n",
        members.join(",\n    ")
    )
}

/// `members` with `new` inserted at `i`.
fn at<'a>(members: &[&'a str], i: usize, new: &'a str) -> Vec<&'a str> {
    let mut v = members.to_vec();
    v.insert(i, new);
    v
}

const B: &[&str] = &[
    "\"b\": \"b2\"",
    "\"c\": \"c3\"",
    "\"d\": \"d4\"",
    "\"e\": \"e5\"",
];
const N1: &str = "\"n\": \"n1\"";
const N9: &str = "\"n\": \"n9\"";

type Layout = fn(bool, &[&str]) -> String;
const LAYOUTS: [(&str, Layout, &str); 2] = [("top", doc, "n"), ("nested", nested, "x.n")];

#[test]
#[ignore = "yonk-b5aq3: merge_report in structured/mod.rs keeps the clean line merge"]
fn a_key_added_on_both_sides_conflicts() {
    for (name, layout, key) in LAYOUTS {
        for comment in [false, true] {
            let v = |m: &[&str]| layout(comment, m);
            assert_refused(
                &format!("{name}, comment: {comment}"),
                [&v(B), &v(&at(B, 0, N1)), &v(&at(B, 4, N9))],
                key,
            );
        }
    }
}

#[test]
#[ignore = "yonk-b5aq3: merge_report in structured/mod.rs keeps the clean line merge"]
fn every_pair_of_places_conflicts() {
    for (name, layout, _) in LAYOUTS {
        for comment in [false, true] {
            let v = |m: &[&str]| layout(comment, m);
            for i in 0..=B.len() {
                for j in 0..=B.len() {
                    let (o, t) = (v(&at(B, i, N1)), v(&at(B, j, N9)));
                    let r = report(&v(B), &o, &t);
                    let text = r.outcome.text();
                    assert!(r.outcome.conflicts() > 0, "{name} {i} {j}: {text}");
                    assert!(
                        text.contains(N1) && text.contains(N9),
                        "{name} {i} {j}: {text}"
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "yonk-b5aq3: merge_report in structured/mod.rs keeps the clean line merge"]
fn harder_inputs_conflict() {
    let (b, o, t) = (
        doc(false, B),
        doc(false, &at(B, 0, N1)),
        doc(false, &at(B, 4, N9)),
    );
    let crlf = |s: &str| s.replace('\n', "\r\n");
    assert_refused("crlf", [&crlf(&b), &crlf(&o), &crlf(&t)], "n");
    let bom = |s: &str| format!("\u{feff}{s}");
    assert_refused("byte order mark", [&bom(&b), &bom(&o), &bom(&t)], "n");
    let escaped = t.replace("\"n\"", "\"\\u006e\"");
    assert_refused("two spellings", [&b, &o, &escaped], "n");
    let odd = |s: &str| s.replace("\": ", "\" : ");
    assert_refused("odd layout", [&odd(&b), &odd(&o), &odd(&t)], "n");
    // Control characters in the key stay out of the marker line.
    let control = |s: &str| s.replace("\"n\"", "\"n\\n\"");
    assert_refused("control character", [&b, &control(&o), &control(&t)], "n?");

    for comment in [false, true] {
        let list = |m: &[&str]| {
            let item = m.join(",\n      ");
            doc(
                comment,
                &[&format!("\"l\": [\n    {{\n      {item}\n    }}\n  ]")],
            )
        };
        assert_refused(
            &format!("in an array, comment: {comment}"),
            [&list(B), &list(&at(B, 0, N1)), &list(&at(B, 4, N9))],
            "l[].n",
        );
        let v = |m: &[&str]| doc(comment, m);
        let (x1, x2) = (
            "\"x\": {\n    \"p\": 1\n  }",
            "\"x\": {\n    \"q\": 2,\n    \"r\": 3\n  }",
        );
        let r = report(&v(B), &v(&at(B, 0, x1)), &v(&at(B, 4, x2)));
        // By key the two objects may merge into one; never into two.
        assert!(
            r.outcome.conflicts() > 0 || r.outcome.text().matches("\"x\"").count() == 1,
            "whole object, comment: {comment}: {}",
            r.outcome.text()
        );
    }
}

/// `d` is there twice.
const OLD: &[&str; 6] = &[
    "\"d\": 1",
    "\"d\": 2",
    "\"a\": 1",
    "\"m\": 1",
    "\"k\": 1",
    "\"z\": 1",
];

#[test]
fn an_old_repeat_is_no_conflict() {
    for comment in [false, true] {
        let v = |m: &[&str]| doc(comment, m);
        let mut o = *OLD;
        o[2] = "\"a\": 2";
        let mut t = *OLD;
        t[5] = "\"z\": 2";
        assert_as_git("unrelated edits", [&v(OLD), &v(&o), &v(&t)], None);
    }
    // A clash that leaves `x` once, in an object beside the old repeat,
    // keeps its note.
    let v = |m: &[&str]| {
        let o = format!("\"o\": {{\n    {}\n  }}", m.join(",\n    "));
        doc(false, &["\"d\": 1", "\"d\": 2", &o])
    };
    let (a, m, z) = ("\"a\": 1", "\"m\": 1", "\"z\": 1");
    assert_as_git(
        "key once",
        [
            &v(&["\"x\": 1", a, m, z]),
            &v(&[a, m, "\"x\": 2", z]),
            &v(&[a, m, z]),
        ],
        Some("o.x"),
    );
}

#[test]
fn a_repeat_one_side_wrote_itself_is_no_conflict() {
    for comment in [false, true] {
        let v = |m: &[&str]| doc(comment, m);
        let o = at(B, 0, "\"b\": \"again\"");
        let mut t = B.to_vec();
        t[3] = "\"e\": \"edited\"";
        assert_as_git("own repeat", [&v(B), &v(&o), &v(&t)], None);
    }
}

#[test]
fn a_clash_that_leaves_the_key_once_keeps_the_note() {
    let (a, m, z) = ("\"a\": 1", "\"m\": 1", "\"z\": 1");
    for (comment, note) in [(false, "x"), (true, "")] {
        let v = |m: &[&str]| doc(comment, m);
        let ours = v(&[a, m, "\"x\": 2", z]);
        let (base, theirs) = (v(&["\"x\": 1", a, m, z]), v(&[a, m, z]));
        assert_as_git("key once", [&base, &ours, &theirs], Some(note));
        assert_eq!(report(&base, &ours, &theirs).outcome.text(), ours);
    }
}

#[test]
fn unreadable_input_merges_as_lines() {
    let (o, t) = (doc(false, &at(B, 0, N1)), doc(false, &at(B, 4, N9)));
    let deep = |v: &str| format!("{}{v}{}\n", "[\n".repeat(200), "\n]".repeat(200));
    let cut = |s: &str| s[..s.len() - 3].to_owned();
    let b = doc(false, B);
    let open = |s: &str| format!("{s}/* open\n");
    let cases = [
        ("truncated", [cut(&b), cut(&o), cut(&t)]),
        ("open comment", [open(&b), open(&o), open(&t)]),
        ("deep", [deep(&b), deep(&o), deep(&t)]),
    ];
    for (name, [b, o, t]) in &cases {
        for (o, t) in [(o, t), (t, o)] {
            let git = merge_lines(b, o, t, &Labels::default());
            let r = report(b, o, t);
            assert_eq!(r.outcome.text(), git.text, "{name}");
            assert_eq!(r.outcome.conflicts(), git.conflicts, "{name}");
            assert_eq!(r.config_clash, None, "{name}");
        }
    }
    // Both sides add the whole file.
    assert!(report("", &o, &t).outcome.conflicts() > 0);
}

#[test]
#[ignore = "yonk-b5aq3: merge_report in structured/mod.rs keeps the clean line merge"]
fn a_new_repeat_beside_an_old_one_conflicts() {
    for comment in [false, true] {
        let v = |m: &[&str]| doc(comment, m);
        assert_refused(
            "next to a new one",
            [&v(OLD), &v(&at(OLD, 2, N1)), &v(&at(OLD, 6, N9))],
            "n",
        );
    }
}

#[test]
#[ignore = "yonk-b5aq3: merge_report in structured/mod.rs keeps the clean line merge"]
fn a_key_that_does_not_decode_is_compared_as_written() {
    let lone = |s: &str| s.replace("\"n\"", "\"\\ud800\"");
    let (o, t) = (doc(false, &at(B, 0, N1)), doc(false, &at(B, 4, N9)));
    assert_refused(
        "lone surrogate",
        [&doc(false, B), &lone(&o), &lone(&t)],
        "\"\\ud800\"",
    );
}

/// One member per line, written as given: a missing comma stays missing.
fn raw(comment: bool, nested: bool, members: &[&str]) -> String {
    let c = if comment { "// c\n" } else { "" };
    let body = format!("{c}{}\n", members.join("\n"));
    if nested {
        format!("{{\n\"x\": {{\n{body}}}\n}}\n")
    } else {
        format!("{{\n{body}}}\n")
    }
}

#[test]
#[ignore = "yonk-b5aq3: merge_report in structured/mod.rs keeps the clean line merge"]
fn an_unreadable_side_does_not_hide_a_repeat() {
    for (comment, nested) in [(false, false), (true, false), (false, true), (true, true)] {
        let v = |m: &str| raw(comment, nested, &m.split('|').collect::<Vec<_>>());
        let key = if nested { "x.n" } else { "n" };
        // Base and ours lack the comma after `c`; theirs adds it.
        assert_refused(
            &format!("one side, comment: {comment}, nested: {nested}"),
            [
                &v(r#""b": 2,|"c": 3|"d": 4,|"e": 5,|"f": 6"#),
                &v(r#""n": 1,|"b": 2,|"c": 3|"d": 4,|"e": 5,|"f": 6"#),
                &v(r#""b": 2,|"c": 3,|"d": 4,|"e": 5,|"f": 6,|"n": 9"#),
            ],
            key,
        );
        // Each side adds one of the two missing commas: only the merge parses.
        assert_refused(
            &format!("both sides, comment: {comment}, nested: {nested}"),
            [
                &v(r#""a": 1,|"b": 2,|"c": 3|"d": 4,|"e": 5,|"f": 6|"g": 7,|"h": 8,|"i": 9"#),
                &v(
                    r#""n": 1,|"a": 1,|"b": 2,|"c": 3,|"d": 4,|"e": 5,|"f": 6|"g": 7,|"h": 8,|"i": 9"#,
                ),
                &v(
                    r#""a": 1,|"b": 2,|"c": 3|"d": 4,|"e": 5,|"f": 6,|"g": 7,|"h": 8,|"i": 9,|"n": 9"#,
                ),
            ],
            key,
        );
    }
}

#[test]
fn an_old_repeat_with_an_unreadable_side_is_no_conflict() {
    for (comment, nested) in [(false, false), (true, false), (false, true), (true, true)] {
        let v = |m: &str| raw(comment, nested, &m.split('|').collect::<Vec<_>>());
        assert_as_git(
            &format!("comment: {comment}, nested: {nested}"),
            [
                &v(r#""d": 1,|"d": 2,|"a": 1,|"m": 1,|"k": 1|"y": 1,|"z": 1"#),
                &v(r#""d": 1,|"d": 2,|"a": 2,|"m": 1,|"k": 1|"y": 1,|"z": 1"#),
                &v(r#""d": 1,|"d": 2,|"a": 1,|"m": 1,|"k": 1,|"y": 1,|"z": 1"#),
            ],
            None,
        );
    }
}
