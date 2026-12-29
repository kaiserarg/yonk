//! The uses of a deleted name in a Java file that are proven to be of
//! something else (bead yonk-1lp83.40): a parameter, a local, a record
//! component, or the key of an annotation (`@Ann(slug = 1)`). The deleted
//! definition may be a type or a member.
//!
//! [`super::MemberFilter`] takes these off its counts, so a wrong one hides a
//! real break. Every form not listed here is therefore a use: `slug()` calls
//! the method and `case SLUG:` names the enum constant whatever variable has
//! the name, and a type is never a variable.
//!
//! Limits, all of which count as uses:
//! - a pattern's variable (`a instanceof T slug`, a record pattern), whose
//!   scope follows the control flow;
//! - a variable read in a class inside its scope, which may inherit a field
//!   with the name;
//! - a key, if the merge has any annotation with an element of the name.

use super::{walk, FileAnalysis, BASE, OURS, THEIRS};
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// How many uses of `name` in version `v` of `f` are proven not to be of a
/// deleted type or member; `None` without a tree.
pub(super) fn foreign_uses(
    files: &[FileAnalysis],
    f: &FileAnalysis,
    v: usize,
    name: &str,
) -> Option<usize> {
    let src = f.src[v];
    if !src.contains(name) {
        return Some(0);
    }
    let found = count(&*f.tree(v)?, src, name);
    let keys = if found.keys > 0 && !declares_element(files, name) {
        found.keys
    } else {
        0
    };
    Some(found.variables + keys)
}

/// Whether an annotation in the inputs has an element `name`, so a key may be
/// a use of it. True when unsure.
fn declares_element(files: &[FileAnalysis], name: &str) -> bool {
    files.iter().filter(|f| f.lang.name() == "java").any(|f| {
        [BASE, OURS, THEIRS].into_iter().any(|v| {
            let src = f.src[v];
            if !src.contains("interface") || !src.contains(name) {
                return false;
            }
            let Some(tree) = f.tree(v) else {
                return true;
            };
            let mut found = false;
            walk(&tree, |node| {
                found |= node.kind() == "annotation_type_element_declaration"
                    && node
                        .child_by_field_name("name")
                        .is_some_and(|n| src.get(n.byte_range()) == Some(name));
            });
            found
        })
    })
}

/// The occurrences of the name that are not of a type or method.
struct Foreign {
    /// Of a variable.
    variables: usize,
    /// Keys of annotations.
    keys: usize,
}

/// A node on the way down from the root.
#[derive(Clone, Copy)]
struct Step<'t> {
    node: Node<'t>,
    /// Its field in its parent.
    field: Option<&'static str>,
    /// Where the innermost class body around it starts; 0 outside of any.
    body: usize,
}

/// What an occurrence of the name is.
enum Role {
    /// It may be the deleted definition.
    Use,
    /// The key of an annotation.
    Key,
    /// A variable nothing can read.
    Unread,
    /// It binds the name in this range of the class body that starts there,
    /// so it and the reads there are foreign.
    Binds(Range<usize>, usize),
    /// A use unless a variable is bound around it.
    Reads,
}

/// The variables and reads directly in one class body.
#[derive(Default)]
struct Body {
    bound: Vec<Range<usize>>,
    reads: Vec<usize>,
}

fn is_class_body(kind: &str) -> bool {
    matches!(
        kind,
        "class_body" | "interface_body" | "enum_body" | "annotation_type_body"
    )
}

/// The occurrences of `name` in `tree` that are proven foreign.
fn count(tree: &Tree, src: &str, name: &str) -> Foreign {
    let mut out = Foreign {
        variables: 0,
        keys: 0,
    };
    let mut bodies: HashMap<usize, Body> = HashMap::new();
    // The node the cursor is on, after its ancestors. Kept here because
    // `Node::parent` searches from the root.
    let mut path: Vec<Step> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let body = path.last().map_or(0, |up| {
            if is_class_body(up.node.kind()) {
                up.node.start_byte()
            } else {
                up.body
            }
        });
        path.push(Step {
            node,
            field: cursor.field_name(),
            body,
        });
        if node.kind() == "identifier" && src.get(node.byte_range()) == Some(name) {
            match role(&path) {
                Role::Use => {}
                Role::Key => out.keys += 1,
                Role::Unread => out.variables += 1,
                Role::Binds(range, body) => {
                    out.variables += 1;
                    bodies.entry(body).or_default().bound.push(range);
                }
                Role::Reads => bodies
                    .entry(body)
                    .or_default()
                    .reads
                    .push(node.start_byte()),
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            path.pop();
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                out.variables += bodies.into_values().map(covered).sum::<usize>();
                return out;
            }
        }
    }
}

