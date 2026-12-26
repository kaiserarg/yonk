//! Different objects both sides insert at one place in a list of named
//! objects (bead yonk-cw5k9.39): menus, link lists, author lists.
//!
//! ```text
//! items: [
//!   { name: 'Unity', url: '/unity' },
//!   // ours adds { name: 'MAUI', .. } here, theirs { name: 'Blazor', .. }
//!   { name: 'Flask', url: '/flask' },
//! ]
//! ```
//!
//! [`merge`] keeps both, ours first. The list can be the value of a top-level
//! constant or be nested in its objects and lists. Git's conflict there starts
//! and ends inside an entry, so whole entries are merged, not lines.
//!
//! It only answers when each side's one change to the unit is to insert
//! objects, every object of the list has a `name`, `url` or `author_id` of
//! its own, and no two new objects look like the same one, or like rivals for
//! one place. Anything else, such as a spread, a call, a comment in the list,
//! or a new object that uses a name the other side's list doesn't, is `None`:
//! the unit stays a conflict. The result is parsed again and must hold exactly
//! the items meant.
//!
//! The list can also be in the one argument of a call that is a statement of a
//! function (bead yonk-cw5k9.73):
//!
//! ```text
//! registry.register({
//!   pluginId: 'core',
//!   configs: [
//!     { id: Components.TableV1, component: Table },
//!     // ours adds { id: Components.FormV1, component: Form } here, ..
//!   ],
//! });
//! ```
//!
//! There every object needs an `id` of its own, all strings or numbers or all
//! members of one constant ([`ids_distinct`]), and none may have a key for its
//! place, such as `order`. A new object may use a name the other side's list
//! doesn't, as each side imports its own component: the checks of the whole
//! file find one that the merge leaves without a definition. They don't look
//! at the members of a constant, so [`ids_untouched`] and [`constant_agrees`]
//! do: a constant that the file defines must be the same in all three versions
//! and give every `id` another value. That two members of an imported one have
//! the same value can't be seen here.
//!
//! When the two objects go to different places of the list, git's line merge
//! is clean, also if they are two versions of one entry: the same `name`,
//! another `url`. [`doubled`] finds that in a clean merge, in any list of a
//! constant, and the unit becomes a conflict (bead yonk-cw5k9.53). It can only
//! refuse a merge, never make one. Names are compared as `list_append` does.

use super::object_keys::{literal, ItemName, Shape};
use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// The keys that can tell the objects of a list apart.
const IDENTITY: [&str; 3] = ["name", "url", "author_id"];

/// Keys that a new object of ours and one of theirs may not share a value of:
/// they would be one object written twice, or two that want one place.
const RIVAL: [&str; 18] = [
    "name",
    "url",
    "author_id",
    "id",
    "key",
    "slug",
    "href",
    "path",
    "value",
    "title",
    "label",
    "order",
    "position",
    "index",
    "priority",
    "default",
    "isDefault",
    "primary",
];

/// Parts of keys that give an object its place on screen, in lower case.
const PLACE: [&str; 7] = [
    "order", "position", "index", "priority", "rank", "weight", "sort",
];

