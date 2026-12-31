//! Following a name that a TypeScript or JavaScript file imports through index
//! files that the merge did not change, to the file of the merge that has it.
//!
//! The checks only get the files that the merge changed. So when one side
//! renames a type in `platform.d.ts` and the other imports it from `../types`,
//! whose unchanged `index.ts` passes it on, nothing connects the two. A
//! [`Follower`] reads such files from the merged tree. It understands
//! `export { a as b } from`, `export * from`, and an import that is exported
//! again.
//!
//! It gives an answer only if every step is certain. It gives none when:
//!
//! - the import is a package: only relative paths and the `paths` and `baseUrl`
//!   of the nearest `tsconfig.json` are followed, and that config and all it
//!   extends must be readable and not changed by the merge;
//! - a path fits no file, or more than one, or a folder with a `package.json`;
//! - a file on the way can't be read or parsed, declares the name itself, or
//!   was changed by the merge and does not have the name we look for;
//! - two `export *` give the name, or one leads to a file we can't follow;
//! - the name passes through more than [`MAX_STEPS`] files, or comes back to
//!   one that is still being followed;
//! - the repository can't say which files the merge has
//!   ([`RepoFiles::in_merged_tree`]), as in the merge driver.

use super::keys_ecma::{binding, declares, stems, Binding};
use super::{mentions, node_field, parse_with_tree, plain_string, FileAnalysis, RepoFiles};
use super::{MAX_FILE_BYTES, MERGED};
use crate::refactor::{tsconfig_links, Project, SourceFile};
use crate::Language;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use tree_sitter::{Node, Tree};

/// The most files that may pass a name on.
const MAX_STEPS: usize = 5;

/// The most questions to the repository in one merge: each may list its tree.
const MAX_ASKED: usize = 48;

/// The most configs that one `tsconfig.json` may link to.
const MAX_CONFIGS: usize = 16;

/// What an import can name without its extension.
const EXTENSIONS: [&str; 11] = [
    "ts", "tsx", "mts", "cts", "d.ts", "d.mts", "d.cts", "js", "jsx", "mjs", "cjs",
];

/// Where a file gets what it exports under some name.
pub(super) enum Export<'a> {
    /// From itself, or it is not clear.
    Unclear,
    /// What another file exports as `name`.
    From { name: &'a str, source: &'a str },
    /// Not said: from one of these `export * from`, if at all.
    Stars(Vec<&'a str>),
}

/// The [`Export`] called `name` of a file without syntax errors.
pub(super) fn export<'a>(tree: &Tree, src: &'a str, name: &str) -> Export<'a> {
    // `export { "a" as "b" }` is allowed.
    let unquoted = |text: &'a str| text.trim_matches(['"', '\'']);
    let mut from = None;
    let mut stars = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() != "export_statement" {
            // A declaration file may export it without saying so.
            if declares(statement, src, name) {
                return Export::Unclear;
            }
            continue;
        }
        let source = statement
            .child_by_field_name("source")
            .map(|s| plain_string(s, src).unwrap_or_default());
        let mut c = statement.walk();
        for part in statement.children(&mut c) {
            match part.kind() {
                "*" => stars.extend(source),
                "namespace_export" => {
                    let space = part.named_child(0).and_then(|n| src.get(n.byte_range()));
                    if space.map(unquoted) == Some(name) {
                        return Export::Unclear;
                    }
                }
                "export_clause" => {
                    let mut c = part.walk();
                    for spec in part.named_children(&mut c) {
                        let Some(original) = clause_name(spec, "name", src) else {
                            continue;
                        };
                        if clause_name(spec, "alias", src).unwrap_or(original) != name {
                            continue;
                        }
                        let found = match source {
                            Some(source) => (original, source),
                            None => match binding(tree, src, original) {
                                Some(Binding::Import { imported, source }) => (imported, source),
                                _ => return Export::Unclear,
                            },
                        };
                        if from.replace(found).is_some() {
                            return Export::Unclear;
                        }
                    }
                }
                _ if declares(part, src, name) => return Export::Unclear,
                _ => {}
            }
        }
    }
    match from {
        Some((name, source)) => Export::From { name, source },
        None => Export::Stars(stars),
    }
}

