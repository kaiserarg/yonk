//! Git's clean line merge can be no valid code although all three versions
//! are: one side unwraps a block, the other moves its closer, and each edit
//! has lines of its own. Whatever path takes git's text, that is a conflict.
use std::path::Path;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, FallbackReason, MergeStrategy};
use yonk_core::parse::parse_entities;
use yonk_core::{Language, MergeOptions, MergeOutcome};

/// `text` with each `(from, to)`, whose `from` it must hold once.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from:?} in:\n{text}");
        text.replace(from, to)
    })
}

fn parses(path: &str, text: &str) -> bool {
    parse_entities(Language::from_path(Path::new(path)).unwrap(), text).is_ok()
}

type Edits<'a> = &'a [(&'a str, &'a str)];

struct Case {
    name: &'static str,
    path: &'static str,
    base: &'static str,
    one: Edits<'static>,
    other: Edits<'static>,
}

/// Each took another path to git's text.
const CASES: &[Case] = &[
    Case {
        name: "a Go const group (the entity merge conflicts)",
        path: "release.go",
        base: "package release\n\nconst (\n\tMajor = 1\n\tMinor = 0\n\tPatch = 0\n)\n",
        one: &[("const (\n", ""), ("Patch = 0\n)\n", "Patch = 0\n")],
        other: &[
            ("Major = 1\n", "Major = 1\n)\n"),
            ("Patch = 0\n)\n", "Patch = 0\n"),
        ],
    },
    Case {
        name: "an if in a Go function (no unit added or moved)",
        path: "f.go",
        base: "package f\n\nfunc f(x bool) {\n\tif x {\n\t\ta()\n\t\tb()\n\t\tc()\n\t}\n}\n",
        one: &[("\tif x {\n", ""), ("c()\n\t}\n", "c()\n")],
        other: &[("\ta()\n", "\ta()\n\t}\n"), ("c()\n\t}\n", "c()\n")],
    },
    Case {
        name: "a top-level if in JavaScript",
        path: "f.js",
        base: "const x = 1;\n\nif (x) {\n  a();\n  b();\n  c();\n}\n",
        one: &[("if (x) {\n", ""), ("c();\n}\n", "c();\n")],
        other: &[("a();\n", "a();\n}\n"), ("c();\n}\n", "c();\n")],
    },
    Case {
        name: "an if in a TypeScript function",
        path: "f.ts",
        base: "function f(x: number) {\n  if (x) {\n    a();\n    b();\n    c();\n  }\n}\n",
        one: &[("  if (x) {\n", ""), ("c();\n  }\n", "c();\n")],
        other: &[("a();\n", "a();\n  }\n"), ("c();\n  }\n", "c();\n")],
    },
    Case {
        name: "an if in a C# method",
        path: "K.cs",
        base: "class K\n{\n    void F(bool x)\n    {\n        if (x) {\n            A();\n            B();\n            C();\n        }\n    }\n}\n",
        one: &[("        if (x) {\n", ""), (" C();\n        }\n", " C();\n")],
        other: &[(" A();\n", " A();\n        }\n"), (" C();\n        }\n", " C();\n")],
    },
    Case {
        name: "an if beside a new Go function (the entity merge's text is rejected)",
        path: "g.go",
        base: "package f\n\nfunc f(x bool) {\n\tif x {\n\t\ta()\n\t\tb()\n\t\tc()\n\t}\n}\n\nfunc g() {\n\ta()\n}\n",
        one: &[
            ("\tif x {\n", ""),
            ("c()\n\t}\n", "c()\n"),
            ("func g() {\n\ta()\n}\n", "func g() {\n\ta()\n}\n\nfunc h() {\n\tb()\n}\n"),
        ],
        other: &[("\t\ta()\n", "\t\ta()\n\t}\n"), ("c()\n\t}\n", "c()\n")],
    },
    Case {
        name: "a Java if",
        path: "K.java",
        base: "class K {\n  void f(boolean x) {\n    if (x) {\n      a();\n      b();\n      c();\n    }\n  }\n}\n",
        one: &[("    if (x) {\n", ""), ("c();\n    }\n", "c();\n")],
        other: &[("a();\n", "a();\n    }\n"), ("c();\n    }\n", "c();\n")],
    },
    Case {
        name: "a Rust module",
        path: "m.rs",
        base: "mod m {\n    fn a() {}\n    fn b() {}\n    fn c() {}\n}\n",
        one: &[("mod m {\n", ""), ("c() {}\n}\n", "c() {}\n")],
        other: &[("a() {}\n", "a() {}\n}\n"), ("c() {}\n}\n", "c() {}\n")],
    },
    Case {
        name: "a Python function that each side leaves one statement",
        path: "f.py",
        base: "def f():\n    # one\n    a = 1\n    # two\n    # three\n    b = 2\n\n\ndef g():\n    return 1\n",
        one: &[("    a = 1\n", "")],
        other: &[("    b = 2\n", "")],
    },
];

