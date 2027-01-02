//! A statement in a function that one side deletes and the other moves never
//! merges clean with the moved copy in it: the delete would be lost.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// Places for a body: a file name, and the text before and after the body.
const PLACES: &[(&str, &str, &str)] = &[
    ("a.py", "def f():\n", ""),
    ("a.py", "class A:\n    def m(self):\n", ""),
    ("a.py", "def f():\n    with lock:\n", ""),
    ("a.js", "function f() {\n", "}\n"),
    ("a.js", "class A {\n  static {\n", "  }\n}\n"),
    ("a.js", "class A {\n  m() {\n", "  }\n}\n"),
    ("a.ts", "export const f = async () => {\n", "};\n"),
    ("a.ts", "it(\"works\", () => {\n", "});\n"),
    ("a.ts", "function f(n: number) {\n  switch (n) {\n    case 1:\n", "  }\n}\n"),
    ("a.tsx", "export function F() {\n  useEffect(() => {\n", "  }, []);\n}\n"),
    ("a.go", "package a\n\nfunc f() {\n", "}\n"),
    ("a.go", "package a\n\nfunc (t *T) m() {\n", "}\n"),
    ("a.go", "package a\n\nfunc f(n int) {\n\tswitch n {\n\tcase 1:\n", "\t}\n}\n"),
    ("a.go", "package a\n\nfunc f() {\n\tgo func() {\n", "\t}()\n}\n"),
    ("a.rs", "fn f() {\n", "}\n"),
    ("a.rs", "impl A {\n    fn m(&self) {\n", "    }\n}\n"),
    ("A.java", "class A {\n  void m() {\n", "  }\n}\n"),
    ("A.java", "class A {\n  A() {\n", "  }\n}\n"),
    ("A.java", "class A {\n  static {\n", "  }\n}\n"),
    ("A.java", "class A {\n  {\n", "  }\n}\n"),
    ("A.java", "class A {\n  void m(int n) {\n    switch (n) {\n      case 1:\n", "    }\n  }\n}\n"),
    ("A.cs", "class A {\n  void M() {\n", "  }\n}\n"),
    ("A.cs", "class A {\n  int P {\n    get {\n", "    }\n  }\n}\n"),
    ("A.cs", "class A {\n  void M(int n) {\n    switch (n) {\n      case 1:\n", "    }\n  }\n}\n"),
];

/// The body made of `blocks`: words are calls, `stop:2` is `stop(2)`, `I` is an `if` with a call in
/// it, and `E` that `if` with another condition.
fn body(path: &str, before: &str, blocks: &str) -> String {
    let (py, go) = (path.ends_with(".py"), path.ends_with(".go"));
    let end = if py || go { "" } else { ";" };
    let bare = go || path.ends_with(".rs");
    let depth = before.lines().last().unwrap_or("");
    let depth = depth.len() - depth.trim_start().len();
    let pad = if go {
        "\t".repeat(depth + 1)
    } else {
        " ".repeat(depth + 4)
    };
    let step = if go { "\t" } else { "    " };
    let mut out = String::new();
    for id in blocks.split_whitespace() {
        let condition = if id == "E" { "other" } else { "busy" };
        out += &match id {
            "I" | "E" if py => format!("{pad}if {condition}:\n{pad}{step}wait()\n"),
            "I" | "E" if bare => {
                format!("{pad}if {condition} {{\n{pad}{step}wait(){end}\n{pad}}}\n")
            }
            "I" | "E" => format!("{pad}if ({condition}) {{\n{pad}{step}wait(){end}\n{pad}}}\n"),
            call => {
                let (name, given) = call.split_once(':').unwrap_or((call, ""));
                format!("{pad}{name}({given}){end}\n")
            }
        };
    }
    out
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(Path::new(path), base, ours, theirs, &MergeOptions::default()).expect("merge")
}

/// Calls `check` with the merge in every place and in both side orders, and
/// with a function that makes a file of blocks.
fn each(blocks: [&str; 3], check: impl Fn(&str, &dyn Fn(&str) -> String, MergeOutcome)) {
    for (path, before, after) in PLACES {
        let file = |blocks: &str| format!("{before}{}{after}", body(path, before, blocks));
        let [b, o, t] = blocks.map(file);
        check(&format!("{path} {before:?}"), &file, merge(path, &b, &o, &t));
        check(&format!("{path} {before:?}"), &file, merge(path, &b, &t, &o));
    }
}