/// Merge the units `[base, ours, theirs]` of `files` when both sides only
/// inserted objects at the same place of the same list. `None` on any doubt.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    let call = kind == EntityKind::Function;
    if !(call || kind == EntityKind::Constant)
        || !matches!(
            lang,
            Language::TypeScript | Language::Tsx | Language::JavaScript
        )
    {
        return None;
    }
    // The end of the definition above can belong to this unit.
    let [(before, b), (before_o, o), (before_t, t)] = texts.map(split_closers);
    if before != before_o || before != before_t {
        return None;
    }
    let [pb, po, pt] = [b, o, t].map(|src| parse_with_tree(lang, src).ok());
    let (pb, po, pt) = (pb?, po?, pt?);
    let srcs = [b, o, t];
    let roots = [&pb, &po, &pt].map(|parsed| parsed.tree.root_node());
    let (stmt, values) = if call {
        let (i, values) = call_argument(roots, srcs)?;
        (Some(i), values)
    } else {
        let [vb, vo, vt] = roots.map(assigned);
        (None, [vb?, vo?, vt?])
    };
    let (path, [lb, lo, lt]) = changed_list(srcs, values)?;
    let (lb, lo, lt) = (List::new(lb, b)?, List::new(lo, o)?, List::new(lt, t)?);

    let k = lb.kept_before(&lo);
    if lb.items.is_empty() || k != lb.kept_before(&lt) {
        return None;
    }
    let new_o = lb.inserted(&lo, k)?;
    let new_t = lb.inserted(&lt, k)?;
    let (add_o, add_t) = (lo.items.get(new_o)?, lt.items.get(new_t)?);
    let all = [&lb.items, add_o, add_t];
    let allowed = if call {
        ids_distinct(all)
            && !all.into_iter().flatten().any(|it| it.placed)
            && !add_o
                .iter()
                .any(|x| add_t.iter().any(|y| x.shares(y, "component")))
            && names_known_in_call(add_o, &lt.items)
            && names_known_in_call(add_t, &lo.items)
            && ids_untouched(add_o, files[0], files[2])
            && ids_untouched(add_t, files[0], files[1])
            && constant_agrees(all, lang, files)
    } else {
        all_distinct(all) && names_known(add_o, &lt.items) && names_known(add_t, &lo.items)
    };
    if !allowed
        || add_o.iter().any(|x| add_t.iter().any(|y| x.rivals(y)))
        || !add_o.iter().chain(add_t).all(Item::is_plainly_named)
    {
        return None;
    }

    let ours_end = add_o.last()?.at.end;
    let theirs = t.get(add_t.first()?.lead..add_t.last()?.at.end)?;
    let merged = [o.get(..ours_end)?, ",", theirs, o.get(ours_end..)?].concat();

    // Parse it again: the list must hold exactly the items meant.
    let again = parse_with_tree(lang, &merged).ok()?;
    let root = again.tree.root_node();
    let value = match stmt {
        Some(i) => argument(*body(root)?.get(i)?, &merged)?.1,
        None => assigned(root)?,
    };
    let list = follow(value, &path)?;
    let got = List::new(list, &merged)?;
    let want = [lb.items.get(..k)?, add_o, add_t, lb.items.get(k..)?];
    got.items
        .iter()
        .map(|it| it.text)
        .eq(want.into_iter().flatten().map(|it| it.text))
        .then(|| [before, &merged].concat())
}

/// Whether a list in `merged`, a clean merge of the units `texts` (base, ours
/// and theirs), holds two different objects that have, or may have, one
/// `name`, while that list repeats no `name` in any input.
pub(super) fn doubled(lang: Language, kind: EntityKind, texts: [&str; 3], merged: &str) -> bool {
    if kind != EntityKind::Constant
        || !matches!(
            lang,
            Language::TypeScript | Language::Tsx | Language::JavaScript
        )
        || !merged.contains("name")
    {
        return false;
    }
    let [_, ours, theirs] = texts;
    // A list that is one side's as it stands is that side's own choice.
    let own = |list: &str| ours.contains(list) || theirs.contains(list);
    let mut suspects = named_lists(lang, merged, own).unwrap_or_default();
    suspects.retain(|list| list.repeats_differently() || list.has_unsure_pair());
    if suspects.is_empty() {
        return false;
    }
    // An input that can't be read explains no repeat.
    let inputs = texts.map(|text| named_lists(lang, text, |_| false).unwrap_or_default());
    suspects.iter().any(|list| {
        let [b, o, t] = inputs.each_ref().map(|lists| list.closest(lists));
        if [b, o, t].into_iter().flatten().any(NamedList::repeats) {
            return false;
        }
        list.repeats_differently() || list.unsure_from_both([b, o, t])
    })
}

/// The objects with a `name` in one list, in order: their text and `name`.
struct NamedList(Vec<(String, ItemName)>);

