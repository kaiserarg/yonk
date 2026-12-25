//! A statement one side added right beside one that the other side changed
//! (bead yonk-cw5k9.7):
//!
//! ```ts
//! let restore: (() => void) | undefined; // theirs changed the type
//! let started = false; // ours added this line
//! ```
//!
//! The line merge sees two rewrites of one place. In TypeScript and
//! JavaScript both are kept, in the order the adding side wrote them, when the
//! syntax tree shows that neither depends on the other. The same goes for an
//! entry added to an object beside entries the other side replaced.
//!
//! This is the riskiest kind of clean merge, so everything is an allowlist:
//! only simple declarations and calls ([`PLAIN`]) are read, and whatever is
//! not known to be safe stays a conflict:
//!
//! - both sides added something, or the changed part is not one statement;
//! - a comment, function, assignment, `await`, `return` or anything else that
//!   can leave the block or write a name;
//! - a name one statement declares or renames is in the other one;
//! - the two use a common name and the change is more than types or the
//!   declared name (`q.take(2)` beside a new `q.take()`);
//! - a call of another function (`lock()` made `unlock()`), which may be a
//!   deletion and a new statement;
//! - a name either statement uses is in a statement the other side changed
//!   elsewhere: on a changed line, or on any line of the statement when that
//!   declares it, writes it or uses it in a call.
//!
//! The order of the two never changes, so what is left is what git accepts
//! when an unchanged line stands between them.
//!
//! [`jsx`] is the same idea for JSX, where the lines are elements.

use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::{line, list_removals};
use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};

/// Conflict marker length used for the internal diff3 merge (as in
/// `same_statement`). Inputs with such a line are refused.
const MARKER: usize = 32;

/// Code to put before and after a unit so that it parses, tried in order:
/// nothing, a class around a method, then the end of a test suite, whose
/// opening is a unit of its own (see [`Version::open`]).
const WRAPS: [(&str, &str); 3] = [("", ""), ("class yonk_w {\n", "\n}\n"), ("", "\n})\n")];

/// The named nodes a statement may be made of, besides those in a type
/// (see [`TYPES`]). None can write a name, leave the block or hide code.
const PLAIN: &[&str] = &[
    "lexical_declaration",
    "variable_declarator",
    "expression_statement",
    "identifier",
    "this",
    "property_identifier",
    "private_property_identifier",
    "member_expression",
    "subscript_expression",
    "optional_chain",
    "non_null_expression",
    "call_expression",
    "arguments",
    "string",
    "string_fragment",
    "escape_sequence",
    "number",
    "true",
    "false",
    "null",
    "undefined",
    "template_string",
    "template_substitution",
    "unary_expression",
    "binary_expression",
    "ternary_expression",
    "parenthesized_expression",
    "object",
    "pair",
    "shorthand_property_identifier",
    "array",
    "type_annotation",
    "type_arguments",
];

/// The named nodes a type may be made of, besides those in [`PLAIN`].
const TYPES: &[&str] = &[
    "type_identifier",
    "predefined_type",
    "literal_type",
    "union_type",
    "intersection_type",
    "array_type",
    "tuple_type",
    "generic_type",
    "nested_identifier",
    "nested_type_identifier",
    "parenthesized_type",
    "function_type",
    "formal_parameters",
    "type_query",
    "readonly_type",
];

/// Nodes that write a name, and the field the name is in.
const WRITES: &[(&str, &str)] = &[
    ("variable_declarator", "name"),
    ("assignment_expression", "left"),
    ("augmented_assignment_expression", "left"),
    ("assignment_pattern", "left"),
    ("object_assignment_pattern", "left"),
    ("update_expression", "argument"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("function_declaration", "name"),
    ("generator_function_declaration", "name"),
    ("class_declaration", "name"),
];

/// Names of functions that end the program or run code this rule can't read.
/// A statement with one anywhere is refused (`process.exit.call(process)`).
const LEAVES: &[&str] = &["exit", "abort", "eval"];

/// Merge `texts` (base, ours, theirs) of one unit whose line merge conflicts.
/// `Some` only when every conflict is a new statement or entry beside a
/// changed one and the two are independent.
pub(super) fn merge(
    texts: [&str; 3],
    _kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
) -> Option<String> {
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) {
        return None;
    }
    // The diff3 renderer ends a last line without newline with one; only
    // merge when the three agree on the final newline (add it, then drop it).
    let ends = texts.map(|s| s.is_empty() || s.ends_with('\n'));
    if ends[0] != ends[1] || ends[0] != ends[2] {
        return None;
    }
    let texts = texts.map(|s| [s, if ends[0] { "" } else { "\n" }].concat());
    let texts = texts.each_ref().map(String::as_str);
    let (mut merged, blocks) = blocks(texts, opts)?;
    {
        let [base, ours, theirs] = texts;
        let all = Version::parse_all(lang, [base, ours, theirs, &merged])?;
        if !blocks.iter().all(|b| b.independent(&all, opts)) {
            return None;
        }
    }
    if !ends[0] {
        merged.pop()?;
    }
    Some(merged)
}

