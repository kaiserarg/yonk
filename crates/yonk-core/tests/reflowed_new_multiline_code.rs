//! One side only ran a formatter, and the other added code that spans lines:
//! arguments of a call, or a JSX child between two elements (bead
//! yonk-cw5k9.78).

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


// --------------------------------------------------------------- arguments

/// A function that calls `go` and `send` with these arguments.
fn calls(indent: usize, go: &str, send: &str) -> String {
    format!("function f(x) {{\n\tgo({go});\n\tsend({send});\n}}\n").replace('\t', &" ".repeat(indent))
}

/// The base, the formatter's text and the editor's, for the arguments of
/// `send`. The formatter also joins the other call and turns an indentation of
/// four spaces into two, and the editor changes that call, so that no rule for
/// lines or lists merges it.
fn sending(base: &str, formatted: &str, edit: &str) -> [String; 3] {
    let split = "\n        x,\n        1\n    ";
    [
        calls(4, split, base),
        calls(2, "x, 1", formatted),
        calls(4, &split.replace('x', "!x"), edit),
    ]
}

fn sends(name: &str, args: [&str; 3], want: &str) {
    let [base, formatted, edit] = sending(args[0], args[1], args[2]);
    let want = calls(2, "!x, 1", want);
    for path in ["a.ts", "a.tsx", "a.js"] {
        // JavaScript has no types.
        if path != "a.js" || !edit.contains(" as ") {
            clean(name, path, [&base, &formatted, &edit], &want);
        }
    }
}

fn send_conflicts(name: &str, path: &str, args: [&str; 3]) {
    let [base, formatted, edit] = sending(args[0], args[1], args[2]);
    conflicts(name, path, [&base, &formatted, &edit]);
}

const TWO: &str = "\n        x,\n        2\n    ";

/// [`TWO`] with `added` after its last argument.
fn two_and(added: &str) -> String {
    format!("\n        x,\n        2{added}\n    ")
}

fn adds_arguments(name: &str, added: &str, joined: &str) {
    let want = format!("x, 2{joined}");
    sends(name, [TWO, "x, 2", &two_and(added)], &want);
}

/// `added` stays a conflict, though `control` in its place merges as `joined`.
fn refuses_arguments(name: &str, added: &str, control: &str, joined: &str) {
    adds_arguments(&format!("{name}, control"), control, joined);
    send_conflicts(name, "a.ts", [TWO, "x, 2", &two_and(added)]);
}

const ADDED: &str = ",\n        { a: 1 }";
const JOINED: &str = ", { a: 1 }";

#[test]
fn new_arguments_go_on_the_line_of_the_one_before() {
    for (name, added, joined) in [
        ("one", ADDED, JOINED),
        ("two", ",\n        { a: 1 },\n        third()", ", { a: 1 }, third()"),
        (
            "object over several lines",
            ",\n        {\n            a: 1,\n            b: [2, 3],\n        }",
            ", { a: 1, b: [2, 3] }",
        ),
        ("with a trailing comma", ",\n        { a: 1 },", JOINED),
    ] {
        adds_arguments(name, added, joined);
    }
}

#[test]
fn a_new_argument_goes_before_the_trailing_comma_of_the_formatter() {
    let formatted = "\n    x,\n    2,\n  ";
    let want = "\n    x,\n    2, { a: 1 },\n  ";
    sends("trailing comma", ["x, 2", formatted, &format!("x, 2{ADDED}")], want);
}

/// The diff says that `b: 2 }, {` is new.
#[test]
fn a_new_argument_may_start_like_the_next_one() {
    let base = "\n        x,\n        { a: 1 }\n    ";
    let edit = "\n        x,\n        { b: 2 },\n        { a: 1 }\n    ";
    sends("middle", [base, "x, { a: 1 }", edit], "x, { b: 2 }, { a: 1 }");
}

#[test]
fn several_calls_of_one_function_get_a_new_argument() {
    let text = |a: &str, b: &str, last: &str| {
        format!("function f(form) {{\n  form.set({a});\n  form.set({b});\n  form.set(\"c\", 3{last});\n}}\n")
    };
    let split = |key: &str, value: &str, last: &str| {
        format!("\n    \"{key}\",\n    {value}{last}\n  ")
    };
    let base = text(&split("a", "1", ""), &split("b", "2", ""), "");
    let formatted = text("\"a\", 1", "\"b\", 2", "");
    let new = ",\n    { dirty: true }";
    let edit = text(&split("a", "1", new), &split("b", "2", new), ", { dirty: true }");
    let one = ", { dirty: true }";
    let want = text(&format!("\"a\", 1{one}"), &format!("\"b\", 2{one}"), one);
    clean("calls", "a.ts", [&base, &formatted, &edit], &want);
}

