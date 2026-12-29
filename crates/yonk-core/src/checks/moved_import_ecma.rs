//! Part of check 1, [`FindingKind::BrokenReference`]: one side moves an export
//! of a TypeScript or JavaScript module to another file, makes its default
//! export a named one or a named export the default one, and the other side
//! adds an import of it from the old place. The name still exists in the merge, so it does not count as deleted,
//! but the import no longer resolves (bead yonk-1lp83.24.1). A re-export
//! (`export { run } from "./a"`) and a read through a namespace import
//! (`a.run`, or the type `a.T`, after `import * as a from "./a"`) count like
//! an import (bead yonk-1lp83.265).
//!
//! The same goes for a declaration that stays in the module and only loses its
//! `export` keyword (bead yonk-dxtzz). Dropping a name from an `export { h }`
//! list is not reported.
//!
//! A named export counts as made the default one only when its declaration says
//! so (`export function run` became `export default function run`, bead
//! yonk-1lp83.114). Missed: a separate `export default run;` or
//! `export { run as default }`, and a base that exported `run` through a list.
//!
//! A namespace is only followed in a file that does nothing with it but read
//! members by name. In JavaScript, or from a JavaScript module, a missing
//! member is `undefined` and no error, so there every read of the name must
//! need it: called, `new`ed or with a member read from it, without `?.` and
//! outside `try`. Missed:
//!
//! - `export *` and `export * as a` from the old place, a name dropped from an
//!   `export { .. } from` list, `import a = require()` and `import()`;
//! - `const { run } = a`, `a["run"]`, `a.default` and `a.b.T`;
//! - every read in a file that shadows the namespace, uses it as a whole
//!   (`f(a)`), turns off a type error (`@ts-ignore`) or mocks a module;
//! - a read in JavaScript that may be a test for the member (`if (a.run)`).
//!
//! Only top-level `import` and `export` statements are read, and only relative
//! paths that name exactly one file of the merge are followed. Path aliases
//! are not: the resolver for them (`refactor::Project::ts_resolve`) needs a
//! `tsconfig.json`, which [`super::check_merge`] does not get.
//!
//! A module that may pass the name on (`export *`, `export =`, CommonJS, a
//! destructured export, a syntax error) is unknown, never one that lacks the
//! name, and anything unknown gives no finding.
//!
//! `./b` names `b.ts` before `b/index.ts`. When a finding rests on an index
//! file, the repository is asked once whether an unchanged file wins over it
//! ([`before_index`]); if one does, or that can't be told, there is no finding
//! (bead yonk-1lp83.65). [`super::check_merge`] has no repository to ask and
//! still takes the import for the index file.

use super::keys_ecma::resolves_to;
use super::{
    mentions, node_field, plain_string, uses_ts, walk, FileAnalysis, Finding, FindingKind,
    MergeSide, RepoFiles, BASE, MERGED,
};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// The name a default export has in an import.
const DEFAULT: &str = "default";

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    if files.len() < 2 {
        return;
    }
    let modules: Vec<Module> = files
        .iter()
        .filter(|f| uses_ts(f.lang))
        .map(Module::new)
        .collect();
    let world = World { modules, opaque };
    let mut found = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        world.check(side, &mut found);
    }
    found.retain(|(finding, _)| !is_reported(finding, out));
    for finding in not_shadowed(files, repo, found) {
        // Again: two paths in one file can lead to the same finding.
        if !is_reported(&finding, out) {
            out.push(finding);
        }
    }
}

fn is_reported(finding: &Finding, out: &[Finding]) -> bool {
    out.iter().any(|o| {
        o.kind == finding.kind
            && o.path == finding.path
            && o.symbol == finding.symbol
            && o.side == finding.side
    })
}

/// What may follow a path that an import tries before the directory's index.
const WINNERS: [&str; 7] = ["ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs"];

