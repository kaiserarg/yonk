//! A statement in a function that one side deleted and the other moved.
//!
//! ```py
//! def f():
//!     stop()      # ours deletes this line,
//!                 # theirs moves it below `go()`
//!     go()
//!     k = 3
//! ```
//!
//! The line merge of the function takes the moved copy for an addition, and is
//! clean with it: the delete is lost. So too in a method, a callback and a
//! class's static block. For the top level of a file,
//! the parent module looks.
//!
//! Each statement is counted in the block it stands in, in the function or class
//! around that, in the outermost function, and in all functions of the file.
//! Where it stood once in base, and one side has it no more while the other
//! still has it once, no right merge has it, whatever each side renamed or
//! moved: then the block or the function has another name in the result, or the
//! statement another place. Only where neither side has the function any more
//! does the rest of the file say nothing: a new function may well end with the
//! same `return x`. What a side edited counts as deleted, for its old
//! text may not come back either.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::{code_line, Sources};
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;

/// Nodes whose named children are statements or members.
const BODIES: &[&str] = &[
    "block",
    "class_body",
    "constructor_body",
    "declaration_list",
    "enum_body",
    "enum_member_declaration_list",
    "enum_variant_list",
    "field_declaration_list",
    "interface_body",
    "match_block",
    "object_type",
    "statement_block",
    "statement_list",
    "switch_block",
    "switch_body",
];

/// Cases whose statements stand in them next to what they match, with no node
/// around them.
const CASES: &[&str] = &[
    "switch_block_statement_group",
    "switch_case",
    "switch_default",
    "switch_section",
];

/// Nodes whose body is code that runs, not a list of members.
const FUNCTIONS: &[&str] = &[
    "accessor_declaration",
    "anonymous_method_expression",
    "arrow_function",
    "class_static_block",
    "closure_expression",
    "compact_constructor_declaration",
    "constructor_declaration",
    "conversion_operator_declaration",
    "destructor_declaration",
    "func_literal",
    "function_declaration",
    "function_definition",
    "function_expression",
    "function_item",
    "generator_function",
    "generator_function_declaration",
    "lambda_expression",
    "local_function_statement",
    "method_declaration",
    "method_definition",
    "operator_declaration",
    "static_initializer",
];

/// Where code stands, each part a hash: 0 is the file itself.
#[derive(Clone, Copy, Default)]
pub(super) struct Place {
    /// The outermost function; none outside of functions.
    function: Option<u64>,
    /// The names of the functions and classes around it.
    pub(super) named: u64,
    /// These, and the headers of all blocks around it.
    block: u64,
}

/// A statement in a function.
struct Statement {
    place: Place,
    /// Its text without the blocks in it, hashed.
    text: u64,
    /// Where its text begins, up to the first block in it.
    header: Range<usize>,
}

impl Statement {
    /// Its text in the narrowest place it is counted in. Gone from a wider
    /// place, it is gone from this one too.
    fn key(&self) -> (u64, u64) {
        (self.place.block, self.text)
    }

    /// Its text in every place it is counted in.
    fn keys(&self) -> [(u64, u64); 4] {
        let Place { named, block, .. } = self.place;
        let function = self.place.function.unwrap_or_default();
        [0, function, named, block].map(|place| (place, self.text))
    }
}

