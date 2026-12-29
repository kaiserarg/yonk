//! Both sides edited the code in different places, and one side, the
//! formatter, also moved line breaks (bead yonk-cw5k9.31). Every conflict
//! here is one step away from a merge that is clean.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way(
    path: &str,
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [ours, theirs]) in [("as is", [ours, theirs]), ("swapped", [theirs, ours])] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new(path), base, ours, theirs, &opts);
            let how = format!("{path}, {order}, {diff:?}");
            check(&how, got.expect("merge never errors"));
        }
    }
}

/// The base, the formatter's text and the editor's merge to `want`.
fn clean(name: &str, path: &str, texts: [&str; 3], want: &str) {
    each_way(path, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

/// The base, the formatter's text and the editor's stay a conflict.
fn conflicts(name: &str, path: &str, [base, formatted, edit]: [&str; 3]) {
    assert_ne!(base, formatted, "{name}");
    assert_ne!(base, edit, "{name}");
    each_way(path, [base, formatted, edit], |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{name} ({how}) merges clean:\n{text}");
        }
    });
}

/// `text` with `from`, which it holds once, replaced.
fn swap(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} in:\n{text}");
    text.replace(from, to)
}

const BASE: &str = "function report(first, second) {
  const total = sum(first, 10);
  const label = pickLabel(first);
  send(label, first, second);
}
";

/// [`BASE`] with both calls split, and nothing edited yet.
const SPLIT: &str = "function report(first, second) {
  const total = sum(
    first,
    10,
  );
  const label = pickLabel(first);
  send(
    label,
    first,
    second,
  );
}
";

/// The formatter's edit of the first statement.
fn formatted() -> String {
    swap(SPLIT, "10", "20")
}

/// The editor's edit of the last statement.
fn edited() -> String {
    swap(BASE, "first, second);", "first, other);")
}

// ------------------------------------------------------------------- clean

#[test]
fn edits_of_two_statements_with_one_between_merge() {
    let want = swap(&formatted(), "    second,\n", "    other,\n");
    clean("function", "a.ts", [BASE, &formatted(), &edited()], &want);
    clean("function", "a.js", [BASE, &formatted(), &edited()], &want);
}

#[test]
fn an_argument_added_or_removed_merges() {
    let more = swap(BASE, "first, second);", "first, second, other);");
    let want = swap(&formatted(), "    second,\n", "    second, other,\n");
    clean("added", "a.ts", [BASE, &formatted(), &more], &want);
    let less = swap(BASE, "first, second);", "first);");
    let want = swap(&formatted(), "    second,\n", "");
    clean("removed", "a.ts", [BASE, &formatted(), &less], &want);
}

const JSX: &str = "const Card = ({ open, name }) => (
  <div>
    <p className=\"text-sm mt-1\">Name</p>
    <Icon name=\"user\" />
    <Button size=\"sm\" open={open} color=\"red\">Go</Button>
  </div>
);
";

const JSX_SPLIT: &str = "const Card = ({ open, name }) => (
  <div>
    <p className=\"mt-1 text-sm\">Name</p>
    <Icon name=\"user\" />
    <Button
      size=\"sm\"
      open={open}
      color=\"red\">Go</Button>
  </div>
);
";

#[test]
fn edits_of_two_elements_with_one_between_merge() {
    let edit = swap(JSX, "\"red\"", "\"blue\"");
    let want = swap(JSX_SPLIT, "\"red\"", "\"blue\"");
    clean("jsx", "a.tsx", [JSX, JSX_SPLIT, &edit], &want);
    clean("jsx", "a.jsx", [JSX, JSX_SPLIT, &edit], &want);
}

#[test]
fn edits_inside_a_class_method_merge() {
    let class = |text: &str| {
        let method = text.replace("function report", "report");
        let lines = method.lines().map(|l| format!("  {l}\n"));
        format!("class Reporter {{\n  size = 1;\n\n{}}}\n", lines.collect::<String>())
    };
    let want = swap(&formatted(), "    second,\n", "    other,\n");
    let texts = [class(BASE), class(&formatted()), class(&edited())];
    clean("method", "a.ts", [&texts[0], &texts[1], &texts[2]], &class(&want));
}

const MEMBERS: &str = "interface Store {
  size: number;
  name: string;
  load(key: string, limit: number): Row;
}
";

