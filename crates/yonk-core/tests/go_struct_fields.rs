//! One field added by both sides to a Go struct that a side also renames
//! (bead yonk-jdlih).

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

/// `shell` with `@` replaced by the struct's name and the line `$` by its
/// fields, with `first` before and `last` after them.
fn fill(shell: &str, name: &str, first: &str, last: &str) -> String {
    let fields: String = [first, "B int", "C int", "D int", "E int", last]
        .iter()
        .filter(|f| !f.is_empty())
        .map(|f| format!("\t{f}\n"))
        .collect();
    shell.replace('@', name).replace("$\n", &fields)
}

const PLAIN: &str = "package a\n\ntype @ struct {\n$\n}\n\nfunc F() {}\n";

/// Where a struct can stand.
const SHELLS: &[(&str, &str)] = &[
    ("plain", PLAIN),
    ("grouped", "package a\n\ntype (\n\t@ struct {\n$\n\t}\n\n\tZ int\n)\n\nfunc F() {}\n"),
    ("generic", "package a\n\ntype @[K any] struct {\n$\n}\n\nfunc F() {}\n"),
    ("in a function", "package a\n\nfunc F() {\n\ttype @ struct {\n$\n\t}\n\tg()\n}\n"),
];

/// Base, a side that renames `S` to `T` and adds `first` at the top, and a
/// side that adds `last` at the end.
fn renamed(shell: &str, first: &str, last: &str) -> [String; 3] {
    [
        fill(shell, "S", "", ""),
        fill(shell, "T", first, ""),
        fill(shell, "S", "", last),
    ]
}

/// The two declarations both sides add.
const CASES: &[(&str, &str)] = &[
    ("New int", "New string"),
    ("fresh int", "fresh string"),
    // The same line, at two places.
    ("New int", "New int"),
    ("A, New int", "New string"),
    ("*pkg.New", "New int"),
    ("New", "*pkg.New"),
    ("pkg.New[int]", "New string `json:\"new\"`"),
];

#[test]
fn one_field_added_by_both_sides_conflicts() {
    for (shell_name, shell) in SHELLS {
        for (first, last) in CASES {
            let texts = renamed(shell, first, last);
            let [b, o, t] = &texts;
            let name = format!("{shell_name}: {first} / {last}");
            assert_conflict(&name, [b, o, t], &[first, last]);
            let [b, o, t] = texts.map(|text| text.replace('\n', "\r\n"));
            assert_conflict(&format!("{name}, CRLF"), [&b, &o, &t], &[first, last]);
        }
    }
}

#[test]
fn both_sides_rename_the_struct() {
    for (shell_name, shell) in SHELLS {
        let [b, o, _] = renamed(shell, "New int", "");
        let t = fill(shell, "T", "", "New string");
        assert_conflict(shell_name, [&b, &o, &t], &["New int", "New string"]);
    }
}

#[test]
fn different_fields_stay_clean() {
    for (shell_name, shell) in SHELLS {
        for (first, last) in [("New int", "Other string"), ("_ int", "_ string")] {
            let [b, o, t] = renamed(shell, first, last);
            let want = fill(shell, "T", first, last);
            assert_clean(&format!("{shell_name}: {first} / {last}"), [&b, &o, &t], &want);
        }
    }
}

#[test]
fn one_name_in_two_structs_stays_clean() {
    let two = |name: &str, first: &str, last: &str| {
        let second = "\ntype U struct {\n\tP int\n\tQ int\n\tR int\n$}\n";
        let last = if last.is_empty() { String::new() } else { format!("\t{last}\n") };
        fill(PLAIN, name, first, "") + &second.replace('$', &last)
    };
    assert_clean(
        "two structs",
        [&two("S", "", ""), &two("T", "New int", ""), &two("S", "", "New string")],
        &two("T", "New int", "New string"),
    );
    let nested = "In struct {\n\t\tNew string\n\t}";
    let [b, o, t] = renamed(PLAIN, "New int", nested);
    assert_clean("nested struct", [&b, &o, &t], &fill(PLAIN, "T", "New int", nested));
}

#[test]
fn a_repeat_in_base_stays_clean() {
    let dup = PLAIN.replace("$\n", "\tX int\n\tX int\n$\n");
    let [b, o, t] = renamed(&dup, "New int", "Other int");
    let want = fill(&dup, "T", "New int", "Other int");
    assert_clean("in base", [&b, &o, &t], &want);
}

#[test]
fn one_field_at_one_place_is_never_there_twice() {
    for (shell_name, shell) in SHELLS {
        let b = fill(shell, "S", "", "");
        let o = fill(shell, "S", "", "New int");
        assert_clean(shell_name, [&b, &o, &o], &o);
        let t = fill(shell, "S", "", "New string");
        each_way([&b, &o, &t], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert!(text.matches("New ").count() < 2, "{shell_name} ({how}):\n{text}");
            }
        });
    }
}
