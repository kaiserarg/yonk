//! A [`FindingKind::BrokenReference`]: one side renames or removes the property
//! `a` of a TypeScript interface or object type `K`, the other adds a
//! `Pick<K, "a">`. Git merges both clean, but the result no longer compiles, as
//! the keys of a `Pick` must exist (bead yonk-1lp83.212). `Omit` takes any key.
//! The same goes for a variable whose written type is exactly `keyof K` and
//! whose value is a plain string: `const key: keyof K = "a"` (bead
//! yonk-1lp83.345).
//!
//! `K` must be a top-level interface or alias of an object type, in the file of
//! the use or in another file of the merge that exports it where it declares
//! it, imported through a relative path by name (`K`) or in a namespace import
//! (`ns.K`). The keys of a `Pick` must be a plain string or a union of plain
//! strings.
//!
//! A finding here can make the merge driver refuse a clean merge, so every
//! doubt means no finding:
//!
//! - Every version of `K` lists all its properties: no `extends`, index
//!   signature, mapped type, type parameter, or name that is computed, a number
//!   or escaped.
//! - `K` is the only thing of its name in its file, which is a module (the
//!   declarations of a script merge with global ones), and no file of the
//!   merge that names it has a `declare module`, `global` or `namespace`.
//! - The local name of `K` is bound once in the file of the use, and `Pick` is
//!   not bound there if the use is one. The import fits one file only: no
//!   unchanged file wins over an index file ([`before_index`]).
//! - The file had no use of `K` with a missing key in any input version, and
//!   the side that added this one names the key more often than base does.
//! - The use is in no conditional type, `declare` or namespace, no
//!   `@ts-ignore` or the like may cover it, and its file is no `.d.ts`, which
//!   `skipLibCheck` leaves unchecked.
//!
//! Still missed: a `K` with any `extends` or an intersection, a generic `K<T>`,
//! a class, a type imported through a barrel, `export { K }`, a default import
//! or a path alias, one in a script, a use in a `declare` or a namespace,
//! keys behind an alias (`Pick<K, Keys>`), a `K` in a file the merge did not
//! change, and a property of a type written on one line whose name the same
//! change adds elsewhere in that type, also as part of a name like `"a-2"`.
//! Of `keyof K`: one in a wider, narrower or parenthesized type or behind an
//! alias, one on a parameter, class field, property or return type, a later
//! assignment to the variable, and a value that is no plain string, such as a
//! template, a cast or a `satisfies`.
//!
//! No syntax tree is read before the entities and texts show that one side may
//! have taken a property from a type and the other side changed a file that
//! names it and `Pick` or `keyof`; those of the using files only when a
//! property is gone.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    mentions, node_field, plain_string, walk, FileAnalysis, Finding, FindingKind, MergeSide,
    RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    all: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = all
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    if !files.iter().any(|f| may_use(f.src[MERGED])) {
        return;
    }
    let mut world = World {
        files: &files,
        modules: HashMap::new(),
    };
    let mut found = Vec::new();
    for (home, f) in files.iter().enumerate() {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for name in shrunk_types(f, side.version()) {
                let users = users(&files, name, side.other().version());
                if !users.is_empty() && !augmented(&files, opaque, name) {
                    let candidate = Candidate {
                        home,
                        name,
                        side,
                        users,
                    };
                    world.report(&candidate, &mut found);
                }
            }
        }
    }
    if !found.is_empty() {
        out.extend(not_shadowed(all, repo, found));
    }
}

/// Whether `text` may hold a [`Use`].
fn may_use(text: &str) -> bool {
    mentions(text, "Pick") || mentions(text, "keyof")
}

/// A type that `side` may have taken a property from.
struct Candidate<'s> {
    /// The index of its file.
    home: usize,
    name: &'s str,
    side: MergeSide,
    /// The files the other side changed that may hold a [`Use`] of it.
    users: Vec<usize>,
}

