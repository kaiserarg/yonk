//! A Rust `impl` whose lifetimes one side renamed: `impl<'cfg> Source<'cfg>`
//! became `impl<'gctx> Source<'gctx>`.
//!
//! The name of an `impl` is its type, lifetimes included, so the two have
//! different keys. Its one-line header is no evidence for a rename either, and
//! the `impl` read as deleted by one side and added by it under another name:
//! an edit of any of its methods on the other side then conflicted. But the
//! name of a lifetime means nothing outside the `impl`, so it is the same one,
//! and its members pair by name as they do in an `impl` that kept its name.

use super::{in_class, Sources};
use crate::{Entity, EntityKind};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// For ours and theirs: the `impl`s it renamed the lifetimes of and their
/// members, as indices in base and in the side.
///
/// Only where there is no doubt which `impl` it is, and the other side kept its
/// name and wrote neither the old nor the new name of the lifetime in a line of
/// its own in it: the old one isn't declared there any more, and the new one
/// could be declared twice. There the change conflicts with the rename.
pub(super) fn pairs(units: [&[Entity]; 3], src: Sources) -> [Vec<(usize, usize)>; 2] {
    let [base, ours, theirs] = units;
    if !base.iter().any(has_lifetime) {
        return Default::default();
    }
    [
        side_pairs([base, ours, theirs], [src.base, src.theirs]),
        side_pairs([base, theirs, ours], [src.base, src.ours]),
    ]
}

/// [`pairs`] for one side; the texts are base's and the other side's.
fn side_pairs(
    [base, side, other]: [&[Entity]; 3],
    [base_src, other_src]: [&str; 2],
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (b, was) in base.iter().enumerate().filter(|(_, e)| has_lifetime(e)) {
        let (shape, old) = shape(&was.name);
        let (Some((s, new)), Some((o, _)), Some(_)) =
            (only(side, &shape), only(other, &shape), only(base, &shape))
        else {
            continue;
        };
        let is = &side[s];
        if is.name == was.name || other[o].name != was.name {
            continue;
        }
        let renamed = || old.iter().zip(&new).filter(|(a, b)| a != b);
        // Two lifetimes that swapped names, or one that took another's.
        if renamed().any(|(_, new)| old.contains(new)) {
            continue;
        }
        let names: HashSet<&str> = renamed().flat_map(|(a, b)| [*a, *b]).collect();
        let was_text = base_src.get(block(base, b, base_src)).unwrap_or("");
        let other_text = other_src.get(block(other, o, other_src)).unwrap_or("");
        if writes(was_text, other_text, &names) {
            continue;
        }
        out.push((b, s));
        let members: HashMap<(EntityKind, &str), usize> = side
            .iter()
            .enumerate()
            .filter(|(i, e)| *i != s && in_class(e, is))
            .map(|(i, e)| ((e.kind, &e.name[is.name.len()..]), i))
            .collect();
        out.extend(base.iter().enumerate().filter_map(|(i, e)| {
            let member = i != b && e.kind != EntityKind::Interstitial && in_class(e, was);
            let key = (e.kind, member.then(|| &e.name[was.name.len()..])?);
            Some((i, *members.get(&key)?))
        }));
    }
    out
}

fn has_lifetime(e: &Entity) -> bool {
    e.kind == EntityKind::Class && e.name.contains('\'') && !shape(&e.name).1.is_empty()
}

/// The one `impl` of `units` whose name has this [`shape`], and its lifetimes.
fn only<'a>(units: &'a [Entity], of: &str) -> Option<(usize, Vec<&'a str>)> {
    let mut found = units.iter().enumerate().filter_map(|(i, e)| {
        let (shape, lifetimes) = has_lifetime(e).then(|| shape(&e.name))?;
        (shape == of).then_some((i, lifetimes))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The name of an `impl` with a number for each lifetime that has a name of its
/// own, and those lifetimes in the order of their numbers.
fn shape(name: &str) -> (String, Vec<&str>) {
    let (mut out, mut names, mut at) = (String::with_capacity(name.len()), Vec::new(), 0);
    for span in lifetimes(name) {
        let lifetime = &name[span.clone()];
        if matches!(lifetime, "'static" | "'_") {
            continue;
        }
        let n = names.iter().position(|l| *l == lifetime);
        let n = n.unwrap_or_else(|| {
            names.push(lifetime);
            names.len() - 1
        });
        out.push_str(&name[at..span.start]);
        out.push_str(&format!("'{n}"));
        at = span.end;
    }
    out.push_str(&name[at..]);
    (out, names)
}

/// Where `code` has a lifetime, or a loop label: `'` and a name, with no `'`
/// behind it as a character has.
fn lifetimes(code: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    code.match_indices('\'').filter_map(|(start, _)| {
        let rest = &code[start + 1..];
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let name = !rest.starts_with(|c: char| c.is_ascii_digit());
        (end > 0 && name && !rest[end..].starts_with('\'')).then(|| start..start + 1 + end)
    })
}

/// The text of the class `units[i]`, up to the next entity that isn't in it:
/// what stands between and below its members too.
fn block(units: &[Entity], i: usize, src: &str) -> Range<usize> {
    let class = &units[i];
    let next = units[i + 1..]
        .iter()
        .find(|e| e.kind != EntityKind::Interstitial && !in_class(e, class));
    class.span.start..next.map_or(src.len(), |e| e.span.start)
}

/// Whether a line with one of the lifetimes `names` occurs more often in `is`
/// than in `was`.
fn writes(was: &str, is: &str, names: &HashSet<&str>) -> bool {
    let named = |line: &&str| lifetimes(line).any(|l| names.contains(&line[l]));
    let mut known: HashMap<&str, usize> = HashMap::new();
    for line in was.lines().map(str::trim).filter(named) {
        *known.entry(line).or_default() += 1;
    }
    is.lines().map(str::trim).filter(named).any(|line| {
        let left = known.get_mut(line).filter(|n| **n > 0);
        left.map(|n| *n -= 1).is_none()
    })
}
