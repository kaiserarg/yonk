//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! member to a TypeScript interface, the other adds a class (or an
//! `implements` clause) that lacks it. Git merges both clean, but the class no
//! longer implements the interface (bead yonk-gnoo9).
//!
//! The same goes for a class that `extends` an abstract class, or one below
//! it, to which the other side added an abstract method, property or accessor
//! (bead yonk-1lp83.189). The finding is about the nearest class without
//! `abstract` that lacks the member, not about its subclasses. Files are only
//! parsed for this when a side added a line that may hold an abstract member,
//! or an abstract class with an `extends` clause.
//!
//! A base written `ns.K` is followed when `ns` is a namespace import (`import *
//! as ns`) of the one file of the merge that declares and exports `K` (bead
//! yonk-1lp83.268).
//!
//! Still missed for abstract classes: class expressions, `declare` classes, a
//! base taken from a package, a base `ns.K` whose `ns` is a package, a barrel
//! file, an `import type * as ns` or an `import ns = require()`, a longer path
//! (`a.b.K`), optional abstract members, `abstract accessor`, a subclass in a
//! `.js` file, and an existing abstract class that gets a base when `extends`
//! is on another line than `abstract class`. A gone class whose base is unknown
//! hides every such finding, since it may be the old name of a subclass that
//! was broken before the merge.
//!
//! It also reports `interface L extends K` and `class L implements K` that one
//! side added after the other turned the interface `K` into a type alias for a
//! union of object types, which TypeScript refuses (`TS2312`, `TS2422`; bead
//! yonk-1lp83.326). The merge must hold both files. Files are only parsed for
//! this when a side turned an `interface K` into a `type K` and the other
//! changed a file with an `extends` or `implements`. Still missed: a union with
//! an alternative that is not an object literal type (a named type, an
//! intersection), an alias of such an alias, a generic alias, a re-export,
//! `ns.K`, a `declare` interface or class, a class expression, and a use in a
//! `.d.ts` file. A declaration that is gone from its file hides the finding
//! when it had the problem before the merge or that can't be told.
//!
//! The class, the interface and all their bases must be top-level declarations
//! in files of the merge. An imported name is followed one step, through a
//! relative import to the one file of the merge it names, when that file
//! declares and exports it (bead yonk-0irnk). A re-export, an interface written
//! `ns.I` (after `implements`, or after `extends` of an interface), a package,
//! a path alias and a file outside the merge are unknown. So is a name declared
//! twice (merged declarations), in two script files (which share one global
//! scope) or inside a `declare module` or `declare global`, an index signature
//! and a computed key. Anything unknown gives no finding, since the merge
//! driver turns a clean merge with such a finding into a conflict.
//!
//! A re-export can rename, so a class that lists an unknown import may already
//! implement any interface of another file. A type alias is unknown too: a
//! class that lists one may implement any interface. A file that does not
//! parse may add to any declaration once it seems to hold a `declare module`
//! or `declare global` with an interface.
//!
//! `./i` names `i.ts` before `i/index.ts`. When a finding rests on an import of
//! an index file, the repository is asked once whether an unchanged file wins
//! over it ([`before_index`]); if one does, or that can't be told, there is no
//! finding (bead yonk-1lp83.65). [`super::check_merge`] has no repository to
//! ask and still takes the import for the index file.
//!
//! What a version declares is read into [`Decls`], which borrow only the
//! source text: a wide merge drops its syntax trees, and this check parses
//! them again one at a time.

use super::keys_ecma::resolves_to;
use super::moved_import_ecma::{before_index, not_shadowed};
use super::{
    plain_string, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED,
    OURS, THEIRS,
};
use crate::Language;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use tree_sitter::{Node, Tree};

/// Members every object has, so no class lacks them.
const OBJECT_MEMBERS: [&str; 7] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// A top-level declaration: the index of its file in [`World::files`] and its
/// name there.
type Id<'s> = (usize, &'s str);

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    all: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = all
        .iter()
        .filter(|f| matches!(f.lang, Language::TypeScript | Language::Tsx))
        .collect();
    // The merge took one side whole. A single file often equals one side: the
    // interface's file when only the other side touched the class.
    let same = |v: usize| files.iter().all(|f| f.src[v] == f.src[MERGED]);
    let one_side = || [BASE, OURS, THEIRS].into_iter().any(same);
    let homes = union_homes(&files);
    if !homes.is_empty() && !one_side() {
        if let Some(found) = union_bases(&files, &homes, opaque) {
            out.extend(not_shadowed(all, repo, found));
        }
    }
    let any = |word: &str| files.iter().any(|f| f.src[MERGED].contains(word));
    let ifaces = any("implements") && any("interface");
    let abstracts =
        any("abstract") && any("extends") && files.iter().any(|f| adds_abstract(&f.src));
    if !(ifaces || abstracts) || one_side() {
        return;
    }
    let Some(merged) = World::new(&files, MERGED, &[]) else {
        return;
    };
    let mut candidates = candidates(&merged, abstracts);
    candidates.retain(|c| !opaque.iter().any(|text| may_declare(text, c)));
    if candidates.is_empty() {
        return;
    }
    let [Some(base), Some(ours), Some(theirs)] =
        [BASE, OURS, THEIRS].map(|v| World::new(&files, v, &[]))
    else {
        return;
    };
    let inputs = [base, ours, theirs];
    let gone = inputs.each_ref().map(|v| v.gone_from(&merged));
    let mut found = Vec::new();
    // The abstract members reported for a class, each at one ancestor only.
    let mut reported: HashSet<(Id, &str)> = HashSet::new();
    for Candidate {
        class,
        iface,
        extends,
        lacks,
    } in candidates
    {
        let mut versions = inputs.iter().zip(&gone);
        if !extends && versions.any(|(v, gone)| v.broken_elsewhere(iface, gone)) {
            continue;
        }
        let [Some(in_base), Some(in_ours), Some(in_theirs)] = inputs.each_ref().map(|v| {
            if extends {
                v.abstracts(iface)
            } else {
                v.required(iface)
            }
        }) else {
            continue;
        };
        let path = |id: Id| files.get(id.0).and_then(|f| f.path);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (added, other) = match side {
                MergeSide::Ours => (&in_ours, &in_theirs),
                MergeSide::Theirs => (&in_theirs, &in_ours),
            };
            let members: Vec<&str> = lacks
                .iter()
                .copied()
                .filter(|m| requires(added, m) && !requires(other, m) && !requires(&in_base, m))
                .filter(|m| {
                    inputs.iter().zip(&gone).all(|(v, gone)| {
                        if extends {
                            v.leaves_open(class, m) == Some(false) && !v.left_open(gone, m)
                        } else {
                            v.lacks(class, iface, m) == Some(false)
                        }
                    })
                })
                .filter(|m| !extends || reported.insert((class, *m)))
                .collect();
            if members.is_empty() {
                continue;
            }
            let elsewhere = path(iface).filter(|_| iface.0 != class.0);
            let finding = Finding {
                path: path(class).map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: iface.1.to_string(),
                side: Some(side),
                message: message(class.1, iface.1, extends, elsewhere, side, &members),
            };
            found.push((finding, merged.winners(class, iface)));
        }
    }
    out.extend(not_shadowed(all, repo, found));
}

