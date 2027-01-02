//! Stand-alone section comments (`// ---- fixtures`, `# --- helpers`) as
//! units of their own.
//!
//! [`units`](super::units) folds a comment between two definitions into the
//! unit before it. That is a different unit on each side when both sides
//! insert a definition right before the comment: in base the comment ends
//! the import block, in ours it ends ours' new function, in theirs theirs'
//! new function. The merge then emits it twice and falls back to a line
//! merge that conflicts. As a unit of its own, keyed by its text, the
//! comment stays put and both insertions land before it (or after it, when
//! both sides insert there).
//!
//! The key is the comment's text, so an edit to it reads as a delete plus an
//! add, and the matcher sees no move of it. Both would let a clean merge lose
//! or misplace a change, so the split is only kept when every version keeps
//! base's section comments, in base's order relative to the units around
//! them, with no key repeated in a version and none added on both sides, or
//! when comments were purely deleted ([`stable`]). Otherwise [`join`] folds
//! them back, exactly as `units` would have without the split.
//!
//! Folding is not always safe either: the unit before a comment can differ
//! per side, and an addition next to a comment the other side edited or
//! deleted then carries the old comment back. The same happens without
//! [`join`] when one version holds the comment in its header or behind a
//! class's closer and another as a unit, and with a comment at the end of the
//! file ([`tail`]), which is never split off. [`unsafe_to_fold`] finds those
//! places, and the line merge decides the file.
//!
//! The line merge can be wrong too: where comments look alike
//! ([`look_alike`]), a diff can pair one with the other and cleanly put an
//! addition on the wrong side of it. `git merge` does the same, so its
//! agreement proves nothing. [`misplaced`] checks the clean text itself, and
//! the file conflicts when it fails.
//!
//! Comments inside a function are not units. When one side only rewords such
//! a comment and the other adds statements right before it,
//! [`insert_before_reworded`] merges the unit.

use super::{CLASS_END, HEADER, TRAILER};
use crate::line::{
    diff_hunks, diff_ranges, merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions,
};
use crate::parse::{named_children, parse_with_tree};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// Name prefix of a section-comment unit; the rest is its text.
pub(crate) const COMMENT: &str = "$comment:";

/// The line-comment openers of `lang` that may start a section comment, or
/// `None` for a language this split is not done for.
pub(super) fn openers(lang: Language) -> Option<&'static [&'static str]> {
    match lang.name() {
        "python" => Some(&["#"]),
        "typescript" | "tsx" | "javascript" | "go" | "rust" | "java" => Some(&["//", "/*", "*"]),
        _ => None,
    }
}

/// Where each comment paragraph of `text` ends, if `text` (the folded part
/// of an interstitial, from its start up to the end of its last non-blank
/// line) is a stand-alone comment block: past the rest of the previous
/// unit's last line, at least one blank line, then only blank lines and
/// comment lines that start at column 0 with one of `openers` (or continue
/// a `/* ... */` block) and hold no code after a comment's `*/` (`/* init */
/// setup();` is a statement, bead yonk-a9k0j). Blank lines split it into paragraphs, each a unit
/// of its own (with the blank lines before it), so a side that deletes
/// every definition between two section comments keeps them apart. The
/// last end is `text.len()`. `rest` is the remainder of the interstitial,
/// which must hold a blank line too, so the comment doesn't lead into the
/// next definition (a doc comment the parser left out).
pub(super) fn paragraphs(
    text: &str,
    at_line_start: bool,
    rest: &str,
    openers: &[&str],
) -> Option<Vec<usize>> {
    let mut lines = text.split_inclusive('\n');
    let mut at = 0;
    if !at_line_start {
        let first = lines.next().filter(|l| l.trim().is_empty())?;
        at += first.len();
    }
    let mut ends = Vec::new();
    let mut blank_before = false;
    // Inside a paragraph, and inside a `/* ... */` block (whose lines may
    // start anywhere, blank ones included).
    let (mut open, mut in_block) = (false, false);
    for line in lines {
        let blank = line.trim().is_empty();
        if in_block {
            in_block = comment_only(line, true)?;
        } else if blank {
            blank_before |= ends.is_empty() && !open;
            if open {
                ends.push(at);
                open = false;
            }
        } else if openers.iter().any(|o| line.starts_with(o)) {
            open = true;
            if line.starts_with("/*") {
                in_block = comment_only(line, false)?;
            } else if let Some((_, after)) = line.split_once("*/").filter(|_| line.starts_with('*'))
            {
                in_block = comment_only(after, false)?;
            }
        } else {
            return None;
        }
        at += line.len();
    }
    if open {
        ends.push(at);
    }
    (blank_before && !in_block && ends.last() == Some(&text.len()) && rest.contains('\n'))
        .then_some(ends)
}

/// Whether a `/* ... */` block is still open after `rest`, the rest of a
/// line that starts inside one (`in_block`) or outside; `None` when the line
/// holds anything but comments.
fn comment_only(mut rest: &str, mut in_block: bool) -> Option<bool> {
    loop {
        if in_block {
            match rest.split_once("*/") {
                Some((_, after)) => rest = after,
                None => return Some(true),
            }
            in_block = false;
        } else {
            rest = rest.trim_start();
            if rest.is_empty() || rest.starts_with("//") {
                return Some(false);
            }
            rest = rest.strip_prefix("/*")?;
            in_block = true;
        }
    }
}

/// The unit's key: [`COMMENT`] plus its comment lines, trimmed. A `#` is
/// spelled `%23`, so the key never looks like a `#n` duplicate key.
pub(super) fn key(text: &str) -> String {
    let mut name = String::from(COMMENT);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if name.len() > COMMENT.len() {
            name.push('\n');
        }
        name.push_str(&line.replace('#', "%23"));
    }
    name
}

fn is_comment(e: &Entity) -> bool {
    e.kind == EntityKind::Interstitial && e.name.starts_with(COMMENT)
}

/// Whether the section-comment units of base, ours and theirs can be merged
/// as units: each key once per version, every base key kept by both sides,
/// no key added by both, and each side keeps each comment between the same
/// base units as base does (no unit it shares with base moved across it).
///
/// A side may also lack a base key if it purely deleted that comment: no
/// side has a key base lacks (so no edit or addition), each base key is
/// left on some side, and where it is missing its neighbours are unchanged
/// and now adjacent ([`purely_deleted`]). Folding such a comment into the
/// other side's unit before it would bring the deleted comment back.
///
/// Comments inside a header or class-end unit are not seen here, and `false`
/// does not mean folding is safe: [`unsafe_to_fold`] checks both.
pub(super) fn stable(base: &[Entity], ours: &[Entity], theirs: &[Entity]) -> bool {
    let keys = |v: &[Entity]| -> Option<HashSet<String>> {
        let mut set = HashSet::new();
        for e in v.iter().filter(|e| is_comment(e)) {
            if !set.insert(e.name.clone()) {
                return None;
            }
        }
        Some(set)
    };
    let (Some(b), Some(o), Some(t)) = (keys(base), keys(ours), keys(theirs)) else {
        return false;
    };
    if b.is_empty() && o.is_empty() && t.is_empty() {
        return true;
    }
    if !b.is_subset(&o) || !b.is_subset(&t) {
        let added = |v: &HashSet<String>| !v.is_subset(&b);
        if added(&o)
            || added(&t)
            || !b.iter().all(|k| o.contains(k) || t.contains(k))
            || !purely_deleted(base, ours, &o)
            || !purely_deleted(base, theirs, &t)
        {
            return false;
        }
    } else if o.iter().any(|k| !b.contains(k) && t.contains(k)) {
        return false;
    }
    let mut count: HashMap<(EntityKind, &str), usize> = HashMap::new();
    for e in base {
        *count.entry(e.key()).or_insert(0) += 1;
    }
    let index: HashMap<(EntityKind, &str), usize> = base
        .iter()
        .enumerate()
        .filter(|(_, e)| count.get(&e.key()) == Some(&1))
        .map(|(i, e)| (e.key(), i))
        .collect();
    kept_in_place(&index, ours) && kept_in_place(&index, theirs)
}

/// Whether each base section comment that `side` (with comment keys `keys`)
/// lacks was only deleted: the units around it in base, comments aside, are
/// on this side too, next to each other and as long as in base, so the
/// comment's text was not folded into either of them.
fn purely_deleted(base: &[Entity], side: &[Entity], keys: &HashSet<String>) -> bool {
    let code = |v: &[Entity]| -> Vec<(EntityKind, String, usize)> {
        v.iter()
            .filter(|e| !is_comment(e))
            .map(|e| (e.kind, e.name.clone(), e.span.len()))
            .collect()
    };
    let adjacent = code(side);
    base.iter()
        .enumerate()
        .filter(|(_, e)| is_comment(e) && !keys.contains(&e.name))
        .all(|(i, _)| {
            let before = code(&base[..i]).pop();
            let after = code(&base[i + 1..]).into_iter().next();
            match (before, after) {
                (Some(x), Some(y)) => adjacent.windows(2).any(|w| w[0] == x && w[1] == y),
                _ => false,
            }
        })
}

/// Whether every base section comment on this side has only units before
/// it that base has before it, and only units after it that base has after.
fn kept_in_place(index: &HashMap<(EntityKind, &str), usize>, side: &[Entity]) -> bool {
    let seq: Vec<(bool, usize)> = side
        .iter()
        .filter_map(|e| Some((is_comment(e), *index.get(&e.key())?)))
        .collect();
    let mut after_min = vec![usize::MAX; seq.len() + 1];
    for k in (0..seq.len()).rev() {
        after_min[k] = after_min[k + 1].min(seq[k].1);
    }
    let mut before_max: Option<usize> = None;
    for (k, &(comment, bi)) in seq.iter().enumerate() {
        if comment && (before_max.is_some_and(|m| m > bi) || after_min[k + 1] < bi) {
            return false;
        }
        before_max = Some(before_max.map_or(bi, |m| m.max(bi)));
    }
    true
}

/// A unit of one version, or a paragraph of a unit that hosts comments, as
/// [`unsafe_to_fold`] compares them.
struct Token<'a> {
    kind: EntityKind,
    name: Cow<'a, str>,
    comment: bool,
    /// The unit it is a paragraph of, if any: a host ([`is_host`]), or the
    /// definition a comment at the end of the file is folded into ([`tail`]).
    host: Option<&'a str>,
}

impl Token<'_> {
    fn key(&self) -> (EntityKind, &str) {
        (self.kind, &self.name)
    }
}

/// Whether `e` is an interstitial that can hold section comments that are not
/// units of their own. The [`TRAILER`] does when no definition is left.
fn is_host(e: &Entity) -> bool {
    e.kind == EntityKind::Interstitial
        && (e.name == HEADER || e.name == TRAILER || e.name.starts_with(CLASS_END))
}

/// The section comments at the end of a file: the name of the definition's
/// unit they are folded into, and their paragraphs.
type Tail<'a> = Option<(&'a str, Vec<&'a str>)>;

