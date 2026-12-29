//! One key added by both sides to a Go map or struct literal inside a
//! function or a method (bead yonk-7c8so).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.go"), base, ours, theirs, &opts).expect("merge never errors")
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

/// `shell` with the line `$` replaced by `entries` and with `first` before
/// and `last` after them.
fn fill_with(shell: &str, entries: [&str; 4], first: &str, last: &str) -> String {
    let lines: String = std::iter::once(first)
        .chain(entries)
        .chain([last])
        .filter(|e| !e.is_empty())
        .map(|e| format!("\t\t{e},\n"))
        .collect();
    shell.replace("$\n", &lines)
}

/// [`fill_with`] for a map with string keys.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let entries = ["\"b\": 2", "\"c\": 3", "\"d\": 4", "\"e\": 5"];
    fill_with(shell, entries, first, last)
}

/// [`fill_with`] for a struct.
fn fill_struct(shell: &str, first: &str, last: &str) -> String {
    fill_with(shell, ["B: 2", "C: 3", "D: 4", "E: 5"], first, last)
}

const FUNCTION: &str =
    "package a\n\nfunc F() map[string]int {\n\treturn map[string]int{\n$\n\t}\n}\n";

/// Where a literal can stand; `@` is its type.
const SHELLS: &[(&str, &str)] = &[
    ("return", "package a\n\nfunc F() any {\n\treturn @{\n$\n\t}\n}\n"),
    ("short declaration", "package a\n\nfunc F() {\n\tx := @{\n$\n\t}\n\tg(x)\n}\n"),
    ("call argument", "package a\n\nfunc F() {\n\tg(1, @{\n$\n\t})\n}\n"),
    ("method", "package a\n\ntype R struct{}\n\nfunc (r *R) M() any {\n\treturn @{\n$\n\t}\n}\n"),
    ("closure", "package a\n\nfunc F() {\n\tg(func() any {\n\t\treturn @{\n$\n\t\t}\n\t})\n}\n"),
    ("nested", "package a\n\nfunc F() any {\n\treturn W{\n\t\tA: 1,\n\t\tIn: @{\n$\n\t\t},\n\t\tZ: 2,\n\t}\n}\n"),
];

/// Types with fields, as written before the braces that hold them.
const STRUCTS: &[&str] = &["T", "&T", "pkg.T", "&pkg.T"];

