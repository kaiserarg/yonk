//! Both sides add one name to a block of a GraphQL schema, at places git's
//! line merge keeps apart: its clean merge holds the name twice, and no server
//! loads it. Yonk conflicts. Everything else stays exactly as git merges it.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const FILE: &str = "schema.graphql";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The fields of the bead's case.
const FIELDS: &str = "  b: Int\n  c: Int\n  d: Int\n  e: Int\n";
const VALUES: &str = "  B\n  C\n  D\n  E\n";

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

fn refs(s: &[String; 3]) -> [&str; 3] {
    [&s[0], &s[1], &s[2]]
}

/// `head`, `body` and `tail`, with `top` added above the body by one side and
/// `end` below it by the other.
fn block(head: &str, top: &str, body: &str, end: &str, tail: &str) -> [String; 3] {
    [
        format!("{head}{body}{tail}"),
        format!("{head}{top}{body}{tail}"),
        format!("{head}{body}{end}{tail}"),
    ]
}

/// [`block`] for `type T` with the bead's fields.
fn fields(top: &str, end: &str) -> [String; 3] {
    block("type T {\n", top, FIELDS, end, "}\n")
}

fn crlf(sides: &[String; 3]) -> [String; 3] {
    sides.clone().map(|s| s.replace('\n', "\r\n"))
}

/// Git merges `sides` cleanly with both additions; Yonk refuses that with one
/// conflict that names `key`.
fn assert_refused(path: &str, sides: &[String; 3], key: &str) {
    let added = |side: &str| side.len() - sides[0].len();
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "{path}: git is clean: {sides:?}");
        let both = sides[0].len() + added(sides[1]) + added(sides[2]);
        assert_eq!(lm.text.len(), both, "{path}: git keeps both: {sides:?}");
        let r = report(path, sides, diff);
        let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
            panic!("{path}, {diff:?}: {r:?}");
        };
        assert_eq!(*conflicts, 1, "{path}");
        assert!(merged.contains(sides[1]), "{path}: keeps ours");
        assert!(merged.contains(sides[2]), "{path}: keeps theirs");
        let marker = format!("<<<<<<< ours (yonk: git's line merge defines key `{key}` twice)");
        assert_eq!(merged.lines().next(), Some(marker.as_str()), "{path}");
        assert!(r.refused_clean, "{path}");
        assert_eq!(r.line_conflicts, Some(0), "{path}");
        assert_eq!((r.breaks, &r.config_break), (0, &None), "{path}");
    });
}

/// Git merges `sides` cleanly, and Yonk keeps that byte for byte.
fn assert_as_git(path: &str, sides: &[String; 3]) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "{path}: git is clean: {sides:?}");
        let r = report(path, sides, diff);
        assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{path}, {diff:?}");
        assert!(!r.refused_clean, "{path}");
    });
}

#[test]
fn different_types_conflict() {
    let sides = fields("  n: Int\n", "  n: String\n");
    for path in [FILE, "a/b.gql"] {
        assert_refused(path, &sides, "T.n");
        assert_refused(path, &crlf(&sides), "T.n");
    }
}

#[test]
fn every_kind_of_block_conflicts() {
    let (int, string) = ("  n: Int\n", "  n: String\n");
    let args = "  b: Int\n  c(\n    n: Int\n    m: Int\n  ): Int\n  d: Int\n";
    let object = "  b: Int\n  c: O = {\n    n: 1\n    m: [2]\n  }\n  d: Int\n";
    // SDL has no nested member blocks: the block stands between others, and
    // is indented.
    let head = "type A {\n  n: Int\n}\n\n  type T implements A & B @key(fields: \"id\") {\n";
    let tail = "  }\n\ntype Z {\n  n: Int\n}\n";
    for (sides, key) in [
        (block("input I {\n", int, FIELDS, string, "}\n"), "I.n"),
        (block("interface I {\n", int, FIELDS, string, "}\n"), "I.n"),
        (block("extend type T {\n", int, FIELDS, string, "}\n"), "T.n"),
        (
            block("enum E {\n", "  N\n", VALUES, "  N @deprecated\n", "}\n"),
            "E.N",
        ),
        (block(head, int, FIELDS, string, tail), "T.n"),
        (fields("  n(a: Int): Int\n", string), "T.n"),
        (fields("  \"\"\"d\"\"\"\n  n: Int\n", string), "T.n"),
        (block("type T {\n", int, args, string, "}\n"), "T.n"),
        (block("input I {\n", int, object, string, "}\n"), "I.n"),
        // Of several names, the first.
        (fields("  z: Int\n  n: Int\n", "  n: ID\n  z: ID\n"), "T.n"),
    ] {
        assert_refused(FILE, &sides, key);
        assert_refused(FILE, &crlf(&sides), key);
    }
}

