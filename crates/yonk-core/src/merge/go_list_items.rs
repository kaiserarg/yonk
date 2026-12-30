//! Feature flags that both sides add at one place of a top-level Go list
//! (`var flags = []FeatureFlag{{Name: "a"}, ...}`).
//!
//! In a Go list the place of an entry can be a rule: routes, middleware and
//! migrations all have names, and no list of words finds every way to say
//! that the first one wins. So this rule asks for a list whose kind says its
//! entries are looked up by name: the element type is called `FeatureFlag`
//! or `FeatureToggle`. Every other list stays with the line merge.
//!
//! [`merge`] keeps both additions, ours first, and line-merges the rest of
//! the list. A comment stays with the entry below it, or at the end.
//!
//! It also declines for:
//!
//! - an element type declared in the file (its doc may say what the place
//!   means), a list the file reads or changes elsewhere, and a comment that
//!   speaks of order;
//! - an entry without a `Name` that is one plain string, with a number (an
//!   `Order` under any name), or with a field named for a place;
//! - a list sorted by name;
//! - a name twice, a new entry that names another one or shares a string with
//!   the other side's, and a `true` both sides set that the base doesn't
//!   already have twice (a `Default` only one entry may have);
//! - an entry one side changes and the other changes or removes;
//! - an entry removed right beside the shared place, and a comment above an
//!   entry ours adds there (it may head theirs' too).

use super::{line_merge, object_keys};
use crate::line::MergeOptions;
use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Element types whose entries are looked up by name.
const BY_NAME: [&str; 4] = [
    "FeatureFlag",
    "FeatureToggle",
    "featureFlag",
    "featureToggle",
];

/// Words in a comment that may make the place of an entry a rule.
const ORDER_WORDS: &[&str] = &[
    "above",
    "alphabetical",
    "alphabetically",
    "append",
    "appended",
    "ascending",
    "below",
    "bottom",
    "descending",
    "earlier",
    "earliest",
    "final",
    "first",
    "index",
    "last",
    "later",
    "latest",
    "longest",
    "next",
    "order",
    "ordered",
    "ordering",
    "override",
    "overrides",
    "position",
    "precedence",
    "priority",
    "sequence",
    "shortest",
    "sort",
    "sorted",
    "top",
    "turn",
    "win",
    "wins",
];

/// "before" and "after" also speak of the life of one flag, so they count
/// everywhere but above and inside the entries the base already has.
const TIME_WORDS: [&str; 2] = ["after", "before"];