/// A name in an `export_specifier`, which may be quoted.
fn clause_name<'a>(spec: Node, field: &str, src: &'a str) -> Option<&'a str> {
    node_field(spec, field, src).map(|n| n.trim_matches(['"', '\'']))
}

/// What a file exports under some name.
enum Found {
    /// What the merge's file of this index exports under this name.
    Home(usize, String),
    /// Nothing.
    Absent,
    Unclear,
}

/// The file that an import names.
#[derive(Clone)]
enum Place {
    /// One of the merge, by its index.
    Merge(usize),
    /// One that the merge did not change, by its path.
    Repo(String),
}

/// Follows imports from one merge's files.
pub(super) struct Follower<'r, 'a> {
    files: &'r [&'r FileAnalysis<'a>],
    /// The path of every file of the merge, also of those not in `files`.
    changed: &'r HashSet<&'r str>,
    repo: &'r dyn RepoFiles,
    asked: Cell<usize>,
    /// The file that each import names, by the importer's folder and source.
    places: RefCell<HashMap<(String, String), Option<Place>>>,
    /// The unchanged files read so far.
    texts: RefCell<HashMap<String, Option<Rc<str>>>>,
    /// The TypeScript project of each folder.
    projects: RefCell<HashMap<String, Option<Rc<Project>>>>,
}

/// One search: what it looks for and the files it has been to.
struct Search<'s> {
    /// Whether the merge's file of this index has the thing looked for, and
    /// exports it under this name.
    is_home: &'s dyn Fn(usize, &str) -> bool,
    /// By path and name; true once the file is known not to export it.
    seen: HashMap<(String, String), bool>,
}

impl<'r, 'a> Follower<'r, 'a> {
    pub(super) fn new(
        files: &'r [&'r FileAnalysis<'a>],
        changed: &'r HashSet<&'r str>,
        repo: &'r dyn RepoFiles,
    ) -> Self {
        Follower {
            files,
            changed,
            repo,
            asked: Cell::new(0),
            places: RefCell::default(),
            texts: RefCell::default(),
            projects: RefCell::default(),
        }
    }

    /// The file of the merge, and its name there, of what the file at
    /// `importer` imports as `name` from `source`. `None` unless that is
    /// certain and `is_home` accepts it.
    pub(super) fn follow(
        &self,
        importer: &str,
        (name, source): (&str, &str),
        is_home: &dyn Fn(usize, &str) -> bool,
    ) -> Option<(usize, String)> {
        let mut search = Search {
            is_home,
            seen: HashMap::new(),
        };
        let places = self.places(importer, &[source]);
        match self.exported(places.first()?.as_ref()?, name, 1, &mut search) {
            Found::Home(home, name) => Some((home, name)),
            Found::Absent | Found::Unclear => None,
        }
    }

    /// What `place`, the `step`th file on the way, exports as `name`.
    fn exported(&self, place: &Place, name: &str, step: usize, search: &mut Search) -> Found {
        match place {
            Place::Merge(i) => {
                if (search.is_home)(*i, name) {
                    return Found::Home(*i, name.to_string());
                }
                // It may only be passed by: a changed file is not followed.
                let absent = self.files.get(*i).is_some_and(|f| {
                    let src = f.src[MERGED];
                    let stars = |tree: &Tree| export(tree, src, name);
                    !may_export(src, name)
                        || f.tree_ok(MERGED)
                            && f.tree(MERGED).is_some_and(
                                |t| matches!(stars(&t), Export::Stars(s) if s.is_empty()),
                            )
                });
                if absent {
                    Found::Absent
                } else {
                    Found::Unclear
                }
            }
            Place::Repo(path) => {
                let key = (path.clone(), name.to_string());
                match search.seen.insert(key.clone(), false) {
                    None => {}
                    Some(true) => {
                        search.seen.insert(key, true);
                        return Found::Absent;
                    }
                    Some(false) => return Found::Unclear,
                }
                let found = self.passed_on(path, name, step, search);
                if matches!(found, Found::Absent) {
                    search.seen.insert(key, true);
                }
                found
            }
        }
    }

