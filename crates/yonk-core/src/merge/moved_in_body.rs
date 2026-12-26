//! A statement one side moved inside a Python function, while the other side
//! changed it, added a call next to it or added a condition to an `if` that
//! the move passed (bead yonk-cw5k9.45):
//!
//! ```py
//! try:                              try:
//!     client.open()                     client.open()
//!     client.check()   # theirs     finally:              # ours
//!     client.close()                    client.close()
//! ```
//!
//! The rule undoes the move, merges, and does the move again: the moved
//! statement goes back to its old place in the mover's text, a [`PLACEHOLDER`]
//! stands at the new one, and a clean line merge of that with the other side
//! gets the statement (or the other side's edit of it) at the placeholder.
//!
//! What makes that safe, each part a reason to leave the conflict:
//!
//! - exactly one statement moved, over both sides ([`moves`]): it and the
//!   statement before it are there once, unchanged, and it stayed in the same
//!   function and the same loops. With that move undone, no line may still be
//!   gone in one place and there in another ([`may_move`]);
//! - the other side only did one thing where it was ([`Beside`]), and if that
//!   was a change, the old statement and other calls like it aren't elsewhere
//!   in its edits ([`moved_too`]): it may have moved the statement as well;
//! - the other side's edits share no names with the moved statement where it
//!   passed them, and never one that is bound on the way ([`independent`]). The
//!   one exception is an imported name in an `except` line ([`is_caught`]);
//! - sharing no names proves little: `writer` may write to the `f` that new
//!   code closes, and any call may exit. So the statement only passes edits
//!   that can't matter to it ([`harmless`]): comments, a new `except` that sets
//!   a constant, and a condition added to an `if`. An edit in a nested function
//!   counts as passed wherever it is, as code on the way may call it;
//! - a condition the statement passed only reads parameters that nothing may
//!   have tied to a name in the statement ([`Grown::asks_apart`]): no
//!   assignment, no nested function that uses both, and no call that may run
//!   before the `if` ([`may_run_before`]);
//! - every line the mover added, the moved statement too, is in the same blocks
//!   in the result as in the mover's text ([`same_blocks`]): code never goes
//!   into a block whose header the other side changed. The one exception is the
//!   next one;
//! - an `if` only gets the other side's new condition when the mover's new code
//!   in its body is new: nothing was taken from outside that `if`, and no line
//!   of base outside it is copied in ([`only_new_code`]);
//! - every line of the result is there as often as the two sides say
//!   ([`conserved`]).

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::line_merge;
use crate::line;
use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};

/// Stands where the moved statement goes. Never in a result.
const PLACEHOLDER: &str = "__yonk_moved__()";
const PLACEHOLDER_NAME: &str = "__yonk_moved__";

/// Code that can leave the function or the loop.
const JUMPS: &[&str] = &[
    "return_statement",
    "raise_statement",
    "break_statement",
    "continue_statement",
    "yield",
    "assert_statement",
];

/// Statements that can be the moved one.
const MOVABLE: &[&str] = &[
    "expression_statement",
    "with_statement",
    "if_statement",
    "for_statement",
    "while_statement",
    "try_statement",
];

type Rows = Range<usize>;
type Hunks = Vec<(Rows, Rows)>;
type Names<'a> = HashSet<&'a str>;

/// Merge `texts` (base, ours, theirs) of one unit whose line merge conflicts.
/// `files` are the versions of the whole file. Any doubt is `None`.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Python
        || !matches!(kind, EntityKind::Function | EntityKind::Method)
        || files
            .iter()
            .any(|f| f.contains('\r') || f.contains(PLACEHOLDER_NAME))
    {
        return None;
    }
    let [b, o, t] = texts;
    if ![o, t].iter().any(|side| may_move(b, side, opts)) {
        return None; // save the parse
    }
    let base = Version::parse(files[0], only(files[0], b)?)?;
    let ours = Version::parse(files[1], only(files[1], o)?)?;
    let theirs = Version::parse(files[2], only(files[2], t)?)?;

    let (by_ours, by_theirs) = (moves(&base, &ours), moves(&base, &theirs));
    let (moved, mover, other) = match (by_ours.as_slice(), by_theirs.as_slice()) {
        ([one], []) => (one, &ours, &theirs),
        ([], [one]) => (one, &theirs, &ours),
        _ => return None,
    };
    if !movable(&base, moved) || !movable_to(mover, moved) {
        return None;
    }
    let beside = beside(&base, other, moved)?;

    let undone_unit = undo(&base, mover, moved)?;
    // `moves` can't see a statement whose neighbour changed too.
    if may_move(b, &undone_unit, opts) {
        return None;
    }
    let undone_file = mover.with_unit(&undone_unit)?;
    let start = mover.unit.start;
    let undone = Version::parse(&undone_file, start..start + undone_unit.len())?;
    let edits = Edits {
        other: line::diff_ranges(b, other.unit_text()?, opts.diff_algorithm),
        mover: line::diff_ranges(b, &undone_unit, opts.diff_algorithm),
    };
    if !independent(&base, &undone, other, moved, &beside, &edits) {
        return None;
    }

    let plain = line_merge(b, &undone_unit, other.unit_text()?, opts);
    let merged = if plain.is_clean() {
        same_blocks(&base, &undone, other, &edits, &plain.text)?.then_some(plain.text)?
    } else {
        with_condition(&base, &undone, other, &edits, opts)?
    };
    let edited = match &beside {
        Beside::Edited(edit) => (other, edit),
        Beside::Added | Beside::Nothing => (&base, &moved.old),
    };
    let out = redo(&merged, moved, edited)?;

    // The two sides and the result have to be code, with every line there as
    // often as both sides' edits say.
    parse_with_tree(lang, &mover.with_unit(&out)?).ok()?;
    let (from, statement) = edited;
    let again = from.lines.get(statement.rows.clone())?;
    let lines: Vec<&str> = out.split_inclusive('\n').collect();
    (count(&lines, again) == 1
        && !out.contains(PLACEHOLDER_NAME)
        && conserved([b, mover.unit_text()?, other.unit_text()?], &out))
    .then_some(out)
}

/// Whether some line of `side` was removed in one place and added in another,
/// as every move does.
fn may_move(base: &str, side: &str, opts: &line::MergeOptions) -> bool {
    let (old, new): (Vec<&str>, Vec<&str>) = (base.lines().collect(), side.lines().collect());
    let hunks = line::diff_ranges(base, side, opts.diff_algorithm);
    let gone: HashSet<&str> = hunks
        .iter()
        .filter_map(|(a, _)| old.get(a.clone()))
        .flatten()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    hunks
        .iter()
        .filter_map(|(_, b)| new.get(b.clone()))
        .flatten()
        .any(|l| gone.contains(l.trim()))
}

/// One version of the file, and where the unit is in it. Rows are counted from
/// the unit's first line.
struct Version<'a> {
    file: &'a str,
    unit: Range<usize>,
    first_row: usize,
    lines: Vec<&'a str>,
    tree: Tree,
}

/// A statement on lines of its own.
#[derive(Clone)]
struct Statement<'t> {
    node: Node<'t>,
    rows: Rows,
    column: usize,
    /// The text without the statement's own indentation.
    key: String,
}

/// The one statement a side moved.
struct Move<'b, 'm> {
    /// The statement before it in base, and in the mover.
    before: Statement<'b>,
    before_new: Statement<'m>,
    old: Statement<'b>,
    new: Statement<'m>,
    /// The statement after it in base; `None` at the end of the block.
    after: Option<String>,
    down: bool,
}

/// What the other side did where the moved statement was.
enum Beside<'o> {
    Nothing,
    /// Added calls, on the side of the statement away from the move, so that
    /// everything stays in the order the other side has it.
    Added,
    /// Changed the statement.
    Edited(Statement<'o>),
}

