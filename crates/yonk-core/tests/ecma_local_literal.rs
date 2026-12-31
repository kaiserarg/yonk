//! One key added by both sides to an object literal inside a function, a
//! method or a class field (bead yonk-a1pyn).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const BOTH: &[&str] = &["a.ts", "a.js"];
const TS: &[&str] = &["a.ts"];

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
        "{}    b: \"b2\",\n    c: \"c3\",\n    d: \"d4\",\n    e: \"e5\",\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &entries)
}

const FUNCTION: &str = "export function f() {\n  return {\n$\n  };\n}\n";

/// Where a literal can stand.
const SHELLS: &[(&str, &[&str], &str)] = &[
    ("function", BOTH, FUNCTION),
    ("field", BOTH, "class C {\n  m = {\n$\n  };\n}\n"),
    ("static field", BOTH, "class C {\n  static m = {\n$\n  };\n}\n"),
    ("typed field", TS, "class C {\n  private readonly m: T = {\n$\n  };\n}\n"),
    (
        "field between members",
        BOTH,
        "class C {\n  a() {\n    return 1;\n  }\n\n  m = {\n$\n  };\n\n  z() {\n    return 2;\n  }\n}\n",
    ),
    ("method", BOTH, "class C {\n  m() {\n    return {\n$\n    };\n  }\n}\n"),
    ("arrow", BOTH, "export const f = () => {\n  return {\n$\n  };\n};\n"),
    ("argument", BOTH, "function f() {\n  g(1, {\n$\n  });\n}\n"),
    ("argument at top level", BOTH, "export const x = g({\n$\n});\n"),
    ("nested", BOTH, "function f() {\n  return {\n    a: 1,\n    in: {\n$\n    },\n    z: 2,\n  };\n}\n"),
    ("test suite", BOTH, "describe('x', () => {\n  const a = {\n$\n  };\n  it('y', () => {\n    g(a);\n  });\n});\n"),
];

#[test]
fn one_key_with_two_values_conflicts_wherever_the_literal_is() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, "n: \"n1\"", "");
        let theirs = fill(shell, "", "n: \"n9\"");
        assert_conflict(name, paths, [&base, &ours, &theirs], &["n1", "n9"]);
    }
}

#[test]
fn every_spelling_of_a_key_is_that_key() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        ("n: \"n1\"", "\"n\": \"n9\""),
        ("'n': \"n1\"", "\"n\": \"n9\""),
        ("n: \"n1\"", "n"),
        ("n: \"n1\"", "n() { return 9; }"),
        ("n: \"n1\"", "get n() { return 9; }"),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        assert_conflict(first, BOTH, [&base, &ours, &theirs], &[first, last]);
    }
}

#[test]
fn one_key_with_one_value_is_never_there_twice() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let first = fill(shell, "n: \"n1\"", "");
        let last = fill(shell, "", "n: \"n1\"");
        each_way(paths, [&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches("n: \"n1\"").count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("e5", "e6");
        assert_clean(name, paths, [&base, &first, &more], &more);
    }
}

#[test]
fn different_keys_merge_clean() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, "n: \"n1\"", "");
        let theirs = fill(shell, "", "p: \"p9\"");
        let want = fill(shell, "n: \"n1\"", "p: \"p9\"");
        assert_clean(name, paths, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn two_literals_in_one_function_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("  const x = {\n$\n  };\n", a, "");
        let b = fill("  const y = {\n$\n  };\n", "", b);
        format!("function f() {{\n{a}{b}  return [x, y];\n}}\n")
    };
    let n = "n: \"n1\"";
    let m = "n: \"n9\"";
    assert_clean(
        "one literal each",
        BOTH,
        [&text("", ""), &text(n, ""), &text("", m)],
        &text(n, m),
    );
}

