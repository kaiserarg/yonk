//! The uses of a deleted top-level name in a Rust file that are proven to be of
//! something else (bead yonk-1lp83.39): a field. That is the `slug` of
//! `T { slug: x }`, as a value or a pattern, of `a.slug`, and of a field's
//! declaration in a struct, a union or an enum's variant.
//!
//! [`super::MemberFilter`] takes these off the counts of a deleted definition,
//! so a wrong one hides a real break. Every other form is therefore a use:
//!
//! - The shorthand `T { slug }` also reads a value named `slug` (in a pattern
//!   it may be one the code after it needs), and in a macro's tokens nothing
//!   tells a field from a value.
//! - `a.slug()` calls a method, and a method of an `impl` inside a function or
//!   an inline `mod` is no entity, so it may be what was deleted. `(a.slug)()`
//!   calls what a field holds.
//!
//! Not every field is an entity either: those of a one-line struct, of an
//! enum's variant and of a struct in an inline `mod` are not. One side may
//! delete such a field along with the definition, and a use of the field is
//! then broken too. So if any input declares more fields with the name than
//! the merge does, in any Rust file, every use counts ([`field_removed`]).
//!
//! Limit: a field declared inside a macro's tokens is not seen there.

use super::{node_field, walk, FileAnalysis, BASE, MERGED, OURS, THEIRS};
use tree_sitter::Tree;

/// How many uses of `name` in version `v` of `f` are proven not to be of a
/// top-level definition; `None` if that can't be known.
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
    let fields = field_uses(&*f.tree(v)?, src, name);
    if fields == 0 || field_removed(files, name) {
        return Some(0);
    }
    Some(fields)
}

/// How often `name` is a field's name in `src`, without method calls.
fn field_uses(tree: &Tree, src: &str, name: &str) -> usize {
    let mut fields = 0usize;
    let mut calls = 0usize;
    walk(tree, |node| {
        let is_name = |field| node_field(node, field, src) == Some(name);
        match node.kind() {
            "field_initializer" | "field_expression" if is_name("field") => fields += 1,
            "field_declaration" if is_name("name") => fields += 1,
            // Without a pattern it is the shorthand, which binds the name.
            "field_pattern" if node.child_by_field_name("pattern").is_some() => {
                fields += usize::from(is_name("name"));
            }
            // `a.slug()` and `a.slug::<T>()`: the field expression in it was
            // or will be counted as a field.
            "call_expression" | "generic_function" => {
                let method = node
                    .child_by_field_name("function")
                    .filter(|c| c.kind() == "field_expression")
                    .and_then(|c| node_field(c, "field", src));
                calls += usize::from(method == Some(name));
            }
            _ => {}
        }
    });
    fields.saturating_sub(calls)
}

/// Whether some input of a Rust file declares more fields called `name` than
/// its merged version, or that can't be known. The answer is for the whole
/// merge: the caller subtracts the count of one version from that of another,
/// so both must follow the same rule.
fn field_removed(files: &[FileAnalysis], name: &str) -> bool {
    files
        .iter()
        .filter(|f| f.lang.name() == "rust")
        .any(|f| lost_field(f, name).unwrap_or(true))
}

/// [`field_removed`] for one file; `None` without a tree.
fn lost_field(f: &FileAnalysis, name: &str) -> Option<bool> {
    let mut merged = None;
    for v in [BASE, OURS, THEIRS] {
        if f.src[v] == f.src[MERGED] {
            continue;
        }
        let before = declared_fields(f, v, name)?;
        if before == 0 {
            continue;
        }
        let after = match merged {
            Some(n) => n,
            None => *merged.insert(declared_fields(f, MERGED, name)?),
        };
        if before > after {
            return Some(true);
        }
    }
    Some(false)
}

/// How many fields called `name` version `v` of `f` declares; `None` without a
/// tree.
fn declared_fields(f: &FileAnalysis, v: usize, name: &str) -> Option<usize> {
    let src = f.src[v];
    if !src.contains(name) {
        return Some(0);
    }
    let mut declared = 0;
    walk(&*f.tree(v)?, |node| {
        if node.kind() == "field_declaration" && node_field(node, "name", src) == Some(name) {
            declared += 1;
        }
    });
    Some(declared)
}
