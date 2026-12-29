//! A new entry point in `pyproject.toml` of a function the other side renamed
//! or removed (bead yonk-1lp83.226), or whose module it moved or deleted (bead
//! yonk-1lp83.389).
//!
//! One side adds `p = "p.cli:main"` to `[project.scripts]`; the other renames
//! `main` in `p/cli.py` to `run`. Each file merges on its own, and the
//! installed command `p`, which does `from p.cli import main`, stops with an
//! `ImportError`. So it does if the other side moves `p/cli.py` to `p/app.py`,
//! or deletes it.
//!
//! The rule: an entry `module:name` of `[project.scripts]`,
//! `[project.gui-scripts]`, an `[project.entry-points.*]` or
//! `[tool.poetry.scripts]` is in the merge and on the side that added it, not
//! under that key in base, and nowhere on the other side, which would have
//! broken it alone. The module is one file of the merge: `a/b.py` or
//! `a/b/__init__.py`, beside the `pyproject.toml` or in its `src/`. A statement
//! of the module itself binds the name in base and on the adding side. The
//! other side and the merge don't mention it any more, or don't have the file,
//! which the adding side left as it was. The finding is a
//! [`FindingKind::BrokenReference`] in the `pyproject.toml`, blaming the side
//! that took the name away.
//!
//! A wrong finding can refuse a clean merge, so the check says nothing when
//!
//! - the module is not in the merge, or could be a second file, of the merge or
//!   of the repository;
//! - the module may bind names unseen: `import *`, `__getattr__`, `globals()`,
//!   `setattr` and the like ([`DYNAMIC`]);
//! - the name is still used or bound anywhere in the module, also by an import,
//!   or was bound only in an `if` or a `try`;
//! - the module is a package that has, or may have, a submodule of that name;
//! - a `[tool.*]` table puts the packages elsewhere than beside the
//!   `pyproject.toml` or in `src/` ([`LAYOUT`]);
//! - a version of either file can't be read with certainty.
//!
//! For a module that is gone it also says nothing when
//!
//! - a file of the merge may take its place: one at that import path below any
//!   directory or with any extension (`lib/p/cli.py`, `p/cli.pyx`), one in a
//!   directory of its name (`p/cli/x.py`), or a link or submodule above it;
//! - the repository has another `cli.*` beside it, or the name as a submodule
//!   (`p/cli/main.py`);
//! - a file of the merge has `sys.modules` or `__path__`;
//! - the side that took it away also changed the `setup.py` or `setup.cfg`
//!   beside the `pyproject.toml`, or a `.gitignore` above the module without
//!   moving it: the file may be generated now;
//! - the file is only empty, or there is no repository to ask, or it can't list
//!   the directory.
//!
//! Known limits. Missed are a module that was emptied; one that was deleted or
//! moved, if there is no repository or listing, or if the merge has any other
//! file at such a path (for a top-level module `cli`, any `cli.*` or `cli/`); an
//! entry of `[tool.poetry.scripts]` that is a table, one of
//! `[tool.poetry.plugins]`, `setup.py` or `setup.cfg`; an entry without `:name`;
//! a later part of `module:a.b`; and a name the module still mentions, if only
//! as a local variable. Reported by mistake is a name that another file
//! sets on the module, and one in a project whose layout only a `setup.py`, a
//! `setup.cfg` or another build file changes.
//!
//! Cost: a `pyproject.toml` is read, as text, only when a side changed it, it
//! has such a table and the other side changed a Python file. A syntax tree is
//! looked at only for the module of a new entry, if the other side changed it,
//! and the repository is read only for what would otherwise be a finding: once,
//! or for a module that is gone up to four times, one of them a listing. One of
//! those reads names the `setup.py` beside the `pyproject.toml`, so that a check
//! of a pull request, which leaves out some changed files, looks at it.

use super::{
    is_under_dir, walk, FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use super::{BASE, MAX_FILE_BYTES, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, HashSet};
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

/// Keys of the `[tool.*]` tables of build backends that say where the packages
/// are, or where they go.
const LAYOUT: &[&str] = &[
    "force-include",
    "from",
    "install-dir",
    "module-root",
    "package-dir",
    "python-source",
    "sources",
    "to",
    "where",
];

pub(super) fn run(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    for manifest in files {
        let Some(dir) = manifest_dir(manifest.path) else {
            continue;
        };
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            check(manifest, dir, side, files, analyses, repo, out);
        }
    }
}

