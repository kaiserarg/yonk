//! Part of check 5, [`FindingKind::MissingField`]: one side adds a variant to
//! a Rust enum, the other adds a `match` that lists the old variants and has
//! no catch-all arm. Git merges this cleanly, but the result does not compile
//! (`E0004`, non-exhaustive patterns).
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
//! out: a match with a catch-all, a macro, a tuple, a `#[cfg]` or a bare name
//! (a binding, or a variant after `use E::*`); an enum name defined twice, or
//! with `#[cfg]` variants; an added variant that looks uninhabited (a match
//! may omit it); and an enum path that does not lead to the enum.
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
//! added a variant: one walk of each file with the word `match`, in the merged
//! text first and in the other versions only if a match there is bad. A version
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
    let mut broken: BTreeMap<(&str, usize), [usize; 2]> = BTreeMap::new();
    let read = merge.bad_matches(MERGED, |file, name, covered| {
        let Some(e) = enums.get(name) else { return };
        let mut missing = e.defs[MERGED].names().filter(|n| !covered.contains(n));
        let Some(first) = missing.next() else { return };
        let Some(side) = e.added.iter().position(|a| a.contains(first)) else {
            return;
        };
        if missing.all(|n| e.added[side].contains(n))
            && e.defs[BASE].names().all(|n| covered.contains(n))
        {
            broken.entry((name, file)).or_default()[side] += 1;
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
        let read = merge.bad_matches(v, |_, name, _| broken.retain(|(n, _), _| *n != name));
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
            .filter(|((_, count), _)| *count > 0)
            .map(|((side, count), added)| (side, message(name, side, added, count)))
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

fn message(name: &str, side: MergeSide, added: &BTreeSet<&str>, count: usize) -> String {
    let names: Vec<String> = added.iter().map(|n| format!("`{n}`")).collect();
    let (variants, it) = match names.len() {
        1 => ("variant", "it"),
        _ => ("variants", "every one of them"),
    };
    let (matches, cover) = match count {
        1 => ("match", "doesn't"),
        _ => ("matches", "don't"),
    };
    format!(
        "`{name}` gained {variants} {} in {}, but {count} {matches} from {} {cover} cover {it}",
        names.join(", "),
        side.name(),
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
                "use_wildcard" => {
                    let path = joined(node.named_child(0));
                    match &scope {
                        Some(s) => self.globs.push(Glob {
                            path,
                            scope: s.clone(),
                            public,
                            cfg,
                        }),
                        // `use E::*` only brings in variants.
                        None => {
                            self.local_glob |= !path
                                .last()
                                .is_some_and(|l| l.starts_with(char::is_uppercase));
                        }
                    }
                }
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
                        self.uses.push(Use {
                            alias,
                            path,
                            scope: scope.clone(),
                            public,
                            cfg,
                        });
                    }
                }
                _ => {}
            }
        }
    }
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
}