#[test]
fn a_moved_statement_the_other_side_deleted_conflicts() {
    for blocks in [
        ["stop run last", "run last", "run stop last"],
        ["run last stop", "run last", "stop run last"],
        ["a b stop c d", "a b c d", "stop a b c d"],
        ["stop run last", "run last", "run last stop"],
        ["I run last", "run last", "run I last"],
        // Edited, not deleted: the edit must not be lost either.
        ["I a b c", "E a b c", "a b c I"],
    ] {
        each(blocks, |place, file, got| {
            // The edit may also be made in the moved copy.
            let edited = blocks[1].contains('E')
                && matches!(&got, MergeOutcome::Clean(text) if *text == file("a b c E"));
            assert!(
                edited || matches!(got, MergeOutcome::Conflict { .. }),
                "{place}: {blocks:?} merged\n{}",
                got.text()
            );
        });
    }
}

#[test]
fn a_deleted_statement_that_nobody_moved_stays_deleted() {
    for (blocks, want) in [
        (["stop a b c", "a b c", "stop a b c new"], "a b c new"),
        // The same delete or move on both sides is no clash.
        (["stop a b", "a b", "a b"], "a b"),
        (["stop a b", "a b stop", "a b stop"], "a b stop"),
        // Only moved.
        (["stop a b c", "a b stop c", "stop a b c"], "a b stop c"),
        // One of two equal calls: the other one may stay.
        (["stop a b stop c", "a b stop c", "stop a b stop c new"], "a b stop c new"),
        // Put into a block, or taken out of one.
        (["wait a b c", "I a b c", "wait a b c new"], "I a b c new"),
        (["I a b c", "wait a b c", "I a b c new"], "wait a b c new"),
    ] {
        each(blocks, |place, file, got| {
            let want = MergeOutcome::Clean(file(want));
            assert_eq!(got, want, "{place}: {blocks:?}");
        });
    }
}

/// Both side orders of a merge that must not be clean.
fn conflicts(path: &str, base: &str, ours: &str, theirs: &str) {
    for (ours, theirs) in [(ours, theirs), (theirs, ours)] {
        let got = merge(path, base, ours, theirs);
        let text = got.text();
        assert!(matches!(got, MergeOutcome::Conflict { .. }), "{path}:\n{text}");
    }
}

#[test]
fn the_same_call_in_another_place_hides_nothing() {
    // In another function, in a method of that name, and in an overload.
    conflicts(
        "a.py",
        "def g():\n    stop()\n\n\ndef f():\n    stop()\n    run()\n    k = 3\n",
        "def g():\n    stop()\n\n\ndef f():\n    run()\n    k = 3\n",
        "def g():\n    stop()\n\n\ndef f():\n    run()\n    stop()\n    k = 3\n",
    );
    conflicts(
        "a.go",
        "package a\n\nfunc (a *A) m() {\n\tstop()\n}\n\nfunc (b *B) m() {\n\tstop()\n\trun()\n\tlast()\n}\n",
        "package a\n\nfunc (a *A) m() {\n\tstop()\n}\n\nfunc (b *B) m() {\n\trun()\n\tlast()\n}\n",
        "package a\n\nfunc (a *A) m() {\n\tstop()\n}\n\nfunc (b *B) m() {\n\trun()\n\tstop()\n\tlast()\n}\n",
    );
    conflicts(
        "A.java",
        "class A {\n  void m() {\n    stop();\n  }\n\n  void m(int n) {\n    stop();\n    run();\n    last();\n  }\n}\n",
        "class A {\n  void m() {\n    stop();\n  }\n\n  void m(int n) {\n    run();\n    last();\n  }\n}\n",
        "class A {\n  void m() {\n    stop();\n  }\n\n  void m(int n) {\n    run();\n    stop();\n    last();\n  }\n}\n",
    );
    // In another block of the same function.
    conflicts(
        "a.ts",
        "function f() {\n  if (a) {\n    stop();\n    run();\n    last();\n  }\n  stop();\n}\n",
        "function f() {\n  if (a) {\n    run();\n    last();\n  }\n  stop();\n}\n",
        "function f() {\n  if (a) {\n    run();\n    stop();\n    last();\n  }\n  stop();\n}\n",
    );
}

#[test]
fn a_moved_case_the_other_side_deleted_conflicts() {
    let file = |cases: &str| {
        let cases: String = cases
            .split_whitespace()
            .map(|n| format!("    case {n}:\n      return go{n}();\n"))
            .collect();
        format!("function f(n) {{\n  switch (n) {{\n{cases}  }}\n}}\n")
    };
    conflicts("a.js", &file("1 2 3"), &file("2 3"), &file("2 1 3"));
}

#[test]
fn a_statement_moved_into_a_block_the_other_side_deleted_it_from_conflicts() {
    conflicts(
        "a.py",
        "def f():\n    stop()\n    run()\n    if a:\n        b()\n        c()\n",
        "def f():\n    run()\n    if a:\n        b()\n        c()\n",
        "def f():\n    run()\n    if a:\n        b()\n        stop()\n        c()\n",
    );
}

