//! One key added by both sides to the entries of a `new Map([...])` (bead
//! yonk-8n4tp).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const BOTH: &[&str] = &["a.ts", "a.tsx", "a.js", "a.jsx"];
const TS: &[&str] = &["a.ts", "a.tsx"];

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

/// `shell` with `$` replaced by four entries, `first` before and `last` after
/// them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = |entry: &str| match entry {
        "" => String::new(),
        e => format!("    {e},\n"),
    };
    let entries = format!(
        "{}    ['b', 2],\n    ['c', 3],\n    ['d', 4],\n    ['e', 5],\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &entries)
}

const TOP: &str = "export const m = new Map([\n$\n]);\n";
const FUNCTION: &str = "export function f() {\n  return new Map([\n$\n  ]);\n}\n";

/// Where a map can stand.
const SHELLS: &[(&str, &[&str], &str)] = &[
    ("statement", BOTH, "new Map([\n$\n]);\n"),
    ("top level", BOTH, TOP),
    ("typed top level", TS, "export const m = new Map<string, number>([\n$\n]);\n"),
    ("field", BOTH, "class C {\n  m = new Map([\n$\n  ]);\n}\n"),
    ("static field", BOTH, "class C {\n  static m = new Map([\n$\n  ]);\n}\n"),
    (
        "typed field",
        TS,
        "class C {\n  private readonly m = new Map<string, number>([\n$\n  ]);\n}\n",
    ),
    ("function", BOTH, FUNCTION),
    (
        "typed function",
        TS,
        "export function f() {\n  return new Map<string, number>([\n$\n  ]);\n}\n",
    ),
    ("method", BOTH, "class C {\n  m() {\n    return new Map([\n$\n    ]);\n  }\n}\n"),
    (
        "nested",
        BOTH,
        "const m = new Map([\n  ['x', 1],\n  ['in', new Map([\n$\n  ])],\n  ['z', 2],\n]);\n",
    ),
];

#[test]
fn one_key_with_two_values_conflicts_wherever_the_map_is() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, "['n', 1]", "");
        let theirs = fill(shell, "", "['n', 9]");
        assert_conflict(name, paths, [&base, &ours, &theirs], &["['n', 1]", "['n', 9]"]);
    }
}

