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
//! - **The function called.** It is defined exactly once, in this file: a Go
//!   function or local closure, or a Python module-level `def`. Its body, and
//!   every function of this file that the body names, must not raise, call
//!   anything with a part in [`LEAVES`] (`must`, `throw`) or so much as
//!   mention a name that one of the statements uses, as it may write to it.
//!   A variable, field or parameter default that it names is followed to
//!   every value this file gives it (`hook = bump`, `hooks.append(bump)`,
//!   `&level`), and a variable that it calls must hold a closure written
//!   here. A Python function may
//!   also come from one module-level `from … import`, whose body is out of
//!   sight.
//! - **What they read.** An `Is…`/`Has…` method of a condition, or a Python
//!   property, that this file defines may only read: its body, and every
//!   function of this file that it calls, is held to the short list in
//!   [`only_reads`]. All names in it count as used by the statement.
//!   Not noticed, here and above: what code in another file does or assigns,
//!   a method or field that this file does not define, and a write through a
//!   pointer that a call returned or that came as a parameter.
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

use std::collections::{HashMap, HashSet};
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
        let mut x = Added::find(base, ours, new_ours, &hunks[0])?;
        let mut y = Added::find(base, theirs, new_theirs, &hunks[1])?;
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
        if a.callee != b.callee
            || a.callee != run.callee
            || squash(a.key) == squash(b.key)
            || result.tree.root_node().has_error()
        {
            return None;
        }
        // What a condition's method reads, its statement reads.
        let functions = Functions::of(result)?;
        for (s, at) in [(&mut x.statement, first), (&mut y.statement, second)] {
            let read = result.read_through(at, s.callee, &functions)?;
            s.words.extend(read);
        }

        let (a, b) = (&x.statement, &y.statement);
        if a.names_part_of(b) || b.names_part_of(a) {
            return None;
        }
        let used = a.words.union(&b.words).copied().collect();
        result.callee_is_harmless(a.callee, self.at, &used, &functions)?;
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

impl<'a> Version<'a> {
    /// `Some` when the function that a statement at `at` calls as `name` comes
    /// back and changes nothing in `used`, as far as this file shows.
    fn callee_is_harmless(
        &self,
        name: &str,
        at: usize,
        used: &HashSet<&str>,
        functions: &Functions<'a>,
    ) -> Option<()> {
        // An imported function has no body here.
        let Some(body) = self.definition(name, at)? else {
            return Some(());
        };
        let mut seen = HashSet::from([body.id()]);
        let mut work = Vec::new();
        self.scan(body, true, used, functions, &mut work)?;
        while let Some(value) = work.pop() {
            match value {
                Value::Body(code) if seen.insert(code.id()) => {
                    self.scan(code, false, used, functions, &mut work)?;
                }
                Value::Is(code) if seen.insert(code.id()) => {
                    self.held(code, used, functions, &mut work)?;
                }
                _ => {}
            }
        }
        Some(())
    }

