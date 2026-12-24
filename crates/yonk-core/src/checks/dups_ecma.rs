//! A TypeScript enum member, or a `let`, `const` or `class` of one block,
//! that the merged file has twice while base and both sides have it once:
//! each side added it on different lines. The texts merge clean and the
//! result doesn't compile, or doesn't load (bead yonk-wxhgh).
//!
//! Only the merged text says where the duplicate is; blocks and enums are
//! never matched between versions. A name that base or a side already
//! repeats anywhere in the file is left alone. Not reported: a clash with
//! something that may itself repeat (`var`, a function, a parameter), and
//! top-level definitions, which [`super::duplicate_definitions`] compares.

use super::{
    enum_member_name, node_field, strip_dup_suffix, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, BASE, MERGED, OURS, THEIRS,
};
use std::collections::{BTreeMap, HashMap};
use tree_sitter::{Node, Tree};

/// The enum's name for a member, `None` for a local; then the name itself.
type Key<'a> = (Option<&'a str>, &'a str);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| uses_ts(f.lang)) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let repeats = |v: usize| f.trees[v].as_deref().map(|t| repeated(t, f.src[v]));
        let Some(mut found) = repeats(MERGED) else {
            continue;
        };
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => found.retain(|k, _| !before.contains_key(k)),
                None => found.clear(),
            }
        }
        for (key, n) in found {
            // `duplicate_definitions` runs first and sees some of these.
            if out.iter().any(|o| {
                o.kind == FindingKind::DuplicateDefinition
                    && o.path.as_deref() == f.path
                    && names(&o.symbol, key)
            }) {
                continue;
            }
            let (symbol, message) = match key {
                (Some(owner), name) => (
                    format!("{owner}.{name}"),
                    format!(
                        "the merged file has the member `{name}` {n} times in enum `{owner}`, which doesn't compile"
                    ),
                ),
                (None, name) => (
                    name.to_string(),
                    format!(
                        "the merged file declares `{name}` {n} times in one block, which is a syntax error"
                    ),
                ),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol,
                side: None,
                message,
            });
        }
    }
}

/// Whether the entity name `symbol` (`if (X)/Z`, `K.Z`, `K.'Z'`) is `key`.
fn names(symbol: &str, (owner, name): Key) -> bool {
    let Some(owner) = owner else {
        return symbol.rsplit('/').next() == Some(name);
    };
    symbol
        .trim_end_matches(['\'', '"', ']'])
        .strip_suffix(name)
        .and_then(|s| s.trim_end_matches(['\'', '"', '[']).strip_suffix('.'))
        .and_then(|s| s.rsplit('/').next())
        .is_some_and(|s| strip_dup_suffix(s) == owner)
}

/// The names `tree` has more than once in one container (an enum body, a
/// block, the cases of a `switch`), with their highest count.
fn repeated<'a>(tree: &Tree, src: &'a str) -> BTreeMap<Key<'a>, usize> {
    let mut out = BTreeMap::new();
    walk(tree, |node| {
        let mut owner = None;
        let mut found = Vec::new();
        match node.kind() {
            "enum_declaration" => {
                owner = node_field(node, "name", src);
                let Some(body) = node.child_by_field_name("body").filter(|_| owner.is_some())
                else {
                    return;
                };
                let mut c = body.walk();
                found.extend(body.named_children(&mut c).filter_map(|m| {
                    let name = match m.kind() {
                        "enum_assignment" => m.child_by_field_name("name")?,
                        _ => m,
                    };
                    enum_member_name(name, src)
                }));
            }
            "statement_block" => {
                let mut c = node.walk();
                for statement in node.named_children(&mut c) {
                    declared(statement, src, &mut found);
                }
            }
            // The cases share one scope; one with its own `{}` is a block.
            "switch_body" => {
                let mut c = node.walk();
                for case in node.named_children(&mut c) {
                    // The label (`case Z:`) declares nothing.
                    let label = case.child_by_field_name("value");
                    let mut c = case.walk();
                    for statement in case.named_children(&mut c).filter(|&s| Some(s) != label) {
                        declared(statement, src, &mut found);
                    }
                }
            }
            _ => return,
        }
        if found.len() < 2 {
            return;
        }
        let mut counts = HashMap::new();
        for name in found {
            *counts.entry(name).or_insert(0) += 1;
        }
        for (name, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
            let most = out.entry((owner, name)).or_insert(n);
            *most = n.max(*most);
        }
    });
    out
}

/// Add the names `statement` itself binds in its block with `let`, `const`
/// or `class`, not those of blocks inside it.
fn declared<'a>(statement: Node, src: &'a str, out: &mut Vec<&'a str>) {
    let mut work = vec![statement];
    while let Some(node) = work.pop() {
        let mut c = node.walk();
        match node.kind() {
            // In a namespace.
            "export_statement" => work.extend(node.child_by_field_name("declaration")),
            // A `declare global` block, a child too, is not followed.
            "ambient_declaration" => work.extend(node.named_children(&mut c)),
            "lexical_declaration" => work.extend(
                node.named_children(&mut c)
                    .filter(|d| d.kind() == "variable_declarator")
                    .filter_map(|d| d.child_by_field_name("name")),
            ),
            "class_declaration" | "abstract_class_declaration" => {
                work.extend(node.child_by_field_name("name"));
            }
            // Destructuring: never a key or a default value.
            "object_pattern" | "array_pattern" | "rest_pattern" => {
                work.extend(node.named_children(&mut c));
            }
            "pair_pattern" => work.extend(node.child_by_field_name("value")),
            "assignment_pattern" | "object_assignment_pattern" => {
                work.extend(node.child_by_field_name("left"));
            }
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                // An escape (`\u007a`) may spell another name.
                out.extend(src.get(node.byte_range()).filter(|n| !n.contains('\\')));
            }
            _ => {}
        }
    }
}
