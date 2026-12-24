//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! item to a Rust trait, the other adds an `impl` of that trait written for
//! the old items. Git merges this cleanly, but the result does not compile
//! (`E0046`, not all trait items implemented).
//!
//! # What counts
//!
//! A trait requires each function, type and constant it declares without a
//! default. In one version of the merge's files, an impl is *bad* when it
//! lacks an item its trait requires in that version. A bad impl of the merged
//! text is reported when all it lacks became required on one side only (added
//! there, or its default removed), and no impl of the trait is bad in base,
//! ours or theirs.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out:
//!
//! - a trait or impl with a macro call in its body, or with an attribute not
//!   known to leave its items alone (`#[cfg]`, or a macro that may add some);
//!   the same for an attribute on a module around it, except `#[cfg]`;
//! - a required item with such an attribute, or with a `where` clause on
//!   `Self` (the impl of an unsized type may omit it);
//! - a trait name defined twice in the merge's files, or a path that does not
//!   lead to the trait through the file's own modules or one `use`. Re-exports
//!   and globs other than `use super::*` are not followed;
//! - negative impls, and every file of a merge that uses specialization.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `trait`. Impls are only
//! looked for when a trait requires more on one side, and in the merged text
//! first.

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
    let Some(traits) = grown_traits(&files, opaque) else {
        return; // A file can't be parsed again: it may define anything.
    };
    let has = |word: &str| files.iter().any(|f| f.src.iter().any(|s| s.contains(word)));
    // With specialization, an impl may inherit items from another one.
    if traits.is_empty() || ["default fn", "default impl", "specialization"].map(has) != [false; 3]
    {
        return;
    }
    let merge = Merge {
        // A `#[path]` module is not where its file's path says.
        moved: has("#[path"),
        files: &files,
        traits: &traits,
    };

    let mut broken: Vec<(&str, Finding)> = Vec::new();
    let read = merge.bad_impls(MERGED, |file, name, node, missing| {
        let Some(t) = traits.get(name) else { return };
        let sides = [MergeSide::Ours, MergeSide::Theirs];
        let Some((side, _)) = sides
            .into_iter()
            .zip(&t.added)
            .find(|(_, added)| missing.is_subset(added))
        else {
            return;
        };
        let Some(header) = header(node, files[file].src[MERGED]) else {
            return;
        };
        broken.push((
            name,
            Finding {
                path: files[file].path.map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: name.to_string(),
                side: Some(side),
                message: message(name, side, missing, &header),
            },
        ));
    });
    if read.is_none() {
        return;
    }
    for v in [BASE, OURS, THEIRS] {
        if broken.is_empty() {
            return;
        }
        // Broken before the merge.
        let read = merge.bad_impls(v, |_, name, _, _| broken.retain(|(n, _)| *n != name));
        if read.is_none() {
            return;
        }
    }
    out.extend(broken.into_iter().map(|(_, finding)| finding));
}

fn message(name: &str, side: MergeSide, missing: &BTreeSet<Item>, header: &str) -> String {
    let names: Vec<String> = missing.iter().map(|(_, n)| format!("`{n}`")).collect();
    let them = if names.len() == 1 { "it" } else { "them" };
    format!(
        "`{name}` requires {} since {}, but `{header}` from {} doesn't define {them}",
        names.join(", "),
        side.name(),
        side.other().name(),
    )
}

/// `impl I for T`, on one line.
fn header(node: Node, src: &str) -> Option<String> {
    let part = |field| {
        let words: Vec<&str> = field_text(node, field, src)?.split_whitespace().collect();
        Some(words.join(" "))
    };
    Some(format!("impl {} for {}", part("trait")?, part("type")?))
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

/// The name in `field`, without a raw identifier's `r#`.
fn name<'a>(n: Node, field: &str, src: &'a str) -> Option<&'a str> {
    field_text(n, field, src).map(plain)
}

fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The segments of a written path. One that is no plain name (`<T as X>`, or
/// empty for a leading `::`) matches no module or trait.
fn segments(path: &str) -> Vec<&str> {
    path.split("::").map(|s| plain(s.trim())).collect()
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
            "mod_item" => mods.push(name(n, "name", src)?),
            "source_file" | "declaration_list" => {}
            _ if mods.is_empty() => nested = true,
            _ => return None,
        }
        parent = n.parent();
    }
    mods.reverse();
    Some((mods, nested))
}

// ---------------------------------------------------------------- Traits

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Fn,
    Type,
    Const,
}

/// An item of a trait or an impl.
type Item<'a> = (Kind, &'a str);

/// A trait in one version.
struct Def<'a> {
    file: usize,
    /// The inline `mod`s around it.
    scope: Vec<&'a str>,
    /// The items every impl must define.
    required: BTreeSet<Item<'a>>,
}

/// A trait that requires more on one side.
struct Trait<'a> {
    defs: [Def<'a>; 4],
    /// The items only ours, and only theirs, made required and the merge
    /// requires too.
    added: [BTreeSet<Item<'a>>; 2],
}

/// The traits that every version defines once, in the same file, and that
/// require a new item on one side.
fn grown_traits<'a>(
    files: &[RustFile<'_, 'a>],
    opaque: &[&str],
) -> Option<BTreeMap<&'a str, Trait<'a>>> {
    // Every definition by name and version; `None` for one we can't use.
    let mut found: BTreeMap<&str, [Vec<Option<Def>>; 4]> = BTreeMap::new();
    for (file, f) in files.iter().enumerate() {
        for v in [BASE, OURS, THEIRS, MERGED] {
            let src = f.src[v];
            if !src.contains("trait") {
                continue;
            }
            walk(&*f.trees[v].get()?, |node| {
                if node.kind() == "trait_item" {
                    if let Some(name) = name(node, "name", src) {
                        found.entry(name).or_default()[v].push(definition(node, src, file));
                    }
                }
            });
        }
    }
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
            let new = |i: &&Item| {
                side.required.contains(*i)
                    && !other.required.contains(*i)
                    && !base.required.contains(*i)
            };
            merged.required.iter().filter(new).copied().collect()
        });
        if added.iter().all(BTreeSet::is_empty) {
            continue;
        }
        let written = format!("trait {name}");
        if opaque.iter().any(|t| t.contains(&written)) {
            continue;
        }
        let defs = [base, ours, theirs, merged];
        out.insert(name, Trait { defs, added });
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

/// Read a `trait_item`; `None` when it is inside a function or a macro may
/// change its items.
fn definition<'a>(node: Node, src: &'a str, file: usize) -> Option<Def<'a>> {
    let (scope, nested) = scope(node, src)?;
    if nested || !readable(node, src) {
        return None;
    }
    let mut required = BTreeSet::new();
    let mut clear = true;
    for n in children(node.child_by_field_name("body")?) {
        let kind = match n.kind() {
            "{" | "}" => continue,
            "attribute_item" => {
                clear &= harmless(n, src);
                continue;
            }
            "function_signature_item" => Some(Kind::Fn),
            "associated_type" => Some(Kind::Type),
            "const_item" if n.child_by_field_name("value").is_none() => Some(Kind::Const),
            "function_item" | "type_item" | "const_item" => None, // Has a default.
            _ => return None,
        };
        let on_self = || {
            children(n)
                .into_iter()
                .filter(|c| c.kind() == "where_clause")
                .any(|c| !text(c, src).is_some_and(|t| !t.contains("Self")))
        };
        if let Some(kind) = kind.filter(|_| clear && !on_self()) {
            required.insert((kind, name(n, "name", src)?));
        }
        clear = true;
    }
    Some(Def {
        file,
        scope,
        required,
    })
}

/// The last path segment of an `attribute_item` (`async_trait`).
fn attribute<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    let path = n.named_child(0)?.named_child(0)?;
    segments(text(path, src)?).pop()
}

