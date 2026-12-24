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
//!
//! The same for a member of a TypeScript `interface T {..}` or `type T = {..}`
//! that the other side adds an indexed access type of, `T['b']` or
//! `T['a']['b']` (bead yonk-z9wn5.15). `T` is declared in the file, or imported
//! by name: from a relative path, or (with two keys or more) from a package or
//! path alias that leads to the declaring file: a package's folder is in a
//! workspace folder (`packages/`) above both files, and an alias starts at a
//! folder above both. A barrel file may rename `T`, so there the imported name
//! is `T` itself or joins the declaring file's name to it (`components` of
//! `platform.d.ts` is `platformComponents`).
//! The member must be known to be there in base and on the using side, and
//! known to be gone on the removing side and in the merge: `extends`, an index
//! signature, a computed key, an intersection or a second declaration makes it
//! unknown. It is not reported if a file of the merge still declares it, or
//! can't be read and mentions it, or if the removing side has the same lookup.
//!
//! Limits: package names and aliases are read from paths, not from
//! `package.json` or `tsconfig.json`. Not reported are a union of keys
//! (`T['a' | 'b']`), a generic root (`T<X>['b']`), a qualified one
//! (`ns.T['b']`), default and namespace imports, a relative import of a barrel
//! file, and a barrel that renames `T` in any other way.

use super::{
    mentions, node_field, plain_string, unwrapped, uses_ts, walk, FileAnalysis, Finding,
    FindingKind, MergeSide, BASE, MERGED,
};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
    const_keys(files, opaque, out);
    type_members(files, opaque, out);
}

/// Uses of a key that a constant object lost.
fn const_keys(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    for (home, d) in files.iter().enumerate() {
        if !uses_ts(d.lang) || d.src[BASE] == d.src[MERGED] || !d.src[BASE].contains("const") {
            continue;
        }
        let objects = |v: usize| Some(const_objects(&*d.tree(v)?, d.src[v]));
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
                        report(f, side, (&format!("{name}.{key}"), key), extra, out);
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

/// Report `extra` uses in `f` of `key`, which the message calls `shown`.
fn report(
    f: &FileAnalysis,
    side: MergeSide,
    (shown, key): (&str, &str),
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
            "`{shown}` was renamed or deleted by {}, but {} added {extra} use{} of it \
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
        let exported = exports(&*home.tree(MERGED)?, home.src[MERGED], self.name);
        let mut out = Vec::with_capacity(self.files.len());
        for (i, f) in self.files.iter().enumerate() {
            if !uses_ts(f.lang) || !f.src[v].contains(self.name) {
                out.push(0);
                continue;
            }
            let (tree, src) = (&*f.tree(v)?, f.src[v]);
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
fn resolves_to(importer: Option<&str>, source: &str, home: Option<&str>) -> Option<bool> {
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

/// The most keys a lookup may have; a longer one is not read.
const MAX_KEYS: usize = 8;

/// An indexed access type: `T['a']['b']` has root `T` and keys `a`, `b`.
struct Lookup<'a> {
    root: &'a str,
    keys: Vec<&'a str>,
    /// It is no error without the member: a `@ts-` comment turns that off, or
    /// a condition asks for the member first.
    ignored: bool,
}

/// A member that the interface or type alias `name` of `files[home]` lost.
struct Lost<'a> {
    home: usize,
    name: &'a str,
    keys: Vec<&'a str>,
    exported: bool,
}

/// The lookups `root[keys]` of a lost member in the merge's `files[file]`.
struct Use<'a> {
    file: usize,
    root: &'a str,
    keys: &'a [&'a str],
    extra: usize,
    /// What the type is called: in this file, in its import, at its home.
    names: Vec<&'a str>,
}

/// What a type name refers to in a file.
#[derive(Clone, Copy)]
enum Binding<'a> {
    /// A top-level interface or type alias of the file.
    Here,
    /// `import { imported as name } from 'source'`.
    Import { imported: &'a str, source: &'a str },
}

/// An interface or type alias declaration.
struct Decl<'t, 'a> {
    name: &'a str,
    node: Node<'t>,
    top: bool,
    exported: bool,
}

/// Whether `lang` has type declarations.
fn has_types(lang: Language) -> bool {
    matches!(lang, Language::TypeScript | Language::Tsx)
}

