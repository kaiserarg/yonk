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
//! misplacing the edit still counts as caught. So does an edit to a line that
//! the old place kept a copy of ([`copy_left`]): git changes only one of them.
//!
//! Git conflicts instead when the code went into a new function that the old
//! place now calls. [`merge`] then makes the other side's edit in that helper
//! itself, where every sign says the code there is the same code and the edit
//! means the same thing in it: the old place calls the helper once, in the very
//! cases in which the code ran ([`runs_as_before`]), the names it uses must
//! hold the same values ([`Values`]) and not be copies that it could change,
//! and `self` or `this` be the same object. A name that is private to a class (`__key` in Python,
//! `#key` or a `private` member in TypeScript) must stay in that class
//! ([`private_names_hold`]). The helper must do its work at the call, whole and
//! each time: no decorator, no `defer`, and an async one is awaited
//! ([`runs_at_the_call`]). The call must stand between the same statements as
//! the code did ([`in_order`]). An edited condition must have moved with all of
//! its branches ([`whole_statement_moved`]), and where the edit may decide
//! whether the helper returns early, the old place must return what it returns
//! ([`may_leave_early`]). Nor may the edit set a variable that the old place
//! read outside the moved code. What the moved code sets or fills and the old
//! place used outside of it must come straight from the helper's result, and
//! what follows the call must be what followed the code
//! ([`Values::nothing_missed`]). No statement may have crossed the code, not
//! even as a copy: a read that the old place does again after the call, or now
//! only there, would see what the edit changes ([`Values::nothing_crossed`]).
//! Nor may another edit stay in the old place at a line that the helper has a
//! copy of ([`Values::stays`]).
//! The same name with the same value can still mean something else under another
//! type (in Go a nil `*Order` in an interface isn't `nil`), so the helper must
//! declare what the edit uses, and what it returns, as the old function did
//! ([`Values::typed_alike`]).
//! In doubt it declines and the conflict stays.

use super::{line, MergeOptions, MergeOutcome, MergeStrategy, Parsed, Sources};
use crate::parse::parse_for_merge_many;
use crate::Language;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Point, Tree};

/// Trimmed code lines (not blank, not a lone closer) of `text`, counted.
fn counts(text: &str) -> HashMap<&str, usize> {
    let mut m = HashMap::new();
    for l in text.lines().filter_map(super::code_line) {
        *m.entry(l).or_insert(0) += 1;
    }
    m
}

/// Whether `side` still holds the code lines `body` (at least two of them):
/// at least 60% of them, each as many times as `base` holds it, so a copy
/// elsewhere in the file doesn't count for a deleted one.
fn still_held(body: &[&str], base: &Trimmed, side: &Trimmed) -> bool {
    let kept = body.iter().filter(|l| side.count(l) >= base.count(l));
    body.len() >= 2 && kept.count() * 5 >= body.len() * 3
}

/// How many lines of a whole file trim to a given one. Counted once per file:
/// a definition can have thousands of lines, and looking through the file for
/// each of them took 15 s on a 400 KB test class.
struct Trimmed<'a>(HashMap<&'a str, usize>);

impl<'a> Trimmed<'a> {
    fn new(text: &'a str) -> Self {
        let mut m = HashMap::new();
        for l in text.lines() {
            *m.entry(l.trim()).or_insert(0) += 1;
        }
        Trimmed(m)
    }

    fn count(&self, line: &str) -> usize {
        self.0.get(line).copied().unwrap_or(0)
    }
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
fn changed(a: &[&str], b: &[&str]) -> Range<usize> {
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
/// `core` and `mover_core` are the definition in `base` and in `mover`.
fn copy_left(core: &str, mover_core: &str, other_core: &str, base: &str, mover: &str) -> bool {
    let (a, b) = (code(core), code(other_core));
    let range = changed(&a, &b);
    let touched = if range.is_empty() {
        range.start.saturating_sub(1)..(range.end + 1).min(a.len())
    } else {
        range
    };
    copied(&a[touched], core, mover_core, base, mover)
}

/// Whether `mover` holds a new copy of one of the code lines `touched`.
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
fn copied(touched: &[&str], core: &str, mover_core: &str, base: &str, mover: &str) -> bool {
    let (in_base, in_mover) = (Trimmed::new(base), Trimmed::new(mover));
    if touched.iter().any(|l| in_mover.count(l) > in_base.count(l)) {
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
    // The new copies outside the definition, per line.
    let mut fresh: HashMap<&str, usize> = HashMap::new();
    for (pair, n) in &mover_out {
        *fresh.entry(pair.1).or_insert(0) += match base_out.get(pair) {
            Some(old) if !in_core.contains_key(pair) => n.saturating_sub(*old),
            _ => *n,
        };
    }
    touched.iter().any(|l| {
        let Some(kept) = kept.get(l) else {
            return false;
        };
        let fresh = fresh.get(l).copied().unwrap_or(0);
        // An edit may reach past the definition, to a line `core` lacks.
        kept + fresh > had.get(l).copied().unwrap_or(0)
    })
}

/// Whether the mover took code out of one definition but left a copy of a line
/// there that the edit `core` to `other_core` touches: the edit reaches only
/// one of the two, even where the definition merges clean by itself.
///
/// `core`, `mover_core` and `other_core` are the definition in base and on both
/// sides, `renamed` whether the mover gave it a new name. `units` holds the
/// other units the mover added or changed: base's text (`""` for a new one)
/// and the mover's. The moved code is in one of them when that one gained a
/// line that the definition lost. Or the matcher paired the definition with
/// the new helper, and a new unit that has at least two of its lines is what is
/// left of it.
///
/// When only comments moved, the other lines of that unit were written anew, and
/// one of them is a copy only beside a line it stood beside in the definition:
/// a helper often repeats a call every function makes.
///
/// Gains count for each unit alone: the mover may cut the same line elsewhere.
pub(super) fn copy_left_alone(
    core: &str,
    mover_core: &str,
    other_core: &str,
    renamed: bool,
    units: &[(&str, &str)],
    alg: line::DiffAlgorithm,
) -> bool {
    if units.is_empty() {
        return false;
    }
    let (had, kept) = (counts(core), counts(mover_core));
    let held = |l: &str| kept.get(l).copied().unwrap_or(0);
    // Nothing left the definition.
    if !renamed && had.iter().all(|(l, n)| held(l) >= *n) {
        return false;
    }
    let mut touched = touched_lines(core, mover_core, other_core, alg);
    touched.retain(|l, _| kept.contains_key(l));
    if touched.is_empty() {
        return false;
    }
    let beside = std::cell::OnceCell::new();
    let mut gained: HashMap<&str, usize> = HashMap::new();
    for (was, now) in units {
        let before = counts(was);
        let mut gains = counts(now);
        gains.retain(|l, n| {
            *n = n.saturating_sub(before.get(l).copied().unwrap_or(0));
            *n > 0 && had.contains_key(l)
        });
        let moved = gains.keys().any(|l| held(l) < had[l]);
        if moved && gains.keys().all(|l| is_comment(l) || held(l) >= had[l]) {
            let beside = beside.get_or_init(|| pairs(core));
            let now = pairs(now);
            gains.retain(|l, _| {
                let mut both = now.keys().filter(|p| beside.contains_key(*p));
                both.any(|(a, b)| a == l || b == l)
            });
        }
        // Code inserted beside a line leaves it as it is. A unit that gained
        // that one line and nothing else doesn't show where the code went.
        if let (1, Some(l)) = (gains.len(), gains.keys().next()) {
            if touched.get(l) == Some(&false) {
                continue;
            }
        }
        if moved || (renamed && was.is_empty() && gains.len() >= 2) {
            for (l, n) in gains {
                *gained.entry(l).or_insert(0) += n;
            }
        }
    }
    touched.keys().any(|l| {
        let new = gained.get(l).copied().unwrap_or(0);
        new > 0 && held(l) + new > had.get(l).copied().unwrap_or(0)
    })
}

/// Whether the code line `l` is only a comment: `//`, or `#` and a space.
fn is_comment(l: &str) -> bool {
    l.starts_with("//") || l.starts_with("# ")
}

/// The code lines of `core` that the edit to `other_core` replaces or deletes,
/// and those on either side of code it inserts, each with whether the edit
/// replaces or deletes it. Lines that only stand between
/// two edits are not touched, nor are those of an edit that `mover_core` has
/// too, at the same place: the mover made it itself, whatever it copied. The raw
/// lines are compared: in Python a new indentation is an edit.
fn touched_lines<'a>(
    core: &'a str,
    mover_core: &str,
    other_core: &str,
    alg: line::DiffAlgorithm,
) -> HashMap<&'a str, bool> {
    let old: Vec<&str> = core.split_inclusive('\n').collect();
    let new: Vec<&str> = other_core.split_inclusive('\n').collect();
    let blank = |lines: &[&str]| lines.iter().all(|l| l.trim().is_empty());
    let mover: Vec<&str> = mover_core.split_inclusive('\n').collect();
    let movers = line::diff_ranges(core, mover_core, alg);
    let mut touched = HashMap::new();
    for (was, now) in line::diff_ranges(core, other_core, alg) {
        let (Some(cut), Some(put)) = (old.get(was.clone()), new.get(now)) else {
            continue;
        };
        if movers
            .iter()
            .any(|(at, to)| *at == was && mover.get(to.clone()) == Some(put))
        {
            continue;
        }
        let mut code = cut.iter().filter_map(|l| super::code_line(l)).peekable();
        if code.peek().is_some() {
            touched.extend(code.map(|l| (l, true)));
        } else if !blank(cut) || !blank(put) {
            let (above, below) = (&old[..was.start], &old[was.end..]);
            let above = above.iter().rev().find_map(|l| super::code_line(l));
            let below = below.iter().find_map(|l| super::code_line(l));
            for l in above.into_iter().chain(below) {
                touched.entry(l).or_insert(false);
            }
        }
    }
    touched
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
    let Range { start: lo, end: hi } = changed(&a, &b);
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
    // Each dropped occurrence once: `still_held` counts per line.
    let mut dropped = code(core);
    dropped.retain(|l| m.get(l).copied().unwrap_or(0) < b[l]);
    if dropped.len() < 2 {
        return false;
    }
    let (in_base, in_mover) = (Trimmed::new(base), Trimmed::new(mover));
    if !still_held(&dropped, &in_base, &in_mover) {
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
    let (in_other, in_merged) = (Trimmed::new(other), Trimmed::new(merged));
    let counted = edited.iter().all(|l| {
        let want = (in_mover.count(l) + in_other.count(l)).checked_sub(in_base.count(l));
        want == Some(in_merged.count(l))
    });
    counted && landed_in_moved(core, other_core, base, mover, merged)
}

/// Whether git's clean result `merged` holds the edit `core` to `other_core` in
/// the one place where `mover` still has the definition as it is in `base`.
/// Nothing moved then, so a line of it in code that `mover` added is no copy
/// left behind (see [`copy_left`]).
///
/// The edited definition must be new in `merged`, and the old one gone. Nor may
/// `mover` have a second one under the same header, as the two branches of an
/// `#if` can: the edit may belong in both.
/// `base`, `mover` and `merged` are whole files.
pub(super) fn edited_in_place(
    core: &str,
    other_core: &str,
    base: &str,
    mover: &str,
    merged: &str,
) -> bool {
    let (core, other_core) = (core.trim(), other_core.trim());
    if core.is_empty() || other_core.is_empty() {
        return false;
    }
    let count = |text: &str, part: &str| text.matches(part).count();
    let header = core.lines().next().unwrap_or(core).trim_end();
    count(base, header) == count(mover, header)
        && count(base, core) == 1
        && count(mover, core) == 1
        && count(mover, other_core) == 0
        && count(merged, other_core) == 1
        // An edit can leave all of the old text inside the new.
        && count(merged, core) == count(other_core, core)
}

/// The clean merge of a file where one side moved code out of a function into
/// a new one it calls, and the other side edited that code in the old place:
/// the edit is made in the new place, and the rest merges as always.
pub(super) fn merge(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
) -> Option<String> {
    let known = [
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Python,
        Language::Go,
    ];
    if !known.contains(&lang) {
        return None;
    }
    let [base, ours, theirs] = [
        Version::new(src.base, &parses[0].tree),
        Version::new(src.ours, &parses[1].tree),
        Version::new(src.theirs, &parses[2].tree),
    ];
    let by_ours = follow(lang, [&base, &ours, &theirs], true, opts);
    let by_theirs = follow(lang, [&base, &theirs, &ours], false, opts);
    match (by_ours, by_theirs) {
        (Some(text), None) | (None, Some(text)) => Some(text),
        _ => None,
    }
}

/// One version of the file. Rows are line indices, as the tree has them.
struct Version<'a> {
    text: &'a str,
    root: Node<'a>,
    lines: Vec<&'a str>,
    /// The lines that aren't blank: row and trimmed text, in order.
    full: Vec<(usize, &'a str)>,
}

impl<'a> Version<'a> {
    fn new(text: &'a str, tree: &'a Tree) -> Self {
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let full = full_lines(&lines);
        Version {
            text,
            root: tree.root_node(),
            lines,
            full,
        }
    }

    /// The trimmed lines of `rows` that aren't blank.
    fn trimmed(&self, rows: &Range<usize>) -> Vec<&'a str> {
        let at = self.full.partition_point(|(r, _)| *r < rows.start);
        self.full
            .iter()
            .skip(at)
            .take_while(|(r, _)| *r < rows.end)
            .map(|(_, l)| *l)
            .collect()
    }

    /// The trimmed code lines of `rows`.
    fn code(&self, rows: Range<usize>) -> Vec<&'a str> {
        let mut lines = self.trimmed(&rows);
        lines.retain(|l| super::code_line(l).is_some());
        lines
    }

    /// The bytes of `rows`, without the space around them.
    fn bytes(&self, rows: &Range<usize>) -> Option<Range<usize>> {
        let start = self.first(rows.start)?.start_byte();
        let line = self.lines.get(rows.end.checked_sub(1)?)?;
        let offset = line.as_ptr() as usize - self.text.as_ptr() as usize;
        Some(start..offset + line.trim_end().len())
    }

    fn indent(&self, row: usize) -> &'a str {
        self.lines.get(row).map_or("", |l| indent(l))
    }

    fn str(&self, node: Node) -> &'a str {
        self.text.get(node.byte_range()).unwrap_or("")
    }

    /// The first token of the line `row`.
    fn first(&self, row: usize) -> Option<Node<'a>> {
        let col = self.indent(row).len();
        self.root
            .descendant_for_point_range(Point::new(row, col), Point::new(row, col + 1))
    }

    /// The nearest named function around `rows`, if they are in its body.
    fn function(&self, rows: &Range<usize>) -> Option<Node<'a>> {
        let last = rows.end.checked_sub(1)?;
        let end = self.lines.get(last)?.trim_end().len();
        let start = Point::new(rows.start, self.indent(rows.start).len());
        let mut node = self
            .root
            .descendant_for_point_range(start, Point::new(last, end))?;
        while !is_named_function(node) {
            node = node.parent()?;
        }
        let body = body_rows(node)?;
        (body.start <= rows.start && rows.end <= body.end).then_some(node)
    }

    /// The only function named `name`.
    fn only_function(&self, name: &str) -> Option<Node<'a>> {
        let mut found = Vec::new();
        self.walk(&(0..self.lines.len()), |n| {
            if is_named_function(n) && self.name(n) == Some(name) {
                found.push(n);
            }
        });
        match found[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    fn name(&self, function: Node) -> Option<&'a str> {
        let name = self.str(function.child_by_field_name("name")?);
        (!name.is_empty()).then_some(name)
    }

    /// Visits every node that has a part in `rows`, parents first.
    fn walk(&self, rows: &Range<usize>, mut visit: impl FnMut(Node<'a>)) {
        let mut stack = vec![self.root];
        while let Some(node) = stack.pop() {
            if node.start_position().row >= rows.end || node.end_position().row < rows.start {
                continue;
            }
            visit(node);
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor));
        }
    }

    /// The names in `rows`, leaving out properties.
    fn names(&self, rows: &Range<usize>) -> Vec<Name<'a>> {
        let mut out = Vec::new();
        self.walk(rows, |node| {
            if node.child_count() == 0 && rows.contains(&node.start_position().row) {
                if let Some(binds) = role(node) {
                    let text = self.str(node);
                    out.push(Name { text, binds, node });
                }
            }
        });
        out
    }
}

/// An identifier. `binds`: it declares or sets the name, or is a label.
struct Name<'a> {
    text: &'a str,
    binds: bool,
    node: Node<'a>,
}

fn full_lines<'a>(lines: &[&'a str]) -> Vec<(usize, &'a str)> {
    let trimmed = lines.iter().map(|l| l.trim()).enumerate();
    trimmed.filter(|(_, l)| !l.is_empty()).collect()
}

fn indent(line: &str) -> &str {
    line.get(..line.len() - line.trim_start().len())
        .unwrap_or("")
}

fn is_named_function(node: Node) -> bool {
    matches!(
        node.kind(),
        "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "method_declaration"
            | "function_definition"
    )
}

/// The rows of a function's body, without the line that opens a block.
fn body_rows(function: Node) -> Option<Range<usize>> {
    let body = function.child_by_field_name("body")?;
    let start = body.start_position().row;
    let opener = body.child(0).is_some_and(|c| c.kind() == "{");
    Some(start + usize::from(opener)..body.end_position().row + 1)
}

/// Whether names can belong to `node` alone. Broad on purpose: one scope too
/// many only makes a name look further away.
fn is_scope(node: Node) -> bool {
    // Python's blocks, `if` and `for` have no names of their own.
    let suite = |n: Node| n.kind() == "block" && n.child(0).map_or(true, |c| c.kind() != "{");
    let python = |field| node.child_by_field_name(field).is_some_and(suite);
    match node.kind() {
        "block" => !suite(node),
        "if_statement" => !python("consequence"),
        "for_statement" => !python("body"),
        "statement_block"
        | "function_expression"
        | "generator_function"
        | "arrow_function"
        | "class_body"
        | "for_in_statement"
        | "catch_clause"
        | "switch_body"
        | "class_static_block"
        | "lambda"
        | "class_definition"
        | "list_comprehension"
        | "set_comprehension"
        | "dictionary_comprehension"
        | "generator_expression"
        | "func_literal"
        | "expression_switch_statement"
        | "type_switch_statement"
        | "select_statement"
        | "expression_case"
        | "type_case"
        | "default_case"
        | "communication_case" => true,
        _ => is_named_function(node) || node.parent().is_none(),
    }
}

/// The scopes around `node`, itself included, inside out.
fn scopes<'a>(node: Node<'a>) -> impl Iterator<Item = Node<'a>> {
    std::iter::successors(Some(node), |n| n.parent()).filter(|n| is_scope(*n))
}