#[test]
fn a_new_argument_with_a_comment_conflicts() {
    for (name, added) in [
        ("line comment inside", ",\n        { // why\n          a: 1 }"),
        ("block comment inside", ",\n        { /* why */ a: 1 }"),
        ("before", ",\n        // why\n        { a: 1 }"),
        ("after", ",\n        { a: 1 } // why"),
    ] {
        refuses_arguments(name, added, ADDED, JOINED);
    }
}

#[test]
fn a_new_argument_beside_a_comment_of_the_call_conflicts() {
    for old in ["x /* why */", "/* why */ x", "x, /* why */ 2"] {
        send_conflicts(old, "a.ts", [old, old, &format!("{old}{ADDED}")]);
    }
    for old in ["x", "x, 2"] {
        sends("control", [old, old, &format!("{old}{ADDED}")], &format!("{old}{JOINED}"));
    }
}

#[test]
fn a_new_argument_with_a_string_or_template_over_several_lines_conflicts() {
    let tick = [",\n        `a\n        b`", ",\n        `a b`", ", `a b`"];
    refuses_arguments("template", tick[0], tick[1], tick[2]);
    let quote = [",\n        'a\\\n        b'", ",\n        'a b'", ", 'a b'"];
    refuses_arguments("string", quote[0], quote[1], quote[2]);
}

#[test]
fn a_new_argument_with_a_function_body_conflicts() {
    for (name, added) in [
        ("arrow", ",\n        () => {\n            go();\n        }"),
        ("short arrow", ",\n        () => go()"),
        ("function", ",\n        function () {\n            go();\n        }"),
        ("generator", ",\n        function* () {\n            go();\n        }"),
        ("method", ",\n        { go() { stop(); } }"),
        ("class", ",\n        class { go = 1 }"),
        ("deep", ",\n        { on: [{ go: () => 1 }] }"),
    ] {
        refuses_arguments(name, added, ",\n        { go: 1 }", ", { go: 1 }");
    }
}

/// The line break is what separates the members of the type.
#[test]
fn a_new_argument_that_needs_its_line_break_conflicts() {
    refuses_arguments(
        "type members",
        ",\n        x as {\n            a: string\n            b: string\n        }",
        ",\n        x as {\n            a: string;\n            b: string;\n        }",
        ", x as { a: string; b: string; }",
    );
}

#[test]
fn a_replaced_argument_over_several_lines_conflicts() {
    adds_arguments("control", ADDED, JOINED);
    let edit = two_and(ADDED).replace("2,", "3,");
    send_conflicts("replaced", "a.ts", [TWO, "x, 2", &edit]);
}

/// There is no argument whose line it could go on.
#[test]
fn a_first_argument_on_a_line_of_its_own_conflicts() {
    send_conflicts("first", "a.ts", ["", "", "\n        { a: 1 }\n    "]);
}

#[test]
fn a_new_argument_beside_a_change_of_the_formatter_conflicts() {
    adds_arguments("control", ADDED, JOINED);
    let [base, formatted, edit] = sending(TWO, "x, 2", &two_and(ADDED));
    let renamed = formatted.replace("send", "post");
    conflicts("renamed", "a.ts", [&base, &renamed, &edit]);
}

#[test]
fn a_new_argument_with_jsx_over_several_lines_conflicts() {
    adds_arguments("control", ADDED, JOINED);
    for (name, added) in [
        ("element", ",\n        <p>\n            <b />\n        </p>"),
        ("tag", ",\n        <New\n            id={1}\n        />"),
    ] {
        send_conflicts(name, "a.tsx", [TWO, "x, 2", &two_and(added)]);
    }
}

/// The rule is for calls only.
#[test]
fn a_new_array_element_on_a_line_of_its_own_conflicts() {
    let list = |args: &str| format!("[{args}]");
    let (base, edit) = (list(TWO), list(&two_and(ADDED)));
    send_conflicts("array", "a.ts", [&base, "[x, 2]", &edit]);
}

// --------------------------------------------------------------------- JSX

/// A component with `lines` in a `<div>`, one level per `depth` spaces, and a
/// call that the formatter joins and the editor changes.
fn view(lines: &str, depth: usize, call: &str) -> String {
    let text = format!(
        "function View({{ cond, name }}) {{\n\t{call};\n\treturn (\n\t\t<div>\n{lines}\t\t</div>\n\t);\n}}\n"
    );
    text.replace('\t', &" ".repeat(depth))
}

const LONG: &str = "send(\n\t\tcond,\n\t\tname\n\t)";
const SHORT: &str = "send(cond, name)";