/// One conflict: the side that added (1 ours, 2 theirs), what it added, the
/// base lines beside it, the other side's rewrite of those, and where the
/// joined text is in the result.
struct Block {
    adder: usize,
    first: bool,
    added: String,
    base: String,
    rewrite: String,
    at: Range<usize>,
}

/// A part of a line merge: merged text, or a conflict as `[base, ours, theirs]`.
pub(super) enum Region {
    Merged(String),
    Conflict([String; 3]),
}

/// The line merge of `texts`, conflicts and all. A part of a conflict can be
/// empty. `None` without a conflict, or when a line looks like a marker.
pub(super) fn regions(texts: [&str; 3], opts: &line::MergeOptions) -> Option<Vec<Region>> {
    let markers = ['<', '|', '=', '>'].map(|c| c.to_string().repeat(MARKER));
    let marker = |l: &str| markers.iter().position(|m| l.starts_with(m.as_str()));
    if texts.iter().any(|s| s.lines().any(|l| marker(l).is_some())) {
        return None;
    }
    let diff3 = line::MergeOptions {
        style: line::ConflictStyle::Diff3,
        marker_size: MARKER,
        ..*opts
    };
    let [b, o, t] = texts;
    let m = line::merge_lines_with_options(b, o, t, &line::Labels::default(), &diff3);
    let (mut out, mut text, mut conflicts) = (Vec::new(), String::new(), 0);
    let mut lines = m.text.split_inclusive('\n');
    while let Some(l) = lines.next() {
        match marker(l) {
            None => {
                text.push_str(l);
                continue;
            }
            Some(0) => {}
            Some(_) => return None,
        }
        let mut parts: [String; 3] = Default::default(); // ours, base, theirs
        let mut part = 0;
        loop {
            let l = lines.next()?;
            match marker(l) {
                None => parts.get_mut(part)?.push_str(l),
                Some(3) if part == 2 => break,
                Some(k) if k == part + 1 && k < 3 => part = k,
                Some(_) => return None,
            }
        }
        let [po, pb, pt] = parts;
        out.push(Region::Merged(std::mem::take(&mut text)));
        out.push(Region::Conflict([pb, po, pt]));
        conflicts += 1;
    }
    out.push(Region::Merged(text));
    (conflicts > 0 && conflicts == m.conflicts).then_some(out)
}

/// The line merge of `texts` with `join`'s text for every conflict. `None`
/// when it has none for one of them, or when the three disagree on the final
/// newline (the diff3 text always ends with one).
pub(super) fn join_regions(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    mut join: impl FnMut([&str; 3]) -> Option<String>,
) -> Option<String> {
    let ends = texts.map(|s| s.is_empty() || s.ends_with('\n'));
    if ends != [ends[0]; 3] {
        return None;
    }
    let texts = texts.map(|s| [s, if ends[0] { "" } else { "\n" }].concat());
    let mut out = String::with_capacity(texts[0].len());
    for region in regions(texts.each_ref().map(String::as_str), opts)? {
        match region {
            Region::Merged(text) => out.push_str(&text),
            Region::Conflict(parts) => {
                out.push_str(&join(parts.each_ref().map(String::as_str))?);
            }
        }
    }
    if !ends[0] {
        out.pop()?;
    }
    Some(out)
}

/// What `side` has besides `base`'s lines, all before or all after them, and
/// whether it comes first.
fn extra<'a>(base: &str, side: &'a str) -> Option<(&'a str, bool)> {
    let (added, first) = match (side.strip_suffix(base), side.strip_prefix(base)) {
        (Some(n), None) => (n, true),
        (None, Some(n)) => (n, false),
        _ => return None,
    };
    // `base` must start at the start of a line.
    ((!first || added.ends_with('\n')) && !added.trim().is_empty()).then_some((added, first))
}

/// The line merge of `texts` with every conflict joined, and the conflicts.
/// `None` when one of them has another shape.
fn blocks(texts: [&str; 3], opts: &line::MergeOptions) -> Option<(String, Vec<Block>)> {
    let mut out = String::with_capacity(texts[0].len());
    let mut found = Vec::new();
    for region in regions(texts, opts)? {
        let [pb, po, pt] = match region {
            Region::Merged(text) => {
                out.push_str(&text);
                continue;
            }
            Region::Conflict(parts) => parts,
        };
        // Without base lines both sides added something here.
        if [&po, &pb, &pt].iter().any(|p| p.trim().is_empty()) {
            return None;
        }
        let own = |side: &str| extra(&pb, side).map(|(added, first)| (added.to_owned(), first));
        let (adder, (added, first), rewrite) = match (own(&po), own(&pt)) {
            (Some(n), None) => (1, n, pt),
            (None, Some(n)) => (2, n, po),
            _ => return None,
        };
        // Lines the other versions have too may be moved, not new.
        let others = [texts[0], texts[3 - adder]];
        let known: HashSet<&str> = others
            .iter()
            .flat_map(|s| s.lines())
            .map(str::trim)
            .collect();
        if added
            .lines()
            .map(str::trim)
            .any(|l| !l.is_empty() && known.contains(l))
        {
            return None;
        }
        let start = out.len();
        for text in if first {
            [&added, &rewrite]
        } else {
            [&rewrite, &added]
        } {
            out.push_str(text);
        }
        found.push(Block {
            adder,
            first,
            added,
            base: pb,
            rewrite,
            at: start..out.len(),
        });
    }
    Some((out, found))
}

