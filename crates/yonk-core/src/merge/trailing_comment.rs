//! A comment one side added after the opening line of a call from which the
//! other side removed a keyword argument (bead yonk-cw5k9.37):
//!
//! ```py
//! job = start(  # pylint: disable=slow-start
//!     "nightly", retries=0
//! )
//! ```
//!
//! The line merge sees two edits of neighbouring lines. In Python the result
//! is the other side's code plus the comment, when nothing is in doubt:
//!
//! - one side (the commenter) only added comments at the ends of lines, in the
//!   whole file, and the other one (the coder) did more than that;
//! - each comment is on the first line of a statement that is one call or
//!   assigns one, with `(` last on that line, and the coder has that line as
//!   often as base, in the same blocks;
//! - the coder removed nothing but keyword arguments from that call, and the
//!   call has no `*args`, `**kwargs` or comment;
//! - the comment names nothing the coder removed, and is not one for a checker
//!   that may be about the removed part (see [`CHECKERS`]).

use std::collections::HashSet;
use std::ops::Range;

use tree_sitter::{Node, Tree};

use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};

/// Starts of comments that speak to a tool about the code on their line.
const CHECKERS: &[&str] = &[
    "noqa", "type:", "mypy:", "pyright:", "nosec", "ruff:", "flake8:", "pyre-",
];

/// Merge `texts` (base, ours, theirs) of one unit whose line merge conflicts.
/// `files` are the versions of the whole file. Any doubt is `None`.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Python
        || !matches!(
            kind,
            EntityKind::Function | EntityKind::Method | EntityKind::Statement
        )
        || files.iter().any(|f| f.contains('\r'))
    {
        return None;
    }
    let [base, ours, theirs] = files;
    let (added, commenter, coder) = match (added(base, ours), added(base, theirs)) {
        (Some(added), None) => (added, 1, 2),
        (None, Some(added)) => (added, 2, 1),
        _ => return None,
    };
    let base = Version::parse(lang, files[0], texts[0])?;
    let commenter = Version::parse(lang, files[commenter], texts[commenter])?;
    let coder = Version::parse(lang, files[coder], texts[coder])?;

    // The commenter changed no line's number, so its unit is on base's lines.
    let lines = base.unit_lines()?;
    if lines != commenter.unit_lines()? {
        return None;
    }
    if !added.iter().all(|a| commenter.is_comment(a)) {
        return None; // `#` in a string
    }
    let mut todo: Vec<Added> = added
        .into_iter()
        .filter(|a| lines.contains(&a.line))
        .collect();
    if todo.is_empty() {
        return None;
    }

    let (old, new) = (base.open_calls(), coder.open_calls());
    let mut inserts = Vec::with_capacity(todo.len());
    while let Some(line) = todo.first().map(|a| a.text) {
        let (here, rest) = todo.into_iter().partition(|a| a.text == line);
        todo = rest;
        inserts.extend(place(line, here, (&base, &old), (&coder, &new))?);
    }

    inserts.sort_unstable_by_key(|&(at, _)| std::cmp::Reverse(at));
    let mut out = coder.unit_text()?.to_owned();
    for (at, comment) in inserts {
        let at = at.checked_sub(coder.unit.start)?;
        if !out.is_char_boundary(at) {
            return None;
        }
        out.insert_str(at, comment);
    }
    Some(out)
}

/// Where in the coder's file the comments `here`, all added to lines that read
/// `line` in base, go.
fn place<'a>(
    line: &str,
    mut here: Vec<Added<'a>>,
    (base, old): (&Version, &[OpenCall]),
    (coder, new): (&Version, &[OpenCall]),
) -> Option<Vec<(usize, &'a str)>> {
    let with_line = |calls: &[OpenCall]| -> Vec<usize> {
        (0..calls.len())
            .filter(|&i| calls.get(i).is_some_and(|c| c.line == line))
            .collect()
    };
    let (old_at, new_at) = (with_line(old), with_line(new));
    let raw = |v: &Version| Some(v.unit_text()?.lines().filter(|l| *l == line).count());
    if old_at.len() != new_at.len() || raw(base)? != old_at.len() || raw(coder)? != new_at.len() {
        return None;
    }
    let mut places = Vec::with_capacity(here.len());
    for (i, j) in old_at.into_iter().zip(new_at) {
        let (was, is) = (old.get(i)?, new.get(j)?);
        if was.headers != is.headers {
            return None; // moved to another block
        }
        let Some(k) = here.iter().position(|a| a.line == was.number) else {
            if was.text != is.text {
                return None; // which of the twins is which?
            }
            continue;
        };
        let comment = here.swap_remove(k).comment;
        if !only_drops_keywords(base, was, coder, is) {
            return None;
        }
        if about_removed(comment, was.text, is.text)
            || about_removed(comment, base.unit_text()?, coder.unit_text()?)
            || about_removed(comment, base.file, coder.file)
        {
            return None;
        }
        places.push((is.line_end, comment));
    }
    // A comment left over is not on a call this rule reads.
    here.is_empty().then_some(places)
}

