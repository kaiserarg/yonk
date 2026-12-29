//! One side converts a file's line endings and the other edits lines: the
//! edits merge, in the converted side's ending. Every case runs in both side
//! orders. The first test's versions are the fixture `line-endings-one-side`
//! of the benchmark run `20261224T133608Z-agent-prs-all`.

use std::path::Path;
use yonk_core::{merge::merge_files, MergeOptions, MergeOutcome};

const BASE: &str = "\
import * as vscode from 'vscode';
import { DEFAULT_MERGE_METHOD, PR_SETTINGS_NAMESPACE } from '../common/settingKeys';
import { MergeArguments, PullRequest } from './views';

export class Panel {
\tprivate _item: PullRequest;

\tprivate method(): string {
\t\treturn vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DEFAULT_MERGE_METHOD);
\t}

\tprivate async merge(args: MergeArguments): Promise<void> {
\t\tawait this._item.merge(args.title);
\t}

\tprivate async checkout(): Promise<void> {
\t\tawait this._item.checkout();
\t}
}
";

const EDITOR: &str = "\
import * as vscode from 'vscode';
import { DEFAULT_MERGE_METHOD, DELETE_BRANCH_AFTER_MERGE, PR_SETTINGS_NAMESPACE } from '../common/settingKeys';
import { MergeArguments, PullRequest } from './views';

export class Panel {
\tprivate _item: PullRequest;

\tprivate method(): string {
\t\treturn vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DEFAULT_MERGE_METHOD);
\t}

\tprivate async merge(args: MergeArguments): Promise<void> {
\t\tawait this._item.merge(args.title);
\t\tif (vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DELETE_BRANCH_AFTER_MERGE)) {
\t\t\tawait this._item.deleteBranch();
\t\t}
\t}

\tprivate async checkout(): Promise<void> {
\t\tawait this._item.checkout();
\t}
}
";

const CONVERTER: &str = "\
import * as vscode from 'vscode';
import { DEFAULT_MERGE_METHOD, POST_DONE, PR_SETTINGS_NAMESPACE } from '../common/settingKeys';
import { MergeArguments, PullRequest } from './views';

export class Panel {
\tprivate _item: PullRequest;

\tprivate method(): string {
\t\treturn vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DEFAULT_MERGE_METHOD);
\t}

\tprivate async merge(args: MergeArguments): Promise<void> {
\t\tawait this._item.merge(args.title);
\t}

\tprivate async checkout(): Promise<void> {
\t\tawait this._item.checkout(vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(POST_DONE));
\t}
}
";

const EXPECTED: &str = "\
import * as vscode from 'vscode';
import { DEFAULT_MERGE_METHOD, DELETE_BRANCH_AFTER_MERGE, POST_DONE, PR_SETTINGS_NAMESPACE } from '../common/settingKeys';
import { MergeArguments, PullRequest } from './views';

export class Panel {
\tprivate _item: PullRequest;

\tprivate method(): string {
\t\treturn vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DEFAULT_MERGE_METHOD);
\t}

\tprivate async merge(args: MergeArguments): Promise<void> {
\t\tawait this._item.merge(args.title);
\t\tif (vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DELETE_BRANCH_AFTER_MERGE)) {
\t\t\tawait this._item.deleteBranch();
\t\t}
\t}

\tprivate async checkout(): Promise<void> {
\t\tawait this._item.checkout(vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(POST_DONE));
\t}
}
";

fn crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("a merge always answers")
}

/// `want` in both side orders, byte for byte.
#[track_caller]
fn clean(name: &str, path: &str, base: &str, editor: &str, converter: &str, want: &str) {
    for (ours, theirs) in [(editor, converter), (converter, editor)] {
        let got = merge(path, base, ours, theirs);
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()), "{name}");
    }
}

/// [`clean`] for LF versions, with the converter going to CRLF and then to LF.
#[track_caller]
fn clean_both_ways(name: &str, path: &str, base: &str, editor: &str, converter: &str, want: &str) {
    let to_crlf = (crlf(converter), crlf(want));
    clean(name, path, base, editor, &to_crlf.0, &to_crlf.1);
    clean(name, path, &crlf(base), &crlf(editor), converter, want);
}

#[track_caller]
fn conflict(name: &str, base: &str, editor: &str, converter: &str) {
    for (ours, theirs) in [(editor, converter), (converter, editor)] {
        let got = merge("f.ts", base, ours, theirs);
        assert!(got.conflicts() > 0, "{name}: {got:?}");
    }
}

#[test]
fn the_fixture_merges_in_the_converted_ending() {
    clean_both_ways("fixture", "f.ts", BASE, EDITOR, CONVERTER, EXPECTED);
}