/// JSX lines that touch, in a unit of `files` (bead yonk-cw5k9.25): one side
/// changed the tags around an element and the other that element, or one
/// removed an element beside which the other added one.
///
/// ```tsx
/// <Panel>            // ours: `<Grid rows="auto">`
///   <List all />     // theirs: `<List />`
/// </Panel>           // ours: `</Grid>`
/// ```
///
/// [`list_removals::independent`] asks the whole files whether the two edits
/// have a name in common; then the conflict stays.
pub(super) fn jsx(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if !matches!(lang, Language::Tsx | Language::JavaScript) || !files[0].contains("</") {
        return None;
    }
    let mut trees = None;
    let merged = join_regions(texts, opts, |parts| {
        let trees = match &mut trees {
            Some(trees) => trees,
            none => none.insert(Trees::read(lang, files)?),
        };
        new_tags(lang, trees, parts).or_else(|| removed_sibling(trees, parts))
    })?;
    (list_removals::fits(lang, files[0], texts[0], &merged)
        && list_removals::independent(lang, files, None, opts)?)
    .then_some(merged)
}

/// The whole files, parsed without an error.
struct Trees<'a> {
    files: [&'a str; 3],
    trees: [Tree; 3],
}

impl<'a> Trees<'a> {
    fn read(lang: Language, files: [&'a str; 3]) -> Option<Self> {
        let [b, o, t] = files.map(|f| list_removals::parse(lang, f));
        Some(Self {
            files,
            trees: [b?, o?, t?],
        })
    }

    /// The children of one JSX element or fragment that make up `part`, whole
    /// lines of version `side`.
    fn siblings(&self, side: usize, part: &str) -> Option<Vec<Node<'_>>> {
        let at = only(self.files[side], part)?;
        let start = at.start + (part.len() - part.trim_start().len());
        let end = at.start + part.trim_end().len();
        let mut node = self.trees[side]
            .root_node()
            .descendant_for_byte_range(start, end)?;
        while start <= node.start_byte() || node.end_byte() <= end {
            node = node.parent()?;
        }
        if node.kind() != "jsx_element" {
            return None;
        }
        // Text between them is a child too, except line breaks.
        let found: Vec<Node> = named_children(node)
            .into_iter()
            .filter(|n| n.start_byte() < end && start < n.end_byte())
            .filter(|n| {
                n.kind() != "jsx_text"
                    || !self.files[side]
                        .get(n.byte_range())
                        .is_some_and(|t| t.trim().is_empty())
            })
            .collect();
        (found.first()?.start_byte() == start && found.last()?.end_byte() == end).then_some(found)
    }
}

/// The name of an element's tag; `None` for a fragment or another node.
fn tag<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let tag = match node.kind() {
        "jsx_element" => node.child_by_field_name("open_tag")?,
        "jsx_self_closing_element" => node,
        _ => return None,
    };
    src.get(tag.child_by_field_name("name")?.byte_range())
}

