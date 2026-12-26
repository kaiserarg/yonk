//! A TypeScript type member named by a dotted string, `['a.b']?: T` or
//! `'a.b'?: T` (bead yonk-cw5k9.70).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram). `check` gets whether the sides are swapped.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, bool, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (swapped, o, t) in [(false, ours, theirs), (true, theirs, ours)] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("a.ts"), base, o, t, &opts).expect("never errors");
            check(&format!("swapped: {swapped}, {diff:?}"), swapped, got);
        }
    }
}

/// `want` is the result as is and with the sides swapped.
fn assert_clean(name: &str, texts: [&str; 3], want: [&str; 2]) {
    each_way(texts, |how, swapped, got| match got {
        MergeOutcome::Clean(text) => {
            assert_eq!(text, want[usize::from(swapped)], "{name} ({how})");
        }
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3], holds: &[&str]) {
    each_way(texts, |how, _, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{name} ({how})");
            for part in holds {
                assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
            }
        }
    });
}

/// `$` is where the members under test stand.
const INTERFACE: &str = "export interface Flags {\n  /** One. */\n  one?: boolean;\n  /** Two. */\n  two?: boolean;\n$}\n";
const TYPE: &str = "export type Flags = {\n  /** One. */\n  one?: boolean;\n  /** Two. */\n  two?: boolean;\n$};\n";
const SHELLS: [(&str, &str); 2] = [("interface", INTERFACE), ("type", TYPE)];

fn fill(shell: &str, lines: &str) -> String {
    shell.replace('$', lines)
}

/// The members `a` and `b` that the sides add at the end conflict.
fn added_conflict(a: &str, b: &str) {
    for (shell_name, shell) in SHELLS {
        let [base, ours, theirs] =
            ["", &format!("  {a}\n"), &format!("  {b}\n")].map(|m| fill(shell, m));
        assert_conflict(
            &format!("{shell_name}: {a} | {b}"),
            [&base, &ours, &theirs],
            &[a, b],
        );
    }
}

/// The versions `b`, `o` and `t` of the last member conflict.
fn edited_conflict([b, o, t]: [&str; 3]) {
    for (shell_name, shell) in SHELLS {
        let [base, ours, theirs] = [b, o, t].map(|m| fill(shell, m));
        assert_conflict(
            &format!("{shell_name}: {b} | {o} | {t}"),
            [&base, &ours, &theirs],
            &[o, t],
        );
    }
}

#[test]
fn both_sides_add_a_member() {
    let cases = [
        ("['x.y']?: boolean;", "plain?: boolean;"),
        ("'x.y'?: boolean;", "plain?: boolean;"),
        ("\"x.y\"?: boolean;", "plain?: boolean;"),
        ("['x.y'](): boolean;", "plain?: boolean;"),
        ("['x.y']?: boolean;", "['x.z']?: boolean;"),
        ("['x.y']?: boolean;", "'x.z'?: boolean;"),
    ];
    for (shell_name, shell) in SHELLS {
        for (a, b) in cases {
            let a = format!("  /** From A. */\n  {a}\n");
            let b = format!("  /** From B. */\n  {b}\n");
            let [base, ours, theirs] = ["", &a, &b].map(|m| fill(shell, m));
            let want = [format!("{a}{b}"), format!("{b}{a}")].map(|m| fill(shell, &m));
            assert_clean(
                &format!("{shell_name}: {a}{b}"),
                [&base, &ours, &theirs],
                [&want[0], &want[1]],
            );
        }
    }
}

/// The shape of the real file: the side that adds the dotted name also deletes
/// an earlier member.
#[test]
fn one_side_also_deletes_a_member() {
    let one = "  /** One. */\n  one?: boolean;\n";
    for (shell_name, shell) in SHELLS {
        for name in ["['x.y']", "'x.y'"] {
            let a = format!("  /** From A. */\n  {name}?: boolean;\n");
            let b = "  /** From B. */\n  plain?: boolean;\n";
            let shorter = shell.replace(one, "");
            assert_ne!(shorter, shell);
            let want =
                [format!("{a}{b}"), format!("{b}{a}")].map(|m| fill(&shorter, &m));
            assert_clean(
                &format!("{shell_name}: {name}"),
                [&fill(shell, ""), &fill(&shorter, &a), &fill(shell, b)],
                [&want[0], &want[1]],
            );
        }
    }
}

