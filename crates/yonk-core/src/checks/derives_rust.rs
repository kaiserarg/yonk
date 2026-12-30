//! Part of check 1, [`FindingKind::BrokenReference`]: one side removes a
//! standard trait from the `#[derive(..)]` of a Rust struct or enum, the other
//! adds code that needs it. Git merges this cleanly, but the result does not
//! compile (`E0599`, `E0277` or `E0308`). Also the reverse: one side adds a
//! trait to the derives, the other implements it by hand (`E0119`); see
//! [below](#a-derive-and-an-impl).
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
//! - `{:?}` (or `{:#?}`, `{0:?}`, `{p:?}`..) of `p` or `&p` in one of the
//!   [formatting macros](FORMAT_MACROS) of the standard library;
//! - `p == q` and `p != q`, when both are a `P` or both a reference to one;
//! - `p` as an argument of two calls (or twice of one), when `Copy` was lost:
//!   the first moves it. Both are surely reached, one after the other, in the
//!   same block. For these three, `p` is a parameter as above, or a local
//!   written as `let p: P`, `let p: &P` or `let p: &mut P`. A `p` that is a
//!   reference is no use of `Copy`;
//! - `v.sort()`, which needs `Ord`, on a parameter or a local `v` written as
//!   `Vec<P>`, `[P; 3]` or a `&mut` to one or to a `[P]`;
//! - `s.insert(..)`, which needs `Hash`, on a parameter or a local `s` written
//!   as `HashSet<P>` or `&mut HashSet<P>`; and `s.insert(P(..))` or
//!   `s.insert(P { .. })` on a `let s = HashSet::new()` or `with_capacity(..)`.
//!   The `HashSet` is that of `std`, by its full path or imported by name;
//! - `let q = p;` (bead yonk-1lp83.415), when `Copy` was lost, and a read of
//!   `p` in a later statement of the same block: a field or method of it, `&p`,
//!   an operand, an argument, what a `let` or `return` takes, or the block's
//!   last expression;
//! - `m.get(..)`, `m.insert(..)` and `m.contains_key(..)`, which need `Hash`,
//!   on a parameter or a local `m` written as `HashMap<P, V>`, or a reference
//!   to one (a `&mut` for `insert`). The `HashMap` is that of `std`, as above;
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
//!   (`use derive_more::Debug`), or under another name (`use std::fmt::Debug as
//!   D`): an `impl D for P` may be of it;
//! - `PartialEq`, when `P` still derives `Eq` or `PartialOrd`: they need it, so
//!   it is written by hand somewhere;
//! - `Debug`, when the merge may have a formatting macro of its own: a
//!   `macro_rules! println`, a `use defmt::println`, a `#[macro_use]`. In one
//!   file, also after a `use x::*` from outside `std`;
//! - for `P::default` as a value, `self.p.clone()`, `return p.clone()`, `{:?}`,
//!   `==`, a second use by value, `sort` and `insert`, a `P` with generic
//!   parameters;
//! - a path that does not surely lead to `P` (see [`super::paths_rust`]);
//! - a use of `p` in a function that may bind `p` again or assign to it: it has
//!   `p` anywhere but where only a value can be, which a function's last
//!   expression, a `return p` and a `let q = p` are not seen to be;
//! - `{:?}`, `==`, a second use by value, `sort` and `insert` below an attribute
//!   (`#[cfg]`) in the function;
//! - `sort`, `insert`, `get` and `contains_key`, when a trait in the merge has a
//!   method of that name, or may get one from a macro: it can be called instead;
//! - `let q = p;` when `p` is bound or assigned anywhere else in the function
//!   (also after the move, which makes a read fine), or when `q` is `_`, `ref q`
//!   or may be a constant;
//! - `Vec`, `HashMap` and `HashSet` in a file that may bind the name to another type: it
//!   defines or imports one from outside `std`, has an `as` in the `use` that
//!   names it, or a `use x::*` from outside `std`;
//! - `insert`, when the merge has a function or constant named `P`, which `P(1)`
//!   may call;
//! - a format string with `$`, `*`, `\x` or `\u`, and arguments with a `<` or
//!   `|`, whose commas may not separate arguments;
//! - two uses by value in different blocks (so in different branches), or with
//!   a `return`, `break`, `continue`, `loop`, `exit` or `panic!` on the way from
//!   one to the other, or in a file with a function that returns `!`.
//!
//! Known misses: `Self::default` (called or not), `P::default` as a value in
//! any other place (a function's last expression, a match arm), a new field in
//! an old struct, a derive on a new enum that holds a `P`, uses in a macro's
//! arguments (but for `{:?}`), and a file that imports `P` twice. Of
//! `.clone()`: a call on anything but a parameter or a field of `self` (`self`,
//! a typed local, a field of something else), one without a written result
//! type, one in an argument or in the `return` of a closure or an async block,
//! and generic types. Of `self.p.clone()`: a tuple field, a generic `H` or
//! `impl`, a `struct H` in another module than the `impl`, and a `self:
//! Rc<Self>`. Of `{:?}`, `==` and a second use by value: a value whose type is
//! inferred, a field, `self`, and any longer expression (`*p == *q`). Of
//! `{:?}`: `assert_eq!`, `dbg!`, `panic!("{:?}", p)` and the macros of other
//! crates (`log`). Of `Copy`: a move that is no argument of a call and no
//! `let q = p;`, one in a loop, a call's argument followed by a borrow, one
//! inside an operator, a literal or a `&`, and after `let q = p;` a read in a
//! macro or a `match`, or one with a `return` or `panic!` on the way. Of `Ord`
//! and `Hash`: `sort_unstable`, `binary_search`, `BTreeSet`, `BTreeMap`, the
//! other methods of a map, a map with a hasher or whose type is not written
//! (`HashMap::new()`), a lost `Eq`, a `v` or `s` that is a field, elements that are
//! inferred (`vec![P(1)]`, `s.insert(p)` into a set without a written type),
//! wrapped (`Vec<&P>`) or an enum's variant (`P::A`), `HashSet::<P>::new()`,
//! `HashMap` or `HashSet` through a `*` or as `collections::HashSet`, and a `v` or `s` that is
//! also the function's last expression or in a `for x in v`.
//!
//! A `sort` or `insert` of a trait from outside the merge can't be seen either,
//! so a call of that one is reported wrongly. An inherent `default` or `clone`
//! (or a trait's) in a file outside the merge can't be seen, so a call of that
//! one is reported wrongly. So is a second use by value after a call of a
//! function from another file that never returns, and a trait written by hand
//! under a name that such a file gives it. A `#[cfg]` on the `mod x;` line of
//! an enum's file is not looked at either.
//!
//! # A derive and an impl
//!
//! A struct or enum `P` *gained* a trait when one side and the merged text
//! derive it, and base and the other side don't. An `impl Default for P` that
//! the other side added is reported when it is the only one in the merged text
//! and on that side, and the side with the derive has none. `P` may be written
//! as a path, the trait as `Debug`, `std::fmt::Debug` or (after a `use
//! std::fmt`) `fmt::Debug`, and `PartialEq<P>` and `PartialEq<Self>` are
//! `PartialEq`. Left out:
//!
//! - an impl for `&P`, for `P<u32>`, or of a trait with another argument
//!   (`PartialEq<Other>`);
//! - a `P` that is generic, defined twice or in another place in some version,
//!   or that has a new attribute besides the derive;
//! - a `P` or an impl that a `cfg` may take out: its own, that of a module
//!   around it or of the file, or that of a `mod x;` line in the merge's files;
//! - an impl with an attribute that may change it, with generic parameters or a
//!   `where`, or in a function;
//! - a trait name that the merge defines, imports from outside `std` or gives
//!   to another trait (`use std::fmt::Display as Debug`), or that a `use x::*`
//!   from outside `std` in either file, or a `#[macro_use] extern crate`, may
//!   bring in;
//! - a path that does not surely lead to `P`, and a type and trait that a file
//!   we can't parse names together.
//!
//! Known misses: all of the above that do clash, impls from a macro, a trait
//! under another name (`use std::fmt::Debug as D`), an argument written
//! otherwise than the type (`PartialEq<crate::a::P> for P`), an impl that takes
//! the place of another of the same trait in its file, and a type that is new
//! on both sides. A `#[cfg]` on a `mod x;` line in a file outside the merge
//! can't be seen, so an impl that it takes out is reported wrongly.
//!
//! # Cost
//!
//! A comparison of the texts of entities with a derive that a side changed.
//! Only when one lost a trait: a walk of every version of the files that
//! define types. Only when a struct surely lost it: a walk of every merged
//! file, and of the other versions of files with a use.
//!
//! When one gained a trait, a count of the `impl .. for` of that trait in the
//! texts the other side changed. Only when it has more of them: the same walk
//! for types. Only when a type surely gained it: a walk of the files that name
//! the type and have an `impl`, and, if one was added, of every merged file.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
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
const COPY: &str = "Copy";
const DEBUG: &str = "Debug";
const DEFAULT: &str = "Default";
const HASH: &str = "Hash";
const ORD: &str = "Ord";
const PARTIAL_EQ: &str = "PartialEq";
/// The functions whose calls count as uses, and their traits.
const FUNCTIONS: [(&str, &str); 2] = [("default", DEFAULT), ("clone", CLONE)];
/// The methods of a collection that need a trait of its elements. Not in
/// [`FUNCTIONS`]: another method of that name says nothing about a derive.
const METHODS: [(&str, &str); 2] = [("sort", ORD), ("insert", HASH)];
/// The methods of a `HashMap` that need `Hash` of its keys, and how many
/// arguments each takes.
const MAP_METHODS: [(&str, usize); 3] = [("get", 1), ("insert", 2), ("contains_key", 1)];
/// Macros of the standard library that can't implement a trait. Any other
/// macro may, even when it is called in a function.
const VALUE_MACROS: [&str; 21] = [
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
    "format_args",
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
/// The formatting macros of the standard library, and which argument is the
/// format string.
const FORMAT_MACROS: [(&str, usize); 8] = [
    ("eprint", 0),
    ("eprintln", 0),
    ("format", 0),
    ("format_args", 0),
    ("print", 0),
    ("println", 0),
    ("write", 1),
    ("writeln", 1),
];
/// Macros and functions that never return.
const DIVERGING_MACROS: [&str; 5] = ["bail", "panic", "todo", "unimplemented", "unreachable"];
const DIVERGING_FUNCTIONS: [&str; 2] = ["abort", "exit"];
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let (drops, clashes) = (rust().any(may_drop), may_clash(rust));
    if !drops && !clashes {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    // `None`: a file can't be parsed again, so it may hold anything.
    if drops {
        out.extend(findings(&files, opaque).unwrap_or_default());
    }
    if clashes {
        out.extend(conflicting_impls(&files, opaque).unwrap_or_default());
    }
}

/// Whether a side may have removed one of [`TRAITS`] from a derive, by the
/// texts of the entities alone.
fn may_drop(f: &FileAnalysis) -> bool {
    [OURS, THEIRS].into_iter().any(|v| {
        if f.src[v] == f.src[BASE] || !f.src[BASE].contains("derive(") {
            return false;
        }
        changed_entities(f, v).into_iter().any(|(base, now)| {
            base.contains("derive(")
                && derive_counts(base)
                    .iter()
                    .zip(derive_counts(now))
                    .any(|(was, is)| is < *was)
        })
    })
}

/// The texts, in base and in version `v`, of the entities that differ.
fn changed_entities<'f>(f: &'f FileAnalysis, v: usize) -> Vec<(&'f str, &'f str)> {
    let side: HashMap<(EntityKind, &str), &str> = f.entities[v]
        .iter()
        .filter_map(|e| Some((e.key(), f.src[v].get(e.span.clone())?)))
        .collect();
    let changed = f.entities[BASE].iter().filter_map(|e| {
        let base = f.src[BASE].get(e.span.clone()).unwrap_or_default();
        let now = *side.get(&e.key())?;
        (base != now).then_some((base, now))
    });
    changed.collect()
}

