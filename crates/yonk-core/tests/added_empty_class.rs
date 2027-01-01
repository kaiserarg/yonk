//! A class without members that one side adds, beside what the other side
//! adds at the same place: both stay whole, or the merge conflicts. Nothing
//! may land between the class's braces, not even a blank line.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

const TS: &str = "class A {\n  f() {}\n}\n\nclass B {\n  g() {}\n}\n";
const JAVA: &str = "class A {\n  void f() {}\n}\n\nclass B {\n  void g() {}\n}\n";
const RUST: &str = "fn a() {\n  f();\n}\n\nimpl A {\n  fn g() {}\n}\n";
const PYTHON: &str = "class A:\n    def f(self):\n        pass\n";
const IF: &str = "if (x) {\n  y();\n}\n";

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

#[test]
fn both_additions_at_the_top_stay_whole() {
    let cases = [
        ("a.ts", TS, "class Z {\n}\n", IF),
        ("a.ts", TS, "class Z {\n}\n", "y();\n"),
        ("a.ts", TS, "export class Z extends Y {\n}\n", IF),
        ("a.ts", TS, "// c\nclass Z {\n}\n", IF),
        ("a.ts", TS, "class Z {\n}\n", "const w = 1;\n"),
        ("a.ts", TS, "class Z {\n}\n", "class Q {\n}\n"),
        ("a.ts", TS, "class Z {\n}\n\nclass W {\n}\n", IF),
        ("a.js", TS, "class Z {\n}\n", IF),
        ("a.js", TS, "class Z {\n}\n", "function q() {\n  y();\n}\n"),
        ("A.java", JAVA, "class Z {\n}\n", "class Q {\n  int a;\n}\n"),
        ("A.java", JAVA, "class Z {\n}\n", "import q.r;\n"),
        ("A.cs", JAVA, "class Z {\n}\n", IF),
        ("A.cs", JAVA, "class Z\n{\n}\n", IF),
        ("A.cs", JAVA, "class Z {\n}\n", "class Q {\n  int a;\n}\n"),
        ("a.rs", RUST, "impl Z {\n}\n", "fn q() {\n  y();\n}\n"),
        ("a.rs", RUST, "trait Z {\n}\n", "impl Q {\n}\n"),
        ("a.py", PYTHON, "class Z:\n    pass\n", "if x:\n    y()\n"),
    ];
    for (path, base, class, other) in cases {
        let [a, b] = [class, other].map(|added| format!("{added}\n{base}"));
        for (i, got) in merge(path, base, &a, &b).into_iter().enumerate() {
            let what = format!("{path}, order {i}, {class:?} and {other:?}");
            let got = got.unwrap_or_else(|| panic!("{what}: conflict"));
            let added = got
                .strip_suffix(base)
                .unwrap_or_else(|| panic!("{what}: base changed\n{got}"));
            // One after the other, with only blank lines around them.
            let rest = added.replacen(class, "", 1).replacen(other, "", 1);
            assert!(added.contains(class), "{what}\n{got}");
            assert!(added.contains(other), "{what}\n{got}");
            assert!(rest.trim().is_empty(), "{what}\n{got}");
        }
    }
}

/// After another class, whose closer leads the added one's header, the merge
/// was clean and right before, and stays so.
#[test]
fn additions_after_another_class_stay_clean() {
    for base in [TS, "class A {\n}\n\nclass B {\n  g() {}\n}\n"] {
        let (first, last) = base.split_once("\n\n").unwrap();
        let [a, b] = ["class Z {\n}\n", IF].map(|added| format!("{first}\n\n{added}\n{last}"));
        for (i, got) in merge("a.ts", base, &a, &b).into_iter().enumerate() {
            let got = got.unwrap_or_else(|| panic!("order {i}: conflict\n{base}"));
            assert!(got.contains("class Z {\n}\n"), "order {i}\n{got}");
            assert!(got.contains(&format!("\n{IF}")), "order {i}\n{got}");
            assert!(got.starts_with(first), "order {i}\n{got}");
            assert!(got.ends_with(last), "order {i}\n{got}");
        }
    }
}

