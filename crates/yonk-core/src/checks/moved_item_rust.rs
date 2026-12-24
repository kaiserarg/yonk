//! A Rust `use` of an item the other side moved to another module: one side
//! moves `struct P` from `a.rs` to `c.rs`, the other adds `use crate::a::P;`.
//! The edits are in different files, so the merge is clean, and the result
//! does not compile (`E0432`, unresolved import). It is reported as a
//! [`FindingKind::BrokenReference`] ([`super::broken_references`] can't see
//! it: the merge still defines the name).
//!
//! # What counts
//!
//! An item moved when its module (the *home*) defines it once in base and on
//! the other side, no longer defines it on the moving side or in the merge,
//! and another module gained one item of that name and kind. Modules are
//! compared, not files: `a.rs` becoming `a/mod.rs` moves nothing.
//!
//! A use is a `use` whose path starts with `crate`, `self` or `super` and goes
//! through the home to the item. A file is reported when the other side has
//! more of them than base and the merge has one. The moving side must have
//! none at all: otherwise it was broken before the merge, or misread here.
//!
//! # What is left out
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - the home may still have the name: a `pub use`, a glob, a macro call or
//!   another item of that name in it, or a new attribute in its file that may
//!   generate items;
//! - a private `use` of the item left in the home, for uses in the home or
//!   below it (others can't see it, so they are reported);
//! - `#[cfg]` on the item, on a module around it or on the use, apart from
//!   `#[cfg(test)]` on the use;
//! - the home is not shown by exactly one file of the merge, the same as in
//!   base, or an import binds its path or the start of it;
//! - any `#[path]` or `include!`, or a file with a syntax error (one that gives
//!   no tree at all only counts when it names the item or the home);
//! - an item of `lib.rs` or `main.rs`, which are roots of two crates, used in
//!   another file, and one at the top of a file whose module is unknown.
//!
//! Known misses: a path outside `use` (`crate::a::P::new()`), a `use a::P`
//! that starts at a declared child module, `use crate::a::*`, raw identifiers,
//! items in an inline module inside another one, and a whole module that was
//! renamed or deleted.
//!
//! # Cost
//!
//! Nothing is parsed or walked until the names the analysis already lists show
//! that one side took a name out of one place and added it in another, and a
//! file the other side changed has the name and a `use`. Then: one walk of
//! each merged file, and of the other versions of files with such a name.

use super::paths_rust::{children, name, scope, segments, text, RustFile};
use super::{mentions, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED};
use super::{OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

const VERSIONS: [usize; 4] = [BASE, OURS, THEIRS, MERGED];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let rust = || files.iter().filter(|f| f.lang.name() == "rust");
    let mut moves = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let names = maybe_moved(rust, side);
        moves.extend(names.into_iter().map(|n| (side, n)));
    }
    moves.retain(|(_, n)| !opaque.iter().any(|t| mentions(t, n)));
    if moves.is_empty()
        || opaque.iter().any(|t| moves_modules(t))
        || rust().any(|f| f.src.iter().any(|s| moves_modules(s)))
    {
        return;
    }
    let Some(files) = rust().map(RustFile::new).collect::<Option<Vec<_>>>() else {
        return;
    };
    let names: BTreeSet<&str> = moves.iter().map(|(_, n)| *n).collect();
    // `None`: a file can't be parsed again, so what it holds is unknown.
    let Some(merge) = Merge::new(&files, &names) else {
        return;
    };
    for (side, name) in moves {
        merge.report(side, name, opaque, out);
    }
}

