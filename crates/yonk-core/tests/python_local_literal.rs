//! One key added by both sides to a Python dict, or one keyword argument to a
//! call, inside a function, a method or a class field (bead yonk-kzrpo).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.py"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, texts) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            check(&format!("{order}, {diff:?}"), merge(texts, diff));
        }
    }
}

fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3], holds: &[&str]) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{name} ({how})");
            for part in holds {
                assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
            }
        }
    });
}

/// A dict or a call: its entries are written differently.
#[derive(Clone, Copy, Debug)]
enum Style {
    Dict,
    Call,
}
use Style::{Call, Dict};

const STYLES: [Style; 2] = [Dict, Call];

impl Style {
    fn entry(self, key: &str, value: &str) -> String {
        match self {
            Dict => format!("\"{key}\": \"{value}\""),
            Call => format!("{key}=\"{value}\""),
        }
    }

    /// `shell` with its literal, `<` to `>`, in this style, and `$` replaced
    /// by four entries, `first` before and `last` after them.
    fn fill(self, shell: &str, first: &str, last: &str) -> String {
        let (open, close) = match self {
            Dict => ("{", "}"),
            Call => ("g(", ")"),
        };
        let mut entries = String::new();
        let four = [("b", "b2"), ("c", "c3"), ("d", "d4"), ("e", "e5")];
        let four = four.map(|(key, value)| self.entry(key, value));
        for entry in [first]
            .into_iter()
            .chain(four.iter().map(String::as_str))
            .chain([last])
            .filter(|e| !e.is_empty())
        {
            entries.push_str(&format!("            {entry},\n"));
        }
        shell
            .replace('<', open)
            .replace('>', close)
            .replace("$\n", &entries)
    }
}

const FUNCTION: &str = "def f():\n    return <\n$\n    >\n";

/// Where a literal can stand.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    ("async function", "async def f():\n    return <\n$\n    >\n"),
    ("method", "class C:\n    def m(self):\n        return <\n$\n        >\n"),
    (
        "decorated method",
        "class C:\n    a = 1\n\n    @dec\n    def m(self):\n        return <\n$\n        >\n\n    def z(self):\n        return 2\n",
    ),
    ("class field", "class C:\n    m = <\n$\n    >\n"),
    (
        "field between members",
        "class C:\n    def a(self):\n        return 1\n\n    m = <\n$\n    >\n\n    def z(self):\n        return 2\n",
    ),
    ("nested", "def f():\n    return {\n        \"a\": 1,\n        \"in\": <\n$\n        >,\n        \"z\": 2,\n    }\n"),
    ("argument", "def f():\n    h(1, <\n$\n    >)\n"),
    ("argument at top level", "x = h(<\n$\n>)\n"),
    ("call at top level", "h(<\n$\n>)\n"),
];

fn each_shell(mut check: impl FnMut(&str, Style, &str)) {
    for (name, shell) in SHELLS {
        for style in STYLES {
            check(&format!("{name}, {style:?}"), style, shell);
        }
    }
}

#[test]
fn one_key_with_two_values_conflicts_wherever_the_literal_is() {
    each_shell(|name, style, shell| {
        let base = style.fill(shell, "", "");
        let ours = style.fill(shell, &style.entry("n", "n1"), "");
        let theirs = style.fill(shell, "", &style.entry("n", "n9"));
        assert_conflict(name, [&base, &ours, &theirs], &["n1", "n9"]);
    });
}

#[test]
fn every_spelling_of_a_key_is_that_key() {
    let base = Dict.fill(FUNCTION, "", "");
    for (first, last) in [
        ("'n': 11", "\"n\": 99"),
        ("1: 11", "1: 99"),
        ("True: 11", "1: 99"),
        ("None: 11", "None: 99"),
    ] {
        let ours = Dict.fill(FUNCTION, first, "");
        let theirs = Dict.fill(FUNCTION, "", last);
        assert_conflict(first, [&base, &ours, &theirs], &[first, last]);
    }
}