#[test]
fn a_statement_moved_in_a_function_with_a_new_name_conflicts() {
    let base = "def f(a):\n    stop()\n    one()\n    two()\n    three()\n    return a\n";
    let deleted = base.replace("    stop()\n", "");
    let moved = deleted.replace("    three()\n", "    three()\n    stop()\n");
    let renamed = |text: &str| text.replace("def f(", "def g(");
    conflicts("a.py", base, &deleted, &renamed(&moved));
    conflicts("a.py", base, &renamed(&deleted), &moved);
}

/// Both side orders of a merge that must be `want`.
fn clean(path: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    for (ours, theirs) in [(ours, theirs), (theirs, ours)] {
        let got = merge(path, base, ours, theirs);
        assert_eq!(got, MergeOutcome::Clean(want.into()), "{path}");
    }
}

/// A function that nobody changed, with a call to `stop` in it.
const UNCHANGED: &str = "function same() {\n  stop();\n  other();\n}\n";

#[test]
fn a_call_that_an_unchanged_function_has_too_may_be_added() {
    // Both delete the call from `f`, and one adds it to `g`.
    let file = |f: &str, g: &str| {
        format!(
            "{UNCHANGED}\nfunction f() {{\n  {f}run();\n  last();\n}}\n\nfunction g() {{\n  a();\n  {g}b();\n}}\n"
        )
    };
    let (base, ours) = (file("stop();\n  ", ""), file("", ""));
    let theirs = file("", "stop();\n  ");
    clean("a.js", &base, &ours, &theirs, &theirs);
}

#[test]
fn a_copy_in_an_unchanged_function_does_not_hide_a_move() {
    let file = |f: &str| format!("{UNCHANGED}\nfunction f() {{\n{f}}}\n");
    conflicts(
        "a.js",
        &file("  stop();\n  run();\n  last();\n"),
        &file("  run();\n  last();\n"),
        &file("  run();\n  stop();\n  last();\n"),
    );
}

#[test]
fn a_call_that_one_side_only_laid_out_anew_is_not_deleted() {
    // The merge takes the text of the side that edits the line above, with the
    // old layout of the call in it.
    let joined = "const last = max(second, 20);";
    let broken = |pad: &str| format!("const last = max(\n{pad}{pad}second,\n{pad}{pad}20\n{pad});");
    let file = |pad: &str, call: &str, edit: u8| {
        format!("function f(first, second) {{\n{pad}send(first, {edit});\n{pad}{call}\n{pad}return last;\n}}\n")
    };
    for pad in ["  ", "    "] {
        for (old, new, kept) in [
            (joined, broken("  ").as_str(), joined),
            (&broken("  "), joined, &broken(pad)),
        ] {
            let edited = file(pad, kept, 2);
            clean("a.js", &file("  ", old, 1), &file("  ", new, 1), &edited, &edited);
        }
    }
}

#[test]
fn a_call_moved_and_edited_that_the_other_side_deleted_conflicts() {
    for blocks in [
        ["stop:1 run last end", "run last end", "run last stop:2 end"],
        ["run last stop:1", "run last", "stop:2 run last"],
        ["stop:1 run last", "run last", "run last stop"],
        // The same call in a block below it is another one.
        ["stop:1 I run last end wait:3", "I run last end wait:3", "I run last stop:2 end wait:3"],
    ] {
        each(blocks, |place, _, got| {
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{place}: {blocks:?} merged\n{}",
                got.text()
            );
        });
    }
}

#[test]
fn a_call_that_only_one_side_changed_merges_clean() {
    for (blocks, want) in [
        // Moved and edited, and the other side has work of its own.
        (["stop:1 a b c", "a b stop:2 c", "stop:1 a b c new"], "a b stop:2 c new"),
        // Deleted, while the other side adds the same call as another one.
        (["stop:1 stop:5 a b c", "stop:5 a b c", "stop:1 stop:5 a b c stop:2"], "stop:5 a b c stop:2"),
        // Both deleted it, or both edited it alike.
        (["stop:1 a b", "a b", "a b"], "a b"),
        (["stop:1 a b", "a b stop:2", "a b stop:2"], "a b stop:2"),
        // Put into a block and edited there.
        (["wait:1 a b c", "I a b c", "wait:1 a b c new"], "I a b c new"),
    ] {
        each(blocks, |place, file, got| {
            let want = MergeOutcome::Clean(file(want));
            assert_eq!(got, want, "{place}: {blocks:?}");
        });
    }
}

