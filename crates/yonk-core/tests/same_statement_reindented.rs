//! Both sides edit different words of one statement and one side also
//! re-indents an unchanged line beside it (bead yonk-cw5k9.59).

use std::path::Path;
use yonk_core::line::{merge_lines, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(
    path: &str,
    [base, ours, theirs]: [&str; 3],
    diff_algorithm: DiffAlgorithm,
) -> Option<String> {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff_algorithm;
    match merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge") {
        MergeOutcome::Clean(text) => Some(text),
        _ => None,
    }
}

/// Apply `(from, to)` edits, each to text that is there exactly once.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from:?} in {text}");
        text.replace(from, to)
    })
}

/// Merge both ways with both diffs, after checking that the line merge
/// conflicts.
fn both(why: &str, path: &str, [base, x, y]: [&str; 3], want: Option<&str>) {
    assert!(
        !merge_lines(base, x, y, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        let got = merge(path, [base, x, y], diff);
        assert_eq!(got.as_deref(), want, "{why}, {diff:?}");
        let got = merge(path, [base, y, x], diff);
        assert_eq!(got.as_deref(), want, "{why}, swapped, {diff:?}");
    }
}

/// `x` and `y` are the edits each side makes to `base`.
fn stays(why: &str, path: &str, base: &str, x: &[(&str, &str)], y: &[(&str, &str)]) {
    both(why, path, [base, &edit(base, x), &edit(base, y)], None);
}

const TS: &str = "export function check(mod: Mod, q: Queue) {
  open(q);

  const first = q.head();
  compare(mod.oldName, first, { tries: 1 });

  close(q);
}
";
const FIRST: &str = "  const first = q.head();\n";
const COMPARE: &str = "  compare(mod.oldName, first, { tries: 1 });\n";
const LINES: &str = "  const first = q.head();\n  compare(mod.oldName, first, { tries: 1 });\n";
const TRIES: (&str, &str) = ("tries: 1", "tries: 2");
/// `LINES` two spaces deeper, with the rename.
const DEEPER: &str =
    "    const first = q.head();\n    compare(mod.newName, first, { tries: 1 });\n";

#[test]
fn merges_beside_a_reindented_line() {
    let js = edit(TS, &[("mod: Mod, q: Queue", "mod, q")]);
    let suite = "describe('queue', () => {
  it('compares', async () => {
    open(q);

    const first = q.head();
    compare(mod.oldName, first, { tries: 1 });

    close(q);
  });
});
";
    for (path, base) in [
        ("a.ts", TS),
        ("a.tsx", TS),
        ("a.js", &js),
        ("a.test.ts", suite),
    ] {
        let pad = if base == suite { "    " } else { "  " };
        let first = format!("{pad}const first");
        let compare = format!("{pad}compare(mod.oldName");
        let deep_first = format!("  {first}");
        let deep_compare = format!("  {pad}compare(mod.newName");
        let x = edit(base, &[TRIES]);
        let y = edit(
            base,
            &[(&first, &deep_first), (&compare, &deep_compare)],
        );
        // The unchanged line gets base's indentation back.
        let want = edit(base, &[TRIES, (&compare, &deep_compare)]);
        both(path, path, [base, &x, &y], Some(&want));
    }
}

/// A suite that is one unit (kind `Class`): the code is in a hook, not a case.
const SUITE: &str = "describe('queue', () => {
  let q: Queue;

  beforeEach(async () => {
    reset();
    q = { size: 1 };

    const loaded = await modules.queue;
    mocked(loaded.OldQueue).mockImplementation(() => q);
  });

  it('is empty', () => {
    expect(q.size).toBe(1);
  });
});
";
const HOOK: &str = "    const loaded = await modules.queue;
    mocked(loaded.OldQueue).mockImplementation(() => q);
";
const HOOK_DEEPER: &str = "        const loaded = await modules.queue;
        mocked(loaded.NewQueue).mockImplementation(() => q);
";
const ARROW: (&str, &str) = ("() => q)", "function() { return q; })");

#[test]
fn merges_in_a_hook_of_a_suite() {
    let x = edit(SUITE, &[ARROW]);
    let y = edit(SUITE, &[(HOOK, HOOK_DEEPER)]);
    let from = "    mocked(loaded.OldQueue)";
    let want = edit(&x, &[(from, "        mocked(loaded.NewQueue)")]);
    both("hook", "a.test.ts", [SUITE, &x, &y], Some(&want));
}

#[test]
fn a_hook_of_a_suite_conflicts() {
    let other = edit(HOOK_DEEPER, &[("modules.queue", "modules.stack")]);
    stays("a word", "a.test.ts", SUITE, &[ARROW], &[(HOOK, &other)]);
    let same = [("OldQueue", "OtherQueue")];
    stays("both rename", "a.test.ts", SUITE, &same, &[(HOOK, HOOK_DEEPER)]);
    let from = format!("    q = {{ size: 1 }};\n\n{HOOK}");
    let to = format!("    if (c) {{\n{HOOK_DEEPER}\n    }}\n    q = {{ size: 1 }};\n");
    stays("if", "a.test.ts", SUITE, &[ARROW], &[(&from, &to)]);
}

