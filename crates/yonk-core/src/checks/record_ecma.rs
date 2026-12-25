//! Part of check 5, [`FindingKind::MissingField`]: one side adds a member to a
//! TypeScript enum or a union of strings, the other adds an object literal
//! typed `Record<E, ..>` or `{ [k in E]: .. }` (in an annotation or after
//! `satisfies`) that lacks it. Git merges both clean, but the result no longer
//! compiles (beads yonk-4bbnl, yonk-1lp83.134).
//!
//! The key type must be a top-level enum or type alias of the literal's own
//! file, or one that another file of the merge exports where it declares it,
//! imported through a relative path by name (`E`) or in a namespace import
//! (`a.E`). Enum values must be plain strings or decimal integers, or implicit
//! after one. Every key of the literal must be `[E.A]` or `[E["A"]]` for an
//! enum, with `E` spelled as in the key type, and a plain name or string for a
//! union. Anything else, a spread or a name bound twice in a file is unknown,
//! and unknown gives no finding: the merge driver rejects a clean merge that
//! has one.
//!
//! Still missed: a type in a nested namespace (`a.b.E`), one imported through
//! a barrel, a default import or `import a = require(..)`, `[E.A]` in a
//! literal keyed by `a.E`, `keyof`, `[k in E]-?:`, and a `Record` or mapped
//! type behind an alias, in parentheses or in another type. An optional mapped
//! type (`?:`) and one with `as` need not have every member.
//!
//! No syntax tree is read before the entities show that one side changed an
//! enum or a union and the other side changed a file that names it and has a
//! `Record` or a `[k in ..]`.

use super::keys_ecma::resolves_to;
use super::{
    enum_member_name, mentions, node_field, plain_string, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// The largest integer JavaScript prints exactly.
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    if !files.iter().any(|f| may_hold(f.src[MERGED])) {
        return;
    }
    let mut candidates = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in changed_types(f, side.version()) {
                let users = users(&files, name, side.other().version());
                if !users.is_empty() && !declared_elsewhere(&files, opaque, home, name) {
                    candidates.push(Candidate {
                        home,
                        name,
                        side,
                        users,
                    });
                }
            }
        }
    }
    if candidates.is_empty() {
        return;
    }
    let homes: HashSet<usize> = candidates.iter().map(|c| c.home).collect();
    let mut world = World {
        files: &files,
        modules: HashMap::new(),
    };
    for file in candidates
        .iter()
        .flat_map(|c| c.users.iter().copied().chain([c.home]))
    {
        world.read(file, homes.contains(&file));
    }
    for candidate in &candidates {
        world.report(candidate, out);
    }
}

/// An enum or type alias that `side` changed.
struct Candidate<'s> {
    /// The index of its file.
    home: usize,
    name: &'s str,
    side: MergeSide,
    /// The files the other side changed that may hold a literal for it.
    users: Vec<usize>,
}