/// Lookups of a member that an interface or a type alias lost.
fn type_members(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    // Each file's lookups in the merge, if some side doesn't have that text.
    let mut merged: Vec<(usize, Vec<Lookup>)> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let text = f.src[MERGED];
        if [MergeSide::Ours, MergeSide::Theirs]
            .iter()
            .any(|s| f.src[s.version()] != text)
        {
            let mut found = file_lookups(f, MERGED).unwrap_or_default();
            found.retain(|l| !l.ignored && l.keys.last().is_some_and(|k| !INHERITED.contains(k)));
            if !found.is_empty() {
                merged.push((i, found));
            }
        }
    }
    if merged.is_empty() {
        return;
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let wanted: BTreeSet<&[&str]> = merged
            .iter()
            .filter(|(i, _)| files.get(*i).is_some_and(|f| f.src[MERGED] != f.src[x]))
            .flat_map(|(_, found)| found.iter().map(|l| l.keys.as_slice()))
            .collect();
        let mut lost: Vec<Lost> = Vec::new();
        for home in 0..files.len() {
            lost.extend(lost_members(files, home, side, &wanted).unwrap_or_default());
        }
        lost.retain(|l| {
            l.keys.last().is_some_and(|key| {
                !opaque.iter().any(|t| mentions(t, key))
                    && !files.iter().any(|f| {
                        uses_ts(f.lang)
                            && [x, MERGED]
                                .iter()
                                .any(|&v| !f.tree_ok(v) && mentions(f.src[v], key))
                    })
            })
        });
        if lost.is_empty() {
            continue;
        }
        // Lookups the removing side has itself: the member is probably
        // still declared somewhere, or was broken before.
        let mut kept: HashSet<Vec<&str>> = HashSet::new();
        let mut known = true;
        for f in files {
            match file_lookups(f, x) {
                Some(found) => kept.extend(found.into_iter().map(|l| l.keys)),
                None => known = false,
            }
        }
        lost.retain(|l| known && !kept.contains(&l.keys));

        let mut uses: Vec<Use> = Vec::new();
        for (i, found) in &merged {
            uses.extend(lost_uses(files, *i, y, found, &lost).unwrap_or_default());
        }
        for f in files.iter().filter(|f| has_types(f.lang)) {
            drop_declared(f, &mut uses);
        }
        for u in uses {
            if let (Some(f), Some(key)) = (files.get(u.file), u.keys.last()) {
                let shown = u
                    .keys
                    .iter()
                    .fold(u.root.to_string(), |s, k| s + "['" + k + "']");
                report(f, side, (&shown, key), u.extra, out);
            }
        }
    }
}

/// The lookups in version `v` of `f`; `None` if it can't be read.
fn file_lookups<'a>(f: &FileAnalysis<'a>, v: usize) -> Option<Vec<Lookup<'a>>> {
    let src = f.src[v];
    if !has_types(f.lang) || !may_look_up(src) {
        return Some(Vec::new());
    }
    Some(lookups(&*f.tree(v)?, src))
}

/// Whether `src` has a `[` before a string, maybe on the next line or after a
/// comment: a cheap test that spares most files the walk.
fn may_look_up(src: &str) -> bool {
    src.split('[')
        .skip(1)
        .any(|after| after.trim_start().starts_with(['\'', '"', '/']))
}

/// Every indexed access type in `tree` with a plain name as its root and only
/// strings as keys. `T['a']['b']` is two: the inner `T['a']` counts as well.
fn lookups<'a>(tree: &Tree, src: &'a str) -> Vec<Lookup<'a>> {
    let unchecked = src.contains("@ts-nocheck");
    let mut out = Vec::new();
    walk(tree, |node| {
        if node.kind() == "lookup_type" {
            out.extend(lookup(node, src).map(|mut l| {
                l.ignored |= unchecked;
                l
            }));
        }
    });
    out
}

fn lookup<'a>(node: Node, src: &'a str) -> Option<Lookup<'a>> {
    let mut keys = Vec::new();
    let mut key_at = None;
    let mut at = node;
    while at.kind() == "lookup_type" {
        if keys.len() == MAX_KEYS {
            return None;
        }
        let mut c = at.walk();
        let mut parts = at.named_children(&mut c).filter(|n| n.kind() != "comment");
        let (object, index) = (parts.next()?, parts.next()?);
        if index.kind() != "literal_type" {
            return None;
        }
        keys.push(plain_string(index.named_child(0)?, src)?);
        key_at.get_or_insert(index.start_byte());
        at = object;
    }
    if at.kind() != "type_identifier" {
        return None;
    }
    let ignored = is_guarded(node, src, keys.first()?) || is_ignored(src.get(..key_at?)?);
    keys.reverse();
    Some(Lookup {
        root: src.get(at.byte_range())?,
        keys,
        ignored,
    })
}

