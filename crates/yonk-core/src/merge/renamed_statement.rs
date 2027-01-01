//! A keyed call or a constant that one side renamed and the other deleted.
//!
//! A statement such as `describe('x', function () {` is keyed by its callee
//! and first string (see [`EntityKind::Statement`]). Editing either gives it
//! another key, and one of a few lines is too short for the matcher to see a
//! rename: base's statement reads as deleted by both sides and the edited one
//! as new, so the merge would silently keep what the other side deleted.
//!
//! The matcher does see `K = f()` renamed to `J = f()`, but it compares whole
//! units. When a side also adds or removes a statement next to the constant,
//! that code is folded into the unit and outweighs the constant's one line.

use super::{code_line, family, replace_word, short_name};
use crate::matching::{similarity, EntityChange, Sources};
use crate::parse::unescape_key;
use crate::validate::closer_only;
use crate::{Entity, EntityKind};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// How much of the code must be the same, as for a definition that moved
/// (see `carries` and `resembles` in the parent module).
const ALIKE: f64 = 0.6;

/// The changes, by index, that are a keyed call of base with another callee
/// or string, or a constant of base with another name. Neither side has that
/// statement any more, the edited one is in its place, and the other side
/// doesn't have the edited one: they must conflict, whether the other side
/// deleted the statement or renamed it in another way.
///
/// `threshold` is how alike the matcher wants a renamed constant to be.
/// `cores` holds the spans of each version's statements without the code
/// folded into their units.
pub(super) fn edited(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    cores: &[Vec<Range<usize>>; 3],
    threshold: f64,
) -> HashSet<usize> {
    let texts = [src.base, src.ours, src.theirs];
    let keyed = |v: usize, i: usize| {
        let unit = units[v].get(i)?;
        if !matches!(unit.kind, EntityKind::Statement | EntityKind::Constant) {
            return None;
        }
        let at = cores[v].partition_point(|c| c.start < unit.span.start);
        let core = cores[v].get(at).filter(|c| c.end <= unit.span.end)?;
        let text = texts[v].get(core.clone())?;
        if unit.kind == EntityKind::Constant {
            return Some(Keyed::Constant(replace_word(text, short_name(&unit.name))));
        }
        Call::new(&unit.name, text).map(Keyed::Call)
    };
    let mut out = HashSet::new();
    let lost: Vec<(usize, Keyed)> = changes
        .iter()
        .filter(|c| c.ours.index.is_none() && c.theirs.index.is_none())
        .filter_map(|c| Some((c.base?, keyed(0, c.base?)?)))
        .collect();
    if lost.is_empty() {
        return out;
    }
    let mut base_lines: HashMap<&str, usize> = HashMap::new();
    for line in src.base.lines() {
        *base_lines.entry(line.trim()).or_insert(0) += 1;
    }
    let sides: [fn(&EntityChange) -> Option<usize>; 2] = [|c| c.ours.index, |c| c.theirs.index];
    for (v, side) in [1, 2].into_iter().zip(sides) {
        // What each unit of this side is in base, in this side's order.
        let mut was = vec![None; units[v].len()];
        for c in changes {
            if let Some(slot) = side(c).and_then(|i| was.get_mut(i)) {
                *slot = c.base;
            }
        }
        for (at, c) in changes.iter().enumerate() {
            // Both sides have it: they agree.
            if c.base.is_some() || (c.ours.index.is_some() && c.theirs.index.is_some()) {
                continue;
            }
            let Some((i, new)) = side(c).and_then(|i| Some((i, keyed(v, i)?))) else {
                continue;
            };
            let before = was[..i].iter().rev().find_map(|b| *b);
            let after = was[i..].iter().find_map(|b| *b);
            if lost.iter().any(|(b, old)| {
                before.map_or(true, |x| x < *b)
                    && after.map_or(true, |x| *b < x)
                    && match (old, &new) {
                        (Keyed::Call(old), Keyed::Call(new)) => old.edited_to(new, &base_lines),
                        (Keyed::Constant(old), Keyed::Constant(new)) => {
                            similarity(old, new, threshold) >= threshold
                        }
                        _ => false,
                    }
            }) {
                out.insert(at);
            }
        }
    }
    out
}

