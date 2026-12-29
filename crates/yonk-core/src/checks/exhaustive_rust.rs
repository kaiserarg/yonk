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
//! out: a match with a catch-all, a macro or a `#[cfg]`; an enum name defined
//! twice, or with `#[cfg]` variants; an added variant that looks uninhabited (a
//! match may omit it); and an enum path that does not lead to the enum.
//!
//! The arms `(E::A, _)` are read as `E::A` when every arm has the enum in the
//! same place of a tuple of the same length, and `_` in every other place. Any
//! other tuple is left out.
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
//! of their own, one for each wrapper, and so are those in nested wrappers
//! (`Ok(Some(E::A))`). A wrapper with an arm that takes any value (`Some(_)`)
//! or can't be read is left out. The whole match is left out when the
//! counterpart of a wrapper (`None` for `Some`, `Err` for `Ok`) has no arm at
//! the same depth: that match was broken before the merge.
//!
//! # Bare variants
//!
//! `A`, also in a wrapper or a tuple, is a variant of `E` when the innermost
//! block or module around the match that imports the name has `use E::A` or
//! `use E::{A, B}`, and `E` has that variant. Without a wrapper, it also is one
//! after `use E::*`, in the innermost block or module that has a glob import;
//! an import of the name further out does not count then.
//!
//! The match is left out when something else may bind the name: an item or
//! another import of that name anywhere in the file, a `#[cfg]` import or glob,
//! or a macro call as a statement or item, at that level or nearer the match.
//!
//! # Macros
//!
//! A `match` in the arguments of a standard macro that takes plain values
//! ([`VALUE_MACROS`]: `println!`, `format!`, `assert!`, `vec!`, ..) is read
//! too, also in such a macro inside another. The parser gives the arguments as
//! tokens, so the text of each `match`, up to the end of its `{..}`, is parsed
//! on its own; its paths and bare names mean what they do at the macro.
//!
//! All matches of a macro are left out when its name may not be the standard
//! one (a `macro_rules!` of that name anywhere in the merge, or an import of it
//! from another crate or module in the file), and when its arguments hold an
//! item, an attribute, a `$`, or a statement that calls another macro: these
//! may change what a name means.
//!
//! # Still missed
//!
//! `Some(A)` after `use E::*`, `use E::A as X`, a name imported twice in the
//! file (in two functions, say), `Option::Some(..)`, wrappers nested more than
//! [`MAX_DEPTH`] deep, a tuple with a wrapper or with any other pattern beside
//! the enum (`(Some(E::A), _)`, `(E::A, true)`, `(E::A, ..)`), a tuple in a
//! wrapper, an enum or a variant with a lower-case name after a glob, a
//! shadowed name, and a bare name with a macro call (even `println!(..);`)
//! beside the import or nearer the match.
//!
//! Of the patterns that have to match: those of a `for` and of a closure
//! parameter without a type, a variant in a tuple, an or-pattern or a wrapper
//! (`let (E::A(x), y) = ..`, `let Ok(E::A(x)) = ..`), a variant with a nested
//! struct or enum pattern in it, and a `let` without a value.
//!
//! With macros: a match in any other macro (`matches!`, `log::info!`), in a
//! `macro_rules!` body, or in a standard macro called by its path inside
//! another; a `let` or parameter in any macro; a match on a value with a
//! `{..}` in it, or in the arms of more than [`MAX_DEPTH`] others; and bare
//! variants in a macro that is a statement (`println!(..);`) of a block between
//! the match and the import, or beside the import. A standard name that a glob
//! import, `#[macro_use]` or a file outside the merge redefines is not noticed.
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
//! takes one more walk of every file to collect its imports. Each `match` in a
//! macro that has the name of a variant of such an enum is parsed once more.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{
    mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::parse::parse_with_tree;
use crate::Language;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// The standard macros whose arguments are plain values, as in
/// `generics_rust.rs`.
const VALUE_MACROS: &[&str] = &[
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

/// The crates that [`VALUE_MACROS`] come from.
const STANDARD: &[&str] = &["alloc", "core", "std"];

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
    let merge = Merge::new(&files, &enums, opaque);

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
    /// The name of every `macro_rules!` in any version of any file.
    redefined: HashSet<&'m str>,
}