    /// What the unchanged file at `path` exports as `name`.
    fn passed_on(&self, path: &str, name: &str, step: usize, search: &mut Search) -> Found {
        let text = self.texts.borrow().get(path).cloned().flatten();
        let Some(text) = text else {
            return Found::Unclear;
        };
        if !may_export(&text, name) {
            return Found::Absent;
        }
        // `declare module './x' { .. }` can add members to a type.
        if step > MAX_STEPS || text.contains("declare module") {
            return Found::Unclear;
        }
        let tree = Language::from_path(Path::new(path))
            .and_then(|lang| parse_with_tree(lang, &text).ok())
            .map(|parsed| parsed.tree)
            .filter(|tree| !tree.root_node().has_error());
        let Some(tree) = tree else {
            return Found::Unclear;
        };
        match export(&tree, &text, name) {
            Export::Unclear => Found::Unclear,
            Export::From { name, source } => {
                let places = self.places(path, &[source]);
                let Some(Some(place)) = places.first() else {
                    return Found::Unclear;
                };
                match self.exported(place, name, step + 1, search) {
                    // It says that the name is there.
                    Found::Absent => Found::Unclear,
                    found => found,
                }
            }
            // `export *` leaves out the default export.
            Export::Stars(_) if name == "default" => Found::Absent,
            Export::Stars(sources) => {
                let mut sole = Found::Absent;
                for place in self.places(path, &sources) {
                    let Some(place) = place else {
                        return Found::Unclear;
                    };
                    match self.exported(&place, name, step + 1, search) {
                        Found::Absent => {}
                        found @ Found::Home(..) if matches!(sole, Found::Absent) => sole = found,
                        _ => return Found::Unclear,
                    }
                }
                sole
            }
        }
    }

    /// The one file that each of `sources`, imported by the file at `importer`,
    /// names; `None` if that is not certain. Reads those files.
    fn places(&self, importer: &str, sources: &[&str]) -> Vec<Option<Place>> {
        let key = |source: &str| (folder(importer).to_string(), source.to_string());
        let mut fits: Vec<(&str, Vec<String>)> = Vec::new();
        for source in sources {
            if !self.places.borrow().contains_key(&key(source)) {
                fits.push((source, self.candidates(importer, source)));
            }
        }
        let all: Vec<String> = fits.iter().flat_map(|(_, c)| c.iter().cloned()).collect();
        let there: HashSet<String> = self.existing(&all).into_iter().flatten().collect();
        let mut wanted = Vec::new();
        for (source, candidates) in fits {
            let mut found = candidates.iter().filter(|c| there.contains(*c));
            let place = match (found.next(), found.next()) {
                (Some(path), None) if !path.ends_with("/package.json") => {
                    if self.changed.contains(path.as_str()) {
                        let at = self.files.iter().position(|f| f.path == Some(path));
                        at.map(Place::Merge)
                    } else {
                        wanted.push(path.clone());
                        Some(Place::Repo(path.clone()))
                    }
                }
                _ => None,
            };
            self.places.borrow_mut().insert(key(source), place);
        }
        self.read(wanted);
        let places = self.places.borrow();
        sources
            .iter()
            .map(|source| places.get(&key(source)).cloned().flatten())
            .collect()
    }

