//! JavaScript, TypeScript or JSX that one side only laid out differently (a
//! formatter ran), where the other side edited it.
//!
//! One side, the formatter, must have the base's tokens in the base's tree:
//! only white space between tokens and trailing commas may differ, and no line
//! break may come or go where it can change the meaning. The other side, the
//! editor, must not. The editor's token edits are then written into the
//! formatter's text. An edit may span lines only when it adds whole statements
//! before another one: they get the formatter's indentation (see
//! [`added_statements`]).
//!
//! Tokens come from the parser. Strings, templates, regular expressions,
//! comments and JSX text are one token each, spaces included. The one
//! exception is the indentation of the lines of a comment before the code.
//!
//! The formatter may also have changed punctuation that means nothing: a
//! leading `|` of a union type, the `;` or `,` between the members of an
//! interface or object type, and parentheses directly around JSX (see
//! [`Bones`]). It is then written into the base and the editor's code first,
//! where the edit does not touch it.
//!
//! The result is parsed again, and must be the editor's code in another
//! layout. Every doubt answers `None`, which leaves the conflict.
//!
//! The formatter may also have edited code, far from the editor's edits: an
//! unchanged statement, member or JSX element must lie between any two edits
//! of different sides, and the edits may not share a name (see
//! [`both_edited`]).

use super::line::{self, DiffAlgorithm};
use crate::parse::parse_with_tree;
use crate::{EntityKind, Language};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// What a method is wrapped in, since it does not parse on its own.
const CLASS: [&str; 2] = ["class _ {\n", "}\n"];

/// JavaScript also ends a line at a carriage return alone.
const LINE_BREAK: [char; 2] = ['\n', '\r'];

pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    _opts: &line::MergeOptions,
    lang: Language,
) -> Option<String> {
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) || kind == EntityKind::Import
    {
        // The import rules refused an import name by name: leave it.
        return None;
    }
    let wrap = if kind == EntityKind::Method {
        CLASS
    } else {
        ["", ""]
    };
    let [b, o, t] = texts.map(|text| format!("{}{text}{}", wrap[0], wrap[1]));
    let base = Code::read(&b, wrap, lang)?;
    let ours = Code::read(&o, wrap, lang)?;
    let theirs = Code::read(&t, wrap, lang)?;
    let (formatter, editor) = match (same(&base, &ours), same(&base, &theirs)) {
        (true, false) => (&ours, &theirs),
        (false, true) => (&theirs, &ours),
        (true, true) => return None,
        (false, false) => {
            return repunctuated(&base, [&ours, &theirs], wrap, lang)
                .or_else(|| both_edited(&base, [&ours, &theirs], wrap, lang))
        }
    };
    if only_reindented(&base, formatter) {
        return None;
    }
    finish(&base, formatter, editor, wrap, lang)
}

/// The editor's token edits in the formatter's text, where the formatter has
/// the base's tokens.
fn finish(
    base: &Code,
    formatter: &Code,
    editor: &Code,
    wrap: [&str; 2],
    lang: Language,
) -> Option<String> {
    let edits = token_hunks(&formatter.tokens, &editor.tokens);
    let body = apply(formatter, editor, &edits, Lines::Statements)?;
    let merged = enclose(base, formatter, editor, &body, wrap)?;
    if !same(&Code::read(&merged, wrap, lang)?, editor) {
        return None;
    }
    unwrapped(&merged, wrap)
}

/// `body` between the merged text before and after the code, wrapped.
fn enclose(
    base: &Code,
    formatter: &Code,
    editor: &Code,
    body: &str,
    wrap: [&str; 2],
) -> Option<String> {
    let lead = pick(base.lead(), formatter.lead(), editor.lead())?;
    if lead != editor.lead() && !base.lead_only_moved(formatter) {
        return None;
    }
    let tail = pick(base.tail(), formatter.tail(), editor.tail())?;
    Some(format!("{}{lead}{body}{tail}{}", wrap[0], wrap[1]))
}

fn unwrapped(text: &str, wrap: [&str; 2]) -> Option<String> {
    let inner = text.strip_prefix(wrap[0])?.strip_suffix(wrap[1])?;
    Some(inner.to_owned())
}

/// Whether the lines differ in indentation alone. `reindent` owns that case,
/// and refused it when this rule is asked.
fn only_reindented(base: &Code, formatter: &Code) -> bool {
    let lines = base.text.lines().map(str::trim_start);
    lines.eq(formatter.text.lines().map(str::trim_start))
}

/// The three-way pick of a text at most one side changed.
fn pick<'a>(base: &str, formatter: &'a str, editor: &'a str) -> Option<&'a str> {
    if editor == base || editor == formatter {
        Some(formatter)
    } else {
        (formatter == base).then_some(editor)
    }
}

/// A token, or the start or end of a named node.
#[derive(PartialEq, Eq)]
enum Mark<'a> {
    Token(&'static str, &'a str),
    Open(&'static str),
    Close,
}

struct Token<'a> {
    kind: &'static str,
    text: &'a str,
    range: Range<usize>,
    /// Part of a JSX tag.
    jsx: bool,
}

impl Token<'_> {
    fn is_comment(&self) -> bool {
        self.kind == "comment"
    }
}

struct Code<'a> {
    text: &'a str,
    tree: Tree,
    /// Where the unit is in `text`, without what it was wrapped in.
    unit: Range<usize>,
    /// Everything that must be equal in two layouts of one code.
    shape: Vec<Mark<'a>>,
    /// The comments before the first token.
    comments: Vec<&'a str>,
    /// The tokens from the first that is not a comment on, without trailing
    /// commas.
    tokens: Vec<Token<'a>>,
    /// Where the last token ends, a trailing comma included.
    end: usize,
}