#[test]
fn the_same_line_is_never_kept_twice() {
    assert_refused(FILE, &fields("  n: Int\n", "  n: Int\n"), "T.n");
    // Added at the same place, git keeps it once.
    let [base, _, theirs] = fields("", "  n: Int\n");
    let ours = theirs.replace("type T {\n", "type T {\n  a: Int\n");
    let same = [base, ours, theirs];
    assert_as_git(FILE, &same);
    let merged = git(refs(&same), DiffAlgorithm::Myers).text;
    assert_eq!(merged.matches("n: Int").count(), 1, "{merged}");
}

#[test]
fn everything_else_stays_as_git_merges_it() {
    let (int, string) = ("  n: Int\n", "  n: String\n");
    // One side adds `n` to the first block, the other to the second.
    let two = |second: &str| {
        let body = format!("{FIELDS}}}\n\n{second} {{\n{FIELDS}");
        block("type T {\n", int, &body, string, "}\n")
    };
    let with_base = |more: &str, top: &str, end: &str| {
        block("type T {\n", top, &format!("{more}{FIELDS}"), end, "}\n")
    };
    let cases = [
        // Different names.
        fields(int, "  m: Int\n"),
        fields(int, "  N: Int\n"),
        block("enum E {\n", "  N\n", VALUES, "  M\n", "}\n"),
        // Different blocks.
        two("type U"),
        two("extend type T"),
        // Not a field.
        fields("  \"\"\"\n  n: Int\n  \"\"\"\n  a: Int\n", string),
        fields("  # n: Int\n", string),
        fields("  a(\n    n: Int\n  ): Int\n", string),
        // Base or one side repeats it.
        with_base("  n: Int\n  n: ID\n", "  a: Int\n", "  z: Int\n"),
        with_base(int, "  a: Int\n", string),
        fields("  n: Int\n  n: ID\n", "  z: Int\n"),
        // Selection sets may repeat a field; `schema` is not judged.
        block("query Q {\n", "  n\n", VALUES, "  n\n", "}\n"),
        block("fragment F on T {\n", "  n\n", VALUES, "  n\n", "}\n"),
        block("{\n", "  n\n", VALUES, "  n\n", "}\n"),
        block("schema {\n", int, FIELDS, string, "}\n"),
        // Unreadable.
        block("<% if a %>\ntype T {\n", int, FIELDS, string, "}\n"),
        block("type T {\n", int, FIELDS, string, "}\n\"open\n"),
        block("type T {\n", int, FIELDS, string, ""),
    ];
    for sides in &cases {
        assert_as_git(FILE, sides);
        assert_as_git(FILE, &crlf(sides));
    }
    // Other files.
    assert_as_git("a.graphqls.txt", &fields(int, string));
}

/// Where git conflicts, its conflicts are kept byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let t = |body: &str| format!("type T {{\n{body}}}\n");
    let cases = [
        [t("  a: Int\n"), t("  a: ID\n"), t("  a: String\n")],
        [t(""), t("  n: Int\n"), t("  n: String\n")],
        // Also where a name is added twice elsewhere.
        [
            t("  a: Int\n  b: Int\n  c: Int\n  d: Int\n  e: Int\n"),
            t("  n: Int\n  a: Int\n  b: Int\n  c: ID\n  d: Int\n  e: Int\n"),
            t("  a: Int\n  b: Int\n  c: Float\n  d: Int\n  e: Int\n  n: ID\n"),
        ],
    ];
    for case in &cases {
        each(refs(case), |sides, diff| {
            let lm = git(sides, diff);
            assert!(!lm.is_clean(), "{sides:?}");
            let want = MergeOutcome::Conflict {
                merged: lm.text,
                conflicts: lm.conflicts,
            };
            assert_eq!(report(FILE, sides, diff).outcome, want, "{sides:?}");
        });
    }
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "", "\"", "\"\"\"", "\\\"\"\"", "\"\\", "{", "}", "type", "type T", "type T {", "@", "é",
        "\u{feff}", "\r", "\"\\é",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                report(FILE, [b, o, t], DiffAlgorithm::Myers);
            }
        }
    }
    // The merge only reads names once git's result is clean: make it so.
    let deep = "[".repeat(100_000);
    for x in odd.into_iter().chain([deep.as_str()]) {
        for y in odd {
            let sides = block(
                "",
                &format!("{x}\ntype T {{\n"),
                FIELDS,
                &format!("}}\n{y}"),
                "",
            );
            each(refs(&sides), |sides, diff| {
                report(FILE, sides, diff);
            });
        }
    }
}
