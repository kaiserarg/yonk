//! JavaScript, TypeScript or JSX that one side only laid out differently (a
//! formatter ran), where the other side edited it.
//!
//! One side, the formatter, must have the base's tokens in the base's tree:
//! only white space between tokens and trailing commas may differ, and no line
//! break may come or go where it can change the meaning. The other side, the
//! editor, must not. The editor's token edits are then written into the
//! formatter's text. An edit may span lines only when it adds whole code (see
//! [`added_lines`]): statements before another one or a JSX element between two
//! others, which get the formatter's indentation, or arguments of a call after
//! another one, which go on its line.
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
//! When all of that finds no merge, a second pass looks again and also ignores
//! what JSX and templates ignore (the `loose` of [`Code::build`]):
//!
//! - white space in JSX text that is not on the page, see [`jsx_text_key`];
//! - white space between the tokens in `${...}`, see [`template_key`];
//! - parentheses that the formatter added, on lines of their own, around JSX
//!   after `&&` or in a branch of `? :`, see [`Bones::changes`].
//!
//! The editor may not have touched any of it, see [`untouched`].
//!
//! The editor may also have moved line breaks of its own. When its edits cannot
//! be written into the formatter's text, its code is the result as it is, and
//! only the white space is merged, gap by gap (see [`both_laid_out`]).
//!
//! The formatter may also have edited code, far from the editor's edits: an
//! unchanged statement, member or JSX element must lie between any two edits
//! of different sides, and the edits may not share a name (see
//! [`both_edited`]).
//!
//! Before all of that, parentheses that both sides removed are taken out of the
//! base too: a pair that is a whole branch of `? :` or the whole right side of
//! `&&`, where the rest of that expression is the same code in all three
//! versions, once in each, and the tree is the same without the pair (see
//! [`without_shared_parens`]).

use super::line::{self, DiffAlgorithm};
use crate::parse::parse_with_tree;
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// What a method is wrapped in, since it does not parse on its own.
const CLASS: [&str; 2] = ["class _ {\n", "}\n"];

/// What a unit is wrapped in when it starts with the `}` of the type above it,
/// whose members are units of their own.
const TYPE: [&str; 2] = ["interface _ {\n", ""];

/// JavaScript also ends a line at a carriage return alone.
const LINE_BREAK: [char; 2] = ['\n', '\r'];

pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    _opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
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
    } else if texts
        .iter()
        .zip(files)
        .all(|(text, file)| closes_type(text, file, lang))
    {
        TYPE
    } else {
        ["", ""]
    };
    let [mut b, o, t] = texts.map(|text| format!("{}{text}{}", wrap[0], wrap[1]));
    let mut trees = [parsed(&b, lang)?, parsed(&o, lang)?, parsed(&t, lang)?];
    if let Some((text, tree)) = without_shared_parens([&b, &o, &t], &trees, lang) {
        b = text;
        trees[0] = tree;
        // A side that did nothing else has no edit left.
        if b == o {
            return unwrapped(&t, wrap);
        }
        if b == t {
            return unwrapped(&o, wrap);
        }
    }
    let read = |loose| {
        let [x, y, z] = &trees;
        Some([
            Code::build(&b, x, wrap, loose)?,
            Code::build(&o, y, wrap, loose)?,
            Code::build(&t, z, wrap, loose)?,
        ])
    };
    let [base, ours, theirs] = read(false)?;
    let sides = [&ours, &theirs];
    if let Some(pair) = one_laid_out(&base, sides) {
        // When both have the base's code, either can be the editor.
        let editor = usize::from(!same(&base, &theirs));
        return pair
            .and_then(|pair| laid_out(&base, pair, wrap, lang))
            .or_else(|| both_laid_out(&base, sides, editor, wrap, lang));
    }
    repunctuated(&base, sides, wrap, lang)
        .or_else(|| both_edited(&base, sides, wrap, lang))
        .or_else(|| {
            // Without a template or JSX the second pass sees the same.
            let more = |text: &String| ["${", "</", "/>"].iter().any(|s| text.contains(s));
            if ![&b, &o, &t].into_iter().any(more) {
                return None;
            }
            let [base, ours, theirs] = read(true)?;
            let sides = [&ours, &theirs];
            match one_laid_out(&base, sides) {
                Some(sides) => laid_out(&base, sides?, wrap, lang),
                None => repunctuated(&base, sides, wrap, lang),
            }
        })
}

/// Whether `text` starts with a lone `}` that ends an interface or an object
/// type of `file`. The unit alone does not say what the brace closes.
fn closes_type(text: &str, file: &str, lang: Language) -> bool {
    if !(text.starts_with("}\n") || text.starts_with("}\r\n")) {
        return false;
    }
    let mut places = file.match_indices(text);
    let (Some((at, _)), None) = (places.next(), places.next()) else {
        return false;
    };
    let Some(tree) = parsed(file, lang) else {
        return false;
    };
    let brace = tree.root_node().descendant_for_byte_range(at, at + 1);
    brace.and_then(|brace| brace.parent()).is_some_and(|body| {
        let owner = body.parent().map(|owner| owner.kind());
        !body.has_error()
            && matches!(
                (body.kind(), owner),
                (
                    "interface_body" | "object_type",
                    Some("interface_declaration")
                ) | ("object_type", Some("type_alias_declaration"))
            )
    })
}

fn parsed(text: &str, lang: Language) -> Option<Tree> {
    Some(parse_with_tree(lang, text).ok()?.tree)
}

