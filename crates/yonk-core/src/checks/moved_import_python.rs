//! Part of check 1, [`FindingKind::BrokenReference`]: one side moves a Python
//! definition or a whole module elsewhere, or stops re-exporting a name, and
//! the other side adds an import from the old place. Git merges this cleanly,
//! and the name still exists in the merge, so it does not count as deleted,
//! but the import fails.
//!
//! # What counts
//!
//! The *home* is the file that had the name or was the module. The import has
//! to be in the merged text and in the side that did not move anything, and in
//! neither the base nor the side that did.
//!
//! - **A name** (`from a.b import name`): the base and the importing side bind
//!   it at the top level of the home; the other side and the merged text don't
//!   have it there any more. Unless the home only imported it, another file of
//!   the merge has to bind it now.
//! - **A module** (`import a.b`, `from a import b`, `from a.b import name`): the
//!   file is gone, and a new file has its name or all its definitions.
//!
//! Anything unclear is left out:
//!
//! - a path that does not lead to exactly one file of the merge. Any file whose
//!   path ends like the module counts, as its directory may be an import root;
//! - an absolute import that may mean an installed or standard library: one of
//!   a plain file without a package (`import logging`), or one whose top package
//!   has no file left in the merge. Such a file is often renamed because it hid
//!   the library, and then the import works as intended;
//! - a home that may pass the name on: it mentions the name at all, or has a
//!   star import, `__getattr__`, `globals()` and the like;
//! - a home, or an `__init__.py` above it, that may hand the name to a helper
//!   that installs it (`add_deprecated_classes({..}, package=__name__)`): it
//!   uses its own `__name__` for more than a logger or `== "__main__"`, or has
//!   the name in a string. The helper itself is rarely in the merge;
//! - a name of an `__init__.py` that may be a submodule, and a module that
//!   became a package;
//! - an import in a `try` with an `except`, in a `with` that expects an
//!   exception, or under an `if` or `match`.
//!
//! An import under a plain `if TYPE_CHECKING:` is checked like any other. A
//! home that has the name only under `if TYPE_CHECKING:` still has it for such
//! an import, but not for one that runs.
//!
//! # Limits
//!
//! Only the files of the merge are known. An unchanged `a/__init__.py` that
//! binds `b` itself or has a helper do it, or an unchanged submodule with the name of a moved
//! definition, is not seen. A missing file and an empty one look the same, so a
//! module that was emptied but not deleted counts as gone. A module that became
//! an extension (`a/b.pyx`) is not seen either.
//!
//! # Cost
//!
//! No tree is walked unless a side changed a Python file that the merge did not
//! take from the other side. Then the importing side's version of each Python
//! file it changed is walked once, and the other versions only if it imports
//! from such a file.

use super::arity::py_module_paths;
use super::{
    bare_use, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Identifiers with which a module may bind names unseen.
const DYNAMIC: &[&str] = &[
    "__getattr__",
    "__dict__",
    "globals",
    "locals",
    "vars",
    "setattr",
    "exec",
];

/// Names every module has without binding them.
const MODULE_ATTRIBUTES: &[&str] = &[
    "__annotations__",
    "__builtins__",
    "__cached__",
    "__dict__",
    "__doc__",
    "__file__",
    "__loader__",
    "__name__",
    "__package__",
    "__path__",
    "__spec__",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let merge = Merge {
        files,
        opaque,
        modules: OnceCell::new(),
        replaces_modules: OnceCell::new(),
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        merge.check(side, out);
    }
}

struct Merge<'f, 'a> {
    files: &'f [FileAnalysis<'a>],
    opaque: &'f [&'f str],
    /// The Python files by the last part of their module path, with that path
    /// ([`module_path`]).
    modules: OnceCell<HashMap<&'a str, Vec<(usize, &'a str)>>>,
    /// Whether a merged file mentions `sys.modules`, so a module may exist
    /// without its file.
    replaces_modules: OnceCell<bool>,
}

