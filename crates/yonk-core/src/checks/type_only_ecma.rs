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
//!
//! # A declaration that became a type
//!
//! The same error follows when the import stays as it is and the declaration
//! stops being a value: one side turns `enum E` into `type E = ..`, or
//! `class K` into `interface K`, and the other side adds `E.A` or `new K()` in
//! a file that imports the name (bead yonk-1lp83.303). It is reported when
//!
//! - the declaring file exports the name as an enum or a class in the base and
//!   on the other side, and only as a type or an interface on the first side
//!   and in the merge, with nothing else in the file spelled like it that could
//!   be a value (`const E = {..}` beside `type E`);
//! - the using file imports it once, by name, through a relative path that can
//!   only mean the declaring file, and its uses pass the rules above.
//!
//! Still missed: default and namespace imports, `export { E as F }`, barrels,
//! path aliases, directory index files, JavaScript users, a `const` or a
//! function that became a type, a class replaced by a re-export of a type,
//! `declare` enums and classes, and uses inside the declaring file. Files
//! outside the merge are not seen: with an unchanged `a.ts` beside a changed
//! `a.tsx`, `./a` is taken to be the changed one.

use super::keys_ecma::resolves_to;
use super::{
    is_definition, mentions, plain_string, strip_dup_suffix, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use crate::entity_diff::line_of;
use crate::Language;
use std::collections::{BTreeSet, HashMap};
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
    for home in files {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            declarations_became_types(files, home, side, out);
        }
    }
}

fn is_typescript(f: &FileAnalysis) -> bool {
    matches!(f.lang, Language::TypeScript | Language::Tsx)
}

fn is_declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|d| path.ends_with(d))
}

/// Whether a comment in `src` may turn type errors off.
fn silenced(src: &str) -> bool {
    ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"]
        .iter()
        .any(|off| src.contains(off))
}

/// Whether `side` may have made an import of `f` type-only, and the other side
/// changed the file too. Reads no syntax tree.
fn may_apply(f: &FileAnalysis, side: MergeSide) -> bool {
    let (x, y) = (side.version(), side.other().version());
    let src = &f.src;
    if !is_typescript(f)
        || src[x] == src[BASE]
        || src[y] == src[BASE]
        || src[MERGED] == src[x]
        || src[MERGED] == src[y]
    {
        return false;
    }
    if f.path.is_some_and(is_declaration_file) {
        return false;
    }
    // An import that became type-only is gone from the base's, and new in `x`.
    let (base, now) = (import_statements(f, BASE), import_statements(f, x));
    base.iter().any(|text| !now.contains(text))
        && now
            .iter()
            .any(|text| !base.contains(text) && mentions(text, "type"))
        && (BASE..=MERGED).all(|v| f.tree_ok(v))
        && !silenced(src[MERGED])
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
        let Some(added) = first_added(&merged, &before, &after) else {
            continue;
        };
        if is_reported(out, f, name) {
            continue;
        }
        let what = quote(added.code, name);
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

/// The first use of the merge that a side has more often than the base.
fn first_added<'u, 's>(
    merged: &'u [ValueUse<'s>],
    before: &[ValueUse],
    after: &[ValueUse],
) -> Option<&'u ValueUse<'s>> {
    let count = |uses: &[ValueUse], code: &str| uses.iter().filter(|u| u.code == code).count();
    merged
        .iter()
        .find(|u| count(after, u.code) > count(before, u.code))
}

/// Whether a broken use of `name` in `f` is reported already.
fn is_reported(out: &[Finding], f: &FileAnalysis, name: &str) -> bool {
    out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference && o.path.as_deref() == f.path && o.symbol == name
    })
}

/// `code` in quotes, or words for it when it is long.
fn quote(code: &str, name: &str) -> String {
    if code.contains('\n') || code.len() > MAX_SNIPPET_BYTES {
        format!("a value use of `{name}`")
    } else {
        format!("`{code}`")
    }
}

