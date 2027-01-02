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
//!
//! The moved copy may be edited too. For a call, what it calls then tells that
//! it is the deleted one, if nothing else in one of these places calls the same.
//! Of a call with a block in it, such as a test, half of the block must be the
//! same too: most tests call `it`.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::{call, callee_text, code_line, twice, Sources};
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
pub(super) struct Statement<'t> {
    node: Node<'t>,
    place: Place,
    /// Its text without the blocks in it, hashed.
    text: u64,
    /// Where its text begins, up to the first block in it.
    pub(super) header: Range<usize>,
    /// Whether it is [`is_plain`].
    plain: bool,
}

impl Statement<'_> {
    /// Its text in the narrowest place it is counted in. Gone from a wider
    /// place, it is gone from this one too.
    pub(super) fn key(&self) -> (u64, u64) {
        (self.place.block, self.text)
    }

    /// The function or class around it: 0 is the file itself.
    pub(super) fn named(&self) -> u64 {
        self.place.named
    }

    /// The places it is counted in. Right in a function, some are the same.
    fn places(&self) -> impl Iterator<Item = u64> {
        let Place { named, block, .. } = self.place;
        let function = self.place.function.unwrap_or_default();
        let places = [0, function, named, block];
        (0..places.len())
            .filter(move |i| !places[..*i].contains(&places[*i]))
            .map(move |i| places[i])
    }

    /// Its blocks and what follows them: nothing for most statements.
    fn code<'s>(&self, src: &'s str) -> &'s str {
        let code = self.header.end..self.node.end_byte();
        src.get(code).unwrap_or_default()
    }

    /// What it calls, if it is a call: as it is written, and without what an
    /// edit can change in the same call. Each finds calls that the other doesn't.
    fn callees(&self, src: &str) -> Option<[u64; 2]> {
        let callee = call(self.node)?;
        Some([true, false].map(|whole| {
            let mut hash = DefaultHasher::new();
            (whole, callee_text(callee, src, whole)).hash(&mut hash);
            hash.finish()
        }))
    }
}

/// Whether `merged`, a clean text, has a statement in a function that stood
/// there once in base, and that one side deleted or edited while the other kept
/// it once. Or a call there that one side deleted and the other edited. Also
/// whether one stands there more often than the sides allow ([`twice`]).
pub(super) fn came_back(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    merged: &str,
    lines: &twice::Lines,
) -> bool {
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
    if stands_twice(lang, src.base, [&was, &ours, &theirs], merged, &same, lines) {
        return true;
    }
    let keys = [&ours, &theirs].map(|v| v.iter().map(Statement::key).collect::<HashSet<_>>());
    let edited = edited_and_deleted([&was, &ours, &theirs], &keys, src);
    let gone: HashSet<u64> = {
        let [in_ours, in_theirs] = &keys;
        was.iter()
            .filter(|s| !in_ours.contains(&s.key()) || !in_theirs.contains(&s.key()))
            .filter(|s| {
                let text = src.base.get(s.header.clone()).unwrap_or_default();
                text.lines().any(|l| code_line(l).is_some())
            })
            .map(|s| s.text)
            .collect()
    };
    if gone.is_empty() && edited.is_empty() {
        return false;
    }
    let orphans: HashSet<u64> = orphans([&was, &ours, &theirs]).map(|s| s.text).collect();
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
    if deleted.is_empty() && edited.is_empty() {
        return false;
    }
    // Nearly every delete stays one: only a text that is still there is worth
    // a parse of the result.
    let one_line = |text: &str| text.split_whitespace().collect::<String>();
    let text = one_line(merged);
    let is_there = |header: &str| text.contains(one_line(header).trim_end_matches(';'));
    deleted.retain(|(_, s)| {
        let header = headers.get(s).and_then(|h| src.base.get(h.clone()));
        header.is_some_and(is_there)
    });
    let edited: HashSet<(u64, u64)> = edited
        .into_iter()
        .filter(|(_, header)| is_there(header))
        .map(|(at, _)| at)
        .collect();
    if deleted.is_empty() && edited.is_empty() {
        return false;
    }
    // A copy in a function that is the same everywhere counts too: then the
    // text did not stand once.
    let all = statements(functions(&base.tree, src.base), &HashSet::new(), src.base);
    let all = count(&all);
    deleted.retain(|at| all.get(at) == Some(&1));
    if deleted.is_empty() && edited.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = statements(functions(&result.tree, merged), &same, merged);
    let has_edited = || calls(&result, merged).keys().any(|at| edited.contains(at));
    let texts = count(&result);
    deleted.iter().any(|at| texts.contains_key(at)) || (!edited.is_empty() && has_edited())
}

