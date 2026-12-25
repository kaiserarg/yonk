//! Part of check 5, [`FindingKind::MissingField`]: one side adds a variant to
//! a Rust enum, the other adds a `match` that lists the old variants and has
//! no catch-all arm. Git merges this cleanly, but the result does not compile
//! (`E0004`, non-exhaustive patterns). The same for a `let` or a parameter
//! with the pattern `E::A(x)`, which Rust allows only while `A` is the one
//! variant of `E` (`E0005`, refutable pattern).
//!
//! # What counts
//!
//! In one version of the merge's files, a match is *bad* when all its arms can
//! be read, they name variants of one enum the merge's files define, and they
//! miss a variant the enum has in that version. An enum is reported only when
//! no match on it is bad in base, ours or theirs, and one is in the merged
//! text, for a variant exactly one side added.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a match with a catch-all, a macro, a tuple or a `#[cfg]`; an enum name
//! defined twice, or with `#[cfg]` variants; an added variant that looks
//! uninhabited (a match may omit it); and an enum path that does not lead to
//! the enum.
//!
//! A `let`, or a parameter of a function or typed parameter of a closure, is
//! read as a match with one arm, and only for an enum with one variant in base.
//! `let .. else`, `if let` and `while let` may fail to match, so they are left
//! out. So is a pattern under `#[cfg]`, and one whose fields are not all plain
//! bindings, `_` or `..`: `let E::A(0) = e` did not compile before either.
//!
//! # Wrapped variants
//!
//! The arms `Some(E::A)`, `Ok(E::A)` and `Err(E::A)` are read as a match on `E`
//! of their own, one for each wrapper. A wrapper with an arm that takes any
//! value (`Some(_)`) or can't be read is left out, and so is one whose
//! counterpart (`None` for `Some`, `Err` for `Ok`) has no arm: that match was
//! broken before the merge.
//!
//! # Bare variants
//!
//! `A` is a variant of `E` when the innermost block or module around the match
//! that has a glob import has `use E::*`, and `E` has that variant. The match
//! is left out when something else may bind the name: an item or import of that
//! name anywhere in the file, a `#[cfg]` glob beside it, or a macro call as a
//! statement or item at that level or nearer the match.
//!
//! # Still missed
//!
//! `Some(A)`, names from `use E::{A, B}`, `Option::Some(..)`, nested wrappers
//! (`Some(Some(E::A))`, `Ok(Some(E::A))`), tuples, an enum or a variant with a
//! lower-case name after a glob, a shadowed name, and a bare name with a macro
//! call (even `println!(..);`) beside the glob or nearer the match.
//!
//! Of the patterns that have to match: those of a `for` and of a closure
//! parameter without a type, a variant in a tuple, an or-pattern or a wrapper
//! (`let (E::A(x), y) = ..`, `let Ok(E::A(x)) = ..`), a variant with a nested
//! struct or enum pattern in it, and a `let` without a value.
//!
//! # Paths
//!
//! A path is first tried with [`Resolver`], which goes through a file's own
//! modules or one `use`. Where that leads nowhere, [`Follow`] goes through the
//! modules of the merge's files, by name (`use`, `pub use .. as ..`) and
//! through globs (`use m::*`), for a bounded number of steps. It gives up when
//! a step is unclear: an import under `#[cfg]`, a name bound twice, an import
//! its reader can't see, a module that no file of the merge or more than one
//! holds, a crate root that does not declare the module the path comes from,
//! or a macro call that may define the name a glob would bring in. A glob that
//! can't be followed is skipped instead: rustc rejects a name that two globs
//! bind to different items. Re-exported modules (`use crate::m; m::E::A`) are
//! not followed.
//!
//! `crate::` leads nowhere in a file without a path or outside `src` (or under
//! `src/bin`): the file may be any module of its crate.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `enum`. Only when one side
//! added a variant: one walk of each file with the word `match`, or with the
//! name of the one variant such an enum had in base, in the merged text first
//! and in the other versions only if a match there is bad. A version
//! with a match that [`Resolver`] can't place, on variants such an enum has,
//! takes one more walk of every file to collect its imports.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tree_sitter::Node;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let Some(files) = files
        .iter()
        .filter(|f| f.lang.name() == "rust")
        .map(RustFile::new)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let Some(enums) = grown_enums(&files, opaque) else {
        return; // A file can't be parsed again: it may define anything.
    };
    if enums.is_empty() {
        return;
    }
    let merge = Merge::new(&files, &enums);

    // By enum and file: how many matches miss a variant ours or theirs added.
    let mut broken: BTreeMap<(&str, usize), [Counts; 2]> = BTreeMap::new();
    let read = merge.bad_matches(MERGED, |file, name, covered, kind| {
        let Some(e) = enums.get(name) else { return };
        let mut missing = e.defs[MERGED].names().filter(|n| !covered.contains(n));
        let Some(first) = missing.next() else { return };
        let Some(side) = e.added.iter().position(|a| a.contains(first)) else {
            return;
        };
        if missing.all(|n| e.added[side].contains(n))
            && e.defs[BASE].names().all(|n| covered.contains(n))
        {
            broken.entry((name, file)).or_default()[side][kind as usize] += 1;
        }
    });
    if read.is_none() {
        return;
    }
    for v in [BASE, OURS, THEIRS] {
        if broken.is_empty() {
            return;
        }
        // Broken before the merge.
        let read = merge.bad_matches(v, |_, name, _, _| broken.retain(|(n, _), _| *n != name));
        if read.is_none() {
            return;
        }
    }

    for ((name, file), counts) in broken {
        let Some(e) = enums.get(name) else { continue };
        let sides: Vec<(MergeSide, String)> = [MergeSide::Ours, MergeSide::Theirs]
            .into_iter()
            .zip(counts)
            .zip(&e.added)
            .filter(|((_, counts), _)| counts.iter().any(|n| *n > 0))
            .map(|((side, counts), added)| (side, message(name, side, added, counts)))
            .collect();
        let Some(&(side, _)) = sides.first() else {
            continue;
        };
        let texts: Vec<String> = sides.into_iter().map(|(_, text)| text).collect();
        out.push(Finding {
            path: files[file].path.map(str::to_string),
            kind: FindingKind::MissingField,
            symbol: name.to_string(),
            side: Some(side),
            message: texts.join("; "),
        });
    }
}

