//! Part of check 2, [`FindingKind::DuplicateDefinition`]: an index file has
//! `export * from './a'` and `export * from './b'`, ours adds an export to one
//! of the two files and theirs adds one of the same name to the other (bead
//! yonk-1lp83.335). Git merges this clean. TypeScript then refuses the index
//! file (`TS2308`); in JavaScript the name silently drops out of it, and an
//! import of the name from there fails.
//!
//! Reported once for each name and pair of files, at the index file: one the
//! merge changed, or an unchanged `index.*` in a directory at or above both
//! files. In JavaScript only when a file of the merge imports or re-exports
//! the name from the index file, and could do so on the side it comes from.
//!
//! Every doubt means no finding:
//!
//! - Each side must add the name in its own `export` statement, and base and
//!   the other side must certainly lack it there. A version with a syntax
//!   error, a destructured export, `export =`, `declare`, a namespace, CommonJS
//!   or no `import` or `export` at all is unknown.
//! - The index file must not export the name itself: that one wins.
//! - Both paths must lead to one file each, whatever the resolver. Without a
//!   repository that can list their directories, nothing is reported.
//! - Any other `export *` of the index file must lead to files that can be
//!   read, don't have the name anywhere and have no `export *`: the name may
//!   have been ambiguous on one side already.
//! - Nothing is reported for an index file with `@ts-ignore`,
//!   `@ts-expect-error`, `@ts-nocheck` or `declare module` in it.
//!
//! Missed:
//!
//! - a name exported by a list (`export { run }`, with or without `from`), and
//!   any but the first name of `export const a = 1, run = 2`;
//! - an unchanged index file with another name or in another directory, and one
//!   that leads to a file through a second index file;
//! - an index file that also has `export *` from a package, or `export type *`;
//! - an index file and files that mix JavaScript and TypeScript;
//! - path aliases;
//! - in JavaScript, `ns.run`, `import()` and an unchanged importer.
//!
//! One limit the other way: a file of the merge that can't be parsed, or is no
//! code (a `package.json`), is not seen to stand in for another.
//!
//! Cost: the names each side adds are compared by the entities already known.
//! Unless both sides added one name, in different files, nothing is parsed, no
//! tree is walked and the repository is not asked.

use super::keys_ecma::resolves_to;
use super::{
    is_definition, is_in_dir, mentions, plain_string, strip_dup_suffix, uses_ts, FileAnalysis,
    Finding, FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::parse::parse_with_tree;
use crate::Language;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use tree_sitter::Node;

/// The extensions an import may leave out or spell differently.
const SCRIPT: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The extensions of the unchanged index files that are looked for.
const INDEX: [&str; 6] = ["ts", "tsx", "mts", "js", "jsx", "mjs"];

/// What may stand between the name of a file and its extension in a variant
/// that wins over it (`a.d.ts`, `a.ios.ts`).
const VARIANTS: [&str; 5] = ["d", "ios", "android", "native", "web"];

/// Texts that make an index file unknown.
const UNCLEAR: [&str; 4] = [
    "@ts-ignore",
    "@ts-expect-error",
    "@ts-nocheck",
    "declare module",
];

const STAR: &str = "export *";

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    _opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    // Without the tree, an unchanged `a.tsx` beside `a.ts` can't be ruled out.
    let Some(repo) = repo else {
        return;
    };
    let added = added_names(files);
    if added.is_empty() {
        return;
    }
    let texts = unchanged_indexes(files, &added, repo);
    let world = World {
        files,
        repo,
        listed: RefCell::default(),
        exports: RefCell::default(),
    };
    let mut indexes: Vec<Index> = files
        .iter()
        .filter(|f| uses_ts(f.lang))
        .filter_map(|f| Some(Index::new(f.path?, f.lang, f.src, Some(f))))
        .chain(texts.iter().filter_map(|(path, text)| {
            let lang = Language::from_path(Path::new(path))?;
            Some(Index::new(path, lang, [text.as_str(); 4], None))
        }))
        .filter(|i| i.is_clear())
        .collect();
    indexes.sort_by_key(|i| i.path);
    let mut seen = HashSet::new();
    for index in &indexes {
        world.check(index, &added, &mut seen, out);
    }
}

/// The files in which each side added an export of one name, ours first.
type Homes<'f, 's> = [Vec<&'f FileAnalysis<'s>>; 2];