/// One name of one import statement, of a file that may be a home.
struct Import<'a> {
    /// Index of the file it imports or imports from.
    home: usize,
    /// The name it takes from the home; `None` for the home itself.
    name: Option<&'a str>,
    /// The home as written, `a.b`: for `from a import b` too.
    module: String,
    /// `from a import b` with the home `b`, which `a` could bind itself.
    from_parent: bool,
    context: Context,
}

impl<'a> Import<'a> {
    fn key(&self) -> (usize, Option<&'a str>) {
        (self.home, self.name)
    }
}

/// Where an import statement is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// It runs, and nothing handles its failure.
    Plain,
    /// In the body of a plain `if TYPE_CHECKING:`.
    Typing,
    /// It may fail on purpose or not run.
    Guarded,
}

/// How a home lost a name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gone {
    Fully,
    /// It is still imported under `if TYPE_CHECKING:`.
    AtRuntime,
}

/// What binds a name at the top level of a module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Import,
    /// A definition or an assignment.
    Own,
}

/// The files of the merge a module may be.
enum Found {
    Nothing,
    One(usize),
    Unsure,
}

impl<'a> Merge<'_, 'a> {
    /// Report the imports that broke because `side` moved something.
    fn check(&self, side: MergeSide, out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let homes: HashSet<usize> = (0..self.files.len())
            .filter(|&i| {
                self.files.get(i).is_some_and(|f| {
                    readable(f)
                        && !f.src[BASE].is_empty()
                        && !f.src[y].is_empty()
                        && f.src[x] != f.src[BASE]
                        && f.src[MERGED] != f.src[y]
                })
            })
            .collect();
        if homes.is_empty() {
            return;
        }
        // Whether a file other than the home binds the name now.
        let mut bound: HashMap<(usize, &'a str), bool> = HashMap::new();
        // Whether a home was moved as a whole.
        let mut moved: HashMap<usize, bool> = HashMap::new();
        for (file, f) in self.files.iter().enumerate() {
            let text = f.src[MERGED];
            if text.is_empty()
                || f.src[y] == f.src[BASE]
                || f.src[y] == f.src[x]
                || !readable(f)
                || text.contains("importorskip")
                || text.contains("sys.modules")
            {
                continue;
            }
            let read = |v: usize| self.imports(file, v, &homes);
            let Some(new) = read(y).filter(|new| !new.is_empty()) else {
                continue;
            };
            let (Some(merged), Some(base), Some(old)) = (read(MERGED), read(BASE), read(x)) else {
                continue;
            };
            let has = |list: &[Import<'a>], key| list.iter().any(|i| i.key() == key);
            let added: Vec<&Import> = merged
                .iter()
                .filter(|i| {
                    let key = i.key();
                    has(&new, key) && !has(&base, key) && !has(&old, key)
                })
                .collect();
            let mut done = HashSet::new();
            for import in &added {
                let home = import.home;
                let same = || added.iter().filter(|i| i.key() == import.key());
                if same().any(|i| i.context == Context::Guarded) {
                    continue;
                }
                // The side that deleted the file still imports it: then it may
                // exist in a way that is not seen.
                let deleted = self
                    .files
                    .get(home)
                    .is_some_and(|h| h.src[MERGED].is_empty());
                if deleted && old.iter().any(|i| i.home == home) {
                    continue;
                }
                let module_gone = *moved
                    .entry(home)
                    .or_insert_with(|| self.module_moved(home, x))
                    && import.name.map_or(true, |n| self.mentions_bare(home, y, n))
                    && (!same().any(|i| i.from_parent) || self.parent_lacks(home, y));
                let (symbol, message, names) = if module_gone {
                    let Some((parent, name)) = split_module(&import.module) else {
                        continue;
                    };
                    let names = added
                        .iter()
                        .filter(|i| i.home == home)
                        .filter_map(|i| i.name)
                        .collect();
                    (name, moved_message(side, name, parent), names)
                } else if let Some(name) = import.name {
                    let gone = self.name_moved(home, name, (x, y), &mut bound);
                    let breaks = match gone {
                        Some(Gone::Fully) => true,
                        Some(Gone::AtRuntime) => same().any(|i| i.context == Context::Plain),
                        None => false,
                    };
                    if !breaks {
                        continue;
                    }
                    let message = moved_message(side, name, &import.module);
                    (name, message, vec![name])
                } else {
                    continue;
                };
                let reported = out.iter().any(|o| {
                    o.kind == FindingKind::BrokenReference
                        && o.path.as_deref() == f.path
                        && (o.symbol == symbol || names.contains(&o.symbol.as_str()))
                });
                if !done.insert((home, symbol)) || reported {
                    continue;
                }
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: symbol.to_string(),
                    side: Some(side),
                    message,
                });
            }
        }
    }

    /// The imports of version `v` of `file` that lead to one of `homes`, except
    /// itself. `None` if it can't be read.
    fn imports(&self, file: usize, v: usize, homes: &HashSet<usize>) -> Option<Vec<Import<'a>>> {
        let f = self.files.get(file)?;
        let (path, src) = (f.path?, f.src[v]);
        let tree = f.tree(v)?;
        let mut out = Vec::new();
        walk(&tree, |node| {
            let from = match node.kind() {
                "import_statement" => None,
                "import_from_statement" => match node.child_by_field_name("module_name") {
                    Some(module) => Some(module),
                    None => return,
                },
                _ => return,
            };
            let place = from.map(|module| Place::of(module, path, src));
            let mut context = None;
            let mut cursor = node.walk();
            for item in node.children_by_field_name("name", &mut cursor) {
                let target = match item.kind() {
                    "aliased_import" => item.child_by_field_name("name"),
                    _ => Some(item),
                };
                let Some(target) = target else { continue };
                let import = match &place {
                    None => Place::of(target, path, src).and_then(|p| self.whole(p, path)),
                    Some(Some(place)) => {
                        text(target, src).and_then(|name| self.part(place, name, path))
                    }
                    Some(None) => None,
                };
                let Some(mut import) = import else { continue };
                if import.home == file || !homes.contains(&import.home) {
                    continue;
                }
                import.context = *context.get_or_insert_with(|| context_of(node, src));
                out.push(import);
            }
        });
        Some(out)
    }

    /// `import place`.
    fn whole(&self, place: Place, importer: &str) -> Option<Import<'a>> {
        match self.find(&place, importer) {
            Found::One(home) => Some(Import {
                home,
                name: None,
                module: place.written,
                from_parent: false,
                context: Context::Plain,
            }),
            _ => None,
        }
    }

    /// `from place import name`: the module `place.name`, else a name there.
    fn part(&self, place: &Place, name: &'a str, importer: &str) -> Option<Import<'a>> {
        let module = place.child(name);
        match self.find(&module, importer) {
            Found::One(home) => Some(Import {
                home,
                name: None,
                module: module.written,
                from_parent: true,
                context: Context::Plain,
            }),
            Found::Unsure => None,
            Found::Nothing => match self.find(place, importer) {
                Found::One(home) => Some(Import {
                    home,
                    name: Some(name),
                    module: place.written.clone(),
                    from_parent: false,
                    context: Context::Plain,
                }),
                _ => None,
            },
        }
    }

    fn find(&self, place: &Place, importer: &str) -> Found {
        let modules = self.modules.get_or_init(|| {
            let mut modules: HashMap<&str, Vec<(usize, &str)>> = HashMap::new();
            for (i, f) in self.files.iter().enumerate() {
                if f.lang != Language::Python {
                    continue;
                }
                if let Some(module) = f.path.and_then(module_path) {
                    modules
                        .entry(last_part(module))
                        .or_default()
                        .push((i, module));
                }
            }
            modules
        });
        let Some(named) = modules.get(last_part(&place.path)) else {
            return Found::Nothing;
        };
        let mut found = named.iter().filter_map(|&(i, module)| {
            let root = module.strip_suffix(place.path.as_str())?;
            let whole = root.is_empty() || (place.absolute && root.ends_with('/'));
            whole.then_some((i, root))
        });
        match (found.next(), found.next()) {
            (None, _) => Found::Nothing,
            (Some((i, root)), None)
                if is_root(root, place, importer) && !self.may_be_library(i, root, place) =>
            {
                Found::One(i)
            }
            _ => Found::Unsure,
        }
    }

    /// Whether the absolute import of `place`, which leads to `file` under
    /// `root`, may mean an installed or standard library in the merge.
    fn may_be_library(&self, file: usize, root: &str, place: &Place) -> bool {
        if !place.absolute {
            return false;
        }
        let Some(f) = self.files.get(file) else {
            return true;
        };
        let exists = !f.src[MERGED].is_empty();
        let Some((top, _)) = place.path.split_once('/') else {
            // Only a package that is still there surely hides a library.
            return !exists || !f.path.is_some_and(is_init);
        };
        // The top package still has a file.
        !exists
            && !self.files.iter().any(|g| {
                is_source(g)
                    && !g.src[MERGED].is_empty()
                    && g.path
                        .and_then(|p| p.strip_prefix(root))
                        .and_then(|p| p.strip_prefix(top))
                        .is_some_and(|rest| rest.starts_with('/'))
            })
    }

    /// Whether `x` moved the whole module `home` to a new file.
    fn module_moved(&self, home: usize, x: usize) -> bool {
        let Some(f) = self.files.get(home) else {
            return false;
        };
        let Some(module) = f.path.filter(|p| !is_init(p)).and_then(module_path) else {
            return false;
        };
        if !f.src[x].is_empty() || !f.src[MERGED].is_empty() || !self.surely_gone(home) {
            return false;
        }
        let defs: Vec<&String> = f.defs[BASE]
            .keys()
            .filter(|name| !name.contains(['.', '/']))
            .collect();
        self.files.iter().any(|g| {
            is_source(g)
                && g.src[BASE].is_empty()
                && !g.src[x].is_empty()
                && !g.src[MERGED].is_empty()
                && (g.path.and_then(module_path).map(last_part) == Some(last_part(module))
                    || (!defs.is_empty()
                        && defs
                            .iter()
                            .all(|d| [x, MERGED].iter().all(|&v| g.defs[v].contains_key(*d)))))
        })
    }

    /// Whether nothing takes the place of the deleted module `home`: a package
    /// with its name, an entry in `sys.modules`, or a helper that a package
    /// above it calls.
    fn surely_gone(&self, home: usize) -> bool {
        let path = self.files.get(home).and_then(|f| f.path);
        let Some(module) = path.and_then(module_path) else {
            return false;
        };
        let package = path.is_some_and(|p| !is_init(p))
            && self.files.iter().any(|f| {
                f.path
                    .and_then(|p| p.strip_prefix(module))
                    .is_some_and(|rest| rest.starts_with('/'))
            });
        !package
            && !self.packages_may_forward(home)
            && !*self.replaces_modules.get_or_init(|| {
                let merged = self.files.iter().map(|f| f.src[MERGED]);
                merged
                    .chain(self.opaque.iter().copied())
                    .any(|text| text.contains("sys.modules"))
            })
    }

    /// Whether an `__init__.py` above the module `home` may have a helper put
    /// another module in its place, or in that of a package between them.
    fn packages_may_forward(&self, home: usize) -> bool {
        let path = self.files.get(home).and_then(|f| f.path);
        let Some(module) = path.and_then(module_path) else {
            return true;
        };
        self.files.iter().any(|f| {
            let Some(package) = f.path.filter(|p| is_init(p)).and_then(module_path) else {
                return false;
            };
            let inner = match package {
                "" => Some(module),
                _ => module
                    .strip_prefix(package)
                    .and_then(|m| m.strip_prefix('/')),
            };
            inner.is_some_and(|inner| {
                !inner.is_empty()
                    && (!readable(f)
                        || hands_over_itself(f, MERGED)
                        || inner.split('/').any(|part| hands_over(f, MERGED, part)))
            })
        })
    }

    /// Whether the package of the module `home` surely has no name of its own
    /// that hides that the module is gone, as far as the merge shows.
    fn parent_lacks(&self, home: usize, y: usize) -> bool {
        let Some(module) = self
            .files
            .get(home)
            .and_then(|f| f.path)
            .and_then(module_path)
        else {
            return false;
        };
        let package = module.rsplit_once('/').map_or("", |(dir, _)| dir);
        self.files
            .iter()
            .filter(|f| {
                f.path
                    .is_some_and(|p| is_init(p) && module_path(p) == Some(package))
            })
            .all(|f| {
                readable(f)
                    && !is_dynamic(f, MERGED)
                    && [y, MERGED]
                        .iter()
                        .all(|&v| f.bare_refs(v, last_part(module)) == Some(0))
            })
    }

    fn mentions_bare(&self, file: usize, v: usize, name: &str) -> bool {
        self.files
            .get(file)
            .and_then(|f| f.bare_refs(v, name))
            .is_some_and(|n| n > 0)
    }

    /// How `home` lost `name`, which `x` moved; `None` if it may still have it,
    /// or never had it.
    fn name_moved(
        &self,
        home: usize,
        name: &'a str,
        (x, y): (usize, usize),
        bound: &mut HashMap<(usize, &'a str), bool>,
    ) -> Option<Gone> {
        if MODULE_ATTRIBUTES.contains(&name) {
            return None;
        }
        let f = self.files.get(home)?;
        let gone = gone(f, MERGED, name)?;
        gone_in_side(f, x, name)?;
        let was = binding(f, BASE, name)?;
        binding(f, y, name)?;
        if f.src[MERGED].is_empty() {
            if !self.surely_gone(home) {
                return None;
            }
        } else if self.packages_may_forward(home) {
            return None;
        }
        if f.path.is_some_and(is_init) && self.may_be_submodule(home, name, y) {
            return None;
        }
        let elsewhere = was == Binding::Import
            || *bound.entry((home, name)).or_insert_with(|| {
                self.files.iter().enumerate().any(|(i, g)| {
                    i != home
                        && is_source(g)
                        && [MERGED, x].iter().all(|&v| {
                            g.src[v].contains(name) && g.tree_ok(v) && binding(g, v, name).is_some()
                        })
                })
            });
        elsewhere.then_some(gone)
    }

    /// Whether the package whose `__init__.py` is `home` may have a submodule
    /// `name`, which can be imported whatever the file says.
    fn may_be_submodule(&self, home: usize, name: &str, y: usize) -> bool {
        let Some(f) = self.files.get(home) else {
            return true;
        };
        let Some(package) = f.path.and_then(module_path) else {
            return true;
        };
        let in_merge = self.files.iter().filter_map(|f| f.path).any(|p| {
            let inner = match package {
                "" => Some(p),
                _ => p.strip_prefix(package).and_then(|p| p.strip_prefix('/')),
            };
            inner
                .and_then(|p| p.strip_prefix(name))
                .is_some_and(|rest| rest.starts_with(['/', '.']))
        });
        in_merge || [BASE, y].iter().any(|&v| imports_submodule(f, v, name))
    }
}

/// A module an import names.
struct Place {
    /// Its path without `.py`: from the root of the repository, or for an
    /// absolute import from the unknown directory it is looked up in.
    path: String,
    absolute: bool,
    /// As in the source, without spaces.
    written: String,
}

impl Place {
    /// The module `node` (a dotted name or a relative import) names in the file
    /// at `importer`.
    fn of(node: Node, importer: &str, src: &str) -> Option<Place> {
        let candidates = py_module_paths(node, importer, src)?;
        let package = candidates.iter().find(|p| is_init(p))?;
        Some(Place {
            path: module_path(package)?.to_string(),
            absolute: node.kind() == "dotted_name",
            written: text(node, src)?.split_whitespace().collect(),
        })
    }

    fn child(&self, name: &str) -> Place {
        let join = |parent: &str, separator: &str| match parent {
            "" => name.to_string(),
            _ if parent.ends_with(separator) => format!("{parent}{name}"),
            _ => format!("{parent}{separator}{name}"),
        };
        Place {
            path: join(&self.path, "/"),
            absolute: self.absolute,
            written: join(&self.written, "."),
        }
    }
}

/// Whether `root`, the path before that of the module `place` (`""` or with a
/// `/` at its end), is a directory that `importer` surely imports from: the top
/// of the repository, a directory above the importer, or `src` in one of them.
/// A module without a package is only looked for at the top.
fn is_root(root: &str, place: &Place, importer: &str) -> bool {
    if matches!(root, "" | "src/") {
        return true;
    }
    let above = match root.strip_suffix("src/") {
        Some(above) if above.ends_with('/') => above,
        _ => root,
    };
    place.path.contains('/') && (importer.starts_with(root) || importer.starts_with(above))
}

/// Whether `f` is a `.py` file, not a stub.
fn is_source(f: &FileAnalysis) -> bool {
    f.lang == Language::Python && f.path.is_some_and(|p| p.ends_with(".py"))
}

/// Whether every version of the Python file `f` can be read in full.
fn readable(f: &FileAnalysis) -> bool {
    is_source(f) && [BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v))
}