/// Whether one side may have added one of [`TRAITS`] to a derive, and the other
/// an impl of it, by the texts alone.
fn may_clash<'f, 'a: 'f, I>(files: impl Fn() -> I) -> bool
where
    I: Iterator<Item = &'f FileAnalysis<'a>>,
{
    SIDES.into_iter().any(|side| {
        let mut gained = [false; TRAITS.len()];
        for f in files() {
            let v = side.version();
            if f.src[v] == f.src[BASE] || !f.src[v].contains("derive(") {
                continue;
            }
            for (base, now) in changed_entities(f, v) {
                let counts = derive_counts(base).into_iter().zip(derive_counts(now));
                for (gained, (was, is)) in gained.iter_mut().zip(counts) {
                    *gained |= is > was;
                }
            }
        }
        let v = side.other().version();
        gained.contains(&true)
            && files()
                .filter(|f| f.src[v] != f.src[BASE] && f.src[v].contains("impl"))
                .any(|f| {
                    let counts = impl_counts(f.src[BASE])
                        .into_iter()
                        .zip(impl_counts(f.src[v]));
                    gained
                        .iter()
                        .zip(counts)
                        .any(|(g, (was, is))| *g && is > was)
                })
    })
}

/// How often a text has each of [`TRAITS`] between an `impl` and its `for`.
fn impl_counts(text: &str) -> [usize; TRAITS.len()] {
    let mut counts = [0; TRAITS.len()];
    for head in text.split("impl").skip(1) {
        let head = head.split(['{', ';']).next().unwrap_or_default();
        let words = || head.split(|c: char| !c.is_alphanumeric() && c != '_');
        if !words().any(|w| w == "for") {
            continue;
        }
        for word in words().take_while(|w| *w != "for") {
            for (count, t) in counts.iter_mut().zip(TRAITS) {
                *count += usize::from(word == t);
            }
        }
    }
    counts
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
    let mut hidden = BTreeSet::new();
    if !dropped.is_empty() {
        hidden = block(files, opaque, &mut dropped)?;
        dropped.retain(|_, d| !d.is_empty());
    }
    if dropped.is_empty() {
        return Some(Vec::new());
    }
    let merge = Merge {
        paths: Resolver::new(files, &dropped),
        old,
        hidden,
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

/// Whether the macros in a path of a `use` are those of the standard library.
fn has_std_macros(path: &str) -> bool {
    from_std(path) || path.trim_start_matches("::").starts_with("alloc::")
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

/// Every definition by name and version; `None` for one we can't use.
type Definitions<'a> = BTreeMap<&'a str, [Vec<Option<Def<'a>>>; 4]>;

/// The definitions of types in every version.
fn definitions<'a>(files: &[RustFile<'_, 'a>]) -> Option<Definitions<'a>> {
    let mut found = Definitions::new();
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
    Some(found)
}

/// The structs and enums that every version defines once, in the same place, and
/// that lost a trait; and the name of every type in base.
fn dropped<'a>(files: &[RustFile<'_, 'a>]) -> Option<(Items<'a>, BTreeSet<&'a str>)> {
    let found = definitions(files)?;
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
        // `Eq` and `PartialOrd` need it, so it is written by hand somewhere.
        let by_hand = |t: &str| t == PARTIAL_EQ && (is.contains("Eq") || is.contains("PartialOrd"));
        let gone = [(0, 1), (1, 0)].map(|(x, y): (usize, usize)| {
            was.iter()
                .filter(|t| sides[y].contains(*t) && !sides[x].contains(*t) && !is.contains(*t))
                .filter(|t| !maybe(t) && !by_hand(t))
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
/// whose name may mean another trait. Returns those of [`METHODS`] that may be
/// a trait's of the merge.
fn block(
    files: &[RustFile],
    opaque: &[&str],
    dropped: &mut Items,
) -> Option<BTreeSet<&'static str>> {
    let mut hidden = BTreeSet::new();
    let of_map = MAP_METHODS.map(|(method, _)| (method, HASH));
    let wanted: BTreeSet<&'static str> = METHODS
        .into_iter()
        .chain(of_map)
        .filter(|(_, t)| dropped.values().any(|d| has(d, t)))
        .map(|(method, _)| method)
        .collect();
    let keep_named = |dropped: &mut Items, text: &str| {
        for (_, d) in dropped.iter_mut().filter(|(p, _)| mentions(text, p)) {
            d.keep_all();
        }
    };
    let keep_in_all = |dropped: &mut Items, t: &str| dropped.values_mut().for_each(|d| d.keep(t));
    for text in opaque {
        keep_named(dropped, text);
        let methods = wanted.iter().copied();
        hidden.extend(methods.filter(|m| text.contains(&format!("fn {m}"))));
        let defines = |(m, _): &(&str, usize)| text.contains(&format!("macro_rules! {m}"));
        if FORMAT_MACROS.iter().any(defines) {
            keep_in_all(dropped, DEBUG);
        }
    }
    for f in files {
        let src = f.src[MERGED];
        let named = |n: Node, field: &str| field_text(n, field, src).map(last);
        walk(&*f.trees[MERGED].get()?, |node| match node.kind() {
            "impl_item" => {
                if node.child_by_field_name("trait").is_some() {
                    let methods = wanted.iter().copied();
                    hidden.extend(methods.filter(|m| defines(node, src, m)));
                }
                // `impl Debug for &P`.
                let ty = node.child_by_field_name("type");
                if let Some(ty) = ty.filter(|ty| ty.kind() == "reference_type") {
                    let ty = text(ty, src).unwrap_or_default();
                    let t = named(node, "trait").unwrap_or_default();
                    for (_, d) in dropped.iter_mut().filter(|(p, _)| mentions(ty, p)) {
                        d.keep(t);
                    }
                    return;
                }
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
                let methods = wanted.iter().copied();
                hidden.extend(methods.filter(|m| defines(node, src, m)));
                let own = name(node, "name", src).unwrap_or_default();
                dropped.values_mut().for_each(|d| d.keep(own));
                for (function, t) in FUNCTIONS {
                    if defines(node, src, function) {
                        dropped.values_mut().for_each(|d| d.keep(t));
                    }
                }
            }
            // `P(1)` may call it.
            "function_item" | "function_signature_item" | "const_item" | "static_item" => {
                if let Some(d) = name(node, "name", src).and_then(|n| dropped.get_mut(n)) {
                    d.keep(HASH);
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
                let of = named(node, field).unwrap_or_default();
                if let Some(d) = dropped.get_mut(of) {
                    d.keep_all();
                }
                // `use std::fmt::Debug as D`: any `impl D for P` may be of it.
                // Nothing can name a trait imported as `_`.
                if TRAITS.contains(&of) && field_text(node, "alias", src) != Some("_") {
                    keep_in_all(dropped, of);
                }
            }
            "macro_definition" => {
                keep_named(dropped, text(node, src).unwrap_or_default());
                let own = name(node, "name", src).unwrap_or_default();
                if format_argument(own).is_some() {
                    keep_in_all(dropped, DEBUG);
                }
            }
            // They may bring in a `println!` from a file we can't see.
            "extern_crate_declaration" | "mod_item" => {
                let std = matches!(name(node, "name", src), Some("std" | "core" | "alloc"));
                let inline = node.child_by_field_name("body").is_some();
                let macros = |a: &&str| mentions(a, "macro_use");
                if !std && !inline && attributes(node, src).iter().any(macros) {
                    keep_in_all(dropped, DEBUG);
                }
            }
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
                        keep_in_all(dropped, t);
                    }
                }
                if !has_std_macros(path) && FORMAT_MACROS.iter().any(|(m, _)| mentions(path, m)) {
                    keep_in_all(dropped, DEBUG);
                }
            }
            _ => {}
        });
    }
    Some(hidden)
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

// ---------------------------------------------------------------- Impls

/// A struct or enum that gained a derived trait on one side.
struct Gained<'a> {
    /// Where every version defines it.
    home: Home<'a>,
    /// The traits ours, and theirs, added.
    by: [BTreeSet<&'static str>; 2],
}

impl<'a> Versions<'a> for Gained<'a> {
    fn home(&self, _: usize) -> &Home<'a> {
        &self.home
    }
}

/// An `impl t for p` that one side added to a file.
struct Added<'a> {
    p: &'a str,
    t: &'static str,
    file: usize,
    /// The side that added `t` to the derives, not the impl.
    side: MergeSide,
}

/// Each impl that one side added of a trait that the other added to the derives.
/// `None` when a file can't be parsed again.
fn conflicting_impls(files: &[RustFile], opaque: &[&str]) -> Option<Vec<Finding>> {
    let gained = gained(files)?;
    let mut added = added_impls(files, &gained)?;
    if added.is_empty() {
        return Some(Vec::new());
    }
    drop_unclear(files, opaque, &gained, &mut added)?;
    let paths = Resolver::new(files, &gained);
    let mut out = Vec::new();
    for a in &added {
        if !surely_implements(&paths, a)? {
            continue;
        }
        let Added { p, t, side, .. } = a;
        out.push(Finding {
            path: files.get(a.file)?.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: p.to_string(),
            side: Some(*side),
            message: format!(
                "{} added `{t}` to the derives of `{p}`, but {} added `impl {t} for {p}`",
                side.name(),
                side.other().name(),
            ),
        });
    }
    Some(out)
}

/// The structs and enums that every version defines once, in the same place, and
/// that gained a trait.
fn gained<'a>(files: &[RustFile<'_, 'a>]) -> Option<BTreeMap<&'a str, Gained<'a>>> {
    let mut out = BTreeMap::new();
    for (name, defs) in definitions(files)? {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = defs.map(only) else {
            continue;
        };
        let all = [&base, &ours, &theirs, &merged];
        let same = |d: &&Def| d.home.file == base.home.file && d.home.scope == base.home.scope;
        if !all.iter().all(same)
            || all.iter().any(|d| d.generic)
            || !merged.attrs.others.is_subset(&base.attrs.others)
        {
            continue;
        }
        // `#[cfg_attr(.., derive(Default))]`, or a `cfg` on the type itself.
        let maybe = |t: &str| {
            let mut others = all.iter().flat_map(|d| &d.attrs.others);
            others.any(|a| ["cfg", "cfg_attr", t].iter().any(|w| mentions(a, w)))
        };
        let [was, is] = [&base, &merged].map(|d| d.attrs.traits());
        let sides = [&ours, &theirs].map(|d| d.attrs.traits());
        let by = [(0, 1), (1, 0)].map(|(x, y): (usize, usize)| {
            is.iter()
                .filter(|t| sides[x].contains(*t) && !sides[y].contains(*t) && !was.contains(*t))
                .filter(|t| !maybe(t))
                .copied()
                .collect::<BTreeSet<_>>()
        });
        if by.iter().any(|traits| !traits.is_empty()) {
            let home = merged.home;
            out.insert(name, Gained { home, by });
        }
    }
    Some(out)
}

