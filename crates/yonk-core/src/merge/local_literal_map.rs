//! Reads the entries of a JavaScript `new Map([[key, value], ...])` for
//! [`local_literal`](super) (bead yonk-8n4tp): of two entries with one key the
//! map silently keeps the last value.
//!
//! Only an array literal passed straight to `new Map` is read. The list and each
//! pair in it may stand in parentheses or in a type assertion, such as
//! `[...] as const`: neither does anything when the code runs ([`bare`]). A key
//! that is a literal counts in any spelling: `'n'`, `` `n` `` and `'\x6e'` are
//! one key, and so are `1` and `0x1` ([`literal_key`]). Unlike in an object,
//! `1` and `'1'` are two keys, and `''` and `'__proto__'` are ordinary ones.
//! Any other key, such as `KEY` or `A.b`, is one with the other spellings of
//! that code ([`expression_key`]), as `[KEY]` is in an object: `k()` twice
//! counts too, though it may give two keys, but `{}` twice is surely two.

use super::{Entry, EntryKey, Role};
use crate::parse::{bare, expression_key, literal_key, named_children};
use tree_sitter::Node;

/// The entries of `node` whose key can be compared, or `None` if it is no
/// `new Map([...])`. Their sorts differ from that of an object's keys, so a
/// repeat in one never explains a repeat in the other.
pub(super) fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    if node.kind() != "new_expression" {
        return None;
    }
    let class = node.child_by_field_name("constructor")?;
    if class.kind() != "identifier" || src.get(class.byte_range())? != "Map" {
        return None;
    }
    let list = bare(first(node.child_by_field_name("arguments")?)?);
    if list.kind() != "array" {
        return None;
    }
    let pairs = named_children(list).into_iter();
    Some(
        pairs
            .map(bare)
            .filter(|n| n.kind() == "array")
            .filter_map(|pair| Some((key(first(pair)?, src)?, Role::Value)))
            .collect(),
    )
}

fn key<'a>(key: Node, src: &'a str) -> Option<EntryKey<'a>> {
    literal_key(key, src).or_else(|| Some(("expression", expression_key(key, src)?)))
}

/// What follows the opening bracket of `node`, comments aside: a comma for
/// `[, 'n']`, whose key is a hole.
fn first(node: Node) -> Option<Node> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).filter(|n| !n.is_extra()).nth(1);
    found
}