/// Every list in `unit` that holds objects with a `name`, at any depth, but
/// for those whose source text `skip` accepts. Comments, spreads and other
/// items in a list are passed over. `None` if `unit` doesn't parse.
fn named_lists(lang: Language, unit: &str, skip: impl Fn(&str) -> bool) -> Option<Vec<NamedList>> {
    let (_, src) = split_closers(unit);
    let parsed = parse_with_tree(lang, src).ok()?;
    let mut lists = Vec::new();
    let mut todo = vec![parsed.tree.root_node()];
    while let Some(node) = todo.pop() {
        let children = named_children(node);
        if node.kind() == "array" && !src.get(node.byte_range()).map_or(true, &skip) {
            let items: Vec<&str> = children
                .iter()
                .filter(|n| !matches!(n.kind(), "comment" | "spread_element"))
                .filter_map(|n| src.get(n.byte_range()))
                .filter(|text| text.contains("name"))
                .collect();
            lists.extend(named_list(lang, &items));
        }
        todo.extend(children);
    }
    Some(lists)
}

/// Reads the `name`s of `items` with the reader `list_append` uses, which
/// takes a constant that is one plain list.
fn named_list(lang: Language, items: &[&str]) -> Option<NamedList> {
    if items.is_empty() {
        return None;
    }
    let unit = format!("const x = [\n{}\n];\n", items.join(",\n"));
    let named: Vec<_> = literal(lang, &unit, Shape::List)?
        .items
        .into_iter()
        .filter_map(|it| Some((it.text.to_owned(), it.name?)))
        .collect();
    (!named.is_empty()).then_some(NamedList(named))
}

/// A `name` that can be compared: whether it is a plain string, and its text.
fn certain(name: &ItemName) -> Option<(bool, &str)> {
    match name {
        ItemName::Plain(text) => Some((true, text)),
        ItemName::Code(text) => Some((false, text)),
        ItemName::Unsure => None,
    }
}

impl NamedList {
    /// Whether two items have one `name`.
    fn repeats(&self) -> bool {
        let mut seen = HashSet::new();
        let mut names = self.0.iter().filter_map(|(_, name)| certain(name));
        names.any(|name| !seen.insert(name))
    }

    /// Whether two items with different text have one `name`.
    fn repeats_differently(&self) -> bool {
        let mut first = HashMap::new();
        self.0.iter().any(|(text, name)| {
            certain(name).is_some_and(|name| *first.entry(name).or_insert(text) != text)
        })
    }

    /// Whether an item's `name` may equal that of another, different item.
    fn has_unsure_pair(&self) -> bool {
        self.0.iter().any(|(_, name)| *name == ItemName::Unsure)
            && self.0.windows(2).any(|w| matches!(w, [a, b] if a.0 != b.0))
    }

    /// Whether ours and theirs each brought an item of this merged list, and
    /// the `name`s of the two may be equal.
    fn unsure_from_both(&self, inputs: [Option<&NamedList>; 3]) -> bool {
        let [b, o, t] = inputs.map(|list| list.map(NamedList::texts).unwrap_or_default());
        // The items only `side` has.
        let brought = |side: &HashSet<&str>, other: &HashSet<&str>| -> Vec<&ItemName> {
            self.0
                .iter()
                .filter(|(text, _)| {
                    let text = text.as_str();
                    side.contains(text) && !other.contains(text) && !b.contains(text)
                })
                .map(|(_, name)| name)
                .collect()
        };
        let (ours, theirs) = (brought(&o, &t), brought(&t, &o));
        let unsure = |names: &[&ItemName]| names.contains(&&ItemName::Unsure);
        !ours.is_empty() && !theirs.is_empty() && (unsure(&ours) || unsure(&theirs))
    }

    fn texts(&self) -> HashSet<&str> {
        self.0.iter().map(|(text, _)| text.as_str()).collect()
    }

    /// The list of `lists` that this merged one comes from: the one that
    /// shares most items, where the same `name` alone counts half. Not found
    /// by its place, which a list added above it shifts.
    fn closest<'l>(&self, lists: &'l [NamedList]) -> Option<&'l NamedList> {
        let mut best = (0, None);
        for list in lists {
            let texts = list.texts();
            let names: HashSet<_> = list.0.iter().filter_map(|(_, n)| certain(n)).collect();
            let points = self.0.iter().map(|(text, name)| {
                if texts.contains(text.as_str()) {
                    2
                } else {
                    usize::from(certain(name).is_some_and(|name| names.contains(&name)))
                }
            });
            let score: usize = points.sum();
            // Of two that fit alike, the one that explains no repeat.
            let tie = score > 0 && score == best.0;
            if score > best.0 || (tie && best.1.is_some_and(NamedList::repeats)) {
                best = (score, Some(list));
            }
        }
        best.1
    }
}

