//! Part of check 1, [`FindingKind::BrokenReference`]: one side adds a method to
//! a Rust trait `T` that makes it not dyn compatible, the other adds a use of
//! `dyn T`. Git merges this cleanly, but the result does not compile (`E0038`,
//! the trait is not dyn compatible).
//!
//! # What counts
//!
//! A trait is followed when every version of the merge defines it once, in the
//! same place. In base and on the side that adds `dyn T` each of its items must
//! surely be fine for `dyn T`. The other side added a method, which the merge
//! kept, that surely is not:
//!
//! - it has a type parameter or an `impl Trait` argument;
//! - it takes no `self`;
//! - its return type is exactly `Self`.
//!
//! A method with `where Self: Sized` is always fine, and so are lifetime
//! parameters and `Self::Item`.
//!
//! A file is reported when the other side added a `dyn T` to it, in any
//! signature, field or body (`&dyn T`, `Box<dyn T + Send>`), and the merged text
//! has one. The path must lead to the trait: `crate::a::T`, or `T` where it is
//! defined or imported by name. The side that added the method must have no
//! `dyn T` in the merge's files, of any trait of that name: otherwise it was
//! broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a trait, method or use under `#[cfg]` or an attribute not known to leave it
//!   alone (also `#[test]`), or in a file whose `mod x;` line in the merge has a
//!   `#[cfg]` or is in a macro call of a file that mentions `cfg`;
//! - any `#[path]` in the merge;
//! - a trait with a constant, a generic associated type or a macro call in it,
//!   with `where Self: ..`, or with a supertrait that may need `Sized` (`Clone`,
//!   `Default`, `PartialEq`, ..).
//!
//! Known misses:
//!
//! - a method that was there and changed, such as one that lost its
//!   `where Self: Sized`;
//! - a new method that is only a problem for a const parameter, `async`, an
//!   `impl Trait` it returns, or `Self` inside another type (`Vec<Self>`,
//!   `&Self`) or in a parameter, and any other new item, such as a constant;
//! - a use by another name (`use T as X`, or `type X = dyn T`, which itself
//!   compiles), through an imported module (`use crate::a; a::T`), a re-export
//!   or a glob import other than `super::*`;
//! - `dyn Send + T` and `dyn for<'a> T<'a>`;
//! - a use in a `type`, a bound, a `where`, a `fn(..)` or `Fn(..)` type, or a
//!   macro's arguments: the compiler does not check all of these;
//! - a trait in another crate.
//!
//! Not seen, so that a finding may be wrong: a `#[cfg]` on a `mod x;` line
//! outside the merge's files.
//!
//! # Cost
//!
//! One text scan of the changed files for `dyn` and, only when a side has a new
//! `dyn T`, of the other side's for a `trait T` in a file with a new `fn`. Only
//! then: one walk of each version of the files that may define the trait, and,
//! if it has such a method, of the files that mention `dyn` and `T`. The files
//! that mention `cfg` and `mod` are walked only when there is something to
//! report.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS,
    THEIRS,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// Attributes that change neither whether an item exists nor what it is.
const HARMLESS: &[&str] = &[
    "allow",
    "deny",
    "deprecated",
    "doc",
    "expect",
    "inline",
    "must_use",
    "warn",
];

/// Attributes that add to a type but leave its own fields alone.
const HARMLESS_ON_TYPES: &[&str] = &["derive", "non_exhaustive", "repr"];

/// Traits of `std` that need `Sized` or have `Self` as an argument.
const NOT_DYN: &[&str] = &[
    "Clone",
    "Copy",
    "Default",
    "Eq",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Sized",
];

