//! Key-by-key merge of a top-level object or dict literal (bead yonk-slg.23).
//!
//! Route tables, config objects and registries (`export const routes =
//! {...}`, `HANDLERS = {...}`) are one entity each, so two agents adding
//! different keys at the end of one used to conflict. When such a unit's
//! line merge conflicts, [`merge`] merges its entries by key instead:
//!
//! - keys added on both sides are kept, ours' then theirs', each after the
//!   base key it followed;
//! - a key changed on one side takes that side's entry;
//! - a key changed on both sides differently, added on both sides with
//!   different entries, or deleted on one side and changed on the other is
//!   a conflict on that entry only (multi-line literals; an inline literal
//!   keeps the line merge's conflict).
//!
//! Only plain keys count: identifiers, string literals without escapes and
//! decimal integers. A spread, a computed key, a method, a comment between
//! entries (but see below), a duplicate key or a key either side moved makes
//! [`merge`] return `None`, and the caller keeps its line merge. A clean result
//! is parsed again and must hold exactly the entries the merge meant to write.
//!
//! In a TS/JS object where every key has a comment on the lines directly above
//! it, as generated tables have, the comment is part of that key's entry. A
//! comment that may belong to more than one key (only some keys have one, a
//! blank line beside it, `#region`), or that shares a line with code, still
//! makes [`merge`] return `None`. An entry both sides changed is always a
//! conflict there. A comment may still be a heading or an end marker, so
//! [`merge`] also returns `None` if one moved to another key or if the comments
//! where both sides add keys suggest it ([`comments_stay`]). If the keys around
//! such a place are sorted, the new ones are put in sorted order
//! ([`sorted_at`]).
//!
//! A TS/JS unit can start with the end of the definition above it (the `}` of
//! an interface right above the constant). Those closers count as text before
//! the literal, merged like the rest of it.
//!
//! Go keyed composite literals (`map[string]T{"a": x}`, `Options{Name: x}`,
//! `&Options{Name: x}`), in a `var` of their own or as one spec of a
//! `var (...)` group (its own unit, see `go_parse`), merge the same
//! way but only without conflicts, except for the clash below: unless every
//! base key survives on both sides, no entry changed two ways and the type is
//! the same in all versions (`go_provable`), [`merge`] returns `None`.
//! gofmt pads the values of neighbouring entries to one column, so a new key
//! can re-pad the entries around it: padding after a key's colon is not a
//! change (`same_code`), and the merge is padded anew if both sides were
//! padded that way (`go_realign`). If one side spreads an inline literal over
//! lines, the entries the inline side adds get lines of their own too
//! (`go_spread`).
//! Unkeyed elements, slices and arrays never qualify, since position carries
//! meaning there. Map keys that aren't literals may hold one value under two
//! names, so literals keyed by `pkg.Name`, or by names in a `map[...]`, merge
//! only when at most one side changes which keys there are ([`GoKey`]).
//!
//! A map in a function literal merges this way too, in one shape only
//! (`returned`): the function is the sole argument of the call a `var` is set
//! to, `return` of one value is all it does, and the type is written
//! `map[...]`, as in `sync.OnceValue(func() map[string]T { return
//! map[string]T{...} })`. There a key both sides added is always a conflict,
//! even if the entries are alike.
//!
//! A key both sides added in different places merges clean by lines but is
//! then there twice: [`clashes`] catches that for any Go literal, and it is
//! kept once if both entries are alike. If they differ, only that entry
//! conflicts, where ours has it, provided that the rest merges as above and
//! taking either side of every conflict gives a literal that parses and holds
//! exactly the entries meant; else the whole unit conflicts. One unit can't
//! show whether `T{A: 1}` is a struct or a named map type, whose
//! variable keys may hold one value: `go_map_keys` reads the file's
//! declarations for that, and lists what it can't see.
//!
//! The literal scanner ([`literal`]) is shared with the list-append merge.
//!
//! [`named_additions`] is for TS/JS functions and methods, where an object is
//! an argument of a call: it keeps two different options added at one place,
//! and a renamed listener method's call beside a new one's.

use super::beside_statement::{join_regions, only as only_at};
use super::{list_removals, mentions};
use crate::line::{self, ConflictStyle, Labels};
use crate::parse::{canonical_name, known_name, named_children, parse_with_tree, Parsed};
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// Which literal a unit must hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    /// A TS/JS object literal, a Python dict or a Go keyed composite literal.
    Object,
    /// A TS/JS array literal or a Python list or tuple (`list_append`).
    List,
}

/// The `name` of an object in a list literal ([`item_name`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ItemName {
    /// A string whose value is its text, whichever quotes it has.
    Plain(String),
    /// Any other expression, without whitespace.
    Code(String),
    /// A string that isn't decoded here (escapes, prefixes, substitutions):
    /// it may equal any other name.
    Unsure,
}

/// One entry of a literal.
#[derive(Debug, Clone)]
pub(super) struct Item<'a> {
    /// Whitespace between the previous comma (or the opening bracket) and
    /// the entry.
    pub lead: &'a str,
    /// The entry's own text (`key: value`, or a list element), from the
    /// comments above it on if the literal is [`Literal::noted`].
    pub text: &'a str,
    /// The normalised key ([`Shape::Object`] only; empty for lists).
    pub key: String,
    /// The `name` of an object or dict in a list ([`Shape::List`] only).
    pub name: Option<ItemName>,
}

/// A unit whose first statement assigns one literal, cut at the literal's
/// brackets.
#[derive(Debug, Clone)]
pub(super) struct Literal<'a> {
    /// Everything up to and including the opening bracket.
    pub pre: &'a str,
    /// Whitespace after the opening bracket; the whole inside when empty.
    pub head: &'a str,
    pub items: Vec<Item<'a>>,
    /// After the last entry up to the closing bracket: an optional comma
    /// and whitespace.
    pub tail: &'a str,
    /// The closing bracket and everything after it.
    pub post: &'a str,
    /// A Python tuple: one element needs its trailing comma.
    pub tuple: bool,
    /// What the keys of a Go literal are; `None` without entries and in
    /// other languages.
    go_key: Option<GoKey>,
    /// A Go map returned from a function literal ([`returned`]).
    closure: bool,
    /// Every entry has a comment of its own above it (TS/JS objects only).
    noted: bool,
    /// The comments above each entry, if the literal is `noted`.
    notes: Vec<Vec<&'a str>>,
}

/// What a Go literal's keys are. One literal can't mix them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GoKey {
    /// A string or integer literal: different text is a different key.
    Basic,
    /// An identifier in a literal whose type isn't written as a map: a struct
    /// field, or a name if the type is a named map (see `go_map_keys`).
    Field,
    /// An identifier in a `map[...]` literal: a constant or a variable.
    Name,
    /// `pkg.Name`: a constant or a variable of another package.
    Selector,
}

/// The literal the first statement of `unit` assigns, if it is a top-level
/// `const`/`let`/`var` (optionally exported), Python module-level
/// assignment or Go `var` or `var (...)` spec ([`Shape::Object`] only) of a
/// `shape` literal whose entries are all plain and whose separators are bare
/// commas and whitespace. `None` on anything else, including a parse error.
pub(super) fn literal(lang: Language, unit: &str, shape: Shape) -> Option<Literal<'_>> {
    let go = lang == Language::Go;
    // A Go slice's elements have no keys, and `list_append` doesn't know Go.
    if lang != Language::Python && !is_ecma(lang) && !(go && shape == Shape::Object) {
        return None;
    }
    if go {
        let (parsed, src, offset) = go_parse(unit)?;
        return literal_in(lang, unit, &parsed, &src, offset, shape);
    }
    // The end of the definition above belongs to this unit when nothing
    // separates the two: `}` before `export const x = {`.
    if is_ecma(lang) && shape == Shape::Object {
        let code = unit.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
        let cut = unit.len() - code.len();
        if !blank(unit.get(..cut)?) {
            let parsed = parse_with_tree(lang, code).ok()?;
            let mut lit = literal_in(lang, code, &parsed, code, 0, shape)?;
            lit.pre = unit.get(..cut + lit.pre.len())?;
            return Some(lit);
        }
    }
    let parsed = parse_with_tree(lang, unit).ok()?;
    literal_in(lang, unit, &parsed, unit, 0, shape)
}

/// What [`go_parse`] puts before a spec of a `var (...)` group.
const GO_GROUP: &str = "var (\n";

/// The tree of a Go unit, the source it was parsed from (what the tree's
/// ranges index) and where `unit` starts in that source.
///
/// A spec of a `var (...)` group is a unit without the group around it. On
/// its own `x = T{}` reads as an assignment, `x *T = &T{}` as one to a
/// product and `x T = T{}` as a syntax error, so a unit that doesn't start
/// with a declaration is read inside a group, if it parses there.
pub(super) fn go_parse(unit: &str) -> Option<(Parsed, Cow<'_, str>, usize)> {
    let bare = parse_with_tree(Language::Go, unit).ok();
    let declares = bare.as_ref().is_some_and(|p| {
        named_children(p.tree.root_node())
            .into_iter()
            .find(|n| n.kind() != "comment")
            .is_some_and(|n| n.kind().ends_with("_declaration"))
    });
    if !declares {
        let src = format!("{GO_GROUP}{unit}\n)\n");
        if let Ok(parsed) = parse_with_tree(Language::Go, &src) {
            return Some((parsed, Cow::Owned(src), GO_GROUP.len()));
        }
    }
    bare.map(|parsed| (parsed, Cow::Borrowed(unit), 0))
}

/// [`literal`] on the parse of `src`, which holds `unit` from byte `offset`
/// on. The result borrows from `unit` only.
fn literal_in<'a>(
    lang: Language,
    unit: &'a str,
    parsed: &Parsed,
    src: &str,
    offset: usize,
    shape: Shape,
) -> Option<Literal<'a>> {
    let python = lang == Language::Python;
    let go = lang == Language::Go;
    // Where a node of `src` is in `unit`.
    let in_unit = |node: Node| {
        let r = node.byte_range();
        Some(r.start.checked_sub(offset)?..r.end.checked_sub(offset)?)
    };
    let root = parsed.tree.root_node();
    let (value, go_map) = if go {
        go_value(root)?
    } else {
        (assigned(root, python)?, false)
    };
    let tuple = value.kind() == "tuple";
    let ok_kind = match (shape, python) {
        (Shape::Object, false) if go => value.kind() == "literal_value",
        (Shape::Object, false) => value.kind() == "object",
        (Shape::Object, true) => value.kind() == "dictionary",
        (Shape::List, false) => value.kind() == "array",
        (Shape::List, true) => matches!(value.kind(), "list" | "tuple"),
    };
    if !ok_kind {
        return None;
    }
    let range = in_unit(value)?;
    // Brackets are one byte each: `{`/`}`, `[`/`]`, `(`/`)`.
    let (open, close) = (range.start + 1, range.end.checked_sub(1)?);
    if open > close {
        return None;
    }
    let mut items = Vec::new();
    let mut at = open;
    let mut seen = HashSet::new();
    let mut go_class = None;
    let may_note = is_ecma(lang) && shape == Shape::Object;
    // Where the comments above the next entry start, and the lead before them.
    let mut note: Option<(usize, &str)> = None;
    let mut above: Vec<&str> = Vec::new();
    let mut notes: Vec<Vec<&str>> = Vec::new();
    for child in named_children(value) {
        let r = in_unit(child)?;
        if r.start < at || r.end > close {
            return None;
        }
        let gap = unit.get(at..r.start)?;
        let lead = if items.is_empty() || note.is_some() {
            gap
        } else {
            gap.strip_prefix(',')?
        };
        if !blank(lead) {
            return None;
        }
        let comment = may_note && child.kind() == "comment";
        if (comment || note.is_some()) && lead.matches('\n').count() != 1 {
            return None;
        }
        if comment {
            let text = unit.get(r.clone())?;
            if marks_range(text) {
                return None;
            }
            above.push(text);
            note.get_or_insert((r.start, lead));
            at = r.end;
            continue;
        }
        let key = match shape {
            Shape::Object if go => {
                let (key, class) = go_key(child, src, go_map)?;
                if *go_class.get_or_insert(class) != class {
                    return None;
                }
                key
            }
            Shape::Object => key_of(child, src, python)?,
            Shape::List => {
                if matches!(
                    child.kind(),
                    "comment" | "spread_element" | "list_splat" | "parenthesized_list_splat"
                ) {
                    return None;
                }
                String::new()
            }
        };
        let name = match shape {
            Shape::Object => None,
            Shape::List => item_name(child, src, python),
        };
        if shape == Shape::Object && !seen.insert(key.clone()) {
            return None;
        }
        if note.is_some() {
            notes.push(std::mem::take(&mut above));
        }
        let (start, lead) = note.take().unwrap_or((r.start, lead));
        items.push(Item {
            lead,
            text: unit.get(start..r.end)?,
            key,
            name,
        });
        at = r.end;
    }
    // A comment below the last entry, or one that may head several entries.
    if note.is_some() || (!notes.is_empty() && notes.len() < items.len()) {
        return None;
    }
    let rest = unit.get(at..close)?;
    let (head, tail) = if items.is_empty() {
        (rest, "")
    } else {
        (items[0].lead, rest)
    };
    if !blank(tail.strip_prefix(',').unwrap_or(tail)) || !blank(head) {
        return None;
    }
    let closure = go
        && std::iter::successors(value.parent(), Node::parent).any(|n| n.kind() == "func_literal");
    Some(Literal {
        pre: unit.get(..open)?,
        head,
        items,
        tail,
        post: unit.get(close..)?,
        tuple,
        go_key: go_class,
        closure,
        noted: !notes.is_empty(),
        notes,
    })
}

