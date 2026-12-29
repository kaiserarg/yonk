//! Append-only merge of top-level list literals (bead yonk-slg.24).

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors")
}

#[test]
fn list_append_merge() {
    let cases: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "python __all__, multi-line",
            "pkg/__init__.py",
            "__all__ = [\n    \"a\",\n    \"b\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"c\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"d\",\n    \"e\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"c\",\n    \"d\",\n    \"e\",\n]\n",
        ),
        (
            "python __all__, inline",
            "pkg/__init__.py",
            "__all__ = [\"a\", \"b\"]\n",
            "__all__ = [\"a\", \"b\", \"c\"]\n",
            "__all__ = [\"a\", \"b\", \"d\"]\n",
            "__all__ = [\"a\", \"b\", \"c\", \"d\"]\n",
        ),
        (
            "python tuple, item on both sides kept once",
            "pkg/__init__.py",
            "__all__ = (\"a\",)\n",
            "__all__ = (\"a\", \"b\", \"c\")\n",
            "__all__ = (\"a\", \"c\", \"d\")\n",
            "__all__ = (\"a\", \"b\", \"c\", \"d\")\n",
        ),
        (
            "python, longer side's layout wins",
            "pkg/__init__.py",
            "__all__ = [\"a\"]\n",
            "__all__ = [\"a\", \"b\"]\n",
            "__all__ = [\n    \"a\",\n    \"c\",\n    \"d\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"c\",\n    \"d\",\n]\n",
        ),
        (
            "ts exported array, multi-line, no trailing comma",
            "routes.ts",
            "export const ROUTES = [\n  home,\n  about\n];\n",
            "export const ROUTES = [\n  home,\n  about,\n  login\n];\n",
            "export const ROUTES = [\n  home,\n  about,\n  logout\n];\n",
            "export const ROUTES = [\n  home,\n  about,\n  login,\n  logout\n];\n",
        ),
        (
            "ts exported array, inline, as const",
            "routes.ts",
            "export const KINDS = [\"a\", \"b\"] as const;\n",
            "export const KINDS = [\"a\", \"b\", \"c\"] as const;\n",
            "export const KINDS = [\"a\", \"b\", \"d\"] as const;\n",
            "export const KINDS = [\"a\", \"b\", \"c\", \"d\"] as const;\n",
        ),
        (
            "js plugin list, multi-line with calls",
            "config.js",
            "const plugins = [\n  react(),\n];\n\nexport default { plugins };\n",
            "const plugins = [\n  react(),\n  svgr({ icon: true }),\n];\n\nexport default { plugins };\n",
            "const plugins = [\n  react(),\n  legacy(),\n];\n\nexport default { plugins };\n",
            "const plugins = [\n  react(),\n  svgr({ icon: true }),\n  legacy(),\n];\n\nexport default { plugins };\n",
        ),
        (
            "js plugin list, inline",
            "config.js",
            "export const plugins = [a()];\n",
            "export const plugins = [a(), b()];\n",
            "export const plugins = [a(), c()];\n",
            "export const plugins = [a(), b(), c()];\n",
        ),
    ];
    for (name, path, base, ours, theirs, want) in cases {
        assert_eq!(
            merge(path, base, ours, theirs),
            MergeOutcome::Clean((*want).to_owned()),
            "{name}"
        );
    }
}

/// Anything but appends on both sides keeps the line merge's conflict.
#[test]
fn list_append_reorder_falls_back() {
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "reorder",
            "a.py",
            "__all__ = [\n    \"a\",\n    \"b\",\n]\n",
            "__all__ = [\n    \"b\",\n    \"a\",\n    \"c\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"d\",\n]\n",
        ),
        (
            "removal",
            "a.ts",
            "export const L = [\n  a,\n  b,\n];\n",
            "export const L = [\n  a,\n  c,\n];\n",
            "export const L = [\n  a,\n  b,\n  d,\n];\n",
        ),
        (
            "insert in the middle",
            "a.js",
            "export const L = [a, b];\n",
            "export const L = [a, x, b, c];\n",
            "export const L = [a, b, d];\n",
        ),
        (
            "spread",
            "a.ts",
            "export const L = [\n  ...base,\n  a,\n];\n",
            "export const L = [\n  ...base,\n  a,\n  b,\n];\n",
            "export const L = [\n  ...base,\n  a,\n  c,\n];\n",
        ),
        (
            "comment",
            "a.py",
            "L = [\n    # core\n    a,\n]\n",
            "L = [\n    # core\n    a,\n    b,\n]\n",
            "L = [\n    # core\n    a,\n    c,\n]\n",
        ),
    ];
    for (name, path, base, ours, theirs) in cases {
        let got = merge(path, base, ours, theirs);
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{name}: want the line merge's conflict, got {got:?}"
        );
    }
}