/// The name of the field of `parent` that `child` is in.
fn field_of(parent: Node, child: Node) -> Option<&'static str> {
    let mut cursor = parent.walk();
    let mut more = cursor.goto_first_child();
    while more {
        if cursor.node() == child {
            return cursor.field_name();
        }
        more = cursor.goto_next_sibling();
    }
    None
}

/// Whether the leaf `node` binds a name (or sets it, or is a label) or reads
/// one; `None` if it is no name, or a property's.
fn role(node: Node) -> Option<bool> {
    match node.kind() {
        "identifier"
        | "type_identifier"
        | "package_identifier"
        | "shorthand_property_identifier" => {}
        "statement_identifier" | "label_name" | "shorthand_property_identifier_pattern" => {
            return Some(true)
        }
        _ => return None,
    }
    let mut at = node;
    while let Some(parent) = at.parent() {
        let field = field_of(parent, at);
        let binding = match parent.kind() {
            // Properties.
            "attribute" if field == Some("attribute") => return None,
            "keyword_argument" | "qualified_type" | "nested_type_identifier"
                if field == Some("name") =>
            {
                return None
            }
            // Part of a pattern or a list: what holds it decides.
            "case_pattern" => true,
            "as_pattern" if field == Some("alias") => true,
            "pair_pattern" if field != Some("value") => false,
            "assignment_pattern" | "object_assignment_pattern" if field != Some("left") => false,
            "expression_list"
            | "parenthesized_expression"
            | "tuple"
            | "list"
            | "list_splat"
            | "as_pattern_target"
            | "typed_parameter"
            | "dotted_name"
            | "non_null_expression" => {
                at = parent;
                continue;
            }
            // A cast can be set through, `(x as any) = y`; its type can't.
            "as_expression" | "satisfies_expression" if parent.named_child(0) == Some(at) => {
                at = parent;
                continue;
            }
            "type_assertion"
                if parent.named_child(parent.named_child_count().saturating_sub(1) as _)
                    == Some(at) =>
            {
                at = parent;
                continue;
            }
            kind if kind.ends_with("_pattern") => {
                at = parent;
                continue;
            }
            "assignment"
            | "augmented_assignment"
            | "assignment_expression"
            | "augmented_assignment_expression"
            | "assignment_statement"
            | "short_var_declaration"
            | "for_statement"
            | "for_in_clause"
            | "for_in_statement"
            | "range_clause"
            | "receive_statement"
            | "type_alias_statement" => field == Some("left"),
            "variable_declarator"
            | "named_expression"
            | "default_parameter"
            | "typed_default_parameter"
            | "var_spec"
            | "const_spec"
            | "type_spec"
            | "type_alias"
            | "parameter_declaration"
            | "variadic_parameter_declaration"
            | "type_parameter_declaration"
            | "type_parameter"
            | "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "import_spec"
            | "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "generator_function"
            | "function_signature"
            | "function_definition"
            | "class_definition"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "enum_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "internal_module"
            | "module" => field == Some("name"),
            "required_parameter" | "optional_parameter" => field == Some("pattern"),
            "arrow_function" | "catch_clause" => field == Some("parameter"),
            "type_switch_statement" | "aliased_import" => field == Some("alias"),
            "formal_parameters"
            | "parameters"
            | "lambda_parameters"
            | "type_parameters"
            | "import_clause"
            | "namespace_import"
            | "import_specifier"
            | "import_require_clause"
            | "import_alias"
            | "inc_statement"
            | "dec_statement"
            | "update_expression"
            | "delete_statement"
            | "global_statement"
            | "nonlocal_statement" => true,
            _ => false,
        };
        return Some(binding);
    }
    Some(false)
}

/// Whether the binding `node` is one of the file's own: outside every
/// function, class and block.
fn top_level(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    // The name of a function belongs to the scope around the function,
    // unless the function is a value.
    let own = is_scope(parent) && field_of(parent, node) == Some("name");
    let value = matches!(
        parent.kind(),
        "function_expression" | "generator_function" | "class"
    );
    let from = if own { parent.parent() } else { Some(parent) };
    let scope = from.and_then(|n| scopes(n).next());
    !value && scope.is_some_and(|s| s.parent().is_none())
}

/// Whether a Go import without a name of its own binds `name`.
fn go_import(v: &Version, name: &str) -> bool {
    let mut found = false;
    v.walk(&(0..v.lines.len()), |n| {
        if n.kind() == "import_spec" && n.child_by_field_name("name").is_none() {
            let path = n.child_by_field_name("path").map_or("", |p| v.str(p));
            found |= path.trim_matches(['"', '`']).rsplit('/').next() == Some(name);
        }
    });
    found
}

/// How a moved line's indentation changed.
#[derive(Clone, Copy, PartialEq)]
enum Shift<'a> {
    Add(&'a str),
    Remove(&'a str),
}

impl<'a> Shift<'a> {
    fn between(was: &'a str, now: &'a str) -> Option<Self> {
        match was.strip_suffix(now) {
            Some(gone) => Some(Shift::Remove(gone)),
            None => now.strip_suffix(was).map(Shift::Add),
        }
    }

    fn apply(self, line: &str) -> Option<String> {
        match self {
            _ if line.trim().is_empty() => Some(line.to_owned()),
            Shift::Add(more) => Some(format!("{more}{line}")),
            Shift::Remove(gone) => line.strip_prefix(gone).map(str::to_owned),
        }
    }
}

/// An edit to moved code.
struct Moved {
    /// The edited rows in base.
    old: Range<usize>,
    /// The rows of the edit in the version that made it.
    new: Range<usize>,
    /// Where the mover has the rows `old`.
    at: Range<usize>,
    /// The edit, indented for its new place.
    lines: Vec<String>,
    /// The unbroken moved code around the edit: indices of the mover's
    /// [`Version::full`].
    run: Range<usize>,
}

/// [`merge`] for the edits of `other` to code that `mover` moved.
fn follow(
    lang: Language,
    versions: [&Version; 3],
    mover_is_ours: bool,
    opts: &line::MergeOptions,
) -> Option<String> {
    let [base, mover, other] = versions;
    let hunks = line::diff_ranges(base.text, other.text, opts.diff_algorithm);
    // Most conflicts end here, before any tree is walked.
    let once = |old: &Range<usize>| {
        let lines = base.trimmed(old);
        find(&base.full, &lines).is_some() && find(&mover.full, &lines).is_some()
    };
    let replaces = |(old, new): &&(Range<usize>, Range<usize>)| !old.is_empty() && !new.is_empty();
    if !hunks.iter().filter(replaces).any(|(old, _)| once(old)) {
        return None;
    }
    let (mut left, mut stay) = (Vec::new(), Vec::new());
    for (old, new) in hunks {
        match left_function(base, mover, &old) {
            Some(function) => left.push((function, old, new)),
            None => stay.push((old, new)),
        }
    }
    let mut moved = Vec::new();
    for (function, old, new) in left {
        moved.push(moved_hunk(versions, function, old, new, &stay)?);
    }
    if moved.is_empty() {
        return None;
    }

    moved.sort_by_key(|m| m.new.start);
    let mut other_lines = other.lines.clone();
    for m in moved.iter().rev() {
        let old = base.lines.get(m.old.clone())?;
        other_lines.splice(m.new.clone(), old.iter().copied());
    }
    let other_text = other_lines.concat();
    moved.sort_by_key(|m| m.at.start);
    if moved.windows(2).any(|w| w[0].at.end > w[1].at.start) {
        return None;
    }
    let mut mover_lines = mover.lines.clone();
    for m in moved.iter().rev() {
        mover_lines.splice(m.at.clone(), m.lines.iter().map(String::as_str));
    }
    let mover_text = mover_lines.concat();

    let text = if other_text == base.text {
        mover_text
    } else {
        let (ours, theirs) = match mover_is_ours {
            true => (&mover_text, &other_text),
            false => (&other_text, &mover_text),
        };
        merge_rest(lang, base.text, ours, theirs, opts)?
    };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let result = full_lines(&lines);
    let landed = moved.iter().all(|m| {
        edited_run(mover, m, &moved).is_some_and(|(was, now)| {
            starts(&result, &was).next().is_none() && find(&result, &now).is_some()
        })
    });
    landed.then_some(text)
}

/// The merge of what is left once the moved edits are in place. Not a plain
/// line merge, which could clear a conflict that Yonk keeps on purpose.
fn merge_rest(
    lang: Language,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
) -> Option<String> {
    let parsed = parse_for_merge_many(lang, [base, ours, theirs]);
    let [Ok((b, gb)), Ok((o, go)), Ok((t, gt))] = parsed else {
        return None;
    };
    if crate::parse::missed_error(lang, [&b, &o, &t]) {
        return None;
    }
    let opts = MergeOptions {
        line: *opts,
        ..MergeOptions::default()
    };
    let src = Sources { base, ours, theirs };
    let grouped = Some([gb, go, gt]);
    let r = super::merge_with_empty_ends(lang, src, [&b, &o, &t], grouped, &opts, None).ok()?;
    match (r.outcome, r.strategy) {
        (MergeOutcome::Clean(text), MergeStrategy::Entity | MergeStrategy::GitIdentical)
            if r.breaks == 0 =>
        {
            Some(text)
        }
        _ => None,
    }
}

/// The run of moved code around the edit `m`, before and after `all` edits.
fn edited_run<'a>(
    mover: &Version<'a>,
    m: &Moved,
    all: &'a [Moved],
) -> Option<(Vec<&'a str>, Vec<&'a str>)> {
    let run = mover.full.get(m.run.clone())?;
    let rows = run.first()?.0..run.last()?.0 + 1;
    let mut now = Vec::new();
    for (row, line) in run {
        let Some(edit) = all.iter().find(|e| e.at.contains(row)) else {
            now.push(*line);
            continue;
        };
        if edit.at.start < rows.start || edit.at.end > rows.end {
            return None;
        }
        if *row == edit.at.start {
            let lines = edit.lines.iter().map(|l| l.trim());
            now.extend(lines.filter(|l| !l.is_empty()));
        }
    }
    Some((run.iter().map(|(_, l)| *l).collect(), now))
}

/// Where `run` occurs in `lines` as neighbours, blank lines aside.
fn starts<'l>(lines: &'l [(usize, &str)], run: &'l [&str]) -> impl Iterator<Item = usize> + 'l {
    lines
        .windows(run.len().max(1))
        .enumerate()
        .filter(move |(_, w)| !run.is_empty() && w.iter().map(|(_, l)| l).eq(run))
        .map(|(i, _)| i)
}

/// Where `run` occurs in `lines`, if it does exactly once.
fn find(lines: &[(usize, &str)], run: &[&str]) -> Option<usize> {
    let mut found = starts(lines, run);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The function of base whose code in `old` (or right around it, for an
/// insertion) `mover` took out of it, while keeping the function.
fn left_function<'a>(base: &Version<'a>, mover: &Version, old: &Range<usize>) -> Option<Node<'a>> {
    let rows = if old.is_empty() {
        let at = base.full.partition_point(|(r, _)| *r < old.start);
        base.full.get(at.checked_sub(1)?)?.0..base.full.get(at)?.0 + 1
    } else {
        old.clone()
    };
    let mut code = base.trimmed(&rows);
    code.retain(|l| super::code_line(l).is_some());
    if code.is_empty() {
        return None;
    }
    let function = base.function(&rows)?;
    let kept = mover.only_function(base.name(function)?)?;
    let kept = mover.trimmed(&(kept.start_position().row..kept.end_position().row + 1));
    (!code.iter().any(|l| kept.contains(l))).then_some(function)
}

/// Tokens that act on the function they are in, so that adding or dropping
/// one can mean something else in the helper.
const FLOW: &[&str] = &[
    "async",
    "await",
    "break",
    "continue",
    "defer",
    "fallthrough",
    "global",
    "go",
    "goto",
    "nonlocal",
    "raise",
    "return",
    "super",
    // Of `new.target`.
    "target",
    "this",
    "throw",
    "yield",
];

/// What an edit must leave as it is.
#[derive(PartialEq)]
struct Frame<'a> {
    flow: Vec<&'a str>,
    /// The names it binds, sets or jumps to.
    bound: Vec<&'a str>,
    /// How far its brackets close what is open before it, and how many more
    /// they open than close.
    depth: (i32, i32),
}

/// `None` where `rows` touch a string of several lines.
fn frame<'a>(v: &Version<'a>, rows: &Range<usize>, names: &[Name<'a>]) -> Option<Frame<'a>> {
    let (mut flow, mut brackets, mut in_string) = (Vec::new(), Vec::new(), false);
    v.walk(rows, |n| {
        let (from, to) = (n.start_position().row, n.end_position().row);
        let kind = n.kind();
        let text = ["string", "template", "jsx_text"];
        in_string |= from != to && text.iter().any(|s| kind.contains(s));
        if n.child_count() > 0 || !rows.contains(&from) {
            return;
        }
        match kind {
            "{" | "(" | "[" | "${" => brackets.push((n.start_byte(), 1)),
            "}" | ")" | "]" => brackets.push((n.start_byte(), -1)),
            "identifier" if ["self", "cls", "arguments"].contains(&v.str(n)) => flow.push(v.str(n)),
            _ if FLOW.contains(&kind) => flow.push(kind),
            _ => {}
        }
    });
    let quoted = |l: &&str| ["`", "\"\"\"", "'''"].iter().any(|q| l.contains(q));
    if in_string || v.lines.get(rows.clone())?.iter().any(quoted) {
        return None;
    }
    brackets.sort_unstable();
    let (mut low, mut depth) = (0, 0);
    for (_, step) in brackets {
        depth += step;
        low = low.min(depth);
    }
    let mut bound: Vec<&str> = names.iter().filter(|n| n.binds).map(|n| n.text).collect();
    flow.sort_unstable();
    bound.sort_unstable();
    Some(Frame {
        flow,
        bound,
        depth: (low, depth),
    })
}

/// The edit `old` -> `new` to code that left `function`, if it can be made
/// where the code went: a new function that the old one calls, which holds
/// the edited lines and their neighbours unchanged but for the indentation.
/// `stay`: the edits of `other` that merge where they were made.
fn moved_hunk(
    [base, mover, other]: [&Version; 3],
    function: Node,
    old: Range<usize>,
    new: Range<usize>,
    stay: &[(Range<usize>, Range<usize>)],
) -> Option<Moved> {
    // The same lines, once in base and once in the mover.
    let was = base.trimmed(&old);
    if new.is_empty() || was.is_empty() {
        return None;
    }
    let (from, to) = (find(&base.full, &was)?, find(&mover.full, &was)?);
    let (from, to) = (from..from + was.len(), to..to + was.len());
    let rows = |v: &Version, r: &Range<usize>| {
        let lines = v.full.get(r.clone())?;
        Some(lines.first()?.0..lines.last()?.0 + 1)
    };
    if rows(base, &from)? != old {
        return None;
    }
    let at = rows(mover, &to)?;

    // Out of a function that is still there, into a new one that it calls.
    let name = base.name(function)?;
    base.only_function(name)?;
    let kept = mover.only_function(name)?;
    let edited = other.function(&new)?;
    let helper = mover.function(&at)?;
    let helper_name = mover.name(helper)?;
    mover.only_function(helper_name)?;
    let known = |v: &Version| v.lines.iter().any(|l| super::mentions(l, helper_name));
    if other.name(edited) != Some(name) || known(base) || known(other) {
        return None;
    }
    let calls = calls_of(mover, kept, helper_name);
    // A second call may stand for other code that only looked alike.
    let [call] = calls[..] else {
        return None;
    };
    if !reaches(mover, call, kept, helper) {
        return None;
    }

    // The neighbours moved along, all by the same indentation.
    let shift_of = |b: usize, m: usize| {
        let (b, m) = (base.full.get(b)?, mover.full.get(m)?);
        (b.1 == m.1).then(|| Shift::between(base.indent(b.0), mover.indent(m.0)))?
    };
    let shift = shift_of(from.start, to.start)?;
    let same = |b: usize, m: usize| shift_of(b, m) == Some(shift);
    if !from.clone().zip(to.clone()).all(|(b, m)| same(b, m)) {
        return None;
    }
    let (inside_f, inside_h) = (body_rows(function)?, body_rows(helper)?);
    let along = |b: Option<usize>, m: Option<usize>| {
        let (Some(b), Some(m)) = (b, m) else {
            return false;
        };
        base.full.get(b).is_some_and(|l| inside_f.contains(&l.0))
            && mover.full.get(m).is_some_and(|l| inside_h.contains(&l.0))
            && same(b, m)
    };
    let (mut above, mut below) = (0, 0);
    while along(
        from.start.checked_sub(above + 1),
        to.start.checked_sub(above + 1),
    ) {
        above += 1;
    }
    while along(Some(from.end + below), Some(to.end + below)) {
        below += 1;
    }
    let run = to.start - above..to.end + below;
    let run_in_base = from.start - above..from.end + below;
    let was_run = base.full.get(run_in_base.clone())?;
    let code = was_run.iter().filter_map(|(_, l)| super::code_line(l));
    if above == 0 || below == 0 || code.count() < 3 {
        return None;
    }
    if !only_new_callers(base, mover, kept, helper, helper_name) {
        return None;
    }
    let spot = |v, function, code| Spot {
        v,
        function,
        code,
        caller: None,
        params: HashMap::new(),
    };
    let in_kept = spot(mover, kept, call);
    let in_helper = Spot {
        caller: Some(&in_kept),
        params: params(mover, helper),
        ..spot(mover, helper, mover.first(at.start)?)
    };
    let in_base = spot(base, function, base.first(old.start)?);
    let run_rows = rows(base, &run_in_base)?;
    if !runs_as_before(&in_base, &in_kept, &in_helper)
        || !runs_at_the_call(mover, helper, call, function, kept)
        || !whole_statement_moved(base, &old, &run_rows, function)
        || !in_order(
            (base, function, &run_rows),
            (mover, kept, call),
            (helper, &rows(mover, &run)?),
        )
        || may_leave_early(mover, helper, &at) && !is_returned(call)
    {
        return None;
    }

    // The edit says the same thing there.
    let (old_names, new_names) = (base.names(&old), other.names(&new));
    let frame_of_old = frame(base, &old, &old_names)?;
    if frame(mover, &at, &mover.names(&at))? != frame_of_old
        || frame(other, &new, &new_names)? != frame_of_old
    {
        return None;
    }
    // What stayed in the old function and uses a variable that the edit sets
    // must get that in another way by now, which misses the edit.
    let read_outside = base.names(&body_rows(function)?).into_iter().any(|n| {
        let row = n.node.start_position().row;
        // `n += 1` further down reads it as well.
        (row >= run_rows.end || !n.binds && row < run_rows.start)
            && old_names.iter().any(|o| o.binds && o.text == n.text)
    });
    if read_outside {
        return None;
    }
    if !private_names_hold([base, mover, other], [function, kept, helper, edited], &new) {
        return None;
    }
    let own_object = [
        (base, &old, function),
        (mover, &at, helper),
        (other, &new, edited),
    ]
    .iter()
    .all(|(v, rows, f)| object_holds(v, rows, *f));
    let uses_object = frame_of_old
        .flow
        .iter()
        .any(|f| ["self", "this", "cls", "super", "arguments"].contains(f));
    if uses_object && !(own_object && class_of(helper).is_some()) {
        return None;
    }
    // What the helper returns is what the old function returned only if that
    // one hands it on. Another caller would get the new value too, and nobody
    // edited that one.
    let gives_back = frame_of_old
        .flow
        .iter()
        .any(|f| ["return", "yield"].contains(f))
        || own_nodes(mover, helper).iter().any(|n| {
            n.kind() == "return_statement"
                && n.start_position().row < at.end
                && n.end_position().row >= at.start
        });
    let everywhere = every_call(mover, helper, helper_name);
    let only_caller = everywhere.as_ref().is_some_and(|c| c.len() == calls.len());
    if gives_back && !(only_caller && is_returned(call)) {
        return None;
    }
    let values = Values {
        base: Place::new(base, function, run_rows, &old),
        mover: Place::new(mover, helper, rows(mover, &run)?, &at),
        other: Place::new(other, edited, new.clone(), &new),
        kept,
        calls: everywhere,
        params: params(mover, helper),
    };
    if !values.hold(&old_names, &new_names)
        || !values.nothing_missed(call)
        || !values.nothing_crossed(call)
        || !values.typed_alike()
        || gives_back && !values.results_alike()
        || !stay.iter().all(|(o, n)| values.stays(o, n))
    {
        return None;
    }

    // Further out than all of the run, it would belong to other code.
    let least = was_run.iter().map(|(r, _)| base.indent(*r).len()).min()?;
    let new_lines = other.lines.get(new.clone())?;
    if new_lines
        .iter()
        .any(|l| !l.trim().is_empty() && indent(l).len() < least)
    {
        return None;
    }
    let crlf = |l: &str| l.strip_suffix('\n').map(|l| l.ends_with('\r'));
    let ending = crlf(mover.lines.get(at.start)?)?;
    let same_ending = |lines: &[&str]| lines.iter().all(|l| crlf(l) == Some(ending));
    if !same_ending(new_lines)
        || !same_ending(base.lines.get(old.clone())?)
        || !same_ending(mover.lines.get(at.clone())?)
    {
        return None;
    }
    let lines: Option<Vec<String>> = new_lines.iter().map(|l| shift.apply(l)).collect();
    Some(Moved {
        lines: lines?,
        old,
        new,
        at,
        run,
    })
}

/// The calls of `callee` in `function`.
fn calls_of<'a>(v: &Version<'a>, function: Node<'a>, callee: &str) -> Vec<Node<'a>> {
    let mut found = Vec::new();
    let rows = function.start_position().row..function.end_position().row + 1;
    v.walk(&rows, |n| {
        if !matches!(n.kind(), "call_expression" | "call")
            || !function.byte_range().contains(&n.start_byte())
        {
            return;
        }
        let Some(called) = n.child_by_field_name("function") else {
            return;
        };
        let member = ["property", "attribute", "field"]
            .iter()
            .find_map(|f| called.child_by_field_name(f));
        if v.str(member.unwrap_or(called)) == callee {
            found.push(n);
        }
    });
    found
}

/// Methods (and Go's `init`) that run without being called by name.
const IMPLICIT: &[&str] = &[
    "constructor",
    "init",
    "toString",
    "toJSON",
    "valueOf",
    "String",
    "Error",
];

/// Whether nothing that was there in base reaches `helper` in `mover`, but for
/// one call in `kept`, the function the code left. An existing function that now calls it
/// (in place of a loop of its own, say) would get the edit too, and nobody
/// edited that function. New callers are fine, unless existing code reaches
/// the helper through them. Only this file is seen: a caller in another one
/// goes unnoticed.
fn only_new_callers<'a>(
    base: &Version<'a>,
    mover: &Version<'a>,
    kept: Node<'a>,
    helper: Node<'a>,
    helper_name: &'a str,
) -> bool {
    let in_base = |name: &str| base.lines.iter().any(|l| super::mentions(l, name));
    let mut seen = HashSet::from([helper_name]);
    let mut todo = vec![helper_name];
    let (mut new_callers, mut called) = (false, false);
    while let Some(name) = todo.pop() {
        // Not only calls: a list, a decorator or a string can hand it on.
        let mut found = Vec::new();
        mover.walk(&(0..mover.lines.len()), |n| {
            if n.child_count() == 0 && mover.str(n) == name && !names_class(n) {
                found.push(n);
            }
        });
        for leaf in found {
            let around: Vec<Node> = std::iter::successors(leaf.parent(), |n| n.parent())
                .filter(|n| is_named_function(*n))
                .collect();
            // The old function names the helper in its one call, and nothing
            // that leads there as well. The helper doesn't call itself.
            if around.contains(&kept) {
                if name != helper_name || std::mem::replace(&mut called, true) {
                    return false;
                }
                continue;
            }
            if around.contains(&helper) {
                if helper.child_by_field_name("name") != Some(leaf) {
                    return false;
                }
                continue;
            }
            let is_new = |f: &Node<'a>| plain_name(mover, *f).is_some_and(|n| !in_base(n));
            if !around.iter().all(is_new) {
                return false;
            }
            // No function around it: code that runs with the file.
            let Some(caller) = around.last().copied() else {
                return false;
            };
            let Some(caller_name) = plain_name(mover, caller) else {
                return false;
            };
            // A method of an object literal: whoever has the object calls it.
            if caller.kind() == "method_definition" && class_of(caller).is_none() {
                return false;
            }
            let class = enclosing_class(caller).and_then(|c| mover.name(c));
            let new_class = class.filter(|c| !in_base(c));
            let dunder = caller_name.starts_with("__") && caller_name.ends_with("__");
            if new_class.is_none() && (dunder || IMPLICIT.contains(&caller_name)) {
                return false;
            }
            new_callers = true;
            todo.extend(
                [Some(caller_name), new_class]
                    .into_iter()
                    .flatten()
                    .filter(|n| seen.insert(n)),
            );
        }
    }
    // One that looks new may be an existing function under a new name.
    !new_callers || {
        let now = function_names(mover);
        let was = function_names(base);
        was.iter().all(|(n, c)| now.get(n).is_some_and(|m| m >= c))
    }
}