fn is_init(path: &str) -> bool {
    path == "__init__.py" || path.ends_with("/__init__.py")
}

/// `a/b.py` and `a/b/__init__.py` -> `a/b`; the top `__init__.py` -> ``.
fn module_path(path: &str) -> Option<&str> {
    let module = path
        .strip_suffix(".py")
        .or_else(|| path.strip_suffix(".pyi"))?;
    if module == "__init__" {
        return Some("");
    }
    Some(module.strip_suffix("/__init__").unwrap_or(module))
}

fn last_part(module: &str) -> &str {
    module.rsplit('/').next().unwrap_or(module)
}

/// `a.b.c` -> `a.b` and `c`, `..c` -> `..` and `c`; `None` for `c`.
fn split_module(written: &str) -> Option<(&str, &str)> {
    let (parent, name) = written.rsplit_once('.')?;
    if parent.bytes().all(|b| b == b'.') {
        return Some((written.strip_suffix(name).unwrap_or(parent), name));
    }
    Some((parent, name))
}

fn moved_message(side: MergeSide, name: &str, module: &str) -> String {
    format!(
        "{} moved `{name}` out of `{module}`, but {} added an import of it from there",
        side.name(),
        side.other().name(),
    )
}

/// Whether version `v` of `f` may bind names that can't be seen.
fn is_dynamic(f: &FileAnalysis, v: usize) -> bool {
    let src = f.src[v];
    if src.contains("sys.modules") || DYNAMIC.iter().any(|name| f.refs(v, name) != Some(0)) {
        return true;
    }
    if !src.contains('*') {
        return false;
    }
    let Some(tree) = f.tree(v) else { return true };
    let mut star = false;
    walk(&tree, |n| star |= n.kind() == "wildcard_import");
    star
}

