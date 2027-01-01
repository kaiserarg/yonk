//! Top-level code that one side added and that a clean merge wrote on the wrong
//! side of a statement the file has more than once.
//!
//! ```py
//! class E1: pass  # theirs deletes this
//!
//! if ready:
//!     init()
//!                 # ours adds `class P` here
//! if ready:
//!     init()
//!                 # theirs adds `if ready: other()` here
//! ```
//!
//! A diff can read theirs as the class replaced by the statement, and the
//! second copy edited: the lines are the same. Then `class P` ends up below
//! both copies, though neither side put it there. Git does this, and no check
//! that looks for lines in the text just once can tell the copies apart.
//! [`misplaced`] tells them apart by number, where that is safe: every version
//! has as many of them, and neither side moved one.

use super::{parse_with_tree, HashMap, HashSet, Language, Parsed, Sources};
use tree_sitter::Tree;

/// Where a text has a piece of top-level code, counted in such pieces. One
/// list for each of base, ours, theirs and the merged text.
type Places = [Vec<usize>; 4];

/// The statements and definitions at top level, each with all its text. Not
/// comments, which [`super::comments::misplaced`] looks after.
fn blocks<'a>(tree: &Tree, text: &'a str) -> Vec<&'a str> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|n| !n.is_extra())
        .filter_map(|n| text.get(n.byte_range()))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect()
}

/// Whether a block that one side added stands in `merged` between other copies
/// of a repeated block than on that side.
pub(super) fn misplaced(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let texts = [src.base, src.ours, src.theirs];
    if merged == src.ours || merged == src.theirs {
        return false;
    }
    let mut at: HashMap<&str, Places> = HashMap::new();
    for (v, text) in texts.into_iter().enumerate() {
        for (n, block) in blocks(&parses[v].tree, text).into_iter().enumerate() {
            at.entry(block).or_default()[v].push(n);
        }
    }
    let copied =
        |p: &Places| p[0].len() > 1 && p[1].len() == p[0].len() && p[2].len() == p[0].len();
    // The side that added a block, if just one did, and just once.
    let adder = |p: &Places| match p.each_ref().map(Vec::len) {
        [0, 1, 0, _] => Some(1),
        [0, 0, 1, _] => Some(2),
        _ => None,
    };
    // Most files have no such copies: their merged text isn't parsed.
    if !at.values().any(copied) || !at.values().any(|p| adder(p).is_some()) {
        return false;
    }
    let Ok(parsed) = parse_with_tree(lang, merged) else {
        return false;
    };
    for (n, block) in blocks(&parsed.tree, merged).into_iter().enumerate() {
        if let Some(places) = at.get_mut(block) {
            places[3].push(n);
        }
    }
    // A side that deletes one copy and adds another elsewhere has as many, but
    // the first is then no longer the first.
    let moved = [1, 2].map(|side| moved(&at, side));
    let anchors: Vec<&Places> = at
        .iter()
        .filter(|(block, p)| {
            copied(p) && p[3].len() == p[0].len() && !moved.iter().any(|m| m.contains(*block))
        })
        .map(|(_, p)| p)
        .collect();
    let before = |v: usize, n: usize| {
        let copies = anchors
            .iter()
            .map(move |p| p[v].partition_point(|&c| c < n));
        copies.collect::<Vec<_>>()
    };
    at.values().any(|p| match (adder(p), p[3].as_slice()) {
        (Some(side), &[here]) => before(side, p[side][0]) != before(3, here),
        _ => false,
    })
}

/// The blocks with a copy that `side` has on another side of some other block
/// than base does, of those that it has as often.
fn moved<'a>(at: &HashMap<&'a str, Places>, side: usize) -> HashSet<&'a str> {
    let mut kept: Vec<(usize, usize, &str)> = at
        .iter()
        .filter(|(_, p)| p[0].len() == p[side].len())
        .flat_map(|(block, p)| p[0].iter().zip(&p[side]).map(|(&b, &s)| (b, s, *block)))
        .collect();
    kept.sort_unstable();
    let mut out = HashSet::new();
    let mut last = 0;
    for &(_, place, block) in &kept {
        if place < last {
            out.insert(block);
        }
        last = last.max(place);
    }
    let mut first = usize::MAX;
    for &(_, place, block) in kept.iter().rev() {
        if place > first {
            out.insert(block);
        }
        first = first.min(place);
    }
    out
}
