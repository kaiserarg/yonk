//! A TypeScript enum member, a `let`, `const`, `class` or function of one
//! block, or a key of one object literal, that the merged file has twice while
//! base and both sides have it once at most: each side added it, or moved it,
//! on different lines. The texts merge clean and the result doesn't compile,
//! or doesn't load (beads yonk-wxhgh, yonk-z9wn5.21 and yonk-1lp83.171).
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
//! A function counts only with a body: overload signatures and `declare`d
//! functions repeat by design. Beside a `let`, `const` or `class` of its name
//! it is an error in both languages. Two functions are one in TypeScript;
//! plain JavaScript keeps the last, so there they are reported only when they
//! differ in more than comments, layout and quotes.
//!
//! The merge driver counts a clash in a top-level literal by itself, so when
//! it runs this check on git's result, a key it is certain to have counted is
//! left to it (see [`merge_counts`]). Every other caller gets them reported here.
//!
//! Not reported: a clash with a `var` or a parameter; a function beside a
//! `declare`d name, which may merge with it; equal functions in JavaScript,
//! though an inner block of strict code rejects them; and top-level
//! definitions, which [`super::duplicate_definitions`] compares.
//!
//! # An import beside a declaration
//!
//! Also reported: a name that one side binds with a named import (`import
//! { run }`, `import { a as run }`) and the other side declares as a top-level
//! function, class, `const` or `let` (bead yonk-1lp83.371). The imported file
//! is not read, and TypeScript allows an imported type beside a value of its
//! name. So there the importing side must use the name as a value, and no
//! code of that side may bind it again in an inner scope.
//!
//! Still missed: default and namespace imports; a `var`, an `enum` and
//! `declare`d names; destructured names and second declarators (`const a = 1,
//! run = 2`); a TypeScript import its side never uses as a value, uses in a
//! place [`used_as_value`] doesn't know, or whose name that side also declares
//! in an inner scope; and a name base binds already.

