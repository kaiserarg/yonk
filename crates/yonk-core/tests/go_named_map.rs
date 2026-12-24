//! Go map entries whose different variable keys may hold one value (bead
//! yonk-ww9aa): one entry overrides the other at run time, silently.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

/// Entries both versions share, far enough apart for a clean line merge.
const SHARED: [&str; 4] = ["Z1: 1", "Z2: 2", "Z3: 3", "Z4: 4"];

/// Where the literal stands: the text before its braces, `$` being its type,
/// its closing brace's indent, and the text after that brace.
type Place = (&'static str, &'static str, &'static str);

const VAR: Place = ("var x = $", "", "\n");
/// The same literal behind `&` and in `var (...)` groups (bead yonk-41dpo).
const PLACES: [Place; 7] = [
    VAR,
    ("var x = &$", "", "\n"),
    ("var (\n\tx = $", "\t", "\n)\n"),
    ("var (\n\tx $ = $", "\t", "\n)\n"),
    ("var (\n\tx = &$", "\t", "\n)\n"),
    ("var (\n\tx *$ = &$", "\t", "\n)\n"),
    (
        "var (\n\tw = 1\n\n\t// x is documented.\n\tx = $",
        "\t",
        "\n\n\ty = 2\n)\n",
    ),
];

fn file((open, indent, close): Place, decls: &str, ty: &str, entries: &[&str]) -> String {
    let open = open.replace('$', ty);
    let body: String = entries
        .iter()
        .map(|e| format!("{indent}\t{e},\n"))
        .collect();
    let body = if body.is_empty() {
        body
    } else {
        format!("\n{body}{indent}")
    };
    format!("package p\n\n{decls}\n\n{open}{{{body}}}{close}")
}

fn merge([b, o, t]: [&str; 3]) -> MergeOutcome {
    merge_files(Path::new("x.go"), b, o, t, &MergeOptions::default()).expect("merge never errors")
}

/// The base and both sides, each adding one entry: ours' at the start and
/// theirs' at the end of `base`, or both at its end (`adjacent`).
fn versions(
    place: Place,
    decls: &str,
    ty: &str,
    base: &[&str],
    added: [&str; 2],
    adjacent: bool,
) -> [String; 3] {
    let [mut ours, mut theirs] = [base.to_vec(), base.to_vec()];
    ours.insert(if adjacent { base.len() } else { 1 }, added[0]);
    theirs.push(added[1]);
    [base, &ours, &theirs].map(|e| file(place, decls, ty, e))
}

/// Merge with each side as ours, and each entry on either side.
fn check(name: &str, v: impl Fn([&str; 2]) -> [String; 3], added: [&str; 2], conflict: bool) {
    let [x, y] = added;
    for added in [[x, y], [y, x]] {
        let [b, o, t] = v(added);
        for sides in [[&b, &o, &t], [&b, &t, &o]] {
            let m = merge(sides.map(String::as_str));
            assert_eq!(m.conflicts() > 0, conflict, "{name}: {}", m.text());
            for entry in added {
                assert!(m.text().contains(entry), "{name}: {}", m.text());
            }
        }
    }
}

/// Name, declarations, type, the two added entries.
type Case = (&'static str, &'static str, &'static str, [&'static str; 2]);
const AB: [&str; 2] = ["A: 5", "B: 6"];

#[test]
fn equal_keys_far_apart_conflict() {
    let cases: &[Case] = &[
        (
            "named map",
            "type M map[string]int\n\nvar A = \"x\"\n\nvar B = \"x\"",
            "M",
            AB,
        ),
        (
            "alias of a map",
            "type M = map[string]int\n\nvar A = \"x\"\n\nvar B = \"x\"",
            "M",
            AB,
        ),
        (
            "type named after a named map",
            "type M N\n\ntype N map[string]int\n\nvar A = 1\n\nvar B = 1",
            "M",
            AB,
        ),
        (
            "generic map",
            "type M[T any] map[string]T\n\nvar A = \"x\"\n\nvar B = \"x\"",
            "M[int]",
            AB,
        ),
        (
            "plain map",
            "var A = \"x\"\n\nvar B = \"x\"",
            "map[string]int",
            AB,
        ),
        (
            "one variable is the other",
            "type M map[string]int\n\nvar A = f()\n\nvar B = A",
            "M",
            AB,
        ),
        (
            "variable against a literal key",
            "type M map[string]int\n\nvar A = \"x\"",
            "M",
            ["A: 5", "\"x\": 6"],
        ),
        (
            "raw and quoted string",
            "type M map[string]int\n\nvar A = \"x\"\n\nvar B = `x`",
            "M",
            AB,
        ),
        (
            "two names in one declaration",
            "type M map[string]int\n\nvar A, B = \"x\", \"x\"",
            "M",
            AB,
        ),
        (
            "grouped declarations",
            "type (\n\tM map[string]int\n)\n\nvar (\n\tA = \"x\"\n\tB = \"x\"\n)",
            "M",
            AB,
        ),
        (
            "type declared in another file",
            "var A = \"x\"\n\nvar B = \"x\"",
            "M",
            AB,
        ),
    ];
    for (name, decls, ty, added) in cases {
        for place in PLACES {
            check(
                &format!("{name} in {}", place.0),
                |a| versions(place, decls, ty, &SHARED, a, false),
                *added,
                true,
            );
        }
    }
}

