//! A TypeScript enum member, or a `let`, `const` or `class` of one block,
//! both sides add on different lines: git merges it clean and the result
//! doesn't compile (bead yonk-wxhgh). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
struct Case {
    name: &'static str,
    lang: Language,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

const ENUM: Case = Case {
    name: "enum member",
    lang: Language::TypeScript,
    text: "export enum K {\n  A,\n{1}\n  B,\n  C,\n{2}\n  D,\n}\n",
    ours: "  Z = 8,",
    theirs: "  Z = 9,",
};

const VALUED: Case = Case {
    name: "enum whose members all have values",
    text: "export enum K {\n  A = 1,\n{1}\n  B = 2,\n  C = 3,\n{2}\n  D = 4,\n}\n",
    ..ENUM
};

const LOCAL: Case = Case {
    name: "local const",
    lang: Language::TypeScript,
    text: "function f() {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n",
    ours: "  const z = 8;",
    theirs: "  const z = 9;",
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
            let parsed = parse_entities(case.lang, text);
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
        let found = duplicates(check(case.lang, &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
    }
}

#[test]
fn an_enum_member_both_sides_add_is_reported_once() {
    let cases = [
        (ENUM, "K.Z"),
        (
            Case {
                name: "identifier and string",
                theirs: "  'Z' = 9,",
                ..ENUM
            },
            "K.Z",
        ),
        (
            Case {
                name: "no value on one side",
                theirs: "  Z,",
                ..ENUM
            },
            "K.Z",
        ),
        (
            Case {
                name: "const enum",
                text: "const enum K {\n  A,\n{1}\n  B,\n  C,\n{2}\n  D,\n}\n",
                ..ENUM
            },
            "K.Z",
        ),
        (
            Case {
                name: "enum in a function",
                text:
                    "function f() {\n  enum K {\n    A,\n{1}\n    B,\n    C,\n{2}\n    D,\n  }\n}\n",
                ..ENUM
            },
            "K.Z",
        ),
        // `duplicate_definitions` reports these two, under its own names.
        (VALUED, "K.Z"),
        (
            Case {
                name: "string names, all with values",
                ours: "  'Z' = 8,",
                theirs: "  'Z' = 9,",
                ..VALUED
            },
            "K.'Z'",
        ),
        (
            Case {
                name: "identifier and string, all with values",
                theirs: "  'Z' = 9,",
                ..VALUED
            },
            "K.Z",
        ),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn a_local_both_sides_add_is_reported_once() {
    let cases = [
        (LOCAL, "z"),
        (
            Case {
                name: "JavaScript",
                lang: Language::JavaScript,
                ..LOCAL
            },
            "z",
        ),
        (
            Case {
                name: "TSX",
                lang: Language::Tsx,
                ..LOCAL
            },
            "z",
        ),
        (
            Case {
                name: "let and const",
                ours: "  let z;",
                ..LOCAL
            },
            "z",
        ),
        (
            Case {
                name: "class twice",
                ours: "  class Z {}",
                theirs: "  abstract class Z {}",
                ..LOCAL
            },
            "Z",
        ),
        (
            Case {
                name: "destructured names",
                ours: "  const { a: { z = 1 }, ...r } = one();",
                theirs: "  const [, z] = two();",
                ..LOCAL
            },
            "z",
        ),
        (
            Case {
                name: "second declarator",
                ours: "  const y = 1, z = 2;",
                ..LOCAL
            },
            "z",
        ),
        (
            Case {
                name: "cases without braces",
                text: "function f(x) {\n  switch (x) {\n    case 1:\n      one();\n{1}\n      break;\n    default:\n      two();\n{2}\n      three();\n  }\n}\n",
                ..LOCAL
            },
            "z",
        ),
        (
            Case {
                name: "exported from a namespace",
                text: "namespace N {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n",
                ours: "  export const z = 8;",
                ..LOCAL
            },
            "z",
        ),
        // `duplicate_definitions` reports this one, under its own name.
        (
            Case {
                name: "class in a top-level block",
                text: "if (X) {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n",
                ours: "  class Z {\n    a() {}\n  }",
                theirs: "  class Z {\n    b() {}\n  }",
                ..LOCAL
            },
            "if (X)/Z",
        ),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn check_merge_names_the_file() {
    let cases = [
        (
            ENUM,
            "K.Z",
            "the merged file has the member `Z` 2 times in enum `K`, which doesn't compile",
        ),
        (
            LOCAL,
            "z",
            "the merged file declares `z` 2 times in one block, which is a syntax error",
        ),
    ];
    for (case, symbol, message) in &cases {
        for [base, ours, theirs, merged] in versions(case) {
            let found = duplicates(check_merge(&[FileVersions {
                path: "x.ts",
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }]));
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].path.as_deref(), Some("x.ts"));
            assert_eq!(found[0].symbol, *symbol);
            assert_eq!(found[0].message, *message);
        }
    }
}

/// A label is no local; the check of `case`s alone reports it.
#[test]
fn a_case_label_both_sides_add_is_reported_once() {
    let case = Case {
        name: "the same case label twice",
        text: "function f(x) {\n  switch (x) {\n    case A:\n      one();\n{1}\n      break;\n    case B:\n      two();\n{2}\n      three();\n  }\n}\n",
        ours: "    case Z:",
        theirs: "    case Z:",
        ..LOCAL
    };
    assert_symbols(&case, &["case Z"]);
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two enums",
            text: "enum K {\n  A,\n{1}\n  B,\n}\n\nenum L {\n  C,\n{2}\n  D,\n}\n",
            ..ENUM
        },
        Case {
            name: "different members",
            theirs: "  Y = 9,",
            ..ENUM
        },
        Case {
            name: "two functions",
            text: "function f() {\n  one();\n{1}\n  two();\n}\n\nfunction g() {\n  three();\n{2}\n  four();\n}\n",
            ..LOCAL
        },
        Case {
            name: "nested block",
            ours: "  let z = 8;",
            theirs: "  {\n    let z = 9;\n  }",
            ..LOCAL
        },
        Case {
            name: "cases with braces",
            text: "function f(x) {\n  switch (x) {\n    case 1: {\n      one();\n{1}\n      break;\n    }\n    default: {\n      two();\n{2}\n      three();\n    }\n  }\n}\n",
            ..LOCAL
        },
        Case {
            name: "a case label and a const",
            text: "function f(x) {\n  switch (x) {\n    case A:\n      one();\n{1}\n      break;\n    case B:\n      two();\n{2}\n      three();\n  }\n}\n",
            ours: "    case Z:",
            theirs: "      const Z = 9;",
            ..LOCAL
        },
        Case {
            name: "var twice",
            ours: "  var z = 8;",
            theirs: "  var z = 9;",
            ..LOCAL
        },
        Case {
            name: "function overloads",
            text: "function f() {\n  function g(a: string): void;\n{1}\n  function g(a: boolean): void;\n  function g(a: Date): void;\n{2}\n  function g(a: any): void {}\n}\n",
            ours: "  function g(a: number): void;",
            theirs: "  function g(a: bigint): void;",
            ..LOCAL
        },
        Case {
            name: "loop heads",
            ours: "  for (const z of one()) two(z);",
            theirs: "  for (const z of two()) one(z);",
            ..LOCAL
        },
        Case {
            name: "destructured keys and defaults",
            ours: "  const { z: a = q } = one();",
            theirs: "  const { z: b = q } = two();",
            ..LOCAL
        },
        Case {
            name: "different locals",
            theirs: "  const y = 9;",
            ..LOCAL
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
            name: "member repeated in base",
            text: "enum K {\n  Z,\n{1}\n  B,\n  Z,\n{2}\n  D,\n}\n",
            ours: "  X = 8,",
            theirs: "  Y = 9,",
            ..ENUM
        },
        Case {
            name: "member repeated by one side",
            ours: "  Z = 7,\n  Z = 8,",
            theirs: "  Y = 9,",
            ..ENUM
        },
        Case {
            name: "local repeated in base",
            text:
                "function f() {\n  const z = 1;\n{1}\n  two();\n  const z = 2;\n{2}\n  four();\n}\n",
            ours: "  const x = 8;",
            theirs: "  const y = 9;",
            ..LOCAL
        },
        Case {
            name: "local repeated by one side",
            ours: "  const z = 7;\n  const z = 8;",
            theirs: "  const y = 9;",
            ..LOCAL
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [ENUM, LOCAL] {
        for [base, ours, theirs, merged] in versions(&case) {
            let broken = format!("{merged}\nfunction (((\n");
            assert!(parse_entities(case.lang, &broken).is_err());
            let found = duplicates(check(case.lang, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{}: {found:?}", case.name);
        }
    }
}