#[test]
fn spreads_other_computed_keys_and_accessor_pairs_are_not_one_key() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        ("[k]: 1", "[j]: 9"),
        ("[k]: 1", "k: 9"),
        ("[a.b]: 1", "[a.c]: 9"),
        ("get [k]() { return 1; }", "set [k](v) {}"),
        ("...a", "...a"),
        ("get n() { return 1; }", "set n(v) {}"),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        let want = fill(FUNCTION, first, last);
        assert_clean(first, BOTH, [&base, &ours, &theirs], &want);
    }
}

/// The value of `k` isn't known, but both entries set the same property.
#[test]
fn one_computed_key_with_two_values_conflicts_wherever_the_literal_is() {
    for (name, paths, shell) in SHELLS {
        let base = fill(shell, "", "");
        for (first, last) in [
            ("[k]: \"n1\"", "[k]: \"n9\""),
            ("[k]: \"n1\"", "[ (k) ]: \"n9\""),
            ("[a.b]: \"n1\"", "[a['b']]: \"n9\""),
            ("[k]: \"n1\"", "[k]() { return \"n9\"; }"),
            ("get [k]() { return \"n1\"; }", "[k]: \"n9\""),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            assert_conflict(name, paths, [&base, &ours, &theirs], &[first, last]);
        }
    }
}

#[test]
fn a_computed_key_that_an_input_repeats_is_left_alone() {
    let base = fill(FUNCTION, "[k()]: 1", "[k()]: 9");
    let ours = base.replace("return {", "return  {");
    let theirs = base.replace("c3", "c4");
    let want = ours.replace("c3", "c4");
    assert_clean("base repeats it", BOTH, [&base, &ours, &theirs], &want);
}

