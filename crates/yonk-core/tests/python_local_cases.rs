//! One `case` added by both sides to a Python `match` (bead yonk-afzkp).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const BOTH: &[&str] = &["a.py", "a.pyi"];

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

/// `shell` with its `$` line replaced by four cases, `first` before and `last`
/// after them, at the indent of the `$`.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = shell.lines().find(|l| l.trim() == "$").expect("a $ line");
    let indent = line.trim_end_matches('$');
    let four = "case 'b':\n    return 1\ncase 'c':\n    return 2\ncase 'd':\n    return 3\ncase 'e':\n    return 4";
    let cases: String = [first, four, last]
        .iter()
        .flat_map(|part| part.lines())
        .map(|l| format!("{indent}{l}\n"))
        .collect();
    shell.replacen(&format!("{line}\n"), &cases, 1)
}

const N1: &str = "case 'n':\n    return 10";
const N9: &str = "case 'n':\n    return 90";
/// What tells the two apart at any indent.
const BODIES: &[&str] = &["return 10", "return 90"];

const FUNCTION: &str = "def f(x):\n    match x:\n        $\n";

/// Where a `match` can stand.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    (
        "method",
        "class C:\n    def m(self, x):\n        match x:\n            $\n",
    ),
    (
        "method between members",
        "class C:\n    def a(self):\n        return 0\n\n    def m(self, x):\n        match x:\n            $\n\n    def z(self):\n        return 5\n",
    ),
    (
        "decorated method",
        "class C:\n    @cached\n    def m(self, x):\n        match x:\n            $\n",
    ),
    (
        "function under if",
        "if A:\n    def f(x):\n        match x:\n            $\nelse:\n    def f(x):\n        return 0\n",
    ),
    (
        "function under else",
        "if A:\n    def f(x):\n        return 0\nelse:\n    def f(x):\n        match x:\n            $\n",
    ),
    (
        "nested match",
        "def f(x, y):\n    match y:\n        case 'y':\n            return 0\n        case 'z':\n            match x:\n                $\n",
    ),
    ("module level", "match x:\n    $\n"),
];

#[test]
fn one_case_with_two_bodies_conflicts_wherever_the_match_is() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, N1, "");
        let theirs = fill(shell, "", N9);
        assert_conflict(name, BOTH, [&base, &ours, &theirs], BODIES);
    }
}

#[test]
fn every_spelling_of_a_case_is_that_case() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        (N1, "case \"n\":\n    return 90"),
        ("case 'n': return 10", "case 'n': return 90"),
        ("case (9): return 10", "case 9: return 90"),
        ("case A.B: return 10", "case A . B: return 90"),
        ("case -1: return 10", "case -1: return 90"),
        ("case (1, 2): return 10", "case [1, 2]: return 90"),
        ("case P(a): return 10", "case P(b): return 90"),
        ("case P(1,): return 10", "case P(1): return 90"),
        ("case P(1): return 10", "case P(1,): return 90"),
        ("case {'a': 1,}: return 10", "case {'a': 1}: return 90"),
        ("case {'a': 1}: return 10", "case {'a': 1,}: return 90"),
        ("case 'n' if y: return 10", "case 'n' if y: return 90"),
        ("case 'n' if (y): return 10", "case 'n' if y: return 90"),
        ("case 1: return 10", "case 0x1: return 90"),
        ("case 0x1: return 10", "case 1: return 90"),
        ("case 1_000: return 10", "case 1000: return 90"),
        ("case -1: return 10", "case -0x1: return 90"),
        ("case 1.0: return 10", "case 1.00: return 90"),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        assert_conflict(first, BOTH, [&base, &ours, &theirs], BODIES);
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
                let count = text.matches("case 'n':").count();
                assert_eq!(count, 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("return 4", "return 6");
        assert_clean(name, BOTH, [&base, &first, &more], &more);
    }
}

#[test]
fn different_cases_merge_clean() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        for (first, last) in [
            (N1, "case 'p':\n    return 90"),
            ("case 1: return 10", "case '1': return 90"),
            ("case 'n' if y: return 10", "case 'n': return 90"),
            ("case 'n' if y: return 10", "case 'n' if z: return 90"),
            ("case P(1,): return 10", "case P(2): return 90"),
            ("case P((1,)): return 10", "case P(1,): return 90"),
            ("case {'a': 1,}: return 10", "case {'b': 1}: return 90"),
            ("case 1: return 10", "case 0x2: return 90"),
            ("case 10: return 10", "case 0x10: return 90"),
            ("case 1: return 10", "case 1.0: return 90"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            let want = fill(shell, first, last);
            assert_clean(name, BOTH, [&base, &ours, &theirs], &want);
        }
    }
}

#[test]
fn two_matches_in_one_function_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("    match x:\n        $\n", a, "");
        let b = fill("    match y:\n        $\n", "", b);
        format!("def f(x, y):\n{a}{b}")
    };
    assert_clean(
        "one match each",
        BOTH,
        [&text("", ""), &text(N1, ""), &text("", N9)],
        &text(N1, N9),
    );
    let text = |a: &str, b: &str| {
        let outer = fill("def f(x, y):\n    match x:\n        $\n", a, "");
        let inner = fill("            match y:\n                $\n", "", b);
        format!("{outer}        case 'z':\n{inner}")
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
    let edit = |text: &str| text.replace("return 2", "return 5");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("match x:", "match  x:");
    assert_clean(
        "base repeats it",
        BOTH,
        [&twice, &other(&twice), &edit(&twice)],
        &other(&edit(&twice)),
    );
    let commas = fill(FUNCTION, "case P(1,): return 10", "case P(1): return 90");
    assert_clean(
        "base repeats it with another comma",
        BOTH,
        [&commas, &other(&commas), &edit(&commas)],
        &other(&edit(&commas)),
    );
    let numbers = fill(FUNCTION, "case 1: return 10", "case 0x1: return 90");
    assert_clean(
        "base repeats it with another spelling of a number",
        BOTH,
        [&numbers, &other(&numbers), &edit(&numbers)],
        &other(&edit(&numbers)),
    );
    assert_clean(
        "one side repeats it",
        BOTH,
        [&once, &twice, &edit(&once)],
        &edit(&twice),
    );
}

