//! Validation of a clean entity merge before it is written. Owned by bead
//! yonk-slg.3.
//!
//! An entity merge that comes out clean is never trusted as is: `validate`
//! re-parses the result once and rejects it when
//!
//! 1. it no longer parses ([`Rejection::ParseError`]; the inputs all parsed,
//!    or the merge would not have gone entity by entity), or has an error that
//!    the grammar lets pass and no input has, such as a Python `if` with
//!    nothing but a comment in it;
//! 2. code between entities was carried twice or lost, a line no side
//!    touched was lost or rewritten, or a definition left its top-level
//!    block or its class ([`Rejection::MisplacedCode`]);
//! 3. it defines a name more often than either side does
//!    ([`Rejection::DuplicateDefinition`]);
//! 4. the semantic checks ([`crate::checks`]) flag a use of a name that one
//!    side renamed, deleted or stopped importing ([`Rejection::UnresolvedName`]).
//!
//! The caller then falls back to the whole-file line merge (conflicted if it
//! conflicts) and reports the reason as
//! [`FallbackReason::InvalidResult`](crate::merge::FallbackReason::InvalidResult).
//!
//! # Cost
//!
//! The result is parsed once, into entities and a syntax tree; the inputs
//! are not parsed again. Check 4 walks the trees of all four versions (the
//! merge's parses of the inputs, validation's of the result, bead
//! yonk-3kdk), so it only runs when a side deleted or renamed a definition,
//! changed or deleted an import, or changed which private names (`#k`) a
//! class declares: without that, no name can have gone missing. The common
//! merge (edits and additions) pays one parse and one pass over the result's
//! entities.

use crate::checks::privates_ecma::declarations_changed;
use crate::checks::{self, FindingKind};
use crate::matching::{Change, EntityChange, Sources};
use crate::merge::{block_of, emptied_blocks, family, unkey};
#[cfg(test)]
use crate::parse::parse_entities;
use crate::parse::{error_added, parse_with_tree, Parsed};
use crate::{Entity, EntityKind, Language};
use std::collections::HashMap;
use std::hash::Hash;

/// Why validation rejected a clean entity merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rejection {
    /// The merged text has a syntax error the inputs did not have.
    ParseError,
    /// A top-level statement or comment was carried twice or lost, or a
    /// definition landed outside (or inside) the wrong top-level block.
    MisplacedCode,
    /// The merged text defines a name more often than ours or theirs does.
    DuplicateDefinition,
    /// The checks flag a use of a name one side renamed, deleted or stopped
    /// importing ([`FindingKind::BrokenReference`]), or new uses of a name
    /// one side's import bound and the other side now takes from a global.
    UnresolvedName,
}

impl Rejection {
    /// Short, stable label for logs and `yonk bench`.
    pub fn label(self) -> &'static str {
        match self {
            Rejection::ParseError => "parse-error",
            Rejection::MisplacedCode => "misplaced-code",
            Rejection::DuplicateDefinition => "duplicate-definition",
            Rejection::UnresolvedName => "unresolved-name",
        }
    }
}

/// What the merge already knows about its inputs, so validation parses
/// nothing but the result.
pub(crate) struct Inputs<'a> {
    pub lang: Language,
    pub src: Sources<'a>,
    /// [`loose_lines`] of base, ours and theirs.
    pub loose: [&'a HashMap<LooseLine<'a>, i64>; 3],
    /// Base's, ours' and theirs' entities (or units: they carry the same
    /// names).
    pub base: &'a [Entity],
    pub ours: &'a [Entity],
    pub theirs: &'a [Entity],
    /// The match the merge was built from.
    pub changes: &'a [EntityChange],
    /// Base, ours and theirs as the merge parsed them (entities and trees),
    /// so the checks parse only the result (bead yonk-3kdk).
    pub parsed: [&'a Parsed; 3],
}

/// Check a clean merge result. `nested` lists, per emitted unit nested in a
/// top-level block, its block-scoped names on ours and theirs (see
/// [`blocks_kept`]), `top_level` the names of the functions, classes and
/// types emitted outside any block (see [`top_level_kept`]). `members`, when some version has members of members
/// (a Rust method split into its match's arms), lists every emitted member
/// the same way (see [`members_kept`]). On success, returns the result's
/// entities, so the caller's own checks need not parse it again.
pub(crate) fn validate(
    inputs: &Inputs,
    merged: &str,
    nested: &[[Option<String>; 2]],
    top_level: &[[Option<String>; 2]],
    members: Option<&[[Option<String>; 2]]>,
) -> Result<Vec<Entity>, Rejection> {
    let Ok(parsed) = parse_with_tree(inputs.lang, merged) else {
        return Err(Rejection::ParseError);
    };
    if error_added(inputs.lang, inputs.parsed, &parsed) {
        return Err(Rejection::ParseError);
    }
    let result = &parsed.entities;
    let [base, ours, theirs] = inputs.loose;
    // A block the merge took as plain code (`merge::unkey_emptied_blocks`)
    // counts as loose lines in the result too.
    let [pb, po, pt] = inputs.parsed;
    let emptied = emptied_blocks(&[&pb.entities, &po.entities, &pt.entities, result]);
    let loose = if emptied.is_empty() {
        loose_lines(result, merged)
    } else {
        let mut plain = result.clone();
        unkey(&mut plain, &emptied);
        loose_lines(&plain, merged)
    };
    if !loose_lines_conserved(base, ours, theirs, &loose)
        || !loose_edits_kept([base, ours, theirs, &loose])
        || !loose_lines_placed(inputs.src, base, merged)
        || !(untouched_lines_kept(inputs.src, merged) || copies_replaced(inputs, merged))
        || !blocks_kept(nested, result)
        || !top_level_kept(top_level, result)
        || members.is_some_and(|m| !members_kept(m, result))
        || !members_in_scope(inputs, result)
    {
        return Err(Rejection::MisplacedCode);
    }
    if duplicates_added(inputs.lang, inputs.ours, inputs.theirs, result) {
        return Err(Rejection::DuplicateDefinition);
    }
    let removed = removes_names(inputs.changes);
    if (removed || declarations_changed(inputs.lang, inputs.src, inputs.parsed))
        && unresolved_names(inputs, merged, &parsed, !removed)
    {
        return Err(Rejection::UnresolvedName);
    }
    Ok(parsed.entities)
}

fn is_definition(e: &Entity) -> bool {
    !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
}

/// Whether `result` defines some name more often than both `ours` and
/// `theirs` do. Names a language lets a scope repeat (Go's `init`, `_`) don't
/// count. Only names the result repeats are counted on the sides.
fn duplicates_added(lang: Language, ours: &[Entity], theirs: &[Entity], result: &[Entity]) -> bool {
    let mut seen: HashMap<&str, usize> = HashMap::with_capacity(result.len());
    for e in result.iter().filter(|e| is_definition(e)) {
        *seen.entry(family(&e.name)).or_insert(0) += 1;
    }
    let count = |side: &[Entity], name: &str| {
        side.iter()
            .filter(|e| is_definition(e) && family(&e.name) == name)
            .count()
    };
    seen.into_iter()
        .filter(|&(name, n)| n > 1 && !lang.may_repeat(name))
        .any(|(name, n)| n > count(ours, name).max(count(theirs, name)))
}

/// Whether a side deleted or renamed a definition, or changed or deleted an
/// import: the only ways a name the merged code uses can go missing, except
/// for a private name (see [`may_lose_names`]).
pub(crate) fn removes_names(changes: &[EntityChange]) -> bool {
    changes.iter().any(|c| {
        let removed = |ch: &Change| match c.kind {
            EntityKind::Interstitial => false,
            EntityKind::Import => matches!(
                ch,
                Change::Deleted | Change::Modified | Change::Renamed { .. }
            ),
            _ => matches!(ch, Change::Deleted | Change::Renamed { .. }),
        };
        removed(&c.ours.change) || removed(&c.theirs.change)
    })
}

/// Whether a name the merged code uses can have gone missing:
/// [`removes_names`], or a JavaScript private name (`#k`) whose class is
/// part of a larger unit, so no entity was deleted with it.
pub(crate) fn may_lose_names(
    lang: Language,
    src: Sources,
    parsed: [&Parsed; 3],
    changes: &[EntityChange],
) -> bool {
    removes_names(changes) || declarations_changed(lang, src, parsed)
}

/// Whether the checks flag a broken reference in the merged text, which
/// `result` is the parse of, a name rebound to a global included
/// ([`checks::check_parsed_strict`]). Nothing is parsed again: the checks
/// walk the trees the merge and validation already have. With `private`, only
/// private names (`#k`) count: nothing else was removed.
fn unresolved_names(inputs: &Inputs, merged: &str, result: &Parsed, private: bool) -> bool {
    let Sources { base, ours, theirs } = inputs.src;
    let [b, o, t] = inputs.parsed;
    checks::check_parsed_strict(
        inputs.lang,
        [base, ours, theirs, merged],
        [Some(b), Some(o), Some(t), Some(result)],
    )
    .iter()
    .any(|f| f.kind == FindingKind::BrokenReference && (!private || f.symbol.starts_with('#')))
}

/// A counted loose line: the class whose closers it is among (empty, so
/// unallocated, for any other line) and its trimmed text.
pub(crate) type LooseLine<'a> = (String, &'a str);

