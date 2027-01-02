//! A Go constant without an expression that both sides give another one to
//! repeat.
//!
//! ```go
//! const (
//!     a = iota + 1
//!     n = iota + 5 // ours
//!     // A comment, so that git sees two changes far apart.
//!     w = iota + 50 // theirs
//!     b // 2 in base, 7 in ours, 52 in theirs, and 53 here
//! )
//! ```
//!
//! Neither side touches the line of `b`, so a line merge has nothing to show.
//! [`units`] finds the units that such a constant is in, and [`at_top_level`]
//! looks at the whole file, as a block that one side splits, or begins with
//! another constant, is no unit that all versions share.
//!
//! Only what a constant repeats counts, not its place in the block: constants
//! that both sides add to an `iota` list move the ones below them, and that is
//! what adding there means. A constant that one of the versions doesn't have,
//! or has more than once, is not judged.

use super::{slice, Sources};
use crate::matching::EntityChange;
use crate::parse::{named_children, Parsed};
use crate::{Entity, Language};
use std::collections::HashMap;
use tree_sitter::Node;

/// What a constant is: whether it repeats the expression of one above it, and
/// that expression or its own, with the type.
struct Value {
    repeats: bool,
    written: String,
}

/// The constants of some code by name. `None` for a name that is there twice.
type Values<'a> = HashMap<&'a str, Option<Value>>;

/// The units in which both sides change what a constant repeats, each in
/// another way.
pub(super) fn units(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    parses: [&Parsed; 3],
) -> Vec<usize> {
    if lang != Language::Go {
        return Vec::new();
    }
    let texts = [src.base, src.ours, src.theirs];
    let rival = |c: &EntityChange| {
        let at = [c.base, c.ours.index, c.theirs.index];
        let unit = |i: usize| Some((slice(texts[i], units[i], at[i])??, at[i]?));
        let (Some(b), Some(o), Some(t)) = (unit(0), unit(1), unit(2)) else {
            return false;
        };
        if b.0 == o.0 || b.0 == t.0 || o.0 == t.0 || !b.0.contains("const") {
            return false;
        }
        let at = [b.1, o.1, t.1];
        rivals([0, 1, 2].map(|i| {
            let span = &units[i][at[i]].span;
            let mut out = Values::new();
            for node in named_children(parses[i].tree.root_node()) {
                if node.start_byte() < span.end && span.start < node.end_byte() {
                    collect(node, texts[i], &mut out);
                }
            }
            out
        }))
    };
    (changes.iter().enumerate())
        .filter(|(_, c)| rival(c))
        .map(|(i, _)| i)
        .collect()
}

/// Whether both sides change what a constant outside every function repeats,
/// each in another way.
pub(super) fn at_top_level(lang: Language, src: Sources, parses: [&Parsed; 3]) -> bool {
    if lang != Language::Go || !src.base.contains("const") {
        return false;
    }
    let texts = [src.base, src.ours, src.theirs];
    rivals([0, 1, 2].map(|i| {
        let mut out = Values::new();
        for node in named_children(parses[i].tree.root_node()) {
            if node.kind() == "const_declaration" {
                collect(node, texts[i], &mut out);
            }
        }
        out
    }))
}

/// Whether a constant that repeats an expression in one of the versions has
/// three different ones in base, ours and theirs.
fn rivals([base, ours, theirs]: [Values; 3]) -> bool {
    base.iter().any(|(name, b)| {
        let (Some(b), Some(Some(o)), Some(Some(t))) = (b, ours.get(name), theirs.get(name)) else {
            return false;
        };
        (b.repeats || o.repeats || t.repeats)
            && b.written != o.written
            && b.written != t.written
            && o.written != t.written
    })
}

/// Add the constants declared in `node` to `out`.
fn collect<'a>(node: Node, src: &'a str, out: &mut Values<'a>) {
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        let children = named_children(node);
        if node.kind() == "const_declaration" {
            specs(&children, src, out);
        } else {
            work.extend(children);
        }
    }
}

/// Add the constants of one declaration to `out`.
fn specs<'a>(children: &[Node], src: &'a str, out: &mut Values<'a>) {
    // The last spec with an expression: its type and its expressions.
    let mut last: Option<(String, Vec<String>)> = None;
    for spec in children.iter().filter(|c| c.kind() == "const_spec") {
        let value = spec.child_by_field_name("value");
        if let Some(value) = value {
            let ty = spec.child_by_field_name("type");
            let values = named_children(value).into_iter();
            let values = values.filter(|v| v.kind() != "comment");
            last = Some((
                ty.map(|ty| tokens(ty, src)).unwrap_or_default(),
                values.map(|v| tokens(v, src)).collect(),
            ));
        }
        let mut cursor = spec.walk();
        let names = spec.children_by_field_name("name", &mut cursor);
        for (i, name) in names.filter(|n| n.is_named()).enumerate() {
            let name = &src[name.byte_range()];
            // One too many, or nothing to repeat: Go doesn't compile it.
            let known = (last.as_ref()).and_then(|(ty, values)| Some((ty, values.get(i)?)));
            let (Some((ty, written)), true) = (known, name != "_") else {
                continue;
            };
            let value = Value {
                repeats: value.is_none(),
                written: format!("{ty} = {written}"),
            };
            out.entry(name)
                .and_modify(|v| *v = None)
                .or_insert(Some(value));
        }
    }
}

/// The code of `node` without its comments and layout.
fn tokens(node: Node, src: &str) -> String {
    let mut out = String::new();
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        if node.kind() == "comment" {
            continue;
        }
        // A string is a token: the spaces in it count.
        if node.child_count() == 0 || node.kind().ends_with("string_literal") {
            out.push_str(&src[node.byte_range()]);
            out.push(' ');
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        work.extend(children.into_iter().rev());
    }
    out
}