/// The enums and unions of strings of `f` that version `x` may have added a
/// member to, by their entities alone.
fn changed_types<'s>(f: &'s FileAnalysis, x: usize) -> BTreeSet<&'s str> {
    let mut out = BTreeSet::new();
    if f.src[BASE] == f.src[x] {
        return out;
    }
    let text = |v: usize, span: &std::ops::Range<usize>| f.src[v].get(span.clone()).unwrap_or("");
    let mut before: HashMap<(EntityKind, &str), &str> = HashMap::new();
    let mut names = HashSet::new();
    for e in f.entities[BASE].iter() {
        before.insert(e.key(), text(BASE, &e.span));
        if matches!(e.kind, EntityKind::Type | EntityKind::Class) {
            names.insert(e.name.as_str());
        }
    }
    let enums: HashSet<&str> = f.entities[x]
        .iter()
        .filter(|e| e.kind == EntityKind::Class)
        .filter(|e| declares(text(x, &e.span), "enum", &e.name))
        .map(|e| e.name.as_str())
        .collect();
    for e in f.entities[x].iter() {
        let name = e.name.as_str();
        match e.kind {
            EntityKind::Type if names.contains(name) => {
                let now = text(x, &e.span);
                let union = || declares(now, "type", name) && now.contains(['"', '\'']);
                if before.get(&e.key()) != Some(&now) && (declares(now, "enum", name) || union()) {
                    out.insert(name);
                }
            }
            // The parser splits an enum with only explicit values.
            EntityKind::Method if !before.contains_key(&e.key()) => {
                if let Some((owner, _)) = name.split_once('.') {
                    if enums.contains(owner) && names.contains(owner) {
                        out.insert(owner);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether `text` may hold a literal this check reads: it has a `Record` or a
/// mapped type (`[k in ..]`).
fn may_hold(text: &str) -> bool {
    text.contains("Record") || has_mapped(text)
}

/// Whether `text` seems to have a mapped type.
fn has_mapped(text: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.split('[').skip(1).any(|rest| {
        let rest = rest.trim_start();
        let after = rest.trim_start_matches(word);
        after.len() < rest.len()
            && after.starts_with(char::is_whitespace)
            && after
                .trim_start()
                .strip_prefix("in")
                .is_some_and(|key| key.starts_with(char::is_whitespace))
    })
}

/// The files that version `y` changed and whose merged text may hold a
/// literal for the type `name`.
fn users(files: &[&FileAnalysis], name: &str, y: usize) -> Vec<usize> {
    files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            let merged = f.src[MERGED];
            f.src[y] != f.src[BASE]
                && may_hold(merged)
                && !merged.contains("@ts-nocheck")
                && mentions(merged, name)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Whether `text` seems to declare `name` with `keyword`.
fn declares(text: &str, keyword: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.split(keyword).skip(1).any(|rest| {
        rest.starts_with(char::is_whitespace)
            && rest
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|after| !after.starts_with(word))
    })
}

/// Whether another file may add to the type `name` of file `home`: one with a
/// `declare module` or the like that names it, or, when `home` seems to be a
/// script (whose declarations are global), any that declares the name too.
fn declared_elsewhere(files: &[&FileAnalysis], opaque: &[&str], home: usize, name: &str) -> bool {
    let augments = |text: &str| {
        mentions(text, name)
            && text.split("declare").skip(1).any(|rest| {
                let rest = rest.trim_start();
                ["module", "global", "namespace"]
                    .iter()
                    .any(|w| rest.starts_with(w))
            })
    };
    let all = files.iter().flat_map(|f| f.src);
    if all.chain(opaque.iter().copied()).any(augments) {
        return true;
    }
    let module = |f: &&FileAnalysis| {
        let mut lines = f.src[MERGED].lines().map(str::trim_start);
        lines.any(|l| l.starts_with("import") || l.starts_with("export"))
    };
    if files.get(home).is_some_and(module) {
        return false;
    }
    let others = files.iter().enumerate().filter(|(i, _)| *i != home);
    others
        .map(|(_, f)| f.src[MERGED])
        .chain(opaque.iter().copied())
        .any(|text| declares(text, "enum", name) || declares(text, "type", name))
}

/// The members of a key type, each with the property name it stands for.
#[derive(PartialEq)]
enum Members<'s> {
    Enum(Vec<(&'s str, String)>),
    Union(Vec<&'s str>),
}

impl<'s> Members<'s> {
    fn names(&self) -> Vec<&'s str> {
        match self {
            Members::Enum(members) => members.iter().map(|(name, _)| *name).collect(),
            Members::Union(members) => members.clone(),
        }
    }

    /// The members that a literal with `keys` lacks. `None` when a key is
    /// none of this type.
    fn missing(&self, keys: &BTreeSet<Key<'s>>) -> Option<Vec<&'s str>> {
        match self {
            Members::Enum(members) => {
                // Two members with one value are one property.
                let mut set = HashSet::new();
                for key in keys {
                    let Key::Member(key) = key else {
                        return None;
                    };
                    let (_, value) = members.iter().find(|(name, _)| name == key)?;
                    set.insert(value);
                }
                let lacks = members.iter().filter(|(_, value)| !set.contains(value));
                Some(lacks.map(|(name, _)| *name).collect())
            }
            Members::Union(members) => {
                for key in keys {
                    if !matches!(key, Key::Name(key) if members.contains(key)) {
                        return None;
                    }
                }
                let lacks = members.iter().filter(|m| !keys.contains(&Key::Name(m)));
                Some(lacks.copied().collect())
            }
        }
    }
}

/// A key of an object literal.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key<'s> {
    /// `[E.A]` or `[E["A"]]`, with `E` the key type as written.
    Member(&'s str),
    /// `a`, `"a"` or `["a"]`.
    Name(&'s str),
}

/// The key type of a literal.
enum KeyType<'s> {
    /// `E`.
    Local(&'s str),
    /// `a.E`: the local name `a` and the name in that module.
    Space(&'s str, &'s str),
}

/// An object literal typed `Record<key, ..>` or `{ [k in key]: .. }`, all of
/// its keys readable.
struct Literal<'s> {
    /// The variable or field it initializes; empty for any other place.
    owner: &'s str,
    key: KeyType<'s>,
    /// Typed `Record<..>`, not a mapped type.
    record: bool,
    /// The literal's type as written.
    ty: &'s str,
    keys: BTreeSet<Key<'s>>,
    /// A comment turns off type errors here.
    silenced: bool,
}

/// A top-level enum or type alias.
struct TypeDecl<'s> {
    /// Exported by its own statement.
    exported: bool,
    /// `None`: not a type this check can read.
    members: Option<Members<'s>>,
}

/// What this check needs from one version of a file. It borrows only the
/// source text, so that one syntax tree at a time is held.
#[derive(Default)]
struct Module<'s> {
    /// How often each name is bound anywhere in the file.
    bound: HashMap<&'s str, usize>,
    types: HashMap<&'s str, TypeDecl<'s>>,
    /// The module and the name there of each named import, by local name.
    imports: HashMap<&'s str, (&'s str, &'s str)>,
    /// The module of each namespace import, by local name.
    spaces: HashMap<&'s str, &'s str>,
    literals: Vec<Literal<'s>>,
}

impl<'s> Module<'s> {
    fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Module::default();
        walk(tree, |node| {
            for name in bound_names(node, src) {
                *out.bound.entry(name).or_default() += 1;
            }
            match node.kind() {
                "enum_declaration" | "type_alias_declaration" => out.add_type(node, src),
                "import_specifier" => out.add_import(node, src),
                "namespace_import" => out.add_space(node, src),
                "variable_declarator" | "public_field_definition" | "satisfies_expression" => {
                    out.literals.extend(literal(node, src));
                }
                _ => {}
            }
        });
        out
    }

    fn add_type(&mut self, node: Node, src: &'s str) {
        let Some(parent) = node.parent() else {
            return;
        };
        let exported = parent.kind() == "export_statement";
        let top = match exported {
            true => parent.parent().is_some_and(|p| p.kind() == "program"),
            false => parent.kind() == "program",
        };
        let Some(name) = node_field(node, "name", src).filter(|_| top) else {
            return;
        };
        let members = match node.kind() {
            "enum_declaration" => enum_members(node, src),
            _ => union_members(node, src),
        };
        self.types.insert(name, TypeDecl { exported, members });
    }

    fn add_import(&mut self, spec: Node, src: &'s str) {
        if let (Some(name), Some(source)) =
            (node_field(spec, "name", src), import_source(spec, src))
        {
            let local = node_field(spec, "alias", src).unwrap_or(name);
            self.imports.insert(local, (source, name));
        }
    }

    fn add_space(&mut self, import: Node, src: &'s str) {
        let local = children(import)
            .first()
            .and_then(|name| src.get(name.byte_range()));
        if let (Some(local), Some(source)) = (local, import_source(import, src)) {
            self.spaces.insert(local, source);
        }
    }

    fn times_bound(&self, name: &str) -> usize {
        self.bound.get(name).copied().unwrap_or(0)
    }
}

/// The module that the import statement around `node` names.
fn import_source<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    let mut statement = node;
    while statement.kind() != "import_statement" {
        statement = statement.parent()?;
    }
    plain_string(statement.child_by_field_name("source")?, src)
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !is_comment(*n))
        .collect()
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

/// The names `node` itself binds, as a value or a type. Too many only make a
/// name unknown.
fn bound_names<'s>(node: Node, src: &'s str) -> Vec<&'s str> {
    let field = |name: &str| node.child_by_field_name(name).into_iter().collect();
    let mut stack: Vec<Node> = match node.kind() {
        "class"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "type_alias_declaration"
        | "function_declaration"
        | "function_expression"
        | "function_signature"
        | "generator_function"
        | "generator_function_declaration"
        | "internal_module"
        | "module"
        | "type_parameter"
        | "mapped_type_clause"
        | "variable_declarator" => field("name"),
        "required_parameter" | "optional_parameter" => field("pattern"),
        "arrow_function" | "catch_clause" => field("parameter"),
        "for_in_statement" => field("left"),
        "import_specifier" => match node.child_by_field_name("alias") {
            Some(alias) => vec![alias],
            None => field("name"),
        },
        "infer_type"
        | "import_clause"
        | "namespace_import"
        | "import_require_clause"
        | "import_alias" => children(node).into_iter().take(1).collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                out.extend(src.get(node.byte_range()));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                stack.extend(node.child_by_field_name("left"));
            }
            "pair_pattern" => stack.extend(node.child_by_field_name("value")),
            "array_pattern" | "object_pattern" | "rest_pattern" => stack.extend(children(node)),
            _ => {}
        }
    }
    out
}

