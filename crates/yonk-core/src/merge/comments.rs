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

use super::{
    FallbackReason, MergeOutcome, MergeReport, MergeStrategy, Sources, CLASS_END, HEADER, TRAILER,
};
use crate::line::{diff_hunks, DiffAlgorithm, MergeOptions};
use crate::provenance::Trace;
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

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
fn host_paragraphs(text: &str) -> Vec<&str> {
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

/// Whether every line of the paragraph `text` is a comment.
fn only_comments(text: &str, openers: &[&str]) -> bool {
    if openers.contains(&"#") {
        return text.lines().all(|l| l.starts_with('#'));
    }
    text.lines()
        .try_fold(false, |in_block, line| comment_only(line, in_block))
        == Some(false)
}

/// The paragraphs of one text, by [`key`], as [`misplaced`] compares them.
struct Layout {
    /// Every paragraph's key, in order.
    keys: Vec<String>,
    /// Where each key occurs, in order, and whether it is a stand-alone
    /// comment.
    at: HashMap<String, (Vec<usize>, bool)>,
}

impl Layout {
    fn new(text: &str, openers: &[&str]) -> Layout {
        let mut keys = Vec::new();
        let mut at: HashMap<String, (Vec<usize>, bool)> = HashMap::new();
        for (n, para) in host_paragraphs(text).into_iter().enumerate() {
            let key = key(para);
            let slot = at.entry(key.clone()).or_insert_with(|| {
                let comment =
                    openers.iter().any(|o| para.starts_with(o)) && only_comments(para, openers);
                (Vec::new(), comment)
            });
            slot.0.push(n);
            keys.push(key);
        }
        Layout { keys, at }
    }

    fn copies(&self, key: &str) -> &[usize] {
        self.at.get(key).map_or(&[], |(at, _)| at)
    }

    /// Where `key` is, if it occurs exactly once.
    fn once(&self, key: &str) -> Option<usize> {
        match self.copies(key) {
            [at] => Some(*at),
            _ => None,
        }
    }

    /// How many copies of `key` come before paragraph `at`.
    fn before(&self, key: &str, at: usize) -> isize {
        self.copies(key).partition_point(|&p| p < at) as isize
    }
}

/// Whether the clean merge `merged` of base, ours and theirs (`versions`)
/// lost or repeated a stand-alone comment, repeated other code, or put an
/// addition on the wrong side of a comment, where comments look alike
/// ([`look_alike`]). A line diff can pair such comments wrongly, and git's
/// merges (Myers and histogram) are then clean and wrong alike, so the text
/// itself is checked (bead yonk-nrtxs):
/// - A paragraph only one side changed the number of has as many copies as
///   on that side. (Fewer copies of code, or code no version has, are fine:
///   both sides can edit one paragraph in different lines.)
/// - An addition keeps its place among the copies of each comment of its
///   side, give or take the copies the merge added or removed.
///
/// A comment that is unique everywhere may still trade places with an
/// addition when the other side moved code ([`Moves`]). For a repeated one
/// nothing tells which copy moved, so any doubt counts as misplaced.
pub(super) fn misplaced(versions: [&str; 3], merged: &str, openers: &[&str]) -> bool {
    if !look_alike(versions, openers) {
        return false;
    }
    let [base, ours, theirs] = versions.map(|text| Layout::new(text, openers));
    let out = Layout::new(merged, openers);
    let miscounted = [&base, &ours, &theirs, &out]
        .into_iter()
        .flat_map(|v| &v.at)
        .any(|(key, &(_, comment))| {
            let [nb, no, nt, n] = [&base, &ours, &theirs, &out].map(|v| v.copies(key).len());
            let want = if no == nb {
                nt
            } else if nt == nb {
                no
            } else {
                return false;
            };
            // Code no version has is one paragraph both sides edited.
            comment && n != want || n > want && nb + no + nt > 0
        });
    miscounted || crossed(&base, &ours, &theirs, &out) || crossed(&base, &theirs, &ours, &out)
}

/// Whether an addition of `side` changed its place among the copies of one of
/// that side's comments in `out` ([`misplaced`]).
fn crossed(base: &Layout, side: &Layout, other: &Layout, out: &Layout) -> bool {
    let added: Vec<(usize, usize)> = side
        .at
        .iter()
        .filter(|(key, (_, comment))| {
            !comment && base.copies(key).is_empty() && other.copies(key).is_empty()
        })
        .filter_map(|(key, _)| Some((side.once(key)?, out.once(key)?)))
        .collect();
    if added.is_empty() {
        return false;
    }
    let mut moves = None;
    side.at
        .iter()
        .filter(|(_, (_, comment))| *comment)
        .any(|(x, (copies, _))| {
            let delta = out.copies(x).len() as isize - copies.len() as isize;
            let unique = [base, side, other, out]
                .iter()
                .all(|v| v.copies(x).len() <= 1);
            let mut moved = None;
            added.iter().any(|&(at, out_at)| {
                let (k, k_out) = (side.before(x, at), out.before(x, out_at));
                if (k.min(k + delta)..=k.max(k + delta)).contains(&k_out) {
                    return false;
                }
                if !unique {
                    return true;
                }
                let moves = moves.get_or_insert_with(|| Moves::new(base, side, other));
                !*moved.get_or_insert_with(|| moves.across(x))
                    && !side.once(x).is_some_and(|x| moves.swapped(at, x))
            })
        })
}

/// What `other` moved, for the additions of `side`.
struct Moves<'a> {
    base: &'a Layout,
    other: &'a Layout,
    /// For each paragraph of `side`, the last one before it that all three
    /// versions hold once: where it is in `side` and in `other`.
    anchors: Vec<Option<(usize, usize)>>,
}

