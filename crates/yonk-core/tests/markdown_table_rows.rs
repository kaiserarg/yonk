//! Markdown tables merge row by row, and lists item by item, where the line
//! merge conflicts (bead yonk-cw5k9.16). Whatever can't be told apart for
//! sure stays a conflict.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use std::collections::{BTreeMap, BTreeSet};
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions},
    structured::{markdown::merge_with, Structured},
};

/// Rows of a table, or items of a list, as written.
type Rows<'a> = &'a [&'a str];

/// The merge under both line diffs, which must agree; `None` is a conflict.
/// Git must conflict too, or the case tests nothing.
fn merge(what: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let [a, b] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram].map(|diff_algorithm| {
        let opts = MergeOptions {
            diff_algorithm,
            ..Default::default()
        };
        let git = merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts);
        assert!(!git.is_clean(), "{what}: git merges it already");
        match merge_with(base, ours, theirs, diff_algorithm) {
            Structured::Clean(text) => Some(text),
            _ => None,
        }
    });
    assert_eq!(a, b, "{what}: the line diffs disagree");
    a
}

fn conflicts(what: &str, base: &str, ours: &str, theirs: &str) {
    assert_eq!(merge(what, base, ours, theirs), None, "{what}");
    assert_eq!(merge(what, base, theirs, ours), None, "{what}, swapped");
}

/// Clean in both side orders, with these results.
fn clean(what: &str, [base, ours, theirs]: [&str; 3], want: &str, swapped: &str) {
    let got = merge(what, base, ours, theirs);
    assert_eq!(got.as_deref(), Some(want), "{what}");
    let got = merge(what, base, theirs, ours);
    assert_eq!(got.as_deref(), Some(swapped), "{what}, swapped");
}

/// A section with a table of `head` and `rows`.
fn table(head: &str, rows: &[&str]) -> String {
    let columns = head.matches('|').count() - 1;
    let mut text = format!("# Tool\n\nIntro.\n\n{head}\n|{}\n", " --- |".repeat(columns));
    for r in rows {
        text += r;
        text.push('\n');
    }
    text + "\nAfter.\n"
}

fn inputs(rows: &[&str]) -> String {
    table("| Input | Meaning | Default |", rows)
}

fn releases(rows: &[&str]) -> String {
    table("| Version | Date | Subject |", rows)
}

const COLOR: &str = "| `color` | Paint the output | `auto` |";
const DEPTH: &str = "| `depth` | How deep to look | 3 |";
const JOBS: &str = "| `jobs` | Threads | 1 |";
const QUIET: &str = "| `quiet` | Print less | no |";

const V1: &str = "| 1.4.0 | 2031-01-05 | Add a lid |";
const V0: &str = "| 1.3.9 | 2030-12-01 | Fix the hinge |";

#[test]
fn rows_added_at_one_place_are_all_kept_ours_first() {
    let base = inputs(&[COLOR, DEPTH]);
    let ours = inputs(&[COLOR, DEPTH, JOBS]);
    let theirs = inputs(&[COLOR, DEPTH, QUIET]);
    clean(
        "both append",
        [&base, &ours, &theirs],
        &inputs(&[COLOR, DEPTH, JOBS, QUIET]),
        &inputs(&[COLOR, DEPTH, QUIET, JOBS]),
    );
}

#[test]
fn edits_of_different_rows_merge() {
    let red = "| `color` | Paint the output | `red` |";
    let deep = "| `depth` | How deep to look | 9 |";
    let base = inputs(&[COLOR, DEPTH, JOBS]);
    let cases: [(&str, Rows, Rows, Rows); 5] = [
        (
            "neighbours edited",
            &[red, DEPTH, JOBS],
            &[COLOR, deep, JOBS],
            &[red, deep, JOBS],
        ),
        (
            "one edited, one added below it",
            &[COLOR, DEPTH, "| `jobs` | Threads | 8 |"],
            &[COLOR, DEPTH, JOBS, QUIET],
            &[COLOR, DEPTH, "| `jobs` | Threads | 8 |", QUIET],
        ),
        (
            "one removed, its neighbour edited",
            &[DEPTH, JOBS],
            &[COLOR, deep, JOBS],
            &[deep, JOBS],
        ),
        (
            "the same row added twice, and a row each",
            &[red, QUIET, DEPTH, JOBS],
            &[COLOR, QUIET, deep, JOBS],
            &[red, QUIET, deep, JOBS],
        ),
        (
            "the same edit on both sides, and a row each",
            &[red, deep, JOBS],
            &[COLOR, deep, "| `jobs` | Threads | 8 |"],
            &[red, deep, "| `jobs` | Threads | 8 |"],
        ),
    ];
    for (what, ours, theirs, want) in cases {
        let want = inputs(want);
        clean(
            what,
            [&base, &inputs(ours), &inputs(theirs)],
            &want,
            &want,
        );
    }
}

#[test]
fn padding_is_not_an_edit() {
    let base = inputs(&[COLOR, DEPTH]);
    let wide = "\
# Tool

Intro.

| Input     | Meaning          | Default |
| --------- | ---------------- | ------- |
| `color`   | Paint the output | `auto`  |
| `depth`   | How deep to look | 3       |
";
    let ours = format!("{wide}\nAfter.\n");
    let theirs = inputs(&[COLOR, "| `depth` | How deep to look | 9 |", QUIET]);
    // The new layout stays wherever the other side didn't edit the row.
    let want = ours.replace(
        "| `depth`   | How deep to look | 3       |\n",
        &format!("| `depth` | How deep to look | 9 |\n{QUIET}\n"),
    );
    clean("re-aligned", [&base, &ours, &theirs], &want, &want);
}

#[test]
fn a_higher_version_of_theirs_goes_on_top() {
    let mine = "| 1.4.1 | 2031-02-01 | Oil the hinge |";
    let major = "| 2.0.0 | 2031-02-03 | Drop the lid |";
    let minor = "| v1.10.0 | 2031-02-02 | Add a lock |";
    let base = releases(&[V1, V0]);
    let ours = releases(&[mine, V1, V0]);
    let theirs = releases(&[major, minor, V1, V0]);
    assert_eq!(
        merge("theirs higher", &base, &ours, &theirs),
        Some(releases(&[major, minor, mine, V1, V0]))
    );
    // R3: the incoming row is for a lower version.
    assert_eq!(merge("theirs lower", &base, &theirs, &ours), None);
    // The first cells say it is a version table when the header doesn't.
    let tags = |rows: &[&str]| table("| Tag | Date | Subject |", rows);
    let (base, ours, theirs) = (tags(&[V1]), tags(&[mine, V1]), tags(&[major, V1]));
    assert_eq!(
        merge("tags", &base, &ours, &theirs),
        Some(tags(&[major, mine, V1]))
    );
    assert_eq!(merge("tags, theirs lower", &base, &theirs, &ours), None);
}