/// Whether `node` is in the true branch of a `'key' extends .. ? .. : ..`.
fn is_guarded(mut node: Node, src: &str, key: &str) -> bool {
    while let Some(parent) = node.parent() {
        if parent.kind() == "conditional_type"
            && is_field(parent, "consequence", node)
            && parent
                .child_by_field_name("left")
                .filter(|left| left.kind() == "literal_type")
                .and_then(|left| plain_string(left.named_child(0)?, src))
                == Some(key)
        {
            return true;
        }
        node = parent;
    }
    false
}

/// Whether a `@ts-ignore` or `@ts-expect-error` covers the line that `before`
/// ends in: in the comments above it, blank lines aside.
fn is_ignored(before: &str) -> bool {
    let mut in_block = false;
    for line in before.rsplit('\n').skip(1) {
        if line.contains("@ts-ignore") || line.contains("@ts-expect-error") {
            return true;
        }
        let line = line.trim();
        // Read upwards, a block comment starts at its end.
        in_block |= line.ends_with("*/");
        if !(in_block || line.is_empty() || line.starts_with("//")) {
            return false;
        }
        in_block &= !line.contains("/*");
    }
    false
}

/// The members at the paths `wanted` that `side` removed from the top-level
/// declarations of `files[home]`, and that the merge lacks as well.
fn lost_members<'a>(
    files: &[FileAnalysis<'a>],
    home: usize,
    side: MergeSide,
    wanted: &BTreeSet<&[&'a str]>,
) -> Option<Vec<Lost<'a>>> {
    let f = files.get(home)?;
    let (x, y) = (side.version(), side.other().version());
    if !has_types(f.lang)
        || f.src[x] == f.src[BASE]
        || f.src[MERGED] == f.src[BASE]
        || ![BASE, x, y, MERGED].iter().all(|&v| f.tree_ok(v))
    {
        return None;
    }
    let mut lost: Vec<Lost> = Vec::new();
    {
        let (tree, src) = (&*f.tree(BASE)?, f.src[BASE]);
        let decls = declarations(tree, src);
        // By first key, so that many lookups don't each visit every type.
        let mut by_key: HashMap<&str, Vec<&Decl>> = HashMap::new();
        for d in decls.iter().filter(|d| d.top) {
            let Some(body) = body(d.node) else {
                continue;
            };
            let mut c = body.walk();
            for entry in body.named_children(&mut c) {
                if let Some(name) = entry_name(entry, src) {
                    by_key.entry(name).or_default().push(d);
                }
            }
        }
        let mut members = Members::default();
        for keys in wanted {
            for d in keys
                .first()
                .and_then(|k| by_key.get(k))
                .into_iter()
                .flatten()
            {
                if members.has(d.node, src, keys) == Some(true) {
                    lost.push(Lost {
                        home,
                        name: d.name,
                        keys: keys.to_vec(),
                        exported: false,
                    });
                }
            }
        }
    }
    // Whether the merge exports it with `export { T }`.
    let mut by_clause: HashMap<&str, bool> = HashMap::new();
    for (v, there) in [(BASE, true), (x, false), (y, true), (MERGED, false)] {
        if lost.is_empty() {
            break;
        }
        let (tree, src) = (&*f.tree(v)?, f.src[v]);
        // By name; `None` for one declared twice.
        let mut decls: HashMap<&str, Option<Decl>> = HashMap::new();
        for d in declarations(tree, src) {
            decls
                .entry(d.name)
                .and_modify(|e| *e = None)
                .or_insert(Some(d));
        }
        let mut members = Members::default();
        lost.retain_mut(|l| {
            let Some(Some(d)) = decls.get(l.name) else {
                return false;
            };
            l.exported = d.exported;
            d.top && members.has(d.node, src, &l.keys) == Some(there)
        });
        if v == MERGED {
            // A class or an import of the same name may add members.
            let names: HashSet<&str> = lost.iter().map(|l| l.name).collect();
            let sole: HashMap<&str, bool> = names
                .into_iter()
                .filter(|n| matches!(binding(tree, src, n), Some(Binding::Here)))
                .map(|n| (n, exports(tree, src, n)))
                .collect();
            lost.retain(|l| sole.contains_key(l.name));
            by_clause = sole;
        }
    }
    for l in &mut lost {
        l.exported |= by_clause.get(l.name) == Some(&true);
    }
    Some(lost)
}

