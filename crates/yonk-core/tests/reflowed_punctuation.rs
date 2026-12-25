//! One side's formatter also changed punctuation that means nothing: a leading
//! `|`, the `;` or `,` between type members, or parentheses around JSX. The
//! other side edited the code (bead yonk-cw5k9.30).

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

/// [`formats`] in both directions.
fn formats_both(name: &str, path: &str, a: &str, b: &str) {
    formats(name, path, a, b);
    formats(&format!("{name}, back"), path, b, a);
}

/// Like [`formats`], but it must stay a conflict because of `from` and `to`:
/// with `from` alone it merges.
fn refuses(name: &str, path: &str, from: &str, to: &str) {
    formats(name, path, from, from);
    let (base, formatted) = (body(CALL, from), body(SPLIT, to));
    let edit = base.replace("second", "other");
    conflicts(name, path, [&base, &formatted, &edit]);
}

/// Both sides change `line`: it stays a conflict, whether the formatter also
/// split the call or not.
fn touches(name: &str, path: &str, line: &str, formatted: &str, edited: &str) {
    for call in [CALL, SPLIT] {
        let texts = [body(CALL, line), body(call, formatted), body(CALL, edited)];
        conflicts(name, path, [&texts[0], &texts[1], &texts[2]]);
    }
}

// ------------------------------------------------------------------- clean

#[test]
fn commas_of_a_parameter_type_become_semicolons_beside_a_removed_comment() {
    let base = "export const pickSource = ({ id, origin }: { id: string | null, origin: Origin | undefined }): Source => {
    if (origin === Origin.Api || origin === Origin.Hook) {
        return origin;
    }
    // Not known yet, see the tracker
    report(\"Origin not known\", {
        id,
    });
    return \"OTHER\";
};
";
    let formatted = "export const pickSource = ({
  id,
  origin,
}: {
  id: string | null;
  origin: Origin | undefined;
}): Source => {
  if (
    origin === Origin.Api ||
    origin === Origin.Hook
  ) {
    return origin;
  }
  // Not known yet, see the tracker
  report(\"Origin not known\", {
    id,
  });
  return \"OTHER\";
};
";
    let edit = base.replace("    // Not known yet, see the tracker\n", "");
    let want = formatted.replace("  // Not known yet, see the tracker\n", "");
    clean("source", "a.ts", [base, formatted, &edit], &want);
}

#[test]
fn separators_of_type_members_may_change() {
    for (name, a, b) in [
        (
            ", to ;",
            "  type T = {\n    a: string,\n    b(): number,\n  };",
            "  type T = {\n    a: string;\n    b(): number;\n  };",
        ),
        (
            "a last ;",
            "  type T = {\n    a: string;\n    b: number\n  };",
            "  type T = {\n    a: string;\n    b: number;\n  };",
        ),
        (
            "; to none",
            "  type T = {\n    a: string;\n    readonly b: number;\n    'c': U;\n  };",
            "  type T = {\n    a: string\n    readonly b: number\n    'c': U\n  };",
        ),
        (
            "one line to more",
            "  type T = { a: string; b: number };",
            "  type T = {\n    a: string\n    b: number\n  };",
        ),
        (
            "interface",
            "  interface T {\n    a: string,\n    b: number\n  }",
            "  interface T {\n    a: string;\n    b: number;\n  }",
        ),
    ] {
        formats_both(name, "a.ts", a, b);
    }
}

#[test]
fn a_leading_bar_may_come_and_go() {
    for (name, a, b) in [
        ("two", "  type T = A | B;", "  type T =\n    | A\n    | B;"),
        (
            "three",
            "  type T = A | B[] | (C & D);",
            "  type T =\n    | A\n    | B[]\n    | (C & D);",
        ),
        (
            "argument",
            "  let x: Map<string, A | B>;",
            "  let x: Map<\n    string,\n    | A\n    | B\n  >;",
        ),
    ] {
        formats_both(name, "a.ts", a, b);
    }
}

#[test]
fn parentheses_around_jsx_may_come_and_go() {
    let split = "(\n    <p>\n      <b />\n    </p>\n  )";
    for (name, line) in [
        ("return", "  return @;"),
        ("const", "  const x = @;"),
        ("assignment", "  cond.x = @;"),
        ("arrow", "  const x = () => @;"),
        ("argument", "  run((x) => @);"),
    ] {
        let bare = "<p>\n      <b />\n    </p>";
        formats_both(name, "a.tsx", &line.replace('@', bare), &line.replace('@', split));
        formats_both(name, "a.jsx", &line.replace('@', "<b />"), &line.replace('@', "(<b />)"));
    }
}