/// The base without the parentheses that both sides removed, and its tree.
/// `None` when there are none, or when the base would be other code.
fn without_shared_parens(
    [b, o, t]: [&str; 3],
    trees: &[Tree; 3],
    lang: Language,
) -> Option<(String, Tree)> {
    let base = Outline::read(b, &trees[0])?;
    if base.pairs.is_empty() {
        return None;
    }
    let sides = [Outline::read(o, &trees[1])?, Outline::read(t, &trees[2])?];
    let parents: BTreeSet<usize> = base.pairs.iter().map(|pair| pair.parent).collect();
    let mut taken = BTreeSet::new();
    for parent in parents {
        taken.extend(base.shared(parent, &sides).unwrap_or_default());
    }
    if taken.is_empty() {
        return None;
    }
    let blank = [' ', '\t', '\r', '\n'];
    let mut cuts = Vec::new();
    for &i in &taken {
        let Pair { open, close, .. } = base.pairs.get(i)?;
        let after = b.get(open.end..)?;
        let space = after.len() - after.trim_start_matches(blank).len();
        cuts.push(open.start..open.end + space);
        let before = b.get(..close.start)?.trim_end_matches(blank).len();
        cuts.push(before..close.end);
    }
    cuts.sort_by_key(|cut| cut.start);
    let mut text = b.to_owned();
    for cut in cuts.into_iter().rev() {
        text.get(cut.clone())?;
        text.replace_range(cut, "");
    }
    let tree = parsed(&text, lang)?;
    let new = Outline::read(&text, &tree)?;
    let place = |pair: &Pair| (pair.parent, pair.inside.clone());
    let left = base.pairs.iter().enumerate();
    let left = left.filter(|(i, _)| !taken.contains(i));
    let same = new.marks == base.marks
        && new.nodes == base.nodes
        && left
            .map(|(_, pair)| place(pair))
            .eq(new.pairs.iter().map(place));
    same.then_some((text, tree))
}

/// The code of one version for [`without_shared_parens`].
#[derive(Default)]
struct Outline<'a> {
    /// The tokens and named nodes without `pairs`, trailing commas and the
    /// white space that means nothing.
    marks: Vec<Mark<'a>>,
    /// The marks of each `? :` and `&&` expression, in the order they start.
    nodes: Vec<Range<usize>>,
    /// The parentheses that are a whole branch or right side of one of `nodes`
    /// and have no comment directly in them.
    pairs: Vec<Pair>,
}

struct Pair {
    /// Its place in [`Outline::nodes`].
    parent: usize,
    /// The marks between the parentheses.
    inside: Range<usize>,
    /// Where the parentheses are in the text.
    open: Range<usize>,
    close: Range<usize>,
}

impl<'a> Outline<'a> {
    fn read(text: &'a str, tree: &Tree) -> Option<Self> {
        let mut outline = Outline::default();
        // For each node around the cursor: its place in `nodes` or in `pairs`.
        let mut around: Vec<(Option<usize>, Option<usize>)> = Vec::new();
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            if !whole(node) && node.child_count() > 0 {
                let field = cursor.field_name();
                let parent = around.last().and_then(|(node, _)| *node);
                let pair = parent.filter(|_| {
                    node.kind() == "parenthesized_expression"
                        && node.child_count() == 3
                        && match field {
                            Some("consequence" | "alternative") => true,
                            Some("right") => !needs_parens(node),
                            _ => false,
                        }
                });
                let at = outline.marks.len();
                if let Some(parent) = pair {
                    around.push((None, Some(outline.pairs.len())));
                    outline.pairs.push(Pair {
                        parent,
                        inside: at..at,
                        open: node.child(0)?.byte_range(),
                        close: node.child(2)?.byte_range(),
                    });
                } else {
                    let holds = holds_pairs(node);
                    around.push((holds.then_some(outline.nodes.len()), None));
                    if holds {
                        outline.nodes.push(at..at);
                    }
                    if node.is_named() {
                        outline.marks.push(Mark::Open(node.kind()));
                    }
                }
                cursor.goto_first_child();
                continue;
            }
            let of_pair = matches!(around.last(), Some((_, Some(_))));
            if !(of_pair && matches!(node.kind(), "(" | ")")) {
                outline.token(node, text)?;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return Some(outline);
                }
                let (node, pair) = around.pop()?;
                if let Some(pair) = pair {
                    outline.pairs.get_mut(pair)?.inside.end = outline.marks.len();
                    continue;
                }
                if cursor.node().is_named() {
                    outline.marks.push(Mark::Close);
                }
                if let Some(node) = node {
                    outline.nodes.get_mut(node)?.end = outline.marks.len();
                }
            }
        }
    }

    fn token(&mut self, node: Node, text: &'a str) -> Option<()> {
        let key = key(node, text, true)?;
        if key.is_empty() {
            return Some(());
        }
        let kind = node.kind();
        if matches!(kind, ")" | "]" | "}") {
            // `[a,,]` and `[,]` have holes: those commas count.
            if let [.., before, Mark::Token(",", _)] = self.marks.as_slice() {
                if !matches!(before, Mark::Token("," | "[" | "(", _)) {
                    self.marks.pop();
                }
            }
        }
        self.marks.push(Mark::Token(kind, key));
        Some(())
    }

    /// The pairs of `parent`, one of the base's `nodes`, that both `sides`
    /// removed. `None` when that expression is not the same code once in every
    /// version, or when the sides have other parentheses in it.
    fn shared(&self, parent: usize, sides: &[Outline; 2]) -> Option<Vec<usize>> {
        let code = self.marks.get(self.nodes.get(parent)?.clone())?;
        let old = self.parens(self.only(code)?);
        let [ours, theirs] = sides;
        let kept = ours.parens(ours.only(code)?);
        if kept != theirs.parens(theirs.only(code)?) || kept.iter().any(|pair| !old.contains(pair))
        {
            return None;
        }
        let start = self.nodes.get(parent)?.start;
        let removed = |pair: &Pair| {
            let inside = self.marks.get(pair.inside.clone()).unwrap_or_default();
            let comment = |m: &Mark| matches!(m, Mark::Token("comment" | "html_comment", _));
            pair.parent == parent
                && !kept.contains(&(pair.inside.start - start..pair.inside.end - start))
                && !inside.iter().any(comment)
        };
        let pairs = self.pairs.iter().enumerate();
        Some(pairs.filter(|(_, p)| removed(p)).map(|(i, _)| i).collect())
    }

    /// The one of `nodes` that is `code`. `None` when there are more.
    fn only(&self, code: &[Mark]) -> Option<&Range<usize>> {
        let equal = |node: &&Range<usize>| {
            node.len() == code.len() && self.marks.get((*node).clone()) == Some(code)
        };
        let mut found = self.nodes.iter().filter(equal);
        found.next().filter(|_| found.next().is_none())
    }

    /// What the pairs in `node` hold, counted from its start.
    fn parens(&self, node: &Range<usize>) -> Vec<Range<usize>> {
        let within = |pair: &&Pair| node.start <= pair.inside.start && pair.inside.end <= node.end;
        let inside = self.pairs.iter().filter(within).map(|pair| &pair.inside);
        inside
            .map(|marks| marks.start - node.start..marks.end - node.start)
            .collect()
    }
}