/// The statements of `was` whose function neither side has any more.
fn orphans<'v, 't>(
    [was, ours, theirs]: [&'v [Statement<'t>]; 3],
) -> impl Iterator<Item = &'v Statement<'t>> {
    let [in_ours, in_theirs] =
        [ours, theirs].map(|v| v.iter().map(|s| s.place.named).collect::<HashSet<_>>());
    was.iter()
        .filter(move |s| !in_ours.contains(&s.place.named) && !in_theirs.contains(&s.place.named))
}

/// The calls that stood once in a place in base, that one side deleted there,
/// and that the other still has there once with another text: the place and
/// what is called, and where the edited text begins. `keys` has what stands in
/// each side.
fn edited_and_deleted<'s>(
    versions: [&[Statement]; 3],
    keys: &[HashSet<(u64, u64)>; 2],
    src: Sources<'s>,
) -> Vec<((u64, u64), &'s str)> {
    let [was, ours, theirs] = versions;
    let base = src.base;
    // Gone from both sides: one deleted it, the other edited it.
    let gone = |s: &Statement| keys.iter().all(|side| !side.contains(&s.key()));
    if !was.iter().any(|s| gone(s) && call(s.node).is_some()) {
        return Vec::new();
    }
    let orphans: HashSet<u64> = orphans(versions)
        .filter_map(|s| s.callees(src.base))
        .flatten()
        .collect();
    let [ours, theirs] = [(ours, src.ours), (theirs, src.theirs)].map(|(v, s)| (calls(v, s), s));
    calls(was, src.base)
        .into_iter()
        .filter(|((place, callee), _)| *place != 0 || !orphans.contains(callee))
        .filter_map(|(at, was)| {
            let (kept, src) = match (ours.0.get(&at), theirs.0.get(&at)) {
                (Some(Some(kept)), None) => (kept, ours.1),
                (None, Some(Some(kept))) => (kept, theirs.1),
                _ => return None,
            };
            let was = was?;
            let header = src.get(kept.header.clone())?;
            (kept.text != was.text && alike(was.code(base), kept.code(src))).then_some((at, header))
        })
        .collect()
}

/// Whether the shorter of two blocks has half of its lines in the other one.
fn alike(a: &str, b: &str) -> bool {
    let lines = |text| -> HashSet<&str> {
        let code = str::lines(text).filter_map(code_line);
        code.filter(|l| l.contains(char::is_alphanumeric)).collect()
    };
    let (a, b) = (lines(a), lines(b));
    a.intersection(&b).count() * 2 >= a.len().min(b.len())
}

/// The calls by their place and what they call; `None` where several call the
/// same.
fn calls<'v, 't>(
    statements: &'v [Statement<'t>],
    src: &str,
) -> HashMap<(u64, u64), Option<&'v Statement<'t>>> {
    let mut found = HashMap::new();
    for s in statements {
        for callee in s.callees(src).into_iter().flatten() {
            for place in s.places() {
                found
                    .entry((place, callee))
                    .and_modify(|one| *one = None)
                    .or_insert(Some(s));
            }
        }
    }
    found
}

/// Whether `merged` has a statement more often than `versions` (base, ours and
/// theirs) allow: in its block, and where base has it once, in the function
/// around that too, as each side may have moved it into another block.
fn stands_twice(
    lang: Language,
    base: &str,
    versions: [&[Statement]; 3],
    merged: &str,
    same: &HashSet<&str>,
    lines: &twice::Lines,
) -> bool {
    if lines.is_empty() {
        return false;
    }
    let [was, ..] = versions;
    let text = |s: &Statement| base.get(s.header.clone()).unwrap_or_default();
    let suspects: HashSet<u64> = was
        .iter()
        .filter(|s| lines.has(text(s)) && text(s).lines().any(|l| code_line(l).is_some()))
        .map(|s| s.text)
        .collect();
    if suspects.is_empty() {
        return false;
    }
    let count = |v: &[Statement], place: fn(&Statement) -> u64| {
        let mut n: HashMap<(u64, u64), usize> = HashMap::new();
        for s in v.iter().filter(|s| suspects.contains(&s.text)) {
            *n.entry((place(s), s.text)).or_default() += 1;
        }
        n
    };
    let in_block = versions.map(|v| count(v, |s| s.place.block));
    let in_named = versions.map(|v| count(v, |s| s.place.named));
    let in_block = twice::most(in_block.each_ref());
    let mut by_name = twice::most(in_named.each_ref());
    // Two blocks that each side wrote anew can end with the same `return x`.
    let plain: HashSet<u64> = was.iter().filter(|s| s.plain).map(|s| s.text).collect();
    by_name.retain(|at, most| *most == 1 && in_named[0][*at] == 1 && plain.contains(&at.1));
    if in_block.is_empty() && by_name.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = statements(functions(&result.tree, merged), same, merged);
    twice::exceeds(&count(&result, |s| s.place.block), &in_block)
        || twice::exceeds(&count(&result, |s| s.place.named), &by_name)
}