/// One comment the commenter added after a line of base.
struct Added<'a> {
    /// Index of the line in base and in the commenter's file.
    line: usize,
    /// The line in base.
    text: &'a str,
    /// The spaces and the comment, as written.
    comment: &'a str,
    /// Where the `#` is in the commenter's file.
    hash: usize,
}

/// The comments `side` added, if that is all it changed in the whole file.
fn added<'a>(base: &'a str, side: &'a str) -> Option<Vec<Added<'a>>> {
    let (mut old, mut new) = (base.split('\n'), side.split('\n'));
    let (mut found, mut start) = (Vec::new(), 0);
    for line in 0.. {
        // A final newline is an empty last line here, so both must have it.
        let (was, is) = match (old.next(), new.next()) {
            (Some(was), Some(is)) => (was, is),
            (None, None) => break,
            _ => return None,
        };
        if was != is {
            let comment = is.strip_prefix(was)?;
            let hash = comment.find(|c| c != ' ' && c != '\t')?;
            if hash == 0
                || !comment.get(hash..)?.starts_with('#')
                || was.is_empty()
                || was.ends_with(|c: char| c.is_whitespace() || c == '\\')
            {
                return None;
            }
            found.push(Added {
                line,
                text: was,
                comment,
                hash: start + was.len() + hash,
            });
        }
        start += is.len() + 1;
    }
    (!found.is_empty()).then_some(found)
}

/// One version of the file, and where the unit is in it.
struct Version<'a> {
    file: &'a str,
    unit: Range<usize>,
    tree: Tree,
}

/// A statement that is a call, or assigns one, and leaves the `(` open at the
/// end of its first line.
struct OpenCall<'a, 't> {
    /// The first line, whole, its index in the file and where it ends.
    line: &'a str,
    number: usize,
    line_end: usize,
    /// The statement.
    text: &'a str,
    node: Node<'t>,
    arguments: Node<'t>,
    /// The headers of the blocks it is in, innermost first.
    headers: Vec<&'a str>,
}

impl<'a> Version<'a> {
    fn parse(lang: Language, file: &'a str, unit: &str) -> Option<Self> {
        let unit = only(file, unit)?;
        let tree = parse_with_tree(lang, file).ok()?.tree;
        Some(Version { file, unit, tree })
    }