fn git(base: &str, ours: &str, theirs: &str) -> String {
    let opts = yonk_core::line::MergeOptions {
        diff_algorithm: DiffAlgorithm::Myers,
        ..Default::default()
    };
    let m = merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts);
    assert!(m.is_clean(), "git must merge it cleanly:\n{}", m.text);
    m.text
}

/// What taking ours, or theirs, in every conflict gives.
fn picks(merged: &str) -> [String; 2] {
    let mut picks = [String::new(), String::new()];
    let mut part = ' ';
    for line in merged.split_inclusive('\n') {
        match line.get(..7) {
            Some("<<<<<<<") => part = '<',
            Some("|||||||") => part = '|',
            Some("=======") => part = '=',
            Some(">>>>>>>") => part = ' ',
            _ => {
                if matches!(part, ' ' | '<') {
                    picks[0].push_str(line);
                }
                if matches!(part, ' ' | '=') {
                    picks[1].push_str(line);
                }
            }
        }
    }
    picks
}

#[test]
fn git_text_that_does_not_parse_is_a_conflict() {
    let mut wrong = Vec::new();
    for c in CASES {
        let (one, other) = (edit(c.base, c.one), edit(c.base, c.other));
        for text in [c.base, &one, &other] {
            assert!(parses(c.path, text), "{}: does not parse:\n{text}", c.name);
        }
        for [ours, theirs] in [[&one, &other], [&other, &one]] {
            let text = git(c.base, ours, theirs);
            // tree-sitter takes a Python `def` without a body.
            assert!(c.path == "f.py" || !parses(c.path, &text), "{}", c.name);
            for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff_algorithm;
                let path = Path::new(c.path);
                let r = merge_files_report(path, c.base, ours, theirs, &opts).unwrap();
                let MergeOutcome::Conflict { merged, .. } = &r.outcome else {
                    wrong.push((c.name, r.strategy));
                    continue;
                };
                assert!(r.refused_clean, "{}: {r:?}", c.name);
                assert_eq!(r.line_conflicts, Some(0), "{}", c.name);
                for pick in picks(merged) {
                    assert!(parses(c.path, &pick), "{}: a pick:\n{pick}", c.name);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "clean: {wrong:#?}");
}

/// One side unwraps the block and the other adds code below it: git's text
/// is right.
#[test]
fn git_text_that_parses_stays() {
    for (path, added) in [
        ("f.go", "\nfunc z() {}\n"),
        ("f.ts", "\nfunction z() {}\n"),
        ("K.java", "\nclass Z {}\n"),
    ] {
        let c = CASES.iter().find(|c| c.path == path).unwrap();
        let (ours, theirs) = (edit(c.base, c.one), format!("{}{added}", c.base));
        let opts = MergeOptions::default();
        let r = merge_files_report(Path::new(c.path), c.base, &ours, &theirs, &opts).unwrap();
        let want = format!("{ours}{added}");
        assert_eq!(r.outcome, MergeOutcome::Clean(want), "{}", c.name);
    }
}

/// A version that is no valid code itself keeps git's text, as before.
#[test]
fn a_version_with_an_error_keeps_gits_text() {
    let c = &CASES[1];
    let base = format!("{}\nfunc broken( {{\n", c.base);
    let (ours, theirs) = (edit(&base, c.one), edit(&base, c.other));
    let opts = MergeOptions::default();
    let r = merge_files_report(Path::new(c.path), &base, &ours, &theirs, &opts).unwrap();
    assert_eq!(r.outcome, MergeOutcome::Clean(git(&base, &ours, &theirs)));
    assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::ParseError));
}