/// The files with an impl of one of [`TRAITS`] for one of `gained`, by the
/// names alone; a file is there once for each impl.
type Impls<'a> = BTreeMap<(&'a str, &'static str), Vec<usize>>;

fn impls<'a>(
    files: &[RustFile<'_, 'a>],
    gained: &BTreeMap<&'a str, Gained<'a>>,
    v: usize,
) -> Option<Impls<'a>> {
    let mut out = Impls::new();
    for (file, f) in files.iter().enumerate() {
        let src = f.src[v];
        if !src.contains("impl") || !gained.keys().any(|p| src.contains(p)) {
            continue;
        }
        walk(&*f.trees[v].get()?, |node| {
            let Some((p, t)) = own_impl(node, src) else {
                return;
            };
            if let Some((p, _)) = gained.get_key_value(p) {
                out.entry((*p, t)).or_default().push(file);
            }
        });
    }
    Some(out)
}

/// The one impl in the merged text of each gained trait, if the other side
/// added it and the side with the derive has none.
fn added_impls<'a>(
    files: &[RustFile<'_, 'a>],
    gained: &BTreeMap<&'a str, Gained<'a>>,
) -> Option<Vec<Added<'a>>> {
    let mut out = Vec::new();
    if gained.is_empty() {
        return Some(out);
    }
    for ((p, t), at) in impls(files, gained, MERGED)? {
        let by = gained.get(p).map(|g| &g.by).into_iter().flatten();
        let side = SIDES.into_iter().zip(by).find(|(_, by)| by.contains(t));
        if let (Some((side, _)), [file]) = (side, &at[..]) {
            let file = *file;
            out.push(Added { p, t, file, side });
        }
    }
    if out.is_empty() {
        return Some(out);
    }
    let base = impls(files, gained, BASE)?;
    let sides = [impls(files, gained, OURS)?, impls(files, gained, THEIRS)?];
    out.retain(|a| {
        let key = (a.p, a.t);
        let [ours, theirs] = &sides;
        let (own, other) = match a.side {
            MergeSide::Ours => (ours, theirs),
            MergeSide::Theirs => (theirs, ours),
        };
        !own.contains_key(&key)
            && other.get(&key).is_some_and(|at| at[..] == [a.file])
            && !base.get(&key).is_some_and(|at| at.contains(&a.file))
    });
    Some(out)
}

