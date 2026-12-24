//! Both sides add one key to a YAML mapping, at places git's line merge
//! keeps apart: its clean merge holds the key twice, which is not valid
//! YAML. Yonk conflicts, or keeps the key once when the values are equal.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const WORKFLOW: &str = ".github/workflows/x.yml";
const PLAIN: &str = "a.yaml";
const PATHS: [&str; 3] = [WORKFLOW, "compose.yaml", PLAIN];
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

fn options(diff_algorithm: DiffAlgorithm) -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn report(path: &str, [b, o, t]: [&str; 3], diff: DiffAlgorithm) -> MergeReport {
    merge_files_report(Path::new(path), b, o, t, &options(diff)).expect("merges")
}

fn git([b, o, t]: [&str; 3], diff: DiffAlgorithm) -> line::LineMerge {
    merge_lines_with_options(b, o, t, &Labels::default(), &options(diff).line)
}

/// Run `check` for both side orders and both line diffs.
fn each([b, o, t]: [&str; 3], mut check: impl FnMut([&str; 3], DiffAlgorithm)) {
    for diff in DIFFS {
        check([b, o, t], diff);
        check([b, t, o], diff);
    }
}

/// `body` with text before and after it.
fn around(before: &str, body: &str, after: &str) -> String {
    format!("{before}{body}{after}")
}

/// Cases where git's line merge is clean with a key twice: the name, then
/// base, ours and theirs, which add the key with the values `v` and `w`.
fn added_twice(v: &str, w: &str) -> Vec<(&'static str, [String; 3])> {
    let case = |head: &str, pad: &str, tail: &str, k: &str, k2: &str| {
        let body: String = ["b: b2", "c: c3", "d: d4", "e: e5"]
            .iter()
            .map(|l| format!("{pad}{l}\n"))
            .collect();
        let of = |x: &str, y: &str| format!("{head}{}{tail}", around(x, &body, y));
        [
            of("", ""),
            of(&format!("{pad}{k}: {v}\n"), ""),
            of("", &format!("{pad}{k2}: {w}\n")),
        ]
    };
    let nested = case("root:\n", "  ", "", "n", "n");
    let item = {
        let head = "root:\n  - id: 1\n";
        case(head, "    ", "  - id: 2\n    n: other\n", "n", "n")
    };
    vec![
        ("top level", case("", "", "", "n", "n")),
        ("crlf", nested.clone().map(|s| s.replace('\n', "\r\n"))),
        ("nested", nested),
        ("deeper", case("r:\n  s:\n", "    ", "", "n", "n")),
        ("one list item", item),
        ("quoted key", case("root:\n", "  ", "", "n", "\"n\"")),
        ("second document", case("a: 1\n---\n", "", "", "n", "n")),
        (
            "after block text",
            case("t: |\n  x\nr:\n", "  ", "", "n", "n"),
        ),
    ]
}

fn refs(s: &[String; 3]) -> [&str; 3] {
    [&s[0], &s[1], &s[2]]
}

/// How many lines set the added key to one of the two test values.
fn copies(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|l| ["n: n1", "n: n9", "\"n\": n1", "\"n\": n9"].contains(l))
        .count()
}

#[test]
fn different_values_conflict() {
    for (name, case) in added_twice("n1", "n9") {
        each(refs(&case), |sides, diff| {
            let lm = git(sides, diff);
            assert!(lm.is_clean(), "{name}: git is clean");
            assert_eq!(copies(&lm.text), 2, "{name}: git keeps both");
            for path in PATHS {
                let r = report(path, sides, diff);
                let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
                    panic!("{name}, {path}, {diff:?}: {r:?}");
                };
                assert_eq!(*conflicts, 1, "{name}, {path}");
                assert!(merged.contains(sides[1]), "{name}, {path}: keeps ours");
                assert!(merged.contains(sides[2]), "{name}, {path}: keeps theirs");
                assert_eq!(r.line_conflicts, Some(0), "{name}, {path}");
            }
        });
    }
}

#[test]
fn a_plain_file_names_the_key() {
    let (_, case) = added_twice("n1", "n9").swap_remove(2);
    let r = report(PLAIN, refs(&case), DiffAlgorithm::Myers);
    let MergeOutcome::Conflict { merged, .. } = &r.outcome else {
        panic!("{r:?}");
    };
    let marker = "<<<<<<< ours (yonk: git's line merge defines YAML key `root.n` twice)\n";
    assert!(merged.starts_with(marker), "{merged}");
    assert!(r.refused_clean);
    assert_eq!((r.breaks, r.config_break), (0, None));
}

