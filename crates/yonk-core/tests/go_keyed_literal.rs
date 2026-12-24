//! Key-by-key merge of Go keyed composite literals (bead yonk-ccmsd.8).

use std::path::Path;
use yonk_core::line::ConflictStyle;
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

/// `decls`, then `var x = <ty>{` with one entry per line, or `{}`.
fn with_decls(decls: &str, ty: &str, entries: &[&str]) -> String {
    if entries.is_empty() {
        return format!("{decls}var x = {ty}{{}}\n");
    }
    format!("{decls}{}", lit(ty, entries))
}

const CONSTS: &str = "const (\n\tKindA = \"a\"\n\tKindB = \"b\"\n\tKindC = \"c\"\n)\n\n";

/// The merge has the key sequence of the side that added, so what the keys
/// hold doesn't matter.
#[test]
fn one_side_adds_a_named_key_and_the_other_edits_a_value() {
    for (ty, a, b) in [
        ("map[ast.Kind]int", "ast.KindA", "ast.KindB"),
        ("M", "ast.KindA", "ast.KindB"),
        ("map[Kind]int", "KindA", "KindB"),
    ] {
        let entry = |key: &str, value: u8| format!("{key}: {value}");
        let (old, new, added) = (entry(a, 1), entry(a, 5), entry(b, 2));
        let want = lit(ty, &[&new, &added]);
        clean(
            ty,
            [
                &lit(ty, &[&old]),
                &lit(ty, &[&new]),
                &lit(ty, &[&old, &added]),
            ],
            &want,
            &want,
        );
    }
}

#[test]
fn named_keys_that_may_be_equal_stay_conflicts() {
    type Entries = &'static [&'static str];
    let vars = "var KindB = f()\n\nvar KindC = g()\n\n";
    let mixed = "const KindB = \"b\"\n\nvar KindC = g()\n\n";
    let equal = "const (\n\tKindA = \"a\"\n\tKindB = \"b\"\n\tKindC = \"b\"\n)\n\n";
    let map = "map[Kind]int";
    let two: [Entries; 3] = [
        &["KindA: 1"],
        &["KindA: 1", "KindB: 2"],
        &["KindA: 1", "KindC: 3"],
    ];
    let selectors: [Entries; 3] = [
        &["ast.KindA: 1"],
        &["ast.KindA: 1", "ast.KindB: 2"],
        &["ast.KindA: 1", "ast.KindC: 3"],
    ];
    // Name, declarations, type, then base, ours and theirs.
    let cases: &[(&str, &str, &str, [Entries; 3])] = &[
        ("imported names", "", "map[ast.Kind]int", selectors),
        ("imported names, named type", "", "M", selectors),
        (
            "imported names, empty base",
            "",
            "M",
            [&[], &["ast.KindB: 2"], &["ast.KindC: 3"]],
        ),
        ("variables", vars, map, two),
        // Safe, but the unit alone can't show that these are constants.
        ("different constants of the file", CONSTS, map, two),
        ("a constant and a variable", mixed, map, two),
        ("constants with one value", equal, map, two),
        (
            "one constant with two values",
            CONSTS,
            map,
            [
                &["KindA: 1"],
                &["KindA: 1", "KindB: 2"],
                &["KindA: 1", "KindB: 3"],
            ],
        ),
        (
            "a constant repeated within one side",
            CONSTS,
            map,
            [
                &["KindA: 1"],
                &["KindA: 1", "KindB: 2", "KindB: 3"],
                &["KindA: 5"],
            ],
        ),
        (
            "imported and local names mixed",
            CONSTS,
            map,
            [
                &["KindA: 1"],
                &["KindA: 1", "ast.KindB: 2"],
                &["KindA: 1", "KindC: 3"],
            ],
        ),
        (
            "call as a key",
            CONSTS,
            map,
            [
                &["KindA: 1"],
                &["KindA: 1", "f(): 2"],
                &["KindA: 1", "KindC: 3"],
            ],
        ),
        (
            "nested selector, one side adds",
            "",
            map,
            [&["a.b.C: 1"], &["a.b.C: 5"], &["a.b.C: 1", "a.b.D: 2"]],
        ),
        (
            "literal and name keys, empty base",
            "",
            "T",
            [&[], &["\"a\": 1"], &["A: 2"]],
        ),
        // Which of two equal variables wins depends on their order.
        (
            "shared name after another one",
            "",
            map,
            [&["A: 1"], &["A: 5", "S: 2"], &["A: 1", "Y: 3", "S: 2"]],
        ),
        (
            "shared name in another order",
            "",
            map,
            [
                &["A: 1"],
                &["A: 1", "X: 4", "S: 2"],
                &["A: 1", "S: 2", "Y: 3"],
            ],
        ),
    ];
    for (name, decls, ty, sides) in cases {
        let [b, o, t] = sides.map(|e| with_decls(decls, ty, e));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let m = merge(&b, o, t);
            assert!(m.conflicts() > 0, "{name}: {}", m.text());
        }
    }
}