#[test]
fn the_edit_may_be_inside_the_wrapped_jsx() {
    let base = "const Item = ({ to, name }) => <a href={to} className=\"p-2\">{name}</a>;\n";
    let formatted = "const Item = ({ to, name }) => (
  <a
    href={to}
    className=\"p-2\"
  >
    {name}
  </a>
);
";
    // The new line breaks beside `{name}` are JSX text the base does not have.
    let edit = base.replace("p-2", "p-4");
    let tight = formatted.replace(">\n    {name}\n  </a>", ">{name}</a>");
    let want = tight.replace("p-2", "p-4");
    clean("class name", "a.tsx", [base, &tight, &edit], &want);
}

const OPEN: &str = "function f(id: T, o: { a: string, b: string }) {
    const step = pick(id, 10);
    if (!step) return null;

    return open(step);
}
";

const OPEN_FORMATTED: &str = "function f(
  id: T,
  o: {
    a: string;
    b: string;
  }
) {
  const step = pick(
    id,
    10
  );
  if (!step) return null;

  return open(step);
}
";

#[test]
fn an_added_statement_over_several_lines_gets_the_new_indentation() {
    let line = "    if (!step) return null;\n";
    let added = format!("{line}    if (step.done) {{\n        return close(step);\n    }}\n");
    let edit = OPEN.replace("10)", "10, true)").replace(line, &added);
    let want = "function f(
  id: T,
  o: {
    a: string;
    b: string;
  }
) {
  const step = pick(
    id,
    10, true
  );
  if (!step) return null;
  if (step.done) {
    return close(step);
  }

  return open(step);
}
";
    clean("if", "a.ts", [OPEN, OPEN_FORMATTED, &edit], want);
}

/// The base, the formatter's text and the editor's, who changes the call the
/// formatter split, so that lines cannot merge, and adds `added` after it.
fn adding(added: &str) -> [String; 3] {
    let base = body(CALL, "  last();");
    let edit = body(CALL, &format!("{added}  last();")).replace("first", "mine");
    [base, body(SPLIT, "  last();"), edit]
}

#[test]
fn added_statements_on_lines_of_their_own_merge() {
    for (name, added) in [
        ("one", "  stop();\n"),
        ("two", "  stop();\n  const x = {\n    cond,\n  };\n"),
        ("block", "  {\n    stop();\n  }\n"),
        ("blank line before", "\n  stop();\n"),
    ] {
        let [base, formatted, edit] = adding(added);
        let want = body(SPLIT, &format!("{added}  last();")).replace("first", "mine");
        clean(name, "a.ts", [&base, &formatted, &edit], &want);
    }
}

// ---------------------------------------------------------------- conflict

