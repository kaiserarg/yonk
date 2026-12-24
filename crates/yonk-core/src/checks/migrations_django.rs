//! Two Django migrations that both sides added on the same parent (bead
//! yonk-m51lv). They are two files, so the merge is clean, but the app then has
//! two leaf migrations, and `manage.py migrate` stops with "Conflicting
//! migrations detected" until one depends on the other or a merge migration
//! depends on both.
//!
//! A migration is known by its path, `<app>/migrations/<name>.py`. Only when
//! each side added one to the same directory is any syntax tree read, and one
//! file of that directory that can't be read with certainty silences it: a
//! dependency that is not a pair of plain strings, `run_before`, `replaces`,
//! a deleted migration, a class that may not be Django's.
//!
//! Only the files of the merge are visible. An older child of the shared
//! parent that no side changed can't be seen, so an app that already had two
//! leaves there is reported as if the merge had made them.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

/// A migration file of the merge, not read yet.
struct File<'f, 'a> {
    stem: &'a str,
    /// The version of the side that alone added it, if one did.
    side: Option<usize>,
    analysis: &'f FileAnalysis<'a>,
}

/// A migration and the (app label, name) pairs it depends on.
struct Migration<'a> {
    stem: &'a str,
    path: &'a str,
    side: Option<usize>,
    dependencies: Vec<(&'a str, &'a str)>,
}

impl Migration<'_> {
    /// Whatever the label: an app's may differ from its directory's name.
    fn depends_on(&self, stem: &str) -> bool {
        self.dependencies.iter().any(|(_, name)| *name == stem)
    }
}

pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let mut apps: BTreeMap<(&str, &str), Vec<File>> = BTreeMap::new();
    for f in files.iter().filter(|f| f.lang == Language::Python) {
        let Some((dir, label, stem)) = f.path.and_then(migration_path) else {
            continue;
        };
        let side = if !f.src[BASE].is_empty() {
            None
        } else {
            match (f.src[OURS].is_empty(), f.src[THEIRS].is_empty()) {
                (false, true) => Some(OURS),
                (true, false) => Some(THEIRS),
                _ => None,
            }
        };
        apps.entry((dir, label)).or_default().push(File {
            stem,
            side,
            analysis: f,
        });
    }
    for ((_, label), app) in &apps {
        let added = |v| app.iter().any(|f| f.side == Some(v));
        if added(OURS) && added(THEIRS) {
            out.extend(clash(label, app, opaque));
        }
    }
}

/// The directory, app label and migration name of a path like
/// `<..>/<label>/migrations/<name>.py`. Django ignores `_x.py` and `~x.py`.
fn migration_path(path: &str) -> Option<(&str, &str, &str)> {
    let (dir, file) = path.rsplit_once('/')?;
    let stem = file.strip_suffix(".py")?;
    let app = dir.strip_suffix("/migrations")?;
    let label = app.rsplit('/').next()?;
    let ignored = stem.is_empty() || stem.starts_with(['_', '~']);
    (!label.is_empty() && !ignored).then_some((dir, label, stem))
}

