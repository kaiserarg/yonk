//! A `</` in a string of a `.ts` file is not JSX: the TypeScript grammar has
//! none, so a blank-line edit still gives way to the other side's rewrite
//! (bead yonk-cw5k9.60).

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// Apply `(from, to)` edits, each to the first match.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |t, (from, to)| {
        assert!(t.contains(from), "{from:?} not in {t}");
        t.replacen(from, to, 1)
    })
}

/// Merge both ways, after checking that the line merge conflicts.
fn both(why: &str, path: &str, [base, x, y]: [&str; 3], want: Option<&str>) {
    assert!(
        !merge_lines(base, x, y, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
    assert_eq!(merge(path, base, x, y).as_deref(), want, "{why}");
    assert_eq!(merge(path, base, y, x).as_deref(), want, "{why} (swapped)");
}

/// A command whose action has three checks, two blank lines before the last,
/// after a help string and a template literal that both hold `</`.
const BASE: &str = "program
  .option('--silent', 'Strip <note></note> tags from the output')
  .action(async (args) => {
    // Check the runtime
    if (!args.runtime) {
      process.exit(1);
    }

    // Check the repository
    if (!args.repository) {
      process.exit(1);
    }


    // Check the account
    if (!args.account) {
      process.exit(1);
    }

    await serve(`</${args.name}>`);
  });
";

const CHECKS: &str = "    // Check the runtime
    if (!args.runtime) {
      process.exit(1);
    }

    // Check the repository
    if (!args.repository) {
      process.exit(1);
    }


    // Check the account
    if (!args.account) {
      process.exit(1);
    }
";

const ONE_CALL: &str = "    // Check everything
    const result = check({
      runtime: args.runtime,
    });
    if (!result.ok) {
      report(result.errors);
    }
";

/// Ours removes one of the two blank lines.
fn one_blank_less(base: &str) -> String {
    edit(base, &[("}\n\n\n", "}\n\n")])
}

#[test]
fn blank_line_gives_way_to_the_rewrite() {
    let ours = one_blank_less(BASE);
    let theirs = edit(BASE, &[(CHECKS, ONE_CALL)]);
    for path in ["index.ts", "index.mts", "index.cts"] {
        both(path, path, [BASE, &ours, &theirs], Some(&theirs));
    }
}

/// The same edits, with `</` in a comment only.
#[test]
fn closer_in_a_comment_is_not_jsx_either() {
    let base = edit(
        BASE,
        &[(
            "'Strip <note></note> tags from the output'",
            "help // </b>\n",
        )],
    );
    let ours = one_blank_less(&base);
    let theirs = edit(&base, &[(CHECKS, ONE_CALL)]);
    both(
        "comment",
        "index.ts",
        [&base, &ours, &theirs],
        Some(&theirs),
    );
}

/// A `.tsx` file keeps the check: JSX is legal there.
#[test]
fn tsx_keeps_the_check() {
    let ours = one_blank_less(BASE);
    let theirs = edit(BASE, &[(CHECKS, ONE_CALL)]);
    both("tsx", "index.tsx", [BASE, &ours, &theirs], None);
}

/// JSX anywhere in the file means some version parsed as TSX only.
#[test]
fn ts_file_that_parsed_as_tsx_stays_a_conflict() {
    let jsx = "\nexport const banner = () => <b>hi</b>;\n";
    let with_jsx = format!("{BASE}{jsx}");
    let ours = one_blank_less(&with_jsx);
    let theirs = edit(&with_jsx, &[(CHECKS, ONE_CALL)]);
    both("all TSX", "index.ts", [&with_jsx, &ours, &theirs], None);
    // Only one version needs the retry.
    let ours = one_blank_less(BASE);
    let theirs = edit(BASE, &[(CHECKS, ONE_CALL)]) + jsx;
    both("one TSX", "index.ts", [BASE, &ours, &theirs], None);
}

#[test]
fn blank_line_inside_a_template_stays_a_conflict() {
    let block = "    const text = `first </b>


second`;
    await report(text);
";
    let base = edit(BASE, &[(CHECKS, block)]);
    let ours = edit(&base, &[("</b>\n\n\n", "</b>\n\n")]);
    let theirs = edit(&base, &[(block, "    await report('first');\n")]);
    both("template", "index.ts", [&base, &ours, &theirs], None);
}

#[test]
fn blank_line_side_that_also_changed_code_stays_a_conflict() {
    let ours = edit(&one_blank_less(BASE), &[("!args.repository", "!args.repo")]);
    let theirs = edit(BASE, &[(CHECKS, ONE_CALL)]);
    both("code too", "index.ts", [BASE, &ours, &theirs], None);
}
