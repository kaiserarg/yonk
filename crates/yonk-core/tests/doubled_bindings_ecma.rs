//! One name added by both sides to a TypeScript or JavaScript parameter list,
//! destructuring pattern or import (bead yonk-0ot91).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge as each of `paths`, in both side orders, with the default diff and
/// with the merge driver's (histogram).
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, a, b) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let got =
                    merge_files(Path::new(path), base, a, b, &opts).expect("merge never errors");
                check(&format!("{path}, {order}, {diff:?}"), got);
            }
        }
    }
}

fn assert_clean(name: &str, paths: &[&str], texts: [&str; 3], want: &str) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, paths: &[&str], texts: [&str; 3], holds: [&str; 2]) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{name} ({how})");
            for part in holds {
                assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
            }
        }
    });
}

const TYPED: &[&str] = &["a.ts", "a.tsx"];
const ANY: &[&str] = &["a.ts", "a.tsx", "a.js"];

/// A place for a list, and entries that fit it.
struct Shell {
    name: &'static str,
    paths: &'static [&'static str],
    /// The line `$` stands for the entries.
    text: &'static str,
    /// Four entries that every version has.
    entries: [&'static str; 4],
    /// Pairs of entries that bind one name.
    pairs: &'static [[&'static str; 2]],
    /// Binds another name than the first entry of any pair.
    other: &'static str,
}

const PARAMETERS: [&str; 4] = ["a: number,", "b: number,", "c: number,", "d: number,"];
const NAMES: [&str; 4] = ["a,", "b,", "c,", "d,"];

const SHELLS: &[Shell] = &[
    Shell {
        name: "function",
        paths: TYPED,
        text: "export function f(\n$\n  z?: number,\n) {\n  return 1;\n}\n",
        entries: PARAMETERS,
        pairs: &[["n: number,", "n: string,"]],
        other: "k: string,",
    },
    Shell {
        name: "method",
        paths: TYPED,
        text: "class C {\n  m(\n$\n  z?: number,\n  ) {\n    return 1;\n  }\n}\n",
        entries: PARAMETERS,
        pairs: &[["n: number,", "n: string,"]],
        other: "k: string,",
    },
    Shell {
        name: "destructuring",
        paths: ANY,
        text: "function f(o) {\n  const {\n$\n  } = o;\n  return 1;\n}\n",
        entries: NAMES,
        pairs: &[["n,", "n = 2,"], ["n,", "x: n,"]],
        other: "n: k,",
    },
    Shell {
        name: "import",
        paths: ANY,
        text: "import {\n$\n} from 'x';\n\nexport const y = 1;\n",
        entries: NAMES,
        pairs: &[["n,", "m as n,"]],
        other: "m as k,",
    },
];

impl Shell {
    /// The text with the four entries, `first` before and `last` after them.
    fn fill(&self, first: &str, last: &str) -> String {
        let lines: Vec<String> = std::iter::once(first)
            .chain(self.entries)
            .chain([last])
            .filter(|entry| !entry.is_empty())
            .map(|entry| format!("  {entry}"))
            .collect();
        self.text.replace('$', &lines.join("\n"))
    }
}

#[test]
fn one_name_from_both_sides_conflicts() {
    for shell in SHELLS {
        let base = shell.fill("", "");
        for &[one, two] in shell.pairs {
            for (first, last) in [(one, two), (two, one)] {
                assert_conflict(
                    &format!("{}, {first} and {last}", shell.name),
                    shell.paths,
                    [&base, &shell.fill(first, ""), &shell.fill("", last)],
                    [first, last],
                );
            }
        }
    }
}

#[test]
fn one_name_at_one_place_conflicts_as_before() {
    for shell in SHELLS {
        let base = shell.fill("", "");
        for &[one, two] in shell.pairs {
            assert_conflict(
                shell.name,
                shell.paths,
                [&base, &shell.fill(one, ""), &shell.fill(two, "")],
                [one, two],
            );
        }
    }
}

#[test]
fn different_names_merge_clean() {
    for shell in SHELLS {
        let first = shell.pairs[0][0];
        assert_clean(
            shell.name,
            shell.paths,
            [
                &shell.fill("", ""),
                &shell.fill(first, ""),
                &shell.fill("", shell.other),
            ],
            &shell.fill(first, shell.other),
        );
    }
}

#[test]
fn one_line_from_both_sides_is_never_there_twice() {
    for shell in SHELLS {
        let line = shell.pairs[0][0];
        let texts = [
            shell.fill("", ""),
            shell.fill(line, ""),
            shell.fill("", line),
        ];
        each_way(
            shell.paths,
            texts.each_ref().map(String::as_str),
            |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    let count = text.lines().filter(|l| l.trim() == line).count();
                    assert_eq!(count, 1, "{} ({how})\n{text}", shell.name);
                }
            },
        );
    }
}

#[test]
fn a_name_that_an_input_repeats_is_left_alone() {
    let functions = |g: u8, h: u8| {
        format!(
            "\nexport function g() {{\n  return {g};\n}}\n\nexport function h() {{\n  return {h};\n}}\n"
        )
    };
    for shell in SHELLS {
        let [one, two] = shell.pairs[0];
        let once = shell.fill("", "");
        let twice = shell.fill(one, two);
        assert_clean(
            &format!("{}, base repeats it", shell.name),
            shell.paths,
            [
                &(twice.clone() + &functions(1, 2)),
                &(twice.clone() + &functions(11, 2)),
                &(twice.clone() + &functions(1, 22)),
            ],
            &(twice.clone() + &functions(11, 22)),
        );
        assert_clean(
            &format!("{}, one side repeats it", shell.name),
            shell.paths,
            [
                &(once.clone() + &functions(1, 2)),
                &(twice.clone() + &functions(1, 2)),
                &(once.clone() + &functions(1, 22)),
            ],
            &(twice + &functions(1, 22)),
        );
    }
}

#[test]
fn two_lists_are_not_mixed_up() {
    let shell = &SHELLS[2];
    let text = |first: &str, last: &str| {
        let second = shell.fill("", last).replace("function f", "function g");
        format!("{}\n{second}", shell.fill(first, ""))
    };
    assert_clean(
        "n in f and in g",
        shell.paths,
        [&text("", ""), &text("n,", ""), &text("", "n = 2,")],
        &text("n,", "n = 2,"),
    );
}
