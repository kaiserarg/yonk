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
//! A path is followed through the modules of the merge's files, by name
//! (`use`, `pub use .. as ..`) and through globs (`use m::*`), for a bounded
//! number of steps. It leads nowhere when a step is unclear: a re-export
//! under `#[cfg]`, a name bound twice, an import its reader can't see, a
//! module that no file of the merge or more than one holds, or a macro call
//! that may define the name a glob would bring in. A glob that can't be
//! followed is skipped instead: rustc rejects a name that two globs bind to
//! different items. A `use super::*` next to the match, with the enum in the
//! parent module of the same file, counts despite macro calls and `#[cfg]`.
//! Re-exported modules (`use crate::m; m::E::A`) are not followed.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `enum`. Only when one
//! side added a variant: one walk of every file to collect its names, and one
//! of each file with the word `match`, in the merged text first and in the
//! other versions only if a match there is bad.

use super::{
    walk, FileAnalysis, Finding, FindingKind, LazyTree, MergeSide, BASE, MERGED, OURS, THEIRS,
};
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
    let merge = Merge {
        // A `#[path]` module is not where its file's path says.
        moved: files
            .iter()
            .any(|f| f.src.iter().any(|s| s.contains("#[path"))),
        files: &files,
        enums: &enums,
    };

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

// ---------------------------------------------------------------- Files

