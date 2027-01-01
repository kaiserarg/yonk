//! A member of a class, namespace, module or `if` block that one side deleted
//! and the other moved. So too a field, method or variant of a struct,
//! interface, enum or type literal, and a line of a Go `const ( ... )`.
//!
//! ```java
//! class A {
//!     void m() {}             // ours deletes this line,
//!                             // theirs moves it below the static block
//!     static { go(); }
//! }
//! ```
//!
//! Git's line merge takes the moved copy of a one-line member for an addition,
//! and is clean with it: the delete is lost. Past code without a name the
//! member counts as unmoved, so `delete_against_move` in `merge.rs`
//! can't tell. For the top level of a file, the parent module does.
//! Code in functions isn't looked at.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use tree_sitter::{Node, Tree};

use super::{code_line, Sources};
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;

/// Nodes whose named children are members.
const BODIES: &[&str] = &[
    "annotation_type_body",
    "block",
    "class_body",
    "declaration_list",
    "enum_body",
    "enum_body_declarations",
    "enum_member_declaration_list",
    "enum_variant_list",
    "field_declaration_list",
    "interface_body",
    "object_type",
    "statement_block",
    // Go has no node for the lines in these parentheses or braces.
    "const_declaration",
    "interface_type",
    "type_declaration",
    "var_spec_list",
];

/// Nodes that can have a body in them, or another of these. No function is
/// one, so a body below them is never a function's.
const HOLDERS: &[&str] = &[
    // Types, namespaces and modules.
    "abstract_class_declaration",
    "annotation_type_declaration",
    "class",
    "class_declaration",
    "class_definition",
    "enum_declaration",
    "enum_item",
    "enum_variant",
    "foreign_mod_item",
    "impl_item",
    "interface_declaration",
    "internal_module",
    "mod_item",
    "module",
    "namespace_declaration",
    "record_declaration",
    "struct_declaration",
    "struct_item",
    "trait_item",
    "type_alias",
    "type_alias_declaration",
    "type_spec",
    "union_item",
    // A type written out in another: `x: { a: number }[]`, `x []struct{ a int }`.
    "array_type",
    "field_declaration",
    "generic_type",
    "intersection_type",
    "map_type",
    "parenthesized_type",
    "pointer_type",
    "property_signature",
    "readonly_type",
    "slice_type",
    "struct_type",
    "type_annotation",
    "type_arguments",
    "union_type",
    // Statements with blocks.
    "catch_clause",
    "elif_clause",
    "else_clause",
    "except_clause",
    "finally_clause",
    "for_in_statement",
    "for_statement",
    "if_statement",
    "try_statement",
    "while_statement",
    "with_statement",
    // What stands around a type or a namespace.
    "ambient_declaration",
    "assignment_expression",
    "decorated_definition",
    "export_statement",
    "expression_statement",
    "field_definition",
    "lexical_declaration",
    "public_field_definition",
    "var_declaration",
    "var_spec",
    "variable_declaration",
    "variable_declarator",
];

/// Children of a body that are no members of their own: an attribute goes with
/// the code below it, and imports merge as a set.
const NO_MEMBERS: &[&str] = &[
    "attribute_item",
    "decorator",
    "enum_body_declarations",
    "future_import_statement",
    "import_from_statement",
    "import_statement",
    "inner_attribute_item",
    "pass_statement",
    "use_declaration",
    "using_directive",
];

/// A member: where it stands, and its text.
struct Member<'s> {
    /// The names and headers of the blocks around it, hashed. 0 is the file itself.
    scope: u64,
    text: &'s str,
}

