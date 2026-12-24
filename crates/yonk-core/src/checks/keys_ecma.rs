//! A key one side removes from a TypeScript or JavaScript constant object while
//! the other side adds a use of it (bead yonk-99f0u): `K.b` or `K['b']`, in the
//! file that declares `K` or in one that imports it by name.
//!
//! `K` is a top-level `const` without a type annotation whose value is an
//! object literal, also `{..} as const`, `{..} satisfies T` or
//! `Object.freeze({..})`. The key must be in base and on the using side, and
//! neither on the removing side nor in the merge; the removing side must have
//! no use of it left, so the merge is what broke it.
//!
//! The entity merge's validation reads these findings, so a false one can cost
//! a good merge. Everything that is not known to be harmless therefore drops
//! the key without a finding:
//!
//! - a spread, computed, numeric or escaped key in any version of the object,
//!   or `this` inside it;
//! - in a file that has `K`, any use of the name but reading a member,
//!   `typeof K` in a type, and `Object.keys`, `values` or `entries`: an alias,
//!   an argument, a write, a second binding (a shadow), `{ K }`, `'b' in K`;
//! - in any file of the merge, `export { K as Z }`, a destructured `K`, or an
//!   `m.K` that is more than read.
//!
//! Limits: uses through a namespace import (`m.K.b`), a barrel file, a package
//! or path alias, destructuring (`const { b } = K`, which drops the key) or the
//! type `(typeof K)['b']` are not reported, and neither is a use that copes
//! with a missing key (`K?.b`, `K.b ?? x`, `K.b || x`, `K.b?.x`,
//! `typeof K.b === ..`). Files the merge did not change are not seen.

use super::{
    mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Keys of each top-level constant object by its name; `None` if unknown.
type Objects<'a> = HashMap<&'a str, Option<HashSet<&'a str>>>;

/// Keys every object still answers to once its own is gone.
const INHERITED: [&str; 12] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for (home, d) in files.iter().enumerate() {
        if !uses_ts(d.lang) || d.src[BASE] == d.src[MERGED] || !d.src[BASE].contains("const") {
            continue;
        }
        let objects = |v: usize| Some(const_objects(d.trees[v].as_deref()?, d.src[v]));
        let (Some(base), Some(merged)) = (objects(BASE), objects(MERGED)) else {
            continue;
        };
        let gone = lost_keys(&base, &merged);
        if gone.is_empty() {
            continue;
        }
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (x, y) = (side.version(), side.other().version());
            let (Some(removing), Some(using)) = (objects(x), objects(y)) else {
                continue;
            };
            for &(name, key) in &gone {
                if has_key(&removing, name, key) != Some(false)
                    || has_key(&using, name, key) != Some(true)
                    || opaque.iter().any(|t| mentions(t, name) && mentions(t, key))
                {
                    continue;
                }
                let target = Target {
                    files,
                    home,
                    name,
                    key,
                };
                // Uses the removing side has itself: it was broken before.
                let clean = target
                    .uses(x)
                    .is_some_and(|uses| uses.iter().all(|&n| n == 0));
                if !clean {
                    continue;
                }
                let Some(uses) = target.uses(MERGED) else {
                    continue;
                };
                for (f, extra) in files.iter().zip(uses) {
                    if extra > 0 {
                        report(f, side, (name, key), extra, out);
                    }
                }
            }
        }
    }
}

/// The (object, key) pairs of `base` whose object `merged` still has, without
/// the key.
fn lost_keys<'a>(base: &Objects<'a>, merged: &Objects) -> BTreeSet<(&'a str, &'a str)> {
    let mut out = BTreeSet::new();
    for (&name, keys) in base {
        for &key in keys.iter().flatten() {
            if has_key(merged, name, key) == Some(false) && !INHERITED.contains(&key) {
                out.insert((name, key));
            }
        }
    }
    out
}

/// Whether object `name` has `key`; `None` if the object is unknown.
fn has_key(objects: &Objects, name: &str, key: &str) -> Option<bool> {
    Some(objects.get(name)?.as_ref()?.contains(key))
}

