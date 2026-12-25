//! Part of check 1, [`FindingKind::BrokenReference`]: one side removes a
//! standard trait from the `#[derive(..)]` of a Rust struct or enum, the other
//! adds code that needs it. Git merges this cleanly, but the result does not
//! compile (`E0599`, `E0277` or `E0308`).
//!
//! # What counts
//!
//! A struct or enum `P` *lost* a trait when base and the other side derive it,
//! and one side and the merged text don't. Only the traits of the standard
//! library that can be derived count ([`TRAITS`]). A use of it is
//!
//! - `P::default()`;
//! - `P::default` as a value: an argument, an element of an array or a tuple,
//!   behind a `&`, after `return`, or what a `let`, `const`, `static` or field
//!   of a literal is set to;
//! - `..Default::default()` in a `P { .. }` literal;
//! - `p.clone()` on a parameter written as `p: P`, `p: &P` or `p: &mut P`, when
//!   the result is written as a `P` too: `let r: P = p.clone();`, or the last
//!   expression or a `return` of a function that returns `P`. Without a written
//!   result it may still compile, as a copy of the reference;
//! - `self.p.clone()` with such a result, in an `impl H` beside the one
//!   `struct H`, whose field is written as `p: P`;
//! - `#[derive(..)]` of the same trait on a new struct with a field of type
//!   `P`.
//!
//! A file is reported when the other side added such a use to it and the
//! merged text has one. The side that removed the derive must have none at
//! all: otherwise it was broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a struct or enum defined twice in the merge's files, or whose merged
//!   attributes are not all from base (`SmartDefault`, a derive moved to
//!   `cfg_attr`);
//! - an enum under a `#[cfg]`, its own or that of a module around it;
//! - a trait that another attribute of the merged item names, such as a
//!   `cfg_attr` that derives it too;
//! - a trait that the merge implements by hand for `P`, or may: in a macro
//!   that names `P` (but for a [value macro](VALUE_MACROS) in a function), or
//!   through an alias of `P`. For `Default`, also any other `default` function
//!   that `P::default()` may call, and for `Clone` any other `clone`;
//! - a trait name that the merge defines, or imports from outside `std`
//!   (`use derive_more::Debug`);
//! - for `P::default` as a value, `self.p.clone()` and `return p.clone()`, a `P`
//!   with generic parameters;
//! - a path that does not surely lead to `P` (see [`super::paths_rust`]);
//! - `p.clone()` in a function that may bind `p` again.
//!
//! Known misses: `Self::default` (called or not), `P::default` as a value in
//! any other place (a function's last expression, a match arm), a new field in
//! an old struct, a derive on a new enum that holds a `P`, uses in a macro's
//! arguments, and a file that imports `P` twice. Of `.clone()`: a call on
//! anything but a parameter or a field of `self` (`self`, a typed local, a field
//! of something else), one without a written result type, one in an argument or
//! in the `return` of a closure or an async block, and generic types. Of
//! `self.p.clone()`: a tuple field, a generic `H` or `impl`, a `struct H` in
//! another module than the `impl`, and a `self: Rc<Self>`.
//!
//! An inherent `default` or `clone` (or a trait's) in a file outside the merge
//! can't be seen, so a call of that one is reported wrongly. A `#[cfg]` on the
//! `mod x;` line of an enum's file is not looked at either.
//!
//! # Cost
//!
//! A comparison of the texts of entities with a derive that a side changed.
//! Only when one lost a trait: a walk of every version of the files that
//! define types. Only when a struct surely lost it: a walk of every merged
//! file, and of the other versions of files with a use.