/// What has to cover an enum.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Match,
    Let,
    Param,
}

/// How many of each [`Kind`], in its order.
type Counts = [usize; 3];

fn message(name: &str, side: MergeSide, added: &BTreeSet<&str>, counts: Counts) -> String {
    let names: Vec<String> = added.iter().map(|n| format!("`{n}`")).collect();
    let (variants, it) = match names.len() {
        1 => ("variant", "it"),
        _ => ("variants", "every one of them"),
    };
    let words = [
        ("match", "matches"),
        ("`let` pattern", "`let` patterns"),
        ("parameter pattern", "parameter patterns"),
    ];
    let uses: Vec<String> = counts
        .into_iter()
        .zip(words)
        .filter(|(count, _)| *count > 0)
        .map(|(count, (one, many))| format!("{count} {}", if count == 1 { one } else { many }))
        .collect();
    let cover = match counts.iter().sum() {
        1 => "doesn't",
        _ => "don't",
    };
    format!(
        "`{name}` gained {variants} {} in {}, but {} from {} {cover} cover {it}",
        names.join(", "),
        side.name(),
        uses.join(" and "),
        side.other().name(),
    )
}

// ---------------------------------------------------------------- Enums

/// An enum in one version.
struct Def<'a> {
    home: Home<'a>,
    /// The whole crate can see it ([`is_public`]).
    public: bool,
    /// Each variant's name and body (`(u8)`, or empty).
    variants: Vec<(&'a str, &'a str)>,
}

impl<'a> Def<'a> {
    fn names(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.variants.iter().map(|(name, _)| *name)
    }
}

/// An enum that gained a variant on one side only.
struct Enum<'a> {
    defs: [Def<'a>; 4],
    /// The variants only ours, and only theirs, added and the merge kept.
    added: [BTreeSet<&'a str>; 2],
}

impl<'a> Versions<'a> for Enum<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.defs[v].home
    }
}

/// The enums that every version defines once, in the same file, and to which
/// one side added a variant.
fn grown_enums<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
) -> Option<BTreeMap<&'a str, Enum<'a>>> {
    // Every definition by name and version; `None` for one we can't use.
    let mut found: BTreeMap<&str, [Vec<Option<Def>>; 4]> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !src.contains("enum") {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() == "enum_item" {
                    if let Some(name) = name(node, "name", src) {
                        found.entry(name).or_default()[v].push(definition(node, src, file));
                    }
                }
            });
        }
    }
    let empty: HashSet<&str> = found
        .iter()
        .filter(|(_, defs)| defs[MERGED].iter().flatten().any(|d| d.variants.is_empty()))
        .map(|(name, _)| *name)
        .collect();
    let mut out = BTreeMap::new();
    for (name, defs) in found {
        let [Some(base), Some(ours), Some(theirs), Some(merged)] = defs.map(only) else {
            continue;
        };
        if [&ours, &theirs, &merged]
            .iter()
            .any(|d| d.home.file != base.home.file)
        {
            continue;
        }
        let added = [(&ours, &theirs), (&theirs, &ours)].map(|(side, other)| {
            merged
                .variants
                .iter()
                .filter(|(_, body)| !uninhabited(body, &empty))
                .map(|(n, _)| *n)
                .filter(|n| {
                    let has = |d: &Def| d.names().any(|m| m == *n);
                    has(side) && !has(other) && !has(&base)
                })
                .collect::<BTreeSet<_>>()
        });
        if added.iter().all(BTreeSet::is_empty) {
            continue;
        }
        if may_define(opaque, "enum", name) {
            continue;
        }
        let defs = [base, ours, theirs, merged];
        out.insert(name, Enum { defs, added });
    }
    Some(out)
}

/// The one usable definition of a version.
fn only(mut defs: Vec<Option<Def>>) -> Option<Def> {
    match defs.len() {
        1 => defs.pop()?,
        _ => None,
    }
}

/// Read an `enum_item`; `None` when it is inside a function or `#[cfg]`
/// decides whether it or a variant exists.
fn definition<'a>(node: Node, src: &'a str, file: usize) -> Option<Def<'a>> {
    let (scope, nested) = scope(node, src)?;
    if nested || has_cfg(node, src) {
        return None;
    }
    let mut variants = Vec::new();
    for n in children(node.child_by_field_name("body")?) {
        if is_cfg(n, src) {
            return None;
        }
        if n.kind() == "enum_variant" {
            let body = field_text(n, "body", src).unwrap_or_default();
            variants.push((name(n, "name", src)?, body));
        }
    }
    Some(Def {
        home: Home { file, scope },
        public: is_public(node, src),
        variants,
    })
}