/// One side changed only the tags around an element, the other only that
/// element.
fn new_tags(lang: Language, trees: &Trees, parts: [&str; 3]) -> Option<String> {
    if parts.iter().any(|p| p.trim().is_empty()) {
        return None;
    }
    let [_] = trees.siblings(0, parts[0])?[..] else {
        return None;
    };
    // Each part as the opening tag, what is in it, the closing tag, and the
    // name of the only element in it.
    let split = |part: &str| -> Option<([String; 3], Option<String>)> {
        let src = ["(", part, ")"].concat();
        let tree = list_removals::parse(lang, &src)?;
        let start = src.len() - src.get(1..)?.trim_start().len();
        let end = 1 + part.trim_end().len();
        let mut node = tree.root_node().descendant_for_byte_range(start, end)?;
        while node.kind() != "jsx_element" {
            node = node.parent()?;
        }
        if node.byte_range() != (start..end) {
            return None;
        }
        let opened = node.child_by_field_name("open_tag")?.end_byte();
        let closed = node.child_by_field_name("close_tag")?.start_byte();
        let cut = |r: Range<usize>| src.get(r).map(str::to_owned);
        let inner = cut(opened..closed)?;
        let inside: Vec<Node> = named_children(node)
            .into_iter()
            .filter(|n| opened <= n.start_byte() && n.end_byte() <= closed)
            .filter(|n| {
                src.get(n.byte_range())
                    .is_some_and(|t| !t.trim().is_empty())
            })
            .collect();
        let name = match inside[..] {
            [only] => tag(only, &src).map(str::to_owned),
            _ => None,
        };
        Some(([cut(1..opened)?, inner, cut(closed..src.len() - 1)?], name))
    };
    let [(base, name), (ours, our_name), (theirs, their_name)] =
        [split(parts[0])?, split(parts[1])?, split(parts[2])?];
    // The same element, with the same line breaks and indentation around it.
    let around = |s: &str| {
        let head = s.len() - s.trim_start().len();
        (s[..head].to_owned(), s[s.trim_end().len()..].to_owned())
    };
    let tags = |x: &[String; 3]| (x[0].clone(), x[2].clone());
    if name.is_none()
        || name != our_name
        || name != their_name
        || around(&base[1]) != around(&ours[1])
        || around(&base[1]) != around(&theirs[1])
    {
        return None;
    }
    let (tagger, child) = if ours[1] == base[1] && tags(&theirs) == tags(&base) {
        (ours, theirs)
    } else if theirs[1] == base[1] && tags(&ours) == tags(&base) {
        (theirs, ours)
    } else {
        return None;
    };
    Some([&*tagger[0], &child[1], &tagger[2]].concat())
}

/// One side removed whole elements, the other added some right before or after
/// them: only the new ones stay.
fn removed_sibling(trees: &Trees, parts: [&str; 3]) -> Option<String> {
    let [base, ours, theirs] = parts;
    let (adder, side) = match (ours.is_empty(), theirs.is_empty()) {
        (true, false) => (2, theirs),
        (false, true) => (1, ours),
        _ => return None,
    };
    if base.trim().is_empty() {
        return None;
    }
    let (added, first) = extra(base, side)?;
    let mut tags = HashSet::new();
    for node in trees.siblings(0, base)? {
        tags.insert(tag(node, trees.files[0])?);
    }
    // Where the added lines are in the adding side; they may repeat others.
    let mut nodes = trees.siblings(adder, side)?;
    let whole = only(trees.files[adder], side)?;
    let edge = if first {
        whole.start + added.len()
    } else {
        whole.start + base.len()
    };
    nodes.retain(|n| (n.start_byte() < edge) == first);
    let src = trees.files[adder];
    for node in &nodes {
        if tag(*node, src).is_none() && !shown_or_null(*node) {
            return None;
        }
    }
    // The removed tag may live on in the new lines, or elsewhere in the side
    // that removed it: then it was moved.
    let remover = trees.files[3 - adder];
    let count = |text: &str, tag: &str| {
        text.match_indices(tag)
            .filter(|(at, _)| text[..*at].ends_with('<'))
            .filter(|(at, _)| !text[at + tag.len()..].starts_with(is_word))
            .count()
    };
    let kept = tags.iter().any(|t| {
        super::mentions(added, t) || count(remover, t) + count(base, t) > count(trees.files[0], t)
    });
    (!nodes.is_empty() && !kept).then(|| added.to_owned())
}

/// Whether `node` is `{cond ? <A /> : null}`.
fn shown_or_null(node: Node) -> bool {
    let [inner] = named_children(node)[..] else {
        return false;
    };
    let field = |name| {
        let mut node: Node = inner.child_by_field_name(name)?;
        while node.kind() == "parenthesized_expression" {
            let [only] = named_children(node)[..] else {
                return None;
            };
            node = only;
        }
        Some(node.kind())
    };
    node.kind() == "jsx_expression"
        && inner.kind() == "ternary_expression"
        && matches!(
            field("consequence"),
            Some("jsx_element" | "jsx_self_closing_element")
        )
        && field("alternative") == Some("null")
}

impl Block {
    /// Whether what one side added and what the other changed don't depend on
    /// each other. `all`: base, ours, theirs and the result.
    fn independent(&self, all: &[Version; 4], opts: &line::MergeOptions) -> bool {
        self.statements(all, opts)
            .or_else(|| self.entries(all, opts))
            .is_some()
    }

    /// Where the block is in base, the adding side, the other side and the
    /// result, and the added lines alone in the adding side.
    fn places(&self, all: &[Version; 4]) -> Option<([Range<usize>; 4], Range<usize>)> {
        let joined = if self.first {
            [&*self.added, &*self.base].concat()
        } else {
            [&*self.base, &*self.added].concat()
        };
        let in_adder = only(all[self.adder].text, &joined)?;
        let added = if self.first {
            in_adder.start..in_adder.start + self.added.len()
        } else {
            in_adder.end - self.added.len()..in_adder.end
        };
        let places = [
            only(all[0].text, &self.base)?,
            in_adder,
            only(all[3 - self.adder].text, &self.rewrite)?,
            self.at.clone(),
        ];
        Some((places, added))
    }