/// Whether a comment opens or closes a range, so that it is about more than
/// the entry below it.
fn marks_range(comment: &str) -> bool {
    const MARKS: [&str; 13] = [
        "#region",
        "#endregion",
        "<editor-fold",
        "</editor-fold",
        "lint-disable",
        "lint-enable",
        "lint:disable",
        "lint:enable",
        "ignore-start",
        "ignore-end",
        "ignore start",
        "ignore stop",
        "ignore end",
    ];
    let words = comment.trim_start_matches(['/', '*', ' ', '\t']);
    ["region", "endregion"]
        .iter()
        .any(|w| words.split_ascii_whitespace().next() == Some(w))
        || MARKS.iter().any(|mark| {
            comment
                .match_indices(mark)
                .any(|(i, _)| !comment[i + mark.len()..].starts_with("-next-line"))
        })
}

fn assigned(root: Node, python: bool) -> Option<Node> {
    let stmt = named_children(root)
        .into_iter()
        .find(|n| n.kind() != "comment")?;
    if python {
        python_value(stmt)
    } else {
        ecma_value(stmt)
    }
}
fn is_ecma(lang: Language) -> bool {
    matches!(lang.name(), "typescript" | "tsx" | "javascript")
}

fn blank(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_whitespace())
}

/// The value of a TS/JS `const x = <value>` (optionally exported, with
/// `as const` or `satisfies T` after it), declaring one name.
fn ecma_value(stmt: Node) -> Option<Node> {
    let decl = if stmt.kind() == "export_statement" {
        stmt.child_by_field_name("declaration")?
    } else {
        stmt
    };
    if !matches!(decl.kind(), "lexical_declaration" | "variable_declaration") {
        return None;
    }
    let declarators = named_children(decl);
    let [d] = declarators.as_slice() else {
        return None;
    };
    if d.kind() != "variable_declarator" || d.child_by_field_name("name")?.kind() != "identifier" {
        return None;
    }
    let mut value = d.child_by_field_name("value")?;
    while matches!(value.kind(), "as_expression" | "satisfies_expression") {
        value = value.named_child(0)?;
    }
    Some(value)
}

/// The value of a Python `NAME = <value>` or `NAME: T = <value>`.
fn python_value(stmt: Node) -> Option<Node> {
    if stmt.kind() != "expression_statement" || stmt.named_child_count() != 1 {
        return None;
    }
    let assign = stmt.named_child(0).filter(|a| a.kind() == "assignment")?;
    if assign.child_by_field_name("left")?.kind() != "identifier" {
        return None;
    }
    assign.child_by_field_name("right")
}

/// The only node in `nodes` that isn't a comment.
fn only(nodes: Vec<Node>) -> Option<Node> {
    let mut code = nodes.into_iter().filter(|n| n.kind() != "comment");
    code.next().filter(|_| code.next().is_none())
}

/// The braces of the composite literal a Go `var x = T{...}` or `&T{...}`
/// assigns, or of the map literal a function literal in a call returns
/// ([`returned`]), and whether its type is written as a map. A `var (...)`
/// group must hold one spec. `None` for several names and slice or array types.
pub(super) fn go_value(root: Node) -> Option<(Node, bool)> {
    let decl = named_children(root)
        .into_iter()
        .find(|n| n.kind() != "comment")
        .filter(|n| n.kind() == "var_declaration")?;
    let mut spec = only(named_children(decl))?;
    if spec.kind() == "var_spec_list" {
        spec = only(named_children(spec))?;
    }
    let mut cursor = spec.walk();
    if spec.kind() != "var_spec" || spec.children_by_field_name("name", &mut cursor).count() != 1 {
        return None;
    }
    let values = named_children(spec.child_by_field_name("value")?);
    let [mut value] = values.as_slice() else {
        return None;
    };
    let closure = value.kind() == "call_expression";
    if closure {
        value = returned(value)?;
    }
    if value.kind() == "unary_expression" && value.child_by_field_name("operator")?.kind() == "&" {
        value = value.child_by_field_name("operand")?;
    }
    if value.kind() != "composite_literal" {
        return None;
    }
    let map = match value.child_by_field_name("type")?.kind() {
        "map_type" => true,
        "struct_type" | "type_identifier" | "qualified_type" | "generic_type" => false,
        _ => return None,
    };
    // A named type may be a struct, or a map declared elsewhere.
    if closure && !map {
        return None;
    }
    Some((value.child_by_field_name("body")?, map))
}

fn of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    (node.kind() == kind).then_some(node)
}

/// The one value returned by the function literal that is the sole argument of
/// `call`, if that `return` is the function's only statement.
fn returned(call: Node) -> Option<Node> {
    let func = only(named_children(call.child_by_field_name("arguments")?))?;
    let block = of_kind(func, "func_literal")?.child_by_field_name("body")?;
    let list = only(named_children(of_kind(block, "block")?))?;
    let stmt = only(named_children(of_kind(list, "statement_list")?))?;
    let values = only(named_children(of_kind(stmt, "return_statement")?))?;
    only(named_children(of_kind(values, "expression_list")?))
}

/// The key of a Go keyed element and what it is, if it is plain: a literal
/// written the one plain way, an identifier or `pkg.Name`. `map` says that the
/// literal's type is written as a map, so an identifier is no struct field.
fn go_key(entry: Node, src: &str, map: bool) -> Option<(String, GoKey)> {
    if entry.kind() != "keyed_element" {
        return None;
    }
    let parts = named_children(entry.child_by_field_name("key")?);
    let [key] = parts.as_slice() else {
        return None;
    };
    let text = src.get(key.byte_range())?;
    match key.kind() {
        "identifier" => {
            let class = if map { GoKey::Name } else { GoKey::Field };
            Some((text.to_owned(), class))
        }
        // Without layout or comments inside, so one key has one text.
        "selector_expression" => (key.child_by_field_name("operand")?.kind() == "identifier"
            && !text.contains(|c: char| c.is_whitespace() || c == '/'))
        .then(|| (text.to_owned(), GoKey::Selector)),
        "interpreted_string_literal" => {
            let inner = text.strip_prefix('"')?.strip_suffix('"')?;
            (!inner.contains('\\')).then(|| (inner.to_owned(), GoKey::Basic))
        }
        "int_literal" => plain_int(text).then(|| (text.to_owned(), GoKey::Basic)),
        _ => None,
    }
}

/// Whether `text` is a decimal integer written the one plain way.
fn plain_int(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'))
}

/// Whether the Go literals can merge without a conflict or a guess: the same
/// type everywhere (a new type may not fit the other side's new entry), every
/// base key kept on both sides (else a rename reads as a delete and an add),
/// no base entry changed two ways, and a key both sides added added alike.
/// With `clash` the last rule is off: the caller knows that git's clean line
/// merge holds such a key twice, and makes it a conflict on that entry.
/// The padding gofmt puts after a key's colon is not a change.
///
/// In a map returned from a function literal, a key both sides added is never
/// provable, whatever `clash` says and even if the entries are alike.
///
/// Keys that may be equal under two names need more, as the order of their
/// entries decides which one wins: at most one side may have changed the
/// sequence of keys. The merge then has exactly that side's sequence and is
/// safe whatever the keys hold. `go_map_keys::clashing` can't stand in for
/// this rule: it compares the units with their leading blank lines, which the
/// merge of a moved unit leaves out, so it may miss what is merged here.
fn go_provable(b: &Literal, o: &Literal, t: &Literal, clash: bool) -> bool {
    let [bt, ot, tt] = [b, o, t].map(|l| -> HashMap<&str, &str> {
        l.items.iter().map(|i| (i.key.as_str(), i.text)).collect()
    });
    if b.closure && ot.keys().any(|k| !bt.contains_key(k) && tt.contains_key(k)) {
        return false;
    }
    // Versions without entries have no class. The others must agree.
    let mut classes = [b, o, t].into_iter().filter_map(|l| l.go_key);
    let class = classes.next();
    if classes.any(|c| Some(c) != class) {
        return false;
    }
    let same_keys = |x: &Literal, y: &Literal| {
        let [x, y] = [x, y].map(|l| l.items.iter().map(|i| &i.key));
        x.eq(y)
    };
    let order_is_safe = match class {
        None | Some(GoKey::Basic | GoKey::Field) => true,
        Some(GoKey::Name | GoKey::Selector) => {
            same_keys(o, b) || same_keys(t, b) || same_keys(o, t)
        }
    };
    let same = |x: &str, y: &str| same_code(Language::Go, x, y);
    order_is_safe
        && b.pre == o.pre
        && b.pre == t.pre
        && bt.iter().all(|(k, base)| {
            matches!((ot.get(k), tt.get(k)), (Some(x), Some(y))
                if same(x, y) || same(base, x) || same(base, y))
        })
        && (clash
            || ot
                .iter()
                .filter(|(k, _)| !bt.contains_key(*k))
                .all(|(k, x)| tt.get(k).map_or(true, |y| same(x, y))))
}

/// The key, the padding after its colon and the value of a Go entry with a
/// plain key ([`go_key`]), byte for byte. `None` if the key isn't directly
/// followed by its colon.
fn go_split(text: &str) -> Option<(&str, &str, &str)> {
    let end = match text.strip_prefix('"') {
        // A plain key has no escapes, so the next quote closes it.
        Some(rest) => rest.find('"')? + 2,
        None => text.find(':')?,
    };
    let (key, rest) = (text.get(..end)?, text.get(end..)?.strip_prefix(':')?);
    // A comment before the colon may hold a colon of its own.
    if !key.starts_with('"') && key.contains(|c: char| c.is_whitespace() || c == '/') {
        return None;
    }
    let value = rest.trim_start_matches([' ', '\t']);
    let gap = rest.get(..rest.len() - value.len())?;
    Some((key, gap, value))
}

/// How many spaces gofmt puts after the colon of each entry, given as its
/// lead and text; `None` for an entry it doesn't align. Entries on
/// consecutive lines, one line each, align their values; a blank line or an
/// entry over several lines ends such a run. `None` for the whole literal if
/// a key is so long that gofmt also compares the lengths of the keys.
fn go_pads(entries: &[(&str, &str)]) -> Option<Vec<Option<usize>>> {
    /// gofmt's `smallSize`, in bytes.
    const SMALL_KEY: usize = 40;
    let mut pads = vec![None; entries.len()];
    // The entries of the current run, with the widths of their keys.
    let mut run: Vec<(usize, usize)> = Vec::new();
    let mut close = |run: &mut Vec<(usize, usize)>| {
        let widest = run.iter().map(|&(_, w)| w).max().unwrap_or(0);
        for (i, width) in run.drain(..) {
            if let Some(pad) = pads.get_mut(i) {
                *pad = Some(widest - width + 1);
            }
        }
    };
    for (i, &(lead, text)) in entries.iter().enumerate() {
        let key = go_split(text).map(|(key, ..)| key);
        if key.is_some_and(|k| k.len() > SMALL_KEY) {
            return None;
        }
        let lines = lead.matches('\n').count();
        let aligned = key.filter(|_| lines > 0 && !text.contains('\n'));
        if aligned.is_none() || lines > 1 {
            close(&mut run);
        }
        if let Some(key) = aligned {
            run.push((i, key.chars().count()));
        }
    }
    close(&mut run);
    Some(pads)
}

/// Whether `lit` is padded the way gofmt pads it.
fn go_aligned(lit: &Literal) -> bool {
    let entries: Vec<_> = lit.items.iter().map(|i| (i.lead, i.text)).collect();
    go_pads(&entries).is_some_and(|pads| {
        entries.iter().zip(pads).all(|(&(_, text), pad)| {
            let gap = go_split(text).map(|(_, gap, _)| gap);
            pad.map_or(true, |n| gap.is_some_and(|gap| is_pad(gap, n)))
        })
    })
}

fn is_pad(gap: &str, n: usize) -> bool {
    gap.len() == n && gap.bytes().all(|b| b == b' ')
}

