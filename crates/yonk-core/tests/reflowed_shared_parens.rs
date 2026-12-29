//! Both sides removed the same parentheses around a branch of `? :` or the
//! right side of `&&`. One side also ran a formatter and the other edited the
//! code (bead yonk-cw5k9.82).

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

/// The base with `from`, the formatter's text with `formatted` below the split
/// call, and the editor's with `edited` below its changed call.
fn versions([from, formatted, edited]: [&str; 3]) -> [String; 3] {
    let call = CALL.replace("second", "other");
    [body(CALL, from), body(SPLIT, formatted), body(&call, edited)]
}

/// Both sides turn `from` into `to`, and it merges.
fn both(name: &str, path: &str, from: &str, to: &str) {
    let [base, formatted, edited] = versions([from, to, to]);
    let want = formatted.replace("second", "other");
    clean(name, path, [&base, &formatted, &edited], &want);
}

/// The line under the call is `from` in the base, `formatted` and `edited` in
/// the sides, and it stays a conflict.
fn refuses(name: &str, path: &str, lines: [&str; 3]) {
    let [base, formatted, edited] = versions(lines);
    conflicts(name, path, [&base, &formatted, &edited]);
}

// ------------------------------------------------------------------- clean

const AND: &str = "  const x = cond && (b);";
const AND_BARE: &str = "  const x = cond && b;";

#[test]
fn a_pair_both_sides_removed_merges() {
    for path in ["a.ts", "a.tsx", "a.js"] {
        both("&&", path, AND, AND_BARE);
        both("first", path, "  const x = cond ? (f(a)) : null;", "  const x = cond ? f(a) : null;");
        both("second", path, "  const x = cond ? null : (f(a));", "  const x = cond ? null : f(a);");
        both("both", path, "  const x = cond ? (f(a)) : (b);", "  const x = cond ? f(a) : b;");
        both("last of more", path, "  const x = a && b && (c);", "  const x = a && b && c;");
        both("object", path, "  const x = cond ? ({ a }) : b;", "  const x = cond ? { a } : b;");
    }
}

#[test]
fn a_pair_before_an_arrow_function_merges() {
    both("arrow", "a.ts", "  const x = a ? (b) : c => d;", "  const x = a ? b : c => d;");
}

#[test]
fn a_pair_around_jsx_merges() {
    let from = "  return <p>{cond && (\n    <b id=\"x\">a</b>\n  )}</p>;";
    for path in ["a.tsx", "a.jsx"] {
        both("jsx", path, from, "  return <p>{cond && <b id=\"x\">a</b>}</p>;");
    }
}

#[test]
fn a_pair_over_several_lines_merges() {
    let from = "  const x = cond ? (\n    f(a)\n  ) : (\n    b\n  );";
    both("lines", "a.ts", from, "  const x = cond ? f(a) : b;");
    both("tabs", "a.ts", &from.replace("    ", "\t\t"), "  const x = cond ? f(a) : b;");
}

#[test]
fn nested_pairs_merge() {
    let bare = "  const x = cond ? f(a && b) : c;";
    both("both", "a.ts", "  const x = cond ? (f(a && (b))) : c;", bare);
    both("inner", "a.ts", "  const x = cond ? f(a && (b)) : c;", bare);
    let kept = "  const x = cond ? (f(a && b)) : c;";
    both("outer stays", "a.ts", "  const x = cond ? (f(a && (b))) : c;", kept);
    let kept = "  const x = cond ? f(a && (b)) : c;";
    both("inner stays", "a.ts", "  const x = cond ? (f(a && (b))) : c;", kept);
}

#[test]
fn a_pair_in_a_method_merges() {
    let class = |text: String| format!("class A {{\n{}}}\n", text.replace("function f", "f"));
    let [base, formatted, edited] = versions([AND, AND_BARE, AND_BARE]).map(class);
    let want = formatted.replace("second", "other");
    clean("method", "a.ts", [&base, &formatted, &edited], &want);
}

/// One side has nothing but the dropped pair, which leaves it no edit.
#[test]
fn a_side_that_only_dropped_the_pair_gives_way() {
    let base = "  const x = cond && (\n    b\n  );\n  send(first);";
    let dropped = "  const x = cond && b;\n  send(first);";
    let edited = "  const x = cond && b;\n  send(other);";
    let texts = [base, dropped, edited].map(|line| body(CALL, line));
    clean("only dropped", "a.ts", [&texts[0], &texts[1], &texts[2]], &texts[2]);
}

/// The formatter changed code too, with a statement between the edits.
#[test]
fn a_pair_both_sides_removed_merges_beside_two_edits() {
    let text = |call: &str, line: &str, end: &str| body(call, &format!("{line}\n  keep();\n  {end}();"));
    let base = text(CALL, AND, "stop");
    let formatted = text(SPLIT, AND_BARE, "halt");
    let edited = text(&CALL.replace("second", "other"), AND_BARE, "stop");
    let want = formatted.replace("second", "other");
    clean("two edits", "a.ts", [&base, &formatted, &edited], &want);
}