/// The names that ours and theirs may each have added an export of, in
/// different files. Goes by the entities, so [`World::adds`] must confirm it.
fn added_names<'f, 's>(files: &'f [FileAnalysis<'s>]) -> BTreeMap<&'f str, Homes<'f, 's>> {
    let mut added: BTreeMap<&str, Homes> = BTreeMap::new();
    for f in files.iter().filter(|f| uses_ts(f.lang)) {
        // A git path with a space can't be looked up in the repository.
        let plain = |p: &str| !p.contains(".d.") && !p.contains(char::is_whitespace);
        if !f.path.is_some_and(plain) {
            continue;
        }
        for (i, side) in SIDES.into_iter().enumerate() {
            let (x, y) = (side.version(), side.other().version());
            if f.src[x] == f.src[BASE] || f.src[x] == f.src[y] {
                continue;
            }
            let mut names = exported(f, x);
            for v in [BASE, y] {
                if !names.is_empty() {
                    let before = exported(f, v);
                    names.retain(|name| !before.contains(name));
                }
            }
            for name in names {
                if let Some(homes) = added.entry(name).or_default().get_mut(i) {
                    homes.push(f);
                }
            }
        }
    }
    added.retain(|_, [ours, theirs]| ours.iter().any(|o| theirs.iter().any(|t| o.path != t.path)));
    added
}

/// The top-level names of version `v` whose definition has `export` in its text.
fn exported<'f>(f: &'f FileAnalysis, v: usize) -> HashSet<&'f str> {
    let src = f.src[v];
    if !src.contains("export") {
        return HashSet::new();
    }
    f.entities[v]
        .iter()
        .filter(|e| is_definition(e) && !e.name.contains(['.', '/']))
        .filter(|e| {
            src.get(e.span.clone())
                .is_some_and(|text| text.contains("export"))
        })
        .map(|e| strip_dup_suffix(&e.name))
        .collect()
}

/// The unchanged index files that may lead to a file of each side with one of
/// the names `added`, with their text. Reads the repository at most once.
fn unchanged_indexes(
    files: &[FileAnalysis],
    added: &BTreeMap<&str, Homes>,
    repo: &dyn RepoFiles,
) -> Vec<(String, String)> {
    let above = |homes: &[&FileAnalysis]| {
        let mut dirs = BTreeSet::new();
        for path in homes.iter().filter_map(|f| f.path) {
            let mut at = directory(path);
            while dirs.insert(at.to_string()) && !at.is_empty() {
                at = directory(at);
            }
        }
        dirs
    };
    let mut dirs = BTreeSet::new();
    for [ours, theirs] in added.values() {
        dirs.extend(above(ours).intersection(&above(theirs)).cloned());
    }
    let changed: HashSet<&str> = files.iter().filter_map(|f| f.path).collect();
    let paths: Vec<String> = dirs
        .iter()
        .flat_map(|dir| INDEX.iter().map(move |e| join(dir, &format!("index.{e}"))))
        .filter(|p| !changed.contains(p.as_str()))
        .collect();
    if paths.is_empty() {
        return Vec::new();
    }
    let texts = repo.read(&paths);
    paths
        .into_iter()
        .zip(texts)
        .filter_map(|(path, text)| Some((path, text?)))
        .collect()
}

/// The directory of `path`, empty for the root.
fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn join(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_string(),
        dir => format!("{dir}/{name}"),
    }
}

/// What follows the last dot of the last part of `path`.
fn extension(path: &str) -> Option<&str> {
    let (_, extension) = path.rsplit('/').next()?.rsplit_once('.')?;
    Some(extension)
}

/// `path` without a JavaScript or TypeScript extension.
fn script_stem(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, extension)) if SCRIPT.contains(&extension) => stem,
        _ => path,
    }
}

/// The path that the relative `source` in the file at `importer` spells out,
/// empty for the root. `None` above that, and for a package or path alias.
fn spelled(importer: &str, source: &str) -> Option<String> {
    if !matches!(source.split('/').next(), Some("." | "..")) {
        return None;
    }
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Whether the relative import `source` in the file at `importer` may name the
/// file at `path`, whatever their extensions.
fn may_name(importer: &str, source: &str, path: &str) -> bool {
    resolves_to(Some(importer), source, Some(path)) == Some(true)
}

/// [`may_name`], with an extension that resolvers accept for that file.
fn names(importer: &str, source: &str, path: &str) -> bool {
    let Some(actual) = extension(path).filter(|_| may_name(importer, source, path)) else {
        return false;
    };
    match extension(source) {
        Some("js") => matches!(actual, "js" | "ts" | "tsx"),
        Some("jsx") => matches!(actual, "jsx" | "tsx"),
        Some("mjs") => matches!(actual, "mjs" | "mts"),
        Some("cjs") => matches!(actual, "cjs" | "cts"),
        Some(e) if SCRIPT.contains(&e) => actual == e,
        // No resolver adds `.mts` and the like by itself.
        _ => matches!(actual, "ts" | "tsx" | "js" | "jsx"),
    }
}

/// Whether the file at `path` is a variant (`a.ios.ts`) of `stem`.
fn is_variant(path: &str, stem: &str) -> bool {
    path.strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(variant, _)| VARIANTS.contains(&variant))
}

