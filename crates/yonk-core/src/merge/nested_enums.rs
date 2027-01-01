//! Enums inside another unit: in a namespace, a function or a method.
//!
//! An enum at the top of a file is a unit, and conflicts when both sides
//! change what a member without a value counts from
//! ([`crate::parse::rival_types`]). One in a namespace or a function is part
//! of that unit, whose line merge can be clean:
//!
//! ```ts
//! namespace M {
//!   export enum A {
//!     a = 1, // ours: 50
//!     // One. Two. Three, each on its line.
//!     // theirs: x,
//!     z = 90,
//!   }
//! }
//! ```
//!
//! [`rivals`] has the same rule for these.

use crate::matching::{EntityChange, Sources};
use crate::parse::{named_children, rival_enums, Parsed};
use crate::{Entity, Language};
use std::collections::{BTreeSet, HashMap};
use tree_sitter::Node;

/// An enum inside another unit.
struct Nested<'a> {
    node: Node<'a>,
    /// Its name, after those of the scopes around it.
    path: Vec<&'a str>,
}

/// Indices into `changes` of the units that both sides changed, with an enum
/// inside that must conflict. `units` are the entities `changes` was made from.
pub(super) fn rivals(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    parses: [&Parsed; 3],
    src: Sources,
) -> Vec<usize> {
    if !matches!(lang, Language::TypeScript | Language::Tsx) {
        return Vec::new();
    }
    let texts = [src.base, src.ours, src.theirs];
    // Per change, the unit's index in each version.
    let both: Vec<(usize, [usize; 3])> = (changes.iter().enumerate())
        .filter_map(|(i, c)| {
            let at = [c.base?, c.ours.index?, c.theirs.index?];
            let [b, o, t] = [0, 1, 2].map(|v| &texts[v][units[v][at[v]].span.clone()]);
            (b != o && b != t && o != t && b.contains("enum")).then_some((i, at))
        })
        .collect();
    if both.is_empty() {
        return Vec::new();
    }
    let found = [0, 1, 2].map(|v| nested(parses[v].tree.root_node(), texts[v], units[v]));
    both.into_iter()
        .filter(|(_, at)| {
            let of = [0, 1, 2].map(|v| found[v].get(&at[v]).map_or(&[][..], Vec::as_slice));
            let keys = paired(of);
            let named = [0, 1, 2].map(|v| {
                let ids = of[v].iter().map(|e| e.node.id());
                ids.zip(keys[v].iter().cloned()).collect::<HashMap<_, _>>()
            });
            let [b, o, t] = &named;
            let roots = parses.map(|p| p.tree.root_node());
            !b.is_empty()
                && rival_enums(
                    [
                        (roots[0], texts[0]),
                        (roots[1], texts[1]),
                        (roots[2], texts[2]),
                    ],
                    [b, o, t],
                )
        })
        .map(|(i, _)| i)
        .collect()
}

/// The enums of one version by the index of the innermost unit that holds each,
/// in the order of the file. An enum split into its members is in none. One that
/// is a unit itself counts: a side can wrap it in a namespace.
fn nested<'a>(root: Node<'a>, src: &'a str, units: &[Entity]) -> HashMap<usize, Vec<Nested<'a>>> {
    let mut out: HashMap<usize, Vec<Nested>> = HashMap::new();
    let mut work = vec![(root, Vec::new())];
    while let Some((node, mut path)) = work.pop() {
        let name = node.child_by_field_name("name");
        path.extend(name.map(|n| &src[n.byte_range()]));
        if node.kind() == "enum_declaration" {
            let (start, end) = (node.start_byte(), node.end_byte());
            let holds = |e: &Entity| e.span.start <= start && end <= e.span.end;
            let inner = (units.iter().enumerate())
                .filter(|(_, e)| holds(e))
                .min_by_key(|(_, e)| e.span.len());
            if let Some((i, _)) = inner {
                out.entry(i).or_default().push(Nested { node, path });
            }
            continue;
        }
        let children = named_children(node).into_iter().rev();
        work.extend(children.map(|n| (n, path.clone())));
    }
    out
}

/// A key for each enum of one unit in its three versions, one key for what is
/// the same enum: that with the same path, or with the same name if a scope
/// around it was renamed, or in the same scope if it was itself. Of several alike, the first is the first in each
/// version; if their number differs, they share a key.
fn paired(versions: [&[Nested]; 3]) -> [Vec<String>; 3] {
    let mut keys = versions.map(|v| vec![String::new(); v.len()]);
    let path = |e: &Nested| e.path.join("\n");
    let name = |e: &Nested| e.path.last().map_or(String::new(), |n| n.to_string());
    let scope = |e: &Nested| e.path[..e.path.len().saturating_sub(1)].join("\n");
    pair(versions, &mut keys, "path", &path, false);
    pair(versions, &mut keys, "name", &name, false);
    pair(versions, &mut keys, "scope", &scope, false);
    pair(versions, &mut keys, "rest", &path, true);
    keys
}

/// Gives a key to the enums without one that are alike by `like` and as many
/// in each version, or to all that are left (`any`).
fn pair(
    versions: [&[Nested]; 3],
    keys: &mut [Vec<String>; 3],
    tag: &str,
    like: &dyn Fn(&Nested) -> String,
    any: bool,
) {
    let mut groups: HashMap<String, [Vec<usize>; 3]> = HashMap::new();
    for (v, enums) in versions.iter().enumerate() {
        for (i, e) in enums
            .iter()
            .enumerate()
            .filter(|(i, _)| keys[v][*i].is_empty())
        {
            groups.entry(like(e)).or_default()[v].push(i);
        }
    }
    for (of, at) in groups {
        let counts: BTreeSet<usize> = at.iter().map(Vec::len).collect();
        if counts.len() > 1 && !any {
            continue;
        }
        for (v, at) in at.iter().enumerate() {
            for (n, i) in at.iter().enumerate() {
                let n = if any { 0 } else { n };
                keys[v][*i] = format!("{tag} {n} {of}");
            }
        }
    }
}
