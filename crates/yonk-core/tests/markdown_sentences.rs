//! Different sentences of a one-line paragraph that the two sides changed merge in
//! Markdown and MDX, and so do blanks next to a changed word; whatever is less
//! sure stays git's conflict (bead yonk-cw5k9.49).
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, LineMerge},
    merge::{merge_files_report, MergeOptions, MergeOutcome},
};

const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];
const PATHS: [&str; 2] = ["docs/a.md", "docs/a.mdx"];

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

/// Every path, diff and side order.
fn each(sides: [&str; 3], mut f: impl FnMut(&str, DiffAlgorithm, [&str; 3])) {
    let [base, ours, theirs] = sides;
    for path in PATHS {
        for diff in DIFFS {
            f(path, diff, [base, ours, theirs]);
            f(path, diff, [base, theirs, ours]);
        }
    }
}

/// Git conflicts, and the merge gives `want` in both side orders.
fn clean(what: &str, sides: [&str; 3], want: &str) {
    each(sides, |path, diff, sides| {
        assert!(!git(diff, sides).is_clean(), "{what}: git merges it");
        let got = merge(path, diff, sides);
        assert_eq!(got, (want.to_owned(), true), "{what}, {path}, {diff:?}");
    });
}

/// Git conflicts, and the merge leaves its text as it is.
fn conflicts(what: &str, sides: [&str; 3]) {
    each(sides, |path, diff, sides| {
        let lines = git(diff, sides);
        assert!(!lines.is_clean(), "{what}: git merges it");
        let got = merge(path, diff, sides);
        assert_eq!(got, (lines.text, false), "{what}, {path}, {diff:?}");
    });
}

/// `line` between two paragraphs.
fn page(line: &str) -> String {
    format!("# Notes\n\nWhat is new.\n\n{line}\n\nThat is all.\n")
}

fn clean_on(what: &str, lines: [&str; 3], want: &str) {
    let [base, ours, theirs] = &lines.map(page);
    clean(what, [base, ours, theirs], &page(want));
}

fn conflicts_on(what: &str, lines: [&str; 3]) {
    let [base, ours, theirs] = &lines.map(page);
    conflicts(what, [base, ours, theirs]);
}

/// Ours changes the first sentence and theirs the third. These lines merge, so
/// they are the control of the conflict cases.
const BASE: &str = "The queue keeps every task. Workers poll it often. A failed job runs again later.";
const OURS: &str = "The queue keeps every open task. Workers poll it often. A failed job runs again later.";
const THEIRS: &str = "The queue keeps every task. Workers poll it often. A failed job runs again after an hour.";
const WANT: &str =
    "The queue keeps every open task. Workers poll it often. A failed job runs again after an hour.";

/// Ours changes a blank, theirs a word of the same sentence.
const BLANK: [&str; 3] = [
    "With Cron3.1 you can start a nightly job that has full access to the [store](/docs/store).",
    "With Cron 3.1 you can start a nightly job that has full access to the [store](/docs/store).",
    "With Cron3.1 you can start a nightly job that has access to the [store](/docs/store).",
];
const BLANK_WANT: &str =
    "With Cron 3.1 you can start a nightly job that has access to the [store](/docs/store).";

/// The control lines, and in the same file `rest` as each version has it.
fn beside(rest: [&str; 3]) -> [String; 3] {
    let [base, ours, theirs] = rest;
    [(BASE, base), (OURS, ours), (THEIRS, theirs)]
        .map(|(line, rest)| format!("{}\n{rest}\n", page(line)))
}

fn conflicts_beside(what: &str, rest: [&str; 3]) {
    let [base, ours, theirs] = &beside(rest);
    conflicts(what, [base, ours, theirs]);
}