    fn unit_text(&self) -> Option<&'a str> {
        self.file.get(self.unit.clone())
    }

    /// The indexes of the unit's lines in the file.
    fn unit_lines(&self) -> Option<Range<usize>> {
        let start = self.file.get(..self.unit.start)?.matches('\n').count();
        Some(start..start + self.unit_text()?.lines().count())
    }

    fn src(&self, node: Node) -> Option<&'a str> {
        self.file.get(node.byte_range())
    }

    /// Whether `added`'s `#` starts a comment in this file.
    fn is_comment(&self, added: &Added) -> bool {
        self.tree
            .root_node()
            .descendant_for_byte_range(added.hash, added.hash + 1)
            .is_some_and(|n| n.kind() == "comment" && n.start_byte() == added.hash)
    }

    /// The open calls of the unit, in order.
    fn open_calls(&self) -> Vec<OpenCall<'a, '_>> {
        let mut found = Vec::new();
        let mut stack = vec![self.tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.end_byte() <= self.unit.start || node.start_byte() >= self.unit.end {
                continue;
            }
            found.extend(self.open_call(node));
            stack.extend(named_children(node).into_iter().rev());
        }
        found
    }

    fn open_call<'t>(&self, node: Node<'t>) -> Option<OpenCall<'a, 't>> {
        if node.kind() != "expression_statement"
            || node.start_byte() < self.unit.start
            || node.end_byte() > self.unit.end
            || node.named_child_count() != 1
        {
            return None;
        }
        let mut value = node.named_child(0)?;
        if value.kind() == "assignment" {
            value = value.child_by_field_name("right")?;
        }
        if value.kind() == "await" {
            value = value.named_child(0)?;
        }
        if value.kind() != "call" {
            return None;
        }
        let arguments = value.child_by_field_name("arguments")?;
        if arguments.kind() != "argument_list"
            || arguments.start_position().row != node.start_position().row
        {
            return None;
        }
        let start = node.start_byte() - node.start_position().column;
        let line_end = arguments.start_byte() + 1;
        let indent = self.file.get(start..node.start_byte())?;
        if !indent.trim().is_empty() || !self.file.get(line_end..)?.starts_with('\n') {
            return None;
        }
        Some(OpenCall {
            line: self.file.get(start..line_end)?,
            number: node.start_position().row,
            line_end,
            text: self.src(node)?,
            node,
            arguments,
            headers: self.headers(node)?,
        })
    }

    /// What is before the body of each statement and clause around `node`.
    fn headers(&self, node: Node) -> Option<Vec<&'a str>> {
        let mut headers = Vec::new();
        let mut at = node;
        while let Some(parent) = at.parent() {
            at = parent;
            if matches!(at.kind(), "block" | "module") {
                continue;
            }
            let body = named_children(at).into_iter().find(|n| n.kind() == "block");
            let header = match body {
                Some(body) => self.file.get(at.start_byte()..body.start_byte())?,
                None => self.src(at)?.lines().next()?,
            };
            headers.push(header.trim_end());
        }
        Some(headers)
    }
}

/// Whether `is` is the call `was` with nothing changed but keyword arguments
/// removed (or nothing at all).
fn only_drops_keywords(base: &Version, was: &OpenCall, coder: &Version, is: &OpenCall) -> bool {
    if has_comment(was.node) || has_comment(is.node) {
        return false;
    }
    let (old, new) = (named_children(was.arguments), named_children(is.arguments));
    let splat = |n: &Node| matches!(n.kind(), "list_splat" | "dictionary_splat");
    if old.iter().chain(&new).any(splat) {
        return false;
    }
    let mut kept = new.into_iter().peekable();
    for arg in old {
        let same = |n: &Node| n.kind() == arg.kind() && coder.src(*n) == base.src(arg);
        if kept.next_if(same).is_none() && arg.kind() != "keyword_argument" {
            return false;
        }
    }
    kept.next().is_none() // else one was added or changed
}

fn has_comment(node: Node) -> bool {
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        if node.kind() == "comment" {
            return true;
        }
        stack.extend(named_children(node));
    }
    false
}

/// Whether `comment` may be about something that `was` has and `is` lacks: it
/// is for a checker, or has a word that is only in `was`. The name of a pylint
/// rule (`no-data`) is one word there.
fn about_removed(comment: &str, was: &str, is: &str) -> bool {
    let name = |c: char| c.is_alphanumeric() || c == '_';
    // `# one  # two` is one comment to Python, but two to a reader.
    let parts: Vec<String> = comment
        .split('#')
        .map(|part| part.trim().to_lowercase())
        .collect();
    if parts
        .iter()
        .any(|part| CHECKERS.iter().any(|c| part.starts_with(c)))
    {
        return true;
    }
    let (was, is) = (was.to_lowercase(), is.to_lowercase());
    let words = |text: &'_ str| -> HashSet<String> {
        text.split(|c| !name(c)).map(str::to_owned).collect()
    };
    let (was, is) = (words(&was), words(&is));
    parts.iter().any(|part| {
        let rule = part.starts_with("pylint:");
        part.split(|c| !(name(c) || rule && c == '-'))
            .any(|word| was.contains(word) && !is.contains(word))
    })
}

/// Where `part`, whole lines, is in `text`; `None` if it isn't there once.
fn only(text: &str, part: &str) -> Option<Range<usize>> {
    let mut found = text
        .match_indices(part)
        .filter(|(at, _)| *at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n'));
    let (at, _) = found.next()?;
    found.next().is_none().then(|| at..at + part.len())
}