/// Parts of a field name that may hold the place of an entry.
const PLACE_FIELDS: [&str; 7] = [
    "order", "priority", "index", "weight", "rank", "position", "next",
];

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files` (the three whole
/// files), whose line merge conflicts.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Go
        || kind != EntityKind::Constant
        || !texts.iter().all(|t| BY_NAME.iter().any(|n| t.contains(n)))
    {
        return None;
    }
    let base = List::read(texts[0])?;
    let ours = List::read(texts[1])?;
    let theirs = List::read(texts[2])?;
    if ours.variable != base.variable
        || theirs.variable != base.variable
        || ours.element != base.element
        || theirs.element != base.element
        || base.is_sorted()
        || !files.iter().all(|f| file_allows(f, &base))
    {
        return None;
    }

    let at: HashMap<&str, usize> = base
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.name.as_str(), i))
        .collect();
    let ours_added = Added::read(&ours, &at)?;
    let theirs_added = Added::read(&theirs, &at)?;
    for entry in &base.entries {
        let o = ours.find(&entry.name);
        let t = theirs.find(&entry.name);
        let changed = |e: Option<&Entry>| e.map(|e| e.text) != Some(entry.text);
        if changed(o) && changed(t) && o.map(|e| e.text) != t.map(|e| e.text) {
            return None;
        }
    }

    let shared: Vec<usize> = ours_added
        .gaps
        .keys()
        .filter(|g| theirs_added.gaps.contains_key(g))
        .copied()
        .collect();
    if shared.is_empty() {
        return None;
    }
    for &gap in &shared {
        for (side, added) in [(&ours, &ours_added), (&theirs, &theirs_added)] {
            if added.replaced.contains(&gap) {
                return None;
            }
            // The text at the place must still be the base's: a comment that
            // moved from it to a new entry would end up between the two.
            match base.entries.get(gap) {
                Some(next) => {
                    if side.find(&next.name)?.lead != next.lead {
                        return None;
                    }
                }
                None => {
                    if side.tail != base.tail {
                        return None;
                    }
                }
            }
        }
        // Only whole lines can be put side by side.
        let mut new = ours_added.gaps[&gap].iter().chain(&theirs_added.gaps[&gap]);
        if !new.all(|e| e.whole) || ours_added.gaps[&gap].iter().any(|e| has_comment(e.lead)) {
            return None;
        }
    }

    let new_ours: Vec<&Entry> = ours_added.gaps.values().flatten().copied().collect();
    let new_theirs: Vec<&Entry> = theirs_added.gaps.values().flatten().copied().collect();
    if !additions_agree(&base, &new_ours, &new_theirs) {
        return None;
    }

    let ours_rest = ours.without(&shared, &ours_added);
    let theirs_rest = theirs.without(&shared, &theirs_added);
    let rest = line_merge(texts[0], &ours_rest, &theirs_rest, &MergeOptions::default());
    if !rest.is_clean() {
        return None;
    }
    let mut merged = rest.text;
    // From the last place to the first, so the offsets before one still hold.
    let mut places = shared.clone();
    places.sort_unstable_by(|a, b| b.cmp(a));
    for gap in places {
        let list = List::read(&merged)?;
        let offset = match base.entries.get(gap) {
            Some(next) => list.find(&next.name)?.start,
            None => list.tail_start,
        };
        if !merged.get(..offset)?.ends_with('\n') {
            return None;
        }
        let block: String = ours_added.gaps[&gap]
            .iter()
            .chain(&theirs_added.gaps[&gap])
            .map(|e| e.text)
            .collect();
        merged.insert_str(offset, &block);
    }

    // Every entry that should be there, once, and no other.
    let result = List::read(&merged)?;
    let removed = base
        .entries
        .iter()
        .filter(|e| ours.find(&e.name).is_none() || theirs.find(&e.name).is_none())
        .count();
    let expected = (base.entries.len() + new_ours.len() + new_theirs.len()).checked_sub(removed)?;
    let kept = new_ours
        .iter()
        .chain(&new_theirs)
        .all(|e| result.find(&e.name).is_some_and(|r| r.text == e.text));
    (result.entries.len() == expected && kept).then_some(merged)
}

/// A top-level `var x = []T{...}`, cut into the text before its entries, one
/// piece of lines for each entry, and the rest.
struct List<'a> {
    variable: String,
    element: String,
    entries: Vec<Entry<'a>>,
    tail_start: usize,
    head: &'a str,
    tail: &'a str,
}

struct Entry<'a> {
    /// The lines of the entry, with the comments and blank lines above it.
    text: &'a str,
    /// The comments and blank lines above it.
    lead: &'a str,
    start: usize,
    /// Whether it has its lines to itself.
    whole: bool,
    name: String,
    /// Each string value but `Name`, `"true"`, `"false"` and `""`.
    strings: Vec<String>,
    /// The path of each field set to `true`, such as `Generate.React`.
    set: Vec<String>,
}

impl<'a> List<'a> {
    /// `None` for anything but such a list with one plain `Name` per entry,
    /// no name twice, and entries that start their line or follow `}, `.
    fn read(unit: &'a str) -> Option<Self> {
        let (parsed, src, offset) = object_keys::go_parse(unit)?;
        let src: &str = &src;
        let root = parsed.tree.root_node();
        if root.has_error() {
            return None;
        }
        let decl = only(root)?;
        let mut spec = only(of_kind(decl, "var_declaration")?)?;
        if spec.kind() == "var_spec_list" {
            spec = only(spec)?;
        }
        let spec = of_kind(spec, "var_spec")?;
        let mut cursor = spec.walk();
        let mut names = spec.children_by_field_name("name", &mut cursor);
        let variable = src.get(names.next()?.byte_range())?.to_owned();
        if names.next().is_some() {
            return None;
        }
        let value = of_kind(
            only(spec.child_by_field_name("value")?)?,
            "composite_literal",
        )?;
        let list_type = of_kind(value.child_by_field_name("type")?, "slice_type")?;
        let element = list_type.child_by_field_name("element")?;
        let element = match element.kind() {
            "type_identifier" => element,
            "qualified_type" => element.child_by_field_name("name")?,
            _ => return None,
        };
        let element = src.get(element.byte_range())?;
        if !BY_NAME.contains(&element) {
            return None;
        }
        let body = value.child_by_field_name("body")?;

        let at = |byte: usize| byte.checked_sub(offset).filter(|&b| b <= unit.len());
        let line_end = |from: usize| unit.get(from..)?.find('\n').map(|n| from + n + 1);
        let open = at(body.start_byte())? + 1;
        let mut end = line_end(open)?;
        if !is_blank_or_comment(unit.get(open..end)?) {
            return None;
        }
        let head = unit.get(..end)?;
        let mut entries: Vec<Entry> = Vec::new();
        let mut seen = HashSet::new();
        for node in code_children(body) {
            let node = of_kind(node, "literal_element")?;
            let fields = of_kind(only(node)?, "literal_value")?;
            let (from, to) = (at(node.start_byte())?, at(node.end_byte())?);
            // Two entries may share a line, as `}, {`: the piece then ends
            // at the comma.
            let line = unit.get(..from)?.rfind('\n').map_or(0, |n| n + 1).max(end);
            let comma = to + unit.get(to..)?.find(|c: char| !c.is_whitespace())?;
            let after = unit.get(comma..)?.strip_prefix(',')?;
            let next = line_end(to)?;
            let after = unit.get(comma + 1..next).unwrap_or(after).trim_start();
            let next = if after.is_empty() || after.starts_with("//") {
                next
            } else if after.starts_with('{') {
                comma + 1
            } else {
                return None;
            };
            if !unit.get(line..from)?.trim().is_empty() {
                return None;
            }
            let mut entry = Entry {
                text: unit.get(end..next)?,
                lead: unit.get(end..line)?,
                start: end,
                whole: unit.get(..end)?.ends_with('\n') && unit.get(..next)?.ends_with('\n'),
                name: String::new(),
                strings: Vec::new(),
                set: Vec::new(),
            };
            entry.read_fields(fields, src)?;
            if entry.name.is_empty() || !seen.insert(entry.name.to_lowercase()) {
                return None;
            }
            entries.push(entry);
            end = next;
        }
        Some(Self {
            variable,
            element: element.to_owned(),
            entries,
            tail_start: end,
            head,
            tail: unit.get(end..)?,
        })
    }

    fn find(&self, name: &str) -> Option<&Entry<'a>> {
        self.entries.iter().find(|e| e.name == name)
    }

    fn is_sorted(&self) -> bool {
        let names: Vec<String> = self.entries.iter().map(|e| e.name.to_lowercase()).collect();
        names.len() > 1
            && (names.windows(2).all(|w| w[0] <= w[1]) || names.windows(2).all(|w| w[0] >= w[1]))
    }

    /// The text without what `added` holds at the `places`.
    fn without(&self, places: &[usize], added: &Added) -> String {
        let gone: HashSet<usize> = places
            .iter()
            .flat_map(|g| added.gaps[g].iter().map(|e| e.start))
            .collect();
        let entries = self.entries.iter().filter(|e| !gone.contains(&e.start));
        std::iter::once(self.head)
            .chain(entries.map(|e| e.text))
            .chain([self.tail])
            .collect()
    }
}

impl Entry<'_> {
    /// Reads `{Field: value, ...}`. `None` for an entry without field names, a
    /// field twice, a number, or a field named for a place.
    fn read_fields(&mut self, fields: Node, src: &str) -> Option<()> {
        let mut keys = HashSet::new();
        for field in code_children(fields) {
            let field = of_kind(field, "keyed_element")?;
            let mut pair = code_children(field);
            let key = only(pair.next()?)?;
            let value = only(pair.next()?)?;
            let key = src.get(key.byte_range())?;
            let lower = key.to_lowercase();
            if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || PLACE_FIELDS.iter().any(|p| lower.contains(p))
                || !keys.insert(key)
            {
                return None;
            }
            if key == "Name" {
                if !matches!(
                    value.kind(),
                    "interpreted_string_literal" | "raw_string_literal"
                ) {
                    return None;
                }
                let text = src.get(value.byte_range())?;
                if text.contains('\\') {
                    return None;
                }
                self.name = text.get(1..text.len().checked_sub(1)?)?.to_owned();
            } else {
                self.read_value(key, value, src)?;
            }
        }
        Some(())
    }

    fn read_value(&mut self, path: &str, value: Node, src: &str) -> Option<()> {
        let mut nodes = vec![(path.to_owned(), value)];
        while let Some((path, node)) = nodes.pop() {
            let text = src.get(node.byte_range())?;
            match node.kind() {
                "int_literal" | "float_literal" | "imaginary_literal" | "rune_literal" | "iota" => {
                    return None
                }
                "identifier" if text == "iota" => return None,
                "true" => self.set.push(path),
                "interpreted_string_literal" | "raw_string_literal" => {
                    let text = text.get(1..text.len().checked_sub(1)?)?;
                    if !matches!(text, "" | "true" | "false") {
                        self.strings.push(text.to_lowercase());
                    }
                }
                "keyed_element" => {
                    let mut pair = code_children(node);
                    let key = pair.next()?;
                    let key = src.get(key.byte_range())?;
                    let lower = key.to_lowercase();
                    if PLACE_FIELDS.iter().any(|p| lower.contains(p)) {
                        return None;
                    }
                    nodes.push((format!("{path}.{key}"), pair.next()?));
                }
                _ => nodes.extend(code_children(node).map(|c| (path.clone(), c))),
            }
        }
        Some(())
    }
}

/// What a side adds, by the number of base entries before each place.
struct Added<'l, 'a> {
    gaps: HashMap<usize, Vec<&'l Entry<'a>>>,
    /// Places where the side also removed an entry right beside.
    replaced: HashSet<usize>,
}

impl<'l, 'a> Added<'l, 'a> {
    /// `None` if the side moved a base entry.
    fn read(side: &'l List<'a>, base: &HashMap<&str, usize>) -> Option<Self> {
        let mut added = Self {
            gaps: HashMap::new(),
            replaced: HashSet::new(),
        };
        let mut pending = Vec::new();
        // The number of base entries up to the last one seen.
        let mut seen = 0;
        for entry in &side.entries {
            match base.get(entry.name.as_str()) {
                Some(&i) => {
                    if i < seen {
                        return None;
                    }
                    added.place(i, seen, &mut pending);
                    seen = i + 1;
                }
                None => pending.push(entry),
            }
        }
        added.place(base.len(), seen, &mut pending);
        Some(added)
    }

    fn place(&mut self, next: usize, seen: usize, pending: &mut Vec<&'l Entry<'a>>) {
        if pending.is_empty() {
            return;
        }
        if next != seen {
            self.replaced.extend(seen..=next);
        }
        self.gaps.insert(next, std::mem::take(pending));
    }
}

/// Whether the two sides' new entries say nothing about each other.
fn additions_agree(base: &List, ours: &[&Entry], theirs: &[&Entry]) -> bool {
    let names: HashSet<String> = base
        .entries
        .iter()
        .chain(ours.iter().copied())
        .chain(theirs.iter().copied())
        .map(|e| e.name.to_lowercase())
        .collect();
    let ours_names: HashSet<String> = ours.iter().map(|e| e.name.to_lowercase()).collect();
    if theirs
        .iter()
        .any(|e| ours_names.contains(&e.name.to_lowercase()))
    {
        return false;
    }
    let ours_strings: HashSet<&String> = ours.iter().flat_map(|e| &e.strings).collect();
    let ours_set: HashSet<&String> = ours.iter().flat_map(|e| &e.set).collect();
    let names_another = ours
        .iter()
        .chain(theirs)
        .any(|e| e.strings.iter().any(|s| names.contains(s)));
    let shares = theirs
        .iter()
        .any(|e| e.strings.iter().any(|s| ours_strings.contains(s)));
    let single = theirs.iter().flat_map(|e| &e.set).any(|path| {
        ours_set.contains(path) && base.entries.iter().filter(|e| e.set.contains(path)).count() < 2
    });
    let timed = ours.iter().chain(theirs).any(|e| {
        e.text
            .lines()
            .filter_map(|l| l.split_once("//").or_else(|| l.split_once("/*")))
            .any(|(_, comment)| has_word(comment, &TIME_WORDS))
    });
    !(names_another || shares || single || timed)
}

/// Whether the whole file leaves the place of the list's entries free: it
/// doesn't declare their type, uses the list nowhere, and no comment of it
/// speaks of order.
fn file_allows(file: &str, list: &List) -> bool {
    let Ok(parsed) = parse_with_tree(Language::Go, file) else {
        return false;
    };
    let root = parsed.tree.root_node();
    if root.has_error() {
        return false;
    }
    let mut uses = 0;
    let mut nodes = vec![(root, false)];
    while let Some((node, in_list)) = nodes.pop() {
        let Some(text) = file.get(node.byte_range()) else {
            return false;
        };
        match node.kind() {
            "identifier" if text == list.variable => uses += 1,
            "type_spec" | "type_alias" => {
                let name = node.child_by_field_name("name");
                if name.and_then(|n| file.get(n.byte_range())) == Some(list.element.as_str()) {
                    return false;
                }
            }
            "comment" if speaks_of_order(text) || !in_list && has_word(text, &TIME_WORDS) => {
                return false;
            }
            _ => {}
        }
        let in_list = in_list || node.kind() == "literal_value";
        let mut cursor = node.walk();
        nodes.extend(node.children(&mut cursor).map(|c| (c, in_list)));
    }
    uses == 1
        && [list.head, list.tail]
            .iter()
            .all(|t| !has_word(t, &TIME_WORDS))
}

fn speaks_of_order(comment: &str) -> bool {
    let lower = comment.to_lowercase().replace("in order to", "to");
    has_word(&lower, ORDER_WORDS)
        || [
            "at the end",
            "at the start",
            "at the beginning",
            "one by one",
        ]
        .iter()
        .any(|p| lower.contains(p))
}

fn has_word(text: &str, words: &[&str]) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| words.iter().any(|x| w.eq_ignore_ascii_case(x)))
}

fn has_comment(lead: &str) -> bool {
    !lead.trim().is_empty()
}

fn is_blank_or_comment(rest: &str) -> bool {
    let rest = rest.trim();
    rest.is_empty() || rest.starts_with("//")
}

/// The children of `node` that aren't comments.
fn code_children(node: Node) -> impl Iterator<Item = Node> {
    named_children(node)
        .into_iter()
        .filter(|n| n.kind() != "comment")
}

/// The one child of `node` that isn't a comment.
fn only(node: Node) -> Option<Node> {
    let mut children = code_children(node);
    children.next().filter(|_| children.next().is_none())
}

fn of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    (node.kind() == kind).then_some(node)
}