use super::{
    enum_member_name, mentions, node_field, plain_string, simple_name, strip_dup_suffix, uses_ts,
    walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::{Node, Tree};

/// What is repeated. A local `z` and a key `z` have nothing to do with each
/// other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    /// An enum's name and its member's.
    Member(&'a str, &'a str),
    /// A name declared in a block.
    Local(&'a str),
    /// A name of a block that a function has, and another function or one
    /// `let`, `const` or `class`. Not a [`Key::Local`]: JavaScript may repeat
    /// a function, which must not silence a clash of two `const`.
    Function(&'a str),
    /// A key of an object literal.
    Property(&'a str),
}

/// How a [`Key`] is repeated in one container.
struct Repeat<'a> {
    count: usize,
    /// Whether a value is lost; always true but for a [`Key::Property`] and
    /// functions that repeat each other.
    values_differ: bool,
    /// The `let`, `const` or `class` a [`Key::Function`] clashes with.
    beside: Option<&'a str>,
}

/// How a statement declares a name in its block.
#[derive(Clone, Copy)]
enum Form<'t, 'a> {
    /// With this keyword: `let`, `const` or `class`.
    Lexical(&'a str),
    /// The same, but `declare`d.
    Ambient,
    /// As a function with a body.
    Function(Node<'t>),
}

/// The declarations of one name in one block.
#[derive(Default)]
struct Tally<'t, 'a> {
    /// All but the functions.
    lexical: usize,
    /// The keyword of the first that is not `declare`d.
    firm: Option<&'a str>,
    functions: Vec<Node<'t>>,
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
        import_clashes(f, out);
        let repeats = |v: usize| f.tree(v).map(|t| repeated(&t, f.src[v], |_, _| false));
        let merged = f.tree(MERGED);
        let Some(mut found) =
            merged.map(|t| repeated(&t, f.src[MERGED], |n, k| merge_counts(f, n, k)))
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
                Some(before) => found.retain(|k, _| !already(&before, k)),
                None => found.clear(),
            }
        }
        for (key, repeat) in found {
            let n = repeat.count;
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
                Key::Function(name) => (
                    name.to_string(),
                    function_message(f.lang, name, &repeat),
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
/// equal values, and equal functions.
fn loses(lang: Language, key: &Key, repeat: &Repeat) -> bool {
    repeat.values_differ
        || lang != Language::JavaScript
        || !matches!(key, Key::Property(_) | Key::Function(_))
}

/// Whether an input with the repeats `before` already has the one of `key`,
/// maybe with another mix of functions and other declarations.
fn already(before: &BTreeMap<Key, Repeat>, key: &Key) -> bool {
    before.contains_key(key)
        || match *key {
            Key::Function(name) => before.contains_key(&Key::Local(name)),
            // Functions alone may be legal there.
            Key::Local(name) => before
                .get(&Key::Function(name))
                .is_some_and(|r| r.beside.is_some()),
            _ => false,
        }
}

/// The message for a [`Key::Function`].
fn function_message(lang: Language, name: &str, repeat: &Repeat) -> String {
    if let Some(keyword) = repeat.beside {
        return format!(
            "the merged file declares `{name}` in one block both as `{keyword} {name}` and as `function {name}`, which is a syntax error"
        );
    }
    let effect = if lang == Language::JavaScript {
        "only the last one is used"
    } else {
        "which doesn't compile"
    };
    format!(
        "the merged file has `function {name}` {} times in one block, {effect}",
        repeat.count
    )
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

/// Whether the merge itself counts `key`, repeated in the literal `object` of
/// the merged file (`literal_clashes` in `merge.rs`), so that reporting it
/// here would count one break twice. True only when every version shows it:
/// the literal is that of a top-level `const x = {...}`, or nested in it by
/// plain `key: {...}` pairs, the merge can read it there ([`readable`]), and
/// both sides added the key after different keys of base. When unsure this is
/// false: a break counted twice is a wrong statistic, one counted by nobody a
/// false clean merge.
fn merge_counts(f: &FileAnalysis, object: Node, key: &str) -> bool {
    // Only the merge has the inputs parsed already. Other callers without a
    // path (`check`, git's line fallback) count no literals of their own.
    let parsed = |v: usize| matches!(f.entities[v], Cow::Borrowed(_));
    if ![BASE, OURS, THEIRS].into_iter().all(parsed) {
        return false;
    }
    let Some((name, path)) = literal_path(object, f.src[MERGED]) else {
        return false;
    };
    let trees = [BASE, OURS, THEIRS].map(|v| f.tree(v));
    let [Some(b), Some(o), Some(t)] = &trees else {
        return false;
    };
    let find = |v: usize, tree| {
        let statement = readable(&f.entities[v], tree, f.src[v], name)?;
        literal_at(statement, &path, f.src[v])
    };
    let (Some(b), Some(o), Some(t)) = (find(BASE, b), find(OURS, o), find(THEIRS, t)) else {
        return false;
    };
    let mut c = b.walk();
    let before: HashSet<&str> = b
        .named_children(&mut c)
        .filter_map(|e| plain_key(e, f.src[BASE]))
        .collect();
    if before.contains(key) {
        return false;
    }
    match (
        added_after(o, key, &before, f.src[OURS]),
        added_after(t, key, &before, f.src[THEIRS]),
    ) {
        (Some(o), Some(t)) => o != t,
        _ => false,
    }
}

/// The `x` of the top-level `const x = {...}` whose literal is `object` or
/// holds it by `key: {...}` pairs alone, and those keys, innermost first.
fn literal_path<'a>(object: Node, src: &'a str) -> Option<(&'a str, Vec<&'a str>)> {
    let is_value = |parent: Node, n: Node| parent.child_by_field_name("value") == Some(n);
    let mut path = Vec::new();
    let mut node = object;
    let mut parent = node.parent()?;
    while parent.kind() == "pair" && is_value(parent, node) {
        path.push(plain_key(parent, src)?);
        node = parent.parent().filter(|o| o.kind() == "object")?;
        parent = node.parent()?;
    }
    while parent.kind() != "program" {
        parent = parent.parent()?;
    }
    let mut c = parent.walk();
    let statement = parent
        .named_children(&mut c)
        .find(|s| s.end_byte() >= object.end_byte())?;
    let (name, literal) = assigned_literal(statement, src)?;
    (literal == node).then_some((name, path))
}

/// The name and the object literal of a statement `const x = {...}`, maybe
/// exported and with `as const` or `satisfies T` after it.
fn assigned_literal<'t, 'a>(statement: Node<'t>, src: &'a str) -> Option<(&'a str, Node<'t>)> {
    let declaration = match statement.kind() {
        "export_statement" => statement.child_by_field_name("declaration")?,
        _ => statement,
    };
    if !matches!(
        declaration.kind(),
        "lexical_declaration" | "variable_declaration"
    ) || declaration.named_child_count() != 1
    {
        return None;
    }
    let declarator = declaration
        .named_child(0)
        .filter(|d| d.kind() == "variable_declarator")?;
    let name = declarator
        .child_by_field_name("name")
        .filter(|n| n.kind() == "identifier")?;
    let mut value = declarator.child_by_field_name("value")?;
    while matches!(value.kind(), "as_expression" | "satisfies_expression") {
        value = value.named_child(0)?;
    }
    (value.kind() == "object").then_some((src.get(name.byte_range())?, value))
}

/// The top-level statement that declares the constant `name` in one input, if
/// the merge is certain to read it. The merge parses each definition with the
/// code around it that belongs to none, and counts nothing if that text is no
/// whole statement or starts with another one, as when the `}` of the class
/// or block above ends up in it (`units_with_ends` in `merge.rs`).
fn readable<'t>(entities: &[Entity], tree: &'t Tree, src: &str, name: &str) -> Option<Node<'t>> {
    let mut named = entities
        .iter()
        .filter(|e| e.kind != EntityKind::Interstitial);
    let mut same = entities
        .iter()
        .filter(|e| strip_dup_suffix(&e.name) == name);
    let constant = same.next().filter(|e| e.kind == EntityKind::Constant)?;
    if same.next().is_some() {
        return None;
    }
    let (start, end) = (constant.span.start, constant.span.end);
    // A line shared with other code is joined to it, but for a `// note`.
    let rest = src.get(end..)?.lines().next().unwrap_or_default().trim();
    let own_lines = (start == 0 || src.get(..start)?.ends_with('\n'))
        && (src.get(..end)?.ends_with('\n') || rest.is_empty() || rest.starts_with("//"));
    if !own_lines {
        return None;
    }
    let previous = named.by_ref().take_while(|e| e.span.start < start).last();
    // The merge splits the closer off a class without members.
    if previous.is_some_and(|p| p.kind == EntityKind::Class) {
        return None;
    }
    let from = previous.map_or(0, |p| p.span.end);
    // Closers go to the definition after them, other code to the one before.
    let above = src.get(from..start)?.trim();
    let closers = |c: char| c.is_whitespace() || "{}()[];,".contains(c);
    if above.contains('}') || (!above.is_empty() && above.chars().all(closers)) {
        return None;
    }
    let to = entities
        .iter()
        .find(|e| e.kind != EntityKind::Interstitial && e.span.start >= end)
        .map_or(src.len(), |e| e.span.start);
    let root = tree.root_node();
    let mut c = root.walk();
    let mut statement = None;
    for child in root.named_children(&mut c) {
        let at = child.byte_range();
        if at.end <= from || at.start >= to {
            continue;
        }
        // Part of it lies in another definition.
        if at.start < from || at.end > to {
            return None;
        }
        if statement.is_none() && at.start >= start && child.kind() != "comment" {
            statement = Some(child);
        }
    }
    statement.filter(|&s| assigned_literal(s, src).is_some_and(|(n, _)| n == name))
}

/// The literal `path` (innermost key first) leads to from the one `statement`
/// assigns. `None` if a key on the way is there twice or holds anything else.
fn literal_at<'t>(statement: Node<'t>, path: &[&str], src: &str) -> Option<Node<'t>> {
    let (_, mut object) = assigned_literal(statement, src)?;
    for key in path.iter().rev() {
        let mut c = object.walk();
        let mut entries = object
            .named_children(&mut c)
            .filter(|&e| plain_key(e, src) == Some(key));
        let entry = entries.next()?;
        if entries.next().is_some() {
            return None;
        }
        object = entry
            .child_by_field_name("value")
            .filter(|v| entry.kind() == "pair" && v.kind() == "object")?;
    }
    Some(object)
}

/// The key of base (`before`) that `key` follows in `object`, `Some(None)` if
/// it comes before all of them. `None` unless `object` has `key` once and
/// only plain entries lie between the two.
fn added_after<'a>(
    object: Node,
    key: &str,
    before: &HashSet<&str>,
    src: &'a str,
) -> Option<Option<&'a str>> {
    let mut anchor = Some(None);
    let mut found = None;
    let mut c = object.walk();
    for entry in object.named_children(&mut c) {
        if entry.kind() == "comment" {
            continue;
        }
        match plain_key(entry, src) {
            Some(k) if k == key => {
                if found.replace(anchor?).is_some() {
                    return None;
                }
            }
            Some(k) if before.contains(k) => anchor = Some(Some(k)),
            Some(_) => {}
            None => anchor = None,
        }
    }
    found
}