    /// `items` without the one next to the added ones, and that one.
    fn split<'t>(&self, mut items: Vec<Node<'t>>) -> Option<(Vec<Node<'t>>, Node<'t>)> {
        let kept = if self.first {
            items.pop()?
        } else {
            (!items.is_empty()).then(|| items.remove(0))?
        };
        (!items.is_empty()).then_some((items, kept))
    }

    /// Rule A: new statements beside one changed statement.
    fn statements(&self, all: &[Version; 4], opts: &line::MergeOptions) -> Option<()> {
        let (places, added_at) = self.places(all)?;
        let (base, adder, other) = (&all[0], &all[self.adder], &all[3 - self.adder]);
        let [old] = base.statements(&places[0])?[..] else {
            return None;
        };
        let [new] = other.statements(&places[2])?[..] else {
            return None;
        };
        let (_, beside) = self.split(adder.statements(&places[1])?)?;
        let (added, kept) = self.split(all[3].statements(&places[3])?)?;
        // Each side's own statement, whole, next to the added ones.
        if adder.src(beside)? != base.src(old)? || all[3].src(kept)? != other.src(new)? {
            return None;
        }
        // In such a place other units can use a name declared here.
        let part = base.open || old.parent()?.kind() == "program";
        let old = Statement::read(base, old)?;
        let new = Statement::read(other, new)?;
        let added: Vec<Statement> = added
            .into_iter()
            .map(|n| Statement::read(&all[3], n))
            .collect::<Option<_>>()?;

        // The names the change binds or replaces.
        let mut own: HashSet<&str> = old.declares.iter().chain(&new.declares).copied().collect();
        let kept = |a: Option<&str>, b: Option<&str>| a.is_some() && a == b;
        if !kept(old.declares, new.declares) && !kept(old.callee, new.callee) {
            let (from, to) = renamed(&old, &new)?;
            // The other side must be done with the old name.
            if words(other.text).contains(from) || (part && old.declares.is_some()) {
                return None;
            }
            own.extend([from, to]);
        }
        if !own.is_disjoint(&words(&self.added)) {
            return None;
        }
        let known: HashSet<&str> = words(base.text)
            .union(&words(other.text))
            .copied()
            .collect();
        if added
            .iter()
            .filter_map(|s| s.declares)
            .any(|n| part || known.contains(n))
        {
            return None;
        }

        let used: HashSet<&str> = added.iter().flat_map(|s| s.names.iter().copied()).collect();
        let changed: HashSet<&str> = old.names.union(&new.names).copied().collect();
        if !used.is_disjoint(&changed) && old.fixed != new.fixed {
            return None;
        }
        self.apart(
            all,
            opts,
            [&places[0], &added_at, &places[2]],
            &used,
            &(&changed | &own),
        )
    }

    /// Rule B: new `key: value,` entries of an object beside entries the other
    /// side replaced.
    fn entries(&self, all: &[Version; 4], opts: &line::MergeOptions) -> Option<()> {
        let (places, added_at) = self.places(all)?;
        let (base, adder, other) = (&all[0], &all[self.adder], &all[3 - self.adder]);
        let old = Entries::read(base, &places[0])?;
        let beside = Entries::read(adder, &places[1])?;
        let new = Entries::read(other, &places[2])?;
        let result = Entries::read(&all[3], &places[3])?;
        let added = Entries::read(adder, &added_at)?;
        // The same object in every version: all before its `{` is the same.
        if [&beside, &new, &result]
            .iter()
            .any(|e| e.opening != old.opening)
        {
            return None;
        }
        // Whole entries on both sides of the line between the two parts.
        if beside.pairs.len() != old.pairs.len() + added.pairs.len()
            || result.pairs.len() != new.pairs.len() + added.pairs.len()
        {
            return None;
        }
        let fresh: Vec<_> = new
            .pairs
            .iter()
            .filter(|p| !old.pairs.iter().any(|q| q.0 == p.0 && q.2 == p.2))
            .collect();
        if !fresh
            .iter()
            .copied()
            .chain(&added.pairs)
            .all(|p| simple(p.1))
        {
            return None;
        }
        // A key no other version has, and not another name for the same value.
        let clash = added.pairs.iter().any(|(key, _, value)| {
            old.keys.contains(key) || new.keys.contains(key) || fresh.iter().any(|p| p.2 == *value)
        });
        let unique: HashSet<&str> = result.keys.iter().copied().collect();
        if clash || unique.len() != result.keys.len() {
            return None;
        }
        let names = |version: &Version<'_>, nodes: &mut dyn Iterator<Item = Range<usize>>| {
            let mut out = HashSet::new();
            for range in nodes {
                out.extend(version.names(&range)?.iter().map(|s| (*s).to_owned()));
            }
            Some(out)
        };
        let used = names(adder, &mut added.pairs.iter().map(|p| adder.range(p.1)))?;
        let changed = names(other, &mut fresh.iter().map(|p| other.range(p.1)))?;
        let [used, changed] = [&used, &changed].map(|s| s.iter().map(String::as_str).collect());
        self.apart(
            all,
            opts,
            [&places[0], &added_at, &places[2]],
            &used,
            &changed,
        )
    }

    /// Whether the sides' other changes to the unit leave both alone: no
    /// name the added code uses (`used`) is on a line the other side changed
    /// elsewhere or written by the code around such a line, and none of the
    /// changed code (`changed`) for the lines the adding side did. `at`: this
    /// block's lines in base, the added ones in the adding side and the
    /// rewrite in the other.
    fn apart(
        &self,
        all: &[Version; 4],
        opts: &line::MergeOptions,
        [base_at, added_at, rewrite_at]: [&Range<usize>; 3],
        used: &HashSet<&str>,
        changed: &HashSet<&str>,
    ) -> Option<()> {
        let touched = |side: usize, skip: &Range<usize>, names: &HashSet<&str>| -> Option<bool> {
            let (base, side) = (&all[0], &all[side]);
            let (rows, side_rows) = (line_ranges(base.text), line_ranges(side.text));
            for (a, b) in line::diff_ranges(base.text, side.text, opts.diff_algorithm) {
                let hunks = [(base, &rows, a, base_at), (side, &side_rows, b, skip)];
                for (version, rows, lines, skip) in hunks {
                    for row in rows.get(lines)? {
                        let inside = skip.start <= row.start && row.end <= skip.end;
                        if !inside && !version.reach(row)?.is_disjoint(names) {
                            return Some(true);
                        }
                    }
                }
            }
            Some(false)
        };
        let clash =
            touched(3 - self.adder, rewrite_at, used)? || touched(self.adder, added_at, changed)?;
        (!clash).then_some(())
    }
}