/// Trimmed non-blank lines of the interstitials, with their counts.
///
/// A class with members ends at its header; its closer is an interstitial
/// right after its last member. A class without members (both sides
/// deleted one each) is one entity holding its closer. In both forms the
/// closer lines (closers only, `}` or `})`) that end a class are
/// counted per class, under the class they follow (the last class header
/// before them): identical closers of different classes would pool, and
/// both sides deleting one class while each adds another would read as a
/// closer carried twice (bead yonk-slg.63). Counted per class, a closer
/// one class lost while another class's closer was carried twice is caught
/// even though the brackets balance and the result parses: the second
/// class then nests in the first, whose closer run follows the nested
/// class's last member (bead yonk-wj5x).
pub(crate) fn loose_lines<'a>(entities: &[Entity], src: &'a str) -> HashMap<LooseLine<'a>, i64> {
    let mut counts = HashMap::new();
    let mut after_member = false;
    let mut class = "";
    for e in entities {
        if e.kind == EntityKind::Interstitial {
            let text = src.get(e.span.clone()).unwrap_or("");
            // The class's closers: the leading run of closer-only lines.
            let mut closing = after_member;
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                closing &= closer_only(line);
                let owner = if closing { class } else { "" };
                *counts.entry((owner.to_owned(), line)).or_insert(0) += 1;
            }
        } else if e.kind == EntityKind::Class {
            class = family(&e.name);
            // A class without members holds its own closers: the trailing
            // run of closer-only lines after its header line.
            let text = src.get(e.span.clone()).unwrap_or("");
            let body = text.split_once('\n').map_or("", |(_, rest)| rest);
            let lines = body.lines().map(str::trim).filter(|l| !l.is_empty());
            let run = lines.rev().take_while(|l| closer_only(l));
            for line in run {
                *counts.entry((class.to_owned(), line)).or_insert(0) += 1;
            }
        }
        after_member = e.kind == EntityKind::Method;
    }
    counts
}

/// Whether a trimmed line holds nothing but closers (`}`, `})`, `];`).
pub(crate) fn closer_only(line: &str) -> bool {
    line.bytes().all(|b| b"{}()[];,".contains(&b))
}

/// Whether `merged` holds every non-blank line that neither side touched
/// (as often as base, ours and theirs all hold it): a line merge never
/// loses or rewrites such a line, so a clean entity merge that does (a
/// trailing comment split off its line, bead yonk-2py3) is wrong, and the
/// line merge decides. One pass over the four texts, lines compared whole
/// (indentation included).
pub(crate) fn untouched_lines_kept(src: Sources, merged: &str) -> bool {
    let Sources { base, ours, theirs } = src;
    let mut counts: HashMap<&str, [u32; 4]> = HashMap::new();
    for (i, text) in [base, ours, theirs].into_iter().enumerate() {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            counts.entry(line).or_default()[i] += 1;
        }
    }
    counts.retain(|_, [b, o, t, _]| b == o && o == t);
    if counts.is_empty() {
        return true;
    }
    for line in merged.lines() {
        if let Some(c) = counts.get_mut(line) {
            c[3] += 1;
        }
    }
    counts.values().all(|[b, _, _, n]| n >= b)
}

/// Whether a line that [`untouched_lines_kept`] misses had copies that the
/// sides did touch: all versions hold it as often, but ours deleted one copy,
/// theirs another, and both wrote the same new one, say. Then `merged` has to
/// hold it as often as the units do in a 3-way merge of their counts. A line
/// that no unit changed, or that only moved, still counts with every copy.
fn copies_replaced(inputs: &Inputs, merged: &str) -> bool {
    let Sources { base, ours, theirs } = inputs.src;
    let versions = [
        (base, inputs.base),
        (ours, inputs.ours),
        (theirs, inputs.theirs),
    ];
    // How often each unit holds a line, by where the line starts.
    let held = versions.map(|(text, units)| {
        let mut counts: HashMap<(&str, Option<usize>), i64> = HashMap::new();
        let mut start = 0;
        for whole in text.split_inclusive('\n') {
            let after = units.partition_point(|u| u.span.start <= start);
            let unit = after
                .checked_sub(1)
                .filter(|&i| units.get(i).is_some_and(|u| start < u.span.end));
            start += whole.len();
            let line = whole.strip_suffix('\n').unwrap_or(whole);
            let line = line.strip_suffix('\r').unwrap_or(line);
            if !line.trim().is_empty() {
                *counts.entry((line, unit)).or_insert(0) += 1;
            }
        }
        counts
    });
    let mut totals: HashMap<&str, [i64; 4]> = HashMap::new();
    for (i, counts) in held.iter().enumerate() {
        for ((line, _), n) in counts {
            totals.entry(line).or_default()[i] += n;
        }
    }
    for line in merged.lines() {
        if let Some(total) = totals.get_mut(line) {
            total[3] += 1;
        }
    }
    totals.into_iter().all(|(line, [all, o, t, got])| {
        if got >= all || o != all || t != all {
            return true;
        }
        let want = |units: [Option<usize>; 3]| {
            let [b, o, t] = [0, 1, 2].map(|v| held[v].get(&(line, units[v])).copied().unwrap_or(0));
            // Where the sides agree, their count: whether they deleted one copy
            // or two can't be told, and a lost line is worse than a conflict.
            if o == t {
                o
            } else {
                (o + t - b).max(0)
            }
        };
        let in_units = inputs.changes.iter().map(|c| {
            let units = [c.base, c.ours.index, c.theirs.index];
            // A version without the unit has none of its lines.
            want(units.map(|i| i.or(Some(usize::MAX))))
        });
        got >= in_units.chain([want([None; 3])]).sum::<i64>().min(all)
    })
}

/// Whether a clean result keeps the code between entities (top-level
/// statements, loose comments, closing braces) consistent with a 3-way merge:
/// each line appears at least `min(o, t, o + t - b)` and at most
/// `max(o, t, o + t - b)` times. Catches a statement carried twice or lost.
pub(crate) fn loose_lines_conserved<K: Eq + Hash>(
    base: &HashMap<K, i64>,
    ours: &HashMap<K, i64>,
    theirs: &HashMap<K, i64>,
    out: &HashMap<K, i64>,
) -> bool {
    let get = |m: &HashMap<K, i64>, k: &K| m.get(k).copied().unwrap_or(0);
    base.keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .chain(out.keys())
        .all(|k| {
            let (b, o, t, n) = (get(base, k), get(ours, k), get(theirs, k), get(out, k));
            let sum = o + t - b;
            o.min(t).min(sum) <= n && n <= o.max(t).max(sum)
        })
}

/// Whether a clean result has the loose code (see [`loose_lines`]) of base,
/// ours and theirs exactly as a 3-way merge would: a line only one side added
/// or removed is there as often as on that side. [`loose_lines_conserved`]
/// lets a line stay that one side removed: loose code is folded into the
/// definition before it, so a definition the other side adds right before the
/// line takes it along as if it were new.
pub(crate) fn loose_edits_kept(loose: [&HashMap<LooseLine<'_>, i64>; 4]) -> bool {
    // A class's closers move with its members.
    let lines = loose.iter().flat_map(|m| m.keys());
    lines.filter(|(owner, _)| owner.is_empty()).all(|line| {
        let [b, o, t, n] = loose.map(|m| m.get(line).copied().unwrap_or(0));
        (o != b || n == t) && (t != b || n == o)
    })
}

/// Whether both sides may have changed one loose line of base in different
/// ways: both removed a line, and one of them added a line that the other
/// doesn't have. That can be its edit of the removed line, which the other
/// side deleted or edited in another way. The units can't tell when each
/// side's version is folded into a definition it added. A merge can be right
/// all the same, so this is a doubt and not a [`Rejection`] of its own.
pub(crate) fn loose_line_rewritten(loose: [&HashMap<LooseLine<'_>, i64>; 3]) -> bool {
    let (mut both_removed, mut one_added) = (false, false);
    let lines = loose.iter().flat_map(|m| m.keys());
    for line in lines.filter(|(owner, _)| owner.is_empty()) {
        let [b, o, t] = loose.map(|m| m.get(line).copied().unwrap_or(0));
        both_removed |= o < b && t < b;
        one_added |= o != t && o.max(t) > b;
    }
    both_removed && one_added
}

/// Count the lines of `new` in `loose` in place of those of `old`, one unit's
/// text. `false`, with `loose` in no certain state, when a line to take out is
/// not loose code: then the unit changed in a definition too.
pub(crate) fn replace_loose<'a>(
    loose: &mut HashMap<LooseLine<'a>, i64>,
    old: &'a str,
    new: &'a str,
) -> bool {
    let mut delta: HashMap<&str, i64> = HashMap::new();
    for (text, n) in [(old, -1), (new, 1)] {
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            *delta.entry(line).or_insert(0) += n;
        }
    }
    delta.into_iter().filter(|(_, n)| *n != 0).all(|(line, n)| {
        let count = loose.entry((String::new(), line)).or_insert(0);
        *count += n;
        *count >= 0
    })
}

/// Whether `merged` holds each line of base's loose code as often, anywhere
/// in the file, as the side that changed how often it is there, when only one
/// side did (or neither). [`loose_edits_kept`] can't see a loose line that
/// became part of a definition: a comment right above an added one, or a
/// statement that landed in an added class's body. Lines without a word
/// (closers) are too common to tell anything.
fn loose_lines_placed(src: Sources, base: &HashMap<LooseLine<'_>, i64>, merged: &str) -> bool {
    let mut counts: HashMap<&str, [u32; 4]> = base
        .keys()
        .filter(|(_, line)| line.contains(|c: char| c.is_alphanumeric()))
        .map(|&(_, line)| (line, [0; 4]))
        .collect();
    if counts.is_empty() {
        return true;
    }
    for (i, text) in [src.base, src.ours, src.theirs, merged]
        .into_iter()
        .enumerate()
    {
        for line in text.lines() {
            if let Some(c) = counts.get_mut(line.trim()) {
                c[i] += 1;
            }
        }
    }
    counts
        .values()
        .all(|&[b, o, t, n]| (o != b || n == t) && (t != b || n == o))
}

/// Whether a clean result kept every definition in its block: the result's
/// block-scoped names are exactly those of the emitted units nested in a
/// block, each under its ours or theirs name. A unit spliced into the wrong
/// place (a function that one side added at the end of an `if` block landing
/// after a top-level function the other side added there, so it nests in
/// that function; a top-level function landing inside a block) still
/// parses, but changes its name or loses it.
pub(crate) fn blocks_kept(emitted: &[[Option<String>; 2]], result: &[Entity]) -> bool {
    names_kept(emitted, result.iter().filter(|e| block_of(e).is_some()))
}

