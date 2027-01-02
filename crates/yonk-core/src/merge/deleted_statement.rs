//! A top-level statement or definition that one side deleted and the other moved.
//!
//! ```ts
//! call1();            // ours deletes this line,
//!                     // theirs moves it below `call2();`
//! call2();
//! ```
//!
//! Most such statements are folded into the code around them, so no unit says
//! that they were deleted. Where git's line merge (`git merge-file`'s or `git
//! merge`'s) is clean, its text has the moved copy: the delete is lost. A
//! definition is a unit, and `delete_against_move` in the parent module tells
//! when it moved past another one. Past a statement it counts as unmoved, so
//! it is looked for here too. For the members of a class or a block, see
//! [`member`], and for a statement in a function, [`in_body`].
//!
//! The moved copy may be edited too. For a call, what it calls then tells that
//! it is the deleted one. Not for a call with a key of its own, its callee and
//! first string: `describe('y', ..)` is another call than `describe('x', ..)`,
//! and [`super::renamed_statement`] tells an edit from it. Statements without
//! a name, such as an assert, are found by [`edited`]. Those with a name
//! conflict without this: the name is their key.

use std::collections::{HashMap, HashSet};

use tree_sitter::{Node, Tree};

use super::{code_line, Sources};
use crate::parse::{parse_with_tree, Parsed};
use crate::{EntityKind, Language};

mod edited;
mod in_body;
mod lost_copy;
mod member;
mod twice;

/// Parts of a callee that an edit can change while it stays the same call:
/// `f(1)` in `f(1).stop()`, and the code of a function called where it stands.
const INNER: [&str; 6] = [
    "argument_list",
    "arguments",
    "block",
    "statement_block",
    "type_argument_list",
    "type_arguments",
];

/// Whether `merged`, a clean text, has a statement or definition that stood
/// once in base and that one side deleted or edited while the other kept it
/// once. A 3-way merge never does, unless it mistook the other side's move for
/// an addition. Imports are left out: they merge as a set. The same for a member
/// of a class or a block ([`member::came_back`]), and for a statement that the
/// other side edited ([`edited::came_back`]). And for a statement in a function
/// ([`in_body::came_back`]). For members, the top level and functions, also
/// whether one that both sides moved is there in both places ([`twice`]), and
/// whether `merged` lost a copy of a statement that stands several times
/// ([`lost_copy::lost_copy`]).
pub(super) fn came_back(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let lines = twice::Lines::new(src, merged);
    let [base, ours, theirs] = parses;
    let tops = [
        statements(&base.tree, src.base),
        statements(&ours.tree, src.ours),
        statements(&theirs.tree, src.theirs),
    ];
    statement_came_back(lang, src, base, &tops, merged)
        || member::came_back(lang, src, parses, merged, &lines)
        || edited::came_back(lang, src, parses, merged)
        || in_body::came_back(lang, src, parses, merged, &lines)
        || lost_copy::lost_copy(lang, src, parses, &tops, merged)
}

/// [`came_back`] for the statements at the top level. Also whether `merged` has
/// a call that one side deleted and the other edited. `tops` has the statements
/// of the three versions.
fn statement_came_back(
    lang: Language,
    src: Sources,
    base: &Parsed,
    tops: &[Vec<(Node, &str)>; 3],
    merged: &str,
) -> bool {
    let [was, ours, theirs] = tops;
    let same = [ours, theirs].map(|v| {
        let texts = v.iter().map(|(_, text)| *text);
        texts.collect::<HashSet<_>>()
    });
    let edited = edited_and_deleted(lang, [was, ours, theirs], &same, src);
    let mut gone: Vec<String> = was
        .iter()
        .filter(|(node, text)| {
            let entities = &base.entities;
            let at = entities.partition_point(|e| e.span.end <= node.start_byte());
            same.iter().any(|side| !side.contains(text))
                && entities
                    .get(at)
                    .is_some_and(|e| e.kind != EntityKind::Import)
                && text.lines().any(|l| code_line(l).is_some())
        })
        .map(|(_, text)| words(text))
        .collect();
    if gone.is_empty() && edited.is_empty() {
        return false;
    }
    // An edited function is gone too, but its old text is seldom in the
    // result: the rest, with its parse, runs for few merges only.
    let text = words(merged);
    gone.retain(|s| text.contains(s.as_str()));
    if gone.is_empty() && edited.is_empty() {
        return false;
    }
    let [was, ours, theirs] = [was, ours, theirs].map(|v| counts(v));
    let count = |m: &HashMap<String, usize>, s: &str| m.get(s).copied().unwrap_or(0);
    let deleted: Vec<String> = gone
        .into_iter()
        .filter(|s| count(&was, s) == 1)
        .filter(|s| matches!((count(&ours, s), count(&theirs, s)), (0, 1) | (1, 0)))
        .collect();
    if deleted.is_empty() && edited.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = statements(&result.tree, merged);
    let has_edited = || {
        let calls = calls(lang, &result, merged);
        edited.iter().any(|name| calls.contains_key(name))
    };
    let has_deleted = || {
        let result = counts(&result);
        deleted.iter().any(|s| result.contains_key(s))
    };
    (!edited.is_empty() && has_edited()) || (!deleted.is_empty() && has_deleted())
}

