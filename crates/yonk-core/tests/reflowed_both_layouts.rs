//! Both sides moved line breaks, and at most one of them also edited the code:
//! the white space is merged gap by gap (bead yonk-cw5k9.79). Every conflict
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

/// Like [`clean`], for a result that depends on which side is ours: `wants` is
/// the merge as given, and the one with the sides swapped.
fn clean_by_order(name: &str, path: &str, texts: [&str; 3], wants: [&str; 2]) {
    each_way(path, texts, |how, got| {
        let want = wants[usize::from(how.contains("swapped"))];
        match got {
            MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
            MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
        }
    });
}

/// `text` with every indentation of two spaces turned into one of four.
fn four(text: &str) -> String {
    let deeper = |line: &str| {
        let code = line.trim_start();
        format!("{}{code}\n", " ".repeat(2 * (line.len() - code.len())))
    };
    text.lines().map(deeper).collect()
}

const BASE: &str = "function Entry({ item, onOpen }) {
  const title = pick(item.title, item.name);
  track(item.id, title);
  return (
    <li>
      {item.url ? (
        <Link href={item.url}>{title}</Link>
      ) : null}
    </li>
  );
}
";

/// The editor's: another branch over several lines, and the first call split.
const EDIT: &str = "function Entry({ item, onOpen }) {
  const title = pick(
    item.title,
    item.name
  );
  track(item.id, title);
  return (
    <li>
      {item.url ? (
        <Link href={item.url}>{title}</Link>
      ) : (
        <button
          type=\"button\"
          onClick={onOpen}
        >
          <b>{title}</b>
        </button>
      )}
    </li>
  );
}
";

const TRACK: &str = "  track(item.id, title);\n";
const TRACK_SPLIT: &str = "  track(\n    item.id,\n    title\n  );\n";
const PICK: &str = "pick(item.title, item.name)";
const PICK_SPLIT: &str = "pick(\n    item.title,\n    item.name\n  )";

/// The formatter only splits the second call.
fn formatted() -> String {
    swap(BASE, TRACK, TRACK_SPLIT)
}

fn merged() -> String {
    swap(EDIT, TRACK, TRACK_SPLIT)
}

// ------------------------------------------------------------------- clean

#[test]
fn an_edit_keeps_the_line_breaks_of_both_sides() {
    for path in ["a.tsx", "a.jsx"] {
        clean("component", path, [BASE, &formatted(), EDIT], &merged());
    }
}

/// The formatter joins the attributes of the `<Link>`. The diff takes the end
/// of the new `<button>` for the end of that link, but it is another element.
#[test]
fn a_new_element_keeps_its_own_line_breaks() {
    let link = |name: &str, on: &str, space: &str| {
        format!("<{name}{space}{on}={{item.url}}{space}className=\"p-5\">\n          {{title}}\n        </{name}>")
    };
    let old = "<Link href={item.url}>{title}</Link>";
    let long = "\n          ";
    let base = swap(BASE, old, &link("Link", "href", long));
    let formatted = swap(&formatted(), old, &link("Link", "href", " "));
    let branch = format!("{}\n      ) : item.id ? (\n        <a>\n          {{title}}\n        </a>", link("button", "onClick", long));
    let edit = swap(EDIT, old, &branch);
    let want = swap(&merged(), old, &branch);
    clean("button", "a.tsx", [&base, &formatted, &edit], &want);
}

#[test]
fn line_breaks_both_sides_removed_or_one_side_removed_stay_away() {
    // The base has both calls split; each side joins one of them.
    let base = swap(&formatted(), PICK, PICK_SPLIT);
    let formatted = swap(BASE, PICK, PICK_SPLIT);
    let edit = swap(&merged(), PICK_SPLIT, PICK);
    let want = swap(&edit, TRACK_SPLIT, TRACK);
    clean("joined", "a.tsx", [&base, &formatted, &edit], &want);
}

#[test]
fn a_trailing_comma_goes_with_its_line_break() {
    let comma = |text: &str| swap(text, "    title\n  );", "    title,\n  );");
    clean("comma", "a.tsx", [BASE, &comma(&formatted()), EDIT], &comma(&merged()));
}