impl<'a> Code<'a> {
    /// `None` when `text` has a parse error, no token, or a trailing comma
    /// where the language allows none.
    fn read(text: &'a str, wrap: [&str; 2], lang: Language) -> Option<Self> {
        let unit = wrap[0].len()..text.len().checked_sub(wrap[1].len())?;
        let tree = parse_with_tree(lang, text).ok()?.tree;
        let mut code = Code {
            text,
            tree: tree.clone(),
            unit,
            shape: Vec::new(),
            comments: Vec::new(),
            tokens: Vec::new(),
            end: 0,
        };
        // Where the last token or comment ended.
        let mut at = 0;
        // A comma not yet known to be a trailing one: its place in `shape`
        // and in `tokens`, and whether a trailing comma is an error there.
        let mut comma: Option<(usize, usize, bool)> = None;
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            if !whole(node) && node.child_count() > 0 {
                if node.is_named() {
                    code.shape.push(Mark::Open(node.kind()));
                }
                cursor.goto_first_child();
                continue;
            }
            let range = node.byte_range();
            if !range.is_empty() {
                blank(text.get(at..range.start)?)?;
                at = range.end;
                code.token(node, range, &mut comma)?;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    blank(text.get(at..)?)?;
                    return (!code.tokens.is_empty()).then_some(code);
                }
                if cursor.node().is_named() {
                    code.shape.push(Mark::Close);
                }
            }
        }
    }

    fn token(
        &mut self,
        node: Node,
        range: Range<usize>,
        comma: &mut Option<(usize, usize, bool)>,
    ) -> Option<()> {
        let (kind, text) = (node.kind(), self.text.get(range.clone())?);
        if kind == "html_comment" {
            return None;
        }
        let comment = kind == "comment";
        let inside = range.start >= self.unit.start && range.end <= self.unit.end;
        if comment && self.tokens.is_empty() {
            self.comments.push(text);
            return Some(());
        }
        if !comment {
            if let Some((mark, token, error)) = comma.take() {
                if matches!(kind, ")" | "]" | "}") {
                    if error {
                        return None;
                    }
                    self.shape.remove(mark);
                    self.tokens.remove(token);
                }
            }
            let before = self.tokens.iter().rfind(|t| !t.is_comment());
            // `[a,,]` and `[,]` have holes: those commas count.
            if inside && kind == "," && before.is_some_and(|t| !matches!(t.kind, "," | "[" | "(")) {
                *comma = Some((self.shape.len(), self.tokens.len(), no_comma_after(node)));
            }
        }
        self.shape.push(Mark::Token(kind, text));
        if inside {
            self.end = range.end;
            self.tokens.push(Token {
                kind,
                text,
                range,
                jsx: node.parent().is_some_and(|p| p.kind().starts_with("jsx_")),
            });
        }
        Some(())
    }

    /// The text before the first token: blank lines, comments, indentation.
    fn lead(&self) -> &'a str {
        let start = self.tokens.first().map_or(self.unit.end, |t| t.range.start);
        self.text.get(self.unit.start..start).unwrap_or_default()
    }

    /// The white space after the last token.
    fn tail(&self) -> &'a str {
        self.text.get(self.end..self.unit.end).unwrap_or_default()
    }

    /// Whether the comments before the code are the same in `other` but for
    /// the indentation of their lines that start with `*`.
    fn lead_only_moved(&self, other: &Code) -> bool {
        let lines = |comment: &'a str| comment.split('\n').map(unindented);
        self.comments.len() == other.comments.len()
            && (self.comments.iter().zip(&other.comments))
                .all(|(a, b)| lines(a).eq(b.split('\n').map(unindented)))
    }
}

/// Whether the node is one token, whatever is in it.
fn whole(node: Node) -> bool {
    matches!(
        node.kind(),
        "string" | "template_string" | "template_literal_type" | "regex" | "comment" | "jsx_text"
    )
}

fn unindented(line: &str) -> &str {
    let text = line.trim_start_matches([' ', '\t']);
    if text.starts_with('*') {
        text
    } else {
        line
    }
}

