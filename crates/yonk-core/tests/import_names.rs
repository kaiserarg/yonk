//! One TS/JS `import { ... } from "m"` (bead `yonk-ccmsd.6`) or Python
//! `from m import ...` (bead `yonk-qf75c`) that both sides edit, or in TS/JS
//! both add (bead `yonk-9p6su`), merged name by name. Every case runs both ways
//! round: swapping the sides must not change clean into conflict or back.

use std::path::Path;
use yonk_core::imports::merge_imports;
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

const TS: Language = Language::TypeScript;
const PY: Language = Language::Python;

/// The whole-file merge: the text when it is clean.
fn merge(lang: Language, base: &str, ours: &str, theirs: &str) -> Option<String> {
    match merge_files(
        Path::new(if lang == PY { "a.py" } else { "a.ts" }),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
    {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// The import block alone (the text before the first blank line), with the
/// whole files to look for uses in.
fn merge_block(lang: Language, files: [&str; 3]) -> Option<String> {
    let [b, o, t] = files.map(|f| {
        let end = ["\n\n", "\n\r\n"]
            .iter()
            .filter_map(|gap| f.find(gap))
            .min()
            .map_or(f.len(), |i| i + 1);
        &f[..end]
    });
    merge_imports(lang, b, o, t, files)
}

/// Unrelated code after the imports, which binds and uses none of the names.
const TAIL: &str = "\nexport const tail = 1;\n";
const PY_TAIL: &str = "\n\ndef tail():\n    return 1\n";

/// (case, base, ours, theirs, merged import block).
type Clean = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
/// (case, base, ours, theirs): the whole files.
type Conflict = (&'static str, &'static str, &'static str, &'static str);

/// Every case, followed by `tail`, merges to its text both ways round.
fn assert_clean(lang: Language, tail: &str, cases: &[Clean]) {
    for (name, base, ours, theirs, want) in cases {
        let tail = if base.contains('\r') {
            tail.replace('\n', "\r\n")
        } else {
            tail.to_owned()
        };
        let [b, o, t, w] = [base, ours, theirs, want].map(|s| format!("{s}{tail}"));
        for (way, o, t) in [("", &o, &t), (", swapped", &t, &o)] {
            assert_eq!(
                merge(lang, &b, o, t).as_deref(),
                Some(w.as_str()),
                "{name}{way}"
            );
            assert_eq!(
                merge_block(lang, [&b, o, t]).as_deref(),
                Some(*want),
                "{name}{way}, block alone"
            );
        }
    }
}

/// No case merges cleanly, either way round: the import block alone and,
/// with `whole`, the whole file.
fn assert_conflict(lang: Language, whole: bool, cases: &[Conflict]) {
    let mut clean = Vec::new();
    for (name, b, o, t) in cases {
        for (way, o, t) in [("", o, t), (", swapped", t, o)] {
            if let Some(text) = merge(lang, b, o, t).filter(|_| whole) {
                clean.push(format!("{name}{way}: {text}"));
            }
            if let Some(text) = merge_block(lang, [b, o, t]) {
                clean.push(format!("{name}{way}, block alone: {text}"));
            }
        }
    }
    assert!(clean.is_empty(), "{}", clean.join("\n"));
}

#[test]
fn fixture_merges_both_ways() {
    let base = include_str!("../../../tests/fixtures/ts_import_names_both_edit/base.ts");
    let ours = include_str!("../../../tests/fixtures/ts_import_names_both_edit/ours.ts");
    let theirs = include_str!("../../../tests/fixtures/ts_import_names_both_edit/theirs.ts");
    let want = include_str!("../../../tests/fixtures/ts_import_names_both_edit/expected.ts");
    assert_eq!(merge(TS, base, ours, theirs).as_deref(), Some(want));
    assert_eq!(merge(TS, base, theirs, ours).as_deref(), Some(want));
}

/// Each followed by `TAIL`.
#[rustfmt::skip]
const CLEAN: &[Clean] = &[
    ("both add a name",
     "import { b } from \"./m\";\n",
     "import { a, b } from \"./m\";\n",
     "import { b, c } from \"./m\";\n",
     "import { a, b, c } from \"./m\";\n"),
    ("one adds, the other drops",
     "import { a, b } from \"./m\";\n",
     "import { a, b, c } from \"./m\";\n",
     "import { b } from \"./m\";\n",
     "import { b, c } from \"./m\";\n"),
    ("each drops a name",
     "import { a, b, c } from \"./m\";\n",
     "import { b, c } from \"./m\";\n",
     "import { a, b } from \"./m\";\n",
     "import { b } from \"./m\";\n"),
    ("both add one same name and one of their own",
     "import { a } from \"./m\";\n",
     "import { a, both, x } from \"./m\";\n",
     "import { a, both, y } from \"./m\";\n",
     "import { a, both, x, y } from \"./m\";\n"),
    ("type and as names",
     "import { a } from \"./m\";\n",
     "import { a, type T, type U as V } from \"./m\";\n",
     "import { a, b as c } from \"./m\";\n",
     "import { a, b as c, type T, type U as V } from \"./m\";\n"),
    ("import type",
     "import type { A } from \"./m\";\n",
     "import type { A, B } from \"./m\";\n",
     "import type { A, C } from \"./m\";\n",
     "import type { A, B, C } from \"./m\";\n"),
    ("a default import beside the names",
     "import d, { a } from './m'\n",
     "import d, { a, b } from './m'\n",
     "import d, { a, c } from './m'\n",
     "import d, { a, b, c } from './m'\n"),
    ("no padding",
     "import {a} from \"./m\";\n",
     "import {a, b} from \"./m\";\n",
     "import {a, c} from \"./m\";\n",
     "import {a, b, c} from \"./m\";\n"),
    ("one name per line, trailing comma",
     "import {\n  a,\n  d,\n} from \"./m\";\n",
     "import {\n  a,\n  b,\n  d,\n} from \"./m\";\n",
     "import {\n  a,\n  c,\n  d,\n} from \"./m\";\n",
     "import {\n  a,\n  b,\n  c,\n  d,\n} from \"./m\";\n"),
    ("one name per line, no trailing comma",
     "import {\n    a\n} from \"./m\";\n",
     "import {\n    a,\n    b\n} from \"./m\";\n",
     "import {\n    a,\n    c\n} from \"./m\";\n",
     "import {\n    a,\n    b,\n    c\n} from \"./m\";\n"),
    ("one line against one name per line",
     "import { a } from \"./m\";\n",
     "import { a, b } from \"./m\";\n",
     "import {\n  a,\n  c,\n} from \"./m\";\n",
     "import {\n  a,\n  b,\n  c,\n} from \"./m\";\n"),
    ("CRLF",
     "import {\r\n  a,\r\n} from \"./m\";\r\n",
     "import {\r\n  a,\r\n  b,\r\n} from \"./m\";\r\n",
     "import {\r\n  a,\r\n  c,\r\n} from \"./m\";\r\n",
     "import {\r\n  a,\r\n  b,\r\n  c,\r\n} from \"./m\";\r\n"),
    ("sorted without regard to case",
     "import { a, D } from \"./m\";\n",
     "import { a, B, D } from \"./m\";\n",
     "import { a, c, D } from \"./m\";\n",
     "import { a, B, c, D } from \"./m\";\n"),
    ("one side aliases an unused name",
     "import { a, b } from \"./m\";\n",
     "import { a as x, b } from \"./m\";\n",
     "import { a, b, c } from \"./m\";\n",
     "import { a as x, b, c } from \"./m\";\n"),
    ("a name moved to another module",
     "import { a, b } from \"./m\";\n",
     "import { b } from \"./m\";\nimport { a } from \"./n\";\n",
     "import { a, b, c } from \"./m\";\n",
     "import { b, c } from \"./m\";\nimport { a } from \"./n\";\n"),
];

#[test]
fn names_merge_as_a_set() {
    assert_clean(TS, TAIL, CLEAN);
}

/// An unsorted list keeps ours' order; theirs' names follow the name before
/// them in theirs.
#[test]
fn unsorted_names_keep_their_place() {
    let base = format!("import {{ z, a, m }} from \"./m\";\n{TAIL}");
    let ours = format!("import {{ z, x, a, m }} from \"./m\";\n{TAIL}");
    let theirs = format!("import {{ k, z, y, a, m, b }} from \"./m\";\n{TAIL}");
    assert_eq!(
        merge(TS, &base, &ours, &theirs),
        Some(format!(
            "import {{ k, z, x, y, a, m, b }} from \"./m\";\n{TAIL}"
        ))
    );
    assert_eq!(
        merge(TS, &base, &theirs, &ours),
        Some(format!(
            "import {{ k, z, y, x, a, m, b }} from \"./m\";\n{TAIL}"
        ))
    );
}

#[rustfmt::skip]
const CONFLICT: &[Conflict] = &[
    // A dropped name is still used.
    ("dropped name used in the other side's new code",
     "import { a, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function g() {\n  return b();\n}\n"),
    ("dropped name used in the dropping side's own code",
     "import { a, b } from \"./m\";\n\nexport const k = b;\n",
     "import { a } from \"./m\";\n\nexport const k = b;\n",
     "import { a, b, c } from \"./m\";\n\nexport const k = b;\n"),
    ("dropped name spread in new code",
     "import { a, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport const all = [...b];\n"),
    ("dropped name used in a line the other side moved",
     "import { a, b } from \"./m\";\n\nexport function f() {\n  log(b);\n  return 1;\n}\n",
     "import { a } from \"./m\";\n\nexport function f() {\n  return 1;\n}\n",
     "import { a, b, c } from \"./m\";\n\nexport function f() {\n  return 1;\n}\n\nexport function g() {\n  log(b);\n}\n"),
    // A name would be bound twice.
    ("one name imported from two modules",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, X } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, c } from \"./m\";\nimport { X } from \"./n\";\n\nexport const k = 1;\n"),
    ("added name declared as a function",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, X } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, c } from \"./m\";\n\nexport const k = 1;\n\nfunction X() {\n  return 2;\n}\n"),
    ("added name declared as a constant",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, X } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, c } from \"./m\";\n\nexport const k = 1;\n\nconst X = 2;\n"),
    ("two names under one alias",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, A as X } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, B as X } from \"./m\";\n\nexport const k = 1;\n"),
    // One name bound two ways.
    ("one name aliased two ways",
     "import { A, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as Y, b } from \"./m\";\n\nexport const k = 1;\n"),
    ("one new name aliased two ways",
     "import { b } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as Y, b } from \"./m\";\n\nexport const k = 1;\n"),
    ("one new name as a type and as a value",
     "import { b } from \"./m\";\n\nexport const k = 1;\n",
     "import { type N, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { N, b } from \"./m\";\n\nexport const k = 1;\n"),
    ("a local rebound while the other side adds a use",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { B as X, b, d } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport const y = X;\n"),
    // One side replaces `f` and keeps its body line, which a line diff then
    // calls unchanged: the use is new code all the same.
    ("a local rebound, used in a kept line of a replaced function",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { B as X, b, e } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  log(X);\n}\n"),
    ("a local rebound while its function stays on that side",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { B as X, b, e } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  log(X);\n}\n"),
    ("a local rebound, used in a kept line of an edited function",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { B as X, b, e } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function f(x: number) {\n  log(X);\n}\n"),
    ("a plain name rebound, used in a kept line",
     "import { X, b } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { B as X, b, e } from \"./m\";\n\nexport const k = 1;\n",
     "import { X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  log(X);\n}\n"),
    ("a rebind with a drop, used in a kept line",
     "import { A as X, b, d } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import { B as X, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as X, b, c, d } from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  log(X);\n}\n"),
    ("a multi-line rebind, used in a kept line",
     "import {\n  A as X,\n  b,\n} from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(X);\n}\n",
     "import {\n  B as X,\n  b,\n  e,\n} from \"./m\";\n\nexport const k = 1;\n",
     "import {\n  A as X,\n  b,\n  c,\n} from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  log(X);\n}\n"),
    ("a value made a type, constructed in a kept line",
     "import { N, b } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  new N();\n}\n",
     "import { type N, b, e } from \"./m\";\n\nexport const k = 1;\n",
     "import { N, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  new N();\n}\n"),
    ("a dropped name used in a kept line of a replaced function",
     "import { a, b } from \"./m\";\n\nexport const k = 1;\n\nexport function f() {\n  log(b);\n}\n",
     "import { a, e } from \"./m\";\n\nexport const k = 1;\n",
     "import { a, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport function g(x: number, y: string) {\n  log(b);\n}\n"),
    ("a local rebound, used in a kept line of a replaced method",
     "import { A as X, b } from \"./m\";\n\nexport class K {\n  f() {\n    log(X);\n  }\n\n  z() {}\n}\n",
     "import { B as X, b, e } from \"./m\";\n\nexport class K {\n  z() {}\n}\n",
     "import { A as X, b, c } from \"./m\";\n\nexport class K {\n  g(x: number, y: string) {\n    log(X);\n  }\n\n  z() {}\n}\n"),
    ("a local rebound, used in a kept line of a replaced statement",
     "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n\nif (k) {\n  log(X);\n}\n",
     "import { B as X, b, e } from \"./m\";\n\nexport const k = 1;\n",
     "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nfor (const i of [1, 2]) {\n  log(X);\n}\n"),
    // Not understood, or not one edit of a list.
    ("a comment between the braces",
     "import {\n  a, // why\n} from \"./m\";\n\nexport const k = 1;\n",
     "import {\n  a, // why\n  b,\n} from \"./m\";\n\nexport const k = 1;\n",
     "import {\n  a, // why\n  c,\n} from \"./m\";\n\nexport const k = 1;\n"),
    ("a string-literal name",
     "import { \"x-y\" as a } from \"./m\";\n\nexport const k = 1;\n",
     "import { \"x-y\" as a, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { \"x-y\" as a, c } from \"./m\";\n\nexport const k = 1;\n"),
    ("different default imports",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import d, { a } from \"./m\";\n\nexport const k = 1;\n",
     "import e, { a } from \"./m\";\n\nexport const k = 1;\n"),
    ("every name dropped",
     "import { a, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { a } from \"./m\";\n\nexport const k = 1;\n",
     "import { b } from \"./m\";\n\nexport const k = 1;\n"),
    ("one name replaced by two different ones",
     "import { A, b } from \"./m\";\n\nexport const k = 1;\n",
     "import { b, x } from \"./m\";\n\nexport const k = 1;\n",
     "import { b, y } from \"./m\";\n\nexport const k = 1;\n"),
    ("several names per line",
     "import {\n  a, b,\n} from \"./m\";\n\nexport const k = 1;\n",
     "import {\n  a, b, c,\n} from \"./m\";\n\nexport const k = 1;\n",
     "import {\n  a, b, d,\n} from \"./m\";\n\nexport const k = 1;\n"),
];

#[test]
fn doubtful_names_stay_a_conflict() {
    assert_conflict(TS, true, CONFLICT);
}

/// Both sides add the statement; base has none. Each followed by `TAIL`.
#[rustfmt::skip]
const ADDED_CLEAN: &[Clean] = &[
    ("each adds a name",
     "import z from \"./z\";\n",
     "import z from \"./z\";\nimport { a } from \"./m\";\n",
     "import z from \"./z\";\nimport { b } from \"./m\";\n",
     "import z from \"./z\";\nimport { a, b } from \"./m\";\n"),
    ("a shared name",
     "import z from \"./z\";\n",
     "import z from \"./z\";\nimport { a, both } from \"./m\";\n",
     "import z from \"./z\";\nimport { both, c } from \"./m\";\n",
     "import z from \"./z\";\nimport { a, both, c } from \"./m\";\n"),
    ("type and as names",
     "import z from \"./z\";\n",
     "import z from \"./z\";\nimport { type T } from \"./m\";\n",
     "import z from \"./z\";\nimport { a as b } from \"./m\";\n",
     "import z from \"./z\";\nimport { type T, a as b } from \"./m\";\n"),
    ("import type",
     "import z from \"./z\";\n",
     "import z from \"./z\";\nimport type { A } from \"./m\";\n",
     "import z from \"./z\";\nimport type { B } from \"./m\";\n",
     "import z from \"./z\";\nimport type { A, B } from \"./m\";\n"),
    ("the same default import",
     "import z from \"./z\";\n",
     "import z from \"./z\";\nimport d, { a } from \"./m\";\n",
     "import z from \"./z\";\nimport d, { b } from \"./m\";\n",
     "import z from \"./z\";\nimport d, { a, b } from \"./m\";\n"),
    ("one line against one name per line",
     "import z from \"./z\";\n",
     "import z from \"./z\";\nimport { a } from \"./m\";\n",
     "import z from \"./z\";\nimport {\n  b,\n} from \"./m\";\n",
     "import z from \"./z\";\nimport {\n  a,\n  b,\n} from \"./m\";\n"),
    ("CRLF",
     "import z from \"./z\";\r\n",
     "import z from \"./z\";\r\nimport {\r\n  a,\r\n} from \"./m\";\r\n",
     "import z from \"./z\";\r\nimport {\r\n  b,\r\n} from \"./m\";\r\n",
     "import z from \"./z\";\r\nimport {\r\n  a,\r\n  b,\r\n} from \"./m\";\r\n"),
    ("no imports in base",
     "",
     "import { a } from \"./m\";\n",
     "import { b } from \"./m\";\n",
     "import { a, b } from \"./m\";\n"),
    ("a default import moved to the added names",
     "import X from \"./old\";\n",
     "import { X } from \"./m\";\n",
     "import X from \"./old\";\nimport { c } from \"./m\";\n",
     "import { X, c } from \"./m\";\n"),
];

#[test]
fn names_of_an_added_statement_merge_as_a_set() {
    assert_clean(TS, TAIL, ADDED_CLEAN);
}

#[test]
fn names_of_an_added_statement_merge_in_js_and_tsx() {
    let (_, base, ours, theirs, want) = ADDED_CLEAN[0];
    for lang in [Language::JavaScript, Language::Tsx] {
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            assert_eq!(merge_block(lang, [base, o, t]).as_deref(), Some(want));
        }
    }
}