/// Statements after which the code that follows them may not run.
const EXITS: &[&str] = &[
    "return_statement",
    "throw_statement",
    "raise_statement",
    "break_statement",
    "continue_statement",
    "goto_statement",
    "fallthrough_statement",
    "assert_statement",
];

/// Calls that end the program, or in Go the function.
const ENDS: &[&str] = &["panic", "os.Exit", "log.Fatal", "process.exit", "sys.exit"];

/// Kinds of nodes that always run what is in them, once.
const PLAIN: &[&str] = &[
    "block",
    "statement_block",
    "statement_list",
    "switch_body",
    "expression_statement",
    "return_statement",
    "lexical_declaration",
    "variable_declaration",
    "variable_declarator",
    "var_declaration",
    "var_spec",
    "assignment",
    "assignment_expression",
    "assignment_statement",
    "short_var_declaration",
    "expression_list",
    "parenthesized_expression",
    "await",
    "await_expression",
    "arguments",
    "argument_list",
    "keyword_argument",
    "unary_expression",
    "not_operator",
    "object",
    "pair",
    "array",
    "list",
    "tuple",
    "dictionary",
];

fn is_loop(node: Node) -> bool {
    matches!(
        node.kind(),
        "for_statement" | "for_in_statement" | "while_statement" | "do_statement"
    )
}

fn is_function(node: Node) -> bool {
    is_named_function(node)
        || matches!(
            node.kind(),
            "arrow_function"
                | "function_expression"
                | "generator_function"
                | "func_literal"
                | "lambda"
        )
}

/// One case of a `switch`, `select` or `match`.
fn is_case(node: Node) -> bool {
    matches!(
        node.kind(),
        "switch_case"
            | "switch_default"
            | "expression_case"
            | "type_case"
            | "default_case"
            | "communication_case"
            | "case_clause"
    )
}

fn contains(outer: Node, inner: Node) -> bool {
    let (outer, inner) = (outer.byte_range(), inner.byte_range());
    outer.start <= inner.start && inner.end <= outer.end
}

/// A part of what decides whether some code runs.
#[derive(Clone, PartialEq)]
enum Token<'a> {
    Text(&'a str),
    /// A variable, with every place that sets it; none for a name that the
    /// function doesn't bind.
    Name(&'a str, Vec<SetBy<'a>>),
    /// What a loop goes over, with the function whose result alone it is.
    Over(Option<&'a str>, Vec<Token<'a>>),
}

#[derive(Clone, PartialEq)]
struct SetBy<'a> {
    how: Vec<&'a str>,
    /// The function whose result alone it is.
    made: Option<&'a str>,
    /// Set before the code runs, by its place in the file.
    before: bool,
    param: bool,
}

/// When some code runs: the branches, loops and closures around it, outermost
/// first, and the ways to leave before it is reached or reached again.
struct Runs<'a> {
    around: Vec<Token<'a>>,
    exits_before: Vec<Vec<Token<'a>>>,
    /// Behind it, in a loop around it.
    exits_after: Vec<Vec<Token<'a>>>,
}

/// The place of `code` in `function`. For a helper, `caller` is the place of
/// its only call, by which its parameters are read as their arguments.
struct Spot<'s, 'a> {
    v: &'s Version<'a>,
    function: Node<'a>,
    code: Node<'a>,
    caller: Option<&'s Spot<'s, 'a>>,
    params: HashMap<&'a str, Option<usize>>,
}

impl<'a> Spot<'_, 'a> {
    /// The nodes around `node` within the function, inside out.
    fn above(&self, node: Node<'a>) -> impl Iterator<Item = Node<'a>> {
        let function = self.function;
        std::iter::successors(node.parent(), |n| n.parent()).take_while(move |n| *n != function)
    }

    /// `None` if that can't be told.
    fn runs(&self) -> Option<Runs<'a>> {
        let mut exits = Vec::new();
        let f = self.function;
        let rows = f.start_position().row..f.end_position().row + 1;
        self.v.walk(&rows, |n| {
            let called = n.child_by_field_name("function");
            let ends = matches!(n.kind(), "call" | "call_expression")
                && called.is_some_and(|c| ENDS.contains(&self.v.str(c)));
            if (EXITS.contains(&n.kind()) || ends) && contains(f, n) && !contains(n, self.code) {
                exits.push(n);
            }
        });
        exits.sort_by_key(Node::start_byte);
        let mut runs = Runs {
            around: self.around(self.code)?,
            exits_before: Vec::new(),
            exits_after: Vec::new(),
        };
        for exit in exits {
            let before = exit.start_byte() < self.code.start_byte();
            if !self.matters(exit, before) {
                continue;
            }
            let mut tokens = self.around(exit)?;
            tokens.push(Token::Text(exit.kind()));
            match before {
                true => runs.exits_before.push(tokens),
                false => runs.exits_after.push(tokens),
            }
        }
        Some(runs)
    }

    /// Whether leaving at `exit` can keep the code from running.
    fn matters(&self, exit: Node<'a>, before: bool) -> bool {
        let mut looped = false;
        for n in self.above(exit) {
            let holds = contains(n, self.code);
            if is_function(n) {
                // It only leaves this function.
                return holds && (before || looped);
            }
            looped |= is_loop(n) && holds;
            let switch = n.kind().contains("switch") || n.kind() == "select_statement";
            let target = match exit.kind() {
                "break_statement" => {
                    is_loop(n) || switch && n.kind() != "switch_body" && !is_case(n)
                }
                "continue_statement" => is_loop(n),
                _ => false,
            };
            // With a label it may leave more than the nearest one.
            if target && exit.named_child_count() == 0 {
                return holds && (before || looped);
            }
        }
        before || looped
    }

    /// What is around `node` that decides whether and how often it runs.
    fn around(&self, node: Node<'a>) -> Option<Vec<Token<'a>>> {
        let mut parts = Vec::new();
        let mut child = node;
        for parent in self.above(node) {
            let mut part = vec![
                Token::Text(parent.kind()),
                Token::Text(field_of(parent, child).unwrap_or("")),
            ];
            if is_case(parent) {
                self.cases(parent, &mut part)?;
                parts.push(part);
            } else if !self.is_plain(parent) {
                // A closure runs as often as what it is given to calls it.
                let given = parent.parent().filter(|_| is_function(parent));
                let given = given.filter(|p| matches!(p.kind(), "arguments" | "argument_list"));
                if let Some(call) = given.and_then(|p| p.parent()) {
                    let callee = call.child_by_field_name("function");
                    let callee = callee.or_else(|| call.child_by_field_name("constructor"))?;
                    self.tokens(callee, None, &mut part)?;
                }
                self.tokens(parent, Some(child), &mut part)?;
                parts.push(part);
            }
            child = parent;
        }
        parts.reverse();
        Some(parts.concat())
    }

    fn is_plain(&self, node: Node<'a>) -> bool {
        match node.kind() {
            // `a?.each(f())` may not call `f`.
            "call" | "call_expression" => !leaves(node, true)
                .iter()
                .any(|l| self.v.str(*l).starts_with("?.")),
            "binary_expression" | "binary_operator" => {
                let operator = node.child_by_field_name("operator");
                operator.is_some_and(|o| !["&&", "||", "??"].contains(&self.v.str(o)))
            }
            kind => PLAIN.contains(&kind),
        }
    }

    /// The heads of `case` and of those that are tried before it.
    fn cases(&self, case: Node<'a>, out: &mut Vec<Token<'a>>) -> Option<()> {
        let all = parts(case.parent()?);
        // The default is what is left by all others.
        let default = case.kind().contains("default");
        for one in all.into_iter().filter(|n| is_case(*n)) {
            if one.start_byte() > case.start_byte() && !default {
                break;
            }
            out.push(Token::Text(if one == case { "here" } else { "other" }));
            let mut cursor = one.walk();
            let head = one.children(&mut cursor);
            for n in head.take_while(|n| n.kind() != ":") {
                self.tokens(n, None, out)?;
            }
        }
        Some(())
    }

    /// The leaves of `node` in front of `until`, without the blocks in it.
    fn tokens(
        &self,
        node: Node<'a>,
        until: Option<Node<'a>>,
        out: &mut Vec<Token<'a>>,
    ) -> Option<()> {
        // `while` comes last there.
        let until = until.filter(|_| node.kind() != "do_statement");
        let mut stack = vec![node];
        while let Some(n) = stack.pop() {
            let past = until.is_some_and(|u| n.start_byte() >= u.start_byte());
            if past || is_block(n) || is_case(n) || n.kind() == "comment" {
                continue;
            }
            if n != node && loops_over(n) {
                self.loops_over(n, out)?;
            } else if n.child_count() == 0 {
                self.leaf(n, out)?;
            } else {
                let mut cursor = n.walk();
                let children: Vec<Node> = n.children(&mut cursor).collect();
                stack.extend(children.into_iter().rev());
            }
        }
        Some(())
    }

    /// What a loop goes over: `rows = load(a)` and `for row in rows` is the
    /// same as `for row in load(b)`, for the arguments are the mover's to
    /// change.
    fn loops_over(&self, node: Node<'a>, out: &mut Vec<Token<'a>>) -> Option<()> {
        let mut made = None;
        if matches!(node.kind(), "call" | "call_expression") {
            made = Some(self.v.str(node.child_by_field_name("function")?));
        } else if node.kind() == "identifier" {
            if let Some((caller, arg)) = self.argument(node) {
                return caller.loops_over(arg?, out);
            }
            if let [one] = &self.set_by(node)[..] {
                made = one.made.filter(|_| one.before);
            }
        }
        let mut tokens = Vec::new();
        self.tokens(node, None, &mut tokens)?;
        out.push(Token::Over(made, tokens));
        Some(())
    }

    /// If `name` is a parameter of the helper: where it is called, and the
    /// argument it is given there, if that is plain to see.
    fn argument(&self, name: Node<'a>) -> Option<(&Spot<'_, 'a>, Option<Node<'a>>)> {
        let caller = self.caller?;
        let text = self.v.str(name);
        let set = bindings(self.v, self.function, text);
        let param = |n: &Node<'a>| setter(*n).is_none() && self.header_binds(name, text).is_none();
        if !set.iter().any(param) {
            return None;
        }
        let found = self.params.get(text).filter(|_| set.len() == 1);
        let arg = found.and_then(|at| match at {
            Some(at) => argument(self.v, caller.code, text, *at),
            None => called_on(caller.code),
        });
        Some((caller, arg))
    }

    /// The loop or closure around `leaf` whose head alone sets `name`.
    fn header_binds(&self, leaf: Node<'a>, name: &str) -> Option<Node<'a>> {
        let set = bindings(self.v, self.function, name);
        self.above(leaf).find(|n| {
            let mut inside = set.iter().filter(|b| contains(*n, **b)).peekable();
            (is_loop(*n) || is_function(*n))
                && inside.peek().is_some()
                && inside.all(|b| header(*n).contains(b))
        })
    }

    /// Where the variable at `leaf` is set.
    fn set_by(&self, leaf: Node<'a>) -> Vec<SetBy<'a>> {
        let set = bindings(self.v, self.function, self.v.str(leaf));
        let seen = set.into_iter().filter(|n| {
            let scope = scopes(*n).next();
            scope.is_some_and(|s| contains(s, leaf))
        });
        seen.map(|n| SetBy {
            how: binder(n).map_or_else(Vec::new, |b| untyped(self.v, b)),
            made: made_by(self.v, n),
            before: n.start_byte() < self.code.start_byte(),
            param: setter(n).is_none(),
        })
        .collect()
    }

    fn leaf(&self, leaf: Node<'a>, out: &mut Vec<Token<'a>>) -> Option<()> {
        let text = self.v.str(leaf);
        match role(leaf) {
            Some(false) if text != "self" => {}
            // The head of a loop or closure is compared as a whole.
            _ => {
                out.push(Token::Text(text));
                return Some(());
            }
        }
        if self.header_binds(leaf, text).is_some() {
            out.push(Token::Text(text));
        } else if let Some((caller, arg)) = self.argument(leaf) {
            let arg = arg?;
            // `!all` for `all = a || b` is not `!a || b`.
            let whole = arg.child_count() == 0
                || ["member_expression", "attribute", "selector_expression"].contains(&arg.kind());
            out.extend((!whole).then_some(Token::Text("(")));
            caller.tokens(arg, None, out)?;
            out.extend((!whole).then_some(Token::Text(")")));
        } else {
            out.push(Token::Name(text, self.set_by(leaf)));
        }
        Some(())
    }

    /// What the function takes from its variable `name`: properties, and
    /// `for` where it loops over it. Nothing for a mere flag.
    fn taken_from(&self, name: &str) -> HashSet<&'a str> {
        let rows = self.function.start_position().row..self.function.end_position().row + 1;
        let mut names = self.v.names(&rows);
        names.retain(|n| contains(self.function, n.node));
        let looped = names.iter().any(|n| n.text == name && loops_over(n.node));
        let all = uses(self.v, &names, name).into_iter();
        all.filter_map(|u| u.strip_prefix(name))
            .filter(|p| !p.is_empty())
            .chain(looped.then_some("for"))
            .collect()
    }

    fn has(&self, name: &str) -> bool {
        let mut found = false;
        let rows = self.function.start_position().row..self.function.end_position().row + 1;
        self.v.walk(&rows, |n| {
            found |= contains(self.function, n) && role(n).is_some() && self.v.str(n) == name;
        });
        found
    }
}

/// The leaves of what sets a variable, without its type and any blocks.
fn untyped<'a>(v: &Version<'a>, node: Node<'a>) -> Vec<&'a str> {
    let of_type = |leaf: &Node<'a>| {
        std::iter::successors(Some(*leaf), |n| n.parent())
            .take_while(|n| *n != node)
            .any(|n| matches!(n.kind(), "type_annotation" | "type"))
    };
    let all = header(node).into_iter().filter(|l| !of_type(l));
    all.map(|l| v.str(l)).collect()
}