/// The files in which a side may have turned an interface into a union type,
/// if the other side changed a file that may use it as a base.
fn union_homes(files: &[&FileAnalysis]) -> Vec<usize> {
    let mut out = Vec::new();
    for (side, other) in [(OURS, THEIRS), (THEIRS, OURS)] {
        let homes = files.iter().enumerate();
        let homes = homes.filter(|(_, f)| turns_into_union(f.src[BASE], f.src[side]));
        let before = out.len();
        out.extend(homes.map(|(file, _)| file));
        let uses = |f: &&FileAnalysis| {
            f.src[other] != f.src[BASE]
                && ["extends", "implements"]
                    .iter()
                    .any(|word| f.src[MERGED].contains(word))
        };
        if out.len() > before && !files.iter().any(uses) {
            out.truncate(before);
        }
    }
    out
}

/// Whether `after` has fewer `interface K` and more `type K` than `base` for
/// some name `K`, and a `|`.
fn turns_into_union(base: &str, after: &str) -> bool {
    if base == after || !base.contains("interface") || !after.contains('|') {
        return false;
    }
    let types = declared(after, "type");
    if types.is_empty() {
        return false;
    }
    let count = |of: &HashMap<&str, usize>, name: &str| of.get(name).copied().unwrap_or(0);
    let old_types = declared(base, "type");
    let ifaces = declared(after, "interface");
    declared(base, "interface")
        .into_iter()
        .any(|(name, n)| count(&ifaces, name) < n && count(&types, name) > count(&old_types, name))
}

/// How often each name follows the word `keyword` in `text`.
fn declared<'s>(text: &'s str, keyword: &str) -> HashMap<&'s str, usize> {
    let mut out = HashMap::new();
    let mut parts = text.split(keyword);
    let mut before = parts.next().unwrap_or_default();
    for part in parts {
        let after = part.trim_start();
        if after.len() < part.len() && !before.ends_with(is_word) {
            let name = after.split(|c| !is_word(c)).next().unwrap_or_default();
            *out.entry(name).or_default() += 1;
        }
        before = part;
    }
    out.remove("");
    out
}

/// An interface or class `user` of the merge that names `target`, a union
/// type, as a base.
struct UnionUse<'s> {
    user: Id<'s>,
    target: Id<'s>,
    /// The name of `target` in the file of `user`.
    name: &'s str,
    interface: bool,
}

/// A finding for each interface or class that one side made extend or
/// implement an interface which the other side turned into a union type, with
/// the paths that would win over the import behind it. `homes` are the files
/// of [`union_homes`]. `None` when a version can't be parsed again.
fn union_bases(
    files: &[&FileAnalysis],
    homes: &[usize],
    opaque: &[&str],
) -> Option<Vec<(Finding, BTreeSet<String>)>> {
    let merged = World::new(files, MERGED, homes)?;
    let mut uses = merged.union_uses();
    uses.retain(|u| {
        let candidate = Candidate {
            class: u.user,
            iface: u.target,
            extends: false,
            lacks: Vec::new(),
        };
        !opaque.iter().any(|text| may_declare(text, &candidate))
    });
    if uses.is_empty() {
        return Some(Vec::new());
    }
    let base = World::new(files, BASE, homes)?;
    let ours = World::new(files, OURS, homes)?;
    let theirs = World::new(files, THEIRS, homes)?;
    let is_interface = |v: &World, id: Id| v.declaration(id).is_some_and(|d| d.interface);
    let mut found = Vec::new();
    for UnionUse {
        user,
        target,
        name,
        interface,
    } in uses
    {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (turned, other) = match side {
                MergeSide::Ours => (&ours, &theirs),
                MergeSide::Theirs => (&theirs, &ours),
            };
            let uses_it = |v: &World| {
                let decl = v.declaration(user).filter(|d| !d.unsure)?;
                v.names(user.0, decl, target)
            };
            if !turned.is_union(target)
                || !is_interface(&base, target)
                || !is_interface(other, target)
                || uses_it(other) != Some(true)
                || [&base, turned]
                    .iter()
                    .any(|v| v.may_name(user, target) != Some(false))
                || turned.gone_may_name(&merged, target)
            {
                continue;
            }
            let path = |id: Id| files.get(id.0).and_then(|f| f.path);
            let home = path(target)
                .filter(|_| target.0 != user.0)
                .map(|f| format!(" ({f})"))
                .unwrap_or_default();
            let (noun, how) = if interface {
                ("interface", "extend")
            } else {
                ("class", "implement")
            };
            let finding = Finding {
                path: path(user).map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: target.1.to_string(),
                side: Some(side),
                message: format!(
                    "{} turned interface `{}`{home} into a union type, but {} made {noun} `{}` \
                     {how} it, which TypeScript refuses in the merge",
                    side.name(),
                    target.1,
                    side.other().name(),
                    user.1,
                ),
            };
            let import = merged.files.get(user.0).and_then(|f| f.imports.get(name));
            let shadows = match import {
                Some(Some(Import::Named(source, _))) => {
                    before_index(path(user), source, path(target))
                }
                _ => Vec::new(),
            };
            found.push((finding, shadows.into_iter().collect()));
        }
    }
    Some(found)
}

/// Whether a side has more copies than base of a line that may declare an
/// abstract member, or an abstract class with a base. Copies count: the same
/// `abstract run(): void;` may already be in another class.
fn adds_abstract(src: &[&str; 4]) -> bool {
    fn relevant(line: &&str) -> bool {
        let mut after = line.split("abstract").skip(1).peekable();
        after.peek().is_some()
            && !line.starts_with("//")
            && !line.starts_with('*')
            && (line.contains("extends")
                || after.any(|rest| !rest.trim_start().starts_with("class")))
    }
    let lines = |v: usize| src[v].lines().map(str::trim).filter(relevant);
    [OURS, THEIRS].into_iter().any(|side| {
        if src[side] == src[BASE] || !src[side].contains("abstract") {
            return false;
        }
        let mut copies: HashMap<&str, usize> = HashMap::new();
        for line in lines(BASE) {
            *copies.entry(line).or_default() += 1;
        }
        lines(side).any(|line| match copies.get_mut(line) {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        })
    })
}

