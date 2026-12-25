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