/// The line diffs from base to the other side and to the mover's text with
/// the move undone.
struct Edits {
    other: Hunks,
    mover: Hunks,
}

impl<'a> Version<'a> {
    fn parse(file: &'a str, unit: Range<usize>) -> Option<Self> {
        let tree = parse_with_tree(Language::Python, file).ok()?.tree;
        Some(Version {
            file,
            first_row: file.get(..unit.start)?.matches('\n').count(),
            lines: file.get(unit.clone())?.split_inclusive('\n').collect(),
            unit,
            tree,
        })
    }

    fn unit_text(&self) -> Option<&'a str> {
        self.file.get(self.unit.clone())
    }

    /// The file with `unit` in place of this version's unit.
    fn with_unit(&self, unit: &str) -> Option<String> {
        let (head, tail) = (
            self.file.get(..self.unit.start)?,
            self.file.get(self.unit.end..)?,
        );
        Some([head, unit, tail].concat())
    }

    fn src(&self, node: Node) -> &'a str {
        self.file.get(node.byte_range()).unwrap_or_default()
    }

    /// The nodes that start in the unit, in order.
    fn nodes(&self) -> Vec<Node<'_>> {
        let mut found = Vec::new();
        let mut stack = vec![self.tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.end_byte() <= self.unit.start || node.start_byte() >= self.unit.end {
                continue;
            }
            if node.start_byte() >= self.unit.start {
                found.push(node);
            }
            stack.extend(named_children(node).into_iter().rev());
        }
        found
    }

    fn rows(&self, node: Node) -> Rows {
        let row = |r: usize| r.saturating_sub(self.first_row);
        row(node.start_position().row)..row(node.end_position().row) + 1
    }

    /// The lines `rows` of the unit.
    fn text(&self, rows: Rows) -> Option<&[&'a str]> {
        self.lines.get(rows)
    }

    /// `node` as a statement of a block, if it has its lines to itself and
    /// they end in a newline.
    fn statement<'t>(&self, node: Node<'t>) -> Option<Statement<'t>> {
        if node.parent()?.kind() != "block"
            || node.kind() == "comment"
            || node.start_byte() < self.unit.start
            || node.end_byte() > self.unit.end
        {
            return None;
        }
        let rows = self.rows(node);
        let column = node.start_position().column;
        let lines = self.text(rows.clone())?;
        let indent = lines.first()?.get(..column)?;
        if !indent.trim().is_empty() || !self.file.get(node.end_byte()..)?.starts_with('\n') {
            return None;
        }
        let mut key = String::with_capacity(node.byte_range().len() + 1);
        for line in lines {
            if line.trim().is_empty() {
                key.push('\n');
            } else {
                key.push_str(line.strip_prefix(indent)?);
            }
        }
        key.ends_with('\n').then_some(Statement {
            node,
            rows,
            column,
            key,
        })
    }

    fn statements(&self) -> Vec<Statement<'_>> {
        let nodes = self.nodes().into_iter();
        nodes.filter_map(|n| self.statement(n)).collect()
    }

    /// The names (attributes too) on the lines `rows`.
    fn names(&self, rows: &[Rows]) -> Names<'a> {
        let within = |n: &Node| {
            let row = self.rows(*n).start;
            rows.iter().any(|r| r.contains(&row))
        };
        let nodes = self.nodes().into_iter();
        nodes
            .filter(|n| is_name(*n) && within(n))
            .map(|n| self.src(n))
            .collect()
    }

    /// The names that code on the lines `rows` binds. Assigning to `a.b` or
    /// `a[b]` counts for each name in it.
    fn binds(&self, rows: &[Rows]) -> Names<'a> {
        let mut found = Names::new();
        for node in self.nodes() {
            let Some(target) = binding(node) else {
                continue;
            };
            let mut at = self.rows(node);
            if let Some(body) = node.child_by_field_name("body") {
                at.end = at.end.min(self.rows(body).start.max(at.start + 1));
            }
            if rows.iter().any(|r| overlap(r, &at)) {
                let names = descendants(target).into_iter();
                found.extend(
                    names
                        .filter(|n| n.kind() == "identifier")
                        .map(|n| self.src(n)),
                );
            }
        }
        found
    }

    /// The names the file's own imports bind.
    fn imports(&self) -> Names<'a> {
        let mut found = Names::new();
        for import in named_children(self.tree.root_node()) {
            if !matches!(import.kind(), "import_statement" | "import_from_statement") {
                continue;
            }
            let mut cursor = import.walk();
            for name in import.children_by_field_name("name", &mut cursor) {
                let bound = name.child_by_field_name("alias");
                let bound = bound.or_else(|| name.named_child(0));
                found.extend(bound.map(|n| self.src(n)));
            }
        }
        found
    }

    /// The module that each name comes from which an import anywhere in the
    /// file binds: `os` for `import os` and for `from os import chdir`.
    fn modules(&self) -> Vec<(&'a str, &'a str)> {
        let mut found = Vec::new();
        for import in descendants(self.tree.root_node()) {
            let from = match import.kind() {
                "import_statement" => None,
                "import_from_statement" => import.child_by_field_name("module_name"),
                _ => continue,
            };
            let mut cursor = import.walk();
            for name in import.children_by_field_name("name", &mut cursor) {
                let alias = name.child_by_field_name("alias");
                let path = name.child_by_field_name("name").unwrap_or(name);
                // `import a.b` binds `a`, `import a.b as c` binds `a.b`.
                let first = path.named_child(0).unwrap_or(path);
                let bound = alias.unwrap_or(first);
                let module = from.unwrap_or(if alias.is_some() { path } else { first });
                found.push((self.src(bound), self.src(module)));
            }
        }
        found
    }

    /// What is before the body of each statement and clause around `node`,
    /// innermost first.
    fn headers(&self, node: Node) -> Vec<(Node<'_>, &'a str)> {
        let mut headers = Vec::new();
        // From the root down, so that the nodes borrow from this tree.
        let mut at = self.tree.root_node();
        while at.id() != node.id() {
            let mut children = named_children(at).into_iter();
            let next = children
                .find(|c| c.start_byte() <= node.start_byte() && c.end_byte() >= node.end_byte());
            if !matches!(at.kind(), "block" | "module") {
                let body = named_children(at).into_iter().find(|n| n.kind() == "block");
                let header = match body {
                    Some(body) => self.file.get(at.start_byte()..body.start_byte()),
                    // A decorated definition: its first decorator.
                    None => self.src(at).lines().next(),
                };
                let header = header.unwrap_or_default();
                headers.push((at, header.trim_end()));
            }
            match next {
                Some(next) => at = next,
                None => break,
            }
        }
        headers.reverse();
        headers
    }

    fn header_texts(&self, node: Node) -> Vec<&'a str> {
        self.headers(node).into_iter().map(|(_, h)| h).collect()
    }

    /// The node at the start of each line of the unit that reads `line`.
    fn nodes_at(&self, line: &str) -> Vec<Node<'_>> {
        let root = self.tree.root_node();
        let mut found = Vec::new();
        let mut start = self.unit.start;
        for l in &self.lines {
            if l.trim() == line {
                let at = start + (l.len() - l.trim_start().len());
                found.extend(root.descendant_for_byte_range(at, at + 1));
            }
            start += l.len();
        }
        found
    }

    /// What decides when `node` runs: the headers of the blocks around it,
    /// and those of the clauses beside them that have a say (an `elif`
    /// or a `case` before it, the `except` lines of its `try`).
    fn runs_when(&self, node: Node) -> Vec<&'a str> {
        let header = |n: Node| {
            let body = named_children(n).into_iter().find(|c| c.kind() == "block");
            let end = body.map_or(n.end_byte(), |b| b.start_byte());
            let text = self.file.get(n.start_byte()..end);
            text.unwrap_or_default().trim_end()
        };
        let mut found = Vec::new();
        let mut at = node;
        while let Some(parent) = at.parent() {
            let is_except = |n: Node| n.kind().starts_with("except");
            let clauses = named_children(parent).into_iter();
            match (parent.kind(), at.kind()) {
                ("try_statement", kind) if kind == "block" || is_except(at) => {
                    found.extend(clauses.filter(|&n| is_except(n)).map(header));
                }
                ("if_statement", "elif_clause" | "else_clause") | ("block", "case_clause") => {
                    let before = clauses.filter(|n| {
                        n.end_byte() <= at.start_byte()
                            && matches!(n.kind(), "elif_clause" | "case_clause")
                    });
                    found.extend(before.map(header));
                }
                _ => {}
            }
            let has_body = named_children(parent).iter().any(|c| c.kind() == "block");
            // `beside` and `independent` compare functions and classes.
            if has_body
                && !matches!(
                    parent.kind(),
                    "block" | "function_definition" | "class_definition"
                )
            {
                found.push(header(parent));
            }
            at = parent;
        }
        found
    }

    /// The functions, classes and loops around `node`. `None` if one of them
    /// reads like another one in the unit.
    fn scope(&self, node: Node) -> Option<Vec<&'a str>> {
        let mut scope = Vec::new();
        for (at, header) in self.headers(node) {
            match at.kind() {
                "function_definition"
                | "class_definition"
                | "for_statement"
                | "while_statement" => {
                    // A class around a method is outside the unit.
                    let first = header.lines().next()?.trim_end();
                    if self.lines.iter().filter(|l| l.trim() == first).count() > 1 {
                        return None;
                    }
                    scope.push(header);
                }
                // The `else` of a loop runs once.
                "else_clause"
                    if at.parent().is_some_and(|p| {
                        matches!(p.kind(), "for_statement" | "while_statement")
                    }) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        Some(scope)
    }

    /// Whether `rows` are only comments and blank lines, or no lines at all.
    fn only_comments(&self, rows: &Rows) -> bool {
        let quiet = |l: &&str| l.trim().is_empty() || l.trim_start().starts_with('#');
        self.text(rows.clone())
            .is_some_and(|lines| lines.iter().all(quiet))
            // Such a line in a long string is text.
            && !self
                .nodes()
                .into_iter()
                .any(|n| n.kind() == "string" && overlap(&self.rows(n), rows))
    }

    /// The unit's own function, not one nested in it.
    fn own_function(&self) -> Option<Node<'_>> {
        let mut nodes = self.nodes().into_iter();
        nodes.find(|n| n.kind() == "function_definition")
    }

    /// The names of the parameters of the unit's own function.
    fn parameters(&self) -> Names<'a> {
        let nodes = self.nodes().into_iter();
        let list = nodes.filter(|n| n.kind() == "parameters").take(1);
        list.flat_map(named_children)
            .filter_map(|p| match p.kind() {
                "identifier" => Some(p),
                "typed_parameter" => p.named_child(0).filter(|n| n.kind() == "identifier"),
                _ => p.child_by_field_name("name"),
            })
            .map(|n| self.src(n))
            .collect()
    }

    /// Whether some of `rows` is in another function than the statement on the
    /// lines `at`, so that its place doesn't say when it runs.
    fn runs_elsewhere(&self, at: &Rows, rows: &Rows) -> bool {
        let around = |r: &Rows| r.start <= at.start && r.end >= at.end;
        let functions = self.nodes().into_iter().filter(|n| {
            matches!(
                n.kind(),
                "function_definition" | "class_definition" | "lambda"
            )
        });
        let (outer, others): (Vec<Rows>, Vec<Rows>) = functions
            .map(|n| self.rows(n))
            .partition(|r| around(r) && r != at);
        let innermost = outer.iter().max_by_key(|r| r.start);
        !rows.is_empty()
            && (others.iter().any(|r| overlap(r, rows))
                || innermost.map_or(true, |f| rows.start < f.start || rows.end > f.end))
    }

    /// Whether code that can leave the function or loop is on `rows`.
    fn jumps(&self, rows: &[Rows]) -> bool {
        self.nodes()
            .into_iter()
            .any(|n| JUMPS.contains(&n.kind()) && rows.iter().any(|r| overlap(r, &self.rows(n))))
    }
}

