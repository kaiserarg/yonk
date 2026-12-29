//! Code one side adds right before a comment that the other side only rewords
//! (`merge/comments.rs`, `insert_before_reworded`; bead yonk-vgpkw). Every
//! case runs in both side orders, and `git merge-file` conflicts on each.

#[path = "../src/test_support.rs"]
mod test_support;

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files(Path::new(path), base, ours, theirs, &opts).unwrap()
}

/// Both side orders; the line merge must conflict, or the case tests nothing.
fn both(name: &str, path: &str, base: &str, reworded: &str, inserted: &str) -> [MergeOutcome; 2] {
    [(reworded, inserted), (inserted, reworded)].map(|(o, t)| {
        let lines = merge_lines(base, o, t, &Labels::default());
        assert!(!lines.is_clean(), "{name}: the line merge is clean");
        merge(path, base, o, t)
    })
}

fn clean(name: &str, path: &str, [base, reworded, inserted, want]: [&str; 4]) {
    for got in both(name, path, base, reworded, inserted) {
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()), "{name}");
    }
}

fn conflicts(name: &str, path: &str, base: &str, reworded: &str, inserted: &str) {
    for got in both(name, path, base, reworded, inserted) {
        assert!(got.conflicts() > 0, "{name}: {got:?}");
    }
}

/// A TypeScript function: `above`, a blank line, `middle`, the rest.
fn ts(above: &str, middle: &str, below: &str) -> String {
    format!("export function run(input: string): string {{\n{above}\n{middle}{below}  return out;\n}}\n")
}

/// What stands before and what after the end of the comment in [`ts`].
type Middle<'a> = [&'a str; 2];

const ABOVE: &str = "  let out = start(input);\n";
const OLD: &str = "  // Append what the user gave\n";
const NEW: &str = "  // Append what the user gave, which wins\n";
const CODE: &str =
    "  const denied = parse(input);\n  if (denied.length > 0) {\n    out += denied;\n  }\n\n";
const BELOW: &str = "  if (input) {\n    out += input;\n  }\n";

#[test]
fn the_fixture_merges_to_its_expected_result() {
    let dir = test_support::manifest_dir().join(
        "../../bench/runs/20261224T133608Z-agent-prs-all/fixtures/insert-before-reworded-comment",
    );
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let texts = ["base.ts", "ours.ts", "theirs.ts", "expected.ts"].map(read);
    clean("fixture", "index.ts", texts.each_ref().map(String::as_str));
}

#[test]
fn an_insertion_before_a_reworded_comment_merges() {
    let js = |mid: &str| {
        format!("function run(input) {{\n  let out = start(input);\n\n{mid}  if (input) {{\n    out += input;\n  }}\n  return out;\n}}\n")
    };
    let py = |mid: &str| {
        format!("def run(given):\n    out = start(given)\n\n{mid}    if given:\n        out += given\n    return out\n")
    };
    let go = |mid: &str| {
        format!("package p\n\nfunc run(given string) string {{\n\tout := start(given)\n\n{mid}\tif given != \"\" {{\n\t\tout += given\n\t}}\n\treturn out\n}}\n")
    };
    let class = |mid: &str| {
        format!("class Runner {{\n  first() {{\n    return 1;\n  }}\n\n  run(input: string) {{\n    let out = start(input);\n\n{mid}    if (input) {{\n      out += input;\n    }}\n    return out;\n  }}\n}}\n")
    };
    let js_code = "  // Deny first.\n  const denied = parse(input);\n  if (denied) {\n    log(denied);\n  }\n\n";
    let py_code =
        "    # Deny first.\n    denied = parse(given)\n    if denied:\n        log(denied)\n\n";
    let go_code =
        "\t// Deny first.\n\tdenied := parse(given)\n\tif denied {\n\t\tlog(denied)\n\t}\n\n";
    let class_code = "    const denied = parse(input);\n    this.log(denied);\n\n";
    let case = |f: &dyn Fn(&str) -> String, code: &str, old: &str, new: &str| {
        [
            f(old),
            f(new),
            f(&format!("{code}{old}")),
            f(&format!("{code}{new}")),
        ]
    };
    let cases = [
        ("js", "a.js", case(&js, js_code, OLD, NEW)),
        (
            "python",
            "a.py",
            case(
                &py,
                py_code,
                "    # Append what was given\n",
                "    # Append what was given,\n    # which wins\n",
            ),
        ),
        (
            "go",
            "a.go",
            case(
                &go,
                go_code,
                "\t// Append what was given\n",
                "\t// Append the rest\n",
            ),
        ),
        (
            "ts method",
            "a.ts",
            case(
                &class,
                class_code,
                "    // Append what the user gave\n",
                "    // Append the rest\n",
            ),
        ),
        (
            "only the first of two comment lines is reworded",
            "a.js",
            case(
                &js,
                js_code,
                "  // Append what the user gave\n  // at the end\n",
                "  // Append all of it\n  // at the end\n",
            ),
        ),
    ];
    for (name, path, texts) in &cases {
        clean(name, path, texts.each_ref().map(String::as_str));
    }
}