/// The members of an enum with their values: `None` when one is unknown.
fn enum_members<'s>(node: Node, src: &'s str) -> Option<Members<'s>> {
    let mut out: Vec<(&str, String)> = Vec::new();
    // The value of a next member without one.
    let mut next = Some(0i64);
    for member in children(node.child_by_field_name("body")?) {
        let assigned = member.kind() == "enum_assignment";
        let name = match assigned {
            true => member.child_by_field_name("name")?,
            false => member,
        };
        let name = enum_member_name(name, src).filter(|n| !n.contains('\\'))?;
        let value = if !assigned {
            let value = next?;
            next = value.checked_add(1).filter(|n| *n <= MAX_SAFE_INTEGER);
            value.to_string()
        } else {
            let value = member.child_by_field_name("value")?;
            if value.kind() == "number" {
                let text = src.get(value.byte_range())?;
                let number: i64 = text.parse().ok()?;
                // `010` is octal.
                if number > MAX_SAFE_INTEGER || number.to_string() != text {
                    return None;
                }
                next = number.checked_add(1).filter(|n| *n <= MAX_SAFE_INTEGER);
                text.to_string()
            } else {
                next = None;
                plain_string(value, src)?.to_string()
            }
        };
        if out.iter().any(|(known, _)| *known == name) {
            return None;
        }
        out.push((name, value));
    }
    Some(Members::Enum(out))
}

