//! A statement without a name that one side deleted and the other moved and
//! edited, at the top level of a file or in a function, class or block.
//!
//! ```python
//! assert k == 1       # ours deletes this line,
//! go()                # theirs makes it `assert k == 2` and moves it down here
//! ```
//!
//! Git's line merge takes the edited copy for an addition, and is clean with
//! it: the delete is lost. The text no longer tells that it is the deleted
//! statement, so the parent module can't see it. Here the names in it tell.
//! Statements with a key of their own (`limit = 5`) conflict without this.
//!
//! A statement is compared with those of its own function or class, in whatever
//! block they stand there: those of another one are seldom an edit of it.
//!
//! Nothing tells copies of one statement apart, so they are counted: when one
//! side deleted a copy, all but one may be left, edited or not. An edit can also
//! make a statement the same as another one that base has: then a side has more
//! copies of that one than base.
//!
//! When both sides moved the statement and edited it differently, the line merge
//! keeps both edits in the same way. The count tells that too: one statement
//! never becomes two.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use tree_sitter::{Node, Tree};

use super::in_body::{bodies, inside, words, Place};
use super::Sources;
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;

/// The statements looked at. Of the exports, only lists: what a definition or
/// a default exports has a name.
const KINDS: &[&str] = &[
    "assert_statement",
    "delete_statement",
    "do_statement",
    "enhanced_for_statement",
    "export_statement",
    "expression_switch_statement",
    "for_expression",
    "for_in_statement",
    "for_statement",
    "foreach_statement",
    "if_expression",
    "if_statement",
    "lock_statement",
    "loop_expression",
    "match_expression",
    "match_statement",
    "raise_statement",
    "select_statement",
    "switch_expression",
    "switch_statement",
    "synchronized_statement",
    "throw_statement",
    "try_statement",
    "try_with_resources_statement",
    "type_switch_statement",
    "using_statement",
    "while_expression",
    "while_statement",
    "with_statement",
];

/// How many pairs of an old and a new statement are compared at most.
const MAX_PAIRS: usize = 250_000;

/// A statement of one of the [`KINDS`].
struct Nameless<'t, 's> {
    node: Node<'t>,
    src: &'s str,
    key: Key,
}

/// The function or class a statement stands in, and its text, whatever its
/// whitespace. Both hashed: blocks nest, and a text has those of all in it.
type Key = (u64, u64);

/// What a statement is made of.
struct Parts<'s> {
    /// The names in it, and the file that an export list exports from.
    names: HashSet<&'s str>,
    /// Every word and sign in it.
    tokens: HashSet<&'s str>,
}

/// Whether `merged`, a clean text, has a statement that one side edited and
/// the other deleted, or two edits of one statement. A 3-way merge never does,
/// unless it mistook an edited copy for an addition.
pub(super) fn came_back(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let [base, ours, theirs] = parses;
    let same = unchanged([
        (&base.tree, src.base),
        (&ours.tree, src.ours),
        (&theirs.tree, src.theirs),
    ]);
    let was = nameless(&base.tree, src.base, &same);
    if was.is_empty() {
        return false;
    }
    let now = [
        nameless(&ours.tree, src.ours, &same),
        nameless(&theirs.tree, src.theirs, &same),
    ];
    let had = counts(&was);
    let has = now.each_ref().map(|v| counts(v));
    // Fewer on both sides: one deleted it, the other edited it. Nearly always
    // none.
    let gone: HashMap<Key, usize> = had
        .iter()
        .filter(|(key, n)| has.iter().all(|side| count(side, key) < **n))
        .map(|(key, n)| (*key, *n))
        .collect();
    if gone.is_empty() {
        return false;
    }
    let [ours, theirs] = [0, 1].map(|i| edits(&was, &had, &now[i], &has[i]));
    let (Some(ours), Some(theirs)) = (ours, theirs) else {
        // Too many to compare: don't trust the clean merge.
        return true;
    };
    // The statements that one side edited and the other deleted or edited too,
    // with the edits of them, and how many of it all a right merge has at most.
    let none = Vec::new();
    let mut doubted: Vec<(Key, Counts, usize)> = Vec::new();
    for (key, n) in gone {
        let sides = [&ours, &theirs].map(|side| side.get(&key).unwrap_or(&none));
        let deleted = [0, 1].map(|i| n - count(&has[i], &key) - sides[i].len());
        let added = |side: usize, e: &Key| count(&has[side], e) > count(&had, e);
        // An edit that the other side has too is no news to it.
        let news = [0, 1].map(|i| sides[i].iter().any(|e| !added(1 - i, e)));
        if !(0..2).any(|i| news[i] && (deleted[1 - i] > 0 || news[1 - i])) {
            continue;
        }
        let mut edits = Counts::new();
        for i in [0, 1] {
            for e in sides[i] {
                // What the other side has, but not as an edit of this statement,
                // may be one that it added.
                if !added(1 - i, e) || sides[1 - i].contains(e) {
                    let times = sides[i].iter().filter(|other| *other == e).count();
                    let most = edits.entry(*e).or_default();
                    *most = times.max(*most);
                }
            }
        }
        doubted.push((key, edits, n - deleted[0].max(deleted[1])));
    }
    if doubted.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = counts(&nameless(&result.tree, merged, &same));
    doubted.into_iter().any(|(key, edits, most)| {
        let edited = edits.iter().map(|(e, n)| {
            // The copies that all versions have are no edits.
            let others = has.iter().map(|side| count(side, e)).min();
            let others = others.unwrap_or(0).min(count(&had, e));
            count(&result, e).saturating_sub(others).min(*n)
        });
        count(&result, &key) + edited.sum::<usize>() > most
    })
}

