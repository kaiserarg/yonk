//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! member to a TypeScript interface, the other adds a class (or an
//! `implements` clause) that lacks it. Git merges both clean, but the class no
//! longer implements the interface (bead yonk-gnoo9).
//!
//! The class, the interface and all their bases must be top-level declarations
//! in files of the merge. An imported name is followed one step, through a
//! relative import to the one file of the merge it names, when that file
//! declares and exports it (bead yonk-0irnk). A re-export, a namespace import,
//! a package, a path alias and a file outside the merge are unknown. So is a
//! name declared twice (merged declarations), in two script files (which share
//! one global scope) or inside a `declare module` or `declare global`, an
//! index signature and a computed key. Anything unknown gives no finding,
//! since the merge driver turns a clean merge with such a finding into a
//! conflict.
//!
//! A re-export can rename, so a class that lists an unknown import may already
//! implement any interface of another file. A file that does not parse may add
//! to any declaration once it seems to hold a `declare module` or
//! `declare global` with an interface.
//!
//! Known limit: only files of the merge are seen, so `./i` is taken for
//! `i/index.ts` there even when an unchanged `i.ts` outside it is what the
//! import really names.

use super::keys_ecma::resolves_to;
use super::{
    plain_string, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use tree_sitter::{Node, Tree};

/// Members every object has, so no class lacks them.
const OBJECT_MEMBERS: [&str; 7] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// A top-level declaration: the index of its file in [`World::files`] and its
/// name there.
type Id<'s> = (usize, &'s str);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .filter(|f| f.trees.iter().all(Option::is_some))
        .collect();
    let any = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    // The merge took one side whole. A single file often equals one side: the
    // interface's file when only the other side touched the class.
    let same = |v: usize| files.iter().all(|f| f.src[v] == f.src[MERGED]);
    if !any("implements") || !any("interface") || [BASE, OURS, THEIRS].into_iter().any(same) {
        return;
    }
    let merged = World::new(&files, MERGED);
    let mut candidates = candidates(&merged);
    candidates.retain(|c| !opaque.iter().any(|text| may_declare(text, c)));
    if candidates.is_empty() {
        return;
    }
    let inputs = [BASE, OURS, THEIRS].map(|v| World::new(&files, v));
    for Candidate {
        class,
        iface,
        lacks,
    } in candidates
    {
        if inputs.iter().any(|v| v.broken_elsewhere(iface, &merged)) {
            continue;
        }
        let [Some(in_base), Some(in_ours), Some(in_theirs)] =
            inputs.each_ref().map(|v| v.required(iface))
        else {
            continue;
        };
        let path = |id: Id| files.get(id.0).and_then(|f| f.path);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (added, other) = match side {
                MergeSide::Ours => (&in_ours, &in_theirs),
                MergeSide::Theirs => (&in_theirs, &in_ours),
            };
            let members: Vec<&str> = lacks
                .iter()
                .copied()
                .filter(|m| requires(added, m) && !requires(other, m) && !requires(&in_base, m))
                .filter(|m| {
                    inputs
                        .iter()
                        .all(|v| v.lacks(class, iface, m) == Some(false))
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            let elsewhere = path(iface).filter(|_| iface.0 != class.0);
            out.push(Finding {
                path: path(class).map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: iface.1.to_string(),
                side: Some(side),
                message: message(class.1, iface.1, elsewhere, side, &members),
            });
        }
    }
}

/// Whether `text`, a file that could not be analyzed, may declare (or add to)
/// the class or the interface of `candidate`, or add to one of their bases.
fn may_declare(text: &str, candidate: &Candidate) -> bool {
    // `declare module` and `declare global` reach any declaration.
    let has = |word: &str| text.contains(word);
    if has("interface") && has("declare") && (has("module") || has("global")) {
        return true;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    [candidate.class.1, candidate.iface.1].iter().any(|name| {
        ["interface", "class"].iter().any(|keyword| {
            text.split(&format!("{keyword} {name}"))
                .skip(1)
                .any(|rest| !rest.starts_with(word))
        })
    })
}

fn requires(of: &BTreeMap<&str, bool>, member: &str) -> bool {
    of.get(member) == Some(&true)
}

/// `file` is the interface's when it is not the class's own.
fn message(
    class: &str,
    iface: &str,
    file: Option<&str>,
    side: MergeSide,
    members: &[&str],
) -> String {
    let (noun, it) = match members {
        [_] => ("member", "it"),
        _ => ("members", "them"),
    };
    let names: Vec<String> = members.iter().map(|m| format!("`{m}`")).collect();
    let file = file.map(|f| format!(" ({f})")).unwrap_or_default();
    format!(
        "{} added required {noun} {} to `{iface}`{file}, but class `{class}`, which implements \
         it, lacks {it} in the merge",
        side.name(),
        names.join(", ")
    )
}

/// A class of the merge that lacks required members of an interface it
/// implements.
struct Candidate<'s> {
    class: Id<'s>,
    iface: Id<'s>,
    lacks: Vec<&'s str>,
}