/// Report the value uses the other side added of the enums and classes of
/// `home` that `side` turned into types.
fn declarations_became_types<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    side: MergeSide,
    out: &mut Vec<Finding>,
) {
    for name in retyped_names(home, side) {
        let users: Vec<_> = files
            .iter()
            .filter(|f| !std::ptr::eq(*f, home) && may_use(f, side.other(), name))
            .collect();
        if users.is_empty() || !became_type(home, side, name) {
            continue;
        }
        for f in users {
            // `None`: unclear, so there is nothing to say.
            let _ = check_user(files, home, f, side, name, out);
        }
    }
}

/// The names of `home` that `side` may have turned from an enum or a class
/// into a type. Reads no syntax tree.
fn retyped_names<'a>(home: &'a FileAnalysis, side: MergeSide) -> BTreeSet<&'a str> {
    let x = side.version();
    if !is_typescript(home)
        || home.path.map_or(true, is_declaration_file)
        || home.src[x] == home.src[BASE]
        || !(BASE..=MERGED).all(|v| home.tree_ok(v))
    {
        return BTreeSet::new();
    }
    // The top-level definitions of version `v` that mention one of `words`.
    let defined = |v: usize, words: [&str; 2]| -> BTreeSet<&'a str> {
        home.entities[v]
            .iter()
            .filter(|e| is_definition(e) && !e.name.contains(['.', '/']))
            .filter(|e| {
                let text = home.src[v].get(e.span.clone());
                text.is_some_and(|t| words.iter().any(|w| mentions(t, w)))
            })
            .map(|e| strip_dup_suffix(&e.name))
            .collect()
    };
    let types = defined(x, ["type", "interface"]);
    if types.is_empty() {
        return types;
    }
    let values = defined(BASE, ["enum", "class"]);
    types.intersection(&values).copied().collect()
}

/// Whether `adder` may have added a use of the import `name` to `f`. Reads no
/// syntax tree.
fn may_use(f: &FileAnalysis, adder: MergeSide, name: &str) -> bool {
    let y = adder.version();
    is_typescript(f)
        && f.path.is_some_and(|p| !is_declaration_file(p))
        && f.src[y] != f.src[BASE]
        && mentions(f.src[y], name)
        && mentions(f.src[MERGED], name)
        && (BASE..=MERGED).all(|v| f.tree_ok(v))
        && !silenced(f.src[MERGED])
}

/// Whether `home` exports `name` as a value in the base and on the other side,
/// and as nothing but a type on `side` and in the merge.
fn became_type(home: &FileAnalysis, side: MergeSide, name: &str) -> bool {
    // `side` first: most often it settles the matter. One tree at a time.
    [
        (side.version(), Declared::Type),
        (MERGED, Declared::Type),
        (BASE, Declared::Value),
        (side.other().version(), Declared::Value),
    ]
    .into_iter()
    .all(|(v, want)| {
        home.tree(v)
            .is_some_and(|tree| declared(&tree, home.src[v], name) == want)
    })
}

/// What a module exports under a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declared {
    /// An enum or a class.
    Value,
    /// Types and interfaces only.
    Type,
    /// Nothing, something else, or something that may be a value too.
    Unknown,
}

