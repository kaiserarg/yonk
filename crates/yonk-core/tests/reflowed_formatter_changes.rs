//! One side's formatter also changed white space that JSX or a template drops,
//! or put parentheses around JSX after `&&` or in a branch of `? :`. The other
//! side edited the code (bead yonk-cw5k9.77).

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

const CALL: &str = "  send(first, second);\n";
const SPLIT: &str = "  send(\n    first,\n    second,\n  );\n";

fn body(call: &str, line: &str) -> String {
    format!("function f(cond) {{\n{call}{line}\n}}\n")
}

/// The formatter splits a call and turns `from` into `to`; the editor changes
/// an argument of the call.
fn formats(name: &str, path: &str, from: &str, to: &str) {
    let (base, formatted) = (body(CALL, from), body(SPLIT, to));
    let edit = base.replace("second", "other");
    let want = formatted.replace("second", "other");
    clean(name, path, [&base, &formatted, &edit], &want);
}

/// Like [`formats`], but it must stay a conflict because of `from` and `to`:
/// with `from` alone it merges.
fn refuses(name: &str, path: &str, from: &str, to: &str) {
    formats(name, path, from, from);
    let (base, formatted) = (body(CALL, from), body(SPLIT, to));
    let edit = base.replace("second", "other");
    conflicts(name, path, [&base, &formatted, &edit]);
}

/// The formatter turns `from` into `to` and the editor turns `from` into
/// `edit`: it merges to `want`, whether the formatter also split the call or
/// not.
fn edits(name: &str, path: &str, [from, to, edit]: [&str; 3], want: &str) {
    for call in [CALL, SPLIT] {
        let texts = [body(CALL, from), body(call, to), body(CALL, edit)];
        clean(name, path, [&texts[0], &texts[1], &texts[2]], &body(call, want));
    }
}

/// Like [`edits`], but it stays a conflict although the formatter's work alone
/// merges with an edit elsewhere.
fn touches(name: &str, path: &str, [from, to, edit]: [&str; 3]) {
    formats(name, path, from, to);
    for call in [CALL, SPLIT] {
        let texts = [body(CALL, from), body(call, to), body(CALL, edit)];
        conflicts(name, path, [&texts[0], &texts[1], &texts[2]]);
    }
}

// ------------------------------------------------------------------- clean

const LONG: &str = "  return (\n    <p>\n      one two three {cond}\n    </p>\n  );";
const WRAPPED: &str = "  return (\n    <p>\n      one two\n      three {cond}\n    </p>\n  );";

#[test]
fn jsx_text_may_break_between_words() {
    for path in ["a.tsx", "a.jsx"] {
        formats("wrapped", path, LONG, WRAPPED);
        formats("joined", path, WRAPPED, LONG);
        let tabs = WRAPPED.replace("two\n      ", "two \t\n\t\t");
        formats("tabs", path, LONG, &tabs);
    }
}

#[test]
fn jsx_text_may_break_at_its_start_and_end() {
    let split = "  return <b>\n    one two\n  </b>;";
    formats("split", "a.tsx", "  return <b>one two</b>;", split);
    formats("joined", "a.tsx", split, "  return <b>one two</b>;");
    formats("start", "a.tsx", "  return <b>one {cond}</b>;", "  return <b>\n    one {cond}\n  </b>;");
}

#[test]
fn an_expression_beside_moved_jsx_text_may_be_edited() {
    edits(
        "inside {}",
        "a.tsx",
        [
            "  return <b>{first} ({cond.name})</b>;",
            "  return <b>\n    {first} (\n    {cond.name})\n  </b>;",
            "  return <b>{first} ({cond.title})</b>;",
        ],
        "  return <b>\n    {first} (\n    {cond.title})\n  </b>;",
    );
}

#[test]
fn blanks_around_a_line_break_between_elements_may_go() {
    let base = "  return <b>{cond} \n    <i />\t\n  </b>;";
    let formatted = "  return <b>{cond}\n    <i />\n  </b>;";
    formats("dropped", "a.tsx", base, formatted);
    formats("added", "a.tsx", formatted, base);
    formats("joined", "a.tsx", base, "  return <b>{cond}<i /></b>;");
}

#[test]
fn an_added_statement_beside_moved_jsx_text_merges() {
    let want = format!("  stop();\n{WRAPPED}");
    edits("added", "a.tsx", [LONG, WRAPPED, &format!("  stop();\n{LONG}")], &want);
}

#[test]
fn white_space_inside_a_substitution_may_change() {
    let joined = "  const x = `a ${f(first, [cond])} b`;";
    let split = "  const x = `a ${f(\n    first,\n    [cond]\n  )} b`;";
    for path in ["a.ts", "a.tsx", "a.js"] {
        formats("split", path, joined, split);
        formats("joined", path, split, joined);
    }
    formats("spaces", "a.ts", "  const x = `${ cond }${a+b}`;", "  const x = `${cond}${a + b}`;");
    formats(
        "nested",
        "a.ts",
        "  const x = `a ${cond ? `b ${ c } d` : \"\"}`;",
        "  const x = `a ${\n    cond ? `b ${c} d` : \"\"\n  }`;",
    );
}