/// A function whose first and last values are `A` and `B`: a conversion
/// changes every line of it, so edits to both conflict without this rule.
const LANGS: [(&str, &str); 5] = [
    (
        "f.ts",
        "function f() {\n  one(A);\n  two();\n  three();\n  four(B);\n}\n\nfunction g() {}\n",
    ),
    (
        "f.py",
        "def f():\n    one(A)\n    two()\n    three()\n    four(B)\n\n\ndef g():\n    pass\n",
    ),
    (
        "f.go",
        "package p\n\nfunc f() {\n\tone(A)\n\ttwo()\n\tthree()\n\tfour(B)\n}\n\nfunc g() {}\n",
    ),
    (
        "f.rs",
        "fn f() {\n    one(A);\n    two();\n    three();\n    four(B);\n}\n\nfn g() {}\n",
    ),
    (
        "F.java",
        "class F {\n    void f() {\n        one(A);\n        two();\n        three();\n        four(B);\n    }\n\n    void g() {}\n}\n",
    ),
];

fn fill(template: &str, a: &str, b: &str) -> String {
    template.replace('A', a).replace('B', b)
}

/// The TypeScript function of [`LANGS`].
fn ts(a: &str, b: &str) -> String {
    fill(LANGS[0].1, a, b)
}

#[test]
fn edits_merge_in_every_language_and_direction() {
    for (path, template) in LANGS {
        let versions = [("1", "2"), ("5", "2"), ("1", "6"), ("5", "6")];
        let [b, e, c, w] = versions.map(|(x, y)| fill(template, x, y));
        clean_both_ways(path, path, &b, &e, &c, &w);
        // Nor does it need a final newline.
        let [b, e, c, w] = [b, e, c, w].map(|v| v.trim_end().to_owned());
        clean_both_ways(path, path, &b, &e, &c, &w);
    }
}

/// A string over several lines: its text changes with the endings, so even a
/// side that only converts conflicts without this rule.
#[test]
fn lines_inside_a_string_are_converted_too() {
    let v = |a: &str, b: &str| {
        format!("function a() {{\n  return `one\n  {a}\n`;\n}}\n\nfunction b() {{\n  return {b};\n}}\n")
    };
    let (base, editor) = (v("two", "2"), v("three", "2"));
    for (name, converter, want) in [
        ("only converts", base.clone(), editor.clone()),
        ("edits too", v("two", "6"), v("three", "6")),
    ] {
        clean_both_ways(name, "f.ts", &base, &editor, &converter, &want);
    }
}

#[test]
fn both_sides_converting_stays_a_conflict() {
    let base = ts("1", "2");
    for (name, editor, converter) in [
        ("one line", ts("5", "2"), ts("6", "2")),
        ("two lines", ts("5", "2"), ts("1", "6")),
    ] {
        conflict(name, &base, &crlf(&editor), &crlf(&converter));
        conflict(name, &crlf(&base), &editor, &converter);
    }
}

#[test]
fn rival_edits_stay_a_conflict() {
    let base = ts("1", "2");
    conflict("one line", &base, &ts("5", "2"), &crlf(&ts("6", "2")));
    conflict("to LF", &crlf(&base), &crlf(&ts("5", "2")), &ts("6", "2"));
    // The editor deletes the function the converter edits.
    conflict(
        "deleted",
        &base,
        "function g() {}\n",
        &crlf(&ts("6", "2")),
    );
    // The converter drops the import the editor adds a use of.
    let import = "import { x } from './x';\n\n";
    conflict(
        "import",
        &format!("{import}{}", ts("x(1)", "2")),
        &format!("{import}{}", ts("x(1)", "x(2)")),
        &crlf(&ts("1", "2")),
    );
}

#[test]
fn mixed_endings_and_lone_returns_stay_a_conflict() {
    let (base, editor, converter) = (ts("1", "2"), ts("5", "2"), crlf(&ts("1", "6")));
    // One line has the other ending. Not one between the two edits: that
    // would keep them apart, and they merge without this rule.
    let one_lf = |text: &str| text.replacen("g() {}\r\n", "g() {}\n", 1);
    let one_crlf = |text: &str| text.replacen("g() {}\n", "g() {}\r\n", 1);
    conflict("converter mixed", &base, &editor, &one_lf(&converter));
    conflict("editor mixed", &base, &one_crlf(&editor), &converter);
    conflict("base mixed", &one_crlf(&base), &editor, &converter);

    // A lone `\r` inside a comment of the function, or as the last byte.
    let note = |text: &str, cr: bool| {
        let gap = if cr { "\r" } else { " " };
        text.replacen("two();", &format!("two(); /* a{gap}b */"), 1)
    };
    for at in 0..3 {
        conflict(
            &format!("lone return in version {at}"),
            &note(&base, at == 0),
            &note(&editor, at == 1),
            &note(&converter, at == 2),
        );
    }
    let ends = format!("{editor}\r");
    conflict("ends in a return", &base, &ends, &converter);
}

#[test]
fn a_version_without_line_endings_stays_a_conflict() {
    conflict("one line", "f(1);\n", "f(2);", "f(1);\r\ng();\r\n");
}