impl<'a> Moves<'a> {
    fn new(base: &'a Layout, side: &Layout, other: &'a Layout) -> Moves<'a> {
        let mut last = None;
        let anchors = side
            .keys
            .iter()
            .map(|key| {
                let here = last;
                if let (Some(_), Some(s), Some(o)) =
                    (base.once(key), side.once(key), other.once(key))
                {
                    last = Some((s, o));
                }
                here
            })
            .collect();
        Moves {
            base,
            other,
            anchors,
        }
    }

    /// Whether the other side moved a paragraph across comment `x`, or `x`
    /// across a paragraph.
    fn across(&self, x: &str) -> bool {
        let (Some(b), Some(o)) = (self.base.once(x), self.other.once(x)) else {
            return false;
        };
        self.base.keys.iter().enumerate().any(|(at, key)| {
            at != b
                && self.base.once(key).is_some()
                && self.other.once(key).is_some_and(|p| (p < o) != (at < b))
        })
    }

    /// Whether what paragraphs `d` and `x` of this side follow is the other
    /// way round on the other side: base `a b g`, ours `a d b X g` and theirs
    /// `b a g` give `b X a d g`, with `d` rightly below `X`.
    fn swapped(&self, d: usize, x: usize) -> bool {
        let anchor = |at: usize| self.anchors.get(at).copied().flatten();
        matches!(
            (anchor(d), anchor(x)),
            (Some((sd, od)), Some((sx, ox))) if sd.cmp(&sx) != od.cmp(&ox)
        )
    }
}