/// Where the compiler may accept a `dyn` of any trait, or where a use is not
/// followed.
const UNCHECKED: &[&str] = &[
    "abstract_type",
    "dynamic_type",
    "function_type",
    "macro_invocation",
    "trait_bounds",
    "type_item",
    "where_clause",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    _repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let sources: Vec<[&str; 4]> = rust().map(|f| f.src).collect();
    let candidates = candidates(&sources);
    if candidates.is_empty() {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    if sources.iter().flatten().any(|s| moves_modules(s)) {
        return;
    }
    // `None`: a file can't be parsed again, so what it has is unknown.
    if let Some(found) = findings(&files, &candidates, opaque) {
        out.extend(found);
    }
}

fn findings(files: &[RustFile], candidates: &Candidates, opaque: &[&str]) -> Option<Vec<Finding>> {
    let traits = broken_traits(files, candidates, opaque)?;
    if traits.is_empty() {
        return Some(Vec::new());
    }
    let resolver = Resolver::new(files, &traits);
    let merged = uses(&resolver, MERGED)?;
    if merged.sure.is_empty() {
        return Some(Vec::new());
    }
    let ours = uses(&resolver, OURS)?;
    let theirs = uses(&resolver, THEIRS)?;
    let base = uses(&resolver, BASE)?;

    let mut out = Vec::new();
    let mut cfg_mods = None;
    for (&(name, file), found) in &merged.sure {
        let Some(t) = traits.get(name) else {
            continue;
        };
        let (side, other) = match t.side {
            MergeSide::Ours => (&ours, &theirs),
            MergeSide::Theirs => (&theirs, &ours),
        };
        if side.any.contains(name) || other.count(name, file) <= base.count(name, file) {
            continue;
        }
        if cfg_mods.is_none() {
            cfg_mods = Some(conditional_mods(files)?);
        }
        let is_conditional = |file: usize| {
            let path = files.get(file).and_then(|f| f.path).unwrap_or_default();
            let mut parts = path.split(['/', '\\', '.']);
            parts.any(|p| cfg_mods.as_ref().is_some_and(|mods| mods.contains(p)))
        };
        if is_conditional(file) || is_conditional(t.home(MERGED).file) {
            continue;
        }
        out.push(Finding {
            path: files.get(file).and_then(|f| f.path).map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(t.side),
            message: format!(
                "{} added `{name}::{}`, which {}, so `{name}` is not dyn compatible, but {} added \
                 a use of `dyn {name}` (line {})",
                t.side.name(),
                t.method,
                t.reason,
                t.side.other().name(),
                found.line,
            ),
        });
    }
    Some(out)
}

/// Whether a module may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path") || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Text

/// The names of the traits a side may have broken, with that side.
type Candidates<'a> = BTreeMap<&'a str, Vec<MergeSide>>;

/// The traits that one side may have added a method to and the other a `dyn`
/// of, by a look at the text alone.
fn candidates<'a>(sources: &[[&'a str; 4]]) -> Candidates<'a> {
    let mut out = Candidates::new();
    for (side, x, y) in [
        (MergeSide::Ours, OURS, THEIRS),
        (MergeSide::Theirs, THEIRS, OURS),
    ] {
        let mut used: HashSet<&str> = HashSet::new();
        for src in sources {
            if src[y] == src[BASE] || !src[y].contains("dyn") {
                continue;
            }
            let old = dyn_names(src[BASE]);
            let new = dyn_names(src[y]).into_iter();
            used.extend(
                new.filter(|(name, n)| *n > old.get(name).copied().unwrap_or(0))
                    .map(|(name, _)| name),
            );
        }
        if used.is_empty() {
            continue;
        }
        let mut found: BTreeSet<&str> = BTreeSet::new();
        for src in sources {
            let fns = |v: usize| after(src[v], "fn").count();
            if src[x] != src[BASE] && src[x].contains("trait") && fns(x) > fns(BASE) {
                found.extend(names_after(src[x], "trait").filter(|n| used.contains(n)));
            }
        }
        for name in found {
            out.entry(name).or_default().push(side);
        }
    }
    out
}