/// Whether `node` is what a loop over elements goes over.
fn loops_over(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        let kinds = [
            "for_statement",
            "for_in_statement",
            "range_clause",
            "for_in_clause",
        ];
        kinds.contains(&p.kind()) && p.child_by_field_name("right") == Some(node)
    })
}

/// The argument that `call` gives the parameter `name`, number `at`.
fn argument<'a>(v: &Version<'a>, call: Node<'a>, name: &str, at: usize) -> Option<Node<'a>> {
    let args = parts(call.child_by_field_name("arguments")?);
    let keyword = args.iter().find(|n| {
        let key = n.child_by_field_name("name");
        n.kind() == "keyword_argument" && key.is_some_and(|k| v.str(k) == name)
    });
    if let Some(arg) = keyword {
        return arg.child_by_field_name("value");
    }
    let before = args.get(..=at)?;
    let unclear = [
        "spread_element",
        "list_splat",
        "dictionary_splat",
        "variadic_argument",
        "keyword_argument",
    ];
    let plain = !before.iter().any(|n| unclear.contains(&n.kind()));
    before.last().copied().filter(|_| plain)
}

/// Whether the moved code runs in the mover in the very cases it ran in base:
/// the branches, loops and early exits around the only call, followed by those
/// around the code in the helper, must be the ones there were. A call lifted
/// out of an `else` would take the edit to a case that nobody edited.
///
/// Conditions are compared word for word, so one written another way counts
/// as changed. Each variable in them must be set the same way or be the result
/// of the same function. What those are given is the mover's to change.
fn runs_as_before<'a>(base: &Spot<'_, 'a>, kept: &Spot<'_, 'a>, helper: &Spot<'_, 'a>) -> bool {
    let (Some(was), Some(outer), Some(inner)) = (base.runs(), kept.runs(), helper.runs()) else {
        return false;
    };
    // A `return` in the helper only ends this turn of a loop around the call.
    let returns = |exits: &[Vec<Token>]| {
        let last = |e: &Vec<Token>| e.last() == Some(&Token::Text("return_statement"));
        exits.iter().any(last)
    };
    let in_loop = kept
        .above(kept.code)
        .take_while(|n| !is_function(*n))
        .any(is_loop);
    if in_loop && (returns(&inner.exits_before) || returns(&inner.exits_after)) {
        return false;
    }
    let within = |exits: Vec<Vec<Token<'a>>>| -> Vec<Vec<Token<'a>>> {
        let all = exits.into_iter();
        all.map(|e| [outer.around.clone(), e].concat()).collect()
    };
    let around = [outer.around.clone(), inner.around].concat();
    let before = [outer.exits_before, within(inner.exits_before)].concat();
    let after = [within(inner.exits_after), outer.exits_after].concat();

    let mut same = Same {
        base,
        kept,
        helper,
        renamed: HashMap::new(),
    };
    let mut all_same = |was: &[Vec<Token<'a>>], now: &[Vec<Token<'a>>]| {
        was.len() == now.len() && was.iter().zip(now).all(|(a, b)| same.tokens(a, b))
    };
    let around = without_narrowing(&was.around, around);
    all_same(&[was.around], &[around])
        && all_same(&was.exits_before, &before)
        && all_same(&was.exits_after, &after)
}

/// `now` without each `> 0` that it adds to the condition of an `if` around
/// the code which was a plain variable or property: what is above zero is also
/// true, so the code runs in no new case.
fn without_narrowing<'a>(was: &[Token<'a>], now: Vec<Token<'a>>) -> Vec<Token<'a>> {
    let is =
        |t: Option<&Token>, text: &[&str]| matches!(t, Some(Token::Text(t)) if text.contains(t));
    let mut out: Vec<Token> = Vec::new();
    let mut rest = now.into_iter().peekable();
    while let Some(token) = rest.next() {
        let at = out.len();
        let ends = is(was.get(at), &[")", ":"]) && is(Some(&token), &[">"]);
        let plain = || {
            let head = out.iter().rposition(|t| is(Some(t), &["if"]))?;
            let (before, condition) = (out.get(..head)?, out.get(head + 1..)?);
            let word = |t: &Token| match t {
                Token::Text(t) => {
                    let mut chars = t.chars();
                    chars.all(|c| c.is_alphanumeric() || "_.(".contains(c))
                }
                Token::Name(..) => true,
                Token::Over(..) => false,
            };
            let operator = ["not", "and", "or", "in", "is", "await", "typeof", "void"];
            let simple = condition.iter().all(|t| word(t) && !is(Some(t), &operator));
            (simple && is(before.last(), &["consequence"])).then_some(())
        };
        if ends && is(rest.peek(), &["0"]) && plain().is_some() {
            rest.next();
        } else {
            out.push(token);
        }
    }
    out
}

/// Compares conditions of base with those of the mover.
struct Same<'s, 'a> {
    base: &'s Spot<'s, 'a>,
    kept: &'s Spot<'s, 'a>,
    helper: &'s Spot<'s, 'a>,
    /// Variables of base by their new names.
    renamed: HashMap<&'a str, &'a str>,
}

impl<'a> Same<'_, 'a> {
    fn tokens(&mut self, was: &[Token<'a>], now: &[Token<'a>]) -> bool {
        was.len() == now.len() && was.iter().zip(now).all(|(a, b)| self.token(a, b))
    }

    fn token(&mut self, was: &Token<'a>, now: &Token<'a>) -> bool {
        match (was, now) {
            (Token::Over(f, a), Token::Over(g, b)) => f.is_some() && f == g || self.tokens(a, b),
            (Token::Name(a, set_a), Token::Name(b, set_b)) => {
                let result = matches!((&set_a[..], &set_b[..]), ([x], [y])
                    if x.made.is_some() && x.made == y.made && x.before == y.before);
                a == b && (set_a == set_b || result) || self.same_thing((a, set_a), (b, set_b))
            }
            _ => was == now,
        }
    }

    /// Whether both are the thing the code works on, which the mover gets in
    /// another way (`if not user: return` before `user.id`): a local set once
    /// from which the same is taken. Under a new name, the old one must be gone
    /// and the new one not have been there. A flag may now mean anything.
    fn same_thing(
        &mut self,
        (a, set_a): (&'a str, &[SetBy<'a>]),
        (b, set_b): (&'a str, &[SetBy<'a>]),
    ) -> bool {
        let local = |set: &[SetBy]| matches!(set, [x] if x.before && !x.param);
        let taken = self.base.taken_from(a);
        local(set_a)
            && local(set_b)
            && *self.renamed.entry(a).or_insert(b) == b
            && (a == b || !self.kept.has(a) && !self.helper.has(a) && !self.base.has(b))
            && !taken.is_empty()
            && taken == self.helper.taken_from(b)
    }
}

/// The nodes of `function` that belong to no function inside it.
fn own_nodes<'a>(v: &Version<'a>, function: Node<'a>) -> Vec<Node<'a>> {
    let mut found = Vec::new();
    let rows = function.start_position().row..function.end_position().row + 1;
    v.walk(&rows, |n| {
        let mut around = std::iter::successors(n.parent(), |n| n.parent());
        if contains(function, n) && around.find(|n| is_function(*n)) == Some(function) {
            found.push(n);
        }
    });
    found
}

/// Whether `function` has the keyword or sign `kind` in its head.
fn is_marked(function: Node, kind: &str) -> bool {
    let mut cursor = function.walk();
    let found = function.children(&mut cursor).any(|c| c.kind() == kind);
    found
}

/// Whether all that `helper` does is done, each time, when `call` is over.
/// Not so for a decorated one, which may be cached or put off, for a generator
/// that isn't handed on, or for an async one that isn't awaited. What Go
/// defers to the end of the helper ran at the end of the old function.
fn runs_at_the_call<'a>(
    mover: &Version<'a>,
    helper: Node<'a>,
    call: Node<'a>,
    function: Node<'a>,
    kept: Node<'a>,
) -> bool {
    let awaited = || {
        let mut around = std::iter::successors(call.parent(), |n| n.parent());
        let holder = around.find(|n| n.kind() != "parenthesized_expression");
        holder.is_some_and(|n| ["await", "await_expression"].contains(&n.kind()))
    };
    if is_decorated(helper)
        || is_marked(helper, "async")
            && !(is_marked(function, "async") && is_marked(kept, "async") && awaited())
        || is_marked(helper, "*") && !is_returned(call)
    {
        return false;
    }
    own_nodes(mover, helper).iter().all(|n| match n.kind() {
        "yield" | "yield_expression" => is_returned(call),
        "defer_statement" | "using" => false,
        _ => true,
    })
}

/// Whether each statement that the rows `old` of base are part of moved whole:
/// it is within `run`, the unbroken moved code. An `if` that left a branch or
/// its `return` behind has a condition of its own there, which misses the edit.
fn whole_statement_moved<'a>(
    base: &Version<'a>,
    old: &Range<usize>,
    run: &Range<usize>,
    function: Node<'a>,
) -> bool {
    let mut whole = true;
    base.walk(old, |leaf| {
        if leaf.child_count() > 0 || !old.contains(&leaf.start_position().row) {
            return;
        }
        whole &= std::iter::successors(Some(leaf), |n| n.parent())
            .take_while(|n| *n != function && !is_block(*n) && n.kind() != "statement_list")
            .all(|n| run.start <= n.start_position().row && n.end_position().row < run.end);
    });
    whole
}

/// Whether the code in the rows `at` of `helper` may decide if a `return` of
/// it is reached: any but one that always is, or that is over by then.
fn may_leave_early<'a>(mover: &Version<'a>, helper: Node<'a>, at: &Range<usize>) -> bool {
    let plain = ["block", "statement_block", "statement_list"];
    own_nodes(mover, helper).into_iter().any(|n| {
        if n.kind() != "return_statement" {
            return false;
        }
        let around =
            || std::iter::successors(n.parent(), |n| n.parent()).take_while(|n| *n != helper);
        let again = || {
            around().any(|n| {
                is_loop(n) && n.start_position().row < at.end && n.end_position().row >= at.start
            })
        };
        let over = n.end_position().row < at.start && !again();
        !over && !around().all(|n| plain.contains(&n.kind()))
    })
}

/// Whether the moved code still runs behind what it came after and ahead of
/// what it came before. `base`: the old function and the rows of the code in
/// it; `kept`: the same function now and its call of the helper; `helper`: that
/// with the rows of the code.
///
/// Statements are known by their first lines, by the functions they call and by
/// what they set, so that `done = post(order)` is found for `post(order)`.
fn in_order<'a>(
    (base, function, run): (&Version<'a>, Node<'a>, &Range<usize>),
    (mover, kept, call): (&Version<'a>, Node<'a>, Node<'a>),
    (helper, at): (Node<'a>, &Range<usize>),
) -> bool {
    let (Some(run), Some(at)) = (base.bytes(run), mover.bytes(at)) else {
        return false;
    };
    let (mut was, mut now) = <([Marks; 2], [Marks; 2])>::default();
    add_marks(base, function, &run, &mut was);
    add_marks(mover, kept, &call.byte_range(), &mut now);
    add_marks(mover, helper, &at, &mut now);
    // More of it on one side than there was, and less on the other.
    let crossed = |to: usize, from: usize| {
        now.get(to).into_iter().flatten().any(|(text, n)| {
            *n > marked(&was, to, text) && marked(&now, from, text) < marked(&was, from, text)
        })
    };
    !crossed(0, 1) && !crossed(1, 0)
}

/// What [`in_order`] knows statements by, counted.
type Marks<'a> = HashMap<&'a str, usize>;

fn marked(marks: &[Marks; 2], side: usize, text: &str) -> usize {
    let side = marks.get(side);
    side.and_then(|m| m.get(text)).copied().unwrap_or(0)
}

/// Adds what `f` has in front of the bytes `code` and behind them.
fn add_marks<'a>(
    v: &Version<'a>,
    f: Node<'a>,
    code: &Range<usize>,
    [before, after]: &mut [Marks<'a>; 2],
) {
    let mut mark = |text: &'a str, bytes: Range<usize>| {
        if bytes.end <= code.start {
            *before.entry(text).or_insert(0) += 1;
        } else if bytes.start >= code.end {
            *after.entry(text).or_insert(0) += 1;
        }
    };
    let Some(rows) = body_rows(f) else { return };
    v.walk(&rows, |n| {
        if !contains(f, n) {
            return;
        }
        if let Some(called) = n
            .child_by_field_name("function")
            .filter(|_| matches!(n.kind(), "call" | "call_expression"))
        {
            // `post` for `self.post(order)`.
            let name = leaves(called, true).last().map_or("", |l| v.str(*l));
            mark(name, n.byte_range());
        } else if is_statement(n) || n.kind().contains("assignment") {
            if let Some(set) = n.child_by_field_name("left") {
                mark(v.str(set), n.byte_range());
            }
            let first = v.str(n).lines().next().and_then(super::code_line);
            if let Some(line) = first {
                mark(line, n.byte_range());
            }
        }
    });
}

/// The statement that is the call `call` and nothing else, on lines of its
/// own: `call`, `return call` or `held = call`, awaited or not.
fn call_statement<'a>(v: &Version<'a>, call: Node<'a>) -> Option<Node<'a>> {
    let mut value = call;
    let holder = loop {
        let parent = value.parent()?;
        match parent.kind() {
            "await" | "await_expression" | "parenthesized_expression" => value = parent,
            "expression_list" if parent.named_child_count() == 1 => value = parent,
            _ => break parent,
        }
    };
    let named = result_name(v, call).is_some();
    let statement = if is_statement(holder) {
        let plain = holder.kind() == "expression_statement" || is_returned(call);
        (plain || named).then_some(holder)?
    } else {
        // `total = call`, `const total = call`.
        let around = holder.parent().filter(|_| named)?;
        (is_statement(around) && around.named_child_count() == 1).then_some(around)?
    };
    let block = statement.parent()?;
    if !(is_block(block) || is_case(block) || block.kind() == "statement_list") {
        return None;
    }
    let rows = statement.start_position().row..statement.end_position().row + 1;
    let mut alone = true;
    v.walk(&rows, |n| {
        alone &= n.child_count() > 0
            || contains(statement, n)
            || n.kind() == "comment"
            || super::code_line(v.str(n)).is_none();
    });
    alone.then_some(statement)
}

/// Whether the lines `now` are all in `was`, in that order.
fn within(now: &[&str], was: &[&str]) -> bool {
    let mut was = was.iter();
    now.iter().all(|l| was.any(|w| w == l))
}

/// The code lines in `rows` of `function`, with an empty one for each head of a
/// statement, a case or a closure around `code`.
fn lines_above<'a>(
    v: &Version<'a>,
    function: Node<'a>,
    code: Node<'a>,
    rows: Range<usize>,
) -> Vec<&'a str> {
    let heads: HashSet<usize> = std::iter::successors(code.parent(), |n| n.parent())
        .take_while(|n| *n != function)
        .filter(|n| is_statement(*n) || is_function(*n) || is_case(*n))
        .map(|n| n.start_position().row)
        .collect();
    let lines = v.full.iter().filter(|(row, _)| rows.contains(row));
    lines
        .filter_map(|(row, l)| match heads.contains(row) {
            true => Some(""),
            false => super::code_line(l),
        })
        .collect()
}

/// The row of the `return` at the very end of `function`, on a line of its
/// own, if it gives back nothing, a plain variable or a literal: that reads
/// nothing which the code before it could have changed unseen.
fn plain_return(v: &Version, function: Node) -> Option<usize> {
    let body = function.child_by_field_name("body")?;
    let mut last = parts(body).pop()?;
    if last.kind() == "statement_list" {
        last = parts(last).pop()?;
    }
    let row = last.start_position().row;
    let alone = v.lines.get(row)?.trim().trim_end_matches(';') == v.str(last).trim_end_matches(';');
    if last.kind() != "return_statement" || !alone {
        return None;
    }
    let mut value = last.named_child(0);
    if let Some(list) = value.filter(|n| n.kind() == "expression_list") {
        value = list
            .named_child(0)
            .filter(|_| list.named_child_count() == 1);
        value?;
    }
    let plain = value.map_or(true, |n| {
        let reads = |l: &Node| l.kind().ends_with("identifier") || l.kind() == "this";
        n.child_count() == 0 || n.kind().contains("string") && !leaves(n, true).iter().any(reads)
    });
    (plain && last.named_child_count() <= 1).then_some(row)
}

/// The name of `function`, unless it is computed or in quotes.
fn plain_name<'a>(v: &Version<'a>, function: Node<'a>) -> Option<&'a str> {
    let name = function.child_by_field_name("name")?;
    (name.child_count() == 0).then(|| v.name(function))?
}

/// Whether the leaf `node` is the name in the head of a class.
fn names_class(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        let class = [
            "class_definition",
            "class_declaration",
            "abstract_class_declaration",
            "class",
        ];
        class.contains(&p.kind()) && p.child_by_field_name("name") == Some(node)
    })
}

/// The names of all functions in the file, counted, with those that a
/// function without a name of its own is given: `f` for `const f = () => 1`.
fn function_names<'a>(v: &Version<'a>) -> HashMap<&'a str, usize> {
    let mut found = HashMap::new();
    v.walk(&(0..v.lines.len()), |n| {
        let name = match n.kind() {
            "arrow_function"
            | "function_expression"
            | "generator_function"
            | "lambda"
            | "func_literal" => {
                // Go has a list on both sides of `f := func() {}`.
                let holder = n.parent().and_then(|p| match p.kind() {
                    "expression_list" => p.parent(),
                    _ => Some(p),
                });
                holder.and_then(|p| {
                    ["name", "key", "property", "left"]
                        .iter()
                        .find_map(|f| p.child_by_field_name(f))
                        .map(|n| v.str(n))
                })
            }
            _ if is_named_function(n) => v.name(n),
            _ => None,
        };
        if let Some(name) = name {
            *found.entry(name).or_insert(0) += 1;
        }
    });
    found
}

