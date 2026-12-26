//! Part of check 1, [`FindingKind::BrokenReference`], across files: one side
//! deletes or renames a file, every file of a directory, or every file that a
//! glob matches, the other adds a Go `//go:embed` of it. Git merges this
//! cleanly, but `go build` then fails with "no matching files found".
//!
//! # What counts
//!
//! The directive must name the file or directory literally, or be a glob with a
//! literal directory whose last part is made of `*` and plain characters
//! (`t/*.tmpl`): in the version of the side that adds it and in the merge, but
//! not in base. It must be one Go accepts: at the start of a line, above a
//! package-level `var` of one name without a value, in a file that imports
//! `embed`.
//!
//! A directory is reported when the merge leaves no file in it, at any depth,
//! that Go would embed: without `all:`, Go skips names below the directory
//! that start with `.` or `_`. Only the repository knows the unchanged files,
//! so without one no directory is reported.
//!
//! A glob is reported when the merge leaves nothing in its directory that it
//! matches. As in Go, `*` also matches a leading `.` or `_`, and a glob can
//! match a subdirectory, which counts while any file is left in it. The rules
//! for a directory apply to the directory of a glob too.
//!
//! Anything unclear is left out:
//!
//! - `.`, and a pattern with `?`, `[..]` or an escape, with a glob in a
//!   directory part (`*/a.tmpl`), or a glob with no directory (`*.tmpl`);
//! - a glob that matches a subdirectory with a name that starts with `.` or `_`
//!   in it, as Go may have rejected that before;
//! - a directory whose files can't all be listed, that lost a file on both
//!   sides (for a glob, one that it matches), or that is in another module than
//!   the Go file or has one in it (a nested `go.mod`);
//! - a directory with a `.gitignore` in it, or below one that either side
//!   changed;
//! - a file the deleting side still embeds somewhere (it was broken before),
//!   or that became a directory;
//! - a file whose side also changed a `.gitignore` above it: a build step
//!   probably writes it now;
//! - Go files that some builds or the `go` command leave out (a build
//!   constraint, `testdata`, a name that starts with `_` or `.`), and those
//!   with a syntax error.
//!
//! [`FileVersions`] has the same empty text for a missing and an empty file,
//! so a file one side truncated to nothing looks deleted, though Go embeds it.
//! Before anything is reported, a repository that knows the merged tree
//! ([`RepoFiles::in_merged_tree`]) says which files are still there, whichever
//! side emptied them. One that doesn't know has our tree: a file of ours is
//! looked up in it, but an emptied file of theirs can't be told from a deleted
//! one. All this goes for the files of a directory too.
//!
//! # Cost
//!
//! A look at which versions are empty; if one side deleted a file, a text
//! search for `//go:embed` in the merged Go files. Trees are read only once a
//! line with a directive that the other side added to such a file contains the
//! deleted file's name or, with a repository, the first directory on the way to
//! it from the Go file. So a directive line that base already had, but that did
//! nothing there, is not noticed when a side makes it work. The repository is
//! asked at most once which files the merged tree has and, if it doesn't know,
//! read at most once for files, and only for those about to be reported. For
//! each directory or glob about to be reported, it lists the files below the
//! directory once, is asked once which of the deleted ones the merged tree has,
//! and lists the files of some names (`go.mod`) once.

use super::{
    is_under_dir, FileAnalysis, FileVersions, Finding, FindingKind, MergeSide, RepoFiles, BASE,
    MERGED,
};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

const DIRECTIVE: &str = "//go:embed";

