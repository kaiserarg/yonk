//! One TS/JS `import { ... } from "m"` that both sides edit, merged name by
//! name (bead `yonk-ccmsd.6`). Every case runs both ways round: swapping the
//! sides must not change clean into conflict or back.

use std::path::Path;
use yonk_core::imports::merge_imports;
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

/// The whole-file merge: the text when it is clean.
fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    match merge_files(
        Path::new("a.ts"),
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
fn merge_block(files: [&str; 3]) -> Option<String> {
    let [b, o, t] = files.map(|f| {
        let end = ["\n\n", "\n\r\n"]
            .iter()
            .filter_map(|gap| f.find(gap))
            .min()
            .map_or(f.len(), |i| i + 1);
        &f[..end]
    });
    merge_imports(Language::TypeScript, b, o, t, files)
}

/// Unrelated code after the imports, which binds and uses none of the names.
const TAIL: &str = "\nexport const tail = 1;\n";

#[test]
fn fixture_merges_both_ways() {
    let base = include_str!("../../../tests/fixtures/ts_import_names_both_edit/base.ts");
    let ours = include_str!("../../../tests/fixtures/ts_import_names_both_edit/ours.ts");
    let theirs = include_str!("../../../tests/fixtures/ts_import_names_both_edit/theirs.ts");
    let want = include_str!("../../../tests/fixtures/ts_import_names_both_edit/expected.ts");
    assert_eq!(merge(base, ours, theirs).as_deref(), Some(want));
    assert_eq!(merge(base, theirs, ours).as_deref(), Some(want));
}

/// (case, base, ours, theirs, merged import block), each followed by `TAIL`.
#[rustfmt::skip]
const CLEAN: &[(&str, &str, &str, &str, &str)] = &[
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
    for (name, base, ours, theirs, want) in CLEAN {
        let tail = if base.contains('\r') {
            TAIL.replace('\n', "\r\n")
        } else {
            TAIL.to_owned()
        };
        let [b, o, t, w] = [base, ours, theirs, want].map(|s| format!("{s}{tail}"));
        assert_eq!(merge(&b, &o, &t).as_deref(), Some(w.as_str()), "{name}");
        assert_eq!(
            merge(&b, &t, &o).as_deref(),
            Some(w.as_str()),
            "{name}, swapped"
        );
    }
}

/// An unsorted list keeps ours' order; theirs' names follow the name before
/// them in theirs.
#[test]
fn unsorted_names_keep_their_place() {
    let base = format!("import {{ z, a, m }} from \"./m\";\n{TAIL}");
    let ours = format!("import {{ z, x, a, m }} from \"./m\";\n{TAIL}");
    let theirs = format!("import {{ k, z, y, a, m, b }} from \"./m\";\n{TAIL}");
    assert_eq!(
        merge(&base, &ours, &theirs),
        Some(format!(
            "import {{ k, z, x, y, a, m, b }} from \"./m\";\n{TAIL}"
        ))
    );
    assert_eq!(
        merge(&base, &theirs, &ours),
        Some(format!(
            "import {{ k, z, y, x, a, m, b }} from \"./m\";\n{TAIL}"
        ))
    );
}

/// (case, base, ours, theirs): the whole files.
#[rustfmt::skip]
const CONFLICT: &[(&str, &str, &str, &str)] = &[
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
    let mut clean = Vec::new();
    for (name, b, o, t) in CONFLICT {
        for (way, o, t) in [("", o, t), (", swapped", t, o)] {
            if let Some(text) = merge(b, o, t) {
                clean.push(format!("{name}{way}: {text}"));
            }
            if let Some(text) = merge_block([b, o, t]) {
                clean.push(format!("{name}{way}, block alone: {text}"));
            }
        }
    }
    assert!(clean.is_empty(), "{}", clean.join("\n"));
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
    assert_eq!(merge_block([base, ours, theirs]), None);
    assert_eq!(merge_block([base, theirs, ours]), None);
    // Without that code the same imports merge.
    let theirs = theirs.replace("  b,\n];", "];");
    assert_eq!(
        merge_block([base, ours, &theirs]).as_deref(),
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
            if let Some(text) = merge_block([base, o, t]) {
                clean.push(format!("{code:?}{way}, block alone: {text}"));
            }
            if let Some(text) = merge(base, o, t) {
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
        assert_eq!(merge_block([&base, &ours, &theirs]).as_deref(), want);
        assert_eq!(merge_block([&base, &theirs, &ours]).as_deref(), want);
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
/// The names merge refuses; `merge/header.rs` then reads the import as a
/// signature and merges it cleanly (as before this merge existed), so the
/// whole file is not asserted here.
#[test]
fn rebound_local_is_refused() {
    let base = "import { A as X, b } from \"./m\";\n\nexport const k = 1;\n";
    let ours = "import { B as X, b } from \"./m\";\n\nexport const k = 1;\n";
    let theirs =
        "import { A as X, b, c } from \"./m\";\n\nexport const k = 1;\n\nexport const y = X;\n";
    assert_eq!(merge_block([base, ours, theirs]), None);
    assert_eq!(merge_block([base, theirs, ours]), None);
}

/// Code appended below base's last line does not make that line new code.
#[test]
fn unchanged_last_line_is_not_new_code() {
    let base = "import { A as X, b } from \"./m\";\n\nexport const k = X;\n";
    let ours = "import { B as X, b } from \"./m\";\n\nexport const k = X;\n";
    let theirs =
        "import { A as X, b, c } from \"./m\";\n\nexport const k = X;\n\nexport const y = c;\n";
    let want = Some("import { B as X, b, c } from \"./m\";\n");
    assert_eq!(merge_block([base, ours, theirs]).as_deref(), want);
    assert_eq!(merge_block([base, theirs, ours]).as_deref(), want);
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
    assert_eq!(merge(base, &ours, &theirs).as_deref(), Some(want.as_str()));
    assert_eq!(merge(base, &theirs, &ours).as_deref(), Some(want.as_str()));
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
    assert_eq!(merge(base, &ours, &theirs).as_deref(), Some(want.as_str()));
    assert_eq!(merge(base, &theirs, &ours).as_deref(), Some(want.as_str()));
}