/// Whether the whole crate can see an item, as written: `pub(super)` and
/// `pub(in ..)` count as private.
fn is_public(item: Node, src: &str) -> bool {
    children(item)
        .into_iter()
        .find(|n| n.kind() == "visibility_modifier")
        .and_then(|n| text(n, src))
        .is_some_and(|t| {
            let t: String = t.split_whitespace().collect();
            matches!(t.as_str(), "pub" | "pub(crate)" | "crate")
        })
}

/// Whether an attribute above `item` is a [`is_cfg`].
fn has_cfg(item: Node, src: &str) -> bool {
    let mut above = item.prev_sibling();
    while let Some(n) = above.filter(|n| n.is_extra() || n.kind() == "attribute_item") {
        if is_cfg(n, src) {
            return true;
        }
        above = n.prev_sibling();
    }
    false
}

/// Whether `n` is a `#[cfg(..)]` or `#[cfg_attr(..)]`.
fn is_cfg(n: Node, src: &str) -> bool {
    n.kind() == "attribute_item"
        && text(n, src).is_some_and(|t| {
            t.trim_start_matches(|c: char| c == '#' || c == '[' || c.is_whitespace())
                .starts_with("cfg")
        })
}

/// Whether a variant with this body may have no values: Rust lets a match
/// omit it. `empty` names the enums of the merge without variants.
fn uninhabited(body: &str, empty: &HashSet<&str>) -> bool {
    body.contains('!')
        || body
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|w| matches!(w, "Infallible" | "Never" | "Void") || empty.contains(w))
}

// ---------------------------------------------------------------- Imports

/// What one version of a file binds, as far as [`Follow`] needs it.
#[derive(Default)]
struct Imports<'a> {
    /// Types, traits, type parameters and modules, wherever they are.
    others: HashSet<&'a str>,
    /// Enums, wherever they are.
    enum_names: HashSet<&'a str>,
    uses: Vec<Use<'a>>,
    /// Each `use module::*` outside functions.
    globs: Vec<Glob<'a>>,
    /// A `use module::*` inside a function: it may shadow any name.
    local_glob: bool,
    mods: Vec<Mod<'a>>,
    /// The inline modules around each macro call that may define items.
    macros: Vec<Vec<&'a str>>,
}

/// A `mod` outside functions.
struct Mod<'a> {
    /// The inline modules around it.
    scope: Vec<&'a str>,
    name: &'a str,
    /// It has a body (`mod m { .. }`).
    inline: bool,
}

/// A `use path::*`.
struct Glob<'a> {
    path: Vec<&'a str>,
    /// The inline modules around it.
    scope: Vec<&'a str>,
    public: bool,
    cfg: bool,
}

/// One name a `use` binds.
struct Use<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
    public: bool,
    cfg: bool,
}

impl<'a> Imports<'a> {
    /// Whether this file has inline module `scope`, written once: of two
    /// (under `#[cfg]`) a path may mean either. The file itself is `[]`.
    fn has_module(&self, scope: &[&'a str]) -> bool {
        (0..scope.len()).all(|i| {
            let (above, rest) = scope.split_at(i);
            let same = |m: &&Mod| m.scope == above && rest.first() == Some(&m.name);
            let mut mods = self.mods.iter().filter(same);
            mods.next().is_some_and(|m| m.inline) && mods.next().is_none()
        })
    }

    /// Whether inline module `scope` has a `mod name`, with a body or not.
    fn declares(&self, scope: &[&'a str], name: &str) -> bool {
        self.mods.iter().any(|m| m.scope == scope && m.name == name)
    }

    fn add(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "struct_item" | "union_item" | "type_item" | "trait_item" | "associated_type"
            | "type_parameter" => self.others.extend(name(node, "name", src)),
            "extern_crate_declaration" => {
                self.others.extend(name(node, "name", src));
                self.others.extend(name(node, "alias", src));
            }
            "mod_item" => {
                let Some(name) = name(node, "name", src) else {
                    return;
                };
                self.others.insert(name);
                if let Some((scope, false)) = scope(node, src) {
                    self.mods.push(Mod {
                        scope,
                        name,
                        inline: node.child_by_field_name("body").is_some(),
                    });
                }
            }
            "enum_item" => self.enum_names.extend(name(node, "name", src)),
            "macro_invocation" => {
                // `m!();` at the top of a file is an expression.
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    self.macros.push(scope);
                }
            }
            "use_declaration" => self.add_use(node, src),
            _ => {}
        }
    }

    fn add_use(&mut self, item: Node, src: &'a str) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let scope = scope(item, src).and_then(|(s, nested)| (!nested).then_some(s));
        let (public, cfg) = (is_public(item, src), has_cfg(item, src));
        for leaf in use_leaves(arg, src) {
            match (leaf, &scope) {
                (Leaf::Glob(path), Some(s)) => self.globs.push(Glob {
                    path,
                    scope: s.clone(),
                    public,
                    cfg,
                }),
                // `use E::*` only brings in variants.
                (Leaf::Glob(path), None) => self.local_glob |= !of_variants(&path),
                (Leaf::Name { alias, path }, _) => self.uses.push(Use {
                    alias,
                    path,
                    scope: scope.clone(),
                    public,
                    cfg,
                }),
            }
        }
    }
}

/// One import of a `use`.
enum Leaf<'a> {
    /// `path::*`
    Glob(Vec<&'a str>),
    Name {
        alias: &'a str,
        path: Vec<&'a str>,
    },
}

/// Whether `use path::*` is on an enum, going by its name.
fn of_variants(path: &[&str]) -> bool {
    path.last()
        .is_some_and(|l| l.starts_with(char::is_uppercase))
}

