//! A name that the merged Rust file has twice in one list, because each side
//! added it on a different line: the texts merge clean, but Rust rejects the
//! result (beads yonk-1lp83.42 and yonk-1lp83.168).
//!
//! # What counts
//!
//! - A field set twice in one struct literal (E0062), also when both values
//!   are equal.
//! - A field declared twice in one struct or struct variant (E0124), also with
//!   two types.
//! - A variant declared twice in one enum (E0428), also of two kinds.
//!
//! Only the names written in one list are compared: a nested literal and each
//! struct variant count on their own, and `..base` sets no field by name.
//!
//! # What is left out
//!
//! The finding can reject a clean merge, so anything unclear is left out:
//!
//! - A name that base or a side already repeats in one list anywhere in the
//!   file.
//! - A field of a literal with any attribute, and a declared field or variant
//!   under `cfg` or `cfg_attr`: it may be compiled out.
//! - A declaration that has, or is inside something that has, an attribute not
//!   known to leave it alone: `#[cfg]` (or `#![cfg]` inside what is around it),
//!   or a macro that may rewrite it (a `#[bitfield]` struct may repeat `__`).
//!   This also misses a struct in a `#[test]` function.
//! - The fields of a union, and code inside a macro call, which is only tokens.
//!
//! # Cost
//!
//! Nothing if the merge took one side whole. Else one walk of the merged file,
//! and then, only if it repeats a name, of the other versions.

use super::paths_rust::{name, text};
use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Attributes that neither remove an item nor change its fields or variants.
const HARMLESS: &[&str] = &[
    "allow",
    "clap",
    "deny",
    "deprecated",
    "derive",
    "diesel",
    "doc",
    "expect",
    "forbid",
    "must_use",
    "non_exhaustive",
    "num_enum",
    "repr",
    "serde",
    "sqlx",
    "strum",
    "warn",
];

/// A name written more than once in one list.
struct Repeat<'a> {
    name: &'a str,
    place: Place,
    /// The 1-based lines of its first two entries.
    lines: [usize; 2],
}

/// The list a name is repeated in, with the name of its type as written.
enum Place {
    /// The fields of a struct literal, such as `T` or `E::V`.
    Literal(String),
    /// The declared fields of a struct.
    Struct(String),
    /// The declared fields of a struct variant, `E::V`.
    Variant(String),
    /// The variants of an enum.
    Enum(String),
}

impl Repeat<'_> {
    fn message(&self) -> String {
        let name = self.name;
        let [first, second] = self.lines;
        let lines = if first == second {
            format!("on line {first}")
        } else {
            format!("on lines {first} and {second}")
        };
        let (what, code) = match &self.place {
            Place::Literal(ty) => {
                return format!(
                    "the merged file sets the field `{name}` twice in one `{ty}` literal, {lines}, which does not compile (E0062)"
                )
            }
            Place::Struct(ty) => (format!("field `{name}` twice in the struct `{ty}`"), "E0124"),
            Place::Variant(ty) => (format!("field `{name}` twice in the variant `{ty}`"), "E0124"),
            Place::Enum(ty) => (format!("variant `{name}` twice in the enum `{ty}`"), "E0428"),
        };
        format!(
            "the merged file has the {what}, once from each side, {lines}, which does not compile ({code})"
        )
    }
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
        for repeat in found.iter().filter(|r| !before.contains(r.name)) {
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: repeat.name.to_string(),
                side: None,
                message: repeat.message(),
            });
        }
    }
}

/// The names that one list of `tree` has more than once, each once per list,
/// in source order of the second entry.
fn repeated<'a>(tree: &Tree, src: &'a str) -> Vec<Repeat<'a>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        let list = match node.kind() {
            "struct_expression" => "field_initializer_list",
            "struct_item" | "enum_variant" => "field_declaration_list",
            "enum_item" => "enum_variant_list",
            _ => return,
        };
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        // A list with one entry has no repeat. Error recovery could have
        // joined two lists.
        if body.kind() != list || body.named_child_count() < 2 || node.has_error() {
            return;
        }
        let twice = if node.kind() == "struct_expression" {
            let mut c = body.walk();
            let fields = body.named_children(&mut c);
            twice(fields.filter_map(|child| field(child, src)))
        } else {
            twice(declared(body, src))
        };
        for (name, lines) in twice {
            if let Some(place) = place(node, src) {
                out.push(Repeat { name, place, lines });
            }
        }
    });
    out
}