/// The names `side` may have moved and the other side may have added a `use`
/// of, by what the analysis already knows.
fn maybe_moved<'f, 'a: 'f, I>(files: impl Fn() -> I, side: MergeSide) -> BTreeSet<&'f str>
where
    I: Iterator<Item = &'f FileAnalysis<'a>>,
{
    let (x, y) = (side.version(), side.other().version());
    let has = |f: &FileAnalysis, v: usize, key: &str| f.defs[v].contains_key(key);
    let changed = || files().filter(|f| f.src[x] != f.src[BASE]);
    let mut names: BTreeSet<&str> = changed()
        .filter(|f| !f.src[MERGED].is_empty())
        .flat_map(|f| {
            let gone = move |k: &&String| has(f, y, k) && !has(f, x, k) && !has(f, MERGED, k);
            f.defs[BASE].keys().filter(gone)
        })
        .filter_map(|key| item_name(key))
        .collect();
    if names.is_empty() {
        return names;
    }
    let gained: BTreeSet<&str> = changed()
        .flat_map(|f| {
            let new = move |k: &&String| !has(f, BASE, k) && has(f, MERGED, k);
            f.defs[x].keys().filter(new)
        })
        .filter_map(|key| item_name(key))
        .collect();
    names.retain(|n| {
        gained.contains(n)
            && files().any(|f| {
                f.src[y] != f.src[BASE]
                    && f.src[y].contains("use")
                    && mentions(f.src[y], n)
                    && mentions(f.src[MERGED], n)
            })
    });
    names
}

/// The name of the item an entity of a Rust file may be: `P`, or `a.P` and
/// `a.trait P` in an inline module. A type's members (`P.new`) are none.
fn item_name(key: &str) -> Option<&str> {
    let name = match key.split_once('.') {
        None => key,
        Some((owner, _)) if owner.starts_with(char::is_uppercase) => return None,
        Some((_, member)) => member.strip_prefix("trait ").unwrap_or(member),
    };
    let ident = name.chars().all(|c| c.is_alphanumeric() || c == '_');
    (ident && !name.is_empty() && name != "_").then_some(name)
}

/// Whether a module or an item may not be where its file's path says.
fn moves_modules(src: &str) -> bool {
    src.contains("#[path")
        || src.contains("include!")
        || (src.contains("cfg_attr") && src.contains("path ="))
}

// ---------------------------------------------------------------- Modules

/// Where a file sits in its crate, as [`RustFile`] has it.
struct Place<'a> {
    /// The path up to `src`, or the file itself when it is a crate root of
    /// its own (`tests/x.rs`, `src/bin/x.rs`); empty without a path.
    krate: String,
    /// The module path in that crate (`src/a/b.rs` -> `[a, b]`).
    module: Vec<&'a str>,
    /// The file may be any module of its crate, so `crate::` leads nowhere.
    unrooted: bool,
}

/// The crate and module path of the file at `path`.
fn place(path: &str) -> Place<'_> {
    let own_crate = || Place {
        krate: path.to_string(),
        module: Vec::new(),
        unrooted: true,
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
        unrooted: false,
    }
}

/// The `#[cfg(..)]` and `#[cfg_attr(..)]` attributes on `item` and on
/// everything around it, without whitespace.
fn cfgs(item: Node, src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut next = Some(item);
    while let Some(n) = next {
        let mut above = n.prev_sibling();
        while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
            if a.kind() == "attribute_item" {
                let attr: String = text(a, src)
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect();
                if attr.starts_with("#[cfg") {
                    out.push(attr);
                }
            }
            above = a.prev_sibling();
        }
        next = n.parent();
    }
    out
}

/// Whether the attribute `attr` can't add an item to its module.
fn adds_no_item(attr: &str) -> bool {
    let inner: String = attr.split_whitespace().collect();
    let inner = inner
        .trim_start_matches(['#', '!', '['])
        .trim_end_matches(']');
    let (head, args) = inner.split_once(['(', '=']).unwrap_or((inner, ""));
    match head {
        "allow" | "deny" | "deprecated" | "doc" | "expect" | "forbid" | "ignore" | "inline"
        | "must_use" | "non_exhaustive" | "repr" | "should_panic" | "test" | "warn" => true,
        "derive" => args.trim_end_matches(')').split(',').all(|d| {
            matches!(
                d,
                "" | "Clone"
                    | "Copy"
                    | "Debug"
                    | "Default"
                    | "Eq"
                    | "Hash"
                    | "Ord"
                    | "PartialEq"
                    | "PartialOrd"
            )
        }),
        _ => false,
    }
}

