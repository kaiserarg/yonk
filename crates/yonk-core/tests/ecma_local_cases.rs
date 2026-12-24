//! One `case` added by both sides to a `switch` inside a function or a method
//! (bead yonk-dmeoz).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const BOTH: &[&str] = &["a.ts", "a.js"];

fn merge(path: &str, texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram).
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, texts) in [
                ("as is", [base, ours, theirs]),
                ("swapped", [base, theirs, ours]),
            ] {
                check(&format!("{path}, {order}, {diff:?}"), merge(path, texts, diff));
            }
        }
    }
}

fn assert_clean(name: &str, paths: &[&str], texts: [&str; 3], want: &str) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, paths: &[&str], texts: [&str; 3], holds: &[&str]) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{name} ({how})");
            for part in holds {
                assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
            }
        }
    });
}

/// `shell` with `$` replaced by four cases, `first` before and `last` after
/// them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = |case: &str| match case {
        "" => String::new(),
        c => format!("    {c}\n"),
    };
    let cases = format!(
        "{}    case 'b': return 1;\n    case 'c': return 2;\n    case 'd': return 3;\n    case 'e': return 4;\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &cases)
}

const N1: &str = "case 'n': return 10;";
const N9: &str = "case 'n': return 90;";

const FUNCTION: &str = "export function f(x) {\n  switch (x) {\n$\n  }\n}\n";

/// Where a `switch` can stand.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    ("method", "class C {\n  m(x) {\n    switch (x) {\n$\n    }\n  }\n}\n"),
    (
        "method between members",
        "class C {\n  a() {\n    return 1;\n  }\n\n  m(x) {\n    switch (x) {\n$\n    }\n  }\n\n  z() {\n    return 2;\n  }\n}\n",
    ),
    ("arrow", "export const f = (x) => {\n  switch (x) {\n$\n  }\n};\n"),
    (
        "nested switch",
        "function f(x, y) {\n  switch (y) {\n    case 'y': return 0;\n    case 'z':\n      switch (x) {\n$\n      }\n  }\n}\n",
    ),
    (
        "test suite",
        "describe('x', () => {\n  const a = (x) => {\n    switch (x) {\n$\n    }\n  };\n  it('y', () => {\n    g(a);\n  });\n});\n",
    ),
];

#[test]
fn the_case_of_the_bead_conflicts() {
    let shell = "export function f(x: string) {\n  switch (x) {\n$\n  }\n}\n";
    let texts = [("", ""), (N1, ""), ("", N9)].map(|(a, b)| fill(shell, a, b));
    let texts = texts.each_ref().map(String::as_str);
    assert_conflict("typed", &["a.ts", "a.tsx"], texts, &[N1, N9]);
}

#[test]
fn one_case_with_two_bodies_conflicts_wherever_the_switch_is() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, N1, "");
        let theirs = fill(shell, "", N9);
        assert_conflict(name, BOTH, [&base, &ours, &theirs], &[N1, N9]);
    }
}

#[test]
fn every_spelling_of_a_case_is_that_case() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        ("case 'n': return 10;", "case \"n\": return 90;"),
        ("case (9): return 10;", "case 9: return 90;"),
        ("case /* c */ 9: return 10;", "case 9: return 90;"),
        ("case A.B: return 10;", "case A . B: return 90;"),
        ("case -1: return 10;", "case -1: return 90;"),
        ("case 'n':", "case 'n': return 90;"),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        assert_conflict(first, BOTH, [&base, &ours, &theirs], &[first, last]);
    }
}

#[test]
fn one_case_with_one_body_is_never_there_twice() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let first = fill(shell, N1, "");
        let last = fill(shell, "", N1);
        each_way(BOTH, [&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(N1).count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("return 4;", "return 5;");
        assert_clean(name, BOTH, [&base, &first, &more], &more);
    }
}

#[test]
fn different_cases_merge_clean() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        for (first, last) in [
            (N1, "case 'p': return 90;"),
            ("case 1: return 10;", "case '1': return 90;"),
            // Each call may give another value.
            ("case f(): return 10;", "case f(): return 90;"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            let want = fill(shell, first, last);
            assert_clean(name, BOTH, [&base, &ours, &theirs], &want);
        }
    }
}

#[test]
fn two_switches_in_one_function_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("  switch (x) {\n$\n  }\n", a, "");
        let b = fill("  switch (y) {\n$\n  }\n", "", b);
        format!("function f(x, y) {{\n{a}{b}}}\n")
    };
    assert_clean(
        "one switch each",
        BOTH,
        [&text("", ""), &text(N1, ""), &text("", N9)],
        &text(N1, N9),
    );
    let text = |a: &str, b: &str| {
        let inner = fill("      switch (y) {\n$\n      }\n", "", b);
        let outer = fill("  switch (x) {\n$\n    case 'z':\n@  }\n", a, "");
        format!(
            "function f(x, y) {{\n{}}}\n",
            outer.replace('@', &inner)
        )
    };
    assert_clean(
        "outer and nested",
        BOTH,
        [&text("", ""), &text(N1, ""), &text("", N9)],
        &text(N1, N9),
    );
}

#[test]
fn a_case_that_an_input_repeats_is_left_alone() {
    let once = fill(FUNCTION, "", "");
    let twice = fill(FUNCTION, N1, N9);
    let edit = |text: &str| text.replace("return 2;", "return 5;");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("switch (x)", "switch  (x)");
    assert_clean(
        "base repeats it",
        BOTH,
        [&twice, &other(&twice), &edit(&twice)],
        &other(&edit(&twice)),
    );
    assert_clean(
        "one side repeats it",
        BOTH,
        [&once, &twice, &edit(&once)],
        &edit(&twice),
    );
}

