//! Both sides made the same edit and each may have done a little more (bead
//! yonk-cw5k9.27): the shared edit counts once, and what is left merges if it
//! touches different tokens. New quotes in TypeScript and JavaScript, and the
//! names of a first `module.exports = { }`.

use std::path::Path;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders and with both diffs, after checking that the line
/// merge conflicts. `want` is the clean result, `None` a conflict.
fn both(why: &str, path: &str, [base, x, y]: [&str; 3], want: Option<&str>) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        let mut opts = MergeOptions::default();
        opts.line.diff_algorithm = diff;
        for (order, ours, theirs) in [("as is", x, y), ("swapped", y, x)] {
            let lines =
                merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts.line);
            assert!(!lines.is_clean(), "{why}: the line merge is enough");
            let got = merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge");
            let got = match &got {
                MergeOutcome::Clean(text) => Some(text.as_str()),
                MergeOutcome::Conflict { .. } => None,
            };
            assert_eq!(got, want, "{why} ({order}, {diff:?})");
        }
    }
}

/// `text` with each `from` (which it must hold once) replaced by its `to`.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text.replace(from, to)
    })
}

const CONFIG: &str = r#"import { build } from "./build";

const site = {
  title: "Garden",
  redirects: [
    {
      to: "/plants/overview",
      from: ["/trees"],
    },
  ],
};

export function start(port: number) {
  build("garden", port, "fast");
  return port;
}

export default site;
"#;

#[test]
fn new_quotes_count_once() {
    let single = CONFIG.replace('"', "'");
    let cases = [
        (
            "one side also changed a value",
            single.clone(),
            edit(&single, &[("'/plants/overview'", "'/plants'")]),
            edit(&single, &[("'/plants/overview'", "'/plants'")]),
        ),
        (
            "different arguments of one call",
            edit(&single, &[("'garden', port", "'park', port")]),
            edit(&single, &[("'fast'", "'slow'")]),
            edit(&single, &[("'garden', port, 'fast'", "'park', port, 'slow'")]),
        ),
        (
            "different lines of one block",
            edit(&single, &[("'Garden'", "'Park'")]),
            edit(&single, &[("'/trees'", "'/shrubs'")]),
            edit(&single, &[("'Garden'", "'Park'"), ("'/trees'", "'/shrubs'")]),
        ),
        (
            "and a change elsewhere",
            edit(&single, &[("return port;", "return port + 1;")]),
            edit(&single, &[("'Garden'", "'Park'")]),
            edit(
                &single,
                &[("return port;", "return port + 1;"), ("'Garden'", "'Park'")],
            ),
        ),
    ];
    for (why, x, y, want) in &cases {
        both(why, "site.ts", [CONFIG, x, y], Some(want));
        // The other way round: from single to double quotes.
        let [b, x, y, want] = [CONFIG, x, y, want].map(|t| {
            t.chars()
                .map(|c| match c {
                    '"' => '\'',
                    '\'' => '"',
                    c => c,
                })
                .collect::<String>()
        });
        both(why, "site.ts", [&b, &x, &y], Some(&want));
    }
    // Windows line endings, no final newline.
    let crlf = |t: &str| t.trim_end().replace('\n', "\r\n");
    let (_, x, y, want) = &cases[0];
    let [b, x, y, want] = [CONFIG, x, y, want].map(crlf);
    both("CRLF", "site.ts", [&b, &x, &y], Some(&want));
}

/// One line of a function body, as base and each side have it.
fn line_stays(why: &str, path: &str, lines: [&str; 3]) {
    let texts = lines.map(|l| {
        format!("export function run(a, b) {{\n  first(a);\n  {l}\n  last(b);\n  return a;\n}}\n")
    });
    both(why, path, texts.each_ref().map(String::as_str), None);
}

