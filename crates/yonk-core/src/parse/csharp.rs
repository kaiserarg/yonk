//! C# language pack: usings, namespaces, types (classes, structs,
//! interfaces, enums, records, unions, delegates) and their members. On
//! by default, by the crate feature `csharp`.
//!
//! # Names
//!
//! - A type in a block namespace carries it, as a definition in any other
//!   block does: `namespace N/C`, so equal names in two namespaces differ.
//!   A file-scoped namespace holds the rest of the file and adds nothing.
//! - A generic type carries its number of parameters: `C`, `C<>`, `C<,>`.
//! - Members are `C.member`; overloads are numbered `#2`, `#3` like any
//!   repeated key. An explicit implementation is named with its interface.
//!   Key separators in a name are escaped (`C.IDisposable%2EDispose`).
//! - A nested type is split once more, like Java's; one nested deeper stays
//!   whole.
//!
//! # Top-level code
//!
//! C# wants usings, then `[assembly: ...]` attributes, then top-level
//! statements, then types (CS8803, CS1730), and the grammar accepts any
//! order. So the attributes are one entity ([`ATTRIBUTES`]) and the
//! statements another ([`STATEMENTS`]), each from the first to the last with
//! the comments between. A file with anything else between them stays whole,
//! and a merge that breaks the order goes to lines.
//!
//! # Directives
//!
//! The grammar parses the first branch of an `#if` as plain code and puts the
//! directive lines beside or inside whatever is there, so the tree does not
//! say which members a branch holds. Hence:
//!
//! - A type or namespace is split only if every `#if ... #endif` in it lies
//!   inside one member. Otherwise it stays one [`EntityKind::Type`] entity.
//!   At the top of a file, everything from the first such `#if` to the last
//!   `#endif` is one entity ([`IF_REGION`]).
//! - Any other directive line between members (`#region`, `#endregion`,
//!   `#pragma`, `#nullable`, ...) is an entity of its own, so what a side
//!   adds before it stays before it, and what it adds after it after.
//! - [`Csharp::container_changed`] compares the merged file with its inputs:
//!   a definition that changed sides with a directive, or a directive, using
//!   or namespace that came or went on its own, sends the merge to lines.
//! - So does code that a side carried between a type and the top-level
//!   statements (it deleted or added the line `class A` alone), if the merged
//!   file has it twice or lost it ([`carried_wrongly`]).
//! - A file whose directives don't pair up is one entity ([`WHOLE_FILE`]),
//!   so a merge that breaks the pairs goes to lines too.

use super::{
    block_scope, field_text, in_block, leading_start_with, line_start, named_children, text,
    unescape_key, Item, LanguagePack, BLOCK_SEP, MAX_BLOCK_DEPTH,
};
use crate::merge::family;
use crate::{Entity, EntityKind};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&Csharp];

/// `.cs`.
struct Csharp;

impl LanguagePack for Csharp {
    fn name(&self) -> &'static str {
        "csharp"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["cs"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_c_sharp::LANGUAGE.into()
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        items.extend(collect(root, src).unwrap_or_else(|| {
            vec![Item {
                kind: EntityKind::Type,
                name: WHOLE_FILE.to_string(),
                start: 0,
                end: src.len(),
            }]
        }));
    }
    /// A nested type's members may move, like a top-level type's.
    fn orders_deep_members(&self) -> bool {
        false
    }
    fn form_changed(&self, versions: &[&[Entity]]) -> bool {
        form_changed(versions)
    }
    fn container_changed(&self, versions: &[&[Entity]]) -> bool {
        let [base, ours, theirs, merged] = versions else {
            return false;
        };
        form_changed(versions)
            || frame_changed([base, ours, theirs], merged)
            || sides_swapped([base, ours, theirs], merged)
            || stranded([base, ours, theirs], merged)
            || out_of_order(merged)
    }
    fn carried_wrongly(&self, versions: [(&[Entity], &str); 4]) -> bool {
        carried_wrongly(versions)
    }
    fn display_name(&self, _label: &str, name: &str) -> Option<String> {
        name.contains('%').then(|| unescape_key(name))
    }
}

/// The entity of a file that can't be split at all.
const WHOLE_FILE: &str = "#whole file";

/// The entity from the first top-level `#if` to the last `#endif`.
const IF_REGION: &str = "#if region";

/// The entity of a file-scoped `namespace N;`.
const FILE_NAMESPACE: &str = "namespace";

/// What the entity of a block namespace's closer is named, after the
/// namespace. With it, what two sides add at the end goes before the closer.
const NAMESPACE_END: &str = " end";

/// The entity name of a block of usings.
const USINGS: &str = "import";

/// The entity of a file's top-level statements.
const STATEMENTS: &str = "top-level statements";

/// The entity of a file's `[assembly: ...]` and `[module: ...]` attributes.
const ATTRIBUTES: &str = "assembly attributes";

fn is_comment(kind: &str) -> bool {
    matches!(kind, "comment" | "documentation_comment")
}

fn is_type_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "struct_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "union_declaration"
            | "delegate_declaration"
    )
}

/// `raw` as one part of a key: whitespace runs collapsed, separators
/// escaped (undone by [`unescape_key`] for display).
fn key(raw: &str) -> String {
    let words: Vec<&str> = raw.split_whitespace().collect();
    words
        .join(" ")
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('.', "%2E")
        .replace('/', "%2F")
}

/// One child of a scope and the entities it makes.
struct Group {
    start: usize,
    end: usize,
    items: Vec<Item>,
}

impl Group {
    fn one(kind: EntityKind, name: String, start: usize, end: usize) -> Self {
        Group {
            start,
            end,
            items: vec![Item {
                kind,
                name,
                start,
                end,
            }],
        }
    }
}

/// What the whole file's directives say, and its text.
struct File<'s> {
    src: &'s str,
    /// Every outermost `#if ... #endif`, whole lines, in order.
    conditionals: Vec<Range<usize>>,
    /// The title of the region that the `#endregion` at an offset ends.
    region_ends: HashMap<usize, String>,
}

impl<'s> File<'s> {
    /// `None` if `#if` / `#else` / `#endif` and `#region` / `#endregion`
    /// don't nest properly.
    fn read(root: Node, src: &'s str) -> Option<Self> {
        let mut file = File {
            src,
            conditionals: Vec::new(),
            region_ends: HashMap::new(),
        };
        if !src.contains('#') {
            return Some(file);
        }
        // `None` for an `#if`, the title for a `#region`; where it starts.
        let mut open: Vec<(Option<String>, usize)> = Vec::new();
        for node in directives(root, src) {
            let line = file.directive_line(node);
            match node.kind() {
                "preproc_if" => open.push((None, line.start)),
                "preproc_else" => {
                    if open.last()?.0.is_some() {
                        return None;
                    }
                }
                "preproc_endif" => {
                    let (None, start) = open.pop()? else {
                        return None;
                    };
                    if open.iter().all(|(title, _)| title.is_some()) {
                        file.conditionals.push(start..line.end);
                    }
                }
                "preproc_region" => {
                    let title = field_text(node, "content", src).unwrap_or_default();
                    open.push((Some(title.trim().to_string()), line.start));
                }
                "preproc_endregion" => {
                    let title = open.pop()?.0?;
                    file.region_ends.insert(line.start, title);
                }
                _ => {}
            }
        }
        open.is_empty().then_some(file)
    }

    /// The line of a directive node, from its `#`, line break excluded.
    fn directive_line(&self, node: Node) -> Range<usize> {
        let at = node.start_byte();
        let before = self.src.get(..at).unwrap_or_default();
        // The node of `#region` starts after the `#`, that of `#else` at it.
        let start = if self.src[at..].starts_with('#') {
            at
        } else {
            before.rfind('#').unwrap_or(at)
        };
        let rest = &self.src[at..];
        let line = rest.split(['\n', '\r']).next().unwrap_or(rest);
        start..at + line.trim_end().len()
    }

    /// The key of a directive line between members: its text, and for an
    /// `#endregion` its region's title, so that equal lines differ.
    fn directive_name(&self, line: &Range<usize>) -> String {
        if let Some(title) = self.region_ends.get(&line.start) {
            return format!("#{}", key(&format!("endregion {title}")));
        }
        let text = self.src.get(line.clone()).unwrap_or_default();
        format!("#{}", key(text.trim_start_matches('#')))
    }

    /// Whether some `#if ... #endif` touches `range` without lying inside
    /// one of `parts`.
    fn splits_conditional(&self, range: &Range<usize>, parts: &[Range<usize>]) -> bool {
        self.conditionals.iter().any(|c| {
            c.start < range.end
                && c.end > range.start
                && !parts.iter().any(|p| p.start <= c.start && c.end <= p.end)
        })
    }

    /// Whether only indentation (or a byte order mark) precedes `start` and
    /// only whitespace follows `end` on their lines.
    fn owns_lines(&self, start: usize, end: usize) -> bool {
        let before = self.src.get(..start).unwrap_or_default();
        let after = self.src.get(end..).unwrap_or_default();
        let before = before.rsplit('\n').next().unwrap_or_default();
        before
            .strip_prefix('\u{feff}')
            .unwrap_or(before)
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t'))
            && after
                .bytes()
                .take_while(|&b| b != b'\n')
                .all(|b| b.is_ascii_whitespace())
    }

