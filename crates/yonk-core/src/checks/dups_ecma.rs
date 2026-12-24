//! A TypeScript enum member, a `let`, `const` or `class` of one block, or a
//! key of one object literal, that the merged file has twice while base and
//! both sides have it once at most: each side added it, or moved it, on
//! different lines. The texts merge clean and the result doesn't compile, or
//! doesn't load (beads yonk-wxhgh and yonk-z9wn5.21).
//!
//! Only the merged text says where the duplicate is; blocks, enums and
//! literals are never matched between versions. A name that base or a side
//! already repeats anywhere in the file is left alone.
//!
//! Plain JavaScript accepts a repeated key and keeps the last value, so there
//! a repeat of equal values loses nothing and is not reported. A getter with
//! its setter is no repeat. Computed and escaped keys, `__proto__` and keys
//! inside `{...spread}` don't count.
//!
//! The merge driver counts a clash in a top-level literal by itself, so when
//! it runs this check on git's result those literals are left to it (see
//! [`merge_counts`]). Every other caller gets them reported here.
//!
//! Not reported: a clash with something that may itself repeat (`var`, a
//! function, a parameter), and top-level definitions, which
//! [`super::duplicate_definitions`] compares.

use super::{
    enum_member_name, node_field, plain_string, strip_dup_suffix, uses_ts, walk, FileAnalysis,
    Finding, FindingKind, BASE, MERGED, OURS, THEIRS,
};
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use tree_sitter::{Node, Tree};

/// What is repeated. A local `z` and a key `z` have nothing to do with each
/// other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    /// An enum's name and its member's.
    Member(&'a str, &'a str),
    /// A name declared in a block.
    Local(&'a str),
    /// A key of an object literal.
    Property(&'a str),
}

/// How a [`Key`] is repeated in one container.
struct Repeat {
    count: usize,
    /// Whether a value is lost; always true but for a [`Key::Property`].
    values_differ: bool,
}

/// What an entry of an object literal defines for its key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Getter,
    Setter,
    Value,
}

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    let earlier = out.len();
    for f in files.iter().filter(|f| uses_ts(f.lang)) {
        // The merge took one side whole: it added nothing of its own.
        if f.src[MERGED] == f.src[OURS] || f.src[MERGED] == f.src[THEIRS] {
            continue;
        }
        let repeats = |v: usize| f.tree(v).map(|t| repeated(&t, f.src[v], |_| false));
        let merged = f.tree(MERGED);
        let Some(mut found) = merged.map(|t| repeated(&t, f.src[MERGED], |n| merge_counts(f, n)))
        else {
            continue;
        };
        // Only here: a side's harmless repeat still silences the name.
        found.retain(|k, r| loses(f.lang, k, r));
        for v in [BASE, OURS, THEIRS] {
            if found.is_empty() {
                break;
            }
            match repeats(v) {
                Some(before) => found.retain(|k, _| !before.contains_key(k)),
                None => found.clear(),
            }
        }
        for (key, Repeat { count: n, .. }) in found {
            // `duplicate_definitions` runs first and sees some of these.
            if out.iter().take(earlier).any(|o| {
                o.kind == FindingKind::DuplicateDefinition
                    && o.path.as_deref() == f.path
                    && names(&o.symbol, key)
            }) {
                continue;
            }
            let (symbol, message) = match key {
                Key::Member(owner, name) => (
                    format!("{owner}.{name}"),
                    format!(
                        "the merged file has the member `{name}` {n} times in enum `{owner}`, which doesn't compile"
                    ),
                ),
                Key::Property(name) => {
                    out.push(key_finding(f.lang, f.path, name, n));
                    continue;
                }
                Key::Local(name) => (
                    name.to_string(),
                    format!(
                        "the merged file declares `{name}` {n} times in one block, which is a syntax error"
                    ),
                ),
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol,
                side: None,
                message,
            });
        }
    }
}

/// Whether repeating `key` breaks something: JavaScript accepts a key with
/// equal values.
fn loses(lang: Language, key: &Key, repeat: &Repeat) -> bool {
    repeat.values_differ || lang != Language::JavaScript || !matches!(key, Key::Property(_))
}