/// The members of a type alias for a union of plain strings.
fn union_members<'s>(node: Node, src: &'s str) -> Option<Members<'s>> {
    if node.child_by_field_name("type_parameters").is_some() {
        return None;
    }
    let mut out = Vec::new();
    let mut stack = vec![node.child_by_field_name("value")?];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "union_type" => stack.extend(children(node).into_iter().rev()),
            "literal_type" => {
                let member = plain_string(*children(node).first()?, src)?;
                if !out.contains(&member) {
                    out.push(member);
                }
            }
            _ => return None,
        }
    }
    Some(Members::Union(out))
}

/// The key type of `ty`, and whether `ty` is a `Record`. `None`: neither
/// `Record<key, ..>` nor a mapped type `{ [k in key]: .. }` that requires every
/// member of its key type.
fn keyed_type<'t>(ty: Node<'t>, src: &str) -> Option<(Node<'t>, bool)> {
    match ty.kind() {
        "generic_type" if node_field(ty, "name", src) == Some("Record") => {
            let arguments = children(ty.child_by_field_name("type_arguments")?);
            let [key, _] = arguments.as_slice() else {
                return None;
            };
            Some((*key, true))
        }
        "object_type" => {
            let members = children(ty);
            let [signature] = members.as_slice() else {
                return None;
            };
            // `?:`, `+?:` and `-?:` are other kinds of annotation.
            if signature.kind() != "index_signature"
                || signature.child_by_field_name("type")?.kind() != "type_annotation"
            {
                return None;
            }
            let clause = children(*signature)
                .into_iter()
                .find(|n| n.kind() == "mapped_type_clause")?;
            if clause.child_by_field_name("alias").is_some() {
                return None;
            }
            Some((clause.child_by_field_name("type")?, false))
        }
        _ => None,
    }
}

/// The key type at `node`: `E` or `a.E`.
fn key_type<'s>(node: Node, src: &'s str) -> Option<KeyType<'s>> {
    match node.kind() {
        "type_identifier" => src.get(node.byte_range()).map(KeyType::Local),
        "nested_type_identifier" => {
            let space = node.child_by_field_name("module")?;
            if space.kind() != "identifier" {
                return None;
            }
            let name = node_field(node, "name", src)?;
            Some(KeyType::Space(src.get(space.byte_range())?, name))
        }
        _ => None,
    }
}