/// A moved unit is merged without its leading blank lines, so a check that
/// reads them must not be what keeps variable keys apart.
#[test]
fn variable_keys_conflict_when_units_move_and_blank_lines_change() {
    let head = "type M map[K]int\n\nvar KindB = f()\n\nvar KindC = g()\n";
    let one = "func one() int {\n\treturn 1\n}\n";
    let two = "func two() int {\n\treturn 2\n}\n";
    let old = lit("map[K]int", &["KindA: 1"]);
    let ours = lit("map[K]int", &["KindA: 1", "KindB: 2"]);
    let theirs = lit("map[K]int", &["KindA: 1", "KindC: 3"]);
    let (x, y) = (ours.as_str(), theirs.as_str());
    let base = [head, "\n", one, "\n", &old, "\n", two].concat();
    let in_place = [head, "\n", one, "\n", y, "\n", two].concat();
    let cases = [
        (
            "moved map, same blank lines",
            [head, "\n", x, "\n", one, "\n", two].concat(),
            in_place.clone(),
        ),
        (
            "moved map, one more blank line",
            [head, "\n\n", x, "\n", one, "\n", two].concat(),
            in_place.clone(),
        ),
        (
            "moved map, no blank line",
            [head, x, "\n", one, "\n", two].concat(),
            in_place.clone(),
        ),
        (
            "swapped functions, one more blank line",
            [head, "\n", two, "\n\n", x, "\n", one].concat(),
            in_place,
        ),
        (
            "one side moves a function, the other changes the blank lines",
            [head, "\n", two, "\n", one, "\n", x].concat(),
            [head, "\n", one, "\n\n", y, "\n", two].concat(),
        ),
    ];
    for (name, o, t) in &cases {
        for (o, t) in [(o, t), (t, o)] {
            let m = merge(&base, o, t);
            assert!(m.conflicts() > 0, "{name}: {}", m.text());
        }
    }
}

/// The rule also holds for one spec of a `var (...)` group and for `&M{...}`.
#[test]
fn named_keys_in_grouped_and_pointer_literals() {
    for place in [
        ("var (\n\tx = map[ast.Kind]int{\n", "\t\t", "\t}\n)\n"),
        ("var x = &M{\n", "\t", "}\n"),
    ] {
        let b = at(place, &["ast.KindA: 1"]);
        let edits = at(place, &["ast.KindA: 5"]);
        let adds = at(place, &["ast.KindA: 1", "ast.KindB: 2"]);
        let want = at(place, &["ast.KindA: 5", "ast.KindB: 2"]);
        clean(place.0, [&b, &edits, &adds], &want, &want);

        let other = at(place, &["ast.KindA: 1", "ast.KindC: 3"]);
        for (o, t) in [(&adds, &other), (&other, &adds)] {
            let m = merge(&b, o, t);
            assert!(m.conflicts() > 0, "{}: {}", place.0, m.text());
        }
    }
}

#[test]
fn one_named_key_added_alike_by_both_sides_is_kept_once() {
    let ty = "map[ast.Kind]int";
    let want = lit(ty, &["ast.KindA: 5", "ast.KindB: 2"]);
    clean(
        ty,
        [
            &lit(ty, &["ast.KindA: 1"]),
            &want,
            &lit(ty, &["ast.KindA: 1", "ast.KindB: 2"]),
        ],
        &want,
        &want,
    );
}