#[test]
fn the_same_value_is_never_left_twice() {
    for (name, case) in added_twice("n1", "n1") {
        each(refs(&case), |sides, diff| {
            assert_eq!(copies(&git(sides, diff).text), 2, "{name}: git keeps both");
            for path in PATHS {
                match report(path, sides, diff).outcome {
                    MergeOutcome::Clean(text) => assert_eq!(copies(&text), 1, "{name}, {path}"),
                    MergeOutcome::Conflict { .. } => {}
                }
            }
        });
    }
    // The bead's case: clean, with the key once.
    let (_, case) = added_twice("n1", "n1").swap_remove(2);
    each(refs(&case), |sides, diff| {
        for path in PATHS {
            let MergeOutcome::Clean(text) = report(path, sides, diff).outcome else {
                panic!("{path}: a conflict");
            };
            assert_eq!(copies(&text), 1, "{path}: {text}");
            assert_eq!(text.lines().count(), 6, "{path}: {text}");
        }
    });
}

/// A pre-commit config its own merge can't read is a plain YAML file.
#[test]
fn an_unread_pre_commit_config_is_guarded() {
    let (_, case) = added_twice("n1", "n9").swap_remove(2);
    each(refs(&case), |sides, diff| {
        let r = report(".pre-commit-config.yaml", sides, diff);
        assert!(r.outcome.conflicts() > 0, "{r:?}");
    });
}

/// Clean in git, and kept as git has it in a plain file.
#[test]
fn everything_else_stays_as_git_merges_it() {
    let mid = "  b: 1\n  c: 2\n  d: 3\n";
    let own = |s: &str| s.to_owned();
    let cases: Vec<(&str, [String; 3])> = vec![
        (
            "two mappings",
            [
                own("x:\n  a: 1\ny:\n  a: 1\n  b: 1\nz: 1\n"),
                own("x:\n  a: 1\n  n: 1\ny:\n  a: 1\n  b: 1\nz: 1\n"),
                own("x:\n  a: 1\ny:\n  a: 1\n  b: 1\n  n: 2\nz: 1\n"),
            ],
        ),
        (
            "two list items",
            [
                own("l:\n- a: 1\n  b: 1\n- a: 2\n  b: 2\nz: 1\n"),
                own("l:\n- a: 1\n  n: 1\n  b: 1\n- a: 2\n  b: 2\nz: 1\n"),
                own("l:\n- a: 1\n  b: 1\n- a: 2\n  b: 2\n  n: 2\nz: 1\n"),
            ],
        ),
        (
            "two bare list items",
            [
                own("-\n  a: 1\n  b: 1\n-\n  a: 2\n  b: 2\n"),
                own("-\n  n: 1\n  a: 1\n  b: 1\n-\n  a: 2\n  b: 2\n"),
                own("-\n  a: 1\n  b: 1\n-\n  a: 2\n  b: 2\n  n: 2\n"),
            ],
        ),
        (
            "two documents",
            [
                own("a: 1\nb: 1\n---\na: 1\nb: 1\n"),
                own("n: 1\na: 1\nb: 1\n---\na: 1\nb: 1\n"),
                own("a: 1\nb: 1\n---\na: 1\nb: 1\nn: 2\n"),
            ],
        ),
        (
            "mappings under keys the parser skips",
            [
                own("r:\n  a :\n    p: 1\n    q: 1\n  b :\n    p: 1\n    q: 1\n"),
                own("r:\n  a :\n    n: 1\n    p: 1\n    q: 1\n  b :\n    p: 1\n    q: 1\n"),
                own("r:\n  a :\n    p: 1\n    q: 1\n  b :\n    p: 1\n    q: 1\n    n: 2\n"),
            ],
        ),
        (
            "block text",
            [
                around("key: |\n", mid, "z: 1\n"),
                around("key: |\n  n: 1\n", mid, "z: 1\n"),
                around("key: |\n", mid, "  n: 9\nz: 1\n"),
            ],
        ),
        (
            "block text in a list",
            [
                around("- |\n", mid, "- z\n"),
                around("- |\n  n: 1\n", mid, "- z\n"),
                around("- |\n", mid, "  n: 9\n- z\n"),
            ],
        ),
        (
            "flow maps over lines",
            [
                own("k: [\n  {\n  a: 1,\n  b: 1\n  },\n  {\n  a: 2,\n  b: 2\n  }\n]\nz: 1\n"),
                own("k: [\n  {\n  n: 1,\n  a: 1,\n  b: 1\n  },\n  {\n  a: 2,\n  b: 2\n  }\n]\nz: 1\n"),
                own("k: [\n  {\n  a: 1,\n  b: 1\n  },\n  {\n  a: 2,\n  n: 2,\n  b: 2\n  }\n]\nz: 1\n"),
            ],
        ),
        (
            "base repeats the key",
            [
                own("n: 1\nn: 2\nb: 1\nc: 1\nd: 1\n"),
                own("o: 1\nn: 1\nn: 2\nb: 1\nc: 1\nd: 1\n"),
                own("n: 1\nn: 2\nb: 1\nc: 1\nd: 1\nt: 1\n"),
            ],
        ),
        (
            "one side repeats the key",
            [
                own("n: 1\nb: 1\nc: 1\nd: 1\n"),
                own("n: 1\nn: 2\nb: 1\nc: 1\nd: 1\n"),
                own("n: 1\nb: 1\nc: 1\nd: 1\nt: 1\n"),
            ],
        ),
        (
            "unreadable: an anchor",
            [
                around("k: &a 1\nr:\n", mid, ""),
                around("k: &a 1\nr:\n  n: 1\n", mid, ""),
                around("k: &a 1\nr:\n", mid, "  n: 9\n"),
            ],
        ),
        (
            "unreadable: a tab",
            [
                around("k:\n\t- 1\nr:\n", mid, ""),
                around("k:\n\t- 1\nr:\n  n: 1\n", mid, ""),
                around("k:\n\t- 1\nr:\n", mid, "  n: 9\n"),
            ],
        ),
        (
            "unreadable: template branches",
            [
                around("r:\n  {{ if .x }}\n", mid, "  {{ else }}\n  e: 1\n  {{ end }}\n"),
                around("r:\n  {{ if .x }}\n  n: 1\n", mid, "  {{ else }}\n  e: 1\n  {{ end }}\n"),
                around("r:\n  {{ if .x }}\n", mid, "  {{ else }}\n  e: 1\n  n: 9\n  {{ end }}\n"),
            ],
        ),
    ];
    for (name, case) in &cases {
        each(refs(case), |sides, diff| {
            let lm = git(sides, diff);
            assert!(lm.is_clean(), "{name}: git is clean\n{}", lm.text);
            let r = report(PLAIN, sides, diff);
            assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{name}, {diff:?}");
            for path in PATHS {
                let r = report(path, sides, diff);
                assert_eq!(r.outcome.conflicts(), 0, "{name}, {path}: {r:?}");
            }
        });
    }
}