use super::paths_rust::{
    children, field_text, name, scope, segments, text, At, Home, Names, Resolver, RustFile, Target,
    Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::EntityKind;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tree_sitter::Node;

/// The traits of the standard library that a struct or enum can derive.
const TRAITS: [&str; 9] = [
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Eq",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
];
const CLONE: &str = "Clone";
const DEFAULT: &str = "Default";
/// The functions whose calls count as uses, and their traits.
const FUNCTIONS: [(&str, &str); 2] = [("default", DEFAULT), ("clone", CLONE)];
/// Macros of the standard library that can't implement a trait. Any other
/// macro may, even when it is called in a function.
const VALUE_MACROS: [&str; 20] = [
    "assert",
    "assert_eq",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "format",
    "matches",
    "panic",
    "print",
    "println",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    if !rust().any(may_drop) {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    // `None`: a file can't be parsed again, so it may hold anything.
    if let Some(found) = findings(&files, opaque) {
        out.extend(found);
    }
}

/// Whether a side may have removed one of [`TRAITS`] from a derive, by the
/// texts of the entities alone.
fn may_drop(f: &FileAnalysis) -> bool {
    [OURS, THEIRS].into_iter().any(|v| {
        if f.src[v] == f.src[BASE] || !f.src[BASE].contains("derive(") {
            return false;
        }
        let side: HashMap<(EntityKind, &str), &str> = f.entities[v]
            .iter()
            .filter_map(|e| Some((e.key(), f.src[v].get(e.span.clone())?)))
            .collect();
        f.entities[BASE].iter().any(|e| {
            let base = f.src[BASE].get(e.span.clone()).unwrap_or_default();
            side.get(&e.key()).is_some_and(|now| {
                base != *now
                    && base.contains("derive(")
                    && derive_counts(base)
                        .iter()
                        .zip(derive_counts(now))
                        .any(|(was, is)| is < *was)
            })
        })
    })
}

/// How often the text of an entity has each of [`TRAITS`] in a `derive(..)`.
fn derive_counts(text: &str) -> [usize; TRAITS.len()] {
    let mut counts = [0; TRAITS.len()];
    for list in text.split("derive(").skip(1) {
        let list = list.split(')').next().unwrap_or_default();
        for word in list.split(|c: char| !c.is_alphanumeric() && c != '_') {
            for (count, t) in counts.iter_mut().zip(TRAITS) {
                *count += usize::from(word == t);
            }
        }
    }
    counts
}

fn findings(files: &[RustFile], opaque: &[&str]) -> Option<Vec<Finding>> {
    let (mut dropped, old) = dropped(files)?;
    if !dropped.is_empty() {
        block(files, opaque, &mut dropped)?;
        dropped.retain(|_, d| !d.is_empty());
    }
    if dropped.is_empty() {
        return Some(Vec::new());
    }
    let merge = Merge {
        paths: Resolver::new(files, &dropped),
        old,
    };

    let mut found: Vec<(Lost, MergeSide, Finding)> = Vec::new();
    for (file, f) in files.iter().enumerate() {
        let merged = merge.uses(MERGED, file)?;
        if merged.is_empty() {
            continue;
        }
        let base = merge.uses(BASE, file)?;
        for (side, gone) in SIDES.into_iter().zip(0..) {
            let lost = |(p, t): &Lost| dropped.get(p).is_some_and(|d| d.gone[gone].contains(t));
            if !merged.keys().any(|(l, _)| lost(l)) {
                continue;
            }
            let other = merge.uses(side.other().version(), file)?;
            let count = |uses: &Uses, u| uses.get(u).copied().unwrap_or(0);
            let mut reported = BTreeSet::new();
            for u in merged.keys() {
                let (l @ (p, t), what) = u;
                if !lost(l) || count(&other, u) <= count(&base, u) || !reported.insert(*l) {
                    continue;
                }
                let finding = Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: p.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} removed `{t}` from the derives of `{p}`, but {} added {what}",
                        side.name(),
                        side.other().name(),
                    ),
                };
                found.push((*l, side, finding));
            }
        }
    }
    for side in SIDES {
        if found.iter().any(|(_, s, _)| *s == side) {
            // Broken before the merge.
            let before = merge.possible_uses(side.version())?;
            found.retain(|(l, s, _)| *s != side || !before.contains(l));
        }
    }
    Some(found.into_iter().map(|(_, _, finding)| finding).collect())
}

// ---------------------------------------------------------------- Attributes

/// The attributes directly above an item, without whitespace.
#[derive(Default)]
struct Attrs {
    /// The paths in its `#[derive(..)]`s.
    derives: BTreeSet<String>,
    others: BTreeSet<String>,
}

impl Attrs {
    /// `None` when a derive has a comment in it.
    fn of(item: Node, src: &str) -> Option<Self> {
        let mut out = Attrs::default();
        for attr in attributes(item, src) {
            let attr: String = attr.split_whitespace().collect();
            let list = attr
                .strip_prefix("#[derive(")
                .and_then(|a| a.strip_suffix(")]"));
            match list {
                Some(list) if list.contains('/') => return None,
                Some(list) => {
                    let paths = list.split(',').filter(|p| !p.is_empty());
                    out.derives.extend(paths.map(str::to_string));
                }
                None => {
                    out.others.insert(attr);
                }
            }
        }
        Some(out)
    }

    /// Those of [`TRAITS`] it derives.
    fn traits(&self) -> BTreeSet<&'static str> {
        TRAITS
            .into_iter()
            .filter(|t| {
                self.derives
                    .iter()
                    .any(|d| d == t || (from_std(d) && last(d) == *t))
            })
            .collect()
    }

    /// Whether it has nothing that `base` lacks.
    fn within(&self, base: &Self) -> bool {
        self.derives.is_subset(&base.derives) && self.others.is_subset(&base.others)
    }

    /// Whether no attribute but the derives may change the item.
    fn harmless(&self) -> bool {
        self.others.iter().all(|a| {
            let path = a.trim_start_matches("#[").split(['(', '=', ']']).next();
            matches!(
                path,
                Some("allow" | "doc" | "must_use" | "non_exhaustive" | "repr")
            )
        })
    }
}

/// The texts of the attributes directly above `item`.
fn attributes<'a>(item: Node, src: &'a str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut above = item.prev_sibling();
    while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
        if a.kind() == "attribute_item" {
            out.extend(text(a, src));
        }
        above = a.prev_sibling();
    }
    out
}

