//! A statement that stands several times, of which a clean merge lost a copy.
//!
//! ```js
//! b();      // ours moves this copy below `c();`,
//! a();
//! b();      // and theirs this one
//! c();
//! b();
//! ```
//!
//! Each side takes out another copy, and the line merge does both. What they
//! put below `c();` looks like one and the same addition, so it comes once: two
//! copies are left where every version has three.
//!
//! Copies are counted in the block they stand in. Unless both sides took some
//! out, no right merge has fewer there than each of the three versions: then a
//! conflict is the answer. Nothing tells that from two sides that each replace
//! another copy by the same new code, and there too a person has to look.
//! Across blocks it says nothing: each side can delete another block with the
//! statement in it, and both write it in a third one, where it belongs once.
//!
//! Each side has to move a copy, so a function that one side left as it was has
//! lost none, and most merges need no look at the result. What a side edited in
//! a function or class within it doesn't count. What it edited in another block
//! does, and comments and empty lines: a copy can move past one. Where nested
//! code isn't indented, a line merge can take a line of one block for the same
//! line of another, so there the result is always read.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use tree_sitter::Node;

use super::in_body::{self, Function, Statement};
use super::{code_line, Sources};
use crate::parse::{parse_with_tree, Parsed};
use crate::{EntityKind, Language};

#[cfg(test)]
mod tests;

/// A block and a statement in it, both hashed.
type Key = (u64, u64);

/// Whether `merged`, a clean text, has fewer copies of a statement in one block
/// than each version has there, though a side took none out. `tops` has the
/// statements at the top level of the three versions.
pub(super) fn lost_copy(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    tops: &[Vec<(Node, &str)>; 3],
    merged: &str,
) -> bool {
    let [base, ours, theirs] = parses;
    let [n, in_ours, in_theirs] = tops.each_ref().map(|top| times(top));
    // Each side has to move a copy: at the top level, or both in one part.
    let repeats = n.values().any(|n| *n > 1);
    let both_edit = n
        .keys()
        .any(|text| !in_ours.contains_key(text) && !in_theirs.contains_key(text));
    if !repeats && !both_edit {
        return false;
    }
    // Most parts are the same in all versions, and need no look inside.
    let same: HashSet<&str> = {
        let once = |n: &HashMap<&str, usize>, text: &str| n.get(text) == Some(&1);
        let in_all = |text: &&str| [&n, &in_ours, &in_theirs].iter().all(|n| once(n, text));
        n.keys().copied().filter(in_all).collect()
    };
    let all = |tree, src| {
        let mut own: HashMap<u64, DefaultHasher> = HashMap::new();
        let file = vec![Function::file(tree, src)];
        let found = in_body::statements_and_text(file, &same, src, |named, text| {
            text.hash(own.entry(named).or_default());
        });
        (found, own)
    };
    let (was, own) = all(&base.tree, src.base);
    let in_base = counts(&was);
    if in_base.values().all(|n| *n < 2) {
        return false;
    }
    let (ours, own_ours) = all(&ours.tree, src.ours);
    let (theirs, own_theirs) = all(&theirs.tree, src.theirs);
    let [ours, theirs] = [ours, theirs].map(|v| counts(&v));
    let flat = OnceCell::new();
    let can_lose = |s: &Statement| {
        let text = |own: &HashMap<u64, DefaultHasher>| own.get(&s.named()).map(Hasher::finish);
        let was = text(&own);
        text(&own_ours) != was && text(&own_theirs) != was
            || *flat.get_or_init(|| tops.iter().any(|top| is_flat(top)))
    };
    // Imports merge as a set.
    let is_code = |s: &Statement| {
        let at = base
            .entities
            .partition_point(|e| e.span.end <= s.header.start);
        let import = base
            .entities
            .get(at)
            .is_some_and(|e| e.kind == EntityKind::Import);
        let text = src.base.get(s.header.clone()).unwrap_or_default();
        !import && text.lines().any(|l| code_line(l).is_some())
    };
    let mut least: HashMap<Key, usize> = HashMap::new();
    for s in &was {
        let n = |side: &HashMap<Key, usize>| side.get(&s.key()).copied().unwrap_or(0);
        let [n, o, t] = [&in_base, &ours, &theirs].map(n);
        if n > 1 && o.max(t) >= n && o.min(t) > 0 && can_lose(s) && is_code(s) {
            least.insert(s.key(), n.min(o).min(t));
        }
    }
    if least.is_empty() {
        return false;
    }
    #[cfg(test)]
    tests::count();
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = counts(&all(&result.tree, merged).0);
    least
        .iter()
        .any(|(key, n)| result.get(key).copied().unwrap_or(0) < *n)
}

/// How often each statement or definition at the top level occurs.
fn times<'s>(top: &[(Node, &'s str)]) -> HashMap<&'s str, usize> {
    let mut n = HashMap::new();
    for (_, text) in top {
        *n.entry(*text).or_default() += 1;
    }
    n
}

/// Whether a line within a statement begins where the lines at the top level do,
/// other than one that closes a bracket, or a statement begins elsewhere.
fn is_flat(top: &[(Node, &str)]) -> bool {
    top.iter().any(|(node, text)| {
        let at_edge =
            |line: &str| !line.is_empty() && !line.starts_with([' ', '\t', '}', ')', ']']);
        node.start_position().column > 0 || text.lines().skip(1).any(at_edge)
    })
}

/// How often each statement occurs in each block.
fn counts(statements: &[Statement]) -> HashMap<Key, usize> {
    let mut n = HashMap::new();
    for s in statements {
        *n.entry(s.key()).or_default() += 1;
    }
    n
}
