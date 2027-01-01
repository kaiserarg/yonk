//! One side deletes every definition of a file and keeps the loose code above
//! them, the other side adds one below that code: the addition stays below it.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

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

const TS_OLD: &str = "class C2 {\n  m2() {\n    x2();\n  }\n}\n";
const TS_NEW: &str = "class C101 {\n  m101() {\n    x101();\n  }\n}\n";
const PY_OLD: &str = "class C2:\n    def m2(self):\n        x2()\n";

/// (path, loose code, deleted definition, added definition)
const CASES: &[(&str, &str, &str, &str)] = &[
    ("a.ts", "call1();\n", TS_OLD, TS_NEW),
    ("a.js", "call1();\n", TS_OLD, TS_NEW),
    ("a.ts", "call1();\ncall2();\n", TS_OLD, TS_NEW),
    ("a.ts", "// note\n", TS_OLD, TS_NEW),
    ("a.ts", "call1();\n", TS_OLD, "class E {\n}\n"),
    (
        "a.ts",
        "call1();\n",
        TS_OLD,
        "function f() {\n  return 1;\n}\n",
    ),
    ("a.ts", "call1();\n", "function g() {\n  y();\n}\n", TS_NEW),
    (
        "a.ts",
        "if (a) {\n  x();\n}\n",
        TS_OLD,
        "function f() {\n  return 1;\n}\n",
    ),
    ("a.ts", "if (a) {\n  x();\n}\n", TS_OLD, TS_NEW),
    (
        "a.py",
        "call1()\n",
        PY_OLD,
        "class C101:\n    def m(self):\n        x()\n",
    ),
    ("a.py", "call1()\n", PY_OLD, "def f():\n    return 1\n"),
    (
        "a.go",
        "package p\n",
        "func g() {\n\ty()\n}\n",
        "func f() {\n\tx()\n}\n",
    ),
];

#[test]
fn an_addition_stays_below_the_code_it_was_added_after() {
    for &(path, loose, old, new) in CASES {
        let base = format!("{loose}\n{old}");
        let want = format!("{loose}\n{new}");
        let between = format!("{loose}\n{new}\n{old}");
        for (i, got) in merge(path, &base, &between, loose).into_iter().enumerate() {
            assert_eq!(got.as_ref(), Some(&want), "{path}, order {i}\n{between}");
        }
        // Below the deleted definition git conflicts, which is fine too.
        let after = format!("{loose}\n{old}\n{new}");
        for (i, got) in merge(path, &base, &after, loose).into_iter().enumerate() {
            let got = got.unwrap_or_else(|| want.clone());
            assert_eq!(got, want, "{path}, order {i}\n{after}");
        }
    }
}

/// The side that deletes the definitions also edits the code above them.
#[test]
fn an_edit_of_the_code_that_is_left_is_kept() {
    let base = format!("call1();\n\n{TS_OLD}");
    let added = format!("call1();\n\n{TS_NEW}\n{TS_OLD}");
    for got in merge("a.ts", &base, &added, "call9();\n") {
        assert_eq!(got, Some(format!("call9();\n\n{TS_NEW}")));
    }
}

/// The code is gone on the side that adds the class: it doesn't come back.
#[test]
fn code_the_other_side_deleted_does_not_come_back() {
    let base = format!("call1();\n\n{TS_OLD}");
    let added = format!("{TS_NEW}\n{TS_OLD}");
    for got in merge("a.ts", &base, &added, "call1();\n")
        .into_iter()
        .flatten()
    {
        assert!(!got.contains("call1();"), "{got}");
    }
}

/// Both sides edit the code above the definitions in different ways.
#[test]
fn rival_edits_of_the_code_that_is_left_conflict() {
    let base = format!("call1();\n\n{TS_OLD}");
    let added = format!("call8();\n\n{TS_NEW}\n{TS_OLD}");
    assert_eq!(merge("a.ts", &base, &added, "call9();\n"), [None, None]);
}

const TS_TOP: &str = "a1();\na2();\n";
const TS_END: &str = "z1();\nz2();\n";

/// The file's pieces, a blank line between each two.
fn file(pieces: &[&str]) -> String {
    pieces.join("\n")
}