/// One version of the unit, parsed. Ranges are bytes of `text`.
struct Version<'a> {
    text: &'a str,
    wrapped: String,
    tree: Tree,
    /// Bytes of `text` left out at its start, and put before it.
    cut: usize,
    pad: usize,
    /// Whether the unit is only the start of a block that goes on in others.
    open: bool,
}

impl<'a> Version<'a> {
    /// All four with the first wrap that all of them parse in.
    fn parse_all(lang: Language, texts: [&'a str; 4]) -> Option<[Self; 4]> {
        WRAPS.iter().find_map(|(before, after)| {
            let all: Vec<Self> = texts
                .iter()
                .map(|text| {
                    // A unit can start with the end of the block above it.
                    let code =
                        text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
                    let wrapped = [before, code, after].concat();
                    let tree = parse_with_tree(lang, &wrapped).ok()?.tree;
                    Some(Self {
                        text,
                        wrapped,
                        tree,
                        cut: text.len() - code.len(),
                        pad: before.len(),
                        open: before.is_empty() && !after.is_empty(),
                    })
                })
                .collect::<Option<_>>()?;
            all.try_into().ok()
        })
    }

    fn src(&self, node: Node) -> Option<&str> {
        self.wrapped.get(node.byte_range())
    }

    /// Where `node` is in `text`.
    fn range(&self, node: Node) -> Range<usize> {
        let shift = |at: usize| (at + self.cut).saturating_sub(self.pad);
        shift(node.start_byte())..shift(node.end_byte())
    }

    /// `range` of `text`, without the space around it, in the parsed text.
    fn trimmed(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let part = self.text.get(range.clone())?;
        let start = range.start + (part.len() - part.trim_start().len());
        let start = (start + self.pad).checked_sub(self.cut)?;
        Some(start..start + part.trim().len())
    }

    /// The smallest node of one of `kinds` around `range` (trimmed), and its
    /// children there, comments too, when they are whole.
    fn children(&self, range: &Range<usize>, kinds: &[&str]) -> Option<(Node<'_>, Vec<Node<'_>>)> {
        let mut node = self
            .tree
            .root_node()
            .descendant_for_byte_range(range.start, range.end)?;
        while !kinds.contains(&node.kind()) {
            node = node.parent()?;
        }
        let inside: Vec<Node> = named_children(node)
            .into_iter()
            .filter(|n| n.start_byte() < range.end && range.start < n.end_byte())
            .collect();
        let whole = inside
            .iter()
            .all(|n| range.start <= n.start_byte() && n.end_byte() <= range.end);
        (whole && inside.first()?.start_byte() == range.start).then_some((node, inside))
    }

    /// The statements that make up `range`: neighbours in one block.
    fn statements(&self, range: &Range<usize>) -> Option<Vec<Node<'_>>> {
        let range = self.trimmed(range)?;
        let (_, found) = self.children(&range, &["statement_block", "program"])?;
        (found.last()?.end_byte() == range.end).then_some(found)
    }

    /// The names (not of properties) that start in `range`.
    fn names(&self, range: &Range<usize>) -> Option<HashSet<&str>> {
        self.collect(range, false)
    }

