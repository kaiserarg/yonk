//! A keyed literal inside a unit whose lines all look changed because `gofmt`
//! moved its values to another column for a new, longer key (bead
//! yonk-cw5k9.4).
//!
//! `object_keys` merges a literal key by key and compares values without that
//! padding, but only for the literal a top-level declaration assigns. This
//! module finds two more kinds of literal and hands them to it:
//!
//! - **Go**: the literals in a function or method, or in a closure of a
//!   top-level `var`. Versions are paired by the line that opens the literal,
//!   which must be there once in each. The merged literal then replaces all
//!   three versions of it, and the rest of the unit merges line by line.
//! - **TypeScript and JavaScript**: a top-level object whose unit starts with
//!   the closing bracket of the code above it, which doesn't parse alone.
//!
//! Only a merge without conflicts counts. `object_keys` already refuses a
//! repeated key, a comment between entries, elements without a key, a changed
//! type, and a key one side removed. In Go, [`additions_safe`] also refuses:
//!
//! - different keys added at one place, unless they are string or integer
//!   literals whose values call nothing. `T` in `T{A: 1, B: 2}` may be a map
//!   type, whose keys `A` and `B` may hold one value, and calls run in the
//!   order of the entries;
//! - names added at different places if one is used as a variable in the unit,
//!   or if the file leaves in doubt that they are fields: `T` is declared there
//!   as anything but a struct, or it isn't declared there and a key is a
//!   package-level name (`go_map_keys::keys_are_fields`).
//!
//! Known limit: if `T` and all the literal's keys are declared in other files,
//! nothing here shows that `T` is a map. Should two names then hold one value,
//! the later entry wins.

use super::object_keys::{self, Item, Literal, Shape};
use super::{go_map_keys, line_merge};
use crate::parse::{named_children, parse_with_tree, Parsed};
use crate::{line, EntityKind, Language};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// Makes a Go literal a declaration `object_keys` can read.
const DECLARE: &str = "var x = ";

pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    let go = match (lang.name(), kind) {
        ("go", EntityKind::Function | EntityKind::Method | EntityKind::Constant) => true,
        ("typescript" | "tsx" | "javascript", EntityKind::Constant) => false,
        _ => return None,
    };
    let [(prefix, base), (po, ours), (pt, theirs)] = texts.map(split_prefix);
    if prefix != po || prefix != pt {
        return None;
    }
    let texts = [base, ours, theirs];
    let merged = if go {
        go_unit(texts, kind, opts, files)?
    } else if prefix.contains(['}', ')', ']']) {
        clean_keys(lang, texts, opts)?
    } else {
        // `object_keys` has already seen this very text.
        return None;
    };
    Some(format!("{prefix}{merged}"))
}

/// `text` cut after its leading whitespace and closing punctuation: the end of
/// the code above the unit.
fn split_prefix(text: &str) -> (&str, &str) {
    let rest = text.trim_start_matches(|c: char| {
        c.is_ascii_whitespace() || matches!(c, '}' | ')' | ']' | ';' | ',')
    });
    text.split_at(text.len() - rest.len())
}

/// `object_keys`' merge, if it is clean.
fn clean_keys(lang: Language, texts: [&str; 3], opts: &line::MergeOptions) -> Option<String> {
    let [b, o, t] = texts;
    match object_keys::merge(lang, b, o, t, opts) {
        Some((text, 0)) => Some(text),
        _ => None,
    }
}

/// Merges the literals of a Go unit by key and the code around them by line.
fn go_unit(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    files: [&str; 3],
) -> Option<String> {
    let [b, o, t] = texts;
    let parsed = [parse(b)?, parse(o)?, parse(t)?];
    let [lb, lo, lt] = [0, 1, 2].map(|i| literals(&parsed[i], texts[i], kind));
    let mut edits: [Vec<(Range<usize>, String)>; 3] = Default::default();
    for (opener, at) in lb {
        // `None` for an opener that a version has twice.
        let (Some(at_b), Some(Some(at_o)), Some(Some(at_t))) = (at, lo.get(opener), lt.get(opener))
        else {
            continue;
        };
        let ranges = [at_b, at_o.clone(), at_t.clone()];
        let [x, y, z] = [
            b.get(ranges[0].clone())?,
            o.get(ranges[1].clone())?,
            t.get(ranges[2].clone())?,
        ];
        if x == y || x == z || y == z {
            continue;
        }
        let Some(text) = go_literal([x, y, z], &parsed, texts, files, opts) else {
            continue;
        };
        for (edits, range) in edits.iter_mut().zip(ranges) {
            edits.push((range, text.clone()));
        }
    }
    if edits[0].is_empty() {
        return None;
    }
    let [eb, eo, et] = edits;
    let [b, o, t] = [replace(b, eb)?, replace(o, eo)?, replace(t, et)?];
    let m = line_merge(&b, &o, &t, opts);
    (m.is_clean() && parse(&m.text).is_some()).then_some(m.text)
}

