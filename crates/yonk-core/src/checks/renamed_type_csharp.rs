//! A C# type that one side renamed while the other added code that uses the old
//! name, in any file:
//!
//! ```csharp
//! public static class SqlServerTestEnvironment { .. }   // theirs: was TestEnvironment
//! if (Acme.Testing.TestEnvironment.IsAzureSql)          // ours adds it in another file
//! ```
//!
//! The texts merge clean: the file with the new code may never have had the
//! name before. The result doesn't compile (CS0234, CS0246).
//!
//! # When it is certain
//!
//! C# names come from files nobody imports, so a name that one side's files no
//! longer declare may still be there ([`super::csharp`]). This check speaks
//! only if all of these hold:
//!
//! - Base and the side with the new code declare `N.C`, a type in a namespace,
//!   neither partial, generic nor nested. The other side and the merge declare
//!   it nowhere.
//! - The other side renamed it: for each `N.C` of base it has a new type in `N`
//!   with more than half of its member names, or, if it has none (an enum), with
//!   the same text but for the name. A type that is only gone may now come from
//!   a package.
//! - That side's own version of the merge's files uses `N.C` nowhere.
//! - No file `C.cs` that the merge didn't change declares `N.C` too, as it may
//!   in another project.
//!
//! # What is a use
//!
//! The full name `N.C`, or `C` alone as a type or before a dot, in code that is
//! in the namespace `N` or one in it, or in a file with `using N;`. `C` alone
//! doesn't count where it may be something else: a variable, member, alias or
//! type parameter of that name in the file, a nested type `C` anywhere, or a
//! type `C` of another namespace that the code sees.
//!
//! # In the merge driver
//!
//! [`use_of_renamed_type`] asks the same of a file that `yonk merge` merged clean
//! and git conflicts, before the other files are merged: git's conflict stays.
//!
//! # Still missed
//!
//! Types without a namespace; `C` where only a `global using` brings `N`; a name
//! written in part (`Testing.TestEnvironment`); attributes, `nameof(C)` and
//! comments; code in an `#if`; and a file with a syntax error that has the name.

use super::crossfile_conflicts::{added_identifiers, without_common_ends};
use super::csharp::{is_csharp, TypeInfo};
use super::{
    analysis_threads, analyze_file, analyze_files, kept_trees, mentions, walk, FileAnalysis,
    FileVersions, Finding, FindingKind, MergeSide, RepoFiles, TREE_BUDGET_BYTES,
};
use super::{BASE, MERGED};
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    changed: &HashSet<&str>,
    out: &mut Vec<Finding>,
) {
    let sides = [MergeSide::Ours, MergeSide::Theirs];
    let broken = broken_uses(files, opaque, repo, changed, &sides);
    for (b, count) in broken.unwrap_or_default() {
        let reported = out.iter().any(|o| {
            o.kind == FindingKind::BrokenReference
                && o.path.as_deref() == b.path
                && o.symbol == b.name
        });
        if reported {
            continue;
        }
        let to: Vec<String> = b.to.iter().map(|n| format!("`{n}`")).collect();
        out.push(Finding {
            path: b.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: b.name.to_string(),
            side: Some(b.side),
            message: format!(
                "{} renamed the type `{}.{}` to {}, but {} added {count} use{} of the old name \
                 that the merge kept",
                b.side.name(),
                b.namespace,
                b.name,
                to.join(" and "),
                b.side.other().name(),
                if count == 1 { "" } else { "s" },
            ),
        });
    }
}

/// The uses, and how many, of a type that one of `sides` renamed. `None` if the
/// files that the merge didn't change can't be listed or read.
fn broken_uses<'f>(
    files: &'f [FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    changed: &HashSet<&str>,
    sides: &[MergeSide],
) -> Option<Vec<(Broken<'f>, usize)>> {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| is_csharp(f.lang)).collect();
    let mut broken: Vec<Broken> = Vec::new();
    for &side in sides {
        for (name, namespace) in lost_types(&files, side) {
            if opaque.iter().any(|text| mentions(text, name)) {
                continue;
            }
            broken.extend(
                Renamed::new(&files, side, name, namespace)
                    .into_iter()
                    .flat_map(|renamed| renamed.new_uses(&files)),
            );
        }
    }
    if broken.is_empty() {
        return Some(Vec::new());
    }
    let unchanged = Unchanged::read(repo, changed, &broken)?;
    let count = |b: &Broken| {
        let uses = b.uses.iter().filter(|u| !unchanged.may_be_meant(b, u));
        uses.count()
    };
    let counted = broken.into_iter().map(|b| {
        let count = count(&b);
        (b, count)
    });
    Some(counted.filter(|(_, count)| *count > 0).collect())
}

