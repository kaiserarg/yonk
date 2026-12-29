//! One `case` added by both sides to a `switch` inside a Java method (bead
//! yonk-9zw1v), as `case X:` and as `case X ->`.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [base, ours, theirs]) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("A.java"), base, ours, theirs, &opts)
                .expect("merge never errors");
            check(&format!("{order}, {diff:?}"), got);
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

/// How an arm is written.
#[derive(Clone, Copy, Debug)]
enum Form {
    Colon,
    Arrow,
    /// The arm of a `switch` that is a value.
    Value,
}

const FORMS: [Form; 2] = [Form::Colon, Form::Arrow];

impl Form {
    fn arm(self, label: &str, value: u32) -> String {
        match self {
            Form::Colon => format!("case {label}: return {value};"),
            Form::Arrow => format!("case {label} -> {{ return {value}; }}"),
            Form::Value => format!("case {label} -> {value};"),
        }
    }

    /// `shell` with `$` replaced by four arms, `first` before and `last`
    /// after them, and `DEFAULT` by a last arm.
    fn fill(self, shell: &str, first: &str, last: &str) -> String {
        let mut arms = vec![first.to_owned()];
        for (label, value) in [("b", 1), ("c", 2), ("d", 3), ("e", 4)] {
            arms.push(self.arm(&format!("\"{label}\""), value));
        }
        arms.push(last.to_owned());
        let lines: String = arms
            .iter()
            .filter(|arm| !arm.is_empty())
            .map(|arm| format!("      {arm}\n"))
            .collect();
        let default = self.arm("", 0).replace("case ", "default");
        shell.replace("$\n", &lines).replace("DEFAULT", &default)
    }

    /// `"n"` with one body, and with another.
    fn both(self) -> (String, String) {
        (self.arm("\"n\"", 10), self.arm("\"n\"", 90))
    }
}

const METHOD: &str = "class A {\n  int f(String x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n}\n";

/// Where a `switch` can stand.
const SHELLS: &[(&str, &str)] = &[
    ("method", METHOD),
    (
        "method between members",
        "class A {\n  int a() {\n    return 1;\n  }\n\n  int f(String x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    (
        "constructor",
        "class A {\n  int a;\n\n  A(String x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    (
        "static initializer",
        "class A {\n  static String x = \"\";\n\n  static {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    (
        "static initializer at the end",
        "class A {\n  int z() {\n    return 2;\n  }\n\n  static {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n}\n",
    ),
    (
        "nested class",
        "class A {\n  static class B {\n    int f(String x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n    }\n  }\n}\n",
    ),
    (
        "enum constant",
        "enum A {\n  RED {\n    int f(String x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n    }\n  },\n  BLUE;\n\n  int f(String x) {\n    return 7;\n  }\n}\n",
    ),
    (
        "lambda field",
        "class A {\n  F f = (x) -> {\n    switch (x) {\n$\n      DEFAULT\n    }\n  };\n\n  int z() {\n    return 2;\n  }\n}\n",
    ),
    (
        "nested switch",
        "class A {\n  int f(String x, int y) {\n    switch (y) {\n      case 1: return 0;\n      default:\n    switch (x) {\n$\n      DEFAULT\n    }\n    }\n  }\n}\n",
    ),
];

const VALUE: &str =
    "class A {\n  int f(String x) {\n    return switch (x) {\n$\n      DEFAULT\n    };\n  }\n}\n";

/// Every shell in every form it can have.
fn everywhere() -> Vec<(String, Form, &'static str)> {
    let mut all = vec![("value".to_owned(), Form::Value, VALUE)];
    for form in FORMS {
        for (name, shell) in SHELLS {
            all.push((format!("{name}, {form:?}"), form, shell));
        }
    }
    all
}