/// The literal at `site`: a variable or field with a type and a
/// value, or a `satisfies` expression.
fn literal<'s>(site: Node, src: &'s str) -> Option<Literal<'s>> {
    let (value, ty, named) = if site.kind() == "satisfies_expression" {
        let parts = children(site);
        let [value, ty] = parts.as_slice() else {
            return None;
        };
        (*value, *ty, site.parent()?)
    } else {
        let annotation = site.child_by_field_name("type")?;
        let ty = *children(annotation).first()?;
        (site.child_by_field_name("value")?, ty, site)
    };
    let (key_node, record) = keyed_type(ty, src)?;
    let key = key_type(key_node, src)?;
    let key_text = src.get(key_node.byte_range())?;
    let object = match value.kind() {
        // `{..} as const`; any other `as` hides the literal's own type.
        "as_expression" => {
            let last = value.child(u32::try_from(value.child_count().checked_sub(1)?).ok()?)?;
            (last.kind() == "const").then(|| value.named_child(0))??
        }
        _ => value,
    };
    if object.kind() != "object" {
        return None;
    }
    let keys = children(object)
        .into_iter()
        .map(|member| literal_key(member, key_text, src))
        .collect::<Option<_>>()?;
    let owner = match named.kind() {
        "variable_declarator" | "public_field_definition" => node_field(named, "name", src)?,
        _ => "",
    };
    Some(Literal {
        owner,
        key,
        record,
        ty: src.get(ty.byte_range())?,
        keys,
        silenced: silenced(site, src),
    })
}

/// The key of `member` in a literal keyed by the type written `ty`: `None`
/// for a spread and for a key that can't be read.
fn literal_key<'s>(member: Node, ty: &str, src: &'s str) -> Option<Key<'s>> {
    let name = match member.kind() {
        "pair" => member.child_by_field_name("key")?,
        "method_definition" => member.child_by_field_name("name")?,
        "shorthand_property_identifier" => member,
        _ => return None,
    };
    let plain = |node: Node| {
        src.get(node.byte_range())
            .filter(|text| !text.contains('\\'))
    };
    match name.kind() {
        "property_identifier" | "shorthand_property_identifier" => plain(name).map(Key::Name),
        "string" => plain_string(name, src).map(Key::Name),
        "computed_property_name" => {
            let inner = *children(name).first()?;
            if inner.kind() == "string" {
                return plain_string(inner, src).map(Key::Name);
            }
            let object = inner.child_by_field_name("object")?;
            if !matches!(object.kind(), "identifier" | "member_expression")
                || src.get(object.byte_range()) != Some(ty)
            {
                return None;
            }
            match inner.kind() {
                "member_expression" => plain(inner.child_by_field_name("property")?),
                "subscript_expression" => plain_string(inner.child_by_field_name("index")?, src),
                _ => None,
            }
            .map(Key::Member)
        }
        _ => None,
    }
}

/// Whether type errors at `site` are turned off, by a comment in its statement
/// or right above it, or `site` is in a namespace or a `declare`.
fn silenced(site: Node, src: &str) -> bool {
    let mut statement = None;
    let mut node = site;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "internal_module" | "module" | "ambient_declaration" => return true,
            "program" | "statement_block" | "class_body" => {
                statement.get_or_insert(node);
            }
            _ => {}
        }
        node = parent;
    }
    let Some(statement) = statement else {
        return true;
    };
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    src.get(first.start_byte()..statement.end_byte())
        .map_or(true, |text| {
            text.contains("@ts-ignore") || text.contains("@ts-expect-error")
        })
}