/// A file that may have the `export *` lines.
struct Index<'i, 's> {
    path: &'i str,
    lang: Language,
    src: [&'i str; 4],
    /// Its analysis, if the merge changed it.
    file: Option<&'i FileAnalysis<'s>>,
}

impl<'i, 's> Index<'i, 's> {
    fn new(
        path: &'i str,
        lang: Language,
        src: [&'i str; 4],
        file: Option<&'i FileAnalysis<'s>>,
    ) -> Self {
        Index {
            path,
            lang,
            src,
            file,
        }
    }

    /// Whether the merged text has an `export *` and nothing that hides an
    /// error in it.
    fn is_clear(&self) -> bool {
        let text = self.src[MERGED];
        text.contains(STAR)
            && text.len() <= MAX_FILE_BYTES
            && !UNCLEAR.iter().any(|u| text.contains(u))
            && !self.path.contains(".d.")
            && !self.path.contains(char::is_whitespace)
    }
}

/// What one version of a module exports.
#[derive(Default)]
struct Exports<'s> {
    /// Each exported name but `default`, and whether it is declared in its own
    /// `export` statement, not in a list.
    names: HashMap<&'s str, bool>,
    /// The path of each `export *`.
    stars: Vec<&'s str>,
}

impl<'s> Exports<'s> {
    /// `None` when some export can't be read, or `src` may be no ES module.
    fn read(root: Node, src: &'s str) -> Option<Self> {
        if root.has_error() || mentions(src, "exports") || src.contains("declare module") {
            return None;
        }
        let mut exports = Exports::default();
        let mut module = false;
        for statement in children(root) {
            match statement.kind() {
                "import_statement" => module = true,
                "export_statement" => {
                    module = true;
                    exports.add(statement, src)?;
                }
                _ => {}
            }
        }
        module.then_some(exports)
    }

    /// Add what `statement` exports. `None` when that can't all be read.
    fn add(&mut self, statement: Node, src: &'s str) -> Option<()> {
        if child(statement, "*").is_some() {
            if child(statement, "type").is_some() {
                return None;
            }
            let source = statement.child_by_field_name("source")?;
            self.stars.push(plain_string(source, src)?);
            return Some(());
        }
        if let Some(clause) = child(statement, "export_clause") {
            for spec in children(clause) {
                let exported = spec
                    .child_by_field_name("alias")
                    .or_else(|| spec.child_by_field_name("name"))?;
                self.insert(exported, false, src)?;
            }
            return Some(());
        }
        if let Some(namespace) = child(statement, "namespace_export") {
            return self.insert(children(namespace).into_iter().next()?, false, src);
        }
        if child(statement, "default").is_some() {
            return Some(()); // `export *` never passes it on.
        }
        let declaration = statement.child_by_field_name("declaration")?;
        match declaration.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "function_signature"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration" => {
                self.insert(declaration.child_by_field_name("name")?, true, src)
            }
            "lexical_declaration" | "variable_declaration" => {
                for declarator in children(declaration) {
                    let name = declarator
                        .child_by_field_name("name")
                        .filter(|n| n.kind() == "identifier")?;
                    self.insert(name, true, src)?;
                }
                Some(())
            }
            _ => None,
        }
    }

    fn insert(&mut self, name: Node, declared: bool, src: &'s str) -> Option<()> {
        let name = plain_name(name, src)?;
        if name != "default" {
            self.names.insert(name, declared);
        }
        Some(())
    }

    /// Whether `name` is certainly not exported.
    fn lacks(&self, name: &str) -> bool {
        self.stars.is_empty() && !self.names.contains_key(name)
    }

    fn declares(&self, name: &str) -> bool {
        self.names.get(name) == Some(&true)
    }
}

