//! JSON translation files whose lines are not all laid out the same way (a
//! few with another indent, or `"key":"v"`): they merge key by key, and a line
//! neither side touched keeps its exact bytes. Anything in doubt stays a
//! conflict, or goes to the line merge as before.

use std::path::Path;

use proptest::prelude::*;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::structured::json::{merge, merge_config, merge_lock};
use yonk_core::structured::{self, Format, Structured};
use yonk_core::{MergeOptions, MergeOutcome};

fn file_merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new("en.json"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merges")
    .outcome
}

fn line_merge_conflicts(base: &str, ours: &str, theirs: &str) -> bool {
    !merge_lines(base, ours, theirs, &Labels::default()).is_clean()
}

/// `s` with its one `from` replaced.
fn edit(s: &str, from: &str, to: &str) -> String {
    assert_eq!(s.matches(from).count(), 1, "{from:?} in {s}");
    s.replacen(from, to, 1)
}

/// Unusual blanks and escapes, an escaped key, an old duplicate key and a
/// nested object. The lines of `wide` and `last` end in blanks.
const ODD: &str = concat!(
    "{\n",
    "  \"title\": \"Title\",\n",
    "    \"four\": \"caf\\u00e9 \\\"q\\\" a\\/b \u{2191}\",\n",
    "  \"tight\":\"v\",\n",
    "\t\"tab\": 1.50e+3,\n",
    "  \"wide\" :  \"w\",  \n",
    "  \"dup\": \"one\",\n",
    "  \"k\\u00e9y\": \"x\",\n",
    "    \"dup\":\"two\",\n",
    "  \"list\": [\"a\",  \"b\" ],\n",
    "  \"nested\": {\n",
    "      \"in\":1,\n",
    "    \"z\": 2\n",
    "    },\n",
    "  \"last\": \"l\"\t\n",
    "}\n",
);
const LAST: &str = "  \"last\": \"l\"\t\n";

#[test]
fn untouched_lines_keep_their_bytes() {
    let ours = edit(
        &edit(ODD, "\"tight\":\"v\"", "\"tight\":\"v2\""),
        LAST,
        "  \"last\": \"l\",\t\n    \"from_ours\":\"\\u00e8\"\n",
    );
    let theirs = edit(
        &edit(ODD, "\"wide\" :  \"w\"", "\"wide\" :  \"w2\""),
        LAST,
        "  \"last\": \"l\",\t\n  \"from_theirs\" : \"t\" \n",
    );
    let both = |added: &str| {
        let s = edit(ODD, "\"tight\":\"v\"", "\"tight\":\"v2\"");
        let s = edit(&s, "\"wide\" :  \"w\"", "\"wide\" :  \"w2\"");
        edit(&s, LAST, &format!("  \"last\": \"l\",\t\n{added}"))
    };
    for (o, t, added) in [
        (
            &ours,
            &theirs,
            "    \"from_ours\":\"\\u00e8\",\n  \"from_theirs\" : \"t\" \n",
        ),
        (
            &theirs,
            &ours,
            "  \"from_theirs\" : \"t\", \n    \"from_ours\":\"\\u00e8\"\n",
        ),
    ] {
        assert!(line_merge_conflicts(ODD, o, t));
        let got = file_merge(ODD, o, t);
        assert_eq!(got, MergeOutcome::Clean(both(added)));
        // Every line of base that no side edited, in order, byte for byte.
        // The old last member gains its comma and nothing else.
        let untouched: Vec<&str> = ODD
            .split_inclusive('\n')
            .filter(|l| !l.contains("tight") && !l.contains("wide") && *l != LAST)
            .collect();
        let kept: Vec<&str> = got
            .text()
            .split_inclusive('\n')
            .filter(|l| untouched.contains(l))
            .collect();
        assert_eq!(kept, untouched);
    }
}