#[test]
fn a_version_added_on_one_side_only_merges_both_ways() {
    let base = releases(&[V1, V0]);
    let ours = releases(&["| 1.4.0 | 2031-01-09 | Add a lid |", V0]);
    let new = "| 1.5.0 | 2031-02-02 | Add a lock |";
    let theirs = releases(&[new, V1, V0]);
    let want = releases(&[new, "| 1.4.0 | 2031-01-09 | Add a lid |", V0]);
    clean("a date fixed", [&base, &ours, &theirs], &want, &want);
}

#[test]
fn version_rows_that_need_a_person_conflict() {
    let row = |v: &str, s: &str| format!("| {v} | 2031-02-01 | {s} |");
    // (what, our new row, their new row), both on top of the table.
    let cases = [
        ("R2: one version twice", "1.4.1", "1.4.1"),
        ("one version spelled twice", "1.5", "1.5.0"),
        ("one version, with and without v", "1.5.0", "v1.5.0"),
        ("a pre-release", "1.4.1", "1.5.0-rc.1"),
        ("not a version", "1.4.1", "Unreleased"),
    ];
    let base = releases(&[V1, V0]);
    for (what, o, t) in cases {
        let ours = releases(&[&row(o, "Oil the hinge"), V1, V0]);
        let theirs = releases(&[&row(t, "Add a lock"), V1, V0]);
        conflicts(what, &base, &ours, &theirs);
    }
    // No higher than a row already there.
    let ours = releases(&[&row("1.3.10", "a"), V1, V0]);
    let theirs = releases(&[&row("1.3.11", "b"), V1, V0]);
    conflicts("below the last release", &base, &ours, &theirs);
    // One side's own rows are out of order.
    let ours = releases(&[&row("1.4.1", "a"), &row("1.4.2", "b"), V1, V0]);
    let theirs = releases(&[&row("1.5.0", "c"), V1, V0]);
    conflicts("not highest first", &base, &ours, &theirs);
    // Oldest first: neither order of the new rows is the documented one.
    let base = releases(&[V0, V1]);
    let ours = releases(&[V0, V1, &row("1.4.1", "a")]);
    let theirs = releases(&[V0, V1, &row("1.5.0", "b")]);
    conflicts("oldest first", &base, &ours, &theirs);
    // Ours renumbers the row theirs adds one on top of.
    let base = releases(&[V1, V0]);
    let ours = releases(&[&row("1.4.1", "Add a lid"), V0]);
    let theirs = releases(&[&row("1.5.0", "b"), V1, V0]);
    conflicts("renumbered", &base, &ours, &theirs);
}

#[test]
fn versions_that_cannot_be_ordered_conflict_under_any_header() {
    let row = |v: &str, s: &str| format!("| {v} | 2031-02-01 | {s} |");
    // (the old version, ours, theirs)
    for (old, o, t) in [
        ("1.5.0-rc.1", "1.5.0-rc.2", "1.5.0-rc.3"),
        ("release-1.4.0", "release-1.4.1", "release-1.4.2"),
        ("tool@1.4.0", "tool@1.4.1", "tool@1.4.2"),
        ("1.4_0", "1.4_1", "1.4_2"),
        ("1.4~0", "1.4~1", "1.4~2"),
        ("1.x", "2.x", "3.x"),
        ("v1", "v2", "v3"),
        ("Beta 1", "Beta 2", "Beta 3"),
        ("first", "[1.5.0-rc.2](a)", "**1.5.0-rc.3**"),
    ] {
        let tags = |rows: &[&str]| table("| Tag | Date | Subject |", rows);
        let old = row(old, "Add a lid");
        conflicts(
            o,
            &tags(&[&old]),
            &tags(&[&row(o, "Oil the hinge"), &old]),
            &tags(&[&row(t, "Add a lock"), &old]),
        );
    }
}

#[test]
fn versions_in_another_column_conflict() {
    // (header, the old cell, ours, theirs)
    for (header, old, o, t) in [
        ("Version", "1.4.0", "1.4.1", "1.4.1"),
        ("Version", "1.4.0", "1.4.1", "1.4.2"),
        ("Version", "first", "second", "third"),
        ("Tag", "1.4.0", "1.4.1", "1.4.1"),
        ("Tag", "none", "[v1.4.1](a)", "`1.4.1`"),
        ("Tag", "none", "Tool 1.4.1-rc.1", "Tool 1.4.1-rc.2"),
        ("Notes", "none", "1.4.1: oil the old hinge", "1.4.1: add a new lock"),
    ] {
        let log = |rows: &[&str]| table(&format!("| Date | {header} | Change |"), rows);
        let old = format!("| 2031-01-05 | {old} | lid |");
        let ours = format!("| 2031-02-01 | {o} | oil |");
        let theirs = format!("| 2031-02-02 | {t} | lock |");
        conflicts(
            &format!("{header}: {o}, {t}"),
            &log(&[&old]),
            &log(&[&ours, &old]),
            &log(&[&theirs, &old]),
        );
    }
    // Prose that mentions a version is no version.
    let jobs = "| `jobs` | Threads, needs at least 1.4.1 to work | 1 |";
    clean(
        "prose",
        [
            &inputs(&[COLOR]),
            &inputs(&[COLOR, jobs]),
            &inputs(&[COLOR, QUIET]),
        ],
        &inputs(&[COLOR, jobs, QUIET]),
        &inputs(&[COLOR, QUIET, jobs]),
    );
}

#[test]
fn one_first_cell_in_two_spellings_conflicts() {
    let base = inputs(&[COLOR]);
    let row = |k: &str, s: &str| format!("| {k} | {s} | none |");
    for (a, b) in [
        ("foo_bar", r"foo\_bar"),
        ("foo_bar", "`foo_bar`"),
        ("foo_bar", "foo&#95;bar"),
        ("foo", "_foo_"),
        ("foo", "__Foo__"),
        ("foo", "~~foo~~"),
        ("foo", "[foo][1]"),
        ("foo", "[foo][]"),
        ("foo", "[foo]"),
        ("foo", "foo[^1]"),
        ("foo", "[foo](a_(b))"),
        ("foo", r"[foo](a\)b)"),
        ("foo", "[foo](a \"b)\")"),
        ("foo", "[foo](<a)b>)"),
        ("foo", "![foo](a.png)"),
        ("foo", "<b>foo</b>"),
        ("foo", "foo<!-- new -->"),
        ("foo", "foo&nbsp;"),
        ("foo bar", "foo  bar"),
        ("foo", "foo:"),
        ("foo", "`foo`:"),
        ("`<id>`", "&lt;id&gt;"),
        ("`<id>`", r"\<id>"),
    ] {
        conflicts(
            &format!("{a}, {b}"),
            &base,
            &inputs(&[COLOR, &row(a, "one")]),
            &inputs(&[COLOR, &row(b, "two")]),
        );
    }
    // Different names stay different, `<` in code included.
    let (a, b) = (row("`--in <path>`", "one"), row("[`--out`](a_(b))", "two"));
    clean(
        "two names",
        [&base, &inputs(&[COLOR, &a]), &inputs(&[COLOR, &b])],
        &inputs(&[COLOR, &a, &b]),
        &inputs(&[COLOR, &b, &a]),
    );
}

