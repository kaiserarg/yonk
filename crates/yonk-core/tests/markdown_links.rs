//! Lines on which one side adds links and the other changes URLs merge in
//! Markdown and MDX; whatever else changes stays git's conflict (bead
//! yonk-cw5k9.47).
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

/// A page that merges cleanly when `line` is put after it, as the control of the
/// conflict cases: the first line has a new link and a new URL.
const BASE: &str = "Our Queue is fast. [Post](https://a.example/old)";
const OURS: &str = "Our [Queue](/docs/queue) is fast. [Post](https://a.example/old)";
const THEIRS: &str = "Our Queue is fast. [Post](https://a.example/new)";
const WANT: &str = "Our [Queue](/docs/queue) is fast. [Post](https://a.example/new)";

/// The control lines, and in the same file `rest` as each version has it.
fn beside([base, ours, theirs]: [&str; 3]) -> [String; 3] {
    [(BASE, base), (OURS, ours), (THEIRS, theirs)]
        .map(|(line, rest)| format!("{}\n{rest}\n", page(line)))
}

fn conflicts_beside(what: &str, rest: [&str; 3]) {
    let [base, ours, theirs] = &beside(rest);
    conflicts(what, [base, ours, theirs]);
}

fn conflicts_on(what: &str, lines: [&str; 3]) {
    let [base, ours, theirs] = &lines.map(page);
    conflicts(what, [base, ours, theirs]);
}

#[test]
fn a_new_link_and_a_new_url_on_one_line_merge() {
    for (what, base, ours, theirs, want) in [
        ("a sentence", BASE, OURS, THEIRS, WANT),
        (
            "neighbouring list items",
            "- Queue got retries. [PR](https://a.example/q/1)\n- Cron got logs. [PR](https://a.example/q/2)",
            "- [Queue](/docs/queue) got retries. [PR](https://a.example/q/1)\n- Cron got logs. [PR](https://a.example/q/2)",
            "- Queue got retries. [PR](https://a.example/q/1)\n- Cron got logs. [PR](https://a.example/r/2)",
            "- [Queue](/docs/queue) got retries. [PR](https://a.example/q/1)\n- Cron got logs. [PR](https://a.example/r/2)",
        ),
        (
            "a link in brackets, after a tag in brackets",
            "- [**Jobs**] Jobs can wait. [[PR](https://a.example/q/1)]",
            "- [**Jobs**] [Jobs](/docs/jobs) can wait. [[PR](https://a.example/q/1)]",
            "- [**Jobs**] Jobs can wait. [[PR](https://a.example/r/1)]",
            "- [**Jobs**] [Jobs](/docs/jobs) can wait. [[PR](https://a.example/r/1)]",
        ),
        (
            "a link on the text in brackets",
            "- [Jobs] They can wait. [PR](https://a.example/q/1)",
            "- [[Jobs](/docs/jobs)] They can wait. [PR](https://a.example/q/1)",
            "- [Jobs] They can wait. [PR](https://a.example/r/1)",
            "- [[Jobs](/docs/jobs)] They can wait. [PR](https://a.example/r/1)",
        ),
        (
            "code spans and emoji",
            "It’s `{{ .Id }}` or `a[0]` in é Queue 🎉🏻. [PR](https://a.example/q/1) 🙇🏻‍♂️",
            "It’s `{{ .Id }}` or `a[0]` in é [Queue 🎉🏻](/docs/queue). [PR](https://a.example/q/1) 🙇🏻‍♂️",
            "It’s `{{ .Id }}` or `a[0]` in é Queue 🎉🏻. [PR](https://a.example/r/1) 🙇🏻‍♂️",
            "It’s `{{ .Id }}` or `a[0]` in é [Queue 🎉🏻](/docs/queue). [PR](https://a.example/r/1) 🙇🏻‍♂️",
        ),
        (
            "a new link from each side",
            "Queue and Cron.",
            "[Queue](/docs/queue) and Cron.",
            "Queue and [Cron](/docs/cron).",
            "[Queue](/docs/queue) and [Cron](/docs/cron).",
        ),
        (
            "the same new link, and one more",
            "Queue and Cron.",
            "[Queue](/docs/queue) and Cron.",
            "[Queue](/docs/queue) and [Cron](/docs/cron).",
            "[Queue](/docs/queue) and [Cron](/docs/cron).",
        ),
        (
            "two URLs of one line",
            "[One](https://a.example/1) and [two](https://a.example/2).",
            "[One](https://b.example/1) and [two](https://a.example/2).",
            "[One](https://a.example/1) and [two](https://b.example/2).",
            "[One](https://b.example/1) and [two](https://b.example/2).",
        ),
    ] {
        let [base, ours, theirs, want] = [base, ours, theirs, want].map(page);
        clean(what, [&base, &ours, &theirs], &want);
        let crlf = |text: &str| text.replace('\n', "\r\n");
        clean(what, [&crlf(&base), &crlf(&ours), &crlf(&theirs)], &crlf(&want));
    }
}