/// What a `use` with this argument imports.
fn use_leaves<'a>(arg: Node, src: &'a str) -> Vec<Leaf<'a>> {
    let mut leaves = Vec::new();
    let mut todo = vec![(arg, Vec::new())];
    while let Some((node, prefix)) = todo.pop() {
        let joined = |n: Option<Node>| {
            let mut path: Vec<&'a str> = prefix.clone();
            path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
            path
        };
        match node.kind() {
            "use_list" => {
                todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
            }
            "scoped_use_list" => {
                let path = joined(node.child_by_field_name("path"));
                todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
            }
            "use_wildcard" => leaves.push(Leaf::Glob(joined(node.named_child(0)))),
            "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                let alias = name(node, "alias", src);
                let mut path = joined(match node.kind() {
                    "use_as_clause" => node.child_by_field_name("path"),
                    _ => Some(node),
                });
                if path.last() == Some(&"self") {
                    path.pop(); // `use a::{self}` binds `a`.
                }
                if let Some(alias) = alias.or(path.last().copied()) {
                    leaves.push(Leaf::Name { alias, path });
                }
            }
            _ => {}
        }
    }
    leaves
}

// ---------------------------------------------------------------- Re-exports

/// Where a file sits in its crate, as [`RustFile`] has it.
struct Place<'a> {
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> Place<'_> {
    let own_crate = || Place {
        krate: path.to_string(),
        module: Vec::new(),
    };
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let Some(i) = comps.iter().rposition(|c| *c == "src") else {
        return own_crate();
    };
    let (krate, module) = comps.split_at(i + 1);
    let mut module = module.to_vec();
    if module.is_empty() || (module.len() > 1 && module.first() == Some(&"bin")) {
        return own_crate();
    }
    if let Some(last) = module.last_mut() {
        *last = last.strip_suffix(".rs").unwrap_or(last);
    }
    match module.as_slice() {
        ["lib" | "main"] => module.clear(),
        [.., "mod"] => {
            module.pop();
        }
        _ => {}
    }
    Place {
        krate: krate.join("/"),
        module,
    }
}

/// How many modules' imports one path may lead through. It also bounds the
/// recursion and ends a cycle of re-exports.
const MAX_HOPS: usize = 64;

/// Follows one path of version `v` through re-exports and globs. Every step
/// that is unclear leads nowhere: a wrong enum would be a false finding.
/// A module is given as a [`Home`]: a file, and the inline modules in it.
struct Follow<'n, 'a> {
    merge: &'n Merge<'n, 'n, 'a>,
    v: usize,
    /// What each file of the merge binds in version `v`.
    all: &'n [Imports<'a>],
    /// The modules looked into so far, up to [`MAX_HOPS`].
    hops: usize,
}

impl<'a> Follow<'_, 'a> {
    /// The enum that `path`, written at a match in module `at`, leads to.
    fn path(&mut self, path: &[&'a str], at: &Home<'a>) -> Option<&'a str> {
        let [name] = path else {
            return self.through_modules(path, at);
        };
        let names = self.all.get(at.file)?;
        // Something in a function may shadow the name.
        let local = |u: &Use| u.scope.is_none() && u.alias == *name;
        if names.local_glob || names.uses.iter().any(local) {
            return None;
        }
        self.bound(name, at, &[])
    }

    /// [`path`](Self::path) for a path through modules (`crate::m::E`).
    fn through_modules(&mut self, path: &[&'a str], at: &Home<'a>) -> Option<&'a str> {
        let (name, mods) = path.split_last()?;
        let module = self.module_of(mods, at)?;
        self.bound(name, &self.home(&module, at)?, &[])
    }

    /// The full path of the module that `path`, written in `at`, leads to.
    fn module_of(&self, path: &[&'a str], at: &Home<'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = path.split_first()?;
        let mut module = self.merge.full(at)?;
        match *first {
            "crate" => {
                // A file outside `src` may be any module of its crate.
                let path = self.merge.resolver.files.get(at.file)?.path?;
                if self.merge.places.get(at.file)?.krate == path {
                    return None;
                }
                module.clear();
            }
            "self" => {}
            "super" => {
                module.pop()?;
            }
            child => {
                if !self.all.get(at.file)?.declares(&at.scope, child) {
                    return None; // Another crate, or an import.
                }
                module.push(child);
            }
        }
        for seg in rest {
            match *seg {
                "super" => {
                    module.pop()?;
                }
                seg => module.push(seg),
            }
        }
        Some(module)
    }

    /// The one place that holds `module` of the crate of `at`: the file of
    /// `at` if it can.
    fn home(&self, module: &[&'a str], at: &Home<'a>) -> Option<Home<'a>> {
        let places = &self.merge.places;
        let holds = |file: usize| {
            let scope = module.strip_prefix(places.get(file)?.module.as_slice())?;
            let scope = self
                .all
                .get(file)?
                .has_module(scope)
                .then(|| scope.to_vec())?;
            Some(Home { file, scope })
        };
        if let Some(home) = holds(at.file) {
            return Some(home);
        }
        if self.merge.moved {
            return None;
        }
        let from = places.get(at.file)?;
        let mut homes = self
            .merge
            .resolver
            .files
            .iter()
            .zip(places)
            .enumerate()
            .filter(|(_, (f, p))| p.krate == from.krate && !f.src[self.v].is_empty())
            .filter_map(|(file, _)| holds(file));
        let home = homes.next()?;
        if homes.next().is_some() {
            return None;
        }
        // `lib.rs` and `main.rs` are roots of two crates. The root in the
        // merge is that of `at` only if it declares the module `at` is in.
        if places.get(home.file)?.module.is_empty() {
            let top = from.module.first()?;
            if !self.all.get(home.file)?.declares(&[], top) {
                return None;
            }
        }
        Some(home)
    }

    /// The enum that `name` means in module `at`, if each module in `from`,
    /// the globs that led here, can see it.
    fn bound(&mut self, name: &str, at: &Home<'a>, from: &[Vec<&'a str>]) -> Option<&'a str> {
        self.hops += 1;
        let all = self.all;
        let names = all.get(at.file)?;
        if names.others.contains(name) || !names.has_module(&at.scope) {
            return None;
        }
        let here = self.merge.full(at)?;
        let visible = |public: bool| public || from.iter().all(|m| m.starts_with(&here));

        if let Some((found, e)) = self.merge.resolver.items.get_key_value(name) {
            let def = &e.defs[self.v];
            if def.home.file == at.file && def.home.scope == at.scope {
                return visible(def.public).then_some(*found);
            }
        }
        // Only now: a cycle of globs may use up the steps before the glob
        // that leads to the enum itself gets its turn.
        if self.hops > MAX_HOPS {
            return None;
        }

        let mut uses = names
            .uses
            .iter()
            .filter(|u| u.alias == name && u.scope.as_ref() == Some(&at.scope));
        let found = if let Some(u) = uses.next() {
            // It shadows every glob, wherever it leads.
            if uses.next().is_some() || u.cfg || !visible(u.public) {
                return None;
            }
            self.through_modules(&u.path, at)?
        } else {
            // A macro may define `name`, which shadows the globs.
            if names.macros.contains(&at.scope) {
                return None;
            }
            let importers = [from, std::slice::from_ref(&here)].concat();
            let mut found = None;
            for g in names.globs.iter().filter(|g| g.scope == at.scope) {
                if g.cfg || !visible(g.public) {
                    continue;
                }
                let home = self
                    .module_of(&g.path, at)
                    .and_then(|module| self.home(&module, at));
                let hit = home.and_then(|home| self.bound(name, &home, &importers));
                if found.is_some() && hit.is_some() && found != hit {
                    return None;
                }
                found = found.or(hit);
            }
            found?
        };
        // An enum in a function here may shadow an alias of another one.
        (found == name || !names.enum_names.contains(name)).then_some(found)
    }
}