/// The finding for one migrations directory both sides added files to.
fn clash(label: &str, files: &[File], opaque: &[&str]) -> Option<Finding> {
    // A deleted, renamed or squashed migration, or one the merge changed.
    let settled = files.iter().all(|f| {
        let src = &f.analysis.src;
        !src[MERGED].is_empty() && !f.side.is_some_and(|v| src[v] != src[MERGED])
    });
    if !settled {
        return None;
    }
    let migrations = files
        .iter()
        .map(|f| {
            Some(Migration {
                stem: f.stem,
                path: f.analysis.path?,
                side: f.side,
                dependencies: read(f.analysis)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;

    let ours = leaf(&migrations, OURS)?;
    let theirs = leaf(&migrations, THEIRS)?;
    let joined = |m: &Migration| m.depends_on(ours.stem) || m.depends_on(theirs.stem);
    if migrations.iter().any(joined) {
        return None;
    }

    let parent = parent(&migrations, OURS, label)?;
    if parent != self::parent(&migrations, THEIRS, label)? || parent.starts_with("__") {
        return None;
    }
    // The parent had a child before the merge, so it was no leaf.
    if migrations
        .iter()
        .any(|m| m.side.is_none() && m.depends_on(parent))
    {
        return None;
    }
    // A file that can't be parsed may be the migration that joins them.
    if opaque
        .iter()
        .any(|t| t.contains(ours.stem) || t.contains(theirs.stem))
    {
        return None;
    }

    let symbol = format!("{label}.{parent}");
    Some(Finding {
        path: Some(theirs.path.to_string()),
        kind: FindingKind::DuplicateDefinition,
        message: format!(
            "both sides added a migration after `{symbol}`: `{}` (ours) and `{}` (theirs); \
             Django stops with conflicting migrations until one depends on the other",
            ours.stem, theirs.stem
        ),
        symbol,
        side: None,
    })
}

/// The one migration side `v` added that no other of its migrations depends
/// on; `None` when it added several, as then it was broken before the merge.
fn leaf<'m, 'a>(migrations: &'m [Migration<'a>], v: usize) -> Option<&'m Migration<'a>> {
    let added = || migrations.iter().filter(move |m| m.side == Some(v));
    let mut leaves = added().filter(|m| !added().any(|other| other.depends_on(m.stem)));
    let leaf = leaves.next()?;
    leaves.next().is_none().then_some(leaf)
}

/// The one migration of the app that side `v`'s additions start from.
fn parent<'a>(migrations: &[Migration<'a>], v: usize, label: &str) -> Option<&'a str> {
    let added = || migrations.iter().filter(move |m| m.side == Some(v));
    let parents: BTreeSet<&str> = added()
        .flat_map(|m| &m.dependencies)
        .filter(|(app, name)| *app == label && !added().any(|m| m.stem == *name))
        .map(|(_, name)| *name)
        .collect();
    let mut parents = parents.into_iter();
    let parent = parents.next()?;
    parents.next().is_none().then_some(parent)
}

/// The dependencies of the merged file's migration; `None` unless the file is
/// surely a Django migration and all of them are plain strings.
fn read<'a>(f: &FileAnalysis<'a>) -> Option<Vec<(&'a str, &'a str)>> {
    if !f.tree_ok(MERGED) {
        return None;
    }
    let src = f.src[MERGED];
    let tree = f.tree(MERGED)?;
    let top = children(tree.root_node());
    if !top.iter().any(|n| imports_migrations(*n, src)) {
        return None;
    }
    let mut classes = top.iter().filter(|n| {
        n.kind() == "class_definition" && field_text(**n, "name", src) == Some("Migration")
    });
    let class = *classes.next()?;
    if classes.next().is_some() {
        return None;
    }
    match children(class.child_by_field_name("superclasses")?).as_slice() {
        [base] if text(*base, src) == Some("migrations.Migration") => {}
        _ => return None,
    }

    // Counted in the whole file, for a later `Migration.dependencies += ..`.
    let (mut mentions, mut unreadable) = (0, false);
    walk(&tree, |n| {
        if n.kind() == "identifier" {
            match text(n, src) {
                Some("dependencies") => mentions += 1,
                Some("run_before" | "replaces") => unreadable = true,
                _ => {}
            }
        }
    });
    if mentions != 1 || unreadable {
        return None;
    }

    let list = children(class.child_by_field_name("body")?)
        .into_iter()
        .filter(|n| n.kind() == "expression_statement")
        .filter_map(|n| n.named_child(0))
        .find(|n| n.kind() == "assignment" && field_text(*n, "left", src) == Some("dependencies"))?
        .child_by_field_name("right")
        .filter(|n| n.kind() == "list")?;
    children(list)
        .into_iter()
        .map(|item| match children(item).as_slice() {
            [app, name] if item.kind() == "tuple" => {
                Some((plain_string(*app, src)?, plain_string(*name, src)?))
            }
            _ => None,
        })
        .collect()
}

/// `from django.db import migrations`, also among other names.
fn imports_migrations(node: Node, src: &str) -> bool {
    node.kind() == "import_from_statement"
        && field_text(node, "module_name", src) == Some("django.db")
        && node
            .children_by_field_name("name", &mut node.walk())
            .any(|n| text(n, src) == Some("migrations"))
}

/// A non-empty string literal without a prefix or escapes.
fn plain_string<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "string" {
        return None;
    }
    match children(node).as_slice() {
        [start, content, _]
            if content.kind() == "string_content"
                && text(*start, src)?.chars().all(|c| matches!(c, '"' | '\'')) =>
        {
            text(*content, src).filter(|s| !s.contains('\\'))
        }
        _ => None,
    }
}

/// The named children that are not comments.
fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    node.named_children(&mut node.walk())
        .filter(|n| n.kind() != "comment")
        .collect()
}

fn text<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    src.get(node.byte_range())
}

fn field_text<'a>(node: Node, field: &str, src: &'a str) -> Option<&'a str> {
    text(node.child_by_field_name(field)?, src)
}
