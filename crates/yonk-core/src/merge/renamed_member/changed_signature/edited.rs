//! The names whose signatures a side may have changed, read from only the
//! parts of its tree that differ from base's.
//!
//! The versions of a file are nearly the same. A part that base and a side both
//! have at the same place in the tree holds the same definitions, so only the
//! others are read. Of a name whose definitions there are the same in both, the
//! signatures in the whole file are the same too.

use super::{definition, in_name, Key, Signature};
use crate::parse::named_children;
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

type Defined<'a> = HashMap<Key<'a>, HashSet<Signature>>;

/// How deep parts are compared. Deeper ones are read whole: each level reads
/// the text of its parts again, which would be slow in a very deep tree.
const MAX_DEPTH: usize = 64;

/// The names whose signatures in ours or theirs may not be those in base, and
/// that base and that side both define. Some may turn out to be the same; a
/// name that isn't here is the same in all three, or not in both.
pub(super) fn names<'a>(lang: Language, roots: [Node; 3], texts: [&'a str; 3]) -> HashSet<&'a str> {
    let mut out = HashSet::new();
    // By version, the names that it may not define at all.
    let mut doubtful: [HashSet<&str>; 3] = Default::default();
    for side in [1, 2] {
        let found = differing(lang, [roots[0], roots[side]], [texts[0], texts[side]]);
        let [was, is] = &found;
        for key in was.keys().chain(is.keys()) {
            let (before, after) = (was.get(key), is.get(key));
            // C# can write `@name` for a name that is a keyword.
            let name = key.1.trim_start_matches('@');
            // `#make` and `"make"` are never asked for.
            if before == after || !name.chars().all(in_name) {
                continue;
            }
            match (before, after) {
                (None, _) => doubtful[0].insert(name),
                (_, None) => doubtful[side].insert(name),
                _ => out.insert(name),
            };
        }
    }
    // A method that was only added or deleted is in the parts that are the
    // same when it has an overload there.
    for (names, text) in doubtful.iter().zip(texts) {
        if !names.is_empty() {
            let words = text.split(|c| !in_name(c));
            out.extend(words.filter(|word| names.contains(word)));
        }
    }
    out
}

/// The definitions in the parts of two trees that the other one doesn't have.
fn differing<'a>(lang: Language, roots: [Node; 2], texts: [&'a str; 2]) -> [Defined<'a>; 2] {
    let mut out: [Defined; 2] = Default::default();
    // Parts without a counterpart.
    let mut alone: [Vec<Node>; 2] = Default::default();
    let mut pairs = vec![(roots, 0)];
    while let Some((pair, depth)) = pairs.pop() {
        // The decorators count for the function beside them.
        if depth == MAX_DEPTH || pair[0].kind() == "decorated_definition" {
            for (alone, node) in alone.iter_mut().zip(pair) {
                alone.push(node);
            }
            continue;
        }
        for i in [0, 1] {
            read(lang, pair[i], texts[i], &mut out[i]);
        }
        let rest = unmatched(pair.map(named_children), texts);
        let mut partners: HashMap<(u16, &str), Vec<Node>> = HashMap::new();
        let [before, after] = rest;
        for node in before.into_iter().rev() {
            let list = partners.entry(named(node, texts[0])).or_default();
            list.push(node);
        }
        for node in after {
            match partners.get_mut(&named(node, texts[1])).and_then(Vec::pop) {
                Some(partner) => pairs.push(([partner, node], depth + 1)),
                None => alone[1].push(node),
            }
        }
        alone[0].extend(partners.into_values().flatten());
    }
    for i in [0, 1] {
        while let Some(node) = alone[i].pop() {
            read(lang, node, texts[i], &mut out[i]);
            alone[i].extend(named_children(node));
        }
    }
    out
}

fn read<'a>(lang: Language, node: Node, src: &'a str, out: &mut Defined<'a>) {
    #[cfg(test)]
    super::tests::count();
    if let Some((key, signature)) = definition(lang, node, src) {
        out.entry(key).or_default().insert(signature);
    }
}

/// What the partner of a part has to have too. What a definition is called can
/// depend on the name of the class around it, so that is the same in a pair.
fn named<'a>(node: Node, src: &'a str) -> (u16, &'a str) {
    let name = node.child_by_field_name("name");
    (node.kind_id(), name.map_or("", |n| super::text(n, src)))
}

/// Two lists of siblings without the parts that are in both, in any order.
fn unmatched<'t>(lists: [Vec<Node<'t>>; 2], texts: [&str; 2]) -> [Vec<Node<'t>>; 2] {
    let [mut before, mut after] = lists;
    let same = |(a, b): &(&Node, &Node)| {
        // A parser that met an error may read the same text in two ways.
        a.kind_id() == b.kind_id()
            && a.descendant_count() == b.descendant_count()
            && !a.has_error()
            && !b.has_error()
            && super::text(**a, texts[0]) == super::text(**b, texts[1])
    };
    let tail = before.iter().rev().zip(after.iter().rev());
    let tail = tail.take_while(same).count();
    before.truncate(before.len() - tail);
    after.truncate(after.len() - tail);
    let head = before.iter().zip(&after).take_while(same).count();
    before.drain(..head);
    after.drain(..head);
    // One that is left on each side is not the same, or it would be gone.
    if before.is_empty() || after.is_empty() || before.len() == 1 && after.len() == 1 {
        return [before, after];
    }
    let whole = |node: &Node, src| {
        let part = (
            node.kind_id(),
            node.descendant_count(),
            super::text(*node, src),
        );
        (!node.has_error()).then_some(part)
    };
    let mut spare: HashMap<_, usize> = HashMap::new();
    for part in before.iter().filter_map(|n| whole(n, texts[0])) {
        *spare.entry(part).or_default() += 1;
    }
    let mut shared: HashMap<_, usize> = HashMap::new();
    after.retain(|node| {
        let Some(part) = whole(node, texts[1]) else {
            return true;
        };
        match spare.get_mut(&part) {
            Some(left) if *left > 0 => {
                *left -= 1;
                *shared.entry(part).or_default() += 1;
                false
            }
            _ => true,
        }
    });
    before.retain(|node| {
        let left = whole(node, texts[0]).and_then(|part| shared.get_mut(&part));
        match left {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        }
    });
    [before, after]
}
