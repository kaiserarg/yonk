//! A definition that one side added changed places with a line of loose code.
//! The other side deleted the definition after that line and added one of its
//! own before it, which then held the line: in the result the line went with
//! its new holder, below the first side's addition.
use super::{only_code, Parsed, Sources};
use crate::{Entity, EntityKind};
use std::collections::HashMap;

fn definition(e: &Entity) -> bool {
    e.kind != EntityKind::Interstitial
}

/// The entity that has each line of loose code, for lines there only once.
fn places<'a>(entities: &[Entity], text: &'a str) -> HashMap<&'a str, usize> {
    let mut out: HashMap<&str, Option<usize>> = HashMap::new();
    for (i, e) in entities.iter().enumerate().filter(|(_, e)| !definition(e)) {
        let lines = text.get(e.span.clone()).unwrap_or("").lines();
        for line in lines.map(str::trim).filter(|l| only_code::code(l)) {
            out.entry(line)
                .and_modify(|at| *at = None)
                .or_insert(Some(i));
        }
    }
    out.into_iter()
        .filter_map(|(l, at)| Some((l, at?)))
        .collect()
}

/// The place of each definition in its version.
fn definitions(entities: &[Entity]) -> HashMap<(EntityKind, &str), usize> {
    let all = entities.iter().enumerate().filter(|(_, e)| definition(e));
    all.map(|(i, e)| (e.key(), i)).collect()
}

/// Whether the merge `result` has a definition one side added above a line of
/// loose code that is above it on that side, or the other way around, while
/// the other side deleted a definition and left that line where it was.
pub(super) fn swapped(
    parses: [&Parsed; 3],
    src: Sources,
    result: &[Entity],
    result_text: &str,
) -> bool {
    let [base, ours, theirs] = parses.map(|p| &p.entities[..]);
    let (base, result) = ((base, src.base), (result, result_text));
    let (ours, theirs) = ((ours, src.ours), (theirs, src.theirs));
    one_way(base, ours, theirs, result) || one_way(base, theirs, ours, result)
}

/// A version's entities and its text.
type Version<'a> = (&'a [Entity], &'a str);

/// [`swapped`] for the additions of `side`.
fn one_way(base: Version, side: Version, other: Version, result: Version) -> bool {
    let (in_base, in_side, in_other) = (
        definitions(base.0),
        definitions(side.0),
        definitions(other.0),
    );
    let mut added = in_side.iter().filter(|(k, _)| !in_base.contains_key(*k));
    // Nearly every merge: the other side deleted no definition.
    if in_base.keys().all(|k| in_other.contains_key(k)) {
        return false;
    }
    let [b, s, o, r] = [base, side, other, result].map(|(entities, text)| places(entities, text));
    // The places of each line that all four have once.
    let lines: Vec<[usize; 4]> = b
        .iter()
        .filter_map(|(l, &b)| Some([b, *s.get(l)?, *o.get(l)?, *r.get(l)?]))
        .collect();
    // What the other side kept: a line that changed places with any of it was
    // moved there, and so may be past the addition too.
    let kept: Vec<(usize, usize)> = in_base
        .iter()
        .filter_map(|(k, &b)| Some((b, *in_other.get(k)?)))
        .chain(lines.iter().map(|l| (l[0], l[2])))
        .collect();
    let moved = |b: usize, o: usize| {
        let past = |&(kb, ko): &(usize, usize)| (kb < b && ko > o) || (kb > b && ko < o);
        kept.iter().any(past)
    };
    let in_result = definitions(result.0);
    added.any(|(k, &i)| {
        in_result.get(k).is_some_and(|&at| {
            let passed = |&[b, s, o, r]: &[usize; 4]| (s < i) != (r < at) && !moved(b, o);
            lines.iter().any(passed)
        })
    })
}
