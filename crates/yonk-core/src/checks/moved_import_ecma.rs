//! Part of check 1, [`FindingKind::BrokenReference`]: one side moves an export
//! of a TypeScript or JavaScript module to another file, makes its default
//! export a named one or a named export the default one, and the other side
//! adds an import of it from the old place. The name still exists in the merge, so it does not count as deleted,
//! but the import no longer resolves (bead yonk-1lp83.24.1).
//!
//! The same goes for a declaration that stays in the module and only loses its
//! `export` keyword (bead yonk-dxtzz). Dropping a name from an `export { h }`
//! list is not reported.
//!
//! A named export counts as made the default one only when its declaration says
//! so (`export function run` became `export default function run`, bead
//! yonk-1lp83.114). Missed: a separate `export default run;` or
//! `export { run as default }`, a base that exported `run` through a list, a
//! re-export (`export { run } from "./a"`) and a namespace import (`a.run`).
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
    mentions, node_field, plain_string, uses_ts, FileAnalysis, Finding, FindingKind, MergeSide,
    RepoFiles, BASE, MERGED,
};
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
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

/// The names version `v` of `f` imports, each as its module path and its name
/// there. Leaves out namespace imports, and those whose type errors are off.
fn read_imports<'s>(f: &FileAnalysis<'s>, v: usize) -> Vec<(&'s str, &'s str)> {
    let src = f.src[v];
    let mut out = Vec::new();
    if !src.contains("import") || src.contains("@ts-nocheck") || !f.tree_ok(v) {
        return out;
    }
    let Some(tree) = f.tree(v) else {
        return out;
    };
    for statement in children(tree.root_node()) {
        if statement.kind() != "import_statement" || silenced(statement, src) {
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        let (Some(source), Some(clause)) = (source, child(statement, "import_clause")) else {
            continue;
        };
        for part in children(clause) {
            match part.kind() {
                "identifier" => out.push((source, DEFAULT)),
                "named_imports" => out.extend(
                    children(part)
                        .into_iter()
                        .filter_map(|spec| export_name(spec.child_by_field_name("name")?, src))
                        .map(|name| (source, name)),
                ),
                _ => {}
            }
        }
    }
    out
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
    imports: [OnceCell<Vec<(&'s str, &'s str)>>; 4],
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

    fn imports(&self, v: usize) -> &[(&'s str, &'s str)] {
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

    /// Whether version `v` imports `name` from `home`.
    fn imports_from(&self, v: usize, home: &Module, name: &str) -> bool {
        // Without this in its text there is nothing to parse for.
        let word = if name == DEFAULT { "import" } else { name };
        self.file.src[v].contains(word)
            && self
                .imports(v)
                .iter()
                .any(|(source, n)| *n == name && self.names(source, home))
    }
}

struct World<'f, 's> {
    modules: Vec<Module<'f, 's>>,
    /// The merged texts that could not be analyzed.
    opaque: &'f [&'f str],
}

impl<'s> World<'_, 's> {
    /// Add a finding for each import the other side added of what `side`
    /// moved, with the files that would win over the module it names.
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
        for importer in &self.modules {
            let src = &importer.file.src;
            let changed = src[BASE] != src[y] && src[y].contains("import");
            if !changed || !importer.file.tree_ok(BASE) {
                continue;
            }
            let mut seen = HashSet::new();
            for &(source, name) in importer.imports(MERGED) {
                if !seen.insert((source, name)) {
                    continue;
                }
                let Some(home) = homes.iter().find(|h| importer.names(source, h)) else {
                    continue;
                };
                let added = importer.imports_from(y, home, name)
                    && !importer.imports_from(BASE, home, name);
                if !added || !self.only_home(importer, source, home) {
                    continue;
                }
                let Some((symbol, message)) = self.explain(home, name, side) else {
                    continue;
                };
                let path = importer.file.path;
                let finding = Finding {
                    path: path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: symbol.to_string(),
                    side: Some(side),
                    message,
                };
                let winners = before_index(path, source, home.file.path);
                out.push((finding, winners.into_iter().collect()));
            }
        }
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

    /// The symbol and message for an import of `name` that the other side
    /// added from `home`. `None` unless `side` certainly took the name away
    /// and the merge has it elsewhere, or in `home` but not exported.
    fn explain(
        &self,
        home: &Module<'_, 's>,
        name: &'s str,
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
            || self.modules.iter().any(|m| m.imports_from(x, home, name))
        {
            return None;
        }
        let path = home.file.path?;
        let (by, other) = (side.name(), side.other().name());
        if name == DEFAULT && home.exports(x).has(symbol) && home.exports(MERGED).has(symbol) {
            let message = format!(
                "{by} removed the default export of `{path}`, which is now the named export \
                 `{symbol}`, but {other} added a default import of it from there"
            );
            return Some((symbol, message));
        }
        let made_default = |v: usize| home.exports(v).default_declared.contains(name);
        if name != DEFAULT
            && base.declared.contains(name)
            && made_default(x)
            && made_default(MERGED)
        {
            let message = format!(
                "{by} made the named export `{symbol}` of `{path}` its default export, but \
                 {other} added a named import of it from there"
            );
            return Some((symbol, message));
        }
        // Still there, so not moved: its declaration lost the `export`, or it
        // is exported under another name, or only a member has that name.
        // `defs` has full names, so a method `K.h` is no `h` there.
        if home.file.simple[MERGED].contains(symbol) {
            let hidden = |v: usize| {
                home.file.defs[v].contains_key(symbol) && !home.exports(v).exports_local(symbol)
            };
            let dropped =
                name != DEFAULT && base.declared.contains(name) && hidden(x) && hidden(MERGED);
            return dropped.then(|| {
                let message = format!(
                    "{by} stopped exporting `{symbol}` from `{path}`, but {other} added an \
                     import of it"
                );
                (symbol, message)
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
            let message = format!(
                "{by} moved `{symbol}` out of `{path}`, but {other} added an import of it from \
                 there"
            );
            (symbol, message)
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