/// The files that win over the index file `home` for the relative import
/// `source` in the file at `importer`: `b.ts` and the like for `./b` and
/// `b/index.ts`. Empty when `home` is no index file or `source` can only name
/// it (`./b/index`, `./b/`, `.`).
pub(super) fn before_index(
    importer: Option<&str>,
    source: &str,
    home: Option<&str>,
) -> Vec<String> {
    let directory = home
        .and_then(|h| h.rsplit_once('.'))
        .and_then(|(stem, _)| stem.strip_suffix("/index"));
    let Some(directory) = directory else {
        return Vec::new();
    };
    if resolves_to(importer, source, Some(directory)) != Some(true) {
        return Vec::new();
    }
    // `./b.js` names `b.ts` before `b.js/index.ts`.
    let script = directory
        .rsplit_once('.')
        .filter(|(_, e)| WINNERS.contains(e) || matches!(*e, "mts" | "cts"))
        .map(|(stem, _)| stem);
    std::iter::once(directory)
        .chain(script)
        .flat_map(|stem| WINNERS.iter().map(move |e| format!("{stem}.{e}")))
        .collect()
}

/// Those of the paths `wanted` that exist outside the merge, or of which that
/// can't be told, with their text where it is known. Reads the repository at
/// most once. `files` are those of the merge.
pub(super) fn read_standing(
    files: &[FileAnalysis],
    repo: &dyn RepoFiles,
    wanted: BTreeSet<String>,
) -> HashMap<String, Option<String>> {
    let merged: HashSet<&str> = files.iter().filter_map(|f| f.path).collect();
    // The repository leaves out the files of the merge, and never reads a path
    // with a space.
    let (unknown, ask): (Vec<String>, Vec<String>) = wanted
        .into_iter()
        .partition(|p| merged.contains(p.as_str()) || p.contains(char::is_whitespace));
    let mut standing: HashMap<_, _> = unknown.into_iter().map(|p| (p, None)).collect();
    if ask.is_empty() {
        return standing;
    }
    let mut texts = repo.read(&ask).into_iter();
    for path in ask {
        match texts.next() {
            Some(None) => {} // No such file.
            Some(text) => {
                standing.insert(path, text);
            }
            None => {
                standing.insert(path, None);
            }
        }
    }
    standing
}

/// The findings of `found` that no file outside the merge refutes: each comes
/// with the paths ([`before_index`]) of which none may exist. All of them
/// without a repository.
pub(super) fn not_shadowed(
    files: &[FileAnalysis],
    repo: Option<&dyn RepoFiles>,
    mut found: Vec<(Finding, BTreeSet<String>)>,
) -> Vec<Finding> {
    if let Some(repo) = repo {
        let wanted = found.iter().flat_map(|(_, paths)| paths).cloned().collect();
        let standing = read_standing(files, repo, wanted);
        found.retain(|(_, paths)| !paths.iter().any(|p| standing.contains_key(p)));
    }
    found.into_iter().map(|(finding, _)| finding).collect()
}

/// What one version of a module exports.
#[derive(Default)]
struct Exports<'s> {
    /// Each exported name with its local name, where that is known.
    names: HashMap<&'s str, Option<&'s str>>,
    /// The names exported by their own declaration (`export function h`), not
    /// by a list or as the default.
    declared: HashSet<&'s str>,
    /// The names whose own declaration is the default export (`export default
    /// function h`). A function and an interface can both be.
    default_declared: HashSet<&'s str>,
    /// Whether some exports could not be read, so that others may exist.
    incomplete: bool,
}

impl<'s> Exports<'s> {
    fn unknown() -> Self {
        Exports {
            incomplete: true,
            ..Exports::default()
        }
    }

    fn read(f: &FileAnalysis<'s>, v: usize) -> Self {
        let src = f.src[v];
        if src.trim().is_empty() {
            return Exports::default(); // No such file, or nothing in it.
        }
        if !f.tree_ok(v) || mentions(src, "exports") || src.contains("declare module") {
            return Exports::unknown();
        }
        let Some(tree) = f.tree(v) else {
            return Exports::unknown();
        };
        let mut exports = Exports::default();
        let mut module = false;
        for statement in children(tree.root_node()) {
            match statement.kind() {
                "import_statement" => module = true,
                "export_statement" => {
                    module = true;
                    if exports.add(statement, src).is_none() {
                        exports.incomplete = true;
                    }
                }
                _ => {}
            }
        }
        // A script: its names are global, or it is no ES module.
        exports.incomplete |= !module;
        exports
    }