/// The finding for a key one object literal has `n` times.
fn key_finding(lang: Language, path: Option<&str>, name: &str, n: usize) -> Finding {
    let effect = if lang == Language::JavaScript {
        "only the last value is used"
    } else {
        "which doesn't compile"
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::DuplicateDefinition,
        symbol: name.to_string(),
        side: None,
        message: format!(
            "the merged file has the key `{name}` {n} times in one object literal, {effect}"
        ),
    }
}

/// Whether the merge itself counts a key repeated in the literal `object` of
/// the merged file (`literal_clashes` in `merge.rs`), so that reporting it
/// here would count one break twice. True only for a plain literal of a
/// top-level `const x = {...}`, or one nested in it by plain `key: {...}`
/// pairs, that every version has. When unsure this is false: a break counted
/// twice is a wrong statistic, one counted by nobody a false clean merge.
fn merge_counts(f: &FileAnalysis, object: Node) -> bool {
    // Only the merge has the inputs parsed already. Other callers without a
    // path (`check`, git's line fallback) count no literals of their own.
    let parsed = |v: usize| matches!(f.entities[v], Cow::Borrowed(_));
    if ![BASE, OURS, THEIRS].into_iter().all(parsed) {
        return false;
    }
    // The merge tells a getter from a value of the same name, and one quoted
    // key from another by its text if it holds a quote or `${`.
    let mut c = object.walk();
    let plain = object.named_children(&mut c).all(|entry| {
        role(entry) == Role::Value
            && object_key(entry, f.src[MERGED])
                .map_or(true, |k| !k.contains(['\'', '"']) && !k.contains("${"))
    });
    if !plain {
        return false;
    }
    let Some(name) = top_level_name(object, f.src[MERGED]) else {
        return false;
    };
    [BASE, OURS, THEIRS].into_iter().all(|v| {
        f.entities[v]
            .iter()
            .any(|e| e.kind == EntityKind::Constant && e.name == name)
    })
}

/// The `x` of the top-level `const x = {...}` whose literal is `object` or
/// holds it by `key: {...}` pairs alone.
fn top_level_name<'a>(object: Node, src: &'a str) -> Option<&'a str> {
    let is_value = |parent: Node, n: Node| parent.child_by_field_name("value") == Some(n);
    let mut node = object;
    let mut parent = node.parent()?;
    while parent.kind() == "pair" && is_value(parent, node) {
        node = parent.parent().filter(|o| o.kind() == "object")?;
        parent = node.parent()?;
    }
    while matches!(parent.kind(), "as_expression" | "satisfies_expression")
        && parent.named_child(0) == Some(node)
    {
        node = parent;
        parent = node.parent()?;
    }
    if parent.kind() != "variable_declarator" || !is_value(parent, node) {
        return None;
    }
    let name = parent
        .child_by_field_name("name")
        .filter(|n| n.kind() == "identifier")?;
    let declaration = parent.parent().filter(|d| {
        matches!(d.kind(), "lexical_declaration" | "variable_declaration")
            && d.named_child_count() == 1
    })?;
    let mut above = declaration.parent()?;
    if above.kind() == "export_statement" {
        above = above.parent()?;
    }
    (above.kind() == "program").then(|| src.get(name.byte_range()))?
}

/// Whether the entity name `symbol` (`if (X)/Z`, `K.Z`, `K.'Z'`) is `key`.
/// Never for an object's key: those are no entities.
fn names(symbol: &str, key: Key) -> bool {
    let (owner, name) = match key {
        Key::Member(owner, name) => (owner, name),
        Key::Local(name) => return symbol.rsplit('/').next() == Some(name),
        Key::Property(_) => return false,
    };
    symbol
        .trim_end_matches(['\'', '"', ']'])
        .strip_suffix(name)
        .and_then(|s| s.trim_end_matches(['\'', '"', '[']).strip_suffix('.'))
        .and_then(|s| s.rsplit('/').next())
        .is_some_and(|s| strip_dup_suffix(s) == owner)
}