/// The interfaces and type aliases of `f` that version `x` may have taken a
/// property from, by their entities alone.
fn shrunk_types<'s>(f: &'s FileAnalysis, x: usize) -> BTreeSet<&'s str> {
    let mut out = BTreeSet::new();
    if f.src[BASE] == f.src[x] {
        return out;
    }
    let types = |v: usize| {
        let mut types: HashMap<&'s str, (EntityKind, &'s str)> = HashMap::new();
        for e in f.entities[v].iter() {
            if matches!(e.kind, EntityKind::Type | EntityKind::Class) {
                let text = f.src[v].get(e.span.clone()).unwrap_or("");
                types.insert(e.name.as_str(), (e.kind, text));
            }
        }
        types
    };
    let (before, after) = (types(BASE), types(x));
    // The parser splits a type with one member per line, unless it is empty.
    let members: HashSet<&str> = f.entities[x]
        .iter()
        .filter(|e| e.kind == EntityKind::Method)
        .map(|e| e.name.as_str())
        .collect();
    let gone: HashSet<&str> = f.entities[BASE]
        .iter()
        .filter(|e| e.kind == EntityKind::Method && !members.contains(e.name.as_str()))
        .filter_map(|e| Some(e.name.split_once('.')?.0))
        .collect();
    for (name, (kind, text)) in before {
        let Some((kind_after, text_after)) = after.get(name) else {
            continue;
        };
        if !declares(text, "interface", name) && !declares(text, "type", name) {
            continue;
        }
        let shrunk = match (kind, kind_after) {
            (EntityKind::Class, EntityKind::Class) => gone.contains(name),
            (EntityKind::Type, EntityKind::Type) => loses_word(text, text_after),
            _ => true,
        };
        if shrunk {
            out.insert(name);
        }
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether some word is in `after` fewer times than in `before`.
fn loses_word(before: &str, after: &str) -> bool {
    if before == after {
        return false;
    }
    let words = |text| str::split(text, |c| !is_word(c)).filter(|w| !w.is_empty());
    let mut left: HashMap<&str, usize> = HashMap::new();
    for word in words(after) {
        *left.entry(word).or_default() += 1;
    }
    words(before).any(|word| match left.get_mut(word) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    })
}

/// Whether `text` seems to declare `name` with `keyword`.
fn declares(text: &str, keyword: &str, name: &str) -> bool {
    text.split(keyword).skip(1).any(|rest| {
        rest.starts_with(char::is_whitespace)
            && rest
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|after| !after.starts_with(is_word))
    })
}

/// The files that version `y` changed and whose merged text may hold a [`Use`]
/// of the type `name`.
fn users(files: &[&FileAnalysis], name: &str, y: usize) -> Vec<usize> {
    let declarations = |path: &str| {
        [".d.ts", ".d.mts", ".d.cts"]
            .iter()
            .any(|e| path.ends_with(e))
    };
    files
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            let merged = f.src[MERGED];
            f.src[y] != f.src[BASE]
                && !f.path.is_some_and(declarations)
                && may_use(merged)
                && mentions(merged, name)
                && !merged.contains("@ts-nocheck")
        })
        .map(|(i, _)| i)
        .collect()
}

/// Whether a file that names `name` has a `declare module` or the like, which
/// may add to the type.
fn augmented(files: &[&FileAnalysis], opaque: &[&str], name: &str) -> bool {
    let texts = files.iter().flat_map(|f| f.src);
    texts.chain(opaque.iter().copied()).any(|text| {
        text.split("declare").skip(1).any(|rest| {
            let rest = rest.trim_start();
            ["module", "global", "namespace"]
                .iter()
                .any(|w| rest.starts_with(w))
        }) && mentions(text, name)
    })
}

/// The first type argument of a `Pick`, or the operand of a `keyof`.
enum TypeName<'s> {
    /// `K`.
    Local(&'s str),
    /// `ns.K`: the local name `ns` and the name in that module.
    Space(&'s str, &'s str),
}