/// What a call calls, as it is written (`true`) and without the [`INNER`]
/// parts. Each finds calls that the other doesn't: in `$('#a').click(f)`, what
/// it was called on tells it from other clicks, or it is what was edited.
type Callee = (bool, String);

/// The calls that stood once in base, that one side deleted, and that the
/// other still has once with another text. `same` has each side's statements.
fn edited_and_deleted(
    lang: Language,
    versions: [&Vec<(Node, &str)>; 3],
    same: &[HashSet<&str>; 2],
    src: Sources,
) -> Vec<Callee> {
    let [was, ours, theirs] = versions;
    // Gone from both sides: one deleted it, the other edited it.
    let gone = |(node, text): &&(Node, &str)| {
        same.iter().all(|side| !side.contains(text))
            && unkeyed_call(lang, *node, src.base).is_some()
    };
    if !was.iter().any(|s| gone(&s)) {
        return Vec::new();
    }
    let [ours, theirs] = [calls(lang, ours, src.ours), calls(lang, theirs, src.theirs)];
    calls(lang, was, src.base)
        .into_iter()
        .filter_map(|(name, text)| {
            let kept = match (ours.get(&name), theirs.get(&name)) {
                (Some(Some(kept)), None) | (None, Some(Some(kept))) => *kept,
                _ => return None,
            };
            (words(kept) != words(text?)).then_some(name)
        })
        .collect()
}

/// The text of each statement that is a call without a key of its own, by what
/// it calls; `None` when several call the same.
fn calls<'s>(
    lang: Language,
    statements: &[(Node, &'s str)],
    src: &str,
) -> HashMap<Callee, Option<&'s str>> {
    let mut found = HashMap::new();
    for (node, text) in statements {
        let Some(callee) = unkeyed_call(lang, *node, src) else {
            continue;
        };
        for whole in [true, false] {
            found
                .entry((whole, callee_text(callee, src, whole)))
                .and_modify(|text| *text = None)
                .or_insert(Some(*text));
        }
    }
    found
}

/// [`call`], unless the parser gives the statement a key of its own. Asked of
/// the node, as a keyed call can be folded into the unit around it.
fn unkeyed_call<'t>(lang: Language, node: Node<'t>, src: &str) -> Option<Node<'t>> {
    call(node).filter(|_| lang.pack().and_then(|p| p.call_key(node, src)).is_none())
}

/// What the statement `node` calls: `a.b` for `await a.b(1);`. In Java no node
/// has just that, so it is the whole call, and [`callee_text`] leaves out what it
/// is given.
fn call(mut node: Node) -> Option<Node> {
    loop {
        node = match node.kind() {
            "call" | "call_expression" | "invocation_expression" => {
                return node.child_by_field_name("function")
            }
            "new_expression" => return node.child_by_field_name("constructor"),
            "object_creation_expression" => return node.child_by_field_name("type"),
            "macro_invocation" => return node.child_by_field_name("macro"),
            "method_invocation" => return Some(node),
            // `void main()` and `!function () { ... }()`.
            "unary_expression" => node.child_by_field_name("argument")?,
            // `debug && log(1)`.
            "binary_expression" => node.child_by_field_name("right")?,
            // `defer` and `go` are Go's, and `stop()?` is Rust's.
            "await"
            | "await_expression"
            | "defer_statement"
            | "expression_statement"
            | "global_statement"
            | "go_statement"
            | "try_expression" => node.named_child(0)?,
            _ => return None,
        };
    }
}

/// The text of `callee` without whitespace and comments, and without the
/// [`INNER`] parts unless it is `whole`.
fn callee_text(callee: Node, src: &str, whole: bool) -> String {
    let mut out = String::new();
    let given = match callee.kind() {
        "method_invocation" => callee.child_by_field_name("arguments"),
        _ => None,
    };
    // A stack of its own: a chain of calls can be as deep as the file is long.
    let mut open = vec![callee];
    while let Some(node) = open.pop() {
        if node.kind().contains("comment")
            || Some(node) == given
            || (!whole && INNER.contains(&node.kind()))
        {
            continue;
        }
        if node.child_count() == 0 {
            out.extend(src.get(node.byte_range()).unwrap_or("").split_whitespace());
            continue;
        }
        let mut cursor = node.walk();
        let from = open.len();
        open.extend(node.children(&mut cursor));
        open[from..].reverse();
    }
    out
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
