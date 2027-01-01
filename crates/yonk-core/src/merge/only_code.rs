//! A side left with loose code only, because it deleted every definition.
//! With nothing to fold that code into, [`units_with_ends`] makes all of it
//! the [`TRAILER`], while the same code leads base as its [`HEADER`]. The two
//! then didn't pair: the merge read the header as deleted and the trailer as
//! new, and wrote the code below a definition that the other side had added
//! after it.
//!
//! [`units_with_ends`]: super::units_with_ends
use super::{returned, Parsed, Sources, CLASS_END, HEADER, TRAILER};
use crate::validate::LooseLine;
use crate::{Entity, EntityKind};
use std::collections::{HashMap, HashSet};

/// How often each line with code, trimmed, stands in a piece of a file.
type Lines<'a> = HashMap<&'a str, i64>;

/// A version's entities and its text.
type Version<'a> = (&'a [Entity], &'a str);

fn is(e: &Entity, name: &str) -> bool {
    e.kind == EntityKind::Interstitial && e.name == name
}

/// Whether a line has more than closers and blanks.
pub(super) fn code(line: &str) -> bool {
    line.contains(|c: char| !c.is_whitespace() && !"{}()[];,".contains(c))
}

fn lines(text: &str) -> Lines<'_> {
    let mut out = Lines::new();
    for line in text.lines().map(str::trim).filter(|l| code(l)) {
        *out.entry(line).or_insert(0) += 1;
    }
    out
}

/// Whether `left` has code of `part`, and none of `others` beyond that.
fn comes_from(left: &Lines, part: &Lines, others: [&Lines; 2]) -> bool {
    left.keys().any(|l| part.contains_key(l))
        && !left.iter().any(|(l, n)| {
            *n > part.get(l).copied().unwrap_or(0) && others.iter().any(|o| o.contains_key(l))
        })
}

/// Make the one unit of a side (its units and its text) that has no definition
/// left the header, when it is the code of base's header. Without a header in
/// base the code stood below a definition there, and it stays the trailer. So
/// does the code of base's trailer, under the name it has there, and closers
/// alone, which are never a header.
///
/// Code from more than one place in base (`base_loose`, its lines outside every
/// definition) stays the trailer too: [`reordered`] then checks the result.
/// That can't place lines base doesn't have. Returns whether the place of such
/// lines is unclear while the other side added a definition, which may belong
/// between two of them: the units can't be trusted then.
///
/// Where one side took code out of a definition that the other side deleted
/// (see [`took`]), the unit stays as it is: paired, it would no longer
/// conflict, and the deleted code would be back in silence.
pub(super) fn as_header(
    parses: [&Parsed; 3],
    src: Sources,
    base: &[Entity],
    base_loose: &HashMap<LooseLine<'_>, i64>,
    sides: [&mut Vec<Entity>; 2],
) -> bool {
    // Nearly every merge: both sides still have definitions.
    if sides.iter().all(|side| side.len() != 1) {
        return false;
    }
    let base_text = src.base;
    let part = |e: &Entity| lines(base_text.get(e.span.clone()).unwrap_or(""));
    let Some(header) = base.first().filter(|e| is(e, HEADER)).map(part) else {
        return false;
    };
    // After a class, the trailer can be the unit that closes it.
    let last = base.last().filter(|e| {
        e.kind == EntityKind::Interstitial && (e.name == TRAILER || e.name.starts_with(CLASS_END))
    });
    let trailer = last.map(part).unwrap_or_default();
    // The loose code between two definitions, folded into their units.
    let mut between = Lines::new();
    for ((_, line), n) in base_loose.iter().filter(|((_, l), _)| code(l)) {
        *between.entry(line).or_insert(0) += n;
    }
    for (line, n) in header.iter().chain(&trailer) {
        *between.entry(line).or_insert(0) -= n;
    }
    between.retain(|_, n| *n > 0);

    let known: HashSet<_> = base.iter().map(Entity::key).collect();
    let [ours, theirs] = sides;
    let adds = [&*theirs, &*ours].map(|other| {
        other
            .iter()
            .any(|e| e.kind != EntityKind::Interstitial && !known.contains(&e.key()))
    });
    let [pb, po, pt] = parses.map(|p| &p.entities[..]);
    let mut unplaced = false;
    let [base_version, ours_version, theirs_version] =
        [(pb, src.base), (po, src.ours), (pt, src.theirs)];
    for ((side, now, other), adds) in [
        (ours, ours_version, theirs_version),
        (theirs, theirs_version, ours_version),
    ]
    .into_iter()
    .zip(adds)
    {
        let [e] = side.as_mut_slice() else { continue };
        let (left, text) = (lines(now.1), now.1);
        if !is(e, TRAILER) || left.is_empty() {
            continue;
        }
        if took(base_version, other, now) || took(base_version, now, other) {
            continue;
        }
        let in_header = (trailer.is_empty() && between.is_empty())
            || comes_from(&left, &header, [&between, &trailer]);
        let in_trailer = comes_from(&left, &trailer, [&header, &between]);
        // Lines base doesn't have, from the edge next to the definitions on:
        // more than an edit of this part explains can be what the side made
        // of the code across the definitions.
        let known = |l: &str| {
            [&header, &between, &trailer]
                .iter()
                .any(|p| p.contains_key(l))
        };
        let edge = |l: &&str| !known(l);
        let code_lines = || text.lines().map(str::trim).filter(|l| code(l));
        let gone = |part: &Lines| part.keys().filter(|l| !left.contains_key(*l)).count();
        let unclear = if in_header == in_trailer {
            !left.keys().all(|l| known(l))
        } else if in_header {
            HEADER.clone_into(&mut e.name);
            !trailer.is_empty() && code_lines().rev().take_while(edge).count() > gone(&header)
        } else {
            if let Some(last) = last {
                last.name.clone_into(&mut e.name);
            }
            code_lines().take_while(edge).count() > gone(&trailer)
        };
        unplaced |= adds && unclear;
    }
    unplaced
}