/// A match whose arms can all be read, or a `let` or parameter as a match with
/// one arm, without its syntax tree.
struct Candidate<'a> {
    kind: Kind,
    /// The variants its arms name; those in `Ok(..)` and `Err(..)` apart, as
    /// each group has to cover its enum.
    groups: Vec<Group<'a>>,
    /// The inline modules around it, and whether it is in a function there.
    scope: Vec<&'a str>,
    nested: bool,
    /// What `Self` means there.
    self_type: Option<&'a str>,
}

/// Variants that have to cover their enum together.
struct Group<'a> {
    arms: Vec<Alternative<'a>>,
    /// They are in a wrapper.
    wrapped: bool,
    /// What may bind the bare names among them.
    bare: BareNames<'a>,
}

/// The imports that may bind some bare names.
#[derive(Default)]
struct BareNames<'a> {
    /// Each name a `use path::name` binds, and that `path`.
    named: Vec<(&'a str, Vec<&'a str>)>,
    /// The paths of the `use path::*` that may bind the other names.
    globs: Vec<Vec<&'a str>>,
}

impl<'a> BareNames<'a> {
    /// The path of the `use` that binds `name`.
    fn path_of(&self, name: &str) -> Option<&[&'a str]> {
        let (_, path) = self.named.iter().find(|(n, _)| *n == name)?;
        Some(path)
    }
}

/// What a file binds that a bare variant in a pattern may mean instead.
#[derive(Default)]
struct Bound<'a> {
    items: HashSet<&'a str>,
    /// How many imports bind each name.
    imports: HashMap<&'a str, usize>,
    /// The names imported from outside the standard library, or renamed.
    macros: HashSet<&'a str>,
}

impl<'a> Bound<'a> {
    /// Whether a bare name of `group` may be something else than a variant
    /// from the imports the group goes by.
    fn shadows(&self, group: &Group) -> bool {
        group.arms.iter().filter(|a| a.bare()).any(|a| {
            // Its own import counts once.
            let own = usize::from(group.bare.path_of(a.variant).is_some());
            self.items.contains(a.variant) || self.imports.get(a.variant).is_some_and(|n| *n > own)
        })
    }