/// A file's path, and the text before and after the list's items.
type Frame<'a> = (&'a str, &'a str, &'a str);

/// Writes a file that holds the given items.
type Layout<'a> = &'a dyn Fn(&[&str]) -> String;

/// One item a line, as a formatter lays out a list.
fn rows(open: &str, items: &[&str], close: &str) -> String {
    let rows: String = items.iter().map(|i| format!("  {i},\n")).collect();
    format!("{open}\n{rows}{close}\n")
}

/// Both sides appended an object with the same `name` but other content: two
/// versions of one entry, so never a clean merge with both (yonk-b99ap).
#[test]
fn list_append_same_name_conflicts() {
    const TS: Frame = ("a.ts", "export const L = [", "];");
    const JS: Frame = ("a.js", "const L = [", "];");
    const LIST: Frame = ("a.py", "L = [", "]");
    const TUPLE: Frame = ("a.py", "L = (", ")");
    type Case<'a> = (
        &'a str,
        Frame<'a>,
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
    );
    let cases: &[Case] = &[
        (
            "ts",
            TS,
            &["a"],
            &["{ name: \"x\", v: 1 }"],
            &["{ name: \"x\", v: 2 }"],
        ),
        (
            "js",
            JS,
            &["a"],
            &["{ name: \"x\", v: 1 }"],
            &["{ name: \"x\", v: 2 }"],
        ),
        (
            "python list",
            LIST,
            &["a"],
            &["{\"name\": \"x\", \"v\": 1}"],
            &["{\"name\": \"x\", \"v\": 2}"],
        ),
        (
            "python tuple",
            TUPLE,
            &["a"],
            &["{\"name\": \"x\", \"v\": 1}"],
            &["{\"name\": \"x\", \"v\": 2}"],
        ),
        (
            "python quotes",
            LIST,
            &["a"],
            &["{\"name\": \"x\", \"v\": 1}"],
            &["{'name': 'x', 'v': 2}"],
        ),
        (
            "python raw string may be the same name",
            LIST,
            &["a"],
            &["{\"name\": \"x\", \"v\": 1}"],
            &["{\"name\": r\"x\", \"v\": 2}"],
        ),
        (
            "python joined strings may be the same name",
            LIST,
            &["a"],
            &["{\"name\": \"xy\", \"v\": 1}"],
            &["{\"name\": \"x\" \"y\", \"v\": 2}"],
        ),
        (
            "quoted key, single quotes",
            TS,
            &["a"],
            &["{ name: \"x\", v: 1 }"],
            &["{ \"name\": 'x', v: 2 }"],
        ),
        (
            "template string",
            TS,
            &["a"],
            &["{ name: \"x\", v: 1 }"],
            &["{ name: `x`, v: 2 }"],
        ),
        (
            "template string with a substitution may be the same name",
            TS,
            &["a"],
            &["{ name: \"x\", v: 1 }"],
            &["{ name: `${p}`, v: 2 }"],
        ),
        (
            "constant",
            TS,
            &["a"],
            &["{ name: FOO, v: 1 }"],
            &["{ name: FOO, v: 2 }"],
        ),
        (
            "shorthand",
            TS,
            &["a"],
            &["{ name, v: 1 }"],
            &["{ name, v: 2 }"],
        ),
        (
            "shorthand and the same variable",
            TS,
            &["a"],
            &["{ name, v: 1 }"],
            &["{ name: name, v: 2 }"],
        ),
        (
            "spread inside",
            TS,
            &["a"],
            &["{ ...base, name: \"x\" }"],
            &["{ name: \"x\", v: 2 }"],
        ),
        (
            "parentheses",
            TS,
            &["a"],
            &["({ name: \"x\", v: 1 })"],
            &["{ name: (\"x\"), v: 2 }"],
        ),
        (
            "as const",
            TS,
            &["a"],
            &["{ name: \"x\", v: 1 } as const"],
            &["{ name: \"x\" as const, v: 2 }"],
        ),
        (
            "escaped name may be the same",
            TS,
            &["a"],
            &["{ name: \"\\x78\", v: 1 }"],
            &["{ name: \"x\", v: 2 }"],
        ),
        (
            "not the first new item",
            TS,
            &["a"],
            &["{ name: \"y\" }", "{ name: \"x\", v: 1 }"],
            &["{ name: \"z\" }", "{ name: \"x\", v: 2 }"],
        ),
        (
            "empty base",
            TS,
            &[],
            &["{ name: \"x\", v: 1 }"],
            &["{ name: \"x\", v: 2 }"],
        ),
        (
            "multi-line objects",
            TS,
            &["a"],
            &["{\n    name: \"x\",\n    v: 1,\n  }"],
            &["{\n    name: \"x\",\n    v: 2,\n  }"],
        ),
        (
            "multi-line objects that end as the last base item",
            TS,
            &["{\n    name: \"a\",\n    v: 1,\n  }"],
            &["{\n    name: \"x\",\n    w: 1,\n    v: 1,\n  }"],
            &["{\n    name: \"x\",\n    w: 2,\n    v: 1,\n  }"],
        ),
    ];
    for (name, (path, open, close), base, ours, theirs) in cases {
        let inline = |items: &[&str]| {
            // A tuple of one needs its comma.
            let comma = if *open == "L = (" { "," } else { "" };
            format!("{open}{}{comma}{close}\n", items.join(", "))
        };
        let lines = |items: &[&str]| rows(open, items, close);
        let layouts: [Layout; 2] = [&lines, &inline];
        for layout in layouts {
            let b = layout(base);
            let [o, t] = [ours, theirs].map(|new| layout(&[*base, *new].concat()));
            for (o, t) in [(&o, &t), (&t, &o)] {
                let got = merge(path, &b, o, t);
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{name}: want a conflict, got {got:?}"
                );
                // Neither side's version is lost, whichever lines they share.
                for line in o.lines().chain(t.lines()) {
                    assert!(got.text().contains(line), "{name}: no {line:?} in {got:?}");
                }
            }
        }
    }
}

