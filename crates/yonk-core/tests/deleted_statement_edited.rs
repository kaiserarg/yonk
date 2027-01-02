//! A statement without a name (an assert, a one-line `if`, an export list) that
//! one side deletes and the other moves and edits never merges clean with the
//! edited copy in it: the delete would be lost. Nor with two edits of it, when
//! both sides move it. So at the top level of a file, and in functions and
//! classes.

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

/// Places for statements: a file name, the text before them, their indent, and
/// the text after them.
const PLACES: &[(&str, &str, &str, &str)] = &[
    ("a.py", "def f():\n", "    ", ""),
    ("a.py", "async def f(k):\n", "    ", ""),
    ("a.py", "class A:\n", "    ", ""),
    ("a.py", "class A:\n    def m(self):\n", "        ", ""),
    ("a.py", "def f():\n    with lock:\n", "        ", ""),
    ("a.py", "if debug:\n", "    ", ""),
    ("a.js", "function f() {\n", "  ", "}\n"),
    ("a.js", "class A {\n  m() {\n", "    ", "  }\n}\n"),
    ("a.js", "class A {\n  static {\n", "    ", "  }\n}\n"),
    ("a.ts", "export const f = async () => {\n", "  ", "};\n"),
    ("a.ts", "it(\"works\", () => {\n", "  ", "});\n"),
    ("a.ts", "function f(n: number) {\n  switch (n) {\n    case 1:\n", "      ", "  }\n}\n"),
    ("a.tsx", "function F() {\n  useEffect(() => {\n", "    ", "  }, []);\n}\n"),
    ("a.go", "package a\n\nfunc f() {\n", "\t", "}\n"),
    ("a.go", "package a\n\nfunc (t *T) m() {\n", "\t", "}\n"),
    ("a.rs", "fn f() {\n", "    ", "}\n"),
    ("a.rs", "impl A {\n    fn m(&self) {\n", "        ", "    }\n}\n"),
    ("A.java", "class A {\n  void m() {\n", "    ", "  }\n}\n"),
    ("A.java", "class A {\n  static {\n", "    ", "  }\n}\n"),
    ("A.cs", "class A {\n  void M() {\n", "    ", "  }\n}\n"),
];

/// Statements that an edit leaves much like they were, by the extension.
fn edited_in_body(path: &str) -> &'static [(&'static str, &'static str)] {
    match path.rsplit('.').next().unwrap_or("") {
        "py" => &[
            ("assert k == 1", "assert k == 2"),
            ("assert k", "assert k, 'no k'"),
            ("if k: a()", "if k: b()"),
            ("for i in k: a(i)", "for i in k: b(i)"),
            ("del k", "del k, j"),
        ],
        "go" => &[
            ("if k { a() }", "if k && j { a() }"),
            ("if k { a() }", "if k { b() }"),
            ("for k { a() }", "for k { b() }"),
        ],
        "rs" => &[
            ("if k { a(); }", "if k && j { a(); }"),
            ("if k { a(); }", "if k { b(); }"),
            ("while k { a(); }", "while k { b(); }"),
        ],
        "java" => &[
            ("assert k == 1;", "assert k == 2;"),
            ("if (k) a();", "if (k) b();"),
            ("for (int i : k) a(i);", "for (int i : k) b(i);"),
        ],
        "cs" => &[
            ("if (k) A();", "if (k) B();"),
            ("foreach (var i in k) A(i);", "foreach (var i in k) B(i);"),
        ],
        _ => &[
            ("if (k) a();", "if (k) b();"),
            ("if (k) a();", "if (j) a();"),
            ("for (const i of k) a(i);", "for (const i of k) b(i);"),
            ("if (k) throw new Stop(1);", "if (k) throw new Stop(2);"),
        ],
    }
}

/// A version of a place, its statements written like those of [`each`].
fn placed((path, before, indent, after): (&str, &str, &str, &str), statements: &str) -> String {
    let end = if path.ends_with(".py") || path.ends_with(".go") {
        ""
    } else {
        ";"
    };
    let lines = statements.split(" | ").map(|s| match s.strip_suffix("()") {
        Some(name) if !name.contains(' ') => format!("{indent}{s}{end}\n"),
        _ => format!("{indent}{s}\n"),
    });
    format!("{before}{}{after}", lines.collect::<String>())
}