/// Report the entries of `manifest`, in `dir`, whose name `side` took away.
fn check(
    manifest: &FileVersions,
    dir: &str,
    side: MergeSide,
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let (x, y) = (side.version(), side.other().version());
    let src = [
        manifest.base,
        manifest.ours,
        manifest.theirs,
        manifest.merged,
    ];
    let has_table = ["scripts", "entry-points"]
        .iter()
        .any(|word| src[MERGED].contains(word));
    if src[y] == src[BASE]
        || !has_table
        || src.iter().any(|s| s.len() > MAX_FILE_BYTES)
        || !analyses
            .iter()
            .any(|f| f.lang == Language::Python && f.src[x] != f.src[BASE])
    {
        return;
    }
    let (Some(new), Some(base)) = (Pyproject::parse(src[y]), Pyproject::parse(src[BASE])) else {
        return;
    };
    let mut added = new.entries;
    added.retain(|at, entry| !base.entries.get(at).is_some_and(|e| e.same(entry)));
    if added.is_empty() {
        return;
    }
    let (Some(merged), Some(old)) = (Pyproject::parse(src[MERGED]), Pyproject::parse(src[x]))
    else {
        return;
    };
    if merged.odd_layout {
        return;
    }
    let mut done = HashSet::new();
    for ((table, key), entry) in &added {
        let kept = merged.entries.get(&(table.clone(), key.clone()));
        if !kept.is_some_and(|e| e.same(entry))
            || old
                .entries
                .values()
                .chain(&old.tables)
                .any(|e| e.same(entry))
            || table
                .iter()
                .chain([key])
                .any(|k| k.contains(char::is_control))
            || !done.insert((&entry.module, &entry.name))
        {
            continue;
        }
        let places = places(dir, &entry.module);
        let mut present = files.iter().filter(|f| places.iter().any(|p| p == f.path));
        let (Some(home), None) = (present.next(), present.next()) else {
            continue;
        };
        let Some(f) = analyses.iter().find(|f| f.path == Some(home.path)) else {
            continue;
        };
        let change = if lost(f, &entry.name, (x, y)) {
            format!("renamed or removed `{}` in `{}`", entry.name, home.path)
        } else if gone(f, &entry.name, (x, y)) {
            let moved = moved_to(files, home.base, x);
            if replaced(files, home.path, &places, entry, dir, x, moved.is_some())
                || !surely_absent(home.path, &places, &entry.name, dir, files, repo)
            {
                continue;
            }
            match moved {
                Some(to) => format!("moved `{}` to `{to}`", home.path),
                None => format!("deleted `{}`", home.path),
            }
        } else {
            continue;
        };
        if elsewhere(home.path, &places, &entry.name, files, repo) {
            continue;
        }
        let table: Vec<String> = table.iter().map(|k| written(k)).collect();
        out.push(Finding {
            path: Some(manifest.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: entry.name.clone(),
            side: Some(side),
            message: format!(
                "{} {change}, but {} added `{} = \"{}:{}\"` to `[{}]`",
                side.name(),
                side.other().name(),
                written(key),
                entry.module,
                entry.attr,
                table.join("."),
            ),
        });
    }
}

// ---------------------------------------------------------------- The module

/// The directory of a file named exactly `pyproject.toml`, `""` at the root.
fn manifest_dir(path: &str) -> Option<&str> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    (name == "pyproject.toml").then_some(dir)
}

/// The files that `module` may be in the project at `dir`.
fn places(dir: &str, module: &str) -> [String; 4] {
    let module = module.replace('.', "/");
    let root = match dir {
        "" => String::new(),
        _ => format!("{dir}/"),
    };
    [
        format!("{root}{module}.py"),
        format!("{root}{module}/__init__.py"),
        format!("{root}src/{module}.py"),
        format!("{root}src/{module}/__init__.py"),
    ]
}

/// Whether the module `f` surely had `name` in base and in version `y`, and
/// surely has not in version `x` and in the merge.
fn lost(f: &FileAnalysis, name: &str, (x, y): (usize, usize)) -> bool {
    f.lang == Language::Python
        && f.src[x] != f.src[BASE]
        && f.src[MERGED] != f.src[y]
        && [BASE, OURS, THEIRS, MERGED]
            .iter()
            .all(|&v| !f.src[v].is_empty() && f.tree_ok(v))
        // The usual case: the merge took the side's version.
        && (f.src[x] == f.src[MERGED] || lacks(f, x, name))
        && lacks(f, MERGED, name)
        && binds(f, BASE, name) == Some(true)
        && (f.src[y] == f.src[BASE] || binds(f, y, name) == Some(true))
}