/// A `Pick<K, "a" | "b">`, all of its keys readable, or a variable
/// `key: keyof K = "a"`.
struct Use<'s> {
    of: TypeName<'s>,
    keys: BTreeSet<&'s str>,
    /// As written.
    text: &'s str,
    /// It may give no type error here.
    silenced: bool,
    /// It is a `Pick`, which the file may bind itself.
    pick: bool,
}

/// A top-level interface or type alias.
struct TypeDecl<'s> {
    /// Exported by its own statement, by name.
    exported: bool,
    /// The names of its properties. `None`: there may be others.
    members: Option<BTreeSet<&'s str>>,
}

/// What this check needs from one version of a file. It borrows only the
/// source text, so that one syntax tree at a time is held.
#[derive(Default)]
struct Module<'s> {
    /// It has an import or an export.
    is_module: bool,
    /// How often each name is bound anywhere in the file.
    bound: HashMap<&'s str, usize>,
    types: HashMap<&'s str, TypeDecl<'s>>,
    /// The module and the name there of each named import, by local name.
    imports: HashMap<&'s str, (&'s str, &'s str)>,
    /// The module of each namespace import, by local name.
    spaces: HashMap<&'s str, &'s str>,
    uses: Vec<Use<'s>>,
}

impl<'s> Module<'s> {
    fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Module::default();
        walk(tree, |node| {
            for name in bound_names(node, src) {
                *out.bound.entry(name).or_default() += 1;
            }
            match node.kind() {
                "import_statement" | "export_statement" => {
                    out.is_module |= node.parent().is_some_and(|p| p.kind() == "program");
                }
                "interface_declaration" | "type_alias_declaration" => out.add_type(node, src),
                "import_specifier" => out.add_import(node, src),
                "namespace_import" => out.add_space(node, src),
                "generic_type" => out.uses.extend(pick(node, src)),
                "variable_declarator" => out.uses.extend(key_variable(node, src)),
                _ => {}
            }
        });
        out
    }

    fn add_type(&mut self, node: Node, src: &'s str) {
        let Some(parent) = node.parent() else {
            return;
        };
        let statement = parent.kind() == "export_statement";
        let top = match statement {
            true => parent.parent().is_some_and(|p| p.kind() == "program"),
            false => parent.kind() == "program",
        };
        let Some(name) = node_field(node, "name", src).filter(|_| top) else {
            return;
        };
        let mut cursor = parent.walk();
        let default = parent.children(&mut cursor).any(|n| n.kind() == "default");
        let decl = TypeDecl {
            exported: statement && !default,
            members: members(node, src),
        };
        self.types.insert(name, decl);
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

/// The names of the properties of an interface or object type alias. `None`
/// when it may have others.
fn members<'s>(node: Node, src: &'s str) -> Option<BTreeSet<&'s str>> {
    if node.child_by_field_name("type_parameters").is_some()
        || children(node)
            .iter()
            .any(|n| n.kind() == "extends_type_clause")
    {
        return None;
    }
    let body = match node.kind() {
        "interface_declaration" => node.child_by_field_name("body")?,
        _ => node
            .child_by_field_name("value")
            .filter(|v| v.kind() == "object_type")?,
    };
    let mut out = BTreeSet::new();
    for member in children(body) {
        match member.kind() {
            "property_signature" | "method_signature" => {
                let name = member.child_by_field_name("name")?;
                out.insert(match name.kind() {
                    "property_identifier" => {
                        src.get(name.byte_range()).filter(|n| !n.contains('\\'))?
                    }
                    "string" => plain_string(name, src)?,
                    _ => return None,
                });
            }
            "call_signature" | "construct_signature" => {}
            _ => return None,
        }
    }
    Some(out)
}

