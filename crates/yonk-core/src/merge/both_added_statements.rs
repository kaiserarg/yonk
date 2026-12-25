//! Two different statements that the two sides add at the same place, at the
//! end of or inside a run of statements of the same shape (bead yonk-bmcju):
//!
//! ```go
//! if !options.Legacy.IsUnknown() { // ours added this block
//!     removed("legacy", "")
//! }
//!
//! if options.Target == core.TargetOld { // theirs added this one
//!     removed("target", "old")
//! }
//! ```
//!
//! Both are kept, ours first. In general the order of two new statements is a
//! guess, so only these stay side by side, and the rest stays a conflict:
//!
//! - **Shape.** In Go an `if` without initializer or `else` around one call of
//!   a plain function with literal arguments, whose condition only reads. In
//!   Python a module-level `name("key", option=value)`. The statement itself
//!   binds no name and has no `return` or the like. This is an allowlist.
//! - **The function called.** What it does is not looked up. One whose name
//!   has a part in [`LEAVES`] (`must`, `throw`) is refused, as it may not
//!   return. That is a list of what is forbidden: a function that leaves
//!   under another name is not noticed.
//! - **A run.** The statement just before the place, unchanged on both sides,
//!   has the same shape and calls the same function: the code itself shows
//!   that such statements stand side by side.
//! - **Independent.** Other keys (the first argument, a plain string), Go
//!   conditions that read nothing in common, and no string passed by one that
//!   names something the other uses: `set("verbose", "1")` may well write the
//!   `cfg.Verbose` that the other reads.
//! - **New.** Neither is anywhere else in the three versions, so it was not
//!   moved.
//! - **Other edits.** No line a side changed elsewhere binds, assigns, takes
//!   the address of or calls a method on a name the other side's statement
//!   uses, the function it calls included. A new `load(options)` is not
//!   noticed, though it may write through a pointer.
//!
//! Comments directly above a statement move with it.

use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::line;
use crate::parse::{named_children, parse_with_tree, Parsed};
use crate::Language;

/// Conflict marker length used for the internal diff3 merge (as in
/// `beside_statement`). Inputs with such a line are refused.
const MARKER: usize = 32;

/// Parts of names of functions that may end the program, leave the function,
/// run other code or write output whose order shows.
const LEAVES: &[&str] = &[
    "abort",
    "assert",
    "bail",
    "break",
    "cancel",
    "check",
    "crash",
    "die",
    "ensure",
    "error",
    "eval",
    "exec",
    "exit",
    "expect",
    "fail",
    "fatal",
    "halt",
    "interrupt",
    "kill",
    "leave",
    "must",
    "panic",
    "print",
    "quit",
    "raise",
    "reject",
    "require",
    "return",
    "skip",
    "stop",
    "terminate",
    "throw",
];

/// Merge `texts` (base, ours, theirs), whole files with the trees `parses`,
/// that Yonk left in conflict as `conflicted`. `Some` only when every
/// conflict is two independent new statements.
pub(super) fn merge(
    texts: [&str; 3],
    parses: [&Parsed; 3],
    opts: &line::MergeOptions,
    lang: Language,
    conflicted: &str,
) -> Option<String> {
    if !matches!(lang, Language::Go | Language::Python) || !texts.iter().all(|s| s.ends_with('\n'))
    {
        return None;
    }
    let (merged, blocks) = blocks(texts, opts)?;
    // The entity merge may have found a conflict that the line merge hides.
    let [base, ours, theirs] = texts;
    let lines = super::line_merge(base, ours, theirs, opts).text;
    let picks = |text| super::line_picks(text, opts.marker_size);
    if picks(conflicted)? != picks(&lines)? {
        return None;
    }
    let result = parse_with_tree(lang, &merged).ok()?;
    let version = |text, tree| Version { lang, text, tree };
    let [b, o, t] = parses;
    let all = [
        version(base, &b.tree),
        version(ours, &o.tree),
        version(theirs, &t.tree),
        version(&merged, &result.tree),
    ];
    let hunks = [ours, theirs].map(|s| line::diff_ranges(base, s, opts.diff_algorithm));
    let safe = blocks.iter().all(|b| b.independent(&all, &hunks).is_some());
    safe.then_some(merged)
}

/// The hunks from base to one side: line ranges in both.
type Hunks = Vec<(Range<usize>, Range<usize>)>;

