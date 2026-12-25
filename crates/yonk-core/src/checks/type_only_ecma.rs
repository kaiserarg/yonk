//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes the
//! import of a TypeScript name type-only (`import type { K }`, or
//! `import { type K }`), and the other side adds a use of `K` as a value, such
//! as `new K()`. The name is still imported, so it does not count as removed,
//! but the import is erased and the use no longer compiles (bead yonk-67xo8).
//!
//! Names are compared without resolving scopes. So a use this module does not
//! know, such as a parameter or a local that may shadow the import, makes the
//! name unknown, and an unknown name gives no finding.
//!
//! Known limits: unary expressions other than `typeof K` (such as `!K`), a
//! computed key `[K.x]` of a class member or a destructuring pattern, and a use
//! in an enum's body are not reported.

use super::{mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::{Node, Tree};

/// The longest use a message quotes.
const MAX_SNIPPET_BYTES: usize = 60;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], out: &mut Vec<Finding>) {
    for f in files {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            if may_apply(f, side) {
                // `None`: something could not be read, so there is nothing to say.
                let _ = check(f, side, out);
            }
        }
    }
}

/// Whether `side` may have made an import of `f` type-only, and the other side
/// changed the file too. Reads no syntax tree.
fn may_apply(f: &FileAnalysis, side: MergeSide) -> bool {
    let (x, y) = (side.version(), side.other().version());
    let src = &f.src;
    if !matches!(f.lang, Language::TypeScript | Language::Tsx)
        || src[x] == src[BASE]
        || src[y] == src[BASE]
        || src[MERGED] == src[x]
        || src[MERGED] == src[y]
    {
        return false;
    }
    let declarations = [".d.ts", ".d.mts", ".d.cts"];
    if f.path
        .is_some_and(|p| declarations.iter().any(|d| p.ends_with(d)))
    {
        return false;
    }
    // An import that became type-only is gone from the base's, and new in `x`.
    let (base, now) = (import_statements(f, BASE), import_statements(f, x));
    base.iter().any(|text| !now.contains(text))
        && now
            .iter()
            .any(|text| !base.contains(text) && mentions(text, "type"))
        && (BASE..=MERGED).all(|v| f.tree_ok(v))
        && !["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
            .iter()
            .any(|off| src[MERGED].contains(off))
}

/// Version `v`'s import statements. An import entity holds a whole block of
/// adjacent ones, so it is split at each line that starts with `import`.
fn import_statements<'a>(f: &FileAnalysis<'a>, v: usize) -> Vec<&'a str> {
    let mut out = Vec::new();
    for block in f.import_texts(v) {
        let mut rest = block;
        while let Some((i, _)) = rest.match_indices("\nimport").next() {
            let (statement, next) = rest.split_at(i + 1);
            out.push(statement.trim());
            rest = next;
        }
        out.push(rest.trim());
    }
    out
}

/// Report the value uses the other side added of the names whose import
/// `side` made type-only.
fn check(f: &FileAnalysis, side: MergeSide, out: &mut Vec<Finding>) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    // The names each version must import once, as a type or not. The changed
    // side first: most often it has none, and no other tree is needed.
    let tree_x = f.tree(x)?;
    let mut names: Vec<&str> = imports(&tree_x, f.src[x])?
        .into_iter()
        .filter_map(|(name, bound)| (bound == [true]).then_some(name))
        .collect();
    let mut keep = |v: usize, tree: &Tree, type_only: bool| {
        let bound = imports(tree, f.src[v])?;
        names.retain(|name| bound.get(name).is_some_and(|b| *b == [type_only]));
        (!names.is_empty()).then_some(())
    };
    let tree_base = f.tree(BASE)?;
    keep(BASE, &tree_base, false)?;
    let tree_y = f.tree(y)?;
    keep(y, &tree_y, false)?;
    let tree_merged = f.tree(MERGED)?;
    keep(MERGED, &tree_merged, true)?;
    names.sort_unstable();

    for name in names {
        let Some(merged) = uses(&tree_merged, f.src[MERGED], name).filter(|u| !u.is_empty()) else {
            continue;
        };
        // A use the side itself still has was broken before the merge.
        if uses(&tree_x, f.src[x], name).map_or(true, |u| !u.is_empty()) {
            continue;
        }
        let (Some(before), Some(after)) = (
            uses(&tree_base, f.src[BASE], name),
            uses(&tree_y, f.src[y], name),
        ) else {
            continue;
        };
        let count = |uses: &[&str], use_: &str| uses.iter().filter(|u| **u == use_).count();
        let Some(added) = merged.iter().find(|u| count(&after, u) > count(&before, u)) else {
            continue;
        };
        let reported = out.iter().any(|o| {
            o.kind == FindingKind::BrokenReference
                && o.path.as_deref() == f.path
                && o.symbol == name
        });
        if reported {
            continue;
        }
        let what = if added.contains('\n') || added.len() > MAX_SNIPPET_BYTES {
            format!("a value use of `{name}`")
        } else {
            format!("`{added}`")
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} made the import of `{name}` type-only, but {} added {what}",
                side.name(),
                side.other().name()
            ),
        });
    }
    Some(())
}