/// Whether the module `f` surely had `name` in base and in version `y`, and is
/// a missing or an empty file in version `x` and in the merge.
fn gone(f: &FileAnalysis, name: &str, (x, y): (usize, usize)) -> bool {
    f.lang == Language::Python
        && f.src[x].is_empty()
        && f.src[MERGED].is_empty()
        && !f.src[BASE].is_empty()
        && f.src[y] == f.src[BASE]
        && f.tree_ok(BASE)
        && binds(f, BASE, name) == Some(true)
}

/// The only new file to which version `x` gave the text `lost`.
fn moved_to<'a>(files: &[FileVersions<'a>], lost: &str, x: usize) -> Option<&'a str> {
    let mut new = files
        .iter()
        .filter(|f| f.base.is_empty() && !f.merged.is_empty() && version(f, x) == lost);
    match (new.next(), new.next()) {
        (Some(f), None) => Some(f.path),
        _ => None,
    }
}

/// The text of the side `x` of `f`.
fn version<'a>(f: &FileVersions<'a>, x: usize) -> &'a str {
    if x == OURS {
        f.ours
    } else {
        f.theirs
    }
}

/// Whether the merge's own files leave doubt that the module of `entry`, which
/// was `home` in the project at `dir`, is gone: another file may be it, or the
/// side `x` may have changed where it comes from.
fn replaced(
    files: &[FileVersions],
    home: &str,
    places: &[String; 4],
    entry: &Entry,
    dir: &str,
    x: usize,
    moved: bool,
) -> bool {
    let module = format!("/{}", entry.module.replace('.', "/"));
    let is_module = |path: &str| {
        let path = format!("/{path}");
        let mut found = path.match_indices(&module);
        found.any(|(at, m)| {
            path.get(at + m.len()..)
                .is_some_and(|rest| rest.starts_with(['.', '/']))
        })
    };
    files.iter().any(|f| {
        let may_be_there = f.path != home && (f.base.is_empty() || !f.merged.is_empty());
        let (parent, name) = f.path.rsplit_once('/').unwrap_or(("", f.path));
        // A file above the module is a link or a submodule.
        (may_be_there
            && (is_module(f.path) || places.iter().any(|place| is_under_dir(place, f.path))))
            || f.merged.contains("sys.modules")
            || f.merged.contains("__path__")
            || (version(f, x) != f.base
                && match name {
                    "setup.py" | "setup.cfg" => parent == dir,
                    // The file may be generated now.
                    ".gitignore" => !moved && is_under_dir(home, parent),
                    _ => false,
                })
    })
}

/// Whether the repository says that `home` is not just empty, and has nothing
/// else that `from module import name` finds. `false` if that is unknown.
/// `dir` is the project's.
fn surely_absent(
    home: &str,
    places: &[String; 4],
    name: &str,
    dir: &str,
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
) -> bool {
    let Some(repo) = repo else { return false };
    // `None` is no answer: only some callers know the merge's tree.
    let kept = repo.in_merged_tree(&[home.to_string()]);
    if kept.is_some_and(|kept| kept.iter().any(|p| p == home)) {
        return false;
    }
    let Some(module) = home
        .strip_suffix("/__init__.py")
        .or_else(|| home.strip_suffix(".py"))
    else {
        return false;
    };
    let parent = module.rsplit_once('/').map_or("", |(parent, _)| parent);
    let Some(listed) = repo.files_in(parent) else {
        return false;
    };
    // `cli.so` and the like. The listing may be of a tree before the merge.
    let is_module = |path: &str| {
        path.strip_prefix(module)
            .is_some_and(|rest| rest.starts_with('.'))
    };
    if listed
        .iter()
        .any(|p| is_module(p) && !files.iter().any(|f| f.path == p))
    {
        return false;
    }
    // Without its file, the module may still be a namespace package.
    let mut asked: Vec<String> = places
        .iter()
        .filter_map(|place| place.strip_suffix("__init__.py"))
        .flat_map(|package| {
            [
                format!("{package}{name}.py"),
                format!("{package}{name}/__init__.py"),
            ]
        })
        .collect();
    let submodules = asked.len();
    // A pull request's check leaves out Python files that only the target
    // changed, until one is read: then `replaced` sees it. What an unchanged
    // `setup.py` says is no doubt, so its text is not looked at.
    asked.push(match dir {
        "" => "setup.py".to_string(),
        _ => format!("{dir}/setup.py"),
    });
    let texts = repo.read(&asked);
    texts.iter().take(submodules).all(Option::is_none)
}