// ---------------------------------------------------------------- Matches

/// The matches of the merge's files, and the enums their paths lead to.
struct Merge<'m, 't, 'a> {
    resolver: Resolver<'m, 't, 'a, Enum<'a>>,
    /// Where each file sits in its crate.
    places: Vec<Place<'a>>,
    /// Whether some file may be a module its path does not show.
    moved: bool,
    /// The variant of each enum that has only one in base: a `let` may name it.
    singles: Vec<&'a str>,
}

/// A match whose arms can all be read, or a `let` or parameter as a match with
/// one arm, without its syntax tree.
struct Candidate<'a> {
    kind: Kind,
    /// The variants its arms name; those in `Ok(..)` and `Err(..)` apart, as
    /// each group has to cover its enum.
    groups: Vec<Vec<Alternative<'a>>>,
    /// The paths of the `use path::*` that may bind its bare names.
    globs: Vec<Vec<&'a str>>,
    /// The inline modules around it, and whether it is in a function there.
    scope: Vec<&'a str>,
    nested: bool,
    /// What `Self` means there.
    self_type: Option<&'a str>,
}

/// What each file binds in one version, collected on first use; `None` when a
/// file can't be parsed again.
type AllImports<'a> = OnceCell<Option<Vec<Imports<'a>>>>;

impl<'m, 't, 'a> Merge<'m, 't, 'a> {
    fn new(files: &'m [RustFile<'t, 'a>], enums: &'m BTreeMap<&'a str, Enum<'a>>) -> Self {
        Merge {
            resolver: Resolver::new(files, enums),
            places: files
                .iter()
                .map(|f| place(f.path.unwrap_or_default()))
                .collect(),
            // A `#[path]` module is not where its file's path says.
            moved: files
                .iter()
                .any(|f| f.src.iter().any(|s| s.contains("#[path"))),
            singles: enums
                .values()
                .filter_map(|e| match e.defs[BASE].variants[..] {
                    [(name, _)] => Some(name),
                    _ => None,
                })
                .collect(),
        }
    }