#[test]
fn a_statement_in_a_function_or_class_conflicts_too() {
    let mut lost = Vec::new();
    for place in PLACES {
        for (old, new) in edited_in_body(place.0) {
            for [base, edited, deleted] in [
                [
                    format!("{old} | run() | last()"),
                    format!("run() | {new} | last()"),
                    "run() | last()".to_string(),
                ],
                [
                    format!("run() | last() | {old}"),
                    format!("run() | {new} | last()"),
                    "run() | last()".to_string(),
                ],
            ] {
                let [b, e, d] = [&base, &edited, &deleted].map(|v| placed(*place, v));
                for [ours, theirs] in [[&e, &d], [&d, &e]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    if let MergeOutcome::Clean(text) = got.expect("merge") {
                        lost.push(format!("{}: {base}\n{text}", place.0));
                    }
                }
            }
        }
    }
    let first = lost.first().map_or("", String::as_str);
    assert!(lost.is_empty(), "{} deletes lost, as {first}", lost.len());
}

#[test]
fn what_is_no_edit_in_a_function_or_class_still_merges() {
    for (path, [base, ours, theirs], want) in [
        // Both sides delete the assert, and one adds another one.
        (
            "a.py",
            [
                "def f():\n    assert k == 1\n    run()\n    last()\n",
                "def f():\n    run()\n    assert other\n    last()\n",
                "def f():\n    run()\n    last()\n",
            ],
            "def f():\n    run()\n    assert other\n    last()\n",
        ),
        // One side adds to another function what is like the deleted assert.
        (
            "a.py",
            [
                "def f():\n    assert k == 1\n    run()\n\n\ndef g():\n    last()\n",
                "def f():\n    run()\n\n\ndef g():\n    last()\n",
                "def f():\n    run()\n\n\ndef g():\n    last()\n    assert k == 2\n",
            ],
            "def f():\n    run()\n\n\ndef g():\n    last()\n    assert k == 2\n",
        ),
        // Each side edits another line of one `if`.
        (
            "a.js",
            [
                "function f() {\n  if (k) {\n    a(1);\n    b();\n    c();\n    d();\n    e(1);\n  }\n}\n",
                "function f() {\n  if (k) {\n    a(2);\n    b();\n    c();\n    d();\n    e(1);\n  }\n}\n",
                "function f() {\n  if (k) {\n    a(1);\n    b();\n    c();\n    d();\n    e(2);\n  }\n}\n",
            ],
            "function f() {\n  if (k) {\n    a(2);\n    b();\n    c();\n    d();\n    e(2);\n  }\n}\n",
        ),
    ] {
        for [ours, theirs] in [[ours, theirs], [theirs, ours]] {
            let opts = MergeOptions::default();
            let got = merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge");
            assert_eq!(got, MergeOutcome::Clean(want.to_string()), "{base}");
        }
    }
}

#[test]
fn the_same_statement_in_another_types_method_hides_nothing() {
    for (path, [first, second], [old, new]) in [
        (
            "a.rs",
            ["impl A {\n    fn m() {\n", "    }\n}\n\nimpl B {\n    fn m() {\n"],
            ["        if k { a(); }\n", "        if k { b(); }\n"],
        ),
        (
            "a.go",
            [
                "package a\n\nfunc (x *A) m() {\n",
                "}\n\nfunc (x *B) m() {\n",
            ],
            ["\tif k { a() }\n", "\tif k { b() }\n"],
        ),
    ] {
        let end = if path == "a.rs" { "    }\n}\n" } else { "}\n" };
        let (run, last) = if path == "a.rs" {
            ("        run();\n", "        last();\n")
        } else {
            ("\trun()\n", "\tlast()\n")
        };
        let file = |body: &str| format!("{first}{body}{second}{old}{last}{last}{end}");
        let base = file(&format!("{old}{run}{last}"));
        let edited = file(&format!("{run}{new}{last}"));
        let deleted = file(&format!("{run}{last}"));
        for [ours, theirs] in [[&edited, &deleted], [&deleted, &edited]] {
            let opts = MergeOptions::default();
            let got = merge_files(Path::new(path), &base, ours, theirs, &opts).expect("merge");
            assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
        }
    }
}

