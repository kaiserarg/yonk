//! Both sides moved members and at least one of them went to another class:
//! a clean merge has every move, whichever side is ours.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

/// Classes as `A: a b | B: c d`, in `path`'s language, each member with a
/// body of its own. `x+` is member `x` with an edited body.
fn file(path: &str, classes: &str) -> String {
    let python = path.ends_with(".py");
    let member = |m: &str| {
        let n = m.trim_end_matches('+');
        let last = if m.ends_with('+') { "edited" } else { "three" };
        let (head, end, tail) = match path.rsplit('.').next().unwrap() {
            "py" => (format!("def {n}(self):"), "", ""),
            "ts" => (format!("{n}() {{"), ";", "    }\n"),
            _ => (format!("void {n}() {{"), ";", "    }\n"),
        };
        let lines: String = ["one", "two", last]
            .iter()
            .map(|l| format!("        {n}_{l}(){end}\n"))
            .collect();
        format!("    {head}\n{lines}{tail}")
    };
    let class = |c: &str| {
        let (name, members) = c.split_once(':').unwrap();
        let members: Vec<String> = members.split_whitespace().map(member).collect();
        let (open, close) = if python { (":", "") } else { (" {", "}\n") };
        format!("class {}{open}\n{}{close}", name.trim(), members.join("\n"))
    };
    classes
        .split('|')
        .map(class)
        .collect::<Vec<_>>()
        .join(if python { "\n\n" } else { "\n" })
}

fn paths() -> Vec<&'static str> {
    let mut paths = vec!["X.java", "x.ts", "x.py"];
    if cfg!(feature = "csharp") {
        paths.push("X.cs");
    }
    paths
}

/// Merges in both side orders; a clean result must be `want`, and with
/// `clean` the merge must be clean.
fn check(base: &str, ours: &str, theirs: &str, want: &str, clean: bool) {
    for path in paths() {
        let [b, o, t, w] = [base, ours, theirs, want].map(|v| file(path, v));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let got =
                merge_files(Path::new(path), &b, o, t, &MergeOptions::default()).expect("merge");
            match got {
                MergeOutcome::Clean(text) => assert_eq!(text, w, "{path}: {ours} / {theirs}"),
                got => assert!(!clean, "{path}: {ours} / {theirs}\n{}", got.text()),
            }
        }
    }
}

/// Merges in both side orders, and neither is clean.
fn conflicts(base: &str, ours: &str, theirs: &str) {
    for path in paths() {
        let [b, o, t] = [base, ours, theirs].map(|v| file(path, v));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let got =
                merge_files(Path::new(path), &b, o, t, &MergeOptions::default()).expect("merge");
            assert!(
                matches!(got, MergeOutcome::Conflict { .. }),
                "{path}: {ours} / {theirs}\n{}",
                got.text()
            );
        }
    }
}

const BASE: &str = "A: alpha beta gamma | B: delta eps zeta";

#[test]
fn each_side_moves_a_member_to_another_class() {
    check(
        BASE,
        "A: delta alpha beta gamma | B: eps zeta",
        "A: beta gamma | B: delta eps alpha zeta",
        "A: delta beta gamma | B: eps alpha zeta",
        false,
    );
}

#[test]
fn one_side_reorders_and_the_other_moves_to_another_class() {
    check(
        BASE,
        "A: gamma alpha beta | B: delta eps zeta",
        "A: beta gamma | B: delta eps alpha zeta",
        "A: gamma beta | B: delta eps alpha zeta",
        false,
    );
    check(
        BASE,
        "A: alpha beta gamma | B: zeta delta eps",
        "A: beta gamma | B: delta eps alpha zeta",
        "A: beta gamma | B: zeta delta eps alpha",
        false,
    );
}

/// Git's line merge keeps both copies, or opens class B twice.
#[test]
fn one_member_moved_to_two_places_never_merges_clean() {
    for (base, ours, theirs) in [
        // To another class, and to the end of its own.
        (
            "A: a b c d | B: e",
            "A: b c d | B: a e",
            "A: b c+ d a | B: e",
        ),
        // To two other classes.
        (
            "A: a | B: b | C: c d",
            "A: a d+ | B: b | C: c",
            "A: a | B: d b | C: c",
        ),
        // Two members over one class line, in the two directions.
        (
            "A: a b | B: c d e",
            "A: a | B: b c d e",
            "A: a b c | B: d e",
        ),
    ] {
        conflicts(base, ours, theirs);
    }
}

#[test]
fn moves_far_apart_are_both_kept() {
    check(
        "A: a b c d | B: e f g h | C: i j k l",
        "A: b c d | B: e a f g h | C: i j k l",
        "A: a b c d | B: e f g h k | C: i j l",
        "A: b c d | B: e a f g h k | C: i j l",
        true,
    );
}

#[test]
fn a_move_by_one_side_alone_still_merges_with_edits() {
    check(
        BASE,
        "A: beta gamma | B: delta eps alpha zeta",
        "A: alpha beta gamma | B: delta+ eps zeta",
        "A: beta gamma | B: delta+ eps alpha zeta",
        true,
    );
}

#[test]
fn a_renamed_class_is_no_move() {
    check(
        BASE,
        "Ren: gamma alpha beta | B: delta eps zeta",
        "A: alpha beta gamma | B: delta zeta eps",
        "Ren: gamma alpha beta | B: delta zeta eps",
        false,
    );
}
