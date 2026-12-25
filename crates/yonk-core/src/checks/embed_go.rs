//! Part of check 1, [`FindingKind::BrokenReference`], across files: one side
//! deletes or renames a file, the other adds a Go `//go:embed` of it. Git
//! merges this cleanly, but `go build` then fails with "no matching files
//! found".
//!
//! # What counts
//!
//! The directive must name the file literally: in the version of the side
//! that adds it and in the merge, but not in base. It must be one Go accepts:
//! at the start of a line, above a package-level `var` of one name without a
//! value, in a file that imports `embed`.
//!
//! Anything unclear is left out:
//!
//! - globs and directories, as the files left in them are not all part of the
//!   merge;
//! - a file the deleting side still embeds somewhere (it was broken before),
//!   or that became a directory;
//! - a file whose side also changed a `.gitignore` above it: a build step
//!   probably writes it now;
//! - Go files that some builds or the `go` command leave out (a build
//!   constraint, `testdata`, a name that starts with `_` or `.`), and those
//!   with a syntax error.
//!
//! [`FileVersions`] has the same empty text for a missing and an empty file,
//! so a file one side truncated to nothing looks deleted. A file of ours is
//! looked up in the repository before anything is reported; an emptied file of
//! theirs can't be told from a deleted one, as the repository has our tree.
//!
//! # Cost
//!
//! A look at which versions are empty; if one side deleted a file, a text
//! search for `//go:embed` in the merged Go files. Trees are read only once a
//! line with a directive that the other side added to such a file contains
//! the deleted file's name. So a directive line that base already had, but
//! that did nothing there, is not noticed when a side makes it work. The
//! repository is read at most once, and only for files about to be reported.

use super::{FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

const DIRECTIVE: &str = "//go:embed";

/// Run this check over the files of a merge and the analyses of those in a
/// supported language. `repo` tells a file ours deleted from one it emptied.
pub(super) fn run(
    files: &[FileVersions],
    analyses: &[FileAnalysis],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let deleted: BTreeMap<&str, (MergeSide, &FileVersions)> = files
        .iter()
        .filter_map(|f| Some((f.path, (deleter(f)?, f))))
        .collect();
    if deleted.is_empty() {
        return;
    }
    let has_directive = |a: &FileAnalysis, v: usize| a.src[v].contains(DIRECTIVE);
    let go: Vec<&FileAnalysis> = analyses.iter().filter(|a| a.lang == Language::Go).collect();
    let mut found = Vec::new();
    for a in &go {
        let Some(path) = a.path else { continue };
        if !has_directive(a, MERGED) || left_out(path, a) {
            continue;
        }
        let added = [MergeSide::Ours, MergeSide::Theirs].map(|s| (s, added_directives(a, s)));
        let may_add = |by: MergeSide, target: &str| {
            let name = target.rsplit_once('/').map_or(target, |(_, name)| name);
            added
                .iter()
                .any(|(s, lines)| *s == by && lines.iter().any(|l| l.contains(name)))
        };
        if !deleted
            .iter()
            .any(|(t, (side, _))| may_add(side.other(), t))
        {
            continue;
        }
        let Some(merged) = embeds(a, MERGED) else {
            continue;
        };
        for target in &merged {
            let Some(&(side, file)) = deleted.get(target.as_str()) else {
                continue;
            };
            let embedded = |a: &FileAnalysis, v: usize| Some(embeds(a, v)?.contains(target));
            if embedded(a, side.other().version()) != Some(true)
                || embedded(a, BASE) != Some(false)
                || go
                    .iter()
                    .any(|g| embedded(g, side.version()) != Some(false))
                || unread_embeds(files, &go, side)
                || replaced(files, target, side)
            {
                continue;
            }
            let (s, o) = (side.name(), side.other().name());
            let message = match renamed_to(files, file, side) {
                Some(new) => format!(
                    "{s} renamed `{target}` to `{new}`, but {o} added a `{DIRECTIVE}` of `{target}`"
                ),
                None => format!("{s} deleted `{target}`, but {o} added a `{DIRECTIVE}` of it"),
            };
            found.push(Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: target.clone(),
                side: Some(side),
                message,
            });
        }
    }
    if let Some(repo) = repo {
        drop_emptied(&mut found, repo);
    }
    out.append(&mut found);
}