/// The section comments that end the file and are folded into its last
/// definition, whose own code ends at `core_end`: the last paragraphs of its
/// unit that hold only comments starting at column 0. `None` without any, or
/// when the last unit is no definition (its comments are units, or in a host).
fn tail<'a>(
    units: &'a [Entity],
    src: &'a str,
    core_end: Option<usize>,
    openers: &[&str],
) -> Tail<'a> {
    let trailer = |e: &&Entity| e.kind == EntityKind::Interstitial && e.name == TRAILER;
    let last = units.iter().rev().find(|e| !trailer(e))?;
    if last.kind == EntityKind::Interstitial {
        return None;
    }
    let core_end = core_end?;
    let mut text = src.get(core_end..last.span.end)?;
    // The rest of the definition's last line (`;`, `// end`) is its own.
    if !src.get(..core_end)?.ends_with('\n') {
        text = text.split_once('\n')?.1;
    }
    let mut paras = host_paragraphs(text);
    let code = paras.iter().rposition(|p| !all_comments(p, openers));
    paras.drain(..code.map_or(0, |at| at + 1));
    (!paras.is_empty()).then_some((last.name.as_str(), paras))
}

/// Whether every line of `text` is a comment that starts at column 0, or is
/// inside a `/* ... */` block.
fn all_comments(text: &str, openers: &[&str]) -> bool {
    let mut in_block = false;
    text.lines().all(|line| {
        if !in_block && !line.starts_with("/*") {
            return openers
                .iter()
                .any(|o| matches!(*o, "//" | "#") && line.starts_with(o));
        }
        match comment_only(line, in_block) {
            Some(open) => {
                in_block = open;
                true
            }
            None => false,
        }
    })
}

/// Whether version `i` is a side reduced to comments (all [`TRAILER`]) whose
/// base and other side still start with a [`HEADER`]: its comments are then
/// what is left of that header. Without a header in base there is none to
/// keep, and without one on the other side that side deleted or edited the
/// comments, which has to show as a difference.
fn header_left_alone(units: [&[Entity]; 3], i: usize) -> bool {
    let starts = |i: usize, name: &str| {
        let first = units[i].first();
        first.is_some_and(|e| e.kind == EntityKind::Interstitial && e.name == name)
    };
    i > 0 && starts(i, TRAILER) && starts(0, HEADER) && starts(3 - i, HEADER)
}

/// The tokens of one version, whose last definition holds the comments of
/// `tail`; `None` when a span doesn't fit `src`. With `as_header`
/// ([`header_left_alone`]), those of its trailer count as a header's.
fn tokens<'a>(
    units: &'a [Entity],
    src: &str,
    tail: &Tail<'a>,
    as_header: bool,
    openers: &[&str],
) -> Option<Vec<Token<'a>>> {
    let mut out = Vec::with_capacity(units.len());
    for e in units {
        if !is_host(e) {
            out.push(Token {
                kind: e.kind,
                name: Cow::Borrowed(e.name.as_str()),
                comment: is_comment(e),
                host: None,
            });
            continue;
        }
        for text in host_paragraphs(src.get(e.span.clone())?) {
            out.push(Token {
                kind: EntityKind::Interstitial,
                name: Cow::Owned(key(text)),
                comment: openers.iter().any(|o| text.starts_with(o)),
                host: Some(if as_header { HEADER } else { &e.name }),
            });
        }
    }
    // Only a trailer, which holds no comment then, can follow the tail's unit.
    if let Some((host, paras)) = tail {
        out.extend(paras.iter().map(|text| Token {
            kind: EntityKind::Interstitial,
            name: Cow::Owned(key(text)),
            comment: true,
            host: Some(host),
        }));
    }
    Some(out)
}

/// The blank-line separated paragraphs of `text`, each from its first
/// non-blank line on. A `/* ... */` block is kept whole.
pub(super) fn host_paragraphs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut at, mut start, mut in_block) = (0, None, false);
    for line in text.split_inclusive('\n') {
        if !in_block && line.trim().is_empty() {
            if let Some(from) = start.take() {
                out.push(&text[from..at]);
            }
        } else {
            start.get_or_insert(at);
            if in_block || line.trim_start().starts_with("/*") {
                in_block = comment_only(line, in_block).unwrap_or(false);
            }
        }
        at += line.len();
    }
    if let Some(from) = start {
        out.push(&text[from..]);
    }
    out
}

/// Whether two stand-alone comments (paragraphs of comment lines only, at
/// column 0) of base, ours and theirs look alike: a first line that occurs
/// twice in one version, or that starts different comments in two versions.
/// Myers can pair such comments wrongly and still merge cleanly, so its
/// result needs a second opinion (bead yonk-suzs6).
pub(super) fn look_alike(versions: [&str; 3], openers: &[&str]) -> bool {
    // Each first line, with the comment it starts and the last version it
    // was seen in.
    let mut seen: HashMap<&str, (&str, usize)> = HashMap::new();
    for (version, src) in versions.into_iter().enumerate() {
        for text in host_paragraphs(src) {
            if !openers.iter().any(|o| text.starts_with(o)) || !only_comments(text, openers) {
                continue;
            }
            let text = text.trim_end();
            let title = text.lines().next().unwrap_or_default().trim();
            if let Some((other, at)) = seen.insert(title, (text, version)) {
                if at == version || other != text {
                    return true;
                }
            }
        }
    }
    false
}

/// The blank-line separated paragraphs of one text, by what they read: the
/// positions of each one's copies, in order. The flag tells a stand-alone
/// comment from code, whose keys can be equal (an indented comment).
type Places = HashMap<(bool, String), Vec<usize>>;

fn places(text: &str, openers: &[&str]) -> Places {
    let mut out = Places::new();
    for (at, p) in host_paragraphs(text).into_iter().enumerate() {
        let comment = openers.iter().any(|o| p.starts_with(o)) && only_comments(p, openers);
        out.entry((comment, key(p))).or_default().push(at);
    }
    out
}

/// Whether `merged`, a clean merge of `versions` (base, ours, theirs) whose
/// comments look alike ([`look_alike`]), has something in the wrong place
/// (bead yonk-nrtxs). Always `false` when none do. Any of these is wrong:
///
/// - A paragraph only one side added has another number of copies of a
///   comment above it than on that side. Only comments with as many copies as
///   that side has are compared, and only if unique there or not added or
///   removed by the other side, whose copies may rightly land above the
///   addition.
/// - A comment has another number of copies than the side that changed that
///   number (both sides changing it proves nothing).
/// - Code one side deleted, and the other kept as often as base, is back.
///
/// Code that got lost is not checked for: two edits merged inside one
/// paragraph look the same. A correct merge can fail this check (a comment
/// the other side moved across an addition), which costs a conflict.
pub(super) fn misplaced(versions: [&str; 3], merged: &str, openers: &[&str]) -> bool {
    if !look_alike(versions, openers) {
        return false;
    }
    let settled = settled_opening(versions, merged, openers);
    let versions = match &settled {
        Some([b, o, t]) => [b.as_str(), o, t],
        None => versions,
    };
    let [base, ours, theirs] = versions.map(|v| places(v, openers));
    let merged = places(merged, openers);
    let count = |v: &Places, k: &(bool, String)| v.get(k).map_or(0, Vec::len);
    let recounted = base
        .keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .any(|k| {
            let [nb, no, nt, n] = [&base, &ours, &theirs, &merged].map(|v| count(v, k));
            if k.0 {
                (no == nb && n != nt) || (nt == nb && n != no)
            } else {
                n > 0 && nb > 0 && ((no == 0 && nt == nb) || (nt == 0 && no == nb))
            }
        });
    recounted
        || [(&ours, &theirs), (&theirs, &ours)]
            .into_iter()
            .any(|(side, other)| {
                let comments: Vec<_> = side
                    .iter()
                    .filter(|(k, at)| {
                        k.0 && count(&merged, k) == at.len()
                            && (at.len() == 1 || count(&base, k) == count(other, k))
                    })
                    .filter_map(|(k, at)| Some((at, merged.get(k)?)))
                    .collect();
                side.iter().any(|(k, at)| {
                    if base.contains_key(k) || other.contains_key(k) {
                        return false;
                    }
                    let (&[was], Some(&[is])) = (&at[..], merged.get(k).map(|v| &v[..])) else {
                        return false;
                    };
                    let above = |v: &[usize], x: usize| v.partition_point(|&c| c < x);
                    comments
                        .iter()
                        .any(|(in_side, in_merged)| above(in_side, was) != above(in_merged, is))
                })
            })
}

/// `versions` with their opening comment (the first paragraph below any
/// `#![...]` lines, all comment lines) replaced by `merged`'s, when that one is
/// the only way to read what both sides did: each side's edits can be told for
/// certain ([`comment_edits`]), edits of the two sides are the same one or have
/// an unchanged line between them, and `merged` has all of both and nothing
/// else. [`misplaced`] would otherwise take the two rewordings for a paragraph
/// that got lost. `None` for anything else.
///
/// It also has to be certain which comment the opening one is: were it
/// deleted, a later comment that shares lines with it would become the first
/// paragraph and look reworded. So no line of any version's opening comment
/// may occur anywhere else in base, ours, theirs or `merged`, on its own or
/// above code. Lines without a letter or digit (bare markers, rules) don't
/// count.
fn settled_opening(versions: [&str; 3], merged: &str, openers: &[&str]) -> Option<[String; 3]> {
    let opening = |text| {
        let attributes = |p: &&str| p.lines().all(|l| l.starts_with("#![") && l.ends_with(']'));
        let mut paragraphs = host_paragraphs(text).into_iter();
        let first = paragraphs.find(|p| !attributes(p))?;
        let comment = openers.iter().any(|o| first.starts_with(o));
        (comment && only_comments(first, openers)).then_some(first)
    };
    let [base, ours, theirs] = versions.map(opening);
    let paragraphs = [base?, ours?, theirs?, opening(merged)?];
    let wording = |line: &&str| line.chars().any(char::is_alphanumeric);
    let own: HashSet<&str> = paragraphs
        .iter()
        .flat_map(|p| p.lines().map(str::trim))
        .filter(wording)
        .collect();
    let [base, ours, theirs] = versions;
    let repeated = [base, ours, theirs, merged]
        .iter()
        .zip(paragraphs)
        .any(|(text, first)| {
            let (above, below) = text.split_once(first).unwrap_or(("", text));
            let mut others = above.lines().chain(below.lines());
            others.any(|line| own.contains(line.trim()))
        });
    if repeated {
        return None;
    }
    let [b, o, t, m] = paragraphs.map(|p| p.split_inclusive('\n').collect::<Vec<_>>());
    let (by_ours, by_theirs) = (comment_edits(&b, &o)?, comment_edits(&b, &t)?);
    let apart = |x: &CommentEdit, y: &CommentEdit| x.0.end < y.0.start || y.0.end < x.0.start;
    if by_ours
        .iter()
        .any(|x| by_theirs.iter().any(|y| x != y && !apart(x, y)))
    {
        return None;
    }
    let mut edits = by_ours;
    edits.extend(by_theirs);
    edits.sort_by_key(|(rows, _)| rows.start);
    edits.dedup();
    let (mut both, mut at) = (Vec::with_capacity(m.len()), 0);
    for (rows, lines) in edits {
        both.extend_from_slice(&b[at..rows.start]);
        both.extend_from_slice(lines);
        at = rows.end;
    }
    both.extend_from_slice(&b[at..]);
    (both == m).then(|| {
        versions.map(|v| match opening(v) {
            Some(first) => v.replacen(first, paragraphs[3], 1),
            None => v.to_owned(),
        })
    })
}

