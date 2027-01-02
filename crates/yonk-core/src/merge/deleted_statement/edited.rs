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
/// the other deleted. A 3-way merge never does, unless it mistook the edited
/// copy for an addition.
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
    let has = now.each_ref().map(|v| keys(v));
    // Gone from both sides: one deleted it, the other edited it. Nearly always
    // none.
    let gone = |s: &Nameless| has.iter().all(|side| !side.contains(&s.key));
    if !was.iter().any(gone) {
        return false;
    }
    let [ours, theirs] = [&now[0], &now[1]].map(|side| edits(&was, side));
    let (Some(ours), Some(theirs)) = (ours, theirs) else {
        // Too many to compare: don't trust the clean merge.
        return true;
    };
    let kept: Vec<Key> = (0..was.len())
        .filter(|&i| gone(&was[i]))
        .filter_map(|i| match (ours[i], theirs[i]) {
            (Some(edit), None) if !has[1].contains(&edit) => Some(edit),
            (None, Some(edit)) if !has[0].contains(&edit) => Some(edit),
            _ => None,
        })
        .collect();
    if kept.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = keys(&nameless(&result.tree, merged, &same));
    kept.iter().any(|edit| result.contains(edit))
}

/// What `side` made of each statement in `was`: the new statement most like it
/// in the same function or class, each taken once. `None` when there are too
/// many to compare.
fn edits(was: &[Nameless], side: &[Nameless]) -> Option<Vec<Option<Key>>> {
    let mut found = vec![None; was.len()];
    let (before, after) = (keys(was), keys(side));
    let changed = |v: &[Nameless], other: &HashSet<Key>| -> Vec<usize> {
        let new = |&i: &usize| !other.contains(&v[i].key);
        (0..v.len()).filter(new).collect()
    };
    let old = changed(was, &after);
    let mut new: HashMap<u64, Vec<usize>> = HashMap::new();
    for j in changed(side, &before) {
        new.entry(side[j].key.0).or_default().push(j);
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
    let mut taken = HashSet::new();
    for (_, i, j) in pairs {
        if found[i].is_none() && taken.insert(j) {
            found[i] = Some(side[j].key);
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

fn keys(statements: &[Nameless]) -> HashSet<Key> {
    statements.iter().map(|s| s.key).collect()
}
