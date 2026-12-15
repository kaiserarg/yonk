//! A delete against an edit that only adds or drops the file's final newline
//! (bead yonk-yb2d): the delete wins. Any other edit to the deleted unit,
//! even whitespace, still conflicts.

use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
use std::path::Path;

fn run(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge_files_report never errors")
    .outcome
}

/// One file per language: `keep` stays everywhere, `last` is the unit the
/// deleting side drops, `edited` is the other side's version of `last`.
struct Lang {
    path: &'static str,
    keep: &'static str,
    last: &'static str,
}

const LANGS: &[Lang] = &[
    Lang {
        path: "a.js",
        keep: "function f() {\n  return 1;\n}\n\n",
        last: "function g() {\n  return 2;\n}",
    },
    Lang {
        path: "a.ts",
        keep: "export function f(): number {\n  return 1;\n}\n\n",
        last: "console.log('listening');",
    },
    Lang {
        path: "a.py",
        keep: "def f():\n    return 1\n\n\n",
        last: "def g():\n    return 2",
    },
    Lang {
        path: "a.go",
        keep: "package a\n\nfunc f() int {\n\treturn 1\n}\n\n",
        last: "func g() int {\n\treturn 2\n}",
    },
];

/// `(name, base's last unit, the editing side's last unit, delete wins)`.
fn cases(last: &str) -> Vec<(&'static str, String, String, bool)> {
    let crlf = last.replace('\n', "\r\n");
    vec![
        (
            "adds the final newline",
            last.into(),
            format!("{last}\n"),
            true,
        ),
        (
            "drops the final newline",
            format!("{last}\n"),
            last.into(),
            true,
        ),
        (
            "adds a CRLF final newline",
            crlf.clone(),
            format!("{crlf}\r\n"),
            true,
        ),
        (
            "drops a CRLF final newline",
            format!("{crlf}\r\n"),
            crlf,
            true,
        ),
        // Anything more than the final newline is a real edit.
        (
            "adds a trailing space and the newline",
            last.into(),
            format!("{last} \n"),
            false,
        ),
        (
            "drops the newline and adds a space",
            format!("{last}\n"),
            format!("{last} "),
            false,
        ),
        (
            "adds a trailing space",
            format!("{last}\n"),
            format!("{last} \n"),
            false,
        ),
        (
            "edits the code and adds the newline",
            last.into(),
            format!(
                "{}\n",
                last.replacen('2', "3", 1)
                    .replacen("listening", "started", 1)
            ),
            false,
        ),
        (
            "edits the code and drops the newline",
            format!("{last}\n"),
            last.replacen('2', "3", 1)
                .replacen("listening", "started", 1),
            false,
        ),
    ]
}

#[test]
fn delete_wins_only_over_a_final_newline_change() {
    for lang in LANGS {
        for (name, base_last, edited, wins) in cases(lang.last) {
            let base = format!("{}{base_last}", lang.keep);
            let edited = format!("{}{edited}", lang.keep);
            let deleted = format!("{}\n", lang.keep.trim_end());
            for (ours, theirs, side) in [
                (&edited, &deleted, "theirs deletes"),
                (&deleted, &edited, "ours deletes"),
            ] {
                let out = run(lang.path, &base, ours, theirs);
                let what = format!("{} {name}, {side}: {out:?}", lang.path);
                if wins {
                    assert_eq!(out, MergeOutcome::Clean(deleted.clone()), "{what}");
                } else {
                    assert!(out.conflicts() > 0, "false clean merge: {what}");
                }
            }
        }
    }
}

/// The editing side's other changes, elsewhere in the file, still merge in
/// (the express shape: theirs replaces the last statements with a block).
#[test]
fn delete_wins_and_the_other_sides_edits_merge() {
    let base = "var a = 1;\n\napp.use(x);\n\napp.listen(3000);\nconsole.log('up');";
    let ours = "var a = 1;\n\napp.use(y);\n\napp.listen(3000);\nconsole.log('up');\n";
    let theirs = "var a = 1;\n\napp.use(x);\n\nif (!module.parent) {\n  app.listen(3000);\n}\n";
    let want = "var a = 1;\n\napp.use(y);\n\nif (!module.parent) {\n  app.listen(3000);\n}\n";
    assert_eq!(
        run("a.js", base, ours, theirs),
        MergeOutcome::Clean(want.into())
    );
    assert_eq!(
        run("a.js", base, theirs, ours),
        MergeOutcome::Clean(want.into())
    );
}

/// An edit to the deleted unit's code with the final newline unchanged
/// still conflicts.
#[test]
fn delete_versus_a_real_edit_at_the_end_still_conflicts() {
    let base = "var a = 1;\n\nconsole.log('up');";
    let edited = "var a = 1;\n\nconsole.log('started');";
    let deleted = "var a = 1;\n";
    assert!(run("a.js", base, edited, deleted).conflicts() > 0);
    assert!(run("a.js", base, deleted, edited).conflicts() > 0);
}