/// Whether the attribute `n` is known to neither add nor remove items.
fn harmless(n: Node, src: &str) -> bool {
    matches!(
        attribute(n, src),
        Some(
            "allow"
                | "async_trait"
                | "automatically_derived"
                | "deny"
                | "deprecated"
                | "doc"
                | "expect"
                | "inline"
                | "must_use"
                | "warn"
        )
    )
}

/// Whether no attribute on a trait or impl, or on a module around it, may
/// change its items. `#[cfg]` on a module is fine: both sides of a path into
/// it are there or not.
fn readable(node: Node, src: &str) -> bool {
    let mut item = Some(node);
    while let Some(n) = item {
        if n == node || n.kind() == "mod_item" {
            let mut above = n.prev_sibling();
            while let Some(a) = above.filter(|a| a.is_extra() || a.kind() == "attribute_item") {
                let on_mod =
                    || n != node && matches!(attribute(a, src), Some("cfg" | "macro_use" | "path"));
                if !a.is_extra() && !harmless(a, src) && !on_mod() {
                    return false;
                }
                above = a.prev_sibling();
            }
        }
        item = n.parent();
    }
    true
}

// ---------------------------------------------------------------- Names

/// What one version of a file binds, as far as trait paths need it.
#[derive(Default)]
struct Names<'a> {
    /// Types and modules, wherever they are.
    others: HashSet<&'a str>,
    uses: Vec<Use<'a>>,
    /// The inline modules with a `use super::*`.
    super_globs: Vec<Vec<&'a str>>,
    /// A `use ..::*` inside a function: it may shadow any name there.
    local_glob: bool,
    /// Each `mod`: the inline modules around it, and its name.
    mods: Vec<(Vec<&'a str>, &'a str)>,
}

/// One name a `use` binds.
struct Use<'a> {
    alias: &'a str,
    path: Vec<&'a str>,
    /// The inline modules around it; `None` inside a function.
    scope: Option<Vec<&'a str>>,
}

impl<'a> Names<'a> {
    fn add(&mut self, node: Node, src: &'a str) {
        match node.kind() {
            "struct_item" | "enum_item" | "union_item" | "type_item" => {
                self.others.extend(name(node, "name", src));
            }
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
                    self.mods.push((scope, name));
                }
            }
            "use_declaration" => {
                let scope = scope(node, src).and_then(|(s, nested)| (!nested).then_some(s));
                if let Some(arg) = node.child_by_field_name("argument") {
                    self.add_use(arg, src, scope);
                }
            }
            _ => {}
        }
    }

    fn add_use(&mut self, arg: Node, src: &'a str, scope: Option<Vec<&'a str>>) {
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
                        Some(s) if path == ["super"] => self.super_globs.push(s.clone()),
                        Some(_) => {}
                        None => self.local_glob = true,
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
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------- Impls

struct Merge<'m, 't, 'a> {
    files: &'m [RustFile<'t, 'a>],
    traits: &'m BTreeMap<&'a str, Trait<'a>>,
    /// Whether some file may be a module its path does not show.
    moved: bool,
}

/// Where a path is written: version `v` of a file, in inline module `scope`.
struct At<'n, 'a> {
    v: usize,
    file: usize,
    names: &'n Names<'a>,
    scope: Vec<&'a str>,
    /// Inside a function of that module.
    nested: bool,
}