#[test]
fn rows_both_sides_touch_conflict() {
    let base = inputs(&[COLOR, DEPTH, JOBS]);
    let cases: [(&str, Rows, Rows); 9] = [
        (
            "the same cell",
            &[COLOR, "| `depth` | How deep to look | 4 |", JOBS],
            &[COLOR, "| `depth` | How deep to look | 5 |", JOBS],
        ),
        (
            "two cells of one row",
            &[COLOR, "| `depth` | How deep to look | 4 |", JOBS],
            &[COLOR, "| `depth` | How far to look | 3 |", JOBS],
        ),
        (
            "removed and edited",
            &[COLOR, JOBS],
            &[COLOR, "| `depth` | How deep to look | 5 |", JOBS],
        ),
        (
            "renamed twice",
            &[COLOR, "| `levels` | How deep to look | 3 |", JOBS],
            &[COLOR, "| `max-depth` | How deep to look | 3 |", JOBS],
        ),
        (
            "one new first cell, two texts",
            &[COLOR, DEPTH, JOBS, QUIET],
            &[COLOR, DEPTH, JOBS, "| `quiet` | Print nothing | no |"],
        ),
        (
            "one new first cell, spelled twice",
            &[COLOR, DEPTH, JOBS, QUIET],
            &[COLOR, DEPTH, JOBS, "| **[Quiet](#quiet)** | Print nothing | no |"],
        ),
        (
            "one new first cell in two places",
            &[COLOR, DEPTH, JOBS, QUIET],
            &[QUIET, COLOR, DEPTH, "| `jobs` | Threads | 2 |"],
        ),
        (
            "a repeated first cell",
            &[COLOR, DEPTH, JOBS, "| `color` | Again | no |"],
            &[COLOR, DEPTH, JOBS, QUIET],
        ),
        (
            "reordered",
            &[DEPTH, COLOR, JOBS],
            &[COLOR, "| `depth` | How deep to look | 5 |", JOBS],
        ),
    ];
    for (what, ours, theirs) in cases {
        conflicts(what, &base, &inputs(ours), &inputs(theirs));
    }
    // An old repeated first cell: which one an edit means can't be told.
    let twice = "| `color` | Again | no |";
    conflicts(
        "repeated in the base",
        &inputs(&[COLOR, twice, DEPTH]),
        &inputs(&[COLOR, twice, DEPTH, JOBS]),
        &inputs(&[COLOR, twice, DEPTH, QUIET]),
    );
}

#[test]
fn a_changed_header_conflicts() {
    let base = inputs(&[COLOR, DEPTH]);
    let ours = table(
        "| Input | Meaning | Default | Since |",
        &[
            "| `color` | Paint the output | `auto` | 1 |",
            "| `depth` | How deep to look | 3 | 1 |",
        ],
    );
    let theirs = inputs(&[COLOR, DEPTH, QUIET]);
    conflicts("a column added", &base, &ours, &theirs);
    let ours = inputs(&[COLOR, DEPTH, JOBS]).replace("| Default |", "| Standard |");
    conflicts("a column renamed", &base, &ours, &theirs);
    let ours = inputs(&[COLOR, DEPTH, JOBS]).replacen("| --- |", "| :-: |", 1);
    conflicts("a column aligned", &base, &ours, &theirs);
}

#[test]
fn a_row_moved_to_another_table_and_deleted_is_not_restored() {
    let two = |a: &[&str], b: &[&str]| {
        let second = table("| Flag | Meaning | Default |", b);
        inputs(a) + second.strip_prefix("# Tool\n").unwrap()
    };
    let base = two(&[COLOR, DEPTH], &[JOBS]);
    let ours = two(&[DEPTH], &[JOBS, COLOR]);
    let theirs = two(&[DEPTH], &[JOBS, QUIET]);
    conflicts("moved and deleted", &base, &ours, &theirs);
    // Without the move both tables merge.
    let ours = two(&[COLOR, DEPTH], &["| `jobs` | Threads | 2 |"]);
    let want = two(&[DEPTH], &["| `jobs` | Threads | 2 |", QUIET]);
    clean("two tables", [&base, &ours, &theirs], &want, &want);
    // Two tables with one header can't be told apart.
    let same = |t: &str| t.replace("| Flag |", "| Input |");
    let [base, ours, theirs] = [base, ours, theirs].map(|t| same(&t));
    conflicts("one header twice", &base, &ours, &theirs);
}

#[test]
fn tables_in_code_and_comments_are_text() {
    for (open, close) in [("```", "```"), ("<!--", "-->")] {
        let hide = |rows: &[&str]| {
            inputs(rows)
                .replace("| Input |", &format!("{open}\n| Input |"))
                .replace("\n\nAfter", &format!("\n{close}\n\nAfter"))
        };
        conflicts(
            open,
            &hide(&[COLOR, DEPTH]),
            &hide(&[COLOR, DEPTH, JOBS]),
            &hide(&[COLOR, DEPTH, QUIET]),
        );
    }
}

#[test]
fn line_endings() {
    let crlf = |t: &str| t.replace('\n', "\r\n");
    let base = inputs(&[COLOR]);
    let ours = inputs(&[COLOR, JOBS]);
    let theirs = inputs(&[COLOR, QUIET]);
    clean(
        "crlf",
        [&crlf(&base), &crlf(&ours), &crlf(&theirs)],
        &crlf(&inputs(&[COLOR, JOBS, QUIET])),
        &crlf(&inputs(&[COLOR, QUIET, JOBS])),
    );
    conflicts("one side crlf", &base, &crlf(&ours), &theirs);
    let half = ours.replacen('\n', "\r\n", 3);
    conflicts("mixed", &base, &half, &theirs);
    // The table ends the file, without a final newline.
    let cut = |t: &str| t.strip_suffix("\n\nAfter.\n").unwrap().to_owned();
    conflicts("no final newline", &cut(&base), &cut(&ours), &cut(&theirs));
}