/// Lines of a comment that a side replaced, and what with. Either can be none.
type CommentEdit<'a> = (Range<usize>, &'a [&'a str]);

/// What a side did to the comment `base`, in order, if there is one way to
/// tell: only one way to pair as many equal lines as possible, in order. `None`
/// otherwise (one of two equal lines next to each other went), when a line
/// moved, when nothing changed, and for a very long comment.
fn comment_edits<'a>(base: &[&str], side: &'a [&'a str]) -> Option<Vec<CommentEdit<'a>>> {
    const MAX_CELLS: usize = 1 << 20;
    let (rows, width) = (base.len(), side.len() + 1);
    if base == side || (rows + 1) * width > MAX_CELLS {
        return None;
    }
    // How many lines pair up at most above, and from, `base[i]` and `side[j]`.
    let mut above = vec![0u32; (rows + 1) * width];
    let mut from = above.clone();
    for i in 1..=rows {
        for j in 1..width {
            above[i * width + j] = if base[i - 1] == side[j - 1] {
                above[(i - 1) * width + j - 1] + 1
            } else {
                above[(i - 1) * width + j].max(above[i * width + j - 1])
            };
        }
    }
    for i in (0..rows).rev() {
        for j in (0..width - 1).rev() {
            from[i * width + j] = if base[i] == side[j] {
                from[(i + 1) * width + j + 1] + 1
            } else {
                from[(i + 1) * width + j].max(from[i * width + j + 1])
            };
        }
    }
    // Every pair that some best pairing has. Were there two, these would be
    // more than one holds.
    let most = from[0];
    let mut pairs = Vec::with_capacity(most as usize + 1);
    for i in 0..rows {
        for j in 0..width - 1 {
            let through = above[i * width + j] + 1 + from[(i + 1) * width + j + 1];
            if base[i] == side[j] && through == most {
                pairs.push((i, j));
            }
        }
    }
    if pairs.len() != most as usize {
        return None;
    }
    pairs.push((rows, side.len()));
    let mut edits = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in pairs {
        if i < x || j < y {
            edits.push((i..x, &side[j..y]));
        }
        (i, j) = (x + 1, y + 1);
    }
    let added: HashSet<&str> = edits.iter().flat_map(|(_, new)| *new).copied().collect();
    let moved = edits
        .iter()
        .flat_map(|(gone, _)| &base[gone.clone()])
        .any(|l| l.chars().any(char::is_alphanumeric) && added.contains(l));
    (!moved).then_some(edits)
}

/// Whether every line of the paragraph `text` is a comment.
pub(super) fn only_comments(text: &str, openers: &[&str]) -> bool {
    if openers.contains(&"#") {
        return text.lines().all(|l| l.starts_with('#'));
    }
    text.lines()
        .try_fold(false, |in_block, line| comment_only(line, in_block))
        == Some(false)
}

/// Whether merging by units could bring a section comment's old text back or
/// put an addition on its wrong side, so the line merge has to decide.
/// `units` are base's, ours' and theirs' before [`join`], `core_ends` where
/// the code of each one's last definition ends, and `stable` is what
/// [`stable`] said of them.
///
/// That takes a comment folded into other code in some version: all of them
/// when the split is refused, or one that sits in a header or class-end unit,
/// or at the end of the file in the last definition's unit ([`tail`]), in one
/// version and elsewhere in another. (One that stays in the same
/// such unit, or goes with it, merges with that unit; but a header only a
/// side has would lose the blank line between it and the other side's first
/// definition.) A comment a side edited out of such a unit counts too
/// ([`replaced_outside_host`]). The versions are then cut at the units all
/// three keep in order. Where both sides changed the same stretch, and
/// differently, such a comment in it after what all three start with is unsafe.
/// (What they end with doesn't help: both sides adding before a comment is
/// the case the split is for, and folding gets it wrong.)
///
/// A comment that is in the header everywhere is unsafe too when one side
/// dropped it and the other moved it within the header ([`moved_in_header`]).
pub(super) fn unsafe_to_fold(
    units: [&[Entity]; 3],
    src: [&str; 3],
    core_ends: [Option<usize>; 3],
    openers: &[&str],
    stable: bool,
) -> bool {
    let tails = [0, 1, 2].map(|i| tail(units[i], src[i], core_ends[i], openers));
    let hosts = |i: usize| {
        let text = move |e: &Entity| src[i].get(e.span.clone());
        let blank = |x: &Option<&str>| x.is_some_and(|x| x.trim().is_empty());
        let hosts = units[i].iter().filter(|e| is_host(e)).map(text);
        hosts.filter(move |x| !blank(x))
    };
    // The usual case, without building any token: the hosted comments are
    // the same in every version, and those at the end of the file are in the
    // same definition's unit too.
    if stable
        && tails[0] == tails[1]
        && tails[0] == tails[2]
        && hosts(0).eq(hosts(1))
        && hosts(0).eq(hosts(2))
    {
        return false;
    }
    if moved_in_header(units, src, openers) {
        return true;
    }
    let [Some(b), Some(o), Some(t)] = [0, 1, 2].map(|i| {
        let as_header = header_left_alone(units, i);
        tokens(units[i], src[i], &tails[i], as_header, openers)
    }) else {
        return true;
    };
    let versions = [&b, &o, &t];
    // With the split in use, only the comments the versions hold in
    // different places (how often each version has one, per place), and
    // those of a header base has none of.
    let mut uneven: HashSet<&str> = HashSet::new();
    if stable {
        type Places<'a> = HashMap<Option<&'a str>, [usize; 3]>;
        let mut places: HashMap<&str, Places> = HashMap::new();
        for (i, v) in versions.iter().enumerate() {
            for x in v.iter().filter(|x| x.comment) {
                let place = places.entry(&x.name).or_default();
                place.entry(x.host).or_default()[i] += 1;
            }
        }
        if !b.iter().any(|x| x.host == Some(HEADER)) {
            let new = o.iter().chain(&t);
            let new = new.filter(|x| x.comment && x.host == Some(HEADER));
            uneven.extend(new.map(|x| &*x.name));
        }
        let differs = |n: &[usize; 3]| n[0] != n[1] || n[0] != n[2];
        uneven.extend(
            places
                .iter()
                .filter(|(_, at)| at.len() > 1 && at.values().any(differs))
                .map(|(name, _)| *name),
        );
    }
    let at_risk = |x: &Token| x.comment && (!stable || uneven.contains(&*x.name));
    let cuts = anchors(versions);
    let mut from = [0; 3];
    // The last stretch has no anchor after it.
    let end = [b.len(), o.len(), t.len()];
    for to in cuts.into_iter().chain([end]) {
        let [b, o, t] = [0, 1, 2].map(|i| &versions[i][from[i]..to[i]]);
        if contested(b, o, t, at_risk) {
            return true;
        }
        from = to.map(|n| n + 1);
    }
    false
}

/// Whether one side dropped (deleted or edited) a comment of base's header
/// that the other side's line diff takes out and adds back elsewhere in the
/// header. The header is merged by lines on its own, where both sides then
/// delete the old copy and the new one survives, so the drop is lost without
/// a conflict. A span that doesn't fit its source counts as unsafe.
fn moved_in_header(units: [&[Entity]; 3], src: [&str; 3], openers: &[&str]) -> bool {
    let header = |i: usize| {
        let unit = units[i]
            .iter()
            .find(|e| e.kind == EntityKind::Interstitial && e.name == HEADER);
        unit.map_or(Some(""), |e| src[i].get(e.span.clone()))
    };
    let (Some(base), Some(ours), Some(theirs)) = (header(0), header(1), header(2)) else {
        return true;
    };
    if base.is_empty() || ours == base || theirs == base {
        return false;
    }
    let base_paragraphs = host_paragraphs(base);
    [(ours, theirs), (theirs, ours)]
        .into_iter()
        .any(|(side, other)| {
            // Counted, as a comment can repeat.
            let mut lost: HashMap<String, isize> = HashMap::new();
            for p in &base_paragraphs {
                *lost.entry(key(p)).or_insert(0) += 1;
            }
            for p in host_paragraphs(side) {
                *lost.entry(key(p)).or_insert(0) -= 1;
            }
            // Lines like ` *` or `//` say nothing about which comment moved.
            let dropped: HashSet<&str> = base_paragraphs
                .iter()
                .filter(|p| openers.iter().any(|o| p.starts_with(o)))
                .filter(|p| lost.get(&key(p)).is_some_and(|&n| n > 0))
                .flat_map(|p| p.lines().map(str::trim))
                .filter(|l| l.contains(char::is_alphanumeric))
                .collect();
            if dropped.is_empty() {
                return false;
            }
            let has = |lines: &[&str], range: Range<usize>| {
                let hunk = lines.get(range);
                hunk.map_or(true, |h| h.iter().any(|l| dropped.contains(l.trim())))
            };
            let [old, new] = [base, other].map(|v| v.split_inclusive('\n').collect::<Vec<_>>());
            [DiffAlgorithm::Myers, DiffAlgorithm::Histogram]
                .into_iter()
                .any(|alg| {
                    let (mut out, mut back) = (false, false);
                    for (removed, added) in diff_hunks(base, other, alg) {
                        out |= has(&old, removed);
                        back |= has(&new, added);
                    }
                    out && back
                })
        })
}

/// Whether both sides changed this stretch differently, with a comment that
/// is `at_risk` in some version, or one [`replaced_outside_host`], after the
/// tokens all three start with.
fn contested(b: &[Token], o: &[Token], t: &[Token], at_risk: impl Fn(&Token) -> bool) -> bool {
    let same = |x: &[Token], y: &[Token]| x.iter().map(Token::key).eq(y.iter().map(Token::key));
    if same(o, b) || same(t, b) || same(o, t) {
        return false;
    }
    let common = b
        .iter()
        .zip(o)
        .zip(t)
        .take_while(|((b, o), t)| b.key() == o.key() && b.key() == t.key())
        .count();
    let [b, o, t] = [b, o, t].map(|v| &v[common..]);
    [b, o, t].iter().any(|v| v.iter().any(&at_risk))
        || replaced_outside_host(b, o, t)
        || replaced_outside_host(b, t, o)
}

/// Whether `side` seems to have edited a comment that base holds in a header
/// or class-end unit and put code before it: the comment is gone, and a new
/// one is outside that unit. By units that is a delete plus an unrelated
/// addition, so `other`'s delete or own edit of the comment raises no
/// conflict, and `other`'s additions can land on the wrong side of it.
fn replaced_outside_host(base: &[Token], side: &[Token], other: &[Token]) -> bool {
    let has = |v: &[Token], x: &Token| v.iter().any(|y| y.key() == x.key());
    let mut gone = base
        .iter()
        .filter(|x| x.comment && x.host.is_some() && !has(side, x));
    gone.any(|x| {
        side.iter()
            .any(|y| y.comment && y.host != x.host && !has(base, y))
            && (!has(other, x) || other.iter().any(|y| !has(base, y)))
    })
}

/// Where each unit that all three versions hold once, in the same order,
/// sits in each of them. Comments and hosted paragraphs are no anchors, and
/// neither is a unit another one moved across.
fn anchors(versions: [&Vec<Token>; 3]) -> Vec<[usize; 3]> {
    // Per key, its count and last position in each version.
    let mut seen: HashMap<(EntityKind, &str), [(usize, usize); 3]> = HashMap::new();
    for (i, v) in versions.iter().enumerate() {
        for (at, x) in v.iter().enumerate() {
            let slot = &mut seen.entry(x.key()).or_default()[i];
            *slot = (slot.0 + 1, at);
        }
    }
    let shared = |x: &Token| {
        let at = seen.get(&x.key())?;
        (!x.comment && x.host.is_none() && at.iter().all(|&(n, _)| n == 1))
            .then(|| at.map(|(_, k)| k))
    };
    let common: Vec<[usize; 3]> = versions[0].iter().filter_map(shared).collect();
    let mut keep = vec![true; common.len()];
    for (side, v) in versions.iter().enumerate().skip(1) {
        let rank: HashMap<usize, usize> = common
            .iter()
            .enumerate()
            .map(|(rank, at)| (at[side], rank))
            .collect();
        let mut max = 0;
        let ranks = (0..v.len()).filter_map(|at| rank.get(&at));
        for (k, &rank) in ranks.enumerate() {
            max = max.max(rank);
            if rank != k || max != k {
                keep[rank] = false;
            }
        }
    }
    common
        .into_iter()
        .zip(keep)
        .filter_map(|(at, keep)| keep.then_some(at))
        .collect()
}

/// Fold every section-comment unit back into the unit before it, as
/// [`units`](super::units) does without the split.
pub(super) fn join(units: &mut Vec<Entity>) {
    if !units.iter().any(is_comment) {
        return;
    }
    let mut out: Vec<Entity> = Vec::with_capacity(units.len());
    for e in units.drain(..) {
        match out.last_mut() {
            Some(prev) if is_comment(&e) => prev.span.end = e.span.end,
            _ => out.push(e),
        }
    }
    *units = out;
}

/// A comment one side reworded right where the other side inserted code, as
/// line ranges.
struct Reworded {
    /// Which side reworded it: 1 for ours, 2 for theirs.
    by: usize,
    /// The old lines in base, and the new ones in `by`.
    old: Range<usize>,
    new: Range<usize>,
    /// The inserted lines on the other side; the old comment follows them.
    inserted: Range<usize>,
}

/// Line hunks from base to one side ([`diff_ranges`]).
type Hunks = Vec<(Range<usize>, Range<usize>)>;

/// Merges `texts` (base, ours, theirs) of one unit in which a side adds
/// whole statements right before a comment that the other side only rewords:
/// the line merge conflicts, since the two hunks touch. The rewording is
/// written into base and into the inserting side, and the three texts are
/// merged by line again, so all code merges as if nobody had touched the
/// comment. `None` leaves the conflict, which any doubt does.
pub(super) fn insert_before_reworded(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &MergeOptions,
    lang: Language,
) -> Option<String> {
    let known = [
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Python,
        Language::Go,
    ];
    let body = matches!(
        kind,
        EntityKind::Function | EntityKind::Method | EntityKind::Statement
    );
    if !known.contains(&lang) || !body {
        return None;
    }
    let lines = texts.map(|s| s.split_inclusive('\n').collect::<Vec<_>>());
    let [base, ours, theirs] = texts;
    let hunks = [
        Hunks::new(),
        diff_ranges(base, ours, opts.diff_algorithm),
        diff_ranges(base, theirs, opts.diff_algorithm),
    ];
    let mut found = Vec::new();
    for by in [1, 2] {
        for (old, new) in &hunks[by] {
            let inserted = hunks[3 - by]
                .iter()
                .find(|(b, _)| b.is_empty() && b.start == old.start);
            let Some((_, inserted)) = inserted else {
                continue;
            };
            let place = Reworded {
                by,
                old: old.clone(),
                new: new.clone(),
                inserted: inserted.clone(),
            };
            if place.reads_one_way(&lines, lang) && place.is_unrelated(&lines, &hunks[by]) {
                found.push(place);
            }
        }
    }
    if found.is_empty() {
        return None;
    }
    // Only now is a parse worth its time: one for each version.
    let [b, o, t] = texts.map(|s| Code::parse(s, kind, lang));
    let code = [b?, o?, t?];
    found.retain(|p| p.is_between_statements(&code, &hunks).is_some());
    if found.is_empty() {
        return None;
    }
    let mut folded = lines.clone();
    // From the last line up, so the ranges further up stay right.
    found.sort_by_key(|p| std::cmp::Reverse(p.old.start));
    for p in &found {
        let new = lines[p.by].get(p.new.clone())?;
        let copy = p.inserted.end..p.inserted.end + p.old.len();
        for (version, at) in [(0, p.old.clone()), (3 - p.by, copy)] {
            folded[version].get(at.clone())?;
            folded[version].splice(at, new.iter().copied());
        }
    }
    let [b, o, t] = folded.map(|v| v.concat());
    let merged = merge_lines_with_options(&b, &o, &t, &Labels::default(), opts);
    merged.is_clean().then_some(merged.text)
}

impl Reworded {
    /// Whether both hunks hold nothing but whole-line comments at one
    /// indentation, none of them a directive or commented-out code, and no
    /// line of them could be paired with another one.
    fn reads_one_way(&self, lines: &[Vec<&str>; 3], lang: Language) -> bool {
        let inserter = &lines[3 - self.by];
        let (Some(old), Some(new)) = (
            lines[0].get(self.old.clone()),
            lines[self.by].get(self.new.clone()),
        ) else {
            return false;
        };
        let copy = inserter.get(self.inserted.end..self.inserted.end + old.len());
        if old.is_empty() || new.is_empty() || copy != Some(old) {
            return false;
        }
        let indent = |l: &str| l.len() - l.trim_start().len();
        let first = &old[0][..indent(old[0])];
        let prose = |l: &&str| l[..indent(l)] == *first && is_prose(l.trim(), lang);
        let count = |v: &[&str], l: &str| v.iter().filter(|x| x.trim() == l.trim()).count();
        old.iter().chain(new).all(prose)
            && old
                .iter()
                .all(|l| count(&lines[0], l) == 1 && count(inserter, l) == 1)
            && new.iter().all(|l| {
                count(&lines[self.by], l) == 1 && count(&lines[0], l) + count(inserter, l) == 0
            })
    }

    /// Whether nothing the rewording side wrote (`hunks`, its new comment
    /// included) names something that only the inserted code does: then both
    /// sides may be about the same new statement.
    fn is_unrelated(&self, lines: &[Vec<&str>; 3], hunks: &Hunks) -> bool {
        let Some(inserted) = lines[3 - self.by].get(self.inserted.clone()) else {
            return false;
        };
        let code: Vec<&str> = inserted
            .iter()
            .copied()
            .filter(|l| !["//", "#"].iter().any(|c| l.trim_start().starts_with(c)))
            .collect();
        let new: Vec<&str> = hunks
            .iter()
            .filter_map(|(_, r)| lines[self.by].get(r.clone()))
            .flatten()
            .copied()
            .collect();
        let base_words: HashSet<String> = lines[0].iter().flat_map(|l| words(l)).collect();
        let new_words: HashSet<String> = new.iter().flat_map(|l| words(l)).collect();
        // `wrapper` and `wrappers` are one word.
        let alike = |a: &str, b: &str| {
            a == b || (a.len().min(b.len()) >= 4 && (a.starts_with(b) || b.starts_with(a)))
        };
        let named = code
            .iter()
            .flat_map(|l| words(l))
            .filter(|w| !base_words.contains(w))
            .any(|w| new_words.iter().any(|n| alike(&w, n)));
        // A new name made of old words: `retryCount`, "the retry count".
        let base_names: HashSet<&str> = lines[0].iter().flat_map(|l| names(l)).collect();
        let squash = |s: &str| -> String {
            let kept = s.chars().filter(|c| c.is_alphanumeric());
            kept.flat_map(char::to_lowercase).collect()
        };
        let spelled = squash(&new.concat());
        let spelled_out = code
            .iter()
            .flat_map(|l| names(l))
            .filter(|n| !base_names.contains(n))
            .map(squash)
            .any(|n| n.len() >= 4 && spelled.contains(&n));
        !named && !spelled_out
    }

    /// Whether the syntax trees agree: the comment leads the same statement
    /// of a block in every version, no side changed that statement, and the
    /// inserted lines are whole statements of the same block.
    fn is_between_statements(&self, code: &[Code; 3], hunks: &[Hunks; 3]) -> Option<()> {
        let inserter = &code[3 - self.by];
        let (_, statement) = code[0].led_by(self.old.clone())?;
        code[self.by].led_by(self.new.clone())?;
        let copy = self.inserted.end..self.inserted.end + self.old.len();
        let (block, _) = inserter.led_by(copy)?;
        if code[0].continues_comment(self.old.start) {
            return None;
        }
        let touched = hunks.iter().flatten().any(|(b, _)| {
            b.start <= statement.end && b.end >= self.old.end && *b != self.old && {
                // The insertion itself is at the comment's first line.
                !(b.is_empty() && b.start == self.old.start)
            }
        });
        if touched {
            return None;
        }
        // The inserted lines without the blank ones around them.
        let mut rows = self.inserted.clone();
        while inserter.is_blank(rows.start) && rows.start < rows.end {
            rows.start += 1;
        }
        while rows.start < rows.end && inserter.is_blank(rows.end - 1) {
            rows.end -= 1;
        }
        if rows.is_empty() {
            return None;
        }
        let from = inserter.span(rows.start)?.start;
        let to = inserter.span(rows.end - 1)?.end;
        let children = named_children(block);
        let starts = children.iter().any(|n| n.start_byte() == from);
        let ends = children
            .iter()
            .any(|n| n.end_byte() == to && n.kind() != "comment");
        (starts && ends).then_some(())
    }
}

/// One version of a unit, parsed. `spans` has the bytes of each line of the
/// unit in the parsed text, without the whitespace around it.
struct Code {
    tree: tree_sitter::Tree,
    spans: Vec<Range<usize>>,
}

impl Code {
    fn parse(text: &str, kind: EntityKind, lang: Language) -> Option<Code> {
        let method = kind == EntityKind::Method && !matches!(lang.name(), "python" | "go");
        // A method of a JS or TS class is no program on its own.
        let (before, after) = if method {
            ("class Y {\n", "\n}\n")
        } else {
            ("", "")
        };
        let tree = parse_with_tree(lang, &[before, text, after].concat())
            .ok()?
            .tree;
        let mut at = before.len();
        let mut spans = Vec::new();
        for line in text.split_inclusive('\n') {
            let start = at + line.len() - line.trim_start().len();
            spans.push(start..start + line.trim().len());
            at += line.len();
        }
        Some(Code { tree, spans })
    }

    fn span(&self, row: usize) -> Option<Range<usize>> {
        self.spans.get(row).cloned()
    }

    fn is_blank(&self, row: usize) -> bool {
        self.spans.get(row).is_some_and(|s| s.is_empty())
    }

    /// The comment that is all of line `row`, not text in a string.
    fn comment(&self, row: usize) -> Option<Node<'_>> {
        let span = self.span(row).filter(|s| !s.is_empty())?;
        let node = self
            .tree
            .root_node()
            .descendant_for_byte_range(span.start, span.end)?;
        (node.kind() == "comment" && node.start_byte() == span.start).then_some(node)
    }

    /// The block that holds the comment lines `rows`, and the lines of the
    /// statement that starts right below them or below more comment lines.
    fn led_by(&self, rows: Range<usize>) -> Option<(Node<'_>, Range<usize>)> {
        let block = self.comment(rows.start)?.parent()?;
        if !matches!(block.kind(), "statement_block" | "block" | "statement_list") {
            return None;
        }
        let mut row = rows.start;
        while let Some(node) = self.comment(row) {
            if node.parent()? != block {
                return None;
            }
            row += 1;
        }
        if row < rows.end {
            return None;
        }
        let start = self.span(row).filter(|s| !s.is_empty())?.start;
        let next = named_children(block)
            .into_iter()
            .find(|n| n.start_byte() == start)?;
        let end = next.end_byte();
        let below = self.spans.iter().skip(row).take_while(|s| s.start < end);
        Some((block, row..row + below.count()))
    }

    /// Whether the line above `row` is, or ends, a comment of its own.
    fn continues_comment(&self, row: usize) -> bool {
        let Some(above) = row.checked_sub(1).and_then(|r| self.span(r)) else {
            return false;
        };
        if above.is_empty() {
            return false;
        }
        let last = above.end - 1;
        let node = self.tree.root_node().descendant_for_byte_range(last, last);
        node.is_some_and(|n| {
            n.kind() == "comment" && self.spans.iter().any(|s| s.start == n.start_byte())
        })
    }
}

/// Whether the trimmed line `line` is a line comment for people: no
/// directive to a tool and no commented-out code.
fn is_prose(line: &str, lang: Language) -> bool {
    const DIRECTIVES: [&str; 23] = [
        "@ts-",
        "@jsx",
        "eslint",
        "jshint",
        "prettier-ignore",
        "biome-ignore",
        "deno-",
        "oxlint",
        "istanbul",
        "c8 ignore",
        "v8 ignore",
        "webpack",
        "#region",
        "#endregion",
        "noqa",
        "type:",
        "pylint",
        "pyright",
        "mypy:",
        "pragma",
        "fmt:",
        "nolint",
        "nosec",
    ];
    let opener = if lang == Language::Python { "#" } else { "//" };
    let Some(text) = line.strip_prefix(opener) else {
        return false;
    };
    // `//go:embed`, `//nolint`, `//export f`.
    if lang == Language::Go && !text.is_empty() && !text.starts_with([' ', '\t']) {
        return false;
    }
    let lower = text.to_lowercase();
    let called = text.match_indices('(').any(|(at, _)| {
        text[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | ')' | ']'))
    });
    !called && !text.ends_with([';', '{', '}']) && !DIRECTIVES.iter().any(|d| lower.contains(d))
}