/// One conflict: what each side added, and where the joined text starts in
/// the result.
struct Block {
    added: [String; 2],
    at: usize,
}

/// The line merge of `texts` with both sides of every conflict kept, and the
/// conflicts. `None` when one of them is not two insertions.
fn blocks(texts: [&str; 3], opts: &line::MergeOptions) -> Option<(String, Vec<Block>)> {
    let markers = ['<', '|', '=', '>'].map(|c| c.to_string().repeat(MARKER));
    let marker = |l: &str| markers.iter().position(|m| l.starts_with(m.as_str()));
    if texts.iter().any(|s| s.lines().any(|l| marker(l).is_some())) {
        return None;
    }
    let diff3 = line::MergeOptions {
        style: line::ConflictStyle::Diff3,
        marker_size: MARKER,
        ..*opts
    };
    let [b, o, t] = texts;
    let m = line::merge_lines_with_options(b, o, t, &line::Labels::default(), &diff3);
    let mut out = String::with_capacity(m.text.len());
    let mut found = Vec::new();
    let mut lines = m.text.split_inclusive('\n');
    while let Some(l) = lines.next() {
        match marker(l) {
            None => {
                out.push_str(l);
                continue;
            }
            Some(0) => {}
            Some(_) => return None,
        }
        let mut parts: [String; 3] = Default::default(); // ours, base, theirs
        let mut part = 0;
        loop {
            let l = lines.next()?;
            match marker(l) {
                None => parts.get_mut(part)?.push_str(l),
                Some(3) if part == 2 => break,
                Some(k) if k == part + 1 && k < 3 => part = k,
                Some(_) => return None,
            }
        }
        let [ours, base, theirs] = parts;
        let whole = |s: &str| s.ends_with('\n') && !s.trim().is_empty();
        if !base.is_empty() || !whole(&ours) || !whole(&theirs) {
            return None;
        }
        let at = out.len();
        out.push_str(&ours);
        out.push_str(&theirs);
        found.push(Block {
            added: [ours, theirs],
            at,
        });
    }
    (!found.is_empty() && found.len() == m.conflicts).then_some((out, found))
}

impl Block {
    /// `Some` when the two statements may stand side by side in either order.
    /// `all`: base, ours, theirs and the result.
    fn independent(&self, all: &[Version; 4], hunks: &[Hunks; 2]) -> Option<()> {
        let [base, ours, theirs, result] = all;
        let [new_ours, new_theirs] = &self.added;
        if blank_ends(new_ours) != blank_ends(new_theirs) {
            return None;
        }
        let x = Added::find(base, ours, new_ours, &hunks[0])?;
        let y = Added::find(base, theirs, new_theirs, &hunks[1])?;
        if x.spot != y.spot {
            return None;
        }
        // The run they join: the same statement before them in every version.
        let before = base.before(x.spot)?;
        let run = Statement::read(base, before)?;
        let kept = |v: &Version, at| v.before(at).and_then(|n| v.src(n)) == base.src(before);
        if !kept(ours, x.at.start) || !kept(theirs, y.at.start) || !kept(result, self.at) {
            return None;
        }
        // Neighbours in the result, read as they were on their sides.
        let middle = self.at + new_ours.len();
        let end = middle + new_theirs.len();
        let (first, second) = (
            result.only(&(self.at..middle))?,
            result.only(&(middle..end))?,
        );
        if result.src(first) != ours.src(x.node)
            || result.src(second) != theirs.src(y.node)
            || result.before(middle)? != first
            || first.parent()? != second.parent()?
        {
            return None;
        }

        let (a, b) = (&x.statement, &y.statement);
        if a.callee != b.callee || a.callee != run.callee || squash(a.key) == squash(b.key) {
            return None;
        }
        if a.names_part_of(b) || b.names_part_of(a) {
            return None;
        }
        // Neither reads what the other does, or a part of it.
        let shared = |p: &Vec<&str>, q: &Vec<&str>| p.iter().zip(q).all(|(p, q)| p == q);
        if a.reads.iter().any(|p| b.reads.iter().any(|q| shared(p, q))) {
            return None;
        }
        for (s, own, other) in [(a, ours, theirs), (b, theirs, ours)] {
            for mark in &s.marks {
                let count = |v: &Version| {
                    let n = |m: &String| v.text.matches(m.as_str()).count();
                    mark.iter().map(n).sum::<usize>()
                };
                if count(own) != 1 || count(base) != 0 || count(other) != 0 {
                    return None;
                }
            }
        }
        for (side, hunks, own, used) in [
            (ours, &hunks[0], &x.at, &b.words),
            (theirs, &hunks[1], &y.at, &a.words),
        ] {
            if disturbs([base, side], hunks, own, used)? {
                return None;
            }
        }
        Some(())
    }
}