/// How often `dyn PATH` is written, by the last name of the path.
fn dyn_names(src: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for name in names_after(src, "dyn") {
        *out.entry(name).or_default() += 1;
    }
    out
}

/// The last name of each path that follows the whole word `word`.
fn names_after<'a>(src: &'a str, word: &'a str) -> impl Iterator<Item = &'a str> {
    after(src, word).filter_map(|rest| {
        let path = rest.split_whitespace().next()?;
        let path = path.split(|c| !is_word(c) && c != ':' && c != '#').next()?;
        let last = path.rsplit("::").next()?;
        let last = last.strip_prefix("r#").unwrap_or(last);
        let name = last.split(|c| !is_word(c)).next()?;
        (!name.is_empty()).then_some(name)
    })
}

/// What follows each whole word `word` of `src`.
fn after<'a>(src: &'a str, word: &'a str) -> impl Iterator<Item = &'a str> {
    src.match_indices(word).filter_map(move |(i, _)| {
        let (before, rest) = src.split_at(i);
        let rest = rest.strip_prefix(word)?;
        (!before.ends_with(is_word) && !rest.starts_with(is_word)).then_some(rest)
    })
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ---------------------------------------------------------------- Attributes

/// The last path segment of an attribute (`cfg`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    let path = n.named_child(0)?.named_child(0)?;
    segments(text(path, src)?).pop()
}

/// Whether `item` and what is around it have only [`HARMLESS`] attributes, or
/// ones in `more`, and no inner `#![cfg]`.
fn always_there(item: Node, src: &str, more: &[&str]) -> bool {
    std::iter::successors(Some(item), Node::parent).all(|n| own_attributes_ok(n, src, more))
}

/// [`always_there`] for the attributes of `n` alone: those above it and those
/// it starts with (a match arm holds its own).
fn own_attributes_ok(n: Node, src: &str, more: &[&str]) -> bool {
    let ok =
        |a: Node| attribute(a, src).is_some_and(|a| HARMLESS.contains(&a) || more.contains(&a));
    let mut above = n.prev_sibling();
    while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
        if !a.is_extra() && !ok(a) {
            return false;
        }
        above = a.prev_sibling();
    }
    let mut cursor = n.walk();
    // They come first: don't read every item of the file.
    let mut head = n.children(&mut cursor).take_while(|c| {
        c.is_extra()
            || matches!(
                c.kind(),
                "{" | "shebang" | "inner_attribute_item" | "attribute_item"
            )
    });
    // The first items of a file or a block may have attributes too: not its own.
    let holds_items = matches!(n.kind(), "source_file" | "declaration_list" | "block");
    head.all(|a| match a.kind() {
        "inner_attribute_item" => attribute(a, src) != Some("cfg"),
        "attribute_item" => holds_items || ok(a),
        _ => true,
    })
}

/// The modules whose `mod x;` in the merged text is, or may be, under a
/// `#[cfg]`. `None` when a file can't be parsed again.
fn conditional_mods<'a>(files: &[RustFile<'_, 'a>]) -> Option<HashSet<&'a str>> {
    let mut out = HashSet::new();
    for f in files {
        let src = f.src[MERGED];
        if !src.contains("cfg") || !mentions(src, "mod") {
            continue;
        }
        walk(&*f.trees[MERGED].get()?, |node| match node.kind() {
            "mod_item" if node.child_by_field_name("body").is_none() => {
                if !always_there(node, src, &["macro_use"]) {
                    out.extend(name(node, "name", src));
                }
            }
            // `cfg_if! { if #[cfg(unix)] { mod a; } }`
            "macro_invocation" => {
                out.extend(
                    text(node, src)
                        .into_iter()
                        .flat_map(|t| names_after(t, "mod")),
                );
            }
            _ => {}
        });
    }
    Some(out)
}

// ---------------------------------------------------------------- Traits

/// What an item of a trait means for `dyn T`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Fine,
    /// `T` is not dyn compatible, as the method ...
    Breaks(&'static str),
    Unclear,
}