fn parse(src: &str) -> Option<Parsed> {
    parse_with_tree(Language::Go, src).ok()
}

/// `src` with each range, none of which overlap, replaced by its text.
fn replace(src: &str, mut edits: Vec<(Range<usize>, String)>) -> Option<String> {
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(src.len());
    let mut at = 0;
    for (range, text) in edits {
        out.push_str(src.get(at..range.start)?);
        out.push_str(&text);
        at = range.end;
    }
    out.push_str(src.get(at..)?);
    Some(out)
}

/// The composite literals of a unit that are in no other, by the text from
/// the start of their line through their opening brace: where each is, or
/// `None` if several open alike. In a top-level `var` only those in a closure:
/// `object_keys` and `go_map_keys` own the others.
fn literals<'a>(
    parsed: &Parsed,
    src: &'a str,
    kind: EntityKind,
) -> HashMap<&'a str, Option<Range<usize>>> {
    let mut out = HashMap::new();
    let mut todo = vec![(parsed.tree.root_node(), kind != EntityKind::Constant)];
    while let Some((node, wanted)) = todo.pop() {
        if node.kind() != "composite_literal" {
            let wanted = wanted || node.kind() == "func_literal";
            todo.extend(named_children(node).into_iter().map(|n| (n, wanted)));
            continue;
        }
        let range = node.byte_range();
        let opener = node.child_by_field_name("body").and_then(|body| {
            let line = src.get(..range.start)?.rfind('\n').map_or(0, |i| i + 1);
            src.get(line..body.start_byte() + 1)
        });
        if let (Some(opener), true) = (opener, wanted) {
            out.entry(opener)
                .and_modify(|at| *at = None)
                .or_insert(Some(range));
        }
    }
    out
}

/// The merge of three versions of one Go literal, `None` if in any doubt.
/// `units` are the units they are in, `parsed` their trees, and `files` the
/// whole files.
fn go_literal(
    versions: [&str; 3],
    parsed: &[Parsed; 3],
    units: [&str; 3],
    files: [&str; 3],
    opts: &line::MergeOptions,
) -> Option<String> {
    let [b, o, t] = versions.map(|v| format!("{DECLARE}{v}"));
    let [lb, lo, lt] = [
        object_keys::literal(Language::Go, &b, Shape::Object)?,
        object_keys::literal(Language::Go, &o, Shape::Object)?,
        object_keys::literal(Language::Go, &t, Shape::Object)?,
    ];
    let sides = [&lb, &lo, &lt];
    if !additions_safe(sides) || !names_safe(&b, sides, parsed, units, files) {
        return None;
    }
    let text = clean_keys(Language::Go, [&b, &o, &t], opts)?;
    text.strip_prefix(DECLARE).map(str::to_owned)
}

/// The entries one side added, by the base key they follow.
type Added<'l, 'a> = HashMap<Option<&'l str>, Vec<&'l Item<'a>>>;

fn added<'l, 'a>(base: &HashSet<&str>, side: &'l Literal<'a>) -> Added<'l, 'a> {
    let mut out = Added::new();
    let mut anchor = None;
    for item in &side.items {
        if base.contains(item.key.as_str()) {
            anchor = Some(item.key.as_str());
        } else {
            out.entry(anchor).or_default().push(item);
        }
    }
    out
}