/// How many blank lines `text` starts and ends with, as whether there are any.
fn blank_ends(text: &str) -> [bool; 2] {
    let blank = |l: Option<&str>| l.is_some_and(|l| l.trim().is_empty());
    [blank(text.lines().next()), blank(text.lines().next_back())]
}

/// The statement one side added.
struct Added<'a> {
    /// Where it was added, in base.
    spot: usize,
    /// The added lines in the side.
    at: Range<usize>,
    node: Node<'a>,
    statement: Statement<'a>,
}

impl<'a> Added<'a> {
    fn find(base: &Version, side: &Version<'a>, text: &str, hunks: &Hunks) -> Option<Self> {
        let (old, new) = (line_starts(base.text), line_starts(side.text));
        let mut places = hunks.iter().filter_map(|(a, b)| {
            let at = *new.get(b.start)?..*new.get(b.end)?;
            (a.is_empty() && side.text.get(at.clone())? == text).then_some((*old.get(a.start)?, at))
        });
        let (spot, at) = places.next()?;
        if places.next().is_some() || side.text.matches(text).count() != 1 {
            return None;
        }
        let node = side.only(&at)?;
        Some(Self {
            spot,
            at,
            node,
            statement: Statement::read(side, node)?,
        })
    }
}

/// Whether a line that `side` changed, outside of its own statement at `own`,
/// is in code that binds or may change a name in `used`.
fn disturbs(
    [base, side]: [&Version; 2],
    hunks: &Hunks,
    own: &Range<usize>,
    used: &HashSet<&str>,
) -> Option<bool> {
    let (old, new) = (line_starts(base.text), line_starts(side.text));
    for (a, b) in hunks {
        for (version, starts, lines) in [(base, &old, a), (side, &new, b)] {
            let range = *starts.get(lines.start)?..*starts.get(lines.end)?;
            let mine = std::ptr::eq(version, side) && range == *own;
            if !mine && !range.is_empty() && version.touches(&range, used)? {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// One version of the file.
#[derive(Clone, Copy)]
struct Version<'a> {
    lang: Language,
    text: &'a str,
    tree: &'a Tree,
}

impl<'a> Version<'a> {
    fn src(&self, node: Node) -> Option<&'a str> {
        self.text.get(node.byte_range())
    }

    /// The statements and comments of the innermost block around `at`, which
    /// is between two of them. In Python only the file itself is a block.
    fn around(&self, at: usize) -> Option<Vec<Node<'a>>> {
        let mut block = self.tree.root_node();
        if self.lang == Language::Python {
            return Some(named_children(block));
        }
        let mut node = block;
        while let Some(inner) = named_children(node)
            .into_iter()
            .find(|n| n.start_byte() < at && at < n.end_byte())
        {
            node = inner;
            if node.kind() == "block" {
                block = node;
            }
        }
        (block.kind() == "block").then(|| items(block))
    }

    /// The statement just before `at`; `None` when that is a comment, or `at`
    /// is inside a statement.
    fn before(&self, at: usize) -> Option<Node<'a>> {
        let all = self.around(at)?;
        if all.iter().any(|n| n.start_byte() < at && at < n.end_byte()) {
            return None;
        }
        let found = all.into_iter().rfind(|n| n.end_byte() <= at)?;
        (found.kind() != "comment").then_some(found)
    }

    /// The one statement `range` consists of, besides comments directly above
    /// it and blank lines at one end.
    fn only(&self, range: &Range<usize>) -> Option<Node<'a>> {
        let part = self.text.get(range.clone())?;
        let mut from = range.start + (part.len() - part.trim_start().len());
        let end = range.start + part.trim_end().len();
        let mut found: Vec<Node> = self
            .around(from)?
            .into_iter()
            .filter(|n| n.start_byte() < range.end && range.start < n.end_byte())
            .collect();
        let statement = found.pop()?;
        for comment in found {
            // `//go:` and `# fmt: off` are for more than the next statement.
            let text = self.src(comment)?;
            let directive = text.starts_with("//go:") || text.contains("fmt:");
            if comment.kind() != "comment" || directive || comment.start_byte() != from {
                return None;
            }
            let gap = self.text.get(comment.end_byte()..range.end)?;
            let next = gap.len() - gap.trim_start().len();
            if gap.get(..next)?.matches('\n').count() > 1 {
                return None;
            }
            from = comment.end_byte() + next;
        }
        let ends = blank_ends(part);
        (statement.kind() != "comment"
            && statement.byte_range() == (from..end)
            && ends != [true, true])
        .then_some(statement)
    }

    /// Whether code that has some of `range` in it binds or may change a name
    /// in `used`.
    fn touches(&self, range: &Range<usize>, used: &HashSet<&str>) -> Option<bool> {
        let mut work = vec![self.tree.root_node()];
        while let Some(node) = work.pop() {
            if node.end_byte() <= range.start || range.end <= node.start_byte() {
                continue;
            }
            // `import *` can bind any name.
            if node.kind() == "wildcard_import" || node.kind() == "dot" {
                return Some(true);
            }
            for part in bound(self, node) {
                if words(self.src(part)?).any(|w| used.contains(w)) {
                    return Some(true);
                }
            }
            work.extend(named_children(node));
        }
        Some(false)
    }
}