#[test]
fn a_repeat_in_one_switch_does_not_hide_a_new_one_in_another() {
    let text = |first: &str, last: &str| {
        let y = fill("  switch (y) {\n$\n  }\n", first, last);
        format!("function f(x, y) {{\n  switch (x) {{ case 'n': g(); case 'n': h(); }}\n{y}}}\n")
    };
    assert_conflict(
        "second switch",
        BOTH,
        [&text("", ""), &text(N1, ""), &text("", N9)],
        &[N1, N9],
    );
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    assert_conflict(
        "one place, two bodies",
        BOTH,
        [&base, &fill(FUNCTION, "", N1), &fill(FUNCTION, "", N9)],
        &[N1, N9],
    );
    let changed = |body: &str| base.replace("return 2;", body);
    assert_conflict(
        "one body changed twice",
        BOTH,
        [&base, &changed("return 5;"), &changed("return 6;")],
        &["return 5;", "return 6;"],
    );
}

/// The function's unit is not merged by itself here: a definition moved, or
/// the function shares a line with another one.
#[test]
fn line_merge_fallbacks_are_checked_too() {
    let base = fill(FUNCTION, "", "");
    let ours = fill(FUNCTION, N1, "");
    let theirs = fill(FUNCTION, "", N9);
    let shared = |text: &str| format!("{} export function g() {{}}\n", text.trim_end());
    assert_conflict(
        "shared line",
        BOTH,
        [&shared(&base), &shared(&ours), &shared(&theirs)],
        &[N1, N9],
    );
    let small = "\nexport function h(a) {\n  const t = a + 1;\n  return t * 2;\n}\n";
    assert_conflict(
        "added function",
        BOTH,
        [&base, &format!("{ours}{small}"), &theirs],
        &[N1, N9],
    );
}

/// Where the other side adds a similar definition below, git's line merge can
/// put one case in that new `switch`: clean, with no case repeated.
const PAIRS: &[(&str, &str, &str)] = &[
    (
        "function",
        FUNCTION,
        "\nexport function g(x) {\n  switch (x) {\n$\n  }\n}\n",
    ),
    (
        "method",
        "class C {\n  m(x) {\n    switch (x) {\n$\n    }\n  }\n}\n",
        "\nclass D {\n  m(x) {\n    switch (x) {\n$\n    }\n  }\n}\n",
    ),
];

#[test]
fn a_case_never_moves_to_a_similar_switch_the_other_side_added() {
    for (name, shell, similar) in PAIRS {
        let base = fill(shell, "", "");
        let added = fill(similar, "", "");
        for (one, two) in [(N1, N9), (N1, N1)] {
            let last = fill(shell, "", one);
            let first = fill(shell, two, "");
            for (ours, theirs) in [
                (last.clone(), format!("{first}{added}")),
                (first.clone(), format!("{last}{added}")),
                (last.clone(), format!("{added}\n{first}")),
                (first.clone(), format!("{added}\n{last}")),
            ] {
                assert_conflict(name, BOTH, [&base, &ours, &theirs], &[one, two]);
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

/// A conflict elsewhere in the file doesn't leave the doubled case outside the
/// markers, where taking either side would keep both cases.
#[test]
fn a_conflict_elsewhere_does_not_hide_a_doubled_case() {
    type Place = fn(&str) -> String;
    let alone: Place = |text| text.to_owned();
    // Definitions on one line are merged as one unit.
    let shared: Place = |text| format!("{} export function s() {{}}\n", text.trim_end());
    // Two kinds of definition on one line: git's line merge of the file decides.
    let fallback: Place = |text| format!("const p = 1; export function q() {{}}\n\n{text}");
    let switches = [
        ("alone", alone),
        ("shared line", shared),
        ("line fallback", fallback),
    ];
    let class = |value: &str| {
        format!("\nexport class K {{\n  a() {{\n    return {value};\n  }}\n\n  z() {{\n    return 0;\n  }}\n}}\n")
    };
    let function = |value: &str| format!("\nexport function h() {{\n  return {value};\n}}\n");
    let elsewhere = [
        ("deleted class", [class("1"), String::new(), class("2")]),
        ("edited method", [class("1"), class("2"), class("3")]),
        ("edited function", [function("1"), function("2"), function("3")]),
    ];
    let base = fill(FUNCTION, "", "");
    let first = fill(FUNCTION, "case 'n': return 10;", "");
    let last = fill(FUNCTION, "", "case 'n': return 90;");
    for (switch, place) in switches {
        for (other, [b, o, t]) in &elsewhere {
            let texts = [(&base, b), (&first, o), (&last, t)]
                .map(|(text, rest)| format!("{}{rest}", place(text)));
            each_way(BOTH, texts.each_ref().map(String::as_str), |how, got| {
                let name = format!("{switch}, {other} ({how})");
                let MergeOutcome::Conflict { merged, .. } = got else {
                    panic!("{name} merges clean");
                };
                for ours in [true, false] {
                    let text = take(&merged, ours);
                    assert!(
                        !(text.contains("return 10;") && text.contains("return 90;")),
                        "{name} keeps both cases:\n{merged}"
                    );
                }
            });
        }
    }
}
