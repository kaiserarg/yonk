//! One arm added by both sides to a `match` inside a Rust function or method
//! (bead yonk-2nwwr).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.rs"), base, ours, theirs, &opts).expect("merge never errors")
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

/// `shell` with the line `$` replaced by four arms, `first` before and `last`
/// after them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = |arm: &str| match arm {
        "" => String::new(),
        a => format!("        {a}\n"),
    };
    let arms = format!(
        "{}        \"b\" => 1,\n        \"c\" => 2,\n        \"d\" => 3,\n        \"e\" => 4,\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &arms)
}

const N1: &str = "\"n\" => 10,";
const N9: &str = "\"n\" => 90,";

const FUNCTION: &str = "pub fn f(x: &str) -> u8 {\n    match x {\n$\n        _ => 0,\n    }\n}\n";

/// Where a `match` can stand.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    (
        "method",
        "impl C {\n    fn a(&self) -> u8 {\n        1\n    }\n\n    fn m(&self, x: &str) -> u8 {\n        match x {\n$\n        _ => 0,\n        }\n    }\n\n    fn z(&self) -> u8 {\n        2\n    }\n}\n",
    ),
    (
        "trait default method",
        "trait T {\n    fn m(&self, x: &str) -> u8 {\n        match x {\n$\n        _ => 0,\n        }\n    }\n}\n",
    ),
    (
        "test module",
        "#[cfg(test)]\nmod tests {\n    use super::*;\n\n    fn m(x: &str) -> u8 {\n        match x {\n$\n        _ => 0,\n        }\n    }\n}\n",
    ),
    (
        "let",
        "fn f(x: &str) -> u8 {\n    let v = match x {\n$\n        _ => 0,\n    };\n    v + 1\n}\n",
    ),
    (
        "nested match",
        "fn f(x: &str, y: u8) -> u8 {\n    match y {\n        7 => 70,\n        _ => match x {\n$\n        _ => 0,\n        },\n    }\n}\n",
    ),
];

#[test]
fn one_arm_with_two_bodies_conflicts_wherever_the_match_is() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, N1, "");
        let theirs = fill(shell, "", N9);
        assert_conflict(name, [&base, &ours, &theirs], &[N1, N9]);
    }
}

#[test]
fn one_arm_with_one_body_is_never_there_twice() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let first = fill(shell, N1, "");
        let last = fill(shell, "", N1);
        each_way([&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(N1).count(), 1, "{name} ({how})\n{text}");
            }
        });
        // At one place, with another edit so that the sides differ.
        let more = first.replace("=> 4,", "=> 5,");
        assert_clean(name, [&base, &first, &more], &more);
    }
}

#[test]
fn different_arms_merge_clean() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, N1, "");
        let theirs = fill(shell, "", "\"p\" => 90,");
        let want = fill(shell, N1, "\"p\" => 90,");
        assert_clean(name, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn guards_and_cfgs_make_another_arm() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        ("\"n\" if p() => 10,", "\"n\" if q() => 90,"),
        ("\"n\" if p() => 10,", N9),
        (N1, "\"n\" if p() => 90,"),
        (
            "#[cfg(unix)]\n        \"n\" => 10,",
            "#[cfg(not(unix))]\n        \"n\" => 90,",
        ),
        ("#[cfg(unix)]\n        \"n\" => 10,", N9),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        let want = fill(FUNCTION, first, last);
        assert_clean(first, [&base, &ours, &theirs], &want);
    }
    for (first, last) in [
        ("\"n\" if p() => 10,", "\"n\" if p() => 90,"),
        (
            "#[cfg(unix)]\n        \"n\" => 10,",
            "#[cfg(unix)]\n        \"n\" => 90,",
        ),
        ("\"m\" | \"n\" => 10,", N9),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        assert_conflict(first, [&base, &ours, &theirs], &["=> 10,", "=> 90,"]);
    }
}

#[test]
fn two_matches_in_one_function_are_not_mixed_up() {
    let siblings = |a: &str, b: &str| {
        let a = fill("    let a = match x {\n$\n        _ => 0,\n    };\n", a, "");
        let b = fill("    let b = match y {\n$\n        _ => 0,\n    };\n", "", b);
        format!("fn f(x: &str, y: &str) -> u8 {{\n{a}{b}    a + b\n}}\n")
    };
    let nested = |a: &str, b: &str| {
        let inner = fill(
            "        _ => match y {\n$\n            _ => 0,\n        },\n",
            "",
            b,
        );
        let outer = fill("    match x {\n$\n@    }\n", a, "");
        format!(
            "fn f(x: &str, y: &str) -> u8 {{\n{}}}\n",
            outer.replace('@', &inner)
        )
    };
    for (name, text) in [
        ("siblings", &siblings as &dyn Fn(&str, &str) -> String),
        ("outer and nested", &nested),
    ] {
        assert_clean(
            name,
            [&text("", ""), &text(N1, ""), &text("", N9)],
            &text(N1, N9),
        );
    }
}