/// Whether `merged`, a clean text, has a statement in a function that stood
/// there once in base, and that one side deleted or edited while the other kept
/// it once.
pub(super) fn came_back(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let [base, ours, theirs] = parses;
    let was = functions(&base.tree, src.base);
    let ours = functions(&ours.tree, src.ours);
    let theirs = functions(&theirs.tree, src.theirs);
    // Most functions are the same in all versions, and need no look inside.
    let same: HashSet<&str> = {
        let [mut same, in_ours, in_theirs] = [&was, &ours, &theirs].map(|v| once(v));
        same.retain(|text| in_ours.contains(text) && in_theirs.contains(text));
        same
    };
    let was = statements(was, &same, src.base);
    let ours = statements(ours, &same, src.ours);
    let theirs = statements(theirs, &same, src.theirs);
    let gone: HashSet<u64> = {
        let [in_ours, in_theirs] =
            [&ours, &theirs].map(|v| v.iter().map(Statement::key).collect::<HashSet<_>>());
        was.iter()
            .filter(|s| !in_ours.contains(&s.key()) || !in_theirs.contains(&s.key()))
            .filter(|s| {
                let text = src.base.get(s.header.clone()).unwrap_or_default();
                text.lines().any(|l| code_line(l).is_some())
            })
            .map(|s| s.text)
            .collect()
    };
    if gone.is_empty() {
        return false;
    }
    // The statements whose function neither side has any more.
    let orphans: HashSet<u64> = {
        let names = |v: &[Statement]| v.iter().map(|s| s.place.named).collect::<HashSet<_>>();
        let (in_ours, in_theirs) = (names(&ours), names(&theirs));
        was.iter()
            .filter(|s| !in_ours.contains(&s.place.named) && !in_theirs.contains(&s.place.named))
            .map(|s| s.text)
            .collect()
    };
    let headers: HashMap<u64, Range<usize>> =
        was.iter().map(|s| (s.text, s.header.clone())).collect();
    let count = |v: &[Statement]| counts(v.iter().filter(|s| gone.contains(&s.text)));
    let [was, ours, theirs] = [&was, &ours, &theirs].map(|v| count(v));
    let mut deleted: Vec<(u64, u64)> = was
        .into_iter()
        .filter(|(at, n)| {
            let now = [&ours, &theirs].map(|side| side.get(at).copied().unwrap_or(0));
            let (place, text) = at;
            *n == 1 && matches!(now, [0, 1] | [1, 0]) && (*place != 0 || !orphans.contains(text))
        })
        .map(|(at, _)| at)
        .collect();
    if deleted.is_empty() {
        return false;
    }
    // Nearly every delete stays one: only a text that is still there is worth
    // a parse of the result.
    let one_line = |text: &str| text.split_whitespace().collect::<String>();
    let text = one_line(merged);
    deleted.retain(|(_, s)| {
        let header = headers.get(s).and_then(|h| src.base.get(h.clone()));
        header.is_some_and(|h| text.contains(one_line(h).trim_end_matches(';')))
    });
    if deleted.is_empty() {
        return false;
    }
    // A copy in a function that is the same everywhere counts too: then the
    // text did not stand once.
    let all = statements(functions(&base.tree, src.base), &HashSet::new(), src.base);
    let all = count(&all);
    deleted.retain(|at| all.get(at) == Some(&1));
    if deleted.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = count(&statements(functions(&result.tree, merged), &same, merged));
    deleted.iter().any(|at| result.contains_key(at))
}

/// How often each text occurs in each place.
fn counts<'a>(statements: impl Iterator<Item = &'a Statement>) -> HashMap<(u64, u64), usize> {
    let mut n = HashMap::new();
    for s in statements {
        let keys = s.keys();
        for (i, key) in keys.iter().enumerate() {
            // Right in a function, its places are one and the same.
            if !keys[..i].contains(key) {
                *n.entry(*key).or_default() += 1;
            }
        }
    }
    n
}

/// A block below a statement.
pub(super) struct Body<'t> {
    pub(super) node: Node<'t>,
    /// Where its statements are: a case begins with what it matches.
    pub(super) span: Range<usize>,
    /// Whether it is a function's own block.
    runs: bool,
    /// The name of the function or class whose block it is.
    name: Option<Node<'t>>,
}

/// The block of a function that is in no other function.
struct Function<'t, 's> {
    pub(super) node: Node<'t>,
    place: Place,
    text: &'s str,
}

/// The outermost functions of a file.
fn functions<'t, 's>(tree: &'t Tree, src: &'s str) -> Vec<Function<'t, 's>> {
    let mut found = Vec::new();
    let mut open = vec![(tree.root_node(), Place::default())];
    while let Some((body, place)) = open.pop() {
        let mut cursor = body.walk();
        for node in body.named_children(&mut cursor) {
            let mut start = node.start_byte();
            for b in bodies(node, body.kind()) {
                let header = src.get(start..b.span.start).unwrap_or_default();
                start = b.span.end;
                let place = inside(place, &b, header, src);
                if b.runs {
                    let text = src.get(b.span).unwrap_or_default();
                    found.push(Function {
                        node: b.node,
                        place,
                        text,
                    });
                } else {
                    open.push((b.node, place));
                }
            }
        }
    }
    found
}

/// The texts that one of `functions` alone has.
fn once<'s>(functions: &[Function<'_, 's>]) -> HashSet<&'s str> {
    let mut n: HashMap<&str, usize> = HashMap::new();
    for f in functions {
        *n.entry(f.text).or_default() += 1;
    }
    n.retain(|_, n| *n == 1);
    n.into_keys().collect()
}

