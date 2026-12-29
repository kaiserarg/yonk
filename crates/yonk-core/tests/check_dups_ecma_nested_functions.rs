//! A function inside a function that both sides add under one name, or that
//! clashes with a `let`, `const` or `class` the other side adds: git merges
//! it clean and the result is broken (bead yonk-1lp83.171). Every case runs
//! in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    lang: Language,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

/// `ts-nested-fn-dup` of the bead.
const TWICE: Case = Case {
    name: "function twice",
    lang: Language::TypeScript,
    text: "export function f() {\n  const a = 1;\n{1}\n  const p0 = 0;\n  const p1 = 1;\n  const p2 = 2;\n  const p3 = 3;\n  const p4 = 4;\n  const p5 = 5;\n  const p6 = 6;\n  const p7 = 7;\n  const p8 = 8;\n  const p9 = 9;\n  const p10 = 10;\n  const p11 = 11;\n  const z = 2;\n{2}\n  return a + z + p0;\n}\n",
    ours: "  function h() {\n    return 1;\n  }",
    theirs: "  function h() {\n    return 2;\n  }",
};

/// `ts-nested-fn-const` of the bead.
const BESIDE_CONST: Case = Case {
    name: "function and const",
    theirs: "  const h = 5;",
    ..TWICE
};

const TWICE_JS: Case = Case {
    name: "function twice in JavaScript",
    lang: Language::JavaScript,
    ..TWICE
};

const TS_TWICE: &str =
    "the merged file has `function h` 2 times in one block, which doesn't compile";
const JS_TWICE: &str =
    "the merged file has `function h` 2 times in one block, only the last one is used";

fn beside(keyword: &str) -> String {
    format!("the merged file declares `h` in one block both as `{keyword} h` and as `function h`, which is a syntax error")
}

fn path(lang: Language) -> &'static str {
    match lang {
        Language::JavaScript => "a.js",
        Language::Tsx => "a.tsx",
        _ => "a.ts",
    }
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

/// `check_merge` finds `h` once, says `message` and names the file.
fn assert_message(name: &str, lang: Language, texts: [&str; 4], message: &str) {
    let [base, ours, theirs, merged] = texts;
    let path = path(lang);
    let found = duplicates(check_merge(&[FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }]));
    assert_eq!(found.len(), 1, "{name}: {found:?}\n{merged}");
    assert_eq!(found[0].path.as_deref(), Some(path), "{name}");
    assert_eq!(found[0].symbol, "h", "{name}");
    assert_eq!(found[0].message, message, "{name}");
}

