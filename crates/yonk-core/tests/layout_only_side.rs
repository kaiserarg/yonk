//! Bead yonk-ccmsd.10: a side that only changed blank lines or indentation
//! inside a region the other side rewrote gives way to the rewrite
//! (`yield_layout` in `merge/whitespace.rs`). In Python only blank lines
//! outside strings do (bead yonk-8v4xz). Everything else stays a
//! conflict. Every case runs with the sides both ways round.
use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// Merge both ways round: the status must be the same, and so must the text
/// of a clean merge, since one side is layout only.
fn both_ways(name: &str, path: &str, b: &str, layout: &str, edit: &str) -> Option<String> {
    let one = merge(path, b, layout, edit);
    let two = merge(path, b, edit, layout);
    assert_eq!(one, two, "{name} ({path}): sides swapped");
    one
}

struct Case {
    name: &'static str,
    paths: &'static [&'static str],
    base: &'static str,
    layout: &'static str,
    edit: &'static str,
}

const JS: &[&str] = &["x.ts", "x.js"];
const PY: &[&str] = &["x.py"];
/// TypeScript only: a `<` there may be a generic (bead yonk-todgi).
const TS: &[&str] = &["x.ts", "x.mts"];

#[test]
fn layout_side_gives_way_to_the_rewrite() {
    let cases = [
        Case {
            name: "blank line removed inside the rewritten region",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "Go, blank line removed",
            paths: &["x.go"],
            base: "package p\n\nfunc run(o Options) error {\n\tcheckFormat(o)\n\n\n\tcheckSilent(o)\n\treturn start(o)\n}\n",
            layout: "package p\n\nfunc run(o Options) error {\n\tcheckFormat(o)\n\n\tcheckSilent(o)\n\treturn start(o)\n}\n",
            edit: "package p\n\nfunc run(o Options) error {\n\tvalidateFlags(o)\n\treturn start(o)\n}\n",
        },
        Case {
            name: "blank line added inside the rewritten region",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "re-indented and a blank line removed in one hunk",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n    checkFormat(options);\n    checkSilent(options);\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "the region deleted outright",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  return start(options);\n}\n",
        },
        Case {
            name: "Python, blank line removed",
            paths: PY,
            base: "def run(o):\n    check_format(o)\n\n\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    check_format(o)\n\n    check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "Python, blank line added",
            paths: PY,
            base: "def run(o):\n    check_format(o)\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    check_format(o)\n\n    check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "Python, the region deleted outright",
            paths: PY,
            base: "def run(o):\n    check_format(o)\n\n\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    check_format(o)\n\n    check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    return start(o)\n",
        },
        Case {
            name: "Python, quotes in a comment and a hash in a string",
            paths: PY,
            base: "def run(o):\n    check(o, \"#\")  # don't\n\n\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    check(o, \"#\")  # don't\n\n    check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "Python, blank line removed after a closed docstring",
            paths: PY,
            base: "def run(o):\n    \"\"\"Run it.\n\n    Slowly.\n    \"\"\"\n\n\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    \"\"\"Run it.\n\n    Slowly.\n    \"\"\"\n\n    check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    \"\"\"Start.\"\"\"\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "generics, blank line removed",
            paths: TS,
            base: "export function run(options: Array<string>): Promise<void> {\n  checkFormat(options);\n\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options: Array<string>): Promise<void> {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            edit: "export function run(options: Array<string>): Promise<void> {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "generics, blank line added",
            paths: TS,
            base: "export function run(options: Array<string>): Promise<void> {\n  checkFormat(options);\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options: Array<string>): Promise<void> {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            edit: "export function run(options: Array<string>): Promise<void> {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "generics, the generic itself re-spaced",
            paths: TS,
            base: "export function run(o: string) {\n  const a: Array<string> = load(o);\n  return a;\n}\n",
            layout: "export function run(o: string) {\n  const a: Array< string > = load(o);\n  return a;\n}\n",
            edit: "export function run(o: string) {\n  const a: Array<string> = load(o, 1);\n  return a;\n}\n",
        },
    ];
    for c in &cases {
        for path in c.paths {
            let got = both_ways(c.name, path, c.base, c.layout, c.edit);
            assert_eq!(got.as_deref(), Some(c.edit), "{} ({path})", c.name);
        }
    }
}

#[test]
fn anything_else_stays_a_conflict() {
    let cases = [
        Case {
            name: "blank line removed inside a template literal",
            paths: JS,
            base: "export function help() {\n  const text = `usage:\n\n\n  run`;\n  return text;\n}\n",
            layout: "export function help() {\n  const text = `usage:\n\n  run`;\n  return text;\n}\n",
            edit: "export function help() {\n  const text = `flags: none`;\n  return text;\n}\n",
        },
        Case {
            name: "re-indented Python block",
            paths: &["x.py"],
            base: "def run(items):\n    for item in items:\n        handle(item)\n    finish()\n",
            layout: "def run(items):\n    for item in items:\n        handle(item)\n        finish()\n",
            edit: "def run(items):\n    for item in items:\n        handle(item, strict=True)\n    finish()\n",
        },
        Case {
            name: "blank line removed inside a Python docstring",
            paths: &["x.py"],
            base: "def run():\n    \"\"\"Run it.\n\n\n    Slowly.\n    \"\"\"\n    return 1\n",
            layout: "def run():\n    \"\"\"Run it.\n\n    Slowly.\n    \"\"\"\n    return 1\n",
            edit: "def run():\n    \"\"\"Start.\n    \"\"\"\n    return 1\n",
        },
        Case {
            name: "the layout side also changes a token in the region",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options, true);\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "a token changed apart from the blank line in the region",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n\n\n  checkSilent(options);\n  checkColor(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options);\n  checkColor(options, true);\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "the layout side wraps the region in a block",
            paths: JS,
            base: "export function run(options) {\n  checkFormat(options);\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options) {\n  if (options) {\n    checkFormat(options);\n    checkSilent(options);\n  }\n  return start(options);\n}\n",
            edit: "export function run(options) {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
        Case {
            name: "Python, blank line removed inside a \"\"\" string",
            paths: PY,
            base: "def run(o):\n    text = \"\"\"usage:\n\n\n      run\"\"\"\n    return text\n",
            layout: "def run(o):\n    text = \"\"\"usage:\n\n      run\"\"\"\n    return text\n",
            edit: "def run(o):\n    text = \"flags: none\"\n    return text\n",
        },
        Case {
            name: "Python, blank line removed inside a ''' string",
            paths: PY,
            base: "def run(o):\n    text = '''usage:\n\n\n      run'''\n    return text\n",
            layout: "def run(o):\n    text = '''usage:\n\n      run'''\n    return text\n",
            edit: "def run(o):\n    text = 'flags: none'\n    return text\n",
        },
        Case {
            name: "Python, re-indented and a blank line removed in one hunk",
            paths: PY,
            base: "def run(o):\n    if o:\n        check_format(o)\n\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    if o:\n        check_format(o)\n        check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "Python, blank line removed after a comment",
            paths: PY,
            base: "def run(o):\n    # Checks.\n\n    check_silent(o)\n    return start(o)\n",
            layout: "def run(o):\n    # Checks.\n    check_silent(o)\n    return start(o)\n",
            edit: "def run(o):\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "Python, a token also changed in the region",
            paths: PY,
            base: "def run(o):\n    check_format(o)\n\n\n    check_silent(o)\n    check_color(o)\n    return start(o)\n",
            layout: "def run(o):\n    check_format(o)\n\n    check_silent(o)\n    check_color(o, True)\n    return start(o)\n",
            edit: "def run(o):\n    validate(o)\n    return start(o)\n",
        },
        Case {
            name: "JSX text re-spaced in a .ts file (parsed as TSX)",
            paths: TS,
            base: "export function A() {\n  return (\n    <p>\n      a b\n    </p>\n  );\n}\n",
            layout: "export function A() {\n  return (\n    <p>\n      a  b\n    </p>\n  );\n}\n",
            edit: "export function A() {\n  return (\n    <p>\n      a c\n    </p>\n  );\n}\n",
        },
        Case {
            name: "generics, blank line removed inside a template literal",
            paths: TS,
            base: "export function run(options: Array<string>): Promise<void> {\n  const text = `usage:\n\n\n  run`;\n  return start(text);\n}\n",
            layout: "export function run(options: Array<string>): Promise<void> {\n  const text = `usage:\n\n  run`;\n  return start(text);\n}\n",
            edit: "export function run(options: Array<string>): Promise<void> {\n  const text = `flags: none`;\n  return start(text);\n}\n",
        },
        Case {
            name: "generics, the layout side also changes a token in the region",
            paths: TS,
            base: "export function run(options: Array<string>): Promise<void> {\n  checkFormat(options);\n\n\n  checkSilent(options);\n  return start(options);\n}\n",
            layout: "export function run(options: Array<string>): Promise<void> {\n  checkFormat(options);\n\n  checkSilent(options, true);\n  return start(options);\n}\n",
            edit: "export function run(options: Array<string>): Promise<void> {\n  validateFlags(options);\n  return start(options);\n}\n",
        },
    ];
    for c in &cases {
        for path in c.paths {
            let one = merge(path, c.base, c.layout, c.edit);
            let two = merge(path, c.base, c.edit, c.layout);
            assert_eq!(one, None, "{} ({path})", c.name);
            assert_eq!(two, None, "{} ({path}), sides swapped", c.name);
        }
    }
}