/// Entries padded the way gofmt pads them (bead yonk-hn04x): each version's
/// alignment depends on its longest key.
#[test]
fn entries_realigned_by_gofmt_on_both_sides_merge() {
    // Name, then base, ours, theirs, the merge, and the merge swapped.
    type Entries = &'static [&'static str];
    let fields: &[(&str, [Entries; 5])] = &[
        (
            "both sides realign",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2"],
                &["A:   1", "Bbb: 3"],
                &["A:      1", "Longer: 2", "Bbb:    3"],
                &["A:      1", "Bbb:    3", "Longer: 2"],
            ],
        ),
        (
            "ours realigns, theirs edits the value and adds",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2"],
                &["A:   5", "Bbb: 3"],
                &["A:      5", "Longer: 2", "Bbb:    3"],
                &["A:      5", "Bbb:    3", "Longer: 2"],
            ],
        ),
        (
            "both make the same edit",
            [
                &["A: 1"],
                &["A:      5", "Longer: 2"],
                &["A:   5", "Bbb: 3"],
                &["A:      5", "Longer: 2", "Bbb:    3"],
                &["A:      5", "Bbb:    3", "Longer: 2"],
            ],
        ),
        (
            "both add one entry, padded differently",
            [
                &["A: 1"],
                &["A:      1", "Same:   9", "Longer: 2"],
                &["A:    1", "Same: 9", "Bbb:  3"],
                &["A:      1", "Same:   9", "Longer: 2", "Bbb:    3"],
                &["A:      1", "Same:   9", "Bbb:    3", "Longer: 2"],
            ],
        ),
        (
            "only one side realigns",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2"],
                &["A: 1", "B: 3"],
                &["A:      1", "Longer: 2", "B:      3"],
                &["A:      1", "B:      3", "Longer: 2"],
            ],
        ),
        (
            "an entry over several lines ends a run",
            [
                &["A: 1", "M: f(\n\t\t1,\n\t)", "Z: 1"],
                &["A:      1", "Longer: 2", "M: f(\n\t\t1,\n\t)", "Z: 1"],
                &["A:   1", "Bbb: 3", "M: f(\n\t\t1,\n\t)", "Z: 1"],
                &[
                    "A:      1",
                    "Longer: 2",
                    "Bbb:    3",
                    "M: f(\n\t\t1,\n\t)",
                    "Z: 1",
                ],
                &[
                    "A:      1",
                    "Bbb:    3",
                    "Longer: 2",
                    "M: f(\n\t\t1,\n\t)",
                    "Z: 1",
                ],
            ],
        ),
        (
            "a key's width is counted in characters",
            [
                &["A: 1"],
                &["A:    1", "Éééé: 2"],
                &["A:   1", "Bbb: 3"],
                &["A:    1", "Éééé: 2", "Bbb:  3"],
                &["A:    1", "Bbb:  3", "Éééé: 2"],
            ],
        ),
        (
            "unaligned versions keep their padding",
            [
                &["A: 1"],
                &["A:  1", "Longer: 2"],
                &["A:   1", "Bbb: 3"],
                &["A:  1", "Longer: 2", "Bbb: 3"],
                &["A:   1", "Bbb: 3", "Longer: 2"],
            ],
        ),
    ];
    for (name, sides) in fields {
        for &place in PLACES {
            let [b, o, t, want, swapped] = sides.map(|e| at(place, e));
            clean(
                &format!("{name} in {}", place.0),
                [&b, &o, &t],
                &want,
                &swapped,
            );
        }
    }
    let map = "map[string]int";
    clean(
        "string keys, one with a colon",
        [
            &lit(map, &["\"a\": 1"]),
            &lit(map, &["\"a\":      1", "\"lo:ger\": 2"]),
            &lit(map, &["\"a\":   1", "\"bbb\": 3"]),
        ],
        &lit(map, &["\"a\":      1", "\"lo:ger\": 2", "\"bbb\":    3"]),
        &lit(map, &["\"a\":      1", "\"bbb\":    3", "\"lo:ger\": 2"]),
    );
    clean(
        "a blank line ends a run",
        [
            "var x = T{\n\tA: 1,\n\n\tZ: 1,\n}\n",
            "var x = T{\n\tA:      1,\n\tLonger: 2,\n\n\tZ: 1,\n}\n",
            "var x = T{\n\tA:   1,\n\tBbb: 3,\n\n\tZ: 1,\n}\n",
        ],
        "var x = T{\n\tA:      1,\n\tLonger: 2,\n\tBbb:    3,\n\n\tZ: 1,\n}\n",
        "var x = T{\n\tA:      1,\n\tBbb:    3,\n\tLonger: 2,\n\n\tZ: 1,\n}\n",
    );
    // One side only realigned the named key, so its order is safe.
    let kinds = "map[ast.Kind]int";
    let want = lit(kinds, &["ast.A:      5", "ast.Longer: 2"]);
    clean(
        "a named key added on one side",
        [
            &lit(kinds, &["ast.A: 1"]),
            &lit(kinds, &["ast.A:      1", "ast.Longer: 2"]),
            &lit(kinds, &["ast.A: 5"]),
        ],
        &want,
        &want,
    );
}

/// gofmt compares key lengths past 40 bytes, so the padding stays as picked.
#[test]
fn a_very_long_key_keeps_the_padding_of_its_side() {
    let long = format!("L{}: 2", "o".repeat(44));
    clean(
        "long key",
        [
            &lit("T", &["A: 1"]),
            &lit("T", &["A: 1", &long]),
            &lit("T", &["A:   1", "Bbb: 3"]),
        ],
        &lit("T", &["A:   1", &long, "Bbb: 3"]),
        &lit("T", &["A:   1", "Bbb: 3", &long]),
    );
}