#[test]
fn a_nested_object_changed_on_both_sides_merges_by_key() {
    let ours = edit(ODD, "    \"z\": 2\n", "    \"z\": 2,\n     \"o\":3\n");
    let theirs = edit(ODD, "    \"z\": 2\n", "    \"z\": 2,\n  \"t\" : 4\n");
    for (o, t, inner) in [
        (&ours, &theirs, "     \"o\":3,\n  \"t\" : 4\n"),
        (&theirs, &ours, "  \"t\" : 4,\n     \"o\":3\n"),
    ] {
        assert!(line_merge_conflicts(ODD, o, t));
        let want = edit(ODD, "    \"z\": 2\n", &format!("    \"z\": 2,\n{inner}"));
        assert_eq!(file_merge(ODD, o, t), MergeOutcome::Clean(want));
    }
}

#[test]
fn removals_and_one_sided_blanks_merge() {
    // One side removes the last member and respaces another, the other side
    // edits the member before the last and closes the object elsewhere.
    let ours = edit(ODD, "    },\n  \"last\": \"l\"\t\n", "    }\n");
    let ours = edit(&ours, "  \"title\": ", "\t\"title\":");
    let theirs = edit(ODD, "    \"z\": 2\n    }", "    \"z\": 5\n  }");
    let want = edit(&ours, "    \"z\": 2\n    }", "    \"z\": 5\n  }");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert!(line_merge_conflicts(ODD, o, t));
        assert_eq!(file_merge(ODD, o, t), MergeOutcome::Clean(want.clone()));
    }
}

#[test]
fn the_final_newline_merges_three_ways() {
    let body = ODD.strip_suffix('\n').expect("ends in a newline");
    let ours = edit(body, "\"title\": \"Title\"", "\"title\": \"T\"");
    let theirs = edit(body, "\"four\": \"caf", "\"four\": \"Caf");
    let want = edit(&ours, "\"four\": \"caf", "\"four\": \"Caf");
    // Endings of (base, ours, theirs, want).
    for (b, o, t, w) in [
        ("\n", "\n", "\n", "\n"),
        ("", "", "", ""),
        ("", "\n", "", "\n"),
        ("\n", "", "\n", ""),
    ] {
        let (b, o, t) = (
            format!("{body}{b}"),
            format!("{ours}{o}"),
            format!("{theirs}{t}"),
        );
        let want = MergeOutcome::Clean(format!("{want}{w}"));
        assert!(line_merge_conflicts(&b, &o, &t));
        assert_eq!(file_merge(&b, &o, &t), want);
        assert_eq!(file_merge(&b, &t, &o), want);
    }
}