/// Whether a path starts in the standard library.
fn from_std(path: &str) -> bool {
    let path = path.trim_start_matches("::");
    path.starts_with("std::") || path.starts_with("core::")
}

/// The last name of a path, without generic arguments.
fn last(path: &str) -> &str {
    let path = path.split('<').next().unwrap_or_default().trim_end();
    let path = path.strip_suffix("::").unwrap_or(path);
    segments(path).pop().unwrap_or_default()
}

// ---------------------------------------------------------------- Definitions

/// A struct or enum that lost a derived trait on one side.
struct Dropped<'a> {
    homes: [Home<'a>; 4],
    /// The traits ours, and theirs, removed.
    gone: [BTreeSet<&'static str>; 2],
    /// Whether it has generic parameters in any version.
    generic: bool,
}

impl Dropped<'_> {
    fn is_empty(&self) -> bool {
        self.gone.iter().all(BTreeSet::is_empty)
    }

    fn keep(&mut self, t: &str) {
        for gone in &mut self.gone {
            gone.remove(t);
        }
    }

    fn keep_all(&mut self) {
        self.gone = Default::default();
    }
}

impl<'a> Versions<'a> for Dropped<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.homes[v]
    }
}

/// A struct or enum in one version.
struct Def<'a> {
    home: Home<'a>,
    attrs: Attrs,
    generic: bool,
}

type Items<'a> = BTreeMap<&'a str, Dropped<'a>>;

/// The structs and enums that every version defines once, in the same place, and
/// that lost a trait; and the name of every type in base.
fn dropped<'a>(files: &[RustFile<'_, 'a>]) -> Option<(Items<'a>, BTreeSet<&'a str>)> {
    // Every definition by name and version; `None` for one we can't use.
    let mut found: BTreeMap<&str, [Vec<Option<Def>>; 4]> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            let words = ["struct", "enum", "union", "type", "trait"];
            if !words.iter().any(|w| src.contains(w)) {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                let def = match node.kind() {
                    "struct_item" => definition(node, src, file),
                    "enum_item" if under_cfg(node, src) => None,
                    "enum_item" => definition(node, src, file),
                    "union_item" | "type_item" | "trait_item" => None,
                    _ => return,
                };
                if let Some(name) = name(node, "name", src) {
                    found.entry(name).or_default()[v].push(def);
                }
            });
        }
    }
    let old = found
        .iter()
        .filter(|(_, defs)| !defs[BASE].is_empty())
        .map(|(name, _)| *name)
        .collect();
    let mut out = BTreeMap::new();
    for (name, defs) in found {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = defs.map(only) else {
            continue;
        };
        let moved = |d: &Def| d.home.file != base.home.file || d.home.scope != base.home.scope;
        if [&ours, &theirs, &merged].into_iter().any(moved) || !merged.attrs.within(&base.attrs) {
            continue;
        }
        let [was, is] = [&base, &merged].map(|d| d.attrs.traits());
        let sides = [ours.attrs.traits(), theirs.attrs.traits()];
        // `#[cfg_attr(.., derive(Default))]` may still derive it.
        let maybe = |t: &str| merged.attrs.others.iter().any(|a| mentions(a, t));
        let gone = [(0, 1), (1, 0)].map(|(x, y): (usize, usize)| {
            was.iter()
                .filter(|t| sides[y].contains(*t) && !sides[x].contains(*t) && !is.contains(*t))
                .filter(|t| !maybe(t))
                .copied()
                .collect()
        });
        let generic = [&base, &ours, &theirs, &merged].iter().any(|d| d.generic);
        let d = Dropped {
            homes: [base, ours, theirs, merged].map(|d| d.home),
            gone,
            generic,
        };
        if !d.is_empty() {
            out.insert(name, d);
        }
    }
    Some((out, old))
}

/// The one usable definition of a version.
fn only<T>(mut found: Vec<Option<T>>) -> Option<T> {
    match found.len() {
        1 => found.pop()?,
        _ => None,
    }
}

/// Read a struct or enum; `None` when it is inside a function.
fn definition<'a>(node: Node, src: &'a str, file: usize) -> Option<Def<'a>> {
    let (scope, nested) = scope(node, src)?;
    if nested {
        return None;
    }
    Some(Def {
        home: Home { file, scope },
        attrs: Attrs::of(node, src)?,
        generic: node.child_by_field_name("type_parameters").is_some(),
    })
}

/// Whether a `#[cfg(..)]` on `item`, on a module around it or on the whole file
/// may take it out.
fn under_cfg(item: Node, src: &str) -> bool {
    std::iter::successors(Some(item), Node::parent).any(|n| {
        let (attrs, cfg) = match n.kind() {
            "enum_item" | "mod_item" => (attributes(n, src), "#[cfg("),
            // The file, or the body of a module.
            "source_file" | "declaration_list" => {
                let inner = children(n).into_iter();
                let inner = inner.filter(|a| a.kind() == "inner_attribute_item");
                (inner.filter_map(|a| text(a, src)).collect(), "#![cfg(")
            }
            _ => return false,
        };
        attrs.iter().any(|a| {
            let a: String = a.split_whitespace().collect();
            a.starts_with(cfg)
        })
    })
}