    /// The names that code of this file reads before `statement` calls
    /// `callee`. `None` when that code may do more than read.
    fn read_through(
        &self,
        statement: Node<'a>,
        callee: &str,
        functions: &Functions<'a>,
    ) -> Option<HashSet<&'a str>> {
        let mut out = HashSet::new();
        let mut seen = HashSet::new();
        let mut work = Vec::new();
        let mut nodes = vec![statement];
        while let Some(node) = nodes.pop() {
            let name = matches!(node.kind(), "identifier" | "field_identifier");
            if name && self.src(node)? != callee {
                work.extend(functions.mentioned(self, node)?);
            }
            nodes.extend(named_children(node));
        }
        while let Some(value) = work.pop() {
            let code = match value {
                Value::Body(code) | Value::Is(code) if seen.insert(code.id()) => code,
                _ => continue,
            };
            let mut found = Vec::new();
            if matches!(value, Value::Body(_)) {
                only_reads(self, code, functions, &mut found)?;
            } else {
                self.stands_for(code, &mut found, &mut work)?;
            }
            for name in found {
                out.insert(self.src(name)?);
                work.extend(functions.mentioned(self, name)?);
            }
        }
        Some(out)
    }

    /// The names that the value `code` of a variable is another name for
    /// (`&level`, `other`), and the closures in it.
    fn stands_for(
        &self,
        code: Node<'a>,
        names: &mut Vec<Node<'a>>,
        closures: &mut Vec<Value<'a>>,
    ) -> Option<()> {
        let mut nodes = vec![(code, true)];
        while let Some((node, whole)) = nodes.pop() {
            match node.kind() {
                "func_literal" | "lambda" => {
                    closures.push(Value::Body(node.child_by_field_name("body")?));
                }
                "identifier" if whole => names.push(node),
                "selector_expression" if whole => names.push(node.child_by_field_name("field")?),
                "attribute" if whole => names.push(node.child_by_field_name("attribute")?),
                kind => {
                    let address =
                        kind == "unary_expression" && self.src(node)?.starts_with(['&', '*']);
                    let same = matches!(kind, "expression_list" | "parenthesized_expression");
                    let whole = address || (whole && same);
                    nodes.extend(named_children(node).into_iter().map(|n| (n, whole)));
                }
            }
        }
        Some(())
    }

    /// The body of the one function `name` can be at `at`; `Some(None)` when
    /// it is imported (Python). Every mention of the name besides a call of it
    /// counts as a definition, so a name bound or written twice has none.
    fn definition(&self, name: &str, at: usize) -> Option<Option<Node<'a>>> {
        let mut found = None;
        let mut work = vec![self.tree.root_node()];
        while let Some(node) = work.pop() {
            match node.kind() {
                "wildcard_import" => return None,
                "identifier" if self.src(node)? == name => {
                    let parent = node.parent()?;
                    let is = |field| parent.child_by_field_name(field) == Some(node);
                    let other = match parent.kind() {
                        "call_expression" | "call" => is("function"),
                        "attribute" => is("attribute"),
                        _ => false,
                    };
                    if !other && found.replace(node).is_some() {
                        return None;
                    }
                }
                _ => work.extend(named_children(node)),
            }
        }
        let found = found?;
        match self.lang {
            Language::Go => go_body(found, at).map(Some),
            _ => python_body(found),
        }
    }

    /// `None` when a variable with the value `code` may be another name for
    /// one in `used`. Adds the functions and variables it can hold to `work`,
    /// not what it is computed from.
    fn held(
        &self,
        code: Node<'a>,
        used: &HashSet<&str>,
        functions: &Functions<'a>,
        work: &mut Vec<Value<'a>>,
    ) -> Option<()> {
        let mentions = |n| Some(words(self.src(n)?).any(|w| used.contains(w)));
        // With whether the value itself is held, or only passed to a call,
        // which keeps a function or an address but mostly reads the rest.
        let mut nodes = vec![(code, true)];
        while let Some((node, whole)) = nodes.pop() {
            let field = |name| node.child_by_field_name(name);
            match node.kind() {
                "func_literal" | "lambda" => work.push(Value::Body(field("body")?)),
                "identifier" => {
                    if whole && mentions(node)? {
                        return None;
                    }
                    work.extend(functions.mentioned(self, node)?);
                }
                "selector_expression" | "attribute" => {
                    let member = field("field").or_else(|| field("attribute"))?;
                    let package = field("operand")
                        .and_then(|o| self.src(o))
                        .is_some_and(|o| functions.packages.contains(o));
                    if whole && mentions(if package { member } else { node })? {
                        return None;
                    }
                    work.extend(functions.mentioned(self, member)?);
                }
                "unary_expression" => {
                    if self.src(node)?.starts_with(['&', '*']) {
                        nodes.push((field("operand")?, true));
                    }
                }
                "call_expression" | "call" => {
                    let called = field("function")?;
                    let name = called
                        .child_by_field_name("field")
                        .or_else(|| called.child_by_field_name("attribute"))
                        .unwrap_or(called);
                    for value in functions.mentioned(self, name)? {
                        match value {
                            Value::Body(body) if body.kind() != "class_definition" => {
                                work.extend(returned(body).into_iter().map(Value::Is));
                            }
                            value => work.push(value),
                        }
                    }
                    let on = called
                        .child_by_field_name("operand")
                        .or_else(|| called.child_by_field_name("object"));
                    nodes.extend(on.map(|n| (n, false)));
                    let append = self.src(called)? == "append";
                    let arguments = field("arguments").into_iter().flat_map(named_children);
                    nodes.extend(arguments.map(|n| (n, append)));
                }
                "keyed_element" | "pair" | "keyword_argument" => {
                    nodes.push((field("value")?, whole));
                }
                // A declaration without a value, and what is a new value.
                "var_spec" | "binary_expression" | "comparison_operator" | "not_operator" => {}
                _ => nodes.extend(named_children(node).into_iter().map(|n| (n, whole))),
            }
        }
        Some(())
    }

    /// `None` when `code` may leave or mentions a name in `used`. Adds what
    /// this file says of the names in it to `work`. `direct`: it is the
    /// function the statements call, not a helper of it.
    fn scan(
        &self,
        code: Node<'a>,
        direct: bool,
        used: &HashSet<&str>,
        functions: &Functions<'a>,
        work: &mut Vec<Value<'a>>,
    ) -> Option<()> {
        let mentions = |n| Some(words(self.src(n)?).any(|w| used.contains(w)));
        // `core` in `core.Max(a, b)` is no variable that a helper can change.
        let package = |n: Node| {
            !direct
                && matches!(n.kind(), "identifier" | "package_identifier")
                && self.src(n).is_some_and(|s| functions.packages.contains(s))
        };
        let mut nodes = vec![code];
        while let Some(node) = nodes.pop() {
            match node.kind() {
                "raise_statement" | "assert_statement" => return None,
                "comment" | "nil" | "none" | "true" | "false" | "int_literal" | "float_literal"
                | "integer" | "float" => continue,
                "call_expression" | "call" => {
                    let mut called = node.child_by_field_name("function")?;
                    let text = self.src(called)?.to_lowercase();
                    if LEAVES.iter().any(|l| text.contains(l)) {
                        return None;
                    }
                    while called.kind() == "parenthesized_expression" {
                        called = called.named_child(0)?;
                    }
                    let name = match called.kind() {
                        "identifier" => called,
                        "selector_expression" => called.child_by_field_name("field")?,
                        "attribute" => called.child_by_field_name("attribute")?,
                        "func_literal" => {
                            nodes.extend(named_children(node));
                            continue;
                        }
                        // `handlers[name](value)` can be any function.
                        _ => return None,
                    };
                    // So can `hook(value)`, unless `hook` is a closure. The
                    // name of a field may be that of a method elsewhere, so
                    // there only the values that this file shows count.
                    let known = |v: &Value| !matches!(v, Value::Is(n) if !has_closure(*n));
                    if called.kind() == "identifier"
                        && !functions.mentioned(self, name)?.iter().all(known)
                    {
                        return None;
                    }
                }
                // `handlers[name](value)` with one argument is read as a
                // conversion to the generic type `handlers[name]`.
                "type_conversion_expression"
                    if node.child_by_field_name("type").is_some_and(|t| {
                        matches!(t.kind(), "generic_type" | "parenthesized_type")
                    }) =>
                {
                    return None;
                }
                "selector_expression" if package(node.child_by_field_name("operand")?) => {
                    if mentions(node.child_by_field_name("field")?)? {
                        return None;
                    }
                    continue;
                }
                "package_identifier" if package(node) => continue,
                _ => {}
            }
            let children = named_children(node);
            if (children.is_empty() || node.kind() == "string_content") && mentions(node)? {
                return None;
            }
            if children.is_empty() {
                work.extend(functions.mentioned(self, node)?);
            }
            nodes.extend(children);
        }
        Some(())
    }
}