/// The [`object_key`] of an entry the merge reads the same way: no getter or
/// setter, and no quote or `${` in the key, which it compares as text.
fn plain_key<'a>(entry: Node, src: &'a str) -> Option<&'a str> {
    object_key(entry, src)
        .filter(|k| role(entry) == Role::Value && !k.contains(['\'', '"']) && !k.contains("${"))
}

/// Whether the entity name `symbol` (`if (X)/Z`, `K.Z`, `K.'Z'`) is `key`.
/// Never for an object's key: those are no entities.
fn names(symbol: &str, key: Key) -> bool {
    let (owner, name) = match key {
        Key::Member(owner, name) => (owner, name),
        Key::Local(name) | Key::Function(name) => return symbol.rsplit('/').next() == Some(name),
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
/// count. Keys of an object literal that `skip` holds for are left out.
fn repeated<'a>(
    tree: &Tree,
    src: &'a str,
    skip: impl Fn(Node, &str) -> bool,
) -> BTreeMap<Key<'a>, Repeat<'a>> {
    let mut out = BTreeMap::new();
    walk(tree, |node| {
        let mut found = Vec::new();
        match node.kind() {
            "enum_declaration" => return enum_repeats(node, src, &mut out),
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
        if found.len() > 1 {
            block_repeats(found, src, &mut out);
        }
    });
    out
}

/// Add the members the enum `node` has more than once.
fn enum_repeats<'a>(node: Node, src: &'a str, out: &mut BTreeMap<Key<'a>, Repeat<'a>>) {
    let Some(owner) = node_field(node, "name", src) else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let mut counts = HashMap::new();
    let mut c = body.walk();
    for name in body.named_children(&mut c).filter_map(|m| {
        let name = match m.kind() {
            "enum_assignment" => m.child_by_field_name("name")?,
            _ => m,
        };
        enum_member_name(name, src)
    }) {
        *counts.entry(name).or_insert(0) += 1;
    }
    for (name, n) in counts.into_iter().filter(|&(_, n)| n > 1) {
        add(out, Key::Member(owner, name), n, true, None);
    }
}

/// Add the names that clash among those `found` in one block.
fn block_repeats<'a>(
    found: Vec<(&'a str, Form<'_, 'a>)>,
    src: &str,
    out: &mut BTreeMap<Key<'a>, Repeat<'a>>,
) {
    let mut names: HashMap<&str, Tally> = HashMap::new();
    for (name, form) in found {
        let tally = names.entry(name).or_default();
        match form {
            Form::Lexical(keyword) => {
                tally.lexical += 1;
                tally.firm = tally.firm.or(Some(keyword));
            }
            Form::Ambient => tally.lexical += 1,
            Form::Function(node) => tally.functions.push(node),
        }
    }
    for (name, tally) in names {
        let functions = tally.functions.len();
        let count = tally.lexical + functions;
        if tally.lexical > 1 {
            add(out, Key::Local(name), count, true, None);
        } else if functions > 0 && tally.firm.is_some() {
            add(out, Key::Function(name), count, true, tally.firm);
        } else if let [first, rest @ ..] = tally.functions.as_slice() {
            if !rest.is_empty() {
                let tokens = function_tokens(*first, src);
                let differ = rest.iter().any(|&f| function_tokens(f, src) != tokens);
                add(out, Key::Function(name), functions, differ, None);
            }
        }
    }
}

/// The tokens of `function`, to compare with another: without comments,
/// layout and quote style. Text inside a string counts as it is written.
fn function_tokens<'a>(function: Node, src: &'a str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut work = vec![function];
    while let Some(node) = work.pop() {
        if matches!(node.kind(), "comment" | "html_comment") {
            continue;
        }
        if node.child_count() > 0 {
            let mut c = node.walk();
            let from = work.len();
            work.extend(node.children(&mut c));
            // The first child is next.
            if let Some(children) = work.get_mut(from..) {
                children.reverse();
            }
        } else if node.kind() == "'" {
            out.push("\"");
        } else {
            out.extend(src.get(node.byte_range()).filter(|t| !t.is_empty()));
        }
    }
    out
}