/// Only the white space every JavaScript parser skips.
fn blank(gap: &str) -> Option<()> {
    gap.bytes()
        .all(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
        .then_some(())
}

/// Whether a trailing comma at `comma` is a syntax error the grammar lets
/// through: after a rest parameter or rest pattern, or in a setter. The
/// formatter's comma can meet the editor's new `...`.
fn no_comma_after(comma: Node) -> bool {
    let mut before = comma.prev_named_sibling();
    while let Some(node) = before.filter(|n| n.kind() == "comment") {
        before = node.prev_named_sibling();
    }
    let rest = |n: Node| n.kind() == "rest_pattern";
    let after_rest = before.is_some_and(|n| {
        rest(n) || n.kind().ends_with("_parameter") && n.named_child(0).is_some_and(rest)
    });
    let setter = || {
        let list = comma.parent().filter(|p| p.kind() == "formal_parameters");
        list.and_then(|p| p.parent()).is_some_and(|f| {
            let mut cursor = f.walk();
            let set = f.children(&mut cursor).any(|c| c.kind() == "set");
            set
        })
    };
    after_rest || setter()
}

/// Whether `x` and `y` are one code in two layouts.
fn same(x: &Code, y: &Code) -> bool {
    if x.shape != y.shape || x.tokens.len() != y.tokens.len() {
        return false;
    }
    // Comments are skipped: a line break inside or beside one counts too.
    let code = |c: &Code| -> Vec<usize> {
        let tokens = c.tokens.iter().enumerate();
        tokens
            .filter(|(_, t)| !t.is_comment())
            .map(|(i, _)| i)
            .collect()
    };
    let breaks = |c: &Code, i: usize, j: usize| {
        let gap =
            |i: usize, j: usize| Some(c.tokens.get(i)?.range.end..c.tokens.get(j)?.range.start);
        gap(i, j)
            .and_then(|gap| c.text.get(gap))
            .is_some_and(|gap| gap.contains(LINE_BREAK))
    };
    // Equal shapes hold their comments at the same places.
    code(x).windows(2).all(|pair| {
        let &[i, j] = pair else { return false };
        let (Some(a), Some(b)) = (x.tokens.get(i), x.tokens.get(j)) else {
            return false;
        };
        breaks(x, i, j) == breaks(y, i, j) || !risky(a, b)
    })
}

/// Whether a line break between `a` and `b` can end a statement, or its
/// absence can join two.
fn risky(a: &Token, b: &Token) -> bool {
    if a.jsx && b.jsx {
        return false;
    }
    let after = matches!(
        a.kind,
        "return"
            | "throw"
            | "break"
            | "continue"
            | "yield"
            | "async"
            | "type"
            | "abstract"
            | "declare"
            | "interface"
            | "namespace"
            | "module"
            | "global"
            | "asserts"
            | "get"
            | "set"
            | "static"
            | "accessor"
            | "readonly"
            | "using"
    );
    let before = match b.kind {
        "(" | "[" | "template_string" | "regex" | "/" | "!" | "++" | "--" | "as" | "satisfies"
        | "is" | "=>" => true,
        "<" => !b.jsx,
        _ => false,
    };
    let open = matches!(
        a.kind,
        "(" | "[" | "{" | "," | ";" | "=" | "=>" | "&&" | "||" | "??" | "?" | ":" | "|" | "&" | "."
    );
    after || (before && !open)
}

/// Tokens of one code and the tokens of another that replace them.
type Hunk = (Range<usize>, Range<usize>);

/// The hunks of the diff from the tokens `a` to `b`.
fn token_hunks(a: &[Token], b: &[Token]) -> Vec<Hunk> {
    let mut ids = HashMap::new();
    let mut lines = |tokens: &[Token]| {
        tokens.iter().fold(String::new(), |mut out, t| {
            let next = ids.len();
            let id = *ids.entry((t.kind, t.text.to_owned())).or_insert(next);
            let _ = writeln!(out, "{id}");
            out
        })
    };
    let (a, b) = (lines(a), lines(b));
    line::diff_ranges(&a, &b, DiffAlgorithm::Myers)
}

/// The edits that may have a line break.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lines {
    /// None.
    One,
    /// Those that [`added_statements`] can lay out.
    Statements,
    Any,
}

/// The code of `target`, from its first token to its last, with the edits
/// `hunks` whose new tokens are in `source`. `None` when an edit has a line
/// break that `lines` does not allow.
fn apply(target: &Code, source: &Code, hunks: &[Hunk], lines: Lines) -> Option<String> {
    let mut text = target.text.get(..target.end)?.to_owned();
    for (i, (from, to)) in hunks.iter().enumerate().rev() {
        let (cut, new) = if from.is_empty() {
            let (span, at_next) = beside(source, to)?;
            let at = if at_next {
                target.tokens.get(from.start)?.range.start
            } else {
                target.tokens.get(from.start.checked_sub(1)?)?.range.end
            };
            (at..at, source.text.get(span)?)
        } else if to.is_empty() {
            (beside(target, from)?.0, "")
        } else {
            (span(target, from)?, source.text.get(span(source, to)?)?)
        };
        if lines != Lines::Any && new.contains(LINE_BREAK) {
            if lines == Lines::One {
                return None;
            }
            let (at, new) = added_statements(target, source, hunks, i)?;
            text.get(at..at)?;
            text.insert_str(at, &new);
            continue;
        }
        text.get(cut.clone())?;
        text.replace_range(cut, new);
    }
    let start = target.tokens.first()?.range.start;
    text.get(start..).map(str::to_owned)
}

/// Where in `target` to add the new tokens of `hunks[i]`, and their text in the
/// indentation of `target`. `None` unless they are whole statements on lines
/// of their own, before another statement of the same block.
///
/// The diff of `a(); b();` and `a(); new(); b();` may as well say that
/// `; new()` was added as `new();`, so every such place is tried.
fn added_statements(
    target: &Code,
    source: &Code,
    hunks: &[Hunk],
    i: usize,
) -> Option<(usize, String)> {
    let (from, to) = hunks.get(i)?;
    if !from.is_empty() || to.is_empty() {
        return None;
    }
    if let Some(found) = statements_at(target, source, from.start, to) {
        return Some(found);
    }
    let equal = |a: usize, b: usize| {
        let (a, b) = (source.tokens.get(a)?, source.tokens.get(b)?);
        (a.kind == b.kind && a.text == b.text).then_some(())
    };
    // Stay clear of the edits before and after this one.
    let low = i.checked_sub(1).and_then(|i| hunks.get(i));
    let low = low.map_or(0, |(from, _)| from.end + 1);
    let high = hunks.get(i + 1);
    let high = high.map_or(target.tokens.len(), |(from, _)| from.start);
    let earlier = (1..=from.start.saturating_sub(low))
        .map_while(|by| {
            let start = to.start.checked_sub(by)?;
            equal(start, to.end - by)?;
            Some((from.start - by, start..to.end - by))
        })
        .find_map(|(at, new)| statements_at(target, source, at, &new));
    let later = || {
        (1..high.saturating_sub(from.start))
            .map_while(|by| {
                equal(to.start + by - 1, to.end + by - 1)?;
                Some((from.start + by, to.start + by..to.end + by))
            })
            .find_map(|(at, new)| statements_at(target, source, at, &new))
    };
    earlier.or_else(later)
}