#[test]
fn a_key_that_an_input_repeats_is_left_alone() {
    let once = fill(FUNCTION, "", "");
    let twice = fill(FUNCTION, "n: \"n1\"", "n: \"n9\"");
    let edit = |text: &str| text.replace("c3", "c4");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("return {", "return  {");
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
fn a_repeat_in_one_literal_does_not_hide_a_new_one_in_another() {
    let text = |first: &str, last: &str| {
        let y = fill("  const y = {\n$\n  };\n", first, last);
        format!("function f() {{\n  const x = {{ n: 1, n: 2 }};\n{y}  return [x, y];\n}}\n")
    };
    assert_conflict(
        "second literal",
        BOTH,
        [
            &text("", ""),
            &text("n: \"n1\"", ""),
            &text("", "n: \"n9\""),
        ],
        &["n1", "n9"],
    );
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    let at = |value: &str| fill(FUNCTION, "", &format!("n: \"{value}\""));
    assert_conflict(
        "one place, two values",
        BOTH,
        [&base, &at("n1"), &at("n9")],
        &["n1", "n9"],
    );
    let changed = |value: &str| base.replace("c3", value);
    assert_conflict(
        "one entry changed twice",
        BOTH,
        [&base, &changed("c4"), &changed("c5")],
        &["c4", "c5"],
    );
}

/// The function's unit is not merged by itself here: a definition moved, or
/// the function shares a line with another one.
#[test]
fn line_merge_fallbacks_are_checked_too() {
    let base = fill(FUNCTION, "", "");
    let ours = fill(FUNCTION, "n: \"n1\"", "");
    let theirs = fill(FUNCTION, "", "n: \"n9\"");
    let shared = |text: &str| format!("{} export function g() {{}}\n", text.trim_end());
    assert_conflict(
        "shared line",
        BOTH,
        [&shared(&base), &shared(&ours), &shared(&theirs)],
        &["n1", "n9"],
    );
    let small = "\nexport function h(a) {\n  const t = a + 1;\n  return t * 2;\n}\n";
    assert_conflict(
        "added function",
        BOTH,
        [&base, &format!("{ours}{small}"), &theirs],
        &["n1", "n9"],
    );
}

/// Where the other side adds a similar definition below, git's line merge can
/// put one entry in that new literal: clean, with no key repeated.
const PAIRS: &[(&str, &str, &str)] = &[
    (
        "function",
        FUNCTION,
        "\nexport function g() {\n  return {\n$\n  };\n}\n",
    ),
    (
        "class field",
        "class C {\n  m = {\n$\n  };\n}\n",
        "\nclass D {\n  m = {\n$\n  };\n}\n",
    ),
    (
        "method",
        "class C {\n  m() {\n    return {\n$\n    };\n  }\n}\n",
        "\nclass D {\n  m() {\n    return {\n$\n    };\n  }\n}\n",
    ),
    (
        "argument at top level",
        "export const x = g({\n$\n});\n",
        "\nexport const y = g({\n$\n});\n",
    ),
];

#[test]
fn an_entry_never_moves_to_a_similar_literal_the_other_side_added() {
    for (name, shell, similar) in PAIRS {
        let base = fill(shell, "", "");
        let added = fill(similar, "", "");
        for (one, two) in [("n1", "n9"), ("n1", "n1")] {
            let (one, two) = (format!("n: \"{one}\""), format!("n: \"{two}\""));
            let last = fill(shell, "", &one);
            let first = fill(shell, &two, "");
            for (ours, theirs) in [
                (last.clone(), format!("{first}{added}")),
                (first.clone(), format!("{last}{added}")),
                (last.clone(), format!("{added}\n{first}")),
                (first.clone(), format!("{added}\n{last}")),
            ] {
                assert_conflict(name, BOTH, [&base, &ours, &theirs], &[&one, &two]);
            }
        }
        // One entry only.
        let small = |text: String| {
            ["b: \"b2\"", "c: \"c3\"", "d: \"d4\""]
                .iter()
                .fold(text, |t, e| t.replace(&format!("    {e},\n"), ""))
        };
        let ours = small(fill(shell, "", "n: \"n1\""));
        let theirs = small(format!("{}{added}", fill(shell, "n: \"n9\"", "")));
        assert_conflict(name, BOTH, [&small(base), &ours, &theirs], &["n1", "n9"]);
    }
}

/// The same where the units are not merged one by one: the function shares a
/// line with another one, or two others swapped places.
#[test]
fn an_entry_never_moves_to_a_similar_literal_in_a_fallback() {
    let base = fill(FUNCTION, "", "");
    let last = fill(FUNCTION, "", "n: \"n1\"");
    let first = fill(FUNCTION, "n: \"n9\"", "");
    let added = fill(PAIRS[0].2, "", "");
    let shared = |text: &str| format!("{} export function h() {{}}\n", text.trim_end());
    assert_conflict(
        "shared line",
        BOTH,
        [
            &shared(&base),
            &shared(&last),
            &format!("{}{added}", shared(&first)),
        ],
        &["n1", "n9"],
    );
    let one = "it('x', () => {\n  a();\n});\n\n";
    let two = "it('x', () => {\n  b();\n  c();\n});\n\n";
    let three = "it('z', () => {\n  d();\n});\n\n";
    assert_conflict(
        "moved duplicates",
        BOTH,
        [
            &format!("{one}{two}{three}{base}"),
            &format!("{three}{one}{two}{last}"),
            &format!("{one}{two}{three}{first}{added}"),
        ],
        &["n1", "n9"],
    );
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
    type Place = fn(&str) -> String;
    let alone: Place = |text| text.to_owned();
    // Definitions on one line are merged as one unit.
    let shared: Place = |text| format!("{} export function s() {{}}\n", text.trim_end());
    // Two kinds of definition on one line: git's line merge of the file decides.
    let fallback: Place = |text| format!("const p = 1; export function q() {{}}\n\n{text}");
    let literals = [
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
    let first = fill(FUNCTION, "n: \"n1\"", "");
    let last = fill(FUNCTION, "", "n: \"n9\"");
    for (literal, place) in literals {
        for (other, [b, o, t]) in &elsewhere {
            let texts = [(&base, b), (&first, o), (&last, t)]
                .map(|(text, rest)| format!("{}{rest}", place(text)));
            each_way(BOTH, texts.each_ref().map(String::as_str), |how, got| {
                let name = format!("{literal}, {other} ({how})");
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
