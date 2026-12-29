//! An embedded Go interface that one side replaces with another of the same
//! package, while the other side adds that one elsewhere (bead yonk-f3q74).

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

/// `shell` with the line `$` replaced by four methods, `first` before and
/// `last` after them.
fn fill(shell: &str, first: &str, last: &str) -> String {
    let line = |member: &str| match member {
        "" => String::new(),
        m => format!("\t{m}\n"),
    };
    let members = format!(
        "{}\tB() int\n\tC() int\n\tD() int\n\tE() int\n{}",
        line(first),
        line(last)
    );
    shell.replace("$\n", &members)
}

const EXPORTED: &str = "package p\n\ntype S interface {\n$\n}\n";

/// Where an interface that is split into members can stand.
const SHELLS: &[(&str, &str)] = &[
    ("exported", EXPORTED),
    ("unexported", "package p\n\ntype s interface {\n$\n}\n"),
    (
        "group",
        "package p\n\ntype (\n\tA int\n\n\tS interface {\n$\n\t}\n)\n",
    ),
];

/// The embed one side replaces, and the one both sides end up with.
const EMBEDS: &[(&str, &str)] = &[("b.Reader", "b.Writer"), ("b.Set[int]", "b.List[int]")];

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
fn replaced_and_added_elsewhere_is_kept_once() {
    for (name, shell) in SHELLS {
        for (old, new) in EMBEDS {
            let want = fill(shell, new, "");
            assert_clean_in_any_order(
                &format!("{name}, {old} first"),
                [&fill(shell, old, ""), &want, &fill(shell, old, new)],
                &want,
            );
            assert_clean_in_any_order(
                &format!("{name}, {old} last"),
                [
                    &fill(shell, "", old),
                    &fill(shell, "", new),
                    &fill(shell, new, old),
                ],
                &want,
            );
        }
    }
}

#[test]
fn other_edits_are_kept_too() {
    for (name, shell) in SHELLS {
        for (old, new) in EMBEDS {
            let base = fill(shell, old, "");
            let replaced = fill(shell, new, "");
            let added = fill(shell, old, new);
            let edit = |text: &str| text.replace("E() int", "E() string");
            let want = edit(&replaced);
            for (case, ours, theirs, want) in [
                ("replacer edits", want.clone(), added.clone(), want.clone()),
                ("adder edits", replaced.clone(), edit(&added), want.clone()),
                (
                    "a method each",
                    fill(shell, &format!("{new}\n\tN() int"), ""),
                    fill(shell, old, &format!("M() int\n\t{new}")),
                    fill(shell, &format!("{new}\n\tN() int"), "M() int"),
                ),
            ] {
                assert_clean_in_any_order(
                    &format!("{name}, {old}, {case}"),
                    [&base, &ours, &theirs],
                    &want,
                );
            }
        }
    }
}

#[test]
fn added_beside_the_replaced_one_is_never_doubled() {
    for (name, shell) in SHELLS {
        for (old, new) in EMBEDS {
            let base = fill(shell, old, "");
            let replaced = fill(shell, new, "");
            let added = fill(shell, &format!("{old}\n\t{new}"), "");
            each_way([&base, &replaced, &added], |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    let n = text.matches(new).count();
                    assert_eq!(n, 1, "{name}, {new} ({how})\n{text}");
                }
            });
        }
    }
}