/// Whether parentheses around a whole branch or right side of `node` may mean
/// nothing: `? :` and `&&`.
fn holds_pairs(node: Node) -> bool {
    match node.kind() {
        "ternary_expression" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .is_some_and(|operator| operator.kind() == "&&"),
        _ => false,
    }
}

/// Whether what `parens` hold is an error after `&&` without them. The grammar
/// reads `a && b = c` as `a && (b = c)`, so the tree does not tell.
fn needs_parens(parens: Node) -> bool {
    parens.named_child(0).map_or(true, |inner| {
        matches!(
            inner.kind(),
            "assignment_expression"
                | "augmented_assignment_expression"
                | "arrow_function"
                | "yield_expression"
        )
    })
}

/// The formatter and the editor, when a side has the base's code in another
/// layout: `Some(None)` when both have.
fn one_laid_out<'c, 'a>(
    base: &Code,
    [ours, theirs]: [&'c Code<'a>; 2],
) -> Option<Option<[&'c Code<'a>; 2]>> {
    match (same(base, ours), same(base, theirs)) {
        (true, false) => Some(Some([ours, theirs])),
        (false, true) => Some(Some([theirs, ours])),
        (true, true) => Some(None),
        (false, false) => None,
    }
}

fn laid_out(
    base: &Code,
    [formatter, editor]: [&Code; 2],
    wrap: [&str; 2],
    lang: Language,
) -> Option<String> {
    if only_reindented(base, formatter) {
        return None;
    }
    finish(base, formatter, editor, wrap, lang)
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
    if base.loose && !untouched(base, formatter, editor, &edits)? {
        return None;
    }
    let body = apply(formatter, editor, &edits, Lines::Whole)?;
    let merged = enclose(base, formatter, editor, &body, wrap)?;
    if !same(&Code::read(&merged, wrap, lang, base.loose)?, editor) {
        return None;
    }
    unwrapped(&merged, wrap)
}