/// The real file: the side that rewords the comment also rewrites the
/// statement above the blank line.
#[test]
fn an_edit_above_the_blank_line_merges_too() {
    let above = "  let out = begin(input, true);\n";
    clean(
        "edit above",
        "a.ts",
        [
            &ts(ABOVE, OLD, BELOW),
            &ts(above, NEW, BELOW),
            &ts(ABOVE, &format!("{CODE}{OLD}"), BELOW),
            &ts(above, &format!("{CODE}{NEW}"), BELOW),
        ],
    );
}

#[test]
fn doubtful_cases_stay_conflicts() {
    let with = |code: &str| format!("{code}{OLD}");
    let insert = with(CODE);
    // (name, base, the rewording side, the inserting side): what stands
    // between the blank line and the end of the statement.
    let below_edited = BELOW.replace("+= input", "= input");
    let cases: &[(&str, Middle, Middle, Middle)] = &[
        (
            "the rewording also adds code",
            [OLD, BELOW],
            ["  // Append the rest\n  check(out);\n", BELOW],
            [&insert, BELOW],
        ),
        (
            "the comment is deleted",
            [OLD, BELOW],
            ["", BELOW],
            [&insert, BELOW],
        ),
        (
            "both sides reword the comment",
            [OLD, BELOW],
            [NEW, BELOW],
            [&format!("{CODE}  // Append the rest\n"), BELOW],
        ),
        (
            "the insertion repeats the comment",
            [OLD, BELOW],
            [NEW, BELOW],
            [&format!("{OLD}{CODE}{OLD}"), BELOW],
        ),
        (
            "the insertion is only a comment",
            [OLD, BELOW],
            [NEW, BELOW],
            [&with("  // Deny some of it first\n\n"), BELOW],
        ),
        (
            "the insertion opens a block that closes below",
            [OLD, BELOW],
            [NEW, BELOW],
            [&with("  if (ready) {\n"), &format!("{BELOW}  }}\n")],
        ),
        (
            "the statement below is edited by the rewording side",
            [OLD, BELOW],
            [NEW, &below_edited],
            [&insert, BELOW],
        ),
        (
            "the statement below is edited by the inserting side",
            [OLD, BELOW],
            [NEW, BELOW],
            [&insert, &below_edited],
        ),
        (
            "a blank line below the comment",
            [OLD, &format!("\n{BELOW}")],
            [NEW, &format!("\n{BELOW}")],
            [&insert, &format!("\n{BELOW}")],
        ),
        (
            "the new comment names the added variable",
            [OLD, BELOW],
            ["  // Append what is not denied\n", BELOW],
            [&insert, BELOW],
        ),
        (
            "the new comment names a part of an added name",
            [OLD, BELOW],
            ["  // Append what is not denied\n", BELOW],
            [&with("  const deniedTools = 1;\n\n"), BELOW],
        ),
        (
            "the new comment spells out an added name of old words",
            [OLD, BELOW],
            ["  // Append unless the start input is empty\n", BELOW],
            [&with("  const startInput = 1;\n\n"), BELOW],
        ),
        (
            "both sides add the same variable",
            [OLD, BELOW],
            [
                NEW,
                &format!("{BELOW}  out += tail;\n  const denied = 1;\n"),
            ],
            [&insert, BELOW],
        ),
        (
            "a directive",
            ["  // @ts-ignore\n", BELOW],
            ["  // @ts-expect-error\n", BELOW],
            [&format!("{CODE}  // @ts-ignore\n"), BELOW],
        ),
        (
            "a comment becomes a directive",
            [OLD, BELOW],
            ["  // eslint-disable-next-line curly\n", BELOW],
            [&insert, BELOW],
        ),
        (
            "commented-out code",
            ["  // out = first(out);\n", BELOW],
            ["  // out = last(out);\n", BELOW],
            [&format!("{CODE}  // out = first(out);\n"), BELOW],
        ),
        (
            "a block comment",
            ["  /* Append what the user gave */\n", BELOW],
            ["  /* Append the rest */\n", BELOW],
            [&format!("{CODE}  /* Append what the user gave */\n"), BELOW],
        ),
    ];
    for (name, base, reworded, inserted) in cases {
        let [b, r, i] = [base, reworded, inserted].map(|[mid, below]| ts(ABOVE, mid, below));
        conflicts(name, "a.ts", &b, &r, &i);
    }
}