#[test]
fn one_case_with_two_bodies_conflicts_wherever_the_switch_is() {
    for (name, form, shell) in everywhere() {
        let (n1, n9) = form.both();
        let base = form.fill(shell, "", "");
        let first = form.fill(shell, &n1, "");
        let last = form.fill(shell, "", &n9);
        assert_conflict(&name, [&base, &first, &last], &[&n1, &n9]);
    }
}

#[test]
fn one_case_with_one_body_is_never_there_twice() {
    for (name, form, shell) in everywhere() {
        let (n1, _) = form.both();
        let base = form.fill(shell, "", "");
        let first = form.fill(shell, &n1, "");
        let last = form.fill(shell, "", &n1);
        each_way([&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(&n1).count(), 1, "{name} ({how}):\n{text}");
            }
        });
        // At one place, next to another edit.
        let edit = |text: &str| text.replace("\"c\"", "\"cc\"");
        assert_clean(&name, [&base, &last, &edit(&last)], &edit(&last));
    }
}

#[test]
fn different_cases_merge_clean() {
    for (name, form, shell) in everywhere() {
        let (n1, _) = form.both();
        let p = form.arm("\"p\"", 90);
        assert_clean(
            &name,
            [
                &form.fill(shell, "", ""),
                &form.fill(shell, &n1, ""),
                &form.fill(shell, "", &p),
            ],
            &form.fill(shell, &n1, &p),
        );
    }
}

#[test]
fn a_shared_label_is_that_case() {
    for form in FORMS {
        let base = form.fill(METHOD, "", "");
        for (one, two) in [
            ("\"n\", \"p\"", "\"n\""),
            ("\"p\", \"n\"", "\"n\", \"q\""),
            ("(\"n\")", "/* c */ \"n\""),
        ] {
            let (one, two) = (form.arm(one, 10), form.arm(two, 90));
            let ours = form.fill(METHOD, &one, "");
            let theirs = form.fill(METHOD, "", &two);
            assert_conflict(&one, [&base, &ours, &theirs], &[&one, &two]);
        }
    }
}

/// A `switch` over patterns, with `first` before its arms and `last` after.
fn patterns(form: Form, first: &str, last: &str) -> String {
    let shell = "class A {\n  int f(Object x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n}\n";
    let types = ["B b", "C c", "D d", "E e"];
    let mut arms = vec![first.to_owned()];
    arms.extend((1..).zip(types).map(|(value, label)| form.arm(label, value)));
    arms.push(last.to_owned());
    arms.retain(|arm| !arm.is_empty());
    let lines: String = arms.iter().map(|arm| format!("      {arm}\n")).collect();
    let default = form.arm("", 0).replace("case ", "default");
    shell.replace("$\n", &lines).replace("DEFAULT", &default)
}

#[test]
fn one_guarded_case_from_both_sides_conflicts() {
    for form in FORMS {
        for label in ["Nn a when a.r() > 10", "Nn(int r) when r > 10"] {
            let one = form.arm(label, 10);
            for (name, two) in [
                ("one body", one.clone()),
                ("two bodies", form.arm(label, 90)),
            ] {
                assert_conflict(
                    &format!("{label}, {name}, {form:?}"),
                    [
                        &patterns(form, "", ""),
                        &patterns(form, &one, ""),
                        &patterns(form, "", &two),
                    ],
                    &[&one, &two],
                );
            }
        }
    }
}

#[test]
fn one_guarded_case_under_two_names_conflicts() {
    for form in FORMS {
        for (first, second) in [
            ("Nn a when a.r() > 10", "Nn z when z.r() > 10"),
            ("Nn(int r) when r > 10", "Nn(int s) when s > 10"),
        ] {
            let one = form.arm(first, 10);
            for value in [10, 90] {
                let two = form.arm(second, value);
                assert_conflict(
                    &format!("{first}, {second}, {value}, {form:?}"),
                    [
                        &patterns(form, "", ""),
                        &patterns(form, &one, ""),
                        &patterns(form, "", &two),
                    ],
                    &[&one, &two],
                );
            }
        }
    }
}