#[test]
fn a_class_method_merges() {
    let class = |text: &str| {
        let method = text.replace("function Entry", "render");
        let lines = method.lines().map(|l| format!("  {l}\n"));
        format!("class View {{\n  size = 1;\n\n{}}}\n", lines.collect::<String>())
    };
    let texts = [class(BASE), class(&formatted()), class(EDIT)];
    clean("method", "a.tsx", [&texts[0], &texts[1], &texts[2]], &class(&merged()));
}

/// It returns JSX: without any, `whitespace` merges the lines.
const CALLS: &str = "function f(first, second) {
  send(first, second, 10);
  const total = sum(first, 10);
  const last = max(second, 20);
  return <p>{total}</p>;
}
";

/// Nobody changed the code. Both sides split `send`, each in its own way, and
/// each also splits one call the other leaves alone.
#[test]
fn two_layouts_of_the_same_code_merge() {
    let one = swap(CALLS, "(first, second, 10)", "(\n    first,\n    second,\n    10\n  )");
    let one = swap(&one, "sum(first, 10)", "sum(\n    first,\n    10\n  )");
    let two = swap(CALLS, "(first, second, 10)", "(first,\n    second,\n    10)");
    let two = swap(&two, "max(second, 20)", "max(\n    second,\n    20\n  )");
    // Only the first side breaks the line after `send(` and before its `)`.
    let want = swap(&one, "max(second, 20)", "max(\n    second,\n    20\n  )");
    for path in ["a.tsx", "a.jsx"] {
        clean("layouts", path, [CALLS, &one, &two], &want);
    }
}

#[test]
fn a_gap_both_sides_changed_comes_from_ours() {
    let one = swap(CALLS, "(first, second, 10)", "(\n    first, second, 10)");
    let one = swap(&one, "sum(first, 10)", "sum(\n    first, 10)");
    let two = swap(CALLS, "(first, second, 10)", "(\n\n    first, second, 10)");
    let two = swap(&two, "max(second, 20)", "max(\n    second, 20)");
    let wants = [&one, &two].map(|ours| {
        let text = ours.replace("sum(first, 10)", "sum(\n    first, 10)");
        text.replace("max(second, 20)", "max(\n    second, 20)")
    });
    clean_by_order("ours", "a.tsx", [CALLS, &one, &two], [&wants[0], &wants[1]]);
}

/// One side goes from four spaces to two and splits a call. The other joins
/// another call, but in gaps the first side changed too, and that one wins.
#[test]
fn a_new_indentation_step_wins() {
    let base = swap(CALLS, "sum(first, 10)", "sum(\n    first,\n    10\n  )");
    let step = swap(&base, "max(second, 20)", "max(\n    second,\n    20\n  )");
    let joined = swap(&four(CALLS), "max(second, 20)", "max(second,20)");
    clean("step", "a.tsx", [&four(&base), &step, &joined], &step);
}

// ---------------------------------------------------------------- conflict

#[test]
fn code_changed_on_both_sides_conflicts() {
    let formatted = swap(&formatted(), "    title\n", "    item\n");
    conflicts("both edited", "a.tsx", [BASE, &formatted, EDIT]);
}

/// The break would end the statement.
#[test]
fn a_break_after_return_conflicts() {
    let returns = |text: &str| swap(text, "\n}\n", "\n  function g() {\n    return title;\n  }\n}\n");
    let (base, formatted) = (returns(BASE), returns(&formatted()));
    let (edit, want) = (returns(EDIT), returns(&merged()));
    clean("control", "a.tsx", [&base, &formatted, &edit], &want);
    let broken = |text: &str| swap(text, "return title", "return\n      title");
    conflicts("formatter", "a.tsx", [&base, &broken(&formatted), &edit]);
    conflicts("editor", "a.tsx", [&base, &formatted, &broken(&edit)]);
}

#[test]
fn white_space_in_a_string_template_or_comment_conflicts() {
    for (name, line, changed) in [
        ("string", "log('a b');", "log('a  b');"),
        ("template", "log(`a b`);", "log(`a  b`);"),
        ("template over lines", "log(`a\n  b`);", "log(`a\n    b`);"),
        ("comment", "log(/* a b */ 1);", "log(/* a  b */ 1);"),
    ] {
        let with = |text: &str| swap(text, "  return (\n", &format!("  {line}\n  return (\n"));
        let (base, formatted) = (with(BASE), with(&formatted()));
        let (edit, want) = (with(EDIT), with(&merged()));
        clean(name, "a.tsx", [&base, &formatted, &edit], &want);
        conflicts(name, "a.tsx", [&base, &swap(&formatted, line, changed), &edit]);
    }
}