fn declared(tree: &Tree, src: &str, name: &str) -> Declared {
    let named = |node: Node, field: &str| {
        let found = node.child_by_field_name(field);
        found.is_some_and(|n| src.get(n.byte_range()) == Some(name))
    };
    let root = tree.root_node();
    let (mut exports_value, mut exports_type, mut stars) = (false, false, false);
    let (mut values, mut types, mut others) = (0, 0, 0);
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let exports = statement.kind() == "export_statement";
        let declaration = if exports {
            statement.child_by_field_name("declaration")
        } else {
            Some(statement)
        };
        if let Some(node) = declaration.filter(|d| named(*d, "name")) {
            match node.kind() {
                "enum_declaration" | "class_declaration" | "abstract_class_declaration" => {
                    values += 1;
                }
                "interface_declaration" | "type_alias_declaration" => types += 1,
                _ => others += 1,
            }
            if exports && !has(statement, "default") {
                exports_value = true;
                exports_type = true;
            }
        }
        if !exports {
            continue;
        }
        stars |= has(statement, "*");
        let Some(clause) = child(statement, "export_clause") else {
            continue;
        };
        if statement.child_by_field_name("source").is_some() {
            continue;
        }
        let mut specs = clause.walk();
        for spec in clause.named_children(&mut specs) {
            if spec.kind() == "export_specifier"
                && named(spec, "name")
                && spec.child_by_field_name("alias").is_none()
            {
                exports_type = true;
                exports_value |= !has(statement, "type") && !has(spec, "type");
            }
        }
    }
    if values > 0 && exports_value {
        return Declared::Value;
    }
    if values > 0 || others > 0 || types == 0 || !exports_type || stars {
        return Declared::Unknown;
    }
    // Any other identifier of that name may declare a value or export one.
    let mut clear = true;
    walk(tree, |node| {
        let suspect = match node.kind() {
            "identifier" => !is_plain_export(node),
            "shorthand_property_identifier_pattern" => true,
            "type_identifier" => node.parent().is_some_and(|p| {
                matches!(
                    p.kind(),
                    "class" | "class_declaration" | "abstract_class_declaration"
                ) && p.child_by_field_name("name") == Some(node)
            }),
            _ => false,
        };
        if suspect && src.get(node.byte_range()) == Some(name) {
            clear = false;
        }
    });
    if clear {
        Declared::Type
    } else {
        Declared::Unknown
    }
}

/// Whether `node` is the `E` of `export { E }`, not of `export { E as F }` or
/// `export { E } from './e'`.
fn is_plain_export(node: Node) -> bool {
    let Some(spec) = node.parent().filter(|p| p.kind() == "export_specifier") else {
        return false;
    };
    let statement = spec.parent().and_then(|clause| clause.parent());
    spec.child_by_field_name("alias").is_none()
        && statement.is_some_and(|s| s.child_by_field_name("source").is_none())
}

/// Report the first value use the other side added to `f` of `name`, which
/// `side` turned into a type in `home`.
fn check_user<'a>(
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    f: &FileAnalysis,
    side: MergeSide,
    name: &str,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let (x, y) = (side.version(), side.other().version());
    // Version `v`'s local name for the import, and its uses.
    let read = |v: usize| {
        let tree = f.tree(v)?;
        let local = imported_as(&tree, f.src[v], files, home, f.path, name)?;
        Some((local, uses(&tree, f.src[v], local)?))
    };
    let (local, merged) = read(MERGED)?;
    if merged.is_empty() {
        return None;
    }
    let (other_local, after) = read(y)?;
    if other_local != local {
        return None;
    }
    let uses_in = |v: usize| uses(&*f.tree(v)?, f.src[v], local);
    // A use the side itself has was broken before the merge.
    if !uses_in(x)?.is_empty() {
        return None;
    }
    let added = first_added(&merged, &uses_in(BASE)?, &after)?;
    if is_reported(out, f, local) {
        return None;
    }
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: local.to_string(),
        side: Some(side),
        message: format!(
            "{} turned `{name}` of `{}` into a type, but {} added {} (line {} of `{}`)",
            side.name(),
            home.path?,
            side.other().name(),
            quote(added.code, local),
            line_of(f.src[MERGED], added.at),
            f.path?,
        ),
    });
    Some(())
}

/// The local name of the one import of `name` from `home` in the file at
/// `path`. `None` when there is none or more than one, when it is type-only or
/// bound twice, or when it may lead to another file.
fn imported_as<'s, 'a>(
    tree: &Tree,
    src: &'s str,
    files: &[FileAnalysis<'a>],
    home: &FileAnalysis<'a>,
    path: Option<&str>,
    name: &str,
) -> Option<&'s str> {
    let leads_to = |source: &str, f: &FileAnalysis| resolves_to(path, source, f.path) == Some(true);
    let mut found = named_imports(tree, src, name)?
        .into_iter()
        .filter(|(_, source)| leads_to(source, home));
    let (local, source) = found.next()?;
    let unclear = found.next().is_some()
        || !names_file(source, home.path?)
        || files
            .iter()
            .any(|f| !std::ptr::eq(f, home) && uses_ts(f.lang) && leads_to(source, f));
    let is_value = imports(tree, src)?
        .get(local)
        .is_some_and(|b| *b == [false]);
    (!unclear && is_value).then_some(local)
}

