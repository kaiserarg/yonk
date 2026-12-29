//! Two shapes of real files where both sides edited one statement or one JSX
//! tag and one side also moved line breaks (bead yonk-cw5k9.50). They stay a
//! conflict, and so does a name one side lost and the other newly uses in
//! another statement (bead yonk-7wgvu). The clean merges show how close they are
//! to the rule of `reflowed_both_edit.rs`.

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

const SETUP: &str = "function setup(rowStubs, mailStubs) {
  const { openRow, readRow, closeRow } = makeRows(rowStubs);
  const clock = fakeClock(10);
  const { sendMail, listMail } = makeMail(mailStubs);
  return clock;
}
";

/// [`SETUP`] with both patterns split, and nothing edited yet.
const SETUP_SPLIT: &str = "function setup(rowStubs, mailStubs) {
  const {
    openRow,
    readRow,
    closeRow,
  } = makeRows(rowStubs);
  const clock = fakeClock(10);
  const {
    sendMail,
    listMail,
  } = makeMail(mailStubs);
  return clock;
}
";

/// The formatter removes a name of the first statement.
fn without_read() -> String {
    swap(SETUP_SPLIT, "    readRow,\n", "")
}

/// The editor adds a name to the third statement.
fn with_queue() -> String {
    swap(SETUP, "listMail }", "listMail, queueMail }")
}

const FORM: &str = "const Panel = ({ text, pick, save }) => (
  <section>
    <p>Ask here</p>
    <Icon name=\"user\" />
    <Form className=\"p-2\" value={text} onPick={pick} onSave={save} />
  </section>
);
";

const FORM_SPLIT: &str = "const Panel = ({ text, pick, save }) => (
  <section>
    <p>Ask here</p>
    <Icon name=\"user\" />
    <Form
      className=\"p-2\"
      value={text}
      onPick={pick}
      onSave={save}
    />
  </section>
);
";

/// The editor removes a prop of the form.
fn without_pick() -> String {
    swap(FORM, " onPick={pick}", "")
}

// ------------------------------------------------------------------- clean

#[test]
fn edits_of_two_setup_statements_merge() {
    let want = swap(&without_read(), "    listMail,\n", "    listMail, queueMail,\n");
    clean("setup", "a.ts", [SETUP, &without_read(), &with_queue()], &want);
}

#[test]
fn a_removed_prop_and_an_edit_of_another_element_merge() {
    let formatted = swap(FORM_SPLIT, "Ask here", "Ask us");
    let want = swap(&formatted, "      onPick={pick}\n", "");
    clean("prop", "a.tsx", [FORM, &formatted, &without_pick()], &want);
}

// ---------------------------------------------------------------- conflict

/// The first file's shape: one side adds an entry to a pattern and to the
/// object it takes apart, the other removes another one and wraps the lines.
#[test]
fn entries_added_and_removed_in_one_hoisted_statement_conflict() {
    // The value of each entry: one shared helper, or one of its own.
    for own in [false, true] {
        let value = |name: &str| if own { format!("{name}Stub") } else { "stub()".to_owned() };
        let text = |names: &[&str], wrapped: bool| {
            let entries: Vec<_> = names.iter().map(|n| format!("    {n}: {},\n", value(n))).collect();
            let pattern = if wrapped {
                format!("{{\n  {},\n}}", names.join(",\n  "))
            } else {
                format!("{{ {} }}", names.join(", "))
            };
            format!("const {pattern} = hoisted(() => ({{\n{}}}));\n", entries.concat())
        };
        let base = text(&["load", "keep", "pick", "send"], false);
        let formatted = text(&["load", "keep", "send"], true);
        let edit = text(&["load", "draft", "keep", "pick", "send"], false);
        conflicts(&format!("own values: {own}"), "a.ts", [&base, &formatted, &edit]);
    }
}