#[test]
fn string_and_number_keys_are_compared() {
    for shell in [TOP, FUNCTION] {
        let base = fill(shell, "", "");
        for (first, last) in [
            ("['n', 1]", "[\"n\", 9]"),
            ("[1, 1]", "[1, 9]"),
            ("['', 1]", "['', 9]"),
            ("['__proto__', 1]", "['__proto__', 9]"),
            ("['n', 1]", "[/* c */ 'n', 9]"),
            ("[`n`, 1]", "[`n`, 9]"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            assert_conflict(first, BOTH, [&base, &ours, &theirs], &[first, last]);
        }
    }
}

#[test]
fn one_key_in_two_spellings_conflicts() {
    for shell in [TOP, FUNCTION] {
        let base = fill(shell, "", "");
        for (first, last) in [
            ("['n', 1]", "[`n`, 9]"),
            ("['n', 1]", "['\\x6e', 9]"),
            ("[\"it's\", 1]", "['it\\'s', 9]"),
            ("['n', 1]", "[('n'), 9]"),
            ("[1, 1]", "[0x1, 9]"),
            ("[1, 1]", "[1.0, 9]"),
            ("[1000, 1]", "[1_000, 9]"),
            ("[0, 1]", "[-0, 9]"),
            ("[-1, 1]", "[-0x1, 9]"),
            ("[10n, 1]", "[0xAn, 9]"),
            ("[-1n, 1]", "[-(1n), 9]"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            assert_conflict(first, BOTH, [&base, &ours, &theirs], &[first, last]);
        }
        let ours = fill(shell, "['n', 1]", "");
        let theirs = fill(shell, "", "['n' as const, 9]");
        let holds = ["['n', 1]", "['n' as const, 9]"];
        assert_conflict("as const", TS, [&base, &ours, &theirs], &holds);
    }
}

#[test]
fn one_key_that_is_an_expression_conflicts() {
    for shell in [TOP, FUNCTION] {
        let base = fill(shell, "", "");
        for (first, last) in [
            ("[n, 1]", "[n, 9]"),
            ("[n, 1]", "[ (n) /* c */, 9]"),
            ("[A.b, 1]", "[A['b'], 9]"),
            ("[`${n}`, 1]", "[`${n}`, 9]"),
            ("[n(), 1]", "[n(), 9]"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            assert_conflict(first, BOTH, [&base, &ours, &theirs], &[first, last]);
        }
        let ours = fill(shell, "[n, 1]", "");
        let theirs = fill(shell, "", "[n as K, 9]");
        assert_conflict("as K", TS, [&base, &ours, &theirs], &["[n, 1]", "[n as K, 9]"]);
    }
}

/// A type assertion or parentheses around a pair do nothing when the code runs.
#[test]
fn a_wrapped_pair_is_still_a_pair() {
    for shell in [TOP, FUNCTION] {
        let base = fill(shell, "", "");
        for (paths, first, last) in [
            (TS, "['n', 1] as const", "['n', 9] as const"),
            (TS, "['n', 1]", "[\"n\", 9] as const"),
            (TS, "['n', 1] as [string, number]", "['n', 9] satisfies P"),
            (TS, "['n', 1]!", "(['n', 9] as const)"),
            (&["a.ts"], "<const>['n', 1]", "<P>['n', 9]"),
            (TS, "[A.b, 1] as const", "[A['b'], 9] as const"),
            (BOTH, "(['n', 1])", "(/* c */ ['n', 9])"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            assert_conflict(first, paths, [&base, &ours, &theirs], &[first, last]);
        }
        for (first, last) in [
            ("['n', 1] as const", "['p', 9] as const"),
            ("[1, 1] as const", "['1', 9] as const"),
            ("[{}, 1] as const", "[{}, 9] as const"),
            ("n as P", "n as P"),
            ("...(['n', 1] as const)", "...(['n', 9] as const)"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            let want = fill(shell, first, last);
            assert_clean(first, TS, [&base, &ours, &theirs], &want);
        }
    }
}

#[test]
fn a_wrapped_pair_that_an_input_repeats_is_left_alone() {
    for shell in [TOP, FUNCTION] {
        let once = fill(shell, "", "");
        let twice = fill(shell, "['n', 1] as const", "['n', 9] as const");
        let edit = |text: &str| text.replace("['c', 3]", "['c', 4]");
        assert_clean("one side", TS, [&once, &twice, &edit(&once)], &edit(&twice));
        let same = fill(shell, "['n', 1] as const", "");
        let more = same.replace("['e', 5]", "['e', 6]");
        assert_clean("one pair by both", TS, [&once, &same, &more], &more);
    }
}

#[test]
fn other_keys_are_not_one_key() {
    for shell in [TOP, FUNCTION] {
        let base = fill(shell, "", "");
        for (first, last) in [
            ("[1, 1]", "['1', 9]"),
            ("[n, 1]", "[p, 9]"),
            ("[A.b, 1]", "[A.c, 9]"),
            ("[`${n}`, 1]", "[`${p}`, 9]"),
            // Two objects are two keys, and so are two values of a counter.
            ("[{}, 1]", "[{}, 9]"),
            ("[new K(), 1]", "[new K(), 9]"),
            ("[() => 0, 1]", "[() => 0, 9]"),
            ("[id++, 1]", "[id++, 9]"),
            ("[...n, 1]", "[...n, 9]"),
            ("[, 'n', 1]", "[, 'n', 9]"),
            ("[0x1, 1]", "[`1`, 9]"),
            ("[1n, 1]", "[1, 9]"),
            ("[-1n, 1]", "[-1, 9]"),
            ("[1n, 1]", "['1', 9]"),
            ("[-1, 1]", "['-1', 9]"),
            ("[-1, 1]", "[1, 9]"),
            ("[null, 1]", "['null', 9]"),
            ("['n', 1]", "[n, 9]"),
            ("[`N`, 1]", "['n', 9]"),
            ("['\\\\x6e', 1]", "['n', 9]"),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            let want = fill(shell, first, last);
            assert_clean(first, BOTH, [&base, &ours, &theirs], &want);
        }
    }
}

#[test]
fn other_arrays_of_pairs_merge_as_before() {
    for (open, close) in [
        ("[", "]"),
        ("new Set([", "])"),
        ("new WeakMap([", "])"),
        ("new x.Map([", "])"),
        ("Map([", "])"),
        ("Object.fromEntries([", "])"),
        ("new Map(f([", "]))"),
        ("new Map(...[", "])"),
        ("new Map(x, [", "])"),
        ("new Map(x ?? [", "])"),
    ] {
        for shell in [
            format!("export const m = {open}\n$\n{close};\n"),
            format!("export function f() {{\n  return {open}\n$\n  {close};\n}}\n"),
        ] {
            let base = fill(&shell, "", "");
            let ours = fill(&shell, "['n', 1]", "");
            let theirs = fill(&shell, "", "['n', 9]");
            let want = fill(&shell, "['n', 1]", "['n', 9]");
            assert_clean(&shell, BOTH, [&base, &ours, &theirs], &want);
        }
    }
}

/// The map gets the same entries however its list is typed or put in
/// parentheses.
#[test]
fn a_list_in_a_type_assertion_or_parentheses_is_read() {
    for (paths, open, close) in [
        (TS, "new Map([", "] as const)"),
        (TS, "new Map<string, number>([", "] as const)"),
        (TS, "new Map([", "] as [string, number][])"),
        (TS, "new Map([", "] satisfies P[])"),
        (TS, "new Map([", "] as const satisfies P[])"),
        (TS, "new Map([", "]!)"),
        (TS, "new Map(([", "] as const))"),
        (TS, "new Map(/* c */ [", "] as const /* d */)"),
        (&["a.ts"], "new Map(<const>[", "])"),
        (BOTH, "new Map(([", "]))"),
    ] {
        for shell in [
            format!("export const m = {open}\n$\n{close};\n"),
            format!("class C {{\n  m = {open}\n$\n  {close};\n}}\n"),
            format!("export function f() {{\n  return {open}\n$\n  {close};\n}}\n"),
        ] {
            let base = fill(&shell, "", "");
            let ours = fill(&shell, "['n', 1]", "");
            let theirs = fill(&shell, "", "['n', 9]");
            let holds = ["['n', 1]", "['n', 9]"];
            assert_conflict(&shell, paths, [&base, &ours, &theirs], &holds);

            let other = fill(&shell, "", "['p', 9]");
            let want = fill(&shell, "['n', 1]", "['p', 9]");
            assert_clean(&shell, paths, [&base, &ours, &other], &want);
        }
    }
}

#[test]
fn different_keys_merge_clean() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, "['n', 1]", "");
        let theirs = fill(shell, "", "['p', 9]");
        let want = fill(shell, "['n', 1]", "['p', 9]");
        assert_clean(name, paths, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn one_line_added_by_both_is_never_there_twice() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let first = fill(shell, "['n', 1]", "");
        let last = fill(shell, "", "['n', 1]");
        each_way(paths, [&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches("['n', 1]").count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("['e', 5]", "['e', 6]");
        assert_clean(name, paths, [&base, &first, &more], &more);
    }
}

#[test]
fn a_key_that_an_input_repeats_is_left_alone() {
    for (name, paths, shell) in SHELLS {
        let once = fill(shell, "", "");
        let twice = fill(shell, "['n', 1]", "['n', 9]");
        let edit = |text: &str| text.replace("['c', 3]", "['c', 4]");
        let other = |text: &str| text.replace("['e', 5]", "['e', 6]");
        assert_clean(
            &format!("{name}, base repeats it"),
            paths,
            [&twice, &other(&twice), &edit(&twice)],
            &other(&edit(&twice)),
        );
        assert_clean(
            &format!("{name}, one side repeats it"),
            paths,
            [&once, &twice, &edit(&once)],
            &edit(&twice),
        );
    }
}

#[test]
fn two_maps_in_one_function_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("  const x = new Map([\n$\n  ]);\n", a, "");
        let b = fill("  const y = new Map([\n$\n  ]);\n", "", b);
        format!("function f() {{\n{a}{b}  return [x, y];\n}}\n")
    };
    let (n, m) = ("['n', 1]", "['n', 9]");
    assert_clean(
        "one map each",
        BOTH,
        [&text("", ""), &text(n, ""), &text("", m)],
        &text(n, m),
    );
}

#[test]
fn what_conflicted_before_still_does() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let at = |entry: &str| fill(shell, "", entry);
        let (one, two) = ("['n', 1]", "['n', 9]");
        assert_conflict(name, paths, [&base, &at(one), &at(two)], &[one, two]);
        let changed = |entry: &str| base.replace("['c', 3]", entry);
        let (one, two) = ("['c', 4]", "['c', 5]");
        assert_conflict(name, paths, [&base, &changed(one), &changed(two)], &[one, two]);
    }
}
