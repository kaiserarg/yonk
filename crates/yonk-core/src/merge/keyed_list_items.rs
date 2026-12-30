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
//! When the two objects go to different places of the list, git's line merge
//! is clean, also if they are two versions of one entry: the same `name`,
//! another `url`. [`doubled`] finds that in a clean merge, in any list of a
//! constant, and the unit becomes a conflict (bead yonk-cw5k9.53). It can only
//! refuse a merge, never make one. Names are compared as `list_append` does.
//!
//! A function is read too, but only its registrations, such as
//! `widgetRegistry.register({ configs: [..] })` (bead yonk-cw5k9.73, see
//! [`registered`]). Code says more about order than data does, so this allows
//! far less than the constant case, and lists what it accepts, not what it
//! refuses.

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

/// The keys of the objects a function may register. Any other key, such as a
/// place on screen or an order, is a conflict.
const REGISTERED_KEYS: [&str; 5] = ["id", "name", "title", "description", "component"];

/// The entries of `register({..})` that hold a list this rule reads.
const REGISTERED_LISTS: [&str; 3] = ["configs", "definitions", "entries"];

/// A comment in the function with a word that starts like one of these may say
/// that the order of the list matters.
const ORDER_WORDS: [&str; 14] = [
    "order", "sort", "first", "last", "before", "after", "priorit", "preced", "sequence",
    "position", "earlier", "later", "wins", "alphabet",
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
    let roots = [&pb, &po, &pt].map(|p| p.tree.root_node());
    let (path, [lb, lo, lt]) = if call {
        registered_list(srcs, roots)?
    } else {
        let [b, o, t] = roots.map(assigned);
        changed_list(srcs, [b?, o?, t?])?
    };
    let (lb, lo, lt) = (List::new(lb, b)?, List::new(lo, o)?, List::new(lt, t)?);

    let k = lb.kept_before(&lo);
    if lb.items.is_empty() || k != lb.kept_before(&lt) {
        return None;
    }
    let new_o = lb.inserted(&lo, k)?;
    let new_t = lb.inserted(&lt, k)?;
    let (add_o, add_t) = (lo.items.get(new_o)?, lt.items.get(new_t)?);
    if add_o.iter().any(|x| add_t.iter().any(|y| x.rivals(y)))
        || !add_o.iter().chain(add_t).all(Item::is_plainly_named)
    {
        return None;
    }
    if call {
        if k != lb.items.len() || !registrable(&lb.items, [add_o, add_t], files, lang) {
            return None;
        }
    } else if !all_distinct([&lb.items, add_o, add_t])
        || !names_known(add_o, &lt.items)
        || !names_known(add_t, &lo.items)
    {
        return None;
    }

    let ours_end = add_o.last()?.at.end;
    let theirs = t.get(add_t.first()?.lead..add_t.last()?.at.end)?;
    let merged = [o.get(..ours_end)?, ",", theirs, o.get(ours_end..)?].concat();

    // Parse it again: the list must hold exactly the items meant.
    let again = parse_with_tree(lang, &merged).ok()?;
    let root = again.tree.root_node();
    let list = if call {
        *registered(root, &merged).get(*path.first()?)?
    } else {
        follow(assigned(root)?, &path)?
    };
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
    if kind == EntityKind::Function {
        return registered_twice(lang, texts, merged);
    }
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

/// The lists that the calls `<..Registry>.register({ configs: [..] })` under
/// `root` hold, in the order of the source. A registry finds an entry by its
/// `id`; other calls, such as a router's, may use the order.
fn registered<'t>(root: Node<'t>, src: &str) -> Vec<Node<'t>> {
    let text = |node: Node| src.get(node.byte_range()).unwrap_or_default();
    let mut lists = Vec::new();
    let mut todo = vec![root];
    while let Some(node) = todo.pop() {
        todo.extend(named_children(node));
        if node.kind() != "call_expression" {
            continue;
        }
        let callee = node.child_by_field_name("function");
        let is_register = callee.is_some_and(|f| {
            f.kind() == "member_expression"
                && f.child_by_field_name("property")
                    .is_some_and(|p| text(p) == "register")
                && f.child_by_field_name("object")
                    .is_some_and(|o| o.kind() == "identifier" && text(o).ends_with("Registry"))
        });
        let arguments = node.child_by_field_name("arguments");
        let arguments = arguments.map(named_children).unwrap_or_default();
        let [object] = arguments.as_slice() else {
            continue;
        };
        if !is_register || object.kind() != "object" {
            continue;
        }
        for pair in named_children(*object) {
            if key_of(pair, src).is_some_and(|key| REGISTERED_LISTS.contains(&key)) {
                lists.extend(
                    pair.child_by_field_name("value")
                        .filter(|v| v.kind() == "array"),
                );
            }
        }
    }
    lists.sort_by_key(Node::start_byte);
    lists
}