/// [`added_statements`] for the tokens `new` of `source`, added before the
/// token `at` of `target`.
fn statements_at(
    target: &Code,
    source: &Code,
    at: usize,
    new: &Range<usize>,
) -> Option<(usize, String)> {
    let bytes = span(source, new)?;
    if !are_statements(source, &bytes) {
        return None;
    }
    // Another indentation would change what a line break inside a token means,
    // and can break up what a comment draws.
    let tokens = source.tokens.get(new.clone())?;
    if (tokens.iter()).any(|t| t.is_comment() || t.text.contains(LINE_BREAK)) {
        return None;
    }
    let next = target.tokens.get(at).filter(|t| t.kind != "}")?;
    let start = target.tokens.get(at.checked_sub(1)?)?.range.end;
    let gap = target.text.get(start..next.range.start)?;
    let prev = source.tokens.get(new.start.checked_sub(1)?)?.range.end;
    let before = source.text.get(prev..bytes.start)?;
    let after = source.tokens.get(new.end)?.range.start;
    let after = source.text.get(bytes.end..after)?;
    let added = source.text.get(prev..bytes.end)?;
    for gap in [gap, before, after] {
        blank(gap)?;
    }
    if added.contains('\r') || gap.contains('\r') || after.contains('\r') {
        return None;
    }
    // The formatter's gap comes after the new statements, so it must have the
    // editor's blank lines.
    let breaks = |gap: &str| gap.matches('\n').count();
    if breaks(gap) != breaks(after) {
        return None;
    }
    let indent = |gap: &str| gap.rfind('\n').map(|at| at + 1);
    let old = after.get(indent(after)?..)?;
    let wanted = gap.get(indent(gap)?..)?;
    if before.get(indent(before)?..)? != old {
        return None;
    }
    Some((start, reindented(added, old, wanted)?))
}

/// Whether `bytes` are one or more whole statements of one block.
fn are_statements(code: &Code, bytes: &Range<usize>) -> bool {
    let root = code.tree.root_node();
    let around = root.descendant_for_byte_range(bytes.start, bytes.end);
    let block = std::iter::successors(around, |n| n.parent())
        .find(|n| n.kind() == "statement_block" && n.byte_range() != *bytes);
    block.is_some_and(|block| {
        let mut cursor = block.walk();
        let (mut starts, mut ends) = (false, false);
        for node in block.named_children(&mut cursor) {
            starts |= node.start_byte() == bytes.start;
            ends |= node.end_byte() == bytes.end;
        }
        starts && ends
    })
}

/// `text` with the indentation of its lines scaled as from `old` to `new`.
/// `None` when a line has no exact indentation in the new scale.
fn reindented(text: &str, old: &str, new: &str) -> Option<String> {
    if old == new {
        return Some(text.to_owned());
    }
    let spaces = |indent: &str| indent.bytes().all(|c| c == b' ').then_some(indent.len());
    let (old, new) = (spaces(old)?, spaces(new)?);
    if old == 0 || new == 0 {
        return None;
    }
    let mut lines = text.split('\n');
    // What is left of the line before.
    let mut out = lines.next()?.to_owned();
    for line in lines {
        out.push('\n');
        let code = line.trim_start();
        if code.is_empty() {
            continue;
        }
        let indent = spaces(line.get(..line.len() - code.len())?)? * new;
        if indent % old != 0 {
            return None;
        }
        out.push_str(&" ".repeat(indent / old));
        out.push_str(code);
    }
    Some(out)
}

/// Where the tokens of a hunk are in the text.
fn span(code: &Code, hunk: &Range<usize>) -> Option<Range<usize>> {
    let first = code.tokens.get(hunk.start)?;
    let last = code.tokens.get(hunk.end.checked_sub(1)?)?;
    Some(first.range.start..last.range.end)
}

/// [`span`] with the space on one side, for tokens added or removed, and
/// whether they stay with the token after them (`true`) or the one before.
/// They stay with the next one when they touch only it (the `...` of
/// `, ...b`), or come first in brackets (the `await` of `(await f())`).
fn beside(code: &Code, hunk: &Range<usize>) -> Option<(Range<usize>, bool)> {
    let tokens = span(code, hunk)?;
    let prev = code.tokens.get(hunk.start.checked_sub(1)?)?;
    let first = code.tokens.get(hunk.start)?;
    let touches = prev.range.end == tokens.start;
    let opened = matches!(prev.kind, "(" | "[" | "{");
    if let Some(next) = code.tokens.get(hunk.end) {
        let closed = matches!(next.kind, ")" | "]" | "}" | "," | ";");
        let gap = code.text.get(tokens.end..next.range.start)?;
        let forward = opened || (!touches && gap.is_empty());
        // The gap can hold a trailing comma.
        if forward && !closed && first.kind != "," && blank(gap).is_some() {
            return Some((tokens.start..next.range.start, true));
        }
    }
    Some((prev.range.end..tokens.end, false))
}