/// The statements `side` moved: there once in both versions, no longer right
/// after the statement they followed, which didn't change, and past at least
/// one other statement. What followed the statement in base now follows the one
/// before it, so the move is all that happened at the old place.
fn moves<'b, 'm>(base: &'b Version, side: &'m Version) -> Vec<Move<'b, 'm>> {
    let (old, new) = (base.statements(), side.statements());
    let (old_at, new_at) = (index(&old), index(&new));
    let find = |key: &str| match (old_at.get(key)?.as_slice(), new_at.get(key)?.as_slice()) {
        (&[i], &[j]) => Some((old.get(i)?, new.get(j)?)),
        _ => None,
    };
    let mut found = Vec::new();
    for was in &old {
        let Some((_, is)) = find(&was.key) else {
            continue;
        };
        let Some((before, before_new)) =
            neighbour(base, was.node, false).and_then(|before| find(&before.key))
        else {
            continue;
        };
        let next_to = neighbour(side, before_new.node, true);
        let after = neighbour(base, was.node, true);
        if next_to.as_ref().map(|s| &s.key) != after.as_ref().map(|s| &s.key) {
            continue; // also when it is where it was
        }
        // Past which statements did it go?
        let (mut down, mut up) = (false, false);
        for s in &old {
            let Some((_, s_new)) = find(&s.key) else {
                continue;
            };
            if overlap(&s.rows, &was.rows) || overlap(&s_new.rows, &is.rows) {
                continue; // around it, or in it
            }
            let (first, first_new) = (
                was.rows.start < s.rows.start,
                is.rows.start < s_new.rows.start,
            );
            down |= first && !first_new;
            up |= !first && first_new;
        }
        if !down && !up {
            continue;
        }
        if down && up {
            // Not a move this rule reads, but it is one: report it twice, so
            // that nothing is merged.
            found.push(a_move(before, before_new, was, is, &after, true));
        }
        found.push(a_move(before, before_new, was, is, &after, down));
    }
    found
}

fn a_move<'b, 'm>(
    before: &Statement<'b>,
    before_new: &Statement<'m>,
    old: &Statement<'b>,
    new: &Statement<'m>,
    after: &Option<Statement>,
    down: bool,
) -> Move<'b, 'm> {
    Move {
        before: before.clone(),
        before_new: before_new.clone(),
        old: old.clone(),
        new: new.clone(),
        after: after.as_ref().map(|s| s.key.clone()),
        down,
    }
}

/// The places of each statement text.
fn index<'s>(statements: &'s [Statement]) -> HashMap<&'s str, Vec<usize>> {
    let mut at: HashMap<&str, Vec<usize>> = HashMap::with_capacity(statements.len());
    for (i, s) in statements.iter().enumerate() {
        at.entry(&s.key).or_default().push(i);
    }
    at
}

/// The statement before or after `node` in its block, comments aside. One that
/// shares its lines has a key that no statement has.
fn neighbour<'t>(version: &Version, node: Node<'t>, after: bool) -> Option<Statement<'t>> {
    let step = |n: Node<'t>| {
        if after {
            n.next_named_sibling()
        } else {
            n.prev_named_sibling()
        }
    };
    let mut at = step(node)?;
    while at.kind() == "comment" {
        at = step(at)?;
    }
    let shares = || Statement {
        node: at,
        rows: version.rows(at),
        column: at.start_position().column,
        key: String::new(),
    };
    Some(version.statement(at).unwrap_or_else(shares))
}