/// How many of the reads are in a range that binds the name. The ranges are
/// sorted and joined first: a generated file has many of both.
fn covered(body: Body) -> usize {
    let Body { mut bound, reads } = body;
    bound.sort_unstable_by_key(|s| s.start);
    bound.dedup_by(|next, last| {
        let overlap = next.start <= last.end;
        if overlap {
            last.end = last.end.max(next.end);
        }
        overlap
    });
    let inside = |at: usize| {
        let after = bound.partition_point(|s| s.start <= at);
        bound[..after].last().is_some_and(|s| at < s.end)
    };
    reads.iter().filter(|&&at| inside(at)).count()
}

/// The [`Role`] of the identifier that ends `path`.
fn role(path: &[Step]) -> Role {
    let [up @ .., step] = path else {
        return Role::Use;
    };
    let [rest @ .., parent] = up else {
        return Role::Use;
    };
    let owner = rest.last().map(|s| s.node);
    let node = parent.node;
    let binds = |range: Option<Range<usize>>| match range {
        Some(range) => Role::Binds(range, step.body),
        None => Role::Use,
    };
    let body_of = |n: Node| n.child_by_field_name("body").map(|b| b.byte_range());
    match (node.kind(), step.field) {
        ("element_value_pair", Some("key")) => Role::Key,
        ("formal_parameter", Some("name")) => parameter(rest),
        ("variable_declarator", Some("name")) => match rest {
            [list @ .., spread] if spread.node.kind() == "spread_parameter" => parameter(list),
            [scopes @ .., local] if local.node.kind() == "local_variable_declaration" => {
                binds(local_scope(scopes).map(|end| node.end_byte()..end))
            }
            _ => Role::Use,
        },
        ("lambda_expression", Some("parameters")) => binds(body_of(node)),
        ("inferred_parameters", _) => binds(owner.and_then(body_of)),
        ("catch_formal_parameter", Some("name")) => binds(owner.and_then(body_of)),
        ("enhanced_for_statement", Some("name")) => binds(body_of(node)),
        // Read by the resources after it and the body, not by `catch`.
        ("resource", Some("name")) => {
            let end = match rest {
                [.., statement, _] => body_of(statement.node).map(|b| b.end),
                _ => None,
            };
            binds(end.map(|end| node.end_byte()..end))
        }
        (
            "argument_list"
            | "array_access"
            | "array_initializer"
            | "assert_statement"
            | "assignment_expression"
            | "binary_expression"
            | "dimensions_expr"
            | "expression_statement"
            | "for_statement"
            | "guard"
            | "parenthesized_expression"
            | "return_statement"
            | "ternary_expression"
            | "throw_statement"
            | "unary_expression"
            | "update_expression"
            | "yield_statement",
            _,
        )
        | ("cast_expression" | "variable_declarator" | "enhanced_for_statement", Some("value"))
        | ("instanceof_expression", Some("left"))
        | ("lambda_expression", Some("body")) => Role::Reads,
        // In `Slug.this` and `Slug.super.f()` it is a type.
        ("field_access" | "method_invocation", Some("object")) if !qualifies_this(node) => {
            Role::Reads
        }
        _ => Role::Use,
    }
}

/// The [`Role`] of the name of a parameter in the list that ends `path`.
fn parameter(path: &[Step]) -> Role {
    let [.., owner, list] = path else {
        return Role::Use;
    };
    if list.node.kind() != "formal_parameters" {
        return Role::Use;
    }
    let Some(body) = owner.node.child_by_field_name("body") else {
        // An abstract method.
        return if owner.node.kind() == "method_declaration" {
            Role::Unread
        } else {
            Role::Use
        };
    };
    match owner.node.kind() {
        "method_declaration" | "constructor_declaration" | "lambda_expression" => {
            Role::Binds(body.byte_range(), owner.body)
        }
        // A component is a field of the record.
        "record_declaration" => Role::Binds(body.byte_range(), body.start_byte()),
        _ => Role::Use,
    }
}

/// Where the scope of a local variable declared directly under `path` ends.
fn local_scope(path: &[Step]) -> Option<usize> {
    let scope = match path {
        [.., switch, group] if group.node.kind() == "switch_block_statement_group" => switch,
        [.., scope] => scope,
        [] => return None,
    };
    matches!(
        scope.node.kind(),
        "block" | "constructor_body" | "switch_block" | "for_statement"
    )
    .then(|| scope.node.end_byte())
}

/// Whether `node` is `X.this`, `X.super.field` or `X.super.method()`.
fn qualifies_this(node: Node) -> bool {
    let mut c = node.walk();
    let found = node
        .children(&mut c)
        .any(|n| matches!(n.kind(), "this" | "super"));
    found
}
