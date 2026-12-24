//! A TypeScript enum member, a `let`, `const` or `class` of one block, or a
//! key of one object literal, both sides add on different lines: git merges it
//! clean and the result doesn't compile (beads yonk-wxhgh, yonk-z9wn5.21). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files_report, MergeOptions};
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

const OBJECT: Case = Case {
    name: "object key",
    lang: Language::TypeScript,
    text:
        "function f() {\n  go({\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n  });\n}\n",
    ours: "    z: 8,",
    theirs: "    z: 9,",
};

const OBJECT_JS: Case = Case {
    name: "object key in JavaScript",
    lang: Language::JavaScript,
    ..OBJECT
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
        (
            OBJECT,
            "z",
            "the merged file has the key `z` 2 times in one object literal, which doesn't compile",
        ),
        (
            OBJECT_JS,
            "z",
            "the merged file has the key `z` 2 times in one object literal, only the last value is used",
        ),
    ];
    for (case, symbol, message) in &cases {
        let path = match case.lang {
            Language::JavaScript => "x.js",
            _ => "x.ts",
        };
        for [base, ours, theirs, merged] in versions(case) {
            let found = duplicates(check_merge(&[FileVersions {
                path,
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }]));
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].path.as_deref(), Some(path));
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
    for case in [ENUM, LOCAL, OBJECT, OBJECT_JS] {
        for [base, ours, theirs, merged] in versions(&case) {
            let broken = format!("{merged}\nfunction (((\n");
            assert!(parse_entities(case.lang, &broken).is_err());
            let found = duplicates(check(case.lang, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{}: {found:?}", case.name);
        }
    }
}

#[test]
fn an_object_key_both_sides_add_is_reported_once() {
    assert_symbols(&OBJECT, &["z"]);
    let cases = [
        Case {
            name: "equal values",
            theirs: "    z: 8,",
            ..OBJECT
        },
        Case {
            name: "TSX",
            lang: Language::Tsx,
            ..OBJECT
        },
        OBJECT_JS,
        Case {
            name: "identifier and string",
            theirs: "    'z': 9,",
            ..OBJECT
        },
        Case {
            name: "shorthand and pair",
            ours: "    z,",
            ..OBJECT
        },
        Case {
            name: "method and pair",
            ours: "    z() {},",
            ..OBJECT
        },
        Case {
            name: "getter and pair",
            ours: "    get z() { return 1; },",
            ..OBJECT
        },
        Case {
            name: "two getters",
            ours: "    get z() { return 1; },",
            theirs: "    get z() { return 2; },",
            ..OBJECT
        },
        Case {
            name: "two different getters and a setter in JavaScript",
            ours: "    get z() { return 1; },\n    set z(v) {},",
            theirs: "    get z() { return 2; },",
            ..OBJECT_JS
        },
        Case {
            name: "two methods in JavaScript",
            ours: "    z() { one(); },",
            theirs: "    z() { two(); },",
            ..OBJECT_JS
        },
        Case {
            name: "method and async method in JavaScript",
            ours: "    z() {},",
            theirs: "    async z() {},",
            ..OBJECT_JS
        },
        Case {
            name: "nested literal",
            text: "const x = {\n  o: {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n  },\n};\n",
            ..OBJECT
        },
    ];
    for case in &cases {
        assert_symbols(case, &["z"]);
    }
    let number = Case {
        name: "number and string",
        ours: "    1: 8,",
        theirs: "    '1': 9,",
        ..OBJECT
    };
    assert_symbols(&number, &["1"]);
}

/// A reduced shape of a real break in vscode (its repair is commit
/// 2f157094cb49), not a copy of it.
#[test]
fn an_option_both_sides_add_to_one_call_is_reported() {
    let case = Case {
        name: "enableConfigDiscovery",
        text: "export class Agent {\n  private async start(id: string): Promise<Session> {\n    const client = await this.client();\n    return client.createSession({\n      sessionId: id,\n{1}\n      streaming: true,\n      tools: this.tools.map(t => ({ name: t.name })),\n{2}\n      hooks: { onEnd: () => this.end(id) },\n    });\n  }\n}\n",
        ours: "      enableConfigDiscovery: true,",
        theirs: "      // Find the user's own config.\n      enableConfigDiscovery: true,",
        ..OBJECT
    };
    assert_symbols(&case, &["enableConfigDiscovery"]);
}

#[test]
fn a_key_both_sides_move_apart_is_reported() {
    let text = |keys: &str| format!("go({{\n{}\n}});\n", keys.replace(' ', "\n"));
    let base = text("a:1, b:2, z:0, c:3, d:4,");
    let up = text("a:1, z:0, b:2, c:3, d:4,");
    let down = text("a:1, b:2, c:3, z:0, d:4,");
    let merged = text("a:1, z:0, b:2, c:3, z:0, d:4,");
    for (ours, theirs) in [(&up, &down), (&down, &up)] {
        let found = duplicates(check(Language::TypeScript, &base, ours, theirs, &merged));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].symbol, "z");
    }
}

