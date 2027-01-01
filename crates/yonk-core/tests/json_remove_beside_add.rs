//! One side of a JSON file removes entries where the other adds new ones: both
//! changes stay, in every layout. So does an entry that both sides added with
//! the same value but other blanks.

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

/// The clean merge, or `None` for a conflict.
fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let path = Path::new("prices.json");
    match merge_files(path, base, ours, theirs, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// Compact JSON (no blanks, and no brackets or commas in strings) with one
/// member or item per line.
fn pretty(compact: &str, indent: &str, eol: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    let mut last = ' ';
    for c in compact.chars() {
        let opened = matches!(last, '{' | '[');
        let closes = matches!(c, '}' | ']');
        depth -= usize::from(closes);
        if opened != closes || last == ',' {
            out.push_str(eol);
            out.push_str(&indent.repeat(depth));
        }
        out.push(c);
        if c == ':' {
            out.push(' ');
        }
        depth += usize::from(matches!(c, '{' | '['));
        last = c;
    }
    out
}

const LAYOUTS: [(&str, &str, bool); 6] = [
    ("  ", "\n", true),
    ("    ", "\n", false),
    ("\t", "\n", true),
    ("  ", "\r\n", true),
    ("    ", "\r\n", false),
    ("\t", "\r\n", true),
];

/// Runs `check` on the versions in every layout, at the top of the file and
/// inside another object.
fn in_every_layout<const N: usize>(versions: [&str; N], check: impl Fn([String; N], &str)) {
    for (indent, eol, newline) in LAYOUTS {
        for nested in [false, true] {
            let text = versions.map(|v| {
                let v = match nested {
                    true => format!("{{\"first\":0,\"in\":{v},\"last\":[1,2]}}"),
                    false => v.to_owned(),
                };
                pretty(&v, indent, eol) + if newline { eol } else { "" }
            });
            check(
                text,
                &format!("{versions:?} {indent:?} {eol:?} {newline} nested: {nested}"),
            );
        }
    }
}

#[test]
fn a_removal_beside_an_addition_keeps_both() {
    // Base, the side that removes, the side that adds, and the result with the
    // first and with the second of them as ours.
    for [base, removes, adds, want, swapped] in [
        // The entry between two others.
        [
            r#"{"a":1,"b":2,"c":3}"#,
            r#"{"a":1,"c":3}"#,
            r#"{"a":1,"b":2,"n":9,"c":3}"#,
            r#"{"a":1,"n":9,"c":3}"#,
            r#"{"a":1,"n":9,"c":3}"#,
        ],
        // The first one.
        [
            r#"{"a":1,"b":2}"#,
            r#"{"b":2}"#,
            r#"{"a":1,"n":{"x":1},"b":2}"#,
            r#"{"n":{"x":1},"b":2}"#,
            r#"{"n":{"x":1},"b":2}"#,
        ],
        // The last one.
        [
            r#"{"a":1,"b":{"x":1,"y":2}}"#,
            r#"{"a":1}"#,
            r#"{"a":1,"b":{"x":1,"y":2},"n":9}"#,
            r#"{"a":1,"n":9}"#,
            r#"{"a":1,"n":9}"#,
        ],
        // The only one.
        [
            r#"{"b":2}"#,
            r#"{}"#,
            r#"{"b":2,"n":9}"#,
            r#"{"n":9}"#,
            r#"{"n":9}"#,
        ],
        // Both sides add at one place, and one removes: ours first.
        [
            r#"{"z":1,"b":2,"d":4}"#,
            r#"{"z":1,"q":5,"p":6,"d":4}"#,
            r#"{"z":1,"n":8,"m":9,"b":2,"d":4}"#,
            r#"{"z":1,"q":5,"p":6,"n":8,"m":9,"d":4}"#,
            r#"{"z":1,"n":8,"m":9,"q":5,"p":6,"d":4}"#,
        ],
        // One puts two entries in place of `b` and `c`, the other adds two
        // after `c`. Those are two places, so the file's order decides, not
        // which side is ours (`keyed::places`, as for a renamed key).
        [
            r#"{"z":1,"b":2,"c":{"x":1},"d":4}"#,
            r#"{"z":1,"q":5,"p":6,"d":4}"#,
            r#"{"z":1,"b":2,"c":{"x":1},"n":8,"m":9,"d":4}"#,
            r#"{"z":1,"q":5,"p":6,"n":8,"m":9,"d":4}"#,
            r#"{"z":1,"q":5,"p":6,"n":8,"m":9,"d":4}"#,
        ],
        // Each puts one in place of another neighbour: again two places.
        [
            r#"{"z":1,"b":2,"c":3,"d":4}"#,
            r#"{"z":1,"q":5,"c":3,"d":4}"#,
            r#"{"z":1,"b":2,"n":9,"d":4}"#,
            r#"{"z":1,"q":5,"n":9,"d":4}"#,
            r#"{"z":1,"q":5,"n":9,"d":4}"#,
        ],
        // An entry both keep merges field by field.
        [
            r#"{"z":1,"b":{"x":1,"y":2},"c":3}"#,
            r#"{"z":1,"b":{"x":7,"y":2}}"#,
            r#"{"z":1,"b":{"x":1,"y":8},"c":3,"n":9}"#,
            r#"{"z":1,"b":{"x":7,"y":8},"n":9}"#,
            r#"{"z":1,"b":{"x":7,"y":8},"n":9}"#,
        ],
    ] {
        in_every_layout(
            [base, removes, adds, want, swapped],
            |[b, r, a, want, swapped], name| {
                assert_eq!(merge(&b, &r, &a), Some(want), "{name}");
                assert_eq!(merge(&b, &a, &r), Some(swapped), "swapped {name}");
            },
        );
    }
}

#[test]
fn what_has_no_single_answer_stays_a_conflict() {
    for [base, ours, theirs] in [
        // The removed entry was changed.
        [
            r#"{"a":1,"b":2,"c":3}"#,
            r#"{"a":1,"c":3}"#,
            r#"{"a":1,"b":7,"n":9,"c":3}"#,
        ],
        [
            r#"{"a":1,"b":{"x":1,"y":2},"c":3}"#,
            r#"{"a":1,"c":3}"#,
            r#"{"a":1,"b":{"x":1,"y":7},"c":3}"#,
        ],
        // One key added twice, with two values.
        [
            r#"{"a":1,"b":2,"c":3}"#,
            r#"{"a":1,"n":8,"c":3}"#,
            r#"{"a":1,"b":2,"n":9,"c":3}"#,
        ],
        // Renamed on one side, changed on the other, where git conflicts too.
        [
            r#"{"a":1,"b":2,"c":3}"#,
            r#"{"a":1,"bb":2,"c":3}"#,
            r#"{"a":1,"b":7,"c":3}"#,
        ],
        [
            r#"{"a":1,"b":{"x":1,"y":2},"c":3}"#,
            r#"{"a":1,"bb":{"x":1,"y":2},"c":3}"#,
            r#"{"a":1,"b":{"x":7,"y":2},"c":3}"#,
        ],
        // A removal in an array.
        [
            r#"{"a":[1,2,3],"c":3}"#,
            r#"{"a":[1,3],"c":3}"#,
            r#"{"a":[1,2,9,3],"c":3}"#,
        ],
    ] {
        in_every_layout([base, ours, theirs], |[b, o, t], name| {
            assert_eq!(merge(&b, &o, &t), None, "{name}");
            assert_eq!(merge(&b, &t, &o), None, "swapped {name}");
        });
    }
}

/// Files with CRLF line ends or odd blanks that hold a key twice don't get the
/// rules of this file.
#[test]
fn a_duplicate_key_stays_a_conflict() {
    let plain = [
        r#"{"a":1,"b":2,"c":3}"#,
        r#"{"a":1,"n":8,"c":3}"#,
        r#"{"a":1,"b":2,"n":8,"m":9,"c":3}"#,
    ];
    for twice in 0..3 {
        let mut versions = plain.map(str::to_owned);
        versions[twice] = versions[twice].replace(r#""c":3"#, r#""c":3,"c":4"#);
        let crlf = versions.clone().map(|v| pretty(&v, "  ", "\r\n"));
        let mut blanks = versions.map(|v| pretty(&v, "  ", "\n"));
        blanks[2] = blanks[2].replace(r#""n": 8"#, r#""n":   8"#);
        for [b, o, t] in [&crlf, &blanks] {
            assert_eq!(merge(b, o, t), None, "{twice} {b:?}");
            assert_eq!(merge(b, t, o), None, "{twice} {b:?}");
        }
    }
}

/// The blanks of one entry both sides added are ours'; the rest of the file
/// stays as it was.
#[test]
fn an_entry_added_twice_with_other_blanks_is_one() {
    let file = |entries: &str| {
        // A blank line, and an object on one line without blanks.
        format!("{{\n    \"z\": {{\n        \"x\": [\n            1\n        ]\n\n    }},\n{entries}    \"d\": {{\"v\":1}}\n}}\n")
    };
    let gone = "    \"gone\": 1,\n";
    let usual = "    \"n\": {\n        \"x\": 1,\n        \"y\": [1, 2]\n    },\n";
    let more = "    \"m\": 5,\n";
    for odd in [
        "    \"n\":     {\n        \"x\": 1,\n        \"y\": [1, 2]\n    },\n",
        "  \"n\" : {\n        \"x\":1,\n\n        \"y\": [1,2] },\n",
        "    \"n\": {\"x\": 1, \"y\": [1, 2]},\n",
    ] {
        let base = file(gone);
        let (o, t) = (file(usual), file(&[gone, odd, more].concat()));
        let want = file(&[usual, more].concat());
        assert_eq!(merge(&base, &o, &t), Some(want), "{odd}");
        let want = file(&[odd, more].concat());
        assert_eq!(merge(&base, &t, &o), Some(want), "{odd}");

        let crlf = |s: &str| s.replace('\n', "\r\n");
        let want = file(&[usual, more].concat());
        assert_eq!(
            merge(&crlf(&base), &crlf(&o), &crlf(&t)),
            Some(crlf(&want)),
            "{odd}"
        );

        // Another value, or a number written another way, is no blank.
        for other in [
            odd.replace('2', "3"),
            odd.replace('2', "2.0"),
            odd.replace('x', "w"),
        ] {
            let t = file(&[gone, &other, more].concat());
            assert_eq!(merge(&base, &o, &t), None, "{other}");
            assert_eq!(merge(&base, &t, &o), None, "{other}");
        }
    }
}

/// Blanks count inside a string.
#[test]
fn a_string_that_differs_in_blanks_is_another_value() {
    let base = "{\n  \"z\": 1,\n  \"b\": 2,\n  \"d\":  4\n}\n";
    let ours = base.replace("  \"b\": 2,\n", "  \"n\": \"x y\",\n");
    let theirs = base.replace("  \"b\": 2,\n", "  \"b\": 2,\n  \"n\":  \"x  y\",\n");
    assert_eq!(merge(base, &ours, &theirs), None);
    assert_eq!(merge(base, &theirs, &ours), None);
}

/// A version part each side raised alone stays a conflict in CRLF files that
/// only merge without their carriage returns.
#[test]
fn version_parts_split_over_the_sides_conflict() {
    let base = r#"{"version_major":1,"version_minor":2,"l":{"b":1}}"#;
    let ours = r#"{"version_major":2,"version_minor":2,"l":{}}"#;
    let theirs = r#"{"version_major":1,"version_minor":3,"l":{"b":1,"n":2}}"#;
    in_every_layout([base, ours, theirs], |[b, o, t], name| {
        assert_eq!(merge(&b, &o, &t), None, "{name}");
        assert_eq!(merge(&b, &t, &o), None, "{name}");
    });
}

/// `{}` on our side has no indent: the other versions give it.
#[test]
fn an_emptied_file_takes_the_indent_of_the_other_side() {
    let base = pretty(r#"{"b":2}"#, "\t", "\n") + "\n";
    let theirs = pretty(r#"{"b":2,"n":{"x":1}}"#, "\t", "\n") + "\n";
    let want = pretty(r#"{"n":{"x":1}}"#, "\t", "\n") + "\n";
    assert_eq!(merge(&base, "{}\n", &theirs), Some(want));
}

// ---- A clean result is the merge of the three values. ----

/// The 3-way merge of three values, `None` being absent; `Err` for a clash.
/// Arrays are one value here.
fn by_value(b: Option<&Value>, o: Option<&Value>, t: Option<&Value>) -> Result<Option<Value>, ()> {
    if o == t || t == b {
        return Ok(o.cloned());
    }
    if o == b {
        return Ok(t.cloned());
    }
    let empty = Map::new();
    let bm = b.map_or(Some(&empty), Value::as_object).ok_or(())?;
    let om = o.and_then(Value::as_object).ok_or(())?;
    let tm = t.and_then(Value::as_object).ok_or(())?;
    let mut out = Map::new();
    for k in om.keys().chain(tm.keys()) {
        if let Some(v) = by_value(bm.get(k), om.get(k), tm.get(k))? {
            out.insert(k.clone(), v);
        }
    }
    Ok(Some(Value::Object(out)))
}

/// An entry: its name, and a number that picks its value.
type Entries = Vec<(u8, u8)>;

/// The value picked by `n`, as compact JSON: a number, an array or an object.
fn value(n: u8) -> String {
    match n % 6 {
        0 | 1 => format!("{}", n / 6),
        2 => format!("[1,{}]", n / 6 % 3),
        k => {
            let fields = (0..k - 1).map(|f| format!("\"f{f}\":{}", (n / 6 + f) % 3));
            format!("{{{}}}", fields.collect::<Vec<_>>().join(","))
        }
    }
}

fn compact(entries: &Entries) -> String {
    let members = entries
        .iter()
        .map(|(k, n)| format!("\"k{k}\":{}", value(*n)));
    format!("{{{}}}", members.collect::<Vec<_>>().join(","))
}

/// Each edit removes the entry of that name or puts it at a place, or changes
/// its value.
fn edited(base: &Entries, edits: &[(u8, u8, u8)]) -> Entries {
    let mut out = base.clone();
    for &(k, n, at) in edits {
        match out.iter().position(|(key, _)| *key == k) {
            Some(i) if at % 3 > 0 => drop(out.remove(i)),
            Some(i) => out[i].1 = n,
            None => out.insert(usize::from(at) % (out.len() + 1), (k, n)),
        }
    }
    out
}

/// `text` with other blanks at the places `odd` picks.
fn respaced(text: &str, odd: u8) -> String {
    let mut n = 0u8;
    let mut out = String::new();
    for part in text.split_inclusive(": ") {
        out.push_str(part);
        n = n.wrapping_mul(5).wrapping_add(odd);
        if odd > 0 && n % 4 == 0 {
            out.push_str("   ");
        }
    }
    out
}

#[test]
fn a_clean_result_is_the_merge_of_the_three_values() {
    let env = Config::default();
    let config = Config {
        cases: env.cases.max(1500),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    };
    let entries = proptest::collection::btree_map(0u8..12, any::<u8>(), 0..7)
        .prop_map(|m| m.into_iter().collect::<Entries>())
        .prop_shuffle();
    let edits = || proptest::collection::vec((0u8..12, 0u8..40, any::<u8>()), 1..5);
    let odd = || prop_oneof![Just([0u8; 3]), any::<[u8; 3]>()];
    let strategy = (entries, edits(), edits(), 0..LAYOUTS.len(), odd());
    let (clean, conflicts) = (Cell::new(0), Cell::new(0));
    TestRunner::new(config)
        .run(&strategy, |(base, ours, theirs, layout, odd)| {
            let (indent, eol, newline) = LAYOUTS[layout];
            let versions = [
                base.clone(),
                edited(&base, &ours),
                edited(&base, &theirs),
            ]
            .map(|v| compact(&v));
            let mut n = 0;
            let [b, o, t] = versions.each_ref().map(|v| {
                n += 1;
                let text = pretty(v, indent, eol) + if newline { eol } else { "" };
                respaced(&text, odd[n - 1])
            });
            let Some(text) = merge(&b, &o, &t) else {
                conflicts.set(conflicts.get() + 1);
                return Ok(());
            };
            // Git's own clean text wins, right or not.
            let git = merge_lines(&b, &o, &t, &Labels::default());
            if git.is_clean() && git.text == text {
                return Ok(());
            }
            clean.set(clean.get() + 1);
            let json = |s: &str| serde_json::from_str::<Value>(s);
            let got = json(&text).map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
            let [bv, ov, tv] = versions.each_ref().map(|v| json(v).unwrap());
            let want = by_value(Some(&bv), Some(&ov), Some(&tv));
            prop_assert_eq!(Ok(Some(got)), want, "{}\n{}\n{}\n=> {}", b, o, t, text);
            prop_assert_eq!(eol == "\r\n", text.contains('\r'));
            prop_assert_eq!(text.matches('\r').count(), text.matches("\r\n").count());
            Ok(())
        })
        .unwrap();
    let (clean, conflicts) = (clean.get(), conflicts.get());
    assert!(clean > 300 && conflicts > 100, "{clean} {conflicts}");
}