const AND: &str = "  return <p>{cond && <b id=\"x\">a</b>}</p>;";
const AND_SPLIT: &str =
    "  return <p>{cond && (\n    <b id=\"x\">a</b>\n  )}</p>;";

#[test]
fn parentheses_on_their_own_lines_may_be_added_after_and() {
    for path in ["a.tsx", "a.jsx"] {
        formats("&&", path, AND, AND_SPLIT);
        let [edit, want] = [AND, AND_SPLIT].map(|text| text.replace("\"x\"", "\"y\""));
        edits("edit inside", path, [AND, AND_SPLIT, &edit], &want);
    }
    formats("last of more", "a.tsx", "  const x = a && b && <i />;", "  const x = a && b && (\n    <i />\n  );");
}

#[test]
fn parentheses_on_their_own_lines_may_be_added_in_a_ternary() {
    let base = "  const x = cond ? <a /> : <b />;";
    let both = "  const x = cond ? (\n    <a />\n  ) : (\n    <b />\n  );";
    formats("both", "a.tsx", base, both);
    formats("first", "a.tsx", base, "  const x = cond ? (\n    <a />\n  ) : <b />;");
    formats("second", "a.jsx", base, "  const x = cond ? <a /> : (\n    <b />\n  );");
}

#[test]
fn all_three_at_once_merge() {
    formats(
        "all",
        "a.tsx",
        "  return <p>{cond && <b id={`x-${f(a, b)}`}>one two</b>} three</p>;",
        "  return <p>\n    {cond && (\n      <b id={`x-${f(\n        a,\n        b\n      )}`}>\n        one\n        two\n      </b>\n    )} three\n  </p>;",
    );
}

// ---------------------------------------------------------------- conflict

#[test]
fn a_space_lost_or_gained_on_the_page_conflicts() {
    let split = "  return <b>\n    a\n    {cond}\n  </b>;";
    refuses("a {b}", "a.tsx", "  return <b>a {cond}</b>;", split);
    refuses("gained", "a.tsx", split, "  return <b>a {cond}</b>;");
    refuses("{b} a", "a.tsx", "  return <b>{cond} a</b>;", "  return <b>{cond}\n    a</b>;");
    refuses("{a} {b}", "a.tsx", "  return <b>{a} {b}</b>;", "  return <b>{a}\n    {b}</b>;");
    refuses("ab", "a.tsx", "  return <b>ab</b>;", "  return <b>a\n    b</b>;");
    refuses("two spaces", "a.tsx", "  return <b>a  b</b>;", "  return <b>a\n    b</b>;");
    refuses("spaces alone", "a.tsx", "  return <b> </b>;", "  return <b>\n  </b>;");
}

#[test]
fn an_unusual_blank_conflicts() {
    for blank in ['\u{A0}', '\u{2003}', '\u{2028}', '\u{FEFF}', '\u{200B}', '\u{2060}', '\u{C}'] {
        let base = format!("  return <b>one{blank}two three</b>;");
        let name = format!("{blank:?}");
        conflicts_beside_split(&name, &base, &base.replace(" three", "\n    three"));
        let edge = format!("  return <b>{{cond}}{blank}\n  </b>;");
        conflicts_beside_split(&name, &edge, &edge.replace('\n', "\n\n"));
    }
}

/// The formatter splits the call and turns `from` into `to`. The parser reads
/// some blanks as an error, so [`refuses`] is too much to ask.
fn conflicts_beside_split(name: &str, from: &str, to: &str) {
    let (base, formatted) = (body(CALL, from), body(SPLIT, to));
    let edit = base.replace("second", "other");
    conflicts(name, "a.tsx", [&base, &formatted, &edit]);
}

#[test]
fn a_break_beside_a_character_reference_conflicts() {
    for (name, a, b) in [
        ("before", "a&nbsp;b c", "a&nbsp;b\n    c"),
        ("after", "b c&nbsp;d", "b\n    c&nbsp;d"),
        ("between", "&amp;&lt;", "&amp;\n    &lt;"),
    ] {
        let (a, b) = (format!("  return <b>{a}</b>;"), format!("  return <b>{b}</b>;"));
        refuses(name, "a.tsx", &a, &b);
        refuses(name, "a.tsx", &b, &a);
    }
}

#[test]
fn an_explicit_space_added_or_removed_conflicts() {
    let bare = "  return <b>\n    a {cond}\n  </b>;";
    let explicit = "  return <b>\n    a{\" \"}\n    {cond}\n  </b>;";
    refuses("added", "a.tsx", bare, explicit);
    refuses("removed", "a.tsx", explicit, bare);
}

