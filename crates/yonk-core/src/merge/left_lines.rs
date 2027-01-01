//! Lines of a definition that both sides deleted, but not to the same extent:
//!
//! ```py
//! def add(a, b):          def add(a, b):          def add(a, b):
//!     return a + b            return a + b            return a + b
//!                             # ours
//! def negate(a):                                      # theirs
//!     return -a                                       return -a
//! ```
//!
//! Theirs' `return -a` is in the unit of `add` from then on, so the units read
//! as a definition both sides deleted and one that only theirs edited: merged
//! by themselves, they bring back a line ours deleted. The unit such a line is
//! in must conflict. Git's line merge conflicts there too, as the two sides'
//! deletions overlap.

use std::collections::HashSet;

use super::{code_line, Sources};
use crate::matching::EntityChange;
use crate::{line, Entity, EntityKind};

/// The units of ours and of theirs, by index, that hold a line of a
/// definition both sides lost that this side left where it was and the other
/// side deleted.
///
/// The line diff says which lines a side left. It can also pair a deleted line
/// with a new one like it (`return x`), so where the line is in its unit has
/// to fit too (see [`Side::holds`]).
pub(super) fn holders(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    alg: line::DiffAlgorithm,
) -> (HashSet<usize>, HashSet<usize>) {
    let mut found = (HashSet::new(), HashSet::new());
    let lost: Vec<&Entity> = changes
        .iter()
        .filter(|c| c.ours.index.is_none() && c.theirs.index.is_none())
        .filter_map(|c| units[0].get(c.base?))
        .filter(|e| e.kind != EntityKind::Interstitial)
        .collect();
    if lost.is_empty() {
        return found;
    }
    let side = |text, units, at| Side {
        kept: kept_lines(src.base, text, alg),
        text,
        units,
        at,
    };
    let ours = side(src.ours, units[1], |c| c.ours.index);
    let theirs = side(src.theirs, units[2], |c| c.theirs.index);
    let mut start = 0;
    for (i, text) in src.base.split_inclusive('\n').enumerate() {
        let line = start;
        start += text.len();
        let (Some(o), Some(t)) = (ours.kept.get(i), theirs.kept.get(i)) else {
            break;
        };
        // Where the line is on the side that left it.
        let (left, side, other, set) = match (*o, *t) {
            (Some(left), None) => (left, &ours, &theirs, &mut found.0),
            (None, Some(left)) => (left, &theirs, &ours, &mut found.1),
            _ => continue,
        };
        if code_line(text).is_none() {
            continue;
        }
        // The first byte of its code: a unit can start or end mid-line.
        let indent = text.len() - text.trim_start().len();
        if !lost.iter().any(|e| e.span.contains(&(line + indent))) {
            continue;
        }
        let holder = side
            .units
            .iter()
            .position(|e| e.span.contains(&(left + indent)));
        let holds = |u| side.holds(changes, (units[0], src.base), u, left, alg);
        if holder.is_some_and(|u| holds(u) && !side.agrees(other, changes, u)) {
            set.extend(holder);
        }
    }
    found
}

/// One side of the merge.
struct Side<'a> {
    text: &'a str,
    units: &'a [Entity],
    /// The unit a change is about on this side.
    at: fn(&EntityChange) -> Option<usize>,
    /// Where each line of base is on this side (see [`kept_lines`]).
    kept: Vec<Option<usize>>,
}

impl Side<'_> {
    fn unit_text(&self, unit: usize) -> Option<&str> {
        self.text.get(self.units.get(unit)?.span.clone())
    }

    /// Whether the other side has the unit `unit` with the same text. Both
    /// left the line then (a doc comment, say), though the line diff pairs it
    /// on one side only.
    fn agrees(&self, other: &Side, changes: &[EntityChange], unit: usize) -> bool {
        let change = changes.iter().find(|c| (self.at)(c) == Some(unit));
        let theirs = change.and_then(other.at).and_then(|i| other.unit_text(i));
        theirs.is_some() && theirs == self.unit_text(unit)
    }

    /// Whether the line at byte `left`, in the unit `unit`, can be what is left
    /// of a definition next to that unit:
    ///
    /// - in a unit base has too, it is before or after everything the unit
    ///   kept from base: a line in between is that unit's own new code;
    /// - a new unit has no code but such leftovers, unless it is loose code.
    ///   `relocated` tells whether a new definition is the lost one renamed.
    fn holds(
        &self,
        changes: &[EntityChange],
        (base, base_text): (&[Entity], &str),
        unit: usize,
        left: usize,
        alg: line::DiffAlgorithm,
    ) -> bool {
        let Some(change) = changes.iter().find(|c| (self.at)(c) == Some(unit)) else {
            return false;
        };
        let Some(span) = self.units.get(unit).map(|e| e.span.clone()) else {
            return false;
        };
        let Some(now) = self.text.get(span.clone()) else {
            return false;
        };
        let was = change.base.and_then(|i| base.get(i));
        if let Some(was) = was.and_then(|e| base_text.get(e.span.clone())) {
            let own = was.split_inclusive('\n').zip(kept_lines(was, now, alg));
            let own = own.filter(|(l, _)| !l.trim().is_empty());
            let own: Vec<usize> = own.filter_map(|(_, at)| Some(span.start + at?)).collect();
            return own.iter().all(|&at| at < left) || own.iter().all(|&at| at > left);
        }
        let mut at = span.start;
        change.kind == EntityKind::Interstitial
            || now.split_inclusive('\n').all(|l| {
                let start = at;
                at += l.len();
                code_line(l).is_none() || self.kept.contains(&Some(start))
            })
    }
}

/// For each line of `base`, the byte offset in `side` where the line diff has
/// it unchanged.
fn kept_lines(base: &str, side: &str, alg: line::DiffAlgorithm) -> Vec<Option<usize>> {
    let mut starts = vec![0];
    let mut end = 0;
    for l in side.split_inclusive('\n') {
        end += l.len();
        starts.push(end);
    }
    let len = base.split_inclusive('\n').count();
    let mut kept = vec![None; len];
    let (mut a, mut b) = (0, 0);
    let last = (len..len, 0..0);
    for (was, now) in line::diff_ranges(base, side, alg).into_iter().chain([last]) {
        let same = kept.iter_mut().take(was.start).skip(a);
        for (at, start) in same.zip(starts.iter().skip(b)) {
            *at = Some(*start);
        }
        (a, b) = (was.end, now.end);
    }
    kept
}