#[test]
fn a_last_line_without_a_line_ending_merges() {
    clean("no final newline", [BASE, OURS, THEIRS], WANT);
}

#[test]
fn what_one_side_changed_elsewhere_is_kept() {
    // An image and a `|` can't be read on a line both sides changed.
    let old = "[![chart](/a.png)](https://a.example/chart) | [More](https://a.example/more)";
    let new = "[![chart](/a.png)](https://b.example/chart) | [More](https://b.example/more)";
    let around = "<Note id=\"a\">\n\nHi {name}.\n\n</Note>\n\n```md\n[a](b)\n```\n";
    let [old, new] = [old, new].map(|line| format!("{around}\n{line}"));
    let [base, ours, theirs] = &beside([&old, &old, &new]);
    let want = format!("{}\n{new}\n", page(WANT));
    clean("an image line", [base, ours, theirs], &want);
}

#[test]
fn a_changed_word_conflicts() {
    conflicts_on("on the line", [BASE, OURS, "Our Queue is quick. [Post](https://a.example/new)"]);
    conflicts_on("in a link", [BASE, OURS, "Our Queue is fast. [Blog post](https://a.example/new)"]);
}

#[test]
fn a_changed_word_on_a_neighbouring_line_conflicts() {
    let with = |line: &str, next: &str| format!("- {line}\n- {next}");
    conflicts_on(
        "next to it",
        [
            &with(BASE, "Cron is new."),
            &with(OURS, "Cron is new."),
            &with(THEIRS, "Cron is old."),
        ],
    );
}

/// The control lines, with a line above and one below them that each side turns
/// into something: `ours` changes the one above, `theirs` the one below.
fn around(open: &str, old: &str, ours: &str, theirs: &str) -> [String; 3] {
    let file = |above: &str, line: &str, below: &str| {
        format!("# Notes\n\n{open}{above}\n\nText.\n\n- {line}\n\nText.\n\n{open}{below}\n\nEnd.\n")
    };
    [file(old, BASE, old), file(ours, OURS, old), file(old, THEIRS, theirs)]
}

#[test]
fn what_both_sides_added_conflicts() {
    const TABLE: &str = "| Name | Size |\n| --- | --- |\n";
    for (what, open, old, ours, theirs) in [
        ("text", "", "Soon.", "Cron retries failed jobs.", "Cron retries failed jobs."),
        ("other text", "", "Soon.", "Cron retries failed jobs.", "Cron also retries jobs."),
        ("list item", "", "- Soon", "- Cron: retries", "- Cron: logs"),
        ("same list item", "", "- Soon", "- Cron", "- Cron"),
        ("table row", TABLE, "| - | 0 |", "| Foo | 1 |", "| Foo | 2 |"),
        ("heading", "", "## Soon", "## New", "## New"),
        ("text that can't be read", "", "Soon.", "![i](/i.png)", "![i](/i.png)"),
    ] {
        let [base, o, t] = &around(open, old, ours, theirs);
        conflicts(what, [base, o, t]);
        // The control: only one side adds it.
        let [_, _, t] = &around(open, old, ours, old);
        let want = o.replace("a.example/old", "a.example/new");
        clean(what, [base, o, t], &want);
    }
}

#[test]
fn rows_and_items_both_sides_added_to_one_table_or_list_conflict() {
    // Each side fills another spare line of the same table or list.
    for (what, head, spare, ours, theirs) in [
        ("rows", "| Name | Size |\n| --- | --- |\n", "| - | 0 |", "| Foo | 1 |", "| Foo | 2 |"),
        ("items", "", "- Soon", "- Cron: retries", "- Cron: logs"),
    ] {
        let block = |a: &str, b: &str| format!("{head}{a}\n{spare}\n{spare}\n{spare}\n{b}");
        conflicts_beside(
            what,
            [&block(spare, spare), &block(ours, spare), &block(spare, theirs)],
        );
    }
}