const MEMBERS_SPLIT: &str = "interface Store {
  size: bigint;
  name: string;
  load(
    key: string,
    limit: number,
  ): Row;
}
";

#[test]
fn edits_of_two_members_with_one_between_merge() {
    let edit = swap(MEMBERS, "): Row", "): Item");
    let want = swap(MEMBERS_SPLIT, "): Row", "): Item");
    clean("interface", "a.ts", [MEMBERS, MEMBERS_SPLIT, &edit], &want);
    let object = |text: &str| swap(text, "interface Store {", "type Store = {");
    let texts = [object(MEMBERS), object(MEMBERS_SPLIT), object(&edit)];
    clean("object type", "a.ts", [&texts[0], &texts[1], &texts[2]], &object(&want));
}

// ---------------------------------------------------------------- conflict

#[test]
fn edits_of_one_statement_conflict() {
    let formatted = swap(SPLIT, "    label,\n", "    title,\n");
    conflicts("statement", "a.ts", [BASE, &formatted, &edited()]);
}

#[test]
fn edits_of_one_jsx_tag_conflict() {
    let formatted = swap(JSX_SPLIT, "\"sm\"", "\"lg\"");
    let edit = swap(JSX, "\"red\"", "\"blue\"");
    conflicts("tag", "a.tsx", [JSX, &formatted, &edit]);
}

#[test]
fn edits_of_a_condition_and_its_body_conflict() {
    let within = |text: &str, limit: &str| {
        let text = swap(text, "  const total", &format!("  if (first > {limit}) {{\n  const total"));
        swap(&text, "\n}\n", "\n  }\n}\n")
    };
    let split = within(SPLIT, "5");
    let want = swap(&swap(&split, "10", "20"), "    second,\n", "    other,\n");
    let edit = within(&edited(), "5");
    clean("body", "a.ts", [&within(BASE, "5"), &swap(&split, "10", "20"), &edit], &want);
    conflicts("condition", "a.ts", [&within(BASE, "5"), &within(SPLIT, "6"), &edit]);
}

#[test]
fn edits_of_neighbouring_statements_conflict() {
    let without = |text: &str| swap(text, "  const label = pickLabel(first);\n", "");
    let texts = [without(BASE), without(&formatted()), without(&edited())];
    conflicts("neighbours", "a.ts", [&texts[0], &texts[1], &texts[2]]);
}

#[test]
fn a_comment_between_two_edits_is_not_enough() {
    let comment = |text: &str| swap(text, "const label = pickLabel(first);", "// Then send it");
    let texts = [comment(BASE), comment(&formatted()), comment(&edited())];
    conflicts("comment", "a.ts", [&texts[0], &texts[1], &texts[2]]);
}

/// The diff could have taken one copy for the other.
#[test]
fn a_repeated_statement_between_two_edits_is_not_enough() {
    let tick = |text: &str| {
        let text = swap(text, "const label = pickLabel(first);", "tick();");
        swap(&text, "\n}\n", "\n  tick();\n}\n")
    };
    let texts = [tick(BASE), tick(&formatted()), tick(&edited())];
    conflicts("repeated", "a.ts", [&texts[0], &texts[1], &texts[2]]);
}

#[test]
fn a_renamed_name_the_other_side_newly_uses_conflicts() {
    let formatted = swap(SPLIT, "const total = sum(", "const count = sum(");
    let ok = swap(&formatted, "    second,\n", "    other,\n");
    clean("another name", "a.ts", [BASE, &formatted, &edited()], &ok);
    for new in ["total", "`${total}`", "`${other + total.size} rows`", "{ total }"] {
        let edit = swap(BASE, "first, second);", &format!("first, {new});"));
        conflicts(new, "a.ts", [BASE, &formatted, &edit]);
    }
}

#[test]
fn a_removed_name_the_other_side_newly_uses_conflicts() {
    // `let`: beside another `const`, the diff could keep either of the two.
    let base = swap(BASE, "const total", "let total");
    let removed = "  const total = sum(
    first,
    10,
  );