// ---------------------------------------------------------------- Facts

/// An item with one of the moved names.
struct Item<'a> {
    name: &'a str,
    kind: &'static str,
    /// The full path of its module.
    module: Vec<&'a str>,
    cfg: bool,
}

struct Mod<'a> {
    /// Its full path, its own name included.
    path: Vec<&'a str>,
    /// `mod m { .. }`, not `mod m;`.
    inline: bool,
    cfg: bool,
}

/// A name that a `use` or an `extern crate` binds in a module.
struct Binding<'a> {
    /// The full path of the name.
    path: Vec<&'a str>,
    /// A plain `use`, which only the module and those below it can see.
    private: bool,
}

/// A path in a `use` that has one of the moved names.
struct Use<'a> {
    /// The full path of the module it is written in.
    at: Vec<&'a str>,
    /// The full path it leads to.
    path: Vec<&'a str>,
    /// Under a `#[cfg]` other than `#[cfg(test)]`.
    cfg: bool,
}

/// What one version of a file holds. All paths start at the crate's root.
#[derive(Default)]
struct Facts<'a> {
    items: Vec<Item<'a>>,
    mods: Vec<Mod<'a>>,
    bindings: Vec<Binding<'a>>,
    /// The modules with a glob import or a macro call among their items: they
    /// may hold any name.
    open: Vec<Vec<&'a str>>,
    uses: Vec<Use<'a>>,
    /// How often each attribute that may add items is on an item of a module.
    attrs: BTreeMap<&'a str, usize>,
}

/// The kinds of item a path can lead to, apart from modules.
fn item_kind(kind: &str) -> Option<&'static str> {
    [
        "struct_item",
        "enum_item",
        "union_item",
        "type_item",
        "trait_item",
        "function_item",
        "function_signature_item",
        "const_item",
        "static_item",
    ]
    .into_iter()
    .find(|k| *k == kind)
}

impl<'a> Facts<'a> {
    fn new(
        f: &RustFile<'_, 'a>,
        place: &Place<'a>,
        v: usize,
        names: &BTreeSet<&str>,
    ) -> Option<Self> {
        let mut facts = Facts::default();
        let src = f.src[v];
        let full = |scope: &[&'a str]| [place.module.as_slice(), scope].concat();
        let file_cfg = src.contains("#![cfg");
        let use_cfg = file_cfg && src.replace("#![cfg(test)]", "").contains("#![cfg");
        walk(&*f.trees[v].get()?, |node| match node.kind() {
            "mod_item" => {
                let (Some(name), Some((mut scope, false))) =
                    (name(node, "name", src), scope(node, src))
                else {
                    return;
                };
                scope.push(name);
                facts.mods.push(Mod {
                    path: full(&scope),
                    inline: node.child_by_field_name("body").is_some(),
                    cfg: !cfgs(node, src).is_empty(),
                });
            }
            "extern_crate_declaration" => {
                let bound = name(node, "alias", src).or_else(|| name(node, "name", src));
                if let (Some(name), Some((mut scope, false))) = (bound, scope(node, src)) {
                    scope.push(name);
                    facts.bindings.push(Binding {
                        path: full(&scope),
                        private: false,
                    });
                }
            }
            "use_declaration" => {
                if let Some((scope, nested)) = scope(node, src) {
                    let at = full(&scope);
                    let cfg = use_cfg || cfgs(node, src).iter().any(|c| c != "#[cfg(test)]");
                    facts.add_use(node, src, at, nested, cfg, place.unrooted, names);
                }
            }
            "macro_invocation" => {
                // `m!();` at the top of a file is an expression.
                let item = node
                    .parent()
                    .filter(|p| p.kind() == "expression_statement")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    facts.open.push(full(&scope));
                }
            }
            "attribute_item" | "inner_attribute_item" => {
                if let (Some(attr), Some((_, false))) = (text(node, src), scope(node, src)) {
                    if !adds_no_item(attr) {
                        *facts.attrs.entry(attr).or_default() += 1;
                    }
                }
            }
            kind => {
                let Some(kind) = item_kind(kind) else { return };
                let Some(name) = name(node, "name", src).filter(|n| names.contains(n)) else {
                    return;
                };
                // An item of an `extern` block belongs to the module around it.
                let item = node
                    .parent()
                    .and_then(|list| list.parent())
                    .filter(|p| p.kind() == "foreign_mod_item")
                    .unwrap_or(node);
                if let Some((scope, false)) = scope(item, src) {
                    facts.items.push(Item {
                        name,
                        kind,
                        module: full(&scope),
                        cfg: file_cfg || !cfgs(node, src).is_empty(),
                    });
                }
            }
        });
        Some(facts)
    }