/// Every statement in `functions`, without those whose text is in `same`. What
/// stands in a block is a statement of its own, not a part of the one around
/// the block.
fn statements(functions: Vec<Function>, same: &HashSet<&str>, src: &str) -> Vec<Statement> {
    let mut found = Vec::new();
    // A stack of its own: code can nest as deep as the file is long.
    let mut open: Vec<(Node, Place)> = functions
        .into_iter()
        .filter(|f| !same.contains(f.text))
        .map(|f| (f.node, f.place))
        .collect();
    while let Some((body, place)) = open.pop() {
        let mut cursor = body.walk();
        let is_case = CASES.contains(&body.kind());
        for node in body.named_children(&mut cursor) {
            if is_comment(node) || is_case && !is_statement(node) {
                continue;
            }
            let inner = bodies(node, body.kind());
            let mut hash = DefaultHasher::new();
            let mut start = node.start_byte();
            for b in &inner {
                let header = src.get(start..b.span.start).unwrap_or_default();
                words(header, &mut hash);
                start = b.span.end;
                open.push((b.node, inside(place, b, header, src)));
            }
            let end = src.get(start..node.end_byte()).unwrap_or_default();
            // Rust's last expression and JavaScript may go without the `;`.
            words(end.trim_end_matches(';'), &mut hash);
            let in_block = inner
                .first()
                .is_some_and(|b| b.span.start == node.start_byte());
            if !in_block && node.kind() != "pass_statement" {
                found.push(Statement {
                    place,
                    text: hash.finish(),
                    header: node.start_byte()
                        ..inner.first().map_or(node.end_byte(), |b| b.span.start),
                });
            }
        }
    }
    found
}

/// The outermost blocks in `node`, a child of a node of kind `parent`, in
/// their order.
pub(super) fn bodies<'t>(node: Node<'t>, parent: &str) -> Vec<Body<'t>> {
    let mut found = Vec::new();
    // Java's `{ ... }` right in a class runs for each new object.
    let runs = parent == "class_body" && node.kind() == "block";
    let mut open = vec![(node, runs, None)];
    let mut cursor = node.walk();
    while let Some((node, runs, name)) = open.pop() {
        let kind = node.kind();
        let mut span = node.byte_range();
        if CASES.contains(&kind) {
            let first = node.named_children(&mut cursor).find(|c| is_statement(*c));
            let Some(first) = first else { continue };
            span.start = first.start_byte();
        } else if !BODIES.contains(&kind) {
            if node.named_child_count() > 0 {
                let (runs, name) = (FUNCTIONS.contains(&kind), node.child_by_field_name("name"));
                let from = open.len();
                let children = node.named_children(&mut cursor);
                open.extend(children.map(|c| (c, runs, name)));
                open[from..].reverse();
            }
            continue;
        }
        found.push(Body {
            node,
            span,
            runs,
            name,
        });
    }
    found
}

/// The place of what stands in `body`, which has `header` before it.
pub(super) fn inside(place: Place, body: &Body, header: &str, src: &str) -> Place {
    let hashed = |outer: u64, more: u64, text: &str| {
        let mut hash = DefaultHasher::new();
        (outer, more).hash(&mut hash);
        words(text, &mut hash);
        hash.finish().max(1)
    };
    let name = body.name.and_then(|n| src.get(n.byte_range()));
    let named = match name {
        Some(name) => hashed(place.named, 0, name),
        // A callback goes by what it is given to: `it("works", () =>`.
        None if body.runs => hashed(place.named, 1, header),
        None => place.named,
    };
    Place {
        function: place.function.or(body.runs.then_some(named)),
        named,
        block: hashed(place.block, named, header),
    }
}

fn is_comment(node: Node) -> bool {
    node.is_extra() || node.kind().contains("comment")
}

/// Whether a child of a case is one of its statements, not what it matches.
fn is_statement(node: Node) -> bool {
    let kind = node.kind();
    kind.ends_with("_statement") || kind.ends_with("_declaration") || BODIES.contains(&kind)
}

/// Hashes `text` without its whitespace: a statement that a side only indented
/// or laid out anew is the same. So an edit of only the spaces in a string is
/// not seen.
pub(super) fn words(text: &str, hash: &mut DefaultHasher) {
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        c.hash(hash);
    }
    // Ends the text, so that what stands before and after a block stays apart.
    0u8.hash(hash);
}
