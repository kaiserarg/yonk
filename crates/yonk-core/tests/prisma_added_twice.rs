//! Both sides add one name to a block of a `.prisma` file, at places git's
//! line merge keeps apart: its clean merge holds the name twice, which
//! `prisma validate` refuses. Yonk conflicts. Everything else stays exactly as
//! git merges it.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const PATH: &str = "prisma/schema.prisma";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The block of the bead's case.
const HEAD: &str = "model T {\n";
const BODY: &str = "  id Int @id\n  c Int\n  d Int\n  e Int\n";
const TAIL: &str = "}\n";

fn options(diff_algorithm: DiffAlgorithm) -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn report([b, o, t]: [&str; 3], diff: DiffAlgorithm) -> MergeReport {
    merge_files_report(Path::new(PATH), b, o, t, &options(diff)).expect("merges")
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
fn within(head: &str, body: &str, tail: &str, top: &str, end: &str) -> [String; 3] {
    [
        format!("{head}{body}{tail}"),
        format!("{head}{top}{body}{tail}"),
        format!("{head}{body}{end}{tail}"),
    ]
}

/// [`within`] the bead's model.
fn in_model(top: &str, end: &str) -> [String; 3] {
    within(HEAD, BODY, TAIL, top, end)
}

/// Git merges `sides` cleanly with both additions; Yonk refuses that with one
/// conflict that names `key`.
fn assert_refused(sides: &[String; 3], key: &str) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "git is clean: {sides:?}");
        let both = sides[1].len() + sides[2].len() - sides[0].len();
        assert_eq!(lm.text.len(), both, "git keeps both: {sides:?}");
        let r = report(sides, diff);
        let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
            panic!("{diff:?}: {r:?}");
        };
        assert_eq!(*conflicts, 1);
        assert!(merged.contains(sides[1]), "keeps ours");
        assert!(merged.contains(sides[2]), "keeps theirs");
        let marker = format!("<<<<<<< ours (yonk: git's line merge defines key `{key}` twice)");
        assert_eq!(merged.lines().next(), Some(marker.as_str()));
        assert!(r.refused_clean);
        assert_eq!(r.line_conflicts, Some(0));
        assert_eq!((r.breaks, &r.config_break), (0, &None));
    });
}

/// Git merges `sides` cleanly, and Yonk keeps that byte for byte.
fn assert_as_git(sides: &[String; 3]) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "git is clean: {sides:?}");
        let r = report(sides, diff);
        assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{diff:?}");
        assert!(!r.refused_clean);
    });
}

#[test]
fn different_types_conflict() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    let values = "  A\n  B\n  C\n  D\n";
    for (sides, key) in [
        (in_model("  n Int\n", "  n String\n"), "T.n"),
        (in_model("  n Int @id\n", "  n String?\n"), "T.n"),
        // The marker names the first of several names.
        (in_model("  z Int\n  n Int\n", "  n Int[]\n  z Int[]\n"), "T.n"),
        (
            within("type T {\n", BODY, TAIL, "  n Int\n", "  n String\n"),
            "T.n",
        ),
        (
            within("view T {\n", BODY, TAIL, "  n Int\n", "  n String\n"),
            "T.n",
        ),
        (
            within("enum E {\n", values, TAIL, "  N\n", "  N @map(\"n\")\n"),
            "E.N",
        ),
    ] {
        assert_refused(&sides, key);
        assert_refused(&sides.map(crlf), key);
    }
}

/// Prisma has no nested blocks: the nearest is a block among others.
#[test]
fn a_block_among_others_conflicts() {
    let head = "// a } \" comment\n\
        datasource db {\n  provider = \"postgresql\"\n  url = \"postgres://u:p@h/{db}\"\n}\n\n\
        generator client {\n  provider = \"prisma-client-js\"\n  previewFeatures = [\n    \"views\",\n    \"n\"\n  ]\n}\n\n\
        enum E {\n  n\n}\n\nmodel T {\n";
    let tail = "}\n\nmodel U {\n  id Int @id\n  n Int\n}\n";
    let sides = within(head, BODY, tail, "  n Int\n", "  n String\n");
    assert_refused(&sides, "T.n");
}

#[test]
fn brackets_strings_and_comments_hide_nothing() {
    for extra in [
        "  @@index([\n    c,\n    d\n  ])\n",
        "  s String @default(\"} // {\")\n",
        "  s String @default(\"\\\"}\")\n",
        "  /* } */\n",
        "  /* {\n  } \" */\n",
        "  // } \" /*\n",
        "  /// it's {\n",
        "  r R @relation(\n    fields: [c],\n    references: [id]\n  )\n",
    ] {
        for body in [
            format!("{extra}{BODY}"),
            format!("{BODY}{extra}"),
            format!("  a Int\n  b Int\n{extra}{BODY}"),
        ] {
            let sides = within(HEAD, &body, TAIL, "  n Int\n", "  n String\n");
            assert_refused(&sides, "T.n");
        }
    }
}

