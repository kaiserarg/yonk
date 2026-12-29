//! Interfaces that both sides embed in one Go interface (bead yonk-6kfza).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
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

/// `shell` with the line `$` replaced by four methods, `first` before and
/// `last` after them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = |method: &str| match method {
        "" => String::new(),
        m => format!("\t{m}\n"),
    };
    let methods = format!(
        "{}\tB() int\n\tC() int\n\tD() int\n\tE() int\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &methods)
}

const EXPORTED: &str = "package p\n\ntype S interface {\n$\n}\n";

/// Where an interface can stand.
const SHELLS: &[(&str, &str)] = &[
    ("exported", EXPORTED),
    ("unexported", "package p\n\ntype s interface {\n$\n}\n"),
    (
        "group",
        "package p\n\ntype (\n\tA int\n\n\tS interface {\n$\n\t}\n)\n",
    ),
    (
        "function",
        "package p\n\nfunc f() int {\n\ttype s interface {\n$\n\t}\n\treturn 1\n}\n",
    ),
];

/// Where a struct can stand.
const STRUCTS: &[(&str, &str)] = &[
    ("struct", "package p\n\ntype S struct {\n$\n}\n"),
    (
        "struct in a group",
        "package p\n\ntype (\n\tA int\n\n\tS struct {\n$\n\t}\n)\n",
    ),
];

#[test]
fn one_last_name_from_two_packages_merges_clean() {
    for (name, shell) in SHELLS {
        for (a, b) in [
            ("a.Reader", "b.Reader"),
            ("a.Set[int]", "b.Set[int]"),
            ("Reader", "b.Reader"),
        ] {
            let base = fill(shell, "", "");
            assert_clean(
                &format!("{name}, {a}"),
                [&base, &fill(shell, a, ""), &fill(shell, "", b)],
                &fill(shell, a, b),
            );
        }
    }
}

#[test]
fn both_at_the_end_are_kept_once() {
    let base = fill(EXPORTED, "", "");
    for (a, b) in [("a.Reader", "b.Reader"), ("a.Set[int]", "b.Set[int]")] {
        let sides = [fill(EXPORTED, "", a), fill(EXPORTED, "", b)];
        each_way([&base, &sides[0], &sides[1]], |how, got| {
            let MergeOutcome::Clean(text) = got else {
                panic!("{a} ({how}) conflicts");
            };
            let either = [(a, b), (b, a)]
                .map(|(x, y)| fill(EXPORTED, "", &format!("{x}\n\t{y}")));
            assert!(either.contains(&text), "{a} ({how})\n{text}");
        });
    }
}

#[test]
fn one_interface_from_both_sides_is_kept_once() {
    for (name, shell) in SHELLS {
        for embed in ["a.Reader", "a.Set[int]"] {
            let base = fill(shell, "", "");
            let ours = fill(shell, embed, "");
            let theirs = ours.replace("E() int", "E() string");
            assert_clean(name, [&base, &ours, &theirs], &theirs);
        }
    }
}

#[test]
fn one_interface_added_at_two_places_is_kept_once() {
    let base = fill(EXPORTED, "", "");
    let first = fill(EXPORTED, "a.Reader", "");
    let last = fill(EXPORTED, "", "a.Reader");
    each_way([&base, &first, &last], |how, got| match got {
        MergeOutcome::Clean(text) => assert!(text == first || text == last, "{how}\n{text}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

#[test]
fn one_generic_interface_with_two_arguments_conflicts() {
    let (a, b) = ("a.Set[int]", "a.Set[string]");
    assert_conflict(
        "a.Set",
        [
            &fill(EXPORTED, "", ""),
            &fill(EXPORTED, a, ""),
            &fill(EXPORTED, "", b),
        ],
        &[a, b],
    );
}

/// Both embedded fields are named `Reader`, which Go refuses.
#[test]
fn embedded_struct_fields_of_one_name_conflict() {
    for (name, shell) in STRUCTS {
        // Fields, not methods.
        let shell = |first: &str, last: &str| fill(shell, first, last).replace("()", "");
        for (a, b) in [("a.Reader", "b.Reader"), ("*a.Reader", "*b.Reader")] {
            assert_conflict(
                &format!("{name}, {a}"),
                [&shell("", ""), &shell(a, ""), &shell("", b)],
                &[a, b],
            );
        }
    }
}

#[test]
fn one_embedded_interface_replaced_differently_conflicts() {
    for (name, shell) in SHELLS {
        for (base, ours, theirs) in [
            ("a.Reader", "b.Reader", "c.Reader"),
            ("Reader", "a.Reader", "b.Reader"),
            ("a.Reader", "b.Reader", ""),
        ] {
            assert_conflict(
                &format!("{name}: {base}, {ours}, {theirs}"),
                [base, ours, theirs].map(|e| fill(shell, e, "")).each_ref().map(String::as_str),
                &[ours, theirs],
            );
        }
    }
}

#[test]
fn one_embedded_interface_replaced_by_one_side_or_alike_merges_clean() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "a.Reader", "");
        let ours = fill(shell, "b.Reader", "");
        let want = ours.replace("E() int", "E() string");
        let edited = base.replace("E() int", "E() string");
        assert_clean(&format!("{name}, alike"), [&base, &ours, &want], &want);
        assert_clean(&format!("{name}, one side"), [&base, &ours, &edited], &want);
    }
}

/// The shells whose interface is split into members. One inside a function
/// is kept whole.
fn split_shells() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    SHELLS.iter().filter(|(name, _)| *name != "function")
}