/// Whether `text`, a file that could not be analyzed, may declare (or add to)
/// the class or the interface of `candidate`, or add to one of their bases.
fn may_declare(text: &str, candidate: &Candidate) -> bool {
    // `declare module` and `declare global` reach any declaration.
    let has = |word: &str| text.contains(word);
    if has("interface") && has("declare") && (has("module") || has("global")) {
        return true;
    }
    [candidate.class.1, candidate.iface.1].iter().any(|name| {
        ["interface", "class"].iter().any(|keyword| {
            text.split(&format!("{keyword} {name}"))
                .skip(1)
                .any(|rest| !rest.starts_with(is_word))
        })
    })
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn requires(of: &BTreeMap<&str, bool>, member: &str) -> bool {
    of.get(member) == Some(&true)
}

/// `iface` is an abstract class if `extends`, and `file` is its file when that
/// is not the class's own.
fn message(
    class: &str,
    iface: &str,
    extends: bool,
    file: Option<&str>,
    side: MergeSide,
    members: &[&str],
) -> String {
    let (noun, it) = match members {
        [_] => ("member", "it"),
        _ => ("members", "them"),
    };
    let (what, how) = if extends {
        ("abstract", "extends")
    } else {
        ("required", "implements")
    };
    let names: Vec<String> = members.iter().map(|m| format!("`{m}`")).collect();
    let file = file.map(|f| format!(" ({f})")).unwrap_or_default();
    format!(
        "{} added {what} {noun} {} to `{iface}`{file}, but class `{class}`, which {how} \
         it, lacks {it} in the merge",
        side.name(),
        names.join(", ")
    )
}

/// A class of the merge that lacks required members of an interface it
/// implements, or abstract members of a class it extends.
struct Candidate<'s> {
    class: Id<'s>,
    /// The interface, or the abstract class if `extends`.
    iface: Id<'s>,
    extends: bool,
    lacks: Vec<&'s str>,
}

/// The candidates among the classes of the merge, by file and in source order:
/// those that extend an abstract class only if `abstracts`.
fn candidates<'s>(merged: &World<'s>, abstracts: bool) -> Vec<Candidate<'s>> {
    let mut out = Vec::new();
    for (file, decls) in merged.files.iter().enumerate() {
        for name in &decls.classes {
            let class = (file, *name);
            // Unknown when `class` is declared twice.
            let Some(decl) = merged.declaration(class).filter(|d| d.checked) else {
                continue;
            };
            if abstracts {
                merged.open_ancestors(class, &mut out);
            }
            let mut seen = HashSet::new();
            let ifaces: Vec<Id> = decl
                .implements
                .iter()
                .filter_map(|listed| merged.resolve(file, listed.name?))
                .filter(|id| seen.insert(*id))
                .collect();
            if ifaces.is_empty() {
                continue;
            }
            let Some(members) = merged.members(class) else {
                continue;
            };
            for iface in ifaces {
                let Some(required) = merged.required(iface) else {
                    continue;
                };
                let lacks: Vec<&str> = required
                    .into_iter()
                    .filter(|(m, required)| {
                        *required && !members.contains(m) && !OBJECT_MEMBERS.contains(m)
                    })
                    .map(|(m, _)| m)
                    .collect();
                if !lacks.is_empty() {
                    out.push(Candidate {
                        class,
                        iface,
                        extends: false,
                        lacks,
                    });
                }
            }
        }
    }
    out
}

/// Whether a comment right above `statement`, or in it before the body of
/// `class`, turns off type errors.
fn silenced(statement: Node, class: Node, src: &str) -> bool {
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    let end = class
        .child_by_field_name("body")
        .map_or(class.end_byte(), |body| body.start_byte());
    src.get(first.start_byte()..end).map_or(true, |head| {
        head.contains("@ts-ignore") || head.contains("@ts-expect-error")
    })
}

/// Whether a type parameter of `node` has one of the `names`, which then do
/// not mean what they mean outside.
fn has_parameter(node: Node, names: &[&str], src: &str) -> bool {
    let parameters = node.child_by_field_name("type_parameters");
    parameters.map_or_else(Vec::new, children).iter().any(|p| {
        let name = p.child_by_field_name("name");
        name.and_then(|n| src.get(n.byte_range()))
            .map_or(true, |name| names.contains(&name))
    })
}

/// Whether the type `value` is a union of nothing but object literal types
/// with members, at least two of them different.
fn object_union(value: Node, src: &str) -> bool {
    let mut texts = HashSet::new();
    // Unions nest as deeply as they are long, so don't recurse.
    let mut stack = vec![value];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "union_type" | "parenthesized_type" => stack.extend(children(node)),
            "object_type" if !children(node).is_empty() => {
                let Some(text) = src.get(node.byte_range()) else {
                    return false;
                };
                // `{ a: 1; }` is `{a: 1}`.
                let skip = |c: &char| !c.is_whitespace() && !matches!(c, ';' | ',');
                texts.insert(text.chars().filter(skip).collect::<String>());
            }
            _ => return false,
        }
    }
    texts.len() > 1
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

fn has_child(node: Node, kinds: &[&str]) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| kinds.contains(&c.kind()));
    found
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
        .filter(|n| !is_comment(*n))
        .collect()
}

/// Add `value` for `key`: `None` once it has two different ones.
fn bind<'s, V: PartialEq>(map: &mut HashMap<&'s str, Option<V>>, key: &'s str, value: Option<V>) {
    match map.entry(key) {
        Entry::Occupied(mut known) => {
            if *known.get() != value {
                known.insert(None);
            }
        }
        Entry::Vacant(entry) => {
            entry.insert(value);
        }
    }
}

/// What an imported name stands for, with the module it comes from.
#[derive(Clone, Copy, PartialEq)]
enum Import<'s> {
    /// One export: the module and the name there (`default` for a default
    /// import).
    Named(&'s str, &'s str),
    /// All exports of the module: `* as ns`.
    Space(&'s str),
}

/// A name after `extends`: `K`, or `ns.K` with `ns` as its `space`.
#[derive(Clone, Copy, PartialEq)]
struct Base<'s> {
    space: Option<&'s str>,
    name: &'s str,
}

impl<'s> Base<'s> {
    fn plain(name: &'s str) -> Self {
        Base { space: None, name }
    }
}

/// An interface or a class, read from its syntax tree.
struct Decl<'s> {
    interface: bool,
    is_abstract: bool,
    /// Its own members: of an interface each with whether it is required, of a
    /// class the instance members and parameter properties, each with whether
    /// it is abstract (an optional one is not). `None`: one is unreadable.
    members: Option<Vec<(&'s str, bool)>>,
    /// What it extends, as written: `ns.K` only for a class. `None`: one is
    /// unreadable (`mixin(B)`).
    bases: Option<Vec<Base<'s>>>,
    /// The types a class lists after `implements`.
    implements: Vec<Listed<'s>>,
    /// Whether it is a class that must have every member itself (not an
    /// abstract one) and whose type errors are not turned off.
    checked: bool,
    /// Whether its type errors may be turned off, or a base it lists is one of
    /// its type parameters.
    unsure: bool,
}