/// The candidates among the top-level classes of the merge, by file and in
/// source order.
fn candidates<'s>(merged: &World<'_, 's>) -> Vec<Candidate<'s>> {
    let mut out = Vec::new();
    for (file, decls) in merged.files.iter().enumerate() {
        if decls.src.contains("implements") && !decls.src.contains("@ts-nocheck") {
            file_candidates(merged, file, decls, &mut out);
        }
    }
    out
}

fn file_candidates<'s>(
    merged: &World<'_, 's>,
    file: usize,
    decls: &Decls<'_, 's>,
    out: &mut Vec<Candidate<'s>>,
) {
    for statement in children(decls.tree.root_node()) {
        let node = match statement.kind() {
            "export_statement" => match statement.child_by_field_name("declaration") {
                Some(node) => node,
                None => continue,
            },
            _ => statement,
        };
        if node.kind() != "class_declaration" {
            continue;
        }
        let Some(name) = decls.name(node) else {
            continue;
        };
        let class = (file, name);
        let mut seen = HashSet::new();
        let ifaces: Vec<Id> = merged
            .implemented(file, node)
            .into_iter()
            .filter_map(|listed| listed.id)
            .filter(|id| seen.insert(*id))
            .collect();
        if ifaces.is_empty() || silenced(statement, node, decls.src) {
            continue;
        }
        // Unknown when `class` is declared twice.
        let Some(members) = merged.members(class) else {
            continue;
        };
        for iface in ifaces {
            let Some(required) = merged.required(iface) else {
                continue;
            };
            let lacks: Vec<&str> = required
                .into_iter()
                .filter(|(m, required)| {
                    *required && !members.contains(m) && !OBJECT_MEMBERS.contains(m)
                })
                .map(|(m, _)| m)
                .collect();
            if !lacks.is_empty() {
                out.push(Candidate {
                    class,
                    iface,
                    lacks,
                });
            }
        }
    }
}

/// Whether a comment right above `statement`, or in it before the body of
/// `class`, turns off type errors.
fn silenced(statement: Node, class: Node, src: &str) -> bool {
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    let end = class
        .child_by_field_name("body")
        .map_or(class.end_byte(), |body| body.start_byte());
    src.get(first.start_byte()..end).map_or(true, |head| {
        head.contains("@ts-ignore") || head.contains("@ts-expect-error")
    })
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

fn has_child(node: Node, kinds: &[&str]) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| kinds.contains(&c.kind()));
    found
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !is_comment(*n))
        .collect()
}

/// Add `value` for `key`: `None` once it has two different ones.
fn bind<'s, V: PartialEq>(map: &mut HashMap<&'s str, Option<V>>, key: &'s str, value: Option<V>) {
    match map.entry(key) {
        Entry::Occupied(mut known) => {
            if *known.get() != value {
                known.insert(None);
            }
        }
        Entry::Vacant(entry) => {
            entry.insert(value);
        }
    }
}

/// What one version of a file declares, imports and exports.
struct Decls<'t, 's> {
    path: Option<&'t str>,
    src: &'s str,
    tree: &'t Tree,
    /// Its interfaces and classes. `None`: declared more than once, or not a
    /// plain top-level declaration.
    by_name: HashMap<&'s str, Option<Node<'t>>>,
    /// Each imported name with its module and its name there (`default` for a
    /// default import). `None`: a namespace, or bound more than once.
    imports: HashMap<&'s str, Option<(&'s str, &'s str)>>,
    /// The local name of each export, without re-exports. `None`: unknown.
    exports: HashMap<&'s str, Option<&'s str>>,
    /// Names declared in a `declare module` or `declare global`, which may add
    /// to a declaration of another file.
    augmented: HashSet<&'s str>,
    /// Whether it has no top-level import or export, so that its declarations
    /// are global.
    script: bool,
}

/// A type a class lists after `implements`.
struct Listed<'s> {
    /// Its original name, before an import renamed it.
    name: &'s str,
    /// Its declaration, when that is known.
    id: Option<Id<'s>>,
    /// Whether it comes from another file: imported, or written `ns.I`.
    foreign: bool,
}