fn sorted_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    lines
}

/// Clean, with exactly the lines of `want`. Where an interface's members
/// stand means nothing, and depends on which side is ours.
fn assert_clean_in_any_order(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(
            sorted_lines(&text),
            sorted_lines(want),
            "{name} ({how})\n{text}"
        ),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

#[test]
fn one_interface_added_at_two_places_with_another_edit_is_kept_once() {
    for (name, shell) in split_shells() {
        for x in ["a.Reader", "a.Set[int]"] {
            let base = fill(shell, "", "");
            let first = fill(shell, x, "");
            let last = fill(shell, "", x);
            let first_n = fill(shell, &format!("{x}\n\tN() int"), "");
            let m_last = fill(shell, "", &format!("M() int\n\t{x}"));
            let both = fill(shell, x, "b.Reader");
            let cases = [
                ("method before last", &base, &first, m_last.clone(), m_last.clone()),
                ("method after first", &base, &first_n, last.clone(), first_n.clone()),
                (
                    "a method each",
                    &base,
                    &first_n,
                    m_last.clone(),
                    fill(shell, &format!("{x}\n\tN() int"), "M() int"),
                ),
                (
                    "another embed",
                    &base,
                    &first,
                    fill(shell, "", &format!("c.Closer\n\t{x}")),
                    fill(shell, x, "c.Closer"),
                ),
                (
                    "changed method",
                    &base,
                    &first,
                    last.replace("E() int", "E() string"),
                    first.replace("E() int", "E() string"),
                ),
                (
                    "deleted method",
                    &base,
                    &first,
                    last.replace("\tE() int\n", ""),
                    first.replace("\tE() int\n", ""),
                ),
                (
                    "replaced embed",
                    &fill(shell, "", "b.Reader"),
                    &both,
                    fill(shell, "", &format!("b.Writer\n\t{x}")),
                    fill(shell, x, "b.Writer"),
                ),
            ];
            for (case, base, ours, theirs, want) in cases {
                assert_clean_in_any_order(
                    &format!("{name}, {x}, {case}"),
                    [base, ours, &theirs],
                    &want,
                );
            }
        }
    }
}

#[test]
fn two_interfaces_added_with_another_edit_stay_two() {
    for (name, shell) in split_shells() {
        assert_clean_in_any_order(
            name,
            [
                &fill(shell, "", ""),
                &fill(shell, "a.Reader", ""),
                &fill(shell, "", "M() int\n\tb.Reader"),
            ],
            &fill(shell, "a.Reader", "M() int\n\tb.Reader"),
        );
    }
}

#[test]
fn one_interface_added_at_two_places_leaves_other_conflicts() {
    for (name, shell) in split_shells() {
        let base = fill(shell, "", "");
        let first = fill(shell, "a.Reader", "");
        let last = fill(shell, "", "a.Reader");
        assert_conflict(
            &format!("{name}, one method changed differently"),
            [
                &base,
                &first.replace("E() int", "E() string"),
                &last.replace("E() int", "E() error"),
            ],
            &["E() string", "E() error"],
        );
        let (id, by_name) = ("New(id int) error", "New(name string) error");
        assert_conflict(
            &format!("{name}, one method added differently"),
            [
                &base,
                &fill(shell, &format!("a.Reader\n\t{id}"), ""),
                &fill(shell, "", &format!("{by_name}\n\ta.Reader")),
            ],
            &[id, by_name],
        );
    }
}