/// Whether every definition emitted at top level is still there in the
/// result, under its ours or theirs name: one that landed inside a class or
/// an `impl` block (bead yonk-tksjh) parses as a member, or not at all.
/// The result may hold more: code folded into a unit can define names too.
pub(crate) fn top_level_kept(emitted: &[[Option<String>; 2]], result: &[Entity]) -> bool {
    let top = result
        .iter()
        .filter(|e| is_definition(e) && e.kind != EntityKind::Method);
    names_left(emitted, top).is_some()
}

/// Whether a clean result holds exactly the emitted members, each under its
/// ours or theirs name. With three levels (a Rust method's match arms), a
/// unit that landed in the wrong scope can still parse: a method spliced
/// into another method's body becomes a nested `fn`, no member at all.
pub(crate) fn members_kept(emitted: &[[Option<String>; 2]], result: &[Entity]) -> bool {
    names_kept(
        emitted,
        result.iter().filter(|e| e.kind == EntityKind::Method),
    )
}

/// Whether every member the merge keeps (outside a block, which
/// [`blocks_kept`] covers) is in the result under its ours or theirs name,
/// as often as the merge keeps it (bead yonk-qq9nm). A member that moved into
/// another class, or out of its class, keeps every line and closer, so no
/// other check sees it. A member one side has in a class (or method) the
/// other side renamed may carry the new name of that scope instead.
fn members_in_scope(inputs: &Inputs, result: &[Entity]) -> bool {
    let mut have: HashMap<&str, usize> = HashMap::with_capacity(result.len());
    for e in result.iter().filter(|e| is_definition(e)) {
        *have.entry(family(&e.name)).or_insert(0) += 1;
    }
    let sides = |c: &EntityChange| {
        [
            c.ours.index.and_then(|i| inputs.ours.get(i)),
            c.theirs.index.and_then(|i| inputs.theirs.get(i)),
        ]
    };
    let mut take = |name: &str| match have.get_mut(name) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    };
    // (old, new) names of what a side renamed, only needed once a member is
    // under neither of its own names.
    let mut renames: Option<Vec<(&str, &str)>> = None;
    for c in inputs.changes {
        let found = sides(c);
        // Kept: one side added it, or both sides have it.
        let kept = c.base.is_none() || found.iter().all(Option::is_some);
        if c.kind != EntityKind::Method
            || !kept
            || found.iter().flatten().any(|e| block_of(e).is_some())
        {
            continue;
        }
        let names = found.map(|e| e.map(|e| family(&e.name)));
        if names.iter().flatten().any(|name| take(name)) {
            continue;
        }
        let renames = renames.get_or_insert_with(|| {
            let renamed = |c| {
                let [ours, theirs] = sides(c);
                [(&c.ours.change, ours), (&c.theirs.change, theirs)]
            };
            let all = inputs.changes.iter().flat_map(renamed);
            all.filter_map(|(change, e)| match change {
                Change::Renamed { from } => Some((family(from), family(&e?.name))),
                _ => None,
            })
            .collect()
        });
        let moved = names.iter().flatten().any(|name| {
            renames.iter().any(|(old, new)| {
                name.strip_prefix(old)
                    .filter(|rest| rest.starts_with('.'))
                    .is_some_and(|rest| take(&format!("{new}{rest}")))
            })
        });
        if !moved {
            return false;
        }
    }
    true
}

/// Whether `found` holds exactly one entity per `emitted` unit, named after
/// one of its names.
fn names_kept<'a>(
    emitted: &[[Option<String>; 2]],
    found: impl Iterator<Item = &'a Entity>,
) -> bool {
    names_left(emitted, found) == Some(0)
}

