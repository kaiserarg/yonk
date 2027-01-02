//! The file header (code or comments before the first entity) is a merge
//! unit of its own (beads yonk-x05, yonk-bkg): deleting, adding or editing
//! the first entity never drags the header along, and header edits still
//! merge or conflict like any other unit.

use std::path::Path;
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (MergeOutcome, MergeStrategy) {
    let r = merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors");
    (r.outcome, r.strategy)
}

fn clean(path: &str, base: &str, ours: &str, theirs: &str) -> String {
    match merge(path, base, ours, theirs) {
        (MergeOutcome::Clean(text), MergeStrategy::Entity) => text,
        other => panic!("expected a clean entity merge, got {other:?}"),
    }
}

fn conflicts(path: &str, base: &str, ours: &str, theirs: &str) {
    let (outcome, _) = merge(path, base, ours, theirs);
    assert!(
        matches!(outcome, MergeOutcome::Conflict { .. }),
        "expected a conflict, got {outcome:?}"
    );
}

const GO: &str = "package gen\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n";
const TS: &str = "// header\n\nfunction a() {\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
const PY: &str = "\"\"\"Module.\"\"\"\n\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n";

#[test]
fn deleting_the_first_two_entities_on_either_side_merges_clean() {
    let cases = [
        (
            "x.go",
            GO,
            "package gen\n\nfunc a() int {\n\treturn 1\n}\n",
            "package gen\n\nfunc b() int {\n\treturn 2\n}\n",
            "package gen\n",
        ),
        (
            "x.ts",
            TS,
            "// header\n\nfunction a() {\n  return 1;\n}\n",
            "// header\n\nfunction b() {\n  return 2;\n}\n",
            "// header\n",
        ),
        (
            "x.py",
            PY,
            "\"\"\"Module.\"\"\"\n\n\ndef a():\n    return 1\n",
            "\"\"\"Module.\"\"\"\n\n\ndef b():\n    return 2\n",
            "\"\"\"Module.\"\"\"\n",
        ),
    ];
    for (path, base, ours, theirs, header) in cases {
        let out = clean(path, base, ours, theirs);
        assert!(out.starts_with(header), "{path}: {out:?}");
        assert!(
            !out.contains("return 1") && !out.contains("return 2"),
            "{path}: {out:?}"
        );
    }
}

#[test]
fn deleting_the_first_entity_while_the_other_side_changes_the_next_merges_clean() {
    let ours = "package gen\n\nfunc b() int {\n\treturn 2\n}\n";
    let theirs = "package gen\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 20\n}\n";
    let out = clean("x.go", GO, ours, theirs);
    assert_eq!(out, "package gen\n\nfunc b() int {\n\treturn 20\n}\n");
}

#[test]
fn deleting_the_first_entity_while_the_other_side_changes_it_conflicts() {
    let ours = "package gen\n\nfunc b() int {\n\treturn 2\n}\n";
    let theirs = "package gen\n\nfunc a() int {\n\treturn 10\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    conflicts("x.go", GO, ours, theirs);
}

#[test]
fn header_edit_and_first_entity_deletion_merge_clean() {
    let ours =
        "// header, edited\n\nfunction a() {\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
    let theirs = "// header\n\nfunction b() {\n  return 2;\n}\n";
    let out = clean("x.ts", TS, ours, theirs);
    assert_eq!(out, "// header, edited\n\nfunction b() {\n  return 2;\n}\n");
}

#[test]
fn different_edits_to_the_same_header_line_conflict() {
    let ours = TS.replacen("// header", "// ours", 1);
    let theirs = TS
        .replacen("// header", "// theirs", 1)
        .replacen("return 2", "return 3", 1);
    conflicts("x.ts", TS, &ours, &theirs);
}

#[test]
fn additions_before_the_first_entity_on_both_sides_keep_one_header() {
    let ours = "package gen\n\nfunc o() int {\n\treturn 7\n}\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    let theirs = "package gen\n\nfunc t() int {\n\treturn 8\n}\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n";
    let out = clean("x.go", GO, ours, theirs);
    assert_eq!(out.matches("package gen").count(), 1, "{out}");
    assert!(out.starts_with("package gen\n"), "{out}");
    assert!(
        out.contains("return 7") && out.contains("return 8"),
        "{out}"
    );
}