/// The merge when both sides edited different places, and one of them, the
/// formatter, also moved line breaks. The other's layout must be the base's.
fn both_edited(
    base: &Code,
    [ours, theirs]: [&Code; 2],
    wrap: [&str; 2],
    lang: Language,
) -> Option<String> {
    let ho = token_hunks(&base.tokens, &ours.tokens);
    let ht = token_hunks(&base.tokens, &theirs.tokens);
    if ho.is_empty() || ht.is_empty() {
        // Only the layout differs, where it can change the meaning.
        return None;
    }
    let (formatter, hf, editor, he) = match (layout(base, ours, &ho)?, layout(base, theirs, &ht)?) {
        (Layout::Reflowed, Layout::Same) => (ours, ho, theirs, ht),
        (Layout::Same, Layout::Reflowed) => (theirs, ht, ours, ho),
        _ => return None,
    };
    let sides = [(formatter, hf.as_slice()), (editor, he.as_slice())];
    if !names(base, formatter, &hf).is_disjoint(&names(base, editor, &he)) || !apart(base, sides)? {
        return None;
    }
    let body = apply(formatter, editor, &shifted(&he, &hf)?, Lines::One)?;
    let merged = enclose(base, formatter, editor, &body, wrap)?;
    // The same merge in the editor's layout, to compare with.
    let body = apply(editor, formatter, &shifted(&hf, &he)?, Lines::Any)?;
    let check = enclose(base, formatter, editor, &body, wrap)?;
    let code = Code::read(&merged, wrap, lang)?;
    let got = code.tokens.iter().map(|t| (t.kind, t.text));
    if !got.eq(with_edits(base, sides)?) || !same(&code, &Code::read(&check, wrap, lang)?) {
        return None;
    }
    unwrapped(&merged, wrap)
}

/// The white space between the tokens a side left alone, against the base's.
enum Layout {
    Same,
    /// A line break came or went.
    Reflowed,
    /// Anything else, such as another indentation.
    Moved,
}

fn layout(base: &Code, side: &Code, hunks: &[Hunk]) -> Option<Layout> {
    let gap = |code: &Code, i: usize| -> Option<Range<usize>> {
        Some(code.tokens.get(i)?.range.end..code.tokens.get(i + 1)?.range.start)
    };
    let mut layout = Layout::Same;
    // Where the unchanged tokens before the next hunk start.
    let (mut b, mut s) = (0, 0);
    let end = (
        base.tokens.len()..base.tokens.len(),
        side.tokens.len()..side.tokens.len(),
    );
    for (from, to) in hunks.iter().chain([&end]) {
        for i in 0..from.start.checked_sub(b)?.saturating_sub(1) {
            let old = base.text.get(gap(base, b + i)?)?;
            let new = side.text.get(gap(side, s + i)?)?;
            if old.contains(LINE_BREAK) != new.contains(LINE_BREAK) {
                return Some(Layout::Reflowed);
            }
            if old != new {
                layout = Layout::Moved;
            }
        }
        (b, s) = (from.end, to.end);
    }
    Some(layout)
}

/// Every name in the tokens a side removed and added. A string can name a
/// member, and a template holds code.
fn names<'a>(base: &Code<'a>, side: &Code<'a>, hunks: &[Hunk]) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    for (from, to) in hunks {
        let old = base.tokens.get(from.clone()).unwrap_or_default();
        let new = side.tokens.get(to.clone()).unwrap_or_default();
        for token in old.iter().chain(new) {
            match token.kind {
                "string" => {
                    names.insert(token.text.trim_matches(['"', '\'']));
                }
                "template_string" | "template_literal_type" => {
                    let word = |c: char| !c.is_alphanumeric() && !matches!(c, '_' | '$');
                    let words = token.text.split(word);
                    // `${` leaves a `$` of its own.
                    names.extend(words.filter(|w| !matches!(*w, "" | "$")));
                }
                kind if kind.contains("identifier") => {
                    names.insert(token.text);
                }
                _ => {}
            }
        }
    }
    names
}

/// Whether something unchanged lies between any two neighbouring edits of
/// different sides.
fn apart(base: &Code, sides: [(&Code, &[Hunk]); 2]) -> Option<bool> {
    let mut edits: Vec<(&Range<usize>, usize)> = Vec::new();
    for (side, (_, hunks)) in sides.iter().enumerate() {
        edits.extend(hunks.iter().map(|(from, _)| (from, side)));
    }
    edits.sort_by_key(|(from, _)| (from.start, from.end));
    let anchors = Anchor::all(base);
    for pair in edits.windows(2) {
        let &[(a, x), (b, y)] = pair else { return None };
        if x != y
            && !anchors
                .iter()
                .any(|n| n.between(a, b) && n.unchanged(base, sides).is_some())
        {
            return Some(false);
        }
    }
    Some(true)
}

/// A statement, member or JSX element of the base.
struct Anchor<'t> {
    node: Node<'t>,
    /// Its tokens, and those of the body it is directly in.
    tokens: Range<usize>,
    body: Range<usize>,
}

impl<'t> Anchor<'t> {
    fn all(base: &'t Code) -> Vec<Self> {
        let tokens = |node: Node| {
            let before = |at: usize| base.tokens.partition_point(|t| t.range.start < at);
            before(node.start_byte())..before(node.end_byte())
        };
        let mut found = Vec::new();
        let mut todo = vec![base.tree.root_node()];
        while let Some(body) = todo.pop() {
            let jsx = body.kind() == "jsx_element";
            let holds = jsx
                || matches!(
                    body.kind(),
                    "program" | "statement_block" | "class_body" | "interface_body" | "object_type"
                );
            let mut cursor = body.walk();
            for node in body.named_children(&mut cursor) {
                todo.push(node);
                let element = matches!(node.kind(), "jsx_element" | "jsx_self_closing_element");
                if holds && node.kind() != "comment" && (element || !jsx) {
                    found.push(Anchor {
                        node,
                        tokens: tokens(node),
                        body: tokens(body),
                    });
                }
            }
        }
        found
    }

