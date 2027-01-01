//! Members of a C# type that the other side keeps whole.
//!
//! A type with an `#if` around a member is one unit (see `parse/csharp.rs`).
//! When one side adds the `#if`, the type is split into members in the other
//! versions only, and all of them look deleted there. An edit to a member then
//! looks like an edit to deleted code, and a new member like one added to a
//! deleted type: git can merge both cleanly into the wrong place. Here the type
//! is still there, so the edit is looked up in it ([`moved::edited_in_place`])
//! and the new members in git's result ([`hold`]), if the type is one of the
//! [`untouched`] and git merged each of its members as a 3-way merge by name
//! would ([`merged_by_member`]). Git goes by lines: where a look-alike took
//! the place of a member that one side deleted, the member can stay.

use super::{encloses, family, split_member, Parsed};
use crate::matching::EntityChange;
use crate::parse::parse_with_tree;
use crate::{Entity, EntityKind, Language};
use std::collections::{BTreeMap, HashSet};
use tree_sitter::{Node, Tree};

#[cfg(doc)]
use super::moved;

/// The own code of a change's definition in one version.
type Code<'a, 'c> = &'c dyn Fn(&EntityChange) -> Option<&'a str>;

/// The types of a file that stand whole on one side and that git merged right.
#[derive(Default)]
pub(super) struct Whole<'u> {
    /// The side of each (1 for ours, 2 for theirs) and its unit there.
    pub types: Vec<(usize, &'u Entity)>,
    /// Git's result, parsed, if there are any.
    result: Option<Parsed>,
}

/// The [`untouched`] types that `merged` has as a merge by member would.
pub(super) fn find<'u>(
    lang: Language,
    changes: &[EntityChange],
    units: [&'u [Entity]; 3],
    parses: [&Parsed; 3],
    texts: [&str; 3],
    codes: [Code; 3],
    merged: &str,
) -> Whole<'u> {
    let mut types = untouched(lang, changes, units, texts, codes);
    if types.is_empty() {
        return Whole::default();
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return Whole::default();
    };
    let [base, ours, theirs] = [0, 1, 2].map(|i| Members::of(texts[i], &parses[i].tree));
    let got = Members::of(merged, &result.tree);
    types.retain(|&(side, whole)| {
        let (stays, splits) = match side {
            1 => (&ours, &theirs),
            _ => (&theirs, &ours),
        };
        let path = stays.types.iter().find(|(at, _)| whole.span.contains(at));
        let sides = [&base, splits, stays];
        path.is_some_and(|(_, path)| merged_by_member(path, sides, &got))
    });
    Whole {
        types,
        result: Some(result),
    }
}

/// The types that stand whole on one side (1 for ours, 2 for theirs) and are
/// split in base, where the other side changed no member that the whole type
/// doesn't have as it was.
///
/// The other side may have edited, renamed or deleted members, and what this
/// side did to those doesn't show in the units: git can put an edit in a
/// look-alike. So this side must have each of them as in base, or both sides
/// dropped it.
///
/// `texts` are `[base, ours, theirs]`, and `codes` the code in each.
fn untouched<'u>(
    lang: Language,
    changes: &[EntityChange],
    units: [&'u [Entity]; 3],
    texts: [&str; 3],
    codes: [Code; 3],
) -> Vec<(usize, &'u Entity)> {
    if lang.name() != "csharp" {
        return Vec::new();
    }
    let intact = |side: usize, whole: &Entity| {
        let Some(text) = texts[side].get(whole.span.clone()) else {
            return false;
        };
        let mut members = changes
            .iter()
            .filter(|c| c.kind == EntityKind::Method)
            .filter_map(|c| Some((c, units[0].get(c.base?)?)))
            .filter(|(_, was)| encloses(&whole.name, &was.name));
        members.all(|(c, was)| {
            let Some(code) = codes[0](c) else {
                return false;
            };
            let other = 3 - side;
            let at = if other == 1 {
                c.ours.index
            } else {
                c.theirs.index
            };
            let kept = at
                .and_then(|i| units[other].get(i))
                .is_some_and(|e| family(&e.name) == family(&was.name));
            let header = code.lines().next().unwrap_or(code).trim_end();
            (kept && codes[other](c) == Some(code))
                || text.contains(code)
                || (!kept && !text.contains(header))
        })
    };
    // A nested type is a member of its own, whole or not.
    let split = units.map(|v| {
        let types = v.iter().filter_map(|e| split_member(family(&e.name)));
        types.map(|(outer, _)| outer).collect::<HashSet<_>>()
    });
    [1, 2]
        .into_iter()
        .flat_map(|side| units[side].iter().map(move |e| (side, e)))
        .filter(|(side, e)| split[0].contains(&*e.name) && !split[*side].contains(&*e.name))
        .filter(|&(side, e)| intact(side, e))
        .collect()
}