    /// Where `nodes[i]` starts with the comments right above it, and ends
    /// with the comments after it on its last line.
    fn span(&self, nodes: &[Node], i: usize) -> Range<usize> {
        let mut start = leading_start_with(nodes, i, self.src, is_comment);
        // The mark opens the file whatever comes first in it.
        if self.src.get(..start) == Some("\u{feff}") {
            start = 0;
        }
        start..self.end_with_comments(nodes[i].end_byte(), &nodes[i + 1..])
    }

    /// `end` past the comments in `after` that start on its line.
    fn end_with_comments(&self, mut end: usize, after: &[Node]) -> usize {
        for node in after {
            let gap = self.src.get(end..node.start_byte()).unwrap_or("\n");
            if !is_comment(node.kind()) || !gap.bytes().all(|b| matches!(b, b' ' | b'\t')) {
                break;
            }
            // A `///` node may take its line break with it.
            end = node.start_byte() + text(*node, self.src).trim_end().len();
        }
        end
    }
}

/// Every `#if`, `#else`, `#endif`, `#region` and `#endregion` under `root`,
/// in source order.
fn directives<'t>(root: Node<'t>, src: &str) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    let signs: Vec<usize> = src.match_indices('#').map(|(at, _)| at).collect();
    // Some of these nodes begin after their `#`, on the same line.
    let may_hold = |node: Node| {
        let line = node.start_byte() - node.start_position().column.min(node.start_byte());
        let next = signs.partition_point(|&at| at < line);
        signs.get(next).is_some_and(|&at| at < node.end_byte())
    };
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let found = matches!(
            node.kind(),
            "preproc_if"
                | "preproc_else"
                | "preproc_endif"
                | "preproc_region"
                | "preproc_endregion"
        );
        if found {
            out.push(node);
        }
        if !found && may_hold(node) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

/// The entities of a `compilation_unit`, or `None` if the file must stay
/// whole.
fn collect(root: Node, src: &str) -> Option<Vec<Item>> {
    // A byte order mark that is not at the start was moved there.
    if src.rfind('\u{feff}').is_some_and(|at| at > 0) {
        return None;
    }
    let file = File::read(root, src)?;
    let nodes = named_children(root);
    let scoped = nodes
        .iter()
        .position(|n| n.kind() == "file_scoped_namespace_declaration");
    let outer = &nodes[..scoped.unwrap_or(nodes.len())];
    let mut groups = scope(&file, outer, "", 1)?;
    for (kind, name) in [
        ("global_attribute", ATTRIBUTES),
        ("global_statement", STATEMENTS),
    ] {
        groups.extend(run(&file, &nodes, kind, name)?);
    }
    if let Some(at) = scoped {
        groups.push(file_namespace(&file, &nodes, at)?);
    }

    // One entity for everything between the first `#if` that no declaration
    // holds and the last `#endif`, widened to whole declarations.
    let held = |c: &Range<usize>| groups.iter().any(|g| g.start <= c.start && c.end <= g.end);
    let mut loose = file.conditionals.iter().filter(|c| !held(c));
    if let Some(first) = loose.next() {
        let mut region = first.start..loose.next_back().unwrap_or(first).end;
        loop {
            let before = region.clone();
            for g in &groups {
                if g.start < region.end && g.end > region.start {
                    region = region.start.min(g.start)..region.end.max(g.end);
                }
            }
            if region == before {
                break;
            }
        }
        if !file.owns_lines(region.start, region.end) {
            return None;
        }
        groups.retain(|g| g.end <= region.start || g.start >= region.end);
        let (kind, name) = (EntityKind::Constant, IF_REGION.to_string());
        groups.push(Group::one(kind, name, region.start, region.end));
    }
    Some(groups.into_iter().flat_map(|g| g.items).collect())
}

/// The declarations and directive lines among `nodes`, the children of the
/// file or of a namespace, named in block `prefix`. `None` if one shares a
/// line with other code.
fn scope(file: &File, nodes: &[Node], prefix: &str, depth: usize) -> Option<Vec<Group>> {
    let named = |name: &str| match prefix {
        "" => name.to_string(),
        _ => in_block(prefix, name),
    };
    let mut groups = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let span = file.span(nodes, i);
        let group = match node.kind() {
            "using_directive" | "extern_alias_directive" => {
                Group::one(EntityKind::Import, named(USINGS), span.start, span.end)
            }
            "namespace_declaration" => namespace(file, *node, span, prefix, depth)?,
            kind if is_type_declaration(kind) => {
                let Some(name) = type_name(*node, file.src) else {
                    continue;
                };
                split_type(file, *node, span, &named(&name), false)
            }
            kind => {
                let Some(line) = directive(file, *node, kind) else {
                    continue;
                };
                let name = named(&file.directive_name(&line));
                Group::one(EntityKind::Constant, name, line.start, line.end)
            }
        };
        if !file.owns_lines(group.start, group.end) {
            return None;
        }
        groups.push(group);
    }
    Some(groups)
}

/// Every node of `kind` in the file as one entity, comments between them
/// included; `Some(None)` if there is none. `None` if anything else stands
/// between two of them or on their lines, or an `#if` holds one.
fn run(file: &File, nodes: &[Node], kind: &str, name: &str) -> Option<Option<Group>> {
    let is = |n: &Node| n.kind() == kind;
    let (Some(first), Some(last)) = (nodes.iter().position(is), nodes.iter().rposition(is)) else {
        return Some(None);
    };
    let pure = nodes[first..=last]
        .iter()
        .all(|n| is(n) || is_comment(n.kind()));
    let (start, end) = (file.span(nodes, first).start, file.span(nodes, last).end);
    // A statement in an `#if` is in no order that the entities show.
    let conditional = file
        .conditionals
        .iter()
        .any(|c| c.start < end && c.end > start && !(start <= c.start && c.end <= end));
    if !pure || conditional || !file.owns_lines(start, end) {
        return None;
    }
    // With the blank lines after it, which git counts as unchanged lines
    // between two edits, one of them the last statement's.
    let rest = file.src.get(end..).unwrap_or_default();
    let next = end + (rest.len() - rest.trim_start().len());
    let end = line_start(file.src.as_bytes(), next).max(end);
    let (kind, name) = (EntityKind::Constant, name.to_string());
    Some(Some(Group::one(kind, name, start, end)))
}

/// The line of a directive that stands between members as an entity of its
/// own: any but `#if`, `#else` and `#endif`.
fn directive(file: &File, node: Node, kind: &str) -> Option<Range<usize>> {
    let own = kind.starts_with("preproc_")
        && !matches!(kind, "preproc_if" | "preproc_else" | "preproc_endif");
    own.then(|| file.directive_line(node))
}

/// A block namespace: its opening lines, what it holds, named in it, and its
/// closer.
/// One whole [`EntityKind::Type`] if it can't be split.
fn namespace(
    file: &File,
    node: Node,
    span: Range<usize>,
    prefix: &str,
    depth: usize,
) -> Option<Group> {
    let name = field_text(node, "name", file.src)?;
    let label = block_scope(prefix, &format!("namespace {}", key(name)));
    let whole = Group::one(EntityKind::Type, label.clone(), span.start, span.end);
    let Some(body) = node.child_by_field_name("body") else {
        return Some(whole);
    };
    let nodes = named_children(body);
    let opener = span.start..file.end_with_comments(body.start_byte() + 1, &nodes);
    let closer = body.end_byte().saturating_sub(1);
    if depth > MAX_BLOCK_DEPTH
        || !file.owns_lines(opener.start, opener.end)
        || !file.owns_lines(closer, span.end)
    {
        return Some(whole);
    }
    let Some(groups) = scope(file, &nodes, &label, depth + 1) else {
        return Some(whole);
    };
    let head = span.start..body.start_byte();
    if file.splits_conditional(&span, &parts(head, &groups)) {
        return Some(whole);
    }
    let end = format!("{label}{NAMESPACE_END}");
    let mut items = Group::one(EntityKind::Constant, label, opener.start, opener.end).items;
    items.extend(groups.into_iter().flat_map(|g| g.items));
    items.extend(Group::one(EntityKind::Constant, end, closer, span.end).items);
    Some(Group { items, ..whole })
}

/// `head` and the spans of `groups`.
fn parts(head: Range<usize>, groups: &[Group]) -> Vec<Range<usize>> {
    std::iter::once(head)
        .chain(groups.iter().map(|g| g.start..g.end))
        .collect()
}

/// `namespace N;` at `nodes[at]` and the rest of the file, which it holds.
/// The grammar leaves comments and directives after the last type beside it.
fn file_namespace(file: &File, nodes: &[Node], at: usize) -> Option<Group> {
    let node = nodes[at];
    let mut cursor = node.walk();
    let semicolon = node.children(&mut cursor).find(|c| c.kind() == ";")?;
    let mut inner = named_children(node);
    inner.retain(|n| n.start_byte() >= semicolon.end_byte());
    inner.extend(&nodes[at + 1..]);

    let start = file.span(nodes, at).start;
    let opener_end = file.end_with_comments(semicolon.end_byte(), &inner);
    let name = || FILE_NAMESPACE.to_string();
    if !file.owns_lines(start, opener_end) {
        return None;
    }
    let mut groups = scope(file, &inner, "", 1)?;
    for item in groups.iter_mut().flat_map(|g| &mut g.items) {
        // Not one of the usings above the namespace.
        if item.kind == EntityKind::Import && item.name == USINGS {
            item.name = in_block(FILE_NAMESPACE, USINGS);
        }
    }
    let end = inner.last().map_or(opener_end, |n| {
        opener_end.max(n.start_byte() + text(*n, file.src).trim_end().len())
    });
    let head = start..semicolon.end_byte();
    if file.splits_conditional(&(start..end), &parts(head, &groups)) {
        return Some(Group::one(EntityKind::Type, name(), start, end));
    }
    let mut items = Group::one(EntityKind::Constant, name(), start, opener_end).items;
    items.extend(groups.into_iter().flat_map(|g| g.items));
    Some(Group { start, end, items })
}