/// Record that one container has `key` `count` times.
fn add<'a>(
    out: &mut BTreeMap<Key<'a>, Repeat<'a>>,
    key: Key<'a>,
    count: usize,
    values_differ: bool,
    beside: Option<&'a str>,
) {
    let repeat = out.entry(key).or_insert(Repeat {
        count,
        values_differ,
        beside,
    });
    repeat.count = repeat.count.max(count);
    repeat.values_differ |= values_differ;
    repeat.beside = repeat.beside.or(beside);
}

/// Add the keys the object literal `object` itself has more than once, not
/// those of literals inside it.
fn object_repeats<'a>(
    object: Node,
    src: &'a str,
    skip: impl Fn(Node, &str) -> bool,
    out: &mut BTreeMap<Key<'a>, Repeat<'a>>,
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
    if by_key.is_empty() {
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
        if !skip(object, key) {
            add(out, Key::Property(key), entries.len(), differ, None);
        }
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

/// Add the names `statement` itself binds in its block with `let`, `const`,
/// `class` or as a function with a body, not those of blocks inside it.
fn declared<'t, 'a>(statement: Node<'t>, src: &'a str, out: &mut Vec<(&'a str, Form<'t, 'a>)>) {
    // How the names below are declared: a statement is one declaration.
    let mut form = Form::Ambient;
    let mut ambient = false;
    let mut work = vec![statement];
    while let Some(node) = work.pop() {
        let mut c = node.walk();
        match node.kind() {
            // In a namespace.
            "export_statement" => work.extend(node.child_by_field_name("declaration")),
            // A `declare global` block, a child too, is not followed.
            "ambient_declaration" => {
                ambient = true;
                work.extend(node.named_children(&mut c));
            }
            "lexical_declaration" => {
                if let Some(keyword) = node_field(node, "kind", src).filter(|_| !ambient) {
                    form = Form::Lexical(keyword);
                }
                work.extend(
                    node.named_children(&mut c)
                        .filter(|d| d.kind() == "variable_declarator")
                        .filter_map(|d| d.child_by_field_name("name")),
                );
            }
            // An overload is a `function_signature`.
            "function_declaration" | "generator_function_declaration" => {
                if !ambient && node.child_by_field_name("body").is_some() {
                    form = Form::Function(node);
                    work.extend(node.child_by_field_name("name"));
                }
            }
            "class_declaration" | "abstract_class_declaration" => {
                if !ambient {
                    form = Form::Lexical("class");
                }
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
                let name = src.get(node.byte_range()).filter(|n| !n.contains('\\'));
                out.extend(name.map(|n| (n, form)));
            }
            _ => {}
        }
    }
}

/// How the top level of one version binds one name.
#[derive(Default)]
struct Top<'a> {
    /// Per import of the name: whether it is a named one that is not
    /// type-only.
    imports: Vec<bool>,
    /// The keyword of each declaration, `None` if it is `declare`d.
    forms: Vec<Option<&'a str>>,
}

/// Report the names one side imports and the other side declares at the top
/// level. Reads no syntax tree unless a side added a definition whose name
/// the other side's changed imports mention.
fn import_clashes(f: &FileAnalysis, out: &mut Vec<Finding>) {
    if ![BASE, OURS, THEIRS, MERGED].iter().all(|&v| f.tree_ok(v)) {
        return;
    }
    let before = f.import_texts(BASE);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = (side.version(), side.other().version());
        let imports = f.import_texts(x);
        if imports == before {
            continue;
        }
        let mut names: Vec<&str> = f.defs[y]
            .keys()
            .map(String::as_str)
            .filter(|&n| {
                simple_name(n) == Some(n)
                    && !f.defs[BASE].contains_key(n)
                    && !f.defs[x].contains_key(n)
                    && f.defs[MERGED].contains_key(n)
                    && imports.iter().any(|text| mentions(text, n))
            })
            .collect();
        names.sort_unstable();
        for name in names {
            let Some(form) = import_clash(f, x, y, name) else {
                continue;
            };
            let effect = if f.lang == Language::JavaScript {
                "is a syntax error"
            } else {
                "doesn't compile"
            };
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::DuplicateDefinition,
                symbol: name.to_string(),
                side: None,
                message: format!(
                    "{} added an import of `{name}` and {} added `{form} {name}`; the merged file declares `{name}` twice, which {effect}",
                    side.name(),
                    side.other().name()
                ),
            });
        }
    }
}