/// The type named at `node`: `K` or `ns.K`.
fn type_name<'s>(node: Node, src: &'s str) -> Option<TypeName<'s>> {
    match node.kind() {
        "type_identifier" => src.get(node.byte_range()).map(TypeName::Local),
        "nested_type_identifier" => {
            let space = node.child_by_field_name("module")?;
            if space.kind() != "identifier" {
                return None;
            }
            let name = node_field(node, "name", src)?;
            Some(TypeName::Space(src.get(space.byte_range())?, name))
        }
        _ => None,
    }
}

/// The `Pick` at `node`, a generic type: `None` for another type and when a
/// key is no plain string.
fn pick<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    if node_field(node, "name", src) != Some("Pick") {
        return None;
    }
    let arguments = children(node.child_by_field_name("type_arguments")?);
    let [of, keys_node] = arguments.as_slice() else {
        return None;
    };
    let mut keys = BTreeSet::new();
    let mut stack = vec![*keys_node];
    while let Some(key) = stack.pop() {
        match key.kind() {
            "union_type" => stack.extend(children(key)),
            "literal_type" => {
                keys.insert(plain_string(*children(key).first()?, src)?);
            }
            _ => return None,
        }
    }
    Some(Use {
        of: type_name(*of, src)?,
        keys,
        text: src.get(node.byte_range())?,
        silenced: silenced(node, src),
        pick: true,
    })
}

/// The variable at `node`, a declarator, if its written type is exactly
/// `keyof K` and its value a plain string.
fn key_variable<'s>(node: Node, src: &'s str) -> Option<Use<'s>> {
    let annotation = node.child_by_field_name("type")?;
    let query = only_child(annotation).filter(|n| n.kind() == "index_type_query")?;
    let key = plain_string(node.child_by_field_name("value")?, src)?;
    Some(Use {
        of: type_name(only_child(query)?, src)?,
        keys: BTreeSet::from([key]),
        text: src.get(node.byte_range())?,
        silenced: silenced(node, src),
        pick: false,
    })
}

/// The one named child of `node` that is no comment.
fn only_child(node: Node) -> Option<Node> {
    match children(node).as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// Whether the use at `site` may give no error: it is in a conditional type, a
/// namespace or a `declare`, or a comment in its statement or right above a
/// node around it turns errors off.
fn silenced(site: Node, src: &str) -> bool {
    let off = |start: usize, end: usize| {
        src.get(start..end).map_or(true, |text| {
            text.contains("@ts-ignore") || text.contains("@ts-expect-error")
        })
    };
    let mut in_statement = false;
    let mut node = site;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "conditional_type" | "internal_module" | "module" | "ambient_declaration" => {
                return true;
            }
            "program" | "statement_block" | "class_body" if !in_statement => {
                in_statement = true;
                if off(node.start_byte(), node.end_byte()) {
                    return true;
                }
            }
            _ => {}
        }
        let mut first = node;
        while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
            first = comment;
        }
        if off(first.start_byte(), node.start_byte()) {
            return true;
        }
        node = parent;
    }
    !in_statement
}