/// Puts every merged entry on a line of its own if one side spread an inline
/// literal that way and the other kept it inline. Entries keep the leads they
/// have on the spread side (its blank lines); the others get the indentation of
/// its first entry. Only leads change, never an entry's text. Returns whether
/// it set them; does nothing if an entry conflicts.
fn go_spread<'a>([b, o, t]: [&Literal<'a>; 3], out: &mut [Out<'a>]) -> bool {
    // A newline inside an entry's own text doesn't count.
    let inline = |l: &Literal| {
        !l.head.contains('\n')
            && !l.tail.contains('\n')
            && l.items.iter().all(|i| !i.lead.contains('\n'))
    };
    let spread = |l: &Literal| !l.items.is_empty() && l.items.iter().all(|i| i.lead.contains('\n'));
    let multi = if spread(o) && inline(t) {
        o
    } else if spread(t) && inline(o) {
        t
    } else {
        return false;
    };
    if !inline(b) || out.iter().any(|e| matches!(e, Out::Conflict(..))) {
        return false;
    }
    // The first entry's line break and indentation, without blank lines.
    let Some(own_line) = multi.head.rfind('\n').and_then(|at| {
        let crlf = multi.head.get(..at)?.ends_with('\r');
        multi.head.get(at - usize::from(crlf)..)
    }) else {
        return false;
    };
    let leads: HashMap<&str, &'a str> = multi
        .items
        .iter()
        .skip(1)
        .filter_map(|i| Some((go_split(i.text)?.0, i.lead)))
        .collect();
    for e in out {
        if let Out::Clean(p) = e {
            let lead = go_split(&p.text).and_then(|(key, ..)| leads.get(key));
            p.lead = Some(lead.copied().unwrap_or(own_line));
        }
    }
    true
}

/// Pads the merged entries `out` the way gofmt would, if both sides were
/// padded that way. `head` and `default` are the leads [`render`] uses. Does
/// nothing if an entry no side touched would change: `untouched_lines_kept`
/// rejects such a merge. That can't happen if [`go_spread`] has `relaid` the
/// entries, since no line of an inline base holds just one of them.
fn go_realign([b, o, t]: [&Literal; 3], head: &str, default: &str, relaid: bool, out: &mut [Out]) {
    if !go_aligned(o) || !go_aligned(t) {
        return;
    }
    let mut entries = Vec::with_capacity(out.len());
    for (i, e) in out.iter().enumerate() {
        let Out::Clean(p) = e else { return };
        let lead = if i == 0 {
            head
        } else {
            p.lead.unwrap_or(default)
        };
        entries.push((lead, p.text.as_ref()));
    }
    let Some(pads) = go_pads(&entries) else {
        return;
    };
    let mut padded = Vec::new();
    for (i, (&(_, text), pad)) in entries.iter().zip(pads).enumerate() {
        let (Some(n), Some((key, gap, value))) = (pad, go_split(text)) else {
            continue;
        };
        if is_pad(gap, n) {
            continue;
        }
        padded.push((i, format!("{key}:{:n$}{value}", "")));
    }
    if padded.is_empty() {
        return;
    }
    let texts = [b, o, t].map(|l| -> HashSet<&str> { l.items.iter().map(|i| i.text).collect() });
    let untouched = |i: usize| {
        entries
            .get(i)
            .is_some_and(|(_, text)| texts.iter().all(|side| side.contains(text)))
    };
    if !relaid && padded.iter().any(|&(i, _)| untouched(i)) {
        return;
    }
    for (i, text) in padded {
        if let Some(Out::Clean(p)) = out.get_mut(i) {
            p.text = Cow::Owned(text);
        }
    }
}

/// The normalised key of an object entry, if it is plain: `a`, `"a"` and
/// `'a'` are all `a`; `1` and `"1"` both `1` (so mixing them can never
/// merge two keys silently).
fn key_of(entry: Node, src: &str, python: bool) -> Option<String> {
    let key = match entry.kind() {
        "shorthand_property_identifier" if !python => entry,
        "pair" => entry.child_by_field_name("key")?,
        _ => return None,
    };
    plain_key(key, src, python)
}
fn plain_key(key: Node, src: &str, python: bool) -> Option<String> {
    let kind = key.kind();
    let text = src.get(key.byte_range())?;
    match kind {
        // An escape can spell another key: `\u006b` is `k`.
        "shorthand_property_identifier" | "property_identifier" | "identifier" if !python => {
            (!text.contains('\\')).then(|| text.to_owned())
        }
        "string" => {
            let quote = *text.as_bytes().first()?;
            if !matches!(quote, b'"' | b'\'') || text.len() < 2 || !text.ends_with(quote as char) {
                return None;
            }
            let inner = &text[1..text.len() - 1];
            let triple = text.starts_with("\"\"\"") || text.starts_with("'''");
            if triple || inner.contains(['\\', '"', '\'', '\n']) || inner.contains("${") {
                return None;
            }
            Some(inner.to_owned())
        }
        "number" | "integer" => plain_int(text).then(|| text.to_owned()),
        _ => None,
    }
}

/// `node` without the parentheses, `as` and `satisfies` around it.
fn unwrapped(mut node: Node) -> Option<Node> {
    loop {
        node = match node.kind() {
            "parenthesized_expression" => only(named_children(node))?,
            "as_expression" | "satisfies_expression" => node.named_child(0)?,
            _ => return Some(node),
        };
    }
}

/// The value of the `name` key of a list item that is an object or a dict:
/// its last own one, as at run time. `None` for any other item, and for an
/// object that only has a `name` from a spread, a method or a nested object.
fn item_name(item: Node, src: &str, python: bool) -> Option<ItemName> {
    let object = unwrapped(item)?;
    if object.kind() != if python { "dictionary" } else { "object" } {
        return None;
    }
    let entry = named_children(object)
        .into_iter()
        .rev()
        .find(|&e| key_of(e, src, python).as_deref() == Some("name"))?;
    if entry.kind() != "pair" {
        return Some(ItemName::Code("name".to_owned()));
    }
    let value = unwrapped(entry.child_by_field_name("value")?)?;
    let text = src.get(value.byte_range())?;
    Some(match value.kind() {
        "string" => plain_key(value, src, python).map_or(ItemName::Unsure, ItemName::Plain),
        "template_string" => text
            .strip_prefix('`')
            .and_then(|t| t.strip_suffix('`'))
            .filter(|t| !t.contains('\\') && !t.contains("${"))
            .map_or(ItemName::Unsure, |t| ItemName::Plain(t.to_owned())),
        "concatenated_string" => ItemName::Unsure,
        _ => ItemName::Code(text.split_ascii_whitespace().collect()),
    })
}

/// 3-way merge of one piece of text: `None` when both sides changed it
/// differently.
pub(super) fn merge3<'a>(base: &str, ours: &'a str, theirs: &'a str) -> Option<&'a str> {
    if ours == theirs || theirs == base {
        Some(ours)
    } else if ours == base {
        Some(theirs)
    } else {
        None
    }
}

/// One entry of the merged literal.
#[derive(Debug, Clone)]
enum Out<'a> {
    Clean(Placed<'a>),
    /// Base, ours and theirs entries (`None` where absent).
    Conflict([Option<&'a str>; 3], Placed<'a>),
}

/// An entry's text and where its whitespace comes from.
#[derive(Debug, Clone)]
struct Placed<'a> {
    text: Cow<'a, str>,
    /// The entry's lead on the side it came from, `None` when it was that
    /// side's first entry (its lead is the literal's head there).
    lead: Option<&'a str>,
}

fn placed<'a>(lit: &Literal<'a>, i: usize) -> Placed<'a> {
    Placed {
        text: Cow::Borrowed(lit.items[i].text),
        lead: (i > 0).then(|| lit.items[i].lead),
    }
}

/// Merge the object, dict or Go composite literal in units `base`, `ours`
/// and `theirs` key by key. Returns the merged unit and its number of conflict blocks,
/// or `None` when the units don't qualify or anything is in doubt.
pub(super) fn merge<'a>(
    lang: Language,
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    opts: &line::MergeOptions,
) -> Option<(String, usize)> {
    let result = merge_plain(lang, base, ours, theirs, opts, false);
    if let Some((text, 0)) = &result {
        // A comma after a nested closing brace can remove a line common
        // to all inputs. Try the other addition order before validation.
        let src = crate::matching::Sources { base, ours, theirs };
        if !crate::validate::untouched_lines_kept(src, text) {
            if let Some((other, 0)) = merge_plain(lang, base, theirs, ours, opts, false) {
                if crate::validate::untouched_lines_kept(src, &other) {
                    return Some((other, 0));
                }
            }
        }
    }
    // Keep whitespace reconciliation from silently accepting a key clash
    // when strict rendering is unavailable (e.g. around comments). The line
    // merge's own conflict stays when it holds every clash.
    if result.is_none() && clashes(lang, base, ours, theirs) {
        let m = line::merge_lines_with_options(base, ours, theirs, &Labels::default(), opts);
        if !m.is_clean() && clashes_enclosed(lang, [base, ours, theirs], &m.text) {
            return Some((m.text, m.conflicts));
        }
        // Only where git merges clean: `go_map_keys::clashing` flags keys
        // that may be equal beside a line conflict only if this merge is clean.
        if lang == Language::Go && m.is_clean() {
            if let Some((text, n)) = merge_plain(lang, base, ours, theirs, opts, true) {
                if n > 0 {
                    return Some((text, n));
                }
            }
        }
        return Some((whole_conflict(base, ours, theirs, opts), 1));
    }
    result
}

/// Whether every key clash of the conflicted line merge `merged` is inside
/// its conflict blocks: taking either side of them all leaves each key as
/// the three-way merge has it, or as that side wrote it.
fn clashes_enclosed(lang: Language, units: [&str; 3], merged: &str) -> bool {
    let [Some(b), Some(o), Some(t)] = units.map(|s| scan(lang, s)) else {
        return false;
    };
    for (keep, side) in [('<', &o), ('=', &t)] {
        let text = resolve(merged, keep);
        let Some(g) = scan(lang, &text) else {
            return false;
        };
        let keys: HashSet<_> = [&b, &o, &t, &g]
            .into_iter()
            .flat_map(|s| s.entries.keys())
            .collect();
        let kept = keys.into_iter().all(|k| {
            let [bv, ov, tv, sv, got] =
                [&b, &o, &t, side, &g].map(|s| s.entries.get(k).map(Vec::as_slice));
            let want = if ov == tv || tv == bv {
                Some(ov)
            } else {
                (ov == bv).then_some(tv)
            };
            got == sv || want == Some(got)
        });
        if !kept {
            return false;
        }
    }
    true
}

/// `merged` with every conflict block replaced by one side: `'<'` ours,
/// `'='` theirs.
fn resolve(merged: &str, keep: char) -> String {
    let mut inside = None;
    let mut out = String::with_capacity(merged.len());
    for line in merged.split_inclusive('\n') {
        let marker = ['<', '|', '=', '>']
            .into_iter()
            .find(|&c| line.chars().take(7).filter(|&x| x == c).count() == 7);
        match marker {
            Some('>') => inside = None,
            Some(c) => inside = Some(c),
            None if inside.map_or(true, |c| c == keep) => out.push_str(line),
            None => {}
        }
    }
    out
}

/// Whether two entries differ at most in layout (a changed comment is a
/// difference); in Go, at most in the padding after the key's colon.
fn same_code(lang: Language, a: &str, b: &str) -> bool {
    if lang == Language::Go {
        return a == b
            || matches!((go_split(a), go_split(b)), (Some((k, _, v)), Some((l, _, w)))
                if k == l && v == w);
    }
    let [x, y] = [a, b].map(|entry| assignment(lang, &format!("{{{entry}}}")));
    matches!(
        (scan(lang, &x), scan(lang, &y)),
        (Some(x), Some(y)) if x.entries == y.entries && x.notes == y.notes
    )
}