#[test]
fn both_changed_the_same_string() {
    line_stays("two values", "a.ts", [r#"f("a");"#, "f('b');", "f('c');"]);
}

#[test]
fn edits_in_one_expression() {
    line_stays(
        "one expression",
        "a.ts",
        [r#"f("a" + "b");"#, "f('x' + 'b');", "f('a' + 'y');"],
    );
}

#[test]
fn only_one_side_has_new_quotes() {
    line_stays(
        "other quotes on each side",
        "a.ts",
        [r#"f("a", "b");"#, "f('a', 'b');", r#"f("a", "c");"#],
    );
    line_stays(
        "both styles on one side",
        "a.ts",
        [r#"f("a", "b");"#, "f('a', 'b');", r#"f('a', "c");"#],
    );
    line_stays(
        "deleted on the other side",
        "a.ts",
        [r#"f("a");"#, "f('a');", "f();"],
    );
}

#[test]
fn escapes_and_quotes_inside() {
    line_stays(
        "a quote inside",
        "a.ts",
        [r#"f("it's");"#, r"f('it\'s');", r"f('it\'s', 1);"],
    );
    line_stays(
        "an escape",
        "a.ts",
        [r#"f("a\n");"#, r"f('a\n');", r"f('a\n', 1);"],
    );
}

#[test]
fn jsx_text_and_attributes() {
    line_stays(
        "text",
        "a.tsx",
        [r#"f(<p>"a"</p>);"#, "f(<p>'a'</p>);", "f(<p>'a'</p>, 1);"],
    );
    line_stays(
        "an attribute",
        "a.tsx",
        [r#"f(<p id="a" />);"#, "f(<p id='a' />);", "f(<p id='b' />);"],
    );
}

#[test]
fn python_and_go_strings() {
    let py = |l: &str| format!("def run(a):\n    first(a)\n    {l}\n    return a\n");
    let [b, x, y] = [r#"f("a", 1)"#, "f('a', 1)", "f('b', 1)"].map(py);
    both("Python", "a.py", [&b, &x, &y], None);
    let go = |l: &str| format!("package a\n\nfunc run() {{\n\tfirst()\n\t{l}\n\tlast()\n}}\n");
    let [b, x, y] = [r#"f("a", 1)"#, "f(`a`, 1)", "f(`b`, 1)"].map(go);
    both("Go", "a.go", [&b, &x, &y], None);
}

/// The quotes alone would merge; the other conflict has to stay.
#[test]
fn another_conflict_in_the_file() {
    let single = CONFIG.replace('"', "'");
    let x = edit(&single, &[("return port;", "return port + 1;")]);
    let y = edit(
        &single,
        &[
            ("return port;", "return port + 2;"),
            ("'Garden'", "'Park'"),
        ],
    );
    both("two results", "site.ts", [CONFIG, &x, &y], None);
    // Deleted on one side, changed on the other.
    let body = "export function start(port: number) {\n  build('garden', port, 'fast');\n  return port;\n}\n\n";
    let x = edit(&single, &[(body, "")]);
    both("a deleted function", "site.ts", [CONFIG, &x, &y], None);
}

const SCRIPT: &str = "function clean(text) {
  return text.trim();
}

function count(text) {
  return text.length;
}

function report(text) {
  return `${clean(text)}: ${count(text)}`;
}

function main() {
  console.log(report('a'));
}

main();
";

/// SCRIPT, started only as a script, with `list` as its exports.
fn exports(list: &str) -> String {
    let start = "// Tests load the helpers.\nif (require.main === module) {\n  main();\n}\n\n";
    edit(
        SCRIPT,
        &[("\nmain();\n", &format!("\n{start}module.exports = {list}\n"))],
    )
}

#[test]
fn exported_names_are_a_set() {
    let lines = "{\n  clean,\n  count,\n  report,\n}";
    for (why, x, y, want) in [
        (
            "one line",
            "{ clean, count }",
            "{ count, report }",
            "{ clean, count, report }",
        ),
        (
            "with a semicolon",
            "{ clean };",
            "{ report };",
            "{ clean, report };",
        ),
        (
            "one name per line",
            "{\n  clean,\n  count,\n}",
            "{\n  count,\n  report,\n}",
            lines,
        ),
        ("a layout each", "{ clean, count }", "{\n  count,\n  report,\n}", lines),
    ] {
        let [x, y, want] = [x, y, want].map(exports);
        both(why, "tool.js", [SCRIPT, &x, &y], Some(&want));
        let [b, x, y, want] =
            [SCRIPT, &x, &y, &want].map(|t| t.trim_end().replace('\n', "\r\n"));
        both(why, "tool.js", [&b, &x, &y], Some(&want));
    }
    // With a change to a helper on one side and a new one on the other.
    let helper = "const WIDTH = 80;\n\nfunction shout(text) {\n  return text.toUpperCase();\n}\n\n";
    let x = edit(&exports("{ clean }"), &[("text.trim()", "text.trimEnd()")]);
    let add = ("function main()", &*format!("{helper}function main()"));
    let y = edit(&exports("{ WIDTH, report, shout }"), &[add]);
    let want = edit(
        &exports("{ WIDTH, clean, report, shout }"),
        &[("text.trim()", "text.trimEnd()"), add],
    );
    both("other changes", "tool.js", [SCRIPT, &x, &y], Some(&want));
}

fn exports_stay(cases: &[(&str, &str, &str)]) {
    for (why, x, y) in cases {
        both(why, "tool.js", [SCRIPT, &exports(x), &exports(y)], None);
    }
}

/// The shorter list may have had the name removed.
#[test]
fn exports_that_hold_the_other_list() {
    exports_stay(&[("a subset", "{ clean }", "{ clean, count }")]);
}

#[test]
fn exports_of_more_than_names() {
    exports_stay(&[
        ("a value", "{ clean: report }", "{ clean, count }"),
        ("a spread", "{ clean, ...count }", "{ clean, report }"),
        (
            "a comment",
            "{\n  clean,\n  // slow\n  count,\n}",
            "{\n  clean,\n  report,\n}",
        ),
        ("a call", "wrap({ clean })", "wrap({ count })"),
    ]);
}

#[test]
fn exports_in_another_order_or_style() {
    exports_stay(&[
        ("not sorted", "{ count, clean }", "{ report }"),
        ("repeated", "{ clean, clean }", "{ report }"),
        ("one semicolon", "{ clean };", "{ report }"),
        ("another indentation", "{\n  clean,\n}", "{\n    report,\n}"),
    ]);
}

#[test]
fn other_code_beside_the_exports() {
    let x = exports("{ clean }");
    let y = edit(&exports("{ report }"), &[("  main();\n}", "  main(1);\n}")]);
    both("another call", "tool.js", [SCRIPT, &x, &y], None);
}

/// A name that is gone from base's list was removed.
#[test]
fn exports_that_base_has() {
    let [b, x, y] = ["{ clean, main }", "{ clean, count }", "{ main, report }"].map(exports);
    both("in base", "tool.js", [&b, &x, &y], None);
}

const OTHER: &str = "function other() {\n  return 1;\n}\n\n";

/// SCRIPT with other exports in base, at its end or `before` the helpers, that
/// each side replaced with a `module.exports`.
fn exports_replaced(why: &str, path: &str, [before, end]: [&str; 2], lists: [&str; 2]) {
    let script = format!("{OTHER}{SCRIPT}");
    let base = format!("{before}{}", edit(&script, &[("main();\n", end)]));
    let [x, y] =
        lists.map(|l| edit(&script, &[("main();\n", &format!("module.exports = {l};\n"))]));
    both(why, path, [&base, &x, &y], None);
}

/// One side removed `count`, or each side a different name.
fn a_dropped_name_stays(path: &str, form: &str) {
    for (why, lists) in [
        ("one side", ["{ clean, report }", "{ clean, count, other }"]),
        ("each side", ["{ clean, report }", "{ count, other }"]),
    ] {
        exports_replaced(&format!("{form} {why}"), path, ["", form], lists);
        exports_replaced(
            &format!("{form} {why}, far from the list"),
            path,
            [&format!("{form}\n"), "main();\n"],
            lists,
        );
    }
}

#[test]
fn a_name_dropped_from_exports_properties() {
    a_dropped_name_stays("tool.js", "exports.clean = clean;\nexports.count = count;\n");
    a_dropped_name_stays("tool.js", "this.clean = clean;\nthis.count = count;\n");
    a_dropped_name_stays("tool.js", "module['exports'] = { clean, count };\n");
}

#[test]
fn a_name_dropped_from_an_export_clause() {
    a_dropped_name_stays("tool.js", "export { clean, count };\n");
    a_dropped_name_stays("tool.ts", "export { clean, count };\n");
}

#[test]
fn a_name_dropped_from_a_default_export() {
    a_dropped_name_stays("tool.js", "export default { clean, count };\n");
}

#[test]
fn a_name_dropped_from_spaced_module_exports() {
    a_dropped_name_stays("tool.js", "module . exports = { clean, count };\n");
}

#[test]
fn a_name_dropped_from_object_assign() {
    a_dropped_name_stays("tool.js", "Object.assign(exports, { clean, count });\n");
}

#[test]
fn a_name_dropped_from_another_name_of_module() {
    a_dropped_name_stays(
        "tool.js",
        "const m = module || {};\nm.clean = clean;\nm.count = count;\n",
    );
}

#[test]
fn a_name_dropped_from_another_object() {
    a_dropped_name_stays("tool.js", "window.tool = { clean, count };\n");
}

#[test]
fn a_name_dropped_from_exported_functions() {
    let base = edit(
        SCRIPT,
        &[
            ("function clean(", &*format!("{OTHER}export function clean(")),
            ("function count(", "export function count("),
        ],
    );
    for lists in [
        ["{ clean, report }", "{ clean, count, other }"],
        ["{ clean, report }", "{ count, other }"],
    ] {
        let other = ("function clean(", &*format!("{OTHER}function clean("));
        let [x, y] = lists.map(|l| edit(&exports(l), &[other]));
        both("export function", "tool.js", [&base, &x, &y], None);
    }
}

/// `exports` as the name of a block's own variable exports nothing.
#[test]
fn a_local_variable_named_exports() {
    let body = ("return text.length;", "const exports = [text];\n  return exports.length;");
    let [b, x, y, want] = [
        SCRIPT.to_owned(),
        exports("{ clean }"),
        exports("{ report }"),
        exports("{ clean, report }"),
    ]
    .map(|t| edit(&t, &[body]));
    both("local", "tool.js", [&b, &x, &y], Some(&want));
    // Used outside that block, it is the module's.
    let other = ("return text.trim();", "exports.last = text;\n  return text.trim();");
    let [b, x, y] = [&b, &x, &y].map(|t| edit(t, &[other]));
    both("the module's", "tool.js", [&b, &x, &y], None);
}

#[test]
fn an_exported_function_the_other_side_deleted_or_renamed() {
    let helper = "function clean(text) {\n  return text.trim();\n}\n\n";
    let x = exports("{ clean, report }");
    let uses = ("${clean(text)}", "${text}");
    let y = edit(&exports("{ count, report }"), &[(helper, ""), uses]);
    both("deleted", "tool.js", [SCRIPT, &x, &y], None);
    let y = edit(
        &exports("{ count, report }"),
        &[("function clean(", "function tidy("), ("${clean(", "${tidy(")],
    );
    both("renamed", "tool.js", [SCRIPT, &x, &y], None);
}

/// Without a base for it, the shorter side may have removed what only the
/// longer one has.
#[test]
fn new_code_that_is_longer_on_one_side() {
    let base = "export const NAME = 'garden';\n";
    let list = |more: &str| format!("{base}\nexport const KINDS = ['tree', 'shrub'{more}];\n");
    both(
        "one more value",
        "kinds.ts",
        [base, &list(""), &list(", 'moss'")],
        None,
    );
    let check = |more: &str| {
        format!("{base}\nexport function ready(a: Plot) {{\n  return (\n    a.open &&\n{more}    a.dry\n  );\n}}\n")
    };
    both(
        "one more line in a condition",
        "ready.ts",
        [base, &check(""), &check("    a.warm &&\n")],
        None,
    );
}

/// Merging the words of a comment is not done for `.env` files.
#[test]
fn an_env_comment() {
    let text = |l: &str| format!("# The key\n# {l}\nSECRET=\n");
    let [b, x, y] = [
        "Run `make-key 32` to make one",
        "Run `make-key 24` to make one",
        "Run `make-key 24` to make a long key",
    ]
    .map(text);
    both("a comment", ".env.example", [&b, &x, &y], None);
}