/// The keyword with which version `y` declares `name`, if version `x` imports
/// it, the merged file has both and base has neither. `None` when in doubt.
fn import_clash<'a>(f: &FileAnalysis<'a>, x: usize, y: usize, name: &str) -> Option<&'a str> {
    // One tree at a time: each may have to be parsed again.
    let top = |v: usize| top_level(&*f.tree(v)?, f.src[v], name);
    {
        let tree = f.tree(x)?;
        let importing = top_level(&tree, f.src[x], name)?;
        if importing.imports != [true] || !importing.forms.is_empty() {
            return None;
        }
        if f.lang != Language::JavaScript && !used_as_value(&tree, f.src[x], name) {
            return None;
        }
    }
    let declaring = top(y)?;
    let [Some(form)] = declaring.forms[..] else {
        return None;
    };
    if !declaring.imports.is_empty() {
        return None;
    }
    let merged = top(MERGED)?;
    if merged.imports != [true] || merged.forms != [Some(form)] {
        return None;
    }
    let base = top(BASE)?;
    (base.imports.is_empty() && base.forms.is_empty()).then_some(form)
}

/// How the top-level statements of `tree` bind `name`. `None` when one can't
/// be read, or binds it in a way that is not compared: Flow's `import typeof`,
/// a `var` or an `enum`.
fn top_level<'a>(tree: &Tree, src: &'a str, name: &str) -> Option<Top<'a>> {
    let mut top = Top::default();
    let mut found = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for statement in root.named_children(&mut c) {
        if statement.kind() == "import_statement" {
            import_bindings(statement, src, name, &mut top.imports)?;
            continue;
        }
        found.clear();
        declared(statement, src, &mut found);
        for (_, form) in found.iter().filter(|(n, _)| *n == name) {
            top.forms.push(match form {
                Form::Lexical(keyword) => Some(*keyword),
                Form::Function(_) => Some("function"),
                Form::Ambient => None,
            });
        }
        let mut inner = Some(statement);
        while let Some(node) = inner {
            inner = match node.kind() {
                "export_statement" => node.child_by_field_name("declaration"),
                "ambient_declaration" => node.named_child(0),
                "enum_declaration" if node_field(node, "name", src) == Some(name) => return None,
                "variable_declaration" => {
                    let mut c = node.walk();
                    let binds = node
                        .named_children(&mut c)
                        .filter_map(|d| node_field(d, "name", src))
                        .any(|pattern| mentions(pattern, name));
                    if binds {
                        return None;
                    }
                    None
                }
                _ => None,
            };
        }
    }
    Some(top)
}

