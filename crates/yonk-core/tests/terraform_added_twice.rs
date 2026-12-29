//! Both sides add one argument to a block of a `.tf` file, at places git's
//! line merge keeps apart: its clean merge holds the argument twice, which
//! `terraform validate` refuses. Yonk conflicts. Everything else stays exactly
//! as git merges it.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const PATH: &str = "main.tf";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The block of the bead's case.
const HEAD: &str = "locals {\n";
const BODY: &str = "  b = 1\n  c = 2\n  d = 3\n  e = 4\n";
const TAIL: &str = "}\n";
/// What the sides add to it.
const TOP: &str = "  n = 1\n";
const END: &str = "  n = 9\n";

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

/// [`within`] the bead's `locals` block.
fn in_locals(top: &str, end: &str) -> [String; 3] {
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

/// A resource with an `ingress` block around the body.
const NESTED: &str =
    "resource \"aws_x\" \"a\" {\n  name = \"a\"\n\n  ingress {\n    n = 5\n  }\n\n  ingress {\n";
const NESTED_TAIL: &str = "  }\n\n  tags = {\n    n = 1\n  }\n}\n";

#[test]
fn different_values_conflict() {
    let crlf = |s: String| s.replace('\n', "\r\n");
    for (sides, key) in [
        (in_locals(TOP, END), "locals.n"),
        (in_locals(TOP, "  n = [\n    9,\n  ]\n"), "locals.n"),
        // The marker names the first of several names.
        (
            in_locals("  z = 1\n  n = 1\n", "  n = 9\n  z = 9\n"),
            "locals.n",
        ),
        (
            within("variable \"v\" {\n", BODY, TAIL, TOP, END),
            "variable.v.n",
        ),
        (
            within(NESTED, BODY, NESTED_TAIL, TOP, END),
            "resource.aws_x.a.ingress.n",
        ),
    ] {
        assert_refused(&sides, key);
        assert_refused(&sides.map(crlf), key);
    }
}

#[test]
fn a_long_key_still_names_the_block_and_the_argument() {
    let long = "x".repeat(70);
    let head = format!("resource \"aws_x\" \"{long}\" {{\n  ingress {{\n");
    let sides = within(&head, BODY, "  }\n}\n", TOP, END);
    assert_refused(&sides, &format!("{long}.ingress.n"));
}

#[test]
fn strings_heredocs_comments_and_brackets_hide_nothing() {
    for extra in [
        "  s = <<EOT\n}\nn = 1\n\" ${v[\"a\"]} $${\nEOT\n",
        "  s = <<-EOT\n    } {\n    n = 1\n    EOT\n",
        "  s = \"${v[\"a\"]}\"\n",
        "  s = \"$${\"\n",
        "  s = \"\\\"}\"\n",
        "  # }\n",
        "  // \"\n",
        "  /* { */\n",
        "  /* {\n  n = 1 \" */\n",
        "  s = [\n    \"n\",\n    n\n  ]\n",
        "  s = {\n    n = 1\n    m = { n = 2 }\n  }\n",
        "  t { n = 1 }\n",
        "  t \"u\" {}\n",
    ] {
        for body in [
            format!("{extra}{BODY}"),
            format!("{BODY}{extra}"),
            format!("  x = 1\n  y = 2\n{extra}{BODY}"),
        ] {
            assert_refused(&within(HEAD, &body, TAIL, TOP, END), "locals.n");
        }
    }
}

#[test]
fn a_renamed_block_conflicts_under_its_new_name() {
    let mut sides = within("variable \"v\" {\n", BODY, TAIL, TOP, END);
    sides[1] = sides[1].replace("\"v\"", "\"w\"");
    assert_refused(&sides, "variable.w.n");
}

#[test]
fn two_blocks_are_not_mixed_up() {
    // Each block gets the name once.
    for (a, b, tail) in [
        (
            "resource \"t\" \"a\" {\n  a = 1\n  c = 2\n",
            "}\n\nresource \"t\" \"b\" {\n  x = 1\n  y = 2\n",
            "}\n",
        ),
        (
            "resource \"t\" \"a\" {\n  ingress {\n  a = 1\n  c = 2\n",
            "  }\n\n  ingress {\n  x = 1\n  y = 2\n",
            "  }\n}\n",
        ),
    ] {
        assert_as_git(&[
            format!("{a}{b}{tail}"),
            format!("{a}{TOP}{b}{tail}"),
            format!("{a}{b}{END}{tail}"),
        ]);
    }
    // Only the second gets it twice.
    let head = "resource \"t\" \"a\" {\n  n = 5\n}\n\nresource \"t\" \"b\" {\n";
    assert_refused(&within(head, BODY, TAIL, TOP, END), "resource.t.b.n");
}

#[test]
fn the_same_line_is_never_kept_twice() {
    assert_refused(&in_locals(TOP, TOP), "locals.n");
    // Added at the same place, git keeps it once.
    let mut same = in_locals("  a = 1\n", TOP);
    same[1] = format!("{HEAD}  a = 1\n{BODY}{TOP}{TAIL}");
    assert_as_git(&same);
    each(refs(&same), |sides, diff| {
        let r = report(sides, diff);
        assert_eq!(r.outcome.text().matches(TOP).count(), 1, "{r:?}");
    });
}

#[test]
fn everything_else_stays_as_git_merges_it() {
    let repeated = format!("{TOP}  n = 2\n{BODY}");
    let once = format!("{TOP}{BODY}");
    let mut cases = vec![
        // Different names.
        in_locals(TOP, "  m = 9\n"),
        in_locals(TOP, "  N = 9\n"),
        in_locals(TOP, "  n-a = 9\n"),
        // Blocks may repeat.
        in_locals("  n {\n    x = 1\n  }\n", "  n {\n    y = 9\n  }\n"),
        in_locals(TOP, "  t {\n    n = 9\n  }\n"),
        // Text, not arguments.
        in_locals("  # n = 1\n", END),
        in_locals("  /*\n  n = 1\n  */\n", END),
        in_locals("  s = <<EOT\n  n = 1\n  EOT\n", END),
        in_locals("  s = {\n    n = 1\n  }\n", END),
        // Base repeats the name.
        within(HEAD, &repeated, TAIL, "  a = 1\n", "  z = 1\n"),
        // One side repeats it.
        in_locals("  n = 1\n  n = 2\n", "  z = 1\n"),
        within(HEAD, &once, TAIL, "  a = 1\n", END),
        // One side repeats it, the other renames the block.
        [
            format!("variable \"v\" {{\n{BODY}}}\n"),
            format!("variable \"w\" {{\n{BODY}}}\n"),
            format!("variable \"v\" {{\n  b = 1\n{TOP}  c = 2\n  d = 3\n  e = 4\n{END}}}\n"),
        ],
    ];
    // Nothing is judged in a file that can't be read.
    for head in [
        "x = 1\nlocals {\n",
        "locals {\n  {{ x }}\n",
        "locals {\n  s = \"x\n",
        "locals {\n  s = <<EOT\n",
        "locals {\n  t {\n",
        "locals\n{\n",
    ] {
        cases.push(within(head, BODY, TAIL, TOP, END));
    }
    for tail in ["", "}\n/* x\n", "}\n}\n", "}\nvariable \"v\" {\n"] {
        cases.push(within(HEAD, BODY, tail, TOP, END));
    }
    for sides in &cases {
        assert_as_git(sides);
    }
}

/// Where git conflicts, its conflicts are kept byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let locals = |args: &str| format!("{HEAD}{args}{TAIL}");
    let cases = [
        ["  a = 1\n", "  a = 2\n", "  a = 3\n"],
        ["  a = 1\n", "  a = 1\n  n = 1\n", "  a = 1\n  n = 9\n"],
        ["", TOP, END],
        // Also where a name is added twice elsewhere.
        [
            "  a = 1\n  b = 1\n  c = 1\n  d = 1\n  e = 1\n",
            "  n = 1\n  a = 1\n  b = 1\n  c = 2\n  d = 1\n  e = 1\n",
            "  a = 1\n  b = 1\n  c = 3\n  d = 1\n  e = 1\n  n = 9\n",
        ],
    ];
    for case in cases {
        each(refs(&case.map(locals)), |sides, diff| {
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
        "", "\"", "\\", "\"\\", "\"\\é", "\"${", "${", "$${", "%{", "/*", "*/", "/", "#", "<<",
        "<<E", "a = <<E\né", "=", "(", "]", "{", "}", "é", "é = \"É", "\r", "a\r\n", "\u{feff}",
        "locals {", "a = ",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                report([b, o, t], DiffAlgorithm::Myers);
            }
        }
    }
    // The merge only reads arguments once git's result is clean: make it so.
    for x in odd {
        for y in odd {
            let sides = in_locals(&format!("{x}\n{TOP}"), &format!("{END}{y}\n"));
            each(refs(&sides), |sides, diff| {
                report(sides, diff);
            });
        }
    }
}
