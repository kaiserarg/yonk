//! Code of base that one side left behind in the unit before it.
//!
//! Loose top-level code is folded into the unit before it. When a side deletes
//! that unit, the code it leaves behind ends the unit before the deleted one.
//! What the other side added between the two then goes after that whole unit,
//! so after code that stands below it in the version it comes from:
//!
//! ```py
//! call2()
//!
//! K = 1  # theirs added this line
//!
//! def f(): ...  # ours deleted this function
//!
//! call4()  # the end of `call2()`'s unit in ours: must stay below `K = 1`
//! ```
//!
//! The merge writes such code where the deleted unit was. Where it can't tell
//! which code that is, its clean result is not trusted.

use std::collections::HashMap;
use std::ops::Range;

use super::{code_line, text_of, SideUnits, CLASS_END, HEADER, TRAILER};
use crate::matching::EntityChange;
use crate::validate::closer_only;
use crate::Entity;

/// The code left behind that must move. Indices are into the changes.
#[derive(Default)]
pub(super) struct LeftBehind<'a> {
    /// A deleted unit, and the code to write in its place.
    pub(super) placed: HashMap<usize, &'a str>,
    /// A unit that holds such code at its end, and its text on that side
    /// without it: ours' (`true`) or theirs'.
    pub(super) cut: HashMap<usize, (bool, &'a str)>,
    /// Some such code could not be told apart: a clean merge may be wrong.
    pub(super) doubt: bool,
}

/// A version without a definition is one [`TRAILER`] unit. When one side deleted
/// every definition below base's header and left code from below one of them
/// (`cores`: where base's are), that unit is the header, with that code at its
/// end. Without such code [`find`] has nothing to place or to doubt, so the
/// unit keeps its name.
pub(super) fn name_header(
    (base, base_text, cores): (&[Entity], &str, &[Range<usize>]),
    (ours, ours_text): (&mut [Entity], &str),
    (theirs, theirs_text): (&mut [Entity], &str),
) {
    let alone = |v: &[Entity]| matches!(v, [e] if e.name == TRAILER);
    let Some(header) = base.first().filter(|e| e.name == HEADER) else {
        return;
    };
    let (units, text) = match (alone(ours), alone(theirs)) {
        (true, false) => (ours, ours_text),
        (false, true) => (theirs, theirs_text),
        _ => return,
    };
    let above = base_text.get(header.span.clone()).unwrap_or("");
    let mut at = 0;
    let left = base_text.split_inclusive('\n').any(|line| {
        let start = at;
        at += line.len();
        let below = start >= header.span.end && !cores.iter().any(|r| r.contains(&start));
        below
            && top_level(line)
            && telling(line).is_some_and(|l| {
                let has = |text: &str| text.lines().any(|m| m.trim() == l);
                has(text) && !has(above)
            })
    });
    if left {
        HEADER.clone_into(&mut units[0].name);
    }
}

/// Find it on both sides. With `place` unset (a side moved code), nothing is
/// placed and any such code is a doubt.
pub(super) fn find<'a>(
    changes: &[EntityChange],
    base: SideUnits<'a>,
    ours: SideUnits<'a>,
    theirs: SideUnits<'a>,
    place: bool,
) -> LeftBehind<'a> {
    let mut found = LeftBehind::default();
    // The changes of base's units, in base's order.
    let mut old: Vec<usize> = (0..changes.len())
        .filter(|&i| changes[i].base.is_some())
        .collect();
    old.sort_unstable_by_key(|&i| changes[i].base);
    for (is_ours, side, other) in [(true, ours, theirs), (false, theirs, ours)] {
        let mut at = 0;
        while let Some(&kept) = old.get(at) {
            at += 1;
            if (side.3)(&changes[kept]).is_none() {
                continue;
            }
            // The units the side deleted right after one it kept.
            let gone = old[at..]
                .iter()
                .take_while(|&&i| (side.3)(&changes[i]).is_none())
                .count();
            if gone > 0 {
                let gone = &old[at..at + gone];
                let run = Run {
                    kept,
                    gone,
                    is_ours,
                };
                run.check(&mut found, changes, [base, side, other], place);
            }
            at += gone;
        }
    }
    found
}

/// A unit one side kept (ours with `is_ours`) and those it deleted after it.
struct Run<'r> {
    kept: usize,
    gone: &'r [usize],
    is_ours: bool,
}