#[test]
fn guards_that_only_look_alike_merge_clean() {
    for form in FORMS {
        for (first, second) in [
            // The first `z` is not the one that the pattern binds.
            ("Nn a when z.r() > 10", "Nn z when z.r() > 10"),
            ("Nn a when a.r() > 10", "Nn z when z.r() > 5"),
        ] {
            let (one, two) = (form.arm(first, 10), form.arm(second, 90));
            assert_clean(
                &format!("{first}, {second}, {form:?}"),
                [
                    &patterns(form, "", ""),
                    &patterns(form, &one, ""),
                    &patterns(form, "", &two),
                ],
                &patterns(form, &one, &two),
            );
        }
    }
}

const PARAMETER: &str =
    "class A {\n  int f(Color x) {\n    switch (x) {\n$\n      DEFAULT\n    }\n  }\n}\n";

/// A `switch` over constants in `shell`, with `first` before its arms and
/// `last` after.
fn constants(form: Form, shell: &str, first: &str, last: &str) -> String {
    let text = form.fill(shell, first, last);
    ["b", "c", "d", "e"].iter().fold(text, |text, label| {
        text.replace(&format!("\"{label}\""), &label.to_uppercase())
    })
}

#[test]
fn an_enum_constant_with_and_without_its_type_conflicts() {
    for form in FORMS {
        let one = form.arm("RED", 10);
        for value in [10, 90] {
            let two = form.arm("Color.RED", value);
            assert_conflict(
                &format!("{value}, {form:?}"),
                [
                    &constants(form, PARAMETER, "", ""),
                    &constants(form, PARAMETER, &one, ""),
                    &constants(form, PARAMETER, "", &two),
                ],
                &[&one, &two],
            );
        }
    }
}

#[test]
fn constants_that_may_differ_merge_clean() {
    let number = PARAMETER.replace("Color x", "int x");
    let field = PARAMETER.replace("  int f(Color x)", "  Color x;\n\n  int f()");
    for form in FORMS {
        for (name, shell, label) in [
            ("another constant", PARAMETER, "Color.BLUE"),
            ("another type", PARAMETER, "Shade.RED"),
            ("a number", number.as_str(), "Color.RED"),
            ("a field", field.as_str(), "Color.RED"),
        ] {
            let (one, two) = (form.arm("RED", 10), form.arm(label, 90));
            assert_clean(
                &format!("{name}, {form:?}"),
                [
                    &constants(form, shell, "", ""),
                    &constants(form, shell, &one, ""),
                    &constants(form, shell, "", &two),
                ],
                &constants(form, shell, &one, &two),
            );
        }
    }
}

#[test]
fn different_guards_merge_clean() {
    for form in FORMS {
        let one = form.arm("Nn a when a.r() > 10", 10);
        for label in ["Nn a when a.r() > 5", "Nn a"] {
            let two = form.arm(label, 90);
            assert_clean(
                &format!("{label}, {form:?}"),
                [
                    &patterns(form, "", ""),
                    &patterns(form, &one, ""),
                    &patterns(form, "", &two),
                ],
                &patterns(form, &one, &two),
            );
        }
    }
}

#[test]
fn two_switches_in_one_method_are_not_mixed_up() {
    for form in FORMS {
        let (n1, n9) = form.both();
        let beside = |a: &str, b: &str| {
            let a = form.fill("    switch (x) {\n$\n    }\n", a, "");
            let b = form.fill("    switch (y) {\n$\n    }\n", "", b);
            format!("class A {{\n  int f(String x, String y) {{\n{a}{b}    return 0;\n  }}\n}}\n")
        };
        let nested = |a: &str, b: &str| {
            let inner = form.fill("        switch (y) {\n$\n        }\n", "", b);
            let (open, close) = match form {
                Form::Colon => (":", ""),
                _ => (" -> {", "      }\n"),
            };
            let outer = form.fill("    switch (x) {\n$\n", a, "");
            format!("class A {{\n  int f(String x, String y) {{\n{outer}      case \"z\"{open}\n{inner}{close}    }}\n    return 0;\n  }}\n}}\n")
        };
        assert_clean(
            &format!("side by side, {form:?}"),
            [&beside("", ""), &beside(&n1, ""), &beside("", &n9)],
            &beside(&n1, &n9),
        );
        assert_clean(
            &format!("outer and nested, {form:?}"),
            [&nested("", ""), &nested(&n1, ""), &nested("", &n9)],
            &nested(&n1, &n9),
        );
    }
}

