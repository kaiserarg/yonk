//! A top-level statement without a name (an assert, a one-line `if`, an export
//! list) that one side deletes and the other moves and edits never merges clean
//! with the edited copy in it: the delete would be lost.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// Merges versions that are written with ` | ` between their lines, `gap`
/// blank lines apart, both ways round.
fn each(path: &str, versions: [&str; 3], check: impl Fn(usize, MergeOutcome)) {
    for gap in [0, 1, 2] {
        let [b, o, t] = versions.map(|v| text(v, gap));
        for [ours, theirs] in [[&o, &t], [&t, &o]] {
            let opts = MergeOptions::default();
            check(
                gap,
                merge_files(Path::new(path), &b, ours, theirs, &opts).expect("merge"),
            );
        }
    }
}

fn text(version: &str, gap: usize) -> String {
    version.replace(" | ", &"\n".repeat(gap + 1)) + "\n"
}

#[test]
fn a_deleted_statement_the_other_side_moved_and_edited_conflicts() {
    for (path, old, new) in [
        ("a.py", "assert k == 1", "assert k == 2"),
        ("a.py", "assert k", "assert k, 'no k'"),
        ("a.py", "del k", "del k, j"),
        ("a.py", "raise Stop(1)", "raise Stop(2)"),
        ("a.py", "for i in k: a(i)", "for i in k: b(i)"),
        ("a.py", "while k: a()", "while k: b()"),
        ("a.js", "if (k) a();", "if (k) b();"),
        ("a.js", "if (k) a();", "if (j) a();"),
        ("a.ts", "if (k) a();", "if (k) b();"),
        ("a.cs", "if (k) A();", "if (k) B();"),
        ("a.js", "for (const i of k) a(i);", "for (const i of k) b(i);"),
        ("a.js", "throw new Stop(1);", "throw new Stop(2);"),
        ("a.js", "export { a };", "export { b };"),
        ("a.ts", "export { a };", "export { a, b };"),
        ("a.js", "export { a } from 'x';", "export { b } from 'x';"),
        ("a.js", "export { a } from 'x';", "export { a } from 'y';"),
        ("a.js", "export * from 'x';", "export * from 'y';"),
    ] {
        let end = if path == "a.py" { "" } else { ";" };
        let (go, last) = (format!("go(){end}"), format!("last(){end}"));
        for [base, edited, deleted] in [
            // Moved down, and up.
            [
                format!("{old} | {go} | {last}"),
                format!("{go} | {new} | {last}"),
                format!("{go} | {last}"),
            ],
            [
                format!("{go} | {last} | {old}"),
                format!("{go} | {new} | {last}"),
                format!("{go} | {last}"),
            ],
        ] {
            each(path, [&base, &edited, &deleted], |gap, got| {
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{path}, {gap} blank lines: {base} merged {:?}",
                    got.text()
                );
            });
        }
    }
}

#[test]
fn what_is_no_edit_of_the_deleted_statement_still_merges() {
    for (path, [base, ours, theirs], want) in [
        // Both sides delete the assert, and one adds another one.
        (
            "a.py",
            [
                "assert k == 1 | go() | last()",
                "go() | assert other | last()",
                "go() | last()",
            ],
            "go() | assert other | last()",
        ),
        // The new assert is an edit of the one that the other side kept.
        (
            "a.py",
            [
                "assert k == 1 | go() | assert k.j == 5 | last()",
                "go() | assert k.j == 6 | last()",
                "go() | assert k.j == 5 | last()",
            ],
            "go() | assert k.j == 6 | last()",
        ),
        // Both sides make the same edit and the same move.
        (
            "a.js",
            [
                "if (k) a(); | go(); | last();",
                "go(); | if (k) b(); | last(); | more();",
                "go(); | if (k) b(); | last();",
            ],
            "go(); | if (k) b(); | last(); | more();",
        ),
        // One of several export lists goes on both sides, and one adds another.
        (
            "a.js",
            [
                "export { a } from 'x'; | go(); | export { c } from 'z'; | last();",
                "go(); | export { c } from 'z'; | last(); | export { b } from 'y';",
                "go(); | export { c } from 'z'; | last();",
            ],
            "go(); | export { c } from 'z'; | last(); | export { b } from 'y';",
        ),
    ] {
        each(path, [base, ours, theirs], |gap, got| {
            let want = MergeOutcome::Clean(text(want, gap));
            assert_eq!(got, want, "{path}, {gap} blank lines: {base}");
        });
    }
}