    /// Whether it is between the edits `a` and `b` of one body.
    fn between(&self, a: &Range<usize>, b: &Range<usize>) -> bool {
        // Tokens added at the edge of the body can be outside of it.
        let inside = |edit: &Range<usize>| {
            let edge = usize::from(edit.is_empty());
            edit.start >= self.body.start + edge && edit.end + edge <= self.body.end
        };
        !self.tokens.is_empty()
            && a.end <= self.tokens.start
            && self.tokens.end <= b.start
            && inside(a)
            && inside(b)
    }

    /// `Some` when both sides have it once, at the same place in the tree.
    /// With a second copy the diff can have taken one for the other.
    fn unchanged(&self, base: &Code, sides: [(&Code, &[Hunk]); 2]) -> Option<()> {
        let run = base.tokens.get(self.tokens.clone())?;
        let place = place(base, &self.tokens, self.node.kind())?;
        let none: &[Hunk] = &[];
        for (code, hunks) in [(base, none), sides[0], sides[1]] {
            let copies = code.tokens.windows(run.len()).filter(|w| {
                let mut pairs = w.iter().zip(run);
                pairs.all(|(x, y)| x.kind == y.kind && x.text == y.text)
            });
            let at = moved(&self.tokens, hunks)?;
            if copies.count() != 1 || place != self::place(code, &at, self.node.kind())? {
                return None;
            }
        }
        Some(())
    }
}

/// The kinds of the nodes around the node of `kind` that is these tokens.
fn place(code: &Code, tokens: &Range<usize>, kind: &str) -> Option<Vec<&'static str>> {
    let bytes = span(code, tokens)?;
    let root = code.tree.root_node();
    let mut node = root.descendant_for_byte_range(bytes.start, bytes.end)?;
    while node.byte_range() == bytes && node.kind() != kind {
        node = node.parent()?;
    }
    if node.byte_range() != bytes {
        return None;
    }
    let around = std::iter::successors(node.parent(), |n| n.parent());
    Some(around.filter(Node::is_named).map(|n| n.kind()).collect())
}

/// Where tokens of the base are after `hunks`. `None` when a hunk overlaps
/// them.
fn moved(tokens: &Range<usize>, hunks: &[Hunk]) -> Option<Range<usize>> {
    let (mut added, mut removed) = (0, 0);
    for (from, to) in hunks {
        if from.end <= tokens.start {
            added += to.len();
            removed += from.len();
        } else if from.start < tokens.end {
            return None;
        }
    }
    let at = |i: usize| (i + added).checked_sub(removed);
    Some(at(tokens.start)?..at(tokens.end)?)
}

/// The edits `hunks` of the base, for the base with the edits `others`.
fn shifted(hunks: &[Hunk], others: &[Hunk]) -> Option<Vec<Hunk>> {
    let shift = |(from, to): &Hunk| Some((moved(from, others)?, to.clone()));
    hunks.iter().map(shift).collect()
}