    /// The full path of module `at` in its crate.
    fn full(&self, at: &Home<'a>) -> Option<Vec<&'a str>> {
        let module = self.places.get(at.file)?.module.as_slice();
        Some([module, at.scope.as_slice()].concat())
    }

    /// Call `bad` with the file, the enum and the covered variants of each
    /// match in version `v` that misses a variant the enum has there, once for
    /// each match and enum, and the same for each `let` and parameter. `None`
    /// when a file can't be parsed again: some match may be missed.
    fn bad_matches(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, &HashSet<&'a str>, Kind),
    ) -> Option<()> {
        let imports = AllImports::new();
        for (file, f) in self.resolver.files.iter().enumerate() {
            let src = f.src[v];
            if !src.contains("match") && !self.singles.iter().any(|n| src.contains(n)) {
                continue;
            }
            let mut names = Names::new(Target::Enum);
            let mut matches = Vec::new();
            let mut bound = HashSet::new();
            {
                // Dropped before `read`, which may parse other files again.
                let tree = f.trees[v].get()?;
                walk(&tree, |node| match node.kind() {
                    "match_expression" => matches.extend(candidate(node, src)),
                    "let_declaration" | "parameter" if !self.singles.is_empty() => {
                        matches.extend(binding(node, src, &self.singles));
                    }
                    _ => {
                        names.add(node, src);
                        add_bound(node, src, &mut bound);
                    }
                });
            }
            for m in matches {
                let mut on: Vec<(&'a str, HashSet<&'a str>)> = Vec::new();
                for arms in &m.groups {
                    // Something else may have the name of a bare variant.
                    if arms.iter().any(|a| a.bare() && bound.contains(a.variant)) {
                        continue;
                    }
                    let read = self.read(&m, arms, v, file, &names, &imports);
                    if matches!(imports.get(), Some(None)) {
                        return None;
                    }
                    let Some((name, covered)) = read else {
                        continue;
                    };
                    // `Ok(..)` and `Err(..)` on one enum: a variant counts
                    // only if both cover it.
                    match on.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, both)) => both.retain(|n| covered.contains(n)),
                        None => on.push((name, covered)),
                    }
                }
                for (name, covered) in on {
                    let Some(e) = self.resolver.items.get(name) else {
                        continue;
                    };
                    // With more variants the `let` never compiled.
                    if m.kind != Kind::Match && e.defs[BASE].variants.len() != 1 {
                        continue;
                    }
                    if e.defs[v].names().any(|n| !covered.contains(n)) {
                        bad(file, name, &covered, m.kind);
                    }
                }
            }
        }
        Some(())
    }

    /// What each file binds in version `v`, one syntax tree at a time.
    fn imports(&self, v: usize) -> Option<Vec<Imports<'a>>> {
        self.resolver
            .files
            .iter()
            .map(|f| {
                let mut names = Imports::default();
                if !f.src[v].is_empty() {
                    walk(&*f.trees[v].get()?, |node| names.add(node, f.src[v]));
                }
                Some(names)
            })
            .collect()
    }

    /// The enum that `arms`, a group of `m`, are on and the variants they
    /// cover; `None` for a group to leave out.
    fn read(
        &self,
        m: &Candidate<'a>,
        arms: &[Alternative<'a>],
        v: usize,
        file: usize,
        names: &Names<'a>,
        imports: &AllImports<'a>,
    ) -> Option<(&'a str, HashSet<&'a str>)> {
        // Most matches are on other enums: don't follow their paths.
        let fits = self.resolver.items.values().any(|e| {
            let has = |a: &Alternative| e.defs[v].names().any(|n| n == a.variant);
            arms.iter().all(has)
        });
        if !fits {
            return None;
        }
        let home = Home {
            file,
            scope: m.scope.clone(),
        };
        let at = At {
            v,
            file,
            names,
            scope: m.scope.clone(),
            nested: m.nested,
        };
        let follow = |path: &[&'a str]| {
            let all = imports.get_or_init(|| self.imports(v)).as_deref()?;
            let mut follow = Follow {
                merge: self,
                v,
                all,
                hops: 0,
            };
            follow.path(path, &home)
        };
        let lead = |path: &[&'a str]| self.resolver.resolve(path, &at).or_else(|| follow(path));
        let mut on = None;
        let mut last = "";
        let mut covered = HashSet::new();
        for arm in arms {
            if on.is_none() || arm.path != last {
                let name = match arm.path {
                    "" => {
                        // A name that two globs bind does not compile, so one
                        // that leads nowhere can be skipped.
                        let mut enums = m.globs.iter().filter_map(|g| lead(g));
                        let name = enums.next()?;
                        enums.all(|n| n == name).then_some(name)?
                    }
                    "Self" => lead(&segments(m.self_type?))?,
                    path => lead(&segments(path))?,
                };
                if on.is_some_and(|n| n != name) {
                    return None;
                }
                on = Some(name);
                last = arm.path;
            }
            let def = &self.resolver.items.get(on?)?.defs[v];
            if !def.names().any(|n| n == arm.variant) {
                return None; // An associated constant, say.
            }
            if !arm.guarded {
                covered.insert(arm.variant);
            }
        }
        Some((on?, covered))
    }
}

/// Add the name of `node`, an item or import, that a bare variant in a pattern
/// may mean instead.
fn add_bound<'a>(node: Node, src: &'a str, out: &mut HashSet<&'a str>) {
    match node.kind() {
        "const_item"
        | "static_item"
        | "function_item"
        | "function_signature_item"
        | "struct_item"
        | "union_item"
        | "enum_item"
        | "type_item"
        | "trait_item"
        | "mod_item"
        | "const_parameter"
        | "type_parameter" => out.extend(name(node, "name", src)),
        "extern_crate_declaration" => {
            out.extend(name(node, "name", src));
            out.extend(name(node, "alias", src));
        }
        "use_declaration" => {
            let arg = node.child_by_field_name("argument");
            let leaves = arg.map(|arg| use_leaves(arg, src)).unwrap_or_default();
            out.extend(leaves.into_iter().filter_map(|leaf| match leaf {
                Leaf::Name { alias, .. } => Some(alias),
                Leaf::Glob(_) => None,
            }));
        }
        _ => {}
    }
}

/// Read a `match_expression`; `None` for one to leave out.
fn candidate<'a>(node: Node, src: &'a str) -> Option<Candidate<'a>> {
    let mut arms = Arms::default();
    for arm in children(node.child_by_field_name("body")?) {
        match arm.kind() {
            "{" | "}" => {}
            "match_arm" => read_arm(arm, src, &mut arms)?,
            _ => return None,
        }
    }
    placed(node, src, Kind::Match, arms.groups()?)
}