#[test]
fn a_sentence_both_sides_added_in_a_section_with_a_link_list_conflicts() {
    let file = |above: &str, line: &str, cron: &str, below: &str| {
        format!("# Notes\n\n{above}\n\nText.\n\n- {line}\n- Cron is [new]({cron})\n\nText.\n\n{below}\n")
    };
    let new = "Cron retries failed jobs.";
    let base = &file("p", BASE, "/a", "q");
    let ours = &file(new, OURS, "/a", "q");
    conflicts("sentence", [base, ours, &file("p", BASE, "/b", new)]);
    // The control: without the second copy the list merges.
    clean(
        "one copy",
        [base, ours, &file("p", BASE, "/b", "q")],
        &file(new, OURS, "/b", "q"),
    );
}

#[test]
fn a_moved_text_the_other_side_deleted_conflicts() {
    // Ours moves the text down, theirs replaces it.
    let file = |a: &str, line: &str, b: &str| format!("{a}\n\nText.\n\n- {line}\n\nText.\n\n{b}\n");
    conflicts(
        "moved",
        [
            &file("Cron retries jobs.", BASE, "Soon."),
            &file("More.", OURS, "Cron retries jobs."),
            &file("Less.", THEIRS, "Soon."),
        ],
    );
}

#[test]
fn many_changed_lines_in_one_paragraph_merge() {
    // Unlinked lines between them: every changed line is a run of its own.
    let page = |line: &str| format!("- {line}\n- Same.\n").repeat(40);
    // One old URL, so all of its links must get the same new one.
    clean("40 runs", [&page(BASE), &page(OURS), &page(THEIRS)], &page(WANT));
    // The last line of the paragraph is still checked.
    let [base, ours, theirs] =
        &[BASE, OURS, THEIRS].map(|line| format!("{}- [open\n", page(line)));
    conflicts("a bracket left open", [base, ours, theirs]);
}

#[test]
fn a_url_changed_on_both_sides_conflicts() {
    conflicts_on(
        "one line",
        [
            "See the [post](https://a.example/1).",
            "See the [post](https://b.example/1).",
            "See the [post](https://c.example/1).",
        ],
    );
}

#[test]
fn a_url_changed_on_both_sides_in_two_places_conflicts() {
    let old = "Read [it](https://a.example/old).";
    let other = "Read [it](https://a.example/other).";
    conflicts_beside("two places", [old, other, old]);
    conflicts_on(
        "two links of one line",
        [
            "[One](https://a.example/1) and [two](https://a.example/1).",
            "[One](https://b.example/1) and [two](https://a.example/1).",
            "[One](https://a.example/1) and [two](https://c.example/1).",
        ],
    );
}

#[test]
fn new_links_that_overlap_conflict() {
    for (what, ours, theirs) in [
        ("inside", "The [Job Queue](/docs/a) is fast.", "The Job [Queue](/docs/b) is fast."),
        ("crossing", "The [Job Queue](/docs/a) is fast.", "The Job [Queue is](/docs/b) fast."),
    ] {
        conflicts_on(what, ["The Job Queue is fast.", ours, theirs]);
    }
}

#[test]
fn new_links_that_touch_conflict() {
    conflicts_on(
        "touching",
        ["Use JobQueue.", "Use [Job](/docs/job)Queue.", "Use Job[Queue](/docs/queue)."],
    );
}

#[test]
fn new_links_on_the_same_words_conflict() {
    conflicts_on(
        "two URLs",
        ["Use Queue.", "Use [Queue](/docs/a).", "Use [Queue](/docs/b)."],
    );
}

#[test]
fn a_removed_link_conflicts() {
    conflicts_on("removed", [BASE, OURS, "Our Queue is fast. Post"]);
}

#[test]
fn a_moved_link_conflicts() {
    conflicts_on(
        "moved",
        [BASE, OURS, "Our Queue is [fast](https://a.example/old). Post"],
    );
}

#[test]
fn a_new_link_to_a_replaced_url_conflicts() {
    for url in ["https://a.example/old", "https://a.example/old/#top"] {
        let ours = format!("Our [Queue]({url}) is fast. [Post](https://a.example/old)");
        conflicts_on("on the line", [BASE, &ours, THEIRS]);
        let linked = format!("More on the [Queue]({url}).");
        let plain = "More on the Queue.";
        conflicts_beside("elsewhere", [plain, &linked, plain]);
    }
}

