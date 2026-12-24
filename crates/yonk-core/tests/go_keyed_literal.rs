//! Key-by-key merge of Go keyed composite literals (bead yonk-ccmsd.8).

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let [b, o, t] = [base, ours, theirs].map(|s| format!("package p\n\n{s}"));
    merge_files(Path::new("x.go"), &b, &o, &t, &MergeOptions::default())
        .expect("merge never errors")
}

/// `var x = <ty>{` with one entry per line.
fn lit(ty: &str, entries: &[&str]) -> String {
    let body: String = entries.iter().map(|e| format!("\t{e},\n")).collect();
    format!("var x = {ty}{{\n{body}}}\n")
}

/// Merges cleanly to exactly `want`, and to `swapped` with the sides swapped.
fn clean(name: &str, [base, ours, theirs]: [&str; 3], want: &str, swapped: &str) {
    for (o, t, want) in [(ours, theirs, want), (theirs, ours, swapped)] {
        let m = merge(base, o, t);
        assert_eq!(m.conflicts(), 0, "{name}: {m:?}");
        assert_eq!(m.text(), format!("package p\n\n{want}"), "{name}");
    }
}

#[test]
fn different_keys_merge_ours_first() {
    // Type, then base, ours, theirs, the merge, and the merge swapped.
    type Entries = &'static [&'static str];
    let cases: &[(&str, &str, [Entries; 5])] = &[
        (
            "the bead's fixture",
            "map[string][]string",
            [
                &["\"Array\": {\n\t\t\"at\",\n\t}"],
                &[
                    "\"Array\": {\n\t\t\"at\",\n\t}",
                    "\"Error\": {\n\t\t\"isError\",\n\t}",
                ],
                &[
                    "\"Array\": {\n\t\t\"at\",\n\t}",
                    "\"Date\": {\n\t\t\"now\",\n\t}",
                ],
                &[
                    "\"Array\": {\n\t\t\"at\",\n\t}",
                    "\"Error\": {\n\t\t\"isError\",\n\t}",
                    "\"Date\": {\n\t\t\"now\",\n\t}",
                ],
                &[
                    "\"Array\": {\n\t\t\"at\",\n\t}",
                    "\"Date\": {\n\t\t\"now\",\n\t}",
                    "\"Error\": {\n\t\t\"isError\",\n\t}",
                ],
            ],
        ),
        (
            "struct fields",
            "Options",
            [
                &["Name: \"n\""],
                &["Name: \"n\"", "Port: 1"],
                &["Name: \"n\"", "Host: h"],
                &["Name: \"n\"", "Port: 1", "Host: h"],
                &["Name: \"n\"", "Host: h", "Port: 1"],
            ],
        ),
        (
            "qualified struct type",
            "http.Server",
            [
                &["Addr: a"],
                &["Addr: a", "Handler: h"],
                &["Addr: a", "ErrorLog: l"],
                &["Addr: a", "Handler: h", "ErrorLog: l"],
                &["Addr: a", "ErrorLog: l", "Handler: h"],
            ],
        ),
        (
            "integer keys",
            "map[int]string",
            [
                &["1: \"a\""],
                &["1: \"a\"", "2: \"b\""],
                &["1: \"a\"", "3: \"c\""],
                &["1: \"a\"", "2: \"b\"", "3: \"c\""],
                &["1: \"a\"", "3: \"c\"", "2: \"b\""],
            ],
        ),
        (
            "an identical entry on both sides is kept once",
            "map[string]int",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"s\": 9", "\"b\": 2"],
                &["\"a\": 1", "\"s\": 9", "\"c\": 3"],
                &["\"a\": 1", "\"s\": 9", "\"b\": 2", "\"c\": 3"],
                &["\"a\": 1", "\"s\": 9", "\"c\": 3", "\"b\": 2"],
            ],
        ),
        (
            "ours edits an entry, theirs adds one after it",
            "map[string]int",
            [
                &["\"a\": 1"],
                &["\"a\": 5"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 5", "\"b\": 2"],
                &["\"a\": 5", "\"b\": 2"],
            ],
        ),
    ];
    for (name, ty, sides) in cases {
        let [b, o, t, want, swapped] = sides.map(|e| lit(ty, e));
        clean(name, [&b, &o, &t], &want, &swapped);
    }
    clean(
        "inline",
        [
            "var x = map[string]int{\"a\": 1}\n",
            "var x = map[string]int{\"a\": 1, \"b\": 2}\n",
            "var x = map[string]int{\"a\": 1, \"c\": 3}\n",
        ],
        "var x = map[string]int{\"a\": 1, \"b\": 2, \"c\": 3}\n",
        "var x = map[string]int{\"a\": 1, \"c\": 3, \"b\": 2}\n",
    );
    clean(
        "empty base",
        [
            "var x = map[string]int{}\n",
            &lit("map[string]int", &["\"b\": 2"]),
            &lit("map[string]int", &["\"c\": 3"]),
        ],
        &lit("map[string]int", &["\"b\": 2", "\"c\": 3"]),
        &lit("map[string]int", &["\"c\": 3", "\"b\": 2"]),
    );
}

