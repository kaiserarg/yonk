//! A Go map key, struct field or import name both sides add on different
//! lines: git merges it clean and the result doesn't compile (bead
//! yonk-1wc7u). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
struct Case {
    name: &'static str,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

const MAP: Case = Case {
    name: "map key",
    text: "package p\n\nvar K = map[string]int{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n\t\"c\": 3,\n{2}\n\t\"d\": 4,\n}\n",
    ours: "\t\"z\": 8,",
    theirs: "\t\"z\": 9,",
};

const STRUCT: Case = Case {
    name: "struct field",
    text: "package p\n\ntype K struct {\n\tA int\n{1}\n\tB int\n\tC int\n{2}\n\tD int\n}\n",
    ours: "\tZ int",
    theirs: "\tZ string",
};

const IMPORT: Case = Case {
    name: "import",
    text: "package p\n\nimport (\n\t\"a\"\n{1}\n\t\"b\"\n\t\"c\"\n{2}\n\t\"d\"\n)\n",
    ours: "\tz \"y1\"",
    theirs: "\tz \"y2\"",
};

fn fill(text: &str, one: &str, two: &str) -> String {
    let line = |s: &str| match s {
        "" => String::new(),
        s => format!("{s}\n"),
    };
    text.replace("{1}\n", &line(one))
        .replace("{2}\n", &line(two))
}

/// `[base, ours, theirs, merged]`, merged as git does it, in both side orders.
fn versions(case: &Case) -> [[String; 4]; 2] {
    let base = fill(case.text, "", "");
    let ours = fill(case.text, case.ours, "");
    let theirs = fill(case.text, "", case.theirs);
    [(&ours, &theirs), (&theirs, &ours)].map(|(o, t)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(Language::Go, text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", case.name);
        }
        all
    })
}

fn duplicates(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::DuplicateDefinition)
        .collect()
}