#[test]
fn a_second_changed_line_conflicts() {
    let deeper = edit(DEEPER, &[("head", "tail")]);
    stays("a word", "a.ts", TS, &[TRIES], &[(LINES, &deeper)]);
}

#[test]
fn the_same_word_conflicts() {
    let other = [("oldName", "otherName")];
    stays("both rename", "a.ts", TS, &other, &[(LINES, DEEPER)]);
}

/// `TS` inside `if (A) { … }`, every line of code two spaces deeper.
fn wrapped(text: &str) -> String {
    let mut out = String::from("if (A) {\n");
    for line in text.lines() {
        if !line.is_empty() {
            out.push_str("  ");
        }
        out.push_str(line);
        out.push('\n');
    }
    out + "}\n"
}

#[test]
fn a_unit_moved_into_or_out_of_a_block_conflicts() {
    let plain = TS.trim_start_matches("export ");
    let rename = [("oldName", "newName")];
    let inside = wrapped(plain);
    let y = wrapped(&edit(plain, &rename));
    both("into", "a.ts", [plain, &edit(plain, &[TRIES]), &y], None);
    let y = edit(plain, &rename);
    both("out of", "a.ts", [&inside, &edit(&inside, &[TRIES]), &y], None);
}

#[test]
fn lines_moved_into_or_out_of_a_block_conflict() {
    let ifs = format!("  if (c) {{\n{DEEPER}    more(q);\n  }}\n");
    stays("if", "a.ts", TS, &[TRIES], &[(LINES, &ifs)]);
    let elses = format!("  if (c) {{\n{DEEPER}  }} else {{\n    other();\n  }}\n");
    stays("if else", "a.ts", TS, &[TRIES], &[(LINES, &elses)]);
    // No new line is next to the edit.
    let from = format!("{LINES}\n  close(q);\n");
    let to = format!("  if (c) {{\n{DEEPER}\n    close(q);\n  }} else {{\n    other();\n  }}\n");
    stays("if else, apart", "a.ts", TS, &[TRIES], &[(&from, &to)]);
    let old = edit(&to, &[("newName", "oldName")]);
    let base = edit(TS, &[(&from, &old)]);
    let out = edit(&from, &[("oldName", "newName")]);
    stays("out of if else", "a.ts", &base, &[TRIES], &[(&old, &out)]);
    // The block above ends after the lines instead.
    let tail = "  if (c) {\n    note(q);\n  }\n";
    let base = edit(TS, &[(LINES, &format!("{tail}{LINES}"))]);
    let moved = format!("  if (c) {{\n    note(q);\n{DEEPER}  }}\n");
    let from = format!("{tail}{LINES}");
    stays("into the block above", "a.ts", &base, &[TRIES], &[(&from, &moved)]);

    let old = edit(DEEPER, &[("newName", "oldName")]);
    let block = format!("  if (c) {{\n{old}    more(q);\n  }}\n");
    let base = edit(TS, &[(LINES, &block)]);
    let out = edit(LINES, &[("oldName", "newName")]);
    stays("out of if", "a.ts", &base, &[TRIES], &[(&block, &out)]);
}

/// Two comment lines and the statement, then what follows it.
const NOTES: &str = "  // one\n  // two\n  compare(mod.oldName, q, { tries: 1 });\n";
const NOTES_DEEPER: &str =
    "    // one\n    // two\n    compare(mod.newName, q, { tries: 1 });\n";

/// What puts the next statement into a body or an expression without braces,
/// and what ends it.
const OPENERS: [(&str, &str); 9] = [
    ("  if (c)\n", ""),
    ("  if (c) note(q);\n  else\n", ""),
    ("  while (c())\n", ""),
    ("  for (const x of q.all())\n", ""),
    ("  for (let i = 0; i < 3; i++)\n", ""),
    ("  do\n", "  while (c());\n"),
    ("  c &&\n", ""),
    ("  c ||\n", ""),
    ("  again:\n", ""),
];

#[test]
fn a_move_into_a_body_without_braces_conflicts_beside_an_insertion() {
    for gap in ["", "\n"] {
        let notes = NOTES.replace("one\n", &format!("one\n{gap}"));
        let deeper = NOTES_DEEPER.replace("one\n", &format!("one\n{gap}"));
        let base = edit(TS, &[(LINES, &notes)]);
        let x = [("  // two\n", "  before(q);\n  // two\n"), TRIES];
        for (open, end) in OPENERS {
            let to = format!("{open}{deeper}{end}");
            stays(open, "a.ts", &base, &x, &[(&notes, &to)]);
        }
    }
}