/// [`merge`] by the plain keys of the entries. `clash` allows a Go literal to
/// conflict on keys both sides added with different entries ([`go_provable`]).
fn merge_plain<'a>(
    lang: Language,
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    opts: &line::MergeOptions,
    clash: bool,
) -> Option<(String, usize)> {
    let b = literal(lang, base, Shape::Object)?;
    let o = literal(lang, ours, Shape::Object)?;
    let t = literal(lang, theirs, Shape::Object)?;
    let pre = merge3(b.pre, o.pre, t.pre)?;
    let post = merge3(b.post, o.post, t.post)?;
    let head = merge3(b.head, o.head, t.head)?;
    let tail = merge3(b.tail, o.tail, t.tail)?;
    let index = |l: &Literal| -> HashMap<String, usize> {
        l.items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.key.clone(), i))
            .collect()
    };
    let (bi, oi, ti) = (index(&b), index(&o), index(&t));
    // Base keys each side kept must stay in base's order.
    let kept_in_order = |side: &Literal| {
        let pos: Vec<usize> = side
            .items
            .iter()
            .filter_map(|it| bi.get(&it.key).copied())
            .collect();
        pos.windows(2).all(|w| w[0] < w[1])
    };
    if !kept_in_order(&o) || !kept_in_order(&t) {
        return None;
    }
    if lang == Language::Go && !go_provable(&b, &o, &t, clash) {
        return None;
    }
    let noted = b.noted || o.noted || t.noted;
    if noted {
        if [&b, &o, &t].iter().any(|l| !l.noted && !l.items.is_empty()) {
            return None;
        }
        // A key gone on both sides that both add keys to may be one key
        // renamed two ways.
        let gone = |k: &String| !oi.contains_key(k) && !ti.contains_key(k);
        let adds = |l: &Literal| l.items.iter().any(|i| !bi.contains_key(&i.key));
        if bi.keys().any(gone) && adds(&o) && adds(&t) {
            return None;
        }
        if !comments_stay(&b, [(&o, &oi), (&t, &ti)]) {
            return None;
        }
    }
    // Each side's additions, by the base key they follow (`None`: start).
    let additions = |side: &Literal| -> HashMap<Option<usize>, Vec<usize>> {
        let mut out: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        let mut anchor = None;
        for (i, it) in side.items.iter().enumerate() {
            match bi.get(&it.key) {
                Some(&k) => anchor = Some(k),
                None => out.entry(anchor).or_default().push(i),
            }
        }
        out
    };
    let (oa, ta) = (additions(&o), additions(&t));
    let mut out: Vec<Out<'a>> = Vec::with_capacity(b.items.len() + o.items.len() + t.items.len());
    let emit_added = |anchor: Option<usize>, out: &mut Vec<Out<'a>>| {
        let first = out.len();
        let mut keys: Vec<&str> = Vec::new();
        for &i in oa.get(&anchor).into_iter().flatten() {
            let mine = placed(&o, i);
            keys.push(&o.items[i].key);
            match ti.get(&o.items[i].key) {
                Some(&j)
                    if mine.text != t.items[j].text
                        && !same_code(lang, &mine.text, t.items[j].text) =>
                {
                    let sides = [None, Some(o.items[i].text), Some(t.items[j].text)];
                    out.push(Out::Conflict(sides, mine))
                }
                _ => out.push(Out::Clean(mine)),
            }
        }
        for &j in ta.get(&anchor).into_iter().flatten() {
            if !oi.contains_key(&t.items[j].key) {
                keys.push(&t.items[j].key);
                out.push(Out::Clean(placed(&t, j)));
            }
        }
        if let (true, Some(ours), Some(theirs)) = (noted, oa.get(&anchor), ta.get(&anchor)) {
            if sorted_at(&b, [(&o, &oi, ours), (&t, &ti, theirs)], anchor) {
                let mut added: Vec<_> = keys.into_iter().zip(out.split_off(first)).collect();
                added.sort_by_key(|&(key, _)| key);
                out.extend(added.into_iter().map(|(_, e)| e));
            }
        }
    };
    emit_added(None, &mut out);
    for (k, item) in b.items.iter().enumerate() {
        let os = oi.get(&item.key).map(|&i| placed(&o, i));
        let ts = ti.get(&item.key).map(|&j| placed(&t, j));
        let ot = oi.get(&item.key).map(|&i| o.items[i].text);
        let tt = ti.get(&item.key).map(|&j| t.items[j].text);
        let base_text = Some(item.text);
        // A side that only re-laid out the entry didn't change it.
        let unchanged = |side: Option<&str>| side.is_some_and(|s| same_code(lang, item.text, s));
        if ot == tt || tt == base_text {
            out.extend(os.map(Out::Clean));
        } else if ot == base_text {
            out.extend(ts.map(Out::Clean));
        } else if unchanged(tt) {
            out.extend(os.map(Out::Clean));
        } else if unchanged(ot) {
            out.extend(ts.map(Out::Clean));
        } else if matches!((ot, tt), (Some(x), Some(y)) if lang == Language::Go && same_code(lang, x, y))
        {
            // The same edit, padded differently.
            out.extend(os.map(Out::Clean));
        } else if let (Some(mut at), Some(ov), Some(tv)) = (os.clone(), ot, tt) {
            // Both changed the entry: merge its lines (a nested value edited
            // in different places), or conflict on it.
            // Two edits of one comment must never merge by lines.
            let merged = (!noted)
                .then(|| {
                    line::merge_lines_with_options(item.text, ov, tv, &Labels::default(), opts)
                })
                .filter(|m| m.is_clean() && !nested(lang, [item.text, ov, tv], 0));
            if let Some(m) = merged {
                at.text = Cow::Owned(m.text);
                out.push(Out::Clean(at));
            } else {
                out.push(Out::Conflict([base_text, ot, tt], at));
            }
        } else {
            let at = os.or(ts)?;
            out.push(Out::Conflict([base_text, ot, tt], at));
        }
        emit_added(Some(k), &mut out);
    }
    // The lead for an entry that was first on its side: the first lead of
    // a later entry, or the head when it is on its own line.
    let default = [&o, &t, &b]
        .iter()
        .find_map(|l| l.items.get(1).map(|it| it.lead))
        .unwrap_or(if head.contains('\n') { head } else { " " });
    if lang == Language::Go {
        let relaid = go_spread([&b, &o, &t], &mut out);
        go_realign([&b, &o, &t], head, default, relaid, &mut out);
    }
    let text = render(pre, head, tail, post, default, &out, opts)?;
    let conflicts = out
        .iter()
        .filter(|e| matches!(e, Out::Conflict(..)))
        .count();
    if conflicts == 0 {
        if !holds_entries(lang, &text, &out, pre, post) {
            return None;
        }
    } else if lang == Language::Go {
        if !clash {
            return None;
        }
        // Taking either side of the conflicts must give a sound literal too.
        for side in added_sides(&out)? {
            let text = render(pre, head, tail, post, default, &side, opts)?;
            if !holds_entries(lang, &text, &side, pre, post) {
                return None;
            }
        }
    }
    Some((text, conflicts))
}

/// Whether every comment is safely about the one key below it. A heading or an
/// end marker right above a key looks like a comment on that key, so this is
/// false if
///
/// - a comment left its base key and is above another one on that side: a key was
///   put between the two, or the key was renamed or removed;
/// - both sides add keys at one place, and one of these has more comments than
///   another (the extra one may head a group), or the comments of the key below
///   the place changed (a reworded heading may have moved).
///
/// Each side comes with its index by key.
fn comments_stay(b: &Literal, sides: [(&Literal, &HashMap<String, usize>); 2]) -> bool {
    let same = |x: &str, y: &str| x.split_whitespace().eq(y.split_whitespace());
    let count = |notes: &[&str], c: &str| notes.iter().filter(|n| same(n, c)).count();
    let base: HashMap<&str, &[&str]> = (b.items.iter().zip(&b.notes))
        .map(|(item, notes)| (item.key.as_str(), notes.as_slice()))
        .collect();
    let base_notes = |key: &str| base.get(key).copied().unwrap_or_default();
    fn notes_in<'a, 'b>(
        (lit, index): (&'b Literal<'a>, &HashMap<String, usize>),
        key: &str,
    ) -> &'b [&'a str] {
        let notes = index.get(key).and_then(|&i| lit.notes.get(i));
        notes.map_or(&[], Vec::as_slice)
    }
    for side in sides {
        for (key, old) in &base {
            let kept = notes_in(side, key);
            if kept == *old {
                continue;
            }
            let moved = old.iter().any(|c| {
                count(kept, c) < count(old, c)
                    && (side.0.items.iter().zip(&side.0.notes)).any(|(item, notes)| {
                        item.key != *key && count(notes, c) > count(base_notes(&item.key), c)
                    })
            });
            if moved {
                return false;
            }
        }
    }
    // The places between keys that all versions have. A key one side removed
    // doesn't keep the additions around it apart.
    let shared = |key: &str| base.contains_key(key) && sides.iter().all(|s| s.1.contains_key(key));
    let places = sides.map(|(lit, _)| {
        let mut places: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
        let mut added = Vec::new();
        for (item, notes) in lit.items.iter().zip(&lit.notes) {
            if shared(&item.key) {
                places.insert(Some(&item.key), std::mem::take(&mut added));
            } else if !base.contains_key(item.key.as_str()) {
                added.push(notes.len());
            }
        }
        places.insert(None, added);
        places
    });
    let [ours, theirs] = &places;
    ours.iter().all(|(next, x)| {
        let y = theirs.get(next).map_or(&[][..], Vec::as_slice);
        if x.is_empty() || y.is_empty() {
            return true;
        }
        let as_many = x.iter().chain(y).all(|n| Some(n) == x.first());
        let next_kept = next.map_or(true, |key| {
            sides.iter().all(|&s| notes_in(s, key) == base_notes(key))
        });
        as_many && next_kept
    })
}

/// Whether the keys around a place where both sides add some are sorted (by
/// bytes) in all three versions. The place is after base entry `anchor`
/// (`None`: before the first); around it are up to two base keys before and two
/// after, at least two in all. Each side comes with its index by key and the
/// entries it adds there.
fn sorted_at(
    b: &Literal,
    sides: [(&Literal, &HashMap<String, usize>, &[usize]); 2],
    anchor: Option<usize>,
) -> bool {
    let next = anchor.map_or(0, |k| k + 1);
    let keys = |from: usize, to: usize| -> Vec<&str> {
        let (skip, take) = (from, to.saturating_sub(from));
        let items = b.items.iter().skip(skip).take(take);
        items.map(|i| i.key.as_str()).collect()
    };
    let (before, after) = (keys(next.saturating_sub(2), next), keys(next, next + 2));
    let ascend = |keys: &[&str]| keys.windows(2).all(|w| w[0] < w[1]);
    let around = [before.as_slice(), after.as_slice()].concat();
    around.len() >= 2
        && ascend(&around)
        && sides.into_iter().all(|(lit, index, added)| {
            let kept = |key: &&&str| index.contains_key(**key);
            let added = added.iter().filter_map(|&i| lit.items.get(i));
            let mut all: Vec<&str> = before.iter().filter(kept).copied().collect();
            all.extend(added.map(|i| i.key.as_str()));
            all.extend(after.iter().filter(kept).copied());
            ascend(&all)
        })
}

/// Whether the merged literal `text`, parsed again, holds exactly the entries
/// `out`, all clean, between `pre` and `post`.
fn holds_entries(lang: Language, text: &str, out: &[Out], pre: &str, post: &str) -> bool {
    let want = out.iter().map(|e| match e {
        Out::Clean(p) => Some(p.text.as_ref()),
        Out::Conflict(..) => None,
    });
    literal(lang, text, Shape::Object).is_some_and(|again| {
        again.pre == pre
            && again.post == post
            && again.items.iter().map(|it| Some(it.text)).eq(want)
    })
}

/// `out` with ours' entry in place of every conflict, and with theirs'.
/// `None` if a conflict is on anything but a key both sides added.
fn added_sides<'a>(out: &[Out<'a>]) -> Option<[Vec<Out<'a>>; 2]> {
    let mut sides = [out.to_vec(), out.to_vec()];
    for (i, e) in out.iter().enumerate() {
        let Out::Conflict(entries, at) = e else {
            continue;
        };
        let [None, Some(ours), Some(theirs)] = *entries else {
            return None;
        };
        for (side, text) in sides.iter_mut().zip([ours, theirs]) {
            *side.get_mut(i)? = Out::Clean(Placed {
                text: Cow::Borrowed(text),
                lead: at.lead,
            });
        }
    }
    Some(sides)
}

/// An entry, equal to another that differs from it only in layout.
struct Value<'a> {
    text: &'a str,
    code: String,
}
impl PartialEq for Value<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
    }
}

/// The syntax tree of `node` with its tokens: everything but layout.
fn code(node: Node, src: &str, out: &mut String, depth: usize) {
    out.push('\u{1}');
    out.push_str(node.kind());
    let kind = node.kind();
    let atom = ["string", "comment", "regex", "jsx"]
        .iter()
        .any(|k| kind.contains(k));
    if atom || node.child_count() == 0 || depth >= 64 {
        out.push('\u{2}');
        out.push_str(src.get(node.byte_range()).unwrap_or_default());
    } else {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            code(child, src, out, depth + 1);
        }
    }
    out.push('\u{3}');
}

// Unlike literal(), validation must also see plain keys beside spreads,
// methods, comments and duplicate entries.
#[derive(Default)]
struct Scan<'a> {
    entries: HashMap<String, Vec<Value<'a>>>,
    order: Vec<String>,
    /// Indices into `order` of the spread entries.
    spreads: Vec<usize>,
    /// The comments between the entries.
    notes: Vec<&'a str>,
}

impl Scan<'_> {
    /// Key spread number `i` by its position among the spreads instead of
    /// its text, so the versions of one edited spread count as one entry.
    fn pair(&mut self, i: usize) {
        let Some(slot) = self.spreads.get(i).and_then(|&at| self.order.get_mut(at)) else {
            return;
        };
        let key = format!("{SPREAD}{i}");
        let old = std::mem::replace(slot, key.clone());
        let Some(values) = self.entries.get_mut(&old) else {
            return;
        };
        let value = values.pop();
        if values.is_empty() {
            self.entries.remove(&old);
        }
        if let Some(value) = value {
            self.entries.entry(key).or_default().push(value);
        }
    }

    fn spread_key(&self, i: usize) -> Option<&String> {
        self.order.get(*self.spreads.get(i)?)
    }
}

