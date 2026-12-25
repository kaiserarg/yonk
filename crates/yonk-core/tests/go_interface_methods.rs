//! One method added by both sides to a Go interface (bead yonk-iwa9h).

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

const ID: &str = "New(id int) error";
const NAME: &str = "New(name string) error";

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

/// Interfaces with a type union, which the parser keeps whole.
const UNIONS: &[(&str, &str)] = &[
    (
        "union",
        "package p\n\ntype S interface {\n\t~int | ~string\n$\n}\n",
    ),
    (
        "union in a group",
        "package p\n\ntype (\n\tA int\n\n\tS interface {\n\t~int | ~string\n$\n\t}\n)\n",
    ),
];

#[test]
fn one_method_with_two_signatures_conflicts() {
    for (name, shell) in SHELLS.iter().chain(UNIONS) {
        let base = fill(shell, "", "");
        for (place, ours, theirs) in [
            ("apart", fill(shell, ID, ""), fill(shell, "", NAME)),
            ("at one place", fill(shell, "", ID), fill(shell, "", NAME)),
        ] {
            assert_conflict(
                &format!("{name}, {place}"),
                [&base, &ours, &theirs],
                &[ID, NAME],
            );
        }
    }
}

#[test]
fn a_renamed_interface_conflicts() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, ID, "")
            .replace("S interface", "T interface")
            .replace("s interface", "t interface");
        assert_ne!(ours, fill(shell, ID, ""));
        assert_conflict(name, [&base, &ours, &fill(shell, "", NAME)], &[ID, NAME]);
    }
}

#[test]
fn one_line_from_both_sides_is_never_there_twice() {
    for (name, shell) in SHELLS.iter().chain(UNIONS) {
        let base = fill(shell, "", "");
        let first = fill(shell, ID, "");
        each_way([&base, &first, &fill(shell, "", ID)], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(ID).count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("E() int", "E() string");
        assert_clean(name, [&base, &first, &more], &more);
    }
}

#[test]
fn different_methods_merge_clean() {
    for (name, shell) in SHELLS.iter().chain(UNIONS) {
        let old = "Old(name string) error";
        assert_clean(
            name,
            [
                &fill(shell, "", ""),
                &fill(shell, ID, ""),
                &fill(shell, "", old),
            ],
            &fill(shell, ID, old),
        );
    }
}

#[test]
fn two_interfaces_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let second = fill("\ntype T interface {\n$\n}\n", "", b);
        format!("{}{second}", fill(EXPORTED, a, ""))
    };
    assert_clean(
        "New in S and in T",
        [&text("", ""), &text(ID, ""), &text("", NAME)],
        &text(ID, NAME),
    );
}

#[test]
fn embedded_interfaces_and_unions_merge_as_before() {
    let sides = |first: &str, last: &str| {
        [("", ""), (first, ""), ("", last)].map(|(f, l)| fill(EXPORTED, f, l))
    };
    let [base, ours, theirs] = sides("io.Reader", "fmt.Stringer");
    assert_clean(
        "two embedded interfaces",
        [&base, &ours, &theirs],
        &fill(EXPORTED, "io.Reader", "fmt.Stringer"),
    );
    // An embedded interface has no name of its own, so Go allows both.
    let [base, ours, theirs] = sides("a.Reader", "b.Reader");
    assert_clean(
        "one last name",
        [&base, &ours, &theirs],
        &fill(EXPORTED, "a.Reader", "b.Reader"),
    );
    for (name, shell) in UNIONS {
        let base = fill(shell, "", "");
        let ours = base.replace("B() int", "B() string");
        let theirs = base.replace("E() int", "E() string");
        let want = ours.replace("E() int", "E() string");
        assert_clean(name, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn a_method_that_an_input_repeats_is_left_alone() {
    let twice = fill(EXPORTED, ID, NAME);
    let ours = twice.replace("B() int", "B() string");
    let theirs = twice.replace("E() int", "E() string");
    let want = ours.replace("E() int", "E() string");
    assert_clean("base repeats it", [&twice, &ours, &theirs], &want);

    let function = |value: u8| format!("\nfunc g() int {{\n\treturn {value}\n}}\n");
    let once = fill(EXPORTED, "", "");
    assert_clean(
        "one side repeats it",
        [
            &format!("{once}{}", function(1)),
            &format!("{twice}{}", function(1)),
            &format!("{once}{}", function(2)),
        ],
        &format!("{twice}{}", function(2)),
    );
}