#[test]
fn realigned_entries_that_really_differ_stay_conflicts() {
    type Entries = &'static [&'static str];
    let var_keys = "type M map[K]int\n\nvar Longer = f()\n\nvar Bbb = g()\n\n";
    // Name, declarations, type, then base, ours and theirs.
    let cases: &[(&str, &str, &str, [Entries; 3])] = &[
        (
            "one entry edited to two values",
            "",
            "T",
            [
                &["A: 1"],
                &["A:      5", "Longer: 2"],
                &["A:   6", "Bbb: 3"],
            ],
        ),
        (
            "one key added with two values",
            "",
            "T",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2", "Same:   8"],
                &["A:    1", "Same: 9"],
            ],
        ),
        (
            "a key repeated within one side",
            "",
            "T",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2", "Longer: 3"],
                &["A:   1", "Bbb: 3"],
            ],
        ),
        (
            "spaces inside a string",
            "",
            "T",
            [
                &["A: \"x\""],
                &["A:      \"x: y\"", "Longer: 2"],
                &["A:   \"x:  y\"", "Bbb: 3"],
            ],
        ),
        (
            "a base key deleted on one side",
            "",
            "T",
            [
                &["A: 1", "B: 1"],
                &["A:      1", "Longer: 2"],
                &["A:   1", "B:   1", "Bbb: 3"],
            ],
        ),
        (
            "imported names added on both sides",
            "",
            "map[ast.Kind]int",
            [
                &["ast.A: 1"],
                &["ast.A:      1", "ast.Longer: 2"],
                &["ast.A:   1", "ast.Bbb: 3"],
            ],
        ),
        (
            "names in a written map type",
            "",
            "map[Kind]int",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2"],
                &["A:   1", "Bbb: 3"],
            ],
        ),
        (
            "variables in a named map type",
            var_keys,
            "M",
            [
                &["A: 1"],
                &["A:      1", "Longer: 2"],
                &["A:   1", "Bbb: 3"],
            ],
        ),
        (
            "trailing comments",
            "",
            "T",
            [
                &["A: 1, // note\n\tB: 1"],
                &["A:      1, // note\n\tB:      1", "Longer: 2"],
                &["A:   1, // note\n\tB:   1", "Bbb: 3"],
            ],
        ),
    ];
    for (name, decls, ty, sides) in cases {
        let [b, o, t] = sides.map(|e| with_decls(decls, ty, e));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let m = merge(&b, o, t);
            assert!(m.conflicts() > 0, "{name}: {}", m.text());
        }
    }
    let [b, o, t] = [
        lit("T", &["A: 1"]),
        lit("U", &["A:      1", "Longer: 2"]),
        lit("T", &["A:   1", "Bbb: 3"]),
    ];
    for (o, t) in [(&o, &t), (&t, &o)] {
        let m = merge(&b, o, t);
        assert!(m.conflicts() > 0, "changed type: {}", m.text());
    }
}

/// One conflict block over whole lines, with git's markers.
fn block(ours: &str, theirs: &str) -> String {
    format!("<<<<<<< ours\n{ours}=======\n{theirs}>>>>>>> theirs\n")
}

/// Conflicts in exactly `n` blocks, giving `want`.
fn conflicted(name: &str, [base, ours, theirs]: [&str; 3], n: usize, want: &str) {
    let m = merge(base, ours, theirs);
    assert_eq!(m.text(), format!("package p\n\n{want}"), "{name}");
    assert_eq!(m.conflicts(), n, "{name}");
}

/// The text with every conflict block replaced by ours' or theirs' lines.
fn take(text: &str, ours: bool) -> String {
    let mut keep = true;
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        match line.get(..7) {
            Some("<<<<<<<") => keep = ours,
            Some("=======") => keep = !ours,
            Some(">>>>>>>") => keep = true,
            _ if keep => out.push_str(line),
            _ => {}
        }
    }
    out
}