/// The parts of `node` with the names it binds, writes or may change.
fn bound<'t>(version: &Version, node: Node<'t>) -> Vec<Node<'t>> {
    let field = match node.kind() {
        "short_var_declaration"
        | "assignment_statement"
        | "range_clause"
        | "receive_statement"
        | "assignment"
        | "augmented_assignment"
        | "for_statement"
        | "for_in_clause" => "left",
        "var_spec"
        | "const_spec"
        | "type_spec"
        | "type_alias"
        | "function_declaration"
        | "method_declaration"
        | "parameter_declaration"
        | "variadic_parameter_declaration"
        | "field_declaration"
        | "named_expression"
        | "function_definition"
        | "class_definition" => "name",
        "inc_statement"
        | "dec_statement"
        | "import_spec"
        | "import_statement"
        | "import_from_statement"
        | "with_item"
        | "as_pattern"
        | "global_statement"
        | "delete_statement" => return vec![node],
        // `&options` lets others write to it.
        "unary_expression" => {
            let address = version.src(node).is_some_and(|s| s.starts_with('&'));
            return if address { vec![node] } else { Vec::new() };
        }
        // `options.reset()`, but not `options.IsStrict()`.
        "call_expression" | "call" => {
            return node
                .child_by_field_name("function")
                .filter(|f| matches!(f.kind(), "selector_expression" | "attribute"))
                .filter(|f| {
                    let method = f.child_by_field_name("field");
                    !method.is_some_and(|m| version.src(m).is_some_and(asks))
                })
                .into_iter()
                .collect();
        }
        _ => return Vec::new(),
    };
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

/// The statements and comments of a Go block.
fn items(block: Node) -> Vec<Node> {
    named_children(block)
        .into_iter()
        .flat_map(|n| match n.kind() {
            "statement_list" => named_children(n),
            _ => vec![n],
        })
        .collect()
}

/// A statement of the one shape its language allows.
struct Statement<'a> {
    callee: &'a str,
    /// The first argument, without its quotes.
    key: &'a str,
    /// The other strings it passes, as written.
    strings: Vec<&'a str>,
    /// The paths (`a.b.c`) that a Go condition reads.
    reads: Vec<Vec<&'a str>>,
    /// Every name and property it uses.
    words: HashSet<&'a str>,
    /// Texts that tell it from others, each in all its spellings.
    marks: Vec<Vec<String>>,
}

impl<'a> Statement<'a> {
    /// Whether a string that `self` passes, or a part of it, is a name that
    /// `other` uses, or the key of `self` is in another string of `other`.
    fn names_part_of(&self, other: &Self) -> bool {
        let used: HashSet<String> = other
            .words
            .iter()
            .flat_map(|w| [Some(*w), question(w)])
            .flatten()
            .map(squash)
            .collect();
        let passed: HashSet<String> = other.strings.iter().flat_map(|s| spellings(s)).collect();
        let key = spellings(self.key);
        key.iter().any(|k| used.contains(k) || passed.contains(k))
            || self
                .strings
                .iter()
                .any(|s| spellings(s).iter().any(|k| used.contains(k)))
    }