/// The names the top-level imports bind, each with whether it is type-only,
/// once per binding. `None` when an import can't be read, or is Flow's
/// `import typeof`.
fn imports<'s>(tree: &Tree, src: &'s str) -> Option<HashMap<&'s str, Vec<bool>>> {
    let mut out: HashMap<&str, Vec<bool>> = HashMap::new();
    let mut bind = |node: Node, type_only: bool| {
        let name = src.get(node.byte_range())?;
        out.entry(name).or_default().push(type_only);
        Some(())
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        if statement.kind() != "import_statement" {
            continue;
        }
        if has(statement, "typeof") {
            return None;
        }
        // The keyword, not the text: `import type from` binds a value.
        let type_only = has(statement, "type");
        if let Some(clause) = child(statement, "import_require_clause") {
            bind(child(clause, "identifier")?, type_only)?;
        }
        let Some(clause) = child(statement, "import_clause") else {
            continue;
        };
        let mut parts = clause.walk();
        for part in clause.named_children(&mut parts) {
            match part.kind() {
                "identifier" => bind(part, type_only)?,
                "namespace_import" => bind(child(part, "identifier")?, type_only)?,
                "named_imports" => {
                    let mut specs = part.walk();
                    for spec in part.named_children(&mut specs) {
                        if spec.kind() != "import_specifier" {
                            continue; // A comment.
                        }
                        if has(spec, "typeof") {
                            return None;
                        }
                        let local = spec
                            .child_by_field_name("alias")
                            .or_else(|| spec.child_by_field_name("name"))?;
                        bind(local, type_only || has(spec, "type"))?;
                    }
                }
                _ => {}
            }
        }
    }
    Some(out)
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

fn has(node: Node, kind: &str) -> bool {
    child(node, kind).is_some()
}

/// Whether a `computed_property_name` is a key of an object literal, and not
/// of a type, an interface, a class or a destructuring pattern.
fn is_object_key(key: Node) -> bool {
    key.parent().is_some_and(|member| {
        matches!(member.kind(), "pair" | "method_definition")
            && member.parent().is_some_and(|o| o.kind() == "object")
    })
}

/// What an identifier spelled like the import is.
enum Use<'t> {
    /// Fine with a type-only import.
    Harmless,
    /// Needs the value. Holds the code to quote.
    Value(Node<'t>),
    /// Anything else, such as a declaration that may shadow the import.
    Unknown,
}

/// The code of each use of `name` as a value, in order. `None` when any
/// identifier of that name can't be judged.
fn uses<'s>(tree: &Tree, src: &'s str, name: &str) -> Option<Vec<&'s str>> {
    let mut out = Some(Vec::new());
    walk(tree, |node| {
        let identifier = matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        );
        if !identifier || out.is_none() || src.get(node.byte_range()) != Some(name) {
            return;
        }
        match classify(node, name) {
            Use::Harmless => {}
            Use::Value(code) => match (src.get(code.byte_range()), &mut out) {
                (Some(text), Some(uses)) => uses.push(text),
                _ => out = None,
            },
            Use::Unknown => out = None,
        }
    });
    out
}