/// Both sides add one key in different places with different values: only that
/// entry conflicts, where ours has it (bead yonk-lrl1e).
#[test]
fn one_key_added_in_two_places_conflicts_on_its_entry_only() {
    let map = |ty: &'static str| -> (String, &'static str, &'static str) {
        (format!("var x = {ty}{{\n"), "\t", "}\n")
    };
    let strings = ["\"a\": 1", "\"m\": 2", "\"n\": 3", "\"z\": 4"];
    let fields = ["A: 1", "M: 2", "N: 3", "Z: 4"];
    let mut cases = vec![
        (map("map[string]int"), strings, ["\"b\": 7", "\"b\": 8"]),
        (
            map("map[int]int"),
            ["1: 1", "2: 2", "3: 3", "4: 4"],
            ["9: 7", "9: 8"],
        ),
        (map("Options"), fields, ["B: 7", "B: 8"]),
        (
            map("map[string][]string"),
            [
                "\"a\": {\"x\"}",
                "\"m\": {\"y\"}",
                "\"n\": {\"z\"}",
                "\"z\": {\"w\"}",
            ],
            ["\"b\": {\n\t\t\"p\",\n\t}", "\"b\": {\n\t\t\"q\",\n\t}"],
        ),
    ];
    for &(open, indent, close) in PLACES {
        let place = (open.to_owned(), indent, close);
        cases.push((place, fields, ["B: 7", "B: 8"]));
    }
    for ((open, indent, close), base, [v, w]) in &cases {
        let unit = |body: String| format!("{open}{body}{close}");
        let line = |e: &str| format!("{indent}{e},\n");
        let [a, m, n, z] = base.map(line);
        let (v, w) = (line(v), line(w));
        let b = unit(format!("{a}{m}{n}{z}"));
        let early = unit(format!("{a}{v}{m}{n}{z}"));
        let late = unit(format!("{a}{m}{n}{z}{w}"));

        let want = unit(format!("{a}{}{m}{n}{z}", block(&v, &w)));
        conflicted(open, [&b, &early, &late], 1, &want);
        // Either side's lines leave the key once, with that side's value.
        assert_eq!(take(&want, true), early, "{open}");
        let theirs = unit(format!("{a}{w}{m}{n}{z}"));
        assert_eq!(take(&want, false), theirs, "{open}");

        let want = unit(format!("{a}{m}{n}{z}{}", block(&w, &v)));
        conflicted(open, [&b, &late, &early], 1, &want);
        assert_eq!(take(&want, true), late, "{open}");
        let theirs = unit(format!("{a}{m}{n}{z}{v}"));
        assert_eq!(take(&want, false), theirs, "{open}");
    }
}

#[test]
fn other_changes_merge_beside_a_clashing_entry() {
    let ty = "map[string]int";
    let unit = |body: &str| format!("var x = {ty}{{\n{body}}}\n");
    let b = unit("\t\"a\": 1,\n\t\"c\": 2,\n\t\"d\": 3,\n\t\"e\": 4,\n\t\"f\": 5,\n\t\"g\": 6,\n\t\"h\": 7,\n\t\"i\": 8,\n");
    // Adds b after a and edits e.
    let o = unit("\t\"a\": 1,\n\t\"b\": 70,\n\t\"c\": 2,\n\t\"d\": 3,\n\t\"e\": 40,\n\t\"f\": 5,\n\t\"g\": 6,\n\t\"h\": 7,\n\t\"i\": 8,\n");
    // Adds y after g and b at the end.
    let t = unit("\t\"a\": 1,\n\t\"c\": 2,\n\t\"d\": 3,\n\t\"e\": 4,\n\t\"f\": 5,\n\t\"g\": 6,\n\t\"y\": 9,\n\t\"h\": 7,\n\t\"i\": 8,\n\t\"b\": 80,\n");
    let (v, w) = ("\t\"b\": 70,\n", "\t\"b\": 80,\n");
    let middle = "\t\"c\": 2,\n\t\"d\": 3,\n\t\"e\": 40,\n\t\"f\": 5,\n\t\"g\": 6,\n\t\"y\": 9,\n\t\"h\": 7,\n\t\"i\": 8,\n";
    let want = unit(&format!("\t\"a\": 1,\n{}{middle}", block(v, w)));
    conflicted("ours first", [&b, &o, &t], 1, &want);
    let want = unit(&format!("\t\"a\": 1,\n{middle}{}", block(w, v)));
    conflicted("swapped", [&b, &t, &o], 1, &want);
}

#[test]
fn two_clashing_keys_are_two_conflicts() {
    let unit = |body: String| format!("var x = Options{{\n{body}}}\n");
    let b = lit("Options", &["A: 1", "M: 2", "N: 3", "Z: 4"]);
    let o = lit(
        "Options",
        &["A: 1", "B: 7", "M: 2", "C: 5", "N: 3", "Z: 4"],
    );
    let t = lit(
        "Options",
        &["C: 6", "A: 1", "M: 2", "N: 3", "Z: 4", "B: 8"],
    );
    let want = unit(format!(
        "\tA: 1,\n{}\tM: 2,\n{}\tN: 3,\n\tZ: 4,\n",
        block("\tB: 7,\n", "\tB: 8,\n"),
        block("\tC: 5,\n", "\tC: 6,\n"),
    ));
    conflicted("two keys", [&b, &o, &t], 2, &want);
    let want = unit(format!(
        "{}\tA: 1,\n\tM: 2,\n\tN: 3,\n\tZ: 4,\n{}",
        block("\tC: 6,\n", "\tC: 5,\n"),
        block("\tB: 8,\n", "\tB: 7,\n"),
    ));
    conflicted("two keys, swapped", [&b, &t, &o], 2, &want);
}

