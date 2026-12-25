//! One side only laid the code out differently, the other edited it (bead
//! yonk-cw5k9.6).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(path: &str, texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way(
    path: &str,
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, texts) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            check(&format!("{path}, {order}, {diff:?}"), merge(path, texts, diff));
        }
    }
}

fn assert_clean(name: &str, path: &str, texts: [&str; 3], want: &str) {
    each_way(path, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, path: &str, texts: [&str; 3]) {
    each_way(path, texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{name} ({how}) merges clean:\n{text}");
        }
    });
}

#[test]
fn a_tag_split_over_lines_takes_the_new_class_name() {
    let base = r#"export function Card({ title, open }: Props) {
  return (
    <section>
      <Panel id="card" className="p-4 text-sm" title={title} onClose={() => open(false)} />
    </section>
  );
}
"#;
    let split = r#"export function Card({ title, open }: Props) {
  return (
    <section>
      <Panel
        id="card"
        className="p-4 text-sm"
        title={title}
        onClose={() => open(false)}
      />
    </section>
  );
}
"#;
    let edit = base.replace("text-sm", "text-base");
    let want = split.replace("text-sm", "text-base");
    assert_clean("tag", "a.tsx", [base, split, &edit], &want);
}

#[test]
fn a_reindented_method_with_its_doc_comment_takes_an_added_await() {
    let base = "export class Store {
    /**
     * Finds one row.
     */
    async find(id: string) {
        const row = this.rows.get(id);
        return row
            ? this.format(row)
            : null;
    }
}
";
    let formatted = "export class Store {
  /**
   * Finds one row.
   */
  async find(id: string) {
    const row = this.rows.get(id);
    return row ? this.format(row) : null;
  }
}
";
    let edit = base.replace("? this.format", "? await this.format");
    let want = formatted.replace("? this.format", "? await this.format");
    assert_clean("method", "a.ts", [base, formatted, &edit], &want);
}

#[test]
fn a_nested_list_with_new_trailing_commas_takes_the_new_labels() {
    let base = "const menu = {
  main: [
    { label: 'Home', items: [
      { label: 'News', to: '/news' },
      { label: 'Team', to: '/team' }
    ] },
    { label: 'Docs', items: [
      { label: 'Guide', to: '/guide' },
      { label: 'Api', to: '/api' }
    ] }
  ]
};
";
    let formatted = "const menu = {
  main: [
    {
      label: 'Home',
      items: [
        { label: 'News', to: '/news' },
        { label: 'Team', to: '/team' },
      ],
    },
    {
      label: 'Docs',
      items: [
        { label: 'Guide', to: '/guide' },
        { label: 'Api', to: '/api' },
      ],
    },
  ],
};
";
    let label = |text: &str| {
        text.replace("'Home'", "'Start'")
            .replace("'Team'", "'People'")
            .replace("'Guide'", "'Handbook'")
    };
    let edit = label(base).replace("to: '/team' }\n", "to: '/team' },\n");
    assert_clean("list", "a.ts", [base, formatted, &edit], &label(formatted));
}

const CALL: &str = "function f() {\n  send(first, second);\n}\n";
const SPLIT: &str = "function f() {\n  send(\n    first,\n    second,\n  );\n}\n";

#[test]
fn a_split_call_takes_an_added_changed_or_removed_argument() {
    for (args, want) in [
        ("first, second, third", "first,\n    second, third,"),
        ("first, other", "first,\n    other,"),
        ("first", "first,"),
        ("await first, second", "await first,\n    second,"),
        ("!first, second", "!first,\n    second,"),
        ("second", "second,"),
        ("first, ...second", "first,\n    ...second,"),
    ] {
        let edit = CALL.replace("first, second", args);
        let want = SPLIT.replace("first,\n    second,", want);
        for path in ["a.ts", "a.js", "a.tsx"] {
            assert_clean(args, path, [CALL, SPLIT, &edit], &want);
        }
    }
}

#[test]
fn a_split_call_loses_a_removed_word() {
    for word in ["await ", "!", "..."] {
        let from = format!("{word}first");
        let texts = [CALL, SPLIT].map(|text| text.replace("first", &from));
        assert_clean(word, "a.ts", [&texts[0], &texts[1], CALL], SPLIT);
    }
}

/// Texts that must stay a conflict: the base, the formatter's text and the
/// editor's.
fn conflicts(name: &str, path: &str, base: &str, formatted: &str, edit: &str) {
    assert_ne!(base, formatted, "{name}");
    assert_ne!(base, edit, "{name}");
    assert_conflict(name, path, [base, formatted, edit]);
}

/// [`CALL`] split like [`SPLIT`], with `from` of `base` also changed to `to`
/// by the formatter. Without that change it merges clean.
fn unless(name: &str, path: &str, line: &str, changed: &str) {
    let with = |text: &str, line: &str| text.replace("}\n", &format!("{line}\n}}\n"));
    let base = with(CALL, line);
    let edit = base.replace("second", "other");
    let good = with(SPLIT, line);
    let want = good.replace("second", "other");
    assert_clean(name, path, [&base, &good, &edit], &want);
    conflicts(name, path, &base, &with(SPLIT, changed), &edit);
}