/// What `side` made of the statements in `was` that it has no more, or fewer
/// of: for each the new statements most like it in the same function or class,
/// each taken once. `None` when there are too many to compare. `had` and `has`
/// are the [`counts`] of the two.
fn edits(
    was: &[Nameless],
    had: &Counts,
    side: &[Nameless],
    has: &Counts,
) -> Option<HashMap<Key, Vec<Key>>> {
    // As many copies of a statement as are gone; any will do, they are alike.
    let mut left = has.clone();
    let old: Vec<usize> = (0..was.len())
        .filter(|&i| match left.get_mut(&was[i].key) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .collect();
    // And as many copies as `was` has fewer of.
    let mut left = had.clone();
    let mut new: HashMap<u64, Vec<usize>> = HashMap::new();
    for (j, s) in side.iter().enumerate() {
        match left.get_mut(&s.key) {
            Some(n) if *n > 0 => *n -= 1,
            _ => new.entry(s.key.0).or_default().push(j),
        }
    }
    let beside = |i: usize| new.get(&was[i].key.0).map_or(&[][..], Vec::as_slice);
    if old.iter().map(|&i| beside(i).len()).sum::<usize>() > MAX_PAIRS {
        return None;
    }
    let made_of: HashMap<usize, Parts> = old
        .iter()
        .flat_map(|&i| beside(i))
        .map(|&j| (j, parts(&side[j])))
        .collect();
    let lists = |v: &[Nameless], scope: u64| {
        let lists = v.iter().filter(|s| s.key.0 == scope && is_export(s.node));
        lists.count()
    };
    let mut pairs = Vec::new();
    for i in old {
        let new = beside(i);
        if new.is_empty() {
            continue;
        }
        let (node, scope) = (was[i].node, was[i].key.0);
        let a = parts(&was[i]);
        let only_list = is_export(node) && lists(was, scope) == 1 && lists(side, scope) == 1;
        for &j in new {
            if node.kind() != side[j].node.kind() {
                continue;
            }
            if let Some(like) = likeness(&a, &made_of[&j]) {
                pairs.push((Reverse(like), i, j));
            } else if only_list {
                // `export { a };` and `export { b };` share nothing.
                pairs.push((Reverse((0, 0)), i, j));
            }
        }
    }
    pairs.sort_unstable();
    let mut found: HashMap<Key, Vec<Key>> = HashMap::new();
    let (mut edited, mut taken) = (HashSet::new(), HashSet::new());
    for (_, i, j) in pairs {
        if !edited.contains(&i) && taken.insert(j) {
            edited.insert(i);
            found.entry(was[i].key).or_default().push(side[j].key);
        }
    }
    Some(found)
}

/// How much two statements have in common, first in names and then in all
/// tokens. `None` when they share less than half the names of the one with
/// fewer: they are two statements, not one and its edit.
fn likeness(a: &Parts, b: &Parts) -> Option<(usize, usize)> {
    fn share(a: &HashSet<&str>, b: &HashSet<&str>) -> (usize, usize) {
        let both = a.intersection(b).count();
        (both, 2000 * both / (a.len() + b.len()).max(1))
    }
    let (names, by_names) = share(&a.names, &b.names);
    let fewer = a.names.len().min(b.names.len());
    let nameless = a.names.is_empty() && b.names.is_empty();
    (nameless || (names > 0 && names * 2 >= fewer))
        .then(|| (by_names, share(&a.tokens, &b.tokens).1))
}

fn parts<'s>(s: &Nameless<'_, 's>) -> Parts<'s> {
    let mut parts = Parts {
        names: HashSet::new(),
        tokens: HashSet::new(),
    };
    let text = |node: Node| s.src.get(node.byte_range()).unwrap_or("");
    if let Some(from) = s.node.child_by_field_name("source") {
        parts.names.insert(text(from));
    }
    // A stack of its own: an `else if` chain can be as deep as the file is long.
    let mut open = vec![s.node];
    while let Some(node) = open.pop() {
        if node.kind().contains("comment") {
            continue;
        }
        if node.child_count() == 0 {
            parts.tokens.insert(text(node));
            if node.kind().contains("identifier") {
                parts.names.insert(text(node));
            }
        }
        let mut cursor = node.walk();
        open.extend(node.children(&mut cursor));
    }
    parts
}

fn is_export(node: Node) -> bool {
    node.kind() == "export_statement"
}

/// The texts of the top-level nodes that all versions have: nothing in them
/// needs a look.
fn unchanged<'s>(versions: [(&Tree, &'s str); 3]) -> HashSet<&'s str> {
    let [mut same, ours, theirs] = versions.map(|(tree, src)| {
        let root = tree.root_node();
        let mut cursor = root.walk();
        let nodes = root.named_children(&mut cursor);
        let texts = nodes.filter_map(|n| src.get(n.byte_range()));
        texts.collect::<HashSet<_>>()
    });
    same.retain(|text| ours.contains(text) && theirs.contains(text));
    same
}