/// Each name that `entries` has more than once, with its first two lines.
fn twice<'a>(entries: impl IntoIterator<Item = (&'a str, usize)>) -> Vec<(&'a str, [usize; 2])> {
    let mut out = Vec::new();
    // The line of a name's first entry, `None` once reported.
    let mut seen: HashMap<&str, Option<usize>> = HashMap::new();
    for (name, line) in entries {
        let Some(first) = seen.get_mut(name) else {
            seen.insert(name, Some(line));
            continue;
        };
        if let Some(first) = first.take() {
            out.push((name, [first, line]));
        }
    }
    out
}

/// Where the names of `node`'s list are; `None` if it is unclear whether Rust
/// sees the list as written.
fn place(node: Node, src: &str) -> Option<Place> {
    let ty = |n: Node| name(n, "name", src).map(str::to_string);
    match node.kind() {
        "struct_expression" => type_name(node, src).map(Place::Literal),
        "struct_item" => as_written(node, src).then(|| ty(node).map(Place::Struct))?,
        "enum_item" => as_written(node, src).then(|| ty(node).map(Place::Enum))?,
        "enum_variant" => {
            let item = node.parent()?.parent()?;
            // Any other attribute of a variant only helps a derive.
            if attributes_above(node).any(|a| may_be_cfg(a, src)) || !as_written(item, src) {
                return None;
            }
            Some(Place::Variant(format!("{}::{}", ty(item)?, ty(node)?)))
        }
        _ => None,
    }
}

/// The declared fields or variants of `body` that are always there, each with
/// its 1-based line.
fn declared<'a>(body: Node, src: &'a str) -> Vec<(&'a str, usize)> {
    let mut out = Vec::new();
    // Here an attribute stands before its entry, not inside it.
    let mut cfg = false;
    let mut c = body.walk();
    for entry in body.named_children(&mut c) {
        match entry.kind() {
            "attribute_item" => cfg |= may_be_cfg(entry, src),
            "field_declaration" | "enum_variant" => {
                let removable = std::mem::take(&mut cfg);
                if let Some(name) = name(entry, "name", src).filter(|_| !removable) {
                    // The entry starts at its `pub`, maybe on another line.
                    let at = entry.child_by_field_name("name").unwrap_or(entry);
                    out.push((name, at.start_position().row + 1));
                }
            }
            _ => {}
        }
    }
    out
}

/// The path of an attribute (`serde`, `cxx::bridge`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    text(n.named_child(0)?.named_child(0)?, src)
}

/// Whether an attribute is `cfg` or `cfg_attr`, or can't be read.
fn may_be_cfg(n: Node, src: &str) -> bool {
    let path = attribute(n, src).map(|path| path.strip_prefix("r#").unwrap_or(path));
    matches!(path, None | Some("cfg" | "cfg_attr"))
}

/// The outer attributes of `n`, which stand before it.
fn attributes_above(n: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(n.prev_sibling(), |a| a.prev_sibling())
        .take_while(|a| a.is_extra() || a.kind() == "attribute_item")
        .filter(|a| a.kind() == "attribute_item")
}

/// Whether `item` and everything around it only have [`HARMLESS`] attributes,
/// and no `#![cfg]` stands inside what is around it.
fn as_written(item: Node, src: &str) -> bool {
    let harmless = |a| attribute(a, src).is_some_and(|path| HARMLESS.contains(&path));
    std::iter::successors(Some(item), |n| n.parent()).all(|n| {
        let mut c = n.walk();
        let inner_cfg = n
            .named_children(&mut c)
            .any(|a| a.kind() == "inner_attribute_item" && may_be_cfg(a, src));
        !inner_cfg && attributes_above(n).all(harmless)
    })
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