/// Whether the value of `call` is what its function returns.
fn is_returned(call: Node) -> bool {
    let mut at = call.parent();
    while let Some(node) = at {
        match node.kind() {
            "await_expression" | "await" | "parenthesized_expression" => {}
            // Go: `return f()`, not `return f(), nil`.
            "expression_list" if node.named_child_count() == 1 => {}
            kind => return kind == "return_statement",
        }
        at = node.parent();
    }
    false
}

/// The class whose body `method` stands in, decorated or not.
fn class_of(method: Node) -> Option<Node> {
    let mut body = method.parent()?;
    if body.kind() == "decorated_definition" {
        body = body.parent()?;
    }
    let class = body.parent()?;
    let is_class = match body.kind() {
        "class_body" => true,
        "block" => class.kind() == "class_definition",
        _ => false,
    };
    is_class.then_some(class)
}

/// The nearest class around `node`, however deep in it.
fn enclosing_class(node: Node) -> Option<Node> {
    std::iter::successors(node.parent(), |n| n.parent()).find_map(|n| match n.kind() {
        "class_definition" => Some(n),
        "class_body" => n.parent(),
        _ => None,
    })
}

/// Whether the names in the edit, the rows `new` of `other`, that only mean
/// something in their class mean the same in the helper. Python reads `__key`
/// as `_Board__key` in the class `Board` and as itself outside of it, in
/// attributes and keyword arguments too; TypeScript refuses `#key` and what is
/// `private` or `protected` outside the class. The class must be one and the
/// same, under the same name in every version.
fn private_names_hold<'a>(
    [base, mover, other]: [&Version<'a>; 3],
    [function, kept, helper, edited]: [Node<'a>; 4],
    new: &Range<usize>,
) -> bool {
    let mut declared: Option<HashSet<&str>> = None;
    let mut private = Vec::new();
    other.walk(new, |n| {
        if n.child_count() > 0 || !new.contains(&n.start_position().row) {
            return;
        }
        let text = other.str(n);
        let is_private = match n.kind() {
            "private_property_identifier" => true,
            // Only Python has it for an attribute; `__x` is a plain name in
            // TypeScript and Go.
            "identifier" if edited.kind() == "function_definition" => {
                text.starts_with("__") && !text.ends_with("__")
            }
            "property_identifier" | "shorthand_property_identifier_pattern" => declared
                .get_or_insert_with(|| private_members(other))
                .contains(text),
            _ => false,
        };
        if is_private {
            private.push(n);
        }
    });
    if private.is_empty() {
        return true;
    }
    let class = enclosing_class(edited);
    let name = |v: &Version<'a>, class: Option<Node<'a>>| class.map(|c| v.name(c));
    let named = name(other, class);
    enclosing_class(kept) == enclosing_class(helper)
        && name(base, enclosing_class(function)) == named
        && name(mover, enclosing_class(kept)) == named
        && private.iter().all(|n| enclosing_class(*n) == class)
}

/// The names of all members that TypeScript code declares `private` or
/// `protected`, in any class of the file: a subclass can use a base's.
fn private_members<'a>(v: &Version<'a>) -> HashSet<&'a str> {
    let mut found = HashSet::new();
    v.walk(&(0..v.lines.len()), |n| {
        if n.kind() != "accessibility_modifier" || v.str(n) == "public" {
            return;
        }
        // A constructor's parameter has a pattern for a name.
        let name = n.parent().and_then(|member| {
            let field = |f| member.child_by_field_name(f);
            field("name").or_else(|| field("pattern"))
        });
        found.extend(name.map(|n| v.str(n)));
    });
    found
}

fn is_decorated(function: Node) -> bool {
    let decorator = |n: Option<Node>| n.is_some_and(|n| n.kind() == "decorator");
    let mut before = function.prev_named_sibling();
    while let Some(comment) = before.filter(|n| n.kind() == "comment") {
        before = comment.prev_named_sibling();
    }
    function
        .parent()
        .is_some_and(|p| p.kind() == "decorated_definition")
        || decorator(before)
        || decorator(function.named_child(0))
}

fn is_static(method: Node) -> bool {
    let mut cursor = method.walk();
    let found = method.children(&mut cursor).any(|c| c.kind() == "static");
    found
}

/// The function whose `self` or `this` the code at `node` sees.
fn object_function(node: Node) -> Option<Node> {
    std::iter::successors(node.parent(), |n| n.parent()).find(|n| {
        let own = ["function_expression", "generator_function", "class_body"];
        is_named_function(*n) || own.contains(&n.kind())
    })
}

/// The named parts of a list, comments aside.
fn parts(list: Node) -> Vec<Node> {
    let mut cursor = list.walk();
    let all = list.named_children(&mut cursor);
    all.filter(|n| n.kind() != "comment").collect()
}

/// The receiver of a Go method: its name and its type, with the `*` of a
/// pointer: a method on a value has a copy of its own.
fn go_receiver<'a>(v: &Version<'a>, method: Node<'a>) -> Option<(&'a str, &'a str)> {
    let list = method.child_by_field_name("receiver")?;
    let [one] = parts(list)[..] else {
        return None;
    };
    let name = one.child_by_field_name("name")?;
    let of = one.child_by_field_name("type")?;
    Some((v.str(name), v.str(of)))
}

/// What a member call is made on; `None` for a call by plain name.
fn called_on(call: Node) -> Option<Node> {
    let called = call.child_by_field_name("function")?;
    let on = ["object", "operand"];
    on.iter().find_map(|f| called.child_by_field_name(f))
}

/// Whether `call` in `caller` surely calls `helper`, and not another function
/// of that name: a method of the same class or type on the caller's own
/// object, anything else by its plain name.
fn reaches<'a>(v: &Version<'a>, call: Node<'a>, caller: Node<'a>, helper: Node<'a>) -> bool {
    let on = called_on(call);
    if helper.kind() == "method_declaration" {
        let (Some(on), Some(mine), Some(its)) =
            (on, go_receiver(v, caller), go_receiver(v, helper))
        else {
            return false;
        };
        return on.kind() == "identifier"
            && v.str(on) == mine.0
            && mine.1 == its.1
            && bindings(v, caller, mine.0).len() == 1;
    }
    let method = helper.kind() == "method_definition" || class_of(helper).is_some();
    if !method {
        let plain = call
            .child_by_field_name("function")
            .is_some_and(|f| f.kind() == "identifier");
        let name = v.name(helper).unwrap_or("");
        let names = v.names(&(0..v.lines.len()));
        return plain && names.iter().filter(|n| n.binds && n.text == name).count() == 1;
    }
    let same_class = class_of(helper).is_some_and(|c| class_of(caller) == Some(c));
    let own = on.is_some_and(|on| match on.kind() {
        "this" => is_static(caller) == is_static(helper),
        "identifier" => {
            v.str(on) == "self"
                && !is_decorated(helper)
                && first_is_self(v, caller)
                && first_is_self(v, helper)
        }
        _ => false,
    });
    same_class && own && object_function(call) == Some(caller)
}

/// Whether the Python method `f` has the parameter `self` first and never
/// binds the name again.
fn first_is_self<'a>(v: &Version<'a>, f: Node<'a>) -> bool {
    let first = f
        .child_by_field_name("parameters")
        .and_then(|p| parts(p).first().copied());
    first.is_some_and(|p| v.str(p) == "self") && bindings(v, f, "self").len() == 1
}

/// Whether each `self` or `this` in `rows` is the object of the method `f`.
fn object_holds<'a>(v: &Version<'a>, rows: &Range<usize>, f: Node<'a>) -> bool {
    let mut holds = true;
    v.walk(rows, |n| {
        if n.child_count() > 0 || !rows.contains(&n.start_position().row) {
            return;
        }
        holds &= match n.kind() {
            "this" => object_function(n) == Some(f),
            "super" => false,
            "identifier" => match v.str(n) {
                "self" => object_function(n) == Some(f) && first_is_self(v, f),
                "cls" | "arguments" | "super" => false,
                _ => true,
            },
            _ => true,
        };
    });
    holds
}

/// Where `function` binds `name`, in order.
fn bindings<'a>(v: &Version<'a>, function: Node<'a>, name: &str) -> Vec<Node<'a>> {
    let rows = function.start_position().row..function.end_position().row + 1;
    let own = function.child_by_field_name("name");
    let mut found: Vec<Node> = v
        .names(&rows)
        .into_iter()
        .filter(|n| n.binds && n.text == name && Some(n.node) != own)
        .map(|n| n.node)
        .filter(|n| function.byte_range().contains(&n.start_byte()))
        .collect();
    found.sort_by_key(Node::start_byte);
    found
}

/// The parameters of `helper` by name, with the place of the argument each
/// takes: `None` for a Go receiver. Empty where that isn't plain to see.
fn params<'a>(v: &Version<'a>, helper: Node<'a>) -> HashMap<&'a str, Option<usize>> {
    let mut found = HashMap::new();
    let Some(list) = helper.child_by_field_name("parameters") else {
        return found;
    };
    // A decorator may call the helper with arguments of its own.
    if is_decorated(helper) {
        return found;
    }
    let mut at = 0;
    // `self` is no argument: `reaches` has seen the calls are `self.f()`.
    let skip = usize::from(helper.kind() == "function_definition" && class_of(helper).is_some());
    for param in parts(list).into_iter().skip(skip) {
        let names: Vec<Node> = match param.kind() {
            "identifier" => vec![param],
            "required_parameter" | "optional_parameter" => {
                param.child_by_field_name("pattern").into_iter().collect()
            }
            "typed_parameter" => param.named_child(0).into_iter().collect(),
            "default_parameter" | "typed_default_parameter" => {
                param.child_by_field_name("name").into_iter().collect()
            }
            "parameter_declaration" => {
                let mut cursor = param.walk();
                param.children_by_field_name("name", &mut cursor).collect()
            }
            _ => Vec::new(),
        };
        // A pattern, a rest parameter, `*` or `this`: what follows it can't
        // be counted off.
        if names.is_empty() || names.iter().any(|n| n.kind() != "identifier") {
            break;
        }
        // TypeScript: given `undefined`, it has its default instead.
        let default = param.kind().ends_with("_parameter")
            && !param.kind().contains("default")
            && param.child_by_field_name("value").is_some();
        for name in names {
            if !default {
                found.insert(v.str(name), Some(at));
            }
            at += 1;
        }
    }
    if let Some((name, _)) = go_receiver(v, helper) {
        found.insert(name, None);
    }
    found
}

/// The parameters and the receiver of a Go function by name, each with
/// whether it may be a copy of what the caller has. Only a type that plainly
/// refers to something shared is none; a named type can be anything.
fn go_held<'a>(v: &Version<'a>, function: Node<'a>) -> Vec<(&'a str, bool)> {
    let lists = ["receiver", "parameters"].map(|f| function.child_by_field_name(f));
    let mut held = Vec::new();
    for param in lists.into_iter().flatten().flat_map(parts) {
        let copied = match param.kind() {
            "parameter_declaration" => !param.child_by_field_name("type").is_some_and(|t| {
                let shared = ["pointer_type", "slice_type", "map_type", "channel_type"];
                shared.contains(&t.kind())
            }),
            // A slice.
            "variadic_parameter_declaration" => false,
            // Other languages.
            _ => continue,
        };
        let mut cursor = param.walk();
        let names = param.children_by_field_name("name", &mut cursor);
        held.extend(names.map(|n| (v.str(n), copied)).filter(|n| n.0 != "_"));
    }
    held
}

/// How Go code uses a variable.
struct GoUse {
    /// It takes a field, an element, a method or a slice of it.
    selected: bool,
    /// It gives away a way to change the variable itself: its address, or a
    /// slice of what may be an array.
    exposed: bool,
}

fn go_use(name: Node, copied: bool) -> GoUse {
    let (mut top, mut selected, mut sliced) = (name, false, false);
    while let Some(parent) = top.parent() {
        match parent.kind() {
            "parenthesized_expression" => {}
            kind @ ("selector_expression" | "index_expression" | "slice_expression")
                if parent.child_by_field_name("operand") == Some(top) =>
            {
                selected = true;
                sliced |= kind == "slice_expression";
            }
            _ => break,
        }
        top = parent;
    }
    let address = top.parent().is_some_and(|p| {
        p.kind() == "unary_expression" && p.child(0).is_some_and(|op| op.kind() == "&")
    });
    GoUse {
        selected,
        exposed: address && (!selected || copied) || sliced && copied,
    }
}

/// Every call of `helper` in the file; `None` if it is also used without
/// being called, for then something else picks the arguments.
fn every_call<'a>(v: &Version<'a>, helper: Node<'a>, name: &str) -> Option<Vec<Node<'a>>> {
    let calls = calls_of(v, v.root, name);
    let mut uses = 0;
    v.walk(&(0..v.lines.len()), |n| {
        let own = helper.child_by_field_name("name") == Some(n);
        uses += usize::from(n.child_count() == 0 && !own && v.str(n) == name);
    });
    (uses == calls.len()).then_some(calls)
}

fn is_go(v: &Version) -> bool {
    v.root.kind() == "source_file"
}

/// How a function declares a parameter.
struct Declared<'a> {
    /// The kind of an optional or variadic parameter, else empty.
    mark: &'static str,
    of: Option<Node<'a>>,
}

/// How `function` declares `name`. `None` unless that is a plain parameter (or
/// a Go receiver) that nothing in the function sets or hides.
fn declared<'a>(v: &Version<'a>, function: Node<'a>, name: &str) -> Option<Declared<'a>> {
    let [one] = bindings(v, function, name)[..] else {
        return None;
    };
    let param = binder(one)?;
    let list = param.parent()?;
    let own = ["receiver", "parameters"]
        .iter()
        .any(|f| function.child_by_field_name(f) == Some(list));
    // Not one name of several in a pattern.
    if !own || param != one && one.parent() != Some(param) {
        return None;
    }
    let mark = match param.kind() {
        kind @ ("optional_parameter"
        | "variadic_parameter_declaration"
        | "list_splat_pattern"
        | "dictionary_splat_pattern") => kind,
        _ => "",
    };
    let of = param.child_by_field_name("type");
    Some(Declared { mark, of })
}

/// Whether a TypeScript condition around the call may have told more of the
/// parameter than its type does: `order?: Order` below `if (order)`.
fn may_be_narrowed(v: &Version, param: &Declared) -> bool {
    let Some(of) = param.of.filter(|t| t.kind() == "type_annotation") else {
        return false;
    };
    let kind = of.named_child(0).map_or("", |t| t.kind());
    param.mark == "optional_parameter"
        || kind == "union_type"
        || kind == "parenthesized_type"
        || v.str(of).trim_start_matches(':').trim() == "unknown"
}

/// The leaves of the edited lines `at`, and of the rest of the statements they
/// are part of: `== nil` may stand on a line of its own.
fn edited_leaves<'a>(v: &Version<'a>, at: &Range<usize>) -> Vec<Node<'a>> {
    let mut found = Vec::new();
    v.walk(at, |n| {
        if n.child_count() == 0 && at.contains(&n.start_position().row) {
            found.push(n);
        }
    });
    let statements: HashSet<Node> = found
        .iter()
        .filter_map(|n| std::iter::successors(Some(*n), |n| n.parent()).find(|n| is_statement(*n)))
        .collect();
    found.extend(statements.into_iter().flat_map(header));
    found.sort_by_key(|n| (n.start_byte(), n.id()));
    found.dedup();
    found
}

/// Where `leaves` hand on `name` as an argument of its own: what is called and
/// the argument's place. `None` if they use it in any other way.
fn plain_arguments<'a>(
    v: &Version<'a>,
    leaves: &[Node<'a>],
    name: &str,
) -> Option<Vec<(&'a str, usize)>> {
    leaves
        .iter()
        .filter(|n| role(**n).is_some() && v.str(**n) == name)
        .map(|n| {
            let list = n.parent()?;
            let call = list.parent()?;
            if call.child_by_field_name("arguments") != Some(list) {
                return None;
            }
            let at = parts(list).iter().position(|p| p == n)?;
            Some((v.str(call.child_by_field_name("function")?), at))
        })
        .collect()
}

/// Whether `call` passes the plain variable `name` for the parameter `name`,
/// which takes the argument number `at` (or is a Go receiver). `asserted`:
/// TypeScript's `name!`, the same value, will do too.
fn passes<'a>(
    v: &Version<'a>,
    call: Node<'a>,
    name: &str,
    at: Option<usize>,
    asserted: bool,
) -> bool {
    let is_name = |n: Node| {
        let inner = n.named_child(0);
        let inner = inner.filter(|_| asserted && n.kind() == "non_null_expression");
        let n = inner.unwrap_or(n);
        n.kind() == "identifier" && v.str(n) == name
    };
    let Some(at) = at else {
        return called_on(call).is_some_and(is_name);
    };
    let Some(args) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = parts(args);
    let keyword = |n: &&Node| {
        let key = n.child_by_field_name("name");
        n.kind() == "keyword_argument" && key.is_some_and(|k| v.str(k) == name)
    };
    if let Some(arg) = args.iter().find(keyword) {
        return arg.child_by_field_name("value").is_some_and(is_name);
    }
    let Some(before) = args.get(..=at) else {
        return false;
    };
    let spread = |n: &Node| {
        ["spread_element", "list_splat", "dictionary_splat"].contains(&n.kind())
            || n.kind() == "keyword_argument"
    };
    !before.iter().any(spread) && before.last().is_some_and(|n| is_name(*n))
}

/// Whether `node` is a block of statements, which has a header before it.
fn is_block(node: Node) -> bool {
    matches!(node.kind(), "block" | "statement_block" | "class_body")
}

/// The statement or the parameter that binds the name `node`.
fn binder(node: Node) -> Option<Node> {
    std::iter::successors(Some(node), |n| n.parent()).find(|n| {
        let list = n.parent().is_some_and(|p| {
            let kind = p.kind();
            kind.ends_with("parameters") || kind == "parameter_list" || kind == "arrow_function"
        });
        list || is_statement(*n)
    })
}

fn is_statement(node: Node) -> bool {
    let kind = node.kind();
    (kind.ends_with("_statement") || kind.ends_with("_declaration"))
        && kind != "parameter_declaration"
        && kind != "variadic_parameter_declaration"
}

/// The whole statement that sets the name `node`. `None` for a parameter of a
/// named function: anyone's guess what that is given.
fn setter(node: Node) -> Option<Node> {
    std::iter::successors(Some(node), |n| n.parent())
        .find(|n| is_statement(*n) || is_named_function(*n))
        .filter(|n| !is_named_function(*n))
}