    /// The names a change of the line `range` can matter to: those on it, and
    /// of the statements it is part of, which may start above it or end below
    /// it, those they declare, write or use in a call, nested blocks left out.
    fn reach(&self, range: &Range<usize>) -> Option<HashSet<&str>> {
        self.collect(range, true)
    }

    fn collect(&self, range: &Range<usize>, around: bool) -> Option<HashSet<&str>> {
        // Nothing but closers was cut.
        let at = |i: usize| (i + self.pad).saturating_sub(self.cut).max(self.pad);
        let range = at(range.start)..at(range.end);
        let mut out = HashSet::new();
        let mut work = vec![self.tree.root_node()];
        while let Some(node) = work.pop() {
            if node.end_byte() <= range.start || range.end <= node.start_byte() {
                continue;
            }
            if range.start <= node.start_byte() && is_name(node) {
                out.insert(name(self.src(node)?)?);
            }
            if around && !range.is_empty() {
                self.around(node, &range, &mut out)?;
            }
            work.extend(named_children(node));
        }
        Some(out)
    }

    /// Add the names that `node`, which has some of `range` in it, writes,
    /// and all it uses when it is a call, which may change them.
    fn around<'t>(
        &'t self,
        node: Node<'t>,
        range: &Range<usize>,
        out: &mut HashSet<&'t str>,
    ) -> Option<()> {
        let mut work: Vec<Node> = WRITES
            .iter()
            .filter(|(kind, _)| *kind == node.kind())
            .filter_map(|(_, field)| node.child_by_field_name(field))
            .collect();
        match node.kind() {
            "call_expression" | "new_expression" => work.push(node),
            // The header of a loop, not a line of its body.
            "for_in_statement" => {
                let body = node.child_by_field_name("body")?;
                if range.start < body.start_byte() {
                    work.extend(node.child_by_field_name("left"));
                }
            }
            _ => {}
        }
        while let Some(node) = work.pop() {
            if is_name(node) {
                out.insert(name(self.src(node)?)?);
            }
            if !matches!(node.kind(), "statement_block" | "class_body") {
                work.extend(named_children(node));
            }
        }
        Some(())
    }
}

/// Whether `node` is a name that isn't looked up in an object.
fn is_name(node: Node) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "this"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
    )
}

/// `text`, a name, unless it is written with escapes (`\u0061` is `a`).
fn name(text: &str) -> Option<&str> {
    (!text.contains('\\')).then_some(text)
}

/// One statement made of nodes this rule can read.
struct Statement<'a> {
    /// The name it declares; `None` for a call.
    declares: Option<&'a str>,
    /// What it calls; `None` for a declaration.
    callee: Option<&'a str>,
    /// Whether that is a method (`a.b` in `a.b()`), not one of a call's
    /// result (`a().b()`).
    method: bool,
    /// The names it uses, in types too, without the one it declares.
    names: HashSet<&'a str>,
    /// Its tokens, with whether each is a name.
    tokens: Vec<(&'a str, bool)>,
    /// Its tokens without types and the declared name.
    fixed: Vec<&'a str>,
}

impl<'a> Statement<'a> {
    fn read(version: &'a Version, node: Node<'a>) -> Option<Self> {
        if !version.src(node)?.ends_with(';') {
            return None;
        }
        let [inner] = named_children(node)[..] else {
            return None;
        };
        let (mut declares, mut callee, mut method) = (None, None, false);
        match (node.kind(), inner.kind()) {
            ("lexical_declaration", "variable_declarator") => {
                let bound = inner.child_by_field_name("name")?;
                if bound.kind() != "identifier" || !matches!(node.child(0)?.kind(), "let" | "const")
                {
                    return None;
                }
                declares = Some(bound);
            }
            ("expression_statement", "call_expression") => {
                let called = inner.child_by_field_name("function")?;
                let text = version.src(called)?;
                callee = Some(text);
                method = called.kind() == "member_expression" && !text.contains('(');
            }
            _ => return None,
        }
        let mut out = Self {
            declares: declares.map(|n| version.src(n)).unwrap_or_default(),
            callee,
            method,
            names: HashSet::new(),
            tokens: Vec::new(),
            fixed: Vec::new(),
        };
        let mut work = vec![(node, false)];
        while let Some((node, typed)) = work.pop() {
            let kind = node.kind();
            let typed = typed || matches!(kind, "type_annotation" | "type_arguments");
            if node.is_named() && !PLAIN.contains(&kind) && !(typed && TYPES.contains(&kind)) {
                return None;
            }
            if kind == "call_expression" {
                // `process['exit'](1)`: what is called can't be read.
                let mut called = vec![node.child_by_field_name("function")?];
                while let Some(part) = called.pop() {
                    if part.kind() == "subscript_expression" {
                        return None;
                    }
                    called.extend(named_children(part));
                }
            }
            if !node.is_named() && kind == "delete" {
                return None;
            }
            let named = is_name(node);
            let text = version.src(node)?;
            if LEAVES.contains(&text) {
                return None;
            }
            if named {
                name(text)?;
                if declares != Some(node) {
                    out.names.insert(text);
                }
            }
            // The text between its `${}` may be no node of its own.
            if kind == "template_string" {
                out.tokens.push((text, false));
                if !typed {
                    out.fixed.push(text);
                }
            }
            if node.child_count() == 0 {
                out.tokens.push((text, named));
                if !typed && declares != Some(node) {
                    out.fixed.push(text);
                }
                continue;
            }
            let mut cursor = node.walk();
            let children: Vec<Node> = node.children(&mut cursor).collect();
            work.extend(children.into_iter().rev().map(|n| (n, typed)));
        }
        Some(out)
    }
}

