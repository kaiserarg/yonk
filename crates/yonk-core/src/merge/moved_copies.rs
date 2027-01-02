//! Whether a side moved a definition, where the file holds another one twice.
//!
//! Two empty `impl K` blocks have one name and one text, so they pair by
//! number. When a side renames the first, its only `impl K` pairs with base's
//! first and the renamed one with base's second: they seem to have changed
//! places, and a function between them to have moved, though nothing did.

use crate::matching::{EntityChange, Side};
use crate::merge::family;
use crate::{Entity, EntityKind};

/// Whether `c`, which the matcher calls moved on `side`, changed places there
/// with another definition. Copies are told apart by nothing but their place,
/// so `c` passed one only if more of them stand before it, or after it, than
/// in base. A class is a copy of any other one of its name: its members
/// have entities of their own, which show a move.
pub(super) fn moved(
    changes: &[EntityChange],
    base: &[Entity],
    text: &str,
    c: &EntityChange,
    side: fn(&EntityChange) -> &Side,
) -> bool {
    let places = |c: &EntityChange| Some((c.base?, side(c).index?));
    let Some((was, now)) = places(c) else {
        return true;
    };
    let code = |i: usize| {
        let e = base.get(i)?;
        let own = match e.kind == EntityKind::Class {
            true => "",
            false => text.get(e.span.clone())?.trim(),
        };
        Some((e.kind, family(&e.name), own))
    };
    let copies = |a: usize, b: usize| a == b || code(a).is_some_and(|a| Some(a) == code(b));
    let pairs: Vec<(usize, usize)> = changes.iter().filter_map(places).collect();
    let single = |i: usize| (0..base.len()).all(|j| j == i || !copies(i, j));
    let mut passed = pairs
        .iter()
        .filter(|&&(b, s)| (b < was) != (s < now))
        .peekable();
    // It moved in another way, such as into another scope.
    if passed.peek().is_none() {
        return true;
    }
    passed.any(|&(b, s)| match (single(was), single(b)) {
        (true, _) => shifted(&pairs, |i| copies(i, b), (was, now), base.len()),
        (_, true) => shifted(&pairs, |i| copies(i, was), (b, s), base.len()),
        _ => true,
    })
}

/// Whether more of the definitions that `copy` picks by their index in base
/// stand before `at` (its places in base and on the side) than in base, or
/// more after it.
fn shifted(
    pairs: &[(usize, usize)],
    copy: impl Fn(usize) -> bool,
    (was, now): (usize, usize),
    len: usize,
) -> bool {
    let before = (0..was).filter(|&i| copy(i)).count();
    let after = (was + 1..len).filter(|&i| copy(i)).count();
    let kept = |first| {
        let on_this_side = |(b, s): &&(usize, usize)| copy(*b) && (*s < now) == first;
        pairs.iter().filter(on_this_side).count()
    };
    kept(true) > before || kept(false) > after
}

#[cfg(test)]
mod tests {
    use super::moved;
    use crate::matching::{match_entities_with, Change, MatchOptions, Sources};
    use crate::parse::parse_entities;
    use crate::Language;

    /// The definitions of base and ours (`K` an empty `impl`, `Km` one with a
    /// member, `f` and `g` functions) and those that ours moved.
    #[test]
    fn a_function_between_copies_moves_only_past_one() {
        let rust = Language::from_name("rust").unwrap();
        let file = |names: &str| -> String {
            let item = |name: &str| match name {
                "K" | "L" => format!("impl {name} {{\n}}\n"),
                "Km" => "impl K {\n  fn m() {\n    m_a();\n    m_b();\n  }\n}\n".into(),
                _ => format!("fn {name}() {{\n  {name}_a();\n  {name}_b();\n}}\n"),
            };
            names.split(' ').map(item).collect()
        };
        for (base, ours, want) in [
            // The first copy is renamed or deleted, or the second one.
            ("f K g K", "f L g K", ""),
            ("f K g K", "f g K", ""),
            ("f K g K", "f K g", ""),
            ("f K g Km", "f L g Km", ""),
            // `g` passed a copy, or both.
            ("K g Km", "Km g K", "g m"),
            ("K g Km", "g K Km", "g"),
            ("K g K", "g K K", "g"),
            ("K K g", "g K K", "g"),
            ("K K g", "g K", "g"),
            // Without copies any other order is a move.
            ("K f g", "K g f", "f g"),
        ] {
            let texts = [base, ours].map(file);
            let [b, o] = texts.each_ref().map(|t| parse_entities(rust, t).unwrap());
            let src = Sources {
                base: &texts[0],
                ours: &texts[1],
                theirs: &texts[0],
            };
            let changes = match_entities_with(&b, &o, &b, src, &MatchOptions::for_language(rust));
            let found: Vec<&str> = changes
                .iter()
                .filter(|c| c.ours.change == Change::Moved)
                .filter(|c| moved(&changes, &b, src.base, c, |c| &c.ours))
                .map(|c| c.name.as_str())
                .collect();
            // The matcher calls one of two definitions that swapped moved.
            let fits = match want {
                "" => found.is_empty(),
                _ => {
                    !found.is_empty()
                        && found.iter().all(|n| want.contains(n) || n.starts_with('K'))
                }
            };
            assert!(fits, "{base} to {ours}: {found:?}");
        }
    }
}