/// Drop the findings about a file of ours that `repo` still has: ours only
/// emptied it, and an empty file can be embedded.
fn drop_emptied(found: &mut Vec<Finding>, repo: &dyn RepoFiles) {
    let wanted: Vec<String> = found
        .iter()
        .filter(|f| f.side == Some(MergeSide::Ours))
        .map(|f| f.symbol.clone())
        .collect();
    if wanted.is_empty() {
        return;
    }
    let read = repo.read(&wanted);
    let emptied: BTreeSet<&str> = wanted
        .iter()
        .zip(&read)
        .filter_map(|(path, text)| text.as_ref().map(|_| path.as_str()))
        .collect();
    found.retain(|f| f.side != Some(MergeSide::Ours) || !emptied.contains(f.symbol.as_str()));
}

/// The lines with a directive that `side` has and base has not, from the
/// text alone. A directive names a literal file as it is spelled
/// ([`literal_files`] takes no escapes), so one `side` added is on a line
/// here that contains the file's name.
fn added_directives<'a>(a: &FileAnalysis<'a>, side: MergeSide) -> Vec<&'a str> {
    let lines = |v: usize| {
        let src = a.src[v];
        src.lines().map(str::trim).filter(|l| l.contains(DIRECTIVE))
    };
    let mut added: Vec<&str> = lines(side.version()).collect();
    if !added.is_empty() {
        let base: BTreeSet<&str> = lines(BASE).collect();
        added.retain(|l| !base.contains(l));
    }
    added
}

/// The text of `f` on `side`.
fn on<'a>(f: &FileVersions<'a>, side: MergeSide) -> &'a str {
    match side {
        MergeSide::Ours => f.ours,
        MergeSide::Theirs => f.theirs,
    }
}

/// The only side that deleted `f`, if the merge did too.
fn deleter(f: &FileVersions) -> Option<MergeSide> {
    if f.base.is_empty() || !f.merged.is_empty() {
        return None;
    }
    match (f.ours.is_empty(), f.theirs.is_empty()) {
        (true, false) => Some(MergeSide::Ours),
        (false, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

/// Whether `side` has a Go file with a directive that could not be analyzed,
/// so what it embeds is unknown.
fn unread_embeds(files: &[FileVersions], go: &[&FileAnalysis], side: MergeSide) -> bool {
    files.iter().any(|f| {
        f.path.ends_with(".go")
            && on(f, side).contains(DIRECTIVE)
            && !go.iter().any(|a| a.path == Some(f.path))
    })
}

/// Whether something may stand in for the file `side` deleted at `path`: a
/// directory, or a generated file that `side` now ignores.
fn replaced(files: &[FileVersions], path: &str, side: MergeSide) -> bool {
    files.iter().any(|f| {
        let inside = f.path.strip_prefix(path);
        if inside.is_some_and(|rest| rest.starts_with('/')) {
            return true;
        }
        // The directory of a `.gitignore`: empty, or up to its last `/`.
        f.path.strip_suffix(".gitignore").is_some_and(|dir| {
            (dir.is_empty() || dir.ends_with('/')) && path.starts_with(dir) && f.base != on(f, side)
        })
    })
}

/// The path `side` moved `old` to unchanged, if there is exactly one.
fn renamed_to<'a>(
    files: &[FileVersions<'a>],
    old: &FileVersions,
    side: MergeSide,
) -> Option<&'a str> {
    let mut new = files
        .iter()
        .filter(|f| f.base.is_empty() && !f.merged.is_empty() && on(f, side) == old.base);
    let first = new.next()?;
    new.next().is_none().then_some(first.path)
}

/// Whether the `go` command, or some builds, leave the Go file `path` out.
fn left_out(path: &str, a: &FileAnalysis) -> bool {
    path.split('/')
        .any(|part| part == "testdata" || part.starts_with(['_', '.']))
        || a.src.iter().flat_map(|s| s.lines()).any(|l| {
            l.trim_start()
                .strip_prefix("//")
                .is_some_and(|l| l.starts_with("go:build") || l.trim_start().starts_with("+build"))
        })
}

/// The files version `v` of `a` embeds by their literal name, from the root
/// of the repository. `None` if the version can't be read.
fn embeds(a: &FileAnalysis, v: usize) -> Option<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    let src = a.src[v];
    if !a.tree_ok(v) {
        // Without a directive in its text it embeds nothing, readable or not.
        return (!src.contains(DIRECTIVE)).then_some(found);
    }
    if !src.contains(DIRECTIVE) {
        return Some(found);
    }
    let dir = match a.path?.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/"),
        None => String::new(),
    };
    let tree = a.tree(v)?;
    let decls = named_children(tree.root_node());
    if !decls.iter().any(|&d| imports_embed(d, src)) {
        return Some(found);
    }
    let mut add = |siblings: &[Node]| {
        for file in directives(siblings, src) {
            found.insert(format!("{dir}{file}"));
        }
    };
    add(&decls);
    for &decl in decls.iter().filter(|d| d.kind() == "var_declaration") {
        for list in named_children(decl) {
            if list.kind() == "var_spec_list" {
                add(&named_children(list));
            }
        }
    }
    Some(found)
}