/// The base's tokens with the edits of both sides.
fn with_edits<'a>(
    base: &Code<'a>,
    sides: [(&Code<'a>, &[Hunk]); 2],
) -> Option<Vec<(&'static str, &'a str)>> {
    let mut edits: Vec<(&Hunk, &Code<'a>)> = Vec::new();
    for (code, hunks) in sides {
        edits.extend(hunks.iter().map(|hunk| (hunk, code)));
    }
    edits.sort_by_key(|((from, _), _)| (from.start, from.end));
    let mut tokens = Vec::new();
    let mut add = |code: &Code<'a>, range: Range<usize>| {
        tokens.extend(code.tokens.get(range)?.iter().map(|t| (t.kind, t.text)));
        Some(())
    };
    let mut at = 0;
    for ((from, to), code) in edits {
        add(base, at..from.start)?;
        add(code, to.clone())?;
        at = from.end;
    }
    add(base, at..base.tokens.len())?;
    Some(tokens)
}

/// The merge when neither side has the base's tokens: one side must have them
/// but for soft punctuation. The base and the editor's code get the
/// formatter's punctuation, and then merge like any other layout.
fn repunctuated(
    base: &Code,
    [ours, theirs]: [&Code; 2],
    wrap: [&str; 2],
    lang: Language,
) -> Option<String> {
    let bones = Bones::read(base)?;
    let (o, t) = (Bones::read(ours)?, Bones::read(theirs)?);
    let (formatter, new, editor, edited) = match (bones.marks == o.marks, bones.marks == t.marks) {
        (true, false) => (ours, o, theirs, t),
        (false, true) => (theirs, t, ours, o),
        _ => return None,
    };
    let changes = bones.changes(&new, formatter)?;
    let moved = bones.follow(&changes, &edited)?;
    let (b, e) = (
        bones.punctuate(base, &changes)?,
        edited.punctuate(editor, &moved)?,
    );
    let (b, e) = (Code::read(&b, wrap, lang)?, Code::read(&e, wrap, lang)?);
    let safe = same(&b, formatter)
        && !same(&b, &e)
        && Bones::read(&b)?.marks == bones.marks
        && Bones::read(&e)?.marks == edited.marks;
    if !safe {
        return None;
    }
    finish(&b, formatter, &e, wrap, lang)
}

/// What the punctuation at a slot becomes.
type Changes<'a> = BTreeMap<usize, Option<&'a str>>;

/// Code without its soft punctuation, which a formatter may add or remove:
/// the leading `|` of a union type, one `;` or `,` after a member of an
/// interface or object type, and parentheses directly around JSX that is
/// returned, assigned or the body of an arrow function.
struct Bones<'a> {
    /// Like [`Code::shape`]. Equal marks are one code but for soft
    /// punctuation, trailing commas and white space.
    marks: Vec<Mark<'a>>,
    /// The other tokens, from the first that is not a comment on.
    tokens: Vec<Token<'a>>,
    /// The soft punctuation by slot: how many of `tokens` are before it.
    soft: BTreeMap<usize, (&'a str, Range<usize>)>,
}

impl<'a> Bones<'a> {
    /// `None` when two soft tokens share a slot.
    fn read(code: &Code<'a>) -> Option<Self> {
        let mut bones = Bones {
            marks: Vec::new(),
            tokens: Vec::new(),
            soft: BTreeMap::new(),
        };
        let mut members = Members::default();
        // The place in `marks` and `tokens` of what may be a trailing comma.
        let mut comma: Option<(usize, usize)> = None;
        let mut cursor = code.tree.walk();
        loop {
            let node = cursor.node();
            if !whole(node) && node.child_count() > 0 {
                if members.unseparated.remove(&node.start_byte()) {
                    bones.marks.push(Mark::Token("no separator", ""));
                }
                members.read(node);
                if node.is_named() && !is_soft(node, code.text) {
                    bones.marks.push(Mark::Open(node.kind()));
                }
                cursor.goto_first_child();
                continue;
            }
            if !node.byte_range().is_empty() {
                bones.token(node, code, &members, &mut comma)?;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return Some(bones);
                }
                let node = cursor.node();
                if node.is_named() && !is_soft(node, code.text) {
                    bones.marks.push(Mark::Close);
                }
            }
        }
    }

    fn token(
        &mut self,
        node: Node,
        code: &Code<'a>,
        members: &Members,
        comma: &mut Option<(usize, usize)>,
    ) -> Option<()> {
        let (kind, range) = (node.kind(), node.byte_range());
        let text = code.text.get(range.clone())?;
        let comment = kind == "comment";
        if comment && self.tokens.is_empty() {
            // `Code::lead_only_moved` compares these.
            return Some(());
        }
        let soft = match kind {
            "|" => node
                .parent()
                .is_some_and(|p| p.start_byte() == range.start && is_soft(p, code.text)),
            "(" | ")" => node.parent().is_some_and(|p| is_soft(p, code.text)),
            "," | ";" => members.separators.contains(&range.start),
            _ => false,
        };
        if soft {
            *comma = None;
            let taken = self.soft.insert(self.tokens.len(), (text, range));
            return taken.is_none().then_some(());
        }
        let inside = range.start >= code.unit.start && range.end <= code.unit.end;
        if !comment {
            if let Some((mark, token)) = comma.take() {
                if matches!(kind, ")" | "]" | "}") {
                    self.marks.remove(mark);
                    self.tokens.remove(token);
                }
            }
            // The commas `Code::token` may leave out, but for one after a
            // mapped type, which is an error.
            let before = self.tokens.iter().rfind(|t| !t.is_comment());
            if inside
                && !members.commas.contains(&range.start)
                && kind == ","
                && before.is_some_and(|t| !matches!(t.kind, "," | "[" | "("))
            {
                *comma = Some((self.marks.len(), self.tokens.len()));
            }
        }
        self.marks.push(Mark::Token(kind, text));
        if inside {
            self.tokens.push(Token {
                kind,
                text,
                range,
                jsx: false,
            });
        }
        Some(())
    }

    fn soft_at(&self, slot: usize) -> Option<&'a str> {
        self.soft.get(&slot).map(|(text, _)| *text)
    }

    /// What `new`, the bones of `formatter`, changed. `None` when a `,` and a
    /// `;` were swapped inside a line: only a member on a line of its own is
    /// taken for a formatter's work.
    fn changes(&self, new: &Bones<'a>, formatter: &Code) -> Option<Changes<'a>> {
        let mut changes = Changes::new();
        for &slot in self.soft.keys().chain(new.soft.keys()) {
            let (from, to) = (self.soft_at(slot), new.soft_at(slot));
            if from == to {
                continue;
            }
            if from.is_some() && to.is_some() {
                let end = new.soft.get(&slot)?.1.end;
                let next = new.tokens.get(slot..)?.iter().find(|t| !t.is_comment())?;
                if !(formatter.text.get(end..next.range.start)?).contains(LINE_BREAK) {
                    return None;
                }
            }
            changes.insert(slot, to);
        }
        Some(changes)
    }

    /// The changes at the slots of `edited`. `None` when the edit touches one.
    fn follow<'c>(&self, changes: &Changes<'c>, edited: &Bones) -> Option<Changes<'c>> {
        let hunks = token_hunks(&self.tokens, &edited.tokens);
        let mut moved = Changes::new();
        for (&slot, &to) in changes {
            let mut at = slot;
            for (from, to) in &hunks {
                if from.start <= slot && slot <= from.end {
                    return None;
                }
                if from.end < slot {
                    at = (at + to.len()).checked_sub(from.len())?;
                }
            }
            if edited.soft_at(at) != self.soft_at(slot) {
                return None;
            }
            moved.insert(at, to);
        }
        Some(moved)
    }

    /// The text of `code`, whose bones these are, with `changes`.
    fn punctuate(&self, code: &Code, changes: &Changes) -> Option<String> {
        let mut text = code.text.to_owned();
        for (&slot, &to) in changes.iter().rev() {
            let old = self.soft.get(&slot);
            let (cut, new) = match (old, to) {
                (Some((_, range)), Some(to)) => (range.clone(), to),
                (Some((old, range)), None) => {
                    let prev = self.tokens.get(slot.checked_sub(1)?)?.range.end;
                    let next = self.tokens.get(slot..)?.iter().find(|t| !t.is_comment())?;
                    let gap = code.text.get(range.end..next.range.start)?;
                    match *old {
                        // The space goes too: `return (\n<a/>)` must not
                        // become `return\n<a/>`.
                        "(" | "|" => {
                            let space = gap.len() - gap.trim_start().len();
                            (range.start..range.end + space, "")
                        }
                        ")" => (prev..range.end, ""),
                        // Members need a line break or a separator.
                        _ if next.kind == "}" || gap.contains(LINE_BREAK) => (range.clone(), ""),
                        _ => (range.clone(), "\n"),
                    }
                }
                (None, Some(to)) => {
                    let at = if matches!(to, "(" | "|") {
                        self.tokens.get(slot)?.range.start
                    } else {
                        self.tokens.get(slot.checked_sub(1)?)?.range.end
                    };
                    (at..at, if to == "|" { "| " } else { to })
                }
                (None, None) => return None,
            };
            text.get(cut.clone())?;
            text.replace_range(cut, new);
        }
        Some(text)
    }
}