fn report(
    f: &FileAnalysis,
    side: MergeSide,
    (name, key): (&str, &str),
    extra: usize,
    out: &mut Vec<Finding>,
) {
    // The parser can make a function-valued key an entity, which
    // `broken_references` then reports.
    let reported = out.iter().any(|o| {
        o.kind == FindingKind::BrokenReference
            && o.path.as_deref() == f.path
            && o.symbol == key
            && o.side == Some(side)
    });
    if reported {
        return;
    }
    out.push(Finding {
        path: f.path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: key.to_string(),
        side: Some(side),
        message: format!(
            "`{name}.{key}` was renamed or deleted by {}, but {} added {extra} use{} of it \
             that the merge kept",
            side.name(),
            side.other().name(),
            if extra == 1 { "" } else { "s" },
        ),
    });
}

/// The objects the top-level `const` declarations of `tree` bind.
fn const_objects<'a>(tree: &Tree, src: &'a str) -> Objects<'a> {
    let mut out = Objects::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for child in root.named_children(&mut c) {
        let declaration = match child.kind() {
            "export_statement" => child.child_by_field_name("declaration"),
            _ => Some(child),
        };
        let Some(declaration) = declaration.filter(|d| {
            d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
        }) else {
            continue;
        };
        let mut c = declaration.walk();
        for declarator in declaration.named_children(&mut c) {
            let Some(name) = declarator
                .child_by_field_name("name")
                .filter(|n| n.kind() == "identifier")
                .and_then(|n| src.get(n.byte_range()))
            else {
                continue;
            };
            // An annotation such as `Record<string, number>` allows any key.
            let keys = match declarator.child_by_field_name("type") {
                Some(_) => None,
                None => declarator
                    .child_by_field_name("value")
                    .and_then(|v| object_keys(v, src)),
            };
            out.entry(name).and_modify(|k| *k = None).or_insert(keys);
        }
    }
    out
}

/// The keys of the object literal `value` is; `None` if it is something else
/// or has a key that can't be read.
fn object_keys<'a>(value: Node, src: &'a str) -> Option<HashSet<&'a str>> {
    let mut node = unwrapped(value);
    loop {
        let inner = match node.kind() {
            "object" => break,
            "satisfies_expression" => node.named_child(0)?,
            "as_expression" => {
                let last = node.child_count().checked_sub(1)?;
                if node.child(u32::try_from(last).ok()?)?.kind() != "const" {
                    return None;
                }
                node.named_child(0)?
            }
            "call_expression" if node_field(node, "function", src) == Some("Object.freeze") => {
                let arguments = node.child_by_field_name("arguments")?;
                if arguments.named_child_count() != 1 {
                    return None;
                }
                arguments.named_child(0)?
            }
            _ => return None,
        };
        node = unwrapped(inner);
    }
    let mut keys = HashSet::new();
    let mut c = node.walk();
    for entry in node.named_children(&mut c) {
        let key = match entry.kind() {
            "comment" => continue,
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            _ => return None,
        };
        let key = match key.kind() {
            "string" => plain_string(key, src)?,
            "property_identifier" | "shorthand_property_identifier" => {
                src.get(key.byte_range()).filter(|k| !k.contains('\\'))?
            }
            _ => return None,
        };
        if key == "__proto__" {
            return None;
        }
        keys.insert(key);
    }
    Some(keys)
}

/// Key `key` of the constant object `name` that `files[home]` declares.
struct Target<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    home: usize,
    name: &'f str,
    key: &'f str,
}

impl Target<'_, '_> {
    /// How often version `v` of each file uses the key; `None` if some file
    /// may do more with the object than read it.
    fn uses(&self, v: usize) -> Option<Vec<usize>> {
        let home = self.files.get(self.home)?;
        let exported = exports(home.trees[MERGED].as_deref()?, home.src[MERGED], self.name);
        let mut out = Vec::with_capacity(self.files.len());
        for (i, f) in self.files.iter().enumerate() {
            if !uses_ts(f.lang) || !f.src[v].contains(self.name) {
                out.push(0);
                continue;
            }
            let (tree, src) = (f.trees[v].as_deref()?, f.src[v]);
            let locals = if i == self.home {
                HashMap::from([(self.name, true)])
            } else {
                imports(tree, src, self.name)
                    .into_iter()
                    .map(|(local, source)| (local, exported && self.is_home(f.path, source)))
                    .collect()
            };
            out.push(self.scan(tree, src, &locals, i == self.home)?);
        }
        Some(out)
    }

    /// Whether `source`, imported in the file at `importer`, is the declaring
    /// file and no other file of the merge.
    fn is_home(&self, importer: Option<&str>, source: &str) -> bool {
        let names = |f: &FileAnalysis| {
            uses_ts(f.lang) && resolves_to(importer, source, f.path) == Some(true)
        };
        self.files.get(self.home).is_some_and(names)
            && self.files.iter().filter(|f| names(f)).count() == 1
    }

