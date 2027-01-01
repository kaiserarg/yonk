//! An edit that a clean merge wrote into another definition than the one the
//! side edited.
//!
//! Git's line merge lines each side up with base on its own. When one side adds
//! a copy of a definition above it, the diff can pair base's definition with
//! the copy, and the other side's edit lands there: the copy has a change that
//! nobody made to it and the definition has lost it. No line is missing and
//! every definition is there, so only a look at each definition can tell.

use super::{family, from_header, is_container, renamed_containers, short_name, split_member};
use super::{EntityChange, EntityKind, Sources};
use crate::line::{diff_ranges, DiffAlgorithm};
use crate::parse::{parse_entities, Parsed};
use crate::{Entity, Language};
use std::collections::HashMap;

/// A definition's kind, scope (by its name in base) and name.
type Key<'a> = (EntityKind, &'a str, &'a str);

/// The codes of the definitions that share a key, in order, in base, ours,
/// theirs and the merge.
type Codes<'a> = [Vec<&'a str>; 4];

/// Whether a definition that both sides kept, and at most one of them changed,
/// lacks in `merged` a change that this side made, or has one that nobody made.
///
/// Definitions are known by kind and scoped name. Where several share one (the
/// overloads of a method), they are paired by position if all four texts have
/// as many, else by their headers.
pub(super) fn misplaced_edit(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    merged: &str,
) -> bool {
    let texts = [src.base, src.ours, src.theirs];
    let renamed = renamed_containers(changes, units);
    let mut all: HashMap<Key, Codes> = HashMap::new();
    for (side, (parsed, text)) in parses.into_iter().zip(texts).enumerate() {
        gather(&mut all, side, &parsed.entities, text, &renamed);
    }
    if !all.values().any(|codes| suspect(codes, merged)) {
        return false;
    }
    let Ok(result) = parse_entities(lang, merged) else {
        return false;
    };
    gather(&mut all, 3, &result, merged, &renamed);
    all.iter().any(|((.., name), codes)| wrong(name, codes))
}

fn gather<'a>(
    all: &mut HashMap<Key<'a>, Codes<'a>>,
    side: usize,
    entities: &'a [Entity],
    text: &'a str,
    renamed: &HashMap<&'a str, &'a str>,
) {
    for e in entities {
        if matches!(e.kind, EntityKind::Interstitial | EntityKind::Import) {
            continue;
        }
        let Some(code) = text.get(e.span.clone()) else {
            continue;
        };
        let in_base = |name: &'a str| renamed.get(name).copied().unwrap_or(name);
        let name = in_base(family(&e.name));
        let (scope, name) = split_member(name).unwrap_or(("", name));
        let codes = all.entry((e.kind, in_base(scope), name)).or_default();
        codes[side].push(match is_container(e.kind) {
            true => unclosed(code),
            false => code.trim(),
        });
    }
}

/// Whether the definitions of one key may be wrong in `merged`, without
/// parsing it: the code they should have isn't there, or the one that a side
/// replaced still is.
fn suspect([b, o, t, _]: &Codes, merged: &str) -> bool {
    if b.is_empty() || o.is_empty() || t.is_empty() {
        return false;
    }
    if b.len() != o.len() || b.len() != t.len() {
        return true;
    }
    b.iter().zip(o).zip(t).any(|((b, o), t)| {
        expected(b, o, t)
            .is_some_and(|want| !merged.contains(want) || (want != *b && merged.contains(b)))
    })
}

/// The code of a definition that at most one side changed.
fn expected<'a>(b: &'a str, o: &'a str, t: &'a str) -> Option<&'a str> {
    if o == b {
        Some(t)
    } else if t == b || o == t {
        Some(o)
    } else {
        None
    }
}

fn wrong<'a>(name: &str, [b, o, t, m]: &Codes<'a>) -> bool {
    if b.is_empty() || o.is_empty() || t.is_empty() || m.is_empty() {
        return false;
    }
    if [o, t, m].iter().all(|v| v.len() == b.len()) {
        let mut each = b.iter().zip(o).zip(t).zip(m);
        return each
            .any(|(((b, o), t), m)| expected(b, o, t).is_some_and(|want| undone(b, want, m)));
    }
    // By header, where that is enough to know a definition by.
    b.iter().any(|code| {
        let header = header(code, name);
        let same = |v: &[&'a str]| {
            let mut found = v.iter().filter(|c| self::header(c, name) == header);
            found.next().filter(|_| found.next().is_none()).copied()
        };
        match (same(b), same(o), same(t), same(m)) {
            (Some(b), Some(o), Some(t), Some(m)) => {
                expected(b, o, t).is_some_and(|want| undone(b, want, m))
            }
            _ => false,
        }
    })
}

/// The first line of a definition's own code.
fn header<'a>(code: &'a str, name: &str) -> &'a str {
    let code = from_header(code, short_name(name));
    code.lines().next().unwrap_or_default().trim_end()
}

/// The code of a container without what closes it: whether that is part of the
/// container's entity depends on whether there is a member in between.
fn unclosed(code: &str) -> &str {
    let mut code = code.trim();
    while let Some(rest) = ["pass", "...", "{", "}", ";"]
        .iter()
        .find_map(|end| code.strip_suffix(end))
    {
        code = rest.trim_end();
    }
    code
}

/// Whether `merged` has a change to `base` that nobody made, or has base's
/// lines back where `want`, one side's version, replaced them. Other lines may
/// be right in a definition that a side changed: what the other side did to
/// code that this one moved into it.
fn undone(base: &str, want: &str, merged: &str) -> bool {
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(|l| l.trim_end().to_owned() + "\n")
            .collect()
    };
    let [b, w, m] = [base, want, merged].map(lines);
    if w == m {
        return false;
    }
    if b == w {
        return true;
    }
    let hunks = |to: &[String]| {
        let hunks = diff_ranges(&w.concat(), &to.concat(), DiffAlgorithm::Myers);
        let with = |(at, by): (std::ops::Range<usize>, std::ops::Range<usize>)| {
            (at, to.get(by).unwrap_or_default().to_vec())
        };
        hunks.into_iter().map(with).collect::<Vec<_>>()
    };
    let back = hunks(&b);
    hunks(&m).iter().any(|h| back.contains(h))
}

#[cfg(test)]
mod tests {
    use super::undone;

    #[test]
    fn undone_looks_for_a_change_that_is_gone() {
        let cases = [
            (
                "as the side has it",
                "a\nb\nc\n",
                "a\nX\nc\n",
                "a\nX\nc\n",
                false,
            ),
            (
                "the change is gone",
                "a\nb\nc\n",
                "a\nX\nc\n",
                "a\nb\nc\n",
                true,
            ),
            (
                "one of two is gone",
                "a\nb\nc\nd\n",
                "X\nb\nc\nY\n",
                "X\nb\nc\nd\n",
                true,
            ),
            ("nobody changed it", "a\nb\n", "a\nb\n", "a\nX\n", true),
            (
                "an edit in code moved here",
                "a\n",
                "a\nb\nc\n",
                "a\nX\nc\n",
                false,
            ),
            (
                "other line endings",
                "a\nb\n",
                "a\nX\n",
                "a\r\nX\r\n",
                false,
            ),
        ];
        for (name, base, want, merged, gone) in cases {
            assert_eq!(undone(base, want, merged), gone, "{name}");
        }
    }
}
