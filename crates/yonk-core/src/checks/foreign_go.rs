//! The uses of a deleted top-level name in a Go file that are proven to be of
//! something else (bead yonk-1lp83.38): the name of a struct field or
//! interface method where it is declared, the key of a struct literal
//! (`T{Slug: 1}`), and a selector of a value (`t.Slug` of a local or
//! parameter `t`, `a.b.Slug`, `f().Slug`).
//!
//! [`super::MemberFilter`] takes these off the counts of a deleted definition,
//! so a wrong one hides a real break. Every form not listed here is therefore
//! a use. If a field or method with the name got lost in the merge as well, a
//! selector may be of that one, and nothing is filtered ([`members_kept`]).
//!
//! Limits, all false alarms that stay: the key of a map, slice or array
//! literal (`map[string]int{Slug: 1}` may read a constant), of an elided
//! literal (`[]T{{Slug: 1}}`), of another package's type (`pkg.T{Slug: 1}`)
//! and of a type the merge doesn't declare; a selector of a package-level
//! variable, which looks like `pkg.Slug`; locals and parameters with the name.
//!
//! One limit the other way: the files of a directory count as one package, so
//! a `T` of `package p` is taken for the `T` of a `package p_test` beside it.

use super::{
    fields::go_struct_members, go_dir, node_field, walk, FileAnalysis, GoUses, BASE, MERGED, OURS,
    THEIRS,
};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

const VERSIONS: [usize; 4] = [BASE, OURS, THEIRS, MERGED];

/// Whether the merged `f` still has every struct field and interface method
/// `name` that an input has, by the type around it. If not, a use of `name`
/// may be of the lost one. False when unsure.
pub(super) fn members_kept(f: &FileAnalysis, name: &str) -> bool {
    let mut counts: [HashMap<&str, usize>; 4] = Default::default();
    for v in VERSIONS {
        if !f.src[v].contains(name) {
            continue;
        }
        if !f.tree_ok(v) {
            return false;
        }
        let Some(tree) = f.tree(v) else {
            return false;
        };
        let src = f.src[v];
        // The type declarations around the node, the innermost last.
        let mut owners: Vec<(usize, &str)> = Vec::new();
        walk(&tree, |node| {
            while owners
                .last()
                .is_some_and(|(end, _)| *end <= node.start_byte())
            {
                owners.pop();
            }
            let declared = match node.kind() {
                "type_spec" | "type_alias" => {
                    let owner = node_field(node, "name", src).unwrap_or("");
                    owners.push((node.end_byte(), owner));
                    return;
                }
                "field_declaration_list" => go_struct_members(node, src)
                    .iter()
                    .filter(|m| m.name == Some(name))
                    .count(),
                "method_elem" => usize::from(node_field(node, "name", src) == Some(name)),
                _ => return,
            };
            if declared > 0 {
                let owner = owners.last().map_or("", |(_, owner)| *owner);
                *counts[v].entry(owner).or_insert(0) += declared;
            }
        });
    }
    let merged = &counts[MERGED];
    [BASE, OURS, THEIRS].into_iter().all(|v| {
        counts[v]
            .iter()
            .all(|(owner, n)| merged.get(owner).is_some_and(|m| m >= n))
    })
}

/// How many uses of `name` in version `v` of `f` are proven not to be of a
/// top-level definition; `None` without a tree.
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
    let mut foreign = 0;
    // Keys `name` in literals of a named type: the literal's offset, the
    // type, and how many.
    let mut keyed: Vec<(usize, &str, usize)> = Vec::new();
    // The tree is freed before `struct_types` opens those of other files.
    let scan = {
        let tree = f.tree(v)?;
        walk(&tree, |node| match node.kind() {
            // Never the type: an embedded `Slug` or `x Slug` is a use.
            "field_declaration" | "method_elem" => {
                let mut c = node.walk();
                foreign += node
                    .children_by_field_name("name", &mut c)
                    .filter(|n| src.get(n.byte_range()) == Some(name))
                    .count();
            }
            "composite_literal" => {
                let Some(mut ty) = node.child_by_field_name("type") else {
                    return;
                };
                if ty.kind() == "generic_type" {
                    let Some(inner) = ty.child_by_field_name("type") else {
                        return;
                    };
                    ty = inner;
                }
                match ty.kind() {
                    "struct_type" => foreign += keys(node, src, name),
                    "type_identifier" => {
                        let count = keys(node, src, name);
                        if let Some(ty) = src.get(ty.byte_range()).filter(|_| count > 0) {
                            keyed.push((node.start_byte(), ty, count));
                        }
                    }
                    _ => {}
                }
            }
            "selector_expression" if node_field(node, "field", src) == Some(name) => {
                let of_value = node.child_by_field_name("operand").is_some_and(|o| {
                    matches!(
                        o.kind(),
                        "selector_expression"
                            | "call_expression"
                            | "index_expression"
                            | "type_assertion_expression"
                            | "parenthesized_expression"
                    )
                });
                foreign += usize::from(of_value);
            }
            _ => {}
        });
        GoUses::new(&tree, src, name)
    };
    // Whether `name` at the offset is one that a function binds. A
    // package-level name has the whole file as its range.
    let local = |name: &str, at: usize| {
        scan.bindings.get(name).is_some_and(|all| {
            all.iter()
                .any(|b| b.range.start > 0 && b.range.contains(&at))
        })
    };
    foreign += scan
        .selected
        .iter()
        .filter(|(at, operand)| local(operand, *at))
        .count();
    if !keyed.is_empty() {
        let types = struct_types(files, f, keyed.iter().map(|(_, ty, _)| *ty));
        foreign += keyed
            .iter()
            .filter(|(at, ty, _)| {
                types
                    .get(ty)
                    .is_some_and(|t| t.only_structs && (t.package_level || local(ty, *at)))
            })
            .map(|(.., count)| count)
            .sum::<usize>();
    }
    Some(foreign)
}

