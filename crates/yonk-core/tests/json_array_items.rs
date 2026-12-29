//! Bead yonk-cw5k9.40: both sides add objects at the same place in a JSON
//! array. Git's lines conflict; Yonk keeps all of them, ours first, when every
//! object of the list has its own `author_id`, `name` or `url`. Anything that
//! is not surely two separate additions stays a conflict.

use std::path::Path;

use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

fn yonk(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merges")
    .outcome
}

fn assert_git_conflicts(name: &str, base: &str, ours: &str, theirs: &str) {
    let git = merge_lines(base, ours, theirs, &Labels::default());
    assert!(!git.is_clean(), "{name}: git merges it clean");
}

/// Git conflicts, and Yonk gives `want` for ours and theirs and `swapped` with
/// the sides swapped.
fn assert_keeps_both(name: &str, path: &str, [b, o, t]: [&str; 3], want: &str, swapped: &str) {
    for (o, t, want) in [(o, t, want), (t, o, swapped)] {
        assert_git_conflicts(name, b, o, t);
        assert_eq!(
            yonk(path, b, o, t),
            MergeOutcome::Clean(want.to_owned()),
            "{name}"
        );
    }
}

/// Git conflicts, and so does Yonk, in both side orders.
fn assert_conflict(name: &str, path: &str, [b, o, t]: [&str; 3]) {
    for (o, t) in [(o, t), (t, o)] {
        assert_git_conflicts(name, b, o, t);
        let r = yonk(path, b, o, t);
        assert!(r.conflicts() > 0, "{name}: {}", r.text());
    }
}

/// `items`, one field per line, printed as an array that sits at `depth`.
/// An item is its fields; one without a `:` is printed as it is.
fn array(indent: &str, depth: usize, items: &[&[&str]]) -> String {
    let pad = |n: usize| indent.repeat(depth + n);
    let items: Vec<String> = items
        .iter()
        .map(|fields| match fields {
            [bare] if !bare.contains(':') || bare.starts_with('{') => {
                format!("{}{bare}", pad(1))
            }
            _ => format!(
                "{0}{{\n{1}{2}\n{0}}}",
                pad(1),
                pad(2),
                fields.join(&format!(",\n{}", pad(2)))
            ),
        })
        .collect();
    format!("[\n{}\n{}]", items.join(",\n"), pad(0))
}

/// A document that is one array.
fn list(items: &[&[&str]]) -> String {
    array("  ", 0, items) + "\n"
}

type Item = &'static [&'static str];