/// `None` unless `code`, a body that a condition runs, is made only of
/// `return`, `if`, new local variables, comparisons and calls that ask
/// (`len`, `x.IsOpen()`, a function of this file, whose body the caller
/// checks too). An allowlist. Collects the names in it.
fn only_reads<'a>(
    version: &Version<'a>,
    code: Node<'a>,
    functions: &Functions<'a>,
    names: &mut Vec<Node<'a>>,
) -> Option<()> {
    let mut work = vec![code];
    while let Some(node) = work.pop() {
        match node.kind() {
            "comment" => continue,
            "identifier" | "field_identifier" => names.push(node),
            "block"
            | "statement_list"
            | "return_statement"
            | "expression_list"
            | "if_statement"
            | "elif_clause"
            | "else_clause"
            | "short_var_declaration"
            | "parenthesized_expression"
            | "selector_expression"
            | "attribute"
            | "argument_list"
            | "comparison_operator"
            | "boolean_operator"
            | "not_operator"
            | "true"
            | "false"
            | "nil"
            | "none"
            | "int_literal"
            | "integer"
            | "float_literal"
            | "float"
            | "rune_literal"
            | "interpreted_string_literal"
            | "interpreted_string_literal_content"
            | "raw_string_literal"
            | "raw_string_literal_content" => {}
            // An f-string has another part.
            "string" | "string_start" | "string_content" | "string_end" => {}
            "unary_expression" | "binary_expression" => {
                let operator = node.child_by_field_name("operator")?.kind();
                let reads = ["!", "==", "!=", "&&", "||", "<", "<=", ">", ">=", "+", "-"];
                if !reads.contains(&operator) {
                    return None;
                }
            }
            "call_expression" | "call" => {
                let called = node.child_by_field_name("function")?;
                let name = match called.kind() {
                    "identifier" => called,
                    "selector_expression" => called.child_by_field_name("field")?,
                    "attribute" => called.child_by_field_name("attribute")?,
                    _ => return None,
                };
                let text = version.src(name)?;
                let values = functions.mentioned(version, name)?;
                let size = called.kind() == "identifier" && matches!(text, "len" | "cap");
                if values.is_empty() && size {
                    work.push(node.child_by_field_name("arguments")?);
                    continue;
                }
                let here = values.iter().all(|v| matches!(v, Value::Body(_)));
                if !here || (values.is_empty() && !asks(text)) {
                    return None;
                }
            }
            _ => return None,
        }
        work.extend(named_children(node));
    }
    Some(())
}