/// Those of `found`, the lookups in the merge's `files[user]`, that are of one
/// of the `lost` members and that version `y` has too.
fn lost_uses<'u, 'a: 'u>(
    files: &[FileAnalysis<'a>],
    user: usize,
    y: usize,
    found: &'u [Lookup<'a>],
    lost: &[Lost<'a>],
) -> Option<Vec<Use<'u>>> {
    let f = files.get(user)?;
    let mut homes: HashMap<&[&str], Vec<&Lost>> = HashMap::new();
    for l in lost {
        homes.entry(&l.keys).or_default().push(l);
    }
    // By root, so that each is bound once.
    let mut counts: BTreeMap<&str, BTreeMap<&[&str], usize>> = BTreeMap::new();
    for l in found {
        if homes.contains_key(l.keys.as_slice())
            && l.keys.last().is_some_and(|k| mentions(f.src[y], k))
        {
            *counts
                .entry(l.root)
                .or_default()
                .entry(&l.keys)
                .or_insert(0) += 1;
        }
    }
    let mut out = Vec::new();
    if counts.is_empty() {
        return Some(out);
    }
    let tree = f.tree(MERGED)?;
    for (root, counts) in counts {
        let Some(binding) = binding(&tree, f.src[MERGED], root) else {
            continue;
        };
        let mut names = vec![root];
        // The file a relative import names.
        let mut target = None;
        if let Binding::Import { imported, source } = binding {
            names.push(imported);
            if source.starts_with('.') {
                target = only_target(files, f.path, source);
                if target.is_none() {
                    continue;
                }
            }
        }
        for (keys, extra) in counts {
            let home = homes
                .get(keys)
                .into_iter()
                .flatten()
                .find(|l| match binding {
                    Binding::Here => l.home == user && l.name == root,
                    Binding::Import { imported, .. } if target.is_some() => {
                        l.exported && target == Some(l.home) && l.name == imported
                    }
                    Binding::Import { imported, source } => {
                        l.exported
                            && keys.len() >= 2
                            && imported != "default"
                            && files.get(l.home).and_then(|g| g.path).is_some_and(|path| {
                                leads_to(f.path, source, imported, path, l.name)
                            })
                    }
                });
            if let Some(home) = home {
                let mut names = names.clone();
                names.push(home.name);
                out.push(Use {
                    file: user,
                    root,
                    keys,
                    extra,
                    names,
                });
            }
        }
    }
    Some(out)
}

/// The one file of the merge that the relative import `source` in the file at
/// `importer` names.
fn only_target(files: &[FileAnalysis], importer: Option<&str>, source: &str) -> Option<usize> {
    let mut found = files.iter().enumerate().filter(|(_, g)| {
        let path = g.path.map(without_d);
        uses_ts(g.lang) && resolves_to(importer, source, path.as_deref()) == Some(true)
    });
    match (found.next(), found.next()) {
        (Some((home, _)), None) => Some(home),
        _ => None,
    }
}

/// Drop the `uses` whose member a type in the merge's `f` has or may have: one
/// of the same name, or with two keys or more any type.
fn drop_declared(f: &FileAnalysis, uses: &mut Vec<Use>) {
    let src = f.src[MERGED];
    let concerns = |u: &Use| {
        u.keys
            .last()
            .into_iter()
            .chain(&u.names)
            .any(|n| src.contains(n))
    };
    if !uses.iter().any(concerns) {
        return;
    }
    let Some(tree) = f.tree(MERGED) else {
        uses.clear();
        return;
    };
    let mut members = Members::default();
    for d in declarations(&tree, src) {
        uses.retain(|u| {
            let same = u.names.contains(&d.name);
            if !same && u.keys.len() < 2 {
                return true;
            }
            match members.has(d.node, src, u.keys) {
                Some(there) => !there,
                None => !same,
            }
        });
    }
}