/// One version of a trait.
struct Def<'a> {
    home: Home<'a>,
    /// Whether nothing but its items can make it not dyn compatible.
    clear: bool,
    /// Its items in order; without a name when it is no method.
    items: Vec<(Option<&'a str>, Class)>,
}

impl Def<'_> {
    fn is_fine(&self) -> bool {
        self.clear && self.items.iter().all(|(_, class)| *class == Class::Fine)
    }

    fn has(&self, method: &str) -> bool {
        self.items.iter().any(|(name, _)| *name == Some(method))
    }

    fn breaks(&self, method: &str) -> bool {
        let is_it = |(name, class): &(Option<&str>, Class)| {
            *name == Some(method) && matches!(class, Class::Breaks(_))
        };
        self.items.iter().any(is_it)
    }
}

/// A trait that one side made not dyn compatible.
struct Broken<'a> {
    /// By version.
    homes: [Home<'a>; 4],
    side: MergeSide,
    /// The first new method that does, and why.
    method: &'a str,
    reason: &'static str,
}

impl<'a> Versions<'a> for Broken<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.homes[v]
    }
}

/// Those of the `candidates` that a side surely broke; `None` when a file
/// can't be parsed again.
fn broken_traits<'a>(
    files: &[RustFile<'_, 'a>],
    candidates: &Candidates<'a>,
    opaque: &[&str],
) -> Option<BTreeMap<&'a str, Broken<'a>>> {
    // By version; `None` for a definition we can't use.
    let mut found: BTreeMap<&'a str, [Vec<Option<Def<'a>>>; 4]> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !src.contains("trait") || !candidates.keys().any(|n| mentions(src, n)) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() != "trait_item" {
                    return;
                }
                let name = name(node, "name", src).and_then(|n| candidates.get_key_value(n));
                if let Some((&name, _)) = name {
                    found.entry(name).or_default()[v].push(definition(node, src, file));
                }
            });
        }
    }
    let mut out = BTreeMap::new();
    for (name, versions) in found {
        if may_define(opaque, "trait", name) {
            continue;
        }
        let mut versions = versions.into_iter().map(|defs| {
            let mut defs = defs.into_iter();
            defs.next().flatten().filter(|_| defs.next().is_none())
        });
        let mut next = || versions.next().flatten();
        let (Some(base), Some(ours), Some(theirs), Some(merged)) = (next(), next(), next(), next())
        else {
            continue;
        };
        let moved = |d: &Def| d.home.file != base.home.file || d.home.scope != base.home.scope;
        if [&ours, &theirs, &merged].into_iter().any(moved) || !base.is_fine() {
            continue;
        }
        let sides = candidates.get(name).into_iter().flatten();
        let broken = sides.copied().find_map(|side| {
            let (x, y) = match side {
                MergeSide::Ours => (&ours, &theirs),
                MergeSide::Theirs => (&theirs, &ours),
            };
            if !y.is_fine() {
                return None;
            }
            x.items.iter().find_map(|item| match *item {
                (Some(m), Class::Breaks(reason))
                    if !base.has(m) && !y.has(m) && merged.breaks(m) =>
                {
                    Some((side, m, reason))
                }
                _ => None,
            })
        });
        if let Some((side, method, reason)) = broken {
            let homes = [base.home, ours.home, theirs.home, merged.home];
            out.insert(
                name,
                Broken {
                    homes,
                    side,
                    method,
                    reason,
                },
            );
        }
    }
    Some(out)
}