#[test]
fn one_key_with_one_value_is_never_there_twice() {
    each_shell(|name, style, shell| {
        let n = style.entry("n", "n1");
        let base = style.fill(shell, "", "");
        let first = style.fill(shell, &n, "");
        let last = style.fill(shell, "", &n);
        each_way([&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(&n).count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("e5", "e6");
        assert_clean(name, [&base, &first, &more], &more);
    });
}

#[test]
fn different_keys_merge_clean() {
    each_shell(|name, style, shell| {
        let (n, p) = (style.entry("n", "n1"), style.entry("p", "p9"));
        let base = style.fill(shell, "", "");
        let ours = style.fill(shell, &n, "");
        let theirs = style.fill(shell, "", &p);
        assert_clean(name, [&base, &ours, &theirs], &style.fill(shell, &n, &p));
    });
}

#[test]
fn two_literals_in_one_function_are_not_mixed_up() {
    for style in STYLES {
        let text = |a: &str, b: &str| {
            let a = style.fill("    x = <\n$\n    >\n", a, "");
            let b = style.fill("    y = <\n$\n    >\n", "", b);
            format!("def f():\n{a}{b}    return [x, y]\n")
        };
        let (n, m) = (style.entry("n", "n1"), style.entry("n", "n9"));
        assert_clean(
            &format!("{style:?}"),
            [&text("", ""), &text(&n, ""), &text("", &m)],
            &text(&n, &m),
        );
    }
}

#[test]
fn spreads_unclear_keys_and_different_constants_are_not_one_key() {
    for (style, first, last) in [
        (Dict, "**a", "**a"),
        (Dict, "K: 1", "K: 9"),
        (Dict, "Color.RED: 1", "Color.RED: 9"),
        (Dict, "f\"{x}\": 1", "f\"{x}\": 9"),
        (Dict, "k(): 1", "k(): 9"),
        (Dict, "\"1\": 1", "1: 9"),
        (Dict, "\"n\": 1", "b\"n\": 9"),
        (Call, "**a", "**a"),
    ] {
        let base = style.fill(FUNCTION, "", "");
        let ours = style.fill(FUNCTION, first, "");
        let theirs = style.fill(FUNCTION, "", last);
        let want = style.fill(FUNCTION, first, last);
        assert_clean(first, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn a_key_that_an_input_repeats_is_left_alone() {
    for style in STYLES {
        let once = style.fill(FUNCTION, "", "");
        let twice = style.fill(FUNCTION, &style.entry("n", "n1"), &style.entry("n", "n9"));
        let edit = |text: &str| text.replace("c3", "c4");
        // Both sides change the function, so its result is looked at.
        let other = |text: &str| text.replace("return ", "return  ");
        assert_clean(
            &format!("base repeats it, {style:?}"),
            [&twice, &other(&twice), &edit(&twice)],
            &other(&edit(&twice)),
        );
        assert_clean(
            &format!("one side repeats it, {style:?}"),
            [&once, &twice, &edit(&once)],
            &edit(&twice),
        );
    }
}

#[test]
fn what_conflicted_before_still_does() {
    for style in STYLES {
        let base = style.fill(FUNCTION, "", "");
        let at = |value: &str| style.fill(FUNCTION, "", &style.entry("n", value));
        assert_conflict(
            &format!("one place, two values, {style:?}"),
            [&base, &at("n1"), &at("n9")],
            &["n1", "n9"],
        );
        let changed = |value: &str| base.replace("c3", value);
        assert_conflict(
            &format!("one entry changed twice, {style:?}"),
            [&base, &changed("c4"), &changed("c5")],
            &["c4", "c5"],
        );
    }
}

/// Where the other side adds a similar definition below, git's line merge can
/// put one entry in that new literal: clean, with no key repeated.
#[test]
fn an_entry_never_moves_to_a_similar_literal_the_other_side_added() {
    let pairs = [
        ("function", FUNCTION, "\n\ndef g2():\n    return <\n$\n    >\n"),
        (
            "method",
            "class C:\n    def m(self):\n        return <\n$\n        >\n",
            "\n\nclass D:\n    def m(self):\n        return <\n$\n        >\n",
        ),
    ];
    for (name, shell, similar) in pairs {
        for style in STYLES {
            let base = style.fill(shell, "", "");
            let added = style.fill(similar, "", "");
            for (one, two) in [("n1", "n9"), ("n1", "n1")] {
                let (one, two) = (style.entry("n", one), style.entry("n", two));
                let last = style.fill(shell, "", &one);
                let first = style.fill(shell, &two, "");
                for (ours, theirs) in [
                    (&last, format!("{first}{added}")),
                    (&first, format!("{last}{added}")),
                    (&last, format!("{added}\n\n{first}")),
                    (&first, format!("{added}\n\n{last}")),
                ] {
                    let name = format!("{name}, {style:?}");
                    assert_conflict(&name, [&base, ours, &theirs], &[&one, &two]);
                }
            }
        }
    }
}

/// `merged` with one side taken in every conflict block.
fn take(merged: &str, ours: bool) -> String {
    let mut out = String::new();
    // 0 outside a block, 1 in ours, 2 in base, 3 in theirs.
    let mut part = 0;
    for line in merged.split_inclusive('\n') {
        match line.get(..7) {
            Some("<<<<<<<") => part = 1,
            Some("|||||||") => part = 2,
            Some("=======") => part = 3,
            Some(">>>>>>>") => part = 0,
            _ if part == 0 || part == if ours { 1 } else { 3 } => out.push_str(line),
            _ => {}
        }
    }
    out
}

/// A conflict elsewhere in the file doesn't leave the doubled key outside the
/// markers, where taking either side would keep both entries.
#[test]
fn a_conflict_elsewhere_does_not_hide_a_doubled_key() {
    let class = |value: &str| {
        format!("\n\nclass K:\n    def a(self):\n        return {value}\n\n    def z(self):\n        return 0\n")
    };
    let function = |value: &str| format!("\n\ndef h():\n    return {value}\n");
    let elsewhere = [
        ("deleted class", [class("1"), String::new(), class("2")]),
        ("edited method", [class("1"), class("2"), class("3")]),
        ("edited function", [function("1"), function("2"), function("3")]),
    ];
    for style in STYLES {
        let base = style.fill(FUNCTION, "", "");
        let first = style.fill(FUNCTION, &style.entry("n", "n1"), "");
        let last = style.fill(FUNCTION, "", &style.entry("n", "n9"));
        for (other, [b, o, t]) in &elsewhere {
            let texts = [(&base, b), (&first, o), (&last, t)].map(|(a, z)| format!("{a}{z}"));
            each_way(texts.each_ref().map(String::as_str), |how, got| {
                let name = format!("{style:?}, {other} ({how})");
                let MergeOutcome::Conflict { merged, .. } = got else {
                    panic!("{name} merges clean");
                };
                for ours in [true, false] {
                    let text = take(&merged, ours);
                    assert!(
                        !(text.contains("n1") && text.contains("n9")),
                        "{name} keeps both entries:\n{merged}"
                    );
                }
            });
        }
    }
}
