//! One `case` added by both sides to a Go `switch` (bead yonk-le3ap).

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
fn each_way(
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        check(&format!("as is, {diff:?}"), merge([base, ours, theirs], diff));
        check(
            &format!("swapped, {diff:?}"),
            merge([base, theirs, ours], diff),
        );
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

/// `shell` with the line `$` replaced by four cases, `first` before and `last`
/// after them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let cases = format!(
        "{first}\tcase \"b\":\n\t\treturn 1\n\tcase \"c\":\n\t\treturn 2\n\tcase \"d\":\n\t\treturn 3\n\tcase \"e\":\n\t\treturn 4\n{last}"
    );
    shell.replace("$\n", &cases)
}

/// A case for `values` that returns `body`.
fn arm(values: &str, body: &str) -> String {
    format!("\tcase {values}:\n\t\treturn {body}\n")
}

/// `shell` as base, with `first` before the cases, with `last` after them, and
/// with both.
fn versions(shell: &str, first: &str, last: &str) -> [String; 4] {
    [("", ""), (first, ""), ("", last), (first, last)].map(|(a, b)| fill(shell, a, b))
}

const N1: &str = "\tcase \"n\":\n\t\treturn 10\n";
const N9: &str = "\tcase \"n\":\n\t\treturn 90\n";

const FUNCTION: &str =
    "package p\n\nfunc f(x string) int {\n\tswitch x {\n$\n\t}\n\treturn 0\n}\n";
const TYPES: &str =
    "package p\n\nfunc f(x any) int {\n\tswitch x.(type) {\n$\n\t}\n\treturn 0\n}\n";

/// Where a `switch` can stand.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    (
        "method",
        "package p\n\ntype T struct{}\n\nfunc (t *T) m(x string) int {\n\tswitch x {\n$\n\t}\n\treturn 0\n}\n",
    ),
    (
        "closure",
        "package p\n\nfunc f() func(string) int {\n\treturn func(x string) int {\n\t\tswitch x {\n$\n\t\t}\n\t\treturn 0\n\t}\n}\n",
    ),
    (
        "function variable",
        "package p\n\nvar f = func(x string) int {\n\tswitch x {\n$\n\t}\n\treturn 0\n}\n",
    ),
    (
        "variable of a group",
        "package p\n\nvar (\n\tg = 1\n\n\th func(string) int = func(x string) int {\n\t\tswitch x {\n$\n\t\t}\n\t\treturn 0\n\t}\n)\n",
    ),
    (
        "nested switch",
        "package p\n\nfunc f(x, y string) int {\n\tswitch y {\n\tcase \"y\":\n\t\treturn 0\n\tcase \"z\":\n\t\tswitch x {\n$\n\t\t}\n\t}\n\treturn 0\n}\n",
    ),
    (
        "initializer",
        "package p\n\nfunc f() int {\n\tswitch y := g(); y {\n$\n\t}\n\treturn 0\n}\n",
    ),
];

#[test]
fn one_case_with_two_bodies_conflicts_wherever_the_switch_is() {
    for (name, shell) in SHELLS {
        let [base, ours, theirs, _] = versions(shell, N1, N9);
        assert_conflict(name, [&base, &ours, &theirs], &[N1, N9]);
    }
}

/// `TYPES` with cases of types, `first` before and `last` after them.
fn fill_types(first: &str, last: &str) -> String {
    let mut text = fill(TYPES, first, last);
    for (value, ty) in [("b", "bool"), ("c", "byte"), ("d", "float64"), ("e", "int")] {
        text = text.replace(&format!("\"{value}\""), ty);
    }
    text
}

#[test]
fn a_type_that_both_sides_add_conflicts() {
    for (one, two) in [("*T", "*T"), ("error, *T", "*T"), ("p.T", "[]int, (p.T)")] {
        let (first, last) = (arm(one, "10"), arm(two, "90"));
        assert_conflict(
            one,
            [
                &fill_types("", ""),
                &fill_types(&first, ""),
                &fill_types("", &last),
            ],
            &[&first, &last],
        );
    }
    let (first, last) = (arm("T", "10"), arm("*T", "90"));
    assert_clean(
        "two types",
        [
            &fill_types("", ""),
            &fill_types(&first, ""),
            &fill_types("", &last),
        ],
        &fill_types(&first, &last),
    );
}

#[test]
fn every_spelling_of_a_case_is_that_case() {
    for (one, two) in [
        ("\"n\"", "`n`"),
        ("(9)", "9"),
        ("/* c */ 9", "9"),
        ("-1", "-1"),
        ("'k'", "'k'"),
        ("pkg.Z", "pkg.Z"),
    ] {
        let (first, last) = (arm(one, "10"), arm(two, "90"));
        let [base, ours, theirs, _] = versions(FUNCTION, &first, &last);
        assert_conflict(one, [&base, &ours, &theirs], &[&first, &last]);
    }
}