#[test]
fn different_sentences_merge() {
    clean_on("first and third", [BASE, OURS, THEIRS], WANT);
    clean_on(
        "code, links, a question and a bold start",
        [
            "**Jobs** live in `a. B`. Is one [late](/late)? Look at `jobs.log`. \"Old\" jobs (all of them) go away.",
            "**Jobs** stay in `a. B`. Is one [late](/late)? Look at `jobs.log`. \"Old\" jobs (all of them) go away.",
            "**Jobs** live in `a. B`. Is one [late](/late)? Look at `jobs.log`. \"Old\" jobs (most of them) go away.",
        ],
        "**Jobs** stay in `a. B`. Is one [late](/late)? Look at `jobs.log`. \"Old\" jobs (most of them) go away.",
    );
}

#[test]
fn a_blank_and_a_word_of_one_sentence_merge() {
    clean_on("blank first", BLANK, BLANK_WANT);
    clean_on(
        "blank last",
        [
            "You can start a big nightly job with Cron3.1 now.",
            "You can start a big nightly job with Cron 3.1 now.",
            "You can start a nightly job with Cron3.1 now.",
        ],
        "You can start a nightly job with Cron 3.1 now.",
    );
    clean_on(
        "a blank less",
        [
            "You can start a big nightly job with Cron 3.1 now.",
            "You can start a big nightly job with Cron3.1 now.",
            "You can now start a big nightly job with Cron 3.1 now.",
        ],
        "You can now start a big nightly job with Cron3.1 now.",
    );
}

#[test]
fn line_endings_are_kept() {
    let crlf = |line: &str| page(line).replace('\n', "\r\n");
    for ([base, ours, theirs], want) in [([BASE, OURS, THEIRS], WANT), (BLANK, BLANK_WANT)] {
        clean("CRLF", [&crlf(base), &crlf(ours), &crlf(theirs)], &crlf(want));
        clean("no final newline", [base, ours, theirs], want);
    }
}

#[test]
fn what_one_side_changed_elsewhere_is_kept() {
    let file = |title: &str, line: &str, item: &str| {
        format!("---\ntitle: {title}\n---\n\n{line}\n\n```sh\nrun {{x}}\n```\n\n- One\n{item}\n<Note>Hi</Note>\n")
    };
    clean(
        "front matter and a list",
        [
            &file("Old", BASE, ""),
            &file("New", OURS, ""),
            &file("Old", THEIRS, "- Two: more\n"),
        ],
        &file("New", WANT, "- Two: more\n"),
    );
}

#[test]
fn two_paragraphs_merge() {
    let two = |a: &str, b: &str| format!("{a}\n\nText.\n\n{b}");
    let [base, ours, theirs] = BLANK;
    clean_on(
        "two",
        [&two(BASE, base), &two(OURS, ours), &two(THEIRS, theirs)],
        &two(WANT, BLANK_WANT),
    );
    // One that can't be merged keeps the whole file as it is.
    conflicts_on(
        "one of two",
        [&two(BASE, "Go on."), &two(OURS, "Go now."), &two(THEIRS, "Go back.")],
    );
}

#[test]
fn two_word_edits_in_one_sentence_conflict() {
    conflicts_on(
        "two words",
        [
            BASE,
            "The big queue keeps every task. Workers poll it often. A failed job runs again later.",
            "The queue keeps every open task. Workers poll it often. A failed job runs again later.",
        ],
    );
}

#[test]
fn neighbouring_sentences_conflict() {
    conflicts_on(
        "neighbours",
        [BASE, OURS, "The queue keeps every task. Workers poll it rarely. A failed job runs again later."],
    );
}

#[test]
fn a_sentence_moved_in_the_line_conflicts() {
    let text = |s: [&str; 5]| s.join(" ");
    let [a, b, c, d, e] = [
        "The queue keeps every task.",
        "Workers poll it often.",
        "Logs stay for one week.",
        "Nothing else is stored.",
        "A failed job runs again later.",
    ];
    conflicts_on(
        "moved",
        [
            &text([a, b, c, d, e]),
            &text([b, a, c, d, e]),
            &text([a, b, c, d, "A failed job runs again soon."]),
        ],
    );
}