    /// Every path that `source`, imported by the file at `importer`, can name.
    fn candidates(&self, importer: &str, source: &str) -> Vec<String> {
        let targets = if source.starts_with('.') {
            stems(importer, source).into_iter().collect()
        } else {
            let project = self.project(folder(importer));
            let targets = project.map(|p| p.ts_targets(importer, source));
            let targets = targets.unwrap_or_default();
            let from_root = |t: &String| stems("", &format!("./{t}"));
            targets.iter().filter_map(from_root).collect::<Vec<_>>()
        };
        let mut out = Vec::new();
        for target in targets.iter().flatten() {
            // `./platform.d` names `platform.d.ts`, as `./platform` does.
            let target = target.strip_suffix(".d").unwrap_or(target);
            out.extend(EXTENSIONS.iter().map(|e| format!("{target}.{e}")));
            // The folder's `package.json` may name another entry.
            if let Some(dir) = target.strip_suffix("/index") {
                out.push(format!("{dir}/package.json"));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Those of `paths` that the merge has; `None` if unknown.
    fn existing(&self, paths: &[String]) -> Option<Vec<String>> {
        if paths.is_empty() || self.asked.get() >= MAX_ASKED {
            return None;
        }
        self.asked.set(self.asked.get() + 1);
        self.repo.in_merged_tree(paths)
    }

    /// Read the unchanged files at `paths` into `texts`.
    fn read(&self, mut paths: Vec<String>) {
        paths.sort_unstable();
        paths.dedup();
        paths.retain(|p| !self.texts.borrow().contains_key(p));
        if paths.is_empty() {
            return;
        }
        let texts = self.repo.read(&paths);
        let small = |text: Option<String>| text.filter(|t| t.len() <= MAX_FILE_BYTES);
        let texts = texts.into_iter().map(|t| small(t).map(Rc::from));
        self.texts.borrow_mut().extend(paths.into_iter().zip(texts));
    }

    /// The TypeScript project of the files in `dir`, from the nearest config.
    fn project(&self, dir: &str) -> Option<Rc<Project>> {
        if let Some(known) = self.projects.borrow().get(dir) {
            return known.clone();
        }
        let project = self.load_project(dir).map(Rc::new);
        let mut projects = self.projects.borrow_mut();
        projects.insert(dir.to_string(), project.clone());
        project
    }

    /// `None` if a config is missing, changed by the merge or can't be read.
    fn load_project(&self, dir: &str) -> Option<Project> {
        let mut names = Vec::new();
        let mut at = Some(dir);
        while let Some(dir) = at {
            for name in ["tsconfig.json", "jsconfig.json"] {
                names.push(if dir.is_empty() {
                    name.to_string()
                } else {
                    format!("{dir}/{name}")
                });
            }
            at = (!dir.is_empty()).then(|| folder(dir));
        }
        let there = self.existing(&names)?;
        let nearest = folder(names.iter().find(|n| there.contains(n))?);
        let own: Vec<String> = there
            .iter()
            .filter(|n| folder(n) == nearest)
            .cloned()
            .collect();
        let mut texts: BTreeMap<String, Rc<str>> = BTreeMap::new();
        let mut queue = own.clone();
        while let Some(path) = queue.pop() {
            if texts.contains_key(&path) {
                continue;
            }
            if texts.len() == MAX_CONFIGS || self.changed.contains(path.as_str()) {
                return None;
            }
            self.read(vec![path.clone()]);
            let text = self.texts.borrow().get(&path).cloned().flatten()?;
            for names in tsconfig_links(&path, &text) {
                let there = self.existing(&names)?;
                queue.push(names.into_iter().find(|n| there.contains(n))?);
            }
            texts.insert(path, text);
        }
        let sources: Vec<SourceFile> = texts
            .iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect();
        let project = Project::from_files(&sources);
        own.iter()
            .all(|p| project.has_tsconfig(p))
            .then_some(project)
    }
}

/// Whether a file with the text `src` may export `name`, itself or with a `*`.
fn may_export(src: &str, name: &str) -> bool {
    // A name can be written with escapes.
    src.contains('*') || src.contains("\\u") || mentions(src, name)
}

/// The folder of `path`; `""` is the root.
fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}