/// Whether the last part of the import path `source`, which leads to the file
/// at `home`, names that file and not a directory with an index file in it.
fn names_file(source: &str, home: &str) -> bool {
    let (directory, file) = home.rsplit_once('/').unwrap_or(("", home));
    let Some((stem, extension)) = file.rsplit_once('.') else {
        return false;
    };
    // `./index` may be `index/index.ts`.
    if stem == "index" && directory.rsplit('/').next() == Some("index") {
        return false;
    }
    let last = source.rsplit('/').next().unwrap_or(source);
    let Some(written) = last.strip_prefix(stem) else {
        return false;
    };
    match extension {
        "ts" => matches!(written, "" | ".js" | ".ts"),
        "tsx" => matches!(written, "" | ".js" | ".jsx" | ".tsx"),
        _ => false,
    }
}

/// The local name and the source of each import of `name` by name. `None` when
/// one can't be read.
fn named_imports<'s>(tree: &Tree, src: &'s str, name: &str) -> Option<Vec<(&'s str, &'s str)>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let named = child(statement, "import_clause").and_then(|c| child(c, "named_imports"));
        let Some(named) = named else {
            continue;
        };
        let mut specs = named.walk();
        for spec in named.named_children(&mut specs) {
            if spec.kind() != "import_specifier" {
                continue; // A comment.
            }
            let imported = spec.child_by_field_name("name")?;
            if src.get(imported.byte_range()) != Some(name) {
                continue;
            }
            let local = spec.child_by_field_name("alias").unwrap_or(imported);
            let source = plain_string(statement.child_by_field_name("source")?, src)?;
            out.push((src.get(local.byte_range())?, source));
        }
    }
    Some(out)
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

/// A use of a name as a value.
struct ValueUse<'s> {
    /// The code to quote.
    code: &'s str,
    /// The byte offset of the name.
    at: usize,
}

/// Each use of `name` as a value, in order. `None` when any identifier of that
/// name can't be judged.
fn uses<'s>(tree: &Tree, src: &'s str, name: &str) -> Option<Vec<ValueUse<'s>>> {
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
                (Some(code), Some(uses)) => uses.push(ValueUse {
                    code,
                    at: node.start_byte(),
                }),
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

    /// Like [`run_dropped`], for an `a.ts` and the `u.ts` that imports it.
    fn run_two_dropped(a: [&str; 4], u: [&str; 4]) -> (usize, usize) {
        let versions =
            [("a.ts", a), ("u.ts", u)].map(|(path, [base, ours, theirs, merged])| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            });
        let files = versions.map(|v| analyze_file(&v, false).expect("parses"));
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_unless_a_declaration_became_a_type() {
        let enum_ = "export enum E { A = 'a' }\nexport const n = 1;\n";
        let typed = "export type E = 'a';\nexport const n = 1;\n";
        let body = "export enum E { A = 'a', B = 'b' }\nexport const n = 1;\n";
        let old = "export const u = 0;\n";
        let using = "import { E } from './a';\nexport const u = E.A;\n";
        let user = [old, old, using, using];

        let (found, bytes) = run_two_dropped([enum_, typed, enum_, typed], user);
        assert_eq!(found, 1);
        // One tree at a time.
        assert_eq!(bytes, enum_.len().max(using.len()));

        for (name, a, u) in [
            ("a body edit only", [enum_, body, enum_, body], user),
            ("no use", [enum_, typed, enum_, typed], [old; 4]),
        ] {
            assert_eq!(run_two_dropped(a, u), (0, 0), "{name}");
        }
    }
}