/// Take out each trait that the merge may still implement for its type, or
/// whose name may mean another trait.
fn block(files: &[RustFile], opaque: &[&str], dropped: &mut Items) -> Option<()> {
    let keep_named = |dropped: &mut Items, text: &str| {
        for (_, d) in dropped.iter_mut().filter(|(p, _)| mentions(text, p)) {
            d.keep_all();
        }
    };
    for text in opaque {
        keep_named(dropped, text);
    }
    for f in files {
        let src = f.src[MERGED];
        let named = |n: Node, field: &str| field_text(n, field, src).map(last);
        walk(&*f.trees[MERGED].get()?, |node| match node.kind() {
            "impl_item" => {
                let Some(d) = named(node, "type").and_then(|p| dropped.get_mut(p)) else {
                    return;
                };
                if let Some(t) = named(node, "trait") {
                    d.keep(t);
                }
                for (function, t) in FUNCTIONS {
                    if defines(node, src, function) {
                        d.keep(t);
                    }
                }
            }
            "trait_item" => {
                let own = name(node, "name", src).unwrap_or_default();
                dropped.values_mut().for_each(|d| d.keep(own));
                for (function, t) in FUNCTIONS {
                    if defines(node, src, function) {
                        dropped.values_mut().for_each(|d| d.keep(t));
                    }
                }
            }
            // `E::default` may be a variant.
            "enum_variant" => {
                let variant = name(node, "name", src);
                let Some((_, t)) = FUNCTIONS.iter().find(|(f, _)| variant == Some(*f)) else {
                    return;
                };
                let item = node.parent().and_then(|list| list.parent());
                let own = item.and_then(|e| name(e, "name", src));
                if let Some(d) = own.and_then(|e| dropped.get_mut(e)) {
                    d.keep(t);
                }
            }
            "type_item" | "use_as_clause" => {
                let field = if node.kind() == "type_item" {
                    "type"
                } else {
                    "path"
                };
                if let Some(d) = named(node, field).and_then(|p| dropped.get_mut(p)) {
                    d.keep_all();
                }
            }
            "macro_definition" => keep_named(dropped, text(node, src).unwrap_or_default()),
            "macro_invocation" => {
                let value = named(node, "macro").is_some_and(|m| VALUE_MACROS.contains(&m));
                if !(value && in_block(node)) {
                    keep_named(dropped, text(node, src).unwrap_or_default());
                }
            }
            "use_declaration" => {
                let path = field_text(node, "argument", src).unwrap_or_default();
                if !from_std(path) {
                    for t in TRAITS.into_iter().filter(|t| mentions(path, t)) {
                        dropped.values_mut().for_each(|d| d.keep(t));
                    }
                }
            }
            _ => {}
        });
    }
    Some(())
}

/// Whether the body of an impl or trait has a function or constant named
/// `function`, or may get one from a macro.
fn defines(item: Node, src: &str, function: &str) -> bool {
    let Some(body) = item.child_by_field_name("body") else {
        return false;
    };
    children(body).into_iter().any(|n| match n.kind() {
        "function_item" | "function_signature_item" | "const_item" => {
            name(n, "name", src) == Some(function)
        }
        "{" | "}" | "attribute_item" | "type_item" | "associated_type" => false,
        _ => true,
    })
}

fn in_block(node: Node) -> bool {
    std::iter::successors(node.parent(), Node::parent).any(|n| n.kind() == "block")
}

// ---------------------------------------------------------------- Uses

/// A struct or enum and a trait it lost.
type Lost<'a> = (&'a str, &'static str);

/// How often a file uses each lost trait, by the use's description.
type Uses<'a> = BTreeMap<(Lost<'a>, String), usize>;

struct Merge<'m, 't, 'a> {
    paths: Resolver<'m, 't, 'a, Dropped<'a>>,
    /// The types of base.
    old: BTreeSet<&'a str>,
}

