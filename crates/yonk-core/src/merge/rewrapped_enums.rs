//! An enum that one side wraps in a namespace, or takes out of one, without
//! touching its lines.
//!
//! ```ts
//! namespace M {     // ours adds it
//! enum A {
//!   a = 1,          // ours: 50
//!   // One. Two. Three, each on its line.
//!   // theirs: x,
//!   z = 90,
//! }
//! }
//! ```
//!
//! An enum at the top of a file conflicts when both sides change what a member
//! without a value counts from ([`crate::parse::rival_types`]). That looks at
//! units that both sides changed, and here the unit `A` of one version is `M`
//! in another, so nothing pairs the two, and git's line merge is clean. `x` is
//! 51 then, and 2 in the only version that has it.
//!
//! So this pairs the enums themselves, wherever they are in the file, and has
//! the same rule for each.

use crate::matching::Sources;
use crate::parse::{field_text, named_children, rival_enum, text, unindented, Parsed};
use crate::Language;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use tree_sitter::Node;

/// An enum of one version.
struct Enum<'a> {
    node: Node<'a>,
    /// Its text, without the whitespace that its lines begin and end with: a
    /// side can indent an enum that it wraps.
    text: String,
    /// The names of the scopes around it, and its own.
    path: Vec<&'a str>,
    members: HashSet<&'a str>,
}

/// Whether both sides changed one enum in ways that must conflict, so that a
/// clean merge can't be right.
pub(super) fn rivals(lang: Language, parses: [&Parsed; 3], src: Sources) -> bool {
    let texts = [src.base, src.ours, src.theirs];
    if !matches!(lang, Language::TypeScript | Language::Tsx)
        || [src.ours, src.theirs].contains(&src.base)
        || src.ours == src.theirs
        || !texts.iter().all(|t| t.contains("enum"))
    {
        return false;
    }
    let [base, ours, theirs] = [0, 1, 2].map(|v| enums(parses[v].tree.root_node(), texts[v]));
    let (to_ours, to_theirs) = (paired(&base, &ours), paired(&base, &theirs));
    (base.iter().zip(to_ours).zip(to_theirs)).any(|((b, o), t)| {
        let (Some(o), Some(t)) = (o.map(|i| &ours[i]), t.map(|i| &theirs[i])) else {
            return false;
        };
        let changed = o.text != b.text && t.text != b.text && o.text != t.text;
        changed && rival_enum([(b.node, src.base), (o.node, src.ours), (t.node, src.theirs)])
    })
}

/// The enums under `root`, in the order of the file.
fn enums<'a>(root: Node<'a>, src: &'a str) -> Vec<Enum<'a>> {
    let mut out = Vec::new();
    let mut work = vec![(root, Vec::new())];
    while let Some((node, mut path)) = work.pop() {
        path.extend(field_text(node, "name", src));
        if node.kind() == "enum_declaration" {
            let body = node.child_by_field_name("body");
            let members = body.map(named_children).unwrap_or_default().into_iter();
            let members = members
                .filter(|m| m.kind() != "comment")
                .map(|m| field_text(m, "name", src).unwrap_or(text(m, src)));
            out.push(Enum {
                node,
                text: unindented(text(node, src)),
                members: members.collect(),
                path,
            });
            continue;
        }
        let children = named_children(node).into_iter().rev();
        work.extend(children.map(|n| (n, path.clone())));
    }
    out
}

/// The index in `side` of each enum of `base`. What one side left as it was
/// finds itself. Of the others, those with the most members in common belong
/// together, for a side can wrap an enum and add a new one with its old name;
/// then those with the same path, with scopes more or less around them, and
/// with the same name. Of several alike, the first is the first in both
/// versions.
fn paired(base: &[Enum], side: &[Enum]) -> Vec<Option<usize>> {
    let mut out = vec![None; base.len()];
    let mut free = vec![true; side.len()];
    let mut same: HashMap<(&[&str], &str), VecDeque<usize>> = HashMap::new();
    for (i, s) in side.iter().enumerate() {
        same.entry((&s.path, &s.text)).or_default().push_back(i);
    }
    for (b, to) in base.iter().zip(&mut out) {
        let at = same.get_mut(&(b.path.as_slice(), b.text.as_str()));
        *to = at.and_then(VecDeque::pop_front);
        if let Some(i) = *to {
            free[i] = false;
        }
    }
    // By text alone only if none of that text was changed: a copy in another
    // scope isn't the same enum.
    let mut alike: HashMap<&str, [Vec<usize>; 2]> = HashMap::new();
    for (i, b) in base.iter().enumerate().filter(|(i, _)| out[*i].is_none()) {
        alike.entry(&b.text).or_default()[0].push(i);
    }
    for (i, s) in side.iter().enumerate().filter(|(i, _)| free[*i]) {
        alike.entry(&s.text).or_default()[1].push(i);
    }
    for [from, to] in alike.values().filter(|[b, s]| b.len() == s.len()) {
        for (b, s) in from.iter().zip(to) {
            out[*b] = Some(*s);
            free[*s] = false;
        }
    }
    let mut left: Vec<_> = (base.iter().enumerate())
        .filter(|(i, _)| out[*i].is_none())
        .flat_map(|(i, b)| {
            let side = side.iter().enumerate().filter(|(j, _)| free[*j]);
            side.map(move |(j, s)| {
                let shared = b.members.intersection(&s.members).count();
                (Reverse(shared), distance(&b.path, &s.path), i, j)
            })
        })
        .collect();
    left.sort_unstable();
    for (_, _, i, j) in left {
        if out[i].is_none() && free[j] {
            out[i] = Some(j);
            free[j] = false;
        }
    }
    out
}

/// How far apart two paths are: 0 for the same, 1 if one is the other without
/// some of its scopes, 2 if only the name of the enum is the same, else 3.
fn distance(a: &[&str], b: &[&str]) -> u8 {
    let within = |outer: &[&str], inner: &[&str]| {
        let mut names = inner.iter();
        outer.iter().all(|name| names.any(|n| n == name))
    };
    if a == b {
        0
    } else if a.last() != b.last() {
        3
    } else if within(a, b) || within(b, a) {
        1
    } else {
        2
    }
}