    /// Uses of the key in one file, where `locals` names the object, each with
    /// whether its uses count. `None` to give up.
    fn scan(
        &self,
        tree: &Tree,
        src: &str,
        locals: &HashMap<&str, bool>,
        home: bool,
    ) -> Option<usize> {
        let mut uses = 0;
        let mut known = true;
        let mut own: Range<usize> = 0..0;
        walk(tree, |node| {
            if !known {
                return;
            }
            let text = || src.get(node.byte_range());
            match node.kind() {
                "identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern" => {
                    let Some(name) = text() else {
                        return;
                    };
                    let Some(&counts) = locals.get(name) else {
                        // `const { K } = require(..)`: the object, unfollowed.
                        known = node.kind() != "shorthand_property_identifier_pattern"
                            || name != self.name;
                        return;
                    };
                    if node.kind() != "identifier" {
                        known = false;
                    } else if is_binding(node, src) {
                        if home
                            && node
                                .parent()
                                .is_some_and(|p| p.kind() == "variable_declarator")
                        {
                            own = node.parent().map_or(0..0, |p| p.byte_range());
                        }
                    } else if !only_read(node, src) {
                        known = false;
                    } else if counts && self.is_use(node, src) {
                        uses += 1;
                    }
                }
                // `this.b = 1` in one of the object's own functions.
                "this" => known = !own.contains(&node.start_byte()),
                "type_identifier" => {
                    let class = node.parent().is_some_and(|p| {
                        matches!(
                            p.kind(),
                            "class_declaration" | "abstract_class_declaration" | "class"
                        )
                    });
                    known = !(class && text().is_some_and(|t| locals.contains_key(t)));
                }
                "export_specifier" => {
                    known = node.child_by_field_name("alias").is_none()
                        || node_field(node, "name", src) != Some(self.name);
                }
                "pair_pattern" => known = node_field(node, "key", src) != Some(self.name),
                "member_expression" | "subscript_expression" => {
                    known = member(node, src) != Some(self.name) || only_read(node, src);
                }
                _ => {}
            }
        });
        known.then_some(uses)
    }

    /// Whether `object`, an identifier of the object, has the key read off it
    /// in a way that needs the key.
    fn is_use(&self, object: Node, src: &str) -> bool {
        outermost(object, false).1.is_some_and(|access| {
            member(access, src) == Some(self.key)
                && !is_optional(access)
                && !tolerates_undefined(access, src)
        })
    }
}

/// The member a `member_expression` or `subscript_expression` names: `b` in
/// `o.b` and `o['b']`.
fn member<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    match node.kind() {
        "member_expression" => node_field(node, "property", src),
        "subscript_expression" => plain_string(node.child_by_field_name("index")?, src),
        _ => None,
    }
}

/// `node` with the parentheses and `!` around it (with `casts`, also `as T`,
/// `satisfies T` and `<T>`), and the parent of that.
fn outermost(mut node: Node, casts: bool) -> (Node, Option<Node>) {
    loop {
        let parent = node.parent();
        match parent {
            Some(p) if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") => {
                node = p;
            }
            Some(p)
                if casts
                    && matches!(
                        p.kind(),
                        "as_expression" | "satisfies_expression" | "type_assertion"
                    ) =>
            {
                node = p;
            }
            _ => return (node, parent),
        }
    }
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether identifier `node` is where a file binds or exports the object: its
/// top-level `const`, `import { K }`, `export { K }`.
fn is_binding(node: Node, src: &str) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        "import_specifier" => true,
        "export_specifier" => parent.child_by_field_name("alias").is_none(),
        "variable_declarator" if is_field(parent, "name", node) => {
            let Some(declaration) = parent.parent().filter(|d| {
                d.kind() == "lexical_declaration" && node_field(*d, "kind", src) == Some("const")
            }) else {
                return false;
            };
            let around = declaration.parent();
            let around = match around {
                Some(e) if e.kind() == "export_statement" => e.parent(),
                _ => around,
            };
            around.is_some_and(|p| p.kind() == "program")
        }
        _ => false,
    }
}