/// Whether `merged`, a clean text, has a member that stood once in base and
/// that one side deleted or edited while the other kept it once. Counted in
/// the member's own block, and in the whole file: there the block may have got
/// another name, or the member another block.
pub(super) fn came_back(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let [base, ours, theirs] = parses;
    let now = [
        members(&ours.tree, src.ours),
        members(&theirs.tree, src.theirs),
    ];
    let same = now.each_ref().map(|v| {
        let places = v.iter().map(|m| (m.scope, m.text));
        places.collect::<HashSet<_>>()
    });
    let was = members(&base.tree, src.base);
    let mut gone: Vec<(u64, String)> = was
        .iter()
        .filter(|m| m.scope != 0 && same.iter().any(|s| !s.contains(&(m.scope, m.text))))
        .map(|m| (m.scope, words(m.text)))
        .collect();
    if gone.is_empty() {
        return false;
    }
    // An edited method is gone too, but its old text is seldom in the result:
    // the rest, with its parse, runs for few merges only.
    let text = words(merged);
    gone.retain(|(_, s)| text.contains(s.as_str()));
    if gone.is_empty() {
        return false;
    }
    let [was, ours, theirs] = [&was, &now[0], &now[1]].map(|v| counts(v));
    let deleted: Vec<(Option<u64>, String)> = gone
        .into_iter()
        .flat_map(|(scope, s)| [(Some(scope), s.clone()), (None, s)])
        .filter(|at| {
            let count = |m: &Counts| m.get(at).copied().unwrap_or(0);
            let deleter = match (count(&was), count(&ours), count(&theirs)) {
                (1, 0, 1) => src.ours,
                (1, 1, 0) => src.theirs,
                _ => return false,
            };
            // `members` doesn't look everywhere: a side that seems to have
            // deleted it from the file may have it in a function.
            at.0.is_some() || !words(deleter).contains(at.1.as_str())
        })
        .collect();
    if deleted.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = counts(&members(&result.tree, merged));
    deleted.iter().any(|at| result.contains_key(at))
}

/// The members of every body in a file that isn't a function's, and the
/// top-level nodes.
fn members<'s>(tree: &Tree, src: &'s str) -> Vec<Member<'s>> {
    let mut found = Vec::new();
    // A stack of its own: an `else if` chain can be as deep as the file is long.
    let root = tree.root_node();
    let mut open = vec![(root, 0)];
    while let Some((node, mut scope)) = open.pop() {
        let is_body = node == root || BODIES.contains(&node.kind());
        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        // A `{ ... } | { ... }` nests to the left: what stands before its last
        // block is the other blocks, and names nothing.
        let is_sum = matches!(node.kind(), "union_type" | "intersection_type");
        if !is_body && !is_sum {
            // What names the blocks in `node`, an `else` too: the name of a
            // class, which stays when a side changes what it extends, else
            // all that stands before the first block.
            let body = children.iter().find(|c| BODIES.contains(&c.kind()));
            let name = match (node.child_by_field_name("name"), body) {
                (Some(name), _) => Some(name.byte_range()),
                (None, Some(body)) => Some(node.start_byte()..body.start_byte()),
                (None, None) => None,
            };
            if let Some(name) = name.and_then(|n| src.get(n)) {
                scope = inside(scope, node, name);
            }
        }
        for child in children {
            let kind = child.kind();
            if is_body
                && !child.is_extra()
                && !kind.contains("comment")
                && !NO_MEMBERS.contains(&kind)
            {
                let text = src.get(child.byte_range()).unwrap_or("");
                if text.lines().any(|l| code_line(l).is_some()) {
                    found.push(Member { scope, text });
                }
            }
            if is_body && BODIES.contains(&kind) {
                open.push((child, inside(scope, child, "")));
            } else if BODIES.contains(&kind) || HOLDERS.contains(&kind) {
                open.push((child, scope));
            }
        }
    }
    found
}

/// The scope of what stands in `node`, which has this name or header, in `scope`.
fn inside(scope: u64, node: Node, header: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    (scope, node.kind(), words(header)).hash(&mut hash);
    hash.finish().max(1)
}

/// How often each text occurs in a block, and in the whole file (`None`).
type Counts = HashMap<(Option<u64>, String), usize>;

/// Counts `members`, whatever their whitespace: one that a side only laid out
/// anew is not deleted.
fn counts(members: &[Member]) -> Counts {
    let mut n = HashMap::new();
    for m in members {
        let text = words(m.text);
        *n.entry((Some(m.scope), text.clone())).or_default() += 1;
        *n.entry((None, text)).or_default() += 1;
    }
    n
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
