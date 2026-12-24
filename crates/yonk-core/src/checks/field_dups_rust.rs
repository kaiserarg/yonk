//! A field that the merged Rust file sets twice in one struct literal: each
//! side added it on a different line, so the texts merge clean, but Rust
//! rejects the result (E0062), also when both values are equal
//! (bead yonk-1lp83.42).
//!
//! Only the fields written in one literal are compared: a nested literal
//! counts on its own, and `..base` sets no field by name. A field with an
//! attribute may be compiled out (`cfg`), so it does not count. Code inside a
//! macro call is only tokens and is not looked at. A field that base or a side
//! already repeats in one literal anywhere in the file is left alone.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// A field set more than once in one struct literal.
struct Repeat<'a> {
    name: &'a str,
    /// The literal's type as written, such as `T` or `E::V`.
    ty: String,
    /// The 1-based lines of its first two initializers.
    lines: [usize; 2],
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang.name() == "rust") {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let repeats = |v: usize| f.tree(v).map(|t| repeated(&t, f.src[v]));
        let Some(found) = repeats(MERGED).filter(|found| !found.is_empty()) else {
            continue;
        };
        let [Some(base), Some(ours), Some(theirs)] = [BASE, OURS, THEIRS].map(repeats) else {
            continue;
        };
        let before: HashSet<&str> = [base, ours, theirs]
            .iter()
            .flatten()
            .map(|repeat| repeat.name)
            .collect();
        for Repeat { name, ty, lines } in found {
            if before.contains(name) {
                continue;
            }
            let [first, second] = lines;
            let place = if first == second {
                format!("on line {first}")
            } else {
                format!("on lines {first} and {second}")
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "the merged file sets the field `{name}` twice in one `{ty}` literal, {place}, which does not compile (E0062)"
                ),
            });
        }
    }
}

/// The fields that one struct literal of `tree` sets more than once, each
/// once per literal, in source order of the second initializer.
fn repeated<'a>(tree: &Tree, src: &'a str) -> Vec<Repeat<'a>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        // Error recovery could have joined two literals.
        if node.kind() != "struct_expression" || node.has_error() {
            return;
        }
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        // A literal with one field has no repeat.
        if body.named_child_count() < 2 {
            return;
        }
        // The line of a field's first initializer, `None` once reported.
        let mut seen: HashMap<&str, Option<usize>> = HashMap::new();
        let mut c = body.walk();
        for child in body.named_children(&mut c) {
            let Some((name, line)) = field(child, src) else {
                continue;
            };
            let Some(first) = seen.get_mut(name) else {
                seen.insert(name, Some(line));
                continue;
            };
            if let (Some(first), Some(ty)) = (first.take(), type_name(node, src)) {
                out.push(Repeat {
                    name,
                    ty,
                    lines: [first, line],
                });
            }
        }
    });
    out
}

/// The field that `child` of a literal's body always sets and its 1-based
/// line. `r#n` is the field `n`.
fn field<'a>(child: Node, src: &'a str) -> Option<(&'a str, usize)> {
    let mut c = child.walk();
    if child
        .named_children(&mut c)
        .any(|n| n.kind() == "attribute_item")
    {
        return None;
    }
    let name = match child.kind() {
        "field_initializer" => child.child_by_field_name("field")?,
        "shorthand_field_initializer" => child
            .named_children(&mut c)
            .find(|n| n.kind() == "identifier")?,
        _ => return None,
    };
    let text = src.get(name.byte_range())?;
    let text = text.strip_prefix("r#").unwrap_or(text);
    Some((text, name.start_position().row + 1))
}

/// The type a struct literal names, on one line.
fn type_name(literal: Node, src: &str) -> Option<String> {
    let text = src.get(literal.child_by_field_name("name")?.byte_range())?;
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}