/// `r`, or the whole file as a conflict when `r` is clean but [`misplaced`]
/// something: git's line merges can both be wrong there, so no clean text is
/// left to take. The refusal is reported as a line fallback, and `trace` is
/// emptied: what it says of each entity is about the refused text.
// merge.rs does not call it yet (bead yonk-nrtxs). Not `expect`: it needs a
// newer Rust than the workspace's minimum.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn refuse_misplaced(
    lang: Language,
    src: Sources,
    opts: &MergeOptions,
    trace: Option<&mut Trace>,
    r: MergeReport,
) -> MergeReport {
    let Sources { base, ours, theirs } = src;
    let wrong = match (&r.outcome, openers(lang)) {
        (MergeOutcome::Clean(text), Some(openers)) => {
            misplaced([base, ours, theirs], text, openers)
        }
        _ => false,
    };
    if !wrong {
        return r;
    }
    if let Some(trace) = trace {
        trace.entities.clear();
    }
    let strategy = match r.strategy {
        MergeStrategy::Line(_) => r.strategy,
        _ => MergeStrategy::Line(FallbackReason::Ambiguous),
    };
    let lm = super::line_merge(base, ours, theirs, opts);
    let line_conflicts = Some(lm.conflicts);
    let git_clean = super::git_clean(lm, base, ours, theirs, opts).is_some();
    let whole = super::whole_file_conflict(base, ours, theirs, opts);
    MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: whole.text,
            conflicts: whole.conflicts,
        },
        strategy,
        entities: None,
        import_sets: 0,
        line_conflicts,
        refused_clean: git_clean && r.breaks == 0,
        ..r
    }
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
    use crate::provenance::Trace;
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

    /// Base, ours, theirs and git's wrong clean merge: `t` went from between
    /// two look-alike comments to above both (bead yonk-nrtxs).
    const MISPLACED: [[&str; 4]; 2] = [
        ["a X X' b", "a o X Y' d b", "a X t X' b", "a o t X Y' d b"],
        ["a X X b", "a o X p X q b", "a X t X b", "a o t X p X q b"],
    ];

    #[test]
    fn misplaced_finds_what_a_line_merge_puts_beside_the_wrong_comment() {
        let cases = [
            // (base, ours, theirs, merged, want)
            (
                "a X X' b",
                "a o X Y' d b",
                "a X t X' b",
                "a o X t Y' d b",
                false,
            ),
            (
                "a X X b",
                "a o X p X q b",
                "a X t X b",
                "a o X t p X q b",
                false,
            ),
            ("X X b", "X a Y b", "X' X X X' b", "X' X a Y X' b", false),
            // A comment lost, or written twice.
            ("a X X' b", "a o X X' b", "a X X' b t", "a o X b t", true),
            (
                "a X X' b",
                "a o X X' b",
                "a X X' b t",
                "a o X X' X' b t",
                true,
            ),
            // Code written twice.
            (
                "a X X' b",
                "a o X X' b",
                "a X X' b t",
                "a o X X' b b t",
                true,
            ),
            // Theirs moved `a` across `Y`, so `o` may be on either side of it.
            (
                "a Y b X X",
                "a o Y b X X",
                "Y a b X X",
                "Y a o b X X",
                false,
            ),
            (
                "a Y b X X",
                "a o Y b X X",
                "a Y b X X c",
                "a Y o b X X c",
                true,
            ),
            // No comments look alike: nothing is checked.
            ("a X b", "a o X b", "a X b t", "a X o b t", false),
        ];
        let wrong = MISPLACED.map(|[b, o, t, m]| (b, o, t, m, true));
        for path in ["f.ts", "f.py"] {
            let lang = crate::Language::from_path(Path::new(path)).expect("known");
            let openers = super::openers(lang).expect("split");
            for (b, o, t, merged, want) in cases.into_iter().chain(wrong) {
                let [b, o, t, merged] = [b, o, t, merged].map(|v| look_alike_file(path, v));
                for (o, t) in [(&o, &t), (&t, &o)] {
                    let got = super::misplaced([&b, o, t], &merged, openers);
                    assert_eq!(got, want, "{path}: {b:?} {o:?} {t:?} {merged:?}");
                    let [b, o, t, merged] = [&b, o, t, &merged].map(|v| v.replace('\n', "\r\n"));
                    let got = super::misplaced([&b, &o, &t], &merged, openers);
                    assert_eq!(got, want, "{path} with CRLF: {b:?} {o:?} {t:?}");
                }
            }
        }
    }

    #[test]
    fn misplaced_allows_two_edits_of_one_function_and_empty_text() {
        let openers = super::openers(crate::Language::TypeScript).expect("split");
        let f = |x: &str, y: &str| {
            format!("// ---- X\n\nfunction f() {{\n  {x}();\n  g();\n  {y}();\n}}\n\n// ---- X\n")
        };
        let [b, o, t, m] = [("a", "b"), ("c", "b"), ("a", "d"), ("c", "d")].map(|(x, y)| f(x, y));
        assert!(!super::misplaced([&b, &o, &t], &m, openers));
        assert!(!super::misplaced(["", "", ""], "", openers));
        assert!(super::misplaced([&b, &o, &t], "", openers));
        assert!(!super::misplaced([&b, "", ""], "", openers));
    }

    /// The trace of a clean entity merge.
    fn traced(path: &str) -> Trace {
        let [b, o, t] = ["a b", "a o b", "a b t"].map(|v| file(path, v));
        let mut trace = Trace::default();
        let opts = crate::MergeOptions::default();
        crate::merge::merge_files_traced(Path::new(path), &b, &o, &t, &opts, Some(&mut trace))
            .expect("merges");
        assert!(!trace.entities.is_empty(), "{path}");
        trace
    }

    #[test]
    fn refuse_misplaced_turns_a_wrong_clean_merge_into_a_conflict() {
        let opts = crate::line::MergeOptions::default();
        for path in ["f.ts", "f.py"] {
            let lang = crate::Language::from_path(Path::new(path)).expect("known");
            for case in MISPLACED {
                let [b, o, t, wrong] = case.map(|v| look_alike_file(path, v));
                assert_eq!(
                    git(DiffAlgorithm::Histogram, [&b, &o, &t]),
                    Some(wrong.clone())
                );
                for (o, t) in [(&o, &t), (&t, &o)] {
                    let src = super::Sources {
                        base: &b,
                        ours: o,
                        theirs: t,
                    };
                    // Whichever path gave the text, the report and the trace
                    // say nothing of a clean entity merge.
                    let reason = FallbackReason::EntityConflict;
                    for (strategy, want) in [
                        (MergeStrategy::Line(reason), reason),
                        (MergeStrategy::GitIdentical, FallbackReason::Ambiguous),
                        (MergeStrategy::Entity, FallbackReason::Ambiguous),
                    ] {
                        let clean = MergeReport {
                            outcome: MergeOutcome::Clean(wrong.clone()),
                            strategy,
                            ..report(path, &b, &b, t)
                        };
                        let mut trace = traced(path);
                        let r = super::refuse_misplaced(lang, src, &opts, Some(&mut trace), clean);
                        assert!(r.outcome.conflicts() > 0, "{path}: {r:?}");
                        assert!(r.refused_clean, "{path}: {r:?}");
                        assert_eq!(r.strategy, MergeStrategy::Line(want), "{path}");
                        assert_eq!(r.entities, None, "{path}");
                        assert!(trace.entities.is_empty(), "{path}: {trace:?}");
                    }
                    // A conflict stays exactly as it was, trace included.
                    let conflict = MergeReport {
                        outcome: MergeOutcome::Conflict {
                            merged: wrong.clone(),
                            conflicts: 1,
                        },
                        ..report(path, &b, &b, t)
                    };
                    let mut trace = traced(path);
                    let kept = super::refuse_misplaced(
                        lang,
                        src,
                        &opts,
                        Some(&mut trace),
                        conflict.clone(),
                    );
                    assert_eq!(kept, conflict, "{path}");
                    assert_eq!(trace, traced(path), "{path}: the trace stays");
                }
            }
            // A right clean merge is left alone.
            let [b, o, t] = ["a X X b", "a o X X b", "a X X b t"].map(|v| file(path, v));
            let src = super::Sources {
                base: &b,
                ours: &o,
                theirs: &t,
            };
            let r = report(path, &b, &o, &t);
            assert!(matches!(r.outcome, MergeOutcome::Clean(_)), "{path}: {r:?}");
            let mut trace = traced(path);
            let kept = super::refuse_misplaced(lang, src, &opts, Some(&mut trace), r.clone());
            assert_eq!(kept, r);
            assert_eq!(trace, traced(path), "{path}: the trace stays");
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