/// A type that one side renamed, and whose old name a merged file still uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedType {
    /// The old name, with its namespace.
    pub name: String,
    /// The new names, without it: one for each type that had the old one.
    pub to: Vec<String>,
    /// The side that renamed it.
    pub side: MergeSide,
}

/// What [`use_of_renamed_type`] needed could not be read, so its answer is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unread;

/// A C# type that one side renamed while the other added code to `user` that
/// uses the old name, which `user.merged` keeps: for the merge driver, which
/// knows the result of `user` only.
///
/// `others` are the other files that a side changed: path, base, ours and
/// theirs, empty where there is none. `merge` merges one of them, and is `None` if
/// that conflicts. Such a file counts as the side that renamed the type has it:
/// that side no longer uses the old name, and the conflict may end that way.
/// `repo` has the files that neither side changed.
///
/// Most merges end after one scan of the texts for a declaration that is gone,
/// and most others once `user` turns out not to use the type.
pub fn use_of_renamed_type(
    user: &FileVersions,
    others: &[(&str, [&str; 3])],
    merge: &dyn Fn(&str, [&str; 3]) -> Option<String>,
    repo: &dyn RepoFiles,
) -> Result<Option<RenamedType>, Unread> {
    let all = || {
        let user = (user.path, [user.base, user.ours, user.theirs]);
        others.iter().copied().chain([user])
    };
    let changed: HashSet<&str> = all().map(|(path, _)| path).collect();
    let sides = [
        (MergeSide::Ours, user.theirs),
        (MergeSide::Theirs, user.ours),
    ];
    let mut file = None;
    for (side, other) in sides {
        let x = side.version();
        let names = added_identifiers(user.base, other);
        let y = side.other().version();
        // The types of these names whose declaration is gone.
        let mut lost: BTreeSet<(String, String)> = BTreeSet::new();
        for (path, texts) in all().filter(|(_, texts)| texts[x] != texts[BASE]) {
            let gone = no_longer_declared(texts[BASE], texts[x], &names);
            if gone.is_empty() {
                continue;
            }
            let types = top_types(path, texts[BASE]).unwrap_or_default();
            let types = types.into_iter();
            lost.extend(types.filter(|(name, _)| gone.contains(name.as_str())));
        }
        if lost.is_empty() {
            continue;
        }
        // Test classes named `Entity` come and go: before the other files are
        // read, the new code must use one of these types.
        let file = file.get_or_insert_with(|| analyze_file(user, true));
        let Some(file) = file else {
            return Err(Unread);
        };
        lost.retain(|(name, namespace)| {
            let uses_it = |v| uses(file, v, name, namespace).is_some_and(|u| !u.is_empty());
            uses_it(MERGED) && uses_it(y)
        });
        if lost.is_empty() {
            continue;
        }
        let lost_names: BTreeSet<String> = lost.iter().map(|(name, _)| name.clone()).collect();
        let in_namespace = |line: &str| {
            let mut rest = lost.iter().filter_map(|(_, n)| n.strip_suffix(line));
            rest.any(|r| r.is_empty() || r.ends_with('.'))
        };
        // A file that had the old name and no longer does can't matter unless it
        // declares a type: in a wide merge hundreds of files used it.
        let has = |text: &str| lost_names.iter().any(|name| mentions(text, name));
        let mut merged: Vec<(&str, [&str; 3], String)> = Vec::new();
        for &(path, texts) in others {
            let [base, ours, theirs] = texts;
            let text = if ours == theirs || theirs == base {
                ours.to_string()
            } else if ours == base {
                theirs.to_string()
            } else if !has(texts[x]) && !has(texts[y]) {
                // What it merges to has no use either.
                texts[x].to_string()
            } else {
                let both = !ours.is_empty() && !theirs.is_empty();
                let merged = both.then(|| merge(path, texts)).flatten();
                merged.unwrap_or_else(|| texts[x].to_string())
            };
            let declares = |v: usize| !may_declare(texts[v], &lost_names).is_empty();
            let may_have_new_name = texts[x] != base && namespace_lines(texts[x]).any(in_namespace);
            if has(texts[x]) || has(&text) || declares(BASE) || declares(y) || may_have_new_name {
                merged.push((path, texts, text));
            }
        }
        let mut versions: Vec<FileVersions> = merged
            .iter()
            .map(|(path, [base, ours, theirs], merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        versions.push(*user);
        let keep = kept_trees(&versions, TREE_BUDGET_BYTES);
        let analyses = analyze_files(&versions, &keep, analysis_threads(&versions));
        let (mut files, mut opaque) = (Vec::new(), Vec::new());
        for (f, analysis) in versions.iter().zip(analyses) {
            match analysis {
                Some(analysis) => files.push(analysis),
                None => opaque.push(f.merged),
            }
        }
        let found = broken_uses(&files, &opaque, Some(repo), &changed, &[side]).ok_or(Unread)?;
        if let Some((b, _)) = found.iter().find(|(b, _)| b.path == Some(user.path)) {
            return Ok(Some(RenamedType {
                name: format!("{}.{}", b.namespace, b.name),
                to: b.to.iter().map(|n| n.to_string()).collect(),
                side,
            }));
        }
    }
    Ok(None)
}

/// Those of `names` that `base` may declare as a type and `side` doesn't. In a
/// wide merge this runs on thousands of texts, and most of each is the same on
/// both sides: only the lines between are read, unless one of them matters.
fn no_longer_declared<'t>(
    base: &'t str,
    side: &'t str,
    names: &BTreeSet<String>,
) -> BTreeSet<&'t str> {
    let (old, new) = without_common_ends(base, side);
    let mut gone = may_declare(old, names);
    for text in [new, side] {
        if gone.is_empty() {
            break;
        }
        let kept = may_declare(text, names);
        gone.retain(|name| !kept.contains(name));
    }
    gone
}