/// Split a type into its header (up to its first member), one
/// [`EntityKind::Method`] per member and one per directive line between
/// them. A type of the file or a namespace has a [`EntityKind::Class`]
/// header, or is one [`EntityKind::Type`] if it can't be split; a `nested`
/// one is a member, whole or its header, and its own nested types stay whole.
fn split_type(file: &File, node: Node, span: Range<usize>, name: &str, nested: bool) -> Group {
    let one = |kind| {
        let kind = if nested { EntityKind::Method } else { kind };
        Group::one(kind, name.to_string(), span.start, span.end)
    };
    let Some(body) = node.child_by_field_name("body") else {
        // A delegate, or a type that ends in `;`.
        let delegate = node.kind() == "delegate_declaration";
        return one(if delegate {
            EntityKind::Type
        } else {
            EntityKind::Class
        });
    };
    let members = named_children(body);
    if node.kind() == "enum_declaration" && !clear_values(&members, file.src) {
        return one(EntityKind::Type);
    }
    let mut groups: Vec<Group> = Vec::new();
    for (i, member) in members.iter().enumerate() {
        let mut m_span = file.span(&members, i);
        let kind = member.kind();
        let group = if let Some(line) = directive(file, *member, kind) {
            let m_name = format!("{name}.{}", file.directive_name(&line));
            Group::one(EntityKind::Method, m_name, line.start, line.end)
        } else if let Some(m_name) = member_name(*member, file.src) {
            let m_name = format!("{name}.{m_name}");
            if kind == "enum_member_declaration" {
                // The member owns its comma, and a comment after that.
                let end = member.end_byte();
                let rest = file.src.get(end..).unwrap_or_default();
                if rest.trim_start_matches([' ', '\t']).starts_with(',') {
                    let comma = end + rest.find(',').unwrap_or(0) + 1;
                    m_span.end = file.end_with_comments(comma, &members[i + 1..]);
                }
            }
            if is_type_declaration(kind) && !nested {
                split_type(file, *member, m_span, &m_name, true)
            } else {
                Group::one(EntityKind::Method, m_name, m_span.start, m_span.end)
            }
        } else {
            continue;
        };
        if !file.owns_lines(group.start, group.end) {
            return one(EntityKind::Type);
        }
        groups.push(group);
    }
    if file.splits_conditional(&span, &parts(span.start..body.start_byte(), &groups)) {
        return one(EntityKind::Type);
    }
    let mut out = one(EntityKind::Class);
    if let (Some(first), Some(header)) = (groups.first(), out.items.first_mut()) {
        header.end = line_start(file.src.as_bytes(), first.start);
    }
    out.items.extend(groups.into_iter().flat_map(|g| g.items));
    out
}

/// Whether an enum can be split into its members: each has a value, and no
/// two the same. Members without one count on from the member before, so an
/// added member would change those after it; and two sides that each add a
/// member with the next free value clash though the names differ.
fn clear_values(members: &[Node], src: &str) -> bool {
    let mut seen = HashSet::new();
    members
        .iter()
        .filter(|m| m.kind() == "enum_member_declaration")
        .all(|m| field_text(*m, "value", src).is_some_and(|v| seen.insert(enum_value(v))))
}

/// An enum value to compare: the number for a literal or a shift of two
/// (`8`, `0x8`, `1 << 3`), else its text without spaces.
fn enum_value(raw: &str) -> Result<u64, String> {
    let number = |s: &str| {
        let s = s.trim().replace('_', "").to_ascii_lowercase();
        let s = s.trim_end_matches(['u', 'l']);
        match (s.strip_prefix("0x"), s.strip_prefix("0b")) {
            (Some(hex), _) => u64::from_str_radix(hex, 16).ok(),
            (_, Some(bits)) => u64::from_str_radix(bits, 2).ok(),
            _ => s.parse().ok(),
        }
    };
    let value = match raw.split_once("<<") {
        Some((one, by)) => number(one)
            .zip(number(by))
            .filter(|(_, by)| *by < 64)
            .map(|(one, by)| one << by),
        None => number(raw),
    };
    value.ok_or_else(|| raw.split_whitespace().collect())
}

/// A type's name, with the number of its type parameters as `typeof` writes
/// it: `C`, `C<>`, `C<,>`.
fn type_name(node: Node, src: &str) -> Option<String> {
    let name = field_text(node, "name", src)?;
    let params = named_children(node)
        .into_iter()
        .find(|c| c.kind() == "type_parameter_list")
        .map_or(0, |list| {
            named_children(list)
                .iter()
                .filter(|p| p.kind() == "type_parameter")
                .count()
        });
    Some(match params {
        0 => name.to_string(),
        n => format!("{name}<{}>", ",".repeat(n - 1)),
    })
}

/// The key of a type-body node that is a member, `None` for any other.
fn member_name(member: Node, src: &str) -> Option<String> {
    let children = || named_children(member);
    let has = |token: &str| {
        let mut cursor = member.walk();
        let found = member
            .children(&mut cursor)
            .any(|c| c.kind() == token || c.kind() == "modifier" && text(c, src) == token);
        found
    };
    let name = || field_text(member, "name", src);
    let checked = if has("checked") { "checked " } else { "" };
    let own = match member.kind() {
        "method_declaration" | "property_declaration" | "event_declaration" => name()?.to_string(),
        "enum_member_declaration" => name()?.to_string(),
        "constructor_declaration" if has("static") => format!("static {}", name()?),
        "constructor_declaration" => name()?.to_string(),
        "destructor_declaration" => format!("~{}", name()?),
        // `int a = 1, b;` is named by its first declarator.
        "field_declaration" | "event_field_declaration" => {
            let list = children()
                .into_iter()
                .find(|c| c.kind() == "variable_declaration")?;
            let first = named_children(list)
                .into_iter()
                .find(|c| c.kind() == "variable_declarator")?;
            field_text(first, "name", src)?.to_string()
        }
        "indexer_declaration" => "this[]".to_string(),
        "operator_declaration" => {
            format!("operator {checked}{}", field_text(member, "operator", src)?)
        }
        "conversion_operator_declaration" => {
            let way = if has("implicit") { "implicit" } else { "explicit" };
            format!("{way} operator {checked}{}", field_text(member, "type", src)?)
        }
        "extension_declaration" => {
            let (mut params, mut receiver) = ("", "");
            for c in children() {
                match c.kind() {
                    "type_parameter_list" => params = text(c, src),
                    "receiver_parameter" => receiver = text(c, src),
                    _ => {}
                }
            }
            format!("extension{params}({receiver})")
        }
        kind if is_type_declaration(kind) => type_name(member, src)?,
        // Comments and conditional directives stay in the gaps.
        _ => return None,
    };
    let interface = children()
        .into_iter()
        .find(|c| c.kind() == "explicit_interface_specifier")
        .map_or("", |c| text(c, src));
    Some(key(&format!("{interface}{own}")))
}

/// Whether an entity is a directive line, or stands for some.
fn is_directive(e: &Entity) -> bool {
    e.kind != EntityKind::Interstitial
        && e.name
            .rsplit(['.', BLOCK_SEP])
            .next()
            .is_some_and(|last| last.starts_with('#'))
}

/// Whether something is split in one version and whole in another, so that
/// its parts can't pair: the file, its `#if` region, a namespace, a type, or
/// a nested type (one without members counts as whole).
fn form_changed(versions: &[&[Entity]]) -> bool {
    let mut kinds: HashMap<&str, EntityKind> = HashMap::new();
    let mut whole: HashSet<&str> = HashSet::new();
    let mut split: HashSet<&str> = HashSet::new();
    let mut regions = HashSet::new();
    for version in versions {
        let mut region = [false; 2];
        let mut parents: HashSet<&str> = HashSet::new();
        for e in version.iter() {
            let name = family(&e.name);
            match e.kind {
                EntityKind::Class | EntityKind::Type | EntityKind::Constant => {
                    if *kinds.entry(name).or_insert(e.kind) != e.kind {
                        return true;
                    }
                    region[0] |= name == WHOLE_FILE;
                    region[1] |= name == IF_REGION;
                }
                EntityKind::Method => parents.extend(name.rsplit_once('.').map(|(p, _)| p)),
                _ => {}
            }
        }
        regions.insert(region);
        let members = version.iter().filter(|e| e.kind == EntityKind::Method);
        whole.extend(members.map(|e| family(&e.name)).filter(|n| !parents.contains(n)));
        split.extend(parents);
    }
    regions.len() > 1 || !whole.is_disjoint(&split)
}

/// Whether the merged file lacks or gained a directive, a block of usings or
/// a namespace against what a 3-way merge of their names gives.
fn frame_changed(inputs: [&[Entity]; 3], merged: &[Entity]) -> bool {
    fn frame(version: &[Entity]) -> HashSet<&str> {
        version
            .iter()
            .filter(|e| {
                matches!(e.kind, EntityKind::Import | EntityKind::Constant) || is_directive(e)
            })
            .map(|e| e.name.as_str())
            .collect()
    }
    let [base, ours, theirs] = inputs.map(frame);
    let merged = frame(merged);
    let all = base.iter().chain(&ours).chain(&theirs).chain(&merged);
    all.into_iter().any(|name| {
        let [b, o, t] = [&base, &ours, &theirs].map(|v| v.contains(name));
        merged.contains(name) != if o == b { t } else { o }
    })
}

