//! Code one side moved out of a definition, and git's clean line merge
//! applying the other side's edit to it where it went.
//!
//! [`super::entity_caught`] refuses git's clean result when one side deleted
//! a definition the other edited, or when both edited one definition and
//! its merge alone conflicts. Both also happen when one side only moved the
//! definition's code elsewhere in the file (folded a function into a method,
//! hoisted a test table into a top-level `var`): then the definition-level
//! merge conflicts, but git's whole-file merge lines the other side's edit
//! up with the moved code and is right (helm 37de514, terraform 1459825).
//! [`moved_edit`] recognises that case, strictly enough that git dropping or
//! misplacing the edit still counts as caught.

use std::collections::HashMap;

/// Trimmed code lines (not blank, not a lone closer) of `text`, counted.
fn counts(text: &str) -> HashMap<&str, usize> {
    let mut m = HashMap::new();
    for l in text.lines().filter_map(super::code_line) {
        *m.entry(l).or_insert(0) += 1;
    }
    m
}

/// Whether `side` still holds `body`'s code lines (at least two of them):
/// at least 60% of them, each as many times as `base` holds it, so a copy
/// elsewhere in the file doesn't count for a deleted one.
fn still_held(body: &str, base: &str, side: &str) -> bool {
    let lines: Vec<&str> = body.lines().filter_map(super::code_line).collect();
    if lines.len() < 2 {
        return false;
    }
    let kept = lines
        .iter()
        .filter(|l| count_in(side, l) >= count_in(base, l))
        .count();
    kept * 5 >= lines.len() * 3
}

/// How many lines of `text` trim to `line`.
fn count_in(text: &str, line: &str) -> usize {
    text.lines().filter(|s| s.trim() == line).count()
}

/// Whether git's clean result `merged` holds `other`'s edit to a definition
/// whose code `mover` took out of it but kept in the file:
///
/// - `mover` dropped code lines from the definition (`core` in base,
///   `mover_core` in `mover`, empty when it deleted the definition), and
///   still holds at least 60% of them elsewhere, each as many times as base
///   does ([`still_held`]): it moved the code, it did not delete it.
/// - every code line `other`'s edit to the definition adds or removes
///   (`core` against `other_core`) appears in `merged` exactly as often as
///   the two sides' changes add up to: `mover` + `other` - `base`. A dropped
///   edit, an edit grafted twice, or a line both sides changed fails this.
///
/// `base`, `mover`, `other` and `merged` are whole files.
pub(super) fn moved_edit(
    core: &str,
    mover_core: &str,
    other_core: &str,
    base: &str,
    mover: &str,
    other: &str,
    merged: &str,
) -> bool {
    let (b, m, o) = (counts(core), counts(mover_core), counts(other_core));
    let mut dropped = String::new();
    for l in core.lines().filter_map(super::code_line) {
        // Each dropped occurrence once: `still_held` counts per line.
        if m.get(l).copied().unwrap_or(0) < b[l] {
            dropped.push_str(l);
            dropped.push('\n');
        }
    }
    if !still_held(&dropped, base, mover) {
        return false;
    }
    let mut edited: Vec<&str> = b
        .iter()
        .filter(|(l, n)| o.get(*l) != Some(n))
        .map(|(l, _)| *l)
        .chain(o.keys().filter(|l| !b.contains_key(*l)).copied())
        .collect();
    if edited.is_empty() {
        return false;
    }
    edited.sort_unstable();
    edited.iter().all(|l| {
        let want = (count_in(mover, l) + count_in(other, l)).checked_sub(count_in(base, l));
        want == Some(count_in(merged, l))
    })
}

#[cfg(test)]
mod tests {
    use super::moved_edit;

    const BASE: &str = "\
func Lint(x int) {
\ta := load(x)
\tb := render(a)
\tcheck(b, \".yaml\")
\treport(b)
}
";
    // Ours folds Lint's body into a method.
    const OURS: &str = "\
type linter struct{ x int }

func (l *linter) Lint(x int) {
\ta := load(x)
\tb := render(a)
\tcheck(b, \".yaml\")
\treport(b)
}
";
    // Theirs edits one line of Lint.
    const THEIRS: &str = "\
func Lint(x int) {
\ta := load(x)
\tb := render(a)
\tcheck(b, isYaml)
\treport(b)
}
";

    #[test]
    fn edit_applied_to_moved_code() {
        let merged = OURS.replace("check(b, \".yaml\")", "check(b, isYaml)");
        assert!(moved_edit(BASE, "", THEIRS, BASE, OURS, THEIRS, &merged));
    }

    #[test]
    fn dropped_edit_is_caught() {
        // Git kept ours as is: theirs' edit is lost.
        assert!(!moved_edit(BASE, "", THEIRS, BASE, OURS, THEIRS, OURS));
    }

    #[test]
    fn edit_applied_twice_is_caught() {
        let merged = format!(
            "{}\n{}",
            OURS.replace("check(b, \".yaml\")", "check(b, isYaml)"),
            "func g() {\n\tcheck(b, isYaml)\n}\n"
        );
        assert!(!moved_edit(BASE, "", THEIRS, BASE, OURS, THEIRS, &merged));
    }

    #[test]
    fn deleted_not_moved_is_caught() {
        // Ours deleted Lint outright: nothing moved, git's result is not
        // trusted whatever it holds.
        let ours = "type linter struct{ x int }\n";
        let merged = "type linter struct{ x int }\n\tcheck(b, isYaml)\n";
        assert!(!moved_edit(BASE, "", THEIRS, BASE, ours, THEIRS, merged));
    }

    #[test]
    fn line_both_changed_is_caught() {
        // Ours moved the code and also rewrote the line theirs edited.
        let ours = OURS.replace("check(b, \".yaml\")", "check(b, l.ext)");
        let merged = ours.replace("check(b, l.ext)", "check(b, isYaml)");
        assert!(!moved_edit(BASE, "", THEIRS, BASE, &ours, THEIRS, &merged));
    }

    #[test]
    fn no_edit_is_not_a_moved_edit() {
        assert!(!moved_edit(BASE, "", BASE, BASE, OURS, BASE, OURS));
    }
}
