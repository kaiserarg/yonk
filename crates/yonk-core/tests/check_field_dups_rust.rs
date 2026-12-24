//! A field both sides add to one Rust struct literal on different lines: git
//! merges it clean and Rust rejects it, E0062 (bead yonk-1lp83.42).
//! Every case runs in both side orders.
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

const FIELD: Case = Case {
    name: "the bead's case",
    text: "fn f() -> T {
    T {
{1}
        b: 1,
        c: 2,
        d: 3,
        e: 4,
{2}
    }
}
",
    ours: "        n: \"n1\",",
    theirs: "        n: \"n9\",",
};

fn rust() -> Language {
    Language::from_name("rust").expect("Rust is supported")
}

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
        let both = fill(case.text, case.ours, case.theirs);
        assert_eq!(merged.text, both, "{}", case.name);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(rust(), text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", case.name);
        }
        all
    })
}

/// Every finding, of any kind but the review hint that both sides edited `f`.
fn breaks(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind != FindingKind::BothEdited)
        .collect()
}

fn assert_symbols(case: &Case, want: &[&str]) {
    for [base, ours, theirs, merged] in versions(case) {
        let found = breaks(check(rust(), &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
        for f in &found {
            assert_eq!(f.kind, FindingKind::DuplicateDefinition, "{}", case.name);
        }
    }
}

#[test]
fn the_field_and_its_lines_are_named() {
    let variant = Case {
        name: "enum variant",
        text: "fn f() -> E {\n    E::V {\n{1}\n        b: 1,\n        c: 2,\n{2}\n    }\n}\n",
        ..FIELD
    };
    for (case, ty, second) in [(FIELD, "T", 8), (variant, "E::V", 6)] {
        for [base, ours, theirs, merged] in versions(&case) {
            let found = breaks(check_merge(&[FileVersions {
                path: "a.rs",
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }]));
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].kind, FindingKind::DuplicateDefinition);
            assert_eq!(found[0].path.as_deref(), Some("a.rs"));
            assert_eq!(found[0].symbol, "n");
            assert_eq!(found[0].side, None);
            assert_eq!(
                found[0].message,
                format!(
                    "the merged file sets the field `n` twice in one `{ty}` literal, on lines 3 and {second}, which does not compile (E0062)"
                )
            );
        }
    }
}

#[test]
fn a_field_both_sides_add_is_reported_once() {
    let cases = [
        (
            Case {
                name: "equal values",
                theirs: FIELD.ours,
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "enum variant, equal values",
                text: "fn f() -> E {\n    E::V {\n{1}\n        b: 1,\n        c: 2,\n{2}\n    }\n}\n",
                theirs: FIELD.ours,
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "shorthand",
                ours: "        n,",
                theirs: "        n: 1,",
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "raw identifier",
                ours: "        r#n: 1,",
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "Self",
                text: "impl T {\n    fn f() -> Self {\n        g(U::<u8> { n: 1 });\n        Self {\n{1}\n            b: 1,\n            c: 2,\n{2}\n        }\n    }\n}\n",
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "turbofish",
                text: "fn f() {\n    T::<u8> {\n{1}\n        b: 1,\n        c: 2,\n{2}\n    };\n}\n",
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "tuple field",
                text: "fn f() -> T {\n    T {\n{1}\n        1: a,\n        2: b,\n{2}\n    }\n}\n",
                ours: "        0: y,",
                theirs: "        0: z,",
            },
            "0",
        ),
        (
            Case {
                name: "nested literal",
                text: "fn f() -> T {\n    T {\n        n: 1,\n        u: U {\n{1}\n            b: 1,\n            c: 2,\n{2}\n        },\n    }\n}\n",
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "beside ..base",
                text: "fn f() -> T {\n    T {\n{1}\n        b: 1,\n        c: 2,\n{2}\n        ..d\n    }\n}\n",
                ..FIELD
            },
            "n",
        ),
        (
            Case {
                name: "one of three literals",
                text: "fn f() {\n    g(T {\n        n: 1,\n        b: 1,\n    });\n    g(T {\n{1}\n        b: 2,\n        c: 2,\n{2}\n    });\n    g(T {\n        n: 3,\n        b: 3,\n    });\n}\n",
                ..FIELD
            },
            "n",
        ),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two literals",
            text: "fn f() {\n    g(T {\n        b: 1,\n{1}\n        c: 2,\n    });\n    g(T {\n        b: 3,\n{2}\n        c: 4,\n    });\n}\n",
            ..FIELD
        },
        Case {
            name: "outer and nested literal",
            text: "fn f() -> T {\n    T {\n        b: 1,\n{1}\n        c: 2,\n        u: U {\n            d: 3,\n{2}\n            e: 4,\n        },\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "..base",
            theirs: "        ..d",
            ..FIELD
        },
        Case {
            name: "..base that is a literal",
            theirs: "        ..T { n: 9, ..d }",
            ..FIELD
        },
        Case {
            name: "literal in a macro call",
            text: "fn f() {\n    m! {\n        T {\n{1}\n            b: 1,\n            c: 2,\n{2}\n        }\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "cfg",
            ours: "        #[cfg(unix)]\n        n: 1,",
            theirs: "        #[cfg(not(unix))]\n        n: 2,",
            ..FIELD
        },
        Case {
            name: "cfg on shorthand",
            ours: "        #[cfg(unix)]\n        n,",
            theirs: "        #[cfg(not(unix))]\n        n: 2,",
            ..FIELD
        },
        Case {
            name: "different fields",
            theirs: "        m: 1,",
            ..FIELD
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
            name: "repeated in base",
            text: "fn f() -> T {\n    T {\n        n: 1,\n{1}\n        b: 1,\n        n: 2,\n{2}\n        c: 3,\n    }\n}\n",
            ours: "        x: 1,",
            theirs: "        y: 1,",
        },
        Case {
            name: "repeated by one side",
            ours: "        n: 1,\n        n: 2,",
            theirs: "        y: 1,",
            ..FIELD
        },
        Case {
            name: "repeated by one side, added by the other",
            ours: "        n: 1,\n        n: 2,",
            theirs: "        n: 9,",
            ..FIELD
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for [base, ours, theirs, merged] in versions(&FIELD) {
        let broken = format!("{merged}\nfn (((\n");
        assert!(parse_entities(rust(), &broken).is_err());
        let found = check(rust(), &base, &ours, &theirs, &broken);
        assert!(found.is_empty(), "{found:?}");
    }
}
