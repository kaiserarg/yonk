//! A call with a string that the function no longer takes: one side changed the
//! function and the string in every call, while the other side added a call with
//! the old string.
//!
//! ```csharp
//! void Edit() => Run("0.x");                // ours: was "/0.x"
//! void EditBody() => Run("/0.x");           // theirs adds it
//! void Run(string name) { ... }             // ours: was `EndsWith(name)`
//! ```
//!
//! No name is gone, and the types fit: the merge compiles and the new call
//! finds nothing.
//!
//! # The rule
//!
//! The string of an added call is in doubt when, in the same file,
//!
//! - base has calls of the function with that string, and one side has none;
//! - that side wrote one and the same other string in most of those calls; and
//! - that side changed the function too.
//!
//! [`renamed_member`](super::renamed_member) asks for a conflict of git there
//! too, and writes the conflict.
//!
//! Without the last part, a test's expected text would count as well. In 4,616
//! files that both sides changed, from merges of C#, Go and Python projects,
//! that gave seven conflicts, mostly for expected SQL. With it there is one: the
//! merge that this rule is from.
//!
//! # What it doesn't see
//!
//! A function in another file, arguments that aren't a string (a number, a
//! constant), a string that the side left in one call, and functions told apart
//! by more than their name.

use crate::line::token_hunks;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// The name of a function and a string, quotes included, that a call gives it.
type Argument<'a> = (&'a str, &'a str);

/// A piece of a file: a string, or a token outside strings and comments.
struct Piece<'a> {
    text: &'a str,
    /// The function that gets this string.
    function: Option<&'a str>,
}

/// For each side, the arguments that it replaced and the other side wrote
/// again. `roots` and `texts` are those of `[base, ours, theirs]`.
pub(super) fn outdated<'a>(roots: [Node; 3], texts: [&'a str; 3]) -> [HashSet<Argument<'a>>; 2] {
    let none = || [HashSet::new(), HashSet::new()];
    // Most merges stop here, before any tree is walked.
    let [had, ours, theirs] = texts.map(strings);
    let swapped = |side: &HashMap<&str, usize>, other: &HashMap<&str, usize>| {
        had.iter().any(|(s, &n)| {
            let count = |v: &HashMap<&str, usize>| v.get(s).copied().unwrap_or(0);
            count(side) < n && n < count(other)
        })
    };
    let maybe = [swapped(&ours, &theirs), swapped(&theirs, &ours)];
    if maybe == [false, false] {
        return none();
    }
    let before = pieces(roots[0], texts[0]);
    let mut out = none();
    for (side, _) in maybe.iter().enumerate().filter(|(_, maybe)| **maybe) {
        let (root, text) = (roots[side + 1], texts[side + 1]);
        let mut found = replaced(&before, &pieces(root, text));
        found.retain(|(function, _)| {
            let was = definitions(roots[0], texts[0], function);
            !was.is_empty() && was != definitions(root, text, function)
        });
        out[side] = found;
    }
    out
}

/// The bytes where the merge `src` has the arguments `of`.
pub(super) fn places(root: Node, src: &str, of: &HashSet<Argument>) -> Vec<usize> {
    let mut out = Vec::new();
    walk(root, |node| {
        let (function, strings) = arguments(node, src);
        let doubtful = |s: &&Node| of.contains(&(function, text(**s, src)));
        out.extend(strings.iter().filter(doubtful).map(Node::start_byte));
        true
    });
    out
}

/// What stands between two quotes that follow each other, with how often. That
/// is every string without a quote in it, and the code between two strings.
fn strings(src: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for part in src.split(['"', '\'', '`']).skip(1) {
        *out.entry(part).or_default() += 1;
    }
    out
}