/// The one list of [`registered`] that both sides changed, and its number.
fn registered_list<'t>(
    srcs: [&str; 3],
    roots: [Node<'t>; 3],
) -> Option<(Vec<usize>, [Node<'t>; 3])> {
    let ordered = |src: &str, root: Node| {
        let mut todo = vec![root];
        while let Some(node) = todo.pop() {
            if node.kind() == "comment" {
                let comment = src.get(node.byte_range()).unwrap_or_default();
                let comment = comment.to_ascii_lowercase();
                let mut words = comment.split(|c: char| !c.is_ascii_alphabetic());
                if words.any(|word| ORDER_WORDS.iter().any(|w| word.starts_with(w))) {
                    return true;
                }
            }
            todo.extend(named_children(node));
        }
        false
    };
    if roots.iter().any(|root| root.has_error())
        || srcs.iter().zip(roots).any(|(src, root)| ordered(src, root))
    {
        return None;
    }
    let lists = [0, 1, 2].map(|i| registered(roots[i], srcs[i]));
    let [b, o, t] = &lists;
    if b.len() != o.len() || b.len() != t.len() {
        return None;
    }
    let text = |side: usize, i: usize| srcs[side].get(lists[side][i].byte_range());
    let mut differs =
        (0..b.len()).filter(|&i| text(0, i) != text(1, i) || text(0, i) != text(2, i));
    let i = differs.next()?;
    if differs.next().is_some() {
        return None;
    }
    Some((vec![i], [b[i], o[i], t[i]]))
}

/// Whether the objects `added` by each side may be registered after those of
/// `base`, going by the files `[base, ours, theirs]`: every object has only
/// [`REGISTERED_KEYS`] and an `id` of its own, the list is not sorted, and
/// each name that a new object uses is an import that both sides agree on.
fn registrable(base: &[Item], added: [&[Item]; 2], files: [&str; 3], lang: Language) -> bool {
    let all = || base.iter().chain(added[0]).chain(added[1]);
    let [Some(in_base), Some(in_ours), Some(in_theirs)] = files.map(|file| imports(lang, file))
    else {
        return false;
    };
    // The constant an `id` is a member of, or "" for a string.
    let constant = |it: &Item| -> Option<String> {
        let id = it.fields.get("id")?;
        if id.plain {
            return Some(String::new());
        }
        let (root, member) = id.text.split_once('.')?;
        let word =
            |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        (root.starts_with(|c: char| c.is_ascii_uppercase())
            && word(root)
            && word(member)
            && it.names.contains(id.text)
            && [&in_base, &in_ours, &in_theirs]
                .iter()
                .all(|file| file.contains_key(root)))
        .then(|| root.to_owned())
    };
    let Some(first) = base.first().and_then(constant) else {
        return false;
    };
    let mut seen = HashSet::new();
    let each_named = all().all(|it| {
        it.fields.keys().all(|key| REGISTERED_KEYS.contains(key))
            && constant(it).as_ref() == Some(&first)
            && it.fields.get("id").is_some_and(|id| seen.insert(id.text))
    });
    // A list in the order of one of its keys asks for a place, not the end.
    let sorted = REGISTERED_KEYS.iter().any(|key| {
        let values: Option<Vec<String>> = base
            .iter()
            .map(|it| Some(it.fields.get(key)?.text.to_ascii_lowercase()))
            .collect();
        values.is_some_and(|v| {
            v.windows(2).all(|w| w[0] <= w[1]) || v.windows(2).all(|w| w[0] >= w[1])
        })
    });
    let known = |new: &[Item], mine: &Imports, other: &Imports| {
        new.iter()
            .flat_map(|it| &it.names)
            .filter(|name| !name.contains('.'))
            .all(|name| {
                let from = mine.get(*name);
                from.is_some()
                    && match in_base.get(*name) {
                        Some(_) => other.get(*name) == from,
                        None => other.get(*name).map_or(true, |o| Some(o) == from),
                    }
            })
    };
    // Two objects are always in some order: it takes three to tell.
    base.len() > 2
        && each_named
        && !sorted
        && known(added[0], &in_ours, &in_theirs)
        && known(added[1], &in_theirs, &in_ours)
}

/// The names a file imports, each with the module it is from.
type Imports = HashMap<String, String>;

fn imports(lang: Language, file: &str) -> Option<Imports> {
    let parsed = parse_with_tree(lang, file).ok()?;
    let text = |node: Node| file.get(node.byte_range()).unwrap_or_default();
    let mut names = Imports::new();
    for stmt in named_children(parsed.tree.root_node()) {
        if stmt.kind() != "import_statement" {
            continue;
        }
        let Some(from) = stmt.child_by_field_name("source") else {
            continue;
        };
        let mut todo = named_children(stmt);
        while let Some(node) = todo.pop() {
            match node.kind() {
                "identifier" => {
                    names.insert(text(node).to_owned(), text(from).to_owned());
                }
                "import_specifier" => {
                    let name = node
                        .child_by_field_name("alias")
                        .or_else(|| node.child_by_field_name("name"));
                    if let Some(name) = name {
                        names.insert(text(name).to_owned(), text(from).to_owned());
                    }
                }
                "import_clause" | "named_imports" | "namespace_import" => {
                    todo.extend(named_children(node))
                }
                _ => {}
            }
        }
    }
    Some(names)
}

/// Whether a list of [`registered`] in `merged` holds one `id` twice, while
/// none in any input does: git merges two registrations at two places of a
/// list cleanly.
fn registered_twice(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) || !merged.contains("register(")
    {
        return false;
    }
    let repeats = |unit: &str| {
        let (_, src) = split_closers(unit);
        let Ok(parsed) = parse_with_tree(lang, src) else {
            return false;
        };
        registered(parsed.tree.root_node(), src)
            .into_iter()
            .any(|list| {
                let mut seen = HashSet::new();
                named_children(list)
                    .into_iter()
                    .flat_map(named_children)
                    .filter(|pair| key_of(*pair, src) == Some("id"))
                    .filter_map(|pair| src.get(pair.child_by_field_name("value")?.byte_range()))
                    .any(|id| !seen.insert(id.trim_matches(['\'', '"'])))
            })
    };
    repeats(merged) && !texts.iter().any(|text| repeats(text))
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
}

#[derive(Clone, Copy)]
struct Value<'a> {
    /// The inside of a string, or the source text of anything else.
    text: &'a str,
    /// A non-empty string without escapes, or a decimal integer.
    plain: bool,
}

impl Item<'_> {
    fn rivals(&self, other: &Item) -> bool {
        RIVAL.iter().any(|key| {
            let pair = self.fields.get(key).zip(other.fields.get(key));
            pair.is_some_and(|(a, b)| a.text == b.text)
        })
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
                key_of(n, src)?;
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
    let key = pair.child_by_field_name("key")?;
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
            }
        }
        "number" => Value {
            text,
            plain: text.bytes().all(|c| c.is_ascii_digit()),
        },
        _ => Value { text, plain: false },
    })
}

fn blank(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_whitespace())
}