/// Every interface and type alias in `tree`, at any depth.
fn declarations<'t, 'a>(tree: &'t Tree, src: &'a str) -> Vec<Decl<'t, 'a>> {
    let mut out = Vec::new();
    walk(tree, |node| {
        if !is_type_declaration(node) {
            return;
        }
        if let Some(name) = node_field(node, "name", src) {
            let (top, exported) = placement(node);
            out.push(Decl {
                name,
                node,
                top,
                exported,
            });
        }
    });
    out
}

fn is_type_declaration(node: Node) -> bool {
    matches!(
        node.kind(),
        "interface_declaration" | "type_alias_declaration"
    )
}

/// Whether a declaration is at the top level of its file, and whether it is
/// exported there under its own name.
fn placement(node: Node) -> (bool, bool) {
    let mut exported = false;
    let mut at = node.parent();
    while let Some(p) = at {
        match p.kind() {
            "program" => return (true, exported),
            "export_statement" => {
                let mut c = p.walk();
                let default = p.children(&mut c).any(|n| n.kind() == "default");
                exported = !default;
            }
            "ambient_declaration" => {}
            _ => break,
        }
        at = p.parent();
    }
    (false, false)
}

/// The braces of an interface or of a type alias for an object type; `None`
/// if the type may have members from elsewhere.
fn body(decl: Node) -> Option<Node> {
    if decl.kind() == "type_alias_declaration" {
        return decl
            .child_by_field_name("value")
            .filter(|v| v.kind() == "object_type");
    }
    let mut c = decl.walk();
    let extends = decl
        .named_children(&mut c)
        .any(|n| n.kind() == "extends_type_clause");
    if extends {
        return None;
    }
    decl.child_by_field_name("body")
}

/// The name of a property or method in an object type; `None` for any other
/// entry, or a name that can't be read.
fn entry_name<'a>(entry: Node, src: &'a str) -> Option<&'a str> {
    if !matches!(entry.kind(), "property_signature" | "method_signature") {
        return None;
    }
    let name = entry.child_by_field_name("name")?;
    match name.kind() {
        "property_identifier" => src.get(name.byte_range()).filter(|n| !n.contains('\\')),
        "string" => plain_string(name, src),
        _ => None,
    }
}

/// The entries of an object type by name, `None` for a name it has twice.
type Entries<'t, 'a> = HashMap<&'a str, Option<Node<'t>>>;

/// The entries of the object types of one tree, each read once: generated types
/// have thousands. `None` for one with an entry that can't be read.
#[derive(Default)]
struct Members<'t, 'a>(HashMap<usize, Option<Entries<'t, 'a>>>);

impl<'t, 'a> Members<'t, 'a> {
    /// Whether the interface or type alias `decl` has a member at the path
    /// `keys`; `None` if that is not certain.
    fn has(&mut self, decl: Node<'t>, src: &'a str, keys: &[&str]) -> Option<bool> {
        let mut at = body(decl)?;
        let (last, path) = keys.split_last()?;
        for key in path {
            let annotation = self.entry(at, src, key)??.child_by_field_name("type")?;
            let mut c = annotation.walk();
            let value = annotation
                .named_children(&mut c)
                .find(|n| n.kind() != "comment");
            at = value.filter(|v| v.kind() == "object_type")?;
        }
        Some(self.entry(at, src, last)?.is_some())
    }

    /// The entry `key` of the object type `body`, if it has one; `None` if
    /// that is not certain.
    fn entry(&mut self, body: Node<'t>, src: &'a str, key: &str) -> Option<Option<Node<'t>>> {
        let entries = self
            .0
            .entry(body.id())
            .or_insert_with(|| entries(body, src))
            .as_ref()?;
        match entries.get(key) {
            Some(None) => None,
            Some(&found) => Some(found),
            None => Some(None),
        }
    }
}

fn entries<'t, 'a>(body: Node<'t>, src: &'a str) -> Option<Entries<'t, 'a>> {
    let mut out = Entries::new();
    let mut c = body.walk();
    for entry in body.named_children(&mut c) {
        if entry.kind() != "comment" {
            out.entry(entry_name(entry, src)?)
                .and_modify(|e| *e = None)
                .or_insert(Some(entry));
        }
    }
    Some(out)
}