#[test]
fn a_comment_that_reads_two_ways_stays_a_conflict() {
    // The comment's text appears twice.
    let twice = |mid: &str| ts(&format!("{OLD}{ABOVE}"), mid, BELOW);
    conflicts(
        "twice",
        "a.ts",
        &twice(OLD),
        &twice(NEW),
        &twice(&format!("{CODE}{OLD}")),
    );
    // The insertion splits a comment block.
    let split = |mid: &str| ts(ABOVE, &format!("  // How the end is made:\n{mid}"), BELOW);
    conflicts(
        "split",
        "a.ts",
        &split(OLD),
        &split(NEW),
        &split(&format!("{CODE}{OLD}")),
    );
    // The insertion goes on with the statement above.
    let chain = |mid: &str| format!("function run(a) {{\n  const b = a\n{mid}  return b;\n}}\n");
    conflicts(
        "chain",
        "a.js",
        &chain(OLD),
        &chain(NEW),
        &chain(&format!("    .trim();\n{OLD}")),
    );
    // The comment ends its block, so it is about no statement below it.
    let last = |mid: &str| format!("function run(input) {{\n  start(input);\n\n{mid}}}\n");
    conflicts(
        "last",
        "a.js",
        &last(OLD),
        &last(NEW),
        &last(&format!("  stop(input);\n\n{OLD}")),
    );
}

#[test]
fn comment_like_lines_in_a_string_stay_conflicts() {
    let ts = |mid: &str| format!("function run() {{\n  return `\n  first\n\n{mid}  last\n`;\n}}\n");
    conflicts(
        "template string",
        "a.ts",
        &ts("  // old words\n"),
        &ts("  // new text\n"),
        &ts("  added\n\n  // old words\n"),
    );
    let py = |mid: &str| {
        format!("def run():\n    return \"\"\"\n    first\n\n{mid}    last\n    \"\"\"\n")
    };
    conflicts(
        "docstring",
        "a.py",
        &py("    # old words\n"),
        &py("    # new text\n"),
        &py("    added\n\n    # old words\n"),
    );
}