/// Run this check over the files of a merge and the analyses of those in a
/// supported language. `repo` tells a deleted file from an emptied one (only
/// for ours, if it doesn't know the merged tree), and which files are left in
/// a directory.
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
        let go_dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        // Whether `by` may have added a directive of the file `target`, or of
        // a directory it is in. Such a directory's path starts with the first
        // directory below the Go file's.
        let may_add = |by: MergeSide, target: &str| {
            let Some(rest) = below(target, go_dir) else {
                return false;
            };
            let name = file_name(rest);
            let top = rest.split_once('/').map(|(top, _)| top);
            let top = top.filter(|_| repo.is_some());
            added.iter().filter(|(s, _)| *s == by).any(|(_, lines)| {
                lines
                    .iter()
                    .any(|args| args.contains(name) || top.is_some_and(|top| args.contains(top)))
            })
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
        let globs = merged.globs.iter().filter_map(|pattern| {
            let (path, glob) = pattern.rsplit_once('/')?;
            Some(Directory {
                pattern,
                path,
                glob: Some(glob),
                all: false,
                go_dir,
            })
        });
        let mut dirs: Vec<Directory> = globs.collect();
        for (target, &all) in &merged.files {
            let Some(&(side, file)) = deleted.get(target.as_str()) else {
                dirs.push(Directory {
                    pattern: target,
                    path: target,
                    glob: None,
                    all,
                    go_dir,
                });
                continue;
            };
            let embedded =
                |a: &FileAnalysis, v: usize| Some(embeds(a, v)?.files.contains_key(target));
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
        let Some(repo) = repo else { continue };
        for dir in &dirs {
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                let message = dir.emptied(files, a, &go, side, repo);
                // Not into `found`: `drop_emptied` takes symbols for files.
                out.extend(message.map(|message| Finding {
                    path: Some(path.to_string()),
                    kind: FindingKind::BrokenReference,
                    symbol: dir.pattern.to_string(),
                    side: Some(side),
                    message,
                }));
            }
        }
    }
    if let Some(repo) = repo {
        drop_emptied(&mut found, repo);
    }
    out.append(&mut found);
}

/// A directory that a directive in the merge names, or the part of one that a
/// glob matches.
struct Directory<'t> {
    /// What the directive names, from the root of the repository: `path`, or
    /// `path`, a `/` and `glob`.
    pattern: &'t str,
    path: &'t str,
    /// The glob for the names directly in the directory, if not all of it is
    /// embedded.
    glob: Option<&'t str>,
    /// Whether every directive of it has `all:`, so that Go also embeds the
    /// files whose names start with `.` or `_`. Not used for a glob.
    all: bool,
    /// The directory of the Go file, which `path` is below.
    go_dir: &'t str,
}

