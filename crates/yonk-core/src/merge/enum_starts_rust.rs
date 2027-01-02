//! A Rust enum variant without a value that both sides make count from another
//! place.
//!
//! ```rust
//! enum A {
//!     A = 1,
//!     N = 5,  // ours adds it: `B` is 6
//!     // Some comment lines.
//!     W = 50, // theirs adds it: `B` is 51
//!     B,      // 2 in base
//! }
//! ```
//!
//! Every variant is a unit of its own and the two new ones stand at two
//! places, so the units merge clean, and so does git. But `B` is 51 then, and
//! ours' change to it is gone without a word. This makes the enum a conflict,
//! as `rival_starts` does for a TypeScript enum in `parse/ecma.rs`.
//!
//! # No conflict
//!
//! - A variant without a value more or less in between: it moves the count of
//!   all that follow, but two adds to a plain enum must merge.
//! - Another value for the variant that it counted from: a new start of the
//!   other side cuts the count off from it.
//! - A variant that has a value of its own on one side.

use super::whole_conflict;
use crate::line;
use crate::parse::{field_text, parse_with_tree, text, Parsed};
use crate::Language;
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::Node;

/// What is wrong with a clean merge that has such a variant.
pub(super) enum Rival {
    /// Each such enum is a conflict.
    Conflict(Found),
    /// There is no safe place for a block: the whole file must conflict.
    Unplaced,
}

pub(super) struct Found {
    /// The merge with the conflicts.
    pub(super) text: String,
    pub(super) conflicts: usize,
    /// The enums, as in [`Enums`].
    names: Vec<String>,
}

impl Found {
    /// Whether the entity `name` is one of the enums or a variant of one, or
    /// has one in it.
    pub(super) fn holds(&self, name: &str) -> bool {
        let within = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|r| r.starts_with('.'));
        (self.names.iter()).any(|n| n == name || within(name, n) || within(n, name))
    }
}

/// Where the value of a variant counts from.
#[derive(Clone)]
struct Start {
    /// The nearest variant with a value, from the variant itself back; `None`
    /// if the count starts at the top of the enum.
    name: Option<String>,
    /// That value without its whitespace, `0` at the top.
    value: String,
    /// How many variants further the variant stands.
    offset: usize,
}

impl Start {
    /// Whether two versions count a variant from one place, or give it one
    /// value.
    fn same(&self, other: &Start) -> bool {
        self.name == other.name || (&self.value, self.offset) == (&other.value, other.offset)
    }
}

/// One declaration of an enum.
struct Enum {
    range: Range<usize>,
    /// Each variant; one under two `cfg`s is there twice.
    starts: HashMap<String, Vec<Start>>,
}

