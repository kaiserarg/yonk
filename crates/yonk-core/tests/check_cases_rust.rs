//! A Rust `match` arm both sides add on different lines with different
//! bodies: git merges it clean and one arm never runs (bead yonk-hio90).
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

const ARM: Case = Case {
    name: "the bead's case",
    text: "fn f(x: u8) -> u8 {
    match x {
        1 => a,
{1}
        2 => b,
        3 => c,
{2}
        _ => d,
    }
}
",
    ours: "        9 => y,",
    theirs: "        9 => z,",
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
fn the_arm_that_never_runs_is_named() {
    for ([base, ours, theirs, merged], dead) in versions(&ARM).into_iter().zip(["theirs", "ours"]) {
        let found = breaks(check_merge(&[FileVersions {
            path: "x.rs",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::DuplicateDefinition);
        assert_eq!(found[0].path.as_deref(), Some("x.rs"));
        assert_eq!(found[0].symbol, "9");
        assert_eq!(
            found[0].message,
            format!(
                "the merged file has the arm `9` twice in one `match`; {dead}' arm comes second, so it never runs"
            )
        );
    }
}

#[test]
fn an_arm_both_sides_add_is_reported_once() {
    let cases = [
        (ARM, "9"),
        (
            Case {
                name: "enum variant",
                ours: "        E::A => y,",
                theirs: "        E::A => z,",
                ..ARM
            },
            "E::A",
        ),
        (
            Case {
                name: "comment in the second pattern",
                ours: "        Some(9) => y,",
                theirs: "        Some(/* nine */ 9) => z,",
                ..ARM
            },
            "Some(9)",
        ),
        (
            Case {
                name: "string",
                ours: "        \"a b\" => y,",
                theirs: "        \"a b\" => z,",
                ..ARM
            },
            "\"a b\"",
        ),
        (
            Case {
                name: "or-pattern over two lines",
                ours: "        8 | 9 => y,",
                theirs: "        8\n        | 9 => z,",
                ..ARM
            },
            "8 | 9",
        ),
        (
            Case {
                name: "block bodies",
                ours: "        9 => {\n            y()\n        }",
                theirs: "        9 => {\n            z()\n        }",
                ..ARM
            },
            "9",
        ),
        (
            Case {
                name: "last arm without a comma",
                text: "fn f(x: u8) -> u8 {\n    match x {\n        1 => a,\n{1}\n        2 => b,\n        3 => c,\n{2}\n    }\n}\n",
                theirs: "        9 => z",
                ..ARM
            },
            "9",
        ),
        (
            Case {
                name: "inner match",
                text: "fn f(x: u8) -> u8 {\n    match x {\n        9 => match y {\n            1 => a,\n{1}\n            2 => b,\n            3 => c,\n{2}\n            _ => d,\n        },\n        _ => e,\n    }\n}\n",
                ..ARM
            },
            "9",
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
            name: "two matches",
            text: "fn f(x: u8) -> u8 {\n    match x {\n        1 => a,\n{1}\n        _ => b,\n    }\n    match x {\n        3 => c,\n{2}\n        _ => d,\n    }\n}\n",
            ..ARM
        },
        Case {
            name: "outer and inner match",
            text: "fn f(x: u8) -> u8 {\n    match x {\n        1 => a,\n{1}\n        2 => match y {\n            3 => c,\n{2}\n            _ => d,\n        },\n        _ => e,\n    }\n}\n",
            ..ARM
        },
        Case {
            name: "different guards",
            ours: "        9 if p => y,",
            theirs: "        9 if q => z,",
            ..ARM
        },
        Case {
            name: "one guard",
            ours: "        9 if p => y,",
            ..ARM
        },
        Case {
            name: "cfg",
            ours: "        #[cfg(unix)]\n        9 => y,",
            theirs: "        #[cfg(not(unix))]\n        9 => z,",
            ..ARM
        },
        Case {
            name: "equal bodies",
            theirs: "        9 => /* same */ y,",
            ..ARM
        },
        Case {
            name: "strings that differ in space",
            ours: "        \"a b\" => y,",
            theirs: "        \"a  b\" => z,",
            ..ARM
        },
        Case {
            name: "part of an or-pattern",
            theirs: "        8 | 9 => z,",
            ..ARM
        },
        Case {
            name: "macro_rules! arms",
            text: "macro_rules! m {\n    (1) => { a };\n{1}\n    (2) => { b };\n    (3) => { c };\n{2}\n    (4) => { d };\n}\n\nfn f(x: u8) -> u8 {\n    match x { _ => 0 }\n}\n",
            ours: "    (9) => { y };",
            theirs: "    (9) => { z };",
        },
        Case {
            name: "match in a macro call",
            text: "fn f(x: u8) {\n    m! {\n        match x {\n            1 => a,\n{1}\n            2 => b,\n            3 => c,\n{2}\n            _ => d,\n        }\n    }\n}\n",
            ..ARM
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
            text: "fn f(x: u8) -> u8 {\n    match x {\n        9 => a,\n{1}\n        2 => b,\n        9 => c,\n{2}\n        _ => d,\n    }\n}\n",
            ours: "        7 => y,",
            theirs: "        8 => z,",
        },
        Case {
            name: "repeated by one side",
            ours: "        9 => y,\n        9 => z,",
            theirs: "        8 => z,",
            ..ARM
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for [base, ours, theirs, merged] in versions(&ARM) {
        let broken = format!("{merged}\nfn (((\n");
        assert!(parse_entities(rust(), &broken).is_err());
        let found = check(rust(), &base, &ours, &theirs, &broken);
        assert!(found.is_empty(), "{found:?}");
    }
}