    /// Add what `statement` exports. `None` when that can't all be read.
    fn add(&mut self, statement: Node, src: &'s str) -> Option<()> {
        if let Some(clause) = child(statement, "export_clause") {
            let here = statement.child_by_field_name("source").is_none();
            for spec in children(clause) {
                let name = export_name(spec.child_by_field_name("name")?, src)?;
                let exported = match spec.child_by_field_name("alias") {
                    Some(alias) => export_name(alias, src)?,
                    None => name,
                };
                self.names.insert(exported, here.then_some(name));
            }
            return Some(());
        }
        if let Some(namespace) = child(statement, "namespace_export") {
            let name = children(namespace).into_iter().next()?;
            self.names.insert(export_name(name, src)?, None);
            return Some(());
        }
        let declaration = statement.child_by_field_name("declaration");
        if child(statement, DEFAULT).is_some() {
            let value = declaration.or_else(|| statement.child_by_field_name("value"));
            let local = value.and_then(|value| match value.kind() {
                "identifier" => export_name(value, src),
                "class"
                | "function_expression"
                | "generator_function"
                | "function_declaration"
                | "generator_function_declaration"
                | "function_signature"
                | "class_declaration"
                | "abstract_class_declaration"
                | "interface_declaration" => node_field(value, "name", src),
                _ => None,
            });
            self.names.insert(DEFAULT, local);
            if declaration.is_some() {
                self.default_declared.extend(local);
            }
            return Some(());
        }
        self.declare(declaration?, src)
    }

    /// Add the names the exported `declaration` binds.
    fn declare(&mut self, declaration: Node, src: &'s str) -> Option<()> {
        match declaration.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "function_signature"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration" => {
                let name = export_name(declaration.child_by_field_name("name")?, src)?;
                self.names.insert(name, Some(name));
                self.declared.insert(name);
            }
            "lexical_declaration" | "variable_declaration" => {
                for declarator in children(declaration) {
                    let name = declarator
                        .child_by_field_name("name")
                        .filter(|n| n.kind() == "identifier")?;
                    let name = export_name(name, src)?;
                    self.names.insert(name, Some(name));
                    self.declared.insert(name);
                }
            }
            "ambient_declaration" => {
                let inner = children(declaration);
                if inner.is_empty() {
                    return None;
                }
                for declaration in inner {
                    self.declare(declaration, src)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn has(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }

    /// Whether the module's own `local` is exported, under any name.
    fn exports_local(&self, local: &str) -> bool {
        self.names.values().any(|l| *l == Some(local))
    }

    /// Whether it is certain that `name` is not exported.
    fn lacks(&self, name: &str) -> bool {
        !self.incomplete && !self.has(name)
    }
}

/// A name in an export or import: `None` for one written with an escape.
fn export_name<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    if node.kind() == "string" {
        return plain_string(node, src);
    }
    let text = src.get(node.byte_range())?;
    (!text.is_empty() && !text.contains('\\')).then_some(text)
}

/// A name a file takes from another module.
struct Import<'s> {
    /// The module path as written.
    source: &'s str,
    /// The name in that module.
    name: &'s str,
    /// Whether it is an `export { .. } from`.
    reexport: bool,
}

/// What one version of a file takes from other modules.
#[derive(Default)]
struct Imports<'s> {
    names: Vec<Import<'s>>,
    /// The module path and local name of each `import * as a`.
    spaces: Vec<(&'s str, &'s str)>,
}

/// Whether `src` may have an `export { .. } from`.
fn may_reexport(src: &str) -> bool {
    src.contains("export") && src.contains("from")
}

