//! The layout with ours' added top-level definitions before theirs', each
//! with all its members.
//!
//! `insertion_order` puts ours' additions first only within one scope, so a
//! class with members that theirs added stays before a class that ours added
//! at the same place. That is wrong when ours' class took over the loose code
//! after the definition above it, and theirs' class comes after that code:
//!
//! ```ts
//! function f() {} // in all three versions
//!
//! class Ours { m() {} } // added by ours, above the `if`
//!
//! if (x) { y(); } // in the unit of `f` in base and theirs, of `Ours` in ours
//!
//! class Theirs { n() {} } // added by theirs, below the `if`
//! ```

use super::{scope, CLASS_END};
use crate::matching::EntityChange;

/// The order of `changes` with ours' additions first in each run of units
/// that one side added, or `None` when that is the order they are in. A run
/// in which a side goes on with a definition from before it stays as it is.
pub(super) fn order(changes: &[EntityChange], nested: bool) -> Option<Vec<usize>> {
    let added =
        |c: &EntityChange| c.base.is_none() && (c.ours.index.is_some() != c.theirs.index.is_some());
    let mut order: Vec<usize> = Vec::with_capacity(changes.len());
    let mut units = 0..changes.len();
    while let Some(i) = units.next() {
        if !added(&changes[i]) {
            order.push(i);
            continue;
        }
        let mut end = i + 1;
        while changes.get(end).is_some_and(added) {
            end += 1;
        }
        units.start = end;
        let (ours, theirs): (Vec<usize>, Vec<usize>) =
            (i..end).partition(|&u| changes[u].ours.index.is_some());
        let whole = |side: &[usize]| {
            side.first()
                .is_some_and(|&u| starts_definition(&changes[u], nested))
        };
        if whole(&ours) && whole(&theirs) {
            order.extend(ours);
            order.extend(theirs);
        } else {
            order.extend(i..end);
        }
    }
    (!order.iter().copied().eq(0..changes.len())).then_some(order)
}

/// Whether a unit is at top level and is no closer of a class.
fn starts_definition(c: &EntityChange, nested: bool) -> bool {
    scope(c, nested).is_empty() && !c.name.starts_with(CLASS_END)
}