#[test]
fn a_statement_that_stands_twice_conflicts_too() {
    let mut lost = Vec::new();
    for place in places() {
        for (old, new) in edited_in_body(place.0) {
            for [base, edited, deleted] in [
                // The copy moved and edited is the one deleted.
                [
                    format!("{old} | run() | {old} | last()"),
                    format!("run() | {new} | {old} | last()"),
                    format!("run() | {old} | last()"),
                ],
                [
                    format!("{old} | run() | last() | {old}"),
                    format!("{old} | run() | {new} | last()"),
                    format!("{old} | run() | last()"),
                ],
                // One copy of three.
                [
                    format!("{old} | run() | {old} | last() | {old}"),
                    format!("run() | {new} | {old} | last() | {old}"),
                    format!("run() | {old} | last() | {old}"),
                ],
            ] {
                let [b, e, d] = [&base, &edited, &deleted].map(|v| placed(*place, v));
                for [ours, theirs] in [[&e, &d], [&d, &e]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    if let MergeOutcome::Clean(text) = got.expect("merge") {
                        lost.push(format!("{}: {base}\n{text}", place.0));
                    }
                }
            }
        }
    }
    let first = lost.first().map_or("", String::as_str);
    assert!(lost.is_empty(), "{} deletes lost, as {first}", lost.len());
}

#[test]
fn an_edit_and_a_delete_of_two_copies_still_merge() {
    for place in PLACES {
        for (old, new) in edited_in_body(place.0) {
            for [base, ours, theirs, want] in [
                // Each side changes another copy.
                [
                    format!("{old} | run() | go() | {old} | last()"),
                    format!("{new} | run() | go() | {old} | last()"),
                    format!("{old} | run() | go() | last()"),
                    format!("{new} | run() | go() | last()"),
                ],
                // Both delete the first, and one edits the second.
                [
                    format!("{old} | run() | go() | {old} | last()"),
                    format!("run() | go() | {new} | last()"),
                    format!("run() | go() | {old} | last()"),
                    format!("run() | go() | {new} | last()"),
                ],
            ] {
                let [b, o, t, w] = [&base, &ours, &theirs, &want].map(|v| placed(*place, v));
                for [ours, theirs] in [[&o, &t], [&t, &o]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    let want = MergeOutcome::Clean(w.clone());
                    assert_eq!(got.expect("merge"), want, "{}: {base}", place.0);
                }
            }
        }
    }
}

/// Every place in a file for the statements of [`edited_in_body`].
fn places() -> impl Iterator<Item = &'static (&'static str, &'static str, &'static str, &'static str)>
{
    const TOP: &[(&str, &str, &str, &str)] = &[
        ("a.py", "", "", ""),
        ("a.js", "", "", ""),
        ("a.ts", "", "", ""),
    ];
    TOP.iter().chain(PLACES)
}

/// Another edit of the statement that `new` is an edit of.
fn other_edit(new: &str) -> String {
    let other = [
        ("2", "3"),
        ("b(", "c("),
        ("B(", "C("),
        ("j", "x"),
        ("'no k'", "'none'"),
    ]
    .iter()
    .fold(new.to_string(), |s, (from, to)| s.replace(from, to));
    assert_ne!(other, new);
    other
}