/// Whether each member of `added` (new on one side, in a type that the other
/// side's units lack) was added to one of the `whole` types, and is in `merged`
/// once, in the same types and under as many `#if`s as on the side that added it.
pub(super) fn hold(
    added: &[&EntityChange],
    whole: &Whole,
    units: [&[Entity]; 3],
    parses: [&Parsed; 3],
    texts: [&str; 3],
    codes: [Code; 3],
    merged: &str,
) -> bool {
    let (types, Some(result)) = (&whole.types, &whole.result) else {
        return false;
    };
    // The end of a new nested type is no member, if it is only the brace.
    let bare = |c: &EntityChange, side: usize, unit: &Entity| {
        c.kind == EntityKind::Interstitial
            && c.base.is_none()
            && texts[side]
                .get(unit.span.clone())
                .is_some_and(|t| t.lines().all(|l| l.trim().is_empty() || l.trim() == "}"))
    };
    added.iter().all(|c| {
        let (side, i) = match (c.ours.index, c.theirs.index) {
            (Some(i), None) => (1, i),
            (None, Some(i)) => (2, i),
            _ => return false,
        };
        let Some(unit) = units[side].get(i) else {
            return false;
        };
        if bare(c, side, unit) {
            return true;
        }
        c.kind == EntityKind::Method
            && types
                .iter()
                .any(|(at, whole)| *at != side && encloses(&whole.name, &unit.name))
            && codes[side](c).is_some_and(|code| {
                let code = code.trim();
                let here = place(texts[side], &parses[side].tree, code);
                here.is_some() && here == place(merged, &result.tree, code)
            })
    })
}

/// The names of the types and namespaces around the only copy of `code` in
/// `src`, innermost first, and how many `#if`s are open there. `None` if there
/// is no copy or several.
fn place<'a>(src: &'a str, tree: &Tree, code: &str) -> Option<(Vec<&'a str>, usize)> {
    let mut found = src.match_indices(code);
    let (at, _) = found.next().filter(|_| !code.is_empty())?;
    if found.next().is_some() {
        return None;
    }
    let mut names = Vec::new();
    let mut node = tree
        .root_node()
        .descendant_for_byte_range(at, at + code.len());
    while let Some(n) = node {
        if n.kind() == "declaration_list" {
            let name = n.parent().and_then(|p| p.child_by_field_name("name"));
            names.push(name.and_then(|n: Node| src.get(n.byte_range()))?);
        }
        node = n.parent();
    }
    let starts = |line: &&str, with: &str| line.trim_start().starts_with(with);
    let above = || src.get(..at).unwrap_or_default().lines();
    let opened = above().filter(|l| starts(l, "#if")).count();
    let closed = above().filter(|l| starts(l, "#endif")).count();
    Some((names, opened.checked_sub(closed)?))
}

/// What one version's types hold.
struct Members<'a> {
    /// Where each type starts, and its name after those of the namespaces and
    /// types around it.
    types: Vec<(usize, Vec<&'a str>)>,
    members: Vec<Member<'a>>,
}

/// A member of a type, the type's own header, or an `#else` branch.
struct Member<'a> {
    /// The names of the types and namespaces around it, outermost first.
    path: Vec<&'a str>,
    /// What tells it from others: a member's modifiers, type, name and
    /// parameters. Two members with the same body differ here.
    header: String,
    /// Its name alone, or the header of one without a name.
    name: String,
    code: &'a str,
    /// The `#if` lines it stands under.
    conditions: Vec<&'a str>,
}