/// Add to `out` one entry per binding of `name` in the import `statement`:
/// true for a named import that is not type-only.
fn import_bindings(statement: Node, src: &str, name: &str, out: &mut Vec<bool>) -> Option<()> {
    if has_child(statement, "typeof") {
        return None;
    }
    // The keyword, not the text: `import type from` binds a value.
    let type_only = has_child(statement, "type");
    let is_name = |n: Node| src.get(n.byte_range()) == Some(name);
    let mut c = statement.walk();
    for clause in statement.named_children(&mut c) {
        // `import x = require("y")` or `import a, * as b, { c } from "y"`.
        if !matches!(clause.kind(), "import_require_clause" | "import_clause") {
            continue;
        }
        let mut c = clause.walk();
        for part in clause.named_children(&mut c) {
            let mut c = part.walk();
            match part.kind() {
                "identifier" if is_name(part) => out.push(false),
                "namespace_import" if part.named_children(&mut c).any(is_name) => out.push(false),
                "named_imports" => {
                    for spec in part.named_children(&mut c) {
                        if spec.kind() != "import_specifier" {
                            continue; // A comment.
                        }
                        if has_child(spec, "typeof") {
                            return None;
                        }
                        let local = spec
                            .child_by_field_name("alias")
                            .or_else(|| spec.child_by_field_name("name"))?;
                        if is_name(local) {
                            out.push(!type_only && !has_child(spec, "type"));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Some(())
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut c = node.walk();
    let found = node.children(&mut c).any(|n| n.kind() == kind);
    found
}

/// Whether `tree` uses the import `name` as a value, which an imported type
/// can't be. False as soon as one identifier of that name is in a place not
/// known here: it may declare the name in an inner scope, and then the uses
/// may not be the import's.
fn used_as_value(tree: &Tree, src: &str, name: &str) -> bool {
    let (mut used, mut unknown) = (false, false);
    walk(tree, |node| {
        let identifier = matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        );
        if unknown || !identifier || src.get(node.byte_range()) != Some(name) {
            return;
        }
        match value_use(node, name) {
            Some(value) => used |= value,
            None => unknown = true,
        }
    });
    used && !unknown
}

/// Whether the identifier `node` is a use of a value; `None` if it is in a
/// place not known here. The places are those of `classify` in
/// `type_only_ecma.rs`.
fn value_use(node: Node, name: &str) -> Option<bool> {
    let parent = node.parent()?;
    let is = |field: &str| parent.child_by_field_name(field) == Some(node);
    if node.kind() == "type_identifier" {
        let class = matches!(
            parent.kind(),
            "class" | "class_declaration" | "abstract_class_declaration"
        );
        return (!(class && is("name"))).then_some(false);
    }
    let value = match parent.kind() {
        "import_specifier"
        | "export_specifier"
        | "export_statement"
        | "nested_type_identifier"
        | "type_query"
        | "jsx_closing_element" => return Some(false),
        "new_expression" => is("constructor"),
        "call_expression" => is("function"),
        "member_expression" => is("object"),
        "subscript_expression" => is("object") || is("index"),
        "binary_expression" => is("left") || is("right"),
        "extends_clause"
        | "variable_declarator"
        | "public_field_definition"
        | "required_parameter"
        | "pair" => is("value"),
        "assignment_expression" => is("right"),
        "arrow_function" => is("body"),
        "ternary_expression"
        | "unary_expression"
        | "arguments"
        | "array"
        | "return_statement"
        | "spread_element"
        | "template_substitution"
        | "jsx_expression"
        | "parenthesized_expression"
        | "non_null_expression"
        | "as_expression"
        | "satisfies_expression"
        | "await_expression"
        | "decorator" => true,
        "object" => node.kind() == "shorthand_property_identifier",
        // A lowercase tag is an HTML element, not the import.
        "jsx_opening_element" | "jsx_self_closing_element" if is("name") => {
            return Some(name.starts_with(char::is_uppercase));
        }
        _ => false,
    };
    if !value {
        return None;
    }
    let mut above = Some(parent);
    while let Some(node) = above {
        if matches!(
            node.kind(),
            // A bare name in an enum may be a member of it, and `typeof K.x`
            // in a type has a `member_expression` in it.
            "enum_body" | "type_query" | "ambient_declaration" | "object_type" | "interface_body"
        ) {
            return Some(false);
        }
        above = node.parent();
    }
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    /// How many findings [`import_clashes`] has, and the most source bytes
    /// parsed again at once with every syntax tree dropped: 0 means it read no
    /// tree.
    fn clashes_dropped([base, ours, theirs, merged]: [&str; 4]) -> (usize, usize) {
        let versions = FileVersions {
            path: "b.ts",
            base,
            ours,
            theirs,
            merged,
        };
        let file = analyze_file(&versions, false).expect("parses");
        let mut out = Vec::new();
        let bytes = reparsed::peak_of(|| import_clashes(&file, &mut out));
        (out.len(), bytes)
    }

    #[test]
    fn reads_no_tree_unless_one_side_imports_what_the_other_declares() {
        let (old, new) = ("export const a = 1;\n", "export const a = 2;\n");
        let run = "import { run } from './a';\nrun();\n";
        let other = "import { other } from './a';\nother();\n";
        let function = "function run() {}\n";
        for (name, import, body, added, want) in [
            ("a clash", run, old, function, 1),
            ("body edits only", "", new, "run();\n", 0),
            ("no new declaration", run, old, "go();\n", 0),
            ("a declaration, no import", "", new, function, 0),
            ("an unrelated import", other, old, function, 0),
        ] {
            let ours = [import, body].concat();
            let theirs = [old, added].concat();
            let merged = [import, body, added].concat();
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let (found, bytes) = clashes_dropped([old, o, t, &merged]);
                assert_eq!(found, want, "{name}");
                assert_eq!(bytes > 0, want > 0, "{name}: {bytes} bytes");
            }
        }
    }
}
