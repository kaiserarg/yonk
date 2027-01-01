//! An item of a list, or a key of an object, that one side moved and the other
//! removed, or moved elsewhere.
//!
//! ```java
//! class A {
//!     static final String[] X = {
//!         "b",
//!         "c",
//!         "a", // ours moved it here from the top, theirs removed it
//!     };
//! }
//! ```
//!
//! With one item per line, git's line merge is clean and has the item back, or
//! twice. `list_append` refuses that for a plain top-level list of TypeScript
//! and Python; [`misplaced`] does so for every list that can be told from the
//! others, by the same rule (`list_append::wanted`). It can only refuse a clean
//! result, never make one. Such a list is
//!
//! - one with a name: the value of a variable, a constant, a field or an
//!   attribute (`self.x`), at the top level, in a type or in a function, the
//!   array of a Java annotation, the value of a key or of a named argument;
//! - what a function returns or a module exports by default;
//! - an argument, named after the call and the argument before it:
//!   `use("x", [...])`.
//!
//! What counts as a list is in [`items_of`]: also a set or a tuple, a list that
//! is all a call gets (`new Set([...])`), Java's `List.of(...)` and Rust's
//! `vec![...]`.
//!
//! An object of TypeScript, a dict of Python and a map or struct literal of Go
//! count as the list of their keys ([`entry_key`]), in all these places: a key
//! that one side removed must not come back, whatever its value is.
//! `object_keys` refuses that only in a constant of TypeScript or Python at the
//! top level.
//!
//! A list is found again in each version by its name and the types, functions
//! and keys around it, and by its name alone, as a side may rename a type. A
//! name that a version has twice is not judged: two returns of one function,
//! say.
//!
//! Not judged: a list or an object that is an item of another list, and an item
//! or a key that a version has twice.

use super::doubled_members_csharp::{self, in_any_branch};
use super::list_append::{differs, item_key, wanted, Counts};
use super::{
    doubled_bindings_ecma, local_cases_go, local_cases_java, local_cases_python, local_cases_rust,
};
use crate::parse::{known_name, named_children, parse_with_tree};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

/// A list that can be found again in another version.
struct List {
    /// Its name after those of the code around it, and alone.
    names: [String; 2],
    items: Counts,
}

/// Whether `merged`, a clean merge of `texts` (`[base, ours, theirs]`: one unit
/// or whole files), lost, revived or doubled an item of a list.
pub(super) fn misplaced(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    let Some(wraps) = wraps(lang) else {
        return false;
    };
    if adds_up(texts, merged) {
        return false;
    }
    if lang.name() == "csharp" {
        return in_any_branch(texts, merged, |texts, merged| {
            breaks(lang, wraps, texts, merged)
        });
    }
    breaks(lang, wraps, texts, merged)
}

type Wraps = &'static [(&'static str, &'static str)];

/// Code to put around a unit so that it parses, tried in order. `None` for a
/// language that is not checked.
fn wraps(lang: Language) -> Option<Wraps> {
    match lang {
        Language::TypeScript | Language::Tsx | Language::JavaScript => {
            Some(&doubled_bindings_ecma::WRAPS)
        }
        Language::Python => Some(local_cases_python::RULES.wraps),
        Language::Go => Some(local_cases_go::RULES.wraps),
        _ => match lang.name() {
            "rust" => Some(local_cases_rust::RULES.wraps),
            "java" => Some(local_cases_java::RULES.wraps),
            "csharp" => Some(doubled_members_csharp::WRAPS),
            _ => None,
        },
    }
}

/// Whether `merged` has every line as often as base, plus what each side added
/// and less what each removed: if so, it is not parsed. An item only goes wrong
/// when both sides made one change, which a merge takes once: both took the
/// item from its old place. Blank lines and closing brackets are no items.
fn adds_up([base, ours, theirs]: [&str; 3], merged: &str) -> bool {
    let mut left: HashMap<&str, isize> = HashMap::new();
    for (text, by) in [(base, 1), (merged, 1), (ours, -1), (theirs, -1)] {
        let is_code = |line: &&str| !line.trim_matches(closes).is_empty();
        for line in text.lines().filter(is_code) {
            *left.entry(line).or_default() += by;
        }
    }
    left.values().all(|&n| n == 0)
}