/// Whether version `v` of `f` may let a helper change the module: it uses its
/// own name, as `__name__` or in a string, for more than a logger or a
/// comparison (`__name__ == "__main__"`).
fn hands_over_itself(f: &FileAnalysis, v: usize) -> bool {
    let src = f.src[v];
    let Some(tree) = f.tree(v) else { return true };
    let own = f
        .path
        .and_then(module_path)
        .map_or(String::new(), |module| module.replace('/', "."));
    let is_own = |written: &str| {
        !written.is_empty()
            && own
                .strip_suffix(written)
                .is_some_and(|root| root.is_empty() || root.ends_with('.'))
    };
    let mut found = false;
    walk(&tree, |n| {
        let itself = match n.kind() {
            "identifier" => {
                matches!(text(n, src), Some("__name__" | "__package__" | "__spec__")) && bare_use(n)
            }
            "string" => {
                is_value(n)
                    && text(n, src).is_some_and(|t| {
                        is_own(
                            t.trim_start_matches(char::is_alphabetic)
                                .trim_matches(['"', '\'']),
                        )
                    })
            }
            _ => false,
        };
        found |= itself && !is_harmless(n, src);
    });
    found
}

/// Whether `node`, the name of its module, is compared or the only argument of
/// a call that makes a logger (`logging.getLogger(__name__)`).
fn is_harmless(node: Node, src: &str) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        "comparison_operator" => true,
        "argument_list" => {
            parent.named_child_count() == 1
                && parent
                    .parent()
                    .and_then(|call| call.child_by_field_name("function"))
                    .and_then(|function| text(function, src))
                    .is_some_and(|t| t.to_ascii_lowercase().ends_with("logger"))
        }
        _ => false,
    }
}

