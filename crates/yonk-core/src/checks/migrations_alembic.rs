//! Two Alembic revisions that both sides added on the same `down_revision`
//! (bead yonk-y5bn0). They are two files, so the merge is clean, but the
//! history then has two heads, and `alembic upgrade head` stops until one
//! follows the other or a merge revision names both.
//!
//! Revisions are grouped by directory. Only when each side added one to the
//! same directory is any syntax tree read, and one revision of that directory
//! that can't be read with certainty silences it: an id that is not a plain
//! string, `branch_labels`, `depends_on`, a deleted revision.
//!
//! Only the files of the merge are visible. An older child of the shared
//! parent that no side changed can't be seen, so a history that already had
//! two heads there is reported as if the merge had made them.

use super::{walk, FileAnalysis, Finding, FindingKind, BASE, MERGED, OURS, THEIRS};
use crate::Language;
use std::collections::BTreeSet;
use tree_sitter::Node;

/// What every revision file assigns, and the text looked for before parsing.
const DOWN: &str = "down_revision";

struct Revision<'a> {
    id: &'a str,
    /// The ids in `down_revision`; empty for `None`.
    down: Vec<&'a str>,
    path: &'a str,
    /// The version of the side that alone added it, if one did.
    side: Option<usize>,
}

impl Revision<'_> {
    fn follows(&self, id: &str) -> bool {
        self.down.contains(&id)
    }
}

pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let added = |v| -> BTreeSet<&str> {
        files
            .iter()
            .filter(|f| added_by(f) == Some(v) && f.src[v].contains(DOWN))
            .filter_map(directory)
            .collect()
    };
    let ours = added(OURS);
    if ours.is_empty() {
        return;
    }
    for dir in ours.intersection(&added(THEIRS)) {
        out.extend(two_heads(dir, files, opaque));
    }
}

/// The side that alone added the file.
fn added_by(f: &FileAnalysis) -> Option<usize> {
    if !f.src[BASE].is_empty() {
        return None;
    }
    match (f.src[OURS].is_empty(), f.src[THEIRS].is_empty()) {
        (false, true) => Some(OURS),
        (true, false) => Some(THEIRS),
        _ => None,
    }
}

/// The directory of a Python file that Alembic would load.
fn directory<'a>(f: &FileAnalysis<'a>) -> Option<&'a str> {
    let (dir, name) = f.path?.rsplit_once('/')?;
    let loaded = f.lang == Language::Python && name.ends_with(".py") && name != "__init__.py";
    loaded.then_some(dir)
}

/// The finding for one directory both sides added revisions to.
fn two_heads(dir: &str, files: &[FileAnalysis], opaque: &[&str]) -> Option<Finding> {
    let in_group =
        |f: &FileAnalysis| directory(f) == Some(dir) && f.src.iter().any(|s| s.contains(DOWN));
    // Without a deleted or renamed revision, or an added one the merge changed.
    let settled = files.iter().filter(|f| in_group(f)).all(|f| {
        !f.src[MERGED].is_empty() && !added_by(f).is_some_and(|v| f.src[v] != f.src[MERGED])
    });
    if !settled {
        return None;
    }
    let revisions = files
        .iter()
        .filter(|f| in_group(f))
        .map(read)
        .collect::<Option<Vec<_>>>()?;
    let ids: BTreeSet<&str> = revisions.iter().map(|r| r.id).collect();
    if ids.len() != revisions.len() {
        return None;
    }

    let ours = head(&revisions, OURS)?;
    let theirs = head(&revisions, THEIRS)?;
    let parent = parent(&revisions, OURS)?;
    if parent != self::parent(&revisions, THEIRS)? {
        return None;
    }
    let followed = |id: &str| revisions.iter().any(|r| r.follows(id));
    if followed(ours.id) || followed(theirs.id) {
        return None;
    }
    // The parent had a child before the merge, or there may be another old
    // head: either way there was more than one before.
    if revisions
        .iter()
        .filter(|r| r.side.is_none())
        .any(|r| r.follows(parent) || (r.id != parent && !followed(r.id)))
    {
        return None;
    }
    // A file that can't be parsed, or a revision in another directory, may be
    // the one that joins them.
    let names_head = |t: &str| t.contains(ours.id) || t.contains(theirs.id);
    let elsewhere = |f: &FileAnalysis| {
        f.lang == Language::Python
            && !in_group(f)
            && f.src[MERGED].contains(DOWN)
            && names_head(f.src[MERGED])
    };
    if opaque.iter().any(|t| names_head(t)) || files.iter().any(elsewhere) {
        return None;
    }

    Some(Finding {
        path: Some(theirs.path.to_string()),
        kind: FindingKind::DuplicateDefinition,
        symbol: parent.to_string(),
        side: None,
        message: format!(
            "both sides added a revision after `{parent}`: `{}` (ours) and `{}` (theirs); \
             `alembic upgrade head` stops because there are two heads",
            ours.id, theirs.id
        ),
    })
}