/// The body of the Go function or local closure whose name is `name`, when a
/// statement at `at` can call it.
fn go_body(name: Node, at: usize) -> Option<Node> {
    let parent = name.parent()?;
    if parent.kind() == "function_declaration" {
        return parent.child_by_field_name("body");
    }
    // `name := func() {…}` or `var name = func() {…}`
    let (declaration, value, block) = match parent.kind() {
        "expression_list" => {
            let whole = parent.parent()?;
            let left = whole.child_by_field_name("left") == Some(parent);
            if whole.kind() != "short_var_declaration" || !left || named_children(parent).len() != 1
            {
                return None;
            }
            (whole, whole.child_by_field_name("right")?, whole.parent()?)
        }
        "var_spec" => {
            let mut cursor = parent.walk();
            if parent.children_by_field_name("name", &mut cursor).count() != 1 {
                return None;
            }
            let mut whole = parent.parent()?;
            if whole.kind() == "var_spec_list" {
                whole = whole.parent()?;
            }
            (whole, parent.child_by_field_name("value")?, whole.parent()?)
        }
        _ => return None,
    };
    // Another file can assign to a variable of the package.
    let local = matches!(block.kind(), "block" | "statement_list");
    if !local || at < declaration.end_byte() || block.end_byte() < at {
        return None;
    }
    let [function] = named_children(value)[..] else {
        return None;
    };
    (function.kind() == "func_literal")
        .then(|| function.child_by_field_name("body"))
        .flatten()
}

/// The body of the module-level Python function whose name is `name`;
/// `Some(None)` when a module-level `from … import` binds it.
fn python_body(name: Node) -> Option<Option<Node>> {
    let parent = name.parent()?;
    let top = |n: Node| n.parent().is_some_and(|p| p.kind() == "module");
    if parent.kind() == "function_definition" {
        // A decorated one is not directly in the module.
        return top(parent).then(|| parent.child_by_field_name("body").map(Some))?;
    }
    let import = match parent.kind() {
        "aliased_import" if parent.child_by_field_name("alias") == Some(name) => parent,
        "dotted_name" if parent.named_child_count() == 1 => parent,
        _ => return None,
    };
    let statement = import.parent()?;
    let mut cursor = statement.walk();
    let bound = statement
        .children_by_field_name("name", &mut cursor)
        .any(|n| n == import);
    (statement.kind() == "import_from_statement" && bound && top(statement)).then_some(None)
}