/// The files of the merge, and what was read from those that matter.
struct World<'f, 's> {
    files: &'f [&'f FileAnalysis<'s>],
    /// Each file's versions. `None`: one of them is unknown.
    modules: HashMap<usize, Option<[Module<'s>; 4]>>,
}

impl<'s> World<'_, 's> {
    /// Read every version of `file`, once.
    fn read(&mut self, file: usize) {
        if self.modules.contains_key(&file) {
            return;
        }
        let read = |f: &FileAnalysis<'s>, v: usize| {
            let src = f.src[v];
            if src.is_empty() {
                return Some(Module::default()); // No such file.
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

    /// The properties of the type of `c` in version `v`.
    fn members(&self, c: &Candidate, v: usize) -> Option<&BTreeSet<&'s str>> {
        let module = self.module(c.home, v)?;
        if !module.is_module || module.times_bound(c.name) != 1 {
            return None;
        }
        module.types.get(c.name)?.members.as_ref()
    }

    /// If `of` in version `v` of `file` is the type of `c`: the import it comes
    /// through, `Some(None)` in the type's own file.
    fn names(
        &self,
        file: usize,
        v: usize,
        of: &TypeName<'s>,
        c: &Candidate,
    ) -> Option<Option<&'s str>> {
        let module = self.module(file, v)?;
        let (TypeName::Local(local) | TypeName::Space(local, _)) = *of;
        if module.times_bound(local) != 1 {
            return None;
        }
        let (source, exported) = match *of {
            TypeName::Local(name) if module.types.contains_key(name) => {
                return (file == c.home && name == c.name).then_some(None);
            }
            TypeName::Local(name) => *module.imports.get(name)?,
            TypeName::Space(space, name) => (*module.spaces.get(space)?, name),
        };
        let importer = self.files.get(file)?.path;
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src[v].is_empty() && resolves_to(importer, source, f.path) == Some(true)
        });
        let (home, _) = homes.next()?;
        if homes.next().is_some() || home != c.home || exported != c.name {
            return None;
        }
        let decl = self.module(home, v)?.types.get(exported)?;
        decl.exported.then_some(Some(source))
    }

    /// The readable uses in version `v` of `file` of the type of `c`, each with
    /// the import the type comes through. `None`: the file is unknown.
    fn uses(&self, file: usize, v: usize, c: &Candidate) -> Option<Vec<Resolved<'_, 's>>> {
        let module = self.module(file, v)?;
        let own_pick = module.times_bound("Pick") > 0;
        let found = module
            .uses
            .iter()
            .filter(|u| !(u.pick && own_pick))
            .filter_map(|u| Some((u, self.names(file, v, &u.of, c)?)));
        Some(found.collect())
    }

    /// Add the findings for `c`, each with the paths of which none may exist.
    fn report(&mut self, c: &Candidate, found: &mut Vec<(Finding, BTreeSet<String>)>) {
        self.read(c.home);
        let (x, y) = (c.side.version(), c.side.other().version());
        let lost = self.lost(c);
        if lost.is_empty() {
            return;
        }
        for &file in &c.users {
            self.read(file);
            let Some(path) = self.files.get(file).map(|f| f.path) else {
                continue;
            };
            let [Some(base), Some(removing), Some(adding), Some(merged)] =
                [BASE, x, y, MERGED].map(|v| self.uses(file, v, c))
            else {
                continue;
            };
            // Broken before the merge.
            let broken = [(BASE, &base), (x, &removing), (y, &adding)];
            if broken
                .iter()
                .any(|(v, uses)| uses.iter().any(|(u, _)| !self.lacks(c, *v, u).is_empty()))
            {
                continue;
            }
            let count = |uses: &[Resolved], key: &str| {
                uses.iter().filter(|(u, _)| u.keys.contains(key)).count()
            };
            let mut reported = BTreeSet::new();
            for (u, source) in &merged {
                let lacks = self.lacks(c, MERGED, u);
                if u.silenced
                    || !lacks
                        .iter()
                        .all(|k| lost.contains(k) && count(&adding, k) > count(&base, k))
                {
                    continue;
                }
                let home = self.files.get(c.home).and_then(|f| f.path);
                for key in lacks {
                    if !reported.insert(key) {
                        continue;
                    }
                    let finding = Finding {
                        path: path.map(str::to_string),
                        kind: FindingKind::BrokenReference,
                        symbol: key.to_string(),
                        side: Some(c.side),
                        message: message(c, key, u.text),
                    };
                    let winners = source.map(|source| before_index(path, source, home));
                    found.push((finding, winners.into_iter().flatten().collect()));
                }
            }
        }
    }

    /// The properties the side of `c` took from its type and the merge lacks.
    fn lost(&self, c: &Candidate) -> BTreeSet<&'s str> {
        let (x, y) = (c.side.version(), c.side.other().version());
        let [Some(base), Some(removing), Some(adding), Some(merged)] =
            [BASE, x, y, MERGED].map(|v| self.members(c, v))
        else {
            return BTreeSet::new();
        };
        let gone =
            |k: &&&str| adding.contains(*k) && !removing.contains(*k) && !merged.contains(*k);
        base.iter().filter(gone).copied().collect()
    }

    /// The keys of `u` that the type of `c` lacks in version `v`.
    fn lacks(&self, c: &Candidate, v: usize, u: &Use<'s>) -> Vec<&'s str> {
        let Some(members) = self.members(c, v) else {
            return Vec::new();
        };
        u.keys.difference(members).copied().collect()
    }
}