/// `unit`, cut where its own code starts: after whitespace and the closers of
/// the definition above it.
fn split_closers(unit: &str) -> (&str, &str) {
    let code = unit.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    unit.split_at(unit.len() - code.len())
}

/// The value of the TS/JS `const x = <value>` (optionally exported) that
/// `root` starts with, if it declares one name.
fn assigned(root: Node) -> Option<Node> {
    let stmt = named_children(root)
        .into_iter()
        .find(|n| n.kind() != "comment")?;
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
    bare(d.child_by_field_name("value")?)
}

/// The statement that differs in the function each of `roots` holds, and the
/// argument of its call. `None` when more than one statement differs, or the
/// call isn't the same in all three but for its argument.
fn call_argument<'t>(roots: [Node<'t>; 3], srcs: [&str; 3]) -> Option<(usize, [Node<'t>; 3])> {
    let [b, o, t] = roots.map(body);
    let (b, o, t) = (b?, o?, t?);
    if b.len() != o.len() || b.len() != t.len() {
        return None;
    }
    let [src_b, src_o, src_t] = srcs;
    let mut differs = b
        .into_iter()
        .zip(o)
        .zip(t)
        .enumerate()
        .filter(|(_, ((b, o), t))| {
            let base = src_b.get(b.byte_range());
            base.is_none() || base != src_o.get(o.byte_range()) || base != src_t.get(t.byte_range())
        });
    let (i, ((b, o), t)) = differs.next()?;
    if differs.next().is_some() {
        return None;
    }
    let (callee_b, b) = argument(b, src_b)?;
    let (callee_o, o) = argument(o, src_o)?;
    let (callee_t, t) = argument(t, src_t)?;
    (callee_b == callee_o && callee_b == callee_t).then_some((i, [b, o, t]))
}

/// The statements and comments in the body of the one (async) `function` that
/// `root` holds, optionally exported.
fn body(root: Node) -> Option<Vec<Node>> {
    let mut stmts = named_children(root);
    stmts.retain(|n| n.kind() != "comment");
    let [stmt] = stmts.as_slice() else {
        return None;
    };
    let decl = if stmt.kind() == "export_statement" {
        stmt.child_by_field_name("declaration")?
    } else {
        *stmt
    };
    (decl.kind() == "function_declaration")
        .then(|| decl.child_by_field_name("body").map(named_children))?
}

/// What the statement `stmt` calls, a name or an `a.b`, and the one argument.
/// The result of the call may only be awaited: if it is assigned, returned or
/// used in another call, the place of an item in the list may count.
fn argument<'t, 's>(stmt: Node<'t>, src: &'s str) -> Option<(&'s str, Node<'t>)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let mut call = stmt.named_child(0)?;
    if call.kind() == "await_expression" {
        call = call.named_child(0)?;
    }
    if call.kind() != "call_expression" {
        return None;
    }
    let callee = call.child_by_field_name("function")?;
    let mut part = callee;
    while part.kind() == "member_expression" {
        part = part.child_by_field_name("object")?;
    }
    let args = call.child_by_field_name("arguments")?;
    if !matches!(part.kind(), "identifier" | "this") || args.kind() != "arguments" {
        return None;
    }
    let args = named_children(args);
    let [arg] = args.as_slice() else {
        return None;
    };
    Some((src.get(callee.byte_range())?, bare(*arg)?))
}

/// `value` without the `as T` and `satisfies T` after it.
fn bare(mut value: Node) -> Option<Node> {
    while matches!(value.kind(), "as_expression" | "satisfies_expression") {
        value = value.named_child(0)?;
    }
    Some(value)
}

/// The value an entry of an object or a list holds.
fn entry_value(entry: Node) -> Option<Node> {
    bare(if entry.kind() == "pair" {
        entry.child_by_field_name("value")?
    } else {
        entry
    })
}