#[test]
fn odd_rows() {
    let base = inputs(&[COLOR]);
    let theirs = inputs(&[COLOR, QUIET]);
    // An escaped pipe is part of its cell.
    let row = r"| `sep` | Such as `a\|b` | none |";
    clean(
        "escaped pipe",
        [&base, &inputs(&[COLOR, row]), &theirs],
        &inputs(&[COLOR, row, QUIET]),
        &inputs(&[COLOR, QUIET, row]),
    );
    for row in [
        r"| `sep` | Such as `a\\|b` | none |",
        "| `sep` | too few |",
        "| `sep` | one | too | many |",
        "| `sep` | no closing pipe | none",
        "`sep` | no opening pipe | none |",
        r"| `sep` | escaped end | none \|",
        "| | no first cell | none |",
        "|",
        "||",
        "text right below",
        "</details>",
        "    | `sep` | indented | none |",
    ] {
        conflicts(row, &base, &inputs(&[COLOR, row]), &theirs);
    }
}

fn list(items: &[&str]) -> String {
    format!("# Tool\n\nIt can:\n\n{}\n\nAfter.\n", items.join("\n"))
}

#[test]
fn list_items_merge() {
    let base = list(&["- cut", "- fold", "- glue"]);
    let want = list(&["- cut twice", "- fold flat", "- glue"]);
    clean(
        "neighbours edited",
        [
            &base,
            &list(&["- cut twice", "- fold", "- glue"]),
            &list(&["- cut", "- fold flat", "- glue"]),
        ],
        &want,
        &want,
    );
    clean(
        "an item each, with a nested line",
        [
            &base,
            &list(&["- cut", "- fold", "- glue", "- **Ink**: blue", "  - or red"]),
            &list(&["- cut", "- fold", "- glue", "- **Tape**: clear"]),
        ],
        &list(&[
            "- cut",
            "- fold",
            "- glue",
            "- **Ink**: blue",
            "  - or red",
            "- **Tape**: clear",
        ]),
        &list(&[
            "- cut",
            "- fold",
            "- glue",
            "- **Tape**: clear",
            "- **Ink**: blue",
            "  - or red",
        ]),
    );
}

#[test]
fn list_items_about_one_thing_conflict() {
    let base = list(&["- cut", "- fold"]);
    let cases: [(&str, Rows, Rows); 13] = [
        ("one item edited", &["- cut", "- fold up"], &["- cut", "- fold down"]),
        ("removed and edited", &["- cut"], &["- cut", "- fold down"]),
        (
            "one bold lead",
            &["- cut", "- fold", "- **Ink**: blue"],
            &["- cut", "- fold", "- **ink** is red"],
        ),
        (
            "one lead before a colon",
            &["- cut", "- fold", "- Ink: blue"],
            &["- cut", "- fold", "- Ink: red"],
        ),
        (
            "one linked lead",
            &["- cut", "- fold", "- [Ink](a.md) blue"],
            &["- cut", "- fold", "- `ink` red"],
        ),
        (
            "versions",
            &["- cut", "- fold", "- 1.2.0: blue"],
            &["- cut", "- fold", "- 1.3.0: red"],
        ),
        (
            "versions without a colon",
            &["- cut", "- fold", "- v1.2.0 blue"],
            &["- cut", "- fold", "- v1.3.0 red"],
        ),
        (
            "versions after a word",
            &["- cut", "- fold", "- Version 1.2 is out"],
            &["- cut", "- fold", "- Version 1.3 is out"],
        ),
        (
            "one lead before a dash",
            &["- cut", "- fold", "- Ink \u{2014} blue"],
            &["- cut", "- fold", "- Ink \u{2014} red"],
        ),
        (
            "one lead before a hyphen and a colon",
            &["- cut", "- fold", "- Ink - blue: dark"],
            &["- cut", "- fold", "- Ink: red"],
        ),
        (
            "a repeated item",
            &["- cut", "- fold", "- cut"],
            &["- cut", "- fold", "- glue"],
        ),
        (
            "text right below",
            &["- cut", "- fold", "and more"],
            &["- cut", "- fold", "- ink"],
        ),
        (
            "code in an item",
            &["- cut", "- fold", "- ```", "  x", "  ```"],
            &["- cut", "- fold", "- ink"],
        ),
    ];
    for (what, ours, theirs) in cases {
        conflicts(what, &base, &list(ours), &list(theirs));
    }
    conflicts(
        "blank lines between items",
        &list(&["- cut", "", "- fold"]),
        &list(&["- cut", "", "- fold", "", "- glue"]),
        &list(&["- cut", "", "- fold", "", "- ink"]),
    );
    // Numbered steps have an order that a merge can't know.
    conflicts(
        "numbered",
        &list(&["1. cut"]),
        &list(&["1. cut", "2. fold"]),
        &list(&["1. cut", "2. glue"]),
    );
}

#[test]
fn one_new_item_in_two_spellings_conflicts() {
    let cases: [(&str, Rows, Rows); 14] = [
        ("checkbox state", &["- [ ] add tape"], &["- [x] add tape"]),
        ("checkbox or none", &["- add tape"], &["- [ ] add tape"]),
        ("trailing space", &["- add tape"], &["- add tape "]),
        (
            "trailing space, nested lines",
            &["- add tape ", "  - clear"],
            &["- add tape", "  - brown"],
        ),
        (
            "nested on one side only",
            &["- add tape", "  - clear"],
            &["- add tape"],
        ),
        ("letter case", &["- add tape"], &["- Add Tape"]),
        ("code marks", &["- add tape"], &["- add `tape`"]),
        ("bold marks", &["- add tape"], &["- add **tape**"]),
        ("link target", &["- see [tape](a.md)"], &["- see [tape](b.md)"]),
        ("final period", &["- add tape"], &["- add tape."]),
        ("wrapped", &["- add", "  tape"], &["- add tape"]),
        ("a lead and a whole item", &["- tape"], &["- Tape: clear"]),
        ("a character reference", &["- add tape"], &["- add&nbsp;tape"]),
        ("HTML", &["- add tape"], &["- add <b>tape</b>"]),
    ];
    let old: Rows = &["- cut", "- fold"];
    for (what, ours, theirs) in cases {
        let with = |new: Rows| list(&[old, new].concat());
        conflicts(what, &list(old), &with(ours), &with(theirs));
    }
    // In two places, where nothing else conflicts.
    let apart = |tape: &str| {
        (
            list(&["- add tape", "- cut twice", "- fold", "- glue"]),
            list(&["- cut", "- fold flat", "- glue", tape]),
        )
    };
    let base = list(&["- cut", "- fold", "- glue"]);
    let (ours, theirs) = apart("- Add tape");
    conflicts("in two places", &base, &ours, &theirs);
    // Another name in the same place merges.
    let (ours, theirs) = apart("- add ink");
    let want = list(&["- add tape", "- cut twice", "- fold flat", "- glue", "- add ink"]);
    clean("two names in two places", [&base, &ours, &theirs], &want, &want);
    let (tape, ink) = ("- add tape", "- add **ink**");
    clean(
        "two names",
        [
            &list(old),
            &list(&["- cut", "- fold", tape]),
            &list(&["- cut", "- fold", ink]),
        ],
        &list(&["- cut", "- fold", tape, ink]),
        &list(&["- cut", "- fold", ink, tape]),
    );
}