#[test]
fn directives_of_each_language_stay_conflicts() {
    let py = |mid: &str| format!("def run(a):\n    b = a\n\n{mid}    return b\n");
    let go = |mid: &str| {
        format!("package p\n\nfunc run(a int) int {{\n\tb := a\n\n{mid}\treturn b\n}}\n")
    };
    for (old, new) in [
        ("# noqa", "# noqa: E501"),
        ("# old words", "# type: ignore"),
        ("# pylint: disable=x", "# pylint: disable=y"),
    ] {
        conflicts(
            new,
            "a.py",
            &py(&format!("    {old}\n")),
            &py(&format!("    {new}\n")),
            &py(&format!("    log(a)\n\n    {old}\n")),
        );
    }
    for (old, new) in [
        ("//nolint", "//nolint:all"),
        ("// old words", "//go:fix inline"),
    ] {
        conflicts(
            new,
            "a.go",
            &go(&format!("\t{old}\n")),
            &go(&format!("\t{new}\n")),
            &go(&format!("\tlog(a)\n\n\t{old}\n")),
        );
    }
}

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// A statement of a generated function; `n` keeps it apart from the others.
fn statement(shape: u8, n: usize, python: bool) -> String {
    match (shape % 4, python) {
        (0, true) => format!("    alpha{n} = make{n}()\n"),
        (0, false) => format!("  const alpha{n} = make{n}();\n"),
        (1, true) => format!("    if cond{n}:\n        act{n}()\n"),
        (1, false) => format!("  if (cond{n}) {{\n    act{n}();\n  }}\n"),
        (2, true) => format!("    # about step{n}\n    step{n}()\n"),
        (2, false) => format!("  // about step{n}\n  step{n}();\n"),
        (_, true) => format!("    send{n}(\n        1,\n    )\n"),
        (_, false) => format!("  send{n}(\n    1,\n  );\n"),
    }
}

proptest! {
    #![proptest_config(config())]

    /// A clean merge is the inserting side with the comment reworded and the
    /// other side's edit above made, and nothing else.
    #[test]
    fn a_clean_merge_has_both_changes_and_nothing_else(
        python in any::<bool>(),
        shapes in prop::collection::vec(any::<u8>(), 2..5),
        added in prop::collection::vec(any::<u8>(), 1..3),
        at in any::<prop::sample::Index>(),
        gap in any::<bool>(),
        blank_after in any::<bool>(),
        edit in any::<bool>(),
        comment in prop::sample::select(vec!["reworded text", "two\nlines", "code(1);", "see step50"]),
    ) {
        let (path, indent, mark) = if python { ("a.py", "    ", "#") } else { ("a.ts", "  ", "//") };
        let at = 1 + at.index(shapes.len() - 1);
        let old = format!("{indent}{mark} original wording\n");
        let new: String = comment.lines().map(|l| format!("{indent}{mark} {l}\n")).collect();
        let mut insertion: String =
            added.iter().enumerate().map(|(i, s)| statement(*s, 50 + i, python)).collect();
        if blank_after {
            insertion.push('\n');
        }
        let text = |insertion: &str, comment: &str, edited: bool| {
            let mut out = String::from(if python { "def run():\n" } else { "function run() {\n" });
            if edited {
                out.push_str(&statement(0, 90, python));
            } else {
                out.push_str(&statement(0, 80, python));
            }
            for (i, s) in shapes.iter().enumerate() {
                if i == at {
                    if gap {
                        out.push('\n');
                    }
                    out.push_str(insertion);
                    out.push_str(comment);
                }
                out.push_str(&statement(*s, i, python));
            }
            if !python {
                out.push_str("}\n");
            }
            out
        };
        let base = text("", &old, false);
        let reworded = text("", &new, edit);
        let inserted = text(&insertion, &old, false);
        let want = text(&insertion, &new, edit);
        for (o, t) in [(&reworded, &inserted), (&inserted, &reworded)] {
            match merge(path, &base, o, t) {
                MergeOutcome::Clean(got) => prop_assert_eq!(&got, &want),
                // Only code and a name from the insertion are doubtful.
                got => prop_assert!(["code(1);", "see step50"].contains(&comment), "{:?}", got),
            }
        }
    }

    /// Odd input never panics.
    #[test]
    fn any_text_is_merged_without_a_panic(
        parts in prop::collection::vec(
            prop::sample::select(vec![
                "function f() {\n", "  // a\n", "  // é b\r\n", "\n", "  x();\n", "}\n", "  `\n", "  /* c\n", "//", "\u{a0}// d\n",
            ]),
            0..24,
        ),
        cuts in prop::array::uniform3(any::<u32>()),
    ) {
        let version = |mask: u32| -> String {
            let kept = parts.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1);
            kept.map(|(_, p)| *p).collect()
        };
        let [b, o, t] = cuts.map(version);
        for path in ["a.ts", "a.py", "a.go"] {
            merge(path, &b, &o, &t);
        }
    }
}
