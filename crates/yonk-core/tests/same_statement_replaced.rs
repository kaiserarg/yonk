//! One side puts another statement where the other side edits one: a copy of a
//! line of the function, or a new call while the old line moved out of it. The
//! edit has no place in that other statement.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// Merges both ways with both diffs.
fn both(why: &str, path: &str, [base, x, y]: [&str; 3], want: Option<&str>) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (way, ours, theirs) in [("", x, y), (", swapped", y, x)] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let merged = merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge");
            let got = match &merged {
                MergeOutcome::Clean(text) => Some(text.as_str()),
                _ => None,
            };
            assert_eq!(got, want, "{why}{way}, {diff:?}");
        }
    }
}

const TS: &str = "export function run(options: Options) {
  validateFlags(options);
  return start(options);
}
";
const TS_EDIT: &str = "export function run(options: Options) {
  validateFlags(options);
  return start(optionsTheirs);
}
";

#[test]
fn an_edit_does_not_land_on_a_copied_call() {
    for (why, side) in [
        (
            "copied, and the closing brace moved up",
            "export function run(options: Options) {
  validateFlags(options);
  validateFlags(options);
}
  return start(options);
",
        ),
        (
            "copied over the return",
            "export function run(options: Options) {
  validateFlags(options);
  validateFlags(options);
}
",
        ),
        (
            "another call, and the closing brace moved up",
            "export function run(options: Options) {
  validateFlags(options);
  log(options);
}
  return start(options);
",
        ),
    ] {
        both(why, "a.ts", [TS, side, TS_EDIT], None);
    }
}

#[test]
fn nor_does_it_in_python_and_go() {
    both(
        "python",
        "a.py",
        [
            "def run(options):\n    validate(options)\n    return start(options)\n",
            "def run(options):\n    validate(options)\n    validate(options)\n",
            "def run(options):\n    validate(options)\n    return start(theirs)\n",
        ],
        None,
    );
    both(
        "go",
        "a.go",
        [
            "package a\n\nfunc run(o Options) {\n\tvalidate(o)\n\tstart(o)\n}\n",
            "package a\n\nfunc run(o Options) {\n\tvalidate(o)\n\tvalidate(o)\n}\n",
            "package a\n\nfunc run(o Options) {\n\tvalidate(o)\n\tstart(theirs)\n}\n",
        ],
        None,
    );
}

#[test]
fn an_edited_call_still_takes_the_other_edit() {
    both(
        "the callee renamed, the argument changed",
        "a.ts",
        [TS, &TS.replace("start(", "launch("), TS_EDIT],
        Some(&TS_EDIT.replace("start(", "launch(")),
    );
}

fn snapshot(lines: &str) -> String {
    format!("it('has defaults', () => {{\n  expect(get()).toMatchInlineSnapshot(`\n    Object {{\n{lines}      \"chunkFilename\": \"[name].js\",\n    }}\n  `);\n}});\n")
}

/// webpack 4157166263: the edited line did not move, a line was added below it.
#[test]
fn a_line_added_beside_the_edited_line_is_no_move() {
    let (was, is) = (
        "      \"assetModuleFilename\": \"[hash][ext]\",\n",
        "      \"assetModuleFilename\": \"[hash][ext][query]\",\n",
    );
    let new = "      \"baseURI\": undefined,\n";
    let [b, o, t, want] = [was, &format!("{was}{new}"), is, &format!("{is}{new}")].map(snapshot);
    both("in a snapshot", "a.js", [&b, &o, &t], Some(&want));
    let list = |items: &str| {
        format!("function f() {{\n  const xs = [\n{items}    last(2),\n  ];\n  return xs;\n}}\n")
    };
    let [b, o, t, want] = [
        "    first(1),\n",
        "    first(1),\n    added(3),\n",
        "    first(one),\n",
        "    first(one),\n    added(3),\n",
    ]
    .map(list);
    both("in code", "a.ts", [&b, &o, &t], Some(&want));
}

/// But a copy of the line, or another line of the function put beside it,
/// leaves no one place for the edit.
#[test]
fn a_copy_added_beside_the_edited_line_conflicts() {
    let list = |items: &str| {
        format!("function f() {{\n  const xs = [\n{items}    last(2),\n  ];\n  return xs;\n}}\n")
    };
    for (why, base, ours, theirs) in [
        (
            "the line twice",
            "    first(1),\n",
            "    first(1),\n    first(1),\n",
            "    first(one),\n",
        ),
        (
            "a copy of a line further down",
            "    first(1),\n    second(1),\n",
            "    first(1),\n    last(2),\n    second(1),\n",
            "    first(one),\n    second(1),\n",
        ),
        (
            "both add the same key",
            "    { a: 1 },\n",
            "    { a: 1 },\n    { b: 2 },\n",
            "    { b: 2 },\n",
        ),
    ] {
        let [b, o, t] = [base, ours, theirs].map(list);
        both(why, "a.ts", [&b, &o, &t], None);
    }
}

fn blur(top: &str, vert: &str, frag: &str) -> String {
    format!(
        "var core = require('core');\n{top}\nfunction Blur() {{\n  core.Filter.call(this,\n    // vertex\n    {vert},\n    // fragment\n    {frag},\n    {{}}\n  );\n}}\n"
    )
}

/// pixijs a792cf010: ours stops calling `require` in the function, and theirs
/// calls it once more. Nobody can have removed `require`.
#[test]
fn a_global_one_side_uses_less_is_not_lost() {
    let old = "require('fs').read(dir + '/blurX.frag', 'utf8')";
    let new = "require('fs').read(dir + '/blur.frag', 'utf8')";
    let vert = "require('fs').read(dir + '/blurX.vert', 'utf8')";
    let fs = "var fs = require('fs');\n";
    both(
        "global",
        "a.js",
        [
            &blur("", "null", old),
            &blur(fs, "null", &old.replace("require('fs')", "fs")),
            &blur("", vert, new),
        ],
        Some(&blur(fs, vert, &new.replace("require('fs')", "fs"))),
    );
}

/// A name that the file binds, or that a side has nowhere any more, can be gone.
#[test]
fn a_name_a_side_may_have_removed_is_lost() {
    let old = "load('fs').read(dir + '/blurX.frag', 'utf8')";
    let new = "load('fs').read(dir + '/blur.frag', 'utf8')";
    let vert = "load('fs').read(dir + '/blurX.vert', 'utf8')";
    let edited = old.replace("load('fs')", "fs");
    let import = "var load = require('load');\n";
    let fs = "var fs = require('fs');\n";
    for (why, base_top, ours_top) in [
        ("nowhere any more", "", fs),
        ("its binding removed", import, fs),
        (
            "bound and still used",
            import,
            "var load = require('other');\nload('x');\n",
        ),
    ] {
        both(
            why,
            "a.js",
            [
                &blur(base_top, "null", old),
                &blur(ours_top, "null", &edited),
                &blur(base_top, vert, new),
            ],
            None,
        );
    }
}