impl<'a> Merge<'_, '_, 'a> {
    /// The uses in version `v` of a file that surely need a lost trait; `None`
    /// when it can't be parsed again.
    fn uses(&self, v: usize, file: usize) -> Option<Uses<'a>> {
        let mut out = Uses::new();
        let f = &self.paths.files[file];
        let src = f.src[v];
        if !self.names_an_item(src) {
            return Some(out);
        }
        let lost_by_any = |t| self.paths.items.values().any(|d| has(d, t));
        let (default_lost, clone_lost) = (lost_by_any(DEFAULT), lost_by_any(CLONE));
        let mut names = Names::new(Target::Enum);
        let mut nodes = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            match node.kind() {
                "call_expression" | "struct_expression" => nodes.push(node),
                "scoped_identifier" if default_lost && default_value(node, src).is_some() => {
                    nodes.push(node);
                }
                "struct_item" => {
                    nodes.push(node);
                    // The type itself: nothing would resolve to it.
                    if name(node, "name", src).is_some_and(|n| self.lost(n).is_some()) {
                        return;
                    }
                }
                _ => {}
            }
            names.add(node, src);
        });
        let resolve = |path: Node| {
            let path_text = text(path, src)?;
            self.lost(last(path_text))?;
            let (scope, nested) = scope(path, src)?;
            let at = At {
                v,
                file,
                names: &names,
                scope,
                nested,
            };
            self.paths.resolve(&segments(path_text), &at)
        };
        let mut add = |p: &'a str, t: &'static str, what: String| {
            if self.lost(p).is_some_and(|d| has(d, t)) {
                *out.entry(((p, t), what)).or_insert(0) += 1;
            }
        };
        let generic = |p: &str| self.lost(p).is_some_and(|d| d.generic);
        for node in nodes {
            match node.kind() {
                "call_expression" => {
                    if let Some(p) = default_call(node, src).and_then(resolve) {
                        add(p, DEFAULT, format!("`{p}::default()`"));
                    } else if clone_lost {
                        // Of a generic type, only the plainest calls count.
                        let plain = receiver(node, src).is_some() && !is_returned(node);
                        let p = clone_call(node, src, resolve);
                        if let Some(p) = p.filter(|p| plain || !generic(p)) {
                            let what = format!("a call of `.clone()` on a value of type `{p}`");
                            add(p, CLONE, what);
                        }
                    }
                }
                "scoped_identifier" => {
                    let p = default_value(node, src).and_then(resolve);
                    if let Some(p) = p.filter(|p| !generic(p)) {
                        add(p, DEFAULT, format!("`{p}::default` as a value"));
                    }
                }
                "struct_expression" => {
                    if let Some(p) = default_rest(node, src).and_then(resolve) {
                        let what = format!("`..Default::default()` in a `{p}` literal");
                        add(p, DEFAULT, what);
                    }
                }
                _ => {
                    let Some(own) = name(node, "name", src).filter(|n| !self.old.contains(n))
                    else {
                        continue;
                    };
                    let Some(attrs) = Attrs::of(node, src).filter(Attrs::harmless) else {
                        continue;
                    };
                    let traits = attrs.traits();
                    if traits.is_empty() {
                        continue;
                    }
                    let fields: BTreeSet<&str> =
                        plain_fields(node).into_iter().filter_map(resolve).collect();
                    for p in fields {
                        for t in &traits {
                            let what =
                                format!("`#[derive({t})]` on `{own}`, which has a `{p}` field");
                            add(p, t, what);
                        }
                    }
                }
            }
        }
        Some(out)
    }

    /// The lost traits that version `v` may use in any file, wherever its
    /// paths lead: more than [`uses`](Self::uses) finds.
    fn possible_uses(&self, v: usize) -> Option<BTreeSet<Lost<'a>>> {
        let mut out = BTreeSet::new();
        for f in self.paths.files {
            let src = f.src[v];
            if !self.names_an_item(src) {
                continue;
            }
            for p in self.paths.items.keys() {
                if mentions(src, &format!("{p}::default")) {
                    out.insert((*p, DEFAULT));
                }
                if mentions(src, &format!("{p}::clone")) {
                    out.insert((*p, CLONE));
                }
            }
            walk(&*f.trees[v].get()?, |node| match node.kind() {
                "call_expression" => {
                    let ty = clone_receiver(node, src)
                        .map(|(_, ty)| ty)
                        .or_else(|| self_field(node, src))
                        .and_then(|ty| text(ty, src));
                    if let Some((p, _)) = ty.and_then(|t| self.paths.items.get_key_value(last(t))) {
                        out.insert((*p, CLONE));
                    }
                }
                "struct_expression" => {
                    let path = default_rest(node, src).and_then(|n| text(n, src));
                    if let Some((p, _)) = path.and_then(|p| self.paths.items.get_key_value(last(p)))
                    {
                        out.insert((*p, DEFAULT));
                    }
                }
                "field_declaration" | "ordered_field_declaration_list" => {
                    let mut c = node.walk();
                    for ty in node.children_by_field_name("type", &mut c) {
                        let ty = text(ty, src).map(last).unwrap_or_default();
                        let Some((p, _)) = self.paths.items.get_key_value(ty) else {
                            continue;
                        };
                        let mut around = std::iter::successors(node.parent(), Node::parent);
                        let Some(item) =
                            around.find(|n| matches!(n.kind(), "struct_item" | "enum_item"))
                        else {
                            continue;
                        };
                        let attrs = attributes(item, src);
                        // An enum's default is a variant without fields.
                        let needs = |t: &&str| {
                            (*t != DEFAULT || item.kind() == "struct_item")
                                && attrs.iter().any(|a| mentions(a, t))
                        };
                        out.extend(TRAITS.into_iter().filter(needs).map(|t| (*p, t)));
                    }
                }
                _ => {}
            });
        }
        Some(out)
    }

    fn lost(&self, name: &str) -> Option<&Dropped<'a>> {
        self.paths.items.get(name)
    }

    fn names_an_item(&self, src: &str) -> bool {
        self.paths.items.keys().any(|p| src.contains(p))
    }
}

