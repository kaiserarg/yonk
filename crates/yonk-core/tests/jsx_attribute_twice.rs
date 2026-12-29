//! One attribute added by both sides to one JSX element at different places
//! (bead yonk-6eepw).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const ALL: &[&str] = &["a.tsx", "a.jsx", "a.js"];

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

/// `shell` with `$` replaced by four attributes, one per line, `first` before
/// and `last` after them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = |attribute: &str| match attribute {
        "" => String::new(),
        a => format!("      {a}\n"),
    };
    let attributes = format!(
        "{}      b={{2}}\n      c={{3}}\n      d={{4}}\n      e={{5}}\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &attributes)
}

const FUNCTION: &str = "export function F() {\n  return (\n    <Foo\n$\n    />\n  );\n}\n";

/// Where an element can stand.
const SHELLS: &[(&str, &str)] = &[
    ("function", FUNCTION),
    (
        "arrow",
        "export const F = () => {\n  return (\n    <Foo\n$\n    />\n  );\n};\n",
    ),
    (
        "render method",
        "class C extends R {\n  render() {\n    return (\n    <Foo\n$\n    />\n    );\n  }\n}\n",
    ),
    ("top-level const", "export const x = (\n    <Foo\n$\n    />\n);\n"),
    (
        "nested element with children",
        "function F() {\n  return (\n    <P k={1}>\n    <Foo\n$\n    >\n      text\n    </Foo>\n    </P>\n  );\n}\n",
    ),
];

#[test]
fn one_attribute_with_two_values_conflicts_wherever_the_element_is() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        let ours = fill(shell, "size={1}", "");
        let theirs = fill(shell, "", "size={9}");
        assert_conflict(name, ALL, [&base, &ours, &theirs], &["size={1}", "size={9}"]);
    }
}

#[test]
fn every_form_of_an_attribute_counts() {
    let base = fill(FUNCTION, "", "");
    for (first, last) in [
        ("size", "size={9}"),
        ("size=\"p\"", "size={9}"),
        ("data-size={1}", "data-size={9}"),
        ("xlink:href=\"p\"", "xlink:href=\"q\""),
    ] {
        let ours = fill(FUNCTION, first, "");
        let theirs = fill(FUNCTION, "", last);
        assert_conflict(first, ALL, [&base, &ours, &theirs], &[first, last]);
    }
}

#[test]
fn two_elements_in_one_component_are_not_mixed_up() {
    let text = |a: &str, b: &str| {
        let a = fill("    <Foo\n$\n    />\n", a, "");
        let b = fill("    <Foo\n$\n    />\n", "", b);
        format!("export function F() {{\n  return (\n    <P>\n{a}{b}    </P>\n  );\n}}\n")
    };
    assert_clean(
        "one attribute each",
        ALL,
        [&text("", ""), &text("size={1}", ""), &text("", "size={9}")],
        &text("size={1}", "size={9}"),
    );
}

#[test]
fn spreads_and_different_names_merge_clean() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        for (first, last) in [
            ("{...size}", "{...size}"),
            ("{...size}", "size={9}"),
            ("size={1}", "kind={9}"),
            ("size={1}", "Size={9}"),
            ("a:size=\"p\"", "b:size=\"q\""),
        ] {
            let ours = fill(shell, first, "");
            let theirs = fill(shell, "", last);
            let want = fill(shell, first, last);
            let name = format!("{name}: {first} {last}");
            assert_clean(&name, ALL, [&base, &ours, &theirs], &want);
        }
    }
}

#[test]
fn the_same_line_from_both_sides_is_never_there_twice() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "");
        for line in ["size={1}", "size"] {
            let first = fill(shell, line, "");
            let last = fill(shell, "", line);
            each_way(ALL, [&base, &first, &last], |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    assert_eq!(text.matches(line).count(), 1, "{name} ({how})\n{text}");
                }
            });
            // At one place, with another edit so that the sides differ.
            let more = first.replace("e={5}", "e={6}");
            assert_clean(name, ALL, [&base, &first, &more], &more);
        }
    }
}

/// Both sides move an attribute that base has, to different places.
#[test]
fn an_attribute_moved_by_both_sides_is_never_there_twice() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "", "").replace("      d={4}\n", "      size={1}\n      d={4}\n");
        assert!(base.contains("size={1}"), "{name}");
        let first = fill(shell, "size={1}", "");
        let last = fill(shell, "", "size={1}");
        each_way(ALL, [&base, &first, &last], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(
                    text.matches("size={1}").count(),
                    1,
                    "{name} ({how})\n{text}"
                );
            }
        });
    }
}

#[test]
fn an_attribute_that_an_input_repeats_is_left_alone() {
    let once = fill(FUNCTION, "", "");
    let twice = fill(FUNCTION, "size={1}", "size={9}");
    let edit = |text: &str| text.replace("c={3}", "c={4}");
    // Both sides change the component, so its result is looked at.
    let other = |text: &str| text.replace("return (", "return  (");
    assert_clean(
        "base repeats it",
        ALL,
        [&twice, &other(&twice), &edit(&twice)],
        &other(&edit(&twice)),
    );
    assert_clean(
        "one side repeats it",
        ALL,
        [&once, &twice, &edit(&once)],
        &edit(&twice),
    );
}

#[test]
fn what_conflicted_before_still_does() {
    let base = fill(FUNCTION, "", "");
    let at = |value: &str| fill(FUNCTION, "", value);
    assert_conflict(
        "one place, two values",
        ALL,
        [&base, &at("size={1}"), &at("size={9}")],
        &["size={1}", "size={9}"],
    );
    let changed = |value: &str| base.replace("c={3}", value);
    assert_conflict(
        "one attribute changed twice",
        ALL,
        [&base, &changed("c={4}"), &changed("c={5}")],
        &["c={4}", "c={5}"],
    );
    let object = |first: &str, last: &str| {
        format!("export function f() {{\n  return {{\n{first}    b: 2,\n    c: 3,\n    d: 4,\n{last}  }};\n}}\n")
    };
    assert_conflict(
        "object key",
        ALL,
        [
            &object("", ""),
            &object("    n: 1,\n", ""),
            &object("", "    n: 9,\n"),
        ],
        &["n: 1", "n: 9"],
    );
}

/// The component's unit is not merged by itself here: it shares a line with
/// another one, or one side also adds a similar component.
#[test]
fn line_merge_fallbacks_are_checked_too() {
    let base = fill(FUNCTION, "", "");
    let ours = fill(FUNCTION, "size={1}", "");
    let theirs = fill(FUNCTION, "", "size={9}");
    let both = ["size={1}", "size={9}"];
    let shared = |text: &str| format!("{} export function g() {{}}\n", text.trim_end());
    assert_conflict(
        "shared line",
        ALL,
        [&shared(&base), &shared(&ours), &shared(&theirs)],
        &both,
    );
    let similar = base.replace("function F", "function G");
    for (ours, theirs) in [
        (format!("{ours}\n{similar}"), theirs.clone()),
        (ours.clone(), format!("{theirs}\n{similar}")),
    ] {
        assert_conflict("similar component", ALL, [&base, &ours, &theirs], &both);
    }
}