    /// Read the `use` item `item` of module `at`; `nested` in a function.
    #[allow(clippy::too_many_arguments)]
    fn add_use(
        &mut self,
        item: Node,
        src: &'a str,
        at: Vec<&'a str>,
        nested: bool,
        cfg: bool,
        unrooted: bool,
        names: &BTreeSet<&str>,
    ) {
        let Some(arg) = item.child_by_field_name("argument") else {
            return;
        };
        let private = !children(item)
            .iter()
            .any(|n| n.kind() == "visibility_modifier");
        let mut todo = vec![(arg, Vec::new())];
        while let Some((node, prefix)) = todo.pop() {
            let joined = |n: Option<Node>| {
                let mut path: Vec<&'a str> = prefix.clone();
                path.extend(n.and_then(|n| text(n, src)).into_iter().flat_map(segments));
                path
            };
            let path = match node.kind() {
                "use_list" => {
                    todo.extend(children(node).into_iter().map(|n| (n, prefix.clone())));
                    continue;
                }
                "scoped_use_list" => {
                    let path = match node.child_by_field_name("path") {
                        Some(path) => joined(Some(path)),
                        None => vec![""], // `use ::{a::b}`: other crates.
                    };
                    todo.extend(node.child_by_field_name("list").map(|l| (l, path)));
                    continue;
                }
                "use_wildcard" => {
                    if !nested {
                        self.open.push(at.clone());
                    }
                    joined(node.named_child(0))
                }
                "identifier" | "scoped_identifier" | "self" | "use_as_clause" => {
                    let mut path = joined(match node.kind() {
                        "use_as_clause" => node.child_by_field_name("path"),
                        _ => Some(node),
                    });
                    if path.last() == Some(&"self") {
                        path.pop(); // `use a::{self}` binds `a`.
                    }
                    let bound = name(node, "alias", src).or(path.last().copied());
                    if let (Some(bound), false) = (bound, nested) {
                        self.bindings.push(Binding {
                            path: [at.as_slice(), &[bound]].concat(),
                            private,
                        });
                    }
                    path
                }
                _ => continue,
            };
            if !path.iter().any(|s| names.contains(s)) {
                continue;
            }
            if let Some(path) = resolve(&path, &at, unrooted) {
                self.uses.push(Use {
                    at: at.clone(),
                    path,
                    cfg,
                });
            }
        }
    }
}