/// How many loops and functions inside `function` are around `node`, each of
/// which may run it any number of times.
fn repeats(node: Node, function: Node) -> usize {
    std::iter::successors(node.parent(), |n| n.parent())
        .take_while(|n| *n != function)
        .filter(|n| {
            let kind = n.kind();
            let loops = [
                "for_statement",
                "for_in_statement",
                "while_statement",
                "do_statement",
            ];
            let functions = [
                "arrow_function",
                "function_expression",
                "generator_function",
            ];
            loops.contains(&kind)
                || functions.contains(&kind)
                || ["func_literal", "lambda"].contains(&kind)
                || is_named_function(*n)
        })
        .count()
}

/// Whether `node` is the variable of a Python or TypeScript loop over a plain
/// name or a property of one.
fn over_shared(node: Node) -> bool {
    let Some(set) = setter(node) else {
        return false;
    };
    let (Some(left), Some(mut from)) = (
        set.child_by_field_name("left"),
        set.child_by_field_name("right"),
    ) else {
        return false;
    };
    if !matches!(set.kind(), "for_statement" | "for_in_statement")
        || !left.byte_range().contains(&node.start_byte())
    {
        return false;
    }
    while matches!(from.kind(), "member_expression" | "attribute") {
        let Some(object) = from.child_by_field_name("object") else {
            return false;
        };
        from = object;
    }
    matches!(from.kind(), "identifier" | "this")
}

/// Whether a name is only ever a loop's own variable, over something that is
/// not made for the loop: two loops then see the same elements. Not in Go,
/// where the variable is a copy.
fn shared_elements(f: &[Node], h: &[Node]) -> bool {
    !f.is_empty() && !h.is_empty() && f.iter().chain(h).all(|n| over_shared(*n))
}

/// The leaves of `node` outside the blocks in it.
fn header<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    leaves(node, false)
}

/// The leaves of `node`, those in its blocks only if `whole`.
fn leaves<'a>(node: Node<'a>, whole: bool) -> Vec<Node<'a>> {
    let (mut leaves, mut stack) = (Vec::new(), vec![node]);
    while let Some(n) = stack.pop() {
        if is_block(n) && !whole {
            continue;
        }
        if n.child_count() == 0 {
            leaves.push(n);
        }
        let mut cursor = n.walk();
        stack.extend(n.children(&mut cursor));
    }
    leaves.sort_by_key(Node::start_byte);
    leaves
}

/// The function whose result alone the statement around `node` gives the
/// name: `load` for `x = load(y)`.
fn made_by<'a>(v: &Version<'a>, node: Node<'a>) -> Option<&'a str> {
    let set = node.parent()?;
    let mut value = match set.kind() {
        "assignment" => set.child_by_field_name("right")?,
        "variable_declarator" => set.child_by_field_name("value")?,
        _ => return None,
    };
    while matches!(value.kind(), "await" | "await_expression") {
        value = value.named_child(0)?;
    }
    let call = matches!(value.kind(), "call" | "call_expression");
    call.then(|| value.child_by_field_name("function").map(|f| v.str(f)))?
}

/// The names `names` reads as `name`, each with the properties taken from it:
/// `user.id` for `send(user.id)`.
fn uses<'a>(v: &Version<'a>, names: &[Name<'a>], name: &str) -> Vec<&'a str> {
    let read = names.iter().filter(|n| !n.binds && n.text == name);
    let mut out: Vec<&str> = read
        .map(|n| {
            let mut at = n.node;
            while let Some(p) = at.parent() {
                let member = ["member_expression", "attribute", "selector_expression"];
                let object = ["object", "operand"]
                    .iter()
                    .any(|f| p.child_by_field_name(f) == Some(at));
                if !member.contains(&p.kind()) || !object {
                    break;
                }
                at = p;
            }
            v.str(at)
        })
        .collect();
    out.sort_unstable();
    out
}

/// One version's side of a moved edit.
struct Place<'v, 'a> {
    v: &'v Version<'a>,
    /// The function the code is in.
    function: Node<'a>,
    /// The rows of the unbroken moved code, and in it of the edited lines.
    run: Range<usize>,
    at: &'v Range<usize>,
    /// All names of the file.
    names: Vec<Name<'a>>,
}

impl<'v, 'a> Place<'v, 'a> {
    fn new(
        v: &'v Version<'a>,
        function: Node<'a>,
        run: Range<usize>,
        at: &'v Range<usize>,
    ) -> Self {
        let names = v.names(&(0..v.lines.len()));
        Place {
            v,
            function,
            run,
            at,
            names,
        }
    }

    fn bindings(&self, name: &str) -> Vec<Node<'a>> {
        bindings(self.v, self.function, name)
    }

    fn in_run(&self, node: &Node) -> bool {
        self.run.contains(&node.start_position().row)
    }

    /// Whether the Go code around `node` gives one of `names` a value that
    /// `node` is part of: `add` in `add := opts.add`, or a closure's name.
    fn sets_one_of(&self, node: Node<'a>, names: &[Name<'a>]) -> bool {
        std::iter::successors(node.parent(), |n| n.parent())
            .filter(|n| {
                let sets = ["short_var_declaration", "assignment_statement", "var_spec"];
                sets.contains(&n.kind())
            })
            .any(|set| {
                let inside = |n: &&Name| n.binds && set.byte_range().contains(&n.node.start_byte());
                let mut bound = self.names.iter().filter(inside);
                bound.any(|b| names.iter().any(|n| n.text == b.text))
            })
    }

    /// Whether the file binds the name at the top level, and further in.
    fn bound(&self, name: &str) -> (bool, bool) {
        let (top, nested): (Vec<&Name>, Vec<&Name>) = self
            .names
            .iter()
            .filter(|n| n.binds && n.text == name)
            .partition(|n| top_level(n.node));
        (
            !top.is_empty() || go_import(self.v, name),
            !nested.is_empty(),
        )
    }
}

/// Decides whether the names an edit uses hold the same values in the helper
/// as where the edit was made. That they are the same names is not enough:
/// the helper may be called with something else, or set them itself.
struct Values<'v, 'a> {
    base: Place<'v, 'a>,
    /// The helper.
    mover: Place<'v, 'a>,
    other: Place<'v, 'a>,
    /// The old function in the mover.
    kept: Node<'a>,
    calls: Option<Vec<Node<'a>>>,
    params: HashMap<&'a str, Option<usize>>,
}