fn has(d: &Dropped, t: &str) -> bool {
    d.gone.iter().any(|gone| gone.contains(t))
}

/// `P` in `P::default()`.
fn default_call<'t>(call: Node<'t>, src: &str) -> Option<Node<'t>> {
    let function = call.child_by_field_name("function")?;
    let no_arguments = call.child_by_field_name("arguments")?.named_child_count() == 0;
    (no_arguments
        && function.kind() == "scoped_identifier"
        && name(function, "name", src) == Some("default"))
    .then(|| function.child_by_field_name("path"))?
}

/// `P` in a `P::default` that is surely a value: not called, no pattern and no
/// part of a longer path.
fn default_value<'t>(path: Node<'t>, src: &str) -> Option<Node<'t>> {
    if name(path, "name", src) != Some("default") {
        return None;
    }
    let parent = path.parent()?;
    let value = match parent.kind() {
        "arguments"
        | "array_expression"
        | "tuple_expression"
        | "reference_expression"
        | "return_expression" => true,
        "let_declaration" | "const_item" | "static_item" | "field_initializer" => {
            parent.child_by_field_name("value") == Some(path)
        }
        _ => false,
    };
    value.then(|| path.child_by_field_name("path"))?
}

/// The type of `p` in a `p.clone()` or `self.p.clone()` that must give a value
/// of that type.
fn clone_call<'t, 'a>(
    call: Node<'t>,
    src: &str,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> Option<&'a str> {
    let Some(receiver) = receiver(call, src) else {
        cloned_field(call, src)?;
        // First what is cheap: `self_field` looks for the struct.
        let p = resolve(clone_result(call, function_around(call)?)?)?;
        return (resolve(self_field(call, src)?)? == p).then_some(p);
    };
    let (func, ty) = clone_receiver(call, src)?;
    let result = clone_result(call, func)?;
    let p = resolve(ty)?;
    (resolve(result)? == p && !rebound(func.child_by_field_name("body")?, receiver, src))
        .then_some(p)
}

/// The value `v` in `v.clone()`.
fn cloned<'t>(call: Node<'t>, src: &str) -> Option<Node<'t>> {
    let function = call.child_by_field_name("function")?;
    let is_clone = function.kind() == "field_expression"
        && field_text(function, "field", src) == Some("clone")
        && call.child_by_field_name("arguments")?.named_child_count() == 0;
    is_clone.then(|| function.child_by_field_name("value"))?
}

/// The name `p` in `p.clone()`.
fn receiver<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    cloned(call, src).filter(|v| v.kind() == "identifier")?;
    name(call.child_by_field_name("function")?, "value", src)
}

/// The name `p` in `self.p.clone()`.
fn cloned_field<'a>(call: Node, src: &'a str) -> Option<&'a str> {
    let value = cloned(call, src).filter(|v| v.kind() == "field_expression")?;
    let named = value.child_by_field_name("value")?.kind() == "self"
        && value.child_by_field_name("field")?.kind() == "field_identifier";
    named.then(|| name(value, "field", src))?
}

/// The nearest function around `node`.
fn function_around(node: Node) -> Option<Node> {
    std::iter::successors(node.parent(), Node::parent).find(|n| n.kind() == "function_item")
}

/// For `self.p.clone()` in an `impl H`, the type `P` of the field `p: P` in the
/// one `struct H` beside the impl. `None` when either is generic, or when an
/// attribute may change the struct or the field.
fn self_field<'t>(call: Node<'t>, src: &str) -> Option<Node<'t>> {
    let field = cloned_field(call, src)?;
    let func = function_around(call)?;
    // Not `self: Rc<Self>`, which is a `parameter`.
    children(func.child_by_field_name("parameters")?)
        .iter()
        .find(|n| n.kind() == "self_parameter")?;
    let imp = func
        .parent()
        .filter(|n| n.kind() == "declaration_list")?
        .parent()
        .filter(|n| n.kind() == "impl_item")?;
    imp.child_by_field_name("type")
        .filter(|ty| ty.kind() == "type_identifier")?;
    let own = name(imp, "type", src)?;
    let around = imp
        .parent()
        .filter(|n| matches!(n.kind(), "source_file" | "declaration_list"))?;
    let mut same = children(around).into_iter().filter(|n| {
        matches!(
            n.kind(),
            "struct_item" | "enum_item" | "union_item" | "type_item" | "trait_item"
        ) && name(*n, "name", src) == Some(own)
    });
    let item = same.next().filter(|_| same.next().is_none())?;
    let generic = |n: Node| n.child_by_field_name("type_parameters").is_some();
    if item.kind() != "struct_item" || generic(item) || generic(imp) {
        return None;
    }
    Attrs::of(item, src).filter(Attrs::harmless)?;
    let body = item
        .child_by_field_name("body")
        .filter(|b| b.kind() == "field_declaration_list")?;
    let mut fields = children(body)
        .into_iter()
        .filter(|n| n.kind() == "field_declaration" && name(*n, "name", src) == Some(field));
    let field = fields.next().filter(|_| fields.next().is_none())?;
    if !attributes(field, src).is_empty() {
        return None;
    }
    field.child_by_field_name("type").filter(|ty| is_path(*ty))
}