#[test]
fn a_change_in_code_or_markup_conflicts() {
    for (what, open, close) in [
        ("fence", "```md\n", "\n```"),
        ("fence in a list", "- ```md\n  ", "\n  ```"),
        ("fence in a quote", "> ~~~\n> ", "\n> ~~~"),
        ("HTML comment", "<!-- one\n\n", "\n\n-->"),
        ("element across blank lines", "<Note>\n\n", "\n\n</Note>"),
        ("element in an element", "<A>\n\n<B />\n\n", "\n\n</A>"),
        ("expression", "{/* one\n\n", "\n\n*/}"),
        ("attribute", "<Note\n  text=\"", "\"\n/>"),
        ("export block", "export const a = `\n", "\n`"),
    ] {
        // Both sides change the line in the markup.
        let [base, ours, theirs] = &[BASE, OURS, THEIRS].map(|l| page(&format!("{open}{l}{close}")));
        conflicts(what, [base, ours, theirs]);
        // One side changes it, and the lines both changed are prose.
        let [old, new] = &[BASE, OURS].map(|l| format!("{open}{l}{close}"));
        conflicts_beside(what, [old, new, old]);
    }
}

#[test]
fn a_change_in_a_code_span_conflicts() {
    conflicts_on(
        "code span",
        [
            "Write `[a](b)`. [Post](https://a.example/old)",
            "Write `[a](c)`. [Post](https://a.example/old)",
            "Write `[a](b)`. [Post](https://a.example/new)",
        ],
    );
}

#[test]
fn a_change_in_front_matter_conflicts() {
    let [base, ours, theirs] =
        &[BASE, OURS, THEIRS].map(|l| format!("---\nabout: {l}\n---\n\nText.\n"));
    conflicts("front matter", [base, ours, theirs]);
}

#[test]
fn a_line_with_markup_conflicts() {
    for markup in ["<br />", "{name}", "a < b", "a | b", "\\*", "![i](/i.png)", "[a][b]"] {
        let [base, ours, theirs] = &[BASE, OURS, THEIRS].map(|l| format!("{l} {markup}"));
        conflicts_on(markup, [base, ours, theirs]);
    }
}

#[test]
fn an_indented_line_conflicts() {
    for indent in ["    ", "\t", "-     "] {
        let [base, ours, theirs] = &[BASE, OURS, THEIRS].map(|l| format!("{indent}{l}"));
        conflicts_on("indented", [base, ours, theirs]);
    }
}

#[test]
fn a_reference_definition_conflicts() {
    let definition = "[queue]: https://a.example/queue";
    conflicts_beside("definition", [definition; 3]);
}

#[test]
fn a_link_over_two_lines_conflicts() {
    let [base, ours, theirs] =
        &[BASE, OURS, THEIRS].map(|l| format!("{l}\nSee [the\npost](https://a.example/post)."));
    conflicts_on("two lines", [base, ours, theirs]);
}

#[test]
fn a_line_added_elsewhere_conflicts() {
    conflicts_beside("a new line", ["One.", "One.\nTwo.", "One."]);
}

#[test]
fn markup_left_open_conflicts() {
    for rest in ["<Note>", "</Note>", "{", "}", "```", "a ` b", "<!-- a", "<https://a.example>"] {
        conflicts_beside(rest, [rest; 3]);
    }
}

#[test]
fn a_fence_that_markdown_and_mdx_read_differently_conflicts() {
    // Markdown reads the outer two as indented code, MDX as fences.
    let rest = "    ```\n\n```\ncode\n```\n\n    ```";
    conflicts_beside("indented", [rest; 3]);
}

#[test]
fn malformed_text_never_panics() {
    let parts = [
        "", "[", "]", "](", "[a](", "[a](b)", "`", "é[", "\\", "\\é", "![", "[é](ü)", "<", "<é", "<A b={", "{", "}",
        "{'", "{//", "<!--", "---", "> ```", "- ~~~", "import {", "[a]:", "\r", "1.", "🙇🏻‍♂️",
    ];
    for a in parts {
        for b in parts {
            for end in ["", "\n", "\r\n"] {
                let base = format!("{a}{end}x {b}{end}");
                let ours = format!("{a}{end}[x](u) {b}{end}");
                let theirs = format!("{b}{end}x {b}{a}{end}");
                let same = format!("{a}{end}x [{b}](v){end}");
                for theirs in [&theirs, &same] {
                    each([&base, &ours, theirs], |path, diff, sides| {
                        let lines = git(diff, sides);
                        let (text, is_clean) = merge(path, diff, sides);
                        if lines.is_clean() || !is_clean {
                            assert_eq!((text, is_clean), (lines.text.clone(), lines.is_clean()));
                        }
                    });
                }
            }
        }
    }
}