#[test]
fn a_clash_stays_a_conflict() {
    let title = "  \"title\": \"Title\",\n";
    let nested = "  \"nested\": {\n      \"in\":1,\n    \"z\": 2\n    },\n";
    // (name, text in base, in ours, in theirs)
    let cases = [
        (
            "two values",
            title,
            "  \"title\": \"A\",\n",
            "  \"title\": \"B\",\n",
        ),
        (
            "added twice with different values",
            title,
            "  \"title\": \"Title\",\n  \"new\":1,\n",
            "  \"title\": \"Title\",\n  \"new\":2,\n",
        ),
        (
            "added twice with different blanks",
            title,
            "  \"title\": \"Title\",\n  \"new\":1,\n",
            "  \"title\": \"Title\",\n  \"new\": 1,\n",
        ),
        (
            "objects added with different blanks",
            title,
            "  \"title\": \"Title\",\n  \"new\": {\n    \"a\": 1\n  },\n",
            "  \"title\": \"Title\",\n  \"new\": {\n    \"b\": 1\n   },\n",
        ),
        ("removed and edited", title, "", "  \"title\": \"B\",\n"),
        ("removed and respaced", title, "", "\t\"title\": \"Title\",\n"),
        (
            "an array edited on both sides",
            "[\"a\",  \"b\" ]",
            "[\"a\",  \"b\", \"c\" ]",
            "[\"z\",  \"b\" ]",
        ),
        (
            "respaced and edited",
            title,
            "  \"title\":\"Title\",\n",
            "  \"title\": \"B\",\n",
        ),
        (
            "respaced in two ways",
            title,
            "  \"title\":\"Title\",\n",
            "\t\"title\": \"Title\",\n",
        ),
        (
            "an object respaced in two ways",
            nested,
            "  \"nested\": {\n      \"in\":1,\n    \"z\": 2\n  },\n",
            "  \"nested\": {\n      \"in\":1,\n    \"z\": 2\n\t},\n",
        ),
        (
            "an object removed and edited",
            nested,
            "",
            "  \"nested\": {\n      \"in\":1,\n    \"z\": 3\n    },\n",
        ),
        (
            "an object put on one line and edited",
            nested,
            "  \"nested\": {\"in\":1, \"z\": 2},\n",
            "  \"nested\": {\n      \"in\":1,\n    \"z\": 3\n    },\n",
        ),
    ];
    for (name, base, ours, theirs) in cases {
        let (o, t) = (edit(ODD, base, ours), edit(ODD, base, theirs));
        for (o, t) in [(&o, &t), (&t, &o)] {
            assert!(merge_config(ODD, o, t).is_conflict(), "{name}");
            assert!(file_merge(ODD, o, t).conflicts() > 0, "{name}");
        }
    }
}

#[test]
fn what_is_not_provably_safe_is_left_to_the_line_merge() {
    let title = "  \"title\": \"Title\",\n";
    let two = "    \"dup\":\"two\",\n";
    // One side's change; the other side only adds a key.
    let deep = format!(
        "{title}  \"deep\": {}{},\n",
        "[".repeat(500),
        "]".repeat(500)
    );
    let deep_objects = format!(
        "{title}  \"deep\": {}1{},\n",
        "{\n\"a\":".repeat(500),
        "\n}".repeat(500)
    );
    let cases = [
        (
            "a duplicate added",
            title,
            "  \"title\": \"Title\",\n  \"title\": \"Title\",\n",
        ),
        ("a third copy added", two, "    \"dup\":\"two\",\n  \"dup\": 3,\n"),
        ("a copy edited", two, "    \"dup\":\"2\",\n"),
        ("a copy removed", two, ""),
        ("a copy respaced", two, "    \"dup\": \"two\",\n"),
        ("a copy respelled", two, "    \"d\\u0075p\":\"two\",\n"),
        (
            "a copy moved",
            "  \"k\\u00e9y\": \"x\",\n    \"dup\":\"two\",\n",
            "    \"dup\":\"two\",\n  \"k\\u00e9y\": \"x\",\n",
        ),
        (
            "a duplicate in a one-line object",
            title,
            "  \"title\": {\"a\": 1, \"a\": 2},\n",
        ),
        ("a blank line", title, "  \"title\": \"Title\",\n\n"),
        ("a comment", title, "  \"title\": \"Title\", // c\n"),
        ("CRLF", title, "  \"title\": \"Title\",\r\n"),
        (
            "two members on a line",
            title,
            "  \"title\": \"Title\", \"b\": 1,\n",
        ),
        ("a blank before the comma", title, "  \"title\": \"Title\" ,\n"),
        ("the value on the next line", title, "  \"title\":\n\"Title\",\n"),
        ("a trailing comma", LAST, "  \"last\": \"l\",\n"),
        ("no comma", title, "  \"title\": \"Title\"\n"),
        ("an escape JSON lacks", title, "  \"title\": \"\\q\",\n"),
        ("a string over two lines", title, "  \"title\": \"a\\\nb\",\n"),
        ("a number JSON lacks", title, "  \"title\": 1.2.3,\n"),
        ("text after the root", LAST, "  \"last\": \"l\"\n} x\n"),
        ("deep arrays", title, &deep),
        ("deep objects", title, &deep_objects),
    ];
    let other = edit(ODD, "\"tab\": 1.50e+3", "\"tab\": 2");
    for (name, from, to) in cases {
        let changed = edit(ODD, from, to);
        for (b, o, t) in [
            (ODD, &*changed, &*other),
            (ODD, &*other, &*changed),
            (&*changed, ODD, &*other),
        ] {
            assert_eq!(merge_config(b, o, t), Structured::Unsupported, "{name}");
        }
    }
    for cut in 0..ODD.len() - 1 {
        // A file without its final newline is whole.
        if let Some(part) = ODD.get(..cut).filter(|p| p.len() + 1 < ODD.len()) {
            assert_eq!(merge_config(ODD, part, &other), Structured::Unsupported);
            assert_eq!(merge_config(ODD, &other, part), Structured::Unsupported);
        }
    }
}