/// What can stand before the code of a unit, or after its last item.
fn closes(c: char) -> bool {
    c.is_whitespace() || "})];,".contains(c)
}

fn breaks(lang: Language, wraps: Wraps, texts: [&str; 3], merged: &str) -> bool {
    let mut inputs = Vec::with_capacity(3);
    for text in texts {
        match lists(lang, wraps, text) {
            Some(found) if !found.is_empty() => inputs.push(found),
            _ => return false,
        }
    }
    let [base, ours, theirs] = inputs.as_slice() else {
        return false;
    };
    let merged = lists(lang, wraps, merged);
    [0, 1].into_iter().any(|sort| {
        let [base, ours, theirs] = [base, ours, theirs].map(|v| by_name(v, sort));
        let merged = merged.as_ref().map(|m| by_name(m, sort));
        base.iter().any(|(name, b)| {
            let (Some(b), Some(Some(o)), Some(Some(t))) = (b, ours.get(name), theirs.get(name))
            else {
                return false;
            };
            match merged.as_ref().and_then(|m| m.get(name)) {
                Some(Some(got)) => differs(&wanted([b, o, t]), got),
                // The name is there twice: not for this check.
                Some(None) => false,
                // All three versions have the list, the merge doesn't.
                None => true,
            }
        })
    })
}

/// The items of each list by its name of one sort, `None` for a name that is
/// there twice.
fn by_name(lists: &[List], sort: usize) -> HashMap<&str, Option<&Counts>> {
    let mut out = HashMap::new();
    for list in lists {
        out.entry(list.names[sort].as_str())
            .and_modify(|items| *items = None)
            .or_insert(Some(&list.items));
    }
    out
}

/// The lists of `text`, or `None` if it parses in none of the wraps.
fn lists(lang: Language, wraps: Wraps, text: &str) -> Option<Vec<List>> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(closes);
    wraps.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        Some(lists_in(parsed.tree.root_node(), &wrapped, before.len()))
    })
}

/// The lists below `root`. What starts before `from` is a wrap.
fn lists_in(root: Node, src: &str, from: usize) -> Vec<List> {
    let mut out = Vec::new();
    // The names around a node, by index.
    let mut scopes = vec![String::new()];
    let mut work = vec![(root, 0)];
    while let Some((node, scope)) = work.pop() {
        let named = named_values(node, src).into_iter();
        let named = named.map(|(name, value)| ([name.clone(), name], value));
        for ([name, alone], value) in named.chain(nameless_values(node, src)) {
            if let Some(items) = items_of(value, src) {
                out.push(List {
                    names: [format!("{}{name}", scopes[scope]), alone],
                    items,
                });
            }
        }
        let mut inner = scope;
        if node.start_byte() >= from && scopes[scope].len() < MAX_SCOPE {
            if let Some(name) = scope_name(node, src) {
                inner = scopes.len();
                scopes.push(format!("{}{name}.", scopes[scope]));
            }
        }
        work.extend(named_children(node).into_iter().map(|n| (n, inner)));
    }
    out
}

/// The length in bytes from which a scope gets no more names: code nested very
/// deep would take memory by the square of its depth.
const MAX_SCOPE: usize = 1000;

/// The longest code, in bytes, that an argument's name takes from its call.
const MAX_PART: usize = 80;

/// The source of `node`.
fn text<'s>(node: Node, src: &'s str) -> &'s str {
    src.get(node.byte_range()).unwrap_or_default()
}