/// The full path that `path`, written in module `at`, leads to. `None` for one
/// that may start at another crate or an import.
fn resolve<'a>(path: &[&'a str], at: &[&'a str], unrooted: bool) -> Option<Vec<&'a str>> {
    let (first, rest) = path.split_first()?;
    let mut full = at.to_vec();
    match *first {
        "crate" if unrooted => return None,
        "crate" => full.clear(),
        "self" => {}
        "super" => {
            full.pop()?;
        }
        _ => return None,
    }
    for seg in rest {
        match *seg {
            "super" => {
                full.pop()?;
            }
            seg => full.push(seg),
        }
    }
    Some(full)
}

// ---------------------------------------------------------------- The check

/// A module by its crate and full path.
type Module<'m, 'a> = (&'m str, &'m [&'a str]);

/// The Rust files of the merge and what each version of them holds.
struct Merge<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    places: Vec<Place<'a>>,
    /// By version, then by file.
    facts: [Vec<Facts<'a>>; 4],
}

impl<'m, 't, 'a> Merge<'m, 't, 'a> {
    /// `None` when a file can't be parsed again.
    fn new(files: &'m [RustFile<'t, 'a>], names: &BTreeSet<&str>) -> Option<Self> {
        let places: Vec<Place> = files
            .iter()
            .map(|f| place(f.path.unwrap_or_default()))
            .collect();
        let mut facts: [Vec<Facts>; 4] = Default::default();
        for (f, place) in files.iter().zip(&places) {
            let named = f.src.iter().any(|s| names.iter().any(|n| s.contains(n)));
            for v in VERSIONS {
                // Every merged file may bind or hold the home.
                let read = !f.src[v].is_empty() && (v == MERGED || named);
                facts[v].push(if read {
                    Facts::new(f, place, v, names)?
                } else {
                    Facts::default()
                });
            }
        }
        Some(Merge {
            files,
            places,
            facts,
        })
    }

    /// Each file of version `v`: its index, its place and what it holds.
    fn version(&self, v: usize) -> impl Iterator<Item = (usize, &Place<'a>, &Facts<'a>)> {
        let files = self.places.iter().zip(&self.facts[v]).enumerate();
        files.map(|(i, (place, facts))| (i, place, facts))
    }

    /// The items called `name` in version `v`, with their files and modules.
    fn items(&self, v: usize, name: &str) -> Vec<(usize, Module<'_, 'a>, &Item<'a>)> {
        self.version(v)
            .flat_map(|(file, place, facts)| {
                let items = facts.items.iter().filter(|i| i.name == name);
                items.map(move |i| (file, (place.krate.as_str(), i.module.as_slice()), i))
            })
            .collect()
    }

    /// Report the uses of `name` that `side` broke by moving it.
    fn report(&self, side: MergeSide, name: &str, opaque: &[&str], out: &mut Vec<Finding>) {
        let (x, y) = (side.version(), side.other().version());
        let items = VERSIONS.map(|v| self.items(v, name));
        // The kind of the only item `name` in `module`.
        let only = |v: usize, module: Module| {
            let mut found = items[v].iter().filter(|(_, m, _)| *m == module);
            let first = found.next().map(|(_, _, i)| i.kind);
            first.filter(|_| found.next().is_none())
        };
        let absent = |v: usize, module: Module| !items[v].iter().any(|(_, m, _)| *m == module);
        for &(file, home, item) in &items[BASE] {
            let kind = Some(item.kind);
            let left = only(BASE, home) == kind
                && only(y, home) == kind
                && absent(x, home)
                && absent(MERGED, home);
            if !left {
                continue;
            }
            let new: Vec<Module> = items[MERGED]
                .iter()
                .map(|(_, m, _)| *m)
                .filter(|m| absent(BASE, *m) && only(x, *m) == kind && only(MERGED, *m) == kind)
                .collect();
            let cfg = items
                .iter()
                .flatten()
                .any(|(_, m, i)| i.cfg && (*m == home || new.contains(m)));
            // A Rust file that can't be read may bind the home's name.
            let unread = home.1.last().is_some_and(|m| {
                let rust = |t: &&&str| t.contains("use ") || t.contains("mod ");
                opaque.iter().filter(rust).any(|t| mentions(t, m))
            });
            if new.is_empty() || cfg || unread || self.unclear(x, file, home, name) {
                continue;
            }
            self.report_uses(side, file, home, name, out);
        }
    }

    /// Whether module `home` of `file` may still have `name` in version `x` or
    /// in the merge, or its path may lead elsewhere.
    fn unclear(&self, x: usize, file: usize, home: Module, name: &str) -> bool {
        let (krate, path) = home;
        let item = [path, &[name]].concat();
        let kept = [x, MERGED].into_iter().any(|v| {
            self.version(v)
                .filter(|(_, place, _)| place.krate == krate)
                .any(|(_, _, facts)| {
                    facts.open.iter().any(|m| m == path)
                        || facts.mods.iter().any(|m| m.path == item)
                        || facts.bindings.iter().any(|b| !b.private && b.path == item)
                })
        });
        let (Some(f), Some(before), Some(after)) = (
            self.files.get(file),
            self.facts[BASE].get(file),
            self.facts[MERGED].get(file),
        ) else {
            return true;
        };
        let generated = after
            .attrs
            .iter()
            .any(|(attr, n)| before.attrs.get(attr).map_or(true, |b| n > b));
        if kept || generated || f.src.iter().any(|s| s.contains("#![cfg")) {
            return true;
        }

        // The files that hold the home, once for each time they do.
        let mut holders = Vec::new();
        for (i, place, facts) in self.version(MERGED).filter(|(_, p, _)| p.krate == krate) {
            if place.module == path && self.files.get(i).is_some_and(|f| !f.src[MERGED].is_empty())
            {
                holders.push(i);
            }
            for m in facts.mods.iter().filter(|m| path.starts_with(&m.path)) {
                if m.cfg {
                    return true;
                }
                if m.inline && m.path == path {
                    holders.push(i);
                }
            }
            // `mod a; use a::a;` binds a function, not another module `a`.
            let declared = |b: &Binding| facts.mods.iter().any(|m| m.path == b.path);
            if facts
                .bindings
                .iter()
                .any(|b| path.starts_with(&b.path) && !declared(b))
            {
                return true;
            }
        }
        holders != [file]
    }

    /// Report each file to which the other side added a use of `name` in
    /// module `home` of `file`, which `side` moved away.
    fn report_uses(
        &self,
        side: MergeSide,
        file: usize,
        home: Module,
        name: &str,
        out: &mut Vec<Finding>,
    ) {
        let (x, y) = (side.version(), side.other().version());
        let (krate, path) = home;
        let Some(place) = self.places.get(file) else {
            return;
        };
        let item = [path, &[name]].concat();
        // A `use` left in the home, which the home and those below it see.
        let bound = [x, MERGED].into_iter().any(|v| {
            self.version(v)
                .filter(|(_, place, _)| place.krate == krate)
                .any(|(_, _, facts)| facts.bindings.iter().any(|b| b.path == item))
        });
        let uses = |v: usize, user: usize, with_cfg: bool| {
            let (Some(at), Some(facts)) = (self.places.get(user), self.facts[v].get(user)) else {
                return 0;
            };
            // `lib.rs` and `main.rs` are roots of two crates.
            if at.krate != krate || (user != file && place.module.is_empty()) {
                return 0;
            }
            facts
                .uses
                .iter()
                .filter(|u| u.path.starts_with(&item))
                .filter(|u| with_cfg || !u.cfg)
                .filter(|u| !(bound && u.at.starts_with(path)))
                .count()
        };
        if (0..self.files.len()).any(|user| uses(x, user, true) > 0) {
            return; // Broken before the merge.
        }
        let home = match (place.unrooted, path) {
            (true, []) => return, // No path to name it by.
            (true, _) => path.join("::"),
            (false, _) => [&["crate"], path].concat().join("::"),
        };
        for (user, f) in self.files.iter().enumerate() {
            if uses(MERGED, user, false) > 0 && uses(y, user, false) > uses(BASE, user, false) {
                out.push(Finding {
                    path: f.path.map(str::to_string),
                    kind: FindingKind::BrokenReference,
                    symbol: name.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} moved `{name}` out of `{home}`, but {} added `use {home}::{name}`",
                        side.name(),
                        side.other().name(),
                    ),
                });
            }
        }
    }
}
