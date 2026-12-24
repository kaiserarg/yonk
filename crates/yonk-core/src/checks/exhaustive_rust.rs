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
//! may omit it); and an enum path that does not lead to the enum through the
//! file's own modules or one `use`. Re-exports are not followed.
//!
//! # Cost
//!
//! One walk of each version whose text has the word `enum`. Matches are only
//! looked for when one side added a variant, and in the merged text first.

use super::paths_rust::{
    children, field_text, may_define, name, scope, segments, text, At, Home, Names, Resolver,
    RustFile, Target, Versions,
};
use super::{walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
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
    let merge = Merge(Resolver::new(&files, &enums));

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
    if nested {
        return None;
    }
    let mut above = node.prev_sibling();
    while let Some(n) = above.filter(|n| n.is_extra() || n.kind() == "attribute_item") {
        if is_cfg(n, src) {
            return None;
        }
        above = n.prev_sibling();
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
        variants,
    })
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

// ---------------------------------------------------------------- Matches

/// The matches of the merge's files, and the enums their paths lead to.
struct Merge<'m, 't, 'a>(Resolver<'m, 't, 'a, Enum<'a>>);

impl<'a> Merge<'_, '_, 'a> {
    /// Call `bad` with the file, the enum and the covered variants of each
    /// match in version `v` that misses a variant the enum has there. `None`
    /// when a file can't be parsed again: some match may be missed.
    fn bad_matches(
        &self,
        v: usize,
        mut bad: impl FnMut(usize, &'a str, &HashSet<&'a str>),
    ) -> Option<()> {
        for (file, f) in self.0.files.iter().enumerate() {
            let src = f.src[v];
            if !src.contains("match") {
                continue;
            }
            let mut names = Names::new(Target::Enum);
            let mut matches = Vec::new();
            let tree = f.trees[v].get()?;
            walk(&tree, |node| match node.kind() {
                "match_expression" => matches.push(node),
                _ => names.add(node, src),
            });
            for node in matches {
                let Some((name, covered)) = self.read(node, v, file, &names) else {
                    continue;
                };
                let all = self.0.items.get(name).map(|e| &e.defs[v]);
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
        names: &Names<'a>,
    ) -> Option<(&'a str, HashSet<&'a str>)> {
        let src = self.0.files[file].src[v];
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
        let at = At {
            v,
            file,
            names,
            scope,
            nested,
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
                let name = self.0.resolve(&segments(path), &at)?;
                if on.is_some_and(|n| n != name) {
                    return None;
                }
                on = Some(name);
                last = arm.path;
            }
            let def = &self.0.items.get(on?)?.defs[v];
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