#[test]
fn a_clash_of_both_sides_is_reported_once() {
    let cases = [
        (TWICE, TS_TWICE.to_string()),
        (BESIDE_CONST, beside("const")),
        (
            Case {
                name: "let",
                theirs: "  let h;",
                ..TWICE
            },
            beside("let"),
        ),
        (
            Case {
                name: "class",
                theirs: "  class h {}",
                ..TWICE
            },
            beside("class"),
        ),
        (
            Case {
                name: "abstract class",
                theirs: "  abstract class h {}",
                ..TWICE
            },
            beside("class"),
        ),
        (
            Case {
                name: "destructured const",
                theirs: "  const { q: h } = go();",
                ..TWICE
            },
            beside("const"),
        ),
        (
            Case {
                name: "TSX",
                lang: Language::Tsx,
                ..TWICE
            },
            TS_TWICE.to_string(),
        ),
        (
            Case {
                name: "equal functions in TypeScript",
                theirs: TWICE.ours,
                ..TWICE
            },
            TS_TWICE.to_string(),
        ),
        (TWICE_JS, JS_TWICE.to_string()),
        (
            Case {
                name: "const in JavaScript",
                lang: Language::JavaScript,
                ..BESIDE_CONST
            },
            beside("const"),
        ),
        (
            Case {
                name: "async and generator",
                ours: "  async function h() {}",
                theirs: "  function* h() {}",
                ..TWICE
            },
            TS_TWICE.to_string(),
        ),
        (
            Case {
                name: "async is a difference in JavaScript",
                ours: "  async function h() {}",
                theirs: "  function h() {}",
                ..TWICE_JS
            },
            JS_TWICE.to_string(),
        ),
        (
            Case {
                name: "spaces in a string in JavaScript",
                ours: "  function h() { return 'a b'; }",
                theirs: "  function h() { return 'ab'; }",
                ..TWICE_JS
            },
            JS_TWICE.to_string(),
        ),
        (
            Case {
                name: "a string that is a quote in JavaScript",
                ours: "  function h() { return \"'\"; }",
                theirs: "  function h() { return '\"'; }",
                ..TWICE_JS
            },
            JS_TWICE.to_string(),
        ),
        (
            Case {
                name: "cases without braces",
                text: "function f(x) {\n  switch (x) {\n    case 1:\n      one();\n{1}\n      break;\n    default:\n      two();\n{2}\n      three();\n  }\n}\n",
                ..BESIDE_CONST
            },
            beside("const"),
        ),
        (
            Case {
                name: "exported from a namespace",
                text: "namespace N {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n",
                ours: "  export function h() {}",
                ..TWICE
            },
            TS_TWICE.to_string(),
        ),
        (
            Case {
                name: "method body",
                text: "class C {\n  m() {\n    one();\n{1}\n    two();\n    three();\n{2}\n    four();\n  }\n}\n",
                ..TWICE
            },
            TS_TWICE.to_string(),
        ),
    ];
    for (case, message) in &cases {
        for [b, o, t, m] in &versions(case) {
            assert_message(case.name, case.lang, [b, o, t, m], message);
        }
    }
}

#[test]
fn a_function_both_sides_move_apart_is_reported() {
    let text = |lines: &[&str]| format!("function f() {{\n{}\n}}\n", lines.join("\n"));
    let h = "  function h() {}";
    let base = text(&["  a();", "  b();", h, "  c();", "  d();"]);
    let up = text(&["  a();", h, "  b();", "  c();", "  d();"]);
    let down = text(&["  a();", "  b();", "  c();", h, "  d();"]);
    let merged = text(&["  a();", h, "  b();", "  c();", h, "  d();"]);
    for (o, t) in [(&up, &down), (&down, &up)] {
        let texts = [base.as_str(), o, t, &merged];
        assert_message("moved", Language::TypeScript, texts, TS_TWICE);
    }
}