/// The header of what stands for an `#else` branch: the grammar reads one as
/// a single token, from the first `#elif` or `#else` up to the `#endif`.
const ELSE: &str = "#else";

impl<'a> Members<'a> {
    fn of(src: &'a str, tree: &Tree) -> Self {
        let mut all = Members {
            types: Vec::new(),
            members: Vec::new(),
        };
        all.collect(src, tree.root_node());
        all
    }

    fn collect(&mut self, src: &'a str, root: Node) {
        let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
        let (mut path, mut conditions) = (Vec::new(), Vec::new());
        let mut cursor = root.walk();
        // Whether the cursor stands right in the braces of a type.
        let in_type = |n: Node| {
            n.parent().is_some_and(|list| {
                is_list(list)
                    && list
                        .parent()
                        .is_some_and(|p| p.kind() != "namespace_declaration")
            })
        };
        loop {
            let node = cursor.node();
            let mut deeper = false;
            let mut add = |path: &[&'a str], (header, name): (String, String), code: &'a str| {
                self.members.push(Member {
                    path: path.to_vec(),
                    header,
                    name,
                    code: code.trim_end(),
                    conditions: conditions.clone(),
                });
            };
            match node.kind() {
                "preproc_if" => conditions.push(text(node).trim_end()),
                "preproc_endif" => drop(conditions.pop()),
                "preproc_else" => add(&path, (ELSE.to_owned(), String::new()), text(node)),
                "compilation_unit"
                | "file_scoped_namespace_declaration"
                | "declaration_list"
                | "enum_member_declaration_list" => {
                    deeper = true;
                }
                _ => {
                    let list = list_of(node);
                    if let Some(list) = list {
                        let name = node.child_by_field_name("name").map_or("", text);
                        path.push(name);
                        if node.kind() != "namespace_declaration" {
                            self.types.push((node.start_byte(), path.clone()));
                            let own = src.get(node.start_byte()..list.start_byte());
                            let names = (String::new(), name.to_owned());
                            add(&path, names, own.unwrap_or_default());
                        }
                        deeper = true;
                    } else if node.is_named() && !node.is_extra() && in_type(node) {
                        let header = header(src, node);
                        let name = node.child_by_field_name("name");
                        let name = name.map_or_else(|| header.clone(), |n| text(n).to_owned());
                        add(&path, (header, name), text(node));
                    }
                }
            }
            if deeper && cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
                if list_of(cursor.node()).is_some() {
                    path.pop();
                }
            }
        }
    }
}

/// Whether `node` is the braces around the members of a type or namespace.
fn is_list(node: Node) -> bool {
    matches!(
        node.kind(),
        "declaration_list" | "enum_member_declaration_list"
    )
}

/// The braces of a type or namespace.
fn list_of(node: Node) -> Option<Node> {
    node.child_by_field_name("body").filter(|b| is_list(*b))
}

/// The code of a member from its modifiers to its body or value, with single
/// spaces.
fn header(src: &str, member: Node) -> String {
    let mut cursor = member.walk();
    let (mut start, mut end) = (member.start_byte(), member.end_byte());
    for child in member.children(&mut cursor) {
        match child.kind() {
            "attribute_list" => start = child.end_byte(),
            "block" | "arrow_expression_clause" | "accessor_list" | "constructor_initializer" => {
                end = end.min(child.start_byte());
            }
            _ => {}
        }
    }
    let code = src.get(start..end).unwrap_or_default();
    // A parameter's default value stays.
    let code = match member.kind() {
        "field_declaration" | "enum_member_declaration" | "property_declaration" => {
            code.split('=').next().unwrap_or(code)
        }
        _ => code,
    };
    words(code)
}

/// Whether `code` has `part`, and not as a piece of a longer word.
fn has_words(code: &str, part: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    !part.is_empty()
        && code.match_indices(part).any(|(at, _)| {
            let (before, after) = (&code[..at], &code[at + part.len()..]);
            !(word(before.chars().next_back()) && word(part.chars().next()))
                && !(word(after.chars().next()) && word(part.chars().next_back()))
        })
}

