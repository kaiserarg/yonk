//! `.mdx` files merge by section, like Markdown, but whatever their JSX,
//! expressions and imports make unsure stays git's conflict (bead yonk-uw5mj).
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, LineMerge},
    merge::{merge_files_report, MergeOptions, MergeOutcome},
    structured::ATTR_PATTERNS,
};

const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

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

/// Git conflicts, and the merge gives `want`, or `swapped` with the sides
/// swapped.
fn clean(what: &str, [base, ours, theirs]: [&str; 3], want: &str, swapped: &str) {
    for diff in DIFFS {
        for (sides, want) in [([base, ours, theirs], want), ([base, theirs, ours], swapped)] {
            assert!(!git(diff, sides).is_clean(), "{what}: git merges it");
            let got = merge("docs/a.mdx", diff, sides);
            assert_eq!(got, (want.to_owned(), true), "{what}, {diff:?}");
        }
    }
}

/// Git conflicts, and the merge leaves its text as it is.
fn conflicts(what: &str, [base, ours, theirs]: [&str; 3]) {
    for diff in DIFFS {
        for sides in [[base, ours, theirs], [base, theirs, ours]] {
            let lines = git(diff, sides);
            assert!(!lines.is_clean(), "{what}: git merges it");
            let got = merge("docs/a.mdx", diff, sides);
            assert_eq!(got, (lines.text, false), "{what}, {diff:?}");
        }
    }
}

/// Both sides append a section, each with its own body, to a file whose last
/// section has the body `last`.
fn appended(last: &str, ours: &str, theirs: &str) -> [String; 5] {
    let base = format!("# Guide\n\nIntro.\n\n## Setup\n\n{last}\n");
    let (o, t) = (format!("\n## Ours\n\n{ours}\n"), format!("\n## Theirs\n\n{theirs}\n"));
    [
        base.clone(),
        format!("{base}{o}"),
        format!("{base}{t}"),
        format!("{base}{o}{t}"),
        format!("{base}{t}{o}"),
    ]
}

#[test]
fn sections_appended_on_both_sides_are_kept() {
    for (what, last, ours, theirs) in [
        ("prose", "Run it.", "One.", "Two."),
        (
            "balanced JSX",
            "<Tabs>\n<Tab id=\"a\">\n\nRun it.\n\n</Tab>\n</Tabs>",
            "<Note>\n\nOne.\n\n</Note>",
            "<>Two.</>",
        ),
        ("self-closing", "<X id=\"a\" />", "<X id=\"b\" />", "<X\n  id=\"c\"\n/>"),
        ("expressions", "Hi {name}.", "{/* one */}", "<X a={{ b: 1 }} />"),
        ("code spans", "Use `<Tabs>`.", "Use `{`.", "Use ``<A> ` {``."),
        (
            "fences",
            "```jsx\n<Tabs>\n```",
            "~~~\nimport a from {\n~~~",
            "    ```js\n    if (a) {\n    ```",
        ),
        ("escapes", "\\<Tabs>", "\\{a", "a < b"),
    ] {
        let [base, ours, theirs, want, swapped] = appended(last, ours, theirs);
        clean(what, [&base, &ours, &theirs], &want, &swapped);
    }
}

#[test]
fn an_import_added_on_one_side_merges() {
    let [base, ours, theirs, want, swapped] = appended("Run it.", "<Chart />", "Two.");
    let import = |text: &str| format!("import Chart from './chart'\n\n{text}");
    clean(
        "import and its use",
        [&base, &import(&ours), &theirs],
        &import(&want),
        &import(&swapped),
    );
}

#[test]
fn code_in_a_section_only_one_side_changed_merges() {
    let [base, ours, theirs, want, swapped] = appended("Hi {name}.\n\nDone.", "One.", "Two.");
    let edit = |text: &str| text.replace("Hi {name}.", "Hello {name}.");
    clean(
        "one side edits it",
        [&base, &edit(&ours), &theirs],
        &edit(&want),
        &edit(&swapped),
    );
}

