//! A top-level statement that one side deleted and the other moved.
//!
//! ```ts
//! call1();            // ours deletes this line,
//!                     // theirs moves it below `call2();`
//! call2();
//! ```
//!
//! Most such statements are folded into the code around them, so no unit says
//! that they were deleted. Where git's line merge (`git merge-file`'s or `git
//! merge`'s) is clean, its text has the moved copy: the delete is lost. For
//! functions and classes, `delete_against_move` in the parent module tells, and
//! for the members of a class or a block, [`member`]. One that was edited too
//! is found by [`edited`].

use std::collections::{HashMap, HashSet};

use tree_sitter::{Node, Tree};

use super::{code_line, Sources};
use crate::parse::{parse_with_tree, Parsed};
use crate::{EntityKind, Language};

mod edited;
mod member;

/// What a statement can be in: code without a name, a unit with a key of its
/// own (`if debug:`, `exports.a = 1`) or a constant (`LIMIT = 1`).
const STATEMENTS: [EntityKind; 3] = [
    EntityKind::Interstitial,
    EntityKind::Statement,
    EntityKind::Constant,
];

/// Whether `merged`, a clean text, has a statement that stood once in base and
/// that one side deleted or edited while the other kept it once. A 3-way merge
/// never does, unless it mistook the other side's move for an addition. The same
/// for a member of a class or a block ([`member::came_back`]), and for a
/// statement that the other side edited ([`edited::came_back`]).
pub(super) fn came_back(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    statement_came_back(lang, src, parses, merged)
        || member::came_back(lang, src, parses, merged)
        || edited::came_back(lang, src, parses, merged)
}

fn statement_came_back(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let [base, ours, theirs] = parses;
    let now = [
        statements(&ours.tree, src.ours),
        statements(&theirs.tree, src.theirs),
    ];
    let same = now.each_ref().map(|v| {
        let texts = v.iter().map(|(_, text)| *text);
        texts.collect::<HashSet<_>>()
    });
    let was = statements(&base.tree, src.base);
    // Nearly always empty: the rest runs for few merges only.
    let gone: Vec<String> = was
        .iter()
        .filter(|(node, text)| {
            let entities = &base.entities;
            let at = entities.partition_point(|e| e.span.end <= node.start_byte());
            same.iter().any(|side| !side.contains(text))
                && entities
                    .get(at)
                    .is_some_and(|e| STATEMENTS.contains(&e.kind))
                && text.lines().any(|l| code_line(l).is_some())
        })
        .map(|(_, text)| words(text))
        .collect();
    if gone.is_empty() {
        return false;
    }
    let [was, ours, theirs] = [&was, &now[0], &now[1]].map(|v| counts(v));
    let count = |m: &HashMap<String, usize>, s: &str| m.get(s).copied().unwrap_or(0);
    let deleted: Vec<String> = gone
        .into_iter()
        .filter(|s| count(&was, s) == 1)
        .filter(|s| matches!((count(&ours, s), count(&theirs, s)), (0, 1) | (1, 0)))
        .collect();
    if deleted.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = counts(&statements(&result.tree, merged));
    deleted.iter().any(|s| result.contains_key(s))
}

/// The top-level nodes of a file with their text, without the comments.
fn statements<'t, 's>(tree: &'t Tree, src: &'s str) -> Vec<(Node<'t>, &'s str)> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|n| !n.is_extra() && !n.kind().contains("comment"))
        .filter_map(|n| Some((n, src.get(n.byte_range())?)))
        .collect()
}

/// How often each statement occurs, whatever its whitespace: one that a side
/// only laid out anew is not deleted.
fn counts(statements: &[(Node, &str)]) -> HashMap<String, usize> {
    let mut n = HashMap::new();
    for (_, text) in statements {
        *n.entry(words(text)).or_default() += 1;
    }
    n
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