/// Those of `names` that `text` may declare as a type: a test without a parse
/// that reads the text once for each kind of type, however many names there
/// are. It misses a name on another line than the word before it.
fn may_declare<'t>(text: &'t str, names: &BTreeSet<String>) -> BTreeSet<&'t str> {
    const KINDS: [&str; 7] = [
        "class",
        "struct",
        "interface",
        "enum",
        "record",
        "union",
        "delegate",
    ];
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = BTreeSet::new();
    if names.is_empty() {
        return out;
    }
    for kind in KINDS {
        // `rest` begins at the start of a line; only the first `kind` of a line
        // counts.
        let mut rest = text;
        let find = memchr::memmem::Finder::new(kind);
        while let Some(at) = find.find(rest.as_bytes()) {
            let (before, after) = (&rest[..at], &rest[at + kind.len()..]);
            let end = memchr::memchr(b'\n', after.as_bytes()).unwrap_or(after.len());
            let after = &after[..end];
            rest = rest.get(at + kind.len() + end + 1..).unwrap_or_default();
            if before.ends_with(is_word) || !after.starts_with(char::is_whitespace) {
                continue;
            }
            let line = before.rfind('\n').map_or(0, |at| at + 1);
            if before[line..].trim_start().starts_with("//") {
                continue;
            }
            // `class Name`, but `delegate Task<int> Name(`.
            let name = if kind == "delegate" {
                let head = after.split('(').next().unwrap_or(after).trim_end();
                head.rsplit(|c| !is_word(c)).next()
            } else {
                after.trim_start().split(|c| !is_word(c)).next()
            };
            out.extend(name.filter(|name| names.contains(*name)));
        }
    }
    out
}

/// The name of each namespace that a line of `text` opens, as written there.
fn namespace_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(|line| {
        let line = line.trim_start_matches('\u{feff}').trim_start();
        let name = line.strip_prefix("namespace")?;
        let name = name.strip_prefix(char::is_whitespace)?.trim_start();
        let end = name.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.')));
        Some(&name[..end.unwrap_or(name.len())]).filter(|name| !name.is_empty())
    })
}