/// Each side then has the number twice, but no input has `case 1` twice.
#[test]
fn another_spelling_in_base_does_not_explain_a_new_repeat() {
    let text = |first: &str, last: &str| {
        fill(FUNCTION, first, last).replace("case 'd'", "case 0x1")
    };
    let ours = text("case 1: return 10", "");
    let theirs = text("", "case 1: return 90");
    assert_conflict("0x1 in base", BOTH, [&text("", ""), &ours, &theirs], BODIES);
}

#[test]
fn two_spellings_of_a_number_with_one_body_conflict() {
    let base = fill(FUNCTION, "", "");
    let ours = fill(FUNCTION, "case 1: return 10", "");
    let theirs = fill(FUNCTION, "", "case 0x1: return 10");
    assert_conflict("one body", BOTH, [&base, &ours, &theirs], &BODIES[..1]);
}

#[test]
fn a_repeat_in_one_match_does_not_hide_a_new_one_in_another() {
    let text = |first: &str, last: &str| {
        let y = fill("    match y:\n        $\n", first, last);
        format!("def f(x, y):\n    match x:\n        case 'n': g()\n        case 'n': h()\n{y}")
    };
    assert_conflict(
        "second match",
        BOTH,
        [&text("", ""), &text(N1, ""), &text("", N9)],
        BODIES,
    );
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    assert_conflict(
        "one place, two bodies",
        BOTH,
        [&base, &fill(FUNCTION, "", N1), &fill(FUNCTION, "", N9)],
        BODIES,
    );
    let changed = |body: &str| base.replace("return 2", body);
    assert_conflict(
        "one body changed twice",
        BOTH,
        [&base, &changed("return 5"), &changed("return 6")],
        &["return 5", "return 6"],
    );
}

/// Git's line merge of the whole file can decide here: definitions share a
/// line, or one side adds another function.
#[test]
fn line_merge_fallbacks_are_checked_too() {
    let base = fill(FUNCTION, "", "");
    let ours = fill(FUNCTION, N1, "");
    let theirs = fill(FUNCTION, "", N9);
    let shared = |text: &str| format!("p = 1; q = 2\n\n\n{text}");
    assert_conflict(
        "shared line",
        BOTH,
        [&shared(&base), &shared(&ours), &shared(&theirs)],
        BODIES,
    );
    let small = "\n\ndef h(a):\n    t = a + 1\n    return t * 2\n";
    assert_conflict(
        "added function",
        BOTH,
        [&base, &format!("{ours}{small}"), &theirs],
        BODIES,
    );
}

/// Where the other side adds a similar definition below, git's line merge can
/// put one case in that new `match`: clean, with no case repeated.
const PAIRS: &[(&str, &str, &str)] = &[
    (
        "function",
        FUNCTION,
        "\n\ndef g(x):\n    match x:\n        $\n",
    ),
    (
        "method",
        "class C:\n    def m(self, x):\n        match x:\n            $\n",
        "\n\nclass D:\n    def m(self, x):\n        match x:\n            $\n",
    ),
];

#[test]
fn a_case_never_moves_to_a_similar_match_the_other_side_added() {
    for (name, shell, similar) in PAIRS {
        let base = fill(shell, "", "");
        let added = fill(similar, "", "");
        for (one, two, holds) in [(N1, N9, BODIES), (N1, N1, &BODIES[..1])] {
            let last = fill(shell, "", one);
            let first = fill(shell, two, "");
            for (ours, theirs) in [
                (last.clone(), format!("{first}{added}")),
                (first.clone(), format!("{last}{added}")),
                (last.clone(), format!("{added}\n\n{first}")),
                (first.clone(), format!("{added}\n\n{last}")),
            ] {
                assert_conflict(name, BOTH, [&base, &ours, &theirs], holds);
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
    let shared: Place = |text| format!("p = 1; q = 2\n\n\n{text}");
    let class = |value: &str| {
        format!("\n\nclass K:\n    def a(self):\n        return {value}\n\n    def z(self):\n        return 0\n")
    };
    let function = |value: &str| format!("\n\ndef h():\n    return {value}\n");
    let elsewhere = [
        ("deleted class", [class("1"), String::new(), class("2")]),
        ("edited method", [class("1"), class("2"), class("3")]),
        (
            "edited function",
            [function("1"), function("2"), function("3")],
        ),
    ];
    let base = fill(FUNCTION, "", "");
    let first = fill(FUNCTION, N1, "");
    let last = fill(FUNCTION, "", N9);
    for (place_name, place) in [("alone", alone), ("shared line", shared)] {
        for (other, [b, o, t]) in &elsewhere {
            let texts = [(&base, b), (&first, o), (&last, t)]
                .map(|(text, rest)| format!("{}{rest}", place(text)));
            each_way(BOTH, texts.each_ref().map(String::as_str), |how, got| {
                let name = format!("{place_name}, {other} ({how})");
                let MergeOutcome::Conflict { merged, .. } = got else {
                    panic!("{name} merges clean");
                };
                for ours in [true, false] {
                    let text = take(&merged, ours);
                    assert!(
                        !BODIES.iter().all(|body| text.contains(body)),
                        "{name} keeps both cases:\n{merged}"
                    );
                }
            });
        }
    }
}
