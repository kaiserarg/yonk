//! Reads of a name that a side has and base had not, counted by the
//! definition they are in.
//!
//! A read on a changed line is not new when its definition read the name
//! before: `isFunction(x)` that became `y && isFunction(x)` is the same read.
//! A definition goes by its name and the names around it. Top-level code has
//! no name: a statement goes by its text, or by its place when one statement
//! was replaced by one of the same kind. What has no pair in base is new.

use super::reads::{family, top_level, Family};
use crate::parse::Parsed;
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

/// The reads that one definition, or one top-level statement, has itself.
struct Owner<'t> {
    node: Node<'t>,
    reads: usize,
}

/// Whether the second of `versions` (base and a side, each with its parse)
/// reads `name`, which neither binds, in a place or as often as base did not.
pub(super) fn gained(lang: Language, versions: [(&str, &Parsed); 2], name: &str) -> bool {
    let Some(fam) = family(lang) else {
        return false;
    };
    let [(was, was_tree), (now, now_tree)] = versions;
    let [old, new] = versions.map(|(src, parsed)| {
        let mut owners: HashMap<usize, Owner> = HashMap::new();
        for at in top_level(lang, src, parsed, name) {
            let root = parsed.tree.root_node();
            let Some(node) = owner(fam, root, at) else {
                continue;
            };
            let found = owners.entry(node.id());
            found.or_insert(Owner { node, reads: 0 }).reads += 1;
        }
        owners.into_values().collect::<Vec<_>>()
    });
    let mut statements = None;
    let mut taken = vec![false; old.len()];
    let (mut left, text) = (Vec::new(), |src, n: Node| text(src, n).to_owned());
    // What is the same in both goes first, so that an edited copy of it
    // cannot take its pair.
    for o in &new {
        let same = |p: &Owner| {
            p.reads >= o.reads
                && path(fam, p.node, was) == path(fam, o.node, now)
                && text(was, p.node) == text(now, o.node)
        };
        match (0..old.len()).find(|&i| !taken[i] && same(&old[i])) {
            Some(i) => taken[i] = true,
            None => left.push(o),
        }
    }
    left.into_iter().any(|o| {
        let pair = if defines(fam, o.node, now).is_some() {
            let key = path(fam, o.node, now);
            only(fam, now_tree, now, &key)
                .and_then(|_| only(fam, was_tree, was, &key))
                .filter(|n| n.kind() == o.node.kind())
        } else {
            statements
                .get_or_insert_with(|| replaced(fam, [(was, was_tree), (now, now_tree)]))
                .iter()
                .find(|(_, n)| n.id() == o.node.id())
                .map(|(b, _)| *b)
        };
        let before = pair.and_then(|n| (0..old.len()).find(|&i| old[i].node.id() == n.id()));
        !before.is_some_and(|i| !taken[i] && old[i].reads >= o.reads)
    })
}

fn text<'a>(src: &'a str, node: Node) -> &'a str {
    src.get(node.byte_range()).unwrap_or_default()
}

/// The innermost definition around the byte `at`, or else the top-level
/// statement it is in.
fn owner<'t>(fam: Family, root: Node<'t>, at: usize) -> Option<Node<'t>> {
    let mut node = root.descendant_for_byte_range(at, at + 1)?;
    loop {
        let parent = node.parent()?;
        if is_definition(fam, node) || parent.id() == root.id() {
            return Some(node);
        }
        node = parent;
    }
}

fn is_definition(fam: Family, node: Node) -> bool {
    let function = |n: Node| matches!(n.kind(), "arrow_function" | "function_expression");
    let kind = node.kind();
    match fam {
        Family::Python => matches!(kind, "function_definition" | "class_definition"),
        Family::Go => matches!(
            kind,
            "function_declaration" | "method_declaration" | "type_spec"
        ),
        Family::Ecma => match kind {
            "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "method_definition" => true,
            "variable_declarator" | "public_field_definition" | "field_definition" => {
                node.child_by_field_name("value").is_some_and(function)
            }
            _ => false,
        },
    }
}