/// The spreads to pair by position: those both sides edited, differently.
/// Empty unless all three have as many spreads.
fn edited_spreads(b: &Scan, o: &Scan, t: &Scan) -> Vec<usize> {
    let n = b.spreads.len();
    if o.spreads.len() != n || t.spreads.len() != n {
        return Vec::new();
    }
    (0..n)
        .filter(|&i| {
            let [Some(bk), Some(ok), Some(tk)] = [b, o, t].map(|s| s.spread_key(i)) else {
                return false;
            };
            !o.entries.contains_key(bk)
                && !t.entries.contains_key(bk)
                && !b.entries.contains_key(ok)
                && !b.entries.contains_key(tk)
                && ok != tk
        })
        .collect()
}

/// The key that an entry of a JavaScript object is compared by: one for all
/// the spellings of a name ([`known_name`], [`canonical_name`]). A name that
/// isn't surely known starts with `\0`, and so do a getter and a setter: `\0`,
/// its kind and its name. `None` for a spread.
fn ecma_key(entry: Node, src: &str) -> Option<String> {
    let method = entry.kind() == "method_definition";
    let name = match entry.kind() {
        "shorthand_property_identifier" => entry,
        "pair" => entry.child_by_field_name("key")?,
        "method_definition" => entry.child_by_field_name("name")?,
        _ => return None,
    };
    // `__proto__: a` sets the prototype, `['__proto__']: a` a property.
    let known = known_name(name, src).filter(|known| {
        !known.starts_with('\0')
            && (known != "__proto__" || name.kind() != "computed_property_name")
    });
    let accessor = entry
        .child(0)
        .map(|first| first.kind())
        .filter(|kind| method && matches!(*kind, "get" | "set"));
    Some(match (accessor, known) {
        (Some(kind), known) => {
            let name = known.unwrap_or_else(|| canonical_name(name, src));
            format!("\0{kind} {name}")
        }
        (None, Some(known)) => known.into_owned(),
        (None, None) => format!("\0{}", canonical_name(name, src)),
    })
}

/// The entries of an object by key: [`ecma_key`], or for Python a plain key.
/// An entry without one is keyed by `\0` and the text of its key, or its own.
fn scan(lang: Language, src: &str) -> Option<Scan<'_>> {
    let parsed = parse_with_tree(lang, src).ok()?;
    let python = lang == Language::Python;
    let obj = assigned(parsed.tree.root_node(), python)?;
    if !matches!(obj.kind(), "object" | "dictionary") {
        return None;
    }
    let mut out = Scan::default();
    for node in named_children(obj) {
        if node.kind() == "comment" {
            out.notes.push(src.get(node.byte_range())?);
            continue;
        }
        let text = src.get(node.byte_range())?;
        let key = if python {
            key_of(node, src, true)
        } else {
            ecma_key(node, src)
        };
        let key = key.unwrap_or_else(|| {
            let id = node
                .child_by_field_name("key")
                .and_then(|k| src.get(k.byte_range()))
                .unwrap_or(text);
            format!("\0{id}")
        });
        let mut tree = String::new();
        code(node, src, &mut tree, 0);
        out.entries
            .entry(key.clone())
            .or_default()
            .push(Value { text, code: tree });
        if matches!(node.kind(), "spread_element" | "dictionary_splat") {
            out.spreads.push(out.order.len());
        }
        out.order.push(key);
    }
    Some(out)
}

fn assignment(lang: Language, value: &str) -> String {
    if lang == Language::Python {
        format!("x = {value}")
    } else {
        format!("const x = {value}")
    }
}

fn nested(lang: Language, entries: [&str; 3], depth: usize) -> bool {
    if !entries.iter().all(|s| s.contains('{')) {
        return false;
    }
    let values = entries.map(|entry| {
        let src = assignment(lang, &format!("{{{entry}}}"));
        let parsed = parse_with_tree(lang, &src).ok()?;
        let obj = assigned(parsed.tree.root_node(), lang == Language::Python)?;
        let v = obj.named_child(0)?.child_by_field_name("value")?;
        if !matches!(v.kind(), "object" | "dictionary") {
            return None;
        }
        Some(assignment(lang, src.get(v.byte_range())?))
    });
    let [Some(b), Some(o), Some(t)] = values else {
        return false;
    };
    depth >= 16 || check(lang, [&b, &o, &t], depth + 1)
}

/// Prefix of the key [`Scan::pair`] gives a spread.
const SPREAD: &str = "\0...#";

/// Whether `key` names an entry that can differ between versions while its
/// contents still clash: a getter, a setter or a paired spread.
fn keyed_opaque(key: &str) -> bool {
    ["\0get ", "\0set ", SPREAD]
        .iter()
        .any(|p| key.starts_with(p))
}

/// `root` and every node under it, in document order.
fn descendants(root: Node<'_>) -> Vec<Node<'_>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        out.push(node);
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    out
}

/// The text of every object or dict literal inside `entry`.
fn objects_in(lang: Language, entry: &str) -> Option<Vec<String>> {
    let src = assignment(lang, &format!("{{{entry}}}"));
    let parsed = parse_with_tree(lang, &src).ok()?;
    let obj = assigned(parsed.tree.root_node(), lang == Language::Python)?;
    descendants(obj.named_child(0)?)
        .into_iter()
        .filter(|n| matches!(n.kind(), "object" | "dictionary"))
        .map(|n| src.get(n.byte_range()).map(str::to_owned))
        .collect()
}

/// Whether an object inside a getter, setter or spread that both sides
/// changed has a key clash. Objects are paired in document order.
fn inner_clash(lang: Language, entries: [&str; 3], depth: usize) -> bool {
    if depth >= 16 {
        return true;
    }
    let [Some(b), Some(o), Some(t)] = entries.map(|e| objects_in(lang, e)) else {
        return true;
    };
    if o == b || t == b {
        return false;
    }
    if o.len() != b.len() || t.len() != b.len() {
        return true;
    }
    b.iter().zip(&o).zip(&t).any(|((b, o), t)| {
        if b == o || b == t || o == t {
            return false;
        }
        let [b, o, t] = [b, o, t].map(|s| assignment(lang, s));
        // Deeper steps bound the repeated work on nested spreads.
        check(lang, [&b, &o, &t], depth + 4)
    })
}

/// Whether a call in the Python entry `entry` passes one keyword twice.
fn repeats_keyword(lang: Language, entry: &str) -> bool {
    if lang != Language::Python {
        return false;
    }
    let src = assignment(lang, &format!("{{{entry}}}"));
    let Ok(parsed) = parse_with_tree(lang, &src) else {
        return true;
    };
    descendants(parsed.tree.root_node())
        .into_iter()
        .filter(|n| n.kind() == "argument_list")
        .any(|args| {
            let mut seen = HashSet::new();
            named_children(args)
                .into_iter()
                .filter(|a| a.kind() == "keyword_argument")
                .filter_map(|a| src.get(a.child_by_field_name("name")?.byte_range()))
                .any(|name| !seen.insert(name))
        })
}

// Compare only shared keys so insertions and deletions don't look like moves.
fn same_order(a: &Scan, b: &Scan) -> bool {
    a.order
        .iter()
        .filter(|k| b.entries.contains_key(*k))
        .eq(b.order.iter().filter(|k| a.entries.contains_key(*k)))
}

/// Validate every clean line candidate against the per-key three-way merge.
/// The caller doesn't pass its diff algorithm, so check both.
pub(super) fn clashes(lang: Language, base: &str, ours: &str, theirs: &str) -> bool {
    if lang == Language::Go {
        return go_clashes([base, ours, theirs]);
    }
    if !is_ecma(lang) && lang != Language::Python {
        return false;
    }
    check(lang, [base, ours, theirs], 0)
}

/// Whether a clean line merge of the Go units holds a key more often in one
/// composite literal than any version does: both sides added the key in
/// different places. Unlike [`literal`] this sees every keyed literal in the
/// unit, nested ones and `var (...)` groups too, whatever its keys are.
fn go_clashes(units: [&str; 3]) -> bool {
    let [base, ours, theirs] = units;
    let mut before = None;
    // The caller doesn't pass its diff algorithm, so check both.
    [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram]
        .into_iter()
        .any(|diff_algorithm| {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            let m = line::merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts);
            if !m.is_clean() {
                return false;
            }
            let repeats = go_repeats(&m.text);
            if repeats.is_empty() {
                return false;
            }
            // Keys an input already repeats are not this merge's doing.
            let before = before.get_or_insert_with(|| units.map(go_repeats));
            repeats
                .iter()
                .any(|(k, n)| before.iter().all(|v| v.get(k).map_or(true, |had| had < n)))
        })
}

/// The keys the composite literals in a Go unit repeat, with how many extra
/// times each is written. Empty for the opener and closer of a group, which
/// don't parse and hold no literal.
fn go_repeats(unit: &str) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let Some((parsed, src, _)) = go_parse(unit) else {
        return out;
    };
    for body in descendants(parsed.tree.root_node()) {
        if body.kind() != "literal_value" {
            continue;
        }
        let mut seen = HashSet::new();
        for entry in named_children(body) {
            // A key `go_key` can't normalise counts by its text.
            let key = go_key(entry, &src, false).or_else(|| {
                let key = entry.child_by_field_name("key")?;
                Some((src.get(key.byte_range())?.to_owned(), GoKey::Selector))
            });
            let Some(key) = key else { continue };
            if !seen.insert(key.clone()) {
                *out.entry(key.0).or_default() += 1;
            }
        }
    }
    out
}

/// Whether the three versions of a literal clash on a key. A spread both sides
/// edited counts as one entry, paired by its position among the spreads.
fn check(lang: Language, units: [&str; 3], depth: usize) -> bool {
    let [Some(mut b), Some(mut o), Some(mut t)] = units.map(|s| scan(lang, s)) else {
        return false;
    };
    let paired = edited_spreads(&b, &o, &t);
    for &i in &paired {
        for side in [&mut b, &mut o, &mut t] {
            side.pair(i);
        }
    }
    let [base, ours, theirs] = units;
    // Validate nested entries once per level, independent of diff algorithm.
    for (k, bv) in &b.entries {
        let (Some(ov), Some(tv)) = (o.entries.get(k), t.entries.get(k)) else {
            continue;
        };
        if bv != ov && bv != tv && ov != tv {
            if let ([x], [y], [z]) = (bv.as_slice(), ov.as_slice(), tv.as_slice()) {
                let entries = [x.text, y.text, z.text];
                if nested(lang, entries, depth)
                    || (keyed_opaque(k) && inner_clash(lang, entries, depth))
                {
                    return true;
                }
            }
        }
    }
    let [oa, ta] = [&o, &t].map(|side| {
        let mut anchor = None;
        let mut added = HashMap::new();
        for k in &side.order {
            if b.entries.contains_key(k) {
                anchor = Some(k)
            } else {
                added.insert(k, anchor);
            }
        }
        added
    });
    if oa
        .iter()
        .any(|(k, a)| ta.get(k).is_some_and(|other| other != a))
    {
        return true;
    }
    for diff_algorithm in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
        let opts = line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        };
        let m = line::merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts);
        let g = if m.is_clean() {
            let Some(mut g) = scan(lang, &m.text) else {
                return true;
            };
            // Otherwise the paired keys are missing, which reads as a clash.
            if g.spreads.len() == b.spreads.len() {
                paired.iter().for_each(|&i| g.pair(i));
            }
            g
        } else {
            Scan::default()
        };
        // Opaque entries (including spreads and computed keys) can override
        // plain keys. Preserve both sides' order unless one explicitly moved keys.
        if g.order.iter().any(|k| k.starts_with('\0')) {
            for (side, other) in [(&o, &t), (&t, &o)] {
                if (!same_order(side, &b) || same_order(other, &b)) && !same_order(side, &g) {
                    return true;
                }
            }
        }
        let keys: HashSet<_> = [&b, &o, &t, &g]
            .into_iter()
            .flat_map(|s| s.entries.keys())
            .collect();
        for k in keys {
            let [bv, ov, tv, got] =
                [&b, &o, &t, &g].map(|s| s.entries.get(k).map(Vec::as_slice).unwrap_or_default());
            let want = if ov == tv || tv == bv {
                ov
            } else if ov == bv {
                tv
            } else {
                let ([x], [y], [z]) = (bv, ov, tv) else {
                    return true;
                };
                let labels = Labels::default();
                let entry = line::merge_lines_with_options(x.text, y.text, z.text, &labels, &opts);
                let written = matches!(got, [g] if g.text == entry.text);
                if !entry.is_clean()
                    || (keyed_opaque(k) && repeats_keyword(lang, &entry.text))
                    || (m.is_clean() && !written)
                {
                    return true;
                }
                continue;
            };
            if m.is_clean() && got != want {
                return true;
            }
        }
    }
    false
}