/// Whether `name` may come from another file than `home`: one of the other
/// `places` of its module, or a submodule if `home` is a package.
fn elsewhere(
    home: &str,
    places: &[String; 4],
    name: &str,
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
) -> bool {
    let mut others: Vec<String> = places.iter().filter(|p| *p != home).cloned().collect();
    if let Some(package) = home.strip_suffix("__init__.py") {
        let submodule = format!("{package}{name}");
        let is_submodule = |path: &str| {
            path.strip_prefix(submodule.as_str())
                .is_some_and(|rest| rest.starts_with(['/', '.']))
        };
        if files.iter().any(|f| is_submodule(f.path)) {
            return true;
        }
        others.push(format!("{submodule}.py"));
        others.push(format!("{submodule}/__init__.py"));
    }
    // None of them is a file of the merge.
    repo.is_some_and(|repo| repo.read(&others).iter().any(Option::is_some))
}

/// Whether version `v` of `f` surely does not have `name`.
fn lacks(f: &FileAnalysis, v: usize, name: &str) -> bool {
    f.bare_refs(v, name) == Some(0) && !is_dynamic(f, v)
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

/// Whether a statement of the module itself binds `name` in version `v` of `f`.
/// `None` if it can't be read, or a `del` may take the name away again.
fn binds(f: &FileAnalysis, v: usize, name: &str) -> Option<bool> {
    let src = f.src[v];
    let tree = f.tree(v)?;
    let is_name = |n: Node| src.get(n.byte_range()) == Some(name);
    let named = |n: Node, field: &str| n.child_by_field_name(field).is_some_and(is_name);
    let mut found = false;
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        found |= match statement.kind() {
            "function_definition" | "class_definition" => named(statement, "name"),
            "decorated_definition" => statement
                .child_by_field_name("definition")
                .is_some_and(|d| named(d, "name")),
            "expression_statement" => statement.named_child(0).is_some_and(|a| {
                a.kind() == "assignment"
                    && a.child_by_field_name("right").is_some()
                    && named(a, "left")
            }),
            "import_statement" | "import_from_statement" => {
                let from = statement.kind() == "import_from_statement";
                let mut items = statement.walk();
                let mut names = statement.children_by_field_name("name", &mut items);
                names.any(|item| match item.kind() {
                    "aliased_import" => named(item, "alias"),
                    // `import a.b` binds `a`.
                    _ => {
                        (from || item.named_child_count() == 1)
                            && item.named_child(0).is_some_and(is_name)
                    }
                })
            }
            "delete_statement"
                if src
                    .get(statement.byte_range())
                    .map_or(true, |t| t.contains(name)) =>
            {
                return None;
            }
            _ => false,
        };
    }
    Some(found)
}

// ---------------------------------------------------------------- pyproject.toml

/// What an entry point refers to: `module:attr`.
#[derive(Debug)]
struct Entry {
    module: String,
    /// As written, `main` or `app.run`, without extras.
    attr: String,
    /// The first part of `attr`, which the module has to have.
    name: String,
}