/// How often each text occurs in each place.
fn counts<'a>(statements: impl Iterator<Item = &'a Statement<'a>>) -> HashMap<(u64, u64), usize> {
    let mut n = HashMap::new();
    for s in statements {
        for place in s.places() {
            *n.entry((place, s.text)).or_default() += 1;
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
pub(super) struct Function<'t, 's> {
    node: Node<'t>,
    place: Place,
    text: &'s str,
}

impl<'t, 's> Function<'t, 's> {
    /// The whole file, as if it were one.
    pub(super) fn file(tree: &'t Tree, text: &'s str) -> Self {
        Function {
            node: tree.root_node(),
            place: Place::default(),
            text,
        }
    }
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
/// the block. Of a whole file ([`Function::file`]), also without what stands at
/// its top level with a text in `same`.
fn statements<'t>(
    functions: Vec<Function<'t, '_>>,
    same: &HashSet<&str>,
    src: &str,
) -> Vec<Statement<'t>> {
    statements_and_text(functions, same, src, |_, _| {})
}

/// [`statements`], which also gives `own` the text of each function or class
/// that it reads ([`Statement::named`]), in pieces: all of it, with the space and
/// the comments between the statements, but without the functions and classes in it.
pub(super) fn statements_and_text<'t>(
    functions: Vec<Function<'t, '_>>,
    same: &HashSet<&str>,
    src: &str,
    mut own: impl FnMut(u64, &str),
) -> Vec<Statement<'t>> {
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
        let mut read = body.start_byte();
        for node in body.named_children(&mut cursor) {
            if is_comment(node) || is_case && !is_statement(node) {
                continue;
            }
            let at_top = place.block == 0;
            if at_top && same.contains(src.get(node.byte_range()).unwrap_or_default()) {
                continue;
            }
            let inner = bodies(node, body.kind());
            let mut hash = DefaultHasher::new();
            let mut start = node.start_byte();
            for b in &inner {
                own(place.named, src.get(read..b.span.start).unwrap_or_default());
                read = b.span.end;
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
            let plain = inner.is_empty() && is_plain(node);
            if !in_block && node.kind() != "pass_statement" {
                found.push(Statement {
                    node,
                    place,
                    text: hash.finish(),
                    header: node.start_byte()
                        ..inner.first().map_or(node.end_byte(), |b| b.span.start),
                    plain,
                });
            }
        }
        own(
            place.named,
            src.get(read..body.end_byte()).unwrap_or_default(),
        );
    }
    found
}

/// The outermost blocks in `node`, a child of a node of kind `parent`, in
/// their order.
pub(super) fn bodies<'t>(node: Node<'t>, parent: &str) -> Vec<Body<'t>> {
    let mut found = Vec::new();
    // Java's `{ ... }` right in a class runs for each new object.
    let runs = parent == "class_body" && node.kind() == "block";
    // The nodes around the cursor's, up to `node`.
    let mut around: Vec<Node> = Vec::new();
    let mut cursor = node.walk();
    loop {
        let node = cursor.node();
        // `node` itself is looked at whatever it is.
        if node.is_named() || around.is_empty() {
            let kind = node.kind();
            let start = if CASES.contains(&kind) {
                let mut children = node.walk();
                let mut children = node.named_children(&mut children);
                Some(children.find(|c| is_statement(*c)).map(|c| c.start_byte()))
            } else if BODIES.contains(&kind) {
                Some(Some(node.start_byte()))
            } else {
                None
            };
            match start {
                Some(Some(start)) => found.push(Body {
                    node,
                    span: start..node.end_byte(),
                    runs: around
                        .last()
                        .map_or(runs, |n| FUNCTIONS.contains(&n.kind())),
                    name: around.last().and_then(|n| n.child_by_field_name("name")),
                }),
                // A case without a statement.
                Some(None) => {}
                None if cursor.goto_first_child() => {
                    around.push(node);
                    continue;
                }
                None => {}
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
            around.pop();
        }
    }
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

/// Whether `node` is a statement that does not leave its block: a `return x` or
/// a `break` often ends several blocks, so two of them are no copies.
fn is_plain(node: Node) -> bool {
    const JUMPS: [&str; 7] = [
        "break",
        "continue",
        "fallthrough",
        "goto",
        "raise",
        "return",
        "throw",
    ];
    // Rust's `return x;` is an expression.
    let inner = match node.kind() {
        "expression_statement" => node.named_child(0).unwrap_or(node),
        _ => node,
    };
    is_statement(node) && !JUMPS.iter().any(|j| inner.kind().starts_with(j))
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