/// The arguments in `before` that `after` has nowhere, and another string, the
/// same one, in most of their places.
fn replaced<'a>(before: &[Piece<'a>], after: &[Piece]) -> HashSet<Argument<'a>> {
    let argument = |p: &Piece<'a>| p.function.map(|f| (f, p.text));
    let left: HashSet<Argument> = after
        .iter()
        .filter_map(|p| Some((p.function?, p.text)))
        .collect();
    let mut uses: HashMap<Argument<'a>, usize> = HashMap::new();
    for a in before.iter().filter_map(argument) {
        if !left.contains(&a) {
            *uses.entry(a).or_default() += 1;
        }
    }
    if uses.is_empty() {
        return HashSet::new();
    }
    let was: Vec<&str> = before.iter().map(|p| p.text).collect();
    let is: Vec<&str> = after.iter().map(|p| p.text).collect();
    let mut to: HashMap<Argument<'a>, HashMap<&str, usize>> = HashMap::new();
    for (a, b) in token_hunks(&was, &is) {
        if a.len() != 1 || b.len() != 1 {
            continue;
        }
        let (old, new) = (&before[a.start], &after[b.start]);
        let Some(argument) = argument(old).filter(|(f, _)| new.function == Some(*f)) else {
            continue;
        };
        if uses.contains_key(&argument) {
            let new_strings = to.entry(argument).or_default();
            *new_strings.entry(new.text).or_default() += 1;
        }
    }
    to.retain(|argument, new| new.values().any(|n| n * 2 > uses[argument]));
    to.into_keys().collect()
}

fn pieces<'a>(root: Node, src: &'a str) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    // The function that gets the string at a byte; a call comes before its strings.
    let mut given: HashMap<usize, &str> = HashMap::new();
    walk(root, |node| {
        let (function, strings) = arguments(node, src);
        given.extend(strings.iter().map(|s| (s.start_byte(), function)));
        let kind = node.kind();
        if kind.contains("comment") {
            return false;
        }
        let string = is_string(node);
        if string || node.child_count() == 0 {
            let text = text(node, src);
            if !text.trim().is_empty() {
                let function = given.get(&node.start_byte()).copied().filter(|_| string);
                out.push(Piece { text, function });
            }
        }
        !string
    });
    out
}

/// The code of each definition of `function`, without its white space.
fn definitions<'a>(root: Node, src: &'a str, function: &str) -> Vec<Vec<&'a str>> {
    let mut out = Vec::new();
    walk(root, |node| {
        let named = |n: Node| text(n, src) == function;
        let name = node.child_by_field_name("name");
        let code = node.child_by_field_name("parameters").is_some()
            || node
                .child_by_field_name("value")
                .is_some_and(|v| v.child_by_field_name("body").is_some());
        if code && name.is_some_and(named) {
            out.push(pieces(node, src).iter().map(|p| p.text).collect());
        }
        true
    });
    out
}

/// The name of the function that `call` calls, and the strings it gives it;
/// none when `call` isn't one.
fn arguments<'t, 'a>(call: Node<'t>, src: &'a str) -> (&'a str, Vec<Node<'t>>) {
    let none = ("", Vec::new());
    let field = |name| call.child_by_field_name(name);
    let Some(list) = field("arguments") else {
        return none;
    };
    let function = ["function", "name", "type", "constructor"];
    let Some(mut name) = function.iter().find_map(|f| field(f)) else {
        return none;
    };
    // `a.b.Run<T>` is a call of `Run`.
    while let Some(last) = ["name", "property", "attribute", "field", "function"]
        .iter()
        .find_map(|f| name.child_by_field_name(f))
        .or_else(|| {
            name.named_child(0)
                .filter(|_| name.kind() == "generic_name")
        })
    {
        name = last;
    }
    if name.child_count() > 0 {
        return none;
    }
    let value = |n: Node<'t>| match n.kind() {
        // C# has each in one of these, with a name or without; Python's has one.
        "argument" | "keyword_argument" => {
            n.named_child(n.named_child_count().saturating_sub(1) as _)
        }
        _ => Some(n),
    };
    let mut cursor = list.walk();
    let strings = list.named_children(&mut cursor).filter_map(value);
    (text(name, src), strings.filter(|n| is_string(*n)).collect())
}

/// A whole string without code in it.
fn is_string(node: Node) -> bool {
    let kind = node.kind();
    let string = node.is_named()
        && (kind == "string" || kind.ends_with("string_literal") || kind == "template_string");
    string
        && !node
            .named_children(&mut node.walk())
            .any(|c| matches!(c.kind(), "interpolation" | "template_substitution"))
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    src.get(node.byte_range()).unwrap_or("")
}

/// Calls `visit` on each node in order; it says whether to go into the node.
pub(super) fn walk<'t>(root: Node<'t>, mut visit: impl FnMut(Node<'t>) -> bool) {
    let mut cursor = root.walk();
    loop {
        if visit(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}
