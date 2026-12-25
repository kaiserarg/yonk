//! Reads the entries of a JavaScript `new Map([[key, value], ...])` for
//! [`local_literal`](super) (bead yonk-8n4tp): of two entries with one key the
//! map silently keeps the last value.
//!
//! Only an array literal passed straight to `new Map` is read, and only keys
//! that are string or number literals. Unlike in an object, `1` and `'1'` are
//! two keys, and `''` and `'__proto__'` are ordinary ones. Keys are compared
//! as written, so two spellings of one value (`1` and `1.0`, `'\x6e'` and
//! `'n'`) are not seen as one key. A pair that isn't a bare array, such as
//! `['n', 1] as const`, is not read.

use super::{Entry, Role};
use crate::parse::named_children;
use tree_sitter::Node;

/// The entries of `node` with a literal key, or `None` if it is no
/// `new Map([...])`. Their sorts differ from those of an object's keys, so a
/// repeat in one never explains a repeat in the other.
pub(super) fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    if node.kind() != "new_expression" {
        return None;
    }
    let class = node.child_by_field_name("constructor")?;
    if class.kind() != "identifier" || src.get(class.byte_range())? != "Map" {
        return None;
    }
    let list = first(node.child_by_field_name("arguments")?).filter(|n| n.kind() == "array")?;
    let pairs = named_children(list).into_iter();
    Some(
        pairs
            .filter(|n| n.kind() == "array")
            .filter_map(|pair| entry(first(pair)?, src))
            .collect(),
    )
}

/// What follows the opening bracket of `node`, comments aside: a comma for
/// `[, 'n']`, whose key is a hole.
fn first(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).filter(|n| !n.is_extra()).nth(1);
    found
}

fn entry<'a>(key: Node, src: &'a str) -> Option<Entry<'a>> {
    let text = src.get(key.byte_range())?;
    let key = match key.kind() {
        "string" => ("map string", text.get(1..text.len().checked_sub(1)?)?),
        "number" => ("map number", text),
        _ => return None,
    };
    Some((key, Role::Value))
}