    /// Add the name of `node`, an item or import.
    fn add(&mut self, node: Node, src: &'a str) {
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
            | "type_parameter" => self.items.extend(name(node, "name", src)),
            "extern_crate_declaration" => {
                self.items.extend(name(node, "name", src));
                self.items.extend(name(node, "alias", src));
            }
            "use_declaration" => {
                let arg = node.child_by_field_name("argument");
                for leaf in arg.map(|arg| use_leaves(arg, src)).unwrap_or_default() {
                    if let Leaf::Name { alias, path } = leaf {
                        *self.imports.entry(alias).or_default() += 1;
                        let standard = path.first().is_some_and(|c| STANDARD.contains(c));
                        if !standard || path.last() != Some(&alias) {
                            self.macros.insert(alias);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// What each file binds in one version, collected on first use; `None` when a
/// file can't be parsed again.
type AllImports<'a> = OnceCell<Option<Vec<Imports<'a>>>>;

impl<'m, 't, 'a> Merge<'m, 't, 'a> {
    fn new(
        files: &'m [RustFile<'t, 'a>],
        enums: &'m BTreeMap<&'a str, Enum<'a>>,
        opaque: &[&'m str],
    ) -> Self {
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
            redefined: files
                .iter()
                .flat_map(|f| f.src.iter().copied())
                .chain(opaque.iter().copied())
                .flat_map(macro_rules)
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
            let mut bound = Bound::default();
            let mut macros = Vec::new();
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
                        bound.add(node, src);
                        if node.kind() == "macro_invocation" {
                            macros.extend(value_macro(node, src));
                        }
                    }
                });
                let plain = |name: &str| {
                    VALUE_MACROS.contains(&name)
                        && !self.redefined.contains(name)
                        && !bound.macros.contains(name)
                };
                for (tokens, name) in macros {
                    if !plain(name) {
                        continue;
                    }
                    for m in macro_matches(tokens, plain, src).unwrap_or_default() {
                        let groups = self.groups_of(m, v);
                        matches.extend(groups.and_then(|g| placed(tokens, src, Kind::Match, g)));
                    }
                }
            }
            for m in matches {
                let mut on: Vec<(&'a str, HashSet<&'a str>)> = Vec::new();
                for group in &m.groups {
                    if bound.shadows(group) {
                        continue;
                    }
                    let read = self.read(&m, group, v, file, &names, &imports);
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

    /// Read the text of a `match`; `None` for one to leave out, and for one
    /// without the name of a variant that some enum here has in version `v`.
    fn groups_of(&self, text: &'a str, v: usize) -> Option<Vec<Group<'a>>> {
        let mut enums = self.resolver.items.values();
        if !enums.any(|e| e.defs[v].names().any(|n| mentions(text, n))) {
            return None;
        }
        let parsed = parse_with_tree(Language::from_name("rust")?, text).ok()?;
        let [statement] = children(parsed.tree.root_node())[..] else {
            return None;
        };
        let [node] = children(statement)[..] else {
            return None;
        };
        (node.kind() == "match_expression" && node.byte_range() == (0..text.len()))
            .then(|| match_groups(node, text))
            .flatten()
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

    /// The enum that `group`, one of `m`, is on and the variants it covers;
    /// `None` for a group to leave out.
    fn read(
        &self,
        m: &Candidate<'a>,
        group: &Group<'a>,
        v: usize,
        file: usize,
        names: &Names<'a>,
        imports: &AllImports<'a>,
    ) -> Option<(&'a str, HashSet<&'a str>)> {
        // Most matches are on other enums: don't follow their paths.
        let fits = self.resolver.items.values().any(|e| {
            let has = |a: &Alternative| e.defs[v].names().any(|n| n == a.variant);
            group.arms.iter().all(has)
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
        let mut last = ("", None);
        let mut covered = HashSet::new();
        for arm in &group.arms {
            let import = match arm.bare() {
                true => group.bare.path_of(arm.variant),
                false => None,
            };
            // Two bare names may come from two enums.
            let from = (arm.path, import);
            if on.is_none() || from != last {
                let name = match from {
                    (_, Some(path)) => lead(path)?,
                    ("", None) => {
                        // A name that two globs bind does not compile, so one
                        // that leads nowhere can be skipped.
                        let mut enums = group.bare.globs.iter().filter_map(|g| lead(g));
                        let name = enums.next()?;
                        enums.all(|n| n == name).then_some(name)?
                    }
                    ("Self", None) => lead(&segments(m.self_type?))?,
                    (path, None) => lead(&segments(path))?,
                };
                if on.is_some_and(|n| n != name) {
                    return None;
                }
                on = Some(name);
                last = from;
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
    placed(node, src, Kind::Match, match_groups(node, src)?)
}

/// What the arms of a `match_expression` name; `None` for one to leave out.
fn match_groups<'a>(node: Node, src: &'a str) -> Option<Vec<Group<'a>>> {
    let mut arms = Arms::default();
    let mut position = None;
    for arm in children(node.child_by_field_name("body")?) {
        match arm.kind() {
            "{" | "}" => {}
            "match_arm" => read_arm(arm, src, &mut position, &mut arms)?,
            _ => return None,
        }
    }
    let mut groups = Vec::new();
    arms.groups(false, &mut groups)?;
    Some(groups)
}

/// The names of the `macro_rules!` in `src`, by a look at the text alone.
fn macro_rules(src: &str) -> impl Iterator<Item = &str> {
    src.split("macro_rules").skip(1).filter_map(|rest| {
        let name = rest.trim_start().strip_prefix('!')?.trim_start();
        let name = name.strip_prefix("r#").unwrap_or(name);
        name.split(|c: char| !c.is_alphanumeric() && c != '_')
            .next()
            .filter(|n| !n.is_empty())
    })
}

/// The arguments and the name of the macro that `call` runs, if they have a
/// `match` and its path may lead to the standard library: `println` or
/// `std::println`.
fn value_macro<'t, 'a>(call: Node<'t>, src: &'a str) -> Option<(Node<'t>, &'a str)> {
    let path = segments(field_text(call, "macro", src)?);
    let (name, before) = path.split_last()?;
    if before.first().is_some_and(|c| !STANDARD.contains(c)) {
        return None;
    }
    let tokens = children(call)
        .into_iter()
        .find(|n| n.kind() == "token_tree")?;
    text(tokens, src)?
        .contains("match")
        .then_some((tokens, *name))
}

/// The text of each `match` in `tree`, the arguments of a macro that takes
/// plain values; `plain` says so of a macro called in them. `None` when
/// something there may give a name another meaning.
fn macro_matches<'a>(
    tree: Node,
    plain: impl Fn(&str) -> bool,
    src: &'a str,
) -> Option<Vec<&'a str>> {
    let mut out = Vec::new();
    // Groups to read, and how many matches each is in the arms of.
    let mut todo = vec![(tree, 0)];
    while let Some((group, depth)) = todo.pop() {
        let tokens = children(group);
        let kind = |i: usize| tokens.get(i).map(Node::kind);
        // The last `match` without its arms so far.
        let mut open: Option<usize> = None;
        for (i, &token) in tokens.iter().enumerate() {
            match token.kind() {
                "match" => open = Some(token.start_byte()),
                "token_tree" => {
                    let called = i.checked_sub(2).filter(|&m| {
                        kind(i - 1) == Some("!")
                            && matches!(
                                kind(m),
                                Some("identifier" | "primitive_type" | "default" | "gen")
                            )
                    });
                    if let Some(m) = called {
                        let name = tokens.get(m).and_then(|m| text(*m, src))?;
                        let bare = m.checked_sub(1).and_then(kind) != Some("::");
                        if !(bare && plain(name)) {
                            if is_statement(&tokens, m) {
                                return None; // It may define or import a name.
                            }
                            continue;
                        }
                    }
                    let block = token.child(0).is_some_and(|c| c.kind() == "{");
                    let start = open.filter(|_| block && called.is_none());
                    if let Some(start) = start {
                        open = None;
                        if depth > MAX_DEPTH {
                            continue; // It bounds how often a text is parsed.
                        }
                        out.extend(src.get(start..token.end_byte()));
                    }
                    todo.push((token, depth + usize::from(start.is_some())));
                }
                "token_repetition" | "#" | "$" | "metavariable" | "struct" | "enum" | "union"
                | "type" | "trait" | "use" | "mod" | "fn" | "impl" | "const" | "static" => {
                    return None;
                }
                "identifier" if matches!(text(token, src), Some("macro_rules" | "extern")) => {
                    return None;
                }
                _ => {}
            }
        }
    }
    Some(out)
}

/// Whether the call of the macro with its name at `name` in `group`, the tokens
/// of a group, may be a statement: its path comes first in a block, or after a
/// `;` or a group there.
fn is_statement(group: &[Node], name: usize) -> bool {
    let before = group
        .iter()
        .take(name)
        .rev()
        .find(|t| !matches!(t.kind(), "identifier" | "::" | "crate" | "self" | "super"));
    group.first().is_some_and(|t| t.kind() == "{")
        && before.is_some_and(|t| matches!(t.kind(), "{" | ";" | "token_tree"))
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
    let group = Group {
        arms: vec![variant],
        wrapped: false,
        bare: BareNames::default(),
    };
    placed(node, src, kind, vec![group])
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
/// `None` when no group is left whose bare names are clear.
fn placed<'a>(
    node: Node,
    src: &'a str,
    kind: Kind,
    mut groups: Vec<Group<'a>>,
) -> Option<Candidate<'a>> {
    groups.retain_mut(|group| {
        let bare = group.arms.iter().filter(|a| a.bare());
        let names: HashSet<&str> = bare.map(|a| a.variant).collect();
        if names.is_empty() {
            return true;
        }
        let Some(bare) = bare_around(node, src, names) else {
            return false;
        };
        group.bare = bare;
        // `Some(A)` after a glob is left out.
        !group.wrapped || group.bare.globs.is_empty()
    });
    if groups.is_empty() {
        return None;
    }
    let of_self = groups
        .iter()
        .flat_map(|g| &g.arms)
        .any(|a| a.path == "Self");
    let (scope, nested) = scope(node, src)?;
    Some(Candidate {
        kind,
        groups,
        scope,
        nested,
        self_type: of_self.then(|| self_type(node, src)).flatten(),
    })
}

/// The imports that bind the bare names `names` at `node`: for each name, from
/// the innermost block or module around `node` that imports it or has a glob.
/// `None` when a name has neither, or when a rename, a second import, a
/// `#[cfg]` or a macro call makes it unclear what a name means.
fn bare_around<'a>(node: Node, src: &'a str, mut names: HashSet<&'a str>) -> Option<BareNames<'a>> {
    let mut out = BareNames::default();
    let mut parent = node.parent();
    while let Some(n) = parent {
        parent = n.parent();
        let module = match n.kind() {
            "block" => false,
            "source_file" => true,
            "declaration_list" if parent.is_some_and(|p| p.kind() == "mod_item") => true,
            _ => continue,
        };
        let outer = out.named.len();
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
                    let leaves = use_leaves(item.child_by_field_name("argument")?, src);
                    let mut used = false;
                    for leaf in leaves {
                        match leaf {
                            Leaf::Glob(path) => out.globs.push(path),
                            Leaf::Name { alias, mut path } if names.contains(alias) => {
                                let twice = out.named[outer..].iter().any(|(n, _)| *n == alias);
                                if twice || path.pop() != Some(alias) || path.is_empty() {
                                    return None;
                                }
                                out.named.push((alias, path));
                            }
                            Leaf::Name { .. } => continue,
                        }
                        used = true;
                    }
                    if used && has_cfg(item, src) {
                        return None;
                    }
                }
                _ => {}
            }
        }
        for (name, _) in &out.named[outer..] {
            names.remove(name);
        }
        if names.is_empty() {
            out.globs.clear(); // An import by name shadows them.
            return Some(out);
        }
        // They may bring in the other names, and shadow imports further out.
        if !out.globs.is_empty() {
            out.globs.retain(|path| of_variants(path));
            // Without one of an enum, the names are something else.
            return (!out.globs.is_empty()).then_some(out);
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

/// How deep wrappers may be nested. It bounds the recursion.
const MAX_DEPTH: usize = 8;

/// What the arms of a match name, or the patterns in one wrapper.
#[derive(Default)]
struct Arms<'a> {
    /// Outside a (further) wrapper.
    plain: Vec<Alternative<'a>>,
    some: Wrapped<'a>,
    ok: Wrapped<'a>,
    err: Wrapped<'a>,
}

/// The arms of a match in one wrapper, `Some(..)`, `Ok(..)` or `Err(..)`.
#[derive(Default)]
struct Wrapped<'a> {
    inner: Option<Box<Arms<'a>>>,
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

    /// The patterns in these wrappers, outermost first.
    fn within(&mut self, wrappers: &[Wrapper]) -> &mut Arms<'a> {
        wrappers.iter().fold(self, |arms, w| {
            arms.wrapped(*w).inner.get_or_insert_with(Box::default)
        })
    }

    /// Leave out the innermost of these wrappers; `None` when there is none.
    fn close(&mut self, wrappers: &[Wrapper]) -> Option<()> {
        let (last, outer) = wrappers.split_last()?;
        self.within(outer).wrapped(*last).closed = true;
        Some(())
    }

    /// Add the groups of variants that have to cover their enum together.
    /// `None` when the match is broken whatever the enum has. `wrapped` is
    /// whether these are the patterns in a wrapper.
    fn groups(self, wrapped: bool, out: &mut Vec<Group<'a>>) -> Option<()> {
        let Arms {
            plain,
            some,
            ok,
            err,
        } = self;
        let only_none = plain.iter().all(|a| a.bare() && a.variant == "None");
        if some.seen || ok.seen || err.seen {
            if !only_none {
                return None;
            }
            let none = plain.iter().any(|a| !a.guarded);
            let (has_ok, has_err) = (ok.present, err.present);
            for (w, counterpart) in [(some, none), (ok, has_err), (err, has_ok)] {
                if !w.seen {
                    continue;
                }
                if !counterpart {
                    return None;
                }
                if let (false, Some(inner)) = (w.closed, w.inner) {
                    inner.groups(true, out)?;
                }
            }
        } else if !plain.is_empty() {
            if wrapped && only_none {
                return None; // `Some(None)` without a `Some(Some(..))`.
            }
            out.push(Group {
                arms: plain,
                wrapped,
                bare: BareNames::default(),
            });
        }
        Some(())
    }
}

/// Where the enum is in the arms of a match: its place in a tuple and the
/// tuple's length, or `(0, 1)` without a tuple.
type Position = (usize, usize);

/// Add what an arm names to `out`. `None` when it is a catch-all or can't be
/// read, or has the enum in another place than the arms before; in a wrapper,
/// a pattern that can't be read only closes the wrapper.
fn read_arm<'a>(
    arm: Node,
    src: &'a str,
    position: &mut Option<Position>,
    out: &mut Arms<'a>,
) -> Option<()> {
    let first = children(arm).into_iter().next()?;
    if first.kind() != "match_pattern" {
        return None; // An attribute.
    }
    let guarded = first.child_by_field_name("condition").is_some();
    // Each pattern, the wrappers around it, and its place in a tuple.
    let mut todo = vec![(children(first).into_iter().next()?, Vec::new(), None)];
    while let Some((p, mut within, place)) = todo.pop() {
        if within.is_empty() && place.is_none() {
            match tuple(p) {
                Tuple::Not => {}
                Tuple::AllWild if guarded => continue,
                Tuple::One(p, place) => {
                    todo.push((p, within, Some(place)));
                    continue;
                }
                Tuple::AllWild | Tuple::Other => return None,
            }
        }
        let wrapper = wrapper(p, src);
        let pattern = match wrapper {
            Some(_) => None,
            None => read_pattern(p, src, guarded),
        };
        if within.is_empty() && (wrapper.is_some() || matches!(pattern, Some(Pattern::Variant(_))))
        {
            let place = place.unwrap_or((0, 1));
            if *position.get_or_insert(place) != place {
                return None;
            }
        }
        if let Some(wrapper) = wrapper {
            if place.is_some() {
                return None;
            }
            if within.len() == MAX_DEPTH {
                out.close(&within)?;
                continue;
            }
            let wrapped = out.within(&within).wrapped(wrapper);
            wrapped.seen = true;
            wrapped.present |= !guarded;
            match children(p)[..] {
                [_, _, inner, _] => {
                    within.push(wrapper);
                    todo.push((inner, within, None));
                }
                _ => wrapped.closed = true,
            }
            continue;
        }
        match pattern {
            Some(Pattern::Of(inner)) => {
                todo.extend(inner.into_iter().map(|p| (p, within.clone(), place)));
            }
            Some(Pattern::Nothing) => {}
            Some(Pattern::Variant(a)) => out.within(&within).plain.push(a),
            None => out.close(&within)?,
        }
    }
    Some(())
}

/// What a pattern is as a tuple of two or more.
enum Tuple<'t> {
    /// It is something else, or only parentheses.
    Not,
    /// `(_, _)`
    AllWild,
    /// All but this element are `_`.
    One(Node<'t>, Position),
    Other,
}

fn tuple(p: Node) -> Tuple {
    if p.kind() != "tuple_pattern" {
        return Tuple::Not;
    }
    let mut elements = children(p);
    elements.retain(|n| !matches!(n.kind(), "(" | "," | ")"));
    if elements.len() < 2 {
        return Tuple::Not;
    }
    let mut others = elements.iter().enumerate().filter(|(_, n)| n.kind() != "_");
    match (others.next(), others.next()) {
        (None, _) => Tuple::AllWild,
        // `(_, ..)` may be of any length.
        (Some((i, n)), None) if n.kind() != "remaining_field_pattern" => {
            Tuple::One(*n, (i, elements.len()))
        }
        _ => Tuple::Other,
    }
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