/// A name in an export or import: `None` for one written with an escape.
fn plain_name<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    if node.kind() == "string" {
        return plain_string(node, src);
    }
    let text = src.get(node.byte_range())?;
    (!text.is_empty() && !text.contains('\\')).then_some(text)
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
        .filter(|n| !matches!(n.kind(), "comment" | "html_comment"))
        .collect()
}

/// The paths from which version `v` of `f` imports or re-exports `name`.
fn sources_of<'s>(f: &FileAnalysis<'s>, v: usize, name: &str) -> Vec<&'s str> {
    let src = f.src[v];
    if !f.tree_ok(v) || !mentions(src, name) {
        return Vec::new();
    }
    let Some(tree) = f.tree(v) else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for statement in children(tree.root_node()) {
        let clause = match statement.kind() {
            "import_statement" => {
                child(statement, "import_clause").and_then(|c| child(c, "named_imports"))
            }
            "export_statement" => child(statement, "export_clause"),
            _ => None,
        };
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, src));
        let (Some(clause), Some(source)) = (clause, source) else {
            continue;
        };
        let takes = children(clause).into_iter().any(|spec| {
            spec.child_by_field_name("name")
                .and_then(|n| plain_name(n, src))
                == Some(name)
        });
        if takes {
            sources.push(source);
        }
    }
    sources
}

/// The path of a file and one of its versions.
type Version<'f> = (&'f str, usize);

struct World<'f, 's> {
    files: &'f [FileAnalysis<'s>],
    repo: &'f dyn RepoFiles,
    /// The unchanged files of each directory asked for.
    listed: RefCell<HashMap<String, Option<Vec<String>>>>,
    /// The exports of each file version read so far.
    exports: RefCell<HashMap<Version<'f>, Rc<Option<Exports<'s>>>>>,
}

impl<'f, 's> World<'f, 's> {
    /// Add a finding for each of the names `added` that `index` passes on from
    /// a file of each side.
    fn check(
        &self,
        index: &Index<'_, 's>,
        added: &BTreeMap<&'f str, Homes<'f, 's>>,
        seen: &mut HashSet<(&'f str, &'f str, &'f str)>,
        out: &mut Vec<Finding>,
    ) {
        let Some(exports) = read_index(index, MERGED) else {
            return;
        };
        if exports.stars.len() < 2 {
            return;
        }
        for (&name, [ours, theirs]) in added {
            if exports.names.contains_key(name) {
                continue;
            }
            let (Some(ours), Some(theirs)) = (
                only_home(index.path, &exports.stars, ours),
                only_home(index.path, &exports.stars, theirs),
            ) else {
                continue;
            };
            let (Some(a), Some(b)) = (ours.path, theirs.path) else {
                continue;
            };
            if a != b
                && !seen.contains(&(name, a, b))
                && self.is_ambiguous(index, &exports.stars, name, [ours, theirs])
            {
                seen.insert((name, a, b));
                out.push(finding(index, name, [a, b]));
            }
        }
    }

    /// Whether `name`, which each side seems to have added to its file of
    /// `homes`, certainly became ambiguous in `index` by the merge.
    fn is_ambiguous(
        &self,
        index: &Index<'_, 's>,
        stars: &[&str],
        name: &str,
        homes: [&'f FileAnalysis<'s>; 2],
    ) -> bool {
        let untyped = index.lang == Language::JavaScript;
        let same_kind = homes
            .iter()
            .all(|h| (h.lang == Language::JavaScript) == untyped);
        same_kind
            && homes
                .iter()
                .zip(SIDES)
                .all(|(home, side)| self.adds(home, side, name))
            && stars.iter().all(|source| {
                let home = homes
                    .iter()
                    .filter_map(|h| h.path)
                    .find(|p| names(index.path, source, p));
                match home {
                    Some(home) => self.only_target(index.path, source, home),
                    None => self.is_without(index.path, source, name),
                }
            })
            && (!untyped || self.is_imported(index, name, homes))
    }

    /// Whether `side` certainly added an export `name` to `home`.
    fn adds(&self, home: &'f FileAnalysis<'s>, side: MergeSide, name: &str) -> bool {
        let is = |v: usize, test: &dyn Fn(&Exports) -> bool| {
            self.exports(home, v).as_ref().as_ref().is_some_and(test)
        };
        let (x, y) = (side.version(), side.other().version());
        is(MERGED, &|e| e.declares(name))
            && is(x, &|e| e.declares(name))
            && is(BASE, &|e| e.lacks(name))
            && is(y, &|e| e.lacks(name))
    }

    fn exports(&self, f: &'f FileAnalysis<'s>, v: usize) -> Rc<Option<Exports<'s>>> {
        let key = (f.path.unwrap_or_default(), v);
        if let Some(known) = self.exports.borrow().get(&key) {
            return known.clone();
        }
        let read = Rc::new(read_file(f, v));
        self.exports.borrow_mut().insert(key, read.clone());
        read
    }