/// What this file says a name stands for.
#[derive(Clone, Copy)]
enum Value<'a> {
    /// The code of a function, method or class.
    Body(Node<'a>),
    /// The value a variable, field or parameter gets, or the declaration of
    /// one without a value.
    Is(Node<'a>),
    /// A parameter: its callers say.
    Unknown,
}

/// One meaning of a name.
struct Binding<'a> {
    value: Value<'a>,
    /// Where it is given.
    at: usize,
    /// Where the name has it; `None` is the whole file.
    scope: Option<Range<usize>>,
    /// It is a field, so only the `b` of `a.b` can mean it.
    member: bool,
}

/// What a file defines that its functions may call or change.
struct Functions<'a> {
    names: HashMap<&'a str, Vec<Binding<'a>>>,
    /// The imported Go packages whose name stands for nothing else here.
    packages: HashSet<&'a str>,
}

impl<'a> Functions<'a> {
    fn of(version: &Version<'a>) -> Option<Self> {
        let mut names: HashMap<&str, Vec<Binding>> = HashMap::new();
        let mut packages = HashSet::new();
        let mut variables = HashSet::new();
        // Assignments to a plain name, whose scope is that of its declaration.
        let mut assigned = Vec::new();
        // What an object is given by `hooks.add(bump)` or `hooks.last = bump`.
        let mut passed = Vec::new();
        // The names of `global` and `nonlocal`.
        let mut outer = HashSet::new();
        let mut work = vec![version.tree.root_node()];
        while let Some(node) = work.pop() {
            let field = |name| node.child_by_field_name(name);
            let mut bind = |name, value, scope, member| {
                names.entry(name).or_default().push(Binding {
                    value,
                    at: node.start_byte(),
                    scope,
                    member,
                });
            };
            match node.kind() {
                "function_declaration" | "method_declaration" | "function_definition" => {
                    if let (Some(name), Some(body)) = (field("name"), field("body")) {
                        bind(version.src(name)?, Value::Body(body), None, false);
                    }
                }
                "class_definition" => {
                    bind(version.src(field("name")?)?, Value::Body(node), None, false);
                }
                "decorated_definition" => {
                    let name = field("definition")?.child_by_field_name("name")?;
                    for part in named_children(node) {
                        if part.kind() == "decorator" {
                            bind(version.src(name)?, Value::Body(part), None, false);
                        }
                    }
                }
                "parameter_declaration"
                | "variadic_parameter_declaration"
                | "default_parameter"
                | "typed_default_parameter"
                | "typed_parameter"
                | "parameters"
                | "lambda_parameters" => {
                    let value = field("value").map_or(Value::Unknown, Value::Is);
                    let mut cursor = node.walk();
                    let named: Vec<Node> = match node.kind() {
                        "typed_parameter" | "parameters" | "lambda_parameters" => {
                            named_children(node)
                        }
                        _ => node.children_by_field_name("name", &mut cursor).collect(),
                    };
                    let scope = parameter_scope(node);
                    for name in named.into_iter().filter(|n| n.kind() == "identifier") {
                        // The parameters of a type or a result have no body.
                        if let Some(scope) = &scope {
                            bind(version.src(name)?, value, Some(scope.clone()), false);
                        }
                    }
                }
                "import_spec" => {
                    let path = version.src(field("path")?)?;
                    let last = path.trim_matches(['"', '`']).rsplit('/').next()?;
                    packages.insert(match field("name") {
                        Some(alias) => version.src(alias)?,
                        None => last,
                    });
                    continue;
                }
                // The operand of `core.Max` is the package, unless `core` is
                // bound somewhere, which is an identifier outside of one.
                "selector_expression" => {
                    let operand = field("operand")?;
                    if operand.kind() != "identifier" {
                        work.push(operand);
                    }
                    continue;
                }
                "identifier" => {
                    variables.insert(version.src(node)?);
                    continue;
                }
                "global_statement" | "nonlocal_statement" => {
                    outer.extend(words(version.src(node)?));
                }
                _ => {}
            }
            passed.extend(passed_to(version, node));
            if let Some((targets, value)) = given(node) {
                let closure = matches!(value, Value::Is(v) if has_closure(v));
                for target in targets {
                    let plain = named_children(target)
                        .iter()
                        .all(|n| n.kind() == "identifier");
                    if closure && !plain {
                        // `t.hook = func() {…}` may be called through `t` too.
                        for name in words(version.src(target)?) {
                            bind(name, value, None, false);
                        }
                    }
                    let mut work = vec![target];
                    while let Some(target) = work.pop() {
                        let field = |name| target.child_by_field_name(name);
                        match target.kind() {
                            "identifier" => {
                                let name = version.src(target)?;
                                match node.kind() {
                                    "keyed_element" => bind(name, value, None, true),
                                    "assignment_statement" => assigned.push((name, target, value)),
                                    _ if version.lang == Language::Python => {
                                        assigned.push((name, target, value));
                                    }
                                    _ => bind(name, value, enclosing(target, "block"), false),
                                }
                            }
                            // `x.hook = bump` and `hooks[0] = bump`
                            "selector_expression" => {
                                bind(version.src(field("field")?)?, value, None, true);
                            }
                            "attribute" => {
                                bind(version.src(field("attribute")?)?, value, None, true);
                            }
                            "index_expression" | "slice_expression" => {
                                work.push(field("operand")?);
                            }
                            "subscript" => work.push(field("value")?),
                            _ => work.extend(named_children(target)),
                        }
                    }
                }
            }
            work.extend(named_children(node));
        }
        packages.retain(|p| !variables.contains(p));
        // Only a function, a closure or an address counts, not other data.
        for (name, at, argument) in passed {
            if packages.contains(name) {
                continue;
            }
            let function = |b: &Binding| matches!(b.value, Value::Body(_));
            let known = names.get(version.src(argument)?);
            let plain = matches!(argument.kind(), "identifier" | "field_identifier");
            if !plain || known.is_some_and(|all| all.iter().any(function)) {
                assigned.push((name, at, Value::Is(argument)));
            }
        }
        for (name, at, value) in assigned {
            let member = is_member(at);
            let scope = if member {
                None
            } else if version.lang == Language::Python {
                enclosing(at, "function_definition").filter(|_| !outer.contains(name))
            } else {
                let at = at.start_byte();
                let all = names.get(name).into_iter().flatten();
                let scopes = all.filter_map(|b| b.scope.clone());
                scopes.filter(|s| s.contains(&at)).max_by_key(|s| s.len())
            };
            let at = at.start_byte();
            let binding = Binding {
                value,
                at,
                scope,
                member,
            };
            names.entry(name).or_default().push(binding);
        }
        Some(Self { names, packages })
    }