impl<'s> Decl<'s> {
    /// The names of the types that an interface extends, or that a class
    /// implements: `None` in the list for `ns.I`. `None` when one is
    /// unreadable.
    fn supertypes(&self) -> Option<Vec<Option<&'s str>>> {
        if !self.interface {
            return Some(self.implements.iter().map(|l| l.name).collect());
        }
        let bases = self.bases.as_ref()?.iter();
        Some(bases.map(|b| b.space.is_none().then_some(b.name)).collect())
    }

    /// Whether it is a class that extends something, perhaps unreadable.
    fn has_base(&self) -> bool {
        !self.interface && self.bases.as_ref().map_or(true, |bases| !bases.is_empty())
    }

    fn has_heritage(&self) -> bool {
        !self.implements.is_empty() || self.has_base()
    }
}

/// A type a class lists after `implements`.
struct Listed<'s> {
    /// Its name in the class's file: `None` for `ns.I`.
    name: Option<&'s str>,
    /// Whether it comes from another file: imported, or written `ns.I`.
    foreign: bool,
}

/// What one version of a file declares, imports and exports.
struct Decls<'s> {
    path: Option<&'s str>,
    /// Empty when this version lacks the file.
    src: &'s str,
    /// Its interfaces and classes. `None`: declared more than once, or not a
    /// plain top-level declaration.
    by_name: HashMap<&'s str, Option<Decl<'s>>>,
    /// The classes with an `implements` or `extends` clause, in source order.
    classes: Vec<&'s str>,
    /// Its type aliases, which may name any interface, each with whether it is
    /// a plain top-level one for an [`object_union`].
    aliases: HashMap<&'s str, bool>,
    /// What each imported name stands for. `None`: unknown (`import type * as
    /// ns`, `import ns = require()`), or bound more than once.
    imports: HashMap<&'s str, Option<Import<'s>>>,
    /// The local name of each export, without re-exports. `None`: unknown.
    exports: HashMap<&'s str, Option<&'s str>>,
    /// Names declared in a `declare module` or `declare global`, which may add
    /// to a declaration of another file.
    augmented: HashSet<&'s str>,
    /// Whether it has no top-level import or export, so that its declarations
    /// are global.
    script: bool,
}

impl<'s> Decls<'s> {
    fn empty(path: Option<&'s str>, src: &'s str) -> Self {
        Decls {
            path,
            src,
            by_name: HashMap::new(),
            classes: Vec::new(),
            aliases: HashMap::new(),
            imports: HashMap::new(),
            exports: HashMap::new(),
            augmented: HashSet::new(),
            script: true,
        }
    }

    fn new(path: Option<&'s str>, tree: &Tree, src: &'s str) -> Self {
        let mut decls = Decls::empty(path, src);
        for statement in children(tree.root_node()) {
            match statement.kind() {
                "import_statement" => decls.add_import(statement),
                "export_statement" => decls.add_export(statement),
                _ => continue,
            }
            decls.script = false;
        }
        let mut module_end = 0;
        walk(tree, |node| {
            let global = node.kind() == "ambient_declaration" && has_child(node, &["global"]);
            if global || node.kind() == "module" {
                module_end = module_end.max(node.end_byte());
            }
            if node.kind() == "type_alias_declaration" {
                decls.add_alias(node);
            }
            if !matches!(
                node.kind(),
                "interface_declaration" | "class_declaration" | "abstract_class_declaration"
            ) {
                return;
            }
            let Some(name) = decls.name(node) else {
                return;
            };
            if node.start_byte() < module_end {
                decls.augmented.insert(name);
            }
            let mut statement = node;
            if let Some(export) = node.parent().filter(|p| p.kind() == "export_statement") {
                statement = export;
            }
            let top = statement.parent().is_some_and(|p| p.kind() == "program");
            if let Some(known) = decls.by_name.get_mut(name) {
                *known = None;
                return;
            }
            let decl = top.then(|| decls.read(statement, node));
            if decl.as_ref().is_some_and(Decl::has_heritage) {
                decls.classes.push(name);
            }
            decls.by_name.insert(name, decl);
        });
        decls
    }

    fn add_alias(&mut self, node: Node) {
        let Some(name) = self.name(node) else {
            return;
        };
        let mut statement = node.parent();
        if let Some(export) = statement.filter(|p| p.kind() == "export_statement") {
            statement = export.parent();
        }
        let union = statement.is_some_and(|p| p.kind() == "program")
            && node.child_by_field_name("type_parameters").is_none()
            && node
                .child_by_field_name("value")
                .is_some_and(|value| object_union(value, self.src));
        self.aliases
            .entry(name)
            .and_modify(|known| *known = false)
            .or_insert(union);
    }