/// The trait `node`; `None` when it is in a function or may not be there.
fn definition<'a>(node: Node, src: &'a str, file: usize) -> Option<Def<'a>> {
    let (scope, false) = scope(node, src)? else {
        return None;
    };
    if !always_there(node, src, &[]) {
        return None;
    }
    let body = children(node.child_by_field_name("body")?);
    let items = body.into_iter().filter_map(|item| match item.kind() {
        "{" | "}" | ";" | "empty_statement" | "attribute_item" => None,
        "function_item" | "function_signature_item" => {
            Some((name(item, "name", src), method(item, src)))
        }
        "associated_type" if plain_type(item, src) => Some((None, Class::Fine)),
        _ => Some((None, Class::Unclear)),
    });
    Some(Def {
        home: Home { file, scope },
        clear: clear_header(node, src),
        items: items.collect(),
    })
}

/// Whether the parameters, supertraits and bounds of a trait leave it dyn
/// compatible, as far as they tell.
fn clear_header(node: Node, src: &str) -> bool {
    children(node).into_iter().all(|part| match part.kind() {
        "type_parameters" | "where_clause" => !has_self(part, src, false),
        "trait_bounds" => {
            !has_self(part, src, false)
                && children(part).into_iter().filter(Node::is_named).all(|b| {
                    let path = match b.kind() {
                        "generic_type" => field_text(b, "type", src),
                        _ => text(b, src),
                    };
                    let last = path.and_then(|p| segments(p).pop());
                    last.is_some_and(|l| !NOT_DYN.contains(&l))
                })
        }
        _ => true,
    })
}

/// Whether an associated type is one without parameters, always there, and with
/// no bound on `Self`.
fn plain_type(item: Node, src: &str) -> bool {
    item.child_by_field_name("type_parameters").is_none()
        && own_attributes_ok(item, src, &[])
        && !has_self(item, src, false)
}

fn method(item: Node, src: &str) -> Class {
    let params = item.child_by_field_name("parameters");
    let generics = item.child_by_field_name("type_parameters");
    let Some(params) = params.filter(|_| own_attributes_ok(item, src, &[])) else {
        return Class::Unclear;
    };
    let list = children(params);
    let type_params = generics.map(children).unwrap_or_default();
    let odd = |n: &Node| {
        n.kind() == "attribute_item" && !attribute(*n, src).is_some_and(|a| HARMLESS.contains(&a))
    };
    if list.iter().chain(&type_params).any(odd) {
        return Class::Unclear;
    }

    let mut on_self = false;
    let clauses = children(item)
        .into_iter()
        .filter(|n| n.kind() == "where_clause");
    for predicate in clauses.flat_map(children).filter(Node::is_named) {
        if is_sized(predicate, src) {
            return Class::Fine;
        }
        on_self |= has_self(predicate, src, false);
    }
    if on_self {
        return Class::Unclear;
    }

    let result = item.child_by_field_name("return_type");
    let receiver = list.iter().find(|p| {
        p.kind() == "self_parameter"
            || p.child_by_field_name("pattern")
                .is_some_and(|p| p.kind() == "self")
    });
    if type_params.iter().any(|p| p.kind() == "type_parameter") || has_kind(params, "abstract_type")
    {
        return Class::Breaks("is generic");
    }
    let Some(receiver) = receiver else {
        return Class::Breaks("takes no `self`");
    };
    if result.and_then(|r| text(r, src)) == Some("Self") {
        return Class::Breaks("returns `Self`");
    }

    let is_async = children(item)
        .into_iter()
        .filter(|n| n.kind() == "function_modifiers")
        .any(|n| children(n).iter().any(|m| m.kind() == "async"));
    let typed = receiver
        .child_by_field_name("type")
        .is_some_and(|ty| !is_receiver(ty, src));
    let others = list.iter().filter(|p| *p != receiver);
    let unclear = is_async
        || typed
        || type_params.iter().any(|p| p.kind() == "const_parameter")
        || generics.is_some_and(|g| has_self(g, src, true))
        || result.is_some_and(|r| has_kind(r, "abstract_type") || has_self(r, src, true))
        || others.into_iter().any(|p| has_self(*p, src, true));
    match unclear {
        true => Class::Unclear,
        false => Class::Fine,
    }
}