/// The names `tree` has more than once in one container (an enum body, a
/// block, the cases of a `switch`, an object literal), with their highest
/// count. Object literals that `skip` holds for are left out.
fn repeated<'a>(
    tree: &Tree,
    src: &'a str,
    skip: impl Fn(Node) -> bool,
) -> BTreeMap<Key<'a>, Repeat> {
    let mut out = BTreeMap::new();
    walk(tree, |node| {
        let mut owner = None;
        let mut found = Vec::new();
        match node.kind() {
            "enum_declaration" => {
                owner = node_field(node, "name", src);
                let Some(body) = node.child_by_field_name("body").filter(|_| owner.is_some())
                else {
                    return;
                };
                let mut c = body.walk();
                found.extend(body.named_children(&mut c).filter_map(|m| {
                    let name = match m.kind() {
                        "enum_assignment" => m.child_by_field_name("name")?,
                        _ => m,
                    };
                    enum_member_name(name, src)
                }));
            }
            "statement_block" => {
                let mut c = node.walk();
                for statement in node.named_children(&mut c) {
                    declared(statement, src, &mut found);
                }
            }
            // The cases share one scope; one with its own `{}` is a block.
            "switch_body" => {
                let mut c = node.walk();
                for case in node.named_children(&mut c) {
                    // The label (`case Z:`) declares nothing.
                    let label = case.child_by_field_name("value");
                    let mut c = case.walk();
                    for statement in case.named_children(&mut c).filter(|&s| Some(s) != label) {
                        declared(statement, src, &mut found);
                    }
                }
            }
            // Not `object_pattern`, which binds and may read a key twice.
            "object" => return object_repeats(node, src, &skip, &mut out),
            _ => return,
        }
        if found.len() < 2 {
            return;
        }
        let mut counts = HashMap::new();
        for name in found {
            *counts.entry(name).or_insert(0) += 1;
        }
        for (name, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
            let key = owner.map_or(Key::Local(name), |o| Key::Member(o, name));
            add(&mut out, key, n, true);
        }
    });
    out
}

/// Record that one container has `key` `count` times.
fn add<'a>(out: &mut BTreeMap<Key<'a>, Repeat>, key: Key<'a>, count: usize, values_differ: bool) {
    let repeat = out.entry(key).or_insert(Repeat {
        count,
        values_differ,
    });
    repeat.count = repeat.count.max(count);
    repeat.values_differ |= values_differ;
}

/// Add the keys the object literal `object` itself has more than once, not
/// those of literals inside it.
fn object_repeats<'a>(
    object: Node,
    src: &'a str,
    skip: impl Fn(Node) -> bool,
    out: &mut BTreeMap<Key<'a>, Repeat>,
) {
    if object.named_child_count() < 2 {
        return;
    }
    let mut by_key: HashMap<&str, Vec<Node>> = HashMap::new();
    let mut c = object.walk();
    for entry in object.named_children(&mut c) {
        if let Some(key) = object_key(entry, src) {
            by_key.entry(key).or_default().push(entry);
        }
    }
    by_key.retain(|_, entries| entries.len() > 1);
    if by_key.is_empty() || skip(object) {
        return;
    }
    for (key, entries) in by_key {
        // A getter with its setter is one property.
        let accessors = |a: Role, b: Role| {
            matches!(
                (a, b),
                (Role::Getter, Role::Setter) | (Role::Setter, Role::Getter)
            )
        };
        if let [a, b] = entries.as_slice() {
            if accessors(role(*a), role(*b)) {
                continue;
            }
        }
        let mut values: Vec<(Role, Option<String>)> = Vec::new();
        for entry in &entries {
            let value = (role(*entry), entry_value(*entry, src));
            if !values.contains(&value) {
                values.push(value);
            }
            // Three different ones decide it.
            if values.len() > 2 {
                break;
            }
        }
        let differ = match values.as_slice() {
            [_] => false,
            [a, b] => !accessors(a.0, b.0),
            _ => true,
        };
        add(out, Key::Property(key), entries.len(), differ);
    }
}