#[test]
fn white_space_of_a_template_outside_a_substitution_conflicts() {
    refuses("space", "a.ts", "  const x = `a ${b} c`;", "  const x = `a ${b}  c`;");
    refuses("break", "a.ts", "  const x = `a ${b} c`;", "  const x = `a ${b}\n  c`;");
    refuses("both", "a.ts", "  const x = `a ${b} c`;", "  const x = `a  ${ b } c`;");
    refuses("nested", "a.ts", "  const x = `${f(`a b`)}`;", "  const x = `${f(`a  b`)}`;");
    refuses("type", "a.ts", "  type T = `a ${B}`;", "  type T = `a ${ B }`;");
}

#[test]
fn a_substitution_with_more_than_tokens_conflicts() {
    for (name, a, b) in [
        ("comment", "`${/* c */ b}`", "`${/* c */  b}`"),
        ("comment added", "`${b}`", "`${b /* c */}`"),
        ("function", "`${f(() => { return x; })}`", "`${f(() => { return\n x; })}`"),
        ("string", "`${f('a b')}`", "`${f('a  b')}`"),
        ("comma", "`${f(a, b)}`", "`${f(a, b,)}`"),
        ("jsx", "`${f(<b>a b</b>)}`", "`${f(<b>a  b</b>)}`"),
        ("async", "`${f(async x => x)}`", "`${f(async\n x => x)}`"),
    ] {
        let line = |x: &str| format!("  const x = {x};");
        conflicts_beside_split(name, &line(a), &line(b));
    }
}

#[test]
fn parentheses_with_a_comment_conflict() {
    refuses(
        "comment",
        "a.tsx",
        "  const x = cond && /* c */ <i />;",
        "  const x = cond && (\n    /* c */ <i />\n  );",
    );
    refuses("new comment", "a.tsx", "  const x = cond && <i />;", "  const x = cond && (\n    // c\n    <i />\n  );");
}

#[test]
fn parentheses_around_anything_but_jsx_conflict() {
    for inner in ["f(a)", "a + b", "\"a\"", "a"] {
        let (bare, wrapped) = (inner.to_owned(), format!("(\n    {inner}\n  )"));
        for line in ["  const x = cond && @;", "  const x = cond ? @ : c;"] {
            let (bare, wrapped) = (line.replace('@', &bare), line.replace('@', &wrapped));
            refuses(inner, "a.tsx", &bare, &wrapped);
        }
    }
}

#[test]
fn parentheses_around_jsx_in_another_place_conflict() {
    for line in ["  const x = cond || @;", "  const x = cond ?? @;", "  run(@);", "  const x = [@];"] {
        refuses(line, "a.tsx", &line.replace('@', "<i />"), &line.replace('@', "(\n    <i />\n  )"));
    }
}

/// `reflowed_punctuation.rs` wants these conflicts.
#[test]
fn parentheses_removed_or_added_inside_a_line_conflict() {
    refuses("removed", "a.tsx", AND_SPLIT, AND);
    refuses("inside a line", "a.tsx", AND, "  return <p>{cond && (<b id=\"x\">a</b>)}</p>;");
    refuses("one break", "a.tsx", AND, "  return <p>{cond && (\n    <b id=\"x\">a</b>)}</p>;");
}

#[test]
fn an_edit_of_the_changed_jsx_text_conflicts() {
    for (name, edit) in [
        ("word", LONG.replace("three", "four")),
        ("other word", LONG.replace("one", "zero")),
        ("removed", LONG.replace("one two three ", "")),
        ("element", LONG.replace("three", "<b>three</b>")),
    ] {
        touches(name, "a.tsx", [LONG, WRAPPED, &edit]);
    }
}

#[test]
fn both_sides_laying_out_one_jsx_text_conflict() {
    let edit = LONG.replace("one two", "one\n      two").replace("cond", "other");
    touches("text", "a.tsx", [LONG, WRAPPED, &edit]);
}

#[test]
fn an_edit_of_the_changed_template_conflicts() {
    let base = "  const x = `a ${f(first, cond)} b`;";
    let split = "  const x = `a ${f(\n    first,\n    cond\n  )} b`;";
    for edit in [base.replace("cond", "other"), base.replace(" b`", " c`")] {
        touches("template", "a.ts", [base, split, &edit]);
    }
}

#[test]
fn an_edit_at_the_new_parentheses_conflicts() {
    for (name, edit) in [
        ("operator", AND.replace("&&", "||")),
        ("wrapped", AND.replace("<b id=\"x\">a</b>", "<i><b id=\"x\">a</b></i>")),
        ("call", AND.replace("<b id=\"x\">a</b>", "f(<b id=\"x\">a</b>)")),
        ("own pair", AND.replace("<b id=\"x\">a</b>", "(<b id=\"x\">a</b>)").replace("\"x\"", "\"y\"")),
        ("more", AND.replace("</b>}", "</b> && c}")),
    ] {
        touches(name, "a.tsx", [AND, AND_SPLIT, &edit]);
    }
}
