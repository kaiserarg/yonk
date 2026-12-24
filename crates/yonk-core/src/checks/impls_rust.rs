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

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::collections::{BTreeMap, BTreeSet};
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
    let merge = Merge(Resolver::new(&files, &traits));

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
    home: Home<'a>,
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

impl<'a> Versions<'a> for Trait<'a> {
    fn home(&self, v: usize) -> &Home<'a> {
        &self.defs[v].home
    }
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
            .any(|d| d.home.file != base.home.file)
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
        if may_define(opaque, "trait", name) {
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
        home: Home { file, scope },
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

// ---------------------------------------------------------------- Impls

/// The impls of the merge's files, and the traits their paths lead to.
struct Merge<'m, 't, 'a>(Resolver<'m, 't, 'a, Trait<'a>>);

impl<'a> Merge<'_, '_, 'a> {
    /// Call `bad` with the file, the trait, the node and the missing items of
    /// each impl in version `v` that lacks an item its trait requires there.
    /// `None` when a file can't be parsed again: some impl may be missed.
    fn bad_impls(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, Node<'_>, &BTreeSet<Item<'a>>),
    ) -> Option<()> {
        for (file, f) in self.0.files.iter().enumerate() {
            let src = f.src[v];
            if !src.contains("impl") {
                continue;
            }
            let mut names = Names::new(Target::Trait);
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
        let src = self.0.files[file].src[v];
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
        let name = self.0.resolve(&segments(text(path, src)?), &at)?;
        if children(node).iter().any(|n| n.kind() == "!") || !readable(node, src) {
            return None;
        }
        let provided = provided(node.child_by_field_name("body")?, src)?;
        let required = &self.0.items.get(name)?.defs[v].required;
        Some((name, required.difference(&provided).copied().collect()))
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