/// The merge when both sides moved line breaks and at most one, the editor,
/// changed the code: the editor's tokens, with the white space merged gap by
/// gap. A gap between two tokens that both sides kept comes from the side that
/// changed it. When both did, it comes from the side that changed the
/// indentation of the unit, else from ours. Only for the first pass: it takes
/// the text of the tokens from the editor.
///
/// `editor` is the place in `sides`, ours and theirs, of that side. The other
/// one, the formatter, must have the base's code.
fn both_laid_out(
    base: &Code,
    sides: [&Code; 2],
    editor: usize,
    wrap: [&str; 2],
    lang: Language,
) -> Option<String> {
    let other = 1 - editor;
    let (edited, formatter) = (*sides.get(editor)?, *sides.get(other)?);
    let hunks = token_hunks(&base.tokens, &edited.tokens);
    let reflowed =
        |side, hunks: &[Hunk]| Some(matches!(layout(base, side, hunks)?, Layout::Reflowed));
    if [base, edited, formatter]
        .iter()
        .any(|c| c.text.contains('\r'))
        || base.tokens.len() != formatter.tokens.len()
        || !reflowed(formatter, &[])?
        || !reflowed(edited, &hunks)?
    {
        return None;
    }
    let owner = indent_owner(base, sides)?;
    let old = kept(base.tokens.len(), &hunks)?;
    let mut body = String::new();
    // For each gap of the result with a line break: the token before it, the
    // side it is from and the token before it there.
    let mut breaks = Vec::new();
    for (i, token) in edited.tokens.iter().enumerate() {
        let from = old.get(i)?;
        if from.is_none() && owner == Some(other) && token.text.contains('\n') {
            return None;
        }
        body.push_str(token.text);
        let Some(next) = edited.tokens.get(i + 1) else {
            body.push_str(edited.text.get(token.range.end..edited.end)?);
            break;
        };
        let own = gap(edited, i)?;
        let pair = from.filter(|at| old.get(i + 1) == Some(&Some(at + 1)));
        // Beside an edit there is only the editor's gap.
        let (mut side, mut text, mut place, mut mixed) = (editor, own, i, owner == Some(other));
        if let Some(at) = pair {
            let (before, new) = (gap(base, at)?, gap(formatter, at)?);
            let broken = [before, new, own].map(|gap| gap.contains('\n'));
            if broken != [broken[0]; 3]
                && (token.is_comment() || next.is_comment() || risky(token, next))
            {
                return None;
            }
            // Whether the formatter's gap is the one to take.
            let other_wins = new != before && (own == before || owner.unwrap_or(0) == other);
            if !other_wins || same_node(base, at, edited, i, &old) {
                if other_wins {
                    (side, text, place) = (other, new, at);
                }
                mixed = owner.is_some_and(|owner| text != if owner == editor { own } else { new });
            }
        }
        if text.contains('\n') {
            if mixed {
                // The two sides indent by different steps.
                return None;
            }
            breaks.push((i, side, place));
        }
        body.push_str(text);
    }
    let merged = enclose(base, formatter, edited, &body, wrap)?;
    let code = Code::read(&merged, wrap, lang, false)?;
    if !same(&code, edited) {
        return None;
    }
    // A line of one side may be in code that the other indented deeper.
    for (i, side, place) in breaks {
        if indent_around(&code, i)? != indent_around(sides.get(side)?, place)? {
            return None;
        }
    }
    unwrapped(&merged, wrap)
}

/// What is between the token `i` and the next one: white space, and maybe a
/// trailing comma.
fn gap<'a>(code: &Code<'a>, i: usize) -> Option<&'a str> {
    let (token, next) = (code.tokens.get(i)?, code.tokens.get(i + 1)?);
    code.text.get(token.range.end..next.range.start)
}

/// For each token after `hunks`, which of the `len` tokens before it was, or
/// `None` for a new one.
fn kept(len: usize, hunks: &[Hunk]) -> Option<Vec<Option<usize>>> {
    let mut old = Vec::new();
    let mut at = 0;
    for (from, to) in hunks {
        old.extend((at..from.start).map(Some));
        if old.len() != to.start {
            return None;
        }
        old.resize(to.end, None);
        at = from.end;
    }
    old.extend((at..len).map(Some));
    Some(old)
}

/// The smallest node that holds the token `i` and the next one.
fn node_around<'c>(code: &'c Code, i: usize) -> Option<Node<'c>> {
    let bytes = span(code, &(i..i + 2))?;
    let root = code.tree.root_node();
    root.descendant_for_byte_range(bytes.start, bytes.end)
}

/// Whether the token `at` of the base and the next one are still in the same
/// node of `edited`, where they are the token `i` and the next: one that starts
/// with the same token, and for JSX has the same name. `old` is from [`kept`].
///
/// The diff can take ` className=` of a new `<button>` for that of a `<Link>`.
fn same_node(base: &Code, at: usize, edited: &Code, i: usize, old: &[Option<usize>]) -> bool {
    let (Some(was), Some(is)) = (node_around(base, at), node_around(edited, i)) else {
        return false;
    };
    let first = |code: &Code, node: Node| {
        let start = node.start_byte();
        code.tokens.partition_point(|t| t.range.start < start)
    };
    let (from, to) = (first(base, was), first(edited, is));
    let names = usize::from(is.kind().starts_with("jsx_"));
    was.kind() == is.kind() && (0..=names).all(|n| old.get(to + n) == Some(&Some(from + n)))
}

/// The indentation of the line on which [`node_around`] starts.
fn indent_around<'a>(code: &Code<'a>, i: usize) -> Option<&'a str> {
    let node = node_around(code, i)?;
    let start = code.text.get(..node.start_byte())?.rfind('\n');
    let line = code.text.get(start.map_or(0, |at| at + 1)..)?;
    line.get(..line.len() - line.trim_start_matches([' ', '\t']).len())
}

/// The indentation of a unit, and what a line one level deeper adds to it, if
/// there is one.
#[derive(Clone, Copy)]
struct Indent<'a> {
    unit: &'a str,
    step: Option<&'a str>,
}

impl<'a> Indent<'a> {
    /// `None` when tabs and spaces are mixed, or a line is indented less than
    /// the unit. A line that is not indented at all does not count.
    fn read(code: &Code<'a>) -> Option<Self> {
        let last_line = |text: &'a str| text.rsplit('\n').next().unwrap_or_default();
        let unit = last_line(code.lead());
        let mut step: Option<&str> = None;
        let mut blanks = unit.chars().next();
        let mut uniform = |indent: &str| {
            indent
                .chars()
                .all(|c| matches!(c, ' ' | '\t') && *blanks.get_or_insert(c) == c)
        };
        if !uniform(unit) {
            return None;
        }
        for i in 0..code.tokens.len().saturating_sub(1) {
            let gap = gap(code, i)?;
            let line = last_line(gap);
            if !gap.contains('\n') || line.is_empty() {
                continue;
            }
            let rest = line.strip_prefix(unit).filter(|_| uniform(line))?;
            if !rest.is_empty() && step.map_or(true, |step| rest.len() < step.len()) {
                step = Some(rest);
            }
        }
        Some(Indent { unit, step })
    }