#[test]
fn two_spellings_of_one_new_key_are_refused() {
    let add = |key: &str| edit(ODD, LAST, &format!("  \"last\": \"l\",\t\n  {key}: 1\n"));
    let (ours, theirs) = (add("\"a\""), add("\"\\u0061\""));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(merge_config(ODD, o, t), Structured::Unsupported);
        assert!(file_merge(ODD, o, t).conflicts() > 0);
    }
}

#[test]
fn version_parts_split_across_the_sides_are_refused() {
    let v = |major: u32, minor: u32| {
        edit(
            ODD,
            "  \"nested\": {\n      \"in\":1,\n    \"z\": 2\n    }",
            &format!("  \"version\": {{\n    \"major\":{major},\n    \"minor\": {minor}\n  }}"),
        )
    };
    let (base, ours, theirs) = (v(1, 2), v(2, 2), v(1, 3));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(merge_config(&base, o, t), Structured::Unsupported);
        assert!(file_merge(&base, o, t).conflicts() > 0);
    }
}

/// The JSONC merge reads these layouts, which the strict one does not.
#[test]
fn version_parts_split_in_another_layout_are_refused() {
    let flat = "{\n  \"a\": 0,\n  \"version_major\": 1,\n  \"version_minor\": 2\n}\n";
    let nested = "{\n  \"version\": {\n    \"major\": 1,\n    \"minor\": 2\n  }\n}\n";
    type Layout = fn(&str) -> String;
    let layouts: [(&str, Layout); 6] = [
        ("LF", str::to_owned),
        ("CRLF", |s| s.replace('\n', "\r\n")),
        ("blanks", |s| s.replace(": ", ":  ")),
        ("CRLF and blanks", |s| {
            s.replace(": ", " :\t").replace('\n', " \r\n")
        }),
        ("comment", |s| s.replacen("{\n", "{\n  // note\n", 1)),
        ("trailing comma", |s| s.replace(" 2\n", " 2,\n")),
    ];
    for (name, layout) in layouts {
        for file in [flat, nested] {
            let base = layout(file);
            let (ours, theirs) = (edit(&base, "1", "2"), edit(&base, "2", "3"));
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let got = structured::merge(Format::JsonConfig, &base, o, t);
                assert_eq!(got, Structured::Unsupported, "{name}: {base}");
                assert!(file_merge(&base, o, t).conflicts() > 0, "{name}: {base}");
            }
            // One side bumps both parts.
            let both = base.replace('2', "3").replace('1', "2");
            for (o, t) in [(&both, &base), (&base, &both), (&both, &both)] {
                let got = structured::merge(Format::JsonConfig, &base, o, t);
                assert!(matches!(got, Structured::Clean(_)), "{name}: {got:?}");
            }
        }
    }
}