/// The one list that both sides made longer in `values` (of base, ours and
/// theirs), and the entry to step into at each level on the way to it. `None`
/// when more than one entry differs at a level.
fn changed_list<'t>(
    srcs: [&str; 3],
    mut values: [Node<'t>; 3],
) -> Option<(Vec<usize>, [Node<'t>; 3])> {
    let text = |side: usize, node: Node| srcs.get(side)?.get(node.byte_range());
    let mut path = Vec::new();
    loop {
        let kind = values[0].kind();
        if !matches!(kind, "object" | "array") || values.iter().any(|v| v.kind() != kind) {
            return None;
        }
        let [b, o, t] = values.map(named_children);
        if b.len() != o.len() || b.len() != t.len() {
            let longer = o.len() > b.len() && t.len() > b.len();
            return (kind == "array" && longer).then_some((path, values));
        }
        let mut differs = (0..b.len()).filter(|&i| {
            let base = text(0, b[i]);
            base.is_none() || base != text(1, o[i]) || base != text(2, t[i])
        });
        let i = differs.next()?;
        if differs.next().is_some() {
            return None;
        }
        let entries = [b[i], o[i], t[i]];
        if kind == "object" {
            let key = |side: usize| {
                let pair = Some(entries[side]).filter(|n| n.kind() == "pair")?;
                text(side, pair.child_by_field_name("key")?)
            };
            let base = key(0)?;
            if key(1)? != base || key(2)? != base {
                return None;
            }
        }
        path.push(i);
        let [b, o, t] = entries.map(entry_value);
        values = [b?, o?, t?];
    }
}

/// The node that `path` of [`changed_list`] leads to from `value`.
fn follow<'t>(mut value: Node<'t>, path: &[usize]) -> Option<Node<'t>> {
    for &i in path {
        value = entry_value(*named_children(value).get(i)?)?;
    }
    Some(value)
}

/// One object of a list.
struct Item<'a> {
    /// Where the whitespace before it starts, after the comma or bracket.
    lead: usize,
    at: Range<usize>,
    text: &'a str,
    /// Its own keys and their values.
    fields: HashMap<&'a str, Value<'a>>,
    /// The variables, `a.b` accesses and types it uses.
    names: HashSet<&'a str>,
    /// Whether it, or an object in it, has a key like those of [`PLACE`].
    placed: bool,
}

#[derive(Clone, Copy)]
struct Value<'a> {
    /// The inside of a string, or the source text of anything else.
    text: &'a str,
    /// A non-empty string without escapes, or a decimal integer.
    plain: bool,
    /// An `a.b`, not a string that looks like one.
    is_member: bool,
}

impl Item<'_> {
    fn rivals(&self, other: &Item) -> bool {
        RIVAL.iter().any(|key| self.shares(other, key))
    }

    /// Whether both have `key`, with the same value.
    fn shares(&self, other: &Item, key: &str) -> bool {
        let pair = self.fields.get(key).zip(other.fields.get(key));
        pair.is_some_and(|(a, b)| a.text == b.text)
    }

    /// Whether what it has of the [`IDENTITY`] keys can be compared.
    fn is_plainly_named(&self) -> bool {
        IDENTITY
            .iter()
            .all(|key| self.fields.get(key).map_or(true, |v| v.plain))
    }
}

/// Whether one of the [`IDENTITY`] keys is in every object, each time with
/// another value.
fn all_distinct(items: [&[Item]; 3]) -> bool {
    IDENTITY.iter().any(|key| {
        let mut seen = HashSet::new();
        items.into_iter().flatten().all(|it| {
            let value = it.fields.get(key).filter(|v| v.plain);
            value.is_some_and(|v| seen.insert(v.text))
        })
    })
}

/// Whether every object has another `id`, and all are written in one way: as
/// plain values, or as members of one constant. `'form'` and `Components.Form`
/// may be the same, and so may members of two constants.
fn ids_distinct(items: [&[Item]; 3]) -> bool {
    let mut seen = HashSet::new();
    let mut form = None;
    items.into_iter().flatten().all(|it| {
        let Some(id) = it.fields.get("id") else {
            return false;
        };
        let constant = member_of(id);
        (id.plain || constant.is_some())
            && *form.get_or_insert(constant) == constant
            && seen.insert(id.text)
    })
}