#[test]
fn a_clashing_entry_follows_the_conflict_options() {
    let file = |entries: &[&str]| format!("package p\n\n{}", lit("Options", entries));
    let b = file(&["A: 1", "M: 2", "N: 3", "Z: 4"]);
    let early = file(&["A: 1", "B: 7", "M: 2", "N: 3", "Z: 4"]);
    let late = file(&["A: 1", "M: 2", "N: 3", "Z: 4", "B: 8"]);
    for (style, size, base) in [
        (ConflictStyle::Diff3, 7, "||||||| base\n"),
        (ConflictStyle::Merge, 11, ""),
        (ConflictStyle::Diff3, 3, "||| base\n"),
    ] {
        let mut opts = MergeOptions::default();
        opts.line.style = style;
        opts.line.marker_size = size;
        let [open, mid, close] = ["<", "=", ">"].map(|c| c.repeat(size));
        let block =
            |v: u8, w: u8| format!("{open} ours\n\tB: {v},\n{base}{mid}\n\tB: {w},\n{close} theirs\n");
        let head = "package p\n\nvar x = Options{\n\tA: 1,\n";
        let rest = "\tM: 2,\n\tN: 3,\n\tZ: 4,\n";
        for (o, t, want) in [
            (&early, &late, format!("{head}{}{rest}}}\n", block(7, 8))),
            (&late, &early, format!("{head}{rest}{}}}\n", block(8, 7))),
        ] {
            let m = merge_files(Path::new("x.go"), &b, o, t, &opts).expect("merge never errors");
            assert_eq!(m.text(), want, "{style:?} {size}");
            assert_eq!(m.conflicts(), 1, "{style:?} {size}");
        }
    }
}

/// What can't be proven entry by entry is still one conflict over the unit.
#[test]
fn a_clash_that_is_not_provable_conflicts_on_the_whole_literal() {
    type Entries = &'static [&'static str];
    let cases: &[(&str, &str, [Entries; 3])] = &[
        (
            "imported names",
            "map[Kind]int",
            [
                &["ast.A: 1", "ast.M: 2", "ast.N: 3", "ast.Z: 4"],
                &["ast.A: 1", "ast.B: 7", "ast.M: 2", "ast.N: 3", "ast.Z: 4"],
                &["ast.A: 1", "ast.M: 2", "ast.N: 3", "ast.Z: 4", "ast.B: 8"],
            ],
        ),
        (
            "names in a map",
            "map[Kind]int",
            [
                &["A: 1", "M: 2", "N: 3", "Z: 4"],
                &["A: 1", "B: 7", "M: 2", "N: 3", "Z: 4"],
                &["A: 1", "M: 2", "N: 3", "Z: 4", "B: 8"],
            ],
        ),
        (
            "comment between entries",
            "Options",
            [
                &["A: 1", "// note\n\tM: 2", "N: 3", "Z: 4"],
                &["A: 1", "B: 7", "// note\n\tM: 2", "N: 3", "Z: 4"],
                &["A: 1", "// note\n\tM: 2", "N: 3", "Z: 4", "B: 8"],
            ],
        ),
        (
            "array",
            "[...]int",
            [
                &["0: 1", "1: 2", "2: 3", "3: 4"],
                &["0: 1", "9: 7", "1: 2", "2: 3", "3: 4"],
                &["0: 1", "1: 2", "2: 3", "3: 4", "9: 8"],
            ],
        ),
        (
            "nested literal",
            "map[string]T",
            [
                &["\"k\": {\n\t\tA: 1,\n\t\tM: 2,\n\t\tN: 3,\n\t}"],
                &["\"k\": {\n\t\tA: 1,\n\t\tB: 7,\n\t\tM: 2,\n\t\tN: 3,\n\t}"],
                &["\"k\": {\n\t\tA: 1,\n\t\tM: 2,\n\t\tN: 3,\n\t\tB: 8,\n\t}"],
            ],
        ),
        (
            "one side also deletes a base entry",
            "Options",
            [
                &["A: 1", "M: 2", "N: 3", "P: 5", "Q: 6", "Z: 4"],
                &["A: 1", "B: 7", "M: 2", "N: 3", "Q: 6", "Z: 4"],
                &["A: 1", "M: 2", "N: 3", "P: 5", "Q: 6", "Z: 4", "B: 8"],
            ],
        ),
    ];
    for (name, ty, sides) in cases {
        let [b, o, t] = sides.map(|e| lit(ty, e));
        for (o, t) in [(&o, &t), (&t, &o)] {
            // The unit starts with the blank line before it.
            let want = block(&format!("\n{o}"), &format!("\n{t}"));
            let m = merge(&b, o, t);
            assert_eq!(m.text(), format!("package p\n{want}"), "{name}");
            assert_eq!(m.conflicts(), 1, "{name}");
        }
    }
}

