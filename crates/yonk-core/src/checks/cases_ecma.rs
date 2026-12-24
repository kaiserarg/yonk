//! A `case` both sides add to one TS/JS `switch` with different bodies: git
//! keeps both when they land in different places, and only the first can ever
//! match, so one side's branch never runs (bead yonk-7w6v5).
//!
//! Reported only when no single `switch` of base, ours or theirs already has
//! the case twice. Cases are compared by text, and only literals and dotted
//! names count: any other expression may have effects or give a new value each
//! time. When unsure this reports nothing, since the merge driver turns a
//! clean merge with such a finding into a conflict.

use super::{uses_ts, walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use std::collections::HashMap;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        let merged = f.src[MERGED];
        let inputs = [BASE, OURS, THEIRS];
        if !uses_ts(f.lang)
            || !merged.contains("switch")
            || inputs.iter().any(|&v| f.src[v] == merged)
        {
            continue;
        }
        let Some(tree) = f.trees[MERGED].as_deref() else {
            continue;
        };
        let mut found = duplicates(tree, merged);
        found.retain(|d| d.bodies_differ);
        for v in inputs {
            if found.is_empty() {
                break;
            }
            match f.trees[v].as_deref() {
                Some(tree) => {
                    let before = duplicates(tree, f.src[v]);
                    found.retain(|d| before.iter().all(|b| b.key != d.key));
                }
                None => found.clear(),
            }
        }
        for Duplicate {
            key, first, later, ..
        } in found
        {
            let line = |n: Node| n.start_position().row + 1;
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                message: format!(
                    "the merged `switch` has `case {key}` twice with different bodies \
                     (lines {} and {}); only the first can match",
                    line(first),
                    line(later)
                ),
                symbol: format!("case {key}"),
                side: None,
            });
        }
    }
}

/// A case one `switch` has more than once.
struct Duplicate<'t> {
    key: String,
    first: Node<'t>,
    /// The first later case whose body differs from `first`'s, else the
    /// second case.
    later: Node<'t>,
    bodies_differ: bool,
}

/// Every repeated case of each `switch` in `tree`, one entry per `switch` and
/// key. A nested `switch` is a `switch` of its own.
fn duplicates<'t>(tree: &'t Tree, src: &str) -> Vec<Duplicate<'t>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        if node.kind() == "switch_body" {
            duplicates_in(node, src, &mut out);
        }
    });
    out
}

fn duplicates_in<'t>(switch: Node<'t>, src: &str, out: &mut Vec<Duplicate<'t>>) {
    let mut cursor = switch.walk();
    // Each case (or default) with the statements it runs, up to the next one.
    let arms: Vec<(Node<'t>, Vec<Node<'t>>)> = switch
        .named_children(&mut cursor)
        .filter(|n| matches!(n.kind(), "switch_case" | "switch_default"))
        .map(|n| (n, split(n).1))
        .collect();
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (arm, _)) in arms.iter().enumerate() {
        if let Some(key) = case_key(*arm, src) {
            groups.entry(key).or_default().push(i);
        }
    }
    groups.retain(|_, at| at.len() > 1);
    if groups.is_empty() {
        return;
    }
    // An empty case falls through to the next one that has statements.
    let mut runs: Vec<usize> = (0..arms.len()).collect();
    let mut next = None;
    for (i, run) in runs.iter_mut().enumerate().rev() {
        if arms.get(i).is_some_and(|(_, body)| !body.is_empty()) {
            next = Some(i);
        }
        *run = next.unwrap_or(i);
    }
    let arm = |&i: &usize| {
        let (_, body) = arms.get(*runs.get(i)?)?;
        Some((arms.get(i)?.0, body))
    };
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, at)| at.first().copied());
    for (key, at) in groups {
        let mut cases = at.iter().filter_map(arm);
        let Some((first, body)) = cases.next() else {
            continue;
        };
        let Some((second, _)) = cases.clone().next() else {
            continue;
        };
        let body = body_tokens(body, src);
        let differing = cases
            .find(|(_, b)| body_tokens(b, src) != body)
            .map(|(case, _)| case);
        out.push(Duplicate {
            key,
            first,
            later: differing.unwrap_or(second),
            bodies_differ: differing.is_some(),
        });
    }
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

/// The named children of a case before its `:` and after it, no comments.
fn split(case: Node) -> (Vec<Node>, Vec<Node>) {
    let (mut head, mut body) = (Vec::new(), Vec::new());
    let mut colon = false;
    let mut cursor = case.walk();
    for child in case.children(&mut cursor) {
        if !child.is_named() {
            colon |= child.kind() == ":";
        } else if !is_comment(child) {
            if colon { &mut body } else { &mut head }.push(child);
        }
    }
    (head, body)
}

/// The only named child of `node` that is no comment.
fn only_child(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    let mut children = node.named_children(&mut cursor).filter(|n| !is_comment(*n));
    let only = children.next()?;
    children.next().is_none().then_some(only)
}

/// What `case` compares with, without comments and outer parentheses: `None`
/// for `default` and for anything but a literal or a dotted name.
fn case_key(case: Node, src: &str) -> Option<String> {
    if case.kind() != "switch_case" {
        return None;
    }
    let head = split(case).0;
    let [mut value] = head[..] else {
        return None;
    };
    while value.kind() == "parenthesized_expression" {
        value = only_child(value)?;
    }
    let comparable = match value.kind() {
        "number" | "string" | "true" | "false" | "null" | "undefined" => true,
        // `NaN` equals nothing, itself included.
        "identifier" => src.get(value.byte_range())? != "NaN",
        "unary_expression" => {
            value.child_by_field_name("operator")?.kind() == "-"
                && value.child_by_field_name("argument")?.kind() == "number"
        }
        "member_expression" => is_dotted_name(value),
        _ => false,
    };
    comparable.then(|| tokens(value, src).concat())
}

/// Whether the member expression `node` is `a.b.c` or `this.a.b`.
fn is_dotted_name(mut node: Node) -> bool {
    while node.kind() == "member_expression" {
        let mut cursor = node.walk();
        if node
            .children(&mut cursor)
            .any(|c| matches!(c.kind(), "optional_chain" | "?."))
        {
            return false;
        }
        let Some(object) = node.child_by_field_name("object") else {
            return false;
        };
        node = object;
    }
    matches!(node.kind(), "identifier" | "this")
}

/// The tokens of a case's statements, without the braces of a block that is
/// the whole body.
fn body_tokens<'s>(body: &[Node], src: &'s str) -> Vec<&'s str> {
    let mut all: Vec<&str> = body.iter().flat_map(|n| tokens(*n, src)).collect();
    if matches!(body, [block] if block.kind() == "statement_block") {
        all.pop();
        if !all.is_empty() {
            all.remove(0);
        }
    }
    all
}

/// The texts of `node`'s leaves in order, without comments and `;`. A string,
/// template or regex is one token, so its whitespace counts.
fn tokens<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        if is_comment(node) || node.kind() == ";" {
            continue;
        }
        let whole = matches!(node.kind(), "string" | "template_string" | "regex");
        if whole || node.child_count() == 0 {
            out.extend(src.get(node.byte_range()).filter(|t| !t.is_empty()));
            continue;
        }
        let from = stack.len();
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
        if let Some(children) = stack.get_mut(from..) {
            children.reverse();
        }
    }
    out
}
