//! Old duplicate keys in a JSON file: a key base already holds twice, and
//! that neither side touched, does not stop the key-by-key merge of the rest
//! of the file. Any change to a copy keeps today's line merge, except a copy
//! that one side adds in a config file (see `json_new_duplicate_key.rs`).

use std::path::Path;

use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::structured::json::{merge, merge_config, merge_lock};
use yonk_core::structured::Structured;
use yonk_core::{MergeOptions, MergeOutcome};

type Driver = fn(&str, &str, &str) -> Structured;

/// A document of `members`, one per line, two-space indent.
fn doc(members: &[&str]) -> String {
    format!("{{\n  {}\n}}\n", members.join(",\n  "))
}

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

/// Clean as `want`, and clean with the sides swapped, as `swapped`.
fn assert_clean(name: &str, driver: Driver, [b, o, t]: [&str; 3], want: &str, swapped: &str) {
    assert_eq!(
        driver(b, o, t),
        Structured::Clean(want.to_owned()),
        "{name}"
    );
    assert_eq!(
        driver(b, t, o),
        Structured::Clean(swapped.to_owned()),
        "{name}, swapped"
    );
}

const PLAN: &str = "\"plan\": \"Plan\"";
const REPORT: &str = "\"report\": \"Report\"";
const END: &str = "\"END\": \"end\"";

/// `members`, with `extra` added before `END`.
fn with(members: &[&str], extra: &[&str]) -> String {
    doc(&[members, extra, &[END]].concat())
}

#[test]
fn fixture_merges_by_key() {
    let base = include_str!("../../../tests/fixtures/json_old_duplicate_key/base.json");
    let ours = include_str!("../../../tests/fixtures/json_old_duplicate_key/ours.json");
    let theirs = include_str!("../../../tests/fixtures/json_old_duplicate_key/theirs.json");
    let expected = include_str!("../../../tests/fixtures/json_old_duplicate_key/expected.json");
    // The line merge conflicts, so the clean result comes from the keys.
    assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
    assert_eq!(
        file_merge(base, ours, theirs),
        MergeOutcome::Clean(expected.to_owned())
    );
    assert!(matches!(
        file_merge(base, theirs, ours),
        MergeOutcome::Clean(_)
    ));
}

#[test]
fn untouched_duplicates_are_kept_byte_for_byte() {
    let nested = "\"o\": {\n    \"d\": 1,\n    \"x\": 0,\n    \"d\": 2\n  }";
    let array =
        "\"l\": [\n    {\n      \"d\": 1,\n      \"d\": 1\n    },\n    {\"d\": 1, \"d\": 2}\n  ]";
    // Members before `END` that both sides leave alone.
    let cases: [(&str, &[&str]); 7] = [
        ("same value", &["\"d\": 1", "\"d\": 1"]),
        ("different values", &["\"d\": 1", "\"d\": 2"]),
        ("apart", &["\"d\": 1", "\"s\": 0", "\"d\": 2"]),
        ("three copies", &["\"d\": 1", "\"d\": 2", "\"d\": 1"]),
        ("nested", &[nested]),
        ("in an array", &[array]),
        (
            "with an escaped key",
            &["\"d\": 1", "\"d\": 2", "\"x\\\"y\": 0"],
        ),
    ];
    for (name, members) in cases {
        let base = with(members, &[]);
        let ours = with(members, &[PLAN]);
        let theirs = with(members, &[REPORT]);
        for driver in [merge as Driver, merge_config, merge_lock] {
            assert_clean(
                name,
                driver,
                [&base, &ours, &theirs],
                &with(members, &[PLAN, REPORT]),
                &with(members, &[REPORT, PLAN]),
            );
        }
    }
}

#[test]
fn both_sides_change_the_object_that_holds_the_duplicates() {
    let nest = |extra: &str| {
        format!("{{\n  \"o\": {{\n    \"d\": 1,\n    \"d\": 2,\n{extra}    \"z\": 0\n  }}\n}}\n")
    };
    let (p, r) = ("    \"plan\": 1,\n", "    \"report\": 1,\n");
    assert_clean(
        "nested",
        merge_config,
        [&nest(""), &nest(p), &nest(r)],
        &nest(&format!("{p}{r}")),
        &nest(&format!("{r}{p}")),
    );
}

#[test]
fn a_new_key_lands_next_to_the_same_copy() {
    let (d1, d2, new) = ("\"d\": 1", "\"d\": 2", "\"new\": 0");
    let base = doc(&[d1, d2, "\"s\": 0", END]);
    let ours = doc(&[d1, d2, "\"s\": 0", PLAN, END]);
    let cases: [(&str, [&str; 5], [&str; 6]); 3] = [
        (
            "after the second copy",
            [d1, d2, new, "\"s\": 0", END],
            [d1, d2, new, "\"s\": 0", PLAN, END],
        ),
        (
            "between the copies",
            [d1, new, d2, "\"s\": 0", END],
            [d1, new, d2, "\"s\": 0", PLAN, END],
        ),
        (
            "before the first copy",
            [new, d1, d2, "\"s\": 0", END],
            [new, d1, d2, "\"s\": 0", PLAN, END],
        ),
    ];
    for (name, theirs, want) in cases {
        let (theirs, want) = (doc(&theirs), doc(&want));
        assert_clean(name, merge_config, [&base, &ours, &theirs], &want, &want);
    }
}