/// (ours, theirs, merged) after one shared import: the result follows ours'
/// order, so each direction has its own text.
#[test]
fn added_statements_follow_ours_order() {
    #[rustfmt::skip]
    let cases = [
        // The same names in another order.
        ("import { a, b } from \"./m\";\n",
         "import { b, a } from \"./m\";\n",
         "import { a, b } from \"./m\";\n"),
        ("import { b, a } from \"./m\";\n",
         "import { a, b } from \"./m\";\n",
         "import { b, a } from \"./m\";\n"),
        // Each side also adds a module of its own.
        ("import { a } from \"./m\";\nimport p from \"./p\";\n",
         "import { b } from \"./m\";\nimport q from \"./q\";\n",
         "import { a, b } from \"./m\";\nimport p from \"./p\";\nimport q from \"./q\";\n"),
        ("import { b } from \"./m\";\nimport q from \"./q\";\n",
         "import { a } from \"./m\";\nimport p from \"./p\";\n",
         "import { a, b } from \"./m\";\nimport q from \"./q\";\nimport p from \"./p\";\n"),
    ];
    let file = |added: &str| format!("import z from \"./z\";\n{added}{TAIL}");
    for (ours, theirs, want) in cases {
        let merged = merge(TS, &file(""), &file(ours), &file(theirs));
        assert_eq!(merged, Some(file(want)), "{ours}{theirs}");
    }
}