/// For `p.clone()`, the function around it with a parameter `p`, and the type
/// `P` in `p: P`, `p: &P` or `p: &mut P`.
fn clone_receiver<'t>(call: Node<'t>, src: &str) -> Option<(Node<'t>, Node<'t>)> {
    let receiver = receiver(call, src)?;
    let func = function_around(call)?;
    let parameters = children(func.child_by_field_name("parameters")?);
    if parameters.iter().any(|n| n.kind() == "attribute_item") {
        return None;
    }
    let mut same = parameters.into_iter().filter(|n| {
        n.kind() == "parameter"
            && n.child_by_field_name("pattern")
                .is_some_and(|p| p.kind() == "identifier")
            && name(*n, "pattern", src) == Some(receiver)
    });
    let parameter = same.next().filter(|_| same.next().is_none())?;
    let mut ty = parameter.child_by_field_name("type")?;
    if ty.kind() == "reference_type" {
        ty = ty.child_by_field_name("type")?;
    }
    is_path(ty).then_some((func, ty))
}

/// The type written for the result of a call in `func`: that of the `let` it
/// initializes, or what `func` returns when the call is its last expression or
/// in its `return`.
fn clone_result<'t>(call: Node<'t>, func: Node<'t>) -> Option<Node<'t>> {
    let parent = call.parent()?;
    let ty = if parent.kind() == "let_declaration" {
        parent.child_by_field_name("type")
    } else if is_returned(call) {
        // The `return` of a closure or an async block is not the function's.
        let own = std::iter::successors(Some(parent), Node::parent)
            .take_while(|n| *n != func)
            .all(|n| !matches!(n.kind(), "closure_expression" | "async_block" | "gen_block"));
        own.then(|| func.child_by_field_name("return_type"))?
    } else if func.child_by_field_name("body") == Some(parent) {
        let last = children(parent).into_iter().rfind(Node::is_named);
        (last == Some(call)).then(|| func.child_by_field_name("return_type"))?
    } else {
        None
    };
    ty.filter(|ty| is_path(*ty))
}

/// Whether `node` is what a `return` gives back.
fn is_returned(node: Node) -> bool {
    node.parent()
        .is_some_and(|n| n.kind() == "return_expression")
}

/// Whether something in `body` may bind `name` again: it is anywhere but where
/// only a value can be.
fn rebound(body: Node, name: &str, src: &str) -> bool {
    let mut todo = vec![body];
    while let Some(n) = todo.pop() {
        let named = || text(n, src).is_some_and(|t| t.strip_prefix("r#").unwrap_or(t) == name);
        match n.kind() {
            "identifier" if named() && !is_value(n, src) => return true,
            "shorthand_field_identifier" if named() => return true,
            _ => todo.extend(children(n)),
        }
    }
    false
}

/// Whether an identifier is surely an expression, not a pattern.
fn is_value(identifier: Node, src: &str) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    match parent.kind() {
        "field_expression"
        | "arguments"
        | "reference_expression"
        | "unary_expression"
        | "binary_expression"
        | "match_expression" => true,
        "token_tree" => std::iter::successors(Some(parent), Node::parent)
            .find(|n| n.kind() == "macro_invocation")
            .and_then(|m| field_text(m, "macro", src))
            .is_some_and(|m| VALUE_MACROS.contains(&last(m))),
        _ => false,
    }
}

/// Whether a type is only a path, without generic arguments.
fn is_path(ty: Node) -> bool {
    matches!(ty.kind(), "type_identifier" | "scoped_type_identifier")
}

/// `P` in `P { .., ..Default::default() }`.
fn default_rest<'t>(literal: Node<'t>, src: &str) -> Option<Node<'t>> {
    let rest = children(literal.child_by_field_name("body")?)
        .into_iter()
        .find(|n| n.kind() == "base_field_initializer")?;
    let rest: String = text(rest, src)?.split_whitespace().collect();
    let path = rest.strip_prefix("..")?.trim_start_matches("::");
    matches!(
        path,
        "Default::default()"
            | "std::default::Default::default()"
            | "core::default::Default::default()"
    )
    .then(|| literal.child_by_field_name("name"))?
}