/// `code` with single spaces.
fn words(code: &str) -> String {
    code.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the type at `path` has in `got` each member as a 3-way merge of that
/// member alone gives it, with its code and the `#if`s around it apart. `sides`
/// are base, the version that splits the type and the one that has it whole.
///
/// So a member that one side deleted is gone, one that it edited is there with
/// the edit only, and one that it renamed is there under the new name only.
///
/// A member can also come from another type of the file, or go to one. So those
/// have to hold each member as often as the merge would.
fn merged_by_member(path: &[&str], sides: [&Members; 3], got: &Members) -> bool {
    if half_edited(path, sides) {
        return false;
    }
    type Found<'m> = BTreeMap<(&'m [&'m str], &'m str), [Vec<(&'m str, &'m [&'m str])>; 4]>;
    let mut found: Found = BTreeMap::new();
    for (i, version) in sides.into_iter().chain([got]).enumerate() {
        for m in &version.members {
            let key = (&*m.path, &*m.header);
            found.entry(key).or_default()[i].push((m.code, &*m.conditions));
        }
    }
    found.into_iter().all(|((at, _), versions)| {
        if !at.starts_with(path) {
            return merged_right(versions.map(|v| vec![v.len()]));
        }
        let codes = versions.each_ref().map(|v| v.iter().map(|m| m.0).collect());
        let conditions = versions.map(|v| v.into_iter().map(|m| m.1).collect());
        merged_right::<&str>(codes) && merged_right::<&[&str]>(conditions)
    })
}

/// Whether the version that has the type at `path` whole puts another version
/// of a member in a new `#else` or `#elif`, and the one that splits the type
/// adds, edits, renames or deletes that member: only one of the two gets it.
///
/// `sides` are those of [`merged_by_member`]. A member that the whole version
/// put under an `#if`, or has in the `#else` alone, can have other parameters
/// there, so its name is enough. For any other it takes the same header, since
/// the code in the `#else` may just use it.
fn half_edited(path: &[&str], [base, splits, whole]: [&Members; 3]) -> bool {
    let branches = |v: &Members| -> Vec<String> {
        let all = v.members.iter();
        let all = all.filter(|m| m.header == ELSE && m.path.starts_with(path));
        all.map(|m| words(m.code)).collect()
    };
    let old = branches(base);
    let mut new = branches(whole);
    new.retain(|code| !old.contains(code));
    if new.is_empty() {
        return false;
    }
    let all = base.members.iter().chain(&splits.members);
    let mut members = all.filter(|m| m.header != ELSE && m.path.starts_with(path));
    members.any(|m| {
        let [was, now, there] = [base, splits, whole].map(|v| {
            let same = |o: &&Member| o.path == m.path && o.header == m.header;
            let mut found: Vec<_> = v.members.iter().filter(same).collect();
            found.sort_unstable_by_key(|m| (m.code, &m.conditions));
            found
        });
        let codes = |v: &[&Member]| v.iter().map(|m| m.code.to_owned()).collect::<Vec<_>>();
        if codes(&was) == codes(&now) {
            return false;
        }
        let under = |v: &[&Member]| v.iter().map(|m| m.conditions.len()).collect::<Vec<_>>();
        let part = match &*m.header {
            _ if !was.is_empty() && under(&was) != under(&there) => m.name.clone(),
            // A type's own, up to its base types.
            "" => words(m.code.split(':').next().unwrap_or(m.code)),
            header => header.to_owned(),
        };
        new.iter().any(|code| has_words(code, &part))
    })
}

/// Whether the last of `[base, one side, other side, merged]` is what a 3-way
/// merge of the first three gives, in any order. Never if both sides changed
/// it, each in its own way.
fn merged_right<T: Ord>(mut versions: [Vec<T>; 4]) -> bool {
    for v in &mut versions {
        v.sort_unstable();
    }
    let [base, one, other, merged] = versions;
    if one == base || one == other {
        merged == other
    } else {
        other == base && merged == one
    }
}
