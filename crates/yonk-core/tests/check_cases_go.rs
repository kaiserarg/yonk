//! A `case` both sides add to one Go `switch` on different lines: git merges
//! it clean and the result doesn't compile (bead yonk-jxaab). Every case runs
//! in both side orders.
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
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

const SWITCH: Case = Case {
    name: "int",
    text: "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 1:\n\t\treturn a\n{1}\n\tcase 2:\n\t\treturn b\n\tcase 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
    ours: "\tcase 9:\n\t\treturn y",
    theirs: "\tcase 9:\n\t\treturn z",
};

const TYPES: Case = Case {
    name: "type",
    text: "package p\n\nfunc f(x int) int {\n\tswitch v := x.(type) {\n\tcase int:\n\t\treturn a\n{1}\n\tcase string:\n\t\treturn b\n\tcase bool:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
    ours: "\tcase error:\n\t\treturn y",
    theirs: "\tcase error:\n\t\treturn z",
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

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-cases-go-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_case_both_sides_add_is_reported_once() {
    let cases = [
        (SWITCH, "9"),
        (
            Case {
                name: "inside a list",
                ours: "\tcase 7, 9:\n\t\treturn y",
                ..SWITCH
            },
            "9",
        ),
        (
            Case {
                name: "negative",
                ours: "\tcase -1:\n\t\treturn y",
                theirs: "\tcase -1:\n\t\treturn z",
                ..SWITCH
            },
            "-1",
        ),
        (
            Case {
                name: "float",
                ours: "\tcase 1.5:\n\t\treturn y",
                theirs: "\tcase 1.5:\n\t\treturn z",
                ..SWITCH
            },
            "1.5",
        ),
        (
            Case {
                name: "string",
                ours: "\tcase \"k\":\n\t\treturn y",
                theirs: "\tcase \"k\":\n\t\treturn z",
                ..SWITCH
            },
            "\"k\"",
        ),
        (
            Case {
                name: "raw string",
                ours: "\tcase `k`:\n\t\treturn y",
                theirs: "\tcase `k`:\n\t\treturn z",
                ..SWITCH
            },
            "`k`",
        ),
        (
            Case {
                name: "rune",
                ours: "\tcase 'k':\n\t\treturn y",
                theirs: "\tcase 'k':\n\t\treturn z",
                ..SWITCH
            },
            "'k'",
        ),
        (
            Case {
                name: "dotted name",
                ours: "\tcase pkg.Z:\n\t\treturn y",
                theirs: "\tcase pkg.Z:\n\t\treturn z",
                ..SWITCH
            },
            "pkg.Z",
        ),
        (
            Case {
                name: "plain name",
                ours: "\tcase Z:\n\t\treturn y",
                theirs: "\tcase Z:\n\t\treturn z",
                ..SWITCH
            },
            "Z",
        ),
        (
            Case {
                name: "initializer and tag",
                text: "package p\n\nfunc f(x int) int {\n\tswitch x := g(); x {\n\tcase 1:\n\t\treturn a\n{1}\n\tcase 2:\n\t\treturn b\n\tcase 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
                ..SWITCH
            },
            "9",
        ),
        (
            Case {
                name: "inner switch",
                text: "package p\n\nfunc f(x int) int {\n\tswitch y {\n\tcase 9:\n\t\tswitch x {\n\t\tcase 1:\n\t\t\treturn a\n{1}\n\t\tcase 2:\n\t\t\treturn b\n\t\tcase 3:\n\t\t\treturn c\n{2}\n\t\tdefault:\n\t\t\treturn d\n\t\t}\n\t}\n}\n",
                ours: "\t\tcase 9:\n\t\t\treturn y",
                theirs: "\t\tcase 9:\n\t\t\treturn z",
            },
            "9",
        ),
        (TYPES, "error"),
        (
            Case {
                name: "pointer type",
                ours: "\tcase *T:\n\t\treturn y",
                theirs: "\tcase *T:\n\t\treturn z",
                ..TYPES
            },
            "*T",
        ),
        (
            Case {
                name: "nil type",
                ours: "\tcase nil:\n\t\treturn y",
                theirs: "\tcase nil:\n\t\treturn z",
                ..TYPES
            },
            "nil",
        ),
        (
            Case {
                name: "type inside a list",
                ours: "\tcase float64, error:\n\t\treturn y",
                ..TYPES
            },
            "error",
        ),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn check_merge_on_gits_text_names_the_file() {
    for [base, ours, theirs, merged] in versions(&SWITCH) {
        assert_eq!(git_merge(&base, &ours, &theirs), merged);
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
            "the merged file has the case `9` 2 times in one switch, which doesn't compile"
        );
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two switches",
            text: "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 1:\n\t\treturn a\n{1}\n\tcase 2:\n\t\treturn b\n\t}\n\tswitch y {\n\tcase 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ..SWITCH
        },
        Case {
            name: "outer and nested switch",
            text: "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 1:\n\t\treturn a\n{1}\n\tcase 2:\n\t\tswitch y {\n\t\tcase 3:\n\t\t\treturn c\n{2}\n\t\tdefault:\n\t\t\treturn d\n\t\t}\n\t}\n}\n",
            theirs: "\t\tcase 9:\n\t\t\treturn z",
            ..SWITCH
        },
        Case {
            name: "tagless",
            text: "package p\n\nfunc f(x int) int {\n\tswitch {\n\tcase x > 1:\n\t\treturn a\n{1}\n\tcase x > 2:\n\t\treturn b\n\tcase x > 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase x > 9:\n\t\treturn y",
            theirs: "\tcase x > 9:\n\t\treturn z",
        },
        Case {
            name: "tagless, plain name",
            text: "package p\n\nfunc f(x int) int {\n\tswitch {\n\tcase x > 1:\n\t\treturn a\n{1}\n\tcase x > 2:\n\t\treturn b\n\tcase x > 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase ok:\n\t\treturn y",
            theirs: "\tcase ok:\n\t\treturn z",
        },
        Case {
            name: "tagless with an initializer",
            text: "package p\n\nfunc f(x int) int {\n\tswitch x := g(); {\n\tcase x > 1:\n\t\treturn a\n{1}\n\tcase x > 2:\n\t\treturn b\n\tcase x > 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase ok:\n\t\treturn y",
            theirs: "\tcase ok:\n\t\treturn z",
        },
        Case {
            name: "switch true",
            text: "package p\n\nfunc f(x int) int {\n\tswitch true {\n\tcase x > 1:\n\t\treturn a\n{1}\n\tcase x > 2:\n\t\treturn b\n\tcase x > 3:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase ok:\n\t\treturn y",
            theirs: "\tcase ok:\n\t\treturn z",
        },
        Case {
            name: "select",
            text: "package p\n\nfunc f(x int) int {\n\tselect {\n\tcase <-a:\n\t\treturn a\n{1}\n\tcase <-b:\n\t\treturn b\n\tcase <-d:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase <-c:\n\t\treturn y",
            theirs: "\tcase <-c:\n\t\treturn z",
        },
        Case {
            name: "calls",
            ours: "\tcase g():\n\t\treturn y",
            theirs: "\tcase g():\n\t\treturn z",
            ..SWITCH
        },
        Case {
            name: "field of a call",
            ours: "\tcase g().z:\n\t\treturn y",
            theirs: "\tcase g().z:\n\t\treturn z",
            ..SWITCH
        },
        Case {
            name: "true",
            ours: "\tcase true:\n\t\treturn y",
            theirs: "\tcase true:\n\t\treturn z",
            ..SWITCH
        },
        Case {
            name: "different cases",
            theirs: "\tcase 8:\n\t\treturn z",
            ..SWITCH
        },
        Case {
            name: "different types",
            theirs: "\tcase *T:\n\t\treturn z",
            ..TYPES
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
            name: "case repeated in base",
            text: "package p\n\nfunc f(x int) int {\n\tswitch x {\n\tcase 9:\n\t\treturn a\n{1}\n\tcase 2:\n\t\treturn b\n\tcase 9:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase 7:\n\t\treturn y",
            theirs: "\tcase 8:\n\t\treturn z",
        },
        Case {
            name: "type repeated in base",
            text: "package p\n\nfunc f(x int) int {\n\tswitch v := x.(type) {\n\tcase error:\n\t\treturn a\n{1}\n\tcase string:\n\t\treturn b\n\tcase error:\n\t\treturn c\n{2}\n\tdefault:\n\t\treturn d\n\t}\n}\n",
            ours: "\tcase *T:\n\t\treturn y",
            theirs: "\tcase *U:\n\t\treturn z",
        },
        Case {
            name: "case repeated by one side",
            ours: "\tcase 9:\n\t\treturn y\n\tcase 9:\n\t\treturn y",
            theirs: "\tcase 8:\n\t\treturn z",
            ..SWITCH
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [SWITCH, TYPES] {
        for [base, ours, theirs, merged] in versions(&case) {
            let broken = format!("{merged}\nfunc (((\n");
            assert!(parse_entities(Language::Go, &broken).is_err());
            let found = duplicates(check(Language::Go, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{}: {found:?}", case.name);
        }
    }
}