/// Every shell with every kind of literal: a name, the shell, how to fill it,
/// and the entries `n: 1`, `n: 9` and `p: 9` in its spelling.
type Fill = fn(&str, &str, &str) -> String;
fn literals() -> Vec<(String, String, Fill, [&'static str; 3])> {
    let mut out = Vec::new();
    for (name, shell) in SHELLS {
        out.push((
            format!("{name}, map"),
            shell.replace('@', "map[string]int"),
            fill as Fill,
            ["\"n\": 1", "\"n\": 9", "\"p\": 9"],
        ));
        for ty in STRUCTS {
            out.push((
                format!("{name}, {ty}"),
                shell.replace('@', ty),
                fill_struct as Fill,
                ["N: 1", "N: 9", "P: 9"],
            ));
        }
    }
    out.push((
        "elided type".to_owned(),
        "package a\n\nfunc F() []T {\n\treturn []T{{\n$\n\t}}\n}\n".to_owned(),
        fill_struct,
        ["N: 1", "N: 9", "P: 9"],
    ));
    out
}

#[test]
fn the_case_of_the_bead_conflicts() {
    let text = |first: &str, last: &str| {
        format!(
            "package a\n\nfunc F() map[string]int {{\n\treturn map[string]int{{\n{first}\t\t\"b\": 2,\n\t\t\"c\": 3,\n\t\t\"d\": 4,\n\t\t\"e\": 5,\n{last}\t}}\n}}\n"
        )
    };
    assert_conflict(
        "bead",
        [
            &text("", ""),
            &text("\t\t\"n\": 1,\n", ""),
            &text("", "\t\t\"n\": 9,\n"),
        ],
        &["\"n\": 1", "\"n\": 9"],
    );
}

#[test]
fn one_key_with_two_values_conflicts_wherever_the_literal_is() {
    for (name, shell, fill, [one, two, _]) in literals() {
        let texts = [
            fill(&shell, "", ""),
            fill(&shell, one, ""),
            fill(&shell, "", two),
        ];
        assert_conflict(&name, texts.each_ref().map(String::as_str), &[one, two]);
    }
}

#[test]
fn a_raw_string_is_the_same_key() {
    let (one, two) = ("\"n\": 1", "`n`: 9");
    assert_conflict(
        "raw string",
        [
            &fill(FUNCTION, "", ""),
            &fill(FUNCTION, one, ""),
            &fill(FUNCTION, "", two),
        ],
        &[one, two],
    );
}

#[test]
fn one_key_with_one_value_is_never_there_twice() {
    for (name, shell, fill, [one, ..]) in literals() {
        let base = fill(&shell, "", "");
        let first = fill(&shell, one, "");
        let last = fill(&shell, "", one);
        each_way([&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(one).count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace(": 5", ": 6");
        assert_clean(&name, [&base, &first, &more], &more);
    }
}

#[test]
fn different_keys_merge_clean() {
    for (name, shell, fill, [one, _, other]) in literals() {
        let texts = [
            fill(&shell, "", ""),
            fill(&shell, one, ""),
            fill(&shell, "", other),
        ];
        let want = fill(&shell, one, other);
        assert_clean(&name, texts.each_ref().map(String::as_str), &want);
    }
}

#[test]
fn two_literals_in_one_function_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("\tx := map[string]int{\n$\n\t}\n", a, "");
        let b = fill("\ty := map[string]int{\n$\n\t}\n", "", b);
        format!("package a\n\nfunc F() {{\n{a}{b}\tg(x, y)\n}}\n")
    };
    let (n, m) = ("\"n\": 1", "\"n\": 9");
    assert_clean(
        "one literal each",
        [&text("", ""), &text(n, ""), &text("", m)],
        &text(n, m),
    );
}

#[test]
fn keys_that_may_differ_are_not_one_key() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        ("f(): 1", "f(): 9"),
        ("a[i]: 1", "a[i]: 9"),
        ("k: 1", "k: 9"),
        ("a.K: 1", "a.K: 9"),
        ("\"n\": 1", "n: 9"),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        let want = fill(FUNCTION, first, last);
        assert_clean(first, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn a_key_that_an_input_repeats_is_left_alone() {
    let once = fill(FUNCTION, "", "");
    let twice = fill(FUNCTION, "\"n\": 1", "\"n\": 9");
    let edit = |text: &str| text.replace("\"c\": 3", "\"c\": 4");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("return map", "return  map");
    assert_clean(
        "base repeats it",
        [&twice, &other(&twice), &edit(&twice)],
        &other(&edit(&twice)),
    );
    assert_clean(
        "one side repeats it",
        [&once, &twice, &edit(&once)],
        &edit(&twice),
    );
}

#[test]
fn a_repeat_in_one_literal_does_not_hide_a_new_one_in_another() {
    let text = |first: &str, last: &str| {
        let y = fill("\ty := map[string]int{\n$\n\t}\n", first, last);
        format!("package a\n\nfunc F() {{\n\tx := map[string]int{{\"n\": 7, \"n\": 8}}\n{y}\tg(x, y)\n}}\n")
    };
    let (one, two) = ("\"n\": 1", "\"n\": 9");
    assert_conflict(
        "second literal",
        [&text("", ""), &text(one, ""), &text("", two)],
        &[one, two],
    );
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    let (one, two) = ("\"n\": 1", "\"n\": 9");
    assert_conflict(
        "one place, two values",
        [&base, &fill(FUNCTION, "", one), &fill(FUNCTION, "", two)],
        &[one, two],
    );
    let changed = |value: &str| base.replace("\"c\": 3", value);
    let (one, two) = ("\"c\": 6", "\"c\": 7");
    assert_conflict(
        "one entry changed twice",
        [&base, &changed(one), &changed(two)],
        &[one, two],
    );
}

/// The function's unit is not merged by itself here: it shares a line with
/// another one, or a similar function was added.
#[test]
fn line_merge_fallbacks_are_checked_too() {
    let (one, two) = ("\"n\": 1", "\"n\": 9");
    let base = fill(FUNCTION, "", "");
    let first = fill(FUNCTION, one, "");
    let last = fill(FUNCTION, "", two);
    let shared = |text: &str| format!("{}; func g() {{}}\n", text.trim_end());
    assert_conflict(
        "shared line",
        [&shared(&base), &shared(&first), &shared(&last)],
        &[one, two],
    );
    let similar = base
        .replace("package a\n", "")
        .replace("func F()", "func G()");
    for (ours, theirs) in [(&first, &last), (&last, &first)] {
        assert_conflict(
            "similar function added",
            [&base, ours, &format!("{theirs}{similar}")],
            &[one, two],
        );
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
    let (one, two) = ("\"n\": 1", "\"n\": 9");
    type Place = fn(&str) -> String;
    let alone: Place = |text| text.to_owned();
    let shared: Place = |text| format!("{}; func s() {{}}\n", text.trim_end());
    let places: [(&str, Place); 2] = [("alone", alone), ("shared", shared)];
    let function = |value: &str| format!("\nfunc H() int {{\n\treturn {value}\n}}\n");
    let elsewhere = [
        ("edited", [function("10"), function("20"), function("30")]),
        ("deleted", [function("10"), String::new(), function("20")]),
    ];
    for (place, put) in places {
        for (other, [b, o, t]) in &elsewhere {
            let texts = [
                (fill(FUNCTION, "", ""), b),
                (fill(FUNCTION, one, ""), o),
                (fill(FUNCTION, "", two), t),
            ]
            .map(|(text, rest)| format!("{}{rest}", put(&text)));
            each_way(texts.each_ref().map(String::as_str), |how, got| {
                let name = format!("{place}, {other} ({how})");
                let MergeOutcome::Conflict { merged, .. } = got else {
                    panic!("{name} merges clean");
                };
                for ours in [true, false] {
                    let text = take(&merged, ours);
                    assert!(
                        !(text.contains(one) && text.contains(two)),
                        "{name} keeps both entries:\n{merged}"
                    );
                }
            });
        }
    }
}