/// The editor adds `added`: it stays a conflict.
fn refuses_added(name: &str, added: &str) {
    let [base, formatted, edit] = adding(added);
    conflicts(name, "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn an_added_statement_with_a_template_over_several_lines_conflicts() {
    refuses_added("template", "  stop(`a\n    b`);\n");
}

#[test]
fn an_added_statement_with_a_comment_conflicts() {
    refuses_added("inside", "  if (cond) {\n    // why\n    stop();\n  }\n");
    refuses_added("before", "  // why\n  stop();\n");
}

/// Only statements may span lines, not the members of an object.
#[test]
fn an_added_member_on_a_line_of_its_own_conflicts() {
    let object = "  const x = {\n    a: 1,\n    c: 3,\n  };";
    let base = body(CALL, object);
    let edit = body(CALL, &object.replace("    c", "    b: 2,\n    c")).replace("first", "mine");
    conflicts("member", "a.ts", [&base, &body(SPLIT, object), &edit]);
}

/// The formatter's text has no blank line to put after the statement.
#[test]
fn an_added_statement_with_a_blank_line_after_it_conflicts() {
    refuses_added("blank line", "  stop();\n\n");
}

#[test]
fn a_statement_added_last_in_a_block_conflicts() {
    let base = body(CALL, "  last();");
    let edit = body(CALL, "  last();\n  stop();").replace("first", "mine");
    conflicts("last", "a.ts", [&base, &body(SPLIT, "  last();"), &edit]);
}

/// A statement added where the formatter turned an indentation of four spaces
/// into `indent`.
fn indented(indent: &str) -> [String; 3] {
    let base = "function f() {\n    send(first, second);\n    last();\n}\n";
    let formatted = format!(
        "function f() {{\n{indent}send(\n{indent}{indent}first,\n{indent}{indent}second\n{indent});\n{indent}last();\n}}\n"
    );
    let added = "    if (a) {\n      stop();\n    }\n    last();\n";
    [base.to_owned(), formatted, base.replace("    last();\n", added)]
}

#[test]
fn an_indentation_that_does_not_scale_conflicts() {
    let [base, formatted, edit] = indented("  ");
    let want = formatted.replace("  last();", "  if (a) {\n   stop();\n  }\n  last();");
    clean("4 to 2", "a.ts", [&base, &formatted, &edit], &want);
    let [base, formatted, edit] = indented("   ");
    conflicts("4 to 3", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn an_added_statement_between_tabs_and_spaces_conflicts() {
    let [base, formatted, edit] = indented("\t");
    // Lines that would scale, if a tab were a space.
    let edit = edit.replace("      stop", "        stop");
    conflicts("tabs", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn an_added_statement_before_one_on_the_same_line_conflicts() {
    let [base, formatted, edit] = adding("  stop();\n");
    let formatted = formatted.replace(";\n  last", "; last");
    conflicts("same line", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn parentheses_around_a_spread_await_conflict() {
    let (bare, wrapped) = ("  const x = [...await g()];", "  const x = [...(await g())];");
    refuses("added", "a.ts", bare, wrapped);
    refuses("removed", "a.ts", wrapped, bare);
}

#[test]
fn parentheses_around_jsx_after_and_over_several_lines_conflict() {
    refuses(
        "&&",
        "a.tsx",
        "  const x = cond && (\n    <li>a</li>\n  );",
        "  const x = cond && <li>a</li>;",
    );
}

/// No layout is clearly right for the new lines inside the joined tag.
#[test]
fn a_rewrite_inside_a_joined_jsx_tag_conflicts() {
    let base = "const Item = ({ to, name }) => {
  return (
    <a
      href={to}
      className=\"p-2\">
      {name}
    </a>
  );
};
";
    let formatted = base.replace(
        "<a\n      href={to}\n      className=\"p-2\">",
        "<a href={to} className=\"p-2\">",
    );
    let edit = base
        .replace("href={to}\n", "href={to}\n      target={name}\n")
        .replace("{name}\n    <", "<b>\n        {name}\n      </b>\n    <");
    conflicts("tag", "a.tsx", [base, &formatted, &edit]);
}

#[test]
fn parentheses_around_an_expression_conflict() {
    refuses("(a + b)", "a.ts", "  const x = a + b;", "  const x = (a + b);");
    refuses("(a + b) * c", "a.ts", "  const x = (a + b) * c;", "  const x = a + b * c;");
}

#[test]
fn parentheses_around_a_parameter_conflict() {
    refuses("(a) => a", "a.ts", "  const x = a => a;", "  const x = (a) => a;");
}

#[test]
fn parentheses_around_jsx_after_and_conflict() {
    refuses("&&", "a.tsx", "  const x = cond && <li />;", "  const x = cond && (<li />);");
}

#[test]
fn parentheses_around_jsx_in_a_ternary_conflict() {
    refuses("?:", "a.tsx", "  const x = cond ? <a /> : b;", "  const x = cond ? (<a />) : b;");
}

#[test]
fn parentheses_around_jsx_in_an_argument_conflict() {
    refuses("argument", "a.tsx", "  run(<a />);", "  run((<a />));");
}

#[test]
fn parentheses_around_jsx_with_a_member_conflict() {
    refuses("(<a />).b", "a.tsx", "  const x = (<a />).b;", "  const x = <a />.b;");
}

#[test]
fn doubled_parentheses_around_jsx_conflict() {
    refuses("((<a />))", "a.tsx", "  const x = <a />;", "  const x = ((<a />));");
}

#[test]
fn parentheses_with_a_comment_inside_conflict() {
    refuses(
        "comment",
        "a.tsx",
        "  const x = /* c */ <a />;",
        "  const x = (/* c */ <a />);",
    );
}

#[test]
fn a_semicolon_of_a_statement_conflicts() {
    refuses("added", "a.ts", "  run()", "  run();");
    refuses("removed", "a.ts", "  run();", "  run()");
}

#[test]
fn a_semicolon_of_a_class_member_conflicts() {
    refuses(
        "class",
        "a.ts",
        "  class C {\n    a = 1;\n    b = 2;\n  }",
        "  class C {\n    a = 1\n    b = 2\n  }",
    );
}

#[test]
fn a_break_after_return_conflicts() {
    refuses("bare", "a.tsx", "  return <a />;", "  return\n  <a />;");
    refuses("before (", "a.tsx", "  return <a />;", "  return\n  (<a />);");
    refuses("no (", "a.tsx", "  return (\n    <a />\n  );", "  return\n    <a />;");
}

#[test]
fn both_sides_changing_more_than_layout_conflict() {
    let from = "  type T = {\n    a: string,\n    b: number\n  };";
    let to = from.replace("string,", "string;");
    let base = body(CALL, from);
    let formatted = body(SPLIT, &to).replace("first", "mine");
    let edit = base.replace("second", "other");
    conflicts("both", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn both_sides_changing_only_punctuation_conflict() {
    touches(
        "both",
        "a.ts",
        "  type T = {\n    a: string,\n    b: number\n  };",
        "  type T = {\n    a: string;\n    b: number\n  };",
        "  type T = {\n    a: string\n    b: number\n  };",
    );
}

const MEMBERS: &str = "  type T = {\n    a: string,\n    b: number,\n  };";

#[test]
fn a_member_added_at_a_changed_separator_conflicts() {
    let edit = MEMBERS.replace("b: number,", "b: number,\n    c: U,");
    touches("added", "a.ts", MEMBERS, &MEMBERS.replace(",\n", ";\n"), &edit);
}

#[test]
fn a_member_removed_at_a_changed_separator_conflicts() {
    let edit = MEMBERS.replace("    b: number,\n", "");
    touches("removed", "a.ts", MEMBERS, &MEMBERS.replace(",\n", ";\n"), &edit);
}

#[test]
fn an_edit_that_wraps_the_jsx_conflicts() {
    let line = "  return <a />;";
    for edit in ["  return cond && <a />;", "  return <p><a /></p>;"] {
        touches("wrapped", "a.tsx", line, "  return (\n    <a />\n  );", edit);
    }
}

#[test]
fn an_edit_of_the_first_type_beside_a_new_bar_conflicts() {
    touches(
        "first",
        "a.ts",
        "  type T = A | B;",
        "  type T =\n    | A\n    | B;",
        "  type T = C | B;",
    );
}

/// `get` on the line before `foo: T` could be read as a getter.
#[test]
fn members_a_line_break_may_not_separate_conflict() {
    refuses(
        "get",
        "a.ts",
        "  type T = {\n    get;\n    foo: U;\n  };",
        "  type T = {\n    get\n    foo: U;\n  };",
    );
    refuses(
        "call",
        "a.ts",
        "  type T = {\n    a: U;\n    (): V;\n  };",
        "  type T = {\n    a: U\n    (): V;\n  };",
    );
}

/// TypeScript takes no `,` after a mapped type, but the parser does.
#[test]
fn a_comma_in_a_mapped_type_conflicts() {
    refuses(
        "mapped",
        "a.ts",
        "  type T = {\n    [K in U]: V;\n  };",
        "  type T = {\n    [K in U]: V,\n  };",
    );
}

/// Narrower than it could be: `reflowed_edit.rs` wants this conflict.
#[test]
fn a_separator_swapped_inside_a_line_conflicts() {
    refuses(
        "one line",
        "a.ts",
        "  type T = { a: string, b: string };",
        "  type T = { a: string; b: string };",
    );
}

#[test]
fn a_semicolon_in_an_object_conflicts() {
    let base = body(CALL, "  const x = {\n    a: 1,\n    b: 2\n  };");
    let formatted = body(SPLIT, "  const x = {\n    a: 1;\n    b: 2\n  };");
    let edit = base.replace("second", "other");
    conflicts("object", "a.ts", [&base, &formatted, &edit]);
}

#[test]
fn an_edit_over_several_lines_conflicts() {
    let base = body(CALL, MEMBERS);
    let formatted = body(SPLIT, &MEMBERS.replace(",\n", ";\n"));
    let edit = base.replace("second", "{\n    a: 1,\n  }");
    conflicts("lines", "a.ts", [&base, &formatted, &edit]);
}