/// Whether version `v` of `f` has `name` as a word of a string or as the name
/// of a keyword argument, with which a helper could bind it.
fn hands_over(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let src = f.src[v];
    if !src.contains(name) {
        return false;
    }
    let Some(tree) = f.tree(v) else { return true };
    let mut found = false;
    walk(&tree, |n| {
        found |= match n.kind() {
            "string" => {
                is_value(n)
                    && text(n, src).is_some_and(|t| {
                        t.split(|c: char| !c.is_alphanumeric() && c != '_')
                            .any(|word| word == name)
                    })
            }
            "keyword_argument" => {
                n.child_by_field_name("name").and_then(|k| text(k, src)) == Some(name)
            }
            _ => false,
        };
    });
    found
}

/// Whether the code can use the string `node`: it is not a docstring or a
/// quoted type annotation.
fn is_value(node: Node) -> bool {
    let mut above = node.parent();
    while let Some(n) = above {
        match n.kind() {
            "concatenated_string" => {}
            "expression_statement" | "type" => return false,
            _ => break,
        }
        above = n.parent();
    }
    // Deeper in an annotation: `list["T"]`.
    while let Some(n) = above {
        match n.kind() {
            "type" => return false,
            kind if kind.ends_with("_statement") || kind == "call" => return true,
            _ => above = n.parent(),
        }
    }
    true
}

