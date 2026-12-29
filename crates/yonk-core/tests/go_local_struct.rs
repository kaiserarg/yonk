//! One field added by both sides to a Go struct type declared inside a
//! function or a method (bead yonk-6l8tz).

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

/// `shell` with the line `$` replaced by four fields, and with `first` before
/// and `last` after them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let lines: String = [first, "B int", "C int", "D int", "E int", last]
        .iter()
        .filter(|f| !f.is_empty())
        .map(|f| format!("\t\t{f}\n"))
        .collect();
    shell.replace("$\n", &lines)
}

/// Base, one side with `first` and the other with `last`.
fn sides(shell: &str, first: &str, last: &str) -> [String; 3] {
    [
        fill(shell, "", ""),
        fill(shell, first, ""),
        fill(shell, "", last),
    ]
}

fn refs(texts: &[String; 3]) -> [&str; 3] {
    texts.each_ref().map(String::as_str)
}

const FUNCTION: &str =
    "package a\n\nfunc F() {\n\ttype T struct {\n$\n\t}\n\tvar t T\n\tg(t)\n}\n";

/// Where a struct type can stand inside a function.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    ("method", "package a\n\ntype R struct{}\n\nfunc (r *R) M() {\n\ttype T struct {\n$\n\t}\n\tg(T{})\n}\n"),
    ("closure", "package a\n\nfunc F() {\n\tg(func() {\n\t\ttype T struct {\n$\n\t\t}\n\t\th(T{})\n\t})\n}\n"),
    ("type group", "package a\n\nfunc F() {\n\ttype (\n\t\tK int\n\t\tT struct {\n$\n\t\t}\n\t)\n\tg(T{}, K(1))\n}\n"),
    ("variable", "package a\n\nfunc F() {\n\tvar x struct {\n$\n\t}\n\tg(x)\n}\n"),
    ("literal's type", "package a\n\nfunc F() {\n\tfor _, tt := range []struct {\n$\n\t}{\n\t\t{B: 1},\n\t} {\n\t\tg(tt)\n\t}\n}\n"),
    ("generic function", "package a\n\nfunc F[P any](p P) {\n\ttype T struct {\n$\n\t}\n\tg(T{}, p)\n}\n"),
    ("nested", "package a\n\nfunc F() {\n\ttype T struct {\n\t\tA int\n\t\tIn struct {\n$\n\t\t}\n\t\tZ int\n\t}\n\tg(T{})\n}\n"),
];

#[test]
fn one_field_with_two_types_conflicts_wherever_the_struct_is() {
    for (name, shell) in SHELLS {
        let texts = sides(shell, "N int", "N string");
        assert_conflict(name, refs(&texts), &["N int", "N string"]);
    }
}

#[test]
fn every_spelling_of_one_field_name_conflicts() {
    for (one, two) in [
        ("n int", "n string"),
        ("N int `json:\"n\"`", "N string `json:\"m\"`"),
        ("N, M int", "N string"),
        ("M, N int", "N, P string"),
        ("a.Reader", "b.Reader"),
        ("Mutex int", "sync.Mutex"),
        ("*T1", "T1 int"),
        ("p.Box[int]", "Box string"),
    ] {
        let texts = sides(FUNCTION, one, two);
        assert_conflict(one, refs(&texts), &[one, two]);
    }
}

#[test]
fn the_same_field_is_never_there_twice() {
    for (name, shell) in SHELLS {
        let texts = sides(shell, "N int", "N int");
        each_way(refs(&texts), |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches("N int").count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = texts[1].replace("E int", "E uint");
        assert_clean(name, [&texts[0], &texts[1], &more], &more);
    }
}

#[test]
fn different_fields_merge_clean() {
    for (name, shell) in SHELLS {
        let texts = sides(shell, "N int", "P string");
        let want = fill(shell, "N int", "P string");
        assert_clean(name, refs(&texts), &want);
    }
    for (one, two) in [
        ("_ int", "_ string"),
        ("N int", "n int"),
        ("a.Reader", "a.Writer"),
        ("N int", "M struct{ N int }"),
    ] {
        let texts = sides(FUNCTION, one, two);
        assert_clean(one, refs(&texts), &fill(FUNCTION, one, two));
    }
}

#[test]
fn two_structs_in_one_function_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("\ttype T struct {\n$\n\t}\n", a, "");
        let b = fill("\ttype U struct {\n$\n\t}\n", "", b);
        format!("package a\n\nfunc F() {{\n{a}{b}\tg(T{{}}, U{{}})\n}}\n")
    };
    assert_clean(
        "one struct each",
        [&text("", ""), &text("N int", ""), &text("", "N string")],
        &text("N int", "N string"),
    );
}

#[test]
fn a_field_that_an_input_repeats_is_left_alone() {
    let once = fill(FUNCTION, "", "");
    let twice = fill(FUNCTION, "N int", "N string");
    let edit = |text: &str| text.replace("C int", "C uint");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("g(t)", "g(&t)");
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

/// One side drops the literal's repeat, or keeps it: a field repeated in a
/// literal explains none in a declaration.
#[test]
fn a_repeat_in_a_literal_does_not_hide_one_in_a_declaration() {
    let text = |first: &str, last: &str, literal: &str| {
        fill(FUNCTION, first, last).replace("g(t)", &format!("g(t, {literal})"))
    };
    let (twice, once) = ("T{N: 1, N: 2}", "T{N: 1}");
    for (name, ours) in [("kept", twice), ("dropped", once)] {
        assert_conflict(
            name,
            [
                &text("", "", twice),
                &text("N int", "", ours),
                &text("", "N string", twice),
            ],
            &["N int", "N string"],
        );
    }
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    assert_conflict(
        "one place, two types",
        [
            &base,
            &fill(FUNCTION, "", "N int"),
            &fill(FUNCTION, "", "N string"),
        ],
        &["N int", "N string"],
    );
    let changed = |field: &str| base.replace("C int", field);
    assert_conflict(
        "one field changed twice",
        [&base, &changed("C uint"), &changed("C string")],
        &["C uint", "C string"],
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

/// A conflict elsewhere in the file doesn't leave the doubled field outside
/// the markers, where taking either side would keep both.
#[test]
fn a_conflict_elsewhere_does_not_hide_a_doubled_field() {
    let tagged = "package a\n\ntype T struct {\n\tA int\n\tIn struct {\n$\n\t} `json:\"in\"`\n\tZ int\n}\n";
    let shared = "package a\n\nfunc F() {\n\ttype T struct {\n$\n\t}\n\tg(T{})\n}; func s() {}\n";
    let function = |value: &str| format!("\nfunc H() int {{\n\treturn {value}\n}}\n");
    let elsewhere = [
        ("edited", [function("10"), function("20"), function("30")]),
        ("deleted", [function("10"), String::new(), function("20")]),
    ];
    let places = [("tagged member", tagged), ("shared line", shared)];
    for (place, shell) in SHELLS.iter().copied().chain(places) {
        for (other, rest) in &elsewhere {
            let mut texts = sides(shell, "N int", "N string");
            for (text, rest) in texts.iter_mut().zip(rest) {
                text.push_str(rest);
            }
            each_way(refs(&texts), |how, got| {
                let name = format!("{place}, {other} ({how})");
                let MergeOutcome::Conflict { merged, .. } = got else {
                    panic!("{name} merges clean");
                };
                for ours in [true, false] {
                    let text = take(&merged, ours);
                    assert!(
                        !(text.contains("N int") && text.contains("N string")),
                        "{name} keeps both fields:\n{merged}"
                    );
                }
            });
        }
    }
}