#[test]
fn blanks_around_a_version_part_are_no_change_of_it() {
    let base = "{\r\n  \"version_major\": 1,\r\n  \"version_minor\": 2\r\n}\r\n";
    let ours = edit(base, ": 1", ":   1");
    let theirs = edit(base, ": 2", ": 3");
    let want = edit(&ours, ": 2", ": 3");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let got = structured::merge(Format::JsonConfig, base, o, t);
        assert_eq!(got, Structured::Clean(want.clone()));
    }
}

#[test]
fn package_manifests_and_lockfiles_still_need_the_npm_layout() {
    let ours = edit(ODD, "\"title\": \"Title\"", "\"title\": \"T\"");
    let theirs = edit(ODD, "\"tab\": 1.50e+3", "\"tab\": 2");
    assert!(matches!(
        merge_config(ODD, &ours, &theirs),
        Structured::Clean(_)
    ));
    for driver in [merge, merge_lock] {
        assert_eq!(driver(ODD, &ours, &theirs), Structured::Unsupported);
        assert_eq!(driver(ODD, &theirs, &ours), Structured::Unsupported);
    }
}

/// What a side does to a member.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Keep,
    /// To this side's own value.
    Edit,
    /// To the same value as the other side's `EditSame`.
    EditSame,
    Remove,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => Just(Op::Keep),
        1 => Just(Op::Edit),
        1 => Just(Op::EditSame),
        1 => Just(Op::Remove),
    ]
}

/// Members as (text before the value's comma, blanks after it), one a line.
fn print(members: &[(String, &str)]) -> String {
    let mut out = String::from("{\n");
    for (i, (text, tail)) in members.iter().enumerate() {
        let comma = if i + 1 < members.len() { "," } else { "" };
        out.push_str(&format!("{text}{comma}{tail}\n"));
    }
    out + "}\n"
}

proptest! {
    /// Any blanks, any edits: exactly the three-way merge by key, or a
    /// conflict when a key was changed in two ways.
    #[test]
    fn merges_exactly_by_key(
        members in prop::collection::vec(
            ("[ \t]{0,5}", "[ \t]{0,2}:[ \t]{0,2}", 0..3usize, op(), op()),
            1..9,
        ),
        adds in (0..3usize, 0..3usize),
    ) {
        // An old duplicate, the first copy oddly laid out; the second copy is
        // the last member of base.
        let first = ("   \"dup\":1".to_owned(), " ");
        let last = ("  \"dup\": \"\\u0032\"".to_owned(), "\t");
        let mut sides = [vec![first.clone()], vec![first.clone()], vec![first.clone()]];
        let mut want = vec![first];
        let mut clash = false;
        for (i, (before, colon, tail, o, t)) in members.iter().enumerate() {
            let tail = ["", " ", "\t "][*tail];
            let line = |v: &str| (format!("{before}\"k{i}\"{colon}\"{v}\""), tail);
            let apply = |op: Op, own: &str| match op {
                Op::Keep => Some(line("base")),
                Op::Edit => Some(line(own)),
                Op::EditSame => Some(line("same")),
                Op::Remove => None,
            };
            let (ov, tv) = (apply(*o, "ours"), apply(*t, "theirs"));
            clash |= ov != tv && *o != Op::Keep && *t != Op::Keep;
            want.extend(if *o == Op::Keep { tv.clone() } else { ov.clone() });
            sides[0].push(line("base"));
            sides[1].extend(ov);
            sides[2].extend(tv);
        }
        for v in sides.iter_mut().chain([&mut want]) {
            v.push(last.clone());
        }
        for (side, name, n) in [(1, "o", adds.0), (2, "t", adds.1)] {
            for i in 0..n {
                let line = (format!("      \"{name}{i}\":true"), "");
                sides[side].push(line.clone());
                want.push(line);
            }
        }
        let [b, o, t] = [0, 1, 2].map(|i| print(&sides[i]));
        let got = merge_config(&b, &o, &t);
        if clash {
            prop_assert!(got.is_conflict(), "{got:?}");
        } else {
            prop_assert_eq!(got, Structured::Clean(print(&want)));
        }
    }
}