#[test]
fn a_sentence_moved_to_another_paragraph_conflicts() {
    // Ours puts another sentence where the moved one was.
    let ours = "The queue keeps every old task. Workers poll it often. A failed job runs again later.";
    conflicts_beside("a copy", ["The queue keeps every task."; 3]);
    let file = |line: &str, rest: &str| format!("{}\n{rest}\n", page(line));
    conflicts(
        "moved",
        [
            &file(BASE, "End."),
            &file(ours, "End. The queue keeps every task."),
            &file(THEIRS, "End."),
        ],
    );
}

#[test]
fn a_sentence_replaced_by_another_conflicts() {
    conflicts_on(
        "replaced",
        [BASE, "Please read this page first. Workers poll it often. A failed job runs again later.", THEIRS],
    );
}

#[test]
fn a_split_sentence_conflicts() {
    conflicts_on(
        "split",
        [
            "The queue keeps every task and it is fast. Workers poll it often. A failed job runs again later.",
            "The queue keeps every task. It is fast. Workers poll it often. A failed job runs again later.",
            "The queue keeps every task and it is fast. Workers poll it often. A failed job runs again soon.",
        ],
    );
    // The new sentence is not read as one, but its end is counted.
    conflicts_on(
        "split before a small letter",
        [
            BASE,
            "The queue keeps every task. npm starts it. Workers poll it often. A failed job runs again later.",
            THEIRS,
        ],
    );
}

#[test]
fn joined_sentences_conflict() {
    conflicts_on(
        "joined",
        [
            BASE,
            "The queue keeps every task and workers poll it often. A failed job runs again later.",
            "The queue keeps every task. Workers poll it often. A failed job runs again soon.",
        ],
    );
}

#[test]
fn a_change_in_code_conflicts() {
    conflicts_on(
        "code span",
        [
            "Call `run a` first. Workers poll it often. A failed job runs again later.",
            "Call `run b` first. Workers poll it often. A failed job runs again later.",
            "Call `run a` first. Workers poll it often. A failed job runs again soon.",
        ],
    );
    for (what, open, close) in [
        ("fence", "```md\n", "\n```"),
        ("fence with blank lines", "```md\n\n", "\n\n```"),
        ("tilde fence", "~~~\n\n", "\n\n~~~"),
        ("fence after a fence in a quote", "> ```\n> a\n\n```\n\n", "\n\n```"),
        ("comment", "<!--\n\n", "\n\n-->"),
        ("element", "<Note>\n\n", "\n\n</Note>"),
        ("expression", "{/*\n\n", "\n\n*/}"),
        ("export", "export const a = `\n\n", "\n\n`"),
        ("math", "$$\n\n", "\n\n$$"),
        ("indented code", "    ", ""),
    ] {
        let [base, ours, theirs] =
            &[BASE, OURS, THEIRS].map(|line| format!("{open}{line}{close}"));
        conflicts_on(what, [base, ours, theirs]);
    }
    let [base, ours, theirs] =
        &[BASE, OURS, THEIRS].map(|line| format!("---\n\n{line}\n\n---\n\nText.\n"));
    conflicts("front matter", [base, ours, theirs]);
}

#[test]
fn a_line_with_markup_conflicts() {
    for markup in ["<br />", "{name}", "a < b", "a | b", "\\*", "$x$", "![i](/i.png)"] {
        let [base, ours, theirs] = &[BASE, OURS, THEIRS].map(|line| format!("{line} {markup}"));
        conflicts_on(markup, [base, ours, theirs]);
    }
}

#[test]
fn a_changed_url_conflicts() {
    conflicts_on(
        "URL",
        [
            "Read the [guide](/a) now. Workers poll it often. A failed job runs again later.",
            "Read the [guide](/b) now. Workers poll it often. A failed job runs again later.",
            "Read the [guide](/a) now. Workers poll it often. A failed job runs again soon.",
        ],
    );
}