/// What version `v` of `f` imports and re-exports by name. Leaves out the
/// statements whose type errors are off.
fn read_imports<'s>(f: &FileAnalysis<'s>, v: usize) -> Imports<'s> {
    let src = f.src[v];
    let mut out = Imports::default();
    let any = src.contains("import") || may_reexport(src);
    if !any || src.contains("@ts-nocheck") || !f.tree_ok(v) {
        return out;
    }
    let Some(tree) = f.tree(v) else {
        return out;
    };
    for statement in children(tree.root_node()) {
        let (reexport, clause) = match statement.kind() {
            "import_statement" => (false, child(statement, "import_clause")),
            "export_statement" => (true, child(statement, "export_clause")),
            _ => continue,
        };
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        let (Some(source), Some(clause)) = (source, clause) else {
            continue;
        };
        if silenced(statement, src) {
            continue;
        }
        let mut add = |name| {
            out.names.push(Import {
                source,
                name,
                reexport,
            });
        };
        if reexport {
            specified(clause, src).for_each(add);
            continue;
        }
        for part in children(clause) {
            match part.kind() {
                "identifier" => add(DEFAULT),
                "named_imports" => specified(part, src).for_each(&mut add),
                "namespace_import" => {
                    let local = children(part).into_iter().next();
                    let local = local.and_then(|n| export_name(n, src));
                    out.spaces.extend(local.map(|local| (source, local)));
                }
                _ => {}
            }
        }
    }
    out
}

/// The names that the specifiers in `clause` have in the other module.
fn specified<'t, 's: 't>(clause: Node<'t>, src: &'s str) -> impl Iterator<Item = &'s str> + 't {
    children(clause)
        .into_iter()
        .filter_map(move |spec| export_name(spec.child_by_field_name("name")?, src))
}

/// The reads of one member of a namespace import in a file.
struct Read<'s> {
    /// The local name of the namespace.
    local: &'s str,
    /// Whether every read fails at runtime when there is no such member.
    needed: bool,
}

/// Texts that turn off a type error, or may put another module in place.
const OVERRIDES: [&str; 7] = [
    "@ts-ignore",
    "@ts-expect-error",
    "@ts-nocheck",
    ".mock",
    ".doMock",
    "mockModule",
    "mock.module",
];

/// The member that the namespace name `node` in `parent` is there to read, and
/// whether that fails at runtime without the member. `None` for any other use
/// of the name.
fn member_read<'s>(node: Node, parent: Node, src: &'s str) -> Option<(&'s str, bool)> {
    match parent.kind() {
        "member_expression" if is_field(parent, "object", node) => {
            let property = parent
                .child_by_field_name("property")
                .filter(|p| p.kind() == "property_identifier")?;
            let name = export_name(property, src)?;
            let Some(user) = parent.parent() else {
                return Some((name, false));
            };
            let needed = match user.kind() {
                "assignment_expression" | "augmented_assignment_expression"
                    if is_field(user, "left", parent) =>
                {
                    return None;
                }
                "call_expression" => is_field(user, "function", parent),
                "new_expression" => is_field(user, "constructor", parent),
                "member_expression" | "subscript_expression" => is_field(user, "object", parent),
                _ => false,
            };
            Some((name, needed && !is_optional(parent) && !is_optional(user)))
        }
        "nested_type_identifier" if is_field(parent, "module", node) => Some((
            export_name(parent.child_by_field_name("name")?, src)?,
            false,
        )),
        _ => None,
    }
}

/// Whether a call or member access has a `?.` of its own.
fn is_optional(node: Node) -> bool {
    child(node, "optional_chain").is_some() || child(node, "?.").is_some()
}

fn is_field(parent: Node, field: &str, node: Node) -> bool {
    parent
        .child_by_field_name(field)
        .is_some_and(|n| n.id() == node.id())
}