/// How version `v` of `f` lacks `name`; `None` if it may have it.
fn gone(f: &FileAnalysis, v: usize, name: &str) -> Option<Gone> {
    if is_dynamic(f, v) || hands_over_itself(f, v) || hands_over(f, v, name) {
        return None;
    }
    if f.bare_refs(v, name)? == 0 {
        return Some(Gone::Fully);
    }
    let src = f.src[v];
    let tree = f.tree(v)?;
    let (mut imported, mut other) = (false, false);
    walk(&tree, |n| {
        if n.kind() != "identifier" || text(n, src) != Some(name) || !bare_use(n) {
            return;
        }
        match typing_use(n, src) {
            Some(import) => imported |= import,
            None => other = true,
        }
    });
    (imported && !other).then_some(Gone::AtRuntime)
}

/// [`gone`] for the side that moved the name, where only that matters.
fn gone_in_side(f: &FileAnalysis, x: usize, name: &str) -> Option<()> {
    // The usual case: the merge took the side's version.
    if f.src[x] == f.src[MERGED] {
        return Some(());
    }
    gone(f, x, name).map(|_| ())
}

/// Whether the identifier `node` is in an import under `if TYPE_CHECKING:`
/// (`Some(true)`) or in a type annotation (`Some(false)`).
fn typing_use(node: Node, src: &str) -> Option<bool> {
    let mut annotation = false;
    let mut above = node.parent();
    while let Some(n) = above {
        match n.kind() {
            "import_statement" | "import_from_statement" => {
                return (context_of(n, src) == Context::Typing).then_some(true);
            }
            "type" => annotation = true,
            // `type name = int` binds the name.
            "type_alias_statement" => return None,
            _ => {}
        }
        above = n.parent();
    }
    annotation.then_some(false)
}