/// Read a `let_declaration` or `parameter` whose pattern is one of the variants
/// `singles` with any fields; `None` for one to leave out.
fn binding<'a>(node: Node, src: &'a str, singles: &[&str]) -> Option<Candidate<'a>> {
    let kind = if node.kind() == "let_declaration" {
        // `let .. else` may fail to match.
        if node.child_by_field_name("alternative").is_some() {
            return None;
        }
        node.child_by_field_name("value")?;
        Kind::Let
    } else {
        let list = node.parent()?;
        let of_function = || {
            list.kind() == "parameters"
                && list.parent().is_some_and(|p| p.kind() == "function_item")
        };
        if list.kind() != "closure_parameters" && !of_function() {
            return None;
        }
        Kind::Param
    };
    let mut p = node.child_by_field_name("pattern")?;
    let variant = loop {
        if p.kind() == "or_pattern" {
            return None;
        }
        match read_pattern(p, src, false)? {
            Pattern::Of(inner) => p = inner.into_iter().next()?,
            Pattern::Variant(a) => break a,
            Pattern::Nothing => return None,
        }
    };
    if !singles.contains(&variant.variant) || !takes_all(p, src) || has_cfg(node, src) {
        return None;
    }
    placed(node, src, kind, vec![vec![variant]])
}

/// Whether `variant`, the pattern of an enum variant, takes any value of its
/// fields: they are bindings, `_` or `..`.
fn takes_all(variant: Node, src: &str) -> bool {
    if variant.kind() == "scoped_identifier" || variant.kind() == "identifier" {
        return true;
    }
    // The first child is the variant's path.
    let mut todo: Vec<Node> = children(variant).into_iter().skip(1).collect();
    while let Some(n) = todo.pop() {
        match n.kind() {
            "mutable_specifier"
            | "remaining_field_pattern"
            | "field_identifier"
            | "shorthand_field_identifier" => {}
            // Any other name is a constant or a variant.
            "identifier"
                if text(n, src).is_some_and(|t| {
                    !t.trim_start_matches("r#").starts_with(char::is_uppercase)
                }) => {}
            "mut_pattern" | "ref_pattern" | "reference_pattern" | "captured_pattern"
            | "tuple_pattern" | "field_pattern" => todo.extend(children(n)),
            _ if !n.is_named() => {} // Punctuation and `_`.
            _ => return false,
        }
    }
    true
}

/// The candidate `node` with these variants, and what their paths mean there.
fn placed<'a>(
    node: Node,
    src: &'a str,
    kind: Kind,
    groups: Vec<Vec<Alternative<'a>>>,
) -> Option<Candidate<'a>> {
    let has = |test: fn(&Alternative) -> bool| groups.iter().flatten().any(test);
    let globs = match has(|a| a.bare()) {
        true => globs_around(node, src)?,
        false => Vec::new(),
    };
    let of_self = has(|a| a.path == "Self");
    let (scope, nested) = scope(node, src)?;
    Some(Candidate {
        kind,
        groups,
        globs,
        scope,
        nested,
        self_type: of_self.then(|| self_type(node, src)).flatten(),
    })
}

/// The paths of the glob imports in the innermost block or module around
/// `node` that has one. `None` without one, or when a `#[cfg]` or a macro call
/// makes it unclear what a bare name means.
fn globs_around<'a>(node: Node, src: &'a str) -> Option<Vec<Vec<&'a str>>> {
    let mut parent = node.parent();
    while let Some(n) = parent {
        parent = n.parent();
        let module = match n.kind() {
            "block" => false,
            "source_file" => true,
            "declaration_list" if parent.is_some_and(|p| p.kind() == "mod_item") => true,
            _ => continue,
        };
        let mut globs = Vec::new();
        for item in children(n) {
            match item.kind() {
                "macro_invocation" => return None,
                "expression_statement"
                    if children(item)
                        .first()
                        .is_some_and(|e| e.kind() == "macro_invocation") =>
                {
                    return None;
                }
                "use_declaration" => {
                    let before = globs.len();
                    let leaves = use_leaves(item.child_by_field_name("argument")?, src);
                    globs.extend(leaves.into_iter().filter_map(|leaf| match leaf {
                        Leaf::Glob(path) => Some(path),
                        Leaf::Name { .. } => None,
                    }));
                    if globs.len() > before && has_cfg(item, src) {
                        return None;
                    }
                }
                _ => {}
            }
        }
        if !globs.is_empty() {
            globs.retain(|path| of_variants(path));
            return Some(globs);
        }
        if module {
            return None;
        }
    }
    None
}

/// The type of the `impl` around `node`, as written, without its generics.
fn self_type<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let mut parent = node.parent();
    while let Some(n) = parent {
        if n.kind() == "impl_item" {
            let ty = n.child_by_field_name("type")?;
            let ty = match ty.kind() {
                "generic_type" => ty.child_by_field_name("type")?,
                _ => ty,
            };
            return (ty.kind() == "type_identifier")
                .then(|| text(ty, src))
                .flatten();
        }
        parent = n.parent();
    }
    None
}

/// One `E::A` of an arm's pattern.
struct Alternative<'a> {
    /// The enum as written (`E`, `Self`, `crate::m::E`); empty for a bare name.
    path: &'a str,
    variant: &'a str,
    /// The arm has an `if`, so it covers nothing.
    guarded: bool,
}

impl Alternative<'_> {
    fn bare(&self) -> bool {
        self.path.is_empty()
    }
}

/// What the arms of a match name.
#[derive(Default)]
struct Arms<'a> {
    /// Outside a wrapper.
    plain: Vec<Alternative<'a>>,
    some: Wrapped<'a>,
    ok: Wrapped<'a>,
    err: Wrapped<'a>,
}