/// The one name `new` has in place of another in `old`, when that is all
/// that differs. What stays must tell that it is the same statement: the
/// method called, or a name in the declaration. `lock()` made `unlock()` may
/// be a deletion and a new statement, whose order would be a guess.
fn renamed<'a>(old: &Statement<'a>, new: &Statement<'a>) -> Option<(&'a str, &'a str)> {
    let same = if old.declares.is_some() {
        !old.names.is_disjoint(&new.names)
    } else {
        old.method && new.method
    };
    if !same || old.tokens.len() != new.tokens.len() {
        return None;
    }
    let mut found = None;
    for (a, b) in old.tokens.iter().zip(&new.tokens) {
        if a == b {
            continue;
        }
        let pair = (a.0, b.0);
        if !(a.1 && b.1) || found.is_some_and(|f| f != pair) {
            return None;
        }
        found = Some(pair);
    }
    found
}

/// The entries of an object in a part of one version.
struct Entries<'a> {
    /// The statement the object is in, up to the object's `{`.
    opening: &'a str,
    /// Key, value and the value's text of each entry in the part.
    pairs: Vec<(&'a str, Node<'a>, &'a str)>,
    /// Every key of the object.
    keys: Vec<&'a str>,
}

impl<'a> Entries<'a> {
    /// `None` unless `range` is whole `key: value,` entries, and the object
    /// has nothing but such entries with plain keys.
    fn read(version: &'a Version, range: &Range<usize>) -> Option<Self> {
        let range = version.trimmed(range)?;
        let (object, found) = version.children(&range, &["object"])?;
        // Only the last entry's comma follows it.
        let rest = version.wrapped.get(found.last()?.end_byte()..range.end)?;
        if rest.trim() != "," {
            return None;
        }
        let mut statement = object;
        while !matches!(statement.parent()?.kind(), "statement_block" | "program") {
            statement = statement.parent()?;
        }
        let entry = |pair: Node<'a>| -> Option<(&'a str, Node<'a>, &'a str)> {
            let field = |name| pair.child_by_field_name(name);
            let (key, value) = (field("key")?, field("value")?);
            // A comment in it is a third child.
            if pair.kind() != "pair" || named_children(pair).len() != 2 {
                return None;
            }
            let text = version.src(key)?;
            let text = match key.kind() {
                "property_identifier" => text,
                "string" => text.get(1..text.len().checked_sub(1)?)?,
                _ => return None,
            };
            (text != "__proto__").then_some(())?;
            Some((name(text)?, value, version.src(value)?))
        };
        let keys = named_children(object)
            .into_iter()
            .map(|n| Some(entry(n)?.0))
            .collect::<Option<_>>()?;
        Some(Self {
            opening: version
                .wrapped
                .get(statement.start_byte()..object.start_byte())?,
            pairs: found.into_iter().map(entry).collect::<Option<_>>()?,
            keys,
        })
    }
}

/// Whether `value` is a literal, a name or a path of names (`a.b.c`):
/// nothing that runs or has a comment in it.
fn simple(value: Node) -> bool {
    let mut node = value;
    while node.kind() == "member_expression" {
        let [object, property] = named_children(node)[..] else {
            return false;
        };
        if property.kind() != "property_identifier" {
            return false;
        }
        node = object;
    }
    matches!(
        node.kind(),
        "identifier" | "this" | "string" | "number" | "true" | "false" | "null" | "undefined"
    )
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Every word of `text`, in strings and comments too.
fn words(text: &str) -> HashSet<&str> {
    text.split(|c| !is_word(c))
        .filter(|w| !w.is_empty())
        .collect()
}

/// The byte range of each line of `text`.
fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    text.split_inclusive('\n')
        .map(|l| {
            let range = start..start + l.len();
            start = range.end;
            range
        })
        .collect()
}

/// Where `part`, whole lines, is in `text`; `None` if it isn't there once.
pub(super) fn only(text: &str, part: &str) -> Option<Range<usize>> {
    let mut found = text
        .match_indices(part)
        .filter(|(at, _)| *at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n'));
    let (at, _) = found.next()?;
    found.next().is_none().then(|| at..at + part.len())
}
