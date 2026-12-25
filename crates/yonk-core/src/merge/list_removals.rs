//! A JSX child that one side put under a condition, next to a child that the
//! other side added.
//!
//! ```tsx
//! {edit(id)}             // base
//!
//! <Export id={id} />     // one side: more children, and a condition
//! {!compact && edit(id)}
//!
//! {edit(id)}             // the other side: one more child
//! <History id={id} />
//! ```
//!
//! The line merge sees two edits that touch. The child is still there, on the
//! line nearest to the new one, so the order is known: the first side's
//! children, then the other side's (or the other way round for one added
//! above).
//!
//! Only that shape merges. The child is one `{E}` on lines of its own, `E` is
//! in both sides as often as in base, and its neighbours and its parent's
//! opening tag are the same in all versions. A comment or text among the
//! changed lines, an element both sides add, or anything else that is not
//! understood is declined.
//!
//! Names one side removes from a list (a destructured parameter and its type)
//! are not merged here. Whether the other side starts to use such a name can
//! only be read from the whole files, and this rule is given one unit.

use super::line;
use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};
use std::collections::HashSet;
use std::ops::Range;
use tree_sitter::{Node, Tree};

pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
) -> Option<String> {
    if kind != EntityKind::Function
        || !matches!(lang, Language::Tsx | Language::JavaScript)
        || texts.iter().any(|t| t.contains('\r'))
    {
        return None;
    }
    let [b, o, t] = texts;
    if above(b) != above(o) || above(b) != above(t) {
        return None;
    }
    // Before anything is parsed: some hunks must touch the way the rule needs.
    let ours = line::diff_ranges(b, o, opts.diff_algorithm);
    let theirs = line::diff_ranges(b, t, opts.diff_algorithm);
    let as_is = pairs(&ours, &theirs);
    let swapped = pairs(&theirs, &ours);
    if as_is.is_none() && swapped.is_none() {
        return None;
    }
    let [b, o, t] = [
        Version::new(lang, b)?,
        Version::new(lang, o)?,
        Version::new(lang, t)?,
    ];
    let try_role = |rewriter, adder, found: Option<Vec<Pair>>| {
        let found = found?;
        found
            .iter()
            .all(|pair| ordered(&b, rewriter, adder, pair).is_some())
            .then_some(())
    };
    // The text is the same whichever side has which role.
    try_role(&o, &t, as_is).or_else(|| try_role(&t, &o, swapped))?;
    let merged = apply(&b, [(&o, &ours), (&t, &theirs)])?;
    parse(lang, &merged)?;
    Some(merged)
}

/// The lines of base and what one side made of them.
type Hunk = (Range<usize>, Range<usize>);

/// A rewrite and an insertion that touch.
struct Pair {
    rewrite: Hunk,
    insertion: Hunk,
}

/// The hunks of `rewriter` and `adder` that touch: `None` unless there are
/// some, each is in one pair only, and each pair is a rewrite with a pure
/// insertion right before or after it.
fn pairs(rewriter: &[Hunk], adder: &[Hunk]) -> Option<Vec<Pair>> {
    let mut found = Vec::new();
    let mut used = HashSet::new();
    for r in rewriter {
        let touching = adder
            .iter()
            .enumerate()
            .filter(|(_, a)| r.0.start <= a.0.end && a.0.start <= r.0.end);
        for (n, (j, a)) in touching.enumerate() {
            let beside = a.0.start == r.0.start || a.0.start == r.0.end;
            let fits = a.0.is_empty() && beside && !r.0.is_empty() && !r.1.is_empty();
            if n > 0 || !fits || !used.insert(j) {
                return None;
            }
            found.push(Pair {
                rewrite: (*r).clone(),
                insertion: (*a).clone(),
            });
        }
    }
    (!found.is_empty()).then_some(found)
}

/// The end of the block above, which a unit can start with.
fn above(text: &str) -> &str {
    let rest = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    text.get(..text.len() - rest.len()).unwrap_or_default()
}

/// The tree of a unit without what is [`above`] it, at the offsets of `text`.
fn parse(lang: Language, text: &str) -> Option<Tree> {
    let above = above(text).len();
    let code = " ".repeat(above) + text.get(above..)?;
    Some(parse_with_tree(lang, &code).ok()?.tree)
}

/// One version of the unit.
struct Version<'a> {
    text: &'a str,
    tree: Tree,
    /// The byte offset of each line, and of the end of the text.
    starts: Vec<usize>,
}

impl<'a> Version<'a> {
    fn new(lang: Language, text: &'a str) -> Option<Self> {
        let tree = parse(lang, text)?;
        let mut starts = vec![0];
        for line in text.split_inclusive('\n') {
            starts.push(starts.last()? + line.len());
        }
        Some(Version { text, tree, starts })
    }