/// `Components` of the value `Components.Form`. A name that doesn't start with
/// a capital may be a variable: `props.id`.
fn member_of<'a>(value: &Value<'a>) -> Option<&'a str> {
    let word = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$'))
    };
    let (constant, member) = value.text.split_once('.').filter(|_| value.is_member)?;
    let capital = constant.starts_with(|c: char| c.is_ascii_uppercase());
    (capital && word(constant) && word(member)).then_some(constant)
}

/// Whether the file `other` has the same lines with the member (`Form` of
/// `Components.Form`) that the `id` of each `new` object names as `base` has.
/// If not, the other side may have removed it or given it another value.
fn ids_untouched(new: &[Item], base: &str, other: &str) -> bool {
    new.iter()
        .filter_map(|it| it.fields.get("id").filter(|id| id.is_member))
        .filter_map(|id| id.text.rsplit('.').next())
        .all(|member| {
            let lines = |file| str::lines(file).filter(|line| line.contains(member));
            lines(base).eq(lines(other))
        })
}

/// Whether the constant whose members are the `id`s of `items` is the same in
/// all three `files`, and each `id` has another value if they define it. Two
/// sides may each add a member with the same value, which no name shows.
fn constant_agrees(items: [&[Item]; 3], lang: Language, files: [&str; 3]) -> bool {
    let ids = || {
        items
            .into_iter()
            .flatten()
            .filter_map(|it| it.fields.get("id"))
    };
    let Some(constant) = ids().find_map(member_of) else {
        return true; // plain values, which `ids_distinct` compared
    };
    let agree = || {
        let [b, o, t] = files.map(|file| parse_with_tree(lang, file).ok());
        let (b, o, t) = (b?, o?, t?);
        let base = Uses::of(constant, b.tree.root_node(), files[0])?;
        if base != Uses::of(constant, o.tree.root_node(), files[1])?
            || base != Uses::of(constant, t.tree.root_node(), files[2])?
        {
            return None;
        }
        let Some(values) = base.values else {
            return Some(true); // imported
        };
        let mut seen = HashSet::new();
        Some(ids().all(|id| {
            let member = id.text.rsplit('.').next();
            let value = member.and_then(|member| values.get(member));
            value.is_some_and(|value| seen.insert(value))
        }))
    };
    agree().unwrap_or(false)
}

/// What a file says about a constant, other than reading its members.
#[derive(PartialEq)]
struct Uses<'a> {
    /// The statements that define it or use it whole, and its imports.
    statements: Vec<[&'a str; 2]>,
    /// Its members and their values, if the file defines it.
    values: Option<HashMap<&'a str, &'a str>>,
}

impl<'a> Uses<'a> {
    /// `None` if the file writes to `constant`, defines it twice, or defines
    /// it as anything but an object or `enum` of plain values.
    fn of(constant: &str, root: Node, src: &'a str) -> Option<Self> {
        let mut uses = Uses {
            statements: Vec::new(),
            values: None,
        };
        let mut todo = vec![root];
        while let Some(node) = todo.pop() {
            todo.extend(named_children(node));
            let is_name = matches!(
                node.kind(),
                "identifier"
                    | "type_identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
            );
            if !is_name || src.get(node.byte_range())? != constant {
                continue;
            }
            let parent = node.parent()?;
            let is = |field: &str| parent.child_by_field_name(field) == Some(node);
            // A type of that name has no members to read, but a class has.
            if node.kind() == "type_identifier" && !parent.kind().contains("class") {
                continue;
            }
            let is_member = matches!(parent.kind(), "member_expression" | "subscript_expression")
                && is("object");
            if is_written(if is_member { parent } else { node })? {
                return None;
            }
            if is_member {
                continue;
            }
            if parent.kind() == "import_specifier" {
                let from = enclosing(parent, |n| n.kind() == "import_statement")?;
                let from = from.child_by_field_name("source")?;
                uses.statements
                    .push([src.get(parent.byte_range())?, src.get(from.byte_range())?]);
                continue;
            }
            if is("name") && parent.kind() != "export_specifier" {
                let values = members(parent, src)?;
                if uses.values.replace(values).is_some() {
                    return None;
                }
            }
            let statement = enclosing(node, |n| {
                n.parent()
                    .map_or(true, |p| matches!(p.kind(), "program" | "statement_block"))
            })?;
            uses.statements.push([src.get(statement.byte_range())?, ""]);
        }
        Some(uses)
    }
}