#[test]
fn two_edits_of_one_statement_that_both_sides_moved_conflict() {
    let mut kept = Vec::new();
    for place in places() {
        for (old, new) in edited_in_body(place.0) {
            let other = &other_edit(new);
            for versions in [
                // Both moved it down, and both moved it up.
                [
                    format!("{old} | run() | more() | last()"),
                    format!("run() | {new} | more() | last()"),
                    format!("run() | more() | {other} | last()"),
                ],
                [
                    format!("run() | more() | last() | {old}"),
                    format!("run() | {new} | more() | last()"),
                    format!("run() | more() | {other} | last()"),
                ],
                // One of two copies.
                [
                    format!("{old} | run() | more() | last() | {old}"),
                    format!("run() | {new} | more() | last() | {old}"),
                    format!("run() | more() | {other} | last() | {old}"),
                ],
            ] {
                let [b, o, t] = versions.each_ref().map(|v| placed(*place, v));
                for [ours, theirs] in [[&o, &t], [&t, &o]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    if let MergeOutcome::Clean(text) = got.expect("merge") {
                        kept.push(format!("{}: {}\n{text}", place.0, versions[0]));
                    }
                }
            }
        }
    }
    let first = kept.first().map_or("", String::as_str);
    assert!(kept.is_empty(), "{} keep both, as {first}", kept.len());
}

#[test]
fn edits_of_two_copies_or_the_same_edit_still_merge() {
    for place in places() {
        for (old, new) in edited_in_body(place.0) {
            let other = &other_edit(new);
            for [base, ours, theirs, want] in [
                // Each side edits another copy.
                [
                    format!("{old} | run() | more() | {old} | last()"),
                    format!("{new} | run() | more() | {old} | last()"),
                    format!("{old} | run() | more() | {other} | last()"),
                    format!("{new} | run() | more() | {other} | last()"),
                ],
                // Both make the same edit, and one adds a statement like it.
                [
                    format!("{old} | run() | more() | last()"),
                    format!("{new} | run() | more() | last()"),
                    format!("{new} | run() | more() | {other} | last()"),
                    format!("{new} | run() | more() | {other} | last()"),
                ],
            ] {
                let [b, o, t, w] = [&base, &ours, &theirs, &want].map(|v| placed(*place, v));
                for [ours, theirs] in [[&o, &t], [&t, &o]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    let want = MergeOutcome::Clean(w.clone());
                    assert_eq!(got.expect("merge"), want, "{}: {base}", place.0);
                }
            }
        }
    }
}

#[test]
fn an_edit_that_both_sides_made_of_one_copy_hides_nothing() {
    let place = PLACES[0];
    for (ours, theirs) in [
        // Both made the first `assert k == 2`, and then edited the second.
        ("run() | assert k == 3 | more()", "run() | more() | assert k == 4"),
        // Or one deleted it.
        ("run() | assert k == 3 | more()", "run() | more()"),
    ] {
        let base = "assert k == 1 | then() | assert k == 1 | run() | more() | last()";
        let [b, o, t] = [
            base.to_string(),
            format!("assert k == 2 | then() | {ours} | last()"),
            format!("assert k == 2 | then() | {theirs} | last()"),
        ]
        .map(|v| placed(place, &v));
        for [ours, theirs] in [[&o, &t], [&t, &o]] {
            let opts = MergeOptions::default();
            let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts).expect("merge");
            assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
        }
    }
}

#[test]
fn an_edit_that_makes_another_copy_of_a_kept_statement_conflicts_too() {
    let mut lost = Vec::new();
    let top = [("a.py", "", "", ""), ("a.js", "", "", ""), ("a.ts", "", "", "")];
    for place in top.iter().chain(PLACES) {
        for (old, new) in edited_in_body(place.0) {
            // Another edit of the same statement.
            let other = old.replace('k', "k.j");
            for [base, edited, deleted] in [
                // The copy that base has stands below the edited one, and above.
                [
                    format!("{old} | run() | stop() | last() | {new}"),
                    format!("run() | {new} | stop() | last() | {new}"),
                    format!("run() | stop() | last() | {new}"),
                ],
                [
                    format!("{new} | run() | stop() | last() | {old}"),
                    format!("{new} | run() | stop() | {new} | last()"),
                    format!("{new} | run() | stop() | last()"),
                ],
                // Base has two of them.
                [
                    format!("{old} | run() | stop() | {new} | last() | {new}"),
                    format!("run() | {new} | stop() | {new} | last() | {new}"),
                    format!("run() | stop() | {new} | last() | {new}"),
                ],
                // The other side deletes the copy of base too.
                [
                    format!("{old} | run() | stop() | last() | {new}"),
                    format!("run() | {new} | stop() | last() | {new}"),
                    "run() | stop() | last()".to_owned(),
                ],
                // The other side moves and edits it too, in another way.
                [
                    format!("run() | {old} | stop() | last() | {new} | more()"),
                    format!("run() | stop() | {new} | last() | {new} | more()"),
                    format!("{other} | run() | stop() | last() | {new} | more()"),
                ],
            ] {
                let [b, e, d] = [&base, &edited, &deleted].map(|v| placed(*place, v));
                for [ours, theirs] in [[&e, &d], [&d, &e]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    if let MergeOutcome::Clean(text) = got.expect("merge") {
                        lost.push(format!("{}: {base}\n{text}", place.0));
                    }
                }
            }
        }
    }
    let first = lost.first().map_or("", String::as_str);
    assert!(lost.is_empty(), "{} deletes lost, as {first}", lost.len());
}