/// Where git's line merge conflicts too, keys that may be equal must not slip
/// out of the conflict beside the clashing entry.
#[test]
fn names_that_may_be_equal_stay_in_conflict_beside_a_clash() {
    let decls = "type M map[K]int\n\nvar KindB = f()\n\nvar KindC = g()\n\n";
    let unit = |entries: &[&str]| with_decls(decls, "M", entries);
    let b = unit(&["A: 1", "N: 2", "P: 3", "Q: 4", "Z: 5"]);
    let o = unit(&["A: 1", "KindB: 7", "N: 2", "S: 8", "P: 3", "Q: 4", "Z: 5"]);
    let t = unit(&["A: 1", "KindC: 6", "N: 2", "P: 3", "Q: 4", "Z: 5", "S: 9"]);
    for (o, t) in [(&o, &t), (&t, &o)] {
        let m = merge(&b, o, t);
        assert!(m.conflicts() > 0, "{}", m.text());
        // Each side of the conflicts has its own name and not the other's.
        for (ours, side) in [(true, o), (false, t)] {
            let text = take(m.text(), ours);
            for name in ["KindB: 7", "KindC: 6"] {
                assert_eq!(text.contains(name), side.contains(name), "{}", m.text());
            }
        }
    }
}

/// `var x = <ty>{...}` on one line.
fn inline(ty: &str, entries: &[&str]) -> String {
    format!("var x = {ty}{{{}}}\n", entries.join(", "))
}

#[test]
fn entries_added_inline_get_lines_of_their_own_when_the_other_side_spreads_the_literal() {
    // Inline base, multi-line side, inline side, the merge, and it swapped.
    type Entries = &'static [&'static str];
    let cases: &[(&str, &str, [Entries; 5])] = &[
        (
            "each side adds one",
            "T",
            [
                &["A: 1"],
                &["A: 1", "B: 2"],
                &["A: 1", "C: 3"],
                &["A: 1", "B: 2", "C: 3"],
                &["A: 1", "C: 3", "B: 2"],
            ],
        ),
        (
            "map",
            "map[string]int",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 1", "\"c\": 3"],
                &["\"a\": 1", "\"b\": 2", "\"c\": 3"],
                &["\"a\": 1", "\"c\": 3", "\"b\": 2"],
            ],
        ),
        (
            "pointer",
            "&T",
            [
                &["A: 1"],
                &["A: 1", "B: 2"],
                &["A: 1", "C: 3"],
                &["A: 1", "B: 2", "C: 3"],
                &["A: 1", "C: 3", "B: 2"],
            ],
        ),
        (
            "the inline side adds two",
            "T",
            [
                &["A: 1"],
                &["A: 1", "B: 2"],
                &["A: 1", "C: 3", "D: 4"],
                &["A: 1", "B: 2", "C: 3", "D: 4"],
                &["A: 1", "C: 3", "D: 4", "B: 2"],
            ],
        ),
        (
            "layout only, and an addition",
            "T",
            [
                &["A: 1", "D: 4"],
                &["A: 1", "D: 4"],
                &["A: 1", "D: 4", "C: 3"],
                &["A: 1", "D: 4", "C: 3"],
                &["A: 1", "D: 4", "C: 3"],
            ],
        ),
        (
            "layout only, and an edit",
            "T",
            [
                &["A: 1", "D: 4"],
                &["A: 1", "D: 4"],
                &["A: 1", "D: 5"],
                &["A: 1", "D: 5"],
                &["A: 1", "D: 5"],
            ],
        ),
        (
            "an addition before the first entry",
            "T",
            [
                &["A: 1"],
                &["A: 1", "B: 2"],
                &["C: 3", "A: 1"],
                &["C: 3", "A: 1", "B: 2"],
                &["C: 3", "A: 1", "B: 2"],
            ],
        ),
        (
            "empty base",
            "T",
            [
                &[],
                &["B: 2"],
                &["C: 3", "D: 4"],
                &["B: 2", "C: 3", "D: 4"],
                &["C: 3", "D: 4", "B: 2"],
            ],
        ),
        (
            "an untouched entry is padded for a longer key",
            "T",
            [
                &["A: 1"],
                &["A: 1"],
                &["A: 1", "Longer: 2"],
                &["A:      1", "Longer: 2"],
                &["A:      1", "Longer: 2"],
            ],
        ),
        (
            "all entries are padded for a longer key",
            "T",
            [
                &["A: 1"],
                &["A:   1", "Bbb: 3"],
                &["A: 1", "Longer: 2"],
                &["A:      1", "Bbb:    3", "Longer: 2"],
                &["A:      1", "Longer: 2", "Bbb:    3"],
            ],
        ),
    ];
    for (name, ty, [b, o, t, want, swapped]) in cases {
        clean(
            name,
            [&inline(ty, b), &lit(ty, o), &inline(ty, t)],
            &lit(ty, want),
            &lit(ty, swapped),
        );
    }
    clean(
        "grouped",
        [
            "var (\n\tx = T{A: 1}\n)\n",
            "var (\n\tx = T{\n\t\tA: 1,\n\t\tB: 2,\n\t}\n)\n",
            "var (\n\tx = T{A: 1, C: 3}\n)\n",
        ],
        "var (\n\tx = T{\n\t\tA: 1,\n\t\tB: 2,\n\t\tC: 3,\n\t}\n)\n",
        "var (\n\tx = T{\n\t\tA: 1,\n\t\tC: 3,\n\t\tB: 2,\n\t}\n)\n",
    );
}

