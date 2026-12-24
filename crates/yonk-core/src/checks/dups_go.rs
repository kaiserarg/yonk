//! A Go map key, struct field or import name that the merged file has twice
//! in one place while base and both sides have it once: each side added it,
//! or one moved it, on different lines. The texts merge clean and the result
//! doesn't compile (bead yonk-1wc7u).
//!
//! Only the merged text says where the duplicate is; literals and structs
//! are never matched between versions. A name that base or a side already
//! repeats anywhere in the file is left alone.

use super::fields::go_struct_members;
use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashMap};
use tree_sitter::{Node, Tree};

/// What is repeated.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    /// A constant key, in one composite literal.
    MapKey,
    /// A named or embedded field, in one struct type.
    Field,
    /// An explicit import alias, in one file.
    Import,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files.iter().filter(|f| f.lang == Language::Go) {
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
        for ((what, name), n) in found {
            let (label, place) = match what {
                What::MapKey => ("map key", "literal"),
                What::Field => ("field", "struct"),
                What::Import => ("import name", "file"),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "the merged file has the {label} `{name}` {n} times in one {place}, which doesn't compile"
                ),
            });
        }
    }
}

/// The names `tree` has more than once in one container (a literal, a
/// struct, the file's imports), with their highest count.
fn repeated<'a>(tree: &Tree, src: &'a str) -> BTreeMap<(What, &'a str), usize> {
    let mut out = BTreeMap::new();
    let mut imports = HashMap::new();
    walk(tree, |node| match node.kind() {
        "literal_value" if !is_list(node) => {
            let mut keys = HashMap::new();
            let mut c = node.walk();
            for key in node
                .named_children(&mut c)
                .filter_map(|e| constant_key(e, src))
            {
                *keys.entry(key).or_insert(0) += 1;
            }
            keep_repeated(What::MapKey, keys, &mut out);
        }
        "field_declaration_list" => {
            let mut fields = HashMap::new();
            for name in go_struct_members(node, src)
                .into_iter()
                .filter_map(|m| m.name)
                .filter(|&n| n != "_")
            {
                *fields.entry(name).or_insert(0) += 1;
            }
            keep_repeated(What::Field, fields, &mut out);
        }
        "import_spec" => {
            // `_` and `.` are nodes of other kinds.
            if let Some(name) = node
                .child_by_field_name("name")
                .filter(|n| n.kind() == "package_identifier")
                .and_then(|n| src.get(n.byte_range()))
            {
                *imports.entry(name).or_insert(0) += 1;
            }
        }
        _ => {}
    });
    keep_repeated(What::Import, imports, &mut out);
    out
}

fn keep_repeated<'a>(
    what: What,
    counts: HashMap<&'a str, usize>,
    out: &mut BTreeMap<(What, &'a str), usize>,
) {
    for (name, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
        let most = out.entry((what, name)).or_insert(n);
        *most = n.max(*most);
    }
}

/// `literal` is the body of a slice or array literal: its keys are indexes.
fn is_list(literal: Node) -> bool {
    literal
        .parent()
        .filter(|p| p.kind() == "composite_literal")
        .and_then(|p| p.child_by_field_name("type"))
        .is_some_and(|t| {
            matches!(
                t.kind(),
                "slice_type" | "array_type" | "implicit_length_array_type"
            )
        })
}

/// The text of the key of `element` when it is a literal. A name may be a
/// struct's field or a variable, so it doesn't count.
fn constant_key<'a>(element: Node, src: &'a str) -> Option<&'a str> {
    if element.kind() != "keyed_element" {
        return None;
    }
    let key = element.child_by_field_name("key")?;
    let mut c = key.walk();
    let value = key.named_children(&mut c).find(|n| n.kind() != "comment")?;
    matches!(
        value.kind(),
        "interpreted_string_literal"
            | "raw_string_literal"
            | "int_literal"
            | "float_literal"
            | "rune_literal"
    )
    .then(|| src.get(value.byte_range()))
    .flatten()
}
