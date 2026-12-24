//! A JSX attribute that the merged file has twice on one element while base
//! and both sides have it once at most: each side added it, or one moved it,
//! on different lines. The texts merge clean and the result parses, but only
//! the last value reaches the component (bead yonk-pdark).
//!
//! Only the merged text says where the repeat is; elements are never matched
//! between versions. So a name that base or a side already repeats on any
//! element is left alone in the whole file. TypeScript rejects every repeat;
//! plain JavaScript accepts it, so there a repeat of equal values loses
//! nothing and is not reported. Attributes inside `{...spread}` don't count:
//! overriding one is how spreads are used.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::BTreeMap;
use tree_sitter::{Node, Tree};

/// One attribute name that one element has more than once.
struct Repeat<'a> {
    name: String,
    element: &'a str,
    count: usize,
    /// 1-based lines of the first and the last one.
    lines: (usize, usize),
    values_differ: bool,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        // `.jsx` files are `JavaScript`; plain `.ts` has no JSX.
        if !matches!(f.lang, Language::Tsx | Language::JavaScript) {
            continue;
        }
        let merged = f.src[MERGED];
        if !merged.contains("/>") && !merged.contains("</") {
            continue;
        }
        // The merge took one version whole: it added nothing of its own.
        if [BASE, OURS, THEIRS].into_iter().any(|v| f.src[v] == merged) {
            continue;
        }
        let repeats = |v: usize| f.trees[v].as_deref().map(|t| repeated(t, f.src[v]));
        let mut found = repeats(MERGED).unwrap_or_default();
        if f.lang == Language::JavaScript {
            found.retain(|r| r.values_differ);
        }
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => found.retain(|r| before.iter().all(|b| b.name != r.name)),
                None => found.clear(),
            }
        }
        out.extend(found.into_iter().map(|r| Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::DuplicateDefinition,
            message: format!(
                "the merged file has the attribute `{}` {} times on one `<{}>` (lines {} and {}); only the last value is used",
                r.name, r.count, r.element, r.lines.0, r.lines.1
            ),
            symbol: r.name,
            side: None,
        }));
    }
}

/// Every attribute name an element of `tree` has more than once. Nested
/// elements count on their own.
fn repeated<'a>(tree: &Tree, src: &'a str) -> Vec<Repeat<'a>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        if !matches!(
            node.kind(),
            "jsx_opening_element" | "jsx_self_closing_element"
        ) {
            return;
        }
        // The element's name and one attribute: no repeat. Most stop here.
        if node.named_child_count() < 3 {
            return;
        }
        let Some(element) = node
            .child_by_field_name("name")
            .and_then(|n| src.get(n.byte_range()))
        else {
            return;
        };
        let mut by_name: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        let mut c = node.walk();
        for attr in node.named_children(&mut c) {
            if let Some(name) = attr_name(attr, src) {
                by_name.entry(name).or_default().push(attr);
            }
        }
        for (name, attrs) in by_name {
            let [first, .., last] = attrs.as_slice() else {
                continue;
            };
            let value = attr_value(*first, src);
            out.push(Repeat {
                name,
                element,
                count: attrs.len(),
                lines: (
                    first.start_position().row + 1,
                    last.start_position().row + 1,
                ),
                values_differ: attrs.iter().any(|a| attr_value(*a, src) != value),
            });
        }
    });
    out
}

/// The name of a `jsx_attribute`, as `a:b` when it has a namespace. `None`
/// for any other node, such as a spread.
fn attr_name(attr: Node, src: &str) -> Option<String> {
    if attr.kind() != "jsx_attribute" {
        return None;
    }
    let name = *parts(attr).first()?;
    match name.kind() {
        "property_identifier" => src.get(name.byte_range()).map(str::to_string),
        "jsx_namespace_name" => {
            let names: Option<Vec<&str>> = parts(name)
                .into_iter()
                .map(|n| src.get(n.byte_range()))
                .collect();
            Some(names?.join(":"))
        }
        _ => None,
    }
}

/// The value of a `jsx_attribute`, to compare with another: without the outer
/// braces, whitespace and quote style, and `true` when it has none. Loose on
/// purpose: values that look equal only suppress a finding.
fn attr_value(attr: Node, src: &str) -> Option<String> {
    let Some(value) = parts(attr).get(1).copied() else {
        return Some("true".to_string());
    };
    let mut text = src.get(value.byte_range())?;
    if value.kind() == "jsx_expression" {
        text = text.strip_prefix('{')?.strip_suffix('}')?;
    }
    Some(
        text.chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| if c == '\'' { '"' } else { c })
            .collect(),
    )
}

/// The named children of `node` that are not comments.
fn parts(node: Node) -> Vec<Node> {
    let mut c = node.walk();
    node.named_children(&mut c)
        .filter(|n| !matches!(n.kind(), "comment" | "html_comment"))
        .collect()
}