/// `P` and the trait of an `impl Trait for P`, by their last names. `None` for
/// one that a derive on `P` can't clash with, or may not.
fn own_impl<'a>(node: Node, src: &'a str) -> Option<(&'a str, &'static str)> {
    if node.kind() != "impl_item" {
        return None;
    }
    let path = node.child_by_field_name("trait")?;
    let named = last(text(path, src)?);
    let t = TRAITS.into_iter().find(|t| *t == named)?;
    let ty = node.child_by_field_name("type").filter(|ty| is_path(*ty))?;
    // `impl !Clone for P {}`.
    if children(node).iter().any(|n| n.kind() == "!") {
        return None;
    }
    let ty = text(ty, src)?;
    if let Some(arguments) = path.child_by_field_name("type_arguments") {
        let mut arguments = children(arguments);
        arguments.retain(Node::is_named);
        let [one] = arguments[..] else {
            return None;
        };
        text(one, src).filter(|a| *a == "Self" || *a == ty)?;
    }
    Some((last(ty), t))
}

/// Take out each impl whose trait's name may mean another trait, and each that
/// may not be compiled together with its type.
fn drop_unclear<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
    gained: &BTreeMap<&'a str, Gained<'a>>,
    added: &mut Vec<Added<'a>>,
) -> Option<()> {
    let mut traits = BTreeSet::new();
    let mut types = BTreeSet::new();
    // The files with a glob, and the names of modules under a `cfg`.
    let mut globs = BTreeSet::new();
    let mut modules = BTreeSet::new();
    let mut any_derive = false;
    for (file, f) in files.iter().enumerate() {
        let src = f.src[MERGED];
        walk(&*f.trees[MERGED].get()?, |node| match node.kind() {
            "trait_item" => traits.extend(name(node, "name", src)),
            "use_as_clause" => traits.extend(name(node, "alias", src)),
            "use_declaration" => {
                let path = field_text(node, "argument", src).unwrap_or_default();
                if !from_std(path) {
                    traits.extend(TRAITS.into_iter().filter(|t| mentions(path, t)));
                }
                if foreign_glob(node, src) {
                    globs.insert(file);
                }
            }
            "extern_crate_declaration" => {
                let attrs = attributes(node, src);
                any_derive |= attrs.iter().any(|a| mentions(a, "macro_use"));
            }
            "mod_item" if node.child_by_field_name("body").is_none() => {
                let attrs = attributes(node, src);
                if under_cfg(node, src) || attrs.iter().any(|a| mentions(a, "cfg_attr")) {
                    modules.extend(name(node, "name", src));
                }
            }
            "struct_item" | "enum_item" => {
                let own = name(node, "name", src).filter(|n| gained.contains_key(n));
                types.extend(own.filter(|_| under_cfg(node, src)));
            }
            _ => {}
        });
    }
    let gated = |file: usize| {
        let path = files.get(file).and_then(|f| f.path).unwrap_or_default();
        path.split(['/', '\\'])
            .any(|c| modules.contains(c.strip_suffix(".rs").unwrap_or(c)))
    };
    added.retain(|Added { p, t, file, .. }| {
        let Some(home) = gained.get(p).map(|g| g.home.file) else {
            return false;
        };
        !any_derive
            && !traits.contains(t)
            && !types.contains(p)
            && ![*file, home].iter().any(|f| globs.contains(f) || gated(*f))
            && !opaque.iter().any(|o| mentions(o, p) && mentions(o, t))
            && !may_define(opaque, "trait", t)
    });
    Some(())
}