/// What surely binds `name` at the top level of version `v` of `f`.
fn binding(f: &FileAnalysis, v: usize, name: &str) -> Option<Binding> {
    let src = f.src[v];
    let tree = f.tree(v)?;
    let named = |n: Node, field: &str| {
        n.child_by_field_name(field)
            .is_some_and(|n| text(n, src) == Some(name))
    };
    let mut found = None;
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let binds = match statement.kind() {
            "function_definition" | "class_definition" => {
                named(statement, "name").then_some(Binding::Own)
            }
            "decorated_definition" => statement
                .child_by_field_name("definition")
                .is_some_and(|d| named(d, "name"))
                .then_some(Binding::Own),
            "expression_statement" => statement
                .named_child(0)
                .is_some_and(|a| {
                    a.kind() == "assignment"
                        && a.child_by_field_name("right").is_some()
                        && named(a, "left")
                })
                .then_some(Binding::Own),
            "import_statement" | "import_from_statement" => {
                let from = statement.kind() == "import_from_statement";
                let mut items = statement.walk();
                let binds = statement
                    .children_by_field_name("name", &mut items)
                    .any(|item| match item.kind() {
                        "aliased_import" => named(item, "alias"),
                        // `import a.b` binds `a`.
                        _ => {
                            let first = item.named_child(0);
                            (from || item.named_child_count() == 1)
                                && first.is_some_and(|n| text(n, src) == Some(name))
                        }
                    });
                binds.then_some(Binding::Import)
            }
            "delete_statement" if text(statement, src).map_or(true, |t| t.contains(name)) => {
                return None;
            }
            _ => None,
        };
        // An own definition beside an import needs the stronger proof.
        if binds.is_some() && found != Some(Binding::Own) {
            found = binds;
        }
    }
    found
}