    fn add_import(&mut self, statement: Node) {
        let source = statement
            .child_by_field_name("source")
            .and_then(|s| plain_string(s, self.src));
        for clause in children(statement) {
            // `import x = require(..)` binds an unknown name.
            if !matches!(clause.kind(), "import_clause" | "import_require_clause") {
                continue;
            }
            for part in children(clause) {
                match part.kind() {
                    "identifier" => {
                        let from = source.filter(|_| clause.kind() == "import_clause");
                        self.bind_import(
                            self.text(part),
                            from.map(|s| Import::Named(s, "default")),
                        );
                    }
                    "namespace_import" => {
                        // `import type * as ns` is no value to extend.
                        let from = source.filter(|_| !has_child(statement, &["type"]));
                        for name in children(part) {
                            self.bind_import(self.text(name), from.map(Import::Space));
                        }
                    }
                    "named_imports" => {
                        for spec in children(part) {
                            let name = self.name(spec);
                            let alias = spec.child_by_field_name("alias");
                            let local = alias.map_or(name, |a| self.text(a));
                            let from = source.zip(name);
                            self.bind_import(local, from.map(|(s, n)| Import::Named(s, n)));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn bind_import(&mut self, local: Option<&'s str>, from: Option<Import<'s>>) {
        let Some(local) = local else {
            return;
        };
        // Bound twice is unknown, even from one place.
        let from = from.filter(|_| !self.imports.contains_key(local));
        self.imports.insert(local, from);
    }

    fn add_export(&mut self, statement: Node) {
        if statement.child_by_field_name("source").is_some() {
            return;
        }
        let default = has_child(statement, &["default"]);
        if let Some(declaration) = statement.child_by_field_name("declaration") {
            if let Some(name) = self.name(declaration) {
                let exported = if default { "default" } else { name };
                bind(&mut self.exports, exported, Some(name));
            }
        } else if let Some(value) = statement.child_by_field_name("value") {
            let local = (value.kind() == "identifier").then(|| self.text(value));
            bind(&mut self.exports, "default", local.flatten());
        } else if let Some(clause) = child(statement, "export_clause") {
            for spec in children(clause) {
                let name = self.name(spec);
                let alias = spec.child_by_field_name("alias");
                if let Some(exported) = alias.map_or(name, |a| self.text(a)) {
                    bind(&mut self.exports, exported, name);
                }
            }
        }
    }

    fn text(&self, node: Node) -> Option<&'s str> {
        self.src.get(node.byte_range())
    }

    fn name(&self, node: Node) -> Option<&'s str> {
        self.text(node.child_by_field_name("name")?)
    }

    /// Whether `name` is known to be a top-level declaration of this file.
    fn declares(&self, name: &str) -> bool {
        matches!(self.by_name.get(name), Some(Some(_))) && !self.imports.contains_key(name)
    }

    /// The name of the type `node`, `I` or `I<T>`: `None` for any other type.
    fn type_name(&self, node: Node) -> Option<&'s str> {
        let node = type_head(node)?;
        (node.kind() == "type_identifier").then(|| self.text(node))?
    }

    /// The key of the member `node`: `None` when it is computed, a number or
    /// written with an escape.
    fn key(&self, node: Node) -> Option<&'s str> {
        let name = node.child_by_field_name("name")?;
        match name.kind() {
            "property_identifier" | "private_property_identifier" => {
                self.text(name).filter(|t| !t.contains('\\'))
            }
            _ => plain_string(name, self.src),
        }
    }

    /// The top-level interface or class `node`, declared by `statement`.
    fn read(&self, statement: Node, node: Node) -> Decl<'s> {
        if node.kind() == "interface_declaration" {
            let bases = child(node, "extends_type_clause").map_or_else(Vec::new, children);
            let names: Vec<&str> = bases.iter().filter_map(|b| self.type_name(*b)).collect();
            return Decl {
                interface: true,
                is_abstract: false,
                members: self.interface_members(node),
                bases: bases
                    .into_iter()
                    .map(|b| self.type_name(b).map(Base::plain))
                    .collect(),
                implements: Vec::new(),
                checked: false,
                unsure: silenced(statement, node, self.src)
                    || has_parameter(node, &names, self.src),
            };
        }
        let heritage = child(node, "class_heritage");
        let clause = |kind: &str| heritage.and_then(|h| child(h, kind));
        let bases = match clause("extends_clause") {
            Some(clause) => clause
                .child_by_field_name("value")
                .and_then(|base| self.class_base(base))
                .map(|base| vec![base]),
            None => Some(Vec::new()),
        };
        let listed = clause("implements_clause").map_or_else(Vec::new, children);
        let implements: Vec<Listed> = listed.into_iter().filter_map(|n| self.listed(n)).collect();
        let names: Vec<&str> = implements.iter().filter_map(|l| l.name).collect();
        let silenced = silenced(statement, node, self.src);
        Decl {
            interface: false,
            is_abstract: node.kind() == "abstract_class_declaration",
            members: self.class_members(node),
            bases,
            unsure: silenced || has_parameter(node, &names, self.src),
            implements,
            checked: node.kind() == "class_declaration"
                && !self.src.contains("@ts-nocheck")
                && !silenced,
        }
    }

    /// The class `node` names, `K` or `ns.K`: `None` for any other expression.
    fn class_base(&self, node: Node) -> Option<Base<'s>> {
        match node.kind() {
            "identifier" => self.text(node).map(Base::plain),
            "member_expression" if !has_child(node, &["optional_chain"]) => {
                let part = |field: &str, kind: &str| {
                    let part = node.child_by_field_name(field)?;
                    (part.kind() == kind).then(|| self.text(part))?
                };
                Some(Base {
                    space: Some(part("object", "identifier")?),
                    name: part("property", "property_identifier")?,
                })
            }
            _ => None,
        }
    }

    /// The type `node` of an `implements` clause: `None` when it is no name.
    fn listed(&self, node: Node) -> Option<Listed<'s>> {
        if let Some(name) = self.type_name(node) {
            return Some(Listed {
                name: Some(name),
                foreign: self.imports.contains_key(name),
            });
        }
        (type_head(node)?.kind() == "nested_type_identifier").then_some(Listed {
            name: None,
            foreign: true,
        })
    }

    fn interface_members(&self, interface: Node) -> Option<Vec<(&'s str, bool)>> {
        children(interface.child_by_field_name("body")?)
            .into_iter()
            .map(|member| {
                matches!(member.kind(), "property_signature" | "method_signature")
                    .then(|| Some((self.key(member)?, !has_child(member, &["?"]))))?
            })
            .collect()
    }

    fn class_members(&self, class: Node) -> Option<Vec<(&'s str, bool)>> {
        let mut out = Vec::new();
        for member in children(class.child_by_field_name("body")?) {
            match member.kind() {
                "decorator" | "class_static_block" => continue,
                "method_definition"
                | "method_signature"
                | "abstract_method_signature"
                | "public_field_definition" => {}
                _ => return None,
            }
            if has_child(member, &["static"]) {
                continue;
            }
            let key = self.key(member)?;
            let open = has_child(member, &["abstract"])
                && !has_child(member, &["?"])
                && !key.starts_with('#');
            out.push((key, open));
            if key == "constructor" {
                self.parameter_properties(member, &mut out)?;
            }
        }
        Some(out)
    }

    /// Add the fields `constructor` declares in its parameters.
    fn parameter_properties(
        &self,
        constructor: Node,
        out: &mut Vec<(&'s str, bool)>,
    ) -> Option<()> {
        // A field named `constructor` has no parameters.
        let Some(parameters) = constructor.child_by_field_name("parameters") else {
            return Some(());
        };
        let modifiers = ["accessibility_modifier", "override_modifier", "readonly"];
        for parameter in children(parameters) {
            if has_child(parameter, &modifiers) {
                let pattern = parameter.child_by_field_name("pattern")?;
                if pattern.kind() != "identifier" {
                    return None;
                }
                out.push((self.text(pattern)?, false));
            }
        }
        Some(())
    }
}

/// The type `node` without its type arguments.
fn type_head(node: Node) -> Option<Node> {
    match node.kind() {
        "generic_type" => node.child_by_field_name("name"),
        _ => Some(node),
    }
}