#[test]
fn object_keys_of_correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two literals of one function",
            text: "function f() {\n  go({\n    a: 1,\n{1}\n    b: 2,\n  });\n  go({\n    c: 3,\n{2}\n    d: 4,\n  });\n}\n",
            ..OBJECT
        },
        Case {
            name: "an outer and a nested literal",
            text: "go({\n    a: 1,\n{1}\n    b: {\n    c: 3,\n{2}\n    d: 4,\n  },\n});\n",
            ..OBJECT
        },
        Case {
            name: "different keys",
            theirs: "    y: 9,",
            ..OBJECT
        },
        Case {
            name: "getter and setter",
            ours: "    get z() { return 1; },",
            theirs: "    set z(v) {},",
            ..OBJECT
        },
        Case {
            name: "getter and setter in JavaScript",
            ours: "    get z() { return 1; },",
            theirs: "    set z(v) {},",
            ..OBJECT_JS
        },
        Case {
            name: "methods called get and set",
            ours: "    get() { return 1; },",
            theirs: "    set(v) {},",
            ..OBJECT
        },
        Case {
            name: "computed keys",
            ours: "    [z]: 8,",
            theirs: "    [z]: 9,",
            ..OBJECT
        },
        Case {
            name: "computed strings",
            ours: "    ['z']: 8,",
            theirs: "    ['z']: 9,",
            ..OBJECT
        },
        Case {
            name: "escaped key",
            theirs: "    '\\u007a': 9,",
            ..OBJECT
        },
        Case {
            name: "a number that prints differently",
            ours: "    1.0: 8,",
            theirs: "    '1.0': 9,",
            ..OBJECT
        },
        Case {
            name: "spreads",
            ours: "    ...z,",
            theirs: "    ...z,",
            ..OBJECT
        },
        Case {
            name: "a key and a spread literal",
            theirs: "    ...{ z: 9 },",
            ..OBJECT
        },
        Case {
            name: "__proto__",
            ours: "    __proto__: x,",
            theirs: "    __proto__: y,",
            ..OBJECT
        },
        Case {
            name: "a key and a local",
            text: "function f() {\n  one();\n{1}\n  two();\n  go({\n    a: 1,\n{2}\n    b: 2,\n  });\n}\n",
            ours: "  const z = 8;",
            ..OBJECT
        },
        Case {
            name: "destructuring patterns",
            ours: "  const { z: a } = one();",
            theirs: "  const { z: b } = two();",
            ..LOCAL
        },
        Case {
            name: "one destructuring pattern",
            text: "const {\n    a,\n{1}\n    b,\n    c,\n{2}\n    d,\n} = one();\n",
            ours: "    z: x,",
            theirs: "    z: y,",
            ..OBJECT
        },
        Case {
            name: "one destructuring assignment",
            text: "({\n    a,\n{1}\n    b,\n    c,\n{2}\n    d,\n} = one());\n",
            ours: "    z: x,",
            theirs: "    z: y,",
            ..OBJECT
        },
        Case {
            name: "type members in two types",
            text: "type T = {\n    a: 1,\n{1}\n    b: 2,\n};\ntype U = {\n    c: 3,\n{2}\n    d: 4,\n};\n",
            ..OBJECT
        },
        Case {
            name: "equal values in JavaScript",
            theirs: "    z: 8,",
            ..OBJECT_JS
        },
        Case {
            name: "equal values in another style in JavaScript",
            ours: "    z: go('a', 1),",
            theirs: "    z: go(\"a\",1),",
            ..OBJECT_JS
        },
        Case {
            name: "equal getters and a setter in JavaScript",
            ours: "    get z() { return 1; },\n    set z(v) {},",
            theirs: "    get z() { return 1; },",
            ..OBJECT_JS
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn an_object_key_the_merge_did_not_repeat_is_not_reported() {
    let cases = [
        Case {
            name: "key repeated in base",
            text: "go({\n    z: 1,\n{1}\n    b: 2,\n    z: 3,\n{2}\n    d: 4,\n});\n",
            ours: "    x: 8,",
            theirs: "    y: 9,",
            ..OBJECT
        },
        Case {
            name: "key repeated by one side",
            ours: "    z: 7,\n    z: 8,",
            theirs: "    y: 9,",
            ..OBJECT
        },
        Case {
            name: "key repeated by one side and added by the other",
            ours: "    z: 7,\n    z: 8,",
            ..OBJECT
        },
        Case {
            name: "equal values repeated in a JavaScript base",
            text: "go({\n    z: 1,\n{1}\n    b: 2,\n    z: 1,\n{2}\n    d: 4,\n});\n",
            ours: "    z: 8,",
            theirs: "    y: 9,",
            ..OBJECT_JS
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

/// A local and a key of one name, each repeated, are two breaks.
#[test]
fn a_local_does_not_hide_a_key() {
    let case = Case {
        name: "local and key",
        text: "function f() {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n",
        ours: "  const z = 8;",
        theirs: "  const z = 9;",
        ..OBJECT
    };
    let add = |v: String, keys: &str| format!("{v}go({{\n{keys}}});\n");
    for [base, ours, theirs, merged] in versions(&case) {
        let found = duplicates(check(
            case.lang,
            &add(base, "a: 1,\nb: 2,\n"),
            &add(ours, "z: 1,\na: 1,\nb: 2,\n"),
            &add(theirs, "a: 1,\nb: 2,\nz: 2,\n"),
            &add(merged, "z: 1,\na: 1,\nb: 2,\nz: 2,\n"),
        ));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, ["z", "z"], "{found:?}");
    }
}

const TOP_LEVEL: &str =
    "export const x = {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n};\n";

/// A top-level literal is one the merge judges as well; the check still
/// reports it to every caller but the merge, with a path or without.
#[test]
fn a_key_of_a_top_level_literal_is_reported_once() {
    let ts = [
        TOP_LEVEL,
        "const x = {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n};\n",
        "const x = {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n} as const;\n",
        "const x = {\n  o: {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n  },\n};\n",
        "const x = go({\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n});\n",
        "const x = [{\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n}];\n",
        "export default {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n};\n",
    ];
    for text in ts {
        for (base, path) in [(OBJECT, "x.ts"), (OBJECT_JS, "x.js")] {
            if path == "x.js" && text.contains("as const") {
                continue;
            }
            let case = Case { text, ..base };
            assert_symbols(&case, &["z"]);
            for [base, ours, theirs, merged] in versions(&case) {
                let found = duplicates(check_merge(&[FileVersions {
                    path,
                    base: &base,
                    ours: &ours,
                    theirs: &theirs,
                    merged: &merged,
                }]));
                assert_eq!(found.len(), 1, "{path}: {found:?}\n{merged}");
                assert_eq!(found[0].symbol, "z");
            }
        }
    }
}

#[test]
fn the_merge_counts_a_repeated_key_once() {
    let nested = "export const x = {\n  o: {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n  },\n};\n";
    let both = format!("{TOP_LEVEL}\n{}", OBJECT.text);
    let noted = TOP_LEVEL.replace("};", "} as const; // note");
    for (text, breaks) in [(TOP_LEVEL, 1), (nested, 1), (&noted, 1), (&both, 2)] {
        // `fill` replaces every mark, so `both` clashes in each literal.
        let [base, ours, theirs] = [("", ""), ("    z: 8,", ""), ("", "    z: 9,")]
            .map(|(one, two)| fill(text, one, two));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let opts = MergeOptions::default();
            let r = merge_files_report("x.ts".as_ref(), &base, o, t, &opts).unwrap();
            assert!(r.outcome.conflicts() > 0, "{r:?}");
            assert_eq!(r.breaks, breaks, "{r:?}");
        }
    }
}

/// The merge's own count tells these entries apart, so the check must not
/// leave them to it. A second literal clashes to make the merge ask at all.
#[test]
fn a_repeat_the_merge_does_not_count_is_still_counted() {
    let y = "\nexport const y = {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n};\n";
    for (name, one, two) in [
        ("getter and pair", "    get z() { return 1; },", "    z: 9,"),
        ("setter and pair", "    set z(v) {},", "    z: 9,"),
        ("quote in a key", "    \"z${\": 8,", "    'z${': 9,"),
    ] {
        let text = |ours: bool, theirs: bool| {
            let mark = |on: bool, s: &'static str| if on { s } else { "" };
            fill(TOP_LEVEL, mark(ours, one), mark(theirs, two))
                + &fill(y, mark(ours, "    w: 8,"), mark(theirs, "    w: 9,"))
        };
        let (base, ours, theirs) = (text(false, false), text(true, false), text(false, true));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let opts = MergeOptions::default();
            let r = merge_files_report("x.ts".as_ref(), &base, o, t, &opts).unwrap();
            assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
            assert_eq!(r.breaks, 2, "{name}: {r:?}");
        }
    }
}

/// The closer of the block above a literal can end up in the text the merge
/// reads it from, which then doesn't parse: the merge counts nothing there,
/// so the check must, or git's text with the key twice is returned as clean.
#[test]
fn a_literal_after_a_block_still_conflicts() {
    let prefixes = [
        ("class", "class A {\n  m() { return 1; }\n}\n\n"),
        ("class without members", "class A {\n}\n\n"),
        ("if block", "if (X) {\n  function g() { return 1; }\n}\n\n"),
        (
            "describe",
            "describe('s', () => {\n  it('t', () => { one(); });\n});\n\n",
        ),
        ("no block", ""),
    ];
    let h = "function h() {\n  one();\n  two();\n}\n\n";
    let nested = "export const x = {\n  o: {\n    a: 1,\n{1}\n    b: 2,\n    c: 3,\n{2}\n    d: 4,\n  },\n};\n";
    for (name, prefix) in prefixes {
        for literal in [TOP_LEVEL, nested] {
            let text = |one: &str, two: &str, h: &str, n: u8| {
                let x = fill(literal, one, two);
                format!("{prefix}{x}\n{h}run(1);\nrun(2);\nrun({n});\n\nfunction k() {{\n  five();\n}}\n")
            };
            let base = text("", "", h, 3);
            let ours = text("    z: 8,", "", "", 3);
            let theirs = text("", "    z: 9,", h, 4);
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let git = merge_lines(&base, o, t, &Labels::default());
                assert!(git.is_clean(), "{name}: {}", git.text);
                let opts = MergeOptions::default();
                let r = merge_files_report("x.ts".as_ref(), &base, o, t, &opts).unwrap();
                assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
                assert_eq!(r.breaks, 1, "{name}: {r:?}");
            }
        }
    }
}

/// Only one version folds the closer into the literal's text: a side emptied
/// the block and deleted the function between the two.
#[test]
fn a_literal_after_a_block_one_side_emptied_still_conflicts() {
    let g = "  function g() { return 1; }\n";
    let h = "function h() {\n  one();\n  two();\n}\n\n";
    let text = |g: &str, h: &str, one: &str, two: &str, n: u8| {
        let x = fill(TOP_LEVEL, one, two);
        format!("if (X) {{\n  one();\n{g}}}\n\n{h}{x}\nrun(1);\nrun(2);\nrun({n});\n\nfunction k() {{\n  five();\n}}\n")
    };
    let base = text(g, h, "", "", 3);
    let ours = text("", "", "    z: 8,", "", 3);
    let theirs = text(g, h, "", "    z: 9,", 4);
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let git = merge_lines(&base, o, t, &Labels::default());
        assert!(git.is_clean(), "{}", git.text);
        let opts = MergeOptions::default();
        let r = merge_files_report("x.ts".as_ref(), &base, o, t, &opts).unwrap();
        assert!(r.outcome.conflicts() > 0, "{r:?}");
    }
}
