//! A keyword argument or parameter name that the merged Python file has
//! twice in one call, class header, `def` or `lambda` while base and both
//! sides have none twice: each side added it, or one moved it, on different
//! lines. The texts merge clean and tree-sitter accepts the result, but
//! Python raises a `SyntaxError` for the whole file (bead yonk-ip35c).
//!
//! Only the merged text says where the duplicate is; calls and functions are
//! never matched between versions. When base or a side already repeats any
//! such name, that version was no valid Python and the file is left alone.
//! Keys inside `**{...}` are not looked at: a repeat there is a runtime error.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashMap};
use tree_sitter::{Node, Tree};

/// What is repeated.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    /// A keyword argument, in one call or class header.
    Keyword,
    /// A parameter, in one `def` or `lambda`.
    Parameter,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let repeats = |v: usize| f.trees[v].as_deref().map(|t| repeated(t, f.src[v]));
        let Some(found) = repeats(MERGED).filter(|found| !found.is_empty()) else {
            continue;
        };
        let clean = |v: usize| repeats(v).is_some_and(|before| before.is_empty());
        if ![BASE, OURS, THEIRS].into_iter().all(clean) {
            continue;
        }
        for ((what, name), n) in found {
            let (label, place) = match what {
                What::Keyword => ("keyword argument", "call or class header"),
                What::Parameter => ("parameter", "function"),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "the merged file has the {label} `{name}` {n} times in one {place}, which is a SyntaxError"
                ),
            });
        }
    }
}

/// The names `tree` has more than once in one argument or parameter list,
/// with their highest count. Nested lists count on their own.
fn repeated<'a>(tree: &Tree, src: &'a str) -> BTreeMap<(What, &'a str), usize> {
    let mut out = BTreeMap::new();
    walk(tree, |node| {
        let (what, name_of): (_, fn(Node, &'a str) -> Option<&'a str>) = match node.kind() {
            "argument_list" => (What::Keyword, keyword_name),
            "parameters" | "lambda_parameters" => (What::Parameter, param_name),
            _ => return,
        };
        // A list of one has no repeat; most lists stop here.
        if node.named_child_count() < 2 {
            return;
        }
        let mut counts = HashMap::new();
        let mut c = node.walk();
        for name in node
            .named_children(&mut c)
            .filter_map(|child| name_of(child, src))
        {
            *counts.entry(name).or_insert(0) += 1;
        }
        for (name, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
            let most = out.entry((what, name)).or_insert(n);
            *most = n.max(*most);
        }
    });
    out
}

/// The name of a `name=value` argument.
fn keyword_name<'a>(argument: Node, src: &'a str) -> Option<&'a str> {
    if argument.kind() != "keyword_argument" {
        return None;
    }
    identifier(argument.child_by_field_name("name")?, src)
}

/// The name a parameter binds. `_` counts: Python rejects it twice too.
fn param_name<'a>(param: Node, src: &'a str) -> Option<&'a str> {
    match param.kind() {
        "identifier" => identifier(param, src),
        "default_parameter" | "typed_default_parameter" => {
            identifier(param.child_by_field_name("name")?, src)
        }
        "typed_parameter" => {
            let inner = first_child(param)?;
            match inner.kind() {
                "list_splat_pattern" | "dictionary_splat_pattern" => {
                    identifier(first_child(inner)?, src)
                }
                _ => identifier(inner, src),
            }
        }
        "list_splat_pattern" | "dictionary_splat_pattern" => identifier(first_child(param)?, src),
        _ => None,
    }
}

fn first_child(node: Node) -> Option<Node> {
    let mut c = node.walk();
    let first = node.named_children(&mut c).find(|n| n.kind() != "comment");
    first
}

fn identifier<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    (node.kind() == "identifier")
        .then(|| src.get(node.byte_range()))
        .flatten()
}