fn classify<'t>(node: Node<'t>, name: &str) -> Use<'t> {
    let Some(parent) = node.parent() else {
        return Use::Unknown;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    if node.kind() == "type_identifier" {
        let declares = matches!(
            parent.kind(),
            "class"
                | "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration"
                | "type_alias_declaration"
        ) && is("name");
        return if declares {
            Use::Unknown
        } else {
            Use::Harmless
        };
    }
    let value = match parent.kind() {
        "import_specifier"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "export_specifier"
        | "export_statement"
        | "nested_type_identifier"
        | "type_query"
        | "type_predicate"
        | "asserts"
        | "jsx_closing_element" => return Use::Harmless,
        // `typeof K` in a type is a `type_query`, so this one is a value use.
        "unary_expression" if !has(parent, "typeof") => return Use::Harmless,
        "new_expression" => is("constructor"),
        "call_expression" => is("function"),
        "member_expression" => is("object"),
        "subscript_expression" => is("object") || is("index"),
        "binary_expression" => is("left") || is("right"),
        "extends_clause"
        | "variable_declarator"
        | "public_field_definition"
        | "required_parameter"
        | "pair" => is("value"),
        "assignment_expression" => is("right"),
        "arrow_function" => is("body"),
        "ternary_expression"
        | "unary_expression"
        | "arguments"
        | "array"
        | "return_statement"
        | "spread_element"
        | "template_substitution"
        | "jsx_expression"
        | "parenthesized_expression"
        | "non_null_expression"
        | "as_expression"
        | "satisfies_expression"
        | "await_expression"
        | "decorator" => true,
        "computed_property_name" => is_object_key(parent),
        "object" => node.kind() == "shorthand_property_identifier",
        // A lowercase tag is an HTML element, not the import.
        "jsx_opening_element" | "jsx_self_closing_element" => {
            is("name") && name.starts_with(char::is_uppercase)
        }
        _ => false,
    };
    if !value {
        return Use::Unknown;
    }
    let mut above = Some(parent);
    while let Some(node) = above {
        // A bare name in an enum may be a member of that enum, or of another
        // declaration it merges with, and not the import.
        if node.kind() == "enum_body" {
            return Use::Unknown;
        }
        // An object literal's key is a value use, unless something further up
        // says otherwise.
        if node.kind() == "computed_property_name" && !is_object_key(node) {
            return Use::Harmless;
        }
        if matches!(
            node.kind(),
            // `typeof K.x` in a type has a `member_expression` in it.
            "type_query" | "ambient_declaration" | "object_type" | "interface_body"
        ) {
            return Use::Harmless;
        }
        above = node.parent();
    }
    // `f(K)` says more than `(K)`.
    match parent.parent() {
        Some(call) if parent.kind() == "arguments" => Use::Value(call),
        _ => Use::Value(parent),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped([base, ours, theirs, merged]: [&str; 4]) -> (usize, usize) {
        let versions = FileVersions {
            path: "b.ts",
            base,
            ours,
            theirs,
            merged,
        };
        let files = [analyze_file(&versions, false).expect("parses")];
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_unless_an_import_became_type_only() {
        let value = "import { K } from './k';\n";
        let typed = "import type { K } from './k';\n";
        let beside = "import { K } from './k';\nimport type { Z } from './z';\n";
        let (old, new) = ("export const a = 1;\n", "export const a = 2;\n");
        let used = "export const k = new K();\n";
        let text = |parts: &[&str]| parts.concat();
        let base = text(&[value, old]);
        let using = text(&[value, old, used]);

        let real = [
            &base,
            &text(&[typed, old]),
            &using,
            &text(&[typed, old, used]),
        ];
        let (found, bytes) = run_dropped(real.map(|s| s.as_str()));
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        let both = text(&[typed, old, used]);
        let key = "f({ [K.x]: 1 });\n";
        for (name, versions) in [
            (
                "a body edit only",
                [
                    &base,
                    &text(&[value, new]),
                    &using,
                    &text(&[value, new, used]),
                ],
            ),
            (
                "an unrelated type import",
                [
                    &base,
                    &text(&[beside, old]),
                    &using,
                    &text(&[beside, old, used]),
                ],
            ),
            (
                "a computed key beside a body edit",
                [
                    &base,
                    &text(&[value, new]),
                    &text(&[value, old, key]),
                    &text(&[value, new, key]),
                ],
            ),
            ("one side changed both", [&base, &both, &base, &both]),
        ] {
            let versions = versions.map(|s| s.as_str());
            assert_eq!(run_dropped(versions), (0, 0), "{name}");
        }
    }
}