/// The base, the formatter's text, the editor's and the merge, for the lines
/// `before`, `added` and `after`.
fn child(before: &str, added: &str, after: &str) -> [String; 4] {
    let (old, new) = (format!("{before}{after}"), format!("{before}{added}{after}"));
    [
        view(&old, 4, LONG),
        view(&old, 2, SHORT),
        view(&new, 4, &LONG.replace("cond", "!cond")),
        view(&new, 2, &SHORT.replace("cond", "!cond")),
    ]
}

const A: &str = "\t\t\t<a href=\"x\">one</a>\n";
const B: &str = "\t\t\t<Last id={1} />\n";
const NEW: &str = "\t\t\t<p>\n\t\t\t\t<b>{name}</b>\n\t\t\t</p>\n";

fn adds_child(name: &str, before: &str, added: &str, after: &str) {
    let [base, formatted, edit, want] = child(before, added, after);
    for path in ["a.tsx", "a.jsx"] {
        clean(name, path, [&base, &formatted, &edit], &want);
    }
}

fn refuses_child(name: &str, before: &str, added: &str, after: &str) {
    adds_child(&format!("{name}, control"), A, NEW, B);
    let [base, formatted, edit, _] = child(before, added, after);
    for path in ["a.tsx", "a.jsx"] {
        conflicts(name, path, [&base, &formatted, &edit]);
    }
}

#[test]
fn a_new_child_between_two_elements_gets_the_new_indentation() {
    for (name, added) in [
        ("element", NEW),
        ("one line", "\t\t\t<p>{name}</p>\n"),
        ("self-closing", "\t\t\t<New\n\t\t\t\tid={2}\n\t\t\t/>\n"),
        ("like the one before", "\t\t\t<a href=\"y\">two</a>\n"),
        ("like the one after", "\t\t\t<Last id={2} />\n"),
        ("condition", "\t\t\t{cond && (\n\t\t\t\t<p>{name}</p>\n\t\t\t)}\n"),
    ] {
        adds_child(name, A, added, B);
    }
}

#[test]
fn a_new_child_with_a_comment_conflicts() {
    refuses_child("inside", A, "\t\t\t<p>\n\t\t\t\t{/* why */}\n\t\t\t\t<b />\n\t\t\t</p>\n", B);
    refuses_child("condition", A, "\t\t\t{cond && (\n\t\t\t\t// why\n\t\t\t\t<b />\n\t\t\t)}\n", B);
    refuses_child("alone", A, "\t\t\t{/* why */}\n", B);
}

#[test]
fn a_new_child_with_a_text_over_several_lines_conflicts() {
    for (name, added) in [
        ("template", "\t\t\t<p id={`a\n\t\t\t\tb`} />\n"),
        ("attribute", "\t\t\t<p id=\"a\n\t\t\t\tb\" />\n"),
        ("JSX text", "\t\t\t<p>\n\t\t\t\tone\n\t\t\t\ttwo\n\t\t\t</p>\n"),
    ] {
        refuses_child(name, A, added, B);
    }
}

#[test]
fn a_new_child_without_an_element_on_both_sides_conflicts() {
    for (name, before, after) in [
        ("after text", "\t\t\t<i />\n\t\t\ttext\n", B),
        ("before text", A, "\t\t\ttext\n\t\t\t<i />\n"),
        ("after an expression", "\t\t\t<i />\n\t\t\t{name}\n", B),
        ("before an expression", A, "\t\t\t{name}\n\t\t\t<i />\n"),
        ("after a reference", "\t\t\t<i />\n\t\t\t&nbsp;\n", B),
        ("first", "", B),
        ("last", A, ""),
    ] {
        refuses_child(name, before, NEW, after);
    }
}

#[test]
fn a_new_child_between_elements_on_one_line_conflicts() {
    let [base, _, edit, _] = child(A, NEW, B);
    let lines = "\t\t\t<a href=\"x\">one</a><Last id={1} />\n";
    conflicts("one line", "a.tsx", [&base, &view(lines, 2, SHORT), &edit]);
}

#[test]
fn a_replaced_child_over_several_lines_conflicts() {
    let old = "\t\t\t<i>{cond}</i>\n";
    let lines = |middle: &str| format!("{A}{middle}{B}");
    let base = view(&lines(old), 4, LONG);
    let formatted = view(&lines(old), 2, SHORT);
    let edit = view(&lines(NEW), 4, &LONG.replace("cond", "!cond"));
    conflicts("replaced", "a.tsx", [&base, &formatted, &edit]);
}

#[test]
fn a_new_child_beside_a_change_of_the_formatter_conflicts() {
    let [base, formatted, edit, _] = child(A, NEW, B);
    let renamed = formatted.replace("href=\"x\"", "href=\"z\"");
    conflicts("renamed", "a.tsx", [&base, &renamed, &edit]);
}