/// Whether the statement is one this rule moves, judged by base.
fn movable(base: &Version, moved: &Move) -> bool {
    let node = moved.old.node;
    let does_something = match node.kind() {
        "expression_statement" => {
            node.named_child_count() == 1
                && node.named_child(0).is_some_and(|n| {
                    matches!(
                        n.kind(),
                        "call" | "await" | "assignment" | "augmented_assignment"
                    )
                })
        }
        kind => MOVABLE.contains(&kind),
    };
    let plain = descendants(node).into_iter().all(|n| {
        !JUMPS.contains(&n.kind())
            && n.kind() != "comment"
            && !(n.kind() == "string" && base.src(n).contains('\n'))
    });
    // Nothing but blank lines after the statement before it.
    let gap = base.text(moved.before.rows.end..moved.old.rows.start);
    does_something
        && plain
        && moved.after.as_deref() != Some("")
        && gap.is_some_and(|gap| gap.iter().all(|l| l.trim().is_empty()))
        && appears_once(base, &moved.old)
        && appears_once(base, &moved.before)
}

/// The same for its new place.
fn movable_to(mover: &Version, moved: &Move) -> bool {
    let above = moved.new.rows.start.checked_sub(1);
    let above = above.and_then(|row| mover.lines.get(row));
    above.is_some_and(|l| !l.trim_start().starts_with('#'))
        && appears_once(mover, &moved.new)
        && appears_once(mover, &moved.before_new)
}

/// What `other` did between the statement before the moved one and the one
/// after it.
fn beside<'o>(base: &Version, other: &'o Version, moved: &Move) -> Option<Beside<'o>> {
    let statements = other.statements();
    let mut same = statements.iter().filter(|s| s.key == moved.before.key);
    let before = same.next()?;
    if same.next().is_some()
        || !appears_once(other, before)
        || before.column != moved.before.column
        || moved.before_new.column != moved.before.column
        || other.header_texts(before.node) != base.header_texts(moved.before.node)
    {
        return None;
    }
    // Statements up to the next one of base, each with whether a comment is
    // above it.
    let mut found: Vec<(Statement, bool)> = Vec::new();
    let mut comments = Vec::new();
    let mut end = false;
    let mut at = before.node.next_named_sibling();
    while let Some(node) = at {
        if node.kind() == "comment" {
            comments.push(other.src(node));
        } else {
            let statement = other.statement(node)?;
            if moved.after.as_ref() == Some(&statement.key) {
                end = true;
                break;
            }
            found.push((statement, !comments.is_empty()));
            comments.clear();
        }
        at = node.next_named_sibling();
    }
    if end != moved.after.is_some() || comments != comments_after(base, moved.old.node) {
        return None;
    }
    // A comment at the end of a line would be the next statement's here.
    let mut nodes = other.nodes().into_iter();
    let region = before.rows.end - 1..found.last()?.0.rows.end;
    if nodes.any(|n| {
        let row = other.rows(n).start;
        n.kind() == "comment"
            && region.contains(&row)
            && other
                .lines
                .get(row)
                .map_or(true, |l| !l.trim_start().starts_with('#'))
    }) {
        return None;
    }

    if let [(only, false)] = found.as_slice() {
        if only.key == moved.old.key {
            return appears_once(other, only).then_some(Beside::Nothing);
        }
        return edit_of(base, other, moved, only).then(|| Beside::Edited(only.clone()));
    }
    let mut is_moved = found.iter().map(|(s, _)| s.key == moved.old.key);
    let place = is_moved.position(|same| same)?;
    let (statement, commented) = found.get(place)?;
    let want = if moved.down { found.len() - 1 } else { 0 };
    let calls = found
        .iter()
        .enumerate()
        .all(|(i, (s, _))| i == place || is_plain_call(s.node));
    (place == want && !commented && found.len() > 1 && calls && appears_once(other, statement))
        .then_some(Beside::Added)
}

/// The comments between `node` and the next statement of its block.
fn comments_after<'a>(version: &Version<'a>, node: Node) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut at = node.next_named_sibling();
    while let Some(comment) = at.filter(|n| n.kind() == "comment") {
        found.push(version.src(comment));
        at = comment.next_named_sibling();
    }
    found
}

/// Whether `node` is a call, awaited or not, that binds nothing.
fn is_plain_call(node: Node) -> bool {
    let shaped = node.kind() == "expression_statement"
        && node.named_child_count() == 1
        && node.named_child(0).is_some_and(|mut value| {
            if value.kind() == "await" {
                value = value.named_child(0).unwrap_or(value);
            }
            value.kind() == "call"
        });
    shaped
        && descendants(node).into_iter().all(|n| {
            !JUMPS.contains(&n.kind()) && !matches!(n.kind(), "named_expression" | "comment")
        })
}

/// Whether `new` is the moved statement with other values in it: a call of the
/// same function, or an assignment to the same target. A name it gained means
/// the same at the new place, because nothing in the function uses it.
fn edit_of(base: &Version, other: &Version, moved: &Move, new: &Statement) -> bool {
    let shape = |version: &Version, node: Node| -> Option<(Vec<&'static str>, String)> {
        if node.kind() != "expression_statement" || node.named_child_count() != 1 {
            return None;
        }
        let mut kinds = Vec::new();
        let mut value = node.named_child(0)?;
        let mut head = String::new();
        loop {
            kinds.push(value.kind());
            match value.kind() {
                "await" => value = value.named_child(0)?,
                "assignment" => {
                    let right = value.child_by_field_name("right")?;
                    head.push_str(version.file.get(value.start_byte()..right.start_byte())?);
                    value = right;
                }
                "call" => {
                    head.push_str(version.src(value.child_by_field_name("function")?));
                    return Some((kinds, head));
                }
                _ => return (kinds.len() > 1).then_some((kinds, head)),
            }
        }
    };
    let was = shape(base, moved.old.node);
    if was.is_none() || was != shape(other, new.node) {
        return false;
    }
    let calls = |node: Node| {
        let nodes = descendants(node).into_iter();
        nodes
            .filter(|n| matches!(n.kind(), "call" | "await"))
            .count()
    };
    let plain = descendants(new.node).into_iter().all(|n| {
        !JUMPS.contains(&n.kind())
            && !matches!(n.kind(), "named_expression" | "lambda" | "comment")
            && !(n.kind() == "string" && other.src(n).contains('\n'))
    });
    plain && calls(new.node) <= calls(moved.old.node) && appears_once(other, new)
}

/// The mover's unit with the statement back where it was, and the placeholder
/// where it is.
fn undo(base: &Version, mover: &Version, moved: &Move) -> Option<String> {
    let back = base.text(moved.before.rows.end..moved.old.rows.end)?;
    let indent = mover
        .lines
        .get(moved.new.rows.start)?
        .get(..moved.new.column)?;
    let mut out = String::with_capacity(mover.unit.len() + 64);
    for (row, line) in mover.lines.iter().enumerate() {
        if row == moved.new.rows.start {
            out.extend([indent, PLACEHOLDER, "\n"]);
        }
        if !moved.new.rows.contains(&row) {
            out.push_str(line);
        }
        if row + 1 == moved.before_new.rows.end {
            out.extend(back.iter().copied());
        }
    }
    Some(out)
}