#[test]
fn keys_that_may_be_equal_keep_gits_conflict_when_adjacent() {
    let cases: &[Case] = &[
        (
            "equal values",
            "type M map[string]int\n\nvar A = \"x\"\n\nvar B = \"x\"",
            "M",
            AB,
        ),
        (
            "unknown values",
            "type M map[string]int\n\nvar A = f()\n\nvar B = g()",
            "M",
            AB,
        ),
        (
            "variables declared in another file",
            "type M map[string]int",
            "M",
            AB,
        ),
        (
            "type declared in another file",
            "var A = f()\n\nvar B = g()",
            "M",
            AB,
        ),
    ];
    for (name, decls, ty, added) in cases {
        for base in [&["Z: 1"][..], &[]] {
            for place in PLACES {
                check(
                    &format!("{name} in {}", place.0),
                    |a| versions(place, decls, ty, base, a, true),
                    *added,
                    true,
                );
            }
        }
    }
}

#[test]
fn keys_that_cannot_clash_far_apart_stay_clean() {
    let cases: &[Case] = &[
        (
            "different values",
            "type M map[string]int\n\nvar A = \"x\"\n\nvar B = \"y\"",
            "M",
            AB,
        ),
        (
            "sentinel errors",
            "type M map[error]int\n\nvar A = errors.New(\"x\")\n\nvar B = errors.New(\"x\")",
            "M",
            AB,
        ),
        (
            "iota constants",
            "type M map[int]int\n\nconst (\n\tA = iota\n\tB = iota\n\tC\n)",
            "M",
            AB,
        ),
        (
            "struct fields named like equal variables",
            "type S struct{ A, B, Z1, Z2, Z3, Z4 int }\n\nvar A = \"x\"\n\nvar B = \"x\"",
            "S",
            AB,
        ),
        (
            "unknown values, which git merges too",
            "type M map[string]int\n\nvar A = f()\n\nvar B = g()",
            "M",
            AB,
        ),
    ];
    for (name, decls, ty, added) in cases {
        for place in PLACES {
            check(
                &format!("{name} in {}", place.0),
                |a| versions(place, decls, ty, &SHARED, a, false),
                *added,
                false,
            );
        }
    }
}

#[test]
fn keys_that_cannot_clash_stay_clean_when_adjacent() {
    let cases: &[(Case, &str)] = &[
        (
            (
                "struct fields, nothing declared",
                "",
                "Options",
                ["Port: 1", "Host: h"],
            ),
            "Name: n",
        ),
        (
            (
                "string keys",
                "type M map[string]int",
                "M",
                ["\"a\": 5", "\"b\": 6"],
            ),
            "\"z\": 1",
        ),
        (
            (
                "different constants",
                "type M map[string]int\n\nconst A = \"x\"\n\nconst B = \"y\"",
                "M",
                AB,
            ),
            "Z: 1",
        ),
        (
            (
                "struct declared in the file",
                "type S struct{ A, B, Z int }\n\nvar A = \"x\"\n\nvar B = \"x\"",
                "S",
                AB,
            ),
            "Z: 1",
        ),
    ];
    for ((name, decls, ty, added), base) in cases {
        for place in PLACES {
            check(
                &format!("{name} in {}", place.0),
                |a| versions(place, decls, ty, &[base], a, true),
                *added,
                false,
            );
        }
    }
}

/// A side that already holds both keys made that choice itself.
#[test]
fn a_clash_one_side_wrote_itself_is_not_the_merges() {
    let decls = "type M map[string]int\n\nvar A = \"x\"\n\nvar B = \"x\"";
    let b = file(VAR, decls, "M", &SHARED);
    let o = file(
        VAR,
        decls,
        "M",
        &["Z1: 1", "A: 5", "B: 6", "Z2: 2", "Z3: 3", "Z4: 4"],
    );
    let t = file(
        VAR,
        decls,
        "M",
        &["Z1: 1", "A: 5", "B: 6", "Z2: 2", "Z3: 3", "Z4: 9"],
    );
    for sides in [[&b, &o, &t], [&b, &t, &o]] {
        let m = merge(sides.map(String::as_str));
        assert_eq!(m.conflicts(), 0, "{}", m.text());
        assert_eq!(m.text(), t);
    }
}

/// Another unit was added, so the merge goes entity by entity.
#[test]
fn equal_keys_conflict_beside_structural_changes() {
    let decls = "type M map[string]int\n\nvar A = \"x\"\n\nvar B = \"x\"";
    let [b, mut o, mut t] = versions(VAR, decls, "M", &SHARED, AB, false);
    o.push_str("\nfunc f() {}\n");
    for sides in [[&b, &o, &t], [&b, &t, &o]] {
        let m = merge(sides.map(String::as_str));
        assert!(m.conflicts() > 0, "{}", m.text());
    }
    t.push_str("\nfunc g() {}\n");
    assert!(merge([&b, &o, &t]).conflicts() > 0);
}

/// Declarations that refer to themselves, or don't pair up, terminate.
#[test]
fn odd_declarations_never_hang_or_panic() {
    for decls in [
        "type M map[string]int\n\nvar A = B\n\nvar B = A",
        "type M N\n\ntype N M\n\nvar A = 1\n\nvar B = 2",
        "type M map[string]int\n\nvar A, B = f()",
        "type M map[string]int\n\nvar A = A\n\nvar B string",
    ] {
        for (base, adjacent) in [(&SHARED[..], false), (&["Z: 1"], true), (&[], true)] {
            for place in PLACES {
                let v = versions(place, decls, "M", base, AB, adjacent);
                let [b, o, t] = v.each_ref().map(String::as_str);
                merge([b, o, t]);
                merge([b, t, o]);
            }
        }
    }
}