/// Whether a comment right above `statement`, or in it, turns off type errors.
fn silenced(statement: Node, src: &str) -> bool {
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    src.get(first.start_byte()..statement.end_byte())
        .map_or(true, |text| {
            text.contains("@ts-ignore") || text.contains("@ts-expect-error")
        })
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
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

/// A file of the merge. Each version is read when first needed, one syntax
/// tree at a time, and only borrows the source text.
struct Module<'f, 's> {
    file: &'f FileAnalysis<'s>,
    exports: [OnceCell<Exports<'s>>; 4],
    imports: [OnceCell<Imports<'s>>; 4],
}

impl<'f, 's> Module<'f, 's> {
    fn new(file: &'f FileAnalysis<'s>) -> Self {
        Module {
            file,
            exports: Default::default(),
            imports: Default::default(),
        }
    }

    fn exports(&self, v: usize) -> &Exports<'s> {
        self.exports[v].get_or_init(|| Exports::read(self.file, v))
    }

    fn imports(&self, v: usize) -> &Imports<'s> {
        self.imports[v].get_or_init(|| read_imports(self.file, v))
    }

    /// Whether the relative path `source`, written here, may name `home`.
    fn names(&self, source: &str, home: &Module) -> bool {
        // Any path `source` names contains this: skip the others cheaply.
        let last = source.rsplit('/').next().unwrap_or_default();
        let part = last.split('.').next().unwrap_or_default();
        home.file.path.is_some_and(|p| p.contains(part))
            && resolves_to(self.file.path, source, home.file.path) == Some(true)
    }

    /// Whether version `v` imports `name` from `home`, or re-exports it.
    fn imports_from(&self, v: usize, home: &Module, name: &str, reexport: bool) -> bool {
        // Without these in its text there is nothing to parse for.
        let src = self.file.src[v];
        let may = if reexport {
            may_reexport(src) && src.contains(name)
        } else {
            src.contains("import") && (name == DEFAULT || src.contains(name))
        };
        may && self
            .imports(v)
            .names
            .iter()
            .any(|i| i.reexport == reexport && i.name == name && self.names(i.source, home))
    }

    /// The members version `v` reads from its namespace imports of the paths
    /// that are `wanted`. `None` when it may use such a namespace in any other
    /// way, or shadows it.
    fn member_reads(
        &self,
        v: usize,
        wanted: impl Fn(&str) -> bool,
    ) -> Option<BTreeMap<&'s str, Read<'s>>> {
        let src = self.file.src[v];
        if !self.file.tree_ok(v) || OVERRIDES.iter().any(|o| src.contains(o)) {
            return None;
        }
        let mut reads: BTreeMap<&str, Read> = BTreeMap::new();
        let spaces = &self.imports(v).spaces;
        let locals: Vec<&str> = spaces
            .iter()
            .filter(|(source, _)| wanted(source))
            .map(|(_, local)| *local)
            .collect();
        if locals.is_empty() {
            return Some(reads);
        }
        let mut clear = true;
        // Where the `try` statements seen so far end.
        let mut tried = 0;
        walk(&*self.file.tree(v)?, |node| {
            let kind = node.kind();
            if kind == "try_statement" {
                tried = tried.max(node.end_byte());
            }
            let other = matches!(kind, "property_identifier" | "statement_identifier");
            if !clear || other || !kind.contains("identifier") {
                return;
            }
            let text = src.get(node.byte_range());
            let Some(local) = locals.iter().copied().find(|l| Some(*l) == text) else {
                return;
            };
            let Some(parent) = node.parent() else {
                return;
            };
            if parent.kind() == "namespace_import"
                || (parent.kind() == "nested_type_identifier" && is_field(parent, "name", node))
            {
                return;
            }
            let Some((name, needed)) = member_read(node, parent, src) else {
                clear = false;
                return;
            };
            let read = reads.entry(name).or_insert(Read {
                local,
                needed: true,
            });
            read.needed &= needed && node.start_byte() >= tried;
        });
        clear.then_some(reads)
    }
}

/// How a file takes a name from its module.
#[derive(Clone, Copy)]
enum How<'s> {
    Import,
    Reexport,
    /// A member read of the namespace with this local name.
    Read(&'s str),
}

impl How<'_> {
    /// What the other side added, for a message. `kind` is `default`, `named`
    /// or empty.
    fn noun(self, kind: &str, name: &str) -> String {
        let what = match self {
            How::Import => "import",
            How::Reexport => "re-export",
            How::Read(local) => return format!("a read `{local}.{name}`"),
        };
        match (kind, self) {
            ("", How::Import) => format!("an {what}"),
            ("", _) => format!("a {what}"),
            _ => format!("a {kind} {what}"),
        }
    }
}