#[test]
fn another_copy_of_a_kept_statement_still_merges() {
    for place in PLACES {
        for (old, new) in edited_in_body(place.0) {
            for [base, ours, theirs, want] in [
                // Only one side touches the statement.
                [
                    format!("{old} | run() | stop() | last() | {new}"),
                    format!("{new} | run() | stop() | last() | {new}"),
                    format!("{old} | run() | stop() | more() | last() | {new}"),
                    format!("{new} | run() | stop() | more() | last() | {new}"),
                ],
                // Both sides make the same edit and the same move.
                [
                    format!("{old} | run() | stop() | last() | {new}"),
                    format!("run() | {new} | stop() | last() | {new}"),
                    format!("run() | {new} | stop() | more() | last() | {new}"),
                    format!("run() | {new} | stop() | more() | last() | {new}"),
                ],
                // Both sides delete the statement, and no side makes a copy.
                [
                    format!("{old} | run() | stop() | last() | {new}"),
                    format!("run() | stop() | last() | {new}"),
                    format!("run() | stop() | more() | last() | {new}"),
                    format!("run() | stop() | more() | last() | {new}"),
                ],
            ] {
                let [b, o, t, w] = [&base, &ours, &theirs, &want].map(|v| placed(*place, v));
                for [ours, theirs] in [[&o, &t], [&t, &o]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    let want = MergeOutcome::Clean(w.clone());
                    assert_eq!(got.expect("merge"), want, "{}: {base}", place.0);
                }
            }
        }
    }
}

#[test]
fn an_edit_that_makes_a_copy_hides_no_second_edit() {
    let mut kept = Vec::new();
    for place in places() {
        for (old, new) in edited_in_body(place.0) {
            let other = &other_edit(new);
            for versions in [
                // Each side makes it the same as another statement of base.
                [
                    format!("{old} | run() | more() | last() | {new} | end() | {other}"),
                    format!("run() | {new} | more() | last() | {new} | end() | {other}"),
                    format!("run() | more() | {other} | last() | {new} | end() | {other}"),
                ],
                // Only one side does.
                [
                    format!("{old} | run() | more() | last() | {new}"),
                    format!("run() | {new} | more() | last() | {new}"),
                    format!("run() | more() | {other} | last() | {new}"),
                ],
                // Both make the first one such a copy. Then one side edits the
                // second one, and the other deletes it.
                [
                    format!("{old} | then() | {old} | run() | more() | last() | {new}"),
                    format!("{new} | then() | run() | {other} | more() | last() | {new}"),
                    format!("{new} | then() | run() | more() | last() | {new}"),
                ],
            ] {
                let [b, o, t] = versions.each_ref().map(|v| placed(*place, v));
                for [ours, theirs] in [[&o, &t], [&t, &o]] {
                    let opts = MergeOptions::default();
                    let got = merge_files(Path::new(place.0), &b, ours, theirs, &opts);
                    if let MergeOutcome::Clean(text) = got.expect("merge") {
                        kept.push(format!("{}: {}\n{text}", place.0, versions[0]));
                    }
                }
            }
        }
    }
    let first = kept.first().map_or("", String::as_str);
    assert!(kept.is_empty(), "{} keep both, as {first}", kept.len());
}