/// A section of lists, each under its intro line.
fn lists(of: &[(&str, Rows)]) -> String {
    let lists = of
        .iter()
        .map(|(intro, items)| format!("{intro}:\n\n{}\n", items.join("\n")))
        .collect::<Vec<_>>();
    format!("# Tool\n\n{}\nAfter.\n", lists.join("\n"))
}

#[test]
fn a_list_that_took_another_ones_place_conflicts() {
    // (what, the base's two lists, ours, the first list of theirs)
    type Lists<'a> = [(&'a str, Rows<'a>); 2];
    let glue: Rows = &["- glue", "- ink"];
    let cases: [(&str, Lists, Lists, Rows); 3] = [
        (
            "shifted",
            [("Fixes", &["- cut", "- fold"]), ("Chores", glue)],
            [("Chores", glue), ("Docs", &["- nails", "- oil"])],
            &["- cut", "- fold", "- tape"],
        ),
        (
            "shifted, with an item in both lists",
            [
                ("Fixes", &["- cut", "- tidy"]),
                ("Chores", &["- tidy", "- glue"]),
            ],
            [("Chores", &["- tidy", "- glue"]), ("Docs", &["- nails"])],
            &["- cut", "- tidy", "- tape"],
        ),
        (
            "joined",
            [("Fixes", &["- cut", "- fold"]), ("Chores", glue)],
            [
                ("Fixes", &["- cut", "- fold", "- glue", "- ink"]),
                ("Docs", &["- nails"]),
            ],
            &["- cut", "- fold", "- tape"],
        ),
    ];
    for (what, base, ours, fixes) in cases {
        let theirs = [("Fixes", fixes), base[1]];
        conflicts(what, &lists(&base), &lists(&ours), &lists(&theirs));
        // The same with a table between the two lists.
        let apart = |of: &Lists| {
            let second = format!("\n{}:", of[1].0);
            let table = format!("\n| Input | Meaning |\n| --- | --- |\n| a | b |\n{second}");
            lists(of).replacen(&second, &table, 1)
        };
        conflicts(
            &format!("{what}, around a table"),
            &apart(&base),
            &apart(&ours),
            &apart(&theirs),
        );
    }
}

#[test]
fn replaced_on_one_side_and_extended_on_the_other_conflicts() {
    conflicts(
        "a list",
        &list(&["- cut", "- fold"]),
        &list(&["- ink", "- tape"]),
        &list(&["- cut", "- fold", "- glue"]),
    );
    conflicts(
        "a table",
        &inputs(&[COLOR, DEPTH]),
        &inputs(&[JOBS]),
        &inputs(&[COLOR, DEPTH, QUIET]),
    );
}

#[test]
fn one_of_two_lists_merges() {
    let chores = ("Chores", &["- glue", "- ink"] as Rows);
    let with = |fixes: Rows| lists(&[("Fixes", fixes), chores]);
    clean(
        "both append to the first",
        [
            &with(&["- cut", "- fold"]),
            &with(&["- cut", "- fold", "- nails"]),
            &with(&["- cut", "- fold", "- tape"]),
        ],
        &with(&["- cut", "- fold", "- nails", "- tape"]),
        &with(&["- cut", "- fold", "- tape", "- nails"]),
    );
}

/// A file with one block (a table or a list) under each heading.
fn sections(of: &[(&str, &str)]) -> String {
    let parts: Vec<_> = of
        .iter()
        .map(|(title, block)| format!("## {title}\n\n{block}\n"))
        .collect();
    format!("# Tool\n\n{}", parts.join("\n"))
}

#[test]
fn moved_to_another_section_and_deleted_is_not_restored() {
    const HEAD: &str = "| Input | Meaning |\n| --- | --- |";
    let rows = |rows: Rows| format!("{HEAD}\n{}", rows.join("\n"));
    let items = |items: Rows| items.join("\n");
    let (model, mode, token) = ("| `model` | a |", "| `mode` | b |", "| `token` | c |");
    let (old, legacy) = ("| `old` | d |", "| `legacy` | e |");
    // (what, the source's items with the moved one second, the destination's
    // item, the moved one as it reads there, what theirs adds there)
    let row_moves = [
        ("a row", mode),
        ("a row edited on the way", "| `mode` | b, use `model` |"),
        ("a row respelled on the way", "| **mode** | gone |"),
    ];
    let item_moves = [
        ("an item", "- mode: b", "- mode: b"),
        ("an item without a lead", "- pick a mode", "- pick a mode"),
        ("an item edited on the way", "- `mode`: b", "- `mode`: b, use `model`"),
        ("an item ticked off on the way", "- [ ] pick a mode", "- [x] pick a mode"),
    ];
    let mut cases = Vec::new();
    for (what, moved) in row_moves {
        cases.push((
            what,
            [rows(&[model, mode, token]), rows(&[model, token])],
            [rows(&[old]), rows(&[old, moved]), rows(&[old, legacy])],
        ));
    }
    for (what, item, moved) in item_moves {
        cases.push((
            what,
            [items(&["- model", item, "- token"]), items(&["- model", "- token"])],
            [items(&["- old"]), items(&["- old", moved]), items(&["- old", "- legacy"])],
        ));
    }
    cases.push((
        "an item to a list with another marker",
        [items(&["- model", "- mode", "- token"]), items(&["- model", "- token"])],
        [items(&["* old"]), items(&["* old", "* mode"]), items(&["* old", "* legacy"])],
    ));
    cases.push((
        "a row to a list",
        [rows(&[model, mode, token]), rows(&[model, token])],
        [items(&["- old"]), items(&["- old", "- `mode`: b"]), items(&["- old", "- legacy"])],
    ));
    for (what, [full, cut], [dest, moved, added]) in &cases {
        for down in [true, false] {
            let file = |source: &str, dest: &str| {
                let (a, b) = (("Inputs", source), ("Deprecated inputs", dest));
                sections(&if down { [a, b] } else { [b, a] })
            };
            conflicts(
                &format!("{what}, down: {down}"),
                &file(full, dest),
                &file(cut, moved),
                &file(cut, added),
            );
        }
        // Moved to a section of its own, while another section merges by row.
        let file = |source: &str, dest: &str, new: &[(&str, &str)]| {
            sections(&[&[("Inputs", source), ("Outputs", dest)], new].concat())
        };
        let new = moved.lines().last().unwrap();
        let new = if new.starts_with('|') {
            rows(&[new])
        } else {
            new.to_owned()
        };
        let (x, y) = (rows(&[old, "| `x` | x |"]), rows(&[old, "| `y` | y |"]));
        conflicts(
            &format!("{what}, to a new section"),
            &file(full, &rows(&[old]), &[]),
            &file(cut, &x, &[("Deprecated inputs", &new)]),
            &file(cut, &y, &[]),
        );
    }
}