    /// Whether the file at `target`, which `source` in the file at `importer`
    /// may name, is the only one it can lead to.
    fn only_target(&self, importer: &str, source: &str, target: &str) -> bool {
        let dir = directory(target);
        let stem = script_stem(target);
        let clear = |path: &str| {
            path == target || !(may_name(importer, source, path) || is_variant(path, stem))
        };
        if !self.all_in(dir, &clear) {
            return false;
        }
        // `./b` names `b.ts` before `b/index.ts`, and there `b/package.json`
        // may name another file.
        let by_directory = stem.rsplit('/').next() == Some("index")
            && spelled(importer, source).as_deref() == Some(dir);
        if !by_directory {
            return true;
        }
        self.all_in(dir, &|path| !path.ends_with("package.json"))
            && (dir.is_empty()
                || self.all_in(directory(dir), &|path| {
                    !(may_name(importer, source, path) || is_variant(path, dir))
                }))
    }

    /// Whether every file directly in `dir` is `clear`. Not when they are not
    /// all known.
    fn all_in(&self, dir: &str, clear: &dyn Fn(&str) -> bool) -> bool {
        let mut listed = self.listed.borrow_mut();
        let unchanged = listed
            .entry(dir.to_string())
            .or_insert_with_key(|dir| self.repo.files_in(dir));
        let Some(unchanged) = unchanged else {
            return false;
        };
        unchanged.iter().all(|p| clear(p))
            && self
                .files
                .iter()
                .filter(|f| !f.src[MERGED].is_empty())
                .filter_map(|f| f.path)
                .filter(|p| is_in_dir(p, dir))
                .all(clear)
    }

    /// Whether whatever `source` in the file at `importer` leads to can be read
    /// and has no `name` in any version.
    fn is_without(&self, importer: &str, source: &str, name: &str) -> bool {
        let Some(spelled) = spelled(importer, source) else {
            return false; // A package or a path alias.
        };
        let clear = |text: &str| !text.contains(STAR) && !mentions(text, name);
        let mut found = false;
        for f in self.files {
            if f.path.is_some_and(|p| may_name(importer, source, p)) {
                if !f.src.iter().all(|text| clear(text)) {
                    return false;
                }
                found |= !f.src[MERGED].is_empty();
            }
        }
        let paths: Vec<String> = [script_stem(&spelled).to_string(), join(&spelled, "index")]
            .iter()
            .flat_map(|stem| {
                SCRIPT
                    .iter()
                    .chain(&["d.ts"])
                    .map(move |e| format!("{stem}.{e}"))
            })
            .collect();
        for text in self.repo.read(&paths).into_iter().flatten() {
            if !clear(&text) {
                return false;
            }
            found = true;
        }
        found
    }

    /// Whether a JavaScript file of the merge takes `name` from `index`, and
    /// could do so on each side that has it: there, `index` passes on the file
    /// of `homes` that this side changed.
    fn is_imported(
        &self,
        index: &Index<'_, 's>,
        name: &str,
        homes: [&FileAnalysis<'s>; 2],
    ) -> bool {
        let works = SIDES.iter().zip(homes).map(|(side, home)| {
            let passed_on = read_index(index, side.version()).is_some_and(|e| {
                home.path
                    .is_some_and(|p| e.stars.iter().any(|s| names(index.path, s, p)))
            });
            (side.version(), passed_on)
        });
        let works: Vec<(usize, bool)> = works.collect();
        self.files
            .iter()
            .filter(|f| f.lang == Language::JavaScript)
            .any(|f| {
                let Some(importer) = f.path.filter(|p| *p != index.path) else {
                    return false;
                };
                let takes = |v: usize| {
                    sources_of(f, v, name).into_iter().any(|source| {
                        names(importer, source, index.path)
                            && self.only_target(importer, source, index.path)
                    })
                };
                if !takes(MERGED) {
                    return false;
                }
                let with: Vec<bool> = works
                    .iter()
                    .filter(|(v, _)| takes(*v))
                    .map(|(_, works)| *works)
                    .collect();
                !with.is_empty() && with.iter().all(|works| *works)
            })
    }
}

/// The one file of `homes` that a path of `stars`, in the file at `index`,
/// names. `None` for several: that side was ambiguous by itself.
fn only_home<'f, 's>(
    index: &str,
    stars: &[&str],
    homes: &[&'f FileAnalysis<'s>],
) -> Option<&'f FileAnalysis<'s>> {
    let mut named = homes.iter().filter(|h| {
        h.path
            .is_some_and(|p| stars.iter().any(|source| names(index, source, p)))
    });
    let home = named.next()?;
    named.next().is_none().then_some(*home)
}

/// What version `v` of `f` exports: nothing if it has no text.
fn read_file<'s>(f: &FileAnalysis<'s>, v: usize) -> Option<Exports<'s>> {
    let src = f.src[v];
    if src.trim().is_empty() {
        return Some(Exports::default());
    }
    if !f.tree_ok(v) {
        return None;
    }
    Exports::read(f.tree(v)?.root_node(), src)
}