impl Directory<'_> {
    /// The message of the finding that `side` left nothing to embed here,
    /// while the other side added the directive to `a`, if that is certain.
    fn emptied(
        &self,
        files: &[FileVersions],
        a: &FileAnalysis,
        go: &[&FileAnalysis],
        side: MergeSide,
        repo: &dyn RepoFiles,
    ) -> Option<String> {
        // From the texts alone, so before any tree is read.
        let gone = self.removed_by(files, side)?;
        let added =
            self.named_in(&embeds(a, side.other().version())?) && !self.named_in(&embeds(a, BASE)?);
        if !added || unread_embeds(files, go, side) {
            return None;
        }
        for g in go {
            // `side` alone was already broken.
            if self.broken_by(&gone, &embeds(g, side.version())?) {
                return None;
            }
        }
        if !self.nothing_left(files, &gone, side, repo) {
            return None;
        }
        let (s, o, dir) = (side.name(), side.other().name(), self.path);
        if self.glob.is_some() {
            let pattern = self.pattern;
            let renamed = match gone.as_slice() {
                [f] => renamed_to(files, f, side).map(|new| (f.path, new)),
                _ => None,
            };
            let what = match (renamed, self.moved_to(files, &gone, side)) {
                (Some((old, new)), _) => format!("renamed `{old}` to `{new}`"),
                (None, Some(new)) => {
                    format!("moved every file that matches `{pattern}` to `{new}`")
                }
                (None, None) => format!("removed every file that matches `{pattern}`"),
            };
            return Some(format!(
                "{s} {what}, but {o} added a `{DIRECTIVE}` of `{pattern}`"
            ));
        }
        Some(match self.moved_to(files, &gone, side) {
            Some(new) => format!(
                "{s} moved every file of `{dir}` to `{new}`, but {o} added a `{DIRECTIVE}` of `{dir}`"
            ),
            None => format!(
                "{s} removed every file Go embeds from `{dir}`, but {o} added a `{DIRECTIVE}` of it"
            ),
        })
    }

    /// Whether a directive of exactly this is among `embeds`.
    fn named_in(&self, embeds: &Embeds) -> bool {
        match self.glob {
            Some(_) => embeds.globs.contains(self.pattern),
            None => embeds.files.contains_key(self.pattern),
        }
    }

    /// Whether the side that deleted the `gone` files and has the directives
    /// `embeds` may not have built without the other side.
    fn broken_by(&self, gone: &[&FileVersions], embeds: &Embeds) -> bool {
        if self.glob.is_none() {
            let mut files = embeds.files.keys();
            return files.any(|p| p == self.path || is_under_dir(p, self.path));
        }
        gone.iter().any(|f| {
            let mut files = embeds.files.keys();
            let mut globs = embeds.globs.iter().filter_map(|g| g.rsplit_once('/'));
            files.any(|p| p == f.path || is_under_dir(f.path, p))
                || globs.any(|(dir, glob)| glob_has(dir, glob, f.path))
        })
    }

    /// Whether Go embeds the file `path` with this directory or glob. For a
    /// glob, also if it is in a matching subdirectory and Go skips its name.
    fn has(&self, path: &str) -> bool {
        if let Some(glob) = self.glob {
            return glob_has(self.path, glob, path);
        }
        below(path, self.path)
            .is_some_and(|rest| self.all || !rest.split('/').any(|p| p.starts_with(['.', '_'])))
    }

    /// Whether `path` is in a subdirectory, below which some name starts with
    /// `.` or `_`: Go rejects a glob that matches a directory of only those.
    fn hidden_below(&self, path: &str) -> bool {
        below(path, self.path)
            .is_some_and(|rest| rest.split('/').skip(1).any(|p| p.starts_with(['.', '_'])))
    }

    /// The files Go embeds with this that `side` deleted, if those are all that
    /// the merge's files show of it. `None` if in doubt, or if there are none.
    fn removed_by<'f, 'a>(
        &self,
        files: &'f [FileVersions<'a>],
        side: MergeSide,
    ) -> Option<Vec<&'f FileVersions<'a>>> {
        let mut gone = Vec::new();
        for f in files {
            // Now a file.
            if f.path == self.path {
                return None;
            }
            // A build step may write the files.
            if let Some(dir) = ignore_dir(f.path) {
                let changed = f.ours != f.base || f.theirs != f.base;
                let inside = is_under_dir(f.path, self.path);
                if (self.path.starts_with(dir) && changed) || (inside && !f.merged.is_empty()) {
                    return None;
                }
            }
            if self.has(f.path) {
                if deleter(f) != Some(side) || (self.glob.is_some() && self.hidden_below(f.path)) {
                    return None;
                }
                gone.push(f);
            }
        }
        (!gone.is_empty()).then_some(gone)
    }

    /// Whether `repo` shows that nothing but the `gone` files was here.
    fn nothing_left(
        &self,
        files: &[FileVersions],
        gone: &[&FileVersions],
        side: MergeSide,
        repo: &dyn RepoFiles,
    ) -> bool {
        let Some(left) = repo.files_under(self.path) else {
            return false;
        };
        // The reader for a merge commit also lists the files the merge changed,
        // from our tree. `removed_by` has judged those.
        let changed: BTreeSet<&str> = files.iter().map(|f| f.path).collect();
        if left
            .iter()
            .filter(|p| !changed.contains(p.as_str()))
            .any(|p| self.has(p) || ignore_dir(p).is_some())
        {
            return false;
        }
        // `side` may have only emptied its files, and Go embeds an empty one.
        let paths: Vec<String> = gone.iter().map(|f| f.path.to_string()).collect();
        let kept = repo.in_merged_tree(&paths);
        if kept.as_ref().is_some_and(|kept| !kept.is_empty()) {
            return false;
        }
        // If the merged tree is unknown, the repository has our tree.
        let look_up = kept.is_none() && side == MergeSide::Ours;
        let mut names = BTreeSet::from(["go.mod"]);
        if look_up {
            names.extend(gone.iter().map(|f| file_name(f.path)));
        }
        let names: Vec<String> = names.into_iter().map(str::to_string).collect();
        let Some(named) = repo.files_named(&names) else {
            return false;
        };
        let gone: BTreeSet<&str> = gone.iter().map(|f| f.path).collect();
        let emptied = look_up && named.iter().any(|p| gone.contains(p.as_str()));
        let mut paths = named.iter().map(String::as_str);
        !emptied
            && !paths.any(|p| self.other_module(p))
            && !files.iter().any(|f| self.other_module(f.path))
    }

    /// Whether `path` is a `go.mod` that puts this directory, or a part of it,
    /// in another module than the Go file.
    fn other_module(&self, path: &str) -> bool {
        if file_name(path) != "go.mod" {
            return false;
        }
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let between =
            dir != self.go_dir && is_under_dir(dir, self.go_dir) && is_under_dir(self.path, dir);
        dir == self.path || is_under_dir(dir, self.path) || between
    }

    /// The directory `side` moved all of the `gone` files to, unchanged and
    /// with the same paths below it, if there is one.
    fn moved_to<'a>(
        &self,
        files: &[FileVersions<'a>],
        gone: &[&FileVersions],
        side: MergeSide,
    ) -> Option<&'a str> {
        let (first, others) = gone.split_first()?;
        let new = renamed_to(files, first, side)?;
        let dir = new
            .strip_suffix(below(first.path, self.path)?)?
            .strip_suffix('/')?;
        // One pass over the files, as a directory can have many.
        let added: BTreeMap<&str, &str> = files
            .iter()
            .filter(|f| f.base.is_empty() && !f.merged.is_empty())
            .filter_map(|f| Some((below(f.path, dir)?, on(f, side))))
            .collect();
        others
            .iter()
            .all(|f| below(f.path, self.path).and_then(|p| added.get(p)) == Some(&f.base))
            .then_some(dir)
    }
}

