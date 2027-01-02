//! Definitions that one side renamed and the matcher read as a deleted one
//! and a new one.
//!
//! A definition's unit also holds the statements after it, so a constant of
//! one line that is renamed while a call is added below it looks like another
//! one. The merge then takes the delete and the addition, and what the other
//! side did with the old definition is gone: it may have moved it. The old and
//! the new first line are one line to [`super::kept_order`], which looks for
//! such a move in the result.

use super::{nameless_code, short_name};
use crate::matching::{similarity, EntityChange, Sources};
use crate::{Entity, EntityKind};
use std::ops::Range;

/// How much of the code must be the same, as for a definition that moved
/// (see `carries` and `resembles` in the parent module).
const ALIKE: f64 = 0.6;

/// The first line of a definition's own code, whole, and that code.
type Code<'a> = (&'a str, &'a str);

/// The first line in base, and on the side that renamed it, of each definition
/// that one side has under another name between the same neighbours, while the
/// other side still has the old one. `cores` holds the spans of each version's
/// definitions without the code folded into their units.
pub(super) fn find<'a>(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources<'a>,
    cores: &[Vec<Range<usize>>; 3],
) -> Vec<[&'a str; 2]> {
    let texts = [src.base, src.ours, src.theirs];
    let code = |v: usize, i: usize| -> Option<Code<'a>> {
        let (unit, text) = (units[v].get(i)?, texts[v]);
        let first = cores[v].partition_point(|c| c.start < unit.span.start);
        let core = cores[v].get(first).filter(|c| c.end <= unit.span.end)?;
        let start = text.get(..core.start)?.rfind('\n').map_or(0, |n| n + 1);
        let line = text.get(start..)?.lines().next()?.trim_end();
        Some((line, text.get(core.clone())?))
    };
    let defines = |v: usize, i: usize| {
        let unit = units[v].get(i);
        unit.filter(|e| {
            !matches!(
                e.kind,
                EntityKind::Interstitial | EntityKind::Statement | EntityKind::Import
            )
        })
    };
    let mut out = Vec::new();
    let sides: [fn(&EntityChange) -> Option<usize>; 2] = [|c| c.ours.index, |c| c.theirs.index];
    for v in [1, 2] {
        let (here, there) = (sides[v - 1], sides[2 - v]);
        let lost: Vec<usize> = changes
            .iter()
            .filter(|c| here(c).is_none() && there(c).is_some())
            .filter_map(|c| c.base)
            .collect();
        // Nearly every merge: nothing was deleted.
        if lost.is_empty() {
            continue;
        }
        // What each unit of this side is in base, in this side's order.
        let mut was = vec![None; units[v].len()];
        for c in changes {
            if let Some(slot) = here(c).and_then(|i| was.get_mut(i)) {
                *slot = c.base;
            }
        }
        for c in changes
            .iter()
            .filter(|c| c.base.is_none() && there(c).is_none())
        {
            let Some((i, new)) = here(c).and_then(|i| Some((i, defines(v, i)?))) else {
                continue;
            };
            let before = was[..i].iter().rev().find_map(|b| *b);
            let after = was[i..].iter().find_map(|b| *b);
            for &b in &lost {
                let between = before.map_or(true, |x| x < b) && after.map_or(true, |x| b < x);
                let Some(old) = defines(0, b).filter(|e| between && e.kind == new.kind) else {
                    continue;
                };
                if let (Some(was), Some(is)) = (code(0, b), code(v, i)) {
                    if was.0 != is.0 && renamed((old, was.1), (new, is.1)) {
                        out.push([was.0, is.0]);
                    }
                }
            }
        }
    }
    out
}

/// Whether two definitions have the same code but for their names, or most of
/// it. Of one line, all of it must be the same.
fn renamed((a, a_text): (&Entity, &str), (b, b_text): (&Entity, &str)) -> bool {
    let code = |e: &Entity, text| nameless_code(text, short_name(&e.name)).map(|l| l.join("\n"));
    let (Some(a), Some(b)) = (code(a, a_text), code(b, b_text)) else {
        return false;
    };
    similarity(&a, &b, ALIKE) >= ALIKE
}