fn read_index<'i>(index: &Index<'i, '_>, v: usize) -> Option<Exports<'i>> {
    if let Some(f) = index.file {
        return read_file(f, v);
    }
    let src = index.src[v];
    let parsed = parse_with_tree(index.lang, src).ok()?;
    Exports::read(parsed.tree.root_node(), src)
}

fn finding(index: &Index, name: &str, [ours, theirs]: [&str; 2]) -> Finding {
    let path = index.path;
    let effect = if index.lang == Language::JavaScript {
        "so importing it fails"
    } else {
        "which doesn't compile"
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::DuplicateDefinition,
        symbol: name.to_string(),
        side: None,
        message: format!(
            "`{path}` has `export *` from both `{ours}`, where ours added an export `{name}`, and \
             `{theirs}`, where theirs added one: the name is ambiguous, {effect}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, is_in_dir, FileVersions, RepoFiles};
    use super::run;
    use std::cell::Cell;

    /// A repository with only an `index.ts`, counting the calls.
    #[derive(Default)]
    struct Repo(Cell<usize>);

    impl RepoFiles for Repo {
        fn files_in(&self, dir: &str) -> Option<Vec<String>> {
            self.0.set(self.0.get() + 1);
            let index = "index.ts".to_string();
            Some(
                vec![index]
                    .into_iter()
                    .filter(|p| is_in_dir(p, dir))
                    .collect(),
            )
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            self.0.set(self.0.get() + 1);
            let text = "export * from './a';\nexport * from './b';\n";
            paths
                .iter()
                .map(|p| (p == "index.ts").then(|| text.to_string()))
                .collect()
        }
    }

    const BASE: &str = "export function old() {\n  return 1;\n}\n";

    /// The findings of a merge in which ours turns `a.ts`, and theirs `b.ts`,
    /// from [`BASE`] into the given text, then the parses and repository calls
    /// they took.
    fn check(a: &str, b: &str) -> (usize, usize, usize) {
        let versions =
            [("a.ts", a, BASE, a), ("b.ts", BASE, b, b)].map(|(path, ours, theirs, merged)| {
                FileVersions {
                    path,
                    base: BASE,
                    ours,
                    theirs,
                    merged,
                }
            });
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let repo = Repo::default();
        let mut out = Vec::new();
        run(&files, &[], Some(&repo), &mut out);
        (out.len(), parses() - before, repo.0.get())
    }

    #[test]
    fn it_costs_nothing_unless_both_sides_added_the_same_name() {
        let body = BASE.replace('1', "2");
        let run = format!("{BASE}\nexport const run = 1;\n");
        let walk = format!("{BASE}\nexport const walk = 1;\n");
        let private = format!("{BASE}\nconst run = 1;\n");
        for (name, a, b) in [
            ("only bodies", body.as_str(), body.as_str()),
            ("other names", run.as_str(), walk.as_str()),
            ("one side", run.as_str(), body.as_str()),
            ("not exported", run.as_str(), private.as_str()),
        ] {
            assert_eq!(check(a, b), (0, 0, 0), "{name}");
            assert_eq!(check(b, a), (0, 0, 0), "{name}, sides swapped");
        }
        let (found, parses, calls) = check(&run, &run);
        assert_eq!(found, 1);
        assert!(parses > 0 && calls > 0, "the counts above would miss some");
    }
}