/// Whether version `v` of the `__init__.py` `f` has an import that says `name`
/// is a submodule: `from .name import ..`, `from . import name`, `import
/// a.name`, `from a import name`.
fn imports_submodule(f: &FileAnalysis, v: usize, name: &str) -> bool {
    let src = f.src[v];
    let (Some(tree), Some(path)) = (f.tree(v), f.path) else {
        return true;
    };
    let package = module_path(path).map_or("", last_part);
    let ends_with = |n: Node, part: &str| {
        text(n, src).is_some_and(|t| t.rsplit('.').next().map(str::trim) == Some(part))
    };
    let mut found = false;
    walk(&tree, |n| match n.kind() {
        "import_statement" | "import_from_statement" => {
            let module = n.child_by_field_name("module_name");
            found |= module.is_some_and(|m| ends_with(m, name));
            // `.` and the package's own name hold submodules.
            let own = module.map_or(true, |m| ends_with(m, "") || ends_with(m, package));
            let mut cursor = n.walk();
            for item in n.children_by_field_name("name", &mut cursor) {
                let target = item.child_by_field_name("name").unwrap_or(item);
                found |= own && ends_with(target, name);
            }
        }
        _ => {}
    });
    found
}

fn context_of(import: Node, src: &str) -> Context {
    let mut context = Context::Plain;
    let mut child = import;
    while let Some(n) = child.parent() {
        let guarded = match n.kind() {
            "try_statement" => {
                let mut cursor = n.walk();
                let mut clauses = n.children(&mut cursor);
                clauses.any(|c| c.kind().starts_with("except"))
            }
            "with_statement" => {
                let mut cursor = n.walk();
                let clause = n
                    .children(&mut cursor)
                    .find(|c| c.kind() == "with_clause")
                    .and_then(|c| text(c, src));
                // `pytest.raises`, `assertRaises`, `contextlib.suppress`
                clause.map_or(true, |t| {
                    ["suppress", "aises", "ImportError", "ModuleNotFoundError"]
                        .iter()
                        .any(|word| t.contains(word))
                })
            }
            "if_statement" => {
                context = Context::Typing;
                !is_typing_body(n, child, src)
            }
            "match_statement" => true,
            _ => false,
        };
        if guarded {
            return Context::Guarded;
        }
        child = n;
    }
    context
}

/// Whether `body` is that of `statement`, a plain `if TYPE_CHECKING:` without
/// another branch.
fn is_typing_body(statement: Node, body: Node, src: &str) -> bool {
    let field = |name: &str| statement.child_by_field_name(name);
    field("consequence") == Some(body)
        && field("alternative").is_none()
        && matches!(
            field("condition").and_then(|c| text(c, src)),
            Some("TYPE_CHECKING" | "typing.TYPE_CHECKING")
        )
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}
