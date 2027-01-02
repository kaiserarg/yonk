//! A top-level statement without a name that one side deleted and the other
//! moved and edited.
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

use std::cmp::Reverse;
use std::collections::HashSet;

use tree_sitter::{Node, Tree};

use super::{words, Sources};
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;

/// The statements looked at. Of the exports, only lists: what a definition or
/// a default exports has a name.
const KINDS: &[&str] = &[
    "assert_statement",
    "delete_statement",
    "do_statement",
    "export_statement",
    "for_in_statement",
    "for_statement",
    "foreach_statement",
    "if_statement",
    "match_statement",
    "raise_statement",
    "switch_statement",
    "throw_statement",
    "try_statement",
    "while_statement",
    "with_statement",
];

/// How many pairs of an old and a new statement are compared at most.
const MAX_PAIRS: usize = 250_000;

/// A statement of one of the [`KINDS`].
struct Nameless<'t, 's> {
    node: Node<'t>,
    src: &'s str,
    /// Its text, whatever its whitespace.
    text: String,
}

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
    let was = nameless(&base.tree, src.base);
    if was.is_empty() {
        return false;
    }
    let now = [
        nameless(&ours.tree, src.ours),
        nameless(&theirs.tree, src.theirs),
    ];
    let has = now.each_ref().map(|v| texts(v));
    // Gone from both sides: one deleted it, the other edited it. Nearly always
    // none.
    let gone = |s: &Nameless| has.iter().all(|side| !side.contains(s.text.as_str()));
    if !was.iter().any(gone) {
        return false;
    }
    let [ours, theirs] = [&now[0], &now[1]].map(|side| edits(&was, side));
    let (Some(ours), Some(theirs)) = (ours, theirs) else {
        // Too many to compare: don't trust the clean merge.
        return true;
    };
    let kept: Vec<&str> = (0..was.len())
        .filter(|&i| gone(&was[i]))
        .filter_map(|i| match (ours[i], theirs[i]) {
            (Some(edit), None) if !has[1].contains(edit) => Some(edit),
            (None, Some(edit)) if !has[0].contains(edit) => Some(edit),
            _ => None,
        })
        .collect();
    if kept.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = nameless(&result.tree, merged);
    let result = texts(&result);
    kept.iter().any(|edit| result.contains(edit))
}

/// What `side` made of each statement in `was`: the text of the new statement
/// most like it, each taken once. `None` when there are too many to compare.
fn edits<'a>(was: &[Nameless], side: &'a [Nameless]) -> Option<Vec<Option<&'a str>>> {
    let mut found = vec![None; was.len()];
    let (before, after) = (texts(was), texts(side));
    let changed = |v: &[Nameless], other: &HashSet<&str>| -> Vec<usize> {
        let new = |&i: &usize| !other.contains(v[i].text.as_str());
        (0..v.len()).filter(new).collect()
    };
    let (old, new) = (changed(was, &after), changed(side, &before));
    if old.len().saturating_mul(new.len()) > MAX_PAIRS {
        return None;
    }
    let old: Vec<_> = old.into_iter().map(|i| (i, parts(&was[i]))).collect();
    let new: Vec<_> = new.into_iter().map(|j| (j, parts(&side[j]))).collect();
    let lists = |v: &[Nameless]| v.iter().filter(|s| is_export(s.node)).count();
    let only_list = lists(was) == 1 && lists(side) == 1;
    let mut pairs = Vec::new();
    for (i, a) in &old {
        for (j, b) in &new {
            let node = was[*i].node;
            if node.kind() != side[*j].node.kind() {
                continue;
            }
            if let Some(like) = likeness(a, b) {
                pairs.push((Reverse(like), *i, *j));
            } else if only_list && is_export(node) {
                // `export { a };` and `export { b };` share nothing.
                pairs.push((Reverse((0, 0)), *i, *j));
            }
        }
    }
    pairs.sort_unstable();
    let mut taken = HashSet::new();
    for (_, i, j) in pairs {
        if found[i].is_none() && taken.insert(j) {
            found[i] = Some(side[j].text.as_str());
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

/// The top-level statements of a file that are of one of the [`KINDS`].
fn nameless<'t, 's>(tree: &'t Tree, src: &'s str) -> Vec<Nameless<'t, 's>> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter_map(|n| match n.kind() {
            "global_statement" => n.named_child(0),
            _ => Some(n),
        })
        .filter(|n| KINDS.contains(&n.kind()))
        .filter(|n| {
            let named = ["declaration", "value"];
            !is_export(*n) || named.iter().all(|f| n.child_by_field_name(f).is_none())
        })
        .filter_map(|node| {
            let text = words(src.get(node.byte_range())?);
            Some(Nameless { node, src, text })
        })
        .collect()
}

fn texts<'a>(statements: &'a [Nameless]) -> HashSet<&'a str> {
    statements.iter().map(|s| s.text.as_str()).collect()
}