#[test]
fn every_spelling_of_a_call_is_found() {
    for (path, before, after, was, now) in [
        ("a.py", "async def f():\n", "", "await a.stop(1)", "await a.stop(2)"),
        ("a.py", "def f():\n", "", "g(1).stop()", "g(2).stop()"),
        ("a.ts", "async function f() {\n", "}\n", "await a.stop(1);", "await a.stop(2);"),
        ("a.ts", "function f() {\n", "}\n", "new Stop(1);", "new Stop(2);"),
        ("a.ts", "function f() {\n", "}\n", "a?.stop<A>(1);", "a?.stop<B>(1);"),
        ("a.js", "function f() {\n", "}\n", "$('#a').click(g);", "$('#a').click(h);"),
        ("a.js", "function f() {\n", "}\n", "later(() => {\n  go();\n}, 1);", "later(() => {\n  go();\n}, 2);"),
        ("a.go", "package a\n\nfunc f() {\n", "}\n", "defer a.stop(1)", "defer a.stop(2)"),
        ("a.go", "package a\n\nfunc f() {\n", "}\n", "go stop(1)", "go stop(2)"),
        ("a.rs", "fn f() {\n", "}\n", "println!(\"{}\", 1);", "println!(\"{}\", 2);"),
        ("a.rs", "fn f() {\n", "}\n", "a.stop(1)?;", "a.stop(2)?;"),
        ("a.rs", "async fn f() {\n", "}\n", "stop(1).await;", "stop(2).await;"),
        ("A.java", "class A {\n  void m() {\n", "  }\n}\n", "a.b().stop(1);", "a.b().stop(2);"),
        ("A.java", "class A {\n  void m() {\n", "  }\n}\n", "a.b(1).stop();", "a.b(2).stop();"),
        ("A.java", "class A {\n  void m() {\n", "  }\n}\n", "new Stop(1);", "new Stop(2);"),
        ("A.cs", "class A {\n  void M() {\n", "  }\n}\n", "a.Stop(1);", "a.Stop(2);"),
    ] {
        let end = if was.ends_with(';') { ";" } else { "" };
        let file = |lines: &[&str]| {
            let lines: String = lines.iter().map(|l| format!("    {l}\n")).collect();
            format!("{before}{lines}{after}")
        };
        let [a, b, c] = ["one", "two", "three"].map(|name| format!("{name}(){end}"));
        conflicts(
            path,
            &file(&[was, &a, &b, &c]),
            &file(&[&a, &b, &c]),
            &file(&[&a, &b, now, &c]),
        );
    }
}

#[test]
fn an_edited_call_in_a_function_or_block_with_a_new_name_conflicts() {
    let base = "def f(a):\n    stop(1)\n    one()\n    two()\n    three()\n    return a\n";
    let deleted = base.replace("    stop(1)\n", "");
    let moved = deleted.replace("    three()\n", "    three()\n    stop(2)\n");
    let renamed = |text: &str| text.replace("def f(", "def g(");
    conflicts("a.py", base, &deleted, &renamed(&moved));
    conflicts("a.py", base, &renamed(&deleted), &moved);
    // The same function called in another function hides nothing.
    let other = "def other():\n    stop(7)\n\n\n";
    conflicts("a.py", &format!("{other}{base}"), &format!("{other}{deleted}"), &format!("{other}{moved}"));
}

#[test]
fn a_call_in_a_block_whose_condition_the_other_side_edited_merges_clean() {
    let file = |condition: &str, n: u8| {
        format!("def f():\n    if {condition}:\n        one()\n        two()\n        three()\n        stop({n})\n    return 1\n")
    };
    for (ours, theirs) in [(file("b", 1), file("a", 2)), (file("a", 2), file("b", 1))] {
        let got = merge("a.py", &file("a", 1), &ours, &theirs);
        assert_eq!(got, MergeOutcome::Clean(file("b", 2)));
    }
}

#[test]
fn a_new_test_is_no_edit_of_one_that_both_sides_deleted() {
    let test = |name: &str, lines: [&str; 2]| {
        let [a, b] = lines;
        format!("  it('{name}', () => {{\n    {a}();\n    {b}();\n  }});\n")
    };
    let rest = "  function u() {\n    y();\n  }\n  k = 3;\n";
    let file = |before: &str, after: &str| {
        format!("describe('s', () => {{\n{before}{rest}{after}}});\n")
    };
    let base = file(&test("a", ["x1", "x2"]), "");
    let deleted = file("", "");
    let new = file("", &test("b", ["z1", "z2"]));
    for (ours, theirs) in [(&deleted, &new), (&new, &deleted)] {
        let got = merge("a.js", &base, ours, theirs);
        assert_eq!(got, MergeOutcome::Clean(new.clone()));
    }
    // The deleted test, with another name and one other line.
    conflicts("a.js", &base, &deleted, &file("", &test("b", ["x1", "z2"])));
}
