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
//! # Still missed
//!
//! Types without a namespace; `C` where only a `global using` brings `N`; a name
//! written in part (`Testing.TestEnvironment`); attributes, `nameof(C)` and
//! comments; code in an `#if`; and a file with a syntax error that has the name.

use super::csharp::{is_csharp, TypeInfo};
use super::{mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles};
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
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| is_csharp(f.lang)).collect();
    let mut broken: Vec<Broken> = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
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
        return;
    }
    let Some(unchanged) = Unchanged::read(repo, changed, &broken) else {
        return;
    };
    for b in broken {
        let uses = b.uses.iter().filter(|u| !unchanged.may_be_meant(&b, u));
        let count = uses.count();
        let reported = out.iter().any(|o| {
            o.kind == FindingKind::BrokenReference
                && o.path.as_deref() == b.path
                && o.symbol == b.name
        });
        if count == 0 || reported {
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