    fn agrees(self, other: Indent) -> bool {
        let steps = self.step.zip(other.step);
        self.unit == other.unit && steps.map_or(true, |(a, b)| a == b)
    }
}

/// The side that changed the indentation, `Some(None)` when the two sides
/// indent alike. `None` when both changed it, each in another way.
fn indent_owner(base: &Code, [ours, theirs]: [&Code; 2]) -> Option<Option<usize>> {
    let base = Indent::read(base)?;
    let (ours, theirs) = (Indent::read(ours)?, Indent::read(theirs)?);
    if ours.agrees(theirs) {
        return Some(None);
    }
    match (ours.agrees(base), theirs.agrees(base)) {
        (false, true) => Some(Some(0)),
        (true, false) => Some(Some(1)),
        _ => None,
    }
}

/// Whether the editor's `edits` of the formatter's tokens stay clear of every
/// text and template that the formatter laid out anew, and the editor laid out
/// none in a third way. The formatter has the base's tokens.
fn untouched(base: &Code, formatter: &Code, editor: &Code, edits: &[Hunk]) -> Option<bool> {
    if base.tokens.len() != formatter.tokens.len() {
        return None;
    }
    let near = |i: usize| (edits.iter()).any(|(from, _)| from.start <= i + 1 && i <= from.end);
    let mut pairs = base.tokens.iter().zip(&formatter.tokens).enumerate();
    if pairs.any(|(i, (b, f))| b.text != f.text && near(i)) {
        return Some(false);
    }
    // Where the unchanged tokens before the next edit start.
    let (mut f, mut e) = (0, 0);
    let end = formatter.tokens.len();
    let end = (end..end, editor.tokens.len()..editor.tokens.len());
    for (from, to) in edits.iter().chain([&end]) {
        let old = base.tokens.get(f..from.start)?;
        let new = formatter.tokens.get(f..from.start)?;
        let edited = editor.tokens.get(e..to.start)?;
        if old.len() != edited.len() {
            return None;
        }
        let mut kept = old.iter().zip(new).zip(edited);
        if kept.any(|((b, f), e)| e.text != b.text && e.text != f.text) {
            return Some(false);
        }
        (f, e) = (from.end, to.end);
    }
    Some(true)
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
    /// Its kind and [`Token::key`].
    Token(&'static str, Cow<'a, str>),
    Open(&'static str),
    Close,
}

struct Token<'a> {
    kind: &'static str,
    text: &'a str,
    /// What is equal in two layouts of the token, see [`key`].
    key: Cow<'a, str>,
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
    /// Whether this is for the second pass, which ignores more.
    loose: bool,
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
    fn read(text: &'a str, wrap: [&str; 2], lang: Language, loose: bool) -> Option<Self> {
        Self::build(text, &parsed(text, lang)?, wrap, loose)
    }

    /// [`Code::read`] for a parsed text.
    fn build(text: &'a str, tree: &Tree, wrap: [&str; 2], loose: bool) -> Option<Self> {
        let unit = wrap[0].len()..text.len().checked_sub(wrap[1].len())?;
        let mut code = Code {
            text,
            tree: tree.clone(),
            loose,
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
        let key = key(node, self.text, self.loose)?;
        if key.is_empty() {
            // Like the white space between tokens.
            return Some(());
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
        self.shape.push(Mark::Token(kind, key.clone()));
        if inside {
            self.end = range.end;
            self.tokens.push(Token {
                kind,
                text,
                key,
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

/// What is equal in two layouts of the token `node` of `source`: its text, but
/// for JSX text and templates in the second pass, `loose`. Empty for JSX text
/// that is not on the page at all.
fn key<'a>(node: Node, source: &'a str, loose: bool) -> Option<Cow<'a, str>> {
    let text = source.get(node.byte_range())?;
    let key = match node.kind() {
        "jsx_text" if loose => jsx_text_key(node, text),
        "template_string" if loose => template_key(node, source, TEMPLATES),
        _ => None,
    };
    Some(key.map_or(Cow::Borrowed(text), Cow::Owned))
}

/// JSX text as it is on the page: a line break goes with the blanks around it,
/// and is one space between two words. `None` when only the text itself will
/// do: on one line every blank counts, and an unusual blank or a character
/// reference such as `&nbsp;` in or beside the text is left alone.
fn jsx_text_key(node: Node, text: &str) -> Option<String> {
    let usual = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
    let unusual = |c: char| {
        c == '&'
            || c.is_whitespace() && !usual(c)
            || matches!(c, '\u{FEFF}' | '\u{200B}' | '\u{2060}')
    };
    let reference = |n: Option<Node>| n.is_some_and(|n| n.kind() == "html_character_reference");
    if !text.contains(LINE_BREAK)
        || text.contains(unusual)
        || reference(node.prev_sibling())
        || reference(node.next_sibling())
    {
        return None;
    }
    let blanks = [' ', '\t'];
    let mut lines = text.split(LINE_BREAK).enumerate().peekable();
    let mut key = String::new();
    while let Some((i, mut line)) = lines.next() {
        if i > 0 {
            line = line.trim_start_matches(blanks);
        }
        if lines.peek().is_some() {
            line = line.trim_end_matches(blanks);
        }
        if !line.is_empty() {
            if !key.is_empty() {
                key.push(' ');
            }
            key.push_str(line);
        }
    }
    Some(key)
}

/// How deep templates may hold templates to be read.
const TEMPLATES: usize = 8;

/// The text of a template outside `${...}`, and the tokens and nodes inside.
/// It starts with a character no template starts with. `None` when only the
/// text itself will do.
fn template_key(template: Node, source: &str, depth: usize) -> Option<String> {
    let depth = depth.checked_sub(1)?;
    let mut key = String::from("\0");
    // Where the text outside `${...}` starts.
    let mut at = template.start_byte();
    let mut cursor = template.walk();
    for child in template.children(&mut cursor) {
        if child.kind() == "template_substitution" {
            add_part(&mut key, "text", source.get(at..child.start_byte())?);
            add_substitution(&mut key, child, source, depth)?;
            at = child.end_byte();
        }
    }
    add_part(&mut key, "text", source.get(at..template.end_byte())?);
    Some(key)
}

/// With its length, no text can look like the parts after it.
fn add_part(key: &mut String, kind: &str, text: &str) {
    let _ = write!(key, "{kind} {}:{text}", text.len());
}

/// The tokens and nodes of one `${...}`, and the line breaks that can change
/// their meaning. `None` for a comment, JSX or a block, where more than the
/// tokens counts.
fn add_substitution(key: &mut String, part: Node, source: &str, depth: usize) -> Option<()> {
    if part.has_error() {
        return None;
    }
    // The token before, and where it ends.
    let mut before: Option<(&str, usize)> = None;
    let mut cursor = part.walk();
    loop {
        let node = cursor.node();
        let (kind, range) = (node.kind(), node.byte_range());
        if kind.starts_with("jsx_")
            || matches!(
                kind,
                "comment" | "html_comment" | "statement_block" | "class_body"
            )
        {
            return None;
        }
        if !whole(node) && node.child_count() > 0 {
            if node.is_named() {
                add_part(key, "open", kind);
            }
            cursor.goto_first_child();
            continue;
        }
        if !range.is_empty() {
            if let Some((last, end)) = before {
                let gap = source.get(end..range.start)?;
                blank(gap)?;
                if gap.contains(LINE_BREAK) && break_counts(last, kind, false) {
                    add_part(key, "break", "");
                }
            }
            before = Some((kind, range.end));
            let inner = (kind == "template_string").then(|| template_key(node, source, depth));
            match inner.flatten() {
                Some(inner) => add_part(key, kind, &inner),
                None => add_part(key, kind, source.get(range)?),
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Some(());
            }
            if cursor.node().is_named() {
                add_part(key, "close", "");
            }
        }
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
    if a.kind == "html_character_reference" && b.kind == a.kind {
        // `&amp;` and `&lt;` on two lines have a space between them.
        return true;
    }
    !(a.jsx && b.jsx) && break_counts(a.kind, b.kind, b.jsx)
}

/// [`risky`] for two kinds of tokens that are not both part of JSX tags. `jsx`
/// is whether the second is.
fn break_counts(a: &str, b: &str, jsx: bool) -> bool {
    let after = matches!(
        a,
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
    let before = match b {
        "(" | "[" | "template_string" | "regex" | "/" | "!" | "++" | "--" | "as" | "satisfies"
        | "is" | "=>" => true,
        "<" => !jsx,
        _ => false,
    };
    let open = matches!(
        a,
        "(" | "["
            | "{"
            | "${"
            | ","
            | ";"
            | "="
            | "=>"
            | "&&"
            | "||"
            | "??"
            | "?"
            | ":"
            | "|"
            | "&"
            | "."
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
            let id = *ids
                .entry((t.kind, t.key.clone().into_owned()))
                .or_insert(next);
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
    /// Those that [`added_lines`] can lay out.
    Whole,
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
            let (at, new) = added_lines(target, source, hunks, i)?;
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

/// Where in `target` to add the new tokens of `hunks[i]`, which span lines, and
/// their text there. `None` unless they are whole statements, arguments of a
/// call or a JSX child, each where it is safe to lay them out anew.
fn added_lines(target: &Code, source: &Code, hunks: &[Hunk], i: usize) -> Option<(usize, String)> {
    [statements_at, arguments_at, child_at]
        .into_iter()
        .find_map(|place| {
            slid(target, source, hunks, i, |at, new| {
                place(target, source, at, new)
            })
        })
}

/// The first answer of `place` for the tokens that `hunks[i]` adds: it is asked
/// for the token of `target` they come before, and for the new tokens.
///
/// The diff of `a(); b();` and `a(); new(); b();` may as well say that
/// `; new()` was added as `new();`, so every such place is tried.
fn slid(
    target: &Code,
    source: &Code,
    hunks: &[Hunk],
    i: usize,
    place: impl Fn(usize, &Range<usize>) -> Option<(usize, String)>,
) -> Option<(usize, String)> {
    let (from, to) = hunks.get(i)?;
    if !from.is_empty() || to.is_empty() {
        return None;
    }
    if let Some(found) = place(from.start, to) {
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
        .find_map(|(at, new)| place(at, &new));
    let later = || {
        (1..high.saturating_sub(from.start))
            .map_while(|by| {
                equal(to.start + by - 1, to.end + by - 1)?;
                Some((from.start + by, to.start + by..to.end + by))
            })
            .find_map(|(at, new)| place(at, &new))
    };
    earlier.or_else(later)
}

/// [`added_lines`] for the tokens `new` of `source`, added before the token
/// `at` of `target`, when they are whole statements on lines of their own,
/// before another statement of the same block.
fn statements_at(
    target: &Code,
    source: &Code,
    at: usize,
    new: &Range<usize>,
) -> Option<(usize, String)> {
    if !are_statements(source, &span(source, new)?) {
        return None;
    }
    on_own_lines(target, source, at, new)
}

/// [`added_lines`] for whole new arguments of a call, after another argument:
/// they go on the line where that one ends.
fn arguments_at(
    target: &Code,
    source: &Code,
    at: usize,
    new: &Range<usize>,
) -> Option<(usize, String)> {
    let tokens = source.tokens.get(new.clone())?;
    let (comma, args) = tokens.split_first()?;
    let (first, last) = (args.first()?, args.last()?);
    let prev = target.tokens.get(at.checked_sub(1)?)?;
    // A line break in JSX can mean something, and so can one in a token. After
    // a comment the rest of the line can be part of it.
    let fixed =
        |t: &Token| t.is_comment() || t.jsx || t.kind == "jsx_text" || t.text.contains(LINE_BREAK);
    if comma.kind != "," || prev.is_comment() || tokens.iter().any(fixed) {
        return None;
    }
    let root = source.tree.root_node();
    let comma = root.descendant_for_byte_range(comma.range.start, comma.range.end)?;
    let call = comma.parent().filter(|n| n.kind() == "arguments")?;
    let (mut starts, mut ends) = (false, false);
    let mut cursor = call.walk();
    for node in call.named_children(&mut cursor) {
        if node.kind() == "comment" {
            return None;
        }
        starts |= node.start_byte() == first.range.start;
        ends |= node.end_byte() == last.range.end;
        let added = node.start_byte() >= first.range.start && node.end_byte() <= last.range.end;
        if added && holds_body(node) {
            return None;
        }
    }
    if !(starts && ends) {
        return None;
    }
    let mut text = String::new();
    for pair in tokens.windows(2) {
        let [token, next] = pair else { return None };
        text.push_str(token.text);
        let gap = source.text.get(token.range.end..next.range.start)?;
        if gap.contains(LINE_BREAK) {
            // It can hold a trailing comma, which goes with the line break.
            let space = gap.trim_start();
            blank(space.strip_prefix(',').unwrap_or(space))?;
            text.push(' ');
        } else {
            text.push_str(gap);
        }
    }
    text.push_str(last.text);
    Some((prev.range.end, text))
}

/// Whether there is a function or a class in `node`.
fn holds_body(node: Node) -> bool {
    let mut todo = vec![node];
    while let Some(node) = todo.pop() {
        if matches!(
            node.kind(),
            "arrow_function"
                | "function_expression"
                | "generator_function"
                | "method_definition"
                | "class"
                | "class_body"
                | "statement_block"
        ) {
            return true;
        }
        let mut cursor = node.walk();
        todo.extend(node.named_children(&mut cursor));
    }
    false
}

/// [`added_lines`] for one whole new JSX child on lines of its own, between two
/// elements. Beside text or `{...}` a line break can be a space on the page.
fn child_at(
    target: &Code,
    source: &Code,
    at: usize,
    new: &Range<usize>,
) -> Option<(usize, String)> {
    if target.tokens.get(at)?.kind != "<" {
        return None;
    }
    let bytes = span(source, new)?;
    let root = source.tree.root_node();
    let element = |n: Node| matches!(n.kind(), "jsx_element" | "jsx_self_closing_element");
    let inner = root.descendant_for_byte_range(bytes.start, bytes.end)?;
    let child = std::iter::successors(Some(inner), |n| n.parent())
        .take_while(|n| n.byte_range() == bytes)
        .find(|n| element(*n) || n.kind() == "jsx_expression")?;
    let within = child.parent().is_some_and(|n| n.kind() == "jsx_element");
    if !within
        || ![child.prev_sibling()?, child.next_sibling()?]
            .into_iter()
            .all(element)
    {
        return None;
    }
    on_own_lines(target, source, at, new)
}

/// Where in `target` to add the tokens `new` of `source` before the token `at`,
/// and their text in the indentation of `target`. `None` unless they are on
/// lines of their own, and there is a line break at that place in `target`.
fn on_own_lines(
    target: &Code,
    source: &Code,
    at: usize,
    new: &Range<usize>,
) -> Option<(usize, String)> {
    let bytes = span(source, new)?;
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
/// Only for the first pass: it compares the text of the tokens.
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
    let code = Code::read(&merged, wrap, lang, false)?;
    let got = code.tokens.iter().map(|t| (t.kind, t.text));
    if !got.eq(with_edits(base, sides)?) || !same(&code, &Code::read(&check, wrap, lang, false)?) {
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
    let read = |text| Code::read(text, wrap, lang, base.loose);
    let (b, e) = (read(&b)?, read(&e)?);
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
/// returned, assigned or the body of an arrow function. In the second pass
/// also around JSX after `&&` or in a branch of `? :`.
struct Bones<'a> {
    /// Like [`Code::shape`]. Equal marks are one code but for soft
    /// punctuation, trailing commas and white space.
    marks: Vec<Mark<'a>>,
    /// The other tokens, from the first that is not a comment on.
    tokens: Vec<Token<'a>>,
    /// The soft punctuation by slot: how many of `tokens` are before it.
    soft: BTreeMap<usize, (&'a str, Range<usize>)>,
    /// The slots of the parentheses only the second pass takes for soft.
    guarded: BTreeSet<usize>,
}

impl<'a> Bones<'a> {
    /// `None` when two soft tokens share a slot.
    fn read(code: &Code<'a>) -> Option<Self> {
        let mut bones = Bones {
            marks: Vec::new(),
            tokens: Vec::new(),
            soft: BTreeMap::new(),
            guarded: BTreeSet::new(),
        };
        let mut members = Members::default();
        // The place in `marks` and `tokens` of what may be a trailing comma.
        let mut comma: Option<(usize, usize)> = None;
        let mut cursor = code.tree.walk();
        loop {
            let node = cursor.node();
            if !whole(node) && node.child_count() > 0 {
                if members.unseparated.remove(&node.start_byte()) {
                    bones.marks.push(Mark::Token("no separator", "".into()));
                }
                members.read(node);
                if node.is_named() && !is_soft(node, code) {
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
                if node.is_named() && !is_soft(node, code) {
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
        let key = key(node, code.text, code.loose)?;
        if key.is_empty() {
            return Some(());
        }
        let comment = kind == "comment";
        if comment && self.tokens.is_empty() {
            // `Code::lead_only_moved` compares these.
            return Some(());
        }
        let soft = match kind {
            "|" => node
                .parent()
                .is_some_and(|p| p.start_byte() == range.start && is_soft(p, code)),
            "(" | ")" => node.parent().is_some_and(|p| is_soft(p, code)),
            "," | ";" => members.separators.contains(&range.start),
            _ => false,
        };
        if soft {
            *comma = None;
            let parens = node.parent().filter(|_| matches!(kind, "(" | ")"));
            if parens.is_some_and(|p| !around_jsx(p, code.text, false)) {
                self.guarded.insert(self.tokens.len());
            }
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
        self.marks.push(Mark::Token(kind, key.clone()));
        if inside {
            self.tokens.push(Token {
                kind,
                text,
                key,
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
    /// taken for a formatter's work. `None` too when parentheses around JSX
    /// after `&&` or in a branch of `? :` were removed, or added without a line
    /// break inside of both.
    fn changes(&self, new: &Bones<'a>, formatter: &Code) -> Option<Changes<'a>> {
        let mut changes = Changes::new();
        for &slot in self.soft.keys().chain(new.soft.keys()) {
            let (from, to) = (self.soft_at(slot), new.soft_at(slot));
            if from == to {
                continue;
            }
            if self.guarded.contains(&slot) || new.guarded.contains(&slot) {
                let (paren, range) = new.soft.get(&slot)?;
                let gap = if *paren == "(" {
                    let after = formatter.text.get(range.end..)?;
                    after.get(..after.len() - after.trim_start().len())?
                } else {
                    let before = formatter.text.get(..range.start)?;
                    before.get(before.trim_end().len()..)?
                };
                if from.is_some() || !gap.contains(LINE_BREAK) {
                    return None;
                }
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
fn is_soft(node: Node, code: &Code) -> bool {
    match node.kind() {
        "union_type" => leading_bar(node),
        "parenthesized_expression" => around_jsx(node, code.text, code.loose),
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
/// returned, assigned or the body of an arrow function. With `loose` they may
/// also come after `&&` or be a branch of `? :`.
fn around_jsx(parens: Node, text: &str, loose: bool) -> bool {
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
            "binary_expression" if loose => {
                let operator = parent.child_by_field_name("operator");
                if !operator.is_some_and(|o| o.kind() == "&&") {
                    return false;
                }
                "right"
            }
            "ternary_expression" if loose => {
                return ["consequence", "alternative"]
                    .iter()
                    .any(|field| parent.child_by_field_name(field) == Some(parens));
            }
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

#[cfg(test)]
mod tests {
    use super::{closes_type, Language};

    /// Whether the brace of `head` ends a type, for the unit that starts there.
    fn closes(head: &str) -> bool {
        let unit = "}\n\nfunction next() {}\n";
        let file = format!("{head}{unit}");
        closes_type(unit, &file, Language::TypeScript)
    }

    #[test]
    fn only_the_brace_of_an_interface_or_object_type_counts() {
        assert!(closes("interface A {\n    a: string;\n"));
        assert!(closes("export interface A extends B {\n    a: string;\n"));
        assert!(closes("type A = {\n    a: string;\n"));
        for head in [
            "class A {\n    a = 1;\n",
            "function a() {\n    return 1;\n",
            "const a = () => {\n    one();\n",
            "enum A {\n    B,\n",
            "namespace A {\n    one();\n",
            "const a = {\n    b: 1,\n",
            "function a(b: {\n    c: string;\n",
            "type A = B & {\n    a: string;\n",
            "interface A {\n    a: {\n        b: string;\n    };\n    c() {\n",
        ] {
            assert!(!closes(head), "{head}");
        }
    }

    #[test]
    fn a_unit_the_file_holds_twice_or_not_at_all_does_not_count() {
        let unit = "}\n\nfunction next() {}\n";
        let one = format!("interface A {{\n{unit}");
        let language = Language::TypeScript;
        assert!(!closes_type(unit, "interface A {\n}\n", language));
        assert!(!closes_type(unit, &format!("{one}{one}"), language));
    }
}