impl<'t, 's> Decls<'t, 's> {
    fn new(path: Option<&'t str>, tree: &'t Tree, src: &'s str) -> Self {
        let mut decls = Decls {
            path,
            src,
            tree,
            by_name: HashMap::new(),
            imports: HashMap::new(),
            exports: HashMap::new(),
            augmented: HashSet::new(),
            script: true,
        };
        // Without a declaration, nothing here is ever looked up.
        if !src.contains("interface") && !src.contains("class") {
            return decls;
        }
        for statement in children(tree.root_node()) {
            match statement.kind() {
                "import_statement" => decls.add_import(statement),
                "export_statement" => decls.add_export(statement),
                _ => continue,
            }
            decls.script = false;
        }
        let mut module_end = 0;
        walk(tree, |node| {
            let global = node.kind() == "ambient_declaration" && has_child(node, &["global"]);
            if global || node.kind() == "module" {
                module_end = module_end.max(node.end_byte());
            }
            if !matches!(
                node.kind(),
                "interface_declaration" | "class_declaration" | "abstract_class_declaration"
            ) {
                return;
            }
            let Some(name) = decls.name(node) else {
                return;
            };
            if node.start_byte() < module_end {
                decls.augmented.insert(name);
            }
            let mut parent = node.parent();
            if parent.is_some_and(|p| p.kind() == "export_statement") {
                parent = parent.and_then(|p| p.parent());
            }
            let top = parent.is_some_and(|p| p.kind() == "program");
            decls
                .by_name
                .entry(name)
                .and_modify(|known| *known = None)
                .or_insert(top.then_some(node));
        });
        decls
    }

    fn add_import(&mut self, statement: Node) {
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, self.src));
        for clause in children(statement) {
            // `import x = require(..)` binds an unknown name.
            if !matches!(clause.kind(), "import_clause" | "import_require_clause") {
                continue;
            }
            for part in children(clause) {
                match part.kind() {
                    "identifier" => {
                        let from = source.filter(|_| clause.kind() == "import_clause");
                        self.bind_import(self.text(part), from.map(|s| (s, "default")));
                    }
                    "namespace_import" => {
                        for name in children(part) {
                            self.bind_import(self.text(name), None);
                        }
                    }
                    "named_imports" => {
                        for spec in children(part) {
                            let name = self.name(spec);
                            let alias = spec.child_by_field_name("alias");
                            let local = alias.map_or(name, |a| self.text(a));
                            self.bind_import(local, source.zip(name));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn bind_import(&mut self, local: Option<&'s str>, from: Option<(&'s str, &'s str)>) {
        let Some(local) = local else {
            return;
        };
        // Bound twice is unknown, even from one place.
        let from = from.filter(|_| !self.imports.contains_key(local));
        self.imports.insert(local, from);
    }

    fn add_export(&mut self, statement: Node) {
        if statement.child_by_field_name("source").is_some() {
            return;
        }
        let default = has_child(statement, &["default"]);
        if let Some(declaration) = statement.child_by_field_name("declaration") {
            if let Some(name) = self.name(declaration) {
                let exported = if default { "default" } else { name };
                bind(&mut self.exports, exported, Some(name));
            }
        } else if let Some(value) = statement.child_by_field_name("value") {
            let local = (value.kind() == "identifier").then(|| self.text(value));
            bind(&mut self.exports, "default", local.flatten());
        } else if let Some(clause) = child(statement, "export_clause") {
            for spec in children(clause) {
                let name = self.name(spec);
                let alias = spec.child_by_field_name("alias");
                if let Some(exported) = alias.map_or(name, |a| self.text(a)) {
                    bind(&mut self.exports, exported, name);
                }
            }
        }
    }

    fn text(&self, node: Node) -> Option<&'s str> {
        self.src.get(node.byte_range())
    }

    fn name(&self, node: Node) -> Option<&'s str> {
        self.text(node.child_by_field_name("name")?)
    }

    /// Whether `name` is known to be a top-level declaration of this file.
    fn declares(&self, name: &str) -> bool {
        matches!(self.by_name.get(name), Some(Some(_))) && !self.imports.contains_key(name)
    }

    /// The name of the type `node`, `I` or `I<T>`: `None` for any other type.
    fn type_name(&self, node: Node) -> Option<&'s str> {
        let node = type_head(node)?;
        (node.kind() == "type_identifier").then(|| self.text(node))?
    }

    /// The key of the member `node`: `None` when it is computed, a number or
    /// written with an escape.
    fn key(&self, node: Node) -> Option<&'s str> {
        let name = node.child_by_field_name("name")?;
        match name.kind() {
            "property_identifier" | "private_property_identifier" => {
                self.text(name).filter(|t| !t.contains('\\'))
            }
            _ => plain_string(name, self.src),
        }
    }

    /// Add the fields `constructor` declares in its parameters.
    fn parameter_properties(&self, constructor: Node, out: &mut HashSet<&'s str>) -> Option<()> {
        // A field named `constructor` has no parameters.
        let Some(parameters) = constructor.child_by_field_name("parameters") else {
            return Some(());
        };
        let modifiers = ["accessibility_modifier", "override_modifier", "readonly"];
        for parameter in children(parameters) {
            if has_child(parameter, &modifiers) {
                let pattern = parameter.child_by_field_name("pattern")?;
                if pattern.kind() != "identifier" {
                    return None;
                }
                out.insert(self.text(pattern)?);
            }
        }
        Some(())
    }
}