/// The types of a struct's fields that are only a path. A field with an
/// attribute is left out, and with it every field of a tuple struct.
fn plain_fields(item: Node) -> Vec<Node> {
    let Some(body) = item.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut c = body.walk();
    if body.kind() == "ordered_field_declaration_list" {
        if children(body).iter().all(|n| n.kind() != "attribute_item") {
            out.extend(body.children_by_field_name("type", &mut c));
        }
    } else {
        let mut plain = true;
        for n in children(body) {
            if n.kind() == "field_declaration" && plain {
                out.extend(n.child_by_field_name("type"));
            }
            plain = n.kind() != "attribute_item";
        }
    }
    out.retain(|n| is_path(*n));
    out
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    const P: &str = "#[derive(Clone, Default)]\npub struct P {\n    pub x: i32,\n}\n";
    const USE: &str = "use crate::a::P;\n\npub fn b() -> P {\n    P::default()\n}\n";

    /// Whether the gate passes, the most bytes parsed again, and the number of
    /// findings, when ours changes `src/a.rs` from `base` to `ours`.
    fn cost(base: &str, ours: &str) -> (bool, usize, usize) {
        cost_of(USE, base, ours)
    }

    /// [`cost`] when theirs adds `user` as `src/b.rs`.
    fn cost_of(user: &str, base: &str, ours: &str) -> (bool, usize, usize) {
        let version = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        let files = [
            version("src/a.rs", base, ours, base, ours),
            version("src/b.rs", "", "", user, user),
        ]
        .map(|f| analyze_file(&f, false).unwrap());
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], &mut out));
        (may_drop(&files[0]), peak, out.len())
    }

    #[test]
    fn nothing_is_parsed_unless_a_derive_lost_a_trait() {
        let two = format!("{P}\nfn f() {{}}\n");
        for (name, base, ours) in [
            ("unchanged", P, P.to_string()),
            (
                "reordered",
                P,
                P.replace("Clone, Default", "Default, Clone"),
            ),
            (
                "split",
                P,
                P.replace("Clone, Default", "Clone)]\n#[derive(Default"),
            ),
            ("added", P, P.replace("Clone,", "Clone, Debug,")),
            ("deleted struct", &two, "fn f() {}\n".to_string()),
            ("unrelated edit", &two, two.replace("{}", "{ g(); }")),
            (
                "new field",
                P,
                P.replace("i32,\n", "i32,\n    pub y: i32,\n"),
            ),
        ] {
            assert_eq!(cost(base, &ours), (false, 0, 0), "{name}");
        }
        let other = P.replace("Default", "Serialize");
        assert_eq!(
            cost(&other, &other.replace(", Serialize", "")),
            (false, 0, 0)
        );
    }

    #[test]
    fn a_lost_trait_is_looked_into() {
        let (gate, peak, found) = cost(P, &P.replace(", Default", ""));
        assert!(gate && peak > 0, "{gate} {peak}");
        assert_eq!(found, 1);
    }

    #[test]
    fn the_uses_as_a_value_field_or_return_cost_nothing_either() {
        for (user, kept) in [
            ("fn b(p: Option<P>) -> P {\n    p.unwrap_or_else(P::default)\n}\n", "Clone"),
            ("fn b(p: &P) -> P {\n    return p.clone();\n}\n", "Default"),
            (
                "struct H {\n    p: P,\n}\n\nimpl H {\n    fn b(&self) -> P {\n        self.p.clone()\n    }\n}\n",
                "Default",
            ),
        ] {
            let user = format!("use crate::a::P;\n\n{user}");
            for ours in [
                P.to_string(),
                P.replace("Clone, Default", "Default, Clone"),
                P.replace("Clone,", "Clone, Debug,"),
                P.replace("i32,\n", "i32,\n    pub y: i32,\n"),
            ] {
                assert_eq!(cost_of(&user, P, &ours), (false, 0, 0), "{user}{ours}");
            }
            let (gate, peak, found) = cost_of(&user, P, &P.replace("Clone, Default", kept));
            assert!(gate && peak > 0, "{user}");
            assert_eq!(found, 1, "{user}");
        }
    }

    const E: &str = "#[derive(Clone, Debug)]\npub enum E {\n    A,\n    B,\n}\n";

    #[test]
    fn nothing_is_parsed_unless_an_enum_lost_a_trait() {
        for (name, ours) in [
            ("unchanged", E.to_string()),
            ("reordered", E.replace("Clone, Debug", "Debug, Clone")),
            ("added", E.replace("Clone,", "Clone, Copy,")),
            ("new variant", E.replace("    B,\n", "    B,\n    C,\n")),
        ] {
            assert_eq!(cost(E, &ours), (false, 0, 0), "{name}");
        }
        assert!(cost(E, &E.replace("Clone, ", "")).0);
    }

    #[test]
    fn the_last_name_of_a_path() {
        for (path, want) in [
            ("P", "P"),
            ("a::r#P", "P"),
            ("a::P<b::T>", "P"),
            ("P::<T>", "P"),
            ("", ""),
        ] {
            assert_eq!(last(path), want, "{path}");
        }
    }
}