    /// The text of `lines`.
    fn lines(&self, lines: &Range<usize>) -> Option<&'a str> {
        self.text
            .get(*self.starts.get(lines.start)?..*self.starts.get(lines.end)?)
    }

    fn of(&self, node: Node) -> Option<&'a str> {
        self.text.get(node.byte_range())
    }

    /// The JSX children that fill `lines`: whole ones, with nothing else but
    /// white space, and no comment inside.
    fn children(&self, lines: &Range<usize>) -> Option<Children<'_>> {
        let text = self.lines(lines)?;
        let start = self.starts.get(lines.start)? + (text.len() - text.trim_start().len());
        let end = start + text.trim().len();
        if start == end {
            return None;
        }
        let mut node = self
            .tree
            .root_node()
            .descendant_for_byte_range(start, end)?;
        loop {
            if node.kind() == "jsx_element" {
                if let Some(found) = self.children_of(node, start..end) {
                    return Some(found);
                }
            }
            node = node.parent()?;
        }
    }

    fn children_of<'t>(&self, parent: Node<'t>, span: Range<usize>) -> Option<Children<'t>> {
        let open = parent.child_by_field_name("open_tag")?;
        let close = parent.child_by_field_name("close_tag")?;
        let mut all = Vec::new();
        for child in named_children(parent) {
            let blank = child.kind() == "jsx_text" && self.of(child)?.trim().is_empty();
            if !blank && child != open && child != close {
                all.push(child);
            }
        }
        let first = all.iter().position(|c| c.start_byte() == span.start)?;
        let last = all.iter().position(|c| c.end_byte() == span.end)?;
        let nodes = all.get(first..=last)?.to_vec();
        let plain = |n: &Node| {
            matches!(
                n.kind(),
                "jsx_element" | "jsx_self_closing_element" | "jsx_expression"
            ) && !has_comment(*n)
        };
        nodes.iter().all(plain).then(|| Children {
            open,
            before: first.checked_sub(1).and_then(|i| all.get(i)).copied(),
            after: all.get(last + 1).copied(),
            nodes,
        })
    }

    /// Where these children stand: the parent's opening tag and the children
    /// before and after them.
    fn place(&self, c: &Children) -> Option<[Option<&'a str>; 3]> {
        let text = |n: Option<Node>| match n {
            Some(n) => self.of(n).map(Some),
            None => Some(None),
        };
        Some([text(Some(c.open))?, text(c.before)?, text(c.after)?])
    }

    /// The tags that `nodes` open, white space aside: those with an
    /// attribute, and elements that hold nothing.
    fn tags(&self, nodes: &[Node]) -> Option<HashSet<String>> {
        let mut found = HashSet::new();
        let mut todo = nodes.to_vec();
        while let Some(node) = todo.pop() {
            let counts = match node.kind() {
                "jsx_self_closing_element" => true,
                "jsx_opening_element" => node.child_by_field_name("attribute").is_some(),
                _ => false,
            };
            if counts {
                let text = self.of(node)?.trim_start_matches('<');
                let text = text.trim_end_matches('>').trim_end_matches('/');
                found.insert(text.split_whitespace().collect());
            }
            todo.extend(named_children(node));
        }
        Some(found)
    }
}

/// Some children of one JSX element, next to each other.
struct Children<'t> {
    open: Node<'t>,
    before: Option<Node<'t>>,
    nodes: Vec<Node<'t>>,
    after: Option<Node<'t>>,
}

fn has_comment(node: Node) -> bool {
    let mut todo = vec![node];
    while let Some(node) = todo.pop() {
        if matches!(node.kind(), "comment" | "html_comment") {
            return true;
        }
        todo.extend(named_children(node));
    }
    false
}

/// `Some` when `pair` is a child put under a condition and children added
/// beside it, so that the order of the two is known.
fn ordered(b: &Version, rewriter: &Version, adder: &Version, pair: &Pair) -> Option<()> {
    let (rewrite, insertion) = (&pair.rewrite, &pair.insertion);
    let was = b.children(&rewrite.0)?;
    let now = rewriter.children(&rewrite.1)?;
    let added = adder.children(&insertion.1)?;
    let [child] = was.nodes[..] else { return None };
    let expression = sole_expression(child)?;
    let e = b.of(expression)?;

    // `E` stays, once, and nobody uses it anywhere else.
    let count = |v: &Version| v.text.matches(e).count();
    if b.text.matches(b.of(child)?).count() != 1
        || count(rewriter) != count(b)
        || count(adder) != count(b)
        || rewriter.lines(&rewrite.1)?.matches(e).count() != 1
        || adder.lines(&insertion.1)?.contains(e)
    {
        return None;
    }

    // The child nearest to the insertion is `{condition && E}`.
    let below = insertion.0.start == rewrite.0.end;
    let nearest = if below {
        now.nodes.last()
    } else {
        now.nodes.first()
    };
    let guarded = sole_expression(*nearest?)?;
    let operator = guarded.child_by_field_name("operator")?;
    if guarded.kind() != "binary_expression"
        || rewriter.of(operator)? != "&&"
        || rewriter.of(guarded.child_by_field_name("right")?)? != e
    {
        return None;
    }

    // All three versions mean the same place. The adder still has the child
    // on one side of what it added, and base's neighbour on the other.
    let place = b.place(&was)?;
    let [open, before, after] = adder.place(&added)?;
    let same = if below {
        [open, after] == [place[0], place[2]] && before == Some(b.of(child)?)
    } else {
        [open, before] == [place[0], place[1]] && after == Some(b.of(child)?)
    };
    if !same || rewriter.place(&now)? != place {
        return None;
    }

    // Nothing that both sides add.
    let new = rewriter.lines(&rewrite.1)?;
    for node in &added.nodes {
        if new.contains(adder.of(*node)?) {
            return None;
        }
    }
    rewriter
        .tags(&now.nodes)?
        .is_disjoint(&adder.tags(&added.nodes)?)
        .then_some(())
}