/// The path of `path` from the directory `dir` (`""` is the root), if it is
/// below it.
fn below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}

/// Whether `glob`, for the names directly in `dir`, matches the file `path` or
/// a directory it is in.
fn glob_has(dir: &str, glob: &str, path: &str) -> bool {
    below(path, dir)
        .and_then(|rest| rest.split('/').next())
        .is_some_and(|name| star_match(glob, name))
}

/// Whether `glob`, where only `*` is special, matches all of `name`.
fn star_match(glob: &str, name: &str) -> bool {
    let Some((first, mut glob)) = glob.split_once('*') else {
        return glob == name;
    };
    let Some(mut name) = name.strip_prefix(first) else {
        return false;
    };
    // The first place a middle piece fits leaves the most for the others.
    while let Some((piece, rest)) = glob.split_once('*') {
        let Some((_, after)) = name.split_once(piece) else {
            return false;
        };
        (glob, name) = (rest, after);
    }
    name.ends_with(glob)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// The directory of the `.gitignore` at `path`: empty, or up to its last `/`.
fn ignore_dir(path: &str) -> Option<&str> {
    path.strip_suffix(".gitignore")
        .filter(|dir| dir.is_empty() || dir.ends_with('/'))
}

/// Drop the findings about a file that the merged tree still has: a side only
/// emptied it, and an empty file can be embedded. If `repo` doesn't know the
/// merged tree, it has ours, which can only clear the files of ours.
fn drop_emptied(found: &mut Vec<Finding>, repo: &dyn RepoFiles) {
    if found.is_empty() {
        return;
    }
    let symbols: Vec<String> = found.iter().map(|f| f.symbol.clone()).collect();
    if let Some(kept) = repo.in_merged_tree(&symbols) {
        found.retain(|f| !kept.contains(&f.symbol));
        return;
    }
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

/// What follows [`DIRECTIVE`] on the lines with it that `side` has and base
/// has not, from the text alone. A directive names a literal file as it is spelled
/// ([`patterns`] takes no escapes), so one `side` added is on a line here that
/// contains the file's name, and one of a directory, or of a glob in one, on a
/// line that contains the directory's path.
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
        .into_iter()
        .filter_map(|l| Some(l.split_once(DIRECTIVE)?.1))
        .collect()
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
        is_under_dir(f.path, path)
            || ignore_dir(f.path).is_some_and(|dir| path.starts_with(dir) && f.base != on(f, side))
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

/// What the directives of a Go file name, from the root of the repository.
#[derive(Default)]
struct Embeds {
    /// Files and directories by their literal name, and whether every pattern
    /// of it has `all:`.
    files: BTreeMap<String, bool>,
    /// Globs, which are never the path of a file: a literal directory, a `/`
    /// and a last part with a `*`.
    globs: BTreeSet<String>,
}

/// What version `v` of `a` embeds. `None` if the version can't be read.
fn embeds(a: &FileAnalysis, v: usize) -> Option<Embeds> {
    let mut found = Embeds::default();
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
        for (pattern, all) in directives(siblings, src) {
            let path = format!("{dir}{pattern}");
            if pattern.contains('*') {
                found.globs.insert(path);
            } else {
                *found.files.entry(path).or_insert(all) &= all;
            }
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

/// The [`patterns`] of the directives among `siblings` that are above a
/// variable they can set.
fn directives<'a>(siblings: &[Node], src: &'a str) -> Vec<(&'a str, bool)> {
    let mut found = Vec::new();
    let mut above = Vec::new();
    for &node in siblings {
        if node.kind() == "comment" {
            above.extend(directive(node, src).into_iter().flat_map(patterns));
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

/// The arguments of a directive that name one file or directory, or are a glob
/// of `*` in a literal directory, and whether each has `all:`; none if they
/// can't be read.
fn patterns(args: &str) -> Vec<(&str, bool)> {
    let mut found = Vec::new();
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
        let without_all = pattern.strip_prefix("all:");
        let path = without_all.unwrap_or(pattern);
        let star_is_last = match path.rsplit_once('/') {
            Some((dir, _)) => !dir.contains('*'),
            None => !path.contains('*'),
        };
        if star_is_last
            && !path.contains(['?', '[', '\\'])
            && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            found.push((path, without_all.is_some()));
        }
        rest = after.trim_start();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed};
    use super::*;
    use std::cell::Cell;

    /// A repository with no other files, counting the calls to `files_under`,
    /// and the changed files that its merged tree has, if it knows.
    #[derive(Default)]
    struct Repo(Cell<usize>, Option<Vec<String>>);

    impl RepoFiles for Repo {
        fn files_named(&self, _: &[String]) -> Option<Vec<String>> {
            Some(Vec::new())
        }

        fn files_under(&self, _: &str) -> Option<Vec<String>> {
            self.0.set(self.0.get() + 1);
            Some(Vec::new())
        }

        fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
            let mut kept = self.1.clone()?;
            kept.retain(|p| paths.contains(p));
            Some(kept)
        }

        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
    }

    /// The most source bytes parsed again at once while the check runs, and
    /// its findings.
    fn cost(files: &[FileVersions], repo: Option<&Repo>) -> (usize, Vec<Finding>) {
        let analyses: Vec<_> = files
            .iter()
            .filter_map(|f| analyze_file(f, false))
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(files, &analyses, repo.map(|r| r as _), &mut out));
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
            assert_eq!(cost(&files, None), (0, Vec::new()), "{name}");
        }
        let (peak, found) = cost(&[gone("a/t.txt"), new], None);
        assert!(peak > 0);
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn nothing_is_read_unless_a_side_embeds_a_directory_with_deleted_files() {
        const EMBED: &str = "package a\n\nimport \"embed\"\n\n//go:embed web\nvar F embed.FS\n";
        const GLOB: &str =
            "package a\n\nimport \"embed\"\n\n//go:embed web/*.txt\nvar F embed.FS\n";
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
        let new_glob = go(["", GLOB, "", GLOB]);
        for (name, files) in [
            ("no deletion", vec![new]),
            ("another directory", vec![gone("a/site/x.txt"), new]),
            ("not below the Go file", vec![gone("web/x.txt"), new]),
            (
                "an old directive",
                vec![gone("a/web/x.txt"), go([EMBED; 4])],
            ),
            ("a glob, no deletion", vec![new_glob]),
            (
                "a glob in another directory",
                vec![gone("a/site/x.txt"), new_glob],
            ),
            ("an old glob", vec![gone("a/web/x.txt"), go([GLOB; 4])]),
        ] {
            let repo = Repo::default();
            assert_eq!(cost(&files, Some(&repo)), (0, Vec::new()), "{name}");
            assert_eq!(repo.0.get(), 0, "{name}");
        }
        for new in [new, new_glob] {
            let files = [gone("a/web/x.txt"), new];
            assert_eq!(cost(&files, None), (0, Vec::new()), "no repository");
            let repo = Repo::default();
            let (peak, found) = cost(&files, Some(&repo));
            assert!(peak > 0);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(repo.0.get(), 1);
        }
    }

    #[test]
    fn a_star_matches_any_part_of_a_name() {
        for (glob, name, want) in [
            ("*", "a", true),
            ("*", ".a", true),
            ("**", "a", true),
            ("*.tmpl", "a.tmpl", true),
            ("*.tmpl", ".tmpl", true),
            ("*.tmpl", "a.tmpl.bak", false),
            ("a*", "a", true),
            ("a*", "ba", false),
            ("a*a", "a", false),
            ("a*a", "aa", true),
            ("a*b*c", "a-b-b-c", true),
            ("a*b*c", "a-c", false),
            ("a*b*b", "ab", false),
            ("*é*", "caféine", true),
            ("a", "a", true),
            ("a", "ab", false),
        ] {
            assert_eq!(star_match(glob, name), want, "{glob} {name}");
        }
    }

    /// Unknown and "none of them" both keep the finding; one file that is still
    /// there, though empty, clears it.
    #[test]
    fn a_file_the_merged_tree_has_was_only_emptied() {
        const FILE: &str =
            "package a\n\nimport _ \"embed\"\n\n//go:embed web/x.txt\nvar T string\n";
        const DIR: &str = "package a\n\nimport \"embed\"\n\n//go:embed web\nvar F embed.FS\n";
        const X: &str = "a/web/x.txt";
        const Y: &str = "a/web/y.txt";
        // (name, Go file, deleted or emptied, what the merged tree has, findings)
        type Case<'a> = (
            &'a str,
            &'a str,
            &'a [&'a str],
            Option<&'a [&'a str]>,
            usize,
        );
        const GLOB: &str =
            "package a\n\nimport \"embed\"\n\n//go:embed web/*.txt\nvar F embed.FS\n";
        let cases: [Case; 12] = [
            ("file, unknown", FILE, &[X], None, 1),
            ("file, deleted", FILE, &[X], Some(&[]), 1),
            ("file, emptied", FILE, &[X], Some(&[X]), 0),
            ("file, another emptied", FILE, &[X, Y], Some(&[Y]), 1),
            ("directory, unknown", DIR, &[X], None, 1),
            ("directory, deleted", DIR, &[X], Some(&[]), 1),
            ("directory, emptied", DIR, &[X], Some(&[X]), 0),
            ("directory, both deleted", DIR, &[X, Y], Some(&[]), 1),
            ("directory, one emptied", DIR, &[X, Y], Some(&[Y]), 0),
            ("glob, unknown", GLOB, &[X], None, 1),
            ("glob, deleted", GLOB, &[X], Some(&[]), 1),
            ("glob, one emptied", GLOB, &[X, Y], Some(&[Y]), 0),
        ];
        for (name, src, gone, kept, want) in cases {
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                let versions = |path, base, removing, adding, merged| {
                    let (ours, theirs) = match side {
                        MergeSide::Ours => (removing, adding),
                        MergeSide::Theirs => (adding, removing),
                    };
                    FileVersions {
                        path,
                        base,
                        ours,
                        theirs,
                        merged,
                    }
                };
                let mut files = vec![versions("a/b.go", "", "", src, src)];
                files.extend(
                    gone.iter()
                        .map(|p| versions(p, "hello\n", "", "hello\n", "")),
                );
                let kept = kept.map(|kept| kept.iter().map(|p| p.to_string()).collect());
                let (_, found) = cost(&files, Some(&Repo(Cell::default(), kept)));
                assert_eq!(found.len(), want, "{name}, {side:?}: {found:?}");
                assert!(found.iter().all(|f| f.side == Some(side)), "{found:?}");
            }
        }
    }
}