/// Whether the other side's edits have nothing to do with the move, nor with
/// what else the mover changed.
fn independent(
    base: &Version,
    undone: &Version,
    other: &Version,
    moved: &Move,
    beside: &Beside,
    edits: &Edits,
) -> bool {
    // It has to be the same function and loops at both places. The statement
    // before it says so for the mover's and the other side's old place.
    let placeholder = undone
        .statements()
        .into_iter()
        .find(|s| s.key.trim_end() == PLACEHOLDER);
    let Some(placeholder) = placeholder else {
        return false;
    };
    let scope = base.scope(moved.old.node);
    if scope.is_none() || scope != undone.scope(placeholder.node) {
        return false;
    }
    let old = undone
        .statements()
        .into_iter()
        .find(|s| s.key == moved.before.key);
    if old.map_or(true, |s| {
        undone.header_texts(s.node) != base.header_texts(moved.before.node)
    }) {
        return false;
    }

    let was = &moved.old.rows;
    let edited = match beside {
        Beside::Edited(s) => Some(&s.rows),
        Beside::Added | Beside::Nothing => None,
    };
    let is_edit = |(a, b): &&(Rows, Rows)| {
        edited.is_some_and(|new| {
            a.start >= was.start && a.end <= was.end && b.start >= new.start && b.end <= new.end
        })
    };
    let split = |hunks: Vec<&(Rows, Rows)>| -> (Vec<Rows>, Vec<Rows>) {
        hunks.into_iter().cloned().unzip()
    };
    let all = split(edits.other.iter().collect());
    let rest = split(edits.other.iter().filter(|h| !is_edit(h)).collect());
    // Where the other side has the statement.
    let others = other.statements();
    let here = edited.or_else(|| {
        let same = others.iter().find(|s| s.key == moved.old.key);
        same.map(|s| &s.rows)
    });
    let Some(here) = here else {
        return false;
    };
    let passed: Vec<&(Rows, Rows)> = edits
        .other
        .iter()
        .filter(|h| !is_edit(h))
        .filter(|(a, b)| {
            let on_the_way = if moved.down {
                a.end > was.end || a.start >= was.end || b.end > here.end
            } else {
                a.start < moved.before.rows.end || b.start < here.start
            };
            on_the_way || base.runs_elsewhere(was, a) || other.runs_elsewhere(here, b)
        })
        .collect();
    if !passed
        .iter()
        .all(|(a, b)| harmless(base, undone, other, moved, a, b))
    {
        return false;
    }
    let passed = split(passed);
    let names = |(a, b): &(Vec<Rows>, Vec<Rows>)| -> Names {
        let mut names = base.names(a);
        names.extend(other.names(b));
        names
    };
    if edited.is_some() && moved_too(base, other, moved, &rest.1) {
        return false;
    }
    let binds = |(a, b): &(Vec<Rows>, Vec<Rows>)| -> Names {
        let mut names = base.binds(a);
        names.extend(other.binds(b));
        names
    };

    if base.jumps(&all.0) || other.jumps(&all.1) {
        return false;
    }
    let whole = |v: &Version| 0..v.lines.len();
    let mut bound_here = base.binds(&[whole(base)]);
    bound_here.extend(undone.binds(&[whole(undone)]));
    bound_here.extend(other.binds(&[whole(other)]));
    let (in_base, in_undone, in_other) = (base.imports(), undone.imports(), other.imports());
    let imported = |name: &str| {
        in_base.contains(name)
            && in_undone.contains(name)
            && in_other.contains(name)
            && !bound_here.contains(name)
    };

    let was = std::slice::from_ref(was);
    let mut own = base.names(was);
    if let Some(new) = edited {
        let new_names = other.names(std::slice::from_ref(new));
        // Where else is each name it gained?
        let mut elsewhere = body_names(base, None);
        elsewhere.extend(body_names(undone, None));
        elsewhere.extend(body_names(other, Some(new)));
        if new_names
            .iter()
            .any(|n| !own.contains(n) && elsewhere.contains(n) && !imported(n))
        {
            return false;
        }
        own.extend(new_names);
    }
    let own_binds = base.binds(was);

    let mover = split(edits.mover.iter().collect());
    let mut mover_binds = base.binds(&mover.0);
    mover_binds.extend(undone.binds(&mover.1));

    // Code on the way can change what an imported module does (`os.chdir`), by
    // whatever name it reaches the module. Only an `except` line just reads it.
    let modules: Vec<(&str, &str)> = [base, undone, other]
        .iter()
        .flat_map(|v| v.modules())
        .collect();
    let modules_of = |name: &str| {
        let name = name.to_owned();
        modules
            .iter()
            .filter(move |(bound, _)| *bound == name)
            .map(|(_, module)| *module)
    };
    let own_modules: Names = own.iter().flat_map(|n| modules_of(n)).collect();
    let apart = |version: &Version, rows: &[Rows]| {
        version.nodes().into_iter().all(|n| {
            let row = version.rows(n).start;
            if !is_name(n) || !rows.iter().any(|r| r.contains(&row)) {
                return true;
            }
            let name = version.src(n);
            if is_caught(n) {
                return !own.contains(name) || imported(name);
            }
            !own.contains(name)
                && !modules_of(name).any(|m| own_modules.iter().any(|o| same_module(m, o)))
        })
    };

    names(&rest).is_disjoint(&own_binds)
        && binds(&rest).is_disjoint(&own)
        && names(&all).is_disjoint(&mover_binds)
        && apart(base, &passed.0)
        && apart(other, &passed.1)
}

/// Whether the moved statement may pass the other side's edit `old` to `new`:
/// it runs the same before and after it, whatever the two reach by other names.
/// Only shapes that are known to be safe; no call is.
fn harmless(
    base: &Version,
    undone: &Version,
    other: &Version,
    moved: &Move,
    old: &Rows,
    new: &Rows,
) -> bool {
    if base.only_comments(old) {
        let handlers: Vec<Rows> = other
            .nodes()
            .into_iter()
            .filter(|&n| sets_a_constant(base, other, n))
            .map(|n| other.rows(n))
            .filter(|r| r.start >= new.start && r.end <= new.end)
            .collect();
        return new.clone().all(|row| {
            handlers.iter().any(|r| r.contains(&row)) || other.only_comments(&(row..row + 1))
        });
    }
    added_condition(base, other, old, new)
        .is_some_and(|grown| grown.asks_apart([base, undone, other], moved))
}

/// Whether `node` is an `except` clause that only does what another handler of
/// that `try` does in base: set the same thing to a constant.
fn sets_a_constant(base: &Version, other: &Version, node: Node) -> bool {
    // The targets, if there is nothing but such assignments.
    fn targets<'a>(version: &Version<'a>, clause: Node) -> Option<Vec<&'a str>> {
        let body = named_children(clause)
            .into_iter()
            .find(|n| n.kind() == "block")?;
        let mut found = Vec::new();
        for statement in named_children(body) {
            if statement.kind() == "comment" {
                continue;
            }
            found.extend(constant_target(version, statement).map(Some)?);
        }
        Some(found)
    }
    let caught_only = named_children(node).into_iter().all(|n| {
        matches!(n.kind(), "block" | "comment")
            || descendants(n)
                .iter()
                .all(|n| matches!(n.kind(), "identifier" | "attribute" | "tuple" | "comment"))
    });
    if node.kind() != "except_clause" || !caught_only {
        return false;
    }
    let Some(new) = targets(other, node).filter(|t| !t.is_empty()) else {
        return false;
    };
    // The same `try` in base: one of its handlers is beside `node` too.
    let Some(tried) = node.parent() else {
        return false;
    };
    let beside: Vec<&str> = named_children(tried)
        .into_iter()
        .filter(|n| n.kind() == "except_clause" && n.id() != node.id())
        .map(|n| other.src(n))
        .collect();
    let known: Vec<&str> = base
        .nodes()
        .into_iter()
        .filter(|&n| n.kind() == "except_clause" && beside.contains(&base.src(n)))
        .filter_map(|n| named_children(n).into_iter().find(|c| c.kind() == "block"))
        .flat_map(named_children)
        .filter_map(|n| constant_target(base, n))
        .collect();
    new.iter().all(|target| known.contains(target))
}