/// Whether the merged impl is surely of the standard library's trait, for the
/// type that gained it, and always compiled. `None` when its file can't be
/// parsed again.
fn surely_implements<'a>(
    paths: &Resolver<'_, '_, 'a, Gained<'a>>,
    added: &Added<'a>,
) -> Option<bool> {
    let f = paths.files.get(added.file)?;
    let src = f.src[MERGED];
    let tree = f.trees[MERGED].get()?;
    let mut names = Names::new(Target::Enum);
    let (mut imports, mut modules) = (Vec::new(), BTreeSet::new());
    let mut item = None;
    walk(&tree, |node| {
        match node.kind() {
            "impl_item" if own_impl(node, src) == Some((added.p, added.t)) => item = Some(node),
            "use_declaration" => imports.extend(field_text(node, "argument", src)),
            "mod_item" => modules.extend(name(node, "name", src)),
            // The type itself: nothing would resolve to it.
            "struct_item"
                if name(node, "name", src).is_some_and(|n| paths.items.contains_key(n)) =>
            {
                return;
            }
            _ => {}
        }
        names.add(node, src);
    });
    // Whether `m` in `m::Debug` is the module of the standard library.
    let of_std = |m: &str| {
        let mut named = imports.iter().filter(|path| mentions(path, m)).peekable();
        matches!(m, "clone" | "cmp" | "default" | "fmt" | "hash" | "marker")
            && !modules.contains(m)
            && named.peek().is_some()
            && named.all(|path| from_std(path) && !mentions(path, "as"))
    };
    let sure = || {
        let item: Node = item?;
        let conditional = children(item)
            .iter()
            .any(|n| matches!(n.kind(), "type_parameters" | "where_clause"));
        Attrs::of(item, src).filter(Attrs::harmless)?;
        if conditional || under_cfg(item, src) {
            return None;
        }
        let path = field_text(item, "trait", src)?;
        let path = path.split('<').next()?;
        let known = match segments(path)[..] {
            [_] => true,
            [m, _] => of_std(m),
            _ => from_std(path),
        };
        let ty = field_text(item, "type", src)?;
        let (scope, nested) = scope(item, src)?;
        let at = At {
            v: MERGED,
            file: added.file,
            names: &names,
            scope,
            nested,
        };
        (known && !nested && paths.resolve(&segments(ty), &at)? == added.p).then_some(())
    };
    Some(sure().is_some())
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
    /// Those of [`METHODS`] that a call may not find in `std`.
    hidden: BTreeSet<&'static str>,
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
        let (mut debug_lost, eq_lost) = (lost_by_any(DEBUG), lost_by_any(PARTIAL_EQ));
        let mut copy_lost = lost_by_any(COPY);
        let elements_lost = lost_by_any(HASH) || lost_by_any(ORD);
        let mut std_names = StdNames::default();
        let mut names = Names::new(Target::Enum);
        let mut nodes = Vec::new();
        let mut arguments = Vec::new();
        let mut lets = Vec::new();
        let tree = f.trees[v].get()?;
        walk(&tree, |node| {
            if elements_lost {
                std_names.add(node, src);
            }
            match node.kind() {
                "call_expression" | "struct_expression" => nodes.push(node),
                "scoped_identifier" if default_lost && default_value(node, src).is_some() => {
                    nodes.push(node);
                }
                "macro_invocation" if debug_lost => nodes.push(node),
                "binary_expression" if eq_lost => nodes.push(node),
                "arguments" if copy_lost => arguments.push(node),
                "let_declaration" if copy_lost => lets.push(node),
                // Any call may be of that function.
                "never_type" => copy_lost = false,
                // It may bring in another `println!`.
                "use_declaration" if debug_lost => debug_lost = !foreign_glob(node, src),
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
        if copy_lost {
            for p in moved_twice(&arguments, src, true, resolve) {
                if !generic(p) {
                    let what = format!("a second use by value of a value of type `{p}`");
                    add(p, COPY, what);
                }
            }
            for p in moved_then_read(&lets, src, true, resolve) {
                if !generic(p) {
                    let what = format!("a read of a value of type `{p}` after `let` moved it");
                    add(p, COPY, what);
                }
            }
        }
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
                    if !elements_lost {
                        continue;
                    }
                    let keyed = keyed(node, src, Some(&std_names), resolve);
                    if let Some((p, method)) = keyed.filter(|(p, _)| !generic(p)) {
                        if !self.hidden.contains(method) {
                            let what = format!(
                                "a call of `{method}` on a `HashMap` with keys of type `{p}`"
                            );
                            add(p, HASH, what);
                        }
                    }
                    let found = collected(node, src, Some(&std_names), resolve);
                    let Some((p, method, t)) = found.filter(|(p, ..)| !generic(p)) else {
                        continue;
                    };
                    if !self.hidden.contains(method) {
                        let what = if t == ORD {
                            format!("a `sort()` of values of type `{p}`")
                        } else {
                            format!("an `insert` of a value of type `{p}` into a `HashSet`")
                        };
                        add(p, t, what);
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
                // A glob may come after the first macro.
                "macro_invocation" if !debug_lost => {}
                "macro_invocation" => {
                    for p in debugged(node, src, true, resolve) {
                        if !generic(p) {
                            add(p, DEBUG, format!("a `{{:?}}` of a value of type `{p}`"));
                        }
                    }
                }
                "binary_expression" => {
                    if let Some((p, op)) = compared(node, src, true, resolve) {
                        if !generic(p) {
                            let what = format!("a `{op}` of two values of type `{p}`");
                            add(p, PARTIAL_EQ, what);
                        }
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
        let lost_by_any = |t| self.paths.items.values().any(|d| has(d, t));
        let [debug_lost, eq_lost, copy_lost] = [DEBUG, PARTIAL_EQ, COPY].map(lost_by_any);
        let elements_lost = lost_by_any(HASH) || lost_by_any(ORD);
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
            let named = |ty: Node| {
                let (p, _) = self.paths.items.get_key_value(last(text(ty, src)?))?;
                Some(*p)
            };
            let mut arguments = Vec::new();
            let mut lets = Vec::new();
            let tree = f.trees[v].get()?;
            walk(&tree, |node| match node.kind() {
                "let_declaration" if copy_lost => lets.push(node),
                "macro_invocation" if debug_lost => {
                    let found = debugged(node, src, false, named);
                    out.extend(found.into_iter().map(|p| (p, DEBUG)));
                }
                "binary_expression" if eq_lost => {
                    let found = compared(node, src, false, named);
                    out.extend(found.map(|(p, _)| (p, PARTIAL_EQ)));
                }
                "arguments" if copy_lost => arguments.push(node),
                "call_expression" => {
                    let ty = clone_receiver(node, src)
                        .map(|(_, ty)| ty)
                        .or_else(|| self_field(node, src))
                        .and_then(|ty| text(ty, src));
                    if let Some((p, _)) = ty.and_then(|t| self.paths.items.get_key_value(last(t))) {
                        out.insert((*p, CLONE));
                    }
                    if elements_lost {
                        let found = collected(node, src, None, named);
                        out.extend(found.map(|(p, _, t)| (p, t)));
                        let found = keyed(node, src, None, named);
                        out.extend(found.map(|(p, _)| (p, HASH)));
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
            let found = moved_twice(&arguments, src, false, named);
            out.extend(found.into_iter().map(|p| (p, COPY)));
            let found = moved_then_read(&lets, src, false, named);
            out.extend(found.into_iter().map(|p| (p, COPY)));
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
    (resolve(result)? == p && !rebound(func.child_by_field_name("body")?, receiver, &[], src))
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
    let same = parameters_named(func, receiver, src)?;
    let [parameter] = same[..] else {
        return None;
    };
    Some((func, written_type(parameter)?.0))
}

/// The parameters of `func` that are only `name`; `None` when one may be taken
/// out by an attribute.
fn parameters_named<'t>(func: Node<'t>, name: &str, src: &str) -> Option<Vec<Node<'t>>> {
    let mut parameters = children(func.child_by_field_name("parameters")?);
    if parameters.iter().any(|n| n.kind() == "attribute_item") {
        return None;
    }
    parameters.retain(|n| n.kind() == "parameter" && binds(*n, name, src));
    Some(parameters)
}

/// Whether the pattern of a parameter or a `let` is only `name`.
fn binds(node: Node, name: &str, src: &str) -> bool {
    node.child_by_field_name("pattern")
        .is_some_and(|p| p.kind() == "identifier")
        && self::name(node, "pattern", src) == Some(name)
}

/// `P` in the `p: P`, `p: &P` or `p: &mut P` of a parameter or a `let`, and
/// whether it is behind a reference.
fn written_type(node: Node) -> Option<(Node, bool)> {
    let ty = node.child_by_field_name("type")?;
    let by_ref = ty.kind() == "reference_type";
    let ty = if by_ref {
        ty.child_by_field_name("type")?
    } else {
        ty
    };
    is_path(ty).then_some((ty, by_ref))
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
/// only a value can be. `known` are identifiers that do not count.
fn rebound(body: Node, name: &str, known: &[Node], src: &str) -> bool {
    let mut todo = vec![body];
    while let Some(n) = todo.pop() {
        let named = || text(n, src).is_some_and(|t| t.strip_prefix("r#").unwrap_or(t) == name);
        match n.kind() {
            "identifier" if known.contains(&n) => {}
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

/// The function around `at`, and what gives the variable `name` its type there:
/// the one parameter of that function, or `let` that `accept` takes in a block
/// around `at`. When `sure`, `None` if `at` may be taken out by an attribute.
fn binding<'t>(
    at: Node<'t>,
    name: &str,
    src: &str,
    sure: bool,
    accept: impl Fn(Node<'t>) -> bool,
) -> Option<(Node<'t>, Node<'t>)> {
    let func = function_around(at)?;
    let mut found = parameters_named(func, name, src)?;
    let mut n = at;
    while n != func {
        if sure && attributed(n, src) {
            return None;
        }
        let parent = n.parent()?;
        if parent.kind() == "block" {
            let above = children(parent).into_iter().take_while(|c| *c != n);
            found.extend(
                above.filter(|c| {
                    c.kind() == "let_declaration" && accept(*c) && binds(*c, name, src)
                }),
            );
        }
        n = parent;
    }
    let [one] = found[..] else {
        return None;
    };
    Some((func, one))
}

/// Whether `name` is surely what the parameter or `let` `one` binds, everywhere
/// in `func`.
fn stays(func: Node, one: Node, name: &str, src: &str) -> bool {
    stays_but(func, one, name, src, Vec::new())
}

/// [`stays`], where `values` are identifiers already known to be expressions.
fn stays_but<'t>(
    func: Node<'t>,
    one: Node<'t>,
    name: &str,
    src: &str,
    mut values: Vec<Node<'t>>,
) -> bool {
    values.extend(one.child_by_field_name("pattern"));
    !attributed(one, src)
        && func
            .child_by_field_name("body")
            .is_some_and(|body| !rebound(body, name, &values, src))
}

/// The type `P` written for the variable `name` where `at` uses it, and whether
/// the variable is a reference to one. It is a parameter of the function around
/// `at`, or a `let` in a block around it. Unless `sure`, the function may bind
/// the name again, and `at` may be under an attribute.
fn bound<'t, 'a>(
    at: Node<'t>,
    name: &str,
    src: &str,
    sure: bool,
    resolve: &impl Fn(Node<'t>) -> Option<&'a str>,
) -> Option<(&'a str, bool)> {
    let typed = |c: Node| c.child_by_field_name("type").is_some();
    let (func, one) = binding(at, name, src, sure, typed)?;
    let (ty, by_ref) = written_type(one)?;
    let p = resolve(ty)?;
    (!sure || stays(func, one, name, src)).then_some((p, by_ref))
}

/// What the names `Vec`, `HashSet` and `HashMap` mean in a file.
#[derive(Default)]
struct StdNames {
    /// They may be another type than that of the standard library.
    vec_hidden: bool,
    set_hidden: bool,
    map_hidden: bool,
    /// A `use` brings in the `HashSet` of the standard library.
    set_imported: bool,
    /// The same of `HashMap`.
    map_imported: bool,
}

impl StdNames {
    fn add(&mut self, node: Node, src: &str) {
        match node.kind() {
            "use_declaration" => {
                let path = field_text(node, "argument", src).unwrap_or_default();
                let glob = foreign_glob(node, src);
                let of_std = has_std_macros(path) && !mentions(path, "as");
                let [vec, set, map] = ["Vec", "HashSet", "HashMap"].map(|n| mentions(path, n));
                self.vec_hidden |= glob || (vec && !of_std);
                self.set_hidden |= glob || (set && !of_std);
                self.set_imported |= set && of_std;
                self.map_hidden |= glob || (map && !of_std);
                self.map_imported |= map && of_std;
            }
            "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "trait_item"
            | "mod_item"
            | "type_parameter"
            | "extern_crate_declaration" => {
                for field in ["name", "alias"] {
                    let own = name(node, field, src);
                    self.vec_hidden |= own == Some("Vec");
                    self.set_hidden |= own == Some("HashSet");
                    self.map_hidden |= own == Some("HashMap");
                }
            }
            _ => {}
        }
    }

    fn is_vec(&self, path: &str) -> bool {
        path == "Vec" && !self.vec_hidden
    }

    fn is_set(&self, path: &str) -> bool {
        match segments(path.trim_start_matches("::"))[..] {
            ["HashSet"] => self.set_imported && !self.set_hidden,
            ["std", "collections", "HashSet"] | ["std", "collections", "hash_set", "HashSet"] => {
                true
            }
            _ => false,
        }
    }

    fn is_map(&self, path: &str) -> bool {
        match segments(path.trim_start_matches("::"))[..] {
            ["HashMap"] => self.map_imported && !self.map_hidden,
            ["std", "collections", "HashMap"] | ["std", "collections", "hash_map", "HashMap"] => {
                true
            }
            _ => false,
        }
    }
}

/// For `m.get(..)`, `m.insert(..)` or `m.contains_key(..)` on a `HashMap<P, V>`:
/// `P` and the method. Without the file's `std` names, any `HashMap` will do,
/// and see [`bound`] for what else is unsure then.
fn keyed<'t, 'a>(
    call: Node<'t>,
    src: &str,
    std: Option<&StdNames>,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> Option<(&'a str, &'static str)> {
    let function = call
        .child_by_field_name("function")
        .filter(|f| f.kind() == "field_expression")?;
    let called = name(function, "field", src)?;
    let (method, takes) = MAP_METHODS.into_iter().find(|(m, _)| *m == called)?;
    function
        .child_by_field_name("value")
        .filter(|v| v.kind() == "identifier")?;
    let mut arguments = children(call.child_by_field_name("arguments")?);
    arguments.retain(Node::is_named);
    if arguments.len() != takes {
        return None;
    }
    let variable = name(function, "value", src)?;
    let typed = |c: Node| c.child_by_field_name("type").is_some();
    let (func, one) = binding(call, variable, src, std.is_some(), typed)?;
    let mut ty = one.child_by_field_name("type")?;
    if method == "insert" {
        ty = mutable(ty)?;
    } else if ty.kind() == "reference_type" {
        ty = ty.child_by_field_name("type")?;
    }
    let is_map = |path: &str| std.map_or(last(path) == "HashMap", |s| s.is_map(path));
    if ty.kind() != "generic_type" || !is_map(field_text(ty, "type", src)?) {
        return None;
    }
    let mut types = children(ty.child_by_field_name("type_arguments")?);
    types.retain(Node::is_named);
    let [key, _] = types[..] else {
        return None;
    };
    let p = resolve(key).filter(|_| is_path(key))?;
    (std.is_none() || stays(func, one, variable, src)).then_some((p, method))
}

/// For `v.sort()` on elements of type `P`, or `s.insert(..)` of one into a
/// `HashSet`: `P`, the method and the trait it needs. Without the file's `std`
/// names, any `Vec` and `HashSet` will do, and see [`bound`] for what else is
/// unsure then.
fn collected<'t, 'a>(
    call: Node<'t>,
    src: &str,
    std: Option<&StdNames>,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> Option<(&'a str, &'static str, &'static str)> {
    let function = call
        .child_by_field_name("function")
        .filter(|f| f.kind() == "field_expression")?;
    let called = name(function, "field", src)?;
    let (method, t) = METHODS.into_iter().find(|(m, _)| *m == called)?;
    function
        .child_by_field_name("value")
        .filter(|v| v.kind() == "identifier")?;
    let mut arguments = children(call.child_by_field_name("arguments")?);
    arguments.retain(Node::is_named);

    let variable = name(function, "value", src)?;
    let has_type = |c: Node| {
        ["type", "value"]
            .iter()
            .any(|f| c.child_by_field_name(f).is_some())
    };
    let (func, one) = binding(call, variable, src, std.is_some(), has_type)?;
    let is_vec = |path: &str| std.map_or(last(path) == "Vec", |s| s.is_vec(path));
    let is_set = |path: &str| std.map_or(last(path) == "HashSet", |s| s.is_set(path));
    let written = one.child_by_field_name("type");
    let element = match (t, &arguments[..]) {
        (ORD, []) => {
            let ty = mutable(written?)?;
            if ty.kind() == "array_type" {
                ty.child_by_field_name("element")?
            } else {
                element_of(ty, src, is_vec)?
            }
        }
        (HASH, [_]) if written.is_some() => element_of(mutable(written?)?, src, is_set)?,
        (HASH, [argument]) => {
            let new = one
                .child_by_field_name("value")
                .filter(|v| v.kind() == "call_expression")?
                .child_by_field_name("function")
                .filter(|f| f.kind() == "scoped_identifier")?;
            let makes = matches!(name(new, "name", src), Some("new" | "with_capacity"));
            if !makes || !is_set(field_text(new, "path", src)?) {
                return None;
            }
            match argument.kind() {
                "call_expression" => argument.child_by_field_name("function")?,
                "struct_expression" => argument.child_by_field_name("name")?,
                _ => return None,
            }
        }
        _ => return None,
    };
    let is_name = matches!(element.kind(), "identifier" | "scoped_identifier");
    let p = resolve(element).filter(|_| is_name || is_path(element))?;
    (std.is_none() || stays(func, one, variable, src)).then_some((p, method, t))
}

/// The type itself, or what a `&mut` refers to; `None` for a `&`.
fn mutable(ty: Node) -> Option<Node> {
    if ty.kind() != "reference_type" {
        return Some(ty);
    }
    children(ty)
        .iter()
        .find(|n| n.kind() == "mutable_specifier")?;
    ty.child_by_field_name("type")
}

/// `P` in a `C<P>` whose `C` is the wanted collection.
fn element_of<'t>(ty: Node<'t>, src: &str, wanted: impl Fn(&str) -> bool) -> Option<Node<'t>> {
    if ty.kind() != "generic_type" || !wanted(field_text(ty, "type", src)?) {
        return None;
    }
    let mut arguments = children(ty.child_by_field_name("type_arguments")?);
    arguments.retain(Node::is_named);
    let [one] = arguments[..] else {
        return None;
    };
    Some(one)
}

/// Whether `node` has an attribute of its own, which may take it out.
fn attributed(node: Node, src: &str) -> bool {
    // That of a match arm is inside it.
    !attributes(node, src).is_empty()
        || (node.kind() == "match_arm"
            && node.child(0).is_some_and(|n| n.kind() == "attribute_item"))
}

/// Which argument of a formatting macro of the standard library is the format
/// string.
fn format_argument(name: &str) -> Option<usize> {
    let (_, i) = FORMAT_MACROS.iter().find(|(m, _)| *m == name)?;
    Some(*i)
}

/// Whether a `use` may bring in macros by a `*`. The parent of an inline module
/// is in the same file, so its `use super::*` brings in nothing new.
fn foreign_glob(node: Node, src: &str) -> bool {
    let path = field_text(node, "argument", src).unwrap_or_default();
    let of_parent = || {
        path.split_whitespace().collect::<String>() == "super::*"
            && scope(node, src).is_some_and(|(mods, _)| !mods.is_empty())
    };
    path.contains('*') && !has_std_macros(path) && !of_parent()
}

/// The types `P` of the variables that a formatting macro prints with `{:?}`,
/// each once.
fn debugged<'t, 'a>(
    call: Node<'t>,
    src: &str,
    sure: bool,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> BTreeSet<&'a str> {
    let names = debugged_names(call, src).unwrap_or_default();
    names
        .into_iter()
        .filter_map(|name| Some(bound(call, name, src, sure, &resolve)?.0))
        .collect()
}

/// The variables that a formatting macro prints with `{:?}`; `None` when it is
/// another macro or unclear.
fn debugged_names<'a>(call: Node, src: &'a str) -> Option<BTreeSet<&'a str>> {
    let path = field_text(call, "macro", src)?;
    let of_std = ["std::", "core::", "alloc::"]
        .iter()
        .find_map(|c| path.strip_prefix(c));
    let format_at = format_argument(of_std.unwrap_or(path))?;
    let tokens = children(call)
        .into_iter()
        .find(|n| n.kind() == "token_tree")?;
    let tokens = children(tokens);
    // Without the delimiters.
    let tokens = tokens.get(1..tokens.len().checked_sub(1)?)?;
    let written = |n: &Node| text(*n, src).unwrap_or_default();
    // The comma in `f::<A, B>()` or `|a, b|` separates no arguments.
    let unclear = |n: &Node| !n.is_named() && written(n).contains(['<', '|']);
    if tokens.iter().any(unclear) {
        return None;
    }
    let arguments: Vec<&[Node]> = tokens.split(|n| written(n) == ",").collect();
    let [format] = arguments.get(format_at)? else {
        return None;
    };
    let slots = debug_slots(literal(*format, src)?)?;
    // Each argument's name in `name = value`, and its value.
    let arguments: Vec<(Option<&str>, &[Node])> = arguments
        .get(format_at + 1..)?
        .iter()
        .map(|a| match a {
            [name, eq, value @ ..] if name.kind() == "identifier" && written(eq) == "=" => {
                (Some(written(name)), value)
            }
            _ => (None, *a),
        })
        .collect();
    let variable = |value: &[Node]| match value {
        [v] if v.kind() == "identifier" => Some(plain(written(v))),
        [and, v] if written(and) == "&" && v.kind() == "identifier" => Some(plain(written(v))),
        _ => None,
    };
    let of_slot = |slot| match slot {
        Slot::At(i) => variable(arguments.get(i)?.1),
        Slot::Named(name) => {
            match arguments
                .iter()
                .find(|(n, _)| n.is_some_and(|n| plain(n) == name))
            {
                Some((_, value)) => variable(value),
                None => Some(name),
            }
        }
    };
    Some(slots.into_iter().filter_map(of_slot).collect())
}

/// The name without a raw identifier's `r#`.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// What is between the quotes of a string literal, as written.
fn literal<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let written = text(node, src)?;
    let quoted = match node.kind() {
        "string_literal" => written,
        "raw_string_literal" => written.strip_prefix('r')?.trim_matches('#'),
        _ => return None,
    };
    quoted.strip_prefix('"')?.strip_suffix('"')
}

/// What a `{..}` in a format string prints.
#[derive(Debug, PartialEq, Eq)]
enum Slot<'a> {
    /// The argument at this index after the format string.
    At(usize),
    /// A named argument, or else the variable of that name.
    Named(&'a str),
}

/// What a format string prints with `{:?}`; `None` when it is malformed or
/// unclear.
fn debug_slots(format: &str) -> Option<Vec<Slot<'_>>> {
    // An escaped brace.
    if format.contains("\\x") || format.contains("\\u") {
        return None;
    }
    let mut out = Vec::new();
    let mut next = 0;
    let mut rest = format;
    while let Some(i) = rest.find(['{', '}']) {
        let brace = rest.get(i..)?;
        if let Some(after) = brace
            .strip_prefix("{{")
            .or_else(|| brace.strip_prefix("}}"))
        {
            rest = after;
            continue;
        }
        let (slot, after) = brace.strip_prefix('{')?.split_once('}')?;
        rest = after;
        if slot.contains(['{', '$', '*']) {
            return None;
        }
        let (what, spec) = slot.split_once(':').unwrap_or((slot, ""));
        let what = what.trim();
        let what = if what.is_empty() {
            next += 1;
            Slot::At(next - 1)
        } else if what.starts_with(|c: char| c.is_ascii_digit()) {
            Slot::At(what.parse().ok()?)
        } else {
            Slot::Named(plain(what))
        };
        if spec.trim_end().ends_with('?') {
            out.push(what);
        }
    }
    Some(out)
}

/// The type `P` of both variables in `p == q` or `p != q`, and the operator.
fn compared<'t, 'a, 's>(
    node: Node<'t>,
    src: &'s str,
    sure: bool,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> Option<(&'a str, &'s str)> {
    let op = field_text(node, "operator", src).filter(|op| matches!(*op, "==" | "!="))?;
    let side = |field| {
        node.child_by_field_name(field)
            .filter(|n| n.kind() == "identifier")?;
        bound(node, name(node, field, src)?, src, sure, &resolve)
    };
    let left = side("left")?;
    (side("right")? == left).then_some((left.0, op))
}

/// The type `P` of each variable that calls in one function take by value
/// twice, so that the second needs `Copy`. `arguments` are those of the calls.
fn moved_twice<'t, 'a>(
    arguments: &[Node<'t>],
    src: &str,
    sure: bool,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> Vec<&'a str> {
    let mut named: BTreeMap<&str, Vec<Node>> = BTreeMap::new();
    for n in arguments.iter().flat_map(|a| children(*a)) {
        if n.kind() == "identifier" {
            let name = text(n, src).map(plain).unwrap_or_default();
            named.entry(name).or_default().push(n);
        }
    }
    let mut out = Vec::new();
    for (name, uses) in named.into_iter().filter(|(_, uses)| uses.len() > 1) {
        let mut functions: BTreeMap<usize, Vec<Node>> = BTreeMap::new();
        for n in uses {
            if let Some(func) = function_around(n) {
                functions.entry(func.id()).or_default().push(n);
            }
        }
        for mut uses in functions.into_values().filter(|uses| uses.len() > 1) {
            // `f(g(p), p)`: the inner call is first.
            uses.sort_by_key(Node::start_byte);
            // The last use in each block.
            let mut before: HashMap<usize, Move> = HashMap::new();
            let first = uses
                .into_iter()
                .filter_map(|n| Move::of(n, src))
                .find_map(|m| {
                    let first = before.insert(m.block, m)?;
                    first.reaches(&m, src).then_some(first.value)
                });
            if let Some((p, false)) = first.and_then(|n| bound(n, name, src, sure, &resolve)) {
                out.push(p);
            }
        }
    }
    out
}

/// The type `P` of each variable that a `let q = p;` moves, and a later
/// statement of the same block reads, so that the read needs `Copy`.
fn moved_then_read<'t, 'a>(
    lets: &[Node<'t>],
    src: &str,
    sure: bool,
    resolve: impl Fn(Node<'t>) -> Option<&'a str>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for &statement in lets {
        let Some(value) = moved_by(statement, src) else {
            continue;
        };
        let block = statement.parent().filter(|b| b.kind() == "block");
        let (Some(block), Some(name)) = (block, text(value, src).map(plain)) else {
            continue;
        };
        if sure && attributed(statement, src) {
            continue;
        }
        let first = Move {
            value,
            statement,
            block: block.id(),
        };
        let later = std::iter::successors(statement.next_sibling(), Node::next_sibling);
        let mut reads = Vec::new();
        for statement in later {
            let mut todo = vec![statement];
            while let Some(n) = todo.pop() {
                if n.kind() == "identifier"
                    && text(n, src).map(plain) == Some(name)
                    && is_read(n, src)
                {
                    reads.push(Move {
                        value: n,
                        statement,
                        block: first.block,
                    });
                }
                todo.extend(children(n));
            }
        }
        let found = reads.iter().find_map(|read| {
            if sure && !first.reaches(read, src) {
                return None;
            }
            let (p, by_ref) = bound(read.value, name, src, false, &resolve)?;
            if by_ref {
                return None;
            }
            if sure {
                let typed = |c: Node| c.child_by_field_name("type").is_some();
                let (func, one) = binding(read.value, name, src, true, typed)?;
                // Else the move is of another `p`.
                (one.start_byte() < first.statement.start_byte()).then_some(())?;
                let mut values: Vec<Node> = reads.iter().map(|r| r.value).collect();
                values.push(value);
                stays_but(func, one, name, src, values).then_some(())?;
            }
            Some(p)
        });
        out.extend(found);
    }
    out
}

/// The `p` in a `let q = p;` that binds `q` by value.
fn moved_by<'t>(statement: Node<'t>, src: &str) -> Option<Node<'t>> {
    let value = statement
        .child_by_field_name("value")
        .filter(|v| v.kind() == "identifier")?;
    binds_by_value(statement, src).then_some(value)
}

/// Whether the pattern of a `let` is a name that takes its value: not `_` or
/// `ref q`, which move nothing, nor what may be a constant.
fn binds_by_value(statement: Node, src: &str) -> bool {
    let name = statement
        .child_by_field_name("pattern")
        .filter(|p| p.kind() == "identifier")
        .and_then(|p| text(p, src));
    let by_ref = children(statement)
        .iter()
        .any(|n| text(*n, src) == Some("ref"));
    !by_ref && name.is_some_and(|n| n.starts_with(|c: char| c.is_lowercase() || c == '_'))
}

/// Whether an identifier surely reads its variable: it, or a field of it, is
/// where its value is used.
fn is_read(identifier: Node, src: &str) -> bool {
    let mut place = identifier;
    let parent = loop {
        let Some(parent) = place.parent() else {
            return false;
        };
        let deref = parent.kind() == "unary_expression"
            && text(parent, src).is_some_and(|t| t.starts_with('*'));
        if parent.kind() != "field_expression" && !deref {
            break parent;
        }
        place = parent;
    };
    let is = |field| parent.child_by_field_name(field) == Some(place);
    match parent.kind() {
        "arguments"
        | "reference_expression"
        | "unary_expression"
        | "binary_expression"
        | "type_cast_expression"
        | "return_expression" => true,
        "call_expression" => is("function"),
        "field_initializer" => is("value"),
        // Not `p.0 = 1`, which writes, nor `_ = p.0`, which reads nothing.
        "assignment_expression" => is("right") && field_text(parent, "left", src) != Some("_"),
        "compound_assignment_expr" => is("right"),
        // Nor `let _ = p.0`.
        "let_declaration" => is("value") && binds_by_value(parent, src),
        // The last expression of a block.
        "block" => children(parent).into_iter().rfind(Node::is_named) == Some(place),
        _ => false,
    }
}

/// A variable taken by value, whenever its block runs up to there.
#[derive(Clone, Copy)]
struct Move<'t> {
    value: Node<'t>,
    /// The statement around it, and the id of the block that has it.
    statement: Node<'t>,
    block: usize,
}

impl<'t> Move<'t> {
    /// `None` below anything that may skip it (a branch, `&&`, a closure), and
    /// below an attribute.
    fn of(value: Node<'t>, src: &str) -> Option<Self> {
        let mut statement = value;
        loop {
            if attributed(statement, src) {
                return None;
            }
            let parent = statement.parent()?;
            match parent.kind() {
                "block" => {
                    return Some(Move {
                        value,
                        statement,
                        block: parent.id(),
                    })
                }
                "arguments"
                | "call_expression"
                | "field_expression"
                | "try_expression"
                | "await_expression"
                | "expression_statement"
                | "let_declaration"
                | "return_expression" => statement = parent,
                _ => return None,
            }
        }
    }

    /// Whether nothing on the way to `next`, a later one in the same block, may
    /// leave the block.
    fn reaches(&self, next: &Self, src: &str) -> bool {
        std::iter::successors(Some(self.statement), Node::next_sibling)
            .take_while(|n| n.start_byte() <= next.statement.start_byte())
            .all(|n| !may_leave(n, next.value, src))
    }
}

/// Whether `node` has something that may not go on to what follows, but for a
/// `return` around `value`.
fn may_leave(node: Node, value: Node, src: &str) -> bool {
    let named = |n: Node, field: &str, names: &[&str]| {
        field_text(n, field, src).is_some_and(|f| names.contains(&last(f)))
    };
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        let leaves = match n.kind() {
            "return_expression" => {
                n.start_byte() > value.start_byte() || n.end_byte() < value.end_byte()
            }
            "break_expression" | "continue_expression" | "loop_expression" => true,
            "call_expression" => named(n, "function", &DIVERGING_FUNCTIONS),
            "macro_invocation" => named(n, "macro", &DIVERGING_MACROS),
            _ => false,
        };
        if leaves {
            return true;
        }
        todo.extend(children(n));
    }
    false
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

    #[test]
    fn debug_eq_and_moves_cost_nothing_either() {
        let base = "#[derive(Clone, Copy, Debug, PartialEq, Hash, Ord)]\npub struct P {\n    pub x: i32,\n}\n";
        for (user, lost) in [
            ("fn b(p: &P) {\n    println!(\"{:?}\", p);\n}\n", ", Debug"),
            (
                "fn b(p: &P, q: &P) -> bool {\n    p == q\n}\n",
                ", PartialEq",
            ),
            ("fn b(p: P) {\n    t(p);\n    t(p);\n}\n", ", Copy"),
            ("fn b(mut v: Vec<P>) {\n    v.sort();\n}\n", ", Ord"),
            (
                "fn b() {\n    let mut s = std::collections::HashSet::new();\n    s.insert(P { x: 1 });\n}\n",
                ", Hash",
            ),
        ] {
            let user = format!("use crate::a::P;\n\n{user}");
            for ours in [
                base.to_string(),
                base.replace("Clone, Copy", "Copy, Clone"),
                base.replace("Clone,", "Clone, Default,"),
                base.replace("i32,\n", "i32,\n    pub y: i32,\n"),
            ] {
                assert_eq!(cost_of(&user, base, &ours), (false, 0, 0), "{user}{ours}");
            }
            let (gate, peak, found) = cost_of(&user, base, &base.replace(lost, ""));
            assert!(gate && peak > 0, "{user}");
            assert_eq!(found, 1, "{user}");
        }
    }

    #[test]
    fn what_a_format_string_prints_with_debug() {
        use Slot::{At, Named};
        for (format, want) in [
            ("", Some(vec![])),
            ("é {} {0} {p} {:x} {:?<5}", Some(vec![])),
            ("{:?}", Some(vec![At(0)])),
            ("{:#?}é{:?}", Some(vec![At(0), At(1)])),
            ("{} {:>5?} {2:?}", Some(vec![At(1), At(2)])),
            ("{1:?} {:?}", Some(vec![At(1), At(0)])),
            ("{p:?} { r#q :02x? }", Some(vec![Named("p"), Named("q")])),
            ("{é:?}", Some(vec![Named("é")])),
            ("{{:?}} {{{:?}}}", Some(vec![At(0)])),
            ("{:1$?}", None),
            ("{:.*?}", None),
            ("{:w$} {:?}", None),
            ("{:{?}", None),
            ("\\x7b:?}", None),
            ("\\u{7b}", None),
            ("{", None),
            ("}", None),
            ("{:", None),
            ("{:?", None),
            ("{:?}}", None),
            ("é}é", None),
            ("{é", None),
            ("{0a:?}", None),
            ("{99999999999999999999999:?}", None),
        ] {
            assert_eq!(debug_slots(format), want, "{format}");
        }
    }

    #[test]
    fn nothing_is_parsed_unless_a_derive_meets_an_impl() {
        let plain = "pub struct P {\n    pub x: i32,\n}\n";
        let derived = format!("#[derive(Default)]\n{plain}");
        let imp = "impl Default for crate::a::P {\n    fn default() -> Self {\n        Self { x: 1 }\n    }\n}\n";
        let clone = "impl Clone for crate::a::P {\n    fn clone(&self) -> Self {\n        Self { x: 1 }\n    }\n}\n";
        let field = plain.replace("i32,\n", "i32,\n    pub y: i32,\n");
        for (name, user, ours) in [
            ("only a derive", "fn b() {}\n", &derived),
            ("only an impl", imp, &field),
            ("another trait", clone, &derived),
            (
                "a use",
                "fn b() -> impl Fn() {\n    crate::a::P::default;\n    || ()\n}\n",
                &derived,
            ),
        ] {
            assert_eq!(cost_of(user, plain, ours), (false, 0, 0), "{name}");
        }
        let (gate, peak, found) = cost_of(imp, plain, &derived);
        assert!(!gate && peak > 0, "{gate} {peak}");
        assert_eq!(found, 1);
    }

    #[test]
    fn the_traits_an_impl_is_of() {
        for (text, want) in [
            ("impl Default for P {}", vec!["Default"]),
            ("impl std::cmp::PartialEq<P> for P {}", vec!["PartialEq"]),
            ("impl P { fn f(x: Default) { for y in x {} } }", vec![]),
            ("impl From<P> for Default {}", vec![]),
            ("impl", vec![]),
            ("é impl Clone for é", vec!["Clone"]),
        ] {
            let counts = impl_counts(text);
            let found = TRAITS.iter().zip(counts).filter(|(_, n)| *n > 0);
            assert_eq!(found.map(|(t, _)| *t).collect::<Vec<_>>(), want, "{text}");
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