#[test]
fn a_spread_literal_keeps_its_blank_lines() {
    let want = "var x = T{\n\tA: 1,\n\n\tB: 2,\n\tC: 3,\n}\n";
    clean(
        "blank line",
        [
            "var x = T{A: 1, B: 2}\n",
            "var x = T{\n\tA: 1,\n\n\tB: 2,\n}\n",
            "var x = T{A: 1, B: 2, C: 3}\n",
        ],
        want,
        want,
    );
}

#[test]
fn several_entries_on_one_line_are_left_alone() {
    clean(
        "mixed layout",
        [
            "var x = T{A: 1}\n",
            "var x = T{\n\tA: 1, B: 2,\n}\n",
            "var x = T{A: 1, C: 3}\n",
        ],
        "var x = T{\n\tA: 1, B: 2, C: 3,\n}\n",
        "var x = T{\n\tA: 1, C: 3, B: 2,\n}\n",
    );
}

/// Only the whitespace between entries changes, never a raw string's lines.
#[test]
fn a_raw_string_added_inline_keeps_its_text() {
    clean(
        "raw string",
        [
            "var x = T{A: 1}\n",
            "var x = T{\n\tA: 1,\n\tB: 2,\n}\n",
            "var x = T{A: 1, C: `p\nq`}\n",
        ],
        "var x = T{\n\tA: 1,\n\tB: 2,\n\tC: `p\nq`,\n}\n",
        "var x = T{\n\tA: 1,\n\tC: `p\nq`,\n\tB: 2,\n}\n",
    );
}

#[test]
fn spreading_an_inline_literal_hides_no_conflict() {
    type Entries = &'static [&'static str];
    // Name, type of the base and inline side, type of the multi-line side.
    let cases: &[(&str, [&str; 2], [Entries; 3])] = &[
        (
            "one key added with two values",
            ["T", "T"],
            [&["A: 1"], &["A: 1", "B: 2"], &["A: 1", "B: 3"]],
        ),
        (
            "one entry edited two ways",
            ["T", "T"],
            [&["A: 1"], &["A: 2"], &["A: 3"]],
        ),
        (
            "the multi-line side deletes",
            ["T", "T"],
            [&["A: 1", "B: 2"], &["A: 1"], &["A: 1", "B: 2", "C: 3"]],
        ),
        (
            "the inline side deletes",
            ["T", "T"],
            [&["A: 1", "B: 2"], &["A: 1", "B: 2", "C: 3"], &["A: 1"]],
        ),
        (
            "names that may be equal",
            ["map[Kind]int", "map[Kind]int"],
            [&["A: 1"], &["A: 1", "B: 2"], &["A: 1", "C: 3"]],
        ),
        (
            "the type changes",
            ["T", "U"],
            [&["A: 1"], &["A: 1", "B: 2"], &["A: 1", "C: 3"]],
        ),
    ];
    for (name, [ty, multi_ty], [b, o, t]) in cases {
        let (b, o, t) = (inline(ty, b), lit(multi_ty, o), inline(ty, t));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let m = merge(&b, o, t);
            assert!(m.conflicts() > 0, "{name}: {}", m.text());
        }
    }
}