#[test]
fn unprovable_literals_stay_conflicts() {
    type Entries = &'static [&'static str];
    let map = "map[string]int";
    let cases: &[(&str, &str, [Entries; 3])] = &[
        (
            "one key added with two values",
            map,
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 1", "\"b\": 3"],
            ],
        ),
        (
            "a key repeated within one side",
            map,
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2", "\"b\": 3"],
                &["\"a\": 1", "\"c\": 4"],
            ],
        ),
        (
            "an added key repeats a base key",
            map,
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"a\": 2"],
                &["\"a\": 1", "\"c\": 4"],
            ],
        ),
        (
            "unkeyed slice",
            "[]string",
            [&["\"a\""], &["\"a\"", "\"b\""], &["\"a\"", "\"c\""]],
        ),
        ("unkeyed struct", "T", [&["1"], &["1", "2"], &["1", "3"]]),
        (
            "keyed array",
            "[...]string",
            [
                &["0: \"a\""],
                &["0: \"a\"", "1: \"b\""],
                &["0: \"a\"", "2: \"c\""],
            ],
        ),
        (
            "map keyed by names that may be equal",
            "map[Kind]int",
            [&["A: 1"], &["A: 1", "B: 2"], &["A: 1", "C: 3"]],
        ),
        (
            "literal and name keys mixed",
            "T",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "A: 2"],
                &["\"a\": 1", "\"c\": 3"],
            ],
        ),
        (
            "escaped key",
            map,
            [
                &["\"z\": 1"],
                &["\"z\": 1", "\"\\x61\": 2"],
                &["\"z\": 1", "\"a\": 3"],
            ],
        ),
        (
            "raw string key",
            map,
            [
                &["\"z\": 1"],
                &["\"z\": 1", "`a`: 2"],
                &["\"z\": 1", "\"a\": 3"],
            ],
        ),
        (
            "integer key written two ways",
            "map[int]int",
            [&["1: 1"], &["1: 1", "0x10: 2"], &["1: 1", "16: 3"]],
        ),
        (
            "comment between entries",
            map,
            [
                &["\"a\": 1"],
                &["\"a\": 1", "// note\n\t\"b\": 2"],
                &["\"a\": 1", "\"c\": 3"],
            ],
        ),
        (
            "both rename one key",
            map,
            [&["\"a\": 1"], &["\"b\": 1"], &["\"c\": 1"]],
        ),
        (
            "both edit one entry and add another",
            map,
            [
                &["\"a\": 1"],
                &["\"a\": 2", "\"b\": 2"],
                &["\"a\": 3", "\"c\": 3"],
            ],
        ),
        (
            "one side deletes the entry the other keeps, both add",
            map,
            [&["\"a\": 1"], &["\"b\": 2"], &["\"a\": 1", "\"c\": 3"]],
        ),
    ];
    let conflicts = |name: &str, [b, o, t]: [&str; 3]| {
        for (o, t) in [(o, t), (t, o)] {
            let m = merge(b, o, t);
            assert!(m.conflicts() > 0, "{name}: {}", m.text());
        }
    };
    for (name, ty, sides) in cases {
        let [b, o, t] = sides.map(|e| lit(ty, e));
        conflicts(name, [&b, &o, &t]);
    }
    conflicts(
        "one side changes the type while both add",
        [
            &lit(map, &["\"a\": 1"]),
            &lit("map[string]int64", &["\"a\": 1", "\"b\": 2"]),
            &lit(map, &["\"a\": 1", "\"c\": 3"]),
        ],
    );
}