/// How many keys of the composite literal itself, not of one inside it, are
/// just `name`.
fn keys(literal: Node, src: &str, name: &str) -> usize {
    let Some(body) = literal.child_by_field_name("body") else {
        return 0;
    };
    let mut c = body.walk();
    body.named_children(&mut c)
        .filter(|e| e.kind() == "keyed_element")
        .filter_map(|e| e.child_by_field_name("key"))
        .filter(|k| {
            src.get(k.byte_range()) == Some(name)
                && k.named_child(0).is_some_and(|n| n.kind() == "identifier")
        })
        .count()
}

/// What the declarations of one type name are.
struct Declared {
    /// Each is a struct, and none is a type parameter.
    only_structs: bool,
    /// One is at the top level, so visible in the whole package.
    package_level: bool,
}

/// The declarations of the types `names` in all versions of `f` and of the
/// other files of its package: with all of them, the answer is the same for
/// each version of `f`.
fn struct_types<'n>(
    files: &[FileAnalysis],
    f: &FileAnalysis,
    names: impl Iterator<Item = &'n str>,
) -> HashMap<&'n str, Declared> {
    let mut out: HashMap<&str, Declared> = names
        .map(|n| {
            let none = Declared {
                only_structs: true,
                package_level: false,
            };
            (n, none)
        })
        .collect();
    let dir = f.path.map(go_dir);
    let package = files.iter().filter(|g| {
        g.lang == Language::Go
            && (std::ptr::addr_eq(*g, f) || dir.is_some() && g.path.map(go_dir) == dir)
    });
    for g in package {
        for v in VERSIONS {
            let src = g.src[v];
            if !out.keys().any(|n| src.contains(n)) {
                continue;
            }
            let tree = g.tree(v).filter(|_| g.tree_ok(v));
            let Some(tree) = tree else {
                // It may declare any of them as anything.
                return HashMap::new();
            };
            // The receiver of the method last entered, and the end of its type
            // arguments: `func (r *R[T]) f()` binds a type parameter `T`.
            let mut receiver = 0..0;
            let mut arguments_end = 0;
            walk(&tree, |node| {
                let at = node.start_byte();
                let parameter = match node.kind() {
                    "method_declaration" if std::ptr::addr_eq(g, f) => {
                        receiver = node
                            .child_by_field_name("receiver")
                            .map_or(0..0, |r| r.byte_range());
                        return;
                    }
                    "type_arguments" if receiver.contains(&at) => {
                        arguments_end = arguments_end.max(node.end_byte());
                        return;
                    }
                    "type_identifier" if at < arguments_end => {
                        if let Some(t) = src.get(node.byte_range()).and_then(|n| out.get_mut(n)) {
                            t.only_structs = false;
                        }
                        return;
                    }
                    "type_spec" | "type_alias" => false,
                    "type_parameter_declaration" if std::ptr::addr_eq(g, f) => true,
                    _ => return,
                };
                let mut c = node.walk();
                for name in node.children_by_field_name("name", &mut c) {
                    let Some(t) = src.get(name.byte_range()).and_then(|n| out.get_mut(n)) else {
                        continue;
                    };
                    t.only_structs &= !parameter
                        && node
                            .child_by_field_name("type")
                            .is_some_and(|ty| ty.kind() == "struct_type");
                    t.package_level |= !parameter
                        && node
                            .parent()
                            .and_then(|d| d.parent())
                            .is_some_and(|p| p.kind() == "source_file");
                }
            });
        }
    }
    out
}