/// Merge a unit of `files` in which each side added something with a name of
/// its own at one place (bead yonk-cw5k9.36). TS/JS functions and methods only;
/// every conflict of the line merge must be one of these:
///
/// - different options in one object that is an argument of a call, with
///   literal values and no way for their order to count ([`Files::options`]):
///   ours' come first;
/// - `this.a();` that one side renamed and beside which the other added
///   `this.b();`, where all the methods do is register listeners
///   ([`Files::listeners`]): the adding side's order is kept.
pub(super) fn named_additions(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if !is_ecma(lang) || !matches!(kind, EntityKind::Function | EntityKind::Method) {
        return None;
    }
    // One kind of line ending in all three.
    let ends = files.map(|f| (f.matches("\r\n").count(), f.matches('\n').count()));
    if !(ends.iter().all(|e| e.0 == 0) || ends.iter().all(|e| e.0 == e.1)) {
        return None;
    }
    let mut options: Vec<[String; 3]> = Vec::new();
    let mut renames: Vec<Renamed> = Vec::new();
    let merged = join_regions(texts, opts, |parts| {
        let [base, ours, theirs] = parts;
        if base.is_empty() {
            // Cheap, before the files are parsed: both are whole entries.
            if ![ours, theirs].iter().all(|p| p.trim_end().ends_with(',')) {
                return None;
            }
            let joined = [ours, theirs].concat();
            options.push([ours.to_owned(), theirs.to_owned(), joined.clone()]);
            return Some(joined);
        }
        let renamed = Renamed::read(parts)?;
        let joined = renamed.joined.clone();
        renames.push(renamed);
        Some(joined)
    })?;
    // The merged unit in the base file: what the other units become is theirs
    // to check.
    let at = only_at(files[0], texts[0])?;
    let file = [
        files.first()?.get(..at.start)?,
        &merged,
        files[0].get(at.end..)?,
    ]
    .concat();
    let whole = list_removals::parse(lang, &file)?;
    let [b, o, t] = files.map(|f| list_removals::parse(lang, f));
    let all = Files {
        texts: files,
        units: texts,
        trees: [b?, o?, t?],
        words: files.map(words),
        opts,
    };
    let fine = options
        .iter()
        .all(|p| all.options(p, [&file, &merged], &whole).is_some())
        && renames.iter().all(|r| all.listeners(r).is_some());
    fine.then_some(merged)
}

/// Every word of `text`, in strings and comments too.
fn words(text: &str) -> HashSet<&str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
        .collect()
}

/// A conflict in which side `renamer` (1 ours, 2 theirs) has `this.new();` for
/// base's `this.old();`, and the other side added `this.added();` beside it.
struct Renamed {
    renamer: usize,
    old: String,
    new: String,
    added: String,
    /// The conflict's text in base, ours and theirs, and the merged one.
    parts: [String; 3],
    joined: String,
}

impl Renamed {
    fn read(parts: [&str; 3]) -> Option<Self> {
        let [base, ours, theirs] = parts;
        let old = self_call(base)?;
        let (renamer, renamed, adder) = match (self_call(ours), self_call(theirs)) {
            (Some(_), None) => (1, ours, theirs),
            (None, Some(_)) => (2, theirs, ours),
            _ => return None,
        };
        let new = self_call(renamed)?;
        let (added, joined) = if let Some(added) = adder.strip_prefix(base) {
            (added, [renamed, added].concat())
        } else {
            let added = adder.strip_suffix(base)?;
            (added, [added, renamed].concat())
        };
        // Only the name changed, not the indentation.
        if base.replacen(old, new, 1) != renamed || !added.ends_with('\n') {
            return None;
        }
        Some(Self {
            renamer,
            old: old.to_owned(),
            new: new.to_owned(),
            added: self_call(added)?.to_owned(),
            parts: parts.map(str::to_owned),
            joined,
        })
    }
}

/// `name` when `line` is just `this.name();`.
fn self_call(line: &str) -> Option<&str> {
    let name = line.trim().strip_prefix("this.")?.strip_suffix("();")?;
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    (line.matches('\n').count() == 1 && !name.is_empty() && name.chars().all(word)).then_some(name)
}

/// Base, ours and theirs, whole, for [`named_additions`].
struct Files<'a> {
    texts: [&'a str; 3],
    /// The unit being merged, part of each text.
    units: [&'a str; 3],
    trees: [Tree; 3],
    words: [HashSet<&'a str>; 3],
    opts: &'a line::MergeOptions,
}

impl Files<'_> {
    /// Whether the lines ours and theirs added, and both together in the
    /// `merged` file and its unit, are options that don't depend on each other.
    fn options(&self, parts: &[String; 3], merged: [&str; 2], whole: &Tree) -> Option<()> {
        let [ours, theirs, both] = parts;
        let o = Options::read(self.trees.get(1)?, [self.texts[1], self.units[1]], ours)?;
        let t = Options::read(self.trees.get(2)?, [self.texts[2], self.units[2]], theirs)?;
        let merged = Options::read(whole, merged, both)?;
        if o.call != merged.call || t.call != merged.call {
            return None;
        }
        // No spread, computed key, method or comment, and no key twice.
        let mut seen = HashSet::new();
        if !merged.keys()?.into_iter().all(|k| seen.insert(k)) {
            return None;
        }
        // An option the other side did away with.
        let gone = |key: &str, other: usize| {
            self.words[0].contains(key) && !self.words[other].contains(key)
        };
        if o.added.iter().any(|k| gone(k, 2)) || t.added.iter().any(|k| gone(k, 1)) {
            return None;
        }
        // What reads the entries one after the other can tell their order.
        if ordered(merged.call.0) {
            return None;
        }
        // `enableZoom` beside `zoomDisabled`, or `margin` beside `marginTop`,
        // wherever in the object they are.
        let (o, t) = (o.keys()?, t.keys()?);
        let related = o.iter().filter(|k| !t.contains(k)).any(|a| {
            let mut theirs = t.iter().filter(|k| !o.contains(k));
            theirs.any(|b| related(a, b))
        });
        (!related).then_some(())
    }

    /// Whether `r` is a rename of a method that only registers listeners,
    /// beside a call of a new one that does the same for other events.
    fn listeners(&self, r: &Renamed) -> Option<()> {
        let (renamer, adder) = (r.renamer, 3 - r.renamer);
        let (base, renaming, adding) = (self.texts[0], self.texts[renamer], self.texts[adder]);
        if mentions(renaming, &r.old)
            || [base, adding].iter().any(|f| mentions(f, &r.new))
            || [base, renaming].iter().any(|f| mentions(f, &r.added))
        {
            return None;
        }
        // Nothing new uses a name that the other side did away with, and
        // the adding side has no new use of the old method.
        for (side, other) in [(renamer, adder), (adder, renamer)] {
            let lines: Vec<&str> = self.texts[side].split_inclusive('\n').collect();
            for (_, new) in line::diff_ranges(base, self.texts[side], self.opts.diff_algorithm) {
                let gone = |w: &str| self.words[0].contains(w) && !self.words[other].contains(w);
                if lines
                    .get(new)?
                    .iter()
                    .any(|l| words(l).into_iter().any(gone))
                {
                    return None;
                }
            }
        }
        // All in one class, called from one method of it.
        let old = self.method(0, &r.old)?;
        let kept = self.method(adder, &r.old)?;
        let new = self.method(renamer, &r.new)?;
        let added = self.method(adder, &r.added)?;
        let home = self.caller(0, &r.parts[0], old)?;
        if self.caller(renamer, &r.parts[renamer], new)? != home
            || self.caller(adder, &r.parts[adder], kept)? != home
            || self.caller(adder, &r.parts[adder], added)? != home
        {
            return None;
        }
        let body = |side: usize, method: Node| {
            let block = method.child_by_field_name("body")?;
            self.texts[side].get(block.byte_range())
        };
        // The adding side left the old method alone, and the new one starts
        // like it: a rename, not one method removed and another added.
        let first = |body: &str| {
            let mut lines = body.lines().skip(1).map(str::trim);
            lines
                .find(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with("/*"))
                .map(str::to_owned)
        };
        let (was, now) = (body(0, old)?, body(renamer, new)?);
        if body(adder, kept)? != was || first(was)? != first(now)? {
            return None;
        }
        // Listeners of one event run in the order they were added.
        events(old, base)?;
        let new = events(new, renaming)?;
        new.is_disjoint(&events(added, adding)?).then_some(())
    }

    /// The only definition of `name` in version `side`, when it is a plain
    /// method of a class without parameters.
    fn method(&self, side: usize, name: &str) -> Option<Node<'_>> {
        const PARTS: &[&str] = &[
            "accessibility_modifier",
            "property_identifier",
            "formal_parameters",
            "type_annotation",
            "statement_block",
        ];
        let src = self.texts.get(side)?;
        let mut found = descendants(self.trees.get(side)?.root_node())
            .into_iter()
            .filter(|n| {
                let field = match n.kind() {
                    "field_definition" => "property",
                    _ => "name",
                };
                n.child_by_field_name(field)
                    .is_some_and(|n| src.get(n.byte_range()) == Some(name))
            });
        let method = found.next().filter(|_| found.next().is_none())?;
        let mut cursor = method.walk();
        let plain = method.kind() == "method_definition"
            && method.parent()?.kind() == "class_body"
            && method
                .children(&mut cursor)
                .all(|n| PARTS.contains(&n.kind()))
            && named_children(method.child_by_field_name("parameters")?).is_empty()
            && method
                .prev_named_sibling()
                .map_or(true, |n| n.kind() != "decorator");
        plain.then_some(method)
    }

    /// The names of the class and the method whose body the calls `part` stand
    /// in directly, when `method` is of that class.
    fn caller(&self, side: usize, part: &str, method: Node) -> Option<[&str; 2]> {
        let src = *self.texts.get(side)?;
        let at = only_at(src, part)?;
        let start = at.start + (part.len() - part.trim_start().len());
        let mut node = self
            .trees
            .get(side)?
            .root_node()
            .descendant_for_byte_range(start, start + 1)?;
        while node.kind() != "expression_statement" {
            node = node.parent()?;
        }
        let caller = of_kind(
            of_kind(node.parent()?, "statement_block")?.parent()?,
            "method_definition",
        )?;
        let class = caller.parent()?;
        if node.start_byte() != start || method.parent()? != class {
            return None;
        }
        let name = |n: Node| src.get(n.child_by_field_name("name")?.byte_range());
        Some([name(class.parent()?)?, name(caller)?])
    }
}

/// An object with added options, in one version of the file.
struct Options<'a> {
    src: &'a str,
    object: Node<'a>,
    /// What is called with the object, and which argument it is.
    call: (&'a str, usize),
    added: Vec<&'a str>,
}

impl<'a> Options<'a> {
    /// `part`, whole lines of `unit` in the file `src`, when it is whole
    /// `name: literal,` entries. Other units may hold the same lines.
    fn read(tree: &'a Tree, [src, unit]: [&'a str; 2], part: &str) -> Option<Self> {
        let first = only_at(src, unit)?.start + only_at(unit, part)?.start;
        let start = first + (part.len() - part.trim_start().len());
        let end = first + part.trim_end().strip_suffix(',')?.len();
        let mut object = tree.root_node().descendant_for_byte_range(start, end)?;
        while start <= object.start_byte() || object.end_byte() <= end {
            object = object.parent()?;
        }
        of_kind(object, "object")?;
        let entries: Vec<Node> = named_children(object)
            .into_iter()
            .filter(|n| n.start_byte() < end && start < n.end_byte())
            .collect();
        if entries.first()?.start_byte() != start || entries.last()?.end_byte() != end {
            return None;
        }
        let mut added = Vec::with_capacity(entries.len());
        for entry in entries {
            // A comment in it is a third child.
            let [key, value] = named_children(of_kind(entry, "pair")?)[..] else {
                return None;
            };
            of_kind(key, "property_identifier")?;
            if !matches!(
                value.kind(),
                "true" | "false" | "null" | "number" | "string"
            ) {
                return None;
            }
            added.push(src.get(key.byte_range())?);
        }
        let arguments = of_kind(object.parent()?, "arguments")?;
        let call = of_kind(arguments.parent()?, "call_expression")?;
        let callee = src.get(call.child_by_field_name("function")?.byte_range())?;
        let place = named_children(arguments)
            .iter()
            .position(|n| *n == object)?;
        Some(Self {
            src,
            object,
            call: (callee, place),
            added,
        })
    }

    /// The keys of the object, when all of them are plain.
    fn keys(&self) -> Option<Vec<String>> {
        named_children(self.object)
            .into_iter()
            .map(|n| key_of(n, self.src, false).filter(|k| !k.contains('\\') && k != "__proto__"))
            .collect()
    }
}