/// `E` of a child `{E}`.
fn sole_expression(child: Node) -> Option<Node> {
    if child.kind() != "jsx_expression" {
        return None;
    }
    match named_children(child)[..] {
        [e] if e.kind() != "spread_element" => Some(e),
        _ => None,
    }
}

/// Base with the hunks of both sides. An insertion goes before a rewrite that
/// starts at the same line. `None` if two hunks overlap.
fn apply(b: &Version, sides: [(&Version, &[Hunk]); 2]) -> Option<String> {
    let mut hunks: Vec<(&Version, &Hunk)> = Vec::new();
    for (side, of_side) in sides {
        hunks.extend(of_side.iter().map(|h| (side, h)));
    }
    hunks.sort_by_key(|(_, h)| (h.0.start, h.0.end));
    let mut out = String::with_capacity(sides[0].0.text.len() + sides[1].0.text.len());
    let mut at = 0;
    for (side, (from, to)) in hunks {
        if from.start < at {
            return None;
        }
        out.push_str(b.lines(&(at..from.start))?);
        out.push_str(side.lines(to)?);
        at = from.end;
    }
    out.push_str(b.lines(&(at..b.starts.len() - 1))?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANGS: [Language; 3] = [Language::Tsx, Language::JavaScript, Language::TypeScript];

    fn asked(lang: Language, kind: EntityKind, texts: [&str; 3]) -> Option<String> {
        merge(texts, kind, &line::MergeOptions::default(), lang)
    }

    fn unit(children: &str) -> String {
        format!("function F() {{\n  return (\n    <p>\n{children}    </p>\n  );\n}}\n")
    }

    #[test]
    fn only_a_jsx_function_with_plain_line_ends_is_asked_about() {
        let [b, o, t] = [
            "      {e()}\n",
            "      {c && e()}\n",
            "      {e()}\n      <N />\n",
        ]
        .map(unit);
        let texts = [&*b, &*o, &*t];
        let want = unit("      {c && e()}\n      <N />\n");
        for lang in [Language::Tsx, Language::JavaScript] {
            let got = asked(lang, EntityKind::Function, texts);
            assert_eq!(got.as_deref(), Some(&*want), "{lang:?}");
            assert_eq!(asked(lang, EntityKind::Constant, texts), None, "{lang:?}");
        }
        assert_eq!(asked(Language::Python, EntityKind::Function, texts), None);
        let crlf = texts.map(|t| t.replace('\n', "\r\n"));
        let crlf = [&*crlf[0], &*crlf[1], &*crlf[2]];
        assert_eq!(asked(Language::Tsx, EntityKind::Function, crlf), None);
    }

    #[test]
    fn a_unit_can_start_with_the_end_of_the_block_above() {
        let [b, o, t, want] = [
            "      {e()}\n",
            "      {c && e()}\n",
            "      {e()}\n      <N />\n",
            "      {c && e()}\n      <N />\n",
        ]
        .map(|c| format!("}};\n\n{}", unit(c)));
        let got = asked(Language::Tsx, EntityKind::Function, [&b, &o, &t]);
        assert_eq!(got, Some(want));
        // One side changed that end too.
        let o = o.replacen("};", "}", 1);
        let got = asked(Language::Tsx, EntityKind::Function, [&b, &o, &t]);
        assert_eq!(got, None);
    }

    #[test]
    fn odd_input_is_declined_without_a_panic() {
        let good = unit("      {e()}\n");
        let cut = good.trim_end();
        let odd = [
            "",
            "\n",
            "{",
            "}",
            "<p>\n{e()}\n",
            "é\n",
            "function F() { return <p>{e()}</p>; }",
            cut,
            &good,
        ];
        for lang in LANGS {
            for b in odd {
                for o in odd {
                    for t in odd {
                        assert_eq!(asked(lang, EntityKind::Function, [b, o, t]), None);
                    }
                }
            }
        }
    }

    #[test]
    fn a_text_without_a_final_newline_keeps_its_end() {
        let [b, o, t] = [
            "      {e()}\n",
            "      {c && e()}\n",
            "      <N />\n      {e()}\n",
        ]
        .map(|c| unit(c).trim_end().to_owned());
        let want = unit("      <N />\n      {c && e()}\n");
        let got = asked(Language::Tsx, EntityKind::Function, [&b, &o, &t]);
        assert_eq!(got.as_deref(), Some(want.trim_end()));
    }
}