impl Entry {
    /// `None` for a value without `:attr`, or that is no entry point.
    fn parse(value: &str) -> Option<Entry> {
        // `module:attr [extra]`
        let value = match value.split_once('[') {
            Some((value, extras)) if extras.trim_end().ends_with(']') => value,
            Some(_) => return None,
            None => value,
        };
        let (module, attr) = value.split_once(':')?;
        let (module, attr) = (module.trim(), attr.trim());
        let identifier = |part: &str| {
            !part.is_empty()
                && !part.starts_with(|c: char| c.is_ascii_digit())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if !module.split('.').chain(attr.split('.')).all(identifier) {
            return None;
        }
        let name = attr.split('.').next()?;
        // Python itself gives a module some of these.
        (!name.starts_with("__")).then(|| Entry {
            module: module.to_string(),
            attr: attr.to_string(),
            name: name.to_string(),
        })
    }

    /// Whether both need the same name of the same module.
    fn same(&self, other: &Entry) -> bool {
        self.module == other.module && self.name == other.name
    }
}

/// What one version of a `pyproject.toml` says.
#[derive(Debug, Default)]
struct Pyproject {
    /// The entry points by table and key.
    entries: BTreeMap<(Vec<String>, String), Entry>,
    /// What the entries of `[tool.poetry.scripts]` that are tables refer to.
    /// Never reported, but a side that has one needs the name already.
    tables: Vec<Entry>,
    /// Packages may be elsewhere than beside the file or in `src/`.
    odd_layout: bool,
}

impl Pyproject {
    /// `None` for a text that cannot be read with certainty.
    fn parse(text: &str) -> Option<Self> {
        let mut out = Pyproject::default();
        let mut table: Vec<String> = Vec::new();
        for statement in statements(text)? {
            let statement = statement.trim();
            if let Some(header) = statement.strip_prefix("[[") {
                table = key_path(header.strip_suffix("]]")?)?;
                if table.first().is_some_and(|k| k == "project") {
                    return None; // No such array of tables.
                }
            } else if let Some(header) = statement.strip_prefix('[') {
                table = key_path(header.strip_suffix(']')?)?;
            } else {
                let (key, value) = split_top(statement, '=')?;
                let path = [table.as_slice(), &key_path(key)?].concat();
                out.value(&path, value.trim(), 0)?;
            }
        }
        Some(out)
    }

    /// Reads `path = value`: inline tables entry by entry, and the elements of
    /// the arrays of tools as if each was the value, but not of an entry point.
    fn value(&mut self, path: &[String], value: &str, depth: usize) -> Option<()> {
        // Nothing read here is deeper; stops at pathological nesting.
        const MAX_DEPTH: usize = 8;
        if value.is_empty() || depth > MAX_DEPTH {
            return None;
        }
        let of_tool = path.first().is_some_and(|k| k == "tool")
            && !path.iter().take(3).eq(["tool", "poetry", "scripts"]);
        let (inner, is_table) = if let Some(inner) = value.strip_prefix('{') {
            (inner.strip_suffix('}')?, true)
        } else if let Some(inner) = value.strip_prefix('[').filter(|_| of_tool) {
            (inner.strip_suffix(']')?, false)
        } else {
            return self.item(path, value);
        };
        let mut rest = inner;
        while !rest.trim().is_empty() {
            let (part, after) = split_top(rest, ',').unwrap_or((rest, ""));
            if is_table {
                let (key, value) = split_top(part, '=')?;
                let path = [path, &key_path(key)?].concat();
                self.value(&path, value.trim(), depth + 1)?;
            } else {
                self.value(path, part.trim(), depth + 1)?;
            }
            rest = after;
        }
        Some(())
    }