impl<'a> Values<'_, 'a> {
    /// `old` and `new`: the names in the edited lines.
    fn hold(&self, old: &[Name<'a>], new: &[Name<'a>]) -> bool {
        if !self.copies_hold(new) || !self.made_once(new) {
            return false;
        }
        let used: HashSet<&str> = new.iter().filter(|n| !n.binds).map(|n| n.text).collect();
        used.into_iter().all(|name| {
            // `reaches` and `object_holds` answer for these.
            if name == "self" {
                return true;
            }
            // `other` gave the old function a local of this name, or took it
            // away.
            if self.base.bindings(name).len() != self.other.bindings(name).len() {
                return false;
            }
            let (was, now) = (uses(self.base.v, old, name), uses(self.other.v, new, name));
            if old.iter().any(|n| n.binds && n.text == name) {
                return was == now;
            }
            if was.is_empty() {
                return self.of_file(name)
                    || self.passed(name)
                        && [&self.base, &self.mover]
                            .iter()
                            .all(|p| read_beside(p.v, &p.run, p.at, name));
            }
            if was == now {
                self.unchanged(name)
            } else {
                self.same_value(name, &mut HashSet::new())
            }
        })
    }

    /// Whether the edit `old` -> `new`, if it is one to what stayed in the old
    /// function, misses nothing that the mover copied out of it: a line that is
    /// now elsewhere as well, or a local that the helper also sets for itself.
    /// The copy would keep what `other` changed. An insertion misses the copy of
    /// a line right beside it ([`copied`]).
    fn stays(&self, old: &Range<usize>, new: &Range<usize>) -> bool {
        let rows = |f: Node| f.start_position().row..f.end_position().row + 1;
        let meets = |a: &Range<usize>, f: Node| a.start <= rows(f).end && rows(f).start <= a.end;
        if !meets(old, self.base.function) && !meets(new, self.other.function) {
            return true;
        }
        let outside = |v: &Version, function: Node, line: &str| {
            let own = rows(function);
            let same = v.full.iter().filter(|(_, l)| *l == line);
            same.filter(|(row, _)| !own.contains(row)).count()
        };
        let (base, mover) = (&self.base, &self.mover);
        let mut touched = base.v.code(old.clone());
        let in_both = touched
            .iter()
            .any(|l| outside(mover.v, self.kept, l) > outside(base.v, base.function, l));
        // A new function above or below the old one touches none of its lines.
        let (was, now) = (rows(base.function), rows(self.other.function));
        let inside = old.start < was.end && was.start < old.end
            || new.start < now.end && now.start < new.end;
        let blank = base.v.trimmed(old).is_empty() && self.other.v.trimmed(new).is_empty();
        if touched.is_empty() && inside && !blank {
            touched.extend(base.v.code(was.start..old.start).last());
            touched.extend(base.v.code(old.end..was.end).first());
        }
        let (core, kept) = (base.v.str(base.function), mover.v.str(self.kept));
        let copied = in_both || copied(&touched, core, kept, base.v.text, mover.v.text);
        let mut names = base.v.names(old);
        names.extend(self.other.v.names(new));
        !copied
            && names.iter().all(|n| {
                mover.bindings(n.text).is_empty()
                    || base.bindings(n.text).is_empty()
                    || self.handed_over(n.text)
            })
    }

    /// Whether the edit surely changes no Go parameter or receiver that the
    /// helper has a copy of: the old function would not see the change.
    /// Syntax can't tell `opts.Limit` from a method that sets a field, so the
    /// edit may use such a copy only as a whole. Nor may it reach a copy by
    /// another name, `p := &opts`.
    fn copies_hold(&self, new: &[Name<'a>]) -> bool {
        let Place { v, function, .. } = self.mover;
        go_held(v, function).into_iter().all(|(param, copied)| {
            if self.mover.bindings(param).len() != 1 {
                return false;
            }
            let edit_changes = new.iter().filter(|n| n.text == param).any(|n| {
                let how = go_use(n.node, copied);
                how.exposed || how.selected && copied
            });
            let places = [
                (&self.base, self.base.function),
                (&self.mover, function),
                (&self.mover, self.kept),
                (&self.other, self.other.function),
            ];
            !edit_changes
                && places.iter().all(|(place, function)| {
                    let inside = |n: &&Name| function.byte_range().contains(&n.node.start_byte());
                    let mut found = place.names.iter().filter(inside);
                    found.all(|n| {
                        if n.text != param {
                            return true;
                        }
                        let how = go_use(n.node, copied);
                        let kept_as = || place.sets_one_of(n.node, new);
                        !how.exposed && !(how.selected && copied && kept_as())
                    })
                })
        })
    }

    /// Whether no object that the edit can reach is made in the helper and once
    /// more for the code that stayed: that would not see what the edit does to
    /// it. The same statement in both functions makes two.
    ///
    /// Every local that the names in the edit get their values from counts:
    /// `part.n++` changes `state` after `part = state.part`. What the helper is
    /// plainly passed is shared.
    fn made_once(&self, new: &[Name<'a>]) -> bool {
        let (base, mover) = (&self.base, &self.mover);
        let (was, set_by) = self.sources(base, new);
        let (now, _) = self.sources(mover, new);
        was.iter().all(|name| {
            let (f, h) = (base.bindings(name), mover.bindings(name));
            if shared_elements(&f, &h) {
                return true;
            }
            // Its caller may see what a parameter of the old function holds.
            f.iter().all(|n| setter(*n).is_some())
                && self.only_there(name)
                && self.all_moved(name, &set_by)
                && (h.is_empty() || self.made_as_often(&f, &h))
        }) && now.iter().all(|name| {
            let (f, h) = (base.bindings(name), mover.bindings(name));
            shared_elements(&f, &h) || self.only_there(name)
        })
    }

    /// The locals of `place` that the edit `new` uses and those that they hold
    /// something of, but for what the helper is plainly passed. Also the ids
    /// of the leaves of the statements that set them.
    fn sources(
        &self,
        place: &Place<'_, 'a>,
        new: &[Name<'a>],
    ) -> (HashSet<&'a str>, HashSet<usize>) {
        let (mut found, mut set_by) = (HashSet::new(), HashSet::new());
        let mut todo: Vec<&str> = new.iter().map(|n| n.text).collect();
        let mut seen = HashSet::new();
        while let Some(name) = todo.pop() {
            // `reaches` and `object_holds` answer for `self`.
            if name == "self" || !seen.insert(name) || self.handed_over(name) {
                continue;
            }
            let bindings = place.bindings(name);
            if bindings.is_empty() {
                continue;
            }
            found.insert(name);
            let setters: Vec<Node> = bindings.iter().filter_map(|n| setter(*n)).collect();
            set_by.extend(setters.iter().flat_map(|s| header(*s)).map(|l| l.id()));
            // `part.of = state` and `part.add(state)` count as well.
            let own = place.function.byte_range();
            let uses = place.names.iter().filter(|n| n.text == name && !n.binds);
            let fills = uses
                .filter(|n| own.contains(&n.node.start_byte()))
                .filter_map(|n| {
                    let set = setter(n.node)?;
                    let plain = ["expression_statement", "assignment_statement"];
                    let first = leaves(set, true).into_iter().find(|l| role(*l).is_some());
                    (plain.contains(&set.kind()) && first == Some(n.node)).then_some(set)
                });
            for set in setters.iter().copied().chain(fills) {
                // With the body of a closure, not with that of a loop.
                let kind = set.kind();
                let whole = kind == "expression_statement"
                    || kind == "assignment_statement"
                    || kind.ends_with("_declaration");
                let names = leaves(set, whole)
                    .into_iter()
                    .filter(|l| role(*l).is_some());
                todo.extend(names.map(|l| place.v.str(l)));
            }
        }
        (found, set_by)
    }

    /// Whether neither the old function nor another new one has a local `name`
    /// next to the helper's.
    fn only_there(&self, name: &str) -> bool {
        let outside = |place: &Place<'_, 'a>| {
            let own = place.function.byte_range();
            let binds = place.names.iter().filter(|n| n.binds && n.text == name);
            binds
                .filter(|n| !own.contains(&n.node.start_byte()))
                .count()
        };
        bindings(self.mover.v, self.kept, name).is_empty()
            && outside(&self.mover) <= outside(&self.base)
    }

    /// Whether all that the old function did with its local `name` went into
    /// the helper or away. What stayed must have an object of its own by now,
    /// under any name: `done(state)` is `done(mine)` or `done(create())`.
    /// `set_by`: the leaves not to look at.
    fn all_moved(&self, name: &str, set_by: &HashSet<usize>) -> bool {
        let (base, mover) = (&self.base, &self.mover);
        let (own, helper) = (base.function.byte_range(), mover.function.byte_range());
        let rows = mover.function.start_position().row..mover.function.end_position().row + 1;
        let moved: HashSet<&str> = mover.v.trimmed(&rows).into_iter().collect();
        // The words of a file with their places, properties included.
        let words = |v: &Version<'a>, rows: &Range<usize>| {
            let mut found = Vec::new();
            v.walk(rows, |n| {
                if n.child_count() == 0 && n.kind().ends_with("identifier") {
                    found.push((n.start_byte(), v.str(n)));
                }
            });
            found
        };
        let (mut all_was, mut all_now) = (None, None);
        let mut stayed = |word: &str| {
            let was = all_was.get_or_insert_with(|| words(base.v, &(0..base.v.lines.len())));
            let now = all_now.get_or_insert_with(|| words(mover.v, &(0..mover.v.lines.len())));
            let count = |words: &[(usize, &str)], but: &Range<usize>| {
                let same = words
                    .iter()
                    .filter(|(at, w)| *w == word && !but.contains(at));
                same.count()
            };
            let kept = self.kept.byte_range();
            now.iter().any(|(at, w)| *w == word && kept.contains(at))
                || count(now, &helper) > count(was, &own)
        };
        let mut calls = self.calls.iter().flatten();
        let hands_on = calls.all(|c| is_returned(*c));
        let used = base.names.iter().filter(|n| n.text == name);
        used.filter(|n| own.contains(&n.node.start_byte()) && !set_by.contains(&n.node.id()))
            .all(|n| {
                let row = n.node.start_position().row;
                let Some(line) = base.v.lines.get(row).map(|l| l.trim()) else {
                    return false;
                };
                if moved.contains(line) {
                    // The helper's result may not be what is handed back.
                    let back = ["return", "yield"].iter().any(|w| line.contains(w));
                    return !back || hands_on;
                }
                let mut beside = words(base.v, &(row..row + 1));
                beside.retain(|(_, w)| *w != name);
                (!beside.is_empty() || line.starts_with("if"))
                    && !beside.iter().any(|(_, w)| stayed(w))
            })
    }

    /// Whether one run of the old function sets a name as often as it did:
    /// not once more for every turn of a loop around the call.
    fn made_as_often(&self, f: &[Node<'a>], h: &[Node<'a>]) -> bool {
        let inside = |c: &&Node<'a>| self.kept.byte_range().contains(&c.start_byte());
        let calls = self.calls.iter().flatten();
        let mut calls = calls.filter(inside);
        let (Some(call), None) = (calls.next(), calls.next()) else {
            return false;
        };
        let around = repeats(*call, self.kept);
        f.len() == h.len()
            && f.iter().zip(h).all(|(f, h)| {
                repeats(*f, self.base.function) == around + repeats(*h, self.mover.function)
            })
    }

    /// Whether what stayed in the old function gets all that the edit may
    /// change. A mover that left `if held:` behind and now works out `held`
    /// again, from what the edit doesn't touch, gives the old answer. How far
    /// an edit reaches (by a condition, a loop, another variable) isn't
    /// followed: whatever the moved code changes counts.
    ///
    /// - A variable or an attribute that it sets must not be used outside of
    ///   it, unless the old function has it from the helper's result, or it is
    ///   a variable set for good before the edited lines.
    /// - A collection or an object that it fills, or that a call may change
    ///   where the edit can decide about that call, is used later on only if
    ///   the helper was passed that very one.
    /// - The lines that follow the code must all still be there.
    fn nothing_missed(&self, call: Node<'a>) -> bool {
        let (base, mover, other) = (&self.base, &self.mover, &self.other);
        let own = base.function.byte_range();
        let (Some(body), Some(first)) = (body_rows(base.function), base.v.first(base.run.start))
        else {
            return false;
        };
        // In a loop that the call is in now, what is above the code runs after
        // it as well. The loops further in moved along.
        let mut loops: Vec<Node> = std::iter::successors(first.parent(), |n| n.parent())
            .take_while(|n| *n != base.function)
            .filter(|n| (is_loop(*n) || is_function(*n)) && n.start_position().row < base.run.start)
            .collect();
        loops.reverse();
        let stayed = repeats(call, self.kept);
        let within = |n: Option<&Node>, row: usize| {
            n.is_some_and(|n| (n.start_position().row..=n.end_position().row).contains(&row))
        };
        let later = |row: usize| {
            row >= base.run.end
                || row < base.run.start
                    && stayed > 0
                    && within(loops.first(), row)
                    && !within(loops.get(stayed), row)
        };

        let trimmed = |f: Node| {
            let rows = f.start_position().row..f.end_position().row + 1;
            mover.v.trimmed(&rows).into_iter()
        };
        let still: HashSet<&str> = trimmed(self.kept).chain(trimmed(mover.function)).collect();
        let mut rest = base.v.full.iter();
        if !rest.all(|(row, line)| {
            !(body.contains(row) && later(*row))
                || super::code_line(line).is_none()
                || still.contains(line)
        }) {
            return false;
        }

        // Every word outside the code, properties too, but for a variable that
        // is only set before it. A closure up there may read it later.
        let mut outside = HashSet::new();
        base.v.walk(&body, |n| {
            let row = n.start_position().row;
            let word = n.child_count() == 0 && n.kind().ends_with("identifier");
            let here = own.contains(&n.start_byte()) && !base.run.contains(&row);
            if word && here && (row >= base.run.end || role(n) != Some(true)) {
                outside.insert(base.v.str(n));
            }
        });
        let (mut was, mut now) = (Changes::default(), Changes::default());
        was.add(base.v, &base.run);
        now.add(other.v, other.at);
        // Set for good before the edited lines run: they can't change it.
        let settled = |name: &str| {
            let sets = base.bindings(name);
            let mut sets = sets.iter().filter(|n| base.in_run(n));
            !now.names.contains(name) && sets.all(|n| self.set_before_edit(*n))
        };
        let missed = |name: &&str| outside.contains(*name) && !self.has_result(name, call);
        if was.attributes.iter().chain(&now.attributes).any(&missed)
            || was
                .names
                .iter()
                .chain(&now.names)
                .any(|n| missed(n) && !settled(n))
        {
            return false;
        }

        let decides = !is_plain_call(base.v, base.at) || !is_plain_call(other.v, other.at);
        let copies: HashSet<&str> = go_held(mover.v, mover.function)
            .into_iter()
            .filter_map(|(name, copied)| copied.then_some(name))
            .collect();
        let used_later = |name: &str| {
            let mut all = base.names.iter().filter(|n| n.text == name);
            all.any(|n| {
                let row = n.node.start_position().row;
                let closure = || {
                    std::iter::successors(n.node.parent(), |p| p.parent()).find(|p| is_function(*p))
                        != Some(base.function)
                };
                own.contains(&n.node.start_byte())
                    && !base.run.contains(&row)
                    && (later(row) || !n.binds && closure())
            })
        };
        let shared = |n: &Name<'a>, changes: &Changes| {
            let at = n.node.start_byte();
            let filled = changes.targets.iter().any(|t| t.contains(&at));
            // `reaches` answers for `self`.
            if n.binds || n.text == "self" || !(filled || decides) || !used_later(n.text) {
                return true;
            }
            if base.bindings(n.text).is_empty() {
                // One of the file, for all three functions.
                return mover.bindings(n.text).is_empty()
                    && bindings(mover.v, self.kept, n.text).is_empty();
            }
            // Of a copy in Go, only a field may be read.
            let reads = || {
                let how = go_use(n.node, true);
                let called = std::iter::successors(n.node.parent(), |p| p.parent())
                    .find(|p| p.kind() != "selector_expression")
                    .and_then(|p| p.child_by_field_name("function"))
                    .is_some_and(|f| f.byte_range().contains(&at));
                !filled && !how.exposed && !called
            };
            self.has_result(n.text, call)
                || self.handed_over(n.text) && (!copies.contains(n.text) || reads())
        };
        base.v.names(&base.run).iter().all(|n| shared(n, &was))
            && other.v.names(other.at).iter().all(|n| shared(n, &now))
    }

    /// Whether the statement in base that sets the name `node` is over for good
    /// when the edited lines run, and not in a loop with them.
    fn set_before_edit(&self, node: Node<'a>) -> bool {
        let (function, start) = (self.base.function, self.base.at.start);
        setter(node).is_some_and(|s| s.end_position().row < start)
            && !std::iter::successors(Some(node), |n| n.parent())
                .take_while(|n| *n != function)
                .any(|n| (is_loop(n) || is_function(n)) && n.end_position().row >= start)
    }

    /// Whether nothing that ran before the moved code now runs after it, or the
    /// other way round. The edit may change what such a statement reads, and
    /// [`in_order`] counts both functions as one: a copy in the helper makes up
    /// for a read that the old function now does too late. What the edit
    /// changes isn't asked, for `pack(order, order.fee)` doesn't show it.
    ///
    /// - The call is a statement of its own.
    /// - What follows it, and what follows the code in the helper, followed the
    ///   code before. The helper may end in a plain `return`.
    /// - What a loop around the call or the code runs again was there before it.
    /// - Neither function has more of a statement on one side than there was,
    ///   if there was one on the other side.
    /// - A variable that is read later on, in either function, is set as before,
    ///   and so is what it is set from.
    fn nothing_crossed(&self, call: Node<'a>) -> bool {
        self.crosses_nothing(call).is_some()
    }

    /// [`Values::nothing_crossed`]; `None` if something does or may.
    fn crosses_nothing(&self, call: Node<'a>) -> Option<()> {
        let (base, mover) = (&self.base, &self.mover);
        let sure = |holds: bool| holds.then_some(());
        let statement = call_statement(mover.v, call)?;
        let called = statement.start_position().row..statement.end_position().row + 1;
        let (body, kept, helper) = (
            body_rows(base.function)?,
            body_rows(self.kept)?,
            body_rows(mover.function)?,
        );
        let was_before = base.v.code(body.start..base.run.start);
        let was_after = base.v.code(base.run.end..body.end);

        sure(within(&mover.v.code(called.end..kept.end), &was_after))?;
        let mut after = mover.v.code(mover.run.end..helper.end);
        if !within(&after, &was_after) {
            let back = plain_return(mover.v, mover.function)?;
            sure(back >= mover.run.end)?;
            after.pop();
            sure(within(&after, &was_after))?;
        }

        // What a loop runs once more after the code must be what it ran again
        // before. The heads around the code only mark their places here:
        // `runs_as_before` compares them.
        let first = [
            base.v.first(base.run.start)?,
            mover.v.first(mover.run.start)?,
        ];
        let again = |from: Node<'a>, function: Node<'a>| {
            std::iter::successors(from.parent(), |n| n.parent())
                .take_while(|n| *n != function)
                .filter(|n| is_loop(*n) || is_function(*n))
                .last()
                .map(|n| n.start_position().row)
        };
        let around_call = again(call, self.kept);
        let around_code = again(first[1], mover.function);
        let mut repeated = Vec::new();
        if let Some(row) = around_call {
            repeated.extend(lines_above(mover.v, self.kept, call, row..called.start));
        }
        if let Some(row) = around_call.map(|_| helper.start).or(around_code) {
            let rows = row..mover.run.start;
            repeated.extend(lines_above(mover.v, mover.function, first[1], rows));
        }
        if !repeated.is_empty() {
            let rows = again(first[0], base.function)?..base.run.start;
            let was = lines_above(base.v, base.function, first[0], rows);
            sure(within(&repeated, &was))?;
        }

        // A closure or a `defer` above the code may run after it.
        let late = |function: Node<'a>, end: usize| {
            let mut found = true;
            mover.v.walk(&(function.start_position().row..end), |n| {
                let row = n.start_position().row;
                let late = is_function(n) || n.kind() == "defer_statement";
                if late && n != function && contains(function, n) && n.end_position().row < end {
                    let lines = mover.v.code(row..n.end_position().row + 1);
                    found &= within(&lines, &was_before);
                }
            });
            found
        };
        sure(late(self.kept, called.start) && late(mover.function, mover.run.start))?;

        let mut was = <[Marks; 2]>::default();
        add_marks(base.v, base.function, &base.v.bytes(&base.run)?, &mut was);
        for (function, code) in [
            (self.kept, statement.byte_range()),
            (mover.function, mover.v.bytes(&mover.run)?),
        ] {
            let mut now = <[Marks; 2]>::default();
            add_marks(mover.v, function, &code, &mut now);
            let crossed = |(to, from): (usize, usize)| {
                now.get(to)
                    .into_iter()
                    .flatten()
                    .any(|(text, n)| *n > marked(&was, to, text) && marked(&was, from, text) > 0)
            };
            sure(!crossed((0, 1)) && !crossed((1, 0)))?;
        }

        // The variables that are read later on: in the helper also by the moved
        // code itself, behind the edited lines or on the next turn of a loop
        // with them. What such a loop goes over is worked out before them.
        let looped = around_call.or(around_code).is_some();
        let edited = mover.v.first(mover.at.start)?;
        let turns: Vec<Node> = std::iter::successors(edited.parent(), |n| n.parent())
            .take_while(|n| *n != mover.function)
            .filter(|n| is_loop(*n) || is_function(*n))
            .collect();
        let once = |n: Node<'a>| std::iter::successors(Some(n), |n| n.parent()).any(loops_over);
        let mut later = mover.v.names(&(mover.run.start..helper.end));
        later.retain(|n| {
            n.node.start_position().row >= mover.at.end
                || (looped || turns.iter().any(|t| contains(*t, n.node))) && !once(n.node)
        });
        let later = later.iter().map(|n| n.text).collect();
        let code = mover.v.bytes(&mover.run)?.start;
        let mut given = self.set_as_before(later, mover.function, code)?;
        let own = |n: &&Name| base.function.byte_range().contains(&n.node.start_byte());
        let later = base.names.iter().filter(own).filter(|n| {
            let row = n.node.start_position().row;
            row >= base.run.end || around_call.is_some() && row < base.run.start
        });
        given.extend(later.map(|n| n.text));
        self.set_as_before(given, self.kept, statement.start_byte())?;

        let result = result_name(mover.v, call);
        let used = |name: &str| base.names.iter().filter(own).any(|n| n.text == name);
        sure(result.map_or(true, |name| !used(name) || self.has_result(name, call)))
    }

    /// Checks that `function` of the mover sets each of the variables `names`, and
    /// all that they are set from, as base did before the edited lines, as far
    /// as it does so before the byte `end`. Gives the parameters of the helper
    /// among them, for which the old function passes its own of the same name.
    fn set_as_before(
        &self,
        names: Vec<&'a str>,
        function: Node<'a>,
        end: usize,
    ) -> Option<Vec<&'a str>> {
        let (base, mover) = (&self.base, &self.mover);
        let text = |v: &Version<'a>, node: Node<'a>| -> Option<Vec<&'a str>> {
            Some(header(binder(node)?).iter().map(|l| v.str(*l)).collect())
        };
        let (mut todo, mut seen, mut given) = (names, HashSet::new(), Vec::new());
        while let Some(name) = todo.pop() {
            // `reaches` and `object_holds` answer for `self`.
            if name == "self" || !seen.insert(name) {
                continue;
            }
            let mut sets = bindings(mover.v, function, name);
            // `runs_as_before` compares the head of a loop around the code.
            sets.retain(|n| {
                let head = |s: Node| is_loop(s) && s.byte_range().contains(&end);
                n.start_byte() < end && !setter(*n).is_some_and(head)
            });
            if function == mover.function && sets.iter().any(|n| setter(*n).is_none()) {
                self.given(name, true).then_some(())?;
                given.push(name);
                continue;
            }
            let mut was = base.bindings(name);
            was.retain(|n| n.start_position().row < base.run.start || self.set_before_edit(*n));
            if !sets.is_empty() {
                // All of them, for the last one counts.
                let known: Option<Vec<_>> = was.iter().map(|n| text(base.v, *n)).collect();
                let now: Option<Vec<_>> = sets.iter().map(|n| text(mover.v, *n)).collect();
                (known? == now?).then_some(())?;
                let from = was.iter().filter_map(|n| binder(*n)).flat_map(header);
                let from = from.filter(|l| role(*l).is_some());
                todo.extend(from.map(|l| base.v.str(l)));
            }
        }
        Some(given)
    }

    /// Whether the helper declares each parameter that the edited lines, old or
    /// new, use or work out a variable from just as the old function did.
    ///
    /// The type of a variable of the old function's own can't be seen. It will
    /// do only where the edit leaves it the same argument of the same call and
    /// the language has no types when it runs.
    fn typed_alike(&self) -> bool {
        let (base, mover, other) = (&self.base, &self.mover, &self.other);
        let (old, new) = (
            edited_leaves(base.v, base.at),
            edited_leaves(other.v, other.at),
        );
        let direct = |v: &Version<'a>, leaves: &[Node<'a>]| -> Vec<&'a str> {
            let names = leaves.iter().filter(|n| role(**n).is_some());
            names.map(|n| v.str(*n)).collect()
        };
        let mut todo: Vec<(&str, bool)> = direct(base.v, &old)
            .into_iter()
            .chain(direct(other.v, &new))
            .map(|name| (name, true))
            .collect();
        let same_arguments = |name: &str| {
            let was = plain_arguments(base.v, &old, name);
            !is_go(base.v) && was.is_some() && was == plain_arguments(other.v, &new, name)
        };
        let mut seen = HashSet::new();
        while let Some((name, direct)) = todo.pop() {
            // `reaches` and `object_holds` answer for `self`.
            if name == "self" || !seen.insert((name, direct)) {
                continue;
            }
            let (was, now) = (base.bindings(name), mover.bindings(name));
            if now.iter().any(|n| setter(*n).is_none()) {
                let alike = self.declared_alike(name);
                let local = was.iter().all(|n| setter(*n).is_some());
                let may_differ = alike.unwrap_or(local) && direct && same_arguments(name);
                if alike != Some(true) && !may_differ {
                    return false;
                }
                continue;
            }
            let types = |v: &Version<'a>, nodes: &[Node<'a>]| -> Vec<&'a str> {
                let of = |n: &Node<'a>| n.parent()?.child_by_field_name("type");
                nodes.iter().filter_map(of).map(|t| v.str(t)).collect()
            };
            if !was.is_empty() && !now.is_empty() && types(base.v, &was) != types(mover.v, &now) {
                return false;
            }
            for (v, nodes) in [(base.v, was), (mover.v, now)] {
                let from = nodes.iter().filter_map(|n| setter(*n)).flat_map(header);
                let from = from.filter(|l| role(*l).is_some());
                todo.extend(from.map(|l| (v.str(l), false)));
            }
        }
        true
    }

    /// Whether every version of the old function declares the parameter `name`
    /// as the helper does. `None` where that can't be told.
    fn declared_alike(&self, name: &str) -> Option<bool> {
        let (base, mover, other) = (&self.base, &self.mover, &self.other);
        let helper = declared(mover.v, mover.function, name)?;
        let text = |v: &Version<'a>, d: &Declared<'a>| (d.mark, d.of.map(|t| v.str(t)));
        let Some(was) = declared(base.v, base.function, name) else {
            // Neither says anything of a type.
            return helper.of.is_none().then_some(true);
        };
        let its = text(mover.v, &helper);
        let olds = [
            Some(text(base.v, &was)),
            declared(mover.v, self.kept, name).map(|d| text(mover.v, &d)),
            declared(other.v, other.function, name).map(|d| text(other.v, &d)),
        ];
        if olds.iter().any(|o| *o != Some(its)) {
            return Some(false);
        }
        let Some(of) = helper.of else {
            return Some(true);
        };
        Some(self.type_holds(of) && !may_be_narrowed(mover.v, &helper))
    }

    /// Whether the names in the type `of` mean the same in every function: no
    /// type parameter, and no type of one function or namespace.
    fn type_holds(&self, of: Node<'a>) -> bool {
        let names = leaves(of, true);
        let mut names = names.iter().filter(|l| role(**l).is_some());
        names.all(|l| {
            let name = self.mover.v.str(*l);
            [&self.base, &self.mover, &self.other]
                .iter()
                .all(|p| !p.bound(name).1)
        })
    }

    /// Whether the helper and every version of the old function declare the
    /// same result: `return nil` is another value for another type.
    fn results_alike(&self) -> bool {
        let of = |v: &Version<'a>, f: Node<'a>| {
            let result = ["result", "return_type"]
                .iter()
                .find_map(|field| f.child_by_field_name(field));
            result.map(|r| (v.str(r), self.type_holds(r)))
        };
        let its = of(self.mover.v, self.mover.function);
        its.map_or(true, |(_, holds)| holds)
            && [
                (self.base.v, self.base.function),
                (self.mover.v, self.kept),
                (self.other.v, self.other.function),
            ]
            .iter()
            .all(|(v, f)| of(v, *f) == its)
    }

    /// Whether the old function has the variable `name` from the helper alone,
    /// which always returns its own as the moved code left it.
    fn has_result(&self, name: &str, call: Node<'a>) -> bool {
        let Place {
            v, function, run, ..
        } = &self.mover;
        let returns: Vec<Node> = own_nodes(v, *function)
            .into_iter()
            .filter(|n| n.kind() == "return_statement")
            .collect();
        let [back] = returns[..] else {
            return false;
        };
        let value = back.named_child(0).map(|n| v.str(n));
        // The last statement of the helper itself, not of a branch.
        let last = back.parent().is_some_and(|p| {
            p.parent() == Some(*function)
                || p.kind() == "statement_list"
                    && p.parent().and_then(|b| b.parent()) == Some(*function)
        });
        let set = self.mover.bindings(name);
        result_name(v, call) == Some(name)
            && bindings(v, self.kept, name).len() == 1
            && back.named_child_count() == 1
            && value == Some(name)
            && last
            && back.start_position().row >= run.end
            && !set.is_empty()
            && set.iter().all(|n| n.start_position().row < run.end)
    }

    /// A name of the file that no function binds, or one that `other` added.
    fn of_file(&self, name: &str) -> bool {
        let (in_file, shadowed) = self.other.bound(name);
        let (movers, shadowed_there) = self.mover.bound(name);
        in_file && !shadowed && !shadowed_there && (!movers || self.base.bound(name).0)
    }

    /// A name that no version binds: a global of the language.
    fn global(&self, name: &str) -> bool {
        let places = [&self.base, &self.mover, &self.other];
        places.iter().all(|p| p.bound(name) == (false, false))
    }

    /// A parameter of the helper for which every call, in the old function or
    /// not, passes the same variable.
    fn passed(&self, name: &str) -> bool {
        let (Some(at), Some(calls)) = (self.params.get(name), &self.calls) else {
            return false;
        };
        calls
            .iter()
            .all(|c| passes(self.mover.v, *c, name, *at, false))
            && self.handed_over(name)
    }

    /// A parameter of the helper that it never sets, for which the old function
    /// passes its variable of that same name, set as before by then.
    fn handed_over(&self, name: &str) -> bool {
        self.given(name, false)
    }

    /// [`Values::handed_over`], also as `name!` if `asserted`.
    fn given(&self, name: &str, asserted: bool) -> bool {
        let (Some(at), Some(calls)) = (self.params.get(name), &self.calls) else {
            return false;
        };
        let v = self.mover.v;
        let mut here = calls
            .iter()
            .filter(|c| self.kept.byte_range().contains(&c.start_byte()));
        if self.mover.bindings(name).len() != 1
            || !here.clone().all(|c| passes(v, *c, name, *at, asserted))
        {
            return false;
        }
        // Set before the code runs, where the code sees it.
        let set = |v: &Version<'a>, nodes: &[Node<'a>], row: usize, byte: usize| {
            let seen = nodes.iter().all(|n| {
                n.start_position().row < row
                    && scopes(*n)
                        .next()
                        .is_some_and(|s| s.byte_range().contains(&byte))
            });
            let how = nodes.iter().map(|n| {
                let leaves = header(binder(*n)?);
                Some(leaves.iter().map(|l| v.str(*l)).collect::<Vec<_>>())
            });
            seen.then(|| how.collect::<Option<Vec<_>>>())?
        };
        let base = &self.base;
        let Some(first) = base.v.first(base.run.start) else {
            return false;
        };
        let was = set(
            base.v,
            &base.bindings(name),
            base.run.start,
            first.start_byte(),
        );
        let now = bindings(v, self.kept, name);
        was.is_some() && here.all(|c| set(v, &now, c.start_position().row, c.start_byte()) == was)
    }

    /// A name used just as before the edit.
    fn unchanged(&self, name: &str) -> bool {
        let (f, h) = (self.base.bindings(name), self.mover.bindings(name));
        if self.params.contains_key(name) {
            return self.passed(name);
        }
        if f.is_empty() && h.is_empty() {
            return true;
        }
        if f.is_empty() || h.is_empty() {
            return false;
        }
        // Set by the moved code itself, or once in each, by the same function:
        // its arguments are the mover's to change.
        let own = f.iter().all(|n| self.base.in_run(n)) && h.iter().all(|n| self.mover.in_run(n));
        let made = |v: &Version<'a>, nodes: &[Node<'a>]| match nodes {
            [one] => made_by(v, *one),
            _ => None,
        };
        let by = made(self.base.v, &f);
        own || by.is_some() && by == made(self.mover.v, &h)
            || self.same_value(name, &mut HashSet::new())
    }

    /// Whether `name` has the same value in both places: from the file, from
    /// the calls, or set in the moved code from such names alone.
    fn same_value(&self, name: &str, seen: &mut HashSet<&'a str>) -> bool {
        if self.global(name) || self.of_file(name) || self.passed(name) {
            return true;
        }
        let (f, h) = (self.base.bindings(name), self.mover.bindings(name));
        let in_run =
            f.iter().all(|n| self.base.in_run(n)) && h.iter().all(|n| self.mover.in_run(n));
        // Outside the unbroken code: set once in each, by the same statement.
        let same_statement = || {
            let text = |v: &Version<'a>, n: Node<'a>| {
                let leaves = header(setter(n)?);
                Some(leaves.iter().map(|l| v.str(*l)).collect::<Vec<_>>())
            };
            match (&f[..], &h[..]) {
                ([f], [h]) => {
                    let was = text(self.base.v, *f);
                    was.is_some() && was == text(self.mover.v, *h)
                }
                _ => false,
            }
        };
        if f.is_empty() || !(in_run || same_statement()) {
            return false;
        }
        f.iter().all(|n| {
            let Some(statement) = setter(*n) else {
                return false;
            };
            (!in_run || self.base.in_run(&statement))
                && header(statement).into_iter().all(|leaf| {
                    let text = self.base.v.str(leaf);
                    match leaf.kind() {
                        "this" | "super" => false,
                        _ if role(leaf).is_none() => true,
                        _ if ["self", "cls", "arguments"].contains(&text) => false,
                        _ => text == name || !seen.insert(text) || self.same_value(text, seen),
                    }
                })
        })
    }
}