/// Whether version `x` of `home` may lack a name that base exports, as far as
/// that shows without a syntax tree. Misses a name dropped from a list.
fn may_take(home: &Module, x: usize) -> bool {
    let f = home.file;
    let count = |v: usize, word: &str| f.src[v].matches(word).count();
    f.defs[BASE]
        .keys()
        .any(|name| !f.defs[x].contains_key(name))
        || count(x, "export") < count(BASE, "export")
        || count(x, DEFAULT) != count(BASE, DEFAULT)
}

struct World<'f, 's> {
    modules: Vec<Module<'f, 's>>,
    /// The merged texts that could not be analyzed.
    opaque: &'f [&'f str],
}

impl<'s> World<'_, 's> {
    /// Add a finding for each import, re-export and namespace read the other
    /// side added of what `side` moved, with the files that would win over the
    /// module it names.
    fn check(&self, side: MergeSide, out: &mut Vec<(Finding, BTreeSet<String>)>) {
        let (x, y) = (side.version(), side.other().version());
        // The modules `side` may have moved something out of.
        let homes: Vec<&Module> = self
            .modules
            .iter()
            .filter(|m| {
                let src = &m.file.src;
                src[BASE].contains("export") && src[BASE] != src[x] && src[y] != src[MERGED]
            })
            .collect();
        if homes.is_empty() {
            return;
        }
        let losing: Vec<&Module> = homes.iter().copied().filter(|h| may_take(h, x)).collect();
        for importer in &self.modules {
            let src = &importer.file.src;
            let may = src[y].contains("import") || (!losing.is_empty() && may_reexport(src[y]));
            if src[BASE] == src[y] || !may || !importer.file.tree_ok(BASE) {
                continue;
            }
            let mut seen = HashSet::new();
            for &Import {
                source,
                name,
                reexport,
            } in &importer.imports(MERGED).names
            {
                if !seen.insert((source, name, reexport)) {
                    continue;
                }
                let (homes, how) = if reexport {
                    (&losing, How::Reexport)
                } else {
                    (&homes, How::Import)
                };
                let Some(home) = homes.iter().find(|h| importer.names(source, h)) else {
                    continue;
                };
                let added = importer.imports_from(y, home, name, reexport)
                    && !importer.imports_from(BASE, home, name, reexport);
                if added && self.only_home(importer, source, home) {
                    out.extend(self.finding(importer, source, home, name, how, side));
                }
            }
            if !losing.is_empty() {
                self.check_spaces(importer, &losing, side, out);
            }
        }
    }

    /// Add a finding for each member the other side added a read of, through a
    /// namespace import in `importer`, that `side` moved out of one of `losing`.
    fn check_spaces(
        &self,
        importer: &Module<'_, 's>,
        losing: &[&Module<'_, 's>],
        side: MergeSide,
        out: &mut Vec<(Finding, BTreeSet<String>)>,
    ) {
        let (x, y) = (side.version(), side.other().version());
        let mut seen = HashSet::new();
        for &(source, _) in &importer.imports(MERGED).spaces {
            if !seen.insert(source) {
                continue;
            }
            let Some(home) = losing.iter().find(|h| importer.names(source, h)) else {
                continue;
            };
            if !self.only_home(importer, source, home) {
                continue;
            }
            let taken = |name: &str| {
                name != DEFAULT
                    && home.exports(BASE).has(name)
                    && mentions(importer.file.src[MERGED], name)
                    && home.exports(x).lacks(name)
                    && home.exports(MERGED).lacks(name)
            };
            if !home.exports(BASE).names.keys().any(|name| taken(name)) {
                continue;
            }
            let of_home = |source: &str| importer.names(source, home);
            let Some(mut reads) = importer.member_reads(MERGED, |s| s == source) else {
                continue;
            };
            let untyped = [importer, home]
                .iter()
                .any(|m| m.file.lang == Language::JavaScript);
            reads.retain(|name, read| taken(name) && (read.needed || !untyped));
            if reads.is_empty() {
                continue;
            }
            let (Some(with), Some(before)) = (
                importer.member_reads(y, of_home),
                importer.member_reads(BASE, of_home),
            ) else {
                continue;
            };
            for (name, read) in reads {
                if with.contains_key(name) && !before.contains_key(name) {
                    let how = How::Read(read.local);
                    out.extend(self.finding(importer, source, home, name, how, side));
                }
            }
        }
    }

    /// The finding for `name` that `importer` takes from `home`, if any, with
    /// the files that would win over it.
    fn finding(
        &self,
        importer: &Module,
        source: &str,
        home: &Module<'_, 's>,
        name: &'s str,
        how: How,
        side: MergeSide,
    ) -> Option<(Finding, BTreeSet<String>)> {
        let (symbol, message) = self.explain(home, name, how, side)?;
        let path = importer.file.path;
        let finding = Finding {
            path: path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message,
        };
        let winners = before_index(path, source, home.file.path);
        Some((finding, winners.into_iter().collect()))
    }

    /// Whether `home` is the one file `source` in `importer` can name in any
    /// version, and no variant of it (`b.d.ts`, `b.ios.ts`) can stand in.
    fn only_home(&self, importer: &Module, source: &str, home: &Module) -> bool {
        let Some(path) = home.file.path.filter(|p| !p.contains(".d.")) else {
            return false;
        };
        let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
        let variant = |p: &str| {
            p.strip_prefix(stem)
                .and_then(|rest| rest.strip_prefix('.'))
                .and_then(|rest| rest.split_once('.'))
                .is_some_and(|(v, _)| matches!(v, "d" | "ios" | "android" | "native" | "web"))
        };
        let mut named = self.modules.iter().filter(|m| importer.names(source, m));
        named.next().is_some()
            && named.next().is_none()
            && !self
                .modules
                .iter()
                .any(|m| m.file.path.is_some_and(variant))
    }

    /// The symbol and message for a use of `name` (see [`How`]) that the other
    /// side added from `home`. `None` unless `side` certainly took the name away
    /// and the merge has it elsewhere, or in `home` but not exported.
    fn explain(
        &self,
        home: &Module<'_, 's>,
        name: &'s str,
        how: How,
        side: MergeSide,
    ) -> Option<(&'s str, String)> {
        let (x, y) = (side.version(), side.other().version());
        let base = home.exports(BASE);
        let taken = base.has(name)
            && home.exports(y).has(name)
            && home.exports(x).lacks(name)
            && home.exports(MERGED).lacks(name);
        if !taken {
            return None;
        }
        let symbol = if name == DEFAULT {
            (*base.names.get(name)?)?
        } else {
            name
        };
        if self.unknown(symbol, name, x)
            || self.modules.iter().any(|m| {
                m.imports_from(x, home, name, false) || m.imports_from(x, home, name, true)
            })
        {
            return None;
        }
        let message = self.message(home, name, symbol, how, side)?;
        // Last, as it walks trees: `side` itself still reads it from there.
        let still_read = self.modules.iter().any(|m| {
            mentions(m.file.src[x], name)
                && m.member_reads(x, |source| m.names(source, home))
                    .is_some_and(|reads| reads.contains_key(name))
        });
        (!still_read).then_some((symbol, message))
    }

    /// What to say about `name` that `side` took away from `home`, where it is
    /// `symbol`. `None` when it is not clear where it went.
    fn message(
        &self,
        home: &Module<'_, 's>,
        name: &str,
        symbol: &str,
        how: How,
        side: MergeSide,
    ) -> Option<String> {
        let x = side.version();
        let base = home.exports(BASE);
        let path = home.file.path?;
        let (by, other) = (side.name(), side.other().name());
        if name == DEFAULT && home.exports(x).has(symbol) && home.exports(MERGED).has(symbol) {
            let added = how.noun(DEFAULT, name);
            return Some(format!(
                "{by} removed the default export of `{path}`, which is now the named export \
                 `{symbol}`, but {other} added {added} of it from there"
            ));
        }
        let made_default = |v: usize| home.exports(v).default_declared.contains(name);
        if name != DEFAULT
            && base.declared.contains(name)
            && made_default(x)
            && made_default(MERGED)
        {
            let added = how.noun("named", name);
            return Some(format!(
                "{by} made the named export `{symbol}` of `{path}` its default export, but \
                 {other} added {added} of it from there"
            ));
        }
        // Still there, so not moved: its declaration lost the `export`, or it
        // is exported under another name, or only a member has that name.
        // `defs` has full names, so a method `K.h` is no `h` there.
        let added = how.noun("", name);
        if home.file.simple[MERGED].contains(symbol) {
            let hidden = |v: usize| {
                home.file.defs[v].contains_key(symbol) && !home.exports(v).exports_local(symbol)
            };
            let dropped =
                name != DEFAULT && base.declared.contains(name) && hidden(x) && hidden(MERGED);
            return dropped.then(|| {
                format!(
                    "{by} stopped exporting `{symbol}` from `{path}`, but {other} added {added} \
                     of it"
                )
            });
        }
        let gained = |m: &Module| {
            let default = |v: usize| m.exports(v).names.get(DEFAULT) == Some(&Some(symbol));
            let named = |v: usize| m.exports(v).has(symbol);
            (named(x) && named(MERGED) && m.exports(BASE).lacks(symbol))
                || (name == DEFAULT
                    && default(x)
                    && default(MERGED)
                    && m.exports(BASE).lacks(DEFAULT))
        };
        let moved = self.modules.iter().any(|m| {
            // Its text names the symbol: skip the others without parsing.
            m.file.path != home.file.path && m.file.src[MERGED].contains(symbol) && gained(m)
        });
        moved.then(|| {
            format!(
                "{by} moved `{symbol}` out of `{path}`, but {other} added {added} of it from there"
            )
        })
    }

    /// Whether a text that can't be read may export or import `name`, which
    /// is `symbol` in its own module.
    fn unknown(&self, symbol: &str, name: &str, x: usize) -> bool {
        let may = |text: &str| {
            mentions(text, symbol)
                || text.contains("export *")
                || (name == DEFAULT && text.contains("export default"))
        };
        self.opaque.iter().any(|text| may(text))
            || self.modules.iter().any(|m| {
                let merged = m.file.src[MERGED];
                [x, MERGED]
                    .into_iter()
                    .any(|v| !m.file.tree_ok(v) && (name == DEFAULT || may(m.file.src[v])))
                    || (merged.contains("declare module") && mentions(merged, symbol))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    const HOME: &str = "export function run() {\n  return 1;\n}\nexport const other = 1;\n";

    /// The findings of a merge in which theirs edits `a.ts` to `home` and `c.ts`
    /// to `new_home` and ours adds `b.ts`, and how many parses they took.
    fn check(home: &str, new_home: &str, user: &str) -> (usize, usize) {
        let theirs = |path, base, theirs| FileVersions {
            path,
            base,
            ours: base,
            theirs,
            merged: theirs,
        };
        let versions = [
            theirs("a.ts", HOME, home),
            theirs("c.ts", "", new_home),
            FileVersions {
                path: "b.ts",
                base: "",
                ours: user,
                theirs: "",
                merged: user,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], None, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_more_unless_a_name_was_taken_away() {
        let edited = HOME.replace("return 1", "return 2");
        let (left, moved) = ("export const other = 1;\n", "export function run() {}\n");
        for (user, cost) in [
            ("export { run } from \"./a\";\n", 0),
            // Only what reading the imports costs.
            (
                "import * as a from \"./a\";\nexport const y = a.run();\n",
                1,
            ),
        ] {
            assert_eq!(check(&edited, "", user), (0, cost), "{user}");
            let (found, parses) = check(left, moved, user);
            assert_eq!(found, 1, "{user}");
            assert!(parses > cost, "the counts above would miss a parse");
        }
    }
}