/// An opening comment of 22 numbered lines, and a little code below it.
/// Each of `edits` adds its word to the end of its line.
fn opening(path: &str, edits: &[(usize, &str)]) -> String {
    let (mark, code) = match path.rsplit_once('.').unwrap().1 {
        "py" => ("#", "import os\n\ndef f():\n    return os\n"),
        "go" => ("//", "package p\n\nfunc f() int {\n\treturn 1\n}\n"),
        "rs" => ("//", "use std::fs;\n\nfn f() -> u32 {\n    1\n}\n"),
        "java" => (
            "//",
            "import java.util.List;\n\nclass A {\n    int f() {\n        return 1;\n    }\n}\n",
        ),
        _ => (
            "//",
            "import x from \"x\";\n\nexport function f() {\n  return x;\n}\n",
        ),
    };
    let lines: Vec<String> = (0..22).map(|i| format!("{mark} words number {i}")).collect();
    reworded(&format!("{}\n\n{code}", lines.join("\n")), edits)
}

fn reworded(text: &str, edits: &[(usize, &str)]) -> String {
    let lines = text.split('\n').enumerate().map(|(i, line)| {
        let word = edits.iter().find(|(row, _)| *row == i);
        word.map_or(line.to_owned(), |(_, word)| format!("{line} {word}"))
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Both side orders give `expected`.
fn merges_to(path: &str, base: &str, ours: &str, theirs: &str, expected: &str) {
    for (a, b) in [(ours, theirs), (theirs, ours)] {
        let (outcome, _) = merge(path, base, a, b);
        assert_eq!(outcome, MergeOutcome::Clean(expected.to_owned()), "{path}");
    }
}

fn conflicts_both_ways(path: &str, base: &str, ours: &str, theirs: &str) {
    conflicts(path, base, ours, theirs);
    conflicts(path, base, theirs, ours);
}

const PATHS: [&str; 6] = ["a.py", "a.ts", "a.tsx", "a.go", "a.rs", "A.java"];

#[test]
fn two_sides_that_reword_different_lines_of_the_opening_comment_merge_clean() {
    for path in PATHS {
        let base = opening(path, &[]);
        for gap in [3, 8, 20] {
            merges_to(
                path,
                &base,
                &opening(path, &[(0, "more")]),
                &opening(path, &[(gap, "extra")]),
                &opening(path, &[(0, "more"), (gap, "extra")]),
            );
        }
        // Two edits on each side, taking turns.
        merges_to(
            path,
            &base,
            &opening(path, &[(1, "a"), (11, "b")]),
            &opening(path, &[(6, "c"), (18, "d")]),
            &opening(path, &[(1, "a"), (6, "c"), (11, "b"), (18, "d")]),
        );
    }
}

const BLOCK: &str = "/**\n * The reader.\n *\n * It reads files.\n * One at a time.\n *\n * Errors are returned.\n */\n\nimport x from \"x\";\n\nexport function f() {\n  return x;\n}\n";
const LICENCE: &str = "// Copyright 2025 The Authors.\n// All rights reserved.\n//\n// Use of this source code is governed by a licence\n// that can be found in the LICENSE file.\n//\n// Package p does things.\n\npackage p\n\nfunc f() int {\n\treturn 1\n}\n";

#[test]
fn block_comments_and_licence_headers_merge_clean_too() {
    for (path, base) in [("a.ts", BLOCK), ("a.go", LICENCE)] {
        merges_to(
            path,
            base,
            &reworded(base, &[(1, "really")]),
            &reworded(base, &[(6, "always")]),
            &reworded(base, &[(1, "really"), (6, "always")]),
        );
    }
}

#[test]
fn the_opening_comment_still_conflicts_where_git_or_doubt_says_so() {
    for path in PATHS {
        let base = opening(path, &[]);
        let ours = opening(path, &[(5, "more")]);
        // The same line, and the one next to it.
        for row in [5, 6, 4] {
            conflicts_both_ways(path, &base, &ours, &opening(path, &[(row, "extra")]));
        }
        // One side deletes the comment that the other edits.
        let deleted = base.split_once("\n\n").unwrap().1;
        conflicts_both_ways(path, &base, &ours, deleted);
    }
    // One side moves a paragraph that the other edits.
    for (path, base, first, second) in [
        (
            "a.ts",
            BLOCK,
            " * It reads files.\n * One at a time.\n",
            " * Errors are returned.\n",
        ),
        (
            "a.go",
            LICENCE,
            "// Use of this source code is governed by a licence\n// that can be found in the LICENSE file.\n",
            "// Package p does things.\n",
        ),
    ] {
        let blank = if path == "a.ts" { " *\n" } else { "//\n" };
        let moved = base.replace(
            &format!("{first}{blank}{second}"),
            &format!("{second}{blank}{first}"),
        );
        assert_ne!(moved, base);
        let edited = base.replace(first, &first.replacen('\n', " now\n", 1));
        conflicts_both_ways(path, base, &moved, &edited);
    }
}

/// Two comments that share most lines, each above its own function. Ours
/// deletes the first with its function, so the second becomes the opening
/// paragraph; theirs edits a line of the first, which must not land on the
/// second.
#[test]
fn deleting_the_opening_comment_next_to_a_look_alike_still_conflicts() {
    let first = "# Section\n# shared 1\n# shared 2\n# own 0 3\n# own 0 4\n# shared 5\n";
    let second = "# Section\n# shared 1\n# shared 2\n# own 1 3\n# shared 4\n# shared 5\n";
    // The same, but with first lines that differ.
    let renamed = second.replacen("# Section", "# Part two", 1);
    // ...and with the second one attached to its function in base.
    for (second, gap) in [(second, "\n"), (&renamed, "\n"), (&renamed, "")] {
        let f = |n: u32| format!("def f{n}():\n    return {n}\n");
        let base = format!("{first}\n{}\n{second}{gap}{}", f(0), f(1));
        let ours = format!("{second}\n{}", f(1));
        let theirs = base.replacen("# shared 1", "# theirs says 1", 1);
        conflicts_both_ways("a.py", &base, &ours, &theirs);
    }
}

/// Lines of a module's opening comment, as tokio's `sync/mod.rs` has them, with
/// an inner attribute above it, one of its links twice, and other comments below.
const MODULE: &str = "\
#![cfg_attr(loom, allow(dead_code, unused_imports))]

//! Ways to keep tasks in step.
//!
//! When a channel supports muliple consumers, many may receive.
//!
//! [`broadcast` channel]: crate::sync::broadcast
//!
//! // Receive the initial value. As this is the first time,
//! // it will always complete immediately.
//! let mut conf = rx.recv().await.unwrap();
//!
//! [`watch` channel]: crate::sync::watch
//! [`broadcast` channel]: crate::sync::broadcast
//!
//! They operate in a similar way as their counterparts parts.

// Channels
mod watch;

// Channels
mod broadcast;
";

const LINKS: (&str, &str) = (
    "crate::sync::watch\n//! [`broadcast` channel]: crate",
    "mod@crate::sync::watch\n//! [`broadcast` channel]: mod@crate",
);

fn edited(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from}");
        text.replace(from, to)
    })
}