/// A Rust file of the merge and where it sits in its crate.
struct RustFile<'t, 'a> {
    path: Option<&'a str>,
    src: [&'a str; 4],
    trees: [LazyTree<'t>; 4],
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
}

impl<'t, 'a> RustFile<'t, 'a> {
    /// `None` when a version has no usable tree.
    fn new(f: &'t FileAnalysis<'a>) -> Option<Self> {
        let versions = [BASE, OURS, THEIRS, MERGED];
        if !versions.iter().all(|&v| f.tree_ok(v)) {
            return None;
        }
        let (krate, module) = place(f.path.unwrap_or_default());
        Some(RustFile {
            path: f.path,
            src: f.src,
            trees: versions.map(|v| f.lazy_tree(v)),
            krate,
            module,
        })
    }

    /// The full path of inline module `scope` of this file.
    fn full(&self, scope: &[&'a str]) -> Vec<&'a str> {
        [self.module.as_slice(), scope].concat()
    }
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> (String, Vec<&str>) {
    let own_crate = (path.to_string(), Vec::new());
    let comps: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let Some(i) = comps.iter().rposition(|c| *c == "src") else {
        return own_crate;
    };
    let mut module = comps[i + 1..].to_vec();
    if module.is_empty() || (module.len() > 1 && module[0] == "bin") {
        return own_crate;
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
    (comps[..=i].join("/"), module)
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

fn field_text<'a>(n: Node, field: &str, src: &'a str) -> Option<&'a str> {
    text(n.child_by_field_name(field)?, src)
}

/// The segments of a written path. One that is no plain name (`<T as X>`,
/// `E::<T>`, or empty for a leading `::`) matches no module or enum.
fn segments(path: &str) -> Vec<&str> {
    path.split("::").map(str::trim).collect()
}

/// The children of `n` without comments, anonymous nodes included.
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

/// The inline `mod`s around `node`, outermost first, and whether it sits in
/// some other item of the innermost one (a function, an `impl`). `None` for a
/// `mod` inside such an item: no path leads there.
fn scope<'a>(node: Node, src: &'a str) -> Option<(Vec<&'a str>, bool)> {
    let mut mods = Vec::new();
    let mut nested = false;
    let mut parent = node.parent();
    while let Some(n) = parent {
        match n.kind() {
            "mod_item" => mods.push(field_text(n, "name", src)?),
            "source_file" | "declaration_list" => {}
            _ if mods.is_empty() => nested = true,
            _ => return None,
        }
        parent = n.parent();
    }
    mods.reverse();
    Some((mods, nested))
}

// ---------------------------------------------------------------- Enums

/// An enum in one version.
struct Def<'a> {
    file: usize,
    /// The inline `mod`s around it.
    scope: Vec<&'a str>,
    /// See [`is_public`].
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
                    if let Some(name) = field_text(node, "name", src) {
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
            .any(|d| d.file != base.file)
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
        let written = format!("enum {name}");
        if opaque.iter().any(|t| t.contains(&written)) {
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
    if nested {
        return None;
    }
    if has_cfg(node, src) {
        return None;
    }
    let mut variants = Vec::new();
    for n in children(node.child_by_field_name("body")?) {
        if is_cfg(n, src) {
            return None;
        }
        if n.kind() == "enum_variant" {
            let body = field_text(n, "body", src).unwrap_or_default();
            variants.push((field_text(n, "name", src)?, body));
        }
    }
    Some(Def {
        file,
        scope,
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

// ---------------------------------------------------------------- Names

/// What one version of a file binds, as far as enum paths need it.
#[derive(Default)]
struct Names<'a> {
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

impl<'a> Names<'a> {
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

    fn add(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "struct_item" | "union_item" | "type_item" | "trait_item" | "associated_type"
            | "type_parameter" => self.others.extend(field_text(node, "name", src)),
            "extern_crate_declaration" => {
                self.others.extend(field_text(node, "name", src));
                self.others.extend(field_text(node, "alias", src));
            }
            "mod_item" => {
                let Some(name) = field_text(node, "name", src) else {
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
            "enum_item" => self.enum_names.extend(field_text(node, "name", src)),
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
            "use_declaration" => {
                let scope = scope(node, src).and_then(|(s, nested)| (!nested).then_some(s));
                if let Some(arg) = node.child_by_field_name("argument") {
                    let public = is_public(node, src);
                    self.add_use(arg, src, scope, public, has_cfg(node, src));
                }
            }
            _ => {}
        }
    }

    fn add_use(
        &mut self,
        arg: Node,
        src: &'a str,
        scope: Option<Vec<&'a str>>,
        public: bool,
        cfg: bool,
    ) {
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
                    let alias = field_text(node, "alias", src);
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

// ---------------------------------------------------------------- Matches

struct Merge<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    enums: &'m BTreeMap<&'a str, Enum<'a>>,
    /// Whether some file may be a module its path does not show.
    moved: bool,
}

/// How many modules one path may lead through. It also bounds the recursion
/// and ends a cycle of re-exports.
const MAX_HOPS: usize = 64;

/// Where a path is written: version `v` of a file, in inline module `scope`.
struct At<'n, 'a> {
    v: usize,
    file: usize,
    /// What each file of the merge binds in version `v`.
    all: &'n [Names<'a>],
    scope: Vec<&'a str>,
}

impl<'a> Merge<'_, '_, 'a> {
    /// Call `bad` with the file, the enum and the covered variants of each
    /// match in version `v` that misses a variant the enum has there. `None`
    /// when a file can't be parsed again: some match may be missed.
    fn bad_matches(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, &HashSet<&'a str>),
    ) -> Option<()> {
        if !self.files.iter().any(|f| f.src[v].contains("match")) {
            return Some(());
        }
        // Each tree is dropped before the next: it may be parsed again.
        let mut all = Vec::with_capacity(self.files.len());
        for f in self.files {
            let mut names = Names::default();
            walk(&*f.trees[v].get()?, |node| names.add(node, f.src[v]));
            all.push(names);
        }
        for (file, f) in self.files.iter().enumerate() {
            if !f.src[v].contains("match") {
                continue;
            }
            let mut matches = Vec::new();
            let tree = f.trees[v].get()?;
            walk(&tree, |node| {
                if node.kind() == "match_expression" {
                    matches.push(node);
                }
            });
            for node in matches {
                let Some((name, covered)) = self.read(node, v, file, &all) else {
                    continue;
                };
                let all = self.enums.get(name).map(|e| &e.defs[v]);
                if all.is_some_and(|d| d.names().any(|n| !covered.contains(n))) {
                    bad(file, name, &covered);
                }
            }
        }
        Some(())
    }

    /// The enum a match is on and the variants its arms cover; `None` for a
    /// match to leave out.
    fn read(
        &self,
        node: Node,
        v: usize,
        file: usize,
        all: &[Names<'a>],
    ) -> Option<(&'a str, HashSet<&'a str>)> {
        let src = self.files[file].src[v];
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
        let (scope, _) = scope(node, src)?;
        let at = At {
            v,
            file,
            all,
            scope,
        };
        let mut on = None;
        let mut last = "";
        let mut covered = HashSet::new();
        for arm in arms {
            if on.is_none() || arm.path != last {
                let path = match arm.path {
                    "Self" => self_type(node, src)?,
                    path => path,
                };
                let name = self.resolve(&segments(path), &at)?;
                if on.is_some_and(|n| n != name) {
                    return None;
                }
                on = Some(name);
                last = arm.path;
            }
            let def = &self.enums.get(on?)?.defs[v];
            if !def.names().any(|n| n == arm.variant) {
                return None; // An associated constant, say.
            }
            if !arm.guarded {
                covered.insert(arm.variant);
            }
        }
        Some((on?, covered))
    }

    /// The enum of [`Merge::enums`] that `path`, written at a match, leads to.
    fn resolve(&self, path: &[&'a str], at: &At<'_, 'a>) -> Option<&'a str> {
        let [name] = path else {
            return self.resolve_modules(path, at, &mut 1);
        };
        let names = at.all.get(at.file)?;
        // Something in a function may shadow the name.
        let local = |u: &Use| u.scope.is_none() && u.alias == *name;
        if names.local_glob || names.uses.iter().any(local) {
            return None;
        }
        self.bound(name, at, &[], &mut 0)
    }

    /// [`resolve`](Self::resolve) for a path through modules (`crate::m::E`).
    fn resolve_modules(
        &self,
        path: &[&'a str],
        at: &At<'_, 'a>,
        hops: &mut usize,
    ) -> Option<&'a str> {
        let (name, mods) = path.split_last()?;
        let module = self.module_of(mods, at)?;
        self.in_module(&module, name, &[], at, hops)
    }

    /// The full path of the module that `path` leads to.
    fn module_of(&self, path: &[&'a str], at: &At<'_, 'a>) -> Option<Vec<&'a str>> {
        let (first, rest) = path.split_first()?;
        let mut module = self.files.get(at.file)?.full(&at.scope);
        match *first {
            "crate" => module.clear(),
            "self" => {}
            "super" => {
                module.pop()?;
            }
            child => {
                let declared = |m: &Mod| m.scope == at.scope && m.name == child;
                if !at.all.get(at.file)?.mods.iter().any(declared) {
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

    /// The enum that `name` means in module `at.scope` of `at.file`, if each
    /// module in `from` can see it. `hops` counts the calls for one path; the
    /// first is the match's own module.
    fn bound(
        &self,
        name: &str,
        at: &At<'_, 'a>,
        from: &[Vec<&'a str>],
        hops: &mut usize,
    ) -> Option<&'a str> {
        *hops += 1;
        let hop = *hops > 1;
        let names = at.all.get(at.file)?;
        if *hops > MAX_HOPS || names.others.contains(name) {
            return None;
        }
        // A match is in its own module, even if `#[cfg]` picks one of two.
        let once = names.has_module(&at.scope);
        if hop && !once {
            return None;
        }
        let here = self.files.get(at.file)?.full(&at.scope);
        let visible = |public: bool| public || from.iter().all(|m| m.starts_with(&here));

        if let Some((found, e)) = self.enums.get_key_value(name) {
            let def = &e.defs[at.v];
            if def.file == at.file && def.scope == at.scope {
                return visible(def.public).then_some(*found);
            }
        }

        let mut uses = names
            .uses
            .iter()
            .filter(|u| u.alias == name && u.scope.as_ref() == Some(&at.scope));
        let found = if let Some(u) = uses.next() {
            // It shadows every glob, wherever it leads.
            if uses.next().is_some() || !visible(u.public) || (hop && u.cfg) {
                return None;
            }
            self.resolve_modules(&u.path, at, hops)?
        } else if let Some(found) = self.in_parent(name, at).filter(|_| !hop) {
            found
        } else {
            // A macro may define `name`, which shadows the globs.
            if !once || names.macros.contains(&at.scope) {
                return None;
            }
            let importers = [from, std::slice::from_ref(&here)].concat();
            let mut found = None;
            for g in names.globs.iter().filter(|g| g.scope == at.scope) {
                if g.cfg || !visible(g.public) {
                    continue;
                }
                let hit = self
                    .module_of(&g.path, at)
                    .and_then(|module| self.in_module(&module, name, &importers, at, hops));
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

    /// The enum `name` that the parent module defines in the same file, if
    /// module `at.scope` has a `use super::*`. At a match this is clear enough
    /// even next to a macro call or under `#[cfg]`: test modules look so.
    fn in_parent(&self, name: &str, at: &At<'_, 'a>) -> Option<&'a str> {
        let (_, parent) = at.scope.split_last()?;
        let (found, e) = self.enums.get_key_value(name)?;
        let def = &e.defs[at.v];
        let mut globs = at.all.get(at.file)?.globs.iter();
        (def.file == at.file
            && def.scope == parent
            && globs.any(|g| g.scope == at.scope && g.path == ["super"]))
        .then_some(*found)
    }

    /// The enum that `name` means in the module with full path `module` of
    /// the crate of `at`, if each module in `from` can see it.
    fn in_module(
        &self,
        module: &[&'a str],
        name: &str,
        from: &[Vec<&'a str>],
        at: &At<'_, 'a>,
        hops: &mut usize,
    ) -> Option<&'a str> {
        let file = self.files.get(at.file)?;
        if let Some((found, e)) = self.enums.get_key_value(name) {
            let def = &e.defs[at.v];
            let home = self.files.get(def.file)?;
            // `lib.rs` and `main.rs` are roots of two crates.
            let reachable = def.file == at.file
                || (!self.moved && !(file.module.is_empty() && home.module.is_empty()));
            if reachable && home.krate == file.krate && home.full(&def.scope) == module {
                let visible = def.public || from.iter().all(|m| m.starts_with(module));
                return visible.then_some(*found);
            }
        }
        let (file, scope) = self.home(module, at)?;
        let at = At {
            v: at.v,
            file,
            all: at.all,
            scope,
        };
        self.bound(name, &at, from, hops)
    }

    /// The one file, and the inline module in it, that holds `module` of the
    /// crate of `at`: the file of `at` if it can.
    fn home(&self, module: &[&'a str], at: &At<'_, 'a>) -> Option<(usize, Vec<&'a str>)> {
        let holds = |i: usize| {
            let scope = module.strip_prefix(self.files.get(i)?.module.as_slice())?;
            let names = at.all.get(i)?;
            names.has_module(scope).then(|| (i, scope.to_vec()))
        };
        if let Some(home) = holds(at.file) {
            return Some(home);
        }
        if self.moved {
            return None;
        }
        let krate = &self.files.get(at.file)?.krate;
        let mut homes = (0..self.files.len())
            .filter(|&i| {
                let f = &self.files[i];
                f.krate == *krate && !f.src[at.v].is_empty()
            })
            .filter_map(holds);
        let home = homes.next()?;
        homes.next().is_none().then_some(home)
    }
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
            variant: field_text(variant, "name", src)?,
            guarded,
        });
    }
    Some(())
}