/// What `node` adds to the names of the lists in it: the name of a type, a
/// function, a variable or a key, or the title of a test (`it("...", () =>
/// ...)`).
fn scope_name(node: Node, src: &str) -> Option<String> {
    let field = |name| node.child_by_field_name(name).map(|n| text(n, src));
    match node.kind() {
        // Go: methods of two types may share a name.
        "method_declaration" => {
            let name = field("name")?;
            Some(match field("receiver") {
                Some(receiver) => format!("{receiver}{name}"),
                None => name.to_owned(),
            })
        }
        "impl_item" => Some(match field("trait") {
            Some(of) => format!("{of} for {}", field("type")?),
            None => field("type")?.to_owned(),
        }),
        "call_expression" => {
            let title = *named_children(node.child_by_field_name("arguments")?).first()?;
            let is_title = title.kind().contains("string");
            is_title.then(|| text(title, src).to_owned())
        }
        // The arguments of a decorator belong to what it decorates.
        "decorated_definition" => {
            let of = node.child_by_field_name("definition")?;
            of.child_by_field_name("name")
                .map(|n| text(n, src).to_owned())
        }
        "pair" | "keyed_element" => key_value(node).map(|(key, _)| item_key(text(key, src))),
        "assignment" | "assignment_expression" | "short_var_declaration" => {
            field("left").map(str::to_owned)
        }
        "let_declaration" => field("pattern").map(str::to_owned),
        "field_initializer" => field("field").map(str::to_owned),
        "const_item"
        | "static_item"
        | "var_spec"
        | "keyword_argument"
        | "function_item"
        | "mod_item"
        | "trait_item"
        | "function_definition"
        | "class_definition"
        | "method_definition"
        | "variable_declarator" => field("name").map(str::to_owned),
        kind if kind.ends_with("_declaration") => field("name").map(str::to_owned),
        _ => None,
    }
}

/// The key and the value of an entry of an object, a dict or a Go literal.
fn key_value(entry: Node) -> Option<(Node, Node)> {
    let field = |name| entry.child_by_field_name(name);
    if let (Some(key), Some(value)) = (field("key"), field("value")) {
        return Some((key, value));
    }
    match named_children(entry)[..] {
        [key, value] => Some((key, value)),
        _ => None,
    }
}

