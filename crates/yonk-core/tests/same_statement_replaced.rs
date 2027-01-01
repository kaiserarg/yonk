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
        [
            TS,
            &TS.replace("start(", "launch("),
            TS_EDIT,
        ],
        Some(&TS_EDIT.replace("start(", "launch(")),
    );
}