/// Two unchanged names lie between the edits, but a name is no statement.
#[test]
fn edits_of_one_pattern_conflict() {
    let base = swap(SETUP, "{ openRow, readRow,", "{ readRow, openRow, seekRow,");
    let formatted = swap(&without_read(), "    openRow,\n", "    openRow,\n    seekRow,\n");
    let edit = swap(&base, "closeRow }", "closeRow, dropRow }");
    conflicts("pattern", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn a_changed_and_a_removed_prop_of_one_tag_conflict() {
    let formatted = swap(FORM_SPLIT, "\"p-2\"", "\"p-4\"");
    conflicts("tag", "a.tsx", [FORM, &formatted, &without_pick()]);
}

/// The second file's shape: the side that changed the tag also put the code
/// into a new element.
#[test]
fn edits_of_one_tag_in_a_new_element_conflict() {
    let formatted = swap(FORM_SPLIT, "\"p-2\"", "\"p-4\"");
    let (head, rest) = formatted.split_once("    <p>").unwrap();
    let (body, tail) = rest.split_once("  </section>").unwrap();
    let body: String = format!("    <p>{body}").lines().map(|l| format!("  {l}\n")).collect();
    let wrapped = format!("{head}    <div>\n{body}    </div>\n  </section>{tail}");
    conflicts("wrapped", "a.tsx", [FORM, &wrapped, &without_pick()]);
}

/// [`SETUP`], the formatter's removal and its rename of a name, each with the
/// last statement split by the formatter.
fn with_use() -> [String; 3] {
    let split = |text: &str| swap(text, "return clock;", "return use(\n    clock,\n  );");
    let renamed = swap(SETUP_SPLIT, "    readRow,\n", "    scanRow,\n");
    let base = swap(SETUP, "return clock;", "return use(clock);");
    [base, split(&without_read()), split(&renamed)]
}

#[test]
fn a_removed_or_renamed_name_the_other_side_newly_uses_conflicts() {
    let [base, removed, renamed] = with_use();
    let edit = swap(&base, "use(clock)", "use(clock, readRow)");
    conflicts("removed", "a.ts", [&base, &removed, &edit]);
    conflicts("renamed", "a.ts", [&base, &renamed, &edit]);

    // Another name merges.
    let edit = swap(&base, "use(clock)", "use(clock, other)");
    for formatted in [removed, renamed] {
        let want = swap(&formatted, "    clock,\n", "    clock, other,\n");
        clean("another name", "a.ts", [&base, &formatted, &edit], &want);
    }
}

/// Not a case of `reflowed`: `same_statement` is asked first and merges the
/// third statement, so it has to see that the first one lost the name.
#[test]
fn a_removed_name_newly_used_in_a_statement_only_reformatted_conflicts() {
    let edit = swap(SETUP, "makeMail(mailStubs)", "makeMail(mailStubs, readRow)");
    conflicts("removed", "a.ts", [SETUP, &without_read(), &edit]);
    let renamed = swap(SETUP_SPLIT, "    readRow,\n", "    scanRow,\n");
    conflicts("renamed", "a.ts", [SETUP, &renamed, &edit]);
}

/// The name stays in the text, but not as a name that is bound.
#[test]
fn a_lost_name_that_is_still_written_somewhere_conflicts() {
    let edit = swap(SETUP, "makeMail(mailStubs)", "makeMail(mailStubs, readRow)");
    let renamed = swap(SETUP_SPLIT, "    readRow,\n", "    readRow: scanRow,\n");
    conflicts("key", "a.ts", [SETUP, &renamed, &edit]);

    let member = |text: &str| swap(text, "fakeClock(10)", "fakeClock(rowStubs.readRow)");
    let (base, removed) = (member(SETUP), member(&without_read()));
    conflicts("member", "a.ts", [&base, &removed, &member(&edit)]);

    // Bound again, but only inside a callback.
    let inner = |text: &str| swap(text, "fakeClock(10)", "fakeClock((readRow) => readRow.at)");
    let (base, removed) = (inner(SETUP), inner(&without_read()));
    conflicts("inner", "a.ts", [&base, &removed, &inner(&edit)]);

    let edit = swap(SETUP, "makeMail(mailStubs)", "makeMail(mailStubs, `${readRow}`)");
    conflicts("template", "a.ts", [SETUP, &without_read(), &edit]);
}

/// The formatter takes the name out of the pattern and binds it next to it.
#[test]
fn a_name_bound_another_way_merges() {
    let bound = "  } = makeRows(rowStubs);\n  const readRow = rowStubs.read;\n";
    let formatted = swap(&without_read(), "  } = makeRows(rowStubs);\n", bound);
    let edit = swap(SETUP, "makeMail(mailStubs)", "makeMail(mailStubs, readRow)");
    let want = swap(&formatted, "makeMail(mailStubs)", "makeMail(mailStubs, readRow)");
    clean("bound", "a.ts", [SETUP, &formatted, &edit], &want);
}

const PY: &str = "def setup(rows, mail):
    open_row, read_row, close_row = make_rows(rows)
    clock = fake_clock(10)
    pair = make_mail([\"a\", \"b\"], mail)
    return clock, pair
";

const PY_LIST: &str = "[
        \"a\",
        \"b\",
    ]";

const GO: &str = "package a

func setup(rows Rows, mail Mail) Pair {
\topenRow, readRow, closeRow := makeRows(rows)
\tclock := fakeClock(10)
\tpair := makeMail([]string{\"a\", \"b\"}, mail)
\treturn use(clock, pair)
}
";

const GO_LIST: &str = "[]string{
\t\t\"a\",
\t\t\"b\",
\t}";

/// The first statement loses a name, the third one is only split, and the
/// other side passes that name, or another one, to the third.
#[test]
fn a_lost_name_newly_used_conflicts_and_another_one_merges() {
    let ts_removed = without_read();
    let ts_renamed = swap(SETUP_SPLIT, "    readRow,\n", "    scanRow,\n");
    let py = swap(PY, "[\"a\", \"b\"]", PY_LIST);
    let go = swap(GO, "[]string{\"a\", \"b\"}", GO_LIST);
    for (path, base, sides, lost, call) in [
        ("a.ts", SETUP, [ts_removed, ts_renamed], "readRow", "(mailStubs)"),
        (
            "a.py",
            PY,
            ["", " scan_row,"].map(|to| swap(&py, " read_row,", to)),
            "read_row",
            "], mail)",
        ),
        (
            "a.go",
            GO,
            ["", " scanRow,"].map(|to| swap(&go, " readRow,", to)),
            "readRow",
            "}, mail)",
        ),
    ] {
        let using = |text: &str, name: &str| {
            swap(text, call, &call.replace(')', &format!(", {name})")))
        };
        for formatted in &sides {
            conflicts("lost", path, [base, formatted, &using(base, lost)]);
            let want = using(formatted, "other");
            clean("other", path, [base, formatted, &using(base, "other")], &want);
        }
    }
}

/// One side renames or removes a field or key and both edit a later call, the
/// other side with a new use of that member, or of another one.
#[test]
fn a_lost_member_newly_used_conflicts_and_another_one_merges() {
    let ts = |first: &str| {
        format!("function setup(o, x) {{\n  {first}\n  k();\n  k();\n  g(A, b, C);\n}}\n")
    };
    let py = |first: &str| {
        format!("def setup(self, o, x):\n    {first}\n    k()\n    k()\n    g(A, b, C)\n")
    };
    let go = |first: &str| {
        format!("package a\n\nfunc setup(o opts, x int) {{\n\t{first}\n\tk()\n\tk()\n\tg(A, b, C)\n}}\n")
    };
    for (path, base, side, lost, other) in [
        ("a.ts", ts("this.timer = x;"), ts("this.clock = x;"), "this.timer", "this.other"),
        (
            "a.ts",
            ts("const p = { open: 1, read: x };"),
            ts("const p = { open: 1 };"),
            "p.read",
            "p.other",
        ),
        (
            "a.ts",
            ts("const p = { open: 1, read: x };"),
            ts("const p = { open: 1, scan: x };"),
            "p[\"read\"]",
            "p[\"other\"]",
        ),
        ("a.py", py("self.timer = x"), py("self.clock = x"), "self.timer", "self.other"),
        (
            "a.py",
            py("p = {\"open\": 1, \"read\": x}"),
            py("p = {\"open\": 1}"),
            "p[\"read\"]",
            "p[\"other\"]",
        ),
        ("a.py", py("p = Opts(read=x)"), py("p = Opts(scan=x)"), "p.read", "p.other"),
        ("a.go", go("o.timer = x"), go("o.clock = x"), "o.timer", "o.other"),
        ("a.go", go("p := opts{read: x}"), go("p := opts{scan: x}"), "p.read", "p.other"),
        (
            "a.go",
            go("p := opts{open: 1, read: x}"),
            go("p := opts{open: 1}"),
            "p.read",
            "p.other",
        ),
    ] {
        let call = |text: &str, a: &str, c: &str| swap(text, "(A, b, C)", &format!("({a}, b, {c})"));
        let (from, side_text) = (call(&base, "a", "c"), call(&side, "a2", "c"));
        conflicts(lost, path, [&from, &side_text, &call(&base, "a", lost)]);
        let edit = call(&base, "a", other);
        clean(other, path, [&from, &side_text, &edit], &call(&side, "a2", other));
        // The side still has the member.
        let kept = call(&base, "a2", "c");
        let edit = call(&base, "a", lost);
        clean("kept", path, [&from, &kept, &edit], &call(&base, "a2", lost));
    }
}

#[test]
fn both_sides_reformatting_conflicts() {
    let edit = swap(&with_queue(), "makeRows(rowStubs)", "makeRows(\n    rowStubs,\n  )");
    conflicts("two layouts", "a.ts", [SETUP, &without_read(), &edit]);
}

#[test]
fn one_class_name_both_sides_changed_conflicts() {
    let formatted = swap(FORM_SPLIT, "\"p-2\"", "\"p-4\"");
    let edit = swap(FORM, "\"p-2\"", "\"p-2 flex\"");
    conflicts("className", "a.tsx", [FORM, &formatted, &edit]);
}