/// The files of the merge, and what was read from those that matter.
struct World<'f, 's> {
    files: &'f [&'f FileAnalysis<'s>],
    /// Each file's versions. `None`: one of them is unknown.
    modules: HashMap<usize, Option<[Module<'s>; 4]>>,
}

/// A literal of one version for the type of a [`Candidate`].
struct Resolved<'m, 's> {
    literal: &'m Literal<'s>,
    missing: Vec<&'s str>,
}

impl<'s> World<'_, 's> {
    /// Read every version of `file`, once.
    fn read(&mut self, file: usize, home: bool) {
        if self.modules.contains_key(&file) {
            return;
        }
        let read = |f: &FileAnalysis<'s>, v: usize| {
            let src = f.src[v];
            // Also a version without the file.
            if !home && !may_hold(src) {
                return Some(Module::default());
            }
            if !f.tree_ok(v) {
                return None;
            }
            Some(Module::new(&*f.tree(v)?, src))
        };
        let modules = self.files.get(file).and_then(|f| {
            Some([
                read(f, BASE)?,
                read(f, OURS)?,
                read(f, THEIRS)?,
                read(f, MERGED)?,
            ])
        });
        self.modules.insert(file, modules);
    }

    fn module(&self, file: usize, v: usize) -> Option<&Module<'s>> {
        self.modules.get(&file)?.as_ref()?.get(v)
    }

    /// The members of the type of `c` in version `v`.
    fn members(&self, c: &Candidate, v: usize) -> Option<&Members<'s>> {
        let module = self.module(c.home, v)?;
        let decl = module.types.get(c.name)?;
        (module.times_bound(c.name) == 1).then_some(decl.members.as_ref())?
    }

    /// Whether `key` in version `v` of `file` is the type of `c`.
    fn names(&self, file: usize, v: usize, key: &KeyType, c: &Candidate) -> Option<bool> {
        let module = self.module(file, v)?;
        let (KeyType::Local(local) | KeyType::Space(local, _)) = *key;
        if module.times_bound(local) != 1 {
            return None;
        }
        let (source, exported) = match *key {
            KeyType::Local(name) if module.types.contains_key(name) => {
                return Some(file == c.home && name == c.name);
            }
            KeyType::Local(name) => *module.imports.get(name)?,
            KeyType::Space(space, name) => (*module.spaces.get(space)?, name),
        };
        let importer = self.files.get(file)?.path;
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src[v].is_empty() && resolves_to(importer, source, f.path) == Some(true)
        });
        let (home, _) = homes.next()?;
        if homes.next().is_some() {
            return None;
        }
        let decl = self.module(home, v)?.types.get(exported)?;
        Some(home == c.home && exported == c.name && decl.exported)
    }

    /// The readable literals in version `v` of `file` for the type of `c`.
    fn literals(&self, file: usize, v: usize, c: &Candidate) -> Option<Vec<Resolved<'_, 's>>> {
        let module = self.module(file, v)?;
        if module.literals.is_empty() {
            return Some(Vec::new());
        }
        let own_record = module.times_bound("Record") > 0;
        let Some(members) = self.members(c, v) else {
            return Some(Vec::new());
        };
        let found = module.literals.iter().filter_map(|literal| {
            if literal.record && own_record {
                return None;
            }
            if self.names(file, v, &literal.key, c) != Some(true) {
                return None;
            }
            let missing = members.missing(&literal.keys)?;
            Some(Resolved { literal, missing })
        });
        Some(found.collect())
    }

    fn report(&self, c: &Candidate, out: &mut Vec<Finding>) {
        let (x, y) = (c.side.version(), c.side.other().version());
        let [Some(base), Some(with), Some(without), Some(merged)] =
            [BASE, x, y, MERGED].map(|v| self.members(c, v))
        else {
            return;
        };
        let is_enum = matches!(merged, Members::Enum(_));
        if [base, with, without]
            .iter()
            .any(|m| matches!(m, Members::Enum(_)) != is_enum)
        {
            return;
        }
        let (with, base, without) = (with.names(), base.names(), without.names());
        let mut added = merged.names();
        added.retain(|m| with.contains(m) && !base.contains(m) && !without.contains(m));
        if added.is_empty() {
            return;
        }
        for &file in &c.users {
            let [Some(base), Some(ours), Some(theirs), Some(merged)] =
                [BASE, OURS, THEIRS, MERGED].map(|v| self.literals(file, v, c))
            else {
                continue;
            };
            // Broken before the merge.
            let mut inputs = base.iter().chain(&ours).chain(&theirs);
            if inputs.any(|l| !l.missing.is_empty()) {
                continue;
            }
            let other = if y == OURS { &ours } else { &theirs };
            for Resolved { literal, missing } in &merged {
                let count = |all: &[Resolved]| {
                    let same = |l: &&Resolved| {
                        l.literal.owner == literal.owner && l.literal.keys == literal.keys
                    };
                    all.iter().filter(same).count()
                };
                if missing.is_empty()
                    || literal.silenced
                    || !missing.iter().all(|m| added.contains(m))
                    || count(other) <= count(&base)
                {
                    continue;
                }
                out.push(Finding {
                    path: self
                        .files
                        .get(file)
                        .and_then(|f| f.path)
                        .map(str::to_string),
                    kind: FindingKind::MissingField,
                    symbol: c.name.to_string(),
                    side: Some(c.side),
                    message: message(c, is_enum, missing, literal.ty),
                });
            }
        }
    }
}

