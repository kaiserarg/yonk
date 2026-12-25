//! JavaScript, TypeScript or JSX that one side only laid out differently (a
//! formatter ran), where the other side edited it.
//!
//! One side, the formatter, must have the base's tokens in the base's tree:
//! only white space between tokens and trailing commas may differ, and no line
//! break may come or go where it can change the meaning. The other side, the
//! editor, must not. The editor's token edits are then written into the
//! formatter's text.
//!
//! Tokens come from the parser. Strings, templates, regular expressions,
//! comments and JSX text are one token each, spaces included. The one
//! exception is the indentation of the lines of a comment before the code.
//!
//! The result is parsed again, and must be the editor's code in another
//! layout. Every doubt answers `None`, which leaves the conflict.

use super::line::{self, DiffAlgorithm};
use crate::parse::parse_with_tree;
use crate::{EntityKind, Language};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use tree_sitter::Node;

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
        _ => return None,
    };
    if only_reindented(&base, formatter) {
        return None;
    }

    let lead = pick(base.lead(), formatter.lead(), editor.lead())?;
    if lead != editor.lead() && !base.lead_only_moved(formatter) {
        return None;
    }
    let tail = pick(base.tail(), formatter.tail(), editor.tail())?;
    let body = apply(formatter, editor)?;
    let merged = format!("{}{lead}{body}{tail}{}", wrap[0], wrap[1]);
    if !same(&Code::read(&merged, wrap, lang)?, editor) {
        return None;
    }
    let inner = merged.strip_prefix(wrap[0])?.strip_suffix(wrap[1])?;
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
            let whole = matches!(
                node.kind(),
                "string"
                    | "template_string"
                    | "template_literal_type"
                    | "regex"
                    | "comment"
                    | "jsx_text"
            );
            if !whole && node.child_count() > 0 {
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

/// The formatter's code, from its first token to its last, with the editor's
/// token edits.
fn apply(formatter: &Code, editor: &Code) -> Option<String> {
    let mut ids = HashMap::new();
    let mut lines = |code: &Code<'_>| {
        code.tokens.iter().fold(String::new(), |mut out, t| {
            let next = ids.len();
            let id = *ids.entry((t.kind, t.text.to_owned())).or_insert(next);
            let _ = writeln!(out, "{id}");
            out
        })
    };
    let (a, b) = (lines(formatter), lines(editor));
    let mut text = formatter.text.get(..formatter.end)?.to_owned();
    for (from, to) in line::diff_ranges(&a, &b, DiffAlgorithm::Myers)
        .into_iter()
        .rev()
    {
        let (cut, new) = if from.is_empty() {
            let (span, at_next) = beside(editor, &to)?;
            let at = if at_next {
                formatter.tokens.get(from.start)?.range.start
            } else {
                formatter.tokens.get(from.start.checked_sub(1)?)?.range.end
            };
            (at..at, editor.text.get(span)?)
        } else if to.is_empty() {
            (beside(formatter, &from)?.0, "")
        } else {
            (
                span(formatter, &from)?,
                editor.text.get(span(editor, &to)?)?,
            )
        };
        if new.contains(LINE_BREAK) {
            return None;
        }
        text.get(cut.clone())?;
        text.replace_range(cut, new);
    }
    let start = formatter.tokens.first()?.range.start;
    text.get(start..).map(str::to_owned)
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