/// The key of an object literal's entry. `None` unless it is certain which
/// property it sets: a spread, a computed or escaped key, a number that isn't
/// written the way JavaScript prints it, and `__proto__`, which may set the
/// prototype instead.
fn object_key<'a>(entry: Node, src: &'a str) -> Option<&'a str> {
    let key = match entry.kind() {
        "pair" => entry.child_by_field_name("key")?,
        "method_definition" => entry.child_by_field_name("name")?,
        "shorthand_property_identifier" => entry,
        _ => return None,
    };
    let name = match key.kind() {
        "property_identifier" | "shorthand_property_identifier" => src
            .get(key.byte_range())
            .filter(|n| !n.is_empty() && !n.contains('\\'))?,
        "string" => plain_string(key, src)?,
        "number" => src.get(key.byte_range()).filter(|n| {
            n.len() <= 15
                && n.bytes().all(|b| b.is_ascii_digit())
                && (*n == "0" || !n.starts_with('0'))
        })?,
        _ => return None,
    };
    (name != "__proto__").then_some(name)
}

/// Whether an object literal's entry is a getter, a setter or neither. In a
/// method called `get` that word is the name, not a keyword.
fn role(entry: Node) -> Role {
    if entry.kind() != "method_definition" {
        return Role::Value;
    }
    let name = entry.child_by_field_name("name");
    let mut c = entry.walk();
    let found = entry
        .children(&mut c)
        .take_while(|&n| Some(n) != name)
        .find_map(|n| match n.kind() {
            "get" => Some(Role::Getter),
            "set" => Some(Role::Setter),
            _ => None,
        });
    found.unwrap_or(Role::Value)
}

/// What an object literal's entry sets its key to, to compare with another:
/// without whitespace and quote style. Loose on purpose: values that look
/// equal only suppress a finding.
fn entry_value(entry: Node, src: &str) -> Option<String> {
    let whole = entry.byte_range();
    let (before, after) = match entry.kind() {
        "pair" => ("", entry.child_by_field_name("value")?.byte_range()),
        "method_definition" => {
            let name = entry.child_by_field_name("name")?.byte_range();
            (src.get(whole.start..name.start)?, name.end..whole.end)
        }
        _ => ("", whole),
    };
    Some(
        before
            .chars()
            .chain(src.get(after)?.chars())
            .filter(|c| !c.is_whitespace())
            .map(|c| if c == '\'' { '"' } else { c })
            .collect(),
    )
}

/// Add the names `statement` itself binds in its block with `let`, `const`
/// or `class`, not those of blocks inside it.
fn declared<'a>(statement: Node, src: &'a str, out: &mut Vec<&'a str>) {
    let mut work = vec![statement];
    while let Some(node) = work.pop() {
        let mut c = node.walk();
        match node.kind() {
            // In a namespace.
            "export_statement" => work.extend(node.child_by_field_name("declaration")),
            // A `declare global` block, a child too, is not followed.
            "ambient_declaration" => work.extend(node.named_children(&mut c)),
            "lexical_declaration" => work.extend(
                node.named_children(&mut c)
                    .filter(|d| d.kind() == "variable_declarator")
                    .filter_map(|d| d.child_by_field_name("name")),
            ),
            "class_declaration" | "abstract_class_declaration" => {
                work.extend(node.child_by_field_name("name"));
            }
            // Destructuring: never a key or a default value.
            "object_pattern" | "array_pattern" | "rest_pattern" => {
                work.extend(node.named_children(&mut c));
            }
            "pair_pattern" => work.extend(node.child_by_field_name("value")),
            "assignment_pattern" | "object_assignment_pattern" => {
                work.extend(node.child_by_field_name("left"));
            }
            "identifier" | "type_identifier" | "shorthand_property_identifier_pattern" => {
                // An escape (`\u007a`) may spell another name.
                out.extend(src.get(node.byte_range()).filter(|n| !n.contains('\\')));
            }
            _ => {}
        }
    }
}