/// Only the code below the definitions is left: it stays below them.
#[test]
fn code_from_below_the_definitions_stays_below_an_addition() {
    let base = file(&[TS_TOP, TS_OLD, TS_END]);
    for (other, want) in [
        (file(&[TS_OLD, TS_END]), TS_END.to_owned()),
        (file(&[TS_NEW, TS_OLD, TS_END]), file(&[TS_NEW, TS_END])),
        (
            file(&[TS_TOP, TS_NEW, TS_OLD, TS_END]),
            file(&[TS_NEW, TS_END]),
        ),
    ] {
        for (i, got) in merge("a.ts", &base, &other, TS_END).into_iter().enumerate() {
            let got = got.unwrap_or_else(|| panic!("conflict, order {i}\n{other}"));
            let code = |s: &str| {
                let lines = s.lines().filter(|l| !l.is_empty());
                lines.map(str::to_owned).collect::<Vec<_>>()
            };
            assert_eq!(code(&got), code(&want), "order {i}\n{other}");
        }
    }
}

/// Only the code above the definitions is left, and base has some below too.
#[test]
fn code_from_above_the_definitions_stays_above_an_addition() {
    let base = file(&[TS_TOP, TS_OLD, TS_END]);
    let other = file(&[TS_TOP, TS_NEW, TS_OLD, TS_END]);
    let want = Some(file(&[TS_TOP, TS_NEW]));
    assert_eq!(merge("a.ts", &base, &other, TS_TOP), [want.clone(), want]);
}

/// The code from above and below is left: the other side's class belongs
/// between the two. Any other place is wrong, a conflict as in git is fine.
#[test]
fn an_addition_inside_the_code_that_is_left_goes_between_or_conflicts() {
    let base = file(&[TS_TOP, TS_OLD, TS_END]);
    let other = file(&[TS_TOP, TS_NEW, TS_OLD, TS_END]);
    for left in [file(&[TS_TOP, TS_END]), format!("{TS_TOP}{TS_END}")] {
        for got in merge("a.ts", &base, &other, &left).into_iter().flatten() {
            let code = |s: &str| {
                let lines = s.lines().filter(|l| !l.is_empty());
                lines.map(str::to_owned).collect::<Vec<_>>()
            };
            assert_eq!(code(&got), code(&file(&[TS_TOP, TS_NEW, TS_END])), "{left}");
        }
    }
    // One of its lines is new, so its place can't be checked.
    let left = file(&["a9();\n", TS_END]);
    assert_eq!(merge("a.ts", &base, &other, &left), [None, None]);
}

/// Without an addition, code from both places still merges clean.
#[test]
fn code_from_both_places_is_kept_without_an_addition() {
    let base = file(&[TS_TOP, TS_OLD, TS_END]);
    let left = file(&[TS_TOP, TS_END]);
    let other = file(&["a8();\na2();\n", TS_OLD, TS_END]);
    let want = Some(file(&["a8();\na2();\n", TS_END]));
    assert_eq!(merge("a.ts", &base, &other, &left), [want.clone(), want]);
}

/// Base starts with a definition, and the code between two of them or below
/// the last is all that is left: an addition is never on its wrong side.
#[test]
fn an_addition_is_never_on_the_wrong_side_of_code_between_definitions() {
    let function = |n: u32| format!("function f{n}() {{\n  x{n}();\n}}\n");
    let class = |n: u32| format!("class C{n} {{\n  m{n}() {{\n    x{n}();\n  }}\n}}\n");
    for def in [&function as &dyn Fn(u32) -> String, &class] {
        let (one, two, new) = (def(1), def(2), def(9));
        let base = file(&[&one, TS_TOP, &two, TS_END]);
        for (other, left, above) in [
            (file(&[&new, &one, TS_TOP, &two, TS_END]), TS_TOP, true),
            (file(&[&one, TS_TOP, &new, &two, TS_END]), TS_TOP, false),
            (file(&[&one, TS_TOP, &new, &two, TS_END]), TS_END, true),
            (file(&[&one, TS_TOP, &two, TS_END, &new]), TS_END, false),
        ] {
            for got in merge("a.ts", &base, &other, left).into_iter().flatten() {
                let at = |s: &str| got.find(s).unwrap_or_else(|| panic!("no {s}:\n{got}"));
                let first = left.lines().next().unwrap();
                let name = new.lines().next().unwrap();
                assert_eq!(at(name) < at(first), above, "{other}\n{got}");
            }
        }
    }
}

/// Calls as loose code, and a function with calls as its body.
struct Style {
    path: &'static str,
    calls: fn(&[&str]) -> String,
    function: fn(&str, &[&str]) -> String,
    between: &'static str,
}