/// The values in `node` that have no name, each with two made up for it: one
/// that says most about its place, and one that is still there after an edit
/// beside it.
fn nameless_values<'t>(node: Node<'t>, src: &str) -> Vec<([String; 2], Node<'t>)> {
    let field = |name| node.child_by_field_name(name);
    let code = |node| {
        let mut nodes = named_children(node);
        nodes.retain(|n| !n.kind().ends_with("comment"));
        nodes
    };
    let same = |name: String, value| ([name.clone(), name], value);
    let one = |name: &str, value: Option<Node<'t>>| {
        let value = value.map(|v| same(name.to_owned(), v));
        value.into_iter().collect()
    };
    match node.kind() {
        "return_statement" | "return_expression" => {
            let mut values = code(node);
            // Go and Python: `return a, b`
            if let [list] = values[..] {
                if list.kind() == "expression_list" {
                    values = code(list);
                }
            }
            let values = values.into_iter().enumerate();
            values
                .map(|(i, v)| same(format!("return {i}"), v))
                .collect()
        }
        // Rust: the last expression of a function.
        "function_item" => one("return 0", field("body").and_then(|body| code(body).pop())),
        // C#: `string[] F() => [...]`
        "method_declaration" | "local_function_statement" => one("return 0", field("body")),
        "arrow_function" | "lambda_expression" | "lambda" | "closure_expression" => {
            one("=>", field("body"))
        }
        "export_statement" => one("export default", field("value")),
        "call"
        | "call_expression"
        | "new_expression"
        | "method_invocation"
        | "invocation_expression"
        | "object_creation_expression" => {
            let arguments =
                field("arguments").filter(|a| matches!(a.kind(), "arguments" | "argument_list"));
            let Some(arguments) = arguments else {
                return Vec::new();
            };
            // The end of the code before the arguments: `.use` of a long chain.
            let callee = src.get(node.start_byte()..arguments.start_byte());
            let callee = callee.unwrap_or_default();
            let mut from = callee.len().saturating_sub(MAX_PART);
            while !callee.is_char_boundary(from) {
                from += 1;
            }
            let callee = item_key(&callee[from..]);
            let mut before = None;
            let mut out = Vec::new();
            for (i, argument) in code(arguments).into_iter().enumerate() {
                let alone = format!("{callee}({i}");
                let name = match before.replace(argument).map(|b| text(b, src)) {
                    Some(b) if b.len() <= MAX_PART => format!("{callee}({},", item_key(b)),
                    _ => alone.clone(),
                };
                if argument.kind() != "keyword_argument" {
                    out.push(([name, alone], argument));
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// The names that `node` itself gives to values, each with its value.
fn named_values<'t>(node: Node<'t>, src: &str) -> Vec<(String, Node<'t>)> {
    let field = |name| node.child_by_field_name(name);
    let (name, value) = match node.kind() {
        // Rust
        "const_item" | "static_item" => (field("name"), field("value")),
        "let_declaration" => (field("pattern"), field("value")),
        // Python, and TypeScript's `this.x = [...]`
        "assignment" | "assignment_expression" => (field("left"), field("right")),
        // Python: `f(x=[...])`
        "keyword_argument" => (field("name"), field("value")),
        // Rust: `S { x: vec![...] }`
        "field_initializer" => (field("field"), field("value")),
        // The entry of an object, a dict or a Go literal.
        "pair" | "keyed_element" => key_value(node).unzip(),
        // C#
        "property_declaration" => (field("name"), field("value")),
        // TypeScript and JavaScript
        "public_field_definition" => (field("name"), field("value")),
        "field_definition" => (field("property"), field("value")),
        // C# gives the value no field name.
        "variable_declarator" => {
            let name = field("name");
            let value = field("value").or_else(|| named_children(node).pop());
            (name, value.filter(|&v| Some(v) != name))
        }
        // Go gives several names their values in one go.
        "var_spec" | "short_var_declaration" => {
            let names = match field("left") {
                Some(left) => named_children(left),
                None => node
                    .children_by_field_name("name", &mut node.walk())
                    .filter(|n| n.is_named())
                    .collect(),
            };
            let values = field("value").or_else(|| field("right"));
            let values = values.map(named_children).unwrap_or_default();
            if names.len() != values.len() {
                return Vec::new();
            }
            let names = names.into_iter().map(|n| text(n, src).to_owned());
            return names.zip(values).collect();
        }
        // Java: `@Name({ ... })` and `@Name(key = { ... })`
        "annotation" => {
            let (Some(name), Some(arguments)) = (field("name"), field("arguments")) else {
                return Vec::new();
            };
            let name = text(name, src);
            return named_children(arguments)
                .into_iter()
                .filter_map(|n| match n.kind() {
                    "element_value_pair" => {
                        let key = text(n.child_by_field_name("key")?, src);
                        Some((format!("@{name}.{key}"), n.child_by_field_name("value")?))
                    }
                    _ => Some((format!("@{name}.value"), n)),
                })
                .collect();
        }
        _ => return Vec::new(),
    };
    name.zip(value)
        .map(|(name, value)| (text(name, src).to_owned(), value))
        .into_iter()
        .collect()
}

/// How often the list `value` holds each item, or an object each key.
/// `None` if it is neither.
fn items_of(value: Node, src: &str) -> Option<Counts> {
    let is_item = |n: &Node| !n.kind().ends_with("comment") && !n.kind().starts_with("preproc");
    let only = |mut nodes: Vec<Node>| {
        nodes.retain(is_item);
        let one = nodes.pop().filter(|_| nodes.is_empty())?;
        items_of(one, src)
    };
    let mut keyed = matches!(value.kind(), "object" | "dictionary");
    let list = match value.kind() {
        // TypeScript, Python, Rust, Java and C#
        "array"
        | "list"
        | "set"
        | "tuple"
        | "array_expression"
        | "array_initializer"
        | "element_value_array_initializer"
        | "initializer_expression"
        | "collection_expression"
        // With keys: TypeScript, and Python
        | "object"
        | "dictionary" => value,
        // Go
        "composite_literal" => {
            keyed = !matches!(
                value.child_by_field_name("type")?.kind(),
                "slice_type" | "array_type" | "implicit_length_array_type"
            );
            value.child_by_field_name("body")?
        }
        "macro_invocation" => {
            let name = text(value.child_by_field_name("macro")?, src);
            let tokens = named_children(value).pop()?;
            return (name == "vec" && tokens.kind() == "token_tree")
                .then(|| token_items(tokens, src));
        }
        // `&[...]`, `[...] as const`, `(...)`
        "reference_expression" => return items_of(value.child_by_field_name("value")?, src),
        // Go's `&T{...}`
        "unary_expression" => return items_of(value.child_by_field_name("operand")?, src),
        "as_expression" | "satisfies_expression" | "parenthesized_expression" => {
            return items_of(*named_children(value).first()?, src)
        }
        "method_invocation" if lists_arguments(value, src) => {
            value.child_by_field_name("arguments")?
        }
        // `f([...])`: a list that is all the call gets.
        "call"
        | "call_expression"
        | "new_expression"
        | "method_invocation"
        | "invocation_expression" => {
            let arguments = value.child_by_field_name("arguments")?;
            // Not a template string or a generator.
            return matches!(arguments.kind(), "arguments" | "argument_list")
                .then(|| only(named_children(arguments)))?;
        }
        "argument_list" | "argument" => return only(named_children(value)),
        // Go: the value of a key. `{...}` has the type that its map gives it.
        "literal_element" => return only(named_children(value)),
        "literal_value" => {
            let mut items = named_children(value);
            items.retain(is_item);
            let with_key = items.iter().filter(|n| n.kind() == "keyed_element");
            let with_key = with_key.count();
            keyed = with_key > 0;
            // Only some have a key: it is an array, and a key is the index
            // that the items after it count on from.
            if keyed && with_key < items.len() {
                return None;
            }
            value
        }
        // `new String[] { ... }`, `new() { ... }`, `=> new[] { ... }`,
        // `new ArrayList<>(List.of(...))`
        "array_creation_expression"
        | "implicit_array_creation_expression"
        | "object_creation_expression"
        | "implicit_object_creation_expression"
        | "arrow_expression_clause" => return items_of(named_children(value).pop()?, src),
        _ => return None,
    };
    let mut items = Counts::new();
    for item in named_children(list).into_iter().filter(is_item) {
        let key = keyed.then(|| entry_key(item, src)).flatten();
        let key = key.unwrap_or_else(|| item_key(text(item, src)));
        *items.entry(key).or_default() += 1;
    }
    Some(items)
}

/// The key that an entry of an object, a dict or a Go literal sets. `None` for
/// an entry without one, such as a spread, which counts by its text.
fn entry_key(entry: Node, src: &str) -> Option<String> {
    let key = match entry.kind() {
        // A getter and its setter have one key: it is there twice, so it is
        // not judged.
        "method_definition" => entry.child_by_field_name("name")?,
        "pair" | "keyed_element" => entry.child_by_field_name("key")?,
        _ => return None,
    };
    // JavaScript's `a`, `'a'` and `["a"]` are one key. Elsewhere `1` and `"1"`
    // are two.
    let in_object = entry.parent().is_some_and(|n| n.kind() == "object");
    let name = in_object.then(|| known_name(key, src)).flatten();
    Some(name.map_or_else(|| item_key(text(key, src)), |n| n.into_owned()))
}

/// Whether a Java call makes a list or a set of its arguments: `List.of(...)`,
/// `Arrays.asList(...)`. The arguments of `Map.of(...)` are keys and values.
fn lists_arguments(call: Node, src: &str) -> bool {
    let field = |name| call.child_by_field_name(name).map(|n| text(n, src));
    match (field("object"), field("name")) {
        (Some(of), Some("of")) => {
            of.ends_with("List") || of.ends_with("Set") || of.ends_with("Stream")
        }
        (_, Some("asList")) => true,
        _ => false,
    }
}

/// The items between the brackets of a macro call, which is not parsed further.
fn token_items(tokens: Node, src: &str) -> Counts {
    let mut items = Counts::new();
    let mut item = String::new();
    let mut add = |item: String| {
        if !item.is_empty() {
            *items.entry(item).or_default() += 1;
        }
    };
    let mut cursor = tokens.walk();
    let last = tokens.child_count().saturating_sub(1);
    for (i, token) in tokens.children(&mut cursor).enumerate() {
        if i == 0 || i == last || token.kind().ends_with("comment") {
            continue;
        }
        match token.kind() {
            "," => add(std::mem::take(&mut item)),
            _ => item.push_str(&item_key(text(token, src))),
        }
    }
    add(item);
    items
}