/// tokio 2348f678e6: both sides made one edit, and ours some more, which
/// changed the number of lines.
#[test]
fn an_opening_comment_keeps_the_edits_that_only_one_side_made() {
    let typo = ("muliple", "multiple");
    let fewer = (
        "//! // Receive the initial value. As this is the first time,\n//! // it will always complete immediately.\n//! let mut conf = rx.recv().await.unwrap();\n",
        "//! // Get the initial value.\n//! let mut conf = rx.borrow().clone();\n",
    );
    let gone = ("//! // it will always complete immediately.\n", "");
    let added = ("in step.\n", "in step.\n//! Each has its own module.\n");
    let parts = ("counterparts parts", "counterparts");
    for (ours, theirs, both) in [
        (
            &[typo, fewer, LINKS, parts][..],
            &[LINKS][..],
            &[typo, fewer, LINKS, parts][..],
        ),
        (
            &[typo, LINKS],
            &[fewer, LINKS, parts],
            &[typo, fewer, LINKS, parts],
        ),
        (&[fewer], &[parts], &[fewer, parts]),
        (&[gone], &[typo], &[gone, typo]),
        (&[added], &[parts], &[added, parts]),
    ] {
        let [ours, theirs, both] = [ours, theirs, both].map(|edits| edited(MODULE, edits));
        merges_to("sync/mod.rs", MODULE, &ours, &theirs, &both);
    }
}

#[test]
fn edits_that_meet_in_an_opening_comment_still_conflict() {
    let fewer = ("//! // it will always complete immediately.\n", "");
    for (ours, theirs) in [
        // Another edit of the same lines.
        (LINKS, ("sync::watch\n", "sync::watch::channel\n")),
        // The line below the one that the other side took out.
        (fewer, ("rx.recv().await", "rx.borrow()")),
        // One of two equal lines that stand together: which one is a guess.
        (
            ("//! Ways to", "//! Ways to keep tasks in step.\n//! Ways to"),
            ("in step.\n", "in step, always.\n"),
        ),
        // A line put in where the other side edited the one above.
        (
            ("in step.\n", "in step.\n//! Each has its own module.\n"),
            ("in step.\n", "together.\n"),
        ),
    ] {
        let [ours, theirs] = [ours, theirs].map(|edit| edited(MODULE, &[edit]));
        conflicts_both_ways("sync/mod.rs", MODULE, &ours, &theirs);
    }
}
