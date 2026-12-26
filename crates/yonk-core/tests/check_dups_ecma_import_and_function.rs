//! One side imports a name and the other side declares it at the top level:
//! git merges it clean and the result doesn't compile (bead yonk-1lp83.371).
//! Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}`, `{2}` and `{3}`, each alone on a line. One side puts
/// `import` in the place of `{1}` and `uses` in the place of `{2}`; the other
/// puts `declares` in the place of `{3}`. An empty one goes away with its line.
#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    path: &'static str,
    text: &'static str,
    import: &'static str,
    uses: &'static str,
    declares: &'static str,
}

const FUNCTION: Case = Case {
    name: "function",
    path: "b.ts",
    text: "import { e } from \"./c.js\";\n{1}\n\nexport const p = 1;\n{2}\nexport const q = 2;\nexport const r = 3;\nexport const s = e;\n{3}\n",
    import: "import { run } from \"./a.js\";",
    uses: "export const u = run;",
    declares: "\nfunction run() {}\nrun();",
};

const FUNCTION_JS: Case = Case {
    name: "function in JavaScript",
    path: "b.js",
    uses: "",
    ..FUNCTION
};

fn fill(text: &str, parts: [&str; 3]) -> String {
    let mut out = text.to_string();
    for (mark, part) in ["{1}\n", "{2}\n", "{3}\n"].into_iter().zip(parts) {
        let line = match part {
            "" => String::new(),
            part => format!("{part}\n"),
        };
        out = out.replace(mark, &line);
    }
    out
}

/// `[base, importing, declaring]`.
fn sides(case: &Case) -> [String; 3] {
    [
        fill(case.text, ["", "", ""]),
        fill(case.text, [case.import, case.uses, ""]),
        fill(case.text, ["", "", case.declares]),
    ]
}

/// All findings for one merge, whatever their kind.
fn findings(name: &str, path: &str, [base, ours, theirs, merged]: [&str; 4]) -> Vec<Finding> {
    let lang = Language::from_path(Path::new(path)).expect("a known language");
    for text in [base, ours, theirs, merged] {
        let parsed = parse_entities(lang, text);
        assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
    }
    check_merge(&[FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }])
}

/// The findings for `one` and `two` merged as git does it, which must be
/// clean: with `one` as ours, then with `one` as theirs.
fn both_orders(name: &str, path: &str, [base, one, two]: [&str; 3]) -> [Vec<Finding>; 2] {
    [(one, two), (two, one)].map(|(ours, theirs)| {
        let merged = merge_lines(base, ours, theirs, &Labels::default());
        assert!(merged.is_clean(), "{name}: {}", merged.text);
        findings(name, path, [base, ours, theirs, &merged.text])
    })
}

/// One finding in each order, that names both changes.
fn assert_reported(name: &str, path: &str, texts: [&str; 3], keyword: &str) {
    let effect = if path.ends_with(".js") {
        "is a syntax error"
    } else {
        "doesn't compile"
    };
    let symbol = if path.ends_with(".tsx") { "Run" } else { "run" };
    let orders = [("ours", "theirs"), ("theirs", "ours")];
    for ((x, y), found) in orders.into_iter().zip(both_orders(name, path, texts)) {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::DuplicateDefinition,
            symbol: symbol.to_string(),
            side: None,
            message: format!(
                "{x} added an import of `{symbol}` and {y} added `{keyword} {symbol}`; the merged file declares `{symbol}` twice, which {effect}"
            ),
        };
        assert_eq!(found, [want], "{name}");
    }
}

fn assert_silent(name: &str, path: &str, texts: [&str; 3]) {
    for found in both_orders(name, path, texts) {
        assert_eq!(found, [], "{name}");
    }
}

