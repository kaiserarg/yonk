//! A definition that one side added and that a clean merge has in another
//! class than that side.
//!
//! Git's line merge places an added method by the lines around it. When the
//! other side adds a class that ends in the same lines, or deletes the class
//! that came next, those lines can be another class's: the method lands
//! there, whole and once, so nothing that counts code can tell.

use super::family;
use crate::entity::{Entity, EntityKind};
use crate::language::Language;
use crate::matching::Sources;
use crate::parse::{split_member, Parsed};
use std::collections::{HashMap, HashSet};

/// The units of a version and its text.
type Version<'a> = (&'a [Entity], &'a str);

/// How often each definition is in a version, by its scoped name.
type Names<'a> = HashMap<&'a str, usize>;

fn is_definition(e: &Entity) -> bool {
    matches!(
        e.kind,
        EntityKind::Function | EntityKind::Class | EntityKind::Method | EntityKind::Type
    )
}

fn names(units: &[Entity]) -> Names<'_> {
    let mut names = Names::new();
    for e in units.iter().filter(|e| is_definition(e)) {
        *names.entry(family(&e.name)).or_default() += 1;
    }
    names
}

/// The container of a definition, `""` at the top level, and its name there.
fn parts(name: &str) -> (&str, &str) {
    split_member(name).unwrap_or(("", name))
}

/// What `container` holds itself: each name with its code.
fn members<'a>((units, src): Version<'a>, container: &str) -> HashMap<&'a str, &'a str> {
    let inside = units.iter().filter(|e| is_definition(e)).filter_map(|e| {
        let (scope, own) = parts(family(&e.name));
        (scope == container).then(|| Some((own, src.get(e.span.clone())?.trim())))
    });
    inside.flatten().collect()
}

/// Whether a side took the members `left` of a container along to `now`: it
/// has every one of them, or one as it was.
fn followed(left: &HashMap<&str, &str>, now: &HashMap<&str, &str>) -> bool {
    left.keys().all(|name| now.contains_key(name))
        || left.iter().any(|(name, code)| now.get(name) == Some(code))
}

/// Whether `merged`, a clean text, lacks a definition that only one side
/// added and has one of that name in another place, where no version accounts
/// for it. That is right only where the other side took the members of its
/// container there ([`followed`]): it renamed the container, and may have given
/// the old name to a new one.
pub(super) fn strayed(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let [pb, po, pt] = parses.map(|p| p.entities.as_slice());
    let versions = [(pb, src.base), (po, src.ours), (pt, src.theirs)];
    let [base, ours, theirs] = versions.map(|v| names(v.0));
    // Git puts an addition between the lines that were around it, so only the
    // other side's own definitions, added or deleted, can come between.
    let mut added: Vec<(&str, Version)> = Vec::new();
    for (side, other, version) in [(&ours, &theirs, versions[2]), (&theirs, &ours, versions[1])] {
        if *other != base {
            let new = side.keys().copied();
            let new = new.filter(|n| !base.contains_key(n) && !other.contains_key(n));
            added.extend(new.map(|n| (n, version)));
        }
    }
    // Most merges end here, without a parse of the result.
    if added.is_empty() {
        return false;
    }
    let Ok(result) = crate::parse::parse_entities(lang, merged) else {
        return false;
    };
    let result = names(&result);
    added.retain(|(n, _)| !result.contains_key(n));
    if added.is_empty() {
        return false;
    }
    let scopes: HashSet<&str> = result.keys().flat_map(|n| [*n, parts(n).0]).collect();
    added.into_iter().any(|(name, other)| {
        let (scope, own) = parts(name);
        let here = scope.is_empty() || scopes.contains(scope);
        let mut left = members(versions[0], scope);
        let stays = members(other, scope);
        let had = left.len();
        left.retain(|name, _| !stays.contains_key(name));
        // One that kept half of its members is still the same container.
        let same = here && (scope.is_empty() || left.len() * 2 <= had);
        result.iter().any(|(at, n)| {
            let (place, found) = parts(at);
            let known = [&base, &ours, &theirs].map(|v| v.get(at).copied().unwrap_or(0));
            found == own
                && known.iter().all(|k| k < n)
                // One that was empty and is gone has nothing to tell.
                && (same || !followed(&left, &members(other, place)))
        })
    })
}