/// How many of `found` are left when each `emitted` unit takes one entity
/// named after one of its names, or `None` when a unit finds none.
fn names_left<'a>(
    emitted: &[[Option<String>; 2]],
    found: impl Iterator<Item = &'a Entity>,
) -> Option<usize> {
    let mut have: HashMap<&str, usize> = HashMap::new();
    for e in found {
        *have.entry(family(&e.name)).or_insert(0) += 1;
    }
    for names in emitted {
        let found = names
            .iter()
            .flatten()
            .find(|n| have.get(n.as_str()).is_some_and(|&c| c > 0));
        *found.and_then(|n| have.get_mut(n.as_str()))? -= 1;
    }
    Some(have.values().sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::{match_entities_with, MatchOptions};

    /// Validate `merged` as the clean result of merging `base`, `ours` and
    /// `theirs`, with nothing nested in a block.
    fn check(
        lang: Language,
        base: &str,
        ours: &str,
        theirs: &str,
        merged: &str,
    ) -> Result<(), Rejection> {
        let parse = |s| parse_with_tree(lang, s).expect("test inputs parse");
        let parsed = [parse(base), parse(ours), parse(theirs)];
        let [b, o, t] = parsed.each_ref().map(|p| p.entities.clone());
        let src = Sources { base, ours, theirs };
        let changes = match_entities_with(&b, &o, &t, src, &MatchOptions::for_language(lang));
        let loose = (
            loose_lines(&b, base),
            loose_lines(&o, ours),
            loose_lines(&t, theirs),
        );
        let inputs = Inputs {
            lang,
            src,
            loose: [&loose.0, &loose.1, &loose.2],
            base: &b,
            ours: &o,
            theirs: &t,
            changes: &changes,
            parsed: parsed.each_ref(),
        };
        // The names the merge would emit at top level: a side's definition,
        // unless the other side deleted it.
        let top_level: Vec<_> = changes
            .iter()
            .filter(|c| matches!(c.kind, EntityKind::Function | EntityKind::Class))
            .filter(|c| c.base.is_none() || (c.ours.index.is_some() && c.theirs.index.is_some()))
            .map(|c| {
                [(c.ours.index, &o), (c.theirs.index, &t)]
                    .map(|(at, v)| at.map(|i| family(&v[i].name).to_owned()))
            })
            .collect();
        validate(&inputs, merged, &[], &top_level, None).map(|_| ())
    }

    /// Bead yonk-tksjh: ours' new function inside the `impl` block above it
    /// parses, and every line and closer is there.
    #[test]
    fn a_function_inside_the_block_above_it_is_rejected() {
        let (k0, k2) = ("impl K0 {\n}\n", "impl K2 {\n}\n");
        let (m1, no) = ("fn m1() {\n  a();\n}\n", "fn no() {\n  b();\n}\n");
        let base = [k0, m1, k2].concat();
        let ours = [k0, m1, no, k2].concat();
        let theirs = [k0, k2].concat();
        let rust = Language::from_path(std::path::Path::new("x.rs")).unwrap();
        let sound = [k0, no, k2].concat();
        assert_eq!(check(rust, &base, &ours, &theirs, &sound), Ok(()));
        let inside = ["impl K0 {\n", no, "}\n", k2].concat();
        assert_eq!(
            check(rust, &base, &ours, &theirs, &inside),
            Err(Rejection::MisplacedCode)
        );
    }

    /// Bead yonk-qq9nm: a member moved verbatim out of its class, or into
    /// another one, keeps every line and closer, so only its scope tells.
    #[test]
    fn a_member_outside_its_class_is_rejected() {
        let (m, n) = (
            "    fn m() {\n        a();\n    }\n",
            "    fn n() {\n        b();\n    }\n",
        );
        let k = |name: &str, body: &[&str]| format!("impl {name} {{\n{}}}\n", body.concat());
        let rust = Language::from_name("rust").unwrap();
        let reject = Err(Rejection::MisplacedCode);
        let base = k("K", &[m]) + &k("L", &[]);
        let ours = k("K", &[m, n]) + &k("L", &[]);
        // (theirs, merged, want)
        let cases = [
            (base.clone(), ours.clone(), Ok(())),
            // The member ours added, in another impl and in none.
            (base.clone(), k("K", &[m]) + &k("L", &[n]), reject),
            (base.clone(), k("K", &[m]) + &k("L", &[]) + n, reject),
            // The member no side touched.
            (base.clone(), k("K", &[n]) + &k("L", &[m]), reject),
            // Theirs renames `K`: ours' member follows it, and only it.
            (
                k("R", &[m]) + &k("L", &[]),
                k("R", &[m, n]) + &k("L", &[]),
                Ok(()),
            ),
            (
                k("R", &[m]) + &k("L", &[]),
                k("R", &[m]) + &k("L", &[n]),
                reject,
            ),
        ];
        for (theirs, merged, want) in cases {
            assert_eq!(
                check(rust, &base, &ours, &theirs, &merged),
                want,
                "{merged}"
            );
        }

        // `K.m` moved into `L`, where one side deleted `L.m`: the other side
        // still has that name.
        let base = k("K", &[m]) + &k("L", &[m]);
        let theirs = k("K", &[m]) + &k("L", &[]);
        let ours = k("K", &[m, n]) + &k("L", &[m]);
        let sound = k("K", &[m, n]) + &k("L", &[]);
        let moved = k("K", &[n]) + &k("L", &[m]);
        assert_eq!(check(rust, &base, &ours, &theirs, &sound), Ok(()));
        assert_eq!(check(rust, &base, &ours, &theirs, &moved), reject);

        // The method ours added, nested in the function theirs added.
        let base = k("K", &[m]);
        let ours = k("K", &[m, n]);
        let theirs = k("K", &[m]) + "fn f() {\n    c();\n}\n";
        let sound = k("K", &[m, n]) + "fn f() {\n    c();\n}\n";
        let nested = k("K", &[m]) + "fn f() {\n    c();\n" + n + "}\n";
        assert_eq!(check(rust, &base, &ours, &theirs, &sound), Ok(()));
        assert_eq!(check(rust, &base, &ours, &theirs, &nested), reject);
    }

    /// Bead yonk-qq9nm: the overload left behind has the moved one's name.
    #[test]
    fn an_overload_in_another_class_is_rejected() {
        let one = "    void m(int a) {\n        one();\n    }\n";
        let two = "    void m(String a) {\n        two();\n    }\n";
        let n = "    void n() {\n        b();\n    }\n";
        let k = |name: &str, body: &[&str]| format!("class {name} {{\n{}}}\n", body.concat());
        let java = Language::from_name("java").unwrap();
        let base = k("K", &[one, two]) + &k("L", &[]);
        let ours = k("K", &[one, two, n]) + &k("L", &[]);
        assert_eq!(check(java, &base, &ours, &base, &ours), Ok(()));
        let moved = k("K", &[one, n]) + &k("L", &[two]);
        assert_eq!(
            check(java, &base, &ours, &base, &moved),
            Err(Rejection::MisplacedCode)
        );
    }

    /// Bead yonk-qq9nm: indentation alone scopes a Python method, so one
    /// spliced in after a function nests in it.
    #[test]
    fn a_python_method_after_a_function_is_rejected() {
        let k = |name: &str, more: &str| {
            format!("class {name}:\n    def m(self):\n        a()\n{more}")
        };
        let n = "\n    def n(self):\n        b()\n";
        let f = "\n\ndef f():\n    c()\n";
        let py = Language::Python;
        let (base, ours) = (k("K", ""), k("K", n));
        let theirs = base.clone() + f;
        assert_eq!(check(py, &base, &ours, &theirs, &(k("K", n) + f)), Ok(()));
        assert_eq!(
            check(py, &base, &ours, &theirs, &(k("K", "") + f + n)),
            Err(Rejection::MisplacedCode)
        );
        // Theirs renames the class: the member ours added follows it.
        let renamed = k("R", "");
        assert_eq!(check(py, &base, &ours, &renamed, &k("R", n)), Ok(()));
    }

    const PY_BASE: &str =
        "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 0\n";

    #[test]
    fn a_sound_merge_passes() {
        let ours = "import os\n\n\ndef foo():\n    return 2\n\n\ndef main():\n    return 0\n";
        let theirs = "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n";
        let merged = "import os\n\n\ndef foo():\n    return 2\n\n\ndef main():\n    return 3\n";
        assert_eq!(
            check(Language::Python, PY_BASE, ours, theirs, merged),
            Ok(())
        );
    }

    #[test]
    fn each_rejection_reason() {
        struct Case {
            name: &'static str,
            lang: Language,
            base: &'static str,
            ours: &'static str,
            theirs: &'static str,
            merged: &'static str,
            want: Result<(), Rejection>,
        }
        let cases = [
            Case {
                name: "result has a syntax error",
                lang: Language::Python,
                base: PY_BASE,
                ours: "import os\n\n\ndef foo():\n    return 2\n\n\ndef main():\n    return 0\n",
                theirs: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n",
                merged: "import os\n\n\ndef foo(:\n    return 2\n\n\ndef main():\n    return 3\n",
                want: Err(Rejection::ParseError),
            },
            // Each side deleted one of the two statements; the grammar takes it.
            Case {
                name: "result has a block without a statement",
                lang: Language::Python,
                base: "def f():\n    if x:\n        a()\n        # note\n        b()\n    c()\n",
                ours: "def f():\n    if x:\n        # note\n        b()\n    c()\n",
                theirs: "def f():\n    if x:\n        a()\n        # note\n    c()\n",
                merged: "def f():\n    if x:\n        # note\n    c()\n",
                want: Err(Rejection::ParseError),
            },
            Case {
                name: "top-level statement carried twice",
                lang: Language::Python,
                base: "def foo():\n    return 1\nsetup()\n\n\ndef main():\n    return 0\n",
                ours: "def foo():\n    return 2\nsetup()\n\n\ndef main():\n    return 0\n",
                theirs: "def foo():\n    return 1\nsetup()\n\n\ndef main():\n    return 3\n",
                merged: "def foo():\n    return 2\nsetup()\nsetup()\n\n\ndef main():\n    return 3\n",
                want: Err(Rejection::MisplacedCode),
            },
            Case {
                name: "both sides' additions emitted twice",
                lang: Language::Python,
                base: PY_BASE,
                ours: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 0\n\n\ndef bar():\n    return 5\n",
                theirs: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n",
                merged: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n\n\ndef bar():\n    return 5\n\n\ndef bar():\n    return 5\n",
                want: Err(Rejection::DuplicateDefinition),
            },
            Case {
                name: "a duplicate one side already has is kept",
                lang: Language::Python,
                base: "def foo():\n    return 1\n\n\ndef foo():\n    return 2\n",
                ours: "def foo():\n    return 3\n\n\ndef foo():\n    return 2\n",
                theirs: "def foo():\n    return 1\n\n\ndef foo():\n    return 4\n",
                merged: "def foo():\n    return 3\n\n\ndef foo():\n    return 4\n",
                want: Ok(()),
            },
            Case {
                name: "go init may repeat",
                lang: Language::Go,
                base: "package p\n\nfunc init() {}\n",
                ours: "package p\n\nfunc init() {}\n\nfunc init() { a() }\n",
                theirs: "package p\n\nfunc init() {}\n\nfunc init() { b() }\n",
                merged: "package p\n\nfunc init() {}\n\nfunc init() { a() }\n\nfunc init() { b() }\n",
                want: Ok(()),
            },
            Case {
                name: "go function defined twice",
                lang: Language::Go,
                base: "package p\n\nfunc a() {}\n",
                ours: "package p\n\nfunc a() {}\n\nfunc b() { x() }\n",
                theirs: "package p\n\nfunc a() { y() }\n",
                merged: "package p\n\nfunc a() { y() }\n\nfunc b() { x() }\n\nfunc b() { x() }\n",
                want: Err(Rejection::DuplicateDefinition),
            },
            Case {
                name: "renamed function still called",
                lang: Language::Python,
                base: PY_BASE,
                ours: "import os\n\n\ndef bar():\n    return 1\n\n\ndef main():\n    return 0\n",
                theirs: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
                merged: "import os\n\n\ndef bar():\n    return 1\n\n\ndef main():\n    return foo()\n",
                want: Err(Rejection::UnresolvedName),
            },
            Case {
                name: "deleted function still called (typescript)",
                lang: Language::TypeScript,
                base: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function main() {\n  return 0;\n}\n",
                theirs: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return foo();\n}\n",
                merged: "function main() {\n  return foo();\n}\n",
                want: Err(Rejection::UnresolvedName),
            },
            Case {
                name: "removed import still used",
                lang: Language::Python,
                base: "import os\n\n\ndef foo():\n    return os.sep\n\n\ndef main():\n    return 0\n",
                ours: "\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 0\n",
                theirs: "import os\n\n\ndef foo():\n    return os.sep\n\n\ndef main():\n    return os.name\n",
                merged: "\n\ndef foo():\n    return 1\n\n\ndef main():\n    return os.name\n",
                want: Err(Rejection::UnresolvedName),
            },
            // Bead yonk-js91 (nest 5d1b19b sse-stream.spec.ts): ours drops
            // chai's `expect` for the runner's global one; theirs adds a
            // chai-style test. `yonk check` takes the global as ambient
            // (bead yonk-emxk), but the new test was written against the
            // import: the clean entity merge is rejected, so git decides.
            Case {
                name: "removed import, other side adds uses of the now global name",
                lang: Language::TypeScript,
                base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n",
                ours: "it('a', () => {\n  expect(1).toBe(1);\n});\n",
                theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n",
                merged: "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n",
                want: Err(Rejection::UnresolvedName),
            },
            // Control: theirs' new test doesn't use the name.
            Case {
                name: "removed import, other side adds no use of the now global name",
                lang: Language::TypeScript,
                base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n",
                ours: "it('a', () => {\n  expect(1).toBe(1);\n});\n",
                theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n\nit('b', () => {\n  return 2;\n});\n",
                merged: "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  return 2;\n});\n",
                want: Ok(()),
            },
            Case {
                name: "rename with its callers updated",
                lang: Language::Python,
                base: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
                ours: "def bar():\n    return 1\n\n\ndef main():\n    return bar()\n",
                theirs: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n\n\ndef other():\n    return 2\n",
                merged: "def bar():\n    return 1\n\n\ndef main():\n    return bar()\n\n\ndef other():\n    return 2\n",
                want: Ok(()),
            },
        ];
        for c in &cases {
            let got = check(c.lang, c.base, c.ours, c.theirs, c.merged);
            assert_eq!(got, c.want, "{}", c.name);
        }
    }

    #[test]
    fn class_closers_are_counted_per_class() {
        // Test suites split into cases (bead yonk-slg.63): each suite's
        // `})` closer follows its last case.
        let d = |n: &str| {
            format!("describe('{n}', function(){{\n  it('t', function(){{\n    {n};\n  }})\n}})\n")
        };
        let js = Language::JavaScript;
        let base = [d("a"), d("b"), d("c")].join("\n");
        // Both delete `c`, each adds another suite: four closers where
        // `o + t - b` counts three, and the result is sound.
        let ours = [d("a"), d("o"), d("b")].join("\n");
        let theirs = [d("a"), d("b"), d("t")].join("\n");
        let merged = [d("a"), d("o"), d("b"), d("t")].join("\n");
        assert_eq!(check(js, &base, &ours, &theirs, &merged), Ok(()));
        // A closer carried twice or lost no longer parses.
        let twice = merged.replacen("  })\n})\n", "  })\n})\n})\n", 1);
        assert_eq!(
            check(js, &base, &ours, &theirs, &twice),
            Err(Rejection::ParseError)
        );
        let lost = merged.replacen("  })\n})\n", "  })\n", 1);
        assert_eq!(
            check(js, &base, &ours, &theirs, &lost),
            Err(Rejection::ParseError)
        );
        // `o` lost its closer and `b` carries two (bead yonk-wj5x): the
        // brackets balance, the result parses, but `b` now nests in `o`.
        // Counted per class, `o` has two closers and `b` none.
        let lost_o = d("o").replacen("  })\n})\n", "  })\n", 1);
        let twice_b = d("b").replacen("  })\n})\n", "  })\n})\n})\n", 1);
        let renested = [d("a"), lost_o, twice_b, d("t")].join("\n");
        assert_eq!(
            check(js, &base, &ours, &theirs, &renested),
            Err(Rejection::MisplacedCode)
        );
    }

    #[test]
    fn closers_count_under_the_class_they_end() {
        let js = Language::JavaScript;
        let src = "x();\n\ndescribe('a', function(){\n  it('t', function(){\n  })\n})\n\nclass B {\n  m() {}\n}\n\nclass C {\n}\n\n// done\n";
        let entities = parse_entities(js, src).expect("parses");
        let mut got: Vec<_> = loose_lines(&entities, src).into_iter().collect();
        got.sort();
        let want = [
            ((String::new(), "// done"), 1),
            ((String::new(), "x();"), 1),
            (("B".to_owned(), "}"), 1),
            // A class without members holds its closer.
            (("C".to_owned(), "}"), 1),
            (("describe('a')".to_owned(), "})"), 1),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn names_can_only_go_missing_through_a_delete_rename_or_import_change() {
        let changes = |base: &str, ours: &str, theirs: &str| {
            let lang = Language::Python;
            let parse = |s| parse_entities(lang, s).unwrap();
            let (b, o, t) = (parse(base), parse(ours), parse(theirs));
            let src = Sources { base, ours, theirs };
            match_entities_with(&b, &o, &t, src, &MatchOptions::for_language(lang))
        };
        let base = "import os\n\n\ndef foo():\n    return 1\n";
        // Edits and additions: nothing removed, the checks are skipped.
        let edit = "import os\n\n\ndef foo():\n    return 2\n\n\ndef bar():\n    return 3\n";
        assert!(!removes_names(&changes(base, edit, base)));
        // A deleted function.
        assert!(removes_names(&changes(base, "import os\n", base)));
        // A changed import.
        let import = "import sys\n\n\ndef foo():\n    return 1\n";
        assert!(removes_names(&changes(base, base, import)));
    }

    /// Bead yonk-n2pow: no unit is deleted with a `#k` inside a function, so
    /// only private names are looked at, not the local `v`, whose lost
    /// declaration the checks report too.
    #[test]
    fn a_changed_private_declaration_only_rejects_private_names() {
        let file = |v: &str, k: &str, end: &str| {
            format!("function f() {{\n{v}  class K {{\n{k}    m() {{}}\n{end}")
        };
        let (v, k) = ("  const v = 1;\n", "    #k() {}\n");
        let plain = "  }\n  return K;\n}\n";
        let reads_v = "  }\n  g(v);\n  return K;\n}\n";
        let uses_k = "    p() { this.#k(); }\n  }\n  return K;\n}\n";
        for (end, private) in [(reads_v, false), (uses_k, true)] {
            let [base, ours] = [file(v, k, plain), file("", "", plain)];
            let [theirs, merged] = [file(v, k, end), file("", "", end)];
            let lang = Language::JavaScript;
            let found: Vec<_> = checks::check(lang, &base, &ours, &theirs, &merged)
                .into_iter()
                .filter(|f| f.kind == FindingKind::BrokenReference)
                .map(|f| f.symbol)
                .collect();
            assert_eq!(found, [if private { "#k" } else { "v" }]);
            let want = match private {
                true => Err(Rejection::UnresolvedName),
                false => Ok(()),
            };
            assert_eq!(check(lang, &base, &ours, &theirs, &merged), want);
        }
    }

    /// Bead yonk-2py3: a clean merge that splits a line all three versions
    /// hold (a member's trailing comment moved onto a line of its own) is
    /// rejected, so the line merge decides.
    #[test]
    fn a_split_untouched_line_is_rejected() {
        let base = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 1\n";
        let ours = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n";
        let theirs = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 3\n";
        let sound = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n\n\ndef g():\n    return 3\n";
        let split = sound.replace("    end: int  # comment\n", "    end: int\n  # comment\n");
        let py = Language::Python;
        assert_eq!(check(py, base, ours, theirs, sound), Ok(()));
        assert_eq!(
            check(py, base, ours, theirs, &split),
            Err(Rejection::MisplacedCode)
        );
    }

    #[test]
    fn untouched_lines_kept_counts_lines_all_versions_hold() {
        let src = |base, ours, theirs| Sources { base, ours, theirs };
        // (base, ours, theirs, merged, want)
        let cases = [
            // A line all three hold, kept.
            ("a\nb\n", "a\nc\n", "a\nb\nd\n", "a\nc\nd\n", true),
            // ... lost or rewritten.
            (
                "a  # x\nb\n",
                "a  # x\nc\n",
                "a  # x\nb\nd\n",
                "a\n  # x\nc\nd\n",
                false,
            ),
            // Held twice by all three, once in the merge.
            ("x\nx\n", "x\nx\ny\n", "x\nx\nz\n", "x\ny\nz\n", false),
            // A line one side deletes may go.
            ("a\nb\n", "a\n", "a\nb\nc\n", "a\nc\n", true),
            // Blank lines don't count.
            ("a\n\nb\n", "a\n\nb\n", "a\n\nb\n", "a\nb\n", true),
            // Indentation counts: a reindented line is a different line.
            ("  a\n", "  a\n", "  a\n", "a\n", false),
        ];
        for (b, o, t, merged, want) in cases {
            assert_eq!(
                untouched_lines_kept(src(b, o, t), merged),
                want,
                "{merged:?}"
            );
        }
    }

    /// A statement that every version holds as often, though each side deleted
    /// another copy of it, and both wrote the same new one.
    #[test]
    fn a_repeated_line_counts_by_what_became_of_its_copies() {
        let f = |name: &str, own: &str, repeated: bool| {
            let line = if repeated { "  x += 1;\n" } else { "" };
            format!("function {name}() {{\n{line}  {own};\n}}\n")
        };
        let [f0, f1, f2, f3] = [
            f("f0", "a()", false),
            f("f1", "b()", true),
            f("f2", "c()", false),
            f("f3", "d()", true),
        ];
        let [f0x, f2x] = [f("f0", "a()", true), f("f2", "c()", true)];
        let base = [&f0[..], &f1, &f2, &f3].concat();
        let reject = Err(Rejection::MisplacedCode);
        // (ours, theirs, merged, want)
        let cases = [
            (
                vec![&f0x, &f1, &f2],
                vec![&f0x, &f2, &f3],
                vec![&f0x, &f2],
                Ok(()),
            ),
            // The new copy is lost.
            (
                vec![&f0x, &f1, &f2],
                vec![&f0x, &f2, &f3],
                vec![&f0, &f2],
                reject,
            ),
            // Each side wrote one in another function: both belong there.
            (
                vec![&f0x, &f1, &f2],
                vec![&f0, &f2x, &f3],
                vec![&f0x, &f2x],
                Ok(()),
            ),
            (
                vec![&f0x, &f1, &f2],
                vec![&f0, &f2x, &f3],
                vec![&f0x, &f2],
                reject,
            ),
            // A function that only moved keeps its copy.
            (
                vec![&f1, &f0, &f2, &f3],
                vec![&f0, &f1, &f2, &f3],
                vec![&f0, &f2, &f3],
                reject,
            ),
        ];
        for (ours, theirs, merged, want) in cases {
            let text = |v: Vec<&String>| v.into_iter().map(String::as_str).collect::<String>();
            let (ours, theirs, merged) = (text(ours), text(theirs), text(merged));
            for [o, t] in [[&ours, &theirs], [&theirs, &ours]] {
                assert_eq!(
                    check(Language::TypeScript, &base, o, t, &merged),
                    want,
                    "{merged}"
                );
            }
        }
    }

    #[test]
    fn labels_are_stable() {
        let all = [
            Rejection::ParseError,
            Rejection::MisplacedCode,
            Rejection::DuplicateDefinition,
            Rejection::UnresolvedName,
        ];
        let labels: Vec<&str> = all.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "parse-error",
                "misplaced-code",
                "duplicate-definition",
                "unresolved-name"
            ]
        );
    }
}