fn message(c: &Candidate, is_enum: bool, missing: &[&str], ty: &str) -> String {
    let names: Vec<String> = missing
        .iter()
        .map(|m| match is_enum {
            true => format!("`{}.{m}`", c.name),
            false => format!("`\"{m}\"`"),
        })
        .collect();
    let to = match is_enum {
        true => String::new(),
        false => format!(" to `{}`", c.name),
    };
    let ty: Vec<&str> = ty.split_whitespace().collect();
    format!(
        "{} added {}{to}, but {} added a `{}` without {}",
        c.side.name(),
        names.join(", "),
        c.side.other().name(),
        ty.join(" "),
        if missing.len() == 1 { "it" } else { "them" }
    )
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// The findings, and the most source bytes parsed again at once, with every
    /// syntax tree dropped: 0 means the check read no tree.
    fn run_dropped(files: &[(&str, [&str; 4])]) -> (usize, usize) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .map(|(path, [base, ours, theirs, merged])| {
                let versions = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&versions, false).expect("parses")
            })
            .collect();
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| run(&files, &[], &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn finds_mapped_types_in_text() {
        for text in [
            "{ [k in E]: 1 }",
            "{[ K_1\n in\tE]: 1}",
            "a[0]; [$ in é]",
            "[[k in E]",
        ] {
            assert!(has_mapped(text), "{text}");
        }
        for text in [
            "",
            "[",
            "[k",
            "[k in",
            "[ in E]",
            "[k: string]",
            "[kin E]",
            "[k into E]",
            "k in E",
        ] {
            assert!(!has_mapped(text), "{text}");
        }
    }

    #[test]
    fn reads_no_tree_without_both_changes() {
        let e = "export enum E {\n  A = 'a',\n}\n";
        let e2 = "export enum E {\n  A = 'a',\n  B = 'b',\n}\n";
        let l = "import { E } from './e';\nexport const L: Record<E, string> = { [E.A]: 'x' };\n";
        let other = "export function f() {\n  return 1;\n}\n";
        let edited = format!("{l}{other}");
        let iface = "export interface I {\n  a: string;\n}\n";
        let iface2 = "export interface I {\n  a: string;\n  b: 'c';\n}\n";

        let (found, bytes) = run_dropped(&[("e.ts", [e, e2, e, e2]), ("b.ts", ["", "", l, l])]);
        assert_eq!(found, 1);
        assert!(bytes > 0, "the counter must see a tree that is read");

        for l in [
            "import { E } from './e';\nexport const L: { [k in E]: string } = { [E.A]: 'x' };\n",
            "import * as e from './e';\nexport const L: Record<e.E, string> = { [e.E.A]: 'x' };\n",
        ] {
            let edited = format!("{l}{other}");
            let (found, bytes) = run_dropped(&[("e.ts", [e, e2, e, e2]), ("b.ts", ["", "", l, l])]);
            assert_eq!(found, 1, "{l}");
            assert!(bytes > 0, "{l}");
            for (name, files) in [
                (
                    "no enum change",
                    [("e.ts", [e; 4]), ("b.ts", ["", "", l, l])],
                ),
                (
                    "literal unchanged",
                    [("e.ts", [e, e2, e, e2]), ("b.ts", [l; 4])],
                ),
                (
                    "one side changed both",
                    [("e.ts", [e, e2, e, e2]), ("b.ts", [l, &edited, l, &edited])],
                ),
            ] {
                assert_eq!(run_dropped(&files), (0, 0), "{name}\n{l}");
            }
        }

        for (name, files) in [
            (
                "no enum change",
                [("e.ts", [e; 4]), ("b.ts", ["", "", l, l])],
            ),
            (
                "no change beside a Record",
                [("e.ts", [e, e2, e, e2]), ("b.ts", [l; 4])],
            ),
            (
                "one side changed both",
                [("e.ts", [e, e2, e, e2]), ("b.ts", [l, &edited, l, &edited])],
            ),
            (
                "another type",
                [
                    ("e.ts", [iface, iface2, iface, iface2]),
                    ("b.ts", ["", "", l, l]),
                ],
            ),
        ] {
            assert_eq!(run_dropped(&files), (0, 0), "{name}");
        }
    }
}