#[test]
fn moved_to_two_other_sections_is_not_doubled() {
    let file = |a: Rows, b: Rows, c: Rows| {
        let of = |rows: Rows| format!("| Input | Meaning |\n| --- | --- |\n{}", rows.join("\n"));
        sections(&[("Inputs", &of(a)), ("Old", &of(b)), ("Rare", &of(c))])
    };
    let [a, b, c, mode, x, y] =
        ["a", "b", "c", "mode", "x", "y"].map(|k| format!("| `{k}` | {k} |"));
    let [a, b, c, mode, x, y] = [&a, &b, &c, &mode, &x, &y].map(String::as_str);
    conflicts(
        "one row, two destinations",
        &file(&[a, mode], &[b], &[c]),
        &file(&[a], &[b, mode], &[c, x]),
        &file(&[a], &[b], &[c, y, "| `mode` | seldom |"]),
    );
}

#[test]
fn a_move_that_the_other_side_left_alone_merges() {
    let file = |a: Rows, b: Rows| {
        let of = |rows: Rows| format!("| Input | Meaning |\n| --- | --- |\n{}", rows.join("\n"));
        sections(&[("Inputs", &of(a)), ("Old", &of(b))])
    };
    let [a, z, b, mode, new] = ["a", "z", "b", "mode", "new"].map(|k| format!("| `{k}` | {k} |"));
    let [a, z, b, mode, new] = [&a, &z, &b, &mode, &new].map(String::as_str);
    clean(
        "moved, and a row added at the destination",
        [
            &file(&[a, mode, z], &[b]),
            &file(&[a, z], &[b, mode]),
            &file(&[a, mode, z], &[b, new]),
        ],
        &file(&[a, z], &[b, mode, new]),
        &file(&[a, z], &[b, new, mode]),
    );
    // One name in two sections is two rows.
    clean(
        "one name added to both sections",
        [
            &file(&[a], &[b]),
            &file(&[a, z], &[b, mode]),
            &file(&[a, new], &[b, z]),
        ],
        &file(&[a, z, new], &[b, mode, z]),
        &file(&[a, new, z], &[b, z, mode]),
    );
}

/// One side adds `mode` at the top and the other at the bottom, so the line
/// merge of that table or list is clean and keeps both; only the part next to
/// it is merged by row.
#[test]
fn one_name_added_to_a_part_the_line_merge_handles_conflicts() {
    let rows = |rows: Rows| format!("| Input | Meaning |\n| --- | --- |\n{}", rows.join("\n"));
    let items = |items: Rows| items.join("\n");
    let old_rows: Rows = &["| `a` | a |", "| `b` | b |", "| `c` | c |"];
    let old_items: Rows = &["- cut", "- fold", "- glue"];
    // The part merged by row, in each version.
    let outputs = ["", "| `x` | x |", "| `y` | y |"]
        .map(|new| rows(&["| `old` | d |", new]).trim_end().to_owned());
    type Way<'a> = (&'a str, &'a dyn Fn(&str) -> String);
    let ways: [Way; 3] = [
        ("another section", &|part| sections(&[("Inputs", part), ("Outputs", "@")])),
        ("another section above", &|part| sections(&[("Outputs", "@"), ("Inputs", part)])),
        ("a table below", &|part| sections(&[("Inputs", &format!("{part}\n\nOutputs:\n\n@"))])),
    ];
    let row_cases: [(&str, Rows, Rows); 8] = [
        ("two texts", &["| `mode` | one |"], &["| `mode` | two |"]),
        ("one text twice", &["| `mode` | one |"], &["| `mode` | one |"]),
        ("two spellings", &["| `mode` | one |"], &["| **Mode**: | two |"]),
        ("HTML", &["| `mode` | one |"], &["| <b>mode</b> | two |"]),
        ("a character reference", &["| my mode | one |"], &["| my&nbsp;mode | two |"]),
        ("one version", &["| 1.5 | one |"], &["| v1.5.0 | two |"]),
        ("without a first cell", &["| | one |"], &["| | two |"]),
        (
            "among others",
            &["| `mode` | one |", "| `p` | p |"],
            &["| `q` | q |", "| `mode` | two |"],
        ),
    ];
    let item_cases: [(&str, Rows, Rows); 9] = [
        ("two texts", &["- mode: one"], &["- mode: two"]),
        ("a lead and a whole item", &["- mode"], &["- `mode` two"]),
        ("a bold start", &["- **add** tape"], &["- add tape"]),
        ("checkbox state", &["- [ ] add tape"], &["- [x] add tape"]),
        ("final period", &["- add tape"], &["- Add tape."]),
        ("wrapped", &["- add", "  tape"], &["- add tape"]),
        ("wrapped, nested lines", &["- add", "  tape", "  - clear"], &["- add tape"]),
        ("wrapped lead", &["- **add", "  tape** one"], &["- **add tape** two"]),
        ("HTML", &["- add tape"], &["- add", "  <b>tape</b>"]),
    ];
    let check = |what: &str, base: &str, ours: &str, theirs: &str| {
        for (way, file) in ways {
            // Outputs may not share a header with the table above it.
            let with = |part: &str, k: usize| {
                file(part).replace('@', &outputs[k].replace("| Input |", "| Output |"))
            };
            conflicts(
                &format!("{what}, {way}"),
                &with(base, 0),
                &with(ours, 1),
                &with(theirs, 2),
            );
        }
    };
    for (what, top, bottom) in row_cases {
        let (base, ours, theirs) = (
            rows(old_rows),
            rows(&[top, old_rows].concat()),
            rows(&[old_rows, bottom].concat()),
        );
        check(&format!("a row, {what}"), &base, &ours, &theirs);
        // The same in a table without outer pipes, and in a quoted one.
        if what == "two texts" {
            let bare = |t: &str| t.replace("\n| ", "\n").replace(" |\n", "\n");
            let bare = |t: &str| bare(&format!("\n{t}\n")).trim().to_owned();
            check("a row without outer pipes", &bare(&base), &bare(&ours), &bare(&theirs));
            let quoted = |t: &str| format!("> {}", t.replace('\n', "\n> "));
            check("a quoted row", &quoted(&base), &quoted(&ours), &quoted(&theirs));
        }
    }
    for (what, top, bottom) in item_cases {
        check(
            &format!("an item, {what}"),
            &items(old_items),
            &items(&[top, old_items].concat()),
            &items(&[old_items, bottom].concat()),
        );
    }
    check(
        "a numbered step",
        "1. cut\n1. fold\n1. glue",
        "1. mode: one\n1. cut\n1. fold\n1. glue",
        "1. cut\n1. fold\n1. glue\n1. mode: two",
    );
    check(
        "a nested item",
        "- cut\n  - a\n  - b\n  - c",
        "- cut\n  - mode: one\n  - a\n  - b\n  - c",
        "- cut\n  - a\n  - b\n  - c\n  - mode: two",
    );
}

