//! One side only changes heading levels, and the other side makes the same
//! changes and more: the larger side is the merge (bead yonk-cw5k9.48).
//! Anything the larger side lacks keeps git's conflict.
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, LineMerge},
    merge::{merge_files_report, MergeOptions, MergeOutcome},
};

const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];
const PATHS: [&str; 2] = ["docs/a.mdx", "docs/a.md"];

fn options(diff: DiffAlgorithm) -> MergeOptions {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    opts
}

fn git(diff: DiffAlgorithm, [base, ours, theirs]: [&str; 3]) -> LineMerge {
    merge_lines_with_options(base, ours, theirs, &Labels::default(), &options(diff).line)
}

/// The file merge of `path`: its text, and whether it is clean.
fn merge(path: &str, diff: DiffAlgorithm, [base, ours, theirs]: [&str; 3]) -> (String, bool) {
    let report = merge_files_report(path.as_ref(), base, ours, theirs, &options(diff)).unwrap();
    match report.outcome {
        MergeOutcome::Clean(text) => (text, true),
        MergeOutcome::Conflict { merged, .. } => (merged, false),
    }
}

/// Git conflicts, and the merge is `large`, in both side orders.
fn takes_large(what: &str, base: &str, small: &str, large: &str) {
    for path in PATHS {
        for diff in DIFFS {
            for sides in [[base, small, large], [base, large, small]] {
                assert!(!git(diff, sides).is_clean(), "{what}: git merges it");
                let got = merge(path, diff, sides);
                assert_eq!(got, (large.to_owned(), true), "{what}, {path}, {diff:?}");
            }
        }
    }
}

/// Git conflicts, and the merge leaves its text as it is.
fn conflicts_in(paths: &[&str], what: &str, base: &str, a: &str, b: &str) {
    for path in paths {
        for diff in DIFFS {
            for sides in [[base, a, b], [base, b, a]] {
                let lines = git(diff, sides);
                assert!(!lines.is_clean(), "{what}: git merges it");
                let got = merge(path, diff, sides);
                assert_eq!(got, (lines.text, false), "{what}, {path}, {diff:?}");
            }
        }
    }
}

fn conflicts(what: &str, base: &str, a: &str, b: &str) {
    conflicts_in(&PATHS, what, base, a, b);
}

/// `text` with `from`, which it must hold exactly once, replaced.
fn edit(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} in {text}");
    text.replace(from, to)
}

const BASE: &str = "---
title: 'Greenhouse'
---

A greenhouse suits you if you grow plants all year.

### How a greenhouse differs

A greenhouse is not the same as:

- **A cold frame**, which only keeps the frost off.
- **A heated hall**, which somebody else runs.

It holds one climate. Zones, night shifts and rented benches are missing.

### Your duties

You look after:

- Water
- Light

### Noise

The fans make no noise at night.

The cold frame has no fans. See its own page.

<Cards id=\"start\" />

<Cards id=\"club\" />

## Help

Ask a neighbour.

### Large growers

Write to us.
";

/// Changes the level of three headings.
fn small() -> String {
    let text = edit(BASE, "### How a", "## How a");
    edit(&edit(&text, "### Your", "## Your"), "### Noise", "## Noise")
}

/// The same three changes, with the first section rewritten, the cards moved up
/// and a new heading.
const LARGE: &str = "---
title: 'Greenhouse'
---

A greenhouse suits you if you grow plants all year.

<Cards id=\"start\" />

<Cards id=\"club\" />

## How a greenhouse differs

It runs as one climate, set on the panel by the door.

Unlike a heated hall, it has no zones, night shifts or rented benches.

### Not a cold frame

[A cold frame](/frame) is for seedlings. Do not heat it.

To start, buy a kit or ask the club.

## Your duties

You look after:

- Water
- Light

## Noise

The fans make no noise at night.

The cold frame, also used for seedlings, has no fans. See its own page.

## Help

Ask a neighbour.

### Large growers

Write to us.
";

#[test]
fn the_side_with_every_heading_change_and_more_is_the_merge() {
    takes_large("three headings", BASE, &small(), LARGE);
}

const ONE: &str = "# Guide\n\nIntro.\n\n### Setup\n\nRun it.\n\n## End\n\nBye.\n";
const ONE_SMALL: &str = "# Guide\n\nIntro.\n\n## Setup\n\nRun it.\n\n## End\n\nBye.\n";

/// [`ONE`] with `lines` for its `### Setup` line.
fn one(lines: &str) -> String {
    edit(ONE, "### Setup\n", lines)
}