    /// Keeps what the check needs of one plain value.
    fn item(&mut self, path: &[String], value: &str) -> Option<()> {
        let keys: Vec<&str> = path.iter().map(String::as_str).collect();
        match keys.as_slice() {
            // No entry point.
            ["tool", "poetry", "scripts", _] if value.starts_with('[') => {}
            ["project", "scripts" | "gui-scripts", _]
            | ["project", "entry-points", _, _]
            | ["tool", "poetry", "scripts", _] => {
                let (key, table) = path.split_last()?;
                if let Some(entry) = Entry::parse(&string(value)?) {
                    let at = (table.to_vec(), key.clone());
                    if self.entries.insert(at, entry).is_some() {
                        return None;
                    }
                }
            }
            ["tool", "poetry", "scripts", _, "callable" | "reference"] => {
                let entry = string(value).and_then(|value| Entry::parse(&value));
                self.tables.extend(entry);
            }
            ["tool", "poetry", "scripts", ..] => {}
            ["tool", keys @ ..] => self.odd_layout |= is_odd_layout(keys, value),
            _ => {}
        }
        Some(())
    }
}

/// Whether `value`, at `keys` below `tool`, may put packages elsewhere than
/// beside the `pyproject.toml` or in `src/`.
fn is_odd_layout(keys: &[&str], value: &str) -> bool {
    let usual = |dir: &str| matches!(dir, "" | "." | "./" | "src" | "src/" | "./src" | "./src/");
    if keys.starts_with(&["uv", "sources"]) {
        return false; // Where dependencies come from.
    }
    if keys.last() == Some(&"packages") {
        // Hatch: `packages = ["src/p"]`; setuptools: `["p", "p.sub"]`.
        return string(value).map_or(true, |package| {
            let package = package.trim_end_matches('/');
            package.rsplit_once('/').is_some_and(|(dir, _)| !usual(dir))
        });
    }
    let mut below = keys.iter().skip_while(|k| !LAYOUT.contains(k));
    // The keys after it are directories or packages: `package-dir = {"" = "src"}`.
    below.next().is_some()
        && !(below.all(|k| usual(k)) && string(value).is_some_and(|dir| usual(&dir)))
}

/// `key` as TOML writes it.
fn written(key: &str) -> String {
    if !key.is_empty() && key.chars().all(is_bare) {
        key.to_string()
    } else if key.contains('"') {
        format!("'{key}'")
    } else {
        format!("\"{key}\"")
    }
}

/// Whether a key may have `c` without quotes.
fn is_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

/// What [`statements`] leaves of a multi-line string: one [`string`] can't read.
const MULTI_LINE: &str = r#""\\""#;

/// The statements of a TOML text without comments, each on one line. `None` for
/// conflict markers, or a string or bracket that does not end.
fn statements(text: &str) -> Option<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let marker = |line: &str| {
        ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
            .iter()
            .any(|m| line.starts_with(m))
    };
    if text.lines().any(marker) {
        return None;
    }
    let mut out = Vec::new();
    let mut now = String::new();
    let mut quote: Option<char> = None;
    let mut open = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(_), '\n') => return None,
            (Some('"'), '\\') => {
                now.push(c);
                now.push(chars.next().filter(|c| *c != '\n')?);
                continue;
            }
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '#' | '\n') => {
                // The newline that ends a comment also ends the statement.
                if c == '#' && !chars.by_ref().any(|c| c == '\n') {
                    break;
                }
                end_line(&mut now, &open, &mut out);
                continue;
            }
            (None, '"' | '\'') => {
                let two = if c == '"' { "\"\"" } else { "''" };
                if let Some(inner) = chars.as_str().strip_prefix(two) {
                    chars = after_multi_line(inner, c)?.chars();
                    now.push_str(MULTI_LINE);
                    continue;
                }
                quote = Some(c);
            }
            (None, '[') => open.push(']'),
            (None, '{') => open.push('}'),
            (None, ']' | '}') if open.pop() != Some(c) => return None,
            (None, _) => {}
        }
        now.push(c);
    }
    if quote.is_some() || !open.is_empty() {
        return None;
    }
    end_line(&mut now, &open, &mut out);
    Some(out)
}

/// The text after the multi-line string whose content `text` starts with.
fn after_multi_line(text: &str, quote: char) -> Option<&str> {
    let mut chars = text.chars();
    let mut run = 0;
    while run < 3 {
        match chars.next()? {
            '\\' if quote == '"' => {
                chars.next()?;
                run = 0;
            }
            c if c == quote => run += 1,
            _ => run = 0,
        }
    }
    // Up to two quotes before the closing three belong to the content.
    let rest = chars.as_str();
    let rest = rest.strip_prefix(quote).unwrap_or(rest);
    Some(rest.strip_prefix(quote).unwrap_or(rest))
}

/// Ends the statement `now` at a newline, unless a bracket is open.
fn end_line(now: &mut String, open: &[char], out: &mut Vec<String>) {
    if !open.is_empty() {
        now.push(' ');
    } else if now.trim().is_empty() {
        now.clear();
    } else {
        out.push(std::mem::take(now));
    }
}

/// `text` around its first `sep` outside strings and brackets.
fn split_top(text: &str, sep: char) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (Some('"'), '\\') => {
                chars.next();
            }
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, _) if c == sep && depth == 0 => {
                return Some((text.get(..i)?, text.get(i + c.len_utf8()..)?));
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    None
}

/// The parts of a dotted key, unquoted.
fn key_path(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    loop {
        let (part, after) = match rest.chars().next()? {
            q @ ('"' | '\'') => {
                let (part, after) = rest.strip_prefix(q)?.split_once(q)?;
                (Some(part).filter(|p| !p.contains('\\'))?, after)
            }
            _ => {
                let end = rest.find(|c| !is_bare(c)).unwrap_or(rest.len());
                rest.split_at_checked(end)
                    .filter(|(part, _)| !part.is_empty())?
            }
        };
        out.push(part.to_string());
        let after = after.trim_start();
        if after.is_empty() {
            return Some(out);
        }
        rest = after.strip_prefix('.')?.trim_start();
    }
}

/// The content of a string value without escapes.
fn string(value: &str) -> Option<String> {
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains([quote, '\\'])).then(|| inner.to_string())
}