// ---------------------------------------------------------------- conflict

#[test]
fn a_pair_only_one_side_removed_conflicts() {
    both("control", "a.ts", AND, AND_BARE);
    refuses("formatter", "a.ts", [AND, AND_BARE, AND]);
    let two = "  const x = cond ? (a) : (b);";
    let one = "  const x = cond ? a : (b);";
    let none = "  const x = cond ? a : b;";
    both("control", "a.ts", two, one);
    refuses("one of two, editor", "a.ts", [two, one, none]);
    refuses("one of two, formatter", "a.ts", [two, none, one]);
    refuses("another one each", "a.ts", [two, one, "  const x = cond ? (a) : b;"]);
}

/// The editor's own pair is an edit like any other, as before.
#[test]
fn a_pair_only_the_editor_removed_is_its_edit() {
    let [base, formatted, edited] = versions([AND, AND, AND_BARE]);
    let want = body(&SPLIT.replace("second", "other"), AND_BARE);
    clean("editor", "a.ts", [&base, &formatted, &edited], &want);
}

#[test]
fn parentheses_in_another_place_conflict() {
    for (from, to) in [
        ("(a?.b).c", "a?.b.c"),
        ("(a + b) * c", "a + b * c"),
        ("() => ({})", "() => {}"),
        ("a || (b)", "a || b"),
        ("a ?? (b)", "a ?? b"),
        ("(a) && b", "a && b"),
        ("(a) ? b : c", "a ? b : c"),
        ("f((b))", "f(b)"),
        ("(b)", "b"),
        ("a && ((b))", "a && (b)"),
    ] {
        let [from, to] = [from, to].map(|x| format!("  const x = {x};"));
        both("control", "a.ts", &from, &from);
        refuses(&from, "a.ts", [&from, &to, &to]);
    }
}

#[test]
fn a_pair_that_groups_conflicts() {
    for (from, to) in [
        ("a && (b || c)", "a && b || c"),
        ("a && (b && c)", "a && b && c"),
        ("a && (b ? c : d)", "a && b ? c : d"),
        ("a && (b = c)", "a && b = c"),
        ("a && (b += c)", "a && b += c"),
        ("a && (() => b)", "a && () => b"),
        ("a ? (b, c) : d", "a ? b, c : d"),
    ] {
        let [from, to] = [from, to].map(|x| format!("  const x = {x};"));
        refuses(&from, "a.ts", [&from, &to, &to]);
    }
    both("control", "a.ts", "  const x = a && (b.c);", "  const x = a && b.c;");
}

#[test]
fn a_pair_with_a_comment_conflicts() {
    for (name, from, kept) in [
        ("in it", "(/* c */ b)", "/* c */ b"),
        ("after", "(b /* c */)", "b /* c */"),
        ("deeper", "(f(/* c */ b))", "f(/* c */ b)"),
    ] {
        let line = |x: &str| format!("  const x = cond && {x};");
        let (from, kept) = (line(from), line(kept));
        let dropped = kept.replace("/* c */ ", "").replace(" /* c */", "");
        both("control", "a.ts", &from.replace("/* c */", ""), &dropped);
        refuses(name, "a.ts", [&from, &kept, &kept]);
        refuses(name, "a.ts", [&from, &dropped, &dropped]);
    }
}

#[test]
fn a_changed_expression_around_the_pair_conflicts() {
    let from = "  const x = cond ? (f(a)) : c;";
    let bare = "  const x = cond ? f(a) : c;";
    both("control", "a.ts", from, bare);
    for (name, changed) in [
        ("inside", "  const x = cond ? f(z) : c;"),
        ("condition", "  const x = zond ? f(a) : c;"),
        ("other branch", "  const x = cond ? f(a) : z;"),
    ] {
        refuses(name, "a.ts", [from, changed, bare]);
        refuses(name, "a.ts", [from, bare, changed]);
    }
}

#[test]
fn a_pair_with_a_twin_conflicts() {
    let two = |a: &str, b: &str| format!("  const x = cond && {a};\n  const y = cond && {b};");
    let other = |a: &str| format!("  const x = cond && {a};\n  const y = cond && c;");
    both("control", "a.ts", &other("(b)"), &other("b"));
    let (pairs, first, bare) = (two("(b)", "(b)"), two("b", "(b)"), two("b", "b"));
    refuses("both", "a.ts", [&pairs, &bare, &bare]);
    refuses("one", "a.ts", [&pairs, &first, &first]);
    refuses("another one each", "a.ts", [&pairs, &first, &two("(b)", "b")]);
    refuses("bare twin", "a.ts", [&two("(b)", "b"), &bare, &bare]);
    let added = format!("{AND_BARE}\n  const y = cond && b;");
    refuses("added by the editor", "a.ts", [AND, AND_BARE, &added]);
    refuses("added by the formatter", "a.ts", [AND, &added, AND_BARE]);
}