/// `['a']`, `'a'` and `a` are one name.
#[test]
fn an_undotted_name_in_two_spellings() {
    added_conflict("['a']: string;", "a: number;");
    added_conflict("['a']: string;", "'a': number;");
}

/// So are `['a.b']`, `'a.b'` and `"a.b"`.
#[test]
fn a_dotted_name_in_two_spellings() {
    added_conflict("['a.b']: string;", "'a.b': number;");
    added_conflict("['a.b']: string;", "\"a.b\": number;");
    added_conflict("['a.b']: string;", "['a.b']: number;");
    added_conflict("['a.b']: string;", "'a\\x2eb': number;");
}

/// `[KEY]` may be `'a.b'`.
#[test]
fn a_computed_name_that_is_not_a_string() {
    added_conflict("['a.b']: string;", "[KEY]: number;");
    added_conflict("'a.b': string;", "[KEY]: number;");
    added_conflict("['a.b']: string;", "[Symbol.iterator](): number;");
    added_conflict("[Symbol.iterator](): number;", "plain: string;");
}

#[test]
fn a_string_that_is_not_plain() {
    added_conflict("['a/b']: string;", "plain: string;");
    added_conflict("['a.b\\x2ec']: string;", "plain: string;");
    added_conflict("[`a.b`]: string;", "plain: string;");
}

#[test]
fn two_edits_of_a_dotted_member() {
    let base = "  'a.b': string;\n";
    edited_conflict([base, "  'a.b': number;\n", "  'a.b': boolean;\n"]);
    edited_conflict([base, "", "  'a.b': number;\n"]);
    edited_conflict([base, "  [KEY]: string;\n", "  'a.b': number;\n"]);
}

/// Two different renames of one member conflict, as they do for plain names:
/// between other members, as the last one, and with a doc comment.
#[test]
fn two_renames_of_a_member() {
    let cases = [
        ["'x.de'", "'x.df'", "'x.dg'"],
        ["['x.de']", "['x.df']", "['x.dg']"],
        ["'x.de'", "'x.df'", "['x.dg']"],
        ["'x.de'", "'y.a'", "'z.b'"],
        // To or from a plain name.
        ["'x.de'", "'x.df'", "plain"],
        ["'x.de'", "one1", "two2"],
        ["plain", "'x.df'", "'x.dg'"],
        ["plain", "'x.df'", "other"],
    ];
    for names in cases {
        for doc in ["", "  /** Doc. */\n"] {
            for after in ["", "  three: string;\n  four: string;\n"] {
                for sig in [": string;", "?: string;", "(): string;"] {
                    edited_members_conflict(names, doc, sig, after);
                }
            }
        }
    }
}

/// The member is renamed from `names[0]` to `names[1]` and `names[2]`.
fn edited_members_conflict(names: [&str; 3], doc: &str, sig: &str, after: &str) {
    for (shell_name, shell) in SHELLS {
        let [base, ours, theirs] =
            names.map(|n| fill(shell, &format!("{doc}  {n}{sig}\n{after}")));
        let [_, o, t] = names.map(|n| format!("  {n}{sig}\n"));
        assert_conflict(
            &format!("{shell_name}: {names:?} {sig} doc {doc:?} after {after:?}"),
            [&base, &ours, &theirs],
            &[&o, &t],
        );
    }
}

/// One side's rename, and the same rename on both sides, still merge clean.
#[test]
fn one_rename_of_a_dotted_member() {
    let rest = "  three: string;\n  four: string;\n";
    for (shell_name, shell) in SHELLS {
        let base = fill(shell, &format!("  'x.de': string;\n{rest}"));
        let renamed = fill(shell, &format!("  'x.df': string;\n{rest}"));
        let added = fill(shell, &format!("  'x.de': string;\n{rest}  five: string;\n"));
        let both = fill(shell, &format!("  'x.df': string;\n{rest}  five: string;\n"));
        assert_clean(shell_name, [&base, &renamed, &added], [&both, &both]);
        assert_clean(shell_name, [&base, &renamed, &renamed], [&renamed, &renamed]);
    }
}