/// Whether an entity stands on another side of a directive in the merged file
/// than a 3-way merge of the inputs says: outside a `#region` it was in, or
/// past a `#pragma warning restore`.
fn sides_swapped(inputs: [&[Entity]; 3], merged: &[Entity]) -> bool {
    if !merged.iter().any(is_directive) {
        return false;
    }
    let places = inputs.map(|version| {
        let named = version.iter().enumerate();
        named
            .filter(|(_, e)| e.kind != EntityKind::Interstitial)
            .map(|(i, e)| ((e.kind, e.name.as_str()), i))
            .collect::<HashMap<_, _>>()
    });
    let of = |e: &Entity| {
        places
            .each_ref()
            .map(|p| p.get(&(e.kind, e.name.as_str())).copied())
    };
    let known: Vec<_> = merged
        .iter()
        .filter(|e| e.kind != EntityKind::Interstitial)
        .map(|e| (is_directive(e), of(e)))
        .collect();
    known.iter().enumerate().any(|(d, (directive, at))| {
        *directive
            && known.iter().enumerate().any(|(e, (_, other))| {
                let after = |v: usize| Some(other[v]? > at[v]?);
                let want = match (after(0), after(1), after(2)) {
                    _ if d == e => return false,
                    (Some(b), Some(o), Some(t)) => Some(if o == b { t } else { o }),
                    // Both sides added one of the two, in different places.
                    (_, Some(o), Some(t)) if o != t => return true,
                    (_, o, t) => o.or(t),
                };
                want.is_some_and(|want| want != (e > d))
            })
    })
}

/// Whether a side added something right beside a directive, in its type or
/// namespace, that the other side removed: into a `#region`, or between a
/// `#pragma warning disable` and its `restore`.
fn stranded([base, ours, theirs]: [&[Entity]; 3], merged: &[Entity]) -> bool {
    fn directives(version: &[Entity]) -> HashSet<&str> {
        let found = version.iter().filter(|e| is_directive(e));
        found.map(|e| e.name.as_str()).collect()
    }
    fn parent(e: &Entity) -> &str {
        let name = family(&e.name);
        name.rfind(['.', BLOCK_SEP]).map_or("", |at| &name[..at])
    }
    let mut removed = directives(base);
    let left = directives(merged);
    removed.retain(|d| !left.contains(d));
    if removed.is_empty() {
        return false;
    }
    let known: HashSet<_> = base.iter().map(|e| (e.kind, e.name.as_str())).collect();
    [ours, theirs].iter().any(|side| {
        // By scope: the last directive, and whether something new follows it.
        let mut last: HashMap<&str, (Option<&str>, bool)> = HashMap::new();
        side.iter()
            .filter(|e| e.kind != EntityKind::Interstitial)
            .any(|e| {
                let (directive, added) = last.entry(parent(e)).or_default();
                if is_directive(e) {
                    let beside = *added && removed.contains(e.name.as_str());
                    (*directive, *added) = (Some(e.name.as_str()), false);
                    return beside;
                }
                let new = !known.contains(&(e.kind, e.name.as_str()));
                *added |= new;
                new && directive.is_some_and(|d| removed.contains(d))
            })
    })
}

/// Whether the merged file has its parts in an order C# rejects: `#define`,
/// then usings, then assembly attributes, then top-level statements or the
/// file-scoped namespace (no file has both), then types. The grammar accepts
/// any order.
fn out_of_order(merged: &[Entity]) -> bool {
    let mut reached: HashMap<&str, u8> = HashMap::new();
    merged.iter().any(|e| {
        let name = family(&e.name);
        let (block, last) = name.rsplit_once(BLOCK_SEP).unwrap_or(("", name));
        let (block, rank) = match e.kind {
            _ if last.starts_with("#define") || last.starts_with("#undef") => (block, 0),
            EntityKind::Import if block == FILE_NAMESPACE => ("", 4),
            EntityKind::Import => (block, 1),
            EntityKind::Constant if name == ATTRIBUTES => ("", 2),
            EntityKind::Constant if name == FILE_NAMESPACE || name == STATEMENTS => ("", 3),
            EntityKind::Class | EntityKind::Type => (block, 5),
            EntityKind::Constant if !is_directive(e) => (block, 5),
            _ => return false,
        };
        let reached = reached.entry(block).or_insert(rank);
        let back = rank < *reached;
        *reached = rank.max(*reached);
        back
    })
}

/// Whether a side made a type's code part of the top-level statements, or the
/// other way round, and the merged file has some of that code more or less
/// often than both sides' edits give. Its members are units in one version
/// and text of the statements in another, so one that the other side moved or
/// deleted looks gone from both, and the text still holds it.
fn carried_wrongly([base, ours, theirs, merged]: [(&[Entity], &str); 4]) -> bool {
    type Version<'a> = (&'a [Entity], &'a str);
    fn is_type(e: &Entity) -> bool {
        matches!(e.kind, EntityKind::Class | EntityKind::Type)
    }
    fn count(text: &str) -> HashMap<&str, usize> {
        let mut counts = HashMap::new();
        for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
            *counts.entry(word).or_default() += 1;
        }
        counts.remove("");
        counts
    }
    fn times(counts: &HashMap<&str, usize>, word: &str) -> usize {
        counts.get(word).copied().unwrap_or(0)
    }
    fn statements<'a>((entities, src): Version<'a>) -> &'a str {
        let found = entities.iter().find(|e| e.name == STATEMENTS);
        found.and_then(|e| src.get(e.span.clone())).unwrap_or("")
    }
    /// The code of the types of `a` that `b` lacks, members included.
    fn gone<'a>(a: Version<'a>, b: Version) -> Vec<&'a str> {
        let has: HashSet<&str> = b.0.iter().filter(|e| is_type(e)).map(|e| &*e.name).collect();
        let types = a.0.iter().filter(|e| is_type(e) && !has.contains(&*e.name));
        let names: HashSet<&str> = types.map(|e| &*e.name).collect();
        let within = |e: &Entity| match e.kind {
            EntityKind::Method => {
                let owners = e.name.match_indices('.').map(|(at, _)| &e.name[..at]);
                owners.into_iter().any(|owner| names.contains(owner))
            }
            _ => is_type(e) && names.contains(&*e.name),
        };
        let parts = a.0.iter().filter(|e| within(e));
        parts.filter_map(|e| a.1.get(e.span.clone())).collect()
    }

    // The words of code that left a type for the statements, or came from them.
    let mut carried: HashSet<&str> = HashSet::new();
    for side in [ours, theirs] {
        let (before, after) = (statements(base), statements(side));
        if before == after {
            continue;
        }
        let (lost, gained) = (gone(base, side), gone(side, base));
        if lost.is_empty() && gained.is_empty() {
            continue;
        }
        let (before, after) = (count(before), count(after));
        for (code, from, to) in [(lost, &before, &after), (gained, &after, &before)] {
            let words = code.into_iter().flat_map(|part| count(part).into_keys());
            carried.extend(words.filter(|w| times(to, w) > times(from, w)));
        }
    }
    if carried.is_empty() {
        return false;
    }
    let counts = [base, ours, theirs, merged].map(|(_, src)| count(src));
    carried.into_iter().any(|word| {
        let [b, o, t, m] = counts.each_ref().map(|c| times(c, word));
        // Both sides may have made the same edit.
        m + b != o + t && !(o == t && m == o)
    })
}

#[cfg(test)]
mod tests {
    use super::super::conformance::{
        assert_conflicts, assert_entity_merge, assert_rejects, assert_tiles, named,
    };
    use super::{ATTRIBUTES, STATEMENTS, WHOLE_FILE};
    use crate::line::{merge_lines, Labels};
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
    use crate::EntityKind::{self, Class, Constant, Import, Method, Type};
    use crate::Language;
    use std::path::{Path, PathBuf};

    fn csharp() -> Language {
        Language::from_name("csharp").expect("the csharp pack is registered")
    }