/// Whether the node is there only for soft punctuation: the union type of a
/// leading `|`, or parentheses around JSX.
fn is_soft(node: Node, text: &str) -> bool {
    match node.kind() {
        "union_type" => leading_bar(node),
        "parenthesized_expression" => around_jsx(node, text),
        _ => false,
    }
}

/// `| A | B` is the union of `| A` and `B`: whether `union` is that first
/// one, at the start of a whole type.
fn leading_bar(union: Node) -> bool {
    if !union.child(0).is_some_and(|c| c.kind() == "|") {
        return false;
    }
    let mut first = union;
    while let Some(parent) = first.parent().filter(|p| {
        matches!(p.kind(), "union_type" | "intersection_type") && p.child(0) == Some(first)
    }) {
        first = parent;
    }
    let mut before = first.prev_sibling();
    while let Some(comment) = before.filter(|n| n.kind() == "comment") {
        before = comment.prev_sibling();
    }
    before.is_some_and(|n| {
        matches!(
            n.kind(),
            "=" | ":" | "?" | "?:" | "<" | "(" | "[" | "," | "=>" | "extends" | "as" | "satisfies"
        )
    })
}

/// Whether the parentheses hold JSX alone, without a comment, and are
/// returned, assigned or the body of an arrow function.
fn around_jsx(parens: Node, text: &str) -> bool {
    let jsx = parens.child_count() == 3
        && parens
            .child(1)
            .is_some_and(|c| matches!(c.kind(), "jsx_element" | "jsx_self_closing_element"));
    let placed = |parent: Node| {
        let field = match parent.kind() {
            "return_statement" => return true,
            "variable_declarator" => "value",
            "assignment_expression" => "right",
            "arrow_function" => "body",
            _ => return false,
        };
        parent.child_by_field_name(field) == Some(parens)
    };
    // What could go on after the JSX, but not after the parenthesis.
    let goes_on = || {
        let after = text.get(parens.end_byte()..).unwrap_or_default();
        after
            .trim_start()
            .starts_with(['(', '[', '`', '<', '/', '+', '-', '.'])
    };
    jsx && parens.parent().is_some_and(placed) && !goes_on()
}

/// The members of the interfaces and object types read so far.
#[derive(Default)]
struct Members {
    /// Where a soft `;` or `,` is.
    separators: HashSet<usize>,
    /// Where a `,` is that means something, such as an error.
    commas: HashSet<usize>,
    /// Where a member starts that has no separator before it, and would mean
    /// something else with one: `get` on the line before `foo: T`.
    unseparated: HashSet<usize>,
}

impl Members {
    fn read(&mut self, body: Node) {
        if !matches!(body.kind(), "object_type" | "interface_body")
            || !body.child(0).is_some_and(|c| c.kind() == "{")
        {
            return;
        }
        let mut cursor = body.walk();
        // The member before, and whether a comment came after it.
        let mut before: Option<(Node, bool)> = None;
        for node in body.children(&mut cursor) {
            match node.kind() {
                "comment" => before = before.map(|(member, _)| (member, true)),
                kind @ ("," | ";") => {
                    let soft = before.take().is_some_and(|(member, comment)| {
                        !comment && (kind == ";" || !is_mapped(member))
                    });
                    if kind == "," && !soft {
                        self.commas.insert(node.start_byte());
                    } else if soft {
                        self.separators.insert(node.start_byte());
                    }
                }
                _ if node.is_named() => {
                    if before.is_some_and(|(member, _)| !can_follow(member, node)) {
                        self.unseparated.insert(node.start_byte());
                    }
                    before = Some((node, false));
                }
                _ => {}
            }
        }
    }
}

/// `[K in T]: U` takes a `;` after it, but no `,`.
fn is_mapped(member: Node) -> bool {
    let mut cursor = member.walk();
    let mapped = member
        .children(&mut cursor)
        .any(|c| c.kind() == "mapped_type_clause");
    mapped
}

/// Whether a line break alone surely separates the two members.
fn can_follow(member: Node, next: Node) -> bool {
    let ends = (member.child_count().checked_sub(1))
        .and_then(|last| member.child(last as _))
        .is_some_and(|c| c.kind() == "type_annotation");
    let mut first = next;
    while let Some(child) = first.child(0).filter(|_| !whole(first)) {
        first = child;
    }
    ends && matches!(
        first.kind(),
        "property_identifier" | "string" | "number" | "readonly"
    )
}