/// `ts-import-vs-fn` of the bead.
#[test]
fn the_case_of_the_bead_is_reported_once() {
    let base = "import { existsSync as e } from \"./c.js\";\n\nexport const p = 1;\nexport const q = 2;\nexport const r = 3;\nexport const s = e;\n";
    let importing = "import { existsSync as e } from \"./c.js\";\nimport { run } from \"./a.js\";\n\nexport const p = run;\nexport const q = 2;\nexport const r = 3;\nexport const s = e;\n";
    let declaring = "import { existsSync as e } from \"./c.js\";\n\nexport const p = 1;\nexport const q = 2;\nexport const r = 3;\nexport const s = e;\n\nfunction run() {}\nrun();\n";
    assert_reported(
        "bead",
        "b.ts",
        [base, importing, declaring],
        "function",
    );
}

#[test]
fn an_import_beside_a_declaration_is_reported_once() {
    let cases = [
        (FUNCTION, "function"),
        (FUNCTION_JS, "function"),
        (
            Case {
                name: "class",
                declares: "\nclass run {}",
                ..FUNCTION
            },
            "class",
        ),
        (
            Case {
                name: "const",
                declares: "\nconst run = 1;",
                ..FUNCTION
            },
            "const",
        ),
        (
            Case {
                name: "const in JavaScript",
                declares: "\nconst run = 1;",
                ..FUNCTION_JS
            },
            "const",
        ),
        (
            Case {
                name: "let",
                declares: "\nlet run = 1;",
                ..FUNCTION
            },
            "let",
        ),
        (
            Case {
                name: "exported function",
                declares: "\nexport function run() {}",
                ..FUNCTION
            },
            "function",
        ),
        (
            Case {
                name: "overloaded function",
                declares: "\nfunction run(a: string): void;\nfunction run(a: number): void;\nfunction run(a: any): void {}",
                ..FUNCTION
            },
            "function",
        ),
        (
            Case {
                name: "alias",
                import: "import { a as run } from \"./a.js\";",
                ..FUNCTION
            },
            "function",
        ),
        (
            Case {
                name: "beside a default import",
                import: "import d, { run } from \"./a.js\";",
                ..FUNCTION
            },
            "function",
        ),
        (
            Case {
                name: "used as a value and in a type",
                uses: "export const u: typeof run = run;",
                ..FUNCTION
            },
            "function",
        ),
        (
            Case {
                name: "JSX tag",
                path: "b.tsx",
                import: "import { Run } from \"./a.js\";",
                uses: "export const u = <Run />;",
                declares: "\nfunction Run() {\n  return null;\n}",
                ..FUNCTION
            },
            "function",
        ),
        (
            Case {
                name: "JSX tag with children",
                path: "b.tsx",
                import: "import { Run } from \"./a.js\";",
                uses: "export const u = <Run>x</Run>;",
                declares: "\nfunction Run() {\n  return null;\n}",
                ..FUNCTION
            },
            "function",
        ),
    ];
    for (case, keyword) in &cases {
        let [base, one, two] = sides(case);
        assert_reported(case.name, case.path, [&base, &one, &two], keyword);
    }
}