/// A match whose arms can all be read, without its syntax tree.
struct Candidate<'a> {
    arms: Vec<Alternative<'a>>,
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
        }
    }

    /// The full path of module `at` in its crate.
    fn full(&self, at: &Home<'a>) -> Option<Vec<&'a str>> {
        let module = self.places.get(at.file)?.module.as_slice();
        Some([module, at.scope.as_slice()].concat())
    }

    /// Call `bad` with the file, the enum and the covered variants of each
    /// match in version `v` that misses a variant the enum has there. `None`
    /// when a file can't be parsed again: some match may be missed.
    fn bad_matches(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, &HashSet<&'a str>),
    ) -> Option<()> {
        let imports = AllImports::new();
        for (file, f) in self.resolver.files.iter().enumerate() {
            let src = f.src[v];
            if !src.contains("match") {
                continue;
            }
            let mut names = Names::new(Target::Enum);
            let mut matches = Vec::new();
            {
                // Dropped before `read`, which may parse other files again.
                let tree = f.trees[v].get()?;
                walk(&tree, |node| match node.kind() {
                    "match_expression" => matches.extend(candidate(node, src)),
                    _ => names.add(node, src),
                });
            }
            for m in matches {
                let read = self.read(m, v, file, &names, &imports);
                if matches!(imports.get(), Some(None)) {
                    return None;
                }
                let Some((name, covered)) = read else {
                    continue;
                };
                let all = self.resolver.items.get(name).map(|e| &e.defs[v]);
                if all.is_some_and(|d| d.names().any(|n| !covered.contains(n))) {
                    bad(file, name, &covered);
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

    /// The enum a match is on and the variants its arms cover; `None` for a
    /// match to leave out.
    fn read(
        &self,
        m: Candidate<'a>,
        v: usize,
        file: usize,
        names: &Names<'a>,
        imports: &AllImports<'a>,
    ) -> Option<(&'a str, HashSet<&'a str>)> {
        // Most matches are on other enums: don't follow their paths.
        let fits = self.resolver.items.values().any(|e| {
            let has = |a: &Alternative| e.defs[v].names().any(|n| n == a.variant);
            m.arms.iter().all(has)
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
            scope: m.scope,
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
        let mut on = None;
        let mut last = "";
        let mut covered = HashSet::new();
        for arm in m.arms {
            if on.is_none() || arm.path != last {
                let path = segments(match arm.path {
                    "Self" => m.self_type?,
                    path => path,
                });
                let name = self
                    .resolver
                    .resolve(&path, &at)
                    .or_else(|| follow(&path))?;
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

/// Read a `match_expression`; `None` for one to leave out.
fn candidate<'a>(node: Node, src: &'a str) -> Option<Candidate<'a>> {
    let mut arms = Vec::new();
    for arm in children(node.child_by_field_name("body")?) {
        match arm.kind() {
            "{" | "}" => {}
            "match_arm" => read_arm(arm, src, &mut arms)?,
            _ => return None,
        }
    }
    if arms.is_empty() {
        return None;
    }
    let (scope, nested) = scope(node, src)?;
    let of_self = arms.iter().any(|a| a.path == "Self");
    Some(Candidate {
        arms,
        scope,
        nested,
        self_type: of_self.then(|| self_type(node, src)).flatten(),
    })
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
    /// The enum as written (`E`, `Self`, `crate::m::E`).
    path: &'a str,
    variant: &'a str,
    /// The arm has an `if`, so it covers nothing.
    guarded: bool,
}

/// Add what an arm names to `out`. `None` when it is a catch-all or can't be
/// read.
fn read_arm<'a>(arm: Node, src: &'a str, out: &mut Vec<Alternative<'a>>) -> Option<()> {
    let first = children(arm).into_iter().next()?;
    if first.kind() != "match_pattern" {
        return None; // An attribute.
    }
    let guarded = first.child_by_field_name("condition").is_some();
    let mut todo = vec![children(first).into_iter().next()?];
    while let Some(p) = todo.pop() {
        // Subpatterns don't matter: they only narrow the variant.
        let variant = match p.kind() {
            "scoped_identifier" => p,
            "tuple_struct_pattern" | "struct_pattern" => p
                .child_by_field_name("type")
                .filter(|t| matches!(t.kind(), "scoped_identifier" | "scoped_type_identifier"))?,
            "or_pattern" => {
                todo.extend(children(p).into_iter().filter(|n| n.kind() != "|"));
                continue;
            }
            "reference_pattern" | "captured_pattern" => {
                todo.push(children(p).pop()?);
                continue;
            }
            "tuple_pattern" => {
                // Only parentheses: a one-element tuple has a comma.
                let [_, inner, _] = children(p)[..] else {
                    return None;
                };
                todo.push(inner);
                continue;
            }
            "_" | "identifier" | "ref_pattern" | "mut_pattern" if guarded => continue,
            _ => return None,
        };
        out.push(Alternative {
            path: field_text(variant, "path", src)?,
            variant: name(variant, "name", src)?,
            guarded,
        });
    }
    Some(())
}