/// A plain file git conflicts on keeps git's conflicts, byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let cases = [
        ["a: 1\n", "a: 2\n", "a: 3\n"],
        ["a: 1\n", "a: 1\nn: 1\n", "a: 1\nn: 2\n"],
        ["", "n: 1\n", "n: 2\n"],
        ["a: 1\nb: 1\n", "b: 1\n", "a: 2\nb: 1\n"],
        // Also where a key is added twice elsewhere.
        [
            "a: 1\nb: 1\nc: 1\nd: 1\ne: 1\n",
            "n: 1\na: 1\nb: 1\nc: 2\nd: 1\ne: 1\n",
            "a: 1\nb: 1\nc: 3\nd: 1\ne: 1\nn: 1\n",
        ],
    ];
    for case in cases {
        each(case, |sides, diff| {
            let lm = git(sides, diff);
            assert!(!lm.is_clean(), "{sides:?}");
            let r = report(PLAIN, sides, diff);
            let want = MergeOutcome::Conflict {
                merged: lm.text,
                conflicts: lm.conflicts,
            };
            assert_eq!(r.outcome, want, "{sides:?}");
        });
    }
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "", "\n", "-", "- ", "---", "--- a", "- - |", "- - |\n  x", "a: [", "a: {\n b: '", "[", "]",
        "|", "a: >", "é: 1\né: 2", "- é: ü\n  é: 1\n", "\"", "'a': \"\\", "a:\r\n  b: 1\r", ":", "? a",
        "<%", "{{", "\t", "a: 1\n   b: 1\n  c: 1\n d: 1", "…", "%", "...", "- -\n -\n",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                for path in PATHS {
                    report(path, [b, o, t], DiffAlgorithm::Myers);
                }
            }
        }
    }
}