/// `duplicate_definitions` sees the functions of a top-level block too.
#[test]
fn a_function_in_a_top_level_block_is_reported_once() {
    let text = "if (X) {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n";
    for case in [TWICE, TWICE_JS, BESIDE_CONST] {
        let case = Case { text, ..case };
        for [base, ours, theirs, merged] in versions(&case) {
            let found = duplicates(check(case.lang, &base, &ours, &theirs, &merged));
            assert_eq!(found.len(), 1, "{}: {found:?}\n{merged}", case.name);
            let symbol = found[0].symbol.as_str();
            assert!(matches!(symbol, "h" | "if (X)/h"), "{symbol}");
        }
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "overload signatures",
            text: "function f() {\n  function h(a: string): void;\n{1}\n  function h(a: boolean): void;\n  function h(a: Date): void;\n{2}\n  function h(a: any): void {}\n}\n",
            ours: "  function h(a: number): void;",
            theirs: "  function h(a: bigint): void;",
            ..TWICE
        },
        Case {
            name: "declare function",
            theirs: "  declare function h(): number;",
            ..TWICE
        },
        Case {
            name: "declare class",
            theirs: "  declare class h {}",
            ..TWICE
        },
        Case {
            name: "function in an inner block",
            theirs: "  {\n    function h() {\n      return 2;\n    }\n  }",
            ..TWICE
        },
        Case {
            name: "const beside a function in an inner block",
            ours: "  if (a) {\n    function h() {}\n  }",
            ..BESIDE_CONST
        },
        Case {
            name: "function in the body of another",
            theirs: "  function g() {\n    function h() {}\n  }",
            ..TWICE
        },
        Case {
            name: "var twice in JavaScript",
            ours: "  var h = 1;",
            theirs: "  var h = 2;",
            ..TWICE_JS
        },
        Case {
            name: "var and function in JavaScript",
            theirs: "  var h = 2;",
            ..TWICE_JS
        },
        Case {
            name: "equal functions in JavaScript",
            theirs: TWICE.ours,
            ..TWICE_JS
        },
        Case {
            name: "functions equal but for comments, layout and quotes in JavaScript",
            ours: "  function h() {\n    // One.\n    return go('a b', 1);\n  }",
            theirs: "  function h() { return go(\"a b\",1); /* two */ }",
            ..TWICE_JS
        },
        Case {
            name: "different names",
            theirs: "  function g() {}",
            ..TWICE
        },
        Case {
            name: "function expression names",
            ours: "  go(function h() {});",
            theirs: "  go(function h() {});",
            ..TWICE
        },
        Case {
            name: "escaped name",
            theirs: "  function \\u0068() {}",
            ..TWICE
        },
        Case {
            name: "bodies of two functions",
            text: "function f() {\n  one();\n{1}\n  two();\n}\n\nfunction g() {\n  three();\n{2}\n  four();\n}\n",
            ..TWICE
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_repeat_the_merge_did_not_cause_is_not_reported() {
    const EDIT: &str = "  other();";
    const BASE_TWICE: &str = "function f() {\n  function h() { return 1; }\n{1}\n  two();\n  function h() { return 2; }\n{2}\n  four();\n}\n";
    const BASE_BESIDE: &str = "function f() {\n  function h() { return 1; }\n{1}\n  two();\n  const h = 2;\n{2}\n  four();\n}\n";
    const TWO_FUNCTIONS: &str =
        "  function h() {\n    return 1;\n  }\n  function h() {\n    return 2;\n  }";
    for lang in [Language::TypeScript, Language::JavaScript] {
        let cases = [
            Case {
                name: "added by one side only",
                theirs: EDIT,
                ..TWICE
            },
            Case {
                name: "twice in base",
                text: BASE_TWICE,
                ours: "  more();",
                theirs: EDIT,
                ..TWICE
            },
            Case {
                name: "beside a const in base",
                text: BASE_BESIDE,
                ours: "  more();",
                theirs: EDIT,
                ..TWICE
            },
            Case {
                name: "beside a const in base, and another const",
                text: BASE_BESIDE,
                ours: "  const h = 3;",
                theirs: EDIT,
                ..TWICE
            },
            Case {
                name: "twice on one side",
                ours: TWO_FUNCTIONS,
                theirs: EDIT,
                ..TWICE
            },
            Case {
                name: "beside a const on one side",
                ours: "  function h() {}\n  const h = 1;",
                theirs: EDIT,
                ..TWICE
            },
            Case {
                name: "beside a const on one side, and a const of the other",
                ours: "  function h() {}\n  const h = 1;",
                ..BESIDE_CONST
            },
            Case {
                name: "two const on one side and a function of the other",
                theirs: "  const h = 1;\n  const h = 2;",
                ..TWICE
            },
        ];
        for case in cases {
            assert_symbols(&Case { lang, ..case }, &[]);
        }
    }
}

/// JavaScript may repeat a function; that must not hide two `const`.
#[test]
fn a_legal_repeat_does_not_hide_a_clash_of_locals() {
    let case = Case {
        name: "function repeated elsewhere",
        text: "function g() {\n  function h() { return 1; }\n  function h() { return 2; }\n}\n\nfunction f() {\n  one();\n{1}\n  two();\n  three();\n{2}\n  four();\n}\n",
        ours: "  const h = 8;",
        theirs: "  const h = 9;",
        ..TWICE_JS
    };
    assert_symbols(&case, &["h"]);
}