/// The words of a name or an expression in lower case: `use`, `html` and `view`
/// for `useHTMLView`.
fn name_words(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let chars: Vec<char> = name.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| chars.get(i));
        let lower = |c: Option<&char>| c.is_some_and(|c| c.is_lowercase());
        let starts = c.is_uppercase()
            && (before.is_some_and(|c| !c.is_uppercase()) || lower(chars.get(i + 1)));
        if starts || !c.is_alphanumeric() {
            out.push(String::new());
        }
        if let Some(word) = out.last_mut().filter(|_| c.is_alphanumeric()) {
            word.extend(c.to_lowercase());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

/// Whether what is called may go through its object entry by entry, so that
/// their order counts: `Object.assign(el.style, ...)` runs setters, `css(...)`
/// writes declarations, `sort(...)` sorts by the first key first, and `cn(...)`
/// lists the classes in order, where the last of two that clash can win.
fn ordered(callee: &str) -> bool {
    #[rustfmt::skip]
    const WORDS: &[&str] = &[
        // Copies, or sets one after the other.
        "object", "reflect", "assign", "extend", "merge", "mixin", "defaults", "set", "attr",
        "attrs", "attributes", "prop", "props", "apply", "patch",
        // Styles and elements.
        "css", "style", "styles", "styled", "sx", "keyframes", "animate", "animation", "anime",
        "gsap", "tween", "element", "h", "jsx", "dom",
        // Lists the entries, or ranks by them.
        "entries", "keys", "values", "map", "each", "json", "stringify", "serialize", "sort",
        "order", "index", "indexes",
        // Class lists: `twMerge` and what is built on it keep the last class.
        "cn", "cx", "clsx", "cva", "tv", "tw", "class", "classes", "classname", "classnames",
        "classcat",
    ];
    name_words(callee)
        .iter()
        .any(|w| WORDS.contains(&w.as_str()))
}

/// Whether two different options may set the same thing, so that the later one
/// wins or they contradict each other. That is when
///
/// - all words of one are in the other, apart from those that turn something
///   on or off: `margin` and `marginTop`, `enableZoom` and `zoomDisabled`;
/// - one starts with the other, whatever the case: `readOnly` and `readonly`;
/// - both are properties of a style or an element. Those override each other
///   under unlike names (`inset` and `top`, `font` and `lineHeight`), so no two
///   of them are told apart.
fn related(a: &str, b: &str) -> bool {
    const SWITCHES: &[&str] = &[
        "enable", "enabled", "disable", "disabled", "not", "no", "non", "is", "allow", "allowed",
        "disallow", "prevent", "show", "shown", "hide", "hidden", "visible", "with", "without",
    ];
    /// The first words of CSS properties, their short forms in style libraries
    /// (`mt`, `px`), and element properties whose setters touch each other.
    #[rustfmt::skip]
    const STYLES: &[&str] = &[
        "accent", "align", "all", "animation", "appearance", "aspect", "backdrop", "backface",
        "background", "baseline", "block", "border", "bottom", "box", "break", "caption", "caret",
        "clear", "clip", "color", "column", "columns", "contain", "container", "content",
        "counter", "cursor", "direction", "display", "dominant", "empty", "fill", "filter",
        "flex", "float", "flood", "font", "gap", "glyph", "grid", "hanging", "height", "hyphenate",
        "hyphens", "image", "initial", "inline", "inset", "isolation", "justify", "left",
        "letter", "lighting", "line", "list", "margin", "marker", "mask", "max", "min", "mix",
        "object", "offset", "opacity", "order", "orphans", "outline", "overflow", "overlay",
        "overscroll", "padding", "page", "paint", "perspective", "place", "pointer", "position",
        "quotes", "resize", "right", "rotate", "row", "ruby", "scale", "scroll", "scrollbar",
        "shape", "size", "stop", "stroke", "tab", "table", "text", "top", "touch", "transform",
        "transition", "translate", "unicode", "user", "vector", "vertical", "view", "visibility",
        "white", "widows", "width", "will", "word", "writing", "z",
        "webkit", "moz", "ms", "o", "epub",
        "m", "mt", "mr", "mb", "ml", "mx", "my", "me", "p", "pt", "pr", "pb", "pl", "px", "py",
        "ps", "pe", "bg", "bgcolor", "w", "h", "minw", "maxw", "minh", "maxh", "rounded",
        "shadow", "x", "y",
        "checked", "class", "html", "inner", "outer", "selected", "selection", "step", "style",
        "type", "value",
    ];
    let negates = |a: &str, b: &str| {
        let prefixes = ["un", "non", "in", "dis"];
        prefixes.iter().any(|p| a.strip_prefix(p) == Some(b))
    };
    let (mut a, mut b) = (name_words(a), name_words(b));
    let style = |words: &[String]| words.first().is_some_and(|w| STYLES.contains(&w.as_str()));
    let (one, other) = (a.concat(), b.concat());
    if (style(&a) && style(&b)) || one.starts_with(&other) || other.starts_with(&one) {
        return true;
    }
    for words in [&mut a, &mut b] {
        words.retain(|w| !SWITCHES.contains(&w.as_str()));
    }
    let (short, mut long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    // `enabled` alone says nothing about `title`.
    short.is_empty() == long.is_empty()
        && short.iter().all(|x| {
            let same = |y: &String| x == y || negates(x, y) || negates(y, x);
            let found = long.iter().position(same);
            found.map(|i| long.swap_remove(i)).is_some()
        })
}

/// What `method` listens to, as object and event, when registering listeners
/// is all it does: `x.onEvent(fn)` or `x.addEventListener('event', fn)`, also
/// inside `this._register(...)`.
fn events(method: Node, src: &str) -> Option<HashSet<(String, String)>> {
    let mut out = HashSet::new();
    for statement in named_children(method.child_by_field_name("body")?) {
        if statement.kind() == "comment" {
            continue;
        }
        let [call] = named_children(of_kind(statement, "expression_statement")?)[..] else {
            return None;
        };
        let parts = |call: Node<'_>| {
            let call = of_kind(call, "call_expression")?;
            // No type arguments and no `?.`.
            let [callee, arguments] = named_children(call)[..] else {
                return None;
            };
            Some((
                callee.byte_range(),
                of_kind(arguments, "arguments")?.byte_range(),
            ))
        };
        parts(call)?;
        let mut callee = call.child_by_field_name("function")?;
        let mut arguments = named_children(call.child_by_field_name("arguments")?);
        if src.get(callee.byte_range())? == "this._register" {
            let [inner] = arguments[..] else {
                return None;
            };
            parts(inner)?;
            callee = inner.child_by_field_name("function")?;
            arguments = named_children(inner.child_by_field_name("arguments")?);
        }
        let [object, name] = named_children(of_kind(callee, "member_expression")?)[..] else {
            return None;
        };
        let name = src.get(name.byte_range())?;
        let (event, listener) = match arguments[..] {
            [listener] => (name.strip_prefix("on")?.to_owned(), listener),
            [event, listener] if name == "addEventListener" => {
                (plain_key(of_kind(event, "string")?, src, false)?, listener)
            }
            _ => return None,
        };
        if event.is_empty()
            || (arguments.len() == 1 && !event.starts_with(char::is_uppercase))
            || !matches!(listener.kind(), "arrow_function" | "function_expression")
        {
            return None;
        }
        // `this` and names only: nothing that runs.
        let mut left = object;
        while left.kind() == "member_expression" {
            let [inner, property] = named_children(left)[..] else {
                return None;
            };
            if !matches!(
                property.kind(),
                "property_identifier" | "private_property_identifier"
            ) {
                return None;
            }
            left = inner;
        }
        if !matches!(left.kind(), "this" | "identifier") {
            return None;
        }
        // `this.tree` is often a getter for `this._tree`.
        let mut on = src.get(object.byte_range())?.to_owned();
        on.retain(|c| !c.is_whitespace() && c != '_' && c != '#');
        out.insert((on, event.to_lowercase()));
    }
    (!out.is_empty()).then_some(out)
}

/// The whole unit as one conflict block, for a literal [`clashes`] flags
/// that the key merge cannot write entry by entry.
pub(super) fn whole_conflict(
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
) -> String {
    let mut s = String::with_capacity(base.len() + ours.len() + theirs.len() + 64);
    let side = |s: &mut String, text: &str| {
        s.push_str(text);
        if !text.is_empty() && !text.ends_with('\n') {
            s.push('\n');
        }
    };
    marker(&mut s, opts, '<');
    side(&mut s, ours);
    if opts.style != ConflictStyle::Merge {
        marker(&mut s, opts, '|');
        side(&mut s, base);
    }
    marker(&mut s, opts, '=');
    side(&mut s, theirs);
    marker(&mut s, opts, '>');
    s
}

/// Write the merged literal. Conflicting entries need one entry per line
/// (every lead, the head and the tail on a new line); `None` otherwise.
fn render(
    pre: &str,
    head: &str,
    tail: &str,
    post: &str,
    default: &str,
    entries: &[Out],
    opts: &line::MergeOptions,
) -> Option<String> {
    let mut s = String::with_capacity(pre.len() + post.len() + 64 * entries.len());
    s.push_str(pre);
    let (comma, tail_ws) = match tail.strip_prefix(',') {
        Some(rest) => (",", rest),
        None => ("", tail),
    };
    let last = entries.len().saturating_sub(1);
    // Conflict markers must stand on lines of their own: every entry starts
    // a new line, and so does the closing bracket.
    if entries.iter().any(|e| matches!(e, Out::Conflict(..))) {
        let leads = entries.iter().skip(1).map(|e| match e {
            Out::Clean(p) | Out::Conflict(_, p) => p.lead.unwrap_or(default),
        });
        let mut all = std::iter::once(head)
            .chain(leads)
            .chain(std::iter::once(tail_ws));
        if !all.all(|l| l.starts_with('\n')) {
            return None;
        }
    }
    for (i, e) in entries.iter().enumerate() {
        let p = match e {
            Out::Clean(p) | Out::Conflict(_, p) => p,
        };
        let lead = if i == 0 {
            head
        } else {
            p.lead.unwrap_or(default)
        };
        let sep = if i < last { "," } else { comma };
        match e {
            Out::Clean(p) => {
                s.push_str(lead);
                s.push_str(&p.text);
                s.push_str(sep);
            }
            Out::Conflict(sides, _) => {
                let nl = lead.rfind('\n')?;
                let (lines, indent) = lead.split_at(nl + 1);
                s.push_str(lines);
                let entry = |s: &mut String, text: Option<&str>| {
                    if let Some(text) = text {
                        s.push_str(indent);
                        s.push_str(text);
                        s.push_str(sep);
                        s.push('\n');
                    }
                };
                let [base, ours, theirs] = *sides;
                marker(&mut s, opts, '<');
                entry(&mut s, ours);
                if opts.style != ConflictStyle::Merge {
                    marker(&mut s, opts, '|');
                    entry(&mut s, base);
                }
                marker(&mut s, opts, '=');
                entry(&mut s, theirs);
                marker(&mut s, opts, '>');
                // The next lead (or the tail) starts the next line.
                s.pop();
            }
        }
    }
    if !entries.is_empty() {
        s.push_str(tail_ws);
    }
    s.push_str(post);
    Some(s)
}

/// One conflict marker line, as the rest of the merge writes them.
fn marker(s: &mut String, opts: &line::MergeOptions, ch: char) {
    let labels = Labels::default();
    let size = match opts.marker_size {
        0 => line::DEFAULT_MARKER_SIZE,
        n => n.min(line::MAX_MARKER_SIZE),
    };
    let label = match ch {
        '<' => labels.ours.as_str(),
        '|' => labels.base.as_str(),
        '>' => labels.theirs.as_str(),
        _ => "",
    };
    (0..size).for_each(|_| s.push(ch));
    if !label.is_empty() {
        s.push(' ');
        s.push_str(label);
    }
    s.push('\n');
}

#[cfg(test)]
mod tests {
    #[test]
    fn go_parse_reads_a_spec_in_a_group_and_anything_else_as_it_is() {
        for (unit, offset) in [
            ("var x = T{}\n", Some(0)),
            ("// Doc.\nfunc f() {}\n", Some(0)),
            ("package p\n", Some(0)),
            ("\tx = T{}\n", Some(6)),
            ("\tx *T = &T{}\n", Some(6)),
            ("\tx T = T{} // é, no newline", Some(6)),
            ("\tx T = T{\r\n\t}\r\n", Some(6)),
            ("var (", None),
            (")", None),
        ] {
            let got = super::go_parse(unit);
            assert_eq!(got.as_ref().map(|g| g.2), offset, "{unit:?}");
            if let Some((parsed, src, at)) = got {
                assert!(src[at..].starts_with(unit), "{unit:?}");
                assert_eq!(parsed.tree.root_node().end_byte(), src.len());
            }
        }
        super::go_parse("");
    }

    #[test]
    fn go_group_specs_are_cut_from_the_unit_itself() {
        use super::{literal, Shape};
        for (unit, pre, keys) in [
            ("\tx = T{\n\t\tA: 1,\n\t\tB: 2,\n\t}\n", "\tx = T{", 2),
            ("\tx M = M{\"a\": 1}\n", "\tx M = M{", 1),
            ("\tx *T = &T{A: 1}\n", "\tx *T = &T{", 1),
            (
                "\t// Doc.\n\tx = &T{A: 1} // end",
                "\t// Doc.\n\tx = &T{",
                1,
            ),
            ("\tx = T{\r\n\t\tA: 1,\r\n\t}\r\n", "\tx = T{", 1),
            ("\tx = T{}", "\tx = T{", 0),
            ("var x = &T{A: 1}\n", "var x = &T{", 1),
        ] {
            let l = literal(crate::Language::Go, unit, Shape::Object).expect(unit);
            assert_eq!((l.pre, l.items.len()), (pre, keys), "{unit:?}");
            let mut again = l.pre.to_owned();
            for (i, item) in l.items.iter().enumerate() {
                again.push_str(if i > 0 { "," } else { "" });
                again.push_str(item.lead);
                again.push_str(item.text);
            }
            again.push_str(if l.items.is_empty() { l.head } else { l.tail });
            again.push_str(l.post);
            assert_eq!(again, unit);
        }
        for unit in [
            "\tx, y = T{A: 1}, 2\n",
            "\tx = T{A: 1}\n\ty = T{A: 1}\n",
            "\tx = &[]T{0: 1}\n",
            "\tx = *T{A: 1}\n",
            "\tx = &(T{A: 1})\n",
            "var (\n",
            ")\n",
            "",
            "// note",
        ] {
            let l = literal(crate::Language::Go, unit, Shape::Object);
            assert!(l.is_none(), "{unit:?}: {l:?}");
        }
    }

    #[test]
    fn unsafe_line_merges() {
        let mut failures = Vec::new();
        for path in ["x.ts", "x.py"] {
            let py = path == "x.py";
            let check = |rows: [&str; 3], failures: &mut Vec<String>| {
                let [b, o, t] = rows.map(|s| {
                    let body = s.replace(",", ",\n").replace("{", "{\n");
                    if py {
                        format!("x = {{\n{body}}}\ndef f(): pass\n")
                    } else {
                        format!("const x = {{\n{body}}};\nfunction f() {{}}\n")
                    }
                });
                for (l, r) in [(&o, &t), (&t, &o)] {
                    let m =
                        crate::merge_files(path.as_ref(), &b, l, r, &Default::default()).unwrap();
                    if m.conflicts() == 0 {
                        failures.push(m.text().to_owned());
                    }
                }
            };
            for extra in if py {
                vec!["**d", "K:0", "# note\n'z':0"]
            } else {
                vec!["...d", "[K]:0", "go(){}", "// note\nz:0"]
            } {
                let b = format!("{extra},'a':1,'b':2,'c':3,");
                let x = if py { "'x'" } else { "x" };
                check(
                    [&b, &format!("{x}:1,{b}"), &format!("{b}'x':2,")],
                    &mut failures,
                );
            }
            let b = "'a':1,'b':2,'c':3,'d':4,";
            for (x, y) in [(9, 8), (1, 1)] {
                check(
                    [
                        b,
                        &format!("'b':2,'a':{x},'c':3,'d':4,"),
                        &format!("'b':2,'c':3,'d':4,'a':{y},"),
                    ],
                    &mut failures,
                );
                check(
                    [
                        b,
                        &format!("'b':2,'c':3,'d':4,'a':{x},"),
                        "'b':2,'c':3,'d':4,",
                    ],
                    &mut failures,
                );
            }
            check(
                [
                    "'db':{'h':1,'p':2,'u':3,},",
                    "'db':{'x':1,'h':1,'p':2,'u':3,},",
                    "'db':{'h':1,'p':2,'u':3,'x':2,},",
                ],
                &mut failures,
            );
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    fn both_ways(base: &str, ours: &str, theirs: &str) -> [crate::MergeOutcome; 2] {
        both_ways_in("x.ts", base, ours, theirs)
    }

    fn both_ways_in(path: &str, base: &str, ours: &str, theirs: &str) -> [crate::MergeOutcome; 2] {
        [(ours, theirs), (theirs, ours)].map(|(l, r)| {
            crate::merge_files(path.as_ref(), base, l, r, &Default::default()).unwrap()
        })
    }

    fn unit(path: &str, entries: &[&str]) -> String {
        let body: String = entries.iter().map(|e| format!("  {e},\n")).collect();
        if path.ends_with(".py") {
            format!("x = {{\n{body}}}\n\ndef f():\n    pass\n")
        } else {
            format!("export const x = {{\n{body}}};\nfunction f() {{}}\n")
        }
    }

    fn edit(entry: &str, edits: &[(&str, &str)]) -> String {
        edits.iter().fold(entry.to_owned(), |s, (from, to)| {
            assert!(s.contains(from), "{from}");
            s.replace(from, to)
        })
    }

    const GET: &str =
        "get a() {\n    const p = 1;\n    const q = 2;\n    const r = 3;\n    const s = 4;\n    return p;\n  }";
    const SET: &str =
        "set a(v) {\n    const p = 1;\n    const q = 2;\n    const r = 3;\n    const s = 4;\n    this.v = v;\n  }";
    const MK: &str = "...mk({\n    p: 1,\n    q: 2,\n    r: 3,\n    s: 4,\n  })";
    const PY_DICT: &str =
        "**mk({\n      'p': 1,\n      'q': 2,\n      'r': 3,\n      's': 4,\n  })";
    const PY_KW: &str = "**mk(\n      p=1,\n      q=2,\n      r=3,\n      s=4,\n  )";

    #[test]
    fn getter_and_spread_edits_in_different_places_merge() {
        for (path, entry, from) in [
            ("x.ts", GET, ["p = 1", "s = 4"]),
            ("x.ts", SET, ["p = 1", "s = 4"]),
            ("x.ts", MK, ["p: 1", "s: 4"]),
            ("x.py", PY_DICT, ["'p': 1", "'s': 4"]),
            ("x.py", PY_KW, ["p=1", "s=4"]),
        ] {
            let to = from.map(|f| format!("{f}9"));
            let base = unit(path, &[entry, "'b': 1"]);
            let ours = unit(path, &[&edit(entry, &[(from[0], &to[0])]), "'b': 1"]);
            let theirs = unit(path, &[&edit(entry, &[(from[1], &to[1])]), "'b': 1"]);
            for m in both_ways_in(path, &base, &ours, &theirs) {
                assert_eq!(m.conflicts(), 0, "{}", m.text());
                assert!(to.iter().all(|t| m.text().contains(t)), "{}", m.text());
            }
        }
    }

    #[test]
    fn getters_setters_and_spreads_are_told_apart() {
        let get = "get a() {\n    return 1;\n  }";
        let set = "set a(v) {\n    this.v = v;\n  }";
        let [d, e] = ["...d({\n    k: 1,\n  })", "...e({\n    k: 1,\n  })"];
        for [base, ours, theirs] in [
            [
                vec![get, "b: 1", set],
                vec!["get a() {\n    return 9;\n  }", "b: 1", set],
                vec![get, "b: 1", "set a(v) {\n    this.w = v;\n  }"],
            ],
            [
                vec!["b: 1", "c: 2"],
                vec!["...m", "b: 1", "c: 2"],
                vec!["b: 1", "c: 2", "...n"],
            ],
            [
                vec![d, "b: 1", e],
                vec!["...d({\n    k: 9,\n  })", "b: 1", e],
                vec![d, "b: 1", "...e({\n    k: 8,\n  })"],
            ],
        ] {
            let [b, o, t] = [&base, &ours, &theirs].map(|s| unit("x.ts", s));
            for m in both_ways(&b, &o, &t) {
                assert_eq!(m.conflicts(), 0, "{}", m.text());
                for entry in ours.iter().chain(&theirs) {
                    if !base.contains(entry) {
                        assert!(m.text().contains(entry), "{}", m.text());
                    }
                }
            }
        }
    }

    fn assert_conflicts(path: &str, base: &[&str], ours: &[&str], theirs: &[&str]) {
        let [b, o, t] = [base, ours, theirs].map(|s| unit(path, s));
        for m in both_ways_in(path, &b, &o, &t) {
            assert!(m.conflicts() > 0, "{}", m.text());
        }
    }

    #[test]
    fn same_line_of_a_getter_or_spread_conflicts() {
        for (entry, line) in [(GET, "p = 1"), (MK, "p: 1")] {
            let [o, t] = ["9", "8"].map(|n| edit(entry, &[(line, &format!("{line}{n}"))]));
            assert_conflicts("x.ts", &[entry, "b: 1"], &[&o, "b: 1"], &[&t, "b: 1"]);
        }
    }

    #[test]
    fn getter_added_on_both_sides_conflicts() {
        let [o, t] = [1, 2].map(|n| format!("get x() {{\n    return {n};\n  }}"));
        let base = ["b: 1", "c: 2", "d: 3"];
        // At the same place, then at opposite ends.
        assert_conflicts(
            "x.ts",
            &base,
            &["b: 1", "c: 2", "d: 3", &o],
            &["b: 1", "c: 2", "d: 3", &t],
        );
        assert_conflicts(
            "x.ts",
            &base,
            &[&o, "b: 1", "c: 2", "d: 3"],
            &["b: 1", "c: 2", "d: 3", &t],
        );
    }

    #[test]
    fn key_clash_inside_a_getter_or_spread_conflicts() {
        let returned =
            "get a() {\n    return {\n      p: 1,\n      q: 2,\n      r: 3,\n    };\n  }";
        for (path, entry, first, last, x) in [
            ("x.ts", MK, "p: 1,", "s: 4,", ["x: 1,", "x: 2,"]),
            ("x.ts", returned, "p: 1,", "r: 3,", ["x: 1,", "x: 2,"]),
            (
                "x.py",
                PY_DICT,
                "'p': 1,",
                "'s': 4,",
                ["'x': 1,", "'x': 2,"],
            ),
            ("x.py", PY_KW, "p=1,", "s=4,", ["x=1,", "x=2,"]),
        ] {
            let ours = edit(entry, &[(first, &format!("{}\n      {first}", x[0]))]);
            let theirs = edit(entry, &[(last, &format!("{last}\n      {}", x[1]))]);
            assert_conflicts(
                path,
                &[entry, "'b': 1"],
                &[&ours, "'b': 1"],
                &[&theirs, "'b': 1"],
            );
        }
    }

    #[test]
    fn keys_moved_across_an_edited_spread_conflict() {
        let o = edit(MK, &[("p: 1", "p: 9")]);
        let t = edit(MK, &[("s: 4", "s: 8")]);
        assert_conflicts(
            "x.ts",
            &["k: 0", "b: 1", MK, "c: 2", "d: 3"],
            &["b: 1", &o, "k: 0", "c: 2", "d: 3"],
            &["b: 1", &t, "c: 2", "d: 3", "k: 0"],
        );
    }

    #[test]
    fn reformat_merges_the_same_both_ways() {
        let file = |sep: &str, [ap, bh]: [u32; 2]| {
            let n = |h: u32, p: u32| format!("{{{sep}h: {h},{sep}p: {p},{sep}u: 1{sep}}}");
            let (a, b) = (n(0, ap), n(bh, 1));
            format!("const x = {{{sep}a: {a},{sep}b: {b}{sep}}};\nfunction f() {{}}\n")
        };
        let base = file(" ", [0, 1]);
        let [x, y] = both_ways(&base, &file("\n  ", [0, 1]), &file(" ", [20, 21]));
        for m in [x, y] {
            assert_eq!(m.conflicts(), 0, "{}", m.text());
            assert!(m.text().contains("p: 20") && m.text().contains("h: 21"));
        }
    }

    #[test]
    fn one_key_clash_beside_a_spread_stays_narrow() {
        let file =
            |a: u32| format!("const x = {{\n  ...d,\n  a: {a},\n  b: 2,\n}};\nfunction f() {{}}\n");
        for m in both_ways(&file(1), &file(8), &file(9)) {
            assert_eq!(m.conflicts(), 1);
            let text = m.text();
            assert_eq!(text.matches("...d").count(), 1, "{text}");
            assert_eq!(text.matches("b: 2").count(), 1, "{text}");
        }
    }

    #[test]
    fn comment_clash_and_nested_addition_order() {
        for [b, o, t] in [
            [
                "{ \n// note\n }",
                "{\n  \n// note\n\n  'x': f(31)\n  }",
                "{ 'x': f(32), \n// note\n }",
            ],
            [
                "{\n  a: 0,\n  b: {\n  h: 1,\n  p: 1,\n  u: 1,\n  v: 1\n  }\n  }",
                "{\n  a: f(10),\n  x: f(31),\n  b: {\n  h: 1,\n  p: 1,\n  u: 1,\n  v: 1\n  }\n  }",
                "{\n  a: 0,\n  'z': {\n  h: 32,\n  p: 32,\n  u: 32,\n  v: 32\n  }\n  }",
            ],
        ] {
            let [b, o, t] = [b, o, t].map(|s| format!("const x = {s};\nfunction after() {{}}\n"));
            for (l, r) in [(&o, &t), (&t, &o)] {
                let m = crate::merge::merge_files_report(
                    "x.ts".as_ref(),
                    &b,
                    l,
                    r,
                    &Default::default(),
                )
                .unwrap();
                assert_eq!(
                    m.outcome.conflicts(),
                    usize::from(b.contains("note")),
                    "{m:?}"
                );
            }
        }
    }
}