#[test]
fn an_arm_that_an_input_repeats_is_left_alone() {
    let once = fill(FUNCTION, "", "");
    let twice = fill(FUNCTION, N1, N9);
    let edit = |text: &str| text.replace("=> 2,", "=> 5,");
    // Both sides change the function, so its result is looked at.
    let other = |text: &str| text.replace("match x", "match  x");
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
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    assert_conflict(
        "one place, two bodies",
        [&base, &fill(FUNCTION, "", N1), &fill(FUNCTION, "", N9)],
        &[N1, N9],
    );
    let changed = |body: &str| base.replace("=> 2,", body);
    assert_conflict(
        "one body changed twice",
        [&base, &changed("=> 5,"), &changed("=> 6,")],
        &["=> 5,", "=> 6,"],
    );
}

/// A function that the parser splits into its opening and one unit for each
/// arm: `@` stands for its dispatch arms.
const SPLIT: &[(&str, &str)] = &[
    (
        "function",
        "pub fn run(c: E, x: &str) -> u8 {\n<    match c {\n@    }\n}\n",
    ),
    (
        "last method",
        "impl C {\n    fn a(&self) -> u8 {\n        1\n    }\n\n    fn run(&self, c: E, x: &str) -> u8 {\n<    match c {\n@    }\n    }\n}\n",
    ),
    (
        "only method",
        "impl C {\n    fn run(&self, c: E, x: &str) -> u8 {\n<    match c {\n@    }\n    }\n}\n",
    ),
    (
        "method between members",
        "impl C {\n    fn a(&self) -> u8 {\n        1\n    }\n\n    fn run(&self, c: E, x: &str) -> u8 {\n<    match c {\n@    }\n    }\n\n    fn z(&self) -> u8 {\n        2\n    }\n}\n",
    ),
];

const DISPATCH: &str = "        E::A => 1,\n        E::B => 2,\n        E::C => 3,\n";

#[test]
fn a_dispatch_arm_added_twice_conflicts() {
    for (name, shell) in SPLIT {
        let text = |first: &str, last: &str| {
            shell
                .replace('<', "")
                .replace('@', &format!("{first}{DISPATCH}{last}"))
        };
        let [one, two] = ["        E::N => 10,\n", "        E::N => 90,\n"];
        assert_conflict(
            name,
            [&text("", ""), &text(one, ""), &text("", two)],
            &["E::N => 10,", "E::N => 90,"],
        );
    }
}

#[test]
fn other_matches_of_a_split_function_are_checked() {
    let let_match = "    let v = match x {\n$\n        _ => 0,\n    };\n";
    let nested = "        E::B => match x {\n$\n        _ => 0,\n        },\n";
    for (name, shell) in SPLIT {
        let before = shell.replace('<', let_match).replace('@', DISPATCH);
        let shell = shell.replace('<', "");
        let first = DISPATCH.replace("        E::A => 1,\n", &nested.replace("E::B", "E::A"));
        let middle = DISPATCH.replace("        E::B => 2,\n", nested);
        let last = DISPATCH.replace("        E::C => 3,\n", &nested.replace("E::B", "E::C"));
        let after = shell.replace("@    }\n", &format!("@    }};\n{let_match}    v\n"));
        for (place, shell) in [
            ("before", before),
            ("in the first arm", shell.replace('@', &first)),
            ("in a middle arm", shell.replace('@', &middle)),
            ("in the last arm", shell.replace('@', &last)),
            ("after", after.replace('@', DISPATCH)),
        ] {
            let name = format!("{name}, {place}");
            let base = fill(&shell, "", "");
            let ours = fill(&shell, N1, "");
            let theirs = fill(&shell, "", N9);
            assert_conflict(&name, [&base, &ours, &theirs], &[N1, N9]);
            let other = "\"p\" => 90,";
            assert_clean(
                &name,
                [&base, &ours, &fill(&shell, "", other)],
                &fill(&shell, N1, other),
            );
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

/// A conflict elsewhere in the file doesn't leave the doubled arm outside the
/// markers, where taking either side would keep both arms.
#[test]
fn a_conflict_elsewhere_does_not_hide_a_doubled_arm() {
    let method = |value: &str| {
        format!("\nimpl K {{\n    fn a(&self) -> u8 {{\n        {value}\n    }}\n\n    fn z(&self) -> u8 {{\n        0\n    }}\n}}\n")
    };
    let function = |value: &str| format!("\nfn h() -> u8 {{\n    {value}\n}}\n");
    let elsewhere = [
        ("deleted impl", [method("1"), String::new(), method("2")]),
        ("edited method", [method("1"), method("2"), method("3")]),
        (
            "edited function",
            [function("1"), function("2"), function("3")],
        ),
    ];
    for (name, shell) in SHELLS {
        for (other, [b, o, t]) in &elsewhere {
            let texts = [("", "", b), (N1, "", o), ("", N9, t)]
                .map(|(first, last, rest)| format!("{}{rest}", fill(shell, first, last)));
            each_way(texts.each_ref().map(String::as_str), |how, got| {
                let name = format!("{name}, {other} ({how})");
                let MergeOutcome::Conflict { merged, .. } = got else {
                    panic!("{name} merges clean");
                };
                for ours in [true, false] {
                    let text = take(&merged, ours);
                    assert!(
                        !(text.contains(N1) && text.contains(N9)),
                        "{name} keeps both arms:\n{merged}"
                    );
                }
            });
        }
    }
}