";
    let formatted = swap(SPLIT, removed, "");
    let want = swap(&formatted, "    second,\n", "    other,\n");
    let edit = swap(&edited(), "const total", "let total");
    clean("another name", "a.ts", [&base, &formatted, &edit], &want);
    let edit = swap(&base, "first, second);", "first, total);");
    conflicts("removed", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn a_member_renamed_that_the_other_side_names_in_a_string_conflicts() {
    let formatted = swap(SPLIT, "sum(\n", "first.sum(\n");
    let edit = swap(BASE, "first, second);", "first, second[\"sum\"]);");
    conflicts("string", "a.ts", [BASE, &formatted, &edit]);
}

#[test]
fn two_formatters_conflict() {
    // The editor also splits the first call, in its own way.
    let edit = swap(&edited(), "sum(first, 10)", "sum(first,\n    10)");
    conflicts("line breaks", "a.ts", [BASE, &formatted(), &edit]);
    // The editor also indents a line differently.
    let edit = swap(&edited(), "  const label", "    const label");
    conflicts("indentation", "a.ts", [BASE, &formatted(), &edit]);
}

#[test]
fn a_class_list_both_sides_changed_conflicts() {
    let formatted = swap(JSX_SPLIT, "\"sm\"", "\"sm\" className=\"p-2 mt-1\"");
    let base = swap(JSX, "\"sm\"", "\"sm\" className=\"mt-1 p-2\"");
    let edit = swap(&base, "\"mt-1 p-2\"", "\"mt-1 p-2 flex\"");
    conflicts("className", "a.tsx", [&base, &formatted, &edit]);
}

#[test]
fn an_edit_that_wraps_the_code_conflicts() {
    let wrapped = "    if (first) {
  const label = pickLabel(first);
  send(
    label,
    first,
    second,
  );
  }
}
";
    let (head, _) = SPLIT.split_once("  const label").unwrap();
    let formatted = format!("{head}{wrapped}");
    conflicts("if", "a.ts", [BASE, &formatted, &edited()]);

    let edit = swap(JSX, "\"red\"", "\"blue\"");
    let formatted = swap(JSX_SPLIT, "    <Icon", "    <Tooltip>\n    <Icon");
    let formatted = swap(&formatted, "</Button>\n", "</Button>\n    </Tooltip>\n");
    conflicts("element", "a.tsx", [JSX, &formatted, &edit]);
}

/// Unchanged code lies between any two of these edits, but one side put it
/// into something new.
#[test]
fn an_edit_that_wraps_the_unchanged_code_too_conflicts() {
    let more = |text: &str| swap(text, "\n}\n", "\n  done(1);\n  tick(2);\n}\n");
    let (base, formatted, edit) = (more(BASE), more(SPLIT), more(&edited()));
    let wrapped = swap(&formatted, "  const label", "  if (ready) {\n  const label");
    let wrapped = swap(&wrapped, "  done(1);\n", "  done(1);\n  }\n");
    conflicts("if", "a.ts", [&base, &wrapped, &edit]);

    let more = |text: &str| {
        let text = swap(text, "    <Button", "    <Gap />\n    <Button");
        let rest = "</Button>\n    <Rule />\n    <Footer />\n    <End />\n";
        swap(&text, "</Button>\n", rest)
    };
    let (base, formatted) = (more(JSX), more(JSX_SPLIT));
    let edit = swap(&base, "\"red\"", "\"blue\"");
    let want = swap(&formatted, "\"red\"", "\"blue\"");
    clean("not wrapped", "a.tsx", [&base, &formatted, &edit], &want);
    let wrapped = swap(&formatted, "    <Icon", "    <Tooltip>\n    <Icon");
    let wrapped = swap(&wrapped, "<Footer />\n", "<Footer />\n    </Tooltip>\n");
    conflicts("element", "a.tsx", [&base, &wrapped, &edit]);
}

#[test]
fn a_new_break_after_return_conflicts() {
    let returns = |text: &str| swap(text, "\n}\n", "\n  return first;\n}\n");
    let (base, formatted, edit) = (returns(BASE), returns(&formatted()), returns(&edited()));
    let want = swap(&formatted, "    second,\n", "    other,\n");
    clean("no break", "a.ts", [&base, &formatted, &edit], &want);
    let broken = swap(&formatted, "return first", "return\n    first");
    conflicts("break", "a.ts", [&base, &broken, &edit]);
}

#[test]
fn an_edit_over_several_lines_conflicts() {
    let edit = swap(BASE, "first, second);", "first, {\n    other,\n  });");
    conflicts("lines", "a.ts", [BASE, &formatted(), &edit]);
}