#[test]
fn a_case_that_an_input_repeats_is_left_alone() {
    for form in FORMS {
        let (n1, n9) = form.both();
        let once = form.fill(METHOD, "", "");
        let twice = form.fill(METHOD, &n1, &n9);
        let edit = |text: &str| text.replace("return 2;", "return 5;");
        // Both sides change the method, so its result is looked at.
        let other = |text: &str| text.replace("switch (x)", "switch  (x)");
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
}

#[test]
fn what_conflicted_before_still_does() {
    for form in FORMS {
        let (n1, n9) = form.both();
        let base = form.fill(METHOD, "", "");
        assert_conflict(
            "one place, two bodies",
            [
                &base,
                &form.fill(METHOD, "", &n1),
                &form.fill(METHOD, "", &n9),
            ],
            &[&n1, &n9],
        );
        let changed = |body: &str| base.replace("return 2;", body);
        assert_conflict(
            "one body changed twice",
            [&base, &changed("return 5;"), &changed("return 6;")],
            &["return 5;", "return 6;"],
        );
    }
}

/// The method's unit is not merged by itself here: the class shares a line
/// with another one, or one side adds a class.
#[test]
fn line_merge_fallbacks_are_checked_too() {
    for form in FORMS {
        let (n1, n9) = form.both();
        let base = form.fill(METHOD, "", "");
        let ours = form.fill(METHOD, &n1, "");
        let theirs = form.fill(METHOD, "", &n9);
        let shared = |text: &str| format!("{} class S {{}}\n", text.trim_end());
        assert_conflict(
            "shared line",
            [&shared(&base), &shared(&ours), &shared(&theirs)],
            &[&n1, &n9],
        );
        let small = "\nclass H {\n  int h(int a) {\n    return a * 2;\n  }\n}\n";
        assert_conflict(
            "added class",
            [&base, &format!("{ours}{small}"), &theirs],
            &[&n1, &n9],
        );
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
    let class = |value: &str| {
        format!("\nclass K {{\n  int a() {{\n    return {value};\n  }}\n\n  int z() {{\n    return 0;\n  }}\n}}\n")
    };
    let elsewhere = [
        ("deleted class", [class("1"), String::new(), class("2")]),
        ("edited method", [class("1"), class("2"), class("3")]),
    ];
    for form in FORMS {
        let (n1, n9) = form.both();
        let base = form.fill(METHOD, "", "");
        let first = form.fill(METHOD, &n1, "");
        let last = form.fill(METHOD, "", &n9);
        for shared in [false, true] {
            for (other, [b, o, t]) in &elsewhere {
                let texts = [(&base, b), (&first, o), (&last, t)].map(|(text, rest)| {
                    let tail = if shared { " class S {}\n" } else { "\n" };
                    format!("{}{tail}{rest}", text.trim_end())
                });
                each_way(texts.each_ref().map(String::as_str), |how, got| {
                    let name = format!("{form:?}, shared line: {shared}, {other} ({how})");
                    let MergeOutcome::Conflict { merged, .. } = got else {
                        panic!("{name} merges clean");
                    };
                    for ours in [true, false] {
                        let text = take(&merged, ours);
                        assert!(
                            !(text.contains(&n1) && text.contains(&n9)),
                            "{name} keeps both cases:\n{merged}"
                        );
                    }
                });
            }
        }
    }
}