const ANA: Item = &[r#""author_id": "ana""#, r#""role": "Writer""#];
const BEN: Item = &[r#""author_id": "ben""#, r#""role": "Writer""#];
const CAM: Item = &[r#""author_id": "cam""#, r#""role": "Editor""#];
const DEE: Item = &[r#""author_id": "dee""#, r#""role": "Writer""#];
const ELI: Item = &[r#""author_id": "eli""#, r#""role": "Writer""#];
const FAY: Item = &[r#""author_id": "fay""#, r#""role": "Artist""#];
const GUS: Item = &[r#""author_id": "gus""#, r#""role": "Tester""#];

#[test]
fn one_item_against_three_at_the_end_of_a_root_array() {
    let v = [
        list(&[ANA, BEN, CAM]),
        list(&[ANA, BEN, CAM, DEE]),
        list(&[ANA, BEN, CAM, ELI, FAY, GUS]),
    ];
    assert_keeps_both(
        "root",
        "a.json",
        [&v[0], &v[1], &v[2]],
        &list(&[ANA, BEN, CAM, DEE, ELI, FAY, GUS]),
        &list(&[ANA, BEN, CAM, ELI, FAY, GUS, DEE]),
    );
}

#[test]
fn name_and_url_tell_items_apart_too() {
    for key in ["name", "url"] {
        let id = |s: &str| format!("\"{key}\": \"{s}\"");
        let ids = [id("a"), id("b"), id("c"), id("d")];
        let role = r#""role": "Writer""#;
        let items: Vec<[&str; 2]> = ids.iter().map(|id| [id.as_str(), role]).collect();
        let doc = |at: &[usize]| list(&at.iter().map(|&i| &items[i][..]).collect::<Vec<_>>());
        assert_keeps_both(
            key,
            "a.json",
            [&doc(&[0, 1]), &doc(&[0, 1, 2]), &doc(&[0, 1, 3])],
            &doc(&[0, 1, 2, 3]),
            &doc(&[0, 1, 3, 2]),
        );
    }
}

#[test]
fn an_array_inside_an_object() {
    let doc = |items: &[&[&str]]| {
        format!(
            "{{\n  \"site\": {{\n    \"title\": \"T\",\n    \"people\": {},\n    \"end\": 1\n  }}\n}}\n",
            array("  ", 2, items)
        )
    };
    assert_keeps_both(
        "nested",
        "a.json",
        [
            &doc(&[ANA, BEN]),
            &doc(&[ANA, BEN, CAM]),
            &doc(&[ANA, BEN, DEE]),
        ],
        &doc(&[ANA, BEN, CAM, DEE]),
        &doc(&[ANA, BEN, DEE, CAM]),
    );
}

#[test]
fn the_start_the_middle_and_two_places() {
    for (name, b, o, t, want, swapped) in [
        (
            "start",
            list(&[ANA, BEN]),
            list(&[CAM, ANA, BEN]),
            list(&[DEE, ANA, BEN]),
            list(&[CAM, DEE, ANA, BEN]),
            list(&[DEE, CAM, ANA, BEN]),
        ),
        (
            "middle",
            list(&[ANA, BEN]),
            list(&[ANA, CAM, BEN]),
            list(&[ANA, DEE, BEN]),
            list(&[ANA, CAM, DEE, BEN]),
            list(&[ANA, DEE, CAM, BEN]),
        ),
        (
            "two places",
            list(&[ANA, BEN]),
            list(&[ANA, CAM, BEN, FAY]),
            list(&[ANA, DEE, BEN, GUS]),
            list(&[ANA, CAM, DEE, BEN, FAY, GUS]),
            list(&[ANA, DEE, CAM, BEN, GUS, FAY]),
        ),
    ] {
        assert_keeps_both(name, "a.json", [&b, &o, &t], &want, &swapped);
    }
}

#[test]
fn layouts_are_kept() {
    const A: Item = &[r#"{ "name": "a", "tags": ["x"] }"#];
    const B: Item = &[r#"{"name":"b", "tags":["x"]}"#];
    const C: Item = &[r#"{ "name": "c",  "tags": [] }"#];
    const D: Item = &[r#"{ "name": "d", "tags": ["y"] }"#];
    let four = |items: &[&[&str]]| array("    ", 0, items) + "\n";
    let no_newline = |items: &[&[&str]]| array("  ", 0, items);
    let one_line_items = |items: &[&[&str]]| list(items);
    type Print<'p> = &'p dyn Fn(&[&[&str]]) -> String;
    for (name, print, [a, b, c, d]) in [
        ("one-line items", &one_line_items as Print, [A, B, C, D]),
        ("four spaces", &four, [ANA, BEN, CAM, DEE]),
        ("no final newline", &no_newline, [ANA, BEN, CAM, DEE]),
    ] {
        assert_keeps_both(
            name,
            "a.json",
            [&print(&[a, b]), &print(&[a, b, c]), &print(&[a, b, d])],
            &print(&[a, b, c, d]),
            &print(&[a, b, d, c]),
        );
    }
}

/// `list` under `key` of a package manifest.
fn manifest(items: &[&[&str]]) -> String {
    format!(
        "{{\n  \"name\": \"pkg\",\n  \"version\": \"1.0.0\",\n  \"contributors\": {}\n}}\n",
        array("  ", 1, items)
    )
}

const PKG: [Item; 4] = [
    &[r#""name": "Ana""#, r#""role": "Writer""#],
    &[r#""name": "Ben""#, r#""role": "Writer""#],
    &[r#""name": "Cam""#, r#""role": "Writer""#],
    &[r#""name": "Dee""#, r#""role": "Editor""#],
];

#[test]
fn package_json_keeps_both_and_its_lockfile_does_not() {
    let [a, b, c, d] = PKG;
    let v = [
        manifest(&[a, b]),
        manifest(&[a, b, c]),
        manifest(&[a, b, d]),
    ];
    let v = [v[0].as_str(), &v[1], &v[2]];
    assert_keeps_both(
        "package.json",
        "package.json",
        v,
        &manifest(&[a, b, c, d]),
        &manifest(&[a, b, d, c]),
    );
    assert_conflict("package-lock.json", "package-lock.json", v);
}

#[test]
fn anything_unsure_stays_a_conflict() {
    const X: Item = &[r#""author_id": "x""#, r#""role": "Editor""#];
    const X_ESCAPED: Item = &[r#""author_id": "\u0078""#, r#""role": "Artist""#];
    const X_KEY_ESCAPED: Item = &[r#""author_\u0069d": "x""#, r#""role": "Artist""#];
    const X_OTHER: Item = &[r#""author_id": "x""#, r#""role": "Artist""#];
    const BEN_EDITED: Item = &[r#""author_id": "ben""#, r#""role": "Boss""#];
    const NO_KEY: Item = &[r#""role": "Tester""#, r#""city": "Rome""#];
    const NUMBER: Item = &[r#""author_id": 5"#, r#""role": "Tester""#];
    const EMPTY: Item = &[r#""author_id": """#, r#""role": "Tester""#];
    const NULL: Item = &[r#""author_id": null"#, r#""role": "Tester""#];
    const ANA_AGAIN: Item = &[r#""author_id": "ana""#, r#""role": "Tester""#];
    const TWICE: Item = &[r#""author_id": "y""#, r#""role": "a""#, r#""role": "b""#];
    const ID_1: Item = &[r#""id": "1""#, r#""role": "Writer""#];
    const ID_2: Item = &[r#""id": "2""#, r#""role": "Writer""#];
    const ID_3: Item = &[r#""id": "3""#, r#""role": "Writer""#];
    const ID_4: Item = &[r#""id": "4""#, r#""role": "Writer""#];
    /// A name, then the items of base, ours and theirs.
    type Case = (&'static str, &'static [Item], &'static [Item], &'static [Item]);
    let cases: &[Case] = &[
        (
            "same key, other content",
            &[ANA, BEN],
            &[ANA, BEN, X],
            &[ANA, BEN, X_OTHER],
        ),
        (
            "same item and one more",
            &[ANA, BEN],
            &[ANA, BEN, X, CAM],
            &[ANA, BEN, DEE, X],
        ),
        (
            "same value, escaped",
            &[ANA, BEN],
            &[ANA, BEN, X],
            &[ANA, BEN, X_ESCAPED],
        ),
        (
            "same key, escaped",
            &[ANA, BEN],
            &[ANA, BEN, X],
            &[ANA, BEN, X_KEY_ESCAPED],
        ),
        ("removed", &[ANA, BEN], &[ANA, CAM], &[ANA, BEN, DEE]),
        (
            "moved",
            &[ANA, BEN, CAM],
            &[CAM, ANA, BEN, DEE],
            &[ANA, BEN, CAM, ELI],
        ),
        (
            "edited",
            &[ANA, BEN],
            &[ANA, BEN_EDITED, CAM],
            &[ANA, BEN, DEE],
        ),
        (
            "strings",
            &[&[r#""a""#], &[r#""b""#]],
            &[&[r#""a""#], &[r#""b""#], &[r#""c""#]],
            &[&[r#""a""#], &[r#""b""#], &[r#""d""#]],
        ),
        (
            "numbers",
            &[&["1"], &["2"]],
            &[&["1"], &["2"], &["3"]],
            &[&["1"], &["2"], &["4"]],
        ),
        (
            "objects and a string",
            &[ANA, BEN, &[r#""s""#]],
            &[ANA, BEN, &[r#""s""#], CAM],
            &[ANA, BEN, &[r#""s""#], DEE],
        ),
        (
            "a new string",
            &[ANA, BEN],
            &[ANA, BEN, CAM],
            &[ANA, BEN, &[r#""s""#]],
        ),
        (
            "a spread",
            &[ANA, BEN],
            &[ANA, BEN, &["...x"]],
            &[ANA, BEN, DEE],
        ),
        (
            "a call",
            &[ANA, BEN],
            &[ANA, BEN, &["f()"]],
            &[ANA, BEN, DEE],
        ),
        (
            "no key in a new item",
            &[ANA, BEN],
            &[ANA, BEN, NO_KEY],
            &[ANA, BEN, CAM],
        ),
        (
            "no key in an old item",
            &[ANA, NO_KEY],
            &[ANA, NO_KEY, FAY],
            &[ANA, NO_KEY, CAM],
        ),
        (
            "a number as key",
            &[ANA, BEN],
            &[ANA, BEN, NUMBER],
            &[ANA, BEN, CAM],
        ),
        (
            "an empty key",
            &[ANA, BEN],
            &[ANA, BEN, EMPTY],
            &[ANA, BEN, CAM],
        ),
        (
            "null as key",
            &[ANA, BEN],
            &[ANA, BEN, NULL],
            &[ANA, BEN, CAM],
        ),
        (
            "a key twice in base",
            &[ANA, ANA_AGAIN],
            &[ANA, ANA_AGAIN, FAY],
            &[ANA, ANA_AGAIN, CAM],
        ),
        (
            "a new item repeats a key of base",
            &[ANA, BEN],
            &[ANA, BEN, ANA_AGAIN],
            &[ANA, BEN, CAM],
        ),
        (
            "a member twice in one item",
            &[ANA, BEN],
            &[ANA, BEN, TWICE],
            &[ANA, BEN, CAM],
        ),
        (
            "no listed key",
            &[ID_1, ID_2],
            &[ID_1, ID_2, ID_3],
            &[ID_1, ID_2, ID_4],
        ),
    ];
    for (name, b, o, t) in cases {
        assert_conflict(name, "a.json", [&list(b), &list(o), &list(t)]);
    }
}

/// Two new items that share a value the old items don't repeat, such as the
/// next free id, may need another one: a conflict. A value that repeats in
/// base may repeat again.
#[test]
fn a_shared_new_value_conflicts_unless_base_repeats_it() {
    let item = |name: &str, more: &str| [format!("\"name\": \"{name}\""), more.to_owned()];
    // The second member of base's two items, of ours' new one, of theirs'.
    for (case, [a, b, o, t], clean) in [
        (
            "other ids",
            [r#""id": 5"#, r#""id": 6"#, r#""id": 7"#, r#""id": 8"#],
            true,
        ),
        (
            "same id",
            [r#""id": 5"#, r#""id": 6"#, r#""id": 7"#, r#""id": 7"#],
            false,
        ),
        (
            "same id, written otherwise",
            [r#""id": 5"#, r#""id": 6"#, r#""id": 7"#, r#""id": 7.0"#],
            false,
        ),
        (
            "same id, escaped",
            [
                r#""id": "5""#,
                r#""id": "6""#,
                r#""id": "7""#,
                r#""id": "\u0037""#,
            ],
            false,
        ),
        (
            "same nested id",
            [
                r#""m": { "id": 5, "s": 1 }"#,
                r#""m": { "id": 6, "s": 1 }"#,
                r#""m": { "id": 7, "s": 1 }"#,
                r#""m": { "s": 2, "id": 7 }"#,
            ],
            false,
        ),
        (
            "same id in a list of objects",
            [
                r#""ids": [{ "id": 1 }]"#,
                r#""ids": [{ "id": 2 }]"#,
                r#""ids": [{ "id": 3 }, { "id": 4 }]"#,
                r#""ids": [{ "id": 3 }]"#,
            ],
            false,
        ),
        (
            "same id in a list of other objects",
            [
                r#""ids": [{ "id": 1, "s": 1 }]"#,
                r#""ids": [{ "id": 2, "s": 1 }]"#,
                r#""ids": [{ "id": 3, "s": 1 }]"#,
                r#""ids": [[{ "s": 2, "id": 3 }]]"#,
            ],
            false,
        ),
        (
            "same id in a list of numbers",
            [
                r#""ids": [1]"#,
                r#""ids": [2]"#,
                r#""ids": [3, 4]"#,
                r#""ids": [3]"#,
            ],
            false,
        ),
        (
            "other ids in a list of objects",
            [
                r#""ids": [{ "id": 1 }]"#,
                r#""ids": [{ "id": 2 }]"#,
                r#""ids": [{ "id": 3 }, { "id": 4 }]"#,
                r#""ids": [{ "id": 5 }]"#,
            ],
            true,
        ),
        (
            "same position as in base",
            [r#""pos": 0"#, r#""pos": 0"#, r#""pos": 1"#, r#""pos": 1"#],
            true,
        ),
        // Repeated in base or not, a listed key is never shared.
        (
            "same url",
            [
                r#""url": "/a""#,
                r#""url": "/a""#,
                r#""url": "/c""#,
                r#""url": "/c""#,
            ],
            false,
        ),
    ] {
        let items = [item("a", a), item("b", b), item("c", o), item("d", t)];
        let doc = |at: &[usize]| {
            let fields: Vec<Vec<&str>> = at
                .iter()
                .map(|&i| items[i].iter().map(String::as_str).collect())
                .collect();
            list(&fields.iter().map(Vec::as_slice).collect::<Vec<_>>())
        };
        let v = [doc(&[0, 1]), doc(&[0, 1, 2]), doc(&[0, 1, 3])];
        let v = [v[0].as_str(), &v[1], &v[2]];
        if clean {
            assert_keeps_both(case, "a.json", v, &doc(&[0, 1, 2, 3]), &doc(&[0, 1, 3, 2]));
        } else {
            assert_conflict(case, "a.json", v);
        }
    }
}

/// Both sides counted their own new item: `"total": 3` would be wrong for the
/// four items of a list that keeps both.
#[test]
fn a_count_both_sides_raised_conflicts() {
    let flat = |total: u32, items: &[&[&str]]| {
        format!(
            "{{\n  \"total\": {total},\n  \"x\": 1,\n  \"people\": {}\n}}\n",
            array("  ", 1, items)
        )
    };
    let deep = |total: u32, items: &[&[&str]]| {
        format!(
            "{{\n  \"total\": {total},\n  \"x\": {{\n    \"people\": {}\n  }}\n}}\n",
            array("  ", 2, items)
        )
    };
    type Print<'p> = &'p dyn Fn(u32, &[&[&str]]) -> String;
    for (name, doc) in [("flat", &flat as Print), ("deep", &deep)] {
        let b = doc(2, &[ANA, BEN]);
        let (o, t) = (doc(3, &[ANA, BEN, CAM]), doc(3, &[ANA, BEN, DEE]));
        assert_conflict(name, "a.json", [&b, &o, &t]);
        // The count alone decides.
        let (o, t) = (doc(2, &[ANA, BEN, CAM]), doc(2, &[ANA, BEN, DEE]));
        assert_keeps_both(
            name,
            "a.json",
            [&b, &o, &t],
            &doc(2, &[ANA, BEN, CAM, DEE]),
            &doc(2, &[ANA, BEN, DEE, CAM]),
        );
    }
}

/// The count can sit anywhere in the document and be written as a string.
#[test]
fn a_count_away_from_the_list_conflicts() {
    // Base's count, then the one both sides wrote.
    for (name, before, after, two, three) in [
        ("object before", r#""meta": { "total": N },"#, "", "2", "3"),
        ("object after", "", r#", "meta": { "total": N }"#, "2", "3"),
        (
            "deeper object",
            r#""meta": { "page": { "total": N } },"#,
            "",
            "2",
            "3",
        ),
        (
            "string",
            r#""meta": { "total": N },"#,
            "",
            r#""2""#,
            r#""3""#,
        ),
        ("string beside", r#""total": N,"#, "", r#""2""#, r#""3""#),
        (
            "words",
            r#""note": N,"#,
            "",
            r#""2 people""#,
            r#""3 people""#,
        ),
        (
            "in an array",
            "",
            r#", "pages": [{ "total": N }]"#,
            "2",
            "3",
        ),
        ("new", r#""meta": { "total": N },"#, "", "null", "3"),
    ] {
        // One member per line, as `JSON.stringify` prints it.
        let doc = |n: &str, items: &[Item]| {
            let items: Vec<String> = items
                .iter()
                .map(|fields| format!("{{{}}}", fields.join(",")))
                .collect();
            let text = format!(
                "{{{}\"people\": [{}]{}}}",
                before.replace('N', n),
                items.join(","),
                after.replace('N', n)
            );
            let value: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            serde_json::to_string_pretty(&value).expect("prints") + "\n"
        };
        let b = doc(two, &[ANA, BEN]);
        let (o, t) = (doc(three, &[ANA, BEN, CAM]), doc(three, &[ANA, BEN, DEE]));
        assert_conflict(name, "a.json", [&b, &o, &t]);
        assert_conflict(name, "package.json", [&b, &o, &t]);
        // The count alone decides.
        let (o, t) = (doc(two, &[ANA, BEN, CAM]), doc(two, &[ANA, BEN, DEE]));
        assert_keeps_both(
            name,
            "a.json",
            [&b, &o, &t],
            &doc(two, &[ANA, BEN, CAM, DEE]),
            &doc(two, &[ANA, BEN, DEE, CAM]),
        );
    }
}

/// A count both sides added, that base does not have at all.
#[test]
fn a_new_count_conflicts() {
    let doc = |meta: &str, items: &[&[&str]]| {
        format!("{{\n{meta}  \"people\": {}\n}}\n", array("  ", 1, items))
    };
    let meta = "  \"meta\": {\n    \"total\": 3\n  },\n";
    assert_conflict(
        "new count",
        "a.json",
        [
            &doc("", &[ANA, BEN]),
            &doc(meta, &[ANA, BEN, CAM]),
            &doc(meta, &[ANA, BEN, DEE]),
        ],
    );
}

#[test]
fn an_empty_or_one_line_array_conflicts() {
    let (o, t) = (list(&[ANA]), list(&[BEN]));
    assert_conflict("empty base", "a.json", ["[]\n", &o, &t]);
    let one = |items: &str| format!("{{\n  \"p\": [{items}]\n}}\n");
    let (a, b, c) = (r#"{"name":"a"}"#, r#"{"name":"b"}"#, r#"{"name":"c"}"#);
    assert_conflict(
        "one line",
        "a.json",
        [
            &one(a),
            &one(&format!("{a}, {b}")),
            &one(&format!("{a}, {c}")),
        ],
    );
}