/// The nearest node around `node`, or itself, that `is` accepts.
fn enclosing<'t>(mut node: Node<'t>, is: impl Fn(Node) -> bool) -> Option<Node<'t>> {
    while !is(node) {
        node = node.parent()?;
    }
    Some(node)
}

/// Whether the code around `target` assigns to it or deletes it.
fn is_written(target: Node) -> Option<bool> {
    let parent = target.parent()?;
    Some(match parent.kind() {
        "assignment_expression" | "augmented_assignment_expression" => {
            parent.child_by_field_name("left")? == target
        }
        "update_expression" => true,
        "unary_expression" => parent.child_by_field_name("operator")?.kind() == "delete",
        _ => false,
    })
}

/// The members that `definition`, a `Tools = { .. }` or `enum Tools { .. }`,
/// gives plain values.
fn members<'a>(definition: Node, src: &'a str) -> Option<HashMap<&'a str, &'a str>> {
    let is_enum = definition.kind() == "enum_declaration";
    let body = match definition.kind() {
        "enum_declaration" => definition.child_by_field_name("body")?,
        "variable_declarator" => bare(definition.child_by_field_name("value")?)?,
        _ => return None,
    };
    if !is_enum && body.kind() != "object" {
        return None;
    }
    let mut members = HashMap::new();
    for entry in named_children(body) {
        if entry.kind() == "comment" {
            continue;
        }
        let (key, value) = if is_enum {
            // One without a value has a number, which may be another's too.
            let name = entry.child_by_field_name("name")?;
            let value = entry.child_by_field_name("value")?;
            (name_of(name, src)?, value)
        } else {
            (key_of(entry, src)?, entry_value(entry)?)
        };
        let value = value_of(value, src).filter(|value| value.plain)?;
        if members.insert(key, value.text).is_some() {
            return None;
        }
    }
    Some(members)
}

/// [`names_known`] in a call: a new object may also use its own `id`, and a
/// name that is all of a field's value, such as the component it is for.
fn names_known_in_call(new: &[Item], other: &[Item]) -> bool {
    new.iter().all(|it| {
        it.names.iter().all(|name| {
            other.iter().any(|x| x.names.contains(name))
                || it.fields.get("id").is_some_and(|id| id.text == *name)
                || (!name.contains('.') && it.fields.values().any(|v| !v.plain && v.text == *name))
        })
    })
}

/// Whether the other side's list uses every name that `new` does. If not, the
/// other side may have removed or renamed what it stands for.
fn names_known(new: &[Item], other: &[Item]) -> bool {
    new.iter()
        .flat_map(|it| &it.names)
        .all(|name| other.iter().any(|it| it.names.contains(name)))
}

/// A list of plain objects, each starting on a line of its own.
struct List<'a> {
    src: &'a str,
    /// Just after the `[`, and where the `]` is.
    open: usize,
    close: usize,
    items: Vec<Item<'a>>,
}

impl<'a> List<'a> {
    fn new(array: Node, src: &'a str) -> Option<Self> {
        let range = array.byte_range();
        let (open, close) = (range.start + 1, range.end.checked_sub(1)?);
        let mut items = Vec::new();
        let mut at = open;
        for child in named_children(array) {
            let range = child.byte_range();
            let gap = src.get(at..range.start)?;
            let lead = if items.is_empty() {
                gap
            } else {
                gap.strip_prefix(',')?
            };
            if !blank(lead) || !lead.contains('\n') {
                return None;
            }
            at = range.end;
            items.push(item(child, range.start - lead.len(), src)?);
        }
        let tail = src.get(at..close)?;
        blank(tail.strip_prefix(',').unwrap_or(tail)).then_some(List {
            src,
            open,
            close,
            items,
        })
    }

    /// How many items `side` starts with that are base's (`self`).
    fn kept_before(&self, side: &List) -> usize {
        let pairs = self.items.iter().zip(&side.items);
        pairs.take_while(|(b, s)| b.text == s.text).count()
    }