/// Only two different new objects with one `name` conflict.
#[test]
fn list_append_other_names_stay_clean() {
    const TS: Frame = ("a.ts", "export const L = [", "];");
    const PY: Frame = ("a.py", "L = [", "]");
    // Base items, ours' and theirs' new ones, and the new ones wanted.
    type Case<'a> = (
        &'a str,
        Frame<'a>,
        [&'a str; 3],
        &'a [&'a str],
    );
    let cases: &[Case] = &[
        (
            "different names",
            TS,
            ["a", "{ name: \"x\", v: 1 }", "{ name: \"y\", v: 1 }"],
            &["{ name: \"x\", v: 1 }", "{ name: \"y\", v: 1 }"],
        ),
        (
            "different names, python",
            PY,
            ["a", "{\"name\": \"x\"}", "{\"name\": \"y\"}"],
            &["{\"name\": \"x\"}", "{\"name\": \"y\"}"],
        ),
        (
            "different constants",
            TS,
            ["a", "{ name: FOO }", "{ name: BAR }"],
            &["{ name: FOO }", "{ name: BAR }"],
        ),
        (
            "the same object",
            TS,
            ["a", "{ name: \"x\", v: 1 }", "{ name: \"x\", v: 1 }"],
            &["{ name: \"x\", v: 1 }"],
        ),
        (
            "no name",
            TS,
            ["a", "{ id: 1 }", "{ id: 2 }"],
            &["{ id: 1 }", "{ id: 2 }"],
        ),
        (
            "a name in a nested object",
            TS,
            [
                "a",
                "{ id: 1, meta: { name: \"x\" } }",
                "{ id: 2, meta: { name: \"x\" } }",
            ],
            &[
                "{ id: 1, meta: { name: \"x\" } }",
                "{ id: 2, meta: { name: \"x\" } }",
            ],
        ),
        (
            "a base item's name",
            TS,
            [
                "{ name: \"a\" }",
                "{ name: \"a\", v: 1 }",
                "{ name: \"b\" }",
            ],
            &["{ name: \"a\", v: 1 }", "{ name: \"b\" }"],
        ),
        (
            "calls",
            TS,
            ["a", "f({ name: \"x\" })", "g({ name: \"x\" })"],
            &["f({ name: \"x\" })", "g({ name: \"x\" })"],
        ),
    ];
    for (name, (path, open, close), [base, ours, theirs], want) in cases {
        let inline = |items: &[&str]| format!("{open}{}{close}\n", items.join(", "));
        let lines = |items: &[&str]| rows(open, items, close);
        let layouts: [Layout; 2] = [&lines, &inline];
        for layout in layouts {
            let (b, o, t) = (
                layout(&[base]),
                layout(&[base, ours]),
                layout(&[base, theirs]),
            );
            let mut want: Vec<&str> = want.to_vec();
            for (o, t) in [(&o, &t), (&t, &o)] {
                let full = layout(&[&[*base], want.as_slice()].concat());
                assert_eq!(merge(path, &b, o, t), MergeOutcome::Clean(full), "{name}");
                // Ours' new item comes first.
                want.reverse();
            }
        }
    }
}