/// The enums of a version by name, after those of the modules, functions and
/// blocks that they are in (`m.f.A`), each in the order of the file.
type Enums = HashMap<String, Vec<Enum>>;

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`) has an
/// enum in which both sides make an old variant count from another place.
pub(super) fn check(
    lang: Language,
    texts: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
) -> Option<Rival> {
    let [base, ours, theirs] = texts;
    if lang.name() != "rust"
        || [ours, theirs].contains(&base)
        || ours == theirs
        || !texts.iter().all(|t| t.contains("enum"))
    {
        return None;
    }
    let root = |v: usize| enums(parses[v].tree.root_node(), texts[v]);
    let [b, o, t] = [root(0), root(1), root(2)];
    let mut found: Vec<(&String, usize)> = Vec::new();
    for (name, was) in &b {
        let (Some(o), Some(t)) = (o.get(name), t.get(name)) else {
            continue;
        };
        let rivals = (was.iter().zip(o).zip(t).enumerate())
            .filter(|(_, ((b, o), t))| rival_starts(b, o, t))
            .map(|(i, _)| (name, i));
        found.extend(rivals);
    }
    if found.is_empty() {
        return None;
    }
    let Some(text) = place(&found, [&b, &o, &t], texts, merged, opts) else {
        return Some(Rival::Unplaced);
    };
    Some(Rival::Conflict(Found {
        text,
        conflicts: found.len(),
        names: found.iter().map(|(name, _)| (*name).clone()).collect(),
    }))
}

/// Whether both sides make an old variant without a value count from another
/// place than in base, and not from the same one.
fn rival_starts(base: &Enum, ours: &Enum, theirs: &Enum) -> bool {
    base.starts.iter().any(|(name, was)| {
        let (Some(o), Some(t)) = (ours.starts.get(name), theirs.starts.get(name)) else {
            return false;
        };
        let counts = |s: &Start| s.name.as_ref() != Some(name);
        was.iter().zip(o).zip(t).any(|((was, o), t)| {
            counts(o) && counts(t) && !o.same(was) && !t.same(was) && !o.same(t)
        })
    })
}

/// `merged` with each enum of `found` (its name, and which one of that name) in
/// a conflict; `None` if one is not there as often as in every version, or
/// shares a line with other code.
fn place(
    found: &[(&String, usize)],
    versions: [&Enums; 3],
    texts: [&str; 3],
    merged: &str,
    opts: &line::MergeOptions,
) -> Option<String> {
    let parsed = parse_with_tree(Language::from_name("rust")?, merged).ok()?;
    let now = enums(parsed.tree.root_node(), merged);
    let mut blocks = Vec::with_capacity(found.len());
    for &(name, i) in found {
        let here = now.get(name)?;
        let mut sides = [""; 3];
        for ((side, of), src) in sides.iter_mut().zip(versions).zip(texts) {
            let all = of.get(name)?;
            if all.len() != here.len() {
                return None;
            }
            *side = &src[lines_of(src, &all.get(i)?.range)?];
        }
        blocks.push((lines_of(merged, &here.get(i)?.range)?, sides));
    }
    blocks.sort_by_key(|(at, _)| at.start);
    let mut out = String::with_capacity(merged.len() * 2);
    let mut from = 0;
    for (at, sides) in &blocks {
        // `None` for an enum in the value of another's variant.
        out.push_str(merged.get(from..at.start)?);
        from = at.end;
        let (head, tail) = shared(*sides);
        let [base, ours, theirs] = sides.map(|s| &s[head..s.len() - tail]);
        out.push_str(&sides[0][..head]);
        whole_conflict(&mut out, opts, base, ours, theirs);
        out.push_str(&sides[0][sides[0].len() - tail..]);
    }
    out.push_str(&merged[from..]);
    Some(out)
}

/// The bytes of the whole lines that all of `sides` begin with, and of those
/// that the rest of all of them ends with.
fn shared(sides: [&str; 3]) -> (usize, usize) {
    let [a, b, c] = sides;
    let same = |((a, b), c): &((&str, &str), &str)| a == b && b == c;
    let split = |s| str::split_inclusive(s, '\n');
    let head = (split(a).zip(split(b)).zip(split(c)))
        .take_while(same)
        .map(|((a, _), _)| a.len())
        .sum();
    let [a, b, c] = [&a[head..], &b[head..], &c[head..]];
    let tail = (split(a).rev().zip(split(b).rev()).zip(split(c).rev()))
        .take_while(same)
        .map(|((a, _), _)| a.len())
        .sum();
    (head, tail)
}

/// The lines that `range` covers, if nothing else is on them.
fn lines_of(src: &str, range: &Range<usize>) -> Option<Range<usize>> {
    let start = src[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let end = src[range.end..]
        .find('\n')
        .map_or(src.len(), |i| range.end + i + 1);
    let blank = |r: Range<usize>| src[r].trim().is_empty();
    (blank(start..range.start) && blank(range.end..end)).then_some(start..end)
}

/// Every enum under `root`.
fn enums(root: Node, src: &str) -> Enums {
    let mut out = Enums::new();
    // The names around the node that `cursor` is at, and how deep each is.
    let mut around: Vec<(usize, &str)> = Vec::new();
    let mut cursor = root.walk();
    let mut depth = 0;
    loop {
        let node = cursor.node();
        let name = match node.kind() {
            "mod_item" | "function_item" | "trait_item" | "enum_item" => {
                field_text(node, "name", src)
            }
            "impl_item" => field_text(node, "type", src),
            _ => None,
        };
        if let Some(name) = name {
            around.push((depth, name));
            if node.kind() == "enum_item" {
                let path: Vec<&str> = around.iter().map(|(_, name)| *name).collect();
                out.entry(path.join(".")).or_default().push(Enum {
                    range: node.byte_range(),
                    starts: starts(node, src),
                });
            }
        }
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        loop {
            around.truncate(around.partition_point(|(d, _)| *d < depth));
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
            depth -= 1;
        }
    }
}

/// Where each variant of the enum `node` counts from.
fn starts(node: Node, src: &str) -> HashMap<String, Vec<Start>> {
    let mut out: HashMap<String, Vec<Start>> = HashMap::new();
    let Some(body) = node.child_by_field_name("body") else {
        return out;
    };
    let mut start = Start {
        name: None,
        value: "0".to_owned(),
        offset: 0,
    };
    let mut cursor = body.walk();
    for variant in body.named_children(&mut cursor) {
        let Some(name) = (variant.kind() == "enum_variant")
            .then(|| field_text(variant, "name", src))
            .flatten()
        else {
            continue;
        };
        if let Some(value) = variant.child_by_field_name("value") {
            start = Start {
                name: Some(name.to_owned()),
                value: text(value, src).split_whitespace().collect(),
                offset: 0,
            };
        }
        out.entry(name.to_owned()).or_default().push(start.clone());
        start.offset += 1;
    }
    out
}
