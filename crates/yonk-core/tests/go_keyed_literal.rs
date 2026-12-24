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