#[test]
fn a_move_into_or_out_of_a_body_without_braces_conflicts() {
    let notes = NOTES.replace("  // two\n", "");
    let deeper = NOTES_DEEPER.replace("    // two\n", "");
    let old_deeper = edit(&deeper, &[("newName", "oldName")]);
    let renamed = edit(&notes, &[("oldName", "newName")]);
    let plain = edit(TS, &[(LINES, &notes)]);
    for (open, end) in OPENERS {
        let to = format!("{open}{deeper}{end}");
        let why = format!("into {open}");
        stays(&why, "a.ts", &plain, &[TRIES], &[(&notes, &to)]);

        let old = format!("{open}{old_deeper}{end}");
        let base = edit(&plain, &[(&notes, &old)]);
        let why = format!("out of {open}");
        stays(&why, "a.ts", &base, &[TRIES], &[(&old, &renamed)]);
    }
}

/// The body without braces was there before: only its owner changes.
#[test]
fn a_move_between_statements_of_one_shape_conflicts() {
    let old = format!("  if (c)\n    note(q);\n{}", NOTES.replace("  // two\n", ""));
    let deeper = NOTES_DEEPER.replace("    // two\n", "");
    let new = format!("  if (c)\n{deeper}  note(q);\n");
    let base = edit(TS, &[(LINES, &old)]);
    stays("swap", "a.ts", &base, &[TRIES], &[(&old, &new)]);
}

#[test]
fn merges_a_method() {
    let class = |body: &str| format!("class Checks {{\n  size = 1;\n\n{body}}}\n");
    let method = |text: &str| {
        let text = text.replace("export function check", "check");
        let lines = text.lines().map(|line| match line {
            "" => "\n".to_owned(),
            line => format!("  {line}\n"),
        });
        class(&lines.collect::<String>())
    };
    let x = edit(TS, &[TRIES]);
    let y = edit(TS, &[(LINES, DEEPER)]);
    let from = "  compare(mod.oldName";
    let want = method(&edit(&x, &[(from, "    compare(mod.newName")]));
    let [base, x, y] = [TS, &x, &y].map(method);
    both("method", "a.ts", [&base, &x, &y], Some(&want));
}

#[test]
fn python_conflicts() {
    let base = "def check(mod, q):
    if q.ready:
        open(q)
    first = q.head()
    compare(mod.old_name, first, tries=1)

    close(q)
";
    let lines = "    first = q.head()\n    compare(mod.old_name, first, tries=1)\n";
    let deeper = "        first = q.head()\n        compare(mod.new_name, first, tries=1)\n";
    let x = [("tries=1", "tries=2")];
    stays("python", "a.py", base, &x, &[(lines, deeper)]);
}

#[test]
fn go_conflicts() {
    let base = "package a

func check(mod Mod, q Queue) {
\topen(q)

\tfirst := q.Head()
\tcompare(mod.oldName, first, opts{tries: 1})

\tclose(q)
}
";
    let lines = "\tfirst := q.Head()\n\tcompare(mod.oldName, first, opts{tries: 1})\n";
    let deeper = "\t\tfirst := q.Head()\n\t\tcompare(mod.newName, first, opts{tries: 1})\n";
    stays("go", "a.go", base, &[TRIES], &[(lines, deeper)]);
}

#[test]
fn jsx_conflicts() {
    let close = "  close(q);\n";
    let element = "  return <Panel id={q.id} />;\n";
    let base = edit(TS, &[(close, element)]);
    stays("jsx", "a.tsx", &base, &[TRIES], &[(LINES, DEEPER)]);
}

#[test]
fn templates_and_strings_that_span_lines_conflict() {
    // The re-indented line is text.
    for (why, open, end) in [("template", "`a", "`"), ("string", "'a\\", "'")] {
        let text = format!("  const text = {open}\n  same words{end};\n");
        let moved = edit(&text, &[("  same", "    same")]);
        let base = edit(TS, &[(FIRST, &text)]);
        let from = format!("{text}{COMPARE}");
        let compare = edit(COMPARE, &[("  compare(mod.oldName", "    compare(mod.newName")]);
        let to = format!("{moved}{compare}");
        stays(why, "a.ts", &base, &[TRIES], &[(&from, &to)]);
    }
    // The edited line opens text that ends on a later line.
    for (why, open, end) in [("template", "`a", "b`"), ("string", "'a\\", "b'")] {
        let call = format!("compare(mod.oldName, {{ tries: 1 }}, {open}\n{end});\n");
        let base = edit(TS, &[(COMPARE, &format!("  {call}"))]);
        let from = format!("{FIRST}  {call}");
        let renamed = edit(&call, &[("oldName", "newName")]);
        let to = format!("  {FIRST}    {renamed}");
        let why = format!("{why} opened by the edited line");
        stays(&why, "a.ts", &base, &[TRIES], &[(&from, &to)]);
    }
}