/// Each member of the classes of `chain` with the index of the nearest class
/// that declares it, and whether it is abstract there.
fn nearest_members<'s>(chain: &[(Id<'s>, &Decl<'s>)]) -> BTreeMap<&'s str, (usize, bool)> {
    let mut out: BTreeMap<&str, (usize, bool)> = BTreeMap::new();
    for (at, (_, decl)) in chain.iter().enumerate() {
        for (member, open) in decl.members.iter().flatten() {
            let nearest = out.entry(*member).or_insert((at, *open));
            // One class may declare it twice: a body beats `abstract`.
            if nearest.0 == at {
                nearest.1 &= *open;
            }
        }
    }
    out
}

/// One version of every TypeScript file of the merge.
struct World<'s> {
    /// One for each file, so that an [`Id`] means the same in every version.
    files: Vec<Decls<'s>>,
    /// The [`Decls::augmented`] names of all files, and those that several
    /// script files declare.
    augmented: HashSet<&'s str>,
}

impl<'s> World<'s> {
    /// Version `v` of `files`, holding one syntax tree at a time. `None` when
    /// one can't be parsed again. The files `homes` are read for their type
    /// aliases, even without another declaration.
    fn new(files: &[&FileAnalysis<'s>], v: usize, homes: &[usize]) -> Option<Self> {
        let files: Vec<Decls> = files
            .iter()
            .enumerate()
            .map(|(at, f)| {
                let src = *f.src.get(v)?;
                // Without a declaration, nothing in it is ever looked up.
                if !src.contains("interface") && !src.contains("class") && !homes.contains(&at) {
                    return Some(Decls::empty(f.path, src));
                }
                Some(Decls::new(f.path, &*f.tree(v)?, src))
            })
            .collect::<Option<_>>()?;
        let mut augmented: HashSet<&str> =
            files.iter().flat_map(|f| &f.augmented).copied().collect();
        let mut global = HashSet::new();
        for name in files
            .iter()
            .filter(|f| f.script)
            .flat_map(|f| f.by_name.keys())
        {
            if !global.insert(*name) {
                augmented.insert(name);
            }
        }
        Some(World { files, augmented })
    }

    /// The declaration `name` means in `file`: one there, or one that a file
    /// it is imported from exports. `None` when that is unknown.
    fn resolve(&self, file: usize, name: &str) -> Option<Id<'s>> {
        let importer = self.files.get(file)?;
        let Some(import) = importer.imports.get(name) else {
            let (name, decl) = importer.by_name.get_key_value(name)?;
            return decl.is_some().then_some((file, *name));
        };
        if importer.by_name.contains_key(name) {
            return None;
        }
        match (*import)? {
            Import::Named(source, exported) => self.exported(importer, source, exported),
            Import::Space(_) => None,
        }
    }

