//! A TypeScript field that one side makes optional and the other `readonly`
//! (bead yonk-veuqj).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.ts"), base, ours, theirs, &opts).expect("merge never errors")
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

/// Where a field can stand, `$` being its line.
const INTERFACE: &str = "export interface Box {\n  first: number;\n$\n  last: number;\n}\n";
const TYPE: &str = "export type Box = {\n  first: number;\n$\n  last: number;\n};\n";
const CLASS: &str = "export class Box {\n  first: number;\n$\n  last: number;\n}\n";
const SHELLS: &[(&str, &str)] = &[("interface", INTERFACE), ("type", TYPE), ("class", CLASS)];

fn fill(shell: &str, line: &str) -> String {
    shell.replace('$', &format!("  {line}"))
}

fn clean_in(name: &str, shell: &str, [b, o, t]: [&str; 3], want: &str) {
    let [b, o, t, want] = [b, o, t, want].map(|line| fill(shell, line));
    assert_clean(name, [&b, &o, &t], &want);
    let [b, o, t, want] = [b, o, t, want].map(|text| text.replace('\n', "\r\n"));
    assert_clean(&format!("{name}, CRLF"), [&b, &o, &t], &want);
}

/// Both sides' lines are still there.
fn conflict_in(name: &str, shell: &str, [b, o, t]: [&str; 3]) {
    let texts = [b, o, t].map(|line| fill(shell, line));
    assert_conflict(name, [&texts[0], &texts[1], &texts[2]], &[o, t]);
}

#[test]
fn optional_and_readonly_merge() {
    // Base, optional side, readonly side, merged.
    let cases = [
        ["a: T;", "a?: T;", "readonly a: T;", "readonly a?: T;"],
        ["a: T", "a?: T", "readonly a: T", "readonly a?: T"],
        ["a: T[];", "a?: T[];", "a: readonly T[];", "a?: readonly T[];"],
        [
            "\"a-b\": T;",
            "\"a-b\"?: T;",
            "readonly \"a-b\": T;",
            "readonly \"a-b\"?: T;",
        ],
    ];
    for (shell_name, shell) in SHELLS {
        for [b, o, t, want] in cases {
            clean_in(&format!("{shell_name}: {b}"), shell, [b, o, t], want);
        }
    }
}

#[test]
fn a_class_field_keeps_its_modifiers() {
    clean_in(
        "private",
        CLASS,
        ["private a: T;", "private a?: T;", "private readonly a: T;"],
        "private readonly a?: T;",
    );
}

#[test]
fn a_class_field_keeps_its_comment() {
    clean_in(
        "comment",
        CLASS,
        [
            "a: T; // note: x",
            "a?: T; // note: x",
            "readonly a: T; // note: x",
        ],
        "readonly a?: T; // note: x",
    );
}

#[test]
fn a_member_that_ends_in_a_comma() {
    for (name, shell) in &SHELLS[..2] {
        clean_in(
            name,
            &shell.replace("number;", "number,"),
            ["a: T,", "a?: T,", "readonly a: T,"],
            "readonly a?: T,",
        );
    }
}

#[test]
fn a_field_of_a_nested_type() {
    let shell = "interface Box {\n  first: number;\n  inner: {\n    x: number;\n  $\n    y: number;\n  };\n}\n";
    clean_in(
        "nested",
        shell,
        ["a: T;", "a?: T;", "readonly a: T;"],
        "readonly a?: T;",
    );
}

#[test]
fn no_final_newline() {
    for (name, shell) in SHELLS {
        let shell = shell.trim_end();
        clean_in(
            name,
            shell,
            ["a: T;", "a?: T;", "readonly a: T;"],
            "readonly a?: T;",
        );
    }
}

/// The shape of the file the bead is about: `readonly` is on the array, and
/// the optional side also deletes the interface next to it.
#[test]
fn a_readonly_array_beside_a_deleted_interface() {
    let old = "export interface Legend {\n  label: string;\n  color: string;\n}\n\n";
    let props = |tags: &str| {
        format!("export interface ChartProps {{\n  title: string;\n  {tags}\n  width: number;\n}}\n")
    };
    let base = format!("{old}{}", props("tags: string[];"));
    let ours = props("tags?: string[];");
    let theirs = format!("{old}{}", props("tags: readonly string[];"));
    assert_clean(
        "deleted neighbour",
        [&base, &ours, &theirs],
        &props("tags?: readonly string[];"),
    );
}

#[test]
fn any_other_edit_of_the_field_conflicts() {
    let cases = [
        // A side also changes the type.
        ["a: T;", "a?: U;", "readonly a: T;"],
        ["a: T;", "a?: T;", "readonly a: U;"],
        ["a: T[];", "a?: T[];", "a: readonly U[];"],
        // A side also renames the field.
        ["a: T;", "b?: T;", "readonly a: T;"],
        ["a: T;", "a?: T;", "readonly b: T;"],
        // One side removes the modifier the other's line has.
        ["readonly a: T;", "a: T;", "readonly a?: T;"],
        ["a?: T;", "a: T;", "readonly a?: T;"],
        ["readonly a: T[];", "a: T[];", "readonly a: readonly T[];"],
        // A field named `readonly`.
        ["readonly: T;", "readonly?: T;", "readonly readonly: T;"],
    ];
    for (shell_name, shell) in SHELLS {
        for texts in cases {
            conflict_in(&format!("{shell_name}: {texts:?}"), shell, texts);
        }
    }
}

#[test]
fn a_definite_field_conflicts() {
    for texts in [
        ["a: T;", "a!: T;", "a?: T;"],
        ["a!: T;", "readonly a!: T;", "a?: T;"],
    ] {
        conflict_in(&format!("{texts:?}"), CLASS, texts);
    }
}

#[test]
fn an_initializer_conflicts() {
    conflict_in(
        "initializer",
        CLASS,
        ["a: T = t;", "a?: T = t;", "readonly a: T = t;"],
    );
}

#[test]
fn a_type_over_several_lines_conflicts() {
    for (name, shell) in SHELLS {
        let shell = shell.replace('$', "$\n    x: number;\n  };");
        conflict_in(name, &shell, ["a: {", "a?: {", "readonly a: {"]);
    }
}

#[test]
fn a_constructor_parameter_conflicts() {
    let shell = "class Box {\n  constructor(\n    first: number,\n  $\n  ) {}\n}\n";
    conflict_in("parameter", shell, ["a: T,", "a?: T,", "readonly a: T,"]);
}

/// Text that only looks like a field.
#[test]
fn a_line_of_a_template_conflicts() {
    let shell = "export const text = `\n  first: number;\n$\n  last: number;\n`;\n";
    conflict_in("template", shell, ["a: T;", "a?: T;", "readonly a: T;"]);
}