fn named_children(node: Node) -> Vec<Node> {
    node.named_children(&mut node.walk()).collect()
}

/// Whether the top-level declaration `decl` imports the package `embed`.
fn imports_embed(decl: Node, src: &str) -> bool {
    let is_embed = |spec: Node| {
        spec.child_by_field_name("path")
            .and_then(|p| src.get(p.byte_range()))
            .is_some_and(|p| matches!(p, "\"embed\"" | "`embed`"))
    };
    decl.kind() == "import_declaration"
        && named_children(decl).into_iter().any(|n| match n.kind() {
            "import_spec_list" => named_children(n).into_iter().any(is_embed),
            _ => is_embed(n),
        })
}

/// The literal files of the directives among `siblings` that are above a
/// variable they can set.
fn directives<'a>(siblings: &[Node], src: &'a str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut above = Vec::new();
    for &node in siblings {
        if node.kind() == "comment" {
            above.extend(directive(node, src).into_iter().flat_map(literal_files));
        } else if embeddable(node) {
            found.append(&mut above);
        } else {
            above.clear();
        }
    }
    found
}

/// The arguments of the comment `node`, if it is an embed directive.
fn directive<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let args = src.get(node.byte_range())?.strip_prefix(DIRECTIVE)?;
    let before = src.get(..node.start_byte())?;
    let line = before.rsplit_once('\n').map_or(before, |(_, line)| line);
    (args.starts_with([' ', '\t']) && line.trim().is_empty()).then_some(args)
}

/// Whether `node` declares one variable without a value, outside a group.
fn embeddable(node: Node) -> bool {
    let spec = match node.kind() {
        "var_spec" => Some(node),
        "var_declaration" => named_children(node)
            .into_iter()
            .find(|n| n.kind() == "var_spec"),
        _ => None,
    };
    spec.is_some_and(|spec| {
        spec.child_by_field_name("value").is_none()
            && spec
                .children_by_field_name("name", &mut spec.walk())
                .filter(Node::is_named)
                .count()
                == 1
    })
}

/// The arguments of a directive that name one file or directory; none if
/// they can't be read.
fn literal_files(args: &str) -> Vec<&str> {
    let mut files = Vec::new();
    let mut rest = args.trim();
    while let Some(first) = rest.chars().next() {
        let (pattern, after) = if matches!(first, '"' | '`') {
            let quoted = rest.strip_prefix(first).and_then(|r| r.split_once(first));
            match quoted {
                Some((p, after)) if after.is_empty() || after.starts_with(char::is_whitespace) => {
                    (p, after)
                }
                _ => return Vec::new(),
            }
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        let file = pattern.strip_prefix("all:").unwrap_or(pattern);
        if !file.contains(['*', '?', '[', '\\'])
            && !file.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            files.push(file);
        }
        rest = after.trim_start();
    }
    files
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed};
    use super::*;

    /// The most source bytes parsed again at once while the check runs, and
    /// its findings.
    fn cost(files: &[FileVersions]) -> (usize, Vec<Finding>) {
        let analyses: Vec<_> = files
            .iter()
            .filter_map(|f| analyze_file(f, false))
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(files, &analyses, None, &mut out));
        (peak, out)
    }

    #[test]
    fn no_tree_is_read_unless_a_side_embeds_a_deleted_file() {
        const EMBED: &str = "package a\n\nimport _ \"embed\"\n\n//go:embed t.txt\nvar T string\n";
        const PLAIN: &str = "package a\n\nvar T string\n";
        let versions = |path, [base, ours, theirs, merged]: [&'static str; 4]| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let gone = |path| versions(path, ["hello\n", "hello\n", "", ""]);
        let go = |src| versions("a/b.go", src);
        let new = go(["", EMBED, "", EMBED]);
        for (name, files) in [
            ("no deletion", vec![new]),
            (
                "no directive",
                vec![gone("a/t.txt"), go(["", PLAIN, "", PLAIN])],
            ),
            ("another file", vec![gone("a/x.txt"), new]),
            ("an old directive", vec![gone("a/x.txt"), go([EMBED; 4])]),
            (
                "an old directive of the file",
                vec![gone("a/t.txt"), go([EMBED; 4])],
            ),
        ] {
            assert_eq!(cost(&files), (0, Vec::new()), "{name}");
        }
        let (peak, found) = cost(&[gone("a/t.txt"), new]);
        assert!(peak > 0);
        assert_eq!(found.len(), 1, "{found:?}");
    }
}