/// Whether `predicate` is `Self: Sized`.
fn is_sized(predicate: Node, src: &str) -> bool {
    let bounds = predicate.child_by_field_name("bounds").map(children);
    let bounds = bounds.unwrap_or_default();
    let mut named = bounds.iter().filter(|b| b.is_named());
    field_text(predicate, "left", src) == Some("Self")
        && named.next().and_then(|b| text(*b, src)) == Some("Sized")
        && named.next().is_none()
}

/// Whether `self: ty` is surely fine for `dyn T`.
fn is_receiver(ty: Node, src: &str) -> bool {
    let written: String = text(ty, src)
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if matches!(written.as_str(), "&Self" | "&mutSelf") {
        return true;
    }
    let Some((path, arg)) = written.split_once('<') else {
        return false;
    };
    matches!(
        (segments(path).pop(), arg),
        (Some("Box" | "Rc" | "Arc"), "Self>") | (Some("Pin"), "&mutSelf>")
    )
}

/// Whether `n` mentions `Self`; with `but_paths`, other than as `Self::X`.
fn has_self(n: Node, src: &str, but_paths: bool) -> bool {
    text(n, src).map_or(true, |t| {
        after(t, "Self").any(|rest| !but_paths || !rest.trim_start().starts_with("::"))
    })
}

/// Whether `n` is or holds a node of `kind`.
fn has_kind(n: Node, kind: &str) -> bool {
    let mut todo = vec![n];
    while let Some(n) = todo.pop() {
        if n.kind() == kind {
            return true;
        }
        todo.extend(children(n));
    }
    false
}

// ---------------------------------------------------------------- Uses

/// The sure uses of a trait in one file.
struct Found {
    count: usize,
    /// The first one's line, from 1.
    line: usize,
}

/// The uses of the traits in one version of the merge.
#[derive(Default)]
struct Uses<'a> {
    /// By trait and file.
    sure: BTreeMap<(&'a str, usize), Found>,
    /// The names of the traits that some `dyn` may be of, whatever it leads to.
    any: HashSet<&'a str>,
}

impl<'a> Uses<'a> {
    fn count(&self, name: &'a str, file: usize) -> usize {
        self.sure.get(&(name, file)).map_or(0, |f| f.count)
    }
}

/// The uses of the resolver's traits in version `v`. `None` when a file can't
/// be parsed again.
fn uses<'a>(resolver: &Resolver<'_, '_, 'a, Broken<'a>>, v: usize) -> Option<Uses<'a>> {
    let mut out = Uses::default();
    let traits = resolver.items;
    for (file, f) in resolver.files.iter().enumerate() {
        let src = f.src[v];
        if !src.contains("dyn") || !traits.keys().any(|n| mentions(src, n)) {
            continue;
        }
        let tree = f.trees[v].get()?;
        let mut names = Names::new(Target::Trait);
        let mut sure: Vec<(Vec<&'a str>, Node)> = Vec::new();
        walk(&tree, |node| {
            names.add(node, src);
            let whole = match node.kind() {
                "dynamic_type" => {
                    if let Some(path) = trait_path(node, src) {
                        if traits.contains_key(path.last().copied().unwrap_or_default())
                            && is_checked(node, src)
                        {
                            sure.push((path, node));
                        }
                    }
                    // `dyn Send + T` is a `dyn Send` in a longer type.
                    std::iter::successors(Some(node), Node::parent)
                        .take_while(|n| *n == node || n.kind() == "bounded_type")
                        .last()
                }
                // Their arguments are plain tokens.
                "macro_invocation" | "macro_definition" => Some(node),
                _ => None,
            };
            if let Some(whole) = whole.and_then(|n| text(n, src)) {
                if mentions(whole, "dyn") {
                    out.any
                        .extend(traits.keys().filter(|name| mentions(whole, name)));
                }
            }
        });
        for (path, node) in sure {
            let Some((scope, nested)) = scope(node, src) else {
                continue;
            };
            let at = At {
                v,
                file,
                names: &names,
                scope,
                nested,
            };
            if let Some(name) = resolver.resolve(&path, &at) {
                let line = node.start_position().row + 1;
                let found = out.sure.entry((name, file));
                found.or_insert(Found { count: 0, line }).count += 1;
            }
        }
    }
    Some(out)
}

/// The path of `T` in `dyn T` or `dyn T<..>`.
fn trait_path<'a>(node: Node, src: &'a str) -> Option<Vec<&'a str>> {
    let mut of = node.child_by_field_name("trait")?;
    if of.kind() == "generic_type" {
        of = of.child_by_field_name("type")?;
    }
    matches!(of.kind(), "type_identifier" | "scoped_type_identifier")
        .then(|| text(of, src).map(segments))?
}