/// Whether both `picks`, a conflicted text with one side taken everywhere,
/// have the line that defines the constant of `change`, which one side has.
pub(super) fn in_both(
    change: &EntityChange,
    units: [&[Entity]; 2],
    texts: [&str; 2],
    cores: &[Vec<Range<usize>>; 3],
    picks: &[String; 2],
) -> bool {
    let line = [change.ours.index, change.theirs.index]
        .into_iter()
        .enumerate()
        .find_map(|(v, i)| {
            let unit = units[v].get(i?)?;
            let cores = &cores[v + 1];
            let core = cores.get(cores.partition_point(|c| c.start < unit.span.start))?;
            let from = texts[v].get(..core.start)?.rfind('\n').map_or(0, |i| i + 1);
            texts[v].get(from..)?.lines().next()
        });
    // Without that line nothing says that a side can drop it.
    line.map_or(true, |line| {
        let line = line.trim_end();
        picks
            .iter()
            .all(|p| p.lines().any(|l| l.trim_end() == line))
    })
}

/// Whether one of `picks` has a top-level line of code more often than each
/// of `texts`.
pub(super) fn repeats_line(picks: &[String; 2], texts: [&str; 4]) -> bool {
    fn count(text: &str) -> HashMap<&str, usize> {
        let mut out = HashMap::new();
        for line in text.lines().filter(|l| !l.starts_with([' ', '\t'])) {
            if let Some(line) = code_line(line) {
                *out.entry(line).or_insert(0) += 1;
            }
        }
        out
    }
    let texts = texts.map(count);
    picks.iter().any(|pick| {
        count(pick)
            .iter()
            .any(|(line, n)| texts.iter().all(|t| t.get(line).map_or(true, |m| m < n)))
    })
}

enum Keyed<'a> {
    Call(Call<'a>),
    /// Its code, with a placeholder for its name.
    Constant(String),
}

/// A call whose first argument is a plain string.
struct Call<'a> {
    callee: String,
    title: &'a str,
    /// The words between the string and the end of its line.
    header: String,
    /// The lines after that one, without those of only closers.
    body: Vec<&'a str>,
}

impl<'a> Call<'a> {
    /// The call that `text` is, by its key `name` (`app.get('/x')`), or
    /// `None` when it is keyed by something else (`exports.x =`).
    fn new(name: &str, text: &'a str) -> Option<Self> {
        let key = family(name);
        let callee = unescape_key(key.strip_suffix("')")?.split_once("('")?.0);
        let args = text.split_once('(')?.1.trim_start();
        let quote = args.chars().next().filter(|c| "'\"`".contains(*c))?;
        // Python's `'''x'''`.
        let triple = args.bytes().take_while(|b| *b == quote as u8).count() >= 3;
        let args = &args[if triple { 3 } else { 1 }..];
        let mut escaped = false;
        let end = args.char_indices().find_map(|(i, c)| {
            let closes = !escaped && c == quote;
            escaped = !escaped && c == '\\';
            closes.then_some(i)
        })?;
        let rest = args[end..].trim_start_matches(quote);
        let (header, body) = rest.split_once('\n').unwrap_or((rest, ""));
        let words = header
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            // `function () {` and `async () => {` are both just a callback.
            .filter(|w| !matches!(*w, "" | "function" | "async"));
        Some(Self {
            callee,
            title: &args[..end],
            header: words.collect::<Vec<_>>().join("\n"),
            body: body
                .lines()
                .map(str::trim)
                .filter(|l| !closer_only(l))
                .collect(),
        })
    }

    /// Whether `new` is this call with another callee or string, and perhaps
    /// a few more edits. With a body that is not the same, one of the lines
    /// they share must be in no other code of base (`base_lines` counts
    /// them): lines that many statements have say nothing.
    fn edited_to(&self, new: &Call, base_lines: &HashMap<&str, usize>) -> bool {
        if self.callee != new.callee && self.title != new.title {
            return false;
        }
        if self.body.is_empty() && new.body.is_empty() {
            return similarity(&self.header, &new.header, ALIKE) >= ALIKE;
        }
        self.body == new.body
            || similarity(&self.body.join("\n"), &new.body.join("\n"), ALIKE) >= ALIKE
                && self.body.iter().any(|l| {
                    let here = self.body.iter().filter(|x| *x == l).count();
                    new.body.contains(l) && base_lines.get(l).map_or(true, |n| *n <= here)
                })
    }
}