const STYLES: &[Style] = &[
    Style {
        path: "a.py",
        calls: |names| names.iter().map(|n| format!("{n}()\n")).collect(),
        function: |name, body| {
            let body: String = body.iter().map(|n| format!("    {n}()\n")).collect();
            format!("def {name}():\n{body}")
        },
        between: "\n\n",
    },
    Style {
        path: "a.ts",
        calls: |names| names.iter().map(|n| format!("{n}();\n")).collect(),
        function: |name, body| {
            let body: String = body.iter().map(|n| format!("  {n}();\n")).collect();
            format!("function {name}() {{\n{body}}}\n")
        },
        between: "\n",
    },
];

/// One side deletes the only function, and the other one takes a line out of
/// it: that line doesn't come back in silence.
#[test]
fn code_taken_out_of_a_deleted_definition_conflicts() {
    const BOTH: &[&str] = &["call1", "call2"];
    const ONE: &[&str] = &["call1"];
    const TWO: &[&str] = &["call2"];
    // (the code that the deleting side keeps, the code at the top of the
    // other side, where that side has `q2()`, whether it keeps the function)
    let cases = [
        (BOTH, ONE, "body", false),
        (BOTH, ONE, "body", true),
        (BOTH, ONE, "below", true),
        (BOTH, ONE, "tight", true),
        (BOTH, ONE, "above", true),
        (BOTH, BOTH, "above", true),
        (ONE, ONE, "body", false),
        (ONE, ONE, "body", true),
        (TWO, BOTH, "above", true),
    ];
    for style in STYLES {
        let (calls, function) = (style.calls, style.function);
        let old = function("f2", &["q2", "r2"]);
        let base = [calls(BOTH), old.clone()].join(style.between);
        for (left, top, place, kept) in cases {
            let (new, line) = (function("g", &["z"]), calls(&["q2"]));
            let mut pieces = vec![calls(top)];
            pieces.extend(match place {
                "body" => vec![function("g", &["z", "q2"])],
                "below" => vec![new, line],
                "tight" => vec![new + &line],
                _ => vec![line, new],
            });
            pieces.extend(kept.then(|| old.clone()));
            let other = pieces.join(style.between);
            let got = merge(style.path, &base, &other, &calls(left));
            assert_eq!(got, [None, None], "{}\n{left:?}\n{other}", style.path);
        }
    }
}

/// Both sides delete the only function, and one of them keeps a line of it as
/// loose code, which the other one deleted.
#[test]
fn a_line_of_a_function_both_sides_delete_conflicts() {
    for style in STYLES {
        let (call, file) = (
            |n| (style.calls)(&[n]),
            |p: &[String]| p.join(style.between),
        );
        let old = (style.function)("f2", &["q2", "r2", "s2"]);
        let base = file(&[call("call1"), call("call2"), old]);
        let takes = file(&[call("q2"), call("call1"), call("call2")]);
        let got = merge(style.path, &base, &call("call1"), &takes);
        assert_eq!(got, [None, None], "{}", style.path);
    }
}

/// A body of only a keyword is no code taken from the deleted class.
#[test]
fn a_bare_keyword_in_both_definitions_is_no_doubt() {
    let base = "call1()\n\n\nclass A:\n    pass\n";
    let other = "call1()\n\n\nclass B:\n    pass\n\n\nclass A:\n    pass\n";
    let want = Some("call1()\n\n\nclass B:\n    pass\n".to_owned());
    assert_eq!(
        merge("a.py", base, other, "call1()\n"),
        [want.clone(), want]
    );
}

/// As above for a deleted class, where the code below it is all that is left.
#[test]
fn code_taken_out_of_a_deleted_class_above_the_code_left_conflicts() {
    for (path, [top, line, end, old, new, with_line], between) in [
        (
            "a.py",
            [
                "call1()\n",
                "q2()\n",
                "end1()\nend2()\n",
                "class F:\n    def m(self):\n        q2()\n        r2()\n",
                "def g():\n    z()\n",
                "def g():\n    z()\n    q2()\n",
            ],
            "\n\n",
        ),
        (
            "a.ts",
            [
                "call1();\n",
                "q2();\n",
                "end1();\nend2();\n",
                "class F {\n  m() {\n    q2();\n    r2();\n  }\n}\n",
                "function g() {\n  z();\n}\n",
                "function g() {\n  z();\n  q2();\n}\n",
            ],
            "\n",
        ),
    ] {
        let base = [top, old, end].join(between);
        for other in [
            vec![top, old, end, line, new],
            vec![top, old, with_line, end],
            vec![top, with_line, end],
        ] {
            let other = other.join(between);
            let got = merge(path, &base, &other, end);
            assert_eq!(got, [None, None], "{path}\n{other}");
        }
    }
}