#[test]
fn a_blank_next_to_the_changed_word_conflicts() {
    let [base, ours, _] = BLANK;
    for (what, theirs) in [
        ("the same word", "With Cron3.2 you can start a nightly job that has full access to the [store](/docs/store)."),
        ("the next word", "With Cron3.1 we can start a nightly job that has full access to the [store](/docs/store)."),
        ("the word before", "Using Cron3.1 you can start a nightly job that has full access to the [store](/docs/store)."),
    ] {
        conflicts_on(what, [base, ours, theirs]);
    }
    conflicts_on(
        "one of two equal words",
        ["Now go go2 go2 go2 on.", "Now go go 2 go2 go2 on.", "Now go go2 go2 on."],
    );
}

#[test]
fn a_dot_after_an_abbreviation_ends_no_sentence() {
    for name in ["Dr. Smith", "Acme Corp. Labs", "version 2. Beta", "e.g. Cron"] {
        let line = |a: &str, b: &str| format!("{a} job is for {name} and all {b} users of it.");
        conflicts_on(name, [&line("The", "the"), &line("This", "the"), &line("The", "new")]);
    }
}

#[test]
fn a_dot_after_an_unlisted_abbreviation_ends_no_sentence() {
    let cite = "The scoring follows Proc. Natl. Acad. Sci. USA and is on by default.";
    conflicts_on(
        "two words of one sentence",
        [cite, &cite.replace("scoring", "scoring loosely"), &cite.replace("is on", "is off")],
    );
    for name in ["Conf. Europe", "Symp. Berlin", "Sept. Monday", "conf. Europe", "(Conf.) Europe"] {
        let line = |a: &str, b: &str| format!("The {a} was given at {name} last year. Slides are {b} now.");
        conflicts_on(
            name,
            [&line("talk", "online"), &line("speech", "online"), &line("talk", "public")],
        );
    }
}

/// Were the titles sentences, one would stand between the two edits.
#[test]
fn a_title_that_ends_like_a_sentence_ends_none() {
    for name in ["\"Need help?\" Button", "*Need help?* Button", "\"Read it first.\" Button", "Stop? Yes button"] {
        let line = |a: &str, b: &str| format!("The {a} shows a {name}, a {name} and all {b} users see it.");
        conflicts_on(name, [&line("page", "the"), &line("site", "the"), &line("page", "new")]);
    }
}

#[test]
fn marks_that_span_sentences_conflict() {
    // Ours drops the outer marks and theirs takes one word out of them, or
    // changes a word between them.
    let line = |mark: &str, middle: &str| {
        format!("{mark}The queue keeps every task. Workers poll it often. {middle} Nothing else is stored. A failed job runs again later.{mark}")
    };
    let middle = "Logs stay for one full week here.";
    for mark in ["**", "__", "*", "_"] {
        for theirs in [
            &format!("Logs stay for one{mark} full {mark}week here."),
            "Logs stay for one whole week here.",
        ] {
            conflicts_on(mark, [&line(mark, middle), &line("", middle), &line(mark, theirs)]);
        }
    }
    // `~~` and `"` can't start the paragraph, so a word goes before them.
    for mark in ["~~", "\""] {
        let after = |line: String| format!("Old: {line}");
        for theirs in [
            &format!("Logs stay for one{mark} full {mark}week here."),
            "Logs stay for one whole week here.",
        ] {
            conflicts_on(
                mark,
                [&after(line(mark, middle)), &after(line("", middle)), &after(line(mark, theirs))],
            );
        }
    }
    clean_on("no marks", [&line("", middle), &line("", middle).replace("every", "each"),
        &line("", "Logs stay for one whole week here.")],
        &line("", "Logs stay for one whole week here.").replace("every", "each"));
}

#[test]
fn marks_that_close_in_their_sentence_merge() {
    for word in ["**queue**", "~~queue~~", "__queue__", "*queue*", "**one *big* queue**", "\"queue\"", "(**queue**)"] {
        let [base, ours, theirs, want] =
            &[BASE, OURS, THEIRS, WANT].map(|line| line.replacen("queue", word, 1));
        clean_on(word, [base, ours, theirs], want);
    }
}