/// The Markdown rules would merge these; only the MDX rules keep the conflict.
#[test]
fn what_mdx_makes_unsure_conflicts() {
    let check = |what: &str, sides: [&str; 3]| {
        let as_md = merge("docs/a.md", DiffAlgorithm::Myers, sides);
        assert!(as_md.1, "{what}: conflicts as Markdown too");
        conflicts(what, sides);
    };

    // Imports. Both sides also append a section, so that git conflicts.
    let [base, ours, theirs, ..] = appended("Run it.", "One.", "<X />");
    let (x, y, z) = (
        "import X from './x'\n",
        "import Y from './y'\n",
        "export const z = 1\n",
    );
    let with = |imports: &[&str], text: &str| format!("{}\n{text}", imports.join("\n"));
    for (what, b, o, t) in [
        ("import removed", &[x, y][..], &[y][..], &[x, y][..]),
        ("import edited", &[x], &["import X from './x2'\n"], &[x]),
        (
            "imports edited on both sides",
            &[x, y, z],
            &["import X from './x2'\n", y, z],
            &[x, y, "export const z = 2\n"],
        ),
    ] {
        check(what, [&with(b, &base), &with(o, &ours), &with(t, &theirs)]);
    }
    let above = format!("{x}\n{ours}");
    let below = theirs.replace("## Setup\n", &format!("## Setup\n\n{y}"));
    check("import added on both sides", [&base, &above, &below]);

    // A section both sides changed, at its two ends.
    for (what, middle) in [
        ("expression", "Hi {name}."),
        ("comment", "{/* Hi. */}"),
        ("tag over several lines", "<X\n  id=\"a\"\n/>"),
        ("export", "export const a = 1"),
    ] {
        let last = format!("Start.\n\n{middle}\n\nEnd.\n\nDone.");
        let [base, ours, theirs, ..] = appended(&last, "One.", "Two.");
        let ours = ours.replace("Start.", "Begin.");
        let theirs = theirs.replace("End.", "Stop.");
        check(what, [&base, &ours, &theirs]);
    }

    // Something is left open where a section ends.
    for (what, last) in [
        ("tabs across headings", "<Tabs>\n\n## Tab\n\nText.\n\n</Tabs>"),
        ("comment across headings", "{/*\n\n# Old\n\n*/}"),
        (
            "template literal with a heading",
            "export const a = `\n# Old\n`",
        ),
        ("indented fence with a heading", "    ```sh\n# Old\n    ```"),
        ("HTML comment", "<!-- old -->"),
        ("unclosed tag", "One<br>two."),
    ] {
        let [base, ours, theirs, ..] = appended(last, "One.", "Two.");
        check(what, [&base, &ours, &theirs]);
    }
    // Only one side has the wrapper.
    let [base, ours, theirs, ..] = appended("Run it.", "<Tabs>\n\n### In\n\n</Tabs>", "Two.");
    check("wrapper added on one side", [&base, &ours, &theirs]);
}

#[test]
fn one_line_edited_on_both_sides_conflicts() {
    let text = |line: &str| format!("# Guide\n\n{line}\n");
    conflicts("one line", [&text("Old."), &text("One."), &text("Two.")]);
}

#[test]
fn a_clean_git_merge_is_kept() {
    // The MDX rules would refuse this one: a wrapper spans headings, and both
    // sides edit the imports.
    let base = "import X from './x'\n\n<Tabs>\n\n## A\n\nText.\n\n</Tabs>\n\nexport const a = 1\n";
    let ours = base.replace("./x", "./x2");
    let theirs = base.replace("a = 1", "a = 2");
    for diff in DIFFS {
        for sides in [[base, &ours, &theirs], [base, &theirs, &ours]] {
            let lines = git(diff, sides);
            assert!(lines.is_clean());
            assert_eq!(merge("docs/a.mdx", diff, sides), (lines.text, true));
        }
    }
}

#[test]
fn markdown_merges_as_before() {
    let [base, ours, theirs, want, _] = appended("Start.\n\nSet {x}.\n\nEnd.\n\nDone.", "<br>", "Two.");
    let start = |text: &str| text.replace("Start.", "Begin.");
    let end = |text: &str| text.replace("End.", "Stop.");
    for diff in DIFFS {
        let sides = [base.as_str(), &start(&ours), &end(&theirs)];
        let got = merge("docs/a.md", diff, sides);
        assert_eq!(got, (start(&end(&want)), true));
    }
}

#[test]
fn malformed_text_never_panics() {
    let parts = [
        "", "<", "{", "}", "<A b=\"", "`", "é<", "\\", "<é", "</", "<A b={", "import", "> ```", "1. ~~~",
        "```\r\n<A>\r\n```", "---", "---\n---\nimport é", "# é\r\n<A />", "\\é`é",
    ];
    for a in parts {
        for b in parts {
            for end in ["", "\n", "\r\n"] {
                let base = format!("# T{end}{a}{end}");
                let ours = format!("{base}{b}{end}");
                let theirs = format!("{b}{end}{base}x{end}");
                let sides = [base.as_str(), &ours, &theirs];
                let (text, is_clean) = merge("a.mdx", DiffAlgorithm::Myers, sides);
                let lines = git(DiffAlgorithm::Myers, sides);
                if lines.is_clean() || !is_clean {
                    assert_eq!((text, is_clean), (lines.text.clone(), lines.is_clean()));
                }
            }
        }
    }
}

#[test]
fn crlf_files_merge() {
    let crlf = appended("<X />", "One.", "Two.").map(|text| text.replace('\n', "\r\n"));
    let [base, ours, theirs, want, swapped] = &crlf;
    clean("CRLF", [base, ours, theirs], want, swapped);
}

#[test]
fn setup_routes_mdx_files() {
    assert!(ATTR_PATTERNS.contains(&"*.mdx"));
}