#[test]
fn what_may_be_correct_is_not_reported() {
    let cases = [
        Case {
            name: "import type",
            import: "import type { run } from \"./a.js\";",
            uses: "export let u: run;",
            declares: "\nconst run = 1;",
            ..FUNCTION
        },
        Case {
            name: "import type of one name",
            import: "import { type run } from \"./a.js\";",
            uses: "export let u: run;",
            declares: "\nconst run = 1;",
            ..FUNCTION
        },
        Case {
            name: "an import used only as a type",
            uses: "export let u: run;",
            declares: "\nconst run = 1;",
            ..FUNCTION
        },
        Case {
            name: "an import never used",
            uses: "",
            ..FUNCTION
        },
        Case {
            name: "interface",
            declares: "\ninterface run {}",
            ..FUNCTION
        },
        Case {
            name: "type alias",
            declares: "\ntype run = string;",
            ..FUNCTION
        },
        Case {
            name: "declared in a function",
            declares: "\nfunction f() {\n  function run() {}\n  run();\n}",
            ..FUNCTION
        },
        Case {
            name: "declared in a block",
            declares: "\nif (s) {\n  const run = 1;\n}",
            ..FUNCTION
        },
        Case {
            name: "function in a block in JavaScript",
            declares: "\nif (s) {\n  function run() {}\n}",
            ..FUNCTION_JS
        },
        Case {
            name: "method",
            declares: "\nclass K {\n  run() {}\n}",
            ..FUNCTION
        },
        Case {
            name: "parameter of the importing side",
            uses: "export const u = (run: number) => run + 1;",
            ..FUNCTION
        },
        Case {
            name: "destructured parameter of the importing side",
            uses: "export const u = ({ run }: any) => go(run);",
            ..FUNCTION
        },
        Case {
            name: "local of the importing side",
            uses: "export function u() {\n  const run = 1;\n  return run;\n}",
            ..FUNCTION
        },
        Case {
            name: "enum member of the importing side",
            uses: "export enum U {\n  run = 1,\n  b = run + 1,\n}",
            ..FUNCTION
        },
        Case {
            name: "declare function",
            declares: "\ndeclare function run(): void;",
            ..FUNCTION
        },
        Case {
            name: "var",
            declares: "\nvar run = 1;",
            ..FUNCTION
        },
        Case {
            name: "imported under another name",
            import: "import { run as go } from \"./a.js\";",
            uses: "export const u = go;",
            ..FUNCTION
        },
        Case {
            name: "name of the imported file",
            import: "import { go } from \"./run\";",
            uses: "export const u = go;",
            ..FUNCTION
        },
        Case {
            name: "default import",
            import: "import run from \"./a.js\";",
            ..FUNCTION
        },
        Case {
            name: "namespace import",
            import: "import * as run from \"./a.js\";",
            ..FUNCTION
        },
    ];
    for case in &cases {
        let [base, one, two] = sides(case);
        assert_silent(case.name, case.path, [&base, &one, &two]);
    }
}

#[test]
fn a_clash_the_merge_did_not_cause_is_not_reported() {
    const EDIT: &str = "export const other = 1;";
    const USE: &str = "export const u = run;";
    let import = FUNCTION.import;
    let function = "function run() {}";
    let twice = format!("{import}\nimport {{ run }} from \"./d.js\";");
    for path in ["b.ts", "b.js"] {
        // What each of base, one side and the other side has at the marks.
        let cases = [
            (
                "both in base",
                [
                    [import, USE, function],
                    [import, "export const u = [run];", function],
                    [import, USE, "function run() {}\nrun();"],
                ],
            ),
            (
                "both on one side",
                [["", "", ""], [import, USE, function], ["", "", ""]],
            ),
            (
                "both on one side, and an edit of the other",
                [["", "", ""], [import, "", function], ["", EDIT, ""]],
            ),
            (
                "imported twice on one side",
                [["", "", ""], [&twice, USE, ""], ["", "", function]],
            ),
            (
                "imported in base",
                [[import, "", ""], [import, USE, ""], [import, "", function]],
            ),
            (
                "import only",
                [["", "", ""], [import, USE, ""], ["", "", EDIT]],
            ),
            (
                "declaration only",
                [["", "", ""], ["", EDIT, ""], ["", "", function]],
            ),
        ];
        for (name, parts) in cases {
            let [base, one, two] = parts.map(|p| fill(FUNCTION.text, p));
            assert_silent(name, path, [&base, &one, &two]);
        }
    }
}

/// A person, or the merge, resolved it.
#[test]
fn a_merged_file_with_one_of_the_two_is_not_reported() {
    let [base, one, two] = sides(&FUNCTION);
    let edit = "export const other = 1;\n";
    let imported = fill(FUNCTION.text, [FUNCTION.import, FUNCTION.uses, ""]) + edit;
    let declared = fill(FUNCTION.text, ["", "export const u = run;", FUNCTION.declares]);
    for merged in [&imported, &declared] {
        for (ours, theirs) in [(&one, &two), (&two, &one)] {
            let found = findings("resolved", "b.ts", [&base, ours, theirs, merged]);
            let clash = |f: &Finding| f.kind == FindingKind::DuplicateDefinition;
            assert!(!found.iter().any(clash), "{found:?}\n{merged}");
        }
    }
}
