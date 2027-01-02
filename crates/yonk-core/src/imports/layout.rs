//! The code of a file without its layout, to tell a line that one side only
//! wrapped or joined from a line that says something new.
//!
//! ```text
//! base                        side
//! <Provider                   <Provider use={useSegments} size={25}>
//!   use={useSegments}
//!   size={25}
//! >
//! ```
//!
//! White space alone does not decide it: `// see` and `run()` on two lines are
//! not `// see run()`, nor is `return` above `run()` the same as `return run()`,
//! or a Python line the same one level further out. So two places are compared
//! as the parser reads them: by their tokens, and the syntax around each.
//! Anything else a formatter may do (brackets, semicolons, quotes) counts as a
//! change.

use crate::line::{diff_ranges, DiffAlgorithm};
use crate::parse::Parsed;
use std::collections::hash_map::DefaultHasher;
use std::fmt::Write;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use tree_sitter::Node;

/// One token, or a whole string or comment.
struct Token {
    bytes: Range<usize>,
    /// The first and last line it is on.
    rows: [usize; 2],
    /// Its text, a hash of the syntax around it and how many things are in the
    /// innermost of that, on one line.
    code: String,
}

/// The tokens of one file, in order, without its top-level imports.
struct Code(Vec<Token>);

impl Code {
    fn of(src: &str, parsed: &Parsed) -> Self {
        let mut tokens = Vec::new();
        let mut stack = vec![(parsed.tree.root_node(), 0u64, 0)];
        while let Some((node, around, beside)) = stack.pop() {
            let kind = node.kind();
            // White space in a string, template or comment is not layout.
            let whole = ["string", "template", "comment"]
                .iter()
                .any(|k| kind.contains(k));
            if node.child_count() == 0 || whole {
                let text = src.get(node.byte_range()).unwrap_or_default();
                let mut code = String::with_capacity(text.len() + 20);
                // Writing to a string cannot fail.
                let _ = writeln!(code, "{around:x} {beside} {text:?}");
                tokens.push(Token {
                    bytes: node.byte_range(),
                    rows: [node.start_position().row, node.end_position().row],
                    code,
                });
                continue;
            }
            let mut cursor = node.walk();
            let all: Vec<Node> = node.children(&mut cursor).collect();
            let kept: Vec<Node> = (0..all.len())
                .filter(|&i| !is_layout(src, kind, &all, i))
                .map(|i| all[i])
                .collect();
            let mut hasher = DefaultHasher::new();
            (around, kind).hash(&mut hasher);
            let inside = hasher.finish();
            // An argument or operand that is gone leaves the other tokens as
            // they were, but not their number. A statement may come or go.
            let count = if is_body(kind) { 0 } else { kept.len() };
            let top = node.parent().is_none();
            let children = kept.into_iter().rev();
            stack.extend(
                children
                    .filter(|n| !(top && is_import(n.kind())))
                    .map(|n| (n, inside, count)),
            );
        }
        Self(tokens)
    }

    fn within(&self, span: &Range<usize>) -> String {
        let from = self.0.partition_point(|t| t.bytes.start < span.start);
        let inside = self.0[from..].iter();
        inside
            .take_while(|t| t.bytes.start < span.end)
            .map(|t| t.code.as_str())
            .collect()
    }
}

/// Base's code and one side's, and where they are the same.
pub(super) struct Compared {
    codes: [Code; 2],
    /// The tokens of base that are gone, and the side's in their place.
    hunks: Vec<[Range<usize>; 2]>,
    /// The side's lines with a token that base does not have there, by number.
    new_rows: Vec<usize>,
}

impl Compared {
    /// `files` and `parsed` are base and the side.
    pub(super) fn new(files: [&str; 2], parsed: [&Parsed; 2]) -> Self {
        let codes = [0, 1].map(|i| Code::of(files[i], parsed[i]));
        let texts = codes
            .each_ref()
            .map(|c| c.0.iter().map(|t| t.code.as_str()).collect::<String>());
        let hunks: Vec<[Range<usize>; 2]> = diff_ranges(&texts[0], &texts[1], DiffAlgorithm::Myers)
            .into_iter()
            .map(|(old, new)| [old, new])
            .collect();
        let mut new_rows: Vec<usize> = hunks
            .iter()
            .flat_map(|[_, new]| codes[1].0.get(new.clone()).unwrap_or_default())
            .flat_map(|t| t.rows[0]..=t.rows[1])
            .collect();
        new_rows.sort_unstable();
        new_rows.dedup();
        Self {
            codes,
            hunks,
            new_rows,
        }
    }

    /// The code in `span` of base: equal to the side's for a place that differs
    /// only in layout.
    pub(super) fn in_base(&self, span: &Range<usize>) -> String {
        self.codes[0].within(span)
    }

    /// The code in `span` of the side.
    pub(super) fn in_side(&self, span: &Range<usize>) -> String {
        self.codes[1].within(span)
    }

    pub(super) fn new_rows(&self) -> &[usize] {
        &self.new_rows
    }

    /// Where base has the byte `at` of the side's file, when everything on its
    /// line is base's in another layout.
    pub(super) fn kept(&self, at: usize) -> Option<usize> {
        let [base, side] = &self.codes;
        let i = side.0.partition_point(|t| t.bytes.end <= at);
        let token = side.0.get(i).filter(|t| t.bytes.contains(&at))?;
        let mut rows = token.rows[0]..=token.rows[1];
        if rows.any(|row| self.new_rows.binary_search(&row).is_ok()) {
            return None;
        }
        // As many tokens on as behind the last hunk above it.
        let above = self.hunks.iter().rev().find(|[_, new]| new.end <= i);
        let from = above.map_or([0, 0], |[old, new]| [old.end, new.end]);
        let was = base.0.get(from[0] + (i - from[1]))?;
        (was.code == token.code).then(|| was.bytes.start + (at - token.bytes.start))
    }
}

/// Whether `all[i]`, a child of a `parent`, is there for the layout alone: a
/// line break that the grammar has as a token, or a comma behind the last item
/// of a list. The comma of Python's `(a,)` is one too, as that is a `tuple` and
/// `(a)` is not.
fn is_layout(src: &str, parent: &str, all: &[Node], i: usize) -> bool {
    let node = all[i];
    if node.kind() == "line_continuation" {
        return true;
    }
    if node.child_count() == 0 {
        let text = src.get(node.byte_range()).unwrap_or_default();
        if text.trim().is_empty() && (text.is_empty() || text.contains('\n')) {
            return true;
        }
    }
    node.kind() == ","
        && i + 2 == all.len()
        // Not the hole in JavaScript's `[a, , ]`.
        && i.checked_sub(1).is_some_and(|p| all[p].is_named())
        && matches!(
            parent,
            "arguments"
                | "formal_parameters"
                | "array"
                | "array_pattern"
                | "object"
                | "object_pattern"
                | "argument_list"
                | "parameters"
                | "parameter_list"
                | "list"
                | "tuple"
                | "set"
                | "dictionary"
                | "literal_value"
        )
}

/// Whether a node of this kind holds statements or members.
fn is_body(kind: &str) -> bool {
    matches!(
        kind,
        "program" | "module" | "source_file" | "statement_list"
    ) || kind.ends_with("block")
        || kind.ends_with("body")
}

fn is_import(kind: &str) -> bool {
    matches!(
        kind,
        "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "import_declaration"
    )
}