/// The check above is about one name added by both sides, nothing else.
#[test]
fn other_changes_next_to_a_part_merged_by_row_merge() {
    let rows = |head: &str, rows: Rows| {
        format!("| {head} | Meaning |\n| --- | --- |\n{}", rows.join("\n"))
    };
    let [a, b, c, old, x, y] =
        ["a", "b", "c", "old", "x", "y"].map(|k| format!("| `{k}` | {k} |"));
    let [a, b, c, old, x, y] = [&a, &b, &c, &old, &x, &y].map(String::as_str);
    let (one, two) = ("| `mode` | one |", "| `mode` | two |");
    let file = |inputs: Rows, items: Rows, outputs: Rows| {
        sections(&[
            ("Inputs", &rows("Input", inputs)),
            ("Steps", &items.join("\n")),
            ("Outputs", &rows("Output", outputs)),
        ])
    };
    let steps: Rows = &["- cut", "- fold", "- glue"];
    // The rows of the inputs, and the steps.
    type File<'a> = [Rows<'a>; 2];
    let cases: [(&str, File, File, File); 4] = [
        (
            "two names",
            [&[one, a, b, c], &["- mode: one", "- cut", "- fold", "- glue"]],
            [&[a, b, c, x], &["- cut", "- fold", "- glue", "- ink: two"]],
            [
                &[one, a, b, c, x],
                &["- mode: one", "- cut", "- fold", "- glue", "- ink: two"],
            ],
        ),
        (
            "one row and one item, added alike",
            [&[one, a, b, c], &["- mode", "- cut", "- fold", "- glue"]],
            [&[one, a, b, c, x], &["- mode", "- cut", "- fold", "- glue"]],
            [&[one, a, b, c, x], &["- mode", "- cut", "- fold", "- glue"]],
        ),
        (
            "one name in two sections",
            [&[one, a, b, c], steps],
            [&[a, b, c], &["- cut", "- fold", "- glue", "- mode: two"]],
            [&[one, a, b, c], &["- cut", "- fold", "- glue", "- mode: two"]],
        ),
        (
            "HTML that one side adds alone",
            [&["| <b>mode</b> | one |", a, b, c], steps],
            [&[a, b, c], steps],
            [&["| <b>mode</b> | one |", a, b, c], steps],
        ),
    ];
    for (what, ours, theirs, want) in cases {
        clean(
            what,
            [
                &file(&[a, b, c], steps, &[old]),
                &file(ours[0], ours[1], &[old, x]),
                &file(theirs[0], theirs[1], &[old, y]),
            ],
            &file(want[0], want[1], &[old, x, y]),
            &file(want[0], want[1], &[old, y, x]),
        );
    }
    // An existing `mode` edited in the other table is no new one.
    clean(
        "added to one section, edited in another",
        [
            &file(&[a, b, c], steps, &[one, old]),
            &file(&[two, a, b, c], steps, &[one, old, x]),
            &file(&[a, b, c], steps, &[two, old, y]),
        ],
        &file(&[two, a, b, c], steps, &[two, old, x, y]),
        &file(&[two, a, b, c], steps, &[two, old, y, x]),
    );
}

/// A block (a one-row table or a list), alone and with the row or item that
/// ours and theirs add to it.
const BLOCKS: [(&str, [&str; 3]); 2] = [
    (
        "a list",
        [
            "- cut\n- fold",
            "- cut\n- fold\n- glue",
            "- cut\n- fold\n- ink",
        ],
    ),
    (
        "a table",
        [
            "| Input | Meaning |\n| --- | --- |\n| `a` | a |",
            "| Input | Meaning |\n| --- | --- |\n| `a` | a |\n| `x` | x |",
            "| Input | Meaning |\n| --- | --- |\n| `a` | a |\n| `y` | y |",
        ],
    ),
];

/// A section of paragraphs and blocks.
fn page(parts: &[&str]) -> String {
    let parts: Vec<_> = parts.iter().filter(|p| !p.is_empty()).copied().collect();
    format!("# Tool\n\n{}\n", parts.join("\n\n"))
}

/// A paragraph long enough that git keeps the block and moves the paragraph.
const LONG: &str = "\
The lid opens to the left.
Hold the grip while it turns.
A click tells you it is shut.
Do not force the hinge.
Wipe the blade after each use.
Store it in a dry place.
Keep it away from heat.
Ask for help when it jams.";
const SHORT: &str = "Hold the grip while it turns.";

#[test]
fn text_moved_past_a_block_and_deleted_is_not_restored() {
    for (block, [old, more, other]) in BLOCKS {
        for down in [false, true] {
            let at = |text: &str, below: bool, block: &str| {
                let (a, b) = if below { ("", text) } else { (text, "") };
                page(&["Intro.", a, block, b, "After."])
            };
            conflicts(
                &format!("{block}, down: {down}"),
                &at(LONG, !down, old),
                &at(LONG, down, old),
                &at("", down, old),
            );
            for text in [LONG, SHORT] {
                conflicts(
                    &format!("{block}, down: {down}, with additions: {text}"),
                    &at(text, !down, old),
                    &at(text, down, more),
                    &at("", down, other),
                );
            }
            // (what, the paragraph as it reads where ours moved it)
            for (what, moved) in [
                ("bold", "Hold the **grip** while it turns."),
                ("letter case", "hold the grip while it turns."),
                ("quoted", "> Hold the grip while it turns."),
                ("reworded", "Always hold the grip."),
            ] {
                conflicts(
                    &format!("{block}, down: {down}, {what}"),
                    &at(SHORT, !down, old),
                    &at(moved, down, more),
                    &at("", down, other),
                );
            }
        }
    }
}

#[test]
fn a_long_text_moved_with_an_edit_and_deleted_is_not_restored() {
    let edited = LONG.replace("Do not force", "Never force");
    for (block, [old, more, other]) in BLOCKS {
        conflicts(
            block,
            &page(&["Intro.", old, LONG, "After."]),
            &page(&["Intro.", &edited, more, "After."]),
            &page(&["Intro.", other, "After."]),
        );
    }
}