/// The type `node` without its type arguments.
fn type_head(node: Node) -> Option<Node> {
    match node.kind() {
        "generic_type" => node.child_by_field_name("name"),
        _ => Some(node),
    }
}

/// One version of every TypeScript file of the merge.
struct World<'t, 's> {
    files: Vec<Decls<'t, 's>>,
    /// The [`Decls::augmented`] names of all files, and those that several
    /// script files declare.
    augmented: HashSet<&'s str>,
}

impl<'t, 's> World<'t, 's> {
    /// Version `v` of `files`, which all have their trees.
    fn new(files: &[&'t FileAnalysis<'s>], v: usize) -> Self {
        let files: Vec<Decls> = files
            .iter()
            .filter_map(|f| Some(Decls::new(f.path, f.trees[v].as_deref()?, f.src[v])))
            .collect();
        let mut augmented: HashSet<&str> =
            files.iter().flat_map(|f| &f.augmented).copied().collect();
        let mut global = HashSet::new();
        for name in files
            .iter()
            .filter(|f| f.script)
            .flat_map(|f| f.by_name.keys())
        {
            if !global.insert(*name) {
                augmented.insert(name);
            }
        }
        World { files, augmented }
    }

    /// The declaration `name` means in `file`: one there, or one that a file
    /// it is imported from exports. `None` when that is unknown.
    fn resolve(&self, file: usize, name: &str) -> Option<Id<'s>> {
        let importer = self.files.get(file)?;
        let Some(import) = importer.imports.get(name) else {
            let (name, node) = importer.by_name.get_key_value(name)?;
            return node.is_some().then_some((file, *name));
        };
        if importer.by_name.contains_key(name) {
            return None;
        }
        let (source, exported) = (*import)?;
        // Any path `source` names contains this: skip the others cheaply.
        let last = source.rsplit('/').next().unwrap_or_default();
        let part = last.split('.').next().unwrap_or_default();
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src.is_empty()
                && f.path.is_some_and(|p| p.contains(part))
                && resolves_to(importer.path, source, f.path) == Some(true)
        });
        let (home, decls) = homes.next()?;
        if homes.next().is_some() {
            return None;
        }
        let local = (*decls.exports.get(exported)?)?;
        decls.declares(local).then_some((home, local))
    }

    /// The file and the declaration of `id`: `None` when it is unknown.
    fn declaration(&self, id: Id) -> Option<(&Decls<'t, 's>, Node<'t>)> {
        let decls = self.files.get(id.0)?;
        let node = (*decls.by_name.get(id.1)?)?;
        (!self.augmented.contains(id.1)).then_some((decls, node))
    }

    /// The types `class`, declared in `file`, lists after `implements`,
    /// without the unreadable ones.
    fn implemented(&self, file: usize, class: Node) -> Vec<Listed<'s>> {
        let clause = child(class, "class_heritage").and_then(|h| child(h, "implements_clause"));
        let (Some(clause), Some(decls)) = (clause, self.files.get(file)) else {
            return Vec::new();
        };
        children(clause)
            .into_iter()
            .filter_map(|node| {
                let Some(name) = decls.type_name(node) else {
                    // `ns.I`
                    let node = type_head(node)?;
                    let nested = node.kind() == "nested_type_identifier";
                    return Some(Listed {
                        name: nested.then(|| decls.name(node))??,
                        id: None,
                        foreign: true,
                    });
                };
                let import = decls.imports.get(name);
                Some(Listed {
                    name: match import {
                        Some(Some((_, exported))) => exported,
                        _ => name,
                    },
                    id: self.resolve(file, name),
                    foreign: import.is_some(),
                })
            })
            .collect()
    }

    /// Whether `class`, declared in `file`, lists `iface`. `None` when an
    /// unknown type it lists may be `iface`.
    fn implements(&self, file: usize, class: Node, iface: Id) -> Option<bool> {
        let listed = self.implemented(file, class);
        if listed.iter().any(|l| l.id == Some(iface)) {
            return Some(true);
        }
        // An alias in a re-export hides the name of an interface elsewhere.
        let maybe = |l: &Listed| {
            l.id.is_none()
                && (l.name == iface.1 || l.name == "default" || (l.foreign && iface.0 != file))
        };
        (!listed.iter().any(maybe)).then_some(false)
    }

    /// The members of interface `id` and its bases, each with whether it is
    /// required. `None` when any of them is unknown.
    fn required(&self, id: Id<'s>) -> Option<BTreeMap<&'s str, bool>> {
        let mut out = BTreeMap::new();
        let mut seen = HashSet::from([id]);
        let mut queue = VecDeque::from([id]);
        while let Some(id) = queue.pop_front() {
            let (decls, node) = self.declaration(id)?;
            if node.kind() != "interface_declaration" {
                return None;
            }
            for member in children(node.child_by_field_name("body")?) {
                if !matches!(member.kind(), "property_signature" | "method_signature") {
                    return None;
                }
                // The nearest interface comes first and wins.
                out.entry(decls.key(member)?)
                    .or_insert(!has_child(member, &["?"]));
            }
            if let Some(clause) = child(node, "extends_type_clause") {
                for base in children(clause) {
                    let base = self.resolve(id.0, decls.type_name(base)?)?;
                    if seen.insert(base) {
                        queue.push_back(base);
                    }
                }
            }
        }
        Some(out)
    }

    /// The instance members of class `id` and its bases. `None` when any of
    /// them is unknown.
    fn members(&self, mut id: Id<'s>) -> Option<HashSet<&'s str>> {
        let mut out = HashSet::new();
        let mut seen = HashSet::new();
        while seen.insert(id) {
            let (decls, class) = self.declaration(id)?;
            if class.kind() == "interface_declaration" {
                return None;
            }
            for member in children(class.child_by_field_name("body")?) {
                match member.kind() {
                    "decorator" | "class_static_block" => continue,
                    "method_definition"
                    | "method_signature"
                    | "abstract_method_signature"
                    | "public_field_definition" => {}
                    _ => return None,
                }
                if has_child(member, &["static"]) {
                    continue;
                }
                let key = decls.key(member)?;
                out.insert(key);
                if key == "constructor" {
                    decls.parameter_properties(member, &mut out)?;
                }
            }
            let Some(clause) =
                child(class, "class_heritage").and_then(|h| child(h, "extends_clause"))
            else {
                return Some(out);
            };
            let base = clause.child_by_field_name("value")?;
            if base.kind() != "identifier" {
                return None;
            }
            id = self.resolve(id.0, decls.text(base)?)?;
        }
        // The bases form a cycle.
        None
    }

    /// Whether `class` implements `iface` here but lacks its required
    /// `member`. `None` when that is unknown.
    fn lacks(&self, class: Id<'s>, iface: Id<'s>, member: &str) -> Option<bool> {
        if !self.files.get(class.0)?.by_name.contains_key(class.1) {
            return Some(false);
        }
        let (_, node) = self.declaration(class)?;
        if !self.implements(class.0, node, iface)? {
            return Some(false);
        }
        let required = requires(&self.required(iface)?, member);
        Some(required && !self.members(class)?.contains(member))
    }

    /// Whether a class that implements `iface` here, but is gone from
    /// `merged`, lacks a member or is unknown. The other side may have renamed
    /// or moved it, so the merge would not have caused the problem.
    fn broken_elsewhere(&self, iface: Id<'s>, merged: &World) -> bool {
        let broken = |class: Id<'s>, node: Node| {
            match self.implements(class.0, node, iface) {
                Some(false) => return false,
                Some(true) => {}
                None => return true,
            }
            let (Some(required), Some(members)) = (self.required(iface), self.members(class))
            else {
                return true;
            };
            required
                .iter()
                .any(|(m, required)| *required && !members.contains(m))
        };
        self.files
            .iter()
            .zip(&merged.files)
            .enumerate()
            .any(|(file, (decls, after))| {
                decls
                    .by_name
                    .iter()
                    .filter(|(name, _)| !after.by_name.contains_key(*name))
                    .any(|(name, node)| node.is_some_and(|node| broken((file, *name), node)))
            })
    }
}