/// The page with `block`, whose `L` stands for the control line, conflicts: when
/// both sides change that line, and when one does and prose elsewhere merges.
fn conflicts_in(block: &str) {
    let [base, ours, theirs] = &[BASE, OURS, THEIRS].map(|l| block.replace('L', l));
    conflicts_on(block, [base, ours, theirs]);
    conflicts_beside(block, [base, ours, base]);
}

#[test]
fn a_change_in_a_math_block_conflicts() {
    for block in [
        "$$\nL\n$$",
        "$$\nx\n\nL\n$$",
        "$$ x\nL\n$$",
        "> $$\n> L\n> $$",
        "- $$\n  L\n  $$",
        // Markdown doesn't count a no-break space as a blank.
        "$$\n$$\u{a0}\nL\n$$",
    ] {
        conflicts_in(block);
    }
}

#[test]
fn a_line_that_continues_an_html_block_conflicts() {
    for block in [
        "<br />\nL",
        "<div>x</div>\nL",
        "<br />\nText.\nL",
        "<div>\n\nText.\n\n</div>\nL",
        "<br\n/>\nL",
        "> <br />\n> L",
        "<br />\n\u{a0}\nL",
    ] {
        conflicts_in(block);
    }
}

#[test]
fn an_unclosed_math_block_is_open_to_the_end() {
    conflicts_in("$$\nx\n\nL");
    // The lines above it still merge.
    let [base, ours, theirs] = &beside(["$$\nx"; 3]);
    let want = format!("{}\n$$\nx\n", page(WANT));
    clean("above", [base, ours, theirs], &want);
}

#[test]
fn text_after_a_block_merges() {
    for block in [
        "$$\nx = \\frac{a}{b}\n$$\n\nL",
        "> $$\n> x\n> $$\n\nL",
        "- $$\n  x\n\n  y\n  $$\n\nL",
        "$$x$$\n\nL",
        "```\n$$\n```\n\nL",
        "<br />\n\nL",
        "<!-- more -->\nL",
    ] {
        let [base, ours, theirs, want] =
            [BASE, OURS, THEIRS, WANT].map(|l| page(&block.replace('L', l)));
        clean(block, [&base, &ours, &theirs], &want);
        let crlf = |text: &str| text.replace('\n', "\r\n");
        clean(block, [&crlf(&base), &crlf(&ours), &crlf(&theirs)], &crlf(&want));
    }
}

#[test]
fn a_dollar_line_that_opens_nothing_does_not_close_the_next_block() {
    for block in [
        "<!--\n$$\n-->\n\n$$\nL\n$$",
        "```\n$$\n```\n\n$$\nL\n$$",
        "<br />\n$$\n\n$$\nL\n$$",
        "export const a = 1\n$$\n\n$$\nL\n$$",
        "> $$\n> x\n\n> $$\n> L\n> $$",
        "- $$\n  x\n\nText.\n\n- $$\n  L\n  $$",
        "$$ x\ny $$\n\n$$\nL\n$$",
        "$$$\n$$\nL\n$$$",
        "    $$\n\n$$\nL\n$$",
        // Three dollars don't end math that two began.
        "$$x$$$\nL $$",
    ] {
        conflicts_in(block);
    }
}

#[test]
fn malformed_math_never_panics() {
    let parts = ["", "$$", "$$$", "$$ é", "> $$", "- $$", "\t$$", "<é", "<br />", "```"];
    for a in parts {
        for b in parts {
            for end in ["", "\n", "\r\n"] {
                let [base, ours, theirs] = &["x [b](v)", "[x](u) [b](v)", "x [b](w)"]
                    .map(|line| format!("{a}{end}{line}{end}{b}{end}"));
                each([base, ours, theirs], |path, diff, sides| {
                    let lines = git(diff, sides);
                    let (text, is_clean) = merge(path, diff, sides);
                    if lines.is_clean() || !is_clean {
                        assert_eq!((text, is_clean), (lines.text.clone(), lines.is_clean()));
                    }
                });
            }
        }
    }
}