/// The target of `target = constant`, if that calls nothing by its looks.
fn constant_target<'a>(version: &Version<'a>, statement: Node) -> Option<&'a str> {
    let node = statement
        .named_child(0)
        .filter(|_| statement.kind() == "expression_statement")?;
    if statement.named_child_count() != 1 || node.kind() != "assignment" {
        return None;
    }
    let (left, right) = (
        node.child_by_field_name("left")?,
        node.child_by_field_name("right")?,
    );
    let constant = matches!(
        right.kind(),
        "string" | "none" | "true" | "false" | "integer" | "float"
    ) && only_reads(right);
    let plain = match left.kind() {
        "identifier" => true,
        "subscript" => named_children(left)
            .into_iter()
            .all(|n| n.kind() == "identifier" || (n.kind() == "string" && only_reads(n))),
        _ => false,
    };
    (constant && plain && node.child_by_field_name("type").is_none()).then(|| version.src(left))
}

/// Whether the other side, which has a changed statement at the old place, may
/// have moved the old one too: it is still somewhere in its unit, or its other
/// new lines (`added`) call the same function. Then the statement at the old
/// place may be a new one.
fn moved_too(base: &Version, other: &Version, moved: &Move, added: &[Rows]) -> bool {
    let Some(was) = base.text(moved.old.rows.clone()) else {
        return true;
    };
    let called = |version: &Version, node: Node| {
        let function = node.child_by_field_name("function");
        function.filter(|_| node.kind() == "call").map(|f| {
            let text = version.src(f).split_whitespace();
            text.collect::<String>()
        })
    };
    let own: HashSet<String> = descendants(moved.old.node)
        .into_iter()
        .filter_map(|n| called(base, n))
        .collect();
    count(&other.lines, was) > 0
        || other.nodes().into_iter().any(|n| {
            added.iter().any(|r| overlap(r, &other.rows(n)))
                && called(other, n).is_some_and(|f| own.contains(&f))
        })
}

/// Whether `node` is in what an `except` line catches, as a name or attribute.
fn is_caught(node: Node) -> bool {
    let mut at = node;
    while let Some(parent) = at.parent() {
        match parent.kind() {
            "except_clause" => return at.kind() != "block",
            "attribute" | "tuple" | "as_pattern" => at = parent,
            _ => return false,
        }
    }
    false
}

/// Whether two module paths are the same, or one is inside the other.
fn same_module(a: &str, b: &str) -> bool {
    let inside = |a: &str, b: &str| {
        a.strip_prefix(b)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    inside(a, b) || inside(b, a)
}

/// The names in the unit's functions, their parameters and the lines `but`
/// left out.
fn body_names<'a>(version: &Version<'a>, but: Option<&Rows>) -> Names<'a> {
    let nodes = version.nodes();
    let parameters: Vec<Range<usize>> = nodes
        .iter()
        .filter(|n| n.kind() == "parameters")
        .map(Node::byte_range)
        .collect();
    nodes
        .into_iter()
        .filter(|&n| {
            is_name(n)
                && !parameters.iter().any(|p| p.contains(&n.start_byte()))
                && but.map_or(true, |r| !r.contains(&version.rows(n).start))
        })
        .map(|n| version.src(n))
        .collect()
}

/// Whether every line the mover added, the placeholder too, is in the same
/// blocks in `merged` (the line merge of `undone` and `other`) as in the mover's
/// text. If the other side changed the header of one, the line would run when
/// the mover didn't mean it to.
fn same_blocks(
    base: &Version,
    undone: &Version,
    other: &Version,
    edits: &Edits,
    merged: &str,
) -> Option<bool> {
    let file = undone.with_unit(merged)?;
    let start = undone.unit.start;
    let merged = Version::parse(&file, start..start + merged.len())?;
    let (gone, new): (Vec<Rows>, Vec<Rows>) = edits.other.iter().cloned().unzip();
    let mut bound = base.binds(&gone);
    bound.extend(other.binds(&new));

    let mut seen = HashSet::new();
    for (_, rows) in &edits.mover {
        for line in undone.text(rows.clone())?.iter().map(|l| l.trim()) {
            if says_nothing(line) || !seen.insert(line) {
                continue;
            }
            // By text, for each line like it: which one is the mover's can't
            // be told for sure.
            let at = undone.nodes_at(line);
            let blocks: Vec<_> = at.iter().map(|&n| undone.runs_when(n)).collect();
            let now = merged.nodes_at(line).into_iter();
            if at.is_empty() || !now.map(|n| merged.runs_when(n)).eq(blocks.iter().cloned()) {
                return Some(false);
            }
            // A new value for a name in a condition changes it as well.
            let mut words = blocks
                .iter()
                .flatten()
                .flat_map(|header| header.split(|c: char| !c.is_alphanumeric() && c != '_'));
            if words.any(|word| bound.contains(word)) {
                return Some(false);
            }
        }
    }
    Some(true)
}

/// Whether `line` is only a clause without a condition, or punctuation.
fn says_nothing(line: &str) -> bool {
    matches!(line, "else:" | "try:" | "finally:")
        || !line.contains(|c: char| c.is_alphanumeric() || c == '_')
}

/// The merge when the other side added `and X` to a one-line `if H:` whose body
/// the mover changed: the mover's body under the new condition.
fn with_condition(
    base: &Version,
    undone: &Version,
    other: &Version,
    edits: &Edits,
    opts: &line::MergeOptions,
) -> Option<String> {
    let mut found = edits.other.iter().filter_map(|(a, b)| {
        let grown = grown_condition(base, undone, other, a, b, &edits.mover)?;
        Some((grown, b))
    });
    let (line, new_rows) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let new = other.text(new_rows.clone())?;
    let mut without = String::with_capacity(other.unit.len());
    for (row, l) in other.lines.iter().enumerate() {
        if row == new_rows.start {
            without.push_str(line);
        }
        if !new_rows.contains(&row) {
            without.push_str(l);
        }
    }
    let merged = line_merge(base.unit_text()?, undone.unit_text()?, &without, opts);
    if !merged.is_clean() || !same_blocks(base, undone, other, edits, &merged.text)? {
        return None;
    }
    let lines: Vec<&str> = merged.text.split_inclusive('\n').collect();
    let mut at = (0..lines.len()).filter(|&i| lines.get(i) == Some(&line));
    let row = at.next()?;
    if at.next().is_some() {
        return None;
    }
    let (head, tail) = (lines.get(..row)?, lines.get(row + 1..)?);
    Some([head, new, tail].concat().concat())
}

/// An `if H:` of base to which the other side added `and X`.
struct Grown<'b, 'o> {
    line: &'b str,
    was: Node<'b>,
    is: Node<'o>,
    /// Each `X`.
    added: Vec<Node<'o>>,
}