/// Both sides add one key far enough apart that the line merge alone is
/// clean and holds it twice.
#[test]
fn one_key_added_in_two_places_is_never_kept_twice() {
    // Type, the base entries, the added key, two values for it, and whether
    // equal entries merge clean (else they conflict too).
    type Case = (
        &'static str,
        [&'static str; 4],
        &'static str,
        [&'static str; 2],
        bool,
    );
    let cases: &[Case] = &[
        (
            "map[string]int",
            ["\"a\": 1", "\"m\": 2", "\"n\": 3", "\"z\": 4"],
            "\"b\"",
            ["7", "8"],
            true,
        ),
        (
            "map[int]int",
            ["1: 1", "2: 2", "3: 3", "4: 4"],
            "9",
            ["7", "8"],
            true,
        ),
        (
            "Options",
            ["A: 1", "M: 2", "N: 3", "Z: 4"],
            "B",
            ["7", "8"],
            true,
        ),
        (
            "map[string][]string",
            [
                "\"a\": {\"x\"}",
                "\"m\": {\"y\"}",
                "\"n\": {\"z\"}",
                "\"z\": {\"w\"}",
            ],
            "\"b\"",
            ["{\n\t\t\"p\",\n\t}", "{\n\t\t\"q\",\n\t}"],
            true,
        ),
        (
            "map[Kind]int",
            ["ast.A: 1", "ast.M: 2", "ast.N: 3", "ast.Z: 4"],
            "ast.B",
            ["7", "8"],
            false,
        ),
        (
            "map[string]int",
            ["\"a\": 1", "// note\n\t\"m\": 2", "\"n\": 3", "\"z\": 4"],
            "\"b\"",
            ["7", "8"],
            false,
        ),
        (
            "[...]int",
            ["0: 1", "1: 2", "2: 3", "3: 4"],
            "9",
            ["7", "8"],
            false,
        ),
    ];
    for (ty, base, key, [v, w], equal_is_clean) in cases {
        let with = |at: usize, value: &str| {
            let added = format!("{key}: {value}");
            let mut entries = base.to_vec();
            entries.insert(at, &added);
            lit(ty, &entries)
        };
        let b = lit(ty, base);
        // Different values, then the same one, each way round.
        for (o, t) in [(with(1, v), with(4, w)), (with(4, w), with(1, v))] {
            let m = merge(&b, &o, &t);
            assert!(m.conflicts() > 0, "{ty} {key}: {}", m.text());
        }
        for (o, t) in [(with(1, v), with(4, v)), (with(4, v), with(1, v))] {
            let m = merge(&b, &o, &t);
            assert_eq!(m.conflicts() == 0, *equal_is_clean, "{ty}: {}", m.text());
            if *equal_is_clean {
                assert_eq!(m.text(), format!("package p\n\n{o}"), "{ty}");
            }
        }
    }
}

#[test]
fn one_key_added_in_two_places_inside_a_nested_or_grouped_literal_conflicts() {
    for (open, close) in [
        ("var x = map[string]T{\n\t\"k\": {\n", "\t},\n}\n"),
        ("var x = &T{\n", "}\n"),
        ("var (\n\tx = T{\n", "\t}\n)\n"),
        // On its own this spec is a syntax error (bead yonk-41dpo).
        ("var (\n\tx T = T{\n", "\t}\n)\n"),
        ("var (\n\tx = &T{\n", "\t}\n)\n"),
    ] {
        let unit = |entries: &[&str]| {
            let body: String = entries.iter().map(|e| format!("\t\t{e},\n")).collect();
            format!("{open}{body}{close}")
        };
        let b = unit(&["A: 1", "M: 2", "N: 3", "Z: 4"]);
        let o = unit(&["A: 1", "B: 7", "M: 2", "N: 3", "Z: 4"]);
        let t = unit(&["A: 1", "M: 2", "N: 3", "Z: 4", "B: 8"]);
        for (o, t) in [(&o, &t), (&t, &o)] {
            let m = merge(&b, o, t);
            assert!(m.conflicts() > 0, "{}", m.text());
        }
    }
}

/// Different keys far apart, and one name used in two separate literals,
/// still merge clean.
#[test]
fn keys_that_do_not_clash_stay_clean() {
    let ty = "map[string]T";
    let base = ["\"a\": {N: 1}", "\"m\": {N: 2}", "\"z\": {N: 3}"];
    let [a, m, z] = base;
    clean(
        "far apart",
        [
            &lit(ty, &base),
            &lit(ty, &[a, "\"b\": {N: 4}", m, z]),
            &lit(ty, &[a, m, z, "\"c\": {N: 5}"]),
        ],
        &lit(ty, &[a, "\"b\": {N: 4}", m, z, "\"c\": {N: 5}"]),
        &lit(ty, &[a, "\"b\": {N: 4}", m, z, "\"c\": {N: 5}"]),
    );
}

/// Where a literal can be besides `var x = T{...}` (bead yonk-41dpo): the
/// text up to its brace, one entry's indent, and the text from its closing
/// brace on.
type Place = (&'static str, &'static str, &'static str);

const PLACES: &[Place] = &[
    ("var x = &T{\n", "\t", "}\n"),
    ("var x = &pkg.T{\n", "\t", "}\n"),
    ("var (\n\tx = T{\n", "\t\t", "\t}\n)\n"),
    ("var (\n\tx M = M{\n", "\t\t", "\t}\n)\n"),
    ("var (\n\tx = &T{\n", "\t\t", "\t}\n)\n"),
    ("var (\n\tx *T = &T{\n", "\t\t", "\t}\n)\n"),
    (
        "var (\n\ta = 1\n\n\t// x is documented.\n\tx = T{\n",
        "\t\t",
        "\t}\n\n\tz = 2\n)\n",
    ),
];

fn at((open, indent, close): Place, entries: &[&str]) -> String {
    let body: String = entries.iter().map(|e| format!("{indent}{e},\n")).collect();
    format!("{open}{body}{close}")
}

#[test]
fn pointer_and_grouped_literals_merge_ours_first() {
    for &place in PLACES {
        clean(
            place.0,
            [
                &at(place, &["A: 1"]),
                &at(place, &["A: 1", "B: 2"]),
                &at(place, &["A: 1", "C: 3"]),
            ],
            &at(place, &["A: 1", "B: 2", "C: 3"]),
            &at(place, &["A: 1", "C: 3", "B: 2"]),
        );
    }
    let map: Place = ("var (\n\tx = map[string]int{\n", "\t\t", "\t}\n)\n");
    clean(
        "grouped map",
        [
            &at(map, &["\"a\": 1"]),
            &at(map, &["\"a\": 1", "\"b\": 2"]),
            &at(map, &["\"a\": 1", "\"c\": 3"]),
        ],
        &at(map, &["\"a\": 1", "\"b\": 2", "\"c\": 3"]),
        &at(map, &["\"a\": 1", "\"c\": 3", "\"b\": 2"]),
    );
    clean(
        "inline in a group",
        [
            "var (\n\tx = T{A: 1}\n)\n",
            "var (\n\tx = T{A: 1, B: 2}\n)\n",
            "var (\n\tx = T{A: 1, C: 3}\n)\n",
        ],
        "var (\n\tx = T{A: 1, B: 2, C: 3}\n)\n",
        "var (\n\tx = T{A: 1, C: 3, B: 2}\n)\n",
    );
}

#[test]
fn unprovable_pointer_and_grouped_literals_stay_conflicts() {
    let conflicts = |name: &str, [b, o, t]: [&str; 3]| {
        for (o, t) in [(o, t), (t, o)] {
            let m = merge(b, o, t);
            assert!(m.conflicts() > 0, "{name}: {}", m.text());
        }
    };
    let cases: &[(&str, [&[&str]; 3])] = &[
        (
            "two values",
            [&["A: 1"], &["A: 1", "B: 2"], &["A: 1", "B: 3"]],
        ),
        (
            "repeated key",
            [&["A: 1"], &["A: 1", "B: 2", "B: 3"], &["A: 1", "C: 4"]],
        ),
        ("unkeyed", [&["1"], &["1", "2"], &["1", "3"]]),
        (
            "comment between entries",
            [&["A: 1"], &["A: 1", "// note\n\t\tB: 2"], &["A: 1", "C: 3"]],
        ),
    ];
    for &place in PLACES {
        for (name, sides) in cases {
            let [b, o, t] = sides.map(|e| at(place, e));
            conflicts(&format!("{name} in {}", place.0), [&b, &o, &t]);
        }
    }
    // The opener in each version, and what closes them all.
    let both = ["A: 1", "B: 2"];
    for (opens, close) in [
        (["var x = &[]T{\n"; 3], "}\n"),
        (["var (\n\tx = &[]T{\n"; 3], "\t}\n)\n"),
        (["var x, y = &T{\n"; 3], "}, 2\n"),
        (["var (\n\tx, y = T{\n"; 3], "\t}, 2\n)\n"),
        (["var x = T{\n", "var x = &T{\n", "var x = T{\n"], "}\n"),
        (
            [
                "var (\n\tx = T{\n",
                "var (\n\tx = &T{\n",
                "var (\n\tx = T{\n",
            ],
            "\t}\n)\n",
        ),
    ] {
        let [b, o, t] = opens.map(|open| (open, "\t\t", close));
        conflicts(
            opens[1],
            [&at(b, &both[..1]), &at(o, &both), &at(t, &["A: 1", "C: 3"])],
        );
    }
}

#[test]
fn one_entry_added_in_two_places_in_a_grouped_or_pointer_literal_is_kept_once() {
    for &place in PLACES {
        let b = at(place, &["A: 1", "M: 2", "N: 3", "Z: 4"]);
        let o = at(place, &["A: 1", "B: 7", "M: 2", "N: 3", "Z: 4"]);
        let t = at(place, &["A: 1", "M: 2", "N: 3", "Z: 4", "B: 7"]);
        clean(place.0, [&b, &o, &t], &o, &t);
    }
}