    fn read(version: &Version<'a>, node: Node<'a>) -> Option<Self> {
        let found = match version.lang {
            Language::Go => Self::go(version, node),
            _ => Self::python(version, node),
        }?;
        let callee = found.callee.to_lowercase();
        (!LEAVES.iter().any(|l| callee.contains(l))).then_some(found)
    }

    /// `if condition { callee("literal", …) }`
    fn go(version: &Version<'a>, node: Node<'a>) -> Option<Self> {
        let field = |name| node.child_by_field_name(name);
        // An initializer, an `else` or a comment is one more child.
        if node.kind() != "if_statement" || named_children(node).len() != 2 {
            return None;
        }
        let (condition, body) = (field("condition")?, field("consequence")?);
        let mut reads = Vec::new();
        condition_reads(version, condition, &mut reads)?;
        let [only] = items(body)[..] else {
            return None;
        };
        let [call] = named_children(only)[..] else {
            return None;
        };
        if only.kind() != "expression_statement" || call.kind() != "call_expression" {
            return None;
        }
        let (callee, arguments) = call_parts(version, call)?;
        let literal = |n: &Node| {
            matches!(
                n.kind(),
                "interpreted_string_literal"
                    | "raw_string_literal"
                    | "int_literal"
                    | "float_literal"
                    | "rune_literal"
                    | "true"
                    | "false"
                    | "nil"
            )
        };
        if !arguments.iter().all(literal) || reads.is_empty() {
            return None;
        }
        let (first, others) = arguments.split_first()?;
        let mut strings = Vec::new();
        for other in others {
            if other.kind().ends_with("string_literal") {
                strings.push(plain_string(version.src(*other)?)?);
            }
        }
        let used = words(version.src(condition)?).chain([callee]).collect();
        Some(Self {
            callee,
            key: plain_key(version.src(*first)?)?,
            strings,
            reads,
            words: used,
            marks: [condition, call]
                .iter()
                .map(|n| Some(vec![version.src(*n)?.to_owned()]))
                .collect::<Option<_>>()?,
        })
    }

    /// `callee("key", option=value, …)`
    fn python(version: &Version<'a>, node: Node<'a>) -> Option<Self> {
        let [call] = named_children(node)[..] else {
            return None;
        };
        if node.kind() != "expression_statement" || call.kind() != "call" {
            return None;
        }
        let (callee, arguments) = call_parts(version, call)?;
        let (first, options) = arguments.split_first()?;
        let key = plain_key(version.src(*first)?)?;
        let mut strings = Vec::new();
        let mut used = HashSet::from([callee]);
        for option in options {
            let [_, value] = named_children(*option)[..] else {
                return None;
            };
            if option.kind() != "keyword_argument" {
                return None;
            }
            python_value(version, value, &mut used, &mut strings)?;
        }
        (!options.is_empty()).then(|| Self {
            callee,
            key,
            strings,
            reads: Vec::new(),
            words: used,
            marks: vec![vec![format!("\"{key}\""), format!("'{key}'")]],
        })
    }
}

/// The plain name that `call` calls, and its arguments.
fn call_parts<'a>(version: &Version<'a>, call: Node<'a>) -> Option<(&'a str, Vec<Node<'a>>)> {
    let callee = call.child_by_field_name("function")?;
    let arguments = call.child_by_field_name("arguments")?;
    // `f[T](…)` has type arguments; `f(x for x in y)` has no list.
    if callee.kind() != "identifier"
        || arguments.kind() != "argument_list"
        || named_children(call).len() != 2
    {
        return None;
    }
    Some((version.src(callee)?, named_children(arguments)))
}

/// The value of a key that has one spelling only besides its quotes. Not a
/// number (`1` is `0x1`), an escape, a route or another pattern, which could
/// be or match the other's key.
fn plain_key(literal: &str) -> Option<&str> {
    let key = ['"', '\'', '`']
        .iter()
        .find_map(|q| literal.strip_prefix(*q)?.strip_suffix(*q))?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    (key.chars().all(plain) && !squash(key).is_empty()).then_some(key)
}

/// A string literal without escapes, which could hide a name.
fn plain_string(literal: &str) -> Option<&str> {
    (!literal.contains('\\')).then_some(literal)
}