/// Whether `side` took code out of a definition of `base` that the `other`
/// side deleted: it has a line outside that definition (in a new one, in
/// another one that didn't have it, or in loose code that has it more often
/// than base's) which the other side's version of the definition lost. A line
/// of a bare keyword (`pass`) is in too much unrelated code to say anything.
fn took(base: Version, side: Version, other: Version) -> bool {
    let [held, now, kept] = [base, side, other].map(|(e, text)| definitions(e, text));
    let none = Lines::new();
    let count = |lines: &Lines, l: &str| lines.get(l).copied().unwrap_or(0);
    let lost = |l: &str| {
        returned::telling(l)
            && held
                .iter()
                .any(|(key, was)| count(was, l) > count(kept.get(key).unwrap_or(&none), l))
    };
    let more = |now: &Lines, was: &Lines| now.iter().any(|(l, n)| *n > count(was, l) && lost(l));
    now.iter()
        .any(|(key, now)| more(now, held.get(key).unwrap_or(&none)))
        || more(&loose(side.0, side.1), &loose(base.0, base.1))
}

/// The lines with code of each definition; those of one key (overloads) pool.
fn definitions<'a>(
    entities: &'a [Entity],
    text: &'a str,
) -> HashMap<(EntityKind, &'a str), Lines<'a>> {
    let mut out: HashMap<_, Lines> = HashMap::new();
    for e in entities
        .iter()
        .filter(|e| e.kind != EntityKind::Interstitial)
    {
        let held = out.entry(e.key()).or_default();
        for (line, n) in lines(text.get(e.span.clone()).unwrap_or("")) {
            *held.entry(line).or_insert(0) += n;
        }
    }
    out
}

/// Whether a merge `result` has a definition that one side added on the wrong
/// side of a line of loose code, where the other side has loose code only: its
/// one unit doesn't say where the deleted definitions stood in it.
pub(super) fn reordered(
    parses: [&Parsed; 3],
    src: Sources,
    result: &[Entity],
    result_text: &str,
) -> bool {
    let [base, ours, theirs] = parses.map(|p| &p.entities[..]);
    let only_code = |v: &[Entity]| v.iter().all(|e| e.kind == EntityKind::Interstitial);
    [(ours, theirs, src.theirs), (theirs, ours, src.ours)]
        .into_iter()
        .filter(|(side, other, _)| only_code(side) && !only_code(other))
        .any(|(_, other, text)| {
            let known: HashSet<_> = base.iter().map(Entity::key).collect();
            let all = loose(other, text);
            let added = other
                .iter()
                .enumerate()
                .filter(|(_, e)| e.kind != EntityKind::Interstitial && !known.contains(&e.key()));
            added.into_iter().any(|(i, e)| {
                let Some(at) = result.iter().position(|r| r.key() == e.key()) else {
                    return false;
                };
                let (above, below) = (loose(&other[..i], text), loose(&other[i..], text));
                let more = |found: Lines, side: &Lines| {
                    found
                        .iter()
                        .any(|(l, n)| all.contains_key(l) && *n > side.get(l).copied().unwrap_or(0))
                };
                more(loose(&result[..at], result_text), &above)
                    || more(loose(&result[at..], result_text), &below)
            })
        })
}

/// The lines with code outside every definition.
fn loose<'a>(entities: &[Entity], text: &'a str) -> Lines<'a> {
    let mut out = Lines::new();
    for e in entities
        .iter()
        .filter(|e| e.kind == EntityKind::Interstitial)
    {
        for (line, n) in lines(text.get(e.span.clone()).unwrap_or("")) {
            *out.entry(line).or_insert(0) += n;
        }
    }
    out
}