    /// The items `side` inserted after item `k` of base (`self`), if that is
    /// all it changed in the unit.
    fn inserted(&self, side: &List, k: usize) -> Option<Range<usize>> {
        let more = side.items.len().checked_sub(self.items.len())?;
        let end_before = |list: &List| match k.checked_sub(1) {
            Some(last) => list.items.get(last).map(|it| it.at.end),
            None => Some(list.open),
        };
        let start_after = |list: &List, i: usize| match list.items.get(i) {
            Some(it) => it.at.start,
            None => list.close,
        };
        let same = self.src.get(..end_before(self)?)? == side.src.get(..end_before(side)?)?
            && self.src.get(start_after(self, k)..)?
                == side.src.get(start_after(side, k + more)..)?;
        (same && more > 0).then_some(k..k + more)
    }
}

/// The list item `node`, if it is an object of plain values only: nothing in
/// it runs code or takes entries from elsewhere.
fn item<'a>(node: Node, lead: usize, src: &'a str) -> Option<Item<'a>> {
    if node.kind() != "object" {
        return None;
    }
    let mut fields = HashMap::new();
    for pair in named_children(node) {
        let key = key_of(pair, src)?;
        let value = value_of(entry_value(pair)?, src)?;
        if fields.insert(key, value).is_some() {
            return None;
        }
    }
    let mut names = HashSet::new();
    let mut placed = false;
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        match n.kind() {
            "object"
            | "array"
            | "template_string"
            | "template_substitution"
            | "binary_expression" => todo.extend(named_children(n)),
            "unary_expression" => {
                if n.child_by_field_name("operator")?.kind() == "delete" {
                    return None;
                }
                todo.extend(named_children(n));
            }
            "pair" => {
                let key = key_of(n, src)?.to_ascii_lowercase();
                placed |= PLACE.iter().any(|part| key.contains(part));
                todo.push(n.child_by_field_name("value")?);
            }
            "member_expression" => {
                names.insert(src.get(n.byte_range())?);
                todo.push(n.child_by_field_name("object")?);
            }
            "identifier" => {
                names.insert(src.get(n.byte_range())?);
            }
            "as_expression" | "satisfies_expression" => {
                let mut parts = named_children(n).into_iter();
                todo.push(parts.next()?);
                type_names(parts.collect(), src, &mut names)?;
            }
            "string" | "string_fragment" | "escape_sequence" | "number" | "true" | "false"
            | "null" | "undefined" => {}
            _ => return None,
        }
    }
    let at = node.byte_range();
    Some(Item {
        lead,
        text: src.get(at.clone())?,
        at,
        fields,
        names,
        placed,
    })
}

/// Adds the names that the types in `todo` use to `names`.
fn type_names<'a>(mut todo: Vec<Node>, src: &'a str, names: &mut HashSet<&'a str>) -> Option<()> {
    while let Some(n) = todo.pop() {
        if matches!(n.kind(), "identifier" | "type_identifier") {
            names.insert(src.get(n.byte_range())?);
        }
        todo.extend(named_children(n));
    }
    Some(())
}

/// The name of a `key: value` or `'key': value`.
fn key_of<'a>(pair: Node, src: &'a str) -> Option<&'a str> {
    if pair.kind() != "pair" {
        return None;
    }
    name_of(pair.child_by_field_name("key")?, src)
}

/// The name that the `key` of an object or `enum` stands for.
fn name_of<'a>(key: Node, src: &'a str) -> Option<&'a str> {
    match key.kind() {
        "property_identifier" => src
            .get(key.byte_range())
            .filter(|name| !name.contains('\\')),
        "string" => value_of(key, src).filter(|v| v.plain).map(|v| v.text),
        _ => None,
    }
}

fn value_of<'a>(value: Node, src: &'a str) -> Option<Value<'a>> {
    let text = src.get(value.byte_range())?;
    Some(match value.kind() {
        "string" => {
            let text = text.get(1..text.len().checked_sub(1)?)?;
            Value {
                text,
                plain: !text.is_empty() && !text.contains('\\'),
                is_member: false,
            }
        }
        "number" => Value {
            text,
            plain: text.bytes().all(|c| c.is_ascii_digit()),
            is_member: false,
        },
        kind => Value {
            text,
            plain: false,
            is_member: kind == "member_expression",
        },
    })
}

fn blank(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_whitespace())
}