/// The statements of a file that are of one of the [`KINDS`], without those in
/// top-level nodes whose text is in `same`.
fn nameless<'t, 's>(tree: &'t Tree, src: &'s str, same: &HashSet<&str>) -> Vec<Nameless<'t, 's>> {
    let mut found = Vec::new();
    let root = tree.root_node();
    // A stack of its own: code can nest as deep as the file is long.
    let mut open = vec![(root, Place::default())];
    while let Some((body, place)) = open.pop() {
        let mut cursor = body.walk();
        for node in body.named_children(&mut cursor) {
            let text = src.get(node.byte_range()).unwrap_or_default();
            if let Some(node) = statement(node) {
                let mut hash = DefaultHasher::new();
                words(text, &mut hash);
                let key = (place.named, hash.finish());
                found.push(Nameless { node, src, key });
            }
            if body == root && same.contains(text) {
                continue;
            }
            let mut around = place;
            if let Some(owner) = owner(node).and_then(|n| src.get(n.byte_range())) {
                let mut hash = DefaultHasher::new();
                (around.named, owner).hash(&mut hash);
                around.named = hash.finish();
            }
            let mut start = node.start_byte();
            for b in bodies(node, body.kind()) {
                let header = src.get(start..b.span.start).unwrap_or_default();
                start = b.span.end;
                open.push((b.node, inside(around, &b, header, src)));
            }
        }
    }
    found
}

/// The statement of one of the [`KINDS`] that `node`, a child of a block, is or
/// holds.
fn statement(node: Node) -> Option<Node> {
    let node = match node.kind() {
        // C#'s top-level code; Rust's `if` with more code below it.
        "global_statement" | "expression_statement" => node.named_child(0)?,
        _ => node,
    };
    let has = |field| node.child_by_field_name(field).is_some();
    let named = is_export(node) && (has("declaration") || has("value"));
    (KINDS.contains(&node.kind()) && !named).then_some(node)
}

/// The type whose methods `node` has, where no name tells: methods of two types
/// often have the same name.
fn owner(node: Node) -> Option<Node> {
    match node.kind() {
        "impl_item" => node.child_by_field_name("type"),
        "method_declaration" => node.child_by_field_name("receiver"),
        _ => None,
    }
}

/// How often each statement occurs.
type Counts = HashMap<Key, usize>;

fn counts(statements: &[Nameless]) -> Counts {
    let mut n = Counts::new();
    for s in statements {
        *n.entry(s.key).or_default() += 1;
    }
    n
}

fn count(counts: &Counts, key: &Key) -> usize {
    counts.get(key).copied().unwrap_or(0)
}