/// The one revision side `v` added that no other of its revisions follows;
/// `None` when it added several, as then it was broken before the merge.
fn head<'r, 'a>(revisions: &'r [Revision<'a>], v: usize) -> Option<&'r Revision<'a>> {
    let added = || revisions.iter().filter(move |r| r.side == Some(v));
    let mut heads = added().filter(|r| !added().any(|other| other.follows(r.id)));
    let head = heads.next()?;
    heads.next().is_none().then_some(head)
}

/// The one older revision that side `v`'s additions start from.
fn parent<'a>(revisions: &[Revision<'a>], v: usize) -> Option<&'a str> {
    let added = || revisions.iter().filter(move |r| r.side == Some(v));
    // A second root is a second base, not a sibling.
    if added().any(|r| r.down.is_empty()) {
        return None;
    }
    let parents: BTreeSet<&str> = added()
        .flat_map(|r| r.down.iter().copied())
        .filter(|id| !added().any(|r| r.id == *id))
        .collect();
    let mut parents = parents.into_iter();
    let parent = parents.next()?;
    parents.next().is_none().then_some(parent)
}

/// The merged file's revision; `None` unless each of its variables is assigned
/// once, at the top level, to something this can read.
fn read<'a>(f: &FileAnalysis<'a>) -> Option<Revision<'a>> {
    if !f.tree_ok(MERGED) {
        return None;
    }
    let src = f.src[MERGED];
    let tree = f.tree(MERGED)?;

    // Counted in the whole file, for a later `down_revision += ..`.
    let (mut revision, mut down, mut labels, mut depends) = (0, 0, 0, 0);
    walk(&tree, |n| {
        if n.kind() == "identifier" {
            match text(n, src) {
                Some("revision") => revision += 1,
                Some(DOWN) => down += 1,
                Some("branch_labels") => labels += 1,
                Some("depends_on") => depends += 1,
                _ => {}
            }
        }
    });
    if revision != 1 || down != 1 || labels > 1 || depends > 1 {
        return None;
    }

    let top = children(tree.root_node());
    let value = |name: &str| {
        top.iter()
            .filter(|n| n.kind() == "expression_statement")
            .filter_map(|n| n.named_child(0))
            .find(|n| n.kind() == "assignment" && field_text(*n, "left", src) == Some(name))?
            .child_by_field_name("right")
    };
    for (name, mentions) in [("branch_labels", labels), ("depends_on", depends)] {
        if mentions > 0 && !strings(value(name)?, src)?.is_empty() {
            return None;
        }
    }
    Some(Revision {
        id: plain_string(value("revision")?, src)?,
        down: strings(value(DOWN)?, src)?,
        path: f.path?,
        side: added_by(f),
    })
}

/// The strings in `None`, `"a"`, `("a", "b")` or `["a", "b"]`.
fn strings<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    match node.kind() {
        "none" => Some(Vec::new()),
        "tuple" | "list" => children(node)
            .into_iter()
            .map(|n| plain_string(n, src))
            .collect(),
        _ => Some(vec![plain_string(node, src)?]),
    }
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