#[test]
fn one_word_that_both_sides_add_conflicts() {
    conflicts_on(
        "added",
        [
            BASE,
            "The queue safely keeps every task. Workers poll it often. A failed job runs again later.",
            "The queue keeps every task. Workers poll it often. A failed job safely runs again later.",
        ],
    );
    conflicts_on(
        "removed",
        [
            "The new queue keeps jobs. Workers poll it often. The queue is always on.",
            "The new one keeps jobs. Workers poll it often. The queue is always on.",
            "The new queue keeps jobs. Workers poll it often. It is always on.",
        ],
    );
}

#[test]
fn one_entry_that_both_sides_add_elsewhere_conflicts() {
    const TABLE: &str = "| Name | Size |\n| --- | --- |\n";
    for (what, head, ours, theirs) in [
        ("row", TABLE, "| Foo | 1 |", "| Foo | 2 |"),
        ("item", "", "- **Cron**: retries", "- Cron: logs"),
        ("same item", "", "- Cron", "- Cron"),
        ("heading", "", "## New", "### New"),
        ("text", "", "Cron is here.", "Cron is here."),
    ] {
        // Each side fills another spare line of the same block.
        let spare = if head.is_empty() { "- x" } else { "| x | 0 |" };
        let block = |a: &str, b: &str| format!("{head}{a}\n{spare}\n{spare}\n{spare}\n{b}");
        let file = |line: &str, a: &str, b: &str| format!("{}\n{}\n", page(line), block(a, b));
        let base = &file(BASE, spare, spare);
        let ours_file = &file(OURS, ours, spare);
        conflicts(what, [base, ours_file, &file(THEIRS, spare, theirs)]);
        clean(
            what,
            [base, ours_file, &file(THEIRS, spare, spare)],
            &file(WANT, ours, spare),
        );
    }
}

#[test]
fn a_line_that_is_no_paragraph_of_its_own_conflicts() {
    for (what, before, after) in [
        ("list item", "- ", ""),
        ("numbered item", "1. ", ""),
        ("quote", "> ", ""),
        ("heading", "## ", ""),
        ("table row", "| Name |\n| --- |\n| ", " |"),
        ("two lines", "", "\nThe end."),
        ("second of two lines", "Start.\n", ""),
        ("heading underlined", "", "\n---"),
    ] {
        let [base, ours, theirs] =
            &[BASE, OURS, THEIRS].map(|line| format!("{before}{line}{after}"));
        conflicts_on(what, [base, ours, theirs]);
    }
}

#[test]
fn malformed_text_never_panics() {
    let odd = [
        "", " ", "`", "``", "`é`", "\\", "\\é", "é. É", "🎉. 🎉", "[", "](", "](a", ")", "**", "```",
        "~~~", "---", "\r", "\r\n", "\u{feff}", "\u{a0}", "<", "{", ".", ". ", "?. A", "- ```", "> ```",
    ];
    for a in odd {
        for b in odd {
            let [base, ours, theirs] = [BASE, OURS, THEIRS];
            for texts in [
                [format!("{a}{base}{b}"), format!("{a}{ours}{b}"), format!("{a}{theirs}{b}")],
                [format!("{a}\n\n{base}\n\n{b}"), format!("{a}\n\n{ours}\n\n{b}"), format!("{b}\n\n{theirs}\n\n{a}")],
                [format!("{base} {a} {b}"), format!("{base} {a}{b}"), format!("{base} {b} {a}")],
                [format!("x {a} y {b}"), format!("x{a} y {b}"), format!("x {a} z {b}")],
            ] {
                let [base, ours, theirs] = &texts;
                merge(PATHS[0], DIFFS[0], [base, ours, theirs]);
                merge(PATHS[1], DIFFS[1], [base, theirs, ours]);
            }
        }
    }
}