/// Whether the entries both sides added can stand in one literal, in the order
/// `object_keys` gives them. See the module's documentation.
fn additions_safe([b, o, t]: [&Literal; 3]) -> bool {
    let base: HashSet<&str> = b.items.iter().map(|i| i.key.as_str()).collect();
    let [ours, theirs] = [o, t].map(|side| added(&base, side));
    for (anchor, mine) in &ours {
        let Some(other) = theirs.get(anchor) else {
            continue;
        };
        let alike = mine.iter().map(|i| &i.key).eq(other.iter().map(|i| &i.key));
        if !alike
            && !mine
                .iter()
                .chain(other)
                .all(|i| is_basic(i) && calls_nothing(i))
        {
            return false;
        }
    }
    let place = |side: &Added| -> HashMap<String, Option<String>> {
        side.iter()
            .flat_map(|(at, items)| items.iter().map(|i| (i.key.clone(), at.map(str::to_owned))))
            .collect()
    };
    let (in_ours, in_theirs) = (place(&ours), place(&theirs));
    // One key added at two places: which place wins decides when a call runs.
    let moved = |i: &Item| {
        in_theirs
            .get(&i.key)
            .is_some_and(|at| in_ours.get(&i.key) != Some(at))
    };
    !ours
        .values()
        .flatten()
        .any(|i| moved(i) && !calls_nothing(i))
}

/// Whether no two names the merge brings together, or puts in a new order, can
/// be one key of a map. `base` is the base version `object_keys` read.
fn names_safe(
    base: &str,
    [b, o, t]: [&Literal; 3],
    parsed: &[Parsed; 3],
    units: [&str; 3],
    files: [&str; 3],
) -> bool {
    let same_keys = |x: &Literal, y: &Literal| {
        let [x, y] = [x, y].map(|l| l.items.iter().map(|i| &i.key));
        x.eq(y)
    };
    // The merge then has the keys of one side, in its order.
    if same_keys(o, b) || same_keys(t, b) || same_keys(o, t) {
        return true;
    }
    let names = |l: &'_ Literal| -> Vec<String> {
        let names = l.items.iter().filter(|i| !is_basic(i));
        names.map(|i| i.key.clone()).collect()
    };
    let old = names(b);
    let all = [old.clone(), names(o), names(t)].concat();
    let all: HashSet<&str> = all.iter().map(String::as_str).collect();
    if all.is_empty() {
        return true;
    }
    let added: Vec<&str> = all
        .iter()
        .copied()
        .filter(|name| !old.iter().any(|o| o == name))
        .collect();
    let [pb, po, pt] = parsed;
    let units = [(pb, units[0]), (po, units[1]), (pt, units[2])];
    !units
        .iter()
        .any(|(p, src)| uses_variable(p.tree.root_node(), src, &added))
        && go_map_keys::keys_are_fields(base, &all, units, files) == Some(true)
}

/// Whether the entry's key is a string or an integer literal, of which two
/// different ones are never equal.
fn is_basic(item: &Item) -> bool {
    item.text
        .starts_with(|c: char| c == '"' || c.is_ascii_digit())
}

/// Whether building the entry's value neither calls nor receives anything.
fn calls_nothing(item: &Item) -> bool {
    let src = format!("{DECLARE}T{{{}}}", item.text);
    parse(&src).is_some_and(|p| {
        !any_node(p.tree.root_node(), |n| {
            n.kind() == "call_expression"
                || n.kind() == "type_conversion_expression"
                || (n.kind() == "unary_expression"
                    && n.child_by_field_name("operator")
                        .is_some_and(|op| op.kind() == "<-"))
        })
    })
}

/// Whether one of `names` is an identifier under `root` anywhere but as the
/// key of a literal's entry.
fn uses_variable(root: Node, src: &str, names: &[&str]) -> bool {
    any_node(root, |n| {
        n.kind() == "identifier"
            && src
                .get(n.byte_range())
                .is_some_and(|text| names.contains(&text))
            && !is_key(n)
    })
}

fn is_key(name: Node) -> bool {
    let Some(element) = name.parent() else {
        return false;
    };
    element.parent().is_some_and(|entry| {
        entry.kind() == "keyed_element" && entry.child_by_field_name("key") == Some(element)
    })
}

fn any_node(root: Node, test: impl Fn(Node) -> bool) -> bool {
    let mut todo = vec![root];
    while let Some(node) = todo.pop() {
        if test(node) {
            return true;
        }
        todo.extend(named_children(node));
    }
    false
}