    /// What `name` can stand for at `at`, or as a field or method (`None`).
    fn named(&self, name: &str, at: Option<usize>) -> Vec<Value<'a>> {
        let all = || self.names.get(name).into_iter().flatten();
        let Some(at) = at else {
            let whole = all().filter(|b| b.scope.is_none());
            return whole.map(|b| b.value).collect();
        };
        let inside = |b: &&Binding| b.scope.as_ref().map_or(true, |s| s.contains(&at));
        let here = || all().filter(|b| !b.member).filter(inside);
        // A parameter hides what the name is outside of its function.
        let hidden = here()
            .filter(|b| matches!(b.value, Value::Unknown))
            .filter_map(|b| b.scope.as_ref())
            .min_by_key(|s| s.len());
        here()
            .filter(|b| hidden.map_or(true, |h| b.scope.as_ref() == Some(h) || h.contains(&b.at)))
            .map(|b| b.value)
            .collect()
    }

    /// What the name `node` can stand for where it is.
    fn mentioned(&self, version: &Version<'a>, node: Node) -> Option<Vec<Value<'a>>> {
        let at = (node.kind() == "identifier" && !is_member(node)).then(|| node.start_byte());
        Some(self.named(version.src(node)?, at))
    }
}

/// Whether `node` is `b` of `a.b`.
fn is_member(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        ["field", "attribute"]
            .iter()
            .any(|f| p.child_by_field_name(f) == Some(node))
    })
}