/// The types, by name and namespace, that base and the other side declare, and
/// `side` and the merge don't. Reads only the files that may matter.
fn lost_types<'f>(files: &[&'f FileAnalysis], side: MergeSide) -> BTreeSet<(&'f str, &'f str)> {
    let (x, y) = (side.version(), side.other().version());
    let mut out = BTreeSet::new();
    for f in files {
        // Most merges stop here, before any tree is walked.
        let mut names = f.simple[BASE].iter().filter(|name| {
            !f.simple[x].contains(*name)
                && files
                    .iter()
                    .any(|g| g.mentions(MERGED, name) && g.mentions(y, name))
        });
        if names.next().is_none() {
            continue;
        }
        let types = f.csharp(BASE).into_iter().flat_map(|file| file.types());
        out.extend(
            types
                .filter(|t| !t.nested && !t.namespace.is_empty() && !f.simple[x].contains(t.name))
                .map(|t| (t.name, t.namespace)),
        );
    }
    out.retain(|&(name, namespace)| {
        declared(files, y, name, namespace) == Some(true)
            && [x, MERGED]
                .iter()
                .all(|&v| declared(files, v, name, namespace) == Some(false))
    });
    out
}

/// Whether version `v` of the files declares the type; `None` if one of them
/// can't be read well enough to tell.
fn declared(files: &[&FileAnalysis], v: usize, name: &str, namespace: &str) -> Option<bool> {
    let mut found = false;
    for f in files.iter().filter(|f| f.mentions(v, name)) {
        if !f.tree_ok(v) {
            return None;
        }
        let mut types = f.csharp(v)?.types();
        found |= types.any(|t| !t.nested && t.name == name && t.namespace == namespace);
    }
    Some(found)
}

/// A type `namespace.name` that `side` gave the new names `to`: one for each
/// type that base has under the name, as two projects may each have one.
struct Renamed<'f> {
    side: MergeSide,
    name: &'f str,
    namespace: &'f str,
    to: BTreeSet<&'f str>,
}

/// The uses of the old name in one file of the merge.
struct Broken<'f> {
    path: Option<&'f str>,
    side: MergeSide,
    name: &'f str,
    namespace: &'f str,
    to: BTreeSet<&'f str>,
    uses: Vec<Use>,
}

