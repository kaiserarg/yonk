//! Members that both sides add to a TypeScript union of string literals
//! (`type Mode = 'fast' | 'slow'`), one per line (bead yonk-cw5k9.69).
//!
//! The order of such members means nothing, so [`merge`] treats them as a set:
//! it keeps every member a side adds, ours' first where both added at one
//! place, and drops every one a side removes. The unions may stand in a
//! `declare module` or a namespace; all code around them must be the same in
//! the three texts.
//!
//! Everything else stays a conflict: a union with any other member, a comment
//! between the members, a layout other than one `| 'name'` per line, a member
//! that is there twice, moved or quoted anew, a member gone from both sides
//! where either added one (one renamed it, the other removed or renamed it
//! too), and a removed name that the other side started to use.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use crate::parse::parse_with_tree;
use crate::{EntityKind, Language};

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files` (the three whole
/// files), whose line merge conflicts.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if !matches!(lang, Language::TypeScript | Language::Tsx) || kind != EntityKind::Type {
        return None;
    }
    let base = unions(lang, texts[0])?;
    let (ours, theirs) = (unions(lang, texts[1])?, unions(lang, texts[2])?);
    let frame = frames(texts[0], &base)?;
    if base.is_empty() || frames(texts[1], &ours)? != frame || frames(texts[2], &theirs)? != frame {
        return None;
    }

    let (from_ours, from_theirs) = (edits(&base, &ours)?, edits(&base, &theirs)?);
    let shared = agree(&from_ours, &from_theirs)?;
    let gone = |edits: &[Edit]| -> Vec<&str> {
        let all = base.iter().zip(edits);
        all.flat_map(|(b, e)| b.members.iter().zip(&e.kept))
            .filter(|(_, kept)| !**kept)
            .map(|(m, _)| m.name)
            .collect()
    };
    if newly_used(&gone(&from_ours), files[0], files[2])
        || newly_used(&gone(&from_theirs), files[0], files[1])
    {
        return None;
    }

    let mut want: Vec<Vec<&str>> = Vec::new();
    let mut merged = String::new();
    let mut pieces = frame.iter();
    for (((b, o), t), shared) in base.iter().zip(&from_ours).zip(&from_theirs).zip(&shared) {
        let mut members: Vec<&str> = Vec::new();
        for (i, (from_o, from_t)) in o.gaps.iter().zip(&t.gaps).enumerate() {
            members.extend(from_o.iter().map(|m| m.text));
            let own = from_t.iter().filter(|m| !shared.contains(m.name));
            members.extend(own.map(|m| m.text));
            let kept = o.kept.get(i) == Some(&true) && t.kept.get(i) == Some(&true);
            members.extend(b.members.get(i).filter(|_| kept).map(|m| m.text));
        }
        if members.is_empty() {
            return None;
        }
        merged.push_str(pieces.next()?);
        merged.push_str(&written(members.iter().copied(), b.sep));
        want.push(members);
    }
    merged.push_str(pieces.next()?);

    // Read it again: it must hold exactly the members meant.
    let again = unions(lang, &merged)?;
    let same = again.len() == want.len()
        && again
            .iter()
            .zip(&want)
            .all(|(u, w)| u.members.iter().map(|m| m.text).eq(w.iter().copied()))
        && frames(&merged, &again)? == frame;
    same.then_some(merged)
}

/// One string literal of a union.
#[derive(Clone, Copy)]
struct Member<'a> {
    /// As written, with its quotes.
    text: &'a str,
    /// Without them.
    name: &'a str,
}

/// The value of a type alias: string literals only, one per line.
struct Union<'a> {
    start: usize,
    end: usize,
    /// The line end and the indentation before each member.
    sep: &'a str,
    members: Vec<Member<'a>>,
}

/// The unions of string literals in `text`, in order, also those in a module
/// or namespace. One of another shape is left out, so it counts as the code
/// around the others. `None` when `text` does not parse.
fn unions(lang: Language, text: &str) -> Option<Vec<Union<'_>>> {
    let parsed = parse_with_tree(lang, text).ok()?;
    let mut found = Vec::new();
    let mut todo = vec![parsed.tree.root_node()];
    while let Some(node) = todo.pop() {
        match node.kind() {
            "program"
            | "export_statement"
            | "ambient_declaration"
            | "module"
            | "internal_module"
            | "expression_statement"
            | "statement_block" => {
                todo.extend(node.named_children(&mut node.walk()));
            }
            "type_alias_declaration" if node.child_by_field_name("type_parameters").is_none() => {
                let value = node.child_by_field_name("value");
                found.extend(value.and_then(|value| read_union(value, text)));
            }
            _ => {}
        }
    }
    found.sort_by_key(|u| u.start);
    Some(found)
}

/// The union `value` of a type alias, or `None` if it is another type, has a
/// member that is no plain string, one twice, a comment or another layout.
fn read_union<'a>(value: Node, src: &'a str) -> Option<Union<'a>> {
    if value.kind() != "union_type" {
        return None;
    }
    // `a | b | c` nests to the left, one level per member: no recursion.
    let mut literals = Vec::new();
    let mut todo = vec![value];
    while let Some(node) = todo.pop() {
        for child in node.named_children(&mut node.walk()) {
            match child.kind() {
                "union_type" => todo.push(child),
                "literal_type" => literals.push(child),
                _ => return None,
            }
        }
    }
    literals.sort_by_key(Node::start_byte);
    let mut seen = HashSet::new();
    let mut members = Vec::with_capacity(literals.len());
    for literal in literals {
        let string = literal.named_child(0).filter(|n| n.kind() == "string")?;
        let text = src.get(string.byte_range())?;
        let name = text.get(1..text.len().checked_sub(1)?)?;
        if string.byte_range() != literal.byte_range()
            || name.is_empty()
            || name.contains('\\')
            || !seen.insert(name)
        {
            return None;
        }
        members.push(Member { text, name });
    }

    let (start, end) = (value.start_byte(), value.end_byte());
    let before = src.get(..start)?;
    let sep = before.get(before.rfind('=')? + 1..)?;
    let indent = sep
        .strip_prefix("\r\n")
        .or_else(|| sep.strip_prefix('\n'))?;
    let rest = src.get(end..)?;
    let rest = rest.strip_prefix(';').unwrap_or(rest);
    let rest = rest.trim_start_matches([' ', '\t']);
    let one_per_line = indent.bytes().all(|b| matches!(b, b' ' | b'\t'))
        && src.get(start..end)? == written(members.iter().map(|m| m.text), sep)
        && (rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n"));
    one_per_line.then_some(Union {
        start,
        end,
        sep,
        members,
    })
}

/// The source of a union with these members, from its first `|` on.
fn written<'a>(members: impl Iterator<Item = &'a str>, sep: &str) -> String {
    let mut out = String::new();
    for (i, member) in members.enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        out.push_str("| ");
        out.push_str(member);
    }
    out
}

/// The text before, between and after `unions`.
fn frames<'a>(text: &'a str, unions: &[Union]) -> Option<Vec<&'a str>> {
    let mut at = 0;
    let mut out = Vec::with_capacity(unions.len() + 1);
    for u in unions {
        out.push(text.get(at..u.start)?);
        at = u.end;
    }
    out.push(text.get(at..)?);
    Some(out)
}

/// What a side did to one union.
struct Edit<'a> {
    /// The members it added before each member of base, and after the last one.
    gaps: Vec<Vec<Member<'a>>>,
    /// Whether it kept each member of base.
    kept: Vec<bool>,
}

/// What a side did to each union.
fn edits<'a>(base: &[Union], side: &[Union<'a>]) -> Option<Vec<Edit<'a>>> {
    base.iter().zip(side).map(|(b, s)| edit(b, s)).collect()
}

/// `None` when the side moved a member of base or changed its quotes.
fn edit<'a>(base: &Union, side: &Union<'a>) -> Option<Edit<'a>> {
    let at: HashMap<&str, usize> = base
        .members
        .iter()
        .enumerate()
        .map(|(i, m)| (m.name, i))
        .collect();
    let mut gaps = vec![Vec::new(); base.members.len() + 1];
    let mut kept = vec![false; base.members.len()];
    let mut next = 0;
    for m in &side.members {
        let Some(&i) = at.get(m.name) else {
            gaps.get_mut(next)?.push(*m);
            continue;
        };
        if i < next || base.members.get(i)?.text != m.text {
            return None;
        }
        *kept.get_mut(i)? = true;
        next = i + 1;
    }
    Some(Edit { gaps, kept })
}

/// The names both sides added to each union, if the edits of the two sides go
/// together. Asked of all unions at once: a member can move to another one.
///
/// - A member gone from both sides while either added one may be renamed by one
///   and removed by the other, or renamed twice. The new name need not stand
///   where the old one was: a sorted union puts it elsewhere.
/// - A name both added may be the new name of a member that only one of them
///   removed, so nothing may be removed then.
fn agree<'a>(ours: &[Edit<'a>], theirs: &[Edit]) -> Option<Vec<HashSet<&'a str>>> {
    let added = |e: &Edit| e.gaps.iter().any(|g| !g.is_empty());
    let any_added = ours.iter().chain(theirs).any(added);
    let any_removed = ours.iter().chain(theirs).any(|e| e.kept.contains(&false));
    let mut shared = Vec::with_capacity(ours.len());
    for (o, t) in ours.iter().zip(theirs) {
        let gone_twice = o.kept.iter().zip(&t.kept).any(|(o, t)| !o && !t);
        if gone_twice && any_added {
            return None;
        }
        let from_ours: HashMap<&str, &Member> =
            o.gaps.iter().flatten().map(|m| (m.name, m)).collect();
        let mut both = HashSet::new();
        for m in t.gaps.iter().flatten() {
            if let Some(same) = from_ours.get(m.name) {
                if any_removed || same.text != m.text {
                    return None;
                }
                both.insert(same.name);
            }
        }
        shared.push(both);
    }
    Some(shared)
}

/// Whether the file `side` has a line with one of `names` that `base` lacks or
/// has fewer times. A `;` at the end doesn't count: the last member has it.
fn newly_used(names: &[&str], base: &str, side: &str) -> bool {
    if names.is_empty() {
        return false;
    }
    let code = |line| str::trim_end(str::trim(line).trim_end_matches(';'));
    let mut had: HashMap<&str, usize> = HashMap::new();
    for line in base.lines().map(code) {
        *had.entry(line).or_insert(0) += 1;
    }
    side.lines().map(code).any(|line| {
        if let Some(n) = had.get_mut(line).filter(|n| **n > 0) {
            *n -= 1;
            return false;
        }
        names.iter().any(|name| super::mentions(line, name))
    })
}