#[test]
fn a_case_with_several_values_clashes_on_any_of_them() {
    for (one, two) in [
        ("\"m\", \"n\"", "\"n\", \"o\""),
        ("\"n\", \"m\"", "\"o\", \"n\""),
        ("\"m\", \"n\"", "\"n\""),
    ] {
        let (first, last) = (arm(one, "10"), arm(two, "90"));
        let [base, ours, theirs, _] = versions(FUNCTION, &first, &last);
        assert_conflict(one, [&base, &ours, &theirs], &[&first, &last]);
    }
    let (first, last) = (arm("\"m\", \"n\"", "10"), arm("\"o\", \"p\"", "90"));
    let [base, ours, theirs, want] = versions(FUNCTION, &first, &last);
    assert_clean("no value in both", [&base, &ours, &theirs], &want);
}

#[test]
fn one_case_with_one_body_is_never_there_twice() {
    for (name, shell) in SHELLS {
        let [base, first, last, _] = versions(shell, N1, N1);
        each_way([&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(N1).count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("return 4\n", "return 5\n");
        assert_clean(name, [&base, &first, &more], &more);
    }
}

#[test]
fn different_cases_merge_clean() {
    for (name, shell) in SHELLS {
        for (one, two) in [
            ("\"n\"", "\"p\""),
            ("1", "\"1\""),
            // Each call may give another value.
            ("f()", "f()"),
        ] {
            let [base, ours, theirs, want] = versions(shell, &arm(one, "10"), &arm(two, "90"));
            assert_clean(name, [&base, &ours, &theirs], &want);
        }
    }
}

#[test]
fn a_switch_without_a_tag_is_left_alone() {
    for head in ["switch {", "switch x := g(); {", "switch true {"] {
        let shell = FUNCTION.replace("switch x {", head);
        let [base, ours, theirs, want] = versions(&shell, &arm("ok", "10"), &arm("ok", "90"));
        assert_clean(head, [&base, &ours, &theirs], &want);
    }
    let text = |first: &str, last: &str| {
        let mut text = fill(&FUNCTION.replace("switch x {", "select {"), first, last);
        for value in ["b", "c", "d", "e"] {
            text = text.replace(&format!("\"{value}\""), &format!("<-{value}"));
        }
        text
    };
    let (first, last) = (arm("<-n", "10"), arm("<-n", "90"));
    assert_clean(
        "select",
        [&text("", ""), &text(&first, ""), &text("", &last)],
        &text(&first, &last),
    );
}

#[test]
fn two_switches_in_one_function_are_not_mixed_up() {
    let in_function =
        |body: &str| format!("package p\n\nfunc f(x, y string) int {{\n{body}\treturn 0\n}}\n");
    let text = |a: &str, b: &str| {
        let a = fill("\tswitch x {\n$\n\t}\n", a, "");
        let b = fill("\tswitch y {\n$\n\t}\n", "", b);
        in_function(&format!("{a}{b}"))
    };
    assert_clean(
        "one switch each",
        [&text("", ""), &text(N1, ""), &text("", N9)],
        &text(N1, N9),
    );
    let text = |a: &str, b: &str| {
        let inner = fill("\t\tswitch y {\n$\n\t\t}\n", "", b);
        let outer = fill("\tswitch x {\n$\n\tcase \"z\":\n@\t}\n", a, "");
        in_function(&outer.replace('@', &inner))
    };
    assert_clean(
        "outer and nested",
        [&text("", ""), &text(N1, ""), &text("", N9)],
        &text(N1, N9),
    );
}

#[test]
fn a_case_that_an_input_repeats_is_left_alone() {
    let [once, _, _, twice] = versions(FUNCTION, N1, N9);
    let edit = |text: &str| text.replace("return 2\n", "return 5\n");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("return 0\n", "return 7\n");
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
fn a_repeat_in_one_switch_does_not_hide_a_new_one_in_another() {
    let shell = FUNCTION.replace(
        "\tswitch x {\n",
        "\tswitch y {\n\tcase \"n\":\n\t\tg()\n\tcase \"n\":\n\t\th()\n\t}\n\tswitch x {\n",
    );
    let [base, ours, theirs, _] = versions(&shell, N1, N9);
    assert_conflict("second switch", [&base, &ours, &theirs], &[N1, N9]);
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    assert_conflict(
        "one place, two bodies",
        [&base, &fill(FUNCTION, "", N1), &fill(FUNCTION, "", N9)],
        &["return 10\n", "return 90\n"],
    );
    let changed = |body: &str| base.replace("return 2\n", body);
    assert_conflict(
        "one body changed twice",
        [&base, &changed("return 5\n"), &changed("return 6\n")],
        &["return 5\n", "return 6\n"],
    );
}

/// Where the other side adds a similar function, git's line merge can put one
/// case in that new `switch`: clean, with no case repeated.
#[test]
fn a_case_never_moves_to_a_similar_switch_the_other_side_added() {
    let function = FUNCTION.trim_start_matches("package p\n\n");
    let base = fill(function, "", "");
    let added = base.replace("func f", "func g");
    for (one, two) in [(N1, N9), (N1, N1)] {
        let last = fill(function, "", one);
        let first = fill(function, two, "");
        for (ours, theirs) in [
            (last.clone(), format!("{first}\n{added}")),
            (first.clone(), format!("{last}\n{added}")),
            (last.clone(), format!("{added}\n{first}")),
            (first.clone(), format!("{added}\n{last}")),
        ] {
            let texts = [&base, &ours, &theirs].map(|text| format!("package p\n\n{text}"));
            assert_conflict("function", texts.each_ref().map(String::as_str), &[one, two]);
        }
    }
}