/// Whether the object `node` is only read there: a member of it that is not
/// written to, `typeof K` in a type, or a listing of its keys or values.
fn only_read(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, false) else {
        return false;
    };
    match parent.kind() {
        "type_query" => true,
        "arguments" => {
            parent.named_child_count() == 1
                && parent
                    .parent()
                    .and_then(|call| node_field(call, "function", src))
                    .is_some_and(|f| {
                        matches!(f, "Object.keys" | "Object.values" | "Object.entries")
                    })
        }
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && !is_written(parent, src)
        }
        _ => false,
    }
}

/// Whether the member access `node` is assigned to or deleted.
fn is_written(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return false;
    };
    match parent.kind() {
        "assignment_expression"
        | "augmented_assignment_expression"
        | "for_in_statement"
        | "assignment_pattern"
        | "object_assignment_pattern" => is_field(parent, "left", node),
        "pair_pattern" => is_field(parent, "value", node),
        "array_pattern" | "object_pattern" | "rest_pattern" | "update_expression" => true,
        "unary_expression" => node_field(parent, "operator", src) == Some("delete"),
        _ => false,
    }
}

/// Whether a member access or call has `?.`. The TypeScript grammar gives a
/// call's no field.
fn is_optional(node: Node) -> bool {
    let mut c = node.walk();
    let found = node
        .children(&mut c)
        .any(|n| matches!(n.kind(), "optional_chain" | "?."));
    found
}

/// Whether the code around the member access `node` copes with `undefined`.
/// A JSX closing tag only repeats the opening one's use.
fn tolerates_undefined(node: Node, src: &str) -> bool {
    let (node, Some(parent)) = outermost(node, true) else {
        return false;
    };
    match parent.kind() {
        "binary_expression" => {
            is_field(parent, "left", node)
                && matches!(node_field(parent, "operator", src), Some("??" | "||"))
        }
        "unary_expression" => node_field(parent, "operator", src) == Some("typeof"),
        "member_expression" | "subscript_expression" => {
            is_field(parent, "object", node) && is_optional(parent)
        }
        "call_expression" => is_field(parent, "function", node) && is_optional(parent),
        "jsx_closing_element" => true,
        _ => false,
    }
}

/// Whether the module exports its own `name` under that name.
fn exports(tree: &Tree, src: &str, name: &str) -> bool {
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root
        .named_children(&mut c)
        .filter(|n| n.kind() == "export_statement" && n.child_by_field_name("source").is_none())
        .any(|statement| {
            let mut c = statement.walk();
            let found = statement.named_children(&mut c).any(|part| {
                let item = match part.kind() {
                    "lexical_declaration" => "variable_declarator",
                    "export_clause" => "export_specifier",
                    _ => return false,
                };
                let mut c = part.walk();
                let found = part.named_children(&mut c).any(|n| {
                    n.kind() == item
                        && n.child_by_field_name("alias").is_none()
                        && node_field(n, "name", src) == Some(name)
                });
                found
            });
            found
        });
    found
}

/// The local names a file's `import { name }` and `import { name as local }`
/// bind, each with the module it comes from.
fn imports<'a>(tree: &Tree, src: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "import_statement" {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src))
            .unwrap_or_default();
        let mut c = statement.walk();
        for clause in statement.named_children(&mut c) {
            let mut c = clause.walk();
            for named in clause.named_children(&mut c) {
                let mut c = named.walk();
                for spec in named.named_children(&mut c) {
                    if spec.kind() == "import_specifier"
                        && node_field(spec, "name", src) == Some(name)
                    {
                        let local = node_field(spec, "alias", src)
                            .or_else(|| node_field(spec, "name", src));
                        out.extend(local.map(|l| (l, source)));
                    }
                }
            }
        }
    }
    out
}

/// Whether the relative import `source` in the file at `importer` names the
/// file at `home`: itself, with or without its extension, or the `index` of a
/// directory. `None` for an unknown path, a package or a path alias.
pub(super) fn resolves_to(
    importer: Option<&str>,
    source: &str,
    home: Option<&str>,
) -> Option<bool> {
    let (importer, home) = (importer?, home?);
    if !(matches!(source, "." | "..") || source.starts_with("./") || source.starts_with("../")) {
        return None;
    }
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?; // Above the repository root.
            }
            _ => parts.push(part),
        }
    }
    let target = parts.join("/");
    let directory = matches!(source.rsplit('/').next(), Some("" | "." | ".."));
    parts.push("index");
    let home = stem(home);
    Some(home == parts.join("/") || (!directory && home == stem(&target)))
}

/// `path` without a JavaScript or TypeScript extension.
fn stem(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")) => stem,
        _ => path,
    }
}