#[test]
fn package_json_bump_rule_still_runs() {
    let pkg = |v: &str, extra: &str| {
        format!(
            "{{\n  \"k\": 1,\n  \"k\": 2,\n{extra}  \"dependencies\": {{\n    \"a\": \"{v}\"\n  }}\n}}\n"
        )
    };
    let (p, r) = ("  \"plan\": 1,\n", "  \"report\": 1,\n");
    assert_clean(
        "bump",
        merge,
        [&pkg("^1.0.0", ""), &pkg("^1.1.0", p), &pkg("^1.2.0", r)],
        &pkg("^1.2.0", &format!("{p}{r}")),
        &pkg("^1.2.0", &format!("{r}{p}")),
    );
}

#[test]
fn a_touched_duplicate_stays_as_today() {
    let (d1, d2, s) = ("\"d\": 1", "\"d\": 2", "\"s\": 0");
    let base: &[&str] = &[d1, d2, s];
    let obj_inline: &[&str] = &["\"d\": {\"x\": 1}", d2, s];
    let obj_lines: &[&str] = &["\"d\": {\n    \"x\": 1\n  }", d2, s];
    let parent: &[&str] = &["\"o\": {\n    \"d\": 1,\n    \"d\": 2\n  }", s];
    let list: &[&str] = &[
        "\"l\": [\n    {\n      \"d\": 1,\n      \"d\": 2\n    }\n  ]",
        s,
    ];
    let list_edit: &[&str] = &[
        "\"l\": [\n    {\n      \"d\": 1,\n      \"d\": 2\n    },\n    3\n  ]",
        s,
    ];
    // (name, base, ours, theirs), before `END`.
    type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a [&'a str]);
    let cases: [Case; 15] = [
        ("edit the first copy", base, &["\"d\": 3", d2, s], base),
        ("edit the second copy", base, &[d1, "\"d\": 3", s], base),
        ("delete the first copy", base, &[d2, s], base),
        ("delete the second copy", base, &[d1, s], base),
        ("delete both copies", base, &[s], base),
        ("add a third copy", base, &[d1, d2, d2, s], base),
        ("swap the copies", base, &[d2, d1, s], base),
        ("move a copy past a key", base, &[d1, s, d2], base),
        ("duplicate a unique key", &[d1, s], base, &[d1, s]),
        ("duplicate a unique key on both sides", &[d1, s], base, base),
        ("respell a copy", base, &[d1, "\"\\u0064\": 2", s], base),
        ("reformat a copy's value", obj_inline, obj_lines, obj_inline),
        ("delete the parent object", parent, &[s], parent),
        ("edit an array that holds copies", list, list_edit, list),
        ("same edit on both sides", base, &[d1, s], &[d1, s]),
    ];
    for (name, base, ours, theirs) in cases {
        let b = with(base, &[]);
        let o = with(ours, &[PLAN]);
        let t = with(theirs, &[REPORT]);
        // A copy only one side adds: `merge_config` keeps it, and every other
        // key merges.
        let kept: Option<&[&str]> = match name {
            "add a third copy" | "duplicate a unique key" => Some(ours),
            "edit an array that holds copies" => Some(list_edit),
            _ => None,
        };
        let by_config = kept.is_some_and(|k| k != list_edit);
        let mut clean = Vec::new();
        for (o, t) in [(&o, &t), (&t, &o)] {
            for driver in [merge as Driver, merge_lock] {
                assert_eq!(driver(&b, o, t), Structured::Unsupported, "{name}");
            }
            let extra = if o.contains(PLAN) {
                [PLAN, REPORT]
            } else {
                [REPORT, PLAN]
            };
            let kept = kept.map(|members| with(members, &extra));
            let config = match &kept {
                Some(text) if by_config => Structured::Clean(text.clone()),
                _ => Structured::Unsupported,
            };
            assert_eq!(merge_config(&b, o, t), config, "{name}");
            // The file merge then goes on as it did before: the JSONC merge,
            // which reads only the array case (one side changed the array,
            // whole), then the line merge.
            let (want, is_clean) = if let Some(text) = kept {
                (text, true)
            } else {
                let line = merge_lines(&b, o, t, &Labels::default());
                let is_clean = line.is_clean();
                (line.text, is_clean)
            };
            let got = file_merge(&b, o, t);
            assert_eq!(got.text(), want, "{name}");
            assert_eq!(got.conflicts() == 0, is_clean, "{name}");
            clean.push(is_clean);
        }
        assert_eq!(clean[0], clean[1], "{name}: same status both ways");
    }
}

#[test]
fn a_clash_on_another_key_is_still_a_conflict() {
    let v = |s: &str| doc(&["\"d\": 1", "\"d\": 2", s, END]);
    let (base, ours, theirs) = (v("\"s\": 0"), v("\"s\": 1"), v("\"s\": 2"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(merge_config(&base, o, t), Structured::conflict_on("s"));
        assert!(file_merge(&base, o, t).conflicts() > 0);
    }
}

#[test]
fn a_new_duplicate_from_two_spellings_is_refused_next_to_an_old_one() {
    let v = |s: &str| doc(&["\"d\": 1", "\"d\": 2", s, END]);
    let base = doc(&["\"d\": 1", "\"d\": 2", END]);
    let (ours, theirs) = (v("\"a\": 1"), v("\"\\u0061\": 1"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(merge_config(&base, o, t), Structured::Unsupported);
    }
}
