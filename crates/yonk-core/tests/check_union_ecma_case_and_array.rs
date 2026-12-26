//! A string one side removes from a TypeScript union that the other side starts
//! to use as a `case` of a `switch` on a parameter, or in an array literal (bead
//! yonk-1lp83.370).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that removes the string, and
/// that of the side that adds the use.
type File<'a> = (&'a str, [&'a str; 3]);

const M: &str = "export type Mode = \"fast\" | \"slow\" | \"auto\";\n";
const M_LESS: &str = "export type Mode = \"fast\" | \"auto\";\n";
const MODE: File = ("m.ts", [M, M_LESS, M]);
const CASE: &str = "function g(m: Mode) {\n  switch (m) {\n    case 'slow':\n      return 1;\n  }\n}";
const ARRAY: &str = "const ms: Mode[] = ['fast', 'slow'];";
const ARRAY_SHOWN: &str = "const ms: Mode[] = ['fast', 'slow']";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

/// Git's clean merge of `files`, checked with the string removed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, remover, user])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*remover, *user),
                MergeSide::Theirs => (*user, *remover),
            };
            let merged = merge_lines(base, ours, theirs, &Labels::default());
            assert!(merged.is_clean(), "{name}: conflicts\n{}", merged.text);
            (*path, [*base, ours, theirs], merged.text)
        })
        .collect();
    let versions: Vec<FileVersions> = merged
        .iter()
        .map(|(path, [base, ours, theirs], merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

/// Every version parses: without this a silent case could pass by accident.
fn assert_parses(name: &str, files: &[File]) {
    for (path, versions) in files {
        let lang = Language::from_path(std::path::Path::new(path)).unwrap();
        for text in versions {
            assert!(parse_entities(lang, text).is_ok(), "{name}\n{text}");
        }
    }
}

/// Exactly one finding in both side orders: `"slow"` left `Mode`, and the other
/// side added `added` in `path`.
fn assert_found(name: &str, files: &[File], path: &str, added: &str) {
    assert_parses(name, files);
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "Mode".to_string(),
            side: Some(side),
            message: format!(
                "{label} removed `\"slow\"` from `Mode`, but {other} added `{added}`"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let mut found = findings(name, files, side);
        found.retain(|f| f.kind == FindingKind::MissingField);
        assert_eq!(found, [], "{name}");
    }
}

/// `added` in a new file that imports `Mode` from `m.ts`.
fn importing(added: &str) -> String {
    format!("import {{ Mode }} from './m';\n{added}\n")
}

/// `body` in a function with the parameter `m: Mode`.
fn with_m(body: &str) -> String {
    format!("function g(m: Mode) {{\n  {body}\n}}")
}

#[test]
fn bead_cases() {
    let base = "export type Mode = 'fast' | 'slow';\n";
    let a = ("a.ts", [base, "export type Mode = 'fast';\n", base]);
    let z = "export const z = 1;\n";
    for (name, added, shown) in [
        (
            "ts-union-case",
            "export function f(m: Mode) { switch (m) { case 'slow': return 1; default: return 2; } }",
            "case 'slow':",
        ),
        (
            "ts-union-array",
            "export const ms: Mode[] = ['fast', 'slow'];",
            ARRAY_SHOWN,
        ),
    ] {
        let user = format!("import type {{ Mode }} from './a.js';\n{added}\n{z}");
        assert_found(name, &[a, ("b.ts", [z, z, &user])], "b.ts", shown);
    }
}

#[test]
fn reported() {
    let slow = "case 'slow':";
    #[rustfmt::skip]
    let table = [
        ("case", CASE.to_string(), slow),
        ("double quotes", with_m("switch (m) { case \"slow\": one(); }"), "case \"slow\":"),
        ("fallthrough", with_m("switch (m) { case 'fast': case 'slow': one(); }"), slow),
        ("after a return", with_m("switch (m) { case 'fast': return 1; case 'slow': return 2; }"), slow),
        ("optional parameter", "function g(m?: Mode) { switch (m) { case 'slow': one(); } }".to_string(), slow),
        ("arrow function", "const g = (m: Mode) => { switch (m) { case 'slow': one(); } };".to_string(), slow),
        ("method", "class C { g(m: Mode) { switch (m) { case 'slow': one(); } } }".to_string(), slow),
        ("nested arrow", with_m("return () => { switch (m) { case 'slow': one(); } };"), slow),
        ("reassigned after", with_m("switch (m) { case 'slow': one(); }\n  m = 'fast';"), slow),
        ("array", "const m: Mode[] = ['slow'];".to_string(), "const m: Mode[] = ['slow']"),
        ("readonly", "const m: readonly Mode[] = ['slow'];".to_string(), "const m: readonly Mode[] = ['slow']"),
        ("let", "let m: Mode[] = ['slow'];".to_string(), "let m: Mode[] = ['slow']"),
        ("in a function", "function g() {\n  const m: Mode[] = ['slow'];\n}".to_string(), "const m: Mode[] = ['slow']"),
        ("after a spread", "const m: Mode[] = [...rest, 'slow'];".to_string(), "const m: Mode[] = [...rest, 'slow']"),
        ("after a call", "const m: Mode[] = [read(), 'slow'];".to_string(), "const m: Mode[] = [read(), 'slow']"),
    ];
    for (name, added, shown) in &table {
        let text = importing(added);
        assert_found(name, &[MODE, ("b.ts", ["", "", &text])], "b.ts", shown);
        assert_found(name, &[MODE, ("b.tsx", ["", "", &text])], "b.tsx", shown);
    }
}

#[test]
fn not_flagged_cases() {
    let switch = "switch (m) { case 'slow': one(); }";
    let before = |code: &str| with_m(&format!("{code}\n  {switch}"));
    let on = |subject: &str| with_m(&format!("switch ({subject}) {{ case 'slow': one(); }}"));
    let value = |value: &str| with_m(&format!("switch (m) {{ case {value}: one(); }}"));
    let typed = |head: &str| format!("function g{head} {{ {switch} }}");
    #[rustfmt::skip]
    let table = [
        // Something before the `switch` mentions the parameter.
        ("narrowed", before("if (m === 'fast') return;")),
        ("assigned", before("m = read();")),
        ("passed to a call", before("check(m);")),
        ("shadowed by a const", with_m(&format!("{{ const m = read(); {switch} }}"))),
        ("shadowed by a parameter", with_m(&format!("return (m: string) => {{ {switch} }};"))),
        ("shadowed by a bare parameter", with_m(&format!("return m => {{ {switch} }};"))),
        ("in an outer switch", with_m(&format!("switch (m) {{ case 'fast': {switch} }}"))),
        ("in the last part of a for", with_m(&format!("for (;; (() => {{ {switch} }})()) {{ if (m === 'fast') return; }}"))),
        // Not a parameter of exactly that type.
        ("wider parameter", typed("(m: Mode | string)")),
        ("type parameter", typed("<Mode>(m: Mode)")),
        ("array parameter", typed("(m: Mode[])")),
        ("untyped parameter", typed("(m)")),
        ("local variable", format!("function g() {{ const m: Mode = read(); {switch} }}")),
        ("property", on("o.m")),
        ("cast subject", on("m as string")),
        ("call", on("read(m)")),
        ("true", on("true")),
        // Not a plain string.
        ("cast value", value("'slow' as Mode")),
        ("template", value("`slow`")),
        ("variable", value("slow")),
        ("another string", value("'fast'")),
        ("in the body of a case", with_m("switch (m) { case 'fast': log('slow'); }")),
        // Type errors are off, or the place is unknown.
        ("ts-ignore", with_m(&format!("// @ts-ignore\n  {switch}"))),
        ("ts-expect-error in the switch", with_m("switch (m) {\n    // @ts-expect-error\n    case 'slow': one();\n  }")),
        ("namespace", format!("namespace N {{ {} }}", with_m(switch))),
    ];
    for (name, added) in &table {
        let text = importing(added);
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
    }
}

#[test]
fn not_flagged_arrays() {
    #[rustfmt::skip]
    let table = [
        // Elements that are no plain string.
        ("spread", "const m: Mode[] = [...['slow']];"),
        ("call", "const m: Mode[] = [read('slow')];"),
        ("cast", "const m: Mode[] = ['slow' as Mode];"),
        ("object", "const m: Mode[] = [{ mode: 'slow' }];"),
        ("nested array", "const m: Mode[] = [['slow']];"),
        ("template", "const m: Mode[] = [`slow`];"),
        ("cast array", "const m: Mode[] = ['slow'] as Mode[];"),
        // Another type, or one that isn't read.
        ("strings", "const m: string[] = ['slow'];"),
        ("wider union", "const m: (Mode | string)[] = ['slow'];"),
        ("array of arrays", "const m: Mode[][] = ['slow'];"),
        ("generic", "const m: Array<Mode> = ['slow'];"),
        ("tuple", "const m: [Mode] = ['slow'];"),
        ("plain alias", "const m: Mode = ['slow'];"),
        ("no annotation", "const m = ['slow'];"),
        ("shadowed alias", "function g() {\n  type Mode = string;\n  const m: Mode[] = ['slow'];\n}"),
        ("type parameter", "function g<Mode>() {\n  const m: Mode[] = ['slow'];\n}"),
        ("destructured", "const [m]: Mode[] = ['slow'];"),
        ("parameter default", "function g(m: Mode[] = ['slow']) {}"),
        ("ts-expect-error", "// @ts-expect-error\nconst m: Mode[] = ['slow'];"),
        ("namespace", "namespace N {\n  const m: Mode[] = ['slow'];\n}"),
    ];
    for (name, added) in table {
        let text = importing(added);
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
    }
}

#[test]
fn one_side_only() {
    for added in [CASE, ARRAY] {
        let text = importing(added);
        assert_silent("both by one side", &[MODE, ("b.ts", ["", &text, ""])]);
        let kept = ("m.ts", [M; 3]);
        assert_silent("use only", &[kept, ("b.ts", ["", "", &text])]);
        assert_silent("removal only", &[MODE, ("b.ts", [&text; 3])]);
    }
}

#[test]
fn already_broken() {
    for (added, name, renamed) in [
        (CASE, "function g", "function renamed"),
        (ARRAY, "const ms", "const renamed"),
    ] {
        let text = importing(added);
        let edited = format!("{text}{PAD}");
        assert_silent("old use", &[MODE, ("b.ts", [&text, &text, &edited])]);
        assert_silent("on both sides", &[MODE, ("b.ts", ["", &text, &text])]);
        let renamed = text.replace(name, renamed);
        assert_ne!(renamed, text);
        assert_silent("renamed", &[MODE, ("b.ts", [&text, &text, &renamed])]);
    }
    // Only now is the parameter surely not narrowed, but the use is old.
    let base = importing(&CASE.replace("  switch", "  log(m);\n  switch"));
    let user = base.replace("  log(m);\n", "");
    assert_ne!(user, base);
    assert_silent("mention removed", &[MODE, ("b.ts", [&base, &base, &user])]);
}

#[test]
fn the_remover_fixed_the_old_uses() {
    for (added, name, other, shown) in [
        (CASE, "function g", "function h", "case 'slow':"),
        (
            ARRAY,
            "const ms",
            "const more",
            "const more: Mode[] = ['fast', 'slow']",
        ),
    ] {
        let base = format!("{}{PAD}", importing(added));
        let fixed = base.replace("'slow'", "'auto'");
        let again = format!("{base}{}\n", added.replace(name, other));
        let files = [MODE, ("b.ts", [&*base, &*fixed, &*again])];
        assert_found("fixed", &files, "b.ts", shown);
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type Mode = 'é' | 'slow';\nfunction g(m: Mode) { switch (m) { case 'é': } }\n",
        "type Mode = 'slow';\nconst é: Mode[] = ['é', , 'slow'];\n",
        "type Mode = 'slow';\nfunction g(é: Mode) { switch (é) { case 'slow': case 'é': } }\n",
        "type Mode = 'slow';\nswitch () { case",
        "type Mode = 'é';\nfunction g(m: Mode) { switch (m) { case : } }\n",
        "type Mode = 'é';\nfunction g(m: Mode) { switch (m) { case 'é':",
        "type Mode = 'slow';\nconst é: Mode[] = ['é', , ",
        "type Mode = 'slow';\nconst : readonly [] = ['slow'",
        "type Mode = 'slow';\nconst m: readonly Mode[] = [",
        "type Mode = 'slow';\nconst m: [] = ['slow'];\nswitch (m, m) {}\n",
    ];
    for base in texts {
        for ours in texts {
            for theirs in texts {
                check(Language::TypeScript, base, ours, theirs, ours);
                check(Language::Tsx, base, ours, theirs, theirs);
            }
        }
    }
}