/// The line joins the list as an item, where the other side deleted it.
#[test]
fn text_that_became_an_item_and_was_deleted_is_not_restored() {
    conflicts(
        "to an item",
        &page(&["Intro.", "- cut\n- fold", SHORT, "After."]),
        &page(&["Intro.", &format!("- cut\n- fold\n- {SHORT}"), "After."]),
        &page(&["Intro.", "- cut\n- fold\n- ink", "After."]),
    );
}

#[test]
fn text_moved_to_two_places_is_not_doubled() {
    // Longer than the moved text, so git sees the text move, not the intro.
    let intro: String = (1..=12).map(|n| format!("Step {n} of the intro.\n")).collect();
    let intro = intro.trim_end();
    for (block, [old, more, other]) in BLOCKS {
        for (text, ours, theirs) in [(LONG, old, old), (LONG, more, other), (SHORT, more, other)] {
            conflicts(
                &format!("{block}, {ours}: {text}"),
                &page(&[intro, text, old, "After."]),
                &page(&[text, intro, ours, "After."]),
                &page(&[intro, theirs, text, "After."]),
            );
        }
    }
}

#[test]
fn one_new_text_above_and_below_a_block_is_not_doubled() {
    for (block, [old, more, other]) in BLOCKS {
        for text in [LONG, SHORT] {
            conflicts(
                &format!("{block}: {text}"),
                &page(&["Intro.", old, "After."]),
                &page(&["Intro.", text, more, "After."]),
                &page(&["Intro.", other, text, "After."]),
            );
        }
    }
}

#[test]
fn text_moved_to_another_section_and_deleted_is_not_restored() {
    for (block, [old, more, other]) in BLOCKS {
        for down in [true, false] {
            let file = |here: &str, block: &str, there: &str| {
                let of = |parts: &[&str]| {
                    let parts: Vec<_> = parts.iter().filter(|p| !p.is_empty()).copied().collect();
                    parts.join("\n\n")
                };
                let (a, b) = (of(&["Intro.", here, "Next."]), of(&["Before.", there, "End."]));
                let (a, b) = (("Use", a.as_str()), ("Care", b.as_str()));
                let [a, b] = if down { [a, b] } else { [b, a] };
                sections(&[a, ("Parts", block), b])
            };
            conflicts(
                &format!("{block}, down: {down}"),
                &file(SHORT, old, ""),
                &file("", more, SHORT),
                &file("", other, ""),
            );
        }
    }
}

/// The checks above are about text that both sides touched.
#[test]
fn text_that_one_side_changed_next_to_a_block_merges() {
    for (block, [old, more, other]) in BLOCKS {
        let new = |first: &str, second: &str| {
            let line = |b: &str| b.lines().last().unwrap().to_owned();
            format!("{old}\n{}\n{}", line(first), line(second))
        };
        let (both, swapped) = (new(more, other), new(other, more));
        let cases: [(&str, [&str; 2], [&str; 2]); 5] = [
            ("moved down", [SHORT, ""], ["", SHORT]),
            ("moved up", ["", SHORT], [SHORT, ""]),
            ("added", ["", ""], [SHORT, ""]),
            ("removed", ["", SHORT], ["", ""]),
            ("edited", ["", SHORT], ["", "Hold the grip."]),
        ];
        for (what, was, now) in cases {
            let at = |[a, b]: [&str; 2], block: &str| page(&["Intro.", a, block, b, "After."]);
            clean(
                &format!("{block}, {what}"),
                [&at(was, old), &at(now, more), &at(was, other)],
                &at(now, &both),
                &at(now, &swapped),
            );
        }
    }
}

/// A row of the model below: its first cell and its second.
type Row = (u8, u8);

fn edit_rows(mut rows: Vec<Row>, ops: &[(u8, usize, u8)], new: u8) -> Vec<Row> {
    for (n, &(op, at, value)) in ops.iter().enumerate() {
        let i = at % rows.len().max(1);
        match op {
            // Half of the new first cells are ones the other side may add too.
            0 | 1 => rows.insert(at % (rows.len() + 1), (new * op + n as u8, value)),
            _ if rows.is_empty() => {}
            2 => {
                rows.remove(i);
            }
            3 => rows[i].1 = value,
            _ => {
                let row = rows.remove(i);
                rows.insert(value as usize % (rows.len() + 1), row);
            }
        }
    }
    rows
}

proptest! {
    #![proptest_config(Config {
        cases: Config::default().cases.max(512),
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        failure_persistence: None,
        ..Config::default()
    })]

    /// A clean merge has each row as a 3-way merge of its value says, and is
    /// clean with the sides swapped too (these are no version tables).
    #[test]
    fn rows_merge_like_a_map(
        len in 1..6u8,
        a in prop::collection::vec((0..5u8, 0..9usize, 0..4u8), 1..4),
        b in prop::collection::vec((0..5u8, 0..9usize, 0..4u8), 1..4),
    ) {
        let base: Vec<Row> = (0..len).map(|i| (200 + i, 9)).collect();
        let (ours, theirs) = (edit_rows(base.clone(), &a, 50), edit_rows(base.clone(), &b, 100));
        let text = |rows: &[Row]| {
            let rows: Vec<_> = rows.iter().map(|(k, v)| format!("| k{k} | {v} |")).collect();
            table("| Name | Value |", &rows.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let map = |rows: &[Row]| rows.iter().copied().collect::<BTreeMap<_, _>>();
        let (bm, om, tm) = (map(&base), map(&ours), map(&theirs));
        for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            let [x, y] = [(&ours, &theirs), (&theirs, &ours)]
                .map(|(o, t)| merge_with(&text(&base), &text(o), &text(t), alg));
            let (Structured::Clean(x), Structured::Clean(y)) = (&x, &y) else {
                prop_assert!(!matches!(x, Structured::Clean(_)) && !matches!(y, Structured::Clean(_)));
                continue;
            };
            let mut want = Vec::new();
            for k in bm.keys().chain(om.keys()).chain(tm.keys()).collect::<BTreeSet<_>>() {
                let (b, o, t) = (bm.get(k), om.get(k), tm.get(k));
                prop_assert!(o == b || t == b || o == t, "both changed k{}", k);
                want.extend((if o == b { t } else { o }).map(|v| format!("| k{k} | {v} |")));
            }
            want.sort();
            for merged in [x, y] {
                let mut rows: Vec<_> = merged.lines().filter(|l| l.starts_with("| k")).collect();
                rows.sort_unstable();
                prop_assert_eq!(&rows, &want);
            }
        }
    }
}