/// The name and place of `hooks` in `hooks.add(bump)` and `hooks.last = bump`,
/// with each name, closure and address that it is given there.
fn passed_to<'a>(version: &Version<'a>, node: Node<'a>) -> Vec<(&'a str, Node<'a>, Node<'a>)> {
    let field = |node: Node<'a>, names: [&str; 2]| {
        names.iter().find_map(|name| node.child_by_field_name(name))
    };
    let one = |name| node.child_by_field_name(name);
    let (members, given): (Vec<Node>, _) = match node.kind() {
        "call_expression" | "call" => (one("function").into_iter().collect(), one("arguments")),
        // Go has a list on the left.
        "assignment_statement" => (
            one("left").map_or_else(Vec::new, named_children),
            one("right"),
        ),
        "assignment" => (one("left").into_iter().collect(), one("right")),
        _ => return Vec::new(),
    };
    let mut targets = Vec::new();
    for member in members {
        let Some(mut on) = field(member, ["operand", "object"]) else {
            continue;
        };
        while let Some(member) = field(on, ["field", "attribute"]) {
            on = member;
        }
        if matches!(on.kind(), "identifier" | "field_identifier") {
            targets.extend(version.src(on).map(|name| (name, on)));
        }
    }
    let mut out = Vec::new();
    if targets.is_empty() {
        return out;
    }
    let mut work: Vec<Node> = given.into_iter().collect();
    while let Some(node) = work.pop() {
        let address = node.kind() == "unary_expression"
            && version.src(node).is_some_and(|s| s.starts_with('&'));
        let leaf = matches!(
            node.kind(),
            "identifier" | "field_identifier" | "func_literal" | "lambda"
        );
        if leaf || address {
            out.extend(targets.iter().map(|(name, at)| (*name, *at, node)));
        } else {
            work.extend(named_children(node));
        }
    }
    out
}

/// The variables and fields that `node` gives a value, with that value.
fn given(node: Node) -> Option<(Vec<Node>, Value)> {
    let field = |name| node.child_by_field_name(name);
    let (targets, value) = match node.kind() {
        "short_var_declaration"
        | "assignment_statement"
        | "range_clause"
        | "receive_statement"
        | "assignment"
        | "augmented_assignment"
        | "for_statement"
        | "for_in_clause" => (vec![field("left")?], field("right")),
        "type_switch_statement" => (vec![field("alias")?], field("value")),
        "var_spec" => {
            let mut cursor = node.walk();
            let names = node.children_by_field_name("name", &mut cursor).collect();
            (names, field("value"))
        }
        "keyed_element" => (vec![field("key")?], field("value")),
        "named_expression" => (vec![field("name")?], field("value")),
        "as_pattern" => (vec![field("alias")?], node.named_child(0)),
        _ => return None,
    };
    Some((targets, Value::Is(value.unwrap_or(node))))
}

/// The body of the function that `node`, one of its parameters, is of.
fn parameter_scope(node: Node) -> Option<Range<usize>> {
    let mut list = node;
    while !matches!(
        list.kind(),
        "parameter_list" | "parameters" | "lambda_parameters"
    ) {
        list = list.parent()?;
    }
    let body = list.parent()?.child_by_field_name("body")?;
    Some(body.byte_range())
}

/// The innermost node of this kind around `node`; `None` outside of any.
fn enclosing(node: Node, kind: &str) -> Option<Range<usize>> {
    let mut node = node;
    while node.kind() != kind {
        node = node.parent()?;
    }
    Some(node.byte_range())
}

/// What the function with this `body` returns.
fn returned(body: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut work = vec![body];
    while let Some(node) = work.pop() {
        match node.kind() {
            "return_statement" => out.extend(named_children(node)),
            "func_literal" | "lambda" | "function_definition" | "class_definition" => {}
            _ => work.extend(named_children(node)),
        }
    }
    out
}

/// Whether there is a closure in `code`.
fn has_closure(code: Node) -> bool {
    let mut work = vec![code];
    while let Some(node) = work.pop() {
        if matches!(node.kind(), "func_literal" | "lambda") {
            return true;
        }
        work.extend(named_children(node));
    }
    false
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