impl<'a> Merge<'_, '_, 'a> {
    /// Call `bad` with the file, the trait, the node and the missing items of
    /// each impl in version `v` that lacks an item its trait requires there.
    /// `None` when a file can't be parsed again: some impl may be missed.
    fn bad_impls(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, Node<'_>, &BTreeSet<Item<'a>>),
    ) -> Option<()> {
        for (file, f) in self.files.iter().enumerate() {
            let src = f.src[v];
            if !src.contains("impl") {
                continue;
            }
            let mut names = Names::default();
            let mut impls = Vec::new();
            let tree = f.trees[v].get()?;
            walk(&tree, |node| match node.kind() {
                "impl_item" => impls.push(node),
                _ => names.add(node, src),
            });
            for node in impls {
                if let Some((name, missing)) = self.missing(node, v, file, &names) {
                    if !missing.is_empty() {
                        bad(file, name, node, &missing);
                    }
                }
            }
        }
        Some(())
    }

    /// The trait an impl is of and the required items it lacks; `None` for an
    /// impl to leave out.
    fn missing(
        &self,
        node: Node,
        v: usize,
        file: usize,
        names: &Names<'a>,
    ) -> Option<(&'a str, BTreeSet<Item<'a>>)> {
        let src = self.files[file].src[v];
        let mut path = node.child_by_field_name("trait")?;
        if path.kind() == "generic_type" {
            path = path.child_by_field_name("type")?;
        }
        let (scope, nested) = scope(node, src)?;
        let at = At {
            v,
            file,
            names,
            scope,
            nested,
        };
        let name = self.resolve(&segments(text(path, src)?), &at)?;
        if children(node).iter().any(|n| n.kind() == "!") || !readable(node, src) {
            return None;
        }
        let provided = provided(node.child_by_field_name("body")?, src)?;
        let required = &self.traits.get(name)?.defs[v].required;
        Some((name, required.difference(&provided).copied().collect()))
    }

    /// The trait of [`Merge::traits`] that `path` leads to.
    fn resolve(&self, path: &[&'a str], at: &At<'_, 'a>) -> Option<&'a str> {
        let [name] = path else {
            return self.resolve_modules(path, at);
        };
        if (at.nested && at.names.local_glob) || at.names.others.contains(name) {
            return None;
        }
        let mut uses = at.names.uses.iter().filter(|u| u.alias == *name);
        if let Some(u) = uses.next() {
            let here = u.scope.as_ref() == Some(&at.scope);
            return (here && uses.next().is_none())
                .then(|| self.resolve_modules(&u.path, at))
                .flatten();
        }
        let (name, t) = self.traits.get_key_value(name)?;
        let def = &t.defs[at.v];
        let above = || {
            at.scope.split_last().is_some_and(|(_, up)| def.scope == up)
                && at.names.super_globs.contains(&at.scope)
        };
        (def.file == at.file && (def.scope == at.scope || above())).then_some(*name)
    }

    /// [`resolve`](Self::resolve) for a path through modules (`crate::m::I`).
    fn resolve_modules(&self, path: &[&'a str], at: &At<'_, 'a>) -> Option<&'a str> {
        let (name, mods) = path.split_last()?;
        let (first, rest) = mods.split_first()?;
        let file = &self.files[at.file];
        let mut module = file.full(&at.scope);
        match *first {
            // Outside `src` (or without a path) the file may be any module of
            // its crate, not the root.
            "crate" if Some(file.krate.as_str()) == file.path || file.path.is_none() => {
                return None;
            }
            "crate" => module.clear(),
            "self" => {}
            "super" => {
                module.pop()?;
            }
            child => {
                let declared = |(s, n): &(Vec<&str>, &str)| *s == at.scope && *n == child;
                if !at.names.mods.iter().any(declared) {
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
        let (name, t) = self.traits.get_key_value(name)?;
        let def = &t.defs[at.v];
        let home = &self.files[def.file];
        // `lib.rs` and `main.rs` are roots of two crates.
        let reachable = def.file == at.file
            || (!self.moved && !(file.module.is_empty() && home.module.is_empty()));
        (reachable && home.krate == file.krate && home.full(&def.scope) == module).then_some(*name)
    }
}

/// The items an impl's body defines, `#[cfg]` ones included; `None` when a
/// macro call may define more.
fn provided<'a>(body: Node, src: &'a str) -> Option<BTreeSet<Item<'a>>> {
    let mut out = BTreeSet::new();
    for n in children(body) {
        let kind = match n.kind() {
            "{" | "}" | "attribute_item" => continue,
            "function_item" => Kind::Fn,
            "type_item" => Kind::Type,
            "const_item" => Kind::Const,
            _ => return None,
        };
        out.insert((kind, name(n, "name", src)?));
    }
    Some(out)
}