/// Both sides add the statement at the same spot; base has none.
#[rustfmt::skip]
const ADDED_CONFLICT: &[Conflict] = &[
    ("one name aliased two ways",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { A as X } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { A as Y } from \"./m\";\n\nexport const k = 1;\n"),
    ("two names under one alias",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { A as X } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { B as X } from \"./m\";\n\nexport const k = 1;\n"),
    ("a type and a value",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { type N } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { N } from \"./m\";\n\nexport const k = 1;\n"),
    ("one name from two modules",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { X } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { c } from \"./m\";\nimport { X } from \"./n\";\n\nexport const k = 1;\n"),
    ("added name declared as a function",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { X } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { c } from \"./m\";\n\nexport const k = 1;\n\nfunction X() {\n  return 2;\n}\n"),
    ("added name declared as a constant",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { X } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { c } from \"./m\";\n\nexport const k = 1;\n\nconst X = 2;\n"),
    ("a moved name used in the other side's new code",
     "import X from \"./old\";\n\nexport const k = 1;\n",
     "import { X } from \"./m\";\n\nexport const k = 1;\n",
     "import X from \"./old\";\nimport { c } from \"./m\";\n\nexport const k = 1;\n\nexport const y = X;\n"),
    ("a default import on one side",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport d, { a } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { b } from \"./m\";\n\nexport const k = 1;\n"),
    ("different default imports",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport d, { a } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport e, { b } from \"./m\";\n\nexport const k = 1;\n"),
    ("a namespace against names",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport * as ns from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { a } from \"./m\";\n\nexport const k = 1;\n"),
    ("a default import against names",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport d from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { a } from \"./m\";\n\nexport const k = 1;\n"),
    ("a comment between the braces",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport {\n  a, // why\n} from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport {\n  b,\n} from \"./m\";\n\nexport const k = 1;\n"),
    ("a semicolon on one side",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { a } from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { b } from \"./m\"\n\nexport const k = 1;\n"),
    ("no names on one side",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport {} from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport { a } from \"./m\";\n\nexport const k = 1;\n"),
    ("several names per line",
     "import z from \"./z\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport {\n  a, b,\n} from \"./m\";\n\nexport const k = 1;\n",
     "import z from \"./z\";\nimport {\n  c,\n} from \"./m\";\n\nexport const k = 1;\n"),
];

#[test]
fn doubtful_added_statements_stay_a_conflict() {
    assert_conflict(TS, true, ADDED_CONFLICT);
}

/// A new code line can read just like a line of the multi-line import: it is
/// still a use of the dropped name. Git merges these imports cleanly by
/// itself, so only the set merge is asked.
#[test]
fn use_that_reads_like_an_import_line() {
    let base = "import {\n  a,\n  b,\n} from \"./m\";\n\nexport const k = 1;\n";
    let ours = "import {\n  a,\n} from \"./m\";\n\nexport const k = 1;\n";
    let theirs =
        "import {\n  a,\n  b,\n  c,\n} from \"./m\";\n\nexport const k = 1;\n\nexport const l = [\n  b,\n];\n";
    assert_eq!(merge_block(TS, [base, ours, theirs]), None);
    assert_eq!(merge_block(TS, [base, theirs, ours]), None);
    // Without that code the same imports merge.
    let theirs = theirs.replace("  b,\n];", "];");
    assert_eq!(
        merge_block(TS, [base, ours, &theirs]).as_deref(),
        Some("import {\n  a,\n  c,\n} from \"./m\";\n")
    );
}

/// One side drops a whole multi-line import statement, the other adds code
/// with a line that reads just like a line of it: still a use.
#[test]
fn use_that_reads_like_a_line_of_a_dropped_statement() {
    let base =
        "import { a } from \"./a\";\nimport {\n  b,\n} from \"./b\";\n\nexport const k = 1;\n";
    let ours = base.replace("import {\n  b,\n} from \"./b\";\n", "");
    let mut clean = Vec::new();
    for code in ["\nexport const l = [\n  b,\n];\n", "\nlog(\n  b,\n);\n"] {
        let theirs = base.replace(
            "} from \"./b\";\n",
            "} from \"./b\";\nimport { c } from \"./c\";\n",
        ) + code;
        for (way, o, t) in [("", &ours, &theirs), (", swapped", &theirs, &ours)] {
            if let Some(text) = merge_block(TS, [base, o, t]) {
                clean.push(format!("{code:?}{way}, block alone: {text}"));
            }
            if let Some(text) = merge(TS, base, o, t) {
                clean.push(format!("{code:?}{way}: {text}"));
            }
        }
    }
    assert!(clean.is_empty(), "{}", clean.join("\n"));
}

/// The dropped statement's own lines are not uses, nor is a code line that
/// reads like one of them but was there in base.
#[test]
fn lines_of_a_dropped_statement_are_not_uses() {
    let want = Some("import { a } from \"./a\";\nimport { c } from \"./c\";\n");
    let imports = "import { a } from \"./a\";\nimport {\n  b,\n} from \"./b\";\n";
    let dropped = "import { a } from \"./a\";\n";
    let added = format!("{imports}import {{ c }} from \"./c\";\n");
    let code = "\nexport const k = 1;\n";
    let empty = "\nexport const l = [\n];\n";
    let array = "\nexport const l = [\n  b,\n];\n";
    // (the code after the imports in base, ours and theirs)
    for (b, o, t) in [
        (code.to_string(), code, format!("{code}{empty}")),
        (format!("{code}{array}"), code, format!("{code}{array}")),
    ] {
        let base = format!("{imports}{b}");
        let ours = format!("{dropped}{o}");
        let theirs = format!("{added}{t}");
        assert_eq!(merge_block(TS, [&base, &ours, &theirs]).as_deref(), want);
        assert_eq!(merge_block(TS, [&base, &theirs, &ours]).as_deref(), want);
    }
}

/// The same for a parenthesized Python import.
#[test]
fn python_use_that_reads_like_a_line_of_a_dropped_statement() {
    let base = "import a\nfrom m import (\n    b,\n)\n";
    let ours = "import a\n";
    let theirs = format!("{base}import c\n");
    let file = format!("{theirs}\nprint(\n    b,\n)\n");
    let py = Language::Python;
    assert_eq!(
        merge_imports(py, base, ours, &theirs, [base, ours, &file]),
        None
    );
    assert_eq!(
        merge_imports(py, base, &theirs, ours, [base, &file, ours]),
        None
    );
    // Without that code the same imports merge.
    assert_eq!(
        merge_imports(py, base, ours, &theirs, [base, ours, &theirs]).as_deref(),
        Some("import a\nimport c\n")
    );
}

/// One side points a local at another name, the other uses it in new code.
/// The names merge refuses. The token merge in `merge/same_statement.rs` used
/// to join the two edits anyway; `merge.rs` no longer asks it about imports.
/// `import_rebind.rs` covers the whole files.
#[test]
fn rebound_local_is_refused() {
    let base = "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n";
    let ours = "import { B as X, b } from \"./m\";\n\nexport const k = 1;\n";
    let theirs =
        "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport const y = X;\n";
    assert_eq!(merge_block(TS, [base, ours, theirs]), None);
    assert_eq!(merge_block(TS, [base, theirs, ours]), None);
}

/// Code appended below base's last line does not make that line new code.
#[test]
fn unchanged_last_line_is_not_new_code() {
    let base = "import { A as X, b } from \"./m\";\n\nexport const k = X;\n";
    let ours = "import { B as X, b } from \"./m\";\n\nexport const k = X;\n";
    let theirs =
        "import { A as X, b, c } from \"./m\";\n\nexport const k = X;\n\nexport const y = c;\n";
    let want = Some("import { B as X, b, c } from \"./m\";\n");
    assert_eq!(merge_block(TS, [base, ours, theirs]).as_deref(), want);
    assert_eq!(merge_block(TS, [base, theirs, ours]).as_deref(), want);
}

/// The side that drops a name removes its use, while the other edits another
/// line of the same function: that function is not new code.
#[test]
fn dropped_name_unused_after_its_side_edits_a_shared_function() {
    let base = "import { a, b } from \"./m\";\n\nexport function f() {\n  log(b);\n  one();\n  two();\n  three();\n  return a;\n}\n";
    let ours = base.replace("a, b }", "a }").replace("  log(b);\n", "");
    let theirs = base
        .replace("a, b }", "a, b, c }")
        .replace("return a;", "return c(a);");
    let want = theirs
        .replace("a, b, c }", "a, c }")
        .replace("  log(b);\n", "");
    assert_eq!(
        merge(TS, base, &ours, &theirs).as_deref(),
        Some(want.as_str())
    );
    assert_eq!(
        merge(TS, base, &theirs, &ours).as_deref(),
        Some(want.as_str())
    );
}

/// A local rebound by the side that owns every use left of it still merges.
#[test]
fn rebound_local_merges_beside_unrelated_code() {
    let base = "import { A as X, b } from \"./m\";\n\nexport function f() {\n  log(X);\n}\n\nexport const k = 1;\n";
    let ours = base.replace("A as X, b", "B as X, b, e");
    let theirs = base
        .replace("A as X, b", "A as X, b, c")
        .replace("k = 1", "k = c");
    let want = theirs.replace("A as X, b, c", "B as X, b, c, e");
    assert_eq!(
        merge(TS, base, &ours, &theirs).as_deref(),
        Some(want.as_str())
    );
    assert_eq!(
        merge(TS, base, &theirs, &ours).as_deref(),
        Some(want.as_str())
    );
}

/// Each followed by `PY_TAIL`.
#[rustfmt::skip]
const PY_CLEAN: &[Clean] = &[
    ("both add a name",
     "from m import b\n",
     "from m import a, b\n",
     "from m import b, c\n",
     "from m import a, b, c\n"),
    ("one adds, the other drops",
     "from m import a, b\n",
     "from m import a, b, c\n",
     "from m import b\n",
     "from m import b, c\n"),
    ("each drops a name",
     "from m import a, b, c\n",
     "from m import b, c\n",
     "from m import a, b\n",
     "from m import b\n"),
    ("both add one same name and one of their own",
     "from m import a\n",
     "from m import a, both, x\n",
     "from m import a, both, y\n",
     "from m import a, both, x, y\n"),
    ("as names",
     "from m import a\n",
     "from m import a, b as c\n",
     "from m import a, d as e\n",
     "from m import a, b as c, d as e\n"),
    ("a relative module",
     "from . import a\n",
     "from . import a, b\n",
     "from . import a, c\n",
     "from . import a, b, c\n"),
    ("a parent module",
     "from ..p.q import a\n",
     "from ..p.q import a, b\n",
     "from ..p.q import a, c\n",
     "from ..p.q import a, b, c\n"),
    ("a module whose name starts with import",
     "from importlib import x\n",
     "from importlib import w, x\n",
     "from importlib import x, y\n",
     "from importlib import w, x, y\n"),
    ("the same comment on every side",
     "from m import a  # noqa: F401 (x)\n",
     "from m import a, b  # noqa: F401 (x)\n",
     "from m import a, c  # noqa: F401 (x)\n",
     "from m import a, b, c  # noqa: F401 (x)\n"),
    ("one line in parentheses",
     "from m import (a)\n",
     "from m import (a, b)\n",
     "from m import (a, c)\n",
     "from m import (a, b, c)\n"),
    ("no space before the parenthesis",
     "from m import(a)  # why (x)\n",
     "from m import(a, b)  # why (x)\n",
     "from m import(a, c)  # why (x)\n",
     "from m import(a, b, c)  # why (x)\n"),
    ("one name per line, trailing comma",
     "from m import (\n    a,\n    d,\n)\n",
     "from m import (\n    a,\n    b,\n    d,\n)\n",
     "from m import (\n    a,\n    c,\n    d,\n)\n",
     "from m import (\n    a,\n    b,\n    c,\n    d,\n)\n"),
    ("one name per line, no trailing comma",
     "from m import (\n    a\n)\n",
     "from m import (\n    a,\n    b\n)\n",
     "from m import (\n    a,\n    c\n)\n",
     "from m import (\n    a,\n    b,\n    c\n)\n"),
    ("CRLF, one name per line",
     "from m import (\r\n    a,\r\n)\r\n",
     "from m import (\r\n    a,\r\n    b,\r\n)\r\n",
     "from m import (\r\n    a,\r\n    c,\r\n)\r\n",
     "from m import (\r\n    a,\r\n    b,\r\n    c,\r\n)\r\n"),
    ("CRLF, one line",
     "from m import a\r\n",
     "from m import a, b\r\n",
     "from m import a, c\r\n",
     "from m import a, b, c\r\n"),
    ("one line against one name per line",
     "from m import a\n",
     "from m import a, b\n",
     "from m import (\n    a,\n    c,\n)\n",
     "from m import (\n    a,\n    b,\n    c,\n)\n"),
    ("sorted without regard to case",
     "from m import a, D\n",
     "from m import a, B, D\n",
     "from m import a, c, D\n",
     "from m import a, B, c, D\n"),
    ("one side aliases an unused name",
     "from m import a, b\n",
     "from m import a as x, b\n",
     "from m import a, b, c\n",
     "from m import a as x, b, c\n"),
    ("a name moved to another module",
     "from m import a, b\n",
     "from m import b\nfrom n import a\n",
     "from m import a, b, c\n",
     "from m import b, c\nfrom n import a\n"),
];

#[test]
fn python_names_merge_as_a_set() {
    assert_clean(PY, PY_TAIL, PY_CLEAN);
}

/// As in `unsorted_names_keep_their_place`.
#[test]
fn unsorted_python_names_keep_their_place() {
    let [base, ours, theirs, forward, reverse] = [
        "z, a, m",
        "z, x, a, m",
        "k, z, y, a, m, b",
        "k, z, x, y, a, m, b",
        "k, z, y, x, a, m, b",
    ]
    .map(|names| format!("from m import {names}\n{PY_TAIL}"));
    assert_eq!(merge(PY, &base, &ours, &theirs), Some(forward));
    assert_eq!(merge(PY, &base, &theirs, &ours), Some(reverse));
}

#[rustfmt::skip]
const PY_CONFLICT: &[Conflict] = &[
    // A dropped name is still used.
    ("dropped name used in the other side's new code",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b, c\n\n\nK = 1\n\n\ndef g():\n    return b()\n"),
    ("dropped name used in the dropping side's own code",
     "from m import a, b\n\n\nK = b\n",
     "from m import a\n\n\nK = b\n",
     "from m import a, b, c\n\n\nK = b\n"),
    ("dropped name exported in __all__",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b, c\n\n\nK = 1\n\n__all__ = [\"b\"]\n"),
    ("dropped name used in an f-string",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b, c\n\n\nK = 1\n\n\ndef g():\n    return f\"{b}\"\n"),
    // A name would be bound twice.
    ("one name imported from two modules",
     "from m import a\n\n\nK = 1\n",
     "from m import a, X\n\n\nK = 1\n",
     "from m import a, c\nfrom n import X\n\n\nK = 1\n"),
    ("a name that is also a package",
     "from m import a\n\n\nK = 1\n",
     "from m import a, os\n\n\nK = 1\n",
     "from m import a, c\nimport os.path\n\n\nK = 1\n"),
    ("added name declared as a function",
     "from m import a\n\n\nK = 1\n",
     "from m import a, X\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\n\ndef X():\n    return 2\n"),
    ("added name declared as a constant",
     "from m import a\n\n\nK = 1\n",
     "from m import a, X\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\nX = 2\n"),
    ("two names under one alias",
     "from m import a\n\n\nK = 1\n",
     "from m import a, A as X\n\n\nK = 1\n",
     "from m import a, B as X\n\n\nK = 1\n"),
    // One name bound two ways.
    ("one name aliased two ways",
     "from m import A, b\n\n\nK = 1\n",
     "from m import A as X, b\n\n\nK = 1\n",
     "from m import A as Y, b\n\n\nK = 1\n"),
    ("one new name aliased two ways",
     "from m import b\n\n\nK = 1\n",
     "from m import A as X, b\n\n\nK = 1\n",
     "from m import A as Y, b\n\n\nK = 1\n"),
    ("a local rebound while the other side adds a use",
     "from m import A as X, b\n\n\nK = 1\n",
     "from m import B as X, b, d\n\n\nK = 1\n",
     "from m import A as X, b, c\n\n\nK = 1\n\nY = X\n"),
    ("a local rebound in parentheses while the other side adds a use",
     "from m import (\n    A as X,\n    b,\n)\n\n\nK = 1\n",
     "from m import (\n    B as X,\n    b,\n    e,\n)\n\n\nK = 1\n",
     "from m import (\n    A as X,\n    b,\n    c,\n)\n\n\nK = 1\n\nY = X\n"),
    ("a local rebound, used in a kept line of a replaced function",
     "from m import A as X, b\n\n\nK = 1\n\n\ndef f():\n    log(X)\n",
     "from m import B as X, b, e\n\n\nK = 1\n",
     "from m import A as X, b, c\n\n\nK = 1\n\n\ndef g(x, y):\n    log(X)\n"),
    ("a builtin shadowed while the other side adds a call to it",
     "from m import a\n\n\nK = 1\n",
     "from m import a, open\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\n\ndef g():\n    return open(\"f\")\n"),
    // Not understood, or not one edit of a list.
    ("a comment between the parentheses",
     "from m import (\n    a,  # why (x)\n)\n\n\nK = 1\n",
     "from m import (\n    a,  # why (x)\n    b,\n)\n\n\nK = 1\n",
     "from m import (\n    a,  # why (x)\n    c,\n)\n\n\nK = 1\n"),
    ("a backslash continuation",
     "from m import a, \\\n    z\n\n\nK = 1\n",
     "from m import a, \\\n    b, z\n\n\nK = 1\n",
     "from m import a, \\\n    c, z\n\n\nK = 1\n"),
    ("a trailing semicolon",
     "from m import a;\n\n\nK = 1\n",
     "from m import a, b;\n\n\nK = 1\n",
     "from m import a, c;\n\n\nK = 1\n"),
    ("a second statement on the line",
     "from m import a; k = 1\n\n\nK = 1\n",
     "from m import a, b; k = 1\n\n\nK = 1\n",
     "from m import a, c; k = 1\n\n\nK = 1\n"),
    ("a star on one side",
     "from m import a\n\n\nK = 1\n",
     "from m import *\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n"),
    ("a new star import from another module",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b\nfrom n import *\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n"),
    ("a new star import in the code below",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\nif K:\n    from n import *\n"),
    ("an unchanged star import beside the names",
     "from k import *\nfrom m import a\n\n\nK = 1\n",
     "from k import *\nfrom m import a, b\n\n\nK = 1\n",
     "from k import *\nfrom m import a, c\n\n\nK = 1\n"),
    ("a new star import after a colon",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\nif K: from n import *\n"),
    ("a new star import after a semicolon",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\nx = 1; from n import *\n"),
    ("a new star import after a backslash",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n\nfrom n import \\\n    *\n"),
    ("a star import moved across the names",
     "from k import *\nfrom m import a\n\n\nK = 1\n",
     "from k import *\nfrom m import a, b\n\n\nK = 1\n",
     "from m import a, c\nfrom k import *\n\n\nK = 1\n"),
    ("different comments",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b  # noqa: F401\n\n\nK = 1\n",
     "from m import a, c  # noqa\n\n\nK = 1\n"),
    ("a comment on one side",
     "from m import a\n\n\nK = 1\n",
     "from m import a, b  # noqa\n\n\nK = 1\n",
     "from m import a, c\n\n\nK = 1\n"),
    ("several names per line",
     "from m import (\n    a, b,\n)\n\n\nK = 1\n",
     "from m import (\n    a, b, c,\n)\n\n\nK = 1\n",
     "from m import (\n    a, b, d,\n)\n\n\nK = 1\n"),
    ("a __future__ import",
     "from __future__ import annotations\n\n\nK = 1\n",
     "from __future__ import annotations, division\n\n\nK = 1\n",
     "from __future__ import annotations, generators\n\n\nK = 1\n"),
    ("a statement both sides add differently",
     "import os\n\n\nK = 1\n",
     "import os\nfrom m import a\n\n\nK = 1\n",
     "import os\nfrom m import b\n\n\nK = 1\n"),
    ("every name dropped",
     "from m import a, b\n\n\nK = 1\n",
     "from m import a\n\n\nK = 1\n",
     "from m import b\n\n\nK = 1\n"),
    ("one name replaced by two different ones",
     "from m import A, b\n\n\nK = 1\n",
     "from m import b, x\n\n\nK = 1\n",
     "from m import b, y\n\n\nK = 1\n"),
];

#[test]
fn doubtful_python_names_stay_a_conflict() {
    assert_conflict(PY, true, PY_CONFLICT);
}

/// As in `rebound_local_is_refused`: only the set merge is asked, and
/// `import_rebind.rs` covers the whole files.
#[test]
fn rebound_python_local_is_refused() {
    let base = "from m import A as X, b\n\n\nK = 1\n";
    let ours = "from m import B as X, b\n\n\nK = 1\n";
    let theirs = "from m import A as X, b, c\n\n\nK = 1\n\nY = X\n";
    assert_eq!(merge_block(PY, [base, ours, theirs]), None);
    assert_eq!(merge_block(PY, [base, theirs, ours]), None);
}

/// As in `use_that_reads_like_an_import_line`: only the set merge is asked.
#[test]
fn python_use_that_reads_like_an_import_line() {
    let base = "from m import (\n    a,\n    b,\n)\n\n\nK = 1\n";
    let ours = "from m import (\n    a,\n)\n\n\nK = 1\n";
    let theirs = "from m import (\n    a,\n    b,\n    c,\n)\n\n\nK = 1\n\nprint(\n    b,\n)\n";
    assert_eq!(merge_block(PY, [base, ours, theirs]), None);
    assert_eq!(merge_block(PY, [base, theirs, ours]), None);
    // Without that code the same imports merge.
    let theirs = theirs.replace("print(\n    b,\n)", "print()");
    let want = Some("from m import (\n    a,\n    c,\n)\n");
    assert_eq!(merge_block(PY, [base, ours, &theirs]).as_deref(), want);
    assert_eq!(merge_block(PY, [base, &theirs, ours]).as_deref(), want);
}