impl<'f> Renamed<'f> {
    /// `None` if `side` may not have renamed it, or still uses the old name.
    fn new(
        files: &[&'f FileAnalysis],
        side: MergeSide,
        name: &'f str,
        namespace: &'f str,
    ) -> Option<Self> {
        let x = side.version();
        let gone = files
            .iter()
            .filter(|f| f.mentions(x, name))
            .all(|f| uses(f, x, name, namespace).is_some_and(|u| u.is_empty()));
        if !gone {
            return None;
        }
        // Only files with the last word of the namespace can declare it.
        let last = namespace.rsplit('.').next().unwrap_or(namespace);
        let of = |v: usize| -> Vec<(&'f str, TypeInfo<'f>)> {
            let files = files.iter().filter(|f| f.mentions(v, last));
            let files = files.filter_map(|f| Some((f.src[v], f.csharp(v)?)));
            files
                .flat_map(|(src, file)| file.types().map(move |t| (src, t)))
                .filter(|(_, t)| !t.nested && t.namespace == namespace)
                .collect()
        };
        let before = of(BASE);
        let known: HashSet<&str> = before.iter().map(|(_, t)| t.name).collect();
        let after = of(x);
        let new = || after.iter().filter(|(_, t)| !known.contains(t.name));
        let mut to = BTreeSet::new();
        for old in before.iter().filter(|(_, t)| t.name == name) {
            if old.1.partial || old.1.generic {
                return None;
            }
            let best = new().filter_map(|n| Some((likeness(old, n)?, n.1.name)));
            to.insert(best.max()?.1);
        }
        Some(Self {
            side,
            name,
            namespace,
            to,
        })
    }

    /// The uses that the other side wrote and the merge has, by file.
    fn new_uses(self, files: &[&'f FileAnalysis]) -> Vec<Broken<'f>> {
        let Self {
            side,
            name,
            namespace,
            to,
        } = self;
        let y = side.other().version();
        // Other types of the name, and whether one is nested.
        let (mut others, mut nested) = (Vec::new(), false);
        for f in files.iter().filter(|f| f.mentions(MERGED, name)) {
            let types = f.csharp(MERGED).into_iter().flat_map(|f| f.types());
            for t in types.filter(|t| t.name == name) {
                nested |= t.nested;
                others.push(t.namespace);
            }
        }
        let mut out = Vec::new();
        for f in files {
            if !f.mentions(MERGED, name) || !f.mentions(y, name) || !f.tree_ok(MERGED) {
                continue;
            }
            let [Some(mut found), Some(written)] = [MERGED, y].map(|v| uses(f, v, name, namespace))
            else {
                continue;
            };
            found.retain(|u| {
                !u.conditional && (u.full || !nested && !others.iter().any(|n| u.sees(n)))
            });
            found.truncate(written.len());
            if !found.is_empty() {
                out.push(Broken {
                    path: f.path,
                    side,
                    name,
                    namespace,
                    to: to.clone(),
                    uses: found,
                });
            }
        }
        out
    }
}

/// How sure it is that a type got the name of `new`: the number of member names
/// they share, `None` if that isn't more than half of them.
fn likeness(old: &(&str, TypeInfo), new: &(&str, TypeInfo)) -> Option<usize> {
    let members = |t: &TypeInfo| -> HashSet<String> {
        let names = t.members.iter().filter(|m| **m != t.name);
        names.map(|m| m.to_string()).collect()
    };
    let [had, has] = [&old.1, &new.1].map(members);
    if !had.is_empty() {
        let shared = had.intersection(&has).count();
        return (shared * 2 > had.len()).then_some(shared);
    }
    let words = |(src, t): &(&str, TypeInfo)| -> Vec<String> {
        let text = src.get(t.range.clone()).unwrap_or_default();
        let words = text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        let words = words.filter(|w| !w.is_empty());
        words
            .map(|w| if w == t.name { "" } else { w }.to_string())
            .collect()
    };
    (has.is_empty() && words(old) == words(new)).then_some(0)
}

/// A place that names the type.
struct Use {
    /// With its namespace.
    full: bool,
    /// It is in an `#if`.
    conditional: bool,
    /// The namespace around it, and those of the file's `using`s.
    namespace: String,
    usings: Vec<String>,
}

impl Use {
    /// Whether the types of `namespace` have their simple names here.
    fn sees(&self, namespace: &str) -> bool {
        sees(&self.namespace, &self.usings, namespace)
    }
}

fn sees(around: &str, usings: &[String], namespace: &str) -> bool {
    let inside = around
        .strip_prefix(namespace)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    namespace.is_empty() || inside || usings.iter().any(|u| u == namespace)
}

/// The uses of the type `namespace.name` in version `v` of `f`; `None` without
/// a tree.
fn uses(f: &FileAnalysis, v: usize, name: &str, namespace: &str) -> Option<Vec<Use>> {
    let file = f.csharp(v)?;
    let tree = f.tree(v)?;
    let src = f.src[v];
    let root = namespace.split('.').next().unwrap_or(namespace);
    let (bare, rooted) = (!file.has_other(name), !file.has_other(root));
    let full = format!("{namespace}.{name}");
    let usings = usings(&tree, src);
    let mut out = Vec::new();
    let mut branches = 0;
    walk(&tree, |node| {
        count_branches(node, &mut branches);
        let is_full = match node.kind() {
            "qualified_name" | "member_access_expression" => {
                let last = node.child_by_field_name("name").map(|n| n.byte_range());
                if last.and_then(|r| src.get(r)) != Some(name) {
                    return;
                }
                let written = compact(node, src);
                match written.strip_prefix("global::") {
                    Some(path) => path == full,
                    None => rooted && written == full,
                }
            }
            _ => false,
        };
        let is_bare = || {
            bare && node.kind() == "identifier"
                && src.get(node.byte_range()) == Some(name)
                && is_type_use(node)
        };
        if !is_full && !is_bare() {
            return;
        }
        let around = namespace_of(&tree, node, src);
        if is_full || sees(&around, &usings, namespace) {
            out.push(Use {
                full: is_full,
                conditional: branches > 0,
                namespace: around,
                usings: usings.clone(),
            });
        }
    });
    Some(out)
}

fn compact(node: Node, src: &str) -> String {
    let text = src.get(node.byte_range()).unwrap_or_default();
    text.split_whitespace().collect()
}

/// The namespaces that the file's `using N;` directives name, outside any `#if`.
fn usings(tree: &Tree, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut branches = 0;
    walk(tree, |node| {
        count_branches(node, &mut branches);
        if branches > 0
            || node.kind() != "using_directive"
            || node.child_by_field_name("name").is_some()
        {
            return;
        }
        let mut cursor = node.walk();
        if node.children(&mut cursor).any(|c| c.kind() == "static") {
            return;
        }
        if let Some(of) = named_children(node).last() {
            out.push(compact(*of, src).trim_start_matches("global::").to_string());
        }
    });
    out
}

/// Whether the identifier `node` is at a place for a type, or before a dot.
fn is_type_use(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    match parent.kind() {
        "member_access_expression" => is("expression"),
        "qualified_name" => is("qualifier"),
        "base_list" | "type_argument_list" => true,
        "as_expression" | "is_expression" => is("right"),
        _ => is("type") || is("returns"),
    }
}

/// Keeps `open` at the number of `#if`s that a walk is in: their lines are nodes
/// beside the code between them, not around it.
fn count_branches(node: Node, open: &mut usize) {
    match node.kind() {
        "preproc_if" => *open += 1,
        "preproc_endif" => *open = open.saturating_sub(1),
        _ => {}
    }
}

/// The namespace around `node`.
fn namespace_of(tree: &Tree, node: Node, src: &str) -> String {
    let name_of = |n: Node| n.child_by_field_name("name").map(|n| compact(n, src));
    let mut names: Vec<String> = Vec::new();
    let mut at = node.parent();
    while let Some(n) = at {
        if n.kind() == "namespace_declaration" {
            names.extend(name_of(n));
        }
        at = n.parent();
    }
    // `namespace N;` holds the rest of the file, but not as its child.
    let top = named_children(tree.root_node());
    let whole = top
        .iter()
        .find(|n| n.kind() == "file_scoped_namespace_declaration");
    names.extend(whole.and_then(|n| name_of(*n)));
    names.reverse();
    names.join(".")
}

/// The files named like the types that the merge didn't change.
struct Unchanged {
    /// Each type such a file declares: its name, its namespace, and whether it
    /// is nested. `None` for a file that can't be read well enough to tell.
    types: BTreeMap<String, Vec<Option<(String, bool)>>>,
}

impl Unchanged {
    /// One listing of the repository, and one read if it has such files; `None`
    /// if that fails.
    fn read(
        repo: Option<&dyn RepoFiles>,
        changed: &HashSet<&str>,
        broken: &[Broken],
    ) -> Option<Self> {
        let mut types: BTreeMap<String, Vec<Option<(String, bool)>>> = BTreeMap::new();
        let Some(repo) = repo else {
            return Some(Self { types });
        };
        let names: BTreeSet<&str> = broken.iter().map(|b| b.name).collect();
        let named: Vec<String> = names.iter().map(|n| format!("{n}.cs")).collect();
        let mut paths = repo.files_named(&named)?;
        paths.retain(|p| !changed.contains(p.as_str()));
        if paths.is_empty() {
            return Some(Self { types });
        }
        let texts = repo.read(&paths);
        if texts.len() != paths.len() {
            return None;
        }
        for (path, text) in paths.iter().zip(texts) {
            let file = path.rsplit('/').next().unwrap_or(path);
            let name = file.strip_suffix(".cs").unwrap_or(file);
            let of = types.entry(name.to_string()).or_default();
            match text
                .as_deref()
                .and_then(|text| types_named(path, text, name))
            {
                Some(found) => of.extend(found.into_iter().map(Some)),
                None => of.push(None),
            }
        }
        Some(Self { types })
    }

    /// Whether the use `u` of `b` may be of a type in one of the files.
    fn may_be_meant(&self, b: &Broken, u: &Use) -> bool {
        let mut types = self.types.get(b.name).into_iter().flatten();
        types.any(|t| match t {
            None => true,
            Some((_, true)) => !u.full,
            Some((namespace, false)) if u.full => namespace == b.namespace,
            Some((namespace, false)) => u.sees(namespace),
        })
    }
}

/// The types of a namespace, not nested, that the file declares: name and
/// namespace. `None` if it can't be parsed.
fn top_types(path: &str, text: &str) -> Option<BTreeSet<(String, String)>> {
    let lang = Language::from_path(std::path::Path::new(path))?;
    let parsed = parse_with_tree(lang, text).ok()?;
    let file = super::csharp::read(&parsed.tree, text);
    let types = file
        .types()
        .filter(|t| !t.nested && !t.namespace.is_empty());
    Some(
        types
            .map(|t| (t.name.to_string(), t.namespace.to_string()))
            .collect(),
    )
}

/// The types `name` that the file declares, each with its namespace and whether
/// it is nested; `None` if it can't be parsed.
fn types_named(path: &str, text: &str, name: &str) -> Option<Vec<(String, bool)>> {
    let lang = Language::from_path(std::path::Path::new(path))?;
    let parsed = parse_with_tree(lang, text).ok()?;
    if parsed.tree.root_node().has_error() {
        return None;
    }
    let file = super::csharp::read(&parsed.tree, text);
    let types = file.types().filter(|t| t.name == name);
    Some(types.map(|t| (t.namespace.to_string(), t.nested)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`may_declare`] as its comment says it, line by line.
    fn declared_by_line<'t>(text: &'t str, names: &BTreeSet<String>) -> BTreeSet<&'t str> {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut out = BTreeSet::new();
        for line in text.lines().map(str::trim_start) {
            if line.starts_with("//") {
                continue;
            }
            for kind in [
                "class",
                "struct",
                "interface",
                "enum",
                "record",
                "union",
                "delegate",
            ] {
                let Some((before, after)) = line.split_once(kind) else {
                    continue;
                };
                if before.ends_with(is_word) || !after.starts_with(char::is_whitespace) {
                    continue;
                }
                let name = if kind == "delegate" {
                    let head = after.split('(').next().unwrap_or(after).trim_end();
                    head.rsplit(|c| !is_word(c)).next()
                } else {
                    after.trim_start().split(|c| !is_word(c)).next()
                };
                out.extend(name.filter(|name| names.contains(*name)));
            }
        }
        out
    }

    proptest::proptest! {
        /// Finding the kinds in the whole text, and reading only the lines
        /// between the common ends of two, answers as reading every line does.
        #[test]
        fn declarations_are_those_of_every_line(
            [start, old, new, end] in proptest::array::uniform4(
                "(class|record|enum|delegate|subclass|//|A|B|é| |\\(|;|\n|\r\n){0,12}"
            ),
        ) {
            let names = ["A", "B", "class"].map(String::from).into();
            let [base, side] = [&old, &new].map(|mid| format!("{start}{mid}{end}"));
            let [before, after] = [&base, &side].map(|text| declared_by_line(text, &names));
            proptest::prop_assert_eq!(&may_declare(&base, &names), &before);
            let gone: BTreeSet<&str> = before.difference(&after).copied().collect();
            proptest::prop_assert_eq!(no_longer_declared(&base, &side, &names), gone);
        }
    }

    #[test]
    fn a_declaration_that_moved_is_not_gone() {
        let names = ["A", "B"].map(String::from).into();
        for (base, side, gone) in [
            ("class A;\nclass B;\n", "class B;\nclass A;\n", vec![]),
            ("class A;\nx\nclass A;\n", "class A;\nx\ny\n", vec![]),
            ("class A;\nclass B;\n", "class C;\nclass B;\n", vec!["A"]),
            ("class A;\n", "", vec!["A"]),
            ("", "class A;\n", vec![]),
        ] {
            let found = no_longer_declared(base, side, &names);
            assert_eq!(found.into_iter().collect::<Vec<_>>(), gone, "{base:?}");
        }
    }

    #[test]
    fn a_declaration_is_seen_without_a_parse() {
        let names = BTreeSet::from(["Env".to_string(), "public".to_string()]);
        for (line, declares) in [
            ("public static class Env", true),
            ("    internal enum Env : byte { A }", true),
            ("public record struct Env(int A);", true),
            ("public delegate Task<int> Env(int a);", true),
            ("class EnvTest { Env e; }", false),
            ("var subclass = Env.Get();", false),
            ("run(delegate (Env e) { });", false),
            ("/// The class Env is public", false),
            ("where T : class, Env", false),
        ] {
            assert_eq!(
                may_declare(line, &names).contains("Env"),
                declares,
                "{line}"
            );
            assert!(!may_declare(line, &names).contains("public"), "{line}");
        }
    }

    #[test]
    fn a_namespace_is_seen_without_a_parse() {
        let text = "\u{feff}namespace A.B;\n  namespace C {\nnamespaces D;\n// namespace E\n";
        assert_eq!(namespace_lines(text).collect::<Vec<_>>(), ["A.B", "C"]);
    }
}