#[test]
fn a_renamed_block_conflicts_under_its_new_name() {
    let mut sides = in_model("  n Int\n", "  n String\n");
    sides[1] = sides[1].replace("model T", "model Renamed");
    assert_refused(&sides, "Renamed.n");
}

#[test]
fn two_blocks_are_not_mixed_up() {
    let a = "model A {\n  id Int @id\n  c Int\n";
    let b = "}\n\nmodel B {\n  x Int @id\n  y Int\n  z Int\n";
    // Each block gets the name once.
    assert_as_git(&[
        format!("{a}{b}}}\n"),
        format!("{a}  n Int\n{b}}}\n"),
        format!("{a}{b}  n String\n}}\n"),
    ]);
    // Only the second gets it twice.
    let head = "model A {\n  id Int @id\n  n Int\n}\n\nmodel B {\n";
    let sides = within(head, BODY, TAIL, "  n Int\n", "  n String\n");
    assert_refused(&sides, "B.n");
}

#[test]
fn the_same_line_is_never_kept_twice() {
    assert_refused(&in_model("  n Int\n", "  n Int\n"), "T.n");
    // Added at the same place, git keeps it once.
    let mut same = in_model("  a Int\n", "  n Int\n");
    same[1] = format!("{HEAD}  a Int\n{BODY}  n Int\n{TAIL}");
    assert_as_git(&same);
    each(refs(&same), |sides, diff| {
        let r = report(sides, diff);
        assert_eq!(r.outcome.text().matches("  n Int\n").count(), 1, "{r:?}");
    });
}

#[test]
fn everything_else_stays_as_git_merges_it() {
    let repeated = format!("  n Int\n  n String\n{BODY}");
    let once = format!("  n Int\n{BODY}");
    let (top, end) = ("  n Int\n", "  n String\n");
    let mut cases = vec![
        // Different names.
        in_model(top, "  m Int\n"),
        in_model(top, "  N Int\n"),
        // Comments and attributes are not fields.
        in_model("  // n Int\n", end),
        in_model("  /* n Int */\n", end),
        in_model("  @@index([c])\n", "  @@index([d])\n"),
        in_model(top, "  @@index([\n    n,\n    c\n  ])\n"),
        // Base repeats the name.
        within(HEAD, &repeated, TAIL, "  a Int\n", "  z Int\n"),
        // One side repeats it.
        in_model("  n Int\n  n String\n", "  z Int\n"),
        within(HEAD, &once, TAIL, "  a Int\n", end),
    ];
    // Nothing is judged in a file that can't be read.
    for head in [
        "table T {\n",
        "T {\n",
        "table X {\n}\nmodel T {\n",
        "model T {\n  { x\n",
        "model T {\n  s String @default(\"x)\n",
        "model T {\n  ?\n",
    ] {
        cases.push(within(head, BODY, TAIL, top, end));
    }
    for tail in ["", "}\n/* x\n", "}\n}\n", "}\nmodel U {\n"] {
        cases.push(within(HEAD, BODY, tail, top, end));
    }
    for sides in &cases {
        assert_as_git(sides);
    }
}

/// Where git conflicts, its conflicts are kept byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let model = |fields: &str| format!("{HEAD}{fields}{TAIL}");
    let cases = [
        ["  a Int\n", "  a String\n", "  a Float\n"],
        ["  a Int\n", "  a Int\n  n Int\n", "  a Int\n  n String\n"],
        ["", "  n Int\n", "  n String\n"],
        // Also where a name is added twice elsewhere.
        [
            "  a Int\n  b Int\n  c Int\n  d Int\n  e Int\n",
            "  n Int\n  a Int\n  b Int\n  c String\n  d Int\n  e Int\n",
            "  a Int\n  b Int\n  c Float\n  d Int\n  e Int\n  n String\n",
        ],
    ];
    for case in cases {
        each(refs(&case.map(model)), |sides, diff| {
            let lm = git(sides, diff);
            assert!(!lm.is_clean(), "{sides:?}");
            let want = MergeOutcome::Conflict {
                merged: lm.text,
                conflicts: lm.conflicts,
            };
            assert_eq!(report(sides, diff).outcome, want, "{sides:?}");
        });
    }
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "", "\"", "\\", "\"\\", "/*", "*/", "/", "//", "@@", "@", "(", "]", "{", "}", "é", "é É",
        "\r", "a\r\n", "\u{feff}", "model", "model T {", ":",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                report([b, o, t], DiffAlgorithm::Myers);
            }
        }
    }
    // The merge only reads names once git's result is clean: make it so.
    for x in odd {
        for y in odd {
            let sides = in_model(&format!("{x}\n  n Int\n"), &format!("  n String\n{y}\n"));
            each(refs(&sides), |sides, diff| {
                report(sides, diff);
            });
        }
    }
}