impl Run<'_> {
    fn check<'a>(
        &self,
        found: &mut LeftBehind<'a>,
        changes: &[EntityChange],
        [base, side, other]: [SideUnits<'a>; 3],
        place: bool,
    ) {
        let kept = &changes[self.kept];
        // Without the unit in the other version, its change is a conflict.
        let (Some(was), Some(now), Some(from)) = (kept.base, (side.3)(kept), (other.3)(kept))
        else {
            return;
        };
        let (Some(was), Some(code), Some((_, text))) =
            (loose(base, was), loose(side, now), text_of(side, now))
        else {
            return;
        };
        // Any new code counts: it can be the side's edit of what was there.
        let count = |code: &str, line: &str| code.lines().filter(|l| l.trim() == line).count();
        let grew = |code: &str| {
            let mut lines = code.lines().filter_map(telling);
            lines.any(|l| count(code, l) > count(was, l))
        };
        if !grew(code) {
            return;
        }
        // Where the other side's first addition there is: loose code at the
        // end of the unit itself, or a unit above a deleted one.
        let last = self
            .gone
            .iter()
            .filter_map(|&i| (other.3)(&changes[i]))
            .max();
        let first_added = match loose(other, from) {
            Some(code) if grew(code) => Some(from),
            _ => changes
                .iter()
                .filter(|c| c.base.is_none() && (side.3)(c).is_none())
                .filter_map(other.3)
                .filter(|&i| i > from && Some(i) < last)
                .min(),
        };
        let Some(first_added) = first_added else {
            return;
        };
        // The deleted units below it, and the loose code base has after each.
        let gone: Vec<(usize, &str)> = self
            .gone
            .iter()
            .filter(|&&i| (other.3)(&changes[i]).is_some_and(|at| at > first_added))
            .filter_map(|&i| Some((i, loose(base, changes[i].base?)?)))
            .filter(|(_, code)| code.lines().any(|l| telling(l).is_some()))
            .collect();
        if gone.is_empty() {
            return;
        }
        // Only where the side left all of it as it was, and the other side did
        // not touch the deleted units.
        let whole = || {
            let mut left = (text, code);
            let mut placed = Vec::new();
            for &(i, code) in gone.iter().rev() {
                left = (left.0.strip_suffix(code)?, left.1.strip_suffix(code)?);
                placed.push((i, code));
            }
            let untouched = gone.iter().all(|&(i, code)| {
                let text = |u: SideUnits<'a>| text_of(u, (u.3)(&changes[i])?).map(|(_, t)| t);
                top_level(code) && text(base) == text(other)
            });
            // In the other side's layout, what this side added after the kept
            // unit can come before the code.
            let end = gone.last().map_or(0, |&(i, _)| i);
            let own = changes[self.kept..end.max(self.kept)]
                .iter()
                .any(|c| c.base.is_none() && (side.3)(c).is_some());
            let clear = place && untouched && !own && !found.cut.contains_key(&self.kept);
            clear.then_some((left.0, placed))
        };
        match whole() {
            Some((text, placed)) => {
                found.cut.insert(self.kept, (self.is_ours, text));
                found.placed.extend(placed);
            }
            None => found.doubt = true,
        }
    }
}

/// Whether loose code is at the top level of the file, by its first line.
fn top_level(code: &str) -> bool {
    let first = code.lines().find(|l| !l.trim().is_empty());
    first.is_some_and(|l| !l.starts_with([' ', '\t', '}', ')', ']']))
}

/// The loose code at the end of unit `i`, from the line after its definition:
/// all of a unit without one. What else is on the definition's last line counts
/// too. `None` when the definition ends past the unit.
fn loose<'a>(side: SideUnits<'a>, i: usize) -> Option<&'a str> {
    let (unit, text) = text_of(side, i)?;
    let first = side.2.partition_point(|r| r.start < unit.span.start);
    let end = side.2[first..]
        .iter()
        .take_while(|r| r.start < unit.span.end)
        .map(|r| r.end)
        .max();
    let Some(end) = end else {
        // After a class: without the class's own closer.
        let after = text.split_once('\n').filter(|(line, _)| {
            unit.name.starts_with(CLASS_END) && closer_only(line) && !line.trim().is_empty()
        });
        return Some(after.map_or(text, |(_, code)| code));
    };
    let rest = side.1.get(end..unit.span.end)?;
    let code = match end > 0 && side.1.as_bytes()[end - 1] == b'\n' {
        true => rest,
        false => rest.split_once('\n').map_or(
            "",
            |(line, code)| {
                if line.trim().is_empty() {
                    code
                } else {
                    rest
                }
            },
        ),
    };
    Some(code)
}

/// A trimmed line that says something about which code it is.
fn telling(line: &str) -> Option<&str> {
    code_line(line).filter(|l| l.contains(|c: char| c.is_alphanumeric()))
}