#[test]
fn one_heading_with_text_added_around_it() {
    for (what, lines) in [
        ("above", "Read this first.\n\n## Setup\n"),
        ("below", "## Setup\n\nYou need a key.\n"),
        ("both", "<Note />\n\n## Setup\n\nYou need a key.\n"),
    ] {
        let large = one(lines);
        takes_large(what, ONE, ONE_SMALL, &large);
        let crlf = |t: &str| t.replace('\n', "\r\n");
        takes_large(what, &crlf(ONE), &crlf(ONE_SMALL), &crlf(&large));
    }
}

#[test]
fn a_change_the_larger_side_lacks_conflicts() {
    let small = small();
    for (what, from, to) in [
        ("a fourth heading", "### Large", "## Large"),
        ("a body line", "- Light", "- Light and air"),
        ("a body line removed", "- Light\n", ""),
        ("a line added", "Ask a neighbour.\n", "Ask a neighbour.\nOr two.\n"),
        ("a renamed heading", "## Noise", "## Sound"),
    ] {
        conflicts(what, BASE, &edit(&small, from, to), LARGE);
    }
    for (what, from, to) in [
        ("another level", "## Your", "# Your"),
        ("the old level", "## Your", "### Your"),
        ("another title", "## Your duties", "## Duties"),
    ] {
        conflicts(what, BASE, &small, &edit(LARGE, from, to));
    }
}

#[test]
fn new_text_on_both_sides_conflicts() {
    let (less, more) = ("Run it.\n\nWait.\n", "Run it.\n\nWait.\n\nStop it.\n");
    let add = |text: &str, new: &str| edit(text, "Run it.\n", new);
    conflicts("no heading change", ONE, &add(ONE, less), &add(ONE, more));
    conflicts(
        "with the heading change",
        ONE,
        &add(ONE_SMALL, less),
        &add(&one("Read this.\n\n## Setup\n"), more),
    );
}

#[test]
fn a_heading_that_is_not_the_same_in_the_larger_side_conflicts() {
    for (what, lines) in [
        ("ATX heading over the body", "Hi.\n\n## Setup\n\n### More\n"),
        ("setext heading over the body", "Hi.\n\n## Setup\n\nMore\n----\n"),
        ("setext, first level", "Hi.\n\n## Setup\n\nMore\n====\n"),
        ("tabs", "<Tabs>\n\n## Setup\n\n</Tabs>\n"),
        ("JSX comment", "{/*\n\n## Setup\n\n*/}\n"),
        ("HTML comment", "<!--\n\n## Setup\n\n-->\n"),
        ("fence", "```\n\n## Setup\n\n```\n"),
        ("HTML block without a blank line", "<br />\n## Setup\n"),
        ("twice", "## Setup\n\nHi.\n\n## Setup\n"),
        ("old heading kept", "Hi.\n\n## Setup\n\n### Setup\n"),
    ] {
        conflicts(what, ONE, ONE_SMALL, &one(lines));
    }
}

#[test]
fn a_moved_or_repeated_heading_conflicts() {
    let moved = edit(&one("Read this.\n"), "Bye.\n", "Bye.\n\n## Setup\n");
    conflicts("moved", ONE, ONE_SMALL, &moved);
    let restored = edit(
        &one("Read this.\n\n## Setup\n"),
        "Bye.\n",
        "Bye.\n\n### Setup\n\nOld.\n",
    );
    conflicts("old heading further down", ONE, ONE_SMALL, &restored);

    let again = |text: &str| format!("{text}\n### Setup\n\nAgain.\n");
    conflicts(
        "twice in base",
        &again(ONE),
        &again(ONE_SMALL),
        &again(&one("Read this.\n\n## Setup\n")),
    );
}

#[test]
fn a_renamed_title_conflicts() {
    conflicts(
        "both rename it",
        ONE,
        &one("### Install\n"),
        &one("Read this.\n\n### Install\n"),
    );
}

#[test]
fn a_comment_line_in_a_fence_is_no_heading() {
    let fenced = |text: &str| edit(text, "Setup\n\nRun it.\n", "Setup\n\nRun it.\n```\n");
    let open = |text: String| edit(&text, "Intro.\n", "Intro.\n\n```sh\n");
    conflicts(
        "in a fence",
        &open(fenced(ONE)),
        &open(fenced(ONE_SMALL)),
        &open(fenced(&one("ls\n\n## Setup\n"))),
    );
}

#[test]
fn an_edited_import_conflicts_in_mdx() {
    let with = |import: &str, text: &str| format!("import {import} from './x'\n\n{text}");
    conflicts_in(
        &PATHS[..1],
        "import edited",
        &with("X", ONE),
        &with("X", ONE_SMALL),
        &with("Y", &one("Read this.\n\n## Setup\n")),
    );
}

#[test]
fn a_file_both_sides_added_conflicts() {
    conflicts("no base", "", ONE_SMALL, &one("Read this.\n\n## Setup\n"));
}