/// Property test (bead yonk-qq9nm): merges whose right result is known, and
/// corruptions of that result the module doc says are rejected.
#[cfg(test)]
mod properties {
    use super::*;
    use crate::matching::{match_entities_with, MatchOptions};
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};
    use std::cell::RefCell;
    use std::collections::{BTreeMap, HashSet};

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    const LANGS: [&str; 5] = ["typescript", "python", "go", "rust", "java"];
    type Names = Vec<[Option<String>; 2]>;

    // ---- The model: one list of items, each with its fate per version.

    /// Whether base, ours and theirs hold an item.
    type Fate = [bool; 3];
    const ALL: Fate = [true; 3];
    /// Index of the right result, after base, ours and theirs.
    const RIGHT: usize = 3;

    fn present(f: Fate, version: usize) -> bool {
        match version {
            RIGHT => (f[1] && f[2]) || (!f[0] && (f[1] || f[2])),
            v => f[v],
        }
    }

    #[derive(Debug, Clone)]
    struct FunItem {
        name: String,
        /// Names the body lines; a renamed function keeps its body.
        body: usize,
        fate: Fate,
        /// Line `a` is only ever edited by ours, line `b` only by theirs.
        edits: [Option<String>; 2],
    }

    #[derive(Debug, Clone)]
    enum Item {
        Loose(String, Fate),
        Fun(FunItem),
        Class(String, Fate, Vec<FunItem>),
        Block(Vec<FunItem>),
    }

    #[derive(Debug, Clone)]
    struct Model {
        lang: &'static str,
        items: Vec<Item>,
    }

    // ---- One version of it, which corruptions edit.

    #[derive(Debug, Clone)]
    struct Fun {
        name: String,
        body: Vec<String>,
        inner: Vec<Fun>,
    }

    #[derive(Debug, Clone)]
    struct Class {
        name: String,
        members: Vec<Fun>,
        inner: Vec<Class>,
    }

    #[derive(Debug, Clone)]
    enum Node {
        Loose(String),
        Fun(Fun),
        Class(Class),
        Block(Vec<Fun>),
    }

    impl FunItem {
        fn at(&self, v: usize) -> Option<Fun> {
            let line = |i: usize, letter: &str| match &self.edits[i] {
                Some(edit) if v == i + 1 || v == RIGHT => edit.clone(),
                _ => format!("{letter}{}()", self.body),
            };
            present(self.fate, v).then(|| Fun {
                name: self.name.clone(),
                body: vec![line(0, "a"), format!("keep{}()", self.body), line(1, "b")],
                inner: Vec::new(),
            })
        }

        fn entry(&self) -> [Option<String>; 2] {
            entry(&self.name, self.fate)
        }
    }

    fn entry(name: &str, fate: Fate) -> [Option<String>; 2] {
        [fate[1], fate[2]].map(|there| there.then(|| name.to_owned()))
    }

    fn at(funs: &[FunItem], v: usize) -> Vec<Fun> {
        funs.iter().filter_map(|f| f.at(v)).collect()
    }

    impl Model {
        fn doc(&self, v: usize) -> Vec<Node> {
            let node = |i: &Item| match i {
                Item::Loose(text, fate) => present(*fate, v).then(|| Node::Loose(text.clone())),
                Item::Fun(f) => f.at(v).map(Node::Fun),
                Item::Class(name, fate, members) => present(*fate, v).then(|| {
                    Node::Class(Class {
                        name: name.clone(),
                        members: at(members, v),
                        inner: Vec::new(),
                    })
                }),
                Item::Block(funs) => Some(Node::Block(at(funs, v))),
            };
            self.items.iter().filter_map(node).collect()
        }

        fn block_name(&self) -> &'static str {
            match self.lang {
                "python" => "if FLAG",
                _ => "if (FLAG)",
            }
        }

        /// The names the merge emits, in blocks and at top level.
        fn emitted(&self) -> (Names, Names) {
            let (mut nested, mut top) = (Vec::new(), Vec::new());
            for item in &self.items {
                match item {
                    Item::Fun(f) if present(f.fate, RIGHT) => top.push(f.entry()),
                    Item::Class(name, fate, _) if present(*fate, RIGHT) => {
                        top.push(entry(name, *fate));
                    }
                    Item::Block(funs) => {
                        for f in funs.iter().filter(|f| present(f.fate, RIGHT)) {
                            let name = format!("{}/{}", self.block_name(), f.name);
                            nested.push(entry(&name, f.fate));
                        }
                    }
                    _ => {}
                }
            }
            (nested, top)
        }

        /// Names (and loose lines) all three versions hold.
        fn untouched(&self) -> HashSet<&str> {
            let mut out = HashSet::new();
            let mut add = |name, fate| {
                if fate == ALL {
                    out.insert(name);
                }
            };
            for item in &self.items {
                match item {
                    Item::Loose(text, fate) => add(text.as_str(), *fate),
                    Item::Fun(f) => add(&f.name, f.fate),
                    Item::Class(name, fate, members) => {
                        add(name, *fate);
                        members.iter().for_each(|f| add(&f.name, f.fate));
                    }
                    Item::Block(funs) => funs.iter().for_each(|f| add(&f.name, f.fate)),
                }
            }
            out
        }

        /// The definitions the right result holds, sorted.
        fn right_names(&self) -> Vec<String> {
            let mut out = Vec::new();
            for node in self.doc(RIGHT) {
                match node {
                    Node::Loose(_) => {}
                    Node::Fun(f) => out.push(f.name),
                    Node::Class(c) => {
                        if self.lang == "python" {
                            out.push(format!("{0}.attr{0}", c.name));
                        }
                        out.extend(c.members.iter().map(|m| format!("{}.{}", c.name, m.name)));
                        out.push(c.name);
                    }
                    Node::Block(funs) => {
                        let block = self.block_name();
                        out.extend(funs.iter().map(|f| format!("{block}/{}", f.name)));
                    }
                }
            }
            out.sort();
            out
        }
    }

    // ---- Rendering.

    fn render_fun(lang: &str, f: &Fun, depth: usize, class: Option<&str>, out: &mut String) {
        let pad = "    ".repeat(depth);
        let name = &f.name;
        let head = match (lang, class) {
            ("typescript", Some(_)) => format!("{name}() {{"),
            ("typescript", None) => format!("function {name}() {{"),
            ("python", Some(_)) => format!("def {name}(self):"),
            ("python", None) => format!("def {name}():"),
            ("go", Some(class)) => format!("func (k *{class}) {name}() {{"),
            ("go", None) => format!("func {name}() {{"),
            ("rust", _) => format!("fn {name}() {{"),
            _ => format!("void {name}() {{"),
        };
        out.push_str(&format!("{pad}{head}\n"));
        let end = if matches!(lang, "python" | "go") {
            ""
        } else {
            ";"
        };
        for line in &f.body {
            out.push_str(&format!("{pad}    {line}{end}\n"));
        }
        for inner in &f.inner {
            render_fun(lang, inner, depth + 1, None, out);
        }
        if lang != "python" {
            out.push_str(&format!("{pad}}}\n"));
        }
    }

    fn render_class(lang: &str, c: &Class, depth: usize, out: &mut String) {
        let pad = "    ".repeat(depth);
        let name = &c.name;
        if lang == "go" {
            out.push_str(&format!("type {name} struct{{ n{name} int }}\n"));
            for m in &c.members {
                out.push('\n');
                render_fun(lang, m, 0, Some(name), out);
            }
            return;
        }
        match lang {
            "python" => out.push_str(&format!("{pad}class {name}:\n{pad}    attr{name} = 1\n")),
            "rust" => out.push_str(&format!("{pad}impl {name} {{\n")),
            _ => out.push_str(&format!("{pad}class {name} {{\n")),
        }
        for m in &c.members {
            render_fun(lang, m, depth + 1, Some(name), out);
        }
        for inner in &c.inner {
            render_class(lang, inner, depth + 1, out);
        }
        if lang != "python" {
            out.push_str(&format!("{pad}}}\n"));
        }
    }

    fn render(lang: &str, doc: &[Node]) -> String {
        let mut parts = Vec::new();
        if lang == "go" {
            parts.push("package p\n".to_owned());
        }
        for node in doc {
            let mut out = String::new();
            match node {
                Node::Loose(text) => out.push_str(&format!("{text}\n")),
                Node::Fun(f) => render_fun(lang, f, 0, None, &mut out),
                Node::Class(c) => render_class(lang, c, 0, &mut out),
                Node::Block(funs) => {
                    let python = lang == "python";
                    out.push_str(if python {
                        "if FLAG:\n"
                    } else {
                        "if (FLAG) {\n"
                    });
                    funs.iter()
                        .for_each(|f| render_fun(lang, f, 1, None, &mut out));
                    if !python {
                        out.push_str("}\n");
                    }
                }
            }
            parts.push(out);
        }
        parts.join("\n")
    }

    // ---- The generator.

    fn fates() -> impl Strategy<Value = Fate> {
        prop_oneof![
            5 => Just(ALL),
            1 => Just([false, true, false]),
            1 => Just([false, false, true]),
            1 => Just([true, false, true]),
            1 => Just([true, true, false]),
            1 => Just([true, false, false]),
        ]
    }

    /// A function's fate and which sides edit it.
    type FunSpec = (Fate, [bool; 2]);

    fn funs() -> impl Strategy<Value = FunSpec> {
        (fates(), any::<[bool; 2]>())
    }

    /// The one member name two classes have.
    const SHARED: &str = "shared";

    /// Hands out ids, so no two items share a line, nor (but for [`SHARED`]
    /// members) a name.
    struct Ids(usize);

    impl Ids {
        fn next(&mut self) -> usize {
            self.0 += 1;
            self.0
        }

        fn fun(&mut self, prefix: &str, (fate, edits): FunSpec) -> FunItem {
            let id = self.next();
            // A definition one side adds or deletes is edited by neither.
            let edit = |on: bool, line: &str| (on && fate == ALL).then(|| format!("{line}{id}()"));
            FunItem {
                name: format!("{prefix}{id}"),
                body: id,
                fate,
                edits: [edit(edits[0], "ours"), edit(edits[1], "theirs")],
            }
        }

        fn class(&mut self, fate: Fate, members: &[FunSpec]) -> Item {
            let name = format!("K{}", self.next());
            // The members of an added or deleted class follow it.
            let own = |f: Fate| if fate == ALL { f } else { fate };
            let members = members
                .iter()
                .map(|&(f, edits)| self.fun("m", (own(f), edits)))
                .collect();
            Item::Class(name, fate, members)
        }

        fn loose(&mut self, lang: &str, statement: bool, fate: Fate) -> Item {
            let id = self.next();
            let text = match lang {
                "typescript" if statement => format!("tick{id}();"),
                "python" if statement => format!("tick{id}()"),
                "python" => format!("# note {id}"),
                _ => format!("// note {id}"),
            };
            Item::Loose(text, fate)
        }
    }

    fn models() -> impl Strategy<Value = Model> {
        let item = (0usize..4, funs(), prop::collection::vec(funs(), 0..4));
        (
            0usize..LANGS.len(),
            prop::collection::vec(item, 1..6),
            prop::collection::vec(funs(), 0..3),
            any::<bool>(),
            any::<[prop::sample::Index; 4]>(),
        )
            .prop_map(|(lang, specs, block, ours_adds, places)| {
                let lang = LANGS[lang];
                let mut ids = Ids(0);
                let mut items: Vec<Item> = specs
                    .iter()
                    .map(|(kind, fun, members)| match kind {
                        0 | 1 => ids.loose(lang, *kind == 0, fun.0),
                        2 if lang != "java" => Item::Fun(ids.fun("f", *fun)),
                        _ => ids.class(fun.0, members),
                    })
                    .collect();
                // Always: two classes that stay, one with an added member,
                // and (but in Java) a function that stays.
                let added = [false, ours_adds, !ours_adds];
                // Both classes had a `shared` member; one side deletes the
                // second's, so only a count per name tells it moved there.
                let lost = [true, !ours_adds, ours_adds];
                let mut always = vec![
                    ids.class(
                        ALL,
                        &[(ALL, [true, false]), (added, [false; 2]), (ALL, [false; 2])],
                    ),
                    ids.class(ALL, &[(lost, [false; 2])]),
                ];
                for (class, k) in always.iter_mut().zip([2, 0]) {
                    if let Item::Class(_, _, members) = class {
                        members[k].name = SHARED.to_owned();
                    }
                }
                if lang != "java" {
                    always.push(Item::Fun(ids.fun("f", (ALL, [false, true]))));
                }
                if matches!(lang, "typescript" | "python") {
                    let mut funs = vec![ids.fun("g", (ALL, [true; 2]))];
                    funs.extend(block.into_iter().map(|f| ids.fun("g", f)));
                    always.push(Item::Block(funs));
                }
                for (item, place) in always.into_iter().zip(places) {
                    items.insert(place.index(items.len() + 1), item);
                }
                Model { lang, items }
            })
    }

    /// One side deletes (or renames) a definition the other side's edit
    /// starts to use: the merge of the two leaves the use dangling.
    fn dangling() -> impl Strategy<Value = Model> {
        (models(), any::<[bool; 2]>()).prop_map(|(mut m, [ours_deletes, renames])| {
            let mut ids = Ids(1000);
            let kept = [true, !ours_deletes, ours_deletes];
            let added = [false, ours_deletes, !ours_deletes];
            let user_side = usize::from(ours_deletes);
            let mut user = ids.fun("f", (ALL, [false; 2]));
            let gone = ids.fun("f", (kept, [false; 2]));
            let renamed = FunItem {
                name: "renamed1".to_owned(),
                fate: added,
                ..gone.clone()
            };
            if m.lang == "java" {
                let class = |name: &str, f: FunItem| Item::Class(name.to_owned(), f.fate, vec![f]);
                user.edits[user_side] = Some("new Gone()".to_owned());
                m.items.push(class("Gone", gone));
                m.items.push(class("User", user));
                if renames {
                    m.items.push(class("Renamed", renamed));
                }
            } else {
                user.edits[user_side] = Some(format!("{}()", gone.name));
                m.items.extend([gone, user].map(Item::Fun));
                if renames {
                    m.items.push(Item::Fun(renamed));
                }
            }
            m
        })
    }

    // ---- Running the code under test.

    /// Validate `merged` with the emitted names as given.
    fn run(
        lang: Language,
        [base, ours, theirs]: [&str; 3],
        merged: &str,
        (nested, top_level, members): (&Names, &Names, Option<&Names>),
    ) -> Option<Result<Vec<Entity>, Rejection>> {
        let parse = |s| parse_with_tree(lang, s).ok();
        let parsed = [parse(base)?, parse(ours)?, parse(theirs)?];
        let [b, o, t] = parsed.each_ref().map(|p| &p.entities[..]);
        let src = Sources { base, ours, theirs };
        let changes = match_entities_with(b, o, t, src, &MatchOptions::for_language(lang));
        let loose = [
            loose_lines(b, base),
            loose_lines(o, ours),
            loose_lines(t, theirs),
        ];
        let inputs = Inputs {
            lang,
            src,
            loose: loose.each_ref(),
            base: b,
            ours: o,
            theirs: t,
            changes: &changes,
            parsed: parsed.each_ref(),
        };
        let members = members.map(|m| &m[..]);
        Some(validate(&inputs, merged, nested, top_level, members))
    }

    /// Validate `merged` as the result of the model's merge.
    fn check(m: &Model, merged: &str) -> Result<Vec<Entity>, Rejection> {
        let lang = Language::from_name(m.lang).expect("a known language");
        let [b, o, t] = [0, 1, 2].map(|v| render(m.lang, &m.doc(v)));
        let (nested, top) = m.emitted();
        run(lang, [&b, &o, &t], merged, (&nested, &top, None)).expect("the inputs parse")
    }

    fn context(m: &Model, merged: &str) -> String {
        let [b, o, t] = [0, 1, 2].map(|v| render(m.lang, &m.doc(v)));
        format!(
            "{}\n--- base\n{b}--- ours\n{o}--- theirs\n{t}--- result\n{merged}",
            m.lang
        )
    }

    // ---- The corruptions.

    const PARSE: &[Rejection] = &[Rejection::ParseError];
    const MISPLACED: &[Rejection] = &[Rejection::MisplacedCode];
    const DUPLICATE: &[Rejection] = &[Rejection::DuplicateDefinition];
    /// A repeated class repeats its closer, which counts as loose code.
    const CLASS_TWICE: &[Rejection] = &[Rejection::MisplacedCode, Rejection::DuplicateDefinition];

    /// Every corruption of the right result, one random target per kind: its
    /// label, the corrupted text and the rejections the module doc allows.
    fn corruptions(m: &Model, pick: usize) -> Vec<(&'static str, String, &'static [Rejection])> {
        let doc = m.doc(RIGHT);
        let untouched = m.untouched();
        let mut out = Vec::new();
        let choose = |all: Vec<usize>| (!all.is_empty()).then(|| all[pick % all.len()]);
        let at = |want: fn(&Node) -> bool| -> Vec<usize> {
            (0..doc.len()).filter(|&i| want(&doc[i])).collect()
        };
        let mut push = |label, doc: &[Node], want| out.push((label, render(m.lang, doc), want));
        let edited = |i: usize, f: &dyn Fn(&mut Node)| {
            let mut d = doc.clone();
            f(&mut d[i]);
            d
        };
        let without = |i: usize| {
            let mut d = doc.clone();
            d.remove(i);
            d
        };
        let twice = |i: usize| {
            let mut d = doc.clone();
            d.insert(i, doc[i].clone());
            d
        };

        // Loose code.
        let loose = at(|n| matches!(n, Node::Loose(_)));
        if let Some(i) = choose(loose.clone()) {
            push("repeat loose", &twice(i), MISPLACED);
        }
        let kept = |i: &usize| matches!(&doc[*i], Node::Loose(l) if untouched.contains(&l[..]));
        if let Some(i) = choose(loose.into_iter().filter(kept).collect()) {
            push("drop loose", &without(i), MISPLACED);
            let rewrite = |n: &mut Node| {
                if let Node::Loose(l) = n {
                    *l = l.replace("note ", "lost ").replace("tick", "lost");
                }
            };
            push("rewrite loose", &edited(i, &rewrite), MISPLACED);
        }

        // Top-level functions.
        let blocks = at(|n| matches!(n, Node::Block(_)));
        let classes = at(|n| matches!(n, Node::Class(_)));
        let functions = at(|n| matches!(n, Node::Fun(_)));
        if let Some(i) = choose(functions.clone()) {
            let Node::Fun(fun) = &doc[i] else {
                unreachable!("a function")
            };
            push("drop function", &without(i), MISPLACED);
            push("repeat function", &twice(i), DUPLICATE);
            let rename = |n: &mut Node| {
                if let Node::Fun(f) = n {
                    f.name = "stray".to_owned();
                }
            };
            push("rename function", &edited(i, &rename), MISPLACED);
            let into = |j: usize| {
                let mut d = edited(j, &|n| match n {
                    Node::Block(funs) => funs.push(fun.clone()),
                    Node::Class(c) => c.members.push(fun.clone()),
                    Node::Fun(f) => f.inner.push(fun.clone()),
                    Node::Loose(_) => {}
                });
                d.remove(i);
                d
            };
            if let Some(j) = choose(blocks.clone()) {
                push("function into block", &into(j), MISPLACED);
            }
            // A Go method is no lexical part of its type.
            if let Some(j) = choose(classes.clone()).filter(|_| m.lang != "go") {
                push("function into class", &into(j), MISPLACED);
            }
            let others = functions.into_iter().filter(|&j| j != i).collect();
            if let Some(j) = choose(others) {
                let want = if m.lang == "go" { PARSE } else { MISPLACED };
                push("function into function", &into(j), want);
            }
        }

        // Functions in a block.
        if let Some(i) = choose(blocks) {
            let Node::Block(funs) = &doc[i] else {
                unreachable!("a block")
            };
            let k = pick % funs.len();
            let with = |f: &dyn Fn(&mut Vec<Fun>)| {
                edited(i, &|n| {
                    if let Node::Block(funs) = n {
                        f(funs);
                    }
                })
            };
            push(
                "repeat block function",
                &with(&|b| b.insert(k, funs[k].clone())),
                MISPLACED,
            );
            push(
                "rename block function",
                &with(&|b| b[k].name = "stray".to_owned()),
                MISPLACED,
            );
            // An empty block is no Python.
            if funs.len() > 1 {
                let mut d = with(&|b| {
                    b.remove(k);
                });
                push("drop block function", &d, MISPLACED);
                d.push(Node::Fun(funs[k].clone()));
                push("block function out", &d, MISPLACED);
            }
        }

        // Classes and their members.
        if let Some(i) = choose(classes.clone()) {
            push("drop class", &without(i), MISPLACED);
            push("repeat class", &twice(i), CLASS_TWICE);
            let rename = |n: &mut Node| {
                if let Node::Class(c) = n {
                    c.name = "Stray".to_owned();
                }
            };
            push("rename class", &edited(i, &rename), MISPLACED);
            let others = classes.iter().copied().filter(|&j| j != i).collect();
            if let Some(j) = choose(others).filter(|_| m.lang == "java") {
                let mut d = edited(j, &|n| {
                    if let (Node::Class(c), Node::Class(moved)) = (n, &doc[i]) {
                        c.inner.push(moved.clone());
                    }
                });
                d.remove(i);
                push("class into class", &d, MISPLACED);
            }
        }
        // (class, member) of every member.
        let members: Vec<(usize, usize)> = classes
            .iter()
            .flat_map(|&i| match &doc[i] {
                Node::Class(c) => (0..c.members.len()).map(|k| (i, k)).collect(),
                _ => Vec::new(),
            })
            .collect();
        let member = |(i, k): (usize, usize)| match &doc[i] {
            Node::Class(c) => c.members[k].clone(),
            _ => unreachable!("a class"),
        };
        let with = |i: usize, f: &dyn Fn(&mut Vec<Fun>)| {
            edited(i, &|n| {
                if let Node::Class(c) = n {
                    f(&mut c.members);
                }
            })
        };
        let choose_member = |all: &[(usize, usize)]| all.get(pick % all.len().max(1)).copied();
        if let Some((i, k)) = choose_member(&members) {
            let moved = member((i, k));
            push(
                "repeat member",
                &with(i, &|c| c.insert(k, moved.clone())),
                DUPLICATE,
            );
            if m.lang != "go" {
                let gone = with(i, &|c| {
                    c.remove(k);
                });
                let mut d = gone.clone();
                d.push(Node::Fun(moved.clone()));
                push("member to top level", &d, MISPLACED);
                let others = classes.iter().copied().filter(|&j| j != i).collect();
                if let Some(j) = choose(others) {
                    let mut d = gone;
                    if let Node::Class(c) = &mut d[j] {
                        c.members.push(moved);
                    }
                    push("member to another class", &d, MISPLACED);
                }
            }
        }
        if let Some((i, k)) = choose_member(&members) {
            let gone = with(i, &|c| {
                c.remove(k);
            });
            push("drop member", &gone, MISPLACED);
            push(
                "rename member",
                &with(i, &|c| c[k].name = "stray".to_owned()),
                MISPLACED,
            );
        }
        // The member both classes had, in the class that lost it. (A Go
        // method moves by its receiver, which is an edit of its line.)
        let shared = members
            .iter()
            .copied()
            .find(|&at| member(at).name == SHARED);
        let lost = m.items.iter().find_map(|item| match item {
            Item::Class(name, fate, members) if *fate == ALL => members
                .iter()
                .any(|f| f.name == SHARED && f.fate != ALL)
                .then_some(name),
            _ => None,
        });
        let to = doc
            .iter()
            .position(|n| matches!(n, Node::Class(c) if Some(&c.name) == lost));
        if let (Some((i, k)), Some(j), true) = (shared, to, m.lang != "go") {
            let mut d = with(i, &|c| {
                c.remove(k);
            });
            if let Node::Class(c) = &mut d[j] {
                c.members.push(member((i, k)));
            }
            push("shared member to the class that lost it", &d, MISPLACED);
        }
        // A member one side added, nested in a function: no new name.
        let added: Vec<_> = members
            .iter()
            .copied()
            .filter(|&at| !untouched.contains(&member(at).name[..]))
            .collect();
        let hosts = at(|n| matches!(n, Node::Fun(_)));
        if let (Some((i, k)), Some(j), true) =
            (choose_member(&added), choose(hosts), m.lang != "go")
        {
            let mut d = with(i, &|c| {
                c.remove(k);
            });
            if let Node::Fun(f) = &mut d[j] {
                f.inner.push(member((i, k)));
            }
            push("added member into function", &d, MISPLACED);
        }
        let base: Vec<_> = members
            .into_iter()
            .filter(|&at| untouched.contains(&member(at).name[..]))
            .collect();
        if let Some((i, k)) = choose_member(&base) {
            push(
                "drop body line",
                &with(i, &|c| {
                    c[k].body.remove(1);
                }),
                MISPLACED,
            );
            push(
                "rewrite body line",
                &with(i, &|c| c[k].body[1] = "lost()".to_owned()),
                MISPLACED,
            );
        }

        // Broken syntax.
        let right = render(m.lang, &doc);
        let mut lines: Vec<&str> = right.lines().collect();
        lines.insert(pick % (lines.len() + 1), ")");
        out.push(("stray closer", lines.join("\n") + "\n", PARSE));
        out.push(("stray opener", right + "(\n", PARSE));
        out
    }

    /// How often each label came up.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, u32>>);

    impl Counts {
        fn add(&self, label: impl Into<String>) {
            *self.0.borrow_mut().entry(label.into()).or_insert(0) += 1;
        }

        /// Every label came up at least once per `per` cases.
        fn assert_floor(&self, labels: &[&str], cases: u32, per: u32) {
            let counts = self.0.borrow();
            for label in labels {
                let n = counts.get(*label).copied().unwrap_or(0);
                assert!(n > 0 && n >= cases / per, "{label}: {n} in {counts:?}");
            }
        }
    }

    fn run_property<S: Strategy>(
        config: Config,
        strategy: &S,
        test: impl Fn(S::Value) -> Result<(), TestCaseError>,
    ) {
        if let Err(e) = TestRunner::new(config).run(strategy, test) {
            panic!("{e}");
        }
    }

    #[test]
    fn the_right_result_passes_and_its_corruptions_are_rejected() {
        let config = config();
        let cases = config.cases;
        let seen = Counts::default();
        run_property(config, &(models(), any::<u16>()), |(m, pick)| {
            let right = render(m.lang, &m.doc(RIGHT));
            let got = check(&m, &right);
            let Ok(entities) = got else {
                return Err(TestCaseError::fail(format!(
                    "the right result: {got:?}\n{}",
                    context(&m, &right)
                )));
            };
            // The generator's right result defines what the model says.
            let mut names: Vec<_> = entities
                .iter()
                .filter(|e| is_definition(e))
                .map(|e| e.name.clone())
                .collect();
            names.sort();
            prop_assert_eq!(names, m.right_names(), "{}", context(&m, &right));
            seen.add(m.lang);
            for (label, merged, want) in corruptions(&m, pick.into()) {
                let got = check(&m, &merged).map(|_| ());
                prop_assert!(
                    got.is_err_and(|r| want.contains(&r)),
                    "{label}: {got:?}, not {want:?}\n{}",
                    context(&m, &merged)
                );
                seen.add(label);
            }
            Ok(())
        });
        seen.assert_floor(&LANGS, cases, 12);
        // About half of what the fixed seed measures.
        let every_case = [
            "drop class",
            "repeat class",
            "rename class",
            "repeat member",
            "drop member",
            "rename member",
            "drop body line",
            "rewrite body line",
            "stray closer",
            "stray opener",
        ];
        seen.assert_floor(&every_case, cases, 1);
        let most = [
            "drop function",
            "repeat function",
            "rename function",
            "member to top level",
            "member to another class",
            "shared member to the class that lost it",
            "added member into function",
            "function into class",
            "repeat loose",
            "drop loose",
            "rewrite loose",
        ];
        seen.assert_floor(&most, cases, 4);
        let some = [
            "function into block",
            "function into function",
            "repeat block function",
            "rename block function",
            "drop block function",
            "block function out",
            "class into class",
        ];
        seen.assert_floor(&some, cases, 12);
    }

    #[test]
    fn a_use_of_a_name_the_other_side_removed_is_rejected() {
        let config = config();
        let cases = config.cases;
        let seen = Counts::default();
        run_property(config, &dangling(), |m| {
            let merged = render(m.lang, &m.doc(RIGHT));
            let got = check(&m, &merged).map(|_| ());
            let want = Err(Rejection::UnresolvedName);
            prop_assert_eq!(got, want, "{}", context(&m, &merged));
            seen.add(m.lang);
            Ok(())
        });
        seen.assert_floor(&LANGS, cases, 12);
    }

    /// Text spliced into a result: brackets, names' own separators, line
    /// ends and characters of more than one byte.
    fn junk() -> impl Strategy<Value = String> {
        let token = prop::sample::select(vec![
            "é", "\0", "\r\n", "\n", "#2", "/", ".", "(", ")", "{", "}", "\"", "'", "`", "K1",
            "m2", "class ", "def ", "fn ", "func ", "if ", ":", ";", " ", "    ", "世",
        ]);
        prop::collection::vec(token, 0..12).prop_map(|t| t.concat())
    }

    fn cut(s: &str, at: prop::sample::Index) -> usize {
        let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
        *at.get(&ends)
    }

    fn damaged(text: &str, how: u8, at: [prop::sample::Index; 2], junk: &str) -> String {
        let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
        let [i, j] = at.map(|at| at.index(lines.len().max(1)));
        match how {
            0 => return text[..cut(text, at[0])].to_owned(),
            1 => {
                let (head, tail) = text.split_at(cut(text, at[0]));
                return [head, junk, tail].concat();
            }
            2 => return junk.to_owned(),
            3 => return String::new(),
            _ if lines.is_empty() => {}
            4 => {
                lines.remove(i);
            }
            5 => lines.insert(i, lines[j]),
            _ => lines.swap(i, j),
        }
        lines.concat()
    }

    #[test]
    fn never_panics() {
        let config = config();
        let cases = config.cases;
        let seen = Counts::default();
        let name = prop_oneof![
            junk().prop_map(Some),
            Just(None),
            Just(Some("K1".to_owned()))
        ];
        let names = prop::collection::vec([name.clone(), name], 0..4);
        let strategy = (
            models(),
            any::<[[prop::sample::Index; 2]; 4]>(),
            junk(),
            (names.clone(), names.clone(), prop::option::of(names)),
        );
        run_property(
            config,
            &strategy,
            |(m, at, junk, (nested, top, members))| {
                let lang = Language::from_name(m.lang).expect("a known language");
                let texts = [0, 1, 2].map(|v| render(m.lang, &m.doc(v)));
                let [b, o, t] = texts.each_ref().map(String::as_str);
                let right = render(m.lang, &m.doc(RIGHT));
                let own = m.emitted();
                for how in 0..7 {
                    let merged = damaged(&right, how, at[0], &junk);
                    let got = run(lang, [b, o, t], &merged, (&own.0, &own.1, None));
                    seen.add(match got.expect("the inputs parse") {
                        Err(Rejection::ParseError) => "unparsed",
                        _ => "parsed",
                    });
                    let arbitrary = (&nested, &top, members.as_ref());
                    run(lang, [b, o, t], &merged, arbitrary);
                }
                // Truncated inputs count only when they still parse.
                let mut short = [b, o, t];
                for (s, at) in short.iter_mut().zip(&at[1..]) {
                    *s = &s[..cut(s, at[0])];
                }
                for inputs in [short, [short[0], o, t], [b, short[1], t], [b, o, short[2]]] {
                    if run(lang, inputs, &right, (&own.0, &own.1, None)).is_some() {
                        seen.add("truncated input");
                    }
                }
                Ok(())
            },
        );
        seen.assert_floor(&["parsed", "unparsed"], cases, 1);
        seen.assert_floor(&["truncated input"], cases, 2);
    }
}