#[test]
fn never_doubled_when_another_interface_embeds_the_replaced_one() {
    // `S`, and a `T` with `t` above or below it.
    let file = |s: &str, t: &str, above: bool| {
        let s = s.replace("package p\n\n", "");
        let t = format!("type T interface {{\n\tX() int\n{t}\tY() int\n}}\n");
        let (first, second) = if above { (t, s) } else { (s, t) };
        format!("package p\n\n{first}\n{second}")
    };
    let short = |members: &[&str]| {
        let lines: String = members.iter().map(|m| format!("\t{m}\n")).collect();
        format!("package p\n\ntype S interface {{\n{lines}}}\n")
    };
    for (old, new) in EMBEDS {
        let (in_t, both) = (format!("\t{old}\n"), format!("{old}\n\t{new}"));
        let reversed = format!("{new}\n\t{old}");
        for (name, base, replaced, added) in [
            ("beside", fill(EXPORTED, old, ""), fill(EXPORTED, new, ""), fill(EXPORTED, &both, "")),
            ("before", fill(EXPORTED, old, ""), fill(EXPORTED, new, ""), fill(EXPORTED, &reversed, "")),
            ("at the end", fill(EXPORTED, old, ""), fill(EXPORTED, new, ""), fill(EXPORTED, old, new)),
            ("at the top", fill(EXPORTED, "", old), fill(EXPORTED, "", new), fill(EXPORTED, new, old)),
            ("short", short(&[old]), short(&[new]), short(&[old, new])),
            ("short, before", short(&[old, "B() int"]), short(&[new, "B() int"]), short(&[old, "B() int", new])),
        ] {
            for above in [false, true] {
                // The replacer's `T` has the replaced one in all versions, or gets it now.
                for base_t in [in_t.as_str(), ""] {
                    let texts = [
                        &file(&base, base_t, above),
                        &file(&replaced, &in_t, above),
                        &file(&added, base_t, above),
                    ];
                    each_way(texts.map(String::as_str), |how, got| {
                        if let MergeOutcome::Clean(text) = got {
                            let n = text.matches(new).count();
                            assert_eq!(n, 1, "{name}, {new}, above: {above} ({how})\n{text}");
                        }
                    });
                }
            }
        }
    }
}

#[test]
fn two_interfaces_of_a_file_keep_one_each() {
    let two = |first: &str, last: &str| {
        let s = fill(EXPORTED, first, last);
        let t = s.replace("package p\n", "").replace("type S", "type T");
        format!("{s}{t}")
    };
    for (old, new) in EMBEDS {
        let want = two(new, "");
        assert_clean_in_any_order(old, [&two(old, ""), &want, &two(old, new)], &want);
    }
}

#[test]
fn another_embed_is_kept_beside_the_new_one() {
    for (name, shell) in SHELLS {
        assert_clean_in_any_order(
            name,
            [
                &fill(shell, "b.Reader", ""),
                &fill(shell, "b.Writer", ""),
                &fill(shell, "b.Reader", "b.Closer"),
            ],
            &fill(shell, "b.Writer", "b.Closer"),
        );
    }
}

#[test]
fn the_same_embed_in_another_interface_is_kept() {
    let file = |first: &str, t: &str| {
        let s = fill(EXPORTED, first, "");
        format!("{s}\ntype T interface {{\n\tX() int\n\tY() int\n{t}}}\n")
    };
    assert_clean_in_any_order(
        "T",
        [
            &file("b.Reader", ""),
            &file("b.Writer", ""),
            &file("b.Reader", "\tb.Writer\n"),
        ],
        &file("b.Writer", "\tb.Writer\n"),
    );
}

#[test]
fn other_type_arguments_are_never_dropped() {
    for (name, shell) in SHELLS {
        let (a, b) = ("b.List[int]", "b.List[string]");
        let texts = [
            &fill(shell, "b.Set[int]", ""),
            &fill(shell, a, ""),
            &fill(shell, "b.Set[int]", b),
        ];
        each_way(texts.map(String::as_str), |how, got| {
            let (MergeOutcome::Clean(text) | MergeOutcome::Conflict { merged: text, .. }) = got;
            assert!(text.contains(a) && text.contains(b), "{name} ({how})\n{text}");
        });
    }
}

#[test]
fn another_conflict_stays_one() {
    for (name, shell) in SHELLS {
        let base = fill(shell, "b.Reader", "");
        let ours = fill(shell, "b.Writer", "").replace("E() int", "E() string");
        let theirs = fill(shell, "b.Reader", "b.Writer").replace("E() int", "E() error");
        each_way([&base, &ours, &theirs], |how, got| match got {
            MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
            MergeOutcome::Conflict { merged, conflicts } => {
                assert!(conflicts > 0, "{name} ({how})");
                for part in ["E() string", "E() error"] {
                    assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
                }
            }
        });
    }
}