/// A line that one side breaks beside a comment.
#[test]
fn a_break_beside_a_comment_conflicts() {
    let with = |text: &str| swap(text, "  return (\n", "  log(/* why */ 1);\n  return (\n");
    let (base, formatted, edit) = (with(BASE), with(&formatted()), with(EDIT));
    clean("control", "a.tsx", [&base, &formatted, &edit], &with(&merged()));
    let broken = |text: &str| swap(text, "log(/* why */ 1)", "log(\n    /* why */ 1)");
    conflicts("formatter", "a.tsx", [&base, &broken(&formatted), &edit]);
    conflicts("editor", "a.tsx", [&base, &formatted, &broken(&edit)]);
}

/// Ours splits a call with four spaces that theirs, now at two, leaves alone.
#[test]
fn a_split_call_in_the_old_step_conflicts() {
    let split = "max(\n    second,\n    20\n  )";
    let step = swap(CALLS, "sum(first, 10)", "sum(\n    first,\n    10\n  )");
    let old = four(&swap(CALLS, "max(second, 20)", split));
    conflicts("steps", "a.tsx", [&four(CALLS), &step, &old]);
    // The same two layouts merge when nobody changes the step.
    let two = swap(CALLS, "max(second, 20)", split);
    let want = swap(&step, "max(second, 20)", split);
    clean("control", "a.tsx", [CALLS, &step, &two], &want);
}

/// The formatter went from four spaces to two, but the new branch has four.
#[test]
fn new_code_in_the_old_step_conflicts() {
    conflicts("steps", "a.tsx", [&four(BASE), &formatted(), &four(EDIT)]);
    let texts = [BASE, &formatted(), EDIT, &merged()].map(four);
    clean("control", "a.tsx", [&texts[0], &texts[1], &texts[2]], &texts[3]);
}

#[test]
fn two_new_steps_conflict() {
    let one = swap(CALLS, "sum(first, 10)", "sum(\n    first,\n    10\n  )");
    let two = swap(CALLS, "max(second, 20)", "max(\n    second,\n    20\n  )");
    let tabs = |text: &str| text.replace("  ", "\t");
    conflicts("tabs", "a.tsx", [&four(CALLS), &one, &tabs(&two)]);
    let mixed = swap(EDIT, "    item.title,", "  \titem.title,");
    conflicts("mixed", "a.tsx", [BASE, &formatted(), &mixed]);
}

/// A comma after a rest element is a syntax error.
#[test]
fn a_trailing_comma_after_a_new_rest_element_conflicts() {
    let base = "function f(row) {
  const [first, other] = row;
  send(first, other);
  return <p>{first}</p>;
}
";
    let split = |name: &str, comma: &str| format!("[\n    first,\n    {name}{comma}\n  ]");
    // The new element has lines of its own, so that `finish` cannot write it.
    let edit = |name: &str| {
        let text = swap(base, "[first, other]", &format!("[first, {name}]"));
        let text = swap(&text, "send(first, other)", "send(\n    first,\n    other\n  )");
        let element = "(\n    <p>\n      <b>{first}</b>\n    </p>\n  )";
        swap(&text, "<p>{first}</p>", element)
    };
    let formatted = swap(base, "[first, other]", &split("other", ","));
    let want = swap(&edit("other"), "[first, other]", &split("other", ","));
    clean("control", "a.tsx", [base, &formatted, &edit("other")], &want);
    conflicts("rest", "a.tsx", [base, &formatted, &edit("...other")]);
}

/// The editor put the call into an `if`: the formatter's lines would be
/// indented too little there.
#[test]
fn a_call_split_where_the_other_side_indents_deeper_conflicts() {
    let wrapped = swap(EDIT, TRACK, "  if (title) {\n    track(item.id, title);\n  }\n");
    conflicts("if", "a.tsx", [BASE, &formatted(), &wrapped]);
    let base = swap(BASE, TRACK, &format!("{TRACK}  log(item.id, 1);\n"));
    let formatted = swap(&base, "log(item.id, 1)", "log(\n    item.id,\n    1\n  )");
    let edit = swap(&wrapped, "  return (\n", "  log(item.id, 1);\n  return (\n");
    let want = swap(&edit, "log(item.id, 1)", "log(\n    item.id,\n    1\n  )");
    clean("control", "a.tsx", [&base, &formatted, &edit], &want);
}