/// Whether the compiler surely looks at the `dyn` type `node`.
fn is_checked(node: Node, src: &str) -> bool {
    let mut around = std::iter::successors(node.parent(), Node::parent);
    !around.any(|n| UNCHECKED.contains(&n.kind())) && always_there(node, src, HARMLESS_ON_TYPES)
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    const A: &str = "pub trait T {\n    fn n(&self) -> u32;\n}\n";
    const MAKE: &str = "pub trait T {\n    fn n(&self) -> u32;\n    fn make() {}\n}\n";
    const USE: &str = "pub fn g(t: &dyn crate::a::T) {}\n";

    /// The most bytes parsed again and the number of findings, when ours changes
    /// `src/a.rs` from [`A`] to `ours` and theirs adds `user` as `src/b.rs`.
    fn cost(ours: &str, user: &str) -> (usize, usize) {
        let version = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let files = [
            version("src/a.rs", A, ours, A, ours),
            version("src/b.rs", "", "", user, user),
        ]
        .map(|f| analyze_file(&f, false).unwrap());
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (peak, out.len())
    }

    #[test]
    fn nothing_is_parsed_unless_a_side_adds_a_fn_and_the_other_a_dyn() {
        for (name, ours, user) in [
            ("unchanged", A.to_string(), USE),
            ("unrelated edit", format!("{A}\npub struct S;\n"), USE),
            ("new fn, no new dyn", MAKE.to_string(), "pub fn z() {}\n"),
            (
                "new fn, dyn of another trait",
                MAKE.to_string(),
                "pub fn g(t: &dyn Send) {}\n",
            ),
        ] {
            assert_eq!(cost(&ours, user), (0, 0), "{name}");
        }
        let (peak, found) = cost(MAKE, USE);
        assert!(peak > 0);
        assert_eq!(found, 1);
    }

    #[test]
    fn the_dyn_names_of_a_text() {
        for (text, want) in [
            ("&dyn T", vec![("T", 1)]),
            ("Box<dyn crate::a::T>, &dyn T", vec![("T", 2)]),
            ("Box<dyn r#T + Send>", vec![("T", 1)]),
            ("dyn\n    a::T<u8>", vec![("T", 1)]),
            ("dyn ::a::T", vec![("T", 1)]),
            ("dyn Fn(&dyn T)", vec![("Fn", 1), ("T", 1)]),
            ("é dyn É, édyn T", vec![("É", 1)]),
            ("dyne T, my_dyn T, dyn_ T", vec![]),
            ("dyn", vec![]),
            ("dyn (T)", vec![]),
        ] {
            let mut found: Vec<_> = dyn_names(text).into_iter().collect();
            found.sort_unstable();
            assert_eq!(found, want, "{text}");
        }
    }

    #[test]
    fn a_trait_name_ends_before_its_bounds() {
        for text in ["trait T {", "trait T: U {", "trait T:U {", "trait r#T<X> {"] {
            assert_eq!(
                names_after(text, "trait").collect::<Vec<_>>(),
                ["T"],
                "{text}"
            );
        }
    }
}