/// The names in `line`: runs of letters, digits, `_` and `$`.
fn names(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
        .filter(|w| !w.is_empty())
}

/// The words that `line`'s names are made of, in lower case: `retryCount`
/// and `retry_count` are `retry` and `count`.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for name in names(line) {
        let mut word = String::new();
        let mut after_lower = false;
        for c in name.chars() {
            if matches!(c, '_' | '$') || (c.is_uppercase() && after_lower) {
                out.push(std::mem::take(&mut word));
            }
            after_lower = c.is_lowercase() || c.is_numeric();
            if !matches!(c, '_' | '$') {
                word.extend(c.to_lowercase());
            }
        }
        out.push(word);
    }
    out.retain(|w| !w.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_need_blank_lines_around_column_zero_comments() {
        let c = &["//", "/*", "*"];
        let py = &["#"];
        // (text, at line start, rest, openers, paragraph ends)
        type Case<'a> = (&'a str, bool, &'a str, &'a [&'a str], Option<&'a [usize]>);
        let cases: &[Case] = &[
            ("\n// ---- fixtures\n", true, "\n", c, Some(&[18])),
            // The rest of the previous unit's line, then a blank line.
            ("\n\n// ---- fixtures\n", false, "\n", c, Some(&[19])),
            ("\n/*\n * block\n */\n", true, "\n", c, Some(&[17])),
            ("\n/* one */\n/*\n\n  two\n*/\n", true, "\n", c, Some(&[24])),
            // Two paragraphs.
            ("\n# helpers\n\n# more\n", true, "\n\n", py, Some(&[11, 19])),
            ("\n// a\n// b\n\n\n// c\n", true, "\n", c, Some(&[11, 18])),
            ("\n/*\n  open\n", true, "\n", c, None),
            // No blank line before: a trailing comment of the unit before.
            ("// note\n", true, "\n", c, None),
            ("\n// note\n", false, "\n", c, None),
            ("  // end\n\n// x\n", false, "\n", c, None),
            // No blank line after: it leads into the next definition.
            ("\n// doc\n", true, "", c, None),
            // Indented, or code among the comments.
            ("\n  // indented\n", true, "\n", c, None),
            ("\n// a\nmain();\n", true, "\n", c, None),
            ("\n# a\n", true, "\n", c, None),
            ("\n// a\n", true, "\n", py, None),
            // Code after a comment's end (bead yonk-a9k0j).
            ("\n/* init */ setup();\n", true, "\n", c, None),
            ("\n/*\n x\n*/ setup();\n", true, "\n", c, None),
            ("\n/* a */ /* b */ f();\n", true, "\n", c, None),
            ("\n* a */ f();\n", true, "\n", c, None),
            // Comments alone still are.
            ("\n/* a */ /* b */\n", true, "\n", c, Some(&[17])),
            ("\n/* a */ // b\n", true, "\n", c, Some(&[14])),
            ("\n/* a */ /* b\n c */\n", true, "\n", c, Some(&[20])),
            ("\n/* a */ /* b\n", true, "\n", c, None),
            // Nothing but blank lines.
            ("\n\n", true, "\n", c, None),
        ];
        for &(text, start, rest, openers, want) in cases {
            let got = paragraphs(text, start, rest, openers);
            assert_eq!(got.as_deref(), want, "{text:?}");
        }
    }

    #[test]
    fn key_trims_and_never_looks_like_a_duplicate_key() {
        assert_eq!(key("\n// a  \n\n// b\n"), "$comment:// a\n// b");
        assert_eq!(super::super::family(&key("\n#1\n")), key("\n#1\n"));
    }

    fn unit(kind: EntityKind, name: &str, span: std::ops::Range<usize>) -> Entity {
        Entity {
            kind,
            name: name.into(),
            span,
        }
    }

    #[test]
    fn stable_only_when_comments_are_kept_in_place() {
        let f = |n: &str| unit(EntityKind::Function, n, 0..0);
        let c = |n: &str| unit(EntityKind::Interstitial, &format!("{COMMENT}{n}"), 0..0);
        let base = vec![f("a"), c("x"), f("b")];
        // (ours, theirs, want)
        let cases = vec![
            // Insertions before and after the comment.
            (
                vec![f("a"), f("n"), c("x"), f("b")],
                vec![f("a"), f("m"), c("x"), f("b")],
                true,
            ),
            (
                vec![f("a"), c("x"), f("n"), f("b")],
                vec![f("a"), c("x"), f("m"), f("b")],
                true,
            ),
            // Deletes around it.
            (vec![c("x"), f("b")], vec![f("a"), c("x")], true),
            // A pure delete on one side.
            (
                vec![f("a"), f("b")],
                vec![f("a"), f("n"), c("x"), f("b")],
                true,
            ),
            // A delete while the other side adds a comment.
            (
                vec![f("a"), f("b")],
                vec![f("a"), c("x"), c("y"), f("b")],
                false,
            ),
            // A delete, but the unit before grew: the comment may be in it.
            (
                vec![unit(EntityKind::Function, "a", 0..5), f("b")],
                base.clone(),
                false,
            ),
            // A new comment on one side.
            (vec![f("a"), c("x"), c("y"), f("b")], base.clone(), true),
            // Edited (deleted on one side).
            (vec![f("a"), c("x2"), f("b")], base.clone(), false),
            // Added on both sides.
            (
                vec![f("a"), c("x"), c("y")],
                vec![c("y"), f("a"), c("x"), f("b")],
                false,
            ),
            // Repeated in one version.
            (vec![f("a"), c("x"), f("b"), c("x")], base.clone(), false),
            // Moved, or a unit moved across it.
            (vec![f("a"), f("b"), c("x")], base.clone(), false),
            (base.clone(), vec![f("b"), c("x"), f("a")], false),
        ];
        for (k, (o, t, want)) in cases.into_iter().enumerate() {
            assert_eq!(stable(&base, &o, &t), want, "case {k}");
            assert_eq!(stable(&base, &t, &o), want, "case {k} swapped");
        }
        let none = vec![f("a"), f("b")];
        assert!(stable(&none, &none, &none));
    }

    #[test]
    fn unsafe_to_fold_only_where_both_sides_changed_a_stretch_with_a_comment() {
        // Capitals are comments, small letters functions, `^` a header that
        // holds the comment `X`.
        const HEAD: &str = "// X\n";
        let version = |s: &str| -> Vec<Entity> {
            s.chars()
                .map(|c| match c {
                    '^' => unit(EntityKind::Interstitial, HEADER, 0..HEAD.len()),
                    'A'..='Z' => unit(EntityKind::Interstitial, &format!("{COMMENT}// {c}"), 0..0),
                    _ => unit(EntityKind::Function, &c.to_string(), 0..0),
                })
                .collect()
        };
        // (base, ours, theirs, stable, want)
        let cases = [
            ("aXb", "acXb", "adYb", false, true),
            ("aXb", "adYb", "ab", false, true),
            // The same, but the split is used.
            ("aXb", "acXb", "adXb", true, false),
            // Held by the header in some versions only.
            ("^a", "bXa", "a", true, true),
            ("^a", "bXa", "^a", true, false),
            // In the header wherever it is: the header is one unit.
            ("^a", "ba", "a", true, false),
            ("^ab", "Yab", "^b", true, false),
            // Edited out of the header, against a delete, an edit and an
            // addition; not when the other side leaves its place alone.
            ("^a", "dYa", "a", true, true),
            ("^a", "dYa", "cZa", true, true),
            ("^a", "dYa", "^ca", true, true),
            ("^abZe", "dYabZe", "abZe", true, true),
            ("^a", "dYa", "^a", true, false),
            ("^ab", "dYab", "^acb", true, false),
            // Deleted by both, with a new comment elsewhere.
            ("^ab", "aYb", "ab", true, false),
            // A header base lacks.
            ("ab", "^ab", "cab", true, true),
            ("ab", "^ab", "acb", true, false),
            ("^bYe", "^cbYe", "^Ye", false, true),
            // Only another comment is in a header, on one side.
            ("aYb", "^acYb", "adYb", true, false),
            // Changes in different stretches.
            ("aXbc", "aYbc", "aXbdc", false, false),
            // What all three start with is left out, what they end with isn't.
            ("aXb", "aXcb", "aXdb", false, false),
            ("aXb", "acXb", "adXb", false, true),
            // A moved definition is no anchor.
            ("aXbc", "bacYd", "aeXbc", false, true),
            // A repeated comment.
            ("aXbXc", "adXbXc", "aeXbXc", false, true),
            ("aXbXc", "aXdbXc", "aXbXec", false, false),
            // Identical sides, and one side unchanged.
            ("aXb", "acYb", "acYb", false, false),
            ("aXb", "aXb", "acYb", false, false),
            // Empty files.
            ("", "", "", false, false),
            ("", "aX", "bY", false, true),
            ("aXb", "", "acXb", false, true),
        ];
        for (b, o, t, stable, want) in cases {
            let [vb, vo, vt] = [b, o, t].map(version);
            for v in [[&vb[..], &vo, &vt], [&vb[..], &vt, &vo]] {
                let got = unsafe_to_fold(v, [HEAD; 3], [None; 3], &["//"], stable);
                assert_eq!(got, want, "{b:?} {o:?} {t:?}");
            }
        }
        // A span outside the source is unsafe, not a panic.
        let bad = version("^a");
        assert!(unsafe_to_fold(
            [&bad; 3],
            [""; 3],
            [None; 3],
            &["//"],
            false
        ));
    }

    #[test]
    fn tail_is_the_comments_that_end_the_file() {
        let c = &["//", "/*", "*"][..];
        let py = &["#"][..];
        // (code of the last definition, the rest of its unit, openers, want)
        type Case<'a> = (&'a str, &'a str, &'a [&'a str], &'a [&'a str]);
        let cases: &[Case] = &[
            ("f()", "\n\n// x\n", c, &["// x\n"]),
            ("f()", ";\n\n// x\n", c, &["// x\n"]),
            ("f()", " // end\n\n// x\n", c, &["// x\n"]),
            // The definition's code ends with its line.
            ("f()\n", "\n# x\n", py, &["# x\n"]),
            // Code before the comments, and after them.
            ("f()", "\n\nmain();\n\n// x\n", c, &["// x\n"]),
            ("f()", "\n\n// x\n\nmain();\n", c, &[]),
            ("f()", "\n\n// x\nmain();\n", c, &[]),
            ("f()", "\n\n/* x */ main();\n", c, &[]),
            // Two paragraphs, a block comment.
            (
                "f()",
                "\n\n// x\n// y\n\n\n// z\n",
                c,
                &["// x\n// y\n", "// z\n"],
            ),
            ("f()", "\n\n/*\n x\n\n y */\n", c, &["/*\n x\n\n y */\n"]),
            ("f()", "\n\n/* x\n", c, &["/* x\n"]),
            // No final newline, CRLF.
            ("f()", "\n\n// x", c, &["// x"]),
            ("f()", "\r\n\r\n// x\r\n", c, &["// x\r\n"]),
            // Indented, another language's, on the last line, or none.
            ("f()", "\n\n  // x\n", c, &[]),
            ("f()", "\n\n# x\n", c, &[]),
            ("f()", " // x", c, &[]),
            ("f()", "", c, &[]),
        ];
        for &(code, rest, openers, want) in cases {
            let src = format!("{code}{rest}\n");
            let units = [
                unit(EntityKind::Function, "f", 0..src.len() - 1),
                unit(EntityKind::Interstitial, TRAILER, src.len() - 1..src.len()),
            ];
            let want = (!want.is_empty()).then(|| ("f", want.to_vec()));
            for units in [&units[..], &units[..1]] {
                assert_eq!(
                    tail(units, &src, Some(code.len()), openers),
                    want,
                    "{src:?}"
                );
            }
            // No definition, or an offset outside the source.
            assert_eq!(tail(&units[1..], &src, None, openers), None);
            assert_eq!(tail(&units, &src, Some(src.len() + 1), openers), None);
        }
    }

    #[test]
    fn moved_in_header_only_for_a_comment_dropped_and_moved() {
        const XY: &str = "// X\n\n// Y\n";
        const DOC: &str = "/*\n * X\n */\n\n// Y\n";
        // (base, ours, theirs, want), each a header; "" is a file without.
        let cases = [
            // Dropped by one side, moved by the other.
            (XY, "// Y\n", "// Y\n// more\n\n// X\n", true),
            ("// X\n\n// Y\n\n// Z\n", XY, "// Z\n\n// X\n\n// Y\n", true),
            // Edited, not deleted.
            (XY, "// W\n\n// Y\n", "// Y\n// more\n\n// X\n", true),
            // Dropped, but the other side changed another comment.
            (XY, "// Y\n", "// X\n\n// W\n", false),
            // Moved, but not dropped.
            (
                XY,
                "// X\n\n// Y\n\n// Z\n",
                "// Y\n// more\n\n// X\n",
                false,
            ),
            // One side left the header alone.
            (XY, XY, "// Y\n// more\n\n// X\n", false),
            // Only the frame of the dropped comment is added.
            (
                DOC,
                "// Y\n",
                "/*\n * X\n */\n\n/*\n * new\n */\n\n// Y\n",
                false,
            ),
            // One of two copies dropped, and none.
            (
                "// X\n\n// X\n\n// Y\n",
                "// X\n\n// Y\n",
                "// X\n\n// Y\n// more\n\n// X\n",
                true,
            ),
            (
                "// X\n\n// X\n\n// Y\n",
                "// X\n\n// X\n\n// W\n",
                "// X\n\n// Y\n// more\n\n// X\n",
                false,
            ),
            // A look-alike is added, and no copy taken out.
            (
                "// X\n\n// X\n",
                "// X\n\n// W\n",
                "// X\n// more\n\n// X\n\n// X\n",
                false,
            ),
            // No header on one side, or in base.
            (XY, "", "// Y\n// more\n\n// X\n", true),
            (XY, "", "// X\n", false),
            ("", "// X\n", "// Y\n", false),
        ];
        let header = |s: &str| match s {
            "" => Vec::new(),
            s => vec![unit(EntityKind::Interstitial, HEADER, 0..s.len())],
        };
        let c = &["//", "/*", "*"];
        for (b, o, t, want) in cases {
            for (o, t) in [(o, t), (t, o)] {
                let [vb, vo, vt] = [b, o, t].map(header);
                let got = moved_in_header([&vb, &vo, &vt], [b, o, t], c);
                assert_eq!(got, want, "{b:?} {o:?} {t:?}");
            }
        }
        // A span outside the source.
        let [x, y] = [XY, "// Y\n"].map(header);
        assert!(moved_in_header([&x, &y, &x], [XY, "", XY], c));
    }

    #[test]
    fn host_paragraphs_keep_block_comments_whole() {
        let text = "}\n\n/*\n a\n\n b */\n\n\n// c\n// d\n";
        let want = ["}\n", "/*\n a\n\n b */\n", "// c\n// d\n"];
        assert_eq!(host_paragraphs(text), want);
        assert!(host_paragraphs("\n \n").is_empty());
    }

    #[test]
    fn look_alike_finds_comments_with_the_same_first_line() {
        const TS: &[&str] = &["//", "/*", "*"];
        const PY: &[&str] = &["#"];
        // (name, openers, versions, want)
        let cases: [(&str, &[&str], [&str; 3], bool); 17] = [
            ("repeated", TS, ["", "// x\n\nf();\n\n// x\n", ""], true),
            ("repeated", PY, ["", "", "# x\n\nf()\n\n# x\n"], true),
            (
                "second line",
                TS,
                ["// x\n", "// x\n", "// x\n// y\n"],
                true,
            ),
            ("second line", PY, ["# x\n", "# x\n# y\n", "# x\n"], true),
            (
                "repeated block",
                TS,
                ["/*\n x\n\n y */\n\nf();\n\n/*\n x\n\n y */\n", "", ""],
                true,
            ),
            ("repeated, CRLF", TS, ["// x\r\n\r\n// x\r\n", "", ""], true),
            ("unique", TS, ["// x\n\n// y\n", "// z\n", "// w\n"], false),
            ("kept", PY, ["# x\n\nf()\n", "g()\n\n# x\n", "# x"], false),
            ("kept, CRLF", PY, ["# x\r\n# y\r\n"; 3], false),
            (
                "indented",
                TS,
                ["f(() => {\n\n  // x\n\n  // x\n\n});\n", "", ""],
                false,
            ),
            (
                "above code",
                TS,
                ["// x\nf();\n\n// x\ng();\n", "", ""],
                false,
            ),
            ("above code", PY, ["# x\nf()\n\n# x\ng()\n", "", ""], false),
            (
                "code behind a block",
                TS,
                ["/* x */ f();\n\n/* x */ f();\n", "", ""],
                false,
            ),
            ("empty", TS, [""; 3], false),
            ("blank", PY, ["\n \n", "\r\n", "\n"], false),
            ("unclosed", TS, ["/*", "/*\n\n/*\n", "/* x\n\n// y"], false),
            ("lone star", TS, ["* x\n\n* x\n", "", ""], false),
        ];
        for (name, openers, versions, want) in cases {
            assert_eq!(look_alike(versions, openers), want, "{name}: {versions:?}");
        }
    }

    #[test]
    fn join_folds_comments_into_the_unit_before() {
        let mut u = vec![
            unit(EntityKind::Import, "import", 0..10),
            unit(EntityKind::Interstitial, "$comment:// x", 10..20),
            unit(EntityKind::Function, "f", 20..30),
        ];
        join(&mut u);
        assert_eq!(
            u,
            vec![
                unit(EntityKind::Import, "import", 0..20),
                unit(EntityKind::Function, "f", 20..30),
            ]
        );
    }
}

#[cfg(test)]
mod merge_tests {
    use crate::line::{merge_lines_with_options, DiffAlgorithm};
    use crate::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
    use crate::{MergeOptions, MergeOutcome};
    use std::path::Path;

    fn report(path: &str, base: &str, ours: &str, theirs: &str) -> MergeReport {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("never errors")
    }

    fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
        report(path, base, ours, theirs).outcome
    }

    /// The text of git's line merge with `diff_algorithm`, if it is clean.
    fn git(diff_algorithm: DiffAlgorithm, [b, o, t]: [&str; 3]) -> Option<String> {
        let opts = crate::line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        };
        let r = merge_lines_with_options(b, o, t, &Default::default(), &opts);
        r.is_clean().then_some(r.text)
    }

    const BASE: &str = "import { a } from \"a\";\n\n// ---- helpers\n\nfunction f() {}\n";

    #[test]
    fn both_sides_insert_next_to_a_section_comment_merge_clean() {
        // (ours, theirs, expected): insertions before the comment (the
        // fixtures cover each language) and after it.
        let cases = [
            (
                "import { a } from \"a\";\n\nfunction x() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\nfunction x() {}\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
            ),
            (
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction x() {}\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction y() {}\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction x() {}\n\nfunction y() {}\n\nfunction f() {}\n",
            ),
            // A section comment between two functions, not after imports.
            (
                "function e() {}\n\nfunction x() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "function e() {}\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "function e() {}\n\nfunction x() {}\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
            ),
        ];
        for (k, (ours, theirs, want)) in cases.into_iter().enumerate() {
            let base = if k == 2 {
                "function e() {}\n\n// ---- helpers\n\nfunction f() {}\n"
            } else {
                BASE
            };
            assert_eq!(
                merge("f.ts", base, ours, theirs),
                MergeOutcome::Clean(want.into()),
                "case {k}"
            );
        }
    }

    #[test]
    fn a_deleted_comment_stays_deleted_next_to_an_insert() {
        let base = "function a() {}\n\n// ---- helpers\n\nfunction b() {}\n";
        let ours = "function a() {}\n\nfunction d() {}\n\n// ---- helpers\n\nfunction b() {}\n";
        let theirs = "function a() {}\n\nfunction b() {}\n";
        let want = "function a() {}\n\nfunction d() {}\n\nfunction b() {}\n";
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            assert_eq!(
                merge("f.ts", base, o, t),
                MergeOutcome::Clean(want.into()),
                "{o:?}"
            );
        }
    }

    #[test]
    fn section_comment_changes_are_never_merged_wrongly() {
        // (ours, theirs, check of a clean result; None: must conflict)
        type Check = Option<fn(&str) -> bool>;
        let cases: [(&str, &str, Check); 5] = [
            // Both edit the comment differently.
            (
                "import { a } from \"a\";\n\n// ---- utils\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- tools\n\nfunction f() {}\n",
                None,
            ),
            // One deletes it, the other edits it.
            (
                "import { a } from \"a\";\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- tools\n\nfunction f() {}\n",
                None,
            ),
            // One edits it, the other inserts right before it.
            (
                "import { a } from \"a\";\n\n// ---- tools\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                Some(|m| {
                    m.contains("// ---- tools")
                        && !m.contains("// ---- helpers")
                        && m.find("function y").unwrap_or(usize::MAX) < m.find("// ----").unwrap_or(0)
                }),
            ),
            // Both add the same new section comment at different places:
            // both copies stay.
            (
                "import { a } from \"a\";\n\n// ---- new\n\nfunction x() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                "import { a } from \"a\";\n\n// ---- helpers\n\nfunction f() {}\n\n// ---- new\n\nfunction y() {}\n",
                Some(|m| m.matches("// ---- new").count() == 2),
            ),
            // One moves the comment below `f`, the other adds before it:
            // the move is kept.
            (
                "import { a } from \"a\";\n\nfunction f() {}\n\n// ---- helpers\n",
                "import { a } from \"a\";\n\nfunction y() {}\n\n// ---- helpers\n\nfunction f() {}\n",
                Some(|m| {
                    m.matches("// ---- helpers").count() == 1
                        && m.find("function f").unwrap_or(usize::MAX)
                            < m.find("// ---- helpers").unwrap_or(0)
                }),
            ),
        ];
        for (k, (ours, theirs, check)) in cases.into_iter().enumerate() {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                match (merge("f.ts", BASE, o, t), check) {
                    (MergeOutcome::Clean(m), None) => panic!("case {k}: false clean merge {m:?}"),
                    (MergeOutcome::Clean(m), Some(ok)) => assert!(ok(&m), "case {k}: {m:?}"),
                    (MergeOutcome::Conflict { .. }, _) => {}
                }
            }
        }
    }

    /// A file from space-separated items: a capital is a section comment, a
    /// small letter a function, `C{m}` a class with a method.
    fn file(path: &str, items: &str) -> String {
        let py = path.ends_with(".py");
        let parts: Vec<String> = items
            .split_whitespace()
            .map(|x| match (x, py) {
                ("C{m}", true) => "class C:\n    def m(self):\n        return 1".into(),
                ("C{m}", false) => "class C {\n  m() {\n    return 1;\n  }\n}".into(),
                (x, true) if x.starts_with(char::is_uppercase) => format!("# ---- {x} ----"),
                (x, false) if x.starts_with(char::is_uppercase) => format!("// ---- {x} ----"),
                (x, true) => format!("def {x}():\n    return \"{x}\""),
                (x, false) => format!("function {x}() {{\n  return \"{x}\";\n}}"),
            })
            .collect();
        if parts.is_empty() {
            return String::new();
        }
        parts.join(if py { "\n\n\n" } else { "\n\n" }) + "\n"
    }

    #[test]
    fn changes_next_to_a_changed_section_comment_conflict() {
        // (base, ours, theirs)
        let cases = [
            // The old comment came back beside its edit.
            ("a X b", "a c X b", "a d Y b"),
            // The delete was dropped.
            ("X a", "b X a", "a"),
            // An edit against a delete.
            ("a X b", "a d Y b", "a b"),
            // `c` landed under `Y`.
            ("X b Y e", "X c b Y e", "X Y e"),
            // The comment is behind the class's closer in base.
            ("C{m} X b", "C{m} c X b", "C{m} b"),
            // The edited comment is the first thing in the file.
            ("X a", "d Y a", "a"),
            ("X a", "d Y a", "c Z a"),
            ("X a b Z e", "d Y a b Z e", "a b Z e"),
            ("X a", "C{m} Y a", "a"),
            // The same in a header or behind a closer that stays.
            ("W X a", "W d Y a", "W a"),
            ("W X a", "W d Y a", "W c Z a"),
            ("C{m} X b", "C{m} d Y b", "C{m} b"),
            ("C{m} X b", "C{m} d Y b", "C{m} c Z b"),
            // `X` became the comment of `c`.
            ("a b", "X a b", "c a b"),
            // A copy of a repeated comment, or the code between two copies,
            // deleted next to an addition.
            ("a X b X c", "a X d b X c", "a X X c"),
            ("a X b X c", "a b X c", "a X d b X c"),
            // The comment is the last thing in the file (bead yonk-o8wzt):
            // both `X` and `Y` came back, or an edit or delete was dropped.
            ("a X", "a c X", "a d Y"),
            ("a X", "a b X", "a"),
            ("a X", "a d Y", "a"),
            ("a X", "a X c", "a"),
            ("a X", "a X c", "a Y"),
            ("a X", "a Y", "a c X"),
            ("a b X", "a Y", "a"),
            // The comment is the whole base file: its delete was dropped.
            ("X", "", "X a"),
            ("X", "", "Y a"),
            ("X", "a", "X b"),
            // One side is reduced to the comment: its old text came back
            // beside the edit, or the other side's delete was dropped.
            ("X a", "X", "c Y a"),
            ("X a", "X", "a"),
            ("X a", "Y", "a"),
            // `Z`, edited and put below `o`, came back where theirs moved it.
            ("X Y Z a b", "X Y o W a b", "Z X Y a b"),
        ];
        for path in ["f.ts", "f.py"] {
            for (b, o, t) in cases {
                for (o, t) in [(o, t), (t, o)] {
                    let got = merge(path, &file(path, b), &file(path, o), &file(path, t));
                    assert!(
                        matches!(got, MergeOutcome::Conflict { .. }),
                        "{path}: {b:?} {o:?} {t:?}: {got:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_header_comment_dropped_by_one_side_and_moved_by_the_other_conflicts() {
        for (path, open) in [("f.ts", "//"), ("f.py", "#")] {
            let x = format!("{open} ---- helpers");
            let y = format!("{open} ---- fixtures");
            let longer = format!("{y}\n{open} shared helpers");
            let [b, t] = ["b", "t"].map(|n| file(path, n).trim_end().to_owned());
            let join = |parts: &[&str]| {
                let gap = if path == "f.py" { "\n\n\n" } else { "\n\n" };
                parts.join(gap) + "\n"
            };
            let base = join(&[&x, &y, &b]);
            let ours = join(&[&y, &b]);
            let theirs = join(&[&longer, &x, &t, &b]);
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let got = merge(path, &base, o, t);
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{path}: {got:?}"
                );
            }
        }
    }

    #[test]
    fn changes_next_to_a_kept_section_comment_stay_clean() {
        // (base, ours, theirs, merged, merged with the sides swapped)
        let cases = [
            ("a X b", "a c X b", "a d X b", "a c d X b", "a d c X b"),
            ("a X b", "a X c b", "a X d b", "a X c d b", "a X d c b"),
            ("a X b", "a b", "a c X b", "a c b", "a c b"),
            ("X a b", "c X a b", "X a d b", "c X a d b", "c X a d b"),
            // An edited header, and a deleted one.
            ("X a b", "Y a b", "X b", "Y b", "Y b"),
            ("X a b", "a b", "X a c b", "a c b", "a c b"),
            // The first comment deleted by both, or edited by one alone.
            ("X a", "b a", "a", "b a", "b a"),
            ("X a b", "a Y b", "a b", "a Y b", "a Y b"),
            ("X a b", "d Y a b", "X b", "d Y b", "d Y b"),
            // `c` landed above `Y` in one side order.
            ("W X a", "W d Y a", "W X c a", "W d Y c a", "W d Y c a"),
            // A new comment at the start of the file, away from the others.
            (
                "a Y b",
                "X a c Y b",
                "a d Y b",
                "X a c d Y b",
                "X a d c Y b",
            ),
            // Both sides add around an edited comment: `d` stays below `Y`.
            (
                "f X a b Y g",
                "f Z a b Y d g",
                "f X a b c Y g",
                "f Z a b c Y d g",
                "f Z a b c Y d g",
            ),
            // The same around a repeated comment: `d` stays below the first.
            (
                "a X b X c",
                "a X d b X c",
                "a e X b X c",
                "a e X d b X c",
                "a e X d b X c",
            ),
            (
                "a X b X c",
                "a X b c",
                "a d X b X c",
                "a d X b c",
                "a d X b c",
            ),
            // `d` stays above the second one, though `b` is gone. Git conflicts.
            (
                "X a b X c",
                "X a d b X c",
                "X a X c",
                "X a d X c",
                "X a d X c",
            ),
            // The comment is the last thing in the file.
            ("a X", "c a X", "a Y", "c a Y", "c a Y"),
            ("a b X", "a b Y", "b X", "b Y", "b Y"),
            ("a X", "a X c", "a X d", "a X c d", "a X d c"),
            ("a X b", "a X", "a X c b", "a X c", "a X c"),
            // Or the only thing left of it on one side.
            ("X a b", "X", "X a c b", "X c", "X c"),
            // Both change the header, but not the same comment. Git conflicts.
            (
                "X Y Z a b",
                "Y Z a c b",
                "X Y W a d b",
                "Y W a c d b",
                "Y W a d c b",
            ),
        ];
        for path in ["f.ts", "f.py"] {
            for (b, o, t, want, swapped) in cases {
                for (o, t, want) in [(o, t, want), (t, o, swapped)] {
                    assert_eq!(
                        merge(path, &file(path, b), &file(path, o), &file(path, t)),
                        MergeOutcome::Clean(file(path, want)),
                        "{path}: {b:?} {o:?} {t:?}"
                    );
                }
            }
        }
    }

    /// Theirs deletes `c` and adds a look-alike `u` above it, which the
    /// matcher pairs as a rename that moved. Ours' addition after `c` stays
    /// where ours put it instead of following `u` (bead yonk-7cm46). Git
    /// gives the same texts.
    #[test]
    fn an_addition_stays_when_the_definition_before_it_looks_renamed_and_moved() {
        // (base, ours, theirs, merged)
        let cases = [
            ("a X b c d", "a X b c o d", "X u a b d", "X u a b o d"),
            ("a b c d", "a b c o d", "u a b d", "u a b o d"),
            ("c e d", "c o e d", "e u d", "o e u d"),
            ("a b c", "a b c o", "u a b", "u a b o"),
            ("a b c d", "a b c o p d", "u a b d", "u a b o p d"),
            ("a b c d", "a b c C{m} d", "u a b d", "u a b C{m} d"),
            ("a b c d", "a b c Y o d", "u a b d", "u a b Y o d"),
        ];
        let mut wrong = Vec::new();
        for path in ["f.ts", "f.py"] {
            for (b, o, t, want) in cases {
                for (o, t) in [(o, t), (t, o)] {
                    let got = merge(path, &file(path, b), &file(path, o), &file(path, t));
                    if got != MergeOutcome::Clean(file(path, want)) {
                        wrong.push(format!("{path}: {b:?} {o:?} {t:?}: {got:?}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn an_addition_that_calls_the_definition_that_looks_renamed_conflicts() {
        for (path, call) in [
            ("f.ts", "function o() {\n  return c();\n}"),
            ("f.py", "def o():\n    return c()"),
        ] {
            let plain = file(path, "o").trim_end().to_owned();
            let ours = file(path, "a b c o d").replace(&plain, call);
            assert!(ours.contains(call));
            let (base, theirs) = (file(path, "a b c d"), file(path, "u a b d"));
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let got = merge(path, &base, o, t);
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{path}: {got:?}"
                );
            }
        }
    }

    #[test]
    fn additions_on_both_sides_of_the_last_comment_stay_there() {
        for path in ["f.ts", "f.py"] {
            let [b, o, t] = ["a X", "a X c", "a d X"].map(|v| file(path, v));
            for (o, t) in [(&o, &t), (&t, &o)] {
                if let MergeOutcome::Clean(m) = merge(path, &b, o, t) {
                    assert_eq!(m, file(path, "a d X c"), "{path}");
                }
            }
        }
    }

    #[test]
    fn an_addition_between_look_alike_comments_stays_between_them() {
        // Myers pairs the two `helpers` lines wrongly and puts `t` above
        // both comments; histogram, as `git merge` runs it, does not.
        let (x, z) = ("# ---- helpers", "# ---- helpers\n# shared");
        let def = |n: &str| format!("def {n}():\n    return \"{n}\"");
        let file = |parts: &[&str]| parts.join("\n\n\n") + "\n";
        let [a, b, o, t] = ["a", "b", "o", "t"].map(def);
        let base = file(&[x, z, &b, &a]);
        let ours = file(&[&o, x, z, &a]);
        let theirs = file(&[x, &t, z, &b, &a]);
        let want = MergeOutcome::Clean(file(&[&o, x, &t, z, &a]));
        assert_eq!(merge("f.py", &base, &ours, &theirs), want);
        assert_eq!(merge("f.py", &base, &theirs, &ours), want);
    }

    /// [`file`], where `X'` is the comment `X` with a second line.
    fn look_alike_file(path: &str, items: &str) -> String {
        let second = if path.ends_with(".py") { "# " } else { "// " };
        file(path, items).replace("' ----", &format!(" ----\n{second}shared"))
    }

    #[test]
    fn misplaced_finds_what_a_clean_merge_put_in_the_wrong_place() {
        // (name, base, ours, theirs, merged, want), as `file` reads them.
        let cases = [
            (
                "added between equal comments, landed above",
                ["a X X b", "a o X p X q b", "a X t X b"],
                "a o t X p X q b",
                true,
            ),
            (
                "a comment added between equal comments, landed above",
                ["a X X b", "a o X p X q b", "a X Z X b"],
                "a o Z X p X q b",
                true,
            ),
            (
                "same, right",
                ["a X X b", "a o X X b", "a X t X b"],
                "a o X t X b",
                false,
            ),
            (
                "moved across a unique comment",
                ["a X X' b", "a o X Y b", "a X t X' b"],
                "a o t X Y b",
                true,
            ),
            (
                "comment came back",
                ["a X X' b", "a X b", "a X X' t b"],
                "a X X' t b",
                true,
            ),
            (
                "comment lost",
                ["a X X b", "a c X X b", "a X X X b"],
                "a c X X b",
                true,
            ),
            (
                "both changed the count",
                ["a X X b", "a X b", "a X X X b"],
                "a X X b",
                false,
            ),
            (
                "deleted code came back",
                ["a X c X b", "a X X b", "a X c X d b"],
                "a X c X d b",
                true,
            ),
            (
                "deleted code stayed away",
                ["a X c X b", "a X X b", "a X c X d b"],
                "a X X d b",
                false,
            ),
            (
                "each side beside its own copy",
                ["a X b X c", "a X d b X c", "a e X b X c"],
                "a e X d b X c",
                false,
            ),
            (
                "unique comments are not checked",
                ["a X b", "a X o b", "t a X b"],
                "t a o X b",
                false,
            ),
            ("empty", ["", "", ""], "", false),
        ];
        for path in ["f.ts", "f.py"] {
            let openers = if path == "f.py" {
                &["#"][..]
            } else {
                &["//", "/*", "*"]
            };
            for (name, versions, merged, want) in cases {
                let text = |items: &str| look_alike_file(path, items);
                let [b, o, t] = versions.map(text);
                let m = text(merged);
                for (o, t) in [(&o, &t), (&t, &o)] {
                    assert_eq!(
                        super::misplaced([&b, o, t], &m, openers),
                        want,
                        "{path} {name}"
                    );
                    // Line endings don't matter, not even mixed ones.
                    let crlf = m.replace('\n', "\r\n");
                    assert_eq!(
                        super::misplaced([&b, o, t], &crlf, openers),
                        want,
                        "{path} {name}"
                    );
                }
            }
        }
        assert!(!super::misplaced([""; 3], "", &["#"]));
    }

    #[test]
    fn a_misplaced_addition_conflicts_where_git_is_clean() {
        for path in ["f.ts", "f.py"] {
            let [base, x, y] =
                ["a X X b", "a o X p X q b", "a X t X b"].map(|items| file(path, items));
            for (o, t) in [(&x, &y), (&y, &x)] {
                // `git merge` is clean, and wrong.
                assert!(git(DiffAlgorithm::Histogram, [&base, o, t]).is_some());
                let r = report(path, &base, o, t);
                assert!(r.outcome.conflicts() > 0, "{r:?}");
                assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
                assert_eq!((r.entities, r.line_conflicts), (None, Some(0)));
                assert_eq!((r.breaks, r.refused_clean), (0, true));
            }
        }
    }

    #[test]
    fn a_misplaced_addition_conflicts_in_the_early_fallbacks_too() {
        for (path, broken) in [("f.ts", "\nfunction (\n"), ("f.py", "\ndef (\n")] {
            let files = ["a X X b", "a o X p X q b", "a X t X b"].map(|items| file(path, items));
            let syntax = files.each_ref().map(|f| format!("{f}{broken}"));
            // This fallback runs only the diff it is given, and Myers conflicts.
            let small = MergeOptions {
                max_file_bytes: 8,
                line: crate::line::MergeOptions {
                    diff_algorithm: DiffAlgorithm::Histogram,
                    ..Default::default()
                },
            };
            for ([base, x, y], opts, reason) in [
                (&syntax, MergeOptions::default(), FallbackReason::ParseError),
                (&files, small, FallbackReason::TooLarge),
            ] {
                for (o, t) in [(x, y), (y, x)] {
                    assert!(git(DiffAlgorithm::Histogram, [base, o, t]).is_some());
                    let r = merge_files_report(Path::new(path), base, o, t, &opts).unwrap();
                    assert!(r.outcome.conflicts() > 0, "{path} {r:?}");
                    assert_eq!(r.strategy, MergeStrategy::Line(reason));
                    assert_eq!((r.line_conflicts, r.refused_clean), (Some(0), true));
                }
            }
        }
    }

    #[test]
    fn look_alikes_after_an_entity_conflict_take_the_histogram_result() {
        for path in ["f.ts", "f.py"] {
            let [base, x, y, want] = ["X X b", "X a Y b", "X' X X X' b", "X' X a Y X' b"]
                .map(|items| look_alike_file(path, items));
            for (o, t) in [(&x, &y), (&y, &x)] {
                // Myers is clean too, but puts `a` above both `X`.
                let myers = git(DiffAlgorithm::Myers, [&base, o, t]);
                assert!(myers.is_some_and(|m| m != want), "{path}");
                let r = report(path, &base, o, t);
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{path}");
                assert_eq!(
                    r.strategy,
                    MergeStrategy::Line(FallbackReason::EntityConflict),
                    "{path}"
                );
            }
        }
    }

    #[test]
    fn look_alikes_keep_the_entity_conflict_where_histogram_conflicts() {
        let [base, x, y] = ["X Y a", "Y o a", "Y Y a"].map(|items| file("f.py", items));
        for (o, t) in [(&x, &y), (&y, &x)] {
            assert!(git(DiffAlgorithm::Myers, [&base, o, t]).is_some());
            assert_eq!(git(DiffAlgorithm::Histogram, [&base, o, t]), None);
            let r = report("f.py", &base, o, t);
            assert!(matches!(r.outcome, MergeOutcome::Conflict { .. }), "{r:?}");
            assert_eq!(r.strategy, MergeStrategy::Entity);
            assert_eq!(r.line_conflicts, Some(0));
            assert_eq!((r.breaks, r.refused_clean), (0, true));
        }
    }

    #[test]
    fn unique_comments_keep_the_merge_file_result() {
        // Histogram conflicts here too, but no two comments look alike, so
        // the clean `git merge-file` text stands.
        let [base, x, y, want] =
            ["a X b c d", "a X b c d Y", "a X u b", "a X u b Y"].map(|items| file("f.ts", items));
        let openers = super::openers(crate::Language::TypeScript).expect("split");
        for (o, t) in [(&x, &y), (&y, &x)] {
            assert!(!super::look_alike([&base, o, t], openers));
            assert_eq!(git(DiffAlgorithm::Histogram, [&base, o, t]), None);
            let myers = git(DiffAlgorithm::Myers, [&base, o, t]);
            assert_eq!(myers.as_ref(), Some(&want));
            let r = report("f.ts", &base, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()));
            assert_eq!(
                r.strategy,
                MergeStrategy::Line(FallbackReason::EntityConflict)
            );
        }
    }
}