/// The side that adds the class also renames or deletes another one, so the
/// added class could be the renamed one: it still stays as that side wrote it.
#[test]
fn a_class_added_beside_a_rename_stays_whole() {
    let b = "\nclass B {\n  g() {}\n}\n";
    let cases = [
        ("renamed", TS.replace("class B", "class B2")),
        ("deleted", TS.replace(b, "")),
    ];
    for (what, rest) in &cases {
        for other in [IF, "y();\n", "const w = 1;\n"] {
            let ours = format!("class Z {{\n}}\n\n{rest}");
            let theirs = format!("{other}\n{TS}");
            for (i, got) in merge("a.ts", TS, &ours, &theirs).into_iter().enumerate() {
                let what = format!("{what}, order {i}, {other:?}");
                let got = got.unwrap_or_else(|| panic!("{what}: conflict"));
                let added = got
                    .strip_suffix(rest.as_str())
                    .unwrap_or_else(|| panic!("{what}: the rest changed\n{got}"));
                // One after the other, with only blank lines around them.
                let class = "class Z {\n}\n";
                let left = added.replacen(class, "", 1).replacen(other, "", 1);
                assert!(added.contains(class), "{what}\n{got}");
                assert!(added.contains(other), "{what}\n{got}");
                assert!(left.trim().is_empty(), "{what}\n{got}");
            }
        }
    }
}

/// Joins top-level chunks into a file.
fn file(chunks: &[&str]) -> String {
    chunks.join("\n\n") + "\n"
}

/// One side adds an empty class beside loose code that the other side deletes
/// or edits: that change is never lost to a copy the class brings along.
#[test]
fn loose_code_the_other_side_changed_does_not_come_back() {
    const RUN: &str = "if (x0) {\n  y0();\n}";
    const C1: &str = "class C1 {\n  m1() {\n    m1();\n  }\n}";
    const M100: &str = "class C100 {\n  m100() {\n    m100();\n  }\n}";
    const M200: &str = "class C200 {\n  m200() {\n    m200();\n  }\n}";
    const E100: &str = "class C100 {\n}";
    const E101: &str = "class C101 {\n}";
    const E200: &str = "class C200 {\n}";
    const E201: &str = "class C201 {\n}";
    const W: &str = "const w200 = 200;";
    // (what, base, ours, theirs, the line that must not be in a clean result)
    type Chunks = &'static [&'static str];
    let cases: [(&str, Chunks, Chunks, Chunks, &str); 4] = [
        (
            "replaced by an empty class",
            &["y0();"],
            &[E100, "y0();"],
            &[E200],
            "y0();",
        ),
        (
            "edited",
            &["y0();"],
            &["y0();", E100],
            &[W, M200, "y0(200);"],
            "y0();",
        ),
        (
            "a deleted block",
            &[RUN, C1],
            &[M100, E101, RUN],
            &[M200, E201, C1],
            "if (x0) {",
        ),
        (
            "edited by both",
            &["y0();"],
            &["y0(100);", E100],
            &[M200, "y0(200);"],
            "y0(200);",
        ),
    ];
    for (what, base, ours, theirs, gone) in cases {
        let [base, ours, theirs] = [base, ours, theirs].map(file);
        for (i, got) in merge("a.ts", &base, &ours, &theirs).into_iter().enumerate() {
            let Some(got) = got else { continue };
            assert!(
                !got.lines().any(|line| line == gone),
                "{what}, order {i}\n{got}"
            );
        }
    }
}

/// A class one side adds after a statement stays after it, whatever the other
/// side adds before that statement.
#[test]
fn an_empty_class_stays_after_the_code_it_was_added_after() {
    const LOOP: &str = "for (;;) {\n  z0();\n}";
    const FULL: &str = "class C101 {\n  m101() {\n    m101();\n  }\n}";
    let base = file(&[LOOP, "class C1 {\n}"]);
    let ours = file(&["const w100 = 100;", FULL, LOOP, "class C1 {\n}"]);
    let theirs = file(&[LOOP, "class C200 {\n}", "class C1 {\n}"]);
    let want = file(&[
        "const w100 = 100;",
        FULL,
        LOOP,
        "class C200 {\n}",
        "class C1 {\n}",
    ]);
    for (i, got) in merge("a.ts", &base, &ours, &theirs).into_iter().enumerate() {
        assert_eq!(got.as_deref(), Some(want.as_str()), "order {i}");
    }
}

/// With a class deleted on one side, the split puts a blank line between the
/// braces of the added one: the merge without it stands.
#[test]
fn no_blank_line_lands_inside_the_class() {
    let full = |n: u8| format!("class C{n} {{\n  m{n}() {{\n    m{n}();\n  }}\n}}");
    let (c1, c2, f) = (full(1), full(2), "function f0() {\n  g0();\n}");
    let base = file(&[f, &c1, &c2]);
    let ours = file(&["class C101 {\n}", f, "if (x) {\n  y();\n}", &c1]);
    let theirs = file(&["class C200 {\n}", f, &c1, &c2]);
    for (i, got) in merge("a.ts", &base, &ours, &theirs).into_iter().enumerate() {
        let Some(got) = got else { continue };
        assert!(!got.contains("{\n\n"), "order {i}\n{got}");
    }
}