/// `text` as it is compared with other names: `daily-limit`, `DAILY_LIMIT`
/// and `DailyLimit` are one.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Every name that a string can stand for: each run of its parts, squashed
/// (`log.max-size`: `log`, `logmax`, `logmaxsize`, `max`, …).
fn spellings(text: &str) -> HashSet<String> {
    let parts: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(squash)
        .collect();
    let mut out = HashSet::new();
    for from in 0..parts.len() {
        let mut name = String::new();
        for part in parts.iter().skip(from) {
            name.push_str(part);
            out.insert(name.clone());
        }
    }
    out
}

/// What a method that only asks something asks, by its name (`IsUnknown`).
fn question(method: &str) -> Option<&str> {
    ["Is", "Has"].iter().find_map(|p| {
        let rest = method.strip_prefix(p)?;
        rest.starts_with(|c: char| c.is_ascii_uppercase())
            .then_some(rest)
    })
}

/// Whether a method only asks something.
fn asks(method: &str) -> bool {
    question(method).is_some()
}

/// Collect the paths a Go condition reads; `None` when it may do more.
fn condition_reads<'a>(
    version: &Version<'a>,
    node: Node<'a>,
    out: &mut Vec<Vec<&'a str>>,
) -> Option<()> {
    match node.kind() {
        "true" | "false" | "nil" | "int_literal" | "interpreted_string_literal" => {}
        "identifier" | "selector_expression" => out.push(path(version, node)?),
        "parenthesized_expression" | "unary_expression" | "binary_expression" => {
            if let Some(operator) = node.child_by_field_name("operator") {
                if !["!", "==", "!=", "&&", "||"].contains(&operator.kind()) {
                    return None;
                }
            }
            for child in named_children(node) {
                condition_reads(version, child, out)?;
            }
        }
        "call_expression" => {
            let called = node.child_by_field_name("function")?;
            let arguments = node.child_by_field_name("arguments")?;
            if called.kind() != "selector_expression"
                || !named_children(arguments).is_empty()
                || !asks(version.src(called.child_by_field_name("field")?)?)
            {
                return None;
            }
            out.push(path(version, called.child_by_field_name("operand")?)?);
        }
        _ => return None,
    }
    Some(())
}

/// The names of `a.b.c`.
fn path<'a>(version: &Version<'a>, mut node: Node<'a>) -> Option<Vec<&'a str>> {
    let mut out = Vec::new();
    while node.kind() == "selector_expression" {
        out.push(version.src(node.child_by_field_name("field")?)?);
        node = node.child_by_field_name("operand")?;
    }
    if node.kind() != "identifier" {
        return None;
    }
    out.push(version.src(node)?);
    out.reverse();
    Some(out)
}

/// Collect the names and strings a Python value uses; `None` unless it is a literal, a
/// path of names, some of these joined with `|`, or a list of literals.
fn python_value<'a>(
    version: &Version<'a>,
    node: Node<'a>,
    names: &mut HashSet<&'a str>,
    strings: &mut Vec<&'a str>,
) -> Option<()> {
    match node.kind() {
        "integer" | "float" | "true" | "false" | "none" => {}
        // Without a prefix: an f-string runs code.
        "string" => {
            let text = version.src(node)?;
            if !text.starts_with(['"', '\'']) {
                return None;
            }
            strings.push(plain_string(text)?);
        }
        "identifier" => {
            names.insert(version.src(node)?);
        }
        "attribute" => {
            names.insert(version.src(node.child_by_field_name("attribute")?)?);
            let object = node.child_by_field_name("object")?;
            if !matches!(object.kind(), "identifier" | "attribute") {
                return None;
            }
            python_value(version, object, names, strings)?;
        }
        "binary_operator" => {
            if node.child_by_field_name("operator")?.kind() != "|" {
                return None;
            }
            for child in named_children(node) {
                python_value(version, child, names, strings)?;
            }
        }
        "list" => {
            for item in named_children(node) {
                if matches!(
                    item.kind(),
                    "identifier" | "attribute" | "binary_operator" | "list"
                ) {
                    return None;
                }
                python_value(version, item, names, strings)?;
            }
        }
        _ => return None,
    }
    Some(())
}

/// Every word of `text`.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// Where each line of `text` starts, and where the last one ends.
fn line_starts(text: &str) -> Vec<usize> {
    let ends = text.match_indices('\n').map(|(at, _)| at + 1);
    std::iter::once(0).chain(ends).collect()
}