/// A use of the type of a [`Candidate`], with the import that type comes
/// through (`None` in its own file).
type Resolved<'m, 's> = (&'m Use<'s>, Option<&'s str>);

fn message(c: &Candidate, key: &str, text: &str) -> String {
    let text: Vec<&str> = text.split_whitespace().collect();
    format!(
        "{} renamed or removed the property `{key}` of `{}`, but {} added a `{}`",
        c.side.name(),
        c.name,
        c.side.other().name(),
        text.join(" ")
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
        let bytes = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn finds_lost_words() {
        for (before, after, want) in [
            ("{ a: number }", "{ a: number }", false),
            ("{ a: number }", "{ a?: number; b: number }", false),
            ("{ a: number }", "{ a2: number }", true),
            ("{ a: number; b: a }", "{ b: a; c: number }", true),
            ("{ é: number }", "{ e: number }", true),
            ("", "a", false),
        ] {
            assert_eq!(loses_word(before, after), want, "{before} to {after}");
        }
    }

    #[test]
    fn reads_no_tree_without_both_changes() {
        for line in [
            "export type P = Pick<K, 'a'>",
            "export const key: keyof K = 'a'",
        ] {
            reads_no_tree_without_both(line);
        }
    }

    /// `line`: the use that the other side adds.
    fn reads_no_tree_without_both(line: &str) {
        let u0 = "import { K } from './a'\nexport type Z = K\n";
        let u = &format!("{u0}{line}\n");
        let edited = format!("{u}export type Q = K\n");
        let lines = |members: &str| format!("export interface K {{\n{members}}}\n");
        for [k, renamed, added] in [
            [
                "export interface K { a: number; b: number }\n".to_string(),
                "export interface K { a2: number; b: number }\n".to_string(),
                "export interface K { a: number; b: number; c: number }\n".to_string(),
            ],
            [
                lines("  a: number\n  b: number\n"),
                lines("  a2: number\n  b: number\n"),
                lines("  a: number\n  b: number\n  c: number\n"),
            ],
        ] {
            let (k, renamed, added) = (k.as_str(), renamed.as_str(), added.as_str());
            let used = ("b.ts", [u0, u0, u, u]);
            let (found, bytes) = run_dropped(&[("a.ts", [k, renamed, k, renamed]), used]);
            assert_eq!(found, 1, "{line}\n{k}");
            assert!(bytes > 0, "the counter must see a tree that is read");
            for (name, files) in [
                ("no type change", [("a.ts", [k; 4]), used]),
                (
                    "only an added property",
                    [("a.ts", [k, added, k, added]), used],
                ),
                (
                    "user unchanged",
                    [("a.ts", [k, renamed, k, renamed]), ("b.ts", [u; 4])],
                ),
                (
                    "no use",
                    [
                        ("a.ts", [k, renamed, k, renamed]),
                        ("b.ts", ["", "", u0, u0]),
                    ],
                ),
                (
                    "one side changed both",
                    [
                        ("a.ts", [k, renamed, k, renamed]),
                        ("b.ts", [u, &edited, u, &edited]),
                    ],
                ),
            ] {
                assert_eq!(run_dropped(&files), (0, 0), "{name}\n{line}\n{k}");
            }
        }
    }
}