/// The arms of a match in one wrapper, `Some(..)`, `Ok(..)` or `Err(..)`.
#[derive(Default)]
struct Wrapped<'a> {
    arms: Vec<Alternative<'a>>,
    /// An arm takes any value or can't be read.
    closed: bool,
    seen: bool,
    /// An arm without a guard has it.
    present: bool,
}

#[derive(Clone, Copy)]
enum Wrapper {
    Some,
    Ok,
    Err,
}

impl<'a> Arms<'a> {
    fn wrapped(&mut self, wrapper: Wrapper) -> &mut Wrapped<'a> {
        match wrapper {
            Wrapper::Some => &mut self.some,
            Wrapper::Ok => &mut self.ok,
            Wrapper::Err => &mut self.err,
        }
    }

    /// The variants that have to cover their enum together; `None` when no
    /// group is left.
    fn groups(self) -> Option<Vec<Vec<Alternative<'a>>>> {
        let Arms {
            plain,
            some,
            ok,
            err,
        } = self;
        let groups: Vec<_> = if some.seen || ok.seen || err.seen {
            if !plain.iter().all(|a| a.bare() && a.variant == "None") {
                return None;
            }
            let none = plain.iter().any(|a| !a.guarded);
            let (has_ok, has_err) = (ok.present, err.present);
            [(some, none), (ok, has_err), (err, has_ok)]
                .into_iter()
                .filter(|(w, counterpart)| *counterpart && !w.closed)
                .map(|(w, _)| w.arms)
                .filter(|arms| !arms.is_empty())
                .collect()
        } else if plain.is_empty() {
            Vec::new()
        } else {
            vec![plain]
        };
        (!groups.is_empty()).then_some(groups)
    }
}

/// Add what an arm names to `out`. `None` when it is a catch-all or can't be
/// read; in a wrapper, that only closes the wrapper.
fn read_arm<'a>(arm: Node, src: &'a str, out: &mut Arms<'a>) -> Option<()> {
    let first = children(arm).into_iter().next()?;
    if first.kind() != "match_pattern" {
        return None; // An attribute.
    }
    let guarded = first.child_by_field_name("condition").is_some();
    let mut todo = vec![(children(first).into_iter().next()?, None)];
    while let Some((p, within)) = todo.pop() {
        if let (None, Some(wrapper)) = (within, wrapper(p, src)) {
            let wrapped = out.wrapped(wrapper);
            wrapped.seen = true;
            wrapped.present |= !guarded;
            match children(p)[..] {
                [_, _, inner, _] => todo.push((inner, Some(wrapper))),
                _ => wrapped.closed = true,
            }
            continue;
        }
        match (read_pattern(p, src, guarded), within) {
            (Some(Pattern::Of(inner)), _) => {
                todo.extend(inner.into_iter().map(|p| (p, within)));
            }
            (Some(Pattern::Nothing), _) => {}
            (Some(Pattern::Variant(a)), None) => out.plain.push(a),
            (Some(Pattern::Variant(a)), Some(w)) if !a.bare() => out.wrapped(w).arms.push(a),
            (_, Some(w)) => out.wrapped(w).closed = true,
            (None, None) => return None,
        }
    }
    Some(())
}

/// The wrapper that `p` is a pattern of.
fn wrapper(p: Node, src: &str) -> Option<Wrapper> {
    if p.kind() != "tuple_struct_pattern" {
        return None;
    }
    match field_text(p, "type", src)? {
        "Some" => Some(Wrapper::Some),
        "Ok" => Some(Wrapper::Ok),
        "Err" => Some(Wrapper::Err),
        _ => None,
    }
}

/// One step into a pattern.
enum Pattern<'t, 'a> {
    /// Any of these.
    Of(Vec<Node<'t>>),
    Variant(Alternative<'a>),
    /// A name or `_` under a guard: it covers nothing.
    Nothing,
}

/// `None` for a catch-all, or a pattern that can't be read.
fn read_pattern<'t, 'a>(p: Node<'t>, src: &'a str, guarded: bool) -> Option<Pattern<'t, 'a>> {
    // Subpatterns don't matter: they only narrow the variant.
    let variant = match p.kind() {
        "scoped_identifier" => p,
        "tuple_struct_pattern" | "struct_pattern" => p.child_by_field_name("type")?,
        "or_pattern" => {
            let any = children(p).into_iter().filter(|n| n.kind() != "|");
            return Some(Pattern::Of(any.collect()));
        }
        "reference_pattern" | "captured_pattern" => {
            return Some(Pattern::Of(vec![children(p).pop()?]));
        }
        "tuple_pattern" => {
            // Only parentheses: a one-element tuple has a comma.
            let [_, inner, _] = children(p)[..] else {
                return None;
            };
            return Some(Pattern::Of(vec![inner]));
        }
        "_" | "identifier" | "ref_pattern" | "mut_pattern" if guarded => {
            return Some(Pattern::Nothing);
        }
        "identifier" => p,
        _ => return None,
    };
    let (path, variant) = match variant.kind() {
        "scoped_identifier" | "scoped_type_identifier" => (
            field_text(variant, "path", src)?,
            name(variant, "name", src)?,
        ),
        "identifier" | "type_identifier" => {
            let name = text(variant, src)?;
            let name = name.strip_prefix("r#").unwrap_or(name);
            // Any other name is a binding: a catch-all.
            ("", name.starts_with(char::is_uppercase).then_some(name)?)
        }
        _ => return None,
    };
    Some(Pattern::Variant(Alternative {
        path,
        variant,
        guarded,
    }))
}