/// What the type `name` is in a file; `None` if nothing there binds it, more
/// than one thing does (a type parameter may shadow it), or something else
/// than [`Binding`] has.
fn binding<'a>(tree: &Tree, src: &'a str, name: &str) -> Option<Binding<'a>> {
    let mut count = 0;
    let mut sole = None;
    walk(tree, |node| {
        let first = |kind: &str| {
            node.named_child(0)
                .filter(|n| n.kind() == kind)
                .and_then(|n| src.get(n.byte_range()))
        };
        let bound = match node.kind() {
            "interface_declaration"
            | "type_alias_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "enum_declaration"
            | "internal_module"
            | "module"
            | "type_parameter"
            | "mapped_type_clause" => node_field(node, "name", src),
            "infer_type" => first("type_identifier"),
            "import_specifier" => {
                node_field(node, "alias", src).or_else(|| node_field(node, "name", src))
            }
            "import_clause" | "namespace_import" | "import_alias" | "import_require_clause" => {
                first("identifier")
            }
            _ => None,
        };
        if bound != Some(name) {
            return;
        }
        count += 1;
        sole = if is_type_declaration(node) {
            placement(node).0.then_some(Binding::Here)
        } else if node.kind() == "import_specifier" {
            import_of(node, src)
        } else {
            None
        };
    });
    sole.filter(|_| count == 1)
}

/// The name an `import_specifier` imports, and the module it comes from.
fn import_of<'a>(spec: Node, src: &'a str) -> Option<Binding<'a>> {
    let mut statement = spec.parent()?;
    while statement.kind() != "import_statement" {
        statement = statement.parent()?;
    }
    Some(Binding::Import {
        imported: node_field(spec, "name", src)?,
        source: plain_string(statement.child_by_field_name("source")?, src)?,
    })
}

/// `path` with `.d.ts` as `.ts`: imports name a declaration file without it.
fn without_d(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((rest, ext @ ("ts" | "mts" | "cts"))) => {
            format!("{}.{ext}", rest.strip_suffix(".d").unwrap_or(rest))
        }
        _ => path.to_string(),
    }
}

/// Folders that hold the packages of a monorepo.
const WORKSPACES: [&str; 5] = ["apps", "packages", "libs", "examples", "projects"];

/// Whether `imported`, imported from the package or path alias `source` by the
/// file at `importer`, is the type `name` of the file at `home`, as far as the
/// paths and names can tell.
fn leads_to(importer: Option<&str>, source: &str, imported: &str, home: &str, name: &str) -> bool {
    let Some(importer) = importer else {
        return false;
    };
    let importer: Vec<&str> = importer.split('/').collect();
    let home = without_d(home);
    let home: Vec<&str> = stem(&home).split('/').collect();
    // `@/types/db`, `~/types/db`, `#types/db`; but `@acme/db` is a package.
    let alias = source
        .strip_prefix("@/")
        .or_else(|| source.strip_prefix(['~', '#']))
        .map(|rest| rest.strip_prefix('/').unwrap_or(rest));
    let wanted: Vec<&str> = match alias {
        Some(rest) => stem(rest).split('/').collect(),
        None => source
            .split('/')
            .skip(usize::from(source.starts_with('@')))
            .collect(),
    };
    if wanted.is_empty() {
        return false;
    }
    home.windows(wanted.len()).enumerate().any(|(at, window)| {
        if window != wanted {
            return false;
        }
        let (above, inside) = home.split_at(at);
        let is_near = if alias.is_some() {
            // From the root of a monorepo, each app has its own alias.
            importer
                .strip_prefix(above)
                .and_then(|rest| rest.first())
                .is_some_and(|first| !WORKSPACES.contains(first))
        } else {
            // A package is a folder, not a file.
            inside.len() > 1
                && above.split_last().is_some_and(|(folder, root)| {
                    WORKSPACES.contains(folder) && importer.starts_with(root)
                })
        };
        // Only a barrel file renames a type.
        let is_barrel = inside.len() > wanted.len();
        is_near
            && (imported == name
                || is_barrel && home.last().is_some_and(|file| joins(imported, file, name)))
    })
}

/// Whether `imported` is `file` and `name` in one word: `apiV1Components` for
/// `components` of `api-v1`.
fn joins(imported: &str, file: &str, name: &str) -> bool {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    plain(imported) == plain(file) + &plain(name)
}
