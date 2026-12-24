//! A JSX attribute both sides add to one element on different lines: git
//! merges it clean and only the last value is used (bead yonk-pdark).
//! Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};
use yonk_core::{parse::parse_entities, Language};

const BOTH: &[Language] = &[Language::Tsx, Language::JavaScript];

/// `text` has `@1` and `@2`, each alone on a line. Ours puts `ours` in the
/// place of `@1` and theirs puts `theirs` in the place of `@2`; a mark not
/// replaced goes away with its line.
struct Case {
    name: &'static str,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

/// The bead's own case.
const BEAD: Case = Case {
    name: "self-closing element",
    text: "const x = (\n  <A\n    a={1}\n@1\n    b={2}\n    c={3}\n@2\n    d={4}\n  />\n);\n",
    ours: "    z={8}",
    theirs: "    z={9}",
};

const MESSAGE: &str = "the merged file has the attribute `z` 2 times on one `<A>` (lines 4 and 7); only the last value is used";

fn fill(text: &str, one: &str, two: &str) -> String {
    let line = |s: &str| match s {
        "" => String::new(),
        s => format!("{s}\n"),
    };
    text.replace("@1\n", &line(one)).replace("@2\n", &line(two))
}

/// `[base, ours, theirs, merged]`, merged as git does it, in both side orders.
fn versions(lang: Language, case: &Case) -> [[String; 4]; 2] {
    let base = fill(case.text, "", "");
    let ours = fill(case.text, case.ours, "");
    let theirs = fill(case.text, "", case.theirs);
    [(&ours, &theirs), (&theirs, &ours)].map(|(o, t)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(lang, text);
            assert!(parsed.is_ok(), "{} {lang:?}: {parsed:?}\n{text}", case.name);
        }
        for input in &all[..3] {
            assert_ne!(input, &all[3], "{}: nothing to merge", case.name);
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

fn assert_symbols(langs: &[Language], case: &Case, want: &[&str]) {
    for &lang in langs {
        for [base, ours, theirs, merged] in versions(lang, case) {
            let found = duplicates(check(lang, &base, &ours, &theirs, &merged));
            let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
            assert_eq!(got, want, "{} {lang:?}: {found:?}\n{merged}", case.name);
        }
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    for &lang in BOTH {
        for [base, ours, theirs, merged] in versions(lang, &BEAD) {
            // The only finding of any kind, next to the advice to review `x`
            // that any entity both sides edited gets.
            let mut found = check(lang, &base, &ours, &theirs, &merged);
            found.retain(|f| f.kind != FindingKind::BothEdited);
            assert_eq!(found.len(), 1, "{lang:?}: {found:?}\n{merged}");
            assert_eq!(found[0].kind, FindingKind::DuplicateDefinition);
            assert_eq!(found[0].symbol, "z");
            assert_eq!(found[0].side, None);
            assert_eq!(found[0].message, MESSAGE);
        }
    }
}

#[test]
fn attribute_forms() {
    let cases = [
        (
            "z",
            Case {
                name: "opening element with children",
                text: "const x = (\n  <A\n    a={1}\n@1\n    b={2}\n    c={3}\n@2\n    d={4}\n  >\n    text\n  </A>\n);\n",
                ..BEAD
            },
        ),
        (
            "data-x",
            Case {
                name: "name with a dash",
                ours: "    data-x={8}",
                theirs: "    data-x={9}",
                ..BEAD
            },
        ),
        (
            "xlink:href",
            Case {
                name: "namespaced name",
                ours: "    xlink:href=\"p\"",
                theirs: "    xlink:href=\"q\"",
                ..BEAD
            },
        ),
        (
            "z",
            Case {
                name: "member element",
                text: "const x = (\n  <a.B\n    a={1}\n@1\n    b={2}\n    c={3}\n@2\n    d={4}\n  />\n);\n",
                ..BEAD
            },
        ),
        (
            "z",
            Case {
                name: "string values",
                ours: "    z=\"p\"",
                theirs: "    z=\"q\"",
                ..BEAD
            },
        ),
        (
            "z",
            Case {
                name: "bare name and a value",
                ours: "    z",
                theirs: "    z={false}",
                ..BEAD
            },
        ),
        (
            "z",
            Case {
                name: "comments around the value",
                ours: "    z /* one */ = {8} // two",
                ..BEAD
            },
        ),
        (
            "z",
            Case {
                name: "spread between the two",
                text: "const x = (\n  <A\n    a={1}\n@1\n    {...props}\n    c={3}\n@2\n    d={4}\n  />\n);\n",
                ..BEAD
            },
        ),
        (
            "z",
            Case {
                name: "nested element",
                text: "const x = (\n  <P k={1}>\n    <A\n      a={1}\n@1\n      b={2}\n      c={3}\n@2\n      d={4}\n    />\n  </P>\n);\n",
                ..BEAD
            },
        ),
    ];
    for (symbol, case) in &cases {
        assert_symbols(BOTH, case, &[symbol]);
    }
    let generic = Case {
        name: "type arguments",
        text:
            "const x = (\n  <A<T>\n    a={1}\n@1\n    b={2}\n    c={3}\n@2\n    d={4}\n  />\n);\n",
        ..BEAD
    };
    assert_symbols(&[Language::Tsx], &generic, &["z"]);
}

/// TypeScript rejects the repeat even so; in plain JSX nothing is lost.
#[test]
fn equal_values() {
    let cases = [
        Case {
            name: "same expression",
            theirs: "    z={8}",
            ..BEAD
        },
        Case {
            name: "string and string expression",
            ours: "    z=\"a\"",
            theirs: "    z={'a'}",
            ..BEAD
        },
        Case {
            name: "bare name and true",
            ours: "    z",
            theirs: "    z={true}",
            ..BEAD
        },
    ];
    for case in &cases {
        assert_symbols(&[Language::Tsx], case, &["z"]);
        assert_symbols(&[Language::JavaScript], case, &[]);
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two sibling elements",
            text: "const x = (\n  <P>\n    <A\n      a={1}\n@1\n      b={2}\n    />\n    <A\n      c={3}\n@2\n      d={4}\n    />\n  </P>\n);\n",
            ..BEAD
        },
        Case {
            name: "outer and nested element",
            text: "const x = (\n  <A\n    a={1}\n@1\n    b={2}\n  >\n    <B\n      c={3}\n@2\n      d={4}\n    />\n  </A>\n);\n",
            ..BEAD
        },
        Case {
            name: "element inside an attribute value",
            text: "const x = (\n  <A\n    a={1}\n@1\n    b={2}\n    c={3}\n@2\n    d={4}\n  />\n);\n",
            theirs: "    icon={<B z={9} />}",
            ..BEAD
        },
        Case {
            name: "spread beside the attribute",
            ours: "    {...props}",
            ..BEAD
        },
        Case {
            name: "spread object with that key",
            ours: "    {...{ z: 1 }}",
            ..BEAD
        },
        Case {
            name: "names that differ in case",
            ours: "    Z={8}",
            ..BEAD
        },
        Case {
            name: "names that differ in namespace",
            ours: "    a:z=\"p\"",
            theirs: "    b:z=\"q\"",
            ..BEAD
        },
    ];
    for case in &cases {
        assert_symbols(BOTH, case, &[]);
    }
}

#[test]
fn a_duplicate_the_merge_did_not_cause_is_not_reported() {
    let cases = [
        Case {
            name: "repeated in base",
            text:
                "const x = (\n  <A\n    z={1}\n@1\n    b={2}\n    z={3}\n@2\n    d={4}\n  />\n);\n",
            ours: "    x={8}",
            theirs: "    y={9}",
        },
        Case {
            name: "repeated by one side",
            ours: "    z={7}\n    z={8}",
            theirs: "    y={9}",
            ..BEAD
        },
    ];
    for case in &cases {
        assert_symbols(BOTH, case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for &lang in BOTH {
        for [base, ours, theirs, merged] in versions(lang, &BEAD) {
            let broken = format!("{merged}\nfunction (((\n");
            assert!(parse_entities(lang, &broken).is_err());
            let found = duplicates(check(lang, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{lang:?}: {found:?}");
        }
    }
}

#[test]
fn check_merge_names_the_file() {
    for (path, lang) in [("x.tsx", Language::Tsx), ("x.jsx", Language::JavaScript)] {
        for [base, ours, theirs, merged] in versions(lang, &BEAD) {
            let found = duplicates(check_merge(&[FileVersions {
                path,
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }]));
            assert_eq!(found.len(), 1, "{path}: {found:?}");
            assert_eq!(found[0].path.as_deref(), Some(path));
        }
    }
}

/// Git's merge is only reported; `yonk merge` conflicts instead of making the
/// same mistake (bead yonk-6eepw).
#[test]
fn yonk_merge_conflicts() {
    for (path, lang) in [("x.tsx", Language::Tsx), ("x.jsx", Language::JavaScript)] {
        for [base, ours, theirs, _] in versions(lang, &BEAD) {
            let opts = MergeOptions::default();
            let out = merge_files(Path::new(path), &base, &ours, &theirs, &opts).unwrap();
            let MergeOutcome::Conflict { merged, .. } = out else {
                panic!("{path} merges clean:\n{}", out.text());
            };
            for value in ["z={8}", "z={9}"] {
                assert!(merged.contains(value), "{path} lost {value}:\n{merged}");
            }
        }
    }
}