#[test]
fn a_break_after_return_conflicts() {
    unless("return", "a.ts", "  return a;", "  return\n  a;");
}

/// A carriage return alone ends a line too.
#[test]
fn a_carriage_return_after_return_conflicts() {
    unless("return", "a.ts", "  return a;", "  return\r  a;");
}

/// `reindent` owns a side that only changed indentation, and leaves an uneven
/// one alone (`reindented_class.rs`).
#[test]
fn an_uneven_reindentation_conflicts() {
    let base = "class C {\n    m(a) {\n        log(a,\n            1,\n              2);\n        return a;\n    }\n}\n";
    let formatted = "class C {\n  m(a) {\n    log(a,\n      1,\n        2);\n    return a;\n  }\n}\n";
    let edit = base.replace("return a", "return a + 1");
    conflicts("uneven", "a.ts", base, formatted, &edit);
}

#[test]
fn a_break_before_a_parenthesis_conflicts() {
    unless("(", "a.ts", "  const x = a(b);", "  const x = a\n  (b);");
}

#[test]
fn a_break_before_a_bracket_conflicts() {
    unless("[", "a.ts", "  const x = a[b];", "  const x = a\n  [b];");
}

#[test]
fn a_comma_changed_to_a_semicolon_conflicts() {
    unless(
        "type members",
        "a.ts",
        "  type T = { a: string, b: string };",
        "  type T = { a: string; b: string };",
    );
}

#[test]
fn added_parentheses_conflict() {
    unless("(a)", "a.ts", "  const x = a => a;", "  const x = (a) => a;");
}

#[test]
fn changed_quotes_conflict() {
    unless("quotes", "a.ts", "  const x = 'a';", "  const x = \"a\";");
}

#[test]
fn an_array_hole_conflicts() {
    unless("[a,,]", "a.ts", "  const x = [a,];", "  const x = [a,,];");
    unless("[,]", "a.ts", "  const x = [];", "  const x = [,];");
}

#[test]
fn changed_spaces_inside_jsx_text_conflict() {
    unless("text", "a.tsx", "  const x = <b>a  b</b>;", "  const x = <b>a b</b>;");
    unless("{a} {b}", "a.tsx", "  const x = <b>{a} {b}</b>;", "  const x = <b>{a}{b}</b>;");
    unless(
        "{a} {b} split",
        "a.tsx",
        "  const x = <b>{a} {b}</b>;",
        "  const x = <b>{a}\n    {b}</b>;",
    );
}

#[test]
fn changed_spaces_inside_a_template_conflict() {
    unless("template", "a.ts", "  const x = `a ${b}`;", "  const x = `a  ${b}`;");
    unless("type", "a.ts", "  type T = `a ${B}`;", "  type T = `a  ${B}`;");
}

#[test]
fn changed_spaces_inside_a_regular_expression_conflict() {
    unless("regex", "a.ts", "  const x = /a b/;", "  const x = /a  b/;");
}

#[test]
fn changed_spaces_inside_a_comment_conflict() {
    unless("//", "a.ts", "  // a b", "  // a  b");
    unless("/* */", "a.ts", "  /* a b */", "  /* a  b */");
}

#[test]
fn a_parse_error_on_one_side_conflicts() {
    unless("error", "a.ts", "  const x = a;", "  const x = = a;");
    let edit = CALL.replace("second", "other +");
    conflicts("editor's error", "a.ts", CALL, SPLIT, &edit);
}

#[test]
fn both_sides_editing_one_token_conflict() {
    let formatted = SPLIT.replace("second", "mine");
    let edit = CALL.replace("second", "other");
    conflicts("one token", "a.ts", CALL, &formatted, &edit);
}

#[test]
fn an_edit_over_several_lines_conflicts() {
    let edit = CALL.replace("second", "{\n    a: 1,\n  }");
    conflicts("lines", "a.ts", CALL, SPLIT, &edit);
}

/// The formatter's trailing comma is an error after the editor's `...`, and
/// in a setter, though the grammar takes both.
#[test]
fn a_trailing_comma_the_edit_makes_an_error_conflicts() {
    let base = "function f(first, second) {\n  return 1;\n}\n";
    let split = "function f(\n  first,\n  second,\n) {\n  return 1;\n}\n";
    for path in ["a.ts", "a.js"] {
        let edit = base.replace("second", "...second");
        conflicts("rest", path, base, split, &edit);
    }
    let base = "const o = {\n  x(value) { return 1; },\n};\n";
    let split = "const o = {\n  x(\n    value,\n  ) { return 1; },\n};\n";
    let edit = base.replace("x(", "set x(");
    conflicts("setter", "a.js", base, split, &edit);
}

/// The formatter's line comment would swallow what the editor adds after it.
#[test]
fn an_edit_never_ends_up_in_a_comment() {
    let base = "function f() {\n  send(first, /* one */ second);\n}\n";
    let split = "function f() {\n  send(\n    first, /* one */\n    second,\n  );\n}\n";
    let edit = base.replace("/* one */ second", "/* one */ // two\n    second");
    each_way("a.ts", [base, split, &edit], |how, got| {
        if let MergeOutcome::Clean(text) = got {
            assert!(text.contains("// two\n"), "{how}:\n{text}");
        }
    });
}
