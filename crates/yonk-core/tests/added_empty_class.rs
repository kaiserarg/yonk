//! A class without members that one side adds, beside what the other side
//! adds at the same place: both stay whole, or the merge conflicts. Nothing
//! may land between the class's braces, not even a blank line.
use std::path::Path;
use yonk_core::{line::DiffAlgorithm, merge::MergeOptions, merge_files, MergeOutcome};

const TS: &str = "class A {\n  f() {}\n}\n\nclass B {\n  g() {}\n}\n";
const JAVA: &str = "class A {\n  void f() {}\n}\n\nclass B {\n  void g() {}\n}\n";
const RUST: &str = "fn a() {\n  f();\n}\n\nimpl A {\n  fn g() {}\n}\n";
const PYTHON: &str = "class A:\n    def f(self):\n        pass\n";
const IF: &str = "if (x) {\n  y();\n}\n";

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    merge_with(path, base, a, b, &MergeOptions::default())
}

/// [`merge`] with the diff that the command and git use.
fn merge_as_git(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = DiffAlgorithm::Histogram;
    merge_with(path, base, a, b, &opts)
}

fn merge_with(path: &str, base: &str, a: &str, b: &str, opts: &MergeOptions) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        match merge_files(Path::new(path), base, ours, theirs, opts).unwrap() {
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

/// One side deletes an empty class and adds another elsewhere, which looks like
/// one class renamed and moved. What the other side adds after the old class
/// stays there, and does not go along.
#[test]
fn a_class_stays_in_place_when_the_one_before_it_is_deleted() {
    const W: &str = "const w0 = 0;";
    const F: &str = "function f0() {\n  g0();\n}";
    const JF: &str = "class F {\n  void f() {}\n}";
    const RF: &str = "fn f() {\n  g();\n}";
    let [c1, c101, c201] = ["class C1 {\n}", "class C101 {\n}", "class C201 {\n}"];
    let noted = "// note\nclass C101 {\n}";
    // (path, the code that stays, the old class, one after it, one at the top)
    let cases = [
        ("a.ts", W, c1, c101, c201),
        ("a.ts", F, c1, c101, c201),
        ("a.ts", W, c1, noted, c201),
        ("a.js", W, c1, c101, c201),
        ("A.java", JF, c1, c101, c201),
        ("A.cs", JF, c1, c101, c201),
        ("a.rs", RF, "impl A {\n}", "impl B {\n}", "impl C {\n}"),
    ];
    for (path, kept, old, after, top) in cases {
        for first in [None, Some("const w100 = 100;")] {
            if first.is_some() && !matches!(path, "a.ts" | "a.js") {
                continue;
            }
            let base = file(&[kept, old]);
            let ours: Vec<&str> = first.into_iter().chain([kept, old, after]).collect();
            let theirs = file(&[top, kept]);
            let end = file(&["", kept, after]);
            for (i, got) in merge(path, &base, &file(&ours), &theirs)
                .into_iter()
                .enumerate()
            {
                let what = format!("{path}, order {i}, {after:?}, {first:?}");
                let got = got.unwrap_or_else(|| panic!("{what}: conflict"));
                let start = got
                    .strip_suffix(end.as_str())
                    .unwrap_or_else(|| panic!("{what}\n{got}"));
                // Both additions at the top, one after the other.
                let mut tops: Vec<&str> = start.split("\n\n").collect();
                let mut want: Vec<&str> = first.into_iter().chain([top]).collect();
                tops.sort_unstable();
                want.sort_unstable();
                assert_eq!(tops, want, "{what}\n{got}");
            }
        }
    }
}

/// One side deletes the last class, which is empty, and adds classes at the top,
/// one of which looks like the old one renamed and moved. The empty class the
/// other side adds at the end stays below the class both keep.
#[test]
fn an_empty_class_added_at_the_end_stays_there() {
    let ts = |n: u32| format!("class C{n} {{\n  m{n}() {{\n    return {n};\n  }}\n}}");
    let java = |n: u32| format!("class C{n} {{\n  int m{n}() {{\n    return {n};\n  }}\n}}");
    let rust = |n: u32| format!("impl C{n} {{\n  fn m{n}() {{\n    f({n});\n  }}\n}}");
    let [e1, e100, e200] = ["class E1 {\n}", "class E100 {\n}", "class E200 {\n}"];
    type Class<'a> = &'a dyn Fn(u32) -> String;
    let cases: [(&str, Class, [&str; 3]); 5] = [
        ("a.ts", &ts, [e1, e100, e200]),
        ("a.js", &ts, [e1, e100, e200]),
        ("A.java", &java, [e1, e100, e200]),
        ("A.cs", &java, [e1, e100, e200]),
        (
            "a.rs",
            &rust,
            ["impl E1 {\n}", "impl E100 {\n}", "impl E200 {\n}"],
        ),
    ];
    for (path, class, [old, top, last]) in cases {
        let (kept, full, more) = (class(5), class(101), class(102));
        let base = file(&[&kept, old]);
        let ours = file(&[&kept, old, last]);
        for tops in [vec![full.as_str(), top], vec![&full, &more, top]] {
            let theirs: Vec<&str> = tops.iter().copied().chain([kept.as_str()]).collect();
            let want: Vec<&str> = theirs.iter().copied().chain([last]).collect();
            let got = merge(path, &base, &ours, &file(&theirs));
            let clean = got.iter().flatten().count();
            for (i, got) in got.into_iter().enumerate() {
                let Some(got) = got else { continue };
                assert_eq!(got, file(&want), "{path}, order {i}");
            }
            // With two classes with members on top, one order may conflict.
            assert!(clean >= 4 - tops.len(), "{path}: {clean} clean\n{theirs:?}");
        }
    }
}

/// Nor does the merge take the blank line after a class into that class: where
/// the units can't place it, the merge conflicts.
#[test]
fn a_blank_line_never_slides_into_a_class_with_members() {
    let class = |n: u32| format!("class C{n} {{\n  m{n}() {{\n    x{n}();\n  }}\n}}");
    let [c1, c100, c101, c202] = [1, 100, 101, 202].map(class);
    let [e2, e200, e201] = ["class E2 {\n}", "class E200 {\n}", "class E201 {\n}"];
    let base = file(&[&c1, e2]);
    let ours = file(&[&c100, &c101, &c1]);
    let theirs = file(&[e200, &c202, &c1, e2, e201]);
    let texts = [&base, &ours, &theirs];
    for [base, ours, theirs] in [texts.map(String::as_str), texts.map(|s| s.trim_end())] {
        for got in merge("a.ts", base, ours, theirs).into_iter().flatten() {
            assert!(!got.contains("\n\n}"), "{got}");
        }
    }
}

/// So does an empty class added after a class with members that the other side
/// deletes while it adds an empty one at the top. With the sides swapped a
/// conflict will do, but not another order.
#[test]
fn an_empty_class_stays_in_place_when_a_class_with_members_before_it_is_deleted() {
    const F: &str = "function f0() {\n  return 0;\n}";
    const W: &str = "const w0 = 0;";
    const ONE: &str = "class C1 {\n  m1() {\n    return 1;\n  }\n}";
    const TWO: &str = "class C1 {\n  m1() {}\n\n  m2() {}\n}";
    const KEPT: &str = "class K {\n  k() {}\n}";
    const JF: &str = "class F {\n  void f() {}\n}";
    const JC: &str = "class C1 {\n  void m1() {}\n}";
    const RC: &str = "impl A {\n  fn a() {}\n}";
    let [after, top] = ["class E200 {\n}", "class E100 {\n}"];
    let noted = "// note\nclass E200 {\n}";
    // (path, the code that stays, the old class, one after it, one at the top)
    let cases = [
        ("a.ts", F, ONE, after, top),
        ("a.ts", F, TWO, after, top),
        ("a.ts", W, ONE, after, top),
        ("a.ts", KEPT, ONE, after, top),
        ("a.ts", F, ONE, noted, top),
        ("a.js", F, ONE, after, top),
        ("A.java", JF, JC, after, top),
        ("A.cs", JF, JC, after, top),
        ("a.rs", "fn f() {\n  g();\n}", RC, "impl B {\n}", "impl C {\n}"),
    ];
    for (path, kept, old, after, top) in cases {
        // Code after the old class that both sides keep, too.
        for last in [None, Some(kept.replace(['f', 'w'], "z").replace(['F', 'K'], "Z"))] {
            let join = |chunks: &[&str]| {
                let chunks: Vec<&str> = chunks.iter().copied().chain(last.as_deref()).collect();
                file(&chunks)
            };
            let what = format!("{path}, {kept:?}, {old:?}, {after:?}, {last:?}");
            let base = join(&[kept, old]);
            let ours = join(&[kept, old, after]);
            let theirs = join(&[top, kept]);
            let want = join(&[top, kept, after]);
            for merge in [merge, merge_as_git] {
                let [got, swapped] = merge(path, &base, &ours, &theirs);
                assert_eq!(got.as_ref(), Some(&want), "{what}");
                if let Some(swapped) = swapped {
                    assert_eq!(swapped, want, "{what}, swapped");
                }
            }
        }
    }
}

/// The other side edited the class with members too: still a conflict.
#[test]
fn an_edit_of_a_deleted_class_beside_added_empty_ones_conflicts() {
    let f = "function f0() {\n  return 0;\n}";
    let old = "class C1 {\n  m1() {\n    return 1;\n  }\n}";
    for edited in [old.replace("return 1", "return 2"), old.replace("C1", "C1 extends X")] {
        let ours = file(&[f, &edited, "class E200 {\n}"]);
        let theirs = file(&["class E100 {\n}", f]);
        for merge in [merge, merge_as_git] {
            let got = merge("a.ts", &file(&[f, old]), &ours, &theirs);
            assert_eq!(got, [None, None], "{edited}");
        }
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

/// Each side deletes a class, and the one that adds an empty class deletes
/// two: a function the other side added above a function both keep stays above
/// it, or the merge conflicts.
#[test]
fn a_function_stays_above_the_one_it_was_added_above() {
    let class = |n: u8| format!("class C{n} {{\n  m{n}() {{\n    return {n};\n  }}\n}}\n");
    let function = |n: u8| format!("function f{n}() {{\n  return {n};\n}}\n");
    let empty = "class E {\n}\n".to_owned();
    for (export, gap, end) in [
        ("", "\n", "\n"),
        ("export ", "\n", "\n"),
        ("", "", "\n"),
        ("", "\n", ""),
    ] {
        let file = |chunks: &[&String]| {
            let chunks: Vec<_> = chunks.iter().map(|c| format!("{export}{c}")).collect();
            format!("{}{end}", chunks.join(gap).trim_end())
        };
        let (c1, c3, f2, f9) = (class(1), class(3), function(2), function(9));
        let base = file(&[&c1, &f2, &c3]);
        let a = file(&[&f2, &empty]);
        let b = file(&[&c1, &f9, &f2]);
        for (i, got) in merge("a.ts", &base, &a, &b).into_iter().enumerate() {
            // A conflict is right too: git has one here.
            let Some(got) = got else { continue };
            let at = |code: &str| got.find(code).unwrap_or_else(|| panic!("no {code}\n{got}"));
            let (f9, f2, empty) = (at("function f9"), at("function f2"), at("class E"));
            assert!(f9 < f2 && f2 < empty, "order {i}, {export:?}\n{got}");
        }
    }
}

/// One side deletes an empty class and adds another further down, which can
/// pass for the old one, renamed and moved. What the other side added after
/// the old class must not go along with it.
#[test]
fn a_statement_stays_above_the_empty_class_it_was_added_above() {
    let block = "if (x1) {\n  y1();\n}\n";
    for (braces, gap) in [(" {}", "\n"), (" {}", ""), (" {\n}", "\n"), (" {\n}", "")] {
        let class = |n: u8| format!("class E{n}{braces}\n");
        let (e2, e3) = (class(2), class(3));
        let base = [block, &e2, &e3].join(gap);
        let a = [block, &e2, "call101();\n", &class(102)].join(gap);
        let b = [&e3[..], &class(201)].join(gap);
        for (i, got) in merge_as_git("a.ts", &base, &a, &b).into_iter().enumerate() {
            // A conflict is right too: git has one here.
            let Some(got) = got else { continue };
            let at = |code: &str| got.find(code).unwrap_or_else(|| panic!("no {code}\n{got}"));
            let (call, e102) = (at("call101();"), at("class E102"));
            let (e3, e201) = (got.find("class E3"), at("class E201"));
            assert!(call < e102, "order {i}, {braces:?}, {gap:?}\n{got}");
            assert!(e3.map_or(true, |e3| e3 < e201), "order {i}\n{got}");
        }
    }
}

/// A line that stands in several classes says nothing about their order: the
/// one `pass` on its own line that is left is not the one theirs has.
#[test]
fn a_line_that_classes_share_makes_no_conflict() {
    let base = "class E1:\n    pass\n\nclass E2: pass\n\nclass E3: pass\n\nclass E4:\n    pass\n";
    let a = "class E102: pass\n\nclass E1:\n    pass\n\nclass E101:\n    pass\n\n\
             class E2: pass\n\nclass E3: pass\n";
    let b = "class E2: pass\n\nclass E201: pass\n\nclass E3: pass\n\n\
             if x202:\n    y202()\n\nclass E4:\n    pass\n";
    let want = "class E102: pass\n\nclass E101:\n    pass\n\nclass E2: pass\n\n\
                class E201: pass\n\nclass E3: pass\n\nif x202:\n    y202()\n";
    for got in merge_as_git("a.py", base, a, b) {
        assert_eq!(got.as_deref(), Some(want));
    }
}

/// Each side adds a class at the top, and one of them also deletes another
/// class: both added classes stay as written, with the blank line after the
/// first one between them and not before the second one's closing brace.
#[test]
fn a_class_with_members_added_beside_a_delete_stays_whole() {
    let method = |n: u32, head: &str, sig: &str| {
        format!("{head}{n} {{\n  {sig}{n}() {{\n    return {n};\n  }}\n}}")
    };
    // (path, how a class starts, how its method does, whether the merge is
    // clean with the delete in ours and in theirs)
    let cases = [
        ("a.ts", "class C", "m", [true, false]),
        ("a.js", "export class C", "m", [true, false]),
        ("A.java", "class C", "int m", [true, false]),
        ("a.rs", "impl C", "fn m", [true, false]),
    ];
    for (path, head, sig, clean) in cases {
        let [c100, c200, c3] = [100, 200, 3].map(|n| method(n, head, sig));
        let [e1, e2] = [1, 2].map(|n| format!("{head}{n} {{\n}}"));
        for gone in [&e2, &c3] {
            let base = file(&[&e1, gone]);
            let a = file(&[&c100, &e1]);
            let b = file(&[&c200, &e1, gone]);
            let want = [[&c200, &c100], [&c100, &c200]].map(|[x, y]| file(&[x, y, &e1]));
            for (i, got) in merge(path, &base, &a, &b).into_iter().enumerate() {
                let what = format!("{path}, order {i}, without {gone:?}");
                assert_eq!(got.is_some(), clean[i], "{what}: {got:?}");
                if let Some(got) = got {
                    assert!(want.contains(&got), "{what}\n{got}");
                }
            }
        }
    }
}