    /// The declaration that `base`, written in `file`, means (see
    /// [`World::resolve`]). `None` when that is unknown.
    fn resolve_base(&self, file: usize, base: Base<'s>) -> Option<Id<'s>> {
        let Some(space) = base.space else {
            return self.resolve(file, base.name);
        };
        let importer = self.files.get(file)?;
        if importer.by_name.contains_key(space) {
            return None;
        }
        match (*importer.imports.get(space)?)? {
            Import::Space(source) => self.exported(importer, source, base.name),
            Import::Named(..) => None,
        }
    }

    /// The declaration that the module `source`, imported by `importer`,
    /// exports as `exported`. `None` unless one file of the merge is that
    /// module and declares it itself.
    fn exported(&self, importer: &Decls<'s>, source: &str, exported: &str) -> Option<Id<'s>> {
        let id = self.home(importer, source, exported)?;
        self.files.get(id.0)?.declares(id.1).then_some(id)
    }

    /// The file of the merge that is the module `source`, imported by
    /// `importer`, and the local name of what it exports as `exported`. `None`
    /// unless there is one such file.
    fn home(&self, importer: &Decls<'s>, source: &str, exported: &str) -> Option<Id<'s>> {
        // Any path `source` names contains this: skip the others cheaply.
        let last = source.rsplit('/').next().unwrap_or_default();
        let part = last.split('.').next().unwrap_or_default();
        let mut homes = self.files.iter().enumerate().filter(|(_, f)| {
            !f.src.is_empty()
                && f.path.is_some_and(|p| p.contains(part))
                && resolves_to(importer.path, source, f.path) == Some(true)
        });
        let (home, decls) = homes.next()?;
        if homes.next().is_some() {
            return None;
        }
        Some((home, (*decls.exports.get(exported)?)?))
    }

    /// Whether `id` is a type alias for an [`object_union`] and nothing else.
    fn is_union(&self, id: Id) -> bool {
        self.files.get(id.0).is_some_and(|f| {
            f.aliases.get(id.1) == Some(&true)
                && !f.by_name.contains_key(id.1)
                && !f.imports.contains_key(id.1)
        }) && !self.augmented.contains(id.1)
    }

    /// The union type ([`World::is_union`]) that `name` means in `file`, found
    /// like a declaration by [`World::resolve`].
    fn resolve_union(&self, file: usize, name: &'s str) -> Option<Id<'s>> {
        let importer = self.files.get(file)?;
        let id = match importer.imports.get(name) {
            None => (file, name),
            Some(import) => {
                if importer.by_name.contains_key(name) || importer.aliases.contains_key(name) {
                    return None;
                }
                match (*import)? {
                    Import::Named(source, exported) => self.home(importer, source, exported)?,
                    Import::Space(_) => return None,
                }
            }
        };
        self.is_union(id).then_some(id)
    }

    /// Each interface or class here with each union type that it lists as a
    /// base, by file and name. Without those whose errors nobody sees.
    fn union_uses(&self) -> Vec<UnionUse<'s>> {
        let mut out = Vec::new();
        for (file, decls) in self.files.iter().enumerate() {
            let declarations = [".d.ts", ".d.mts", ".d.cts"];
            if decls.src.contains("@ts-nocheck")
                || decls
                    .path
                    .is_some_and(|p| declarations.iter().any(|end| p.ends_with(end)))
            {
                continue;
            }
            let mut names: Vec<&str> = decls.by_name.keys().copied().collect();
            names.sort_unstable();
            for user in names {
                let Some(decl) = self.declaration((file, user)).filter(|d| !d.unsure) else {
                    continue;
                };
                let mut seen = HashSet::new();
                for name in decl.supertypes().into_iter().flatten().flatten() {
                    let Some(target) = self.resolve_union(file, name) else {
                        continue;
                    };
                    if seen.insert(target) {
                        out.push(UnionUse {
                            user: (file, user),
                            target,
                            name,
                            interface: decl.interface,
                        });
                    }
                }
            }
        }
        out
    }

    /// Whether `decl`, declared in `file`, lists `target`, an interface or a
    /// union type. `None` when an unknown type it lists may be `target`.
    fn names(&self, file: usize, decl: &Decl<'s>, target: Id<'s>) -> Option<bool> {
        let decls = self.files.get(file)?;
        let mut maybe = false;
        for name in decl.supertypes()? {
            let Some(name) = name else {
                maybe = true; // `ns.K`
                continue;
            };
            let id = self.resolve(file, name);
            match id.or_else(|| self.resolve_union(file, name)) {
                Some(id) if id == target => return Some(true),
                Some(_) => {}
                None => {
                    maybe |= name == target.1
                        || decls.imports.contains_key(name)
                        || decls.aliases.contains_key(name);
                }
            }
        }
        (!maybe).then_some(false)
    }

    /// Whether `user` is here and lists `target` (see [`World::names`]).
    fn may_name(&self, user: Id<'s>, target: Id<'s>) -> Option<bool> {
        match self.files.get(user.0)?.by_name.get(user.1) {
            None => Some(false),
            Some(decl) => self.names(user.0, decl.as_ref()?, target),
        }
    }

    /// Whether a declaration here whose name is gone from its file in `merged`
    /// lists `target` or is unknown. The other side may have renamed or moved
    /// it, so the merge would not have caused the problem.
    fn gone_may_name(&self, merged: &World, target: Id<'s>) -> bool {
        let files = self.files.iter().zip(&merged.files).enumerate();
        files.into_iter().any(|(file, (decls, after))| {
            let mut names = decls.by_name.keys();
            names.any(|name| {
                !after.by_name.contains_key(name)
                    && self.may_name((file, *name), target) != Some(false)
            })
        })
    }

    /// The files that would win over an index file which the imports behind
    /// "`class` implements `iface`" lead to: those of the interface, and of the
    /// bases of both.
    fn winners(&self, class: Id<'s>, iface: Id<'s>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut seen = HashSet::from([class, iface]);
        let mut queue = VecDeque::from([class, iface]);
        while let Some(id) = queue.pop_front() {
            let (Some(file), Some(decl)) = (self.files.get(id.0), self.declaration(id)) else {
                continue;
            };
            let bases = decl.bases.iter().flatten().map(|base| (*base, false));
            let listed = decl.implements.iter().filter(|_| id == class);
            let listed = listed.filter_map(|l| Some((Base::plain(l.name?), true)));
            for (base, implements) in bases.chain(listed) {
                let Some(to) = self.resolve_base(id.0, base) else {
                    continue;
                };
                if implements && to != iface {
                    continue; // Another interface of the class.
                }
                let import = file.imports.get(base.space.unwrap_or(base.name));
                if let Some(Some(Import::Named(source, _) | Import::Space(source))) = import {
                    let home = self.files.get(to.0).and_then(|f| f.path);
                    out.extend(before_index(file.path, source, home));
                }
                if seen.insert(to) {
                    queue.push_back(to);
                }
            }
        }
        out
    }

    /// The declaration of `id`: `None` when it is unknown.
    fn declaration(&self, id: Id) -> Option<&Decl<'s>> {
        let decl = self.files.get(id.0)?.by_name.get(id.1)?.as_ref()?;
        (!self.augmented.contains(id.1)).then_some(decl)
    }

    /// Whether `class`, declared in `file`, lists `iface`. `None` when an
    /// unknown type it lists may be `iface`.
    fn implements(&self, file: usize, class: &Decl, iface: Id) -> Option<bool> {
        let decls = self.files.get(file)?;
        let mut maybe = false;
        for listed in &class.implements {
            match listed.name.and_then(|name| self.resolve(file, name)) {
                Some(id) if id == iface => return Some(true),
                Some(_) => {}
                // An alias in a re-export hides the name of an interface
                // elsewhere, but one of this file is not imported.
                None => {
                    maybe |= (listed.foreign && iface.0 != file)
                        || listed.name.is_some_and(|name| {
                            name == iface.1 || decls.aliases.contains_key(name)
                        });
                }
            }
        }
        (!maybe).then_some(false)
    }

    /// The members of interface `id` and its bases, each with whether it is
    /// required. `None` when any of them is unknown.
    fn required(&self, id: Id<'s>) -> Option<BTreeMap<&'s str, bool>> {
        let mut out = BTreeMap::new();
        let mut seen = HashSet::from([id]);
        let mut queue = VecDeque::from([id]);
        while let Some(id) = queue.pop_front() {
            let decl = self.declaration(id).filter(|d| d.interface)?;
            for (member, required) in decl.members.as_ref()? {
                // The nearest interface comes first and wins.
                out.entry(*member).or_insert(*required);
            }
            for base in decl.bases.as_ref()? {
                let base = self.resolve_base(id.0, *base)?;
                if seen.insert(base) {
                    queue.push_back(base);
                }
            }
        }
        Some(out)
    }

    /// The class `id` and each of its bases, nearest first. `None` when any of
    /// them, or a member of one, is unknown.
    fn chain(&self, mut id: Id<'s>) -> Option<Vec<(Id<'s>, &Decl<'s>)>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        while seen.insert(id) {
            let decl = self.declaration(id).filter(|d| !d.interface)?;
            decl.members.as_ref()?;
            out.push((id, decl));
            let Some(base) = decl.bases.as_ref()?.first() else {
                return Some(out);
            };
            id = self.resolve_base(id.0, *base)?;
        }
        // The bases form a cycle.
        None
    }

    /// The instance members of class `id` and its bases. `None` when any of
    /// them is unknown.
    fn members(&self, id: Id<'s>) -> Option<HashSet<&'s str>> {
        let chain = self.chain(id)?;
        let members = chain
            .iter()
            .flat_map(|(_, decl)| decl.members.iter().flatten());
        Some(members.map(|(member, _)| *member).collect())
    }

    /// The instance members of class `id` and its bases, each with whether it
    /// is still abstract in `id`. `None` when any of them is unknown.
    fn abstracts(&self, id: Id<'s>) -> Option<BTreeMap<&'s str, bool>> {
        let nearest = nearest_members(&self.chain(id)?);
        Some(
            nearest
                .into_iter()
                .map(|(m, (_, open))| (m, open))
                .collect(),
        )
    }

    /// Add a candidate for each abstract class above `class` with the abstract
    /// members that `class` lacks from there or farther up. The farthest comes
    /// first, as it is the one that declares them. Classes above a base that is
    /// not abstract are left to that base, which lacks the member as well.
    fn open_ancestors(&self, class: Id<'s>, out: &mut Vec<Candidate<'s>>) {
        // Most classes have no base: skip them cheaply.
        if !self.declaration(class).is_some_and(Decl::has_base) {
            return;
        }
        let Some(chain) = self.chain(class) else {
            return;
        };
        let part = chain
            .iter()
            .skip(1)
            .take_while(|(_, d)| d.is_abstract)
            .count();
        let open: Vec<(&str, usize)> = nearest_members(&chain)
            .into_iter()
            .filter(|(m, (at, open))| *open && *at <= part && !OBJECT_MEMBERS.contains(m))
            .map(|(m, (at, _))| (m, at))
            .collect();
        for (at, (iface, _)) in chain.iter().enumerate().take(part + 1).skip(1).rev() {
            let from_here = open.iter().filter(|(_, declared)| *declared >= at);
            let lacks: Vec<&str> = from_here.map(|(m, _)| *m).collect();
            if !lacks.is_empty() {
                out.push(Candidate {
                    class,
                    iface: *iface,
                    extends: true,
                    lacks,
                });
            }
        }
    }

    /// Whether `class` is here, not abstract, and lacks `member`, which is
    /// abstract in one of its bases. `None` when that is unknown.
    fn leaves_open(&self, class: Id<'s>, member: &str) -> Option<bool> {
        if !self.files.get(class.0)?.by_name.contains_key(class.1) {
            return Some(false);
        }
        if self.declaration(class)?.is_abstract {
            return Some(false);
        }
        Some(requires(&self.abstracts(class)?, member))
    }

    /// Whether one of the `gone` classes extends something here and lacks the
    /// abstract `member` or is unknown (see [`World::broken_elsewhere`]).
    fn left_open(&self, gone: &[Id<'s>], member: &str) -> bool {
        gone.iter().any(|&class| {
            self.declaration(class).map_or(true, Decl::has_base)
                && self.leaves_open(class, member) != Some(false)
        })
    }

    /// Whether `class` implements `iface` here but lacks its required
    /// `member`. `None` when that is unknown.
    fn lacks(&self, class: Id<'s>, iface: Id<'s>, member: &str) -> Option<bool> {
        if !self.files.get(class.0)?.by_name.contains_key(class.1) {
            return Some(false);
        }
        if !self.implements(class.0, self.declaration(class)?, iface)? {
            return Some(false);
        }
        let required = requires(&self.required(iface)?, member);
        Some(required && !self.members(class)?.contains(member))
    }

    /// The classes here that implement or extend something and whose name is gone from
    /// their file in `merged`.
    fn gone_from(&self, merged: &World) -> Vec<Id<'s>> {
        let files = self.files.iter().zip(&merged.files).enumerate();
        files
            .flat_map(|(file, (decls, after))| {
                let classes = decls.classes.iter().map(move |name| (file, *name));
                classes.filter(|(_, name)| !after.by_name.contains_key(name))
            })
            .collect()
    }

    /// Whether one of the `gone` classes implements `iface` here and lacks a
    /// member or is unknown. The other side may have renamed or moved it, so
    /// the merge would not have caused the problem.
    fn broken_elsewhere(&self, iface: Id<'s>, gone: &[Id<'s>]) -> bool {
        gone.iter().any(|&class| {
            // Declared twice: it is not known what it implements.
            let decl = self.files.get(class.0).and_then(|f| f.by_name.get(class.1));
            let Some(Some(decl)) = decl else {
                return false;
            };
            match self.implements(class.0, decl, iface) {
                Some(false) => return false,
                Some(true) => {}
                None => return true,
            }
            let (Some(required), Some(members)) = (self.required(iface), self.members(class))
            else {
                return true;
            };
            required
                .iter()
                .any(|(m, required)| *required && !members.contains(m))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, FileVersions};
    use super::run;

    /// The findings of a merge in which theirs edits `a.ts` from `base` to
    /// `theirs` and ours adds `user`, a subclass of `K`, and how many parses
    /// they took.
    fn check(user: &str, base: &str, theirs: &str) -> (usize, usize) {
        let versions = [
            FileVersions {
                path: "a.ts",
                base,
                ours: base,
                theirs,
                merged: theirs,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: user,
                theirs: "",
                merged: user,
            },
        ];
        // Without kept trees, every tree the check asks for is a parse.
        let files: Vec<_> = versions
            .iter()
            .map(|f| analyze_file(f, false).expect("parses"))
            .collect();
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let mut out = Vec::new();
        run(&files, &[], None, &mut out);
        (out.len(), parses() - before)
    }

    #[test]
    fn it_parses_nothing_unless_an_abstract_member_was_added() {
        let users = [
            "import { K } from \"./a\";\n\nexport class S extends K {}\n",
            "import * as m from \"./a\";\n\nexport class S extends m.K {}\n",
        ];
        let base = "export abstract class K {\n  a() {\n    return 1;\n  }\n}\n";
        let member = "  abstract run(): void;\n";
        let added = base.replace("  a()", &format!("{member}  a()"));
        for (name, base, theirs) in [
            ("a method body", base, base.replace('1', "2")),
            ("abstract before", &added, added.replace('1', "2")),
            ("one removed", &added, base.to_string()),
            (
                "a comment",
                base,
                base.replace("return", "// abstract\n    return"),
            ),
            (
                "a doc comment",
                base,
                base.replace("  a()", "  /**\n   * abstract\n   */\n  a()"),
            ),
            (
                "another abstract class",
                base,
                format!("{base}\nabstract class L {{}}\n"),
            ),
        ] {
            for user in users {
                assert_eq!(check(user, base, &theirs), (0, 0), "{name}: {user}");
            }
        }
        for user in users {
            let (found, parses) = check(user, base, &added);
            assert_eq!(found, 1, "{user}");
            assert!(parses > 0, "the count above would miss a parse");
        }
    }

    #[test]
    fn it_parses_nothing_unless_an_interface_became_a_union() {
        let users = [
            "import { K } from \"./a\";\n\nexport interface L extends K {}\n",
            "import { K } from \"./a\";\n\nexport class L implements K {\n  a = 1;\n}\n",
        ];
        let base = "export interface K {\n  a: number;\n}\n";
        let union = "export type K = { a: number } | { b: number };\n";
        // An interface in the merge starts the older check for a class.
        for (name, theirs) in [
            ("a member", base.replace("number", "number | string")),
            ("another alias", format!("{base}type J = 1 | 2;\n")),
        ] {
            assert_eq!(check(users[0], base, &theirs), (0, 0), "{name}");
        }
        let plain = "export type K = { a: number };\n";
        for user in users {
            assert_eq!(check(user, base, plain), (0, 0), "no union: {user}");
        }
        let unrelated = "export const z = 0;\n";
        assert_eq!(check(unrelated, base, union), (0, 0), "no heritage");
        for user in users {
            let (found, parses) = check(user, base, union);
            assert_eq!(found, 1, "{user}");
            assert!(parses > 0, "the count above would miss a parse");
        }
    }
}
