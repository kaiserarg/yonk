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

/// How often `run` occurs in `text` as adjacent lines; 0 for an empty run.
fn runs(text: &[&str], run: &[&str]) -> usize {
    if run.is_empty() {
        return 0;
    }
    text.windows(run.len()).filter(|w| *w == run).count()
}

/// The code lines of `text`, in order.
fn code(text: &str) -> Vec<&str> {
    text.lines().filter_map(super::code_line).collect()
}

/// The range of `a` that differs from `b`: empty for a pure insertion.
fn changed(a: &[&str], b: &[&str]) -> std::ops::Range<usize> {
    let lo = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[lo..]
        .iter()
        .rev()
        .zip(b[lo..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    lo..a.len() - tail
}

/// The code lines of `text`, each with the one before it (`""` before the
/// first), counted.
fn pairs(text: &str) -> HashMap<(&str, &str), usize> {
    let mut m = HashMap::new();
    let mut before = "";
    for l in text.lines().filter_map(super::code_line) {
        *m.entry((before, l)).or_insert(0) += 1;
        before = l;
    }
    m
}

/// Whether `mover` left a copy of a code line that the edit `core` to
/// `other_core` touches: the edit can reach only one of the two, so the other
/// keeps the old behaviour. An insertion touches the lines on either side.
///
/// Either `mover` holds the line more often than `base` does, or its version
/// of the definition (`mover_core`) still holds the line and, with the copies
/// that are new outside it, there are more than `core` had. The second catches
/// a `mover` that also deletes the same line elsewhere. A copy outside the
/// definition is new unless `base` has it there too, after the same line. If
/// `core` has that pair of lines as well, a copy that stayed can't be told
/// from the moved code, so it counts as new, which keeps the conflict.
///
/// Not caught: a definition that keeps no copy, moved to two places by a
/// `mover` that deletes the same line elsewhere.
fn copy_left(core: &str, mover_core: &str, other_core: &str, base: &str, mover: &str) -> bool {
    let (a, b) = (code(core), code(other_core));
    let range = changed(&a, &b);
    let touched = if range.is_empty() {
        range.start.saturating_sub(1)..(range.end + 1).min(a.len())
    } else {
        range
    };
    let touched = &a[touched];
    if touched
        .iter()
        .any(|l| count_in(mover, l) > count_in(base, l))
    {
        return true;
    }
    let kept = counts(mover_core);
    if !touched.iter().any(|l| kept.contains_key(l)) {
        return false;
    }
    let (base_rest, mover_rest) = (
        base.replacen(core, "", 1),
        mover.replacen(mover_core, "", 1),
    );
    let (had, in_core) = (counts(core), pairs(core));
    let (base_out, mover_out) = (pairs(&base_rest), pairs(&mover_rest));
    touched.iter().any(|l| {
        let Some(kept) = kept.get(l) else {
            return false;
        };
        let fresh: usize = mover_out
            .iter()
            .filter(|((_, line), _)| line == l)
            .map(|(pair, n)| match base_out.get(pair) {
                Some(old) if !in_core.contains_key(pair) => n.saturating_sub(*old),
                _ => *n,
            })
            .sum();
        kept + fresh > had[l]
    })
}

/// Whether the edit `core` to `other_core` sits in `merged` in the code
/// `mover` moved, not in a look-alike of it. Counting lines over the whole
/// file can't tell: git may line the edit up with a near-copy.
///
/// The changed range of the definition's code lines is grown with its
/// neighbours while `mover` still holds it, until it is unmistakable: once
/// in `mover`, nowhere else in `base`. That range, edited, must then occur
/// once in `merged`, and unedited not at all. Anything ambiguous is `false`,
/// which keeps the conflict.
fn landed_in_moved(core: &str, other_core: &str, base: &str, mover: &str, merged: &str) -> bool {
    let (a, b) = (code(core), code(other_core));
    let rest = base.replacen(core, "", 1);
    let (rest, mover, merged) = (code(&rest), code(mover), code(merged));
    let std::ops::Range { start: lo, end: hi } = changed(&a, &b);
    if lo < hi && runs(&mover, &a[lo..hi]) == 0 {
        return false;
    }
    // Which neighbour to take first decides what a grown range can reach.
    [true, false].into_iter().any(|left_first| {
        let (mut from, mut to) = (lo, hi);
        for left in [left_first, !left_first] {
            loop {
                let (f, t) = match left {
                    true if from > 0 => (from - 1, to),
                    false if to < a.len() => (from, to + 1),
                    _ => break,
                };
                if runs(&mover, &a[f..t]) == 0 {
                    break;
                }
                (from, to) = (f, t);
            }
        }
        // The same range of `other_core`: both end `a.len() - to` lines early.
        let (was, now) = (&a[from..to], b.get(from..(b.len() + to) - a.len()));
        let Some(now) = now.filter(|now| !now.is_empty()) else {
            return false;
        };
        runs(&mover, was) == 1
            && runs(&rest, was) == 0
            && runs(&merged, now) == 1
            // An insertion at the edge leaves the old range inside the new.
            && (runs(&merged, was) == 0 || runs(now, was) > 0)
    })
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
/// - the edit sits in the moved code itself, not in a near-copy of it
///   ([`landed_in_moved`]).
/// - `mover` left no copy of a line the edit touches ([`copy_left`]).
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
    if edited.is_empty() || copy_left(core, mover_core, other_core, base, mover) {
        return false;
    }
    edited.sort_unstable();
    let counted = edited.iter().all(|l| {
        let want = (count_in(mover, l) + count_in(other, l)).checked_sub(count_in(base, l));
        want == Some(count_in(merged, l))
    });
    counted && landed_in_moved(core, other_core, base, mover, merged)
}

#[cfg(test)]
mod tests {
    use super::{copy_left, moved_edit};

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

    /// `f`'s body moves into `d0`, above its near-copy `g`, and the other
    /// side edits a line `f` and `g` share.
    fn near_copy(second: &str) -> [String; 4] {
        let f = "func f() {\n\ta()\n\tb()\n\tc()\n}\n";
        let g = format!("func g() {{\n\ta()\n\t{second}\n\tc()\n}}\n");
        let base = format!("func d0() {{\n\tz()\n}}\n{g}{f}");
        let mover = format!("func d0() {{\n\tz()\n\ta()\n\tb()\n\tc()\n}}\n{g}");
        let other = f.replace("a()\n", "a()\n\te()\n");
        [f.to_owned(), other, base, mover]
    }

    fn accepts(second: &str, edit: impl Fn(&str) -> String) -> bool {
        let [core, other_core, base, mover] = near_copy(second);
        let other = base.replace(&core, &other_core);
        let merged = edit(&mover);
        moved_edit(&core, "", &other_core, &base, &mover, &other, &merged)
    }

    #[test]
    fn edit_in_a_near_copy_is_caught() {
        // Git puts the new line in `g`.
        assert!(!accepts("y()", |m| m.replace("a()\n\ty()", "a()\n\te()\n\ty()")));
    }

    #[test]
    fn edit_in_moved_code_beside_a_near_copy() {
        assert!(accepts("y()", |m| m.replace("a()\n\tb()", "a()\n\te()\n\tb()")));
    }

    #[test]
    fn edit_beside_an_exact_copy_is_caught() {
        assert!(!accepts("b()", |m| m.replacen(
            "a()\n\tb()",
            "a()\n\te()\n\tb()",
            1
        )));
    }

    #[test]
    fn insertion_at_the_edge_of_moved_code() {
        let merged = OURS.replace("\treport(b)\n", "\treport(b)\n\tdone()\n");
        let theirs = BASE.replace("\treport(b)\n", "\treport(b)\n\tdone()\n");
        assert!(moved_edit(BASE, "", &theirs, BASE, OURS, &theirs, &merged));
    }

    #[test]
    fn deletion_in_moved_code() {
        let cut = |s: &str| s.replace("\tcheck(b, \".yaml\")\n", "");
        let theirs = cut(BASE);
        assert!(moved_edit(
            BASE,
            "",
            &theirs,
            BASE,
            OURS,
            &theirs,
            &cut(OURS)
        ));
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

    #[test]
    fn copy_left_behind() {
        // The mover hoists `x y y` into `h`; `f` keeps `kept` and the other
        // side makes it `edited`.
        let f = |calls: &str| format!("func f() {{\n\t{}()\n}}\n", calls.replace(' ', "()\n\t"));
        let core = f("x y y");
        let g = "func g() {\n\tx()\n}\n";
        for (name, kept, edited, want) in [
            ("replaced, copied", "x", "new y y", true),
            ("replaced, moved", "h", "new y y", false),
            ("deleted, copied", "x", "y y", true),
            ("another line copied", "y", "new y y", false),
            ("repeated line, copied", "y", "x y new", true),
            ("repeated line, moved", "x", "x y new", false),
            ("inserted first, copied", "x", "new x y y", true),
            ("inserted first, moved", "h", "new x y y", false),
            ("inserted last, copied", "y", "x y y new", true),
            ("inserted last, moved", "x", "x y y new", false),
        ] {
            let mover = format!("{}{}{g}", f(kept), core.replace("f()", "h()"));
            let got = copy_left(&core, &f(kept), &f(edited), &format!("{core}{g}"), &mover);
            assert_eq!(got, want, "{name}");
        }
        // No code at all, on either side.
        assert!(!copy_left("", "", "", "", ""));
        assert!(!copy_left("", "", "x()\n", "", "x()\n"));
    }

    #[test]
    fn copy_left_behind_beside_a_look_alike() {
        // `g` holds lines of `f` (`x y y` in base) too, and the mover may cut
        // it. `f` keeps `kept`, `h` gets `moved`.
        let def = |name: &str, calls: &str| {
            format!(
                "func {name}() {{\n\t{}()\n}}\n",
                calls.replace(' ', "()\n\t")
            )
        };
        let core = def("f", "x y y");
        for (name, g, kept, moved, edited, want) in [
            ("cut from g", ["x w", "w"], "x", "x y y", "new y y", true),
            ("cut pair", ["x y", "x"], "y", "x y y", "x y new", true),
            ("g unchanged", ["x", "x"], "x", "y y", "new y y", false),
        ] {
            let base = format!("{core}{}", def("g", g[0]));
            let kept = def("f", kept);
            let mover = format!("{kept}{}{}", def("h", moved), def("g", g[1]));
            let got = copy_left(&core, &kept, &def("f", edited), &base, &mover);
            assert_eq!(got, want, "{name}");
        }
    }
}
