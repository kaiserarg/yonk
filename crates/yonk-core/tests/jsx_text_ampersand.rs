//! TSX and JSX files with a bare `&` in JSX text, which tree-sitter rejects
//! and TypeScript and Babel accept, merge function by function (bead
//! yonk-cw5k9.52).

use std::path::Path;
use yonk_core::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, as `.tsx`, `.jsx` and `.js`.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeReport)) {
    for path in ["a.tsx", "a.jsx", "a.js"] {
        for (order, ours, theirs) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
            let opts = MergeOptions::default();
            let report = merge_files_report(Path::new(path), base, ours, theirs, &opts)
                .expect("merge never errors");
            check(&format!("{path}, {order}"), report);
        }
    }
}

/// A clean merge by function that gives `want`, never a line merge.
fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| {
        assert!(
            matches!(
                got.strategy,
                MergeStrategy::Entity | MergeStrategy::GitIdentical
            ),
            "{name} ({how}): {:?}",
            got.strategy
        );
        match got.outcome {
            MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
            MergeOutcome::Conflict { merged, .. } => {
                panic!("{name} ({how}) conflicts:\n{merged}")
            }
        }
    });
}

fn function(name: &str, text: &str) -> String {
    format!("export function {name}() {{\n  return <p>{text}</p>;\n}}\n")
}

/// Two components; `text` is in the first, `n` in the second.
fn file(text: &str, n: u32) -> String {
    let other = format!("function Other() {{\n  return <i>{{{n}}} R&D</i>;\n}}\n");
    format!("{}\n{other}", function("A", text))
}

/// Texts with a bare `&`.
const TEXTS: &[&str] = &[
    "Models & prices",
    "a & b & c",
    "a && b",
    "R&D",
    "& first",
    "last &",
    "&",
    "\n    a & b\n    c & d\n  ",
    "a &amp; b & c",
    "a &nbsp b",
    "é & 漢",
    "a & {x} & b",
    "a & <b>c & d</b> & e",
    "a & b {x & y} {x && y}",
    "{x && <b>c & d</b>} & {y}",
];

/// Line by line, two functions added at one place conflict.
#[test]
fn each_side_adds_a_function() {
    for text in TEXTS {
        let base = file(text, 1);
        let add = |names: &[&str]| {
            let mut out = base.clone();
            for name in names {
                out += &format!("\n{}", function(name, text));
            }
            out
        };
        let (ours, theirs) = (add(&["Ours"]), add(&["Theirs"]));
        each_way([&base, &ours, &theirs], |how, got| {
            assert_eq!(got.strategy, MergeStrategy::Entity, "{text} ({how})");
            let MergeOutcome::Clean(merged) = got.outcome else {
                panic!("{text} ({how}) conflicts");
            };
            let either = [add(&["Ours", "Theirs"]), add(&["Theirs", "Ours"])];
            assert!(either.contains(&merged), "{text} ({how}):\n{merged}");
        });
    }
}

#[test]
fn an_edit_around_the_ampersand_is_never_lost() {
    for (from, to) in [
        ("a & b", "a & b c"),
        ("a & b", "z a & b"),
        ("a & b", "a & c"),
        ("a & b", "a &  b"),
        ("a & b", "a & b & c"),
        ("a & b", "a && b"),
        ("a & b", "a &amp; b"),
        ("a & b", "a and b"),
        ("a & b", "a  b"),
        // The letter that stands for `&` in the second parse.
        ("a & b", "a x b"),
        ("a & x", "a x &"),
        ("a & b", "&"),
        ("a & b", ""),
        ("a & b", "a & {b}"),
        ("a & b", "a & <b>b</b>"),
        ("&", "x"),
    ] {
        for (from, to) in [(from, to), (to, from)] {
            assert_clean(
                &format!("{from} -> {to}"),
                [&file(from, 1), &file(to, 1), &file(from, 2)],
                &file(to, 2),
            );
        }
    }
}

/// The edit is kept too when the other side moves the function.
#[test]
fn an_edit_survives_a_move_by_the_other_side() {
    let parts = |text: &str| [function("A", text), function("B", "b & c"), function("C", "c")];
    for to in ["a x b", "a &amp; b", "a b", "a & b & c"] {
        let [a, b, c] = parts("a & b");
        let edited = function("A", to);
        assert_clean(
            to,
            [
                &format!("{a}\n{b}\n{c}"),
                &format!("{edited}\n{b}\n{c}"),
                &format!("{b}\n{c}\n{a}"),
            ],
            &format!("{b}\n{c}\n{edited}"),
        );
    }
}

#[test]
fn two_edits_of_one_text_conflict() {
    for (ours, theirs) in [
        ("a & c", "a & d"),
        ("a x b", "a &amp; b"),
        ("a x b", "a y b"),
        ("a && b", "a b"),
    ] {
        let texts = [&*file("a & b", 1), &*file(ours, 1), &*file(theirs, 1)];
        each_way(texts, |how, got| match got.outcome {
            MergeOutcome::Clean(text) => panic!("{ours} / {theirs} ({how}) is clean:\n{text}"),
            MergeOutcome::Conflict { merged, .. } => {
                for side in [ours, theirs] {
                    let line = format!("<p>{side}</p>");
                    assert!(merged.contains(&line), "{ours} / {theirs} ({how})\n{merged}");
                }
            }
        });
    }
}

/// `&` in code is code, with or without one in text.
#[test]
fn code_with_ampersands_merges_as_before() {
    let code = |text: &str, n: u32| {
        format!(
            "const mask = a & {n} && c;\n\n{}\nexport function B() {{\n  return <p>{{a & b}} {{a && <b>c</b>}} &amp;</p>;\n}}\n",
            function("A", text)
        )
    };
    for (from, to) in [("a", "b"), ("a & b", "a & c")] {
        assert_clean(
            from,
            [&code(from, 1), &code(to, 1), &code(from, 2)],
            &code(to, 2),
        );
    }
}

/// A file with a real error is merged by line, exactly as other text is.
#[test]
fn a_broken_file_falls_back_to_lines() {
    for text in ["a", "a & b", "a & b & c"] {
        for broken in [
            "function f() {\n  return 1;\n",
            "const x = <b>c;\n",
            "const x = a & ;\n",
            "const x = <b>{a & }</b>;\n",
            "const x = <b>c } d</b>;\n",
        ] {
            let whole = |text: &str, n: u32| format!("{}\n{broken}", file(text, n));
            let edited = format!("{text} more");
            // Broken in every version, or in one.
            for base in [whole(text, 1), file(text, 1)] {
                let ours = whole(&edited, 1);
                let theirs = base.replace("{1}", "{2}");
                let opts = MergeOptions::default();
                each_way([&base, &ours, &theirs], |how, got| {
                    let name = format!("{text}, {broken} ({how})");
                    let line = MergeStrategy::Line(FallbackReason::ParseError);
                    assert_eq!(got.strategy, line, "{name}");
                    let (a, b) = match how.ends_with("as is") {
                        true => (&ours, &theirs),
                        false => (&theirs, &ours),
                    };
                    let lines = merge_files_report(Path::new("a.txt"), &base, a, b, &opts);
                    assert_eq!(got.outcome, lines.unwrap().outcome, "{name}");
                });
            }
        }
    }
}