/// The name of the definition `node`, with the receiver's type for a Go
/// method and `get` or `set` for an accessor.
fn defines(fam: Family, node: Node, src: &str) -> Option<String> {
    if !is_definition(fam, node) {
        return None;
    }
    let name = node
        .child_by_field_name("name")
        .or_else(|| node.child_by_field_name("property"))?;
    let mut c = node.walk();
    let before = match fam {
        Family::Go => node
            .child_by_field_name("receiver")
            .and_then(|r| r.named_child(0))
            .and_then(|p| p.child_by_field_name("type"))
            .map_or("", |t| text(src, t)),
        _ => node
            .children(&mut c)
            .find(|n| matches!(n.kind(), "get" | "set"))
            .map_or("", |n| n.kind()),
    };
    Some(format!("{before} {}", text(src, name)))
}

/// The names of the definitions around `node`, its own last.
fn path(fam: Family, node: Node, src: &str) -> Vec<String> {
    let up = std::iter::successors(Some(node), |n| n.parent());
    let mut names: Vec<String> = up.filter_map(|n| defines(fam, n, src)).collect();
    names.reverse();
    names
}

/// The definition that `key` names, when it is the only one.
fn only<'t>(fam: Family, parsed: &'t Parsed, src: &str, key: &[String]) -> Option<Node<'t>> {
    let mut found = Vec::new();
    super::any(parsed.tree.root_node(), |n| {
        if defines(fam, n, src).as_ref() == key.last() && path(fam, n, src) == key {
            found.push(n);
        }
        found.len() > 1
    });
    match found[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// The top-level statements of base that the side replaced one for one, with
/// what stands there now: the same kind of statement, for the same name.
fn replaced<'t>(fam: Family, versions: [(&str, &'t Parsed); 2]) -> Vec<(Node<'t>, Node<'t>)> {
    let [old, new] = versions.map(|(src, parsed)| top(fam, parsed.tree.root_node(), src));
    let whole = |all: &[(Node, String)]| all.iter().map(|(_, l)| l.as_str()).collect::<String>();
    let [one, two] = [whole(&old), whole(&new)];
    let gone = crate::line::inserted_hunks(&two, &one);
    let come = crate::line::inserted_hunks(&one, &two);
    let kept = |all: &[(Node, String)], cut: &[std::ops::Range<usize>]| -> Vec<String> {
        let inside = |i: &usize| cut.iter().any(|r| r.contains(i));
        let left = (0..all.len()).filter(|i| !inside(i));
        left.map(|i| all[i].1.clone()).collect()
    };
    // The two diffs must tell the same story.
    if kept(&old, &gone) != kept(&new, &come) {
        return Vec::new();
    }
    // Each run by the number of kept statements above it.
    let places = |cut: &[std::ops::Range<usize>]| {
        let mut before = 0;
        let mut at = HashMap::new();
        for r in cut {
            at.insert(r.start - before, r.clone());
            before += r.len();
        }
        at
    };
    let gone = places(&gone);
    let mut pairs = Vec::new();
    for (place, r) in places(&come) {
        let Some(g) = gone.get(&place).filter(|g| g.len() == 1 && r.len() == 1) else {
            continue;
        };
        let (b, n) = (old[g.start].0, new[r.start].0);
        if b.kind() == n.kind() && target(b, versions[0].0) == target(n, versions[1].0) {
            pairs.push((b, n));
        }
    }
    pairs
}

/// The top-level statements, each with one line that stands for it: its text,
/// or its name when it is a definition. Imports and comments are left out.
fn top<'t>(fam: Family, root: Node<'t>, src: &str) -> Vec<(Node<'t>, String)> {
    let mut c = root.walk();
    root.named_children(&mut c)
        .filter(|n| !n.kind().contains("import") && n.kind() != "comment")
        .map(|n| {
            // `export function f`, or a decorated Python definition.
            let inner = n
                .child_by_field_name("declaration")
                .or_else(|| n.child_by_field_name("definition"));
            let line = match defines(fam, inner.unwrap_or(n), src) {
                Some(name) => format!("definition {name}"),
                None => format!("{:?}", text(src, n)),
            };
            (n, line + "\n")
        })
        .collect()
}

/// What a top-level statement assigns to or declares first.
fn target<'a>(statement: Node, src: &'a str) -> Option<&'a str> {
    let mut found = None;
    super::any(statement, |n| {
        found = match n.kind() {
            "assignment" | "assignment_expression" => n.child_by_field_name("left"),
            "variable_declarator" | "var_spec" | "const_spec" => n.child_by_field_name("name"),
            _ => None,
        };
        found.is_some()
    });
    found.map(|n| text(src, n))
}