fn assert_symbols(case: &Case, want: &[&str]) {
    for [base, ours, theirs, merged] in versions(case) {
        let found = duplicates(check(Language::Go, &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
    }
}

#[test]
fn a_name_both_sides_add_is_reported_once() {
    let cases = [
        (MAP, "\"z\""),
        (STRUCT, "Z"),
        (IMPORT, "z"),
        (
            Case {
                name: "named map type, rune keys",
                text: "package p\n\ntype M map[rune]int\n\nvar K = M{\n\t'a': 1,\n{1}\n\t'b': 2,\n\t'c': 3,\n{2}\n\t'd': 4,\n}\n",
                ours: "\t'z': 8,",
                theirs: "\t'z': 9,",
            },
            "'z'",
        ),
        (
            Case {
                name: "inner map without a type",
                text: "package p\n\nvar K = map[string]map[int]int{\n\t\"m\": {\n\t\t1: 1,\n{1}\n\t\t2: 2,\n\t\t3: 3,\n{2}\n\t\t4: 4,\n\t},\n}\n",
                ours: "\t\t7: 8,",
                theirs: "\t\t7: 9,",
            },
            "7",
        ),
        (
            Case {
                name: "map in a slice",
                text: "package p\n\nvar K = []map[string]int{{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n\t\"c\": 3,\n{2}\n\t\"d\": 4,\n}}\n",
                ..MAP
            },
            "\"z\"",
        ),
        (
            Case {
                name: "embedded field and named field",
                ours: "\t*pkg.Z",
                ..STRUCT
            },
            "Z",
        ),
        (
            Case {
                name: "two names in one field declaration",
                ours: "\tY, Z int",
                ..STRUCT
            },
            "Z",
        ),
        (
            Case {
                name: "two import blocks",
                text: "package p\n\nimport (\n\t\"a\"\n{1}\n\t\"b\"\n)\n\nimport (\n\t\"c\"\n{2}\n\t\"d\"\n)\n",
                ..IMPORT
            },
            "z",
        ),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn check_merge_names_the_file() {
    for [base, ours, theirs, merged] in versions(&MAP) {
        let found = duplicates(check_merge(&[FileVersions {
            path: "x.go",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.go"));
        assert_eq!(
            found[0].message,
            "the merged file has the map key `\"z\"` 2 times in one literal, which doesn't compile"
        );
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two literals",
            text: "package p\n\nvar K = map[string]int{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n}\n\nvar L = map[string]int{\n\t\"c\": 3,\n{2}\n\t\"d\": 4,\n}\n",
            ..MAP
        },
        Case {
            name: "outer and inner map",
            text: "package p\n\nvar K = map[string]any{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n\t\"m\": map[string]int{\n\t\t\"c\": 3,\n{2}\n\t\t\"d\": 4,\n\t},\n}\n",
            ..MAP
        },
        Case {
            name: "two inner maps without a type",
            text: "package p\n\nvar K = map[string]map[string]int{\n\t\"m\": {\n\t\t\"a\": 1,\n{1}\n\t\t\"b\": 2,\n\t},\n\t\"n\": {\n\t\t\"c\": 3,\n{2}\n\t\t\"d\": 4,\n\t},\n}\n",
            ..MAP
        },
        Case {
            name: "slice with equal values",
            text: "package p\n\nvar K = []string{\n\t\"a\",\n{1}\n\t\"b\",\n\t\"c\",\n{2}\n\t\"d\",\n}\n",
            ours: "\t\"z\",",
            theirs: "\t\"z\",",
        },
        Case {
            name: "equal values under different keys",
            theirs: "\t\"y\": 8,",
            ..MAP
        },
        Case {
            name: "keys that are names",
            ours: "\tz: 8,",
            theirs: "\tz: 9,",
            ..MAP
        },
        Case {
            name: "two structs",
            text: "package p\n\ntype K struct {\n\tA int\n{1}\n\tB int\n}\n\ntype L struct {\n\tC int\n{2}\n\tD int\n}\n",
            ..STRUCT
        },
        Case {
            name: "blank fields",
            ours: "\t_ int",
            theirs: "\t_ string",
            ..STRUCT
        },
        Case {
            name: "blank imports",
            ours: "\t_ \"y1\"",
            theirs: "\t_ \"y2\"",
            ..IMPORT
        },
        Case {
            name: "dot imports",
            ours: "\t. \"y1\"",
            theirs: "\t. \"y2\"",
            ..IMPORT
        },
        Case {
            name: "different aliases",
            theirs: "\ty \"y2\"",
            ..IMPORT
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_duplicate_the_merge_did_not_cause_is_not_reported() {
    let cases = [
        Case {
            name: "key repeated in base",
            text: "package p\n\nvar K = map[string]int{\n\t\"z\": 1,\n{1}\n\t\"b\": 2,\n\t\"z\": 3,\n{2}\n\t\"d\": 4,\n}\n",
            ours: "\t\"x\": 8,",
            theirs: "\t\"y\": 9,",
        },
        Case {
            name: "field repeated in base",
            text: "package p\n\ntype K struct {\n\tZ int\n{1}\n\tB int\n\tZ int\n{2}\n\tD int\n}\n",
            ours: "\tX int",
            theirs: "\tY int",
        },
        Case {
            name: "import repeated in base",
            text: "package p\n\nimport (\n\tz \"a\"\n{1}\n\t\"b\"\n\tz \"c\"\n{2}\n\t\"d\"\n)\n",
            ours: "\tx \"y1\"",
            theirs: "\ty \"y2\"",
        },
        Case {
            name: "key repeated by one side",
            ours: "\t\"z\": 8,\n\t\"z\": 9,",
            theirs: "\t\"y\": 9,",
            ..MAP
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [MAP, STRUCT, IMPORT] {
        for [base, ours, theirs, merged] in versions(&case) {
            let broken = format!("{merged}\nfunc (((\n");
            assert!(parse_entities(Language::Go, &broken).is_err());
            let found = duplicates(check(Language::Go, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{}: {found:?}", case.name);
        }
    }
}