impl Grown<'_, '_> {
    /// Whether the moved statement can't change what `X` reads: only parameters
    /// that nothing in the function binds, and nothing ties one of them to a
    /// name in the statement, in one step or several. These tie all their names
    /// to each other: an assignment; a call, an operator or a `yield` that may
    /// run before the `if` (`batch.append(order)` puts `order` in `batch`); a
    /// `match` with its patterns; and a nested function or class, whose body can
    /// reach whatever it names.
    fn asks_apart(&self, versions: [&Version; 3], moved: &Move) -> bool {
        let [base, _, other] = versions;
        let is_root = |n: &Node| {
            n.kind() == "identifier"
                && n.parent().map_or(true, |p| {
                    p.kind() != "attribute"
                        || p.child_by_field_name("object")
                            .is_some_and(|object| object.id() == n.id())
                })
        };
        let roots = |version: &Version, node: Node| -> HashSet<String> {
            let nodes = descendants(node).into_iter();
            nodes
                .filter(|n| is_name(*n) && is_root(n))
                .map(|n| version.src(n).to_owned())
                .collect()
        };
        let asked: HashSet<String> = self.added.iter().flat_map(|&x| roots(other, x)).collect();
        let all_parameters = versions.iter().all(|v| {
            let whole = 0..v.lines.len();
            let (parameters, bound) = (v.parameters(), v.binds(std::slice::from_ref(&whole)));
            asked
                .iter()
                .all(|n| parameters.contains(n.as_str()) && !bound.contains(n.as_str()))
        });
        if !all_parameters {
            return false;
        }
        // The grown `if` in the mover's text, whose body may have changed.
        let kept = || {
            let same = |l: &&str| l.trim() == self.line.trim();
            let undone = versions[1];
            let row = undone.lines.iter().position(same)?;
            let once = undone.lines.iter().filter(|l| same(l)).count() == 1;
            one_line_if(undone, row).filter(|_| once).map(|(n, _)| n)
        };
        // The names in each of these are tied to each other.
        let mut ties: Vec<HashSet<String>> = Vec::new();
        for (version, asking) in versions
            .into_iter()
            .zip([Some(self.was), kept(), Some(self.is)])
        {
            let own = version.own_function();
            for node in version.nodes() {
                let part = match node.kind() {
                    // Not the unit's own function: it names everything.
                    "function_definition" | "class_definition" | "decorated_definition"
                        if own.map_or(true, |own| node.start_byte() > own.start_byte()) =>
                    {
                        roots(version, node)
                    }
                    "call" | "binary_operator" | "yield" if may_run_before(node, asking, own) => {
                        roots(version, node)
                    }
                    "match_statement" => descendants(node)
                        .into_iter()
                        .filter(|n| {
                            n.kind() == "case_pattern"
                                || (n.kind() != "block"
                                    && n.parent().is_some_and(|p| p.id() == node.id()))
                        })
                        .flat_map(|n| roots(version, n))
                        .collect(),
                    "assignment" | "augmented_assignment" | "named_expression" | "as_pattern" => {
                        roots(version, node)
                    }
                    "for_statement" | "for_in_clause" => ["left", "right"]
                        .iter()
                        .filter_map(|field| node.child_by_field_name(field))
                        .flat_map(|n| roots(version, n))
                        .collect(),
                    _ => continue,
                };
                ties.push(part);
            }
        }
        let mut reached = asked;
        loop {
            let before = reached.len();
            for tie in &ties {
                if !tie.is_disjoint(&reached) {
                    reached.extend(tie.iter().cloned());
                }
            }
            if reached.len() == before {
                break;
            }
        }
        reached.is_disjoint(&roots(base, moved.old.node))
    }
}

/// Whether `node` may run before the condition of `asking`, an `if` in the
/// function `own`. Any doubt is `true`.
fn may_run_before(node: Node, asking: Option<Node>, own: Option<Node>) -> bool {
    let (Some(asking), Some(own)) = (asking, own) else {
        return true;
    };
    let mut at = asking;
    while at.id() != own.id() {
        // In a loop, or in a function that can be called again, what comes
        // after the `if` also runs before it.
        match at.parent() {
            Some(parent)
                if parent.id() == own.id()
                    || !matches!(
                        parent.kind(),
                        "for_statement"
                            | "while_statement"
                            | "function_definition"
                            | "class_definition"
                    ) =>
            {
                at = parent;
            }
            _ => return true,
        }
    }
    let Some(body) = asking.child_by_field_name("consequence") else {
        return true;
    };
    node.start_byte() < body.start_byte() && !leaves_first(node, asking, own)
}

/// Whether the function `own` always ends between `node` and the later `asking`:
/// `node` is in a branch that ends in `return` or `raise`.
fn leaves_first(node: Node, asking: Node, own: Node) -> bool {
    let mut leaving = false;
    let mut at = node;
    while let Some(parent) = at.parent() {
        if parent.id() == own.id() {
            return leaving;
        }
        match parent.kind() {
            "block" if parent.end_byte() <= asking.start_byte() => {
                let mut children = named_children(parent).into_iter().rev();
                let last = children.find(|n| n.kind() != "comment");
                leaving |= last
                    .is_some_and(|n| matches!(n.kind(), "return_statement" | "raise_statement"));
            }
            "block" | "if_statement" | "elif_clause" | "else_clause" => {}
            // A `try` or a `with` may swallow an exception. A block further out
            // can still say that it leaves.
            _ => leaving = false,
        }
        at = parent;
    }
    false
}

/// The `if` that grew, if the hunk `old` to `new` only adds `and X` to its
/// line, and comments above.
fn added_condition<'b, 'o>(
    base: &'b Version,
    other: &'o Version,
    old: &Rows,
    new: &Rows,
) -> Option<Grown<'b, 'o>> {
    let [line] = base.text(old.clone())? else {
        return None;
    };
    let last = new.end.checked_sub(1).filter(|&last| last >= new.start)?;
    let (was, condition) = one_line_if(base, old.start)?;
    let (is, grown) = one_line_if(other, last)?;
    let comments = other.text(new.start..last)?;
    if was.start_position().column != is.start_position().column
        || !comments.iter().all(|l| l.trim_start().starts_with('#'))
    {
        return None;
    }
    if descendants(condition).iter().any(|n| {
        matches!(
            n.kind(),
            "named_expression" | "conditional_expression" | "lambda"
        )
    }) {
        return None;
    }

    // `H and X and Y` is `(H and X) and Y`: take the right sides off until H.
    let mut added = Vec::new();
    let mut left = grown;
    while other.src(left) != base.src(condition) {
        if left.kind() != "boolean_operator"
            || other.src(left.child_by_field_name("operator")?) != "and"
        {
            return None;
        }
        added.push(left.child_by_field_name("right")?);
        left = left.child_by_field_name("left")?;
    }
    (!added.is_empty() && added.iter().all(|&x| only_reads(x))).then_some(Grown {
        line,
        was,
        is,
        added,
    })
}

/// The line `if H:` of base, if the hunk `old` to `new` only adds `and X` to
/// it, and the mover's body can go under the new condition.
fn grown_condition<'a>(
    base: &'a Version,
    undone: &Version,
    other: &Version,
    old: &Rows,
    new: &Rows,
    mover_hunks: &Hunks,
) -> Option<&'a str> {
    let Grown {
        line,
        was,
        is,
        added,
    } = added_condition(base, other, old, new)?;
    let same = |l: &&&str| l.trim() == line.trim();
    if base.lines.iter().filter(same).count() != 1 || undone.lines.iter().filter(same).count() != 1
    {
        return None;
    }
    let row = undone.lines.iter().position(|l| *l == line)?;
    let (kept, _) = one_line_if(undone, row)?;

    // The moved statement doesn't go into this `if`. That it wasn't in it
    // before is known: `beside` found the same headers around its old place.
    let body = undone.rows(kept.child_by_field_name("consequence")?);
    if undone
        .text(body.clone())?
        .iter()
        .any(|l| l.trim_end().ends_with(PLACEHOLDER))
    {
        return None;
    }
    let (base_if, new_if) = (
        old.start + 1..base.rows(was).end,
        row + 1..undone.rows(kept).end,
    );
    if !only_new_code(base, undone, base_if, new_if, mover_hunks)? {
        return None;
    }
    // The mover's new code doesn't use what the condition now asks about.
    let changed: Vec<Rows> = mover_hunks.iter().map(|(_, b)| b.clone()).collect();
    let known = base.names(std::slice::from_ref(old));
    let used = undone.names(&changed);
    let asks: Names = added
        .iter()
        .flat_map(|&x| descendants(x))
        .filter(|&n| is_name(n))
        .map(|n| other.src(n))
        .filter(|n| !known.contains(n))
        .collect();
    if !asks.is_disjoint(&used) {
        return None;
    }
    // What it binds in the body stays in the body: with the new condition,
    // the body runs less often than the mover knew.
    let in_body: Vec<Rows> = changed
        .iter()
        .map(|r| r.start.max(body.start)..r.end.min(body.end))
        .filter(|r| r.start < r.end)
        .collect();
    let bound = undone.binds(&in_body);
    let outside = |v: &Version, body: Rows| [0..body.start, body.end..v.lines.len()];
    let other_body = other.rows(is.child_by_field_name("consequence")?);
    if !bound.is_disjoint(&undone.names(&outside(undone, body)))
        || !bound.is_disjoint(&other.names(&outside(other, other_body)))
    {
        return None;
    }
    Some(line)
}

