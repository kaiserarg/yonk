//! A definition that a side moved into another container (a method into
//! another class, a function into a block) while both sides moved code.
//!
//! The merge lays its units out in one side's order. When both sides moved
//! units, the other side's order is lost. Among the members of one class that
//! order means nothing, but a unit that this side moved to another class would
//! silently stay where it was: a clean merge without the move.

use super::{family, unit_scope, EntityChange};
use crate::entity::{Entity, EntityKind};
use crate::parse::BLOCK_SEP;
use std::collections::HashMap;

/// The container of a unit, the same value in every version.
#[derive(PartialEq)]
enum Container<'a> {
    /// The change that holds the container: a side may have renamed it.
    Unit(usize),
    /// The name of one that is no unit of its own, `""` at the top level.
    Name(&'a str),
}

/// Where a unit is in one version, and its name there.
#[derive(PartialEq)]
struct Place<'a> {
    container: Container<'a>,
    own: &'a str,
}

/// One version of the file: its units and which change holds each name.
struct Version<'a> {
    units: &'a [Entity],
    index: fn(&EntityChange) -> Option<usize>,
    by_name: HashMap<&'a str, usize>,
}

impl<'a> Version<'a> {
    fn new(
        changes: &[EntityChange],
        units: &'a [Entity],
        index: fn(&EntityChange) -> Option<usize>,
    ) -> Self {
        let by_name = changes
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind != EntityKind::Interstitial)
            .filter_map(|(at, c)| Some((family(&units.get(index(c)?)?.name), at)))
            .collect();
        Version {
            units,
            index,
            by_name,
        }
    }

    /// The name of `c`'s unit here, without the number of a repeated one.
    fn name(&self, c: &EntityChange) -> Option<&'a str> {
        Some(family(&self.units.get((self.index)(c)?)?.name))
    }

    fn place(&self, c: &EntityChange) -> Option<Place<'a>> {
        let name = self.name(c)?;
        let scope = match unit_scope(name, c.kind, true) {
            "" => name.rsplit_once(BLOCK_SEP).map_or("", |(block, _)| block),
            scope => scope,
        };
        let container = match self.by_name.get(scope) {
            Some(&at) => Container::Unit(at),
            None => Container::Name(scope),
        };
        // Without the dot or slash that follows the scope.
        let own = match scope {
            "" => name,
            _ => name.get(scope.len() + 1..).unwrap_or(name),
        };
        Some(Place { container, own })
    }
}

/// The definitions that the sides moved into another container.
pub(super) struct Moves<'a> {
    /// The sides moved one of them to two containers, or one side moved it
    /// and the other renamed it: no clean merge has both.
    pub(super) rival: bool,
    /// The new name of each definition that a side renamed, with its old one.
    pub(super) renamed: HashMap<&'a str, &'a str>,
}

/// The definitions in all three versions that a side moved into another
/// container, `None` without any. `units` holds the units of base, ours and
/// theirs.
pub(super) fn moves<'a>(changes: &[EntityChange], units: [&'a [Entity]; 3]) -> Option<Moves<'a>> {
    let [b, o, t] = units;
    let versions = [
        Version::new(changes, b, |c| c.base),
        Version::new(changes, o, |c| c.ours.index),
        Version::new(changes, t, |c| c.theirs.index),
    ];
    let mut found = false;
    let mut moves = Moves {
        rival: false,
        renamed: HashMap::new(),
    };
    for c in changes {
        if c.kind == EntityKind::Interstitial {
            continue;
        }
        let [was, ours, theirs] = versions.each_ref().map(|v| v.place(c));
        let Some(was) = was else { continue };
        for (place, version) in [(&ours, &versions[1]), (&theirs, &versions[2])] {
            // A member's own name follows from its container's.
            if place.as_ref().is_some_and(|p| p.own != was.own) {
                if let (Some(new), Some(old)) = (version.name(c), versions[0].name(c)) {
                    moves.renamed.insert(new, old);
                }
            }
        }
        let (Some(ours), Some(theirs)) = (ours, theirs) else {
            continue;
        };
        if ours.container != was.container || theirs.container != was.container {
            found = true;
            moves.rival |= ours != was && theirs != was && ours != theirs;
        }
    }
    found.then_some(moves)
}