    fn fixtures() -> PathBuf {
        crate::test_support::manifest_dir().join("../../tests/fixtures")
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn merge(base: &str, ours: &str, theirs: &str) -> (MergeOutcome, MergeStrategy) {
        let opts = MergeOptions::default();
        let r = merge_files_report(Path::new("A.cs"), base, ours, theirs, &opts).expect("merge");
        (r.outcome, r.strategy)
    }

    /// Merges clean to `want` whichever side is ours, where lines conflict.
    fn assert_beats_lines(base: &str, ours: &str, theirs: &str, want: &str) {
        assert!(
            !merge_lines(base, ours, theirs, &Labels::default()).is_clean(),
            "lines merge this too:\n{ours}\n{theirs}"
        );
        assert_entity_merge("A.cs", base, ours, theirs, want);
    }

    fn assert_conflicts_both_ways(base: &str, ours: &str, theirs: &str) {
        assert_conflicts("A.cs", base, ours, theirs);
        assert_conflicts("A.cs", base, theirs, ours);
    }

    /// `src` with `old`, which it holds once, replaced.
    fn edit(src: &str, old: &str, new: &str) -> String {
        assert_eq!(src.matches(old).count(), 1, "{old:?} in {src}");
        src.replace(old, new)
    }

    fn names(src: &str) -> Vec<String> {
        named(csharp(), src).into_iter().map(|(_, n)| n).collect()
    }

    fn body<'s>(src: &'s str, name: &str) -> &'s str {
        let entities = assert_tiles(csharp(), src);
        let e = entities.iter().find(|e| e.name == name);
        &src[e.unwrap_or_else(|| panic!("no {name}")).span.clone()]
    }

    #[test]
    fn detected_by_extension() {
        for (path, want) in [
            ("Program.cs", Some(csharp())),
            ("src/A/B.CS", Some(csharp())),
            ("A.csproj", None),
            ("A.cshtml", None),
        ] {
            assert_eq!(Language::from_path(Path::new(path)), want, "{path}");
        }
        assert_eq!(csharp().name(), "csharp");
        assert!(csharp().nests_members());
    }

    #[test]
    fn sample_parses_into_entities_that_tile() {
        let src = read(&fixtures().join("csharp_sample.cs"));
        let n = |name: &str| format!("namespace Acme%2EShapes/{name}");
        let want: Vec<(EntityKind, String)> = [
            (Constant, "#nullable enable".to_string()),
            (Import, "import".to_string()),
            (Constant, ATTRIBUTES.to_string()),
            (Constant, "namespace Acme%2EShapes".to_string()),
            (Import, n("import")),
            (Class, n("IShape")),
            (Method, n("IShape.Area")),
            (Method, n("IShape.Name")),
            (Class, n("Color")),
            (Method, n("Color.Red")),
            (Method, n("Color.Green")),
            (Method, n("Color.Blue")),
            (Type, n("Order")),
            (Type, n("Compare<>")),
            (Class, n("Person")),
            (Class, n("Point")),
            (Method, n("Point.Length")),
            (Class, n("Window")),
            (Method, n("Window.Size")),
            (Class, n("Box")),
            (Method, n("Box.Value")),
            (Class, n("Box<>")),
            (Method, n("Box<>.#region State")),
            (Method, n("Box<>.Max")),
            (Method, n("Box<>.value")),
            (Method, n("Box<>.#endregion State")),
            (Method, n("Box<>.static Box")),
            (Method, n("Box<>.Box")),
            (Method, n("Box<>.~Box")),
            (Method, n("Box<>.Changed")),
            (Method, n("Box<>.Moved")),
            (Method, n("Box<>.Value")),
            (Method, n("Box<>.IShape%2EName")),
            (Method, n("Box<>.this[]")),
            (Method, n("Box<>.#pragma warning disable CS0618")),
            (Method, n("Box<>.Area")),
            (Method, n("Box<>.#pragma warning restore CS0618")),
            (Method, n("Box<>.Area#2")),
            (Method, n("Box<>.IDisposable%2EDispose")),
            (Method, n("Box<>.operator +")),
            (Method, n("Box<>.operator %2F")),
            (Method, n("Box<>.implicit operator bool")),
            (Method, n("Box<>.State")),
            (Method, n("Box<>.Node")),
            (Method, n("Box<>.Node.Depth")),
            (Method, n("Box<>.Node.Json")),
            (Method, n("Box<>.Node.Leaf")),
            (Class, n("Extensions")),
            (Method, n("Extensions.extension(string text)")),
            (Constant, n("namespace Inner")),
            (Class, n("namespace Inner/Box")),
            (Constant, n("namespace Inner end")),
            (Constant, "namespace Acme%2EShapes end".to_string()),
            (Constant, "namespace Other".to_string()),
            (Class, "namespace Other/Box".to_string()),
            (Constant, "namespace Other end".to_string()),
        ]
        .into();
        assert_eq!(named(csharp(), &src), want);
        // Comments and attributes come along.
        assert!(body(&src, &n("IShape")).starts_with("    /// <summary>\n"));
        assert!(body(&src, &n("Color")).starts_with("    // One of the colours.\n    [Flags]\n"));
        assert_eq!(body(&src, &n("Color.Red")), "        Red = 1, // warm\n");
        assert_eq!(
            csharp().display_name("method", &n("Box<>.IShape%2EName")).as_deref(),
            Some("namespace Acme.Shapes/Box<>.IShape.Name")
        );
    }

    #[test]
    fn edge_cases_tile() {
        for src in [
            "",
            "\u{feff}",
            "\n",
            "// only a comment\n",
            "/* block */\n/// doc\n",
            "class A { }",
            "class A { int x; int y; }",
            "class A { } class B { }\n",
            "class A;\nstruct B;\n",
            "class A\r\n{\r\n    void F() { }\r\n}\r\n",
            "\u{feff}using System;\r\nclass A { }",
            "namespace N;",
            "namespace N; class A { }",
            "namespace N { }\n",
            "namespace N { class A { } }\n",
            "namespace N\n{\n}\n",
            "using System;\nConsole.WriteLine(1);\nint F() => 1;\nclass A { }\n",
            "enum E { }\nenum F { A = 1, B = 2 }\n",
            "#if X\n#endif",
            "#region R\n#endregion",
            "#define X\nusing A;\n",
            "#endregion\n",
            "class A\n{\n    #region R\n}\n",
        ] {
            assert_tiles(csharp(), src);
        }
    }

    #[test]
    fn top_level_statements_are_one_entity() {
        let src = "using System;\n[assembly: X]\n// one\nOne(1);\n// two\nint F() => 1; // f\n\n// a\nclass A { }\n";
        assert_eq!(names(src), ["import", ATTRIBUTES, STATEMENTS, "A"]);
        assert_eq!(body(src, STATEMENTS), "// one\nOne(1);\n// two\nint F() => 1; // f\n\n");
        // An `#if` inside one statement is its own business.
        let src = "if (x)\n{\n#if X\n    One();\n#endif\n}\nTwo();\nclass A { }\n";
        assert_eq!(names(src), [STATEMENTS, "A"]);
        for whole in [
            "One();\nclass A { }\nTwo();\n",
            "One();\n#pragma warning disable\nTwo();\n",
            "One();\n#region R\nTwo();\n#endregion\n",
            "#if X\nOne();\n#endif\nclass A { }\n",
            "One();\n#if X\nTwo();\n#endif\nThree();\n",
            "One(); class A { }\n",
            "using System; One();\n",
            "namespace N;\nOne();\n",
            "class A { }\n[assembly: X]\nclass B { }\n[assembly: Y]\n",
        ] {
            if crate::parse::parse_entities(csharp(), whole).is_ok() {
                assert_eq!(names(whole), [WHOLE_FILE], "{whole}");
            } else {
                eprintln!("REJECTED {whole}");
            }
        }
    }

    /// Merges both ways round. A clean result must be in C#'s order and hold
    /// what the sides added on lines of their own, outside others' braces.
    /// Whether both were clean.
    fn merges_in_order(base: &str, ours: &str, theirs: &str) -> bool {
        let clean = [(ours, theirs), (theirs, ours)].map(|(o, t)| {
            let (MergeOutcome::Clean(text), how) = merge(base, o, t) else {
                return false;
            };
            let code = |l: &str| l.starts_with(|c: char| c.is_alphabetic() || c == '[');
            let rank = |l: &str| match l.split(' ').next() {
                Some("using") => 0,
                Some("[assembly:") => 1,
                Some("class") => 3,
                _ => 2,
            };
            let top: Vec<_> = text.lines().filter(|l| code(l)).map(rank).collect();
            assert!(top.is_sorted(), "{how:?}\n{text}");
            // A type's opening brace never has foreign top-level code after it.
            let mut open = false;
            for l in text.lines() {
                assert!(!(open && code(l)), "{how:?}\n{text}");
                open = l == "{" || open && l != "}";
            }
            true
        });
        clean == [true; 2]
    }

    const TWO: &str = "class A\n{\n    void F() { }\n}\n\nclass B\n{\n    void G() { }\n}\n";

    #[test]
    fn statements_stay_before_types() {
        let a = "class A\n{\n    void F() { }\n}\n\n";
        let b = "class B\n{\n    void G() { }\n}\n";
        let fields = "class Z\n{\n}\n\n";
        let method = "class Z\n{\n    void Q() { }\n}\n\n";
        for head in ["", "using System;\n\n", "Zero();\n\n", "using System;\n\nZero();\n\n"] {
            let base = format!("{head}{TWO}");
            let with = |types: &str| format!("{head}{types}");
            for added in [
                "var a = 1;\nRun(a);\n\n",
                "// says\nRun(1);\n\n",
                "int Local()\n{\n    return 1;\n}\n\n",
                "[assembly: X]\n\n",
            ] {
                if added.starts_with('[') && head.contains("Zero") {
                    continue;
                }
                let first = with(&format!("{added}{TWO}"));
                for other in [
                    format!("{fields}{TWO}"),
                    format!("{method}{TWO}"),
                    format!("{a}{method}{b}"),
                    format!("{TWO}\n{}", method.trim_end()) + "\n",
                    format!("using U;\n\n{TWO}"),
                    format!("[assembly: Y]\n\n{TWO}"),
                    // Deleted, moved, renamed.
                    b.to_string(),
                    format!("{b}\n{}", a.trim_end()) + "\n",
                    TWO.replace("class A", "class Renamed"),
                ] {
                    if head.contains("Zero") && other.starts_with(['u', '[']) {
                        continue;
                    }
                    merges_in_order(&base, &first, &with(&other));
                }
                // An edit inside a type is no reason to conflict.
                for (old, new) in [("F() { }", "F() { One(); }"), ("G() { }", "G() { One(); }")] {
                    let typed = edit(&base, old, new);
                    let want = edit(&first, old, new);
                    for (o, t) in [(&first, &typed), (&typed, &first)] {
                        assert_eq!(merge(&base, o, t).0, MergeOutcome::Clean(want.clone()));
                    }
                }
            }
            // Both add a statement.
            let one = with(&format!("One();\n\n{TWO}"));
            let two = with(&format!("Two();\n\n{TWO}"));
            merges_in_order(&base, &one, &two);
            assert!(merges_in_order(&base, &one, &one));
        }
        // Both first in the file, where lines conflict.
        for z in [fields, method] {
            let (s, z) = (format!("var a = 1;\nRun(a);\n\n{TWO}"), format!("{z}{TWO}"));
            let (outcome, _) = merge(TWO, &s, &z);
            assert_eq!(merges_in_order(TWO, &s, &z), z.starts_with(fields), "{outcome:?}");
        }
        // Two edits of the statements, and one against a type beside them.
        let base = format!("One();\nTwo();\nThree();\nFour();\n\n{TWO}");
        let ours = edit(&base, "One();\n", "One(1);\n");
        assert!(merges_in_order(&base, &ours, &edit(&base, "Four();\n", "Four();\nFive();\n")));
        assert!(merges_in_order(&base, &ours, &edit(&base, "F() { }", "F() { X(); }")));
assert_conflicts_both_ways(&base, &ours, &edit(&base, "One();\n", "One(2);\n"));
    }

    #[test]
    fn syntax_errors_fall_back_to_lines() {
        for bad in [
            "class A { void F( { } }\n",
            "class A {\n",
            "namespace N {\nclass A { }\n",
            "class A { int = 3; }\n",
        ] {
            assert_rejects(csharp(), bad);
        }
    }

    #[test]
    fn new_syntax_parses() {
        let src = "namespace N;\n\npublic class A(int size, [Tag] string name) : B(size)\n{\n    public required string Name { get; init; }\n\n    public int Size { get => field; set => field = value; }\n\n    int[] All(int[] b) => [1, 2, ..b];\n\n    string Raw() => \"\"\"\n        { #if \"quoted\" }\n        #region\n        \"\"\";\n\n    string Deep(int x) => $\"{{ {(x > 0 ? $\"{x}}}\" : \"}\")} }}\";\n\n    string Path => @\"C:\\\";\n}\n";
        let want = ["A", "A.Name", "A.Size", "A.All", "A.Raw", "A.Deep", "A.Path"];
        assert_eq!(names(src)[1..], want);
        // Braces, quotes and directive lookalikes in strings end no member.
        assert!(body(src, "A.Raw").ends_with("        \"\"\";\n"));
        // Two sides edit members right after such strings.
        let ours = edit(src, "=> @\"C:\\\"", "=> @\"D:\\\"");
        let theirs = edit(src, "$\"{{ {", "$\"{{ - {");
        let want = edit(&ours, "$\"{{ {", "$\"{{ - {");
        assert_entity_merge("A.cs", src, &ours, &theirs, &want);
    }

    /// Each `csharp_<case>` directory holds `base`, `ours` and `theirs`, and
    /// `expected.cs` or an `expect_conflict` marker. The shared corpus test
    /// runs them too.
    const CASES: &[(&str, bool)] = &[
        ("csharp_block_namespace_adds", true),
        ("csharp_file_namespace_adds", true),
        ("csharp_parallel_members", true),
        ("csharp_same_method", false),
        ("csharp_duplicate_add_same", true),
        ("csharp_duplicate_add_different", false),
        ("csharp_nested_adjacent_adds", true),
        ("csharp_if_block_beside", true),
        ("csharp_if_block_inside", false),
        ("csharp_region_adds", true),
    ];

    #[test]
    fn merge_driver_fixtures() {
        let on_disk = std::fs::read_dir(fixtures())
            .expect("fixture dir")
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir() && e.file_name().to_string_lossy().starts_with("csharp_"))
            .count();
        assert_eq!(on_disk, CASES.len(), "every fixture dir is listed in CASES");
        for (case, clean) in CASES {
            let dir = fixtures().join(case);
            let [base, ours, theirs] =
                ["base.cs", "ours.cs", "theirs.cs"].map(|f| read(&dir.join(f)));
            assert_eq!(dir.join("expect_conflict").exists(), !*clean, "{case}");
            if *clean {
                let want = read(&dir.join("expected.cs"));
                assert_entity_merge(&format!("{case}/A.cs"), &base, &ours, &theirs, &want);
            } else {
                assert_conflicts(&format!("{case}/A.cs"), &base, &ours, &theirs);
            }
        }
    }

    const BLOCK: &str = "using System;\n\nnamespace Acme.Web\n{\n    public class A\n    {\n        void F() { }\n    }\n}\n";
    const SCOPED: &str = "using System;\n\nnamespace Acme.Web;\n\npublic class A\n{\n    void F() { }\n}\n";

    #[test]
    fn classes_added_at_the_end_stay_in_the_namespace() {
        let class = |n: &str| format!("\n    class {n}\n    {{\n        int x;\n    }}\n");
        let end = "        void F() { }\n    }\n";
        let with = |added: &str| edit(BLOCK, end, &format!("{end}{added}"));
        // The merge puts theirs' class first, as for any language.
        let want = with(&format!("{}{}", class("C"), class("B")));
        assert_beats_lines(BLOCK, &with(&class("B")), &with(&class("C")), &want);
        assert_eq!(
            names(&want)[2..8],
            ["A", "A.F", "C", "C.x", "B", "B.x"].map(|n| format!("namespace Acme%2EWeb/{n}"))
        );

        let class = |n: &str| format!("\nclass {n}\n{{\n    int x;\n}}\n");
        let with = |added: &str| format!("{SCOPED}{added}");
        let want = with(&format!("{}{}", class("C"), class("B")));
        assert_beats_lines(SCOPED, &with(&class("B")), &with(&class("C")), &want);
        assert_eq!(names(&want)[1..], ["namespace", "A", "A.F", "C", "C.x", "B", "B.x"]);
    }

    #[test]
    fn equal_names_in_two_places_differ() {
        let src = "namespace N\n{\n    class C\n    {\n        int x;\n    }\n\n    class C<T>\n    {\n        int x;\n    }\n\n    class C<T, U> { }\n}\n\nnamespace M\n{\n    class C\n    {\n        int x;\n    }\n}\n";
        assert_eq!(
            names(src),
            [
                "namespace N",
                "namespace N/C",
                "namespace N/C.x",
                "namespace N/C<>",
                "namespace N/C<>.x",
                "namespace N/C<,>",
                "namespace N end",
                "namespace M",
                "namespace M/C",
                "namespace M/C.x",
                "namespace M end"
            ]
        );
    }

    #[test]
    fn members_added_at_the_end_of_a_class_merge() {
        let end = "        void F() { }\n";
        let with = |added: &str| edit(BLOCK, end, &format!("{end}{added}"));
        let (g, h) = ("\n        int G;\n", "\n        int H => 1;\n");
        assert_beats_lines(BLOCK, &with(g), &with(h), &with(&format!("{g}{h}")));
        // The same member with other code, on both sides.
        let (g1, g2) = ("\n        int G() => 1;\n", "\n        int G() => 2;\n");
        assert_conflicts_both_ways(BLOCK, &with(g1), &with(g2));
        // An overload on each side: numbered alike, so never paired wrongly.
        let (f1, f2) = (
            "\n        void F(int a) { a++; }\n",
            "\n        void F(string b) { b = null; }\n",
        );
        assert_conflicts_both_ways(BLOCK, &with(f1), &with(f2));
        // One method edited on both sides.
        assert_conflicts_both_ways(
            BLOCK,
            &edit(BLOCK, "F() { }", "F() { One(); }"),
            &edit(BLOCK, "F() { }", "F() { Two(); }"),
        );
    }

    #[test]
    fn usings_stay_where_they_are() {
        // The line merge inside the unit decides, as for Java's imports.
        let top = |added: &str| edit(BLOCK, "using System;\n", &format!("using System;\n{added}"));
        assert_conflicts_both_ways(BLOCK, &top("using A;\n"), &top("using B;\n"));
        // One in the namespace, one above it.
        let inside = edit(BLOCK, "Web\n{\n", "Web\n{\n    using B;\n\n");
        let want = edit(&inside, "using System;\n", "using System;\nusing A;\n");
        for (ours, theirs) in [(&top("using A;\n"), &inside), (&inside, &top("using A;\n"))] {
            assert_entity_merge("A.cs", BLOCK, ours, theirs, &want);
        }
        assert!(names(&want).contains(&"namespace Acme%2EWeb/import".to_string()));
        // A using and a type, each first in the namespace: never the type
        // before the using, which C# rejects.
        let class = edit(BLOCK, "Web\n{\n", "Web\n{\n    class Z { }\n\n");
        for (ours, theirs) in [(&class, &inside), (&inside, &class)] {
            if let (MergeOutcome::Clean(text), _) = merge(BLOCK, ours, theirs) {
                assert!(text.find("using B;") < text.find("class Z"), "{text}");
            }
        }
    }

    #[test]
    fn a_using_never_lands_below_a_type() {
        let base = "class A\n{\n    int x;\n}\n";
        let ours = format!("class Z\n{{\n    int z;\n}}\n\n{base}");
        for added in ["using System;\n\n", "#define X\n\n", "namespace N;\n\n"] {
            let theirs = format!("{added}{base}");
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                if let (MergeOutcome::Clean(text), _) = merge(base, o, t) {
                    assert!(text.starts_with(added), "{text}");
                }
            }
        }
    }

    const IF: &str = "class A\n{\n    void F() { }\n\n#if DEBUG\n    void G() { One(); }\n#else\n    void G() { Two(); }\n#endif\n\n    void H() { }\n}\n\nclass B\n{\n    int x;\n}\n";

    #[test]
    fn conditional_code_keeps_its_type_whole() {
        assert_eq!(names(IF), ["A", "B", "B.x"]);
        // In one member, it does not.
        let inside = "class A\n{\n    void F()\n    {\n#if DEBUG\n        One();\n#endif\n    }\n\n    int x;\n}\n";
        assert_eq!(names(inside), ["A", "A.F", "A.x"]);
        // Around the head of a member, it does; so it does in a namespace.
        for half in [
            "class A\n{\n#if X\n    public\n#else\n    private\n#endif\n    void F() { }\n\n    int x;\n}\n",
            "class A\n{\n#if X\n    void F(int a)\n#else\n    void F(long a)\n#endif\n    { }\n\n    int x;\n}\n",
            "class A\n{\n    int x;\n#if X\n#endif\n}\n",
            "class A\n{\n#if X\n#else\n    int y;\n#endif\n    int x;\n}\n",
        ] {
            assert_eq!(names(half), ["A"], "{half}");
        }
        let space = "namespace N\n{\n#if X\n    class A { }\n#endif\n    class B { }\n}\n";
        assert_eq!(named(csharp(), space), [(Type, "namespace N".to_string())]);
        let scoped = "namespace N;\n\n#if X\nclass A { }\n#endif\nclass B { }\n";
        assert_eq!(named(csharp(), scoped), [(Type, "namespace".to_string())]);
        // A nested type with such code stays whole in a type that is split.
        let nested = "class A\n{\n    class B\n    {\n#if X\n        int y;\n#endif\n        int z;\n    }\n\n    int x;\n}\n";
        assert_eq!(names(nested), ["A", "A.B", "A.x"]);
        // At the top of a file, the conditional part is one entity.
        let top = "using A;\n#if X\nusing B;\n#endif\n\nclass C { }\n\n#if Y\nclass D { }\n#endif\n\nclass E { }\n";
        assert_eq!(names(top), ["import", "#if region", "E"]);
        assert!(body(top, "#if region").ends_with("class D { }\n#endif\n"));
    }

    #[test]
    fn members_never_cross_a_conditional() {
        let in_if = edit(IF, "One(); }\n", "One(); }\n    void G2() { }\n");
        // Beside the block that the other side edits.
        let far = edit(IF, "    void H() { }\n", "    void H() { }\n\n    void I() { }\n");
        let want = edit(&far, "One(); }\n", "One(); }\n    void G2() { }\n");
        assert_entity_merge("A.cs", IF, &in_if, &far, &want);
        assert_entity_merge("A.cs", IF, &far, &in_if, &want);
        // At the same place inside it, and on both sides of its `#endif`.
        let also = edit(IF, "One(); }\n", "One(); }\n    void G3() { }\n");
        assert_conflicts_both_ways(IF, &in_if, &also);
        let base = edit(IF, "#endif\n\n", "#endif\n");
        let before = edit(&base, "Two(); }\n", "Two(); }\n    void G2() { }\n");
        let after = edit(&base, "#endif\n", "#endif\n    void G4() { }\n");
        let want = edit(&before, "#endif\n", "#endif\n    void G4() { }\n");
        assert_entity_merge("A.cs", &base, &before, &after, &want);
        assert_entity_merge("A.cs", &base, &after, &before, &want);
        // Another type of the file still merges member by member.
        let ours = edit(IF, "    int x;\n", "    int x;\n\n    int y;\n");
        let theirs = edit(IF, "    int x;\n", "    int x;\n\n    int z;\n");
        let want = edit(IF, "    int x;\n", "    int x;\n\n    int y;\n\n    int z;\n");
        assert_beats_lines(IF, &ours, &theirs, &want);
    }

    #[test]
    fn wrapping_members_in_a_conditional_is_never_lost() {
        let wrap = |src: &str, member: &str| edit(src, member, &format!("#if X\n{member}#endif\n"));
        // At the top, and in a nested type, whose form has no other sign.
        let nested = "class A\n{\n    class B\n    {\n        void F() { One(); }\n\n        void G() { Two(); }\n    }\n\n    int x;\n}\n";
        let top = "class B\n{\n    void F() { One(); }\n\n    void G() { Two(); }\n}\n";
        for (base, indent) in [(nested, "        "), (top, "    ")] {
            let f = format!("{indent}void F() {{ One(); }}\n");
            let g = format!("{indent}void G() {{ Two(); }}\n");
            let ours = wrap(base, &g);
            for theirs in [
                edit(base, &format!("{f}\n"), ""),
                edit(base, "One()", "Three()"),
                edit(base, &g, ""),
                edit(base, &g, &format!("{g}\n{indent}int z;\n")),
            ] {
                for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                    let (outcome, _) = merge(base, o, t);
                    let MergeOutcome::Clean(text) = outcome else {
                        continue;
                    };
                    assert_eq!(text.contains("One()"), theirs.contains("One()"), "{text}");
                    assert_eq!(text.contains("Three()"), theirs.contains("Three()"), "{text}");
                    assert_eq!(text.contains("int z;"), theirs.contains("int z;"), "{text}");
                    assert!(text.contains(&format!("#if X\n{g}#endif\n")), "{text}");
                }
            }
        }
    }

    const REGION: &str = "class A\n{\n    #region One\n\n    int a;\n\n    #endregion\n\n    #region Two\n\n    int b;\n\n    #endregion\n}\n";

    #[test]
    fn regions_and_pragmas_keep_their_members() {
        // At the end of the region on one side, after it on the other.
        let ours = edit(REGION, "    int a;\n", "    int a;\n\n    int a2;\n");
        let theirs = edit(REGION, "    int a;\n", "    int a;\n\n    int a3;\n");
        let want = edit(REGION, "    int a;\n", "    int a;\n\n    int a2;\n\n    int a3;\n");
        assert_beats_lines(REGION, &ours, &theirs, &want);

        let base = "class A\n{\n    int a;\n#pragma warning disable CS1\n    int b;\n#pragma warning restore CS1\n    int c;\n}\n";
        // Before the pragma on one side, after it on the other.
        let before = edit(base, "    int a;\n", "    int a;\n    int k;\n");
        let after = edit(base, "disable CS1\n", "disable CS1\n    int n;\n");
        let want = edit(&before, "disable CS1\n", "disable CS1\n    int n;\n");
        assert_entity_merge("A.cs", base, &before, &after, &want);
        assert_entity_merge("A.cs", base, &after, &before, &want);
        let nullable = base.replace("#pragma warning disable CS1", "#nullable disable");
        let nullable = nullable.replace("#pragma warning restore CS1", "#nullable restore");
        assert_eq!(names(&nullable), ["A", "A.a", "A.#nullable disable", "A.b", "A.#nullable restore", "A.c"]);
    }

    #[test]
    fn unpaired_regions_keep_the_file_whole() {
        for src in [
            "class A\n{\n    #region R\n    int a;\n}\n",
            "class A\n{\n    int a;\n    #endregion\n}\n",
            "#region R\n#if X\n#endregion\n#endif\nclass A { }\n",
            "class A { }\n\u{feff}class B { }\n",
        ] {
            assert_eq!(named(csharp(), src), [(Type, "#whole file".to_string())]);
        }
    }

    #[test]
    fn enums_split_only_with_clear_values() {
        let base = "enum E\n{\n    A = 1,\n    B = 2,\n}\n";
        assert_eq!(names(base), ["E", "E.A", "E.B"]);
        let with = |added: &str| edit(base, "    B = 2,\n", &format!("    B = 2,\n{added}"));
        let want = with("    C = 4,\n    D = 8,\n");
        assert_beats_lines(base, &with("    C = 4,\n"), &with("    D = 8,\n"), &want);
        // Both sides took the next value.
        for same in ["4", "0x4", "1 << 2", "0b_100u"] {
            assert_conflicts_both_ways(base, &with("    C = 4,\n"), &with(&format!("    D = {same},\n")));
        }
        // Implicit values depend on the order.
        let base = "enum E\n{\n    A,\n    B,\n}\n";
        assert_eq!(named(csharp(), base), [(Type, "E".to_string())]);
        let with = |added: &str| edit(base, "    B,\n", &format!("    B,\n{added}"));
        assert_conflicts_both_ways(base, &with("    C,\n"), &with("    D,\n"));
    }

    #[test]
    fn line_endings_and_a_byte_order_mark_survive() {
        for bom in ["", "\u{feff}"] {
            let to = |s: &str| format!("{bom}{}", s.replace('\n', "\r\n"));
            let end = "        void F() { }\n";
            let with = |added: &str| edit(BLOCK, end, &format!("{end}{added}"));
            let (g, h) = ("\n        int G;\n", "\n        int H;\n");
            let (ours, theirs) = (to(&with(g)), to(&with(h)));
            let want = to(&with(&format!("{g}{h}")));
            assert_entity_merge("A.cs", &to(BLOCK), &ours, &theirs, &want);
        }
        // Nothing goes before the mark.
        let base = format!("\u{feff}{BLOCK}");
        let ours = format!("\u{feff}#nullable enable\n{BLOCK}");
        let theirs = edit(&base, "void F() { }", "void F() { One(); }");
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let (MergeOutcome::Clean(text), _) = merge(&base, o, t) else {
                panic!("conflict");
            };
            assert_eq!(text, edit(&ours, "void F() { }", "void F() { One(); }"));
        }
    }

    const LIBRARY: &str = "#define TRACE\nusing System;\nusing System.IO;\n\n#if NET\nusing Net;\n#endif\n\nnamespace N\n{\n    using Inner;\n\n    /// <summary>A.</summary>\n    class A : I\n    {\n        #region Fields\n\n        int a = 1;\n        int b = 2; // two\n\n        #endregion\n\n#pragma warning disable CS1\n        void F() { One(); }\n#pragma warning restore CS1\n\n        void G()\n        {\n#if DEBUG\n            Two();\n#endif\n        }\n\n        void I.H() { Three(); }\n\n        class Nested\n        {\n            int n1;\n\n            int n2;\n        }\n    }\n\n    class A<T>\n    {\n        T t;\n    }\n\n#nullable disable\n    enum E\n    {\n        X = 1,\n        Y = 2,\n    }\n#nullable restore\n\n    namespace M\n    {\n        class A\n        {\n            int m;\n        }\n    }\n}\n\nnamespace O\n{\n    class C { }\n}\n";

    /// (what, by what)
    const LIBRARY_EDITS: &[(&str, &str)] = &[
        ("#define TRACE\n", "#define TRACE\n#define MORE\n"),
        ("using System.IO;\n", "using System.IO;\nusing U1;\n"),
        ("using System.IO;\n", ""),
        ("using Net;\n", "using Net;\nusing Net2;\n"),
        ("using Net;\n#endif\n", "using Net;\n#endif\nusing After;\n"),
        ("    using Inner;\n", "    using Inner;\n    using Inner2;\n"),
        ("    /// <summary>A.</summary>\n", "    class New1 { }\n\n    /// <summary>A.</summary>\n"),
        ("class A : I\n", "class A : I, J\n"),
        ("    #region Fields\n\n", "    #region Fields\n\n        int first;\n"),
        ("int b = 2; // two\n", "int b = 2; // two\n        int b1;\n"),
        ("int b = 2; // two\n\n        #endregion\n", "int b = 2; // two\n\n        #endregion\n\n        int b2;\n"),
        ("        #region Fields\n\n        int a = 1;\n        int b = 2; // two\n\n        #endregion\n\n", ""),
        ("        int a = 1;\n", ""),
        ("        int a = 1;\n", "#if X\n        int a = 1;\n#endif\n"),
        ("disable CS1\n", "disable CS1\n        void F1() { }\n"),
        ("CS1\n        void F() { One(); }\n", "CS1\n        void F() { One(); }\n        void F2() { }\n"),
        ("#pragma warning disable CS1\n        void F() { One(); }\n#pragma warning restore CS1\n\n", ""),
        ("restore CS1\n", "restore CS1\n        void F3() { }\n"),
        ("One();", "One1();"),
        ("            Two();\n", "            Two();\n            Two2();\n"),
        ("        void I.H() { Three(); }\n\n", ""),
        ("Three();", "Four();"),
        ("            int n2;\n", "            int n2;\n\n            int n3;\n"),
        ("            int n1;\n\n", ""),
        ("            int n2;\n", "#if X\n            int n2;\n#endif\n"),
        ("            int n2;\n        }\n", "            int n2;\n        }\n\n        int last;\n"),
        ("        T t;\n", "        T t;\n\n        T u;\n"),
        ("    class A<T>\n    {\n        T t;\n    }\n\n", ""),
        ("#nullable disable\n", "    class New2 { }\n\n#nullable disable\n"),
        ("#nullable disable\n", "#nullable disable\n    class New3 { }\n"),
        ("        Y = 2,\n    }\n", "        Y = 2,\n    }\n    class New4 { }\n"),
        ("        Y = 2,\n", "        Y = 2,\n        Z = 4,\n"),
        ("        Y = 2,\n", "        Y = 2,\n        W = 4,\n"),
        ("            int m;\n        }\n", "            int m;\n        }\n\n        class New5 { }\n"),
        ("            int m;\n        }\n    }\n", "            int m;\n        }\n    }\n\n    class New6 { }\n"),
        ("            int m;\n        }\n    }\n}\n", "            int m;\n        }\n    }\n}\n\nclass New7 { }\n"),
        ("    class C { }\n", "    class C { }\n\n    class New8 { }\n"),
        ("namespace O\n{\n", "namespace O\n{\n    using InO;\n\n"),
        ("namespace O\n{\n", "namespace O\n{\n    class New9 { }\n\n"),
    ];

    const PROGRAM: &str = "using System;\n\n// Starts.\nvar x = One(1);\nTwo(x);\n\nint Twice(int n)\n{\n    return n * 2;\n}\n\n/// <summary>A.</summary>\nclass A\n{\n    void F() { }\n}\n\nclass B\n{\n    void G() { }\n}\n";

    const PROGRAM_EDITS: &[(&str, &str)] = &[
        ("using System;\n", "using System;\nusing U1;\n"),
        ("using System;\n", ""),
        ("using System;\n", "using System;\n[assembly: X]\n"),
        ("// Starts.\n", "Zero();\n\n// Starts.\n"),
        ("One(1);\n", "One(2);\n"),
        ("var x = One(1);\n", ""),
        ("Two(x);\n", "Two(x);\nThree();\n"),
        ("// Starts.\nvar x = One(1);\nTwo(x);\n\nint Twice(int n)\n{\n    return n * 2;\n}\n\n", ""),
        ("int Twice(int n)\n{\n    return n * 2;\n}\n\n", ""),
        ("n * 2", "n + n"),
        ("    return n * 2;\n}\n", "    return n * 2;\n}\n\nint Thrice(int n) => n * 3;\n"),
        ("    return n * 2;\n}\n", "    return n * 2;\n}\n\nLast();\n"),
        ("/// <summary>A.</summary>\n", "class New1 { }\n\n/// <summary>A.</summary>\n"),
        ("/// <summary>A.</summary>\n", "class New2\n{\n    void Q() { }\n}\n\n/// <summary>A.</summary>\n"),
        ("/// <summary>A.</summary>\n", "#pragma warning disable CS1\n/// <summary>A.</summary>\n"),
        ("/// <summary>A.</summary>\nclass A\n{\n    void F() { }\n}\n\n", ""),
        ("class A\n", "class Renamed\n"),
        ("F() { }", "F() { X(); }"),
        ("    void F() { }\n", "    void F() { }\n\n    void F2() { }\n"),
        ("class B\n", "class New3 { }\n\nclass B\n"),
        ("class B\n{\n    void G() { }\n}\n", ""),
        ("G() { }", "G() { X(); }"),
        ("    void G() { }\n}\n", "    void G() { }\n}\n\nclass New4 { }\n"),
    ];

    /// Two independent edits of one file, in every combination: a clean merge
    /// must be what making both edits by hand gives, blank lines aside.
    #[test]
    fn clean_merges_hold_both_edits_and_nothing_else() {
        all_pairs(LIBRARY, LIBRARY_EDITS);
        all_pairs(PROGRAM, PROGRAM_EDITS);
    }

    fn all_pairs(base: &str, edits: &[(&str, &str)]) {
        let squeeze = |s: &str| -> String {
            s.lines()
                .filter(|l| !l.trim().is_empty())
                .flat_map(|l| [l, "\n"])
                .collect()
        };
        let (mut better, mut wrong, mut needless) = (0, Vec::new(), Vec::new());
        for (i, a) in edits.iter().enumerate() {
            for b in edits.iter().skip(i + 1) {
                let (ours, theirs) = (edit(base, a.0, a.1), edit(base, b.0, b.1));
                // Each edit on top of the other, where its place is left.
                let on = |src: &str, e: &(&str, &str)| {
                    (src.matches(e.0).count() == 1).then(|| squeeze(&src.replace(e.0, e.1)))
                };
                let wants = [on(&ours, b), on(&theirs, a)];
                for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                    let (outcome, strategy) = merge(base, o, t);
                    let MergeOutcome::Clean(text) = outcome else {
                        // Never a conflict that lines don't have, but for a
                        // side that puts the first `#if` into a type: its
                        // members look deleted to the merge's checks.
                        let wraps = [a, b].iter().any(|e| e.1.contains("#if X"));
                        // Nor for a documented type renamed: a known bug of
                        // the engine, TypeScript too (ticket bug-yonk-conflicts-where-git-merges).
                        let renames = [a, b].iter().any(|e| e.1 == "class Renamed\n");
                        if !wraps && !renames && merge_lines(base, o, t, &Labels::default()).is_clean() {
                            needless.push(format!("{a:?}\n{b:?}\n{strategy:?}"));
                        }
                        continue;
                    };
                    // What lines alone merge clean is git's answer.
                    let line = merge_lines(base, o, t, &Labels::default());
                    if line.is_clean() && line.text == text {
                        continue;
                    }
                    // One edit deletes what the other does, and more.
                    let within = a.0.contains(b.0) && b.1.is_empty() && a.1.is_empty();
                    if within && squeeze(&text) == squeeze(&ours) {
                        continue;
                    }
                    better += usize::from(!line.is_clean());
                    if !wants.contains(&Some(squeeze(&text))) {
                        wrong.push(format!("{a:?}\n{b:?}\n{strategy:?}\n{text}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n\n"));
        assert!(needless.is_empty(), "lines merge these:\n{}", needless.join("\n\n"));
        assert!(better > 0);
    }
}