/// Whether nothing the mover added to an `if` (the lines `base_if` of base, now
/// `new_if`) ran without its condition in base. Such code would now also wait
/// for the condition the other side added.
fn only_new_code(
    base: &Version,
    undone: &Version,
    base_if: Rows,
    new_if: Rows,
    mover_hunks: &Hunks,
) -> Option<bool> {
    // The mover took nothing away elsewhere: it could be in the `if` now, in
    // other words.
    for (gone, _) in mover_hunks {
        let lines = base.text(gone.clone())?;
        let mut rows = gone.clone().zip(lines);
        if rows.any(|(row, l)| !l.trim().is_empty() && !base_if.contains(&row)) {
            return Some(false);
        }
    }
    // By text and not by hunk: a diff can pair up equal lines in several ways.
    let count = |lines: &[&str], line: &str| lines.iter().filter(|l| l.trim() == line).count();
    let (all, old, new) = (
        base.lines.as_slice(),
        base.text(base_if)?,
        undone.text(new_if)?,
    );
    Some(new.iter().map(|l| l.trim()).all(|line| {
        let was_in = count(old, line);
        says_nothing(line) || count(new, line) <= was_in || count(all, line) == was_in
    }))
}

/// The `if` that is `if H:` on the line `row`, without `elif` or `else`, and
/// its condition.
fn one_line_if<'v>(version: &'v Version, row: usize) -> Option<(Node<'v>, Node<'v>)> {
    let node = version
        .nodes()
        .into_iter()
        .find(|n| n.kind() == "if_statement" && version.rows(*n).start == row)?;
    let condition = node.child_by_field_name("condition")?;
    let line = version.lines.get(row)?.trim();
    let whole = line.strip_prefix("if ")?.strip_suffix(':')? == version.src(condition);
    (whole && node.child_by_field_name("alternative").is_none()).then_some((node, condition))
}

/// Whether evaluating `node` only reads names and attributes and compares.
fn only_reads(node: Node) -> bool {
    match node.kind() {
        "identifier" | "none" | "true" | "false" | "integer" | "float" => true,
        "string" => named_children(node)
            .iter()
            .all(|n| n.kind() != "interpolation"),
        "attribute" | "comparison_operator" | "not_operator" => {
            named_children(node).into_iter().all(only_reads)
        }
        // The operator is no named node; only `and` is read here.
        "boolean_operator" => {
            node.child_by_field_name("operator")
                .is_some_and(|op| op.kind() == "and")
                && named_children(node).into_iter().all(only_reads)
        }
        _ => false,
    }
}

/// `merged` with the statement (as `from` has it) taken from its old place and
/// put at the placeholder.
fn redo(merged: &str, moved: &Move, (from, statement): (&Version, &Statement)) -> Option<String> {
    let lines: Vec<&str> = merged.split_inclusive('\n').collect();
    let now = from.text(statement.rows.clone())?;
    let mut found = (0..lines.len()).filter(|&i| lines.get(i..i + now.len()) == Some(now));
    let at = found.next()?;
    let mut places = (0..lines.len()).filter(|&i| {
        lines
            .get(i)
            .is_some_and(|l| l.trim() == PLACEHOLDER && l.ends_with('\n'))
    });
    let place = places.next()?;
    if found.next().is_some() || places.next().is_some() {
        return None;
    }

    // The blank lines that were above it in base go too, and any others that
    // would now end the block.
    let end = at + now.len();
    let blank = |i: usize| lines.get(i).is_some_and(|l| l.trim().is_empty());
    let mut start = at;
    let gap = moved.old.rows.start - moved.before.rows.end;
    let indent = |l: &str| l.len() - l.trim_start().len();
    let next = lines.get(end..)?.iter().find(|l| !l.trim().is_empty());
    let last = next.map_or(true, |l| indent(l) < statement.column);
    while start > 0 && blank(start - 1) && (last || at - start < gap) {
        start -= 1;
    }

    let to = lines.get(place)?.trim_end().strip_suffix(PLACEHOLDER)?;
    let old_indent = now.first()?.get(..statement.column)?;
    let mut out = String::with_capacity(merged.len());
    for (row, line) in lines.iter().enumerate() {
        if row == place {
            for l in now {
                if l.trim().is_empty() {
                    out.push('\n');
                } else {
                    out.extend([to, l.strip_prefix(old_indent)?]);
                }
            }
        } else if !(start..end).contains(&row) {
            out.push_str(line);
        }
    }
    Some(out)
}

/// Whether each line of `out`, indentation aside, is there as often as base's
/// count with both sides' changes to it.
fn conserved([base, ours, theirs]: [&str; 3], out: &str) -> bool {
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for (text, by) in [(ours, 1), (theirs, 1), (base, -1), (out, -1)] {
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            *counts.entry(line).or_default() += by;
        }
    }
    counts.values().all(|&n| n == 0)
}

/// Whether the lines of `statement` are in the unit once.
fn appears_once(version: &Version, statement: &Statement) -> bool {
    version
        .text(statement.rows.clone())
        .is_some_and(|lines| count(&version.lines, lines) == 1)
}

/// How often `part` is in `lines`, indentation aside.
fn count(lines: &[&str], part: &[&str]) -> usize {
    if part.is_empty() {
        return 0;
    }
    lines
        .windows(part.len())
        .filter(|w| w.iter().zip(part).all(|(a, b)| a.trim() == b.trim()))
        .count()
}

/// Whether `node` is a name or an attribute; the name in `f(name=1)` is neither.
fn is_name(node: Node) -> bool {
    node.kind() == "identifier"
        && node.parent().map_or(true, |p| {
            p.kind() != "keyword_argument"
                || p.child_by_field_name("name")
                    .map_or(true, |name| name.id() != node.id())
        })
}

/// The part of `node` that says what it binds, if it binds something.
fn binding(node: Node) -> Option<Node> {
    match node.kind() {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            node.child_by_field_name("left")
        }
        "named_expression" | "function_definition" | "class_definition" => {
            node.child_by_field_name("name")
        }
        "as_pattern" => node.child_by_field_name("alias"),
        "import_statement"
        | "import_from_statement"
        | "global_statement"
        | "nonlocal_statement"
        | "delete_statement"
        | "case_pattern"
        | "type_alias_statement" => Some(node),
        _ => None,
    }
}

fn descendants(node: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        found.push(node);
        stack.extend(named_children(node));
    }
    found
}

fn overlap(a: &Rows, b: &Rows) -> bool {
    a.start < b.end && b.start < a.end
}

/// Where `part`, whole lines, is in `text`; `None` if it isn't there once.
fn only(text: &str, part: &str) -> Option<Range<usize>> {
    let mut found = text
        .match_indices(part)
        .filter(|(at, _)| *at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n'));
    let (at, _) = found.next()?;
    found.next().is_none().then(|| at..at + part.len())
}