/// Methods that change what they are called on, and Go's functions that change
/// their first argument.
const FILLS: &[&str] = &[
    "add",
    "append",
    "appendleft",
    "clear",
    "copy",
    "delete",
    "difference_update",
    "discard",
    "extend",
    "extendleft",
    "fill",
    "insert",
    "intersection_update",
    "pop",
    "popitem",
    "popleft",
    "push",
    "remove",
    "reverse",
    "set",
    "setdefault",
    "shift",
    "sort",
    "splice",
    "unshift",
    "update",
];

/// What some code plainly sets or fills.
#[derive(Default)]
struct Changes<'a> {
    /// The variables it sets.
    names: HashSet<&'a str>,
    /// The attributes that it sets or fills: `total` for `order.total = 1`,
    /// `rows` for `self.rows.append(row)`.
    attributes: HashSet<&'a str>,
    /// The places of all targets, `order.total` and `self.rows`.
    targets: Vec<Range<usize>>,
}

impl<'a> Changes<'a> {
    fn add(&mut self, v: &Version<'a>, rows: &Range<usize>) {
        let binds = v.names(rows).into_iter().filter(|n| n.binds);
        self.names.extend(binds.map(|n| n.text));
        v.walk(rows, |n| {
            let target = match n.kind() {
                "update_expression" | "inc_statement" | "dec_statement" | "delete_statement"
                | "as_pattern_target" => Some(n),
                // `delete order.total`.
                "unary_expression" if n.child(0).is_some_and(|op| op.kind() == "delete") => {
                    n.child_by_field_name("argument")
                }
                "call" | "call_expression" => {
                    let called = n.child_by_field_name("function");
                    let name = called.and_then(|c| leaves(c, true).last().copied());
                    let first = n
                        .child_by_field_name("arguments")
                        .and_then(|a| parts(a).first().copied());
                    name.filter(|l| FILLS.contains(&v.str(*l)))
                        .and_then(|_| called_on(n).or(first))
                }
                "assignment"
                | "augmented_assignment"
                | "assignment_expression"
                | "augmented_assignment_expression"
                | "assignment_statement"
                | "for_statement"
                | "for_in_statement"
                | "range_clause"
                | "receive_statement" => n.child_by_field_name("left"),
                _ => None,
            };
            // `walk` also visits what only surrounds the rows.
            if let Some(target) = target.filter(|t| rows.contains(&t.start_position().row)) {
                self.add_target(v, target);
            }
        });
    }

    fn add_target(&mut self, v: &Version<'a>, target: Node<'a>) {
        self.targets.push(target.byte_range());
        let mut todo = vec![target];
        while let Some(node) = todo.pop() {
            let field = |names: &[&str]| names.iter().find_map(|f| node.child_by_field_name(f));
            if let Some(member) = field(&["property", "attribute", "field"]) {
                self.attributes.insert(v.str(member));
                continue;
            }
            // Python: `value[..]`; TypeScript: `object[..]`; Go: `operand[..]`.
            match field(&["value", "object", "operand"]) {
                Some(holder) => todo.push(holder),
                None => todo.extend(parts(node)),
            }
        }
    }
}

/// Whether the edit in `rows` is to calls that stand alone, `send(user);`. Any
/// other may decide what the code around it does.
fn is_plain_call(v: &Version, rows: &Range<usize>) -> bool {
    let mut plain = true;
    v.walk(rows, |leaf| {
        if leaf.child_count() > 0
            || !rows.contains(&leaf.start_position().row)
            || leaf.kind() == "comment"
        {
            return;
        }
        let statement = std::iter::successors(leaf.parent(), |n| n.parent())
            .find(|n| is_statement(*n) || is_block(*n) || is_function(*n));
        plain &= statement.is_some_and(|n| {
            let call = n.named_child(0).map(|c| match c.kind() {
                "await" | "await_expression" => c.named_child(0).unwrap_or(c),
                _ => c,
            });
            n.kind() == "expression_statement"
                && call.is_some_and(|c| ["call", "call_expression"].contains(&c.kind()))
        });
    });
    plain
}

/// The variable that is given the result of `call` and nothing else: `held`
/// for `held = await process(order)`.
fn result_name<'a>(v: &Version<'a>, call: Node<'a>) -> Option<&'a str> {
    let mut value = call;
    let set = loop {
        let parent = value.parent()?;
        match parent.kind() {
            "await" | "await_expression" | "parenthesized_expression" => value = parent,
            "expression_list" if parent.named_child_count() == 1 => value = parent,
            _ => break parent,
        }
    };
    let (name, from) = match set.kind() {
        "variable_declarator" => ("name", "value"),
        "assignment" | "assignment_expression" | "short_var_declaration" => ("left", "right"),
        "assignment_statement"
            if set
                .child_by_field_name("operator")
                .is_some_and(|o| v.str(o) == "=") =>
        {
            ("left", "right")
        }
        _ => return None,
    };
    if set.child_by_field_name(from) != Some(value) {
        return None;
    }
    let [one] = leaves(set.child_by_field_name(name)?, true)[..] else {
        return None;
    };
    (one.kind() == "identifier").then(|| v.str(one))
}

/// Whether the moved code in the rows `run` reads `name` where the lines `at`
/// see the same binding of it, one from outside the run.
fn read_beside(v: &Version, run: &Range<usize>, at: &Range<usize>, name: &str) -> bool {
    let mut names = v.names(run);
    names.retain(|n| n.text == name);
    if names.iter().any(|n| n.binds) {
        return false;
    }
    names.iter().any(|read| {
        let Some(scope) = scopes(read.node).next() else {
            return false;
        };
        // From each edited line out to the scope of the read, only scopes
        // that begin in the run.
        let sees = |row: usize| {
            let first = v.first(row)?;
            let mut out =
                scopes(first).skip_while(|s| *s != scope && run.contains(&s.start_position().row));
            Some(out.next()? == scope)
        };
        let mut edited = v.full.iter().filter(|(r, _)| at.contains(r));
        edited.all(|(r, _)| sees(*r) == Some(true))
    })
}

#[cfg(test)]
mod tests {
    use super::{code, copied, copy_left, copy_left_alone, moved_edit};
    use crate::line::DiffAlgorithm;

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

    /// A definition of thousands of lines: looking through the whole files
    /// once for each of its lines took 15 s on a C# test class.
    #[test]
    fn long_definitions_are_quick() {
        let body: String = (0..12_000).map(|i| format!("\tstep({i})\n")).collect();
        let (base, other) = (format!("func f() {{\n{body}}}\n"), "\tstep(5)\n");
        let edited = base.replacen(other, "\tstep(five)\n", 1);
        let moved = base.replace("f()", "(t *T) f()");
        let merged = edited.replace("f()", "(t *T) f()");
        let start = std::time::Instant::now();
        // Moved whole; deleted; and with every line edited.
        let all = base.replace("step", "walk");
        for (other, mover, merged, want) in [
            (&edited, moved.as_str(), merged.as_str(), true),
            (&edited, "", "", false),
            (&all, moved.as_str(), all.as_str(), true),
        ] {
            let got = moved_edit(&base, "", other, &base, mover, other, merged);
            assert_eq!(got, want);
        }
        assert!(copied(
            &code(&body),
            &base,
            &base,
            &base,
            &format!("{base}{body}")
        ));
        assert!(!copied(&code(&body), &base, &base, &base, &base));
        let took = start.elapsed();
        // Wide, for slow machines: the code before the fix took 333 s on a fast one.
        assert!(took < std::time::Duration::from_secs(60), "took {took:?}");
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
    fn copied_line_from_outside_the_definition() {
        // `w` is in `kept` and in the file as often as before, not in `core`.
        let (core, kept) = ("f {\n\tx()\n}\n", "f {\n\tw()\n}\n");
        let (base, mover) = (format!("{core}w()\n"), format!("{kept}x()\n"));
        assert!(copied(&["w()"], core, kept, &base, &mover));
        assert!(!copied(&["x()"], core, kept, &base, &mover));
        assert!(!copied(&["nowhere()"], core, kept, &base, &mover));
        assert!(!copied(&[], core, kept, &base, &mover));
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

    #[test]
    fn copy_left_where_the_definition_merges_alone() {
        let f = |calls: &str| {
            let body: String = calls
                .split_whitespace()
                .map(|c| format!("\t{c}()\n"))
                .collect();
            format!("func f() {{\n{body}}}\n")
        };
        // `f` holds `core`, then `kept` in the mover's version and `edited` in
        // the other one; each unit is a base body (`-` for a new unit) and the
        // mover's.
        type Case<'a> = (&'a str, [&'a str; 3], &'a [[&'a str; 2]], bool);
        let cases: &[Case] = &[
            (
                "replaced",
                ["a b c d", "a b h", "a new c d"],
                &[["-", "b c d"]],
                true,
            ),
            (
                "deleted",
                ["a b c d", "a b h", "a c d"],
                &[["-", "b c d"]],
                true,
            ),
            (
                "inserted",
                ["a b c d", "a b h", "a b new c d"],
                &[["-", "b c d"]],
                true,
            ),
            (
                "into an old one",
                ["a b c d", "a b h", "a new c d"],
                &[["g", "g b c d"]],
                true,
            ),
            (
                "not copied",
                ["a b c d", "a h", "a new c d"],
                &[["-", "b c d"]],
                false,
            ),
            (
                "another line",
                ["a b c d", "a b h", "new b c d"],
                &[["-", "b c d"]],
                false,
            ),
            (
                "repeated",
                ["a b c b", "a b h", "a new c b"],
                &[["-", "b c b"]],
                true,
            ),
            (
                "repeated, moved",
                ["a b c b", "a b h", "a new c b"],
                &[["-", "c b"]],
                false,
            ),
            (
                "cut from g",
                ["a b c", "a b h", "a new c"],
                &[["g b", "g"], ["-", "b c"]],
                true,
            ),
            (
                "look-alike",
                ["a b c", "a b h", "a new c"],
                &[["b", "b g"], ["-", "c"]],
                false,
            ),
            // Beside a line that the mover has one copy less of: the other units
            // have just that line, or one has more of the code.
            (
                "inserted beside a repeated line",
                ["a b b", "a b", "a b b b"],
                &[["g", "g b"], ["h", "h b"]],
                false,
            ),
            (
                "inserted beside moved code",
                ["a b b c", "a b", "a b new b c"],
                &[["g", "g b b c"]],
                true,
            ),
            (
                "replaced a repeated line",
                ["a b b", "a b", "a new b"],
                &[["g", "g b"], ["h", "h b"]],
                true,
            ),
            (
                "no moved line",
                ["a b c", "a b", "a new c"],
                &[["-", "b g"]],
                false,
            ),
            (
                "nothing moved",
                ["a b c", "a b c h", "a new c"],
                &[["-", "b c"]],
                false,
            ),
            (
                "between edits",
                ["a b c d", "b h", "x b y d"],
                &[["-", "a b c d"]],
                false,
            ),
            ("no other unit", ["a b c", "a b", "a new c"], &[], false),
        ];
        for (name, [core, kept, edited], units, want) in cases {
            let units: Vec<[String; 2]> = units
                .iter()
                .map(|u| {
                    u.map(|t| {
                        if t == "-" {
                            String::new()
                        } else {
                            f(t).replace("f()", "u()")
                        }
                    })
                })
                .collect();
            let units: Vec<(&str, &str)> = units.iter().map(|[w, n]| (&**w, &**n)).collect();
            for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                let got = copy_left_alone(&f(core), &f(kept), &f(edited), false, &units, alg);
                assert_eq!(got, *want, "{name}, {alg:?}");
            }
        }
    }

    #[test]
    fn copy_left_ignores_an_edit_both_sides_made() {
        let core = "f {\n\ta()\n\tb()\n\tc()\n\te()\n\tb()\n\td()\n}\n";
        // Both moved the first `b` and the `c`; the other also edits `d`.
        let mover = "f {\n\ta()\n\th()\n\te()\n\tb()\n\td()\n}\n";
        let helper = [("", "h {\n\tb()\n\tc()\n\tb()\n}\n")];
        for (edit, want) in [("\td()", "\tn()"), ("\tb()", "\tn()")].map(|(a, b)| {
            let other = mover.replace(a, b);
            (other, a == "\tb()")
        }) {
            for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                let got = copy_left_alone(core, mover, &edit, false, &helper, alg);
                assert_eq!(got, want, "{edit}, {alg:?}");
            }
        }
    }

    #[test]
    fn copy_left_by_a_unit_that_only_took_comments() {
        let core = "f {\n\t// why\n\twait()\n\ta()\n\tb()\n}\n";
        let mover = "f {\n\th()\n\ta()\n\tb()\n}\n";
        let other = core.replace("\tb()", "\tn()\n\tb()");
        for (helper, want) in [
            // A call it makes too, among others.
            ("// why\nh {\n\tx()\n\tb()\n\ty()\n}\n", false),
            // Beside a line it stood beside before.
            ("// why\nh {\n\ta()\n\tb()\n\ty()\n}\n", true),
            // Code moved too.
            ("// why\nh {\n\twait()\n\tx()\n\tb()\n}\n", true),
        ] {
            for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                let got = copy_left_alone(core, mover, &other, false, &[("", helper)], alg);
                assert_eq!(got, want, "{helper}, {alg:?}");
            }
        }
    }

    #[test]
    fn copy_left_by_a_renamed_definition() {
        // The matcher paired `f` with the helper, which holds all of it.
        let (core, edited) = (
            "f {\n\ta()\n\tb()\n\tc()\n}\n",
            "f {\n\ta()\n\tb()\n\tn()\n\tc()\n}\n",
        );
        let helper = core.replace("f {", "h {");
        let check = |renamed, was, now| {
            copy_left_alone(
                core,
                &helper,
                edited,
                renamed,
                &[(was, now)],
                DiffAlgorithm::Myers,
            )
        };
        assert!(check(true, "", "run {\n\ta()\n\tb()\n\th()\n}\n"));
        // One shared line is a coincidence, and so is a unit base has too.
        assert!(!check(true, "", "run {\n\tb()\n}\n"));
        assert!(!check(true, "g {\n}\n", "g {\n\ta()\n\tb()\n}\n"));
    }

    #[test]
    fn copy_left_alone_without_code() {
        let alone = |core, kept, other, units: &[(&str, &str)]| {
            copy_left_alone(core, kept, other, true, units, DiffAlgorithm::Myers)
        };
        assert!(!alone("", "", "", &[]));
        assert!(!alone("", "", "x()", &[("", "x()\ny()")]));
        assert!(!alone("x()\ny()", "", "", &[("", "x()\ny()")]));
        // A blank line or a closer is no code, and a blank one no edit.
        let units = [("", "x()\ny()")];
        assert!(!alone("x()\ny()", "x()", "x()\n\ny()", &units));
        assert!(alone("x()\ny()", "x()", "x()\nz()\ny()", &units));
    }
}
